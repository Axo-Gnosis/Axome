use super::WindowCoordinatorService;
use crate::app_state::AppState;
use axome_protocol::settings::{ExternalFileOpenMode, ExternalFolderOpenMode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OpenTarget {
    Folder {
        folder_path: String,
    },
    File {
        /// Suggested owning pane; need not contain `path`.
        folder_path: String,
        /// Absolute file path.
        path: String,
    },
}

impl WindowCoordinatorService {
    pub fn route_open_path(&self, app: &tauri::AppHandle, path_str: &str) -> Result<(), String> {
        // Remote workspaces are URIs, not filesystem paths: nothing local to stat.
        if let crate::router::Target::Remote { .. } =
            crate::router::Target::parse(path_str).map_err(|error| error.to_string())?
        {
            return self.route_open_folder(app, path_str.to_string());
        }

        let requested = PathBuf::from(path_str);
        let canonical = requested
            .canonicalize()
            .map_err(|error| format!("Cannot open path {}: {error}", requested.display()))?;
        if canonical.is_dir() {
            return self.route_open_folder(
                app,
                canonical
                    .to_str()
                    .ok_or("open path is not UTF-8")?
                    .to_owned(),
            );
        }

        if !canonical.is_file() {
            return Err(format!(
                "Open target is neither a file nor folder: {}",
                canonical.display()
            ));
        }

        let mode = app
            .state::<AppState>()
            .router
            .window_settings()
            .external_file_open_mode;
        let (label, folder) = self.route_file(&canonical, mode);
        let folder = folder
            .or_else(|| git_root(&canonical))
            .or_else(|| canonical.parent().map(Path::to_path_buf))
            .ok_or("file has no parent")?;
        let target = OpenTarget::File {
            folder_path: folder.to_string_lossy().into_owned(),
            path: canonical.to_string_lossy().into_owned(),
        };
        match label {
            Some(label) => {
                focus_window(app, &label);
                self.queue_open_target(&label, target, app)
            }
            None => self.open_window_with_target(app, target),
        }
    }

    /// Window (`None` = new window) and owning folder (`None` = git root or parent) for a file.
    /// A window that already has the file open wins in every mode.
    fn route_file(
        &self,
        file: &Path,
        mode: ExternalFileOpenMode,
    ) -> (Option<String>, Option<PathBuf>) {
        if let Some(label) = self.most_recent_file_window(file) {
            let folder = self.visible_project(&label);
            return (Some(label), folder);
        }
        let focused = self.get_focused_window_label();
        let focused_project = focused
            .as_deref()
            .and_then(|label| self.visible_project(label));
        match mode {
            ExternalFileOpenMode::PreferFolder => {
                if focused_project
                    .as_ref()
                    .is_some_and(|folder| file.starts_with(folder))
                {
                    return (focused, focused_project);
                }
                match self.deepest_open_folder(file) {
                    Some((label, folder)) => (Some(label), Some(folder)),
                    None => (None, None),
                }
            }
            ExternalFileOpenMode::FocusedWindow => (focused, focused_project),
            ExternalFileOpenMode::NewWindow => (
                None,
                self.deepest_open_folder(file).map(|(_, folder)| folder),
            ),
        }
    }

    /// The project a window shows: its folder claim (one per window outside a switch).
    fn visible_project(&self, label: &str) -> Option<PathBuf> {
        let records = self.records.lock();
        records.get(label)?.folder_claims.iter().next().cloned()
    }

    /// The deepest visible or open project folder containing `file` in any window
    /// (ties: focus order).
    fn deepest_open_folder(&self, file: &Path) -> Option<(String, PathBuf)> {
        let records = self.records.lock();
        records
            .live_windows()
            .flat_map(|record| {
                record
                    .folder_claims
                    .iter()
                    .chain(&record.open_folders)
                    .filter(|folder| file.starts_with(folder))
                    .map(move |folder| (record, folder))
            })
            .max_by_key(|(record, folder)| (folder.components().count(), record.focus_order))
            .map(|(record, folder)| (record.label.clone(), folder.clone()))
    }

    pub fn set_open_folders(&self, label: &str, folders: Vec<String>) -> Result<(), String> {
        let mut records = self.records.lock();
        let record = records
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))?;
        record.open_folders = folders.into_iter().map(PathBuf::from).collect();
        Ok(())
    }

    fn route_open_folder(&self, app: &tauri::AppHandle, folder_path: String) -> Result<(), String> {
        let state = app.state::<AppState>();
        let mode = state.router.window_settings().external_folder_open_mode;
        let target = OpenTarget::Folder { folder_path };
        match mode {
            ExternalFolderOpenMode::FocusedWindow => match self.get_focused_window_label() {
                Some(label) => self.queue_open_target(&label, target, app),
                None => self.open_window_with_target(app, target),
            },
            ExternalFolderOpenMode::NewWindow => self.open_window_with_target(app, target),
        }
    }

    pub fn get_focused_window_label(&self) -> Option<String> {
        self.records
            .lock()
            .live_windows()
            .max_by_key(|record| record.focus_order)
            .map(|record| record.label.clone())
    }

    fn open_window_with_target(
        &self,
        app: &tauri::AppHandle,
        target: OpenTarget,
    ) -> Result<(), String> {
        self.records.lock().admit(&target.claim_target()?)?;
        let window = self.create_workbench_window(app, None)?;
        self.queue_open_target(window.label(), target, app)
    }

    pub fn mark_ready(&self, label: &str, app: &tauri::AppHandle) -> Result<(), String> {
        let targets = {
            let mut records = self.records.lock();
            let record = records
                .get_mut(label)
                .ok_or_else(|| format!("unknown window label: {label}"))?;
            record.ready = true;
            record.pending_open_targets.clone()
        };
        let window = app
            .get_webview_window(label)
            .ok_or_else(|| format!("window not found: {label}"))?;
        for target in targets {
            window
                .emit_to(window.label(), "open-target", target)
                .map_err(|error| format!("failed to emit open target to {label}: {error}"))?;
        }
        crate::deep_links::notify(app);
        Ok(())
    }

    pub fn queue_open_target(
        &self,
        label: &str,
        target: OpenTarget,
        app: &tauri::AppHandle,
    ) -> Result<(), String> {
        if self.queue_open_record(label, target.clone())? {
            let window = app
                .get_webview_window(label)
                .ok_or_else(|| format!("window not found: {label}"))?;
            window
                .emit_to(window.label(), "open-target", &target)
                .map_err(|error| format!("failed to emit open target to {label}: {error}"))?;
        }
        Ok(())
    }

    fn queue_open_record(&self, label: &str, target: OpenTarget) -> Result<bool, String> {
        let target_claim = target.claim_target()?;
        let mut records = self.records.lock();
        records.admit(&target_claim)?;
        let record = records
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))?;
        // Emission is not completion: opening/claiming a folder can await a remote host.
        record.pending_open_targets.push(target);
        Ok(record.ready)
    }

    pub fn open_target_finished(&self, label: &str, target: &OpenTarget) -> Result<(), String> {
        let mut records = self.records.lock();
        let record = records
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))?;
        if let Some(index) = record
            .pending_open_targets
            .iter()
            .position(|pending| pending == target)
        {
            record.pending_open_targets.remove(index);
        }
        Ok(())
    }

    pub(super) fn most_recent_file_window(&self, file: &Path) -> Option<String> {
        let file = file.to_str()?;
        self.records
            .lock()
            .live_windows()
            .filter(|record| record.file_claims.contains_key(file))
            .max_by_key(|record| record.focus_order)
            .map(|record| record.label.clone())
    }
}

fn git_root(file: &Path) -> Option<PathBuf> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(file.parent()?)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Path::new(std::str::from_utf8(&output.stdout).ok()?.trim())
        .canonicalize()
        .ok()
}

pub(crate) fn focus_window(app: &tauri::AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        if let Err(error) = window.unminimize() {
            tracing::warn!(%label, %error, "Failed to unminimize window");
        }
        if let Err(error) = window.show() {
            tracing::warn!(%label, %error, "Failed to show window");
        }
        if let Err(error) = window.set_focus() {
            tracing::warn!(%label, %error, "Failed to focus window");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::tests::add_window;

    #[test]
    fn file_routing_order() {
        use ExternalFileOpenMode::{FocusedWindow, NewWindow, PreferFolder};
        let service = WindowCoordinatorService::new();
        add_window(&service, "focused", 3);
        add_window(&service, "deep", 2);
        add_window(&service, "other", 1);
        service.claim_folder("focused", "/repo".into()).unwrap();
        service.claim_folder("deep", "/repo/src".into()).unwrap();
        service
            .set_open_folders("other", vec!["/lib".into()])
            .unwrap();
        service.claim_file("other", "/elsewhere/notes.md").unwrap();

        let route = |file: &str, mode| {
            let (label, folder) = service.route_file(Path::new(file), mode);
            (
                label,
                folder.map(|folder| folder.to_string_lossy().into_owned()),
            )
        };
        let at =
            |label: &str, folder: Option<&str>| (Some(label.to_owned()), folder.map(str::to_owned));
        for (file, mode, expected) in [
            // An exact claim wins everywhere, even outside every project root.
            ("/elsewhere/notes.md", PreferFolder, at("other", None)),
            ("/elsewhere/notes.md", NewWindow, at("other", None)),
            // The focused visible project beats a deeper project elsewhere.
            (
                "/repo/src/lib.rs",
                PreferFolder,
                at("focused", Some("/repo")),
            ),
            ("/lib/mod.rs", PreferFolder, at("other", Some("/lib"))),
            ("/tmp/x.rs", PreferFolder, (None, None)),
            ("/tmp/x.rs", FocusedWindow, at("focused", Some("/repo"))),
            (
                "/repo/src/lib.rs",
                NewWindow,
                (None, Some("/repo/src".into())),
            ),
        ] {
            assert_eq!(route(file, mode), expected, "{file} {mode:?}");
        }

        // Without the focused window's project, the deepest open project wins.
        service
            .release_folder("focused", Path::new("/repo"))
            .unwrap();
        assert_eq!(
            route("/repo/src/lib.rs", PreferFolder),
            at("deep", Some("/repo/src"))
        );
    }

    #[test]
    fn emitted_and_queued_opens_count_until_async_handler_finishes() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "queued", 1);
        add_window(&service, "ready", 2);
        service.records.lock().get_mut("ready").unwrap().ready = true;
        let root = "axome://shared/repo/a".to_owned();
        let queued = OpenTarget::Folder {
            folder_path: format!("{root}/child"),
        };
        let emitted = OpenTarget::File {
            folder_path: root.clone(),
            path: format!("{root}/src/file"),
        };
        assert!(!service.queue_open_record("queued", queued.clone()).unwrap());
        assert!(service.queue_open_record("ready", emitted.clone()).unwrap());
        assert!(service
            .reserve_worktree_roots(std::slice::from_ref(&root))
            .is_err());
        service.open_target_finished("queued", &queued).unwrap();
        assert!(service
            .reserve_worktree_roots(std::slice::from_ref(&root))
            .is_err());
        service.open_target_finished("ready", &emitted).unwrap();
        let held = service
            .reserve_worktree_roots(std::slice::from_ref(&root))
            .unwrap();
        assert!(service.queue_open_record("ready", emitted).is_err());
        assert!(service.queue_open_record("queued", queued).is_err());
        assert!(service
            .queue_open_record(
                "ready",
                OpenTarget::Folder {
                    folder_path: "axome://shared/repo/a2".into(),
                }
            )
            .is_ok());
        drop(held);
    }
}
