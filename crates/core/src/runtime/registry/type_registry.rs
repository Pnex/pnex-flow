//! The node module list: port of upstream `@node-red/registry/lib/registry.js` (v5.0.12).
//!
//! The registry keeps the modules with their node sets, as the JSON objects of upstream:
//!
//! - a module: `{name, version, local, user, path, nodes: {<set>: <node set>}, icons: [{path,
//!   icons}], resources: {path}, examples: {path}}`.
//! - a node set: `{id: "<module>/<set>", module, name, types, enabled, loaded, local, user, config,
//!   help: {<lang>: <html>}, template, file, err}`.
//!
//! A type belongs to the first node set that registers it. A later node set with the same type
//! gets the error `type_already_registered` and none of its types. The enabled state of the node
//! sets is saved in the `nodes` setting (`.config.nodes.json` with the `localfilesystem` storage).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value, json};

use super::library::ExampleLibrary;
use super::loader;
use crate::runtime::nodes::MetaNode;
use crate::runtime::settings::Settings;

/// A registry event (upstream `events.emit`): `type-registered` with the type, `runtime-event`
/// with its payload.
pub type RegistryEventFn = dyn Fn(&str, &Value) + Send + Sync;

/// An error of the registry, with the upstream message.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct RegistryError(pub String);

type RResult<T> = Result<T, RegistryError>;

fn err<T>(message: impl Into<String>) -> RResult<T> {
    Err(RegistryError(message.into()))
}

/// Upstream `getModuleFromSetId`.
pub fn module_from_set_id(id: &str) -> &str {
    id.rsplit_once('/').map_or("", |(module, _)| module)
}

/// Upstream `getNodeFromSetId`.
pub fn node_from_set_id(id: &str) -> &str {
    id.rsplit_once('/').map_or(id, |(_, node)| node)
}

fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false))) && v != Some(&json!("")) && v != Some(&json!(0))
}

fn has_users(module: &Value) -> bool {
    module.get("usedBy").and_then(Value::as_array).is_some_and(|u| !u.is_empty())
}

fn used_by_other(module: &Value) -> bool {
    !truthy(module.get("user")) && has_users(module)
}

/// Upstream `filterNodeInfo`: the public info of a node set.
pub fn filter_node_info(n: &Value) -> Value {
    let module = n.get("module").and_then(Value::as_str).unwrap_or("undefined");
    let name = n.get("name").and_then(Value::as_str).unwrap_or("undefined");
    let mut r = Map::new();
    let id = n.get("id").filter(|v| truthy(Some(v))).cloned().unwrap_or_else(|| json!(format!("{module}/{name}")));
    r.insert("id".to_owned(), id);
    for key in ["name", "types", "enabled"] {
        if let Some(v) = n.get(key) {
            r.insert(key.to_owned(), v.clone());
        }
    }
    r.insert("local".to_owned(), json!(truthy(n.get("local"))));
    r.insert("user".to_owned(), json!(truthy(n.get("user"))));
    for key in ["module", "err"] {
        if let Some(v) = n.get(key) {
            r.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(plugins) = n.get("plugins").and_then(Value::as_array) {
        let plugins: Vec<Value> = plugins
            .iter()
            .map(|p| {
                let mut m = Map::new();
                for key in ["id", "type", "module"] {
                    if let Some(v) = p.get(key) {
                        m.insert(key.to_owned(), v.clone());
                    }
                }
                Value::Object(m)
            })
            .collect();
        r.insert("plugins".to_owned(), Value::Array(plugins));
    }
    if n.get("type") == Some(&json!("plugin")) {
        r.insert("editor".to_owned(), json!(truthy(n.get("template"))));
        r.insert("runtime".to_owned(), json!(truthy(n.get("file"))));
    }
    Value::Object(r)
}

/// `base` joined with `rel`, or `None` when the result leaves `base` (upstream `path.join` then a
/// `path.relative` that starts with `..`).
fn join_inside(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(p) => parts.push(p),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    Some(parts.iter().fold(base.to_path_buf(), |p, part| p.join(part)))
}

/// The icon files of a directory (upstream `scanIconDir`): `.png`, `.gif` and `.svg`, sorted. A
/// file with an `.svg` of the same name is left out.
pub fn scan_icon_dir(dir: &Path) -> Vec<String> {
    let mut icons: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            Path::new(n)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "gif" | "svg"))
        })
        .collect();
    icons.sort();
    let svgs: HashSet<String> = icons
        .iter()
        .filter(|n| n.to_ascii_lowercase().ends_with(".svg"))
        .map(|n| n[..n.len() - 4].to_owned())
        .collect();
    icons.retain(|n| n.to_ascii_lowercase().ends_with(".svg") || !svgs.contains(&n[..n.len() - 4]));
    icons
}

#[derive(Default)]
struct State {
    module_configs: Map<String, Value>,
    /// The node sets of each added module, in order (upstream `moduleNodes`).
    module_nodes: HashMap<String, Vec<String>>,
    /// The ids of the node sets in the order they were added (upstream `nodeList`).
    node_list: Vec<String>,
    /// The types with a constructor (upstream `nodeConstructors`).
    constructors: HashSet<String>,
    /// Upstream `subflowModules`: `{subflow, type, config}` by type.
    subflow_modules: HashMap<String, Value>,
    node_type_to_id: HashMap<String, String>,
    icon_paths: HashMap<String, Vec<PathBuf>>,
    icon_cache: HashMap<String, PathBuf>,
    config_cache: HashMap<String, String>,
    library: ExampleLibrary,
}

/// The node module list of a runtime (upstream `typeRegistry`).
pub struct TypeRegistry {
    settings: Option<Arc<Settings>>,
    state: RwLock<State>,
    events: Option<Arc<RegistryEventFn>>,
}

impl std::fmt::Debug for TypeRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypeRegistry").field("modules", &self.read().module_configs.len()).finish()
    }
}

impl TypeRegistry {
    /// Upstream `init(settings)`: an empty registry. Without settings, nothing is saved and
    /// `enable_node_set`, `disable_node_set` and `remove_module` fail with `Settings unavailable`.
    pub fn new(settings: Option<Arc<Settings>>) -> Self {
        TypeRegistry { settings, state: RwLock::new(State::default()), events: None }
    }

    /// Send the registry events to `f`.
    pub fn with_events(mut self, f: Arc<RegistryEventFn>) -> Self {
        self.events = Some(f);
        self
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, event: &str, value: Value) {
        if let Some(f) = &self.events {
            f(event, &value);
        }
    }

    fn settings_available(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| s.available())
    }

    /// Upstream `load()`: the module list of the `nodes` setting, when the settings are available.
    /// The format of Node-RED 0.9 is migrated and saved.
    pub fn load(&self) -> RResult<()> {
        let configs = if self.settings_available() { self.load_node_configs()? } else { Map::new() };
        self.write().module_configs = configs;
        Ok(())
    }

    fn load_node_configs(&self) -> RResult<Map<String, Value>> {
        let settings = self.settings.as_ref().expect("available settings");
        let configs = settings.get("nodes").map_err(|e| RegistryError(e.to_string()))?;
        let Some(Value::Object(configs)) = configs else { return Ok(Map::new()) };
        if configs.contains_key("node-red") {
            return Ok(configs);
        }
        let mut new_configs = Map::new();
        for config in configs.values() {
            let name = config.get("name").and_then(Value::as_str).unwrap_or_default();
            let (module, set) = match config.get("module").and_then(Value::as_str) {
                Some(module) => (module.to_owned(), name.split(':').nth(1).unwrap_or_default().to_owned()),
                None => {
                    let stripped = name.trim_start_matches(|c: char| c.is_ascii_digit());
                    let stripped = if stripped.len() < name.len() { stripped.strip_prefix('-') } else { None };
                    let set = stripped.unwrap_or(name);
                    ("node-red".to_owned(), set.strip_suffix(".js").unwrap_or(set).to_owned())
                }
            };
            let entry = new_configs.entry(module.clone()).or_insert_with(|| json!({"name": module, "nodes": {}}));
            entry["nodes"][&set] = json!({
                "name": set,
                "types": config.get("types").cloned().unwrap_or(Value::Null),
                "enabled": config.get("enabled").cloned().unwrap_or(Value::Null),
                "module": module,
            });
        }
        settings.set("nodes", Value::Object(new_configs.clone())).map_err(|e| RegistryError(e.to_string()))?;
        Ok(new_configs)
    }

    /// Upstream `clear()`.
    pub fn clear(&self) {
        *self.write() = State::default();
    }

    /// Upstream `addModule(module)`: add or replace a module and its node sets.
    pub fn add_module(&self, mut module: Value) {
        let name = module.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut state = self.write();
        // A module added again replaces its node sets: their types are free again.
        state.node_type_to_id.retain(|_, id| module_from_set_id(id) != name);
        state.node_list.retain(|id| module_from_set_id(id) != name);
        let mut set_names = Vec::new();
        let set_keys: Vec<String> =
            module.get("nodes").and_then(Value::as_object).map(|n| n.keys().cloned().collect()).unwrap_or_default();
        for key in set_keys {
            let set = &mut module["nodes"][&key];
            if set.get("types").is_none() {
                let details = set.clone();
                set["err"] = json!({"message": "Set has no types", "code": "set_has_no_types", "details": details});
            }
            set_names.push(set.get("name").and_then(Value::as_str).unwrap_or_default().to_owned());
            let id = set.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
            state.node_list.push(id.clone());
            if set.get("err").is_some() {
                continue;
            }
            let types: Vec<String> = set
                .get("types")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            if let Some(t) = types.iter().find(|t| state.node_type_to_id.contains_key(*t)) {
                let other = state.node_type_to_id[t].clone();
                let module_a = state
                    .module_configs
                    .get(module_from_set_id(&other))
                    .and_then(|m| m["nodes"].get(node_from_set_id(&other)))
                    .and_then(|s| s.get("module"))
                    .cloned()
                    .unwrap_or(Value::Null);
                set["err"] = json!({
                    "message": "Type already registered",
                    "code": "type_already_registered",
                    "details": {"type": t, "moduleA": module_a, "moduleB": set.get("module")},
                });
                continue;
            }
            for t in types {
                state.node_type_to_id.insert(t, id.clone());
            }
        }
        for icon in module.get("icons").and_then(Value::as_array).into_iter().flatten() {
            if let Some(path) = icon.get("path").and_then(Value::as_str) {
                let path = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
                state.icon_paths.entry(name.clone()).or_default().push(path);
            }
        }
        if let Some(path) = module.get("examples").and_then(|e| e.get("path")).and_then(Value::as_str) {
            let path = path.to_owned();
            if let Err(e) = state.library.add_examples_dir(&name, &path) {
                log::warn!("[REGISTRY] examples of {name}: {e}");
            }
        }
        state.module_nodes.insert(name.clone(), set_names);
        state.module_configs.insert(name, module);
        state.config_cache.clear();
    }

    fn remove_node(state: &mut State, id: &str) -> RResult<Value> {
        let module = module_from_set_id(id);
        let set = node_from_set_id(id);
        let Some(mut config) = state
            .module_configs
            .get_mut(module)
            .and_then(|m| m["nodes"].as_object_mut())
            .and_then(|n| n.shift_remove(set))
        else {
            return err(format!("Unrecognised id: {id}"));
        };
        state.node_list.retain(|n| n != id);
        for t in config.get("types").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if state.node_type_to_id.get(t).map(String::as_str) == Some(id) {
                state.subflow_modules.remove(t);
                state.constructors.remove(t);
                state.node_type_to_id.remove(t);
            }
        }
        config["enabled"] = json!(false);
        config["loaded"] = json!(false);
        state.config_cache.clear();
        Ok(filter_node_info(&config))
    }

    /// Upstream `removeModule(name)`: remove a module and its node sets, then save the list.
    pub fn remove_module(&self, name: &str) -> RResult<Vec<Value>> {
        if !self.settings_available() {
            return err("Settings unavailable");
        }
        let infos = {
            let mut state = self.write();
            let Some(nodes) = state.module_nodes.get(name).cloned() else {
                return err(format!("Unrecognised module: {name}"));
            };
            let mut infos = Vec::new();
            let module = state.module_configs.get_mut(name).filter(|m| has_users(m));
            if let Some(module) = module {
                // Another module uses it: it leaves the palette, and its types stay in the runtime.
                module["user"] = json!(false);
                infos.extend(nodes.iter().filter_map(|set| module["nodes"].get(set)).map(filter_node_info));
                state.config_cache.clear();
            } else {
                for set in nodes {
                    infos.push(Self::remove_node(&mut state, &format!("{name}/{set}"))?);
                }
                state.module_nodes.remove(name);
                state.module_configs.shift_remove(name);
                state.icon_paths.remove(name);
                state.icon_cache.retain(|k, _| module_from_set_id(k) != name);
                state.library.remove_examples_dir(name);
            }
            infos
        };
        // Upstream does not wait for the save.
        if let Err(e) = self.save_node_list() {
            log::warn!("[REGISTRY] {e}");
        }
        Ok(infos)
    }

    fn resolve(state: &State, type_or_id: &str) -> String {
        state.node_type_to_id.get(type_or_id).cloned().unwrap_or_else(|| type_or_id.to_owned())
    }

    fn set_config<'a>(state: &'a State, id: &str) -> Option<(&'a Value, &'a Value)> {
        let module = state.module_configs.get(module_from_set_id(id))?;
        Some((module, module.get("nodes")?.get(node_from_set_id(id))?))
    }

    /// Upstream `getNodeInfo(typeOrId)`: the info of a node set with `loaded` and `version`.
    pub fn get_node_info(&self, type_or_id: &str) -> Option<Value> {
        let state = self.read();
        let id = Self::resolve(&state, type_or_id);
        let (module, config) = Self::set_config(&state, &id)?;
        let mut info = filter_node_info(config);
        if let Some(loaded) = config.get("loaded") {
            info["loaded"] = loaded.clone();
        }
        if let Some(pending) = module.get("pending_version").filter(|v| truthy(Some(v))) {
            info["pending_version"] = pending.clone();
        }
        info["version"] = module.get("version").cloned().unwrap_or(Value::Null);
        Some(info)
    }

    /// Upstream `getFullNodeInfo(typeOrId)`: the whole node set object.
    pub fn get_full_node_info(&self, type_or_id: &str) -> Option<Value> {
        let state = self.read();
        let id = Self::resolve(&state, type_or_id);
        Self::set_config(&state, &id).map(|(_, c)| c.clone())
    }

    /// Upstream `getNodeList(filter)`: the info of each node set that `filter` accepts.
    pub fn get_node_list(&self, filter: Option<&dyn Fn(&Value) -> bool>) -> Vec<Value> {
        let state = self.read();
        let mut list = Vec::new();
        for module in state.module_configs.values() {
            if used_by_other(module) {
                continue;
            }
            for node in module.get("nodes").and_then(Value::as_object).into_iter().flat_map(|n| n.values()) {
                let mut info = filter_node_info(node);
                info["version"] = module.get("version").cloned().unwrap_or(Value::Null);
                if let Some(pending) = module.get("pending_version").filter(|v| truthy(Some(v))) {
                    info["pending_version"] = pending.clone();
                }
                if filter.is_none_or(|f| f(node)) {
                    list.push(info);
                }
            }
        }
        list
    }

    /// Upstream `getModuleList()`.
    pub fn get_module_list(&self) -> Map<String, Value> {
        self.read().module_configs.clone()
    }

    /// Upstream `getModule(id)`.
    pub fn get_module(&self, name: &str) -> Option<Value> {
        self.read().module_configs.get(name).cloned()
    }

    /// Upstream `getModuleInfo(module)`: the module with the info of its node sets.
    pub fn get_module_info(&self, name: &str) -> Option<Value> {
        let state = self.read();
        let nodes = state.module_nodes.get(name)?;
        let config = state.module_configs.get(name)?;
        let mut m = Map::new();
        m.insert("name".to_owned(), json!(name));
        for key in ["version", "local", "user", "path"] {
            if let Some(v) = config.get(key) {
                m.insert(key.to_owned(), v.clone());
            }
        }
        let version = config.get("version").cloned().unwrap_or(Value::Null);
        let infos: Vec<Value> = nodes
            .iter()
            .filter_map(|n| config["nodes"].get(n))
            .map(|n| {
                let mut info = filter_node_info(n);
                info["version"] = version.clone();
                info
            })
            .collect();
        m.insert("nodes".to_owned(), Value::Array(infos));
        let plugins: Vec<Value> = config
            .get("plugins")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|p| p.values())
            .map(|p| {
                let mut info = filter_node_info(p);
                info["version"] = version.clone();
                info
            })
            .collect();
        m.insert("plugins".to_owned(), Value::Array(plugins));
        if let Some(deps) = config.get("dependencies") {
            m.insert("dependencies".to_owned(), deps.clone());
        }
        if let Some(pending) = config.get("pending_version").filter(|v| truthy(Some(v))) {
            m.insert("pending_version".to_owned(), pending.clone());
        }
        Some(Value::Object(m))
    }

    /// Upstream `registerNodeConstructor(nodeSet, type)`: a node set gives a type its
    /// constructor. A type that the node set does not list is added to it.
    pub fn register_node_constructor(&self, node_set: &str, type_name: &str) -> RResult<()> {
        {
            let mut state = self.write();
            if state.constructors.contains(type_name) {
                return err(format!("{type_name} already registered"));
            }
            let id = Self::resolve(&state, node_set);
            if let Some(types) = state
                .module_configs
                .get_mut(module_from_set_id(&id))
                .and_then(|m| m.get_mut("nodes"))
                .and_then(|n| n.get_mut(node_from_set_id(&id)))
                .and_then(|s| s.get_mut("types"))
                .and_then(Value::as_array_mut)
                && !types.iter().any(|t| t == type_name)
            {
                types.push(json!(type_name));
            }
            state.constructors.insert(type_name.to_owned());
        }
        self.emit("type-registered", json!(type_name));
        Ok(())
    }

    /// Upstream `registerSubflow(nodeSet, subflow)`: register the subflow of a subflow module.
    /// The result is `{subflow, type, config}`.
    pub fn register_subflow(&self, node_set: &str, subflow: &Value) -> RResult<Value> {
        let result = super::subflow::register(subflow);
        let type_name = result["type"].as_str().unwrap_or_default().to_owned();
        {
            let mut state = self.write();
            if state.subflow_modules.contains_key(&type_name) {
                return err(format!("{type_name} already registered"));
            }
            let id = Self::resolve(&state, node_set);
            let mut owner = None;
            if let Some(set) = state
                .module_configs
                .get_mut(module_from_set_id(&id))
                .and_then(|m| m.get_mut("nodes"))
                .and_then(|n| n.get_mut(node_from_set_id(&id)))
            {
                let set_id = set.get("id").and_then(Value::as_str).unwrap_or(&id).to_owned();
                let types = set.as_object_mut().expect("node set").entry("types").or_insert_with(|| json!([]));
                if let Some(types) = types.as_array_mut()
                    && !types.iter().any(|t| *t == type_name)
                {
                    types.push(json!(type_name));
                    owner = Some(set_id);
                }
                set["config"] = result["config"].clone();
            }
            if let Some(owner) = owner {
                state.node_type_to_id.insert(type_name.clone(), owner);
            }
            state.subflow_modules.insert(type_name.clone(), result.clone());
            state.config_cache.clear();
        }
        self.emit("type-registered", json!(type_name));
        Ok(result)
    }

    /// Add a subflow module: the module `module` with the node set `set`, whose type is the type
    /// of `subflow` (upstream `loader` for a `.json` node file, then `registerSubflow`). A type that
    /// another node set has gives the error `type_already_registered` to the node set.
    pub fn add_subflow_module(&self, module: &str, version: &str, set: &str, subflow: &Value) -> RResult<Value> {
        let id = format!("{module}/{set}");
        let type_name = super::subflow::subflow_type(subflow);
        let enabled = self.is_set_enabled(&id);
        self.add_module(json!({
            "name": module, "version": version, "local": false, "user": false,
            "nodes": {set: {"id": id, "module": module, "name": set, "types": [type_name], "enabled": enabled,
                            "loaded": false, "local": false, "user": false, "help": {}}},
        }));
        if let Some(e) = self.get_full_node_info(&id).and_then(|s| s.get("err").cloned()) {
            return err(e.get("message").and_then(Value::as_str).unwrap_or("Type already registered"));
        }
        let result = self.register_subflow(&id, subflow)?;
        let mut state = self.write();
        if let Some(config) =
            state.module_configs.get_mut(module).and_then(|m| m.get_mut("nodes")).and_then(|n| n.get_mut(set))
        {
            config["loaded"] = json!(true);
        }
        Ok(result)
    }

    /// The subflow of the subflow module `type_name`, when its node set is enabled and without
    /// error (upstream `getNodeConstructor` for a subflow module).
    pub fn get_subflow_module(&self, type_name: &str) -> Option<Value> {
        let state = self.read();
        let module = state.subflow_modules.get(type_name)?;
        if let Some(id) = state.node_type_to_id.get(type_name)
            && let Some((_, config)) = Self::set_config(&state, id)
            && (!truthy(config.get("enabled")) || config.get("err").is_some())
        {
            return None;
        }
        module.get("subflow").cloned()
    }

    /// Whether `type_name` has a constructor or a subflow module, and its node set is enabled and
    /// without error (upstream `getNodeConstructor`).
    pub fn has_node_constructor(&self, type_name: &str) -> bool {
        let state = self.read();
        if !state.constructors.contains(type_name) && !state.subflow_modules.contains_key(type_name) {
            return false;
        }
        match state.node_type_to_id.get(type_name).and_then(|id| Self::set_config(&state, id)) {
            Some((_, config)) => truthy(config.get("enabled")) && config.get("err").is_none(),
            None => true,
        }
    }

    fn node_help(state: &mut State, id: &str, lang: &str) -> Option<String> {
        let set = state
            .module_configs
            .get_mut(module_from_set_id(id))
            .and_then(|m| m.get_mut("nodes"))
            .and_then(|n| n.get_mut(node_from_set_id(id)))?;
        loader::get_node_help(set, lang)
    }

    /// Upstream `getAllNodeConfigs(lang)`: the editor HTML of the enabled node sets without
    /// error, each after its `red-module` marker, with its help.
    pub fn get_all_node_configs(&self, lang: Option<&str>) -> String {
        let lang = lang.unwrap_or(loader::DEFAULT_LANG);
        let mut state = self.write();
        if let Some(cached) = state.config_cache.get(lang) {
            return cached.clone();
        }
        let mut result = String::new();
        for id in state.node_list.clone() {
            let Some((module, config)) = Self::set_config(&state, &id) else { continue };
            if used_by_other(module) || !truthy(config.get("enabled")) || config.get("err").is_some() {
                continue;
            }
            result.push_str(&format!("\n<!-- --- [red-module:{id}] --- -->\n"));
            result.push_str(config.get("config").and_then(Value::as_str).unwrap_or_default());
            result.push_str(&Self::node_help(&mut state, &id, lang).unwrap_or_default());
        }
        state.config_cache.insert(lang.to_owned(), result.clone());
        result
    }

    /// Upstream `getNodeConfig(id, lang)`: the editor HTML of a node set.
    pub fn get_node_config(&self, id: &str, lang: Option<&str>) -> Option<String> {
        let lang = lang.unwrap_or(loader::DEFAULT_LANG);
        let mut state = self.write();
        let (_, config) = Self::set_config(&state, id)?;
        let mut result = format!("<!-- --- [red-module:{id}] --- -->\n");
        // Upstream appends `undefined` for a missing config or help: here it is the empty text.
        result.push_str(config.get("config").and_then(Value::as_str).unwrap_or_default());
        result.push_str(&Self::node_help(&mut state, id, lang).unwrap_or_default());
        Some(result)
    }

    /// Set the editor HTML of a node set. An unknown node set changes nothing.
    pub fn set_editor_html(&self, id: &str, html: &str) {
        let mut state = self.write();
        if let Some(set) = state
            .module_configs
            .get_mut(module_from_set_id(id))
            .and_then(|m| m.get_mut("nodes"))
            .and_then(|n| n.get_mut(node_from_set_id(id)))
        {
            set["config"] = json!(html);
            state.config_cache.clear();
        }
    }

    /// Upstream `getTypeId(type)`: the node set of a type.
    pub fn get_type_id(&self, type_name: &str) -> Option<String> {
        self.read().node_type_to_id.get(type_name).cloned()
    }

    /// Whether the node set is enabled. An unknown node set is enabled.
    pub fn is_set_enabled(&self, id: &str) -> bool {
        let state = self.read();
        Self::set_config(&state, id).is_none_or(|(_, c)| c.get("enabled") != Some(&json!(false)))
    }

    /// Set the enabled state of a node set, without saving it. Enabling a node set clears its
    /// error, as upstream.
    pub fn set_set_enabled(&self, type_or_id: &str, enabled: bool) -> RResult<Value> {
        let mut state = self.write();
        let id = Self::resolve(&state, type_or_id);
        let Some(config) = state
            .module_configs
            .get_mut(module_from_set_id(&id))
            .and_then(|m| m.get_mut("nodes"))
            .and_then(|n| n.get_mut(node_from_set_id(&id)))
            .and_then(Value::as_object_mut)
        else {
            return err(format!("Unrecognised id: {}", if enabled { type_or_id } else { &id }));
        };
        if enabled {
            config.remove("err");
        }
        config.insert("enabled".to_owned(), json!(enabled));
        let config = Value::Object(config.clone());
        state.config_cache.clear();
        Ok(config)
    }

    fn change_node_set(&self, type_or_id: &str, enabled: bool) -> RResult<Value> {
        let Some(settings) = self.settings.as_ref().filter(|s| s.available()) else {
            return err("Settings unavailable");
        };
        let config = self.set_set_enabled(type_or_id, enabled)?;
        let types: Vec<String> = config
            .get("types")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if enabled {
            settings.enable_node_settings(&types);
        } else {
            settings.disable_node_settings(&types);
        }
        self.save_node_list()?;
        Ok(filter_node_info(&config))
    }

    /// Upstream `enableNodeSet(typeOrId)`: enable a node set and save the list.
    pub fn enable_node_set(&self, type_or_id: &str) -> RResult<Value> {
        self.change_node_set(type_or_id, true)
    }

    /// Upstream `disableNodeSet(typeOrId)`: disable a node set and save the list.
    pub fn disable_node_set(&self, type_or_id: &str) -> RResult<Value> {
        self.change_node_set(type_or_id, false)
    }

    /// Upstream `loader.loadNodeSet`: a linked node set that is enabled gives its types their
    /// constructors and is `loaded`. A disabled node set is not loaded.
    pub fn load_node_set(&self, type_or_id: &str) -> RResult<Value> {
        let Some(set) = self.get_full_node_info(type_or_id) else {
            return err(format!("Unrecognised id: {type_or_id}"));
        };
        if !truthy(set.get("enabled")) || set.get("err").is_some() {
            return Ok(set);
        }
        let id = set.get("id").and_then(Value::as_str).unwrap_or(type_or_id).to_owned();
        for t in set.get("types").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            let linked = {
                let state = self.read();
                state.constructors.contains(t) || state.subflow_modules.contains_key(t)
            };
            if !linked {
                self.register_node_constructor(&id, t)?;
            }
        }
        let mut state = self.write();
        if let Some(config) = state
            .module_configs
            .get_mut(module_from_set_id(&id))
            .and_then(|m| m.get_mut("nodes"))
            .and_then(|n| n.get_mut(node_from_set_id(&id)))
        {
            config["loaded"] = json!(true);
            return Ok(config.clone());
        }
        Ok(set)
    }

    /// Upstream `registry.enableNode(id)` (`registry/index.js`): enable the node set, then load
    /// it when it was not loaded. The result is the info of the node set.
    pub fn enable_node(&self, type_or_id: &str) -> RResult<Value> {
        self.enable_node_set(type_or_id)?;
        let info =
            self.get_node_info(type_or_id).ok_or_else(|| RegistryError(format!("Unrecognised id: {type_or_id}")))?;
        if truthy(info.get("loaded")) {
            return Ok(info);
        }
        self.load_node_set(type_or_id)?;
        self.get_node_info(type_or_id).ok_or_else(|| RegistryError(format!("Unrecognised id: {type_or_id}")))
    }

    /// The loader of the linked nodes (upstream `loader.load`): add the modules of `metas` with
    /// a node set for each `red_id`, in a stable order, then load the enabled ones. A node set
    /// keeps the enabled state of the module list (the `nodes` setting after [`Self::load`]).
    /// The list is saved when the settings are available.
    pub fn load_metas(&self, metas: &[&'static MetaNode]) -> RResult<()> {
        for (_, mut module) in super::localfilesystem::modules_of(metas) {
            let mut ids = Vec::new();
            for set in module["nodes"].as_object_mut().into_iter().flat_map(|n| n.values_mut()) {
                let id = set["id"].as_str().unwrap_or_default().to_owned();
                set["enabled"] = json!(self.is_set_enabled(&id));
                set["loaded"] = json!(false);
                set["help"] = json!({});
                ids.push(id);
            }
            self.add_module(module);
            for id in ids {
                self.load_node_set(&id)?;
            }
        }
        if self.settings_available() { self.save_node_list() } else { Ok(()) }
    }

    /// Upstream `cleanModuleList()`: remove the node sets of the `node-red` module that are
    /// enabled but were not loaded, and the modules that were not added, then save the list.
    pub fn clean_module_list(&self) {
        let removed = {
            let mut state = self.write();
            let mut removed = false;
            let modules: Vec<String> = state.module_configs.keys().cloned().collect();
            for module in modules {
                let sets: Vec<(String, bool)> = state.module_configs[&module]
                    .get("nodes")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .map(|(name, n)| {
                        let stale = truthy(n.get("enabled")) && n.get("err").is_none() && !truthy(n.get("loaded"));
                        (name.clone(), stale)
                    })
                    .collect();
                if module == "node-red" {
                    for (name, stale) in sets {
                        if stale {
                            let _ = Self::remove_node(&mut state, &format!("{module}/{name}"));
                            removed = true;
                        }
                    }
                } else if !state.module_nodes.contains_key(&module) {
                    for (name, _) in sets {
                        let _ = Self::remove_node(&mut state, &format!("{module}/{name}"));
                        removed = true;
                    }
                    state.module_configs.shift_remove(&module);
                }
            }
            removed
        };
        if removed && let Err(e) = self.save_node_list() {
            log::warn!("[REGISTRY] {e}");
        }
    }

    /// The module list as upstream `saveNodeList` writes it: no `err` and no `id` in a node set.
    pub fn node_list_to_save(&self) -> Map<String, Value> {
        let state = self.read();
        let mut list = Map::new();
        for (name, module) in &state.module_configs {
            let Some(nodes) = module.get("nodes").and_then(Value::as_object).filter(|n| !n.is_empty()) else {
                continue;
            };
            let mut entry = Map::new();
            entry.insert("name".to_owned(), json!(name));
            if let Some(v) = module.get("version") {
                entry.insert("version".to_owned(), v.clone());
            }
            entry.insert("local".to_owned(), json!(truthy(module.get("local"))));
            entry.insert("user".to_owned(), json!(truthy(module.get("user"))));
            let mut sets = Map::new();
            for (set, config) in nodes {
                let mut n = filter_node_info(config);
                let map = n.as_object_mut().expect("node info");
                map.remove("err");
                map.remove("id");
                if let Some(file) = config.get("file") {
                    map.insert("file".to_owned(), file.clone());
                }
                sets.insert(set.clone(), n);
            }
            entry.insert("nodes".to_owned(), Value::Object(sets));
            list.insert(name.clone(), Value::Object(entry));
        }
        list
    }

    /// Upstream `saveNodeList()`: save the module list in the `nodes` setting.
    pub fn save_node_list(&self) -> RResult<()> {
        let list = self.node_list_to_save();
        match self.settings.as_ref().filter(|s| s.available()) {
            Some(settings) => settings.set("nodes", Value::Object(list)).map_err(|e| RegistryError(e.to_string())),
            None => err("Settings unavailable"),
        }
    }

    /// Upstream `getNodeIconPath(module, icon)`: the file of an icon of a module, else of the
    /// `node-red` module. An icon name with `..` is an error.
    pub fn get_node_icon_path(&self, module: &str, icon: &str) -> RResult<Option<PathBuf>> {
        if icon.contains("..") {
            return err("");
        }
        let key = format!("{module}/{icon}");
        if let Some(path) = self.read().icon_cache.get(&key) {
            return Ok(Some(path.clone()));
        }
        let found = self.read().icon_paths.get(module).into_iter().flatten().map(|p| p.join(icon)).find(|p| p.exists());
        if let Some(path) = found {
            self.write().icon_cache.insert(key, path.clone());
            return Ok(Some(path));
        }
        if module != "node-red" {
            return self.get_node_icon_path("node-red", icon);
        }
        Ok(None)
    }

    /// Upstream `getNodeIcons()`: the icon names of each module.
    pub fn get_node_icons(&self) -> Map<String, Value> {
        let state = self.read();
        let mut list = Map::new();
        for (name, module) in &state.module_configs {
            let Some(icons) = module.get("icons").and_then(Value::as_array) else { continue };
            let names: Vec<Value> = icons
                .iter()
                .flat_map(|i| i.get("icons").and_then(Value::as_array).cloned().unwrap_or_default())
                .collect();
            list.insert(name.clone(), Value::Array(names));
        }
        list
    }

    /// Upstream `getModuleResource(module, path)`: a file of the `resources` directory of a
    /// module. A path that leaves the directory, or a file that does not exist, is `None`.
    pub fn get_module_resource(&self, module: &str, resource: &str) -> Option<PathBuf> {
        let state = self.read();
        let base = state.module_configs.get(module)?.get("resources")?.get("path")?.as_str()?;
        join_inside(Path::new(base), resource).filter(|p| p.exists())
    }

    /// Upstream `library.getExampleFlows()`.
    pub fn get_example_flows(&self) -> Option<Map<String, Value>> {
        self.read().library.get_example_flows().cloned()
    }

    /// Upstream `library.getExampleFlowPath(module, path)`.
    pub fn get_example_flow_path(&self, module: &str, path: &str) -> Option<PathBuf> {
        self.read().library.get_example_flow_path(module, path)
    }

    /// The `examples` library entry of `path` (upstream `library/examples.js` `getEntry`).
    pub fn get_example_entry(&self, path: &str) -> Option<super::library::ExampleEntry> {
        self.read().library.get_entry(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_inside_refuses_to_leave_the_base() {
        let base = Path::new("/base");
        assert_eq!(join_inside(base, "a/../b.json"), Some(PathBuf::from("/base/b.json")));
        assert_eq!(join_inside(base, "../../x"), None);
    }
}
