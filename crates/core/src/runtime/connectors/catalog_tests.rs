//! The Manifests of the catalog (`connectors/`) against the mock server. `scripts/connector_gen.py`
//! makes the cases from the specification of the service: they say what each request must be.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use super::Manifest;
use super::manifest::{Login, Next, ResponseType, insert};
use super::tests::{Call, Mock, engine_with, flows, run};

fn catalog() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../connectors")
}

/// The id, the Manifest and the cases of each Connector of the catalog.
pub(super) fn connectors() -> Vec<(String, String, Vec<Value>)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(catalog()).unwrap().map(|e| e.unwrap().path()).collect();
    paths.retain(|path| path.extension().is_some_and(|e| e == "json"));
    paths.sort();
    let read = |path: PathBuf| std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    paths
        .into_iter()
        .map(|path| {
            let id = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let cases = serde_json::from_str(&read(catalog().join(format!("cases/{id}.json")))).unwrap();
            (id, read(path), cases)
        })
        .collect()
}

/// The settings of an Account of `manifest` on the mock server.
pub(super) fn settings(manifest: &Manifest, server: &str) -> Value {
    let value = |s: &super::manifest::Setting| match s.options.first() {
        _ if s.server => server.to_owned(),
        Some(option) => option.clone(),
        // As in the cases: the place without its braces.
        None => s.name.clone(),
    };
    manifest.settings.iter().map(|s| (s.name.clone(), Value::String(value(s)))).collect::<Map<_, _>>().into()
}

/// What the request must have for the login: the credentials, and only at their place.
fn check_login(login: &Login, call: &Call, query: &mut Vec<(String, String)>, what: &str) {
    let fill = |text: &str| text.replace("{token}", "SECRET-1").replace("{user}", "USER-1");
    let header = |name: &str| call.headers.get(name).map_or("", |v| v.to_str().unwrap()).to_owned();
    match login {
        Login::None { .. } | Login::Path { .. } => assert_eq!(header("authorization"), "", "{what}"),
        Login::Header(placed) => {
            placed.values.iter().for_each(|(name, value)| assert_eq!(header(name), fill(value), "{what}"));
        }
        Login::Session(session) => {
            session.values.iter().for_each(|(name, value)| assert_eq!(header(name), fill(value), "{what}"));
        }
        // As in the query for a `GET`. `without_login` checks the body.
        Login::Body(_) if call.method != "GET" => assert_eq!(header("authorization"), "", "{what}"),
        Login::Query(placed) | Login::Body(placed) => {
            for (name, value) in &placed.values {
                let at = query.iter().rposition(|q| q.0 == *name);
                assert_eq!(at.map(|at| query.remove(at).1), Some(fill(value)), "{what}");
            }
        }
        Login::Basic(basic) => {
            use base64::Engine as _;
            let pair = format!("{}:{}", fill(&basic.user), fill(&basic.password));
            let pair = base64::engine::general_purpose::STANDARD.encode(pair);
            assert_eq!(header("authorization"), format!("Basic {pair}"), "{what}");
        }
        // `aws.rs` tests the signature.
        Login::Aws(aws) => {
            let start = "AWS4-HMAC-SHA256 Credential=USER-1/";
            let scope = format!("/{}/aws4_request, SignedHeaders=", aws.service);
            let value = header("authorization");
            assert!(value.starts_with(start) && value.contains(&scope) && !value.contains("SECRET"), "{what}: {value}");
        }
        Login::Jwt(jwt) => {
            let token = header("authorization");
            let token = token.strip_prefix(&format!("{} ", jwt.scheme)).unwrap_or_else(|| panic!("{what}: {token}"));
            assert_eq!(token.split('.').count(), 3, "{what}");
        }
        Login::Client(super::manifest::OAuth2 { token_header: Some(name), .. }) => {
            assert_eq!((header(name), header("authorization")), ("SECRET-1".to_owned(), String::new()), "{what}");
        }
        Login::Bearer { .. } | Login::Oauth2(_) | Login::Client(_) => {
            assert_eq!(header("authorization"), "Bearer SECRET-1", "{what}");
        }
    }
}

/// The values of a body without the ones of a `body` login, which must be there.
fn without_login(login: &Login, mut values: Vec<(String, String)>) -> Vec<(String, String)> {
    let Login::Body(placed) = login else { return values };
    for (name, value) in &placed.values {
        let value = value.replace("{token}", "SECRET-1").replace("{user}", "USER-1");
        let at = values.iter().position(|pair| *pair == (name.clone(), value.clone()));
        values.remove(at.unwrap_or_else(|| panic!("`{name}` of the login is not in the body")));
    }
    values
}

fn strings(value: &Value) -> Vec<(String, String)> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

/// The parts of a `multipart/form-data` body: the name, the name of the file and the text.
fn parts(call: &Call) -> Vec<(String, Option<String>, String)> {
    let kind = call.headers["content-type"].to_str().unwrap();
    let boundary = kind.strip_prefix("multipart/form-data; boundary=").unwrap();
    let quoted = |head: &str, name: &str| {
        let text = head.split(&format!("; {name}=\"")).nth(1)?;
        Some(text.split('"').next().unwrap().to_owned())
    };
    let inner = call.body.strip_suffix(&format!("--{boundary}--\r\n")).unwrap();
    let line = format!("--{boundary}\r\n");
    inner
        .split(&line)
        .skip(1)
        .map(|part| {
            let (head, text) = part.split_once("\r\n\r\n").unwrap();
            (quoted(head, "name").unwrap(), quoted(head, "filename"), text.strip_suffix("\r\n").unwrap().to_owned())
        })
        .collect()
}

/// A response in the shape that the Manifest declares, with one element or none for a list.
fn response(manifest: &Manifest, id: &str, element: Option<Value>) -> Value {
    let operation = manifest.operation(id).unwrap();
    let mut out = match (&operation.result, &operation.pagination) {
        (None, Some(_)) => return element.into_iter().collect(),
        (Some(path), Some(_)) => object(path, element.into_iter().collect()),
        (Some(path), None) => object(path, json!({"id": 1})),
        (None, None) => json!({"id": 1}),
    };
    if let Some(flag) = &manifest.errors.flag {
        insert(out.as_object_mut().unwrap(), flag, json!(true));
    }
    out
}

fn object(path: &str, value: Value) -> Value {
    let mut out = Map::new();
    insert(&mut out, path, value);
    out.into()
}

/// `value` as the content of an XML element.
fn xml(value: &Value) -> String {
    match value {
        Value::Object(items) => items.iter().map(|(name, item)| format!("<{name}>{}</{name}>", xml(item))).collect(),
        value => value.as_str().unwrap().to_owned(),
    }
}

#[tokio::test]
async fn each_operation_of_the_catalog_sends_the_request_of_its_specification() {
    let mock = Mock::start().await;
    let ids: Vec<String> = connectors().into_iter().map(|c| c.0).collect();
    assert!(!ids.is_empty());
    for (id, text, cases) in connectors() {
        let original = Manifest::parse(&text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(original.id, id, "the file name is the id");
        assert!(!Manifest::builtins().any(|m| m.id == id), "{id} is also in the binary");
        let names: HashSet<&str> = cases.iter().map(|c| c["operation"].as_str().unwrap()).collect();
        let wanted: HashSet<&str> = original.operations.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(names, wanted, "{id}: each Operation has a test");

        for case in &cases {
            let operation = case["operation"].as_str().unwrap();
            let what = format!("{id} {operation}");
            let manifest = mock.redirect(&text);
            let shape = manifest.operation(operation).unwrap().clone();
            let login = manifest.logins[0].clone();
            let is_list = shape.pagination.is_some();

            // The element has what the pagination can read.
            let mut element = json!({"id": 1});
            if let Some(Next::Last { path, .. }) = shape.pagination.as_ref().map(|p| &p.next) {
                element = object(path, json!("L"));
            }
            let is_xml = shape.response == ResponseType::Xml;
            if is_xml {
                // XML has only texts.
                element = json!({"id": "1"});
            }
            let mut reply = response(&manifest, operation, Some(element.clone()));
            mock.calls().clear();
            let mut credentials = match &login {
                Login::Oauth2(_) => json!({"accessToken": "SECRET-1"}),
                Login::Client(_) => {
                    mock.reply(200, vec![], json!({"access_token": "SECRET-1", "expires_in": 3600}));
                    json!({"clientId": "ID", "clientSecret": "SECRET-2"})
                }
                Login::Session(session) => {
                    mock.reply(200, vec![], object(&session.token, json!("SECRET-1")));
                    json!({"token": "SECRET-2", "user": "USER-1"})
                }
                Login::Jwt(_) => json!({"token": "ID:5ec4e7"}),
                _ => json!({"token": "SECRET-1", "user": "USER-1"}),
            };
            if login.extra_label().is_some() {
                credentials["extra"] = json!("SECRET-3");
            }
            if !shape.response.is_data() {
                reply = json!("text");
            }
            if is_xml {
                // An element where the list has its elements.
                let root = match &shape.result {
                    Some(path) if is_list => object(path, element.clone()),
                    Some(path) => object(path, json!("1")),
                    None => element.clone(),
                };
                mock.reply_xml(200, &format!("<Root>{}</Root>", xml(&root)));
            } else {
                mock.reply(200, vec![], reply.clone());
            }
            let extra = if is_list { json!({"limit": "1"}) } else { json!({}) };
            let mut nodes = flows(&id, operation, case["fields"].clone(), extra);
            nodes[1]["settings"] = settings(&manifest, &mock.url(""));
            nodes[1]["auth"] = json!(login.kind());
            let engine = engine_with(manifest, nodes, credentials).unwrap_or_else(|e| panic!("{what}: {e:#}"));
            let payload = run(&engine, json!({"payload": 0})).await.unwrap_or_else(|e| panic!("{what}: {e}"));
            if is_list {
                assert_eq!(payload, json!([element]), "{what}");
            }

            let mut calls = mock.calls();
            if matches!(login, Login::Client(_)) {
                assert!(calls.remove(0).body.contains("_credentials"), "{what}");
            }
            if matches!(login, Login::Session(_)) {
                assert!(calls.remove(0).body.contains("SECRET-2"), "{what}");
            }
            assert_eq!(calls.len(), 1, "{what}");
            let call = &calls[0];
            assert_eq!(call.method, case["method"].as_str().unwrap(), "{what}");
            let url = url::Url::parse(&mock.url(&call.target)).unwrap();
            assert_eq!(url.path(), case["path"].as_str().unwrap(), "{what}");
            let mut query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
            check_login(&login, call, &mut query, &what);
            let sorted = |mut list: Vec<(String, String)>| {
                list.sort();
                list
            };
            assert_eq!(sorted(query), sorted(strings(&case["query"])), "{what}");
            let wanted: HashMap<String, String> =
                serde_json::from_value(case.get("headers").cloned().unwrap_or(json!({}))).unwrap();
            for (name, value) in wanted {
                let sent = call.headers[name.to_ascii_lowercase()].to_str().unwrap();
                // A JSON header has only ASCII characters.
                // The order of the keys of a JSON header is free.
                let json = |text: &str| serde_json::from_str::<Value>(text).ok();
                let same = sent == value || (json(sent).is_some() && json(sent) == json(&value));
                assert!(same && sent.is_ascii(), "{what}: {name}: {sent}");
            }

            let own_type = case["headers"]["Content-Type"].as_str();
            let kind = call.headers.get("content-type").map_or("", |v| v.to_str().unwrap());
            if let Some(body) = case.get("body") {
                let mut sent = call.json();
                if let Login::Body(placed) = &login {
                    let object = sent.as_object_mut().unwrap();
                    let pairs = placed.values.keys().map(|n| (n.clone(), object.remove(n).unwrap_or_default()));
                    let pairs = pairs.map(|(n, v)| (n, v.as_str().unwrap_or_default().to_owned())).collect();
                    assert!(without_login(&login, pairs).is_empty(), "{what}");
                }
                assert_eq!((kind, &sent), (own_type.unwrap_or("application/json"), body), "{what}");
            } else if let Some(form) = case.get("form") {
                let sent = url::form_urlencoded::parse(call.body.as_bytes()).into_owned().collect();
                assert_eq!(
                    (kind, sorted(without_login(&login, sent))),
                    ("application/x-www-form-urlencoded", sorted(strings(form))),
                    "{what}"
                );
            } else if let Some(wanted) = case.get("parts") {
                let wanted: Vec<(String, Option<String>, String)> = serde_json::from_value(wanted.clone()).unwrap();
                let (values, files): (Vec<_>, Vec<_>) = parts(call).into_iter().partition(|part| part.1.is_none());
                let values = without_login(&login, values.into_iter().map(|part| (part.0, part.2)).collect());
                let (wanted_values, wanted_files): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|p| p.1.is_none());
                assert_eq!(values, wanted_values.into_iter().map(|p| (p.0, p.2)).collect::<Vec<_>>(), "{what}");
                assert_eq!(files, wanted_files, "{what}");
            } else if let Some(content) = case.get("content") {
                match content {
                    Value::String(text) => {
                        assert_eq!((kind, &call.body), (own_type.unwrap_or("application/octet-stream"), text), "{what}")
                    }
                    json => {
                        assert_eq!((kind, &call.json()), (own_type.unwrap_or("application/json"), json), "{what}")
                    }
                }
            } else {
                assert_eq!((kind, call.body.as_str()), ("", ""), "{what}");
            }
        }
    }
}
