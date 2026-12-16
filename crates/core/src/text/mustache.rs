// Licensed under the Apache License, Version 2.0
//
// The parser and the lookup rules come from mustache.js 4.2.0, under this license:
//
// The MIT License
//
// Copyright (c) 2009 Chris Wanstrath (Ruby)
// Copyright (c) 2010-2014 Jan Lehnardt (JavaScript)
// Copyright (c) 2010-2015 The mustache.js community
//
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without
// limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the
// Software, and to permit persons to whom the Software is furnished to do so, subject to the following
// conditions:
//
// The above copyright notice and this permission notice shall be included in all copies or substantial portions
// of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
// TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
// CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
// DEALINGS IN THE SOFTWARE.

//! A port of mustache.js 4.2.0, the renderer of the `template`, `trigger` and `http request` nodes.
//! It reads the [`Variant`] of the message directly. There are no partials, as upstream gives none.

use std::borrow::Cow;

use crate::runtime::model::Variant;

use super::js::{f64_string, number_string};

/// A compiled template (upstream `mustache.parse`).
#[derive(Debug)]
pub struct Template {
    tokens: Vec<Token>,
    names: Vec<String>,
    partial: bool,
}

#[derive(Debug)]
enum Token {
    Text(String),
    Value { name: String, escaped: bool },
    Section { name: String, inverted: bool, children: Vec<Token> },
}

/// What the parser collects before it removes the blank text of the lines that have only tags.
enum Flat {
    Text(char),
    Value { name: String, escaped: bool },
    Open { name: String, inverted: bool },
    Close,
}

/// `\s` of a JavaScript regular expression.
fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

struct Scanner<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn tail(&self) -> &'a str {
        &self.text[self.pos..]
    }

    /// Skips `\s*`.
    fn skip_spaces(&mut self) {
        self.pos = self.text.len() - self.tail().trim_start_matches(is_space).len();
    }

    /// The text before `\s*<end>`, or all the rest when `end` is absent.
    fn until(&mut self, end: &str) -> &'a str {
        let tail = self.tail();
        let found = tail.find(end).map_or(tail, |i| tail[..i].trim_end_matches(is_space));
        self.pos += found.len();
        found
    }

    /// Matches `\s*<text>`.
    fn accept(&mut self, text: &str) -> bool {
        let Some(rest) = self.tail().trim_start_matches(is_space).strip_prefix(text) else { return false };
        self.pos = self.text.len() - rest.len();
        true
    }

    /// The positions of mustache.js are in UTF-16 units.
    fn units(&self, pos: usize) -> usize {
        self.text[..pos].encode_utf16().count()
    }
}

impl Template {
    /// Upstream `parseTemplate`. The error is the message of mustache.js.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut scanner = Scanner { text, pos: 0 };
        let (mut open, mut close) = ("{{", "}}");
        let mut flat: Vec<Option<Flat>> = Vec::new();
        let mut sections: Vec<&str> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut partial = false;
        // The current line: its blank characters, and if it has a tag or something else to show.
        let (mut spaces, mut has_tag, mut non_space) = (Vec::new(), false, false);
        let strip = |flat: &mut Vec<Option<Flat>>, spaces: &mut Vec<usize>, only_tags: bool| {
            for index in spaces.drain(..).filter(|_| only_tags) {
                flat[index] = None;
            }
        };

        while scanner.pos < text.len() {
            let tail = scanner.tail();
            let value = &tail[..tail.find(open).unwrap_or(tail.len())];
            for c in value.chars() {
                if is_space(c) {
                    spaces.push(flat.len());
                } else {
                    non_space = true;
                }
                flat.push(Some(Flat::Text(c)));
                if c == '\n' {
                    strip(&mut flat, &mut spaces, has_tag && !non_space);
                    (has_tag, non_space) = (false, false);
                }
            }
            scanner.pos += value.len();
            let start = scanner.pos;
            if start == text.len() {
                break;
            }
            scanner.pos += open.len();
            scanner.skip_spaces();
            has_tag = true;

            let kind = scanner.tail().chars().next().filter(|c| "#^/>{&=!".contains(*c));
            scanner.pos += kind.map_or(0, char::len_utf8);
            scanner.skip_spaces();
            let name = match kind {
                Some('=') => {
                    let name = scanner.until("=");
                    scanner.accept("=");
                    scanner.until(close);
                    name
                }
                Some('{') => {
                    let name = scanner.until(&format!("}}{close}"));
                    scanner.accept("}");
                    scanner.until(close);
                    name
                }
                _ => scanner.until(close),
            };
            if !scanner.accept(close) {
                return Err(format!("Unclosed tag at {}", scanner.units(scanner.pos)));
            }
            let token = match kind {
                Some('#' | '^') => {
                    sections.push(name);
                    Flat::Open { name: name.to_owned(), inverted: kind == Some('^') }
                }
                Some('/') => {
                    let start = scanner.units(start);
                    match sections.pop() {
                        None => return Err(format!("Unopened section \"{name}\" at {start}")),
                        Some(opened) if opened != name => {
                            return Err(format!("Unclosed section \"{opened}\" at {start}"));
                        }
                        Some(_) => Flat::Close,
                    }
                }
                Some('=') => {
                    let mut tags = name.split(is_space).filter(|tag| !tag.is_empty());
                    (open, close) = tags.next().zip(tags.next()).ok_or_else(|| format!("Invalid tags: {name}"))?;
                    continue;
                }
                Some('>') => {
                    partial = true;
                    continue;
                }
                Some('!') => continue,
                _ => {
                    non_space = true;
                    Flat::Value { name: name.to_owned(), escaped: kind.is_none() }
                }
            };
            if !matches!(token, Flat::Close) && !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
            flat.push(Some(token));
        }
        strip(&mut flat, &mut spaces, has_tag && !non_space);
        if let Some(opened) = sections.pop() {
            return Err(format!("Unclosed section \"{opened}\" at {}", scanner.units(text.len())));
        }
        Ok(Self { tokens: nest(&mut flat.into_iter().flatten()), names, partial })
    }

    /// The names of the tags (upstream `extractTokens`).
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Whether the template has a partial (`{{>name}}`), which a render leaves out.
    pub fn has_partial(&self) -> bool {
        self.partial
    }

    /// Renders with `view`. `extra`: the values of the names that the view does not have.
    /// `escape_json`: the strings of the view stay valid in a JSON string (upstream `escapeStrings`).
    pub fn render(&self, view: &Variant, extra: &[(&str, Variant)], escape_json: bool) -> Result<String, String> {
        let mut out = String::new();
        render_tokens(&self.tokens, &Scope { view, parent: None, extra, escape_json }, &mut out)?;
        Ok(out)
    }
}

/// `mustache.render(template, view)`.
pub fn render(template: &str, view: &Variant) -> Result<String, String> {
    Template::parse(template)?.render(view, &[], false)
}

/// Upstream `squashTokens` and `nestTokens`. The parser has checked the sections.
fn nest(flat: &mut impl Iterator<Item = Flat>) -> Vec<Token> {
    let mut tokens = Vec::new();
    while let Some(item) = flat.next() {
        match item {
            Flat::Text(c) => match tokens.last_mut() {
                Some(Token::Text(text)) => text.push(c),
                _ => tokens.push(Token::Text(c.to_string())),
            },
            Flat::Value { name, escaped } => tokens.push(Token::Value { name, escaped }),
            Flat::Open { name, inverted } => tokens.push(Token::Section { name, inverted, children: nest(flat) }),
            Flat::Close => break,
        }
    }
    tokens
}

/// Upstream `Context`, with the additions of the `NodeContext` of the template node.
struct Scope<'a> {
    view: &'a Variant,
    parent: Option<&'a Scope<'a>>,
    extra: &'a [(&'a str, Variant)],
    escape_json: bool,
}

impl<'a> Scope<'a> {
    /// `None` is `undefined`.
    fn lookup(&self, name: &str) -> Result<Option<Cow<'a, Variant>>, String> {
        let value = self.lookup_view(name)?;
        Ok(match value.as_deref() {
            Some(Variant::String(text)) if self.escape_json => Some(Cow::Owned(Variant::String(escape_json(text)))),
            Some(_) => value,
            None => self.extra.iter().find(|(known, _)| *known == name).map(|(_, value)| Cow::Borrowed(value)),
        })
    }

    fn lookup_view(&self, name: &str) -> Result<Option<Cow<'a, Variant>>, String> {
        if name == "." {
            return Ok(Some(Cow::Borrowed(self.view)));
        }
        let dotted = name.find('.').is_some_and(|i| i > 0);
        let mut scope = Some(self);
        while let Some(current) = scope {
            let found = if dotted {
                name.split('.').try_fold(Cow::Borrowed(current.view), |value, key| member(value, key))
            } else {
                match current.view {
                    Variant::Null => return Err(format!("Cannot read properties of null (reading '{name}')")),
                    // `{{length}}` in the section of a string is not the length of the string.
                    Variant::String(_) => None,
                    view => member(Cow::Borrowed(view), name),
                }
            };
            if found.is_some() {
                return Ok(found);
            }
            scope = current.parent;
        }
        Ok(None)
    }
}

/// `value[key]`, for the data properties of the JavaScript value.
fn member<'a>(value: Cow<'a, Variant>, key: &str) -> Option<Cow<'a, Variant>> {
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

fn render_tokens(tokens: &[Token], scope: &Scope<'_>, out: &mut String) -> Result<(), String> {
    for token in tokens {
        match token {
            Token::Text(text) => out.push_str(text),
            Token::Value { name, escaped } => {
                if let Some(value) = scope.lookup(name)? {
                    let text = js_string(&value);
                    if *escaped { escape_html(&text, out) } else { out.push_str(&text) }
                }
            }
            Token::Section { name, inverted, children } => {
                let value = scope.lookup(name)?;
                let shown = value.as_deref().filter(|value| is_truthy(value));
                let push = |view: &Variant, out: &mut String| {
                    let inner = Scope { view, parent: Some(scope), extra: scope.extra, escape_json: false };
                    render_tokens(children, &inner, out)
                };
                match shown {
                    Some(Variant::Array(items)) if *inverted => {
                        if items.is_empty() {
                            render_tokens(children, scope, out)?;
                        }
                    }
                    Some(_) if *inverted => {}
                    None if *inverted => render_tokens(children, scope, out)?,
                    None => {}
                    Some(Variant::Array(items)) => items.iter().try_for_each(|item| push(item, out))?,
                    Some(Variant::Bool(_)) => render_tokens(children, scope, out)?,
                    Some(view) => push(view, out)?,
                }
            }
        }
    }
    Ok(())
}

fn is_truthy(value: &Variant) -> bool {
    match value {
        Variant::Null => false,
        Variant::Bool(b) => *b,
        Variant::Number(n) => n.as_f64() != Some(0.0),
        Variant::NonFinite(f) => !f.is_nan(),
        Variant::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// `String(value)`, with the empty text for `null` (mustache.js writes nothing for it).
fn js_string(value: &Variant) -> Cow<'_, str> {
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

fn escape_html(text: &str, out: &mut String) {
    let mut rest = text;
    while let Some(index) = rest.find(['&', '<', '>', '"', '\'', '/', '`', '=']) {
        out.push_str(&rest[..index]);
        out.push_str(match rest.as_bytes()[index] {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            b'/' => "&#x2F;",
            b'`' => "&#x60;",
            _ => "&#x3D;",
        });
        rest = &rest[index + 1..];
    }
    out.push_str(rest);
}

/// The escapes of `NodeContext.lookup` for the JSON output.
fn escape_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            '\u{8}' => out.push_str("\\b"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn show(template: &str, data: serde_json::Value) -> String {
        render(template, &Variant::from(data)).unwrap_or_else(|e| format!("ERR {e}"))
    }

    #[test]
    fn escapes_as_mustache_js() {
        let data = json!({"payload": "a/b=c`d&e", "n": 1e21});
        assert_eq!(show("http://x/{{payload}}", data.clone()), "http://x/a&#x2F;b&#x3D;c&#x60;d&amp;e");
        assert_eq!(show("http://x/{{{payload}}}", data.clone()), "http://x/a/b=c`d&e");
        assert_eq!(show("http://x/{{& payload}}?n={{n}}", data), "http://x/a/b=c`d&e?n=1e+21");
    }

    /// The expected texts are the output of Node-RED 5.0.10.
    #[test]
    fn shows_each_type_as_javascript() {
        let data = json!({"t": true, "o": {"a": 1}, "l": [1, [2, null], {"b": 1}], "s": "héo", "z": 0, "nil": null});
        assert_eq!(
            show("{{t}} {{o}} {{l}} {{z}}{{nil}}{{no}}", data.clone()),
            "true [object Object] 1,2,,[object Object] 0"
        );
        assert_eq!(show("{{l.length}} {{s.length}} {{l.0}} {{s.1}}", data.clone()), "3 3 1 é");
        assert_eq!(show("{{#z}}no{{/z}}{{^z}}yes{{/z}}", data), "yes");
    }

    #[test]
    fn sections_as_mustache_js() {
        let data = json!({"l": [{"a": 1}, {"a": 2}], "top": "T", "e": []});
        assert_eq!(show("{{#l}}{{a}}{{top}};{{/l}}{{^e}}none{{/e}}", data.clone()), "1T;2T;none");
        assert_eq!(show("a\n  {{#l}}\n  x{{a}}\n  {{/l}}\nb", data.clone()), "a\n  x1\n  x2\nb");
        assert_eq!(show("{{=<% %>=}}<% top %>{{top}}", data), "T{{top}}");
        assert_eq!(show("{{#l}}{{a}}{{/l}}", json!({"l": [null]})), "ERR Cannot read properties of null (reading 'a')");
    }

    #[test]
    fn errors_as_mustache_js() {
        assert_eq!(show("payload={{payload", json!({})), "ERR Unclosed tag at 17");
        assert_eq!(show("é{{#a}}x", json!({})), "ERR Unclosed section \"a\" at 8");
        assert_eq!(show("x{{/a}}", json!({})), "ERR Unopened section \"a\" at 1");
        assert_eq!(show("{{#a}}{{/b}}", json!({})), "ERR Unclosed section \"a\" at 6");
    }

    #[test]
    fn a_partial_is_reported() {
        assert!(Template::parse("a{{>part}}").unwrap().has_partial());
        assert!(!Template::parse("a{{part}}{{! > }}").unwrap().has_partial());
    }
}
