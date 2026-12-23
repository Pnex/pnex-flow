//! The Executor: it runs an Operation of a Manifest (`docs/architecture/connectors.md` §3.2).

use std::time::Duration;

use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::account::AccountNode;
use super::error;
use super::manifest::{Field, Login, Manifest, Next, Operation, Pagination, Place, Request, insert, lookup};
use crate::PnexFlowError;
use crate::runtime::nodes::network_nodes::http_request;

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

struct Reply {
    headers: Vec<(String, String)>,
    body: Value,
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Percent-encode all but the unreserved characters (RFC 3986 §2.3) and `keep`.
fn encode(text: &str, keep: &str) -> String {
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

fn text_of(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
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

/// The `rel="next"` URL of a `Link` header.
fn next_link(headers: &[(String, String)]) -> Option<&str> {
    headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("link")).find_map(|(_, value)| {
        value.split('<').skip(1).find_map(|link| {
            let (url, params) = link.split_once('>')?;
            let next = params.split([';', ',']).any(|p| matches!(p.trim(), "rel=\"next\"" | "rel=next"));
            next.then_some(url)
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
        self.send(&path, query.collect(), fill_object(&request.body, values), limit).await
    }

    /// Run the Operation with the values of its fields. The result is `msg.payload`.
    pub async fn run(&self, values: &[(&Field, Value)], limit: Option<usize>) -> crate::Result<Value> {
        let mut path = self.operation.path.clone();
        let mut query: Vec<(String, String)> = Vec::new();
        let mut body = Map::new();
        for (field, value) in values {
            match field.place {
                Place::Path => {
                    let value = encode_path(&field.name, field.slashes, &text_of(value))?;
                    path = path.replace(&format!("{{{}}}", field.name), &value);
                }
                Place::Query => query.push((field.key().to_owned(), text_of(value))),
                Place::Body => insert(&mut body, field.key(), value.clone()),
                Place::Unset => unreachable!("the Manifest check refuses it"),
            }
        }
        self.send(&path, query, body, limit).await
    }

    async fn send(
        &self,
        path: &str,
        query: Vec<(String, String)>,
        body: Map<String, Value>,
        limit: Option<usize>,
    ) -> crate::Result<Value> {
        match &self.operation.pagination {
            Some(pagination) => self.pages(pagination, path, query, body, limit).await,
            None => {
                let reply = self.call(&Target::Path { path, query: &query }, &body).await?;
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
        mut query: Vec<(String, String)>,
        mut body: Map<String, Value>,
        limit: Option<usize>,
    ) -> crate::Result<Value> {
        let size = limit.unwrap_or(usize::MAX).min(pagination.max_size);
        let mut set = |query: &mut Vec<(String, String)>, name: &str, value: Value| {
            if self.operation.has_body() {
                body.insert(name.to_owned(), value);
            } else {
                query.retain(|(n, _)| n != name);
                query.push((name.to_owned(), text_of(&value)));
            }
            body.clone()
        };
        let mut body = set(&mut query, &pagination.size_param, size.into());
        let mut items: Vec<Value> = Vec::new();
        let mut link: Option<String> = None;
        let mut last = String::new();
        for _ in 0..MAX_PAGES {
            let target = match &link {
                Some(url) => Target::Url(url),
                None => Target::Path { path, query: &query },
            };
            let reply = self.call(&target, &body).await?;
            let next = match &pagination.next {
                Next::Cursor { path, .. } => {
                    lookup(&reply.body, path).and_then(Value::as_str).unwrap_or_default().to_owned()
                }
                Next::Link(_) => next_link(&reply.headers).unwrap_or_default().to_owned(),
            };
            match self.result(reply.body)? {
                Value::Array(page) => items.extend(page),
                _ => return Err(self.fail("the result is not a list")),
            }
            if let Some(limit) = limit.filter(|limit| items.len() >= *limit) {
                items.truncate(limit);
                return Ok(Value::Array(items));
            }
            if next.is_empty() {
                return Ok(Value::Array(items));
            }
            if next == last {
                return Err(self.fail("the service gives the same page again"));
            }
            match &pagination.next {
                Next::Cursor { param, .. } => body = set(&mut query, param, next.clone().into()),
                Next::Link(_) => link = Some(next.clone()),
            }
            last = next;
        }
        Err(self.fail(format!("more than {MAX_PAGES} pages")))
    }

    /// One call, with the repeats that are safe: the service did not accept the request (HTTP 429,
    /// 403 with `Retry-After`, or 401 before a token refresh). Another failure is never repeated,
    /// because a `POST` can have an effect also when its response is lost.
    async fn call(&self, target: &Target<'_>, body: &Map<String, Value>) -> crate::Result<Reply> {
        let mut tries = 1;
        let mut refreshed = false;
        loop {
            if self.stop.is_cancelled() {
                return Err(PnexFlowError::TaskCancelled.into());
            }
            let token = self.account.token().await?;
            let response = self.follow(self.url(target, &token)?, &token, body).await?;
            let status = response.status;
            if status == 401 && !refreshed && self.account.can_refresh() {
                self.account.refresh(&token).await?;
                refreshed = true;
                continue;
            }
            let ok = (200..300).contains(&status);
            let json = match serde_json::from_slice(&response.body) {
                Ok(json) => json,
                Err(_) if response.body.is_empty() || !ok => Value::Null,
                Err(_) => return Err(self.fail("the response is not JSON")),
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
            let refused = self.manifest().errors.flag.as_ref().is_some_and(|f| {
                // A response without the flag is not a success.
                lookup(&json, f).and_then(Value::as_bool) != Some(true)
            });
            if !ok || refused {
                let message = self.manifest().errors.message.as_ref().and_then(|p| lookup(&json, p)?.as_str());
                // First without the credentials, then short: a cut credential would stay in the text.
                let message = self.account.redact(message.unwrap_or("no message"), &token);
                let message: String = message.chars().take(500).collect();
                let text =
                    PnexFlowError::InvalidOperation(format!("{}: HTTP {status}: {message}", self.manifest().name));
                return Err(anyhow::Error::new(Refused(status)).context(text));
            }
            return Ok(Reply { headers: response.headers, body: json });
        }
    }

    fn url(&self, target: &Target<'_>, token: &str) -> crate::Result<Url> {
        match target {
            Target::Url(url) => self.checked(Url::parse(url)),
            Target::Path { path, query } => {
                let base = self.manifest().base_url.replace("{token}", &encode(token, ":"));
                let mut url = self.checked(Url::parse(&format!("{base}{path}")))?;
                if !query.is_empty() {
                    url.query_pairs_mut().extend_pairs(*query);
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

    /// One request with its redirects. Each hop must be a host of the Manifest.
    async fn follow(&self, mut url: Url, token: &str, body: &Map<String, Value>) -> crate::Result<Response> {
        let method = self.operation.method.as_str();
        let body = self.operation.has_body().then(|| serde_json::to_vec(body)).transpose()?;
        let mut headers = vec![("User-Agent".to_owned(), USER_AGENT.to_owned())];
        if !self.manifest().headers.keys().any(|name| name.eq_ignore_ascii_case("accept")) {
            headers.push(("Accept".to_owned(), "application/json".to_owned()));
        }
        headers.extend(self.manifest().headers.iter().map(|(n, v)| (n.clone(), v.clone())));
        if !matches!(self.account.login(), Login::Path { .. }) {
            if !token.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(self.fail("the token has a character that is not permitted"));
            }
            headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        if let Some(body) = &body {
            headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
            headers.push(("Content-Length".to_owned(), body.len().to_string()));
        }
        for _ in 0..=MAX_REDIRECTS {
            // shortcut: a new connection for each request, use a pool for idempotent requests when
            // a flow makes many calls. A pool repeats a request on a stale connection.
            let response = http_request::exchange(method, &url, &headers, body.as_deref(), TIMEOUT)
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
    Path { path: &'a str, query: &'a [(String, String)] },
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
    }

    #[test]
    fn retry_after_is_seconds_or_a_date() {
        assert_eq!(retry_after(" 7 "), Some(7));
        assert_eq!(retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), Some(0));
        assert_eq!(retry_after("soon"), None);
    }
}
