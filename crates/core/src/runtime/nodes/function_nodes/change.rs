use std::sync::Arc;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::runtime::eval;
use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug)]
#[flow_node("change", red_name = "change")]
struct ChangeNode {
    base: BaseFlowNodeState,
    config: ChangeNodeConfig,
    /// The error log of a node that upstream builds as invalid.
    invalid: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, PartialOrd)]
enum RuleKind {
    #[serde(rename = "set")]
    Set,

    #[serde(rename = "change")]
    Change,

    #[serde(rename = "delete")]
    Delete,

    #[serde(rename = "move")]
    Move,
}

#[derive(Debug, Clone, Deserialize)]
struct Rule {
    pub t: RuleKind,

    pub p: String,
    pub pt: RedPropertyType,

    #[serde(default)]
    pub to: Option<String>,

    #[serde(default)]
    pub tot: Option<RedPropertyType>,

    #[serde(default)]
    pub from: Option<String>,

    #[serde(default)]
    pub fromt: Option<RedPropertyType>,

    #[serde(default, rename = "fromRE", with = "crate::text::regex::serde_optional_regex")]
    pub from_regex: Option<Regex>,
    /*
    #[serde(default, rename = "dc")]
    pub deep_clone: bool,
    */
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd)]
enum ReducedType {
    Str = 0,
    Num,
    Bool,
    Regex,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct ChangeNodeConfig {
    #[serde(default)]
    rules: Vec<Rule>,
}

#[async_trait]
impl FlowNodeBehavior for ChangeNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        if let Some(error) = &self.invalid {
            self.publish_node_log("ERROR", error.clone());
        }
        while !stop_token.is_cancelled() {
            let cancel = &stop_token;
            with_uow(self.as_ref(), stop_token.clone(), |node, msg| async move {
                if node.invalid.is_some() {
                    // Upstream registers no `input` handler for an invalid node.
                    return Ok(());
                }
                // Upstream `applyRule`: a failed rule is `node.error(err, msg)` and drops the message.
                node.apply_rules(&mut *msg.write().await).await?;
                send_one(node, Envelope { port: 0, msg }, cancel).await
            })
            .await;
        }
    }
}

impl ChangeNode {
    fn build(
        _flow: &Flow,
        state: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        // Upstream logs an invalid `from` regex when it builds the node and then ignores its input.
        let (change_config, invalid) = match handle_legacy_json(config.rest.clone())? {
            Ok(json) => (ChangeNodeConfig::deserialize(&json)?, None),
            Err(error) => {
                (ChangeNodeConfig { rules: Vec::new() }, Some(format!("change.errors.invalid-from: {error}")))
            }
        };
        let node = ChangeNode { base: state, config: change_config, invalid };
        Ok(Box::new(node))
    }

    async fn get_to_value(&self, rule: &Rule, msg: &Msg) -> crate::Result<Variant> {
        if let (Some(tot), Some(to)) = (rule.tot, rule.to.as_ref()) {
            eval::evaluate_raw_node_property(to, tot, Some(self), None, Some(msg)).await
        } else {
            Err(PnexFlowError::BadFlowsJson("The `tot` and `to` in the rule cannot be None".into()).into())
        }
    }

    async fn get_from_value(&self, rule: &Rule, msg: &Msg) -> crate::Result<Variant> {
        if let (Some(fromt), Some(from)) = (rule.fromt, rule.from.as_ref()) {
            eval::evaluate_raw_node_property(from, fromt, Some(self), None, Some(msg)).await
        } else {
            Err(PnexFlowError::BadFlowsJson("The `fromt` and `from` in the rule cannot be None".into()).into())
        }
    }

    fn reduce_from_value(&self, rule: &Rule, from_value: &Variant) -> crate::Result<ReducedType> {
        let result = match (from_value, rule.fromt) {
            (Variant::String(_), Some(_)) => ReducedType::Str,
            (Variant::Bool(_), Some(_)) => ReducedType::Bool,
            (Variant::Number(_), Some(_)) => ReducedType::Num,
            (_, Some(RedPropertyType::Re)) => ReducedType::Regex,
            _ => {
                return Err(PnexFlowError::InvalidOperation(format!("Invalid `from_value`: {from_value:?}")).into());
            }
        };
        Ok(result)
    }

    async fn apply_rules(&self, msg: &mut Msg) -> crate::Result<()> {
        for rule in self.config.rules.iter() {
            self.apply_rule(rule, msg).await?;
        }
        Ok(())
    }

    async fn apply_rule(&self, rule: &Rule, msg: &mut Msg) -> crate::Result<()> {
        let to_value = match self.get_to_value(rule, msg).await {
            // Upstream `getToValue` fails only for a JSONata expression, the other types give `undefined`.
            Err(e)
                if rule.tot == Some(RedPropertyType::Jsonata) && matches!(rule.t, RuleKind::Set | RuleKind::Change) =>
            {
                return Err(PnexFlowError::InvalidOperation(format!("change.errors.invalid-expr: {e}")).into());
            }
            result => result.ok(),
        };
        match rule.t {
            RuleKind::Set => self.apply_rule_set(rule, msg, to_value).await,
            RuleKind::Change => self.apply_rule_change(rule, msg, to_value).await,
            RuleKind::Delete => self.apply_rule_delete(rule, msg).await,
            RuleKind::Move => self.apply_rule_move(rule, msg).await,
        }
    }

    async fn apply_rule_set(&self, rule: &Rule, msg: &mut Msg, to_value: Option<Variant>) -> crate::Result<()> {
        assert!(rule.t == RuleKind::Set);
        self.set_property(&rule.p, rule.pt, to_value, msg).await
    }

    async fn apply_rule_change(&self, rule: &Rule, msg: &mut Msg, to_value: Option<Variant>) -> crate::Result<()> {
        assert!(rule.t == RuleKind::Change);

        let to_value = match to_value {
            None => return Ok(()),
            Some(v) => v,
        };

        let invalid_from = |e: &dyn std::fmt::Display| {
            anyhow::Error::from(PnexFlowError::InvalidOperation(format!("change.errors.invalid-from: {e}")))
        };
        let from_value = self.get_from_value(rule, msg).await.map_err(|e| invalid_from(&e))?;

        let current = match eval::evaluate_raw_node_property(&rule.p, rule.pt, Some(self), None, Some(msg)).await {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };

        let reduced_from_type = self.reduce_from_value(rule, &from_value).map_err(|e| invalid_from(&e))?;

        /*
        let mut target_object = match rule.pt {
            RedPropertyType::Msg => msg.as_variant_object_mut(),
                    RedPropertyType::Flow => self.get_flow().upgrade().unwrap().context(),
                    RedPropertyType::Global => self.get_engine().unwrap().get_context(),

            _ => {
                return Err(PnexFlowError::NotSupported(
                    "The 'change' node only allows modifying the 'msg' and global/flow context properties".into(),
                )
                .into())
            }
        };
        */

        match rule.pt {
            //FIXME unwrap
            RedPropertyType::Msg => match (&current, reduced_from_type) {
                (Variant::String(_), ReducedType::Num | ReducedType::Str | ReducedType::Bool)
                    if current == from_value =>
                {
                    // str representation of exact from number/boolean
                    // only replace if they match exactly
                    msg.set_nav_stripped(&rule.p, to_value, false)?;
                }

                (Variant::String(current_str), ReducedType::Regex) => {
                    // TODO: In the future, this string needs to be optimized.
                    let replaced =
                        rule.from_regex.as_ref().unwrap().replace_all(current_str, to_value.to_string()?.as_str());
                    let value_to_set = match (rule.tot, replaced.as_ref()) {
                        (Some(RedPropertyType::Bool), "true") => to_value,
                        (Some(RedPropertyType::Bool), "false") => to_value,
                        _ => Variant::String(replaced.into()),
                    };
                    msg.set_nav_stripped(&rule.p, value_to_set, false)?;
                }

                (Variant::String(current_str), _) => {
                    // Otherwise we search and replace
                    // TODO: In the future, this string needs to be optimized.
                    let replaced = current_str.replace(&from_value.to_string()?, &to_value.to_string()?);
                    msg.set_nav_stripped(&rule.p, Variant::String(replaced), false)?;
                }

                (Variant::Number(_), ReducedType::Num) if from_value == current => {
                    msg.set_nav_stripped(&rule.p, to_value, false)?;
                }

                (Variant::Bool(_), ReducedType::Bool) if from_value == current => {
                    msg.set_nav_stripped(&rule.p, to_value, false)?;
                }

                _ => {
                    log::debug!("No rule matched for msg: {rule:?}");
                }
            },

            RedPropertyType::Flow | RedPropertyType::Global => {
                let ctx = self.get_context_by_property_type(rule.pt)?;
                match (&current, reduced_from_type) {
                    (Variant::String(_), ReducedType::Num | ReducedType::Bool | ReducedType::Str)
                        if current == from_value =>
                    {
                        let ctx_prop = crate::runtime::context::evaluate_key(&rule.p)?;
                        ctx.set_one(
                            ctx_prop.store,
                            ctx_prop.key,
                            Some(to_value),
                            &[PropexEnv::ExtRef("msg", msg.as_variant())],
                        )
                        .await?;
                    }

                    (Variant::String(current_str), ReducedType::Regex) => {
                        // TODO: In the future, this string needs to be optimized.
                        let replaced = rule.from_regex.as_ref().unwrap().replace(current_str, &to_value.to_string()?);
                        let value_to_set = match (rule.tot, replaced.as_ref()) {
                            (Some(RedPropertyType::Bool), "true") => to_value,
                            (Some(RedPropertyType::Bool), "false") => to_value,
                            _ => Variant::String(replaced.into()),
                        };
                        let ctx_prop = crate::runtime::context::evaluate_key(&rule.p)?;
                        ctx.set_one(
                            ctx_prop.store,
                            ctx_prop.key,
                            Some(value_to_set),
                            &[PropexEnv::ExtRef("msg", msg.as_variant())],
                        )
                        .await?;
                    }

                    (Variant::String(cs), _) => {
                        // Otherwise we search and replace
                        // TODO: In the future, this string needs to be optimized.
                        let replaced = cs.replace(from_value.to_string()?.as_str(), to_value.to_string()?.as_str());
                        let ctx_prop = crate::runtime::context::evaluate_key(&rule.p)?;
                        ctx.set_one(
                            ctx_prop.store,
                            ctx_prop.key,
                            Some(Variant::String(replaced)),
                            &[PropexEnv::ExtRef("msg", msg.as_variant())],
                        )
                        .await?;
                    }

                    (Variant::Number(_), ReducedType::Num) if from_value == current => {
                        let ctx_prop = crate::runtime::context::evaluate_key(&rule.p)?;
                        ctx.set_one(
                            ctx_prop.store,
                            ctx_prop.key,
                            Some(to_value),
                            &[PropexEnv::ExtRef("msg", msg.as_variant())],
                        )
                        .await?;
                    }

                    (Variant::Bool(_), ReducedType::Bool) if from_value == current => {
                        let ctx_prop = crate::runtime::context::evaluate_key(&rule.p)?;
                        ctx.set_one(
                            ctx_prop.store,
                            ctx_prop.key,
                            Some(to_value),
                            &[PropexEnv::ExtRef("msg", msg.as_variant())],
                        )
                        .await?;
                    }

                    _ => {
                        // no rule matched
                        log::debug!("No rule matched for context: {rule:?}");
                    }
                }
            }

            _ => {
                return Err(PnexFlowError::InvalidOperation(
                    "`change` node only supports modifying the message, global, and workflow context properties."
                        .into(),
                )
                .into());
            }
        }

        Ok(())
    } // apply_rule_change

    async fn apply_rule_delete(&self, rule: &Rule, msg: &mut Msg) -> crate::Result<()> {
        assert!(rule.t == RuleKind::Delete);
        self.delete_property(&rule.p, rule.pt, msg).await
    } // apply_rule_delete

    async fn apply_rule_move(&self, rule: &Rule, msg: &mut Msg) -> crate::Result<()> {
        assert!(rule.t == RuleKind::Move);
        if !matches!(rule.pt, RedPropertyType::Flow | RedPropertyType::Global | RedPropertyType::Msg) {
            return Err(PnexFlowError::BadArgument("rule")).with_context(|| "Invalid `pt` type");
        }

        if !matches!(rule.tot, Some(RedPropertyType::Flow) | Some(RedPropertyType::Global) | Some(RedPropertyType::Msg))
        {
            return Err(PnexFlowError::BadArgument("rule")).with_context(|| "Invalid `tot` type");
        }

        let (to, tot) = if let (Some(to), Some(tot)) = (&rule.to, rule.tot) {
            (to, tot)
        } else {
            return Err(PnexFlowError::BadArgument("rule")).with_context(|| "`to` and `tot` cannot be none or empty");
        };

        // let target_prop = rule.to.as_ref().unwrap().as_str();
        let current = match eval::evaluate_raw_node_property(&rule.p, rule.pt, Some(self), None, Some(msg)).await {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        // Remove the from side
        self.delete_property(&rule.p, rule.pt, msg).await?;
        self.set_property(to, tot, Some(current), msg).await
    } // apply_rule_move

    fn get_context_by_property_type(&self, pt: RedPropertyType) -> crate::Result<Context> {
        let res = match pt {
            RedPropertyType::Flow => self.flow().map(|x| x.context().clone()),
            RedPropertyType::Global => self.engine().map(|x| x.context().clone()),
            _ => None,
        };
        res.ok_or(PnexFlowError::InvalidOperation("Failed to get context".to_owned()).into())
    }

    async fn set_property(
        &self,
        target_prop: &str,
        target_type: RedPropertyType,
        to_value: Option<Variant>,
        msg: &mut Msg,
    ) -> crate::Result<()> {
        // Upstream: to set `undefined` is to delete.
        let Some(to_value) = to_value else {
            return self.delete_property(target_prop, target_type, msg).await;
        };
        match target_type {
            RedPropertyType::Msg => {
                // Upstream warns and goes on with the next rule.
                if msg.set_nav_stripped(target_prop, to_value, true).is_err() {
                    self.publish_node_log("WARN", format!("Cannot set property of non-object type: {target_prop}"));
                }
                Ok(())
            }

            RedPropertyType::Global | RedPropertyType::Flow => {
                let ctx = self.get_context_by_property_type(target_type)?;
                let ctx_prop = crate::runtime::context::evaluate_key(target_prop)?;
                ctx.set_one(ctx_prop.store, ctx_prop.key, Some(to_value), &[PropexEnv::ExtRef("msg", msg.as_variant())])
                    .await
            }

            _ => Err(PnexFlowError::NotSupported(
                "We only support to set message property and flow/global context variables".into(),
            )
            .into()),
        }
    }

    async fn delete_property(&self, prop: &str, prop_type: RedPropertyType, msg: &mut Msg) -> crate::Result<()> {
        match prop_type {
            RedPropertyType::Msg => {
                // Upstream `deleteMessageProperty`: a missing property is not an error.
                msg.remove_nav(prop.strip_prefix("msg.").unwrap_or(prop));
                Ok(())
            }

            RedPropertyType::Global | RedPropertyType::Flow => {
                let ctx = self.get_context_by_property_type(prop_type)?;
                let ctx_prop = crate::runtime::context::evaluate_key(prop)?;
                ctx.set_one(ctx_prop.store, ctx_prop.key, None, &[PropexEnv::ExtRef("msg", msg.as_variant())]).await
                // Setting it to "None" means to delete.
            }

            _ => Err(PnexFlowError::NotSupported(
                "the 'change' node only allows deleting the 'msg' and global/flow context propertie".into(),
            )
            .into()),
        }
    } // apply_rule_delete
}

/// The rules in their current form, or `Err` with the error of an invalid `from` regex.
fn handle_legacy_json(n: Value) -> crate::Result<Result<Value, String>> {
    let mut rules: Vec<Value> = if let Some(Value::Array(existed_rules)) = n.get("rules") {
        existed_rules.to_vec()
    } else {
        let mut rule = serde_json::json!({
            "t": if n["action"] == "replace" {
                "set"
            } else {
                n["action"].as_str().unwrap_or("")
            },
            "p": n["property"].as_str().unwrap_or("")
        });

        // Check if "set" or "move" action, and add "to" field
        if rule["t"] == "set" || rule["t"] == "move" {
            rule["to"] = n.get("to").cloned().unwrap_or(Value::String("".to_owned()));
        }
        // If "change" action, add "from", "to" and "re" fields
        else if rule["t"] == "change" {
            rule["from"] = n.get("from").cloned().unwrap_or("".into());
            rule["to"] = n.get("to").cloned().unwrap_or("".into());
            rule["re"] = n.get("reg").cloned().unwrap_or(Value::Bool(true));
        }
        vec![rule]
    };

    let old_from_re_pattern = regex::Regex::new(r"[-\[\]{}()*+?.,\\^$|#\s]")?;
    for rule in rules.iter_mut() {
        // Migrate to type-aware rules
        if rule.get("pt").is_none() {
            rule["pt"] = "msg".into();
        }

        if let (Some("change"), Some(_)) = (rule.get("t").and_then(|t| t.as_str()), rule.get("re")) {
            rule["fromt"] = "re".into();
            rule.as_object_mut().unwrap().remove("re");
        }

        if let (Some("set"), None, Some(Value::String(to))) =
            (rule.get("t").and_then(|t| t.as_str()), rule.get("tot"), rule.get("to"))
            && to.starts_with("msg.")
        {
            rule["to"] = to.trim_start_matches("msg.").into();
            rule["tot"] = "msg".into();
        }

        if rule.get("tot").is_none() {
            rule["tot"] = "str".into();
        }

        if rule.get("fromt").is_none() {
            rule["fromt"] = "str".into();
        }

        if let (Some(t), Some(fromt), Some(from)) = (rule.get("t"), rule.get("fromt"), rule.get("from"))
            && t == "change"
            && fromt != "msg"
            && fromt != "flow"
            && fromt != "global"
        {
            let from_str = from.as_str().unwrap_or("");
            let mut from_re = from_str.to_string();

            if fromt != "re" {
                from_re = old_from_re_pattern.replace_all(&from_re, r"\$&").to_string();
            }

            if js_nothing_to_repeat(&from_re) {
                return Ok(Err(format!("Invalid regular expression: /{from_re}/: Nothing to repeat")));
            }
            match regex::Regex::new(&from_re) {
                Ok(re) => {
                    rule["fromRE"] = Value::String(re.as_str().to_string());
                }
                Err(e) => return Ok(Err(e.to_string())),
            }
        }

        /*
        // Preprocess the constants:
        let tot = rule.get("tot").and_then(Value::as_str).unwrap_or("");

        match tot {
            "num" => {
                if let Some(to_value) = rule.get("to").and_then(Value::as_str) {
                    if let Ok(number) = to_value.parse::<f64>() {
                        rule["to"] = Value::from(number);
                    }
                }
            }
            "json" | "bin" => {
                if let Some(to_value) = rule.get("to").and_then(Value::as_str) {
                    // Check if the string is valid JSON
                    if from_str::<Value>(to_value).is_err() {
                        log::error!("Error: invalid JSON");
                    }
                }
            }
            "bool" => {
                if let Some(to_value) = rule.get("to").and_then(Value::as_str) {
                    let re = Regex::new(r"^true$").unwrap();
                    let is_true = re.is_match(to_value);
                    rule["to"] = Value::from(is_true);
                }
            }
            "jsonata" =>
            {
                if let Some(to_value) = rule.get("to").and_then(Value::as_str) {
                    // Assuming `prepare_jsonata_expression` is a custom function to handle JSONata
                    match prepare_jsonata_expression(to_value, node) {
                        Ok(expression) => {
                            rule["to"] = Value::from(expression);
                        }
                        Err(e) => {
                            valid = false;
                            println!("Error: invalid JSONata expression: {}", e);
                        }
                    }
                }
            }
            "env" => {
                if let Some(to_value) = rule.get("to").and_then(Value::as_str) {
                    // Assuming `evaluate_node_property` is a custom function to evaluate environment variables
                    let result = evaluate_node_property(to_value, "env", node);
                    rule["to"] = Value::from(result);
                }
            }
            _ => {}
        }
        */
    }

    let mut changed = n.clone();
    //rules = Value::Array(vec![rule]);
    changed["rules"] = Value::Array(rules);
    Ok(Ok(changed))
}

/// JavaScript rejects a quantifier that follows a quantifier (`a**`, `a+*`, `a*??`) with "Nothing
/// to repeat", the `regex` crate accepts it: check it as the `RegExp` of Node-RED does.
fn js_nothing_to_repeat(pattern: &str) -> bool {
    let mut chars = pattern.chars().peekable();
    // 0: no quantifier before, 1: a quantifier before, 2: a lazy quantifier before.
    let mut after_quantifier = 0;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
                after_quantifier = 0;
            }
            '[' => {
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        ']' => break,
                        _ => (),
                    }
                }
                after_quantifier = 0;
            }
            '?' if after_quantifier == 1 => after_quantifier = 2,
            '*' | '+' | '?' => {
                if after_quantifier != 0 {
                    return true;
                }
                after_quantifier = 1;
            }
            '{' if chars.peek().is_some_and(char::is_ascii_digit) => {
                if after_quantifier != 0 {
                    return true;
                }
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                }
                after_quantifier = 1;
            }
            _ => after_quantifier = 0,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::js_nothing_to_repeat;

    #[test]
    fn js_rejects_a_quantifier_after_a_quantifier() {
        for bad in [r"\+**+", "a**", "a+*", "a*??", "a{2}*"] {
            assert!(js_nothing_to_repeat(bad), "{bad}");
        }
        for good in [r"\+*", "a*?", r"\**", "[*+]+", "a{2}?", "(a*)*", "{x}*"] {
            assert!(!js_nothing_to_repeat(good), "{good}");
        }
    }

    /// A property moves out of a context, and a missing value deletes its target.
    #[tokio::test]
    async fn move_from_a_context_and_set_to_undefined() {
        use crate::runtime::engine::build_test_engine;
        use crate::runtime::model::{ElementId, Msg, Variant};
        use serde_json::json;
        use std::time::Duration;

        for context in ["flow", "global"] {
            let flows = json!([
                {"id": "100", "type": "tab"},
                {"id": "1", "z": "100", "type": "change", "wires": [["2"]], "rules": [
                    {"t": "set", "p": "a.b", "pt": context, "to": "payload", "tot": "msg"},
                    {"t": "move", "p": "a.b", "pt": context, "to": "moved", "tot": "msg"},
                    {"t": "set", "p": "old.value", "pt": "msg", "to": "a.b", "tot": context}
                ]},
                {"id": "2", "z": "100", "type": "test-once"}
            ]);
            let engine = build_test_engine(flows).unwrap();
            let msg: Msg = serde_json::from_value(json!({"payload": 5, "old": {"value": 1, "kept": 2}})).unwrap();
            let msgs = vec![("1".parse::<ElementId>().unwrap(), msg)];
            let msgs = engine.run_once_with_inject(1, Duration::from_secs(2), msgs).await.unwrap();
            assert_eq!(msgs[0]["moved"], Variant::from(5), "{context}");
            assert_eq!(msgs[0]["old"], Variant::from(json!({"kept": 2})), "{context}");
        }
    }
}
