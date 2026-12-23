//! The loop of the agent: tools, limits, memory and stop.

mod support;

use std::time::{Duration, Instant};

use pnex_flow_core::runtime::model::Msg;
use serde_json::{Value, json};
use support::*;

const ADD: &str = "msg.payload = msg.payload.a + (msg.payload.b || 0); return msg;";

fn agent(provider: &str, mock: &Mock, more: Value, tools: Vec<Vec<Value>>) -> Vec<Value> {
    let links: Vec<Value> = tools.iter().map(|tool| tool[0]["id"].clone()).collect();
    let mut nodes = vec![model(provider, &mock.url, json!({})), node("ai agent", merge(json!({"links": links}), more))];
    nodes.extend(tools.into_iter().flatten());
    nodes
}

fn schema() -> Value {
    json!({"type": "object", "properties": {"a": {"type": "number"}, "b": {"type": "number"}},
        "required": ["a"], "additionalProperties": false})
}

#[tokio::test]
async fn an_openai_agent_calls_a_tool() {
    let mock = Mock::script(vec![openai_calls(&[("c1", "add", r#"{"a": 2, "b": 3}"#)]), openai_text("It is 5.")]);
    let nodes = agent("openai", &mock, json!({"system": "Be short."}), vec![tool("a", "add", ADD, json!({}))]);
    let result = ask(nodes, json!("2 + 3?")).await;
    assert_eq!(get(&result, "payload"), "It is 5.");
    assert_eq!(
        get(&result, "ai"),
        json!({"model": "m-1", "usage": {"inputTokens": 20, "outputTokens": 10, "cachedTokens": 0}, "steps": 2,
            "tools": ["add"]})
    );
    let requests = mock.requests();
    assert_eq!(requests[0].path, "POST /chat/completions HTTP/1.1");
    assert_eq!(requests[0].header("authorization"), Some(format!("Bearer {KEY}").as_str()));
    let first = json!([{"role": "system", "content": "Be short."}, {"role": "user", "content": "2 + 3?"}]);
    let tools = json!([{"type": "function", "function": {"name": "add", "description": "The tool add",
        "parameters": schema()}}]);
    assert_eq!(requests[0].body, json!({"model": "m-1", "messages": first, "tools": tools}));
    let mut second = first.as_array().unwrap().clone();
    second.push(json!({"role": "assistant", "content": null, "tool_calls": [
        {"id": "c1", "type": "function", "function": {"name": "add", "arguments": "{\"a\": 2, \"b\": 3}"}}]}));
    second.push(json!({"role": "tool", "tool_call_id": "c1", "content": "5"}));
    assert_eq!(requests[1].body, json!({"model": "m-1", "messages": second, "tools": tools}));
}

#[tokio::test]
async fn an_anthropic_agent_calls_tools_in_parallel() {
    let content = json!([
        {"type": "thinking", "thinking": "", "signature": "SIGNED"},
        {"type": "text", "text": "I look."},
        {"type": "tool_use", "id": "t1", "name": "slow", "input": {"a": 1}},
        {"type": "tool_use", "id": "t2", "name": "add", "input": {"a": 1, "b": 1}},
        {"type": "tool_use", "id": "t3", "name": "add", "input": {"a": "one"}},
        {"type": "tool_use", "id": "t4", "name": "rm", "input": {}}]);
    let mock = Mock::script(vec![anthropic("tool_use", content.clone()), anthropic_text("Done.")]);
    let slow = "setTimeout(() => { msg.payload = {slow: true}; node.send(msg); }, 300);";
    let tools = vec![tool("a", "add", ADD, json!({})), tool("b", "slow", slow, json!({}))];
    let result = ask(agent("anthropic", &mock, json!({"system": "Be short."}), tools), json!("Go")).await;
    assert_eq!(get(&result, "payload"), "Done.");
    assert_eq!(get(&result, "ai")["tools"], json!(["slow", "add", "add", "rm"]));

    let requests = mock.requests();
    assert_eq!(requests[0].path, "POST /v1/messages HTTP/1.1");
    assert_eq!(requests[0].header("x-api-key"), Some(KEY));
    assert_eq!(requests[0].header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(requests[0].header("authorization"), None);
    let declared =
        |name: &str| json!({"name": name, "description": format!("The tool {name}"), "input_schema": schema()});
    let user = json!({"role": "user", "content": "Go"});
    let first = json!({"model": "m-1", "max_tokens": 16000, "system": "Be short.", "messages": [user],
        "tools": [declared("add"), declared("slow")]});
    assert_eq!(requests[0].body, first);
    // The blocks go back without a change. All the results are in one message, in the order of the calls.
    assert_eq!(requests[1].body["messages"][1], json!({"role": "assistant", "content": content}));
    let results = &requests[1].body["messages"][2]["content"];
    assert_eq!(
        results[0],
        json!({"type": "tool_result", "tool_use_id": "t1", "content": "{\"slow\":true}", "is_error": false})
    );
    assert_eq!(results[1], json!({"type": "tool_result", "tool_use_id": "t2", "content": "2", "is_error": false}));
    assert_eq!((&results[2]["tool_use_id"], &results[2]["is_error"]), (&json!("t3"), &json!(true)));
    assert!(results[2]["content"].as_str().unwrap().contains("does not match the schema"), "{results}");
    assert_eq!((&results[3]["tool_use_id"], &results[3]["is_error"]), (&json!("t4"), &json!(true)));
    assert_eq!(requests[1].body["tools"], first["tools"]);
}

#[tokio::test]
async fn a_flow_gets_only_an_input_that_matches_the_schema() {
    let calls = [("1", "add", r#"{"b": 1}"#), ("2", "add", r#"{"a": 1"#), ("3", "add", r#"{"a": 1, "x": 1}"#)];
    let mock =
        Mock::script(vec![openai_calls(&calls), openai_calls(&[("4", "add", r#"{"a": 1}"#)]), openai_text("ok")]);
    let count = "global.set('n', (global.get('n') || 0) + 1); msg.payload = global.get('n'); return msg;";
    ask(agent("openai", &mock, json!({}), vec![tool("a", "add", count, json!({}))]), json!("Go")).await;
    let messages = mock.bodies()[2]["messages"].clone();
    for (index, text) in [(2, "Error: the input does not match"), (3, "Error: the input is not JSON"), (4, "Error: ")] {
        assert!(messages[index]["content"].as_str().unwrap().starts_with(text), "{messages}");
    }
    assert_eq!(messages[6]["content"], "1", "the flow ran one time: {messages}");
}

#[tokio::test]
async fn a_tool_keeps_the_message_and_can_call_other_links() {
    let mock = Mock::script(vec![openai_calls(&[("1", "add", r#"{"a": 1}"#)]), openai_text("ok")]);
    let mut nodes = agent(
        "openai",
        &mock,
        json!({}),
        vec![vec![
            json!({"id": "a", "type": "ai tool", "z": "7", "tool": "add", "description": "d",
            "schema": schema().to_string(), "wires": [["a1"]]}),
            json!({"id": "a1", "type": "link call", "z": "7", "links": ["a3"], "wires": [["a2"]]}),
            json!({"id": "a2", "type": "link out", "z": "7", "mode": "return", "wires": []}),
            json!({"id": "a3", "type": "link in", "z": "7", "wires": [["a4"]]}),
            json!({"id": "a4", "type": "function", "z": "7", "wires": [["a2"]],
            "func": "msg.payload = [msg.user, msg.tool.name, msg.payload.a]; return msg;"}),
        ]],
    );
    nodes[1]["prompt"] = json!("question");
    let result = run(nodes, vec![msg(json!({"question": "Go", "user": "u1"}))]).await.remove(0);
    assert_eq!(get(&result, "payload"), "ok");
    assert_eq!(get(&result, "user"), "u1");
    assert_eq!(result.get("tool"), None);
    assert_eq!(mock.bodies()[1]["messages"][2]["content"], r#"["u1","add",1]"#);
}

#[tokio::test]
async fn an_agent_and_its_tool_can_be_in_a_subflow() {
    let mock = Mock::script(vec![openai_calls(&[("1", "add", r#"{"a": 1, "b": 6}"#)]), openai_text("ok")]);
    let mut inner = tool("a", "add", ADD, json!({}));
    inner.push(node("ai agent", json!({"id": "3", "links": ["a"], "wires": [[]]})));
    for node in &mut inner {
        node["z"] = json!("5");
    }
    let mut nodes = vec![
        model("openai", &mock.url, json!({})),
        json!({"id": "5", "type": "subflow", "name": "s", "in": [{"wires": [{"id": "3"}]}],
            "out": [{"wires": [{"id": "3", "port": 0}]}]}),
        json!({"id": "2", "type": "subflow:5", "z": "0", "wires": [["f"]]}),
    ];
    nodes.extend(inner);
    assert_eq!(get(&ask(nodes, json!("Go")).await, "payload"), "ok");
    assert_eq!(mock.bodies()[1]["messages"][2]["content"], "7");
}

#[tokio::test]
async fn an_error_of_a_tool_goes_to_the_model() {
    let mock = Mock::script(vec![
        openai_calls(&[("1", "bad", r#"{"a": 1}"#), ("2", "lost", r#"{"a": 1}"#)]),
        openai_text("ok"),
    ]);
    let mut bad = tool("a", "bad", "throw new Error('no stock');", json!({}));
    bad.push(json!({"id": "d", "type": "catch", "z": "7", "scope": ["a1"], "wires": [["a2"]]}));
    let lost = tool("b", "lost", "return null;", json!({"timeout": "1"}));
    let result = ask(agent("openai", &mock, json!({}), vec![bad, lost]), json!("Go")).await;
    assert_eq!(get(&result, "payload"), "ok");
    let messages = mock.bodies()[1]["messages"].clone();
    assert!(messages[2]["content"].as_str().unwrap().contains("no stock"), "{messages}");
    assert!(messages[2]["content"].as_str().unwrap().starts_with("Error: "), "{messages}");
    assert_eq!(messages[3]["content"], "Error: no result in 1 s. It is not known if the tool did its work");
}

#[tokio::test]
async fn the_limits_stop_the_agent_before_the_tools() {
    let endless = || Mock::start(|n, _| openai_calls(&[(&n.to_string(), "add", r#"{"a": 1}"#)]));
    let count = "global.set('n', (global.get('n') || 0) + 1); msg.payload = global.get('n'); return msg;";
    let tools = || vec![tool("a", "add", count, json!({}))];

    let mock = endless();
    let result = ask(agent("openai", &mock, json!({"maxSteps": "3"}), tools()), json!("Go")).await;
    assert_eq!(error(&result), "the agent stopped: limit of 3 steps");
    assert_eq!(mock.requests().len(), 3);
    assert_eq!(get(&result, "ai")["tools"], json!(["add", "add"]), "the last call did not run");

    let mock = endless();
    let result = ask(agent("openai", &mock, json!({"maxTokens": "30"}), tools()), json!("Go")).await;
    assert_eq!(error(&result), "the agent stopped: limit of 30 tokens");
    assert_eq!(mock.requests().len(), 2);
    assert_eq!(get(&result, "ai")["usage"]["inputTokens"], 20);

    let mock = Mock::script(vec![hang()]);
    let started = Instant::now();
    let result = ask(agent("openai", &mock, json!({"maxTime": "1"}), tools()), json!("Go")).await;
    assert_eq!(error(&result), "the agent stopped: limit of 1 s");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn one_answer_has_a_limit_of_calls() {
    let ids: Vec<String> = (0..20).map(|n| n.to_string()).collect();
    let calls: Vec<_> = ids.iter().map(|id| (id.as_str(), "add", r#"{"a": 1}"#)).collect();
    let mock = Mock::script(vec![openai_calls(&calls), openai_text("ok")]);
    ask(agent("openai", &mock, json!({}), vec![tool("a", "add", ADD, json!({}))]), json!("Go")).await;
    let messages = mock.bodies()[1]["messages"].as_array().unwrap().clone();
    assert_eq!(messages.len(), 22, "each call has a result");
    assert_eq!(messages[17]["content"], "1");
    assert!(messages[18]["content"].as_str().unwrap().starts_with("Error: not done"));
}

#[tokio::test]
async fn a_long_result_is_cut_and_says_it() {
    let mock = Mock::script(vec![openai_calls(&[("1", "add", r#"{"a": 1}"#)]), openai_text("ok")]);
    let long = "msg.payload = 'é'.repeat(200000); return msg;";
    ask(agent("openai", &mock, json!({}), vec![tool("a", "add", long, json!({}))]), json!("Go")).await;
    let content = mock.bodies()[1]["messages"][2]["content"].as_str().unwrap().to_owned();
    assert!(content.ends_with("[cut: the limit is 100000 characters]") && content.chars().count() < 100_100);
}

#[tokio::test]
async fn a_truncated_or_refused_answer_runs_no_tool() {
    let call = json!({"content": null, "tool_calls": [
        {"id": "1", "type": "function", "function": {"name": "add", "arguments": "{\"a\": 1}"}}]});
    let mark = "global.set('ran', true); return msg;";
    for (reason, expected) in [("length", "not complete"), ("content_filter", "refused")] {
        let mock = Mock::script(vec![openai(reason, call.clone())]);
        let result = ask(agent("openai", &mock, json!({}), vec![tool("a", "add", mark, json!({}))]), json!("Go")).await;
        assert!(error(&result).contains(expected), "{}", error(&result));
        assert_eq!((mock.requests().len(), &get(&result, "ai")["tools"]), (1, &json!([])));
        assert_eq!(get(&result, "ai")["usage"]["outputTokens"], 5);
    }
}

#[tokio::test]
async fn the_memory_keeps_the_turns_of_each_session() {
    for provider in ["openai", "anthropic"] {
        let mock = Mock::start(move |n, _| match provider {
            "openai" => openai_text(&format!("answer {n}")),
            _ => anthropic_text(&format!("answer {n}")),
        });
        let send = |user: &str, text: &str| msg(json!({"payload": text, "user": user}));
        // The name of a session is data, not a path in the context.
        let msgs = vec![send("a.b[0]", "q0"), send("x", "q1"), send("a.b[0]", "q2"), send("a.b[0]", "q3")];
        let more = json!({"session": "user", "sessionType": "msg", "maxTurns": "1"});
        let results = run(agent(provider, &mock, more, vec![]), msgs).await;
        assert_eq!(get(&results[3], "payload"), "answer 3");
        let turn = |role: &str, text: &str| json!({"role": role, "content": text});
        let bodies = mock.bodies();
        assert_eq!(bodies[1]["messages"], json!([turn("user", "q1")]));
        assert_eq!(
            bodies[2]["messages"],
            json!([turn("user", "q0"), turn("assistant", "answer 0"), turn("user", "q2")])
        );
        assert_eq!(
            bodies[3]["messages"],
            json!([turn("user", "q2"), turn("assistant", "answer 2"), turn("user", "q3")])
        );
    }
    // Without a name, two persons would share one session.
    let mock = Mock::script(vec![]);
    let more = json!({"session": "user", "sessionType": "msg"});
    let result = ask(agent("openai", &mock, more, vec![]), json!("Go")).await;
    assert!(error(&result).contains("session is empty") && mock.requests().is_empty());
}

#[tokio::test]
async fn a_stop_closes_the_call() {
    let mock = Mock::script(vec![hang()]);
    let engine = build(agent("openai", &mock, json!({}), vec![])).unwrap();
    engine.start().await.unwrap();
    let id = "2".parse().unwrap();
    let question: Msg = msg(json!({"payload": "Go"}));
    engine.inject_msg(&id, pnex_flow_core::runtime::model::MsgHandle::new(question), Default::default()).await.unwrap();
    while mock.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let started = Instant::now();
    engine.stop().await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*mock.closed.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_missing_or_double_tool_is_an_error_at_the_start() {
    let mock = Mock::script(vec![]);
    let mut missing = agent("openai", &mock, json!({}), vec![]);
    missing[1]["links"] = json!(["99"]);
    let double =
        agent("openai", &mock, json!({}), vec![tool("a", "add", ADD, json!({})), tool("b", "add", ADD, json!({}))]);
    for (nodes, expected) in [(missing, "is missing"), (double, "two tools have the name 'add'")] {
        // No message goes in: the error comes from the start.
        let result = build(nodes).unwrap().run_once_with_inject(1, LIMIT, vec![]).await.unwrap().remove(0);
        assert!(error(&result).contains(expected), "{}", error(&result));
    }
}
