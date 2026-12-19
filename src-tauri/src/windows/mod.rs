mod manifest;
mod open;

use self::manifest::{WindowBounds, WindowManifestEntry};
pub use self::open::OpenTarget;
use crate::app_state::AppState;
use axome_protocol::local::HostDirs;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

#[derive(Clone, Debug)]
struct LiveWindowRecord {
    label: String,
    bounds: Option<WindowBounds>,
    maximized: bool,
    focus_order: usize,
    ready: bool,
    pending_open_targets: Vec<OpenTarget>,
}

enum WindowClose {
    Exit,
    Final,
    Sibling,
}

#[derive(Default)]
struct WindowRecords {
    windows: HashMap<String, LiveWindowRecord>,
    final_window: Option<WindowManifestEntry>,
}

impl WindowRecords {
    fn most_recent(&self) -> Option<&LiveWindowRecord> {
        self.windows
            .values()
            .max_by_key(|record| record.focus_order)
    }

    fn next_focus_order(&self) -> usize {
        self.most_recent()
            .map_or(1, |record| record.focus_order.saturating_add(1))
    }

    fn window_mut(&mut self, label: &str) -> Result<&mut LiveWindowRecord, String> {
        self.windows
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))
    }
}

#[derive(Default)]
pub struct WindowCoordinatorService {
    records: Mutex<WindowRecords>,
    manifest_write: Mutex<()>,
    exit_requested: AtomicBool,
    pending_cleanup: Mutex<Vec<std::sync::mpsc::Receiver<()>>>,
}

impl WindowCoordinatorService {
    pub fn new() -> Self {
        Self::default()
    }

    fn track_cleanup(&self) -> std::sync::mpsc::Sender<()> {
        let (finished, pending) = std::sync::mpsc::channel();
        let mut cleanup = self.pending_cleanup.lock();
        cleanup.retain(|job| matches!(job.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        cleanup.push(pending);
        finished
    }

    /// Native close cleanup must finish before the final manifest save.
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
            focus_order: self.records.lock().next_focus_order(),
        });
        let label = entry.label.clone();
        let state = app.state::<AppState>();
        let webview_dir = if crate::app_state::is_dev_app(app) {
            "webview-dev"
        } else {
            "webview"
        };
        let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
            .data_directory(HostDirs::from_env()?.data.join(webview_dir))
            .title(app.package_info().name.clone())
            .maximized(entry.maximized)
            .min_inner_size(800.0, 500.0);
        let (builder, valid_bounds) = manifest::restore_bounds(app, builder, entry.bounds.as_ref());
        let window = builder
            .build()
            .map_err(|error| format!("failed to create window {label}: {error}"))?;

        self.records.lock().windows.insert(
            label.clone(),
            LiveWindowRecord {
                label: label.clone(),
                bounds: valid_bounds,
                maximized: entry.maximized,
                focus_order: entry.focus_order,
                ready: false,
                pending_open_targets: Vec::new(),
            },
        );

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

        if !restoring {
            self.save_manifest(&state.manifest_path)
                .map_err(|error| error.to_string())?;
        }
        Ok(window)
    }

    fn record_focus(&self, label: &str) {
        let mut records = self.records.lock();
        let next = records.next_focus_order();
        if let Some(record) = records.windows.get_mut(label) {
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
        let entry = records.windows.remove(label)?.manifest_entry();
        if self.is_exit_requested() {
            return Some(WindowClose::Exit);
        }
        if records.windows.is_empty() {
            records.final_window = Some(entry);
            return Some(WindowClose::Final);
        }
        Some(WindowClose::Sibling)
    }

    pub fn window_count(&self) -> usize {
        self.records.lock().windows.len()
    }

    pub(crate) fn mark_loading(&self, label: &str) {
        if let Some(record) = self.records.lock().windows.get_mut(label) {
            record.ready = false;
        }
    }
}

fn finish_window_close(app: &tauri::AppHandle, label: &str, close: WindowClose) {
    let state = app.state::<AppState>();
    crate::deep_links::window_closed(app, label);
    if matches!(close, WindowClose::Sibling) {
        if let Err(error) = state.windows.save_manifest(&state.manifest_path) {
            tracing::error!(%label, %error, "Failed to persist window close");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, TryRecvError};
    use std::sync::Arc;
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

    fn add_window(service: &WindowCoordinatorService, label: &str, focus_order: usize) {
        service.records.lock().windows.insert(
            label.to_string(),
            LiveWindowRecord {
                label: label.to_string(),
                bounds: None,
                maximized: false,
                focus_order,
                ready: false,
                pending_open_targets: Vec::new(),
            },
        );
    }

    #[test]
    fn sibling_close_persists_live_windows_and_final_close_keeps_a_fallback() {
        let service = WindowCoordinatorService::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop/windows.json");
        add_window(&service, "sibling", 1);
        add_window(&service, "final", 2);
        service.save_manifest(&path).unwrap();

        assert!(matches!(
            service.mark_destroyed("sibling"),
            Some(WindowClose::Sibling)
        ));
        let manifest = service.current_manifest();
        assert_eq!(manifest.windows.len(), 1);
        assert_eq!(manifest.windows[0].label, "final");
        assert!(matches!(
            service.mark_destroyed("final"),
            Some(WindowClose::Final)
        ));
        service.save_manifest(&path).unwrap();

        let reopened = WindowCoordinatorService::load_manifest(&path).unwrap();
        assert_eq!(reopened.windows.len(), 1);
        assert_eq!(reopened.windows[0].label, "final");
    }

    #[test]
    fn explicit_quit_preserves_all_live_windows_before_teardown() {
        let service = WindowCoordinatorService::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop/windows.json");
        add_window(&service, "workbench-a", 1);
        add_window(&service, "workbench-b", 2);
        service.request_exit();
        service.save_manifest(&path).unwrap();

        assert!(matches!(
            service.mark_destroyed("workbench-a"),
            Some(WindowClose::Exit)
        ));
        assert!(matches!(
            service.mark_destroyed("workbench-b"),
            Some(WindowClose::Exit)
        ));
        let manifest = WindowCoordinatorService::load_manifest(&path).unwrap();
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
}
