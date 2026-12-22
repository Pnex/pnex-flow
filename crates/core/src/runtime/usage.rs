//! Usage per flow: CPU time of all its nodes, function calls and the memory
//! peak of its functions.
//!
//! Every node task runs inside [`measured`], which adds the thread CPU time of
//! each poll to its flow. A node that computes off the task (a JS thread, a
//! child process) reports that time itself with [`report_call`]. A function
//! node also reports its heap with [`report_mem`]. The host drains the
//! counters on its own period. They are keyed by the `ElementId` of the flow.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use crate::runtime::model::ElementId;

/// Counters of one flow since the last [`drain`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub cpu_ns: u64,
    pub calls: u64,
    /// `None` when no memory reading took place in the window.
    pub mem_peak_bytes: Option<u64>,
}

static USAGE: Mutex<Option<HashMap<ElementId, Usage>>> = Mutex::new(None);
/// Poll CPU per flow: one atomic per flow, so a poll never takes a lock.
static POLL_CPU: Mutex<Option<HashMap<ElementId, Arc<AtomicU64>>>> = Mutex::new(None);

fn poll_cell(flow: ElementId) -> Arc<AtomicU64> {
    let mut guard = POLL_CPU.lock().unwrap_or_else(|e| e.into_inner());
    guard.get_or_insert_with(HashMap::new).entry(flow).or_default().clone()
}

/// A future whose poll CPU time is added to its flow.
pub struct Measured<F> {
    cell: Arc<AtomicU64>,
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for Measured<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let start = thread_cpu_ns();
        let out = self.inner.as_mut().poll(cx);
        self.cell.fetch_add(thread_cpu_ns().saturating_sub(start), Ordering::Relaxed);
        out
    }
}

/// Counts the CPU time `fut` spends in its polls under `flow`.
pub fn measured<F: Future>(flow: ElementId, fut: F) -> Measured<F> {
    Measured { cell: poll_cell(flow), inner: Box::pin(fut) }
}

fn with<R>(f: impl FnOnce(&mut HashMap<ElementId, Usage>) -> R) -> R {
    let mut guard = USAGE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// Counts one function call and the `cpu_ns` it spent off the node task
/// (failed calls included).
pub fn report_call(flow: ElementId, cpu_ns: u64) {
    with(|m| {
        let u = m.entry(flow).or_default();
        u.cpu_ns = u.cpu_ns.saturating_add(cpu_ns);
        u.calls += 1;
    });
}

/// Keeps the largest memory reading of the window.
pub fn report_mem(flow: ElementId, bytes: u64) {
    with(|m| {
        let u = m.entry(flow).or_default();
        u.mem_peak_bytes = Some(u.mem_peak_bytes.map_or(bytes, |p| p.max(bytes)));
    });
}

/// Takes the counters and starts a new window. A flow appears when it
/// spent CPU time or made a call.
pub fn drain() -> HashMap<ElementId, Usage> {
    let mut out = with(std::mem::take);
    let cells = POLL_CPU.lock().unwrap_or_else(|e| e.into_inner());
    for (flow, cell) in cells.iter().flatten() {
        let ns = cell.swap(0, Ordering::Relaxed);
        if ns > 0 {
            let u = out.entry(*flow).or_default();
            u.cpu_ns = u.cpu_ns.saturating_add(ns);
        }
    }
    out
}

/// CPU time of the calling thread, in nanoseconds (I/O waits excluded).
#[cfg(unix)]
pub fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain syscall on a valid struct.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } != 0 {
        return 0;
    }
    (ts.tv_sec as u64).saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec as u64)
}

// shortcut: no thread CPU clock outside unix, calls count with 0 ns; add one if the runtime ships on Windows.
#[cfg(not(unix))]
pub fn thread_cpu_ns() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `drain` takes the counters of all flows: the tests that call it run one at a time.
    static DRAIN: Mutex<()> = Mutex::new(());

    #[test]
    fn calls_add_up_memory_keeps_the_peak_and_drain_resets() {
        let _guard = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
        let flow = ElementId::with_u64(0xF10_0007);
        drain();
        report_call(flow, 100);
        report_call(flow, 50);
        report_mem(flow, 10);
        report_mem(flow, 30);
        report_mem(flow, 20);
        let got = drain();
        assert_eq!(got.get(&flow), Some(&Usage { cpu_ns: 150, calls: 2, mem_peak_bytes: Some(30) }));
        assert!(!drain().contains_key(&flow));
    }

    #[cfg(unix)] // no thread CPU clock elsewhere
    #[test]
    fn measured_polls_add_cpu_without_a_call() {
        let _guard = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
        let flow = ElementId::with_u64(0xF10_0008);
        let busy = async {
            let mut x = 0u64;
            for i in 0..2_000_000u64 {
                x = x.wrapping_add(i * i);
            }
            std::hint::black_box(x)
        };
        futures::executor::block_on(measured(flow, busy));
        let u = drain().remove(&flow).expect("usage");
        assert!(u.cpu_ns > 0 && u.calls == 0, "{u:?}");
    }

    #[cfg(unix)] // no thread CPU clock elsewhere
    #[test]
    fn thread_cpu_clock_moves_forward() {
        let a = thread_cpu_ns();
        let mut x = 0u64;
        for i in 0..2_000_000u64 {
            x = x.wrapping_add(i * i);
        }
        std::hint::black_box(x);
        assert!(thread_cpu_ns() > a);
    }
}
