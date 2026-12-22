//! The flow configuration helpers (`pnex_flow_core::runtime::flows_util`) for the ported `util_spec.js`.

use pnex_flow_core::runtime::flows_util;
use pnex_flow_core::runtime::model::Variant;
use pyo3::prelude::*;
use serde_json::Value;

use crate::json::{json_value_to_py_object, py_object_to_json_value};

/// `flowUtil.diffNodes(old, new)`: `None` is a null old node.
#[pyfunction]
pub fn flows_diff_nodes(old: &Bound<'_, PyAny>, new: &Bound<'_, PyAny>) -> PyResult<bool> {
    let old = py_object_to_json_value(old)?;
    Ok(flows_util::diff_nodes(Some(&old).filter(|v| !v.is_null()), &py_object_to_json_value(new)?))
}

/// `flowUtil.parseConfig(config)`, with the types in `missing` unknown to the type registry.
#[pyfunction]
pub fn flows_parse_config(py: Python<'_>, config: &Bound<'_, PyAny>, missing: Vec<String>) -> PyResult<Py<PyAny>> {
    let config = py_object_to_json_value(config)?;
    let nodes = config.as_array().cloned().unwrap_or_default();
    let parsed = flows_util::parse_config(&nodes, &|t: &str| !missing.iter().any(|m| m == t));
    json_value_to_py_object(py, &parsed)
}

/// `flowUtil.validateConfig(config)`: the code of the error, or `None`.
#[pyfunction]
pub fn flows_validate_config(config: &Bound<'_, PyAny>) -> PyResult<Option<&'static str>> {
    let config = py_object_to_json_value(config)?;
    let nodes = config.as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(flows_util::validate_config(nodes).err().map(|e| e.code))
}

/// `flowUtil.diffConfigs(old, new)` on two results of `flows_parse_config`.
#[pyfunction]
pub fn flows_diff_configs(py: Python<'_>, old: &Bound<'_, PyAny>, new: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let old = py_object_to_json_value(old)?;
    let diff = flows_util::diff_configs(Some(&old).filter(|v| !v.is_null()), &py_object_to_json_value(new)?);
    json_value_to_py_object(py, &serde_json::to_value(diff).unwrap_or(Value::Null))
}

/// `flowUtil.mapEnvVarProperties(obj, p, flow)` on each property, with `settings` as the
/// `flow.getSetting` stub: a name it does not hold is undefined.
#[pyfunction]
pub fn flows_map_env_var_properties(
    py: Python<'_>,
    obj: &Bound<'_, PyAny>,
    settings: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    use serde::Deserialize;
    let mut obj = py_object_to_json_value(obj)?;
    let settings = py_object_to_json_value(settings)?;
    let resolve = |name: &str| settings.get(name).and_then(|v| Variant::deserialize(v).ok());
    pnex_flow_core::runtime::eval::map_env_var_properties(&mut obj, &resolve);
    json_value_to_py_object(py, &obj)
}
