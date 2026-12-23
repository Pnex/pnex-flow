//! Upstream `editor-api/lib/editor/projects.js` and `sshkeys.js`, with the runtime API of
//! `runtime/lib/api/projects.js` and the SSH key functions of `runtime/lib/api/settings.js`.
//!
//! The routes call the Projects feature of the storage (`git` and `ssh-keygen` run there), on a
//! blocking thread.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use axum::extract::{Extension, Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use pnex_flow_core::runtime::storage::projects::{Projects, ProjectsRuntime};
use pnex_flow_core::runtime::storage::{SResult, Storage, StorageError};

use crate::auth::AuthUser;
use crate::handlers::{ApiError, WebState};

type User = Option<Extension<AuthUser>>;

impl From<StorageError> for ApiError {
    /// Upstream `rejectHandler`: `{code, message}` (and `remote`) with status 400.
    fn from(e: StorageError) -> Self {
        let mut error = ApiError::bad_request(e.code.as_deref().unwrap_or("unexpected_error"), e.message);
        error.remote = e.remote;
        error
    }
}

/// The name of the user of the request (upstream `req.user.username`).
fn username(user: &User) -> Option<String> {
    let Extension(AuthUser(user)) = user.as_ref()?;
    if user.get("anonymous") == Some(&Value::Bool(true)) {
        return None;
    }
    user.get("username").and_then(Value::as_str).map(str::to_owned)
}

/// A JavaScript truthy query value.
fn query_flag(query: &HashMap<String, String>, key: &str) -> bool {
    query.get(key).is_some_and(|v| !v.is_empty())
}

/// Run `f` with the Projects feature on a blocking thread. Without the feature: 404 (upstream
/// `runtimeAPI.projects.available()`).
async fn with_projects<T: Send + 'static>(
    state: &WebState,
    f: impl FnOnce(&Projects) -> SResult<T> + Send + 'static,
) -> Result<T, Box<Response>> {
    let Some(storage) = state.storage.clone().filter(|s| s.projects().is_some()) else {
        return Err(Box::new(StatusCode::NOT_FOUND.into_response()));
    };
    tokio::task::spawn_blocking(move || f(storage.projects().expect("projects")))
        .await
        .map_err(|e| Box::new(ApiError::bad_request("unexpected_error", e.to_string()).into_response()))?
        .map_err(|e| Box::new(ApiError::from(e).into_response()))
}

fn list(projects: &Projects) -> SResult<Value> {
    let mut response = json!({"projects": projects.list_projects()?});
    if let Some(active) = projects.active_project_name() {
        response["active"] = json!(active);
    }
    Ok(response)
}

fn status(projects: &Projects, user: Option<&str>, id: &str, remote: bool) -> SResult<Value> {
    projects.get_status(user, id, remote)
}

macro_rules! run {
    ($state:expr, |$p:ident| $body:expr) => {
        match with_projects(&$state, move |$p| $body).await {
            Ok(value) => value,
            Err(response) => return *response,
        }
    };
}

pub async fn list_projects(Extension(state): Extension<Arc<WebState>>) -> Response {
    Json(run!(state, |p| list(p))).into_response()
}

pub async fn create_project(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Json(body): Json<Value>,
) -> Response {
    let user = username(&user);
    Json(run!(state, |p| p.create_project(user.as_deref(), &body))).into_response()
}

/// `PUT /projects/:id`: make it active, initialise it, or change its settings.
pub async fn put_project(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let user = username(&user);
    let truthy = |key: &str| body.get(key).is_some_and(pnex_flow_core::runtime::storage::projects::project::truthy);
    if truthy("active") {
        let clear_context = body.get("clearContext").map(|v| v.as_bool().unwrap_or(true)).unwrap_or(true);
        Json(run!(state, |p| {
            if p.active_project_name().as_deref() != Some(id.as_str()) {
                p.set_active_project(user.as_deref(), &id, clear_context)?;
            }
            list(p)
        }))
        .into_response()
    } else if truthy("initialise") {
        Json(run!(state, |p| {
            p.initialise_project(user.as_deref(), &id, &body)?;
            p.get_project(&id)
        }))
        .into_response()
    } else if ["credentialSecret", "description", "dependencies", "summary", "version", "files", "git"]
        .iter()
        .any(|k| body.get(k).is_some())
    {
        Json(run!(state, |p| {
            p.update_project(user.as_deref(), &id, &body)?;
            p.get_project(&id)
        }))
        .into_response()
    } else {
        // Upstream checks availability first.
        if state.storage.as_ref().and_then(|s| s.projects()).is_none() {
            return StatusCode::NOT_FOUND.into_response();
        }
        (StatusCode::BAD_REQUEST, Json(json!({"error": "unexpected_error", "message": "invalid_request"})))
            .into_response()
    }
}

pub async fn get_project(Extension(state): Extension<Arc<WebState>>, Path(id): Path<String>) -> Response {
    Json(run!(state, |p| p.get_project(&id))).into_response()
}

pub async fn delete_project(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
) -> Response {
    let user = username(&user);
    run!(state, |p| p.delete_project(user.as_deref(), &id));
    StatusCode::NO_CONTENT.into_response()
}

pub async fn get_status(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = username(&user);
    let remote = query_flag(&query, "remote");
    Json(run!(state, |p| status(p, user.as_deref(), &id, remote))).into_response()
}

pub async fn get_files(Extension(state): Extension<Arc<WebState>>, Path(id): Path<String>) -> Response {
    Json(run!(state, |p| p.get_files(&id))).into_response()
}

pub async fn get_file(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, tree, path)): Path<(String, String, String)>,
) -> Response {
    Json(json!({"content": run!(state, |p| p.get_file(&id, &path, &tree))})).into_response()
}

/// `DELETE /projects/:id/files/_/*`: revert a file. Only the working tree (`_`) has the route.
pub async fn revert_file(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, tree, path)): Path<(String, String, String)>,
) -> Response {
    if tree != "_" {
        return StatusCode::NOT_FOUND.into_response();
    }
    run!(state, |p| p.revert_file(&id, &path));
    StatusCode::NO_CONTENT.into_response()
}

pub async fn stage_file(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path((id, path)): Path<(String, String)>,
) -> Response {
    let user = username(&user);
    Json(run!(state, |p| {
        p.stage_file(&id, &[path])?;
        status(p, user.as_deref(), &id, false)
    }))
    .into_response()
}

pub async fn stage_files(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let user = username(&user);
    let files: Vec<String> = match body.get("files") {
        Some(Value::Array(files)) => files.iter().filter_map(|f| f.as_str().map(str::to_owned)).collect(),
        Some(Value::String(file)) => vec![file.clone()],
        _ => vec![],
    };
    Json(run!(state, |p| {
        p.stage_file(&id, &files)?;
        status(p, user.as_deref(), &id, false)
    }))
    .into_response()
}

pub async fn commit(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let user = username(&user);
    let message = body.get("message").and_then(Value::as_str).unwrap_or_default().to_owned();
    Json(run!(state, |p| {
        p.commit(user.as_deref(), &id, &message)?;
        status(p, user.as_deref(), &id, false)
    }))
    .into_response()
}

pub async fn unstage_file(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path((id, path)): Path<(String, String)>,
) -> Response {
    let user = username(&user);
    Json(run!(state, |p| {
        p.unstage_file(&id, Some(&path))?;
        status(p, user.as_deref(), &id, false)
    }))
    .into_response()
}

pub async fn unstage_all(Extension(state): Extension<Arc<WebState>>, user: User, Path(id): Path<String>) -> Response {
    let user = username(&user);
    Json(run!(state, |p| {
        p.unstage_file(&id, None)?;
        status(p, user.as_deref(), &id, false)
    }))
    .into_response()
}

pub async fn get_file_diff(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, kind, path)): Path<(String, String, String)>,
) -> Response {
    Json(json!({"diff": run!(state, |p| p.get_file_diff(&id, &path, &kind))})).into_response()
}

pub async fn get_commits(
    Extension(state): Extension<Arc<WebState>>,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let limit = query.get("limit").filter(|l| !l.is_empty()).map(|l| json!(l)).unwrap_or(json!(20));
    let before = query.get("before").cloned();
    Json(run!(state, |p| p.get_commits(&id, Some(&limit), before.as_deref()))).into_response()
}

pub async fn get_commit(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, sha)): Path<(String, String)>,
) -> Response {
    Json(json!({"commit": run!(state, |p| p.get_commit(&id, &sha))})).into_response()
}

async fn push_pull(
    state: Arc<WebState>,
    user: User,
    id: String,
    remote: Option<String>,
    query: HashMap<String, String>,
    pull: bool,
) -> Response {
    let user = username(&user);
    let remote = remote.filter(|r| !r.is_empty());
    run!(state, |p| if pull {
        let unrelated = query_flag(&query, "allowUnrelatedHistories");
        p.pull(user.as_deref(), &id, remote.as_deref(), query_flag(&query, "setUpstream"), unrelated)
    } else {
        p.push(user.as_deref(), &id, remote.as_deref(), query_flag(&query, "u"))
    });
    StatusCode::NO_CONTENT.into_response()
}

pub async fn push(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    push_pull(state, user, id, None, query, false).await
}

pub async fn push_remote(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path((id, remote)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    push_pull(state, user, id, Some(remote), query, false).await
}

pub async fn pull(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    push_pull(state, user, id, None, query, true).await
}

pub async fn pull_remote(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path((id, remote)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    push_pull(state, user, id, Some(remote), query, true).await
}

pub async fn abort_merge(Extension(state): Extension<Arc<WebState>>, Path(id): Path<String>) -> Response {
    run!(state, |p| p.abort_merge(&id));
    StatusCode::NO_CONTENT.into_response()
}

pub async fn resolve_merge(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, path)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let resolution = body.get("resolutions").cloned().unwrap_or(Value::Null);
    run!(state, |p| p.resolve_merge(&id, &path, &resolution));
    StatusCode::NO_CONTENT.into_response()
}

pub async fn get_branches(Extension(state): Extension<Arc<WebState>>, user: User, Path(id): Path<String>) -> Response {
    let user = username(&user);
    Json(run!(state, |p| p.get_branches(user.as_deref(), &id, false))).into_response()
}

pub async fn get_remote_branches(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
) -> Response {
    let user = username(&user);
    Json(run!(state, |p| p.get_branches(user.as_deref(), &id, true))).into_response()
}

/// `GET /projects/:id/branches/remote/*/status`.
pub async fn get_branch_status(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, rest)): Path<(String, String)>,
) -> Response {
    let Some(branch) = rest.strip_suffix("/status").map(str::to_owned) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Json(run!(state, |p| p.get_branch_status(&id, &branch))).into_response()
}

pub async fn delete_branch(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, branch)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let force = query_flag(&query, "force");
    run!(state, |p| p.delete_branch(&id, &branch, false, force));
    StatusCode::NO_CONTENT.into_response()
}

pub async fn set_branch(
    Extension(state): Extension<Arc<WebState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let branch = body.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    let create = body.get("create").is_some_and(pnex_flow_core::runtime::storage::projects::project::truthy);
    run!(state, |p| p.set_branch(&id, &branch, create));
    // Upstream answers with the (undefined) result of `setBranch`: an empty body.
    StatusCode::OK.into_response()
}

pub async fn get_remotes(Extension(state): Extension<Arc<WebState>>, Path(id): Path<String>) -> Response {
    Json(run!(state, |p| p.get_remotes(&id))).into_response()
}

pub async fn add_remote(
    Extension(state): Extension<Arc<WebState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let url = body.get("url").and_then(Value::as_str).unwrap_or_default();
    let has_credentials =
        url.get(..url.find("://").map(|i| i + 3).unwrap_or(0)).is_some_and(|scheme| {
            let scheme = scheme.to_ascii_lowercase();
            scheme == "http://" || scheme == "https://"
        }) && url.split("://").nth(1).and_then(|rest| rest.split('/').next()).is_some_and(|host| host.contains('@'));
    if has_credentials && state.storage.as_ref().and_then(|s| s.projects()).is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "unexpected_error", "message": "Git http url must not include username/password"})),
        )
            .into_response();
    }
    Json(run!(state, |p| {
        p.add_remote(&id, &body)?;
        p.get_remotes(&id)
    }))
    .into_response()
}

pub async fn remove_remote(
    Extension(state): Extension<Arc<WebState>>,
    Path((id, remote)): Path<(String, String)>,
) -> Response {
    Json(run!(state, |p| {
        p.remove_remote(&id, &remote)?;
        p.get_remotes(&id)
    }))
    .into_response()
}

pub async fn update_remote(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path((id, remote)): Path<(String, String)>,
    body: Option<Json<Value>>,
) -> Response {
    let user = username(&user);
    let mut body = body.map(|Json(b)| b).filter(Value::is_object).unwrap_or_else(|| json!({}));
    body["name"] = json!(remote);
    run!(state, |p| p.update_remote(user.as_deref(), &id, &remote, &body));
    StatusCode::NO_CONTENT.into_response()
}

/// The routes of `/projects`.
pub fn routes() -> Router {
    Router::new()
        .route("/projects", get(list_projects).post(create_project))
        .route("/projects/", get(list_projects).post(create_project))
        .route("/projects/{id}", get(get_project).put(put_project).delete(delete_project))
        .route("/projects/{id}/status", get(get_status))
        .route("/projects/{id}/files", get(get_files))
        .route("/projects/{id}/files/{tree}/{*path}", get(get_file).delete(revert_file))
        .route("/projects/{id}/stage", post(stage_files).delete(unstage_all))
        .route("/projects/{id}/stage/{*path}", post(stage_file).delete(unstage_file))
        .route("/projects/{id}/commit", post(commit))
        .route("/projects/{id}/diff/{kind}/{*path}", get(get_file_diff))
        .route("/projects/{id}/commits", get(get_commits))
        .route("/projects/{id}/commits/{sha}", get(get_commit))
        .route("/projects/{id}/push", post(push))
        .route("/projects/{id}/push/{*remote}", post(push_remote))
        .route("/projects/{id}/pull", post(pull))
        .route("/projects/{id}/pull/{*remote}", post(pull_remote))
        .route("/projects/{id}/merge", axum::routing::delete(abort_merge))
        .route("/projects/{id}/resolve/{*path}", post(resolve_merge))
        .route("/projects/{id}/branches", get(get_branches).post(set_branch))
        .route("/projects/{id}/branches/remote", get(get_remote_branches))
        .route("/projects/{id}/branches/remote/{*rest}", get(get_branch_status))
        .route("/projects/{id}/branches/{branch}", axum::routing::delete(delete_branch))
        .route("/projects/{id}/remotes", get(get_remotes).post(add_remote))
        .route("/projects/{id}/remotes/{remote}", axum::routing::delete(remove_remote).put(update_remote))
}

// --- SSH keys (upstream `sshkeys.js`) ---

/// Upstream `getSSHKeyUsername`.
fn ssh_username(user: &User) -> String {
    username(user).unwrap_or_else(|| "__default".to_owned())
}

/// Run `f` with the SSH keys. Without the Projects feature, upstream fails with a `TypeError`
/// (`runtime.storage.projects` is not set): an uncoded error.
async fn with_ssh<T: Send + 'static>(
    state: &WebState,
    f: impl FnOnce(&pnex_flow_core::runtime::storage::projects::ssh::Ssh) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let storage: Option<Arc<Storage>> = state.storage.clone();
    tokio::task::spawn_blocking(move || match storage.as_ref().and_then(|s| s.projects()).and_then(Projects::ssh) {
        Some(ssh) => f(ssh),
        None => Err(ApiError::bad_request(
            "unexpected_error",
            "TypeError: Cannot read properties of undefined (reading 'ssh')",
        )),
    })
    .await
    .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?
}

pub async fn list_keys(Extension(state): Extension<Arc<WebState>>, user: User) -> Result<Json<Value>, ApiError> {
    let user = ssh_username(&user);
    let keys = with_ssh(&state, move |ssh| ssh.list_ssh_keys(&user).map_err(ApiError::from)).await?;
    Ok(Json(json!({"keys": keys})))
}

pub async fn get_key(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = ssh_username(&user);
    let key = with_ssh(&state, move |ssh| match ssh.get_ssh_key(&user, &id) {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "Key not found")),
        Err(e) => Err(e.into()),
    })
    .await?;
    Ok(Json(json!({"publickey": key})))
}

pub async fn generate_key(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let user = ssh_username(&user);
    let options = json!({
        "name": body.get("name"),
        "password": body.get("password"),
        "comment": body.get("comment"),
        "size": body.get("size"),
    });
    let name = with_ssh(&state, move |ssh| ssh.generate_ssh_key(&user, &options).map_err(ApiError::from)).await?;
    Ok(Json(json!({"name": name})))
}

pub async fn delete_key(
    Extension(state): Extension<Arc<WebState>>,
    user: User,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let user = ssh_username(&user);
    with_ssh(&state, move |ssh| ssh.delete_ssh_key(&user, &id).map_err(ApiError::from)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn ssh_key_routes() -> Router {
    Router::new()
        .route("/settings/user/keys", get(list_keys).post(generate_key))
        .route("/settings/user/keys/", get(list_keys).post(generate_key))
        .route("/settings/user/keys/{id}", get(get_key).delete(delete_key))
}

// --- The runtime of the projects ---

/// What the Projects feature asks of the runtime: reload the flows, change the key of the
/// credentials, and send the runtime events to the editors.
pub struct WebProjectsRuntime {
    state: Weak<WebState>,
    handle: tokio::runtime::Handle,
}

impl WebProjectsRuntime {
    pub fn new(state: &Arc<WebState>) -> Arc<Self> {
        Arc::new(WebProjectsRuntime { state: Arc::downgrade(state), handle: tokio::runtime::Handle::current() })
    }

    fn state(&self) -> SResult<Arc<WebState>> {
        self.state.upgrade().ok_or_else(|| StorageError::new("The server is stopped"))
    }
}

impl ProjectsRuntime for WebProjectsRuntime {
    fn reload_flows(&self, clear_context: bool) -> SResult<()> {
        let state = self.state()?;
        self.handle
            .block_on(state.reload_flows_from_storage(clear_context, true))
            .map_err(|e| StorageError::new(e.to_string()))
    }

    fn set_credential_secret(&self, key: Option<&str>) {
        if let Ok(state) = self.state()
            && let Some(engine) = self.handle.block_on(state.engine.read()).as_ref()
        {
            engine.set_credential_key(key);
        }
    }

    fn clear_credentials(&self) {
        if let Ok(state) = self.state()
            && let Some(engine) = self.handle.block_on(state.engine.read()).as_ref()
        {
            engine.clear_credentials();
        }
    }

    fn export_credentials(&self) -> SResult<Value> {
        let state = self.state()?;
        let guard = self.handle.block_on(state.engine.read());
        match guard.as_ref() {
            Some(engine) => engine.export_credentials().map_err(|e| StorageError::new(e.to_string())),
            None => Ok(json!({})),
        }
    }

    fn emit(&self, id: &str, payload: Option<Value>, retain: bool) {
        let Ok(state) = self.state() else { return };
        let topic = format!("notification/{id}");
        let payload = payload.unwrap_or_else(|| json!({}));
        // Called from a blocking thread or from a task: never block an async worker.
        self.handle.spawn(async move { state.comms.publish(&topic, &payload, retain).await });
    }
}
