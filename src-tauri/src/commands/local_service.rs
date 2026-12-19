use crate::{
    app_state::AppState,
    service::{LocalService, LocalServiceStatus},
};
use axome_client::local;
use axome_protocol::{errors::ApiError, local::HostDirs};
use std::sync::Arc;
use tauri::State;

// Until the desktop switches carriers, startup belongs to the router.
#[tauri::command(rename = "local_service_status")]
pub fn service_status(
    state: State<'_, AppState>,
    service: State<'_, Arc<LocalService>>,
) -> serde_json::Value {
    match service.status() {
        None | Some(LocalServiceStatus::Starting) => {
            serde_json::json!(state.router.local_service_status())
        }
        Some(status) => serde_json::json!(status),
    }
}

#[tauri::command]
pub fn local_service_retry(state: State<'_, AppState>, service: State<'_, Arc<LocalService>>) {
    service.retry();
    state.router.retry_local();
}

#[tauri::command]
pub async fn local_service_restart(
    state: State<'_, AppState>,
    service: State<'_, Arc<LocalService>>,
) -> Result<(), ApiError> {
    tokio::task::spawn_blocking(move || {
        let dirs = HostDirs::from_env().map_err(ApiError::Internal)?;
        let service =
            local::discover_running(&dirs).map_err(|error| ApiError::Remote(error.to_string()))?;
        if !service.managed {
            return Err(ApiError::InvalidArgument(
                "This service was started by hand; restart it there".into(),
            ));
        }
        local::restart_unit().map_err(|error| ApiError::Remote(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))??;
    local_service_retry(state, service);
    Ok(())
}

#[tauri::command]
pub async fn local_service_stop(
    state: State<'_, AppState>,
    service: State<'_, Arc<LocalService>>,
) -> Result<(), ApiError> {
    state.router.hold_local_autostart();
    service.hold_autostart();
    let result = service.quit().await;
    if result.is_err() {
        local_service_retry(state, service);
    }
    result
}
