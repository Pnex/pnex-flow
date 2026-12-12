use axum::{
    Extension,
    extract::ws::{WebSocket, WebSocketUpgrade},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::RwLock;
use tokio::sync::broadcast;
use tokio::time::{Duration, interval};

use crate::handlers::WebState;

/// Node-RED WebSocket message format
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRedMessage {
    pub topic: String,
    pub data: serde_json::Value,
}

/// Node-RED WebSocket message batch (array format)
pub type NodeRedMessageBatch = Vec<NodeRedMessage>;

/// WebSocket connection manager
#[derive(Debug, Clone)]
pub struct CommsManager {
    /// Broadcast channel sender
    pub broadcast_tx: broadcast::Sender<String>,
    /// Active connections
    pub connections: Arc<RwLock<HashMap<String, ConnectionInfo>>>,
    /// The retained messages by topic, sent to a connection when it subscribes to a matching topic
    /// (upstream `runtime/lib/api/comms.js`).
    pub retained: Arc<RwLock<HashMap<String, Value>>>,
}

/// Upstream subscription matching: `+` matches one topic level, a trailing `/#` matches the topic
/// and all its sub-topics.
pub fn topic_matches(subscription: &str, topic: &str) -> bool {
    if subscription == topic {
        return true;
    }
    let (pattern, multi) = match subscription.strip_suffix("/#") {
        Some(prefix) => (prefix, true),
        None => (subscription, false),
    };
    let mut levels = topic.split('/');
    for part in pattern.split('/') {
        match levels.next() {
            Some(level) if part == "+" && !level.is_empty() => {}
            Some(level) if part == level => {}
            _ => return false,
        }
    }
    multi || levels.next().is_none()
}

/// Connection information
#[derive(Debug, Clone)]
pub struct ConnectionInfo {
    /// Connection-specific sender
    pub tx: broadcast::Sender<String>,
    /// List of subscribed topics
    pub subscriptions: Arc<RwLock<HashSet<String>>>,
    /// Last activity time
    pub last_activity: Arc<RwLock<std::time::Instant>>,
}

impl Default for CommsManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CommsManager {
    /// Start status message listener task
    pub async fn start_status_listener(
        &self,
        mut status_rx: tokio::sync::broadcast::Receiver<pnex_flow_core::runtime::status_channel::StatusMessage>,
        cancel_token: tokio_util::sync::CancellationToken,
    ) {
        let comms_manager = self.clone();
        tokio::spawn(async move {
            log::info!("Status message listener started");
            loop {
                tokio::select! {
                    result = status_rx.recv() => {
                        match result {
                            Ok(status_msg) => {
                                let jv = serde_json::to_value(status_msg.status).unwrap(); // FIXME
                                comms_manager.send_node_status_json(format!("{}", status_msg.sender_id).as_ref(), jv).await;
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                log::warn!("Status message receiver lagged, skipped {skipped} messages");
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                log::info!("Status message channel closed");
                                break;
                            }
                        }
                    }
                    _ = cancel_token.cancelled() => {
                        log::debug!("Status message listener received cancellation signal, waiting for final messages...");

                        // Give some time to receive the last status messages
                        let timeout = tokio::time::Duration::from_millis(500);
                        let mut timeout_timer = tokio::time::interval(timeout);
                        timeout_timer.tick().await; // Skip the first immediate trigger

                        tokio::select! {
                            result = status_rx.recv() => {
                                match result {
                                    Ok(status_msg) => {
                                        log::debug!("Received final status message: {status_msg:?}");
                                        let jv = serde_json::to_value(status_msg.status).unwrap(); // FIXME
                                        comms_manager.send_node_status_json(format!("{}", status_msg.sender_id).as_ref(), jv).await;
                                    }
                                    Err(_) => {
                                        log::debug!("Status channel closed during shutdown");
                                    }
                                }
                            }
                            _ = timeout_timer.tick() => {
                                log::debug!("Timeout waiting for final status messages");
                            }
                        }
                        break;
                    }
                }
            }
        });
    }
    pub fn new() -> Self {
        let (broadcast_tx, _) = broadcast::channel(1000);
        Self { broadcast_tx, connections: Arc::new(RwLock::new(HashMap::new())), retained: Default::default() }
    }

    /// Create a single Node-RED message
    pub fn create_message(topic: &str, data: &serde_json::Value) -> NodeRedMessage {
        NodeRedMessage { topic: topic.to_string(), data: data.clone() }
    }

    /// Create a batch of Node-RED messages
    pub fn create_batch(messages: Vec<(String, serde_json::Value)>) -> NodeRedMessageBatch {
        messages.into_iter().map(|(topic, data)| NodeRedMessage { topic, data }).collect()
    }

    /// Serialize message batch to string
    pub fn serialize_batch(batch: &NodeRedMessageBatch) -> String {
        serde_json::to_string(batch).unwrap_or_else(|e| {
            log::error!("Failed to serialize message batch: {e}");
            "[]".to_string()
        })
    }

    /// Add new connection
    pub async fn add_connection(&self, id: String, tx: broadcast::Sender<String>) {
        let connection_info = ConnectionInfo {
            tx,
            subscriptions: Arc::new(RwLock::new(HashSet::new())),
            last_activity: Arc::new(RwLock::new(std::time::Instant::now())),
        };

        let mut connections = self.connections.write().await;
        connections.insert(id, connection_info);
    }

    /// Remove connection
    pub async fn remove_connection(&self, id: &str) {
        let mut connections = self.connections.write().await;
        connections.remove(id);
    }

    /// Update connection activity time
    pub async fn update_activity(&self, id: &str) {
        let connections = self.connections.read().await;
        if let Some(connection) = connections.get(id) {
            let mut last_activity = connection.last_activity.write().await;
            *last_activity = std::time::Instant::now();
        }
    }

    /// Subscribe to topic
    pub async fn subscribe(&self, connection_id: &str, topic: &str) {
        let connections = self.connections.read().await;
        if let Some(connection) = connections.get(connection_id) {
            let mut subscriptions = connection.subscriptions.write().await;
            subscriptions.insert(topic.to_string());
        }
    }

    /// Unsubscribe from topic
    pub async fn unsubscribe(&self, connection_id: &str, topic: &str) {
        let connections = self.connections.read().await;
        if let Some(connection) = connections.get(connection_id) {
            let mut subscriptions = connection.subscriptions.write().await;
            subscriptions.remove(topic);
        }
    }

    /// Broadcast message to all connections (legacy format, for compatibility)
    pub async fn broadcast(&self, message: &str) {
        let _ = self.broadcast_tx.send(message.to_string());
    }

    /// Send message to subscribers of a specific topic (Node-RED format)
    pub async fn send_to_topic(&self, topic: &str, data: &serde_json::Value) {
        let message = Self::create_message(topic, data);
        let batch = vec![message];
        let message_str = Self::serialize_batch(&batch);

        log::debug!("Sending message to topic '{topic}': {message_str}");

        let connections = self.connections.read().await;
        for connection in connections.values() {
            let subscriptions = connection.subscriptions.read().await;
            if subscriptions.iter().any(|sub| topic_matches(sub, topic)) {
                let _ = connection.tx.send(message_str.clone());
            }
        }
    }

    /// Send message to subscribers of a specific topic (Node-RED format)
    pub async fn send_raw_json(&self, sub_topic: &str, rep_topic: &str, data: serde_json::Value) {
        let batch = vec![NodeRedMessage { topic: rep_topic.to_string(), data }];
        let message_str = Self::serialize_batch(&batch);
        log::debug!("Sending raw JSON message to topic '{rep_topic}': {message_str}");
        let connections = self.connections.read().await;
        for connection in connections.values() {
            let subscriptions = connection.subscriptions.read().await;
            if subscriptions.contains(sub_topic) || subscriptions.iter().any(|sub| topic_matches(sub, rep_topic)) {
                let _ = connection.tx.send(message_str.clone());
            }
        }
    }

    /// Send a message and keep it for the connections that subscribe later (upstream
    /// `publish(topic, data, retain)`). Without `retain`, a retained message of the topic is
    /// dropped.
    pub async fn publish(&self, topic: &str, data: &Value, retain: bool) {
        {
            let mut retained = self.retained.write().await;
            if retain {
                retained.insert(topic.to_owned(), data.clone());
            } else {
                retained.remove(topic);
            }
        }
        self.send_to_topic(topic, data).await;
    }

    /// The retained messages that match a subscription.
    pub async fn retained_for(&self, subscription: &str) -> Vec<NodeRedMessage> {
        let retained = self.retained.read().await;
        let mut messages: Vec<NodeRedMessage> = retained
            .iter()
            .filter(|(topic, _)| topic_matches(subscription, topic))
            .map(|(topic, data)| Self::create_message(topic, data))
            .collect();
        messages.sort_by(|a, b| a.topic.cmp(&b.topic));
        messages
    }

    /// Send a single message to a connection
    pub async fn send_to_connection(&self, connection_id: &str, topic: &str, data: &serde_json::Value) {
        let message = Self::create_message(topic, data);
        let batch = vec![message];
        let message_str = Self::serialize_batch(&batch);

        let connections = self.connections.read().await;
        if let Some(connection) = connections.get(connection_id) {
            let _ = connection.tx.send(message_str);
        }
    }

    /// Send a batch of messages to subscribers of a specific topic
    pub async fn send_batch_to_topic(&self, topic: &str, batch: &NodeRedMessageBatch) {
        let message_str = Self::serialize_batch(batch);

        log::debug!("Sending batch to topic '{topic}': {message_str}");

        let connections = self.connections.read().await;
        for connection in connections.values() {
            let subscriptions = connection.subscriptions.read().await;
            if subscriptions.iter().any(|sub| topic_matches(sub, topic)) {
                let _ = connection.tx.send(message_str.clone());
            }
        }
    }

    /// Broadcast message to all connections (Node-RED format)
    pub async fn broadcast_message(&self, topic: &str, data: &serde_json::Value) {
        let message = Self::create_message(topic, data);
        let batch = vec![message];
        let message_str = Self::serialize_batch(&batch);

        log::debug!("Broadcasting message to all connections: {message_str}");

        let _ = self.broadcast_tx.send(message_str);
    }

    /// Broadcast a batch of messages to all connections
    pub async fn broadcast_batch(&self, batch: &NodeRedMessageBatch) {
        let message_str = Self::serialize_batch(batch);
        let _ = self.broadcast_tx.send(message_str);
    }

    /// Start debug message listener task
    pub async fn start_debug_listener(
        &self,
        debug_rx: tokio::sync::broadcast::Receiver<pnex_flow_core::runtime::debug_channel::DebugMessage>,
        cancel_token: tokio_util::sync::CancellationToken,
    ) {
        let comms_manager = self.clone();
        tokio::spawn(async move {
            let mut debug_rx = debug_rx;
            log::info!("Debug message listener started");

            loop {
                tokio::select! {
                    result = debug_rx.recv() => {
                        match result {
                            Ok(debug_msg) => {
                                log::debug!("Received debug message from channel: {debug_msg:?}");

                                // Construct Node-RED compatible message format
                                let node_red_data = serde_json::json!({
                                    "id": debug_msg.id,
                                    "z": debug_msg.path,
                                    "path": debug_msg.path,
                                    "name": debug_msg.name.unwrap_or_default(),
                                    "topic": debug_msg.topic.unwrap_or_default(),
                                    "property": debug_msg.property.unwrap_or_default(),
                                    "msg": debug_msg.msg,
                                    "format": debug_msg.format.unwrap_or_default()
                                });

                                comms_manager.send_to_topic("debug", &node_red_data).await;
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                log::warn!("Debug message receiver lagged, skipped {skipped} messages");
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                log::info!("Debug message channel closed");
                                break;
                            }
                        }
                    }
                    _ = cancel_token.cancelled() => {
                        log::debug!("Debug message listener received cancellation signal, waiting for final messages...");

                        // Give some time to receive the last debug messages
                        let timeout = tokio::time::Duration::from_millis(500);
                        let mut timeout_timer = tokio::time::interval(timeout);
                        timeout_timer.tick().await; // Skip the first immediate trigger

                        tokio::select! {
                            result = debug_rx.recv() => {
                                match result {
                                    Ok(debug_msg) => {
                                        log::debug!("Received final debug message: {debug_msg:?}");
                                        let node_red_data = serde_json::json!({
                                            "id": debug_msg.id,
                                            "z": debug_msg.path,
                                            "path": debug_msg.path,
                                            "name": debug_msg.name.unwrap_or_default(),
                                            "topic": debug_msg.topic.unwrap_or_default(),
                                            "property": debug_msg.property.unwrap_or_default(),
                                            "msg": debug_msg.msg,
                                            "format": debug_msg.format.unwrap_or_default()
                                        });
                                        comms_manager.send_to_topic("debug", &node_red_data).await;
                                    }
                                    Err(_) => {
                                        log::debug!("Debug channel closed during shutdown");
                                    }
                                }
                            }
                            _ = timeout_timer.tick() => {
                                log::debug!("Timeout waiting for final debug messages");
                            }
                        }
                        break;
                    }
                }
            }
        });
    }

    /// Send debug message
    pub async fn send_debug_message(&self, node_id: &str, node_name: &str, msg_data: serde_json::Value) {
        let debug_data = serde_json::json!({
            "id": node_id,
            "name": node_name,
            "msg": msg_data,
            "timestamp": chrono::Utc::now().timestamp_millis(),
            "_msgid": uuid::Uuid::new_v4().to_string()
        });

        self.send_to_topic("debug", &debug_data).await;
    }

    /// Send node status update
    pub async fn send_node_status_json(&self, node_id: &str, status_json: serde_json::Value) {
        let topic = format!("status/{node_id}");
        // Upstream `handleStatusEvent`: a blank status is sent (as `{}`) only to clear a retained
        // one. Else only `text`, `fill` and `shape` are sent, and retained.
        let blank = ["text", "fill", "shape"]
            .iter()
            .all(|k| status_json.get(k).is_none_or(|v| matches!(v, Value::Null | Value::Bool(false)) || v == ""));
        let data = if blank {
            if self.retained.write().await.remove(&topic).is_none() {
                return;
            }
            Value::Object(Default::default())
        } else {
            let mut data = serde_json::Map::new();
            for key in ["text", "fill", "shape"] {
                if let Some(value) = status_json.get(key).filter(|v| !v.is_null()) {
                    data.insert(key.to_owned(), value.clone());
                }
            }
            let data = Value::Object(data);
            self.retained.write().await.insert(topic.clone(), data.clone());
            data
        };
        self.send_raw_json("status/#", &topic, data).await;
    }

    /// Send deploy notification
    pub async fn send_deploy_notification(&self, _success: bool, revision: Option<&str>) {
        let deploy_data = serde_json::json!({
            "revision": revision,
        });

        self.publish("notification/runtime-deploy", &deploy_data, true).await;
    }
}

/// WebSocket upgrade handler
pub async fn websocket_handler(ws: WebSocketUpgrade, Extension(state): Extension<Arc<WebState>>) -> Response {
    ws.on_upgrade(move |socket| handle_websocket(socket, Arc::clone(&state)))
}

/// Handle WebSocket connection
async fn handle_websocket(socket: WebSocket, state: Arc<WebState>) {
    let connection_id = uuid::Uuid::new_v4().to_string();
    log::info!("New WebSocket connection: {connection_id}");

    // Create connection-specific broadcast channel
    let (tx, mut rx) = broadcast::channel::<String>(100);

    // Add connection to manager
    state.comms.add_connection(connection_id.clone(), tx.clone()).await;

    // Split WebSocket sender and receiver
    let (mut sender, mut receiver) = socket.split();

    // Get cancellation token (lock and clone Option)
    let cancel_token = {
        let guard = state.cancel_token.read().await;
        guard.clone()
    };

    // Handle broadcast messages in background task
    let tx_clone = tx.clone();
    let connection_id_clone = connection_id.clone();
    let broadcast_cancel_token = cancel_token.clone();
    // Upstream `webSocketKeepAliveTime`: a heartbeat when nothing was sent for that time.
    let keep_alive = Duration::from_millis(state.settings.keep_alive_ms().max(1));
    // With `adminAuth`, a connection waits for an auth packet (upstream `pendingAuth`).
    let auth = state.auth.clone();
    let authed = Arc::new(AtomicBool::new(auth.is_none()));
    let authed_for_heartbeat = authed.clone();
    let close = tokio_util::sync::CancellationToken::new();
    let close_sender = close.clone();
    let broadcast_task = tokio::spawn(async move {
        let mut heartbeat = interval(keep_alive);
        heartbeat.tick().await;
        let mut last_sent = tokio::time::Instant::now();
        loop {
            tokio::select! {
                biased;
                _ = heartbeat.tick() => {
                    // Upstream sends heartbeats to the active (authenticated) connections only.
                    if authed_for_heartbeat.load(Ordering::Relaxed) && last_sent.elapsed() >= keep_alive {
                        let batch = vec![CommsManager::create_message("hb", &serde_json::json!(chrono::Utc::now().timestamp_millis()))];
                        if sender.send(axum::extract::ws::Message::Text(CommsManager::serialize_batch(&batch).into())).await.is_err() {
                            break;
                        }
                        last_sent = tokio::time::Instant::now();
                    }
                }
                msg_result = rx.recv() => {
                    match msg_result {
                        Ok(msg) => {
                            if let Err(e) = sender.send(axum::extract::ws::Message::Text(msg.into())).await {
                                log::error!("Failed to send WebSocket message: {e}");
                                break;
                            }
                            last_sent = tokio::time::Instant::now();
                        }
                        Err(_) => {
                            log::debug!("WebSocket broadcast channel closed for connection: {connection_id_clone}");
                            if close_sender.is_cancelled() {
                                let _ = sender.send(axum::extract::ws::Message::Close(None)).await;
                            }
                            break;
                        }
                    }
                }
                _ = close_sender.cancelled() => {
                    let _ = sender.send(axum::extract::ws::Message::Close(None)).await;
                    break;
                }
                _ = async {
                    if let Some(ref token) = broadcast_cancel_token {
                        token.cancelled().await;
                    }
                } => {
                    log::info!("WebSocket broadcast task cancelled for connection: {connection_id_clone}");
                    let _ = sender.send(axum::extract::ws::Message::Close(None)).await;
                    break;
                }
            }
        }
        log::info!("WebSocket broadcast task ended for connection: {connection_id_clone}");
    });

    // Handle client messages
    let connection_id_clone = connection_id.clone();
    let comms_manager_clone = state.comms.clone();
    let message_cancel_token = cancel_token.clone();
    let state2 = Arc::clone(&state);
    let message_task = tokio::spawn(async move {
        let mut expiry = auth.as_ref().map(|a| a.subscribe_expiry());
        // The access token of the connection (upstream `connection.token`).
        let mut token: Option<String> = None;
        let fail = |tx: &broadcast::Sender<String>| {
            let _ = tx.send(serde_json::json!({"auth": "fail"}).to_string());
            close.cancel();
        };
        loop {
            tokio::select! {
                expired = next_expired(&mut expiry) => {
                    // Upstream `handleSessionExpiry`.
                    if token.as_deref() == Some(expired.as_str()) {
                        fail(&tx_clone);
                        break;
                    }
                }
                msg_option = receiver.next() => {
                    match msg_option {
                        Some(Ok(axum::extract::ws::Message::Text(text))) => {
                            log::debug!("Received WebSocket message: {text}");

                            // Update connection activity time
                            comms_manager_clone.update_activity(&connection_id_clone).await;

                            // Parse message
                            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                                if let Some(auth) = &auth {
                                    let packet = parsed.get("auth").filter(|a| !matches!(a, Value::Null | Value::Bool(false)) && a.as_str() != Some(""));
                                    let pending = !authed.load(Ordering::Relaxed);
                                    if packet.is_some() || pending {
                                        // Upstream `handleAuthPacket`, or the anonymous user.
                                        let (scope, new_token, ack) = match packet {
                                            Some(packet) => {
                                                let packet = packet.as_str().map(str::to_owned).unwrap_or_else(|| packet.to_string());
                                                match auth.token_user(&packet).await {
                                                    Some((_, scope)) => (Some(scope), Some(packet), true),
                                                    None => (None, None, false),
                                                }
                                            }
                                            None => (auth.default_user().map(|u| u["permissions"].clone()), None, false),
                                        };
                                        let allowed = scope.as_ref().is_some_and(|s| {
                                            crate::auth::has_permission(s, &Value::from("status.read"))
                                        });
                                        if !allowed {
                                            log::info!("[audit] comms.auth.fail");
                                            fail(&tx_clone);
                                            break;
                                        }
                                        log::info!("[audit] comms.auth");
                                        authed.store(true, Ordering::Relaxed);
                                        token = new_token;
                                        if ack {
                                            let _ = tx_clone.send(serde_json::json!({"auth": "ok"}).to_string());
                                        }
                                        if packet.is_some() {
                                            continue;
                                        }
                                    }
                                }
                                // Lock engine for read, pass as Option<&Engine>
                                let engine_guard = state2.engine.read().await;
                                handle_websocket_message(parsed, &tx_clone, &connection_id_clone, &comms_manager_clone, engine_guard.as_deref()).await;
                            }
                        }
                        Some(Ok(axum::extract::ws::Message::Pong(_))) => {
                            // Handle pong message, update activity time
                            comms_manager_clone.update_activity(&connection_id_clone).await;
                        }
                        Some(Ok(axum::extract::ws::Message::Close(_))) => {
                            log::info!("WebSocket connection closed: {connection_id_clone}");
                            break;
                        }
                        Some(Err(e)) => {
                            log::error!("WebSocket error: {e}");
                            break;
                        }
                        Some(_) => {}
                        None => {
                            log::info!("WebSocket receiver stream ended for connection: {connection_id_clone}");
                            break;
                        }
                    }
                }
                _ = async {
                    if let Some(ref token) = message_cancel_token {
                        token.cancelled().await;
                    }
                } => {
                    log::info!("WebSocket message task cancelled for connection: {connection_id_clone}");
                    break;
                }
            }
        }
        log::info!("WebSocket message task ended for connection: {connection_id_clone}");
    });

    // Wait for tasks to complete
    tokio::select! {
        _ = broadcast_task => {},
        _ = message_task => {},
    }

    // Remove connection
    state.comms.remove_connection(&connection_id).await;
    log::info!("WebSocket connection ended: {connection_id}");
}

/// The token of the next session that expires. Never returns without `adminAuth`.
async fn next_expired(expiry: &mut Option<broadcast::Receiver<String>>) -> String {
    loop {
        match expiry {
            Some(rx) => match rx.recv().await {
                Ok(token) => return token,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => *expiry = None,
            },
            None => std::future::pending::<()>().await,
        }
    }
}

/// Handle WebSocket message
async fn handle_websocket_message(
    message: Value,
    tx: &broadcast::Sender<String>,
    connection_id: &str,
    comms_manager: &CommsManager,
    engine: Option<&pnex_flow_core::runtime::engine::Engine>,
) {
    log::debug!("Handling WebSocket message: {message:?}");

    // Handle subscribe message
    if let Some(topic) = message.get("subscribe").and_then(|t| t.as_str()) {
        log::info!("Client subscribed to topic: {topic}");

        // Add to connection's subscription list
        comms_manager.subscribe(connection_id, topic).await;

        // The retained messages that match the subscription (upstream `comms.subscribe`). The
        // state and the revision of the flows come from the engine until a deploy retains them.
        let mut messages = comms_manager.retained_for(topic).await;
        for (retained_topic, data) in [
            (
                "notification/runtime-state",
                engine.map(|e| {
                    if e.is_running() {
                        serde_json::json!({"state": "start", "deploy": true})
                    } else {
                        serde_json::json!({"state": "stop"})
                    }
                }),
            ),
            (
                "notification/runtime-deploy",
                match engine {
                    Some(engine) => Some(serde_json::json!({"revision": engine.flows_rev().await})),
                    None => None,
                },
            ),
        ] {
            if let Some(data) = data
                && topic_matches(topic, retained_topic)
                && !messages.iter().any(|m| m.topic == retained_topic)
            {
                messages.push(CommsManager::create_message(retained_topic, &data));
            }
        }
        if !messages.is_empty() {
            let _ = tx.send(CommsManager::serialize_batch(&messages));
        }
    }

    // Handle unsubscribe message
    if let Some(topic) = message.get("unsubscribe").and_then(|t| t.as_str()) {
        log::info!("Client unsubscribed from topic: {topic}");

        // Remove from connection's subscription list
        comms_manager.unsubscribe(connection_id, topic).await;

        // Node-RED doesn't send unsubscribe confirmation
    }

    // Handle auth message
    if message.get("auth").is_some() {
        log::info!("Client authentication request");

        // Send authentication success response (Node-RED auth format)
        let response = serde_json::json!({
            "auth": "ok"
        });

        if let Err(e) = tx.send(response.to_string()) {
            log::error!("Failed to send auth response: {e}");
        }
    }
}

#[cfg(test)]
mod auth_tests {
    use super::*;

    #[tokio::test]
    async fn acknowledges_stale_token_without_admin_auth() {
        let (tx, mut rx) = broadcast::channel(8);
        let comms = CommsManager::new();
        handle_websocket_message(serde_json::json!({"auth": "stale-token"}), &tx, "test", &comms, None).await;
        let response: Value = serde_json::from_str(&rx.try_recv().expect("authentication acknowledgement")).unwrap();
        assert_eq!(response, serde_json::json!({"auth": "ok"}));
    }
}
