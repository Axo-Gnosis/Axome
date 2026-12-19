use crate::session::Session;
use axome_client::wire::write_frame;
use axome_core::events::HostEvent;
use axome_protocol::rpc::{EventFrame, HostEventWire};
use std::{path::Path, sync::Arc};
use tokio::sync::{broadcast, watch, Mutex};

pub(crate) type HostEvents = broadcast::Sender<Arc<EventFrame>>;

pub(crate) fn to_wire(event: HostEvent) -> Option<HostEventWire> {
    match event {
        HostEvent::FilesChanged(event) => Some(HostEventWire::FilesChanged(event)),
        HostEvent::GitChanged(event) => Some(HostEventWire::GitChanged(event)),
        HostEvent::SettingsChanged(event) => Some(HostEventWire::SettingsChanged(event)),
        HostEvent::ProjectsChanged(projects) => Some(HostEventWire::ProjectsChanged { projects }),
        HostEvent::ActiveWorkChanged => Some(HostEventWire::ActiveWorkChanged(())),
        HostEvent::MachinesChanged => Some(HostEventWire::MachinesChanged(())),
        HostEvent::TasksChanged(folder) => Some(HostEventWire::TasksChanged(folder)),
        HostEvent::NixChanged(folder) => Some(HostEventWire::NixChanged(folder)),
        HostEvent::SessionsChanged(folder) => Some(HostEventWire::SessionsChanged(folder)),
        HostEvent::NotesChanged(folder) => Some(HostEventWire::NotesChanged(folder)),
        HostEvent::ModelsChanged => Some(HostEventWire::ModelsChanged(())),
        HostEvent::UsageChanged => Some(HostEventWire::UsageChanged(())),
        HostEvent::ExtensionsChanged => Some(HostEventWire::ExtensionsChanged(())),
        HostEvent::MemoryCaptureChanged(event) => Some(HostEventWire::MemoryCaptureChanged(event)),
        HostEvent::ExtensionStopped {
            id,
            folder,
            problem,
        } => Some(HostEventWire::ExtensionStopped {
            id,
            folder,
            problem,
        }),
        HostEvent::FileMoved {
            folder_path,
            old_path,
            new_path,
            replace_destination,
        } => Some(HostEventWire::FileMoved {
            folder_path: folder_path.to_string_lossy().into_owned(),
            old_path: old_path.to_string_lossy().into_owned(),
            new_path: new_path.to_string_lossy().into_owned(),
            replace_destination,
        }),
        HostEvent::FileDeleted(path) => Some(HostEventWire::FileDeleted(
            path.to_string_lossy().into_owned(),
        )),
    }
}

pub(crate) async fn run(
    session: Arc<Mutex<Session>>,
    events: HostEvents,
    connection: axome_client::transport::Connection,
    mut send: axome_client::transport::SendStream,
    mut shutdown: watch::Receiver<bool>,
) {
    let (generation, mut replaced, mut forwarded) = {
        let mut session = session.lock().await;
        if let Some((_, stop)) = session.events.take() {
            let _ = stop.send(true);
        }
        session.next_events = session
            .next_events
            .checked_add(1)
            .expect("events stream generation overflow");
        let generation = session.next_events;
        let (stop, replaced) = watch::channel(false);
        session.events = Some((generation, stop));
        (generation, replaced, session.forwarded.subscribe())
    };
    let mut receiver = events.subscribe();

    loop {
        let received = tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
            changed = replaced.changed() => {
                if changed.is_err() || *replaced.borrow() {
                    break;
                }
                continue;
            }
            _ = send.stopped() => break,
            _ = connection.closed() => break,
            event = receiver.recv() => event,
            event = forwarded.recv() => event,
        };
        let event = match received {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "host events stream lagged");
                Arc::new(EventFrame::Host {
                    host: None,
                    event: HostEventWire::ExtensionsChanged(()),
                })
            }
            Err(broadcast::error::RecvError::Closed) => break,
        };
        if !claimed(&session, event.as_ref()).await {
            continue;
        }
        // Serialize the wire event through its Arc borrow to avoid a clone.
        if let Err(error) = write_frame(&mut send, event.as_ref()).await {
            tracing::debug!(%error, "host events stream closed");
            break;
        }
    }

    let mut session = session.lock().await;
    if session
        .events
        .as_ref()
        .is_some_and(|(current, _)| *current == generation)
    {
        session.events = None;
    }
    let _ = send.finish();
}

pub(crate) async fn claimed(session: &Mutex<Session>, frame: &EventFrame) -> bool {
    // Remote events were already filtered by the upstream session's claims.
    let EventFrame::Host { host: None, event } = frame else {
        return true;
    };
    let folder = match event {
        HostEventWire::MachinesChanged(())
        | HostEventWire::ServiceConfigChanged(())
        | HostEventWire::ProjectsChanged { .. }
        | HostEventWire::ActiveWorkChanged(())
        | HostEventWire::SessionsChanged(_)
        | HostEventWire::ModelsChanged(())
        | HostEventWire::UsageChanged(())
        | HostEventWire::ExtensionsChanged(())
        | HostEventWire::MemoryCaptureChanged(_)
        | HostEventWire::ExtensionStopped { .. } => return true,
        HostEventWire::FileMoved { folder_path, .. } => Some(folder_path.as_str()),
        HostEventWire::FileDeleted(path) => {
            return session
                .lock()
                .await
                .folders
                .iter()
                .any(|folder| Path::new(path).starts_with(folder));
        }
        HostEventWire::FilesChanged(event) => Some(event.folder_path.as_str()),
        HostEventWire::GitChanged(event) => Some(event.folder_path.as_str()),
        HostEventWire::SettingsChanged(event) => match event.folder_path.as_deref() {
            Some(folder) => Some(folder),
            None => return true,
        },
        HostEventWire::TasksChanged(folder)
        | HostEventWire::NixChanged(folder)
        | HostEventWire::NotesChanged(folder) => Some(folder.as_str()),
    };
    let session = session.lock().await;
    folder.is_some_and(|folder| session.folders.contains(Path::new(folder)))
}
