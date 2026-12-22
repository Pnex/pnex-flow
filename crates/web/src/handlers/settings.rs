//! The settings routes (upstream `admin/settings.js`, `editor/settings.js`, `admin/plugins.js`,
//! `admin/diagnostics.js` and `runtime/lib/api/settings.js`).

use std::sync::Arc;

use axum::{
    Extension,
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Json, Response},
};
use serde_json::{Value, json};

use crate::auth::AuthUser;
use crate::handlers::{ApiError, WebState};
use crate::red_settings::extend;

/// Upstream `i18n.availableLanguages("editor")`: the languages with an editor catalog.
async fn editor_languages(state: &WebState) -> Vec<String> {
    let mut languages = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(state.static_dir.join("locales")).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.path().join("editor.json").is_file() {
                languages.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    languages.sort();
    languages
}

/// The libraries of the editor (upstream `library.getLibraries()`).
pub fn libraries() -> Value {
    json!([
        {"id": "local", "label": "editor:library.types.local", "user": false, "icon": "font-awesome/fa-hdd-o"},
        {"id": "examples", "label": "editor:library.types.examples", "user": false,
         "icon": "font-awesome/fa-life-ring", "types": ["flows"], "readOnly": true}
    ])
}

/// `GET /settings` (upstream `getRuntimeSettings` and `admin/settings.js`).
pub async fn get_settings(
    Extension(state): Extension<Arc<WebState>>,
    user: Option<Extension<AuthUser>>,
) -> Json<Value> {
    let settings = &state.settings;
    let mut result = json!({
        "httpNodeRoot": settings.node_root(),
        "version": env!("NODE_RED_VERSION"),
    });
    // The user of the request, with `adminAuth`.
    if let Some(Extension(AuthUser(user))) = user {
        let mut safe = serde_json::Map::new();
        for prop in ["anonymous", "username", "image", "permissions"] {
            if let Some(value) = user.get(prop) {
                safe.insert(prop.to_owned(), value.clone());
            }
        }
        result["user"] = Value::Object(safe);
    }
    if settings.disable_editor() {
        return Json(result);
    }
    let (default_store, stores) = match state.engine.read().await.as_ref() {
        Some(engine) => engine.get_context_manager().list_stores(),
        None => ("memory".to_owned(), vec!["memory".to_owned()]),
    };
    result["context"] = json!({"default": default_store, "stores": stores});
    let theme = settings.editor_theme();
    let mut code_editor = theme.get("codeEditor").filter(|c| c.is_object()).cloned().unwrap_or_else(|| json!({}));
    code_editor["lib"] = settings.code_editor_lib().into();
    if code_editor.get("options").is_none() {
        code_editor["options"] = json!({});
    }
    result["codeEditor"] = code_editor;
    if let Some(markdown) = theme.get("markdownEditor").filter(|m| m.is_object()) {
        let mut markdown = markdown.clone();
        if markdown.get("mermaid").is_none() {
            markdown["mermaid"] = json!({"enabled": true});
        }
        result["markdownEditor"] = markdown;
    }
    if let Some(mermaid) = theme.get("mermaid") {
        result["mermaid"] = mermaid.clone();
    }
    result["libraries"] = libraries();
    if let Some(categories) = settings.get("paletteCategories").filter(|c| c.is_array()) {
        result["paletteCategories"] = categories.clone();
    }
    if settings.get("flowFilePretty") == Some(&Value::Bool(true)) {
        result["flowFilePretty"] = true.into();
    }
    // No module installer: npm is not part of PNeX Flow.
    let mut external = settings.get("externalModules").filter(|e| e.is_object()).cloned().unwrap_or_else(|| json!({}));
    if external.get("palette").is_none_or(|p| !p.is_object()) {
        external["palette"] = json!({});
    }
    external["palette"]["allowInstall"] = false.into();
    external["palette"]["allowUpload"] = false.into();
    result["externalModules"] = external;
    if let Some(storage) = state.storage.clone().filter(|s| s.projects().is_some()) {
        let block = tokio::task::spawn_blocking(move || {
            let projects = storage.projects().expect("projects");
            let mut block = serde_json::Map::new();
            if let Some(mut project) = projects.active_project() {
                // The URL of a remote can have credentials.
                if let Some(p) = project.as_object_mut() {
                    p.shift_remove("git");
                }
                block.insert("project".into(), project);
            } else if projects.flow_file_exists() {
                block.insert(
                    "files".into(),
                    json!({"flow": projects.flow_filename(), "credentials": projects.credentials_filename()}),
                );
            }
            block.insert("git".into(), json!({"globalUser": projects.global_git_user()}));
            block
        })
        .await
        .unwrap_or_default();
        for (key, value) in block {
            result[key] = value;
        }
    }
    // Upstream `getCredentialKeyType`: `undefined` (left out) before the credentials load.
    if let Some(engine) = state.engine.read().await.as_ref()
        && !engine.credential_key_type().is_empty()
    {
        result["flowEncryptionType"] = engine.credential_key_type().into();
    }
    let diagnostics = settings.diagnostics_enabled();
    let diagnostics_ui =
        diagnostics && settings.get("diagnostics").and_then(|d| d.get("ui")) != Some(&Value::Bool(false));
    result["diagnostics"] = json!({"enabled": diagnostics, "ui": diagnostics_ui});
    let runtime_state = settings.runtime_state_enabled();
    let runtime_state_ui =
        runtime_state && settings.get("runtimeState").and_then(|d| d.get("ui")) == Some(&Value::Bool(true));
    result["runtimeState"] = json!({"enabled": runtime_state, "ui": runtime_state_ui});
    if let Some(enabled) = state.telemetry.is_enabled() {
        result["telemetryEnabled"] = enabled.into();
    }
    if state.telemetry.is_locked() {
        result["telemetryLocked"] = true.into();
    }
    if let Some(defaults) = settings.get("nodeDefaults") {
        result["nodeDefaults"] = defaults.clone();
    }
    // The settings of the node types (upstream `exportNodeSettings`), but for disabled sets.
    if let Some(registry) = state.registry.read().await.as_ref() {
        for (id, metas) in registry.node_sets() {
            let types: Vec<&str> = metas.iter().map(|m| m.type_).collect();
            if registry.is_set_enabled(id) {
                state.runtime_settings.enable_node_settings(&types);
            } else {
                state.runtime_settings.disable_node_settings(&types);
            }
        }
    }
    if let Value::Object(safe) = &mut result {
        state.runtime_settings.export_node_settings(safe);
    }
    let mut editor_theme = state.theme.settings.clone();
    // Upstream deletes `editorTheme.projects` when Projects cannot run (no `git`).
    if state.projects().is_none()
        && let Some(theme) = editor_theme.as_object_mut()
        && theme.get("projects").and_then(|p| p.get("enabled")) == Some(&Value::Bool(true))
    {
        theme.remove("projects");
    }
    editor_theme["languages"] = json!(editor_languages(&state).await);
    result["editorTheme"] = editor_theme;
    Json(result)
}

/// `GET /settings/user` (upstream `getUserSettings`): the settings the editor saved for the user
/// (`_` for the anonymous user).
pub async fn get_user_settings(
    Extension(state): Extension<Arc<WebState>>,
    user: Option<Extension<AuthUser>>,
) -> Result<Json<Value>, ApiError> {
    let key = AuthUser::settings_key(user.as_ref().map(|u| &u.0));
    let value = state
        .runtime_settings
        .get_user_settings(&key)
        .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))?;
    Ok(Json(value.unwrap_or_else(|| json!({}))))
}

/// `POST /settings/user` (upstream `updateUserSettings`): merge and save the user settings.
/// `telemetryEnabled` is a setting of the runtime, not of the user: it turns the update check on
/// or off.
pub async fn update_user_settings(
    Extension(state): Extension<Arc<WebState>>,
    user: Option<Extension<AuthUser>>,
    Json(payload): Json<Value>,
) -> Result<StatusCode, ApiError> {
    let key = AuthUser::settings_key(user.as_ref().map(|u| &u.0));
    let settings = state.runtime_settings.clone();
    let telemetry = state.telemetry.clone();
    tokio::task::spawn_blocking(move || {
        let mut current =
            settings.get_user_settings(&key).ok().flatten().filter(Value::is_object).unwrap_or_else(|| json!({}));
        extend(&mut current, &payload);
        if let Some(enabled) = current.as_object_mut().and_then(|c| c.shift_remove("telemetryEnabled")) {
            // A JavaScript truthy value.
            let on = match &enabled {
                Value::Bool(b) => *b,
                Value::Null => false,
                Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
                Value::String(s) => !s.is_empty(),
                _ => true,
            };
            if on { telemetry.enable() } else { telemetry.disable() }
        }
        settings.set_user_settings(&key, current).map_err(|e| {
            log::warn!("Cannot save user settings: {e}");
            ApiError::bad_request("unexpected_error", e.to_string())
        })
    })
    .await
    .map_err(|e| ApiError::bad_request("unexpected_error", e.to_string()))??;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /plugins`: the plugin list (`Accept: application/json`), else the plugin editor HTML.
/// Node-RED plugins are Node.js modules: PNeX Flow has none.
pub async fn get_plugins(headers: HeaderMap) -> Response {
    if headers.get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()) == Some("application/json") {
        Json(json!([])).into_response()
    } else {
        Html(String::new()).into_response()
    }
}

/// `GET /plugins/messages`: the message catalogs of the plugins (none).
pub async fn get_plugin_messages() -> Json<Value> {
    Json(json!({}))
}

/// `GET /diagnostics` (upstream `admin/diagnostics.js` and `runtime/lib/api/diagnostics.js`).
/// The `nodejs` part tells about the process: PNeX Flow has no Node.js, so `version` is the one
/// of PNeX Flow and `memoryUsage` has only `rss`.
pub async fn get_diagnostics(Extension(state): Extension<Arc<WebState>>) -> Result<Json<Value>, ApiError> {
    use pnex_flow_core::runtime::os_info;
    let settings = &state.settings;
    if !settings.diagnostics_enabled() {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "diagnostics.disabled", "diagnostics are disabled"));
    }
    let mut modules = serde_json::Map::new();
    let engine = state.engine.read().await.clone();
    if let Some(registry) = state.registry.read().await.as_ref() {
        for (_, metas) in registry.node_sets() {
            modules.entry(metas[0].module.to_owned()).or_insert_with(|| json!(metas[0].version));
        }
    }
    let local = state.runtime_settings.local();
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v != "" && v != 0;
    let set = |key: &str| if local.get(key).is_some_and(truthy) { "SET" } else { "UNSET" };
    let or_unset = |key: &str| local.get(key).filter(|v| truthy(v)).cloned().unwrap_or_else(|| json!("UNSET"));
    // Only the module of each store: the other options can hold secrets.
    let mut context_storage = serde_json::Map::new();
    for (name, store) in local.get("contextStorage").and_then(Value::as_object).into_iter().flatten() {
        let module = match store.get("module") {
            Some(Value::String(m)) => m.clone(),
            Some(other) => other.to_string(),
            None => "undefined".to_owned(),
        };
        context_storage.insert(name.clone(), json!({"module": module}));
    }
    // The configuration of a library source can hold secrets.
    let mut editor_theme = or_unset("editorTheme");
    if let Some(sources) = editor_theme.pointer_mut("/library/sources").filter(|s| !s.is_null()) {
        *sources = libraries();
    }
    let now = chrono::Utc::now();
    let running = engine.as_ref().is_some_and(|e| e.is_running());
    let time_zone = std::env::var("TZ").ok().filter(|tz| !tz.is_empty()).or_else(|| {
        std::fs::read_link("/etc/localtime")
            .ok()
            .and_then(|p| p.to_string_lossy().split("zoneinfo/").nth(1).map(str::to_owned))
    });
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty() && v != "C" && v != "POSIX"))
        .map(|v| v.split('.').next().unwrap_or_default().replace('_', "-"));
    Ok(Json(json!({
        "report": "diagnostics",
        "scope": "basic",
        "time": {"utc": now.format("%a, %d %b %Y %H:%M:%S GMT").to_string(),
                 "local": chrono::Local::now().format("%-m/%-d/%Y, %-I:%M:%S %p").to_string()},
        "intl": {"locale": locale.unwrap_or_else(|| "en-US".to_owned()), "timeZone": time_zone},
        "nodejs": {
            "version": format!("pnex-flow v{}", env!("CARGO_PKG_VERSION")),
            "arch": os_info::arch(),
            "platform": os_info::platform(),
            "memoryUsage": {"rss": os_info::rss()},
        },
        "os": {
            "containerised": os_info::containerised(),
            "wsl": os_info::wsl(),
            "totalmem": os_info::totalmem(),
            "freemem": os_info::freemem(),
            "arch": os_info::arch(),
            "loadavg": os_info::loadavg(),
            "platform": os_info::platform(),
            "release": os_info::release(),
            "type": os_info::os_type(),
            "uptime": os_info::uptime(),
            "version": os_info::version(),
        },
        "runtime": {
            "version": env!("NODE_RED_VERSION"),
            "isStarted": engine.is_some(),
            "flows": {"state": if running { "start" } else { "stop" }, "started": running},
            "modules": modules,
            "settings": {
                "available": state.runtime_settings.available(),
                "apiMaxLength": or_unset("apiMaxLength"),
                "disableEditor": settings.disable_editor(),
                "contextStorage": context_storage,
                "debugMaxLength": or_unset("debugMaxLength"),
                "editorTheme": editor_theme,
                "flowFile": or_unset("flowFile"),
                "mqttReconnectTime": or_unset("mqttReconnectTime"),
                "serialReconnectTime": or_unset("serialReconnectTime"),
                "socketReconnectTime": or_unset("socketReconnectTime"),
                "socketTimeout": or_unset("socketTimeout"),
                "tcpMsgQueueSize": or_unset("tcpMsgQueueSize"),
                "inboundWebSocketTimeout": or_unset("inboundWebSocketTimeout"),
                "runtimeState": or_unset("runtimeState"),
                "adminAuth": set("adminAuth"),
                "httpAdminRoot": or_unset("httpAdminRoot"),
                "httpAdminCors": set("httpAdminCors"),
                "httpNodeAuth": set("httpNodeAuth"),
                "httpNodeRoot": or_unset("httpNodeRoot"),
                "httpNodeCors": set("httpNodeCors"),
                "httpStatic": set("httpStatic"),
                "httpStaticRoot": or_unset("httpStaticRoot"),
                "httpStaticCors": set("httpStaticCors"),
                "uiHost": set("uiHost"),
                "uiPort": set("uiPort"),
                "userDir": set("userDir"),
                "nodesDir": if local.get("nodesDir").and_then(Value::as_array).is_some_and(|d| !d.is_empty())
                    || local.get("nodesDir").and_then(Value::as_str).is_some_and(|d| !d.is_empty())
                { "SET" } else { "UNSET" },
            }
        }
    })))
}
