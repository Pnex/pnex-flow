use std::collections::HashSet;

use super::*;
use crate::runtime::flows_util::{self, ConfigDiff};

/// The `Node-RED-Deployment-Type` of a deploy (upstream `flows.setFlows(config, type)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeploymentType {
    /// Stop all the flows, then start the new configuration.
    #[default]
    Full,
    /// Restart the flows that changed, with all their nodes.
    Flows,
    /// Restart the nodes that changed only.
    Nodes,
}

impl std::str::FromStr for DeploymentType {
    type Err = PnexFlowError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "full" => Ok(Self::Full),
            "flows" => Ok(Self::Flows),
            "nodes" => Ok(Self::Nodes),
            other => Err(PnexFlowError::InvalidOperation(format!("unknown deployment type `{other}`"))),
        }
    }
}

fn ids(list: &[String]) -> impl Iterator<Item = ElementId> + '_ {
    list.iter().filter_map(|id| id.parse().ok())
}

impl Engine {
    /// The parsed configuration of the running flows (upstream `activeFlowConfig`), without credentials.
    pub(super) fn set_active_config(&self, json: &serde_json::Value, reg: &RegistryHandle) -> serde_json::Value {
        let mut parsed =
            flows_util::parse_config(json.as_array().map(Vec::as_slice).unwrap_or_default(), &|t| reg.get(t).is_some());
        *self.inner.deployed_json.lock().expect("deployed json lock") = Some(json.clone());
        let old = self.inner.active_config.lock().expect("active config lock").take();
        // Credentials take part in the diff, never in the next one (upstream `setFlows`).
        if let Some(all) = parsed.get_mut("allNodes").and_then(serde_json::Value::as_object_mut) {
            for node in all.values_mut().filter_map(serde_json::Value::as_object_mut) {
                node.remove("credentials");
            }
        }
        *self.inner.active_config.lock().expect("active config lock") = Some(parsed);
        old.unwrap_or(serde_json::Value::Null)
    }

    pub async fn redeploy_flows(
        &self,
        json: serde_json::Value,
        reg: &RegistryHandle,
        elcfg: Option<&config::Config>,
    ) -> crate::Result<()> {
        self.deploy_flows(json, reg, elcfg, DeploymentType::Full).await
    }

    /// Deploy a new configuration (upstream `flows.setFlows`). A `nodes` or `flows` deploy keeps
    /// running what did not change; it is a full deploy when the engine is stopped or the
    /// `global-config` node changed.
    pub async fn deploy_flows(
        &self,
        json: serde_json::Value,
        reg: &RegistryHandle,
        elcfg: Option<&config::Config>,
        deployment_type: DeploymentType,
    ) -> crate::Result<()> {
        flows_util::validate_config(json.as_array().map(Vec::as_slice).unwrap_or_default())?;
        let mut json = json;
        reg.expand_subflow_modules(&mut json);
        let new_config =
            flows_util::parse_config(json.as_array().map(Vec::as_slice).unwrap_or_default(), &|t| reg.get(t).is_some());
        let previous = self.inner.deployed_json.lock().expect("deployed json lock").clone();
        let was_running = self.is_running();
        let old_config = self.set_active_config(&json, reg);
        let diff = flows_util::diff_configs(Some(&old_config).filter(|c| !c.is_null()), &new_config);
        let partial = deployment_type != DeploymentType::Full
            && !old_config.is_null()
            && self.blocking_missing_types().is_empty()
            && !diff.global_config_changed
            && self.is_running();
        let result = if partial {
            #[cfg(feature = "executions")]
            let _stopping = crate::runtime::executions::Recorder::stop_window(self.executions());
            self.redeploy_partial(json, reg, elcfg, deployment_type, &diff).await
        } else {
            self.redeploy_full(json, reg, elcfg, true, false).await
        };
        // A deploy that fails puts back the flows that ran before it, so that the runtime never
        // stays empty (the caller then keeps the flows file of these flows).
        if let (Err(error), Some(previous)) = (&result, previous) {
            crate::runtime::red_log::warn(format!("Deploy failed, the previous flows are restored: {error}").as_str());
            self.set_active_config(&previous, reg);
            if let Err(e) = Box::pin(self.redeploy_full(previous, reg, elcfg, was_running, true)).await {
                crate::runtime::red_log::error(format!("The previous flows cannot be restored: {e}").as_str());
            }
        }
        result
    }

    /// Load a new configuration in a stopped engine, without starting it.
    pub async fn replace_flows(&self, json: serde_json::Value, reg: &RegistryHandle) -> crate::Result<()> {
        self.load_stopped(json, reg, false).await
    }

    /// [`Engine::replace_flows`]. With `skip_failed`, for the saved flows at the start of the runtime, a node
    /// that cannot be built is logged and left out.
    pub(crate) async fn load_stopped(
        &self,
        json: serde_json::Value,
        reg: &RegistryHandle,
        skip_failed: bool,
    ) -> crate::Result<()> {
        if self.is_running() {
            return Err(PnexFlowError::invalid_operation("the flows run: deploy them"));
        }
        flows_util::validate_config(json.as_array().map(Vec::as_slice).unwrap_or_default())?;
        let mut json = json;
        reg.expand_subflow_modules(&mut json);
        self.set_active_config(&json, reg);
        self.redeploy_full(json, reg, None, false, skip_failed).await
    }

    /// Replace the credentials with the content of a credentials file (upstream `credentials.load`).
    pub fn load_credentials(&self, stored: serde_json::Value) -> crate::Result<()> {
        let mut credentials = self.inner.credentials.lock().expect("credentials lock");
        credentials
            .load(stored)
            .map_err(|e| crate::runtime::flows_module::FlowsError { code: e.code(), message: e.to_string() }.into())
    }

    /// Load the credentials of the storage with the key of the active project (upstream
    /// `credentials.load` when Projects is enabled): `None` without a project.
    pub fn load_project_credentials(
        &self,
        stored: serde_json::Value,
        project_key: Option<Option<String>>,
    ) -> crate::Result<()> {
        let mut credentials = self.inner.credentials.lock().expect("credentials lock");
        credentials.set_project_key(project_key);
        credentials
            .load(stored)
            .map_err(|e| crate::runtime::flows_module::FlowsError { code: e.code(), message: e.to_string() }.into())
    }

    /// Upstream `credentials.setKey`: encrypt the credentials with a new key, `None` for none.
    pub fn set_credential_key(&self, key: Option<&str>) {
        self.inner.credentials.lock().expect("credentials lock").set_key(key);
    }

    /// Upstream `credentials.clear`.
    pub fn clear_credentials(&self) {
        self.inner.credentials.lock().expect("credentials lock").clear();
    }

    /// Upstream `credentials.export`: the credentials as the file keeps them.
    pub fn export_credentials(&self) -> crate::Result<serde_json::Value> {
        let mut credentials = self.inner.credentials.lock().expect("credentials lock");
        credentials.export().map_err(|e| PnexFlowError::InvalidOperation(e.to_string()).into())
    }

    async fn redeploy_full(
        &self,
        json: serde_json::Value,
        reg: &RegistryHandle,
        elcfg: Option<&config::Config>,
        start: bool,
        skip_failed: bool,
    ) -> crate::Result<()> {
        log::info!("-- Redeploying flows...");

        let elcfg = elcfg.or(self.inner.elcfg.as_ref());
        self.publish_event(EngineEvent::FlowDeploymentStarted);

        if self.is_running() {
            // Node-RED closes a node that the new flows do not have with `removed = true`.
            // shortcut: the nodes inside a subflow instance have ids that the JSON does not hold, so they count as
            // removed on each redeploy. Compare by instance when a node needs the exact flag.
            let kept: HashSet<ElementId> = json
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|node| node.get("id")?.as_str()?.parse().ok())
                .collect();
            let removed = self
                .inner
                .all_flow_nodes
                .iter()
                .map(|n| *n.key())
                .chain(self.inner.global_nodes.iter().map(|n| *n.key()))
                .chain(self.inner.flow_config_nodes.iter().map(|n| *n.key()))
                .filter(|id| !kept.contains(id))
                .collect();
            *self.inner.removed_nodes.lock().expect("removed nodes lock") = removed;
            let stopped = self.stop().await;
            self.inner.removed_nodes.lock().expect("removed nodes lock").clear();
            stopped?;
        }
        self.build_flows(json, reg, elcfg, skip_failed).await?;
        self.clean_context().await?;
        if start {
            self.start().await?;
        }
        self.publish_event(EngineEvent::FlowDeploymentCompleted);
        log::info!("-- Flows redeployed successfully.");
        Ok(())
    }

    /// Forget the nodes and build new ones from the flows JSON.
    pub(super) async fn build_flows(
        &self,
        json: serde_json::Value,
        reg: &RegistryHandle,
        elcfg: Option<&config::Config>,
        skip_failed: bool,
    ) -> crate::Result<()> {
        // A loaded but never-started engine also owns configuration sessions.
        self.inner.request_sessions.close_all();

        self.inner.flows.clear();
        self.inner.all_flow_nodes.clear();
        self.inner.global_nodes.clear();
        self.inner.flow_config_nodes.clear();
        self.publish_event(EngineEvent::DebugChannelReinitialized);

        let json_values = self.load_deployed_json(json, reg).await?;
        self.inner.request_sessions.reopen();
        self.load_global_nodes(json_values.global_nodes, reg.clone(), elcfg, skip_failed)?;
        self.load_flows(json_values.flows, reg, elcfg, skip_failed)?;
        self.inner.flows_stale.store(false, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// Apply the credentials, keep the revision and parse the flows.
    async fn load_deployed_json(
        &self,
        mut json: serde_json::Value,
        reg: &RegistryHandle,
    ) -> crate::Result<json::ResolvedFlows> {
        let stripped = self.inner.credentials.lock().expect("credentials lock").apply_to_flows(&mut json);
        let json_values =
            json::deser::load_flows_json_value_with(json, &|t| Self::is_flow_node_type(reg, t)).map_err(|e| {
                log::error!("Failed to load NodeRED JSON value: {e}");
                e
            })?;
        *self.inner.flows_hash.write().await = Self::calculate_flows_hash(&stripped);
        Ok(json_values)
    }

    async fn clean_context(&self) -> crate::Result<()> {
        let mut active_nodes: Vec<ElementId> = self.inner.flows.iter().map(|f| *f.key()).collect();
        active_nodes.extend(self.inner.all_flow_nodes.iter().map(|n| *n.key()));
        active_nodes.extend(self.inner.global_nodes.iter().map(|n| *n.key()));
        active_nodes.extend(self.inner.flow_config_nodes.iter().map(|n| *n.key()));
        self.inner.context_manager.clean_all(&active_nodes).await
    }

    /// Stop a flow, the subflows that its nodes hold, and forget them all. The subflows go first:
    /// a node in a subflow finds its path through the instance node.
    async fn drop_flow_tree(&self, flow: Flow) -> crate::Result<()> {
        let nodes = flow.get_all_flow_nodes();
        self.drop_subflows_of(nodes.iter().map(|n| n.id()).collect()).await?;
        let config_ids = flow.config_node_ids();
        flow.stop().await?;
        config_ids.iter().for_each(|id| self.unregister_flow_config_node(id));
        self.inner.flows.remove(&flow.id());
        for node in nodes.iter() {
            self.inner.all_flow_nodes.remove(&node.id());
        }
        Ok(())
    }

    /// Stop and forget the subflows of the listed subflow instance nodes.
    async fn drop_subflows_of(&self, instances: HashSet<ElementId>) -> crate::Result<()> {
        let subflows: Vec<Flow> = self
            .inner
            .flows
            .iter()
            .filter(|f| f.value().parent_element().is_some_and(|p| instances.contains(&p)))
            .map(|f| f.value().clone())
            .collect();
        for subflow in subflows {
            Box::pin(self.drop_flow_tree(subflow)).await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn redeploy_partial(
        &self,
        json: serde_json::Value,
        reg: &RegistryHandle,
        elcfg: Option<&config::Config>,
        deployment_type: DeploymentType,
        diff: &ConfigDiff,
    ) -> crate::Result<()> {
        let kind = if deployment_type == DeploymentType::Nodes { "nodes" } else { "flows" };
        crate::runtime::red_log::info(format!("Stopping modified {kind}").as_str());
        let elcfg = elcfg.or(self.inner.elcfg.as_ref());
        self.publish_event(EngineEvent::FlowDeploymentStarted);

        let mut stop_list: HashSet<ElementId> = ids(&diff.changed).chain(ids(&diff.removed)).collect();
        if deployment_type == DeploymentType::Flows {
            stop_list.extend(ids(&diff.linked).chain(ids(&diff.rewired)));
        }
        let flow_state_changed: HashSet<ElementId> =
            ids(&diff.flow_changed).chain(ids(&diff.added)).chain(ids(&diff.removed)).collect();
        *self.inner.removed_nodes.lock().expect("removed nodes lock") = ids(&diff.removed).collect();
        let tabs: Vec<Flow> =
            self.inner.flows.iter().filter(|f| !f.value().is_subflow()).map(|f| f.value().clone()).collect();
        let mut stopped = Ok(());
        for tab in tabs {
            if flow_state_changed.contains(&tab.id()) {
                stopped = stopped.and(self.drop_flow_tree(tab).await);
            } else {
                let to_stop: Vec<ElementId> = tab
                    .get_all_flow_nodes()
                    .iter()
                    .map(|n| n.id())
                    .chain(tab.config_node_ids())
                    .filter(|id| stop_list.contains(id))
                    .collect();
                let removed = tab.remove_nodes(&to_stop).await;
                stopped = stopped.and(self.forget_nodes(&removed).await);
            }
        }
        let global_ids: Vec<ElementId> =
            self.inner.global_nodes.iter().map(|n| *n.key()).filter(|id| stop_list.contains(id)).collect();
        for id in global_ids {
            if let Some((_, node)) = self.inner.global_nodes.remove(&id)
                && !node.get_base().disabled
            {
                stopped = stopped.and(node.stop().await);
            }
        }
        self.inner.removed_nodes.lock().expect("removed nodes lock").clear();
        stopped?;
        crate::runtime::red_log::info(format!("Stopped modified {kind}").as_str());

        let json_values = self.load_deployed_json(json, reg).await?;
        crate::runtime::red_log::info("Updated flows");
        crate::runtime::red_log::info(format!("Starting modified {kind}").as_str());

        let new_globals: Vec<RedGlobalNodeConfig> =
            json_values.global_nodes.into_iter().filter(|cfg| !self.inner.global_nodes.contains_key(&cfg.id)).collect();
        let new_global_ids: Vec<ElementId> = new_globals.iter().map(|cfg| cfg.id).collect();
        self.load_global_nodes(new_globals, reg.clone(), elcfg, false)?;

        let mut updated = Vec::new();
        let mut created = Vec::new();
        for flow_config in json_values.flows.into_iter() {
            if let Some(instance) = flow_config.subflow_node_id {
                // The subflow of a kept instance keeps running. An instance that does not exist yet
                // is nested in a kept subflow.
                let kept = self.inner.flows.iter().any(|f| f.value().parent_element() == Some(instance));
                if kept || self.find_flow_node_by_id(&instance).is_none() {
                    continue;
                }
            }
            match self.get_flow(&flow_config.id) {
                Some(flow) => {
                    let (new_nodes, removed) = flow.update(&flow_config, reg.as_ref(), self, elcfg, &stop_list).await?;
                    self.forget_nodes(&removed).await?;
                    for node in new_nodes.iter() {
                        self.inner.all_flow_nodes.insert(node.id(), node.clone());
                    }
                    updated.push((flow, new_nodes));
                }
                None => {
                    let flow = Flow::new(self, flow_config, reg, elcfg, false)?;
                    for node in flow.get_all_flow_nodes() {
                        self.inner.all_flow_nodes.insert(node.id(), node);
                    }
                    self.inner.flows.insert(flow.id(), flow.clone());
                    created.push(flow);
                }
            }
        }

        let stop_token = self.inner.stop_token.read().await.clone();
        for id in new_global_ids {
            if let Some(node) = self.inner.global_nodes.get(&id).map(|n| n.value().clone())
                && !node.get_base().disabled
            {
                node.start(stop_token.child_token()).await?;
            }
        }
        for (flow, new_nodes) in updated {
            flow.start_new_nodes(new_nodes).await?;
        }
        for flow in created {
            flow.start().await?;
        }
        self.clean_context().await?;
        crate::runtime::red_log::info(format!("Started modified {kind}").as_str());
        self.publish_event(EngineEvent::FlowDeploymentCompleted);
        Ok(())
    }

    /// Forget nodes that a flow stopped, and the subflows that they held.
    async fn forget_nodes(&self, nodes: &[Arc<dyn FlowNodeBehavior>]) -> crate::Result<()> {
        self.drop_subflows_of(nodes.iter().map(|n| n.id()).collect()).await?;
        for node in nodes {
            self.inner.all_flow_nodes.remove(&node.id());
        }
        Ok(())
    }
}
