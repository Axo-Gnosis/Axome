//! Keeps the file explorer honest about disk state.
//!
//! Watches exactly the directories the explorer currently renders — the root
//! plus every expanded folder — non-recursively. That is deliberately narrow:
//! a recursive watch on a repo with a `node_modules` or `target` tree burns
//! thousands of inotify watches to report changes nobody can see.
//!
//! Events are coalesced per directory and emitted as `files-changed`, so the
//! frontend re-reads only the affected listings. VS Code debounces the
//! equivalent signal by 500ms; 300ms is fine here because the payload names
//! directories instead of forcing a whole-tree refresh.

use crate::errors::ApiError;
use crate::events::{EventSink, HostEvent};
use axome_protocol::files::FilesChangedEvent;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const FLUSH_DELAY: Duration = Duration::from_millis(300);

/// Watches one document entry, independent of explorer subscriptions. Watching
/// its directory (non-recursively) survives an editor's atomic replacements.
/// The channel coalesces changes when the consumer is busy.
pub struct DocumentWatch {
    updates: tokio::sync::watch::Receiver<()>,
    _watcher: RecommendedWatcher,
}

impl DocumentWatch {
    pub(crate) fn open(entry: PathBuf) -> Result<Self, ApiError> {
        let (Some(parent), Some(name)) = (entry.parent(), entry.file_name()) else {
            return Err(ApiError::InvalidArgument("Invalid document path".into()));
        };
        let name = name.to_owned();
        let (notify, updates) = tokio::sync::watch::channel(());
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_err()
                    || event.is_ok_and(|event| {
                        !matches!(event.kind, notify::EventKind::Access(_))
                            && (event.need_rescan()
                                || event
                                    .paths
                                    .iter()
                                    .any(|path| path.file_name() == Some(&name)))
                    })
                {
                    notify.send_replace(());
                }
            })
            .map_err(|error| ApiError::Io(format!("Failed to create document watcher: {error}")))?;
        watcher
            .watch(parent, RecursiveMode::NonRecursive)
            .map_err(|error| {
                ApiError::Io(format!(
                    "Failed to watch document directory {}: {error}",
                    parent.display()
                ))
            })?;
        Ok(Self {
            updates,
            _watcher: watcher,
        })
    }

    pub async fn changed(&mut self) -> bool {
        self.updates.changed().await.is_ok()
    }
}

struct FolderWatch {
    watcher: RecommendedWatcher,
    /// Shared with the event handler so it can drop events for directories the
    /// explorer no longer renders.
    watched: Arc<Mutex<HashSet<String>>>,
    subscriber_requests: HashMap<String, HashSet<String>>,
}

pub struct FileWatcherService {
    folders: Mutex<HashMap<PathBuf, FolderWatch>>,
}

impl FileWatcherService {
    pub fn new() -> Self {
        Self {
            folders: Mutex::new(HashMap::new()),
        }
    }

    /// Update one subscriber's requested directories. The underlying watcher
    /// sees the union, so one subscriber cannot unwatch another subscriber's
    /// expanded tree.
    pub fn sync(
        &self,
        events: EventSink<HostEvent>,
        subscriber_id: &str,
        folder: &Path,
        dirs: &[String],
    ) -> Result<(), String> {
        let folder = folder.to_path_buf();
        let mut folders = self.folders.lock();
        let entry = match folders.get_mut(&folder) {
            Some(entry) => entry,
            None => {
                let watch = spawn_watch(events, &folder)?;
                folders.insert(folder.clone(), watch);
                folders.get_mut(&folder).expect("watch just inserted")
            }
        };
        if let Some(existing) = entry.subscriber_requests.get(subscriber_id) {
            if existing.len() == dirs.len() && dirs.iter().all(|d| existing.contains(d)) {
                return Ok(());
            }
        }
        entry
            .subscriber_requests
            .insert(subscriber_id.to_string(), dirs.iter().cloned().collect());
        let desired = requested_union(&entry.subscriber_requests);
        update_watched(&folder, entry, desired);
        Ok(())
    }

    pub fn release_subscriber_folder(&self, subscriber_id: &str, folder: &Path) {
        let mut folders = self.folders.lock();
        let should_remove = match folders.get_mut(folder) {
            Some(entry) => {
                entry.subscriber_requests.remove(subscriber_id);
                if entry.subscriber_requests.is_empty() {
                    true
                } else {
                    let desired = requested_union(&entry.subscriber_requests);
                    update_watched(folder, entry, desired);
                    false
                }
            }
            None => false,
        };
        if should_remove {
            folders.remove(folder);
        }
    }

    pub fn release_subscriber(&self, subscriber_id: &str) {
        self.folders.lock().retain(|folder, entry| {
            entry.subscriber_requests.remove(subscriber_id);
            if entry.subscriber_requests.is_empty() {
                return false;
            }
            let desired = requested_union(&entry.subscriber_requests);
            update_watched(folder, entry, desired);
            true
        });
    }
}

fn requested_union(subscriber_requests: &HashMap<String, HashSet<String>>) -> HashSet<String> {
    subscriber_requests
        .values()
        .flat_map(|dirs| dirs.iter().cloned())
        .collect()
}

fn update_watched(folder: &Path, entry: &mut FolderWatch, desired: HashSet<String>) {
    // The notify event loop locks `watched` from its callback, and
    // `watch`/`unwatch` block until that same thread answers — publish the new
    // set and release the lock before touching the watcher.
    let (stale, added) = {
        let mut watched = entry.watched.lock();
        let stale: Vec<String> = watched.difference(&desired).cloned().collect();
        let added: Vec<String> = desired.difference(&watched).cloned().collect();
        *watched = desired;
        (stale, added)
    };
    for stale in stale {
        let _ = entry.watcher.unwatch(&abs_dir(folder, &stale));
    }
    for added in added {
        let abs = abs_dir(folder, &added);
        if let Err(error) = entry.watcher.watch(&abs, RecursiveMode::NonRecursive) {
            tracing::debug!(path = %abs.display(), %error, "explorer watch skipped");
        }
    }
}

fn spawn_watch(events: EventSink<HostEvent>, folder: &Path) -> Result<FolderWatch, String> {
    let watched = Arc::new(Mutex::new(HashSet::new()));
    let pending = Arc::new(Mutex::new(HashSet::<String>::new()));
    let flush_scheduled = Arc::new(AtomicBool::new(false));

    let folder_for_events = folder.to_path_buf();
    let watched_for_events = Arc::clone(&watched);

    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        let touched: Vec<String> = {
            let watched = watched_for_events.lock();
            event
                .paths
                .iter()
                .filter_map(|path| changed_dir(&folder_for_events, path))
                .filter(|dir| watched.contains(dir))
                .collect()
        };
        if touched.is_empty() {
            return;
        }

        pending.lock().extend(touched);
        if flush_scheduled.swap(true, Ordering::SeqCst) {
            return;
        }

        let events = Arc::clone(&events);
        let folder_path = folder_for_events.to_string_lossy().into_owned();
        let pending = Arc::clone(&pending);
        let flush_scheduled = Arc::clone(&flush_scheduled);
        std::thread::spawn(move || {
            std::thread::sleep(FLUSH_DELAY);
            // Re-arm under the `pending` lock: a producer that already added to
            // `pending` either lands before the drain or re-schedules after it.
            let dirs: Vec<String> = {
                let mut pending = pending.lock();
                let dirs: Vec<String> = pending.drain().collect();
                flush_scheduled.store(false, Ordering::SeqCst);
                dirs
            };
            if dirs.is_empty() {
                return;
            }
            let _ = events(HostEvent::FilesChanged(FilesChangedEvent {
                folder_path,
                dirs,
            }));
        });
    })
    .map_err(|error| format!("Failed to create explorer watcher: {error}"))?;

    Ok(FolderWatch {
        watcher,
        watched,
        subscriber_requests: HashMap::new(),
    })
}

fn abs_dir(folder: &Path, rel_dir: &str) -> PathBuf {
    if rel_dir.is_empty() {
        folder.to_path_buf()
    } else {
        folder.join(rel_dir)
    }
}

/// The listing a changed path belongs to: its parent directory, relative to the
/// folder root. `None` when the path is outside the folder.
fn changed_dir(folder: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(folder).ok()?;
    let parent = rel.parent()?;
    Some(parent.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_dir_maps_paths_to_their_listing() {
        let folder = Path::new("/repo");

        assert_eq!(
            changed_dir(folder, Path::new("/repo/a.txt")).as_deref(),
            Some("")
        );
        assert_eq!(
            changed_dir(folder, Path::new("/repo/src/lib/a.ts")).as_deref(),
            Some("src/lib")
        );
        assert_eq!(changed_dir(folder, Path::new("/elsewhere/a.txt")), None);
    }

    #[test]
    fn test_per_subscriber_watcher_union() {
        let mut requests = HashMap::new();
        requests.insert(
            "workbench-a".to_string(),
            ["src", "public"].into_iter().map(String::from).collect(),
        );
        requests.insert(
            "workbench-b".to_string(),
            ["src", "tests"].into_iter().map(String::from).collect(),
        );

        assert_eq!(
            requested_union(&requests),
            ["src", "public", "tests"]
                .into_iter()
                .map(String::from)
                .collect()
        );

        requests.remove("workbench-a");
        assert_eq!(
            requested_union(&requests),
            ["src", "tests"].into_iter().map(String::from).collect()
        );
    }
}
