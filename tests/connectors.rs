//! The Connectors in the real binary: palette, deploy through the Admin API, OAuth2 login and
//! restart, and the triggers over a restart and a crash, against a local mock server. No test calls
//! a real service.
// CI runs the ARM tests one by one in QEMU, which cannot start a second ARM binary.
#![cfg(all(
    feature = "nodes_connectors",
    not(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))
))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// 'password', as `PASSWORD_HASH` of `tests/editor_api/__init__.py`.
const PASSWORD_HASH: &str = "$2a$08$LpYMefvGZ3MjAfZGzcoyR.1BcfHh4wy4NpbN.cEny5aHnWOqjKOXK";

/// Read one HTTP message with a `Content-Length`: its head and its body.
fn read_request(stream: &mut TcpStream) -> (String, String) {
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length =
                head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok());
            if body.len() >= length.unwrap_or(0) {
                return (head.to_owned(), body.to_owned());
            }
        }
        match stream.read(&mut buffer) {
            Ok(n) if n > 0 => data.extend_from_slice(&buffer[..n]),
            _ => return Default::default(),
        }
    }
}

/// The head and the body of each request.
type Calls = Arc<Mutex<Vec<(String, String)>>>;

/// The service: the token URL gives a token, all the other URLs give a list.
fn mock() -> (u16, Calls) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (head, body) = read_request(&mut stream);
            let reply = if head.contains("/login/oauth/access_token") {
                json!({"access_token": "ACCESS", "refresh_token": "REFRESH", "expires_in": 3600})
            } else {
                json!([{"full_name": "o/r"}])
            }
            .to_string();
            seen.lock().unwrap().push((head, body));
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}", reply.len());
        }
    });
    (port, calls)
}

struct Server {
    process: Child,
    port: u16,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Server {
    fn start(dir: &Path) -> Self {
        Self::start_with(dir, &[])
    }

    fn start_with(dir: &Path, more: &[&str]) -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let log = std::fs::File::options().create(true).append(true).open(dir.join("out.log")).unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_pnex-flow"))
            .args(["run", "--bind", &format!("127.0.0.1:{port}"), "-v", "4", "-u"])
            .arg(dir)
            .args(more)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let mut server = Server { process, port, dir: dir.to_owned() };
        let deadline = Instant::now() + Duration::from_secs(30);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(server.process.try_wait().unwrap().is_none(), "exited: {}", server.log());
            assert!(Instant::now() < deadline, "no answer: {}", server.log());
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("out.log")).unwrap_or_default()
    }

    /// The status and the text of a response.
    fn request(&self, method: &str, path: &str, token: &str, accept: &str, body: &Value) -> (u16, String) {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let auth = if token.is_empty() { String::new() } else { format!("Authorization: Bearer {token}\r\n") };
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nAccept: {accept}\r\n{auth}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.port,
            body.len()
        )
        .unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).unwrap();
        let reply = String::from_utf8_lossy(&reply).into_owned();
        (reply[9..12].parse().unwrap(), reply)
    }

    fn json(&self, method: &str, path: &str, token: &str, body: &Value) -> Value {
        let (status, text) = self.request(method, path, token, "application/json", body);
        assert_eq!(status, 200, "{method} {path}: {text}");
        serde_json::from_str(&text[text.find('{').unwrap()..=text.rfind('}').unwrap()]).unwrap()
    }

    fn login(&self) -> String {
        let body = json!({"client_id": "node-red-editor", "grant_type": "password", "scope": "*",
                          "username": "fred", "password": "password"});
        self.json("POST", "/auth/token", "", &body)["access_token"].as_str().unwrap().to_owned()
    }
}

fn wait_for(calls: &Mutex<Vec<(String, String)>>, text: &str) -> (String, String) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(call) = calls.lock().unwrap().iter().find(|(head, _)| head.contains(text)) {
            return call.clone();
        }
        assert!(Instant::now() < deadline, "no call with {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_connector_runs_from_the_admin_api() {
    let (mock_port, calls) = mock();
    let dir = std::env::temp_dir().join(format!("pnex-flow-connectors-e2e-{}-{mock_port}", std::process::id()));
    std::fs::create_dir_all(dir.join("connectors")).unwrap();
    let mock_url = format!("http://127.0.0.1:{mock_port}");
    let manifest = include_str!("../crates/core/connectors/github.json")
        .replace("[\"api.github.com\", \"github.com\"]", &format!("[\"127.0.0.1:{mock_port}\"]"))
        .replace("https://api.github.com", &mock_url)
        .replace("https://github.com", &mock_url);
    std::fs::write(dir.join("connectors/github.json"), manifest).unwrap();
    std::fs::write(dir.join("connectors/broken.json"), "{}").unwrap();
    std::fs::write(dir.join("flows.json"), "[]").unwrap();
    let config = format!(
        "[web.adminAuth]\ntype = \"credentials\"\n[[web.adminAuth.users]]\nusername = \"fred\"\npassword = \"{PASSWORD_HASH}\"\npermissions = \"*\"\n"
    );
    std::fs::write(dir.join("pnex-flow.toml"), config).unwrap();

    let server = Server::start(&dir);
    assert!(server.log().contains("broken.json not loaded"), "{}", server.log());
    let token = server.login();

    // The palette: the unmodified editor reads this HTML.
    let (status, html) = server.request("GET", "/nodes", &token, "text/html", &Value::Null);
    assert_eq!(status, 200);
    for id in ["github", "google-sheets", "notion", "slack", "telegram"] {
        assert!(html.contains(&format!("[red-module:pnex-flow-connectors/{id}]")), "{id}");
        assert!(html.contains(&format!("data-template-name=\"connector-{id}\"")), "{id}");
        assert!(html.contains(&format!("data-template-name=\"connector-{id}-account\"")), "{id}");
    }

    // An unknown Operation fails at the deploy, and the flows stay.
    let flows = |operation: &str, credentials: Value| {
        json!([
            {"id": "f1f1f1f1f1f1f1f1", "type": "tab", "label": "t"},
            {"id": "a1a1a1a1a1a1a1a1", "type": "connector-github-account", "auth": "oauth2", "credentials": credentials},
            {"id": "b1b1b1b1b1b1b1b1", "type": "inject", "z": "f1f1f1f1f1f1f1f1", "props": [], "wires": [["c1c1c1c1c1c1c1c1"]]},
            {"id": "c1c1c1c1c1c1c1c1", "type": "connector-github", "z": "f1f1f1f1f1f1f1f1", "account": "a1a1a1a1a1a1a1a1",
             "operation": operation, "fields": {}, "limit": "1", "wires": [[]]}
        ])
    };
    let client = json!({"clientId": "CLIENT", "clientSecret": "CLIENT-SECRET"});
    let (status, text) =
        server.request("POST", "/flows", &token, "application/json", &flows("repo.burn", client.clone()));
    assert!(status == 400 && text.contains("unknown operation `repo.burn`"), "{text}");
    let (status, text) = server.request("POST", "/flows", &token, "application/json", &flows("repo.list", client));
    assert_eq!(status, 204, "{text}");

    // The login needs a user of the editor. The callback does not: the browser comes from the service.
    let redirect = format!("http://127.0.0.1:{}/connectors/oauth2/callback", server.port);
    let request = json!({"account": "a1a1a1a1a1a1a1a1", "redirectUri": redirect});
    let (status, _) = server.request("POST", "/connectors/oauth2/login", "", "application/json", &request);
    assert_eq!(status, 401);
    let url = server.json("POST", "/connectors/oauth2/login", &token, &request)["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with(&format!("{mock_url}/login/oauth/authorize?")), "{url}");
    let state = url.split('&').find_map(|p| p.strip_prefix("state=")).unwrap();
    let callback = format!("/connectors/oauth2/callback?code=CODE&state={state}");
    let (status, page) = server.request("GET", &callback, "", "text/html", &Value::Null);
    assert!(status == 200 && page.contains("logged in"), "{page}");
    let (status, page) = server.request("GET", &callback, "", "text/html", &Value::Null);
    assert!(status == 400 && !page.contains("CODE"), "the state is for one use: {page}");
    assert!(wait_for(&calls, "POST /login/oauth/access_token").1.contains("code=CODE"));

    let inject = |server: &Server, token: &str| {
        let (status, text) = server.request("POST", "/inject/b1b1b1b1b1b1b1b1", token, "*/*", &Value::Null);
        assert_eq!(status, 200, "{text}");
        let (head, _) = wait_for(&calls, "GET /user/repos?per_page=1 ");
        assert!(head.contains("Authorization: Bearer ACCESS"), "{head}");
    };
    inject(&server, &token);

    // The tokens are in the credentials file, encrypted, and nowhere else.
    let secrets = ["ACCESS", "REFRESH", "CLIENT-SECRET"];
    for file in ["flows_cred.json", "flows.json", "out.log"] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        assert!(secrets.iter().all(|s| !text.contains(s)), "a secret is in {file}");
    }
    let editor = server.json("GET", "/credentials/connector-github-account/a1a1a1a1a1a1a1a1", &token, &Value::Null);
    assert_eq!((&editor["has_accessToken"], &editor["accessToken"]), (&json!(true), &Value::Null));

    // The login stays after a restart.
    drop(server);
    calls.lock().unwrap().clear();
    let server = Server::start(&dir);
    inject(&server, &server.login());
    drop(server);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The unmodified files of the Catalog. The services with a server of the user can use the mock.
#[test]
fn the_installed_catalog_runs() {
    let (mock_port, calls) = mock();
    let dir = std::env::temp_dir().join(format!("pnex-flow-catalog-e2e-{}-{mock_port}", std::process::id()));
    std::fs::create_dir_all(dir.join("connectors")).unwrap();
    let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("connectors");
    let files = std::fs::read_dir(catalog).unwrap().map(|entry| entry.unwrap().path());
    let files: Vec<_> = files.filter(|path| path.extension().is_some_and(|e| e == "json")).collect();
    files.iter().for_each(|path| drop(std::fs::copy(path, dir.join("connectors").join(path.file_name().unwrap()))));

    // The Connector, the login, the Operation, its fields, and what the service must get.
    let cases = [
        (
            "home-assistant",
            "bearer",
            "state.set",
            json!({"entity_id": "sensor.a", "state": "on"}),
            "POST /api/states/sensor.a ",
            r#"{"state":"on"}"#,
        ),
        ("woocommerce", "basic", "order.get", json!({"id": "12"}), "GET /wp-json/wc/v3/orders/12 ", ""),
        (
            "grafana",
            "bearer",
            "annotation.create",
            json!({"text": "deploy"}),
            "POST /api/annotations ",
            r#"{"text":"deploy"}"#,
        ),
        ("supabase", "header", "row.delete", json!({"table": "t", "and": "(id.eq.1)"}), "DELETE /rest/v1/t?and=", ""),
    ]; // fmt: skip
    let server = format!("http://127.0.0.1:{mock_port}");
    let mut flows = vec![json!({"id": "f1f1f1f1f1f1f1f1", "type": "tab", "label": "t"})];
    for (n, (id, auth, operation, fields, _, _)) in cases.iter().enumerate() {
        let (account, inject, node) = (format!("a{n:015}"), format!("b{n:015}"), format!("c{n:015}"));
        let fields: serde_json::Map<_, _> =
            fields.as_object().unwrap().iter().map(|(k, v)| (k.clone(), json!({"type": "str", "value": v}))).collect();
        flows.extend([
            json!({"id": account, "type": format!("connector-{id}-account"), "auth": auth, "settings": {"server": server},
                   "credentials": {"token": "TOKEN", "user": "USER"}}),
            json!({"id": inject, "type": "inject", "z": "f1f1f1f1f1f1f1f1", "props": [], "wires": [[node]]}),
            json!({"id": node, "type": format!("connector-{id}"), "z": "f1f1f1f1f1f1f1f1", "account": account,
                   "operation": operation, "fields": fields, "wires": [[]]}),
        ]);
    }
    std::fs::write(dir.join("flows.json"), "[]").unwrap();
    let server = Server::start(&dir);
    assert!(!server.log().contains("not loaded"), "{}", server.log());
    let (_, html) = server.request("GET", "/nodes", "", "text/html", &Value::Null);
    assert_eq!(html.matches("[red-module:pnex-flow-connectors/").count(), files.len() + 5);
    let (status, text) = server.request("POST", "/flows", "", "application/json", &json!(flows));
    assert_eq!(status, 204, "{text}");
    for (n, (id, _, _, _, call, sent)) in cases.iter().enumerate() {
        assert_eq!(server.request("POST", &format!("/inject/b{n:015}"), "", "*/*", &Value::Null).0, 200);
        let (head, body) = wait_for(&calls, call);
        let head = head.to_ascii_lowercase();
        assert!(
            ["authorization: bearer token", "authorization: basic vvnfujput0tftg==", "apikey: token"]
                .iter()
                .any(|h| head.contains(h)),
            "{id}: {head}"
        );
        assert_eq!(body, *sent, "{id}");
    }
    drop(server);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A bot of Telegram: `updates` is what the service did not see confirmed yet.
#[cfg(unix)]
fn mock_bot(updates: Arc<Mutex<Vec<i64>>>) -> (u16, Calls) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let calls = Calls::default();
    let seen = calls.clone();
    std::thread::spawn(move || {
        let mut hook = String::new();
        for mut stream in listener.incoming().flatten() {
            let (head, body) = read_request(&mut stream);
            let request: Value = serde_json::from_str(&body).unwrap_or_default();
            let result = if head.contains("/getUpdates") {
                let mut updates = updates.lock().unwrap();
                match request["offset"].as_i64() {
                    Some(-1) => updates.clear(),
                    Some(offset) => updates.retain(|id| *id >= offset),
                    None => {}
                }
                if updates.is_empty() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                updates.iter().map(|id| json!({"update_id": id, "message": {"text": format!("m{id}")}})).collect()
            } else if head.contains("/getWebhookInfo") {
                json!({"url": hook})
            } else {
                if head.contains("/setWebhook") {
                    hook = request["url"].as_str().unwrap().to_owned();
                } else if head.contains("/deleteWebhook") {
                    hook.clear();
                }
                json!(true)
            };
            let reply = json!({"ok": true, "result": result}).to_string();
            // Many polls: keep the other calls only.
            if !head.contains("/getUpdates") {
                seen.lock().unwrap().push((head, body));
            }
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}", reply.len());
        }
    });
    (port, calls)
}

/// The events cross a normal stop and a kill of the process. The flow sends the text of each event
/// back to the mock server.
#[cfg(unix)]
#[test]
fn a_trigger_gives_each_event_one_time_over_a_restart() {
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (mock_port, calls) = mock_bot(updates.clone());
    let dir = std::env::temp_dir().join(format!("pnex-flow-triggers-e2e-{}-{mock_port}", std::process::id()));
    std::fs::create_dir_all(dir.join("connectors")).unwrap();
    let manifest = include_str!("../crates/core/connectors/telegram.json")
        .replace("[\"api.telegram.org\"]", &format!("[\"127.0.0.1:{mock_port}\"]"))
        .replace("https://api.telegram.org", &format!("http://127.0.0.1:{mock_port}"));
    std::fs::write(dir.join("connectors/telegram.json"), manifest).unwrap();
    let write_flows = |trigger: &str| {
        let flows = json!([
            {"id": "f1f1f1f1f1f1f1f1", "type": "tab", "label": "t"},
            {"id": "a1a1a1a1a1a1a1a1", "type": "connector-telegram-account", "auth": ""},
            {"id": "b1b1b1b1b1b1b1b1", "type": "connector-telegram-trigger", "z": "f1f1f1f1f1f1f1f1",
             "account": "a1a1a1a1a1a1a1a1", "trigger": trigger, "interval": "",
             "fields": {"updates": {"type": "json", "value": "[]"}}, "wires": [["c1c1c1c1c1c1c1c1"]]},
            {"id": "c1c1c1c1c1c1c1c1", "type": "connector-telegram", "z": "f1f1f1f1f1f1f1f1",
             "account": "a1a1a1a1a1a1a1a1", "operation": "message.send", "limit": "", "wires": [[]],
             "fields": {"chat_id": {"type": "str", "value": "1"}, "text": {"type": "msg", "value": "payload.message.text"}}}
        ]);
        std::fs::write(dir.join("flows.json"), flows.to_string()).unwrap();
    };
    write_flows("update.webhook");
    std::fs::write(dir.join("flows_cred.json"), r#"{"a1a1a1a1a1a1a1a1":{"token":"BOT-TOKEN"}}"#).unwrap();
    let config = "credentialSecret = false\n[web]\nhttpNodeRoot = \"/api\"\nconnectorPublicUrl = \"https://flows.example.com/api\"\n";
    std::fs::write(dir.join("pnex-flow.toml"), config).unwrap();

    let start = || Server::start_with(&dir, &["--headless"]);
    let stop = |mut server: Server, signal: &str| {
        Command::new("kill").args([signal, &server.process.id().to_string()]).status().unwrap();
        server.process.wait().unwrap();
    };
    let sent = || -> Vec<String> {
        let calls = calls.lock().unwrap();
        let sent = calls.iter().filter(|(head, _)| head.contains("/sendMessage"));
        sent.map(|(_, body)| serde_json::from_str::<Value>(body).unwrap()["text"].as_str().unwrap().to_owned())
            .collect()
    };
    let state_file = dir.join("connectors-state/b1b1b1b1b1b1b1b1.json");
    // The flow took all the events, and the file says so.
    let settled = |count: usize| {
        let deadline = Instant::now() + Duration::from_secs(10);
        let is_empty = || std::fs::read_to_string(&state_file).is_ok_and(|text| text.contains("\"pending\":[]"));
        while sent().len() < count || !is_empty() {
            assert!(Instant::now() < deadline, "{:?}", sent());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let post = |server: &Server, secret: &str, id: i64| {
        let body = json!({"update_id": id, "message": {"text": format!("m{id}")}}).to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        write!(
            stream,
            "POST /api/connectors/webhook/b1b1b1b1b1b1b1b1 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
             X-Telegram-Bot-Api-Secret-Token: {secret}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply[9..12].to_owned()
    };

    // The runtime gives its address and a secret to the service.
    let server = start();
    let set: Value = serde_json::from_str(&wait_for(&calls, "/setWebhook").1).unwrap();
    assert_eq!(set["url"], "https://flows.example.com/api/connectors/webhook/b1b1b1b1b1b1b1b1");
    let secret = set["secret_token"].as_str().unwrap().to_owned();
    assert_eq!(post(&server, "wrong", 1), "401");
    assert_eq!((post(&server, &secret, 1), post(&server, &secret, 1)), ("200".into(), "200".into()));
    settled(1);

    // The service repeats an event after a normal stop, then after a kill.
    let mut server = server;
    for (signal, id) in [("-TERM", 2), ("-KILL", 3)] {
        stop(server, signal);
        server = start();
        let deadline = Instant::now() + Duration::from_secs(10);
        while post(&server, &secret, id - 1) != "200" {
            assert!(Instant::now() < deadline, "no route: {}", server.log());
        }
        assert_eq!(post(&server, &secret, id), "200");
        settled(id as usize);
    }
    stop(server, "-TERM");
    assert_eq!(sent(), ["m1", "m2", "m3"]);
    assert_eq!(calls.lock().unwrap().iter().filter(|(head, _)| head.contains("/setWebhook")).count(), 1);

    // The poll: the runtime removes the webhook, and the events of the stopped time are not lost.
    write_flows("update.poll");
    updates.lock().unwrap().push(9);
    let mut server = start();
    wait_for(&calls, "/deleteWebhook");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !updates.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "no first run: {}", server.log());
        std::thread::sleep(Duration::from_millis(20));
    }
    settled(3);
    for (signal, first) in [("-TERM", 10), ("-KILL", 30)] {
        stop(server, signal);
        updates.lock().unwrap().extend(first..first + 20);
        server = start();
        settled(first as usize + 13);
    }
    stop(server, "-TERM");
    let wanted: Vec<String> = (1..=3).chain(10..50).map(|id| format!("m{id}")).collect();
    assert_eq!(sent(), wanted);

    let log = std::fs::read_to_string(dir.join("out.log")).unwrap();
    let state = std::fs::read_to_string(&state_file).unwrap();
    assert!([&log, &state].iter().all(|text| !text.contains("BOT-TOKEN") && !text.contains(&secret)));
    std::fs::remove_dir_all(&dir).unwrap();
}
