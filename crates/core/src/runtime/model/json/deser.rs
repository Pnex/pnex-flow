use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::utils::topo::TopologicalSorter;
use serde::Deserialize;
use serde::Deserializer;
use serde::de;
use serde_json::Map as JsonMap;
use serde_json::Value as JsonValue;

use crate::PnexFlowError;
use crate::runtime::model::ElementId;
use crate::text::json::{EMPTY_ARRAY, JsonValueExt, option_value_equals_str};

use super::*;

pub fn load_flows_json_value(root_jv: JsonValue) -> crate::Result<ResolvedFlows> {
    load_flows_json_value_with(root_jv, &|_| false)
}

/// The id of the flow that holds the flow nodes without `z` (Node-RED's `global` flow).
pub const GLOBAL_FLOW_ID: &str = "global";

/// `load_flows_json_value`, where `is_flow_node(type)` tells if a node without `z` is a flow node.
///
/// Node-RED runs such a node in its `global` flow, with the config nodes: here it goes to an
/// implicit tab `GLOBAL_FLOW_ID`.
pub fn load_flows_json_value_with(
    root_jv: JsonValue,
    is_flow_node: &dyn Fn(&str) -> bool,
) -> crate::Result<ResolvedFlows> {
    let mut preprocessed = preprocess_subflows(root_jv)?;
    preprocess_merge_subflow_env(&mut preprocessed)?;
    let all_values = preprocessed
        .as_array()
        .ok_or(PnexFlowError::BadFlowsJson("Cannot convert the value into an array".to_owned()))?;

    let mut flows = HashMap::new();
    let mut groups = HashMap::new();
    let mut flow_nodes = HashMap::new();
    let mut global_nodes = Vec::new();

    let mut flow_topo_sort = TopologicalSorter::<ElementId>::new();
    let mut group_topo_sort = TopologicalSorter::<ElementId>::new();
    let mut node_topo_sort = TopologicalSorter::<ElementId>::new();

    for jobject in all_values.iter() {
        if let Some(obj) = jobject.as_object() {
            if let (Some(ele_id), Some(type_value)) =
                (obj.get("id").and_then(parse_red_id_value), obj.get_str("type").map(|x| parse_red_type_value(x)))
            {
                match type_value.red_type {
                    "tab" => {
                        let deps = obj.get_flow_dependencies(all_values);
                        flow_topo_sort.add_vertex(ele_id);
                        flow_topo_sort.add_deps(ele_id, deps);
                        flows.insert(ele_id, jobject.clone());
                    }

                    "subflow" => {
                        if type_value.id.is_some() {
                            // "subflow:aabbccddee" We got a node that links to the subflow
                            let deps = obj.get_flow_node_dependencies();
                            node_topo_sort.add_vertex(ele_id);
                            node_topo_sort.add_deps(ele_id, deps);
                            flow_nodes.insert(ele_id, jobject.clone());
                        } else {
                            // We got the "subflow" itself
                            let deps = obj.get_subflow_dependencies(all_values);
                            flow_topo_sort.add_vertex(ele_id);
                            flow_topo_sort.add_deps(ele_id, deps);
                            flows.insert(ele_id, jobject.clone());
                        }
                    }

                    "group" => match obj.get("z") {
                        Some(_) => {
                            let g: RedGroupConfig = serde_json::from_value(jobject.clone())?;
                            group_topo_sort.add_vertex(ele_id);
                            if let Some(parent_id) = &g.g {
                                group_topo_sort.add_dep(ele_id, *parent_id);
                            }
                            groups.insert(ele_id, g);
                        }
                        None => {
                            return Err(
                                PnexFlowError::BadFlowsJson("The group must have a 'z' property".to_owned()).into()
                            );
                        }
                    },

                    "comment" => (),

                    // Dynamic nodes
                    _ => match obj.get("z") {
                        Some(_) => {
                            let deps = obj.get_flow_node_dependencies();
                            node_topo_sort.add_vertex(ele_id);
                            node_topo_sort.add_deps(ele_id, deps);
                            flow_nodes.insert(ele_id, jobject.clone());
                        }
                        None if is_flow_node(type_value.red_type) => {
                            let mut node = jobject.clone();
                            node["z"] = JsonValue::from(GLOBAL_FLOW_ID);
                            let global_flow_id = parse_red_id_str(GLOBAL_FLOW_ID).expect("global flow id");
                            if let std::collections::hash_map::Entry::Vacant(entry) = flows.entry(global_flow_id) {
                                flow_topo_sort.add_vertex(global_flow_id);
                                entry.insert(serde_json::json!({"id": GLOBAL_FLOW_ID, "type": "tab"}));
                            }
                            node_topo_sort.add_vertex(ele_id);
                            node_topo_sort
                                .add_deps(ele_id, node.as_object().expect("object").get_flow_node_dependencies());
                            flow_nodes.insert(ele_id, node);
                        }
                        None => {
                            let global_config: RedGlobalNodeConfig = serde_json::from_value(jobject.clone())?;
                            global_nodes.push(global_config);
                        }
                    },
                }
            }
        } else {
            return Err(PnexFlowError::BadFlowsJson("The entry in `flows.json` must be an object".to_owned()).into());
        }
    }

    let mut sorted_flows = Vec::new();
    for flow_id in flow_topo_sort.dependency_sort().iter() {
        let flow = flows
            .remove(flow_id)
            .ok_or(PnexFlowError::BadFlowsJson(format!("Cannot find the flow_id('{flow_id}') in flows")))?;
        sorted_flows.push(flow);
    }

    let mut sorted_flow_groups = Vec::new();
    for group_id in group_topo_sort.dependency_sort().iter() {
        let group = groups
            .remove(group_id)
            .ok_or(PnexFlowError::BadFlowsJson(format!("Cannot find the group_id('{group_id}') in flows")))?;
        sorted_flow_groups.push(group);
    }

    let mut sorted_flow_nodes = Vec::new();
    for node_id in node_topo_sort.dependency_sort().iter() {
        // We check for cycle errors before usage
        if let Some(node) = flow_nodes.remove(node_id) {
            log::debug!(
                "SORTED_NODES: node.id='{}', node.name='{}', node.type='{}'",
                node_id,
                node.get_str_or("name", ""),
                node.get_str_or("type", "")
            );
            sorted_flow_nodes.push(node);
        } else {
            return Err(PnexFlowError::BadFlowsJson(format!("Cannot find the node id '{node_id}'")).into());
        }
    }

    let source_index: HashMap<ElementId, usize> = all_values
        .iter()
        .enumerate()
        .filter_map(|(i, v)| Some((v.get("id").and_then(parse_red_id_value)?, i)))
        .collect();
    let mut flow_configs = Vec::with_capacity(flows.len());
    for (flow_ordering, flow) in sorted_flows.into_iter().enumerate() {
        let mut flow_config: RedFlowConfig = serde_json::from_value(flow)?;
        flow_config.ordering = flow_ordering;

        flow_config.subflow_node_id = if flow_config.type_name == "subflow" {
            let key_type = format!("subflow:{}", flow_config.id);
            let node = all_values.iter().find(|x| x.get_str("type").is_some_and(|y| y == key_type));
            node.and_then(|x| x.get("id")).and_then(parse_red_id_value)
        } else {
            None
        };

        flow_config.groups = sorted_flow_groups.iter().filter(|x| x.z == flow_config.id).cloned().collect();

        let owned_node_jvs =
            sorted_flow_nodes.iter().filter(|x| x.get("z").and_then(parse_red_id_value) == Some(flow_config.id));

        for (i, flow_node_jv) in owned_node_jvs.into_iter().enumerate() {
            let mut node_config: RedFlowNodeConfig = serde_json::from_value(flow_node_jv.clone())?;
            node_config.red_id = flow_node_jv.get("id").and_then(JsonValue::as_str).unwrap_or_default().to_owned();
            node_config.ordering = i;
            node_config.source_index = source_index.get(&node_config.id).copied().unwrap_or(usize::MAX);
            flow_config.nodes.push(node_config);
        }

        flow_configs.push(flow_config);
    }

    Ok(ResolvedFlows { flows: flow_configs, global_nodes })
}

fn preprocess_subflows(jv_root: JsonValue) -> crate::Result<JsonValue> {
    let elements = jv_root
        .as_array()
        .ok_or_else(|| PnexFlowError::BadFlowsJson("Cannot convert the value into an array".to_owned()))?;
    let definitions: HashSet<&str> =
        elements.iter().filter(|x| x.get_str("type") == Some("subflow")).filter_map(|x| x.get_str("id")).collect();

    // Upstream keeps a subflow without an instance as a template that runs nothing: only the
    // instances outside every subflow are expanded, and each one expands the instances it holds.
    let mut new_elements = Vec::new();
    let mut rest = Vec::new();
    for jv in elements.iter() {
        if jv.get_str("type") == Some("subflow") || jv.get_str("z").is_some_and(|z| definitions.contains(z)) {
            continue;
        }
        if subflow_id_of(jv).is_some() {
            expand_subflow_instance(jv.clone(), elements, &mut Vec::new(), &mut new_elements)?;
        } else {
            rest.push(jv.clone());
        }
    }
    new_elements.extend(rest);

    Ok(JsonValue::Array(new_elements))
}

/// The id of the definition when `node` is an instance of a subflow.
fn subflow_id_of(node: &JsonValue) -> Option<&str> {
    match node.get_str("type")?.split_once(':') {
        Some(("subflow", subflow_id)) => Some(subflow_id),
        _ => None,
    }
}

/// Push a copy of the definition, the instance and a copy of each child, with ids of this instance
/// only (upstream `Subflow`). `path` has the definitions being expanded.
fn expand_subflow_instance(
    mut instance: JsonValue,
    elements: &[JsonValue],
    path: &mut Vec<String>,
    new_elements: &mut Vec<JsonValue>,
) -> crate::Result<()> {
    let subflow_id = subflow_id_of(&instance).unwrap_or_default().to_owned();
    let mut subflow = elements
        .iter()
        .find(|x| x.get_str("type") == Some("subflow") && x.get_str("id") == Some(&subflow_id))
        .cloned()
        .ok_or_else(|| {
            PnexFlowError::BadFlowsJson(format!(
                "Cannot find the subflow of the subflow instance node(id='{}', type='{}', name='{}')",
                instance.get_str_or("id", ""),
                instance.get_str_or("type", ""),
                instance.get_str_or("name", "")
            ))
        })?;
    if path.contains(&subflow_id) {
        return Err(PnexFlowError::BadFlowsJson(format!("The subflow '{subflow_id}' contains itself")).into());
    }
    let instance_id = instance
        .get_str("id")
        .ok_or_else(|| PnexFlowError::BadFlowsJson("A subflow instance must have a string 'id' property".to_owned()))?;

    // Derived from the instance, so the contexts of the subflow and of its nodes survive a restart.
    let subflow_new_id = parse_red_id_str(&format!("{instance_id}-{subflow_id}"))
        .ok_or_else(|| PnexFlowError::BadFlowsJson(format!("Cannot parse id: '{instance_id}'")))?;
    let mut id_map = HashMap::from([(subflow_id.clone(), subflow_new_id.to_string())]);
    let children: Vec<JsonValue> = elements.iter().filter(|x| x.get_str("z") == Some(&subflow_id)).cloned().collect();
    for child in children.iter() {
        let old_child_id = child.get_str("id").ok_or_else(|| {
            PnexFlowError::BadFlowsJson("A node inside a subflow must have a string 'id' property".to_owned())
        })?;
        id_map.insert(old_child_id.to_owned(), generate_new_xored_id(subflow_new_id, old_child_id)?.to_string());
    }

    // Keep the type the editor wrote: status and error sources report it.
    instance["_red_type"] = instance["type"].clone();
    instance["type"] = JsonValue::String(format!("subflow:{subflow_new_id}"));
    remap_subflow_element(&mut subflow, &id_map)?;
    new_elements.push(subflow);
    new_elements.push(instance);

    path.push(subflow_id);
    let mut nested = Vec::new();
    for mut child in children {
        remap_subflow_element(&mut child, &id_map)?;
        if subflow_id_of(&child).is_some() {
            nested.push(child);
        } else {
            new_elements.push(child);
        }
    }
    for child in nested {
        expand_subflow_instance(child, elements, path, new_elements)?;
    }
    path.pop();
    Ok(())
}

/// Replace the ids of `id_map` in a definition or in a child of it.
fn remap_subflow_element(node: &mut JsonValue, id_map: &HashMap<String, String>) -> crate::Result<()> {
    let remap = |value: &mut JsonValue| {
        if let JsonValue::String(id) = value
            && let Some(new_id) = id_map.get(id.as_str())
        {
            *id = new_id.clone();
        }
    };
    let node = node
        .as_object_mut()
        .ok_or_else(|| PnexFlowError::BadFlowsJson("A subflow element must be an object".to_owned()))?;

    // Upstream `remapSubflowNodes`: any property can name a node of the subflow (`z`, `g`, the
    // config node of a node).
    for (_, value) in node.iter_mut() {
        remap(value);
    }

    if let Some(wires) = node.get_mut("wires").and_then(|x| x.as_array_mut()) {
        for wire in wires {
            wire.as_array_mut()
                .ok_or_else(|| PnexFlowError::BadFlowsJson("A 'wires' entry must be an array of node ids".to_owned()))?
                .iter_mut()
                .for_each(remap);
        }
    }

    // `scope`: complete, catch and status. `links`: the link nodes. `nodes`: the groups.
    for key in ["scope", "links", "nodes"] {
        if let Some(ids) = node.get_mut(key).and_then(|x| x.as_array_mut()) {
            ids.iter_mut().for_each(remap);
        }
    }

    // The ports of a definition
    for key in ["in", "out"] {
        if let Some(JsonValue::Array(ports)) = node.get_mut(key) {
            for port in ports.iter_mut() {
                port.get_mut("wires")
                    .and_then(|x| x.as_array_mut())
                    .ok_or_else(|| {
                        PnexFlowError::BadFlowsJson(format!("A subflow '{key}' port must have a 'wires' array"))
                    })?
                    .iter_mut()
                    .filter_map(|wire| wire.get_mut("id"))
                    .for_each(remap);
            }
        }
    }

    // The status output of a definition
    if let Some(JsonValue::Array(wires)) = node.get_mut("status").and_then(|s| s.get_mut("wires")) {
        wires.iter_mut().filter_map(|wire| wire.get_mut("id")).for_each(remap);
    }
    Ok(())
}

fn generate_new_xored_id(subflow_id: ElementId, old_id: &str) -> crate::Result<ElementId> {
    let old_id = parse_red_id_str(old_id).ok_or(PnexFlowError::BadFlowsJson(format!("Cannot parse id: '{old_id}'")))?;
    Ok(subflow_id ^ old_id)
}

pub fn parse_red_type_value(t: &str) -> RedElementTypeValue<'_> {
    match t.split_once(':') {
        Some((x, y)) => RedElementTypeValue { red_type: x, id: parse_red_id_str(y) },
        None => RedElementTypeValue { red_type: t, id: None },
    }
}

pub fn parse_red_id_str(id_str: &str) -> Option<ElementId> {
    if id_str.is_empty() {
        return None;
    }
    if let Ok(element_id) = id_str.parse::<ElementId>() {
        return Some(element_id);
    }

    log::info!("Mapping Node-RED ID '{id_str}' to an internal numeric ID");

    // FNV-1a 64: the same ID on each Rust release, so the context files of the node stay its own.
    let hash_value =
        id_str.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));

    Some(ElementId::from(hash_value))
}

pub fn parse_red_id_value(id_value: &serde_json::Value) -> Option<ElementId> {
    if let Some(id_str) = id_value.as_str() {
        parse_red_id_str(id_str)
    } else {
        log::warn!("ID value is not a string: {id_value:?}");
        None
    }
}
pub trait RedFlowJsonObject {
    fn get_flow_dependencies(&self, elements: &[JsonValue]) -> HashSet<ElementId>;
    fn get_subflow_dependencies(&self, elements: &[JsonValue]) -> HashSet<ElementId>;
}

impl RedFlowJsonObject for JsonMap<String, JsonValue> {
    fn get_flow_dependencies(&self, elements: &[JsonValue]) -> HashSet<ElementId> {
        let this_id = self.get("id");
        let child_nodes = elements.iter().filter(|x| x.get("z") == this_id);

        // `wires`` connects to other flow nodes, and in the Node-RED GUI editor,
        // this situation will not occur. However, in manually written test JSON, it will appear.
        let wires_ids = child_nodes.flat_map(|x| flatten_wires(x)).collect::<HashSet<&JsonValue>>();

        let related_link_in_ids = elements
            .iter()
            .filter_map(|x| {
                if x.get("z") == this_id
                    && (option_value_equals_str(&x.get("type"), "link out")
                        || option_value_equals_str(&x.get("type"), "link call"))
                {
                    x.get("links").and_then(|y| y.as_array())
                } else {
                    None
                }
            })
            .flat_map(|array| array.iter())
            .collect::<HashSet<&JsonValue>>();

        elements
            .iter()
            .filter(|x| {
                if let Some(flow_id) = x.get("id") {
                    wires_ids.contains(flow_id)
                        || (option_value_equals_str(&x.get("type"), "link in") && related_link_in_ids.contains(flow_id))
                } else {
                    false
                }
            })
            .filter(|x| x.get("z") != this_id) // Remove itself!
            .filter_map(|x| x.get("z"))
            .filter_map(parse_red_id_value)
            .collect::<HashSet<ElementId>>()
    }

    fn get_subflow_dependencies(&self, elements: &[JsonValue]) -> HashSet<ElementId> {
        let subflow_id = self.get_str("id").expect("Must have `id`");

        elements
            .iter()
            .filter_map(|x| x.as_object())
            .filter(|o| {
                o.get_str("type").and_then(|x| x.split_once(':')).is_some_and(|x| x.0 == "subflow" && x.1 == subflow_id)
            })
            .filter_map(|o| o.get("z"))
            .filter_map(parse_red_id_value)
            .collect::<HashSet<ElementId>>()
    }
}

fn flatten_wires<'a>(json_map: &'a serde_json::Value) -> Vec<&'a serde_json::Value> {
    let wires = json_map.get("wires").and_then(serde_json::Value::as_array).unwrap_or(&EMPTY_ARRAY);

    let flattened_wires: Vec<&'a serde_json::Value> =
        wires.iter().flat_map(|sublist| sublist.as_array().unwrap_or(&EMPTY_ARRAY).iter()).collect();

    flattened_wires
}

pub trait RedFlowNodeJsonObject {
    fn get_flow_node_dependencies(&self) -> HashSet<ElementId>;
}

impl RedFlowNodeJsonObject for JsonMap<String, JsonValue> {
    fn get_flow_node_dependencies(&self) -> HashSet<ElementId> {
        let mut result = HashSet::new();

        // Add wires
        if let Some(wires) = self.get("wires").and_then(|wires_value| wires_value.as_array()) {
            let iter = wires.iter().filter_map(|port| port.as_array()).flatten().filter_map(parse_red_id_value);
            result.extend(iter);
        }

        // Add scope
        if let Some(scopes) = self.get("scope").and_then(|wires_value| wires_value.as_array()) {
            let iter = scopes.iter().filter_map(|port| port.as_array()).flatten().filter_map(parse_red_id_value);
            result.extend(iter);
        }

        // Add links
        if let Some(links) = self.get("links").and_then(|x| x.as_array()) {
            let red_type = self.get_str("type");
            if red_type == Some("link out") || red_type == Some("link call") {
                let iter = links.iter().filter_map(parse_red_id_value);
                result.extend(iter);
            }
        }

        result
    }
}

pub fn deser_red_id<'de, D>(deserializer: D) -> Result<ElementId, D::Error>
where
    D: Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    parse_red_id_str(&s).ok_or_else(|| serde::de::Error::custom("Invalid ID format"))
}

pub fn deser_red_optional_id<'de, D>(deserializer: D) -> Result<Option<ElementId>, D::Error>
where
    D: Deserializer<'de>,
{
    let s: Option<String> = Option::deserialize(deserializer)?;
    match s {
        Some(s) => {
            if s.is_empty() {
                Ok(None)
            } else {
                parse_red_id_str(&s).map(Some).ok_or_else(|| serde::de::Error::custom("Invalid ID format"))
            }
        }
        None => Ok(None),
    }
}

pub fn deser_red_id_vec<'de, D>(deserializer: D) -> Result<Vec<ElementId>, D::Error>
where
    D: Deserializer<'de>,
{
    let str_ids: Vec<String> = Vec::deserialize(deserializer)?;
    let mut ids = Vec::with_capacity(str_ids.capacity());
    for str_id in str_ids.iter() {
        let id = parse_red_id_str(str_id).ok_or_else(|| serde::de::Error::custom("Invalid ID format"))?;
        ids.push(id);
    }
    Ok(ids)
}

pub(crate) fn deserialize_wires<'de, D>(deserializer: D) -> Result<Vec<RedPortConfig>, D::Error>
where
    D: Deserializer<'de>,
{
    struct WiresVisitor;

    impl<'de> de::Visitor<'de> for WiresVisitor {
        type Value = Vec<RedPortConfig>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a list of list of strings representing hex-encoded u64 values")
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: de::SeqAccess<'de>,
        {
            let mut wires = Vec::new();

            while let Some(inner_seq) = seq.next_element::<Vec<String>>()? {
                let mut node_ids = Vec::new();

                for hex_str in inner_seq {
                    let node_id = parse_red_id_str(&hex_str)
                        .ok_or(PnexFlowError::BadFlowsJson(format!("Bad ID string: '{}'", hex_str)))
                        .map_err(de::Error::custom)?;
                    node_ids.push(node_id);
                }

                wires.push(RedPortConfig { node_ids });
            }

            Ok(wires)
        }
    }

    deserializer.deserialize_seq(WiresVisitor)
}

impl RedPropertyType {
    pub fn from(ptype: &str) -> crate::Result<RedPropertyType> {
        match ptype {
            "str" => Ok(RedPropertyType::Str),
            "num" => Ok(RedPropertyType::Num),
            "json" => Ok(RedPropertyType::Json),
            "re" => Ok(RedPropertyType::Re),
            "date" => Ok(RedPropertyType::Date),
            "bin" => Ok(RedPropertyType::Bin),
            "msg" => Ok(RedPropertyType::Msg),
            "flow" => Ok(RedPropertyType::Flow),
            "global" => Ok(RedPropertyType::Global),
            "bool" => Ok(RedPropertyType::Bool),
            "jsonata" => Ok(RedPropertyType::Jsonata),
            "env" => Ok(RedPropertyType::Env),
            _ => Err(PnexFlowError::BadFlowsJson(format!("Unsupported property type: '{ptype}'")).into()),
        }
    }
}

pub fn str_to_option_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value: Option<String> = Option::deserialize(deserializer)?;
    match value {
        Some(s) => {
            if s.is_empty() {
                Ok(None)
            } else {
                s.parse::<u64>()
                    .map(Some)
                    .map_err(|_| de::Error::invalid_value(de::Unexpected::Str(&s), &"An invalid u64"))
            }
        }
        None => Ok(None),
    }
}

pub fn str_to_option_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    struct F64Visitor;

    impl<'de> de::Visitor<'de> for F64Visitor {
        type Value = Option<f64>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a float, a string containing a float, or an empty string")
        }

        fn visit_f64<E>(self, value: f64) -> Result<Option<f64>, E>
        where
            E: de::Error,
        {
            Ok(Some(value))
        }

        fn visit_str<E>(self, value: &str) -> Result<Option<f64>, E>
        where
            E: de::Error,
        {
            if value.trim().is_empty() { Ok(None) } else { value.parse::<f64>().map(Some).map_err(de::Error::custom) }
        }

        fn visit_string<E>(self, value: String) -> Result<Option<f64>, E>
        where
            E: de::Error,
        {
            self.visit_str(&value)
        }

        fn visit_u64<E>(self, value: u64) -> Result<Option<f64>, E>
        where
            E: de::Error,
        {
            Ok(Some(value as f64))
        }

        fn visit_i64<E>(self, value: i64) -> Result<Option<f64>, E>
        where
            E: de::Error,
        {
            Ok(Some(value as f64))
        }
    }

    deserializer.deserialize_any(F64Visitor)
}

pub fn deser_f64_or_string_nan<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    struct F64Visitor;

    impl<'de> de::Visitor<'de> for F64Visitor {
        type Value = f64;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a float, a string containing a float, or an empty string")
        }

        fn visit_f64<E>(self, value: f64) -> Result<f64, E>
        where
            E: de::Error,
        {
            Ok(value)
        }

        fn visit_str<E>(self, value: &str) -> Result<f64, E>
        where
            E: de::Error,
        {
            if value.trim().is_empty() { Ok(<f64>::NAN) } else { value.parse::<f64>().map_err(de::Error::custom) }
        }

        fn visit_string<E>(self, value: String) -> Result<f64, E>
        where
            E: de::Error,
        {
            self.visit_str(&value)
        }

        fn visit_u64<E>(self, value: u64) -> Result<f64, E>
        where
            E: de::Error,
        {
            Ok(value as f64)
        }

        fn visit_i64<E>(self, value: i64) -> Result<f64, E>
        where
            E: de::Error,
        {
            Ok(value as f64)
        }
    }

    deserializer.deserialize_any(F64Visitor)
}

pub fn str_to_option_u16<'de, D>(deserializer: D) -> Result<Option<u16>, D::Error>
where
    D: Deserializer<'de>,
{
    let value: Option<String> = Option::deserialize(deserializer)?;
    match value {
        Some(s) => {
            if s.is_empty() {
                Ok(None)
            } else {
                s.parse::<u16>()
                    .map(Some)
                    .map_err(|_| de::Error::invalid_value(de::Unexpected::Str(&s), &"An invalid u16"))
            }
        }
        None => Ok(None),
    }
}

pub fn str_to_ipaddr<'de, D>(deserializer: D) -> Result<Option<IpAddr>, D::Error>
where
    D: Deserializer<'de>,
{
    let value: Option<String> = Option::deserialize(deserializer)?;
    match value {
        Some(s) => {
            if s.is_empty() {
                Ok(None)
            }
            // Try parsing as IPv4
            else if let Ok(ipv4) = s.parse::<Ipv4Addr>() {
                Ok(Some(IpAddr::V4(ipv4)))
            }
            // Try parsing as IPv6
            else if let Ok(ipv6) = s.parse::<Ipv6Addr>() {
                Ok(Some(IpAddr::V6(ipv6)))
            }
            // If neither, return an error
            else {
                Err(de::Error::invalid_value(de::Unexpected::Str(&s), &"a valid IP address"))
            }
        }
        None => Ok(None),
    }
}

fn preprocess_merge_subflow_env(flows: &mut JsonValue) -> crate::Result<()> {
    let elements = flows.as_array_mut().ok_or(PnexFlowError::BadArgument("flows"))?;
    // The template and its credentials, for the `cred` entries (upstream `Subflow` constructor).
    let mut subflows: HashMap<String, (JsonValue, Option<JsonValue>)> = HashMap::new();
    for element in elements.iter() {
        if element.get_str("type") != Some("subflow") {
            continue;
        }
        let Some(subflow_env) = element.get("env") else {
            continue;
        };
        let template_creds = element.get("credentials").cloned();
        let mut subflow_env = subflow_env.clone();
        crate::runtime::red_env::resolve_cred_entries(&mut subflow_env, template_creds.as_ref());
        let subflow_id = element.get_str("id").ok_or_else(|| {
            PnexFlowError::BadFlowsJson("The subflow element must have a string 'id' property".to_owned())
        })?;
        subflows.insert(subflow_id.to_string(), (subflow_env, template_creds));
    }

    for element in elements.iter_mut() {
        if let Some(("subflow", subflow_id)) = element.get_str("type").and_then(|x| x.split_once(':'))
            && let Some((subflow_env, template_creds)) = subflows.get(subflow_id)
        {
            // An instance `cred` entry takes the instance credential, else the template one.
            let instance_creds = element.get("credentials").cloned();
            if let Some(instance_env) = element.get_mut("env") {
                for entry in instance_env.as_array_mut().into_iter().flatten() {
                    let name = entry.get_str("name").unwrap_or_default().to_owned();
                    let in_template =
                        subflow_env.as_array().is_some_and(|t| t.iter().any(|e| e.get_str("name") == Some(&name)));
                    let creds = if instance_creds.as_ref().is_some_and(|c| c.get(&name).is_some()) || !in_template {
                        instance_creds.as_ref()
                    } else {
                        template_creds.as_ref()
                    };
                    let mut one = JsonValue::Array(vec![entry.clone()]);
                    crate::runtime::red_env::resolve_cred_entries(&mut one, creds);
                    *entry = one[0].take();
                }
            }
            let instance_env = if let Some(instance_env) = element.get_mut("env") {
                instance_env
            } else {
                element["env"] = JsonValue::Array(Vec::new());
                element.get_mut("env").unwrap()
            };
            merge_env(instance_env, subflow_env)?;
        }
    }
    Ok(())
}

fn merge_env(target_envs: &mut JsonValue, ref_envs: &JsonValue) -> crate::Result<()> {
    let target_vec: &mut Vec<JsonValue> =
        target_envs.as_array_mut().ok_or(PnexFlowError::BadArgument("target_envs"))?;
    let ref_vec: &Vec<JsonValue> = ref_envs.as_array().ok_or(PnexFlowError::BadArgument("ref_envs"))?;

    let target_names: HashSet<String> =
        target_vec.iter().filter_map(|item| item.get_str("name")).map(|name| name.to_string()).collect();

    for item in ref_vec.iter() {
        if let Some(name) = item.get_str("name")
            && !target_names.contains(name)
        {
            target_vec.push(item.clone());
        }
    }

    Ok(())
}

// Helper function to deserialize string or number as f64
pub fn deser_string_or_f64<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    use serde_json::Value;

    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(n) => n.as_f64().ok_or_else(|| Error::custom("Invalid number")),
        Value::String(s) => s.parse::<f64>().map_err(|_| Error::custom("Invalid number string")),
        _ => Err(Error::custom("Expected number or string")),
    }
}

// Helper function to deserialize string or number as usize
pub fn deser_string_or_usize<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    use serde_json::Value;

    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(n) => n.as_u64().map(|u| u as usize).ok_or_else(|| Error::custom("Invalid number")),
        Value::String(s) => s.parse::<usize>().map_err(|_| Error::custom("Invalid number string")),
        _ => Err(Error::custom("Expected number or string")),
    }
}

#[cfg(test)]
mod stable_id_tests {
    use super::*;

    #[test]
    fn a_non_hex_id_maps_to_the_same_id_on_each_build() {
        // FNV-1a 64 of "n1".
        assert_eq!(parse_red_id_str("n1"), Some(ElementId::from(0x08b3_7b07_b558_d4c0u64)));
    }

    /// Two instances of a subflow that holds an instance of another one and a config node.
    fn nested_subflows() -> JsonValue {
        serde_json::json!([
            { "id": "100", "type": "tab" },
            { "id": "1", "z": "100", "type": "subflow:a0", "wires": [["3"]] },
            { "id": "2", "z": "100", "type": "subflow:a0", "wires": [["3"]] },
            { "id": "3", "z": "100", "type": "test-once" },
            { "id": "a0", "type": "subflow", "in": [{ "wires": [{ "id": "a1" }] }],
              "out": [{ "wires": [{ "id": "a1", "port": 0 }] }] },
            { "id": "a1", "z": "a0", "type": "subflow:b0", "wires": [[]] },
            { "id": "a2", "z": "a0", "type": "mqtt in", "broker": "a3", "wires": [["a1"]] },
            { "id": "a3", "z": "a0", "type": "mqtt-broker" },
            { "id": "b0", "type": "subflow", "in": [{ "wires": [{ "id": "b1" }] }],
              "out": [{ "wires": [{ "id": "b1", "port": 0 }] }] },
            { "id": "b1", "z": "b0", "type": "junction", "wires": [[]] }
        ])
    }

    #[test]
    fn each_subflow_instance_has_its_own_stable_ids() {
        let expanded = preprocess_subflows(nested_subflows()).unwrap();
        assert_eq!(expanded, preprocess_subflows(nested_subflows()).unwrap(), "the same ids on each load");

        let elements = expanded.as_array().unwrap();
        let ids: HashSet<&str> = elements.iter().filter_map(|x| x.get_str("id")).collect();
        assert_eq!(ids.len(), elements.len(), "{expanded:#}");
        // The tab, node 3 and, for each instance: itself, a0, a1, a2, a3, b0 and b1.
        assert_eq!(elements.len(), 2 + 2 * 7);

        let find = |id: &str| elements.iter().find(|x| x.get_str("id") == Some(id)).unwrap();
        for instance in ["1", "2"] {
            let outer = find(subflow_id_of(find(instance)).unwrap());
            let nested = find(outer["in"][0]["wires"][0]["id"].as_str().unwrap());
            assert_eq!(nested["z"], outer["id"]);
            assert_eq!(nested["_red_type"].as_str().and_then(|t| t.split_once(':')).unwrap().0, "subflow");
            let inner = find(subflow_id_of(nested).unwrap());
            let junction = find(inner["out"][0]["wires"][0]["id"].as_str().unwrap());
            assert_eq!(junction["z"], inner["id"]);
            let mqtt = elements.iter().find(|x| x["type"] == "mqtt in" && x["z"] == outer["id"]).unwrap();
            assert_eq!(mqtt["wires"][0][0], nested["id"]);
            assert_eq!(find(mqtt["broker"].as_str().unwrap())["z"], outer["id"]);
        }
    }

    #[test]
    fn a_subflow_that_contains_itself_is_refused() {
        let flows = serde_json::json!([
            { "id": "1", "z": "100", "type": "subflow:a0", "wires": [] },
            { "id": "a0", "type": "subflow", "in": [], "out": [] },
            { "id": "a1", "z": "a0", "type": "subflow:a0", "wires": [] }
        ]);
        assert!(preprocess_subflows(flows).unwrap_err().to_string().contains("contains itself"));
    }
}
