//! The `redis` and `redis in` nodes against a real server: see `tests/servers.sh`.
#![cfg(feature = "redis")]

mod support;

use pnex_flow_core::runtime::model::{Msg, Variant};
use serde_json::{Value, json};
use support::*;

fn flow(address: &str, more: Value) -> Vec<Value> {
    // `requirepass` is the password of the user `default`.
    vec![server("redis-server", address, json!({"credentials": {"password": "secret"}})), node("redis", more)]
}

async fn command(address: &str, command: &str, params: Value) -> Msg {
    run(flow(address, json!({"command": command})), vec![msg(json!({"params": params}))], 1).await.remove(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn each_reply_has_its_value() {
    let Some(address) = setting("REDIS") else { return };
    let key = unique("types");
    let steps = [
        ("SET", json!([key, "é"]), json!("OK")),
        ("GET", json!([key]), json!("é")),
        ("GET", json!([format!("{key}none")]), json!(null)),
        ("DEL", json!([key]), json!(1)),
        ("HSET", json!([key, "a", 1, "b", {"c": [true]}]), json!(2)),
        ("HGETALL", json!([key]), json!({"a": "1", "b": "{\"c\":[true]}"})),
        ("DEL", json!([key]), json!(1)),
        ("RPUSH", json!([key, "x", "y"]), json!(2)),
        ("LRANGE", json!([key, 0, -1]), json!(["x", "y"])),
        ("DEL", json!([key]), json!(1)),
        ("ZADD", json!([key, 1.5, "m"]), json!(1)),
        ("ZSCORE", json!([key, "m"]), json!(1.5)),
        ("DEL", json!([key]), json!(1)),
        ("SET", json!([key, 9_007_199_254_740_993_i64]), json!("OK")),
        ("INCRBY", json!([key, 0]), json!("9007199254740993")),
        // The words of the node come first, then the parameters.
        ("OBJECT ENCODING", json!([key]), json!("int")),
        ("DEL", json!([key]), json!(1)),
    ];
    for (name, params, expected) in steps {
        assert_eq!(get(&command(&address, name, params).await, "payload"), expected, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_and_json_have_their_type() {
    let Some(address) = setting("REDIS") else { return };
    let key = unique("bytes");
    let mut input = msg(json!({}));
    input.set("params".into(), Variant::Array(vec![Variant::from(key.as_str()), Variant::Bytes(vec![0, 13, 10, 255])]));
    get(&run(flow(&address, json!({"command": "SET"})), vec![input], 1).await[0], "payload");
    for datatype in ["utf8", "buffer"] {
        let nodes = flow(&address, json!({"command": "GET", "datatype": datatype}));
        let result = run(nodes, vec![msg(json!({"params": [key]}))], 1).await;
        assert_eq!(*result[0].get("payload").unwrap(), Variant::Bytes(vec![0, 13, 10, 255]));
    }
    get(&command(&address, "SET", json!([key, {"a": 1}])).await, "payload");
    let nodes = flow(&address, json!({"command": "GET", "datatype": "json"}));
    let result = run(nodes, vec![msg(json!({"params": [key]}))], 1).await;
    assert_eq!(get(&result[0], "payload"), json!({"a": 1}));
    command(&address, "DEL", json!([key])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_value_never_becomes_a_command() {
    let Some(address) = setting("REDIS") else { return };
    let key = unique("inject");
    let safe = unique("safe");
    command(&address, "SET", json!([safe, "1"])).await;
    for attack in [format!("x\r\nDEL {safe}\r\n"), format!("x\r\n*2\r\n$3\r\nDEL\r\n${}\r\n{safe}\r\n", safe.len())] {
        command(&address, "SET", json!([key, attack])).await;
        assert_eq!(get(&command(&address, "GET", json!([key])).await, "payload"), attack);
        assert_eq!(get(&command(&address, "GET", json!([safe])).await, "payload"), "1");
    }
    command(&address, "DEL", json!([key, safe])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_go_to_the_catch_node_and_the_node_goes_on() {
    let Some(address) = setting("REDIS") else { return };
    for (name, params, expected) in [
        ("NOSUCHCOMMAND", json!([]), "unknown command"),
        ("GET", json!([null]), "a parameter is null"),
        ("GET", json!("a"), "must be an array"),
    ] {
        let result = command(&address, name, params).await;
        assert!(error(&result).contains(expected), "{}", error(&result));
    }
    let engine = build(flow(&address, json!({"command": "BLPOP", "timeout": 1}))).unwrap();
    engine.start().await.unwrap();
    let key = unique("queue");
    let result = send(&engine, msg(json!({"params": [key, 0]}))).await;
    assert!(error(&result).contains("no answer of the server in 1 s"));
    command(&address, "RPUSH", json!([key, "job"])).await;
    let result = send(&engine, msg(json!({"params": [key, 0]}))).await;
    assert_eq!(get(&result, "payload"), json!([key, "job"]));
    engine.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_gives_the_messages_in_their_order() {
    let Some(address) = setting("REDIS") else { return };
    let name = unique("news");
    for (mode, topic) in [("channel", format!("other, {name}")), ("pattern", format!("{name}*"))] {
        let server = server("redis-server", &address, json!({"credentials": {"password": "secret"}}));
        let input = json!({"id": "3", "type": "redis in", "z": "0", "server": "1", "topic": topic, "mode": mode, "datatype": "json", "wires": [["f"]]});
        let receive = tokio::spawn(async move {
            build(vec![server, input]).unwrap().run_once_with_inject(200, LIMIT, vec![]).await.unwrap()
        });
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let messages = (0..200).map(|i| msg(json!({"params": [name, i]}))).collect();
        run(flow(&address, json!({"command": "PUBLISH"})), messages, 200).await;
        let received = receive.await.unwrap();
        assert_eq!(
            received.iter().map(|msg| get(msg, "payload")).collect::<Vec<_>>(),
            (0..200).map(Value::from).collect::<Vec<_>>()
        );
        assert_eq!(get(&received[0], "topic"), json!(name));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_checks_the_certificate() {
    let (Some(address), Some(ca)) = (setting("REDIS_TLS"), setting("CA")) else { return };
    let with = |tls: Value| {
        let server = json!({"credentials": {"password": "secret"}, "usetls": true, "tls": "9"});
        vec![tls, support::server("redis-server", &address, server), node("redis", json!({"command": "PING"}))]
    };
    assert_eq!(get(&run(with(tls(&ca)), vec![msg(json!({}))], 1).await[0], "payload"), "PONG");
    let unknown = json!({"id": "9", "type": "tls-config", "verifyservercert": true});
    let result = run(with(unknown.clone()), vec![], 1).await;
    assert!(error(&result[0]).contains("certificate"), "{}", error(&result[0]));
    let insecure = merge(unknown, json!({"verifyservercert": false}));
    assert_eq!(get(&run(with(insecure), vec![msg(json!({}))], 1).await[0], "payload"), "PONG");
}
