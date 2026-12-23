#[cfg(feature = "nodes_udp")]
mod udp_out;

#[cfg(feature = "nodes_udp")]
mod udp_in;

/// The ports `udp in` nodes listen on, for the editor's `GET /udp-ports/:id`.
pub fn udp_input_ports_in_use() -> Vec<String> {
    #[cfg(feature = "nodes_udp")]
    return udp_in::udp_input_ports_in_use();
    #[cfg(not(feature = "nodes_udp"))]
    Vec::new()
}

#[cfg(feature = "nodes_tcp")]
mod tcp_out;

#[cfg(feature = "nodes_tcp")]
mod tcp_in;

#[cfg(feature = "nodes_tcp")]
mod tcp_get;

#[cfg(feature = "nodes_http")]
mod http_in;

#[cfg(feature = "nodes_http")]
mod http_out;

#[cfg(feature = "nodes_http")]
pub(crate) mod http_request;

/// The HTTP client of the runtime, for the node plug-ins.
#[cfg(feature = "nodes_http")]
pub use http_request::{Response as HttpResponse, exchange_limited as http_exchange};

#[cfg(feature = "nodes_mqtt")]
mod mqtt_out;

#[cfg(feature = "nodes_mqtt")]
mod mqtt_in;

#[cfg(feature = "nodes_mqtt")]
mod mqtt_broker;

/// The properties of an MQTT node as JavaScript reads them: the editor saves the fields and the lists
/// as text (`port: "1883"`, `birthQos: "0"`, `retain: ""`). An empty text is a value that is not set.
#[cfg(feature = "nodes_mqtt")]
fn mqtt_editor_values(config: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    const NUMBERS: &[&str] = &[
        "port",
        "keepalive",
        "protocolVersion",
        "birthQos",
        "closeQos",
        "willQos",
        "expiry",
        "rh",
        "subscriptionIdentifier",
    ];
    const BOOLEANS: &[&str] = &["birthRetain", "closeRetain", "willRetain", "retain", "nl", "rap"];
    const OPTIONAL: &[&str] = &["birthTopic", "closeTopic", "willTopic", "qos"];
    let mut config = config.clone();
    if let Some(config) = config.as_object_mut() {
        config.retain(|key, value| {
            let key = key.as_str();
            let known = NUMBERS.contains(&key) || BOOLEANS.contains(&key) || OPTIONAL.contains(&key);
            !known || !(value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty()))
        });
        for (key, value) in config.iter_mut() {
            let next = match value.as_str().map(str::trim) {
                // A text that is not a number stays: the error then names it.
                Some(text) if NUMBERS.contains(&key.as_str()) => text.parse::<u64>().ok().map(Value::from),
                Some(text) if BOOLEANS.contains(&key.as_str()) => Some(Value::Bool(text == "true")),
                None if key == "qos" && value.is_number() => Some(Value::String(value.to_string())),
                _ => None,
            };
            if let Some(next) = next {
                *value = next;
            }
        }
    }
    config
}

#[cfg(feature = "nodes_websocket")]
mod websocket_listener;

#[cfg(feature = "nodes_websocket")]
mod websocket_in;

#[cfg(feature = "nodes_websocket")]
mod websocket_out;

#[cfg(feature = "nodes_websocket")]
mod websocket_client;

#[cfg(feature = "nodes_websocket")]
pub mod websocket_session;

/// Proxy choice from `*_proxy` / `no_proxy` (Node-RED `lib/proxyHelper.js`).
pub mod proxy_helper;

// Configuration nodes
mod http_proxy_config;
mod tls_config;

#[cfg(any(feature = "nodes_http", feature = "nodes_mqtt", feature = "nodes_tcp"))]
mod pkcs12;
#[cfg(any(feature = "nodes_http", feature = "nodes_mqtt", feature = "nodes_tcp"))]
mod tls_client;

pub use tls_config::{TlsOptions, tls_options};

/// The rustls configuration of a TLS client, for the node plug-ins.
#[cfg(any(feature = "nodes_http", feature = "nodes_mqtt", feature = "nodes_tcp"))]
pub fn tls_client_config(options: &TlsOptions) -> crate::Result<std::sync::Arc<rustls::ClientConfig>> {
    tls_client::client_config(options)
}

#[cfg(feature = "nodes_tcp")]
mod tcp_session;

#[cfg(feature = "nodes_tcp")]
mod tcp_stream;

#[cfg(all(test, feature = "nodes_mqtt"))]
mod mqtt_editor_tests {
    use super::mqtt_editor_values;
    use serde_json::json;

    #[test]
    fn the_values_that_the_editor_saves_as_text_are_read() {
        let saved = json!({
            "port": "1883", "keepalive": 60, "protocolVersion": "5", "birthQos": "1", "birthTopic": "",
            "birthRetain": "false", "retain": "", "expiry": "", "rh": "0", "qos": 2, "topic": "", "nl": true,
        });
        let expected = json!({
            "port": 1883, "keepalive": 60, "protocolVersion": 5, "birthQos": 1, "birthRetain": false, "rh": 0,
            "qos": "2", "topic": "", "nl": true,
        });
        assert_eq!(mqtt_editor_values(&saved), expected);
        // A bad value stays, thus the deploy fails and names it.
        assert_eq!(mqtt_editor_values(&json!({"port": "abc"})), json!({"port": "abc"}));
    }
}
