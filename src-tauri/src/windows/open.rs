use super::Windows;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OpenTarget {
    /// A raw `axome://<machine>/<path>` link; the frontend parses it.
    Link {
        url: String,
    },
    Folder {
        folder_path: String,
    },
    File {
        folder_path: String,
        /// Absolute file path.
        path: String,
    },
}

impl OpenTarget {
    fn from_path(path: &str) -> Result<Self, String> {
        // ponytail: a link to a file on another machine opens as a folder; telling
        // files from folders there needs the service to resolve the path.
        if path.starts_with("axome://") {
            return Ok(Self::Link { url: path.into() });
        }
        let canonical = Path::new(path)
            .canonicalize()
            .map_err(|error| format!("Cannot open path {path}: {error}"))?;
        let path = canonical
            .to_str()
            .ok_or("open path is not UTF-8")?
            .to_owned();
        if canonical.is_dir() {
            return Ok(Self::Folder { folder_path: path });
        }
        if !canonical.is_file() {
            return Err(format!("Open target is neither a file nor folder: {path}"));
        }
        let folder = git_root(&canonical)
            .or_else(|| canonical.parent().map(Path::to_path_buf))
            .ok_or("file has no parent")?;
        Ok(Self::File {
            folder_path: folder.to_string_lossy().into_owned(),
            path,
        })
    }
}

impl Windows {
    pub fn route_open_path(&self, app: &tauri::AppHandle, path: &str) -> Result<(), String> {
        let target = OpenTarget::from_path(path)?;
        let label = self.show_workbench(app)?;
        let ready = {
            let mut records = self.records.lock();
            let record = records.window_mut(&label)?;
            // Keep the target through reloads until the async handler acknowledges it.
            record.pending_open_targets.push(target.clone());
            record.ready
        };
        if ready {
            emit_target(app, &label, target)?;
        }
        Ok(())
    }

    pub fn get_focused_window_label(&self) -> Option<String> {
        self.records
            .lock()
            .most_recent()
            .map(|record| record.entry.label.clone())
    }

    pub(crate) fn show_workbench(&self, app: &tauri::AppHandle) -> Result<String, String> {
        let Some(window) = self
            .get_focused_window_label()
            .and_then(|label| app.get_webview_window(&label))
        else {
            return Ok(self.create_workbench_window(app, None)?.label().to_owned());
        };
        let label = window.label();
        if let Err(error) = window.unminimize() {
            tracing::warn!(%label, %error, "Failed to unminimize window");
        }
        if let Err(error) = window.show() {
            tracing::warn!(%label, %error, "Failed to show window");
        }
        if let Err(error) = window.set_focus() {
            tracing::warn!(%label, %error, "Failed to focus window");
        }
        Ok(label.to_owned())
    }

    pub fn mark_ready(&self, label: &str, app: &tauri::AppHandle) -> Result<(), String> {
        let targets = {
            let mut records = self.records.lock();
            let record = records.window_mut(label)?;
            record.ready = true;
            record.pending_open_targets.clone()
        };
        for target in targets {
            emit_target(app, label, target)?;
        }
        crate::deep_links::notify(app);
        Ok(())
    }

    pub fn open_target_finished(&self, label: &str, target: &OpenTarget) -> Result<(), String> {
        let mut records = self.records.lock();
        let record = records.window_mut(label)?;
        if let Some(index) = record
            .pending_open_targets
            .iter()
            .position(|pending| pending == target)
        {
            record.pending_open_targets.remove(index);
        }
        Ok(())
    }
}

fn emit_target(app: &tauri::AppHandle, label: &str, target: OpenTarget) -> Result<(), String> {
    app.emit_to(label, "open-target", target)
        .map_err(|error| format!("failed to emit open target to {label}: {error}"))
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
    Path::new(
        std::str::from_utf8(&output.stdout)
            .ok()?
            .strip_suffix('\n')?,
    )
    .canonicalize()
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_file_uses_git_root_or_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let parent = root.join("nested");
        std::fs::create_dir(&parent).unwrap();
        let file = parent.join("file");
        std::fs::write(&file, "").unwrap();
        let target = || OpenTarget::from_path(file.to_str().unwrap()).unwrap();
        let expected = |folder: &Path| OpenTarget::File {
            folder_path: folder.to_str().unwrap().into(),
            path: file.to_str().unwrap().into(),
        };
        assert_eq!(target(), expected(&parent));
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&root)
            .status()
            .unwrap()
            .success());
        assert_eq!(target(), expected(&root));
    }
}
