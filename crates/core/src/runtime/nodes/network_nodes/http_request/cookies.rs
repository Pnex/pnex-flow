// Licensed under the Apache License, Version 2.0

//! Cookies as the `http request` node handles them: `parse` and `serialize` of the npm `cookie`
//! package (0.7), and the per-request cookie jar of got (`tough-cookie`).

use std::time::{Duration, SystemTime};

use indexmap::IndexMap;

/// `encodeURIComponent`.
pub(crate) fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `decodeURIComponent`, or `None` where JavaScript throws a `URIError`.
pub(crate) fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `cookie.parse(str, { decode })`: `decode` false is `{decode: String}`.
pub(crate) fn parse(text: &str, decode: bool) -> IndexMap<String, String> {
    let mut out = IndexMap::new();
    let len = text.len();
    if len < 2 {
        return out;
    }
    let is_space = |b: u8| b == b' ' || b == b'\t';
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < len {
        let Some(eq) = text[index..].find('=').map(|i| i + index) else { break };
        let end = text[index..].find(';').map(|i| i + index).unwrap_or(len);
        if eq > end {
            index = text[..eq].rfind(';').map(|i| i + 1).unwrap_or(0).max(index + 1);
            continue;
        }
        let (mut key_start, mut key_end) = (index, eq);
        while key_start < key_end && is_space(bytes[key_start]) {
            key_start += 1;
        }
        while key_end > key_start && is_space(bytes[key_end - 1]) {
            key_end -= 1;
        }
        let key = &text[key_start..key_end];
        if !out.contains_key(key) {
            let (mut val_start, mut val_end) = (eq + 1, end);
            while val_start < val_end && is_space(bytes[val_start]) {
                val_start += 1;
            }
            while val_end > val_start && is_space(bytes[val_end - 1]) {
                val_end -= 1;
            }
            if val_end > val_start + 1 && bytes[val_start] == b'"' && bytes[val_end - 1] == b'"' {
                val_start += 1;
                val_end -= 1;
            }
            let value = &text[val_start..val_end];
            let value = if decode && value.contains('%') {
                decode_uri_component(value).unwrap_or_else(|| value.to_owned())
            } else {
                value.to_owned()
            };
            out.insert(key.to_owned(), value);
        }
        index = end + 1;
    }
    out
}

fn is_token(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn is_cookie_value(value: &str) -> bool {
    let inner = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        &value[1..value.len() - 1]
    } else {
        value
    };
    inner.bytes().all(|b| {
        b == 0x21
            || (0x23..=0x2b).contains(&b)
            || (0x2d..=0x3a).contains(&b)
            || (0x3c..=0x5b).contains(&b)
            || (0x5d..=0x7e).contains(&b)
    })
}

/// `cookie.serialize(name, value, { encode })`: `encode` false is `{encode: String}`. The error
/// is the message of the `TypeError` upstream throws.
pub(crate) fn serialize(name: &str, value: &str, encode: bool) -> Result<String, String> {
    if !is_token(name) {
        return Err("argument name is invalid".to_owned());
    }
    let value = if encode { encode_uri_component(value) } else { value.to_owned() };
    if !value.is_empty() && !is_cookie_value(&value) {
        return Err("argument val is invalid".to_owned());
    }
    Ok(format!("{name}={value}"))
}

#[derive(Debug, Clone)]
struct Cookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    expires: Option<SystemTime>,
    order: u64,
}

/// The cookie jar of one request and its redirects (`new CookieJar()` for each message).
#[derive(Debug, Default)]
pub(super) struct Jar {
    cookies: Vec<Cookie>,
    next: u64,
}

fn default_path(url: &url::Url) -> String {
    let path = url.path();
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => path[..i].to_owned(),
    }
}

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain
        || (host.ends_with(domain)
            && host.as_bytes().get(host.len() - domain.len() - 1) == Some(&b'.')
            && host.parse::<std::net::IpAddr>().is_err())
}

/// tough-cookie `rejectPublicSuffixes`: a `Domain` that has no registrable part. The rule `*` of
/// the public suffix list makes each top-level label a public suffix (`localhost` and `invalid`
/// are special-use names), and an IPv4 address has no registrable domain. The multi-label public
/// suffixes of the list (`co.uk`, `github.io`) are not known: decision D26.
fn is_public_suffix(domain: &str) -> bool {
    if domain.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    !domain.contains('.') && !matches!(domain, "localhost" | "invalid")
}

fn path_match(request: &str, cookie: &str) -> bool {
    request == cookie
        || (request.starts_with(cookie)
            && (cookie.ends_with('/') || request.as_bytes().get(cookie.len()) == Some(&b'/')))
}

impl Jar {
    /// `setCookieSync(text, url, { ignoreError: true })`: an invalid cookie is dropped.
    pub fn set(&mut self, text: &str, url: &url::Url) {
        let Some(host) = url.host_str().map(|h| h.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase())
        else {
            return;
        };
        let mut parts = text.split(';');
        let pair = parts.next().unwrap_or_default();
        let (name, value) = match pair.find('=') {
            Some(i) => (pair[..i].trim(), pair[i + 1..].trim()),
            None => ("", pair.trim()), // tough-cookie, loose mode
        };
        if name.is_empty() && value.is_empty() {
            return;
        }
        let mut cookie = Cookie {
            name: name.to_owned(),
            value: value.to_owned(),
            domain: host.clone(),
            host_only: true,
            path: default_path(url),
            secure: false,
            expires: None,
            order: 0,
        };
        let mut max_age = None;
        for attr in parts {
            let (key, val) = match attr.find('=') {
                Some(i) => (attr[..i].trim().to_ascii_lowercase(), attr[i + 1..].trim()),
                None => (attr.trim().to_ascii_lowercase(), ""),
            };
            match key.as_str() {
                "domain" => {
                    let domain = val.trim_start_matches('.').to_ascii_lowercase();
                    if !domain.is_empty() {
                        if !domain_match(&host, &domain) || is_public_suffix(&domain) {
                            return;
                        }
                        cookie.domain = domain;
                        cookie.host_only = false;
                    }
                }
                "path" if val.starts_with('/') => cookie.path = val.to_owned(),
                "secure" => cookie.secure = true,
                "expires" => {
                    if let Ok(time) = httpdate::parse_http_date(val) {
                        cookie.expires = Some(time);
                    }
                }
                "max-age" => max_age = val.parse::<i64>().ok(),
                _ => {}
            }
        }
        if let Some(age) = max_age {
            // Max-Age wins over Expires. Zero or less means "expired now".
            cookie.expires = if age <= 0 {
                Some(SystemTime::UNIX_EPOCH)
            } else {
                // A date past the range of `SystemTime` never comes.
                SystemTime::now().checked_add(Duration::from_secs(age as u64))
            };
        }
        let same = |c: &Cookie| c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path;
        let previous = self.cookies.iter().position(same);
        let expired = cookie.expires.is_some_and(|t| t <= SystemTime::now());
        match (previous, expired) {
            (Some(i), true) => {
                self.cookies.remove(i);
            }
            (Some(i), false) => {
                cookie.order = self.cookies[i].order; // the creation time is kept
                self.cookies[i] = cookie;
            }
            (None, true) => {}
            (None, false) => {
                cookie.order = self.next;
                self.next += 1;
                self.cookies.push(cookie);
            }
        }
    }

    /// `getCookieString(url)`: the `Cookie` header for `url`, longest path first.
    pub fn header_for(&self, url: &url::Url) -> String {
        let host =
            url.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        let now = SystemTime::now();
        let mut matching: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| if c.host_only { c.domain == host } else { domain_match(&host, &c.domain) })
            .filter(|c| path_match(url.path(), &c.path))
            .filter(|c| !c.secure || url.scheme() == "https")
            .filter(|c| c.expires.is_none_or(|t| t > now))
            .collect();
        matching.sort_by(|a, b| b.path.len().cmp(&a.path.len()).then(a.order.cmp(&b.order)));
        matching
            .iter()
            .map(|c| if c.name.is_empty() { c.value.clone() } else { format!("{}={}", c.name, c.value) })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_is_the_one_of_the_cookie_package() {
        let parsed = parse("data=hello; Path=/; HttpOnly", true);
        assert_eq!(parsed.get("data").map(String::as_str), Some("hello"));
        assert_eq!(parsed.get("Path").map(String::as_str), Some("/"));
        assert_eq!(parsed.len(), 2);
        let parsed = parse("a=%E4%BD%A0; b=\"q\"; a=2", true);
        assert_eq!(parsed["a"], "你");
        assert_eq!(parsed["b"], "q");
        assert_eq!(parse("a=%E4%BD%A0", false)["a"], "%E4%BD%A0");
    }

    #[test]
    fn serialize_encodes_unless_told_not_to() {
        assert_eq!(serialize("a", "hello world", true).unwrap(), "a=hello%20world");
        assert_eq!(serialize("a", "a b", false).unwrap_err(), "argument val is invalid");
        assert_eq!(serialize("a b", "x", true).unwrap_err(), "argument name is invalid");
    }

    #[test]
    fn jar_drops_a_domain_that_is_a_public_suffix() {
        let url = url::Url::parse("http://a.example.com/").unwrap();
        let mut jar = Jar::default();
        jar.set("a=1; Domain=com", &url);
        jar.set("b=2; Domain=example.com", &url);
        assert_eq!(jar.header_for(&url), "b=2");
        let local = url::Url::parse("http://127.0.0.1/").unwrap();
        jar.set("c=3; Domain=127.0.0.1", &local);
        jar.set("d=4", &local);
        assert_eq!(jar.header_for(&local), "d=4");
    }

    #[test]
    fn jar_keeps_a_cookie_with_a_huge_max_age() {
        let url = url::Url::parse("http://localhost/").unwrap();
        let mut jar = Jar::default();
        jar.set(&format!("a=1; Max-Age={}", i64::MAX), &url);
        assert_eq!(jar.header_for(&url), "a=1");
    }

    #[test]
    fn jar_keeps_cookies_on_their_host() {
        let mut jar = Jar::default();
        let a = url::Url::parse("http://localhost:1880/redirectToSameDomain").unwrap();
        jar.set("requestCookie=request1", &a);
        jar.set("same=same1; Path=/", &a);
        let back = url::Url::parse("http://localhost:1880/redirectReturn").unwrap();
        assert_eq!(jar.header_for(&back), "requestCookie=request1; same=same1");
        let other = url::Url::parse("http://127.0.0.1:1880/redirectReturn").unwrap();
        assert_eq!(jar.header_for(&other), "");
        jar.set("same=gone; Max-Age=0", &a);
        assert_eq!(jar.header_for(&back), "requestCookie=request1");
    }
}
