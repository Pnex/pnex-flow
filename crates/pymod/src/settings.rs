//! Python bindings for the runtime settings and the update check, so the pytest suite can port
//! `runtime/lib/settings_spec.js` and `runtime/lib/telemetry/*_spec.js`, which drive them directly.

use std::sync::{Arc, Mutex};

use pnex_flow_core::runtime::settings::{LocalSettingsStorage, Settings, SettingsError, SettingsStorage};
use pnex_flow_core::runtime::telemetry::Telemetry;
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use serde_json::{Map, Value};

use crate::json::{json_value_to_py_object, py_object_to_json_value};

/// The spec's `storage` stub: a Python object with `get_settings()` and `save_settings(dict)`.
struct PyStorage(Py<PyAny>);

impl SettingsStorage for PyStorage {
    fn get_settings(&self) -> Result<Map<String, Value>, String> {
        Python::attach(|py| {
            let result = self.0.bind(py).call_method0("get_settings").map_err(|e| e.to_string())?;
            match py_object_to_json_value(&result).map_err(|e| e.to_string())? {
                Value::Object(map) => Ok(map),
                _ => Ok(Map::new()),
            }
        })
    }

    fn save_settings(&self, settings: &Map<String, Value>) -> Result<(), String> {
        Python::attach(|py| {
            let value = json_value_to_py_object(py, &Value::Object(settings.clone())).map_err(|e| e.to_string())?;
            self.0.bind(py).call_method1("save_settings", (value,)).map(|_| ()).map_err(|e| e.to_string())
        })
    }
}

fn to_py_err(err: SettingsError) -> PyErr {
    PyRuntimeError::new_err(err.to_string())
}

fn to_map(obj: &Bound<'_, PyAny>) -> PyResult<Map<String, Value>> {
    match py_object_to_json_value(obj)? {
        Value::Object(map) => Ok(map),
        _ => Err(PyRuntimeError::new_err("a dict is required")),
    }
}

fn optional(py: Python, value: Option<Value>) -> PyResult<Py<PyAny>> {
    match value {
        Some(value) => json_value_to_py_object(py, &value),
        None => Ok(py.None()),
    }
}

#[pyclass(name = "RuntimeSettings", module = "pnex_flow_pymod")]
pub struct PyRuntimeSettings {
    pub(crate) settings: Arc<Settings>,
}

#[pymethods]
impl PyRuntimeSettings {
    /// Upstream `settings.init(userSettings)`.
    #[new]
    fn new(local: &Bound<'_, PyAny>) -> PyResult<Self> {
        Ok(PyRuntimeSettings { settings: Arc::new(Settings::new(to_map(local)?)) })
    }

    /// Upstream `settings.load(storage)` with a Python storage stub.
    fn load(&self, storage: Py<PyAny>) -> PyResult<()> {
        self.settings.load(Arc::new(PyStorage(storage))).map_err(to_py_err)
    }

    /// `settings.load` with the `localfilesystem` storage of a user directory.
    fn load_dir(&self, dir: &str) -> PyResult<()> {
        self.settings.load(Arc::new(LocalSettingsStorage::new(dir))).map_err(to_py_err)
    }

    fn available(&self) -> bool {
        self.settings.available()
    }

    fn reset(&self) {
        self.settings.reset();
    }

    /// The names of the local settings (the read-only properties).
    fn local_keys(&self) -> Vec<String> {
        self.settings.local().keys().cloned().collect()
    }

    fn get(&self, py: Python, prop: &str) -> PyResult<Py<PyAny>> {
        optional(py, self.settings.get(prop).map_err(to_py_err)?)
    }

    fn set(&self, prop: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.settings.set(prop, py_object_to_json_value(value)?).map_err(to_py_err)
    }

    fn delete(&self, prop: &str) -> PyResult<()> {
        self.settings.delete(prop).map_err(to_py_err)
    }

    fn get_user_settings(&self, py: Python, username: &str) -> PyResult<Py<PyAny>> {
        optional(py, self.settings.get_user_settings(username).map_err(to_py_err)?)
    }

    fn set_user_settings(&self, username: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.settings.set_user_settings(username, py_object_to_json_value(value)?).map_err(to_py_err)
    }

    fn register_node_settings(&self, node_type: &str, opts: &Bound<'_, PyAny>) -> PyResult<()> {
        self.settings.register_node_settings(node_type, to_map(opts)?).map_err(to_py_err)
    }

    /// Returns `safe` with the exported node settings, as the bridge cannot change it in place.
    fn export_node_settings(&self, py: Python, safe: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let mut safe = to_map(safe)?;
        self.settings.export_node_settings(&mut safe);
        json_value_to_py_object(py, &Value::Object(safe))
    }

    fn enable_node_settings(&self, types: Vec<String>) {
        self.settings.enable_node_settings(&types);
    }

    fn disable_node_settings(&self, types: Vec<String>) {
        self.settings.disable_node_settings(&types);
    }
}

#[pyclass(name = "Telemetry", module = "pnex_flow_pymod")]
pub struct PyTelemetry {
    telemetry: Telemetry,
    messages: Arc<Mutex<Vec<String>>>,
}

#[pymethods]
impl PyTelemetry {
    /// Upstream `telemetry.init(runtime)`: the `runtime.log.debug` messages are kept.
    #[new]
    fn new(settings: &PyRuntimeSettings, version: &str) -> Self {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let sink = messages.clone();
        let telemetry = Telemetry::new(settings.settings.clone(), version)
            .with_debug(move |text| sink.lock().expect("messages lock").push(text.to_owned()))
            .init();
        PyTelemetry { telemetry, messages }
    }

    fn is_enabled(&self) -> Option<bool> {
        self.telemetry.is_enabled()
    }

    fn is_locked(&self) -> bool {
        self.telemetry.is_locked()
    }

    fn enable(&self) {
        self.telemetry.enable();
    }

    fn disable(&self) {
        self.telemetry.disable();
    }

    fn stop(&self) {
        self.telemetry.stop();
    }

    /// The `runtime.log.debug` messages so far.
    fn messages(&self) -> Vec<String> {
        self.messages.lock().expect("messages lock").clone()
    }

    /// The metrics of a ping.
    fn gather(&self, py: Python) -> PyResult<Py<PyAny>> {
        json_value_to_py_object(py, &self.telemetry.gather())
    }
}

/// The login attempts of the admin API (upstream `auth/strategies.js`), with a clock that the test
/// moves.
#[pyclass(module = "pnex_flow_pymod")]
pub struct LoginAttempts {
    attempts: pnex_flow_web::auth::LoginAttempts,
    now: std::time::Instant,
}

#[pymethods]
impl LoginAttempts {
    #[new]
    fn new() -> Self {
        LoginAttempts { attempts: Default::default(), now: std::time::Instant::now() }
    }

    fn tick(&mut self, seconds: u64) {
        self.now += std::time::Duration::from_secs(seconds);
    }

    fn allow(&mut self, ip: &str, username: &str) -> bool {
        self.attempts.allow(ip, username, self.now)
    }

    fn clear(&mut self, ip: &str, username: &str) {
        self.attempts.clear(ip, username);
    }
}
