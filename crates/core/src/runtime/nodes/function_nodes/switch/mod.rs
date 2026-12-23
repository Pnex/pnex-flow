use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use runtime::eval;
use serde::{self, Deserialize};
use serde_with::rust::deserialize_ignore_any;
use tokio::sync::RwLock;

use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use crate::text::js;
use pnex_flow_macro::*;

#[cfg(test)]
mod tests;

#[flow_node("switch", red_name = "switch")]
#[derive(Debug)]
struct SwitchNode {
    base: BaseFlowNodeState,
    config: SwitchNodeConfig,
    /// `None` is `undefined`.
    prev_value: RwLock<Option<Variant>>,
    max_pending: usize,
}

#[derive(Debug, Default)]
struct SequenceGroup {
    count: Option<usize>,
    messages: Vec<MsgHandle>,
}

#[derive(Default)]
struct SequenceState {
    groups: HashMap<String, SequenceGroup>,
    outputs: HashMap<String, Vec<SmallVec<[Envelope; 4]>>>,
    pending_count: usize,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize)]
enum SwitchRuleOperator {
    #[serde(rename = "eq")]
    Equal,

    #[serde(rename = "neq")]
    NotEqual,

    #[serde(rename = "lt")]
    LessThan,

    #[serde(rename = "lte")]
    LessThanEqual,

    #[serde(rename = "gt")]
    GreatThan,

    #[serde(rename = "gte")]
    GreatThanEqual,

    #[serde(rename = "btwn")]
    Between,

    #[serde(rename = "cont")]
    Contains,

    #[serde(rename = "regex")]
    Regex,

    #[serde(rename = "true")]
    IsTrue,

    #[serde(rename = "false")]
    IsFalse,

    #[serde(rename = "null")]
    IsNull,

    #[serde(rename = "nnull")]
    IsNotNull,

    #[serde(rename = "empty")]
    IsEmpty,

    #[serde(rename = "nempty")]
    IsNotEmpty,

    #[serde(rename = "istype")]
    IsType,

    #[serde(rename = "head")]
    Head,

    #[serde(rename = "tail")]
    Tail,

    #[serde(rename = "index")]
    Index,

    #[serde(rename = "hask")]
    HasKey,

    #[serde(rename = "jsonata_exp")]
    JsonataExp,

    #[serde(rename = "else")]
    Else,

    #[serde(deserialize_with = "deserialize_ignore_any")]
    Undefined,
}

fn deserialize_switch_rule_operator<'de, D>(deserializer: D) -> Result<SwitchRuleOperator, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct OperatorVisitor;

    impl<'de> serde::de::Visitor<'de> for OperatorVisitor {
        type Value = SwitchRuleOperator;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a string or boolean operator")
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
            match value {
                "eq" => Ok(SwitchRuleOperator::Equal),
                "neq" => Ok(SwitchRuleOperator::NotEqual),
                "lt" => Ok(SwitchRuleOperator::LessThan),
                "lte" => Ok(SwitchRuleOperator::LessThanEqual),
                "gt" => Ok(SwitchRuleOperator::GreatThan),
                "gte" => Ok(SwitchRuleOperator::GreatThanEqual),
                "btwn" => Ok(SwitchRuleOperator::Between),
                "cont" => Ok(SwitchRuleOperator::Contains),
                "regex" => Ok(SwitchRuleOperator::Regex),
                "true" => Ok(SwitchRuleOperator::IsTrue),
                "false" => Ok(SwitchRuleOperator::IsFalse),
                "null" => Ok(SwitchRuleOperator::IsNull),
                "nnull" => Ok(SwitchRuleOperator::IsNotNull),
                "empty" => Ok(SwitchRuleOperator::IsEmpty),
                "nempty" => Ok(SwitchRuleOperator::IsNotEmpty),
                "istype" => Ok(SwitchRuleOperator::IsType),
                "head" => Ok(SwitchRuleOperator::Head),
                "tail" => Ok(SwitchRuleOperator::Tail),
                "index" => Ok(SwitchRuleOperator::Index),
                "hask" => Ok(SwitchRuleOperator::HasKey),
                "jsonata_exp" => Ok(SwitchRuleOperator::JsonataExp),
                "else" => Ok(SwitchRuleOperator::Else),
                _ => Ok(SwitchRuleOperator::Undefined),
            }
        }

        fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
            // Handle boolean values like {"t": true} as IsTrue, {"t": false} as IsFalse
            if value { Ok(SwitchRuleOperator::IsTrue) } else { Ok(SwitchRuleOperator::IsFalse) }
        }
    }

    deserializer.deserialize_any(OperatorVisitor)
}

/// `JSON.parse(a)` does not throw: `a` is first converted with `String(a)`.
fn json_parses(a: &Variant) -> bool {
    match a {
        Variant::String(s) => serde_json::Value::from_str(s).is_ok(),
        Variant::Bytes(b) => serde_json::Value::from_str(&String::from_utf8_lossy(b)).is_ok(),
        Variant::Number(_) | Variant::Bool(_) | Variant::Null => true,
        // `String([x])` is `String(x)`, but `""` for null. Other arrays join with "," or are empty.
        Variant::Array(items) => matches!(items.as_slice(), [item] if !item.is_null() && json_parses(item)),
        _ => false,
    }
}

/// The number of keys or elements that the `empty` rules count.
fn js_count(a: &Variant) -> Option<usize> {
    match a {
        Variant::String(a) => Some(a.len()),
        Variant::Array(a) => Some(a.len()),
        Variant::Bytes(a) => Some(a.len()),
        Variant::Object(a) => Some(a.len()),
        // `Object.keys` of these objects is empty.
        Variant::Date(_) | Variant::Regexp(_) | Variant::Error(_) => Some(0),
        _ => None,
    }
}

impl SwitchRuleOperator {
    /// The `operators` of upstream, where `None` is `undefined`.
    fn apply(&self, a: Option<&Variant>, b: Option<&Variant>, c: Option<&Variant>, case: bool) -> crate::Result<bool> {
        // `undefined == null`
        let eq = || js::loose_eq(a.unwrap_or(&Variant::Null), b.unwrap_or(&Variant::Null));
        // `Number(undefined)` is `NaN`, which has no order.
        let le = |a: Option<&Variant>, b: Option<&Variant>| a.zip(b).is_some_and(|(a, b)| a <= b);
        let lt = |a: Option<&Variant>, b: Option<&Variant>| a.zip(b).is_some_and(|(a, b)| a < b);
        match self {
            Self::Equal => Ok(eq()),
            Self::NotEqual => Ok(!eq()),
            Self::LessThan => Ok(lt(a, b)),
            Self::LessThanEqual => Ok(le(a, b)),
            Self::GreatThan => Ok(lt(b, a)),
            Self::GreatThanEqual => Ok(le(b, a)),
            Self::Between => Ok((le(b, a) && le(a, c)) || (le(a, b) && le(c, a))),
            Self::Regex => {
                let pattern: Cow<'_, str> = match b {
                    None => Default::default(),
                    Some(Variant::Regexp(b)) => b.as_str().into(),
                    b => js::to_text(b),
                };
                let re = regex::RegexBuilder::new(&pattern).case_insensitive(case).build()?;
                Ok(re.is_match(&js::to_text(a)))
            }
            Self::IsTrue => Ok(a.and_then(Variant::as_bool) == Some(true)),
            Self::IsFalse => Ok(a.and_then(Variant::as_bool) == Some(false)),
            Self::IsNull => Ok(a.is_none_or(Variant::is_null)),
            Self::IsNotNull => Ok(!a.is_none_or(Variant::is_null)),
            Self::IsEmpty => Ok(a.and_then(js_count).is_some_and(|count| count == 0)),
            Self::IsNotEmpty => Ok(a.and_then(js_count).is_some_and(|count| count != 0)),
            Self::Contains => Ok(js::to_text(a).contains(js::to_text(b).as_ref())),
            Self::IsType => {
                let type_name = b.and_then(Variant::as_str);
                let Some(a) = a else { return Ok(type_name == Some("undefined")) };
                Ok(match type_name {
                    Some("array") => a.is_array(),
                    Some("buffer") => a.is_bytes(),
                    Some("json") => json_parses(a),
                    Some("null") => a.is_null(),
                    // `typeof a === "number" && !isNaN(a)`
                    Some("number") => a.as_f64().is_some_and(|f| !f.is_nan()),
                    Some("boolean") => a.is_bool(),
                    Some("string") => a.is_string(),
                    Some("object") => {
                        matches!(a, Variant::Object(_) | Variant::Date(_) | Variant::Regexp(_) | Variant::Error(_))
                    }
                    _ => false,
                })
            }
            // `typeof null` is `"object"`.
            Self::HasKey => Ok(match (a, b) {
                (Some(a), None | Some(Variant::String(_) | Variant::Number(_) | Variant::Bool(_))) => {
                    js::member(Cow::Borrowed(a), &js::to_text(b)).is_some()
                }
                _ => false,
            }),
            Self::Else => Ok(false),

            // Node-RED: `'jsonata_exp': function(a, b) { return (b === true); }`
            Self::JsonataExp => Ok(b.and_then(Variant::as_bool) == Some(true)),

            _ => Err(PnexFlowError::NotSupported("Unsupported operator".to_owned()).into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
enum SwitchPropertyType {
    #[serde(rename = "msg")]
    #[default]
    Msg,

    #[serde(rename = "flow")]
    Flow,

    #[serde(rename = "global")]
    Global,

    // The editor writes the name of the type in `vt` for an "is of type" rule: upstream takes the value as it is.
    #[serde(rename = "str")]
    #[serde(alias = "string", alias = "number", alias = "boolean", alias = "array", alias = "buffer")]
    #[serde(alias = "object", alias = "json", alias = "undefined", alias = "null")]
    Str,

    #[serde(rename = "num")]
    Num,

    #[serde(rename = "jsonata")]
    Jsonata,

    #[serde(rename = "env")]
    Env,

    #[serde(rename = "prev")]
    Prev,
}

impl TryFrom<SwitchPropertyType> for RedPropertyType {
    type Error = PnexFlowError;

    fn try_from(value: SwitchPropertyType) -> Result<Self, Self::Error> {
        match value {
            SwitchPropertyType::Msg => Ok(RedPropertyType::Msg),
            SwitchPropertyType::Flow => Ok(RedPropertyType::Flow),
            SwitchPropertyType::Global => Ok(RedPropertyType::Global),
            SwitchPropertyType::Str => Ok(RedPropertyType::Str),
            SwitchPropertyType::Num => Ok(RedPropertyType::Num),
            SwitchPropertyType::Jsonata => Ok(RedPropertyType::Jsonata),
            SwitchPropertyType::Env => Ok(RedPropertyType::Env),
            SwitchPropertyType::Prev => Err(PnexFlowError::BadArgument("self")),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RawSwitchRule {
    #[serde(rename = "t", deserialize_with = "deserialize_switch_rule_operator")]
    operator: SwitchRuleOperator,

    #[serde(rename = "v")]
    value: Option<Variant>,

    #[serde(rename = "vt")]
    value_type: Option<SwitchPropertyType>,

    #[serde(default, rename = "v2")]
    value2: Variant,

    #[serde(default, rename = "v2t")]
    value2_type: Option<SwitchPropertyType>,

    #[serde(default, rename = "case")]
    regex_case: bool,
}

#[derive(Debug, Clone)]
struct SwitchRule {
    operator: SwitchRuleOperator,

    value: RedPropertyValue,

    value_type: SwitchPropertyType,

    value2: RedPropertyValue,

    value2_type: Option<SwitchPropertyType>,

    case: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
struct SwitchNodeConfig {
    property: String,

    #[serde(rename = "propertyType", default)]
    property_type: SwitchPropertyType,

    #[serde(rename = "checkall", deserialize_with = "deser_bool_from_string", default = "default_checkall_true")]
    check_all: bool,

    #[serde(default)]
    repair: bool,

    outputs: usize,

    #[serde(skip)]
    rules: Vec<SwitchRule>,
}

impl SwitchNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        red_config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let mut node = SwitchNode {
            base,
            config: SwitchNodeConfig::deserialize(&red_config.rest)?,
            prev_value: RwLock::new(Some(Variant::Null)),
            max_pending: flow.settings().node_message_buffer_max_length,
        };
        let rules = if let Some(rules_json) = red_config.rest.get("rules") {
            Self::evalauate_rules(rules_json)?
        } else {
            Vec::new()
        };
        node.config.rules = rules;
        Ok(Box::new(node))
    }

    fn evalauate_rules(rules_json: &serde_json::Value) -> crate::Result<Vec<SwitchRule>> {
        let raw_rules = Vec::<RawSwitchRule>::deserialize(rules_json)?;
        let mut rules = Vec::with_capacity(raw_rules.len());
        for raw_rule in raw_rules.into_iter() {
            let (vt, v) = match (raw_rule.value_type, raw_rule.value) {
                (Some(SwitchPropertyType::Prev), _) => (SwitchPropertyType::Prev, RedPropertyValue::null()),
                (raw_vt, Some(raw_value)) => Self::rule_value(raw_value, raw_vt)?,
                (Some(raw_vt), None) => (raw_vt, RedPropertyValue::null()),
                (None, None) => (SwitchPropertyType::Str, RedPropertyValue::null()),
            };

            let (v2t, v2) = if !raw_rule.value2.is_null() {
                match raw_rule.value2_type {
                    Some(SwitchPropertyType::Prev) => (Some(SwitchPropertyType::Prev), RedPropertyValue::null()),
                    raw_v2t => {
                        let (v2t, v2) = Self::rule_value(raw_rule.value2, raw_v2t)?;
                        (Some(v2t), v2)
                    }
                }
            } else {
                (raw_rule.value2_type, RedPropertyValue::null())
            };

            let v = match v {
                RedPropertyValue::Constant(Variant::Regexp(old_re)) if raw_rule.regex_case => {
                    let old_re = old_re.to_string();
                    let re = regex::RegexBuilder::new(&old_re).case_insensitive(true).build()?;
                    RedPropertyValue::Constant(Variant::Regexp(re))
                }
                _ => v,
            };

            rules.push(SwitchRule {
                operator: raw_rule.operator,
                value: v,
                value_type: vt,
                value2: v2,
                value2_type: v2t,
                case: raw_rule.regex_case,
            });
        }
        Ok(rules)
    }

    /// The value of a rule and its type: a value without a type is a number when `Number(value)` is one.
    fn rule_value(
        value: Variant,
        value_type: Option<SwitchPropertyType>,
    ) -> crate::Result<(SwitchPropertyType, RedPropertyValue)> {
        let number = js::to_number(Some(&value));
        Ok(match value_type {
            None if number.is_nan() => (SwitchPropertyType::Str, RedPropertyValue::Constant(value)),
            None | Some(SwitchPropertyType::Num) => {
                (SwitchPropertyType::Num, RedPropertyValue::Constant(Variant::from(number)))
            }
            Some(SwitchPropertyType::Str) => {
                let text = js::to_text(Some(&value)).into_owned();
                (SwitchPropertyType::Str, RedPropertyValue::Constant(Variant::String(text)))
            }
            Some(value_type) => (value_type, RedPropertyValue::Runtime(value.to_string()?)),
        })
    }

    async fn matched_outputs(&self, orig_msg: &MsgHandle) -> crate::Result<SmallVec<[Envelope; 4]>> {
        let mut envelopes: SmallVec<[Envelope; 4]> = SmallVec::new();
        let msg = orig_msg.read().await;
        // Upstream `getProperty`: only a JSONata error stops the node, the others give `undefined`.
        let from_value = match self.eval_property_value(&msg).await {
            Err(_) if self.config.property_type != SwitchPropertyType::Jsonata => None,
            value => Some(value?),
        };
        let mut matched = false;
        for (port, rule) in self.config.rules.iter().enumerate() {
            if rule.operator == SwitchRuleOperator::Else {
                // only match if no previous rule matched
                if !matched {
                    envelopes.push(Envelope { port, msg: orig_msg.clone() });
                }
                // else never match
            } else {
                let v1 = self.get_v1(rule, &msg).await?;
                let v2 = self.get_v2(rule, &msg).await?;
                let accepted = match rule.operator {
                    SwitchRuleOperator::Head | SwitchRuleOperator::Tail | SwitchRuleOperator::Index => {
                        let index =
                            msg.parts().and_then(|p| p.get("index")).and_then(Variant::as_u64).map(|v| v as f64);
                        let count =
                            msg.parts().and_then(|p| p.get("count")).and_then(Variant::as_u64).map(|v| v as f64);
                        match (rule.operator, index) {
                            (SwitchRuleOperator::Head, Some(index)) => index < js::to_number(v1.as_ref()),
                            (SwitchRuleOperator::Tail, Some(index)) => {
                                count.is_some_and(|count| count - js::to_number(v1.as_ref()) <= index)
                            }
                            (SwitchRuleOperator::Index, Some(index)) => {
                                js::to_number(v1.as_ref()) <= index && index <= js::to_number(v2.as_ref())
                            }
                            _ => false,
                        }
                    }
                    _ => rule.operator.apply(from_value.as_ref(), v1.as_ref(), v2.as_ref(), rule.case)?,
                };
                if accepted {
                    envelopes.push(Envelope { port, msg: orig_msg.clone() });
                    matched = true;
                    if !self.config.check_all {
                        break;
                    }
                }
            }
        }
        *self.prev_value.write().await = from_value;
        Ok(envelopes)
    }

    async fn dispatch_msg(
        &self,
        msg: &MsgHandle,
        state: &mut SequenceState,
        cancel: CancellationToken,
    ) -> crate::Result<()> {
        let metadata = {
            let msg = msg.read().await;
            msg.parts().filter(|p| p.contains_key("id") && p.contains_key("index")).map(|parts| {
                let id = &parts["id"];
                let id = id.as_str().map(str::to_owned).unwrap_or_else(|| id.to_string().unwrap_or_default());
                (id, parts.get("count").and_then(Variant::as_u64).map(|count| count as usize))
            })
        };
        let needs_count =
            self.config.repair || self.config.rules.iter().any(|r| r.operator == SwitchRuleOperator::Tail);
        let Some((id, count)) = metadata.filter(|_| needs_count) else {
            let outputs = self.matched_outputs(msg).await?;
            if !outputs.is_empty() {
                self.fan_out_many(outputs, cancel).await?;
            }
            return Ok(());
        };
        let group = state.groups.entry(id.clone()).or_default();
        group.messages.push(msg.clone());
        if count.is_some() {
            group.count = count;
        }
        state.pending_count += 1;
        if self.max_pending > 0 && state.pending_count > self.max_pending {
            state.groups.clear();
            state.outputs.clear();
            state.pending_count = 0;
            return Err(PnexFlowError::InvalidOperation("switch.errors.too-many".to_owned()).into());
        }
        let group = state.groups.get(&id).expect("registered sequence");
        if group.count != Some(group.messages.len()) {
            return Ok(());
        }
        let group = state.groups.remove(&id).expect("completed sequence");
        state.pending_count -= group.messages.len();
        let count = group.messages.len();
        let mut rows = Vec::with_capacity(count);
        for input in group.messages {
            input.write().await.set_nav("parts.count", Variant::from(count as u64), true)?;
            match self.matched_outputs(&input).await {
                Ok(row) => {
                    if self.config.repair {
                        rows.push(row);
                    } else if !row.is_empty() {
                        self.fan_out_many(row, cancel.clone()).await?;
                    }
                }
                Err(error) => {
                    self.report_error(error.to_string(), input, cancel.clone()).await;
                }
            }
        }
        if !self.config.repair {
            return Ok(());
        }
        state.pending_count += rows.len();
        let pending = state.outputs.entry(id.clone()).or_default();
        pending.extend(rows);
        if self.max_pending > 0 && state.pending_count > self.max_pending {
            state.groups.clear();
            state.outputs.clear();
            state.pending_count = 0;
            return Err(PnexFlowError::InvalidOperation("switch.errors.too-many".to_owned()).into());
        }
        if state.outputs[&id].len() != count {
            return Ok(());
        }
        let rows = state.outputs.remove(&id).expect("complete output sequence");
        state.pending_count -= rows.len();
        let ports = self.config.outputs.max(self.config.rules.len());
        let mut counts = vec![0usize; ports];
        for row in &rows {
            for output in row {
                counts[output.port] += 1;
            }
        }
        let ids: Vec<_> = (0..ports).map(|_| Msg::generate_id_variant()).collect();
        let mut indexes = vec![0usize; ports];
        for row in rows {
            let mut repaired = SmallVec::<[Envelope; 4]>::new();
            for output in row {
                let port = output.port;
                let cloned = output.msg.deep_clone(false).await;
                {
                    let mut msg = cloned.write().await;
                    msg.set_nav("parts.id", ids[port].clone(), true)?;
                    msg.set_nav("parts.index", Variant::from(indexes[port] as u64), true)?;
                    msg.set_nav("parts.count", Variant::from(counts[port] as u64), true)?;
                }
                indexes[port] += 1;
                repaired.push(Envelope { port, msg: cloned });
            }
            if !repaired.is_empty() {
                self.fan_out_many(repaired, cancel.clone()).await?;
            }
        }
        Ok(())
    }

    async fn eval_property_value(&self, msg: &Msg) -> crate::Result<Variant> {
        eval::evaluate_raw_node_property(
            &self.config.property,
            self.config.property_type.try_into()?,
            Some(self),
            self.flow().as_ref(),
            Some(msg),
        )
        .await
    }

    async fn get_v1(&self, rule: &SwitchRule, msg: &Msg) -> crate::Result<Option<Variant>> {
        match rule.value_type {
            SwitchPropertyType::Prev => Ok(self.prev_value.read().await.clone()),

            // Node-RED assigns `$I`/`$N` from `msg.parts` for `jsonata_exp` rules.
            #[cfg(feature = "jsonata")]
            SwitchPropertyType::Jsonata if rule.operator == SwitchRuleOperator::JsonataExp => {
                self.evaluate_jsonata_exp(rule, msg).map(Some)
            }

            value_type => self.eval_rule_value(&rule.value, value_type, msg).await,
        }
    }

    /// `None` is `undefined`: only a JSONata error stops the node.
    async fn eval_rule_value(
        &self,
        value: &RedPropertyValue,
        value_type: SwitchPropertyType,
        msg: &Msg,
    ) -> crate::Result<Option<Variant>> {
        if let (SwitchPropertyType::Msg, RedPropertyValue::Runtime(property)) = (value_type, value) {
            return Ok(msg.get_nav_value(property).map(Cow::into_owned));
        }
        let result = eval::evaluate_node_property_value(
            value.clone(),
            value_type.try_into()?,
            self.flow().as_ref(),
            Some(self),
            Some(msg),
        )
        .await;
        match result {
            Err(_) if value_type != SwitchPropertyType::Jsonata => Ok(None),
            value => value.map(Some),
        }
    }

    #[cfg(feature = "jsonata")]
    fn evaluate_jsonata_exp(&self, rule: &SwitchRule, msg: &Msg) -> crate::Result<Variant> {
        use crate::runtime::jsonata::{JsonataExpression, JsonataHost};

        let source = match &rule.value {
            RedPropertyValue::Runtime(source) => source.as_str(),
            RedPropertyValue::Constant(value) => value.as_str().unwrap_or_default(),
        };

        let mut host = JsonataHost::new(self.flow().as_ref(), Some(self));
        if let Some(parts) = msg.parts() {
            if let Some(index) = parts.get("index") {
                host.bind("I", index.clone());
            }
            if let Some(count) = parts.get("count") {
                host.bind("N", count.clone());
            }
        }

        let expression = JsonataExpression::compile(source)?;
        Ok(expression.evaluate(Some(msg), &host)?.unwrap_or(Variant::Null))
    }

    async fn get_v2(&self, rule: &SwitchRule, msg: &Msg) -> crate::Result<Option<Variant>> {
        match rule.value2_type {
            Some(SwitchPropertyType::Prev) => Ok(self.prev_value.read().await.clone()),
            Some(value_type) => self.eval_rule_value(&rule.value2, value_type, msg).await,
            None => Ok(None),
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for SwitchNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        // Owned by this task: shutdown/redeploy drops every incomplete sequence.
        let mut sequences = SequenceState::default();
        while !stop_token.is_cancelled() {
            let cancel = stop_token.clone();
            let sequences = &mut sequences;
            with_uow(self.as_ref(), cancel.clone(), |node, msg| async move {
                // Do the message dispatching
                node.dispatch_msg(&msg, sequences, cancel).await
            })
            .await;
        }
    }
}

fn deser_bool_from_string<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct BoolVisitor;

    impl<'de> serde::de::Visitor<'de> for BoolVisitor {
        type Value = bool;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a boolean string `true` or `false`")
        }

        fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
            Ok(value)
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
            match value {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(serde::de::Error::invalid_value(serde::de::Unexpected::Str(value), &self)),
            }
        }
    }

    deserializer.deserialize_any(BoolVisitor)
}

fn default_checkall_true() -> bool {
    true
}
