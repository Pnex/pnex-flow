//! The AI nodes in the real binary: palette, deploy through the Admin API, and an agent that calls a tool,
//! against a local mock model. No test calls a real service.
// CI runs the ARM tests one by one in QEMU, which cannot start a second ARM binary.
#![cfg(all(feature = "nodes_ai", not(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// 'password', as `PASSWORD_HASH` of `tests/editor_api/__init__.py`.
const PASSWORD_HASH: &str = "$2a$08$LpYMefvGZ3MjAfZGzcoyR.1BcfHh4wy4NpbN.cEny5aHnWOqjKOXK";
const KEY: &str = "sk-e2e-0123456789abcdef";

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

/// The model: it asks for the tool `add`, then it gives the result as its answer. The test gets the head
/// and the body of each request.
fn mock() -> (u16, mpsc::Receiver<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (head, body) = read_request(&mut stream);
            let body: Value = serde_json::from_str(&body).unwrap_or_default();
            let last = body["messages"].as_array().and_then(|messages| messages.last()).cloned().unwrap_or_default();
            let (reason, message) = if last["role"] == "tool" {
                ("stop", json!({"role": "assistant", "content": format!("The sum is {}", last["content"])}))
            } else {
                let function = json!({"name": "add", "arguments": "{\"a\": 40, \"b\": 2}"});
                let calls = json!([{"id": "c1", "type": "function", "function": function}]);
                ("tool_calls", json!({"role": "assistant", "content": null, "tool_calls": calls}))
            };
            let reply = json!({"choices": [{"finish_reason": reason, "message": message}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1}})
            .to_string();
            let _ = sender.send((head, body));
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}", reply.len());
        }
    });
    (port, requests)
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

#[test]
fn an_agent_flow_calls_a_tool() {
    let (mock_port, requests) = mock();
    let dir = std::env::temp_dir().join(format!("pnex-flow-ai-e2e-{}-{mock_port}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("flows.json"), "[]").unwrap();
    let config = format!(
        "[web.adminAuth]\ntype = \"credentials\"\n[[web.adminAuth.users]]\nusername = \"fred\"\npassword = \"{PASSWORD_HASH}\"\npermissions = \"*\"\n"
    );
    std::fs::write(dir.join("pnex-flow.toml"), config).unwrap();
    let server = Server::start(&dir);
    let token = server.login();

    // The palette: the unmodified editor reads this HTML.
    let (status, html) = server.request("GET", "/nodes", &token, "text/html", &Value::Null);
    assert_eq!(status, 200);
    assert!(html.contains("[red-module:pnex-flow-nodes-ai/ai]"));
    for kind in ["ai-model", "ai-mcp-server", "ai chat", "ai agent", "ai tool", "ai embedding"] {
        assert!(html.contains(&format!("data-template-name=\"{kind}\"")), "{kind}");
        assert!(html.contains(&format!("data-help-name=\"{kind}\"")), "{kind}");
        assert!(html.contains(&format!("registerType('{kind}'")), "{kind}");
    }

    let output = dir.join("answer.txt");
    let schema = r#"{"type": "object", "properties": {"a": {"type": "number"}, "b": {"type": "number"}}}"#;
    let flows = |provider: &str| {
        json!([
            {"id": "f1f1f1f1f1f1f1f1", "type": "tab", "label": "t"},
            {"id": "a1a1a1a1a1a1a1a1", "type": "ai-model", "provider": provider, "model": "m",
             "url": format!("http://127.0.0.1:{mock_port}/v1"), "credentials": {"apiKey": KEY}},
            {"id": "b1b1b1b1b1b1b1b1", "type": "inject", "z": "f1f1f1f1f1f1f1f1", "wires": [["c1c1c1c1c1c1c1c1"]],
             "props": [{"p": "payload", "v": "40 + 2?", "vt": "str"}]},
            {"id": "c1c1c1c1c1c1c1c1", "type": "ai agent", "z": "f1f1f1f1f1f1f1f1", "model": "a1a1a1a1a1a1a1a1",
             "links": ["d1d1d1d1d1d1d1d1"], "wires": [["e1e1e1e1e1e1e1e1"]]},
            {"id": "d1d1d1d1d1d1d1d1", "type": "ai tool", "z": "f1f1f1f1f1f1f1f1", "tool": "add",
             "description": "Add two numbers", "schema": schema, "wires": [["d2d2d2d2d2d2d2d2"]]},
            {"id": "d2d2d2d2d2d2d2d2", "type": "function", "z": "f1f1f1f1f1f1f1f1", "outputs": 1,
             "func": "msg.payload = msg.payload.a + msg.payload.b;\nreturn msg;", "wires": [["d3d3d3d3d3d3d3d3"]]},
            {"id": "d3d3d3d3d3d3d3d3", "type": "link out", "z": "f1f1f1f1f1f1f1f1", "mode": "return", "links": [],
             "wires": []},
            {"id": "e1e1e1e1e1e1e1e1", "type": "file", "z": "f1f1f1f1f1f1f1f1", "filename": output,
             "filenameType": "str", "appendNewline": false, "overwriteFile": "true", "wires": [[]]}
        ])
    };
    let (status, text) = server.request("POST", "/flows", &token, "application/json", &flows("other"));
    assert!(status == 400 && text.contains("provider 'other'") && !text.contains(KEY), "{text}");
    let (status, text) = server.request("POST", "/flows", &token, "application/json", &flows("openai"));
    assert_eq!(status, 204, "{text}");
    let (status, text) = server.request("POST", "/inject/b1b1b1b1b1b1b1b1", &token, "*/*", &Value::Null);
    assert_eq!(status, 200, "{text}");

    let (head, body) = requests.recv_timeout(Duration::from_secs(10)).expect("a first request");
    assert!(head.starts_with("POST /v1/chat/completions "), "{head}");
    assert!(head.contains(&format!("authorization: Bearer {KEY}")), "{head}");
    assert_eq!(body["tools"][0]["function"]["name"], "add");
    let (_, body) = requests.recv_timeout(Duration::from_secs(10)).expect("a request with the result");
    assert_eq!(body["messages"][2], json!({"role": "tool", "tool_call_id": "c1", "content": "42"}));
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(&output).unwrap_or_default() != "The sum is \"42\"" {
        assert!(Instant::now() < deadline, "no answer: {}", server.log());
        std::thread::sleep(Duration::from_millis(20));
    }

    for file in ["flows_cred.json", "flows.json", "out.log"] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        assert!(!text.contains(KEY), "the key is in {file}");
    }
    let editor = server.json("GET", "/credentials/ai-model/a1a1a1a1a1a1a1a1", &token, &Value::Null);
    assert_eq!((&editor["has_apiKey"], &editor["apiKey"]), (&json!(true), &Value::Null));
    drop(server);
    std::fs::remove_dir_all(&dir).unwrap();
}
