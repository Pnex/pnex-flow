//! The Connectors in the real binary: palette, deploy through the Admin API, OAuth2 login and
//! restart, against a local mock server. No test calls a real service.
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
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let log = std::fs::File::options().create(true).append(true).open(dir.join("out.log")).unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_pnex-flow"))
            .args(["run", "--bind", &format!("127.0.0.1:{port}"), "-v", "4", "-u"])
            .arg(dir)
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
