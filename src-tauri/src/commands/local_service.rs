use crate::app_state::AppState;
use axome_protocol::{errors::ApiError, local::HostDirs};
use axome_remote::local::{self, LocalServiceError};
use tauri::State;

#[tauri::command]
pub fn local_service_retry(state: State<'_, AppState>) {
    state.router.retry_local();
}

#[tauri::command]
pub async fn local_service_restart(state: State<'_, AppState>) -> Result<(), ApiError> {
    control_unit(local::restart_unit).await?;
    state.router.retry_local();
    Ok(())
}

/// Holds autostart first: the slot may otherwise reconnect, and restart the
/// unit, while `systemctl stop` waits for the service to exit.
#[tauri::command]
pub async fn local_service_stop(state: State<'_, AppState>) -> Result<(), ApiError> {
    state.router.hold_local_autostart();
    let result = control_unit(local::stop_unit).await;
    if result.is_err() {
        state.router.retry_local();
    }
    result
}

async fn control_unit(action: fn() -> Result<(), LocalServiceError>) -> Result<(), ApiError> {
    tokio::task::spawn_blocking(move || {
        let dirs = HostDirs::from_env().map_err(ApiError::Internal)?;
        let service =
            local::discover_running(&dirs).map_err(|error| ApiError::Remote(error.to_string()))?;
        if !service.managed {
            return Err(ApiError::InvalidArgument(
                "This service was started by hand; restart it there".into(),
            ));
        }
        action().map_err(|error| ApiError::Remote(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?
}
