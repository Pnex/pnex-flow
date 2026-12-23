use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

use crate::runtime::nodes::*;

pub mod deprecated;
pub mod library;
pub mod loader;
pub mod localfilesystem;
pub mod subflow;
pub mod type_registry;
pub mod util;

pub use type_registry::TypeRegistry;

inventory::collect!(MetaNode);

/// The linked node types (`#[flow_node]` and `#[global_node]`), in link order.
pub fn builtins() -> impl Iterator<Item = &'static MetaNode> {
    inventory::iter::<MetaNode>.into_iter()
}

pub trait Registry: 'static + Send + Sync {
    /// All the node types, enabled or not.
    fn all(&self) -> &HashMap<&'static str, &'static MetaNode>;

    /// A node type of an enabled node set (upstream `typeRegistry.get`).
    fn get(&self, type_name: &str) -> Option<&'static MetaNode>;

    /// Whether the node set `<module>/<set>` (`MetaNode::red_id`) is enabled.
    fn is_set_enabled(&self, _id: &str) -> bool {
        true
    }

    /// Enable or disable the node set `<module>/<set>` (upstream `enableNodeSet` and
    /// `disableNodeSet`). The types of a disabled set are missing types for a deploy.
    fn set_set_enabled(&self, id: &str, _enabled: bool) -> crate::Result<()> {
        Err(crate::PnexFlowError::NotSupported(format!("this registry cannot enable or disable `{id}`")).into())
    }

    /// The module list of the registry (upstream `typeRegistry`): modules, node sets, type
    /// conflicts, icons, resources and subflow modules. `None` for a registry without one.
    fn types(&self) -> Option<&TypeRegistry> {
        None
    }

    /// The Manifests of the Connectors.
    #[cfg(feature = "nodes_connectors")]
    fn connectors(&self) -> &[Arc<crate::runtime::connectors::Manifest>] {
        &[]
    }
}

/// The file of the node set states in the user directory (upstream `.config.nodes.json`).
pub const NODE_STATES_FILE: &str = ".config.nodes.json";

impl RegistryHandle {
    /// Whether the registry has the node set `<module>/<set>`.
    fn has_set(&self, id: &str) -> bool {
        match self.types() {
            Some(types) => types.get_node_info(id).is_some(),
            None => self.all().values().any(|m| m.red_id == id),
        }
    }

    /// The node sets (`<module>/<set>`) with their types, in a stable order.
    pub fn node_sets(&self) -> Vec<(&'static str, Vec<&'static MetaNode>)> {
        let mut sets: Vec<(&'static str, Vec<&'static MetaNode>)> = Vec::new();
        let mut metas: Vec<&'static MetaNode> = self.all().values().copied().collect();
        metas.sort_by_key(|m| (m.module, m.red_id, m.type_));
        for meta in metas {
            match sets.iter_mut().find(|(id, _)| *id == meta.red_id) {
                Some((_, list)) => list.push(meta),
                None => sets.push((meta.red_id, vec![meta])),
            }
        }
        sets
    }

    /// Replace the nodes of a subflow module type with instances of its subflow
    /// ([`subflow::expand_modules`]). The engine does it before it reads a flow configuration.
    pub fn expand_subflow_modules(&self, flows: &mut serde_json::Value) {
        if let Some(types) = self.types() {
            subflow::expand_modules(flows, &|t| types.get_subflow_module(t));
        }
    }

    /// Apply the node set states of a `.config.nodes.json` file: a set with `enabled: false` is
    /// disabled. A missing file changes nothing.
    pub fn load_node_states(&self, path: &std::path::Path) -> crate::Result<()> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let states: serde_json::Value = serde_json::from_str(&text)?;
        for (module, info) in states.as_object().into_iter().flatten() {
            for (set, node) in info.get("nodes").and_then(serde_json::Value::as_object).into_iter().flatten() {
                let id = format!("{module}/{set}");
                let enabled = node.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(true);
                if self.has_set(&id) {
                    self.set_set_enabled(&id, enabled)?;
                }
            }
        }
        Ok(())
    }

    /// The modules of a `.config.nodes.json` file with an enabled node set that this registry
    /// does not have (upstream `getNodeList` with `n.module && n.enabled && !n.loaded`): the
    /// module, its version and its types.
    pub fn missing_modules(&self, path: &std::path::Path) -> crate::Result<Vec<(String, String, Vec<String>)>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let states: serde_json::Value = serde_json::from_str(&text)?;
        let mut missing = Vec::new();
        for (module, info) in states.as_object().into_iter().flatten() {
            let mut types = Vec::new();
            for (set, node) in info.get("nodes").and_then(serde_json::Value::as_object).into_iter().flatten() {
                let id = format!("{module}/{set}");
                let enabled = node.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(true);
                if enabled && !self.has_set(&id) {
                    types.extend(
                        node.get("types")
                            .and_then(serde_json::Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(serde_json::Value::as_str)
                            .map(str::to_owned),
                    );
                }
            }
            if !types.is_empty() {
                let version = info.get("pending_version").or(info.get("version")).and_then(serde_json::Value::as_str);
                missing.push((module.clone(), version.unwrap_or("undefined").to_owned(), types));
            }
        }
        Ok(missing)
    }

    /// Write the node set states to a `.config.nodes.json` file (upstream `saveNodeList`).
    pub fn save_node_states(&self, path: &std::path::Path) -> crate::Result<()> {
        if let Some(types) = self.types() {
            let text = serde_json::to_string_pretty(&serde_json::Value::Object(types.node_list_to_save()))?;
            crate::utils::write_file_atomic(path, text.as_bytes())?;
            return Ok(());
        }
        let mut modules = serde_json::Map::new();
        for (id, metas) in self.node_sets() {
            let meta = metas[0];
            let module = modules.entry(meta.module.to_owned()).or_insert_with(|| {
                serde_json::json!({"name": meta.module, "version": meta.version, "local": meta.local, "user": meta.user, "nodes": {}})
            });
            module["nodes"][meta.red_name] = serde_json::json!({
                "name": meta.red_name,
                "types": metas.iter().map(|m| m.type_).collect::<Vec<_>>(),
                "enabled": self.is_set_enabled(id),
                "local": meta.local,
                "user": meta.user,
                "module": meta.module,
            });
        }
        let text = serde_json::to_string_pretty(&serde_json::Value::Object(modules))?;
        crate::utils::write_file_atomic(path, text.as_bytes())?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct RegistryHandle(Arc<dyn Registry>);

impl Deref for RegistryHandle {
    type Target = Arc<dyn Registry>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug)]
struct RegistryImpl {
    /// The types of the node sets that own them: a type of a node set with a conflict is not here.
    meta_nodes: HashMap<&'static str, &'static MetaNode>,
    /// The module list, with the enabled state of each node set.
    types: TypeRegistry,
    #[cfg(feature = "nodes_connectors")]
    connectors: Vec<Arc<crate::runtime::connectors::Manifest>>,
}

#[derive(Debug)]
pub struct RegistryBuilder {
    metas: Vec<&'static MetaNode>,
    palette: Option<(Vec<util::ModuleRule>, Vec<util::ModuleRule>)>,
    subflows: Vec<localfilesystem::SubflowModuleFile>,
    #[cfg(feature = "nodes_connectors")]
    connectors: Vec<Arc<crate::runtime::connectors::Manifest>>,
}

impl Default for RegistryBuilder {
    fn default() -> Self {
        Self::new().with_builtins()
    }
}

impl RegistryBuilder {
    pub fn new() -> Self {
        Self {
            metas: Vec::new(),
            palette: None,
            subflows: Vec::new(),
            #[cfg(feature = "nodes_connectors")]
            connectors: Vec::new(),
        }
    }

    /// Register a node type. It replaces a type of the same name: an embedder chooses its types.
    pub fn register(mut self, meta_node: &'static MetaNode) -> Self {
        self.metas.retain(|m| m.type_ != meta_node.type_);
        self.metas.push(meta_node);
        self
    }

    /// Register the linked node types (`#[flow_node]`). When two node sets have a type of the same
    /// name, the first one keeps it (the `node-red` module first, then by module name) and the
    /// other one gets the error `type_already_registered`, as upstream.
    pub fn with_builtins(mut self) -> Self {
        for meta in builtins() {
            log::debug!("[REGISTRY] Available built-in Node: '{}'", meta.type_);
            if !self.metas.iter().any(|m| m.type_ == meta.type_ && m.red_id == meta.red_id) {
                self.metas.push(meta);
            }
        }
        #[cfg(feature = "nodes_connectors")]
        for manifest in crate::runtime::connectors::Manifest::builtins() {
            self = self.with_connector(manifest);
        }
        self
    }

    /// Register a Connector. It replaces the Connector with the same id.
    #[cfg(feature = "nodes_connectors")]
    pub fn with_connector(mut self, manifest: crate::runtime::connectors::Manifest) -> Self {
        self.connectors.retain(|m| m.id != manifest.id);
        self.connectors.push(Arc::new(manifest));
        self
    }

    /// Register the Manifests of a directory (`<userDir>/connectors/*.json`).
    #[cfg(feature = "nodes_connectors")]
    pub fn with_connectors_dir(self, dir: &std::path::Path) -> Self {
        crate::runtime::connectors::scan_dir(dir).into_iter().fold(self, Self::with_connector)
    }

    /// Keep only the modules that the palette allow and deny lists accept (upstream
    /// `externalModules.palette.allowList` and `denyList`, `util::check_module_allowed`). The
    /// lists apply to the modules other than `node-red`, as upstream.
    pub fn with_palette_lists(mut self, allow: Option<&[String]>, deny: Option<&[String]>) -> Self {
        if allow.is_some() || deny.is_some() {
            self.palette = Some((util::parse_module_list(allow), util::parse_module_list(deny)));
        }
        self
    }

    /// Register a subflow module: the node set `set` of `module`, with the node type of `subflow`
    /// (`meta.type`, else `sf:<id>`). A flow node of this type runs the subflow.
    pub fn with_subflow_module(mut self, module: &str, version: &str, set: &str, subflow: serde_json::Value) -> Self {
        self.subflows.push(localfilesystem::SubflowModuleFile {
            module: module.to_owned(),
            version: version.to_owned(),
            set: set.to_owned(),
            subflow,
        });
        self
    }

    /// Register the subflow modules of a `node_modules` directory (see
    /// [`localfilesystem::scan_subflow_modules`]).
    pub fn with_subflow_modules_dir(mut self, node_modules: &std::path::Path) -> Self {
        self.subflows.extend(localfilesystem::scan_subflow_modules(node_modules));
        self
    }

    pub fn build(self) -> crate::Result<RegistryHandle> {
        let mut metas = self.metas;
        #[cfg(feature = "nodes_connectors")]
        metas.extend(self.connectors.iter().flat_map(|m| crate::runtime::connectors::meta_nodes(m)));
        if let Some((allow, deny)) = &self.palette {
            metas.retain(|m| {
                let allowed =
                    m.module == "node-red" || util::check_module_allowed(m.module, Some(m.version), allow, deny);
                if !allowed {
                    log::debug!("[REGISTRY] ! Module: {} {} *ignored due to denyList*", m.module, m.version);
                }
                allowed
            });
        }
        if metas.is_empty() {
            log::warn!("There are no meta node in the Registry!");
        }
        let types = TypeRegistry::new(None);
        types.load_metas(&metas).map_err(|e| crate::PnexFlowError::InvalidOperation(e.0))?;
        #[cfg(feature = "nodes_connectors")]
        for manifest in &self.connectors {
            types.set_editor_html(
                &crate::runtime::connectors::set_id(manifest),
                &crate::runtime::connectors::editor_html(manifest),
            );
        }
        for sf in &self.subflows {
            let allowed = self
                .palette
                .as_ref()
                .is_none_or(|(allow, deny)| util::check_module_allowed(&sf.module, Some(&sf.version), allow, deny));
            if !allowed {
                log::debug!("[REGISTRY] ! Module: {} {} *ignored due to denyList*", sf.module, sf.version);
            } else if let Err(e) = types.add_subflow_module(&sf.module, &sf.version, &sf.set, &sf.subflow) {
                crate::runtime::red_log::warn(format!("[{}/{}] {e}", sf.module, sf.set));
            }
        }
        let mut meta_nodes = HashMap::new();
        for meta in metas {
            if types.get_type_id(meta.type_).as_deref() == Some(meta.red_id) {
                meta_nodes.insert(meta.type_, meta);
            } else {
                log::warn!("[REGISTRY] '{}' of {} is already registered by another node set", meta.type_, meta.red_id);
            }
        }
        Ok(RegistryHandle(Arc::new(RegistryImpl {
            meta_nodes,
            types,
            #[cfg(feature = "nodes_connectors")]
            connectors: self.connectors,
        })))
    }
}

impl Registry for RegistryImpl {
    fn all(&self) -> &HashMap<&'static str, &'static MetaNode> {
        &self.meta_nodes
    }

    fn get(&self, type_name: &str) -> Option<&'static MetaNode> {
        self.meta_nodes.get(type_name).copied().filter(|m| self.is_set_enabled(m.red_id))
    }

    fn is_set_enabled(&self, id: &str) -> bool {
        self.types.is_set_enabled(id)
    }

    fn set_set_enabled(&self, id: &str, enabled: bool) -> crate::Result<()> {
        if self.types.get_node_info(id).is_none() {
            return Err(crate::runtime::flows_module::FlowsError {
                code: "unexpected_error",
                message: format!("Unrecognised id: {id}"),
            }
            .into());
        }
        self.types
            .set_set_enabled(id, enabled)
            .map_err(|e| crate::runtime::flows_module::FlowsError { code: "unexpected_error", message: e.0 })?;
        // Enabling a node set loads it (upstream `registry.enableNode`).
        if enabled {
            self.types.load_node_set(id).map_err(|e| crate::PnexFlowError::InvalidOperation(e.0))?;
        }
        Ok(())
    }

    fn types(&self) -> Option<&TypeRegistry> {
        Some(&self.types)
    }

    #[cfg(feature = "nodes_connectors")]
    fn connectors(&self) -> &[Arc<crate::runtime::connectors::Manifest>] {
        &self.connectors
    }
}

impl std::fmt::Debug for dyn Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").field("meta_nodes", self.all()).finish()
    }
}
