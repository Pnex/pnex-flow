use crate::PnexFlowError;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub async fn delay(dur: Duration, cancel: CancellationToken) -> crate::Result<()> {
    tokio::select! {
        _ = cancel.cancelled() => {
            // Cancel the sleep task
            Err(PnexFlowError::TaskCancelled.into())
        }
        _ = tokio::time::sleep(dur)=> {
            // Long work has completed
            Ok(())
        }
    }
}

pub trait SyncWaitableFuture: std::future::Future {
    fn wait(self) -> Self::Output
    where
        Self: Sized + Send + 'static,
        Self::Output: Send + 'static,
    {
        // A future that is ready at once (the memory context store) needs no task and no other thread.
        // Without `unconstrained`, a spent tokio budget makes a free lock look busy.
        let mut future = Box::pin(tokio::task::unconstrained(self));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        let task = tokio::runtime::Handle::current().spawn(future);
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(task).unwrap())
    }
}

impl<F> SyncWaitableFuture for F where F: std::future::Future {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// On this runtime with one thread, `block_in_place` panics: `wait` must not need it.
    #[tokio::test]
    async fn wait_takes_a_free_lock_when_the_budget_is_spent() {
        let task = tokio::spawn(async {
            let lock = Arc::new(tokio::sync::Mutex::new(7));
            while tokio::task::coop::has_budget_remaining() {
                tokio::task::coop::consume_budget().await;
            }
            async move { *lock.lock().await }.wait()
        });
        assert_eq!(task.await.unwrap(), 7);
    }
}
