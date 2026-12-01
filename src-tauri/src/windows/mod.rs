mod claims;
mod manifest;
mod open;

use self::claims::ClaimTarget;
use self::manifest::{WindowBounds, WindowManifestEntry};
pub(crate) use self::open::focus_window;
pub use self::open::OpenTarget;
use crate::app_state::AppState;
use axome_core::errors::ApiError;
use axome_core::services::pty::PtyWindow;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

#[derive(Clone, Debug)]
struct LiveWindowRecord {
    label: String,
    bounds: Option<WindowBounds>,
    maximized: bool,
    focus_order: usize,
    ready: bool,
    pending_open_targets: Vec<OpenTarget>,
    folder_claims: HashSet<PathBuf>,
    /// Project folders with open panes or items, reported by the frontend.
    open_folders: Vec<PathBuf>,
    // Canonical path -> logical open paths and their reference counts. A move
    // can affect an alias without moving its target (or the other way around).
    file_claims: HashMap<String, HashMap<String, usize>>,
}

enum WindowClose {
    Exit,
    Final,
    Sibling,
}

#[derive(Default)]
struct WindowRecords {
    windows: HashMap<String, LiveWindowRecord>,
    terminal_documents: HashMap<String, PtyWindow>,
    // Keep claims until resource cleanup, but exclude destroyed windows from restore.
    destroyed: HashSet<String>,
    final_window: Option<WindowManifestEntry>,
    reservations: HashMap<uuid::Uuid, Vec<ClaimTarget>>,
}

impl std::ops::Deref for WindowRecords {
    type Target = HashMap<String, LiveWindowRecord>;
    fn deref(&self) -> &Self::Target {
        &self.windows
    }
}

impl std::ops::DerefMut for WindowRecords {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.windows
    }
}

impl WindowRecords {
    fn live_windows(&self) -> impl Iterator<Item = &LiveWindowRecord> {
        self.values()
            .filter(|record| !self.destroyed.contains(&record.label))
    }
}

pub struct WindowCoordinatorService {
    records: Arc<Mutex<WindowRecords>>,
    exit_requested: AtomicBool,
    pending_cleanup: Mutex<Vec<std::sync::mpsc::Receiver<()>>>,
}

impl WindowCoordinatorService {
    pub fn new() -> Self {
        Self {
            records: Arc::new(Mutex::new(WindowRecords::default())),
            exit_requested: AtomicBool::new(false),
            pending_cleanup: Mutex::new(Vec::new()),
        }
    }

    fn track_cleanup(&self) -> std::sync::mpsc::Sender<()> {
        let (finished, pending) = std::sync::mpsc::channel();
        let mut cleanup = self.pending_cleanup.lock();
        cleanup.retain(|job| matches!(job.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        cleanup.push(pending);
        finished
    }

    /// Native close cleanup must finish before the final manifest save and Host shutdown.
    pub(crate) fn wait_for_cleanup(&self) {
        let cleanup = std::mem::take(&mut *self.pending_cleanup.lock());
        for job in cleanup {
            let _ = job.recv();
        }
    }

    pub fn create_workbench_window(
        &self,
        app: &tauri::AppHandle,
        entry: Option<WindowManifestEntry>,
    ) -> Result<WebviewWindow, String> {
        let restoring = entry.is_some();
        let entry = entry.unwrap_or_else(|| WindowManifestEntry {
            label: format!("workbench-{}", uuid::Uuid::new_v4()),
            bounds: None,
            maximized: false,
            focus_order: self.next_focus_order(),
        });
        let label = entry.label.clone();
        let state = app.state::<AppState>();
        let webview_dir = if crate::app_state::is_dev_app(app) {
            "webview-dev"
        } else {
            "webview"
        };
        let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
            .data_directory(state.host.dirs.data.join(webview_dir))
            .title(app.package_info().name.clone())
            .on_page_load(|window, payload| {
                if payload.event() == tauri::webview::PageLoadEvent::Started {
                    if let Some(state) = window.try_state::<AppState>() {
                        state.windows.reload_document(&window);
                    }
                }
            })
            .maximized(entry.maximized)
            .min_inner_size(800.0, 500.0);
        let (builder, valid_bounds) = manifest::restore_bounds(app, builder, entry.bounds.as_ref());
        let window = builder
            .build()
            .map_err(|error| format!("failed to create window {label}: {error}"))?;

        let mut records = self.records.lock();
        records
            .terminal_documents
            .insert(label.clone(), PtyWindow::new(label.clone()));
        records.insert(
            label.clone(),
            LiveWindowRecord {
                label: label.clone(),
                bounds: valid_bounds,
                maximized: entry.maximized,
                focus_order: entry.focus_order,
                ready: false,
                pending_open_targets: Vec::new(),
                folder_claims: HashSet::new(),
                open_folders: Vec::new(),
                file_claims: HashMap::new(),
            },
        );

        drop(records);

        let event_app = app.clone();
        let event_label = label.clone();
        let event_window = window.clone();
        window.on_window_event(move |event| {
            let Some(state) = event_app.try_state::<AppState>() else {
                return;
            };
            match event {
                WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
                    state
                        .windows
                        .record_bounds(&event_label, &event_window, event);
                }
                WindowEvent::Focused(true) => {
                    state.windows.record_focus(&event_label);
                }
                WindowEvent::Destroyed => {
                    // Classify in native event order, before slow cleanup can reorder closes.
                    let Some(close) = state.windows.mark_destroyed(&event_label) else {
                        return;
                    };
                    let finished = state.windows.track_cleanup();
                    let app = event_app.clone();
                    let label = event_label.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        finish_window_close(&app, &label, close);
                        let _ = finished.send(());
                    });
                }
                _ => {}
            }
        });

        if !restoring && app.try_state::<AppState>().is_some() {
            self.save_manifest(app)?;
        }
        Ok(window)
    }

    fn record_focus(&self, label: &str) {
        let mut records = self.records.lock();
        let next = records
            .values()
            .map(|record| record.focus_order)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        if let Some(record) = records.get_mut(label) {
            record.focus_order = next;
        }
    }

    pub fn request_exit(&self) {
        self.exit_requested.store(true, Ordering::Release);
    }

    fn is_exit_requested(&self) -> bool {
        self.exit_requested.load(Ordering::Acquire)
    }

    fn mark_destroyed(&self, label: &str) -> Option<WindowClose> {
        let mut records = self.records.lock();
        let entry = records.get(label)?.manifest_entry();
        if !records.destroyed.insert(label.to_owned()) {
            return None;
        }
        if let Some(document) = records.terminal_documents.get(label) {
            document.revoke();
        }
        if self.is_exit_requested() {
            return Some(WindowClose::Exit);
        }
        if records.live_windows().next().is_none() {
            records.final_window = Some(entry);
            return Some(WindowClose::Final);
        }
        Some(WindowClose::Sibling)
    }

    pub fn window_count(&self) -> usize {
        self.records.lock().live_windows().count()
    }

    pub(crate) fn owner_closed(&self, label: &str) -> bool {
        let records = self.records.lock();
        records.get(label).is_none() || records.destroyed.contains(label)
    }

    pub(crate) fn terminal_document(&self, label: &str) -> Result<PtyWindow, ApiError> {
        self.records
            .lock()
            .terminal_documents
            .get(label)
            .filter(|doc| !doc.is_revoked())
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("Window is closed: {label}")))
    }

    fn reload_document(&self, window: &WebviewWindow) {
        let label = window.label();
        let outgoing = {
            let mut records = self.records.lock();
            let Some(document) = records.terminal_documents.get_mut(label) else {
                return;
            };
            if document.is_revoked() {
                return;
            }
            document.revoke();
            let outgoing = std::mem::replace(document, PtyWindow::new(label.to_owned()));
            if let Some(record) = records.get_mut(label) {
                record.ready = false;
            }
            outgoing
        };
        let app = window.app_handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            let _admission = state.host.admission.blocking_read();
            state.host.release_window(&outgoing);
            state.router.release_terminal_document(&outgoing);
            state.router.release_window_streams(outgoing.label());
        });
    }

    fn next_focus_order(&self) -> usize {
        self.records
            .lock()
            .values()
            .map(|record| record.focus_order)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    fn remove_window(&self, label: &str) -> Vec<PathBuf> {
        let mut records = self.records.lock();
        let Some(record) = records.remove(label) else {
            return Vec::new();
        };
        records.destroyed.remove(label);
        records.terminal_documents.remove(label);
        record
            .folder_claims
            .into_iter()
            .filter(|folder| {
                !records
                    .values()
                    .any(|record| record.folder_claims.contains(folder))
            })
            .collect()
    }
}

fn finish_window_close(app: &tauri::AppHandle, label: &str, close: WindowClose) {
    let state = app.state::<AppState>();
    release_window_resources(&state, label);
    crate::deep_links::window_closed(app, label);
    if matches!(close, WindowClose::Sibling) {
        if let Err(error) = state.windows.save_manifest(app) {
            tracing::error!(%label, %error, "Failed to persist window close");
        }
    }
}

fn release_window_resources(state: &AppState, label: &str) {
    let document = state
        .windows
        .records
        .lock()
        .terminal_documents
        .get(label)
        .cloned();
    let final_folders = state.windows.remove_window(label);
    if let Some(document) = document {
        let _admission = state.host.admission.blocking_read();
        state.host.release_window(&document);
    }
    // Remote LSP servers have no local Host entry. Like local LSP servers,
    // they are released only for the closing window. Daemon PTYs stay live.
    state.router.release_window(label);
    for folder in final_folders {
        release_folder_resources(state, &folder);
    }
}

/// Evict the shared resources of a folder that lost its last owning window.
pub(crate) fn release_folder_resources(state: &AppState, folder: &Path) {
    state.router.release_folder(&folder.to_string_lossy());
    let _admission = state.host.admission.blocking_read();
    state.host.release_folder(folder);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::sync::mpsc::{channel, TryRecvError};
    use std::time::{Duration, Instant};

    #[test]
    fn final_shutdown_waits_for_window_cleanup_without_locking_the_queue() {
        let service = Arc::new(WindowCoordinatorService::new());
        let finished = service.track_cleanup();
        let waiter = service.clone();
        let (exited, exit) = channel();
        let worker = std::thread::spawn(move || {
            waiter.wait_for_cleanup();
            exited.send(()).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut waiting = false;
        while Instant::now() < deadline {
            waiting = service
                .pending_cleanup
                .try_lock()
                .is_some_and(|queue| queue.is_empty());
            if waiting {
                break;
            }
            std::thread::yield_now();
        }
        let premature_exit = exit.try_recv();
        // The waiter must not hold the queue lock while another window closes.
        let second = waiting.then(|| service.track_cleanup());
        finished.send(()).unwrap();
        worker.join().unwrap();
        assert!(waiting);
        assert!(matches!(premature_exit, Err(TryRecvError::Empty)));
        exit.recv_timeout(Duration::from_secs(5)).unwrap();
        second.unwrap().send(()).unwrap();
        service.wait_for_cleanup();
    }

    pub(super) fn connection() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        conn.execute_batch(
            "CREATE TABLE app_state (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );",
        )
        .expect("create app_state table");
        conn
    }

    pub(super) fn add_window(service: &WindowCoordinatorService, label: &str, focus_order: usize) {
        service.records.lock().insert(
            label.to_string(),
            LiveWindowRecord {
                label: label.to_string(),
                bounds: None,
                maximized: false,
                focus_order,
                ready: false,
                pending_open_targets: Vec::new(),
                folder_claims: HashSet::new(),
                open_folders: Vec::new(),
                file_claims: HashMap::new(),
            },
        );
    }

    #[test]
    fn sibling_close_persists_live_windows_and_final_close_keeps_a_fallback() {
        let service = WindowCoordinatorService::new();
        let conn = connection();
        add_window(&service, "sibling", 1);
        add_window(&service, "final", 2);
        service.save_manifest_with(&conn).unwrap();

        assert!(matches!(
            service.mark_destroyed("sibling"),
            Some(WindowClose::Sibling)
        ));
        let manifest = service.current_manifest();
        assert_eq!(manifest.windows.len(), 1);
        assert_eq!(manifest.windows[0].label, "final");
        // Native destruction can outrun resource teardown for both windows.
        assert!(matches!(
            service.mark_destroyed("final"),
            Some(WindowClose::Final)
        ));
        service.remove_window("final");
        service.remove_window("sibling");
        service.save_manifest_with(&conn).unwrap();

        let reopened = WindowCoordinatorService::load_manifest(&conn).unwrap();
        assert_eq!(reopened.windows.len(), 1);
        assert_eq!(reopened.windows[0].label, "final");
    }

    #[test]
    fn explicit_quit_preserves_all_live_windows_before_teardown() {
        let service = WindowCoordinatorService::new();
        let conn = connection();
        add_window(&service, "workbench-a", 1);
        add_window(&service, "workbench-b", 2);
        service.request_exit();
        service.save_manifest_with(&conn).unwrap();

        assert!(matches!(
            service.mark_destroyed("workbench-a"),
            Some(WindowClose::Exit)
        ));
        service.remove_window("workbench-a");
        assert!(matches!(
            service.mark_destroyed("workbench-b"),
            Some(WindowClose::Exit)
        ));
        service.remove_window("workbench-b");
        let manifest = WindowCoordinatorService::load_manifest(&conn).unwrap();
        assert_eq!(manifest.windows.len(), 2);
        assert_eq!(manifest.windows[0].label, "workbench-a");
        assert_eq!(manifest.windows[1].label, "workbench-b");
    }

    #[test]
    fn test_focus_order_mru() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "workbench-a", 1);
        add_window(&service, "workbench-b", 2);

        service.record_focus("workbench-a");
        assert_eq!(
            service.get_focused_window_label().as_deref(),
            Some("workbench-a")
        );
        service.record_focus("workbench-b");
        assert_eq!(
            service.get_focused_window_label().as_deref(),
            Some("workbench-b")
        );
    }

    #[test]
    fn shared_file_occupancy_routes_to_the_latest_focused_window() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "first", 1);
        add_window(&service, "second", 2);
        let file = "/repo/src/main.rs";

        service.claim_file("first", file).unwrap();
        service.claim_file("second", file).unwrap();
        let routed = || service.most_recent_file_window(Path::new(file));
        assert_eq!(routed().as_deref(), Some("second"));
        service.record_focus("first");
        assert_eq!(routed().as_deref(), Some("first"));
        service.release_file("first", file).unwrap();
        assert_eq!(routed().as_deref(), Some("second"));
        service.mark_destroyed("second");
        assert_eq!(routed(), None);
        service.remove_window("second");
        assert!(service.reserve_worktree_roots(&["/repo".into()]).is_ok());
    }
}
