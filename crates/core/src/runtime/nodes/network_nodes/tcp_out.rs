use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use serde::Deserialize;

use super::tcp_stream::{TcpIo, TcpTls, payload_bytes};
use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
enum TcpOutMode {
    #[serde(rename = "client")]
    #[default]
    Client,
    #[serde(rename = "reply")]
    Reply,
    #[serde(rename = "server")]
    Server,
}

#[derive(Debug)]
#[flow_node("tcp out", red_name = "tcpout")]
struct TcpOutNode {
    base: BaseFlowNodeState,
    config: TcpOutNodeConfig,
    connections: Arc<Mutex<HashMap<String, Arc<Mutex<TcpIo>>>>>,
    tls: TcpTls,
}

impl TcpOutNode {
    fn build(
        flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let tcp_config = TcpOutNodeConfig::deserialize(&config.rest)?;
        let tls = TcpTls::new(flow, tcp_config.tls.as_deref());
        let node =
            TcpOutNode { base: state, config: tcp_config, connections: Arc::new(Mutex::new(HashMap::new())), tls };
        Ok(Box::new(node))
    }
}

#[derive(Deserialize, Debug)]
struct TcpOutNodeConfig {
    /// Host to connect to (client mode)
    host: Option<String>,

    /// Port to connect to (client mode) or bind to (server mode)
    #[serde(deserialize_with = "crate::runtime::model::json::deser::str_to_option_u16")]
    port: Option<u16>,

    /// Whether to use base64 encoding
    #[serde(default)]
    base64: bool,

    /// Whether to close connection after sending (for client mode)
    #[serde(default, rename = "end", alias = "doend")]
    doend: bool,

    /// The `tls-config` node
    tls: Option<String>,

    /// Mode: client, reply, or server
    #[serde(default, rename = "beserver")]
    mode: TcpOutMode,
}

impl TcpOutNode {
    fn get_payload_bytes(&self, payload: &Variant) -> crate::Result<Vec<u8>> {
        match payload {
            Variant::String(s) if self.config.base64 => {
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, s)
                    .map_err(|e| crate::PnexFlowError::InvalidOperation(format!("Invalid base64 payload: {e}")).into())
            }
            _ => payload_bytes(payload),
        }
    }

    async fn process_client_message(&self, msg: MsgHandle, stop_token: CancellationToken) -> crate::Result<()> {
        let msg_guard = msg.read().await;

        if msg_guard.get("payload").is_none_or(Variant::is_null) {
            log::warn!("TCP out: No payload to send");
            return Ok(());
        }

        let payload = msg_guard.get("payload").unwrap();
        let data = self.get_payload_bytes(payload)?;

        let host = self.config.host.as_deref().filter(|host| !host.is_empty()).unwrap_or("localhost");
        let port = self.config.port.unwrap_or(0);

        if port == 0 {
            return Err(
                crate::PnexFlowError::InvalidOperation("Port must be specified for client mode".to_string()).into()
            );
        }

        let remote_addr = format!("{host}:{port}");
        let connection_key = remote_addr.clone();

        // Get or create connection
        let stream = {
            let mut connections = self.connections.lock().await;
            if let Some(existing_stream) = connections.get(&connection_key) {
                existing_stream.clone()
            } else {
                match self.tls.connect(host, port, &stop_token).await {
                    Ok((new_stream, _)) => {
                        let stream_arc = Arc::new(Mutex::new(new_stream));
                        connections.insert(connection_key.clone(), stream_arc.clone());
                        log::info!("TCP out: Connected to {remote_addr}");
                        stream_arc
                    }
                    Err(e) => {
                        return Err(crate::PnexFlowError::InvalidOperation(format!(
                            "Failed to connect to {remote_addr}: {e}"
                        ))
                        .into());
                    }
                }
            }
        };

        // Send data
        {
            let mut stream = stream.lock().await;
            if let Err(e) = stream.write_all(&data).await {
                // Remove failed connection
                let mut connections = self.connections.lock().await;
                connections.remove(&connection_key);
                return Err(crate::PnexFlowError::InvalidOperation(format!("Failed to send data: {e}")).into());
            }

            if let Err(e) = stream.flush().await {
                log::warn!("TCP out: Failed to flush: {e}");
            }

            if self.config.doend {
                if let Err(e) = stream.shutdown().await {
                    log::warn!("TCP out: Failed to shutdown: {e}");
                }
                let mut connections = self.connections.lock().await;
                connections.remove(&connection_key);
            }
        }

        Ok(())
    }

    async fn process_reply_message(&self, msg: MsgHandle, _stop_token: CancellationToken) -> crate::Result<()> {
        let msg_guard = msg.read().await;

        // Check for session information
        let session_id = if let Some(session) = msg_guard.get("_session") {
            if let Some(session_obj) = session.as_object() {
                if let Some(session_type) = session_obj.get("type") {
                    if session_type.as_str() == Some("tcp") {
                        session_obj.get("id").and_then(|id| id.as_str()).map(|s| s.to_string())
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if session_id.is_none() {
            log::warn!("TCP out: Reply mode requires _session information");
            return Ok(());
        }

        let session_id = session_id.unwrap();
        if let Some(engine) = self.engine()
            && let Some(session) = engine.request_sessions().get::<super::tcp_session::TcpSession>(&session_id)
        {
            if msg_guard.get("reset").is_some_and(|value| value.as_bool() == Some(true) || value.as_str().is_some()) {
                engine.request_sessions().remove(&session_id);
                return Ok(());
            }
            if let Some(payload) = msg_guard.get("payload").filter(|payload| !payload.is_null()) {
                let data = self.get_payload_bytes(payload)?;
                tokio::select! {
                    _ = session.cancel.cancelled() => return Err(crate::PnexFlowError::InvalidOperation("TCP session closed".into()).into()),
                    result = session.sender.send(data) => result.map_err(|_| crate::PnexFlowError::InvalidOperation("TCP session closed".into()))?,
                }
            }
            return Ok(());
        }

        // Check for reset command
        if let Some(reset) = msg_guard.get("reset")
            && (reset.as_bool().unwrap_or(false) || reset.as_str().is_some())
        {
            let mut connections = self.connections.lock().await;
            connections.remove(&session_id);
            log::info!("TCP out: Connection {session_id} reset");
            return Ok(());
        }

        if msg_guard.get("payload").is_none_or(Variant::is_null) {
            log::warn!("TCP out: No payload to send in reply mode");
            return Ok(());
        }

        let payload = msg_guard.get("payload").unwrap();
        let data = self.get_payload_bytes(payload)?;

        // Find the connection by session ID
        let stream = {
            let connections = self.connections.lock().await;
            connections.get(&session_id).cloned()
        };

        if let Some(stream) = stream {
            let mut stream = stream.lock().await;
            if let Err(e) = stream.write_all(&data).await {
                log::error!("TCP out: Failed to send reply: {e}");
                let mut connections = self.connections.lock().await;
                connections.remove(&session_id);
            } else if let Err(e) = stream.flush().await {
                log::warn!("TCP out: Failed to flush reply: {e}");
            }
        } else {
            log::warn!("TCP out: Connection {session_id} not found for reply");
        }

        Ok(())
    }

    async fn process_server_message(&self, msg: MsgHandle, _stop_token: CancellationToken) -> crate::Result<()> {
        let msg_guard = msg.read().await;

        if msg_guard.get("payload").is_none_or(Variant::is_null) {
            log::warn!("TCP out: No payload to send in server mode");
            return Ok(());
        }

        let payload = msg_guard.get("payload").unwrap();
        let data = self.get_payload_bytes(payload)?;

        // Send to all connected clients
        let connections = {
            let connections = self.connections.lock().await;
            connections.clone()
        };

        let mut failed_connections = Vec::new();

        for (connection_id, stream) in connections {
            let mut stream = stream.lock().await;
            if let Err(e) = stream.write_all(&data).await {
                log::warn!("TCP out: Failed to send to connection {connection_id}: {e}");
                failed_connections.push(connection_id);
            } else if self.config.doend {
                if let Err(e) = stream.shutdown().await {
                    log::warn!("TCP out: Failed to shutdown connection {connection_id}: {e}");
                }
                failed_connections.push(connection_id);
            } else if let Err(e) = stream.flush().await {
                log::warn!("TCP out: Failed to flush connection {connection_id}: {e}");
            }
        }

        // Remove failed connections
        if !failed_connections.is_empty() {
            let mut connections = self.connections.lock().await;
            for connection_id in failed_connections {
                connections.remove(&connection_id);
            }
        }

        Ok(())
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for TcpOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        match self.config.mode {
            TcpOutMode::Server => {
                // Start server and handle incoming connections
                let port = self.config.port.unwrap_or(0);
                let server = match self.tls.listen(self.config.host.as_deref(), port).await {
                    Ok(server) => server,
                    Err(e) => {
                        let error = format!("tcpin.errors.cannot-listen: port {port}: {e}");
                        self.report_error_text(error, stop_token).await;
                        return;
                    }
                };
                let port = server.listener.local_addr().map_or(port, |addr| addr.port());
                log::info!("TCP out: Server listening on port {port}");

                let connections = self.connections.clone();
                let accept_token = stop_token.clone();
                tokio::spawn(async move {
                    let mut counter = 0u64;
                    loop {
                        let incoming = tokio::select! {
                            _ = accept_token.cancelled() => break,
                            accepted = server.accept() => accepted,
                        };
                        let remote_addr = incoming.peer;
                        counter += 1;
                        let session_id = format!("tcp_out_server_{port}_{counter}");
                        let connections = connections.clone();
                        let stop_token = accept_token.clone();
                        tokio::spawn(async move {
                            let stream = tokio::select! {
                                _ = stop_token.cancelled() => return,
                                stream = incoming.handshake() => stream,
                            };
                            match stream {
                                Ok(stream) => {
                                    log::info!("TCP out: New connection from {remote_addr} ({session_id})");
                                    connections.lock().await.insert(session_id, Arc::new(Mutex::new(stream)));
                                }
                                Err(e) => log::error!("TCP out: Handshake with {remote_addr} failed: {e}"),
                            }
                        });
                    }
                });

                // Process messages
                while !stop_token.is_cancelled() {
                    let self_clone = self.clone();
                    let stop_token_clone = stop_token.clone();
                    with_uow(self_clone.as_ref(), stop_token_clone.clone(), |node, msg| async move {
                        node.process_server_message(msg, stop_token_clone).await
                    })
                    .await;
                }
            }
            TcpOutMode::Client => {
                while !stop_token.is_cancelled() {
                    let self_clone = self.clone();
                    let stop_token_clone = stop_token.clone();
                    with_uow(self_clone.as_ref(), stop_token_clone.clone(), |node, msg| async move {
                        node.process_client_message(msg, stop_token_clone).await
                    })
                    .await;
                }
            }
            TcpOutMode::Reply => {
                while !stop_token.is_cancelled() {
                    let self_clone = self.clone();
                    let stop_token_clone = stop_token.clone();
                    with_uow(self_clone.as_ref(), stop_token_clone.clone(), |node, msg| async move {
                        node.process_reply_message(msg, stop_token_clone).await
                    })
                    .await;
                }
            }
        }

        log::info!("TCP out: Node stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tcp_stream::test_tls;
    use super::*;
    use crate::runtime::engine::build_test_engine;
    use serde_json::json;
    use std::time::Duration;
    use tokio::io::AsyncReadExt;

    /// The node as the editor saves it: `end` closes the connection after each message.
    #[tokio::test]
    async fn an_editor_client_sends_over_tls_and_closes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let engine = build_test_engine(json!([
            {"id": "100", "type": "tab"},
            test_tls::node(),
            {"id": "1", "z": "100", "type": "tcp out", "host": "127.0.0.1", "beserver": "client", "base64": false,
             "port": listener.local_addr().unwrap().port().to_string(), "end": true, "tls": "9", "wires": []},
        ]))
        .unwrap();
        engine.start().await.unwrap();
        for payload in [Variant::Bytes(b"hello".to_vec()), Variant::from(json!(42))] {
            let expected = payload_bytes(&payload).unwrap();
            let msg = MsgHandle::with_payload(payload);
            engine.inject_msg(&"1".parse().unwrap(), msg, CancellationToken::new()).await.unwrap();
            let receive = tokio::time::timeout(Duration::from_secs(5), async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = test_tls::acceptor().accept(stream).await.unwrap();
                let mut received = Vec::new();
                stream.read_to_end(&mut received).await.unwrap();
                received
            });
            assert_eq!(receive.await.expect("the end of the connection"), expected);
        }
        engine.stop().await.unwrap();
    }

    #[tokio::test]
    async fn an_unknown_tls_config_never_sends_plain_text() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let engine = build_test_engine(json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "z": "100", "type": "tcp out", "host": "127.0.0.1", "beserver": "client", "port": port.to_string(),
             "tls": "9", "wires": []},
        ]))
        .unwrap();
        let node = engine.find_flow_node_by_id(&"1".parse().unwrap()).unwrap();
        let node = node.as_any().downcast_ref::<TcpOutNode>().unwrap();
        let sent = node
            .process_client_message(MsgHandle::with_payload(Variant::String("x".into())), CancellationToken::new())
            .await;
        assert!(sent.unwrap_err().to_string().contains("tls-config"));
    }
}
