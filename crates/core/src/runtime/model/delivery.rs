use std::fmt;
use std::future::Future;
use std::sync::Arc;

#[cfg(feature = "executions")]
use crate::runtime::executions::Execution;

tokio::task_local! {
    static CURRENT: Delivery;
}

/// The delivery token of a source event. Every copy of a message shares it, and a message that a
/// node creates while it handles another one takes it. The event is finished when the last copy
/// is dropped: `on_done` runs then, once.
///
/// A source that stops must ignore `on_done`: the engine drops the waiting messages at its stop.
///
/// shortcut: a message made outside the unit of work (a `setTimeout` of a script, a timer task)
/// carries no token, so its event can finish before it. Use [`Delivery::scope`] there if needed.
#[derive(Clone)]
pub struct Delivery(#[allow(dead_code)] Arc<OnDone>);

struct OnDone {
    on_done: Option<Box<dyn FnOnce() + Send + Sync>>,
    #[cfg(feature = "executions")]
    execution: Option<Arc<Execution>>,
}

impl Drop for OnDone {
    fn drop(&mut self) {
        if let Some(on_done) = self.on_done.take() {
            on_done();
        }
    }
}

impl fmt::Debug for Delivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Delivery")
    }
}

impl Delivery {
    pub fn new(on_done: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self(Arc::new(OnDone {
            on_done: Some(Box::new(on_done)),
            #[cfg(feature = "executions")]
            execution: None,
        }))
    }

    /// The token of an execution of the history. `on_done` holds the token of the source, if any.
    #[cfg(feature = "executions")]
    pub(crate) fn of_execution(execution: Arc<Execution>, on_done: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self(Arc::new(OnDone { on_done: Some(Box::new(on_done)), execution: Some(execution) }))
    }

    #[cfg(feature = "executions")]
    pub(crate) fn execution(&self) -> Option<&Arc<Execution>> {
        self.0.execution.as_ref()
    }

    /// The token of the message that this task handles.
    pub(crate) fn current() -> Option<Self> {
        CURRENT.try_with(Clone::clone).ok()
    }

    /// Runs `work` so that every message it creates carries `delivery`.
    pub async fn scope<T>(delivery: Option<Self>, work: impl Future<Output = T>) -> T {
        match delivery {
            Some(delivery) => CURRENT.scope(delivery, work).await,
            None => work.await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::engine::build_test_engine;
    use crate::runtime::model::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn counted() -> (Arc<AtomicUsize>, Msg) {
        let done = Arc::new(AtomicUsize::new(0));
        let count = done.clone();
        let mut msg: Msg = serde_json::from_value(json!({ "payload": 1 })).unwrap();
        msg.set_delivery(Delivery::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        (done, msg)
    }

    async fn settled(done: &AtomicUsize) -> usize {
        for _ in 0..100 {
            if done.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        done.load(Ordering::SeqCst)
    }

    /// Injects one message with a token in node 1, and takes `count` messages at node 9.
    async fn run(nodes: serde_json::Value, count: usize) -> (Arc<AtomicUsize>, Vec<Msg>) {
        let mut flow = vec![json!({"id": "100", "type": "tab"}), json!({"id": "9", "z": "100", "type": "test-once"})];
        flow.extend(nodes.as_array().unwrap().iter().cloned());
        let engine = build_test_engine(json!(flow)).unwrap();
        let (done, msg) = counted();
        engine.start().await.unwrap();
        let out =
            engine.inject_and_collect(count, Duration::from_secs(5), vec![("1".parse().unwrap(), msg)]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(done.load(Ordering::SeqCst), 0, "finished while a copy is alive");
        (done, out)
    }

    #[tokio::test]
    async fn the_last_copy_finishes_the_event_once() {
        let (done, msg) = counted();
        let handle = MsgHandle::new(msg);
        let copy = handle.deep_clone(true).await;
        drop(handle);
        assert_eq!(done.load(Ordering::SeqCst), 0);
        drop(copy);
        assert_eq!(done.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_message_made_in_the_scope_takes_the_token() {
        let (done, msg) = counted();
        let token = msg.delivery().cloned();
        drop(msg);
        let made = Delivery::scope(token, async { MsgHandle::with_payload(Variant::Null) }).await;
        assert_eq!(done.load(Ordering::SeqCst), 0);
        assert!(MsgHandle::with_payload(Variant::Null).read().await.delivery().is_none());
        drop(made);
        assert_eq!(done.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "js")]
    #[tokio::test]
    async fn every_message_of_a_script_carries_the_token() {
        let script = "node.send({payload: 'sent'}); return {payload: 'returned'};";
        let (done, mut out) = run(
            json!([{"id": "1", "z": "100", "type": "function", "func": script, "outputs": 1, "wires": [["9", "9"]]}]),
            4,
        )
        .await;
        out.truncate(1);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(done.load(Ordering::SeqCst), 0);
        out.clear();
        assert_eq!(settled(&done).await, 1);
    }

    #[cfg(feature = "js")]
    #[tokio::test]
    async fn the_message_of_a_catch_node_carries_the_token() {
        let (done, out) = run(
            json!([
                {"id": "1", "z": "100", "type": "function", "func": "throw new Error('no');", "outputs": 1, "wires": [[]]},
                {"id": "2", "z": "100", "type": "catch", "scope": null, "wires": [["9"]]}
            ]),
            1,
        )
        .await;
        drop(out);
        assert_eq!(settled(&done).await, 1);
    }

    #[cfg(feature = "js")]
    #[tokio::test]
    async fn a_script_that_returns_nothing_finishes_the_event() {
        let engine = build_test_engine(json!([
            {"id": "100", "type": "tab"},
            {"id": "1", "z": "100", "type": "function", "func": "return null;", "outputs": 1, "wires": [[]]}
        ]))
        .unwrap();
        let (done, msg) = counted();
        engine.start().await.unwrap();
        engine
            .inject_msg(&"1".parse().unwrap(), MsgHandle::new(msg), tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(settled(&done).await, 1);
    }
}
