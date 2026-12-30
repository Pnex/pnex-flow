use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::sync::broadcast::error::RecvError;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async_tls, tungstenite::Message};
use tokio_util::sync::CancellationToken;

use serde::Deserialize;

use super::http_request::client::{Io, Proxy, open};
use super::proxy_helper::{ProxyOptions, ProxyUrlInput, get_proxy_for_url};
use crate::runtime::engine::Engine;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

type ClientWebSocketStream = WebSocketStream<MaybeTlsStream<Box<dyn Io>>>;

#[derive(Debug)]
#[global_node("websocket-client", red_name = "websocket")]
struct WebSocketClientNode {
    base: BaseGlobalNodeState,
    task: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    config: WebSocketClientConfig,
    proxy_options: ProxyOptions,
    endpoint: Arc<super::websocket_session::WebSocketEndpoint>,
}

#[derive(Deserialize, Debug)]
struct WebSocketClientConfig {
    /// WebSocket server URL
    #[serde(default)]
    url: String,

    /// Path for WebSocket endpoint (will be appended to URL if not already included)
    #[serde(default = "default_path")]
    path: String,

    /// Whether to send whole message or just payload
    #[serde(default, deserialize_with = "super::websocket_session::deserialize_wholemsg")]
    wholemsg: bool,

    /// Auto-reconnect
    #[serde(default = "default_auto_reconnect")]
    reconnect: bool,

    /// Reconnect interval in seconds
    #[serde(default = "default_reconnect_interval")]
    reconnect_interval: u64,

    /// Connection timeout in seconds
    #[serde(default = "default_timeout")]
    timeout: u64,

    /// Subprotocol to request
    subprotocol: Option<String>,
}

fn default_path() -> String {
    "/ws".to_string()
}

fn default_auto_reconnect() -> bool {
    true
}

/// Upstream: "try to reconnect every 3 secs".
fn default_reconnect_interval() -> u64 {
    3
}

fn default_timeout() -> u64 {
    30
}

impl WebSocketClientNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn GlobalNodeBehavior>> {
        super::websocket_session::validate_options(&config.rest, false)?;
        let ws_config = WebSocketClientConfig::deserialize(&config.rest)?;
        let endpoint = engine.request_sessions().register_endpoint(config.id.to_string())?;
        endpoint.set_wholemsg(ws_config.wholemsg);
        let state = BaseGlobalNodeState {
            id: config.id,
            name: config.name.clone(),
            type_str: "websocket-client",
            ordering: config.ordering,
            disabled: config.disabled,
            context: engine.get_context_manager().new_context(None, config.id.to_string()),
        };
        Ok(Box::new(Self {
            base: state,
            config: ws_config,
            proxy_options: super::http_request::read_proxy_options(options),
            endpoint,
            task: Mutex::new(None),
        }))
    }

    fn get_full_url(&self) -> String {
        if self.config.url.is_empty() {
            return self.config.path.clone();
        }
        let url = &self.config.url;
        if url.contains(&self.config.path) {
            url.clone()
        } else {
            format!("{}{}", url.trim_end_matches('/'), self.config.path)
        }
    }

    async fn connect(&self) -> crate::Result<ClientWebSocketStream> {
        let url = self.get_full_url();
        let mut request = url.as_str().into_client_request()?;
        if let Some(protocol) = &self.config.subprotocol {
            let protocols = protocol.split(',').map(str::trim).collect::<Vec<_>>().join(", ");
            if !protocols.is_empty() {
                request.headers_mut().insert("Sec-WebSocket-Protocol", protocols.parse()?);
            }
        }
        // Upstream asks for the proxy of an empty URL, so it never uses one (node-red#5250).
        let proxy_url = get_proxy_for_url(&ProxyUrlInput::Str(url.clone()), &self.proxy_options);
        let proxy = match proxy_url.as_str() {
            "" => None,
            _ => Some(Proxy::parse(&proxy_url, None).ok_or_else(|| {
                crate::PnexFlowError::invalid_operation("The URL of the proxy in the environment is not valid")
            })?),
        };
        let target = url::Url::parse(&url)?;
        let connect = async {
            let io = open(&target, proxy.as_ref()).await.map_err(|e| anyhow::anyhow!("{e}"))?;
            Ok::<_, anyhow::Error>(client_async_tls(request, io).await?)
        };
        let (stream, _) = tokio::time::timeout(Duration::from_secs(self.config.timeout), connect).await??;
        log::info!("WebSocket client: Connection established to {url}");
        Ok(stream)
    }

    /// Upstream `startconn`: a connection that ends for any reason is opened again.
    async fn keep_connected(&self, stop_token: CancellationToken) {
        loop {
            let connected = tokio::select! {
                _ = stop_token.cancelled() => return,
                connected = self.connect() => connected,
            };
            match connected {
                Ok(stream) => match self.process_connection(stream, &stop_token).await {
                    Ok(()) => log::info!("WebSocket client: Connection closed"),
                    Err(e) => log::error!("WebSocket client: Connection error: {e}"),
                },
                Err(e) => log::error!("WebSocket client: Failed to connect: {e}"),
            }
            if !self.config.reconnect {
                return;
            }
            tokio::select! {
                _ = stop_token.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(self.config.reconnect_interval)) => {}
            }
        }
    }

    /// Exchange messages until the peer closes, or the node stops.
    async fn process_connection(
        &self,
        mut stream: ClientWebSocketStream,
        stop_token: &CancellationToken,
    ) -> crate::Result<()> {
        let mut outgoing = self.endpoint.subscribe_outgoing();
        let session_id = ElementId::new().to_string();
        loop {
            tokio::select! {
                _ = stop_token.cancelled() => break,
                msg = stream.next() => match msg {
                    Some(Ok(message @ (Message::Text(_) | Message::Binary(_)))) => {
                        self.endpoint.publish_incoming_from(message, session_id.clone());
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    // tungstenite answers a ping itself.
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e.into()),
                },
                message = outgoing.recv() => match message {
                    Ok(message) if message.session_id.as_ref().is_some_and(|id| id != &session_id) => {}
                    Ok(message) => stream.send(message.message).await?,
                    Err(RecvError::Lagged(skipped)) => {
                        log::warn!("WebSocket client: too slow, {skipped} messages are not sent");
                    }
                    Err(RecvError::Closed) => break,
                },
            }
        }
        // The close frame, or the answer to the one of the peer.
        let _ = tokio::time::timeout(Duration::from_secs(1), stream.close(None)).await;
        Ok(())
    }
}

#[async_trait::async_trait]
impl GlobalNodeBehavior for WebSocketClientNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }

    async fn start(self: Arc<Self>, cancel: CancellationToken) -> crate::Result<()> {
        let node = self.clone();
        let token = cancel.clone();
        let task = tokio::spawn(async move { node.keep_connected(token).await });
        *self.task.lock().await = Some((cancel, task));
        Ok(())
    }

    async fn stop(&self) -> crate::Result<()> {
        if let Some((token, task)) = self.task.lock().await.take() {
            token.cancel();
            task.await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn loads_upstream_client_as_configuration_node_without_flow_id() {
        let engine = crate::runtime::engine::build_test_engine(json!([
            {"id":"100", "type":"tab"},
            {"id":"1", "type":"websocket-client", "path":"ws://127.0.0.1:1880/ws"}
        ]))
        .unwrap();
        assert!(engine.find_global_node_by_id(&"1".parse().unwrap()).is_some());
        assert!(engine.find_flow_node_by_id(&"1".parse().unwrap()).is_none());
    }

    #[test]
    fn accepts_upstream_path_and_wholemsg_configuration() {
        let config: WebSocketClientConfig = serde_json::from_value(json!({
            "path": "ws://127.0.0.1:1880/ws", "wholemsg": "true",
            "subprotocol": "testprotocol1, testprotocol2"
        }))
        .unwrap();
        assert_eq!(config.path, "ws://127.0.0.1:1880/ws");
        assert!(config.wholemsg);
        assert_eq!(config.subprotocol.as_deref(), Some("testprotocol1, testprotocol2"));
        let default: WebSocketClientConfig = serde_json::from_value(json!({
            "path": "ws://127.0.0.1:1880/ws"
        }))
        .unwrap();
        assert!(!default.wholemsg);
    }

    #[test]
    fn resolves_in_and_out_nodes_against_the_global_client_id() {
        let engine = crate::runtime::engine::build_test_engine(json!([
            {"id":"100", "type":"tab"},
            {"id":"1", "type":"websocket-client", "path":"ws://127.0.0.1:1880/ws"},
            {"id":"2", "type":"websocket in", "client":"1", "z":"100", "wires":[["3"]]},
            {"id":"3", "type":"websocket out", "client":"1", "z":"100"}
        ]))
        .unwrap();
        assert!(engine.find_global_node_by_id(&"1".parse().unwrap()).is_some());
        assert!(engine.find_flow_node_by_id(&"2".parse().unwrap()).is_some());
        assert!(engine.find_flow_node_by_id(&"3".parse().unwrap()).is_some());
    }

    #[tokio::test]
    async fn connects_again_after_the_server_closes_the_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let engine = crate::runtime::engine::build_test_engine(json!([
            {"id":"100", "type":"tab"},
            {"id":"1", "type":"websocket-client", "reconnect_interval":0,
             "path":format!("ws://{}/ws", listener.local_addr().unwrap())}
        ]))
        .unwrap();
        engine.start().await.unwrap();
        let connections = tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                socket.close(None).await.unwrap();
            }
        });
        connections.await.expect("a second connection");
        engine.stop().await.unwrap();
    }
}
