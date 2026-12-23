//! What the Kafka and the NATS nodes share: payloads and the loop of an output node.

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
pub use pnex_flow_core::runtime::nodes::plugin_support::*;
use pnex_flow_core::runtime::{model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Messages that an output node sent and that the server has not acknowledged yet.
pub const MAX_IN_FLIGHT: usize = 1000;
/// How long a stopped node waits for the last acknowledgements. Less than `node_close_timeout`.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
pub enum DataType {
    Auto,
    Utf8,
    Json,
    Buffer,
}

impl DataType {
    pub fn parse(config: &Value) -> Result<Self> {
        Ok(match choice(config, "datatype", &["auto-detect", "utf8", "json", "buffer"])? {
            "utf8" => Self::Utf8,
            "json" => Self::Json,
            "buffer" => Self::Buffer,
            _ => Self::Auto,
        })
    }

    /// As the `mqtt in` node: `auto-detect` gives an object, else a string, else a buffer.
    pub fn decode(self, data: &[u8]) -> Result<Variant> {
        Ok(match self {
            Self::Buffer => Variant::Bytes(data.to_vec()),
            Self::Json => Variant::from(serde_json::from_slice::<Value>(data)?),
            Self::Utf8 => string_or_bytes(data),
            Self::Auto => match serde_json::from_slice::<Value>(data) {
                Ok(value) => Variant::from(value),
                Err(_) => string_or_bytes(data),
            },
        })
    }
}

pub fn string_or_bytes(data: &[u8]) -> Variant {
    match std::str::from_utf8(data) {
        Ok(value) => Variant::String(value.to_owned()),
        Err(_) => Variant::Bytes(data.to_vec()),
    }
}

pub fn encode(value: &Variant) -> Result<Bytes> {
    Ok(match value {
        Variant::Bytes(value) => Bytes::copy_from_slice(value),
        Variant::String(value) => Bytes::copy_from_slice(value.as_bytes()),
        Variant::Object(_) | Variant::Array(_) => serde_json::to_vec(value)?.into(),
        other => other.to_string()?.into(),
    })
}

/// The `topic` of an output node: its own property, else `msg.topic`.
pub fn target(configured: &str, msg: &Msg) -> Result<String> {
    if !configured.is_empty() {
        return Ok(configured.to_owned());
    }
    match msg.get("topic").and_then(Variant::as_str) {
        Some(topic) if !topic.is_empty() => Ok(topic.to_owned()),
        _ => Err(PnexFlowError::invalid_operation("no topic in the node and no msg.topic")),
    }
}

/// `msg.headers`: an object of texts.
pub fn headers(msg: &Msg) -> Result<Vec<(String, Bytes)>> {
    match msg.get("headers") {
        None | Some(Variant::Null) => Ok(Vec::new()),
        Some(Variant::Object(headers)) => {
            headers.iter().map(|(name, value)| Ok((name.clone(), encode(value)?))).collect()
        }
        Some(_) => Err(PnexFlowError::invalid_operation("msg.headers must be an object")),
    }
}

/// An output node. `send` gives a message to the client, in order. The future that it gives back is
/// the acknowledgement of the server.
pub trait Publish: FlowNodeBehavior + Sized {
    type Ack: Future<Output = Result<()>> + Send;

    fn publish(&self, msg: &MsgHandle) -> impl Future<Output = Result<Self::Ack>> + Send;
}

/// The loop of an output node. It does not wait for one acknowledgement before the next send: that
/// would limit the node to one message for each round trip. Each message completes, or fails, when
/// its own acknowledgement comes.
pub async fn publish_forever<N: Publish>(node: &N, stop: &CancellationToken) {
    let (sent, mut waiting) = mpsc::channel::<(MsgHandle, N::Ack)>(MAX_IN_FLIGHT);
    let send = async move {
        while !stop.is_cancelled() {
            let msg = match recv_one(node, stop).await {
                Ok(msg) => msg,
                Err(error) => {
                    if !stop.is_cancelled() {
                        log::warn!("[{}:{}] {error}", node.type_str(), node.name());
                    }
                    continue;
                }
            };
            let ack = tokio::select! {
                ack = node.publish(&msg) => ack,
                _ = stop.cancelled() => Err(PnexFlowError::TaskCancelled.into()),
            };
            match ack {
                // The receiver lives as long as this future.
                Ok(ack) => drop(sent.send((msg, ack)).await),
                Err(error) => finish_uow(node, msg, Err(error), stop.child_token()).await,
            }
        }
        drop(sent);
    };
    let finish = async {
        while let Some((msg, ack)) = waiting.recv().await {
            let result = ack.await;
            finish_uow(node, msg, result, stop.child_token()).await;
        }
    };
    let drain_limit = async {
        stop.cancelled().await;
        tokio::time::sleep(DRAIN_TIMEOUT).await;
    };
    tokio::select! {
        _ = async { tokio::join!(send, finish) } => {}
        _ = drain_limit => {
            node.publish_node_log("ERROR", "stopped before the server acknowledged all the messages".to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn payloads_go_out_and_come_back() {
        for (value, datatype) in [
            (json!({"a": [1, "b"]}), DataType::Auto),
            (json!("text"), DataType::Auto),
            (json!(12.5), DataType::Json),
            (json!("12"), DataType::Utf8),
        ] {
            let value = Variant::from(value);
            assert_eq!(datatype.decode(&encode(&value).unwrap()).unwrap(), value);
        }
        assert_eq!(DataType::Auto.decode(&[0xff, 0x00]).unwrap(), Variant::Bytes(vec![0xff, 0x00]));
        assert!(DataType::Json.decode(b"{").is_err());
    }
}
