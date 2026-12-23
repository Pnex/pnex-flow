use std::cmp::Ordering;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Weak};

use common_nodes::catch::CatchNode;
use common_nodes::status::StatusNode;
use dashmap::DashMap;
use itertools::Itertools;
use serde::Deserialize;
use smallvec::SmallVec;
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use super::context::Context;
use super::engine::{Engine, WeakEngine};
use super::group::{Group, GroupParent};
use super::registry::RegistryHandle;
use super::subflow::SubflowState;
use crate::PnexFlowError;
#[cfg(feature = "executions")]
use crate::runtime::executions;
use crate::runtime::model::json::*;
use crate::runtime::model::*;
use crate::runtime::nodes::*;
use crate::runtime::red_env::*;
use crate::runtime::registry::Registry;

pub type NodeCandidates = SmallVec<[(usize, Arc<dyn FlowNodeBehavior>); 8]>;

#[derive(Debug, Clone, Deserialize)]
pub struct FlowSettings {
    #[serde(default = "default_node_msg_queue_capacity")]
    pub node_msg_queue_capacity: usize,

    /// How many messages a node may keep buffered while it works on message sequences; `0` means no
    /// limit. This is Node-RED's `nodeMessageBufferMaxLength` settings.js property, which upstream
    /// applies to the nodes operating on sequences (switch, delay, split, sort, batch).
    #[serde(default)]
    pub node_message_buffer_max_length: usize,

    /// How many messages the TCP nodes may queue while a connection is busy. This is Node-RED's
    /// `tcpMsgQueueSize` settings.js property; when the queue is full the oldest message is
    /// dropped, as upstream's `enqueue` does.
    #[serde(default = "default_tcp_msg_queue_size")]
    pub tcp_msg_queue_size: usize,

    /// How long a node may take to close, in milliseconds: Node-RED's `nodeCloseTimeout`. A stop
    /// does not wait longer, and the node reports `Error stopping node: Close timed out`.
    #[serde(default = "default_node_close_timeout")]
    pub node_close_timeout: u64,

    /// Each `function` node runs its script on its own OS thread, so a busy script cannot hold a
    /// worker of a runtime that several owners share. `false` runs it in the task of the node:
    /// less CPU and memory, but a busy script stops the other nodes of its worker until its
    /// time limit, as in Node-RED.
    #[serde(default = "default_function_thread")]
    pub function_thread: bool,
}

fn default_function_thread() -> bool {
    true
}

fn default_node_close_timeout() -> u64 {
    15000
}

fn default_node_msg_queue_capacity() -> usize {
    16
}

fn default_tcp_msg_queue_size() -> usize {
    1000
}

impl FlowSettings {
    pub fn load(settings: Option<&config::Config>) -> crate::Result<Self> {
        let flow_settings = match settings {
            Some(settings) => match settings.get::<Self>("runtime.flow") {
                Ok(res) => res,
                Err(config::ConfigError::NotFound(_)) => Self::default(),
                Err(e) => return Err(e.into()),
            },
            _ => Self::default(),
        };

        // `mpsc::channel(0)` panics, so a zero queue capacity cannot be honoured: reject the
        // configuration here instead of aborting a node task later.
        if flow_settings.node_msg_queue_capacity == 0 {
            use anyhow::Context;
            return Err(PnexFlowError::Configuration)
                .with_context(|| "`runtime.flow.node_msg_queue_capacity` must be greater than zero");
        }

        Ok(flow_settings)
    }
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self {
            node_msg_queue_capacity: default_node_msg_queue_capacity(),
            node_message_buffer_max_length: 0,
            tcp_msg_queue_size: default_tcp_msg_queue_size(),
            node_close_timeout: default_node_close_timeout(),
            function_thread: default_function_thread(),
        }
    }
}

/// The input queue of a node, without a reference to the node: when a deploy drops the node, a send that
/// waits on its full queue ends with an error.
pub(crate) fn queue_of(node: &Arc<dyn FlowNodeBehavior>) -> PortWire {
    PortWire { target: node.id(), msg_sender: node.get_base().msg_tx.clone() }
}

/// A node that [`Flow::get_node`] finds: a flow node or a config node.
#[derive(Clone)]
pub enum NodeRef {
    Flow(Arc<dyn FlowNodeBehavior>),
    Config(Arc<dyn GlobalNodeBehavior>),
}

impl NodeRef {
    pub fn id(&self) -> ElementId {
        match self {
            NodeRef::Flow(node) => node.id(),
            NodeRef::Config(node) => node.id(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Flow {
    inner: Arc<InnerFlow>,
}

#[derive(Debug, Clone)]
pub struct WeakFlow {
    inner: Weak<InnerFlow>,
}

impl WeakFlow {
    pub fn upgrade(&self) -> Option<Flow> {
        Weak::upgrade(&self.inner).map(|x| Flow { inner: x })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowKind {
    GlobalFlow,
    Subflow,
}

impl std::str::FromStr for FlowKind {
    type Err = PnexFlowError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "tab" => Ok(FlowKind::GlobalFlow),
            "subflow" => Ok(FlowKind::Subflow),
            _ => Err(PnexFlowError::BadArgument("s")),
        }
    }
}

#[derive(Debug)]
struct InnerFlow {
    id: ElementId,
    parent: Option<ElementId>,
    label: String,
    disabled: bool,
    args: FlowSettings,
    ordering: usize,
    type_str: &'static str,

    engine: WeakEngine,

    stop_token: CancellationToken,

    pub(crate) groups: DashMap<ElementId, Group>,
    pub(crate) nodes: DashMap<ElementId, Arc<dyn FlowNodeBehavior>>,
    /// The config nodes of the flow (a config node with a `z`), in the order of their creation.
    config_nodes: std::sync::Mutex<Vec<Arc<dyn GlobalNodeBehavior>>>,
    /// The config nodes that the flow built and did not start yet.
    config_nodes_to_start: std::sync::Mutex<Vec<Arc<dyn GlobalNodeBehavior>>>,
    pub(crate) complete_nodes_map: DashMap<ElementId, Vec<Arc<dyn FlowNodeBehavior>>>,
    pub(crate) status_nodes: std::sync::RwLock<Vec<Arc<dyn FlowNodeBehavior>>>,
    pub(crate) catch_nodes: std::sync::RwLock<Vec<Arc<dyn FlowNodeBehavior>>>,
    pub(crate) _context: RwLock<Variant>,
    /// The running task of each started node, with the token that stops it alone.
    pub(crate) node_tasks: Mutex<HashMap<ElementId, (CancellationToken, tokio::task::JoinHandle<()>)>>,

    subflow_state: Option<SubflowState>,
    /// The output ports of a subflow (`out` of the subflow definition).
    out_ports: Vec<RedSubflowPort>,

    envs: RedEnvs,
    context: Context,
}

impl FlowsElement for Flow {
    fn id(&self) -> ElementId {
        self.inner.id
    }

    fn name(&self) -> &str {
        &self.inner.label
    }

    fn type_str(&self) -> &'static str {
        self.inner.type_str
    }

    fn ordering(&self) -> usize {
        self.inner.ordering
    }

    fn parent_element(&self) -> Option<ElementId> {
        self.inner.parent
    }

    fn as_any(&self) -> &dyn ::std::any::Any {
        self
    }

    fn is_disabled(&self) -> bool {
        self.inner.disabled
    }

    fn get_path(&self) -> String {
        match self.parent_element() {
            Some(parent_id) => self
                .inner
                .engine
                .upgrade()
                .and_then(|engine| engine.find_flow_node_by_id(&parent_id))
                .map(|instance| instance.get_path())
                .unwrap_or_else(|| self.inner.id.to_string()),
            None => self.inner.id.to_string(),
        }
    }
}

impl ContextHolder for Flow {
    fn context(&self) -> &Context {
        &self.inner.context
    }
}

impl Flow {
    pub fn downgrade(&self) -> WeakFlow {
        WeakFlow { inner: Arc::downgrade(&self.inner) }
    }

    async fn start_nodes(&self, stop_token: CancellationToken) -> crate::Result<()> {
        let nodes = self.inner.nodes.iter().map(|x| x.value().clone()).collect();
        self.start_node_list(nodes, &stop_token).await
    }

    async fn start_node_list(
        &self,
        nodes: Vec<Arc<dyn FlowNodeBehavior>>,
        stop_token: &CancellationToken,
    ) -> crate::Result<()> {
        for node in nodes.into_iter().sorted_by_key(|n| n.ordering()) {
            if node.is_disabled() {
                log::warn!("------ Skipping disabled node {node}.");
                continue;
            }

            // Start the async-task of each flow node
            log::info!("------ Starting node {node}...",);

            let node_token = stop_token.child_token();
            let run_token = node_token.clone();
            node.on_starting().await;
            let id = node.id();
            // shortcut: a node of a subflow counts under the subflow instance id, which the host drops; resolve to the tab if subflows are used.
            let handle = tokio::spawn(crate::runtime::usage::measured(self.id(), async move {
                let node_ref = node.as_ref();
                let _ = node.clone().run(run_token).await;
                log::info!("------ {node_ref} has been stopped.",);
            }));
            self.inner.node_tasks.lock().await.insert(id, (node_token, handle));
        }

        Ok(())
    }

    async fn stop_nodes(&self) -> crate::Result<()> {
        let tasks: Vec<_> = self.inner.node_tasks.lock().await.drain().collect();
        self.join_stopping(tasks).await;
        Ok(())
    }

    /// Wait for stopping nodes, each one `nodeCloseTimeout` at most (upstream `stopNode`).
    async fn join_stopping(&self, tasks: Vec<(ElementId, (CancellationToken, tokio::task::JoinHandle<()>))>) {
        let timeout = std::time::Duration::from_millis(self.inner.args.node_close_timeout);
        let waits = tasks.into_iter().map(|(id, (_, handle))| async move {
            if tokio::time::timeout(timeout, handle).await.is_err()
                && let Some(node) = self.inner.nodes.get(&id).map(|n| n.value().clone())
            {
                node.publish_node_log("ERROR", "Error stopping node: Close timed out".to_owned());
            }
        });
        futures_util::future::join_all(waits).await;
    }

    /// Stop the listed nodes only (upstream `Flow#stop(stopList)`), at the same time.
    pub(crate) async fn stop_node_list(&self, ids: &[ElementId]) {
        let tasks: Vec<_> = {
            let mut node_tasks = self.inner.node_tasks.lock().await;
            ids.iter().filter_map(|id| node_tasks.remove(id).map(|task| (*id, task))).collect()
        };
        for (_, (token, _)) in tasks.iter() {
            token.cancel();
        }
        self.join_stopping(tasks).await;
    }

    pub(crate) fn new(
        engine: &Engine,
        flow_config: RedFlowConfig,
        reg: &RegistryHandle,
        options: Option<&config::Config>,
        skip_failed: bool,
    ) -> crate::Result<Flow> {
        let flow_kind = FlowKind::from_str(flow_config.type_name.as_str())?;

        let subflow_instance = flow_config.subflow_node_id.and_then(|x| engine.find_flow_node_by_id(&x));

        let mut envs_builder = RedEnvStoreBuilder::default();
        envs_builder = match flow_kind {
            FlowKind::GlobalFlow => envs_builder.with_parent(&engine.get_envs()),
            FlowKind::Subflow => {
                if let Some(ref instance) = subflow_instance {
                    envs_builder.with_parent(instance.envs())
                } else {
                    log::warn!("Cannot found the instance node of the subflow: id='{}'", flow_config.id);
                    envs_builder.with_parent(&engine.get_envs())
                }
            }
        };
        if let Some(env_json) = flow_config.rest.get("env") {
            let mut env_json = env_json.clone();
            resolve_cred_entries(&mut env_json, flow_config.rest.get("credentials"));
            envs_builder = envs_builder.load_json(&env_json);
        }
        if let Some(ref instance) = subflow_instance {
            // merge from subflow instance
            envs_builder = envs_builder.update_with(instance.envs());
        }

        envs_builder = match flow_kind {
            FlowKind::GlobalFlow => envs_builder.extends([
                ("NR_FLOW_ID".into(), flow_config.id.to_string().into()),
                ("NR_FLOW_NAME".into(), flow_config.label.clone().into()),
            ]),
            FlowKind::Subflow => {
                if subflow_instance.is_none() {
                    return Err(
                        PnexFlowError::BadFlowsJson("The ID of Sub-flow instance node is None".to_owned()).into()
                    );
                }
                let subflow_instance = subflow_instance.as_ref().unwrap().clone();
                envs_builder.extends([
                    ("NR_SUBFLOW_ID".into(), subflow_instance.id().to_string().into()),
                    ("NR_SUBFLOW_NAME".into(), subflow_instance.name().into()),
                    (
                        "NR_SUBFLOW_PATH".into(),
                        format!("{}/{}", subflow_instance.flow().unwrap().id(), subflow_instance.id()).into(),
                    ),
                ])
            }
        };
        let envs = envs_builder.build();

        // `$parent` in a subflow names the context of the flow that holds the subflow instance.
        let parent_context = subflow_instance.as_ref().and_then(|x| x.flow()).map(|f| f.context().clone());
        let context = engine.get_context_manager().new_context(parent_context.as_ref(), flow_config.id.to_string());
        let args = FlowSettings::load(options)?;

        let inner_flow = InnerFlow {
            id: flow_config.id,
            parent: subflow_instance.clone().map(|x| x.id()),
            engine: engine.downgrade(),
            label: flow_config.label.clone(),
            disabled: flow_config.disabled,
            ordering: flow_config.ordering,
            args: args.clone(),
            type_str: match flow_kind {
                FlowKind::GlobalFlow => "flow",
                FlowKind::Subflow => "subflow",
            },
            groups: DashMap::new(),
            nodes: DashMap::new(),
            config_nodes: Default::default(),
            config_nodes_to_start: Default::default(),
            complete_nodes_map: DashMap::new(),
            status_nodes: std::sync::RwLock::new(Vec::new()),
            catch_nodes: std::sync::RwLock::new(Vec::new()),
            _context: RwLock::new(Variant::empty_object()),
            node_tasks: Mutex::new(HashMap::new()),

            subflow_state: match flow_kind {
                FlowKind::Subflow => Some(SubflowState::new(engine, &flow_config, &args)?),
                FlowKind::GlobalFlow => None,
            },
            out_ports: flow_config.out_ports.clone(),
            envs,
            context,
            stop_token: CancellationToken::new(),
            // groups: HashMap::new(), //   flow_config.groups.iter().map(|g| Group::new_flow_group(config, flow))
        };
        let flow = Flow { inner: Arc::new(inner_flow) };

        flow.populate_groups(&flow_config)?;
        flow.populate_nodes(&flow_config, reg.as_ref(), engine, options, skip_failed)?;

        if let Some(subflow_state) = &flow.inner.subflow_state {
            subflow_state.populate_in_nodes(&flow, &flow_config)?;
        }

        Ok(flow)
    }

    /// Stop the listed nodes of the flow and forget them (the `stopList` of a partial deploy).
    pub(crate) async fn remove_nodes(&self, ids: &[ElementId]) -> Vec<Arc<dyn FlowNodeBehavior>> {
        let node_ids: Vec<ElementId> = ids.iter().filter(|id| self.inner.nodes.contains_key(id)).copied().collect();
        self.stop_node_list(&node_ids).await;
        if let Err(e) = self.stop_config_nodes(Some(ids)).await {
            log::error!("Failed to stop a config node: {e}");
        }
        if let Some(engine) = self.engine() {
            ids.iter().for_each(|id| engine.unregister_flow_config_node(id));
        }
        node_ids.iter().filter_map(|id| self.inner.nodes.remove(id).map(|(_, node)| node)).collect()
    }

    /// Upstream `Flow#update` then `Flow#start(diff)` of a partial deploy: keep the running nodes,
    /// build and start the nodes that the flow does not have, and rewire the kept nodes
    /// (`Node#updateWires`). The caller first removes the nodes of the `stopList`: `changed` holds
    /// its ids. A changed group is built again; the diff has put its nodes in the `stopList`.
    /// Returns the nodes it built, which the caller registers in the engine.
    pub(crate) async fn update(
        &self,
        flow_config: &RedFlowConfig,
        reg: &dyn Registry,
        engine: &Engine,
        settings: Option<&config::Config>,
        changed: &std::collections::HashSet<ElementId>,
    ) -> crate::Result<(Vec<Arc<dyn FlowNodeBehavior>>, Vec<Arc<dyn FlowNodeBehavior>>)> {
        // A kept node with another number of outputs cannot take the new wires: build it again.
        let rebuild: Vec<ElementId> = flow_config
            .nodes
            .iter()
            .filter(|cfg| self.inner.nodes.get(&cfg.id).is_some_and(|n| n.get_base().ports.len() != cfg.wires.len()))
            .map(|cfg| cfg.id)
            .collect();
        let mut removed = self.remove_nodes(&rebuild).await;
        // A node that the new flow does not have goes too.
        let gone: Vec<ElementId> = self
            .inner
            .nodes
            .iter()
            .map(|n| *n.key())
            .filter(|id| !flow_config.nodes.iter().any(|cfg| cfg.id == *id))
            .collect();
        removed.extend(self.remove_nodes(&gone).await);

        let kept: Vec<ElementId> = self.inner.nodes.iter().map(|n| *n.key()).collect();
        // Upstream builds all the groups again; a kept node holds its group, so keep the groups
        // that did not change and build the others.
        self.inner.groups.retain(|id, _| !changed.contains(id) && flow_config.groups.iter().any(|g| g.id == *id));
        self.populate_groups(flow_config)?;
        let new_nodes = self.populate_nodes(flow_config, reg, engine, settings, false)?;
        for cfg in flow_config.nodes.iter().filter(|cfg| kept.contains(&cfg.id)) {
            if let Some(node) = self.inner.nodes.get(&cfg.id).map(|x| x.value().clone()) {
                for (port, wires) in node.get_base().ports.iter().zip(self.compute_wires(cfg, engine, true)?) {
                    port.set_wires(wires);
                }
            }
        }
        Ok((new_nodes, removed))
    }

    /// Start nodes that a partial deploy added to a running flow.
    pub(crate) async fn start_new_nodes(&self, nodes: Vec<Arc<dyn FlowNodeBehavior>>) -> crate::Result<()> {
        self.start_config_nodes().await?;
        let token = self.inner.stop_token.clone();
        self.start_node_list(nodes, &token).await
    }

    /// Build the groups of the flow that it does not have, a parent group before its children.
    fn populate_groups(&self, flow_config: &RedFlowConfig) -> crate::Result<()> {
        let root_group_configs =
            flow_config.groups.iter().filter(|gc| gc.z == self.id() && !self.inner.groups.contains_key(&gc.id));
        for gc in root_group_configs {
            let group = match &gc.g {
                // Subgroup
                Some(parent_id) => Group::new_subgroup(
                    gc,
                    &self.inner.groups.get(parent_id).map(|x| x.value().clone()).ok_or(
                        PnexFlowError::InvalidOperation(format!("cannot found parent group id `{parent_id}`")),
                    )?,
                )?,

                // Root group
                None => Group::new_flow_group(gc, self)?,
            };
            self.inner.groups.insert(group.id(), group);
        }
        Ok(())
    }

    /// With `skip_failed`, a node that cannot be built is logged and left out, and the wires to it are ignored.
    fn populate_nodes(
        &self,
        flow_config: &RedFlowConfig,
        reg: &dyn Registry,
        engine: &Engine,
        settings: Option<&config::Config>,
        skip_failed: bool,
    ) -> crate::Result<Vec<Arc<dyn FlowNodeBehavior>>> {
        self.populate_config_nodes(flow_config, reg, engine, settings, skip_failed)?;
        let mut new_nodes = Vec::new();
        let is_config = |n: &RedFlowNodeConfig| {
            reg.get(&n.type_name).is_some_and(|meta| matches!(meta.factory, NodeFactory::Global(_)))
        };
        // Adding nodes: a partial deploy keeps the nodes that the flow has.
        for node_config in flow_config.nodes.iter().filter(|n| !self.inner.nodes.contains_key(&n.id) && !is_config(n)) {
            let meta_node = if let Some(meta_node) = reg.get(&node_config.type_name) {
                meta_node
            } else if node_config.type_name.starts_with("subflow:") {
                reg.get("subflow").expect("The `subflow` node must be existed")
            } else {
                log::warn!(
                    "Unknown flow node type: (type='{}', id='{}', name='{}')",
                    node_config.type_name,
                    node_config.id,
                    node_config.name
                );
                reg.get("unknown").expect("The `unknown` node must be existed")
            };

            let node = match meta_node.factory {
                NodeFactory::Flow(factory) => {
                    let node_state = self.new_flow_node_state(meta_node, node_config, engine).map_err(|e| {
                        log::error!("Failed to create flow node(id='{}'): {:?}", node_config.id, e);
                        e
                    })?;

                    let node_config = &self.map_env_var_properties(node_config);
                    match factory(self, node_state, node_config, settings) {
                        Ok(node) => {
                            log::debug!("------ The node {node} has been built.");
                            node
                        }
                        Err(err) => {
                            log::error!("Failed to build node from {node_config}: {err}");
                            log::debug!(
                                "Node JSON:\n{}",
                                serde_json::to_string_pretty(&node_config.rest).expect("invalid JSON")
                            );
                            if skip_failed {
                                continue;
                            }
                            return Err(err);
                        }
                    }
                }
                NodeFactory::Global(_) => {
                    return Err(PnexFlowError::NotSupported(format!(
                        "Must be a flow node: Node(id={0}, type='{1}')",
                        flow_config.id, flow_config.type_name
                    ))
                    .into());
                }
            };

            let arc_node: Arc<dyn FlowNodeBehavior> = Arc::from(node);
            arc_node.on_loaded();
            self.inner.nodes.insert(node_config.id, arc_node.clone());

            log::debug!("------ {arc_node} has been loaded!");
            new_nodes.push(arc_node);
        }
        // All the nodes exist now: give each new node its complete wires.
        for node in new_nodes.iter() {
            if let Some(cfg) = flow_config.nodes.iter().find(|cfg| cfg.id == node.id()) {
                for (port, wires) in node.get_base().ports.iter().zip(self.compute_wires(cfg, engine, !skip_failed)?) {
                    port.set_wires(wires);
                }
            }
        }

        self.register_internal_nodes(flow_config)?;
        Ok(new_nodes)
    }

    /// Build the config nodes of the flow before its other nodes, a config node after the config
    /// nodes that it refers to (upstream `Flow#start`). A disabled config node is not built.
    fn populate_config_nodes(
        &self,
        flow_config: &RedFlowConfig,
        reg: &dyn Registry,
        engine: &Engine,
        settings: Option<&config::Config>,
        skip_failed: bool,
    ) -> crate::Result<()> {
        let configs: Vec<(&RedFlowNodeConfig, GlobalNodeFactoryFn)> = flow_config
            .nodes
            .iter()
            .filter(|n| !n.disabled)
            .filter_map(|n| match reg.get(&n.type_name)?.factory {
                NodeFactory::Global(factory) => Some((n, factory)),
                NodeFactory::Flow(_) => None,
            })
            .sorted_by_key(|(n, _)| n.source_index)
            .collect();
        let mut config_ids: Vec<&str> = configs.iter().map(|(n, _)| n.red_id.as_str()).collect();
        let mut pending: std::collections::VecDeque<_> = configs
            .iter()
            .filter(|(n, _)| engine.find_global_node_by_id(&n.id).is_none())
            .map(|(n, factory)| (*n, *factory))
            .collect();
        let mut attempts: HashMap<ElementId, usize> = HashMap::new();
        while let Some((node_config, factory)) = pending.pop_front() {
            let waits_for_config = node_config.rest.as_object().is_some_and(|props| {
                props.iter().filter(|(k, _)| !matches!(k.as_str(), "id" | "wires" | "_users")).any(|(_, v)| {
                    v.as_str().is_some_and(|id| {
                        config_ids.contains(&id)
                            && id != node_config.red_id
                            && crate::runtime::model::json::deser::parse_red_id_str(id)
                                .is_some_and(|id| engine.find_global_node_by_id(&id).is_none())
                    })
                })
            });
            if waits_for_config {
                let attempt = attempts.entry(node_config.id).or_default();
                *attempt += 1;
                if *attempt == 100 {
                    return Err(PnexFlowError::InvalidOperation(format!(
                        "Circular config node dependency detected: {}",
                        node_config.red_id
                    ))
                    .into());
                }
                pending.push_back((node_config, factory));
                continue;
            }
            let mapped = self.map_env_var_properties(node_config);
            let global_config = RedGlobalNodeConfig {
                id: mapped.id,
                type_name: mapped.type_name,
                name: mapped.name,
                active: None,
                disabled: mapped.disabled,
                ordering: mapped.ordering,
                rest: mapped.rest,
            };
            let node: Arc<dyn GlobalNodeBehavior> = match factory(engine, &global_config, settings) {
                Ok(node) => Arc::from(node),
                Err(e) if skip_failed => {
                    log::error!("Failed to build config node(id='{}'): {e}", node_config.red_id);
                    // The config nodes that refer to it wait no more.
                    config_ids.retain(|id| *id != node_config.red_id);
                    continue;
                }
                Err(e) => return Err(e),
            };
            engine.register_flow_config_node(node.clone());
            self.inner.config_nodes.lock().expect("config nodes lock").push(node.clone());
            self.inner.config_nodes_to_start.lock().expect("config nodes lock").push(node);
        }
        Ok(())
    }

    /// The ids of the config nodes of the flow.
    pub(crate) fn config_node_ids(&self) -> Vec<ElementId> {
        self.inner.config_nodes.lock().expect("config nodes lock").iter().map(|n| n.id()).collect()
    }

    async fn start_config_nodes(&self) -> crate::Result<()> {
        let to_start = std::mem::take(&mut *self.inner.config_nodes_to_start.lock().expect("config nodes lock"));
        for node in to_start {
            node.start(self.inner.stop_token.child_token()).await?;
        }
        Ok(())
    }

    /// Stop config nodes, in the order of their creation.
    async fn stop_config_nodes(&self, ids: Option<&[ElementId]>) -> crate::Result<()> {
        let stopping: Vec<_> = {
            let mut configs = self.inner.config_nodes.lock().expect("config nodes lock");
            let (stopping, kept) = configs
                .drain(..)
                .partition(|n: &Arc<dyn GlobalNodeBehavior>| ids.is_none_or(|ids| ids.contains(&n.id())));
            *configs = kept;
            stopping
        };
        let mut result = Ok(());
        for node in stopping {
            result = result.and(node.stop().await);
        }
        result
    }

    /// Register the `catch`, `status` and `complete` nodes of the flow (upstream `Flow#start`).
    fn register_internal_nodes(&self, flow_config: &RedFlowConfig) -> crate::Result<()> {
        self.inner.catch_nodes.write().expect("`catch_nodes` write lock").clear();
        self.inner.status_nodes.write().expect("`status_nodes` write lock").clear();
        self.inner.complete_nodes_map.clear();
        for node_config in flow_config.nodes.iter() {
            if let Some(node) = self.inner.nodes.get(&node_config.id).map(|x| x.value().clone()) {
                self.register_internal_node(node, node_config)?;
            }
        }

        // Sort the `catch` nodes
        {
            let mut catch_nodes = self.inner.catch_nodes.write().expect("`catch_nodes` write lock");
            catch_nodes.sort_by(|a, b| {
                let a = a.as_any().downcast_ref::<CatchNode>().unwrap();
                let b = b.as_any().downcast_ref::<CatchNode>().unwrap();
                // Upstream `Flow#start`: the scoped catch nodes come first.
                if a.scope.as_bool() && !b.scope.as_bool() {
                    Ordering::Less
                } else if !a.scope.as_bool() && b.scope.as_bool() {
                    Ordering::Greater
                } else if a.scope.as_bool() && b.scope.as_bool() {
                    Ordering::Equal
                } else if a.uncaught && !b.uncaught {
                    Ordering::Greater
                } else if !a.uncaught && b.uncaught {
                    Ordering::Less
                } else {
                    Ordering::Equal
                }
            });
        }

        // Sort the `status` nodes
        {
            let mut status_nodes = self.inner.status_nodes.write().expect("`status_nodes` write lock");
            status_nodes.sort_by(|a, b| {
                let a = a.as_any().downcast_ref::<StatusNode>().unwrap();
                let b = b.as_any().downcast_ref::<StatusNode>().unwrap();
                if a.scope.as_bool() && !b.scope.as_bool() {
                    Ordering::Greater
                } else if !a.scope.as_bool() && b.scope.as_bool() {
                    Ordering::Less
                } else {
                    Ordering::Equal
                }
            });
        }

        Ok(())
    }

    fn register_internal_node(
        &self,
        node: Arc<dyn FlowNodeBehavior>,
        node_config: &RedFlowNodeConfig,
    ) -> crate::Result<()> {
        match node.get_base().type_str {
            "complete" => self.register_complete_node(node, node_config)?,
            "status" => {
                let mut status_nodes = self.inner.status_nodes.write().expect("`status_nodes` write lock");
                status_nodes.push(node.clone());
            }
            "catch" => {
                let mut catch_nodes = self.inner.catch_nodes.write().expect("`catch_nodes` write lock");
                catch_nodes.push(node.clone());
            }
            // ignore normal nodes
            &_ => {}
        }
        Ok(())
    }

    fn register_complete_node(
        &self,
        node: Arc<dyn FlowNodeBehavior>,
        node_config: &RedFlowNodeConfig,
    ) -> crate::Result<()> {
        if let Some(scope) = node_config.rest.get("scope").and_then(|x| x.as_array()) {
            for src_id in scope {
                if let Some(src_id) = crate::runtime::model::json::deser::parse_red_id_value(src_id) {
                    if let Some(ref mut complete_nodes) = self.inner.complete_nodes_map.get_mut(&src_id) {
                        if !complete_nodes.iter().any(|x| x.id() == node.id()) {
                            complete_nodes.push(node.clone());
                        } else {
                            return Err(PnexFlowError::InvalidOperation(format!(
                                "The connection of the {node} to the `complete` node already existed!"
                            ))
                            .into());
                        }
                    } else {
                        self.inner.complete_nodes_map.insert(src_id, Vec::from([node.clone()]));
                    }
                }
            }
            Ok(())
        } else {
            Err(PnexFlowError::BadFlowsJson(format!("CompleteNode has no 'scope' property: {node}")).into())
        }
    }

    pub fn is_subflow(&self) -> bool {
        self.inner.subflow_state.is_some()
    }

    pub fn get_all_flow_nodes(&self) -> Vec<Arc<dyn FlowNodeBehavior>> {
        self.inner.nodes.iter().map(|x| x.value().clone()).collect()
    }

    /// Upstream `Flow#getNode(id, cancelBubble)`: a node or a config node of the flow, else of the
    /// parent (the flow of a subflow instance, or all the flows and the global config nodes).
    pub fn get_node(&self, id: &ElementId, cancel_bubble: bool) -> Option<NodeRef> {
        if let Some(node) = self.get_node_by_id(id) {
            return Some(NodeRef::Flow(node));
        }
        let config = self.inner.config_nodes.lock().expect("config nodes lock").iter().find(|n| n.id() == *id).cloned();
        if let Some(config) = config {
            return Some(NodeRef::Config(config));
        }
        if cancel_bubble {
            return None;
        }
        if let Some((_, parent)) = self.subflow_instance_and_parent() {
            return parent.get_node(id, false);
        }
        let engine = self.engine()?;
        engine
            .find_flow_node_by_id(id)
            .map(NodeRef::Flow)
            .or_else(|| engine.find_global_node_by_id(id).map(NodeRef::Config))
    }

    pub fn get_node_by_id(&self, id: &ElementId) -> Option<Arc<dyn FlowNodeBehavior>> {
        self.inner.nodes.get(id).map(|x| x.value().clone())
    }

    pub fn get_node_by_name(&self, name: &str) -> crate::Result<Option<Arc<dyn FlowNodeBehavior>>> {
        let iter = self.inner.nodes.iter().filter(|val| val.name() == name);
        let nfound = iter.clone().count();
        if nfound == 1 {
            Ok(iter.clone().next().map(|x| x.clone()))
        } else if nfound == 0 {
            Ok(None)
        } else {
            Err(PnexFlowError::InvalidOperation(format!("There are multiple node with name '{name}'")).into())
        }
    }

    pub fn engine(&self) -> Option<Engine> {
        self.inner.engine.upgrade()
    }

    pub fn get_envs(&self) -> &RedEnvs {
        &self.inner.envs
    }

    /// The runtime settings (`runtime.flow`) this flow was built with.
    pub fn settings(&self) -> &FlowSettings {
        &self.inner.args
    }

    pub fn get_env(&self, key: &str) -> Option<Variant> {
        self.inner.envs.evalute_env(key)
    }

    /// Upstream `createNode` (`flows/util.js`, then `nodes/index.js` for the credentials): `${NAME}`
    /// settings in the configuration and the credentials, from the group of the node or this flow.
    fn map_env_var_properties(&self, node_config: &RedFlowNodeConfig) -> RedFlowNodeConfig {
        let mut config = node_config.clone();
        let group = node_config.g.as_ref().and_then(|gid| self.inner.groups.get(gid).map(|g| g.value().clone()));
        let path = format!("{}/{}", self.get_path(), node_config.id);
        let resolve = |name: &str| match name {
            "NR_NODE_ID" => Some(Variant::String(node_config.id.to_string())),
            "NR_NODE_NAME" => Some(Variant::String(node_config.name.clone())),
            "NR_NODE_PATH" => Some(Variant::String(path.clone())),
            _ => match &group {
                Some(group) => group.get_env(name),
                None => self.get_env(name),
            },
        };
        crate::runtime::eval::map_env_var_properties(&mut config.rest, &resolve);
        let mut name = serde_json::Value::String(config.name.clone());
        crate::runtime::eval::map_env_var_properties(&mut name, &resolve);
        config.name = match name {
            serde_json::Value::String(name) => name,
            other => other.to_string(),
        };
        config
    }

    pub async fn start(&self) -> crate::Result<()> {
        // let mut state = self.shared.state.write().await;

        if self.is_subflow() {
            log::info!("---- Starting Subflow (id={})...", self.id());
        } else {
            log::info!("---- Starting Flow (id={})...", self.id());
        }

        if let Some(subflow_state) = &self.inner.subflow_state {
            log::info!("------ Starting the forward tasks of the subflow...");
            subflow_state.start_tx_tasks(self.inner.stop_token.clone()).await?;
        }

        self.start_config_nodes().await?;
        self.start_nodes(self.inner.stop_token.clone()).await?;

        Ok(())
    }

    pub async fn stop(&self) -> crate::Result<()> {
        if self.is_subflow() {
            log::info!("---- Stopping Subflow (id={})...", self.id());
        } else {
            log::info!("---- Stopping Flow (id={})...", self.id());
        }

        self.inner.stop_token.cancel();

        // Wait all subflow senders to stop
        /*
        if let Some(ss) = &self.subflow_state {
            let mut ss = ss.write().unwrap();
            ss.stop_tx_tasks().await?;
        }
        */

        // Wait all nodes, then stop the config nodes last (upstream `Flow#stop`).
        {
            self.stop_nodes().await?;
            self.stop_config_nodes(None).await?;
        }
        log::info!("---- All node in flow/subflow(id='{}') has been stopped.", self.id());

        Ok(())
    }

    /// Whether a `complete` node listens to the node `emitter_id`.
    pub fn has_complete_nodes(&self, emitter_id: &ElementId) -> bool {
        self.inner.complete_nodes_map.contains_key(emitter_id)
    }

    pub async fn notify_node_uow_completed(&self, emitter_id: &ElementId, msg: MsgHandle, cancel: CancellationToken) {
        // The map guard ends here: it would block the deploys while a queue is full.
        let targets: Vec<PortWire> = match self.inner.complete_nodes_map.get(emitter_id) {
            Some(complete_nodes) => complete_nodes.iter().map(queue_of).collect(),
            None => return,
        };
        for target in targets {
            let to_send = msg.deep_clone(true).await;
            if let Err(err) = target.tx(to_send, cancel.child_token()).await {
                log::warn!("Failed to inject msg in notify_node_completed(): {err}");
            }
        }
    }

    pub async fn inject_msg(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        tokio::select! {
            result = self.inject_msg_internal(msg, cancel.clone()) => result,

            _ = cancel.cancelled() => {
                // The token was cancelled
                Err(PnexFlowError::TaskCancelled.into())
            }
        }
    }

    async fn inject_msg_internal(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        if let Some(subflow_state) = &self.inner.subflow_state {
            let in_nodes = subflow_state.in_nodes.read().expect("read in_nodes lock").clone();
            let mut msgs = msg.fan_copies(in_nodes.len() + subflow_state.passthrough.len()).await.into_iter();
            for (node, msg) in in_nodes.iter().zip(msgs.by_ref()) {
                node.inject_msg(msg, cancel.clone()).await?;
            }
            for (tx, msg) in subflow_state.passthrough.iter().zip(msgs) {
                PortWire { target: self.id(), msg_sender: tx.clone() }.tx(msg, cancel.clone()).await?;
            }
            Ok(())
        } else {
            Err(PnexFlowError::InvalidOperation("This is not a subflow!".into()).into())
        }
    }

    /// The wires of each output port of a node, from its `wires`, the output ports of the subflow
    /// and the status port of the subflow.
    /// With `strict` false, a target that is not built yet is left out: `populate_nodes` wires
    /// the nodes again once all of them exist, so a wire loop (A -> B -> A) works.
    fn compute_wires(
        &self,
        node_config: &RedFlowNodeConfig,
        engine: &Engine,
        strict: bool,
    ) -> crate::Result<Vec<Vec<PortWire>>> {
        let mut ports = Vec::new();
        for red_port in node_config.wires.iter() {
            let mut wires = Vec::new();
            for nid in red_port.node_ids.iter() {
                // First we find the node in this flow, next in the entire engine.
                let node_in_flow = self.inner.nodes.get(nid).map(|x| x.value().clone());
                let Some(node_entry) = node_in_flow.or_else(|| engine.find_flow_node_by_id(nid)) else {
                    if !strict {
                        continue;
                    }
                    return Err(PnexFlowError::InvalidOperation(format!(
                        "[flow:{}] Referenced node not found [this_node.id='{}' this_node.name='{}', referenced_node.id='{}']",
                        self.name(), node_config.id, node_config.name, nid
                    ))
                    .into());
                };
                wires.push(PortWire { target: *nid, msg_sender: node_entry.get_base().msg_tx.to_owned() });
            }
            ports.push(wires);
        }

        if let Some(subflow_state) = &self.inner.subflow_state {
            // Redirect the output wires of the nodes in the subflow to the output ports of the subflow.
            for (subflow_port_index, red_port) in self.inner.out_ports.iter().enumerate() {
                for red_wire in red_port.wires.iter().filter(|x| x.id == node_config.id) {
                    // Make sure the node has one port at least.
                    if ports.is_empty() {
                        ports.push(Vec::new());
                    }
                    let Some(node_port) = ports.get_mut(red_wire.port) else {
                        return Err(PnexFlowError::BadFlowsJson(format!(
                            "Invalid port '{}' for subflow: {:?}",
                            red_wire.port, subflow_state
                        ))
                        .into());
                    };
                    let tx_port =
                        subflow_state.tx_ports.read().expect("read subflow tx_ports lock")[subflow_port_index].clone();
                    node_port.push(PortWire { target: self.id(), msg_sender: tx_port.msg_tx.clone() });
                }
            }
            // Wire the nodes that feed the status output of the subflow.
            if let Some((status_config, status_port)) = subflow_state.status_port.as_ref() {
                for red_wire in status_config.wires.iter().filter(|x| x.id == node_config.id) {
                    while ports.len() <= red_wire.port {
                        ports.push(Vec::new());
                    }
                    ports[red_wire.port].push(PortWire { target: self.id(), msg_sender: status_port.msg_tx.clone() });
                }
            }
        }
        Ok(ports)
    }

    fn new_flow_node_state(
        &self,
        meta_node: &MetaNode,
        node_config: &RedFlowNodeConfig,
        engine: &Engine,
    ) -> crate::Result<BaseFlowNodeState> {
        let ports = self.compute_wires(node_config, engine, false)?.into_iter().map(Port::new).collect();
        let (tx_root, rx) = tokio::sync::mpsc::channel(self.inner.args.node_msg_queue_capacity);

        let group = match &node_config.g {
            Some(gid) => match self.inner.groups.get(gid) {
                Some(g) => Some(g.value().clone()),
                None => {
                    return Err(PnexFlowError::InvalidOperation(format!(
                        "Can not found the group id in groups: id='{gid}'"
                    ))
                    .into());
                }
            },
            None => None,
        };

        let mut envs_builder = RedEnvStoreBuilder::default();
        if !node_config.type_name.starts_with("subflow:") {
            envs_builder = envs_builder.node_scope();
        }
        if let Some(ref g) = group {
            envs_builder = envs_builder.with_parent(&g.get_envs());
        } else {
            envs_builder = envs_builder.with_parent(self.get_envs());
        }
        if let Some(env_json) = node_config.rest.get("env") {
            envs_builder = envs_builder.load_json(env_json);
        }
        let envs = envs_builder
            .extends([
                ("NR_NODE_ID".into(), Variant::String(node_config.id.to_string())),
                ("NR_NODE_NAME".into(), Variant::String(node_config.name.clone())),
                ("NR_NODE_PATH".into(), Variant::String(format!("{}/{}", self.get_path(), node_config.id))),
            ])
            .build();
        // Node-RED scopes a node context as `"<node id>:<flow id>"`, which is also what decides
        // where a persistent store files it (see `runtime::context::localfilesystem`).
        let context = engine.get_context_manager().new_context(None, format!("{}:{}", node_config.id, self.inner.id));

        Ok(BaseFlowNodeState {
            id: node_config.id,
            red_id: if node_config.red_id.is_empty() { node_config.id.to_string() } else { node_config.red_id.clone() },
            name: node_config.name.clone(),
            type_str: meta_node.type_,
            ordering: node_config.ordering,
            disabled: node_config.disabled,
            flow: self.downgrade(),
            msg_tx: tx_root,
            msg_rx: MsgReceiverHolder::new(rx),
            ports,
            group: group.map(|g| g.downgrade()),
            envs,
            context,
            on_received: MsgEventSender::new(1),
            on_completed: MsgEventSender::new(1),
            on_error: MsgEventSender::new(1),
            metrics: NodeMetrics::default(),
            #[cfg(feature = "executions")]
            executions: engine.executions().map(Arc::downgrade),
        })
    }

    pub async fn handle_status(
        &self,
        node: &dyn FlowNodeBehavior,
        status_obj: &StatusObject,
        reporting_node: Option<&dyn FlowNodeBehavior>,
        cancel: CancellationToken,
    ) -> crate::Result<()> {
        let status_nodes = self.inner.status_nodes.read().expect("`status_nodes` read lock").clone();
        let candidates = self.find_candidate_nodes::<StatusNode>(node, reporting_node, &status_nodes)?;
        let targets: Vec<PortWire> = candidates.iter().map(|(_, n)| queue_of(n)).collect();
        drop((candidates, status_nodes));

        for target in targets.iter() {
            // TODO FIXME
            let mut status_jv = serde_json::json!({ "status":  serde_json::to_value(status_obj)? });
            status_jv["status"]["source"] = serde_json::json!({
                    "id": node.id(),
                    "type": node.red_type(),
                    "name": node.name(),
            });
            let msg = MsgHandle::with_body(Variant::from(status_jv));
            target.tx(msg, cancel.clone()).await?;
        }
        // Upstream `Subflow#handleStatus`: a status no status node of the subflow takes goes to the
        // parent flow, with the subflow instance as the reporting node, unless the subflow has its
        // own status output.
        if targets.is_empty()
            && let Some((instance, parent)) = self.subflow_instance_and_parent()
            && (!self.has_status_output() || node.id() == instance.id())
        {
            Box::pin(parent.handle_status(node, status_obj, Some(instance.as_ref()), cancel)).await?;
        }
        Ok(())
    }

    /// The instance node of this subflow and the flow that holds it.
    fn subflow_instance_and_parent(&self) -> Option<(Arc<dyn FlowNodeBehavior>, Flow)> {
        let instance = self.inner.subflow_state.as_ref()?.instance_node.clone()?;
        let parent = instance.flow()?;
        Some((instance, parent))
    }

    fn has_status_output(&self) -> bool {
        self.inner.subflow_state.as_ref().is_some_and(|ss| ss.status_port.is_some())
    }

    pub async fn handle_error(
        &self,
        node: &dyn FlowNodeBehavior,
        log_message: &str,
        msg: Option<MsgHandle>,
        reporting_node: Option<&dyn FlowNodeBehavior>,
        cancel: CancellationToken,
    ) -> crate::Result<bool> {
        #[cfg(feature = "executions")]
        let token = executions::token(node.get_base(), msg.as_ref()).await;
        let handled = self.give_to_catch_nodes(node, log_message, msg, reporting_node, cancel).await;
        #[cfg(feature = "executions")]
        executions::failed(node.get_base(), token, log_message, matches!(handled, Ok(true)));
        handled
    }

    async fn give_to_catch_nodes(
        &self,
        node: &dyn FlowNodeBehavior,
        log_message: &str,
        msg: Option<MsgHandle>,
        reporting_node: Option<&dyn FlowNodeBehavior>,
        cancel: CancellationToken,
    ) -> crate::Result<bool> {
        // Upstream `Flow#handleError`: an error that the same node raises again on the message of
        // its own error counts up, and stops at the tenth catch.
        let mut count = 1;
        if let Some(msg) = &msg {
            let msg = msg.read().await;
            let source = msg.get("error").and_then(Variant::as_object).and_then(|e| e.get("source"));
            if let Some(source) = source.and_then(Variant::as_object)
                && source.get("id").and_then(Variant::as_str) == Some(node.id().to_string().as_str())
            {
                count = source.get("count").and_then(Variant::as_i64).unwrap_or(0) + 1;
                if count == 10 {
                    node.publish_node_log("WARN", "Message exceeded maximum number of catches".to_owned());
                    return Ok(false);
                }
            }
        }
        let catch_nodes = self.inner.catch_nodes.read().expect("`catch_nodes` read lock").clone();
        let mut candidates = self.find_candidate_nodes::<CatchNode>(node, reporting_node, &catch_nodes)?;
        // Upstream `Flow#handleError`: by distance, then the `uncaught` catch nodes last.
        candidates.sort_by_key(|(distance, n)| {
            (*distance, n.as_any().downcast_ref::<CatchNode>().is_some_and(|c| c.uncaught))
        });
        /*
        let mut candidates = SmallVec::<[(usize, Arc<dyn FlowNodeBehavior>); 8]>::new();
        {
            let catch_nodes = self.inner.catch_nodes.read().expect("`catch_nodes` read lock").clone();
            for catch_node_behavior in catch_nodes.iter() {
                let catch_node = catch_node_behavior.as_any().downcast_ref::<CatchNode>().expect("CatchNode");
                if catch_node.group().is_some()
                    && catch_node.scope == FlowNodeScope::SameGroup
                    && reporting_node.group().is_none()
                {
                    // Catch node inside a group, reporting node not in a group - skip it
                    return Ok(true);
                }

                if let FlowNodeScope::Nodes(ref scope) = catch_node.scope {
                    // Catch node has a scope set and it doesn't include the reporting node
                    if !scope.contains(&reporting_node.id()) {
                        return Ok(true);
                    }
                }
                let mut distance: usize = 0;
                let catch_node_group_id = catch_node.group().map(|x| x.id());
                if let Some(ref reporting_node_group_id) = reporting_node.group().map(|x| x.id()) {
                    // Reporting node inside a group. Calculate the distance between it and the catch node
                    let mut containing_group_id = Some(*reporting_node_group_id);
                    while containing_group_id.is_some() && containing_group_id != catch_node_group_id {
                        distance += 1;
                        let containing_group_parent = self
                            .inner
                            .groups
                            .get(&containing_group_id.unwrap())
                            .map(|x| x.value().get_parent().clone());
                        containing_group_id = if let Some(GroupParent::Group(g)) = containing_group_parent {
                            Some(g.upgrade().expect("Group").id())
                        } else {
                            None
                        };
                    }
                    if containing_group_id.is_none()
                        && catch_node.group().is_some()
                        && catch_node.scope == FlowNodeScope::SameGroup
                    {
                        // This catch node is in a group, but not in the same hierachy
                        // the reporting node is in
                        return Ok(true);
                    }
                }
                candidates.push((distance, catch_node_behavior.clone()))
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        */

        let targets: Vec<(bool, PortWire)> = candidates
            .iter()
            .map(|(_, n)| (n.as_any().downcast_ref::<CatchNode>().is_some_and(|c| c.uncaught), queue_of(n)))
            .collect();
        drop((candidates, catch_nodes));

        let mut handled = false;
        let mut handled_by_uncaught = false;
        for (uncaught, target) in targets {
            if uncaught && !handled_by_uncaught {
                if handled {
                    return Ok(true);
                }
                handled_by_uncaught = true;
            }
            let mut error_msg = if let Some(ref msg) = msg {
                let msg_lock = msg.read().await;
                msg_lock.clone()
            } else {
                Msg::default()
            };
            let mut source = serde_json::json!({
                "id": node.id(),
                "type": node.red_type(),
                "count": count,
            });
            // Node-RED leaves `name` out when the node has none.
            if !node.name().is_empty() {
                source["name"] = node.name().into();
            }
            let error_object = Variant::from(serde_json::json!({
                "message": log_message.to_string(),
                "source": source,
            }));
            // Upstream moves an existing `msg.error` to `msg._error`.
            if let Some(existing) = error_msg.get("error").cloned() {
                error_msg.set("_error".into(), existing);
            }
            error_msg.set("error".into(), error_object);
            let error_msg = MsgHandle::new(error_msg);
            target.tx(error_msg, cancel.clone()).await?;

            handled = true;
        }
        // Upstream `Subflow#handleError`: an error no catch node of the subflow takes goes to the
        // parent flow, with the subflow instance as the reporting node.
        if !handled && let Some((instance, parent)) = self.subflow_instance_and_parent() {
            handled =
                Box::pin(parent.give_to_catch_nodes(node, log_message, msg, Some(instance.as_ref()), cancel)).await?;
        }
        Ok(handled)
    }

    pub fn find_candidate_nodes<TScopedNode>(
        &self,
        node: &dyn FlowNodeBehavior,
        reporting_node: Option<&dyn FlowNodeBehavior>,
        scoped_nodes: &Vec<Arc<dyn FlowNodeBehavior>>,
    ) -> crate::Result<NodeCandidates>
    where
        TScopedNode: FlowNodeBehavior + ScopedNodeBehavior + 'static,
    {
        let reporting_node = if let Some(rn) = reporting_node { rn } else { node };
        let mut candidates = SmallVec::<[(usize, Arc<dyn FlowNodeBehavior>); 8]>::new();
        {
            for scoped_node_behavior in scoped_nodes.iter() {
                let scoped_node = scoped_node_behavior.as_any().downcast_ref::<TScopedNode>().expect("ScopedNode");
                if scoped_node.group().is_some()
                    && *scoped_node.get_scope() == FlowNodeScope::SameGroup
                    && reporting_node.group().is_none()
                {
                    // Scoped node inside a group, reporting node not in a group - skip it
                    continue;
                }

                if let FlowNodeScope::Nodes(scope) = scoped_node.get_scope() {
                    // Scoped node has a scope set and it doesn't include the reporting node
                    if !scope.contains(&reporting_node.id()) {
                        continue;
                    }
                }
                let mut distance: usize = 0;
                let scoped_node_group_id = scoped_node.group().map(|x| x.id());
                if let Some(ref reporting_node_group_id) = reporting_node.group().map(|x| x.id()) {
                    // Reporting node inside a group. Calculate the distance between it and the scoped node
                    let mut containing_group_id = Some(*reporting_node_group_id);
                    while containing_group_id.is_some() && containing_group_id != scoped_node_group_id {
                        distance += 1;
                        let containing_group_parent = self
                            .inner
                            .groups
                            .get(&containing_group_id.unwrap())
                            .map(|x| x.value().get_parent().clone());
                        containing_group_id = if let Some(GroupParent::Group(g)) = containing_group_parent {
                            Some(g.upgrade().expect("Group").id())
                        } else {
                            None
                        };
                    }
                    if containing_group_id.is_none()
                        && scoped_node.group().is_some()
                        && *scoped_node.get_scope() == FlowNodeScope::SameGroup
                    {
                        // This scoped node is in a group, but not in the same hierachy
                        // the reporting node is in
                        continue;
                    }
                }
                candidates.push((distance, scoped_node_behavior.clone()))
            }
        }
        candidates.sort_by_key(|a| a.0);
        Ok(candidates)
    }
}
