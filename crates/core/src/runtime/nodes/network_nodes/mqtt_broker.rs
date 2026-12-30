// Licensed under the Apache License, Version 2.0
// Copyright EdgeLink contributors
// Based on Node-RED 10-mqtt.js MQTT Broker Config node

//! MQTT Broker Config Node
//!
//! Node-RED compatible MQTT broker configuration node.
//! - Broker URL, clientId, user name, password, TLS, keepalive, clean session, reconnect
//! - Credentials kept in the credential store
//! - Automatic reconnect, will message
//! - Same behaviour as Node-RED

use serde::Deserialize;
use std::sync::Arc;

use crate::runtime::nodes::*;
use pnex_flow_macro::*;
use rumqttc::{AsyncClient, EventLoop, LastWill, MqttOptions, QoS, Transport};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Clone, Default, Deserialize)]
struct MqttCredentials {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    password: Option<String>,
}

impl std::fmt::Debug for MqttCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MqttCredentials").field("user", &self.user).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct MqttBrokerConfig {
    /// Broker URL (e.g., mqtt://localhost:1883)
    #[serde(default)]
    url: String,

    /// Node-RED stores host and port separately in deployed flows.
    #[serde(default)]
    broker: Option<String>,
    #[serde(default)]
    port: Option<u16>,

    /// Client ID (optional, auto-generate if empty)
    #[serde(default)]
    clientid: Option<String>,

    /// The client ID in use: `clientid`, or a generated one.
    #[serde(skip)]
    client_id: String,

    /// Upstream `node.brokerurl`: the URL the client connects to.
    #[serde(skip)]
    brokerurl: String,

    /// From `credentials.user` (upstream `node.username = node.credentials.user`), or a dynamic
    /// `connect` action. Never read from the flow itself.
    #[serde(skip)]
    username: Option<String>,

    /// From `credentials.password`, or a dynamic `connect` action.
    #[serde(skip)]
    password: Option<String>,

    #[serde(default)]
    credentials: MqttCredentials,

    /// The `tls-config` node, used when `usetls` is on.
    #[serde(default)]
    tls: Option<String>,

    /// Upstream builds a `mqtts://` URL from `broker` when this is on.
    #[serde(default)]
    usetls: Option<bool>,

    /// `rejectUnauthorized` when no `tls-config` node gives it. Upstream default: false.
    #[serde(default)]
    verifyservercert: Option<serde_json::Value>,

    /// Keepalive interval (seconds)
    #[serde(default = "default_keepalive")]
    keepalive: u16,

    /// Clean session flag. Node-RED saves it as `cleansession`.
    #[serde(alias = "cleansession", default = "default_clean")]
    clean: bool,

    #[serde(rename = "autoConnect", default = "default_auto_connect")]
    auto_connect: bool,

    #[serde(rename = "protocolVersion", default = "default_protocol_version")]
    protocol_version: u8,

    /// Reconnect period (ms)
    #[serde(rename = "reconnectPeriod", alias = "reconnect_period", default = "default_reconnect_period")]
    reconnect_period: u64,

    /// Connect timeout (ms)
    #[serde(default = "default_connect_timeout")]
    connect_timeout: u64,

    /// Will topic (optional)
    #[serde(rename = "willTopic", default)]
    will_topic: Option<String>,

    /// Will payload (optional)
    #[serde(rename = "willPayload", default)]
    will_payload: Option<String>,

    /// Will QoS
    #[serde(rename = "willQos", default)]
    will_qos: Option<u8>,

    /// Will retain
    #[serde(rename = "willRetain", default)]
    will_retain: Option<bool>,

    #[serde(rename = "willMsg", default)]
    will_message: MqttV5Message,

    #[serde(rename = "birthTopic", default)]
    birth_topic: Option<String>,
    #[serde(rename = "birthPayload", default)]
    birth_payload: Option<String>,
    #[serde(rename = "birthQos", default)]
    birth_qos: Option<u8>,
    #[serde(rename = "birthRetain", default)]
    birth_retain: Option<bool>,
    #[serde(rename = "birthMsg", default)]
    birth_message: MqttV5Message,
    #[serde(rename = "closeTopic", default)]
    close_topic: Option<String>,
    #[serde(rename = "closePayload", default)]
    close_payload: Option<String>,
    #[serde(rename = "closeQos", default)]
    close_qos: Option<u8>,
    #[serde(rename = "closeRetain", default)]
    close_retain: Option<bool>,
    #[serde(rename = "closeMsg", default)]
    close_message: MqttV5Message,
}

/// JavaScript truthiness of a JSON value.
fn js_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        serde_json::Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

impl MqttBrokerConfig {
    /// Upstream `setOptions` without `init`. A key that PNeX Flow cannot apply is an error.
    fn set_options(&mut self, opts: &serde_json::Map<String, serde_json::Value>) -> crate::Result<()> {
        use serde_json::Value;
        let text = |value: &Value| match value {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        let number = |value: &Value| match value {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        for (key, value) in opts {
            match key.as_str() {
                // The flag of the action, not an option.
                "force" => (),
                "url" => self.url = text(value),
                "broker" => self.broker = Some(text(value)),
                "port" => self.port = number(value).map(|port| port as u16),
                "clientid" => {
                    self.clientid = Some(text(value));
                    self.client_id = text(value);
                }
                "autoConnect" => self.auto_connect = js_truthy(value),
                "usetls" => self.usetls = Some(js_truthy(value)),
                "verifyservercert" => self.verifyservercert = Some(value.clone()),
                "protocolVersion" => self.protocol_version = number(value).unwrap_or(4.0) as u8,
                "keepalive" => self.keepalive = number(value).unwrap_or(60.0) as u16,
                "cleansession" => self.clean = js_truthy(value),
                "username" => self.username = Some(text(value)),
                "password" => self.password = Some(text(value)),
                // Upstream `createLWT`: no topic clears the message.
                "birth" | "close" | "will" => {
                    let empty = serde_json::Map::new();
                    let message = value.as_object().unwrap_or(&empty);
                    let properties = message.get("properties").and_then(Value::as_object).cloned();
                    let properties = MqttV5Message::try_from(properties.unwrap_or_default())?;
                    let topic = message.get("topic").map(text).filter(|topic| !topic.is_empty());
                    let payload = topic.as_ref().map(|_| message.get("payload").map(text).unwrap_or_default());
                    let qos = topic.as_ref().map(|_| message.get("qos").and_then(number).unwrap_or(0.0) as u8);
                    let retain = topic.as_ref().map(|_| {
                        matches!(message.get("retain"), Some(Value::Bool(true)))
                            || matches!(message.get("retain"), Some(Value::String(s)) if s == "true")
                    });
                    match key.as_str() {
                        "birth" => {
                            (self.birth_topic, self.birth_payload, self.birth_qos, self.birth_retain) =
                                (topic, payload, qos, retain);
                            self.birth_message = properties;
                        }
                        "close" => {
                            (self.close_topic, self.close_payload, self.close_qos, self.close_retain) =
                                (topic, payload, qos, retain);
                            self.close_message = properties;
                        }
                        _ => {
                            (self.will_topic, self.will_payload, self.will_qos, self.will_retain) =
                                (topic, payload, qos, retain);
                            self.will_message = properties;
                        }
                    }
                }
                _ => {
                    return Err(crate::PnexFlowError::NotSupported(format!(
                        "the MQTT broker option '{key}' of a connect action"
                    ))
                    .into());
                }
            }
        }
        self.update_broker_url(opts.contains_key("url"));
        Ok(())
    }

    /// Upstream: "use url or build a url from usetls://broker:port".
    fn update_broker_url(&mut self, has_url: bool) {
        if !self.url.is_empty() && (has_url || self.brokerurl != self.url) {
            self.brokerurl = self.url.clone();
            return;
        }
        let broker = self.broker.clone().unwrap_or_default();
        if broker.contains("://") {
            self.brokerurl = broker;
            return;
        }
        let scheme = if self.usetls == Some(true) { "mqtts://" } else { "mqtt://" };
        self.brokerurl = if broker.is_empty() {
            format!("{scheme}localhost:1883")
        } else {
            let host = if broker.parse::<std::net::Ipv6Addr>().is_ok() { format!("[{broker}]") } else { broker };
            format!("{scheme}{host}:{}", self.port.filter(|port| *port != 0).unwrap_or(1883))
        };
    }
}

/// The MQTT v5 properties of a birth, close or will message, as the Editor saves them: a number is a
/// text, and the user properties are a JSON text.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(try_from = "serde_json::Map<String, serde_json::Value>")]
struct MqttV5Message {
    properties: MqttBrokerPublishProperties,
    /// For a will message only.
    delay: Option<u32>,
}

impl TryFrom<serde_json::Map<String, serde_json::Value>> for MqttV5Message {
    type Error = crate::PnexFlowError;

    /// Upstream `createLWT`: the short name of the Editor wins over the name of MQTT.js.
    fn try_from(message: serde_json::Map<String, serde_json::Value>) -> Result<Self, Self::Error> {
        use serde_json::Value;
        let get = |short: &str, long: &str| message.get(short).or_else(|| message.get(long));
        let text = |value: Option<&Value>| value.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        let int = |value: Option<&Value>| match value {
            Some(Value::Number(n)) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        let user_properties = match get("userProps", "userProperties") {
            Some(Value::String(s)) if s.trim_start().starts_with('{') => serde_json::from_str(s).map_err(|e| {
                crate::PnexFlowError::InvalidOperation(format!("Invalid user properties of an MQTT message: {e}"))
            })?,
            Some(Value::Object(values)) => values.clone(),
            _ => Default::default(),
        };
        Ok(Self {
            delay: int(get("delay", "willDelayInterval")),
            properties: MqttBrokerPublishProperties {
                payload_format_indicator: message.get("payloadFormatIndicator").and_then(Value::as_bool).map(u8::from),
                message_expiry_interval: int(get("expiry", "messageExpiryInterval")),
                response_topic: text(get("respTopic", "responseTopic")),
                correlation_data: match get("correl", "correlationData") {
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone().into_bytes()),
                    Some(Value::Array(bytes)) => {
                        Some(bytes.iter().filter_map(|byte| byte.as_u64().map(|byte| byte as u8)).collect())
                    }
                    _ => None,
                },
                user_properties: user_properties
                    .into_iter()
                    .filter_map(|(key, value)| Some((key, value.as_str()?.to_owned())))
                    .collect(),
                content_type: text(message.get("contentType")),
            },
        })
    }
}

impl From<MqttBrokerPublishProperties> for rumqttc::v5::mqttbytes::v5::PublishProperties {
    fn from(properties: MqttBrokerPublishProperties) -> Self {
        Self {
            payload_format_indicator: properties.payload_format_indicator,
            message_expiry_interval: properties.message_expiry_interval,
            topic_alias: None,
            response_topic: properties.response_topic,
            correlation_data: properties.correlation_data.map(Into::into),
            user_properties: properties.user_properties,
            subscription_identifiers: Vec::new(),
            content_type: properties.content_type,
        }
    }
}

fn default_keepalive() -> u16 {
    60
}

fn default_clean() -> bool {
    true
}

fn default_auto_connect() -> bool {
    true
}

fn default_protocol_version() -> u8 {
    4
}

fn default_reconnect_period() -> u64 {
    5000
}

fn default_connect_timeout() -> u64 {
    30000
}

/// The largest packet of MQTT, as upstream. The default of rumqttc (10 KB) closes the connection at each
/// larger message.
const MAX_PACKET: usize = 268_435_455;

fn build_v5_options(
    config: &MqttBrokerConfig,
    client_id: String,
    host: String,
    port: u16,
    transport: &Option<Transport>,
) -> rumqttc::v5::MqttOptions {
    let mut options = rumqttc::v5::MqttOptions::new(client_id, host, port);
    if let Some(transport) = transport {
        options.set_transport(transport.clone());
    }
    // shortcut: rumqttc cannot turn off the keepalive of MQTT v5, so 0 is the longest one (18 hours).
    let keepalive = if config.keepalive == 0 { u16::MAX } else { config.keepalive };
    options.set_keep_alive(Duration::from_secs(keepalive as u64));
    options.set_clean_start(config.clean);
    options.set_max_packet_size(Some(MAX_PACKET as u32));
    if let Some(username) = &config.username {
        options.set_credentials(username, config.password.as_deref().unwrap_or_default());
    }
    if let Some(topic) = &config.will_topic {
        let MqttV5Message { properties, delay } = config.will_message.clone();
        let will_properties = rumqttc::v5::mqttbytes::v5::LastWillProperties {
            delay_interval: delay,
            payload_format_indicator: properties.payload_format_indicator,
            message_expiry_interval: properties.message_expiry_interval,
            content_type: properties.content_type,
            response_topic: properties.response_topic,
            correlation_data: properties.correlation_data.map(Into::into),
            user_properties: properties.user_properties,
        };
        options.set_last_will(rumqttc::v5::mqttbytes::v5::LastWill::new(
            topic.clone(),
            config.will_payload.clone().unwrap_or_default().into_bytes(),
            match config.will_qos.unwrap_or_default() {
                1 => rumqttc::v5::mqttbytes::QoS::AtLeastOnce,
                2 => rumqttc::v5::mqttbytes::QoS::ExactlyOnce,
                _ => rumqttc::v5::mqttbytes::QoS::AtMostOnce,
            },
            config.will_retain.unwrap_or(false),
            Some(will_properties),
        ));
    }
    options
}

/// MQTT Broker Node
/// Implements the Node-RED compatible MQTT Broker node logic.
/// MQTT Broker Node
/// Implements the Node-RED compatible MQTT Broker node logic.
#[global_node("mqtt-broker", red_name = "mqtt-broker", module = "node-red")]
#[allow(dead_code)]
pub struct MqttBrokerNode {
    /// Base node state (Node-RED global node pattern)
    base: BaseGlobalNodeState,
    /// Broker configuration. A `connect` action with `msg.broker` replaces it (upstream `setOptions`).
    config: std::sync::RwLock<Arc<MqttBrokerConfig>>,
    /// To find the `tls-config` node when the broker connects: it can come later in the flows.
    engine: crate::runtime::engine::WeakEngine,
    connection_lock: Mutex<()>,
    event_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// MQTT client pool (keyed by clientId)
    clients: Arc<Mutex<HashMap<String, AsyncClient>>>,
    v5_clients: Arc<Mutex<HashMap<String, rumqttc::v5::AsyncClient>>>,
    /// Event loop pool (keyed by clientId)
    event_loops: Arc<Mutex<HashMap<String, EventLoop>>>,
    /// Subscription management (topic -> clientId)
    subscriptions: Arc<Mutex<HashMap<String, String>>>,
    /// Connection state (true if connected)
    connected: Arc<Mutex<bool>>,
    connecting: Arc<Mutex<bool>>,
    reconnect_enabled: Arc<Mutex<bool>>,
    users: Arc<Mutex<HashMap<ElementId, tokio::sync::mpsc::UnboundedSender<MqttBrokerMessage>>>>,
    user_subscriptions: MqttSubscriptions,
}

#[allow(dead_code)]
impl MqttBrokerNode {
    /// Build a new MQTT Broker node from config
    pub fn build(
        engine: &crate::runtime::engine::Engine,
        config: &RedGlobalNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn GlobalNodeBehavior>> {
        let mut broker_config = MqttBrokerConfig::deserialize(super::mqtt_editor_values(&config.rest))?;
        broker_config.username = broker_config.credentials.user.clone();
        broker_config.password = broker_config.credentials.password.clone();
        broker_config.client_id = broker_config
            .clientid
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("nodered{}", &uuid::Uuid::new_v4().to_string()[..8]));
        broker_config.update_broker_url(false);
        let state = BaseGlobalNodeState {
            id: config.id,
            name: config.name.clone(),
            type_str: "mqtt-broker",
            ordering: config.ordering,
            context: engine.get_context_manager().new_context(None, config.id.to_string()),
            disabled: config.disabled,
        };
        let node = MqttBrokerNode {
            base: state,
            config: std::sync::RwLock::new(Arc::new(broker_config)),
            engine: engine.downgrade(),
            connection_lock: Mutex::new(()),
            event_task: Mutex::new(None),
            clients: Arc::new(Mutex::new(HashMap::new())),
            v5_clients: Arc::new(Mutex::new(HashMap::new())),
            event_loops: Arc::new(Mutex::new(HashMap::new())),
            subscriptions: Arc::new(Mutex::new(HashMap::new())),
            connected: Arc::new(Mutex::new(false)),
            connecting: Arc::new(Mutex::new(false)),
            reconnect_enabled: Arc::new(Mutex::new(true)),
            users: Arc::new(Mutex::new(HashMap::new())),
            user_subscriptions: Arc::new(Mutex::new(HashMap::new())),
        };
        Ok(Box::new(node))
    }

    /// Build MQTT options from config, supporting Node-RED compatible fields
    fn build_mqtt_options(&self) -> crate::Result<MqttOptions> {
        let client_id = self.config().client_id.clone();
        let mut opts = MqttOptions::new(client_id.clone(), self.parse_host(), self.parse_port());
        opts.set_keep_alive(Duration::from_secs(self.config().keepalive as u64));
        opts.set_clean_session(self.config().clean);
        opts.set_max_packet_size(MAX_PACKET, MAX_PACKET);

        // Username/password
        if let Some(ref username) = self.config().username {
            opts.set_credentials(username, self.config().password.as_deref().unwrap_or(""));
        }

        if let Some(transport) = self.tls_transport()? {
            opts.set_transport(transport);
        }

        // Will message
        if let Some(ref will_topic) = self.config().will_topic {
            let will_payload = self.config().will_payload.clone().unwrap_or_default().into_bytes();
            let will_qos = match self.config().will_qos {
                Some(0) | None => QoS::AtMostOnce,
                Some(1) => QoS::AtLeastOnce,
                Some(2) => QoS::ExactlyOnce,
                Some(_) => QoS::AtMostOnce,
            };
            let will_retain = self.config().will_retain.unwrap_or(false);
            let will = LastWill {
                topic: will_topic.clone(),
                message: will_payload.into(),
                qos: will_qos,
                retain: will_retain,
            };
            opts.set_last_will(will);
        }

        Ok(opts)
    }

    /// TLS is on when `usetls` is, or when the broker URL is a TLS one (`mqtts://`, ...).
    fn uses_tls(&self) -> bool {
        let config = self.config();
        config.usetls == Some(true)
            || ["mqtts://", "ssl://", "tls://", "wss://"].iter().any(|scheme| config.brokerurl.starts_with(scheme))
    }

    /// The TLS transport: the options of the `tls-config` node when `usetls` names one (upstream
    /// `addTLSOptions`), else `rejectUnauthorized = verifyservercert`.
    fn tls_transport(&self) -> crate::Result<Option<Transport>> {
        if !self.uses_tls() {
            return Ok(None);
        }
        let mut options = super::tls_config::TlsOptions::default();
        if self.config().usetls == Some(true)
            && let Some(id) = self.config().tls.as_deref().filter(|id| !id.is_empty())
            && let Ok(id) = id.parse::<ElementId>()
            && let Some(node) = self.engine.upgrade().and_then(|engine| engine.find_global_node_by_id(&id))
            && let Some(tls_node) = node.as_any().downcast_ref::<super::tls_config::TlsConfigNode>()
        {
            options = tls_node.tls_options();
        }
        if options.reject_unauthorized.is_none() {
            let verify = &self.config().verifyservercert;
            options.reject_unauthorized = Some(
                matches!(verify, Some(serde_json::Value::Bool(true)))
                    || matches!(verify, Some(serde_json::Value::String(s)) if s == "true"),
            );
        }
        if options.servername.is_some() {
            // rumqttc sends the broker host as the SNI, and has no option for another name.
            return Err(crate::PnexFlowError::NotSupported(
                "a TLS server name for MQTT brokers is not supported".to_owned(),
            )
            .into());
        }
        let config = super::tls_client::client_config(&options)?;
        Ok(Some(Transport::tls_with_config(rumqttc::TlsConfiguration::Rustls(config))))
    }

    /// The host of the broker URL.
    fn parse_host(&self) -> String {
        let url = url::Url::parse(&self.config().brokerurl).ok();
        let host = url.as_ref().and_then(|url| url.host_str()).unwrap_or("localhost");
        host.trim_start_matches('[').trim_end_matches(']').to_owned()
    }

    /// The port of the broker URL, else the default port of its scheme.
    fn parse_port(&self) -> u16 {
        let url = self.config().brokerurl.clone();
        url::Url::parse(&url).ok().and_then(|url| url.port()).unwrap_or(if url.starts_with("mqtts://") {
            8883
        } else {
            1883
        })
    }

    /// The current configuration.
    fn config(&self) -> Arc<MqttBrokerConfig> {
        self.config.read().expect("mqtt broker config lock").clone()
    }

    /// Upstream `setOptions(opts)`, which a `connect` action with `msg.broker` calls.
    pub fn set_options(&self, opts: &serde_json::Map<String, serde_json::Value>) -> crate::Result<()> {
        let mut config = (*self.config()).clone();
        config.set_options(opts)?;
        *self.config.write().expect("mqtt broker config lock") = Arc::new(config);
        Ok(())
    }

    /// Upstream `node.brokerurl`.
    pub fn broker_url(&self) -> String {
        self.config().brokerurl.clone()
    }

    /// Upstream `handleConnectAction`: connect, or with `force`, reconnect with the new options.
    async fn connect_action(&self, options: Option<&serde_json::Map<String, serde_json::Value>>) -> crate::Result<()> {
        let can_connect = !self.is_connected().await && !*self.connecting.lock().await;
        match options {
            Some(options) if can_connect => self.set_options(options)?,
            None if can_connect => (),
            None => return Ok(()),
            Some(options) if options.get("force").is_some_and(js_truthy) => {
                self.disconnect().await?;
                self.set_options(options)?;
            }
            Some(_) => {
                return Err(crate::PnexFlowError::InvalidOperation(
                    "mqtt.errors.invalid-action-alreadyconnected".to_owned(),
                )
                .into());
            }
        }
        self.connect().await
    }

    /// Connect to the MQTT broker and store the client in the pool
    pub async fn connect(&self) -> crate::Result<()> {
        let _connection_guard = self.connection_lock.lock().await;
        if let Some(topic) = &self.config().birth_topic
            && !is_valid_publish_topic(topic)
        {
            return Err(crate::PnexFlowError::invalid_operation("Invalid MQTT birth topic"));
        }
        // rumqttc panics.
        if self.config().protocol_version == 5 && (1..5).contains(&self.config().keepalive) {
            return Err(crate::PnexFlowError::NotSupported(
                "a keepalive of less than 5 seconds with MQTT v5 (0 turns it off)".to_owned(),
            )
            .into());
        }
        if self.is_connected().await || *self.connecting.lock().await {
            return Ok(());
        }
        if !self.clients.lock().await.is_empty() || !self.v5_clients.lock().await.is_empty() {
            return Ok(());
        }
        *self.reconnect_enabled.lock().await = true;
        *self.connecting.lock().await = true;
        if self.config().protocol_version == 5 {
            return self.connect_v5().await;
        }
        let opts = self.build_mqtt_options()?;

        let client_id = opts.client_id().to_string();
        let (client, mut event_loop) = AsyncClient::new(opts, 100);
        // Set connection timeout directly on event_loop's network options
        event_loop
            .network_options
            .set_connection_timeout(Duration::from_millis(self.config().connect_timeout).as_secs());

        // Spawn event loop in background (do not store event_loop after move)
        let connected = self.connected.clone();
        let connecting = self.connecting.clone();
        let reconnect_enabled = self.reconnect_enabled.clone();
        let users = self.users.clone();
        let user_subscriptions = self.user_subscriptions.clone();
        let birth = self.config().birth_topic.clone().map(|topic| {
            (
                topic,
                self.config().birth_payload.clone().unwrap_or_default(),
                self.config().birth_qos.unwrap_or(0),
                self.config().birth_retain.unwrap_or(false),
            )
        });
        let reconnect_period = self.config().reconnect_period;
        let task = tokio::spawn(async move {
            // As the store of MQTT.js: what a lost connection did not deliver, then what is left to send again.
            // rumqttc clears its `pending` when the broker has no session.
            let mut saved: VecDeque<rumqttc::Request> = VecDeque::new();
            let mut resend: VecDeque<rumqttc::Request> = VecDeque::new();
            loop {
                // One by one: rumqttc sends `pending` past its in-flight limit, and keeps one collision only.
                if event_loop.pending.is_empty()
                    && event_loop.state.collision.is_none()
                    && event_loop.state.inflight() < event_loop.mqtt_options.inflight()
                    && let Some(request) = resend.pop_front()
                {
                    event_loop.pending.push_back(request);
                }
                match event_loop.poll().await {
                    Ok(rumqttc::Event::Incoming(rumqttc::Packet::Publish(publish))) => {
                        let topic = publish.topic.clone();
                        let message = MqttBrokerMessage {
                            topic: topic.clone(),
                            payload: publish.payload.to_vec(),
                            qos: match publish.qos {
                                QoS::AtMostOnce => 0,
                                QoS::AtLeastOnce => 1,
                                QoS::ExactlyOnce => 2,
                            },
                            retain: publish.retain,
                            v5_properties: None,
                        };
                        let users_guard = users.lock().await;
                        let subscriptions_guard = user_subscriptions.lock().await;
                        for (user_id, topics) in subscriptions_guard.iter() {
                            if topics.iter().any(|(filter, _, _)| mqtt_topic_matches(filter, &topic))
                                && let Some(sender) = users_guard.get(user_id)
                            {
                                let _ = sender.send(message.clone());
                            }
                        }
                    }
                    Ok(rumqttc::Event::Incoming(rumqttc::Packet::ConnAck(connack))) => {
                        if connack.code == rumqttc::ConnectReturnCode::Success {
                            let mut conn = connected.lock().await;
                            *conn = true;
                            *connecting.lock().await = false;
                            drop(conn);
                            let subscriptions = user_subscriptions
                                .lock()
                                .await
                                .values()
                                .flat_map(|topics| topics.iter().cloned())
                                .collect::<Vec<_>>();
                            for request in saved.drain(..) {
                                match request {
                                    rumqttc::Request::Publish(mut publish) => {
                                        publish.dup = publish.pkid != 0;
                                        resend.push_back(rumqttc::Request::Publish(publish));
                                    }
                                    // The topics in use are subscribed below.
                                    rumqttc::Request::Subscribe(_) => {}
                                    // The rest only has a meaning in the session it comes from.
                                    request if connack.session_present => event_loop.pending.push_back(request),
                                    _ => {}
                                }
                            }
                            // Not through the client: this task empties its bounded channel.
                            for (topic, qos, _) in subscriptions {
                                if !rumqttc::valid_filter(&topic) {
                                    continue;
                                }
                                let qos = match qos {
                                    1 => QoS::AtLeastOnce,
                                    2 => QoS::ExactlyOnce,
                                    _ => QoS::AtMostOnce,
                                };
                                let subscribe = rumqttc::Subscribe::new(topic, qos);
                                event_loop.pending.push_back(rumqttc::Request::Subscribe(subscribe));
                            }
                            if let Some((topic, payload, qos, retain)) = &birth {
                                let qos = match *qos {
                                    1 => QoS::AtLeastOnce,
                                    2 => QoS::ExactlyOnce,
                                    _ => QoS::AtMostOnce,
                                };
                                let mut publish = rumqttc::Publish::new(topic, qos, payload.as_bytes());
                                publish.retain = *retain;
                                resend.push_back(rumqttc::Request::Publish(publish));
                            }
                        }
                    }
                    Ok(rumqttc::Event::Outgoing(rumqttc::Outgoing::Disconnect)) => break,
                    Ok(_) => {}
                    Err(e) => {
                        log::error!("MQTT event loop error: {e}");
                        let mut conn = connected.lock().await;
                        *conn = false;
                        *connecting.lock().await = false;
                        drop(conn);
                        if !*reconnect_enabled.lock().await || reconnect_period == 0 {
                            break;
                        }
                        saved.extend(resend.drain(..));
                        saved.extend(event_loop.pending.drain(..));
                        saved.extend(event_loop.state.collision.take().map(rumqttc::Request::Publish));
                        // In-flight messages have a packet id and go first.
                        saved
                            .make_contiguous()
                            .sort_by_key(|request| matches!(request, rumqttc::Request::Publish(p) if p.pkid == 0));
                        tokio::time::sleep(Duration::from_millis(reconnect_period)).await;
                    }
                }
            }
        });

        *self.event_task.lock().await = Some(task);
        // Store client only
        self.clients.lock().await.insert(client_id, client);
        Ok(())
    }

    async fn connect_v5(&self) -> crate::Result<()> {
        let config = (*self.config()).clone();
        let host = self.parse_host();
        let port = self.parse_port();
        let transport = self.tls_transport()?;
        let options = build_v5_options(&config, self.config().client_id.clone(), host, port, &transport);
        let (client, mut event_loop) = rumqttc::v5::AsyncClient::new(options, 100);
        let client_id = self.config().client_id.clone();
        let connected = self.connected.clone();
        let connecting = self.connecting.clone();
        let reconnect_enabled = self.reconnect_enabled.clone();
        let users = self.users.clone();
        let user_subscriptions = self.user_subscriptions.clone();
        let birth = self.config().birth_topic.clone().map(|topic| {
            (
                topic,
                self.config().birth_payload.clone().unwrap_or_default(),
                self.config().birth_qos.unwrap_or_default(),
                self.config().birth_retain.unwrap_or(false),
                self.config().birth_message.properties.clone(),
            )
        });
        let reconnect_period = self.config().reconnect_period;
        self.v5_clients.lock().await.insert(client_id, client);
        let task = tokio::spawn(async move {
            use rumqttc::v5::Request;
            // See `connect`: `saved` and `resend` have the same role.
            let mut saved: VecDeque<Request> = VecDeque::new();
            let mut resend: VecDeque<Request> = VecDeque::new();
            let mut max_inflight = u16::MAX;
            loop {
                if event_loop.pending.is_empty()
                    && event_loop.state.collision.is_none()
                    && event_loop.state.inflight() < max_inflight
                    && let Some(request) = resend.pop_front()
                {
                    event_loop.pending.push_back(request);
                }
                match event_loop.poll().await {
                    Ok(rumqttc::v5::Event::Incoming(rumqttc::v5::mqttbytes::v5::Packet::ConnAck(connack)))
                        if connack.code == rumqttc::v5::mqttbytes::v5::ConnectReturnCode::Success =>
                    {
                        *connected.lock().await = true;
                        *connecting.lock().await = false;
                        let subscriptions = user_subscriptions
                            .lock()
                            .await
                            .values()
                            .flat_map(|topics| topics.iter().cloned())
                            .collect::<Vec<_>>();
                        max_inflight = connack.properties.as_ref().and_then(|p| p.receive_max).unwrap_or(u16::MAX);
                        for request in saved.drain(..) {
                            match request {
                                Request::Publish(mut publish) => {
                                    publish.dup = publish.pkid != 0;
                                    resend.push_back(Request::Publish(publish));
                                }
                                Request::Subscribe(_) => {}
                                request if connack.session_present => event_loop.pending.push_back(request),
                                _ => {}
                            }
                        }
                        for (topic, qos, options) in subscriptions {
                            if rumqttc::valid_filter(&topic) {
                                let (filter, properties) = v5_subscription(&topic, qos, &options);
                                let subscribe = rumqttc::v5::mqttbytes::v5::Subscribe::new(filter, Some(properties));
                                event_loop.pending.push_back(Request::Subscribe(subscribe));
                            }
                        }
                        if let Some((topic, payload, qos, retain, properties)) = birth.clone() {
                            let qos = match qos {
                                1 => rumqttc::v5::mqttbytes::QoS::AtLeastOnce,
                                2 => rumqttc::v5::mqttbytes::QoS::ExactlyOnce,
                                _ => rumqttc::v5::mqttbytes::QoS::AtMostOnce,
                            };
                            let mut publish =
                                rumqttc::v5::mqttbytes::v5::Publish::new(topic, qos, payload, Some(properties.into()));
                            publish.retain = retain;
                            resend.push_back(Request::Publish(publish));
                        }
                    }
                    Ok(rumqttc::v5::Event::Incoming(rumqttc::v5::mqttbytes::v5::Packet::Publish(publish))) => {
                        let message = MqttBrokerMessage {
                            topic: String::from_utf8_lossy(&publish.topic).into_owned(),
                            payload: publish.payload.to_vec(),
                            qos: publish.qos as u8,
                            retain: publish.retain,
                            v5_properties: publish.properties.map(|properties| MqttBrokerPublishProperties {
                                payload_format_indicator: properties.payload_format_indicator,
                                message_expiry_interval: properties.message_expiry_interval,
                                response_topic: properties.response_topic,
                                correlation_data: properties.correlation_data.map(|value| value.to_vec()),
                                user_properties: properties.user_properties,
                                content_type: properties.content_type,
                            }),
                        };
                        let users_guard = users.lock().await;
                        let subscriptions_guard = user_subscriptions.lock().await;
                        for (user_id, topics) in subscriptions_guard.iter() {
                            if topics.iter().any(|(filter, _, _)| mqtt_topic_matches(filter, &message.topic))
                                && let Some(sender) = users_guard.get(user_id)
                            {
                                let _ = sender.send(message.clone());
                            }
                        }
                    }
                    Ok(rumqttc::v5::Event::Outgoing(rumqttc::Outgoing::Disconnect)) => break,
                    Ok(_) => {}
                    Err(error) => {
                        log::warn!("MQTT broker V5 event loop stopped: {error}");
                        *connected.lock().await = false;
                        *connecting.lock().await = false;
                        if !*reconnect_enabled.lock().await || reconnect_period == 0 {
                            *connecting.lock().await = false;
                            break;
                        }
                        saved.extend(resend.drain(..));
                        saved.extend(event_loop.pending.drain(..));
                        saved.extend(event_loop.state.collision.take().map(Request::Publish));
                        saved
                            .make_contiguous()
                            .sort_by_key(|request| matches!(request, Request::Publish(p) if p.pkid == 0));
                        tokio::time::sleep(Duration::from_millis(reconnect_period)).await;
                    }
                }
            }
        });
        *self.event_task.lock().await = Some(task);
        Ok(())
    }

    async fn register_user(
        &self,
        user_id: ElementId,
        sender: tokio::sync::mpsc::UnboundedSender<MqttBrokerMessage>,
    ) -> crate::Result<()> {
        self.users.lock().await.insert(user_id, sender);
        self.user_subscriptions.lock().await.entry(user_id).or_default();
        if self.config().auto_connect && !self.is_connected().await {
            self.connect().await?;
        }
        Ok(())
    }

    /// Disconnect all clients
    pub async fn disconnect(&self) -> crate::Result<()> {
        let _connection_guard = self.connection_lock.lock().await;
        *self.reconnect_enabled.lock().await = false;
        *self.connecting.lock().await = false;
        let mut clients = self.clients.lock().await;
        for client in clients.values() {
            if let Some(topic) = &self.config().close_topic {
                let qos = match self.config().close_qos.unwrap_or(0) {
                    1 => QoS::AtLeastOnce,
                    2 => QoS::ExactlyOnce,
                    _ => QoS::AtMostOnce,
                };
                let _ = client
                    .publish(
                        topic,
                        qos,
                        self.config().close_retain.unwrap_or(false),
                        self.config().close_payload.clone().unwrap_or_default(),
                    )
                    .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let _ = tokio::time::timeout(Duration::from_millis(500), client.disconnect()).await;
        }
        clients.clear();
        let v5_clients = self.v5_clients.lock().await.values().cloned().collect::<Vec<_>>();
        for client in v5_clients {
            if let Some(topic) = &self.config().close_topic {
                let properties = self.config().close_message.properties.clone().into();
                let _ = client
                    .publish_with_properties(
                        topic,
                        match self.config().close_qos.unwrap_or_default() {
                            1 => rumqttc::v5::mqttbytes::QoS::AtLeastOnce,
                            2 => rumqttc::v5::mqttbytes::QoS::ExactlyOnce,
                            _ => rumqttc::v5::mqttbytes::QoS::AtMostOnce,
                        },
                        self.config().close_retain.unwrap_or(false),
                        self.config().close_payload.clone().unwrap_or_default(),
                        properties,
                    )
                    .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let _ = tokio::time::timeout(Duration::from_millis(500), client.disconnect()).await;
        }
        self.v5_clients.lock().await.clear();
        // Not connected: the event loop only waits for its next reconnect, nothing to flush.
        let grace = if *self.connected.lock().await { 500 } else { 0 };
        if let Some(mut task) = self.event_task.lock().await.take()
            && tokio::time::timeout(Duration::from_millis(grace), &mut task).await.is_err()
        {
            task.abort();
            let _ = task.await;
        }
        let mut conn = self.connected.lock().await;
        *conn = false;
        Ok(())
    }

    /// Reconnect logic: disconnect then connect
    pub async fn reconnect(&self) -> crate::Result<()> {
        self.disconnect().await?;
        self.connect().await
    }

    /// Check if broker is connected
    pub async fn is_connected(&self) -> bool {
        *self.connected.lock().await
    }

    /// Get a client by clientId (for use by mqtt_in/mqtt_out)
    pub async fn get_client(&self, client_id: &str) -> Option<AsyncClient> {
        self.clients.lock().await.get(client_id).cloned()
    }

    /// Add a subscription (topic -> clientId)
    pub async fn add_subscription(&self, topic: &str, client_id: &str) {
        self.subscriptions.lock().await.insert(topic.to_string(), client_id.to_string());
    }

    /// Remove a subscription
    pub async fn remove_subscription(&self, topic: &str) {
        self.subscriptions.lock().await.remove(topic);
    }

    /// List all subscriptions
    pub async fn list_subscriptions(&self) -> Vec<String> {
        self.subscriptions.lock().await.keys().cloned().collect()
    }
}

/// The v5 filter of a subscription, and its properties.
fn v5_subscription(
    topic: &str,
    qos: u8,
    options: &MqttSubscriptionOptions,
) -> (rumqttc::v5::mqttbytes::v5::Filter, rumqttc::v5::mqttbytes::v5::SubscribeProperties) {
    use rumqttc::v5::mqttbytes::{QoS, v5};
    let mut filter = v5::Filter::new(
        topic,
        match qos {
            1 => QoS::AtLeastOnce,
            2 => QoS::ExactlyOnce,
            _ => QoS::AtMostOnce,
        },
    );
    filter.preserve_retain = options.retain_as_published;
    filter.nolocal = options.no_local;
    filter.retain_forward_rule = match options.retain_handling {
        1 => v5::RetainForwardRule::OnNewSubscribe,
        2 => v5::RetainForwardRule::Never,
        _ => v5::RetainForwardRule::OnEverySubscribe,
    };
    let properties = v5::SubscribeProperties {
        id: options.subscription_identifier.map(|id| id as usize),
        user_properties: Vec::new(),
    };
    (filter, properties)
}

fn mqtt_topic_matches(filter: &str, topic: &str) -> bool {
    let filters = filter.split('/');
    let topics = topic.split('/');
    let mut topic_iter = topics;
    for level in filters {
        match level {
            "#" => return true,
            "+" => {
                if topic_iter.next().is_none() {
                    return false;
                }
            }
            value => {
                if topic_iter.next() != Some(value) {
                    return false;
                }
            }
        }
    }
    topic_iter.next().is_none()
}

fn is_valid_publish_topic(topic: &str) -> bool {
    !topic.is_empty() && !topic.contains(['#', '+']) && !topic.chars().any(char::is_control)
}

type MqttSubscriptions = Arc<Mutex<HashMap<ElementId, Vec<(String, u8, MqttSubscriptionOptions)>>>>;

#[async_trait::async_trait]
impl GlobalNodeBehavior for MqttBrokerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }

    async fn start(self: Arc<Self>, _cancel: CancellationToken) -> crate::Result<()> {
        if self.config().auto_connect {
            self.connect().await?;
        }
        Ok(())
    }

    async fn stop(&self) -> crate::Result<()> {
        self.disconnect().await
    }

    fn mqtt_settings(&self) -> Option<MqttBrokerSettings> {
        let will = self.config().will_message.properties.clone();
        Some(MqttBrokerSettings {
            host: self.parse_host(),
            port: self.parse_port(),
            username: self.config().username.clone(),
            password: self.config().password.clone(),
            tls: self.uses_tls(),
            keepalive: self.config().keepalive,
            clean: self.config().clean,
            client_id: self.config().clientid.clone().filter(|id| !id.is_empty()),
            auto_connect: self.config().auto_connect,
            protocol_version: self.config().protocol_version,
            will_topic: self.config().will_topic.clone(),
            will_payload: self.config().will_payload.clone(),
            will_qos: self.config().will_qos.unwrap_or(0),
            will_retain: self.config().will_retain.unwrap_or(false),
            will_content_type: will.content_type,
            will_response_topic: will.response_topic,
            will_correlation_data: will.correlation_data,
            will_message_expiry_interval: will.message_expiry_interval,
            will_payload_format_indicator: will.payload_format_indicator,
            will_user_properties: will.user_properties,
            birth_topic: self.config().birth_topic.clone(),
            birth_payload: self.config().birth_payload.clone(),
            birth_qos: self.config().birth_qos.unwrap_or(0),
            birth_retain: self.config().birth_retain.unwrap_or(false),
            close_topic: self.config().close_topic.clone(),
            close_payload: self.config().close_payload.clone(),
            close_qos: self.config().close_qos.unwrap_or(0),
            close_retain: self.config().close_retain.unwrap_or(false),
        })
    }

    async fn mqtt_register_user(
        &self,
        user_id: ElementId,
        sender: tokio::sync::mpsc::UnboundedSender<MqttBrokerMessage>,
    ) -> crate::Result<()> {
        self.register_user(user_id, sender).await
    }

    async fn mqtt_subscribe_user(
        &self,
        user_id: ElementId,
        topic: &str,
        qos: u8,
        options: MqttSubscriptionOptions,
    ) -> crate::Result<()> {
        let mut subscriptions = self.user_subscriptions.lock().await;
        let topics = subscriptions.entry(user_id).or_default();
        if let Some((_, existing_qos, existing_options)) = topics.iter_mut().find(|(existing, _, _)| existing == topic)
        {
            *existing_qos = qos;
            *existing_options = options;
        } else {
            topics.push((topic.to_owned(), qos, options));
        }
        drop(subscriptions);
        // Upstream: the connection subscribes to the topics of all the users.
        if !self.is_connected().await {
            return Ok(());
        }
        if let Some(client) = self.clients.lock().await.values().next().cloned() {
            client
                .subscribe(
                    topic,
                    match qos {
                        1 => QoS::AtLeastOnce,
                        2 => QoS::ExactlyOnce,
                        _ => QoS::AtMostOnce,
                    },
                )
                .await
                .map_err(|e| crate::PnexFlowError::invalid_operation(&e.to_string()))?;
        } else if let Some(client) = self.v5_clients.lock().await.values().next().cloned() {
            let (filter, properties) = v5_subscription(topic, qos, &options);
            client
                .subscribe_many_with_properties([filter], properties)
                .await
                .map_err(|e| crate::PnexFlowError::invalid_operation(&e.to_string()))?;
        }
        Ok(())
    }

    async fn mqtt_unsubscribe_user(&self, user_id: ElementId, topic: &str) -> crate::Result<()> {
        if let Some(topics) = self.user_subscriptions.lock().await.get_mut(&user_id) {
            topics.retain(|(value, _, _)| value != topic);
        }
        let still_used = self
            .user_subscriptions
            .lock()
            .await
            .values()
            .any(|topics| topics.iter().any(|(value, _, _)| value == topic));
        if still_used || !self.is_connected().await {
            return Ok(());
        }
        if let Some(client) = self.clients.lock().await.values().next().cloned() {
            client.unsubscribe(topic).await.map_err(|e| crate::PnexFlowError::invalid_operation(&e.to_string()))?;
        } else if let Some(client) = self.v5_clients.lock().await.values().next().cloned() {
            client.unsubscribe(topic).await.map_err(|e| crate::PnexFlowError::invalid_operation(&e.to_string()))?;
        }
        Ok(())
    }

    async fn mqtt_connect(&self) -> crate::Result<()> {
        self.connect().await
    }

    async fn mqtt_disconnect(&self) -> crate::Result<()> {
        self.disconnect().await
    }

    async fn mqtt_connect_action(
        &self,
        options: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> crate::Result<()> {
        self.connect_action(options).await
    }

    async fn mqtt_publish(
        &self,
        topic: &str,
        qos: u8,
        retain: bool,
        payload: Vec<u8>,
        properties: Option<MqttBrokerPublishProperties>,
    ) -> crate::Result<()> {
        if !self.is_connected().await {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(self.config().connect_timeout);
            while !self.is_connected().await && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if !self.is_connected().await {
                return Err(crate::PnexFlowError::invalid_operation("MQTT broker is not connected"));
            }
        }
        if self.config().protocol_version == 5 {
            let client = self
                .v5_clients
                .lock()
                .await
                .values()
                .next()
                .cloned()
                .ok_or_else(|| crate::PnexFlowError::invalid_operation("MQTT broker is not connected"))?;
            let properties = properties.unwrap_or_default().into();
            client
                .publish_with_properties(
                    topic,
                    match qos {
                        1 => rumqttc::v5::mqttbytes::QoS::AtLeastOnce,
                        2 => rumqttc::v5::mqttbytes::QoS::ExactlyOnce,
                        _ => rumqttc::v5::mqttbytes::QoS::AtMostOnce,
                    },
                    retain,
                    payload,
                    properties,
                )
                .await
                .map_err(|e| crate::PnexFlowError::invalid_operation(&e.to_string()))
        } else {
            let client = self
                .clients
                .lock()
                .await
                .values()
                .next()
                .cloned()
                .ok_or_else(|| crate::PnexFlowError::invalid_operation("MQTT broker is not connected"))?;
            client
                .publish(
                    topic,
                    match qos {
                        1 => QoS::AtLeastOnce,
                        2 => QoS::ExactlyOnce,
                        _ => QoS::AtMostOnce,
                    },
                    retain,
                    payload,
                )
                .await
                .map_err(|e| crate::PnexFlowError::invalid_operation(&e.to_string()))
        }
    }

    async fn mqtt_unregister_user(&self, user_id: ElementId) -> crate::Result<()> {
        self.users.lock().await.remove(&user_id);
        self.user_subscriptions.lock().await.remove(&user_id);
        Ok(())
    }

    // Only get_base() is required by GlobalNodeBehavior.
    // If async lifecycle is needed, extend the trait and implement here.
}

// Credential fields, as `registerType` declares them in `10-mqtt.js`.
inventory::submit! {
    crate::runtime::credentials::CredentialsDefinition { type_name: "mqtt-broker", fields: &[("user", "text"), ("password", "password")] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        value.as_object().cloned().unwrap()
    }

    /// Upstream spec: 'should use the url from a repeated "connect" action'.
    #[test]
    fn a_repeated_connect_action_keeps_its_url() {
        let mut config: MqttBrokerConfig =
            serde_json::from_value(serde_json::json!({"broker": "localhost", "port": 1883, "autoConnect": false}))
                .unwrap();
        config.update_broker_url(false);
        assert_eq!(config.brokerurl, "mqtt://localhost:1883");
        config.set_options(&options(serde_json::json!({"url": "mqtts://broker.example.com"}))).unwrap();
        assert_eq!(config.brokerurl, "mqtts://broker.example.com");
        config.set_options(&options(serde_json::json!({"url": "mqtts://broker.example.com"}))).unwrap();
        assert_eq!(config.brokerurl, "mqtts://broker.example.com");
        config.set_options(&options(serde_json::json!({"broker": "broker2.example.com", "port": 1884}))).unwrap();
        assert_eq!(config.brokerurl, "mqtt://broker2.example.com:1884");
        config.set_options(&options(serde_json::json!({"birth": {"topic": "t", "payload": "up"}}))).unwrap();
        assert_eq!(config.birth_topic.as_deref(), Some("t"));
        assert!(config.set_options(&options(serde_json::json!({"sessionExpiry": 10}))).is_err());
    }

    /// As the Editor saves them, and as an action gives them (node-red PR 6056).
    #[test]
    fn the_v5_properties_of_the_lifecycle_messages() {
        let saved = serde_json::json!({"contentType": "text/plain", "userProps": " {\"a\":\"b\"}", "respTopic": "r",
            "correl": "c", "expiry": "30", "delay": "5"});
        let mut config: MqttBrokerConfig =
            serde_json::from_value(serde_json::json!({"willMsg": saved, "birthMsg": saved, "closeMsg": {}})).unwrap();
        assert_eq!(config.will_message.delay, Some(5));
        for message in [&config.will_message, &config.birth_message] {
            assert_eq!(message.properties.user_properties, [("a".to_owned(), "b".to_owned())]);
            assert_eq!(message.properties.message_expiry_interval, Some(30));
            assert_eq!(message.properties.response_topic.as_deref(), Some("r"));
        }
        let close = serde_json::json!({"close": {"topic": "t", "properties": {"userProperties": {"x": "y"}}}});
        config.set_options(&options(close)).unwrap();
        assert_eq!(config.close_message.properties.user_properties, [("x".to_owned(), "y".to_owned())]);
        let bad = serde_json::json!({"willMsg": {"userProps": "{bad"}});
        assert!(serde_json::from_value::<MqttBrokerConfig>(bad).is_err());
    }

    /// A packet of less than 128 bytes: its first byte and its body.
    async fn read_packet(stream: &mut tokio::net::TcpStream) -> Option<(u8, Vec<u8>)> {
        use tokio::io::AsyncReadExt;
        let mut head = [0; 2];
        stream.read_exact(&mut head).await.ok()?;
        let mut body = vec![0; head[1] as usize];
        stream.read_exact(&mut body).await.ok()?;
        Some((head[0], body))
    }

    /// Accept a client and answer its `CONNECT` with "no session".
    async fn accept(listener: &tokio::net::TcpListener, version: u8) -> tokio::net::TcpStream {
        use tokio::io::AsyncWriteExt;
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(read_packet(&mut stream).await.unwrap().0, 0x10);
        let connack: &[u8] = if version == 5 { &[0x20, 3, 0, 0, 0] } else { &[0x20, 2, 0, 0] };
        stream.write_all(connack).await.unwrap();
        stream
    }

    fn broker(port: u16, version: u8) -> (Engine, Arc<dyn GlobalNodeBehavior>) {
        let engine = crate::runtime::engine::build_test_engine(serde_json::json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "mqtt-broker", "broker": "127.0.0.1", "port": port, "autoConnect": false,
             "protocolVersion": version, "reconnectPeriod": 10},
        ]))
        .unwrap();
        let node = engine.find_global_node_by_id(&"1".parse().unwrap()).unwrap();
        (engine, node)
    }

    #[tokio::test]
    async fn more_subscriptions_than_the_channel_holds_are_all_sent() {
        for version in [4, 5] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (_engine, node) = broker(listener.local_addr().unwrap().port(), version);
            for i in 0..150 {
                node.mqtt_subscribe_user(ElementId::new(), &format!("t/{i}"), 0, Default::default()).await.unwrap();
            }
            node.mqtt_connect().await.unwrap();
            let received = tokio::time::timeout(Duration::from_secs(5), async {
                let mut stream = accept(&listener, version).await;
                for _ in 0..150 {
                    assert_eq!(read_packet(&mut stream).await.unwrap().0, 0x82);
                }
            });
            received.await.expect("a SUBSCRIBE for each topic");
            node.mqtt_disconnect().await.unwrap();
        }
    }

    /// node-red#4509: a network that is off closes no connection. Without a keepalive, nothing sees it.
    #[tokio::test]
    async fn a_silent_broker_is_disconnected_after_the_keepalive() {
        // MQTT v5: two times 5 seconds, less than the timeout.
        let cases = [(4, 1), (4, 0), (5, 5), (5, 0)].map(|(version, keepalive)| async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let engine = crate::runtime::engine::build_test_engine(serde_json::json!([
                {"id": "100", "type": "tab"},
                {"id": "1", "type": "mqtt-broker", "broker": "127.0.0.1", "autoConnect": false,
                 "port": listener.local_addr().unwrap().port(), "protocolVersion": version,
                 "keepalive": keepalive, "reconnectPeriod": 10},
            ]))
            .unwrap();
            let node = engine.find_global_node_by_id(&"1".parse().unwrap()).unwrap();
            node.mqtt_connect().await.unwrap();
            let _silent = accept(&listener, version).await;
            let again = tokio::time::timeout(Duration::from_secs(12), accept(&listener, version)).await;
            assert_eq!(again.is_ok(), keepalive != 0, "version {version}, keepalive {keepalive}");
            node.mqtt_disconnect().await.unwrap();
        });
        futures_util::future::join_all(cases).await;
    }

    #[tokio::test]
    async fn an_unacknowledged_message_is_sent_again_after_a_reconnect() {
        for version in [4, 5] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (_engine, node) = broker(listener.local_addr().unwrap().port(), version);
            node.mqtt_connect().await.unwrap();
            let exchange = tokio::time::timeout(Duration::from_secs(5), async {
                let mut stream = accept(&listener, version).await;
                node.mqtt_publish("t", 1, false, b"hello".to_vec(), None).await.unwrap();
                let (header, _) = read_packet(&mut stream).await.unwrap();
                assert_eq!(header, 0x32);
                drop(stream);
                let mut stream = accept(&listener, version).await;
                let (header, body) = read_packet(&mut stream).await.unwrap();
                assert_eq!(header, 0x3a, "a QoS 1 PUBLISH with DUP");
                assert!(body.ends_with(b"hello"));
            });
            exchange.await.expect("the message comes again");
            node.mqtt_disconnect().await.unwrap();
        }
    }
}
