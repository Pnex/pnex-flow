// Licensed under the Apache License, Version 2.0

//! JavaScript conversions that several nodes share.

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

#[cfg(test)]
mod tests {
    use super::*;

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
