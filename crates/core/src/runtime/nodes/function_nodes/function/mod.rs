use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rquickjs::context::EvalOptions;
use serde::Deserialize;

mod js {
    pub use rquickjs::prelude::*;
    pub use rquickjs::*;
}
use js::CatchResultExt;
use js::FromJs;
use js::IntoJs;

use crate::runtime::flow::Flow;
use crate::runtime::model::variant::js_support::is_binary;
use crate::runtime::nodes::*;
use crate::runtime::usage;
use pnex_flow_macro::*;

mod context_class;
mod env_class;
mod host_globals;
mod node_class;
mod pnex_flow_class;

const OUTPUT_MSGS_CAP: usize = 4;

// The runtime is shared by every org (SEC-67): a user script must never block
// it or eat its memory. Same limits as the backend's test/check sandbox.
const JS_MEMORY_LIMIT: usize = 128 * 1024 * 1024;
const JS_STACK_LIMIT: usize = 1024 * 1024;
/// Wall-clock budget of one call (init, one message, finalize); the interrupt
/// handler aborts the script once it is spent.
const JS_CALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// Deadline of the running call, in ms since `base` (0 = no call running).
struct CallDeadline {
    base: std::time::Instant,
    at_ms: std::sync::atomic::AtomicU64,
}

impl CallDeadline {
    fn new() -> Arc<Self> {
        Arc::new(Self { base: std::time::Instant::now(), at_ms: std::sync::atomic::AtomicU64::new(0) })
    }
    fn arm(&self) {
        let at = (self.base.elapsed() + JS_CALL_BUDGET).as_millis() as u64;
        self.at_ms.store(at.max(1), std::sync::atomic::Ordering::Relaxed);
    }
    fn disarm(&self) {
        self.at_ms.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    fn expired(&self) -> bool {
        let at = self.at_ms.load(std::sync::atomic::Ordering::Relaxed);
        at != 0 && self.base.elapsed().as_millis() as u64 >= at
    }
    /// Gives the budget to each turn of the timers and promises: the wait between two of them
    /// does not count, a callback that never returns does.
    async fn each_turn<F: Future>(&self, jobs: F) -> F::Output {
        tokio::pin!(jobs);
        std::future::poll_fn(|cx| {
            self.arm();
            let turn = jobs.as_mut().poll(cx);
            self.disarm();
            turn
        })
        .await
    }
}

type OutputMsgs = smallvec::SmallVec<[(usize, Msg); OUTPUT_MSGS_CAP]>;

#[derive(Deserialize, Debug)]
struct FunctionNodeConfig {
    #[serde(default)]
    initialize: Option<String>,

    #[serde(default)]
    func: Option<String>,

    #[serde(default)]
    finalize: Option<String>,

    #[serde(default, rename = "outputs")]
    output_count: usize,

    /// Node-RED's per-node script execution limit, in seconds. `None` or 0 means "no limit".
    /// The editor writes the value through a typed input, so it arrives as a string (`"0.010"`) as
    /// often as a number.
    #[serde(default, deserialize_with = "deser_optional_f64")]
    timeout: Option<f64>,

    /// External npm modules. The sandbox has no module loader: PNeX Flow runs as upstream
    /// with `functionExternalModules: false`.
    #[serde(default)]
    libs: Vec<serde_json::Value>,
}

/// Accept a number, a numeric string or nothing at all (`""` is "no timeout").
fn deser_optional_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumberOrString {
        Number(f64),
        String(String),
    }

    match Option::<NumberOrString>::deserialize(deserializer)? {
        None => Ok(None),
        Some(NumberOrString::Number(value)) => Ok(Some(value)),
        Some(NumberOrString::String(text)) if text.trim().is_empty() => Ok(None),
        Some(NumberOrString::String(text)) => text
            .trim()
            .parse::<f64>()
            .map(Some)
            .map_err(|_| serde::de::Error::custom(format!("invalid function timeout: '{text}'"))),
    }
}

#[derive(Debug)]
#[flow_node("function", red_name = "function")]
pub(crate) struct FunctionNode {
    base: BaseFlowNodeState,

    link_events: std::sync::Mutex<std::collections::HashMap<ElementId, tokio::sync::oneshot::Sender<MsgHandle>>>,
    link_event_id: AtomicU64,
    output_count: usize,
    user_script: Vec<u8>,

    /// The configured script timeout in milliseconds, when the flow set one.
    script_timeout_ms: Option<u64>,

    /// The wall-clock deadline a running script is interrupted at, in milliseconds since the Unix
    /// epoch; `u64::MAX` while no script is running (or when no timeout is configured). The QuickJS
    /// interrupt handler reads it on every interpreter step, so a runaway `while(1){}` cannot take
    /// the runtime's thread down with it.
    script_deadline_ms: Arc<AtomicU64>,

    /// The script calls `node.done()`: Node-RED then completes a message only on that call.
    explicit_done: bool,

    /// The script contains the word `done`.
    names_done: bool,

    /// `runtime.flow.function_thread`.
    own_thread: bool,
    /// Upstream `node.clearStatus`: the script set a status, so the node clears it on close.
    status_set: AtomicBool,
    /// Ends when the last `node.send()` is done: the next send waits for it, to keep the order.
    last_send: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

/// Node-RED `10-function.js`: a script that calls `node.done()` completes its messages itself.
/// shortcut: comments are removed by a simple scan, not by a JavaScript parser (upstream uses acorn).
fn calls_node_done(script: &str) -> bool {
    let mut code = String::with_capacity(script.len());
    let mut rest = script;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("//") {
            rest = after.find('\n').map_or("", |i| &after[i..]);
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.find("*/").map_or("", |i| &after[i + 2..]);
        } else {
            let c = rest.chars().next().unwrap_or_default();
            code.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    regex::Regex::new(r"node\.done\s*\(\s*\)").is_ok_and(|re| re.is_match(&code))
}

/// JavaScript truthiness, for `done(err)`.
fn js_truthy(value: &js::Value<'_>) -> bool {
    if let Some(b) = value.as_bool() {
        b
    } else if let Some(n) = value.as_number() {
        n != 0.0 && !n.is_nan()
    } else if let Some(s) = value.as_string() {
        s.to_string().is_ok_and(|s| !s.is_empty())
    } else {
        !(value.is_null() || value.is_undefined())
    }
}

/// Bytes the QuickJS runtime of `ctx` has allocated.
fn js_heap_bytes(ctx: &js::Ctx<'_>) -> u64 {
    let mut stats = std::mem::MaybeUninit::<js::qjs::JSMemoryUsage>::zeroed();
    // SAFETY: `ctx` is a live context; the call only fills `stats`.
    let stats = unsafe {
        js::qjs::JS_ComputeMemoryUsage(js::qjs::JS_GetRuntime(ctx.as_raw().as_ptr()), stats.as_mut_ptr());
        stats.assume_init()
    };
    stats.malloc_size.max(0) as u64
}

/// Milliseconds since the Unix epoch, saturating at 0 for the pre-1970 clock the tests cannot hit.
fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

const JS_PRELUDE_SCRIPT: &str = include_str!("./function.prelude.js");

impl FunctionNode {
    pub(crate) fn return_link_msg(&self, id: ElementId, msg: MsgHandle) {
        if let Some(sender) = self.link_events.lock().unwrap().remove(&id) {
            let _ = sender.send(msg);
        }
    }

    /// Node-RED renders a logged or thrown value as text: a string as-is, anything else through
    /// `JSON.stringify` (so `throw 99` logs `99` and `throw {a:1}` logs `{"a":1}`).
    fn js_value_text<'js>(value: &js::Value<'js>, ctx: &js::Ctx<'js>) -> String {
        if value.type_of() == js::Type::String {
            value.get::<String>().unwrap_or_default()
        } else {
            ctx.json_stringify(value.clone())
                .ok()
                .flatten()
                .and_then(|s| s.to_string().ok())
                .unwrap_or_else(|| format!("{value:?}"))
        }
    }

    /// Start the script timeout for the JS that is about to run.
    fn arm_script_timeout(&self) {
        let deadline = self.script_timeout_ms.map(|ms| now_ms() + ms).unwrap_or(u64::MAX);
        self.script_deadline_ms.store(deadline, Ordering::Relaxed);
    }

    /// Stop the script timeout; leaves the interrupt handler armed but never firing.
    fn disarm_script_timeout(&self) {
        self.script_deadline_ms.store(u64::MAX, Ordering::Relaxed);
    }

    /// Whether the script that just ran was stopped by its own timeout.
    fn script_timed_out(&self) -> bool {
        let deadline = self.script_deadline_ms.load(Ordering::Relaxed);
        deadline != u64::MAX && now_ms() >= deadline
    }

    /// The message Node-RED reports for a script that ran too long.
    fn script_timeout_message(&self) -> String {
        format!("Script execution timed out after {}ms", self.script_timeout_ms.unwrap_or_default())
    }
}

#[async_trait]
impl FlowNodeBehavior for FunctionNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        if !self.own_thread {
            return self.run_js(stop_token).await;
        }
        // The script runs on its own OS thread: a busy loop must never hold a
        // worker of the shared tokio runtime. `Handle::block_on` keeps timers,
        // I/O and `tokio::spawn` (context flush) on the main runtime.
        let handle = tokio::runtime::Handle::current();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let name = format!("js-{}", self.id());
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            handle.block_on(self.run_js(stop_token));
            let _ = done_tx.send(());
        });
        match spawned {
            Ok(_) => {
                let _ = done_rx.await;
            }
            Err(e) => log::error!("[function] failed to start the script thread: {e}"),
        }
    }
}

/// Fails `msg` with `text`: Node-RED `done(err)`, the error log when no catch node handles it.
async fn fail_one(node: &FunctionNode, msg: &MsgHandle, text: String, cancel: &CancellationToken) {
    node.get_base().metrics.error();
    node.hook_complete(msg, Some(&text), cancel.clone()).await;
    if let Some(flow) = node.flow() {
        match flow.handle_error(node, &text, Some(msg.clone()), None, cancel.clone()).await {
            Ok(true) => (),
            Ok(false) => node.publish_node_log("ERROR", text),
            Err(e) => log::error!("Failed to handle error: {e:?}"),
        }
    }
}

impl FunctionNode {
    async fn run_js(self: Arc<Self>, stop_token: CancellationToken) {
        // This is a workaround; ideally, all function nodes should share a runtime. However,
        // for some reason, if the runtime of rquickjs is used as a global variable,
        // the members of node and env will disappear upon the second load.
        let js_rt_this = self.clone();
        log::debug!("[function:{}] Initializing JavaScript AsyncRuntime...", js_rt_this.name());
        let js_rt = js::AsyncRuntime::new().unwrap();
        let resolver = js::loader::BuiltinResolver::default();
        let loaders = (js::loader::ScriptLoader::default(), js::loader::ModuleLoader::default());
        js_rt.set_loader(resolver, loaders).await;
        js_rt.set_memory_limit(JS_MEMORY_LIMIT).await;
        js_rt.set_max_stack_size(JS_STACK_LIMIT).await;

        // Two deadlines interrupt the interpreter: the node's own `timeout` option (fails the
        // message), and the runtime-wide call budget that no flow can opt out of (SEC-67).
        let deadline = CallDeadline::new();
        {
            let watched = deadline.clone();
            let script_deadline = self.script_deadline_ms.clone();
            js_rt
                .set_interrupt_handler(Some(Box::new(move || {
                    let at = script_deadline.load(Ordering::Relaxed);
                    watched.expired() || (at != u64::MAX && now_ms() >= at)
                })))
                .await;
        }

        // A promise job that throws cancels the closure of `async_with` (rquickjs 0.15). Each
        // phase has its own closure, so a failed job ends one message, never the node.
        if let Err(e) = js_rt.idle().await {
            log::warn!("[function:{}] {e}", self.name());
        }

        let js_ctx = js::AsyncContext::full(&js_rt).await.unwrap();
        let cloned_this = self.clone();
        let ready = js_ctx
            .async_with(async |ctx| {
                if let Err(e) = cloned_this.prepare_js_ctx(&ctx) {
                    log::error!(
                        "[function:{}] Fatal error! Failed to prepare JavaScript context: {:?}",
                        cloned_this.name(),
                        e
                    );
                    return false;
                }
                if let Err(e) = ctx.drain_jobs() {
                    log::error!("[function:{}] Fatal error! A job of the setup failed: {e}", cloned_this.name());
                    return false;
                }
                deadline.arm();
                let init = cloned_this.init_async(ctx.clone()).await;
                deadline.disarm();
                if let Err(e) = init {
                    log::error!(
                        "[function:{}] Fatal error! Failed to initialize JavaScript environment: {:?}",
                        cloned_this.name(),
                        e
                    );
                    return false;
                }
                true
            })
            .await;
        deadline.disarm();
        let ready = match ready {
            Ok(ready) => ready,
            Err(e) => {
                log::error!("[function:{}] Fatal error! A job of the setup failed: {e}", self.name());
                false
            }
        };
        if !ready {
            stop_token.cancel();
        }

        let mut last_mem_ms = 0u64;
        while ready && !stop_token.is_cancelled() {
            let this_node = cloned_this.clone();
            let cancel = stop_token.clone();
            // The timers and promises of the script run while the node waits for a message.
            let received = {
                let recv = recv_one(this_node.as_ref(), &cancel);
                tokio::pin!(recv);
                let mut driving = true;
                loop {
                    tokio::select! {
                        m = &mut recv => break m,
                        r = deadline.each_turn(js_rt.idle()), if driving => match r {
                            Ok(()) => driving = false,
                            Err(e) => this_node.publish_node_log("ERROR", e.to_string()),
                        },
                    }
                }
            };
            let msg = match received {
                Ok(msg) => msg,
                Err(err) => {
                    if !matches!(err.downcast_ref::<PnexFlowError>(), Some(PnexFlowError::TaskCancelled)) {
                        log::warn!("[function:{}] {err}", this_node.name());
                    }
                    continue;
                }
            };
            let delivery = msg.read().await.delivery().cloned();
            // Set once the message is completed or failed: a job failing after that fails no message.
            let finished = AtomicBool::new(false);
            let run = js_ctx
                .async_with(async |ctx| {
                    let sub_ctx = ctx.clone();
                    let msg_deadline = deadline.clone();
                    // `with_uow`, except that a script calling `node.done()` completes its message itself.
                    Delivery::scope(delivery.clone(), async {
                        #[cfg(feature = "metrics")]
                        let started = std::time::Instant::now();
                        let res = {
                            let msg_guard = msg.write().await;
                            msg_deadline.arm();
                            let cpu_start = if this_node.own_thread { usage::thread_cpu_ns() } else { 0 };
                            // This gonna eat the msg and produce a new one
                            let res = this_node.filter_msg(sub_ctx.clone(), msg_guard.clone(), msg.clone()).await;
                            msg_deadline.disarm();
                            if let Some(flow) = this_node.flow() {
                                // Without its own thread, the script is in a poll that `usage::measured` counts.
                                let cpu = if this_node.own_thread {
                                    usage::thread_cpu_ns().saturating_sub(cpu_start)
                                } else {
                                    0
                                };
                                usage::report_call(flow.id(), cpu);
                            }
                            res
                        };
                        let res = match res {
                            Ok(changed_msgs) if !changed_msgs.is_empty() => {
                                let envelopes = changed_msgs
                                    .into_iter()
                                    .map(|x| Envelope { port: x.0, msg: MsgHandle::new(x.1) })
                                    .collect::<SmallVec<[Envelope; 4]>>();
                                // The messages of `node.send()` go before the returned ones.
                                let last_send = this_node.last_send.lock().unwrap().take();
                                if let Some(last_send) = last_send {
                                    tokio::select! {
                                        _ = last_send => {}
                                        _ = cancel.cancelled() => {}
                                    }
                                }
                                (this_node.clone() as Arc<dyn FlowNodeBehavior>)
                                    .fan_out_many(envelopes, cancel.clone())
                                    .await
                            }
                            Ok(_) => Ok(()),
                            Err(e) => Err(e),
                        };
                        #[cfg(feature = "metrics")]
                        this_node.get_base().metrics.processing_time(started.elapsed());
                        match res {
                            Ok(()) if !this_node.explicit_done => {
                                complete_one(this_node.as_ref(), msg.clone(), &cancel).await
                            }
                            Ok(()) => {}
                            Err(err) => fail_one(this_node.as_ref(), &msg, err.to_string(), &cancel).await,
                        }
                        finished.store(true, Ordering::Relaxed);
                        this_node.post_receive(&msg, cancel.clone()).await;
                    })
                    .await;
                    // Promise jobs left by the message run under the same budget.
                    deadline.arm();
                    let drained = ctx.drain_jobs();
                    deadline.disarm();
                    if let Err(e) = drained {
                        this_node.publish_node_log("ERROR", e.to_string());
                    }
                    // The reading walks the whole heap: once per minute at most.
                    if now_ms().saturating_sub(last_mem_ms) >= 60_000 {
                        last_mem_ms = now_ms();
                        if let Some(flow) = this_node.flow() {
                            usage::report_mem(flow.id(), js_heap_bytes(&ctx));
                        }
                    }
                })
                .await;
            deadline.disarm();
            if let Err(e) = run {
                match finished.load(Ordering::Relaxed) {
                    true => this_node.publish_node_log("ERROR", e.to_string()),
                    false => {
                        Delivery::scope(delivery, fail_one(this_node.as_ref(), &msg, e.to_string(), &cancel)).await
                    }
                }
            }
        }

        if ready {
            let closed = js_ctx
                .async_with(async |ctx| {
                    // Node-RED `Node.close(removed)`: the `close` listeners of the script, then finalize.
                    let removed = cloned_this.engine().is_some_and(|engine| engine.is_node_removed(&cloned_this.id()));
                    // The flow reports a close past `nodeCloseTimeout` and stops waiting, as upstream; the
                    // close goes on. shortcut: it ends at twice the timeout so that a hung close cannot keep
                    // the task forever, Node-RED waits without end. Drop the bound if a user needs that.
                    let close_timeout = std::time::Duration::from_millis(
                        2 * cloned_this.flow().map(|f| f.settings().node_close_timeout).unwrap_or(15000),
                    );
                    deadline.arm();
                    if let Ok(close) = ctx.globals().get::<_, js::Function>("__pnex_flow_close")
                        && let Ok(closing) = close.call::<_, js::Promise>((removed,))
                    {
                        let _ = tokio::time::timeout(close_timeout, closing.into_future::<()>()).await;
                    }
                    deadline.disarm();
                    if cloned_this.status_set.load(Ordering::Relaxed) {
                        cloned_this.report_status(StatusObject::default(), CancellationToken::new()).await;
                    }

                    deadline.arm();
                    let finalized = cloned_this.finalize_async(ctx.clone()).await;
                    deadline.disarm();
                    if let Err(e) = finalized {
                        log::error!(
                            "[function:{}] Fatal error! Failed to finalize JavaScript environment: {:?}",
                            cloned_this.name(),
                            e
                        );
                    }
                    if let Ok(cleanup) = ctx.globals().get::<_, js::Function>("__pnex_flow_clearTimers") {
                        let _ = cleanup.call::<_, ()>(());
                    }
                    ctx.drain_jobs()
                })
                .await;
            deadline.disarm();
            if let Err(e) = closed.and_then(|r| r) {
                log::warn!("[function:{}] closing: {e}", self.name());
            }
        }

        js_rt.run_gc().await;
        if let Err(e) = js_rt.idle().await {
            log::warn!("[function:{}] {e}", self.name());
        }
        log::debug!("[function:{}] processing task has been terminated.", self.name());
    }
}

impl FunctionNode {
    fn build(
        flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let function_config = FunctionNodeConfig::deserialize(&config.rest)?;
        if !function_config.libs.is_empty() {
            // Upstream throws `function.error.externalModuleNotAllowed` from the constructor.
            return Err(crate::PnexFlowError::NotSupported(
                "Function node not allowed to load external modules".to_owned(),
            )
            .into());
        }
        let names_done = function_config.func.as_deref().is_some_and(|func| func.contains("done"));
        let explicit_done = calls_node_done(function_config.func.as_deref().unwrap_or_default());
        let user_script = format!(
            "
            async function __el_init_func() {{ 
                let global = __pnex_flowGlobalContext; 
                let flow = __pnex_flowFlowContext; 
                let context = __pnex_flowNodeContext; 
                var node = __pnex_flow_messageNode(undefined); 
                \n{}\n
            }}

            {}function __el_user_func(msg, __done__) {{ 
                let global = __pnex_flowGlobalContext; 
                let flow = __pnex_flowFlowContext; 
                let context = __pnex_flowNodeContext; 
                let __msgid__ = msg._msgid; 
                var node = __pnex_flow_messageNode(__done__); 
                \n{}\n
            }}
                
            async function __el_finalize_func() {{ 
                let global = __pnex_flowGlobalContext; 
                let flow = __pnex_flowFlowContext; 
                let context = __pnex_flowNodeContext; 
                \n{}\n
            }}
            ",
            function_config.initialize.unwrap_or("".to_owned()),
            // Upstream always has an async function. Without `await`, the promise is a pure cost.
            if function_config.func.as_deref().is_some_and(|func| func.contains("await")) { "async " } else { "" },
            function_config.func.unwrap_or("return msg;".to_owned()),
            function_config.finalize.unwrap_or("".to_owned()),
        );

        let node = FunctionNode {
            base: base_node,
            link_events: Default::default(),
            link_event_id: AtomicU64::new(1),
            output_count: function_config.output_count.max(1),
            user_script: user_script.as_bytes().to_vec(),
            // Upstream: `if (node.timeout > 0)`. The editor saves 0 by default: no limit.
            script_timeout_ms: function_config
                .timeout
                .filter(|seconds| *seconds > 0.0)
                .map(|seconds| (seconds * 1000.0).round() as u64),
            script_deadline_ms: Arc::new(AtomicU64::new(u64::MAX)),
            explicit_done,
            names_done,
            own_thread: flow.settings().function_thread,
            status_set: AtomicBool::new(false),
            last_send: Default::default(),
        };
        Ok(Box::new(node))
    }

    /*
    async fn filter_msg<'js>(self: &Arc<Self>, ctx: js::Ctx<'js>, msg: Msg) -> crate::Result<OutputMsgs> {
    }
    */

    async fn filter_msg<'js>(
        self: &Arc<Self>,
        ctx: js::Ctx<'js>,
        msg: Msg,
        handle: MsgHandle,
    ) -> crate::Result<OutputMsgs> {
        let origin_msg_id = msg.id();

        let user_func: js::Function = ctx.globals().get("__el_user_func")?;
        let js_msg = msg.into_js(&ctx)?;
        // A script that never names `done` cannot call it: no function to build for each message.
        let done = if self.names_done { Some(self.done_function(&ctx, handle)?) } else { None };
        let args = (js_msg, done.map_or_else(|| js::Value::new_undefined(ctx.clone()), js::Function::into_value));
        self.arm_script_timeout();
        // `call` runs the function body up to its first `await`, so a synchronous `while(1){}` is
        // interrupted here rather than in `into_future`.
        let outcome: js::Result<js::Value> = match user_func.call::<_, js::Value>(args) {
            // An async script, or a script that returns a promise.
            Ok(value) => match value.try_into_promise() {
                Ok(promise) => promise.into_future().await,
                Err(value) => Ok(value),
            },
            Err(e) => Err(e),
        };
        let timed_out = self.script_timed_out();
        self.disarm_script_timeout();
        let js_result = match outcome.catch(&ctx) {
            Ok(js_result) => js_result,
            Err(e) => {
                // Node-RED reports a script error through `node.error`: a script that ran too long
                // gets its own message, anything else logs the thrown value (a string as-is,
                // anything else through JSON), and the flow's `catch` node sees the failure.
                let text = if timed_out {
                    self.script_timeout_message()
                } else {
                    match e {
                        js::CaughtError::Value(value) => Self::js_value_text(&value, &ctx),
                        js::CaughtError::Exception(exception) => exception.to_string(),
                        js::CaughtError::Error(err) => err.to_string(),
                    }
                };
                // `done(err)`: the run loop logs it when no catch node handles it.
                return Err(PnexFlowError::InvalidOperation(text).into());
            }
        };
        let msgs = self.convert_return_value(&ctx, js_result, origin_msg_id)?;
        Ok(msgs)
    }

    /// The `done` of one message (Node-RED `Node._complete`): `done()` completes it, `done(err)`
    /// reports `err` as the error of the node.
    /// shortcut: the message is the one the node received, not the script's changed copy.
    fn done_function<'js>(self: &Arc<Self>, ctx: &js::Ctx<'js>, msg: MsgHandle) -> js::Result<js::Function<'js>> {
        let node = Arc::downgrade(self);
        js::Function::new(ctx.clone(), move |ctx: js::Ctx<'js>, err: js::Opt<js::Value<'js>>| -> js::Result<()> {
            let Some(node) = node.upgrade() else { return Ok(()) };
            let error = match err.0 {
                Some(value) if js_truthy(&value) => Some(js::Coerced::<String>::from_js(&ctx, value)?.0),
                _ => None,
            };
            let msg = msg.clone();
            tokio::spawn(async move {
                match error {
                    None => node.notify_uow_completed(msg, CancellationToken::new()).await,
                    Some(text) => node.report_failure(&text, msg).await,
                }
            });
            Ok(())
        })
    }

    /// Node-RED `node.error(err, msg)`: the log, then the `catch` nodes.
    async fn report_failure(&self, text: &str, msg: MsgHandle) {
        self.hook_complete(&msg, Some(text), CancellationToken::new()).await;
        log::error!("[function:{}] {text}", self.name());
        self.publish_node_log("ERROR", text.to_owned());
        self.get_base().metrics.error();
        if let Some(flow) = self.flow()
            && let Err(e) = flow.handle_error(self, text, Some(msg), None, CancellationToken::new()).await
        {
            log::error!("Failed to handle error: {e:?}");
        }
    }

    fn convert_return_value<'js>(
        &self,
        ctx: &js::Ctx<'js>,
        js_result: js::Value<'js>,
        origin_msg_id: Option<ElementId>,
    ) -> js::Result<OutputMsgs> {
        let mut items = OutputMsgs::new();
        match js_result.type_of() {
            // Returns an array of Msgs
            js::Type::Array => {
                for (port, ele) in js_result.as_array().unwrap().iter::<js::Value>().enumerate() {
                    match ele {
                        Ok(ele) => {
                            if let Some(subarr) = ele.as_array() {
                                for subele in subarr.iter() {
                                    let obj: js::Value = subele.unwrap();
                                    if obj.is_null() || obj.is_undefined() {
                                        continue;
                                    }
                                    if !obj.is_object() || obj.is_array() || obj.as_object().is_some_and(is_binary) {
                                        self.publish_node_log(
                                            "ERROR",
                                            "function.error.non-message-returned".to_owned(),
                                        );
                                        continue;
                                    }
                                    let mut msg = Msg::from_js(ctx, obj)?;
                                    if let Some(org_id) = origin_msg_id {
                                        msg.set_id(org_id);
                                    }
                                    items.push((port, msg));
                                }
                            } else if ele.is_object() && !ele.is_null() {
                                let mut msg = Msg::from_js(ctx, ele)?;
                                if let Some(org_id) = origin_msg_id {
                                    msg.set_id(org_id);
                                }
                                items.push((port, msg));
                            } else if ele.is_null() {
                                continue;
                            } else {
                                log::warn!("Bad msg array item: \n{ele:#?}");
                            }
                        }
                        Err(ref e) => {
                            log::warn!("Bad msg array item: \n{e:#?}");
                        }
                    }
                }
            }

            // Returns single Msg
            js::Type::Object => {
                if js_result.as_object().is_some_and(is_binary) {
                    self.publish_node_log("ERROR", "function.error.non-message-returned".to_owned());
                    return Ok(items);
                }
                let item = (0, Msg::from_js(ctx, js_result)?);
                items.push(item);
            }

            js::Type::Null => {
                log::debug!("[function:{}] Skip `null`", self.name());
            }

            js::Type::Undefined => {
                log::debug!("[function:{}] No returned msg(s).", self.name());
            }

            _ => {
                self.publish_node_log("ERROR", "function.error.non-message-returned".to_owned());
            }
        }
        Ok(items)
    }

    async fn init_async<'js>(self: &Arc<Self>, ctx: js::Ctx<'js>) -> crate::Result<()> {
        log::debug!("[function:{}] Initializing JavaScript context...", self.name());

        let init_func: js::Function = ctx.globals().get("__el_init_func")?;
        let promised = init_func.call::<_, rquickjs::Promise>(())?;
        match promised.into_future().await {
            Ok(()) => (),
            Err(e) => {
                log::error!("Failed to invoke the initialization script code: {e}");
                return Err(PnexFlowError::InvalidOperation(e.to_string()).into());
            }
        }
        ctx.drain_jobs().map_err(|e| PnexFlowError::InvalidOperation(e.to_string()))?;
        Ok(())
    }

    async fn finalize_async<'js>(self: &Arc<Self>, ctx: js::Ctx<'js>) -> crate::Result<()> {
        let final_func: js::Function = ctx.globals().get("__el_finalize_func")?;
        let promised = final_func.call::<_, rquickjs::Promise>(())?;
        match promised.into_future().await {
            Ok(()) => Ok(()),
            Err(e) => {
                log::error!("[function:{}] Failed to invoke the `finialize` script code: {e}", self.name());
                Err(PnexFlowError::InvalidOperation(e.to_string()).into())
            }
        }
    }

    fn prepare_js_ctx(self: &Arc<Self>, ctx: &js::Ctx<'_>) -> crate::Result<()> {
        // crate::runtime::red::js::red::register_red_object(&ctx).unwrap();
        // js::Class::<node_class::NodeClass>::register(&ctx)?;
        // js::Class::<env_class::EnvClass>::register(&ctx)?;
        // js::Class::<pnex_flow_class::PnexFlowClass>::register(&ctx)?;

        host_globals::init(ctx)?;
        ctx.globals().set("__pnex_flow", pnex_flow_class::PnexFlowClass::default())?;

        ctx.globals().set("env", env_class::EnvClass::new(self.envs()))?;
        ctx.globals().set("node", node_class::NodeClass::new(self))?;

        // Register the global-scoped context
        if let Some(global_context) = self.engine().map(|x| x.context().clone()) {
            ctx.globals().set("__pnex_flowGlobalContext", context_class::ContextClass::new(global_context))?;
        } else {
            return Err(PnexFlowError::InvalidOperation("Failed to get global context".into()))
                .with_context(|| "The engine cannot be released!");
        }

        // Register the flow-scoped context
        if let Some(flow_context) = self.flow().map(|x| x.context().clone()) {
            ctx.globals().set("__pnex_flowFlowContext", context_class::ContextClass::new(flow_context.clone()))?;
        } else {
            return Err(PnexFlowError::InvalidOperation("Failed to get flow context".into()).into());
        }

        // Register the node-scoped context
        ctx.globals().set("__pnex_flowNodeContext", context_class::ContextClass::new(self.context().clone()))?;

        let mut eval_options = EvalOptions::default();
        eval_options.promise = true;
        eval_options.strict = true;
        if let Err(e) = ctx.eval_with_options::<(), _>(JS_PRELUDE_SCRIPT, eval_options).catch(ctx) {
            return Err(PnexFlowError::InvalidOperation(e.to_string()))
                .with_context(|| format!("Failed to evaluate the prelude script: {e:?}"));
        }

        match ctx.eval_with_options::<(), _>(self.user_script.as_slice(), self.make_eval_options()).catch(ctx) {
            Ok(()) => (),
            Err(e) => {
                log::error!("[function:{}] Failed to evaluate the user function definition code: {}", self.name(), e);
                anyhow::bail!("We are so over!");
            }
        }

        Ok(())
    }

    fn make_eval_options(&self) -> EvalOptions {
        let mut eval_options = EvalOptions::default();
        eval_options.promise = false;
        eval_options.strict = false;
        eval_options
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_it_should_set_node_context_with_stress() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "wires": [
                ["2"]], "func": "context.set('count','0');\n msg.count=context.get('count');\n node.send(msg);"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([
            ["1", {"payload": "foo", "topic": "bar"}],
        ]);

        for i in 0..5 {
            let engine = crate::runtime::engine::build_test_engine(flows_json.clone()).unwrap();
            eprintln!("ROUND {i}");
            let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json.clone()).unwrap();
            let msgs =
                engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(0.2), msgs_to_inject).await.unwrap();

            assert_eq!(msgs.len(), 1);
            let msg = &msgs[0];
            assert_eq!(msg["payload"], "foo".into());
            assert_eq!(msg["topic"], "bar".into());
            assert_eq!(msg["count"], "0".into());
        }
    }

    #[tokio::test]
    async fn node_send_keeps_the_order_when_the_queue_is_full() {
        // More messages than a queue holds, in each form of `node.send`, then a returned one.
        let func = "for (let i = 0; i < 100; i++) { const m = {payload: i}; \
                    if (i % 3 == 0) node.send(m); else if (i % 3 == 1) node.send([m]); else node.send(m, false); } \
                    return {payload: 100};";
        let engine = crate::runtime::engine::build_test_engine(json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "wires": [["2"]], "func": func},
            {"id": "2", "z": "100", "type": "test-once"},
        ]))
        .unwrap();
        let inject = Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": ""}]])).unwrap();
        let msgs = engine.run_once_with_inject(101, std::time::Duration::from_secs(5), inject).await.unwrap();
        let payloads: Vec<_> = msgs.iter().map(|msg| msg["payload"].as_u64().unwrap()).collect();
        assert_eq!(payloads, (0..=100).collect::<Vec<_>>());
    }

    /// The editor saves `timeout: 0`. The loop is long enough for QuickJS to check the deadline.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_a_zero_timeout_is_no_limit() {
        for timeout in [json!(0), json!("0")] {
            let flows_json = json!([
                {"id": "100", "type": "tab"},
                {"id": "1", "type": "function", "z": "100", "timeout": timeout, "wires": [["2"]],
                 "func": "for (let i = 0; i < 200000; i++) {} return msg;"},
                {"id": "2", "z": "100", "type": "test-once"},
            ]);
            let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
            let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": "foo"}]])).unwrap();
            let msgs = engine.run_once_with_inject(1, std::time::Duration::from_secs(5), msgs_to_inject).await.unwrap();
            assert_eq!(msgs.len(), 1);
        }
    }

    /// A queued job that fails after its message must not stop the node.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_a_failed_job_keeps_the_node_alive() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "wires": [["2"]],
             "func": "setImmediate(() => { throw new Error('late'); });
                      setTimeout(() => { throw new Error('later'); }, 4);
                      Promise.resolve().then(() => { throw new Error('rejected'); }); return msg;"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs = (0..5).map(|_| (ElementId::with_u64(1), Msg::default())).collect();
        let msgs = engine.run_once_with_inject(5, std::time::Duration::from_secs(5), msgs).await.unwrap();
        assert_eq!(msgs.len(), 5);
    }

    /// The callback of a timer runs between two messages, under the same budget as a message.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_a_timer_that_never_returns_is_stopped() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "wires": [["2"]],
             "func": "if (msg.payload === 'timer') { setTimeout(() => { while (true) {} }, 0); return null; } return msg;"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msg = |payload| Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": payload}]])).unwrap();
        engine.start().await.unwrap();
        // Nothing comes out of the first message; its timer then takes the thread of the node.
        let wait = std::time::Duration::from_millis(300);
        assert!(engine.inject_and_collect(1, wait, msg("timer")).await.is_err());
        let msgs = engine.inject_and_collect(1, JS_CALL_BUDGET * 2, msg("next")).await.unwrap();
        assert_eq!(msgs[0]["payload"], Variant::String("next".into()));
        engine.stop().await.unwrap();
    }

    /// A time limit that ends a script inside `array.find` fails its message, and the next
    /// message passes (quickjs-ng #1826 crashed the process).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_a_time_limit_inside_find_fails_one_message() {
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "timeout": 0.1, "wires": [["2"]],
             "func": "if (msg.payload === 'slow') { Array.from({length: 1000}, (_, i) => i).find(() => { while (true) {} }); } return msg;"},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs =
            Vec::<(ElementId, Msg)>::deserialize(json!([["1", {"payload": "slow"}], ["1", {"payload": "fast"}]]))
                .unwrap();
        let msgs = engine.run_once_with_inject(1, std::time::Duration::from_secs(5), msgs).await.unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["payload"], Variant::String("fast".into()));
    }

    /// One worker and no thread for the scripts: a context store that waits, an `await` in a script
    /// and a chain of `function` nodes must not lock the only thread.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn test_function_nodes_share_one_worker() {
        let folder = std::env::temp_dir().join(format!("pnex-function-{}", std::process::id()));
        let config = config::Config::builder()
            .set_override("runtime.flow.function_thread", false)
            .unwrap()
            .set_override("runtime.context.default", "file")
            .unwrap()
            .set_override("runtime.context.stores.file.provider", "localfilesystem")
            .unwrap()
            .set_override("runtime.context.stores.file.dir", folder.to_str().unwrap())
            .unwrap()
            .build()
            .unwrap();
        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "wires": [["2"]],
             "func": "flow.set('n', (flow.get('n') || 0) + 1); msg.n = flow.get('n'); return msg;"},
            {"id": "2", "type": "function", "z": "100", "wires": [["3"]],
             "func": "await new Promise(r => setTimeout(r, 5)); msg.n *= 10; return msg;"},
            {"id": "3", "z": "100", "type": "test-once"},
        ]);
        let registry = crate::runtime::registry::RegistryBuilder::default().build().unwrap();
        let engine = crate::runtime::engine::Engine::with_json(&registry, flows_json, Some(config)).unwrap();
        let msgs = (0..20).map(|_| (ElementId::with_u64(1), Msg::default())).collect();
        let msgs = engine.run_once_with_inject(20, std::time::Duration::from_secs(5), msgs).await.unwrap();
        let _ = std::fs::remove_dir_all(&folder);
        let got: Vec<f64> = msgs.iter().map(|m| m["n"].as_f64().unwrap()).collect();
        assert_eq!(got, (1..=20).map(|n| n as f64 * 10.0).collect::<Vec<_>>());
    }

    /// The sandbox exposes Node-RED's utility surface, including the Rust-backed JSONata bridge.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_red_util_surface_and_jsonata_bridge() {
        const FUNC: &str = r#"
            var api = ['encodeObject','ensureString','ensureBuffer','cloneMessage','compareObjects','generateId',
                'getMessageProperty','setMessageProperty','getObjectProperty','setObjectProperty','evaluateNodeProperty',
                'normalisePropertyExpression','normaliseNodeTypeName','prepareJSONataExpression',
                'evaluateJSONataExpression','parseContextStore','getSetting'];
            msg.missing = api.filter(function (name) { return typeof RED.util[name] !== 'function'; });
            msg.result = RED.util.evaluateJSONataExpression(
                RED.util.prepareJSONataExpression('payload', node), {payload: 'jsonata'});
            return msg;
        "#;

        let flows_json = json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "type": "function", "z": "100", "func": FUNC, "wires": [["2"]]},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([["1", {"payload": "foo"}]]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(1.0), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["missing"], Variant::Array(vec![]));
        assert_eq!(msgs[0]["result"], Variant::from("jsonata"));
    }

    /// The sandbox global `env.get(name)` is Node-RED's `RED.util.getSetting(node, name)` carried
    /// down to `Flow#getSetting` / `process.env[name]`: a *literal* name lookup. `${}` interpolation
    /// belongs to `evaluateNodeProperty(value, "env")` and must not leak into it, or a flow that
    /// asks for a variable literally named `${FOO}` silently gets a different one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_sandbox_env_get_is_a_literal_lookup() {
        const FUNC: &str = r#"
            msg.plain = String(env.get('EL_TEST_ENV'));
            msg.braced = String(env.get('${EL_TEST_ENV}'));
            msg.evaluated = String(RED.util.evaluateNodeProperty('${EL_TEST_ENV}', 'env'));
            return msg;
        "#;

        let flows_json = json!([
            {"id": "100", "type": "tab", "env": [{"name": "EL_TEST_ENV", "value": "foo", "type": "str"}]},
            {"id": "1", "type": "function", "z": "100", "func": FUNC, "wires": [["2"]]},
            {"id": "2", "z": "100", "type": "test-once"},
        ]);
        let msgs_to_inject_json = json!([["1", {"payload": "foo"}]]);

        let engine = crate::runtime::engine::build_test_engine(flows_json).unwrap();
        let msgs_to_inject = Vec::<(ElementId, Msg)>::deserialize(msgs_to_inject_json).unwrap();
        let msgs =
            engine.run_once_with_inject(1, std::time::Duration::from_secs_f64(1.0), msgs_to_inject).await.unwrap();

        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["plain"], "foo".into());
        assert_eq!(msgs[0]["braced"], "undefined".into());
        assert_eq!(msgs[0]["evaluated"], "foo".into());
    }
}

// Node settings, as `registerType` declares them in `10-function.js`. The sandbox has no module
// loader, so `functionExternalModules` is `false`: the editor then hides the module setup.
inventory::submit! {
    crate::runtime::settings::NodeSettingsDefinition {
        type_name: "function",
        settings: &[("functionExternalModules", Some("false"), true), ("functionTimeout", Some("0"), true)],
    }
}
