//! The origin check of requests from a browser (upstream `editor-api/lib/auth/origin.js`): a page
//! of another site must not change the runtime, nor open `/comms`.

use axum::http::{HeaderMap, header};
use serde_json::Value;

use crate::red_settings::RedSettings;

/// `true` without an `Origin` header (not a browser), when the origin is the host of the request,
/// or when `httpAdminCors` permits it.
pub fn is_origin_allowed(headers: &HeaderMap, settings: &RedSettings) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    // An origin that is not text matches nothing.
    let origin = origin.to_str().unwrap_or("null");
    // Node.js joins the values of a repeated header.
    let text = |name: &str| headers.get_all(name).iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(",");
    // As `URL.host`: no port when it is the default one of the scheme.
    let origin_host = url::Url::parse(origin).ok().and_then(|u| {
        let host = u.host_str()?.to_owned();
        Some(u.port().map_or(host.clone(), |port| format!("{host}:{port}")))
    });
    if let Some(origin_host) = origin_host {
        let (host, forwarded_hosts, forwarded) = (text("host"), text("x-forwarded-host"), text("forwarded"));
        let mut hosts = std::iter::once(host.as_str())
            .chain(forwarded_hosts.split(',').map(str::trim))
            .chain(forwarded.split([',', ';']).filter_map(forwarded_host));
        if hosts.any(|h| h.eq_ignore_ascii_case(&origin_host)) {
            return true;
        }
    }
    match settings.get("httpAdminCors") {
        // The `cors` module takes `*` when the setting has no origin.
        Some(Value::Object(cors)) => cors.get("origin").is_none_or(|allowed| matches(origin, allowed)),
        _ => false,
    }
}

/// The host of one `key=value` pair of a `Forwarded` header (RFC 7239).
fn forwarded_host(pair: &str) -> Option<&str> {
    let (key, value) = pair.split_once('=')?;
    let value = value.trim();
    let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
    (key.trim().eq_ignore_ascii_case("host") && !value.is_empty()).then_some(value)
}

fn matches(origin: &str, allowed: &Value) -> bool {
    match allowed {
        Value::Bool(any) => *any,
        Value::String(s) => s == "*" || s == origin,
        Value::Array(list) => list.iter().any(|a| matches(origin, a)),
        _ => false,
    }
}
