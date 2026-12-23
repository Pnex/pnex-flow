use super::*;

impl Engine {
    pub async fn start(&self) -> crate::Result<()> {
        crate::runtime::red_log::info("Starting flows");
        let mut shutdown_lock = self.inner.shutdown.try_write()?;
        if !(*shutdown_lock) {
            return Err(PnexFlowError::invalid_operation("already started."));
        }
        // Upstream `flows.start` creates the flows again: a stopped node never runs again.
        if self.inner.flows_stale.load(std::sync::atomic::Ordering::Acquire) {
            let json = self.inner.deployed_json.lock().expect("deployed json lock").clone();
            if let Some(json) = json {
                let registry = self.inner.registry.clone();
                self.build_flows(json, &registry, self.inner.elcfg.as_ref(), true).await?;
            }
        }

        // Upstream `flows.start`: with node types that the runtime does not have, no flow starts.
        // PNeX Flow registers its node types at build time (D5), so the wait never ends.
        let missing = self.missing_types();
        if self.inner.args.missing_types == MissingTypesMode::Placeholder {
            for node_type in missing.iter() {
                crate::runtime::red_log::warn(
                    format!("Missing type {node_type}: its nodes run as the unknown node").as_str(),
                );
            }
        } else if !missing.is_empty() {
            crate::runtime::red_log::info("Waiting for missing types to be registered:");
            for node_type in missing.iter() {
                // Upstream `nodes.flows.missing-type-provided`: a type that moved out of the core.
                match crate::runtime::registry::deprecated::get(node_type) {
                    Some(info) => crate::runtime::red_log::info(format!(
                        " - {node_type} (provided by npm module {})",
                        info["module"].as_str().unwrap_or_default()
                    )),
                    None => crate::runtime::red_log::info(format!(" - {node_type}").as_str()),
                }
            }
            self.publish_event(EngineEvent::Custom {
                event_type: "runtime-state".to_owned(),
                data: serde_json::json!({
                    "state": "stop", "error": "missing-types", "type": "warning",
                    "text": "notification.warnings.missing-types", "types": missing,
                }),
            });
            return Ok(());
        }

        self.inner.request_sessions.reopen();
        #[cfg(feature = "executions")]
        if let Some(recorder) = self.executions() {
            recorder.started();
        }
        let stop_token = {
            let mut token = self.inner.stop_token.write().await;
            *token = CancellationToken::new();
            token.clone()
        };
        self.publish_event(EngineEvent::EngineStarted);
        self.inner.context_manager.open_all().await?;

        for node in self.inner.global_nodes.iter().map(|entry| entry.value().clone()).collect::<Vec<_>>() {
            if !node.get_base().disabled {
                node.clone().start(stop_token.child_token()).await?;
            }
        }

        for flow in self.inner.flows.iter().map(|entry| entry.value().clone()).collect::<Vec<_>>() {
            flow.start().await?;
        }

        *shutdown_lock = false;
        crate::runtime::red_log::info("Started flows");
        Ok(())
    }

    pub async fn stop(&self) -> crate::Result<()> {
        let mut shutdown_lock = self.inner.shutdown.try_write()?;
        if *shutdown_lock {
            // Upstream `flows.stop`: nothing to do when the flows are not started.
            return Ok(());
        }
        crate::runtime::red_log::info("Stopping flows");

        #[cfg(feature = "executions")]
        if let Some(recorder) = self.executions() {
            recorder.stop_begins();
        }
        self.inner.stop_token.read().await.cancel();
        self.inner.request_sessions.close_all();
        // Upstream logs the close errors. The nodes are cancelled: an early return would leave an engine
        // that does not run and does not start again.
        let log_error = |result: crate::Result<()>| {
            if let Err(e) = result {
                crate::runtime::red_log::error(format!("Error stopping node: {e:#}"));
            }
        };
        for flow in self.inner.flows.iter().map(|entry| entry.value().clone()).collect::<Vec<_>>() {
            log_error(flow.stop().await);
        }
        for node in self.inner.global_nodes.iter().map(|entry| entry.value().clone()).collect::<Vec<_>>() {
            if !node.get_base().disabled {
                log_error(node.stop().await);
            }
        }
        if let Err(e) = self.inner.context_manager.close_all().await {
            crate::runtime::red_log::error(format!("Error closing context: {e:#}"));
        }

        #[cfg(feature = "executions")]
        if let Some(recorder) = self.executions() {
            recorder.stopped().await;
        }

        *shutdown_lock = true;
        self.inner.flows_stale.store(true, std::sync::atomic::Ordering::Release);
        self.publish_event(EngineEvent::EngineStopped);
        crate::runtime::red_log::info("Stopped flows");
        Ok(())
    }

    pub async fn restart(&self) -> crate::Result<()> {
        log::info!("-- Restarting engine...");
        self.publish_event(EngineEvent::EngineRestartStarted);
        self.stop().await?;
        self.start().await?;
        self.publish_event(EngineEvent::EngineRestartCompleted);
        log::info!("-- Engine restarted successfully.");
        Ok(())
    }
}
