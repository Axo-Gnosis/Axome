use crate::session::Session;
use axome_core::{errors::ApiError, services::folders::resolve_folder, Host};
use axome_protocol::rpc::WireError;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::{Mutex, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

#[derive(Default)]
pub(crate) struct FolderRegistry {
    states: parking_lot::Mutex<HashMap<PathBuf, FolderState>>,
}

#[derive(Default)]
struct FolderState {
    gate: Arc<RwLock<()>>,
    owners: usize,
}

// Shared guards cover resource publication; exclusive guards fence registration
// and teardown. The registry and session locks never cover Host work.
pub(crate) struct FolderOperation {
    registry: Arc<FolderRegistry>,
    folder: PathBuf,
    gate: Arc<RwLock<()>>,
    _admission: OwnedRwLockReadGuard<()>,
    read: Option<OwnedRwLockReadGuard<()>>,
    write: Option<OwnedRwLockWriteGuard<()>>,
}

impl FolderOperation {
    async fn read(&mut self) {
        self.read = Some(Arc::clone(&self.gate).read_owned().await);
    }

    async fn write(&mut self) {
        self.read.take();
        self.write = Some(Arc::clone(&self.gate).write_owned().await);
    }

    fn registration_needed(&self, host: &Host) -> bool {
        !host.settings_paths_watched(&self.folder)
    }

    async fn release(self, host: Arc<Host>, subscriber: String) -> Result<(), WireError> {
        tokio::task::spawn_blocking(move || {
            let last = {
                let mut folders = self.registry.states.lock();
                let state = folders.get_mut(&self.folder).expect("reserved folder");
                state.owners -= 1;
                state.owners == 0
            };
            host.file_watchers
                .release_subscriber_folder(&subscriber, &self.folder);
            if last {
                host.release_folder(&self.folder);
            }
            drop(self);
        })
        .await
        .map_err(ApiError::from)
        .map_err(WireError::from)
    }
}

impl Drop for FolderOperation {
    fn drop(&mut self) {
        self.read.take();
        self.write.take();
        let mut folders = self.registry.states.lock();
        if folders[&self.folder].owners == 0 && Arc::strong_count(&self.gate) == 2 {
            folders.remove(&self.folder);
        }
    }
}

impl FolderRegistry {
    fn folder_operation(
        self: &Arc<Self>,
        folder: PathBuf,
        admission: OwnedRwLockReadGuard<()>,
    ) -> FolderOperation {
        let gate = Arc::clone(&self.states.lock().entry(folder.clone()).or_default().gate);
        FolderOperation {
            registry: Arc::clone(self),
            folder,
            gate,
            _admission: admission,
            read: None,
            write: None,
        }
    }

    pub(crate) async fn release_claimed(
        self: &Arc<Self>,
        host: &Arc<Host>,
        folder: PathBuf,
        subscriber: String,
    ) -> Result<(), WireError> {
        let admission = Arc::clone(&host.admission).read_owned().await;
        let mut operation = self.folder_operation(folder, admission);
        operation.write().await;
        operation.release(Arc::clone(host), subscriber).await
    }

    /// Publish a connection owner and register its settings watches. A passive
    /// filesystem read instead needs only the host's shared admission guard.
    pub(crate) async fn claim(
        self: &Arc<Self>,
        host: &Arc<Host>,
        session: &Mutex<Session>,
        path: &str,
        field: &str,
    ) -> Result<FolderOperation, WireError> {
        require_absolute(path, field)?;
        let admission = Arc::clone(&host.admission).read_owned().await;
        let folder = resolve_folder(path).map_err(WireError::from)?;
        self.claim_resolved(host, session, path, folder, admission)
            .await
    }

    async fn claim_resolved(
        self: &Arc<Self>,
        host: &Arc<Host>,
        session: &Mutex<Session>,
        path: &str,
        folder: PathBuf,
        admission: OwnedRwLockReadGuard<()>,
    ) -> Result<FolderOperation, WireError> {
        let mut operation = self.folder_operation(folder, admission);
        operation.read().await;
        if operation.registration_needed(host) {
            operation.write().await;
        }
        {
            let mut session = session.lock().await;
            if session.folders.insert(operation.folder.clone()) {
                host.retain_folder(&operation.folder);
                self.states
                    .lock()
                    .get_mut(&operation.folder)
                    .expect("reserved folder")
                    .owners += 1;
            }
            if Path::new(path) != operation.folder {
                session
                    .folder_aliases
                    .insert(PathBuf::from(path), operation.folder.clone());
            }
        }
        if operation.write.is_some() {
            let host = Arc::clone(host);
            operation = tokio::task::spawn_blocking(move || {
                if operation.registration_needed(&host) {
                    host.watch_settings_paths(Some(&operation.folder));
                }
                operation.read = operation.write.take().map(OwnedRwLockWriteGuard::downgrade);
                operation
            })
            .await
            .map_err(ApiError::from)?;
        }
        Ok(operation)
    }

    pub(crate) async fn release(
        self: &Arc<Self>,
        host: &Arc<Host>,
        session: &Mutex<Session>,
        folder_path: &str,
    ) -> Result<(), WireError> {
        require_absolute(folder_path, "folder_path")?;
        let admission = Arc::clone(&host.admission).read_owned().await;
        let recorded = session
            .lock()
            .await
            .folder_aliases
            .get(Path::new(folder_path))
            .cloned();
        let folder = recorded.unwrap_or_else(|| {
            resolve_folder(folder_path).unwrap_or_else(|_| PathBuf::from(folder_path))
        });
        let mut operation = self.folder_operation(folder, admission);
        operation.write().await;
        let subscriber = {
            let mut session = session.lock().await;
            if !session.folders.remove(&operation.folder) {
                return Ok(());
            }
            session
                .folder_aliases
                .retain(|_, folder| folder != &operation.folder);
            session.subscriber_id.clone()
        };
        operation.release(Arc::clone(host), subscriber).await
    }

    /// Called under exclusive Host admission: no claim can be published between
    /// this zero-owner check and process drain. The requesting connection counts
    /// too, since multiple desktop windows can share its transport.
    pub(crate) fn require_unowned_roots(&self, roots: &[String]) -> Result<(), WireError> {
        let folders = self.states.lock();
        if let Some((folder, _)) = folders.iter().find(|(folder, state)| {
            state.owners != 0
                && roots.iter().any(|root| {
                    let root = Path::new(root);
                    folder.starts_with(root) || root.starts_with(folder)
                })
        }) {
            return Err(WireError::InvalidArgument {
                message: format!(
                    "Worktree is still open at {}; close it in every other window/client before continuing",
                    folder.display()
                ),
            });
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.states.lock().is_empty()
    }
}

pub(crate) fn require_absolute(path: &str, field: &str) -> Result<(), WireError> {
    if Path::new(path).is_absolute() {
        Ok(())
    } else {
        Err(WireError::InvalidArgument {
            message: format!("remote {field} must be absolute: {path}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dispatch::{handle, ServerContext},
        session::paired_session,
        test_future::pending,
        test_support::isolated,
    };
    use axome_protocol::rpc::{Reply, Request};

    #[tokio::test]
    async fn canceled_folder_waiter_releases_its_gate() {
        let folders = Arc::new(FolderRegistry::default());
        let admission = Arc::new(RwLock::new(()));
        let mut held = folders.folder_operation(
            PathBuf::from("/same"),
            Arc::clone(&admission).read_owned().await,
        );
        held.read().await;
        let mut waiting = Box::pin(async {
            let mut operation = folders.folder_operation(
                PathBuf::from("/same"),
                Arc::clone(&admission).read_owned().await,
            );
            operation.write().await;
            operation
        });
        assert!(pending(&mut waiting).await);
        drop(held);
        drop(waiting);
        assert!(folders.states.lock().is_empty());
    }

    // Run in a child so HOME/XDG never mutate the lib-test process shared by
    // other concurrently running unit tests.
    #[test]
    fn folder_ownership_and_concurrent_rearm() {
        if isolated("folders::tests::folder_ownership_and_concurrent_rearm").is_none() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let folder = scratch.path().join("project");
                std::fs::create_dir(&folder).unwrap();
                std::fs::create_dir(folder.join(".axome")).unwrap();
                let alias = scratch.path().join("alias");
                std::os::unix::fs::symlink(&folder, &alias).unwrap();
                let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
                let host = Arc::new(
                    Host::new(
                        axome_core::HostOptions::new(
                            axome_core::HostDirs::under(scratch.path()),
                            "test.db",
                        ),
                        Arc::new(move |event| {
                            if let axome_core::events::HostEvent::SettingsChanged(changed) = event {
                                let _ = sender.send(changed);
                            }
                            Ok(())
                        }),
                    )
                    .unwrap(),
                );
                let (broadcast, _) = tokio::sync::broadcast::channel(4);
                let context = Arc::new(ServerContext::for_test(&host, broadcast));
                let a = Arc::new(paired_session("a"));
                let b = Arc::new(paired_session("b"));
                let path = folder.to_string_lossy().into_owned();
                let alias_path = alias.to_string_lossy().into_owned();

                let root = handle(
                    &host,
                    &context,
                    &a,
                    Request::FolderPathRoot { path: path.clone() },
                )
                .await
                .unwrap();
                assert!(matches!(root, Reply::FolderPathRoot(_)));
                assert!(
                    context.folders.states.lock().is_empty(),
                    "browsing claimed a folder"
                );
                assert!(matches!(
                    handle(
                        &host,
                        &context,
                        &a,
                        Request::FolderPathRoot { path: ".".into() }
                    )
                    .await,
                    Err(WireError::InvalidArgument { .. })
                ));
                assert!(context.folders.states.lock().is_empty());

                let claim = |session: &Arc<Mutex<Session>>, path: &str| {
                    let host = Arc::clone(&host);
                    let context = Arc::clone(&context);
                    let session = Arc::clone(session);
                    let path = path.to_owned();
                    async move {
                        handle(
                            &host,
                            &context,
                            &session,
                            Request::FolderClaim { folder_path: path },
                        )
                        .await
                        .unwrap();
                    }
                };
                let release = |session: &Arc<Mutex<Session>>, path: &str| {
                    let host = Arc::clone(&host);
                    let context = Arc::clone(&context);
                    let session = Arc::clone(session);
                    let path = path.to_owned();
                    async move {
                        handle(
                            &host,
                            &context,
                            &session,
                            Request::FolderRelease { folder_path: path },
                        )
                        .await
                        .unwrap();
                    }
                };
                claim(&a, &alias_path).await;
                claim(&a, &path).await;
                assert_eq!(a.lock().await.folders.len(), 1);
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(1)
                );
                release(&b, &path).await;
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(1)
                );
                claim(&b, &path).await;
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(2)
                );
                std::fs::remove_file(&alias).unwrap();
                release(&a, &alias_path).await;
                assert!(
                    a.lock().await.folders.is_empty(),
                    "removing a claimed alias must not strand canonical ownership"
                );
                std::os::unix::fs::symlink(&folder, &alias).unwrap();
                release(&a, &path).await;
                assert!(a.lock().await.folders.is_empty());
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(1)
                );
                for _ in 0..2 {
                    let resolved = handle(
                        &host,
                        &context,
                        &a,
                        Request::FolderResolve { path: path.clone() },
                    )
                    .await
                    .unwrap();
                    assert!(matches!(resolved, Reply::FolderResolve(_)));
                }
                assert!(
                    a.lock().await.folders.is_empty(),
                    "discovery claimed an unopened folder"
                );
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(1)
                );
                claim(&a, &path).await;
                assert_eq!(a.lock().await.folders.len(), 1);
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(2)
                );
                release(&a, &path).await;
                assert_eq!(
                    context
                        .folders
                        .states
                        .lock()
                        .get(&folder)
                        .map(|state| state.owners),
                    Some(1)
                );

                for iteration in 0..8 {
                    // Either order must retain B's replacement owner's watcher.
                    let start = Arc::new(tokio::sync::Barrier::new(3));
                    let releasing = tokio::spawn({
                        let host = Arc::clone(&host);
                        let context = Arc::clone(&context);
                        let b = Arc::clone(&b);
                        let path = path.clone();
                        let start = Arc::clone(&start);
                        async move {
                            start.wait().await;
                            handle(
                                &host,
                                &context,
                                &b,
                                Request::FolderRelease { folder_path: path },
                            )
                            .await
                            .unwrap();
                        }
                    });
                    let claiming = tokio::spawn({
                        let host = Arc::clone(&host);
                        let context = Arc::clone(&context);
                        let a = Arc::clone(&a);
                        let path = path.clone();
                        let start = Arc::clone(&start);
                        async move {
                            start.wait().await;
                            handle(
                                &host,
                                &context,
                                &a,
                                Request::FolderClaim { folder_path: path },
                            )
                            .await
                            .unwrap();
                        }
                    });
                    start.wait().await;
                    releasing.await.unwrap();
                    claiming.await.unwrap();
                    assert!(b.lock().await.folders.is_empty());
                    assert!(a.lock().await.folders.contains(&folder));
                    assert_eq!(
                        context
                            .folders
                            .states
                            .lock()
                            .get(&folder)
                            .map(|state| state.owners),
                        Some(1)
                    );
                    while events.try_recv().is_ok() {}
                    let settings = folder.join(".axome/settings.jsonc");
                    let mut observed = false;
                    for attempt in 0..5 {
                        std::fs::write(
                            &settings,
                            format!("{{\"marker\":{}}}", iteration * 5 + attempt),
                        )
                        .unwrap();
                        if let Ok(Some(changed)) = tokio::time::timeout(
                            std::time::Duration::from_millis(400),
                            events.recv(),
                        )
                        .await
                        {
                            if changed.folder_path.as_deref() == Some(path.as_str()) {
                                observed = true;
                                break;
                            }
                        }
                    }
                    assert!(
                        observed,
                        "last release removed the new owner's settings watcher"
                    );
                    claim(&b, &path).await;
                    release(&a, &path).await;
                }

                let publication = context
                    .folders
                    .claim(&host, &b, &path, "folder_path")
                    .await
                    .unwrap();
                // Already-owned operations share the fence; a queued release
                // waits for publication without retaining the session mutex.
                drop(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        context.folders.claim(&host, &b, &path, "folder_path"),
                    )
                    .await
                    .unwrap()
                    .unwrap(),
                );
                let mut releasing = Box::pin(release(&b, &path));
                assert!(pending(&mut releasing).await);
                let other = scratch.path().join("other");
                std::fs::create_dir(&other).unwrap();
                let other_path = other.to_string_lossy().into_owned();
                tokio::time::timeout(std::time::Duration::from_secs(2), claim(&b, &other_path))
                    .await
                    .unwrap();
                host.tasks_list(path.clone()).unwrap();
                drop(publication);
                tokio::time::timeout(std::time::Duration::from_secs(2), releasing)
                    .await
                    .unwrap();
                assert!(!b.lock().await.folders.contains(&folder));
                assert!(!context.folders.states.lock().contains_key(&folder));
                release(&b, &other_path).await;

                assert!(std::process::Command::new("git")
                    .args(["init", "--quiet"])
                    .arg(&folder)
                    .status()
                    .unwrap()
                    .success());
                for _ in 0..8 {
                    claim(&b, &path).await;
                    tokio::time::timeout(std::time::Duration::from_secs(5), async {
                        let (watch, ()) = tokio::join!(
                            handle(
                                &host,
                                &context,
                                &b,
                                Request::GitWatch {
                                    project_path: path.clone()
                                }
                            ),
                            release(&b, &path)
                        );
                        watch.unwrap();
                    })
                    .await
                    .unwrap();
                    release(&b, &path).await;
                }

                // A project can disappear externally after admitted canonical
                // resolution but before watcher publication. Retain that claim
                // and retry its genuinely failed watch when the root reappears.
                let delayed = scratch.path().join("delayed");
                let delayed_path = delayed.to_string_lossy().into_owned();
                std::fs::create_dir(&delayed).unwrap();
                let admission = Arc::clone(&host.admission).read_owned().await;
                let resolved = resolve_folder(&delayed_path).unwrap();
                std::fs::remove_dir(&delayed).unwrap();
                drop(
                    context
                        .folders
                        .claim_resolved(&host, &b, &delayed_path, resolved, admission)
                        .await
                        .unwrap(),
                );
                assert!(
                    !host.settings_paths_watched(&delayed),
                    "vanished root unexpectedly watched"
                );
                std::fs::create_dir_all(delayed.join(".axome")).unwrap();
                claim(&b, &delayed_path).await;
                while events.try_recv().is_ok() {}
                std::fs::write(delayed.join(".axome/settings.jsonc"), "{}").unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        let changed = events.recv().await.unwrap();
                        if changed.folder_path.as_deref() == Some(delayed_path.as_str()) {
                            break;
                        }
                    }
                })
                .await
                .unwrap();
                std::fs::remove_dir_all(delayed.join(".axome")).unwrap();
                std::fs::create_dir(delayed.join(".axome")).unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while host.settings_paths_watched(&delayed) {
                        events.recv().await.unwrap();
                    }
                    // Drain the directory replacement before observing a
                    // subsequent file write through the replacement watch.
                    while tokio::time::timeout(std::time::Duration::from_millis(50), events.recv())
                        .await
                        .is_ok()
                    {}
                })
                .await
                .unwrap();
                claim(&b, &delayed_path).await;
                std::fs::write(delayed.join(".axome/settings.jsonc"), "{}").unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        let changed = events.recv().await.unwrap();
                        if changed.folder_path.as_deref() == Some(delayed_path.as_str()) {
                            break;
                        }
                    }
                })
                .await
                .unwrap();
                release(&b, &delayed_path).await;
                claim(&b, &path).await;

                std::fs::remove_dir_all(&folder).unwrap();
                release(&b, &path).await;
                assert!(b.lock().await.folders.is_empty());
                assert!(context.folders.states.lock().is_empty());
            });
    }
}
