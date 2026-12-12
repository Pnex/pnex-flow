// Licensed under the Apache License, Version 2.0
// Copyright EdgeLink contributors
// Based on Node-RED 80-template.js

use async_trait::async_trait;
use pnex_flow_macro::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[cfg(feature = "nodes_yaml")]
use serde_yaml_ng;

use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;

/// Output format for the Template node
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TemplateOutputType {
    #[serde(alias = "str")]
    Str,
    #[serde(alias = "json")]
    Json,
    #[serde(alias = "yaml")]
    Yaml,
}

/// Template syntax type for the Template node
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TemplateSyntaxType {
    #[serde(alias = "mustache")]
    Mustache,
    #[serde(alias = "plain")]
    Plain,
}

fn default_field() -> String {
    "payload".to_string()
}

fn default_field_type() -> String {
    "msg".to_string()
}

fn default_output() -> TemplateOutputType {
    TemplateOutputType::Str
}

fn default_syntax() -> TemplateSyntaxType {
    TemplateSyntaxType::Mustache
}

/// Configuration for the Template node
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateNodeConfig {
    /// Template string (mustache syntax)
    #[serde(default)]
    pub template: String,

    /// Property to store the result
    #[serde(default = "default_field")]
    pub field: String,

    /// Type of field (msg, flow, global)
    #[serde(default = "default_field_type", rename = "fieldType")]
    pub field_type: String,

    /// Output format (str, json, yaml)
    #[serde(default = "default_output")]
    pub output: TemplateOutputType,

    /// Template syntax (mustache, plain)
    #[serde(default = "default_syntax")]
    pub syntax: TemplateSyntaxType,
}

impl Default for TemplateNodeConfig {
    fn default() -> Self {
        Self {
            template: String::new(),
            field: default_field(),
            field_type: default_field_type(),
            output: default_output(),
            syntax: default_syntax(),
        }
    }
}

/// Template node for rendering mustache templates
#[derive(Debug)]
#[flow_node("template", red_name = "template")]
pub struct TemplateNode {
    base: BaseFlowNodeState,
    config: TemplateNodeConfig,
}

impl TemplateNode {
    pub fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let config = TemplateNodeConfig::deserialize(&config.rest)?;
        Ok(Box::new(TemplateNode { base: base_node, config }))
    }

    /// The names of the tags of a template that read the env or a context (upstream
    /// `extractTokens` with `parseEnv` and `parseContext`).
    fn context_tokens(template: &str) -> Vec<String> {
        static TAG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\{\{\{?\s*[#^/&]?\s*((?:env|flow|global)[^\s}]*)\s*\}?\}\}").expect("regex")
        });
        let mut names: Vec<String> = TAG.captures_iter(template).map(|c| c[1].to_owned()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// The value of a token: an env variable of the node, or a flow or global context value.
    async fn resolve_token(&self, name: &str) -> crate::Result<Option<Variant>> {
        static CONTEXT: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"^(flow|global)(\[(\w+)\])?\.(.+)").expect("regex"));
        if let Some(env_name) = name.strip_prefix("env.") {
            return Ok(Some(self.base.envs.evalute_env(env_name).unwrap_or_else(|| Variant::String(String::new()))));
        }
        let Some(caps) = CONTEXT.captures(name) else {
            return Ok(None);
        };
        let context = match &caps[1] {
            "flow" => self.flow().map(|f| f.context().clone()),
            _ => self.engine().map(|e| e.context().clone()),
        };
        let Some(context) = context else {
            return Ok(None);
        };
        context.get_value(&caps[4], caps.get(3).map(|m| m.as_str()), &[]).await
    }

    /// `mustache.render(template, new NodeContext(msg, ...))`: the message first, then the
    /// resolved env and context tokens.
    async fn render(&self, template: &str, msg: &Msg) -> crate::Result<String> {
        let mut data = serde_json::to_value(msg)?;
        // `escapeStrings` of the JSON output: the strings of the message stay valid in a JSON string.
        if self.config.output == TemplateOutputType::Json {
            escape_strings(&mut data);
        }
        for name in Self::context_tokens(template) {
            let path: Vec<&str> = name.split('.').collect();
            if lookup(&data, &path).is_some() {
                continue;
            }
            if let Some(value) = self.resolve_token(&name).await? {
                insert(&mut data, &path, serde_json::to_value(&value)?);
            }
        }
        crate::text::mustache::render(template, data).map_err(|e| crate::PnexFlowError::InvalidOperation(e).into())
    }

    /// Upstream `output`: parse the text of the JSON and YAML outputs.
    fn convert_output(&self, rendered: Variant) -> crate::Result<Variant> {
        let text = || rendered.as_str().map(str::to_owned).unwrap_or_default();
        match self.config.output {
            TemplateOutputType::Json => {
                let json_value: serde_json::Value =
                    serde_json::from_str(&text()).map_err(|e| crate::PnexFlowError::InvalidOperation(e.to_string()))?;
                Ok(Variant::from(json_value))
            }
            TemplateOutputType::Yaml => {
                #[cfg(feature = "nodes_yaml")]
                {
                    let yaml_value: serde_json::Value = serde_yaml_ng::from_str(&text())
                        .map_err(|e| crate::PnexFlowError::InvalidOperation(e.to_string()))?;
                    Ok(Variant::from(yaml_value))
                }
                #[cfg(not(feature = "nodes_yaml"))]
                {
                    Err(crate::PnexFlowError::NotSupported(
                        "the YAML output of the template node needs the `nodes_yaml` feature".to_owned(),
                    )
                    .into())
                }
            }
            TemplateOutputType::Str => Ok(rendered),
        }
    }

    async fn handle(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        let guard = msg.read().await;
        // `msg.template` is the template when the node has none.
        let template = match guard.get("template") {
            Some(from_msg) if self.config.template.is_empty() => from_msg.clone(),
            _ => Variant::String(self.config.template.clone()),
        };
        let value = match self.config.syntax {
            TemplateSyntaxType::Mustache => {
                let Some(text) = template.as_str() else {
                    return Err(crate::PnexFlowError::InvalidOperation(format!(
                        "Invalid template! Template should be a \"string\" but \"{}\" was given as the first argument for mustache#render(template, view, partials)",
                        js_type_name(&template)
                    ))
                    .into());
                };
                Variant::String(self.render(text, &guard).await?)
            }
            TemplateSyntaxType::Plain => template,
        };
        drop(guard);
        let value = self.convert_output(value)?;

        match self.config.field_type.as_str() {
            "flow" | "global" => {
                let context = match self.config.field_type.as_str() {
                    "flow" => self.flow().map(|f| f.context().clone()),
                    _ => self.engine().map(|e| e.context().clone()),
                };
                if let Some(context) = context {
                    let key = crate::runtime::context::evaluate_key(&self.config.field)?;
                    context.set_value(key.key, Some(value), key.store, &[]).await?;
                }
            }
            _ => msg.write().await.set_nav(&self.config.field, value, true)?,
        }
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }
}

/// The `typeof` of mustache.js `typeStr`: `array` for an array, `null` for null.
fn js_type_name(value: &Variant) -> &'static str {
    match value {
        Variant::Null => "null",
        Variant::Array(_) => "array",
        Variant::Bool(_) => "boolean",
        Variant::Number(_) => "number",
        Variant::String(_) => "string",
        _ => "object",
    }
}

/// The escapes of `NodeContext.lookup` for the JSON output.
fn escape_strings(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            *text = text
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\t', "\\t")
                .replace('\r', "\\r")
                .replace('\u{c}', "\\f")
                .replace('\u{8}', "\\b");
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(escape_strings),
        serde_json::Value::Object(map) => map.values_mut().for_each(escape_strings),
        _ => {}
    }
}

fn lookup<'a>(data: &'a serde_json::Value, path: &[&str]) -> Option<&'a serde_json::Value> {
    path.iter().try_fold(data, |value, key| value.get(key))
}

/// Put a token value at the path of its name, where the message has no value.
fn insert(data: &mut serde_json::Value, path: &[&str], value: serde_json::Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut target = data;
    for key in parents {
        let Some(map) = target.as_object_mut() else {
            return;
        };
        let entry = map.entry(key.to_string()).or_insert_with(|| serde_json::json!({}));
        if entry.is_null() {
            *entry = serde_json::json!({});
        }
        target = entry;
    }
    if let Some(map) = target.as_object_mut() {
        map.insert(last.to_string(), value);
    }
}

#[async_trait]
impl FlowNodeBehavior for TemplateNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let cancel = stop_token.clone();
            with_uow(self.as_ref(), cancel.child_token(), |node, msg| async move {
                node.handle(msg, cancel.child_token()).await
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
    fn test_template_node_config_defaults() {
        let config = TemplateNodeConfig::default();
        assert_eq!(config.field, "payload");
        assert_eq!(config.field_type, "msg");
        assert_eq!(config.output, TemplateOutputType::Str);
        assert_eq!(config.syntax, TemplateSyntaxType::Mustache);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_template_node_basic_rendering() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "template", "z": "100", "wires": [["2"]],
             "template": "Hello {{payload}}!", "field": "payload", "output": "str"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"payload": "World", "topic": "greeting"}],
        ]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        let msg = &msgs[0];
        assert_eq!(msg["payload"], "Hello World!".into());
        assert_eq!(msg["topic"], "greeting".into());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_template_node_json_output() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "template", "z": "100", "wires": [["2"]],
             "template": "{\"greeting\": \"Hello {{name}}\", \"value\": {{count}}}",
             "field": "result", "output": "json"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"name": "PNeX Flow", "count": 42}],
        ]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        let msg = &msgs[0];

        // Check the result field contains parsed JSON
        if let Some(result) = msg.get("result") {
            if let Variant::Object(obj) = result {
                assert_eq!(obj.get("greeting"), Some(&Variant::String("Hello PNeX Flow".to_string())));
                assert_eq!(obj.get("value"), Some(&Variant::Number(serde_json::Number::from(42))));
            } else {
                panic!("Expected result to be an object variant");
            }
        } else {
            panic!("Expected result field in message");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_template_node_yaml_output() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "template", "z": "100", "wires": [["2"]],
             "template": "greeting: Hello {{name}}\nstatus: {{status}}",
             "field": "config", "output": "yaml"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"name": "PNeX Flow", "status": "active"}],
        ]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        let msg = &msgs[0];

        // Check the config field contains parsed YAML
        if let Some(config) = msg.get("config") {
            if let Variant::Object(obj) = config {
                assert_eq!(obj.get("greeting"), Some(&Variant::String("Hello PNeX Flow".to_string())));
                assert_eq!(obj.get("status"), Some(&Variant::String("active".to_string())));
            } else {
                panic!("Expected config to be an object variant");
            }
        } else {
            panic!("Expected config field in message");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_template_node_from_message_template() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "template", "z": "100", "wires": [["2"]],
             "template": "", "field": "payload", "output": "str"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"payload": "World", "template": "Greetings {{payload}}!"}],
        ]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        let msg = &msgs[0];
        assert_eq!(msg["payload"], "Greetings World!".into());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_template_node_plain_syntax() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "template", "z": "100", "wires": [["2"]],
             "template": "payload={{payload}}", "field": "payload", "syntax": "plain"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"payload": "foo", "topic": "bar"}],
        ]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        let msg = &msgs[0];
        assert_eq!(msg["payload"], "payload={{payload}}".into()); // Should not process template in plain mode
        assert_eq!(msg["topic"], "bar".into());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_template_node_nested_field() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "template", "z": "100", "wires": [["2"]],
             "template": "nested={{payload.value}}", "field": "result.nested.value"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"payload": {"value": "test"}}],
        ]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        let msg = &msgs[0];

        // Check nested field was created
        if let Some(result) = msg.get("result") {
            if let Variant::Object(result_obj) = result {
                if let Some(nested) = result_obj.get("nested") {
                    if let Variant::Object(nested_obj) = nested {
                        assert_eq!(nested_obj.get("value"), Some(&Variant::String("nested=test".to_string())));
                    } else {
                        panic!("Expected nested to be an object");
                    }
                } else {
                    panic!("Expected nested field in result");
                }
            } else {
                panic!("Expected result to be an object");
            }
        } else {
            panic!("Expected result field in message");
        }
    }
}
