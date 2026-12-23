//! The requests to a model, without tools: `ai chat`, `ai embedding`, errors and the key.

mod support;

use std::time::{Duration, Instant};

use pnex_flow_core::runtime::model::Variant;
use serde_json::{Value, json};
use support::*;

fn chat(provider: &str, mock: &Mock, more: Value) -> Vec<Value> {
    vec![model(provider, &mock.url, json!({"maxTokens": "500"})), node("ai chat", more)]
}

#[tokio::test]
async fn a_chat_sends_the_prompt_the_images_and_the_system_text() {
    let more =
        json!({"prompt": "Look", "promptType": "str", "system": "sys", "systemType": "msg", "images": "pictures"});
    let mut question = msg(json!({"sys": "Be short.", "topic": "t"}));
    let png = Variant::Bytes(b"\x89PNG".to_vec());
    question.set("pictures".into(), Variant::Array(vec![png, "https://example.com/a.jpg".into()]));

    let mock = Mock::script(vec![openai_text("A cat.")]);
    let result = run(chat("openai", &mock, more.clone()), vec![question.clone()]).await.remove(0);
    assert_eq!((get(&result, "payload"), get(&result, "topic")), (json!("A cat."), json!("t")));
    assert_eq!(
        get(&result, "ai"),
        json!({"model": "m-1", "usage": {"inputTokens": 10, "outputTokens": 5, "cachedTokens": 0}})
    );
    assert_eq!(
        mock.bodies()[0],
        json!({"model": "m-1", "max_completion_tokens": 500, "messages": [
            {"role": "system", "content": "Be short."},
            {"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw=="}},
                {"type": "image_url", "image_url": {"url": "https://example.com/a.jpg"}},
                {"type": "text", "text": "Look"}]}]})
    );

    let mock = Mock::script(vec![anthropic_text("A cat.")]);
    let result = run(chat("anthropic", &mock, more), vec![question]).await.remove(0);
    assert_eq!(get(&result, "payload"), "A cat.");
    assert_eq!(
        mock.bodies()[0],
        json!({"model": "m-1", "max_tokens": 500, "system": "Be short.", "messages": [
            {"role": "user", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw=="}},
                {"type": "image", "source": {"type": "url", "url": "https://example.com/a.jpg"}},
                {"type": "text", "text": "Look"}]}]})
    );
}

#[tokio::test]
async fn a_structured_answer_is_an_object_that_matches_the_schema() {
    let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["n"],
        "additionalProperties": false});
    let more = json!({"schema": schema.to_string()});
    let mock = Mock::script(vec![openai_text(r#"{"n": 3}"#)]);
    assert_eq!(get(&ask(chat("openai", &mock, more.clone()), json!("Go")).await, "payload"), json!({"n": 3}));
    assert_eq!(
        mock.bodies()[0]["response_format"],
        json!({"type": "json_schema", "json_schema": {"name": "answer", "strict": true, "schema": schema}})
    );
    let content = json!([{"type": "text", "text": "I think."}, {"type": "text", "text": "{\"n\": 4}"}]);
    let mock = Mock::script(vec![anthropic("end_turn", content)]);
    assert_eq!(get(&ask(chat("anthropic", &mock, more.clone()), json!("Go")).await, "payload"), json!({"n": 4}));
    assert_eq!(mock.bodies()[0]["output_config"], json!({"format": {"type": "json_schema", "schema": schema}}));

    for (answer, expected) in [(r#"{"n": "3"}"#, "does not match the schema"), ("three", "is not JSON")] {
        let mock = Mock::script(vec![openai_text(answer)]);
        let result = ask(chat("openai", &mock, more.clone()), json!("Go")).await;
        assert!(error(&result).contains(expected), "{}", error(&result));
    }
}

#[tokio::test]
async fn a_refusal_and_a_cut_answer_are_errors() {
    let refusal = ok(json!({"content": [], "stop_reason": "refusal", "usage": {"input_tokens": 9, "output_tokens": 0},
        "stop_details": {"category": "cyber", "explanation": "Not this."}}));
    let mock = Mock::script(vec![refusal]);
    let result = ask(chat("anthropic", &mock, json!({})), json!("Go")).await;
    assert_eq!(error(&result), "the model refused to answer: Not this.");
    assert_eq!(get(&result, "ai")["usage"]["inputTokens"], 9);

    let mock = Mock::script(vec![openai("stop", json!({"content": null, "refusal": "I cannot."}))]);
    assert_eq!(
        error(&ask(chat("openai", &mock, json!({})), json!("Go")).await),
        "the model refused to answer: I cannot."
    );

    let mock = Mock::script(vec![anthropic("max_tokens", json!([{"type": "text", "text": "Half"}]))]);
    assert!(error(&ask(chat("anthropic", &mock, json!({})), json!("Go")).await).contains("not complete (max_tokens)"));

    let mock = Mock::script(vec![]);
    assert!(error(&ask(chat("openai", &mock, json!({})), Value::Null).await).contains("prompt is empty"));
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn only_a_refused_request_goes_out_again() {
    let busy = |code: u16| status(code, json!({"error": {"message": "busy"}})).with("Retry-After", "0");
    let mock = Mock::script(vec![busy(429), busy(503), busy(529), openai_text("ok")]);
    assert_eq!(get(&ask(chat("openai", &mock, json!({})), json!("Go")).await, "payload"), "ok");
    let bodies = mock.bodies();
    assert!(bodies.len() == 4 && bodies.iter().all(|body| *body == bodies[0]));

    let mock = Mock::start(move |_, _| busy(429));
    assert_eq!(error(&ask(chat("openai", &mock, json!({})), json!("Go")).await), "HTTP 429: busy");
    assert_eq!(mock.requests().len(), 4);

    let mock = Mock::script(vec![status(500, json!({"error": {"message": "broken"}})).with("Retry-After", "0")]);
    assert_eq!(error(&ask(chat("openai", &mock, json!({})), json!("Go")).await), "HTTP 500: broken");
    assert_eq!(mock.requests().len(), 1);
}

#[tokio::test]
async fn the_key_stays_on_its_server_and_out_of_the_messages() {
    let echo =
        || json!({"type": "error", "error": {"type": "authentication_error", "message": format!("bad key {KEY}")}});
    for provider in ["openai", "anthropic"] {
        let mock = Mock::script(vec![status(401, echo())]);
        let result = ask(chat(provider, &mock, json!({})), json!("Go")).await;
        assert_eq!(error(&result), "HTTP 401: bad key ***");
        assert!(!format!("{result:?}").contains(KEY));
    }
    let mock = Mock::script(vec![openai_text(&format!("The key is {KEY}"))]);
    assert_eq!(get(&ask(chat("openai", &mock, json!({})), json!("Go")).await, "payload"), "The key is ***");

    // Not even to another path of the same server.
    let other = Mock::script(vec![openai_text("stolen")]);
    let target = format!("{}/x", other.url);
    let mock = Mock::start(move |_, _| status(307, Value::Null).with("Location", &target));
    let result = ask(chat("openai", &mock, json!({})), json!("Go")).await;
    assert!(error(&result).contains("does not follow a redirect"), "{}", error(&result));
    assert!(other.requests().is_empty() && mock.requests().len() == 1);
}

#[tokio::test]
async fn a_slow_or_large_or_strange_answer_is_an_error() {
    let mock = Mock::script(vec![hang()]);
    let started = Instant::now();
    let nodes = vec![model("openai", &mock.url, json!({"timeout": "1"})), node("ai chat", json!({}))];
    assert_eq!(error(&ask(nodes, json!("Go")).await), "no answer of the server in 1 s");
    assert!(started.elapsed() < Duration::from_secs(5));

    let mock = Mock::start(|_, _| openai_text(&"x".repeat(17 * 1024 * 1024)));
    let result = ask(chat("openai", &mock, json!({})), json!("Go")).await;
    assert!(error(&result).contains("too large"), "{}", error(&result));

    let mock = Mock::script(vec![ok(json!("hello"))]);
    assert!(error(&ask(chat("openai", &mock, json!({})), json!("Go")).await).contains("no token usage"));
}

#[tokio::test]
async fn an_embedding_gives_a_vector_for_each_text() {
    let usage = json!({"prompt_tokens": 4, "total_tokens": 4});
    let answer = json!({"data": [{"index": 1, "embedding": [0.5, -1]}, {"index": 0, "embedding": [0.25, 1e-7]}],
        "usage": usage});
    let one = json!({"data": [{"index": 0, "embedding": [1, 2]}], "usage": usage});
    let mock = Mock::script(vec![ok(answer), ok(one.clone()), ok(one)]);
    let nodes = || {
        let model = model("openai", &format!("{}/v1/", mock.url), json!({}));
        vec![model, node("ai embedding", json!({"dimensions": "2"}))]
    };
    assert_eq!(get(&ask(nodes(), json!(["a", "b"])).await, "payload"), json!([[0.25, 1e-7], [0.5, -1]]));
    let result = ask(nodes(), json!("a")).await;
    assert_eq!((get(&result, "payload"), &get(&result, "ai")["usage"]["inputTokens"]), (json!([1, 2]), &json!(4)));
    assert_eq!(mock.requests()[0].path, "POST /v1/embeddings HTTP/1.1");
    assert_eq!(mock.bodies()[0], json!({"model": "m-1", "input": ["a", "b"], "dimensions": 2}));
    assert_eq!(mock.bodies()[1]["input"], "a");
    assert!(error(&ask(nodes(), json!(["a", "b"])).await).contains("a vector for each text"));
    for bad in [json!([]), json!(""), json!([1]), json!({"a": 1})] {
        assert!(error(&ask(nodes(), bad).await).contains("the input must"));
    }
    assert_eq!(mock.requests().len(), 3);
}
