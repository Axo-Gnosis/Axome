use crate::windows::Windows;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager, WebviewWindow};
use tauri_plugin_deep_link::DeepLinkExt;

/// The lone URL argument the deep-link plugin claims (it ignores URLs mixed
/// with other arguments).
pub(crate) fn deep_link_arg(argv: &[String]) -> Option<tauri::Url> {
    let [_, arg] = argv else { return None };
    tauri::Url::parse(arg)
        .ok()
        .filter(|url| matches!(url.scheme(), "axome-pair" | "axome"))
}

/// Resolve existing launch paths lexically, preserving symlink path forms.
/// Workspace links pass through raw; the frontend parses them.
pub(crate) fn launch_path_args(argv: &[String], cwd: Option<&Path>) -> Vec<String> {
    argv.iter()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .filter_map(|arg| {
            if arg.starts_with("axome://") {
                return Some(arg.clone());
            }
            let path = match tauri::Url::parse(arg) {
                Ok(url) if url.scheme() == "file" => {
                    if url.query().is_some() || url.fragment().is_some() {
                        return None;
                    }
                    url.to_file_path().ok()?
                }
                _ => PathBuf::from(arg),
            };
            let path = if path.is_absolute() {
                path
            } else {
                cwd?.join(path)
            };
            let path = axome_protocol::paths::normalize_absolute_path(&path);
            (path.is_file() || path.is_dir()).then(|| path.to_string_lossy().into_owned())
        })
        .collect()
}

#[derive(Default)]
pub struct DeepLinks(Mutex<PendingLinks>);

#[derive(Default)]
struct PendingLinks {
    window: Option<String>,
    urls: Vec<String>,
}

impl PendingLinks {
    fn take(&mut self, window: &str) -> Vec<String> {
        if self.window.as_deref() != Some(window) {
            return Vec::new();
        }
        std::mem::take(&mut self.urls)
    }
}

pub fn init(app: &tauri::AppHandle) -> Result<(), tauri_plugin_deep_link::Error> {
    if let Some(urls) = app.deep_link().get_current()? {
        open(app, urls);
    }
    let handle = app.clone();
    app.deep_link().on_open_url(move |event| {
        open(&handle, event.urls());
    });
    Ok(())
}

/// Only pairing links (which carry secrets) use the separate deep-link queue.
fn open(app: &tauri::AppHandle, urls: Vec<tauri::Url>) {
    let mut pairing: Vec<String> = Vec::new();
    for url in urls {
        match url.scheme() {
            "axome" => {
                if let Err(error) = app.state::<Windows>().route_open_path(app, url.as_str()) {
                    tracing::error!(%url, %error, "Workspace open request refused");
                }
            }
            "axome-pair" => pairing.push(url.into()),
            _ => {}
        }
    }
    if pairing.is_empty() {
        return;
    }
    {
        let links = app.state::<DeepLinks>();
        let mut pending = links.0.lock();
        pending.urls.extend(pairing);
        pending.window = app.state::<Windows>().get_focused_window_label();
    }
    notify(app);
}

pub fn window_closed(app: &tauri::AppHandle, label: &str) {
    {
        let links = app.state::<DeepLinks>();
        let mut pending = links.0.lock();
        if pending.window.as_deref() == Some(label) {
            pending.window = None;
        }
    }
    notify(app);
}

/// Signal only the chosen workbench. URLs (including pairing secrets) stay in
/// the queue until that window claims them; late listeners drain on mount too.
pub fn notify(app: &tauri::AppHandle) {
    let links = app.state::<DeepLinks>();
    let window = {
        let mut pending = links.0.lock();
        if pending.urls.is_empty() {
            return;
        }
        if pending
            .window
            .as_deref()
            .and_then(|label| app.get_webview_window(label))
            .is_none()
        {
            pending.window = app.state::<Windows>().get_focused_window_label();
        }
        pending.window.clone()
    };
    if let Some(label) = window {
        if let Err(error) = app.emit_to(label.as_str(), "deep-link-open", ()) {
            tracing::warn!("Failed to signal queued deep link: {error}");
        }
    }
}

#[tauri::command]
pub fn deep_link_take(window: WebviewWindow) -> Vec<String> {
    window
        .app_handle()
        .state::<DeepLinks>()
        .0
        .lock()
        .take(window.label())
}

#[cfg(test)]
mod tests {
    use super::{launch_path_args, PendingLinks};

    #[test]
    fn only_target_window_can_claim_each_delivery_once() {
        let link = "axome-pair://pair?token=secret";
        let mut pending = PendingLinks {
            window: Some("workbench-a".into()),
            urls: vec![link.into()],
        };
        assert!(pending.take("workbench-b").is_empty());
        assert_eq!(pending.take("workbench-a"), vec![link]);
        assert!(pending.take("workbench-a").is_empty());
        pending.urls.push(link.into());
        assert_eq!(pending.take("workbench-a"), vec![link]);
    }

    #[test]
    fn launch_path_args_ignores_argv0_and_flags_and_uses_cwd_for_relative_paths() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("cwd");
        let project = root.path().join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&project).unwrap();

        // argv[0] is the binary; leading '-' flags must be skipped.
        let argv = vec!["axome".into(), "--some-flag".into(), "../project".into()];
        let resolved = launch_path_args(&argv, Some(cwd.as_path()));

        assert_eq!(resolved, vec![project.to_string_lossy().into_owned()]);
    }

    #[test]
    fn launch_path_args_returns_empty_for_missing_path() {
        let argv = vec!["axome".into(), "/nonexistent/path/xyz".into()];
        assert!(launch_path_args(&argv, None).is_empty());
    }

    #[test]
    fn launch_path_args_decodes_local_file_uris_and_rejects_remote_hosts() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project #1 %");
        std::fs::create_dir(&project).unwrap();
        let uri = tauri::Url::from_directory_path(&project).unwrap();
        let expected = project.to_string_lossy().into_owned();
        for uri in [
            uri.to_string(),
            uri.as_str().replacen("file:///", "file://localhost/", 1),
        ] {
            assert_eq!(
                launch_path_args(&["axome".into(), uri], None),
                vec![expected.clone()]
            );
        }
        for uri in [
            uri.as_str().replacen("file:///", "file://remote/", 1),
            format!("{uri}?query"),
            format!("{uri}#fragment"),
        ] {
            assert!(launch_path_args(&["axome".into(), uri], None).is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn launch_path_args_preserves_symlink_path_form() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real-project");
        let link = root.path().join("project-link");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let argv = vec!["axome".into(), link.to_string_lossy().into_owned()];
        let resolved = launch_path_args(&argv, None);

        assert_eq!(resolved, vec![link.to_string_lossy().into_owned()]);
    }
}
