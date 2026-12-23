//! `ai-mcp-server`: the tools of an MCP server, with the Streamable HTTP transport. The protocol version
//! is 2026-07-28. A server that does not know it gets the `initialize` handshake of 2025-11-25.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::nodes::network_nodes::HttpResponse;
use pnex_flow_core::runtime::{context::*, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;

use crate::common::*;
use crate::http::{Endpoint, header};
use crate::tool::{Schema, Source, Tool, is_tool_name};

const VERSION: &str = "2026-07-28";
const OLD_VERSION: &str = "2025-11-25";
/// The versions with the Streamable HTTP transport and the `initialize` handshake.
const OLD_VERSIONS: &[&str] = &[OLD_VERSION, "2025-06-18", "2025-03-26"];
const UNSUPPORTED_VERSION: i64 = -32022;
const MAX_PAGES: usize = 20;

/// How the server wants its requests.
#[derive(Clone)]
enum Era {
    Modern,
    Old { version: String, session: Option<String> },
}

#[global_node("ai-mcp-server", red_name = "ai", module = "pnex-flow-nodes-ai")]
pub struct McpServerNode {
    base: BaseGlobalNodeState,
    endpoint: Endpoint,
    allow: Vec<String>,
    era: Mutex<Option<Era>>,
    next_id: AtomicU64,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "ai-mcp-server",
        fields: &[("token", "password")],
    }
}

/// The answer to one JSON-RPC request.
enum Answer {
    Result(Value),
    Error {
        code: i64,
        message: String,
        data: Value,
    },
    /// No JSON-RPC answer: the error of HTTP.
    Http(HttpResponse),
}

impl McpServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let rest = &config.rest;
        let allow = list(&text(rest, "tools"));
        if allow.is_empty() {
            return Err(invalid("no tools: give the names of the tools that a model can call"));
        }
        let timeout = Duration::from_secs(number(rest, "timeout")?.unwrap_or(60));
        Ok(Box::new(Self {
            base: global_state(engine, config, "ai-mcp-server"),
            endpoint: Endpoint::parse(&text(rest, "url"), credential(rest, "token"), timeout)?,
            allow,
            era: Mutex::default(),
            next_id: AtomicU64::new(1),
        }))
    }

    /// The tools of the server that the user permits.
    pub async fn tools(server: &Arc<dyn GlobalNodeBehavior>) -> Result<Vec<Tool>> {
        let node = server_of(server);
        let named = |error: anyhow::Error| invalid(format!("MCP server '{}': {error}", node.label()));
        let found = node.list().await.map_err(named)?;
        node.allow
            .iter()
            .map(|name| {
                let tool = found.iter().find(|tool| tool["name"] == name.as_str());
                let tool = tool.ok_or_else(|| named(invalid(format!("no tool with the name '{name}'"))))?;
                let schema = Schema::new(tool["inputSchema"].clone())
                    .map_err(|error| named(invalid(format!("the tool '{name}': {error}"))))?;
                let headers = param_headers(&schema.json)
                    .map_err(|error| named(invalid(format!("the tool '{name}': {error}"))))?;
                Ok(Tool {
                    name: model_name(name),
                    description: tool["description"].as_str().unwrap_or_default().to_owned(),
                    schema,
                    source: Source::Mcp(McpTool { server: server.clone(), name: name.clone(), headers }),
                })
            })
            .collect()
    }

    fn label(&self) -> &str {
        if self.base.name.is_empty() { "ai-mcp-server" } else { &self.base.name }
    }

    async fn list(&self) -> Result<Vec<Value>> {
        let mut tools = Vec::new();
        let mut cursor = Value::Null;
        for _ in 0..MAX_PAGES {
            let params = if cursor.is_null() { json!({}) } else { json!({"cursor": cursor}) };
            let page = self.list_page(params).await?;
            tools.extend(page["tools"].as_array().ok_or_else(|| invalid("no list of tools"))?.iter().cloned());
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                return Ok(tools);
            }
        }
        Err(invalid(format!("the list of tools has more than {MAX_PAGES} pages")))
    }

    /// `tools/list` has no effect, so it also finds the version of the server and starts a new session.
    async fn list_page(&self, params: Value) -> Result<Value> {
        // The lock stays: two agents must not start two sessions.
        let mut era = self.era.lock().await;
        let current = era.clone().unwrap_or(Era::Modern);
        let answer = self.request(&current, "tools/list", params.clone(), &[]).await?;
        let again = match (&current, &answer) {
            (Era::Modern, Answer::Error { code: UNSUPPORTED_VERSION, data, .. }) => {
                let supported = data["supported"].as_array().into_iter().flatten();
                supported.filter_map(Value::as_str).any(|version| OLD_VERSIONS.contains(&version))
            }
            // A modern server gives one of the errors of the protocol, an old one gives anything else.
            (Era::Modern, Answer::Error { code, .. }) => !(-32099..=-32020).contains(code) && era.is_none(),
            (Era::Modern, Answer::Http(reply)) => matches!(reply.status, 400 | 404 | 405 | 406 | 415 | 422),
            // The session ended.
            (Era::Old { session: Some(_), .. }, Answer::Http(reply)) => reply.status == 404,
            _ => false,
        };
        if !again {
            let page = self.result(answer)?;
            *era = Some(current);
            return Ok(page);
        }
        *era = None;
        let old = self.initialize().await?;
        let page = self.result(self.request(&old, "tools/list", params, &[]).await?)?;
        *era = Some(old);
        Ok(page)
    }

    async fn initialize(&self) -> Result<Era> {
        let params = json!({"protocolVersion": OLD_VERSION, "capabilities": {}, "clientInfo": client_info()});
        let (reply, id) = self.send(&self.base_headers(), "initialize", params).await?;
        let session = header(&reply, "mcp-session-id").map(str::to_owned);
        let result = self.result(self.answer(reply, id)?)?;
        let version = result["protocolVersion"].as_str().unwrap_or_default().to_owned();
        if !OLD_VERSIONS.contains(&version.as_str()) {
            return Err(PnexFlowError::NotSupported(format!("MCP version '{}'", cut(&version, 50))).into());
        }
        let era = Era::Old { version, session };
        let body = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let reply =
            self.endpoint.post("", &borrowed(&self.headers(&era, "notifications/initialized", &[])), &body).await?;
        if !(200..300).contains(&reply.status) {
            return Err(self.endpoint.error(&reply));
        }
        Ok(era)
    }

    fn headers(&self, era: &Era, method: &str, more: &[(String, String)]) -> Vec<(String, String)> {
        let mut headers = self.base_headers();
        let mut add = |name: &str, value: &str| headers.push((name.to_owned(), value.to_owned()));
        match era {
            Era::Modern => {
                add("mcp-protocol-version", VERSION);
                add("mcp-method", method);
                headers.extend_from_slice(more);
            }
            Era::Old { version, session } => {
                add("mcp-protocol-version", version);
                if let Some(session) = session {
                    add("mcp-session-id", session);
                }
            }
        }
        headers
    }

    fn base_headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![("accept".to_owned(), "application/json, text/event-stream".to_owned())];
        headers.extend(self.endpoint.secret().map(|token| ("authorization".to_owned(), format!("Bearer {token}"))));
        headers
    }

    async fn request(&self, era: &Era, method: &str, mut params: Value, more: &[(String, String)]) -> Result<Answer> {
        if matches!(era, Era::Modern) {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientInfo": client_info(),
                "io.modelcontextprotocol/clientCapabilities": {},
            });
        }
        let (reply, id) = self.send(&self.headers(era, method, more), method, params).await?;
        self.answer(reply, id)
    }

    async fn send(&self, headers: &[(String, String)], method: &str, params: Value) -> Result<(HttpResponse, u64)> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        Ok((self.endpoint.post("", &borrowed(headers), &body).await?, id))
    }

    fn answer(&self, reply: HttpResponse, id: u64) -> Result<Answer> {
        let stream = header(&reply, "content-type").is_some_and(|kind| kind.starts_with("text/event-stream"));
        let body = String::from_utf8_lossy(&reply.body);
        // shortcut: the node reads a stream to its end, read it by event for a server that keeps it open
        let messages = if stream { events(&body) } else { serde_json::from_str(&body).into_iter().collect() };
        let success = (200..300).contains(&reply.status);
        for message in messages {
            // An error of a request that the server could not read has no id.
            if message["id"] != id && (success || !message["id"].is_null()) {
                continue;
            }
            if let Some(code) = message["error"]["code"].as_i64() {
                let text = self.endpoint.clean(message["error"]["message"].as_str().unwrap_or("no message"));
                return Ok(Answer::Error { code, message: text, data: message["error"]["data"].clone() });
            }
            if success && message["result"].is_object() {
                return Ok(Answer::Result(message["result"].clone()));
            }
        }
        if success {
            return Err(invalid("the server gave no JSON-RPC answer"));
        }
        Ok(Answer::Http(reply))
    }

    fn result(&self, answer: Answer) -> Result<Value> {
        let result = match answer {
            Answer::Result(result) => result,
            Answer::Error { code, message, .. } => return Err(invalid(format!("error {code}: {message}"))),
            Answer::Http(reply) => return Err(self.endpoint.error(&reply)),
        };
        match result.get("resultType").map(|kind| kind.as_str().unwrap_or_default()) {
            None | Some("complete") => Ok(result),
            Some("input_required") => {
                Err(PnexFlowError::NotSupported("an MCP tool that asks the user for more data".to_owned()).into())
            }
            Some(_) => Err(invalid("the server gave a result of an unknown type")),
        }
    }
}

#[async_trait]
impl GlobalNodeBehavior for McpServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

fn server_of(server: &Arc<dyn GlobalNodeBehavior>) -> &McpServerNode {
    server.as_any().downcast_ref().expect("checked by config_node")
}

fn client_info() -> Value {
    json!({"name": "pnex-flow", "version": env!("CARGO_PKG_VERSION")})
}

fn borrowed(headers: &[(String, String)]) -> Vec<(&str, &str)> {
    headers.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
}

/// An MCP name can have a character that a model API refuses.
fn model_name(name: &str) -> String {
    if is_tool_name(name) {
        return name.to_owned();
    }
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(64).collect()
}

/// The JSON messages of a stream of server-sent events.
fn events(body: &str) -> Vec<Value> {
    let mut messages = Vec::new();
    let mut data = String::new();
    for line in body.lines().chain([""]) {
        if let Some(value) = line.strip_prefix("data:") {
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            data.push('\n');
        } else if line.is_empty() {
            messages.extend(serde_json::from_str(&data));
            data.clear();
        }
    }
    messages
}

/// The inputs that the server wants in a header too: the name of the header and the path of the input.
fn param_headers(schema: &Value) -> Result<Vec<(String, Vec<String>)>> {
    fn walk(schema: &Value, path: &[String], found: &mut Vec<(String, Vec<String>)>) -> Result<()> {
        for (name, property) in schema["properties"].as_object().into_iter().flatten() {
            let path = [path, std::slice::from_ref(name)].concat();
            if let Some(header) = property.get("x-mcp-header") {
                let header = header.as_str().filter(|h| !h.is_empty() && h.bytes().all(is_token));
                let simple = matches!(property["type"].as_str(), Some("string" | "integer" | "boolean"));
                let header = header.filter(|_| simple).ok_or_else(|| invalid("a bad x-mcp-header"))?;
                if found.iter().any(|(known, _)| known.eq_ignore_ascii_case(header)) {
                    return Err(invalid("two x-mcp-header with one name"));
                }
                found.push((header.to_owned(), path.clone()));
            }
            walk(property, &path, found)?;
        }
        Ok(())
    }
    fn count(value: &Value) -> usize {
        match value {
            Value::Object(map) => {
                usize::from(map.contains_key("x-mcp-header")) + map.values().map(count).sum::<usize>()
            }
            Value::Array(items) => items.iter().map(count).sum(),
            _ => 0,
        }
    }
    let mut found = Vec::new();
    walk(schema, &[], &mut found)?;
    if found.len() != count(schema) {
        return Err(invalid("an x-mcp-header at a place that is not permitted"));
    }
    Ok(found)
}

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// The value of a header, in Base64 when it is not a safe text.
fn header_value(value: &str) -> String {
    let safe = value.bytes().all(|b| matches!(b, b' '..=b'~' | b'\t')) && value.trim() == value;
    let marked = value.starts_with("=?base64?") && value.ends_with("?=");
    if safe && !marked { value.to_owned() } else { format!("=?base64?{}?=", STANDARD.encode(value)) }
}

pub struct McpTool {
    server: Arc<dyn GlobalNodeBehavior>,
    name: String,
    headers: Vec<(String, Vec<String>)>,
}

impl McpTool {
    /// One call. There is no second attempt: the tool can have an effect.
    pub async fn call(&self, input: &Value) -> Result<String> {
        let server = server_of(&self.server);
        let era = server.era.lock().await.clone().unwrap_or(Era::Modern);
        let mut headers = vec![("mcp-name".to_owned(), header_value(&self.name))];
        for (name, path) in &self.headers {
            let value = match path.iter().fold(input, |value, key| &value[key.as_str()]) {
                Value::String(value) => value.clone(),
                Value::Null => continue,
                value => value.to_string(),
            };
            headers.push((format!("mcp-param-{name}"), header_value(&value)));
        }
        let params = json!({"name": self.name, "arguments": input});
        let result = server.result(server.request(&era, "tools/call", params, &headers).await?)?;
        let text = content(result.as_object().expect("checked by answer"));
        if result["isError"] == true { Err(invalid(text)) } else { Ok(text) }
    }
}

/// What the model reads of a result.
fn content(result: &Map<String, Value>) -> String {
    let blocks = result.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    if blocks.is_empty()
        && let Some(value) = result.get("structuredContent")
    {
        return value.to_string();
    }
    let block = |block: &Value| {
        let text = block["text"].as_str().or(block["resource"]["text"].as_str()).or(block["uri"].as_str());
        text.map(str::to_owned).unwrap_or_else(|| format!("[not supported: content of the type {}]", block["type"]))
    };
    blocks.iter().map(block).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_gives_its_messages() {
        let body = ": hello\n\nevent: message\ndata: {\"a\":\ndata: 1}\n\ndata: {\"b\": 2}\r\n\r\ndata: {\"c\": 3}";
        assert_eq!(events(body), [json!({"a": 1}), json!({"b": 2}), json!({"c": 3})]);
    }

    #[test]
    fn a_header_value_is_safe() {
        assert_eq!(header_value("us-west1"), "us-west1");
        assert_eq!(header_value(" padded "), "=?base64?IHBhZGRlZCA=?=");
        assert_eq!(header_value("line1\nline2"), "=?base64?bGluZTEKbGluZTI=?=");
        assert_eq!(header_value("=?base64?literal?="), "=?base64?PT9iYXNlNjQ/bGl0ZXJhbD89?=");
    }

    #[test]
    fn a_bad_header_property_refuses_the_tool() {
        let schema = |property: Value| json!({"type": "object", "properties": {"a": property}});
        let good = schema(json!({"type": "object", "properties": {"b": {"type": "string", "x-mcp-header": "Region"}}}));
        assert_eq!(param_headers(&good).unwrap(), [("Region".to_owned(), vec!["a".to_owned(), "b".to_owned()])]);
        for bad in [
            json!({"type": "string", "x-mcp-header": "a b"}),
            json!({"type": "string", "x-mcp-header": ""}),
            json!({"type": "number", "x-mcp-header": "A"}),
            json!({"type": "array", "items": {"type": "string", "x-mcp-header": "A"}}),
        ] {
            assert!(param_headers(&schema(bad.clone())).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_name_for_the_model_is_valid() {
        assert_eq!(model_name("files.read/é"), "files_read__");
        assert!(is_tool_name(&model_name(&"x.".repeat(90))));
    }
}
