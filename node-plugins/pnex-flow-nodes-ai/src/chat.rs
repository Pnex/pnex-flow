//! `ai chat`: one question, one answer.

use std::sync::Arc;

use async_trait::async_trait;
use pnex_flow_core::Result;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::*;
use crate::model::Model;
use crate::protocol::*;
use crate::tool::Schema;

#[flow_node("ai chat", red_name = "ai", module = "pnex-flow-nodes-ai")]
struct ChatNode {
    base: BaseFlowNodeState,
    model: Model,
    prompt: Typed,
    system: Typed,
    images: Typed,
    schema: Option<Schema>,
}

impl ChatNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let schema = text(rest, "schema");
        Ok(Box::new(Self {
            base,
            model: Model::parse(flow, rest)?,
            prompt: Typed::parse(rest, "prompt", ("payload", RedPropertyType::Msg))?,
            system: Typed::parse(rest, "system", ("", RedPropertyType::Str))?,
            images: Typed::parse(rest, "images", ("", RedPropertyType::Msg))?,
            schema: (!schema.is_empty()).then(|| Schema::parse(&schema)).transpose()?,
        }))
    }

    async fn images(&self, msg: &MsgHandle) -> Result<Vec<Image>> {
        if !self.images.is_set() {
            return Ok(Vec::new());
        }
        match self.images.read(self, msg).await? {
            Variant::Null => Ok(Vec::new()),
            Variant::Array(images) => images.iter().map(Image::parse).collect(),
            image => Ok(vec![Image::parse(&image)?]),
        }
    }

    async fn ask(&self, msg: &MsgHandle, usage: &mut Usage) -> Result<Variant> {
        let prompt = self.prompt.read_text(self, msg).await?;
        let system = if self.system.is_set() { self.system.read_text(self, msg).await? } else { String::new() };
        let message = self.model.protocol.user(&prompt, &self.images(msg).await?);
        let schema = self.schema.as_ref().map(|schema| &schema.json);
        let reply = self.model.complete(&system, &[message], &[], schema, usage).await?;
        if !reply.calls.is_empty() {
            return Err(invalid("the model asks for a tool, and the node has none"));
        }
        let Some(schema) = &self.schema else { return Ok(Variant::String(reply.texts.concat())) };
        // A server can ignore the schema: the node checks it too.
        let value = serde_json::from_str::<Value>(reply.texts.last().map(String::as_str).unwrap_or_default())
            .map_err(|error| invalid(format!("the answer is not JSON: {error}")))?;
        schema.check(&value).map_err(|error| invalid(format!("the answer does not match the schema: {error}")))?;
        Ok(Variant::from(value))
    }

    async fn handle(&self, msg: MsgHandle, stop: &CancellationToken) -> Result<()> {
        let mut usage = Usage::default();
        let result = self.ask(&msg, &mut usage).await;
        let ai = json!({"model": self.model.model, "usage": usage.json()});
        match result {
            Ok(payload) => send_answer(self, &msg, payload, ai, stop).await,
            Err(error) => {
                // The `catch` node sees what the failed request cost.
                msg.write().await.set("ai".to_owned(), Variant::from(ai));
                Err(error)
            }
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for ChatNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        work_forever(self.as_ref(), &stop, |msg| self.handle(msg, &stop)).await;
    }
}
