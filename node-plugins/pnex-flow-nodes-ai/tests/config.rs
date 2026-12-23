//! What must fail at deploy.

mod support;

use serde_json::{Value, json};
use support::*;

fn refused(nodes: Vec<Value>, expected: &str) {
    let error = match build(nodes.clone()) {
        Ok(_) => panic!("no error: {nodes:?}"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains(expected), "{error}: {nodes:?}");
    assert!(!error.contains(KEY));
}

#[test]
fn a_bad_model_is_a_deploy_error() {
    let with = |more: Value| vec![model("openai", "https://example.com/v1", more), node("ai chat", json!({}))];
    assert!(build(with(json!({}))).is_ok());
    assert!(build(with(json!({"url": ""}))).is_ok());
    assert!(build(with(json!({"url": "http://localhost:11434/v1", "credentials": {}}))).is_ok());
    refused(with(json!({"provider": "other"})), "Not supported");
    refused(with(json!({"model": ""})), "no model name");
    refused(with(json!({"url": "", "credentials": {}})), "no API key");
    refused(with(json!({"url": "http://example.com"})), "use https");
    refused(with(json!({"timeout": "0"})), "timeout");
    refused(with(json!({"maxTokens": "many"})), "maxTokens");
}

#[test]
fn a_bad_node_is_a_deploy_error() {
    let with = |kind: &str, more: Value| vec![model("openai", "https://example.com/v1", json!({})), node(kind, more)];
    refused(with("ai chat", json!({"model": "9"})), "model");
    refused(with("ai chat", json!({"promptType": "sql"})), "Not supported");
    refused(with("ai chat", json!({"schema": "{"})), "schema");
    refused(with("ai chat", json!({"schema": r#"{"type": "string"}"#})), "\"object\"");
    refused(with("ai agent", json!({"links": "a"})), "links");
    refused(with("ai agent", json!({"server": "1"})), "server");
    refused(with("ai agent", json!({"maxSteps": "0"})), "maxSteps");
    refused(with("ai embedding", json!({"dimensions": "-1"})), "dimensions");
    refused(with("ai tool", json!({"tool": "my tool", "description": "d"})), "letters");
    refused(with("ai tool", json!({"tool": "t"})), "no description");
    refused(with("ai tool", json!({"tool": "t", "description": "d", "schema": "[]"})), "\"object\"");
    refused(vec![model("anthropic", "", json!({})), node("ai embedding", json!({}))], "Not supported");
}

#[test]
fn a_bad_mcp_server_is_a_deploy_error() {
    let with = |more: Value| {
        let server = json!({"id": "3", "type": "ai-mcp-server", "url": "https://example.com/mcp", "tools": "a"});
        vec![merge(server, more)]
    };
    assert!(build(with(json!({}))).is_ok());
    refused(with(json!({"tools": " , "})), "no tools");
    refused(with(json!({"url": ""})), "url");
    refused(with(json!({"url": "http://example.com", "credentials": {"token": KEY}})), "use https");
}
