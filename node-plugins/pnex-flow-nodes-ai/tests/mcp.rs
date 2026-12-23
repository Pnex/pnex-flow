//! The MCP client, with a server of the current version and one of the version before.

mod support;

use serde_json::{Value, json};
use support::*;

fn agent(model_mock: &Mock, mcp: &Mock, tools: &str) -> Vec<Value> {
    vec![
        model("openai", &model_mock.url, json!({})),
        json!({"id": "3", "type": "ai-mcp-server", "name": "files", "url": format!("{}/mcp", mcp.url), "tools": tools,
            "credentials": {"token": "mcp-token-0123456789"}}),
        node("ai agent", json!({"server": "3"})),
    ]
}

fn read_tool() -> Value {
    json!({"name": "files.read", "description": "Read a file", "inputSchema": {"type": "object",
        "properties": {"path": {"type": "string", "x-mcp-header": "Path"}}, "required": ["path"]}})
}

fn rpc(request: &Request, result: Value) -> Reply {
    ok(json!({"jsonrpc": "2.0", "id": request.body["id"], "result": result}))
}

fn call(input: &str) -> Mock {
    Mock::script(vec![openai_calls(&[("1", "files_read", input)]), openai_text("ok")])
}

#[tokio::test]
async fn an_agent_calls_a_tool_of_an_mcp_server() {
    let mcp = Mock::start(|_, request| match request.body["method"].as_str().unwrap() {
        "tools/list" if request.body["params"].get("cursor").is_none() => {
            let other = json!({"name": "files.delete", "inputSchema": {"type": "object"}});
            rpc(request, json!({"resultType": "complete", "tools": [other], "nextCursor": "2"}))
        }
        "tools/list" => rpc(request, json!({"resultType": "complete", "tools": [read_tool()]})),
        _ => {
            let result = json!({"resultType": "complete", "content": [{"type": "text", "text": "hello"},
                {"type": "image", "data": "", "mimeType": "image/png"}]});
            let body = format!(
                ": ping\n\ndata: {}\n\nevent: message\ndata: {}\n\n",
                json!({"jsonrpc": "2.0", "method": "notifications/progress"}),
                json!({"jsonrpc": "2.0", "id": request.body["id"], "result": result})
            );
            Reply { body, ..ok(Value::Null) }.with("Content-Type", "text/event-stream")
        }
    });
    let model = call(r#"{"path": "/é"}"#);
    assert_eq!(get(&ask(agent(&model, &mcp, "files.read"), json!("Go")).await, "payload"), "ok");

    let requests = mcp.requests();
    assert_eq!(requests.len(), 3);
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "pnex-flow", "version": env!("CARGO_PKG_VERSION")},
        "io.modelcontextprotocol/clientCapabilities": {}});
    assert_eq!(requests[1].body["params"], json!({"cursor": "2", "_meta": meta}));
    let request = &requests[2];
    assert_eq!(request.path, "POST /mcp HTTP/1.1");
    assert_eq!(request.body["params"], json!({"name": "files.read", "arguments": {"path": "/é"}, "_meta": meta}));
    for (name, value) in [
        ("accept", "application/json, text/event-stream"),
        ("authorization", "Bearer mcp-token-0123456789"),
        ("mcp-protocol-version", "2026-07-28"),
        ("mcp-method", "tools/call"),
        ("mcp-name", "files.read"),
        ("mcp-param-path", "=?base64?L8Op?="),
    ] {
        assert_eq!(request.header(name), Some(value), "{name}");
    }
    // The model sees the permitted tool only.
    let tools = model.bodies()[0]["tools"].clone();
    assert_eq!(tools.as_array().unwrap().len(), 1);
    assert_eq!(tools[0]["function"]["name"], "files_read");
    let result = model.bodies()[1]["messages"][2]["content"].clone();
    assert_eq!(result, "hello\n[not supported: content of the type \"image\"]");
}

#[tokio::test]
async fn an_older_server_gets_a_session() {
    let mcp = Mock::start(|n, request| {
        let method = request.body["method"].as_str().unwrap().to_owned();
        let session = request.header("mcp-session-id");
        match method.as_str() {
            "initialize" => {
                let result = json!({"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                    "serverInfo": {"name": "s", "version": "1"}});
                rpc(request, result).with("Mcp-Session-Id", if n < 5 { "S1" } else { "S2" })
            }
            _ if session.is_none() => {
                status(400, json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": "no session"}}))
            }
            // The first session ends before the second message.
            _ if session == Some("S1") && n >= 5 => status(404, json!({"error": "session not found"})),
            "notifications/initialized" => status(202, Value::Null),
            "tools/list" => rpc(request, json!({"tools": [read_tool()]})),
            _ => rpc(request, json!({"content": [{"type": "text", "text": "no file"}], "isError": true})),
        }
    });
    let input = r#"{"path": "a"}"#;
    let model = Mock::start(move |n, _| match n % 2 {
        0 => openai_calls(&[("1", "files_read", input)]),
        _ => openai_text("ok"),
    });
    let msgs = vec![msg(json!({"payload": "one"})), msg(json!({"payload": "two"}))];
    let results = run(agent(&model, &mcp, "files.read"), msgs).await;
    assert_eq!(get(&results[1], "payload"), "ok");
    assert_eq!(model.bodies()[1]["messages"][2]["content"], "Error: no file");

    let requests = mcp.requests();
    let methods: Vec<_> = requests.iter().map(|r| r.body["method"].as_str().unwrap()).collect();
    let start = ["initialize", "notifications/initialized", "tools/list", "tools/call"];
    assert_eq!(methods, [&["tools/list"][..], &start, &["tools/list"], &start].concat());
    assert_eq!(
        requests[1].body["params"],
        json!({"protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "pnex-flow", "version": env!("CARGO_PKG_VERSION")}})
    );
    assert!(requests[2].body.get("id").is_none(), "a notification has no id");
    assert_eq!(requests[4].body["params"], json!({"name": "files.read", "arguments": {"path": "a"}}));
    assert_eq!(requests[4].header("mcp-protocol-version"), Some("2025-11-25"));
    assert_eq!((requests[4].header("mcp-session-id"), requests[4].header("mcp-method")), (Some("S1"), None));
    assert_eq!(requests[9].header("mcp-session-id"), Some("S2"));
}

#[tokio::test]
async fn a_failed_call_is_never_repeated() {
    for answer in [
        || status(503, json!({"error": "busy"})).with("Retry-After", "0"),
        || status(500, json!({"error": "broken"})),
        || ok(json!({"jsonrpc": "2.0"})),
    ] {
        let mcp = Mock::start(move |_, request| match request.body["method"].as_str().unwrap() {
            "tools/list" => rpc(request, json!({"tools": [read_tool()]})),
            _ => answer(),
        });
        let model = call(r#"{"path": "a"}"#);
        ask(agent(&model, &mcp, "files.read"), json!("Go")).await;
        assert_eq!(mcp.requests().len(), 2);
        let result = model.bodies()[1]["messages"][2]["content"].as_str().unwrap().to_owned();
        assert!(result.starts_with("Error: "), "{result}");
    }
}

#[tokio::test]
async fn a_bad_server_stops_the_agent_before_the_model() {
    let list = |tools: Value| Mock::start(move |_, request| rpc(request, json!({"tools": tools})));
    let bad_header = json!({"name": "files.read", "inputSchema": {"type": "object",
        "properties": {"a": {"type": "array", "items": {"type": "string", "x-mcp-header": "A"}}}}});
    let denied = Mock::start(|_, _| status(401, json!({"error": "bad token mcp-token-0123456789"})));
    let endless = Mock::start(|_, request| rpc(request, json!({"tools": [], "nextCursor": "x"})));
    let asks = Mock::start(|_, request| rpc(request, json!({"resultType": "input_required", "tools": []})));
    let new = Mock::start(|_, request| {
        status(
            400,
            json!({"jsonrpc": "2.0", "id": request.body["id"], "error": {"code": -32022, "message": "version",
            "data": {"supported": ["2030-01-01"]}}}),
        )
    });
    for (mcp, expected, count) in [
        (list(json!([])), "no tool with the name 'files.read'", 1),
        (list(json!([bad_header])), "x-mcp-header", 1),
        (denied, "HTTP 401: bad token ***", 1),
        (endless, "more than 20 pages", 20),
        (asks, "Not supported", 1),
        (new, "error -32022", 1),
    ] {
        let model = Mock::script(vec![]);
        let result = ask(agent(&model, &mcp, "files.read"), json!("Go")).await;
        assert!(error(&result).contains(expected), "{}", error(&result));
        assert!(error(&result).contains("MCP server 'files'"), "{}", error(&result));
        assert_eq!((mcp.requests().len(), model.requests().len()), (count, 0), "{expected}");
    }
}
