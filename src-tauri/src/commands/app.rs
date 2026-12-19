use crate::app_state::AppState;
use crate::router::Target;
use axome_protocol::app::AppRuntimeInfo;
use axome_protocol::errors::ApiError;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use tauri_plugin_opener::OpenerExt;

#[derive(Serialize)]
pub struct ClipboardFiles {
    pub op: String,
    pub paths: Vec<String>,
}

#[tauri::command]
pub async fn app_runtime_info(app: tauri::AppHandle) -> Result<AppRuntimeInfo, ApiError> {
    tokio::task::spawn_blocking(move || {
        let package = app.package_info();
        read_runtime_info(package.name.clone(), package.version.to_string())
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))
}

#[tauri::command]
pub async fn service_runtime_info(
    state: tauri::State<'_, AppState>,
) -> Result<AppRuntimeInfo, ApiError> {
    state.router.service_runtime_info().await
}

#[tauri::command]
pub fn local_service_status(
    state: tauri::State<'_, AppState>,
) -> crate::router::LocalServiceStatus {
    state.router.local_service_status()
}

/// Return package metadata, process memory, and aggregate process-tree CPU time.
fn read_runtime_info(name: String, version: String) -> AppRuntimeInfo {
    let status = std::fs::read_to_string("/proc/self/status").ok();
    AppRuntimeInfo {
        name,
        version,
        memory_bytes: status
            .as_deref()
            .and_then(|value| parse_proc_status_value(value, "VmRSS:"))
            .and_then(|kib| kib.checked_mul(1024)),
        app_cpu_time_ticks: read_process_tree_cpu_time_ticks(std::process::id()),
        system_cpu_time_ticks: std::fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|value| parse_system_cpu_time_ticks(&value)),
        thread_count: status
            .as_deref()
            .and_then(|value| parse_proc_status_value(value, "Threads:"))
            .and_then(|value| u32::try_from(value).ok()),
        // Exclude the directory descriptor opened by read_dir itself.
        file_descriptor_count: std::fs::read_dir("/proc/self/fd")
            .ok()
            .map(|entries| entries.filter_map(Result::ok).count().saturating_sub(1) as u32),
    }
}

#[derive(Debug)]
struct ProcessStat {
    pid: u32,
    parent_pid: u32,
    cpu_time_ticks: u64,
}

fn read_process_tree_cpu_time_ticks(root_pid: u32) -> Option<u64> {
    let processes = std::fs::read_dir("/proc")
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let parsed = parse_process_stat(&stat)?;
            (parsed.pid == pid).then_some(parsed)
        })
        .collect::<Vec<_>>();

    process_tree_cpu_time_ticks(root_pid, &processes)
}

fn process_tree_cpu_time_ticks(root_pid: u32, processes: &[ProcessStat]) -> Option<u64> {
    let by_pid = processes
        .iter()
        .map(|process| (process.pid, process))
        .collect::<HashMap<_, _>>();
    if !by_pid.contains_key(&root_pid) {
        return None;
    }

    let mut children = HashMap::<u32, Vec<u32>>::new();
    for process in processes {
        children
            .entry(process.parent_pid)
            .or_default()
            .push(process.pid);
    }

    let mut total = 0u64;
    let mut stack = vec![root_pid];
    let mut visited = HashSet::new();
    while let Some(pid) = stack.pop() {
        if !visited.insert(pid) {
            continue;
        }
        let process = by_pid.get(&pid)?;
        total = total.checked_add(process.cpu_time_ticks)?;
        if let Some(process_children) = children.get(&pid) {
            stack.extend(process_children);
        }
    }
    Some(total)
}

fn parse_process_stat(stat: &str) -> Option<ProcessStat> {
    let name_start = stat.find('(')?;
    let name_end = stat.rfind(')')?;
    let pid = stat[..name_start].trim().parse::<u32>().ok()?;
    let mut fields = stat[name_end + 1..].split_whitespace();
    let parent_pid = fields.nth(1)?.parse::<u32>().ok()?;
    fields.nth(8)?;
    let cpu_time_ticks = (0..4)
        .try_fold(0i128, |total, _| {
            let value = fields.next()?.parse::<i64>().ok()?;
            total.checked_add(i128::from(value))
        })
        .and_then(|total| u64::try_from(total).ok())?;

    Some(ProcessStat {
        pid,
        parent_pid,
        cpu_time_ticks,
    })
}

fn parse_system_cpu_time_ticks(stat: &str) -> Option<u64> {
    let mut fields = stat
        .lines()
        .find(|line| line.starts_with("cpu "))?
        .split_whitespace()
        .skip(1);
    (0..8).try_fold(0u64, |total, _| {
        total.checked_add(fields.next()?.parse::<u64>().ok()?)
    })
}

fn parse_proc_status_value(status: &str, key: &str) -> Option<u64> {
    status
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|value| value.split_whitespace().next())
        .and_then(|value| value.parse().ok())
}

#[tauri::command]
pub async fn file_reveal(app: tauri::AppHandle, path: String) -> Result<(), ApiError> {
    crate::router::reject_remote("file_reveal", &path)?;
    // The Linux opener uses blocking zbus, which enters its own Tokio runtime.
    // Keep it off async workers to avoid a nested-runtime panic.
    tokio::task::spawn_blocking(move || {
        app.opener()
            .reveal_item_in_dir(path)
            .map_err(|error| ApiError::Internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?
}

/// Everything a URI path may not carry literally. `/` stays a separator, and
/// the RFC 3986 unreserved marks need no escape.
const URI_PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn encode_path(path: &str) -> impl std::fmt::Display + '_ {
    utf8_percent_encode(path, URI_PATH)
}

/// Clipboard URI to the path or `axome://` URI Axome names files by, or `None`
/// for a scheme naming something no workspace can reach.
///
/// Other applications write RFC 3986, so a name holding a space or `#` arrives
/// percent-encoded and must be decoded before it can be opened.
#[cfg(target_os = "linux")]
fn clipboard_uri_to_path(uri: &str) -> Option<String> {
    if let Some(rest) = uri.strip_prefix("file://") {
        // `file:///p` has an empty authority; `file://localhost/p` names this host.
        let path = rest.strip_prefix("localhost").unwrap_or(rest);
        if !path.starts_with('/') {
            return None;
        }
        return Some(percent_decode_str(path).decode_utf8_lossy().into_owned());
    }
    let remote = uri.strip_prefix("axome://")?;
    let separator = remote.find('/')?;
    let (server, path) = remote.split_at(separator);
    if server.is_empty() {
        return None;
    }
    let path = percent_decode_str(path).decode_utf8_lossy();
    Some(format!("axome://{server}{path}"))
}

/// Copy file paths to the system clipboard in file-manager format.
///
/// Writes both `x-special/gnome-copied-files` (Nautilus/Nemo/Caja/Thunar)
/// and `text/uri-list` mimetypes so pasting into a file manager moves
/// or copies the actual files, not text.
///
/// `op` is "copy" or "cut".
#[tauri::command]
pub async fn clipboard_copy_files(paths: Vec<String>, op: String) -> Result<(), ApiError> {
    if paths.is_empty() {
        return Err(ApiError::InvalidArgument("No paths provided".into()));
    }
    if op != "copy" && op != "cut" {
        return Err(ApiError::InvalidArgument(format!("Invalid op: {}", op)));
    }

    let uris = paths
        .iter()
        .map(|path| match Target::parse(path)? {
            Target::Local(_) => Ok(format!("file://{}", encode_path(path))),
            Target::Remote { server, path } => Ok(format!("axome://{server}{}", encode_path(path))),
        })
        .collect::<Result<Vec<String>, ApiError>>()?;
    // Format: "op\nuri1\nuri2"; NO trailing newline.
    let gnome_data = format!("{}\n{}", op, uris.join("\n"));
    // Drag-and-drop compat; WITH trailing newline per RFC 2483 + Nautilus.
    let uri_list = format!("{}\n", uris.join("\n"));

    copy_files_wayland(&gnome_data, &uri_list)
}

#[cfg(target_os = "linux")]
fn copy_files_wayland(gnome_data: &str, uri_list: &str) -> Result<(), ApiError> {
    use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};

    let sources = vec![
        MimeSource {
            source: Source::Bytes(gnome_data.as_bytes().to_vec().into_boxed_slice()),
            mime_type: MimeType::Specific("x-special/gnome-copied-files".into()),
        },
        MimeSource {
            source: Source::Bytes(uri_list.as_bytes().to_vec().into_boxed_slice()),
            mime_type: MimeType::Specific("text/uri-list".into()),
        },
    ];

    Options::new()
        .copy_multi(sources)
        .map_err(|e| ApiError::Internal(format!("wl-clipboard copy failed: {}", e)))
}

#[cfg(not(target_os = "linux"))]
fn copy_files_wayland(_gnome_data: &str, _uri_list: &str) -> Result<(), ApiError> {
    Err(ApiError::Internal(
        "File clipboard not implemented on this platform".into(),
    ))
}

/// Read file URIs + op (copy/cut) from the system clipboard.
///
/// Returns `None` if the clipboard doesn't contain a recognizable file list.
#[tauri::command]
pub async fn clipboard_read_files() -> Result<Option<ClipboardFiles>, ApiError> {
    read_clipboard_files()
}

#[cfg(target_os = "linux")]
fn read_clipboard_files() -> Result<Option<ClipboardFiles>, ApiError> {
    use std::io::Read;
    use wl_clipboard_rs::paste::{
        get_contents, ClipboardType, Error as PasteError, MimeType, Seat,
    };

    // Try x-special/gnome-copied-files first; it has op + uris.
    let gnome = get_contents(
        ClipboardType::Regular,
        Seat::Unspecified,
        MimeType::Specific("x-special/gnome-copied-files"),
    );
    match gnome {
        Ok((mut reader, _mime)) => {
            let mut body = String::new();
            reader
                .read_to_string(&mut body)
                .map_err(|e| ApiError::Internal(format!("clipboard read failed: {}", e)))?;
            if let Some(files) = parse_gnome_copied_files(&body) {
                return Ok(Some(files));
            }
        }
        Err(PasteError::NoMimeType) | Err(PasteError::ClipboardEmpty) => {}
        Err(e) => return Err(ApiError::Internal(format!("clipboard read failed: {}", e))),
    }

    // Fallback: text/uri-list; treat as copy.
    let uri_list = get_contents(
        ClipboardType::Regular,
        Seat::Unspecified,
        MimeType::Specific("text/uri-list"),
    );
    match uri_list {
        Ok((mut reader, _mime)) => {
            let mut body = String::new();
            reader
                .read_to_string(&mut body)
                .map_err(|e| ApiError::Internal(format!("clipboard read failed: {}", e)))?;
            let paths: Vec<String> = body
                .lines()
                .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
                .filter_map(|uri| clipboard_uri_to_path(uri.trim()))
                .collect();
            if !paths.is_empty() {
                return Ok(Some(ClipboardFiles {
                    op: "copy".into(),
                    paths,
                }));
            }
        }
        Err(PasteError::NoMimeType) | Err(PasteError::ClipboardEmpty) => {}
        Err(e) => return Err(ApiError::Internal(format!("clipboard read failed: {}", e))),
    }

    Ok(None)
}

#[cfg(target_os = "linux")]
fn parse_gnome_copied_files(body: &str) -> Option<ClipboardFiles> {
    let mut lines = body.lines();
    let op = lines.next()?;
    if op != "copy" && op != "cut" {
        return None;
    }
    let paths: Vec<String> = lines
        .filter(|l| !l.trim().is_empty())
        .filter_map(|uri| clipboard_uri_to_path(uri.trim()))
        .collect();
    if paths.is_empty() {
        return None;
    }
    Some(ClipboardFiles {
        op: op.to_string(),
        paths,
    })
}

#[cfg(not(target_os = "linux"))]
fn read_clipboard_files() -> Result<Option<ClipboardFiles>, ApiError> {
    Err(ApiError::Internal(
        "File clipboard not implemented on this platform".into(),
    ))
}

#[cfg(test)]
mod tests {
    /// A name holding a space or `#` survives the file clipboard in both
    /// directions: other file managers write RFC 3986, and read their own
    /// spelling back.
    #[cfg(target_os = "linux")]
    #[test]
    fn clipboard_uris_percent_round_trip() {
        use super::{clipboard_uri_to_path, encode_path, parse_gnome_copied_files};

        for path in ["/home/toph/my report #1.txt", "/srv/a b/c%d?e.txt"] {
            let uri = format!("file://{}", encode_path(path));
            assert!(!uri.contains(' '), "{uri}");
            assert_eq!(clipboard_uri_to_path(&uri).as_deref(), Some(path));
        }

        let remote = "axome://loop/srv/repo/a b.txt";
        assert_eq!(
            clipboard_uri_to_path("axome://loop/srv/repo/a%20b.txt").as_deref(),
            Some(remote)
        );

        // What Nautilus puts on the clipboard for a spaced name.
        let files = parse_gnome_copied_files(
            "cut\nfile:///home/toph/my%20report%20%231.txt\naxome://loop/srv/repo/a%20b.txt",
        )
        .expect("two files");
        assert_eq!(files.op, "cut");
        assert_eq!(
            files.paths,
            vec!["/home/toph/my report #1.txt".to_owned(), remote.to_owned()]
        );

        // Schemes no workspace can reach are dropped, not pasted blindly.
        assert_eq!(clipboard_uri_to_path("sftp://host/srv/x"), None);
        assert_eq!(clipboard_uri_to_path("axome://loop"), None);
    }
}
