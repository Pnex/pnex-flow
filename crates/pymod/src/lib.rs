use pnex_flow_core::runtime::model::{ElementId, Msg, MsgHandle};
use pyo3::types::PyModule;
use pyo3::{prelude::*, wrap_pyfunction};
use serde::Deserialize;

// Keep statically linked node plugins in the binary so their inventory registrations are visible.
use pnex_flow_nodes_ai as _;
use pnex_flow_nodes_cbor as _;
use pnex_flow_nodes_data as _;
use pnex_flow_nodes_serialport as _;
use pnex_flow_nodes_streaming as _;

use pnex_flow_core::runtime::debug_channel::DebugMessage;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::node_log_channel::NodeLogMessage;
use pnex_flow_core::runtime::status_channel::StatusMessage;
mod context;
mod credentials;
mod flows_module;
mod flows_util;
mod hooks;
mod json;
mod proxy;
mod red_log;
mod registry;
mod settings;
mod storage;
mod util_exec;

#[pymodule]
fn pnex_flow_pymod(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(rust_sleep, m)?)?;
    m.add_function(wrap_pyfunction!(run_flows_once, m)?)?;
    m.add_function(wrap_pyfunction!(run_flows_for_once, m)?)?;
    m.add_function(wrap_pyfunction!(redeploy_flows, m)?)?;
    m.add_function(wrap_pyfunction!(flow_get_node, m)?)?;
    m.add_function(wrap_pyfunction!(flow_node_properties, m)?)?;
    m.add_function(wrap_pyfunction!(flows_util::flows_diff_nodes, m)?)?;
    m.add_function(wrap_pyfunction!(flows_util::flows_parse_config, m)?)?;
    m.add_function(wrap_pyfunction!(flows_util::flows_diff_configs, m)?)?;
    m.add_function(wrap_pyfunction!(flows_util::flows_validate_config, m)?)?;
    m.add_function(wrap_pyfunction!(flows_util::flows_map_env_var_properties, m)?)?;
    m.add_function(wrap_pyfunction!(take_node_logs, m)?)?;
    m.add_function(wrap_pyfunction!(take_debug_messages, m)?)?;
    m.add_function(wrap_pyfunction!(take_status_messages, m)?)?;
    m.add_class::<context::PyContextStore>()?;
    m.add_class::<context::PyContextManager>()?;
    m.add_class::<context::PyContext>()?;
    m.add_function(wrap_pyfunction!(context::take_context_store_calls, m)?)?;
    m.add_class::<credentials::PyCredentials>()?;
    m.add_class::<flows_module::PyFlows>()?;
    m.add_class::<settings::PyRuntimeSettings>()?;
    m.add_class::<settings::PyTelemetry>()?;
    m.add_class::<settings::LoginAttempts>()?;
    storage::register(m)?;
    registry::register(m)?;
    m.add_function(wrap_pyfunction!(proxy::proxy_for_url, m)?)?;
    for f in [
        wrap_pyfunction!(red_log::log_init, m)?,
        wrap_pyfunction!(red_log::log_log, m)?,
        wrap_pyfunction!(red_log::log_level, m)?,
        wrap_pyfunction!(red_log::log_metric, m)?,
        wrap_pyfunction!(red_log::log_capture, m)?,
        wrap_pyfunction!(red_log::log_add_recorder, m)?,
        wrap_pyfunction!(red_log::log_remove_recorder, m)?,
        wrap_pyfunction!(red_log::log_recorded, m)?,
        wrap_pyfunction!(red_log::node_metric, m)?,
        wrap_pyfunction!(hooks::hooks_add, m)?,
        wrap_pyfunction!(hooks::hooks_remove, m)?,
        wrap_pyfunction!(hooks::hooks_has, m)?,
        wrap_pyfunction!(hooks::hooks_clear, m)?,
        wrap_pyfunction!(hooks::hooks_trigger, m)?,
        wrap_pyfunction!(util_exec::util_exec_run, m)?,
        wrap_pyfunction!(util_exec::editor_get_without_runtime, m)?,
    ] {
        m.add_function(f)?;
    }

    let stderr = log4rs::append::console::ConsoleAppender::builder()
        .target(log4rs::append::console::Target::Stderr)
        .encoder(Box::new(log4rs::encode::pattern::PatternEncoder::new("[{h({l})}]\t{m}{n}")))
        .build();

    let config = log4rs::Config::builder()
        .appender(log4rs::config::Appender::builder().build("stderr", Box::new(stderr)))
        .build(log4rs::config::Root::builder().appender("stderr").build(log::LevelFilter::Warn))
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
    // A second import in the same process finds the logger set: keep it.
    let _ = log4rs::init_config(config);

    Ok(())
}

#[pyfunction]
fn rust_sleep(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    pyo3_async_runtimes::tokio::future_into_py(py, async {
        eprintln!("Sleeping in Rust!");
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        Ok(())
    })
}

/// Build the engine from the flows and the application config.
fn build_engine_only<'a>(py_json: &'a Bound<'a, PyAny>, app_cfg: &'a Bound<'a, PyAny>) -> PyResult<Engine> {
    let flows_json = json::py_object_to_json_value(py_json)?;
    let app_cfg = {
        if !app_cfg.is_none() {
            let app_cfg_json = json::py_object_to_json_value(app_cfg)?;
            let config = config::Config::try_from(&app_cfg_json)
                .map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;
            Some(config)
        } else {
            None
        }
    };

    let registry = pnex_flow_core::runtime::registry::RegistryBuilder::default()
        .build()
        .map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;

    Engine::with_json(&registry, flows_json, app_cfg)
        .map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))
}

/// Parse `[[node_id, msg], ...]` - a message injected into a node at the start of the run.
fn parse_injections(msgs_json: &Bound<'_, PyAny>) -> PyResult<Vec<(ElementId, Msg)>> {
    let mut json_msgs = json::py_object_to_json_value(msgs_json)?;
    // Node-RED `Node.receive()` without a message (or with `null`) receives `{_msgid}`.
    for entry in json_msgs.as_array_mut().into_iter().flatten() {
        if let Some(msg) = entry.get_mut(1).filter(|msg| msg.is_null()) {
            *msg = serde_json::json!({ "_msgid": Msg::generate_id().to_string() });
        }
    }
    let mut injections = Vec::<(ElementId, Msg)>::deserialize(json_msgs)
        .map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;
    for (_, msg) in injections.iter_mut() {
        json::restore_bridge_tags(msg.as_variant_mut());
    }
    Ok(injections)
}

/// Parse `[[node_id, msg, delay_ms?], ...]` for the windowed sampler: the optional third
/// element is how long (in milliseconds) the injection waits before it is delivered.
fn parse_scheduled_injections(msgs_json: &Bound<'_, PyAny>) -> PyResult<Vec<(ElementId, Msg, f64)>> {
    let json_msgs = json::py_object_to_json_value(msgs_json)?;
    let Some(entries) = json_msgs.as_array() else {
        return Err(PyErr::new::<pyo3::exceptions::PyRuntimeError, _>("Injection list expected"));
    };

    let mut injections = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(fields) = entry.as_array() else {
            return Err(PyErr::new::<pyo3::exceptions::PyRuntimeError, _>("[node_id, msg] expected"));
        };
        if fields.len() < 2 || fields.len() > 3 {
            return Err(PyErr::new::<pyo3::exceptions::PyRuntimeError, _>("[node_id, msg, delay_ms?] expected"));
        }
        let node_id = serde_json::from_value::<ElementId>(fields[0].clone())
            .map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;
        let mut msg = serde_json::from_value::<Msg>(fields[1].clone())
            .map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;
        json::restore_bridge_tags(msg.as_variant_mut());
        let delay_ms = match fields.get(2) {
            Some(value) => value
                .as_f64()
                .ok_or_else(|| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>("delay must be a number"))?,
            None => 0.0,
        };
        injections.push((node_id, msg, delay_ms));
    }
    Ok(injections)
}

/// Shared setup for the flow-running entry points: parse the arguments and build the engine.
fn build_engine<'a>(
    py_json: &'a Bound<'a, PyAny>,
    msgs_json: &'a Bound<'a, PyAny>,
    app_cfg: &'a Bound<'a, PyAny>,
) -> PyResult<(Engine, Vec<(ElementId, Msg)>)> {
    let engine = build_engine_only(py_json, app_cfg)?;
    Ok((engine, parse_injections(msgs_json)?))
}

/// The `node.log()`/`node.debug()`/`node.trace()`/`node.warn()`/`node.error()` calls of the last
/// run, drained by `take_node_logs()`.
///
/// Node-RED's mocha helper records these as structured events and its specs assert on the level,
/// the node id, the node type and the message; the editor's debug/console view shows the same
/// data, so the runtime publishes them on `Engine::node_log_channel()`. The bridge subscribes
/// before a run and drains the receiver after it, which is why no background task is needed.
static NODE_LOGS: std::sync::LazyLock<std::sync::Mutex<Vec<serde_json::Value>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

/// Start collecting node log events, forgetting anything a previous run left behind.
fn start_collecting_node_logs(engine: &Engine) -> tokio::sync::broadcast::Receiver<NodeLogMessage> {
    NODE_LOGS.lock().unwrap().clear();
    engine.node_log_channel().subscribe()
}

/// Store everything the nodes logged during the run.
fn drain_node_logs(receiver: &mut tokio::sync::broadcast::Receiver<NodeLogMessage>) {
    while let Ok(event) = receiver.try_recv() {
        if let Ok(value) = serde_json::to_value(&event) {
            NODE_LOGS.lock().unwrap().push(value);
        }
    }
}

/// Take the node log events collected by the most recent run.
#[pyfunction]
fn take_node_logs(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let events = std::mem::take(&mut *NODE_LOGS.lock().unwrap());
    let value = serde_json::Value::Array(events);
    json::json_value_to_py_object(py, &value)
}

/// The messages the `debug` nodes published to the sidebar during the last run, drained by
/// `take_debug_messages()`.
///
/// Node-RED's debug specs observe the very same records over the editor's WebSocket
/// (`{id, name, msg, path, format, property}`), so this is the bridge's stand-in for that socket.
static DEBUG_MESSAGES: std::sync::LazyLock<std::sync::Mutex<Vec<serde_json::Value>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

/// Start collecting debug messages, forgetting anything a previous run left behind.
fn start_collecting_debug_messages(engine: &Engine) -> tokio::sync::broadcast::Receiver<DebugMessage> {
    DEBUG_MESSAGES.lock().unwrap().clear();
    engine.debug_channel().subscribe()
}

/// Store everything the debug nodes published during the run.
fn drain_debug_messages(receiver: &mut tokio::sync::broadcast::Receiver<DebugMessage>) {
    while let Ok(event) = receiver.try_recv() {
        if let Ok(value) = serde_json::to_value(&event) {
            DEBUG_MESSAGES.lock().unwrap().push(value);
        }
    }
}

/// Take the debug messages published by the most recent run.
#[pyfunction]
fn take_debug_messages(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let events = std::mem::take(&mut *DEBUG_MESSAGES.lock().unwrap());
    let value = serde_json::Value::Array(events);
    json::json_value_to_py_object(py, &value)
}

/// The node statuses reported during the last run, drained by `take_status_messages()`.
///
/// Node-RED's specs observe these through `node.status(...)` (`n1.status.called`,
/// `n1.status.lastCall.args[0]`); the runtime reports the same data on `Engine::status_channel()`.
static STATUS_MESSAGES: std::sync::LazyLock<std::sync::Mutex<Vec<serde_json::Value>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

/// Start collecting status messages, forgetting anything a previous run left behind.
fn start_collecting_status_messages(engine: &Engine) -> tokio::sync::broadcast::Receiver<StatusMessage> {
    STATUS_MESSAGES.lock().unwrap().clear();
    engine.status_channel().subscribe()
}

/// Store everything the nodes reported during the run.
fn drain_status_messages(receiver: &mut tokio::sync::broadcast::Receiver<StatusMessage>) {
    while let Ok(event) = receiver.try_recv() {
        if let Ok(value) = serde_json::to_value(&event) {
            STATUS_MESSAGES.lock().unwrap().push(value);
        }
    }
}

/// Take the status messages reported by the most recent run.
#[pyfunction]
fn take_status_messages(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let events = std::mem::take(&mut *STATUS_MESSAGES.lock().unwrap());
    let value = serde_json::Value::Array(events);
    json::json_value_to_py_object(py, &value)
}

/// Run a flow collection until `expected_msgs` outputs have been produced, or `timeout` expires.
#[pyfunction]
#[pyo3(signature = (_expected_msgs, _timeout, py_json, msgs_json, app_cfg))]
fn run_flows_once<'a>(
    py: Python<'a>,
    _expected_msgs: usize,
    _timeout: f64,
    py_json: &'a Bound<'a, PyAny>,
    msgs_json: &'a Bound<'a, PyAny>,
    app_cfg: &'a Bound<'a, PyAny>,
) -> PyResult<Bound<'a, PyAny>> {
    let (engine, msgs_to_inject) = build_engine(py_json, msgs_json, app_cfg)?;

    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let mut node_logs = start_collecting_node_logs(&engine);
        let mut debug_msgs = start_collecting_debug_messages(&engine);
        let mut status_msgs = start_collecting_status_messages(&engine);
        // Drain before propagating a failed run: a spec that expects an error (`nexpected=0`-style
        // "nothing is emitted, but the node logged") still has to see the node log events.
        let run_result = engine
            .run_once_with_inject(_expected_msgs, std::time::Duration::from_secs_f64(_timeout), msgs_to_inject)
            .await;
        drain_node_logs(&mut node_logs);
        drain_debug_messages(&mut debug_msgs);
        drain_status_messages(&mut status_msgs);
        let msgs = run_result.map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;

        let result_value = serde_json::Value::Array(msgs.iter().map(json::message_to_bridge_json).collect());

        Python::attach(|py| {
            let pyo = json::json_value_to_py_object(py, &result_value)?;
            Ok(pyo)
        })
    })
}

/// Load `flows` and return the id of the node that `Flow#getNode(node_id, cancel_bubble)` of the
/// flow `flow_id` finds, or `None`.
#[pyfunction]
#[pyo3(signature = (flows, flow_id, node_id, cancel_bubble, app_cfg))]
fn flow_get_node(
    flows: &Bound<'_, PyAny>,
    flow_id: &str,
    node_id: &str,
    cancel_bubble: bool,
    app_cfg: &Bound<'_, PyAny>,
) -> PyResult<Option<String>> {
    let engine = build_engine_only(flows, app_cfg)?;
    let bad_id = |id: &str| PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("bad node id: {id}"));
    let flow_id: ElementId = flow_id.parse().map_err(|_| bad_id(flow_id))?;
    let node_id =
        pnex_flow_core::runtime::model::json::deser::parse_red_id_str(node_id).ok_or_else(|| bad_id(node_id))?;
    let flow = engine.get_flow(&flow_id).ok_or_else(|| bad_id("flow"))?;
    Ok(flow.get_node(&node_id, cancel_bubble).map(|node| node.id().to_string()))
}

/// Load `flows` and return the properties of the deployed node `node_id` (`helper.getNode(id)`).
#[pyfunction]
#[pyo3(signature = (flows, node_id, app_cfg))]
fn flow_node_properties(
    py: Python<'_>,
    flows: &Bound<'_, PyAny>,
    node_id: &str,
    app_cfg: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let engine = build_engine_only(flows, app_cfg)?;
    let id = pnex_flow_core::runtime::model::json::deser::parse_red_id_str(node_id)
        .ok_or_else(|| PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("bad node id: {node_id}")))?;
    let node = engine
        .find_flow_node_by_id(&id)
        .ok_or_else(|| PyErr::new::<pyo3::exceptions::PyKeyError, _>(format!("no node {node_id}")))?;
    json::json_value_to_py_object(py, &serde_json::Value::Object(node.red_properties()))
}

/// Start `flows`, wait `wait_seconds`, deploy `new_flows`, wait again, then stop the engine. The
/// node logs of the whole run go to `take_node_logs()`. This is how a spec sees a node closed by a
/// deploy that removes it, which `run_flows_once` (one start, one stop) cannot show.
/// `deployment_type` is the `Node-RED-Deployment-Type` of the second deploy: `full`, `flows` or `nodes`.
/// With `msgs`, the injections go to the new flows after the deploy, and the call returns the
/// `expected` outputs (the messages of the test nodes) instead of `None`. `before_msgs` go to the
/// first flows at once after the start: a deploy then closes nodes with a full queue.
#[pyfunction]
#[pyo3(signature = (flows, new_flows, wait_seconds, app_cfg, deployment_type="full", msgs=None, expected=1, before_msgs=None))]
#[allow(clippy::too_many_arguments)]
fn redeploy_flows<'a>(
    py: Python<'a>,
    flows: &'a Bound<'a, PyAny>,
    new_flows: &'a Bound<'a, PyAny>,
    wait_seconds: f64,
    app_cfg: &'a Bound<'a, PyAny>,
    deployment_type: &str,
    msgs: Option<&'a Bound<'a, PyAny>>,
    expected: usize,
    before_msgs: Option<&'a Bound<'a, PyAny>>,
) -> PyResult<Bound<'a, PyAny>> {
    let engine = build_engine_only(flows, app_cfg)?;
    let msgs = msgs.map(parse_injections).transpose()?;
    let before_msgs = before_msgs.map(parse_injections).transpose()?.unwrap_or_default();
    let new_flows = json::py_object_to_json_value(new_flows)?;
    let to_py = |e: anyhow::Error| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string());
    let deployment_type: pnex_flow_core::runtime::engine::DeploymentType =
        deployment_type.parse().map_err(|e: pnex_flow_core::PnexFlowError| to_py(e.into()))?;
    let registry = pnex_flow_core::runtime::registry::RegistryBuilder::default().build().map_err(to_py)?;
    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let mut node_logs = start_collecting_node_logs(&engine);
        let wait = std::time::Duration::from_secs_f64(wait_seconds);
        let run = async {
            engine.start().await?;
            let cancel = tokio_util::sync::CancellationToken::new();
            for (id, msg) in before_msgs {
                engine.inject_msg(&id, MsgHandle::new(msg), cancel.clone()).await?;
            }
            tokio::time::sleep(wait).await;
            engine.deploy_flows(new_flows, &registry, None, deployment_type).await?;
            let outputs = match msgs {
                Some(msgs) => {
                    Some(engine.inject_and_collect(expected, wait.max(std::time::Duration::from_secs(1)), msgs).await)
                }
                None => {
                    tokio::time::sleep(wait).await;
                    None
                }
            };
            engine.stop().await?;
            outputs.transpose()
        }
        .await;
        drain_node_logs(&mut node_logs);
        let Some(outputs) = run.map_err(to_py)? else {
            return Python::attach(|py| Ok(py.None()));
        };
        let value = serde_json::Value::Array(outputs.iter().map(json::message_to_bridge_json).collect());
        Python::attach(|py| json::json_value_to_py_object(py, &value))
    })
}

/// Sample a flow for `_window_seconds` and return whatever it emitted in that window.
///
/// Unlike [`run_flows_once`] this never waits for a message count: it is the time-based
/// sampling that Node-RED's rate-limiting specs use. Every output carries an extra
/// `_arrival_ms` field - its arrival offset relative to the first output - so specs can
/// check the spacing between messages.
///
/// An injection is either `[node_id, msg]` or `[node_id, msg, delay_ms]`; the optional delay
/// is how the drop-rate specs feed a stream of messages instead of one burst.
#[pyfunction]
#[pyo3(signature = (_window_seconds, py_json, msgs_json, app_cfg))]
fn run_flows_for_once<'a>(
    py: Python<'a>,
    _window_seconds: f64,
    py_json: &'a Bound<'a, PyAny>,
    msgs_json: &'a Bound<'a, PyAny>,
    app_cfg: &'a Bound<'a, PyAny>,
) -> PyResult<Bound<'a, PyAny>> {
    let engine = build_engine_only(py_json, app_cfg)?;
    let msgs_to_inject = parse_scheduled_injections(msgs_json)?;

    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let mut node_logs = start_collecting_node_logs(&engine);
        let mut debug_msgs = start_collecting_debug_messages(&engine);
        let mut status_msgs = start_collecting_status_messages(&engine);
        let run_result =
            engine.run_window_with_schedule(std::time::Duration::from_secs_f64(_window_seconds), msgs_to_inject).await;
        drain_node_logs(&mut node_logs);
        drain_debug_messages(&mut debug_msgs);
        drain_status_messages(&mut status_msgs);
        let msgs = run_result.map_err(|e| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(e.to_string()))?;

        let mut out = Vec::with_capacity(msgs.len());
        for (msg, arrival_ms, since_start_ms) in msgs {
            let mut val = json::message_to_bridge_json(&msg);
            if let serde_json::Value::Object(ref mut map) = val {
                map.insert("_arrival_ms".to_string(), serde_json::Value::from(arrival_ms));
                map.insert("_since_start_ms".to_string(), serde_json::Value::from(since_start_ms));
            }
            out.push(val);
        }
        let result_value = serde_json::Value::Array(out);

        Python::attach(|py| {
            let pyo = json::json_value_to_py_object(py, &result_value)?;
            Ok(pyo)
        })
    })
}
