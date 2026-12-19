use crate::{router::LocalServiceStatus, windows::WindowCoordinatorService};
use axome_protocol::rpc::HostEventWire;
use serde::Serialize;
use serde_json::json;
use std::{path::Path, sync::Arc};
use tauri::Emitter;

pub type EventSink<T> = Arc<dyn Fn(T) -> Result<(), String> + Send + Sync>;

pub enum DesktopEvent {
    Service {
        server: Option<String>,
        event: HostEventWire,
    },
    RemoteStatus {
        server: String,
        connected: bool,
        last_error: Option<String>,
        state: String,
    },
    RunStatus {
        run_id: String,
        state: String,
    },
    LocalServiceStatus(LocalServiceStatus),
}

pub fn channel_sink<T: Serialize + Send + Sync + 'static>(
    channel: tauri::ipc::Channel<T>,
) -> EventSink<T> {
    Arc::new(move |payload| channel.send(payload).map_err(|error| error.to_string()))
}

pub fn desktop_event_sink(
    app: tauri::AppHandle,
    windows: Arc<WindowCoordinatorService>,
) -> EventSink<DesktopEvent> {
    Arc::new(move |event| {
        let result = match event {
            DesktopEvent::LocalServiceStatus(status) => app.emit("local-service-status", status),
            DesktopEvent::RemoteStatus {
                server,
                connected,
                last_error,
                state,
            } => {
                let status = app.emit("remote-status", json!({ "server": server, "connected": connected, "last_error": last_error, "state": state }));
                let work = app.emit(
                    "active-work-changed",
                    json!({ "server": server, "connected": connected }),
                );
                status.and(work)
            }
            DesktopEvent::RunStatus { run_id, state } => {
                app.emit("run-status", json!({ "runId": run_id, "state": state }))
            }
            DesktopEvent::Service { server, event } => match event {
                HostEventWire::MachinesChanged(()) => Ok(()),
                HostEventWire::ActiveWorkChanged(()) => {
                    app.emit("active-work-changed", json!({ "server": server }))
                }
                HostEventWire::ModelsChanged(()) => {
                    app.emit("models-changed", json!({ "server": server }))
                }
                HostEventWire::UsageChanged(()) => {
                    app.emit("usage-changed", json!({ "server": server }))
                }
                HostEventWire::ExtensionsChanged(()) => {
                    app.emit("extensions-changed", json!({ "server": server }))
                }
                HostEventWire::MemoryCaptureChanged(event) => app.emit(
                    "memory-capture-changed",
                    json!({ "server": server, "capture": event.capture, "notify": event.notify }),
                ),
                HostEventWire::ExtensionStopped {
                    id,
                    folder,
                    problem,
                } => app.emit(
                    "extension-stopped",
                    json!({ "server": server, "id": id, "folder": folder, "problem": problem }),
                ),
                HostEventWire::FilesChanged(payload) => app.emit("files-changed", payload),
                HostEventWire::GitChanged(payload) => app.emit("git-changed", payload),
                HostEventWire::SettingsChanged(payload) => app.emit("settings-changed", payload),
                HostEventWire::ProjectsChanged { projects } => {
                    app.emit("projects-changed", projects)
                }
                HostEventWire::TasksChanged(folder) => app.emit("tasks-changed", folder),
                HostEventWire::NixChanged(folder) => {
                    app.emit("nix-changed", json!({ "folderPath": folder }))
                }
                HostEventWire::SessionsChanged(folder) => {
                    app.emit("sessions-changed", json!({ "folderPath": folder }))
                }
                HostEventWire::NotesChanged(folder) => {
                    app.emit("notes-changed", json!({ "folderPath": folder }))
                }
                HostEventWire::FileMoved {
                    folder_path,
                    old_path,
                    new_path,
                    replace_destination,
                } => {
                    let claims = windows.rename_claims_under(
                        Path::new(&old_path),
                        Path::new(&new_path),
                        replace_destination,
                    )?;
                    if !claims.replaced.is_empty() {
                        let _ = app.emit(
                            "file-deleted",
                            json!({ "filePath": new_path, "releasedClaims": claims.replaced }),
                        );
                    }
                    app.emit(
                        "file-path-changed",
                        json!({
                            "oldPath": old_path,
                            "newPath": new_path,
                            "folderPath": folder_path,
                            "movedClaims": claims.moved,
                        }),
                    )
                }
                HostEventWire::FileDeleted(path) => {
                    let released = windows.release_claims_under(Path::new(&path))?;
                    app.emit(
                        "file-deleted",
                        json!({ "filePath": path, "releasedClaims": released }),
                    )
                }
            },
        };
        result.map_err(|error| error.to_string())
    })
}
