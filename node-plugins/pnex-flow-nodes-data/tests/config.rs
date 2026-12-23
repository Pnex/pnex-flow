//! What must fail at deploy, and what a node does without a server. These tests need no server.

mod support;

use serde_json::{Value, json};
use support::*;

fn refused(nodes: Vec<Value>, expected: &str) {
    let error = match build(nodes.clone()) {
        Ok(_) => panic!("no error: {nodes:?}"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains(expected), "{error}: {nodes:?}");
}

fn sql(kind: &str, server_more: Value, more: Value) -> Vec<Value> {
    let server = server(&format!("{kind}-server"), "localhost:1", merge(json!({"database": "d"}), server_more));
    vec![server, node(kind, merge(json!({"query": "SELECT 1"}), more))]
}

#[test]
fn a_bad_sql_configuration_is_a_deploy_error() {
    for kind in ["postgres", "mysql"] {
        assert!(build(sql(kind, json!({}), json!({}))).is_ok());
        refused(sql(kind, json!({"host": ""}), json!({})), "address");
        refused(sql(kind, json!({"port": "x"}), json!({})), "port");
        refused(sql(kind, json!({"credentials": {}}), json!({})), "user name");
        refused(sql(kind, json!({}), json!({"query": " "})), "no SQL query");
        refused(sql(kind, json!({}), json!({"output": "stream"})), "output");
        refused(sql(kind, json!({}), json!({"rows": "0"})), "rows");
        refused(sql(kind, json!({}), json!({"timeout": "soon"})), "timeout");
        refused(sql(kind, json!({}), json!({"params": "[", "paramsType": "json"})), "params");
        refused(sql(kind, json!({}), json!({"paramsType": "sql"})), "paramsType");
        refused(sql(kind, json!({}), json!({"server": "2"})), "server");
    }
}

#[test]
fn a_bad_redis_configuration_is_a_deploy_error() {
    let with = |server_more: Value, more: Value| {
        vec![server("redis-server", "localhost:1", server_more), node("redis", merge(json!({"command": "GET"}), more))]
    };
    assert!(build(with(json!({}), json!({}))).is_ok());
    refused(with(json!({"database": "x"}), json!({})), "database");
    refused(with(json!({}), json!({"command": ""})), "no command");
    refused(with(json!({}), json!({"datatype": "xml"})), "datatype");
    for command in ["subscribe a", "MULTI", "Select 1", "MONITOR"] {
        refused(with(json!({}), json!({"command": command})), "Not supported");
    }
    let input = json!({"id": "3", "type": "redis in", "z": "0", "server": "1", "wires": [[]]});
    refused(vec![server("redis-server", "localhost:1", json!({})), input], "no channel");
}

#[test]
fn a_bad_mongodb_configuration_is_a_deploy_error() {
    let with = |server_more: Value, more: Value| {
        let server = server("mongodb-server", "localhost:1", merge(json!({"database": "d"}), server_more));
        vec![server, node("mongodb", merge(json!({"collection": "c"}), more))]
    };
    assert!(build(with(json!({"host": "a:1, b"}), json!({}))).is_ok());
    refused(with(json!({"host": "mongodb+srv://a"}), json!({})), "Not supported");
    refused(with(json!({"database": ""}), json!({})), "database");
    refused(with(json!({}), json!({"collection": ""})), "collection");
    refused(with(json!({}), json!({"operation": "dropDatabase"})), "operation");
}

#[test]
fn a_bad_mail_configuration_is_a_deploy_error() {
    let out = |server_more: Value, more: Value| {
        vec![server("smtp-server", "localhost:1", server_more), node("mail out", more)]
    };
    assert!(build(out(json!({}), json!({"from": "a@b.c", "to": "A <a@b.c>, d@e.f"}))).is_ok());
    refused(out(json!({"security": "ssl"}), json!({})), "security");
    refused(out(json!({}), json!({"from": "a@b.c\r\nBcc: x@y.z"})), "from");
    refused(out(json!({}), json!({"to": "nobody"})), "to");
    let input = |server_more: Value, more: Value| {
        let input = json!({"id": "3", "type": "mail in", "z": "0", "server": "1", "wires": [[]]});
        vec![server("imap-server", "localhost:1", server_more), merge(input, more)]
    };
    assert!(build(input(json!({}), json!({}))).is_ok());
    refused(input(json!({"credentials": {}}), json!({})), "user name");
    refused(input(json!({}), json!({"interval": 0})), "interval");
    refused(input(json!({}), json!({"interval": 1800})), "interval");
    refused(input(json!({}), json!({"maxsize": 5000})), "maxsize");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_server_each_message_goes_to_the_catch_node() {
    for nodes in [
        sql("postgres", json!({}), json!({})),
        sql("mysql", json!({}), json!({})),
        vec![server("redis-server", "localhost:1", json!({})), node("redis", json!({"command": "PING"}))],
    ] {
        let kind = nodes[1]["type"].clone();
        // The first error comes from the start, the others from the messages.
        let result = run(nodes, vec![msg(json!({"payload": 1})), msg(json!({"payload": 2}))], 3).await;
        for (msg, payload) in result.iter().zip([Value::Null, json!(1), json!(2)]) {
            assert!(!error(msg).is_empty(), "{kind}");
            assert_eq!(serde_json::to_value(msg.get("payload")).unwrap(), payload, "{kind}");
        }
    }
}
