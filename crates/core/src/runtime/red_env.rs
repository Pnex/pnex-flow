use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock, Weak},
};

use dashmap::DashMap;
use itertools::Itertools;
use serde::Deserialize;
use serde_json::Value as JsonValue;
use utils::topo::TopologicalSorter;

use crate::runtime::model::{RedPropertyType, Variant};
use crate::*;

#[derive(Debug, Clone)]
pub struct RedEnvs {
    inner: Arc<RedEnvStore>,
}

#[derive(Debug, Clone)]
pub struct WeakRedEnvs {
    inner: Weak<RedEnvStore>,
}

impl WeakRedEnvs {
    pub fn upgrade(&self) -> Option<RedEnvs> {
        Weak::upgrade(&self.inner).map(|x| RedEnvs { inner: x })
    }
}

#[derive(Debug)]
struct RedEnvStore {
    parent: RwLock<Option<WeakRedEnvs>>,
    envs: DashMap<String, Variant>,
    /// A node scope is not a level for `$parent.`: upstream `getSetting(node, key)` starts at the
    /// flow or group of the node.
    node_scope: bool,
}

impl RedEnvs {
    pub fn downgrade(&self) -> WeakRedEnvs {
        WeakRedEnvs { inner: Arc::downgrade(&self.inner) }
    }

    pub fn evalute_env(&self, env_expr: &str) -> Option<Variant> {
        self.get_normalized(env_expr)
    }

    /// Look an environment variable up by its literal name, without `${}` interpolation.
    ///
    /// This is the lookup the function node sandbox performs for `env.get(name)`: Node-RED binds
    /// that global to `RED.util.getSetting(node, name)`, which reaches `Flow#getSetting` and
    /// `process.env[name]` and never interpolates. `${}` handling belongs to
    /// [`RedEnvs::evalute_env`] (`evaluateNodeProperty(value, "env")`), not to a name lookup.
    pub fn get_raw_env(&self, key: &str) -> Option<Variant> {
        let parent = || self.inner.parent.read().ok()?.as_ref().and_then(|p| p.upgrade());
        // Upstream `getSetting`: `$parent.NAME` skips this flow or group.
        if !self.inner.node_scope
            && let Some(name) = key.strip_prefix("$parent.")
        {
            return parent()?.get_raw_env(name);
        }
        match self.inner.envs.get(key) {
            Some(value) => Some(value.clone()),
            None => parent()?.get_raw_env(key),
        }
    }

    /// Merge `other` into this store, overwriting names that are already there.
    ///
    /// This is how the `global-config` node publishes its environment: Node-RED evaluates those
    /// entries on top of the process environment of the global flow, so a name it defines wins.
    pub fn update_with(&self, other: &RedEnvs) {
        for entry in other.inner.envs.iter() {
            self.inner.envs.insert(entry.key().clone(), entry.value().clone());
        }
    }

    fn get_normalized(&self, env_expr: &str) -> Option<Variant> {
        evaluate_env_expr(env_expr, |name| self.get_raw_env(name))
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct EnvEntry {
    pub name: String,

    /// `None` for a `cred` entry without a credential: the variable is undefined.
    #[serde(default)]
    pub value: Option<String>,

    #[serde(alias = "type", deserialize_with = "deser_env_entry_type")]
    pub type_: RedPropertyType,
}

/// The type of one environment variable entry.
///
/// Node-RED feeds the spelling to `evaluateNodeProperty`, which leaves a value it does not
/// recognise exactly as it is (`runtime/lib/flows/util.js`); the editor writes `"string"` for a
/// plain string, and that is that same case. Reading an unknown spelling as a plain string keeps
/// such an entry working instead of failing the whole environment.
fn deser_env_entry_type<'de, D>(deserializer: D) -> Result<RedPropertyType, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let spelling = String::deserialize(deserializer)?;
    Ok(RedPropertyType::from(&spelling).unwrap_or(RedPropertyType::Str))
}

/// Upstream `/^\${[^}]+}$/`: the value names a setting, `${NAME}`.
pub(crate) fn is_setting_ref(value: &str) -> bool {
    value
        .strip_prefix("${")
        .and_then(|v| v.strip_suffix('}'))
        .is_some_and(|name| !name.is_empty() && !name.contains('}'))
}

/// Give each `cred` entry of an `env` list its value from the credentials of its owner (upstream
/// `evaluateEnvProperties`). A `cred` entry then reads as a string.
pub fn resolve_cred_entries(env: &mut JsonValue, credentials: Option<&JsonValue>) {
    for entry in env.as_array_mut().into_iter().flatten() {
        if entry.get("type").and_then(JsonValue::as_str) != Some("cred") {
            continue;
        }
        let name = entry.get("name").and_then(JsonValue::as_str).unwrap_or_default();
        if let Some(value) = credentials.and_then(|c| c.get(name)) {
            let value = value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string());
            entry["value"] = JsonValue::String(value);
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct RedEnvStoreBuilder {
    parent: Option<WeakRedEnvs>,
    envs: HashMap<String, Variant>,
    node_scope: bool,
}

impl RedEnvStoreBuilder {
    /// The store of one node: `$parent.` lookups pass through it to the flow or group.
    pub fn node_scope(mut self) -> Self {
        self.node_scope = true;
        self
    }

    pub fn with_parent(mut self, parent: &RedEnvs) -> Self {
        self.parent = Some(parent.downgrade());
        self
    }

    pub fn load_json(mut self, jv: &JsonValue) -> Self {
        // Upstream `evaluateEnvProperties`: a `conf-type` value `${NAME}` is the setting `NAME` of
        // the flow (the id of a config node), any other `conf-type` value is the value itself.
        let mut jv = jv.clone();
        for entry in jv.as_array_mut().into_iter().flatten() {
            let is_ref = entry.get("value").and_then(JsonValue::as_str).is_some_and(is_setting_ref);
            if entry.get("type").and_then(JsonValue::as_str) == Some("conf-type") && is_ref {
                entry["type"] = JsonValue::from("env");
            }
        }
        if let Ok(mut entries) = Vec::<EnvEntry>::deserialize(&jv) {
            // Remove duplicated by name, only keep the last one
            entries = {
                let mut seen = HashSet::new();
                entries
                    .into_iter()
                    .rev()
                    .unique_by(|e| e.name.clone())
                    .filter(|e| seen.insert(e.name.clone()))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect()
            };

            let mut topo = TopologicalSorter::new();
            for entry in entries.iter() {
                topo.add_vertex(entry.name.as_str());
                if entry.type_ == RedPropertyType::Env
                    && let Some(value) = &entry.value
                {
                    topo.add_dep(entry.name.as_str(), value.as_str());
                }
            }
            let sorted_keys = topo.dependency_sort();

            for key in sorted_keys.iter() {
                if let Some(e) = entries.iter().find(|x| &x.name == key)
                    && let Some(value) = &e.value
                {
                    if let Ok(var) = self.evaluate(value, e.type_) {
                        self.envs.insert(e.name.clone(), var);
                    } else {
                        log::warn!("Failed to evaluate environment variable property: {e:?}");
                    }
                }
            }
        } else {
            log::warn!("Failed to parse environment variables: \n{}", serde_json::to_string_pretty(&jv).unwrap());
        }
        self
    }

    pub fn with_process_env(mut self) -> Self {
        for (k, v) in std::env::vars() {
            self.envs.insert(k, Variant::String(v));
        }
        self
    }

    pub fn extends(mut self, other_iter: impl IntoIterator<Item = (String, Variant)>) -> Self {
        for (k, v) in other_iter {
            self.envs.entry(k).or_insert(v);
        }
        self
    }

    pub fn extends_with(mut self, other: &RedEnvs) -> Self {
        for it in other.inner.envs.iter() {
            if !self.envs.contains_key(it.key()) {
                self.envs.insert(it.key().clone(), it.value().clone());
            }
        }
        self
    }

    pub fn update_with(mut self, other: &RedEnvs) -> Self {
        for guard in other.inner.envs.iter() {
            self.envs.insert(guard.key().clone(), guard.value().clone());
        }
        self
    }

    pub fn build(self) -> RedEnvs {
        let mut inner = RedEnvStore {
            parent: RwLock::new(self.parent),
            envs: DashMap::with_capacity(self.envs.len()),
            node_scope: self.node_scope,
        };
        inner.envs.extend(self.envs);

        RedEnvs { inner: Arc::new(inner) }
    }

    fn evaluate(&self, value: &str, type_: RedPropertyType) -> crate::Result<Variant> {
        match type_ {
            RedPropertyType::Str => Ok(Variant::String(value.into())),

            RedPropertyType::Num | RedPropertyType::Json => {
                let jv: serde_json::Value = serde_json::from_str(value)?;
                Ok(Variant::deserialize(jv)?)
            }

            RedPropertyType::Bool => Ok(Variant::Bool(value.trim_ascii().parse::<bool>()?)),

            RedPropertyType::Bin => {
                let jv: serde_json::Value = serde_json::from_str(value)?;
                let arr = Variant::deserialize(&jv)?;
                let bytes = arr
                    .to_bytes()
                    .ok_or(PnexFlowError::BadArgument("value"))
                    .with_context(|| format!("Expected an array of bytes, got: {value:?}"))?;
                Ok(Variant::Bytes(bytes))
            }

            #[cfg(feature = "jsonata")]
            RedPropertyType::Jsonata => {
                let expression = crate::runtime::jsonata::JsonataExpression::compile(value)?;
                let host = crate::runtime::jsonata::JsonataHost::default();
                Ok(expression.evaluate(None, &host)?.unwrap_or(Variant::Null))
            }

            #[cfg(not(feature = "jsonata"))]
            RedPropertyType::Jsonata => {
                Err(PnexFlowError::NotSupported("JSONata support is not compiled in".to_owned()).into())
            }

            RedPropertyType::Env => match self.normalized_and_get_existed(value) {
                Some(ev) => Ok(ev),
                _ => Err(PnexFlowError::BadArgument("value"))
                    .with_context(|| format!("Cannot found the environment variable: '{value}'")),
            },

            _ => Err(PnexFlowError::BadArgument("type_"))
                .with_context(|| format!("Unsupported environment varibale type: '{value}'")),
        }
    }

    fn get_existed(&self, env: &str) -> Option<Variant> {
        if let Some(value) = self.envs.get(env) {
            Some(value.clone())
        } else {
            self.parent.as_ref().and_then(|p| p.upgrade()).and_then(|p| p.evalute_env(env))
        }
    }

    fn normalized_and_get_existed(&self, value: &str) -> Option<Variant> {
        evaluate_env_expr(value, |name| self.get_existed(name))
    }
}

/// Upstream `evaluateEnvProperty`: `${NAME}` is the value of `NAME`, a text without `${...}` is a
/// name, and `${NAME}` in a longer text is replaced by the text of the value.
fn evaluate_env_expr(value: &str, get: impl Fn(&str) -> Option<Variant>) -> Option<Variant> {
    static SINGLE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\$\{([^}]+)\}$").expect("regex"));
    static ANY: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\$\{\S+\}").expect("regex"));
    static EACH: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\$\{([^}]+)\}").expect("regex"));
    if let Some(caps) = SINGLE.captures(value) {
        get(&caps[1])
    } else if !ANY.is_match(value) {
        get(value)
    } else {
        let text = EACH.replace_all(value, |caps: &regex::Captures| {
            get(&caps[1]).map(|v| env_value_to_text(&v)).unwrap_or_default()
        });
        Some(Variant::String(text.into_owned()))
    }
}

/// Render an environment variable value as text for `${VAR}` interpolation.
///
/// Only scalars have a textual form; an object, array or null is a configuration error, so it is
/// reported instead of being turned into a plausible-looking string.
fn env_value_to_text(value: &Variant) -> String {
    match value.to_string() {
        Ok(text) => text,
        Err(e) => {
            log::warn!("Cannot interpolate the environment variable value into a string: {value:?}: {e}");
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::RedEnvStoreBuilder;
    use crate::runtime::model::*;

    /// Upstream `evaluateEnvProperties`: a `conf-type` `${NAME}` is the setting `NAME` of the parent.
    #[test]
    fn conf_type_reads_the_setting_of_the_parent() {
        let flow = RedEnvStoreBuilder::default()
            .load_json(&json!([{"name": "BROKER", "value": "b1", "type": "conf-types"}]))
            .build();
        let json = json!([
            {"name": "CONF", "value": "${BROKER}", "type": "conf-type"},
            {"name": "PLAIN", "value": "b2", "type": "conf-type"}
        ]);
        let node = RedEnvStoreBuilder::default().with_parent(&flow).load_json(&json).build();
        assert_eq!(node.get_raw_env("CONF").unwrap().as_str().unwrap(), "b1");
        assert_eq!(node.get_raw_env("PLAIN").unwrap().as_str().unwrap(), "b2");
    }

    /// A22: upstream `evaluateEnvProperty`, with leading spaces and text around the names.
    #[test]
    fn env_expressions_as_upstream() {
        let envs = RedEnvStoreBuilder::default()
            .load_json(
                &json!([{"name": "FOO", "value": "foo", "type": "str"}, {"name": "N", "value": "1", "type": "num"}]),
            )
            .build();
        assert_eq!(envs.evalute_env("${FOO}").unwrap().as_str().unwrap(), "foo");
        assert_eq!(envs.evalute_env("FOO").unwrap().as_str().unwrap(), "foo");
        assert_eq!(envs.evalute_env("  ${FOO}").unwrap().as_str().unwrap(), "  foo");
        assert_eq!(envs.evalute_env("a${FOO}b${N}${NONE}").unwrap().as_str().unwrap(), "afoob1");
        assert!(envs.evalute_env("  FOO").is_none());
    }

    #[test]
    fn test_env_store_builder() {
        let json = json!([
            {
                "name": "FOO",
                "value": "foofoo",
                "type": "str"
            },
            {
                "name": "AGE",
                "value": "41",
                "type": "num"
            },
        ]);
        let global =
            RedEnvStoreBuilder::default().load_json(&json).extends([("FILE_SIZE".into(), Variant::from(123))]).build();
        assert_eq!(global.evalute_env("FOO").unwrap().as_str().unwrap(), "foofoo");
        assert_eq!(global.evalute_env("AGE").unwrap().as_i64().unwrap(), 41);

        let json = json!([
            {
                "name": "BAR",
                "value": "barbar",
                "type": "str"
            },
        ]);
        let flow = RedEnvStoreBuilder::default().with_parent(&global).load_json(&json).build();

        let json = json!([
            {
                "name": "MY_FOO",
                "value": "aaa",
                "type": "str"
            },
            {
                "name": "GLOBAL_FOO",
                "value": "FOO",
                "type": "env"
            },
            {
                "name": "PARENT_BAR",
                "value": "BAR",
                "type": "env"
            },
            {
                "name": "AGE",
                "value": "100",
                "type": "str"
            }
        ]);
        let node = RedEnvStoreBuilder::default().with_parent(&flow).load_json(&json).build();
        assert_eq!(node.evalute_env("MY_FOO").unwrap().as_str().unwrap(), "aaa");
        assert_eq!(node.evalute_env("${MY_FOO}").unwrap().as_str().unwrap(), "aaa");
        assert_eq!(node.evalute_env("GLOBAL_FOO").unwrap().as_str().unwrap(), "foofoo");
        assert_eq!(node.evalute_env("PARENT_BAR").unwrap().as_str().unwrap(), "barbar");
        assert_eq!(node.evalute_env("AGE").unwrap().as_str().unwrap(), "100");
        assert_eq!(node.evalute_env("FILE_SIZE").unwrap().as_i64().unwrap(), 123);

        // `env.get(name)` in the function node sandbox is a literal lookup (`Flow#getSetting` never
        // interpolates), so a `${}`-wrapped name is a miss even when the plain name resolves.
        assert_eq!(node.get_raw_env("MY_FOO").unwrap().as_str().unwrap(), "aaa");
        assert!(node.get_raw_env("${MY_FOO}").is_none());
    }

    #[cfg(feature = "jsonata")]
    #[test]
    fn test_env_store_jsonata_value() {
        let json = json!([
            {
                "name": "NOW",
                "value": "$millis()",
                "type": "jsonata"
            },
            {
                "name": "PLAIN",
                "value": "1 + 1",
                "type": "jsonata"
            }
        ]);
        let envs = RedEnvStoreBuilder::default().load_json(&json).build();
        assert!(envs.evalute_env("NOW").unwrap().is_number());
        assert_eq!(envs.evalute_env("PLAIN").unwrap().as_i64(), Some(2));
    }
}
