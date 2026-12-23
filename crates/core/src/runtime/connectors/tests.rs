//! The Connectors against a local mock server. No test calls a real service.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use serde_json::{Value, json};

use super::manifest::Login;
use super::{Manifest, oauth2, unix_now};
use crate::runtime::engine::Engine;
use crate::runtime::model::{ElementId, Msg};
use crate::runtime::registry::RegistryBuilder;

pub(super) struct Call {
    pub method: String,
    pub target: String,
    pub headers: HeaderMap,
    pub body: String,
}

impl Call {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }

    pub fn auth(&self) -> &str {
        self.headers.get("authorization").map_or("", |v| v.to_str().unwrap())
    }
}

pub(super) struct Reply(u16, Vec<(&'static str, String)>, Value);

/// A server that keeps the requests and gives the replies in order, then `{}`.
#[derive(Clone, Default)]
pub(super) struct Mock {
    port: u16,
    calls: Arc<Mutex<Vec<Call>>>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
}

impl Mock {
    /// Only for `manifest`: another server listens on `port`.
    pub fn on(port: u16) -> Self {
        Mock { port, ..Default::default() }
    }

    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock = Mock { port: listener.local_addr().unwrap().port(), ..Default::default() };
        let (calls, replies) = (mock.calls.clone(), mock.replies.clone());
        let app = axum::Router::new().fallback(
            move |method: axum::http::Method, uri: axum::http::Uri, headers: HeaderMap, body: String| {
                calls.lock().unwrap().push(Call { method: method.to_string(), target: uri.to_string(), headers, body });
                let Reply(status, extra, body) =
                    replies.lock().unwrap().pop_front().unwrap_or(Reply(200, vec![], json!({})));
                let mut headers = HeaderMap::new();
                for (name, value) in extra {
                    headers.append(HeaderName::from_static(name), HeaderValue::from_str(&value).unwrap());
                }
                let is_xml = headers.get("content-type").is_some_and(|kind| kind == "application/xml");
                let body = if is_xml { body.as_str().unwrap().to_owned() } else { body.to_string() };
                headers.entry("content-type").or_insert(HeaderValue::from_static("application/json"));
                async move { (StatusCode::from_u16(status).unwrap(), headers, body) }
            },
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        mock
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn reply(&self, status: u16, headers: Vec<(&'static str, String)>, body: Value) -> &Self {
        self.replies.lock().unwrap().push_back(Reply(status, headers, body));
        self
    }

    pub fn reply_xml(&self, status: u16, body: &str) -> &Self {
        self.reply(status, vec![("content-type", "application/xml".to_owned())], json!(body))
    }

    pub fn calls(&self) -> std::sync::MutexGuard<'_, Vec<Call>> {
        self.calls.lock().unwrap()
    }

    /// The Manifest of the binary, with all its hosts replaced by this server.
    pub fn manifest(&self, id: &str) -> Manifest {
        self.redirect(match id {
            "github" => include_str!("../../../connectors/github.json"),
            "google-sheets" => include_str!("../../../connectors/google-sheets.json"),
            "notion" => include_str!("../../../connectors/notion.json"),
            "slack" => include_str!("../../../connectors/slack.json"),
            _ => include_str!("../../../connectors/telegram.json"),
        })
    }

    /// The Manifest `text`, with all its hosts replaced by this server.
    pub fn redirect(&self, text: &str) -> Manifest {
        let mut json: Value = serde_json::from_str(text).unwrap();
        let hosts = std::mem::replace(&mut json["hosts"], json!([]));
        let mut text = json.to_string();
        for host in hosts.as_array().unwrap() {
            text = text.replace(&format!("https://{}", host.as_str().unwrap()), &self.url(""));
        }
        let mut json: Value = serde_json::from_str(&text).unwrap();
        // The sources are links to the real docs.
        json["hosts"] = json!([format!("127.0.0.1:{}", self.port)]);
        for setting in json["settings"].as_array().cloned().unwrap_or_default() {
            if setting["server"] == true {
                let place = format!("{{{}}}", setting["name"].as_str().unwrap());
                json["hosts"].as_array_mut().unwrap().push(json!(place));
            }
        }
        Manifest::parse(&json.to_string()).unwrap()
    }
}

/// One flow: `inject -> connector -> test-once`, and a `catch` node to the same end.
pub(super) fn flows(connector: &str, operation: &str, fields: Value, extra: Value) -> Value {
    let mut node = json!({
        "id": "1", "z": "100", "type": format!("connector-{connector}"), "account": "a1",
        "operation": operation, "fields": fields, "wires": [["2"]]
    });
    node.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
    json!([
        {"id": "100", "type": "tab"},
        {"id": "a1", "type": format!("connector-{connector}-account"), "auth": ""},
        node,
        {"id": "3", "z": "100", "type": "catch", "scope": null, "wires": [["2"]]},
        {"id": "2", "z": "100", "type": "test-once"}
    ])
}

pub(super) fn engine_with(manifest: Manifest, mut flows: Value, credentials: Value) -> crate::Result<Engine> {
    let is_client = credentials.get("accessToken").is_some() || credentials.get("clientId").is_some();
    if is_client && flows[1]["auth"] == "" {
        flows[1]["auth"] = json!("oauth2");
    }
    let registry = RegistryBuilder::default().with_connector(manifest).build()?;
    Engine::with_json_and_credentials(&registry, flows, json!({"a1": credentials}), None)
}

pub(super) fn msg(value: Value) -> (ElementId, Msg) {
    ("1".parse().unwrap(), serde_json::from_value(value).unwrap())
}

/// Run a flow with one message: the payload, or the text of the error.
pub(super) async fn run(engine: &Engine, message: Value) -> Result<Value, String> {
    let out = engine.run_once_with_inject(1, Duration::from_secs(10), vec![msg(message)]).await.unwrap();
    let out = serde_json::to_value(&out[0]).unwrap();
    match out.get("error") {
        Some(error) => Err(error["message"].as_str().unwrap().to_owned()),
        None => Ok(out["payload"].clone()),
    }
}

fn token() -> Value {
    json!({"token": "SECRET-1"})
}

fn text(value: &str) -> Value {
    json!({"type": "str", "value": value})
}

fn typed(kind: &str, value: &str) -> Value {
    json!({"type": kind, "value": value})
}

#[tokio::test]
async fn each_operation_calls_its_service() {
    let j = |v: Value| typed("json", &v.to_string());
    let n = |v: &str| typed("num", v);
    let none = Value::Null;
    let repo = |more: Value| {
        let mut fields = json!({"owner": text("o"), "repo": text("r")});
        fields.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        fields
    };
    let sheet = |more: Value| {
        let mut fields = json!({"spreadsheet_id": text("s1"), "range": text("A b!A1:B2")});
        fields.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        fields
    };
    let chat = |more: Value| {
        let mut fields = json!({"chat_id": text("42")});
        fields.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        fields
    };
    let (gh, gs) = ("/repos/o/r", "/v4/spreadsheets/s1/values/A%20b%21A1%3AB2");
    // Connector, Operation, fields, method, target, body.
    let cases: Vec<(&str, &str, Value, &str, String, Value)> = vec![
        (
            "slack",
            "message.send",
            json!({"channel": text("C1"), "text": text("hi"), "unfurl_links": typed("bool", "false")}),
            "POST",
            "/api/chat.postMessage".into(),
            json!({"channel": "C1", "text": "hi", "unfurl_links": false}),
        ),
        (
            "slack",
            "message.update",
            json!({"channel": text("C1"), "ts": text("1.2"), "text": text("x")}),
            "POST",
            "/api/chat.update".into(),
            json!({"channel": "C1", "ts": "1.2", "text": "x"}),
        ),
        (
            "slack",
            "message.delete",
            json!({"channel": text("C1"), "ts": text("1.2")}),
            "POST",
            "/api/chat.delete".into(),
            json!({"channel": "C1", "ts": "1.2"}),
        ),
        (
            "slack",
            "message.list",
            json!({"channel": text("C1"), "inclusive": typed("bool", "true")}),
            "GET",
            "/api/conversations.history?channel=C1&inclusive=true&limit=200".into(),
            none.clone(),
        ),
        (
            "slack",
            "message.replies",
            json!({"channel": text("C1"), "ts": text("1.2")}),
            "GET",
            "/api/conversations.replies?channel=C1&ts=1.2&limit=200".into(),
            none.clone(),
        ),
        (
            "slack",
            "reaction.add",
            json!({"channel": text("C1"), "timestamp": text("1.2"), "name": text("eyes")}),
            "POST",
            "/api/reactions.add".into(),
            json!({"channel": "C1", "timestamp": "1.2", "name": "eyes"}),
        ),
        (
            "slack",
            "channel.list",
            json!({"types": text("im,mpim")}),
            "GET",
            "/api/conversations.list?types=im%2Cmpim&limit=200".into(),
            none.clone(),
        ),
        ("slack", "user.list", json!({}), "GET", "/api/users.list?limit=200".into(), none.clone()),
        (
            "slack",
            "user.find",
            json!({"email": text("a+b@c.d")}),
            "GET",
            "/api/users.lookupByEmail?email=a%2Bb%40c.d".into(),
            none.clone(),
        ),
        (
            "github",
            "issue.create",
            repo(json!({"title": text("T"), "labels": j(json!(["bug"]))})),
            "POST",
            format!("{gh}/issues"),
            json!({"title": "T", "labels": ["bug"]}),
        ),
        ("github", "issue.get", repo(json!({"issue_number": n("7")})), "GET", format!("{gh}/issues/7"), none.clone()),
        (
            "github",
            "issue.update",
            repo(json!({"issue_number": n("7"), "state": text("closed")})),
            "PATCH",
            format!("{gh}/issues/7"),
            json!({"state": "closed"}),
        ),
        (
            "github",
            "issue.list",
            repo(json!({"state": text("all")})),
            "GET",
            format!("{gh}/issues?state=all&per_page=100"),
            none.clone(),
        ),
        (
            "github",
            "comment.create",
            repo(json!({"issue_number": n("7"), "body": text("B")})),
            "POST",
            format!("{gh}/issues/7/comments"),
            json!({"body": "B"}),
        ),
        (
            "github",
            "comment.list",
            repo(json!({"issue_number": n("7")})),
            "GET",
            format!("{gh}/issues/7/comments?per_page=100"),
            none.clone(),
        ),
        (
            "github",
            "pull.create",
            repo(json!({"title": text("T"), "head": text("h"), "base": text("b"), "draft": typed("bool", "true")})),
            "POST",
            format!("{gh}/pulls"),
            json!({"title": "T", "head": "h", "base": "b", "draft": true}),
        ),
        (
            "github",
            "pull.list",
            repo(json!({"base": text("main")})),
            "GET",
            format!("{gh}/pulls?base=main&per_page=100"),
            none.clone(),
        ),
        ("github", "repo.get", repo(json!({})), "GET", gh.into(), none.clone()),
        (
            "github",
            "repo.list",
            json!({"sort": text("pushed")}),
            "GET",
            "/user/repos?sort=pushed&per_page=100".into(),
            none.clone(),
        ),
        (
            "github",
            "file.get",
            repo(json!({"path": text("src/a b.rs"), "ref": text("main")})),
            "GET",
            format!("{gh}/contents/src/a%20b.rs?ref=main"),
            none.clone(),
        ),
        (
            "github",
            "file.put",
            repo(json!({"path": text("a.txt"), "message": text("m"), "content": text("hello")})),
            "PUT",
            format!("{gh}/contents/a.txt"),
            json!({"message": "m", "content": "aGVsbG8="}),
        ),
        (
            "github",
            "release.create",
            repo(json!({"tag_name": text("v1")})),
            "POST",
            format!("{gh}/releases"),
            json!({"tag_name": "v1"}),
        ),
        ("github", "release.list", repo(json!({})), "GET", format!("{gh}/releases?per_page=100"), none.clone()),
        (
            "telegram",
            "message.send",
            chat(json!({"text": text("hi"), "reply_to": n("5"), "parse_mode": text("HTML")})),
            "POST",
            "/botSECRET-1/sendMessage".into(),
            json!({"chat_id": "42", "text": "hi", "parse_mode": "HTML", "reply_parameters": {"message_id": 5}}),
        ),
        (
            "telegram",
            "photo.send",
            chat(json!({"photo": text("https://e.org/a.png")})),
            "POST",
            "/botSECRET-1/sendPhoto".into(),
            json!({"chat_id": "42", "photo": "https://e.org/a.png"}),
        ),
        (
            "telegram",
            "document.send",
            chat(json!({"document": text("ID"), "caption": text("c")})),
            "POST",
            "/botSECRET-1/sendDocument".into(),
            json!({"chat_id": "42", "document": "ID", "caption": "c"}),
        ),
        (
            "telegram",
            "location.send",
            chat(json!({"latitude": n("1.5"), "longitude": n("-2")})),
            "POST",
            "/botSECRET-1/sendLocation".into(),
            json!({"chat_id": "42", "latitude": 1.5, "longitude": -2}),
        ),
        (
            "telegram",
            "message.edit",
            chat(json!({"message_id": n("5"), "text": text("x")})),
            "POST",
            "/botSECRET-1/editMessageText".into(),
            json!({"chat_id": "42", "message_id": 5, "text": "x"}),
        ),
        (
            "telegram",
            "message.delete",
            chat(json!({"message_id": n("5")})),
            "POST",
            "/botSECRET-1/deleteMessage".into(),
            json!({"chat_id": "42", "message_id": 5}),
        ),
        (
            "telegram",
            "callback.answer",
            json!({"callback_query_id": text("q")}),
            "POST",
            "/botSECRET-1/answerCallbackQuery".into(),
            json!({"callback_query_id": "q"}),
        ),
        ("telegram", "chat.get", chat(json!({})), "POST", "/botSECRET-1/getChat".into(), json!({"chat_id": "42"})),
        (
            "notion",
            "page.create",
            json!({"parent_data_source": text("d1"), "properties": j(json!({"N": 1}))}),
            "POST",
            "/v1/pages".into(),
            json!({"parent": {"data_source_id": "d1"}, "properties": {"N": 1}}),
        ),
        ("notion", "page.get", json!({"page_id": text("p1")}), "GET", "/v1/pages/p1".into(), none.clone()),
        (
            "notion",
            "page.update",
            json!({"page_id": text("p1"), "in_trash": typed("bool", "true")}),
            "PATCH",
            "/v1/pages/p1".into(),
            json!({"in_trash": true}),
        ),
        (
            "notion",
            "block.list",
            json!({"block_id": text("p1")}),
            "GET",
            "/v1/blocks/p1/children?page_size=100".into(),
            none.clone(),
        ),
        (
            "notion",
            "block.append",
            json!({"block_id": text("p1"), "children": j(json!([{"divider": {}}]))}),
            "PATCH",
            "/v1/blocks/p1/children".into(),
            json!({"children": [{"divider": {}}]}),
        ),
        ("notion", "database.get", json!({"database_id": text("b1")}), "GET", "/v1/databases/b1".into(), none.clone()),
        (
            "notion",
            "data_source.get",
            json!({"data_source_id": text("d1")}),
            "GET",
            "/v1/data_sources/d1".into(),
            none.clone(),
        ),
        (
            "notion",
            "data_source.query",
            json!({"data_source_id": text("d1"), "sorts": j(json!([]))}),
            "POST",
            "/v1/data_sources/d1/query".into(),
            json!({"sorts": [], "page_size": 100}),
        ),
        (
            "notion",
            "search",
            json!({"query": text("q")}),
            "POST",
            "/v1/search".into(),
            json!({"query": "q", "page_size": 100}),
        ),
        (
            "google-sheets",
            "rows.get",
            sheet(json!({"dimension": text("ROWS")})),
            "GET",
            format!("{gs}?majorDimension=ROWS"),
            none.clone(),
        ),
        (
            "google-sheets",
            "rows.append",
            sheet(json!({"values": j(json!([["a", 1]])), "value_input": text("RAW")})),
            "POST",
            format!("{gs}:append?valueInputOption=RAW"),
            json!({"values": [["a", 1]]}),
        ),
        (
            "google-sheets",
            "rows.update",
            sheet(json!({"values": j(json!([["a"]])), "value_input": text("USER_ENTERED")})),
            "PUT",
            format!("{gs}?valueInputOption=USER_ENTERED"),
            json!({"values": [["a"]]}),
        ),
        ("google-sheets", "rows.clear", sheet(json!({})), "POST", format!("{gs}:clear"), json!({})),
        (
            "google-sheets",
            "spreadsheet.get",
            json!({"spreadsheet_id": text("s1")}),
            "GET",
            "/v4/spreadsheets/s1".into(),
            none.clone(),
        ),
        (
            "google-sheets",
            "spreadsheet.create",
            json!({"title": text("T")}),
            "POST",
            "/v4/spreadsheets".into(),
            json!({"properties": {"title": "T"}}),
        ),
    ];

    let tested: HashSet<(String, String)> = cases.iter().map(|c| (c.0.into(), c.1.into())).collect();
    let shipped =
        Manifest::builtins().flat_map(|m| m.operations.clone().into_iter().map(move |o| (m.id.clone(), o.id)));
    assert_eq!(tested, shipped.collect::<HashSet<_>>(), "each Operation has a test");

    let mock = Mock::start().await;
    for (connector, operation, fields, method, target, body) in cases {
        let what = format!("{connector} {operation}");
        let manifest = mock.manifest(connector);
        let shape = manifest.operation(operation).unwrap();
        // A response in the shape that the Manifest declares.
        let want = if shape.pagination.is_some() { json!([{"id": 1}]) } else { json!({"id": 1}) };
        let mut response = match &shape.result {
            Some(path) => json!({ path.as_str(): want }),
            None => want.clone(),
        };
        if let Some(flag) = &manifest.errors.flag {
            response[flag] = json!(true);
        }
        let want = if shape.result.is_none() { response.clone() } else { want };
        mock.calls().clear();
        mock.reply(200, vec![], response);
        let credentials = if connector == "google-sheets" { json!({"accessToken": "SECRET-1"}) } else { token() };
        let engine = engine_with(manifest, flows(connector, operation, fields, json!({})), credentials).expect(&what);
        assert_eq!(run(&engine, json!({"payload": 0})).await.expect(&what), want, "{what}");
        let calls = mock.calls();
        assert_eq!(calls.len(), 1, "{what}");
        assert_eq!((calls[0].method.as_str(), calls[0].target.as_str()), (method, target.as_str()), "{what}");
        assert_eq!(calls[0].json(), body, "{what}");
        assert_eq!(calls[0].auth(), if connector == "telegram" { "" } else { "Bearer SECRET-1" }, "{what}");
        assert!(calls[0].headers["user-agent"].to_str().unwrap().starts_with("pnex-flow/"), "{what}");
    }
}

#[tokio::test]
async fn values_come_from_the_message_and_the_other_properties_stay() {
    let mock = Mock::start().await;
    mock.reply(200, vec![], json!({"ok": true, "ts": "9"}));
    let fields = json!({"channel": typed("msg", "channel"), "text": typed("jsonata", "'n=' & payload"),
                        "thread_ts": typed("msg", "absent")});
    let flows = flows("slack", "message.send", fields, json!({}));
    let engine = engine_with(mock.manifest("slack"), flows, token()).unwrap();
    let message = msg(json!({"payload": 5, "channel": "C9", "topic": "keep"}));
    let out = engine.run_once_with_inject(1, Duration::from_secs(10), vec![message]).await.unwrap();
    let out = serde_json::to_value(&out[0]).unwrap();
    assert_eq!((&out["topic"], &out["channel"], &out["payload"]["ts"]), (&json!("keep"), &json!("C9"), &json!("9")));
    assert_eq!(mock.calls()[0].json(), json!({"channel": "C9", "text": "n=5"}));
    // A required value that the message does not have: no request.
    let error = run(&engine, json!({"payload": 5})).await.unwrap_err();
    assert!(error.contains("`channel` has no value"), "{error}");
    assert_eq!(mock.calls().len(), 1);
}

#[tokio::test]
async fn a_path_value_cannot_call_another_url() {
    let mock = Mock::start().await;
    let fields = json!({"page_id": typed("msg", "payload")});
    let flows = flows("notion", "page.get", fields, json!({}));
    let engine = engine_with(mock.manifest("notion"), flows, token()).unwrap();
    assert!(run(&engine, json!({"payload": ".."})).await.is_err());
    assert!(run(&engine, json!({"payload": ""})).await.is_err());
    assert_eq!(mock.calls().len(), 0);
    run(&engine, json!({"payload": "../users?a=b#c"})).await.unwrap_err();
    run(&engine, json!({"payload": "x?a=b#c/%2e%2e"})).await.unwrap();
    assert_eq!(mock.calls()[0].target, "/v1/pages/x%3Fa%3Db%23c%2F%252e%252e");
}

#[test]
fn a_wrong_configuration_fails_at_the_deploy() {
    let check = |operation: &str, fields: Value, extra: Value| {
        let flows = flows("slack", operation, fields, extra);
        let manifest = Manifest::builtins().find(|m| m.id == "slack").unwrap();
        format!("{:#}", engine_with(manifest, flows, token()).map(drop).unwrap_err())
    };
    let ok = json!({"channel": text("C1")});
    assert!(check("message.fax", ok.clone(), json!({})).contains("unknown operation `message.fax`"));
    let unknown = json!({"channel": text("C1"), "colour": text("red")});
    assert!(check("message.send", unknown, json!({})).contains("unknown field `colour`"));
    assert!(check("message.send", json!({"channel": text("")}), json!({})).contains("`channel` is required"));
    let bad = |value: Value| json!({"channel": text("C1"), "blocks": value});
    assert!(check("message.send", bad(typed("json", "{")), json!({})).contains("field `blocks`"));
    assert!(check("message.send", bad(typed("jsonata", "(")), json!({})).contains("field `blocks`"));
    assert!(check("message.send", bad(typed("date", "x")), json!({})).contains("field `blocks`"));
    assert!(check("message.send", bad(json!("text")), json!({})).contains("field `blocks`"));
    assert!(check("message.send", ok.clone(), json!({"limit": "5"})).contains("has no `limit`"));
    assert!(check("message.list", ok.clone(), json!({"limit": "0"})).contains("`limit`"));
    assert!(check("message.send", ok, json!({"account": ""})).contains("no Account"));

    let flows =
        flows("github", "issue.list", json!({"owner": text("o"), "repo": text("r"), "state": text("lost")}), json!({}));
    let manifest = Manifest::builtins().find(|m| m.id == "github").unwrap();
    let error = format!("{:#}", engine_with(manifest, flows, token()).map(drop).unwrap_err());
    assert!(error.contains("one of open, closed, all"), "{error}");
}

#[test]
fn a_user_manifest_can_replace_one_of_the_binary() {
    let dir = std::env::temp_dir().join(format!("pnex-flow-connectors-{}", crate::utils::generate_str_uid()));
    std::fs::create_dir_all(&dir).unwrap();
    let good =
        include_str!("../../../connectors/slack.json").replace("\"name\": \"Slack\"", "\"name\": \"My <Slack>\"");
    std::fs::write(dir.join("a.json"), good).unwrap();
    std::fs::write(dir.join("b.json"), "{").unwrap();
    let registry = RegistryBuilder::default().with_connectors_dir(&dir).build().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(registry.connectors().len(), 5);
    let html = registry.types().unwrap().get_all_node_configs(None);
    assert!(html.contains("[red-module:pnex-flow-connectors/slack]") && html.contains("My \\u003cSlack>"));
    assert!(html.contains("data-template-name=\"connector-notion-account\"") && !html.contains("__TYPE__"));
}

#[test]
fn a_manifest_that_is_not_valid_is_refused() {
    let base: Value = serde_json::from_str(include_str!("../../../connectors/slack.json")).unwrap();
    let refused = |pointer: &str, value: Value| {
        let mut json = base.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        match json.pointer_mut(parent).unwrap() {
            Value::Array(list) => list[key.parse::<usize>().unwrap()] = value,
            object => object[key] = value,
        }
        Manifest::parse(&json.to_string()).map(drop).expect_err(pointer)
    };
    assert!(refused("/script", json!("alert(1)")).contains("unknown field"));
    assert!(refused("/format", json!(2)).contains("format 2"));
    refused("/id", json!("a/b"));
    refused("/source", json!([]));
    refused("/logins", json!([]));
    assert!(refused("/baseUrl", json!("http://slack.com/api")).contains("HTTPS"));
    assert!(refused("/baseUrl", json!("https://evil.example/api")).contains("hosts"));
    refused("/baseUrl", json!("https://u:p@slack.com/api"));
    refused("/headers", json!({"Authorization": "x"}));
    refused("/logins/1/tokenUrl", json!("https://slack.com.evil.example/token"));
    refused("/operations/0/method", json!("BREW"));
    refused("/operations/0/path", json!("/{channel}"));
    refused("/operations/0/fields/0/in", json!("header"));
    refused("/operations/1/id", json!("message.send"));
    refused("/operations/3/fields/0/in", json!("body"));
    refused("/operations/3/fields/0/name", json!("limit"));
}

#[tokio::test]
async fn a_cursor_gives_all_the_pages_up_to_the_limit() {
    let mock = Mock::start().await;
    let page = |ids: Value, next: Value| json!({"results": ids, "next_cursor": next});
    let fields = json!({"query": text("q")});
    mock.reply(200, vec![], page(json!([1, 2]), json!("c2"))).reply(200, vec![], page(json!([3]), Value::Null));
    let engine =
        engine_with(mock.manifest("notion"), flows("notion", "search", fields.clone(), json!({})), token()).unwrap();
    assert_eq!(run(&engine, json!({})).await.unwrap(), json!([1, 2, 3]));
    assert_eq!(mock.calls()[1].json(), json!({"query": "q", "page_size": 100, "start_cursor": "c2"}));

    mock.calls().clear();
    mock.reply(200, vec![], page(json!([1, 2]), json!("c2"))).reply(200, vec![], page(json!([3, 4]), json!("c3")));
    let limited = flows("notion", "search", fields.clone(), json!({"limit": "3"}));
    let engine = engine_with(mock.manifest("notion"), limited, token()).unwrap();
    assert_eq!(run(&engine, json!({})).await.unwrap(), json!([1, 2, 3]));
    assert_eq!(mock.calls().len(), 2);

    // A service that gives the same cursor again must not make an endless loop.
    mock.reply(200, vec![], page(json!([1]), json!("c"))).reply(200, vec![], page(json!([1]), json!("c")));
    let engine = engine_with(mock.manifest("notion"), flows("notion", "search", fields, json!({})), token()).unwrap();
    assert!(run(&engine, json!({})).await.unwrap_err().contains("same page"));
}

fn repos() -> Value {
    flows("github", "repo.list", json!({}), json!({}))
}

#[tokio::test]
async fn the_link_header_gives_the_next_page_on_a_permitted_host_only() {
    let mock = Mock::start().await;
    let next = format!("<{}>; rel=\"next\"", mock.url("/user/repos?page=2"));
    mock.reply(200, vec![("link", next)], json!([1])).reply(200, vec![], json!([2]));
    let engine = engine_with(mock.manifest("github"), repos(), token()).unwrap();
    assert_eq!(run(&engine, json!({})).await.unwrap(), json!([1, 2]));
    assert_eq!(mock.calls()[1].target, "/user/repos?page=2");

    let other = Mock::start().await;
    let next = format!("<{}>; rel=\"next\"", other.url("/steal"));
    mock.reply(200, vec![("link", next)], json!([1]));
    let error = run(&engine, json!({})).await.unwrap_err();
    assert!(error.contains("not in the Manifest"), "{error}");
    assert_eq!(other.calls().len(), 0);
}

#[tokio::test]
async fn a_redirect_stays_on_the_hosts_of_the_manifest() {
    let mock = Mock::start().await;
    let other = Mock::start().await;
    let engine = engine_with(mock.manifest("github"), repos(), token()).unwrap();
    mock.reply(302, vec![("location", "/moved".into())], json!({})).reply(200, vec![], json!([1]));
    assert_eq!(run(&engine, json!({})).await.unwrap(), json!([1]));
    assert_eq!(mock.calls()[1].target, "/moved");
    assert_eq!(mock.calls()[1].auth(), "Bearer SECRET-1");

    mock.reply(307, vec![("location", other.url("/steal"))], json!({}));
    assert!(run(&engine, json!({})).await.unwrap_err().contains("not in the Manifest"));
    assert_eq!(other.calls().len(), 0);

    for _ in 0..7 {
        mock.reply(302, vec![("location", "/loop".into())], json!({}));
    }
    assert!(run(&engine, json!({})).await.unwrap_err().contains("too many redirects"));
    mock.replies.lock().unwrap().clear();

    // A `POST` does not follow a redirect that changes its method.
    let send = json!({"channel": text("C1"), "text": text("x")});
    let engine = engine_with(mock.manifest("slack"), flows("slack", "message.send", send, json!({})), token()).unwrap();
    mock.calls().clear();
    mock.reply(302, vec![("location", "/moved".into())], json!({}));
    assert!(run(&engine, json!({})).await.unwrap_err().contains("HTTP 302"));
    assert_eq!(mock.calls().len(), 1);
}

#[tokio::test]
async fn a_rate_limit_is_repeated_and_an_unsure_failure_is_not() {
    let mock = Mock::start().await;
    let send = || {
        let flows = flows("telegram", "message.send", json!({"chat_id": text("1"), "text": text("x")}), json!({}));
        engine_with(mock.manifest("telegram"), flows, token()).unwrap()
    };
    let limited = |wait: u64| json!({"ok": false, "description": "slow", "parameters": {"retry_after": wait}});
    // The wait of the header, then the wait of the body.
    mock.reply(429, vec![("retry-after", "0".into())], limited(50));
    mock.reply(429, vec![], limited(1)).reply(200, vec![], json!({"ok": true, "result": 7}));
    let started = std::time::Instant::now();
    assert_eq!(run(&send(), json!({})).await.unwrap(), json!(7));
    assert!(started.elapsed() >= Duration::from_secs(1) && mock.calls().len() == 3);

    // A wait that is too long, and a limit that does not end.
    mock.calls().clear();
    mock.reply(429, vec![], limited(61));
    assert!(run(&send(), json!({})).await.unwrap_err().contains("try again after 61 s"));
    assert_eq!(mock.calls().len(), 1);
    mock.calls().clear();
    for _ in 0..5 {
        mock.reply(429, vec![], limited(0));
    }
    assert!(run(&send(), json!({})).await.unwrap_err().contains("rate limit"));
    assert_eq!(mock.calls().len(), 4);
    mock.replies.lock().unwrap().clear();

    // The message can be sent although the service gives an error: no second `POST`.
    for status in [500, 502, 503] {
        mock.calls().clear();
        mock.reply(status, vec![], json!({"ok": false, "description": "broken"}));
        assert!(run(&send(), json!({})).await.unwrap_err().contains(&format!("HTTP {status}: broken")));
        assert_eq!(mock.calls().len(), 1);
    }
}

/// A connection that closes without a response is an unsure failure too.
#[tokio::test]
async fn a_lost_response_is_not_repeated() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock = Mock { port: listener.local_addr().unwrap().port(), ..Default::default() };
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buffer = [0; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buffer).await;
        }
    });
    let flows = flows("telegram", "message.send", json!({"chat_id": text("1"), "text": text("x")}), json!({}));
    let engine = engine_with(mock.manifest("telegram"), flows, token()).unwrap();
    let error = run(&engine, json!({})).await.unwrap_err();
    assert!(!error.contains("SECRET-1"), "{error}");
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_error_does_not_show_the_credentials() {
    let mock = Mock::start().await;
    mock.reply(401, vec![], json!({"message": "bad token SECRET-1"}));
    let engine = engine_with(mock.manifest("github"), repos(), token()).unwrap();
    assert_eq!(run(&engine, json!({})).await.unwrap_err(), "GitHub: HTTP 401: bad token ***");
    // An error of a service that answers HTTP 200.
    mock.reply(200, vec![], json!({"ok": false, "error": "channel_not_found"}));
    let send = json!({"channel": text("C1"), "text": text("x")});
    let engine = engine_with(mock.manifest("slack"), flows("slack", "message.send", send, json!({})), token()).unwrap();
    assert_eq!(run(&engine, json!({})).await.unwrap_err(), "Slack: HTTP 200: channel_not_found");
    // Without a token: no request.
    let engine = engine_with(mock.manifest("github"), repos(), json!({})).unwrap();
    assert!(run(&engine, json!({})).await.unwrap_err().contains("no token"));
    assert_eq!(mock.calls().len(), 2);
}

fn client() -> Value {
    json!({"clientId": "ID", "clientSecret": "SECRET-2"})
}

fn stored(engine: &Engine, name: &str) -> String {
    let credentials = engine.node_credentials("a1").unwrap();
    credentials[name].as_str().unwrap_or_default().to_owned()
}

const REDIRECT: &str = "http://localhost:1888/connectors/oauth2/callback";

/// Start a login: the parameters of the authorization URL.
fn login(engine: &Engine) -> std::collections::HashMap<String, String> {
    let url = oauth2::start(engine, "a1", REDIRECT).unwrap();
    url::Url::parse(&url).unwrap().query_pairs().into_owned().collect()
}

fn callback(state: &str) -> oauth2::Callback {
    oauth2::Callback { state: state.to_owned(), code: Some("CODE".into()), error: None }
}

#[tokio::test]
async fn the_oauth2_login_saves_the_tokens() {
    let mock = Mock::start().await;
    let engine = engine_with(mock.manifest("github"), repos(), client()).unwrap();
    let saved = Arc::new(Mutex::new(Value::Null));
    let writer = saved.clone();
    engine.set_credentials_writer(move |credentials| {
        *writer.lock().unwrap() = credentials.clone();
        Ok(())
    });
    assert!(run(&engine, json!({})).await.unwrap_err().contains("not logged in"));

    let query = login(&engine);
    assert_eq!((query["client_id"].as_str(), query["scope"].as_str()), ("ID", "repo"));
    assert_eq!((query["redirect_uri"].as_str(), query["code_challenge_method"].as_str()), (REDIRECT, "S256"));
    mock.reply(200, vec![], json!({"access_token": "AT", "refresh_token": "RT", "expires_in": 3600}));
    assert_eq!(oauth2::finish(&engine, callback(&query["state"])).await.unwrap(), "GitHub");
    {
        let calls = mock.calls();
        let form: std::collections::HashMap<String, String> =
            url::form_urlencoded::parse(calls[0].body.as_bytes()).into_owned().collect();
        assert_eq!((form["grant_type"].as_str(), form["code"].as_str()), ("authorization_code", "CODE"));
        assert_eq!((form["client_secret"].as_str(), form["redirect_uri"].as_str()), ("SECRET-2", REDIRECT));
        use base64::Engine as _;
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(form["code_verifier"].as_bytes());
        assert_eq!(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest), query["code_challenge"]);
    }
    assert_eq!((stored(&engine, "accessToken"), stored(&engine, "refreshToken")), ("AT".into(), "RT".into()));
    // Without a user directory there is no key, so these credentials are not encrypted.
    // `tests/connectors.rs` checks the encrypted file.
    assert_eq!(saved.lock().unwrap()["a1"]["accessToken"], "AT");
    // The editor sees that there is a token, not the token.
    let editor = engine.node_credentials_for_editor("connector-github-account", "a1").to_string();
    assert!(!editor.contains("\"AT\"") && !editor.contains("SECRET-2"), "{editor}");

    // The `state` is for one use, and an unknown one is refused.
    assert!(oauth2::finish(&engine, callback(&query["state"])).await.is_err());
    assert!(oauth2::finish(&engine, callback("")).await.is_err());
    assert_eq!(mock.calls().len(), 1);

    mock.reply(200, vec![], json!([1]));
    assert_eq!(run(&engine, json!({})).await.unwrap(), json!([1]));
    assert_eq!(mock.calls()[1].auth(), "Bearer AT");
}

#[tokio::test]
async fn an_oauth2_login_ends_and_can_be_refused() {
    let mock = Mock::start().await;
    let engine =
        engine_with(mock.manifest("notion"), flows("notion", "search", json!({}), json!({})), client()).unwrap();
    let query = login(&engine);
    assert!(query["owner"] == "user" && !query.contains_key("code_challenge") && !query.contains_key("scope"));
    oauth2::age(&query["state"], oauth2::LIFETIME);
    assert!(oauth2::finish(&engine, callback(&query["state"])).await.is_err());

    let state = login(&engine)["state"].clone();
    let refused = oauth2::Callback { state: state.clone(), code: None, error: Some("access_denied".into()) };
    assert!(oauth2::finish(&engine, refused).await.unwrap_err().to_string().contains("access_denied"));
    assert!(oauth2::finish(&engine, callback(&state)).await.is_err());
    assert_eq!(mock.calls().len(), 0);

    // Notion takes the client in `Basic` and a JSON body. The error text has no secret.
    mock.reply(400, vec![], json!({"error": "invalid_grant", "error_description": "SECRET-2"}));
    let state = login(&engine)["state"].clone();
    let error = oauth2::finish(&engine, callback(&state)).await.unwrap_err().to_string();
    assert!(error.contains("invalid_grant") && !error.contains("SECRET-2"), "{error}");
    assert_eq!(mock.calls()[0].auth(), "Basic SUQ6U0VDUkVULTI=");
    assert_eq!(mock.calls()[0].json()["code"], "CODE");

    assert!(oauth2::start(&engine, "a1", "https://evil.example/").is_err());
    assert!(oauth2::start(&engine, "1", REDIRECT).is_err());
}

fn tokens(expires_at: u64) -> Value {
    json!({"clientId": "ID", "clientSecret": "SECRET-2", "accessToken": "OLD", "refreshToken": "R1",
           "expiresAt": expires_at.to_string()})
}

#[tokio::test]
async fn an_access_token_is_renewed() {
    let mock = Mock::start().await;
    // Before its end. A service without rotation keeps the refresh token.
    let engine = engine_with(mock.manifest("github"), repos(), tokens(unix_now() + 10)).unwrap();
    mock.reply(200, vec![], json!({"access_token": "NEW", "expires_in": 3600})).reply(200, vec![], json!([1]));
    assert_eq!(run(&engine, json!({})).await.unwrap(), json!([1]));
    assert!(mock.calls()[0].body.contains("refresh_token=R1"));
    assert_eq!(mock.calls()[1].auth(), "Bearer NEW");
    assert_eq!(stored(&engine, "refreshToken"), "R1");

    // After a 401, one time only.
    mock.calls().clear();
    let engine = engine_with(mock.manifest("github"), repos(), tokens(unix_now() + 3600)).unwrap();
    mock.reply(401, vec![], json!({"message": "expired"}));
    mock.reply(200, vec![], json!({"access_token": "NEW", "refresh_token": "R2"}));
    mock.reply(401, vec![], json!({"message": "revoked"}));
    assert_eq!(run(&engine, json!({})).await.unwrap_err(), "GitHub: HTTP 401: revoked");
    assert_eq!((mock.calls().len(), stored(&engine, "refreshToken")), (3, "R2".into()));

    // A refresh that the service refuses.
    let engine = engine_with(mock.manifest("github"), repos(), tokens(1)).unwrap();
    mock.reply(400, vec![], json!({"error": "bad_refresh_token"}));
    assert!(run(&engine, json!({})).await.unwrap_err().contains("bad_refresh_token"));
}

#[tokio::test]
async fn requests_at_the_same_time_share_one_refresh() {
    let mock = Mock::start().await;
    let engine = engine_with(mock.manifest("github"), repos(), tokens(1)).unwrap();
    mock.reply(200, vec![], json!({"access_token": "NEW", "refresh_token": "R2", "expires_in": 3600}));
    let node = engine.find_global_node_by_id(&"a1".parse().unwrap()).unwrap();
    let account = node.as_any().downcast_ref::<super::account::AccountNode>().unwrap();
    assert!(matches!(account.login(), Login::Oauth2(_)));
    let results = futures_util::future::join_all((0..20).map(|_| account.token())).await;
    assert!(results.into_iter().all(|token| token.unwrap() == "NEW"));
    assert_eq!(mock.calls().len(), 1);
}
