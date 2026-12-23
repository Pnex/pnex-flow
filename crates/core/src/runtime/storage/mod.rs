//! The storage of the runtime (upstream `@node-red/runtime/lib/storage`): flows, credentials,
//! global settings, sessions and the `local` library.
//!
//! - [`Storage`] is upstream `storage/index.js`: it wraps a [`StorageModule`], hashes the flows and
//!   gives defaults for the optional functions.
//! - [`localfilesystem::LocalFileSystem`] is the default module: the files of the user directory,
//!   and the Projects feature ([`projects`]) when `editorTheme.projects.enabled` is set.
//!
//! The functions are blocking: an async caller runs them with `spawn_blocking`.

pub mod library;
pub mod localfilesystem;
pub mod projects;
pub mod util;

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use sha2::Digest;

/// An error of the storage, as the `Error` objects of upstream: a message and an optional `code`
/// that the admin API sends to the editor.
#[derive(Debug, Clone, Default)]
pub struct StorageError {
    pub code: Option<String>,
    pub message: String,
    /// The remote of a failed git operation (upstream `err.remote`).
    pub remote: Option<String>,
    /// The project of a `project_not_found` error.
    pub project: Option<String>,
    /// The standard output of a failed git command.
    pub stdout: Option<String>,
}

pub type SResult<T> = Result<T, StorageError>;

impl StorageError {
    pub fn new(message: impl Into<String>) -> Self {
        StorageError { message: message.into(), ..Default::default() }
    }

    pub fn coded(code: &str, message: impl Into<String>) -> Self {
        StorageError { code: Some(code.to_owned()), message: message.into(), ..Default::default() }
    }

    /// `err.toString()`: `Error: <message>`.
    pub fn to_js_string(&self) -> String {
        format!("Error: {}", self.message)
    }
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StorageError {}

impl From<std::io::Error> for StorageError {
    /// The `code` of a Node.js file system error.
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        let code = match e.kind() {
            NotFound => Some("ENOENT"),
            PermissionDenied => Some("EACCES"),
            AlreadyExists => Some("EEXIST"),
            NotADirectory => Some("ENOTDIR"),
            IsADirectory => Some("EISDIR"),
            _ => None,
        };
        StorageError { code: code.map(str::to_owned), message: e.to_string(), ..Default::default() }
    }
}

impl From<serde_json::Error> for StorageError {
    fn from(e: serde_json::Error) -> Self {
        StorageError::new(e.to_string())
    }
}

/// The functions of a storage module (upstream `storageModule`). The optional ones return `None`
/// when the module does not have them.
pub trait StorageModule: Send + Sync {
    fn init(&self) -> SResult<()>;
    fn get_flows(&self) -> SResult<Value>;
    fn save_flows(&self, flows: &Value, user: Option<&str>) -> SResult<()>;
    fn get_credentials(&self) -> SResult<Value>;
    fn save_credentials(&self, credentials: &Value) -> SResult<()>;
    fn get_settings(&self) -> Option<SResult<Value>> {
        None
    }
    fn save_settings(&self, _settings: &Value) -> Option<SResult<()>> {
        None
    }
    fn get_sessions(&self) -> Option<SResult<Value>> {
        None
    }
    fn save_sessions(&self, _sessions: &Value) -> Option<SResult<()>> {
        None
    }
    fn get_library_entry(&self, kind: &str, path: &str) -> SResult<Value>;
    fn save_library_entry(&self, kind: &str, path: &str, meta: &Map<String, Value>, body: &str) -> SResult<()>;
    /// The deprecated flow library functions.
    fn get_all_flows(&self) -> Option<SResult<Value>> {
        None
    }
    fn get_flow(&self, _name: &str) -> Option<SResult<Value>> {
        None
    }
    fn save_flow(&self, _name: &str, _data: &str) -> Option<SResult<()>> {
        None
    }
    /// The Projects feature of the module, when it is enabled.
    fn projects(&self) -> Option<&projects::Projects> {
        None
    }
}

/// The flows and credentials that the storage gives (upstream `storage.getFlows()`).
#[derive(Debug, Clone)]
pub struct FlowsConfig {
    pub flows: Value,
    pub credentials: Value,
    pub rev: String,
}

/// Upstream `storage/index.js`.
pub struct Storage {
    module: Arc<dyn StorageModule>,
    settings_lock: Mutex<()>,
    library_flows_cache: Mutex<Option<Value>>,
}

/// `sha256(JSON.stringify(flows))` in hex: the revision of a set of flows.
pub fn flows_rev(flows: &Value) -> String {
    hex::encode(sha2::Sha256::digest(flows.to_string().as_bytes()))
}

fn forbidden() -> StorageError {
    StorageError::coded("forbidden", "")
}

/// Upstream `is_malicious`: a path with `../` or `..\`.
fn is_malicious(path: &str) -> bool {
    path.contains("../") || path.contains("..\\")
}

impl Storage {
    /// Upstream `moduleSelector`: the module that `storageModule` names. Only the built-in
    /// `localfilesystem` module can be named: loading a module by name needs Node.js.
    pub fn select(
        name: Option<&str>,
        settings: Arc<crate::runtime::settings::Settings>,
    ) -> SResult<Arc<localfilesystem::LocalFileSystem>> {
        match name {
            None | Some("localfilesystem") => Ok(Arc::new(localfilesystem::LocalFileSystem::new(settings))),
            Some(other) => Err(StorageError::coded("MODULE_NOT_FOUND", format!("Cannot find module './{other}'"))),
        }
    }

    /// Upstream `storage.init(runtime)` with the module of `storageModule`: the module is
    /// initialised before the storage is returned.
    pub fn init(module: Arc<dyn StorageModule>) -> SResult<Self> {
        module.init()?;
        Ok(Storage { module, settings_lock: Mutex::new(()), library_flows_cache: Mutex::new(None) })
    }

    pub fn module(&self) -> &Arc<dyn StorageModule> {
        &self.module
    }

    /// The Projects feature, when the module has it and it is enabled.
    pub fn projects(&self) -> Option<&projects::Projects> {
        self.module.projects()
    }

    pub fn get_flows(&self) -> SResult<FlowsConfig> {
        let flows = self.module.get_flows()?;
        let credentials = self.module.get_credentials()?;
        let rev = flows_rev(&flows);
        Ok(FlowsConfig { flows, credentials, rev })
    }

    /// Upstream `saveFlows(config, user)`: save the credentials when they changed, then the flows.
    /// Returns the revision of the flows.
    pub fn save_flows(&self, flows: &Value, credentials: Option<&Value>, user: Option<&str>) -> SResult<String> {
        if let Some(credentials) = credentials {
            self.module.save_credentials(credentials)?;
        }
        self.module.save_flows(flows, user)?;
        Ok(flows_rev(flows))
    }

    pub fn save_credentials(&self, credentials: &Value) -> SResult<()> {
        self.module.save_credentials(credentials)
    }

    /// `None` when the module has no settings functions.
    pub fn get_settings(&self) -> SResult<Option<Value>> {
        self.module.get_settings().transpose()
    }

    /// One save at a time (upstream `settingsSaveMutex`).
    pub fn save_settings(&self, settings: &Value) -> SResult<()> {
        let _guard = self.settings_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.module.save_settings(settings).unwrap_or(Ok(()))
    }

    pub fn get_sessions(&self) -> SResult<Option<Value>> {
        self.module.get_sessions().transpose()
    }

    pub fn save_sessions(&self, sessions: &Value) -> SResult<()> {
        self.module.save_sessions(sessions).unwrap_or(Ok(()))
    }

    pub fn get_library_entry(&self, kind: &str, path: &str) -> SResult<Value> {
        if is_malicious(path) {
            return Err(forbidden());
        }
        self.module.get_library_entry(kind, path)
    }

    pub fn save_library_entry(&self, kind: &str, path: &str, meta: &Map<String, Value>, body: &str) -> SResult<()> {
        if is_malicious(path) {
            return Err(forbidden());
        }
        self.module.save_library_entry(kind, path, meta, body)
    }

    /// Deprecated `getAllFlows`: the tree of the flow library, `{d: {dir: ...}, f: [name, ...]}`.
    pub fn get_all_flows(&self) -> SResult<Value> {
        if let Some(result) = self.module.get_all_flows() {
            return result;
        }
        let mut cache = self.library_flows_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = cache.as_ref() {
            return Ok(cached.clone());
        }
        let result = self.list_flows("/")?;
        *cache = Some(result.clone());
        Ok(result)
    }

    fn list_flows(&self, path: &str) -> SResult<Value> {
        let entries = self.module.get_library_entry("flows", path)?;
        let mut result = Map::new();
        for entry in entries.as_array().into_iter().flatten() {
            if let Some(dir) = entry.as_str() {
                let sub = self.list_flows(&format!("{}/{dir}", path.trim_end_matches('/')))?;
                result.entry("d").or_insert_with(|| json!({}))[dir] = sub;
            } else if let Some(fname) = entry.get("fn").and_then(Value::as_str) {
                let name = match entry.get("name").and_then(Value::as_str) {
                    Some(name) if !name.is_empty() => name.to_owned(),
                    _ => fname.strip_suffix(".json").unwrap_or(fname).to_owned(),
                };
                result.entry("f").or_insert_with(|| json!([])).as_array_mut().expect("array").push(name.into());
            }
        }
        Ok(Value::Object(result))
    }

    /// Deprecated `getFlow(fn)`: a flow of the library.
    pub fn get_flow(&self, name: &str) -> SResult<Value> {
        if is_malicious(name) {
            return Err(forbidden());
        }
        self.module.get_flow(name).unwrap_or_else(|| self.module.get_library_entry("flows", name))
    }

    /// Deprecated `saveFlow(fn, data)`: save a flow in the library.
    pub fn save_flow(&self, name: &str, data: &str) -> SResult<()> {
        if is_malicious(name) {
            return Err(forbidden());
        }
        *self.library_flows_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.module
            .save_flow(name, data)
            .unwrap_or_else(|| self.module.save_library_entry("flows", name, &Map::new(), data))
    }
}

/// A sink of `runtime-event`s: `(id, payload, retain)`.
pub type EmitFn = dyn Fn(&str, Option<Value>, bool) + Send + Sync;

/// Upstream `flows.load()` with the storage: read the flows and the credentials (with the key of the
/// active project), then deploy them (`start`) or load them in the stopped engine. A storage error
/// is a `runtime-state` warning for the editor (`notification.warnings.<code>`).
pub async fn load_flows(
    engine: &crate::runtime::engine::Engine,
    storage: Arc<Storage>,
    registry: &crate::runtime::registry::RegistryHandle,
    start: bool,
    emit: &EmitFn,
) -> crate::Result<()> {
    let warn = |code: &str, project: Option<String>| {
        let mut payload = json!({"type": "warning", "error": code, "text": format!("notification.warnings.{code}")});
        if let Some(project) = project {
            payload["project"] = json!(project);
        }
        emit("runtime-state", Some(payload), true);
    };
    let task_storage = storage.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let config = task_storage.get_flows()?;
        let key = task_storage.projects().map(|p| p.active_credential_key()).unwrap_or(None);
        Ok::<_, StorageError>((config, key))
    })
    .await
    .map_err(|e| crate::PnexFlowError::InvalidOperation(e.to_string()))?;
    // Upstream `flows.load` keeps the error: a `runtime-state` warning, a log line and no flows.
    let stop = || async {
        if start {
            engine.deploy_flows(json!([]), registry, None, crate::runtime::engine::DeploymentType::Full).await
        } else {
            engine.replace_flows(json!([]), registry).await
        }
    };
    let (config, key) = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            warn(e.code.as_deref().unwrap_or("unexpected_error"), e.project.clone());
            match (e.code.as_deref(), &e.project) {
                (Some("project_not_found"), Some(project)) => red_log::warn(format!("Project not found : {project}")),
                _ => red_log::warn(format!("Error loading flows: {}", e.to_js_string())),
            }
            return stop().await;
        }
    };
    let projects = storage.projects();
    if let Err(e) = engine.load_project_credentials(config.credentials, key) {
        red_log::warn(format!("Error loading flows: {e}"));
        match projects {
            // The key of the project is wrong: the editor asks for it.
            Some(projects) => {
                projects.set_credential_secret_invalid(true);
                warn("credentials_load_failed", None);
                return stop().await;
            }
            None => warn("credentials_load_failed_reset", None),
        }
    } else {
        if let Some(projects) = projects {
            projects.set_credential_secret_invalid(false);
        }
        emit("runtime-state", None, true);
    }
    if start {
        engine.deploy_flows(config.flows, registry, None, crate::runtime::engine::DeploymentType::Full).await
    } else {
        engine.load_stopped(config.flows, registry, true).await
    }
}

use crate::runtime::red_log;
