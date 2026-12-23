//! The form of a Connector (`docs/architecture/connectors.md` §3.3). It comes from the property
//! `connector` of the `registerType` calls. The Editor makes its form from the same data, and the
//! App must write the same properties.

use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Connector {
    /// The name of the service.
    pub name: String,
    /// The property that selects an item: `operation` or `trigger`. Empty for an Account.
    #[serde(default)]
    pub select: String,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub logins: Vec<Login>,
    #[serde(default)]
    pub settings: Vec<Setting>,
}

/// An Operation or a Trigger.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub info: String,
    /// The Operation gives a list, so it can have a limit.
    #[serde(default)]
    pub list: bool,
    #[serde(default)]
    pub fields: Vec<Input>,
    /// The seconds between two polls. `None`: the Trigger is a webhook.
    #[serde(default)]
    pub interval: Option<u64>,
    /// The label of the secret of the webhook.
    #[serde(default)]
    pub secret: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Input {
    pub name: String,
    pub label: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub placeholder: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Login {
    pub kind: String,
    pub label: String,
    /// The label of the credential `user`.
    #[serde(default)]
    pub user: Option<String>,
    /// The label of the credential `extra`.
    #[serde(default)]
    pub extra: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Setting {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub options: Vec<String>,
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Input {
    /// The property type of a value that is in the node.
    pub fn constant(&self) -> &'static str {
        match self.kind.as_str() {
            "number" => "num",
            "boolean" => "bool",
            "json" => "json",
            _ => "str",
        }
    }

    /// The values of the constant, when the user selects one. The first one is "no value".
    pub fn choices(&self) -> Vec<String> {
        let values = if self.kind == "boolean" { vec!["true".into(), "false".into()] } else { self.options.clone() };
        if values.is_empty() { values } else { [String::new()].into_iter().chain(values).collect() }
    }

    /// The type and the value of the field in `fields`, or those of a new field.
    pub fn value(&self, fields: &Value) -> (String, String) {
        let plain = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        match fields.get(&self.name).and_then(Value::as_object) {
            Some(own) => (text(own, "type").to_owned(), own.get("value").map(plain).unwrap_or_default()),
            None => (self.constant().to_owned(), self.default.as_ref().map(plain).unwrap_or_default()),
        }
    }
}

/// Whether a constant is what its type says. The runtime refuses the deploy of another one.
pub fn is_valid(kind: &str, value: &str) -> bool {
    match kind {
        _ if value.is_empty() => true,
        "num" => value.trim().parse::<f64>().is_ok(),
        "json" => serde_json::from_str::<Value>(value).is_ok(),
        _ => true,
    }
}

/// The values of the types that the user looked at, while the form shows the field.
pub type Seen = Map<String, Value>;

/// The value of a field after a change of its type, as in the Editor: the types with a list of
/// values keep their own, all the others share one.
pub fn change_type(input: &Input, seen: &mut Seen, (old, value): (&str, &str), new: &str) -> String {
    let choices = input.choices();
    let slot = |kind: &str| if !choices.is_empty() && kind == input.constant() { kind.to_owned() } else { "_".into() };
    seen.insert(slot(old), json!(value));
    match seen.get(&slot(new)).and_then(Value::as_str) {
        Some(value) => value.to_owned(),
        None if slot(new) != "_" && choices.iter().any(|c| c == value) => value.to_owned(),
        None => String::new(),
    }
}

impl Connector {
    pub fn is_account(&self) -> bool {
        self.select.is_empty()
    }

    /// The selected Operation or Trigger.
    pub fn item(&self, node: &Map<String, Value>) -> Option<&Item> {
        self.items.iter().find(|i| i.id == text(node, &self.select))
    }

    /// The name of a node that has no name of its own.
    pub fn label(&self, node: &Map<String, Value>) -> String {
        self.item(node).map_or_else(|| self.name.clone(), |item| format!("{}: {}", self.name, item.name))
    }

    /// The property types of a field. A Trigger has no Msg.
    pub fn types(&self, input: &Input) -> Vec<&'static str> {
        let runtime: &[&str] =
            if self.select == "trigger" { &["env"] } else { &["msg", "flow", "global", "jsonata", "env"] };
        [input.constant()].into_iter().chain(runtime.iter().copied()).collect()
    }

    pub fn login(&self, node: &Map<String, Value>) -> Option<&Login> {
        match text(node, "auth") {
            "" => self.logins.first(),
            kind => self.logins.iter().find(|l| l.kind == kind),
        }
    }

    /// The credentials that the form shows, with the labels that the Manifest gives.
    pub fn credentials(&self, node: &Map<String, Value>) -> Vec<(&'static str, Option<String>)> {
        if !self.is_account() {
            let secret = self.item(node).and_then(|item| item.secret.clone());
            return secret.map(|label| ("secret", Some(label))).into_iter().collect();
        }
        let Some(login) = self.login(node) else { return Vec::new() };
        let user = login.user.clone().map(|label| ("user", Some(label)));
        let extra = login.extra.clone().map(|label| ("extra", Some(label)));
        let keys: &[_] = match login.kind.as_str() {
            "none" => &[],
            "oauth2" | "client" => &["clientId", "clientSecret"],
            _ => &["token"],
        };
        user.into_iter().chain(keys.iter().map(|key| (*key, None))).chain(extra).collect()
    }

    /// Makes the properties that the form of the Editor writes. Until then, the draft keeps the
    /// fields of the other items, so they return when the user selects one again.
    pub fn finish(&self, node: &mut Map<String, Value>) {
        if self.is_account() {
            let kind = self.login(node).map(|l| l.kind.clone());
            if let Some(kind) = kind {
                node.insert("auth".into(), json!(kind));
            }
            let old = node.get("settings").cloned().unwrap_or_default();
            let settings: Map<_, _> = self
                .settings
                .iter()
                .map(|s| (s.name.clone(), s.value(&old).trim().to_owned()))
                .filter(|(_, value)| !value.is_empty())
                .map(|(name, value)| (name, json!(value)))
                .collect();
            node.insert("settings".into(), Value::Object(settings));
            return;
        }
        // The fields of an unknown item stay: the deploy gives the error.
        let Some(item) = self.item(node) else { return };
        let old = node.get("fields").cloned().unwrap_or_default();
        let fields: Map<_, _> = item
            .fields
            .iter()
            .map(|input| (input.name.clone(), input.value(&old)))
            .filter(|(_, (_, value))| !value.is_empty())
            .map(|(name, (kind, value))| (name, json!({"type": kind, "value": value})))
            .collect();
        let unused = if self.select == "trigger" {
            item.interval.is_none().then_some("interval")
        } else {
            (!item.list).then_some("limit")
        };
        node.insert("fields".into(), Value::Object(fields));
        node.entry("account").or_insert(json!(""));
        if let Some(key) = unused {
            node.insert(key.into(), json!(""));
        }
    }
}

impl Setting {
    pub fn value(&self, settings: &Value) -> String {
        let first = self.options.first().map(|first| if self.default.is_empty() { first } else { &self.default });
        let own = settings.get(&self.name).and_then(Value::as_str).filter(|v| !v.is_empty());
        own.or(first.map(String::as_str)).unwrap_or_default().to_owned()
    }
}

/// Changes one field of an Operation or of a Trigger.
pub fn set_input(node: &mut Map<String, Value>, name: &str, kind: &str, value: &str) {
    set_part(node, "fields", name, json!({"type": kind, "value": value}));
}

/// Changes one value of `fields` or of `settings`.
pub fn set_part(node: &mut Map<String, Value>, key: &str, name: &str, value: Value) {
    let part = node.entry(key).or_insert(json!({}));
    if !part.is_object() {
        *part = json!({});
    }
    part[name] = value;
}

/// The address that the service calls, from the settings of the runtime.
pub fn webhook_address(settings: &Value, origin: &str, id: &str) -> String {
    let root = settings["httpNodeRoot"].as_str().unwrap_or("/");
    let root = root.strip_prefix('/').unwrap_or(root);
    let root = root.strip_suffix('/').unwrap_or(root);
    let local = if root.is_empty() { origin.to_owned() } else { format!("{origin}/{root}") };
    let base = settings["connectorPublicUrl"].as_str().filter(|url| !url.is_empty()).unwrap_or(&local);
    format!("{}/connectors/webhook/{id}", base.strip_suffix('/').unwrap_or(base))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        serde_json::from_value(value).unwrap()
    }

    fn table() -> Connector {
        serde_json::from_value(json!({
            "name": "Table", "select": "operation",
            "items": [
                {"id": "row.list", "name": "List the rows", "info": "", "list": true, "fields": [
                    {"name": "table", "label": "Table", "in": "path", "type": "string", "required": true},
                    {"name": "order", "label": "Order", "in": "query", "type": "string", "options": ["asc", "desc"], "default": "asc"},
                    {"name": "all", "label": "All", "in": "query", "type": "boolean"}
                ]},
                {"id": "row.create", "name": "Create a row", "list": false, "fields": [
                    {"name": "table", "label": "Table", "type": "string", "required": true},
                    {"name": "row", "label": "Row", "type": "json", "required": true},
                    {"name": "size", "label": "Size", "type": "number", "default": 5}
                ]}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn the_fields_follow_the_operation() {
        let table = table();
        let node = map(json!({"operation": "row.list", "fields": {"table": {"type": "msg", "value": "topic"}}}));
        let item = table.item(&node).unwrap();
        let shown: Vec<_> = item.fields.iter().map(|f| (f.value(&node["fields"]), f.choices().len())).collect();
        let value = |kind: &str, value: &str| (kind.to_owned(), value.to_owned());
        assert_eq!(shown, [(value("msg", "topic"), 0), (value("str", "asc"), 3), (value("bool", ""), 3)]);
        assert_eq!(table.types(&item.fields[2]), ["bool", "msg", "flow", "global", "jsonata", "env"]);
        assert_eq!(table.label(&node), "Table: List the rows");
        assert!(table.item(&map(json!({"operation": "gone"}))).is_none());
    }

    #[test]
    fn another_operation_keeps_the_values_until_the_end() {
        let table = table();
        let mut node = map(json!({"operation": "row.list", "account": "a", "fields": {}, "limit": "10"}));
        set_input(&mut node, "table", "str", "T1");
        set_input(&mut node, "all", "bool", "true");
        node.insert("operation".into(), json!("row.create"));
        let mut back = node.clone();
        table.finish(&mut node);
        // The field with the same name keeps its value. An empty one is not there, a default value is.
        assert_eq!(
            Value::Object(node),
            json!({"operation": "row.create", "account": "a", "limit": "",
                   "fields": {"table": {"type": "str", "value": "T1"}, "size": {"type": "num", "value": "5"}}})
        );
        back.insert("operation".into(), json!("row.list"));
        table.finish(&mut back);
        assert_eq!(
            Value::Object(back),
            json!({"operation": "row.list", "account": "a", "limit": "10",
                   "fields": {"table": {"type": "str", "value": "T1"}, "order": {"type": "str", "value": "asc"},
                              "all": {"type": "bool", "value": "true"}}})
        );
        let mut gone = map(json!({"operation": "gone", "fields": {"x": {"type": "str", "value": "1"}}}));
        let old = gone.clone();
        table.finish(&mut gone);
        assert_eq!(gone, old);
    }

    #[test]
    fn a_new_type_takes_the_value_as_in_the_editor() {
        let table = table();
        let (text, order) = (&table.items[0].fields[0], &table.items[0].fields[1]);
        let mut seen = Seen::new();
        assert_eq!(change_type(text, &mut seen, ("str", "payload"), "msg"), "payload");
        let mut seen = Seen::new();
        assert_eq!(change_type(order, &mut seen, ("str", "desc"), "msg"), "");
        assert_eq!(change_type(order, &mut seen, ("msg", "topic"), "flow"), "topic");
        assert_eq!(change_type(order, &mut seen, ("flow", "topic"), "str"), "desc");
        assert_eq!(change_type(order, &mut Seen::new(), ("msg", "topic"), "str"), "");
    }

    #[test]
    fn a_login_shows_its_credentials_only() {
        let account: Connector = serde_json::from_value(json!({
            "name": "S",
            "logins": [
                {"kind": "basic", "label": "Key", "user": "Email"},
                {"kind": "bearer", "label": "Token", "user": null},
                {"kind": "oauth2", "label": "OAuth2"},
                {"kind": "client", "label": "App", "extra": "Developer token"},
                {"kind": "none", "label": "No login"}
            ],
            "settings": [
                {"name": "site", "label": "Site", "default": "", "server": false},
                {"name": "region", "label": "Region", "default": "", "options": ["us", "eu"]}
            ]
        }))
        .unwrap();
        let keys = |auth: &str| account.credentials(&map(json!({ "auth": auth })));
        assert_eq!(keys("basic"), [("user", Some("Email".to_owned())), ("token", None)]);
        assert_eq!(keys("bearer"), [("token", None)]);
        assert_eq!(keys("oauth2"), [("clientId", None), ("clientSecret", None)]);
        let extra = ("extra", Some("Developer token".to_owned()));
        assert_eq!(keys("client"), [("clientId", None), ("clientSecret", None), extra]);
        assert_eq!(keys("none"), []);
        let mut node = map(json!({"name": "", "auth": "bearer", "settings": {"site": " a "}}));
        account.finish(&mut node);
        assert_eq!(
            Value::Object(node),
            json!({"name": "", "auth": "bearer", "settings": {"site": "a", "region": "us"}})
        );
    }

    #[test]
    fn a_trigger_has_an_interval_or_an_address() {
        let hooks: Connector = serde_json::from_value(json!({
            "name": "S", "select": "trigger",
            "items": [
                {"id": "poll", "name": "New row", "fields": [], "interval": 60, "secret": null},
                {"id": "hook", "name": "Event", "fields": [], "interval": null, "secret": "Signing secret"}
            ]
        }))
        .unwrap();
        let mut node = map(json!({"trigger": "hook", "account": "a", "fields": {}, "interval": "30"}));
        assert_eq!(hooks.credentials(&node), [("secret", Some("Signing secret".to_owned()))]);
        hooks.finish(&mut node);
        assert_eq!(node["interval"], "");
        assert!(hooks.credentials(&map(json!({"trigger": "poll"}))).is_empty());
        let address = |settings: Value| webhook_address(&settings, "http://h:1", "n");
        assert_eq!(address(json!({"httpNodeRoot": "/"})), "http://h:1/connectors/webhook/n");
        assert_eq!(address(json!({"httpNodeRoot": "/api/"})), "http://h:1/api/connectors/webhook/n");
        assert_eq!(
            address(json!({"httpNodeRoot": "/api", "connectorPublicUrl": "https://p/x/"})),
            "https://p/x/connectors/webhook/n"
        );
    }

    #[test]
    fn a_bad_constant_shows() {
        assert!(is_valid("num", "1.5") && is_valid("json", "{\"a\":1}") && is_valid("msg", "{") && is_valid("num", ""));
        assert!(!is_valid("num", "ten") && !is_valid("json", "{"));
    }
}
