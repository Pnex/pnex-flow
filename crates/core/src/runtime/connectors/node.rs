//! The flow node of a Connector.

use std::sync::Arc;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::account::AccountNode;
use super::error;
use super::executor::Executor;
use super::manifest::{Field, Kind, Manifest, Operation, ResponseType};
use crate::PnexFlowError;
use crate::runtime::context::Context;
use crate::runtime::engine::Engine;
use crate::runtime::eval::evaluate_raw_node_property;
use crate::runtime::flow::Flow;
use crate::runtime::model::json::RedFlowNodeConfig;
use crate::runtime::model::{ContextHolder, ElementId, Envelope, FlowsElement, Msg, RedPropertyType, Variant};
use crate::runtime::nodes::{BaseFlowNodeState, FlowNodeBehavior, StatusFill, StatusObject, StatusShape, with_uow};

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    account: String,
    #[serde(default)]
    operation: String,
    #[serde(default)]
    fields: serde_json::Map<String, Value>,
    /// The largest number of elements of a list: a number, or an empty text for no limit.
    #[serde(default)]
    limit: Value,
}

/// A field in the form: the type and the text of a `TypedInput`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    #[serde(rename = "type")]
    kind: RedPropertyType,
    value: String,
}

pub(super) enum Source {
    Constant(Value),
    /// Read for each message.
    Runtime(RedPropertyType, String),
}

pub(super) struct ConnectorNode {
    base: BaseFlowNodeState,
    manifest: Arc<Manifest>,
    /// The index of the Operation in the Manifest.
    operation: usize,
    account: ElementId,
    /// The fields with a value, by index in the Operation.
    inputs: Vec<(usize, Source)>,
    limit: Option<usize>,
}

/// What a node type without `#[flow_node]` needs: its name is known at runtime only.
macro_rules! flow_element {
    ($node:ident) => {
        impl std::fmt::Debug for $node {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($node)).field("id", &self.base.id).finish_non_exhaustive()
            }
        }

        impl FlowsElement for $node {
            fn id(&self) -> ElementId {
                self.base.id
            }

            fn name(&self) -> &str {
                &self.base.name
            }

            fn type_str(&self) -> &'static str {
                self.base.type_str
            }

            fn ordering(&self) -> usize {
                self.base.ordering
            }

            fn is_disabled(&self) -> bool {
                self.base.disabled
            }

            fn parent_element(&self) -> Option<ElementId> {
                self.base.flow.upgrade().map(|flow| flow.id())
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }

            fn get_path(&self) -> String {
                match self.base.flow.upgrade() {
                    Some(flow) => format!("{}/{}", flow.get_path(), self.id()),
                    None => self.id().to_string(),
                }
            }
        }

        impl ContextHolder for $node {
            fn context(&self) -> &Context {
                &self.base.context
            }
        }
    };
}
pub(super) use flow_element;

flow_element!(ConnectorNode);

/// The value of a field for the request, or `None` for no value.
pub(super) fn convert(field: &Field, value: Variant) -> crate::Result<Option<Value>> {
    let bad = |wanted: &str| Err(error(format!("field `{}`: the value must be {wanted}", field.name)));
    // JSON has no bytes: the Executor decodes the Base64 of a file.
    if field.base64 || field.kind == Kind::File {
        return match value {
            Variant::Null => Ok(None),
            Variant::Bytes(_) | Variant::String(_) => {
                let bytes = value.as_bytes().unwrap_or_default();
                Ok(Some(base64::engine::general_purpose::STANDARD.encode(bytes).into()))
            }
            _ => bad("a string or a buffer"),
        };
    }
    let value = serde_json::to_value(value)?;
    let value = match (field.kind, value) {
        (Kind::Json | Kind::File, value) => value,
        (_, Value::Null) => return Ok(None),
        (Kind::String, value @ Value::String(_)) => value,
        (Kind::String, value @ (Value::Number(_) | Value::Bool(_))) => value.to_string().into(),
        (Kind::String, _) => return bad("a string"),
        (Kind::Number, value @ Value::Number(_)) => value,
        (Kind::Number, Value::String(text)) => match serde_json::from_str(text.trim()) {
            Ok(value @ Value::Number(_)) => value,
            _ => return bad("a number"),
        },
        (Kind::Number, _) => return bad("a number"),
        (Kind::Boolean, value @ Value::Bool(_)) => value,
        (Kind::Boolean, Value::String(text)) if text == "true" || text == "false" => (text == "true").into(),
        (Kind::Boolean, _) => return bad("a boolean"),
    };
    if !field.options.is_empty() && !field.options.iter().any(|o| value == **o) {
        return bad(&format!("one of {}", field.options.join(", ")));
    }
    Ok(Some(value))
}

impl Input {
    /// Check the input at the deploy. `None` is an empty field.
    pub fn check(self, field: &Field) -> crate::Result<Option<Source>> {
        use RedPropertyType::*;
        let wrong = |e: &dyn std::fmt::Display| error(format!("field `{}`: {e}", field.name));
        if self.value.is_empty() {
            return Ok(None);
        }
        let constant = match self.kind {
            Str => Variant::String(self.value),
            Num => Variant::from(
                serde_json::from_str::<serde_json::Number>(&self.value).map(Value::from).map_err(|e| wrong(&e))?,
            ),
            Bool => Variant::Bool(self.value.parse::<bool>().map_err(|e| wrong(&e))?),
            Json => Variant::from(serde_json::from_str::<Value>(&self.value).map_err(|e| wrong(&e))?),
            #[cfg(feature = "jsonata")]
            Jsonata => {
                crate::runtime::jsonata::JsonataExpression::compile(&self.value).map_err(|e| wrong(&e))?;
                return Ok(Some(Source::Runtime(self.kind, self.value)));
            }
            Msg | Flow | Global | Env => return Ok(Some(Source::Runtime(self.kind, self.value))),
            kind => {
                return Err(PnexFlowError::NotSupported(format!("field `{}`: the type {kind:?}", field.name)).into());
            }
        };
        Ok(convert(field, constant)?.map(Source::Constant))
    }
}

fn parse_limit(limit: &Value, operation: &Operation) -> crate::Result<Option<usize>> {
    let text = match limit {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_owned(),
        value => value.to_string(),
    };
    if text.is_empty() {
        return Ok(None);
    }
    if operation.pagination.is_none() {
        return Err(error(format!("operation `{}` has no `limit`", operation.id)));
    }
    match text.parse() {
        Ok(limit) if limit > 0 => Ok(Some(limit)),
        _ => Err(error(format!("`limit` must be a number above 0, not `{text}`"))),
    }
}

impl ConnectorNode {
    pub fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let engine = flow.engine().ok_or(PnexFlowError::TaskCancelled)?;
        let manifest = super::manifest_of(&engine, base.type_str)?;
        let wrong = |e: anyhow::Error| error(format!("{} node {}: {e}", manifest.name, base.id));
        let Config { account, operation: id, mut fields, limit } = Config::deserialize(&config.rest)?;
        let index = manifest.operations.iter().position(|o| o.id == id);
        let index = index.ok_or_else(|| wrong(error(format!("unknown operation `{id}`"))))?;
        let operation = &manifest.operations[index];

        let account = find_account(&engine, &account, &manifest).map_err(wrong)?;

        let inputs = check_fields(&operation.fields, &mut fields).map_err(wrong)?;
        let limit = parse_limit(&limit, operation).map_err(wrong)?;
        Ok(Box::new(ConnectorNode { operation: index, account, inputs, limit, base, manifest }))
    }

    async fn values(&self, msg: &Msg) -> crate::Result<Vec<(&Field, Value)>> {
        let fields = &self.manifest.operations[self.operation].fields;
        let mut values = Vec::with_capacity(self.inputs.len());
        for (index, source) in &self.inputs {
            let field = &fields[*index];
            let value = match source {
                Source::Constant(value) => Some(value.clone()),
                // A property that the message does not have is an empty field.
                Source::Runtime(RedPropertyType::Msg, path) if msg.get_nav_stripped(path).is_none() => None,
                Source::Runtime(kind, text) => {
                    let value = evaluate_raw_node_property(text, *kind, Some(self), None, Some(msg)).await;
                    convert(field, value.map_err(|e| error(format!("field `{}`: {e:#}", field.name)))?)?
                }
            };
            match value {
                Some(value) => values.push((field, value)),
                None if field.required => return Err(error(format!("the field `{}` has no value", field.name))),
                None => {}
            }
        }
        Ok(values)
    }

    async fn status(&self, fill: StatusFill, text: String, stop: &CancellationToken) {
        let status =
            StatusObject { fill: Some(fill), shape: Some(StatusShape::Ring), text: Some(text), ..Default::default() };
        self.report_status(status, stop.clone()).await;
    }

    async fn execute(&self, msg: &Msg, stop: &CancellationToken) -> crate::Result<Variant> {
        let values = self.values(msg).await?;
        let engine = self.engine().ok_or(PnexFlowError::TaskCancelled)?;
        let node = engine.find_global_node_by_id(&self.account).ok_or_else(|| error("the Account is not here"))?;
        let account: &AccountNode = node.as_any().downcast_ref().ok_or_else(|| error("not an Account"))?;
        let on_wait = |seconds| -> futures_util::future::BoxFuture<'_, ()> {
            Box::pin(self.status(StatusFill::Yellow, format!("rate limit, wait {seconds} s"), stop))
        };
        let operation = &self.manifest.operations[self.operation];
        let result = Executor { account, operation, stop, on_wait: &on_wait }.run(&values, self.limit).await?;
        Ok(match (operation.response, &result) {
            (ResponseType::Binary, Value::String(text)) => {
                Variant::Bytes(base64::engine::general_purpose::STANDARD.decode(text)?)
            }
            _ => result.into(),
        })
    }
}

pub(super) fn find_account(engine: &Engine, id: &str, manifest: &Manifest) -> crate::Result<ElementId> {
    let is_account = |id: &ElementId| {
        let node = engine.find_global_node_by_id(id);
        let account = node.as_ref().and_then(|n| n.as_any().downcast_ref::<AccountNode>());
        account.is_some_and(|account| account.manifest.id == manifest.id)
    };
    id.parse().ok().filter(is_account).ok_or_else(|| error("no Account of this service"))
}

/// The values of the form for `fields`, by index. An unknown field and a missing one are errors.
pub(super) fn check_fields(
    fields: &[Field],
    values: &mut serde_json::Map<String, Value>,
) -> crate::Result<Vec<(usize, Source)>> {
    let mut inputs = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let source = match values.shift_remove(&field.name) {
            None => None,
            Some(input) => {
                Input::deserialize(input).map_err(|e| error(format!("field `{}`: {e}", field.name)))?.check(field)?
            }
        };
        match source {
            Some(source) => inputs.push((i, source)),
            None if field.required => return Err(error(format!("the field `{}` is required", field.name))),
            None => {}
        }
    }
    match values.keys().next() {
        Some(name) => Err(error(format!("unknown field `{name}`"))),
        None => Ok(inputs),
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for ConnectorNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let stop = stop_token.child_token();
            with_uow(self.as_ref(), stop.clone(), |node, msg| async move {
                // A copy: the request must not hold the lock of the message.
                let copy = msg.read().await.clone();
                match node.execute(&copy, &stop).await {
                    Ok(payload) => {
                        node.report_status(StatusObject::default(), stop.clone()).await;
                        msg.write().await.set("payload".into(), payload);
                        node.fan_out_one(Envelope { port: 0, msg }, stop).await
                    }
                    Err(e) => {
                        node.status(StatusFill::Red, e.to_string().chars().take(60).collect(), &stop).await;
                        Err(e)
                    }
                }
            })
            .await;
        }
    }
}
