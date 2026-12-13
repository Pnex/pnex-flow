//! Admin authentication (upstream `editor-api/lib/auth/`): the `adminAuth` users and their
//! permissions, the access tokens (sessions), the OAuth2 password grant of `POST /auth/token`,
//! `POST /auth/revoke`, `GET /auth/login` and the permission check of each admin route
//! (`needsPermission`).
//!
//! `adminAuth.type = "strategy"` (a Passport.js strategy), a `users`, `authenticate`, `default` or
//! `tokens` function and `tokenHeader` (the header of a `tokens` function) need JavaScript: they
//! are refused at start.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine as _;
use pnex_flow_core::PnexFlowError;
use pnex_flow_core::web::basic_auth::{BasicAuth, CHALLENGE, check_bcrypt, ct_eq};
use rand::RngCore;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Notify, broadcast};

use crate::handlers::WebState;
use crate::red_settings::RedSettings;

/// The file of the sessions in the user directory (upstream `localfilesystem/sessions.js`).
const SESSIONS_FILE: &str = ".sessions.json";
/// Upstream `clients.js`: the two known OAuth2 clients and their secret.
const CLIENTS: [&str; 2] = ["node-red-editor", "node-red-admin"];
const CLIENT_SECRET: &str = "not_available";
/// Upstream `strategies.js`: more than 5 attempts for a user in 10 minutes are refused.
const LOGIN_WINDOW: Duration = Duration::from_secs(600);
const MAX_ATTEMPTS: usize = 5;
/// Upstream `expireSessions` waits 5 seconds after the next expiry time.
const EXPIRY_GRACE_MS: i64 = 5000;
/// A bcrypt hash to check when the user is unknown, so the time does not tell which users exist.
const DUMMY_HASH: &str = "$2a$08$LpYMefvGZ3MjAfZGzcoyR.1BcfHh4wy4NpbN.cEny5aHnWOqjKOXK";

/// The user of a request that passed `needsPermission` (upstream `req.user`).
#[derive(Debug, Clone)]
pub struct AuthUser(pub Value);

impl AuthUser {
    /// The key of the user in `.config.users.json`: `_` for the anonymous user.
    pub fn settings_key(user: Option<&AuthUser>) -> String {
        match user {
            Some(AuthUser(u)) if u.get("anonymous") != Some(&Value::Bool(true)) => {
                u.get("username").and_then(Value::as_str).unwrap_or("_").to_owned()
            }
            _ => "_".to_owned(),
        }
    }
}

#[derive(Default)]
struct Sessions {
    loaded: bool,
    /// The sessions by access token, as upstream saves them.
    map: Map<String, Value>,
}

/// The `adminAuth` setting, with its users and its sessions.
pub struct AdminAuth {
    kind: Option<String>,
    users: HashMap<String, Value>,
    default_permissions: Option<Value>,
    /// `adminAuth.tokens`: the API access tokens and their `{user, scope}`.
    api_tokens: Vec<(String, Value)>,
    session_expiry_secs: f64,
    sessions_file: Option<PathBuf>,
    /// The `readOnly` setting: the sessions stay in memory.
    read_only: bool,
    sessions: Mutex<Sessions>,
    expiry_changed: Notify,
    expired: broadcast::Sender<String>,
    login_attempts: std::sync::Mutex<Vec<(Instant, String)>>,
}

fn not_supported(what: &str) -> anyhow::Error {
    PnexFlowError::NotSupported(format!("`web.adminAuth.{what}` needs JavaScript (a Node.js function or module)"))
        .into()
}

/// JavaScript truthiness of a body value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(_) => true,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Upstream `permissions.hasPermission`: `*` grants all, `read` and `*.read` grant each `x.read`,
/// `write` and `*.write` each `x.write`. An array of permissions needs all of them. An empty
/// permission is always granted.
pub fn has_permission(scope: &Value, permission: &Value) -> bool {
    if permission.as_str() == Some("") {
        return true;
    }
    if let Value::Array(permissions) = permission {
        return permissions.iter().all(|p| has_permission(scope, p));
    }
    if let Value::Array(scopes) = scope {
        return scopes.iter().any(|s| has_permission(s, permission));
    }
    if scope.as_str() == Some("*") || scope == permission {
        return true;
    }
    let (Some(scope), Some(permission)) = (scope.as_str(), permission.as_str()) else {
        return false;
    };
    match scope {
        "read" | "*.read" => permission == "read" || permission.ends_with(".read") && permission.len() > 5,
        "write" | "*.write" => permission == "write" || permission.ends_with(".write") && permission.len() > 6,
        _ => false,
    }
}

impl AdminAuth {
    /// The `adminAuth` setting, if any (upstream `auth.init`, `Users.init`, `Tokens.init`).
    pub fn from_settings(settings: &RedSettings, user_dir: Option<PathBuf>) -> pnex_flow_core::Result<Option<Self>> {
        let Some(admin_auth) = settings.get("adminAuth") else {
            return Ok(None);
        };
        let Some(admin_auth) = admin_auth.as_object() else {
            return Err(PnexFlowError::NotSupported(
                "`web.adminAuth` must be a table: a JavaScript module needs Node.js".to_owned(),
            )
            .into());
        };
        // Upstream merges `adminAuth.module` (a module that `require` loaded) into the setting.
        let mut merged = admin_auth.clone();
        match admin_auth.get("module") {
            None => {}
            Some(Value::Object(module)) => merged.extend(module.clone()),
            Some(_) => return Err(not_supported("module")),
        }
        let kind = merged.get("type").and_then(Value::as_str).map(str::to_owned);
        if kind.as_deref() == Some("strategy") {
            return Err(PnexFlowError::NotSupported(
                "`web.adminAuth.type = \"strategy\"` needs a Passport.js strategy, a Node.js module".to_owned(),
            )
            .into());
        }
        for key in ["authenticate", "tokenHeader"] {
            if merged.contains_key(key) {
                return Err(not_supported(key));
            }
        }
        let mut users = HashMap::new();
        if matches!(kind.as_deref(), Some("credentials")) {
            match merged.get("users") {
                None => {}
                Some(Value::Object(_)) | Some(Value::Array(_)) => {
                    let list = match &merged["users"] {
                        Value::Array(list) => list.clone(),
                        user => vec![user.clone()],
                    };
                    for user in list {
                        let name = user.get("username").and_then(Value::as_str).unwrap_or("undefined").to_owned();
                        users.insert(name, user);
                    }
                }
                Some(_) => return Err(not_supported("users")),
            }
        }
        let default_permissions = match merged.get("default") {
            None | Some(Value::Null) => None,
            Some(Value::Object(default)) => Some(default.get("permissions").cloned().unwrap_or(Value::Null)),
            Some(_) => return Err(not_supported("default")),
        };
        let api_tokens = match merged.get("tokens") {
            None => Vec::new(),
            Some(Value::Array(tokens)) => tokens
                .iter()
                .filter_map(|t| {
                    let token = t.get("token")?.as_str()?.to_owned();
                    let mut info = json!({"user": t.get("user").cloned().unwrap_or(Value::Null)});
                    if let Some(scope) = t.get("scope") {
                        info["scope"] = scope.clone();
                    }
                    Some((token, info))
                })
                .collect(),
            Some(_) => return Err(not_supported("tokens")),
        };
        let session_expiry_secs =
            merged.get("sessionExpiryTime").and_then(Value::as_f64).filter(|s| *s != 0.0).unwrap_or(604800.0);
        Ok(Some(Self {
            kind,
            users,
            default_permissions,
            api_tokens,
            session_expiry_secs,
            sessions_file: user_dir.map(|dir| dir.join(SESSIONS_FILE)),
            read_only: settings.get("readOnly") == Some(&Value::Bool(true)),
            sessions: Mutex::new(Sessions::default()),
            expiry_changed: Notify::new(),
            expired: broadcast::channel(16).0,
            login_attempts: Default::default(),
        }))
    }

    pub fn is_credentials(&self) -> bool {
        self.kind.as_deref() == Some("credentials")
    }

    /// Upstream `Users.get`: the user without its password.
    pub fn user(&self, username: &str) -> Option<Value> {
        let mut user = self.users.get(username)?.clone();
        if let Some(user) = user.as_object_mut() {
            user.remove("password");
        }
        Some(user)
    }

    /// Upstream `Users.authenticate(username, password)`.
    fn authenticate(&self, username: &str, password: &str) -> Option<Value> {
        let Some(user) = self.users.get(username) else {
            check_bcrypt(password, DUMMY_HASH);
            return None;
        };
        let hash = user.get("password").and_then(Value::as_str).unwrap_or_default();
        check_bcrypt(password, hash).then(|| self.user(username)).flatten()
    }

    /// Upstream `Users.default`: the anonymous user, when `adminAuth.default` is set.
    pub fn default_user(&self) -> Option<Value> {
        self.default_permissions.as_ref().map(|p| json!({"anonymous": true, "permissions": p}))
    }

    /// The tokens of the sessions that expire, for the websocket connections that use them.
    pub fn subscribe_expiry(&self) -> broadcast::Receiver<String> {
        self.expired.subscribe()
    }

    /// Saves the sessions: `false` when the storage fails.
    async fn save(&self, sessions: &Map<String, Value>) -> bool {
        let Some(path) = self.sessions_file.clone().filter(|_| !self.read_only) else {
            return true;
        };
        let text = Value::Object(sessions.clone()).to_string();
        let result = tokio::task::spawn_blocking(move || {
            pnex_flow_core::utils::write_file_atomic(&path, text.as_bytes())?;
            // The file holds access tokens: only the owner can read it.
            #[cfg(unix)]
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
            std::io::Result::Ok(())
        })
        .await;
        if let Ok(Err(e)) | Err(e) = result.map_err(std::io::Error::other) {
            log::error!("Cannot save the sessions: {e}");
            return false;
        }
        true
    }

    /// Upstream `expireSessions`: removes the sessions without `expires` or after it.
    async fn expire(&self, sessions: &mut Sessions) {
        let now = now_ms();
        let before = sessions.map.len();
        sessions.map.retain(|token, session| {
            let alive = session.get("expires").and_then(Value::as_i64).is_some_and(|e| e >= now);
            if !alive {
                let _ = self.expired.send(token.clone());
            }
            alive
        });
        if sessions.map.len() != before {
            self.save(&sessions.map).await;
        }
    }

    /// Upstream `loadSessions`: the sessions of the storage, read at the first use.
    async fn loaded(self: &Arc<Self>) -> tokio::sync::MutexGuard<'_, Sessions> {
        let mut sessions = self.sessions.lock().await;
        if !sessions.loaded {
            sessions.loaded = true;
            if let Some(path) = &self.sessions_file {
                // A file that is missing or not valid gives no sessions (upstream `getSessions`).
                sessions.map = tokio::fs::read_to_string(path)
                    .await
                    .ok()
                    .and_then(|text| serde_json::from_str::<Map<String, Value>>(&text).ok())
                    .unwrap_or_default();
            }
            self.expire(&mut sessions).await;
            tokio::spawn(Self::expiry_task(self.clone()));
        }
        sessions
    }

    /// Expires each session 5 seconds after its expiry time (upstream `expiryTimeout`).
    async fn expiry_task(self: Arc<Self>) {
        loop {
            let next = {
                let sessions = self.sessions.lock().await;
                sessions.map.values().filter_map(|s| s.get("expires").and_then(Value::as_i64)).min()
            };
            let wait = next.map(|t| Duration::from_millis((t + EXPIRY_GRACE_MS - now_ms()).max(0) as u64));
            match wait {
                Some(wait) => {
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {
                            let mut sessions = self.sessions.lock().await;
                            self.expire(&mut sessions).await;
                        }
                        _ = self.expiry_changed.notified() => {}
                    }
                }
                None => self.expiry_changed.notified().await,
            }
        }
    }

    /// Upstream `Tokens.get`: the API token or the session of `token`, if it is valid.
    pub async fn get_token(self: &Arc<Self>, token: &str) -> Option<Value> {
        let digest = Sha256::digest(token.as_bytes());
        let same = |other: &str| ct_eq(&Sha256::digest(other.as_bytes()), &digest);
        if let Some((_, info)) = self.api_tokens.iter().find(|(t, _)| same(t)) {
            return Some(info.clone());
        }
        let mut sessions = self.loaded().await;
        let key = sessions.map.keys().find(|k| same(k)).cloned()?;
        let session = sessions.map.get(&key)?.clone();
        if session.get("expires").and_then(Value::as_i64).is_none_or(|e| e < now_ms()) {
            self.expire(&mut sessions).await;
            return None;
        }
        Some(session)
    }

    /// Upstream `Tokens.create` (without exchange code): a new session and its access token, `None`
    /// when the storage cannot save it.
    async fn create_token(self: &Arc<Self>, user: &str, client: &str, scope: &Value) -> Option<(String, f64)> {
        let mut bytes = [0u8; 128];
        rand::rng().fill_bytes(&mut bytes);
        let token = base64::engine::general_purpose::STANDARD.encode(bytes);
        let mut session = json!({"user": user, "client": client});
        if !scope.is_null() {
            session["scope"] = scope.clone();
        }
        session["accessToken"] = token.clone().into();
        session["expires"] = (now_ms() + (self.session_expiry_secs * 1000.0) as i64).into();
        let mut sessions = self.loaded().await;
        sessions.map.insert(token.clone(), session);
        if !self.save(&sessions.map).await {
            sessions.map.remove(&token);
            return None;
        }
        drop(sessions);
        self.expiry_changed.notify_one();
        Some((token, self.session_expiry_secs))
    }

    /// Upstream `Tokens.revoke`.
    async fn revoke(self: &Arc<Self>, token: &str) {
        let digest = Sha256::digest(token.as_bytes());
        let mut sessions = self.loaded().await;
        if let Some(key) = sessions.map.keys().find(|k| ct_eq(&Sha256::digest(k.as_bytes()), &digest)).cloned() {
            sessions.map.remove(&key);
            // The websocket connections of the session close, as when it expires.
            let _ = self.expired.send(key);
        }
        self.save(&sessions.map).await;
    }

    /// Counts an attempt to log in as `username`: `true` when there were more than 5 in 10 minutes.
    fn too_many_attempts(&self, username: &str) -> bool {
        let mut attempts = self.login_attempts.lock().unwrap_or_else(|e| e.into_inner());
        attempts.retain(|(time, _)| time.elapsed() < LOGIN_WINDOW);
        attempts.push((Instant::now(), username.to_owned()));
        attempts.iter().filter(|(_, user)| user == username).count() > MAX_ATTEMPTS
    }

    fn clear_attempts(&self, username: &str) {
        self.login_attempts.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, user)| user != username);
    }

    /// The user of a token, and the scope of the token (upstream bearer strategy).
    pub async fn token_user(self: &Arc<Self>, token: &str) -> Option<(Value, Value)> {
        let session = self.get_token(token).await?;
        let user = session.get("user").and_then(Value::as_str).and_then(|u| self.user(u))?;
        Some((user, session.get("scope").cloned().unwrap_or(Value::Null)))
    }

    /// Upstream `passport.authenticate(['bearer','tokens','anon'])`: the user and the scope of a
    /// request, else the status and the `WWW-Authenticate` challenge of the failure.
    async fn authenticate_request(
        self: &Arc<Self>,
        headers: &HeaderMap,
        query: Option<&str>,
    ) -> Result<(Value, Value), (StatusCode, Option<&'static str>)> {
        let mut failure = (StatusCode::UNAUTHORIZED, Some("Bearer realm=\"Users\""));
        let from_header = match headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            Some(value) => {
                let parts: Vec<&str> = value.split(' ').collect();
                match parts.as_slice() {
                    [scheme, token] if scheme.eq_ignore_ascii_case("bearer") => Some(token.to_string()),
                    [_, _] => None,
                    _ => {
                        failure = (StatusCode::BAD_REQUEST, None);
                        None
                    }
                }
            }
            None => None,
        };
        let token = from_header.or_else(|| {
            url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
                .find(|(k, _)| k == "access_token")
                .map(|(_, v)| v.into_owned())
        });
        if failure.0 == StatusCode::UNAUTHORIZED
            && let Some(token) = token
        {
            if let Some(found) = self.token_user(&token).await {
                return Ok(found);
            }
            log::info!("[audit] auth.invalid-token");
            failure.1 = Some("Bearer realm=\"Users\", error=\"invalid_token\"");
        }
        // The `tokens` strategy needs a JavaScript function: it always fails here.
        if let Some(anon) = self.default_user() {
            let scope = anon["permissions"].clone();
            return Ok((anon, scope));
        }
        Err(failure)
    }
}

/// The permission of an admin route, with `adminAuth` (upstream `needsPermission` of
/// `admin/index.js`, `editor/index.js` and the node routes). `None`: no check.
fn route_permission(state: &WebState, method: &Method, path: &str) -> Option<&'static str> {
    let read = method == Method::GET;
    let rw = |r: &'static str, w: &'static str| Some(if read { r } else { w });
    match path {
        "/flows" | "/flows/state" | "/flow" | "/flow/{id}" => rw("flows.read", "flows.write"),
        "/nodes" | "/nodes/{*path}" => rw("nodes.read", "nodes.write"),
        p if p.starts_with("/context/") => rw("context.read", "context.write"),
        "/settings" => Some("settings.read"),
        "/settings/user" => rw("settings.read", "settings.write"),
        p if p.starts_with("/settings/user/keys") => Some("settings.write"),
        p if p.starts_with("/projects") => rw("projects.read", "projects.write"),
        "/plugins" | "/plugins/messages" => Some("plugins.read"),
        "/diagnostics" => Some("diagnostics.read"),
        "/icons" => Some("nodes.read"),
        p if p.starts_with("/library/") => rw("library.read", "library.write"),
        "/credentials/{type}/{id}" => Some("credentials.read"),
        "/udp-ports/{id}" => Some("udp-ports.read"),
        "/auth/revoke" => Some(""),
        p => {
            let routes = state.web_handlers.routes_handle();
            let routes = routes.lock().unwrap_or_else(|e| e.into_inner());
            routes.iter().find(|d| d.path == p).map(|d| d.permission)
        }
    }
}

fn unauthorized(status: StatusCode, challenge: Option<&str>) -> Response {
    let mut response = (status, status.canonical_reason().unwrap_or_default().to_owned()).into_response();
    if let Some(challenge) = challenge.and_then(|c| HeaderValue::from_str(c).ok()) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, challenge);
    }
    response
}

/// Upstream `needsPermission`, as a route layer of the admin router.
pub async fn needs_permission(
    Extension(state): Extension<Arc<WebState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(auth) = state.auth.clone() else {
        return next.run(request).await;
    };
    let path = request.extensions().get::<MatchedPath>().map(|p| p.as_str().to_owned()).unwrap_or_default();
    let Some(permission) = route_permission(&state, request.method(), &path) else {
        return next.run(request).await;
    };
    match auth.authenticate_request(request.headers(), request.uri().query()).await {
        Ok((user, scope)) => {
            if !has_permission(&scope, &Value::from(permission)) {
                log::info!("[audit] permission.fail permissions={permission}");
                return StatusCode::UNAUTHORIZED.into_response();
            }
            request.extensions_mut().insert(AuthUser(user));
            next.run(request).await
        }
        Err((status, challenge)) => unauthorized(status, challenge),
    }
}

/// Upstream `basicAuthMiddleware`: a request without the user and the password of the setting
/// gets 401. `OPTIONS` passes.
pub async fn basic_auth(auth: Arc<BasicAuth>, request: Request, next: Next) -> Response {
    let header = request.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).map(str::to_owned);
    // bcrypt is slow on purpose: keep it off the async workers.
    let passed = request.method() == Method::OPTIONS
        || tokio::task::spawn_blocking(move || auth.check(header.as_deref())).await.unwrap_or(false);
    if passed {
        return next.run(request).await;
    }
    let mut response = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(CHALLENGE));
    response
}

/// The fields of a JSON or URL-encoded body (upstream `bodyParser.json` and `urlencoded`).
async fn body_fields(request: Request, limit: usize) -> Map<String, Value> {
    let json = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.to_ascii_lowercase().contains("json"));
    let Ok(bytes) = axum::body::to_bytes(request.into_body(), limit).await else {
        return Map::new();
    };
    if json {
        serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
    } else {
        url::form_urlencoded::parse(&bytes).map(|(k, v)| (k.into_owned(), Value::String(v.into_owned()))).collect()
    }
}

/// An OAuth2 error of the token endpoint (oauth2orize `errorHandler`).
fn token_error(status: StatusCode, code: &str, description: &str) -> Response {
    (status, Json(json!({"error": code, "error_description": description}))).into_response()
}

/// `GET /auth/login` (upstream `auth.login`): how the editor logs in.
pub async fn login(Extension(state): Extension<Arc<WebState>>) -> Json<Value> {
    let Some(auth) = &state.auth else {
        return Json(json!({}));
    };
    let mut response = json!({});
    if auth.is_credentials() {
        response = json!({
            "type": "credentials",
            "prompts": [
                {"id": "username", "type": "text", "label": "user.username"},
                {"id": "password", "type": "password", "label": "user.password"}
            ]
        });
    }
    if let Some(login) = state.theme.context.get("login") {
        if let Some(image) = login.get("image") {
            response["image"] = image.clone();
        }
        if let Some(message) = login.get("message") {
            response["loginMessage"] = message.clone();
        }
        if let Some(Value::Object(button)) = login.get("button") {
            let mut prompt = Map::from_iter([("type".to_owned(), Value::from("button"))]);
            prompt.extend(button.clone());
            response["prompts"] = json!([prompt]);
        }
    }
    Json(response)
}

/// `POST /auth/token`: the OAuth2 password grant with `adminAuth.type = "credentials"`, else the
/// exchange of a strategy code (upstream `exchangeCodeForToken`). PNeX Flow has no strategy, so
/// it never issues a code.
pub async fn token(Extension(state): Extension<Arc<WebState>>, request: Request) -> Response {
    let body = body_fields(request, state.settings.api_max_length()).await;
    let Some(auth) = state.auth.clone().filter(|a| a.is_credentials()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Error: Invalid exchange code"}))).into_response();
    };
    // `ensureClientSecret`, then the client password strategy.
    let client_id = body.get("client_id").and_then(Value::as_str).filter(|c| !c.is_empty());
    let secret =
        if truthy(body.get("client_secret")) { body.get("client_secret") } else { Some(&json!(CLIENT_SECRET)) };
    let client = client_id.filter(|id| CLIENTS.contains(id) && secret.and_then(Value::as_str) == Some(CLIENT_SECRET));
    let Some(client) = client else {
        log::info!("[audit] auth.invalid-client client={}", client_id.unwrap_or_default());
        return unauthorized(StatusCode::UNAUTHORIZED, None);
    };
    let grant_type = body.get("grant_type");
    if grant_type.and_then(Value::as_str) != Some("password") {
        let grant = match grant_type {
            None => "undefined".to_owned(),
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        };
        return token_error(
            StatusCode::NOT_IMPLEMENTED,
            "unsupported_grant_type",
            &format!("Unsupported grant type: {grant}"),
        );
    }
    for field in ["username", "password"] {
        if !truthy(body.get(field)) {
            return token_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                &format!("Missing required parameter: {field}"),
            );
        }
    }
    let as_text = |v: &Value| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
    let username = as_text(&body["username"]);
    // A user name or a password that is not a string matches no user.
    let secrets = body["username"].as_str().and(body["password"].as_str()).map(str::to_owned);
    let mut scope = body.get("scope").cloned().unwrap_or(Value::Null);
    if truthy(Some(&scope)) {
        let Some(text) = scope.as_str() else {
            return token_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Invalid parameter: scope must be a string",
            );
        };
        scope = Value::Array(text.split(' ').map(Value::from).collect());
    }
    // Upstream `passwordTokenExchange`.
    if auth.too_many_attempts(&username) {
        log::info!("[audit] auth.login.fail.too-many-attempts username={username} client={client}");
        return token_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "Too many login attempts. Wait 10 minutes and try again",
        );
    }
    let invalid = || token_error(StatusCode::FORBIDDEN, "invalid_grant", "Invalid resource owner credentials");
    // bcrypt is slow on purpose: keep it off the async workers.
    let checker = auth.clone();
    let name = username.clone();
    let user = tokio::task::spawn_blocking(move || checker.authenticate(&name, &secrets?)).await.ok().flatten();
    let Some(user) = user else {
        log::info!("[audit] auth.login.fail.credentials username={username} client={client}");
        return invalid();
    };
    let permissions = user.get("permissions").cloned().unwrap_or(Value::Null);
    if scope.as_str() == Some("") {
        scope = permissions.clone();
    }
    if !has_permission(&permissions, &scope) {
        log::info!("[audit] auth.login.fail.permissions username={username} client={client}");
        return invalid();
    }
    auth.clear_attempts(&username);
    let mut response = Map::new();
    if let Some(token) = user.get("token").filter(|t| truthy(Some(t))) {
        // A user with its own `token` gets it, not a new session.
        response.insert("access_token".to_owned(), token.clone());
    } else {
        let Some((token, expires_in)) = auth.create_token(&username, client, &scope).await else {
            log::info!("[audit] auth.login.fail.error username={username} client={client}");
            return invalid();
        };
        log::info!("[audit] auth.login username={username} client={client}");
        response.insert("access_token".to_owned(), token.into());
        response.insert("expires_in".to_owned(), json!(expires_in));
    }
    response.insert("token_type".to_owned(), "Bearer".into());
    let mut response = Json(Value::Object(response)).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// `POST /auth/revoke` (upstream `auth.revoke`): ends the session of `token`.
pub async fn revoke(Extension(state): Extension<Arc<WebState>>, request: Request) -> Response {
    let body = body_fields(request, state.settings.api_max_length()).await;
    if let (Some(auth), Some(token)) = (&state.auth, body.get("token").and_then(Value::as_str)) {
        auth.revoke(token).await;
    }
    log::info!("[audit] auth.login.revoke");
    match state.settings.editor_theme().pointer("/logout/redirect").filter(|r| truthy(Some(r))) {
        Some(redirect) => Json(json!({"redirect": redirect})).into_response(),
        None => Response::new(Body::empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_as_upstream() {
        let p = |scope: Value, permission: Value| has_permission(&scope, &permission);
        assert!(!p(json!([]), json!("*")));
        assert!(p(json!("*"), json!("read")));
        assert!(p(json!(["read"]), json!("node.read")));
        assert!(!p(json!(["read"]), json!("node.write")));
        assert!(!p(json!(["*.read"]), json!("write")));
        assert!(!p(json!("read"), json!(".read")));
        assert!(p(json!("read"), json!(["foo.read", "bar.read"])));
        assert!(!p(json!("read"), json!(["foo.read", "foo.write"])));
        assert!(p(json!("read"), json!([""])));
        assert!(!p(Value::Null, json!("flows.read")));
        assert!(p(json!("*"), Value::Null));
        assert!(!p(json!("read"), Value::Null));
    }
}
