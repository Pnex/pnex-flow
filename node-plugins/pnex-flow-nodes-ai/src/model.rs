//! The configuration node `ai-model`: where a model is and how to call it.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use pnex_flow_core::Result;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use serde_json::Value;

use crate::common::*;
use crate::http::Endpoint;
use crate::protocol::*;
use crate::tool::Tool;

#[global_node("ai-model", red_name = "ai", module = "pnex-flow-nodes-ai")]
pub struct ModelNode {
    base: BaseGlobalNodeState,
    pub protocol: Protocol,
    endpoint: Endpoint,
    pub model: String,
    max_tokens: Option<u64>,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "ai-model",
        fields: &[("apiKey", "password")],
    }
}

impl ModelNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let rest = &config.rest;
        let (protocol, default_url) = match choice(rest, "provider", &["openai", "anthropic"])? {
            "anthropic" => (Protocol::Anthropic, "https://api.anthropic.com"),
            _ => (Protocol::OpenAi, "https://api.openai.com/v1"),
        };
        let model = text(rest, "model");
        if model.is_empty() {
            return Err(invalid("no model name"));
        }
        let key = credential(rest, "apiKey");
        let mut url = text(rest, "url");
        if url.is_empty() {
            if key.is_none() {
                return Err(invalid("no API key"));
            }
            url = default_url.to_owned();
        }
        let timeout = Duration::from_secs(number(rest, "timeout")?.unwrap_or(300));
        Ok(Box::new(Self {
            base: global_state(engine, config, "ai-model"),
            protocol,
            endpoint: Endpoint::parse(&url, key, timeout)?,
            model,
            max_tokens: number(rest, "maxTokens")?,
        }))
    }

    /// One request to an API of the provider.
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let bearer = self.endpoint.secret().map(|key| format!("Bearer {key}"));
        let mut headers = Vec::new();
        match self.protocol {
            Protocol::OpenAi => headers.extend(bearer.as_deref().map(|bearer| ("authorization", bearer))),
            Protocol::Anthropic => {
                headers.push(("anthropic-version", ANTHROPIC_VERSION));
                headers.extend(self.endpoint.secret().map(|key| ("x-api-key", key)));
            }
        }
        self.endpoint.ask(path, &headers, body).await
    }

    /// One answer of the model. `usage` grows also when the answer is an error.
    pub async fn complete(
        &self,
        system: &str,
        messages: &[Value],
        tools: &[Tool],
        schema: Option<&Value>,
        usage: &mut Usage,
    ) -> Result<Reply> {
        let ask = Ask { model: &self.model, max_tokens: self.max_tokens, system, messages, tools, schema };
        let answer = self.post(self.protocol.path(), &self.protocol.body(&ask)).await?;
        usage.add(self.protocol.usage(&answer)?);
        self.protocol.reply(&answer)
    }
}

#[async_trait]
impl GlobalNodeBehavior for ModelNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

/// The `ai-model` node of an operation node.
pub struct Model(Arc<dyn GlobalNodeBehavior>);

impl Model {
    pub fn parse(flow: &Flow, rest: &Value) -> Result<Self> {
        Ok(Self(config_node::<ModelNode>(flow, rest, "model")?))
    }
}

impl std::ops::Deref for Model {
    type Target = ModelNode;

    fn deref(&self) -> &ModelNode {
        self.0.as_any().downcast_ref().expect("checked by config_node")
    }
}
