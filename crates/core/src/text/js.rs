// Licensed under the Apache License, Version 2.0

//! JavaScript conversions that several nodes share.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::time::{Duration, UNIX_EPOCH};

use crate::runtime::model::Variant;

/// `String(number)`: the ECMAScript `Number::toString` (radix 10).
pub fn number_string(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    // Above `i64::MAX`: the nearest float, as a JavaScript number.
    if let Some(u) = n.as_u64() {
        return f64_string(u as f64).unwrap_or_else(|| u.to_string());
    }
    match n.as_f64() {
        Some(f) => f64_string(f).unwrap_or_else(|| n.to_string()),
        None => n.to_string(),
    }
}

/// The ECMAScript `Number::toString(x)` of a float.
pub fn f64_string(f: f64) -> Option<String> {
    if f.is_nan() {
        return Some("NaN".to_owned());
    }
    if f.is_infinite() {
        return Some(if f > 0.0 { "Infinity" } else { "-Infinity" }.to_owned());
    }
    if f == 0.0 {
        return Some("0".to_owned());
    }
    let sign = if f < 0.0 { "-" } else { "" };
    // The shortest digits that give `f` back, and their exponent: `d.ddde±x`.
    let sci = format!("{:e}", f.abs());
    let (mantissa, exponent) = sci.split_once('e')?;
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().ok()? + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let rest = if k > 1 { format!(".{}", &digits[1..]) } else { String::new() };
        format!("{}{rest}e{}{}", &digits[..1], if n > 0 { "+" } else { "-" }, (n - 1).abs())
    };
    Some(format!("{sign}{body}"))
}

/// `value[key]`, for the data properties of the JavaScript value.
pub(crate) fn member<'a>(value: Cow<'a, Variant>, key: &str) -> Option<Cow<'a, Variant>> {
    let number = |n: usize| Some(Cow::Owned(Variant::from(n as i64)));
    // `"01"` is not an index.
    let index = || key.parse::<usize>().ok().filter(|i| i.to_string() == key);
    match value {
        Cow::Borrowed(Variant::Object(map)) => map.get(key).map(Cow::Borrowed),
        Cow::Borrowed(Variant::Array(items)) if key != "length" => items.get(index()?).map(Cow::Borrowed),
        value => match value.as_ref() {
            Variant::Array(items) => number(items.len()),
            Variant::String(text) if key == "length" => number(text.encode_utf16().count()),
            Variant::String(text) => {
                let unit = text.encode_utf16().nth(index()?)?;
                Some(Cow::Owned(Variant::String(String::from_utf16_lossy(&[unit]))))
            }
            Variant::Bytes(bytes) if key == "length" => number(bytes.len()),
            Variant::Bytes(bytes) => number((*bytes.get(index()?)?).into()),
            Variant::Error(error) => match key {
                "name" => Some(Cow::Owned(Variant::String(error.name.clone()))),
                "message" => Some(Cow::Owned(Variant::String(error.message.clone()))),
                "stack" => error.stack.clone().map(|stack| Cow::Owned(Variant::String(stack))),
                _ => None,
            },
            _ => None,
        },
    }
}

/// `String(value)`, with the empty text for `null` (mustache.js writes nothing for it).
pub(crate) fn js_string(value: &Variant) -> Cow<'_, str> {
    Cow::Owned(match value {
        Variant::Null => return Cow::Borrowed(""),
        Variant::String(text) => return Cow::Borrowed(text),
        Variant::Bytes(bytes) => return String::from_utf8_lossy(bytes),
        Variant::Object(_) => return Cow::Borrowed("[object Object]"),
        Variant::Bool(b) => return Cow::Borrowed(if *b { "true" } else { "false" }),
        Variant::Number(n) => number_string(n),
        Variant::NonFinite(f) => f64_string(*f).unwrap_or_default(),
        Variant::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(","),
        Variant::Regexp(re) => format!("/{re}/"),
        Variant::Error(error) => error.to_string(),
        // `Date.prototype.toString`. shortcut: without the zone name in brackets, chrono has no such table.
        Variant::Date(time) => {
            chrono::DateTime::<chrono::Local>::from(*time).format("%a %b %d %Y %H:%M:%S GMT%z").to_string()
        }
    })
}

/// `String(value)`. `None` is `undefined`.
pub fn to_text(value: Option<&Variant>) -> Cow<'_, str> {
    match value {
        None => Cow::Borrowed("undefined"),
        Some(Variant::Null) => Cow::Borrowed("null"),
        Some(value) => js_string(value),
    }
}

/// `Number(value)`. `None` is `undefined`.
pub fn to_number(value: Option<&Variant>) -> f64 {
    let value = match value {
        None => return f64::NAN,
        Some(Variant::Null) => return 0.0,
        Some(Variant::Bool(b)) => return f64::from(u8::from(*b)),
        Some(Variant::Number(n)) => return n.as_f64().unwrap_or(f64::NAN),
        Some(Variant::NonFinite(f)) => return *f,
        Some(Variant::Date(d)) => {
            return match d.duration_since(UNIX_EPOCH) {
                Ok(duration) => duration.as_millis() as f64,
                Err(err) => -(err.duration().as_millis() as f64),
            };
        }
        Some(value) => value,
    };
    let text = js_string(value);
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if text.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0b", 2), ("0B", 2), ("0o", 8), ("0O", 8)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map(|n| n as f64).unwrap_or(f64::NAN);
        }
    }
    // Rust also parses `inf` and `nan`.
    if text.bytes().any(|c| c.is_ascii_alphabetic() && c != b'e' && c != b'E') {
        return match text {
            "Infinity" | "+Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            _ => f64::NAN,
        };
    }
    text.parse().unwrap_or(f64::NAN)
}

/// `a == b`, where `undefined` is `null`.
pub fn loose_eq(a: &Variant, b: &Variant) -> bool {
    let is_primitive = |v: &Variant| {
        matches!(v, Variant::Null | Variant::Bool(_) | Variant::Number(_) | Variant::NonFinite(_) | Variant::String(_))
    };
    match (a, b) {
        (Variant::Null, _) | (_, Variant::Null) => a.is_null() && b.is_null(),
        // shortcut: JavaScript compares two objects by identity, which a `Variant` does not have: here
        // the same content is equal. Change it when a flow needs two equal objects to differ.
        _ if !is_primitive(a) && !is_primitive(b) => a == b,
        // An object becomes a text, a date too: `==` has no number hint.
        (Variant::Bool(_) | Variant::Number(_) | Variant::NonFinite(_), _)
        | (_, Variant::Bool(_) | Variant::Number(_) | Variant::NonFinite(_)) => {
            let number = |v: &Variant| match v {
                Variant::Date(_) => f64::NAN,
                v => to_number(Some(v)),
            };
            number(a) == number(b)
        }
        _ => js_string(a) == js_string(b),
    }
}

/// The order of `a < b`: two texts by their UTF-16 units, else two numbers. `None`: a number is `NaN`.
pub fn compare(a: &Variant, b: &Variant) -> Option<Ordering> {
    let is_text = |v: &Variant| {
        !matches!(v, Variant::Null | Variant::Bool(_) | Variant::Number(_) | Variant::NonFinite(_) | Variant::Date(_))
    };
    if is_text(a) && is_text(b) {
        return Some(js_string(a).encode_utf16().cmp(js_string(b).encode_utf16()));
    }
    to_number(Some(a)).partial_cmp(&to_number(Some(b)))
}

/// The period of a timer: `tokio::time::interval` panics on zero, where `setInterval` takes 1 ms.
/// `setInterval` also takes 1 ms above 2^31 ms, which would open a slow rate limit: here a year is the limit.
pub fn timer_period(millis: f64) -> Duration {
    const YEAR_MILLIS: f64 = 365.0 * 86_400_000.0;
    // `NaN` takes the `else`.
    let millis = if millis >= 1.0 { millis.min(YEAR_MILLIS) } else { 1.0 };
    Duration::from_secs_f64(millis / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_period_is_never_zero() {
        assert_eq!(timer_period(2000.0), Duration::from_secs(2));
        for millis in [0.0, -5.0, 0.2, f64::NAN] {
            assert_eq!(timer_period(millis), Duration::from_millis(1), "{millis}");
        }
        assert_eq!(timer_period(f64::INFINITY), Duration::from_secs(365 * 86_400));
    }

    #[test]
    fn numeric_coercion_preserves_nan_instead_of_fabricating_zero() {
        assert!(to_number(None).is_nan());
        assert!(to_number(Some(&Variant::from("bad"))).is_nan());
        assert_eq!(to_number(Some(&Variant::Null)), 0.0);
        assert_eq!(to_number(Some(&Variant::from(true))), 1.0);
        assert_eq!(to_number(Some(&Variant::from(" 0x20 "))), 32.0);
        assert_eq!(to_number(Some(&Variant::Array(vec![]))), 0.0);
        assert_eq!(to_number(Some(&Variant::Array(vec![Variant::from("2")]))), 2.0);
        assert!(to_number(Some(&Variant::Array(vec![Variant::from(1), Variant::from(2)]))).is_nan());
    }

    #[test]
    fn numbers_are_written_as_javascript() {
        let s = |f: f64| f64_string(f).unwrap();
        assert_eq!(s(1.5), "1.5");
        assert_eq!(s(100.0), "100");
        assert_eq!(s(1e21), "1e+21");
        assert_eq!(s(123456789012345680000.0), "123456789012345680000");
        assert_eq!(s(0.000001), "0.000001");
        assert_eq!(s(1e-7), "1e-7");
        assert_eq!(s(-2.5e-10), "-2.5e-10");
        assert_eq!(s(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(number_string(&serde_json::Number::from(u64::MAX)), "18446744073709552000");
    }
}
