//! The triggers against a local fake of each service. No test calls a real service.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use serde_json::{Map, Value, json};

use super::manifest::insert;
use super::tests::Mock;
use super::trigger::is_signed;
use super::{Manifest, unix_now};
use crate::runtime::engine::Engine;
use crate::runtime::http_node::HttpNodeApp;
use crate::runtime::registry::{RegistryBuilder, RegistryHandle};

/// The answer of the service: the status, the `Link` header and the body.
type Answer = (u16, String, Value);
type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// A service that keeps `METHOD /path` and the body of each request.
struct Service {
    calls: Calls,
    registry: RegistryHandle,
    dir: PathBuf,
    /// One receiver for a token in this process: each test has its own.
    token: String,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const PUBLIC: &str = "https://flows.example.com/api";
const HOOK: &str = "https://flows.example.com/api/connectors/webhook/1";

fn sign(secret: &str, text: &str) -> String {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    hex::encode(aws_lc_rs::hmac::sign(&key, text.as_bytes()))
}

impl Service {
    async fn start<F>(connector: &str, answer: impl Fn(&str, &Value) -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Answer> + Send + 'static,
    {
        Self::with(|mock| mock.manifest(connector), answer).await
    }

    async fn with<F>(
        manifest: impl FnOnce(Mock) -> Manifest,
        answer: impl Fn(&str, &Value) -> F + Send + Sync + 'static,
    ) -> Self
    where
        F: Future<Output = Answer> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls = Calls::default();
        let (seen, answer) = (calls.clone(), Arc::new(answer));
        let app = axum::Router::new().fallback(move |request: Request| {
            let (seen, answer) = (seen.clone(), answer.clone());
            async move {
                let call = format!("{} {}", request.method(), request.uri());
                let body = axum::body::to_bytes(request.into_body(), usize::MAX).await.unwrap();
                let body = serde_json::from_slice(&body).unwrap_or_default();
                let reply = answer(&call, &body);
                seen.lock().unwrap().push((call, body));
                let (status, link, body) = reply.await;
                (StatusCode::from_u16(status).unwrap(), [("link", link)], axum::Json(body))
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        let manifest = manifest(Mock::on(port));
        let registry = RegistryBuilder::default().with_connector(manifest).build().unwrap();
        let dir = std::env::temp_dir().join(format!("pnex-flow-trigger-{}-{port}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Service { calls, registry, dir, token: format!("TOKEN-{port}") }
    }

    fn config(&self, web: Value) -> config::Config {
        config::Config::try_from(&json!({"home_dir": self.dir.to_str().unwrap(), "web": web})).unwrap()
    }

    fn try_engine(&self, flows: Value, web: Value) -> crate::Result<Engine> {
        // The Connector takes the part of its login.
        let account =
            json!({"token": self.token, "user": "USER", "accessToken": "AT", "clientId": "ID", "clientSecret": "S"});
        let credentials = json!({"a1": account, "a2": {"token": "OTHER"}, "1": {"secret": "SIGN"}});
        let credentials = if web.get("noSecret").is_some() { json!({"a1": account}) } else { credentials };
        Engine::with_json_and_credentials(&self.registry, flows, credentials, Some(self.config(web)))
    }

    fn engine(&self, flows: Value) -> Engine {
        self.try_engine(flows, json!({"connectorPublicUrl": PUBLIC, "httpNodeRoot": "/api"})).unwrap()
    }

    fn state_file(&self) -> PathBuf {
        self.dir.join("connectors-state/0000000000000001.json")
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.state_file()).unwrap()).unwrap()
    }

    fn count(&self, text: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|(call, _)| call.contains(text)).count()
    }

    fn body(&self, text: &str) -> Value {
        self.calls.lock().unwrap().iter().rfind(|(call, _)| call.contains(text)).unwrap().1.clone()
    }

    async fn wait(&self, text: &str, count: usize) {
        until(|| self.count(text) >= count, text).await;
    }
}

async fn until(done: impl Fn() -> bool, what: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "timeout: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// `trigger -> test-once`, and a `catch` node to the same end.
fn flows(connector: &str, trigger: &str, fields: Value) -> Value {
    json!([
        {"id": "100", "type": "tab"},
        {"id": "a1", "type": format!("connector-{connector}-account"), "auth": ""},
        {"id": "1", "z": "100", "type": format!("connector-{connector}-trigger"), "account": "a1",
         "trigger": trigger, "fields": fields, "interval": "", "wires": [["2"]]},
        {"id": "3", "z": "100", "type": "catch", "scope": null, "wires": [["2"]]},
        {"id": "2", "z": "100", "type": "test-once"}
    ])
}

/// Start the engine and wait for the address of its webhook.
async fn start(engine: &Engine) {
    engine.start().await.unwrap();
    until(|| !engine.http_node_routes().is_empty(), "the route").await;
}

/// The messages that the flow has, and the next ones until there are `count`.
async fn take(engine: &Engine, count: usize) -> Vec<Value> {
    let mut msgs = Vec::new();
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        for msg in engine.drain_final_msgs().await {
            msgs.push(serde_json::to_value(msg.unwrap_async().await).unwrap());
        }
        if msgs.len() >= count {
            return msgs;
        }
        assert!(Instant::now() < end, "timeout: {} of {count} messages", msgs.len());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Start, wait for `count` messages and some more time, then stop: all the messages.
async fn run(engine: &Engine, count: usize) -> Vec<Value> {
    engine.start().await.unwrap();
    let mut msgs = take(engine, count).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    engine.stop().await.unwrap();
    msgs.extend(take(engine, 0).await);
    msgs
}

fn ids(msgs: &[Value]) -> Vec<&str> {
    msgs.iter().map(|m| m["eventId"].as_str().unwrap_or_else(|| panic!("no event: {m}"))).collect()
}

async fn post(engine: &Engine, headers: &[(&'static str, String)], body: &str) -> (u16, String) {
    let app = HttpNodeApp::from_settings(&json!({"httpNodeRoot": "/api"})).unwrap().unwrap();
    let mut request = Request::post("/api/connectors/webhook/1").body(Body::from(body.to_owned())).unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(HeaderName::from_static(name), HeaderValue::from_str(value).unwrap());
    }
    let Ok(response) = app.handle(Some(engine), request).await else { return (404, String::new()) };
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn value(kind: &str, value: &str) -> Value {
    json!({"type": kind, "value": value})
}

fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
    list.iter().map(|(n, v)| (HeaderName::from_static(n), HeaderValue::from_str(v).unwrap())).collect()
}

#[test]
fn a_signature_is_the_one_of_the_public_docs() {
    let verify = |connector: &str| {
        let manifest = Manifest::builtins().find(|m| m.id == connector).unwrap();
        manifest.triggers.iter().find_map(|t| t.webhook.clone()).unwrap().verify
    };
    // docs.github.com, "Validating webhook deliveries".
    let (github, secret) = (verify("github"), "It's a Secret to Everybody");
    let good = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
    let check = |signature: &str, body: &str| {
        is_signed(&github, secret, &headers(&[("x-hub-signature-256", signature)]), body.as_bytes(), 0)
    };
    assert!(check(good, "Hello, World!"));
    assert!(!check(good, "Hello, World?") && !check(&good[7..], "Hello, World!") && !check("sha256=", "Hello, World!"));
    assert!(!is_signed(&github, secret, &HeaderMap::new(), b"Hello, World!", 0));

    // docs.slack.dev, "Verifying requests from Slack".
    let (slack, time) = (verify("slack"), 1531420618);
    let body = "token=xyzz0WbapA4vBCDEFasx0q6G&team_id=T1DC2JH3J&team_domain=testteamnow&channel_id=G8PSS9T3V&channel_name=foobar&user_id=U2CERLKJA&user_name=roadrunner&command=%2Fwebhook-collect&text=&response_url=https%3A%2F%2Fhooks.slack.com%2Fcommands%2FT1DC2JH3J%2F397700885554%2F96rGlfmibIGlgcZRskXaIFfN&trigger_id=398738663015.47445629121.803a0bc887a14d10d2c447fce8b6703c";
    let signature = "v0=a2114d57b48eac39b9ad189dd8316235a7b4a8d21a10bd27519666489c69b503";
    let check = |time: &str, now: u64| {
        let headers = headers(&[("x-slack-signature", signature), ("x-slack-request-timestamp", time)]);
        is_signed(&slack, "8f742231b10e8888abcd99yyyzzz85a5", &headers, body.as_bytes(), now)
    };
    assert!(check("1531420618", time) && check("1531420618", time + 300) && check("1531420618", time - 300));
    assert!(!check("1531420618", time + 301) && !check("1531420619", time) && !check("", time));

    let telegram = verify("telegram");
    let check = |v: &str| is_signed(&telegram, "abc", &headers(&[("x-telegram-bot-api-secret-token", v)]), b"", 0);
    assert!(check("abc") && !check("abd") && !check("abcd") && !check(""));
}

#[test]
fn a_bad_trigger_refuses_the_manifest() {
    let refused = |connector: &str, change: &dyn Fn(&mut Value)| {
        let mut json: Value = serde_json::from_str(match connector {
            "github" => include_str!("../../../connectors/github.json"),
            _ => include_str!("../../../connectors/telegram.json"),
        })
        .unwrap();
        change(&mut json["triggers"][0]);
        Manifest::parse(&json.to_string()).unwrap_err()
    };
    let hook = "/webhook/register";
    type Change = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Change, &str)> = vec![
        ("telegram", Box::new(|t| t["colour"] = json!(1)), "unknown field"),
        ("telegram", Box::new(|t| t["poll"] = Value::Null), "`webhook` or a `poll`"),
        ("telegram", Box::new(|t| t["poll"]["interval"] = json!(51)), "bad `interval`"),
        ("telegram", Box::new(|t| t["poll"]["request"]["body"]["x"] = json!("{secret}")), "`{secret}` is not known"),
        ("telegram", Box::new(|t| t["fields"][0]["in"] = json!("body")), "no `in`"),
        ("telegram", Box::new(|t| t["fields"][0]["name"] = json!("cursor")), "bad or double name"),
        ("github", Box::new(|t| t["webhook"]["secret"] = json!("S")), "not both"),
        ("github", Box::new(move |t| t.pointer_mut(hook).unwrap()["remove"]["path"] = json!("/{id}")), "`{id}` is not"),
        ("github", Box::new(|t| t["webhook"]["verify"] = json!({"md5": {}})), "unknown variant"),
    ];
    for (connector, change, wanted) in cases {
        let error = refused(connector, &*change);
        assert!(error.contains(wanted), "{wanted}: {error}");
    }
}

#[tokio::test]
async fn a_wrong_trigger_fails_at_the_deploy() {
    let service = Service::start("slack", |_, _| async { (200, String::new(), json!({})) }).await;
    let web = json!({"connectorPublicUrl": PUBLIC});
    let refused = |flows: Value, web: &Value| service.try_engine(flows, web.clone()).unwrap_err().to_string();
    let telegram = |fields: Value| flows("telegram", "update.webhook", fields);
    let updates = json!({"updates": value("json", "[]")});
    assert!(refused(flows("slack", "nothing", json!({})), &web).contains("unknown trigger"));
    assert!(refused(telegram(json!({})), &web).contains("`updates` is required"));
    assert!(refused(telegram(json!({"updates": value("msg", "x")})), &web).contains("in a trigger"));
    assert!(refused(telegram(updates.clone()), &json!({})).contains("connectorPublicUrl"));
    for url in ["http://flows.example.com", "https://u:p@flows.example.com", "flows"] {
        assert!(refused(telegram(updates.clone()), &json!({"connectorPublicUrl": url})).contains("connectorPublicUrl"));
    }
    let web = |more: Value| {
        let mut web = web.clone();
        web.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        web
    };
    assert!(refused(telegram(updates.clone()), &web(json!({"httpNodeRoot": false}))).contains("httpNodeRoot"));
    let auth = web(json!({"httpNodeAuth": {"user": "u", "pass": "5f4dcc3b5aa765d61d8327deb882cf99"}}));
    assert!(refused(telegram(updates.clone()), &auth).contains("httpNodeAuth"));
    assert!(refused(flows("slack", "event", json!({})), &web(json!({"noSecret": 1}))).contains("secret"));
    let mut wrong = flows("telegram", "update.poll", updates.clone());
    wrong[2]["interval"] = json!("60");
    assert!(refused(wrong, &web(json!({}))).contains("from 1 to 50"));

    // Without a user directory there is no place for the state.
    let slack = flows("slack", "event", json!({}));
    let credentials = json!({"1": {"secret": "SIGN"}});
    let error = Engine::with_json_and_credentials(&service.registry, slack, credentials, None).unwrap_err();
    assert!(error.to_string().contains("home_dir"), "{error}");

    // A trigger in a subflow has no stable id.
    let mut nodes = flows("slack", "event", json!({}));
    nodes[2]["z"] = json!("5f");
    nodes[2]["wires"] = json!([[]]);
    let nodes = nodes.as_array_mut().unwrap();
    nodes.push(json!({"id": "5f", "type": "subflow", "name": "s", "in": [], "out": []}));
    nodes.push(json!({"id": "9", "z": "100", "type": "subflow:5f", "wires": []}));
    let error = refused(json!(nodes), &web(json!({})));
    assert!(error.contains("subflow"), "{error}");
}

// ---- GitHub: a webhook that the runtime makes

/// The hooks of a repository, with the failed delivery `LOST` and the good one `GIVEN`.
async fn github() -> (Service, Arc<Mutex<Vec<Value>>>) {
    let hooks = Arc::new(Mutex::new(Vec::<Value>::new()));
    let list = hooks.clone();
    let service = Service::start("github", move |call, body| {
        let mut hooks = list.lock().unwrap();
        let answer = match call {
            "GET /repos/o/r/hooks?per_page=100" => (200, json!(*hooks)),
            "POST /repos/o/r/hooks" => {
                let mut hook = body.clone();
                hook["id"] = json!(77);
                hooks.push(hook);
                (201, json!({"id": 77}))
            }
            "PATCH /repos/o/r/hooks/77" => {
                hooks[0]["events"] = body["events"].clone();
                (200, json!({"id": 77}))
            }
            "DELETE /repos/o/r/hooks/77" => {
                hooks.clear();
                (204, Value::Null)
            }
            "GET /repos/o/r/hooks/77/deliveries?per_page=100" => (
                200,
                json!([
                    {"id": 6, "guid": "KNOWN", "status": "failed to connect to host"},
                    {"id": 5, "guid": "GIVEN", "status": "OK"},
                    {"id": 4, "guid": "LOST", "status": "Service Unavailable"},
                    {"id": 3, "guid": "LOST", "status": "failed to connect to host"},
                    {"id": 2, "guid": "GIVEN", "status": "timed out"},
                ]),
            ),
            "POST /repos/o/r/hooks/77/deliveries/3/attempts" => (202, json!({})),
            _ => (404, json!({"message": "Not Found"})),
        };
        async move { (answer.0, String::new(), answer.1) }
    })
    .await;
    (service, hooks)
}

fn repository(events: &str) -> Value {
    let fields = json!({"owner": value("str", "o"), "repo": value("str", "r"), "events": value("json", events)});
    flows("github", "repository.event", fields)
}

fn github_headers(secret: &str, id: &str, event: &str, body: &str) -> Vec<(&'static str, String)> {
    vec![
        ("x-hub-signature-256", format!("sha256={}", sign(secret, body))),
        ("x-github-delivery", id.to_owned()),
        ("x-github-event", event.to_owned()),
    ]
}

#[tokio::test]
async fn a_github_webhook_lives_as_long_as_its_node() {
    let (service, hooks) = github().await;
    let engine = service.engine(repository(r#"["push"]"#));
    start(&engine).await;
    service.wait("POST /repos/o/r/hooks", 1).await;
    let hook = service.body("POST /repos/o/r/hooks");
    assert_eq!((&hook["name"], &hook["events"]), (&json!("web"), &json!(["push"])));
    assert_eq!((&hook["config"]["url"], &hook["config"]["content_type"]), (&json!(HOOK), &json!("json")));
    let secret = hook["config"]["secret"].as_str().unwrap().to_owned();
    assert!(secret.len() == 64 && secret != service.token);

    // A ping is not an event. A request without a valid signature is refused.
    let body = r#"{"ref":"refs/heads/main","text":"é"}"#;
    assert_eq!(post(&engine, &github_headers(&secret, "G0", "ping", "{}"), "{}").await.0, 200);
    assert_eq!(post(&engine, &github_headers("other", "G1", "push", body), body).await.0, 401);
    assert_eq!(post(&engine, &[], body).await.0, 401);
    assert_eq!(post(&engine, &github_headers(&secret, "G1", "push", "no"), "no").await.0, 400);
    let (first, second) = (github_headers(&secret, "G1", "push", body), github_headers(&secret, "G2", "push", body));
    let (msgs, _) = tokio::join!(take(&engine, 2), async {
        // The same delivery two times gives one message.
        for headers in [&first, &first, &second] {
            assert_eq!(post(&engine, headers, body).await.0, 200);
        }
    });
    assert_eq!(ids(&msgs), ["G1", "G2"]);
    assert_eq!((&msgs[0]["topic"], &msgs[0]["payload"]["text"]), (&json!("push"), &json!("é")));
    until(|| service.state()["hook"].is_object(), "the hook in the state").await;
    engine.stop().await.unwrap();
    assert_eq!(post(&engine, &second, body).await.0, 404);

    // A restart does not make the webhook again, and it knows the old deliveries.
    let engine = service.engine(repository(r#"["push"]"#));
    start(&engine).await;
    service.wait("GET /repos/o/r/hooks?", 2).await;
    assert_eq!(post(&engine, &second, body).await.0, 200);
    assert_eq!(service.state()["pending"], json!([]));
    assert_eq!((service.count("POST /repos/o/r/hooks"), service.count("PATCH")), (1, 0));

    // Another event list changes the webhook.
    let registry = service.registry.clone();
    engine.redeploy_flows(repository(r#"["push","issues"]"#), &registry, None).await.unwrap();
    service.wait("PATCH", 1).await;
    assert_eq!(service.body("PATCH")["events"], json!(["push", "issues"]));
    assert_eq!(service.body("PATCH")["config"]["secret"], json!(secret));

    // The webhook goes with its node. The token is in no file and in no address.
    let text = std::fs::read_to_string(service.state_file()).unwrap();
    assert!(!text.contains(&service.token) && !text.contains(&secret));
    engine.redeploy_flows(json!([{"id": "100", "type": "tab"}]), &registry, None).await.unwrap();
    assert!(hooks.lock().unwrap().is_empty() && service.count("DELETE") == 1);
    assert!(!service.state_file().exists());
    engine.stop().await.unwrap();
}

#[tokio::test]
async fn a_github_webhook_that_somebody_deleted_comes_back() {
    let (service, hooks) = github().await;
    let run_once = async || {
        let engine = service.engine(repository(r#"["push"]"#));
        engine.start().await.unwrap();
        service.wait("GET /repos/o/r/hooks?", 1).await;
        until(|| service.state_file().exists() && service.state()["hook"].is_object(), "the hook").await;
        engine.stop().await.unwrap();
        service.calls.lock().unwrap().retain(|(call, _)| call.starts_with("POST"));
    };
    run_once().await;
    hooks.lock().unwrap().clear();
    let engine = service.engine(repository(r#"["push"]"#));
    engine.start().await.unwrap();
    service.wait("POST /repos/o/r/hooks", 2).await;
    engine.stop().await.unwrap();

    // A lost state: the webhook with the same address is taken again, not doubled.
    std::fs::remove_file(service.state_file()).unwrap();
    let engine = service.engine(repository(r#"["push"]"#));
    engine.start().await.unwrap();
    service.wait("PATCH", 1).await;
    engine.stop().await.unwrap();
    assert_eq!(hooks.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_deliveries_of_the_stopped_time_are_asked_again() {
    let (service, hooks) = github().await;
    let mut json: Value = serde_json::from_str(include_str!("../../../connectors/github.json")).unwrap();
    json["triggers"][0]["webhook"]["register"]["recover"]["delay"] = json!(0);
    let recover = json["triggers"][0]["webhook"]["register"]["recover"].clone();
    let mut manifest = (**service.registry.connectors().iter().find(|m| m.id == "github").unwrap()).clone();
    let register = manifest.triggers[0].webhook.as_mut().unwrap().register.as_mut().unwrap();
    register.recover = Some(serde_json::from_value(recover).unwrap());
    let mut service = service;
    service.registry = RegistryBuilder::default().with_connector(manifest).build().unwrap();

    // A new webhook has no lost delivery.
    let engine = service.engine(repository(r#"["push"]"#));
    start(&engine).await;
    until(|| service.state_file().exists() && service.state()["hook"].is_object(), "the hook").await;
    let secret = hooks.lock().unwrap()[0]["config"]["secret"].as_str().unwrap().to_owned();
    let (msgs, answer) = tokio::join!(take(&engine, 1), async {
        post(&engine, &github_headers(&secret, "KNOWN", "push", "{}"), "{}").await
    });
    assert_eq!((ids(&msgs), answer.0), (vec!["KNOWN"], 200));
    engine.stop().await.unwrap();
    assert_eq!(service.count("deliveries"), 0);

    // `LOST` failed two times: one request, for the oldest delivery.
    let engine = service.engine(repository(r#"["push"]"#));
    start(&engine).await;
    service.wait("attempts", 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    engine.stop().await.unwrap();
    assert_eq!((service.count("attempts"), service.count("/deliveries/3/attempts")), (1, 1));
}

// ---- Slack and Notion: a webhook that the user makes

fn slack_headers(secret: &str, time: u64, body: &str) -> Vec<(&'static str, String)> {
    let signature = format!("v0={}", sign(secret, &format!("v0:{time}:{body}")));
    vec![("x-slack-signature", signature), ("x-slack-request-timestamp", time.to_string())]
}

fn slack_event(id: &str) -> String {
    json!({"token": "LEGACY", "type": "event_callback", "event_id": id, "event": {"type": "message", "text": "hi"}})
        .to_string()
}

#[tokio::test]
async fn slack_events_need_a_signature_and_come_one_time() {
    let service = Service::start("slack", |_, _| async { (200, String::new(), json!({})) }).await;
    let engine = service.engine(flows("slack", "event", json!({})));
    start(&engine).await;
    let now = unix_now();
    let hello = r#"{"type":"url_verification","challenge":"C-1","token":"LEGACY"}"#;
    assert_eq!(post(&engine, &slack_headers("SIGN", now, hello), hello).await, (200, "C-1".into()));
    assert_eq!(post(&engine, &slack_headers("WRONG", now, hello), hello).await.0, 401);
    let body = slack_event("E1");
    assert_eq!(post(&engine, &slack_headers("SIGN", now - 400, &body), &body).await.0, 401);
    let (msgs, _) = tokio::join!(take(&engine, 1), async {
        for _ in 0..2 {
            assert_eq!(post(&engine, &slack_headers("SIGN", now, &body), &body).await.0, 200);
        }
    });
    assert_eq!(msgs[0]["payload"], json!({"type": "message", "text": "hi"}));
    assert_eq!((&msgs[0]["topic"], &msgs[0]["eventId"]), (&json!("message"), &json!("E1")));

    // The service says that it dropped events: an error for the `catch` node.
    let limited = r#"{"type":"app_rate_limited","minute_rate_limited":1}"#;
    let (msgs, answer) =
        tokio::join!(take(&engine, 1), async { post(&engine, &slack_headers("SIGN", now, limited), limited).await });
    assert!(msgs[0]["error"]["message"].as_str().unwrap().contains("app_rate_limited") && answer.0 == 200);
    engine.stop().await.unwrap();

    // A repeat after a restart is a duplicate.
    let engine = service.engine(flows("slack", "event", json!({})));
    let next = slack_event("E2");
    let (msgs, _) = tokio::join!(run(&engine, 1), async {
        until(|| !engine.http_node_routes().is_empty(), "the route").await;
        for body in [&body, &next] {
            assert_eq!(post(&engine, &slack_headers("SIGN", now, body), body).await.0, 200);
        }
    });
    assert_eq!(ids(&msgs), ["E2"]);
    assert!(service.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_body_that_is_too_large_is_refused() {
    let service = Service::start("slack", |_, _| async { (200, String::new(), json!({})) }).await;
    let web = json!({"apiMaxLength": "1kb", "httpNodeRoot": "/api"});
    let engine = service.try_engine(flows("slack", "event", json!({})), web).unwrap();
    start(&engine).await;
    let body = " ".repeat(1025);
    assert_eq!(post(&engine, &slack_headers("SIGN", unix_now(), &body), &body).await.0, 413);
    engine.stop().await.unwrap();
}

#[tokio::test]
async fn an_event_that_is_not_on_the_disk_is_refused() {
    let service = Service::start("slack", |_, _| async { (200, String::new(), json!({})) }).await;
    let engine = service.engine(flows("slack", "event", json!({})));
    start(&engine).await;
    // A file at the place of the directory: no write is possible.
    std::fs::write(service.dir.join("connectors-state"), "").unwrap();
    let body = slack_event("E1");
    let send = async || post(&engine, &slack_headers("SIGN", unix_now(), &body), &body).await.0;
    let (msgs, status) = tokio::join!(take(&engine, 1), send());
    assert!(status == 503 && msgs[0]["error"]["message"].as_str().unwrap().contains("cannot"), "{msgs:?}");
    // The service repeats the event later.
    std::fs::remove_file(service.dir.join("connectors-state")).unwrap();
    let (msgs, status) = tokio::join!(take(&engine, 1), send());
    assert_eq!((ids(&msgs), status), (vec!["E1"], 200));
    engine.stop().await.unwrap();
}

#[tokio::test]
async fn notion_gives_its_secret_one_time() {
    let service = Service::start("notion", |_, _| async { (200, String::new(), json!({})) }).await;
    let web = json!({"httpNodeRoot": "/api", "noSecret": true});
    let engine = service.try_engine(flows("notion", "event", json!({})), web).unwrap();
    start(&engine).await;
    let event = r#"{"id":"N1","type":"page.created","entity":{"id":"p1","type":"page"}}"#;
    let headers = |secret: &str, body: &str| vec![("x-notion-signature", format!("sha256={}", sign(secret, body)))];
    assert_eq!(post(&engine, &headers("", event), event).await.0, 401);
    let first = r#"{"verification_token":"secret_1"}"#;
    assert_eq!(post(&engine, &[], first).await.0, 200);
    assert_eq!(engine.node_credentials_for_editor("connector-notion-trigger", "1"), json!({"secret": "secret_1"}));
    // Nobody can change the secret after that.
    assert_eq!(post(&engine, &[], r#"{"verification_token":"other"}"#).await.0, 401);
    let (msgs, answer) =
        tokio::join!(take(&engine, 1), async { post(&engine, &headers("secret_1", event), event).await });
    assert_eq!((answer.0, &msgs[0]["topic"]), (200, &json!("page.created")));
    assert_eq!(msgs[0]["payload"]["entity"]["id"], "p1");
    assert!(!msgs[0].to_string().contains("secret_1"));
    engine.stop().await.unwrap();
    assert!(!std::fs::read_to_string(service.state_file()).unwrap().contains("secret_1"));
}

// ---- Telegram: a poll with an offset

/// The updates of a bot, as the Bot API keeps them: an offset confirms the ones before it.
#[derive(Clone, Default)]
struct Bot(Arc<Mutex<(Vec<i64>, u16)>>);

impl Bot {
    fn add(&self, ids: impl IntoIterator<Item = i64>) {
        self.0.lock().unwrap().0.extend(ids);
    }

    async fn start(&self) -> Service {
        let bot = self.clone();
        Service::start("telegram", move |call, body| {
            let (answer, wait) = bot.answer(call, body);
            async move {
                tokio::time::sleep(wait).await;
                answer
            }
        })
        .await
    }

    fn answer(&self, call: &str, body: &Value) -> (Answer, Duration) {
        let mut bot = self.0.lock().unwrap();
        let ok = |result: Value| (200, String::new(), json!({"ok": true, "result": result}));
        if call.contains("/sendMessage") {
            // The next node is slow.
            return (ok(json!({})), Duration::from_secs(1));
        }
        if !call.contains("/getUpdates") {
            return (ok(json!({"url": ""})), Duration::ZERO);
        }
        if bot.1 != 0 {
            return ((bot.1, String::new(), json!({"ok": false, "description": "down"})), Duration::ZERO);
        }
        match body["offset"].as_i64() {
            Some(-1) => {
                let last = bot.0.last().copied();
                bot.0 = last.into_iter().collect();
            }
            Some(offset) => bot.0.retain(|id| *id >= offset),
            None => {}
        }
        let updates: Vec<Value> =
            bot.0.iter().take(100).map(|id| json!({"update_id": id, "message": {"text": format!("m{id}")}})).collect();
        // A short "long poll".
        let wait = if updates.is_empty() { Duration::from_millis(20) } else { Duration::ZERO };
        (ok(json!(updates)), wait)
    }
}

fn updates() -> Value {
    flows("telegram", "update.poll", json!({"updates": value("json", "[]")}))
}

#[tokio::test]
async fn a_poll_gives_each_event_one_time_over_restarts() {
    let bot = Bot::default();
    bot.add(1..=5);
    let service = bot.start().await;
    // The first run gives no old event, and its request does not wait.
    let engine = service.engine(updates());
    engine.start().await.unwrap();
    service.wait("getUpdates", 2).await;
    let first = service.calls.lock().unwrap()[0].1.clone();
    assert_eq!(first, json!({"offset": -1, "timeout": 0, "allowed_updates": []}));
    assert_eq!(service.body("getUpdates")["timeout"], 50);
    bot.add([6, 7]);
    let msgs = take(&engine, 2).await;
    assert_eq!((ids(&msgs), &msgs[0]["payload"]["message"]["text"]), (vec!["6", "7"], &json!("m6")));
    engine.stop().await.unwrap();

    // The events of the stopped time come after the restart, each one time.
    let mut all = Vec::new();
    for round in 0..4 {
        bot.add((0..30).map(|i| 8 + round * 30 + i));
        let engine = service.engine(updates());
        // The stop comes in the middle of the events for the first rounds.
        engine.start().await.unwrap();
        let count = if round == 3 { 120 - all.len() } else { 17 };
        all.extend(take(&engine, count).await);
        engine.stop().await.unwrap();
        all.extend(take(&engine, 0).await);
    }
    let wanted: Vec<String> = (8..128).map(|id| id.to_string()).collect();
    assert_eq!(ids(&all), wanted);
    assert!(run(&service.engine(updates()), 0).await.is_empty());

    // After an empty answer, the bot can start again with lower ids.
    bot.add([3]);
    assert_eq!(ids(&run(&service.engine(updates()), 1).await), ["3"]);
}

#[tokio::test]
async fn an_event_in_the_queue_of_a_stopped_node_comes_again() {
    let bot = Bot::default();
    let service = bot.start().await;
    // The next node waits one second for each message, so the second event stays in its queue.
    let mut flow = updates();
    flow[2]["wires"] = json!([["4"]]);
    let send = json!({"id": "4", "z": "100", "type": "connector-telegram", "account": "a1", "operation": "message.send",
        "fields": {"chat_id": value("str", "1"), "text": value("msg", "payload.message.text")}, "wires": [[]]});
    flow.as_array_mut().unwrap().push(send);
    let engine = service.engine(flow.clone());
    engine.start().await.unwrap();
    service.wait("getUpdates", 2).await;
    bot.add([1, 2, 3]);
    service.wait("sendMessage", 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let crashed = std::fs::read(service.state_file()).unwrap();
    engine.stop().await.unwrap();
    let pending = |state: &Value| ids_of(&state["pending"]);
    assert_eq!(pending(&service.state()), ["2", "3"]);
    assert_eq!(service.body("sendMessage")["text"], "m1");

    // Without the end of the stop, as in a crash: no event is lost, and the first one comes again.
    assert_eq!(pending(&serde_json::from_slice(&crashed).unwrap()), ["1", "2", "3"]);
    assert_eq!(ids(&run(&service.engine(updates()), 2).await), ["2", "3"]);
    std::fs::write(service.state_file(), crashed).unwrap();
    assert_eq!(ids(&run(&service.engine(updates()), 3).await), ["1", "2", "3"]);
}

fn ids_of(events: &Value) -> Vec<String> {
    events.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn an_error_of_the_service_loses_no_event() {
    let bot = Bot::default();
    let service = bot.start().await;
    let engine = service.engine(updates());
    engine.start().await.unwrap();
    service.wait("getUpdates", 2).await;
    bot.0.lock().unwrap().1 = 500;
    let msgs = take(&engine, 1).await;
    assert_eq!(msgs[0]["error"]["message"], "Telegram: HTTP 500: down");
    bot.add([1]);
    service.calls.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(400)).await;
    // The wait doubles: not more than some requests, and one report only.
    assert!(service.count("getUpdates") <= 4, "{}", service.count("getUpdates"));
    bot.0.lock().unwrap().1 = 0;
    assert_eq!(ids(&take(&engine, 1).await), ["1"]);
    engine.stop().await.unwrap();
}

#[tokio::test]
async fn two_triggers_of_one_account() {
    // Telegram gives the updates of a bot to one receiver: the second node says it.
    let bot = Bot::default();
    let service = bot.start().await;
    let double = |mut flow: Value| {
        let mut second = flow[2].clone();
        second["id"] = json!("7");
        flow.as_array_mut().unwrap().push(second);
        flow
    };
    let engine = service.engine(double(updates()));
    let (msgs, _) = tokio::join!(run(&engine, 3), async {
        service.wait("getUpdates", 2).await;
        bot.add([1, 2]);
    });
    let (errors, events): (Vec<Value>, Vec<Value>) = msgs.into_iter().partition(|m| m.get("error").is_some());
    assert_eq!(ids(&events), ["1", "2"]);
    assert!(errors.len() == 1 && errors[0]["error"]["message"].as_str().unwrap().contains("another trigger"));

    // GitHub has one webhook for each node, so each node gets each event.
    let (service, hooks) = github().await;
    let engine = service.engine(double(repository(r#"["push"]"#)));
    engine.start().await.unwrap();
    until(|| hooks.lock().unwrap().len() == 2, "two webhooks").await;
    let secrets: Vec<Value> = hooks.lock().unwrap().iter().map(|h| h["config"]["secret"].clone()).collect();
    assert_ne!(secrets[0], secrets[1]);
    engine.stop().await.unwrap();
}

#[tokio::test]
async fn telegram_changes_from_a_webhook_to_a_poll() {
    let url = Arc::new(Mutex::new(String::new()));
    let hook = url.clone();
    let service = Service::start("telegram", move |call, body| {
        let mut hook = hook.lock().unwrap();
        let ok = |result: Value| (200, String::new(), json!({"ok": true, "result": result}));
        let answer = match call.rsplit('/').next().unwrap() {
            "setWebhook" => {
                *hook = body["url"].as_str().unwrap().to_owned();
                ok(json!(true))
            }
            "deleteWebhook" => {
                hook.clear();
                ok(json!(true))
            }
            "getWebhookInfo" => ok(json!({"url": *hook})),
            _ if hook.is_empty() => ok(json!([])),
            _ => (409, String::new(), json!({"ok": false, "description": "webhook is active"})),
        };
        async move { answer }
    })
    .await;
    let webhook = flows("telegram", "update.webhook", json!({"updates": value("json", "[\"message\"]")}));
    let engine = service.engine(webhook.clone());
    start(&engine).await;
    until(|| service.state_file().exists() && service.state()["hook"].is_object(), "the hook").await;
    let set = service.body("setWebhook");
    assert_eq!((&set["url"], &set["drop_pending_updates"]), (&json!(HOOK), &json!(true)));
    assert_eq!(set["allowed_updates"], json!(["message"]));
    let token = vec![("x-telegram-bot-api-secret-token", set["secret_token"].as_str().unwrap().to_owned())];
    let update = r#"{"update_id":9,"message":{}}"#;
    let (msgs, answer) = tokio::join!(take(&engine, 1), async { post(&engine, &token, update).await });
    assert_eq!((ids(&msgs), answer.0), (vec!["9"], 200));
    engine.stop().await.unwrap();

    let engine = service.engine(webhook);
    engine.start().await.unwrap();
    service.wait("getWebhookInfo", 2).await;
    engine.stop().await.unwrap();
    assert_eq!(service.count("setWebhook"), 1);

    let engine = service.engine(updates());
    engine.start().await.unwrap();
    service.wait("getUpdates", 2).await;
    engine.stop().await.unwrap();
    assert!(url.lock().unwrap().is_empty() && service.state()["hook"].is_null());
}

// ---- Notion: a poll with a time. Google Sheets: a poll with a count

fn ago(seconds: i64) -> String {
    // Notion rounds the times down to the minute.
    let time = chrono::Utc::now() - chrono::TimeDelta::seconds(seconds);
    time.format("%Y-%m-%dT%H:%M:00.000Z").to_string()
}

/// The pages of a data source: `(id, created_time, last_edited_time)`.
type Pages = Arc<Mutex<Vec<(String, String, String)>>>;

async fn notion(pages: &Pages) -> Service {
    let pages = pages.clone();
    Service::start("notion", move |_, body| {
        let kind = body["sorts"][0]["timestamp"].as_str().unwrap().to_owned();
        let since = body["filter"]["and"][0][&kind]["on_or_after"].as_str().unwrap().to_owned();
        let mut list = pages.lock().unwrap().clone();
        let time = |p: &(String, String, String)| if kind == "created_time" { p.1.clone() } else { p.2.clone() };
        list.sort_by_key(time);
        list.retain(|p| time(p) >= since);
        let start: usize = body["start_cursor"].as_str().map_or(0, |c| c.parse().unwrap());
        let end = (start + body["page_size"].as_u64().unwrap() as usize).min(list.len());
        let results: Vec<Value> = list[start..end]
            .iter()
            .map(|(id, created, edited)| json!({"id": id, "created_time": created, "last_edited_time": edited}))
            .collect();
        let next = if end < list.len() { json!(end.to_string()) } else { Value::Null };
        async move { (200, String::new(), json!({"results": results, "next_cursor": next})) }
    })
    .await
}

fn data_source(trigger: &str, filter: Value) -> Value {
    let mut fields = json!({"data_source_id": value("str", "d1")});
    if !filter.is_null() {
        fields["filter"] = value("json", &filter.to_string());
    }
    let mut flow = flows("notion", trigger, fields);
    flow[2]["interval"] = json!("1");
    flow
}

#[tokio::test]
async fn new_notion_pages_come_one_time() {
    let pages = Pages::default();
    let add = |id: &str, age: i64| pages.lock().unwrap().push((id.into(), ago(age), ago(age)));
    add("old", 9000);
    add("recent", 60);
    let service = notion(&pages).await;
    let engine = service.engine(data_source("page.created", Value::Null));
    engine.start().await.unwrap();
    until(|| service.state_file().exists(), "the first run").await;
    assert_eq!(service.calls.lock().unwrap()[0].0, "POST /v1/data_sources/d1/query");
    // No filter of the user: the request has the time only.
    assert_eq!(service.body("query")["filter"]["and"].as_array().unwrap().len(), 1);
    // A page of this minute, and one that the service shows late.
    add("new", 0);
    add("late", 180);
    let msgs = take(&engine, 2).await;
    assert_eq!(ids(&msgs), ["late", "new"]);
    engine.stop().await.unwrap();

    // More pages than one request can give: all of them come, in order.
    for i in 0..1200 {
        add(&format!("p{i:04}"), 0);
    }
    let engine = service.engine(data_source("page.created", Value::Null));
    engine.start().await.unwrap();
    let msgs = take(&engine, 1200).await;
    let wanted: Vec<String> = (0..1200).map(|i| format!("p{i:04}")).collect();
    assert_eq!(ids(&msgs), wanted);
    engine.stop().await.unwrap();
    assert!(run(&service.engine(data_source("page.created", Value::Null)), 0).await.is_empty());

    // Another filter is another source: a first start.
    let filter = json!({"property": "Done", "checkbox": {"equals": true}});
    let engine = service.engine(data_source("page.created", filter.clone()));
    assert!(run(&engine, 0).await.is_empty());
    assert_eq!(service.body("query")["filter"]["and"][1], filter);
}

#[tokio::test]
async fn a_changed_notion_page_comes_after_its_minute() {
    let pages = Pages::default();
    pages.lock().unwrap().push(("a".into(), ago(9000), ago(9000)));
    let service = notion(&pages).await;
    let flow = || data_source("page.updated", Value::Null);
    assert!(run(&service.engine(flow()), 0).await.is_empty());
    // This minute is not over: the page can change again.
    pages.lock().unwrap()[0].2 = ago(0);
    assert!(run(&service.engine(flow()), 0).await.is_empty());
    let time = ago(200);
    pages.lock().unwrap()[0].2 = time.clone();
    assert_eq!(ids(&run(&service.engine(flow()), 1).await), [format!("a@{time}")]);
    assert!(run(&service.engine(flow()), 0).await.is_empty());
}

#[tokio::test]
async fn new_rows_of_a_sheet_come_one_time() {
    let rows = Arc::new(Mutex::new(json!([["a"], ["b"]])));
    let sheet = rows.clone();
    let service = Service::start("google-sheets", move |_, _| {
        let rows = sheet.lock().unwrap().clone();
        // The API omits `values` for an empty range.
        let body = if rows == json!([]) { json!({"range": "R"}) } else { json!({"range": "R", "values": rows}) };
        async move { (200, String::new(), body) }
    })
    .await;
    let flow = || {
        let fields = json!({"spreadsheet_id": value("str", "s1"), "range": value("str", "Sheet1!A2:B")});
        flows("google-sheets", "row.added", fields)
    };
    let run_rows = async |wanted: Value, list: &[&str]| {
        *rows.lock().unwrap() = wanted;
        let credentials = json!({"a1": {"clientId": "ID", "clientSecret": "S", "accessToken": "AT"}});
        let config = Some(service.config(json!({})));
        let engine = Engine::with_json_and_credentials(&service.registry, flow(), credentials, config).unwrap();
        assert_eq!(ids(&run(&engine, list.len()).await), list);
    };
    run_rows(json!([["a"], ["b"]]), &[]).await;
    assert_eq!(service.calls.lock().unwrap()[0].0, "GET /v4/spreadsheets/s1/values/Sheet1%21A2%3AB");
    // A blank row is not an event.
    run_rows(json!([["a"], ["b"], ["c", 1], [], ["d"]]), &["3", "5"]).await;
    run_rows(json!([["a"], ["b"], ["c", 1], [], ["d"]]), &[]).await;
    run_rows(json!([]), &[]).await;
    run_rows(json!([["e"]]), &["1"]).await;
}

// ---- The triggers of the catalog: each one with an event that its Manifest describes

/// The text of `part` of an event in the headers or the body of a delivery.
fn place(part: &super::manifest::Part, text: &str, headers: &mut Vec<(String, String)>, body: &mut Map<String, Value>) {
    match part {
        super::manifest::Part::Header(name) => headers.push((name.to_lowercase(), text.to_owned())),
        super::manifest::Part::Body(path) => insert(body, path, json!(text)),
    }
}

#[tokio::test]
async fn each_trigger_of_the_catalog_gives_an_event_one_time() {
    for (id, text, _) in super::catalog_tests::connectors() {
        let original = Manifest::parse(&text).unwrap();
        for trigger in &original.triggers {
            let what = format!("{id} {}", trigger.id);
            let mut fields = Map::new();
            for field in trigger.fields.iter().filter(|f| f.required) {
                let is_json = field.kind == super::manifest::Kind::Json;
                let given = field.default.as_ref().map_or("f1".to_owned(), super::executor::text_of);
                fields.insert(field.name.clone(), value(if is_json { "json" } else { "str" }, &given));
            }
            let mut flow = flows(&id, &trigger.id, fields.into());
            if let Some(webhook) = &trigger.webhook {
                check_webhook(&what, &text, webhook, flow).await;
            } else {
                flow[2]["interval"] = json!("1");
                check_poll(&what, &text, trigger.poll.as_ref().unwrap(), flow).await;
            }
        }
    }
}

/// The Manifest on the fake service, and the settings of the Account in the flow.
async fn catalog_service(
    text: &str,
    flow: &mut Value,
    answer: impl Fn(&str, &Value) -> std::future::Ready<Answer> + Send + Sync + 'static,
) -> Service {
    let mut settings = Value::Null;
    let service = Service::with(
        |mock| {
            settings = super::catalog_tests::settings(&Manifest::parse(text).unwrap(), &mock.url(""));
            mock.redirect(text)
        },
        answer,
    )
    .await;
    flow[1]["settings"] = settings;
    service
}

/// The headers and the body of a delivery, signed with `secret`.
fn delivery(webhook: &super::manifest::Webhook, secret: &str, id: &str) -> (Vec<(&'static str, String)>, String) {
    let (mut headers, mut body) = (Vec::new(), Map::new());
    place(&webhook.id, id, &mut headers, &mut body);
    webhook.topic.iter().for_each(|topic| place(topic, "topic", &mut headers, &mut body));
    let body = Value::Object(body).to_string();
    headers.push(match &webhook.verify {
        super::manifest::Verify::Hmac(hmac) => {
            (hmac.header.to_lowercase(), format!("{}{}", hmac.prefix, sign(secret, &body)))
        }
        super::manifest::Verify::Token { header } => (header.to_lowercase(), secret.to_owned()),
    });
    let headers = headers.into_iter().map(|(n, v)| (&*Box::leak(n.into_boxed_str()), v)).collect();
    (headers, body)
}

/// A webhook that the user makes: the secret of the form signs the deliveries.
async fn check_user_webhook(what: &str, text: &str, webhook: &super::manifest::Webhook, mut flow: Value) {
    let answer = |_: &str, _: &Value| std::future::ready((200, String::new(), Value::Null));
    let service = catalog_service(text, &mut flow, answer).await;
    let engine = service.engine(flow);
    start(&engine).await;
    let send = async |secret: &str, id: &str| {
        let (headers, body) = delivery(webhook, secret, id);
        post(&engine, &headers, &body).await.0
    };
    assert_eq!(send("other", "D1").await, 401, "{what}");
    let (msgs, _) = tokio::join!(take(&engine, 2), async {
        for id in ["D1", "D1", "D2"] {
            assert_eq!(send("SIGN", id).await, 200, "{what}");
        }
    });
    assert_eq!(ids(&msgs), ["D1", "D2"], "{what}");
    assert!(service.calls.lock().unwrap().is_empty(), "{what}");
    engine.stop().await.unwrap();
}

async fn check_webhook(what: &str, text: &str, webhook: &super::manifest::Webhook, mut flow: Value) {
    let Some(register) = webhook.register.clone() else {
        return check_user_webhook(what, text, webhook, flow).await;
    };
    let hooks = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (list, find) = (hooks.clone(), register.clone());
    let service = catalog_service(text, &mut flow, move |call, _| {
        let mut hooks = list.lock().unwrap();
        let body = if call.starts_with("GET") {
            match &find.find.result {
                Some(path) => {
                    let mut body = Map::new();
                    insert(&mut body, path, json!(*hooks));
                    Value::Object(body)
                }
                None => json!(*hooks),
            }
        } else if call.starts_with("POST") {
            let mut hook = Map::new();
            insert(&mut hook, &find.url, json!(HOOK));
            find.id.iter().for_each(|path| insert(&mut hook, path, json!("H1")));
            hooks.push(hook.clone().into());
            Value::Object(hook)
        } else {
            hooks.clear();
            Value::Null
        };
        std::future::ready((200, String::new(), body))
    })
    .await;
    let engine = service.engine(flow.clone());
    start(&engine).await;
    service.wait("POST ", 1).await;
    let made = service.body("POST ").to_string();
    assert!(made.contains(HOOK), "{what}: {made}");
    // The only long word of the request that is not the address: the secret of the runtime.
    let secret = made.split('"').find(|t| t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()));
    let secret = secret.unwrap_or_else(|| panic!("{what}: no secret in {made}"));

    let send = async |secret: &str, id: &str| {
        let (headers, body) = delivery(webhook, secret, id);
        post(&engine, &headers, &body).await.0
    };
    assert_eq!(send("other", "D1").await, 401, "{what}");
    let (msgs, _) = tokio::join!(take(&engine, 2), async {
        for id in ["D1", "D1", "D2"] {
            assert_eq!(send(secret, id).await, 200, "{what}");
        }
    });
    assert_eq!(ids(&msgs), ["D1", "D2"], "{what}");
    until(|| service.state()["hook"].is_object(), what).await;
    engine.stop().await.unwrap();

    // A restart knows the webhook, and the webhook goes with its node.
    let engine = service.engine(flow);
    let searches = service.count("GET ");
    start(&engine).await;
    service.wait("GET ", searches + 1).await;
    engine.redeploy_flows(json!([{"id": "100", "type": "tab"}]), &service.registry, None).await.unwrap();
    assert_eq!((service.count("POST "), service.count("DELETE ")), (1, 1), "{what}");
    assert!(hooks.lock().unwrap().is_empty(), "{what}");
    engine.stop().await.unwrap();
}

async fn check_poll(what: &str, text: &str, poll: &super::manifest::Poll, mut flow: Value) {
    let super::manifest::Cursor::Time(cursor) = &poll.cursor else { panic!("{what}: add a test for this cursor") };
    let events = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (list, result) = (events.clone(), poll.request.result.clone());
    let service = catalog_service(text, &mut flow, move |_, _| {
        let events = json!(*list.lock().unwrap());
        let body = result.as_ref().map_or(events.clone(), |path| {
            let mut body = Map::new();
            insert(&mut body, path, events);
            body.into()
        });
        std::future::ready((200, String::new(), body))
    })
    .await;
    let add = |id: &str, age: i64| {
        let mut event = Map::new();
        cursor.id.iter().for_each(|path| insert(&mut event, path, json!(id)));
        insert(&mut event, &cursor.path, json!(ago(age)));
        events.lock().unwrap().push(event.into());
    };
    add("old", 30);
    let engine = service.engine(flow.clone());
    engine.start().await.unwrap();
    until(|| service.state_file().exists(), what).await;
    let since = service.calls.lock().unwrap()[0].clone();
    // The time is in the request, so an old event does not come.
    assert!(format!("{since:?}").contains(&ago(0)[..10]), "{what}: {since:?}");
    add("new", 0);
    let msgs = take(&engine, 1).await;
    assert_eq!(msgs.len(), 1, "{what}: {msgs:?}");
    assert!(msgs[0]["eventId"].as_str().unwrap().contains("new"), "{what}: {msgs:?}");
    engine.stop().await.unwrap();
    assert!(run(&service.engine(flow), 0).await.is_empty(), "{what}: the event came again");
}
