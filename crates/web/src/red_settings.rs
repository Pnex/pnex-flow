//! The Node-RED settings of the admin and editor API (upstream `settings.js`), read from the
//! `[web]` table of the PNeX Flow configuration with the Node-RED property names
//! (`httpAdminRoot`, `disableEditor`, `editorTheme`, `diagnostics`, `runtimeState`, ...).

use serde_json::{Map, Value};

/// The settings of the admin API, as the `[web]` table gives them.
#[derive(Debug, Clone, Default)]
pub struct RedSettings(pub Value);

impl RedSettings {
    /// The `[web]` table of the configuration, or no settings.
    pub fn from_config(cfg: &config::Config) -> pnex_flow_core::Result<Self> {
        match cfg.get::<Value>("web") {
            Ok(value @ Value::Object(_)) => Ok(Self(value)),
            Ok(_) | Err(config::ConfigError::NotFound(_)) => Ok(Self(Value::Object(Map::new()))),
            Err(e) => Err(e.into()),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    fn flag(&self, key: &str) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    /// Upstream `httpAdminRoot`: `None` when it is `false` (no admin API), else the root with a
    /// leading and a trailing `/` (upstream `formatRoot`).
    pub fn admin_root(&self) -> Option<String> {
        match self.get("httpAdminRoot") {
            Some(Value::Bool(false)) => None,
            Some(Value::String(root)) if !root.is_empty() => Some(format_root(root)),
            // Upstream `httpAdminRoot || httpRoot || "/"`.
            _ => match self.get("httpRoot") {
                Some(Value::String(root)) if !root.is_empty() => Some(format_root(root)),
                _ => Some("/".to_owned()),
            },
        }
    }

    /// Upstream `httpNodeRoot`, formatted: `false` when there are no node routes.
    pub fn node_root(&self) -> Value {
        pnex_flow_core::runtime::http_node::node_root(&self.0).map(Value::from).unwrap_or(Value::Bool(false))
    }

    pub fn disable_editor(&self) -> bool {
        self.flag("disableEditor")
    }

    /// `diagnostics.enabled`: on unless it is `false`.
    pub fn diagnostics_enabled(&self) -> bool {
        self.get("diagnostics").and_then(|d| d.get("enabled")) != Some(&Value::Bool(false))
    }

    /// `runtimeState.enabled`: off unless it is `true`.
    pub fn runtime_state_enabled(&self) -> bool {
        self.get("runtimeState").and_then(|d| d.get("enabled")) == Some(&Value::Bool(true))
    }

    /// `webSocketKeepAliveTime` in milliseconds (default 15000).
    pub fn keep_alive_ms(&self) -> u64 {
        self.get("webSocketKeepAliveTime").and_then(Value::as_u64).filter(|ms| *ms > 0).unwrap_or(15000)
    }

    /// `apiMaxLength` in bytes (default `5mb`), with the units of the `bytes` package.
    pub fn api_max_length(&self) -> usize {
        pnex_flow_core::runtime::http_node::api_max_length(&self.0)
    }

    /// The `editorTheme` object, or an empty one.
    pub fn editor_theme(&self) -> Value {
        self.get("editorTheme").filter(|t| t.is_object()).cloned().unwrap_or_else(|| Value::Object(Map::new()))
    }

    /// `editorTheme.codeEditor.lib`: `monaco` when not set, `basic` when unknown (upstream theme.init).
    pub fn code_editor_lib(&self) -> &'static str {
        match self.editor_theme().pointer("/codeEditor/lib").and_then(Value::as_str) {
            None | Some("monaco") | Some("") => "monaco",
            Some("ace") => "ace",
            Some(_) => "basic",
        }
    }
}

pub use pnex_flow_core::runtime::http_node::format_root;

/// Upstream `extend(target, source)` of `admin/settings.js`: a scalar or an array of `source`
/// replaces the one of `target`, `null` deletes it, an object is merged.
pub fn extend(target: &mut Value, source: &Value) {
    let (Some(target), Some(source)) = (target.as_object_mut(), source.as_object()) else {
        return;
    };
    for (key, value) in source {
        match value {
            Value::Null => {
                target.shift_remove(key);
            }
            Value::Object(_) => match target.get_mut(key) {
                Some(existing) if existing.is_object() => extend(existing, value),
                _ => {
                    target.insert(key.clone(), value.clone());
                }
            },
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roots_and_sizes() {
        assert_eq!(format_root("adminPath"), "/adminPath/");
        assert_eq!(format_root("/adminPath/"), "/adminPath/");
        assert_eq!(RedSettings(json!({"httpAdminRoot": false})).admin_root(), None);
        assert_eq!(RedSettings(json!({"httpNodeRoot": false})).node_root(), json!(false));
        assert_eq!(RedSettings(json!({"httpNodeRoot": "api"})).node_root(), json!("/api/"));
    }

    #[test]
    fn extend_merges_and_deletes() {
        let mut target = json!({"a": 1, "b": {"c": 2, "d": 3}, "e": 4});
        extend(&mut target, &json!({"b": {"c": 5}, "e": null, "f": [1]}));
        assert_eq!(target, json!({"a": 1, "b": {"c": 5, "d": 3}, "f": [1]}));
    }
}
