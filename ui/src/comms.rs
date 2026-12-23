//! The live events of the runtime: the websocket `/comms` of the Admin API,
//! with the `debug` messages and the node statuses.

use crate::auth;
use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::VecDeque;

/// The debug messages that the App keeps, also in `COMMS_JS`.
const DEBUG_MAX: usize = 100;

/// One message of a `debug` node. `msg` is already text, made by the runtime.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DebugMessage {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub property: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub msg: Value,
    /// Local time of the arrival.
    pub time: String,
    /// Order of arrival, the key in the list.
    pub seq: u64,
}

impl DebugMessage {
    pub fn text(&self) -> String {
        plain(&self.msg)
    }
}

/// The status of a node, as the Editor draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub text: String,
    pub fill: Option<&'static str>,
    pub ring: bool,
}

/// `None` clears the status.
pub fn status(data: &Value) -> Option<Status> {
    let fill = match data.get("fill").and_then(Value::as_str) {
        Some("red") => Some("var(--color-alarm)"),
        Some("green") => Some("var(--color-ok)"),
        Some("yellow") => Some("var(--color-warn)"),
        Some("blue") => Some("var(--color-signal)"),
        Some("grey" | "gray") => Some("var(--color-idle)"),
        _ => None,
    };
    let text = data.get("text").map(plain).unwrap_or_default();
    let ring = data.get("shape").and_then(Value::as_str) == Some("ring");
    (fill.is_some() || !text.is_empty()).then_some(Status { text, fill, ring })
}

fn plain(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// The events of 100 ms. `connected` is there when the connection opened or closed.
#[derive(Deserialize)]
struct Batch {
    connected: Option<bool>,
    /// The runtime refused the token.
    #[serde(default)]
    refused: bool,
    debug: Vec<DebugMessage>,
    /// By node id.
    status: Map<String, Value>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Comms {
    pub connected: Signal<bool>,
    pub debug: Signal<VecDeque<DebugMessage>>,
    /// The raw statuses, by node id.
    pub status: Signal<Map<String, Value>>,
}

impl Comms {
    fn take(&mut self, batch: Batch) {
        if let Some(connected) = batch.connected {
            // A new connection gets all current statuses again.
            self.status.write().clear();
            self.connected.set(connected);
        }
        if batch.refused {
            *auth::ASKED.write() = true;
        }
        if !batch.status.is_empty() {
            self.status.write().extend(batch.status);
        }
        if !batch.debug.is_empty() {
            let mut debug = self.debug.write();
            debug.extend(batch.debug);
            let extra = debug.len().saturating_sub(DEBUG_MAX);
            debug.drain(..extra);
        }
    }
}

/// Connects while the component is there, and again 2 seconds after a loss.
pub fn use_comms() -> Comms {
    let mut comms = Comms {
        // No warning before the first answer.
        connected: use_signal(|| true),
        debug: use_signal(VecDeque::new),
        status: use_signal(Map::new),
    };
    use_future(move || async move {
        let mut events = document::eval(COMMS_JS);
        while let Ok(batch) = events.recv::<Batch>().await {
            comms.take(batch);
        }
    });
    use_drop(|| {
        let _ = document::eval("window.pnexCommsStop?.();");
    });
    comms
}

// The events go to the App in batches: a fast flow must not draw the page for each message.
const COMMS_JS: &str = r#"
const root = document.querySelector('meta[name="pnex-admin-root"]')?.content ?? '';
window.pnexCommsStop?.();
let socket, retry, flush, connected = null, debug = [], status = {}, seq = 0, stopped = false;
// The login form opens one time for each lost session, not at each new try.
let refused = false, asked = false;
const later = () => {
  flush ??= setTimeout(() => {
    flush = undefined;
    dioxus.send({ connected, refused, debug, status });
    connected = null; refused = false; debug = []; status = {};
  }, 100);
};
const connect = () => {
  socket = new WebSocket(location.origin.replace(/^http/, 'ws') + root + '/comms');
  socket.onopen = () => {
    connected = true; status = {};
    later();
    // The runtime reads the messages in order, so the subscriptions come after the token.
    const token = JSON.parse(localStorage.getItem('auth-tokens' + root.replace(/\//g, '-')))?.access_token;
    if (token) socket.send(JSON.stringify({ auth: token }));
    for (const topic of ['debug', 'status/#']) socket.send(JSON.stringify({ subscribe: topic }));
  };
  socket.onmessage = (event) => {
    const messages = JSON.parse(event.data);
    if (messages.auth === 'ok') asked = false;
    if (messages.auth === 'fail' && !asked) {
      asked = refused = true;
      later();
    }
    if (!Array.isArray(messages)) return;
    for (const { topic, data } of messages) {
      if (topic === 'debug') {
        debug.push({ ...data, time: new Date().toLocaleTimeString(), seq: seq++ });
        if (debug.length > 100) debug.shift();
      } else if (topic.startsWith('status/')) {
        status[topic.slice(7)] = data;
      } else continue;
      later();
    }
  };
  socket.onclose = () => {
    if (stopped) return;
    connected = false; status = {};
    later();
    retry = setTimeout(connect, 2000);
  };
};
await new Promise((resolve) => {
  window.pnexCommsStop = () => {
    stopped = true;
    clearTimeout(retry);
    clearTimeout(flush);
    socket.close();
    resolve();
  };
  connect();
});
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_status_has_a_mark_or_a_text() {
        assert_eq!(
            status(&json!({"fill": "red", "shape": "ring", "text": "lost"})),
            Some(Status { text: "lost".into(), fill: Some("var(--color-alarm)"), ring: true })
        );
        assert_eq!(status(&json!({"text": 3})).map(|s| s.text), Some("3".into()));
        assert_eq!(status(&json!({})), None);
    }

    #[test]
    fn reads_a_batch() {
        let batch: Batch = serde_json::from_value(json!({"connected": null, "status": {}, "debug": [
            {"id": "n", "z": "t/s", "path": "t/s", "msg": "1", "format": "number", "time": "10:00", "seq": 0}
        ]}))
        .unwrap();
        assert_eq!(batch.connected, None);
        assert_eq!(batch.debug[0].text(), "1");
    }
}
