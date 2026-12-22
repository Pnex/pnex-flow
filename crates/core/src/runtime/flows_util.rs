// Licensed under the Apache License, Version 2.0
// Copyright Node-RED contributors (flows/util.js)

//! The flow configuration helpers of Node-RED `runtime/lib/flows/util.js`: `parseConfig`,
//! `diffNodes` and `diffConfigs`. A deploy uses them to know which nodes a new configuration
//! changes. They work on the flow JSON (`serde_json::Value`), as upstream works on the objects.
//!
//! The JavaScript objects of upstream share references: a tab, a node or a config node is the
//! same object in several maps. Here each map gets a copy of the final state of the node, which
//! is what the upstream maps show once `parseConfig` returns.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

/// `RED.util.compareObjects`: deep equality of two JSON values, `undefined` as `None`.
pub fn compare_objects(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Value::Number(x)), Some(Value::Number(y))) => x.as_f64() == y.as_f64(),
        (Some(Value::Array(x)), Some(Value::Array(y))) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| compare_objects(Some(x), Some(y)))
        }
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            x.len() == y.len() && x.iter().all(|(k, v)| compare_objects(Some(v), y.get(k)))
        }
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// The keys of an object in the order of a JavaScript `for...in`: array indexes first, ascending.
fn js_keys(map: &Map<String, Value>) -> Vec<String> {
    let is_index = |k: &str| k.parse::<u32>().is_ok_and(|n| n.to_string() == k && n != u32::MAX);
    let mut indexes: Vec<&String> = map.keys().filter(|k| is_index(k)).collect();
    indexes.sort_by_key(|k| k.parse::<u32>().unwrap_or(0));
    indexes.into_iter().chain(map.keys().filter(|k| !is_index(k))).cloned().collect()
}

/// `String(value)`: the key that a JavaScript object lookup `obj[value]` uses.
fn js_key(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => Some("null".to_owned()),
        Value::Number(n) => Some(match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i64),
            _ => n.to_string(),
        }),
        Value::Array(items) => Some(
            items
                .iter()
                .map(
                    |v| if v.is_null() { String::new() } else { js_key(v).unwrap_or_else(|| "[object Object]".into()) },
                )
                .collect::<Vec<_>>()
                .join(","),
        ),
        Value::Object(_) => Some("[object Object]".to_owned()),
    }
}

/// The targets of one output port: `wires[j][k]` for each `k`. A string port is indexed by
/// character, as JavaScript does.
fn port_targets(port: &Value) -> Vec<String> {
    match port {
        Value::Array(items) => items.iter().filter_map(js_key).collect(),
        Value::String(s) => s.chars().map(String::from).collect(),
        _ => Vec::new(),
    }
}

fn str_of<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.get(key).and_then(Value::as_str)
}

/// `diffNodes`: has a node a material change, apart from its position and its wires?
pub fn diff_nodes(old: Option<&Value>, new: &Value) -> bool {
    let Some(old) = old else { return true };
    let keys = |node: &Value| -> Vec<String> {
        let group = str_of(node, "type") == Some("group");
        node.as_object()
            .map(|m| {
                m.keys()
                    .filter(|k| !matches!(k.as_str(), "x" | "y" | "wires"))
                    .filter(|k| !group || !matches!(k.as_str(), "nodes" | "style" | "w" | "h"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    let (old_keys, new_keys) = (keys(old), keys(new));
    old_keys.len() != new_keys.len() || new_keys.iter().any(|k| !compare_objects(old.get(k), new.get(k)))
}

/// `validateConfig`: refuse a configuration with an id that Node-RED cannot use as a key
/// (`invalid_flow_id`).
pub fn validate_config(config: &[Value]) -> Result<(), super::flows_module::FlowsError> {
    fn check(id: Option<&Value>) -> Result<(), super::flows_module::FlowsError> {
        match id {
            Some(Value::String(id)) if matches!(id.as_str(), "__proto__" | "constructor" | "prototype") => {
                Err(super::flows_module::FlowsError {
                    code: "invalid_flow_id",
                    message: format!("Invalid id in flow configuration: {id}"),
                })
            }
            Some(Value::Array(ids)) => ids.iter().try_for_each(|id| check(Some(id))),
            _ => Ok(()),
        }
    }
    for n in config {
        for key in ["id", "z", "g", "type", "wires", "links"] {
            check(n.get(key))?;
        }
        if let Some(subflow) = str_of(n, "type").and_then(|t| t.strip_prefix("subflow:")) {
            check(Some(&subflow.into()))?;
        }
        match str_of(n, "type") {
            Some("group") => check(n.get("nodes"))?,
            Some("subflow") => {
                let ports = ["in", "out"].into_iter().filter_map(|k| n.get(k)?.as_array()).flatten();
                for wire in ports.chain(n.get("status")).filter_map(|p| p.get("wires")?.as_array()).flatten() {
                    check(wire.get("id"))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `parseConfig`: index a flow configuration by tab, subflow and config node.
/// `is_known_type` is the type registry lookup (`typeRegistry.get`).
pub fn parse_config(config: &[Value], is_known_type: &dyn Fn(&str) -> bool) -> Value {
    #[derive(Default)]
    struct Container {
        nodes: Vec<usize>,
        configs: Vec<usize>,
        groups: Vec<usize>,
        instances: Vec<usize>,
    }
    let mut all_nodes = Map::new();
    let mut work: Vec<Value> = config.to_vec();
    let mut flows: Vec<(String, usize)> = Vec::new();
    let mut subflows: Vec<(String, usize)> = Vec::new();
    let mut containers: HashMap<String, Container> = HashMap::new();
    let mut global_configs: Vec<(String, usize)> = Vec::new();
    let mut users: HashMap<String, Vec<String>> = HashMap::new();
    let mut missing: Vec<String> = Vec::new();

    for (i, n) in config.iter().enumerate() {
        let Some(id) = str_of(n, "id") else { continue };
        all_nodes.insert(id.to_owned(), n.clone());
        match str_of(n, "type") {
            Some("tab") => {
                flows.push((id.to_owned(), i));
                containers.insert(id.to_owned(), Container::default());
            }
            Some("subflow") => {
                subflows.push((id.to_owned(), i));
                containers.insert(id.to_owned(), Container::default());
            }
            _ => {}
        }
    }
    let is_tab = |z: &str, flows: &[(String, usize)]| flows.iter().any(|(id, _)| id == z);
    let is_subflow = |z: &str| subflows.iter().any(|(id, _)| id == z);

    let mut link_wires: Vec<(String, Vec<String>)> = Vec::new();
    fn link_entry<'a>(link_wires: &'a mut Vec<(String, Vec<String>)>, from: &str) -> &'a mut Vec<String> {
        if !link_wires.iter().any(|(id, _)| id == from) {
            link_wires.push((from.to_owned(), Vec::new()));
        }
        &mut link_wires.iter_mut().find(|(id, _)| id == from).expect("link entry").1
    }
    let mut link_add = |from: &str, to: &str| {
        let targets = link_entry(&mut link_wires, from);
        if !targets.iter().any(|t| t == to) {
            targets.push(to.to_owned());
        }
    };
    let mut link_out_nodes = Vec::new();
    for (i, n) in config.iter().enumerate() {
        let type_ = str_of(n, "type").unwrap_or_default();
        let id = str_of(n, "id").unwrap_or_default().to_owned();
        if type_ == "tab" || type_ == "subflow" {
            continue;
        }
        let z = str_of(n, "z").unwrap_or_default().to_owned();
        if type_ == "group" {
            if let Some(c) = containers.get_mut(&z) {
                c.groups.push(i);
            }
            continue;
        }
        let subflow_type = type_.strip_prefix("subflow:");
        let is_missing = match subflow_type {
            Some(sf) => !is_subflow(sf),
            None => !is_known_type(type_),
        };
        if is_missing && !missing.iter().any(|t| t == type_) {
            missing.push(type_.to_owned());
        }
        let has_container = containers.contains_key(&z);
        if n.get("x").is_some() && n.get("y").is_some() {
            if let Some(sf) = subflow_type {
                work[i]["subflow"] = Value::String(sf.to_owned());
                if let Some(c) = containers.get_mut(sf).filter(|_| is_subflow(sf)) {
                    c.instances.push(i);
                }
            }
            if has_container {
                containers.get_mut(&z).expect("container").nodes.push(i);
            }
        } else if has_container {
            containers.get_mut(&z).expect("container").configs.push(i);
        } else {
            global_configs.push((id.clone(), i));
            users.insert(id.clone(), Vec::new());
        }
        let links = n.get("links").and_then(Value::as_array).map(|l| l.iter().filter_map(js_key).collect::<Vec<_>>());
        match (type_, links) {
            ("link in", Some(links)) => links.iter().for_each(|out| link_add(out, &id)),
            ("link out", Some(links)) => {
                links.iter().for_each(|target| link_add(&id, target));
                link_out_nodes.push(i);
            }
            _ => {}
        }
    }
    drop(link_add);
    for i in link_out_nodes {
        let id = str_of(&config[i], "id").unwrap_or_default();
        let targets = link_wires.iter().find(|(k, _)| k == id).map(|(_, t)| t.clone()).unwrap_or_default();
        work[i]["wires"] = json!([targets]);
    }

    let mut added_tabs: Vec<(String, Container)> = Vec::new();
    for (i, n) in config.iter().enumerate() {
        let type_ = str_of(n, "type").unwrap_or_default();
        if matches!(type_, "tab" | "subflow" | "group") {
            continue;
        }
        let id = str_of(n, "id").unwrap_or_default().to_owned();
        for (prop, value) in n.as_object().into_iter().flatten() {
            if matches!(prop.as_str(), "id" | "wires" | "type" | "_users") {
                continue;
            }
            if let Some(key) = js_key(value)
                && let Some(list) = users.get_mut(&key)
            {
                list.push(id.clone());
            }
        }
        let Some(z) = str_of(n, "z").filter(|z| !z.is_empty() && !is_subflow(z)) else { continue };
        if !is_tab(z, &flows) && !added_tabs.iter().any(|(t, _)| t == z) {
            added_tabs.push((z.to_owned(), Container::default()));
        }
        if let Some((_, tab)) = added_tabs.iter_mut().find(|(t, _)| t == z) {
            if n.get("x").is_some() && n.get("y").is_some() {
                tab.nodes.push(i);
            } else {
                tab.configs.push(i);
            }
        }
    }

    let by_id = |indexes: &[usize]| -> Value {
        Value::Object(
            indexes.iter().map(|&i| (str_of(&work[i], "id").unwrap_or_default().to_owned(), work[i].clone())).collect(),
        )
    };
    let mut out_flows = Map::new();
    for (id, i) in &flows {
        let c = &containers[id];
        let mut tab = work[*i].clone();
        tab["subflows"] = json!({});
        tab["configs"] = by_id(&c.configs);
        tab["nodes"] = by_id(&c.nodes);
        tab["groups"] = by_id(&c.groups);
        out_flows.insert(id.clone(), tab);
    }
    for (id, c) in &added_tabs {
        let tab =
            json!({"type": "tab", "id": id, "subflows": {}, "configs": by_id(&c.configs), "nodes": by_id(&c.nodes)});
        out_flows.insert(id.clone(), tab);
    }
    let mut out_subflows = Map::new();
    for (id, i) in &subflows {
        let c = &containers[id];
        let mut subflow = work[*i].clone();
        subflow["configs"] = by_id(&c.configs);
        subflow["nodes"] = by_id(&c.nodes);
        subflow["groups"] = by_id(&c.groups);
        subflow["instances"] = Value::Array(c.instances.iter().map(|&i| work[i].clone()).collect());
        out_subflows.insert(id.clone(), subflow);
    }
    let mut out_configs = Map::new();
    for (id, i) in &global_configs {
        let mut node = work[*i].clone();
        node["_users"] = json!(users[id]);
        out_configs.insert(id.clone(), node);
    }
    json!({
        "allNodes": all_nodes,
        "subflows": out_subflows,
        "configs": out_configs,
        "flows": out_flows,
        "missingTypes": missing,
    })
}

/// The result of `diffConfigs`: the ids of the nodes a new configuration changes.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct ConfigDiff {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub rewired: Vec<String>,
    pub linked: Vec<String>,
    #[serde(rename = "flowChanged")]
    pub flow_changed: Vec<String>,
    #[serde(rename = "globalConfigChanged")]
    pub global_config_changed: bool,
}

/// `diffConfigs`: compare two results of [`parse_config`].
pub fn diff_configs(old_config: Option<&Value>, new_config: &Value) -> ConfigDiff {
    let obj = |v: Option<&Value>, key: &str| -> Map<String, Value> {
        v.and_then(|v| v.get(key)).and_then(Value::as_object).cloned().unwrap_or_default()
    };
    let old_flows = obj(old_config, "flows");
    let old_all = obj(old_config, "allNodes");
    let new_flows = obj(Some(new_config), "flows");
    let new_all = obj(Some(new_config), "allNodes");

    // The maps of upstream: id -> the node (or `true`, which upstream also stores).
    let mut added = Map::new();
    let mut removed = Map::new();
    let mut changed = Map::new();
    let mut flow_changed = Map::new();
    let mut wiring_changed = Map::new();
    let mut changed_subflows = Map::new();
    let mut global_config_changed = false;
    let mut link_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut all_nested_groups = Vec::new();
    let z_of = |v: &Value| v.get("z").and_then(js_key);
    let is_subflow = |v: &Value| str_of(v, "type") == Some("subflow");

    for id in js_keys(&old_flows) {
        if !new_flows.contains_key(&id) {
            removed.insert(id.clone(), old_all.get(&id).cloned().unwrap_or(Value::Null));
        }
    }
    for id in js_keys(&old_flows) {
        if let Some(new_flow) = new_flows.get(&id) {
            let disabled = |f: &Value| f.get("disabled").is_some_and(|d| d.as_bool().unwrap_or(!d.is_null()));
            let (original, new) = (disabled(&old_flows[&id]), disabled(new_flow));
            if original != new {
                let node = old_all.get(&id).cloned().unwrap_or(Value::Null);
                if original {
                    added.insert(id, node)
                } else {
                    removed.insert(id, node)
                };
            }
        }
    }

    // Marks the container of a node as changed; returns whether it is a subflow.
    fn mark_container(
        z: Option<String>,
        new_all: &Map<String, Value>,
        changed: &mut Map<String, Value>,
        changed_subflows: &mut Map<String, Value>,
    ) -> bool {
        let Some(z) = z else { return false };
        let Some(container) = new_all.get(&z) else { return false };
        changed.insert(z.clone(), container.clone());
        if str_of(container, "type") == Some("subflow") {
            changed_subflows.insert(z, container.clone());
            return true;
        }
        false
    }

    for id in js_keys(&old_all) {
        let node = &old_all[&id];
        if str_of(node, "type") != Some("tab") {
            if let Some(wires) = node.get("wires").and_then(Value::as_array) {
                link_map.entry(id.clone()).or_default();
                for port in wires {
                    for target in port_targets(port) {
                        link_map.get_mut(&id).expect("link map").push(target.clone());
                        if old_all.contains_key(&target) {
                            link_map.entry(target).or_default().push(id.clone());
                        }
                    }
                }
            }
            let z = z_of(node);
            if z.as_ref().is_some_and(|z| removed.contains_key(z)) || !new_all.contains_key(&id) {
                removed.insert(id.clone(), node.clone());
                if !z.as_ref().is_some_and(|z| removed.contains_key(z)) {
                    mark_container(z, &new_all, &mut changed, &mut changed_subflows);
                }
            } else if z.as_ref().is_some_and(|z| added.contains_key(z)) {
                added.insert(id.clone(), node.clone());
            } else {
                let new_node = &new_all[&id];
                let truthy = |v: Option<&Value>| {
                    v.is_some_and(|v| {
                        !matches!(v, Value::Null | Value::Bool(false)) && v != &json!(0) && v != &json!("")
                    })
                };
                if !truthy(node.get("d")) && truthy(new_node.get("d")) {
                    removed.insert(id.clone(), node.clone());
                }
                if diff_nodes(Some(node), new_node) || truthy(new_node.get("credentials")) {
                    changed.insert(id.clone(), new_node.clone());
                    if is_subflow(new_node) {
                        changed_subflows.insert(id.clone(), new_node.clone());
                    }
                    if mark_container(z_of(new_node), &new_all, &mut changed, &mut changed_subflows) {
                        changed.remove(&id);
                    }
                    if str_of(new_node, "type") == Some("global-config") {
                        global_config_changed = true;
                    }
                }
                if !compare_objects(node.get("wires"), new_node.get("wires")) {
                    wiring_changed.insert(id.clone(), new_node.clone());
                    if mark_container(z_of(new_node), &new_all, &mut changed, &mut changed_subflows) {
                        wiring_changed.remove(&id);
                    }
                }
            }
        } else if !removed.contains_key(&id) {
            let env = |v: Option<&Value>| v.and_then(|v| v.get("env")).map(Value::to_string);
            if env(Some(node)) != env(new_all.get(&id)) {
                flow_changed.insert(id.clone(), new_all.get(&id).cloned().unwrap_or(Value::Null));
            }
        }
    }

    for id in js_keys(&new_all) {
        let node = &new_all[&id];
        if str_of(node, "type") == Some("group") {
            if node.get("g").is_some_and(|g| !g.is_null()) {
                all_nested_groups.push(node.clone());
            }
            if changed.contains_key(&id) {
                for nid in node.get("nodes").and_then(Value::as_array).into_iter().flatten().filter_map(js_key) {
                    changed.entry(nid).or_insert(Value::Bool(true));
                }
            }
        }
        if let Some(wires) = node.get("wires").and_then(Value::as_array) {
            link_map.entry(id.clone()).or_default();
            for port in wires {
                for target in port_targets(port) {
                    let links = link_map.get_mut(&id).expect("link map");
                    if !links.contains(&target) {
                        links.push(target.clone());
                    }
                    if new_all.contains_key(&target) {
                        let back = link_map.entry(target).or_default();
                        if !back.contains(&id) {
                            back.push(id.clone());
                        }
                    }
                }
            }
        }
        if !old_all.contains_key(&id) {
            added.insert(id.clone(), node.clone());
            if mark_container(z_of(node), &new_all, &mut changed, &mut changed_subflows) {
                added.remove(&id);
            }
        }
    }

    // Nodes that reference a changed or removed node (a config node, a group) change too.
    loop {
        let mut made_change = false;
        for id in js_keys(&new_all) {
            let node = &new_all[&id];
            for (prop, value) in node.as_object().into_iter().flatten() {
                if matches!(prop.as_str(), "z" | "id" | "wires") {
                    continue;
                }
                let Some(key) = js_key(value) else { continue };
                let origin = changed.get(&key).cloned();
                if (origin.is_some() || removed.contains_key(&key)) && !changed.contains_key(&id) {
                    if prop == "g"
                        && origin.as_ref().is_some_and(|o| str_of(o, "type") == Some("group"))
                        && old_all.get(&id).is_some_and(|old| old.get("g") == node.get("g"))
                    {
                        continue;
                    }
                    made_change = true;
                    changed.insert(id.clone(), node.clone());
                    if let Some(z) = z_of(node)
                        && let Some(container) = new_all.get(&z)
                    {
                        changed.insert(z.clone(), container.clone());
                        if is_subflow(container) {
                            changed_subflows.insert(z, container.clone());
                        }
                    }
                }
            }
        }
        if !made_change {
            break;
        }
    }

    // A node inside a subflow template is a change of the subflow.
    for id in js_keys(&new_all) {
        if z_of(&new_all[&id]).and_then(|z| new_all.get(&z)).is_some_and(is_subflow) {
            changed.remove(&id);
        }
    }

    loop {
        let mut made_change = false;
        for group in &all_nested_groups {
            let id = str_of(group, "id").unwrap_or_default().to_owned();
            if !changed.contains_key(&id) && group.get("g").and_then(js_key).is_some_and(|g| changed.contains_key(&g)) {
                changed.insert(id.clone(), Value::Bool(true));
                made_change = true;
            }
            if changed.contains_key(&id) {
                for nid in group.get("nodes").and_then(Value::as_array).into_iter().flatten().filter_map(js_key) {
                    if !changed.contains_key(&nid) {
                        changed.insert(nid, Value::Bool(true));
                        made_change = true;
                    }
                }
            }
        }
        if !made_change {
            break;
        }
    }

    let mut stack: Vec<String> = js_keys(&changed_subflows);
    while let Some(subflow_id) = stack.pop() {
        let instance_type = format!("subflow:{subflow_id}");
        for id in js_keys(&new_all) {
            let node = &new_all[&id];
            if str_of(node, "type") == Some(instance_type.as_str()) && !changed.contains_key(&id) {
                changed.insert(id.clone(), node.clone());
                if let Some(z) = z_of(node)
                    && !changed.contains_key(&z)
                    && let Some(container) = new_all.get(&z)
                {
                    changed.insert(z.clone(), container.clone());
                    if is_subflow(container) {
                        stack.push(z);
                        changed.remove(&id);
                    }
                }
            }
        }
    }

    let mut diff = ConfigDiff {
        added: js_keys(&added),
        changed: js_keys(&changed),
        removed: js_keys(&removed),
        rewired: js_keys(&wiring_changed),
        linked: Vec::new(),
        flow_changed: js_keys(&flow_changed),
        global_config_changed,
    };
    // Mark the nodes wired to a modified node.
    let mut modified: Vec<String> =
        diff.added.iter().chain(&diff.changed).chain(&diff.removed).chain(&diff.rewired).cloned().collect();
    let mut visited = HashSet::new();
    while let Some(node) = modified.pop() {
        if visited.insert(node.clone())
            && let Some(links) = link_map.get(&node)
        {
            if !changed.contains_key(&node)
                && !added.contains_key(&node)
                && !removed.contains_key(&node)
                && !wiring_changed.contains_key(&node)
            {
                diff.linked.push(node.clone());
            }
            modified.extend(links.iter().cloned());
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_keys_put_array_indexes_first() {
        let map = json!({"b": 1, "2": 1, "a": 1, "1": 1}).as_object().cloned().unwrap();
        assert_eq!(js_keys(&map), ["1", "2", "b", "a"]);
    }

    #[test]
    fn diff_spots_a_changed_property_and_its_linked_node() {
        let config = json!([{"id":"1","type":"test","foo":"a","wires":[]},{"id":"2","type":"test","wires":[["1"]]}]);
        let mut new_config = config.clone();
        new_config[0]["foo"] = json!("b");
        let known = |_: &str| true;
        let old = parse_config(config.as_array().unwrap(), &known);
        let new = parse_config(new_config.as_array().unwrap(), &known);
        let diff = diff_configs(Some(&old), &new);
        assert_eq!((diff.changed, diff.linked), (vec!["1".to_owned()], vec!["2".to_owned()]));
    }
}
