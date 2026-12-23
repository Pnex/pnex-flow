use std::sync::Arc;
use tokio::sync::broadcast::error::RecvError;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug)]
#[flow_node("websocket in", red_name = "websocket")]
struct WebSocketInNode {
    base: BaseFlowNodeState,
    endpoint_id: Option<String>,
}

impl WebSocketInNode {
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let endpoint_id = super::websocket_session::endpoint_id(&config.rest);
        Ok(Box::new(WebSocketInNode { base: state, endpoint_id }))
    }

    async fn receive_endpoint_messages(self: Arc<Self>, stop_token: CancellationToken) {
        let Some(engine) = self.engine() else { return };
        let Some(endpoint_id) = &self.endpoint_id else {
            self.report_error("websocket.errors.missing-conf".to_owned(), MsgHandle::default(), stop_token).await;
            return;
        };
        let Some(endpoint) = engine.request_sessions().get_endpoint(endpoint_id) else {
            self.report_error(
                format!("websocket.errors.missing-conf: {endpoint_id}"),
                MsgHandle::default(),
                stop_token,
            )
            .await;
            return;
        };
        let mut messages = endpoint.subscribe_incoming();
        while !stop_token.is_cancelled() {
            let message = tokio::select! {
                _ = stop_token.cancelled() => break,
                result = messages.recv() => match result {
                    Ok(message) => message,
                    Err(RecvError::Lagged(skipped)) => {
                        log::warn!("WebSocket in: the flow is too slow, {skipped} messages are lost");
                        continue;
                    }
                    Err(RecvError::Closed) => break,
                },
            };
            let session_id = message.session_id;
            let payload = match message.message {
                Message::Text(text) => {
                    let text = text.to_string();
                    if endpoint.wholemsg() {
                        serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .map(Variant::from)
                            .unwrap_or_else(|| Variant::String(text))
                    } else {
                        Variant::String(text)
                    }
                }
                Message::Binary(data) => Variant::Array(
                    data.into_iter().map(|byte| Variant::Number(serde_json::Number::from(byte))).collect(),
                ),
                _ => continue,
            };
            let msg = if endpoint.wholemsg() && payload.is_object() {
                MsgHandle::with_body(payload)
            } else {
                MsgHandle::with_payload(payload)
            };
            if let Some(id) = session_id {
                msg.write()
                    .await
                    .as_variant_object_mut()
                    .insert("_session".into(), Variant::from(serde_json::json!({"type":"websocket", "id":id})));
            }
            let _ = self.fan_out_one(Envelope { port: 0, msg }, stop_token.clone()).await;
        }
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for WebSocketInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        self.receive_endpoint_messages(stop_token).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// More messages than the endpoint keeps: the oldest are lost, and the node still receives.
    #[tokio::test]
    async fn a_burst_does_not_stop_the_node() {
        // As the editor saves the nodes of a client: `server` is empty.
        let engine = crate::runtime::engine::build_test_engine(json!([
            {"id":"100", "type":"tab"},
            {"id":"1", "type":"websocket-client", "path":"ws://127.0.0.1:1/ws"},
            {"id":"2", "type":"websocket in", "z":"100", "server":"", "client":"1", "wires":[["3"]]},
            {"id":"3", "type":"test-once", "z":"100"}
        ]))
        .unwrap();
        engine.start().await.unwrap();
        let endpoint = engine.request_sessions().get_endpoint("1").unwrap();
        let second = std::time::Duration::from_secs(1);
        // The node subscribes in its own task: wait for its first message.
        let first = async {
            loop {
                endpoint.publish_incoming(Message::Text("first".into()));
                let msgs = engine.inject_and_collect(1, second / 50, vec![]).await;
                if msgs.is_ok_and(|msgs| !msgs.is_empty()) {
                    break;
                }
            }
        };
        tokio::time::timeout(second * 5, first).await.unwrap();
        for i in 0..300 {
            endpoint.publish_incoming(Message::Text(i.to_string().into()));
        }
        engine.inject_and_collect(250, second * 5, vec![]).await.expect("the messages after the lost ones");
        engine.stop().await.unwrap();
    }
}
