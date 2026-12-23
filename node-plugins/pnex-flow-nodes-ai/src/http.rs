//! The JSON requests to a model or to an MCP server. The secret goes to the configured address only.

use std::time::{Duration, SystemTime};

use pnex_flow_core::Result;
use pnex_flow_core::runtime::nodes::network_nodes::{HttpResponse, http_exchange};
use serde_json::Value;
use url::{Host, Url};

use crate::common::*;

pub const USER_AGENT: &str = concat!("pnex-flow/", env!("CARGO_PKG_VERSION"));
/// The largest answer of a server.
const MAX_RESPONSE: usize = 16 * 1024 * 1024;
const MAX_TRIES: u32 = 4;
const MAX_WAIT: Duration = Duration::from_secs(60);
/// A shorter secret is a dummy key of a local server ("ollama"): it can be a word of an answer.
const MIN_SECRET: usize = 16;

pub type Headers = Vec<(String, String)>;

pub struct Endpoint {
    url: Url,
    secret: Option<String>,
    timeout: Duration,
}

impl Endpoint {
    pub fn parse(address: &str, secret: Option<String>, timeout: Duration) -> Result<Self> {
        let url = Url::parse(address).map_err(|error| invalid(format!("url: {error}")))?;
        let local = match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => return Err(invalid("url: no host")),
        };
        if !matches!(url.scheme(), "http" | "https") {
            return Err(invalid("url: use http or https"));
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(invalid("url: a login, a query or a fragment is not permitted"));
        }
        if url.scheme() == "http" && secret.is_some() && !local {
            return Err(invalid("url: http would send the key as clear text, use https"));
        }
        if secret.as_ref().is_some_and(|secret| !secret.bytes().all(|b| b.is_ascii_graphic())) {
            return Err(invalid("the key has a character that is not permitted"));
        }
        Ok(Self { url, secret, timeout })
    }

    pub fn secret(&self) -> Option<&str> {
        self.secret.as_deref()
    }

    /// One `POST` on a new connection. There is no second attempt and no redirect.
    pub async fn post(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<HttpResponse> {
        let mut url = self.url.clone();
        if !path.is_empty() {
            url.set_path(&format!("{}{path}", self.url.path().trim_end_matches('/')));
        }
        let body = serde_json::to_vec(body)?;
        let length = body.len().to_string();
        let headers: Headers =
            [("user-agent", USER_AGENT), ("content-type", "application/json"), ("content-length", &length)]
                .iter()
                .chain(headers)
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect();
        let mut reply = http_exchange("POST", &url, &headers, Some(&body), self.timeout, Some(MAX_RESPONSE))
            .await
            .map_err(|error| match error.as_str() {
                "timeout" => invalid(format!("no answer of the server in {} s", self.timeout.as_secs())),
                error => invalid(format!("the request failed: {}", self.redact(error))),
            })?;
        if (300..400).contains(&reply.status) {
            return Err(invalid(format!(
                "HTTP {}: the node does not follow a redirect, correct the url",
                reply.status
            )));
        }
        if self.secret.as_ref().is_some_and(|secret| secret.len() >= MIN_SECRET)
            && let Ok(text) = std::str::from_utf8(&reply.body)
        {
            reply.body = self.redact(text).into_bytes();
        }
        Ok(reply)
    }

    /// A `POST` that has no effect on the server: a request that the server refused goes out again.
    pub async fn ask(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<Value> {
        for tries in 1.. {
            let reply = self.post(path, headers, body).await?;
            if (200..300).contains(&reply.status) {
                return serde_json::from_slice(&reply.body).map_err(|_| invalid("the answer is not JSON"));
            }
            match retry_wait(&reply, tries) {
                Some(wait) if tries < MAX_TRIES => tokio::time::sleep(wait).await,
                _ => return Err(self.error(&reply)),
            }
        }
        unreachable!()
    }

    /// The error of an answer that is not a success.
    pub fn error(&self, reply: &HttpResponse) -> anyhow::Error {
        let body = String::from_utf8_lossy(&reply.body);
        let json = serde_json::from_str::<Value>(&body).unwrap_or_default();
        let error = &json["error"];
        let text = error["message"].as_str().or(error.as_str()).unwrap_or(&body);
        invalid(format!("HTTP {}: {}", reply.status, self.clean(text)))
    }

    /// A text of the server for an error: without the secret, and short.
    pub fn clean(&self, text: &str) -> String {
        cut(self.redact(text).trim(), 500).to_owned()
    }

    fn redact(&self, text: &str) -> String {
        match &self.secret {
            Some(secret) => text.replace(secret.as_str(), "***"),
            None => text.to_owned(),
        }
    }
}

pub fn header<'a>(reply: &'a HttpResponse, name: &str) -> Option<&'a str> {
    reply.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim())
}

/// How long to wait before the next attempt. `None`: the server does not ask for one, or the wait is too
/// long.
fn retry_wait(reply: &HttpResponse, tries: u32) -> Option<Duration> {
    let advice = header(reply, "x-should-retry");
    if !matches!(reply.status, 429 | 503 | 529) || advice == Some("false") {
        return None;
    }
    let wait = match header(reply, "retry-after") {
        Some(value) => match value.parse::<f64>() {
            Ok(seconds) => Duration::try_from_secs_f64(seconds).ok()?,
            Err(_) => httpdate::parse_http_date(value).ok()?.duration_since(SystemTime::now()).unwrap_or_default(),
        },
        None if advice == Some("true") => Duration::from_secs(1 << tries),
        None => return None,
    };
    (wait <= MAX_WAIT).then_some(wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(status: u16, headers: &[(&str, &str)]) -> Option<u64> {
        let headers = headers.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        retry_wait(&HttpResponse { status, headers, body: Vec::new() }, 1).map(|wait| wait.as_secs())
    }

    #[test]
    fn only_a_refused_request_goes_out_again() {
        assert_eq!(wait(429, &[("Retry-After", "7")]), Some(7));
        assert_eq!(wait(529, &[("retry-after", "0")]), Some(0));
        assert_eq!(wait(503, &[("x-should-retry", "true")]), Some(2));
        assert_eq!(wait(503, &[("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]), Some(0));
        // A limit of the account has no `retry-after`. A 500 or a 504 can come after the work.
        assert_eq!(wait(429, &[]), None);
        assert_eq!(wait(429, &[("retry-after", "3600")]), None);
        assert_eq!(wait(429, &[("retry-after", "-1")]), None);
        assert_eq!(wait(429, &[("retry-after", "1"), ("x-should-retry", "false")]), None);
        assert_eq!(wait(500, &[("retry-after", "1")]), None);
        assert_eq!(wait(504, &[("retry-after", "1")]), None);
    }

    #[test]
    fn the_key_needs_a_safe_address() {
        let parse = |url: &str, key: Option<&str>| Endpoint::parse(url, key.map(str::to_owned), MAX_WAIT).is_ok();
        assert!(parse("https://api.example.com/v1", Some("k")));
        assert!(parse("http://localhost:11434/v1", Some("k")) && parse("http://[::1]/v1", Some("k")));
        assert!(parse("http://10.0.0.5:8000/v1", None));
        assert!(!parse("http://10.0.0.5:8000/v1", Some("k")));
        assert!(!parse("http://localhost.example.com/", Some("k")));
        assert!(!parse("https://u:p@example.com/", None) && !parse("https://example.com/?key=1", None));
        assert!(!parse("ftp://example.com/", None) && !parse("example.com", None));
        assert!(!parse("https://example.com/", Some("a\r\nb: c")));
    }
}
