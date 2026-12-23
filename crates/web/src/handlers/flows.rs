//! The flows routes of the admin API (upstream `editor-api/lib/admin/flows.js`, `flow.js`,
//! `editor/credentials.js` and `runtime/lib/api/flows.js`).

use std::path::Path as StdPath;
use std::sync::Arc;

use axum::{
    Extension,
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use serde_json::{Map, Value, json};

use pnex_flow_core::runtime::engine::DeploymentType;
use pnex_flow_core::runtime::model::ElementId;
use pnex_flow_core::runtime::storage::util;

use crate::handlers::{ApiError, WebState};

/// Load flows from a JSON file
async fn load_flows_from_file(file_path: &StdPath) -> anyhow::Result<Vec<Value>> {
    if !file_path.exists() {
        return Ok(vec![]);
    }
    let content = tokio::fs::read_to_string(file_path).await?;
    if content.trim().is_empty() {
        return Ok(vec![]);
    }
    Ok(serde_json::from_str(&content)?)
}

fn read_only(state: &WebState) -> bool {
    state.settings.get("readOnly") == Some(&Value::Bool(true))
}

fn pretty(state: &WebState) -> bool {
    state.settings.get("flowFilePretty") != Some(&Value::Bool(false))
}

/// Write a file of the user directory as the storage does: a backup of the old file, and nothing with
/// `readOnly`. The JSON is indented unless `flowFilePretty` is `false`.
async fn save_json(state: &WebState, path: std::path::PathBuf, value: Value) -> anyhow::Result<()> {
    let (read_only, pretty) = (read_only(state), pretty(state));
    tokio::task::spawn_blocking(move || util::write_user_json(&path, &value, read_only, pretty)).await?
}

/// Write `flows_cred.json` beside the flows file when the deploy changed the credentials.
async fn save_credentials(state: &WebState, flows_path: &StdPath) -> anyhow::Result<()> {
    let Some(engine) = state.engine.read().await.clone() else { return Ok(()) };
    let path = pnex_flow_core::runtime::credentials::credentials_file_path(flows_path);
    let (read_only, pretty) = (read_only(state), pretty(state));
    tokio::task::spawn_blocking(move || {
        engine.write_credentials_if_dirty(|credentials| util::write_user_json(&path, credentials, read_only, pretty))
    })
    .await?
}

/// The flows file path, or an error.
async fn flows_path(state: &WebState) -> Result<std::path::PathBuf, ApiError> {
    state.flows_file_path.read().await.clone().ok_or_else(|| ApiError::bad_request("unexpected_error", "No flows file"))
}

/// The flows of the runtime (upstream `activeConfig.flows`), with their credentials stripped.
async fn active_flows(state: &WebState) -> Result<Vec<Value>, ApiError> {
    // With `readOnly`, the files do not have the deployed flows.
    if read_only(state)
        && let Some(engine) = state.engine.read().await.as_ref()
        && let Some(Value::Array(flows)) = engine.deployed_flows()
    {
        return Ok(flows);
    }
    let flows = match state.storage.clone().filter(|s| s.projects().is_some()) {
        // With Projects, the flows of the active project: a project that cannot load gives none.
        Some(storage) => tokio::task::spawn_blocking(move || storage.get_flows())
            .await
            .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
            .ok()
            .and_then(|c| c.flows.as_array().cloned())
            .unwrap_or_default(),
        None => {
            let path = flows_path(state).await?;
            load_flows_from_file(&path).await.map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
        }
    };
    let mut flows = Value::Array(flows);
    pnex_flow_core::runtime::credentials::strip_credentials(&mut flows);
    Ok(flows.as_array().cloned().unwrap_or_default())
}

async fn current_rev(state: &WebState) -> String {
    match state.engine.read().await.as_ref() {
        Some(engine) => engine.flows_rev().await,
        None => "1".to_string(),
    }
}

/// The deploy lock (`WebState::deploy_lock`), held for the whole deploy.
type DeployLock = tokio::sync::OwnedMutexGuard<()>;

/// Runs `work` to its end in a task of its own. The server drops the future of a request when its client
/// goes away: a deploy cut there leaves stopped flows, or flows that are not in the file.
async fn detached<T: Send + 'static>(
    lock: DeployLock,
    work: impl Future<Output = Result<T, ApiError>> + Send + 'static,
) -> Result<T, ApiError> {
    let task = tokio::spawn(async move {
        let _lock = lock;
        work.await
    });
    task.await.map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
}

async fn set_flows(
    state: &Arc<WebState>,
    lock: DeployLock,
    flows: Vec<Value>,
    deployment_type: DeploymentType,
) -> Result<String, ApiError> {
    let state = state.clone();
    detached(lock, async move { apply_flows(&state, flows, deployment_type).await }).await
}

/// Upstream `runtime.flows.setFlows`: save the flows, deploy them, save their credentials and
/// notify the editor. Returns the revision.
async fn apply_flows(state: &WebState, flows: Vec<Value>, deployment_type: DeploymentType) -> Result<String, ApiError> {
    pnex_flow_core::runtime::flows_util::validate_config(&flows)
        .map_err(|e| ApiError::bad_request(e.code, e.message))?;
    if let Some(storage) = state.storage.clone().filter(|s| s.projects().is_some()) {
        return set_project_flows(state, storage, flows, deployment_type).await;
    }
    let path = flows_path(state).await?;
    // The flows file never holds credentials: they go to `flows_cred.json` after the deploy.
    let mut stored = Value::Array(flows.clone());
    pnex_flow_core::runtime::credentials::strip_credentials(&mut stored);
    let save = || async {
        save_json(state, path.clone(), stored.clone())
            .await
            .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))
    };
    if state.engine.read().await.is_none() {
        save().await?;
        restart_engine_if_available(state).await;
    } else {
        // The file changes only after a deploy that works: a failed deploy keeps the running
        // flows (the engine restores them) and their file, so the next start works.
        state.deploy_flows(Value::Array(flows), deployment_type).await.map_err(|e| {
            log::warn!("Error saving flows: {e}");
            ApiError::bad_request("unexpected_error", e.to_string())
        })?;
        save().await?;
        save_credentials(state, &path).await.map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?;
    }
    let rev = current_rev(state).await;
    state.comms.send_deploy_notification(true, Some(&rev)).await;
    Ok(rev)
}

/// `set_flows` with Projects: the storage writes the flows file of the active project (and
/// commits it in the `auto` workflow), deploy, then the storage writes the credentials.
async fn set_project_flows(
    state: &WebState,
    storage: std::sync::Arc<pnex_flow_core::runtime::storage::Storage>,
    flows: Vec<Value>,
    deployment_type: DeploymentType,
) -> Result<String, ApiError> {
    let mut stored = Value::Array(flows.clone());
    pnex_flow_core::runtime::credentials::strip_credentials(&mut stored);
    // The storage refuses to save during a merge: refuse before the flows change.
    let task_storage = storage.clone();
    tokio::task::spawn_blocking(move || task_storage.projects().map_or(Ok(()), |p| p.check_deploy()))
        .await
        .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
        .map_err(ApiError::from)?;
    state.deploy_flows(Value::Array(flows), deployment_type).await.map_err(|e| {
        log::warn!("Error saving flows: {e}");
        ApiError::bad_request("unexpected_error", e.to_string())
    })?;
    let task_storage = storage.clone();
    tokio::task::spawn_blocking(move || task_storage.save_flows(&stored, None, None))
        .await
        .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
        .map_err(ApiError::from)?;
    if let Some(engine) = state.engine.read().await.clone() {
        let mut failed = None;
        let written = tokio::task::spawn_blocking(move || {
            engine
                .write_credentials_if_dirty(|credentials| {
                    storage.save_credentials(credentials).map_err(|e| {
                        let text = e.to_string();
                        failed = Some(e);
                        anyhow::anyhow!(text)
                    })
                })
                .map_err(|e| failed.map_or_else(|| ApiError::from(e), ApiError::from))
        });
        written.await.map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))??;
    }
    let rev = current_rev(state).await;
    state.comms.send_deploy_notification(true, Some(&rev)).await;
    Ok(rev)
}

/// Upstream `flows.load(true)`, the `reload` deploy: read the flows and the credentials of the storage, and
/// start them. Nothing is saved. Flows that cannot be read leave the running flows.
async fn reload_flows(state: &WebState) -> Result<String, ApiError> {
    if let Some(storage) = state.storage.clone().filter(|s| s.projects().is_some()) {
        tokio::task::spawn_blocking(move || storage.get_flows())
            .await
            .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
            .map_err(ApiError::from)?;
        state.reload_flows_from_storage(false, true).await?;
    } else {
        let path = flows_path(state).await?;
        let flows =
            load_flows_from_file(&path).await.map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?;
        pnex_flow_core::runtime::flows_util::validate_config(&flows)
            .map_err(|e| ApiError::bad_request(e.code, e.message))?;
        let engine = state.engine.read().await.clone();
        if let Some(engine) = engine {
            let credentials = tokio::task::spawn_blocking(move || {
                let path = pnex_flow_core::runtime::credentials::credentials_file_path(&path);
                util::read_file(&path, &util::backup_filename(&path), json!({}), "credentials")
            })
            .await
            .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?;
            let mut notification = json!({});
            if let Err(e) = engine.load_credentials(credentials) {
                log::warn!("Error loading flows: {e}");
                notification = json!({"type": "warning", "error": "credentials_load_failed_reset",
                    "text": "notification.warnings.credentials_load_failed_reset"});
            }
            state.comms.publish("notification/runtime-state", &notification, true).await;
            state
                .deploy_flows(Value::Array(flows), DeploymentType::Full)
                .await
                .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?;
        } else {
            restart_engine_if_available(state).await;
        }
    }
    let rev = current_rev(state).await;
    state.comms.send_deploy_notification(true, Some(&rev)).await;
    Ok(rev)
}

/// Trigger engine restart after flows change
async fn restart_engine_if_available(state: &WebState) {
    let restart_callback_guard = state.restart_callback.read().await;
    let flows_path_guard = state.flows_file_path.read().await;
    if let (Some(restart_callback), Some(flows_path)) = (restart_callback_guard.as_ref(), flows_path_guard.as_ref()) {
        restart_callback(flows_path.clone());
    } else {
        log::warn!("No restart callback or flows path available");
    }
}

/// The `Node-RED-API-Version` of the request: `v1` when not set.
fn api_version(headers: &HeaderMap) -> Result<&str, ApiError> {
    match headers.get("Node-RED-API-Version").map(|v| v.to_str().unwrap_or_default()) {
        None => Ok("v1"),
        Some(v @ ("v1" | "v2")) => Ok(v),
        Some(_) => Err(ApiError::bad_request("invalid_api_version", "Invalid API Version requested")),
    }
}

/// `GET /credentials/:type/:id` (upstream `runtime.flows.getNodeCredentials`).
pub async fn get_node_credentials(
    Extension(state): Extension<Arc<WebState>>,
    Path((node_type, id)): Path<(String, String)>,
) -> Json<Value> {
    let engine_guard = state.engine.read().await;
    Json(match engine_guard.as_ref() {
        Some(engine) => engine.node_credentials_for_editor(&node_type, &id),
        None => json!({}),
    })
}

/// `GET /flows`: the flows (`v1`), or the flows and their revision (`v2`).
pub async fn get_flows(
    Extension(state): Extension<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let version = api_version(&headers)?;
    // Node-RED never sends credentials in `GET /flows`; the editor reads `GET /credentials/:type/:id`.
    let flows = Value::Array(active_flows(&state).await?);
    if version == "v1" {
        return Ok(Json(flows));
    }
    Ok(Json(json!({ "flows": flows, "rev": current_rev(&state).await })))
}

/// `POST /flows` (upstream `admin/flows.js` `post`): deploy the flows with the
/// `Node-RED-Deployment-Type` (`full`, `flows`, `nodes`), or load them again from the flows file
/// (`reload`). `v1` posts the flows array and answers 204; `v2` posts `{flows, rev, credentials}`
/// and answers `{rev}`. A `rev` that is not the current one is a conflict (409).
pub async fn post_flows(
    Extension(state): Extension<Arc<WebState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let version = api_version(&headers)?;
    let header = headers.get("Node-RED-Deployment-Type").and_then(|v| v.to_str().ok()).unwrap_or("full");
    // Only `application/json` (415), as Node-RED's bodyParser.json: a cross-site page then cannot
    // deploy without a CORS preflight. A `reload` has no body, and its header needs a preflight.
    let is_json = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json")));
    if header != "reload" && !is_json {
        return Ok(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    }
    let lock = state.deploy_lock.clone().lock_owned().await;
    let rev = if header == "reload" {
        let state = state.clone();
        detached(lock, async move { reload_flows(&state).await }).await?
    } else {
        let deployment_type: DeploymentType = header
            .parse()
            .map_err(|e: pnex_flow_core::PnexFlowError| ApiError::bad_request("invalid_request", e.to_string()))?;
        let body: Value =
            serde_json::from_slice(&body).map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?;
        let (flows, credentials) = if version == "v1" {
            (body, None)
        } else {
            if let Some(rev) = body.get("rev")
                && rev != &Value::String(current_rev(&state).await)
            {
                return Err(ApiError::new(StatusCode::CONFLICT, "version_mismatch", "Error"));
            }
            (body.get("flows").cloned().unwrap_or(Value::Null), body.get("credentials").cloned())
        };
        let Value::Array(mut flows) = flows else {
            return Err(ApiError::bad_request("unexpected_error", "The flows must be an array"));
        };
        if let Some(encrypted) = credentials.as_ref().filter(|c| c.get("$").is_some()) {
            // Upstream: a set of encrypted credentials is loaded (and decrypted) as a whole.
            let engine = state.engine.read().await.clone();
            let engine = engine.ok_or_else(|| ApiError::bad_request("unexpected_error", "Runtime not started"))?;
            engine.load_credentials(encrypted.clone()).map_err(|e| {
                let code = e
                    .downcast_ref::<pnex_flow_core::runtime::flows_module::FlowsError>()
                    .map(|f| f.code)
                    .unwrap_or("unexpected_error");
                ApiError::bad_request(code, e.to_string())
            })?;
        } else if let Some(Value::Object(by_id)) = credentials {
            // A set of credentials by node id replaces the credentials of the flows.
            for node in flows.iter_mut().filter_map(Value::as_object_mut) {
                let id = node.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
                if let Some(creds) = by_id.get(&id) {
                    node.insert("credentials".into(), creds.clone());
                }
            }
        }
        set_flows(&state, lock, flows, deployment_type).await?
    };
    if version == "v1" {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Ok(Json(json!({ "rev": rev })).into_response())
    }
}

/// Upstream `runtime.flows.state()`: `start` or `stop`.
async fn flows_state(state: &WebState) -> &'static str {
    match state.engine.read().await.as_ref() {
        Some(engine) if engine.is_running() => "start",
        _ => "stop",
    }
}

/// `GET /flows/state`
pub async fn get_flows_state(Extension(state): Extension<Arc<WebState>>) -> Json<Value> {
    Json(json!({ "state": flows_state(&state).await }))
}

/// `POST /flows/state` (only when `runtimeState.enabled`): start or stop the flows.
pub async fn post_flows_state(
    Extension(state): Extension<Arc<WebState>>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let requested = payload.get("state").and_then(Value::as_str).unwrap_or_default();
    let engine = state.engine.read().await.clone();
    let engine = engine.ok_or_else(|| ApiError::bad_request("unexpected_error", "Runtime not started"))?;
    let start = match requested {
        "start" => true,
        "stop" => false,
        _ => return Err(ApiError::bad_request("invalid_run_state", "Cannot set runtime state. Invalid state")),
    };
    let lock = state.deploy_lock.clone().lock_owned().await;
    detached(lock, async move {
        match start {
            true if !engine.is_running() => engine.start().await?,
            false if engine.is_running() => engine.stop().await?,
            _ => {}
        }
        Ok(())
    })
    .await?;
    let current = flows_state(&state).await;
    state.comms.publish("notification/runtime-state", &json!({"state": current, "deploy": false}), true).await;
    Ok(Json(json!({ "state": current })))
}

/// Upstream `flows.getFlow(id)`: a tab with its nodes, configuration nodes and subflows, or the
/// global configuration (`global`).
fn get_flow_config(flows: &[Value], registry_known: &dyn Fn(&str) -> bool, id: &str) -> Option<Value> {
    let parsed = pnex_flow_core::runtime::flows_util::parse_config(flows, registry_known);
    let flow = if id == "global" { parsed.clone() } else { parsed.get("flows")?.get(id)?.clone() };
    let mut result = Map::new();
    result.insert("id".into(), id.into());
    if let Some(label) = flow.get("label").filter(|l| !l.is_null() && l != &&json!("")) {
        result.insert("label".into(), label.clone());
    }
    for key in ["disabled", "info", "env"] {
        if let Some(value) = flow.get(key) {
            result.insert(key.into(), value.clone());
        }
    }
    // The value of an env of type `cred` is a credential (upstream `sanitiseNode`).
    let strip_env = |node: &mut Value| {
        for env in node.get_mut("env").and_then(Value::as_array_mut).into_iter().flatten() {
            if env.get("type").and_then(Value::as_str) == Some("cred")
                && let Some(o) = env.as_object_mut()
            {
                o.shift_remove("value");
            }
        }
    };
    let mut result = Value::Object(result);
    strip_env(&mut result);
    let Value::Object(mut result) = result else { unreachable!("an object") };
    let strip = |node: &Value| {
        let mut node = node.clone();
        if let Some(o) = node.as_object_mut() {
            o.shift_remove("credentials");
        }
        strip_env(&mut node);
        node
    };
    let values = |v: Option<&Value>| -> Vec<Value> {
        v.and_then(Value::as_object).map(|m| m.values().map(strip).collect()).unwrap_or_default()
    };
    if id != "global" {
        let mut nodes = values(flow.get("groups"));
        for node in values(flow.get("nodes")) {
            let mut node = node;
            if node.get("type").and_then(Value::as_str) == Some("link out")
                && let Some(o) = node.as_object_mut()
            {
                o.shift_remove("wires");
            }
            nodes.push(node);
        }
        result.insert("nodes".into(), Value::Array(nodes));
    }
    let configs = values(flow.get("configs"));
    if !configs.is_empty() {
        result.insert("configs".into(), Value::Array(configs));
    }
    let subflows: Vec<Value> = flow
        .get("subflows")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.values())
        .map(|sf| {
            let mut sf = strip(sf);
            let mut nodes = values(sf.get("nodes"));
            nodes.extend(values(sf.get("groups")));
            sf["nodes"] = Value::Array(nodes);
            if sf.get("configs").is_some() {
                sf["configs"] = Value::Array(values(sf.get("configs")));
            }
            if let Some(o) = sf.as_object_mut() {
                o.shift_remove("groups");
                o.shift_remove("instances");
            }
            sf
        })
        .collect();
    if !subflows.is_empty() {
        result.insert("subflows".into(), Value::Array(subflows));
    }
    Some(Value::Object(result))
}

async fn known_type_fn(state: &WebState) -> impl Fn(&str) -> bool + use<> {
    let registry = state.registry.read().await.clone();
    move |t: &str| registry.as_ref().is_some_and(|r| r.get(t).is_some())
}

/// `GET /flow/:id`
pub async fn get_flow(
    Extension(state): Extension<Arc<WebState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let flows = active_flows(&state).await?;
    let known = known_type_fn(&state).await;
    get_flow_config(&flows, &known, &id).map(Json).ok_or_else(|| ApiError::not_found("Error"))
}

/// A tab node of the flow API: `type`, `label`, `id`, with `info`, `disabled` and `env` when the
/// flow has them.
fn tab_node(flow: &Value, id: &str) -> Value {
    let mut tab = json!({"type": "tab", "label": flow.get("label").cloned().unwrap_or(Value::Null), "id": id});
    for key in ["info", "disabled", "env", "credentials"] {
        if let Some(value) = flow.get(key) {
            tab[key] = value.clone();
        }
    }
    tab
}

/// The `nodes` or `configs` array of a flow body: each entry must be a node object.
fn node_array(flow: &Value, key: &str) -> Result<Vec<Value>, ApiError> {
    match flow.get(key) {
        None => Ok(vec![]),
        Some(Value::Array(nodes)) if nodes.iter().all(Value::is_object) => Ok(nodes.clone()),
        Some(_) => Err(ApiError::bad_request("unexpected_error", format!("invalid {key} property"))),
    }
}

/// `POST /flow` (upstream `flows.addFlow`): add a tab with its nodes, as a `flows` deploy.
pub async fn post_flow(
    Extension(state): Extension<Arc<WebState>>,
    Json(flow): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let lock = state.deploy_lock.clone().lock_owned().await;
    if flow.get("nodes").is_none() {
        return Err(ApiError::bad_request("unexpected_error", "missing nodes property"));
    }
    let nodes = node_array(&flow, "nodes")?;
    let mut config = active_flows(&state).await?;
    let id = ElementId::new().to_string();
    let mut tab = tab_node(&flow, &id);
    if let Some(o) = tab.as_object_mut() {
        o.shift_remove("credentials");
    }
    let mut added = vec![tab];
    let configs = node_array(&flow, "configs")?;
    for node in nodes.iter().chain(configs.iter()) {
        if config.iter().any(|n| n.get("id").is_some() && n.get("id") == node.get("id")) {
            return Err(ApiError::bad_request("unexpected_error", "duplicate id"));
        }
        let node_type = node.get("type").and_then(Value::as_str).unwrap_or_default();
        if node_type == "tab" || node_type == "subflow" {
            return Err(ApiError::bad_request("unexpected_error", format!("invalid node type: {node_type}")));
        }
        let mut node = node.clone();
        node["z"] = Value::String(id.clone());
        added.push(node);
    }
    config.extend(added);
    set_flows(&state, lock, config, DeploymentType::Flows).await?;
    Ok(Json(json!({ "id": id })))
}

/// `PUT /flow/:id` (upstream `flows.updateFlow`): replace a tab and its nodes, or the global
/// configuration nodes and subflows (`global`), as a `flows` deploy.
pub async fn put_flow(
    Extension(state): Extension<Arc<WebState>>,
    Path(id): Path<String>,
    Json(flow): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let lock = state.deploy_lock.clone().lock_owned().await;
    let config = active_flows(&state).await?;
    let is_tab =
        |z: &str| config.iter().any(|n| n.get("type") == Some(&json!("tab")) && n.get("id") == Some(&json!(z)));
    let mut new_config: Vec<Value>;
    let mut nodes: Vec<Value>;
    if id == "global" {
        new_config = config
            .iter()
            .filter(|n| n.get("type") == Some(&json!("tab")) || n.get("z").and_then(Value::as_str).is_some_and(is_tab))
            .cloned()
            .collect();
        nodes = node_array(&flow, "configs")?;
        for sf in node_array(&flow, "subflows")? {
            let mut sf = sf;
            for key in ["nodes", "configs"] {
                nodes.extend(node_array(&sf, key)?);
                if let Some(o) = sf.as_object_mut() {
                    o.shift_remove(key);
                }
            }
            nodes.push(sf);
        }
    } else {
        if !is_tab(&id) {
            return Err(ApiError::not_found("Error"));
        }
        new_config = config
            .iter()
            .filter(|n| n.get("z") != Some(&json!(id)) && n.get("id") != Some(&json!(id)))
            .cloned()
            .collect();
        nodes = vec![tab_node(&flow, &id)];
        nodes.extend(node_array(&flow, "nodes")?);
        nodes.extend(node_array(&flow, "configs")?);
        for node in nodes.iter_mut().skip(1) {
            node["z"] = Value::String(id.clone());
        }
    }
    new_config.extend(nodes);
    set_flows(&state, lock, new_config, DeploymentType::Flows).await?;
    Ok(Json(json!({ "id": id })))
}

/// `DELETE /flow/:id` (upstream `flows.removeFlow`)
pub async fn delete_flow(
    Extension(state): Extension<Arc<WebState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let lock = state.deploy_lock.clone().lock_owned().await;
    if id == "global" {
        return Err(ApiError::bad_request("unexpected_error", "not allowed to remove global"));
    }
    let config = active_flows(&state).await?;
    if !config.iter().any(|n| n.get("type") == Some(&json!("tab")) && n.get("id") == Some(&json!(id))) {
        return Err(ApiError::not_found("Error"));
    }
    let new_config =
        config.into_iter().filter(|n| n.get("z") != Some(&json!(id)) && n.get("id") != Some(&json!(id))).collect();
    set_flows(&state, lock, new_config, DeploymentType::Flows).await?;
    Ok(StatusCode::NO_CONTENT)
}
