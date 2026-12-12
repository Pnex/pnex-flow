//! The `http in` node (upstream `21-httpin.js`): a route of the node app (`RED.httpNode`), served
//! under `httpNodeRoot` by the server of the runtime (`crate::runtime::http_node`).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use super::http_request::cookies;
use crate::runtime::flow::Flow;
use crate::runtime::http_node::{HttpNodeApp, NodeRequest, NodeRouteGuard, RoutePattern, SecureConnection};
use crate::runtime::http_registry::{HttpRequestSession, HttpResponse};
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug)]
#[flow_node("http in", red_name = "httpin")]
struct HttpInNode {
    base: BaseFlowNodeState,
    config: HttpInNodeConfig,
    /// `None` when `httpNodeRoot` is `false`: the node has no route (upstream warns).
    route: Option<(Method, RoutePattern)>,
    /// `apiMaxLength` (default `5mb`): the limit of the JSON and URL-encoded parsers.
    max_length: usize,
    /// The warning of upstream when the node has no route.
    warning: Option<&'static str>,
}

impl HttpInNode {
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        for key in ["port", "host"] {
            if config.rest.get(key).is_some() {
                return Err(crate::PnexFlowError::NotSupported(format!(
                    "`http in` option '{key}' is not a Node-RED option: the node routes are served under `httpNodeRoot` by the server of the runtime"
                ))
                .into());
            }
        }
        let http_config = HttpInNodeConfig::deserialize(&config.rest)?;
        let web = crate::runtime::http_node::web_settings(options)?;
        let app = HttpNodeApp::from_settings(&web)?;
        let route = match (&app, http_config.url.is_empty()) {
            (Some(_), false) => {
                let url = if http_config.url.starts_with('/') {
                    http_config.url.clone()
                } else {
                    format!("/{}", http_config.url)
                };
                // Upstream registers no route for the other methods.
                match http_config.method.as_str() {
                    "get" | "post" | "put" | "patch" | "delete" => Some((
                        http_config.method.to_uppercase().parse::<Method>().expect("known method"),
                        RoutePattern::parse(&url)?,
                    )),
                    _ => None,
                }
            }
            _ => None,
        };
        let max_length = crate::runtime::http_node::api_max_length(&web);
        let warning = match (&app, http_config.url.is_empty()) {
            (None, _) => Some("Cannot create http-in node when httpNodeRoot set to false"),
            (Some(_), true) => Some("missing path"),
            _ => None,
        };
        Ok(Box::new(HttpInNode { base: state, config: http_config, route, max_length, warning }))
    }
}

#[derive(Deserialize, Debug, Clone)]
struct HttpInNodeConfig {
    #[serde(default)]
    url: String,
    #[serde(default = "default_method")]
    method: String,
    #[serde(default)]
    upload: bool,
    #[serde(default, rename = "skipBodyParsing")]
    skip_body_parsing: bool,
}

fn default_method() -> String {
    "get".to_owned()
}

/// A body parser error: upstream `errorHandler` warns and sends `500`.
struct ParseError(String);

impl HttpInNode {
    async fn handle(self: Arc<Self>, req: NodeRequest, stop: CancellationToken) -> Response {
        let NodeRequest { request, params, base_url, path } = req;
        let (parts, body) = request.into_parts();
        let query_text = parts.uri.query().unwrap_or("").to_owned();
        let query = Variant::Object(qs_parse(&query_text, 1000));
        let method = self.config.method.as_str();

        let mut files = None;
        let body = match method {
            "post" | "put" | "patch" | "delete" => match self.parse_body(&parts.headers, body).await {
                Ok((body, parsed_files)) => {
                    files = parsed_files;
                    Some(body)
                }
                Err(ParseError(error)) => {
                    self.publish_node_log("WARN", error);
                    return plain(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
                }
            },
            _ => None,
        };

        let msg_id = ElementId::new().to_string();
        let mut req_obj = VariantObjectMap::new();
        req_obj.insert("baseUrl".into(), Variant::String(base_url.clone()));
        if let Some(body) = &body {
            req_obj.insert("body".into(), body.clone());
        }
        req_obj.insert("cookies".into(), Variant::Object(request_cookies(&parts.headers)));
        if let Some(files) = files {
            req_obj.insert("files".into(), Variant::Array(files));
        }
        req_obj.insert("headers".into(), Variant::Object(request_headers(&parts.headers)));
        let hostname = hostname(&parts.headers);
        req_obj.insert("hostname".into(), hostname.clone().map(Variant::String).unwrap_or(Variant::Null));
        let ip = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip().to_string());
        req_obj.insert("ip".into(), ip.map(Variant::String).unwrap_or(Variant::Null));
        req_obj.insert("ips".into(), Variant::Array(Vec::new()));
        req_obj.insert("method".into(), Variant::String(parts.method.to_string()));
        let original_url = parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/").to_owned();
        req_obj.insert("originalUrl".into(), Variant::String(original_url));
        req_obj.insert(
            "params".into(),
            Variant::Object(params.into_iter().map(|(k, v)| (k, Variant::String(v))).collect()),
        );
        req_obj.insert("path".into(), Variant::String(path.clone()));
        let secure = parts.extensions.get::<SecureConnection>().is_some();
        req_obj.insert("protocol".into(), Variant::String(if secure { "https" } else { "http" }.into()));
        req_obj.insert("query".into(), query.clone());
        req_obj.insert("secure".into(), Variant::Bool(secure));
        req_obj.insert("signedCookies".into(), Variant::Object(VariantObjectMap::new()));
        req_obj.insert("subdomains".into(), Variant::Array(subdomains(hostname.as_deref())));
        let url = if query_text.is_empty() { path } else { format!("{path}?{query_text}") };
        req_obj.insert("url".into(), Variant::String(url));
        let xhr = parts
            .headers
            .get("x-requested-with")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
        req_obj.insert("xhr".into(), Variant::Bool(xhr));

        let mut res = VariantObjectMap::new();
        res.insert("_msgid".into(), Variant::String(msg_id.clone()));
        res.insert("_node_id".into(), Variant::String(self.base.id.to_string()));

        let mut msg_body = VariantObjectMap::new();
        msg_body.insert("_msgid".into(), Variant::String(msg_id.clone()));
        msg_body.insert("req".into(), Variant::Object(req_obj));
        msg_body.insert("res".into(), Variant::Object(res));
        match method {
            "get" => {
                msg_body.insert("payload".into(), query);
            }
            _ => {
                if let Some(body) = body {
                    msg_body.insert("payload".into(), body);
                }
            }
        }
        let msg = MsgHandle::with_properties(msg_body);

        let Some(engine) = self.engine() else {
            return plain(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
        };
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        if let Err(error) =
            engine.request_sessions().register(msg_id.clone(), Arc::new(HttpRequestSession::new(response_tx)))
        {
            log::error!("http in: session registration failed: {error}");
            return plain(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        }
        // The session goes when the request ends, also when the client closes the connection.
        let _registration = engine.request_sessions().registration(msg_id);

        if let Err(e) = self.fan_out_one(Envelope { port: 0, msg }, stop.clone()).await {
            log::warn!("http in: cannot send the message: {e}");
            return plain(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        }
        // Upstream has no timeout: the request waits for its `http response` node.
        tokio::select! {
            _ = stop.cancelled() => plain(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable"),
            result = response_rx => match result {
                Ok(response) => into_response(response),
                Err(_) => plain(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable"),
            },
        }
    }

    /// The body parsers of upstream, in their order: `json`, `urlencoded`, `multer` (with
    /// `upload`), then `rawBodyParser`. With `skipBodyParsing` the body is a buffer.
    async fn parse_body(&self, headers: &HeaderMap, body: Body) -> Result<(Variant, Option<Vec<Variant>>), ParseError> {
        let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        let media = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let has_body = headers.contains_key(header::TRANSFER_ENCODING) || headers.contains_key(header::CONTENT_LENGTH);
        let read = |limit: usize| async move {
            axum::body::to_bytes(body, limit)
                .await
                .map_err(|_| ParseError("PayloadTooLargeError: request entity too large".into()))
        };
        if self.config.skip_body_parsing {
            return Ok((Variant::Bytes(read(usize::MAX).await?.to_vec()), None));
        }
        if media == "application/json" && has_body {
            let bytes = read(self.max_length).await?;
            if bytes.is_empty() {
                return Ok((Variant::Object(VariantObjectMap::new()), None));
            }
            let text = String::from_utf8_lossy(&bytes);
            // body-parser `strict`: only an object or an array.
            let first = text.trim_start().chars().next();
            if !matches!(first, Some('{') | Some('[')) {
                return Err(ParseError(format!("SyntaxError: Unexpected token '{}' in JSON", first.unwrap_or(' '))));
            }
            return match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(value) => Ok((Variant::from(value), None)),
                Err(e) => Err(ParseError(format!("SyntaxError: {e}"))),
            };
        }
        if media == "application/x-www-form-urlencoded" && has_body {
            let bytes = read(self.max_length).await?;
            return Ok((Variant::Object(qs_parse(&String::from_utf8_lossy(&bytes), 1000)), None));
        }
        if self.config.upload && self.config.method == "post" && media == "multipart/form-data" {
            let boundary = content_type
                .split(';')
                .filter_map(|p| p.trim().split_once('='))
                .find(|(k, _)| k.eq_ignore_ascii_case("boundary"))
                .map(|(_, v)| v.trim_matches('"').to_owned())
                .ok_or_else(|| ParseError("Error: Multipart: Boundary not found".into()))?;
            let bytes = read(usize::MAX).await?;
            let (fields, files) = parse_multipart(&bytes, &boundary)?;
            return Ok((Variant::Object(fields), Some(files)));
        }
        // `rawBodyParser`: text unless the type says binary.
        let (mut is_text, mut check_utf8) = (true, false);
        if !media.is_empty() {
            let (kind, subtype) = media.split_once('/').unwrap_or((media.as_str(), ""));
            if kind == "text" || subtype == "xml" || subtype.ends_with("+xml") {
                is_text = true;
            } else if kind != "application" {
                is_text = false;
            } else if !matches!(subtype, "octet-stream" | "cbor" | "x-protobuf") {
                (is_text, check_utf8) = (false, true);
            } else {
                is_text = false;
            }
        }
        let bytes = read(usize::MAX).await?.to_vec();
        Ok((
            match String::from_utf8(bytes) {
                Ok(text) if is_text || check_utf8 => Variant::String(text),
                Ok(text) => Variant::Bytes(text.into_bytes()),
                Err(e) if is_text => Variant::String(String::from_utf8_lossy(e.as_bytes()).into_owned()),
                Err(e) => Variant::Bytes(e.into_bytes()),
            },
            None,
        ))
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static("text/plain; charset=utf-8"));
    response
}

fn into_response(response: HttpResponse) -> Response {
    let mut out = Response::new(Body::from(response.body));
    *out.status_mut() = StatusCode::from_u16(response.status_code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in response.headers {
        if let (Ok(name), Ok(value)) = (header::HeaderName::try_from(name), header::HeaderValue::from_str(&value)) {
            out.headers_mut().append(name, value);
        }
    }
    out
}

/// Node.js `req.headers`: lower-case names, duplicates joined, `set-cookie` as an array.
fn request_headers(headers: &HeaderMap) -> VariantObjectMap {
    let mut out = VariantObjectMap::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        let name = name.as_str().to_owned();
        match out.get_mut(&name) {
            None if name == "set-cookie" => {
                out.insert(name, Variant::Array(vec![Variant::String(value)]));
            }
            None => {
                out.insert(name, Variant::String(value));
            }
            Some(Variant::Array(items)) => items.push(Variant::String(value)),
            Some(Variant::String(existing)) => {
                existing.push_str(if name == "cookie" { "; " } else { ", " });
                existing.push_str(&value);
            }
            Some(_) => {}
        }
    }
    out
}

/// `cookie-parser`: the cookies, with a `j:` value parsed as JSON.
fn request_cookies(headers: &HeaderMap) -> VariantObjectMap {
    let text = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join("; ");
    cookies::parse(&text, true)
        .into_iter()
        .map(|(k, v)| {
            let value = v
                .strip_prefix("j:")
                .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
                .map(Variant::from)
                .unwrap_or(Variant::String(v));
            (k, value)
        })
        .collect()
}

/// Express `req.hostname`: the `Host` header without its port.
fn hostname(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    Some(match host.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or_default()),
        None => host.split(':').next().unwrap_or_default().to_owned(),
    })
}

/// Express `req.subdomains` (offset 2): none for an IP address.
fn subdomains(hostname: Option<&str>) -> Vec<Variant> {
    let Some(host) = hostname else { return Vec::new() };
    if host.starts_with('[') || host.parse::<std::net::IpAddr>().is_ok() {
        return Vec::new();
    }
    let parts: Vec<&str> = host.split('.').rev().collect();
    parts.into_iter().skip(2).map(|p| Variant::String(p.to_owned())).collect()
}

/// `decodeURIComponent` of a query string part (`+` is a space), or the text as it is.
fn decode_query(text: &str) -> String {
    let text = text.replace('+', " ");
    cookies::decode_uri_component(&text).unwrap_or(text)
}

/// The npm `qs` parse of express and of `bodyParser.urlencoded({extended: true})`: `a[b]=c`
/// nests, `a[]=x` and a repeated key make an array. At most `limit` parameters.
fn qs_parse(text: &str, limit: usize) -> VariantObjectMap {
    let mut out = VariantObjectMap::new();
    for pair in text.split('&').filter(|p| !p.is_empty()).take(limit) {
        let (key, value) = match pair.find("]=").map(|i| i + 1).or_else(|| pair.find('=')) {
            Some(i) => (decode_query(&pair[..i]), decode_query(&pair[i + 1..])),
            None => (decode_query(pair), String::new()),
        };
        if key.is_empty() {
            continue;
        }
        // `a[b][c]` -> `a`, `b`, `c` (qs `depth` 5: the rest stays one key).
        let mut keys = Vec::new();
        let (parent, mut rest) = match key.find('[').filter(|&i| i > 0 && key[i..].contains(']')) {
            Some(i) => (key[..i].to_owned(), &key[i..]),
            None => (key.clone(), ""),
        };
        keys.push(parent);
        while keys.len() <= 5
            && let Some(inner) = rest.strip_prefix('[')
            && let Some(end) = inner.find(']')
        {
            keys.push(inner[..end].to_owned());
            rest = &inner[end + 1..];
        }
        if !rest.is_empty() {
            keys.push(rest.to_owned());
        }
        qs_insert(&mut out, &keys, Variant::String(value));
    }
    out
}

fn qs_insert(target: &mut VariantObjectMap, keys: &[String], value: Variant) {
    let (key, rest) = keys.split_first().expect("a key");
    if rest.is_empty() {
        match target.get_mut(key) {
            None => {
                target.insert(key.clone(), value);
            }
            Some(Variant::Array(items)) => items.push(value),
            Some(existing) => {
                let first = std::mem::replace(existing, Variant::Null);
                *existing = Variant::Array(vec![first, value]);
            }
        }
        return;
    }
    let next = &rest[0];
    let is_index = next.is_empty() || next.parse::<u32>().is_ok_and(|i| i <= 20);
    let child = target.entry(key.clone()).or_insert_with(|| {
        if is_index { Variant::Array(Vec::new()) } else { Variant::Object(VariantObjectMap::new()) }
    });
    match child {
        Variant::Array(items) if is_index && rest.len() == 1 => items.push(value),
        Variant::Array(items) => {
            // An array that gets a named key becomes an object, keyed by index.
            let mut map: VariantObjectMap =
                std::mem::take(items).into_iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect();
            qs_insert(&mut map, rest, value);
            *child = Variant::Object(map);
        }
        Variant::Object(map) => qs_insert(map, rest, value),
        other => {
            let mut map = VariantObjectMap::new();
            map.insert("0".into(), std::mem::replace(other, Variant::Null));
            qs_insert(&mut map, rest, value);
            *other = Variant::Object(map);
        }
    }
}

/// `multer({storage: memoryStorage()}).any()`: the text fields, and each file as
/// `{fieldname, originalname, encoding, mimetype, buffer, size}`.
fn parse_multipart(body: &[u8], boundary: &str) -> Result<(VariantObjectMap, Vec<Variant>), ParseError> {
    let delimiter = format!("--{boundary}").into_bytes();
    let find = |hay: &[u8], needle: &[u8], from: usize| {
        hay.get(from..).and_then(|h| h.windows(needle.len()).position(|w| w == needle)).map(|i| i + from)
    };
    let unexpected = || ParseError("Error: Unexpected end of form".into());
    let mut fields = VariantObjectMap::new();
    let mut files = Vec::new();
    let mut pos = find(body, &delimiter, 0).ok_or_else(unexpected)? + delimiter.len();
    loop {
        if body.get(pos..pos + 2) == Some(b"--") {
            break;
        }
        let start = find(body, b"\r\n", pos).ok_or_else(unexpected)? + 2;
        let header_end = find(body, b"\r\n\r\n", start).ok_or_else(unexpected)?;
        let next = find(body, &[b"\r\n".as_slice(), &delimiter].concat(), header_end).ok_or_else(unexpected)?;
        let head = String::from_utf8_lossy(&body[start..header_end]);
        let data = &body[header_end + 4..next];
        pos = next + 2 + delimiter.len();
        let (mut name, mut filename, mut mimetype) = (None, None, None);
        for line in head.split("\r\n") {
            let Some((key, value)) = line.split_once(':') else { continue };
            if key.trim().eq_ignore_ascii_case("content-disposition") {
                for param in value.split(';').skip(1) {
                    if let Some((k, v)) = param.trim().split_once('=') {
                        let v = v.trim().trim_matches('"').to_owned();
                        match k.trim().to_ascii_lowercase().as_str() {
                            "name" => name = Some(v),
                            "filename" => filename = Some(v),
                            _ => {}
                        }
                    }
                }
            } else if key.trim().eq_ignore_ascii_case("content-type") {
                mimetype = Some(value.trim().to_owned());
            }
        }
        let Some(name) = name else { continue };
        match filename {
            Some(original) => {
                let mut file = VariantObjectMap::new();
                file.insert("fieldname".into(), Variant::String(name));
                file.insert("originalname".into(), Variant::String(original));
                file.insert("encoding".into(), Variant::String("7bit".into()));
                file.insert(
                    "mimetype".into(),
                    Variant::String(mimetype.unwrap_or_else(|| "application/octet-stream".into())),
                );
                file.insert("buffer".into(), Variant::Bytes(data.to_vec()));
                file.insert("size".into(), Variant::Number(data.len().into()));
                files.push(Variant::Object(file));
            }
            None => qs_insert(&mut fields, &[name], Variant::String(String::from_utf8_lossy(data).into_owned())),
        }
    }
    Ok((fields, files))
}

#[async_trait::async_trait]
impl FlowNodeBehavior for HttpInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        let guard: Option<NodeRouteGuard> = match (&self.route, self.engine()) {
            (Some((method, pattern)), Some(engine)) => {
                let (node, stop) = (self.clone(), stop_token.clone());
                let handler: crate::runtime::http_node::NodeRouteHandler = Arc::new(move |req| {
                    let (node, stop) = (node.clone(), stop.clone());
                    Box::pin(node.handle(req, stop))
                });
                Some(engine.http_node_routes().add(method.clone(), pattern.clone(), handler))
            }
            _ => {
                if let Some(warning) = self.warning {
                    self.publish_node_log("WARN", warning.into());
                }
                None
            }
        };
        stop_token.cancelled().await;
        drop(guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn qs(text: &str) -> serde_json::Value {
        serde_json::to_value(Variant::Object(qs_parse(text, 1000))).unwrap()
    }

    #[test]
    fn query_strings_are_parsed_as_qs() {
        assert_eq!(qs("a=1&b=x+y%21"), json!({"a":"1","b":"x y!"}));
        assert_eq!(qs("a=1&a=2"), json!({"a":["1","2"]}));
        assert_eq!(qs("a[]=1&a[]=2"), json!({"a":["1","2"]}));
        assert_eq!(qs("a[b][c]=d"), json!({"a":{"b":{"c":"d"}}}));
        assert_eq!(qs("flag"), json!({"flag":""}));
    }

    #[test]
    fn multipart_fields_and_files() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"f\"\r\n\r\nv\r\n--XX\r\nContent-Disposition: form-data; name=\"up\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhi\r\n--XX--\r\n";
        let (fields, files) = parse_multipart(body, "XX").ok().unwrap();
        assert_eq!(fields.get("f"), Some(&Variant::String("v".into())));
        let file = files[0].as_object().unwrap();
        assert_eq!(file.get("buffer"), Some(&Variant::Bytes(b"hi".to_vec())));
        assert_eq!(file.get("mimetype"), Some(&Variant::String("text/plain".into())));
    }
}
