//! What the Kafka and the NATS nodes share: payloads, statuses, and the two run loops.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use pnex_flow_core::runtime::engine::{Engine, WeakEngine};
use pnex_flow_core::runtime::nodes::network_nodes::{TlsOptions, tls_options};
use pnex_flow_core::runtime::{flow::Flow, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Time between two connection attempts of an input node.
const RETRY_DELAY: Duration = Duration::from_secs(5);
/// Messages that an output node sent and that the server has not acknowledged yet.
pub const MAX_IN_FLIGHT: usize = 1000;
/// How long a stopped node waits for the last acknowledgements. Less than `node_close_timeout`.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// A text property: the editor saves numbers as text, a flow made by hand can hold a number.
pub fn text(config: &Value, key: &str) -> String {
    match config.get(key) {
        Some(Value::String(value)) => value.trim().to_owned(),
        Some(Value::Number(value)) => value.to_string(),
        _ => String::new(),
    }
}

/// A text property with a closed list of values. An unknown value is a deploy error (D8).
pub fn choice(config: &Value, key: &str, values: &[&'static str]) -> Result<&'static str> {
    let value = text(config, key);
    if value.is_empty() {
        return Ok(values[0]);
    }
    values
        .iter()
        .find(|known| **known == value)
        .copied()
        .ok_or_else(|| PnexFlowError::NotSupported(format!("{key} '{value}', use one of {values:?}")).into())
}

/// The items of a comma-separated list.
pub fn list(value: &str) -> Vec<String> {
    value.split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect()
}

pub fn credential(config: &Value, key: &str) -> Option<String> {
    let value = config.get("credentials")?.get(key)?.as_str()?;
    (!value.is_empty()).then(|| value.to_owned())
}

/// The configuration node that the property `key` names, with the type `T`.
pub fn config_node<T: 'static>(flow: &Flow, config: &Value, key: &str) -> Result<Arc<dyn GlobalNodeBehavior>> {
    let missing = || PnexFlowError::invalid_operation(&format!("missing {key} configuration"));
    let id = text(config, key).parse::<ElementId>().map_err(|_| missing())?;
    let node = flow.engine().and_then(|engine| engine.find_global_node_by_id(&id)).ok_or_else(missing)?;
    if !node.as_any().is::<T>() {
        return Err(PnexFlowError::invalid_operation(&format!("the {key} configuration has the wrong type")));
    }
    Ok(node)
}

pub fn global_state(engine: &Engine, config: &RedGlobalNodeConfig, type_str: &'static str) -> BaseGlobalNodeState {
    BaseGlobalNodeState {
        id: config.id,
        name: config.name.clone(),
        type_str,
        ordering: config.ordering,
        context: engine.get_context_manager().new_context(None, config.id.to_string()),
        disabled: config.disabled,
    }
}

/// The options of the `tls-config` node `id`. It can come later in the flows: read it at connection.
pub fn find_tls(engine: &WeakEngine, id: &str) -> Result<TlsOptions> {
    if id.is_empty() {
        return Ok(TlsOptions::default());
    }
    id.parse()
        .ok()
        .and_then(|id| engine.upgrade()?.find_global_node_by_id(&id))
        .and_then(|node| tls_options(node.as_ref()))
        .ok_or_else(|| PnexFlowError::invalid_operation("missing tls-config configuration"))
}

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

#[derive(Clone, Copy, PartialEq)]
pub enum Link {
    Connecting,
    Connected,
    Disconnected,
}

pub async fn show<N: FlowNodeBehavior + ?Sized>(node: &N, link: Link, stop: &CancellationToken) {
    let (fill, shape, text) = match link {
        Link::Connecting => (StatusFill::Yellow, StatusShape::Ring, "node-red:common.status.connecting"),
        Link::Connected => (StatusFill::Green, StatusShape::Dot, "node-red:common.status.connected"),
        Link::Disconnected => (StatusFill::Red, StatusShape::Ring, "node-red:common.status.disconnected"),
    };
    let status =
        StatusObject { fill: Some(fill), shape: Some(shape), text: Some(text.to_owned()), ..Default::default() };
    node.report_status(status, stop.clone()).await;
}

/// The loop of an input node: `consume` runs until `stop`. After an error it starts again.
pub async fn consume_forever<N, F, Fut>(node: &N, stop: &CancellationToken, consume: F)
where
    N: FlowNodeBehavior,
    F: Fn() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let mut reported = String::new();
    while !stop.is_cancelled() {
        show(node, Link::Connecting, stop).await;
        let Err(error) = consume().await else { return };
        show(node, Link::Disconnected, stop).await;
        // One report for each new error: a server that stays down must not flood the catch nodes.
        let error = error.to_string();
        if error != reported {
            node.report_error_text(error.clone(), stop.clone()).await;
            reported = error;
        }
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(RETRY_DELAY) => {}
        }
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

    #[test]
    fn an_unknown_choice_is_an_error() {
        assert_eq!(choice(&json!({}), "acks", &["all", "1"]).unwrap(), "all");
        assert_eq!(choice(&json!({"acks": 1}), "acks", &["all", "1"]).unwrap(), "1");
        assert!(choice(&json!({"acks": "2"}), "acks", &["all", "1"]).is_err());
    }
}
