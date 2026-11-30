use super::WindowCoordinatorService;
use crate::app_state::AppState;
use axome_core::services::settings_resolution::resolve_effective_settings_for_folder_path;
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
        folder_path: String,
        /// Project-relative to `folder_path`.
        file_path: String,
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
        let state = app.state::<AppState>();
        let window = resolve_effective_settings_for_folder_path(&state.host.dirs, None)
            .settings
            .window;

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

        if let Some(label) = self.most_recent_file_window(&canonical) {
            focus_window(app, &label);
            let folder = self
                .longest_claimed_folder(&canonical)
                .map(|(_, path)| path)
                .unwrap_or_else(|| canonical.parent().unwrap_or(Path::new("/")).to_path_buf());
            return self.queue_open_target(&label, file_target(&folder, &canonical), app);
        }

        let claimed = self.longest_claimed_folder(&canonical);
        let folder = claimed
            .as_ref()
            .map(|(_, path)| path.clone())
            .or_else(|| git_root(&canonical))
            .or_else(|| canonical.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("/"));
        let target = file_target(&folder, &canonical);
        match window.external_file_open_mode {
            ExternalFileOpenMode::PreferFolder => {
                if let Some((label, _)) = claimed {
                    self.queue_open_target(&label, target, app)
                } else {
                    self.open_window_with_target(app, target)
                }
            }
            ExternalFileOpenMode::FocusedWindow => {
                if let Some(label) = self.get_focused_window_label() {
                    self.queue_open_target(&label, target, app)
                } else {
                    self.open_window_with_target(app, target)
                }
            }
            ExternalFileOpenMode::NewWindow => self.open_window_with_target(app, target),
        }
    }

    fn route_open_folder(&self, app: &tauri::AppHandle, folder_path: String) -> Result<(), String> {
        let state = app.state::<AppState>();
        let mode = resolve_effective_settings_for_folder_path(&state.host.dirs, None)
            .settings
            .window
            .external_folder_open_mode;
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

    fn longest_claimed_folder(&self, file: &Path) -> Option<(String, PathBuf)> {
        self.records
            .lock()
            .values()
            .flat_map(|record| {
                record
                    .folder_claims
                    .iter()
                    .filter(move |folder| file.starts_with(folder))
                    .map(move |folder| (record.label.clone(), record.focus_order, folder.clone()))
            })
            .max_by(|left, right| {
                left.2
                    .components()
                    .count()
                    .cmp(&right.2.components().count())
                    .then(left.1.cmp(&right.1))
            })
            .map(|(label, _, folder)| (label, folder))
    }
}

/// `folder` is always an ancestor of `file` here (claimed folder, git root, or parent dir).
fn file_target(folder: &Path, file: &Path) -> OpenTarget {
    let relative = file
        .strip_prefix(folder)
        .expect("open-target folder is an ancestor of the file");
    OpenTarget::File {
        folder_path: folder.to_string_lossy().into_owned(),
        file_path: relative.to_string_lossy().into_owned(),
    }
}

fn git_root(file: &Path) -> Option<PathBuf> {
    axome_core::services::git::GitService::repo_root(file.parent()?)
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
    fn test_longest_ancestor_and_exact_file_routing() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "workbench-root", 3);
        add_window(&service, "workbench-src", 1);
        let file = Path::new("/repo/src/lib.rs");
        service
            .claim_folder("workbench-root", PathBuf::from("/repo"))
            .unwrap();
        service
            .claim_folder("workbench-src", PathBuf::from("/repo/src"))
            .unwrap();

        let (owner, folder) = service
            .longest_claimed_folder(file)
            .expect("folder claim matches");
        assert_eq!(owner, "workbench-src");
        assert_eq!(folder, Path::new("/repo/src"));

        service
            .claim_file("workbench-root", file.to_str().unwrap())
            .unwrap();
        assert_eq!(
            service.most_recent_file_window(file).as_deref(),
            Some("workbench-root")
        );

        match file_target(&folder, file) {
            OpenTarget::File {
                folder_path,
                file_path,
            } => {
                assert_eq!(folder_path, "/repo/src");
                assert_eq!(file_path, "lib.rs");
            }
            other => panic!("expected file target, got {other:?}"),
        }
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
            file_path: "src/file".into(),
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
