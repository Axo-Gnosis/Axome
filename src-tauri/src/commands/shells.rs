use super::runs::view_subscriber;
use crate::app_state::AppState;
use axome_core::errors::ApiError;
use axome_protocol::pty::PtyEvent;

#[tauri::command]
pub async fn shell_start(
    run_id: String,
    folder_path: String,
    preset: Option<String>,
    cols: u16,
    rows: u16,
    view_id: String,
    output: tauri::ipc::Channel<Vec<u8>>,
    events: tauri::ipc::Channel<PtyEvent>,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
) -> Result<u64, ApiError> {
    let subscriber = view_subscriber(&state, &window, view_id, output, events)?;
    state
        .router
        .shell_start(run_id, folder_path, preset, cols, rows, subscriber)
        .await
}
