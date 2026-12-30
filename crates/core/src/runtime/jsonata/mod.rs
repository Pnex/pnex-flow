//! JSONata expression evaluation.
//!
//! Node-RED evaluates JSONata with the reference `jsonata-js` library; PNeX Flow uses the
//! pure-Rust `jsonata-core` engine instead, which keeps the runtime free of a JavaScript
//! dependency (see the design philosophy in `CLAUDE.md`). Behaviour we support has to match
//! Node-RED; helper functions this engine does not provide (for example `$moment`) fail with
//! an error instead of being silently replaced by a plausible value.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use jsonata_core::ast::{AstNode, Stage};
use jsonata_core::evaluator::{Context as JsonataContext, Evaluator, EvaluatorError, EvaluatorOptions};
use jsonata_core::parser;
use jsonata_core::value::JValue;
use regex::Regex;
use serde::Deserialize;

use crate::runtime::context::Context as RedContext;
use crate::runtime::engine::Engine;
use crate::runtime::flow::Flow;
use crate::runtime::model::*;
use crate::runtime::nodes::FlowNodeBehavior;
use crate::runtime::red_env::RedEnvs;
use crate::utils::async_util::SyncWaitableFuture;
use crate::*;

#[derive(Debug)]
struct Parsed {
    ast: AstNode,
    /// The expression reads the legacy `msg.` root.
    legacy_msg: bool,
    /// The only properties of the root that the expression can read. `None`: it can read all of them.
    root_names: Option<HashSet<String>>,
}

/// A parsed expression, or the syntax error it failed with.
type ParsedExpression = Result<Arc<Parsed>, String>;

/// The parsed form of every expression evaluated so far. Parsing is the expensive phase and
/// `AstNode` is `Send + Sync`, unlike `Evaluator`/`JValue` (both `Rc`-based and `!Send`),
/// which therefore have to be created per evaluation.
static PARSED_EXPRESSIONS: OnceLock<Mutex<HashMap<String, ParsedExpression>>> = OnceLock::new();

/// Node-RED still accepts expressions written against the legacy `msg.` root; those are
/// evaluated against `{msg: msg}` instead of the message itself.
static LEGACY_MSG_RE: OnceLock<Regex> = OnceLock::new();

/// Parse `source`, memoizing both successes and syntax errors.
fn parse_expression(source: &str) -> crate::Result<Arc<Parsed>> {
    let cache = PARSED_EXPRESSIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(cached) = cache.get(source) {
        return match cached {
            Ok(parsed) => Ok(parsed.clone()),
            Err(msg) => Err(PnexFlowError::InvalidOperation(msg.clone()).into()),
        };
    }

    let parsed = parser::parse(source)
        .map(|ast| Arc::new(Parsed::new(ast, source)))
        .map_err(|e| format!("Invalid JSONata expression: {e}"));
    let result = match &parsed {
        Ok(parsed) => Ok(parsed.clone()),
        Err(msg) => Err(PnexFlowError::InvalidOperation(msg.clone()).into()),
    };
    cache.insert(source.to_owned(), parsed);
    result
}

/// The Upstream test, and the parsed expression must read the name `msg`: the word can also be in a
/// text or be a variable (node-red#4532).
fn uses_legacy_msg(ast: &AstNode, source: &str) -> bool {
    LEGACY_MSG_RE
        .get_or_init(|| Regex::new(r#"(^|[^a-zA-Z0-9_'".])msg([^a-zA-Z0-9_'"]|$)"#).expect("valid regex"))
        .is_match(source)
        // The debug form escapes the quotes of a text, so only a `Name` node gives this.
        && format!("{ast:?}").contains(r#"Name("msg")"#)
}

impl Parsed {
    fn new(ast: AstNode, source: &str) -> Self {
        let mut names = HashSet::new();
        let legacy_msg = uses_legacy_msg(&ast, source);
        let known = !legacy_msg && collect_names(&ast, &mut names);
        Self { ast, legacy_msg, root_names: known.then_some(names) }
    }
}

/// Collects each name that `node` can read from the root. `false`: the node can read the root as a
/// whole (`$`, `$$`, `*`, a function that takes the context by default), or we do not know.
fn collect_names(node: &AstNode, names: &mut HashSet<String>) -> bool {
    let mut all =
        |mut nodes: &mut dyn Iterator<Item = &AstNode>| Iterator::all(&mut nodes, |node| collect_names(node, names));
    match node {
        AstNode::Number(_) | AstNode::Boolean(_) | AstNode::Null | AstNode::Undefined | AstNode::KeepArray => true,
        AstNode::Regex { .. } => true,
        // A text is a name when it is a step of a path.
        AstNode::Name(name) | AstNode::String(name) => {
            names.insert(name.clone());
            true
        }
        AstNode::Variable(name) => !name.is_empty() && name != "$",
        AstNode::Path { steps } => steps.iter().all(|step| {
            collect_names(&step.node, names)
                && step.stages.iter().all(|stage| match stage {
                    Stage::Filter(filter) => collect_names(filter, names),
                    Stage::KeepArray | Stage::Index(_) => true,
                })
        }),
        AstNode::Binary { lhs, rhs, .. } => all(&mut [&**lhs, &**rhs].into_iter()),
        AstNode::Unary { operand, .. } => collect_names(operand, names),
        AstNode::Array(items) | AstNode::ArrayGroup(items) | AstNode::Block(items) => all(&mut items.iter()),
        AstNode::Object(pairs) => all(&mut pairs.iter().flat_map(|(key, value)| [key, value])),
        AstNode::Conditional { condition, then_branch, else_branch } => {
            all(&mut [&**condition, &**then_branch].into_iter().chain(else_branch.as_deref()))
        }
        AstNode::Predicate(inner) | AstNode::FunctionApplication(inner) => collect_names(inner, names),
        AstNode::Lambda { body, .. } => collect_names(body, names),
        AstNode::Function { name, args, .. } => {
            let safe = match name.as_str() {
                "sum" | "count" | "max" | "min" | "average" | "join" | "map" | "filter" | "reduce" | "append"
                | "exists" | "merge" | "reverse" | "type" | "distinct" | "now" | "millis" | "flowContext"
                | "globalContext" | "env" | "clone" => true,
                // Without argument, these take the context.
                "string" | "number" | "boolean" | "not" | "length" | "lowercase" | "uppercase" | "trim" | "abs"
                | "floor" | "ceil" | "round" | "sqrt" | "keys" => !args.is_empty(),
                _ => false,
            };
            safe && all(&mut args.iter())
        }
        _ => false,
    }
}

/// An expression compiled at deploy time, the way `RED.util.prepareJSONataExpression` compiles
/// one when a node is constructed. It is no more than the source text: the parsed AST is shared
/// through [`PARSED_EXPRESSIONS`], so evaluating from many nodes costs one cache lookup.
#[derive(Debug, Clone)]
pub struct JsonataExpression {
    source: String,
}

impl JsonataExpression {
    /// Compile `source`, reporting a syntax error the way Node-RED does at deploy time.
    pub fn compile(source: &str) -> crate::Result<Self> {
        parse_expression(source)?;
        Ok(Self { source: source.to_owned() })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Evaluate the expression against `msg` with the Node-RED specific helpers of `host`.
    ///
    /// Returns `Ok(None)` for JSONata's `undefined` (an unmatched path, or a context variable
    /// that does not exist), because plain `Variant` has no undefined counterpart.
    pub fn evaluate(&self, msg: Option<&Msg>, host: &JsonataHost) -> crate::Result<Option<Variant>> {
        self.evaluate_variant(msg.map(Msg::as_variant), host)
    }

    /// Evaluate against an arbitrary JSON root, including a sort node's scalar array element.
    pub fn evaluate_variant(&self, value: Option<&Variant>, host: &JsonataHost) -> crate::Result<Option<Variant>> {
        // A direct variable reference preserves the runtime value's type, including binary
        // accumulators in join/reduce. JSON conversion would turn a Buffer into an array.
        if let Some(name) = self.source.trim().strip_prefix('$')
            && let Some((_, value)) = host.bindings.iter().rev().find(|(binding, _)| binding == name)
        {
            return Ok(Some(value.clone()));
        }
        let parsed = parse_expression(&self.source)?;
        let root = match (value, &parsed.root_names) {
            // The other properties of a large message cost their conversion for nothing.
            (Some(Variant::Object(map)), Some(names)) => {
                object_to_jvalue(map.iter().filter(|(k, _)| names.contains(*k)))?
            }
            (Some(value), _) => variant_to_jvalue(value)?,
            (None, _) => JValue::object(Default::default()),
        };
        let data =
            if parsed.legacy_msg { JValue::object([("msg".to_owned(), root)].into_iter().collect()) } else { root };
        let mut evaluator = host.build_evaluator()?;
        let result = evaluator.evaluate(&parsed.ast, &data).map_err(jsonata_error)?;
        jvalue_to_variant(&result)
    }
}

/// The Node-RED specific bindings a JSONata expression can reach: `$flowContext`,
/// `$globalContext`, `$env` and `$clone`, plus the per-message variables `$I`/`$N` that the
/// switch node assigns. Everything is captured as owned handles so the host functions can be
/// `'static`.
#[derive(Debug, Clone, Default)]
pub struct JsonataHost {
    flow_context: Option<RedContext>,
    global_context: Option<RedContext>,
    node_envs: Option<RedEnvs>,
    group_envs: Option<RedEnvs>,
    flow_envs: Option<RedEnvs>,
    engine: Option<Engine>,
    bindings: Vec<(String, Variant)>,
}

impl JsonataHost {
    /// Collect the host state reachable from the node evaluating the expression.
    pub fn new(flow: Option<&Flow>, node: Option<&dyn FlowNodeBehavior>) -> Self {
        let flow = flow.cloned().or_else(|| node.and_then(|n| n.flow()));
        let engine = flow.as_ref().and_then(|f| f.engine()).or_else(|| node.and_then(|n| n.engine()));
        Self {
            flow_context: flow.as_ref().map(|f| f.context().clone()),
            global_context: engine.as_ref().map(|e| e.context().clone()),
            node_envs: node.map(|n| n.envs().clone()),
            group_envs: node.and_then(|n| n.group()).map(|g| g.get_envs()),
            flow_envs: flow.as_ref().map(|f| f.get_envs().clone()),
            engine,
            bindings: Vec::new(),
        }
    }

    /// Bind an expression variable, e.g. `$I`/`$N` for the switch node.
    pub fn bind(&mut self, name: &str, value: Variant) {
        self.bindings.push((name.to_owned(), value));
    }

    /// Resolve `$env(name)` the way Node-RED's `getSetting` does: node, then group, then flow,
    /// then engine scope.
    fn env(&self, name: &str) -> Option<Variant> {
        [&self.node_envs, &self.group_envs, &self.flow_envs]
            .into_iter()
            .flatten()
            .find_map(|envs| envs.evalute_env(name))
            .or_else(|| self.engine.as_ref().and_then(|e| e.get_env(name)))
    }

    fn build_evaluator(&self) -> crate::Result<Evaluator> {
        let mut jsonata_ctx = JsonataContext::new();
        for (name, value) in self.bindings.iter() {
            jsonata_ctx.bind(name.clone(), variant_to_jvalue(value)?);
        }
        let mut evaluator = Evaluator::with_options(jsonata_ctx, EvaluatorOptions::default());

        if let Some(red_ctx) = self.flow_context.clone() {
            evaluator
                .register_fn("flowContext", move |args: &[JValue]| context_lookup(&red_ctx, args))
                .map_err(jsonata_error)?;
        }

        if let Some(red_ctx) = self.global_context.clone() {
            evaluator
                .register_fn("globalContext", move |args: &[JValue]| context_lookup(&red_ctx, args))
                .map_err(jsonata_error)?;
        }

        let host = self.clone();
        evaluator
            .register_fn("env", move |args: &[JValue]| {
                let name = args.first().and_then(JValue::as_str).unwrap_or_default();
                // Node-RED returns "" for an unknown environment variable.
                match host.env(name) {
                    Some(value) => variant_to_jvalue(&value),
                    None => Ok(JValue::from("")),
                }
            })
            .map_err(jsonata_error)?;

        // `$clone` fills the same role as Node-RED's `registerFunction('clone', cloneMessage)`:
        // it hands out a value that no longer shares any structure with the message.
        evaluator
            .register_fn("clone", |args: &[JValue]| {
                let value = args.first().cloned().unwrap_or(JValue::Undefined);
                Ok(JValue::from(serde_json::Value::from(&value)))
            })
            .map_err(jsonata_error)?;

        Ok(evaluator)
    }
}

/// `$flowContext(key)` / `$globalContext(key)` with Node-RED's optional store name.
fn context_lookup(red_ctx: &RedContext, args: &[JValue]) -> Result<JValue, EvaluatorError> {
    let key = args.first().and_then(JValue::as_str).unwrap_or_default().to_owned();
    let store = args.get(1).and_then(JValue::as_str).map(str::to_owned);
    let red_ctx = red_ctx.clone();
    let value = block_on_context(async move { red_ctx.get_one(store.as_deref(), &key, &[]).await });
    match value {
        Some(value) => variant_to_jvalue(&value),
        // Node-RED resolves a missing context variable to undefined.
        None => Ok(JValue::Undefined),
    }
}

/// Run a context-store read from inside a synchronous host function. The `context.*` bridge of
/// the JS `function` node uses the same sanctioned escape hatch.
fn block_on_context<F>(future: F) -> Option<Variant>
where
    F: std::future::Future<Output = Option<Variant>> + Send + 'static,
{
    let handle = match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle,
        Err(_) => {
            log::error!("JSONata context access requires a Tokio runtime");
            return None;
        }
    };

    if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread {
        log::error!("JSONata context access requires a multi-threaded Tokio runtime");
        return None;
    }

    future.wait()
}

/// A value as JSONata sees it. A Buffer is the object `{type: "Buffer", data}` that
/// `JSON.stringify` gives, so it comes back from the result as a Buffer (upstream leaves it untouched).
fn variant_to_jvalue(value: &Variant) -> Result<JValue, EvaluatorError> {
    Ok(match value {
        Variant::String(text) => JValue::from(text.as_str()),
        Variant::Number(number) => JValue::Number(number.as_f64().unwrap_or_default()),
        Variant::Array(items) => JValue::Array(Rc::new(items.iter().map(variant_to_jvalue).collect::<Result<_, _>>()?)),
        Variant::Object(map) => object_to_jvalue(map.iter())?,
        Variant::Bytes(bytes) => {
            let data = bytes.iter().map(|byte| JValue::Number((*byte).into())).collect();
            let fields = [("type".to_owned(), JValue::from("Buffer")), ("data".to_owned(), JValue::array(data))];
            JValue::object(fields.into_iter().collect())
        }
        other => serde_json::to_value(other)
            .map(JValue::from)
            .map_err(|e| EvaluatorError::EvaluationError(format!("Cannot convert value for JSONata: {e}")))?,
    })
}

fn object_to_jvalue<'a>(fields: impl Iterator<Item = (&'a String, &'a Variant)>) -> Result<JValue, EvaluatorError> {
    let fields = fields.map(|(key, value)| Ok((key.clone(), variant_to_jvalue(value)?)));
    Ok(JValue::object(fields.collect::<Result<_, EvaluatorError>>()?))
}

/// Convert a JSONata result back into a `Variant`; `Ok(None)` is JSONata `undefined`.
fn jvalue_to_variant(value: &JValue) -> crate::Result<Option<Variant>> {
    match value {
        JValue::Undefined => Ok(None),
        JValue::Regex { pattern, .. } => Ok(Some(match Regex::new(pattern) {
            Ok(re) => Variant::Regexp(re),
            Err(_) => Variant::String(pattern.to_string()),
        })),
        _ => {
            let json = json_value_of(value);
            Ok(Some(Variant::deserialize(&json)?))
        }
    }
}

fn json_value_of(value: &JValue) -> serde_json::Value {
    use serde_json::Value as Json;

    match value {
        JValue::Undefined | JValue::Null => Json::Null,
        JValue::Bool(value) => Json::Bool(*value),
        JValue::Number(value) => Json::Number(json_number(*value)),
        JValue::String(value) => Json::String(value.to_string()),
        JValue::Array(items) => Json::Array(items.iter().map(json_value_of).collect()),
        JValue::Object(map) => Json::Object(map.iter().map(|(k, v)| (k.clone(), json_value_of(v))).collect()),
        JValue::Regex { pattern, .. } => Json::String(pattern.to_string()),
        JValue::Lambda(_) | JValue::Builtin { .. } => Json::Null,
    }
}

/// JavaScript has a single number type and `jsonata-js` results that happen to be whole numbers
/// serialize as integers, so keep `12` from turning into `12.0` on the way out.
fn json_number(value: f64) -> serde_json::Number {
    if value.is_finite() && value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        serde_json::Number::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).unwrap_or_else(|| serde_json::Number::from(0))
    }
}

fn jsonata_error(err: EvaluatorError) -> anyhow::Error {
    PnexFlowError::InvalidOperation(format!("JSONata: {err}")).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg_with_payload(payload: serde_json::Value) -> Msg {
        Msg::deserialize(&json!({ "payload": payload })).unwrap()
    }

    #[test]
    fn evaluates_simple_expressions() {
        let expr = JsonataExpression::compile("$length(payload)").unwrap();
        let msg = msg_with_payload(json!("Hello World!"));
        let host = JsonataHost::default();
        assert_eq!(expr.evaluate(Some(&msg), &host).unwrap(), Some(Variant::from(12)));
    }

    #[test]
    fn expression_object_construction() {
        let expr = JsonataExpression::compile(r#"{"total": a + b}"#).unwrap();
        let msg = Msg::deserialize(&json!({"a": 1, "b": 2})).unwrap();
        let host = JsonataHost::default();
        let result = expr.evaluate(Some(&msg), &host).unwrap().unwrap();
        assert_eq!(result.as_object().unwrap().get("total"), Some(&Variant::from(3)));
    }

    #[test]
    fn legacy_msg_root_is_wrapped() {
        let expr = JsonataExpression::compile("msg.payload").unwrap();
        let msg = msg_with_payload(json!("hi"));
        let host = JsonataHost::default();
        assert_eq!(expr.evaluate(Some(&msg), &host).unwrap(), Some(Variant::from("hi")));
    }

    /// node-red#4532: the word `msg` in a text or as a variable is not the legacy root.
    #[test]
    fn msg_in_a_text_is_not_the_legacy_root() {
        let msg = msg_with_payload(json!("hi"));
        for source in ["payload & ' msg '", "payload & \" Name(\\\"msg\\\")\"", "($msg := payload; $msg & ' msg ')"] {
            let expr = JsonataExpression::compile(source).unwrap();
            let result = expr.evaluate(Some(&msg), &JsonataHost::default()).unwrap().unwrap();
            assert!(result.as_str().is_some_and(|text| text.starts_with("hi")), "{source}: {result:?}");
        }
    }

    /// An expression that reads some names only gets the same result from the reduced root.
    #[test]
    fn reduced_root_gives_the_same_result() {
        let msg = Variant::from(json!({
            "payload": {"a": [1, 2, {"b": "x"}], "n": 2.5, "s": "text"}, "topic": "payload", "a": 7, "other": {"z": 1}
        }));
        let cases = [
            ("payload.n + a", true),
            ("payload.a[1]", true),
            ("payload.a[$ > 1]", false),
            ("other.\"z\"", true),
            ("\"other\"", true),
            ("$string(missing)", true),
            ("$length(missing)", true),
            ("$keys(missing)", true),
            ("$string()", false),
            ("$keys($)", false),
            ("$$.other", false),
            ("*", false),
            ("**.z", false),
            ("$lookup(\"other\")", false),
            ("$contains(\"x\")", false),
            ("$map([1, 2], function($v) { $v + a })", true),
            ("($x := other; $x.z)", true),
            ("payload.a.{\"k\": b, \"t\": %.s}", false),
            ("{\"k\": topic & payload.s, \"u\": a ? other : 1}", true),
            ("$exists(other) and a in [7]", true),
        ];
        let host = JsonataHost::default();
        for (source, reduced) in cases {
            let parsed = match parse_expression(source) {
                Ok(parsed) => parsed,
                Err(e) => panic!("{source}: {e}"),
            };
            assert_eq!(parsed.root_names.is_some(), reduced, "{source}");
            let full = host.build_evaluator().unwrap().evaluate(&parsed.ast, &variant_to_jvalue(&msg).unwrap());
            let full = full.map_err(|e| e.to_string()).map(|value| jvalue_to_variant(&value).unwrap());
            let short = JsonataExpression::compile(source).unwrap().evaluate_variant(Some(&msg), &host);
            match (full, short) {
                (Ok(full), Ok(short)) => assert_eq!(full, short, "{source}"),
                (Err(_), Err(_)) => {}
                (full, short) => panic!("{source}: {full:?} {short:?}"),
            }
        }
    }

    #[test]
    fn undefined_result_is_none() {
        let expr = JsonataExpression::compile("no_such_property").unwrap();
        let msg = msg_with_payload(json!("hi"));
        let host = JsonataHost::default();
        assert_eq!(expr.evaluate(Some(&msg), &host).unwrap(), None);
    }

    #[test]
    fn syntax_errors_are_reported() {
        assert!(JsonataExpression::compile("$length(").is_err());
    }

    #[test]
    fn unsupported_helper_fails_loudly() {
        let expr = JsonataExpression::compile("$moment()").unwrap();
        let msg = msg_with_payload(json!("hi"));
        let host = JsonataHost::default();
        assert!(expr.evaluate(Some(&msg), &host).is_err());
    }
}
