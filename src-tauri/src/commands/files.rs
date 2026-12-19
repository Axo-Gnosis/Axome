use crate::app_state::AppState;
use axome_protocol::errors::ApiError;

#[tauri::command]
pub async fn files_watch_dirs(
    window: tauri::WebviewWindow,
    project_path: String,
    dirs: Vec<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .router
        .files_watch_dirs(window.label().to_string(), project_path, dirs)
        .await
}

#[tauri::command]
pub async fn file_read_stream(
    state: tauri::State<'_, AppState>,
    window: tauri::WebviewWindow,
    request_id: String,
    project_path: String,
    file_path: String,
    version: String,
    size: u64,
) -> Result<axome_protocol::files::FileContent, ApiError> {
    use tauri::Emitter;
    state.router.read_file_stream(window.label(), &request_id, project_path.clone(), file_path.clone(), version, size, |bytes, total| {
        let _ = window.emit("file-read-progress", serde_json::json!({
            "requestId": request_id, "folderPath": project_path, "filePath": file_path, "bytes": bytes, "total": total,
        }));
    }).await
}

#[tauri::command]
pub async fn file_read_bytes(
    state: tauri::State<'_, AppState>,
    window: tauri::WebviewWindow,
    request_id: String,
    project_path: String,
    file_path: String,
    version: String,
    size: u64,
) -> Result<tauri::ipc::Response, ApiError> {
    let bytes = state
        .router
        .read_file_bytes(
            window.label(),
            &request_id,
            project_path,
            file_path,
            version,
            size,
        )
        .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn file_watch(
    state: tauri::State<'_, AppState>,
    window: tauri::WebviewWindow,
    request_id: String,
    project_path: String,
    file_path: String,
    events: tauri::ipc::Channel<axome_protocol::rpc::FileWatchDown>,
) -> Result<(), ApiError> {
    state
        .router
        .watch_file(window.label(), &request_id, project_path, file_path, events)
        .await
}

#[tauri::command]
pub fn file_read_stream_cancel(
    state: tauri::State<'_, AppState>,
    window: tauri::WebviewWindow,
    request_id: String,
) {
    state.router.cancel_file_read(window.label(), &request_id);
}
