use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use serde::Deserialize;

use super::tcp_stream::{TcpIo, TcpTls};
use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
enum DataType {
    #[serde(rename = "utf8")]
    Utf8,
    #[serde(rename = "base64")]
    Base64,
    #[serde(rename = "buffer")]
    #[default]
    Buffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
enum DataMode {
    #[serde(rename = "stream")]
    #[default]
    Stream,
    #[serde(rename = "single")]
    Single,
}

#[derive(Debug)]
#[flow_node("tcp in", red_name = "tcpin")]
struct TcpInNode {
    base: BaseFlowNodeState,
    config: TcpInNodeConfig,
    tls: TcpTls,
}

impl TcpInNode {
    fn build(
        flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let mut tcp_config = TcpInNodeConfig::deserialize(&config.rest)?;
        // Upstream: the editor stores `\n`, `\r` and `\t` as text.
        tcp_config.newline =
            tcp_config.newline.map(|n| n.replace("\\n", "\n").replace("\\r", "\r").replace("\\t", "\t"));
        let tls = TcpTls::new(flow, tcp_config.tls.as_deref());
        let node = TcpInNode { base: state, config: tcp_config, tls };
        Ok(Box::new(node))
    }
}

#[derive(Deserialize, Debug)]
struct TcpInNodeConfig {
    /// Host to connect to (client mode) or bind to (server mode)
    host: Option<String>,

    /// Port to connect to (client mode) or bind to (server mode)
    #[serde(deserialize_with = "crate::runtime::model::json::deser::str_to_option_u16")]
    port: Option<u16>,

    /// Topic for messages
    topic: Option<String>,

    /// Data mode - stream or single
    #[serde(default)]
    datamode: DataMode,

    /// Data type for received data
    #[serde(default)]
    datatype: DataType,

    /// Newline character for splitting messages
    newline: Option<String>,

    /// Whether to trim messages
    #[serde(default)]
    trim: bool,

    /// Whether to act as server (true) or client (false)
    #[serde(default, deserialize_with = "is_server")]
    server: bool,

    /// The `tls-config` node
    tls: Option<String>,
}

/// Upstream: `(typeof n.server == 'boolean') ? n.server : (n.server == "server")`.
fn is_server<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(value == "server"))
}

impl TcpInNode {
    async fn create_message(&self, data: &[u8], remote_addr: SocketAddr, session_id: String) -> MsgHandle {
        let payload = match self.config.datatype {
            DataType::Utf8 => match String::from_utf8(data.to_vec()) {
                Ok(s) => Variant::String(s),
                Err(_) => {
                    log::warn!("TCP in: Invalid UTF-8 data received");
                    Variant::String(String::from_utf8_lossy(data).to_string())
                }
            },
            DataType::Base64 => {
                Variant::String(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data))
            }
            DataType::Buffer => {
                // Return as array of numbers (like Node.js Buffer)
                let bytes: Vec<Variant> = data.iter().map(|&b| Variant::Number(serde_json::Number::from(b))).collect();
                Variant::Array(bytes)
            }
        };

        let mut body = VariantObjectMap::new();
        body.insert("payload".to_string(), payload);

        if let Some(topic) = &self.config.topic {
            body.insert("topic".to_string(), Variant::String(topic.clone()));
        }

        body.insert("ip".to_string(), Variant::String(remote_addr.ip().to_string()));
        body.insert("port".to_string(), Variant::Number(serde_json::Number::from(remote_addr.port())));

        // Add session information for connection tracking
        let mut session = VariantObjectMap::new();
        session.insert("type".to_string(), Variant::String("tcp".to_string()));
        session.insert("id".to_string(), Variant::String(session_id));
        body.insert("_session".to_string(), Variant::Object(session));

        MsgHandle::with_properties(body)
    }

    async fn handle_connection(
        &self,
        stream: TcpIo,
        remote_addr: SocketAddr,
        session_id: String,
        stop_token: CancellationToken,
    ) {
        log::info!("TCP in: New connection from {remote_addr}");

        let Some(engine) = self.engine() else { return };
        let cancel = stop_token.child_token();
        let (sender, mut writes) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
        let session = Arc::new(super::tcp_session::TcpSession { sender, cancel: cancel.clone() });
        if let Err(error) = engine.request_sessions().register(session_id.clone(), session) {
            log::error!("TCP session registration failed: {error}");
            return;
        }
        let _registration = engine.request_sessions().registration(session_id.clone());
        let (mut reader, mut write) = tokio::io::split(stream);
        let mut buffer = Vec::new();
        let writer_cancel = cancel.clone();
        let mut writer = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = writer_cancel.cancelled() => break,
                    data = writes.recv() => match data {
                        Some(data) => if write.write_all(&data).await.is_err() { break; },
                        None => break,
                    }
                }
            }
            writer_cancel.cancel();
            let _ = write.shutdown().await;
        });
        let stop_token = cancel;

        loop {
            tokio::select! {
                _ = stop_token.cancelled() => {
                    log::debug!("TCP in: Connection handler cancelled");
                    break;
                }
                result = self.read_data(&mut reader, &mut buffer) => {
                    match result {
                        Ok(Some(data)) => {
                            if !data.is_empty() {
                                let msg = self.create_message(&data, remote_addr, session_id.clone()).await;
                                if let Err(e) = self.fan_out_one(Envelope { port: 0, msg }, stop_token.clone()).await {
                                    log::error!("TCP in: Failed to send message: {e}");
                                    break;
                                }
                            }
                        }
                        Ok(None) => {
                            // Connection closed normally
                            log::info!("TCP in: Connection from {remote_addr} closed");
                            break;
                        }
                        Err(e) => {
                            log::error!("TCP in: Error reading from {remote_addr}: {e}");
                            break;
                        }
                    }
                }
            }
        }

        // Send any remaining buffer data if in single mode
        if matches!(self.config.datamode, DataMode::Single) && !buffer.is_empty() {
            let msg = self.create_message(&buffer, remote_addr, session_id.clone()).await;
            if let Err(e) = self.fan_out_one(Envelope { port: 0, msg }, stop_token.clone()).await {
                log::error!("TCP in: Failed to send final message: {e}");
            }
        }
        // The writer tells the peer the end: TLS has its own message for it.
        stop_token.cancel();
        if tokio::time::timeout(tokio::time::Duration::from_secs(1), &mut writer).await.is_err() {
            writer.abort();
        }
    }

    async fn read_data(
        &self,
        reader: &mut (impl AsyncRead + Unpin),
        buffer: &mut Vec<u8>,
    ) -> Result<Option<Vec<u8>>, std::io::Error> {
        match self.config.datamode {
            DataMode::Stream => {
                if let Some(newline) = &self.config.newline
                    && !newline.is_empty()
                    && matches!(self.config.datatype, DataType::Utf8)
                {
                    let delimiter = newline.as_bytes();
                    loop {
                        if let Some(index) = buffer.windows(delimiter.len()).position(|part| part == delimiter) {
                            let end = index + delimiter.len();
                            let mut message = buffer.drain(..end).collect::<Vec<_>>();
                            message.truncate(index);
                            // Upstream `trim` puts the delimiter back.
                            if self.config.trim {
                                message.extend_from_slice(delimiter);
                            }
                            return Ok(Some(message));
                        }
                        let mut temp_buf = [0u8; 4096];
                        let bytes_read = reader.read(&mut temp_buf).await?;
                        if bytes_read == 0 {
                            return if buffer.is_empty() { Ok(None) } else { Ok(Some(std::mem::take(buffer))) };
                        }
                        buffer.extend_from_slice(&temp_buf[..bytes_read]);
                    }
                }

                // Read available data for stream mode
                let mut temp_buf = [0u8; 4096];
                let bytes_read = reader.read(&mut temp_buf).await?;
                if bytes_read == 0 {
                    return Ok(None); // EOF
                }

                Ok(Some(temp_buf[..bytes_read].to_vec()))
            }
            DataMode::Single => {
                // Accumulate all data until connection closes
                let mut temp_buf = [0u8; 4096];
                let bytes_read = reader.read(&mut temp_buf).await?;
                if bytes_read == 0 {
                    return Ok(None); // EOF
                }

                buffer.extend_from_slice(&temp_buf[..bytes_read]);
                // Continue reading without returning data yet
                Ok(Some(Vec::new())) // Return empty to continue accumulating
            }
        }
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for TcpInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        if self.config.server {
            // Server mode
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
            log::info!("TCP in: Server listening on port {port}");

            let mut counter = 0u64;
            loop {
                let incoming = tokio::select! {
                    _ = stop_token.cancelled() => break,
                    accepted = server.accept() => accepted,
                };
                let remote_addr = incoming.peer;
                counter += 1;
                let session_id = format!("tcp_server_{port}_{counter}");
                let node = self.clone();
                let stop_token = stop_token.clone();
                tokio::spawn(async move {
                    let stream = tokio::select! {
                        _ = stop_token.cancelled() => return,
                        stream = incoming.handshake() => stream,
                    };
                    match stream {
                        Ok(stream) => node.handle_connection(stream, remote_addr, session_id, stop_token).await,
                        Err(e) => log::error!("TCP in: Handshake with {remote_addr} failed: {e}"),
                    }
                });
            }

            log::info!("TCP in: Server stopped listening on port {port}");
        } else {
            // Client mode
            let host = self.config.host.as_deref().filter(|host| !host.is_empty()).unwrap_or("localhost");
            let port = self.config.port.unwrap_or(0);

            if port == 0 {
                log::error!("TCP in: Port must be specified for client mode");
                return;
            }

            let remote_addr = format!("{host}:{port}");
            let mut reconnect_delay = tokio::time::Duration::from_secs(1);
            const MAX_RECONNECT_DELAY: tokio::time::Duration = tokio::time::Duration::from_secs(30);

            let connection_counter = Arc::new(Mutex::new(0u64));

            while !stop_token.is_cancelled() {
                log::info!("TCP in: Attempting to connect to {remote_addr}");

                match self.tls.connect(host, port, &stop_token).await {
                    Ok((stream, peer)) => {
                        let mut counter = connection_counter.lock().await;
                        *counter += 1;
                        let session_id = format!("tcp_client_{}_{}", self.id(), *counter);
                        drop(counter);

                        log::info!("TCP in: Connected to {remote_addr}");
                        reconnect_delay = tokio::time::Duration::from_secs(1); // Reset delay on successful connection

                        self.handle_connection(stream, peer, session_id, stop_token.clone()).await;

                        if stop_token.is_cancelled() {
                            break;
                        }

                        log::info!("TCP in: Connection to {remote_addr} lost, will reconnect");
                    }
                    Err(_) if stop_token.is_cancelled() => break,
                    Err(e) => {
                        log::error!("TCP in: Failed to connect to {remote_addr}: {e}");
                    }
                }

                // Wait before reconnecting, with exponential backoff
                tokio::select! {
                    _ = stop_token.cancelled() => break,
                    _ = tokio::time::sleep(reconnect_delay) => {
                        reconnect_delay = std::cmp::min(reconnect_delay * 2, MAX_RECONNECT_DELAY);
                    }
                }
            }

            log::info!("TCP in: Client stopped");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tcp_stream::test_tls;
    use super::*;
    use crate::runtime::engine::build_test_engine;
    use serde_json::json;
    use std::time::Duration;

    /// The node as the editor saves it: `server` is a text, `host` is empty.
    #[tokio::test]
    async fn an_editor_tls_server_receives_over_tls_only() {
        let port = test_tls::free_port().await;
        let engine = build_test_engine(json!([
            {"id": "100", "type": "tab"},
            test_tls::node(),
            {"id": "1", "z": "100", "type": "tcp in", "server": "server", "host": "", "port": port.to_string(),
             "datamode": "stream", "datatype": "utf8", "newline": "", "tls": "9", "wires": [["2"]]},
            {"id": "2", "z": "100", "type": "test-once"},
        ]))
        .unwrap();
        engine.start().await.unwrap();
        let mut plain = loop {
            match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                Ok(stream) => break stream,
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        };
        plain.write_all(b"plain").await.unwrap();
        let send = async {
            let mut stream = test_tls::connect(port).await;
            stream.write_all(b"hello").await.unwrap();
            stream.flush().await.unwrap();
            stream
        };
        let (msgs, _stream) = tokio::join!(engine.inject_and_collect(1, Duration::from_secs(5), vec![]), send);
        assert_eq!(msgs.unwrap()[0]["payload"], Variant::String("hello".into()));
        engine.stop().await.unwrap();
    }
}
