//! `ai agent`: a loop of model requests and tool calls, with limits.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use pnex_flow_core::Result;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::common::*;
use crate::mcp::McpServerNode;
use crate::memory::Memory;
use crate::model::Model;
use crate::protocol::*;
use crate::tool::{Source, Tool, ToolNode};

/// The most tool calls of one answer of the model.
const MAX_CALLS: usize = 16;
/// The longest result of a tool that the model reads, in characters.
const MAX_RESULT: usize = 100_000;

#[flow_node("ai agent", red_name = "ai", module = "pnex-flow-nodes-ai")]
struct AgentNode {
    base: BaseFlowNodeState,
    model: Model,
    prompt: Typed,
    system: Typed,
    session: Typed,
    /// The property has the name `links`: the runtime then gives it the new ids in a subflow.
    tools: Vec<ElementId>,
    server: Option<Arc<dyn GlobalNodeBehavior>>,
    max_steps: u64,
    max_tokens: u64,
    max_time: Duration,
    max_turns: usize,
    /// The tool calls that wait for a `link out` node.
    waiting: Mutex<HashMap<ElementId, oneshot::Sender<MsgHandle>>>,
}

/// What one message did, for `msg.ai`.
#[derive(Default)]
struct Report {
    usage: Usage,
    steps: u64,
    tools: Vec<String>,
}

fn tool_ids(rest: &Value) -> Result<Vec<ElementId>> {
    let ids = match rest.get("links") {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(ids)) => ids.iter().map(|id| id.as_str()?.parse().ok()).collect(),
        Some(_) => None,
    };
    ids.ok_or_else(|| invalid("links is not a list of nodes"))
}

impl AgentNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let server = match text(rest, "server").as_str() {
            "" => None,
            _ => Some(config_node::<McpServerNode>(flow, rest, "server")?),
        };
        Ok(Box::new(Self {
            base,
            model: Model::parse(flow, rest)?,
            prompt: Typed::parse(rest, "prompt", ("payload", RedPropertyType::Msg))?,
            system: Typed::parse(rest, "system", ("", RedPropertyType::Str))?,
            session: Typed::parse(rest, "session", ("", RedPropertyType::Msg))?,
            tools: tool_ids(rest)?,
            server,
            max_steps: number(rest, "maxSteps")?.unwrap_or(10),
            max_tokens: number(rest, "maxTokens")?.unwrap_or(100_000),
            max_time: Duration::from_secs(number(rest, "maxTime")?.unwrap_or(300)),
            max_turns: number(rest, "maxTurns")?.unwrap_or(10) as usize,
            waiting: Mutex::default(),
        }))
    }

    /// The `ai tool` nodes. A deploy can replace them, so the agent finds them for each message.
    fn flow_tools(&self) -> Result<Vec<Tool>> {
        let engine = self.engine().ok_or_else(|| invalid("the engine stopped"))?;
        let mut tools = Vec::with_capacity(self.tools.len());
        for id in &self.tools {
            let node = engine.find_flow_node_by_id(id).ok_or_else(|| invalid(format!("the tool '{id}' is missing")))?;
            let tool = node.as_any().downcast_ref::<ToolNode>();
            tools.push(
                tool.ok_or_else(|| invalid(format!("the node '{id}' is not an `ai tool` node")))?.tool(node.clone()),
            );
        }
        unique(&tools)?;
        Ok(tools)
    }

    async fn all_tools(&self) -> Result<Vec<Tool>> {
        let mut tools = self.flow_tools()?;
        if let Some(server) = &self.server {
            // shortcut: one `tools/list` for each message, keep the list when this costs too much time
            tools.extend(McpServerNode::tools(server).await?);
        }
        unique(&tools)?;
        Ok(tools)
    }

    async fn think(&self, msg: &MsgHandle, report: &mut Report, stop: &CancellationToken) -> Result<String> {
        let prompt = self.prompt.read_text(self, msg).await?;
        let system = if self.system.is_set() { self.system.read_text(self, msg).await? } else { String::new() };
        let context = &self.base.context;
        let mut memory = match self.session.is_set() {
            true => Some((self.session.read_text(self, msg).await?, Memory::load(context).await?)),
            false => None,
        };
        let tools = self.all_tools().await?;
        let protocol = self.model.protocol;
        let mut messages = memory.as_ref().map(|(key, memory)| memory.messages(key)).unwrap_or_default();
        messages.push(protocol.user(&prompt, &[]));
        loop {
            report.steps += 1;
            let reply = self.model.complete(&system, &messages, &tools, None, &mut report.usage).await?;
            if reply.calls.is_empty() {
                let answer = reply.texts.concat();
                // A provider refuses a history with an empty message.
                if let Some((key, memory)) = &mut memory
                    && !answer.trim().is_empty()
                {
                    memory.add(key, prompt, answer.clone(), self.max_turns);
                    memory.save(context).await?;
                }
                return Ok(answer);
            }
            // Check the limits before the tools: a tool must not work for an agent that stops.
            if report.usage.total() >= self.max_tokens {
                return Err(invalid(format!("the agent stopped: limit of {} tokens", self.max_tokens)));
            }
            if report.steps >= self.max_steps {
                return Err(invalid(format!("the agent stopped: limit of {} steps", self.max_steps)));
            }
            report.tools.extend(reply.calls.iter().take(MAX_CALLS).map(|call| cut(&call.name, 128).to_owned()));
            let results = join_all(reply.calls.into_iter().enumerate().map(|(index, call)| {
                let tools = &tools;
                async move {
                    let result = match index < MAX_CALLS {
                        true => self.call(tools, &call, msg, stop).await,
                        false => Err(format!("not done: the limit is {MAX_CALLS} calls in one answer")),
                    };
                    (call.id, result.map(shorten).map_err(shorten))
                }
            }))
            .await;
            messages.push(reply.message);
            messages.extend(protocol.results(&results));
        }
    }

    /// The result of one tool call, or the error that the model reads.
    async fn call(
        &self,
        tools: &[Tool],
        call: &Call,
        msg: &MsgHandle,
        stop: &CancellationToken,
    ) -> Result<String, String> {
        let tool = tools.iter().find(|tool| tool.name == call.name).ok_or("there is no tool with this name")?;
        let input = call.input.as_ref().map_err(String::clone)?;
        tool.schema.check(input).map_err(|error| format!("the input does not match the schema: {error}"))?;
        match &tool.source {
            Source::Mcp(tool) => tool.call(input).await.map_err(|error| error.to_string()),
            Source::Flow { node, timeout } => {
                let mut msg = msg.read().await.clone();
                msg.remove("error");
                msg.set("payload".to_owned(), Variant::from(input));
                msg.set("tool".to_owned(), Variant::from(json!({"name": tool.name, "agent": self.id().to_string()})));
                self.call_flow(node, *timeout, msg, stop).await
            }
        }
    }

    async fn call_flow(
        &self,
        node: &Arc<dyn FlowNodeBehavior>,
        timeout: Duration,
        mut msg: Msg,
        stop: &CancellationToken,
    ) -> Result<String, String> {
        let entry = ElementId::new();
        let (sender, receiver) = oneshot::channel();
        self.waiting.lock().expect("waiting lock").insert(entry, sender);
        // The entry goes away also when a limit or a stop drops this call.
        let _guard = Waiting { agent: self, entry };
        msg.link_call_stack = None;
        msg.push_link_source(LinkCallStackEntry { id: entry, link_call_node_id: self.id() });
        let answer = async {
            node.inject_msg(MsgHandle::new(msg), stop.clone()).await.map_err(|error| error.to_string())?;
            receiver.await.map_err(|_| "the tool stopped".to_owned())
        };
        let msg = tokio::time::timeout(timeout, answer)
            .await
            .map_err(|_| format!("no result in {} s. It is not known if the tool did its work", timeout.as_secs()))??;
        let msg = msg.read().await;
        // The flow of the tool can send its error here with a `catch` node.
        if let Some(error) = msg.get("error").and_then(Variant::as_object) {
            return Err(error.get("message").and_then(Variant::as_str).unwrap_or("the tool failed").to_owned());
        }
        let text = msg.get("payload").map(as_text).transpose().map_err(|error| error.to_string())?;
        Ok(text.flatten().unwrap_or_else(|| "null".to_owned()))
    }

    async fn handle(&self, msg: MsgHandle, stop: &CancellationToken) -> Result<()> {
        let mut report = Report::default();
        let result = tokio::time::timeout(self.max_time, self.think(&msg, &mut report, stop))
            .await
            .unwrap_or_else(|_| Err(invalid(format!("the agent stopped: limit of {} s", self.max_time.as_secs()))));
        let ai = json!({"model": self.model.model, "usage": report.usage.json(), "steps": report.steps,
            "tools": report.tools});
        match result {
            Ok(answer) => send_answer(self, &msg, Variant::String(answer), ai, stop).await,
            Err(error) => {
                // The `catch` node sees the cost, and the tools that did their work.
                msg.write().await.set("ai".to_owned(), Variant::from(ai));
                Err(error)
            }
        }
    }
}

fn unique(tools: &[Tool]) -> Result<()> {
    let mut names = HashSet::new();
    match tools.iter().find(|tool| !names.insert(&tool.name)) {
        Some(tool) => Err(invalid(format!("two tools have the name '{}'", tool.name))),
        None => Ok(()),
    }
}

fn shorten(text: String) -> String {
    let short = cut(&text, MAX_RESULT);
    if short.len() == text.len() { text } else { format!("{short}\n[cut: the limit is {MAX_RESULT} characters]") }
}

struct Waiting<'a> {
    agent: &'a AgentNode,
    entry: ElementId,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.agent.waiting.lock().expect("waiting lock").remove(&self.entry);
    }
}

#[async_trait]
impl FlowNodeBehavior for AgentNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        // All the nodes are there now: tell a missing tool at the deploy, not at the first message.
        if let Err(error) = self.flow_tools() {
            self.report_error_text(error.to_string(), stop.clone()).await;
        }
        work_forever(self.as_ref(), &stop, |msg| self.handle(msg, &stop)).await;
    }

    fn link_return(&self, entry: ElementId, msg: &MsgHandle) -> bool {
        let sender = self.waiting.lock().expect("waiting lock").remove(&entry);
        if !sender.is_some_and(|sender| sender.send(msg.clone()).is_ok()) {
            log::warn!("[{}:{}] a tool gave a result that the agent does not wait for", self.type_str(), self.name());
        }
        true
    }
}
