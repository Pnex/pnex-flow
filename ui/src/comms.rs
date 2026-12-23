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
#[derive(Default, Deserialize)]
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
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_mut))]
    let mut comms = Comms {
        // No warning before the first answer.
        connected: use_signal(|| true),
        debug: use_signal(VecDeque::new),
        status: use_signal(Map::new),
    };
    #[cfg(target_arch = "wasm32")]
    use_future(move || async move {
        let mut events = document::eval(COMMS_JS);
        while let Ok(batch) = events.recv::<Batch>().await {
            comms.take(batch);
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    use_future(move || native::listen(comms));
    #[cfg(target_arch = "wasm32")]
    use_drop(|| {
        let _ = document::eval("window.pnexCommsStop?.();");
    });
    comms
}

/// The client of `/comms` of the desktop application, as `COMMS_JS`: its page has another origin
/// than the runtime, so the runtime would refuse a websocket of the page.
#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio::time::{Instant, sleep, sleep_until};
    use tokio_tungstenite::tungstenite::Message;

    /// What stays from one connection to the next.
    #[derive(Default)]
    pub struct Reader {
        seq: u64,
        /// The login form opens one time for each lost session, not at each new try.
        asked: bool,
    }

    impl Reader {
        /// Adds a message of the runtime to the batch. `false`: it has nothing for the App.
        pub fn read(&mut self, text: &str, time: &str, batch: &mut Batch) -> bool {
            let message: Value = serde_json::from_str(text).unwrap_or_default();
            match message.get("auth").and_then(Value::as_str) {
                Some("ok") => self.asked = false,
                Some("fail") if !self.asked => {
                    self.asked = true;
                    batch.refused = true;
                    return true;
                }
                _ => {}
            }
            let mut changed = false;
            for event in message.as_array().into_iter().flatten() {
                let topic = event["topic"].as_str().unwrap_or_default();
                if topic == "debug" {
                    let mut data = event["data"].clone();
                    if let Some(data) = data.as_object_mut() {
                        data.insert("time".to_owned(), time.into());
                        data.insert("seq".to_owned(), self.seq.into());
                    }
                    self.seq += 1;
                    let Ok(debug) = serde_json::from_value(data) else { continue };
                    if batch.debug.len() == DEBUG_MAX {
                        batch.debug.remove(0);
                    }
                    batch.debug.push(debug);
                } else if let Some(id) = topic.strip_prefix("status/") {
                    batch.status.insert(id.to_owned(), event["data"].clone());
                } else {
                    continue;
                }
                changed = true;
            }
            changed
        }
    }

    pub async fn listen(mut comms: Comms) {
        let language = dioxus_i18n::prelude::i18n().language().to_string();
        let mut reader = Reader::default();
        loop {
            let mut batch = Batch::default();
            let url = crate::api::url("/comms").replacen("http", "ws", 1);
            if let Ok((mut socket, _)) = tokio_tungstenite::connect_async(url).await {
                batch.connected = Some(true);
                let mut flush = Some(Instant::now());
                // The runtime reads the messages in order, so the subscriptions come after the token.
                let token = auth::token().map(|token| serde_json::json!({ "auth": token }));
                let topics = ["debug", "status/#"].map(|topic| serde_json::json!({ "subscribe": topic }));
                let mut open = true;
                for message in token.into_iter().chain(topics) {
                    open &= socket.send(Message::text(message.to_string())).await.is_ok();
                }
                while open {
                    tokio::select! {
                        message = socket.next() => match message {
                            Some(Ok(Message::Text(text))) => {
                                let time = crate::native::time_text(chrono::Local::now(), &language);
                                if reader.read(&text, &time, &mut batch) {
                                    flush.get_or_insert_with(|| Instant::now() + Duration::from_millis(100));
                                }
                            }
                            Some(Ok(_)) => {}
                            _ => open = false,
                        },
                        _ = sleep_until(flush.unwrap_or_else(Instant::now)), if flush.is_some() => {
                            flush = None;
                            comms.take(std::mem::take(&mut batch));
                        }
                    }
                }
            }
            batch.connected = Some(false);
            batch.status.clear();
            comms.take(batch);
            sleep(Duration::from_secs(2)).await;
        }
    }
}

// The events go to the App in batches: a fast flow must not draw the page for each message.
#[cfg(target_arch = "wasm32")]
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
    fn the_desktop_reads_the_messages_of_the_runtime() {
        let (mut reader, mut batch) = (native::Reader::default(), Batch::default());
        let events = r#"[{"topic":"debug","data":{"id":"n","msg":"1"}},{"topic":"status/n","data":{"text":"on"}},{"topic":"hb","data":1}]"#;
        assert!(reader.read(events, "10:00", &mut batch));
        assert!(reader.read(events, "10:01", &mut batch));
        assert_eq!((batch.debug.len(), batch.debug[1].seq, batch.debug[1].time.as_str()), (2, 1, "10:01"));
        assert_eq!(batch.status["n"], json!({"text": "on"}));
        assert!(!reader.read(r#"[{"topic":"hb","data":1}]"#, "", &mut batch));
        // A refused token asks one time, until the runtime accepts one.
        assert!(reader.read(r#"{"auth":"fail"}"#, "", &mut batch) && batch.refused);
        assert!(!reader.read(r#"{"auth":"fail"}"#, "", &mut batch));
        assert!(!reader.read(r#"{"auth":"ok"}"#, "", &mut batch));
        assert!(reader.read(r#"{"auth":"fail"}"#, "", &mut batch));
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
