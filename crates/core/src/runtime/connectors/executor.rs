//! The Executor: it runs an Operation of a Manifest (`docs/architecture/connectors.md` §3.2).

use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::account::AccountNode;
use super::error;
use super::manifest::{
    BodyType, Field, Kind, Manifest, Next, Operation, Pagination, Place, Request, ResponseType, insert, lookup,
};
use crate::PnexFlowError;
use crate::runtime::model::Variant;
use crate::runtime::nodes::network_nodes::http_request;
use crate::runtime::nodes::parser_nodes::xml::{Xml2jsOptions, xml_to_variant};

pub(super) const USER_AGENT: &str = concat!("pnex-flow/", env!("CARGO_PKG_VERSION"));
/// The time for one HTTP exchange.
pub(super) const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 5;
/// The first try and the repeats after a rate limit.
const MAX_TRIES: u32 = 4;
/// A service that asks for a longer wait gives an error: the node would block its input.
const MAX_WAIT: u64 = 60;
/// A service that never ends its list.
const MAX_PAGES: usize = 1000;

/// Tells the user that the node waits, with the seconds.
pub(super) type OnWait<'a> = &'a (dyn Fn(u64) -> futures_util::future::BoxFuture<'a, ()> + Send + Sync);

pub(super) struct Executor<'a> {
    pub account: &'a AccountNode,
    pub operation: &'a Operation,
    pub stop: &'a CancellationToken,
    pub on_wait: OnWait<'a>,
}

/// A request without its path and its credentials.
#[derive(Default, Clone)]
struct Parts {
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Map<String, Value>,
    /// The whole body: JSON, or the bytes of a file as Base64.
    content: Option<Value>,
    filename: Option<String>,
}

struct Reply {
    headers: Vec<(String, String)>,
    body: Value,
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Percent-encode all but the unreserved characters (RFC 3986 §2.3) and `keep`.
pub(super) fn encode(text: &str, keep: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) || keep.as_bytes().contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A value of the path. The URL parser removes a `.` or `..` segment, so such a value would call
/// another URL.
fn encode_path(name: &str, slashes: bool, value: &str) -> crate::Result<String> {
    if value.is_empty() || value.split('/').any(|segment| segment == "." || segment == "..") {
        return Err(error(format!("field `{}`: `{value}` is not permitted in a path", name)));
    }
    Ok(encode(value, if slashes { "/" } else { "" }))
}

pub(super) fn text_of(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// The value of a header. JSON has only ASCII characters there.
fn header_text(value: &Value) -> String {
    if !value.is_object() {
        return text_of(value);
    }
    let mut out = String::new();
    for c in value.to_string().chars() {
        if c.is_ascii() && c != '\x7f' {
            out.push(c);
        } else {
            c.encode_utf16(&mut [0; 2]).iter().for_each(|unit| out.push_str(&format!("\\u{unit:04x}")));
        }
    }
    out
}

/// The pairs of a form. An object in an object is `a[b]`, a list is `a[0]`.
fn form_pairs(name: String, value: &Value, pairs: &mut Vec<(String, String)>) {
    match value {
        Value::Object(items) => {
            items.iter().for_each(|(key, item)| form_pairs(format!("{name}[{key}]"), item, pairs));
        }
        Value::Array(items) => {
            items.iter().enumerate().for_each(|(i, item)| form_pairs(format!("{name}[{i}]"), item, pairs));
        }
        value => pairs.push((name, text_of(value))),
    }
}

/// The value of a `file` field ([`super::node::convert`] made it).
fn bytes_of(value: &Value) -> crate::Result<Vec<u8>> {
    use base64::Engine as _;
    Ok(base64::engine::general_purpose::STANDARD.decode(value.as_str().unwrap_or_default())?)
}

/// The path of a trigger request.
pub(super) fn template_path(path: &str, values: &Map<String, Value>) -> crate::Result<String> {
    let mut path = path.to_owned();
    for (name, value) in values {
        let place = format!("{{{name}}}");
        if path.contains(&place) {
            path = path.replace(&place, &encode_path(name, false, &text_of(value))?);
        }
    }
    if path.contains('{') {
        return Err(error(format!("a value of the path `{path}` is missing")));
    }
    Ok(path)
}

/// The JSON of a template, or `None` for a `{name}` without a value.
fn fill(template: &Value, values: &Map<String, Value>) -> Option<Value> {
    match template {
        Value::String(text) => match text.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
            Some(name) => values.get(name).filter(|value| !value.is_null()).cloned(),
            None => Some(template.clone()),
        },
        Value::Array(items) => Some(items.iter().filter_map(|item| fill(item, values)).collect()),
        Value::Object(items) => Some(Value::Object(fill_object(items, values))),
        value => Some(value.clone()),
    }
}

pub(super) fn fill_object(template: &Map<String, Value>, values: &Map<String, Value>) -> Map<String, Value> {
    template.iter().filter_map(|(name, item)| Some((name.clone(), fill(item, values)?))).collect()
}

/// The mark that Azure puts before its XML.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// An XML response as JSON: see [`ResponseType::Xml`].
fn xml(body: &[u8]) -> crate::Result<Value> {
    let body = body.strip_prefix(BOM).unwrap_or(body);
    let options = Xml2jsOptions { explicit_array: false, explicit_root: false, ..Default::default() };
    Ok(serde_json::to_value(xml_to_variant(std::str::from_utf8(body)?, &options)?)?)
}

/// The service answered with this HTTP status: the cause of an error.
#[derive(Debug, thiserror::Error)]
#[error("HTTP {0}")]
pub(super) struct Refused(pub u16);

/// The seconds of a `Retry-After` header: a number or a date.
fn retry_after(value: &str) -> Option<u64> {
    let value = value.trim();
    value.parse().ok().or_else(|| {
        let date = httpdate::parse_http_date(value).ok()?;
        Some(date.duration_since(std::time::SystemTime::now()).map_or(0, |d| d.as_secs() + 1))
    })
}

/// The `rel="next"` URL of a `Link` header. Sentry gives one on its last page too, with `results="false"`.
fn next_link(headers: &[(String, String)]) -> Option<&str> {
    headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("link")).find_map(|(_, value)| {
        value.split('<').skip(1).find_map(|link| {
            let (url, params) = link.split_once('>')?;
            let has = |wanted: &[&str]| params.split([';', ',']).any(|p| wanted.contains(&p.trim()));
            (has(&["rel=\"next\"", "rel=next"]) && !has(&["results=\"false\""])).then_some(url)
        })
    })
}

impl Executor<'_> {
    fn manifest(&self) -> &Manifest {
        &self.account.manifest
    }

    fn fail(&self, text: impl std::fmt::Display) -> anyhow::Error {
        error(format!("{}: {text}", self.manifest().name))
    }

    /// Run a request of a trigger: `values` are the `{name}` of its templates.
    pub async fn run_template(
        &self,
        request: &Request,
        values: &Map<String, Value>,
        limit: Option<usize>,
    ) -> crate::Result<Value> {
        let path = template_path(&request.path, values)?;
        let query = fill_object(&request.query, values).into_iter().map(|(name, value)| (name, text_of(&value)));
        let parts = Parts { query: query.collect(), body: fill_object(&request.body, values), ..Default::default() };
        self.send(&path, parts, limit).await
    }

    /// Run the Operation with the values of its fields. The result is `msg.payload`.
    pub async fn run(&self, values: &[(&Field, Value)], limit: Option<usize>) -> crate::Result<Value> {
        let mut path = self.operation.path.clone();
        let operation = self.operation;
        let mut parts = Parts {
            query: operation.query.iter().map(|(name, value)| (name.clone(), value.clone())).collect(),
            headers: operation.headers.iter().map(|(name, value)| (name.clone(), value.clone())).collect(),
            body: operation.body.clone(),
            ..Default::default()
        };
        let mut headers = Map::new();
        for (field, value) in values {
            match field.place {
                Place::Path => {
                    let value = encode_path(&field.name, field.slashes, &text_of(value))?;
                    path = path.replace(&format!("{{{}}}", field.name), &value);
                }
                Place::Query => parts.query.push((field.key().to_owned(), text_of(value))),
                Place::Body => insert(&mut parts.body, field.key(), value.clone()),
                Place::Content => parts.content = Some(value.clone()),
                Place::Header => insert(&mut headers, field.key(), value.clone()),
                Place::Filename => {
                    let name = text_of(value);
                    if name.contains(|c: char| c.is_control() || c == '"') {
                        return Err(error(format!("field `{}`: a character is not permitted", field.name)));
                    }
                    parts.filename = Some(name);
                }
                Place::Unset => unreachable!("the Manifest check refuses it"),
            }
        }
        for (name, value) in &headers {
            let value = header_text(value);
            if !value.bytes().all(|b| matches!(b, b' '..=b'~')) {
                return Err(error(format!("header `{name}`: a character is not permitted")));
            }
            parts.headers.push((name.clone(), value));
        }
        self.send(&path, parts, limit).await
    }

    async fn send(&self, path: &str, parts: Parts, limit: Option<usize>) -> crate::Result<Value> {
        match &self.operation.pagination {
            Some(pagination) => self.pages(pagination, path, parts, limit).await,
            None => {
                let reply = self.call(&Target::Path(path), &parts).await?;
                self.result(reply.body)
            }
        }
    }

    fn result(&self, body: Value) -> crate::Result<Value> {
        match &self.operation.result {
            None => Ok(body),
            Some(path) => lookup(&body, path).cloned().ok_or_else(|| self.fail(format!("no `{path}` in the response"))),
        }
    }

    async fn pages(
        &self,
        pagination: &Pagination,
        path: &str,
        mut parts: Parts,
        limit: Option<usize>,
    ) -> crate::Result<Value> {
        let set = |parts: &mut Parts, name: &str, value: Value| {
            if self.operation.has_body() {
                insert(&mut parts.body, name, value);
            } else {
                parts.query.retain(|(n, _)| n != name);
                parts.query.push((name.to_owned(), text_of(&value)));
            }
        };
        if let Some(name) = &pagination.size_param {
            set(&mut parts, name, limit.unwrap_or(usize::MAX).min(pagination.max_size).into());
        }
        if let Next::Page { param, start } = &pagination.next {
            set(&mut parts, param, json!(start));
        }
        let mut items: Vec<Value> = Vec::new();
        let mut url: Option<String> = None;
        let mut last = Value::Null;
        // The place of the page before in `items`.
        let mut before = 0;
        for number in 1..=MAX_PAGES as u64 {
            let target = url.as_deref().map_or(Target::Path(path), Target::Url);
            let reply = self.call(&target, &parts).await?;
            let more = pagination.more.as_ref().map(|path| {
                let (path, wanted) = path.strip_prefix('!').map_or((path.as_str(), true), |path| (path, false));
                lookup(&reply.body, path).and_then(Value::as_bool).map(|value| value == wanted)
            });
            let mut next = match &pagination.next {
                Next::Cursor { path, .. } | Next::Url(path) => lookup(&reply.body, path).cloned().unwrap_or_default(),
                Next::Link(_) => next_link(&reply.headers).into(),
                _ => Value::Null,
            };
            let result = match self.result(reply.body) {
                Err(_) if pagination.omits_empty => json!([]),
                // XML does not say that one element is a list.
                Ok(one) if self.operation.response == ResponseType::Xml && !one.is_array() => json!([one]),
                result => result?,
            };
            let Value::Array(page) = result else {
                return Err(self.fail("the result is not a list"));
            };
            let start = items.len();
            // These services do not say that a parameter is unknown: the first page would come again.
            let counts = matches!(pagination.next, Next::Page { .. } | Next::Offset { .. });
            if counts && !page.is_empty() && number > 1 && items[before..] == page[..] {
                return Err(self.fail("the service gives the same page again"));
            }
            before = start;
            if !page.is_empty() {
                match &pagination.next {
                    Next::Page { start, .. } => next = json!(start + number),
                    Next::Offset { .. } => next = json!(start + page.len()),
                    Next::Last { path, .. } => {
                        next = page.last().and_then(|item| lookup(item, path)).cloned().unwrap_or_default();
                        if next.is_null() {
                            return Err(self.fail(format!("no `{path}` in the last element")));
                        }
                    }
                    _ => {}
                }
            }
            items.extend(page);
            if let Some(limit) = limit.filter(|limit| items.len() >= *limit) {
                items.truncate(limit);
                return Ok(Value::Array(items));
            }
            if next.is_null() || next == "" || more.is_some_and(|more| more != Some(true)) {
                return Ok(Value::Array(items));
            }
            if next == last {
                return Err(self.fail("the service gives the same page again"));
            }
            match pagination.next.param() {
                Some(param) => set(&mut parts, param, next.clone()),
                None => url = Some(text_of(&next)),
            }
            last = next;
        }
        Err(self.fail(format!("more than {MAX_PAGES} pages")))
    }

    /// One call, with the repeats that are safe: the service did not accept the request (HTTP 429,
    /// 403 with `Retry-After`, or 401 before a token refresh). Another failure is never repeated,
    /// because a `POST` can have an effect also when its response is lost.
    async fn call(&self, target: &Target<'_>, parts: &Parts) -> crate::Result<Reply> {
        let mut tries = 1;
        let mut refreshed = false;
        loop {
            if self.stop.is_cancelled() {
                return Err(PnexFlowError::TaskCancelled.into());
            }
            let token = self.account.token().await?;
            let response = self.follow(self.url(target, &token, &parts.query)?, &token, parts).await?;
            let status = response.status;
            if status == 401 && !refreshed && self.account.can_refresh() {
                self.account.refresh(&token).await?;
                refreshed = true;
                continue;
            }
            let ok = (200..300).contains(&status);
            let json = match (self.operation.response, serde_json::from_slice(&response.body)) {
                (ResponseType::Text, _) if ok => String::from_utf8_lossy(&response.body).into(),
                (ResponseType::Binary, _) if ok => {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD.encode(&response.body).into()
                }
                (ResponseType::Xml, _) if ok && !response.body.is_empty() => {
                    xml(&response.body).map_err(|e| self.fail(format!("the response is not XML: {e}")))?
                }
                (_, Ok(json)) => json,
                // An error can be XML also for a file. A page for a browser is not.
                (_, Err(_))
                    if !ok && response.body.strip_prefix(BOM).unwrap_or(&response.body).starts_with(b"<?xml") =>
                {
                    xml(&response.body).unwrap_or_default()
                }
                (_, Err(_)) if response.body.is_empty() || !ok => Value::Null,
                (_, Err(_)) => return Err(self.fail("the response is not JSON")),
            };
            let asked = header(&response.headers, "retry-after").and_then(retry_after);
            if status == 429 || (status == 403 && asked.is_some()) {
                let in_body = self.manifest().errors.retry_after.as_ref().and_then(|p| lookup(&json, p)?.as_u64());
                let wait = asked.or(in_body).unwrap_or(1 << (tries - 1));
                if tries < MAX_TRIES && wait <= MAX_WAIT {
                    tries += 1;
                    (self.on_wait)(wait).await;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(wait)) => continue,
                        _ = self.stop.cancelled() => return Err(PnexFlowError::TaskCancelled.into()),
                    }
                }
                return Err(self.fail(format!("rate limit (HTTP {status}), try again after {wait} s")));
            }
            let errors = &self.manifest().errors;
            // A response without the flag is not a success. A text or a file is a value of the user, not an answer.
            let is_data = self.operation.response.is_data();
            let refused = (is_data || !ok)
                && errors.flag.as_ref().is_some_and(|f| lookup(&json, f).and_then(Value::as_bool) != Some(true));
            let lists = [errors.list.as_ref(), self.operation.error_list.as_ref()].into_iter().flatten();
            let mut listed = lists.filter_map(|path| lookup(&json, path)?.as_array()?.first());
            let listed = listed.next().filter(|_| !ok || is_data);
            if !ok || refused || listed.is_some() {
                let message = errors.message.as_ref().and_then(|p| lookup(&json, p)?.as_str().map(str::to_owned));
                let message = message.or_else(|| {
                    let error = listed?;
                    Some(error.get("message").map_or_else(|| error.to_string(), text_of))
                });
                // A text of the service is better than nothing, but not a page for a browser.
                let message = message.unwrap_or_else(|| match String::from_utf8_lossy(&response.body).trim() {
                    "" => "no message".to_owned(),
                    text if text.starts_with('<') => "no message".to_owned(),
                    text => text.to_owned(),
                });
                // First without the credentials, then short: a cut credential would stay in the text.
                let message = self.account.redact(&message, &token);
                let message: String = message.chars().take(500).collect();
                let text =
                    PnexFlowError::InvalidOperation(format!("{}: HTTP {status}: {message}", self.manifest().name));
                return Err(anyhow::Error::new(Refused(status)).context(text));
            }
            return Ok(Reply { headers: response.headers, body: json });
        }
    }

    fn url(&self, target: &Target<'_>, token: &str, query: &[(String, String)]) -> crate::Result<Url> {
        let base = self.operation.base_url.clone().unwrap_or_else(|| self.account.base_url(token));
        match target {
            Target::Url(url) => self.checked(Url::parse(&base).and_then(|base| base.join(url))),
            Target::Path(path) => {
                let mut url = self.checked(Url::parse(&format!("{base}{path}")))?;
                if !query.is_empty() {
                    url.query_pairs_mut().extend_pairs(query);
                }
                Ok(url)
            }
        }
    }

    /// Refuse a URL that must not get the credentials. The error names the host only: the URL can
    /// hold the token.
    fn checked(&self, url: Result<Url, url::ParseError>) -> crate::Result<Url> {
        let url = url.map_err(|e| self.fail(format!("bad URL: {e}")))?;
        if !self.manifest().allows(&url) {
            let host = url.host_str().unwrap_or_default();
            return Err(self.fail(format!("the host `{host}` is not in the Manifest, or it is not HTTPS")));
        }
        Ok(url)
    }

    /// The body and its content type. `body` has the values of the operation and of the login.
    fn body(&self, parts: &Parts, body: &Map<String, Value>) -> crate::Result<Option<(Vec<u8>, String)>> {
        let operation = self.operation;
        if !operation.has_body() {
            return Ok(None);
        }
        let json = |value: &[u8]| Some((value.to_vec(), "application/json".to_owned()));
        if let Some(content) = &parts.content {
            let is_file = operation.fields.iter().any(|f| f.place == Place::Content && f.kind == Kind::File);
            return Ok(match is_file {
                true => Some((bytes_of(content)?, "application/octet-stream".to_owned())),
                false => json(&serde_json::to_vec(content)?),
            });
        }
        // Some services refuse a `DELETE` with a body.
        if operation.method == "DELETE" && body.is_empty() {
            return Ok(None);
        }
        Ok(match operation.body_type.unwrap_or(self.manifest().body_type) {
            BodyType::Json => json(&serde_json::to_vec(body)?),
            BodyType::None => Some((Vec::new(), String::new())),
            BodyType::Form => {
                let mut pairs = Vec::new();
                body.iter().for_each(|(name, value)| form_pairs(name.clone(), value, &mut pairs));
                let text = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish();
                Some((text.into_bytes(), "application/x-www-form-urlencoded".to_owned()))
            }
            BodyType::Multipart => {
                let file = operation.fields.iter().find(|f| f.place == Place::Body && f.kind == Kind::File);
                let mut payload = Vec::new();
                for (name, value) in body {
                    let value = match file.filter(|f| f.key() == name) {
                        Some(_) => {
                            let filename = parts.filename.clone().unwrap_or_else(|| "file".to_owned());
                            let options = [("filename".to_owned(), Variant::String(filename))];
                            Variant::Object(
                                [
                                    ("value".to_owned(), Variant::Bytes(bytes_of(value)?)),
                                    ("options".to_owned(), Variant::Object(options.into_iter().collect())),
                                ]
                                .into_iter()
                                .collect(),
                            )
                        }
                        // Text: an object with a `value` has another meaning for the builder.
                        None => Variant::String(text_of(value)),
                    };
                    payload.push((name.clone(), value));
                }
                Some(http_request::multipart(&Variant::Object(payload.into_iter().collect())).map_err(error)?)
            }
        })
    }

    /// One request with its redirects. Each hop must be a host of the Manifest.
    async fn follow(&self, mut url: Url, token: &str, parts: &Parts) -> crate::Result<Response> {
        let method = self.operation.method.as_str();
        let mut auth = self.account.auth(token)?;
        let mut values = parts.body.clone();
        if self.operation.has_body() {
            values.extend(auth.body.drain(..).map(|(name, value)| (name, value.into())));
        } else {
            auth.query.append(&mut auth.body);
        }
        let body = self.body(parts, &values)?;
        let date = httpdate::fmt_http_date(std::time::SystemTime::now());
        let fixed = self.manifest().headers.iter().map(|(n, v)| (n.clone(), v.replace("{date}", &date)));
        let mut headers: Vec<_> = fixed.chain(parts.headers.iter().cloned()).collect();
        if header(&headers, "accept").is_none() {
            let any = self.operation.response != ResponseType::Json;
            headers.push(("Accept".to_owned(), if any { "*/*" } else { "application/json" }.to_owned()));
        }
        headers.extend(auth.headers);
        // A service can want the address of the user in it.
        if header(&headers, "user-agent").is_none() {
            headers.push(("User-Agent".to_owned(), USER_AGENT.to_owned()));
        }
        if let Some((body, content_type)) = &body {
            if header(&headers, "content-type").is_none() && !content_type.is_empty() {
                headers.push(("Content-Type".to_owned(), content_type.clone()));
            }
            headers.push(("Content-Length".to_owned(), body.len().to_string()));
        }
        let unsigned = headers.len();
        for _ in 0..=MAX_REDIRECTS {
            // shortcut: a new connection for each request, use a pool for idempotent requests when
            // a flow makes many calls. A pool repeats a request on a stale connection.
            for (name, value) in &auth.query {
                // The URL of a next page can have the parameter.
                if !url.query_pairs().any(|(n, _)| n == *name) {
                    url.query_pairs_mut().append_pair(name, value);
                }
            }
            let body = body.as_ref().map(|(body, _)| body.as_slice());
            headers.truncate(unsigned);
            self.account.sign(method, &mut url, &mut headers, body.unwrap_or_default());
            let response = http_request::exchange(method, &url, &headers, body, TIMEOUT)
                .await
                .map_err(|e| self.fail(self.account.redact(&e, token)))?;
            // 301, 302 and 303 change the method of a request with a body: only a `GET` follows.
            let redirect =
                matches!(response.status, 307 | 308) || (method == "GET" && matches!(response.status, 301..=303));
            let Some(location) = header(&response.headers, "location").filter(|_| redirect) else {
                return Ok(response);
            };
            url = self.checked(url.join(location))?;
        }
        Err(self.fail("too many redirects"))
    }
}

use http_request::Response;

/// Where a call goes: a path of the service, or the URL of a next page.
enum Target<'a> {
    Path(&'a str),
    Url(&'a str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_link_is_found() {
        let headers = |v: &str| vec![("Link".to_owned(), v.to_owned())];
        let both = headers(r#"<https://a/1?x=1,2>; rel="prev", <https://a/3>; title="t"; rel="next""#);
        assert_eq!(next_link(&both), Some("https://a/3"));
        assert_eq!(next_link(&headers(r#"<https://a/1>; rel="prev""#)), None);
        assert_eq!(next_link(&headers(r#"<https://a/1>; rel="next"; results="true""#)), Some("https://a/1"));
        assert_eq!(next_link(&headers(r#"<https://a/1>; rel="next"; results="false"; cursor="0:1""#)), None);
    }

    #[test]
    fn retry_after_is_seconds_or_a_date() {
        assert_eq!(retry_after(" 7 "), Some(7));
        assert_eq!(retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), Some(0));
        assert_eq!(retry_after("soon"), None);
    }
}
