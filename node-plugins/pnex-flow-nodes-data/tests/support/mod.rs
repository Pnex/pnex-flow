//! The servers come from `tests/servers.sh`. A test without its server does nothing, and says it.
#![allow(dead_code)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::model::{Msg, Variant};
use pnex_flow_core::runtime::registry::RegistryBuilder;
use pnex_flow_nodes_data as _;
use serde_json::{Value, json};

pub const LIMIT: Duration = Duration::from_secs(30);

/// The value of the environment variable `PNEX_FLOW_TEST_<name>`.
pub fn setting(name: &str) -> Option<String> {
    let name = format!("PNEX_FLOW_TEST_{name}");
    let value = std::env::var(&name).ok();
    if value.is_none() {
        eprintln!("{name} is not set: test not run");
    }
    value
}

/// The configuration node `1` of a server, with the user `pnex` and the password `secret`.
pub fn server(kind: &str, address: &str, more: Value) -> Value {
    let (host, port) = address.rsplit_once(':').unwrap();
    let node = json!({"id": "1", "type": kind, "host": host, "port": port,
        "credentials": {"user": "pnex", "password": "secret"}});
    merge(node, more)
}

/// The node `2`, with its result, its errors in the node `f`.
pub fn node(kind: &str, more: Value) -> Value {
    merge(json!({"id": "2", "type": kind, "z": "0", "server": "1", "wires": [["f"]]}), more)
}

pub fn merge(mut node: Value, more: Value) -> Value {
    node.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    node
}

/// The `tls-config` node `9` with the CA of the test servers.
pub fn tls(ca: &str) -> Value {
    json!({"id": "9", "type": "tls-config", "ca": ca, "verifyservercert": true})
}

pub fn build(nodes: Vec<Value>) -> pnex_flow_core::Result<Engine> {
    let mut flows = vec![
        json!({"id": "0", "type": "tab"}),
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

/// Send the messages to the node `2` and wait for `count` messages.
pub async fn run(nodes: Vec<Value>, msgs: Vec<Msg>, count: usize) -> Vec<Msg> {
    let msgs = msgs.into_iter().map(|msg| ("2".parse().unwrap(), msg)).collect();
    build(nodes).unwrap().run_once_with_inject(count, LIMIT, msgs).await.unwrap()
}

/// One message through a running engine.
pub async fn send(engine: &Engine, msg: Msg) -> Msg {
    engine.inject_and_collect(1, LIMIT, vec![("2".parse().unwrap(), msg)]).await.unwrap().remove(0)
}

pub fn get(msg: &Msg, name: &str) -> Value {
    if let Some(error) = msg.get("error").filter(|_| name != "error") {
        panic!("{}", serde_json::to_string(error).unwrap());
    }
    serde_json::to_value(msg.get(name)).unwrap()
}

/// The text of the error that the `catch` node got.
pub fn error(msg: &Msg) -> String {
    let error = get(msg, "error");
    error["message"].as_str().unwrap_or_else(|| panic!("no error in {msg:?}")).to_owned()
}

/// A name that no other test uses.
pub fn unique(prefix: &str) -> String {
    format!("{prefix}_{}", Msg::generate_id())
}

/// The milliseconds of a `Date`.
pub fn millis(msg: &Variant) -> u128 {
    let Variant::Date(date) = msg else { panic!("{msg:?} is not a date") };
    date.duration_since(UNIX_EPOCH).unwrap().as_millis()
}

pub fn date(millis: u64) -> Variant {
    Variant::Date(SystemTime::UNIX_EPOCH + Duration::from_millis(millis))
}
