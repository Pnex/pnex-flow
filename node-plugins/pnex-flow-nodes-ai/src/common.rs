//! What the nodes of this plug-in share: typed properties and the loop of a node.

use std::future::Future;

use pnex_flow_core::runtime::eval::evaluate_raw_node_property;
pub use pnex_flow_core::runtime::nodes::plugin_support::*;
use pnex_flow_core::runtime::{model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub fn invalid(text: impl AsRef<str>) -> anyhow::Error {
    PnexFlowError::invalid_operation(text.as_ref())
}

/// The first `max` characters of a text.
pub fn cut(text: &str, max: usize) -> &str {
    text.char_indices().nth(max).map_or(text, |(end, _)| &text[..end])
}

/// A whole number of the configuration, that is at least 1.
pub fn number(config: &Value, key: &str) -> Result<Option<u64>> {
    match text(config, key).as_str() {
        "" => Ok(None),
        value => {
            let number = value.parse().ok().filter(|n| *n >= 1);
            number.map(Some).ok_or_else(|| invalid(format!("{key} '{value}' is not valid")))
        }
    }
}

/// A typed property: `key` has the value, `<key>Type` its type.
pub struct Typed {
    key: &'static str,
    value: String,
    kind: RedPropertyType,
}

impl Typed {
    /// Without a value in the configuration, the property is `default`.
    pub fn parse(rest: &Value, key: &'static str, default: (&str, RedPropertyType)) -> Result<Self> {
        let kind = match text(rest, &format!("{key}Type")).as_str() {
            "" => default.1,
            kind => RedPropertyType::deserialize(Value::String(kind.to_owned()))
                .map_err(|_| PnexFlowError::NotSupported(format!("{key}Type '{kind}'")))?,
        };
        let value = Some(text(rest, key)).filter(|value| !value.is_empty()).unwrap_or(default.0.to_owned());
        Ok(Self { key, value, kind })
    }

    pub fn is_set(&self) -> bool {
        !self.value.is_empty()
    }

    /// A property of the message that does not exist is `null`.
    pub async fn read<N: FlowNodeBehavior>(&self, node: &N, msg: &MsgHandle) -> Result<Variant> {
        let msg = msg.read().await;
        if matches!(self.kind, RedPropertyType::Msg) {
            return Ok(msg.get_nav_stripped(&self.value).cloned().unwrap_or(Variant::Null));
        }
        let flow = node.flow();
        evaluate_raw_node_property(&self.value, self.kind, Some(node), flow.as_ref(), Some(&msg)).await
    }

    /// A text. An object or an array is JSON text. No value is an error.
    pub async fn read_text<N: FlowNodeBehavior>(&self, node: &N, msg: &MsgHandle) -> Result<String> {
        match as_text(&self.read(node, msg).await?)? {
            Some(text) if !text.trim().is_empty() => Ok(text),
            _ => Err(invalid(format!("the {} is empty", self.key))),
        }
    }
}

/// The text that a model reads for a value. `None`: no value.
pub fn as_text(value: &Variant) -> Result<Option<String>> {
    Ok(match value {
        Variant::Null => None,
        Variant::String(text) => Some(text.clone()),
        Variant::Bytes(data) => Some(
            std::str::from_utf8(data).map_err(|_| invalid("a buffer that is not UTF-8 text is not supported"))?.into(),
        ),
        value => Some(serde_json::to_string(value)?),
    })
}

/// The loop of a node that works on one message at a time. A stop drops the work, which closes its
/// connections.
pub async fn work_forever<N, F, Fut>(node: &N, stop: &CancellationToken, work: F)
where
    N: FlowNodeBehavior,
    F: Fn(MsgHandle) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    while !stop.is_cancelled() {
        with_uow(node, stop.clone(), |_, msg| async {
            tokio::select! {
                result = work(msg) => result,
                _ = stop.cancelled() => Err(invalid("the node stopped before the end of the call")),
            }
        })
        .await;
    }
}

/// Send `msg` with a new payload and the property `ai`.
pub async fn send_answer<N: FlowNodeBehavior>(
    node: &N,
    msg: &MsgHandle,
    payload: Variant,
    ai: Value,
    stop: &CancellationToken,
) -> Result<()> {
    let mut msg = msg.read().await.clone();
    msg.set("payload".to_owned(), payload);
    msg.set("ai".to_owned(), Variant::from(ai));
    send_one(node, Envelope { port: 0, msg: MsgHandle::new(msg) }, stop).await
}
