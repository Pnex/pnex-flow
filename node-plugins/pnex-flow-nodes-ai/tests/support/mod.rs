//! A mock server that records the exact requests, and flows with the node under test (`2`).
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::model::{Msg, Variant};
use pnex_flow_core::runtime::registry::RegistryBuilder;
use pnex_flow_nodes_ai as _;
use serde_json::{Value, json};

pub const LIMIT: Duration = Duration::from_secs(20);
/// Long enough for the redaction in every answer.
pub const KEY: &str = "sk-test-0123456789abcdef";

#[derive(Clone, Debug)]
pub struct Request {
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
}

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
    /// No answer: wait until the client closes the connection.
    pub hang: bool,
}

pub fn ok(body: Value) -> Reply {
    status(200, body)
}

pub fn status(status: u16, body: Value) -> Reply {
    Reply { status, headers: vec![("Content-Type", "application/json".into())], body: body.to_string(), hang: false }
}

pub fn hang() -> Reply {
    Reply { hang: true, ..ok(Value::Null) }
}

impl Reply {
    pub fn with(mut self, name: &'static str, value: &str) -> Self {
        self.headers.retain(|(key, _)| *key != name);
        self.headers.push((name, value.to_owned()));
        self
    }
}

pub struct Mock {
    pub url: String,
    pub requests: Arc<Mutex<Vec<Request>>>,
    /// The connections that the client closed before an answer.
    pub closed: Arc<Mutex<usize>>,
}

impl Mock {
    /// `answer` gets the number of the request, from 0.
    pub fn start(answer: impl Fn(usize, &Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mock = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            requests: Default::default(),
            closed: Default::default(),
        };
        let (requests, closed, answer) = (mock.requests.clone(), mock.closed.clone(), Arc::new(answer));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (requests, closed, answer) = (requests.clone(), closed.clone(), answer.clone());
                std::thread::spawn(move || serve(stream, &requests, &closed, answer.as_ref()));
            }
        });
        mock
    }

    /// One answer for each request, in order.
    pub fn script(answers: Vec<Reply>) -> Self {
        let answers = Mutex::new(answers.into_iter().map(Some).collect::<Vec<_>>());
        Self::start(move |n, request| {
            let answer = answers.lock().unwrap().get_mut(n).and_then(Option::take);
            answer.unwrap_or_else(|| status(418, json!({"error": {"message": format!("not expected: {request:?}")}})))
        })
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    pub fn bodies(&self) -> Vec<Value> {
        self.requests().into_iter().map(|request| request.body).collect()
    }
}

fn serve(
    mut stream: TcpStream,
    requests: &Mutex<Vec<Request>>,
    closed: &Mutex<usize>,
    answer: &(dyn Fn(usize, &Request) -> Reply + Send + Sync),
) {
    let mut data = Vec::new();
    let mut buffer = [0; 8192];
    let (head, body) = loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8(data[..end].to_vec()).unwrap();
            let length = head
                .lines()
                .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok());
            let length: usize = length.unwrap_or(0);
            if data.len() >= end + 4 + length {
                break (head, data[end + 4..].to_vec());
            }
        }
        match stream.read(&mut buffer) {
            Ok(n) if n > 0 => data.extend_from_slice(&buffer[..n]),
            _ => return,
        }
    };
    let mut lines = head.lines();
    let request = Request {
        path: lines.next().unwrap().to_owned(),
        headers: lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
            .collect(),
        body: serde_json::from_slice(&body).unwrap(),
    };
    let number = {
        let mut requests = requests.lock().unwrap();
        requests.push(request.clone());
        requests.len() - 1
    };
    let reply = answer(number, &request);
    if reply.hang {
        let _ = stream.read(&mut buffer);
        *closed.lock().unwrap() += 1;
        return;
    }
    let mut head = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\n", reply.status, reply.body.len());
    for (name, value) in reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    let _ = write!(stream, "{head}\r\n{}", reply.body);
}

pub fn merge(mut node: Value, more: Value) -> Value {
    node.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    node
}

/// The `ai-model` node `1`.
pub fn model(provider: &str, url: &str, more: Value) -> Value {
    let node = json!({"id": "1", "type": "ai-model", "provider": provider, "url": url, "model": "m-1",
        "credentials": {"apiKey": KEY}});
    merge(node, more)
}

pub fn node(kind: &str, more: Value) -> Value {
    merge(json!({"id": "2", "type": kind, "z": "0", "model": "1", "wires": [["f"]]}), more)
}

/// A tool `id` that runs a function, in a tab of its own: `add` gives the sum of `a` and `b`.
pub fn tool(id: &str, name: &str, func: &str, more: Value) -> Vec<Value> {
    let schema = json!({"type": "object", "properties": {"a": {"type": "number"}, "b": {"type": "number"}},
        "required": ["a"], "additionalProperties": false});
    vec![
        merge(
            json!({"id": id, "type": "ai tool", "z": "7", "tool": name, "description": format!("The tool {name}"),
                "schema": schema.to_string(), "wires": [[format!("{id}1")]]}),
            more,
        ),
        json!({"id": format!("{id}1"), "type": "function", "z": "7", "func": func, "wires": [[format!("{id}2")]]}),
        json!({"id": format!("{id}2"), "type": "link out", "z": "7", "mode": "return", "links": [], "wires": []}),
    ]
}

pub fn build(nodes: Vec<Value>) -> pnex_flow_core::Result<Engine> {
    let mut flows = vec![
        json!({"id": "0", "type": "tab"}),
        json!({"id": "7", "type": "tab"}),
        json!({"id": "f", "type": "test-once", "z": "0"}),
        json!({"id": "c", "type": "catch", "z": "0", "scope": null, "wires": [["f"]]}),
    ];
    flows.extend(nodes);
    Engine::with_json(&RegistryBuilder::default().build()?, Value::Array(flows), None)
}

pub fn msg(properties: Value) -> Msg {
    let mut msg = Msg::default();
    for (name, value) in properties.as_object().unwrap() {
        msg.set(name.clone(), Variant::from(value));
    }
    msg
}

/// Send the messages to the node `2` and wait for a message for each one.
pub async fn run(nodes: Vec<Value>, msgs: Vec<Msg>) -> Vec<Msg> {
    let count = msgs.len();
    let msgs = msgs.into_iter().map(|msg| ("2".parse().unwrap(), msg)).collect();
    build(nodes).unwrap().run_once_with_inject(count, LIMIT, msgs).await.unwrap()
}

pub async fn ask(nodes: Vec<Value>, payload: Value) -> Msg {
    run(nodes, vec![msg(json!({"payload": payload}))]).await.remove(0)
}

pub fn get(msg: &Msg, name: &str) -> Value {
    if let Some(error) = msg.get("error").filter(|_| name != "error" && name != "ai") {
        panic!("{}", serde_json::to_string(error).unwrap());
    }
    serde_json::to_value(msg.get(name)).unwrap()
}

/// The text of the error that the `catch` node got.
pub fn error(msg: &Msg) -> String {
    let error = get(msg, "error");
    error["message"].as_str().unwrap_or_else(|| panic!("no error in {msg:?}")).to_owned()
}

pub fn openai(reason: &str, message: Value) -> Reply {
    ok(json!({"choices": [{"index": 0, "finish_reason": reason, "message": message}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}}))
}

pub fn openai_text(text: &str) -> Reply {
    openai("stop", json!({"role": "assistant", "content": text, "refusal": null}))
}

pub fn openai_calls(calls: &[(&str, &str, &str)]) -> Reply {
    let call = |(id, name, arguments): &(&str, &str, &str)| json!({"id": id, "type": "function", "function": {"name": name, "arguments": arguments}});
    let calls: Vec<Value> = calls.iter().map(call).collect();
    openai("tool_calls", json!({"role": "assistant", "content": null, "tool_calls": calls}))
}

pub fn anthropic(reason: &str, content: Value) -> Reply {
    ok(json!({"type": "message", "role": "assistant", "content": content, "stop_reason": reason,
        "usage": {"input_tokens": 10, "output_tokens": 5}}))
}

pub fn anthropic_text(text: &str) -> Reply {
    anthropic("end_turn", json!([{"type": "text", "text": text}]))
}
