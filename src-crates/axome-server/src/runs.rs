use crate::pty_stream::RunFanout;
use axome_core::Host;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tokio::sync::{Mutex, OwnedMutexGuard};

/// The table lock protects only lookup/publication. Gates serialize one ID's
/// Host operation with fanout publication or invalidation; weak gates disappear
/// after the last waiter completes. Destructive worktree drains instead hold
/// exclusive Host admission across removal and invalidation.
#[derive(Default)]
pub(crate) struct RunRegistry {
    state: parking_lot::Mutex<RunState>,
}

#[derive(Default)]
struct RunState {
    gates: HashMap<String, Weak<Mutex<()>>>,
    fanouts: HashMap<String, Arc<RunFanout>>,
}

pub(crate) struct RunOperation<'a> {
    registry: &'a RunRegistry,
    run_id: String,
    gate: Arc<Mutex<()>>,
    guard: Option<OwnedMutexGuard<()>>,
}

impl Drop for RunOperation<'_> {
    fn drop(&mut self) {
        self.guard.take();
        let mut runs = self.registry.state.lock();
        // Keep the gate if another request already reserved it. Removing it
        // earlier could let a new start bypass that waiting request.
        if Arc::strong_count(&self.gate) == 1 {
            runs.gates.remove(&self.run_id);
        }
    }
}

impl RunRegistry {
    pub(crate) async fn operation(&self, run_id: &str) -> RunOperation<'_> {
        let gate = {
            let mut runs = self.state.lock();
            if let Some(gate) = runs.gates.get(run_id).and_then(Weak::upgrade) {
                gate
            } else {
                let gate = Arc::new(Mutex::new(()));
                runs.gates.insert(run_id.to_owned(), Arc::downgrade(&gate));
                gate
            }
        };
        let mut operation = RunOperation {
            registry: self,
            run_id: run_id.to_owned(),
            gate,
            guard: None,
        };
        operation.guard = Some(Arc::clone(&operation.gate).lock_owned().await);
        operation
    }

    pub(crate) fn fanout(&self, run_id: &str) -> Option<Arc<RunFanout>> {
        self.state.lock().fanouts.get(run_id).cloned()
    }

    fn publish(&self, run_id: &str) {
        self.state
            .lock()
            .fanouts
            .entry(run_id.to_owned())
            .or_insert_with(|| Arc::new(RunFanout::new()));
    }

    pub(crate) fn publish_if_retained(&self, host: &Host, run_id: &str) {
        if host.pty.run_state(run_id).is_some() {
            self.publish(run_id);
        } else {
            self.invalidate(run_id);
        }
    }

    // Run on a blocking worker: cancelling waits for in-flight PTY I/O.
    pub(crate) fn invalidate(&self, run_id: &str) {
        let removed = self.state.lock().fanouts.remove(run_id);
        if let Some(fanout) = removed {
            fanout.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_future::pending;

    #[tokio::test]
    async fn canceled_waiter_releases_its_run_gate() {
        let runs = RunRegistry::default();
        let held = runs.operation("same").await;
        let mut waiting = Box::pin(runs.operation("same"));
        assert!(pending(&mut waiting).await);
        drop(held);
        drop(waiting);
        assert!(runs.state.lock().gates.is_empty());
    }

    #[tokio::test]
    async fn queued_stop_invalidates_the_started_fanout_before_id_reuse() {
        let runs = Arc::new(RunRegistry::default());
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, resume) = tokio::sync::oneshot::channel();
        let starting = Arc::clone(&runs);
        let start = tokio::spawn(async move {
            let _operation = starting.operation("same").await;
            entered.send(()).unwrap();
            resume.await.unwrap();
            starting.publish("same");
            let fanout = starting.fanout("same").unwrap();
            let (_, cancelled) = fanout.begin().unwrap();
            (fanout, cancelled)
        });
        started.await.unwrap();

        let stopping = Arc::clone(&runs);
        let mut stop = Box::pin(async move {
            let _operation = stopping.operation("same").await;
            stopping.invalidate("same");
        });
        // Poll once while Start holds the gate: Stop is now an actual queued
        // waiter, not merely an RPC sent on a different QUIC stream.
        assert!(pending(&mut stop).await);
        release.send(()).unwrap();
        let (old_fanout, cancelled) = start.await.unwrap();
        stop.await;
        assert!(
            runs.fanout("same").is_none(),
            "stop left a published fanout"
        );
        assert!(*cancelled.borrow());
        assert!(old_fanout.begin().is_none());
        assert!(
            runs.state.lock().gates.is_empty(),
            "run gate survived its last waiter"
        );

        let _replacement = runs.operation("same").await;
        runs.publish("same");
        assert!(
            runs.fanout("same").is_some(),
            "ID reuse lost its new fanout"
        );
    }
}
