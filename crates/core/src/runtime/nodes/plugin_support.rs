//! What the node plug-ins share: the properties of a node, its configuration node, its status and the
//! loop of an input node.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::network_nodes::{TlsOptions, tls_options};
use super::*;
use crate::runtime::engine::WeakEngine;

/// Time between two connection attempts of an input node.
pub const RETRY_DELAY: Duration = Duration::from_secs(5);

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_unknown_choice_is_an_error() {
        assert_eq!(choice(&json!({}), "acks", &["all", "1"]).unwrap(), "all");
        assert_eq!(choice(&json!({"acks": 1}), "acks", &["all", "1"]).unwrap(), "1");
        assert!(choice(&json!({"acks": "2"}), "acks", &["all", "1"]).is_err());
    }
}
