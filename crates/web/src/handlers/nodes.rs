//! The nodes routes of the admin API (upstream `editor-api/lib/admin/nodes.js` and
//! `runtime/lib/api/nodes.js`): the node sets of the registry, their editor configuration, their
//! message catalogs, their icons and their enabled state.
//!
//! The nodes of PNeX Flow are linked into the binary: a module cannot be installed or removed at
//! run time (`docs/architecture/palette.md`).

use std::collections::HashMap;
use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;

use axum::{
    Extension,
    extract::{Path, Query},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Json, Response},
};
use serde_json::{Value, json};

use pnex_flow_core::runtime::nodes::MetaNode;
use pnex_flow_core::runtime::registry::{NODE_STATES_FILE, RegistryHandle, localfilesystem};
use pnex_flow_core::web::StaticNodeLocale;

use crate::handlers::theme::mime_of;
use crate::handlers::{ApiError, WebState, is_lang, lang_from_headers};

async fn registry_of(state: &WebState) -> Result<RegistryHandle, ApiError> {
    state.registry.read().await.clone().ok_or_else(|| ApiError::bad_request("unexpected_error", "No node registry"))
}

/// Upstream `getNodeInfo`: the info of a node set, from the module list of the registry.
fn set_info(registry: &RegistryHandle, id: &str, metas: &[&'static MetaNode]) -> Value {
    if let Some(info) = registry.types().and_then(|t| t.get_node_info(id)) {
        return info;
    }
    let meta = metas[0];
    json!({
        "id": id,
        "name": meta.red_name,
        "types": metas.iter().map(|m| m.type_).collect::<Vec<_>>(),
        "enabled": registry.is_set_enabled(id),
        "local": meta.local,
        "user": meta.user,
        "module": meta.module,
        "version": meta.version,
    })
}

/// The info of a node set, or `None` for a node set that the registry does not have.
fn find_set(registry: &RegistryHandle, id: &str) -> Option<Value> {
    match registry.types() {
        Some(types) => types.get_node_info(id),
        None => registry
            .node_sets()
            .into_iter()
            .find(|(set, _)| *set == id)
            .map(|(id, metas)| set_info(registry, id, &metas)),
    }
}

/// The node sets of a module.
fn module_sets(registry: &RegistryHandle, module: &str) -> Vec<String> {
    match registry.types() {
        Some(types) => types
            .get_module_info(module)
            .and_then(|m| m.get("nodes").and_then(Value::as_array).cloned())
            .into_iter()
            .flatten()
            .filter_map(|n| n.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect(),
        None => registry
            .node_sets()
            .into_iter()
            .filter(|(_, m)| m[0].module == module)
            .map(|(id, _)| id.to_owned())
            .collect(),
    }
}

/// Upstream `getNodeList`: a node set with a type conflict is in the list, with its `err`.
fn node_list(registry: &RegistryHandle) -> Vec<Value> {
    match registry.types() {
        Some(types) => types.get_node_list(None),
        None => registry.node_sets().iter().map(|(id, metas)| set_info(registry, id, metas)).collect(),
    }
}

/// Upstream `getModuleInfo`, or `None` for a module the registry does not have.
fn module_info(registry: &RegistryHandle, module: &str) -> Option<Value> {
    if let Some(types) = registry.types() {
        return types.get_module_info(module);
    }
    let sets: Vec<_> = registry.node_sets().into_iter().filter(|(_, metas)| metas[0].module == module).collect();
    let meta = sets.first()?.1[0];
    Some(json!({
        "name": module,
        "version": meta.version,
        "local": meta.local,
        "user": meta.user,
        "nodes": sets.iter().map(|(id, metas)| set_info(registry, id, metas)).collect::<Vec<_>>(),
    }))
}

/// The editor HTML files of the nodes, with the node set each one defines: `nodes/core/<category>/
/// <NN-name>.html` is the set `node-red/<name>`, the files of a module directory are the module.
async fn node_html_files(static_dir: &StdPath, registry: &RegistryHandle) -> Vec<(String, PathBuf, Option<PathBuf>)> {
    let mut files = Vec::new();
    let nodes_dir = static_dir.join("nodes");
    let mut categories: Vec<PathBuf> = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(nodes_dir.join("core")).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.path().is_dir() {
                categories.push(entry.path());
            }
        }
    }
    categories.sort();
    for category in categories {
        let mut list = Vec::new();
        if let Ok(mut entries) = tokio::fs::read_dir(&category).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("html") {
                    list.push(path);
                }
            }
        }
        list.sort();
        for path in list {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            let name =
                stem.split_once('-').filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit())).map_or(stem, |(_, n)| n);
            // The help of a core node: `locales/<lang>/<category>/<file>.html`.
            let help = category.file_name().map(|c| PathBuf::from(c).join(path.file_name().unwrap_or_default()));
            files.push((format!("node-red/{name}"), path.clone(), help));
        }
    }
    if let Ok(mut entries) = tokio::fs::read_dir(&nodes_dir).await {
        let mut modules = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            // A directory of a module the registry has: not `core`, `locales` or `icons`.
            if path.is_dir() && name != "node-red" && registry.all().values().any(|m| m.module == name) {
                modules.push(path);
            }
        }
        modules.sort();
        for module_dir in modules {
            let module = module_dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
            let mut pending = vec![module_dir.clone()];
            while let Some(dir) = pending.pop() {
                let Ok(mut entries) = tokio::fs::read_dir(&dir).await else { continue };
                while let Ok(Some(entry)) = entries.next_entry().await {
                    let path = entry.path();
                    if path.is_dir() {
                        pending.push(path);
                    } else if path.extension().and_then(|e| e.to_str()) == Some("html") {
                        // The set of the file name (`70-cbor.html` is `<module>/cbor`), else the
                        // first set of the module.
                        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
                        let name = stem.split_once('-').map_or(stem, |(_, n)| n);
                        let sets = registry.node_sets();
                        let set = sets
                            .iter()
                            .find(|(id, _)| *id == format!("{module}/{name}"))
                            .or_else(|| sets.iter().find(|(_, metas)| metas[0].module == module))
                            .map_or_else(|| module.clone(), |(id, _)| (*id).to_owned());
                        files.push((set, path, None));
                    }
                }
            }
        }
    }
    files
}

/// Upstream `getNodeHelp`: the help in `lang`, its primary tag, then `en-US`.
async fn node_help(static_dir: &StdPath, help: &StdPath, lang: &str) -> Option<String> {
    let mut langs = vec![lang.to_owned()];
    if let Some((primary, _)) = lang.split_once('-') {
        langs.push(primary.to_owned());
    }
    langs.push("en-US".to_owned());
    for lang in langs {
        if let Ok(text) = tokio::fs::read_to_string(static_dir.join("locales").join(lang).join(help)).await {
            return Some(text);
        }
    }
    None
}

/// Upstream `getNodeConfigs` (`id: None`) and `getNodeConfig`: the editor HTML of the enabled node
/// sets, each after its `red-module` marker, with its help in `lang`.
async fn node_configs(state: &WebState, registry: &RegistryHandle, id: Option<&str>, lang: &str) -> String {
    let mut html = String::new();
    for (set, path, help) in node_html_files(&state.static_dir, registry).await {
        if id.is_some_and(|id| id != set) || !registry.is_set_enabled(&set) {
            continue;
        }
        let Ok(content) = tokio::fs::read_to_string(&path).await else { continue };
        html.push_str(&format!("<!-- --- [red-module:{set}] --- -->\n"));
        html.push_str(&content);
        if !content.ends_with('\n') {
            html.push('\n');
        }
        if let Some(help) = help
            && let Some(text) = node_help(&state.static_dir, &help, lang).await
        {
            html.push_str(&text);
            if !text.ends_with('\n') {
                html.push('\n');
            }
        }
    }
    // The generated editor definitions of the subflow modules (upstream `registerSubflow`).
    if let Some(types) = registry.types() {
        let generated = types.get_node_list(Some(&|n: &Value| n.get("config").is_some()));
        for info in generated {
            let set = info["id"].as_str().unwrap_or_default();
            if id.is_some_and(|id| id != set) || info["enabled"] == json!(false) || info.get("err").is_some() {
                continue;
            }
            if let Some(config) = types.get_node_config(set, Some(lang)) {
                html.push_str(&config);
                html.push('\n');
            }
        }
    }
    html
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) == Some("application/json")
}

/// `GET /nodes`: the node list (`Accept: application/json`), else the editor HTML of the nodes.
pub async fn get_nodes(Extension(state): Extension<Arc<WebState>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let registry = registry_of(&state).await?;
    if wants_json(&headers) {
        return Ok(Json(node_list(&registry)).into_response());
    }
    Ok(Html(node_configs(&state, &registry, None, &lang_from_headers(&headers)).await).into_response())
}

/// A path under `/nodes/` (upstream routes of `admin/index.js`).
#[derive(Debug, PartialEq)]
enum NodesPath {
    /// `/nodes/messages`
    Catalogs,
    /// `/nodes/<module>/<set>/messages`
    Catalog(String),
    /// `/nodes/<module>`
    Module(String),
    /// `/nodes/<module>/<set>`
    Set(String),
}

fn parse_nodes_path(path: &str) -> Option<NodesPath> {
    if path.starts_with("messages") {
        return Some(NodesPath::Catalogs);
    }
    let parts: Vec<&str> = path.split('/').collect();
    let module_len = if parts[0].starts_with('@') { 2 } else { 1 };
    if parts.len() < module_len || parts[..module_len].iter().any(|p| p.is_empty()) {
        return None;
    }
    let module = parts[..module_len].join("/");
    match &parts[module_len..] {
        [] => Some(NodesPath::Module(module)),
        [set] if !set.is_empty() => Some(NodesPath::Set(format!("{module}/{set}"))),
        [set, "messages"] if !set.is_empty() => Some(NodesPath::Catalog(format!("{module}/{set}"))),
        _ => None,
    }
}

/// The message catalog of a node set namespace (`<module>/<set>`): the locale file the module
/// registers, in `lang`, its primary tag, then `en-US`. Core nodes use the `node-red` catalog.
async fn set_catalog(state: &WebState, module: &str, lang: &str) -> Value {
    let mut langs = vec![lang.to_owned()];
    if let Some((primary, _)) = lang.split_once('-') {
        langs.push(primary.to_owned());
    }
    langs.push("en-US".to_owned());
    for provider in inventory::iter::<StaticNodeLocale> {
        if !provider.relative_path.starts_with(&format!("{module}/")) {
            continue;
        }
        for lang in &langs {
            let path = state.static_dir.join("locales").join(lang).join(provider.relative_path);
            if let Ok(text) = tokio::fs::read_to_string(path).await
                && let Ok(catalog) = serde_json::from_str::<Value>(&text)
            {
                return catalog;
            }
        }
    }
    json!({})
}

fn query_lang(params: &HashMap<String, String>) -> String {
    params.get("lng").filter(|l| is_lang(l)).cloned().unwrap_or_else(|| "en-US".to_owned())
}

/// `GET /nodes/...`: the catalogs, a module, a node set or the catalog of a node set.
pub async fn get_nodes_path(
    Extension(state): Extension<Arc<WebState>>,
    Path(path): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let registry = registry_of(&state).await?;
    match parse_nodes_path(&path).ok_or_else(|| ApiError::not_found("Not Found"))? {
        NodesPath::Catalogs => {
            let lang = query_lang(&params);
            let mut result = serde_json::Map::new();
            for (id, metas) in registry.node_sets() {
                if metas[0].module != "node-red" {
                    result.insert(id.to_owned(), set_catalog(&state, metas[0].module, &lang).await);
                }
            }
            Ok(Json(Value::Object(result)).into_response())
        }
        NodesPath::Catalog(id) => {
            let module = id.rsplit_once('/').map(|(m, _)| m).unwrap_or_default();
            let catalog =
                if module == "node-red" { json!({}) } else { set_catalog(&state, module, &query_lang(&params)).await };
            Ok(Json(catalog).into_response())
        }
        NodesPath::Module(module) => module_info(&registry, &module)
            .map(|i| Json(i).into_response())
            .ok_or_else(|| ApiError::not_found("Module not found")),
        NodesPath::Set(id) => {
            let Some(info) = find_set(&registry, &id) else {
                return Err(ApiError::not_found("Node not found"));
            };
            if wants_json(&headers) {
                return Ok(Json(info).into_response());
            }
            Ok(Html(node_configs(&state, &registry, Some(&id), &lang_from_headers(&headers)).await).into_response())
        }
    }
}

/// Upstream `putNode`: enable or disable a node set. A set whose types the flows use cannot be
/// disabled (`type_in_use`).
async fn put_set(state: &WebState, registry: &RegistryHandle, id: &str, enabled: bool) -> Result<(), ApiError> {
    if registry.is_set_enabled(id) == enabled {
        return Ok(());
    }
    if !enabled {
        let types: Vec<String> = match find_set(registry, id) {
            Some(info) => {
                info["types"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
            }
            None => Vec::new(),
        };
        let flows = match state.flows_file_path.read().await.as_ref() {
            Some(path) => {
                tokio::fs::read_to_string(path).await.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
            }
            None => None,
        };
        let in_use: Vec<String> = types
            .into_iter()
            .filter(|t| {
                flows.as_ref().and_then(Value::as_array).into_iter().flatten().any(|n| n.get("type") == Some(&json!(t)))
            })
            .collect();
        if !in_use.is_empty() {
            return Err(ApiError::bad_request("type_in_use", format!("Type in use: {}", in_use.join(", "))));
        }
    }
    registry.set_set_enabled(id, enabled).map_err(ApiError::from)?;
    if let Some(dir) = &state.user_dir {
        registry.save_node_states(&dir.join(NODE_STATES_FILE)).map_err(ApiError::from)?;
    }
    state
        .comms
        .send_to_topic(
            &format!("notification/node/{}", if enabled { "enabled" } else { "disabled" }),
            &json!({"id": id}),
        )
        .await;
    Ok(())
}

/// `PUT /nodes/<module>` and `PUT /nodes/<module>/<set>`: `{enabled}` enables or disables a
/// module or a node set.
pub async fn put_nodes_path(
    Extension(state): Extension<Arc<WebState>>,
    Path(path): Path<String>,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let target = parse_nodes_path(&path).ok_or_else(|| ApiError::not_found("Not Found"))?;
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(enabled) = body.get("enabled") else {
        return Err(ApiError::bad_request("invalid_request", "Invalid request"));
    };
    // `enabled` is truthy or falsy upstream.
    let enabled = !matches!(enabled, Value::Bool(false) | Value::Null) && enabled != &json!(0) && enabled != &json!("");
    let registry = registry_of(&state).await?;
    match target {
        NodesPath::Set(id) => {
            if find_set(&registry, &id).is_none() {
                // Upstream reports the `not_found` of `setNodeSetState` with a 400.
                return Err(ApiError::bad_request("not_found", "Node not found"));
            }
            put_set(&state, &registry, &id, enabled).await?;
            Ok(Json(find_set(&registry, &id).unwrap_or(Value::Null)).into_response())
        }
        NodesPath::Module(module) => {
            let sets = module_sets(&registry, &module);
            if sets.is_empty() {
                return Err(ApiError::bad_request("not_found", "Module not found"));
            }
            for id in sets {
                put_set(&state, &registry, &id, enabled).await?;
            }
            Ok(Json(module_info(&registry, &module).unwrap_or(Value::Null)).into_response())
        }
        _ => Err(ApiError::not_found("Not Found")),
    }
}

/// `DELETE /nodes/<module>` (upstream `removeModule`): a module that the registry does not have is
/// not found. The modules of PNeX Flow are linked into the binary, so none is a user module that
/// can be removed (upstream `unrecognised-module`).
pub async fn delete_nodes_path(
    Extension(state): Extension<Arc<WebState>>,
    Path(path): Path<String>,
) -> Result<StatusCode, ApiError> {
    let Some(NodesPath::Module(module)) = parse_nodes_path(&path) else {
        return Err(ApiError::not_found("Not Found"));
    };
    let registry = registry_of(&state).await?;
    if module_info(&registry, &module).is_none() {
        return Err(ApiError::not_found("Module not found"));
    }
    Err(ApiError::bad_request("unexpected_error", format!("Unrecognised module: {module}")))
}

/// `POST /nodes` (upstream `addModule`): installing a module needs npm and a Node.js module loader,
/// which PNeX Flow does not have (`docs/architecture/palette.md`).
pub async fn install_node_module(headers: axum::http::HeaderMap, body: axum::body::Bytes) -> ApiError {
    // Upstream `requireApiHeaderForMultipart`: a page of another site can send a multipart body
    // without a preflight request, but not with this header.
    let content_type = headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let upload = content_type.to_ascii_lowercase().starts_with("multipart/form-data");
    if upload && !headers.contains_key("node-red-api-version") {
        return ApiError::bad_request("invalid_request", "Missing Node-RED-API-Version header");
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if !upload && body.get("module").and_then(Value::as_str).is_none_or(str::is_empty) {
        return ApiError::bad_request("invalid_request", "Invalid request");
    }
    ApiError::bad_request("not_supported", "Installing palette modules is not supported by PNeX Flow")
}

/// `GET /icons` (upstream `getNodeIcons`): the icon files of each module. The icons of
/// `<userDir>/lib/icons` belong to the `node-red` module.
pub async fn get_icons(Extension(state): Extension<Arc<WebState>>) -> Json<Value> {
    let mut result = serde_json::Map::new();
    let icons_dir = state.static_dir.join("icons");
    let mut modules = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(&icons_dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.path().is_dir() {
                modules.push(entry.path());
            }
        }
    }
    modules.sort();
    for dir in modules {
        let mut icons = Vec::new();
        if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                if entry.path().is_file() {
                    icons.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        icons.sort();
        result.insert(dir.file_name().unwrap_or_default().to_string_lossy().into_owned(), json!(icons));
    }
    if let Some(user) = state.user_dir.as_deref().and_then(localfilesystem::user_icons) {
        let core = result.entry("node-red").or_insert_with(|| json!([]));
        if let (Some(list), Some(icons)) = (core.as_array_mut(), user["icons"].as_array()) {
            list.extend(icons.iter().cloned());
        }
    }
    Json(Value::Object(result))
}

/// Upstream `ui.icon` and `getNodeIconPath`: the icon of a module, else of the `node-red` module
/// (the static icons, then `<userDir>/lib/icons`), else the default node icon.
async fn icon_response(state: &WebState, module: &str, icon: &str) -> Response {
    let safe = !icon.contains('/') && !icon.contains('\\') && !icon.contains("..");
    let icons = state.static_dir.join("icons");
    let mut candidates: Vec<Option<PathBuf>> = Vec::new();
    if safe {
        candidates.push(super::safe_join(&icons, &format!("{module}/{icon}")));
        candidates.push(super::safe_join(&icons, &format!("node-red/{icon}")));
        candidates.push(state.user_dir.as_ref().map(|d| d.join("lib").join("icons").join(icon)));
    }
    for path in candidates.into_iter().flatten() {
        if let Ok(content) = tokio::fs::read(&path).await {
            return ([(header::CONTENT_TYPE, mime_of(&path))], content).into_response();
        }
    }
    let default = state.static_dir.join("red/images/icons/arrow-in.svg");
    match tokio::fs::read(&default).await {
        Ok(content) => ([(header::CONTENT_TYPE, "image/svg+xml".to_owned())], content).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `GET /icons/:module/:icon`
pub async fn get_icon_file(
    Extension(state): Extension<Arc<WebState>>,
    Path((module, icon)): Path<(String, String)>,
) -> Response {
    icon_response(&state, &module, &icon).await
}

/// `GET /icons/:scope/:module/:icon`
pub async fn get_scoped_icon_file(
    Extension(state): Extension<Arc<WebState>>,
    Path((scope, module, icon)): Path<(String, String, String)>,
) -> Response {
    icon_response(&state, &format!("{scope}/{module}"), &icon).await
}

/// `GET /resources/<module>/<path>` (upstream `ui.moduleResource`): a file of the `resources`
/// directory of a registered module. A path that leaves it is not found.
pub async fn get_module_resource(Extension(state): Extension<Arc<WebState>>, Path(path): Path<String>) -> Response {
    let parts: Vec<&str> = path.splitn(if path.starts_with('@') { 3 } else { 2 }, '/').collect();
    let (module, rest) = match parts.as_slice() {
        [scope, name, rest] if scope.starts_with('@') => (format!("{scope}/{name}"), *rest),
        [name, rest] if !name.starts_with('@') => ((*name).to_owned(), *rest),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let registered = match state.registry.read().await.as_ref() {
        Some(registry) => registry.all().values().any(|m| m.module == module),
        None => false,
    };
    let Some(file) = registered
        .then(|| super::safe_join(&state.static_dir.join("nodes").join(&module).join("resources"), rest))
        .flatten()
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::fs::read(&file).await {
        Ok(content) => ([(header::CONTENT_TYPE, mime_of(&file))], content).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `GET /udp-ports/:id`: the ports `udp in` nodes listen on (upstream `32-udp.js`).
pub async fn get_udp_ports() -> axum::Json<Vec<String>> {
    axum::Json(pnex_flow_core::runtime::nodes::network_nodes::udp_input_ports_in_use())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_paths_follow_the_upstream_routes() {
        assert_eq!(parse_nodes_path("messages"), Some(NodesPath::Catalogs));
        assert_eq!(parse_nodes_path("module"), Some(NodesPath::Module("module".into())));
        assert_eq!(parse_nodes_path("@scope/module"), Some(NodesPath::Module("@scope/module".into())));
        assert_eq!(parse_nodes_path("module/set"), Some(NodesPath::Set("module/set".into())));
        assert_eq!(parse_nodes_path("@scope/module/set"), Some(NodesPath::Set("@scope/module/set".into())));
        assert_eq!(parse_nodes_path("module/set/messages"), Some(NodesPath::Catalog("module/set".into())));
        assert_eq!(
            parse_nodes_path("@scope/module/set/messages"),
            Some(NodesPath::Catalog("@scope/module/set".into()))
        );
        assert_eq!(parse_nodes_path("a/b/c/d"), None);
    }
}
