use std::sync::{Arc, Weak};

use dashmap::DashMap;
use runtime::flow::*;
use runtime::registry::RegistryHandle;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::context::{Context, ContextManager, ContextManagerBuilder};
use super::credentials::{Credentials, RuntimeSettings};
use super::debug_channel::DebugChannel;
use super::engine_events::{EngineEvent, EngineEventBus};
use super::model::json::{RedFlowConfig, RedGlobalNodeConfig};
use super::model::*;
use super::node_log_channel::NodeLogChannel;
use super::nodes::FlowNodeBehavior;
use super::red_env::*;
use super::status_channel::StatusChannel;
use crate::runtime::model::Variant;
use crate::runtime::nodes::{GlobalNodeBehavior, NodeFactory, NodeMetricsSnapshot, StatusObject, wellknown_names};
use crate::runtime::status_channel::StatusMessage;
use crate::*;

mod deployment;
pub use deployment::DeploymentType;
mod lifecycle;
mod observability;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct EngineArgs {
    /// What the engine does with node types that the registry does not have (`runtime.engine.missing_types`).
    #[serde(default)]
    pub missing_types: MissingTypesMode,
}

/// The behaviour for node types that the registry does not have.
#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MissingTypesMode {
    /// Upstream behaviour: no flow starts until the types are registered.
    #[default]
    Wait,
    /// For an embedder that leaves node types out on purpose: each node of a missing type is built as
    /// the inert `unknown` node, and the flows start. Each missing type is logged as a warning.
    Placeholder,
}

impl EngineArgs {
    pub fn load(cfg: Option<&config::Config>) -> crate::Result<Self> {
        match cfg {
            Some(cfg) => match cfg.get::<Self>("runtime.engine") {
                Ok(res) => Ok(res),
                Err(config::ConfigError::NotFound(_)) => Ok(Self::default()),
                Err(e) => Err(e.into()),
            },
            _ => Ok(Self::default()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Engine {
    inner: Arc<InnerEngine>,
}

#[derive(Debug, Clone)]
pub struct WeakEngine {
    inner: Weak<InnerEngine>,
}

impl WeakEngine {
    pub fn upgrade(&self) -> Option<Engine> {
        Weak::upgrade(&self.inner).map(|x| Engine { inner: x })
    }
}

/// Writes the content of the credentials file.
type CredentialsWriter = Arc<dyn Fn(&serde_json::Value) -> crate::Result<()> + Send + Sync>;

struct InnerEngine {
    shutdown: tokio::sync::RwLock<bool>,
    stop_token: tokio::sync::RwLock<CancellationToken>,
    args: EngineArgs,
    /// The configuration this engine was built with. A redeploy without its own configuration
    /// (the web deploy path) reuses this instead of silently falling back to the defaults.
    elcfg: Option<config::Config>,
    envs: RedEnvs,
    context_manager: Arc<ContextManager>,
    context: Context,

    _context: Variant,
    flows: DashMap<ElementId, Flow>,
    global_nodes: DashMap<ElementId, Arc<dyn GlobalNodeBehavior>>,
    /// The config nodes of the flows (a config node with a `z`): their flow starts and stops them.
    flow_config_nodes: DashMap<ElementId, Arc<dyn GlobalNodeBehavior>>,
    all_flow_nodes: DashMap<ElementId, Arc<dyn FlowNodeBehavior>>,
    request_sessions: Arc<crate::runtime::request_session::RequestSessionManager>,
    /// The routes of the `http in` nodes (upstream `RED.httpNode`).
    http_node_routes: Arc<crate::runtime::http_node::HttpNodeRoutes>,
    debug_channel: DebugChannel,
    status_channel: StatusChannel,
    node_log_channel: NodeLogChannel,
    event_bus: EngineEventBus,
    flows_hash: tokio::sync::RwLock<Vec<u8>>,
    /// Node credentials (upstream `runtime/lib/nodes/credentials.js`), kept out of the flows.
    credentials: Arc<std::sync::Mutex<Credentials>>,
    /// The history of executions, when `runtime.executions` turns it on.
    #[cfg(feature = "executions")]
    executions: Option<Arc<super::executions::Recorder>>,
    /// Where the runtime saves the credentials that it changes itself. The lock also keeps the
    /// writes in order.
    credentials_writer: std::sync::Mutex<Option<CredentialsWriter>>,
    /// The nodes that the running redeploy removes: Node-RED closes them with `removed = true`.
    removed_nodes: std::sync::Mutex<std::collections::HashSet<ElementId>>,
    /// The parsed configuration of the running flows (upstream `activeFlowConfig`).
    active_config: std::sync::Mutex<Option<serde_json::Value>>,
    /// The flows JSON of the active configuration: a failed deploy goes back to it.
    deployed_json: std::sync::Mutex<Option<serde_json::Value>>,
    /// The registry the engine was built with: a start after a stop builds the flows again with it.
    registry: RegistryHandle,
    /// The nodes ran and stopped: the next start builds new ones, as upstream `flows.start`.
    flows_stale: std::sync::atomic::AtomicBool,

    #[cfg(any(test, feature = "pymod"))]
    final_msgs_rx: MsgUnboundedReceiverHolder,

    #[cfg(any(test, feature = "pymod"))]
    final_msgs_tx: MsgUnboundedSender,
}

impl Engine {
    /// Calculate hash of flows JSON (Node-RED compatible - SHA256)
    fn calculate_flows_hash(json: &serde_json::Value) -> Vec<u8> {
        let flows_json = serde_json::to_string(json).unwrap_or_default();
        let mut hasher = Sha256::new();
        hasher.update(flows_json.as_bytes());
        hasher.finalize().to_vec()
    }

    /// Whether the redeploy that stops this node removes it (the `removed` argument of `close`).
    pub fn is_node_removed(&self, id: &ElementId) -> bool {
        self.inner.removed_nodes.lock().expect("removed nodes lock").contains(id)
    }

    /// The node types of the running configuration that the registry does not have
    /// (upstream `activeFlowConfig.missingTypes`).
    /// The missing types that stop the flows from starting: none in `MissingTypesMode::Placeholder`.
    pub(crate) fn blocking_missing_types(&self) -> Vec<String> {
        match self.inner.args.missing_types {
            MissingTypesMode::Wait => self.missing_types(),
            MissingTypesMode::Placeholder => Vec::new(),
        }
    }

    pub fn missing_types(&self) -> Vec<String> {
        let config = self.inner.active_config.lock().expect("active config lock");
        let types = config.as_ref().and_then(|c| c.get("missingTypes")).and_then(serde_json::Value::as_array);
        types.into_iter().flatten().filter_map(|t| t.as_str().map(str::to_owned)).collect()
    }

    pub(crate) fn register_flow_config_node(&self, node: Arc<dyn GlobalNodeBehavior>) {
        self.inner.flow_config_nodes.insert(node.id(), node);
    }

    pub(crate) fn unregister_flow_config_node(&self, id: &ElementId) {
        self.inner.flow_config_nodes.remove(id);
    }

    /// Get flows revision hash as hex string
    pub async fn flows_rev(&self) -> String {
        let hash = self.inner.flows_hash.read().await;
        hex::encode(&*hash)
    }

    pub fn downgrade(&self) -> WeakEngine {
        WeakEngine { inner: Arc::downgrade(&self.inner) }
    }

    pub fn with_json(
        reg: &RegistryHandle,
        json: serde_json::Value,
        elcfg: Option<config::Config>,
    ) -> crate::Result<Engine> {
        Self::with_json_and_credentials(reg, json, serde_json::json!({}), elcfg)
    }

    /// The credentials store of an engine, loaded from the content of the credentials file.
    /// A file that cannot be decrypted is reset, as upstream does (`credentials_load_failed`).
    fn new_credentials(
        reg: &RegistryHandle,
        stored: serde_json::Value,
        project_key: Option<Option<String>>,
        elcfg: Option<&config::Config>,
    ) -> Credentials {
        let types = reg.clone();
        let mut credentials = Credentials::new(Arc::new(RuntimeSettings::from_config(elcfg)))
            .with_node_type_check(move |node_type| types.get(node_type).is_some());
        #[cfg(feature = "nodes_connectors")]
        for manifest in reg.connectors() {
            credentials.register(&manifest.account_type(), super::connectors::credential_fields(manifest));
            credentials.register(&manifest.trigger_type(), super::connectors::trigger_credential_fields(manifest));
        }
        credentials.set_project_key(project_key);
        if let Err(e) = credentials.load(stored) {
            log::error!("Error loading credentials: {e}. The credentials are reset: enter them again and deploy.");
        }
        credentials
    }

    /// Like [`Engine::with_json`], with the content of the credentials file (`flows_cred.json`).
    pub fn with_json_and_credentials(
        reg: &RegistryHandle,
        json: serde_json::Value,
        credentials: serde_json::Value,
        elcfg: Option<config::Config>,
    ) -> crate::Result<Engine> {
        Self::with_json_and_project_credentials(reg, json, credentials, None, elcfg)
    }

    /// Like [`Engine::with_json_and_credentials`], with the key of the active project: `None`
    /// without a project, `Some(None)` for a project without encryption.
    pub fn with_json_and_project_credentials(
        reg: &RegistryHandle,
        json: serde_json::Value,
        credentials: serde_json::Value,
        project_key: Option<Option<String>>,
        elcfg: Option<config::Config>,
    ) -> crate::Result<Engine> {
        Self::load(reg, json, credentials, project_key, elcfg, false)
    }

    /// `skip_failed`: a node that cannot be built is logged and left out, as upstream `createNode`.
    fn load(
        reg: &RegistryHandle,
        json: serde_json::Value,
        credentials: serde_json::Value,
        project_key: Option<Option<String>>,
        elcfg: Option<config::Config>,
        skip_failed: bool,
    ) -> crate::Result<Engine> {
        crate::runtime::flows_util::validate_config(json.as_array().map(Vec::as_slice).unwrap_or_default())?;
        let mut credentials = Self::new_credentials(reg, credentials, project_key, elcfg.as_ref());
        let mut json = json;
        reg.expand_subflow_modules(&mut json);
        let active_json = json.clone();
        let stripped = credentials.apply_to_flows(&mut json);
        let json_values =
            json::deser::load_flows_json_value_with(json, &|t| Self::is_flow_node_type(reg, t)).map_err(|e| {
                log::error!("Failed to load NodeRED JSON value: {e}");
                e
            })?;

        // The process env is never copied into the engine env store: user
        // code (JS `env.get`, `$env` properties) reads this store, and the
        // host process carries platform credentials (PNeX SEC-3). Nodes that
        // need host settings read `std::env` themselves, out of user reach.
        let envs = RedEnvStoreBuilder::default().build();

        // Node-RED `log.init(settings)`: the `logging` settings.
        crate::runtime::red_log::init_from_config(elcfg.as_ref())?;

        let mut ctx_builder = ContextManagerBuilder::new();
        if let Some(ref cfg) = elcfg {
            let _ = ctx_builder.with_config(cfg)?; // Load the section in the configuration
        } else {
            let _ = ctx_builder.load_default();
        }
        let context_manager = ctx_builder.build()?;

        // let context_manager = Arc::new(ContextManager::default());
        let context = context_manager.new_global_context();

        #[cfg(any(test, feature = "pymod"))]
        let final_msgs_channel = tokio::sync::mpsc::unbounded_channel();

        // The revision is the hash of the flows without credentials.
        let flows_hash = Self::calculate_flows_hash(&stripped);

        let credentials = Arc::new(std::sync::Mutex::new(credentials));
        #[cfg(feature = "executions")]
        let executions = super::executions::Recorder::from_config(elcfg.as_ref(), &credentials)?;

        let engine = Self {
            inner: Arc::new(InnerEngine {
                shutdown: tokio::sync::RwLock::new(true),
                removed_nodes: Default::default(),
                active_config: Default::default(),
                deployed_json: Default::default(),
                registry: reg.clone(),
                flows_stale: Default::default(),
                stop_token: tokio::sync::RwLock::new(CancellationToken::new()),
                all_flow_nodes: DashMap::new(),
                global_nodes: DashMap::new(),
                flow_config_nodes: DashMap::new(),
                flows: DashMap::new(),
                _context: Variant::empty_object(),
                envs,
                args: EngineArgs::load(elcfg.as_ref())?,
                elcfg: elcfg.clone(),
                context_manager,
                context,
                request_sessions: Arc::new(Default::default()),
                http_node_routes: Arc::new(Default::default()),
                debug_channel: DebugChannel::new(1000),
                status_channel: StatusChannel::new(1000),
                node_log_channel: NodeLogChannel::new(1000),
                event_bus: EngineEventBus::new(100),
                flows_hash: tokio::sync::RwLock::new(flows_hash.clone()),
                credentials,
                #[cfg(feature = "executions")]
                executions,
                credentials_writer: Default::default(),

                #[cfg(any(test, feature = "pymod"))]
                final_msgs_rx: MsgUnboundedReceiverHolder::new(final_msgs_channel.1),

                #[cfg(any(test, feature = "pymod"))]
                final_msgs_tx: final_msgs_channel.0,
            }),
        };

        engine.set_active_config(&active_json, reg);
        engine.clone().load_global_nodes(json_values.global_nodes, reg.clone(), elcfg.as_ref(), skip_failed)?;
        engine.clone().load_flows(json_values.flows, reg, elcfg.as_ref(), skip_failed)?;

        log::debug!("Loaded flow revision: {}", hex::encode(&flows_hash));
        Ok(engine)
    }

    /// The engine of the saved flows at the start of the runtime. A node that cannot be built is logged and
    /// left out, and the other nodes run. The other constructors, and a deploy, give the error instead.
    pub async fn with_flows_file(
        reg: &RegistryHandle,
        flows_json_path: &str,
        elcfg: Option<config::Config>,
    ) -> crate::Result<Engine> {
        let json_str = tokio::fs::read_to_string(flows_json_path).await?;
        // Upstream `readFile`: an empty flows file holds no flows.
        let json: serde_json::Value =
            if json_str.trim().is_empty() { serde_json::json!([]) } else { serde_json::from_str(&json_str)? };
        let cred_path = super::credentials::credentials_file_path(std::path::Path::new(flows_json_path));
        let credentials = match tokio::fs::read_to_string(&cred_path).await {
            Ok(text) => serde_json::from_str(&text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
            Err(e) => return Err(e.into()),
        };
        let web = elcfg.as_ref().and_then(|cfg| cfg.get::<serde_json::Value>("web").ok()).unwrap_or_default();
        let read_only = web.get("readOnly") == Some(&serde_json::Value::Bool(true));
        let pretty = web.get("flowFilePretty") != Some(&serde_json::Value::Bool(false));
        let engine = Self::load(reg, json, credentials, None, elcfg, true)?;
        engine.set_credentials_writer(move |credentials| {
            crate::runtime::storage::util::write_user_json(&cred_path, credentials, read_only, pretty)
        });
        Ok(engine)
    }

    /// Set where the runtime saves the credentials that it changes itself (an OAuth2 token).
    /// [`Engine::with_flows_file`] sets `flows_cred.json`.
    pub fn set_credentials_writer(
        &self,
        writer: impl Fn(&serde_json::Value) -> crate::Result<()> + Send + Sync + 'static,
    ) {
        *self.inner.credentials_writer.lock().expect("credentials writer lock") = Some(Arc::new(writer));
    }

    /// Write the credentials when they changed, one write at a time. After an error the next
    /// call writes them again.
    pub fn write_credentials_if_dirty(
        &self,
        write: impl FnOnce(&serde_json::Value) -> crate::Result<()>,
    ) -> crate::Result<()> {
        let _in_order = self.inner.credentials_writer.lock().expect("credentials writer lock");
        self.write_credentials(write)
    }

    fn write_credentials(&self, write: impl FnOnce(&serde_json::Value) -> crate::Result<()>) -> crate::Result<()> {
        let Some(credentials) = self.export_credentials_if_dirty()? else { return Ok(()) };
        write(&credentials).inspect_err(|_| self.inner.credentials.lock().expect("credentials lock").set_dirty())
    }

    /// The history of executions, when `runtime.executions` turns it on.
    #[cfg(feature = "executions")]
    pub fn executions(&self) -> Option<&Arc<super::executions::Recorder>> {
        self.inner.executions.as_ref()
    }

    /// The token that stops the running flows.
    #[cfg(feature = "executions")]
    pub(crate) async fn stop_token(&self) -> CancellationToken {
        self.inner.stop_token.read().await.child_token()
    }

    /// The registry of the engine.
    #[cfg(feature = "nodes_connectors")]
    pub(crate) fn registry(&self) -> &RegistryHandle {
        &self.inner.registry
    }

    #[cfg(feature = "nodes_connectors")]
    fn is_deployed(&self, id: &str) -> bool {
        let deployed = self.inner.deployed_json.lock().expect("deployed json lock");
        let nodes = deployed.as_ref().and_then(serde_json::Value::as_array);
        nodes.is_some_and(|nodes| nodes.iter().any(|n| n.get("id").and_then(|i| i.as_str()) == Some(id)))
    }

    /// The stored credentials of a node.
    #[cfg(feature = "nodes_connectors")]
    pub(crate) fn node_credentials(&self, key: &str) -> Option<serde_json::Value> {
        self.inner.credentials.lock().expect("credentials lock").get(key).cloned()
    }

    /// The key of a node in the credentials store: its id as the flows file writes it.
    #[cfg(feature = "nodes_connectors")]
    pub(crate) fn credentials_key(&self, id: &ElementId) -> Option<String> {
        self.inner.credentials.lock().expect("credentials lock").key_of(id)
    }

    /// Change credentials of a deployed node, then save them. Without a writer, they stay in
    /// memory only and the log says so.
    #[cfg(feature = "nodes_connectors")]
    pub(crate) fn update_node_credentials(
        &self,
        key: &str,
        changes: serde_json::Map<String, serde_json::Value>,
    ) -> crate::Result<()> {
        {
            let mut credentials = self.inner.credentials.lock().expect("credentials lock");
            let mut stored = match credentials.get(key).cloned() {
                Some(serde_json::Value::Object(stored)) => stored,
                None if self.is_deployed(key) => Default::default(),
                _ => return Err(PnexFlowError::InvalidOperation(format!("node {key} has no credentials")).into()),
            };
            stored.extend(changes);
            credentials.add(key, serde_json::Value::Object(stored));
        }
        let writer = self.inner.credentials_writer.lock().expect("credentials writer lock");
        match writer.as_ref() {
            Some(writer) => self.write_credentials(|credentials| writer(credentials)),
            None => {
                crate::runtime::red_log::warn("No credentials file: a new token or secret is lost at the next start");
                Ok(())
            }
        }
    }

    /// The content to write to the credentials file, when the credentials changed since the last
    /// call (upstream `credentials.export` after a deploy with `credentialsDirty`).
    pub fn export_credentials_if_dirty(&self) -> crate::Result<Option<serde_json::Value>> {
        let mut credentials = self.inner.credentials.lock().expect("credentials lock");
        if !credentials.dirty() {
            return Ok(None);
        }
        credentials.export().map(Some).map_err(|e| PnexFlowError::InvalidOperation(e.to_string()).into())
    }

    /// Upstream `getCredentialKeyType`: `system`, `user`, `disabled` (empty before a load).
    pub fn credential_key_type(&self) -> &'static str {
        self.inner.credentials.lock().expect("credentials lock").key_type()
    }

    /// `GET /credentials/:type/:id`: text values, and `has_<name>` for passwords. The type tells which
    /// values are passwords, so it must be the type of the deployed node, as the editor writes it:
    /// `subflow` for an instance, `-` for a space.
    pub fn node_credentials_for_editor(&self, node_type: &str, id: &str) -> serde_json::Value {
        let deployed = self.inner.deployed_json.lock().expect("deployed json lock").as_ref().and_then(|json| {
            let node = json.as_array()?.iter().find(|n| n.get("id").and_then(|i| i.as_str()) == Some(id))?;
            node.get("type")?.as_str().map(super::credentials::editor_type)
        });
        if deployed.as_deref() != Some(node_type) {
            return serde_json::json!({});
        }
        self.inner.credentials.lock().expect("credentials lock").for_editor(node_type, id)
    }

    pub fn with_json_string(
        reg: &RegistryHandle,
        json_str: String,
        elcfg: Option<config::Config>,
    ) -> crate::Result<Engine> {
        let json: serde_json::Value = serde_json::from_str(&json_str)?;
        Self::with_json(reg, json, elcfg)
    }

    pub fn get_flow(&self, id: &ElementId) -> Option<Flow> {
        self.inner.flows.get(id).map(|x| x.value().clone())
    }

    /// A node type that runs in a flow (not a config node).
    fn is_flow_node_type(reg: &RegistryHandle, type_name: &str) -> bool {
        reg.get(type_name).is_some_and(|meta| matches!(meta.factory, NodeFactory::Flow(_)))
    }

    fn load_flows(
        &self,
        flow_cfg: Vec<RedFlowConfig>,
        reg: &RegistryHandle,
        elcfg: Option<&config::Config>,
        skip_failed: bool,
    ) -> crate::Result<()> {
        // load flows
        for flow_config in flow_cfg.into_iter() {
            log::info!("---- Loading flow/subflow: (id='{}', label='{}')...", flow_config.id, flow_config.label);
            let flow = Flow::new(self, flow_config, reg, elcfg, skip_failed)?;
            {
                // register all nodes
                for fnode in flow.get_all_flow_nodes().iter() {
                    if self.inner.all_flow_nodes.contains_key(&fnode.id()) {
                        return Err(PnexFlowError::InvalidOperation(format!(
                            "This flow node already existed: {fnode}"
                        ))
                        .into());
                    }
                    self.inner.all_flow_nodes.insert(fnode.id(), fnode.clone());
                }
                //register the flow
                self.inner.flows.insert(flow.id(), flow);
            }
        }
        Ok(())
    }

    fn load_global_nodes(
        &self,
        node_configs: Vec<RedGlobalNodeConfig>,
        reg: RegistryHandle,
        settings: Option<&config::Config>,
        skip_failed: bool,
    ) -> crate::Result<()> {
        for global_config in node_configs.into_iter() {
            let node_type_name = global_config.type_name.as_str();
            let meta_node = if let Some(meta_node) = reg.get(node_type_name) {
                meta_node
            } else {
                log::warn!(
                    "Unknown global configuration node type: (id=`{}`, type=`{}`, name='{}')",
                    global_config.id,
                    global_config.type_name,
                    global_config.name
                );
                reg.get(wellknown_names::UNKNOWN_GLOBAL_NODE).unwrap()
            };

            log::info!(
                "---- Loading global node: (id=`{}`, type=`{}`, name='{}')...",
                global_config.id,
                global_config.type_name,
                global_config.name
            );

            let global_node = match meta_node.factory {
                NodeFactory::Global(factory) => {
                    // Upstream `createNode` maps `${NAME}` settings of config nodes and their credentials.
                    // A config node in a tab is built by its flow, with the env of the flow.
                    let mut global_config = global_config.clone();
                    crate::runtime::eval::map_env_var_properties(&mut global_config.rest, &|name| self.get_env(name));
                    match factory(self, &global_config, settings) {
                        Ok(node) => node,
                        Err(e) if skip_failed => {
                            log::error!("Failed to build global node(id='{}'): {e}", global_config.id);
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                _ => {
                    return Err(PnexFlowError::NotSupported(format!(
                        "Must be a global node: Node(id={0}, type='{1}')",
                        global_config.id, global_config.type_name
                    ))
                    .into());
                }
            };

            self.inner.global_nodes.insert(global_node.id(), Arc::from(global_node));
        }
        Ok(())
    }

    pub async fn inject_msg_to_flow(
        &self,
        flow_id: ElementId,
        msg: MsgHandle,
        cancel: CancellationToken,
    ) -> crate::Result<()> {
        let flow = self.inner.flows.get(&flow_id).as_deref().cloned();
        if let Some(flow) = flow {
            flow.inject_msg(msg, cancel.clone()).await?;
            Ok(())
        } else {
            Err(PnexFlowError::BadArgument("flow_id")).with_context(|| format!("Can not found flow_id: {flow_id}"))
        }
    }

    #[cfg(any(test, feature = "pymod"))]
    pub async fn run_once_with_inject(
        &self,
        expected_msgs: usize,
        timeout: std::time::Duration,
        msgs_to_inject: Vec<(ElementId, Msg)>,
    ) -> crate::Result<Vec<Msg>> {
        // Before the start: a source node can send its first message before `start` returns.
        self.clear_final_msgs().await;
        self.start().await?;
        let result = self.inject_and_wait(expected_msgs, timeout, msgs_to_inject).await;
        self.stop().await?;
        result
    }

    /// Inject `msgs_to_inject` into the running engine and wait for `expected_msgs` outputs.
    #[cfg(any(test, feature = "pymod"))]
    pub async fn inject_and_collect(
        &self,
        expected_msgs: usize,
        timeout: std::time::Duration,
        msgs_to_inject: Vec<(ElementId, Msg)>,
    ) -> crate::Result<Vec<Msg>> {
        self.clear_final_msgs().await;
        self.inject_and_wait(expected_msgs, timeout, msgs_to_inject).await
    }

    #[cfg(any(test, feature = "pymod"))]
    async fn clear_final_msgs(&self) {
        let mut rx = self.inner.final_msgs_rx.rx.lock().await;
        while rx.try_recv().is_ok() {}
    }

    #[cfg(any(test, feature = "pymod"))]
    async fn inject_and_wait(
        &self,
        expected_msgs: usize,
        timeout: std::time::Duration,
        mut msgs_to_inject: Vec<(ElementId, Msg)>,
    ) -> crate::Result<Vec<Msg>> {
        let mut count = 0;
        let mut received = Vec::new();

        let cancel = CancellationToken::new();
        for msg in msgs_to_inject.drain(..) {
            self.inject_msg(&msg.0, MsgHandle::new(msg.1), cancel.clone()).await?;
        }

        let result = tokio::time::timeout(timeout, async {
            while !cancel.is_cancelled() && count < expected_msgs {
                let msg = self.inner.final_msgs_rx.recv_msg(cancel.clone()).await?;
                count += 1;
                let msg = msg.unwrap_async().await;
                received.push(msg);
            }
            cancel.cancel();
            cancel.cancelled().await;
            Ok(())
        })
        .await;

        match result {
            Ok(Ok(())) => Ok(received),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(PnexFlowError::Timeout.into()),
        }
    }

    #[cfg(any(test, feature = "pymod"))]
    pub async fn run_once(&self, expected_msgs: usize, timeout: std::time::Duration) -> crate::Result<Vec<Msg>> {
        self.run_once_with_inject(expected_msgs, timeout, Vec::with_capacity(0)).await
    }

    /// How long a sampling run waits for the first output before it starts sampling.
    ///
    /// Only the *first* output is awaited with this bound; engine start-up cost is what it
    /// absorbs. A run that never produces anything gives up after this.
    #[cfg(any(test, feature = "pymod"))]
    const FIRST_MSG_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

    /// Inject the given messages and collect every output emitted during `window`,
    /// paired with its arrival offset in milliseconds.
    ///
    /// Unlike [`Self::run_once_with_inject`], this does not wait for a message count: it
    /// samples the flow for a fixed duration and returns whatever arrived in that window.
    /// Node-RED's rate-limiting specs are written that way (inject a burst, sample for
    /// `runtimeInMillis`, then count and check the spacing), which is impossible to
    /// express with a count. Offsets are relative to the first observed output. Reached
    /// from pytest through the `run_flows_for_once` binding.
    #[cfg(any(test, feature = "pymod"))]
    pub async fn run_window_with_inject(
        &self,
        window: std::time::Duration,
        msgs_to_inject: Vec<(ElementId, Msg)>,
    ) -> crate::Result<Vec<(Msg, f64, f64)>> {
        let scheduled = msgs_to_inject.into_iter().map(|(id, msg)| (id, msg, 0.0)).collect();
        self.run_window_with_schedule(window, scheduled).await
    }

    /// Like [`Self::run_window_with_inject`], but every message carries the delay (in
    /// milliseconds, relative to the start of the run) after which it is injected.
    ///
    /// Node-RED's drop-rate specs feed the node a *stream* rather than a burst - their helper
    /// spaces the injections out with `setTimeout` - and a burst cannot exercise a rate limit
    /// that drops what arrives too soon. A delay of zero injects immediately.
    ///
    /// Each output is reported with two offsets in milliseconds: the first is relative to the
    /// first observed output (upstream's sampling helper measures the gap to the previous
    /// message, and the first one has none), the second is relative to the start of the run.
    /// The delay-node specs assert *when* a node completes a message, which needs the second
    /// one; the sampling window starts at the first output, so the first keeps that window
    /// independent of engine start-up cost.
    #[cfg(any(test, feature = "pymod"))]
    pub async fn run_window_with_schedule(
        &self,
        window: std::time::Duration,
        mut msgs_to_inject: Vec<(ElementId, Msg, f64)>,
    ) -> crate::Result<Vec<(Msg, f64, f64)>> {
        self.clear_final_msgs().await;
        self.start().await?;

        let run_start = std::time::Instant::now();
        let cancel = CancellationToken::new();
        let mut deferred = Vec::new();
        let mut delayed = Vec::new();
        for (node_id, msg, delay_ms) in msgs_to_inject.drain(..) {
            if delay_ms <= 0.0 {
                self.inject_msg(&node_id, MsgHandle::new(msg), cancel.clone()).await?;
            } else {
                delayed.push((node_id, msg, delay_ms));
            }
        }
        // Stable ordering mirrors consecutive receive() calls in a single Node-RED timer.
        delayed.sort_by(|a, b| a.2.total_cmp(&b.2));
        if !delayed.is_empty() {
            let engine = self.clone();
            let inject_cancel = cancel.clone();
            let schedule_start = tokio::time::Instant::now();
            deferred.push(tokio::spawn(async move {
                for (node_id, msg, delay_ms) in delayed {
                    tokio::select! {
                        _ = inject_cancel.cancelled() => return,
                        _ = tokio::time::sleep_until(schedule_start + std::time::Duration::from_secs_f64(delay_ms / 1000.0)) => {
                            if engine.inject_msg(&node_id, MsgHandle::new(msg), inject_cancel.clone()).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }));
        }

        // Node-RED's sampling helper starts its clock when the first message is received
        // (it measures the gap to the *previous* message and the first one has none), so
        // arrival offsets are reported relative to the first observed message. Anchoring to
        // the first send also keeps them deterministic regardless of engine start-up cost.
        //
        // Waiting for that first message also keeps the engine's start-up cost out of the
        // sampling window, which would otherwise eat into it.
        let mut start: Option<std::time::Instant> = None;
        let mut received = Vec::new();
        let first =
            tokio::time::timeout(Self::FIRST_MSG_GRACE, self.inner.final_msgs_rx.recv_msg(cancel.clone())).await;
        if let Ok(Ok(msg)) = first {
            start = Some(std::time::Instant::now());
            let since_start_ms = run_start.elapsed().as_secs_f64() * 1000.0;
            received.push((msg.unwrap_async().await, 0.0, since_start_ms));
        }

        if start.is_some() {
            let _ = tokio::time::timeout(window, async {
                loop {
                    let msg = match self.inner.final_msgs_rx.recv_msg(cancel.clone()).await {
                        Ok(msg) => msg,
                        Err(_) => break,
                    };
                    let arrival_ms = start.unwrap().elapsed().as_secs_f64() * 1000.0;
                    let since_start_ms = run_start.elapsed().as_secs_f64() * 1000.0;
                    received.push((msg.unwrap_async().await, arrival_ms, since_start_ms));
                }
            })
            .await;
        }

        // Drain anything that landed while the window was closing
        {
            let mut rx = self.inner.final_msgs_rx.rx.lock().await;
            while let Ok(msg) = rx.try_recv() {
                let arrival_ms = start.get_or_insert_with(std::time::Instant::now).elapsed().as_secs_f64() * 1000.0;
                let since_start_ms = run_start.elapsed().as_secs_f64() * 1000.0;
                received.push((msg.unwrap_async().await, arrival_ms, since_start_ms));
            }
        }

        self.stop().await?;

        // Any injection still waiting for its slot belongs to a run that is over.
        for task in deferred {
            task.abort();
        }

        Ok(received)
    }

    pub async fn inject_msg(
        &self,
        flow_node_id: &ElementId,
        msg: MsgHandle,
        cancel: CancellationToken,
    ) -> crate::Result<()> {
        let node = self
            .find_flow_node_by_id(flow_node_id)
            .ok_or(PnexFlowError::BadArgument("flow_node_id"))
            .with_context(|| format!("Cannot found the flow node, id='{flow_node_id}'"))?;
        node.inject_msg(msg, cancel).await
    }

    /// The outputs that wait, without a start, a stop or a loss: for a test over several runs.
    #[cfg(all(test, feature = "nodes_connectors"))]
    pub(crate) async fn drain_final_msgs(&self) -> Vec<MsgHandle> {
        let mut rx = self.inner.final_msgs_rx.rx.lock().await;
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[cfg(any(test, feature = "pymod"))]
    pub fn recv_final_msg(&self, msg: MsgHandle) -> crate::Result<()> {
        self.inner.final_msgs_tx.send(msg)?;
        Ok(())
    }
}

impl std::fmt::Debug for InnerEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // TODO
        f.debug_struct("FlowEngine").finish()
    }
}

#[cfg(test)]
pub fn build_test_engine(flows_json: serde_json::Value) -> crate::Result<Engine> {
    let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
    Engine::with_json(&registry, flows_json, None)
}

impl Engine {
    pub fn request_sessions(&self) -> &crate::runtime::request_session::RequestSessionManager {
        &self.inner.request_sessions
    }

    /// The routes of the `http in` nodes, that a server gives to [`crate::runtime::http_node::HttpNodeApp`].
    pub fn http_node_routes(&self) -> &Arc<crate::runtime::http_node::HttpNodeRoutes> {
        &self.inner.http_node_routes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    /// A18: a deploy that fails keeps the flows that ran before it.
    #[cfg(feature = "nodes_http")]
    #[tokio::test]
    async fn failed_deploy_restores_the_previous_flows() {
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let good = json!([
            { "id": "100", "type": "tab" },
            { "id": "1", "z": "100", "type": "http in", "url": "/a", "method": "get", "wires": [] }
        ]);
        let engine = Engine::with_json(&registry, good, None).unwrap();
        engine.start().await.unwrap();
        let rev = engine.flows_rev().await;
        let bad = json!([
            { "id": "100", "type": "tab" },
            { "id": "2", "z": "100", "type": "http in", "url": "/b", "port": 1880, "wires": [] }
        ]);
        let error = engine.deploy_flows(bad, &registry, None, DeploymentType::Full).await.unwrap_err();
        assert!(error.to_string().contains("port") || format!("{error:?}").contains("port"), "{error:?}");
        assert!(engine.is_running());
        assert!(engine.find_flow_node_by_id(&"1".parse().unwrap()).is_some());
        assert!(engine.find_flow_node_by_id(&"2".parse().unwrap()).is_none());
        assert_eq!(engine.flows_rev().await, rev);
        engine.stop().await.unwrap();
    }

    #[tokio::test]
    async fn missing_types_wait_or_run_as_placeholder() {
        let flows = json!([
            { "id": "100", "type": "tab", "label": "Flow 1" },
            { "id": "1", "z": "100", "type": "not-a-registered-type", "wires": [] }
        ]);
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = Engine::with_json(&registry, flows.clone(), None).unwrap();
        engine.start().await.unwrap();
        assert!(!engine.is_running(), "upstream waits for the missing types");

        let cfg = config::Config::builder().set_override("runtime.engine.missing_types", "placeholder").unwrap();
        let engine = Engine::with_json(&registry, flows, Some(cfg.build().unwrap())).unwrap();
        engine.start().await.unwrap();
        assert!(engine.is_running(), "the placeholder mode starts with the unknown node");
        engine.stop().await.unwrap();
    }

    fn make_simple_flows_json() -> serde_json::Value {
        let flows_json = json!([
        { "id": "100", "type": "tab", "label": "Flow 1" },
        { "id": "1", "type": "inject", "z": "100", "name": "", "props": [
                { "p": "payload" },
                { "p": "topic", "vt": "str" },
                { "p": "target", "vt": "str", "v": "double payload" }
            ],
            "once": true, "onceDelay": 0, "repeat": "", "topic": "",
            "payload": "foo", "payloadType": "str",
            "wires": [ [ "2" ] ]
        },
        { "id": "2", "z": "100", "type": "test-once" }
        ]);
        flows_json
    }

    fn make_flows_json_that_contains_subflows() -> serde_json::Value {
        let flows_json = json!([
        { "id": "999", "type": "inject", "z": "100", "name": "", "props": [
                { "p": "payload" },
                { "p": "topic", "vt": "str" },
                { "p": "target", "vt": "str", "v": "double payload" }
            ],
            "repeat": "", "once": true, "onceDelay": 0, "topic": "",
            "payload": "123", "payloadType": "num",
            "wires": [ [ "5" ] ]
        },
        { "id": "100", "type": "tab", "label": "Flow 1" },
        { "id": "200", "type": "tab", "label": "Flow 2" },
        { "id": "1", "z": "100", "type": "link in", "name": "double payload", "wires": [ [ "3" ] ] },
        { "id": "2", "z": "200", "type": "link in", "name": "double payload", "wires": [ [ "3" ] ] },
        { "id": "3", "z": "100", "type": "function", "func": "msg.payload+=msg.payload;return msg;", "wires": [["4"]]},
        { "id": "4", "z": "100", "type": "link out", "mode": "return" },
        { "id": "5", "z": "100", "type": "link call", "linkType": "dynamic", "links": [], "wires": [ [ "6" ] ] },
        { "id": "6", "z": "100", "type": "test-once" }
        ]);
        flows_json
    }

    #[tokio::test]
    async fn test_it_should_able_to_inject_msgs() {
        let flows_json = serde_json::json!([
            { "id": "100", "type": "tab", "label": "Flow 1" },
            { "id": "1", "z": "100", "type": "test-once" }
        ]);
        let engine = build_test_engine(flows_json).unwrap();
        let msgs_to_inject_json = serde_json::json!([
            ["1", {"payload": "foo"}],
            ["1", {"payload": "bar"}],
        ]);
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs = engine.run_once_with_inject(2, Duration::from_secs(5), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 2);
        {
            let msg0 = msgs[0].as_variant_object();
            assert_eq!(msg0.get("payload").unwrap(), &Variant::from("foo"));
        }
        {
            let msg1 = msgs[1].as_variant_object();
            assert_eq!(msg1.get("payload").unwrap(), &Variant::from("bar"));
        }
    }

    #[tokio::test]
    async fn test_it_should_load_and_run_simple_json_without_configuration() {
        let flows_json = make_simple_flows_json();
        let engine = build_test_engine(flows_json).unwrap();
        let msgs = engine.run_once(1, Duration::from_secs(5)).await.unwrap();
        assert_eq!(msgs.len(), 1);
        let msg = msgs[0].as_variant_object();
        assert_eq!(msg.get("payload").unwrap(), &Variant::from("foo"));
    }

    #[tokio::test]
    async fn test_it_should_load_and_run_complex_json_without_configuration() {
        let flows_json = make_flows_json_that_contains_subflows();
        let engine = build_test_engine(flows_json).unwrap();
        let msgs = engine.run_once(1, Duration::from_secs(5)).await.unwrap();
        assert_eq!(msgs.len(), 1);
        let msg = msgs[0].as_variant_object();
        assert_eq!(msg.get("payload").unwrap(), &Variant::from(123 * 2));
    }

    /// Upstream accepts a subflow without an instance: it is a template that runs nothing, as the
    /// subflows that only it holds.
    #[tokio::test]
    async fn a_subflow_without_instance_is_a_template() {
        let mut flows_json = make_simple_flows_json();
        let unused = json!([
            { "id": "300", "type": "subflow", "name": "unused", "in": [{"wires": [{"id": "301"}]}], "out": [] },
            { "id": "301", "z": "300", "type": "function", "func": "return msg;", "wires": [] },
            { "id": "302", "z": "300", "type": "subflow:400", "wires": [] },
            { "id": "400", "type": "subflow", "name": "nested", "in": [], "out": [] },
            { "id": "401", "z": "400", "type": "function", "func": "return msg;", "wires": [] }
        ]);
        flows_json.as_array_mut().unwrap().extend(unused.as_array().unwrap().iter().cloned());
        let engine = build_test_engine(flows_json).unwrap();
        let msgs = engine.run_once(1, Duration::from_secs(5)).await.unwrap();
        assert_eq!(msgs[0].as_variant_object().get("payload").unwrap(), &Variant::from("foo"));
    }

    /// A20: stop then start runs the flows again (`POST /flows/state`, `Engine::restart`).
    #[tokio::test]
    async fn stop_then_start_runs_the_flows_again() {
        let flows_json = json!([
            { "id": "100", "type": "tab" },
            { "id": "1", "z": "100", "type": "change", "rules": [], "wires": [["2"]] },
            { "id": "2", "z": "100", "type": "test-once" }
        ]);
        let engine = build_test_engine(flows_json).unwrap();
        for payload in ["a", "b"] {
            let inject = Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": payload}]])).unwrap();
            let msgs = engine.run_once_with_inject(1, Duration::from_secs(5), inject).await.unwrap();
            assert_eq!(msgs[0].as_variant_object().get("payload").unwrap(), &Variant::from(payload));
        }
    }

    /// A partial deploy that changes a group restarts the nodes of the group only, as upstream
    /// (`diffConfigs` marks the nodes of a changed group as changed).
    #[tokio::test]
    async fn a_changed_group_restarts_its_nodes_only() {
        let flows = |value: &str| {
            json!([
                { "id": "100", "type": "tab" },
                { "id": "200", "z": "100", "type": "group", "nodes": ["1"],
                  "env": [{ "name": "G", "value": value, "type": "str" }] },
                { "id": "1", "z": "100", "g": "200", "type": "change", "rules": [], "wires": [] },
                { "id": "2", "z": "100", "type": "change", "rules": [], "wires": [] }
            ])
        };
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = Engine::with_json(&registry, flows("a"), None).unwrap();
        engine.start().await.unwrap();
        let node = |id: &str| engine.find_flow_node_by_id(&id.parse().unwrap()).unwrap();
        let (in_group, outside) = (node("1"), node("2"));
        assert_eq!(in_group.get_base().envs.evalute_env("G").unwrap(), Variant::from("a"));

        engine.deploy_flows(flows("b"), &registry, None, DeploymentType::Nodes).await.unwrap();
        assert!(!Arc::ptr_eq(&in_group, &node("1")), "the node of the changed group restarts");
        assert!(Arc::ptr_eq(&outside, &node("2")), "the other nodes of the flow keep running");
        assert_eq!(node("1").get_base().envs.evalute_env("G").unwrap(), Variant::from("b"));
        engine.stop().await.unwrap();
    }

    /// A19: a wire loop (A -> B -> A) deploys and runs, as upstream.
    #[cfg(feature = "js")]
    #[tokio::test]
    async fn a_wire_loop_runs() {
        let flows_json = json!([
            { "id": "100", "type": "tab" },
            { "id": "1", "z": "100", "type": "function", "outputs": 2, "wires": [["2"], ["3"]],
              "func": "msg.n = (msg.n || 0) + 1; return msg.n < 3 ? [msg, null] : [null, msg];" },
            { "id": "2", "z": "100", "type": "change", "rules": [], "wires": [["1"]] },
            { "id": "3", "z": "100", "type": "test-once" }
        ]);
        let engine = build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": "x"}]])).unwrap();
        let msgs = engine.run_once_with_inject(1, Duration::from_secs(5), msgs_to_inject).await.unwrap();
        assert_eq!(msgs[0].as_variant_object().get("n").unwrap(), &Variant::from(3));
    }

    #[tokio::test]
    async fn test_it_should_json_flows_multiple_times() {
        let flows_json = make_flows_json_that_contains_subflows();
        for _ in 0..10 {
            let res = build_test_engine(flows_json.clone());
            assert!(res.is_ok());
        }
    }

    /// A deploy from the web API has no configuration of its own; the settings the engine was
    /// built with must survive it, otherwise every `runtime.*` knob silently reverts to its default
    /// the first time a user hits deploy.
    #[tokio::test]
    async fn test_redeploy_should_keep_the_engine_configuration() {
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let elcfg = config::Config::builder()
            .set_override("runtime.context.default", "memory")
            .unwrap()
            .set_override("runtime.context.stores.memory.provider", "memory")
            .unwrap()
            .set_override("runtime.flow.node_message_buffer_max_length", 2i64)
            .unwrap()
            .build()
            .unwrap();

        let flows_json = make_simple_flows_json();
        let engine = Engine::with_json(&registry, flows_json.clone(), Some(elcfg)).unwrap();
        engine.redeploy_flows(flows_json, &registry, None).await.unwrap();

        let flow = engine.get_flow(&"100".parse().expect("valid flow id")).expect("The flow must be loaded");
        assert_eq!(flow.settings().node_message_buffer_max_length, 2);
        engine.stop().await.unwrap();
    }

    /// A node that waits on the full queue of its catch node goes on when a deploy replaces that catch node.
    #[cfg(feature = "js")]
    #[tokio::test]
    async fn a_node_goes_on_when_its_full_catch_node_is_redeployed() {
        let flows = |name: &str| {
            json!([
                { "id": "100", "type": "tab" },
                { "id": "1", "z": "100", "type": "function", "func": "throw new Error('boom');", "wires": [] },
                { "id": "2", "z": "100", "type": "catch", "name": name, "scope": null, "wires": [["3"]] },
                { "id": "3", "z": "100", "type": "test-once" }
            ])
        };
        let elcfg = config::Config::builder().set_override("runtime.flow.node_msg_queue_capacity", 1i64).unwrap();
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = Engine::with_json(&registry, flows("a"), Some(elcfg.build().unwrap())).unwrap();
        engine.start().await.unwrap();
        // The catch node takes nothing more: the first error fills its queue, the second one waits.
        engine.get_flow(&"100".parse().unwrap()).unwrap().stop_node_list(&["2".parse().unwrap()]).await;
        let inject = || Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": "x"}]])).unwrap().remove(0);
        for _ in 0..2 {
            let (id, msg) = inject();
            engine.inject_msg(&id, MsgHandle::new(msg), CancellationToken::new()).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;

        engine.deploy_flows(flows("b"), &registry, None, DeploymentType::Nodes).await.unwrap();
        let msgs = engine.inject_and_collect(1, Duration::from_secs(5), vec![inject()]).await.unwrap();
        assert!(msgs[0].get("error").is_some());
        engine.stop().await.unwrap();
    }

    /// A context store that cannot write its files stops with an error in the log, as upstream: the
    /// engine starts again, and the values are still there.
    #[tokio::test]
    async fn an_engine_that_cannot_save_its_context_starts_again() {
        let dir = std::env::temp_dir().join(format!("pnex-flow-stop-{}", uuid::Uuid::new_v4().simple()));
        let elcfg = config::Config::builder()
            .set_override("runtime.context.default", "file")
            .unwrap()
            .set_override("runtime.context.stores.file.provider", "localfilesystem")
            .unwrap()
            .set_override("runtime.context.stores.file.dir", dir.to_str().unwrap())
            .unwrap()
            .build()
            .unwrap();
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = Engine::with_json(&registry, json!([{ "id": "100", "type": "tab" }]), Some(elcfg)).unwrap();
        engine.start().await.unwrap();
        let store = engine.get_context_manager().store_or_default(None);
        let key = propex::parse("k").unwrap();
        store.set_one("global", &key, "new".into()).await.unwrap();

        // A file where the directory of the scope must be.
        let scope_dir = dir.join("context").join("global");
        std::fs::write(&scope_dir, "").unwrap();
        engine.stop().await.unwrap();
        assert!(!engine.is_running());

        std::fs::remove_file(&scope_dir).unwrap();
        std::fs::create_dir(&scope_dir).unwrap();
        std::fs::write(scope_dir.join("global.json"), r#"{"k": "old"}"#).unwrap();
        engine.start().await.unwrap();
        assert!(engine.is_running());
        assert_eq!(store.get_one("global", &key).await.unwrap(), Variant::from("new"));
        engine.stop().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Upstream `createNode` logs the error of a node and starts the others. A deploy still gives the error.
    #[cfg(feature = "nodes_http")]
    #[tokio::test]
    async fn a_node_that_cannot_be_built_does_not_stop_the_start() {
        let file = std::env::temp_dir().join(format!("pnex-flow-start-{}.json", uuid::Uuid::new_v4().simple()));
        let flows = json!([
            { "id": "100", "type": "tab" },
            { "id": "1", "z": "100", "type": "change", "rules": [], "wires": [["2", "3"]] },
            { "id": "2", "z": "100", "type": "test-once" },
            { "id": "3", "z": "100", "type": "http in", "url": "/b", "port": 1880, "wires": [] }
        ]);
        std::fs::write(&file, flows.to_string()).unwrap();
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = Engine::with_flows_file(&registry, file.to_str().unwrap(), None).await.unwrap();
        let inject = || Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": "x"}]])).unwrap();
        // The second start builds the flows again.
        for _ in 0..2 {
            let msgs = engine.run_once_with_inject(1, Duration::from_secs(5), inject()).await.unwrap();
            assert_eq!(msgs.len(), 1);
        }
        engine.start().await.unwrap();
        assert!(engine.deploy_flows(flows.clone(), &registry, None, DeploymentType::Full).await.is_err());
        let msgs = engine.inject_and_collect(1, Duration::from_secs(5), inject()).await.unwrap();
        assert_eq!(msgs.len(), 1, "the flows from before the deploy run again");
        engine.stop().await.unwrap();
        assert!(Engine::with_json(&registry, flows, None).is_err(), "an embedder gets the error");
        let _ = std::fs::remove_file(&file);
    }

    /// A refreshed OAuth2 token follows the same rules as a deploy.
    #[cfg(feature = "nodes_connectors")]
    #[tokio::test]
    async fn the_credentials_writer_keeps_a_backup_and_respects_read_only() {
        let dir = std::env::temp_dir().join(format!("pnex-flow-cred-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, cred) = (dir.join("flows.json"), dir.join("flows_cred.json"));
        std::fs::write(&file, "[]").unwrap();
        let old = r#"{"1":{"token":"old"}}"#;
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        for read_only in [true, false] {
            std::fs::write(&cred, old).unwrap();
            let config = config::Config::builder()
                .set_override("web.readOnly", read_only)
                .and_then(|c| c.set_override("credentialSecret", false))
                .and_then(|c| c.build())
                .unwrap();
            let engine = Engine::with_flows_file(&registry, file.to_str().unwrap(), Some(config)).await.unwrap();
            engine.inner.credentials.lock().unwrap().add("1", json!({"token": "old"}));
            let new = json!({"token": "new"}).as_object().cloned().unwrap();
            engine.update_node_credentials("1", new).unwrap();
            let text = std::fs::read_to_string(&cred).unwrap();
            assert_eq!(text == old, read_only, "{text}");
            assert_eq!(dir.join(".flows_cred.json.backup").exists(), !read_only);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
