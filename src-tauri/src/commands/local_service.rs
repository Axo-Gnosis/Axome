use crate::service::{LocalService, LocalServiceStatus};
use axome_protocol::errors::ApiError;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn local_service_status(service: State<'_, Arc<LocalService>>) -> LocalServiceStatus {
    service.status()
}

#[tauri::command]
pub fn local_service_retry(service: State<'_, Arc<LocalService>>) {
    service.retry();
}

#[tauri::command]
pub async fn local_service_restart(service: State<'_, Arc<LocalService>>) -> Result<(), ApiError> {
    service.restart().await
}

#[tauri::command]
pub async fn local_service_stop(service: State<'_, Arc<LocalService>>) -> Result<(), ApiError> {
    service.stop().await
}
