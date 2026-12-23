//! The two wire protocols: the OpenAI Chat Completions API, that many servers have, and the Anthropic
//! Messages API.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pnex_flow_core::Result;
use pnex_flow_core::runtime::model::Variant;
use serde_json::{Value, json};

use crate::common::*;
use crate::tool::Tool;

pub const ANTHROPIC_VERSION: &str = "2026-10-21";
/// The Messages API needs a limit. The thinking of the model is in it.
const ANTHROPIC_MAX_TOKENS: u64 = 16_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Protocol {
    OpenAi,
    Anthropic,
}

/// One request to the model. `messages` are in the form of the protocol.
pub struct Ask<'a> {
    pub model: &'a str,
    pub max_tokens: Option<u64>,
    pub system: &'a str,
    pub messages: &'a [Value],
    pub tools: &'a [Tool],
    pub schema: Option<&'a Value>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Usage {
    /// All the tokens of the prompt, with the tokens of the cache.
    pub input: u64,
    pub output: u64,
    pub cached: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input.saturating_add(self.output)
    }

    pub fn add(&mut self, other: Usage) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached = self.cached.saturating_add(other.cached);
    }

    pub fn json(&self) -> Value {
        json!({"inputTokens": self.input, "outputTokens": self.output, "cachedTokens": self.cached})
    }
}

/// The model asks for a tool. `input` is an error when its text is not JSON.
#[derive(Debug)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Result<Value, String>,
}

#[derive(Debug)]
pub struct Reply {
    /// The text blocks of the answer.
    pub texts: Vec<String>,
    /// Empty: the answer is the last one.
    pub calls: Vec<Call>,
    /// The message to send back with the results of the tools.
    pub message: Value,
}

pub enum Image {
    Data { media_type: &'static str, base64: String },
    Url(String),
}

impl Image {
    pub fn parse(value: &Variant) -> Result<Self> {
        match value {
            Variant::Bytes(data) => {
                let media_type = match data.as_slice() {
                    [0x89, b'P', b'N', b'G', ..] => "image/png",
                    [0xff, 0xd8, 0xff, ..] => "image/jpeg",
                    [b'G', b'I', b'F', b'8', ..] => "image/gif",
                    [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
                    _ => return Err(invalid("an image must be PNG, JPEG, GIF or WebP")),
                };
                Ok(Self::Data { media_type, base64: STANDARD.encode(data) })
            }
            Variant::String(url) if url.starts_with("https://") => Ok(Self::Url(url.clone())),
            _ => Err(invalid("an image must be a buffer or an https URL")),
        }
    }
}

impl Protocol {
    pub fn path(self) -> &'static str {
        match self {
            Self::OpenAi => "/chat/completions",
            Self::Anthropic => "/v1/messages",
        }
    }

    pub fn body(self, ask: &Ask<'_>) -> Value {
        let mut messages = ask.messages.to_vec();
        let mut body = json!({"model": ask.model});
        match self {
            Self::OpenAi => {
                if !ask.system.is_empty() {
                    messages.insert(0, json!({"role": "system", "content": ask.system}));
                }
                if let Some(max) = ask.max_tokens {
                    body["max_completion_tokens"] = max.into();
                }
                if !ask.tools.is_empty() {
                    let tool = |tool: &Tool| {
                        json!({"type": "function", "function": {
                            "name": tool.name, "description": tool.description, "parameters": tool.schema.json}})
                    };
                    body["tools"] = ask.tools.iter().map(tool).collect();
                }
                if let Some(schema) = ask.schema {
                    body["response_format"] = json!({"type": "json_schema",
                        "json_schema": {"name": "answer", "strict": true, "schema": schema}});
                }
            }
            Self::Anthropic => {
                body["max_tokens"] = ask.max_tokens.unwrap_or(ANTHROPIC_MAX_TOKENS).into();
                if !ask.system.is_empty() {
                    body["system"] = ask.system.into();
                }
                if !ask.tools.is_empty() {
                    let tool = |tool: &Tool| json!({"name": tool.name, "description": tool.description, "input_schema": tool.schema.json});
                    body["tools"] = ask.tools.iter().map(tool).collect();
                }
                if let Some(schema) = ask.schema {
                    body["output_config"] = json!({"format": {"type": "json_schema", "schema": schema}});
                }
            }
        }
        body["messages"] = Value::Array(messages);
        body
    }

    pub fn user(self, text: &str, images: &[Image]) -> Value {
        if images.is_empty() {
            return json!({"role": "user", "content": text});
        }
        let image = |image: &Image| match (self, image) {
            (Self::OpenAi, Image::Url(url)) => json!({"type": "image_url", "image_url": {"url": url}}),
            (Self::OpenAi, Image::Data { media_type, base64 }) => {
                json!({"type": "image_url", "image_url": {"url": format!("data:{media_type};base64,{base64}")}})
            }
            (Self::Anthropic, Image::Url(url)) => json!({"type": "image", "source": {"type": "url", "url": url}}),
            (Self::Anthropic, Image::Data { media_type, base64 }) => {
                json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": base64}})
            }
        };
        let mut content: Vec<Value> = images.iter().map(image).collect();
        content.push(json!({"type": "text", "text": text}));
        json!({"role": "user", "content": content})
    }

    /// The messages with the result of each call, in the order of the calls.
    pub fn results(self, results: &[(String, Result<String, String>)]) -> Vec<Value> {
        let text = |result: &Result<String, String>| match (self, result) {
            (_, Ok(text)) => text.clone(),
            (Self::OpenAi, Err(error)) => format!("Error: {error}"),
            (Self::Anthropic, Err(error)) => error.clone(),
        };
        match self {
            Self::OpenAi => results
                .iter()
                .map(|(id, result)| json!({"role": "tool", "tool_call_id": id, "content": text(result)}))
                .collect(),
            Self::Anthropic => {
                let block = |(id, result): &(String, Result<String, String>)| {
                    json!({"type": "tool_result", "tool_use_id": id, "content": text(result),
                        "is_error": result.is_err()})
                };
                vec![json!({"role": "user", "content": results.iter().map(block).collect::<Vec<_>>()})]
            }
        }
    }

    /// The tokens of an answer. An answer without them is an error: the limit of an agent needs them.
    pub fn usage(self, answer: &Value) -> Result<Usage> {
        let usage = &answer["usage"];
        let count = |name: &str| usage[name].as_u64();
        let usage = match self {
            Self::OpenAi => count("prompt_tokens").map(|input| Usage {
                input,
                // A server can leave it out when there is no output.
                output: count("completion_tokens").unwrap_or(0),
                cached: usage["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
            }),
            Self::Anthropic => count("input_tokens").zip(count("output_tokens")).map(|(input, output)| {
                let cached = count("cache_read_input_tokens").unwrap_or(0);
                let written = count("cache_creation_input_tokens").unwrap_or(0);
                Usage { input: input.saturating_add(cached).saturating_add(written), output, cached }
            }),
        };
        usage.ok_or_else(|| invalid("the answer has no token usage"))
    }

    /// The answer of the model. An answer that is refused or not complete is an error, and none of its
    /// tool calls runs.
    pub fn reply(self, answer: &Value) -> Result<Reply> {
        match self {
            Self::OpenAi => openai_reply(answer),
            Self::Anthropic => anthropic_reply(answer),
        }
    }
}

fn no_answer() -> anyhow::Error {
    invalid("the server gave no answer of a model")
}

fn truncated(reason: &str) -> anyhow::Error {
    invalid(format!("the answer is not complete ({reason}): increase the maximum of tokens or make the prompt shorter"))
}

fn refused(text: &str) -> anyhow::Error {
    invalid(format!("the model refused to answer: {}", cut(text, 500)))
}

fn openai_reply(answer: &Value) -> Result<Reply> {
    let choice = &answer["choices"][0];
    let message = choice["message"].as_object().ok_or_else(no_answer)?;
    if let Some(refusal) = message.get("refusal").and_then(Value::as_str).filter(|text| !text.is_empty()) {
        return Err(refused(refusal));
    }
    let calls = message.get("tool_calls").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    match choice["finish_reason"].as_str().unwrap_or("none") {
        "stop" if calls.is_empty() => {}
        "tool_calls" if !calls.is_empty() => {}
        "length" => return Err(truncated("length")),
        "content_filter" => return Err(refused("content filter")),
        reason => return Err(invalid(format!("the model stopped with the reason '{}'", cut(reason, 100)))),
    }
    let content = message.get("content").cloned().unwrap_or_default();
    let mut back = json!({"role": "assistant", "content": content});
    if !calls.is_empty() {
        back["tool_calls"] = calls.into();
    }
    let calls = calls
        .iter()
        .map(|call| {
            let function = &call["function"];
            let arguments = function["arguments"].as_str().unwrap_or_default();
            Some(Call {
                id: call["id"].as_str()?.to_owned(),
                name: function["name"].as_str()?.to_owned(),
                input: serde_json::from_str(arguments).map_err(|error| format!("the input is not JSON: {error}")),
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(no_answer)?;
    Ok(Reply { texts: content.as_str().map(str::to_owned).into_iter().collect(), calls, message: back })
}

fn anthropic_reply(answer: &Value) -> Result<Reply> {
    let content = answer["content"].as_array().ok_or_else(no_answer)?;
    let of_type = |kind: &'static str| content.iter().filter(move |block| block["type"] == kind);
    let calls: Vec<Call> = of_type("tool_use")
        .map(|block| {
            Some(Call {
                id: block["id"].as_str()?.to_owned(),
                name: block["name"].as_str()?.to_owned(),
                input: Ok(block["input"].clone()),
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(no_answer)?;
    match answer["stop_reason"].as_str().unwrap_or("none") {
        "end_turn" | "stop_sequence" if calls.is_empty() => {}
        "tool_use" if !calls.is_empty() => {}
        reason @ ("max_tokens" | "model_context_window_exceeded") => return Err(truncated(reason)),
        "refusal" => {
            let details = &answer["stop_details"];
            let text = details["explanation"].as_str().or(details["category"].as_str());
            return Err(refused(text.unwrap_or("no reason")));
        }
        reason => return Err(invalid(format!("the model stopped with the reason '{}'", cut(reason, 100)))),
    }
    let texts = of_type("text").filter_map(|block| block["text"].as_str()).map(str::to_owned).collect();
    // The API wants the blocks back without a change, the thinking too.
    Ok(Reply { texts, calls, message: json!({"role": "assistant", "content": content}) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn openai(reason: &str, message: Value) -> Result<Reply> {
        Protocol::OpenAi.reply(&json!({"choices": [{"finish_reason": reason, "message": message}]}))
    }

    fn anthropic(reason: &str, content: Value) -> Result<Reply> {
        Protocol::Anthropic.reply(&json!({"stop_reason": reason, "content": content}))
    }

    #[test]
    fn a_tool_runs_only_after_a_complete_answer() {
        let calls = json!({"content": null, "tool_calls": [
            {"id": "1", "type": "function", "function": {"name": "a", "arguments": "{\"x\":1}"}},
            {"id": "2", "type": "function", "function": {"name": "b", "arguments": "{\"x\":"}}]});
        let reply = openai("tool_calls", calls.clone()).unwrap();
        assert_eq!(reply.calls[0].input, Ok(json!({"x": 1})));
        assert!(reply.calls[1].input.is_err());
        for reason in ["length", "stop", "content_filter", "function_call"] {
            assert!(openai(reason, calls.clone()).is_err(), "{reason}");
        }
        let calls = json!([{"type": "thinking", "thinking": "", "signature": "s"},
            {"type": "tool_use", "id": "1", "name": "a", "input": {}}]);
        assert_eq!(anthropic("tool_use", calls.clone()).unwrap().message["content"], calls);
        for reason in ["max_tokens", "end_turn", "refusal", "schema_enforcement_failed", "pause_turn"] {
            assert!(anthropic(reason, calls.clone()).is_err(), "{reason}");
        }
    }

    #[test]
    fn an_answer_that_is_not_one_is_an_error() {
        for answer in [json!({}), json!([]), json!("text"), json!({"choices": []}), json!({"content": "text"})] {
            assert!(Protocol::OpenAi.reply(&answer).is_err() && Protocol::Anthropic.reply(&answer).is_err());
            assert!(Protocol::OpenAi.usage(&answer).is_err() && Protocol::Anthropic.usage(&answer).is_err());
        }
        assert!(openai("tool_calls", json!({"tool_calls": [{"function": {"name": "a"}}]})).is_err());
    }

    #[test]
    fn the_tokens_of_the_cache_count() {
        let usage = json!({"usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_input_tokens": 10,
            "cache_creation_input_tokens": 100}});
        assert_eq!(Protocol::Anthropic.usage(&usage).unwrap(), Usage { input: 111, output: 2, cached: 10 });
    }

    #[test]
    fn an_image_is_a_known_type_or_an_https_url() {
        assert!(matches!(
            Image::parse(&Variant::Bytes(b"\x89PNG....".to_vec())),
            Ok(Image::Data { media_type: "image/png", .. })
        ));
        assert!(Image::parse(&Variant::Bytes(b"<svg>".to_vec())).is_err());
        assert!(Image::parse(&Variant::from("file:///etc/passwd")).is_err());
    }
}
