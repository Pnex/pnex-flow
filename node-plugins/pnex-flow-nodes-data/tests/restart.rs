//! Each node works again after a restart of its server, without a deploy.
//!
//! These tests stop the containers of `tests/servers.sh`, so they are not in the same process as the others:
//! `cargo test` runs one test file after the other.
#![cfg(all(feature = "mail", feature = "mongodb", feature = "mysql", feature = "postgres", feature = "redis"))]

mod support;

use std::time::{Duration, Instant};

use pnex_flow_core::runtime::model::Msg;
use serde_json::{Value, json};
use support::*;

/// Both tests stop the same Redis server.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn docker(action: &str, name: &str) {
    let container = format!("{}{name}", setting("RESTART").unwrap());
    let done = tokio::process::Command::new("docker").args([action, &container]).output().await.unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

/// One message before the stop, one during it, then messages until the node has its connection again.
async fn survives(name: &str, nodes: Vec<Value>, input: Msg) {
    let engine = build(nodes).unwrap();
    engine.start().await.unwrap();
    assert!(send(&engine, input.clone()).await.get("error").is_none(), "{name}");
    docker("stop", name).await;
    let down = send(&engine, input.clone()).await;
    // The node can report the lost connection first. The message has an error of its own in any case.
    assert!(!error(&down).is_empty(), "{name}");
    docker("start", name).await;
    let start = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let result = send(&engine, input.clone()).await;
        if result.get("error").is_none() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "{name}: {}", error(&result));
    }
    engine.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_connects_again_after_a_restart_of_its_server() {
    if setting("RESTART").is_none() {
        return;
    }
    let _turn = ONE_AT_A_TIME.lock().await;
    let sql = json!({"database": "test"});
    for (name, kind) in [("postgres", "postgres"), ("mysql", "mysql"), ("mariadb", "mysql")] {
        let Some(address) = setting(&name.to_uppercase()) else { continue };
        let nodes = vec![
            server(&format!("{kind}-server"), &address, sql.clone()),
            node(kind, json!({"query": "SELECT 1 AS n", "timeout": 10})),
        ];
        survives(name, nodes, msg(json!({}))).await;
    }
    if let Some(address) = setting("REDIS") {
        let login = json!({"credentials": {"password": "secret"}});
        let nodes = vec![server("redis-server", &address, login), node("redis", json!({"command": "PING"}))];
        survives("redis", nodes, msg(json!({}))).await;
    }
    if let Some(address) = setting("MONGODB") {
        let nodes = vec![
            server("mongodb-server", &address, sql),
            node("mongodb", json!({"collection": "none", "timeout": 10})),
        ];
        survives("mongodb", nodes, msg(json!({"payload": {}}))).await;
    }
    if let Some(address) = setting("SMTP") {
        let nodes = vec![
            server("smtp-server", &address, json!({"security": "none"})),
            node("mail out", json!({"from": "a@example.com", "to": "b@example.com", "wires": []})),
            json!({"id": "4", "type": "complete", "z": "0", "scope": ["2"], "wires": [["f"]]}),
        ];
        survives("mailpit", nodes, msg(json!({"payload": "x"}))).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_connects_again_after_a_restart_of_its_server() {
    if setting("RESTART").is_none() {
        return;
    }
    let _turn = ONE_AT_A_TIME.lock().await;
    let (Some(redis), Some(imap)) = (setting("REDIS"), setting("IMAP")) else { return };
    let login = json!({"credentials": {"password": "secret"}});
    let input = json!({"id": "3", "type": "redis in", "z": "0", "server": "1", "topic": "restart", "mode": "channel",
        "wires": [["f"]]});
    let receive = tokio::spawn(collect(vec![server("redis-server", &redis, login.clone()), input]));
    restart("redis").await;
    let publish = vec![server("redis-server", &redis, login), node("redis", json!({"command": "PUBLISH"}))];
    run(publish, vec![msg(json!({"params": ["restart", "back"]}))], 1).await;
    assert_eq!(receive.await.unwrap(), "back");

    let user = unique("restart");
    let login = json!({"security": "none", "credentials": {"user": user, "password": "secret"}});
    let input = json!({"id": "3", "type": "mail in", "z": "0", "server": "1", "wires": [["f"]]});
    let receive = tokio::spawn(collect(vec![server("imap-server", &imap, login), input]));
    restart("dovecot").await;
    let mut client = async_imap::Client::new(tokio::net::TcpStream::connect(&imap).await.unwrap());
    client.read_response().await.unwrap();
    let mut session = client.login(&user, "secret").await.map_err(|(error, _)| error).unwrap();
    session.append("INBOX", None, None, "Subject: s\r\n\r\nback").await.unwrap();
    assert_eq!(receive.await.unwrap().trim(), "back");
}

/// The payload of the first message that is not an error. The node must tell first that the connection is lost.
async fn collect(nodes: Vec<Value>) -> String {
    let engine = build(nodes).unwrap();
    engine.start().await.unwrap();
    let mut errors = 0;
    loop {
        let received = engine.inject_and_collect(1, Duration::from_secs(60), vec![]).await.unwrap().remove(0);
        if received.get("error").is_none() {
            assert!(errors > 0);
            engine.stop().await.unwrap();
            return get(&received, "payload").as_str().unwrap().to_owned();
        }
        errors += 1;
    }
}

async fn restart(name: &str) {
    tokio::time::sleep(Duration::from_secs(2)).await;
    docker("stop", name).await;
    docker("start", name).await;
    // The node tries again each 5 s.
    tokio::time::sleep(Duration::from_secs(12)).await;
}
