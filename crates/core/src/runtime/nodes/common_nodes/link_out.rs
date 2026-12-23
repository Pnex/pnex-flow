use std::sync::Arc;

use common_nodes::link_call::{LinkCallNode, link_in_queue};
use serde::Deserialize;

use crate::runtime::flow::Flow;
use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
enum LinkOutMode {
    #[default]
    // `mode` is absent on flows saved by older versions and the editor writes `"link"`; Node-RED
    // only special-cases `"return"`, so an empty string has to load as a normal link out.
    #[serde(rename = "link", alias = "")]
    Link = 0,

    #[serde(rename = "return")]
    Return = 1,
}

#[derive(Deserialize, Debug)]
struct LinkOutNodeConfig {
    #[serde(default)]
    mode: LinkOutMode,

    #[serde(default, deserialize_with = "crate::runtime::model::json::deser::deser_red_id_vec")]
    links: Vec<ElementId>,
}

#[derive(Debug)]
#[flow_node("link out", red_name = "link")]
struct LinkOutNode {
    base: BaseFlowNodeState,
    mode: LinkOutMode,
    links: Vec<ElementId>,
}

impl LinkOutNode {
    fn build(
        flow: &Flow,
        state: BaseFlowNodeState,
        _config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let link_out_config = LinkOutNodeConfig::deserialize(&_config.rest)?;
        let engine = flow.engine().expect("The engine must be created!");

        if link_out_config.mode == LinkOutMode::Link {
            for link_in_id in link_out_config.links.iter() {
                if flow.get_node_by_id(link_in_id).is_none() && engine.find_flow_node_by_id(link_in_id).is_none() {
                    log::error!("LinkOutNode: Cannot found the required `link in` node(id={link_in_id})!");
                    return Err(
                        PnexFlowError::BadFlowsJson("Cannot found the required `link in` node".to_owned()).into()
                    );
                }
            }
        }

        let node = LinkOutNode { base: state, mode: link_out_config.mode, links: link_out_config.links };
        Ok(Box::new(node))
    }

    async fn uow(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        match self.mode {
            LinkOutMode::Link => {
                let msgs = msg.fan_copies(self.links.len()).await;
                for (link_in_id, cloned_msg) in self.links.iter().zip(msgs) {
                    link_in_queue(self, link_in_id)?.tx(cloned_msg, cancel.clone()).await?;
                }
            }
            LinkOutMode::Return => {
                let flow = self.get_base().flow.upgrade().expect("The flow cannot be released!");
                let engine = flow.engine().expect("The engine cannot be released");
                let stack_top = {
                    let mut msg_guard = msg.write().await;
                    msg_guard.pop_link_source()
                };
                if let Some(ref source_link) = stack_top {
                    if let Some(target_node) = engine.find_flow_node_by_id(&source_link.link_call_node_id) {
                        if let Some(link_call_node) = target_node.as_any().downcast_ref::<LinkCallNode>() {
                            link_call_node
                                .return_msg(msg.clone(), source_link.id, self.id(), flow.id(), cancel.clone())
                                .await?;
                        } else {
                            #[cfg(feature = "js")]
                            if let Some(function) = target_node
                                .as_any()
                                .downcast_ref::<crate::runtime::nodes::function_nodes::function::FunctionNode>(
                            ) {
                                function.return_link_msg(source_link.id, msg.clone());
                                return Ok(());
                            }
                            if target_node.link_return(source_link.id, &msg) {
                                return Ok(());
                            }
                            return Err(PnexFlowError::InvalidOperation(format!(
                                "The node(id='{}') is not a `link call` node!",
                                source_link.link_call_node_id
                            ))
                            .into());
                        }
                    } else {
                        return Err(PnexFlowError::InvalidOperation(format!(
                            "Cannot found the `link call` node by id='{}'",
                            source_link.link_call_node_id
                        ))
                        .into());
                    }
                } else {
                    return Err(PnexFlowError::InvalidOperation(format!(
                        "The `link call stack` is empty for msg: {msg:?}"
                    ))
                    .into());
                }
            }
        }

        Ok(())
    }
}

#[async_trait]
impl FlowNodeBehavior for LinkOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        while !stop_token.is_cancelled() {
            let cancel = stop_token.clone();
            with_uow(self.as_ref(), stop_token.clone(), |node, msg| node.uow(msg, cancel.clone())).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::engine::{DeploymentType, Engine};
    use serde_json::json;
    use std::time::Duration;

    /// A `link out` that waits on the full queue of its `link in` goes on when a deploy replaces that node.
    #[tokio::test]
    async fn a_link_out_goes_on_when_its_full_link_in_is_redeployed() {
        let flows = |name: &str| {
            json!([
                { "id": "100", "type": "tab" },
                { "id": "1", "z": "100", "type": "link out", "links": ["2"] },
                { "id": "2", "z": "100", "type": "link in", "name": name, "wires": [["3"]] },
                { "id": "3", "z": "100", "type": "test-once" }
            ])
        };
        let elcfg = config::Config::builder().set_override("runtime.flow.node_msg_queue_capacity", 1i64).unwrap();
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = Engine::with_json(&registry, flows("a"), Some(elcfg.build().unwrap())).unwrap();
        engine.start().await.unwrap();
        // The `link in` takes nothing more: the first message fills its queue, the second one waits.
        engine.get_flow(&"100".parse().unwrap()).unwrap().stop_node_list(&["2".parse().unwrap()]).await;
        let inject = |payload: &str| {
            Vec::<(ElementId, Msg)>::deserialize(json!([["1", { "payload": payload }]])).unwrap().remove(0)
        };
        for _ in 0..2 {
            let (id, msg) = inject("old");
            engine.inject_msg(&id, MsgHandle::new(msg), CancellationToken::new()).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;

        engine.deploy_flows(flows("b"), &registry, None, DeploymentType::Nodes).await.unwrap();
        let msgs = engine.inject_and_collect(1, Duration::from_secs(5), vec![inject("new")]).await.unwrap();
        assert_eq!(msgs[0]["payload"], "new".into());
        engine.stop().await.unwrap();
    }
}
