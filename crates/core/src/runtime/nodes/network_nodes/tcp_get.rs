use dashmap::DashMap;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio::time::{Duration, timeout};
use tokio_util::sync::CancellationToken;

use serde::Deserialize;

use super::tcp_stream::{TcpIo, TcpTls, payload_bytes};
use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
enum TcpGetMode {
    #[serde(rename = "time")]
    #[default]
    Time,
    #[serde(rename = "count")]
    Count,
    #[serde(rename = "char")]
    Char,
    #[serde(rename = "sit")]
    Sit, // Stay connected
    #[serde(rename = "immed")]
    Immediate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
enum ReturnType {
    #[serde(rename = "buffer")]
    Buffer,
    #[serde(rename = "string")]
    #[default]
    String,
}

#[derive(Debug)]
struct PendingMsg {
    msg: MsgHandle,
    stop_token: CancellationToken,
}

/// The per-connection queue of messages waiting to be sent.
///
/// Node-RED's `enqueue` drops the **oldest** message once `tcpMsgQueueSize` is reached, so a
/// busy connection loses its stale requests rather than the one that just arrived. A bounded
/// `mpsc` cannot evict from the front, hence the explicit deque.
#[derive(Debug, Clone)]
struct MessageQueue {
    items: Arc<Mutex<std::collections::VecDeque<PendingMsg>>>,
    notify: Arc<tokio::sync::Notify>,
    capacity: usize,
}

impl MessageQueue {
    fn new(capacity: usize) -> Self {
        Self {
            items: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            notify: Arc::new(tokio::sync::Notify::new()),
            capacity,
        }
    }

    async fn push(&self, item: PendingMsg) {
        {
            let mut items = self.items.lock().await;
            if items.len() >= self.capacity {
                items.pop_front();
            }
            items.push_back(item);
        }
        self.notify.notify_one();
    }

    /// Everything that is waiting: upstream writes the whole queue as a single request.
    async fn drain(&self) -> Vec<PendingMsg> {
        self.items.lock().await.drain(..).collect()
    }

    async fn wait_for_item(&self) {
        self.notify.notified().await;
    }
}

#[derive(Debug, Clone)]
struct TcpClientEntry {
    kind: TcpClientKind,
    queue: MessageQueue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TcpClientKind {
    Sit,
    Queue,
}

#[derive(Debug)]
#[flow_node("tcp request", red_name = "tcpin")]
#[allow(dead_code)]
struct TcpGetNode {
    base: BaseFlowNodeState,
    config: TcpGetNodeConfig,
    clients: Arc<DashMap<String, TcpClientEntry>>,
    reconnect_time: u64,
    socket_timeout: Option<u64>,
    msg_queue_size: usize,
    tls: TcpTls,
}

impl TcpGetNode {
    async fn report_status(&self, text: String, count: Option<usize>, stop_token: CancellationToken) {
        use crate::runtime::nodes::StatusObject;
        let status = StatusObject {
            fill: Some(crate::runtime::nodes::StatusFill::Green),
            shape: Some(crate::runtime::nodes::StatusShape::Dot),
            text: Some(if let Some(c) = count { format!("{text}: {c}") } else { text }),
            ..Default::default()
        };
        use crate::runtime::nodes::FlowNodeBehavior;
        FlowNodeBehavior::report_status(self, status, stop_token.clone()).await;
    }

    async fn report_error(&self, err: String, stop_token: CancellationToken) {
        use crate::runtime::nodes::StatusObject;
        let status = StatusObject {
            fill: Some(crate::runtime::nodes::StatusFill::Red),
            shape: Some(crate::runtime::nodes::StatusShape::Ring),
            text: Some(err),
            ..Default::default()
        };
        use crate::runtime::nodes::FlowNodeBehavior;
        FlowNodeBehavior::report_status(self, status, stop_token.clone()).await;
    }
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let tcp_config = TcpGetNodeConfig::deserialize(&config.rest)?;
        // Node-RED unescapes the newline property when the node is created, so `"\\n"` in the
        // flow becomes a real newline. Upstream's `String.replace` only rewrites the first
        // occurrence of each escape.
        let mut tcp_config = tcp_config;
        if let Some(newline) = tcp_config.newline.as_mut() {
            *newline = newline.replacen("\\n", "\n", 1).replacen("\\r", "\r", 1).replacen("\\t", "\t", 1);
        }
        // Set defaults as in Node-RED: reconnect_time=10000, socket_timeout=None
        let reconnect_time = 10000;
        let socket_timeout = None;
        // Node-RED caps the per-connection queues with its `tcpMsgQueueSize` setting.
        let msg_queue_size = _flow.settings().tcp_msg_queue_size;
        let tls = TcpTls::new(_flow, tcp_config.tls.as_deref());
        let node = TcpGetNode {
            base: state,
            config: tcp_config,
            clients: Arc::new(DashMap::new()),
            reconnect_time,
            socket_timeout,
            msg_queue_size,
            tls,
        };
        Ok(Box::new(node))
    }
}

#[derive(Deserialize, Debug)]
struct TcpGetNodeConfig {
    /// Default server host
    server: Option<String>,

    /// Default port
    #[serde(deserialize_with = "crate::runtime::model::json::deser::str_to_option_u16")]
    port: Option<u16>,

    /// Output mode
    #[serde(default, rename = "out")]
    mode: TcpGetMode,

    /// Return type
    #[serde(default, rename = "ret")]
    return_type: ReturnType,

    /// Newline character for splitting messages
    newline: Option<String>,

    /// Whether to trim messages
    #[serde(default)]
    trim: bool,

    /// Split character or count (depending on mode)
    splitc: Option<String>,

    /// Connection timeout in milliseconds
    #[serde(default = "default_timeout")]
    timeout: u64,

    /// The `tls-config` node
    tls: Option<String>,
}

fn default_timeout() -> u64 {
    10000 // 10 seconds
}

impl TcpGetNode {
    fn parse_split_config(&self) -> (u32, u8) {
        let splitc = self.config.splitc.as_deref().unwrap_or("0");

        match self.config.mode {
            TcpGetMode::Count | TcpGetMode::Time => {
                let count = splitc.parse::<u32>().unwrap_or(0);
                (count, 0)
            }
            TcpGetMode::Char => {
                if splitc.starts_with('\\') {
                    let code = match splitc {
                        "\\n" => 0x0A,
                        "\\r" => 0x0D,
                        "\\t" => 0x09,
                        "\\e" => 0x1B,
                        "\\f" => 0x0C,
                        "\\0" => 0x00,
                        _ => {
                            if let Some(stripped) = splitc.strip_prefix("0x") {
                                u8::from_str_radix(stripped, 16).unwrap_or(0)
                            } else {
                                splitc.chars().next().unwrap_or('\0') as u8
                            }
                        }
                    };
                    (0, code)
                } else if let Some(stripped) = splitc.strip_prefix("0x") {
                    let code = u8::from_str_radix(stripped, 16).unwrap_or(0);
                    (0, code)
                } else {
                    let code = splitc.chars().next().unwrap_or('\0') as u8;
                    (0, code)
                }
            }
            _ => (0, 0),
        }
    }

    async fn create_response_message(&self, data: &[u8], original_msg: &MsgHandle) -> MsgHandle {
        match self.config.return_type {
            ReturnType::String => {
                // `newline` is a `stay connected` property: the other modes emit the response as
                // it arrives, without splitting or trimming it.
                let result = String::from_utf8_lossy(data).to_string();
                let original_guard = original_msg.read().await;
                let mut body = VariantObjectMap::new();
                for (key, value) in original_guard.as_variant_object().iter() {
                    body.insert(key.clone(), value.clone());
                }
                body.insert("payload".to_string(), Variant::String(result));
                drop(original_guard);
                MsgHandle::with_properties(body)
            }
            ReturnType::Buffer => {
                // Return as array of numbers (like Node.js Buffer)
                let bytes: Vec<Variant> = data.iter().map(|&b| Variant::Number(serde_json::Number::from(b))).collect();
                let original_guard = original_msg.read().await;
                let mut body = VariantObjectMap::new();
                for (key, value) in original_guard.as_variant_object().iter() {
                    body.insert(key.clone(), value.clone());
                }
                body.insert("payload".to_string(), Variant::Array(bytes));
                drop(original_guard);
                MsgHandle::with_properties(body)
            }
        }
    }

    async fn read_response(&self, stream: &mut TcpIo, _split_count: u32, split_char: u8) -> crate::Result<Vec<u8>> {
        match self.config.mode {
            TcpGetMode::Immediate => self.read_immediate().await,
            TcpGetMode::Time => self.read_time(stream).await,
            TcpGetMode::Count => self.read_count(stream).await,
            TcpGetMode::Char => self.read_char(stream, split_char).await,
            TcpGetMode::Sit => unreachable!("`sit_worker` reads"),
        }
    }

    async fn read_immediate(&self) -> crate::Result<Vec<u8>> {
        // Return immediately without reading response
        Ok(Vec::new())
    }

    /// `out: time`: the first byte starts a `splitc`-millisecond window, and everything received
    /// while it is open is emitted together.
    ///
    /// Upstream does this with `setTimeout(..., node.splitc)` started on the first byte: a response
    /// the server writes in several packets is collected in full, rather than being truncated to
    /// whatever the first `read()` happened to return.
    async fn read_time(&self, stream: &mut TcpIo) -> crate::Result<Vec<u8>> {
        let window_ms = self.config.splitc.as_deref().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let timeout_duration = Duration::from_millis(self.config.timeout);
        let mut buffer = Vec::new();
        let mut temp_buf = [0u8; 4096];
        let mut deadline: Option<tokio::time::Instant> = None;

        loop {
            let wait = match deadline {
                // Still waiting for the first byte: the node's own read timeout applies.
                None => timeout_duration,
                Some(deadline) => deadline.saturating_duration_since(tokio::time::Instant::now()),
            };
            if wait.is_zero() {
                break;
            }

            match timeout(wait, stream.read(&mut temp_buf)).await {
                Ok(Ok(0)) => break, // EOF
                Ok(Ok(n)) => {
                    buffer.extend_from_slice(&temp_buf[..n]);
                    if deadline.is_none() {
                        deadline = Some(tokio::time::Instant::now() + Duration::from_millis(window_ms));
                    }
                }
                // A read error or a closed window ends the collection.
                Ok(Err(_)) | Err(_) => break,
            }
        }
        Ok(buffer)
    }

    async fn read_count(&self, stream: &mut TcpIo) -> crate::Result<Vec<u8>> {
        let timeout_duration = Duration::from_millis(self.config.timeout);
        let count = self.config.splitc.as_deref().unwrap_or("0").parse::<usize>().unwrap_or(0);
        let read_len = if count == 0 { 1 } else { count };
        let mut buffer = vec![0u8; read_len];
        match timeout(timeout_duration, stream.read_exact(&mut buffer)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                return Err(crate::PnexFlowError::InvalidOperation(format!("Read error: {e}")).into());
            }
            Err(_) => return Err(crate::PnexFlowError::InvalidOperation("Read timeout".to_string()).into()),
        }
        Ok(buffer)
    }

    async fn read_char(&self, stream: &mut TcpIo, split_char: u8) -> crate::Result<Vec<u8>> {
        let timeout_duration = Duration::from_millis(self.config.timeout);
        let mut buffer = Vec::new();
        let mut temp_buf = [0u8; 1];
        let delimiter = if split_char == 0 { 0 } else { split_char };
        while buffer.len() < 65536 {
            // Prevent infinite buffering
            match timeout(timeout_duration, stream.read_exact(&mut temp_buf)).await {
                Ok(Ok(_)) => {
                    buffer.push(temp_buf[0]);
                    if temp_buf[0] == delimiter {
                        break;
                    }
                }
                Ok(Err(_)) => break, // Read error
                Err(_) => return Err(crate::PnexFlowError::InvalidOperation("Read timeout".to_string()).into()),
            }
            // If splitc == 0, break after reading one byte
            if split_char == 0 {
                break;
            }
        }
        Ok(buffer)
    }

    async fn handle_message(self: Arc<Self>, msg: MsgHandle, stop_token: CancellationToken) -> crate::Result<()> {
        let msg_guard = msg.read().await;

        // Check for reset command
        if let Some(reset) = msg_guard.get("reset") {
            if let Some(reset_str) = reset.as_str() {
                if reset_str.contains(':') {
                    // Reset specific connection
                    if let Some((_, client)) = self.clients.remove(reset_str) {
                        client.queue.notify.notify_one();
                    }
                    log::info!("TCP request: Connection {reset_str} reset");
                    return Ok(());
                }
            } else if reset.as_bool().unwrap_or(false) {
                let clients: Vec<_> = self.clients.iter().map(|client| client.queue.clone()).collect();
                self.clients.clear();
                // Each worker sees that its entry is gone, and closes its connection.
                clients.iter().for_each(|queue| queue.notify.notify_one());
                log::info!("TCP request: All connections reset");
                return Ok(());
            }
        }

        // Node-RED: host/port priority should be msg > config > default
        let host = msg_guard
            .get("host")
            .and_then(|v| v.as_str())
            .filter(|host| !host.is_empty())
            .or(self.config.server.as_deref())
            .unwrap_or("localhost")
            .to_string();

        let port = msg_guard
            .get("port")
            .and_then(|v| v.as_number())
            .and_then(|n| n.as_u64())
            .map(|n| n as u16)
            .or(self.config.port)
            .unwrap_or(0);

        if host.is_empty() {
            return Err(crate::PnexFlowError::InvalidOperation("tcpin.errors.no-host".to_string()).into());
        }

        if port == 0 {
            return Err(crate::PnexFlowError::InvalidOperation("Port must be specified".to_string()).into());
        }

        let (split_count, split_char) = self.parse_split_config();

        if matches!(self.config.mode, TcpGetMode::Sit) {
            self.handle_sit_message(msg.clone(), stop_token, &host, port).await
        } else {
            self.handle_queue_message(msg.clone(), stop_token, &host, port, split_count, split_char).await
        }
    }

    async fn handle_queue_message(
        self: Arc<Self>,
        msg: MsgHandle,
        stop_token: CancellationToken,
        host: &str,
        port: u16,
        split_count: u32,
        split_char: u8,
    ) -> crate::Result<()> {
        let connection_key = format!("{host}:{port}");
        let queue = if let Some(entry) = self.clients.get(&connection_key) {
            match entry.value().kind {
                TcpClientKind::Queue => entry.value().queue.clone(),
                _ => unreachable!(),
            }
        } else {
            let queue = MessageQueue::new(self.msg_queue_size);
            self.clients
                .insert(connection_key.clone(), TcpClientEntry { kind: TcpClientKind::Queue, queue: queue.clone() });
            let node = Arc::clone(&self);
            let address = (host.to_owned(), port);
            let worker_queue = queue.clone();
            let worker_stop = stop_token.clone();
            tokio::spawn(async move {
                TcpGetNode::queue_worker(node, address, worker_queue, worker_stop, split_count, split_char).await;
            });
            queue
        };
        queue.push(PendingMsg { msg: msg.clone(), stop_token: stop_token.clone() }).await;
        Ok(())
    }

    async fn queue_worker(
        self: Arc<Self>,
        (host, port): (String, u16),
        queue: MessageQueue,
        stop_token: CancellationToken,
        split_count: u32,
        split_char: u8,
    ) {
        let connection_key = format!("{host}:{port}");
        loop {
            if stop_token.is_cancelled() {
                break;
            }
            let pending_msgs: Vec<(MsgHandle, CancellationToken)> =
                queue.drain().await.into_iter().map(|pending| (pending.msg, pending.stop_token)).collect();
            if pending_msgs.is_empty() {
                // This queue is only ever fed through its client entry, so once the entry is
                // gone there is nobody left to push to it.
                if !self.has_client_queue(&connection_key, &queue) {
                    break;
                }
                tokio::select! {
                    _ = stop_token.cancelled() => break,
                    _ = queue.wait_for_item() => continue,
                }
            }
            {
                let mut merged_payload = Vec::new();
                let mut last_msg = None;
                for (msg, stop_token) in &pending_msgs {
                    let msg_guard = msg.read().await;
                    if let Some(payload) = msg_guard.get("payload") {
                        match payload_bytes(payload) {
                            Ok(bytes) => merged_payload.extend(bytes),
                            Err(e) => {
                                self.report_error(format!("Failed to parse payload: {e}"), stop_token.clone()).await;
                            }
                        }
                    }
                    last_msg = Some((msg.clone(), stop_token.clone()));
                }
                match self.tls.connect(&host, port, &stop_token).await {
                    Ok((mut stream, _)) => {
                        if !merged_payload.is_empty() {
                            if let Err(e) = stream.write_all(&merged_payload).await {
                                self.report_error(
                                    format!("Failed to send data: {e}"),
                                    last_msg.as_ref().map(|(_, t)| t.clone()).unwrap_or_default(),
                                )
                                .await;
                                self.clients.remove(&connection_key);
                                continue;
                            }
                            let _ = stream.flush().await;
                        }
                        if !matches!(self.config.mode, TcpGetMode::Immediate) {
                            let response_data = match self.read_response(&mut stream, split_count, split_char).await {
                                Ok(data) => data,
                                Err(e) => {
                                    self.report_error(
                                        format!("Read error: {e}"),
                                        last_msg.as_ref().map(|(_, t)| t.clone()).unwrap_or_default(),
                                    )
                                    .await;
                                    self.clients.remove(&connection_key);
                                    continue;
                                }
                            };
                            // Check for newline splitting in string mode
                            if !response_data.is_empty()
                                && self.config.return_type == ReturnType::String
                                && let Some(newline) = &self.config.newline
                                && !newline.is_empty()
                            {
                                let result = String::from_utf8_lossy(&response_data).to_string();
                                let parts: Vec<&str> = result.split(newline).collect();
                                if parts.len() > 1 {
                                    let out = parts[0].to_string();
                                    let (msg, stop_token) = &pending_msgs[0];
                                    let original_guard = msg.read().await;
                                    let mut body = VariantObjectMap::new();
                                    for (key, value) in original_guard.as_variant_object().iter() {
                                        body.insert(key.clone(), value.clone());
                                    }
                                    body.insert("payload".to_string(), Variant::String(out));
                                    drop(original_guard);
                                    let response_msg = MsgHandle::with_properties(body);
                                    let _ = self
                                        .fan_out_one(Envelope { port: 0, msg: response_msg }, stop_token.clone())
                                        .await;
                                    self.clients.remove(&connection_key);
                                    continue;
                                }
                            }
                            if let Some((msg, stop_token)) = pending_msgs.last() {
                                let response_msg = self.create_response_message(&response_data, msg).await;
                                let _ =
                                    self.fan_out_one(Envelope { port: 0, msg: response_msg }, stop_token.clone()).await;
                            }
                        } else if let Some((msg, stop_token)) = pending_msgs.last() {
                            let _ = self.fan_out_one(Envelope { port: 0, msg: msg.clone() }, stop_token.clone()).await;
                        }
                    }
                    Err(e) => {
                        self.report_error(
                            format!("Failed to connect: {e}"),
                            last_msg.as_ref().map(|(_, t)| t.clone()).unwrap_or_default(),
                        )
                        .await;
                        self.clients.remove(&connection_key);
                        continue;
                    }
                }
                self.clients.remove(&connection_key);
            }
        }
    }

    /// Whether `queue` is still the queue of the client entry registered for `key`.
    fn has_client_queue(&self, key: &str, queue: &MessageQueue) -> bool {
        self.clients.get(key).map(|entry| Arc::ptr_eq(&entry.value().queue.items, &queue.items)).unwrap_or(false)
    }

    async fn handle_sit_message(
        self: Arc<Self>,
        msg: MsgHandle,
        stop_token: CancellationToken,
        host: &str,
        port: u16,
    ) -> crate::Result<()> {
        let connection_key = format!("{host}:{port}");
        let existing = self.clients.get(&connection_key).map(|entry| entry.queue.clone());
        let queue = match existing {
            Some(queue) => queue,
            None => match self.tls.connect(host, port, &stop_token).await {
                Ok((stream, _)) => {
                    let queue = MessageQueue::new(self.msg_queue_size);
                    self.clients.insert(
                        connection_key.clone(),
                        TcpClientEntry { kind: TcpClientKind::Sit, queue: queue.clone() },
                    );
                    log::info!("TCP request: Connected to {connection_key}");
                    let count = self.clients.len();
                    self.report_status("Connected".to_string(), Some(count), stop_token.clone()).await;
                    tokio::spawn(self.clone().sit_worker(connection_key, stream, queue.clone(), stop_token.clone()));
                    queue
                }
                Err(e) => {
                    self.report_error(format!("Failed to connect: {e}"), stop_token.clone()).await;
                    return Err(crate::PnexFlowError::InvalidOperation(format!(
                        "Failed to connect to {connection_key}: {e}"
                    ))
                    .into());
                }
            },
        };
        queue.push(PendingMsg { msg, stop_token }).await;
        Ok(())
    }

    /// `out: sit`: the connection stays until the server closes it, a `reset` or the end of the node.
    /// As upstream, all the server sends goes out, also when no request waits for it.
    async fn sit_worker(
        self: Arc<Self>,
        connection_key: String,
        mut stream: TcpIo,
        queue: MessageQueue,
        stop_token: CancellationToken,
    ) {
        // The unterminated tail of the last read, kept for the next one.
        let mut chunk = String::new();
        let mut last_msg = MsgHandle::default();
        let mut buffer = [0u8; 4096];
        loop {
            tokio::select! {
                _ = stop_token.cancelled() => break,
                _ = queue.wait_for_item() => {
                    if !self.has_client_queue(&connection_key, &queue) {
                        break; // reset
                    }
                    let mut merged_payload = Vec::new();
                    for pending in queue.drain().await {
                        if let Some(payload) = pending.msg.read().await.get("payload") {
                            match payload_bytes(payload) {
                                Ok(bytes) => merged_payload.extend(bytes),
                                Err(e) => {
                                    self.report_error(format!("Failed to parse payload: {e}"), pending.stop_token.clone())
                                        .await;
                                }
                            }
                        }
                        last_msg = pending.msg;
                    }
                    let sent = match stream.write_all(&merged_payload).await {
                        Ok(()) => stream.flush().await,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = sent {
                        self.report_error(format!("Failed to send data: {e}"), stop_token.clone()).await;
                        break;
                    }
                }
                read = stream.read(&mut buffer) => match read {
                    Ok(0) => {
                        log::info!("TCP request: {connection_key} closed the connection");
                        break;
                    }
                    Ok(count) => self.send_sit_data(&buffer[..count], &mut chunk, &last_msg, &stop_token).await,
                    Err(e) => {
                        self.report_error(format!("Read error: {e}"), stop_token.clone()).await;
                        break;
                    }
                }
            }
        }
        // After a reset, the entry can be the one of a new connection.
        if self.has_client_queue(&connection_key, &queue) {
            self.clients.remove(&connection_key);
        }
        let _ = timeout(Duration::from_secs(1), stream.shutdown()).await;
        log::info!("TCP sit worker for {connection_key} exited");
    }

    async fn send_sit_data(
        &self,
        data: &[u8],
        chunk: &mut String,
        last_msg: &MsgHandle,
        stop_token: &CancellationToken,
    ) {
        let mut msgs = Vec::new();
        // `ret: string` with a newline separator: upstream splits everything received
        // so far, emits every complete segment and keeps the unterminated tail for the
        // next read, so a delimiter split across packets is still honoured.
        if self.config.return_type == ReturnType::String
            && let Some(newline) = self.config.newline.as_deref().filter(|newline| !newline.is_empty())
        {
            chunk.push_str(&String::from_utf8_lossy(data));
            while let Some((part, tail)) = chunk.split_once(newline) {
                let end = if self.config.trim { newline } else { "" };
                msgs.push(self.create_response_message(format!("{part}{end}").as_bytes(), last_msg).await);
                *chunk = tail.to_owned();
            }
        } else {
            msgs.push(self.create_response_message(data, last_msg).await);
        }
        for msg in msgs {
            if let Err(e) = self.fan_out_one(Envelope { port: 0, msg }, stop_token.clone()).await {
                log::error!("TCP request: Failed to send response message: {e}");
                self.report_error(format!("Send error: {e}"), stop_token.clone()).await;
            }
        }
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for TcpGetNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let arc_self = Arc::clone(&self);
            let stop_token_clone = stop_token.clone();
            with_uow(self.as_ref(), stop_token_clone.clone(), |_, msg| async move {
                arc_self.handle_message(msg, stop_token_clone).await
            })
            .await;
        }

        log::info!("TCP request: Node stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::engine::build_test_engine;
    use crate::runtime::model::{ElementId, Msg};
    use serde::Deserialize;
    use serde_json::json;

    /// `out: time` waits `splitc` milliseconds after the first byte, so a response the server
    /// writes in several packets is emitted whole. Reading only once would truncate it to the
    /// first packet.
    #[tokio::test]
    async fn test_time_mode_collects_a_response_split_over_packets() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 64];
            let _ = socket.read(&mut request).await;
            // Two writes with a pause in between: two TCP packets, two `read()` results.
            socket.write_all(b"ACK:").await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            socket.write_all(b"split-response").await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        });

        let flows_json = json!([
            { "id": "100", "type": "tab", "label": "Flow 1" },
            {
                "id": "7001",
                "z": "100",
                "type": "tcp request",
                "name": "tcp request",
                "server": "127.0.0.1",
                "port": port.to_string(),
                "out": "time",
                "ret": "string",
                // A 300ms window comfortably covers the two writes above.
                "splitc": "300",
                "wires": [["7002"]]
            },
            { "id": "7002", "z": "100", "type": "test-once" }
        ]);

        let engine = build_test_engine(flows_json).unwrap();
        let msgs_to_inject_json = json!([["7001", {"payload": "ping"}]]);
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();

        let msgs = engine.run_once_with_inject(1, Duration::from_millis(2000), msgs_to_inject).await.unwrap();
        server.abort();

        assert_eq!(msgs.len(), 1, "expected one response: {msgs:?}");
        assert_eq!(msgs[0].as_variant_object().get("payload").unwrap().as_str().unwrap(), "ACK:split-response");
    }

    /// `out: sit` as the editor saves it, over TLS: the silence is longer than `timeout`, then the server
    /// sends twice without a request.
    #[tokio::test]
    async fn a_connection_that_stays_receives_at_any_time() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let acceptor = super::super::tcp_stream::test_tls::acceptor();
            let mut socket = acceptor.accept(socket).await.unwrap();
            let mut request = [0u8; 64];
            let count = socket.read(&mut request).await.unwrap();
            for text in ["one", "two"] {
                tokio::time::sleep(Duration::from_millis(50)).await;
                socket.write_all(text.as_bytes()).await.unwrap();
                socket.flush().await.unwrap();
            }
            // The connection stays: the node ends it.
            let _ = socket.read(&mut [0u8; 1]).await;
            request[..count].to_vec()
        });
        let engine = build_test_engine(json!([
            {"id": "100", "type": "tab"},
            super::super::tcp_stream::test_tls::node(),
            {"id": "1", "z": "100", "type": "tcp request", "server": "", "port": "", "out": "sit", "ret": "string",
             "splitc": " ", "newline": "", "trim": false, "timeout": 10, "tls": "9", "wires": [["2"]]},
            {"id": "2", "z": "100", "type": "test-once"},
        ]))
        .unwrap();
        let mut msg = Msg::default();
        msg.set("payload".into(), Variant::Bytes(b"ping".to_vec()));
        msg.set("host".into(), Variant::String("127.0.0.1".into()));
        msg.set("port".into(), Variant::from(json!(port)));
        let msgs = vec![("1".parse().unwrap(), msg)];
        let msgs = engine.run_once_with_inject(2, Duration::from_secs(5), msgs).await.unwrap();
        assert_eq!(msgs[0]["payload"], Variant::String("one".into()));
        assert_eq!(msgs[1]["payload"], Variant::String("two".into()));
        let request = tokio::time::timeout(Duration::from_secs(5), server).await.expect("the node closes").unwrap();
        assert_eq!(request, b"ping");
    }
}
