use std::any::Any;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use tokio;
use tokio::sync::mpsc;

use crate::PnexFlowError;
use crate::runtime::nodes::FlowNodeBehavior;

mod delivery;
mod eid;
mod error;
mod msg;
mod red_types;
mod settings;
pub(crate) mod variant;

pub mod json;
pub mod propex;

pub use delivery::*;
pub use eid::*;
pub use error::*;
pub use msg::*;
pub use red_types::*;
pub use settings::*;
pub use variant::*;

use super::context::Context;
use super::flow::Flow;

pub trait FlowsElement: Sync + Send {
    fn id(&self) -> ElementId;
    fn name(&self) -> &str;
    fn type_str(&self) -> &'static str;
    fn ordering(&self) -> usize;
    fn is_disabled(&self) -> bool;
    fn as_any(&self) -> &dyn ::std::any::Any;
    fn parent_element(&self) -> Option<ElementId>;
    fn get_path(&self) -> String;
}

pub trait ContextHolder: FlowsElement + Sync + Send {
    fn context(&self) -> &Context;
}

#[derive(Debug, Clone)]
pub struct PortWire {
    /// The node at the end of the wire: the destination of the hook events. For an output port of
    /// a subflow, the subflow flow.
    pub target: ElementId,
    pub msg_sender: tokio::sync::mpsc::Sender<MsgHandle>,
}

impl PortWire {
    pub async fn tx(&self, msg: MsgHandle, cancel: CancellationToken) -> crate::Result<()> {
        // Fast path: a free slot needs no wait, so nothing to register on the cancel token.
        let msg = match self.msg_sender.try_send(msg) {
            Ok(()) => return Ok(()),
            Err(mpsc::error::TrySendError::Full(msg) | mpsc::error::TrySendError::Closed(msg)) => msg,
        };
        tokio::select! {

            send_result = self.msg_sender.send(msg) =>  send_result.map_err(|e|
                crate::PnexFlowError::InvalidOperation(format!("Failed to transmit message: {e}")).into()),

            _ = cancel.cancelled() =>
                Err(crate::PnexFlowError::TaskCancelled.into()),
        }
    }
}

/// An output port. A partial deploy rewires a running node (upstream `Node#updateWires`), so the
/// wires sit behind a lock.
#[derive(Debug)]
pub struct Port {
    wires: std::sync::RwLock<Arc<Vec<PortWire>>>,
}

impl Port {
    pub fn empty() -> Self {
        Self::new(Vec::new())
    }

    pub fn new(wires: Vec<PortWire>) -> Self {
        Port { wires: std::sync::RwLock::new(Arc::new(wires)) }
    }

    /// The wires at this moment: a send must not hold the lock across an `await`.
    pub fn wires(&self) -> Arc<Vec<PortWire>> {
        self.wires.read().expect("port wires lock").clone()
    }

    /// Send on the only wire when it has a free slot. Else the message comes back.
    pub fn try_send_single(&self, msg: MsgHandle) -> Result<(), MsgHandle> {
        match self.wires.read().expect("port wires lock").as_slice() {
            [wire] => wire.msg_sender.try_send(msg).map_err(|err| err.into_inner()),
            _ => Err(msg),
        }
    }

    pub fn push_wire(&mut self, wire: PortWire) {
        Arc::make_mut(self.wires.get_mut().expect("port wires lock")).push(wire);
    }

    pub fn set_wires(&self, wires: Vec<PortWire>) {
        *self.wires.write().expect("port wires lock") = Arc::new(wires);
    }
}

pub type MsgSender = mpsc::Sender<MsgHandle>;
pub type MsgReceiver = mpsc::Receiver<MsgHandle>;

/// The input queue of a node. One task receives, so the locks are never contended, and no lock is
/// held across an `await`.
#[derive(Debug)]
pub struct MsgReceiverHolder {
    rx: std::sync::Mutex<MsgReceiver>,
    peeked: std::sync::Mutex<Option<MsgHandle>>,
}

/// A stopped node loses the messages of its queue: their executions did not reach their end.
#[cfg(feature = "executions")]
impl Drop for MsgReceiverHolder {
    fn drop(&mut self) {
        while let Some(msg) = self.try_recv_msg() {
            if let Some(execution) = msg.execution() {
                execution.interrupt();
            }
        }
    }
}

impl MsgReceiverHolder {
    pub fn new(rx: MsgReceiver) -> Self {
        MsgReceiverHolder { rx: std::sync::Mutex::new(rx), peeked: std::sync::Mutex::new(None) }
    }

    /// Whether the queue is empty, without the peeked message.
    pub fn is_empty(&self) -> bool {
        self.rx.lock().expect("input queue lock").is_empty()
    }

    fn take_peeked(&self) -> Option<MsgHandle> {
        self.peeked.lock().expect("peeked message lock").take()
    }

    /// The next message when one is here already. It is outside the tokio budget: a caller that
    /// loops must call `tokio::task::coop::consume_budget` so that the other tasks run.
    pub fn try_recv_msg(&self) -> Option<MsgHandle> {
        self.take_peeked().or_else(|| self.rx.lock().expect("input queue lock").try_recv().ok())
    }

    async fn recv(&self) -> Option<MsgHandle> {
        std::future::poll_fn(|cx| self.rx.lock().expect("input queue lock").poll_recv(cx)).await
    }

    /// Peek the next message without removing it from the queue. If no message, returns None.
    pub async fn peek_msg(&self) -> Option<MsgHandle> {
        // Prefer returning the cached peeked message if available
        if let Some(msg) = self.peeked.lock().expect("peeked message lock").as_ref() {
            return Some(msg.clone());
        }
        // If no cached message, try to get one from rx
        let msg = self.recv().await?;
        *self.peeked.lock().expect("peeked message lock") = Some(msg.clone());
        Some(msg)
    }

    pub async fn recv_msg_forever(&self) -> crate::Result<MsgHandle> {
        // Return the peeked item first
        if let Some(msg) = self.take_peeked() {
            return Ok(msg);
        }
        self.recv().await.ok_or_else(|| {
            // Every sender is gone, e.g. the wires were dropped while the flow was shutting down.
            log::debug!("The message channel has been closed");
            PnexFlowError::InvalidOperation("No message in the bounded channel!".to_owned()).into()
        })
    }

    pub async fn recv_msg(&self, stop_token: CancellationToken) -> crate::Result<MsgHandle> {
        // Return the peeked item first
        if let Some(msg) = self.take_peeked() {
            return Ok(msg);
        }
        tokio::select! {
            result = self.recv_msg_forever() => result,

            _ = stop_token.cancelled() => {
                // The token was cancelled
                Err(PnexFlowError::TaskCancelled.into())
            }
        }
    }
}

pub type MsgUnboundedSender = mpsc::UnboundedSender<MsgHandle>;
pub type MsgUnboundedReceiver = mpsc::UnboundedReceiver<MsgHandle>;

#[derive(Debug)]
pub struct MsgUnboundedReceiverHolder {
    pub rx: Mutex<MsgUnboundedReceiver>,
}

impl MsgUnboundedReceiverHolder {
    pub fn new(rx: MsgUnboundedReceiver) -> Self {
        MsgUnboundedReceiverHolder { rx: Mutex::new(rx) }
    }

    pub async fn recv_msg_forever(&self) -> crate::Result<MsgHandle> {
        let rx = &mut self.rx.lock().await;
        match rx.recv().await {
            Some(msg) => Ok(msg),
            None => {
                // Every sender is gone, e.g. the wires were dropped while the flow was shutting down.
                log::debug!("The message channel has been closed");
                Err(PnexFlowError::InvalidOperation("No message in the unbounded channel!".to_owned()).into())
            }
        }
    }

    pub async fn recv_msg(&self, stop_token: CancellationToken) -> crate::Result<MsgHandle> {
        tokio::select! {
            result = self.recv_msg_forever() => {
                result
            }

            _ = stop_token.cancelled() => {
                // The token was cancelled
                Err(PnexFlowError::TaskCancelled.into())
            }
        }
    }
}

pub trait SettingHolder {
    fn get_setting<'a>(name: &'a str, node: Option<&'a dyn FlowNodeBehavior>, flow: Option<&'a Flow>) -> &'a Variant;
}

pub trait RuntimeElement: Any {
    fn as_any(&self) -> &dyn Any;
}

impl<T: RuntimeElement + Any> RuntimeElement for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub fn query_trait<T: RuntimeElement, U: 'static>(ele: &T) -> Option<&U> {
    ele.as_any().downcast_ref::<U>()
}

pub type MsgEventSender = tokio::sync::broadcast::Sender<MsgHandle>;
pub type MsgEventReceiver = tokio::sync::broadcast::Receiver<MsgHandle>;
