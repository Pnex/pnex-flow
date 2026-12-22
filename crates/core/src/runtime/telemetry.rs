//! The update check: port of Node-RED `runtime/lib/telemetry/index.js` and its metrics (v5.0.12).
//!
//! Off until the user chooses. The `telemetry.enabled` local setting is the choice of the
//! administrator. The `telemetryEnabled` global setting is the choice of the user in the editor,
//! and it wins, unless `telemetry.locked` is set with `enabled = false`. When it is on, the runtime sends its metrics once a day, the first time 30 minutes
//! after the start, to the Node-RED telemetry endpoint. The response gives the latest Node-RED
//! releases: a newer release than the compatibility version of the runtime is an
//! `update-available` runtime event (unless `telemetry.updateNotification` is `false`).

use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::runtime::settings::Settings;

/// Upstream `INITIAL_PING_DELAY`: 30 minutes from the start.
const INITIAL_PING_DELAY: Duration = Duration::from_secs(30 * 60);
const PING_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const ENDPOINT: &str = "https://telemetry.nodered.org/ping";

type DebugFn = Arc<dyn Fn(&str) + Send + Sync>;
type UpdateFn = Arc<dyn Fn(Value) + Send + Sync>;

pub struct Telemetry {
    settings: Arc<Settings>,
    /// The Node-RED version the runtime is compatible with (`env.node-red`).
    version: String,
    debug: DebugFn,
    update: UpdateFn,
    task: Mutex<Option<Sender<()>>>,
}

impl Telemetry {
    pub fn new(settings: Arc<Settings>, version: impl Into<String>) -> Self {
        Telemetry {
            settings,
            version: version.into(),
            debug: Arc::new(|text| log::debug!("{text}")),
            update: Arc::new(|_| {}),
            task: Mutex::new(None),
        }
    }

    /// Where the `runtime.log.debug` messages go.
    pub fn with_debug(mut self, debug: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.debug = Arc::new(debug);
        self
    }

    /// What publishes the `update-available` runtime event (retained).
    pub fn with_update(mut self, update: impl Fn(Value) + Send + Sync + 'static) -> Self {
        self.update = Arc::new(update);
        self
    }

    /// Upstream `telemetry.init`: start the schedule when telemetry is on.
    pub fn init(self) -> Self {
        if self.is_enabled() == Some(true) {
            self.start();
        }
        self
    }

    /// Upstream `isTelemetryLocked`: the administrator turned telemetry off with
    /// `telemetry = { enabled = false, locked = true }`, and the user cannot turn it on.
    pub fn is_locked(&self) -> bool {
        self.settings.get("telemetry").ok().flatten().is_some_and(|t| t["locked"] == true && t["enabled"] == false)
    }

    /// Upstream `isTelemetryEnabled`: `None` while nobody chose.
    pub fn is_enabled(&self) -> Option<bool> {
        if self.is_locked() {
            return Some(false);
        }
        let telemetry = self.settings.get("telemetry").ok().flatten();
        let runtime_enabled = self.settings.get("telemetryEnabled").ok().flatten();
        if let Some(enabled) = runtime_enabled.as_ref().and_then(Value::as_bool) {
            return Some(enabled);
        }
        telemetry.as_ref().and_then(|t| t.get("enabled")).and_then(Value::as_bool)
    }

    fn update_notification_enabled(&self) -> bool {
        let telemetry = self.settings.get("telemetry").ok().flatten();
        telemetry.and_then(|t| t.get("updateNotification").cloned()) != Some(Value::Bool(false))
    }

    /// Upstream `telemetry.enable`: the choice of the user in the editor.
    pub fn enable(&self) {
        if self.is_locked() {
            (self.debug)("Telemetry is locked by the settings: it stays disabled");
            return;
        }
        if self.settings.available()
            && let Err(e) = self.settings.set("telemetryEnabled", Value::Bool(true))
        {
            log::error!("{e}");
        }
        self.start();
    }

    /// Upstream `telemetry.disable`.
    pub fn disable(&self) {
        if self.settings.available()
            && let Err(e) = self.settings.set("telemetryEnabled", Value::Bool(false))
        {
            log::error!("{e}");
        }
        if self.stop() {
            (self.debug)("Telemetry disabled");
        }
    }

    /// Stop the schedule. Returns `true` when it was running.
    pub fn stop(&self) -> bool {
        self.task.lock().expect("telemetry lock").take().is_some()
    }

    fn start(&self) {
        let mut task = self.task.lock().expect("telemetry lock");
        if task.is_some() {
            return;
        }
        // The cron schedule of upstream: each day at the minute of the first ping.
        let first = chrono::Local::now() + chrono::Duration::from_std(INITIAL_PING_DELAY).unwrap_or_default();
        (self.debug)(&format!(
            "Telemetry enabled. Schedule: {} {} * * *",
            chrono::Timelike::minute(&first),
            chrono::Timelike::hour(&first)
        ));
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        *task = Some(tx);
        let reporter = Reporter {
            settings: self.settings.clone(),
            version: self.version.clone(),
            debug: self.debug.clone(),
            update: self.update.clone(),
        };
        std::thread::spawn(move || {
            let mut wait = INITIAL_PING_DELAY;
            while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(wait) {
                reporter.report();
                wait = PING_INTERVAL;
            }
        });
    }

    /// The metrics that a ping sends.
    pub fn gather(&self) -> Value {
        gather(&self.settings, &self.version)
    }
}

/// The metrics of `metrics/*.js`, each `a.b` key as a nested object.
pub fn gather(settings: &Settings, version: &str) -> Value {
    use crate::runtime::os_info;
    let flat: [(&str, Value); 6] = [
        // 01-core
        ("instanceId", settings.get("instanceId").ok().flatten().unwrap_or(Value::Null)),
        // 02-os
        ("os.type", json!(os_info::os_type())),
        ("os.release", json!(os_info::release())),
        ("os.arch", json!(os_info::arch())),
        // 03-env: no Node.js, so `env.pnex-flow` takes the place of `env.nodejs`.
        ("env.pnex-flow", json!(env!("CARGO_PKG_VERSION"))),
        ("env.node-red", json!(version)),
    ];
    let mut metrics = Map::new();
    for (key, value) in flat {
        let parts: Vec<&str> = key.split('.').collect();
        let mut node = &mut metrics;
        for part in &parts[..parts.len() - 1] {
            let entry = node.entry(*part).or_insert_with(|| Value::Object(Map::new()));
            node = entry.as_object_mut().expect("metrics object");
        }
        node.insert(parts[parts.len() - 1].to_owned(), value);
    }
    Value::Object(metrics)
}

struct Reporter {
    settings: Arc<Settings>,
    version: String,
    debug: DebugFn,
    update: UpdateFn,
}

impl Reporter {
    /// Upstream `report`: send the metrics, then tell about a newer release.
    fn report(&self) {
        let telemetry = Telemetry {
            settings: self.settings.clone(),
            version: self.version.clone(),
            debug: self.debug.clone(),
            update: self.update.clone(),
            task: Mutex::new(None),
        };
        if telemetry.is_enabled() != Some(true) {
            return;
        }
        let metrics = gather(&self.settings, &self.version);
        (self.debug)("Sending telemetry");
        let response = send(&metrics);
        let response = match response {
            Ok(response) => response,
            Err(e) => {
                (self.debug)(&format!("Failed to send telemetry: {e}"));
                return;
            }
        };
        (self.debug)(&format!("Telemetry response: {response}"));
        if let Some(payload) = update_payload(&self.version, &response)
            && telemetry.update_notification_enabled()
        {
            (self.update)(payload);
        }
    }
}

#[cfg(feature = "nodes_http")]
fn send(metrics: &Value) -> Result<Value, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let agent = format!("pnex-flow/{}", env!("CARGO_PKG_VERSION"));
    runtime.block_on(crate::runtime::nodes::network_nodes::http_request::post_json(
        ENDPOINT,
        metrics,
        &agent,
        Duration::from_secs(30),
    ))
}

#[cfg(not(feature = "nodes_http"))]
fn send(_metrics: &Value) -> Result<Value, String> {
    Err(format!("no HTTP client in this build: cannot send to {ENDPOINT}"))
}

/// The `update-available` payload for a response `{"node-red": {"latest", "next"}}`: the latest
/// release when it is newer, else the next beta when the version is between the two.
pub fn update_payload(current: &str, response: &Value) -> Option<Value> {
    let current = semver::Version::parse(current).ok()?;
    let releases = response.get("node-red")?;
    let version = |key: &str| releases.get(key).and_then(Value::as_str).and_then(|v| semver::Version::parse(v).ok());
    let latest = version("latest")?;
    if current < latest {
        log::info!("A new version of Node-RED is available: {latest}");
        return Some(json!({"version": latest.to_string()}));
    }
    let next = version("next")?;
    if current > latest && current < next {
        log::info!("A new beta version of Node-RED is available: {next}");
        return Some(json!({"version": next.to_string()}));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_payloads() {
        let response = json!({"node-red": {"latest": "5.0.10", "next": "5.1.0-beta.1"}});
        assert_eq!(update_payload("5.0.9", &response), Some(json!({"version": "5.0.10"})));
        assert_eq!(update_payload("5.0.10", &response), None);
        assert_eq!(update_payload("5.0.11-beta.0", &response), Some(json!({"version": "5.1.0-beta.1"})));
        assert_eq!(update_payload("x", &response), None);
    }
}
