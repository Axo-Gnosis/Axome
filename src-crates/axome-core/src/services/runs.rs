//! Per-host run identity, reattachment, and optional completed-transcript policy.

use crate::errors::ApiError;
use crate::services::completed_runs::{CompletedRun, CompletedRunStore, RunIdentity};
use crate::services::pty::{
    next_attachment, CompletedRunSink, PtyRunState, PtyService, PtyViewSubscriber,
};
use axome_protocol::{pty::CompletedTerminalItem, rpc::RunStatus};
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use tracing::warn;

pub(crate) use axome_protocol::pty::PtyKind as RunKind;

struct RunRecord {
    folder: PathBuf,
    kind: RunKind,
    started_at: i64,
    incarnation: u64,
    archived: bool,
    _gate: Arc<Mutex<()>>,
}

#[derive(Default)]
struct RunState {
    records: HashMap<String, RunRecord>,
    gates: HashMap<String, Weak<Mutex<()>>>,
    next_incarnation: u64,
    completed: Option<Arc<CompletedRunStore>>,
    closed: bool,
}

#[derive(Clone, Default)]
pub(crate) struct RunCoordinator {
    state: Arc<Mutex<RunState>>,
    lifecycle: Arc<RwLock<()>>,
}

pub(crate) struct RunGuard<'a> {
    coordinator: &'a RunCoordinator,
    gate: Option<Arc<Mutex<()>>>,
}

impl RunCoordinator {
    pub(crate) fn with_run<T>(
        &self,
        run_id: &str,
        action: impl FnOnce(&mut RunGuard<'_>) -> T,
    ) -> T {
        let _lifecycle = self.lifecycle.read();
        self.with_run_guard(run_id, action)
    }

    pub(crate) fn with_start<T>(
        &self,
        run_id: &str,
        action: impl FnOnce(&mut RunGuard<'_>) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let _lifecycle = self.lifecycle.read();
        if self.state.lock().closed {
            return Err(ApiError::NotFound("Host is shut down".into()));
        }
        self.with_run_guard(run_id, action)
    }

    fn with_run_guard<T>(&self, run_id: &str, action: impl FnOnce(&mut RunGuard<'_>) -> T) -> T {
        let gate = {
            let mut state = self.state.lock();
            match state.gates.get(run_id).and_then(Weak::upgrade) {
                Some(gate) => gate,
                None => {
                    let gate = Arc::new(Mutex::new(()));
                    state.gates.insert(run_id.to_owned(), Arc::downgrade(&gate));
                    gate
                }
            }
        };
        let _run = gate.lock();
        let result = action(&mut RunGuard {
            coordinator: self,
            gate: Some(Arc::clone(&gate)),
        });
        let mut state = self.state.lock();
        if Arc::strong_count(&gate) == 1 {
            state.gates.remove(run_id);
        }
        result
    }

    // Only whole-Host shutdown takes the lifecycle write lock.
    pub(crate) fn with_exclusive<T>(&self, action: impl FnOnce(&mut RunGuard<'_>) -> T) -> T {
        let _lifecycle = self.lifecycle.write();
        self.state.lock().closed = true;
        action(&mut RunGuard {
            coordinator: self,
            gate: None,
        })
    }

    /// Active terminal descriptors for tracked run IDs, newest first.
    pub(crate) fn describe_active(
        &self,
        run_ids: &[String],
    ) -> Vec<axome_protocol::active_work::ActiveTerminalItem> {
        let state = self.state.lock();
        let mut items: Vec<_> = run_ids
            .iter()
            .filter_map(|id| {
                let record = state.records.get(id)?;
                let folder_path = record.folder.to_string_lossy().into_owned();
                Some(axome_protocol::active_work::ActiveTerminalItem {
                    run_id: id.clone(),
                    folder_path,
                    kind: record.kind.clone(),
                    started_at: record.started_at,
                })
            })
            .collect();
        items.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        items
    }

    /// Finished runs of a folder, newest first: the daemon's archive, else this
    /// host's retained in-memory runs.
    pub(crate) fn completed(
        &self,
        folder: &Path,
        pty: &PtyService,
    ) -> Result<Vec<CompletedTerminalItem>, ApiError> {
        let state = self.state.lock();
        if let Some(store) = state.completed.clone() {
            drop(state);
            return store.list(folder).map_err(ApiError::Internal);
        }
        let mut items: Vec<_> = state
            .records
            .iter()
            .filter(|(_, record)| record.folder == folder)
            .filter_map(|(id, record)| {
                let (finished_at, exit_code) = pty.finished(id)?;
                Some(CompletedTerminalItem {
                    run_id: id.clone(),
                    folder_path: record.folder.to_string_lossy().into_owned(),
                    kind: record.kind.clone(),
                    finished_at,
                    exit_code,
                    output_available: true,
                })
            })
            .collect();
        items.sort_by(|a, b| b.finished_at.cmp(&a.finished_at));
        Ok(items)
    }

    /// Includes archived runs even if the coordinator no longer has a record.
    pub(crate) fn ids_in_roots(&self, roots: &[PathBuf]) -> Result<HashSet<String>, ApiError> {
        let (mut ids, store) = {
            let state = self.state.lock();
            let ids = state
                .records
                .iter()
                .filter(|(_, run)| roots.iter().any(|root| run.folder.starts_with(root)))
                .map(|(id, _)| id.clone())
                .collect::<HashSet<_>>();
            (ids, state.completed.clone())
        };
        if let Some(store) = store {
            ids.extend(store.ids_in_roots(roots).map_err(ApiError::Internal)?);
        }
        Ok(ids)
    }

    /// Set once, before daemon runs start. Desktop hosts leave transcripts in memory.
    pub(crate) fn configure_completed_runs(&self, store: Arc<CompletedRunStore>) {
        let mut state = self.state.lock();
        assert!(
            state.records.is_empty() && state.completed.is_none(),
            "completed-run policy must be configured before starts"
        );
        state.completed = Some(store);
    }

    pub(crate) fn status(&self, run_id: &str, pty: &PtyService) -> Result<RunStatus, ApiError> {
        let store = self.state.lock().completed.clone();
        self.with_run(run_id, |_| {
            let exited = match pty.run_state(run_id) {
                Some(PtyRunState::Live) => {
                    return Ok(RunStatus {
                        live: true,
                        exited: None,
                    })
                }
                Some(PtyRunState::Completed(code)) => Some(code),
                None => store.as_ref().map_or(Ok(None), |store| {
                    store.exit_status(run_id).map_err(ApiError::Internal)
                })?,
            };
            Ok(RunStatus {
                live: false,
                exited,
            })
        })
    }
}

impl RunGuard<'_> {
    pub(crate) fn clear(&mut self) {
        let mut state = self.coordinator.state.lock();
        state.records.clear();
        state.gates.retain(|_, gate| gate.strong_count() > 0);
    }

    fn store(&self) -> Option<Arc<CompletedRunStore>> {
        self.coordinator.state.lock().completed.clone()
    }

    fn identity(&self, run_id: &str, pty: &PtyService) -> Result<Option<RunIdentity>, ApiError> {
        let record = self
            .coordinator
            .state
            .lock()
            .records
            .get(run_id)
            .map(|run| RunIdentity {
                folder: run.folder.clone(),
                kind: run.kind.clone(),
            });
        if record.is_some() {
            return Ok(record);
        }
        if pty.run_state(run_id).is_some() {
            return Err(conflict(run_id));
        }
        if let Some(store) = self.store() {
            let identity = store.identity(run_id).map_err(ApiError::Internal)?;
            if identity.is_none()
                && store
                    .exit_status(run_id)
                    .map_err(ApiError::Internal)?
                    .is_some()
            {
                return Err(ApiError::NotFound(format!(
                    "Run {run_id} has no verifiable identity"
                )));
            }
            return Ok(identity);
        }
        Ok(None)
    }

    fn existing(
        &self,
        run_id: &str,
        expected: &RunIdentity,
        pty: &PtyService,
    ) -> Result<bool, ApiError> {
        match self.identity(run_id, pty)? {
            Some(identity) if &identity == expected => Ok(true),
            Some(_) => Err(conflict(run_id)),
            None => Ok(false),
        }
    }

    pub(crate) fn reuse(
        &self,
        run_id: &str,
        expected: &RunIdentity,
        pty: &PtyService,
        subscriber: Option<&PtyViewSubscriber>,
        cols: u16,
        rows: u16,
    ) -> Result<Option<Option<u64>>, ApiError> {
        if !self.existing(run_id, expected, pty)? {
            return Ok(None);
        }
        if let Some(subscriber) = subscriber {
            if subscriber.view.window.is_revoked() {
                return Ok(Some(None));
            }
            return self
                .attach_view(run_id, expected, pty, subscriber, cols, rows)
                .map(|token| Some(Some(token)));
        }
        if pty.run_state(run_id).is_some()
            || self.store().map_or(Ok(false), |store| {
                store
                    .exit_status(run_id)
                    .map(|status| status.is_some())
                    .map_err(ApiError::Internal)
            })?
        {
            Ok(Some(None))
        } else {
            Err(unavailable(run_id))
        }
    }

    pub(crate) fn attach_view(
        &self,
        run_id: &str,
        expected: &RunIdentity,
        pty: &PtyService,
        subscriber: &PtyViewSubscriber,
        cols: u16,
        rows: u16,
    ) -> Result<u64, ApiError> {
        if subscriber.view.window.is_revoked() || !self.existing(run_id, expected, pty)? {
            return Err(unavailable(run_id));
        }
        if pty.run_state(run_id).is_some() {
            match pty.attach_view(run_id, subscriber.clone(), cols, rows) {
                Ok(token) => return Ok(token),
                Err(error) if pty.run_state(run_id).is_some() => return Err(ApiError::Pty(error)),
                Err(_) => {} // The live entry may have moved to the archive.
            }
        }
        let completed = self.archive(run_id, expected)?;
        for frame in completed.replay(subscriber.cursor) {
            (subscriber.sink)(frame).map_err(ApiError::Pty)?;
        }
        Ok(next_attachment()) // The replay is finite; there is no live subscription to release.
    }

    pub(crate) fn archive(
        &self,
        run_id: &str,
        expected: &RunIdentity,
    ) -> Result<CompletedRun, ApiError> {
        let archived = self.store().map_or(Ok(None), |store| {
            store.get(run_id).map_err(ApiError::Internal)
        })?;
        match archived {
            Some(run) if run.identity.as_ref() == Some(expected) => Ok(run),
            Some(run) if run.identity.is_some() => Err(conflict(run_id)),
            Some(_) => Err(unavailable(run_id)),
            // Pruning keeps the run and its exit but not its output.
            None if self.store().is_some_and(|store| {
                store
                    .exit_status(run_id)
                    .is_ok_and(|status| status.is_some())
            }) =>
            {
                Err(ApiError::NotFound("Terminal output expired".into()))
            }
            None => Err(unavailable(run_id)),
        }
    }

    pub(crate) fn check_attach(
        &self,
        run_id: &str,
        expected: &RunIdentity,
        pty: &PtyService,
    ) -> Result<(), ApiError> {
        if self.existing(run_id, expected, pty)? {
            Ok(())
        } else {
            Err(unavailable(run_id))
        }
    }

    /// Reserve before spawning; a very short-lived child may exit while spawn returns.
    pub(crate) fn reserve(
        &mut self,
        run_id: &str,
        folder: PathBuf,
        kind: RunKind,
    ) -> Option<CompletedRunSink> {
        let identity = RunIdentity {
            folder: folder.clone(),
            kind: kind.clone(),
        };
        let mut state = self.coordinator.state.lock();
        state.next_incarnation += 1;
        let incarnation = state.next_incarnation;
        state.records.insert(
            run_id.to_owned(),
            RunRecord {
                folder,
                kind,
                started_at: chrono::Utc::now().timestamp_millis(),
                incarnation,
                archived: false,
                _gate: Arc::clone(
                    self.gate
                        .as_ref()
                        .expect("reservation requires a run guard"),
                ),
            },
        );
        let coordinator = self.coordinator.clone();
        state.completed.clone().map(|store| {
            Arc::new(move |mut run: CompletedRun| {
                run.identity = Some(identity.clone());
                let pruned = coordinator.with_run(&run.run_id, |_| {
                    if coordinator
                        .state
                        .lock()
                        .records
                        .get(&run.run_id)
                        .is_none_or(|record| record.incarnation != incarnation)
                    {
                        return Vec::new();
                    }
                    let mut pruned = Vec::new();
                    if let Err(error) = store.put(&run, |removed| {
                        coordinator
                            .state
                            .lock()
                            .records
                            .get_mut(&run.run_id)
                            .expect("incarnation checked under run guard")
                            .archived = true;
                        pruned.extend_from_slice(removed);
                    }) {
                        warn!("Failed to archive completed run {}: {error}", run.run_id);
                    }
                    pruned
                });
                // Pruning another ID's metadata must take that ID's gate, but
                // never while holding this run's gate or the archive write lock.
                // An archived identity stays readable from the store.
                for id in pruned {
                    coordinator.with_run(&id, |_| {
                        let mut state = coordinator.state.lock();
                        if state.records.get(&id).is_some_and(|record| record.archived) {
                            state.records.remove(&id);
                        }
                    });
                }
            }) as CompletedRunSink
        })
    }

    pub(crate) fn abort(&mut self, run_id: &str) {
        self.coordinator.state.lock().records.remove(run_id);
    }

    /// End a live process and keep the run as finished. A finished run is unchanged.
    pub(crate) fn finish(
        &mut self,
        run_id: &str,
        expected: &RunIdentity,
        pty: &PtyService,
    ) -> Result<(), ApiError> {
        if !self.existing(run_id, expected, pty)? {
            return Err(unavailable(run_id));
        }
        if pty.run_state(run_id) == Some(PtyRunState::Live) {
            pty.finish(run_id).map_err(ApiError::Pty)?;
        }
        Ok(())
    }

    /// Kill a live run and discard its record and output. A missing run is
    /// already closed; returns whether a run was removed.
    pub(crate) fn close(
        &mut self,
        run_id: &str,
        expected: &RunIdentity,
        pty: &PtyService,
    ) -> Result<bool, ApiError> {
        if !self.existing(run_id, expected, pty)? {
            return Ok(false);
        }
        pty.kill(run_id).map_err(ApiError::Pty)?;
        // Finalize only after archive cleanup. Until then, the record still
        // authorizes retry even if the PTY has already been reaped.
        self.release(run_id)?;
        Ok(true)
    }

    pub(crate) fn release(&mut self, run_id: &str) -> Result<bool, ApiError> {
        // Archive publication takes the same run gate; don't hold the metadata
        // lock during database I/O or drop identity on a failed delete.
        let archive_removed = match self.store() {
            Some(store) => store.delete(run_id).map_err(|error| {
                ApiError::Database(format!("delete completed run {run_id}: {error}"))
            })?,
            None => false,
        };
        let record_removed = self
            .coordinator
            .state
            .lock()
            .records
            .remove(run_id)
            .is_some();
        Ok(record_removed || archive_removed)
    }
}

fn conflict(run_id: &str) -> ApiError {
    ApiError::InvalidArgument(format!(
        "run id is already bound to different metadata: {run_id}"
    ))
}

fn unavailable(run_id: &str) -> ApiError {
    ApiError::NotFound(format!("No attachable terminal run: {run_id}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventSink;
    use crate::events::HostEvent;
    use crate::host::{Host, PtyStreamAttachment};
    use crate::services::pty::{PtyView, PtyWindow};
    use axome_protocol::pty::PtyEvent;
    use axome_protocol::pty::PtyReplay;
    use axome_protocol::rpc::PtyCursor;
    use std::fs;
    use std::time::{Duration, Instant};

    struct Fixture {
        host: Arc<Host>,
        folder: PathBuf,
    }

    impl Fixture {
        fn new(command: &str) -> Self {
            Self::with_events(command, Arc::new(|_| Ok(())))
        }

        fn with_events(command: &str, events: crate::events::EventSink<HostEvent>) -> Self {
            let folder =
                std::env::temp_dir().join(format!("axome-run-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(folder.join(".axome")).unwrap();
            fs::write(folder.join(".axome/tasks.jsonc"), serde_json::json!({
                "version": 1,
                "tasks": [{ "id": "once", "label": "Once", "command": command, "singleton": true }]
            }).to_string()).unwrap();
            let host = Arc::new(
                Host::new(
                    crate::HostOptions::new(crate::HostDirs::under(&folder), "test.db"),
                    events,
                )
                .unwrap(),
            );
            Self { host, folder }
        }

        fn path(&self) -> String {
            self.folder.to_string_lossy().into_owned()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.host.shutdown();
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    fn view(window: PtyWindow, sink: EventSink<PtyReplay>) -> PtyViewSubscriber {
        PtyViewSubscriber {
            view: PtyView {
                window,
                id: "terminal".into(),
            },
            cursor: PtyCursor::default(),
            sink,
        }
    }

    fn subscriber() -> PtyViewSubscriber {
        view(PtyWindow::new("window".into()), Arc::new(|_| Ok(())))
    }

    fn task() -> RunKind {
        RunKind::Task {
            task_id: "once".into(),
        }
    }

    fn shell() -> RunKind {
        RunKind::Shell { preset: None }
    }

    fn archived(
        host: &Host,
        id: &str,
        folder: &str,
        kind: RunKind,
    ) -> Result<CompletedRun, ApiError> {
        match host.pty_attach_stream(
            id,
            folder,
            kind,
            Arc::new(|_| Ok(())),
            PtyCursor::default(),
        )? {
            PtyStreamAttachment::Archived(run) => Ok(run),
            PtyStreamAttachment::Live(_) => panic!("expected an archived run"),
        }
    }

    fn close(host: &Host, id: &str, folder: String, kind: RunKind) -> Result<(), ApiError> {
        host.terminal_action(
            folder,
            id.into(),
            kind,
            axome_protocol::pty::TerminalAction::Close,
        )
    }

    fn wait_until(mut predicate: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !predicate() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for process output"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn active_work_notification_refetches_committed_terminal_liveness() {
        use std::sync::{mpsc, OnceLock};

        let source = Arc::new(OnceLock::<Weak<Host>>::new());
        let requery = Arc::clone(&source);
        let (send, notifications) = mpsc::channel();
        let fixture = Fixture::with_events(
            "exec sleep 60",
            Arc::new(move |event| {
                if matches!(event, HostEvent::ActiveWorkChanged) {
                    let Some(host) = requery.get().and_then(Weak::upgrade) else {
                        return Ok(());
                    };
                    send.send(
                        host.active_work_list()
                            .unwrap()
                            .terminals
                            .into_iter()
                            .map(|row| row.run_id)
                            .collect::<Vec<_>>(),
                    )
                    .map_err(|error| error.to_string())?;
                }
                Ok(())
            }),
        );
        let host = &fixture.host;
        source.set(Arc::downgrade(host)).unwrap();
        let observed = || notifications.recv_timeout(Duration::from_secs(5)).unwrap();
        let no_signal = || assert_eq!(notifications.try_recv(), Err(mpsc::TryRecvError::Empty));
        let folder = fixture.path();
        fs::write(
            fixture.folder.join(".axome/settings.jsonc"),
            serde_json::json!({
                "shell": { "presets": {
                    "bad": { "command": fixture.folder.join("absent-shell") },
                    "exit": { "command": "/bin/sh", "args": ["-c", "exit 0"] },
                    "task": { "command": "/bin/sh" }
                } }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(fixture.folder.join(".axome/tasks.jsonc"), serde_json::json!({
            "version": 1,
            "tasks": [{ "id": "once", "label": "Once", "command": "exec sleep 60", "singleton": true, "shell": "task" }]
        }).to_string()).unwrap();
        let launch_shell = |id: &str, preset: &str| {
            host.shell_start(id.into(), folder.clone(), Some(preset.into()), 80, 24, None)
        };
        assert!(matches!(
            launch_shell("failed", "bad"),
            Err(ApiError::RunLaunchRejected(_))
        ));
        no_signal();

        launch_shell("natural", "exit").unwrap();
        assert_eq!(observed(), ["natural"]);
        assert!(observed().is_empty());
        host.discard_run("natural").unwrap(); // Completed-only eviction.
        no_signal();

        let sub = subscriber();
        let window = sub.view.window.clone();
        let start = |id: &str, sub| {
            host.tasks_start(id.into(), folder.clone(), "once".into(), None, 80, 24, sub)
                .unwrap()
        };
        let token = start("stopped", Some(sub)).unwrap();
        assert_eq!(observed(), ["stopped"]);
        assert!(host
            .pty
            .detach_view("stopped", window.label(), token)
            .unwrap());
        host.release_window(&window);
        assert_eq!(
            host.active_work_list().unwrap().terminals[0].run_id,
            "stopped"
        );
        no_signal();
        close(host, "stopped", folder.clone(), task()).unwrap();
        assert!(observed().is_empty());
        no_signal();

        // Hold natural finalization before it can complete the stream. Only the
        // drain's fence/removal can publish the disappearance while it is blocked.
        let (exiting, exit_entered) = mpsc::channel();
        let (release_exit, continue_exit) = mpsc::channel();
        let root = fixture.folder.canonicalize().unwrap();
        host.runs
            .with_start("drained", |runs| {
                let completed = runs.reserve("drained", root.clone(), shell());
                host.pty.spawn(
                    "drained".into(),
                    &root,
                    "/bin/sh",
                    &["-c", "exit 0"],
                    None,
                    None,
                    80,
                    24,
                    None,
                    Some(Box::new(move |_, _| {
                        exiting.send(()).unwrap();
                        let _ = continue_exit.recv_timeout(Duration::from_secs(5));
                    })),
                    completed,
                )
            })
            .unwrap();
        assert_eq!(observed(), ["drained"]);
        exit_entered.recv_timeout(Duration::from_secs(5)).unwrap();
        {
            let _writer = host.admission.blocking_write();
            let (removed, outcome) = host.drain_worktree_roots(std::slice::from_ref(&folder));
            outcome.unwrap();
            assert_eq!(removed, HashSet::from(["drained".into()]));
        }
        assert!(observed().is_empty());
        release_exit.send(()).unwrap();

        start("shutdown", None);
        assert_eq!(observed(), ["shutdown"]);
        assert_eq!(host.shutdown().0, 1);
        assert!(observed().is_empty());
        no_signal();
    }

    #[cfg(unix)]
    #[test]
    fn task_with_shell_preset_runs_startup_then_command() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new("echo $A");
        let script = fixture.folder.join("record-shell");
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > argv\nprintf '%s' \"$A\" > env\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            fixture.folder.join(".axome/settings.jsonc"),
            serde_json::json!({
                "shell": {
                    "extraArgs": ["--base"],
                    "presets": {
                        "dev": {
                            "command": script.to_string_lossy(),
                            "args": ["--preset"],
                            "env": { "A": "preset" },
                            "startup": "export A=1"
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            fixture.folder.join(".axome/tasks.jsonc"),
            serde_json::json!({
                "version": 1,
                "tasks": [{
                    "id": "once", "label": "Once", "command": "echo $A",
                    "shell": "dev", "env": { "A": "task" }
                }]
            })
            .to_string(),
        )
        .unwrap();
        fixture
            .host
            .tasks_start(
                "preset-task".into(),
                fixture.path(),
                "once".into(),
                None,
                80,
                24,
                None,
            )
            .unwrap();
        wait_until(|| {
            fixture
                .host
                .run_status("preset-task")
                .unwrap()
                .exited
                .is_some()
        });
        assert_eq!(
            fs::read(fixture.folder.join("argv")).unwrap(),
            b"--base\0--preset\0-c\0export A=1\necho $A\0"
        );
        assert_eq!(fs::read(fixture.folder.join("env")).unwrap(), b"task");
    }

    #[cfg(unix)]
    #[test]
    fn worktree_drain_uses_project_registration_not_task_cwd_or_attachment() {
        let project = Fixture::new("sh -c 'echo $$ > project.pid; exec sleep 60'");
        let unrelated = Fixture::new("sh -c 'echo $$ > unrelated.pid; exec sleep 60'");
        fs::write(
            project.folder.join(".axome/tasks.jsonc"),
            serde_json::json!({
                "version": 1,
                "tasks": [{
                    "id": "once", "label": "Once",
                    "command": "sh -c 'echo $$ > project.pid; exec sleep 60'",
                    "cwd": unrelated.path(), "singleton": true
                }]
            })
            .to_string(),
        )
        .unwrap();
        for (id, folder) in [("project", project.path()), ("unrelated", unrelated.path())] {
            project
                .host
                .tasks_start(id.into(), folder, "once".into(), None, 80, 24, None)
                .unwrap();
        }
        wait_until(|| {
            unrelated.folder.join("project.pid").is_file()
                && unrelated.folder.join("unrelated.pid").is_file()
        });
        let project_pid: i32 = fs::read_to_string(unrelated.folder.join("project.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let unrelated_pid: i32 = fs::read_to_string(unrelated.folder.join("unrelated.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        // Ordinary folder release must not acquire explicit-stop semantics.
        project.host.release_folder(&project.folder);
        assert!(project.host.run_status("project").unwrap().live);
        let writer = project.host.admission.blocking_write();
        let (removed, outcome) = project.host.drain_worktree_roots(&[project.path()]);
        outcome.unwrap();
        assert_eq!(removed, HashSet::from(["project".into()]));
        drop(writer);

        assert_eq!(unsafe { libc::kill(project_pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        assert!(project
            .host
            .runs
            .describe_active(&["project".into()])
            .is_empty());
        assert!(project.host.run_status("unrelated").unwrap().live);
        assert_eq!(unsafe { libc::kill(unrelated_pid, 0) }, 0);
        // A project singleton stopped by the barrier must release its lease.
        project
            .host
            .tasks_start(
                "project-again".into(),
                project.path(),
                "once".into(),
                None,
                80,
                24,
                None,
            )
            .unwrap();
        close(&project.host, "project-again", project.path(), task()).unwrap();
        close(&project.host, "unrelated", unrelated.path(), task()).unwrap();
        assert_eq!(unsafe { libc::kill(unrelated_pid, 0) }, -1);
    }

    #[test]
    fn worktree_drain_retires_archive_only_runs_after_successful_os_wait() {
        let fixture = Fixture::new("printf archived");
        fixture
            .host
            .configure_completed_runs(Arc::new(CompletedRunStore::new(
                Arc::clone(&fixture.host.db),
                2,
                chrono::Duration::days(7),
            )));
        fixture
            .host
            .tasks_start(
                "archived".into(),
                fixture.path(),
                "once".into(),
                None,
                80,
                24,
                None,
            )
            .unwrap();
        wait_until(|| {
            fixture.host.pty.run_state("archived").is_none()
                && archived(&fixture.host, "archived", &fixture.path(), task()).is_ok()
        });
        // Also cover a transcript from a previous daemon: it has no record
        // in this coordinator and can only be discovered through its archive.
        let store = fixture.host.runs.state.lock().completed.clone().unwrap();
        let mut stored = store.get("archived").unwrap().unwrap();
        stored.run_id = "persisted".into();
        store.put(&stored, |_| {}).unwrap();
        assert!(archived(&fixture.host, "persisted", &fixture.path(), task()).is_ok());

        let writer = fixture.host.admission.blocking_write();
        let (removed, outcome) = fixture.host.drain_worktree_roots(&[fixture.path()]);
        outcome.unwrap();
        assert_eq!(
            removed,
            HashSet::from(["archived".into(), "persisted".into()])
        );
        drop(writer);
        assert!(fixture
            .host
            .runs
            .describe_active(&["archived".into()])
            .is_empty());
        assert!(archived(&fixture.host, "archived", &fixture.path(), task()).is_err());
        assert!(archived(&fixture.host, "persisted", &fixture.path(), task()).is_err());
    }

    #[test]
    fn attach_is_non_spawning_and_checks_live_identity() {
        let fixture = Fixture::new("printf x >> task-count; exec sleep 60");
        let other = Fixture::new("true");
        fs::write(fixture.folder.join(".axome/settings.jsonc"), serde_json::json!({
            "shell": { "binaryPathOverride": "/bin/sh", "extraArgs": ["-c", "printf x >> shell-count; exec sleep 60"] }
        }).to_string()).unwrap();
        let host = &fixture.host;
        for (kind, wrong_identity, count) in [
            (
                task(),
                RunKind::Task {
                    task_id: "other".into(),
                },
                "task-count",
            ),
            (
                shell(),
                RunKind::Shell {
                    preset: Some("other".into()),
                },
                "shell-count",
            ),
        ] {
            let attach = |folder: String, kind| {
                host.pty_attach_view("run", &folder, kind, 80, 24, subscriber())
            };
            assert!(matches!(
                attach(fixture.path(), kind.clone()),
                Err(ApiError::NotFound(_))
            ));
            assert!(host.pty.live_run_ids().is_empty());
            assert!(!fixture.folder.join(count).exists());
            match kind {
                RunKind::Shell { .. } => {
                    host.shell_start("run".into(), fixture.path(), None, 80, 24, None)
                }
                RunKind::Task { .. } => host.tasks_start(
                    "run".into(),
                    fixture.path(),
                    "once".into(),
                    None,
                    80,
                    24,
                    None,
                ),
            }
            .unwrap();
            wait_until(|| fs::read(fixture.folder.join(count)).is_ok_and(|bytes| bytes == b"x"));
            assert!(matches!(
                attach(other.path(), kind.clone()),
                Err(ApiError::InvalidArgument(_))
            ));
            assert!(matches!(
                attach(fixture.path(), wrong_identity),
                Err(ApiError::InvalidArgument(_))
            ));
            attach(fixture.path(), kind.clone()).unwrap();
            close(host, "run", fixture.path(), kind.clone()).unwrap();
            assert!(matches!(
                attach(fixture.path(), kind),
                Err(ApiError::NotFound(_))
            ));
            assert!(host.pty.live_run_ids().is_empty());
            assert_eq!(fs::read(fixture.folder.join(count)).unwrap(), b"x");
        }
    }

    #[test]
    fn completed_local_task_replays_exit_without_respawn() {
        let fixture = Fixture::new("printf x >> count; printf retained-tail");
        let folder = fixture.path();
        fixture
            .host
            .tasks_start(
                "run".into(),
                folder.clone(),
                "once".into(),
                None,
                80,
                24,
                None,
            )
            .unwrap();
        wait_until(|| fixture.host.run_status("run").unwrap().exited.is_some());
        let output = Arc::new(Mutex::new(Vec::new()));
        let seen_output = Arc::clone(&output);
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen_events = Arc::clone(&events);
        let subscriber = Arc::new(move |frame| {
            match frame {
                PtyReplay::Output { bytes, .. } => seen_output.lock().extend(bytes),
                PtyReplay::Event { event, .. } => seen_events.lock().push(event),
                _ => {}
            }
            Ok(())
        });
        fixture
            .host
            .pty_attach_view(
                "run",
                &folder,
                task(),
                80,
                24,
                view(PtyWindow::new("window".into()), subscriber),
            )
            .unwrap();
        assert!(String::from_utf8_lossy(&output.lock()).contains("retained-tail"));
        assert!(events
            .lock()
            .iter()
            .any(|event| matches!(event, PtyEvent::Exit { .. })));
        assert_eq!(fs::read(fixture.folder.join("count")).unwrap(), b"x");
        close(&fixture.host, "run", fixture.path(), task()).unwrap();
        assert!(fixture.host.run_status("run").unwrap().exited.is_none());
    }
    #[test]
    fn concurrent_task_starts_share_one_process() {
        let fixture = Fixture::new("printf x >> count; sleep 30");
        let folder = fixture.path();
        std::thread::scope(|scope| {
            let starts: Vec<_> = (0..2)
                .map(|_| {
                    let folder = folder.clone();
                    let host = &fixture.host;
                    scope.spawn(move || {
                        host.tasks_start("race".into(), folder, "once".into(), None, 80, 24, None)
                    })
                })
                .collect();
            for start in starts {
                start.join().unwrap().unwrap();
            }
        });
        wait_until(|| fs::read(fixture.folder.join("count")).is_ok_and(|bytes| bytes == b"x"));
        assert_eq!(fs::read(fixture.folder.join("count")).unwrap(), b"x");
        close(&fixture.host, "race", fixture.path(), task()).unwrap();
    }

    #[tokio::test]
    async fn discard_run_clears_record_before_same_id_restart() {
        let fixture = Fixture::new("true");
        fs::write(
            fixture.folder.join(".axome/settings.jsonc"),
            serde_json::json!({
                "shell": {
                    "binaryPathOverride": "/bin/sh",
                    "extraArgs": ["-c", "printf output; printf x >> spawned; exec sleep 30"]
                }
            })
            .to_string(),
        )
        .unwrap();
        let host = &fixture.host;
        let start = || host.shell_start("discarded".into(), fixture.path(), None, 80, 24, None);
        start().unwrap();
        wait_until(|| fs::read(fixture.folder.join("spawned")).is_ok_and(|bytes| bytes == b"x"));
        assert!(host.run_status("discarded").unwrap().live);
        assert!(host.runs.state.lock().records.contains_key("discarded"));
        let run_cursor = || host.pty.cursor("discarded").unwrap().unwrap();
        wait_until(|| run_cursor().output_offset == 6);
        let old_cursor = run_cursor();

        host.discard_run("discarded").unwrap();
        let status = host.run_status("discarded").unwrap();
        assert!(!status.live);
        assert_eq!(status.exited, None);
        assert!(!host.runs.state.lock().records.contains_key("discarded"));

        start().expect("discarded id must spawn, not reuse a missing transcript");
        wait_until(|| fs::read(fixture.folder.join("spawned")).is_ok_and(|bytes| bytes == b"xx"));
        assert!(host.run_status("discarded").unwrap().live);
        wait_until(|| run_cursor().output_offset == old_cursor.output_offset);
        let new_cursor = run_cursor();
        assert_ne!(new_cursor.incarnation, old_cursor.incarnation);

        let delivered = Arc::new(Mutex::new(Vec::new()));
        let frames = Arc::clone(&delivered);
        let mut subscriber = view(
            PtyWindow::new("window".into()),
            Arc::new(move |frame| {
                frames.lock().push(frame);
                Ok(())
            }),
        );
        subscriber.cursor = old_cursor;
        host.pty_attach_view("discarded", &fixture.path(), shell(), 80, 24, subscriber)
            .unwrap();
        assert!(matches!(
            delivered.lock().as_slice(),
            [PtyReplay::Reset { cursor, lost_bytes: 0 },
             PtyReplay::Event { sequence: 1, event: PtyEvent::Started { .. } },
             PtyReplay::Output { start_offset: 0, bytes },
             PtyReplay::Event { sequence: 1, event: PtyEvent::Synced { exited: false, .. } }]
             if cursor.incarnation == new_cursor.incarnation && cursor.output_offset == 0
                && cursor.event_sequence == 0 && bytes == b"output"
        ));
        host.discard_run("discarded").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn native_views_share_shell_and_task_until_host_shutdown() {
        let command = r#"stty -echo; printf 'ready\n'; while IFS= read -r line; do printf 'received:%s ' "$line"; stty size; done"#;
        let fixture = Fixture::new(command);
        fs::write(
            fixture.folder.join(".axome/settings.jsonc"),
            serde_json::json!({
                "shell": { "presets": {
                    "shell-test": { "command": "/bin/sh", "args": ["-c", command] },
                    "task-test": { "command": "/bin/sh" }
                } }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(fixture.folder.join(".axome/tasks.jsonc"), serde_json::json!({
            "version": 1, "tasks": [{ "id": "once", "label": "Once", "command": command, "shell": "task-test" }]
        }).to_string()).unwrap();
        let host = &fixture.host;
        let mut pids = Vec::new();
        for (id, kind) in [
            (
                "shell",
                RunKind::Shell {
                    preset: Some("shell-test".into()),
                },
            ),
            ("task", task()),
        ] {
            let first = PtyWindow::new("first".into());
            let second = PtyWindow::new("second".into());
            let collect = |window| {
                let output = Arc::new(Mutex::new(Vec::new()));
                let seen = Arc::clone(&output);
                let events = Arc::new(Mutex::new(Vec::new()));
                let lifecycle = Arc::clone(&events);
                let subscriber = view(
                    window,
                    Arc::new(move |frame| {
                        match frame {
                            PtyReplay::Output { bytes, .. } => seen.lock().extend(bytes),
                            PtyReplay::Event { event, .. } => lifecycle.lock().push(event),
                            _ => {}
                        }
                        Ok(())
                    }),
                );
                (subscriber, output, events)
            };
            let (first_view, a_output, a_events) = collect(first.clone());
            let a = match &kind {
                RunKind::Shell { preset } => host.shell_start(
                    id.into(),
                    fixture.path(),
                    preset.clone(),
                    80,
                    24,
                    Some(first_view),
                ),
                RunKind::Task { .. } => host.tasks_start(
                    id.into(),
                    fixture.path(),
                    "once".into(),
                    None,
                    80,
                    24,
                    Some(first_view),
                ),
            }
            .unwrap()
            .expect("start token");
            let saw = |output: &Mutex<Vec<u8>>, text: &str| {
                String::from_utf8_lossy(&output.lock()).contains(text)
            };
            wait_until(|| saw(&a_output, "ready"));
            let (second_view, b_output, b_events) = collect(second.clone());
            let b = host
                .pty_attach_view(id, &fixture.path(), kind.clone(), 90, 30, second_view)
                .unwrap();
            let started = |events: &Mutex<Vec<PtyEvent>>| {
                events
                    .lock()
                    .iter()
                    .find_map(|event| {
                        if let PtyEvent::Started { pid, .. } = event {
                            *pid
                        } else {
                            None
                        }
                    })
                    .unwrap()
            };
            let pid = started(&a_events);
            assert_eq!(pid, started(&b_events));
            pids.push(pid);
            assert!(saw(&b_output, "ready"));
            assert!(matches!(
                b_events.lock().last(),
                Some(PtyEvent::Synced { .. })
            ));
            let backend = |token, owner| host.pty.attachment_backend(id, token, Some(owner));
            backend(a, "first").unwrap().resize(100, 40).unwrap();
            backend(b, "second").unwrap().resize(110, 50).unwrap();
            backend(a, "first").unwrap().write(b"from-first\n").unwrap();
            wait_until(|| saw(&b_output, "received:from-first 50 110"));
            backend(a, "first").unwrap().resize(120, 60).unwrap();
            backend(b, "second")
                .unwrap()
                .write(b"from-second\n")
                .unwrap();
            for output in [&a_output, &b_output] {
                wait_until(|| saw(output, "received:from-second 60 120"));
                let output = output.lock();
                let text = String::from_utf8_lossy(&output);
                assert!(text.find("ready").unwrap() < text.find("received:from-first").unwrap());
                assert!(
                    text.find("received:from-first").unwrap()
                        < text.find("received:from-second").unwrap()
                );
            }
            host.release_window(&first);
            assert!(backend(a, "first").is_err());
            assert!(host
                .pty_attach_view(id, &fixture.path(), kind, 80, 24, collect(first).0)
                .is_err());
            backend(b, "second")
                .unwrap()
                .write(b"still-running\n")
                .unwrap();
            wait_until(|| saw(&b_output, "received:still-running"));
            assert!(!saw(&a_output, "still-running"));
            assert!(host.run_status(id).unwrap().live);
        }
        assert_eq!(host.shutdown().0, 2);
        for pid in pids {
            assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    }

    #[test]
    fn stalled_start_does_not_block_other_runs_and_same_run_stop_waits() {
        let fixture = Fixture::new("true");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let subscriber = Arc::new(move |frame| {
            if matches!(
                frame,
                PtyReplay::Event {
                    event: PtyEvent::Started { .. },
                    ..
                }
            ) {
                entered_tx.send(()).unwrap();
                release_rx
                    .lock()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
            Ok(())
        });
        std::thread::scope(|scope| {
            let host = &fixture.host;
            let folder = fixture.path();
            let start = scope.spawn(move || {
                host.shell_start(
                    "slow".into(),
                    folder,
                    None,
                    80,
                    24,
                    Some(view(PtyWindow::new("window".into()), subscriber)),
                )
            });
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let (stopped_tx, stopped_rx) = std::sync::mpsc::channel();
            let folder = fixture.path();
            scope.spawn(move || {
                let result = close(host, "slow", folder, shell());
                stopped_tx.send(result).unwrap();
            });
            let (other_tx, other_rx) = std::sync::mpsc::channel();
            let folder = fixture.path();
            scope.spawn(move || {
                let result = host.shell_start("other".into(), folder, None, 80, 24, None);
                other_tx.send(result).unwrap();
            });
            let other = other_rx.recv_timeout(Duration::from_secs(2));
            let stopped_early = stopped_rx.try_recv().is_ok();
            release_tx.send(()).unwrap();
            start.join().unwrap().unwrap();
            assert!(!stopped_early, "Stop must wait for the same run's startup");
            other.expect("unrelated startup blocked").unwrap();
            stopped_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
        });
        assert!(!fixture.host.run_status("slow").unwrap().live);
        assert!(fixture.host.run_status("other").unwrap().live);
    }

    #[test]
    fn queued_start_cannot_spawn_after_shutdown() {
        let fixture = Fixture::new("printf x >> count");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
            });
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let host = Arc::clone(&fixture.host);
            let folder = fixture.path();
            let queued = tokio::task::spawn_blocking(move || {
                host.tasks_start("queued".into(), folder, "once".into(), None, 80, 24, None)
            });
            fixture.host.shutdown();
            let _ = release_tx.send(());
            blocker.await.unwrap();
            assert!(matches!(queued.await.unwrap(), Err(ApiError::NotFound(_))));
            assert!(!fixture.folder.join("count").exists());
            assert!(fixture
                .host
                .tasks
                .register_singleton(fixture.folder.clone(), "once".into(), "probe".into(),)
                .is_ok());
            fixture.host.tasks.release_singleton_by_run_id("probe");
        });
    }

    #[test]
    fn archive_pruning_retires_metadata_without_losing_retained_identity() {
        let fixture = Fixture::new("printf unexpected >> count");
        fixture
            .host
            .configure_completed_runs(Arc::new(CompletedRunStore::new(
                Arc::clone(&fixture.host.db),
                2,
                chrono::Duration::days(7),
            )));
        for id in ["old", "middle", "new"] {
            let completion = fixture.host.runs.with_run(id, |runs| {
                runs.reserve(
                    id,
                    fixture.folder.clone(),
                    RunKind::Task {
                        task_id: "once".into(),
                    },
                )
                .unwrap()
            });
            completion(CompletedRun {
                identity: None,
                run_id: id.into(),
                incarnation: uuid::Uuid::new_v4(),
                exit_code: Some(0),
                output_start: 0,
                output: id.as_bytes().to_vec(),
                events: Vec::new(),
            });
        }
        assert!(archived(&fixture.host, "old", &fixture.path(), task()).is_err());
        assert_eq!(
            archived(&fixture.host, "new", &fixture.path(), task())
                .unwrap()
                .output,
            b"new"
        );
        let state = fixture.host.runs.state.lock();
        assert_eq!(state.records.len(), 2);
        assert_eq!(state.gates.len(), 2);
        assert!(!state.records.contains_key("old"));
        drop(state);
        assert!(matches!(
            archived(
                &fixture.host,
                "new",
                &fixture.path(),
                RunKind::Task {
                    task_id: "wrong-task".into()
                }
            ),
            Err(ApiError::InvalidArgument(_))
        ));
        let other = Fixture::new("true");
        assert!(matches!(
            archived(&fixture.host, "new", &other.path(), task()),
            Err(ApiError::InvalidArgument(_))
        ));
        assert!(matches!(
            archived(&fixture.host, "old", &fixture.path(), task()),
            Err(ApiError::NotFound(_))
        ));
        assert!(!fixture.folder.join("count").exists());
    }

    #[test]
    fn pruning_waits_for_the_evicted_runs_gate() {
        let fixture = Fixture::new("true");
        let store = Arc::new(CompletedRunStore::new(
            Arc::clone(&fixture.host.db),
            1,
            chrono::Duration::days(7),
        ));
        fixture.host.configure_completed_runs(Arc::clone(&store));
        let old = fixture.host.runs.with_run("old", |runs| {
            runs.reserve(
                "old",
                fixture.folder.clone(),
                RunKind::Task {
                    task_id: "once".into(),
                },
            )
            .unwrap()
        });
        old(CompletedRun {
            identity: None,
            run_id: "old".into(),
            incarnation: uuid::Uuid::new_v4(),
            exit_code: Some(0),
            output_start: 0,
            output: Vec::new(),
            events: Vec::new(),
        });
        std::thread::sleep(Duration::from_millis(2));
        let new = fixture.host.runs.with_run("new", |runs| {
            runs.reserve(
                "new",
                fixture.folder.clone(),
                RunKind::Task {
                    task_id: "once".into(),
                },
            )
            .unwrap()
        });
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let host = &fixture.host;
            let held = scope.spawn(move || {
                host.runs.with_run("old", |_| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv_timeout(Duration::from_secs(5));
                })
            });
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let archive = scope.spawn(move || {
                new(CompletedRun {
                    identity: None,
                    run_id: "new".into(),
                    incarnation: uuid::Uuid::new_v4(),
                    exit_code: Some(0),
                    output_start: 0,
                    output: Vec::new(),
                    events: Vec::new(),
                })
            });
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut pruned = false;
            while Instant::now() < deadline {
                if store.get("old").unwrap().is_none() {
                    pruned = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let metadata_held = fixture.host.runs.state.lock().records.contains_key("old");
            let _ = release_tx.send(());
            held.join().unwrap();
            archive.join().unwrap();
            assert!(pruned, "new archive never pruned old run");
            assert!(metadata_held, "pruning bypassed the old run's gate");
        });
        assert!(!fixture.host.runs.state.lock().records.contains_key("old"));
    }

    #[test]
    fn archive_io_does_not_hold_coordinator_metadata_lock() {
        let fixture = Fixture::new("true");
        fixture
            .host
            .configure_completed_runs(Arc::new(CompletedRunStore::new(
                Arc::clone(&fixture.host.db),
                2,
                chrono::Duration::days(7),
            )));
        let completion = fixture.host.runs.with_run("archive", |runs| {
            runs.reserve(
                "archive",
                fixture.folder.clone(),
                RunKind::Task {
                    task_id: "once".into(),
                },
            )
            .unwrap()
        });
        let gate = fixture.host.runs.state.lock().records["archive"]
            ._gate
            .clone();
        let db = fixture.host.db.write();
        std::thread::scope(|scope| {
            let archive = scope.spawn(move || {
                completion(CompletedRun {
                    identity: None,
                    run_id: "archive".into(),
                    incarnation: uuid::Uuid::new_v4(),
                    exit_code: Some(0),
                    output_start: 0,
                    output: b"tail".to_vec(),
                    events: Vec::new(),
                })
            });
            wait_until(|| gate.is_locked());
            wait_until(|| fixture.host.runs.state.try_lock().is_some());
            drop(db);
            archive.join().unwrap();
        });
        assert_eq!(
            archived(&fixture.host, "archive", &fixture.path(), task())
                .unwrap()
                .output,
            b"tail"
        );
    }

    #[test]
    fn failed_archive_delete_preserves_identity_and_can_be_retried() {
        let fixture = Fixture::new("printf archived");
        fixture
            .host
            .configure_completed_runs(Arc::new(CompletedRunStore::new(
                Arc::clone(&fixture.host.db),
                2,
                chrono::Duration::days(7),
            )));
        let host = &fixture.host;
        let folder = fixture.path();
        host.tasks_start(
            "run".into(),
            folder.clone(),
            "once".into(),
            None,
            80,
            24,
            None,
        )
        .unwrap();
        wait_until(|| {
            host.pty.run_state("run").is_none() && host.run_status("run").unwrap().exited.is_some()
        });
        host.db
            .write()
            .conn()
            .execute_batch(
                "CREATE TRIGGER reject_archive_delete BEFORE DELETE ON completed_runs
             BEGIN SELECT RAISE(ABORT, 'archive delete failed'); END;",
            )
            .unwrap();

        let stop = || close(host, "run", folder.clone(), task());
        assert!(
            matches!(stop(), Err(ApiError::Database(message)) if message.contains("archive delete failed"))
        );
        assert!(host.runs.state.lock().records.contains_key("run"));
        assert_eq!(
            archived(host, "run", &folder, task()).unwrap().output,
            b"archived"
        );
        assert!(matches!(
            close(host, "run", folder.clone(), shell()),
            Err(ApiError::InvalidArgument(_))
        ));

        host.db
            .write()
            .conn()
            .execute_batch("DROP TRIGGER reject_archive_delete")
            .unwrap();
        stop().unwrap();
        assert!(host.runs.state.lock().records.is_empty());
        assert_eq!(host.run_status("run").unwrap().exited, None);
        stop().unwrap();
        close(host, "unknown", folder, task()).unwrap(); // Close is idempotent.
    }

    #[test]
    fn explicit_stop_fences_late_archive_publication() {
        let fixture = Fixture::new("true");
        fixture
            .host
            .configure_completed_runs(Arc::new(CompletedRunStore::new(
                Arc::clone(&fixture.host.db),
                200,
                chrono::Duration::days(7),
            )));
        let completion = fixture.host.runs.with_run("closed", |runs| {
            let completion = runs.reserve(
                "closed",
                fixture.folder.clone(),
                RunKind::Task {
                    task_id: "once".into(),
                },
            );
            completion.unwrap()
        });
        close(&fixture.host, "closed", fixture.path(), task()).unwrap();
        fixture.host.runs.with_run("closed", |runs| {
            runs.reserve(
                "closed",
                fixture.folder.clone(),
                RunKind::Task {
                    task_id: "once".into(),
                },
            );
        });
        completion(CompletedRun {
            identity: None,
            run_id: "closed".into(),
            incarnation: uuid::Uuid::new_v4(),
            exit_code: Some(0),
            output_start: 0,
            output: b"should-not-reappear".to_vec(),
            events: Vec::new(),
        });
        assert!(archived(&fixture.host, "closed", &fixture.path(), task()).is_err());
    }

    struct KillOnSecondTry {
        attempts: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl crate::services::pty::RunBackend for KillOnSecondTry {
        fn write(&self, _: &[u8]) -> Result<(), String> {
            Ok(())
        }
        fn resize(&self, _: u16, _: u16) -> Result<(), String> {
            Ok(())
        }
        fn kill(&self) -> Result<(), String> {
            match self
                .attempts
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            {
                0 => Err("kill failed".into()),
                _ => Ok(()),
            }
        }
    }

    #[test]
    fn failed_stop_keeps_run_and_singleton_retryable() {
        let fixture = Fixture::new("true");
        let host = &fixture.host;
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        host.runs.with_run("stubborn", |runs| {
            runs.reserve("stubborn", fixture.folder.clone(), task());
        });
        host.tasks
            .register_singleton(fixture.folder.clone(), "once".into(), "stubborn".into())
            .unwrap();
        host.pty
            .adopt(
                "stubborn".into(),
                Box::new(KillOnSecondTry {
                    attempts: Arc::clone(&attempts),
                }),
            )
            .unwrap();
        let stop = || close(host, "stubborn", fixture.path(), task());
        assert!(matches!(stop(), Err(ApiError::Pty(_))));
        assert!(host.runs.state.lock().records.contains_key("stubborn"));
        assert!(host.run_status("stubborn").unwrap().live);
        assert!(host
            .tasks
            .register_singleton(fixture.folder.clone(), "once".into(), "probe".into())
            .is_err());
        host.pty.write("stubborn", b"still reachable").unwrap();
        stop().unwrap();
        stop().unwrap(); // A lost acknowledgement can be retried without killing again.
        assert!(!host.runs.state.lock().records.contains_key("stubborn"));
        assert!(host
            .tasks
            .register_singleton(fixture.folder.clone(), "once".into(), "probe".into())
            .is_ok());
        assert_eq!(attempts.load(std::sync::atomic::Ordering::Acquire), 2);
    }
}
