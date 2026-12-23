use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug)]
#[flow_node("websocket out", red_name = "websocket")]
struct WebSocketOutNode {
    base: BaseFlowNodeState,
    endpoint_id: Option<String>,
}

impl WebSocketOutNode {
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let endpoint_id = super::websocket_session::endpoint_id(&config.rest);
        Ok(Box::new(WebSocketOutNode { base: state, endpoint_id }))
    }

    async fn handle_input_message(&self, endpoint_id: &str, msg: MsgHandle) -> crate::Result<()> {
        let msg_guard = msg.read().await;
        let endpoint =
            self.engine().and_then(|engine| engine.request_sessions().get_endpoint(endpoint_id)).ok_or_else(|| {
                crate::PnexFlowError::InvalidOperation(format!("websocket.errors.missing-conf: {endpoint_id}"))
            })?;
        if !endpoint.wholemsg() && msg_guard.get("payload").is_none() {
            return Ok(());
        }
        let session_id = msg_guard
            .get("_session")
            .and_then(|value| value.as_object())
            .filter(|session| session.get("type").and_then(|value| value.as_str()) == Some("websocket"))
            .and_then(|session| session.get("id"))
            .and_then(|id| id.as_str())
            .map(str::to_owned);
        let payload = if endpoint.wholemsg() {
            let mut body = msg_guard.as_variant_object().clone();
            body.shift_remove("_session");
            Variant::Object(body)
        } else {
            msg_guard.get("payload").cloned().unwrap_or(Variant::Null)
        };
        let message = match payload {
            Variant::String(value) => Message::Text(value.into()),
            Variant::Bytes(value) => Message::Binary(value.into()),
            Variant::Array(values) => Message::Binary(
                values
                    .into_iter()
                    .filter_map(|value| value.as_number().and_then(|number| number.as_u64()).map(|v| v as u8))
                    .collect::<Vec<_>>()
                    .into(),
            ),
            value => Message::Text(serde_json::to_string(&value).unwrap_or_default().into()),
        };
        endpoint.publish_reply(message, session_id);
        Ok(())
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for WebSocketOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        let Some(endpoint_id) = &self.endpoint_id else {
            self.report_error("websocket.errors.missing-conf".to_owned(), MsgHandle::default(), stop_token).await;
            return;
        };

        while !stop_token.is_cancelled() {
            with_uow(self.as_ref(), stop_token.clone(), |node, msg| async move {
                node.handle_input_message(endpoint_id, msg).await
            })
            .await;
        }
    }
}
