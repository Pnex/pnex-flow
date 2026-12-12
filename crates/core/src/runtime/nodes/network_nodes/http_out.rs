//! The `http response` node (upstream `HTTPOut` of `21-httpin.js`), with the parts of express
//! `res.set`, `res.cookie`, `res.jsonp` and `res.send` that it uses.

use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use serde::Deserialize;

use super::http_request::{cookies, js};
use crate::runtime::flow::Flow;
use crate::runtime::http_registry::{HttpRequestSession, HttpResponse};
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug)]
#[flow_node("http response", red_name = "httpin")]
struct HttpOutNode {
    base: BaseFlowNodeState,
    config: HttpOutNodeConfig,
}

impl HttpOutNode {
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let http_config = HttpOutNodeConfig::deserialize(&config.rest)?;
        Ok(Box::new(HttpOutNode { base: state, config: http_config }))
    }
}

#[derive(Deserialize, Debug, Clone)]
struct HttpOutNodeConfig {
    /// `parseInt(n.statusCode)`: `0` or not a number is "not set".
    #[serde(rename = "statusCode", default)]
    status_code: Option<serde_json::Value>,
    #[serde(default)]
    headers: VariantObjectMap,
}

impl HttpOutNodeConfig {
    fn status_code(&self) -> Option<u16> {
        self.status_code.as_ref().and_then(|v| parse_int(&Variant::from(v.clone())))
    }
}

/// `parseInt(value)`, `None` for `NaN` and `0` (the falsy results).
fn parse_int(value: &Variant) -> Option<u16> {
    let text = js::string(value);
    let text = text.trim_start();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let n: i64 = digits[..end].parse().ok()?;
    u16::try_from(sign * n).ok().filter(|n| *n != 0)
}

/// The headers of an express response: `set` replaces, `append` adds.
#[derive(Default)]
struct Headers(Vec<(String, String)>);

impl Headers {
    fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }
    /// Express `res.set(field, value)`: a `Content-Type` without a charset gets the one of its type.
    fn set(&mut self, name: &str, values: Vec<String>) {
        self.remove(name);
        for mut value in values {
            if name.eq_ignore_ascii_case("content-type") && !value.to_ascii_lowercase().contains("charset") {
                let media = value.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                if media.starts_with("text/") || media == "application/json" || media == "application/javascript" {
                    value.push_str("; charset=utf-8");
                }
            }
            self.0.push((name.to_owned(), value));
        }
    }
    fn append(&mut self, name: &str, value: String) {
        self.0.push((name.to_owned(), value));
    }
}

/// `String(value)` of a header, or each item of an array.
fn header_values(value: &Variant) -> Vec<String> {
    match value {
        Variant::Array(items) => items.iter().map(js::string).collect(),
        other => vec![js::string(other)],
    }
}

/// `JSON.stringify(value)`.
fn json_stringify(value: &Variant, out: &mut String) {
    match value {
        Variant::Null | Variant::NonFinite(_) => out.push_str("null"),
        Variant::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Variant::Number(n) => out.push_str(&js::number_string(n)),
        Variant::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Variant::Date(d) => {
            let date: chrono::DateTime<chrono::Utc> = (*d).into();
            out.push_str(&format!("\"{}\"", date.format("%Y-%m-%dT%H:%M:%S%.3fZ")));
        }
        Variant::Regexp(_) | Variant::Error(_) => out.push_str("{}"),
        Variant::Bytes(bytes) => {
            out.push_str("{\"type\":\"Buffer\",\"data\":[");
            out.push_str(&bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(","));
            out.push_str("]}");
        }
        Variant::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_stringify(item, out);
            }
            out.push(']');
        }
        Variant::Object(map) => {
            out.push('{');
            for (i, (k, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                json_stringify(v, out);
            }
            out.push('}');
        }
    }
}

/// The `Date` of a cookie option, as `toUTCString`.
fn utc_string(time: std::time::SystemTime) -> String {
    httpdate::fmt_http_date(time)
}

/// Express `res.cookie(name, value, options)`.
fn cookie(name: &str, value: &Variant, options: Option<&VariantObjectMap>) -> Result<String, String> {
    let val = match value {
        Variant::Object(_) | Variant::Array(_) | Variant::Null | Variant::Bytes(_) => {
            let mut text = "j:".to_owned();
            json_stringify(value, &mut text);
            text
        }
        other => js::string(other),
    };
    let mut text = cookies::serialize(name, &val, true)?;
    let opt = |key: &str| options.and_then(|o| o.get(key)).filter(|v| !matches!(v, Variant::Null));
    let truthy = |key: &str| opt(key).is_some_and(js::truthy);
    let mut expires = match opt("expires") {
        Some(Variant::Date(d)) => Some(*d),
        Some(_) => return Err("option expires is invalid".into()),
        None => None,
    };
    if let Some(max_age) = opt("maxAge") {
        let ms = js::number(max_age);
        if !ms.is_nan() {
            let now = std::time::SystemTime::now();
            expires = Some(if ms >= 0.0 {
                now + std::time::Duration::from_millis(ms as u64)
            } else {
                now - std::time::Duration::from_millis((-ms) as u64)
            });
            text.push_str(&format!("; Max-Age={}", (ms / 1000.0).floor()));
        } else {
            return Err("option maxAge is invalid".into());
        }
    }
    if truthy("domain") {
        text.push_str(&format!("; Domain={}", js::string(opt("domain").expect("truthy"))));
    }
    match opt("path") {
        Some(path) if js::truthy(path) => text.push_str(&format!("; Path={}", js::string(path))),
        Some(_) => {}
        None => text.push_str("; Path=/"),
    }
    if let Some(time) = expires {
        text.push_str(&format!("; Expires={}", utc_string(time)));
    }
    if truthy("httpOnly") {
        text.push_str("; HttpOnly");
    }
    if truthy("secure") {
        text.push_str("; Secure");
    }
    if truthy("partitioned") {
        text.push_str("; Partitioned");
    }
    if truthy("priority") {
        match js::string(opt("priority").expect("truthy")).to_lowercase().as_str() {
            "low" => text.push_str("; Priority=Low"),
            "medium" => text.push_str("; Priority=Medium"),
            "high" => text.push_str("; Priority=High"),
            _ => return Err("option priority is invalid".into()),
        }
    }
    if truthy("sameSite") {
        match opt("sameSite").expect("truthy") {
            Variant::Bool(true) => text.push_str("; SameSite=Strict"),
            other => match js::string(other).to_lowercase().as_str() {
                "lax" => text.push_str("; SameSite=Lax"),
                "strict" => text.push_str("; SameSite=Strict"),
                "none" => text.push_str("; SameSite=None"),
                _ => return Err("option sameSite is invalid".into()),
            },
        }
    }
    Ok(text)
}

/// The weak ETag of express (`etag` package): length and SHA-1 of the body.
fn weak_etag(body: &[u8]) -> String {
    use base64::Engine as _;
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA1_FOR_LEGACY_USE_ONLY, body);
    let hash = base64::engine::general_purpose::STANDARD.encode(digest.as_ref());
    format!("W/\"{:x}-{}\"", body.len(), &hash[..27])
}

/// The npm `fresh` package: the request has the current version of the response.
fn fresh(req_headers: Option<&VariantObjectMap>, headers: &Headers) -> bool {
    let header = |name: &str| req_headers.and_then(|h| h.get(name)).and_then(|v| v.as_str());
    let (none_match, modified_since) = (header("if-none-match"), header("if-modified-since"));
    if none_match.is_none() && modified_since.is_none() {
        return false;
    }
    if header("cache-control").is_some_and(|c| c.split(',').any(|d| d.trim() == "no-cache")) {
        return false;
    }
    if let Some(none_match) = none_match.filter(|n| *n != "*") {
        let Some(etag) = headers.get("etag") else { return false };
        let strip = |t: &str| t.trim().trim_start_matches("W/").to_owned();
        if !none_match.split(',').any(|t| strip(t) == strip(etag)) {
            return false;
        }
    }
    if let Some(since) = modified_since {
        let last = headers.get("last-modified").and_then(|l| httpdate::parse_http_date(l).ok());
        match (last, httpdate::parse_http_date(since).ok()) {
            (Some(last), Some(since)) if last <= since => {}
            _ => return false,
        }
    }
    true
}

impl HttpOutNode {
    async fn handle_response(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        let mut guard = msg.write().await;
        let Some(msg_id) = guard
            .get("res")
            .and_then(Variant::as_object)
            .and_then(|res| res.get("_msgid"))
            .and_then(Variant::as_str)
            .map(str::to_owned)
        else {
            drop(guard);
            self.publish_node_log("WARN", "No response object".into());
            return Ok(());
        };

        let mut headers = Headers::default();
        let mut set: VariantObjectMap = self.config.headers.clone();
        // A message from an `http request` node: its unchanged response headers are not sent.
        if let Some(Variant::Object(msg_headers)) = guard.get_mut("headers")
            && let Some(sum) = msg_headers.shift_remove("x-node-red-request-node")
            && sum.as_str() == Some(js::hash_sum(&Variant::Object(msg_headers.clone())).as_str())
        {
            guard.remove("headers");
        }
        if let Some(Variant::Object(msg_headers)) = guard.get("headers") {
            for (name, value) in msg_headers {
                if !set.contains_key(name) {
                    set.insert(name.clone(), value.clone());
                }
            }
        }
        for (name, value) in &set {
            headers.set(name, header_values(value));
        }

        if let Some(Variant::Object(cookies)) = guard.get("cookies") {
            for (name, value) in cookies {
                let options = value.as_object();
                let line = match value {
                    Variant::Null => cookie(name, &Variant::String(String::new()), Some(&clear_options(None))),
                    Variant::Object(o) if matches!(o.get("value"), Some(Variant::Null)) => {
                        cookie(name, &Variant::String(String::new()), Some(&clear_options(options)))
                    }
                    Variant::Object(o) => cookie(name, o.get("value").unwrap_or(&Variant::Null), options),
                    other => cookie(name, other, None),
                };
                match line {
                    Ok(line) => headers.append("Set-Cookie", line),
                    Err(e) => {
                        drop(guard);
                        self.report_error(format!("TypeError: {e}"), msg, cancel).await;
                        return Ok(());
                    }
                }
            }
        }

        let status = self.config.status_code().or_else(|| guard.get("statusCode").and_then(parse_int)).unwrap_or(200);
        let req = guard.get("req").and_then(Variant::as_object);
        let req_headers = req.and_then(|r| r.get("headers")).and_then(Variant::as_object);
        let method = req.and_then(|r| r.get("method")).and_then(Variant::as_str).unwrap_or("GET").to_owned();
        let payload = guard.get("payload");
        let body: Option<Vec<u8>> = match payload {
            // `res.jsonp(payload)`
            Some(
                value
                @ (Variant::Object(_) | Variant::Array(_) | Variant::Null | Variant::Date(_) | Variant::Regexp(_)),
            )
            | Some(value @ Variant::Error(_)) => {
                let mut body = String::new();
                json_stringify(value, &mut body);
                if headers.get("content-type").is_none() {
                    headers.set("X-Content-Type-Options", vec!["nosniff".into()]);
                    headers.set("Content-Type", vec!["application/json".into()]);
                }
                let callback =
                    req.and_then(|r| r.get("query")).and_then(Variant::as_object).and_then(|q| q.get("callback"));
                let callback = match callback {
                    Some(Variant::Array(items)) => items.first().and_then(Variant::as_str),
                    Some(other) => other.as_str(),
                    None => None,
                }
                .filter(|c| !c.is_empty());
                if let Some(callback) = callback {
                    headers.set("X-Content-Type-Options", vec!["nosniff".into()]);
                    headers.set("Content-Type", vec!["text/javascript".into()]);
                    let callback: String =
                        callback.chars().filter(|c| c.is_alphanumeric() || "[]_$.".contains(*c)).collect();
                    let body = body.replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029");
                    Some(format!("/**/ typeof {callback} === 'function' && {callback}({body});").into_bytes())
                } else {
                    Some(body.into_bytes())
                }
            }
            Some(Variant::Bytes(bytes)) => {
                if headers.get("content-type").is_none() {
                    headers.set("Content-Type", vec!["application/octet-stream".into()]);
                }
                Some(bytes.clone())
            }
            Some(Variant::String(_)) | Some(Variant::Number(_)) | Some(Variant::NonFinite(_)) => {
                let text = js::string(payload.expect("payload"));
                match headers.get("content-type").map(str::to_owned) {
                    None => headers.set("Content-Type", vec!["text/html; charset=utf-8".into()]),
                    Some(t) if !t.to_ascii_lowercase().contains("charset") => {
                        headers.set("Content-Type", vec![format!("{t}; charset=utf-8")])
                    }
                    Some(_) => {}
                }
                Some(text.into_bytes())
            }
            Some(Variant::Bool(b)) => {
                // Upstream `Buffer.byteLength(true)` throws.
                let text = format!(
                    "TypeError [ERR_INVALID_ARG_TYPE]: The \"string\" argument must be of type string or an instance of Buffer or ArrayBuffer. Received type boolean ({b})"
                );
                drop(guard);
                self.report_error(text, msg, cancel).await;
                return Ok(());
            }
            None => None,
        };

        let mut status = status;
        let mut body = body.unwrap_or_default();
        if payload.is_some() {
            headers.set("Content-Length", vec![body.len().to_string()]);
            if headers.get("etag").is_none() {
                headers.set("ETag", vec![weak_etag(&body)]);
            }
            let cacheable =
                matches!(method.as_str(), "GET" | "HEAD") && ((200..300).contains(&status) || status == 304);
            if cacheable && fresh(req_headers, &headers) {
                status = 304;
            }
        } else if headers.get("content-length").is_none() {
            headers.set("Content-Length", vec!["0".into()]);
        }
        if status == 204 || status == 304 {
            for name in ["Content-Type", "Content-Length", "Transfer-Encoding"] {
                headers.remove(name);
            }
            body.clear();
        }
        drop(guard);

        let response = HttpResponse { status_code: status, headers: headers.0, body };
        let delivered = self
            .engine()
            .and_then(|engine| engine.request_sessions().take::<HttpRequestSession>(&msg_id))
            .map(|session| session.respond(response).is_ok())
            .unwrap_or(false);
        if !delivered {
            log::debug!("http response: the request of message {msg_id} is closed");
        }
        Ok(())
    }
}

/// Express `res.clearCookie(name, options)`: `{expires: new Date(1), path: '/'}` under the options.
fn clear_options(options: Option<&VariantObjectMap>) -> VariantObjectMap {
    let mut out = VariantObjectMap::new();
    out.insert("expires".into(), Variant::Date(std::time::UNIX_EPOCH + std::time::Duration::from_millis(1)));
    out.insert("path".into(), Variant::String("/".into()));
    for (k, v) in options.into_iter().flatten() {
        if k != "value" {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

#[async_trait::async_trait]
impl FlowNodeBehavior for HttpOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let cancel = stop_token.clone();
            with_uow(
                self.as_ref(),
                stop_token.clone(),
                |node, msg| async move { node.handle_response(msg, cancel).await },
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn express_cookies_and_etag() {
        assert_eq!(cookie("a", &Variant::String("b c".into()), None).unwrap(), "a=b%20c; Path=/");
        let mut options = VariantObjectMap::new();
        options.insert("httpOnly".into(), Variant::Bool(true));
        options.insert("path".into(), Variant::String("/x".into()));
        assert_eq!(cookie("a", &Variant::String("b".into()), Some(&options)).unwrap(), "a=b; Path=/x; HttpOnly");
        let cleared = cookie("a", &Variant::String(String::new()), Some(&clear_options(None))).unwrap();
        assert_eq!(cleared, "a=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(weak_etag(b""), "W/\"0-2jmj7l5rSw0yVb/vlWAYkK/YBwk\"");
        assert_eq!(parse_int(&Variant::String("404abc".into())), Some(404));
        assert_eq!(parse_int(&Variant::String("x".into())), None);
    }
}
