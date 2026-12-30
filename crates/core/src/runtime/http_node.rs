//! The node routes: upstream `RED.httpNode`, the express app of the `http in` nodes and of the
//! websocket listeners, mounted at `httpNodeRoot` on the server of the editor (`node-red/red.js`).
//!
//! The engine holds the routes ([`HttpNodeRoutes`]). A server gives each request to
//! [`HttpNodeApp::handle`]: `pnex-flow-web` does it after the admin API, as upstream mounts
//! `httpAdmin` before `httpNode`. An embedder without `pnex-flow-web` opts in to a server of the
//! node routes alone with [`HttpNodeApp::serve`].

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::PnexFlowError;
use crate::runtime::engine::Engine;
use crate::web::basic_auth::{BasicAuth, CHALLENGE};

/// A request that a node route matched.
pub struct NodeRequest {
    pub request: Request,
    /// The named parameters of the route (`:name`), and `0` for a `*`.
    pub params: Vec<(String, String)>,
    /// Upstream `req.baseUrl`: `httpNodeRoot` without its trailing `/`.
    pub base_url: String,
    /// The path of the request below `httpNodeRoot` (upstream `req.path`), not decoded.
    pub path: String,
}

/// A request extension that a server adds when the connection uses TLS (upstream `req.secure`).
#[derive(Debug, Clone, Copy)]
pub struct SecureConnection;

/// The handler of a node route.
pub type NodeRouteHandler = Arc<dyn Fn(NodeRequest) -> BoxFuture<'static, Response> + Send + Sync>;

/// Upstream `formatRoot`: a root with a leading and a trailing `/`.
pub fn format_root(root: &str) -> String {
    let mut root = root.to_owned();
    if !root.starts_with('/') {
        root.insert(0, '/');
    }
    if !root.ends_with('/') {
        root.push('/');
    }
    root
}

/// A size such as `5mb` or `100kb` (the `bytes` package that body-parser uses).
pub fn parse_bytes(text: &str) -> Option<usize> {
    let text = text.trim().to_ascii_lowercase();
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let factor = match unit.trim() {
        "" | "b" => 1.0,
        "kb" => 1024.0,
        "mb" => 1024.0 * 1024.0,
        "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((number * factor) as usize)
}

/// `apiMaxLength` of the `[web]` table in bytes (default `5mb`).
pub fn api_max_length(web: &Value) -> usize {
    match web.get("apiMaxLength") {
        Some(Value::Number(n)) => n.as_u64().map(|n| n as usize),
        Some(Value::String(s)) => parse_bytes(s),
        _ => None,
    }
    .unwrap_or(5 * 1024 * 1024)
}

/// Upstream `httpNodeRoot || httpRoot || "/"`, formatted: `None` when it is `false`.
pub fn node_root(web: &Value) -> Option<String> {
    match web.get("httpNodeRoot") {
        Some(Value::Bool(false)) => None,
        Some(Value::String(root)) if !root.is_empty() => Some(format_root(root)),
        _ => match web.get("httpRoot") {
            Some(Value::String(root)) if !root.is_empty() => Some(format_root(root)),
            _ => Some("/".to_owned()),
        },
    }
}

/// The `[web]` table of a configuration, or an empty object.
pub fn web_settings(cfg: Option<&config::Config>) -> crate::Result<Value> {
    match cfg.map(|c| c.get::<Value>("web")) {
        Some(Ok(value @ Value::Object(_))) => Ok(value),
        None | Some(Ok(_)) | Some(Err(config::ConfigError::NotFound(_))) => Ok(Value::Object(Default::default())),
        Some(Err(e)) => Err(e.into()),
    }
}

/// One segment of an express 4 route path (`path-to-regexp` 0.1).
#[derive(Debug, Clone, PartialEq)]
enum Segment {
    Literal(String),
    Param { name: String, optional: bool },
    Star,
}

/// An express 4 route path: case-insensitive, an optional trailing `/`.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePattern {
    segments: Vec<Segment>,
}

impl RoutePattern {
    /// `:name`, `:name?` and `*` segments. A regular expression in the path is refused.
    pub fn parse(url: &str) -> crate::Result<Self> {
        if url.contains(['(', ')']) {
            return Err(PnexFlowError::NotSupported(format!(
                "`http in` URL '{url}': a regular expression in a route path is not supported"
            ))
            .into());
        }
        let mut segments = Vec::new();
        for part in url.trim_start_matches('/').split('/') {
            if part == "*" {
                segments.push(Segment::Star);
            } else if let Some(name) = part.strip_prefix(':') {
                let (name, optional) = match name.strip_suffix('?') {
                    Some(name) => (name, true),
                    None => (name, false),
                };
                if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Err(PnexFlowError::NotSupported(format!(
                        "`http in` URL '{url}': the parameter ':{name}' is not supported"
                    ))
                    .into());
                }
                segments.push(Segment::Param { name: name.to_owned(), optional });
            } else if part.contains('*') || part.contains(':') {
                return Err(PnexFlowError::NotSupported(format!(
                    "`http in` URL '{url}': a parameter or a '*' inside a path segment is not supported"
                ))
                .into());
            } else {
                segments.push(Segment::Literal(part.to_owned()));
            }
        }
        // `/a/` and `/a` are the same route (not strict).
        if segments.len() > 1 && segments.last() == Some(&Segment::Literal(String::new())) {
            segments.pop();
        }
        Ok(Self { segments })
    }

    /// The parameters when `path` (below the root, with a leading `/`) matches.
    pub fn matches(&self, path: &str) -> Option<Vec<(String, String)>> {
        let path = path.strip_prefix('/').unwrap_or(path);
        let path = if path.len() > 1 { path.strip_suffix('/').unwrap_or(path) } else { path };
        let parts: Vec<&str> = path.split('/').collect();
        let mut params = Vec::new();
        Self::match_from(&self.segments, &parts, &mut params).then_some(params)
    }

    fn match_from(segments: &[Segment], parts: &[&str], params: &mut Vec<(String, String)>) -> bool {
        let Some((first, rest)) = segments.split_first() else {
            return parts.is_empty();
        };
        match first {
            Segment::Literal(text) => {
                parts.first().is_some_and(|p| p.eq_ignore_ascii_case(text))
                    && Self::match_from(rest, &parts[1..], params)
            }
            Segment::Param { name, optional } => {
                if let Some(part) = parts.first().filter(|p| !p.is_empty()) {
                    let mark = params.len();
                    params.push((name.clone(), decode(part)));
                    if Self::match_from(rest, &parts[1..], params) {
                        return true;
                    }
                    params.truncate(mark);
                }
                *optional && Self::match_from(rest, parts, params)
            }
            Segment::Star => {
                // `*` is `(.*)`: it can take several segments.
                for end in (0..=parts.len()).rev() {
                    let mark = params.len();
                    params.push(("0".to_owned(), decode(&parts[..end].join("/"))));
                    if Self::match_from(rest, &parts[end..], params) {
                        return true;
                    }
                    params.truncate(mark);
                }
                false
            }
        }
    }
}

/// `decodeURIComponent`, or the text as it is when it is not valid.
fn decode(text: &str) -> String {
    urlencoding_decode(text).unwrap_or_else(|| text.to_owned())
}

fn urlencoding_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

struct Route {
    key: u64,
    method: Method,
    pattern: RoutePattern,
    handler: NodeRouteHandler,
}

/// The node routes of an engine. A route lives as long as its [`NodeRouteGuard`].
#[derive(Default)]
pub struct HttpNodeRoutes {
    routes: std::sync::RwLock<Vec<Route>>,
    next: AtomicU64,
}

/// Removes its route when dropped (upstream removes the route on `close`).
pub struct NodeRouteGuard {
    routes: std::sync::Weak<HttpNodeRoutes>,
    key: u64,
}

impl Drop for NodeRouteGuard {
    fn drop(&mut self) {
        if let Some(routes) = self.routes.upgrade() {
            routes.routes.write().expect("node routes lock").retain(|r| r.key != self.key);
        }
    }
}

impl HttpNodeRoutes {
    /// Add a route. As with express, the first route that matches a request handles it.
    pub fn add(self: &Arc<Self>, method: Method, pattern: RoutePattern, handler: NodeRouteHandler) -> NodeRouteGuard {
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        self.routes.write().expect("node routes lock").push(Route { key, method, pattern, handler });
        NodeRouteGuard { routes: Arc::downgrade(self), key }
    }

    /// The handler and the parameters of the route for `method` and `path` (below the root). A
    /// `GET` route answers `HEAD` too, as in express.
    pub fn find(&self, method: &Method, path: &str) -> Option<(NodeRouteHandler, Vec<(String, String)>)> {
        let routes = self.routes.read().expect("node routes lock");
        routes.iter().find_map(|route| {
            let method_ok = route.method == method || (route.method == Method::GET && method == Method::HEAD);
            if !method_ok {
                return None;
            }
            route.pattern.matches(path).map(|params| (route.handler.clone(), params))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.routes.read().expect("node routes lock").is_empty()
    }
}

/// The node routes behind `httpNodeRoot`, with `httpNodeAuth` and `httpNodeCors`.
#[derive(Clone)]
pub struct HttpNodeApp {
    root: String,
    auth: Option<Arc<BasicAuth>>,
    cors: Option<Arc<Value>>,
}

impl HttpNodeApp {
    /// The node app of the `[web]` settings: `None` when `httpNodeRoot` is `false`. A JavaScript
    /// `httpNodeMiddleware` is refused.
    pub fn from_settings(web: &Value) -> crate::Result<Option<Self>> {
        let Some(root) = node_root(web) else {
            return Ok(None);
        };
        match web.get("httpNodeMiddleware") {
            None | Some(Value::Null) => {}
            Some(_) => {
                return Err(PnexFlowError::NotSupported(
                    "`web.httpNodeMiddleware`: an express middleware function needs JavaScript".into(),
                )
                .into());
            }
        }
        let auth = BasicAuth::from_settings(web, "httpNodeAuth", Some("httpAuth"))?.map(Arc::new);
        let cors = web.get("httpNodeCors").filter(|c| c.is_object() || c.as_bool() == Some(true)).cloned();
        Ok(Some(Self { root, auth, cors: cors.map(Arc::new) }))
    }

    /// The node app of a configuration (its `[web]` table).
    pub fn from_config(cfg: Option<&config::Config>) -> crate::Result<Option<Self>> {
        Self::from_settings(&web_settings(cfg)?)
    }

    /// `httpNodeRoot`, with its trailing `/`.
    pub fn root(&self) -> &str {
        &self.root
    }

    /// The path below the root, with a leading `/`, when `path` is under the root.
    pub fn relative_path<'a>(&self, path: &'a str) -> Option<std::borrow::Cow<'a, str>> {
        if self.root == "/" {
            return Some(path.into());
        }
        let base = self.root.trim_end_matches('/');
        let rest = path.strip_prefix(base)?;
        if rest.is_empty() {
            Some("/".into())
        } else if rest.starts_with('/') {
            Some(rest.into())
        } else {
            None
        }
    }

    /// Whether the app answers this request itself (it does not pass it on): the authentication
    /// refuses it, it is a CORS preflight, or a route matches.
    pub fn answers(&self, engine: Option<&Engine>, method: &Method, path: &str) -> bool {
        let Some(path) = self.relative_path(path) else {
            return false;
        };
        (self.auth.is_some() && method != Method::OPTIONS)
            || (self.cors.is_some() && method == Method::OPTIONS)
            || engine.is_some_and(|e| e.http_node_routes().find(method, &path).is_some())
    }

    /// Whether this is the CORS preflight of a node route. `httpNodeCors` answers it, also when the
    /// admin router has the same root and `httpAdminCors` (node-red#5356).
    pub fn is_route_preflight(&self, engine: Option<&Engine>, request: &axum::http::request::Parts) -> bool {
        let asked = request.headers.get(header::ACCESS_CONTROL_REQUEST_METHOD);
        let asked = asked.and_then(|m| Method::from_bytes(m.as_bytes()).ok());
        let (Some(asked), Some(path)) = (asked, self.relative_path(request.uri.path())) else {
            return false;
        };
        self.cors.is_some()
            && request.method == Method::OPTIONS
            && engine.is_some_and(|e| e.http_node_routes().find(&asked, &path).is_some())
    }

    /// Upstream `app.use(httpNodeRoot, basicAuth)` then `app.use(httpNodeRoot, httpNode)`. The
    /// request comes back as `Err` when the app passes it on (express `next()`).
    #[allow(clippy::result_large_err)] // `Err` gives the request back (express `next()`).
    pub async fn handle(&self, engine: Option<&Engine>, request: Request) -> Result<Response, Request> {
        let Some(path) = self.relative_path(request.uri().path()).map(|p| p.into_owned()) else {
            return Err(request);
        };
        if let Some(auth) = self.auth.clone()
            && request.method() != Method::OPTIONS
        {
            let header = request.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).map(str::to_owned);
            // bcrypt is slow on purpose: keep it off the async workers.
            let passed = tokio::task::spawn_blocking(move || auth.check(header.as_deref())).await.unwrap_or(false);
            if !passed {
                let mut response = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
                response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(CHALLENGE));
                return Ok(response);
            }
        }
        if let Some(cors) = &self.cors
            && request.method() == Method::OPTIONS
        {
            // Upstream `RED.httpNode.options("*", cors(httpNodeCors))`.
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::NO_CONTENT;
            response.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
            cors_headers(cors, request.headers(), response.headers_mut(), true);
            return Ok(response);
        }
        let found = engine.and_then(|e| e.http_node_routes().find(request.method(), &path));
        let Some((handler, params)) = found else {
            return Err(request);
        };
        let request_headers = self.cors.as_ref().map(|_| request.headers().clone());
        let base_url = self.root.trim_end_matches('/').to_owned();
        let mut response = handler(NodeRequest { request, params, base_url, path }).await;
        if let (Some(cors), Some(request_headers)) = (&self.cors, request_headers) {
            cors_headers(cors, &request_headers, response.headers_mut(), false);
        }
        Ok(response)
    }

    /// An axum router of the node routes alone, for the engine in `engine`. A request that no
    /// route takes gets `404`.
    pub fn router(self, engine: Arc<tokio::sync::RwLock<Engine>>) -> axum::Router {
        axum::Router::new().fallback(move |request: Request| {
            let (app, engine) = (self.clone(), engine.clone());
            async move {
                let engine = engine.read().await.clone();
                let request = match websocket_upgrade(&app, &engine, request).await {
                    Ok(response) => return response,
                    Err(request) => request,
                };
                match app.handle(Some(&engine), request).await {
                    Ok(response) => response,
                    Err(request) => not_found(&request),
                }
            }
        })
    }

    /// A server of the node routes alone, for an embedder without `pnex-flow-web` (opt-in):
    /// plain HTTP on `listener` until `cancel`. The binary uses the server of `pnex-flow-web`.
    pub async fn serve(
        self,
        listener: tokio::net::TcpListener,
        engine: Arc<tokio::sync::RwLock<Engine>>,
        cancel: CancellationToken,
    ) -> crate::Result<()> {
        let service = self.router(engine).into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(listener, service).with_graceful_shutdown(cancel.cancelled_owned()).await?;
        Ok(())
    }
}

/// The express answer to a request that no route takes.
pub fn not_found(request: &Request) -> Response {
    let text = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Error</title>\n</head>\n<body>\n<pre>Cannot {} {}</pre>\n</body>\n</html>\n",
        request.method(),
        html_escape(request.uri().path())
    );
    (
        StatusCode::NOT_FOUND,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        text,
    )
        .into_response()
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// The headers of the npm `cors` package (2.8) for the options `cors`.
fn cors_headers(cors: &Value, request: &axum::http::HeaderMap, out: &mut axum::http::HeaderMap, preflight: bool) {
    let origin = request.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let mut set = |name: &str, value: String| {
        if let (Ok(name), Ok(value)) = (header::HeaderName::try_from(name), HeaderValue::from_str(&value)) {
            out.append(name, value);
        }
    };
    let list = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => Some(items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",")),
        _ => None,
    };
    // `origin`: `*` by default, a fixed text, `true` to reflect, or a list of allowed origins.
    match cors.get("origin").unwrap_or(&Value::Null) {
        Value::Null => set("access-control-allow-origin", "*".into()),
        Value::String(o) if o == "*" => set("access-control-allow-origin", "*".into()),
        Value::String(o) => {
            set("access-control-allow-origin", o.clone());
            set("vary", "Origin".into());
        }
        Value::Bool(true) => {
            if let Some(origin) = origin {
                set("access-control-allow-origin", origin.to_owned());
            }
            set("vary", "Origin".into());
        }
        Value::Array(allowed) => {
            if let Some(origin) = origin.filter(|o| allowed.iter().any(|a| a.as_str() == Some(o))) {
                set("access-control-allow-origin", origin.to_owned());
            }
            set("vary", "Origin".into());
        }
        _ => {}
    }
    if cors.get("credentials") == Some(&Value::Bool(true)) {
        set("access-control-allow-credentials", "true".into());
    }
    if preflight {
        let methods = cors.get("methods").and_then(list).unwrap_or_else(|| "GET,HEAD,PUT,PATCH,POST,DELETE".into());
        set("access-control-allow-methods", methods);
        match cors.get("allowedHeaders").or(cors.get("headers")).and_then(list) {
            Some(headers) if !headers.is_empty() => set("access-control-allow-headers", headers),
            Some(_) => {}
            None => {
                if let Some(asked) = request.get("access-control-request-headers").and_then(|v| v.to_str().ok()) {
                    set("access-control-allow-headers", asked.to_owned());
                }
                set("vary", "Access-Control-Request-Headers".into());
            }
        }
        if let Some(age) = cors.get("maxAge").map(|v| v.to_string().trim_matches('"').to_owned())
            && !age.is_empty()
        {
            set("access-control-max-age", age);
        }
    } else if let Some(exposed) = cors.get("exposedHeaders").and_then(list).filter(|h| !h.is_empty()) {
        set("access-control-expose-headers", exposed);
    }
}

/// Upstream `handleServerUpgrade` of `22-websocket.js`: the upgrade of a websocket listener
/// path, `httpNodeRoot` + `path`. The upgrade does not pass through the express middleware, so
/// `httpNodeAuth` does not apply to it.
#[cfg(feature = "nodes_websocket")]
#[allow(clippy::result_large_err)] // `Err` gives the request back (express `next()`).
pub async fn websocket_upgrade(app: &HttpNodeApp, engine: &Engine, request: Request) -> Result<Response, Request> {
    use crate::runtime::nodes::network_nodes::websocket_session::Message;
    use axum::extract::FromRequestParts;
    use axum::extract::ws::{Message as WsMessage, WebSocketUpgrade};
    use futures_util::{SinkExt, StreamExt};

    let is_upgrade = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let endpoint = if is_upgrade {
        app.relative_path(request.uri().path()).and_then(|p| engine.request_sessions().get_path(&p))
    } else {
        None
    };
    let Some(endpoint) = endpoint else {
        return Err(request);
    };
    let (mut parts, _) = request.into_parts();
    let ws = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(ws) => ws,
        Err(error) => return Ok(error.into_response()),
    };
    Ok(ws
        .on_upgrade(move |socket| async move {
            let (mut sender, mut receiver) = socket.split();
            let mut outgoing = endpoint.subscribe_outgoing();
            let input = endpoint.clone();
            let session_id = crate::runtime::model::ElementId::new().to_string();
            let input_session = session_id.clone();
            tokio::select! {
                _ = async move {
                    while let Some(Ok(message)) = receiver.next().await {
                        match message {
                            WsMessage::Text(text) => input.publish_incoming_from(Message::Text(text.as_str().into()), input_session.clone()),
                            WsMessage::Binary(data) => input.publish_incoming_from(Message::Binary(data), input_session.clone()),
                            WsMessage::Close(_) => break,
                            _ => {}
                        }
                    }
                } => {},
                _ = async move {
                    loop {
                        let message = match outgoing.recv().await {
                            Ok(message) => message,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                                log::warn!("A slow websocket client missed {missed} messages");
                                continue;
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        };
                        if message.session_id.as_ref().is_some_and(|id| id != &session_id) {
                            continue;
                        }
                        let result = match message.message {
                            Message::Text(text) => sender.send(WsMessage::Text(text.as_str().into())).await,
                            Message::Binary(data) => sender.send(WsMessage::Binary(data)).await,
                            Message::Close(_) => {
                                let _ = sender.send(WsMessage::Close(None)).await;
                                break;
                            }
                            _ => Ok(()),
                        };
                        if result.is_err() {
                            break;
                        }
                    }
                } => {},
            }
        })
        .into_response())
}

/// Without websocket nodes, no path is a websocket listener.
#[cfg(not(feature = "nodes_websocket"))]
#[allow(clippy::result_large_err)] // `Err` gives the request back (express `next()`).
pub async fn websocket_upgrade(_app: &HttpNodeApp, _engine: &Engine, request: Request) -> Result<Response, Request> {
    Err(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn params(pattern: &str, path: &str) -> Option<Vec<(String, String)>> {
        RoutePattern::parse(pattern).unwrap().matches(path)
    }

    #[test]
    fn express_route_paths() {
        assert_eq!(params("/test", "/test"), Some(vec![]));
        assert_eq!(params("/test", "/TEST/"), Some(vec![]));
        assert_eq!(params("/test", "/test/x"), None);
        assert_eq!(params("/user/:id", "/user/a%20b"), Some(vec![("id".into(), "a b".into())]));
        assert_eq!(params("/user/:id", "/user/"), None);
        assert_eq!(params("/user/:id?", "/user"), Some(vec![]));
        assert_eq!(params("/file/*", "/file/a/b"), Some(vec![("0".into(), "a/b".into())]));
        assert_eq!(params("/", "/"), Some(vec![]));
        assert!(RoutePattern::parse("/a/:id(\\d+)").is_err());
    }

    #[test]
    fn roots_auth_and_middleware_settings() {
        assert_eq!(node_root(&json!({})), Some("/".into()));
        assert_eq!(node_root(&json!({"httpNodeRoot": "api"})), Some("/api/".into()));
        assert_eq!(node_root(&json!({"httpRoot": "/r"})), Some("/r/".into()));
        assert_eq!(node_root(&json!({"httpNodeRoot": false})), None);
        assert!(HttpNodeApp::from_settings(&json!({"httpNodeRoot": false})).unwrap().is_none());
        assert!(HttpNodeApp::from_settings(&json!({"httpNodeMiddleware": "fn"})).is_err());
        let app = HttpNodeApp::from_settings(&json!({"httpNodeRoot": "/api"})).unwrap().unwrap();
        assert_eq!(app.relative_path("/api/x").as_deref(), Some("/x"));
        assert_eq!(app.relative_path("/api").as_deref(), Some("/"));
        assert_eq!(app.relative_path("/apix"), None);
        assert_eq!(parse_bytes("5mb"), Some(5 * 1024 * 1024));
        assert_eq!(parse_bytes("1kb"), Some(1024));
        assert_eq!(parse_bytes("x"), None);
    }

    #[tokio::test]
    async fn routes_are_removed_with_their_guard() {
        let routes = Arc::new(HttpNodeRoutes::default());
        let handler: NodeRouteHandler = Arc::new(|_| Box::pin(async { Response::new(Body::empty()) }));
        let guard = routes.add(Method::GET, RoutePattern::parse("/a").unwrap(), handler);
        assert!(routes.find(&Method::HEAD, "/a").is_some());
        assert!(routes.find(&Method::POST, "/a").is_none());
        drop(guard);
        assert!(routes.is_empty());
    }
}
