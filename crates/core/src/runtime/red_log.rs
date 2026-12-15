// Licensed under the Apache License, Version 2.0
// Copyright Node-RED contributors (`@node-red/util/lib/log.js`)

//! The Node-RED log module (`@node-red/util/lib/log.js`): the messages of the nodes and of the
//! runtime, filtered by the `logging` settings.
//!
//! Each key of `logging` is a logger. `console` is the built-in console logger, with `level`,
//! `metrics` and `audit`. Upstream gives the other loggers a JavaScript `handler`: we have no
//! JavaScript plug-ins, so such a logger is refused, and a logger without a handler is ignored, as
//! upstream. Rust code can add a handler with [`add_handler`].
//!
//! The console logger writes the line of Node-RED (`11 Dec 14:30:00 - [info] [type:name] text`)
//! through the `log` crate, target [`CONSOLE_TARGET`]: the host (log4rs in the `pnex-flow`
//! binary, the JSON logger of pnex-rust) prints it once. The filter of `logging.console` applies
//! first; the host must let the target through.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};

pub const OFF: u8 = 1;
pub const FATAL: u8 = 10;
pub const ERROR: u8 = 20;
pub const WARN: u8 = 30;
pub const INFO: u8 = 40;
pub const DEBUG: u8 = 50;
pub const TRACE: u8 = 60;
pub const AUDIT: u8 = 98;
pub const METRIC: u8 = 99;

/// The `log` crate target of the console logger.
pub const CONSOLE_TARGET: &str = "node-red";

/// A log message: a JSON object with `level`, `msg` and, for a node, `id`, `type`, `name`, `z`,
/// `path`. Metrics and audit events carry their own fields.
pub type LogMsg = Map<String, Value>;

/// Upstream `addHandler`: an object that receives every message, whatever its level.
pub trait LogHandler: Send + Sync {
    fn emit(&self, msg: &LogMsg);
}

struct State {
    handlers: Vec<Arc<dyn LogHandler>>,
    /// When set, the console logger writes here instead of the `log` crate (the test bridge).
    capture: Option<Vec<String>>,
}

static STATE: RwLock<State> = RwLock::new(State { handlers: Vec::new(), capture: None });
/// Read for each message: an atomic, not the lock of `STATE`.
static METRICS: AtomicBool = AtomicBool::new(false);

fn level_number(name: Option<&str>) -> u8 {
    match name {
        Some("off") => OFF,
        Some("fatal") => FATAL,
        Some("error") => ERROR,
        Some("warn") => WARN,
        Some("debug") => DEBUG,
        Some("trace") => TRACE,
        Some("audit") => AUDIT,
        Some("metric") => METRIC,
        // `levels[settings.level] || levels.info`: `info`, `log` and unknown names.
        _ => INFO,
    }
}

fn level_name(level: u8) -> &'static str {
    match level {
        FATAL => "fatal",
        ERROR => "error",
        WARN => "warn",
        INFO => "info",
        DEBUG => "debug",
        TRACE => "trace",
        AUDIT => "audit",
        METRIC => "metric",
        _ => "",
    }
}

/// Upstream `LogHandler` with the console logger as its handler.
struct ConsoleLogger {
    level: u8,
    metrics: bool,
    audit: bool,
}

impl ConsoleLogger {
    fn new(settings: Option<&Value>) -> Self {
        let get = |key: &str| settings.and_then(|s| s.get(key));
        ConsoleLogger {
            level: level_number(get("level").and_then(Value::as_str)),
            metrics: get("metrics").is_some_and(truthy),
            audit: get("audit").is_some_and(truthy),
        }
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

impl LogHandler for ConsoleLogger {
    fn emit(&self, msg: &LogMsg) {
        let level = msg.get("level").and_then(Value::as_u64).unwrap_or(INFO as u64) as u8;
        let report = (level == METRIC && self.metrics) || (level == AUDIT && self.audit) || level <= self.level;
        if report {
            console_line(level, &format_line(level, msg));
        }
    }
}

/// The text of `consoleLogger`, without the timestamp.
fn format_line(level: u8, msg: &LogMsg) -> String {
    if level == METRIC || level == AUDIT {
        return format!("[{}] {}", level_name(level), Value::Object(msg.clone()));
    }
    let node = match msg.get("type").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        Some(node_type) => {
            let name = msg.get("name").filter(|n| truthy(n)).or_else(|| msg.get("id"));
            format!("[{node_type}:{}] ", name.map(js_string).unwrap_or_default())
        }
        None => String::new(),
    };
    let message = match msg.get("msg") {
        // An object with a `message` property: the message (an `Error`, for example).
        Some(Value::Object(object)) if object.get("message").is_some_and(truthy) => js_string(&object["message"]),
        Some(value) => js_string(value),
        None => "undefined".to_owned(),
    };
    format!("[{}] {node}{message}", level_name(level))
}

/// JavaScript string concatenation of a JSON value.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => {
            items.iter().map(|v| if v.is_null() { String::new() } else { js_string(v) }).collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `utilLog`: the date of Node.js `util.log`, then the text.
// shortcut: no colours (upstream uses chalk on a terminal), add them if users ask.
fn console_line(level: u8, text: &str) {
    let line = format!("{} - {text}", chrono::Local::now().format("%-d %b %H:%M:%S"));
    if let Some(capture) = STATE.write().expect("log state").capture.as_mut() {
        capture.push(line);
        return;
    }
    let level = match level {
        FATAL | ERROR => log::Level::Error,
        WARN => log::Level::Warn,
        DEBUG => log::Level::Debug,
        TRACE => log::Level::Trace,
        _ => log::Level::Info,
    };
    log::log!(target: CONSOLE_TARGET, level, "{line}");
}

/// Upstream `init(settings)`, from the `logging` settings. Each call replaces all the handlers.
pub fn init(logging: Option<&Value>) -> crate::Result<()> {
    let mut handlers: Vec<Arc<dyn LogHandler>> = Vec::new();
    let mut metrics = false;
    match logging.and_then(Value::as_object) {
        Some(loggers) if !loggers.is_empty() => {
            for (name, config) in loggers {
                if config.get("handler").is_some() {
                    return Err(crate::PnexFlowError::NotSupported(format!(
                        "logger '{name}': a log handler is a JavaScript function, PNeX Flow has no JavaScript plug-ins"
                    ))
                    .into());
                }
                if name == "console" {
                    let console = ConsoleLogger::new(Some(config));
                    metrics |= console.metrics;
                    handlers.push(Arc::new(console));
                }
            }
        }
        _ => handlers.push(Arc::new(ConsoleLogger::new(None))),
    }
    let mut state = STATE.write().expect("log state");
    state.handlers = handlers;
    METRICS.store(metrics, Ordering::Relaxed);
    Ok(())
}

/// Read the `logging` settings of the runtime configuration.
pub fn init_from_config(config: Option<&config::Config>) -> crate::Result<()> {
    let logging = match config.map(|c| c.get::<Value>("logging")) {
        Some(Ok(value)) => Some(value),
        Some(Err(config::ConfigError::NotFound(_))) | None => None,
        Some(Err(e)) => return Err(e.into()),
    };
    init(logging.as_ref())
}

pub fn add_handler(handler: Arc<dyn LogHandler>) {
    STATE.write().expect("log state").handlers.push(handler);
}

pub fn remove_handler(handler: &Arc<dyn LogHandler>) {
    let mut state = STATE.write().expect("log state");
    if let Some(index) = state.handlers.iter().position(|h| Arc::ptr_eq(h, handler)) {
        state.handlers.remove(index);
    }
}

/// Upstream `log(msg)`: add the timestamp and give the message to each handler.
pub fn log(mut msg: LogMsg) {
    msg.insert("timestamp".to_owned(), Value::from(chrono::Utc::now().timestamp_millis()));
    let handlers = STATE.read().expect("log state").handlers.clone();
    for handler in handlers {
        handler.emit(&msg);
    }
}

fn log_level(level: u8, text: Value) {
    let mut msg = LogMsg::new();
    msg.insert("level".to_owned(), level.into());
    msg.insert("msg".to_owned(), text);
    log(msg);
}

pub fn error(text: impl Into<Value>) {
    log_level(ERROR, text.into());
}

pub fn warn(text: impl Into<Value>) {
    log_level(WARN, text.into());
}

pub fn info(text: impl Into<Value>) {
    log_level(INFO, text.into());
}

pub fn debug(text: impl Into<Value>) {
    log_level(DEBUG, text.into());
}

pub fn trace(text: impl Into<Value>) {
    log_level(TRACE, text.into());
}

/// Upstream `metric()`: whether a logger reports metrics.
pub fn metric() -> bool {
    METRICS.load(Ordering::Relaxed)
}

/// Upstream `audit(msg)`, without the HTTP request fields.
pub fn audit(mut msg: LogMsg) {
    msg.insert("level".to_owned(), AUDIT.into());
    log(msg);
}

/// Upstream `Node.prototype.metric(eventname, msg, metricValue)`.
pub fn node_metric(node_id: &str, node_type: &str, event: &str, msgid: Option<&str>, value: Option<Value>) {
    let mut msg = LogMsg::new();
    msg.insert("level".to_owned(), METRIC.into());
    msg.insert("nodeid".to_owned(), node_id.into());
    msg.insert("event".to_owned(), format!("node.{node_type}.{event}").into());
    if let Some(msgid) = msgid {
        msg.insert("msgid".to_owned(), msgid.into());
    }
    if let Some(value) = value {
        msg.insert("value".to_owned(), value);
    }
    log(msg);
}

/// Upstream `reportMetrics` of `runtime/lib/index.js`: the memory of the process as metric events
/// (`runtime.memory.rss`, `heapTotal`, `heapUsed`). A value the platform does not give is left out.
pub fn report_runtime_metrics() {
    let heap = crate::runtime::os_info::heap();
    let values = [
        ("runtime.memory.rss", crate::runtime::os_info::rss()),
        ("runtime.memory.heapTotal", heap.map(|h| h.0)),
        ("runtime.memory.heapUsed", heap.map(|h| h.1)),
    ];
    for (event, value) in values {
        if let Some(value) = value {
            let mut msg = LogMsg::new();
            msg.insert("level".to_owned(), METRIC.into());
            msg.insert("event".to_owned(), event.into());
            msg.insert("value".to_owned(), value.into());
            log(msg);
        }
    }
}

/// The level number of a node log level name (`"ERROR"`, `"warn"`, ...).
pub fn level_of(name: &str) -> u8 {
    level_number(Some(name.to_ascii_lowercase().as_str()))
}

/// Start (`true`) or stop the capture of the console lines; return the lines captured so far.
pub fn capture_console(on: bool) -> Vec<String> {
    let mut state = STATE.write().expect("log state");
    let lines = state.capture.take().unwrap_or_default();
    if on {
        state.capture = Some(Vec::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_like_the_console_logger() {
        let msg = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(format_line(INFO, &msg(json!({"msg": "hi", "type": "t", "id": "1"}))), "[info] [t:1] hi");
        assert_eq!(
            format_line(WARN, &msg(json!({"msg": "hi", "type": "t", "name": "n", "id": "1"}))),
            "[warn] [t:n] hi"
        );
        assert_eq!(format_line(ERROR, &msg(json!({"msg": {"message": "boom", "x": 1}}))), "[error] boom");
        assert_eq!(format_line(INFO, &msg(json!({"msg": {"x": 1}}))), "[info] [object Object]");
        assert!(format_line(METRIC, &msg(json!({"level": 99, "event": "e"}))).starts_with("[metric] {"));
    }
}
