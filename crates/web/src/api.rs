use std::sync::Arc;

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, Method, StatusCode, Uri},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::Value;
use tower::ServiceExt;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

use crate::auth;
use crate::handlers::library::*;
use crate::handlers::theme::{get_editor_index, get_theme, get_theme_file};
use crate::handlers::web_state::WebState;
use crate::handlers::*;
use crate::health::*;
use crate::red_settings::RedSettings;
use pnex_flow_core::web::basic_auth::BasicAuth;

/// The admin API (upstream `editor-api/lib/admin/index.js`).
fn create_admin_routes(settings: &RedSettings) -> Router {
    let mut flows_state = get(get_flows_state);
    if settings.runtime_state_enabled() {
        flows_state = flows_state.post(post_flows_state);
    }
    Router::new()
        .route("/flows", get(get_flows).post(post_flows))
        .route("/flows/state", flows_state)
        .route("/flow/{id}", get(get_flow).put(put_flow).delete(delete_flow))
        .route("/flow", post(post_flow))
        .route("/nodes", get(get_nodes).post(install_node_module))
        .route("/nodes/{*path}", get(get_nodes_path).put(put_nodes_path).delete(delete_nodes_path))
        .route("/context/global", get(get_global_context))
        .route("/context/global/", get(get_global_context))
        .route("/context/global/{*key}", get(get_global_context_key).delete(delete_global_context_key))
        .route("/context/{scope}/{id}", get(get_scoped_context))
        .route("/context/{scope}/{id}/", get(get_scoped_context))
        .route("/context/{scope}/{id}/{*key}", get(get_scoped_context_key).delete(delete_scoped_context_key))
        .route("/settings", get(get_settings))
        .route("/plugins", get(get_plugins))
        .route("/plugins/messages", get(get_plugin_messages))
        .route("/diagnostics", get(get_diagnostics))
        // `udp in` editor helper
        .route("/udp-ports/{id}", get(get_udp_ports))
        // Debug node resources (upstream `RED.httpAdmin` routes of the debug node)
        .route("/debug/view/view.html", get(serve_debug_view_html))
        .route("/debug/view/{resource}", get(serve_debug_view_resource))
        .route("/debug.js", get(serve_debug_js))
        .route("/debug-utils.js", get(serve_debug_utils_js))
        .route("/core/{resource_path}", get(serve_core_lib_resource))
        .nest("/api", Router::new().route("/health", get(health_check)).route("/info", get(api_info)))
}

/// The editor (upstream `editor-api/lib/editor/index.js`): absent when `disableEditor` is set.
fn create_editor_routes(state: &WebState) -> Router {
    // The App (`ui/`): the fallback serves `/app/` and its files, these the pages that the App
    // routes itself. Not all of `/app/*`: an `http in` node can use such a path.
    let root = state.settings.admin_root().unwrap_or_else(|| "/".to_owned());
    let app = if root == "/" {
        let page = ServeFile::new(state.static_dir.join("app/index.html"));
        Router::new()
            .route_service("/app/nodes", page.clone())
            .route_service("/app/executions", page.clone())
            .route_service("/app/editor", page)
    } else {
        let files = ServeDir::new(&state.static_dir);
        let location = format!("{root}app/");
        let serve = get(move |request: Request| serve_app_under(root, files, request));
        Router::new()
            .route("/app", get(move || async move { axum::response::Redirect::permanent(&location) }))
            .route("/app/", serve.clone())
            .route("/app/nodes", serve.clone())
            .route("/app/executions", serve.clone())
            .route("/app/editor", serve.clone())
            .route("/app/assets/{file}", serve)
    };
    Router::new()
        .merge(app)
        .route("/", get(get_editor_index))
        .route("/index.html", get(get_editor_index))
        .route("/icons", get(get_icons))
        .route("/icons/{module}/{icon}", get(get_icon_file))
        .route("/icons/{scope}/{module}/{icon}", get(get_scoped_icon_file))
        .route("/resources/{*path}", get(get_module_resource))
        .route("/theme", get(get_theme))
        .route("/theme/{*path}", get(get_theme_file))
        .route("/locales/{*namespace}", get(get_locale))
        .route("/library/{library}/{lib_type}", get(get_library_entry_root))
        .route("/library/{library}/{lib_type}/", get(get_library_entry_root).post(post_library_entry_root))
        .route("/library/{library}/{lib_type}/{*path}", get(get_library_entry).post(post_library_entry))
        .route("/credentials/{type}/{id}", get(get_node_credentials))
        .route("/settings/user", get(get_user_settings).post(update_user_settings))
        .merge(crate::handlers::projects::ssh_key_routes())
        .merge(crate::handlers::projects::routes())
        .route("/red/about", get(get_about))
        .route("/comms", get(websocket_handler))
        .fallback_service(ServeDir::new(&state.static_dir))
}

/// A file of the App under a `httpAdminRoot` that is not `/`. The build of the App has `/app/` in its
/// page and in its JavaScript, so the root goes in front of it. The App reads its root in the page.
async fn serve_app_under(root: String, files: ServeDir, mut request: Request) -> Response {
    let is_script = request.uri().path().ends_with(".js");
    let is_page = !request.uri().path().starts_with("/app/assets/");
    if is_page {
        *request.uri_mut() = Uri::from_static("/app/index.html");
    }
    let Ok(response) = files.oneshot(request).await;
    if response.status() != StatusCode::OK || !(is_page || is_script) {
        return response.into_response();
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = axum::body::to_bytes(axum::body::Body::new(body), usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut text = String::from_utf8_lossy(&body).into_owned();
    if is_page {
        let root = crate::handlers::theme::escape_html(&root);
        let meta = format!("<head><meta name=\"pnex-admin-root\" content=\"{}\">", root.trim_end_matches('/'));
        text = text.replace("\"/app/", &format!("\"{root}app/")).replacen("<head>", &meta, 1);
    } else {
        let quoted = Value::from(format!("{root}app/")).to_string();
        text = text.replace("\"/app/", quoted.trim_end_matches('"'));
    }
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    // The text also depends on the settings.
    parts.headers.remove(axum::http::header::LAST_MODIFIED);
    (parts, text).into_response()
}

/// The CORS layer of `httpAdminCors` (upstream `cors(settings.httpAdminCors)`).
fn cors_layer(cors: &Value) -> CorsLayer {
    let mut layer = CorsLayer::new();
    layer = match cors.get("origin") {
        Some(Value::String(o)) if o == "*" => layer.allow_origin(tower_http::cors::Any),
        Some(Value::String(o)) => match HeaderValue::from_str(o) {
            Ok(o) => layer.allow_origin(o),
            Err(_) => layer,
        },
        Some(Value::Array(list)) => layer.allow_origin(AllowOrigin::list(
            list.iter().filter_map(Value::as_str).filter_map(|o| HeaderValue::from_str(o).ok()),
        )),
        // `false` disables CORS.
        Some(Value::Bool(false)) => layer,
        // `true` reflects the request origin.
        Some(Value::Bool(true)) => layer.allow_origin(AllowOrigin::mirror_request()),
        _ => layer.allow_origin(tower_http::cors::Any),
    };
    let methods = match cors.get("methods") {
        Some(Value::String(m)) => m.split(',').filter_map(|m| m.trim().parse::<Method>().ok()).collect(),
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).filter_map(|m| m.parse().ok()).collect(),
        _ => vec![Method::GET, Method::HEAD, Method::PUT, Method::PATCH, Method::POST, Method::DELETE],
    };
    layer.allow_methods(methods).allow_headers(tower_http::cors::AllowHeaders::mirror_request())
}

/// Upstream `bodyParser.json({limit: apiMaxLength})`: a larger body fails with `request entity
/// too large`, through `apiUtil.errorHandler`.
async fn body_limit(limit: usize, request: Request, next: Next) -> Response {
    let length = request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if length.is_some_and(|l| l > limit) {
        log::error!("request entity too large");
        log::info!("[audit] api.error error=unexpected_error message=Error: request entity too large");
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"error": "unexpected_error", "message": "Error: request entity too large"})),
        )
            .into_response();
    }
    next.run(request).await
}

/// Upstream `requireHttps` of `editor/index.js`: a request that is not secure is redirected to
/// `https://`. Behind a proxy, `X-Forwarded-Proto` tells the protocol (express `trust proxy`).
async fn require_https(tls: bool, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let forwarded = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok());
    if tls || forwarded.and_then(|p| p.split(',').next()).map(str::trim) == Some("https") {
        return next.run(request).await;
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(axum::http::header::HOST))
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.split(',').next())
        .unwrap_or_default()
        .trim();
    // `req.hostname`: the host without its port.
    let hostname = match host.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or_default()),
        None => host.split(':').next().unwrap_or_default().to_owned(),
    };
    let original = request
        .extensions()
        .get::<axum::extract::OriginalUri>()
        .map(|u| u.0.to_string())
        .unwrap_or_else(|| request.uri().to_string());
    // Express `res.redirect`: 302.
    (StatusCode::FOUND, [(axum::http::header::LOCATION, format!("https://{hostname}{original}"))]).into_response()
}

/// Create the complete router: the admin API, the editor and the dynamic routes of the nodes,
/// under `httpAdminRoot`.
pub fn create_all_routes(web_state: &WebState) -> Router {
    let settings = &web_state.settings;
    let Some(root) = settings.admin_root() else {
        return Router::new();
    };
    let mut admin = Router::new().merge(create_admin_routes(settings));
    if !settings.disable_editor() {
        admin = admin.merge(create_editor_routes(web_state));
        if settings.get("requireHttps") == Some(&Value::Bool(true)) {
            let tls = settings.get("https").is_some_and(|h| h.is_object());
            admin = admin.layer(axum::middleware::from_fn(move |request: Request, next: Next| {
                require_https(tls, request, next)
            }));
        }
    }
    admin = web_state.register_web_routes(admin);
    // The authentication routes come before the editor (and its `requireHttps`) upstream.
    let mut auth_routes = Router::new().route("/auth/login", get(auth::login)).route("/auth/token", post(auth::token));
    if web_state.auth.is_some() {
        auth_routes = auth_routes.route("/auth/revoke", post(auth::revoke));
    }
    admin = admin.merge(auth_routes);
    admin = admin.route_layer(axum::middleware::from_fn(auth::needs_permission));
    let limit = settings.api_max_length();
    admin = admin
        .layer(axum::extract::DefaultBodyLimit::max(limit))
        .layer(axum::middleware::from_fn(move |request: Request, next: Next| body_limit(limit, request, next)));
    if let Some(cors) = settings.get("httpAdminCors").filter(|c| c.is_object()) {
        admin = admin.layer(cors_layer(cors));
    }
    // Upstream `httpAdminAuth` (deprecated) or `httpAuth`: basic authentication of the admin
    // routes. The websocket upgrade of `/comms` does not pass through it upstream.
    if let Ok(Some(basic)) = BasicAuth::from_settings(&settings.0, "httpAdminAuth", Some("httpAuth")) {
        let basic = Arc::new(basic);
        admin = admin.layer(axum::middleware::from_fn(move |request: Request, next: Next| {
            let basic = basic.clone();
            async move {
                if request.uri().path() == "/comms" {
                    return next.run(request).await;
                }
                auth::basic_auth(basic, request, next).await
            }
        }));
    }
    if root == "/" {
        return admin;
    }
    // A root such as `/red/`: strip it, so the admin routes stay the same.
    let prefix = Arc::<str>::from(root.trim_end_matches('/'));
    Router::new().fallback(move |mut request: Request| {
        let admin = admin.clone();
        let prefix = prefix.clone();
        async move {
            let path = request.uri().path();
            let Some(rest) = path.strip_prefix(&*prefix).filter(|r| r.is_empty() || r.starts_with('/')) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let rest = if rest.is_empty() { "/" } else { rest };
            let path_and_query = match request.uri().query() {
                Some(query) => format!("{rest}?{query}"),
                None => rest.to_owned(),
            };
            let original = request.uri().clone();
            request.extensions_mut().insert(axum::extract::OriginalUri(original));
            *request.uri_mut() = path_and_query.parse::<Uri>().unwrap_or_default();
            match admin.oneshot(request).await {
                Ok(response) => response,
                Err(never) => match never {},
            }
        }
    })
}

/// Upstream `httpStatic`: the directories of static files, each under its root
/// (`httpStaticRoot` joined with the `root` of the entry), with `httpStaticAuth` and
/// `httpStaticCors` or the `cors` of the entry. A JavaScript `middleware` and the `options` of
/// `express.static` are refused.
pub fn static_routes(settings: &RedSettings) -> pnex_flow_core::Result<Vec<Router>> {
    let entries = match settings.get("httpStatic") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => return Ok(Vec::new()),
        Some(Value::String(s)) if s.is_empty() => return Ok(Vec::new()),
        Some(Value::Array(list)) => list.clone(),
        Some(entry) => vec![entry.clone()],
    };
    let static_root = crate::red_settings::format_root(
        settings.get("httpStaticRoot").and_then(Value::as_str).filter(|r| !r.is_empty()).unwrap_or("/"),
    );
    let basic = BasicAuth::from_settings(&settings.0, "httpStaticAuth", None)?.map(Arc::new);
    let mut seen = std::collections::HashSet::new();
    let mut routers = Vec::new();
    for entry in entries {
        let (path, sub_root) = match &entry {
            Value::String(path) => (path.clone(), String::new()),
            Value::Object(sp) => match sp.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                Some(path) => {
                    for key in ["middleware", "options"] {
                        if sp.contains_key(key) {
                            return Err(pnex_flow_core::PnexFlowError::NotSupported(format!(
                                "`web.httpStatic.{key}` is a JavaScript middleware or `express.static` option"
                            ))
                            .into());
                        }
                    }
                    (path.to_owned(), sp.get("root").and_then(Value::as_str).unwrap_or_default().to_owned())
                }
                None => continue,
            },
            _ => continue,
        };
        let sub_root = crate::red_settings::format_root(if sub_root.is_empty() { "/" } else { &sub_root });
        let root = crate::red_settings::format_root(&format!("{}{}", static_root.trim_end_matches('/'), sub_root));
        if !seen.insert((path.clone(), root.clone())) {
            continue;
        }
        let mut files = Router::new().fallback_service(ServeDir::new(&path));
        if let Some(basic) = basic.clone() {
            files = files.layer(axum::middleware::from_fn(move |request: Request, next: Next| {
                auth::basic_auth(basic.clone(), request, next)
            }));
        }
        if let Some(cors) = entry.get("cors").or(settings.get("httpStaticCors")).filter(|c| c.is_object()) {
            files = files.layer(cors_layer(cors));
        }
        routers.push(if root == "/" { files } else { Router::new().nest_service(root.trim_end_matches('/'), files) });
    }
    Ok(routers)
}

/// The admin router, the node app and the static routers in order, as express mounts them on one
/// app: a router that does not take the request (`404`, or `405` of a path without this method)
/// passes it on. The websocket upgrades of the listener paths come first (upstream `upgrade` event
/// of the server). The body goes to the admin router, and to the node app when it answers.
pub fn mount_all(
    admin: Router,
    node: Option<pnex_flow_core::runtime::http_node::HttpNodeApp>,
    statics: Vec<Router>,
    state: Arc<WebState>,
) -> Router {
    let statics = Arc::new(statics);
    let limit = state.settings.api_max_length();
    Router::new().fallback(move |request: Request| {
        let (admin, node, statics, state) = (admin.clone(), node.clone(), statics.clone(), state.clone());
        async move {
            let engine = state.engine.read().await.clone();
            let engine = engine.as_deref();
            let mut request = request;
            if let (Some(node), Some(engine)) = (&node, engine) {
                request = match pnex_flow_core::runtime::http_node::websocket_upgrade(node, engine, request).await {
                    Ok(response) => return response,
                    Err(request) => request,
                };
            }
            let (parts, body) = request.into_parts();
            if let Some(node) = node.as_ref().filter(|n| n.is_route_preflight(engine, &parts)) {
                let request = Request::from_parts(parts, body);
                return node.handle(engine, request).await.unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response());
            }
            let get = matches!(parts.method, Method::GET | Method::HEAD);
            let node_answers = node.as_ref().is_some_and(|n| n.answers(engine, &parts.method, parts.uri.path()));
            let (admin_body, node_body) = if !get && node_answers {
                // shortcut: the node app needs the body after the admin router, so a body for a
                // node route is read at once, with `apiMaxLength` as its limit.
                match axum::body::to_bytes(body, limit).await {
                    Ok(bytes) => (axum::body::Body::from(bytes.clone()), axum::body::Body::from(bytes)),
                    Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
                }
            } else {
                (body, axum::body::Body::empty())
            };
            let response = match admin.oneshot(Request::from_parts(parts.clone(), admin_body)).await {
                Ok(response) => response,
                Err(never) => match never {},
            };
            if !matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) {
                return response;
            }
            if let Some(node) = &node
                && let Ok(answer) = node.handle(engine, Request::from_parts(parts.clone(), node_body)).await
            {
                return answer;
            }
            // `express.static` serves only GET and HEAD.
            if get {
                for router in statics.iter() {
                    let answer = match router
                        .clone()
                        .oneshot(Request::from_parts(parts.clone(), axum::body::Body::empty()))
                        .await
                    {
                        Ok(answer) => answer,
                        Err(never) => match never {},
                    };
                    if answer.status() != StatusCode::NOT_FOUND {
                        return answer;
                    }
                }
            }
            response
        }
    })
}
