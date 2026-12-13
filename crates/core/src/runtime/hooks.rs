//! The Node-RED hooks (`RED.hooks`, upstream `@node-red/util/lib/hooks.js` v5.0.10).
//!
//! A hook is a callback that the runtime calls at one point of the message path: `onSend`,
//! `preRoute`, `preDeliver`, `postDeliver`, `onReceive`, `postReceive` and `onComplete`. The
//! module install hooks (`preInstall`, ...) are valid ids too, but the runtime never triggers them:
//! PNeX Flow does not install modules.
//!
//! The registry is global to the process, as upstream. When no handler is registered for a hook,
//! the runtime pays one atomic load at that point of the message path.

use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use futures_util::future::BoxFuture;

use crate::runtime::model::{ElementId, MsgHandle};
use crate::runtime::nodes::FlowNodeBehavior;

/// The valid hook ids, in the upstream order. The index of an id is its bit in the state mask.
pub const VALID_HOOKS: [&str; 11] = [
    "onSend",
    "preRoute",
    "preDeliver",
    "postDeliver",
    "onReceive",
    "postReceive",
    "onComplete",
    "preInstall",
    "postInstall",
    "preUninstall",
    "postUninstall",
];

pub const ON_SEND: &str = "onSend";
pub const PRE_ROUTE: &str = "preRoute";
pub const PRE_DELIVER: &str = "preDeliver";
pub const POST_DELIVER: &str = "postDeliver";
pub const ON_RECEIVE: &str = "onReceive";
pub const POST_RECEIVE: &str = "postReceive";
pub const ON_COMPLETE: &str = "onComplete";

const SEND_MASK: u16 = 0b1111;

/// What a handler tells the hook chain: go on to the next handler, or halt the message
/// (upstream: the handler returns `false`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookFlow {
    Continue,
    Halt,
}

/// A node in an event: its id, and the node itself once the runtime knows it.
#[derive(Clone)]
pub struct HookNodeRef {
    pub id: ElementId,
    pub node: Option<Arc<dyn FlowNodeBehavior>>,
}

/// Upstream `SendEvent`: one message on its way from one output port to one node.
#[derive(Clone)]
pub struct SendEvent {
    pub msg: MsgHandle,
    pub source: HookNodeRef,
    pub source_port: usize,
    /// `preRoute` can change `destination.id` to route the message to another node.
    pub destination: HookNodeRef,
    pub clone_message: bool,
}

/// Upstream `ReceiveEvent`.
#[derive(Clone)]
pub struct ReceiveEvent {
    pub msg: MsgHandle,
    pub destination: HookNodeRef,
}

/// Upstream `CompleteEvent`.
#[derive(Clone)]
pub struct CompleteEvent {
    pub msg: MsgHandle,
    pub error: Option<String>,
    pub node: HookNodeRef,
}

/// The payload of a hook. A handler can change it: the runtime goes on with the changed payload.
pub enum HookPayload {
    /// `onSend`: all the events of one `node.send()`.
    Send(Vec<SendEvent>),
    /// `preRoute`, `preDeliver` and `postDeliver`.
    Route(SendEvent),
    /// `onReceive` and `postReceive`.
    Receive(ReceiveEvent),
    /// `onComplete`.
    Complete(CompleteEvent),
    /// Any other payload: the module install hooks, or a trigger by an embedding program.
    Other(Box<dyn Any + Send + Sync>),
}

/// A hook handler. An `Err` halts the chain and is reported as the error of the hook.
pub type HookFn = Arc<dyn for<'a> Fn(&'a mut HookPayload) -> BoxFuture<'a, crate::Result<HookFlow>> + Send + Sync>;

/// A handler failed: upstream sets `err.hook` to the hook id.
#[derive(Debug, thiserror::Error)]
#[error("{error}")]
pub struct HookError {
    pub hook: String,
    pub error: String,
}

struct HookItem {
    cb: HookFn,
    removed: AtomicBool,
}

#[derive(Default)]
struct Registry {
    hooks: [Vec<Arc<HookItem>>; VALID_HOOKS.len()],
    labelled: HashMap<String, HashMap<usize, Arc<HookItem>>>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
/// One bit per hook id that has handlers: the fast path of the runtime reads only this.
static STATES: AtomicU16 = AtomicU16::new(0);

fn index_of(id: &str) -> Option<usize> {
    VALID_HOOKS.iter().position(|h| *h == id)
}

fn split(hook_id: &str) -> (&str, Option<&str>) {
    let mut parts = hook_id.split('.');
    (parts.next().unwrap_or_default(), parts.next())
}

/// True when a handler is registered for `id` (a plain hook id, no label). The runtime checks
/// this before it builds an event.
#[inline]
pub fn active(id: &str) -> bool {
    let states = STATES.load(Ordering::Relaxed);
    states != 0 && index_of(id).is_some_and(|i| states & (1 << i) != 0)
}

/// True when a handler is registered for one of the send hooks.
#[inline]
pub fn send_active() -> bool {
    STATES.load(Ordering::Relaxed) & SEND_MASK != 0
}

/// Upstream `hooks.add(hookId, callback)`: `hookId` is `id` or `id.label`.
pub fn add(hook_id: &str, cb: HookFn) -> crate::Result<()> {
    let (id, label) = split(hook_id);
    let Some(index) = index_of(id) else {
        anyhow::bail!("Invalid hook '{id}'");
    };
    let mut registry = REGISTRY.lock().expect("hooks lock");
    if let Some(label) = label
        && registry.labelled.get(label).is_some_and(|hooks| hooks.contains_key(&index))
    {
        anyhow::bail!("Hook {hook_id} already registered");
    }
    log::debug!("Adding hook '{hook_id}'");
    let item = Arc::new(HookItem { cb, removed: AtomicBool::new(false) });
    registry.hooks[index].push(item.clone());
    if let Some(label) = label {
        registry.labelled.entry(label.to_owned()).or_default().insert(index, item);
    }
    STATES.fetch_or(1 << index, Ordering::Relaxed);
    Ok(())
}

fn remove_hook(registry: &mut Registry, index: usize, item: &Arc<HookItem>) {
    item.removed.store(true, Ordering::Relaxed);
    registry.hooks[index].retain(|h| !Arc::ptr_eq(h, item));
    if registry.hooks[index].is_empty() {
        STATES.fetch_and(!(1 << index), Ordering::Relaxed);
    }
}

/// Upstream `hooks.remove(hookId)`: `hookId` must have a label. `*.label` removes all the hooks
/// of the label.
pub fn remove(hook_id: &str) -> crate::Result<()> {
    let (id, label) = split(hook_id);
    let Some(label) = label.filter(|l| !l.is_empty()) else {
        anyhow::bail!("Cannot remove hook without label: {hook_id}");
    };
    log::debug!("Removing hook '{hook_id}'");
    let mut registry = REGISTRY.lock().expect("hooks lock");
    let Some(mut hooks) = registry.labelled.remove(label) else { return Ok(()) };
    if id == "*" {
        for (index, item) in hooks.drain() {
            remove_hook(&mut registry, index, &item);
        }
    } else if let Some(index) = index_of(id)
        && let Some(item) = hooks.remove(&index)
    {
        remove_hook(&mut registry, index, &item);
    }
    if !hooks.is_empty() {
        registry.labelled.insert(label.to_owned(), hooks);
    }
    Ok(())
}

/// Upstream `hooks.clear()`.
pub fn clear() {
    let mut registry = REGISTRY.lock().expect("hooks lock");
    for item in registry.hooks.iter().flatten() {
        item.removed.store(true, Ordering::Relaxed);
    }
    *registry = Registry::default();
    STATES.store(0, Ordering::Relaxed);
}

/// Upstream `hooks.has(hookId)`.
pub fn has(hook_id: &str) -> bool {
    let (id, label) = split(hook_id);
    match label {
        Some(label) => index_of(id).is_some_and(|index| {
            REGISTRY.lock().expect("hooks lock").labelled.get(label).is_some_and(|hooks| hooks.contains_key(&index))
        }),
        None => active(id),
    }
}

/// Upstream `hooks.trigger(hookId, payload)`: call the handlers in the order of registration.
/// A handler removed while the chain runs is not called.
pub async fn trigger(hook_id: &str, payload: &mut HookPayload) -> Result<HookFlow, HookError> {
    let Some(index) = index_of(hook_id) else { return Ok(HookFlow::Continue) };
    if STATES.load(Ordering::Relaxed) & (1 << index) == 0 {
        return Ok(HookFlow::Continue);
    }
    // A handler can add or remove hooks: the lock is not held while it runs.
    let items = REGISTRY.lock().expect("hooks lock").hooks[index].clone();
    for item in items {
        if item.removed.load(Ordering::Relaxed) {
            continue;
        }
        match (item.cb)(payload).await {
            Ok(HookFlow::Continue) => {}
            Ok(HookFlow::Halt) => return Ok(HookFlow::Halt),
            Err(error) => return Err(HookError { hook: hook_id.to_owned(), error: format!("{error:#}") }),
        }
    }
    Ok(HookFlow::Continue)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(tag: &'static str, flow: HookFlow) -> HookFn {
        Arc::new(move |payload| {
            Box::pin(async move {
                if let HookPayload::Other(data) = payload {
                    data.downcast_mut::<Vec<&'static str>>().unwrap().push(tag);
                }
                Ok(flow)
            })
        })
    }

    #[tokio::test]
    async fn hooks_run_in_order_halt_and_remove() {
        // One test, on a hook the runtime never triggers: the registry is global to the process.
        clear();
        assert!(add("foo", push("x", HookFlow::Continue)).is_err());
        add("preInstall.A", push("A", HookFlow::Continue)).unwrap();
        add("preInstall.B", push("B", HookFlow::Halt)).unwrap();
        add("preInstall.C", push("C", HookFlow::Continue)).unwrap();
        assert!(add("preInstall.A", push("A", HookFlow::Continue)).is_err());
        assert!(has("preInstall") && has("preInstall.B") && !has("postInstall") && !has("preInstall.D"));
        let mut payload = HookPayload::Other(Box::new(Vec::<&'static str>::new()));
        assert_eq!(trigger("preInstall", &mut payload).await.unwrap(), HookFlow::Halt);
        remove("*.B").unwrap();
        assert!(remove("preInstall").is_err());
        assert_eq!(trigger("preInstall", &mut payload).await.unwrap(), HookFlow::Continue);
        let HookPayload::Other(data) = payload else { unreachable!() };
        assert_eq!(*data.downcast::<Vec<&'static str>>().unwrap(), ["A", "B", "A", "C"]);
        remove("preInstall.A").unwrap();
        remove("preInstall.C").unwrap();
        assert!(!has("preInstall"));
        clear();
    }
}
