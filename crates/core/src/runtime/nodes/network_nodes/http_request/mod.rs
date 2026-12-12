// Licensed under the Apache License, Version 2.0
// Port of Node-RED's `@node-red/nodes/core/network/21-httprequest.js`.

//! The `http request` node.
//!
//! Upstream sends the request with got. got's part is here too: the cookie jar, the redirects
//! (`redirectList`), the digest retry and the errors (`RequestError`, `TimeoutError`). The
//! transport is `client`, a HTTP/1.1 client of our own (D16).

mod client;
pub(crate) mod cookies;
mod digest;
mod form_data;
pub(crate) mod js;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use super::http_proxy_config::HttpProxyConfigNode;
use super::proxy_helper::{ProxyMode, ProxyOptions, ProxyUrlInput, get_proxy_for_url};
use super::tls_client;
use super::tls_config::{TlsConfigNode, TlsOptions};
use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use client::{HttpError, Proxy};
use pnex_flow_macro::*;

/// One JSON `POST` of the runtime itself (the telemetry ping): no proxy, no cookies, no redirect.
/// Returns the JSON body of a `2xx` response.
pub(crate) async fn post_json(
    url: &str,
    body: &serde_json::Value,
    user_agent: &str,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let url = url::Url::parse(url).map_err(|e| e.to_string())?;
    let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let headers = [
        ("user-agent".to_owned(), user_agent.to_owned()),
        ("content-type".to_owned(), "application/json".to_owned()),
        ("accept".to_owned(), "application/json".to_owned()),
        ("content-length".to_owned(), body.len().to_string()),
    ];
    let route = client::Route {
        tls: tls_client::default_client_config(),
        servername: None,
        proxy: None,
        insecure_parser: false,
        pool: None,
    };
    let req = client::Request { method: "POST", url: &url, headers: &headers, body: Some(&body) };
    let response = tokio::time::timeout(timeout, client::send(&req, &route))
        .await
        .map_err(|_| "timeout".to_owned())?
        .map_err(|e| e.message)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("HTTP {}", response.status));
    }
    serde_json::from_slice(&response.body).map_err(|e| e.to_string())
}

/// The default `user-agent` of got (14), the HTTP client of upstream.
const GOT_USER_AGENT: &str = "got (https://github.com/sindresorhus/got)";

/// got's `redirectCodes`.
const REDIRECT_CODES: [u16; 7] = [300, 301, 302, 303, 304, 307, 308];
const MAX_REDIRECTS: usize = 21;

#[derive(Deserialize, Debug, Clone, Default)]
struct HeaderConfig {
    #[serde(rename = "keyType", default)]
    key_type: String,
    #[serde(rename = "keyValue", default)]
    key_value: String,
    #[serde(rename = "valueType", default)]
    value_type: String,
    #[serde(rename = "valueValue", default)]
    value_value: String,
}

#[derive(Deserialize, Debug, Default)]
struct HttpRequestNodeConfig {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    ret: Option<String>,
    #[serde(rename = "authType", default)]
    auth_type: Option<String>,
    #[serde(default)]
    paytoqs: Option<serde_json::Value>,
    #[serde(default)]
    senderr: Option<bool>,
    #[serde(default)]
    headers: Option<Vec<HeaderConfig>>,
    #[serde(default)]
    persist: Option<bool>,
    #[serde(default)]
    tls: Option<String>,
    #[serde(default)]
    proxy: Option<String>,
    #[serde(rename = "insecureHTTPParser", default)]
    insecure_http_parser: Option<bool>,
    #[serde(default)]
    credentials: Option<HttpRequestCredentials>,
}

#[derive(Deserialize, Clone, Default)]
struct HttpRequestCredentials {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    password: Option<String>,
}

impl std::fmt::Debug for HttpRequestCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRequestCredentials").field("user", &self.user).finish_non_exhaustive()
    }
}

/// The `http proxy` node, as `getProxy` and the request read it.
#[derive(Debug, Clone)]
struct ProxyNode {
    url: Option<String>,
    noproxy: Vec<String>,
    credentials: Option<(String, String)>,
}

/// The TLS client of the node: its `tls-config`, with the options `addTLSOptions` gave.
#[derive(Debug)]
struct TlsNode {
    options: TlsOptions,
    /// A bad key or passphrase fails each HTTPS request, as `tls.createSecureContext` in got.
    config: Result<Arc<rustls::ClientConfig>, String>,
}

#[derive(Debug)]
#[flow_node("http request", red_name = "httprequest")]
struct HttpRequestNode {
    base: BaseFlowNodeState,
    node_url: Option<String>,
    is_templated: bool,
    node_method: String,
    /// `n.method`, which decides about `msg.method` and its warning.
    configured_method: Option<String>,
    ret: String,
    auth_type: String,
    paytoqs: bool,
    paytobody: bool,
    senderr: bool,
    headers: Vec<HeaderConfig>,
    insecure_parser: bool,
    req_timeout: u64,
    tls: Option<TlsNode>,
    /// `n.proxy` names a node. `Some(None)`: the node does not exist (`getNode() || {}`).
    proxy_node: Option<Option<ProxyNode>>,
    proxy_options: ProxyOptions,
    /// The proxy of the configured URL, found when the node starts.
    prox: String,
    pool: Option<client::Pool>,
    credentials: std::sync::Mutex<HttpRequestCredentials>,
    count: AtomicUsize,
}

fn js_parse_int(text: &str) -> Option<u64> {
    let digits: String = text.trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn read_proxy_options(settings: Option<&config::Config>) -> ProxyOptions {
    let Some(settings) = settings else { return ProxyOptions::default() };
    let flag = |key: &str| settings.get_bool(&format!("proxyOptions.{key}")).unwrap_or(false);
    ProxyOptions {
        mode: match settings.get_string("proxyOptions.mode").as_deref() {
            Ok("legacy") => ProxyMode::Legacy,
            _ => ProxyMode::Strict,
        },
        lower_case_only: flag("lowerCaseOnly"),
        favour_upper_case: flag("favourUpperCase"),
        exclude_npm: flag("excludeNpm"),
        env: None,
    }
}

impl HttpRequestNode {
    fn build(
        flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let n = HttpRequestNodeConfig::deserialize(&config.rest)?;
        let engine = flow.engine();
        let global = |id: &str| {
            let id: ElementId = id.parse().ok()?;
            engine.as_ref()?.find_global_node_by_id(&id)
        };

        let tls = match n.tls.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => match global(id) {
                Some(node) => {
                    let tls_node = node.as_any().downcast_ref::<TlsConfigNode>().ok_or_else(|| {
                        crate::PnexFlowError::invalid_operation(&format!("node {id} is not a tls-config node"))
                    })?;
                    let options = tls_node.tls_options();
                    let config = tls_client::client_config(&options).map_err(|e| e.to_string());
                    Some(TlsNode { config, options })
                }
                None => None,
            },
            None => None,
        };

        let proxy_node = n.proxy.as_deref().filter(|id| !id.is_empty()).map(|id| {
            global(id).and_then(|node| {
                let proxy = node.as_any().downcast_ref::<HttpProxyConfigNode>()?;
                Some(ProxyNode {
                    url: proxy.url.clone(),
                    noproxy: proxy.noproxy.clone(),
                    credentials: proxy
                        .credentials
                        .as_ref()
                        .map(|c| (c.username.clone().unwrap_or_default(), c.password.clone().unwrap_or_default())),
                })
            })
        });

        let req_timeout = options
            .and_then(|s| s.get_string("httpRequestTimeout").ok())
            .map(|v| js_parse_int(&v).filter(|v| *v > 0).unwrap_or(120_000))
            .unwrap_or(120_000);
        let paytoqs = matches!(&n.paytoqs, Some(serde_json::Value::Bool(true)))
            || matches!(&n.paytoqs, Some(serde_json::Value::String(s)) if s == "query");
        let paytobody = matches!(&n.paytoqs, Some(serde_json::Value::String(s)) if s == "body");
        let node_url = n.url.clone().filter(|u| !u.is_empty());

        let mut node = HttpRequestNode {
            base: state,
            is_templated: node_url.as_deref().is_some_and(|u| u.contains("{{")),
            node_url,
            node_method: n.method.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "GET".to_owned()),
            configured_method: n.method.clone().filter(|m| !m.is_empty()),
            ret: n.ret.clone().filter(|r| !r.is_empty()).unwrap_or_else(|| "txt".to_owned()),
            auth_type: n.auth_type.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| "basic".to_owned()),
            paytoqs,
            paytobody,
            senderr: n.senderr.unwrap_or(false),
            headers: n.headers.clone().unwrap_or_default(),
            insecure_parser: n.insecure_http_parser.unwrap_or(false),
            req_timeout,
            tls,
            proxy_node,
            proxy_options: read_proxy_options(options),
            prox: String::new(),
            pool: n.persist.unwrap_or(false).then(client::Pool::default),
            credentials: std::sync::Mutex::new(n.credentials.unwrap_or_default()),
            count: AtomicUsize::new(0),
        };
        if let Some(url) = node.node_url.clone() {
            node.prox = node.get_proxy(&url);
        }
        Ok(Box::new(node))
    }

    /// `getProxy(url)`: the proxy of the `http proxy` node, else of the environment.
    fn get_proxy(&self, url: &str) -> String {
        let mut options = self.proxy_options.clone();
        if let Some(Some(proxy)) = &self.proxy_node {
            let mut env = std::collections::HashMap::new();
            env.insert("no_proxy".to_owned(), proxy.noproxy.join(","));
            if let Some(url) = &proxy.url {
                env.insert("http_proxy".to_owned(), url.clone());
                env.insert("https_proxy".to_owned(), url.clone());
            }
            options.env = Some(env);
        } else if let Some(None) = &self.proxy_node {
            // `proxyConfig` is `{}`: its `url` is undefined, so no proxy.
            options.env = Some(std::collections::HashMap::new());
        }
        get_proxy_for_url(&ProxyUrlInput::Str(url.to_owned()), &options)
    }

    fn warn(&self, text: &str) {
        log::warn!("[http request:{}] {text}", self.name());
        self.publish_node_log("WARN", text.to_owned());
    }

    async fn status(&self, fill: Option<StatusFill>, shape: Option<StatusShape>, text: Option<String>) {
        self.report_status(StatusObject { fill, shape, text, ..Default::default() }, CancellationToken::new()).await;
    }

    /// `node.error(text, msg)`.
    async fn error(&self, text: String, msg: MsgHandle) {
        self.report_error(text, msg, CancellationToken::new()).await;
    }

    async fn handle(&self, msg: MsgHandle) -> crate::Result<()> {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.status(Some(StatusFill::Blue), Some(StatusShape::Dot), Some("httpin.status.requesting".to_owned())).await;
        match self.prepare(&msg).await {
            Ok(Some(prepared)) => self.request(msg, prepared).await,
            Ok(None) => Ok(()),
            // A JavaScript exception in the input handler: Node-RED reports it with the message.
            Err(text) => {
                self.error(text, msg).await;
                Ok(())
            }
        }
    }

    /// Everything before `got(url, opts)`. `Ok(None)`: the node already reported and is done.
    async fn prepare(&self, msg: &MsgHandle) -> Result<Option<Prepared>, String> {
        let mut guard = msg.write().await;
        let msg_url = guard.get("url").filter(|u| js::truthy(u)).map(js::string);
        if let (Some(msg_url), Some(node_url)) = (&msg_url, &self.node_url)
            && msg_url != node_url
        {
            self.warn("common.errors.nooverride");
        }
        let mut url = match (&self.node_url, self.is_templated) {
            (Some(template), true) => render_mustache(template, &guard),
            (Some(node_url), false) => node_url.clone(),
            (None, _) => msg_url.unwrap_or_default(),
        };
        if url.is_empty() {
            drop(guard);
            self.error("httpin.errors.no-url".to_owned(), msg.clone()).await;
            return Ok(None);
        }
        if url.contains("://") && !url.starts_with("http") {
            self.warn("httpin.errors.invalid-transport");
            self.status(
                Some(StatusFill::Red),
                Some(StatusShape::Ring),
                Some("httpin.errors.invalid-transport".to_owned()),
            )
            .await;
            return Ok(None);
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            url = format!("{}{url}", if self.tls.is_some() { "https://" } else { "http://" });
        }
        let proxy_url = if Some(&url) != self.node_url.as_ref() { self.get_proxy(&url) } else { self.prox.clone() };
        url = escape_stray_percent(&url);

        let mut method = self.node_method.to_uppercase();
        let msg_method = guard.get("method").filter(|m| js::truthy(m)).map(js::string);
        if let (Some(msg_method), Some(n_method)) = (&msg_method, &self.configured_method) {
            if n_method != "use" {
                self.warn("common.errors.nooverride");
            } else {
                method = msg_method.to_uppercase();
            }
        }

        let mut timeout = self.req_timeout;
        if let Some(value) = guard.get("requestTimeout") {
            let ms = js::number(value);
            if ms.is_nan() {
                self.warn("httpin.errors.timeout-isnan");
            } else if ms < 1.0 {
                self.warn("httpin.errors.timeout-isnegative");
            } else {
                timeout = ms as u64;
            }
        }

        let mut headers = Headers::default_names();
        if let Some(Variant::Object(msg_headers)) = guard.get_mut("headers")
            && let Some(sum) = msg_headers.shift_remove("x-node-red-request-node")
            && js::string(&sum) == js::hash_sum(&Variant::Object(msg_headers.clone()))
        {
            guard.remove("headers");
        }
        if let Some(Variant::Object(msg_headers)) = guard.get("headers") {
            for (name, value) in msg_headers {
                let name = headers.normalise_known(name);
                headers.update(&name, Some(value.clone()));
            }
        }
        for header in &self.headers {
            let name = match header.key_type.as_str() {
                "other" => Some(header.key_value.clone()),
                "msg" => guard.get_nav(&header.key_value).map(js::string),
                key_type => Some(key_type.to_owned()),
            };
            let Some(name) = name.filter(|n| !n.is_empty()) else { continue };
            let value = match header.value_type.as_str() {
                "other" => Some(Variant::String(header.value_value.clone())),
                "msg" => guard.get_nav(&header.value_value).cloned(),
                value_type => Some(Variant::String(value_type.to_owned())),
            };
            let name = headers.normalise_known(&name);
            headers.update(&name, value);
        }

        let follow_redirects = guard.get("followRedirects").map(js::truthy).unwrap_or(true);
        let parsed = url::Url::parse(&url).map_err(|_| "TypeError: Invalid URL".to_owned())?;
        let mut jar = cookies::Jar::default();
        if let Some(cookie) = headers.get("cookie") {
            for (name, value) in cookies::parse(&js::string(&cookie), false) {
                jar.set(&cookies::serialize(&name, &value, false).map_err(|e| format!("TypeError: {e}"))?, &parsed);
            }
            headers.remove("cookie");
        }
        if let Some(Variant::Object(msg_cookies)) = guard.get("cookies") {
            for (name, value) in msg_cookies {
                let serialized = match value {
                    Variant::Null => continue,
                    Variant::Object(cookie) => match cookie.get("value") {
                        Some(Variant::Null) => continue,
                        v => {
                            let v = v.map(js::string).unwrap_or_else(|| "undefined".to_owned());
                            let encode = !matches!(cookie.get("encode"), Some(Variant::Bool(false)));
                            cookies::serialize(name, &v, encode)
                        }
                    },
                    v => cookies::serialize(name, &js::string(v), true),
                };
                jar.set(&serialized.map_err(|e| format!("TypeError: {e}"))?, &parsed);
            }
        }

        let mut auth = None;
        {
            let mut creds = self.credentials.lock().map_err(|e| e.to_string())?;
            if !parsed.username().is_empty() && creds.user.as_deref().unwrap_or_default().is_empty() {
                creds.user = Some(parsed.username().to_owned());
            }
            if parsed.password().is_some_and(|p| !p.is_empty())
                && creds.password.as_deref().unwrap_or_default().is_empty()
            {
                creds.password = parsed.password().map(str::to_owned);
            }
            if creds.user.is_some() || creds.password.is_some() {
                match self.auth_type.as_str() {
                    "basic" if js_set(&creds.user) || js_set(&creds.password) => {
                        let pair = format!(
                            "{}:{}",
                            creds.user.as_deref().unwrap_or_default(),
                            creds.password.as_deref().unwrap_or_default()
                        );
                        let token = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, pair);
                        headers.set("Authorization", format!("Basic {token}"));
                    }
                    "digest" => auth = Some(creds.clone()),
                    "bearer" => headers
                        .set("Authorization", format!("Bearer {}", creds.password.as_deref().unwrap_or_default())),
                    _ => {}
                }
            }
        }

        let payload = guard.get("payload").cloned();
        let mut body = None;
        if method != "GET"
            && method != "HEAD"
            && let Some(payload) = &payload
        {
            let content_type = headers.get("content-type").map(|v| js::string(&v));
            if content_type.as_deref() == Some("multipart/form-data") && js::is_object(payload) {
                let (form, form_type) = form_data::build(payload)?;
                headers.remove("content-type");
                headers.set("content-type", form_type);
                headers.set("content-length", form.len().to_string());
                body = Some(form);
            } else {
                let data = match payload {
                    Variant::String(s) => s.clone().into_bytes(),
                    Variant::Bytes(b) => b.clone(),
                    Variant::Number(n) => js::number_string(n).into_bytes(),
                    other if content_type.as_deref() == Some("application/x-www-form-urlencoded") => {
                        js::querystring(other).into_bytes()
                    }
                    other => {
                        if content_type.is_none() {
                            headers.set(&headers.ct_set.clone(), "application/json".to_owned());
                        }
                        serde_json::to_string(other).map_err(|e| e.to_string())?.into_bytes()
                    }
                };
                if headers.get("content-length").is_none() {
                    headers.set(&headers.cl_set.clone(), data.len().to_string());
                }
                body = Some(data);
            }
        }

        if method == "GET"
            && let Some(payload) = &payload
        {
            if self.paytoqs {
                if !js::is_object(payload) {
                    drop(guard);
                    self.error("httpin.errors.invalid-payload".to_owned(), msg.clone()).await;
                    return Ok(None);
                }
                let query = js::querystring(payload);
                if url.contains('?') {
                    url.push_str(if url.ends_with('?') { "" } else { "&" });
                } else {
                    url.push('?');
                }
                url.push_str(&query);
            } else if self.paytobody {
                body = match payload {
                    Variant::String(s) => Some(s.clone().into_bytes()),
                    Variant::Bytes(b) => Some(b.clone()),
                    Variant::Number(n) => Some(js::number_string(n).into_bytes()),
                    other if js::is_object(other) => {
                        Some(serde_json::to_string(other).map_err(|e| e.to_string())?.into_bytes())
                    }
                    _ => None,
                };
            }
        }
        headers.restore_case();

        let mut proxy = None;
        if !proxy_url.is_empty() {
            let shape = regex::Regex::new(r"(?i)^(https?://)?(.+)?:([0-9]+)?").expect("regex");
            match (shape.is_match(&proxy_url), url::Url::parse(&proxy_url)) {
                (true, Ok(proxy_parsed)) => {
                    let decode = |s: &str| cookies::decode_uri_component(s).unwrap_or_else(|| s.to_owned());
                    let auth = match &self.proxy_node {
                        Some(Some(ProxyNode { credentials: Some((user, pass)), .. })) => {
                            (!user.is_empty() || !pass.is_empty()).then(|| (user.clone(), pass.clone()))
                        }
                        _ => (!proxy_parsed.username().is_empty() || proxy_parsed.password().is_some()).then(|| {
                            (decode(proxy_parsed.username()), decode(proxy_parsed.password().unwrap_or_default()))
                        }),
                    };
                    proxy = Some(Proxy { url: proxy_parsed, auth });
                }
                _ => self.warn(&format!("Bad proxy url: {proxy_url}")),
            }
        }

        let (tls, servername) = match &self.tls {
            Some(tls) => (tls.config.clone(), tls.options.servername.clone()),
            None => {
                let reject = match guard.get("rejectUnauthorized") {
                    None => None,
                    Some(Variant::Bool(b)) => Some(*b),
                    Some(Variant::String(s)) if s.eq_ignore_ascii_case("true") => Some(true),
                    Some(Variant::String(s)) if s.eq_ignore_ascii_case("false") => Some(false),
                    Some(_) => {
                        self.warn("httpin.errors.rejectunauthorized-invalid");
                        None
                    }
                };
                let config = if reject == Some(false) {
                    tls_client::insecure_client_config()
                } else {
                    tls_client::default_client_config()
                };
                (Ok(config), None)
            }
        };

        let mut headers = headers.into_strings();
        // got sends its own `user-agent` first, unless the request has one.
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("user-agent")) {
            headers.insert(0, ("user-agent".to_owned(), GOT_USER_AGENT.to_owned()));
        }
        Ok(Some(Prepared {
            url,
            method,
            headers,
            body,
            jar,
            follow_redirects,
            timeout: Duration::from_millis(timeout),
            digest: auth,
            proxy,
            tls,
            servername,
        }))
    }

    /// `got(url, opts).then(...).catch(...)`.
    async fn request(&self, msg: MsgHandle, prepared: Prepared) -> crate::Result<()> {
        let url_text = prepared.url.clone();
        match self.perform(prepared).await {
            Ok(outcome) => {
                let warn_json = {
                    let mut guard = msg.write().await;
                    let headers = response_headers(&outcome.response.headers);
                    let set_cookie = headers.get("set-cookie").cloned();
                    guard.set("statusCode".to_owned(), Variant::Number(outcome.response.status.into()));
                    guard.set("responseUrl".to_owned(), Variant::String(outcome.url.to_string()));
                    guard.set("redirectList".to_owned(), Variant::Array(outcome.redirects));
                    guard.set("retry".to_owned(), Variant::Number(0.into()));
                    if let Some(set_cookie) = set_cookie {
                        guard.set("responseCookies".to_owned(), extract_cookies(&set_cookie));
                    }
                    let sum = js::hash_sum(&Variant::Object(headers.clone()));
                    let mut headers = headers;
                    headers.insert("x-node-red-request-node".to_owned(), Variant::String(sum));
                    guard.set("headers".to_owned(), Variant::Object(headers));
                    let body = outcome.response.body;
                    let (payload, warn_json) = match self.ret.as_str() {
                        "bin" => (Variant::Bytes(body), false),
                        ret => {
                            let mut text = String::from_utf8_lossy(&body).into_owned();
                            if ret == "obj" {
                                if outcome.response.status == 204 {
                                    text = "{}".to_owned();
                                }
                                match serde_json::from_str::<serde_json::Value>(&text) {
                                    Ok(value) => (Variant::from(value), false),
                                    Err(_) => (Variant::String(text), true),
                                }
                            } else {
                                (Variant::String(text), false)
                            }
                        }
                    };
                    guard.set("payload".to_owned(), payload);
                    warn_json
                };
                if warn_json {
                    self.warn("httpin.errors.json-error");
                }
                if self.count.fetch_sub(1, Ordering::SeqCst) == 1 {
                    self.status(None, None, None).await;
                }
                self.fan_out_one(Envelope { port: 0, msg }, CancellationToken::new()).await
            }
            Err(err) => {
                let timed_out = matches!(err.code.as_deref(), Some("ETIMEDOUT" | "ESOCKETTIMEDOUT"));
                if timed_out {
                    self.error("common.notification.errors.no-response".to_owned(), msg.clone()).await;
                    self.status(
                        Some(StatusFill::Red),
                        Some(StatusShape::Ring),
                        Some("common.notification.errors.no-response".to_owned()),
                    )
                    .await;
                } else {
                    self.error(err.to_string(), msg.clone()).await;
                    self.status(Some(StatusFill::Red), Some(StatusShape::Ring), err.code.clone()).await;
                }
                {
                    let mut guard = msg.write().await;
                    guard.set("payload".to_owned(), Variant::String(format!("{err} : {url_text}")));
                    match &err.code {
                        Some(code) => guard.set("statusCode".to_owned(), Variant::String(code.clone())),
                        None => {
                            guard.remove("statusCode");
                        }
                    }
                }
                self.count.fetch_sub(1, Ordering::SeqCst);
                if !self.senderr {
                    self.fan_out_one(Envelope { port: 0, msg }, CancellationToken::new()).await?;
                }
                Ok(())
            }
        }
    }

    /// got: send, follow redirects with the cookie jar, retry once on a digest challenge.
    async fn perform(&self, mut p: Prepared) -> Result<Outcome, HttpError> {
        let mut url =
            url::Url::parse(&p.url).map_err(|e| HttpError::request(e.to_string(), Some("ERR_INVALID_URL")))?;
        let mut redirects = Vec::new();
        let mut digest_sent = false;
        loop {
            let mut headers = p.headers.clone();
            let cookie = p.jar.header_for(&url);
            if !cookie.is_empty() {
                headers.push(("cookie".to_owned(), cookie));
            }
            if p.body.is_some() && !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("content-length")) {
                headers.push(("content-length".to_owned(), p.body.as_ref().map(Vec::len).unwrap_or(0).to_string()));
            }
            let tls = match (&p.tls, url.scheme()) {
                (Err(message), "https") => return Err(HttpError::request(message.clone(), None)),
                (Ok(config), _) => config.clone(),
                (Err(_), _) => tls_client::default_client_config(),
            };
            let route = client::Route {
                tls,
                servername: p.servername.as_deref(),
                proxy: p.proxy.as_ref(),
                insecure_parser: self.insecure_parser,
                pool: self.pool.as_ref(),
            };
            let req = client::Request { method: &p.method, url: &url, headers: &headers, body: p.body.as_deref() };
            let response =
                tokio::time::timeout(p.timeout, client::send(&req, &route)).await.map_err(|_| HttpError {
                    name: "TimeoutError",
                    message: format!("Timeout awaiting 'request' for {}ms", p.timeout.as_millis()),
                    code: Some("ETIMEDOUT".to_owned()),
                })??;
            let set_cookies: Vec<&str> = response
                .headers
                .iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
                .map(|(_, v)| v.as_str())
                .collect();
            for set_cookie in &set_cookies {
                p.jar.set(set_cookie, &url);
            }

            if response.status == 401
                && !digest_sent
                && let Some(creds) = &p.digest
            {
                let challenge = response.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("www-authenticate"));
                if let Some((_, challenge)) = challenge {
                    let mut path = url.path().to_owned();
                    if let Some(query) = url.query() {
                        path.push('?');
                        path.push_str(query);
                    }
                    let undefined = |v: &Option<String>| v.clone().unwrap_or_else(|| "undefined".to_owned());
                    match digest::build_header(
                        &undefined(&creds.user),
                        &undefined(&creds.password),
                        &p.method,
                        &path,
                        challenge,
                    ) {
                        Ok(value) => {
                            p.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("authorization"));
                            p.headers.push(("authorization".to_owned(), value));
                        }
                        Err(e) => {
                            self.warn(&format!("Digest authentication failed: {e}"));
                            return Ok(Outcome { response, url, redirects });
                        }
                    }
                }
                digest_sent = true;
                continue;
            }

            let location =
                response.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("location")).map(|(_, v)| v.clone());
            if let Some(location) = location.filter(|_| p.follow_redirects && REDIRECT_CODES.contains(&response.status))
            {
                if redirects.len() >= MAX_REDIRECTS {
                    return Err(HttpError {
                        name: "MaxRedirectsError",
                        message: format!("Redirected {MAX_REDIRECTS} times. Aborting."),
                        code: Some("ERR_TOO_MANY_REDIRECTS".to_owned()),
                    });
                }
                let next =
                    url.join(&location).map_err(|e| HttpError::request(e.to_string(), Some("ERR_INVALID_URL")))?;
                if next.scheme() != "http" && next.scheme() != "https" {
                    return Err(HttpError::request(format!("Cannot redirect to {next}"), None));
                }
                if response.status == 303 && p.method != "GET" && p.method != "HEAD" {
                    p.method = "GET".to_owned();
                    p.body = None;
                    p.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("content-length"));
                }
                if next.host_str() != url.host_str() || next.port_or_known_default() != url.port_or_known_default() {
                    p.headers.retain(|(n, _)| {
                        !["host", "cookie", "authorization"].iter().any(|h| n.eq_ignore_ascii_case(h))
                    });
                }
                let mut info = VariantObjectMap::new();
                info.insert("location".to_owned(), Variant::String(location));
                if !set_cookies.is_empty() {
                    let list = set_cookies.iter().map(|c| Variant::String((*c).to_owned())).collect();
                    info.insert("cookies".to_owned(), extract_cookies(&Variant::Array(list)));
                }
                redirects.push(Variant::Object(info));
                url = next;
                continue;
            }
            return Ok(Outcome { response, url, redirects });
        }
    }
}

fn js_set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

struct Prepared {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    jar: cookies::Jar,
    follow_redirects: bool,
    timeout: Duration,
    digest: Option<HttpRequestCredentials>,
    proxy: Option<Proxy>,
    tls: Result<Arc<rustls::ClientConfig>, String>,
    servername: Option<String>,
}

struct Outcome {
    response: client::Response,
    url: url::Url,
    redirects: Vec<Variant>,
}

/// `opts.headers`: an object whose keys keep their insertion order and case.
#[derive(Default)]
struct Headers {
    entries: Vec<(String, Variant)>,
    ct_set: String,
    cl_set: String,
}

impl Headers {
    /// `normaliseKnownHeader`: `content-type` and `content-length` are kept in lower case, and
    /// the case the user gave is restored at the end.
    fn normalise_known(&mut self, name: &str) -> String {
        let lower = name.to_lowercase();
        match lower.as_str() {
            "content-type" => {
                self.ct_set = name.to_owned();
                lower
            }
            "content-length" => {
                self.cl_set = name.to_owned();
                lower
            }
            _ => name.to_owned(),
        }
    }

    /// `updateHeader`: replace every key equal but for the case. A falsy value removes it.
    fn update(&mut self, name: &str, value: Option<Variant>) {
        self.entries.retain(|(n, _)| n.to_lowercase() != name.to_lowercase());
        if let Some(value) = value.filter(js::truthy) {
            self.entries.push((name.to_owned(), value));
        }
    }

    /// `opts.headers[name] = value`.
    fn set(&mut self, name: &str, value: String) {
        match self.entries.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = Variant::String(value),
            None => self.entries.push((name.to_owned(), Variant::String(value))),
        }
    }

    /// `opts.headers[name]`, with the exact name.
    fn get(&self, name: &str) -> Option<Variant> {
        self.entries.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    }

    fn remove(&mut self, name: &str) {
        self.entries.retain(|(n, _)| n != name);
    }

    /// "revert to user supplied Capitalisation if needed".
    fn restore_case(&mut self) {
        for (lower, set) in [("content-type", self.ct_set.clone()), ("content-length", self.cl_set.clone())] {
            let set = if set.is_empty() {
                if lower == "content-type" { "Content-Type".to_owned() } else { "Content-Length".to_owned() }
            } else {
                set
            };
            if set != lower
                && let Some(value) = self.get(lower)
            {
                self.remove(lower);
                self.entries.push((set, value));
            }
        }
    }

    /// One header line per value: an array gives several lines, as in Node.js.
    fn into_strings(self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (name, value) in self.entries {
            match value {
                Variant::Array(items) => out.extend(items.iter().map(|v| (name.clone(), js::string(v)))),
                other => out.push((name, js::string(&other))),
            }
        }
        out
    }
}

impl Headers {
    fn default_names() -> Self {
        Headers { entries: Vec::new(), ct_set: "Content-Type".to_owned(), cl_set: "Content-Length".to_owned() }
    }
}

/// The response headers as Node.js `IncomingMessage.headers`: lower-case names, `set-cookie` as
/// an array, duplicates joined with ", " except the headers Node.js keeps only once.
fn response_headers(raw: &[(String, String)]) -> VariantObjectMap {
    const SINGLE: [&str; 18] = [
        "age",
        "authorization",
        "content-length",
        "content-type",
        "etag",
        "expires",
        "from",
        "host",
        "if-modified-since",
        "if-unmodified-since",
        "last-modified",
        "location",
        "max-forwards",
        "proxy-authorization",
        "referer",
        "retry-after",
        "server",
        "user-agent",
    ];
    let mut out = VariantObjectMap::new();
    for (name, value) in raw {
        let name = name.to_lowercase();
        match out.get_mut(&name) {
            None if name == "set-cookie" => {
                out.insert(name, Variant::Array(vec![Variant::String(value.clone())]));
            }
            None => {
                out.insert(name, Variant::String(value.clone()));
            }
            Some(Variant::Array(items)) => items.push(Variant::String(value.clone())),
            Some(_) if SINGLE.contains(&name.as_str()) => {}
            Some(Variant::String(existing)) => {
                let separator = if name == "cookie" { "; " } else { ", " };
                existing.push_str(separator);
                existing.push_str(value);
            }
            Some(_) => {}
        }
    }
    out
}

/// `extractCookies(setCookie)`: each cookie, with its attributes and its `value`.
fn extract_cookies(set_cookie: &Variant) -> Variant {
    let mut out = VariantObjectMap::new();
    let Variant::Array(items) = set_cookie else {
        return Variant::Object(out);
    };
    for item in items {
        let Variant::String(text) = item else { continue };
        let Some(eq) = text.find('=') else { continue };
        let key = text[..eq].trim();
        if key.is_empty() {
            continue;
        }
        let mut parsed = cookies::parse(text, true);
        let value = parsed.shift_remove(key).unwrap_or_default();
        let mut cookie: VariantObjectMap = parsed.into_iter().map(|(k, v)| (k, Variant::String(v))).collect();
        cookie.insert("value".to_owned(), Variant::String(value));
        out.insert(key.to_owned(), Variant::Object(cookie));
    }
    Variant::Object(out)
}

/// The query string fix of upstream: a `%` that does not start an escape becomes `%25`.
fn escape_stray_percent(url: &str) -> String {
    let Some((host_path, query)) = url.split_once('?') else {
        return url.to_owned();
    };
    if query.is_empty() {
        return url.to_owned();
    }
    let bytes = query.as_bytes();
    let mut out = String::with_capacity(query.len());
    for (i, ch) in query.char_indices() {
        if ch == '%'
            && !(bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit))
        {
            out.push_str("%25");
        } else {
            out.push(ch);
        }
    }
    format!("{host_path}?{out}")
}

/// The characters that mustache.js escapes and the mustache crate does not, each with a
/// private-use marker that stands for it in the data during the render.
const JS_ONLY_ESCAPES: [(char, &str, char); 3] =
    [('/', "&#x2F;", '\u{E000}'), ('`', "&#x60;", '\u{E001}'), ('=', "&#x3D;", '\u{E002}')];
/// The bounds of the output of an unescaped tag (`{{{name}}}`, `{{& name}}`).
const RAW_OPEN: char = '\u{E003}';
const RAW_CLOSE: char = '\u{E004}';

/// The data of a render: the markers in the strings, and the numbers as JavaScript writes them.
fn mustache_data(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(text) => Value::String(
            text.chars()
                .map(|c| JS_ONLY_ESCAPES.iter().find(|(ch, _, _)| *ch == c).map(|(_, _, m)| *m).unwrap_or(c))
                .collect(),
        ),
        // A float that is not an integer, or a large one: `String(number)` (it is truthy anyway).
        Value::Number(n) if n.as_i64().is_none() && n.as_u64().is_none() => Value::String(js::number_string(&n)),
        Value::Array(items) => Value::Array(items.into_iter().map(mustache_data).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, mustache_data(v))).collect()),
        other => other,
    }
}

/// `mustache.render(nodeUrl, msg)`, with the escape table of mustache.js: an escaped tag also
/// escapes `/`, `` ` `` and `=`.
fn render_mustache(template: &str, msg: &Msg) -> String {
    let render = |template: &str, data: serde_json::Value| {
        let data = mustache::to_data(data).ok()?;
        mustache::compile_str(template).ok()?.render_data_to_string(&data).ok()
    };
    let Ok(data) = serde_json::to_value(msg) else {
        return template.to_owned();
    };
    // A template with its own delimiters or with the markers: the escape of the crate only.
    if template.contains("{{=") || template.chars().any(|c| ('\u{E000}'..='\u{E004}').contains(&c)) {
        return render(template, data).unwrap_or_else(|| template.to_owned());
    }
    let raw_tags = regex::Regex::new(r"\{\{\{[^}]*\}\}\}|\{\{&[^}]*\}\}").expect("regex");
    let marked = raw_tags.replace_all(template, |c: &regex::Captures| format!("{RAW_OPEN}{}{RAW_CLOSE}", &c[0]));
    let Some(rendered) = render(&marked, mustache_data(data)) else {
        return template.to_owned();
    };
    let mut out = String::with_capacity(rendered.len());
    let mut raw = false;
    for c in rendered.chars() {
        match c {
            RAW_OPEN => raw = true,
            RAW_CLOSE => raw = false,
            _ => match JS_ONLY_ESCAPES.iter().find(|(_, _, m)| *m == c) {
                Some((ch, _, _)) if raw => out.push(*ch),
                Some((_, entity, _)) => out.push_str(entity),
                None => out.push(c),
            },
        }
    }
    out
}

#[async_trait::async_trait]
impl FlowNodeBehavior for HttpRequestNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let cancel = stop_token.clone();
            with_uow(self.as_ref(), cancel.child_token(), |node, msg| async move { node.handle(msg).await }).await;
        }
        self.status(None, None, None).await;
    }
}

// Credential fields, as `registerType` declares them in `21-httprequest.js`.
inventory::submit! {
    crate::runtime::credentials::CredentialsDefinition { type_name: "http request", fields: &[("user", "text"), ("password", "password")] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stray_percent_signs_are_escaped() {
        assert_eq!(escape_stray_percent("http://a/b?a=hello%20there&b=20%"), "http://a/b?a=hello%20there&b=20%25");
        assert_eq!(escape_stray_percent("http://a/b%zz"), "http://a/b%zz");
    }

    #[test]
    fn mustache_escapes_as_mustache_js() {
        let mut msg = Msg::default();
        msg.set("payload".to_owned(), Variant::String("a/b=c`d&e".into()));
        msg.set("n".to_owned(), Variant::Number(serde_json::Number::from_f64(1e21).unwrap()));
        assert_eq!(render_mustache("http://x/{{payload}}", &msg), "http://x/a&#x2F;b&#x3D;c&#x60;d&amp;e");
        assert_eq!(render_mustache("http://x/{{{payload}}}", &msg), "http://x/a/b=c`d&e");
        assert_eq!(render_mustache("http://x/{{& payload}}?n={{n}}", &msg), "http://x/a/b=c`d&e?n=1e+21");
    }

    #[test]
    fn response_headers_follow_node() {
        let raw = vec![
            ("Set-Cookie".to_owned(), "a=1".to_owned()),
            ("set-cookie".to_owned(), "b=2".to_owned()),
            ("X-A".to_owned(), "1".to_owned()),
            ("x-a".to_owned(), "2".to_owned()),
            ("Content-Type".to_owned(), "text/plain".to_owned()),
            ("content-type".to_owned(), "text/html".to_owned()),
        ];
        let headers = response_headers(&raw);
        assert_eq!(
            headers["set-cookie"],
            Variant::Array(vec![Variant::String("a=1".into()), Variant::String("b=2".into())])
        );
        assert_eq!(headers["x-a"], Variant::String("1, 2".into()));
        assert_eq!(headers["content-type"], Variant::String("text/plain".into()));
    }
}
