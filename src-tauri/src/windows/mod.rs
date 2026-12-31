mod manifest;
mod open;
mod quit;

pub(crate) use quit::{request_quit, QuitRequest};

use self::manifest::WindowManifestEntry;
pub use self::open::OpenTarget;
use axome_protocol::local::HostDirs;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use tauri::{
    webview::WebviewBuilder, LogicalPosition, LogicalSize, Manager, Size, WebviewUrl, Window,
    WindowBuilder, WindowEvent,
};

#[derive(Clone, Debug)]
struct LiveWindowRecord {
    entry: WindowManifestEntry,
    ready: bool,
    generation: String,
    quit: Option<tokio::sync::watch::Sender<Option<QuitRequest>>>,
    closing: bool,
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
    creating: usize,
    quitting_sequence: u64,
    quit: Option<quit::Attempt>,
    exiting: bool,
}

impl WindowRecords {
    fn most_recent(&self) -> Option<&LiveWindowRecord> {
        self.windows
            .values()
            .max_by_key(|record| record.entry.focus_order)
    }

    fn next_focus_order(&self) -> usize {
        self.most_recent()
            .map_or(1, |record| record.entry.focus_order.saturating_add(1))
    }

    fn window_mut(&mut self, label: &str) -> Result<&mut LiveWindowRecord, String> {
        self.windows
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))
    }
}

/// The workbench windows of this desktop: live records, their persisted
/// layout, and where both live on disk.
pub struct Windows {
    manifest_path: PathBuf,
    webview_dir: PathBuf,
    records: Mutex<WindowRecords>,
}

impl Windows {
    /// Debug builds keep their own layout and webview data beside release ones.
    pub fn new(app: &tauri::AppHandle, dirs: &HostDirs) -> Self {
        let dev = app.config().identifier.ends_with(".debug");
        let (manifest, webview) = if dev {
            ("windows-dev.json", "webview-dev")
        } else {
            ("windows.json", "webview")
        };
        Self::at(
            dirs.data.join("desktop").join(manifest),
            dirs.data.join(webview),
        )
    }

    fn at(manifest_path: PathBuf, webview_dir: PathBuf) -> Self {
        Self {
            manifest_path,
            webview_dir,
            records: Mutex::default(),
        }
    }

    pub fn create_workbench_window(
        &self,
        app: &tauri::AppHandle,
        entry: Option<WindowManifestEntry>,
    ) -> Result<Window, String> {
        {
            let mut records = self.records.lock();
            if records.exiting {
                return Err("Desktop is exiting".into());
            }
            records.creating += 1;
            records.abort();
        }
        let restoring = entry.is_some();
        let mut entry = entry.unwrap_or_else(|| WindowManifestEntry {
            label: format!("workbench-{}", uuid::Uuid::new_v4()),
            bounds: None,
            maximized: false,
            focus_order: self.records.lock().next_focus_order(),
        });
        let label = entry.label.clone();
        let builder = WindowBuilder::new(app, &label)
            .title(app.package_info().name.clone())
            .maximized(entry.maximized)
            .min_inner_size(800.0, 500.0);
        let (builder, valid_bounds, (initial_w, initial_h)) =
            manifest::restore_bounds(app, builder, entry.bounds.as_ref());
        let built = builder.build().and_then(|window| {
            let main_webview = WebviewBuilder::new(&label, WebviewUrl::App("index.html".into()))
                .data_directory(self.webview_dir.clone())
                .auto_resize();
            let initial_size = window
                .inner_size()
                .ok()
                .filter(|s| s.width > 0 && s.height > 0)
                .map(Size::Physical)
                .unwrap_or_else(|| Size::Logical(LogicalSize::new(initial_w, initial_h)));
            if let Err(err) =
                window.add_child(main_webview, LogicalPosition::new(0.0, 0.0), initial_size)
            {
                let _ = window.destroy();
                return Err(err);
            }
            Ok(window)
        });
        let window = {
            let mut records = self.records.lock();
            records.creating -= 1;
            let window =
                built.map_err(|error| format!("failed to create window {label}: {error}"))?;
            entry.bounds = valid_bounds;
            records.windows.insert(
                label.clone(),
                LiveWindowRecord {
                    entry,
                    ready: false,
                    generation: uuid::Uuid::new_v4().to_string(),
                    quit: None,
                    closing: false,
                    pending_open_targets: Vec::new(),
                },
            );
            window
        };

        let event_app = app.clone();
        let event_label = label.clone();
        let event_window = window.clone();
        window.on_window_event(move |event| {
            let Some(windows) = event_app.try_state::<Windows>() else {
                return;
            };
            match event {
                WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
                    windows.record_bounds(&event_label, &event_window, event);
                }
                WindowEvent::Focused(true) => {
                    windows.record_focus(&event_label);
                }
                WindowEvent::CloseRequested { api, .. } => {
                    // The first quit wait follows installation of the JS close listener.
                    let mut records = windows.records.lock();
                    let loading = records.windows.get(&event_label)
                        .is_some_and(|window| window.quit.is_none());
                    if records.quit.is_some() && loading {
                        records.abort();
                        api.prevent_close();
                    }
                }
                WindowEvent::Destroyed => {
                    let Some(close) = windows.mark_destroyed(&event_label) else {
                        return;
                    };
                    crate::deep_links::window_closed(&event_app, &event_label);
                    if matches!(close, WindowClose::Sibling) {
                        if let Err(error) = windows.save_manifest() {
                            tracing::error!(label = %event_label, %error, "Failed to persist window close");
                        }
                    }
                }
                _ => {}
            }
        });

        if !restoring {
            self.save_manifest().map_err(|error| error.to_string())?;
        }
        Ok(window)
    }

    fn record_focus(&self, label: &str) {
        let mut records = self.records.lock();
        let next = records.next_focus_order();
        if let Some(record) = records.windows.get_mut(label) {
            record.entry.focus_order = next;
        }
    }

    fn mark_destroyed(&self, label: &str) -> Option<WindowClose> {
        let mut records = self.records.lock();
        let entry = records.windows.remove(label)?.entry;
        records.abort();
        if records.exiting {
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
        let mut records = self.records.lock();
        if let Some(record) = records.windows.get_mut(label) {
            record.ready = false;
            record.generation = uuid::Uuid::new_v4().to_string();
            record.quit = None;
            record.closing = false;
            records.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn windows_in(dir: &tempfile::TempDir) -> Windows {
        Windows::at(
            dir.path().join("desktop/windows.json"),
            dir.path().join("webview"),
        )
    }

    pub(super) fn add_window(windows: &Windows, label: &str, focus_order: usize) {
        windows.records.lock().windows.insert(
            label.to_string(),
            LiveWindowRecord {
                entry: WindowManifestEntry {
                    label: label.to_string(),
                    bounds: None,
                    maximized: false,
                    focus_order,
                },
                ready: false,
                generation: "generation".into(),
                quit: None,
                closing: false,
                pending_open_targets: Vec::new(),
            },
        );
    }

    #[test]
    fn sibling_close_persists_live_windows_and_final_close_keeps_a_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let windows = windows_in(&dir);
        add_window(&windows, "sibling", 1);
        add_window(&windows, "final", 2);
        windows.save_manifest().unwrap();

        assert!(matches!(
            windows.mark_destroyed("sibling"),
            Some(WindowClose::Sibling)
        ));
        let manifest = windows.records.lock().manifest();
        assert_eq!(manifest.windows.len(), 1);
        assert_eq!(manifest.windows[0].label, "final");
        assert!(matches!(
            windows.mark_destroyed("final"),
            Some(WindowClose::Final)
        ));
        windows.save_manifest().unwrap();

        let reopened = windows.load_manifest().unwrap();
        assert_eq!(reopened.windows.len(), 1);
        assert_eq!(reopened.windows[0].label, "final");
    }

    #[test]
    fn explicit_quit_preserves_all_live_windows_before_teardown() {
        let dir = tempfile::tempdir().unwrap();
        let windows = windows_in(&dir);
        add_window(&windows, "workbench-a", 1);
        add_window(&windows, "workbench-b", 2);
        windows.request_exit().unwrap();

        assert!(matches!(
            windows.mark_destroyed("workbench-a"),
            Some(WindowClose::Exit)
        ));
        assert!(matches!(
            windows.mark_destroyed("workbench-b"),
            Some(WindowClose::Exit)
        ));
        let manifest = windows.load_manifest().unwrap();
        assert_eq!(manifest.windows.len(), 2);
        assert_eq!(manifest.windows[0].label, "workbench-a");
        assert_eq!(manifest.windows[1].label, "workbench-b");
    }

    #[test]
    fn test_focus_order_mru() {
        let dir = tempfile::tempdir().unwrap();
        let windows = windows_in(&dir);
        add_window(&windows, "workbench-a", 1);
        add_window(&windows, "workbench-b", 2);

        windows.record_focus("workbench-a");
        assert_eq!(
            windows.get_focused_window_label().as_deref(),
            Some("workbench-a")
        );
        windows.record_focus("workbench-b");
        assert_eq!(
            windows.get_focused_window_label().as_deref(),
            Some("workbench-b")
        );
    }
}
