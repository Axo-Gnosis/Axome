use crate::app_state::AppState;
use crate::host_events::channel_sink;
use crate::router::Target;
use crate::windows::{
    ClaimFileResult, OpenTarget, TabTransferExportPayload, TabTransferInitiateParams,
};
use axome_core::{errors::ApiError, services::pty::PtySubscriber};
use axome_protocol::pty::PtyEvent;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, State, WebviewWindow};

#[tauri::command]
pub fn window_create(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<OpenTarget>,
) -> Result<String, ApiError> {
    match target {
        Some(target) => state.windows.create_window_with_target(&app, target),
        None => state
            .windows
            .create_workbench_window(&app, None)
            .map(|window| window.label().to_string()),
    }
    .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_ready(
    window: WebviewWindow,
    restored_task_runs: Vec<String>,
    state: State<'_, AppState>,
) -> Result<bool, ApiError> {
    let host = state.host.clone();
    let owner = window.label().to_owned();
    let admission = host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        host.release_unrestored_tasks(&owner, &restored_task_runs.into_iter().collect())
    })
    .await??;
    let pending_groups = state.windows.has_group_transfer_for(window.label());
    state
        .windows
        .mark_ready(window.label(), window.app_handle())
        .map(|targets| !targets.is_empty() || pending_groups)
        .map_err(ApiError::Internal)
}

#[tauri::command]
pub fn window_open_target_finished(
    window: WebviewWindow,
    target: OpenTarget,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .windows
        .open_target_finished(window.label(), &target)
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn pty_pause(
    window: WebviewWindow,
    run_id: String,
    state: State<'_, AppState>,
) -> Result<u64, ApiError> {
    let host = state.host.clone();
    let owner = window.label().to_owned();
    let admission = host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        host.pty.pause_owned(&run_id, &owner)
    })
    .await?
    .map_err(ApiError::Pty)
}

#[tauri::command]
pub async fn pty_attach(
    window: WebviewWindow,
    transfer_id: String,
    run_id: String,
    output: tauri::ipc::Channel<Vec<u8>>,
    events: tauri::ipc::Channel<PtyEvent>,
    state: State<'_, AppState>,
) -> Result<u64, ApiError> {
    let host = state.host.clone();
    let windows = state.windows.clone();
    let owner = window.label().to_owned();
    let subscriber = PtySubscriber {
        output: channel_sink(output),
        events: channel_sink(events),
    };
    let admission = host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        windows.attach_transfer_pty(&transfer_id, &owner, &run_id, subscriber, &host.pty)
    })
    .await?
    .map_err(ApiError::Pty)
}

#[tauri::command]
pub fn window_claim_file(
    window: WebviewWindow,
    file_path: String,
    tab_id: String,
    reveal: Option<serde_json::Value>,
    state: State<'_, AppState>,
) -> Result<ClaimFileResult, ApiError> {
    let file = resolve_file_path(&file_path)?;
    state
        .windows
        .claim_file(&window, file, tab_id, reveal)
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub fn window_release_file(
    window: WebviewWindow,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    let file = resolve_file_path(&file_path)?;
    state
        .windows
        .release_file(window.label(), &file)
        .map_err(ApiError::InvalidArgument)
}
#[tauri::command]
pub async fn window_transfer_initiate(
    app: AppHandle,
    window: WebviewWindow,
    params: TabTransferInitiateParams,
    state: State<'_, AppState>,
) -> Result<String, ApiError> {
    let owner = window.label().to_owned();
    let windows = state.windows.clone();
    let admission = state.host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        windows.initiate_tab_transfer(&app, &owner, params)
    })
    .await?
    .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_transfer_source_exported(
    app: AppHandle,
    window: WebviewWindow,
    payload: TabTransferExportPayload,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    let windows = state.windows.clone();
    let owner = window.label().to_owned();
    let admission = state.host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        windows.source_export_ready(&app, &owner, payload)
    })
    .await?
    .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_transfer_target_staged(
    app: AppHandle,
    window: WebviewWindow,
    transfer_id: String,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    let windows = state.windows.clone();
    let owner = window.label().to_owned();
    let admission = state.host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        windows.target_stage_ready(&app, &owner, &transfer_id)
    })
    .await?
    .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_transfer_abort(
    app: AppHandle,
    window: WebviewWindow,
    transfer_id: String,
    reason: String,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    let windows = state.windows.clone();
    let owner = window.label().to_owned();
    let admission = state.host.admission.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        windows.abort_tab_transfer_as(&app, &owner, &transfer_id, &reason)
    })
    .await?
    .map_err(ApiError::Internal)
}

#[tauri::command]
pub async fn window_group_handoff(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    source_window: String,
    server: String,
    workbench_id: String,
    index: usize,
    target_window: Option<String>,
) -> Result<(), ApiError> {
    state
        .windows
        .group_handoff(
            &app,
            window.label(),
            source_window,
            server,
            workbench_id,
            index,
            target_window,
        )
        .await
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_group_exported(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    transfer_id: String,
    attachment_id: String,
    tabs: Vec<serde_json::Value>,
    active_tab_id: Option<String>,
    model_states: Vec<serde_json::Value>,
) -> Result<(), ApiError> {
    state
        .windows
        .group_exported(
            &app,
            window.label(),
            &transfer_id,
            attachment_id,
            tabs,
            active_tab_id,
            model_states,
        )
        .await
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_group_staged(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), ApiError> {
    state
        .windows
        .group_staged(&app, window.label(), &transfer_id)
        .await
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub async fn window_group_abort(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    transfer_id: String,
    reason: String,
) -> Result<(), ApiError> {
    state
        .windows
        .group_abort(&app, window.label(), &transfer_id, &reason)
        .await
        .map_err(ApiError::Internal)
}

#[tauri::command]
pub fn window_close(window: WebviewWindow) -> Result<(), ApiError> {
    window
        .close()
        .map_err(|error| ApiError::Internal(error.to_string()))
}

#[tauri::command]
pub fn window_tab_closed(state: State<'_, AppState>) -> usize {
    state.windows.record_tab_close()
}

#[tauri::command]
pub fn window_closed_available(state: State<'_, AppState>) -> bool {
    state.windows.has_closed_windows()
}

#[tauri::command]
pub fn window_reopen_closed(
    app: AppHandle,
    state: State<'_, AppState>,
    after: Option<usize>,
) -> Result<bool, ApiError> {
    state
        .windows
        .reopen_closed_window(&app, after)
        .map_err(ApiError::Internal)
}

/// Claims are string keys, and a remote file has no local path to
/// canonicalize, so its `axome://` URI is the key.
fn resolve_file_path(file_path: &str) -> Result<PathBuf, ApiError> {
    if let Target::Remote { .. } = Target::parse(file_path)? {
        return Ok(PathBuf::from(file_path));
    }
    let path = std::path::absolute(Path::new(file_path))?;
    Ok(axome_core::services::folders::normalize_absolute_path(
        &path,
    ))
}
