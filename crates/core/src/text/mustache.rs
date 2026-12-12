// Licensed under the Apache License, Version 2.0

//! `mustache.render` of mustache.js, on the `mustache` crate: the escape table and the numbers of
//! JavaScript, and the error messages of mustache.js for the errors that the nodes show.

use serde_json::Value;

use super::js::number_string;

/// The characters that mustache.js escapes and the mustache crate does not, each with a
/// private-use marker that stands for it in the data during the render.
const JS_ONLY_ESCAPES: [(char, &str, char); 3] =
    [('/', "&#x2F;", '\u{E000}'), ('`', "&#x60;", '\u{E001}'), ('=', "&#x3D;", '\u{E002}')];
/// The bounds of the output of an unescaped tag (`{{{name}}}`, `{{& name}}`).
const RAW_OPEN: char = '\u{E003}';
const RAW_CLOSE: char = '\u{E004}';

/// The data of a render: the markers in the strings, and the numbers as JavaScript writes them.
fn mustache_data(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(
            text.chars()
                .map(|c| JS_ONLY_ESCAPES.iter().find(|(ch, _, _)| *ch == c).map(|(_, _, m)| *m).unwrap_or(c))
                .collect(),
        ),
        // A float that is not an integer, or a large one: `String(number)` (it is truthy anyway).
        Value::Number(n) if n.as_i64().is_none() && n.as_u64().is_none() => Value::String(number_string(&n)),
        Value::Array(items) => Value::Array(items.into_iter().map(mustache_data).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, mustache_data(v))).collect()),
        other => other,
    }
}

/// The message of mustache.js for a template that does not compile.
fn error_message(template: &str, error: mustache::Error) -> String {
    // mustache.js gives the position where it stops: the end of the template, in UTF-16 units.
    let end = template.encode_utf16().count();
    match error {
        mustache::Error::Parser(mustache::ParserError::UnclosedTag) => format!("Unclosed tag at {end}"),
        mustache::Error::Parser(mustache::ParserError::UnclosedSection(name)) => {
            format!("Unclosed section \"{name}\" at {end}")
        }
        other => other.to_string(),
    }
}

/// `mustache.render(template, data)`, with the escape table of mustache.js: an escaped tag also
/// escapes `/`, `` ` `` and `=`. The error is the message of mustache.js.
pub fn render(template: &str, data: Value) -> Result<String, String> {
    let render = |template: &str, data: Value| -> Result<String, String> {
        let data = mustache::to_data(data).map_err(|e| e.to_string())?;
        let compiled = mustache::compile_str(template).map_err(|e| error_message(template, e))?;
        compiled.render_data_to_string(&data).map_err(|e| e.to_string())
    };
    // A template with its own delimiters or with the markers: the escape of the crate only.
    if template.contains("{{=") || template.chars().any(|c| ('\u{E000}'..='\u{E004}').contains(&c)) {
        return render(template, data);
    }
    let raw_tags = regex::Regex::new(r"\{\{\{[^}]*\}\}\}|\{\{&[^}]*\}\}").expect("regex");
    let marked = raw_tags.replace_all(template, |c: &regex::Captures| format!("{RAW_OPEN}{}{RAW_CLOSE}", &c[0]));
    // The errors give the positions in the template of the user, not in the marked one.
    let rendered = render(&marked, mustache_data(data)).map_err(|e| match mustache::compile_str(template) {
        Err(error) => error_message(template, error),
        Ok(_) => e,
    })?;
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
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn escapes_as_mustache_js() {
        let data = json!({"payload": "a/b=c`d&e", "n": 1e21});
        assert_eq!(render("http://x/{{payload}}", data.clone()).unwrap(), "http://x/a&#x2F;b&#x3D;c&#x60;d&amp;e");
        assert_eq!(render("http://x/{{{payload}}}", data.clone()).unwrap(), "http://x/a/b=c`d&e");
        assert_eq!(render("http://x/{{& payload}}?n={{n}}", data).unwrap(), "http://x/a/b=c`d&e?n=1e+21");
    }

    #[test]
    fn errors_as_mustache_js() {
        assert_eq!(render("payload={{payload", json!({})).unwrap_err(), "Unclosed tag at 17");
    }
}
