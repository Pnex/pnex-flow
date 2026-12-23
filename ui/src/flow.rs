//! The flows of the Admin API as the App edits them. The nodes stay raw JSON,
//! so a deploy never loses a property that the App does not know. As in
//! Node-RED, `x` and `y` are the centre of a node.

use crate::connector::Connector;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::rc::Rc;

pub const NODE_W: f64 = 184.0;
/// The width of a port of a subflow.
const PORT_W: f64 = 88.0;
const NODE_H: f64 = 48.0;
const PORT_PITCH: f64 = 20.0;
pub const GRID: f64 = 20.0;
pub const ZOOM_MIN: f64 = 0.4;
pub const ZOOM_MAX: f64 = 2.0;

/// The flow id of the page address that asks for a new flow.
pub const NEW_FLOW: &str = "new";

/// The properties that the canvas owns, and the new credentials: the JSON form does not show them.
const CANVAS_KEYS: [&str; 8] = ["id", "type", "z", "g", "x", "y", "wires", "credentials"];

/// The same for a node or a flow of the type `kind`: the ports of a subflow and the box of a group are on the canvas.
fn canvas_keys(kind: &str) -> impl Iterator<Item = &'static str> + Clone + use<> {
    let own: &[&str] = match kind {
        "subflow" => &["in", "out", "status"],
        "group" => &["nodes", "w", "h"],
        _ => &[],
    };
    CANVAS_KEYS.iter().chain(own).copied()
}

/// A node type, from the `registerType` call of its editor file.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct NodeDef {
    #[serde(rename = "type")]
    pub kind: String,
    /// The name in the palette. Without it, the App shows the type.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub inputs: usize,
    #[serde(default)]
    pub outputs: usize,
    #[serde(default)]
    pub defaults: Map<String, Value>,
    /// The properties that hold the id of a configuration node, with its type.
    #[serde(default)]
    pub config: Map<String, Value>,
    /// The credentials with their type, `text` or `password`.
    #[serde(default)]
    pub credentials: Map<String, Value>,
    /// The properties in the order of the form of the Editor.
    #[serde(default)]
    pub order: Vec<String>,
    /// The labels of the properties, from the form of the Editor in the language of the user.
    #[serde(default)]
    pub labels: HashMap<String, String>,
    /// The properties with a fixed list of values: each value with its label.
    #[serde(default)]
    pub choices: HashMap<String, Vec<(String, String)>>,
    /// The example or the default value that the form shows in an empty field.
    #[serde(default)]
    pub placeholders: HashMap<String, String>,
    /// The properties with a field of several lines in the form.
    #[serde(default)]
    pub long: Vec<String>,
    /// The words of the rules of `switch` and `change`.
    #[serde(default)]
    pub words: HashMap<String, String>,
    /// The data of the form of a Connector.
    #[serde(default)]
    pub connector: Option<Rc<Connector>>,
}

impl NodeDef {
    /// The name of the type for the user.
    pub fn title(&self) -> &str {
        if self.label.is_empty() { &self.kind } else { &self.label }
    }
}

/// How the form shows a property. It follows the value, so the form never changes its JSON type.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text,
    /// A string of several lines: code, a template, a description.
    LongText,
    Password,
    Number,
    Bool,
    /// The id of a configuration node of the type `kind`.
    Config {
        kind: String,
        nodes: Vec<ConfigNode>,
    },
    /// One of a fixed list of values, each with its label.
    Choice(Vec<(String, String)>),
    /// The ids of flow nodes of one type: each node that the user can select, with its name.
    Nodes(Vec<(String, String)>),
    /// A list with an object for each row.
    Rows(Rows),
    /// A list, an object or `null`.
    Json,
}

/// The lists that the form shows as a table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rows {
    Switch,
    Change,
    Env,
}

/// A cell of a row. `word` is the key of its label in `NodeDef::words`.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub key: &'static str,
    pub word: &'static str,
    pub kind: ColumnKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColumnKind {
    Text,
    Flag,
    /// The values, then the one of a new row.
    Choice(&'static [&'static str], &'static str),
}

const COMPARE_TYPES: &[&str] = &["msg", "flow", "global", "str", "num", "jsonata", "env", "prev"];
const COUNT_TYPES: &[&str] = &["flow", "global", "num", "jsonata", "env"];
const VALUE_TYPES: &[&str] = &["string", "number", "boolean", "array", "buffer", "object", "json", "undefined", "null"];
const PLACE_TYPES: &[&str] = &["msg", "flow", "global"];
const SET_TYPES: &[&str] = &["msg", "flow", "global", "str", "num", "bool", "json", "bin", "date", "jsonata", "env"];
const SEARCH_TYPES: &[&str] = &["msg", "flow", "global", "str", "re", "num", "bool", "env"];
const REPLACE_TYPES: &[&str] = &["msg", "flow", "global", "str", "num", "bool", "json", "bin", "env"];
const ENV_TYPES: &[&str] = &["str", "num", "bool", "json", "bin", "env", "cred", "jsonata"];

/// The mark of a saved password, as in the Editor: the runtime keeps the value that it has.
pub const SAVED_SECRET: &str = "__PWRD__";

/// The values of a property that gives the type of another one. The Editor has them in its scripts.
fn type_values(kind: &str, key: &str) -> Option<&'static [&'static str]> {
    Some(match (kind, key) {
        ("switch", "propertyType") => &["msg", "flow", "global", "jsonata", "env"],
        ("inject", "payloadType") => {
            &["flow", "global", "str", "num", "bool", "json", "bin", "date", "jsonata", "env", "msg"]
        }
        ("debug", "targetType") => &["msg", "full", "jsonata"],
        ("debug", "statusType") => &["auto", "msg", "jsonata", "counter"],
        ("template", "fieldType") => PLACE_TYPES,
        ("trigger", "op1type") => &["flow", "global", "str", "num", "bool", "json", "bin", "date", "env", "pay", "nul"],
        ("trigger", "op2type") => {
            &["flow", "global", "str", "num", "bool", "json", "bin", "date", "env", "pay", "payl", "nul"]
        }
        ("sort", "targetType") => &["msg", "seq"],
        ("sort", "msgKeyType") => &["elem", "jsonata"],
        ("sort", "seqKeyType") => &["msg", "jsonata"],
        ("split", "spltType") => &["str", "bin", "len"],
        ("join", "propertyType") => &["msg", "full"],
        ("join", "joinerType") => &["str", "bin"],
        ("join", "reduceInitType") => {
            &["flow", "global", "str", "num", "bool", "json", "bin", "date", "jsonata", "env"]
        }
        ("file" | "file in", "filenameType") => &["str", "msg", "jsonata", "env"],
        ("ai chat" | "ai agent", "promptType" | "systemType") | ("ai agent", "sessionType") => {
            &["msg", "flow", "global", "str", "env", "jsonata"]
        }
        ("ai chat", "imagesType") => &["msg", "flow", "global", "jsonata"],
        ("ai embedding", "inputType") | ("postgres" | "mysql" | "redis" | "mongodb", "paramsType") => {
            &["msg", "flow", "global", "json", "jsonata"]
        }
        ("http request", "authType") => &["", "basic", "digest", "bearer"],
        _ => return None,
    })
}

/// Changes a property of a draft, and those that the Editor changes with it.
pub fn set_field(draft: &mut Map<String, Value>, kind: &str, key: &str, value: Value) {
    match (kind, key) {
        // Each rule has its output.
        ("switch", "rules") => _ = draft.insert("outputs".into(), value.as_array().map_or(0, Vec::len).into()),
        ("debug", "targetType") => {
            let old = draft.get("complete").and_then(Value::as_str).unwrap_or("false");
            let complete = match (value.as_str(), old) {
                (Some("full"), _) => "true",
                (Some("msg"), "true" | "false") => "payload",
                (_, "true" | "false") => "",
                (_, old) => old,
            };
            draft.insert("complete".into(), json!(complete));
        }
        _ => {}
    }
    draft.insert(key.to_owned(), value);
}

/// A change of the order of the rows. The outputs of a `switch` follow it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowMove {
    Remove(usize),
    Up(usize),
}
const OPERATORS: &[&str] = &[
    "eq",
    "neq",
    "lt",
    "lte",
    "gt",
    "gte",
    "hask",
    "btwn",
    "cont",
    "regex",
    "true",
    "false",
    "null",
    "nnull",
    "istype",
    "empty",
    "nempty",
    "head",
    "index",
    "tail",
    "jsonata_exp",
    "else",
];

impl Rows {
    fn of(kind: &str, key: &str, value: &Value) -> Option<Self> {
        let rows = match (kind, key) {
            ("switch", "rules") => Self::Switch,
            ("change", "rules") => Self::Change,
            (_, "env") => Self::Env,
            _ => return None,
        };
        value.as_array().is_some_and(|all| all.iter().all(Value::is_object)).then_some(rows)
    }

    /// The cells of a row: they follow its operator, as in the Editor.
    pub fn columns(self, row: &Value) -> Vec<Column> {
        use ColumnKind::{Choice, Flag, Text};
        let column = |key, word, kind| Column { key, word, kind };
        let typed =
            |value, kind_key, word, types, new| [column(kind_key, word, Choice(types, new)), column(value, word, Text)];
        let op = text(row, "t");
        let mut all = Vec::new();
        match self {
            Self::Switch => {
                all.push(column("t", "rule", Choice(OPERATORS, "eq")));
                match op {
                    "true" | "false" | "null" | "nnull" | "empty" | "nempty" | "else" => {}
                    "btwn" | "index" => {
                        all.extend(typed("v", "vt", "", COMPARE_TYPES, "num"));
                        all.extend(typed("v2", "v2t", "and", COMPARE_TYPES, "num"));
                    }
                    "head" | "tail" => all.extend(typed("v", "vt", "", COUNT_TYPES, "num")),
                    "istype" => all.push(column("vt", "", Choice(VALUE_TYPES, "string"))),
                    "jsonata_exp" => all.extend(typed("v", "vt", "", &["jsonata"], "jsonata")),
                    _ => all.extend(typed("v", "vt", "", COMPARE_TYPES, "str")),
                }
                if op == "regex" {
                    all.push(column("case", "ignorecase", Flag));
                }
            }
            Self::Change => {
                all.push(column("t", "rule", Choice(&["set", "change", "delete", "move"], "set")));
                all.extend(typed("p", "pt", "", PLACE_TYPES, "msg"));
                match op {
                    "set" => {
                        all.extend(typed("to", "tot", "toValue", SET_TYPES, "str"));
                        all.push(column("dc", "deepCopy", Flag));
                    }
                    "change" => {
                        all.extend(typed("from", "fromt", "search", SEARCH_TYPES, "str"));
                        all.extend(typed("to", "tot", "replace", REPLACE_TYPES, "str"));
                    }
                    "move" => all.extend(typed("to", "tot", "to", PLACE_TYPES, "msg")),
                    _ => {}
                }
            }
            Self::Env => {
                all.push(column("name", "name", Text));
                all.push(column("type", "type", Choice(ENV_TYPES, "str")));
                // The value of a credential is not in the flows: it has its own field.
                if !is_secret(row) {
                    all.push(column("value", "value", Text));
                }
            }
        }
        all
    }

    pub fn new_row(self) -> Value {
        match self {
            Self::Switch => json!({"t": "eq", "v": "", "vt": "str"}),
            Self::Change => json!({"t": "set", "p": "payload", "pt": "msg", "to": "", "tot": "str"}),
            Self::Env => json!({"name": "", "value": "", "type": "str"}),
        }
    }

    /// Changes a cell. A new operator removes the cells that it does not have and adds its own.
    pub fn set(self, row: &mut Value, key: &str, value: Value) {
        row[key] = value;
        if key == "t" {
            let columns = self.columns(row);
            let Some(row) = row.as_object_mut() else { return };
            row.retain(|k, _| columns.iter().any(|c| c.key == k));
            for column in &columns {
                match &column.kind {
                    ColumnKind::Text => _ = row.entry(column.key).or_insert(json!("")),
                    ColumnKind::Choice(values, new) => {
                        let known = row.get(column.key).and_then(Value::as_str).is_some_and(|v| values.contains(&v));
                        if !known {
                            row.insert(column.key.into(), json!(new));
                        }
                    }
                    ColumnKind::Flag => {}
                }
            }
        }
        if self == Self::Env && key == "type" {
            // A secret must not stay in the flows, and a mark is not a value.
            if is_secret(row) {
                row.as_object_mut().map(|row| row.remove("value"));
            } else if row.get("value").is_none_or(|v| v == SAVED_SECRET) {
                row["value"] = json!("");
            }
        }
        if self == Self::Switch && row["t"] == "istype" {
            row["v"] = row["vt"].clone();
        }
    }
}

fn is_secret(row: &Value) -> bool {
    text(row, "type") == "cred"
}

/// The environment variables of a node that are credentials.
fn secret_names(node: &Value) -> Vec<String> {
    let rows = node["env"].as_array().into_iter().flatten();
    rows.filter(|row| is_secret(row)).map(|row| text(row, "name").to_owned()).filter(|n| !n.trim().is_empty()).collect()
}

/// Whether the node of this type can have environment variables with a credential.
pub fn has_env(kind: &str) -> bool {
    matches!(kind, "tab" | "subflow" | "group" | "global-config") || kind.starts_with("subflow:")
}

/// The names of the saved secrets, from the answer of `GET /credentials/{type}/{id}`.
pub fn saved_secrets(kind: &str, answer: &Map<String, Value>) -> Vec<String> {
    if kind == "global-config" {
        let map = answer.get("map").and_then(Value::as_object).into_iter().flatten();
        return map.filter(|(k, v)| !k.starts_with("has_") && **v != "").map(|(k, _)| k.clone()).collect();
    }
    answer.iter().filter(|(_, v)| **v == true).filter_map(|(k, _)| k.strip_prefix("has_")).map(str::to_owned).collect()
}

/// The new secrets of the environment variables, for the next deploy.
pub fn env_secrets(flows: &[Value], id: &str) -> Map<String, Value> {
    let mut all = credentials(flows, id);
    match find(flows, id).map(|v| text(v, "type")) {
        Some("global-config") => {
            let map = all.remove("map").and_then(|m| m.as_object().cloned()).unwrap_or_default();
            map.into_iter().filter(|(k, _)| !k.starts_with("has_")).collect()
        }
        Some(kind) if has_env(kind) => all,
        _ => Map::new(),
    }
}

/// Whether the environment variables of a node, or of its new properties, have a secret.
pub fn has_secret(flows: &[Value], id: &str, draft: &str) -> bool {
    let draft = serde_json::from_str::<Value>(draft).unwrap_or_default();
    [find(flows, id), Some(&draft)].into_iter().flatten().any(|node| !secret_names(node).is_empty())
}

/// Sets the secrets for the next deploy. The runtime forgets those of a subflow and of
/// `global-config` that are not in it, so all of them are here, the saved ones as a mark.
pub fn set_env_secrets(flows: &mut [Value], id: &str, saved: &[String], typed: &Map<String, Value>) {
    let pending = env_secrets(flows, id);
    let Some(node) = find_mut(flows, id).filter(|n| has_env(text(n, "type"))) else { return };
    let names = secret_names(node);
    let typed: Map<_, _> =
        typed.iter().filter(|(k, _)| names.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    if typed.is_empty()
        && pending.is_empty()
        && names.iter().all(|n| saved.contains(n))
        && saved.iter().all(|n| names.contains(n))
    {
        return;
    }
    let is_global = text(node, "type") == "global-config";
    let mut all = Map::new();
    for name in &names {
        let old = pending.get(name).cloned();
        let mark = if saved.contains(name) { SAVED_SECRET } else { "" };
        let value = typed.get(name).cloned().or(old).unwrap_or_else(|| json!(mark));
        if is_global {
            all.insert(format!("has_{name}"), json!(value != ""));
        }
        all.insert(name.clone(), value);
    }
    if is_global {
        node["credentials"] = json!({ "map": all });
    } else {
        // An empty value deletes the secret.
        for gone in saved.iter().chain(pending.keys()).filter(|n| !names.contains(n)) {
            all.insert(gone.clone(), json!(""));
        }
        node["credentials"] = Value::Object(all);
    }
}

/// Gives a new secret to the new name of its variable. A name that another variable has keeps its own secret.
pub fn rename_secret(
    typed: &mut Map<String, Value>,
    pending: &Map<String, Value>,
    old: &str,
    new: &str,
    others: &[&str],
) {
    if old == new || others.contains(&old) || others.contains(&new) {
        return;
    }
    if let Some(secret) = typed.remove(old).or_else(|| pending.get(old).cloned()) {
        typed.insert(new.to_owned(), secret);
    }
}

/// The output of a `switch` follows its rule, with its wires.
pub fn move_output(flows: &mut [Value], id: &str, row: RowMove) {
    match row {
        RowMove::Remove(port) => remove_output(flows, id, port),
        RowMove::Up(port) => raise_output(flows, id, port),
    }
}

/// The wires from the outputs of the nodes to the ports of their subflow.
fn port_wires_mut(flows: &mut [Value]) -> impl Iterator<Item = &mut Value> {
    let subflows = flows.iter_mut().filter(|v| text(v, "type") == "subflow").filter_map(Value::as_object_mut);
    let ports = subflows.flatten().flat_map(|(key, value)| match (key.as_str(), value) {
        ("out", Value::Array(out)) => out.iter_mut().collect::<Vec<_>>(),
        ("status", status) => vec![status],
        _ => Vec::new(),
    });
    ports.filter_map(|p| p.get_mut("wires")?.as_array_mut()).flatten()
}

fn raise_output(flows: &mut [Value], id: &str, port: usize) {
    let Some(Value::Array(wires)) = find_mut(flows, id).and_then(|n| n.get_mut("wires")).filter(|_| port > 0) else {
        return;
    };
    // The output of a new rule is not there yet.
    if wires.len() <= port {
        wires.resize(port + 1, json!([]));
    }
    wires.swap(port - 1, port);
    for wire in port_wires_mut(flows).filter(|w| text(w, "id") == id) {
        let old = wire_end(wire).1;
        if old == port {
            wire["port"] = json!(port - 1);
        } else if old == port - 1 {
            wire["port"] = json!(port);
        }
    }
}

/// Removes an output of a node with its wires. The outputs after it keep theirs.
fn remove_output(flows: &mut [Value], id: &str, port: usize) {
    if let Some(Value::Array(wires)) = find_mut(flows, id).and_then(|n| n.get_mut("wires"))
        && port < wires.len()
    {
        wires.remove(port);
    } else {
        return;
    }
    // A subflow keeps the wires to its own ports.
    retain_port_wires(flows, |input, w| input || text(w, "id") != id || wire_end(w).1 != port);
    for wire in port_wires_mut(flows).filter(|w| text(w, "id") == id) {
        let old = wire_end(wire).1;
        if old > port {
            wire["port"] = json!(old - 1);
        }
    }
}

/// A configuration node, such as an MQTT broker: it has no place on the canvas.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigNode {
    pub id: String,
    pub kind: String,
    pub name: String,
    /// The number of nodes that refer to it.
    pub users: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub kind: FieldKind,
}

const LONG_TEXT: [&str; 10] =
    ["func", "initialize", "finalize", "template", "info", "certdata", "keydata", "cadata", "p12data", "creds"];

/// The credentials of a node type. A certificate needs its lines, so it is not in a field of one line.
pub fn credential_fields(def: Option<&NodeDef>) -> Vec<Field> {
    def.iter()
        .flat_map(|d| &d.credentials)
        .filter_map(|(key, kind)| {
            let kind = match kind.as_str()? {
                _ if LONG_TEXT.contains(&key.as_str()) => FieldKind::LongText,
                "text" => FieldKind::Text,
                "password" => FieldKind::Password,
                _ => return None,
            };
            Some(Field { key: key.clone(), kind })
        })
        .collect()
}

/// The new credentials of a node, for the next deploy. The runtime keeps those that are not here.
pub fn credentials(flows: &[Value], id: &str) -> Map<String, Value> {
    find(flows, id).and_then(|n| n["credentials"].as_object()).cloned().unwrap_or_default()
}

pub fn set_credentials(flows: &mut [Value], id: &str, new: Map<String, Value>) {
    if let Some(Value::Object(node)) = find_mut(flows, id).filter(|_| !new.is_empty())
        && let Value::Object(all) = node.entry("credentials").or_insert(json!({}))
    {
        all.extend(new);
    }
}

/// Removes the credentials that a deploy sent. Those that changed during the deploy stay.
pub fn forget_credentials(flows: &mut [Value], sent: &[Value]) {
    for node in flows.iter_mut().filter_map(Value::as_object_mut) {
        let id = node.get("id").and_then(Value::as_str).unwrap_or_default();
        if node.contains_key("credentials")
            && find(sent, id).is_some_and(|s| s.get("credentials") == node.get("credentials"))
        {
            node.remove("credentials");
        }
    }
}

/// A property that the form of the Editor does not show.
fn is_internal(kind: &str, key: &str, value: &Value) -> bool {
    match (kind, key) {
        // One for each rule.
        ("switch", "outputs") => true,
        ("global-config", "modules") => true,
        // The only rule of an old `change`.
        ("change", "action" | "property" | "from" | "to" | "reg") => *value == "" || *value == false,
        _ => false,
    }
}

/// The form of a node: its own properties, then those of its type that it does not have.
pub fn fields(flows: &[Value], id: &str, def: Option<&NodeDef>) -> Vec<Field> {
    let node = find(flows, id).and_then(Value::as_object).cloned().unwrap_or_default();
    let node_kind = find(flows, id).map_or("", |v| text(v, "type"));
    let hidden = canvas_keys(node_kind);
    let mut all = node;
    if let Some(def) = def {
        for (key, value) in def.defaults.iter().chain(def.config.iter().map(|(k, _)| (k, &Value::Null))) {
            all.entry(key.clone()).or_insert(value.clone());
        }
    }
    if has_env(node_kind) {
        all.entry("env").or_insert(json!([]));
    }
    let place = |key: &str| def.and_then(|d| d.order.iter().position(|k| k == key)).unwrap_or(usize::MAX);
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(key, _)| place(key));
    all.into_iter()
        .filter(|(key, value)| !hidden.clone().any(|k| k == key) && !is_internal(node_kind, key, value))
        .map(|(key, value)| {
            let config = def.and_then(|d| d.config.get(&key)).and_then(Value::as_str);
            let kind = match (&value, config) {
                (Value::String(_) | Value::Null, Some(kind)) => {
                    let nodes = config_nodes(flows).into_iter().filter(|n| n.kind == kind).collect();
                    FieldKind::Config { kind: kind.to_owned(), nodes }
                }
                (Value::Array(_), Some(kind)) if flow_nodes_type(kind).is_some() => {
                    FieldKind::Nodes(flow_nodes(flows, id, flow_nodes_type(kind).unwrap_or_default()))
                }
                (Value::String(_), _) if type_values(node_kind, &key).is_some() => {
                    let values = type_values(node_kind, &key).unwrap_or_default();
                    FieldKind::Choice(values.iter().map(|v| ((*v).to_owned(), (*v).to_owned())).collect())
                }
                (Value::String(s), _)
                    if s.contains('\n')
                        || LONG_TEXT.contains(&key.as_str())
                        || def.is_some_and(|d| d.long.contains(&key)) =>
                {
                    FieldKind::LongText
                }
                (Value::String(_), _) => match def.and_then(|d| d.choices.get(&key)) {
                    Some(choices) => FieldKind::Choice(choices.clone()),
                    None => FieldKind::Text,
                },
                (Value::Number(_), _) => FieldKind::Number,
                (Value::Bool(_), _) => FieldKind::Bool,
                _ => Rows::of(node_kind, &key, &value).map_or(FieldKind::Json, FieldKind::Rows),
            };
            Field { key, kind }
        })
        .collect()
}

/// The type of the nodes in a property such as `ai tool[]`. The wires of the `link` nodes go in two
/// directions, and `*[]` is all nodes: they stay JSON.
fn flow_nodes_type(kind: &str) -> Option<&str> {
    kind.strip_suffix("[]").filter(|kind| *kind != "*" && !kind.starts_with("link "))
}

/// The nodes of the type `kind` that the node `id` can use: not those in another subflow.
fn flow_nodes(flows: &[Value], id: &str, kind: &str) -> Vec<(String, String)> {
    let z = find(flows, id).map_or("", |v| text(v, "z"));
    let near = |v: &&Value| text(v, "z") == z || find(flows, text(v, "z")).is_some_and(|f| text(f, "type") == "tab");
    let nodes = flows.iter().filter(|v| text(v, "type") == kind).filter(near);
    let name =
        |v: &Value| ["name", "tool", "id"].into_iter().map(|k| text(v, k)).find(|n| !n.is_empty()).map(str::to_owned);
    nodes.map(|v| (text(v, "id").to_owned(), name(v).unwrap_or_default())).collect()
}

/// The configuration nodes, by type then name.
pub fn config_nodes(flows: &[Value]) -> Vec<ConfigNode> {
    let mut nodes: Vec<_> = flows
        .iter()
        .filter(|v| v.get("x").is_none() && !["tab", "subflow", "group"].contains(&text(v, "type")))
        .map(|v| {
            let id = text(v, "id");
            let name = if text(v, "name").is_empty() { id } else { text(v, "name") };
            let users = flows.iter().filter(|user| text(user, "id") != id && refers_to(user, id)).count();
            ConfigNode { id: id.to_owned(), kind: text(v, "type").to_owned(), name: name.to_owned(), users }
        })
        .collect();
    nodes.sort_by(|a, b| (&a.kind, &a.name).cmp(&(&b.kind, &b.name)));
    nodes
}

/// The number of nodes that need the configuration node or the subflow `id`.
pub fn users(flows: &[Value], id: &str) -> usize {
    let kind = format!("subflow:{id}");
    let instances = flows.iter().filter(|v| text(v, "type") == kind).count();
    instances + config_nodes(flows).iter().find(|n| n.id == id).map_or(0, |n| n.users)
}

/// Whether a value of `node` is `id`, at any depth: an environment variable can hold the id too.
fn refers_to(node: &Value, id: &str) -> bool {
    match node {
        Value::String(s) => s == id,
        Value::Array(items) => items.iter().any(|v| refers_to(v, id)),
        Value::Object(map) => map.values().any(|v| refers_to(v, id)),
        _ => false,
    }
}

/// A port of the open subflow. The canvas draws it as a node, with an id from `port_id`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Port {
    Input,
    Output(usize),
    Status,
}

impl Port {
    /// The property of the subflow that holds the port.
    fn key(self) -> &'static str {
        match self {
            Port::Input => "in",
            Port::Output(_) => "out",
            Port::Status => "status",
        }
    }
}

fn port_id(subflow: &str, port: Port) -> String {
    match port {
        Port::Output(i) => format!("{subflow}:out:{i}"),
        _ => format!("{subflow}:{}", port.key()),
    }
}

/// The subflow and the port of an id from `port_id`. `None` for the id of a node.
pub fn port_of(id: &str) -> Option<(&str, Port)> {
    let (subflow, port) = id.split_once(':')?;
    let port = match port {
        "in" => Port::Input,
        "status" => Port::Status,
        _ => Port::Output(port.strip_prefix("out:")?.parse().ok()?),
    };
    Some((subflow, port))
}

/// One node of the open flow, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeView {
    pub id: String,
    pub kind: String,
    /// The name of the type.
    pub title: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub disabled: bool,
    pub has_input: bool,
    pub wires: Vec<Vec<String>>,
    /// Set for a port of the open subflow.
    pub port: Option<Port>,
}

impl NodeView {
    pub fn height(&self) -> f64 {
        NODE_H.max((self.wires.len() + 1) as f64 * PORT_PITCH)
    }
    pub fn width(&self) -> f64 {
        if self.port.is_some() { PORT_W } else { NODE_W }
    }
    pub fn left(&self) -> f64 {
        self.x - self.width() / 2.0
    }
    pub fn top(&self) -> f64 {
        self.y - self.height() / 2.0
    }
    /// Height of an output port, from the top of the node.
    pub fn port_y(&self, port: usize) -> f64 {
        self.height() * (port + 1) as f64 / (self.wires.len() + 1) as f64
    }
    pub fn output(&self, port: usize) -> (f64, f64) {
        (self.left() + self.width(), self.top() + self.port_y(port))
    }
    pub fn input(&self) -> (f64, f64) {
        (self.left(), self.y)
    }
    fn contains(&self, p: (f64, f64)) -> bool {
        (self.left()..=self.left() + self.width()).contains(&p.0)
            && (self.top()..=self.top() + self.height()).contains(&p.1)
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn find<'a>(flows: &'a [Value], id: &str) -> Option<&'a Value> {
    flows.iter().find(|v| text(v, "id") == id)
}

fn find_mut<'a>(flows: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    flows.iter_mut().find(|v| text(v, "id") == id)
}

/// The tab or the subflow `id`: its name, and whether Node-RED has it locked. `None` for another node.
pub fn tab(flows: &[Value], id: &str) -> Option<(String, bool)> {
    let tab = find(flows, id).filter(|v| ["tab", "subflow"].contains(&text(v, "type")))?;
    let label = text(tab, if text(tab, "type") == "tab" { "label" } else { "name" });
    let name = if label.is_empty() { id } else { label };
    Some((name.to_owned(), tab.get("locked").and_then(Value::as_bool).unwrap_or(false)))
}

/// The nodes on the tab or the subflow `z`, then the ports of the subflow. Groups and configuration
/// nodes have no place on the canvas.
pub fn nodes(flows: &[Value], z: &str, defs: &[NodeDef]) -> Vec<NodeView> {
    let mut views: Vec<NodeView> = flows
        .iter()
        .filter(|v| text(v, "z") == z && text(v, "type") != "group")
        .filter_map(|v| {
            let kind = text(v, "type");
            let subflow = kind.strip_prefix("subflow:").and_then(|id| find(flows, id));
            let def = defs.iter().find(|d| d.kind == kind);
            let has_input = match subflow {
                Some(s) => s.get("in").and_then(Value::as_array).is_some_and(|p| !p.is_empty()),
                // A type without a definition can have an input: do not refuse the wire.
                None => def.is_none_or(|d| d.inputs > 0),
            };
            let connector = def.and_then(|d| d.connector.as_ref()).zip(v.as_object());
            let connector = connector.map(|(c, node)| c.label(node)).unwrap_or_default();
            let title = def.map_or(kind, NodeDef::title);
            let name = [text(v, "name"), subflow.map_or("", |s| text(s, "name")), &connector, title]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or_default();
            Some(NodeView {
                id: text(v, "id").to_owned(),
                kind: if subflow.is_some() { "subflow".to_owned() } else { kind.to_owned() },
                title: if subflow.is_some() { "subflow".to_owned() } else { title.to_owned() },
                name: name.to_owned(),
                x: v.get("x")?.as_f64()?,
                y: v.get("y")?.as_f64()?,
                disabled: v.get("d").and_then(Value::as_bool).unwrap_or(false),
                has_input,
                wires: serde_json::from_value(v.get("wires").cloned().unwrap_or(json!([]))).unwrap_or_default(),
                port: None,
            })
        })
        .collect();
    let Some(subflow) = find(flows, z).filter(|v| text(v, "type") == "subflow") else { return views };
    let ports: Vec<(Port, &Value)> = list(subflow, "in")
        .iter()
        .take(1)
        .map(|p| (Port::Input, p))
        .chain(list(subflow, "out").iter().enumerate().map(|(i, p)| (Port::Output(i), p)))
        .chain(subflow.get("status").filter(|p| p.is_object()).map(|p| (Port::Status, p)))
        .collect();
    for (port, value) in &ports {
        let input = *port == Port::Input;
        views.push(NodeView {
            id: port_id(z, *port),
            kind: String::new(),
            title: String::new(),
            name: String::new(),
            x: value.get("x").and_then(Value::as_f64).unwrap_or_default(),
            y: value.get("y").and_then(Value::as_f64).unwrap_or_default(),
            disabled: false,
            has_input: !input,
            // The input holds its targets, the other ports hold their sources.
            wires: if input {
                vec![list(value, "wires").iter().map(|w| text(w, "id").to_owned()).collect()]
            } else {
                Vec::new()
            },
            port: Some(*port),
        });
    }
    for (port, value) in ports.iter().filter(|(port, _)| *port != Port::Input) {
        for wire in list(value, "wires") {
            let (source, output) = wire_end(wire);
            let source = if source == z { port_id(z, Port::Input) } else { source.to_owned() };
            let output = views.iter_mut().find(|n| n.id == source).and_then(|n| n.wires.get_mut(output));
            if let Some(targets) = output {
                targets.push(port_id(z, *port));
            }
        }
    }
    views
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// The node and the output of a wire of a subflow port. The wire of the input has no `port`.
fn wire_end(wire: &Value) -> (&str, usize) {
    (text(wire, "id"), wire.get("port").and_then(Value::as_u64).unwrap_or(0) as usize)
}

/// The JSON of a port in its subflow.
fn port_mut<'a>(flows: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    let (subflow, port) = port_of(id)?;
    let ports = find_mut(flows, subflow)?.get_mut(port.key())?;
    match port {
        Port::Input => ports.get_mut(0),
        Port::Output(i) => ports.get_mut(i),
        Port::Status => Some(ports),
    }
}

/// Keeps or changes the wires of the ports of all subflows. The first argument says if it is a wire of an input.
fn retain_port_wires(flows: &mut [Value], mut keep: impl FnMut(bool, &mut Value) -> bool) {
    for subflow in flows.iter_mut().filter(|v| text(v, "type") == "subflow") {
        for key in ["in", "out", "status"] {
            let ports = match subflow.get_mut(key) {
                Some(Value::Array(ports)) => ports.as_mut_slice(),
                Some(port) => std::slice::from_mut(port),
                None => continue,
            };
            for wires in ports.iter_mut().filter_map(|p| p.get_mut("wires")).filter_map(Value::as_array_mut) {
                wires.retain_mut(|w| keep(key == "in", w));
            }
        }
    }
}

/// The subflows that `z` can use, as node types: not itself, nor one that holds it.
pub fn subflow_defs(flows: &[Value], z: &str) -> Vec<NodeDef> {
    let holds = |id: &str| {
        let (mut seen, mut next) = (Vec::new(), vec![id]);
        while let Some(id) = next.pop() {
            if !seen.contains(&id) {
                seen.push(id);
                next.extend(
                    flows
                        .iter()
                        .filter(|v| text(v, "z") == id)
                        .filter_map(|v| text(v, "type").strip_prefix("subflow:")),
                );
            }
        }
        seen.contains(&z)
    };
    flows
        .iter()
        .filter(|v| text(v, "type") == "subflow" && !holds(text(v, "id")))
        .map(|v| NodeDef {
            kind: format!("subflow:{}", text(v, "id")),
            label: tab(flows, text(v, "id")).map(|t| t.0).unwrap_or_default(),
            category: "subflows".to_owned(),
            inputs: list(v, "in").len(),
            outputs: list(v, "out").len(),
            defaults: Map::from_iter([("name".to_owned(), json!(""))]),
            ..NodeDef::default()
        })
        .collect()
}

/// Adds a port to the subflow. It has one input and one status port at most.
pub fn add_port(flows: &mut [Value], subflow: &str, port: Port, at: (f64, f64)) {
    let Some(Value::Object(s)) = find_mut(flows, subflow) else { return };
    let value = json!({"x": at.0.round() as i64, "y": at.1.round() as i64, "wires": []});
    if port == Port::Status {
        s.entry("status").or_insert(value);
        return;
    }
    let Value::Array(ports) = s.entry(port.key()).or_insert(json!([])) else { return };
    if port == Port::Input {
        if ports.is_empty() {
            ports.push(value);
        }
        return;
    }
    ports.push(value);
    let kind = format!("subflow:{subflow}");
    for instance in flows.iter_mut().filter(|v| text(v, "type") == kind) {
        if let Some(Value::Array(outputs)) = instance.get_mut("wires") {
            outputs.push(json!([]));
        }
    }
}

/// Removes a port of a subflow, and the wires to it on the nodes that use the subflow.
fn remove_port(flows: &mut [Value], subflow: &str, port: Port) {
    let kind = format!("subflow:{subflow}");
    let users: Vec<String> =
        flows.iter().filter(|v| text(v, "type") == kind).map(|v| text(v, "id").to_owned()).collect();
    let is_user = |id: &str| users.iter().any(|u| u == id);
    let Some(Value::Object(s)) = find_mut(flows, subflow) else { return };
    match port {
        Port::Status => {
            s.remove("status");
        }
        Port::Input => {
            s.insert("in".into(), json!([]));
            for targets in flows
                .iter_mut()
                .filter_map(|v| v.get_mut("wires")?.as_array_mut())
                .flatten()
                .filter_map(Value::as_array_mut)
            {
                targets.retain(|t| !t.as_str().is_some_and(is_user));
            }
            retain_port_wires(flows, |input, w| {
                let id = text(w, "id");
                id != subflow && !(input && is_user(id))
            });
        }
        Port::Output(i) => {
            if let Some(Value::Array(ports)) = s.get_mut("out").filter(|p| p.get(i).is_some()) {
                ports.remove(i);
            }
            for user in flows.iter_mut().filter(|v| text(v, "type") == kind) {
                if let Some(Value::Array(outputs)) = user.get_mut("wires").filter(|w| w.get(i).is_some()) {
                    outputs.remove(i);
                }
            }
            retain_port_wires(flows, |input, w| {
                let (id, output) = wire_end(w);
                if input || !is_user(id) || output < i {
                    return true;
                }
                if output > i {
                    w["port"] = json!(output - 1);
                }
                output != i
            });
        }
    }
}

/// Whether the runtime has this node as the App shows it. Its place on the canvas does not count.
pub fn is_deployed(flows: &[Value], deployed: &[Value], id: &str) -> bool {
    let (Some(Value::Object(new)), Some(Value::Object(old))) = (find(flows, id), find(deployed, id)) else {
        return false;
    };
    new.len() == old.len() && new.iter().all(|(k, v)| ["x", "y"].contains(&k.as_str()) || old.get(k) == Some(v))
}

pub fn node_at(nodes: &[NodeView], p: (f64, f64)) -> Option<&NodeView> {
    nodes.iter().rev().find(|n| n.contains(p))
}

/// The first free place for a new node, at `at` or below.
pub fn free_place(nodes: &[NodeView], at: (f64, f64)) -> (f64, f64) {
    let (x, mut y) = (snap(at.0), snap(at.1));
    while nodes
        .iter()
        .any(|n| (n.x - x).abs() < (n.width() + NODE_W) / 2.0 && (n.y - y).abs() < (n.height() + NODE_H) / 2.0)
    {
        y += GRID;
    }
    (x, y)
}

pub fn snap(v: f64) -> f64 {
    (v / GRID).round() * GRID
}

pub fn move_node(flows: &mut [Value], id: &str, x: f64, y: f64) {
    let node = if port_of(id).is_some() { port_mut(flows, id) } else { find_mut(flows, id) };
    if let Some(node) = node {
        // Whole numbers, as the Node-RED editor writes them.
        node["x"] = json!(x.round() as i64);
        node["y"] = json!(y.round() as i64);
    }
    store_boxes(flows, id);
}

/// A group of nodes, ready to draw. `at` is its left top corner.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    pub at: (f64, f64),
    pub size: (f64, f64),
    pub fill: Option<String>,
    pub stroke: Option<String>,
}

impl GroupView {
    fn contains(&self, p: (f64, f64)) -> bool {
        (self.at.0..=self.at.0 + self.size.0).contains(&p.0) && (self.at.1..=self.at.1 + self.size.1).contains(&p.1)
    }
}

/// The nodes in a group, also those in the groups that it holds.
fn members(flows: &[Value], group: &str) -> Vec<String> {
    let (mut seen, mut next) = (Vec::new(), vec![group.to_owned()]);
    while let Some(id) = next.pop() {
        if !seen.contains(&id) {
            next.extend(flows.iter().filter(|v| text(v, "g") == id).map(|v| text(v, "id").to_owned()));
            seen.push(id);
        }
    }
    seen.retain(|id| id != group);
    seen
}

/// The groups of the tab `z`, the outer ones first. A group is as large as the App draws its nodes.
pub fn groups(flows: &[Value], z: &str, nodes: &[NodeView]) -> Vec<GroupView> {
    const PADDING: f64 = 20.0;
    const LABEL: f64 = 20.0;
    let mut views: Vec<(usize, GroupView)> = flows
        .iter()
        .filter(|v| text(v, "type") == "group" && text(v, "z") == z)
        .map(|v| {
            let members = members(flows, text(v, "id"));
            let inside: Vec<_> = nodes.iter().filter(|n| members.contains(&n.id)).collect();
            let number = |key: &str| v.get(key).and_then(Value::as_f64).unwrap_or_default();
            let style = |key: &str| v["style"][key].as_str().filter(|c| !c.is_empty()).map(str::to_owned);
            // An empty group keeps the box that it had.
            let (at, size) = if inside.is_empty() {
                ((number("x"), number("y")), (number("w").max(NODE_W), number("h").max(NODE_H)))
            } else {
                let min = |f: fn(&NodeView) -> f64| inside.iter().map(|n| f(n)).fold(f64::INFINITY, f64::min);
                let max = |f: fn(&NodeView) -> f64| inside.iter().map(|n| f(n)).fold(f64::NEG_INFINITY, f64::max);
                let depth = nesting(flows, &members) as f64;
                let padding = PADDING * (depth + 1.0);
                let at = (min(NodeView::left) - padding, min(NodeView::top) - padding - LABEL * (depth + 1.0));
                let end = (max(|n| n.left() + n.width()) + padding, max(|n| n.top() + n.height()) + padding);
                (at, (end.0 - at.0, end.1 - at.1))
            };
            let view = GroupView {
                id: text(v, "id").to_owned(),
                name: text(v, "name").to_owned(),
                at,
                size,
                fill: style("fill"),
                stroke: style("stroke"),
            };
            (members.len(), view)
        })
        .collect();
    views.sort_by_key(|(members, _)| std::cmp::Reverse(*members));
    views.into_iter().map(|(_, view)| view).collect()
}

/// The number of levels of groups in `members`.
fn nesting(flows: &[Value], members: &[String]) -> usize {
    let mut level: Vec<&str> = Vec::new();
    let groups: Vec<&Value> =
        members.iter().filter_map(|id| find(flows, id)).filter(|v| text(v, "type") == "group").collect();
    let mut depth = 0;
    // The first level has its parent out of `members`.
    let mut next: Vec<&str> =
        groups.iter().filter(|v| !members.iter().any(|m| m == text(v, "g"))).map(|v| text(v, "id")).collect();
    while !next.is_empty() && depth <= groups.len() {
        depth += 1;
        level.clone_from(&next);
        next = groups.iter().filter(|v| level.contains(&text(v, "g"))).map(|v| text(v, "id")).collect();
    }
    depth
}

/// Writes the boxes of the groups that hold `id`, for the Editor.
fn store_boxes(flows: &mut [Value], id: &str) {
    let Some(node) = find(flows, id) else { return };
    let (z, mut group) = (text(node, "z").to_owned(), text(node, "g").to_owned());
    if group.is_empty() {
        return;
    }
    let views = groups(flows, &z, &nodes(flows, &z, &[]));
    for _ in 0..views.len() {
        let Some(view) = views.iter().find(|v| v.id == group) else { return };
        let Some(node) = find_mut(flows, &group) else { return };
        for (key, value) in [("x", view.at.0), ("y", view.at.1), ("w", view.size.0), ("h", view.size.1)] {
            node[key] = json!(value.round() as i64);
        }
        group = text(node, "g").to_owned();
    }
}

/// `None` for a node that has no place on the canvas, then the group of the node.
pub fn group_of(flows: &[Value], id: &str) -> Option<Option<String>> {
    let node = find(flows, id).filter(|v| v.get("x").is_some() && text(v, "type") != "group")?;
    Some(Some(text(node, "g")).filter(|g| !g.is_empty()).map(str::to_owned))
}

/// Moves a group with all that it holds.
pub fn move_group(flows: &mut [Value], id: &str, by: (f64, f64)) {
    let mut all = members(flows, id);
    all.push(id.to_owned());
    for node in flows.iter_mut().filter(|v| all.iter().any(|id| id == text(v, "id"))) {
        for (key, by) in [("x", by.0), ("y", by.1)] {
            if let Some(old) = node.get(key).and_then(Value::as_f64) {
                node[key] = json!((old + by).round() as i64);
            }
        }
    }
    store_boxes(flows, id);
}

/// A new group around one node.
pub fn add_group(flows: &mut Vec<Value>, id: &str, node: &str) {
    let Some(z) = find(flows, node).map(|v| text(v, "z").to_owned()) else { return };
    flows.push(json!({
        "id": id, "type": "group", "z": z, "name": "", "style": {"label": true}, "nodes": [], "x": 0, "y": 0, "w": 0, "h": 0
    }));
    join_group(flows, node, id);
}

pub fn join_group(flows: &mut [Value], node: &str, group: &str) {
    if let Some(Value::Array(nodes)) = find_mut(flows, group).and_then(|g| g.get_mut("nodes")) {
        nodes.push(json!(node));
        if let Some(node) = find_mut(flows, node) {
            node["g"] = json!(group);
        }
        store_boxes(flows, node);
    }
}

pub fn leave_group(flows: &mut [Value], id: &str) {
    let Some(Value::Object(node)) = find_mut(flows, id) else { return };
    let Some(Value::String(group)) = node.remove("g") else { return };
    if let Some(Value::Array(nodes)) = find_mut(flows, &group).and_then(|g| g.get_mut("nodes")) {
        nodes.retain(|n| n != id);
    }
    if let Some(member) = members(flows, &group).first().cloned() {
        store_boxes(flows, &member);
    }
}

/// The smallest group at a point that the node can join: a node that is in a group stays there.
pub fn group_to_join(flows: &[Value], z: &str, id: &str) -> Option<String> {
    if group_of(flows, id)?.is_some() {
        return None;
    }
    let nodes = nodes(flows, z, &[]);
    let at = nodes.iter().find(|n| n.id == id).map(|n| (n.x, n.y))?;
    groups(flows, z, &nodes).into_iter().rfind(|g| g.contains(at)).map(|g| g.id)
}

/// Removes a group. Its nodes stay, in the group that held it if there is one.
fn ungroup(flows: &mut Vec<Value>, id: &str) {
    let parent = find(flows, id).map(|v| text(v, "g").to_owned()).unwrap_or_default();
    flows.retain(|v| text(v, "id") != id);
    let mut children = Vec::new();
    for node in flows.iter_mut().filter(|v| text(v, "g") == id).filter_map(Value::as_object_mut) {
        children.push(node["id"].clone());
        if parent.is_empty() {
            node.remove("g");
        } else {
            node.insert("g".into(), json!(parent));
        }
    }
    if let Some(Value::Array(nodes)) = find_mut(flows, &parent).and_then(|g| g.get_mut("nodes")) {
        nodes.retain(|n| n != id);
        nodes.extend(children);
    }
}

/// Adds the wire, or removes it when it is there.
pub fn toggle_wire(flows: &mut [Value], from: &str, port: usize, to: &str) {
    // A wire to an output or to the status is in that port, and a wire of the input is in the input.
    let (holder, end) = match (port_of(from), port_of(to)) {
        (Some((subflow, _)), Some(_)) => (to, json!({"id": subflow, "port": 0})),
        (None, Some(_)) => (to, json!({"id": from, "port": port})),
        (Some(_), None) => (from, json!({"id": to})),
        (None, None) => return toggle_node_wire(flows, from, port, to),
    };
    let Some(Value::Object(holder)) = port_mut(flows, holder) else { return };
    let Value::Array(wires) = holder.entry("wires").or_insert(json!([])) else { return };
    match wires.iter().position(|w| wire_end(w) == wire_end(&end)) {
        Some(i) => {
            wires.remove(i);
        }
        None => wires.push(end),
    }
}

fn toggle_node_wire(flows: &mut [Value], from: &str, port: usize, to: &str) {
    let Some(Value::Array(ports)) = find_mut(flows, from).and_then(|n| n.get_mut("wires")) else { return };
    let Some(Value::Array(targets)) = ports.get_mut(port) else { return };
    match targets.iter().position(|t| t == to) {
        Some(i) => {
            targets.remove(i);
        }
        None => targets.push(json!(to)),
    }
}

/// Removes the node, the wires to it, its place in a group and its `links` in other nodes.
/// The id can be a port of a subflow.
pub fn remove_node(flows: &mut Vec<Value>, id: &str) {
    if let Some((subflow, port)) = port_of(id) {
        return remove_port(flows, subflow, port);
    }
    if find(flows, id).is_some_and(|v| text(v, "type") == "group") {
        return ungroup(flows, id);
    }
    retain_port_wires(flows, |_, w| text(w, "id") != id);
    flows.retain(|v| text(v, "id") != id);
    for node in flows.iter_mut() {
        let group = text(node, "type") == "group";
        if let Some(Value::Array(ports)) = node.get_mut("wires") {
            for targets in ports.iter_mut().filter_map(Value::as_array_mut) {
                targets.retain(|t| t != id);
            }
        }
        if let Some(Value::Array(ids)) = node.get_mut(if group { "nodes" } else { "links" }) {
            ids.retain(|t| t != id);
        }
    }
}

/// A new tab or subflow, with the first free name `prefix` + number.
pub fn add_flow(flows: &mut Vec<Value>, id: &str, subflow: bool, prefix: &str) {
    let used = |name: &str| flows.iter().any(|v| tab(flows, text(v, "id")).is_some_and(|t| t.0 == name));
    let name = (1..).map(|n| format!("{prefix} {n}")).find(|name| !used(name)).unwrap_or_default();
    flows.push(if subflow {
        json!({
            "id": id, "type": "subflow", "name": name, "info": "", "category": "",
            "in": [], "out": [], "env": [], "meta": {}, "color": "#DDAA99"
        })
    } else {
        json!({"id": id, "type": "tab", "label": name, "disabled": false, "info": "", "env": []})
    });
}

/// Removes a tab or a subflow with all its nodes.
pub fn remove_flow(flows: &mut Vec<Value>, id: &str) {
    let nodes: Vec<String> = flows.iter().filter(|v| text(v, "z") == id).map(|v| text(v, "id").to_owned()).collect();
    for node in nodes {
        remove_node(flows, &node);
    }
    flows.retain(|v| text(v, "id") != id);
}

/// The properties of a new node of the type `def`: the default values of its editor file.
fn new_node(def: &NodeDef, id: &str, z: Option<&str>) -> Map<String, Value> {
    let mut node = Map::new();
    node.insert("id".into(), json!(id));
    node.insert("type".into(), json!(def.kind));
    if let Some(z) = z {
        node.insert("z".into(), json!(z));
    }
    node.extend(def.defaults.clone());
    // The Editor replaces this mark by a number: without a name, the canvas shows the type.
    if node.get("name").is_some_and(|n| n == "_DEFAULT_") {
        node.insert("name".into(), json!(""));
    }
    node
}

/// A new configuration node, for all flows.
pub fn add_config_node(flows: &mut Vec<Value>, def: &NodeDef, id: &str) {
    flows.push(Value::Object(new_node(def, id, None)));
}

/// A new node of the type `def` on the tab `z`.
pub fn add_node(flows: &mut Vec<Value>, def: &NodeDef, id: String, z: &str, at: (f64, f64)) {
    let mut node = new_node(def, &id, Some(z));
    // `outputs` can be a property of the node (`function`, `switch`).
    let outputs = def.defaults.get("outputs").and_then(Value::as_u64).map_or(def.outputs, |n| n as usize);
    node.insert("wires".into(), json!(vec![Vec::<String>::new(); outputs]));
    flows.push(Value::Object(node));
    let id = text(flows.last().expect("just added"), "id").to_owned();
    move_node(flows, &id, at.0, at.1);
}

/// The number of edits that the user can undo.
const HISTORY: usize = 50;

/// The states of an edit, for undo and redo.
#[derive(Clone, Debug, Default)]
pub struct History {
    past: Vec<Vec<Value>>,
    present: Vec<Value>,
    future: Vec<Vec<Value>>,
}

impl History {
    pub fn new(flows: &[Value]) -> Self {
        Self { present: flows.to_vec(), ..Self::default() }
    }

    /// Records an edit. The state that `undo` or `redo` gave is not an edit.
    pub fn record(&mut self, flows: &[Value]) {
        if self.present != flows {
            self.past.push(std::mem::replace(&mut self.present, flows.to_vec()));
            self.future.clear();
            if self.past.len() > HISTORY {
                self.past.remove(0);
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) -> Option<Vec<Value>> {
        let state = self.past.pop()?;
        self.future.push(std::mem::replace(&mut self.present, state));
        Some(self.present.clone())
    }

    pub fn redo(&mut self) -> Option<Vec<Value>> {
        let state = self.future.pop()?;
        self.past.push(std::mem::replace(&mut self.present, state));
        Some(self.present.clone())
    }

    /// After a deploy: `flows` is the edit now, and an old state must not send its credentials again.
    pub fn deployed(&mut self, flows: &[Value]) {
        self.present = flows.to_vec();
        for node in self.past.iter_mut().chain(&mut self.future).flatten().filter_map(Value::as_object_mut) {
            node.remove("credentials");
        }
    }
}

/// The flow to open after an undo, so that the user sees the change: `open` if it changed.
pub fn changed_flow(old: &[Value], new: &[Value], open: &str) -> Option<String> {
    let home = |v: &Value| if tab(new, text(v, "id")).is_some() { text(v, "id") } else { text(v, "z") }.to_owned();
    let differs = |v: &&Value, other: &[Value]| find(other, text(v, "id")) != Some(v);
    let changed = new.iter().filter(|v| differs(v, old)).chain(old.iter().filter(|v| differs(v, new)));
    let changed: Vec<String> = changed.map(home).filter(|id| tab(new, id).is_some()).collect();
    let open = tab(new, open).map(|_| open.to_owned());
    open.clone()
        .filter(|id| changed.contains(id))
        .or(changed.into_iter().next())
        .or(open)
        .or_else(|| new.iter().map(|v| text(v, "id")).find(|id| tab(new, id).is_some()).map(str::to_owned))
}

/// The properties of a node as JSON text, without those of the canvas.
pub fn properties(flows: &[Value], id: &str) -> String {
    let mut node = find(flows, id).and_then(Value::as_object).cloned().unwrap_or_default();
    let hidden = canvas_keys(find(flows, id).map_or("", |v| text(v, "type")));
    node.retain(|k, _| !hidden.clone().any(|h| h == k));
    serde_json::to_string_pretty(&node).unwrap_or_default()
}

/// Replaces the properties of a node. The number of ports follows `outputs`.
pub fn set_properties(flows: &mut [Value], id: &str, json_text: &str) -> Result<(), String> {
    let new: Map<String, Value> = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let hidden = canvas_keys(find(flows, id).map_or("", |v| text(v, "type")));
    if let Some(key) = hidden.clone().find(|k| new.contains_key(*k)) {
        return Err(format!("`{key}`"));
    }
    let Some(Value::Object(node)) = find_mut(flows, id) else { return Ok(()) };
    let outputs = new.get("outputs").and_then(Value::as_u64);
    node.retain(|k, _| hidden.clone().any(|h| h == k));
    node.extend(new);
    if let (Some(n), Some(Value::Array(ports))) = (outputs, node.get_mut("wires")) {
        ports.resize(n as usize, json!([]));
        retain_port_wires(flows, |input, w| input || text(w, "id") != id || wire_end(w).1 < n as usize);
    }
    Ok(())
}

/// Screen point to graph point.
pub fn to_graph(p: (f64, f64), pan: (f64, f64), zoom: f64) -> (f64, f64) {
    ((p.0 - pan.0) / zoom, (p.1 - pan.1) / zoom)
}

/// The pan that keeps the graph point under `p` in place when the zoom changes.
pub fn zoom_pan(p: (f64, f64), pan: (f64, f64), old: f64, new: f64) -> (f64, f64) {
    let g = to_graph(p, pan, old);
    (p.0 - g.0 * new, p.1 - g.1 * new)
}

/// Pan and zoom that show all nodes in a canvas of `w` × `h`.
pub fn fit(nodes: &[NodeView], w: f64, h: f64) -> Option<((f64, f64), f64)> {
    const MARGIN: f64 = 64.0;
    if nodes.is_empty() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let min = |f: fn(&NodeView) -> f64| nodes.iter().map(f).fold(f64::INFINITY, f64::min);
    let max = |f: fn(&NodeView) -> f64| nodes.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
    let (x0, y0) = (min(|n| n.left()), min(|n| n.top()));
    let (x1, y1) = (max(|n| n.left() + n.width()), max(|n| n.top() + n.height()));
    let zoom = ((w - 2.0 * MARGIN) / (x1 - x0)).min((h - 2.0 * MARGIN) / (y1 - y0)).clamp(ZOOM_MIN, 1.0);
    Some((((w - (x0 + x1) * zoom) / 2.0, (h - (y0 + y1) * zoom) / 2.0), zoom))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flows() -> Vec<Value> {
        serde_json::from_value(json!([
            {"id": "t", "type": "tab", "label": "Main"},
            {"id": "g", "type": "group", "z": "t", "nodes": ["a", "b"], "x": 0, "y": 0, "w": 9, "h": 9},
            {"id": "a", "type": "inject", "z": "t", "x": 100, "y": 100, "wires": [["b"]], "future": {"k": 1}},
            {"id": "b", "type": "function", "z": "t", "outputs": 1, "x": 400, "y": 100, "wires": [[]]},
            {"id": "m", "type": "mqtt-broker"}
        ]))
        .unwrap()
    }

    fn def(kind: &str, inputs: usize, outputs: usize, defaults: Value) -> NodeDef {
        serde_json::from_value(json!({"type": kind, "inputs": inputs, "outputs": outputs, "defaults": defaults}))
            .unwrap()
    }

    #[test]
    fn draws_the_nodes_of_the_tab_only() {
        let views = nodes(&flows(), "t", &[def("inject", 0, 1, json!({}))]);
        assert_eq!(views.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(!views[0].has_input && views[1].has_input);
        assert_eq!(views[0].output(0), (192.0, 100.0));
        assert_eq!(node_at(&views, (400.0, 110.0)).map(|n| n.id.as_str()), Some("b"));
    }

    #[test]
    fn a_changed_node_is_not_deployed() {
        let (deployed, mut f) = (flows(), flows());
        move_node(&mut f, "a", 0.0, 0.0);
        toggle_wire(&mut f, "b", 0, "a");
        assert!(is_deployed(&f, &deployed, "a"));
        assert!(!is_deployed(&f, &deployed, "b") && !is_deployed(&f, &deployed, "new"));
    }

    #[test]
    fn a_wire_goes_on_and_off() {
        let mut f = flows();
        toggle_wire(&mut f, "b", 0, "a");
        assert_eq!(f[3]["wires"], json!([["a"]]));
        toggle_wire(&mut f, "b", 0, "a");
        toggle_wire(&mut f, "b", 7, "a");
        assert_eq!(f, flows());
    }

    #[test]
    fn a_removed_node_leaves_no_reference() {
        let mut f = flows();
        remove_node(&mut f, "b");
        assert!(!serde_json::to_string(&f).unwrap().contains("\"b\""));
    }

    #[test]
    fn properties_keep_the_canvas_and_follow_outputs() {
        let mut f = flows();
        assert_eq!(properties(&f, "a"), "{\n  \"future\": {\n    \"k\": 1\n  }\n}");
        set_properties(&mut f, "b", r#"{"outputs": 3, "func": "return msg"}"#).unwrap();
        assert_eq!((&f[3]["wires"], &f[3]["x"]), (&json!([[], [], []]), &json!(400)));
        assert!(set_properties(&mut f, "b", "{").is_err());
        assert!(set_properties(&mut f, "b", r#"{"id": "z"}"#).is_err());
    }

    #[test]
    fn a_new_node_takes_the_defaults_of_its_type() {
        let mut f = flows();
        add_node(
            &mut f,
            &def("switch", 1, 1, json!({"name": "_DEFAULT_", "outputs": 2})),
            "n".into(),
            "t",
            (100.0, 60.0),
        );
        assert_eq!(
            f.last().unwrap(),
            &json!({"id": "n", "type": "switch", "z": "t", "name": "", "outputs": 2, "wires": [[], []], "x": 100, "y": 60})
        );
    }

    #[test]
    fn the_form_follows_the_values_and_the_type() {
        let mut f = flows();
        let mut mqtt = def("mqtt in", 0, 1, json!({"name": "", "qos": "2", "retries": 3, "flag": true}));
        mqtt.config = serde_json::from_value(json!({"broker": "mqtt-broker"})).unwrap();
        f.push(json!({"id": "q", "type": "mqtt in", "z": "t", "x": 1, "y": 1, "wires": [[]],
                      "broker": "m", "info": "", "topic": "a\nb", "rules": [], "qos": "1"}));
        let kinds: Vec<_> = fields(&f, "q", Some(&mqtt)).into_iter().map(|f| (f.key, f.kind)).collect();
        assert_eq!(
            kinds,
            [
                (
                    "broker",
                    FieldKind::Config {
                        kind: "mqtt-broker".into(),
                        nodes: vec![ConfigNode {
                            id: "m".into(),
                            kind: "mqtt-broker".into(),
                            name: "m".into(),
                            users: 1
                        }]
                    }
                ),
                ("info", FieldKind::LongText),
                ("topic", FieldKind::LongText),
                ("rules", FieldKind::Json),
                ("qos", FieldKind::Text),
                ("name", FieldKind::Text),
                ("retries", FieldKind::Number),
                ("flag", FieldKind::Bool),
            ]
            .map(|(k, v)| (k.to_owned(), v))
        );
        // A type that the App does not know has a form too.
        assert_eq!(fields(&f, "a", None), [Field { key: "future".into(), kind: FieldKind::Json }]);
    }

    /// `s` has an input, two outputs and a status. `u` uses it in the subflow `o`, with its own output.
    fn subflows() -> Vec<Value> {
        serde_json::from_value(json!([
            {"id": "s", "type": "subflow", "name": "Filter",
                "in": [{"x": 60, "y": 60, "wires": [{"id": "f"}]}],
                "out": [
                    {"x": 500, "y": 60, "wires": [{"id": "f", "port": 1}]},
                    {"x": 500, "y": 120, "wires": [{"id": "s", "port": 0}]}
                ],
                "status": {"x": 500, "y": 180, "wires": [{"id": "f", "port": 0}]}},
            {"id": "f", "type": "function", "z": "s", "x": 280, "y": 60, "wires": [[], []]},
            {"id": "o", "type": "subflow", "name": "", "in": [{"x": 0, "y": 0, "wires": [{"id": "u"}]}],
                "out": [{"x": 0, "y": 0, "wires": [{"id": "u", "port": 0}, {"id": "u", "port": 1}]}]},
            {"id": "u", "type": "subflow:s", "z": "o", "x": 0, "y": 0, "wires": [["v"], ["w"]]},
            {"id": "v", "type": "function", "z": "o", "x": 0, "y": 0, "wires": [["u"]]}
        ]))
        .unwrap()
    }

    #[test]
    fn the_ports_of_a_subflow_are_on_its_canvas() {
        let views = nodes(&subflows(), "s", &[]);
        let wires: Vec<_> = views.iter().map(|n| (n.id.as_str(), n.has_input, n.wires.clone())).collect();
        let to = |ids: &[&str]| ids.iter().map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(
            wires,
            [
                ("f", true, vec![to(&["s:status"]), to(&["s:out:0"])]),
                ("s:in", false, vec![to(&["f", "s:out:1"])]),
                ("s:out:0", true, vec![]),
                ("s:out:1", true, vec![]),
                ("s:status", true, vec![]),
            ]
        );
    }

    #[test]
    fn a_wire_of_a_port_goes_off_and_on() {
        for (from, output, to) in [("s:in", 0, "f"), ("s:in", 0, "s:out:1"), ("f", 1, "s:out:0"), ("f", 0, "s:status")]
        {
            let mut f = subflows();
            toggle_wire(&mut f, from, output, to);
            assert_ne!(f, subflows(), "{from} {to}");
            toggle_wire(&mut f, from, output, to);
            assert_eq!(f, subflows(), "{from} {to}");
        }
    }

    #[test]
    fn a_new_port_is_on_the_nodes_that_use_the_subflow() {
        let mut f = subflows();
        add_port(&mut f, "s", Port::Input, (0.0, 0.0));
        add_port(&mut f, "s", Port::Status, (0.0, 0.0));
        assert_eq!(f, subflows());
        add_port(&mut f, "s", Port::Output(0), (20.0, 40.0));
        assert_eq!(f[0]["out"][2], json!({"x": 20, "y": 40, "wires": []}));
        assert_eq!(f[3]["wires"], json!([["v"], ["w"], []]));
    }

    #[test]
    fn a_removed_port_leaves_no_wire() {
        let mut f = subflows();
        remove_node(&mut f, "s:out:0");
        assert_eq!((f[0]["out"].as_array().unwrap().len(), &f[3]["wires"]), (1, &json!([["w"]])));
        assert_eq!(f[2]["out"][0]["wires"], json!([{"id": "u", "port": 0}]));
        remove_node(&mut f, "s:in");
        assert_eq!((&f[0]["in"], &f[0]["out"][0]["wires"]), (&json!([]), &json!([])));
        assert_eq!((&f[2]["in"][0]["wires"], &f[4]["wires"]), (&json!([]), &json!([[]])));
        assert_eq!(f[2]["out"][0]["wires"], json!([{"id": "u", "port": 0}]));
        remove_node(&mut f, "s:status");
        assert!(f[0].get("status").is_none());
    }

    #[test]
    fn a_port_does_not_keep_a_wire_of_a_node_that_changed() {
        let mut f = subflows();
        set_properties(&mut f, "f", r#"{"outputs": 1}"#).unwrap();
        assert_eq!((&f[0]["out"][0]["wires"], &f[0]["in"]), (&json!([]), &subflows()[0]["in"]));
        remove_node(&mut f, "f");
        assert!(!serde_json::to_string(&f).unwrap().contains("\"f\""));
    }

    #[test]
    fn a_subflow_cannot_hold_itself() {
        let kinds = |z: &str| subflow_defs(&subflows(), z).into_iter().map(|d| d.kind).collect::<Vec<_>>();
        assert_eq!(kinds("t"), ["subflow:s", "subflow:o"]);
        assert_eq!(kinds("o"), ["subflow:s"]);
        assert!(kinds("s").is_empty());
    }

    /// `outer` holds the node `c` and the group `inner`, which holds `a` and `b`. `d` is free.
    fn grouped() -> Vec<Value> {
        serde_json::from_value(json!([
            {"id": "t", "type": "tab", "label": "Main"},
            {"id": "inner", "type": "group", "z": "t", "g": "outer", "name": "In", "nodes": ["a", "b"], "x": 0, "y": 0, "w": 0, "h": 0},
            {"id": "outer", "type": "group", "z": "t", "name": "Out", "style": {"stroke": "#f00"}, "nodes": ["c", "inner"], "x": 0, "y": 0, "w": 0, "h": 0},
            {"id": "a", "type": "inject", "z": "t", "g": "inner", "x": 200, "y": 200, "wires": [[]]},
            {"id": "b", "type": "debug", "z": "t", "g": "inner", "x": 500, "y": 200, "wires": []},
            {"id": "c", "type": "debug", "z": "t", "g": "outer", "x": 200, "y": 400, "wires": []},
            {"id": "d", "type": "debug", "z": "t", "x": 900, "y": 900, "wires": []}
        ]))
        .unwrap()
    }

    fn boxes(flows: &[Value]) -> Vec<GroupView> {
        groups(flows, "t", &nodes(flows, "t", &[]))
    }

    #[test]
    fn a_group_is_around_its_nodes_and_groups() {
        let views = boxes(&grouped());
        assert_eq!(views.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Out", "In"]);
        let (outer, inner) = (&views[0], &views[1]);
        assert_eq!((inner.at, inner.size), ((88.0, 136.0), (524.0, 108.0)));
        assert!(outer.contains(inner.at) && outer.contains((inner.at.0 + inner.size.0, inner.at.1 + inner.size.1)));
        assert_eq!(outer.stroke.as_deref(), Some("#f00"));
    }

    #[test]
    fn a_group_moves_with_all_its_nodes() {
        let mut f = grouped();
        let before = boxes(&f);
        move_group(&mut f, "outer", (40.0, -20.0));
        assert_eq!(
            [&f[3]["x"], &f[3]["y"], &f[5]["y"], &f[6]["x"]],
            [200 + 40, 180, 380, 900].map(|n| json!(n)).each_ref()
        );
        assert_eq!(boxes(&f)[1].at, (before[1].at.0 + 40.0, before[1].at.1 - 20.0));
        move_node(&mut f, "b", 900.0, 180.0);
        assert_eq!((&f[1]["w"], f[2]["w"].as_f64()), (&json!(884), Some(boxes(&f)[0].size.0)));
    }

    #[test]
    fn a_node_joins_and_leaves_a_group() {
        let mut f = grouped();
        assert_eq!((group_to_join(&f, "t", "d"), group_to_join(&f, "t", "a")), (None, None));
        move_node(&mut f, "d", 350.0, 200.0);
        assert_eq!(group_to_join(&f, "t", "d").as_deref(), Some("inner"));
        join_group(&mut f, "d", "inner");
        assert_eq!((&f[1]["nodes"], group_of(&f, "d")), (&json!(["a", "b", "d"]), Some(Some("inner".into()))));
        leave_group(&mut f, "d");
        assert_eq!((&f[1]["nodes"], group_of(&f, "d")), (&json!(["a", "b"]), Some(None)));
        add_group(&mut f, "new", "d");
        assert_eq!((&f[7]["nodes"], &f[7]["w"], &f[6]["g"]), (&json!(["d"]), &json!(224), &json!("new")));
        assert_eq!((group_of(&f, "new"), group_of(&f, "t")), (None, None));
    }

    #[test]
    fn a_removed_group_leaves_its_nodes() {
        let mut f = grouped();
        remove_node(&mut f, "inner");
        assert_eq!((&f[1]["nodes"], &f[2]["g"]), (&json!(["c", "a", "b"]), &json!("outer")));
        remove_node(&mut f, "outer");
        assert_eq!(f.len(), 5);
        assert!(!serde_json::to_string(&f).unwrap().contains("outer"));
        let mut f = grouped();
        remove_flow(&mut f, "t");
        assert!(f.is_empty());
    }

    #[test]
    fn a_group_that_holds_itself_does_not_block() {
        let mut f = grouped();
        f[2]["g"] = json!("inner");
        assert_eq!(boxes(&f).len(), 2);
        move_group(&mut f, "inner", (20.0, 0.0));
        assert_eq!(f[3]["x"], json!(220));
    }

    #[test]
    fn a_new_operator_changes_the_cells_of_its_row() {
        let mut row = Rows::Switch.new_row();
        for (op, expected) in [
            ("btwn", json!({"t": "btwn", "v": "", "vt": "str", "v2": "", "v2t": "num"})),
            ("head", json!({"t": "head", "v": "", "vt": "num"})),
            ("istype", json!({"t": "istype", "v": "string", "vt": "string"})),
            ("else", json!({"t": "else"})),
            ("regex", json!({"t": "regex", "v": "", "vt": "str"})),
        ] {
            Rows::Switch.set(&mut row, "t", json!(op));
            assert_eq!(row, expected);
        }
        let mut row = Rows::Change.new_row();
        Rows::Change.set(&mut row, "t", json!("delete"));
        assert_eq!(row, json!({"t": "delete", "p": "payload", "pt": "msg"}));
        // The other cells do not touch a key that the table does not know.
        let mut row = json!({"name": "A", "type": "cred", "ui": {"type": "input"}});
        Rows::Env.set(&mut row, "name", json!("B"));
        assert_eq!(row, json!({"name": "B", "type": "cred", "ui": {"type": "input"}}));
        assert_eq!(Rows::Env.columns(&row).len(), 2);
    }

    #[test]
    fn a_removed_output_keeps_the_wires_of_the_others() {
        let mut f: Vec<Value> = serde_json::from_value(json!([
            {"id": "s", "type": "subflow", "out": [{"wires": [{"id": "n", "port": 0}]}, {"wires": [{"id": "n", "port": 2}]}]},
            {"id": "n", "type": "switch", "z": "s", "outputs": 3, "x": 1, "y": 1, "wires": [["a"], ["b"], ["c"]]}
        ]))
        .unwrap();
        remove_output(&mut f, "n", 3);
        assert_eq!(f[1]["wires"], json!([["a"], ["b"], ["c"]]));
        remove_output(&mut f, "n", 0);
        assert_eq!(f[1]["wires"], json!([["b"], ["c"]]));
        assert_eq!(f[0]["out"], json!([{"wires": []}, {"wires": [{"id": "n", "port": 1}]}]));
    }

    #[test]
    fn a_rule_moves_up_with_its_wires() {
        let mut f: Vec<Value> = serde_json::from_value(json!([
            {"id": "s", "type": "subflow", "out": [{"wires": [{"id": "n", "port": 0}, {"id": "n", "port": 1}]}]},
            {"id": "n", "type": "switch", "z": "s", "outputs": 2, "x": 1, "y": 1, "wires": [["a"], ["b"]]}
        ]))
        .unwrap();
        move_output(&mut f, "n", RowMove::Up(1));
        assert_eq!(f[1]["wires"], json!([["b"], ["a"]]));
        assert_eq!(f[0]["out"][0]["wires"], json!([{"id": "n", "port": 1}, {"id": "n", "port": 0}]));
        move_output(&mut f, "n", RowMove::Up(0));
        // The third rule is new.
        move_output(&mut f, "n", RowMove::Up(2));
        assert_eq!(f[1]["wires"], json!([["b"], [], ["a"]]));
    }

    #[test]
    fn the_type_of_a_debug_message_changes_its_property() {
        let mut draft = json!({"complete": "false"}).as_object().cloned().unwrap();
        for (kind, complete) in [("full", "true"), ("msg", "payload"), ("full", "true"), ("jsonata", "")] {
            set_field(&mut draft, "debug", "targetType", json!(kind));
            assert_eq!((&draft["targetType"], &draft["complete"]), (&json!(kind), &json!(complete)));
        }
    }

    #[test]
    fn a_new_secret_follows_the_name_of_its_variable() {
        let map = |v: Value| v.as_object().cloned().unwrap();
        let mut typed = map(json!({ "KEY": "new" }));
        rename_secret(&mut typed, &Map::new(), "KEY", "API2", &["API"]);
        assert_eq!(typed, map(json!({ "API2": "new" })));
        // Another variable has this name.
        rename_secret(&mut typed, &Map::new(), "API2", "API", &["API"]);
        assert_eq!(typed, map(json!({ "API2": "new" })));
        let mut typed = Map::new();
        rename_secret(&mut typed, &map(json!({ "KEY": "applied" })), "KEY", "NEW", &[]);
        assert_eq!(typed, map(json!({ "NEW": "applied" })));
    }

    #[test]
    fn the_secrets_of_the_variables_are_not_in_the_flows() {
        let env = json!([{"name": "A", "type": "cred"}, {"name": "B", "type": "cred"}, {"name": "C", "value": "1", "type": "str"}]);
        let mut f = vec![
            json!({"id": "s", "type": "subflow:x", "env": env}),
            json!({"id": "g", "type": "global-config", "env": env}),
        ];
        let saved = ["A".to_owned(), "OLD".to_owned()];
        let typed = json!({"B": "new", "C": "no"}).as_object().cloned().unwrap();
        for id in ["s", "g"] {
            set_env_secrets(&mut f, id, &saved, &typed);
        }
        assert_eq!(f[0]["credentials"], json!({"A": SAVED_SECRET, "B": "new", "OLD": ""}));
        let map = json!({"A": SAVED_SECRET, "has_A": true, "B": "new", "has_B": true});
        assert_eq!(f[1]["credentials"], json!({ "map": map }));
        assert_eq!(env_secrets(&f, "g"), json!({"A": SAVED_SECRET, "B": "new"}).as_object().cloned().unwrap());

        // Without a change, there is nothing to send.
        let mut f = vec![json!({"id": "s", "type": "tab", "env": [{"name": "A", "type": "cred"}]})];
        set_env_secrets(&mut f, "s", &["A".to_owned()], &Map::new());
        assert!(f[0].get("credentials").is_none());

        // The value goes with the old type, and a secret does not become a text.
        let mut row = json!({"name": "A", "value": "text", "type": "str"});
        Rows::Env.set(&mut row, "type", json!("cred"));
        assert_eq!(row, json!({"name": "A", "type": "cred"}));
        Rows::Env.set(&mut row, "type", json!("num"));
        assert_eq!(row["value"], json!(""));

        let answer = json!({"map": {"A": "x", "has_A": true, "B": ""}});
        assert_eq!(saved_secrets("global-config", answer.as_object().unwrap()), ["A"]);
        let answer = json!({"has_A": true, "has_B": false});
        assert_eq!(saved_secrets("tab", answer.as_object().unwrap()), ["A"]);
    }

    #[test]
    fn a_table_or_a_list_shows_only_a_value_of_its_form() {
        let mut f: Vec<Value> = serde_json::from_value(json!([
            {"id": "n", "type": "switch", "outputs": 1, "rules": [{"t": "else"}], "checkall": "true"}
        ]))
        .unwrap();
        let choices = json!({"checkall": [["true", "All"], ["false", "First"]]});
        let def: NodeDef = serde_json::from_value(json!({"type": "switch", "choices": choices})).unwrap();
        let kinds =
            |f: &[Value]| fields(f, "n", Some(&def)).into_iter().map(|f| (f.key, f.kind)).collect::<HashMap<_, _>>();
        let all = kinds(&f);
        assert_eq!(all["rules"], FieldKind::Rows(Rows::Switch));
        assert!(matches!(&all["checkall"], FieldKind::Choice(c) if c.len() == 2) && !all.contains_key("outputs"));
        f[0]["rules"] = json!([1]);
        f[0]["checkall"] = json!(true);
        let all = kinds(&f);
        assert_eq!((&all["rules"], &all["checkall"]), (&FieldKind::Json, &FieldKind::Bool));
    }

    #[test]
    fn an_edit_goes_back_and_forward() {
        let (first, mut f) = (flows(), flows());
        let mut history = History::new(&f);
        history.record(&f);
        assert!(!history.can_undo() && history.undo().is_none());
        remove_node(&mut f, "b");
        history.record(&f);
        assert_eq!(history.undo().unwrap(), first);
        history.record(&first);
        assert_eq!(history.redo().unwrap(), f);
        history.undo();
        move_node(&mut f, "a", 0.0, 0.0);
        history.record(&f);
        assert!(!history.can_redo());
        for x in 0..HISTORY + 9 {
            move_node(&mut f, "a", x as f64, 1.0);
            history.record(&f);
        }
        assert_eq!(history.past.len(), HISTORY);
    }

    #[test]
    fn an_old_state_does_not_send_its_credentials_again() {
        let mut f = flows();
        let mut history = History::new(&f);
        set_credentials(&mut f, "m", Map::from_iter([("password".into(), json!("p"))]));
        history.record(&f);
        move_node(&mut f, "a", 0.0, 0.0);
        history.record(&f);
        let sent = f.clone();
        forget_credentials(&mut f, &sent);
        history.deployed(&f);
        history.record(&f);
        assert_eq!(history.undo().unwrap(), flows());
    }

    #[test]
    fn an_undo_opens_the_flow_that_changed() {
        let (old, mut f) = (subflows(), subflows());
        remove_node(&mut f, "s:out:0");
        assert_eq!(changed_flow(&f, &old, "s").as_deref(), Some("s"));
        assert_eq!(changed_flow(&f, &old, "o").as_deref(), Some("o"));
        let mut f = subflows();
        remove_node(&mut f, "v");
        assert_eq!(changed_flow(&f, &old, "s").as_deref(), Some("o"));
        add_flow(&mut f, "n", false, "Flow");
        assert_eq!(changed_flow(&f, &old, "n").as_deref(), Some("o"));
        assert_eq!(changed_flow(&old, &old, "gone").as_deref(), Some("s"));
    }

    #[test]
    fn new_credentials_are_in_the_deploy_only() {
        let mut f = flows();
        set_credentials(&mut f, "m", Map::new());
        assert_eq!(f, flows());
        set_credentials(&mut f, "m", Map::from_iter([("user".into(), json!("u")), ("password".into(), json!("p"))]));
        set_properties(&mut f, "m", r#"{"name": "n"}"#).unwrap();
        assert_eq!(credentials(&f, "m").len(), 2);
        assert!(!properties(&f, "m").contains("password") && fields(&f, "m", None).len() == 1);
        let sent = f.clone();
        set_credentials(&mut f, "m", Map::from_iter([("password".into(), json!("later"))]));
        forget_credentials(&mut f, &sent);
        assert_eq!(credentials(&f, "m")["password"], "later");
        let mut deployed = sent.clone();
        forget_credentials(&mut deployed, &sent);
        assert!(deployed.iter().all(|n| n.get("credentials").is_none()));
    }

    #[test]
    fn a_certificate_has_several_lines() {
        let mut tls = def("tls-config", 0, 0, json!({}));
        tls.credentials = Map::from_iter([
            ("certdata".into(), json!("text")),
            ("map".into(), json!("map")),
            ("passphrase".into(), json!("password")),
            ("user".into(), json!("text")),
        ]);
        let kinds: Vec<_> = credential_fields(Some(&tls)).into_iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FieldKind::LongText, FieldKind::Password, FieldKind::Text]);
    }

    #[test]
    fn a_new_flow_has_a_free_name() {
        let mut f = flows();
        for (id, subflow) in [("t1", false), ("t2", false), ("s1", true)] {
            add_flow(&mut f, id, subflow, if subflow { "Subflow" } else { "Flow" });
        }
        let names: Vec<_> = ["t1", "t2", "s1"].iter().map(|id| tab(&f, id).unwrap().0).collect();
        assert_eq!(names, ["Flow 1", "Flow 2", "Subflow 1"]);
    }

    #[test]
    fn a_removed_flow_takes_its_nodes() {
        let mut f = flows();
        remove_flow(&mut f, "t");
        assert_eq!(f, [json!({"id": "m", "type": "mqtt-broker"})]);
    }

    #[test]
    fn the_properties_of_a_subflow_do_not_have_its_ports() {
        let mut f = subflows();
        assert_eq!((users(&f, "s"), users(&f, "o")), (1, 0));
        assert_eq!(properties(&f, "s"), "{\n  \"name\": \"Filter\"\n}");
        assert_eq!(fields(&f, "s", None).len(), 2);
        set_properties(&mut f, "s", r#"{"name": "New"}"#).unwrap();
        assert_eq!((&f[0]["name"], &f[0]["out"]), (&json!("New"), &subflows()[0]["out"]));
        assert!(set_properties(&mut f, "s", r#"{"out": []}"#).is_err());
    }

    #[test]
    fn a_configuration_node_has_no_place_on_the_canvas() {
        let mut f = flows();
        add_config_node(&mut f, &def("tls-config", 0, 0, json!({"name": "", "ca": ""})), "new");
        assert_eq!(f.last().unwrap(), &json!({"id": "new", "type": "tls-config", "name": "", "ca": ""}));
        f[4]["tls"] = json!("new");
        let users: Vec<_> = config_nodes(&f).into_iter().map(|n| (n.id, n.users)).collect();
        assert_eq!(users, [("m".to_owned(), 0), ("new".to_owned(), 1)]);
    }

    #[test]
    fn a_connector_shows_its_name() {
        let mut table = def("connector-table", 1, 1, json!({}));
        table.label = "Table".into();
        let form =
            json!({"name": "Table", "select": "operation", "items": [{"id": "row.list", "name": "List the rows"}]});
        table.connector = serde_json::from_value(form).unwrap();
        let mut f = flows();
        for (id, name, operation) in [("c", "", "row.list"), ("d", "Mine", "row.list"), ("e", "", "gone")] {
            f.push(json!({"id": id, "type": "connector-table", "z": "t", "x": 1, "y": 1, "name": name, "operation": operation}));
        }
        let names: Vec<_> = nodes(&f, "t", &[table]).into_iter().skip(2).map(|n| (n.name, n.title)).collect();
        let expected = [("Table: List the rows", "Table"), ("Mine", "Table"), ("Table", "Table")];
        assert_eq!(names, expected.map(|(name, title)| (name.to_owned(), title.to_owned())));
    }

    #[test]
    fn the_form_of_an_agent_has_its_tools_and_long_texts() {
        let mut agent = def("ai agent", 1, 1, json!({"links": [], "promptType": "msg", "query": ""}));
        agent.config = Map::from_iter([("links".into(), json!("ai tool[]"))]);
        agent.long = vec!["query".into()];
        let mut f = subflows();
        f.push(json!({"id": "t", "type": "tab"}));
        f.push(json!({"id": "agent", "type": "ai agent", "z": "t"}));
        for (id, z, name) in [("t1", "t", "weather"), ("t2", "s", "hidden"), ("t3", "t", "")] {
            f.push(json!({"id": id, "type": "ai tool", "z": z, "tool": name}));
        }
        let kinds: Vec<_> = fields(&f, "agent", Some(&agent)).into_iter().map(|f| f.kind).collect();
        let tools = [("t1", "weather"), ("t3", "t3")].map(|(id, name)| (id.to_owned(), name.to_owned()));
        assert_eq!(kinds[0], FieldKind::Nodes(tools.to_vec()));
        assert!(matches!(&kinds[1], FieldKind::Choice(types) if types.len() == 6));
        assert_eq!(kinds[2], FieldKind::LongText);
        // The order is the one of the Editor. A property that is not in its form comes last.
        agent.order = vec!["query".into(), "promptType".into()];
        let keys: Vec<_> = fields(&f, "agent", Some(&agent)).into_iter().map(|f| f.key).collect();
        assert_eq!(keys, ["query", "promptType", "links"]);
        agent.order.clear();
        // The `link` nodes keep their JSON text.
        agent.config = Map::from_iter([("links".into(), json!("link in[]"))]);
        assert_eq!(fields(&f, "agent", Some(&agent))[0].kind, FieldKind::Json);
    }

    #[test]
    fn a_new_node_does_not_cover_another() {
        let views = nodes(&flows(), "t", &[]);
        assert_eq!(free_place(&views, (109.0, 91.0)), (100.0, 160.0));
        assert_eq!(free_place(&views, (700.0, 100.0)), (700.0, 100.0));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let pan = zoom_pan((50.0, 80.0), (10.0, 20.0), 1.0, 2.0);
        assert_eq!(to_graph((50.0, 80.0), pan, 2.0), to_graph((50.0, 80.0), (10.0, 20.0), 1.0));
    }
}
