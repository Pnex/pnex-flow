// Licensed under the Apache License, Version 2.0

//! The JavaScript conversions `21-httprequest.js` relies on.

use crate::runtime::model::Variant;

use super::cookies::encode_uri_component;

/// `String(number)`.
// shortcut: Rust's float format has no exponent where JavaScript writes one (1e21 and up,
// below 1e-6). Write the full ECMAScript algorithm if such values reach headers or URLs.
pub(crate) fn number_string(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    match n.as_f64() {
        Some(f) if f.is_nan() => "NaN".to_owned(),
        Some(f) if f.is_infinite() => if f > 0.0 { "Infinity" } else { "-Infinity" }.to_owned(),
        Some(f) => format!("{f}"),
        None => n.to_string(),
    }
}

/// `String(value)`.
pub(crate) fn string(value: &Variant) -> String {
    match value {
        Variant::String(s) => s.clone(),
        Variant::Number(n) => number_string(n),
        Variant::Bool(b) => b.to_string(),
        Variant::Null => "null".to_owned(),
        Variant::Array(items) => items
            .iter()
            .map(|v| if matches!(v, Variant::Null) { String::new() } else { string(v) })
            .collect::<Vec<_>>()
            .join(","),
        Variant::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Variant::Object(_) => "[object Object]".to_owned(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// JavaScript truthiness.
pub(crate) fn truthy(value: &Variant) -> bool {
    match value {
        Variant::Null => false,
        Variant::Bool(b) => *b,
        Variant::String(s) => !s.is_empty(),
        Variant::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        _ => true,
    }
}

/// `typeof value === "object"` (a Buffer, an array and `null` are objects).
pub(crate) fn is_object(value: &Variant) -> bool {
    matches!(value, Variant::Object(_) | Variant::Array(_) | Variant::Null | Variant::Bytes(_))
}

/// `Number(value)`, for `isNaN` and comparisons.
pub(crate) fn number(value: &Variant) -> f64 {
    match value {
        Variant::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Variant::Bool(b) => f64::from(u8::from(*b)),
        Variant::Null => 0.0,
        Variant::String(s) => {
            let s = s.trim();
            if s.is_empty() { 0.0 } else { s.parse().unwrap_or(f64::NAN) }
        }
        _ => f64::NAN,
    }
}

/// `querystring.stringify(value)`.
pub(crate) fn querystring(value: &Variant) -> String {
    fn primitive(v: &Variant) -> String {
        match v {
            Variant::String(s) => s.clone(),
            Variant::Number(n) if n.as_f64().is_some_and(f64::is_finite) => number_string(n),
            Variant::Bool(b) => b.to_string(),
            _ => String::new(),
        }
    }
    let Variant::Object(map) = value else {
        return String::new();
    };
    map.iter()
        .map(|(k, v)| {
            let key = encode_uri_component(k);
            match v {
                Variant::Array(items) => items
                    .iter()
                    .map(|item| format!("{key}={}", encode_uri_component(&primitive(item))))
                    .collect::<Vec<_>>()
                    .join("&"),
                v => format!("{key}={}", encode_uri_component(&primitive(v))),
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The npm `hash-sum` 2.0 of a value, as `msg.headers['x-node-red-request-node']`.
pub(crate) fn hash_sum(value: &Variant) -> String {
    format!("{:0>8}", format!("{:x}", fold_value(0.0, value, "") as u64))
}

fn to_int32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    (x.trunc().rem_euclid(4_294_967_296.0) as u32) as i32
}

fn fold(hash: f64, text: &str) -> f64 {
    if text.is_empty() {
        return hash;
    }
    let mut h = hash;
    for unit in text.encode_utf16() {
        h = f64::from(to_int32(f64::from(to_int32(h).wrapping_shl(5)) - h + f64::from(unit)));
    }
    if h < 0.0 { h * -2.0 } else { h }
}

fn fold_value(input: f64, value: &Variant, key: &str) -> f64 {
    let (tag, kind) = match value {
        Variant::Null => ("[object Null]", "object"),
        Variant::String(_) => ("[object String]", "string"),
        Variant::Number(_) => ("[object Number]", "number"),
        Variant::Bool(_) => ("[object Boolean]", "boolean"),
        Variant::Array(_) => ("[object Array]", "object"),
        Variant::Bytes(_) => ("[object Uint8Array]", "object"),
        Variant::Date(_) => ("[object Date]", "object"),
        _ => ("[object Object]", "object"),
    };
    let hash = fold(fold(fold(input, key), tag), kind);
    match value {
        Variant::Null => fold(hash, "null"),
        Variant::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let obj = keys.into_iter().fold(hash, |h, k| fold_value(h, &map[k], k));
            fold(obj, "[object Object]")
        }
        Variant::Array(items) => {
            let mut keys: Vec<String> = (0..items.len()).map(|i| i.to_string()).collect();
            keys.sort();
            let obj = keys.iter().fold(hash, |h, k| fold_value(h, &items[k.parse::<usize>().unwrap_or(0)], k));
            fold(obj, &string(value))
        }
        Variant::Bytes(bytes) => {
            let mut keys: Vec<String> = (0..bytes.len()).map(|i| i.to_string()).collect();
            keys.sort();
            let obj = keys.iter().fold(hash, |h, k| {
                let byte = bytes[k.parse::<usize>().unwrap_or(0)];
                fold_value(h, &Variant::Number(byte.into()), k)
            });
            fold(obj, &string(value))
        }
        other => fold(hash, &string(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_sum_matches_the_npm_package() {
        // node -e 'console.log(require("hash-sum")({"content-type":"text/plain"}))'
        let mut map = crate::runtime::model::VariantObjectMap::new();
        map.insert("content-type".to_owned(), Variant::String("text/plain".to_owned()));
        assert_eq!(hash_sum(&Variant::Object(map.clone())), "44c4f7bf");
        map.insert("x-a".to_owned(), Variant::String("é".to_owned()));
        assert_eq!(hash_sum(&Variant::Object(map)), "4e2a269d");
        let mut map = crate::runtime::model::VariantObjectMap::new();
        let xy = vec![Variant::String("x".to_owned()), Variant::String("y".to_owned())];
        map.insert("a".to_owned(), Variant::Array(xy));
        map.insert("b".to_owned(), Variant::String("1".to_owned()));
        assert_eq!(hash_sum(&Variant::Object(map)), "4ddb912a");
    }

    #[test]
    fn querystring_matches_node() {
        let mut map = crate::runtime::model::VariantObjectMap::new();
        map.insert("a".to_owned(), Variant::String("x y".to_owned()));
        map.insert("b".to_owned(), Variant::Array(vec![Variant::Number(1.into()), Variant::Bool(true)]));
        map.insert("c".to_owned(), Variant::Null);
        assert_eq!(querystring(&Variant::Object(map)), "a=x%20y&b=1&b=true&c=");
    }
}
