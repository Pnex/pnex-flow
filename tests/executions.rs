//! The history of executions in the real binary: a failed execution runs again after a repair, the
//! permissions and the origin check of the routes, a restart and a kill.
// CI runs the ARM tests one by one in QEMU, which cannot start a second ARM binary.
#![cfg(all(feature = "executions", not(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// 'password', as `PASSWORD_HASH` of `tests/editor_api/__init__.py`.
const PASSWORD_HASH: &str = "$2a$08$LpYMefvGZ3MjAfZGzcoyR.1BcfHh4wy4NpbN.cEny5aHnWOqjKOXK";
const ON: &str = "[runtime.executions]\nenabled = true\n";

struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Home {
    fn new(name: &str, config: &str, code: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pnex-flow-executions-e2e-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pnex-flow.toml"), config).unwrap();
        std::fs::write(dir.join("flows.json"), flows(code).to_string()).unwrap();
        Home(dir)
    }
}

struct Server(Child, u16);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Server {
    fn start(home: &Path) -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let log = std::fs::File::options().create(true).append(true).open(home.join("out.log")).unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_pnex-flow"))
            .args(["run", "--bind", &format!("127.0.0.1:{port}"), "-u"])
            .arg(home)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let mut server = Server(process, port);
        let deadline = Instant::now() + Duration::from_secs(60);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            let log = || std::fs::read_to_string(home.join("out.log")).unwrap_or_default();
            assert!(server.0.try_wait().unwrap().is_none(), "exited: {}", log());
            assert!(Instant::now() < deadline, "no answer: {}", log());
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    /// The status and the JSON of a response. `headers` are full lines.
    fn request(&self, method: &str, path: &str, headers: &str, body: &Value) -> (u16, Value) {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let mut stream = TcpStream::connect(("127.0.0.1", self.1)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nAccept: application/json\r\n{headers}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.1,
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), serde_json::from_str(body).unwrap_or(body.into()))
    }

    fn login(&self, user: &str) -> String {
        let body = json!({"client_id": "node-red-editor", "grant_type": "password", "scope": "",
                          "username": user, "password": "password"});
        let (status, answer) = self.request("POST", "/auth/token", "", &body);
        assert_eq!(status, 200, "{answer}");
        format!("Authorization: Bearer {}\r\n", answer["access_token"].as_str().unwrap())
    }

    /// The list, once `count` executions are finished.
    fn ended(&self, headers: &str, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let (status, list) = self.request("GET", "/executions", headers, &Value::Null);
            assert_eq!(status, 200, "{list}");
            let list = list["executions"].as_array().unwrap().clone();
            if list.len() == count && list.iter().all(|e| e["status"] != "running") {
                return list;
            }
            assert!(Instant::now() < deadline, "{list:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn flows(code: &str) -> Value {
    json!([
        {"id": "f1f1f1f1f1f1f1f1", "type": "tab", "label": "Orders"},
        {"id": "a1a1a1a1a1a1a1a1", "type": "inject", "z": "f1f1f1f1f1f1f1f1", "name": "new order",
         "props": [{"p": "payload", "v": "{\"order\":7}", "vt": "json"}], "wires": [["b1b1b1b1b1b1b1b1"]]},
        {"id": "b1b1b1b1b1b1b1b1", "type": "function", "z": "f1f1f1f1f1f1f1f1", "name": "ship",
         "func": code, "outputs": 1, "wires": [["c1c1c1c1c1c1c1c1"]]},
        {"id": "c1c1c1c1c1c1c1c1", "type": "debug", "z": "f1f1f1f1f1f1f1f1", "active": false, "wires": []}
    ])
}

const INJECT: &str = "/inject/a1a1a1a1a1a1a1a1";

#[test]
fn a_failed_execution_runs_again_after_the_repair() {
    let home = Home::new("run", ON, "throw new Error('no stock');");
    let server = Server::start(&home.0);
    assert_eq!(server.request("POST", INJECT, "", &json!({})).0, 200);
    let failed = server.ended("", 1).remove(0);
    assert_eq!((&failed["status"], &failed["flowLabel"]), (&json!("error"), &json!("Orders")));
    assert!(failed["error"].as_str().unwrap().contains("no stock") && failed.get("msg").is_none(), "{failed}");
    let run = format!("/executions/{}/run", failed["id"].as_str().unwrap());

    // The page of another site cannot start it.
    let (status, _) = server.request("POST", &run, "Origin: https://evil.example\r\n", &json!({}));
    assert_eq!(status, 403);

    // The repair is a deploy, then the runtime restarts and is killed.
    assert_eq!(server.request("POST", "/flows", "", &flows("return msg;")).0, 204);
    drop(server);
    let server = Server::start(&home.0);
    let (status, answer) = server.request("POST", &run, "", &json!({}));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(server.ended("", 2).len(), 2);
    let (status, again) =
        server.request("GET", &format!("/executions/{}", answer["id"].as_str().unwrap()), "", &Value::Null);
    assert_eq!((status, &again["status"], &again["rerunOf"]), (200, &json!("success"), &failed["id"]));
    assert_eq!(again["msg"]["payload"], json!({"order": 7}));
    assert_eq!(again["nodes"].as_array().unwrap().len(), 3);

    let count = |query: &str| {
        let (status, list) = server.request("GET", &format!("/executions?{query}"), "", &Value::Null);
        assert_eq!(status, 200, "{list}");
        list["executions"].as_array().unwrap().len()
    };
    assert_eq!(
        (count("status=error"), count("flow=f1f1f1f1f1f1f1f1"), count("flow=12"), count("limit=1")),
        (1, 2, 0, 1)
    );
    assert_eq!(server.request("GET", "/executions?status=wrong", "", &Value::Null).0, 400);
    assert_eq!(server.request("GET", "/executions/12", "", &Value::Null).0, 404);
}

#[test]
fn each_route_has_its_permission() {
    let user = |name: &str, permissions: &str| {
        format!("[[web.adminAuth.users]]\nusername = \"{name}\"\npassword = \"{PASSWORD_HASH}\"\npermissions = {permissions}\n")
    };
    let config = format!(
        "{ON}[web.adminAuth]\ntype = \"credentials\"\n{}{}{}",
        user("all", "\"*\""),
        user("reader", "\"read\""),
        user("flows", "[\"flows.read\", \"flows.write\"]")
    );
    let home = Home::new("auth", &config, "return msg;");
    let server = Server::start(&home.0);
    let (all, reader, flows) = (server.login("all"), server.login("reader"), server.login("flows"));
    assert_eq!(server.request("POST", INJECT, &all, &json!({})).0, 200);
    let id = server.ended(&all, 1)[0]["id"].as_str().unwrap().to_owned();
    let (one, run) = (format!("/executions/{id}"), format!("/executions/{id}/run"));
    for (user, read, write) in [("", 401, 401), (&flows, 401, 401), (&reader, 200, 401), (&all, 200, 200)] {
        assert_eq!(server.request("GET", "/executions", user, &Value::Null).0, read);
        assert_eq!(server.request("GET", &one, user, &Value::Null).0, read);
        assert_eq!(server.request("POST", &run, user, &json!({})).0, write);
    }
}

#[test]
fn without_the_setting_the_routes_do_not_exist() {
    let home = Home::new("off", "", "return msg;");
    let server = Server::start(&home.0);
    assert_eq!(server.request("POST", INJECT, "", &json!({})).0, 200);
    for (method, path) in [("GET", "/executions"), ("GET", "/executions/12"), ("POST", "/executions/12/run")] {
        assert_eq!(server.request(method, path, "", &Value::Null).0, 404);
    }
    assert!(!home.0.join("executions").exists());
    // The path is free for a flow, as without the feature.
    let page = json!([
        {"id": "f1f1f1f1f1f1f1f1", "type": "tab"},
        {"id": "a1a1a1a1a1a1a1a1", "type": "http in", "z": "f1f1f1f1f1f1f1f1", "url": "/executions", "method": "get",
         "wires": [["b1b1b1b1b1b1b1b1"]]},
        {"id": "b1b1b1b1b1b1b1b1", "type": "http response", "z": "f1f1f1f1f1f1f1f1", "statusCode": "202", "wires": []}
    ]);
    assert_eq!(server.request("POST", "/flows", "", &page).0, 204);
    assert_eq!(server.request("GET", "/executions", "", &Value::Null).0, 202);
}
