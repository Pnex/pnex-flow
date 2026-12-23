//! `ai embedding`: the vector of a text, or of each text of an array.

use std::sync::Arc;

use async_trait::async_trait;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::*;
use crate::model::Model;
use crate::protocol::*;

/// The limit of the API.
const MAX_INPUTS: usize = 2048;

#[flow_node("ai embedding", red_name = "ai", module = "pnex-flow-nodes-ai")]
struct EmbeddingNode {
    base: BaseFlowNodeState,
    model: Model,
    input: Typed,
    dimensions: Option<u64>,
}

impl EmbeddingNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let model = Model::parse(flow, rest)?;
        if model.protocol != Protocol::OpenAi {
            return Err(PnexFlowError::NotSupported("embeddings with the provider 'anthropic'".to_owned()).into());
        }
        Ok(Box::new(Self {
            base,
            model,
            input: Typed::parse(rest, "input", ("payload", RedPropertyType::Msg))?,
            dimensions: number(rest, "dimensions")?,
        }))
    }

    async fn handle(&self, msg: MsgHandle, stop: &CancellationToken) -> Result<()> {
        let input = self.input.read(self, &msg).await?;
        let texts: &[Variant] = match &input {
            Variant::Array(texts) => texts,
            text => std::slice::from_ref(text),
        };
        if texts.is_empty() || texts.len() > MAX_INPUTS {
            return Err(invalid(format!("the input must have 1 to {MAX_INPUTS} texts")));
        }
        if !texts.iter().all(|text| text.as_str().is_some_and(|text| !text.is_empty())) {
            return Err(invalid("the input must be a text or an array of texts, and no text can be empty"));
        }
        let mut body = json!({"model": self.model.model, "input": input});
        if let Some(dimensions) = self.dimensions {
            body["dimensions"] = dimensions.into();
        }
        let answer = self.model.post("/embeddings", &body).await?;
        let usage = Protocol::OpenAi.usage(&answer)?;
        let mut vectors = vectors(&answer, texts.len())?;
        let payload = if matches!(input, Variant::Array(_)) { Variant::Array(vectors) } else { vectors.remove(0) };
        send_answer(self, &msg, payload, json!({"model": self.model.model, "usage": usage.json()}), stop).await
    }
}

/// The vectors in the order of the texts.
fn vectors(answer: &Value, count: usize) -> Result<Vec<Variant>> {
    let mut vectors = vec![Variant::Null; count];
    for item in answer["data"].as_array().into_iter().flatten() {
        let vector = item["embedding"].as_array().filter(|v| !v.is_empty() && v.iter().all(Value::is_number));
        let slot = item["index"].as_u64().and_then(|index| vectors.get_mut(index as usize));
        if let (Some(slot), Some(vector)) = (slot, vector) {
            *slot = Variant::Array(vector.iter().map(Variant::from).collect());
        }
    }
    if vectors.contains(&Variant::Null) {
        return Err(invalid("the server did not give a vector for each text"));
    }
    Ok(vectors)
}

#[async_trait]
impl FlowNodeBehavior for EmbeddingNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        work_forever(self.as_ref(), &stop, |msg| self.handle(msg, &stop)).await;
    }
}
