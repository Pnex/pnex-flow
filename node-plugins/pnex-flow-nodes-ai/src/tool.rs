//! `ai tool`: the start of a part of a flow that a model can call. It ends at a `link out` node in the
//! mode `return`, as a `link call` does.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use pnex_flow_core::Result;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::common::*;
use crate::mcp::McpTool;

/// A JSON schema for an object, ready for checks. It never loads another document.
#[derive(Clone)]
pub struct Schema {
    pub json: Value,
    validator: Arc<jsonschema::Validator>,
}

impl Schema {
    pub fn parse(text: &str) -> Result<Self> {
        Self::new(serde_json::from_str(text).map_err(|error| invalid(format!("schema: {error}")))?)
    }

    pub fn new(json: Value) -> Result<Self> {
        if json["type"] != "object" {
            return Err(invalid("schema: the type must be \"object\""));
        }
        let validator = jsonschema::validator_for(&json).map_err(|error| invalid(format!("schema: {error}")))?;
        Ok(Self { json, validator: Arc::new(validator) })
    }

    pub fn check(&self, value: &Value) -> Result<(), String> {
        let errors: Vec<String> = self
            .validator
            .iter_errors(value)
            .take(3)
            .map(|error| format!("{} (at '{}')", cut(&error.to_string(), 200), error.instance_path))
            .collect();
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }
}

pub enum Source {
    Flow { node: Arc<dyn FlowNodeBehavior>, timeout: Duration },
    Mcp(McpTool),
}

/// A tool that the user attached to an agent.
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Schema,
    pub source: Source,
}

/// The names that both protocols accept.
pub fn is_tool_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[flow_node("ai tool", red_name = "ai", module = "pnex-flow-nodes-ai")]
pub struct ToolNode {
    base: BaseFlowNodeState,
    tool: String,
    description: String,
    schema: Schema,
    timeout: Duration,
}

impl ToolNode {
    fn build(
        _: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let tool = text(rest, "tool");
        if !is_tool_name(&tool) {
            return Err(invalid(format!("tool '{tool}': use 1 to 64 letters, digits, '_' or '-'")));
        }
        let description = text(rest, "description");
        if description.is_empty() {
            return Err(invalid("no description: the model needs it to select the tool"));
        }
        let schema = match text(rest, "schema").as_str() {
            "" => r#"{"type": "object", "properties": {}, "additionalProperties": false}"#.to_owned(),
            schema => schema.to_owned(),
        };
        Ok(Box::new(Self {
            base,
            tool,
            description,
            schema: Schema::parse(&schema)?,
            timeout: Duration::from_secs(number(rest, "timeout")?.unwrap_or(30)),
        }))
    }

    pub fn tool(&self, node: Arc<dyn FlowNodeBehavior>) -> Tool {
        Tool {
            name: self.tool.clone(),
            description: self.description.clone(),
            schema: self.schema.clone(),
            source: Source::Flow { node, timeout: self.timeout },
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for ToolNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        while !stop.is_cancelled() {
            with_uow(self.as_ref(), stop.clone(), |node, msg| {
                node.fan_out_one(Envelope { port: 0, msg }, stop.clone())
            })
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_schema_checks_the_input() {
        let schema = Schema::parse(
            r#"{"type":"object","properties":{"n":{"type":"integer"}},"required":["n"],"additionalProperties":false}"#,
        )
        .unwrap();
        assert!(schema.check(&json!({"n": 1})).is_ok());
        assert!(schema.check(&json!({"n": "1"})).unwrap_err().contains("/n"));
        assert!(schema.check(&json!({"n": 1, "x": 2})).is_err() && schema.check(&json!([])).is_err());
    }

    #[test]
    fn a_schema_does_not_load_a_document() {
        for address in ["https://example.com/s.json", "file:///etc/hostname"] {
            assert!(Schema::new(json!({"type": "object", "properties": {"a": {"$ref": address}}})).is_err());
        }
        assert!(Schema::parse("{").is_err() && Schema::parse(r#"{"type": "string"}"#).is_err());
    }
}
