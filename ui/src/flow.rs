//! The flows of the Admin API as the App edits them. The nodes stay raw JSON,
//! so a deploy never loses a property that the App does not know. As in
//! Node-RED, `x` and `y` are the centre of a node.

use serde::Deserialize;
use serde_json::{Map, Value, json};

pub const NODE_W: f64 = 184.0;
const NODE_H: f64 = 48.0;
const PORT_PITCH: f64 = 20.0;
pub const GRID: f64 = 20.0;
pub const ZOOM_MIN: f64 = 0.4;
pub const ZOOM_MAX: f64 = 2.0;

/// The properties that the canvas owns: the JSON form does not show them.
const CANVAS_KEYS: [&str; 6] = ["id", "type", "z", "x", "y", "wires"];

/// A node type, from the `registerType` call of its editor file.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct NodeDef {
    #[serde(rename = "type")]
    pub kind: String,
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
}

/// How the form shows a property. It follows the value, so the form never changes its JSON type.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text,
    /// A string of several lines: code, a template, a description.
    LongText,
    Number,
    Bool,
    /// The id of a configuration node of the type `kind`.
    Config {
        kind: String,
        nodes: Vec<ConfigNode>,
    },
    /// A list, an object or `null`.
    Json,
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

const LONG_TEXT: [&str; 5] = ["func", "initialize", "finalize", "template", "info"];

/// The form of a node: its own properties, then those of its type that it does not have.
pub fn fields(flows: &[Value], id: &str, def: Option<&NodeDef>) -> Vec<Field> {
    let node = find(flows, id).and_then(Value::as_object).cloned().unwrap_or_default();
    let mut all = node;
    if let Some(def) = def {
        for (key, value) in def.defaults.iter().chain(def.config.iter().map(|(k, _)| (k, &Value::Null))) {
            all.entry(key.clone()).or_insert(value.clone());
        }
    }
    all.into_iter()
        .filter(|(key, _)| !CANVAS_KEYS.contains(&key.as_str()))
        .map(|(key, value)| {
            let config = def.and_then(|d| d.config.get(&key)).and_then(Value::as_str);
            let kind = match (&value, config) {
                (Value::String(_) | Value::Null, Some(kind)) => {
                    let nodes = config_nodes(flows).into_iter().filter(|n| n.kind == kind).collect();
                    FieldKind::Config { kind: kind.to_owned(), nodes }
                }
                (Value::String(s), _) if s.contains('\n') || LONG_TEXT.contains(&key.as_str()) => FieldKind::LongText,
                (Value::String(_), _) => FieldKind::Text,
                (Value::Number(_), _) => FieldKind::Number,
                (Value::Bool(_), _) => FieldKind::Bool,
                _ => FieldKind::Json,
            };
            Field { key, kind }
        })
        .collect()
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

/// Whether a value of `node` is `id`, at any depth: an environment variable can hold the id too.
fn refers_to(node: &Value, id: &str) -> bool {
    match node {
        Value::String(s) => s == id,
        Value::Array(items) => items.iter().any(|v| refers_to(v, id)),
        Value::Object(map) => map.values().any(|v| refers_to(v, id)),
        _ => false,
    }
}

/// One node of the open flow, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeView {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub disabled: bool,
    pub has_input: bool,
    pub wires: Vec<Vec<String>>,
}

impl NodeView {
    pub fn height(&self) -> f64 {
        NODE_H.max((self.wires.len() + 1) as f64 * PORT_PITCH)
    }
    pub fn left(&self) -> f64 {
        self.x - NODE_W / 2.0
    }
    pub fn top(&self) -> f64 {
        self.y - self.height() / 2.0
    }
    /// Height of an output port, from the top of the node.
    pub fn port_y(&self, port: usize) -> f64 {
        self.height() * (port + 1) as f64 / (self.wires.len() + 1) as f64
    }
    pub fn output(&self, port: usize) -> (f64, f64) {
        (self.left() + NODE_W, self.top() + self.port_y(port))
    }
    pub fn input(&self) -> (f64, f64) {
        (self.left(), self.y)
    }
    fn contains(&self, p: (f64, f64)) -> bool {
        (self.left()..=self.left() + NODE_W).contains(&p.0) && (self.top()..=self.top() + self.height()).contains(&p.1)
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

/// The tab `id`: its name, and whether Node-RED has it locked. `None` when it is not a tab.
pub fn tab(flows: &[Value], id: &str) -> Option<(String, bool)> {
    let tab = find(flows, id).filter(|v| text(v, "type") == "tab")?;
    let label = text(tab, "label");
    let name = if label.is_empty() { id } else { label };
    Some((name.to_owned(), tab.get("locked").and_then(Value::as_bool).unwrap_or(false)))
}

/// The nodes on the tab `z`. Groups and configuration nodes have no place on the canvas.
pub fn nodes(flows: &[Value], z: &str, defs: &[NodeDef]) -> Vec<NodeView> {
    flows
        .iter()
        .filter(|v| text(v, "z") == z && text(v, "type") != "group")
        .filter_map(|v| {
            let kind = text(v, "type");
            let subflow = kind.strip_prefix("subflow:").and_then(|id| find(flows, id));
            let has_input = match subflow {
                Some(s) => s.get("in").and_then(Value::as_array).is_some_and(|p| !p.is_empty()),
                // A type without a definition can have an input: do not refuse the wire.
                None => defs.iter().find(|d| d.kind == kind).is_none_or(|d| d.inputs > 0),
            };
            let name = [text(v, "name"), subflow.map_or("", |s| text(s, "name")), kind]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or_default();
            Some(NodeView {
                id: text(v, "id").to_owned(),
                kind: if subflow.is_some() { "subflow".to_owned() } else { kind.to_owned() },
                name: name.to_owned(),
                x: v.get("x")?.as_f64()?,
                y: v.get("y")?.as_f64()?,
                disabled: v.get("d").and_then(Value::as_bool).unwrap_or(false),
                has_input,
                wires: serde_json::from_value(v.get("wires").cloned().unwrap_or(json!([]))).unwrap_or_default(),
            })
        })
        .collect()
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
    while nodes.iter().any(|n| (n.x - x).abs() < NODE_W && (n.y - y).abs() < (n.height() + NODE_H) / 2.0) {
        y += GRID;
    }
    (x, y)
}

pub fn snap(v: f64) -> f64 {
    (v / GRID).round() * GRID
}

pub fn move_node(flows: &mut [Value], id: &str, x: f64, y: f64) {
    if let Some(node) = find_mut(flows, id) {
        // Whole numbers, as the Node-RED editor writes them.
        node["x"] = json!(x.round() as i64);
        node["y"] = json!(y.round() as i64);
    }
}

/// Adds the wire, or removes it when it is there.
pub fn toggle_wire(flows: &mut [Value], from: &str, port: usize, to: &str) {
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
pub fn remove_node(flows: &mut Vec<Value>, id: &str) {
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

/// The properties of a node as JSON text, without those of the canvas.
pub fn properties(flows: &[Value], id: &str) -> String {
    let mut node = find(flows, id).and_then(Value::as_object).cloned().unwrap_or_default();
    node.retain(|k, _| !CANVAS_KEYS.contains(&k.as_str()));
    serde_json::to_string_pretty(&node).unwrap_or_default()
}

/// Replaces the properties of a node. The number of ports follows `outputs`.
pub fn set_properties(flows: &mut [Value], id: &str, json_text: &str) -> Result<(), String> {
    let new: Map<String, Value> = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    if let Some(key) = CANVAS_KEYS.iter().find(|k| new.contains_key(**k)) {
        return Err(format!("`{key}`"));
    }
    let Some(Value::Object(node)) = find_mut(flows, id) else { return Ok(()) };
    let outputs = new.get("outputs").and_then(Value::as_u64);
    node.retain(|k, _| CANVAS_KEYS.contains(&k.as_str()));
    node.extend(new);
    if let (Some(n), Some(Value::Array(ports))) = (outputs, node.get_mut("wires")) {
        ports.resize(n as usize, json!([]));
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
    let (x1, y1) = (max(|n| n.left() + NODE_W), max(|n| n.top() + n.height()));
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
