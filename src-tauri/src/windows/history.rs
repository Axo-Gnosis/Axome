//! Closed sibling windows share the tab-undo order, not the startup manifest.
use super::*;

const MAX_CLOSED_WINDOWS: usize = 20;

impl WindowCoordinatorService {
    pub fn record_tab_close(&self) -> usize {
        self.records.lock().next_close_sequence()
    }

    pub fn has_closed_windows(&self) -> bool {
        !self.closed_windows.lock().is_empty()
    }

    pub fn reopen_closed_window(
        &self,
        app: &tauri::AppHandle,
        after: Option<usize>,
    ) -> Result<bool, String> {
        let Some((sequence, closed)) = self.take_closed_window(after) else {
            return Ok(false);
        };
        // Host owner labels stay tombstoned for the process lifetime.
        let entry = WindowManifestEntry {
            label: format!("workbench-{}", uuid::Uuid::new_v4()),
            focus_order: self.next_focus_order(),
            ..closed.entry.clone()
        };
        let state = app.state::<AppState>();
        let key = format!("workbench:{}", entry.label);
        let result = AppStateKvService::put(state.host.db.write().conn(), &key, &closed.snapshot);
        if let Err(error) =
            result.and_then(|()| self.create_workbench_window(app, Some(entry)).map(|_| ()))
        {
            if let Err(cleanup) = AppStateKvService::delete(state.host.db.write().conn(), &key) {
                tracing::warn!(%cleanup, "Failed to remove unused window snapshot");
            }
            self.remember_closed_window(sequence, closed);
            self.emit_closed_window_availability(app);
            return Err(error);
        }
        self.emit_closed_window_availability(app);
        self.save_manifest(app)?;
        Ok(true)
    }

    pub(super) fn take_closed_window(&self, after: Option<usize>) -> Option<(usize, ClosedWindow)> {
        let mut closed = self.closed_windows.lock();
        let (sequence, _) = closed.last_key_value()?;
        if after.is_some_and(|after| *sequence <= after) {
            return None;
        }
        closed.pop_last()
    }

    pub(super) fn remember_closed_window(&self, sequence: usize, window: ClosedWindow) {
        let mut closed = self.closed_windows.lock();
        closed.insert(sequence, window);
        if closed.len() > MAX_CLOSED_WINDOWS {
            closed.pop_first();
        }
    }

    pub(super) fn emit_closed_window_availability(&self, app: &tauri::AppHandle) {
        let closed = self.closed_windows.lock();
        if let Err(error) = app.emit("closed-window-availability", !closed.is_empty()) {
            tracing::warn!(%error, "Failed to notify windows of close history");
        }
    }
}
