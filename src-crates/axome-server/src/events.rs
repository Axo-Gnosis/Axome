use crate::{context::ServerContext, session::Session};
use axome_client::{transport::SendStream, wire::write_frame, ClientError};
use axome_core::events::{EventSink, HostEvent};
use axome_protocol::{
    rpc::{EventFrame, HostEventWire, WireError},
    settings::{SettingsChangedEvent, SettingsLayerKind},
};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Weak},
};
use tokio::sync::{broadcast, mpsc, watch, Mutex};

pub(crate) type HostEvents = broadcast::Sender<Arc<EventFrame>>;

/// A global settings change, handed from the host sink to `announce_machines`.
pub(crate) type GlobalSettingsChanges = mpsc::Receiver<()>;

/// The host's event sink. It exists before `ServerContext`, so global settings
/// changes go through a channel instead of a handle to the context, and
/// sending never blocks the host's notifier.
pub(crate) fn host_sink(events: HostEvents) -> (EventSink<HostEvent>, GlobalSettingsChanges) {
    // One pending refresh covers all edits queued while the writer is busy.
    let (global, changes) = mpsc::channel(1);
    let sink: EventSink<HostEvent> = Arc::new(move |event| {
        if let HostEvent::SettingsChanged(SettingsChangedEvent {
            layer: SettingsLayerKind::Global,
            ..
        }) = &event
        {
            let _ = global.try_send(());
        }
        if let Some(event) = to_wire(event) {
            let _ = events.send(Arc::new(EventFrame::Host { host: None, event }));
        }
        Ok(())
    });
    (sink, changes)
}

/// Diffs the machines after each global settings change. Ends when the host
/// drops its sink or the context is gone.
pub(crate) async fn announce_machines(
    context: Weak<ServerContext>,
    mut changes: GlobalSettingsChanges,
) {
    while changes.recv().await.is_some() {
        let Some(context) = context.upgrade() else {
            return;
        };
        if let Err(error) = context.refresh_machines().await {
            tracing::warn!(%error, "retaining previous machine settings");
        }
    }
}

fn to_wire(event: HostEvent) -> Option<HostEventWire> {
    match event {
        HostEvent::FilesChanged(event) => Some(HostEventWire::FilesChanged(event)),
        HostEvent::GitChanged(event) => Some(HostEventWire::GitChanged(event)),
        HostEvent::SettingsChanged(event) => Some(HostEventWire::SettingsChanged(event)),
        HostEvent::ThemeChanged(payload) => Some(HostEventWire::ThemeChanged(payload)),
        HostEvent::BackgroundsChanged => Some(HostEventWire::BackgroundsChanged(())),
        HostEvent::ChatsChanged => Some(HostEventWire::ChatsChanged(())),
        HostEvent::ProjectsChanged => Some(HostEventWire::ProjectsChanged(())),
        HostEvent::ActiveWorkChanged => Some(HostEventWire::ActiveWorkChanged(())),
        HostEvent::TasksChanged(folder) => Some(HostEventWire::TasksChanged(folder)),
        HostEvent::NixChanged(folder) => Some(HostEventWire::NixChanged(folder)),
        HostEvent::NotesChanged(folder) => Some(HostEventWire::NotesChanged(folder)),
        HostEvent::BrowserPresented(event) => Some(HostEventWire::BrowserPresented(event)),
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
        HostEvent::SharesChanged => Some(HostEventWire::SharesChanged(())),
    }
}

/// One session's view of events: the service-wide channel and the session's
/// forwarded one (other machines' events and statuses), through the claim
/// filter. A lag on either side becomes a `Resync`; every `Resync`, lagged
/// or forwarded, is followed by the current status of each machine the
/// session reaches, because a lost status is not something a client can refetch.
pub(crate) struct Subscription {
    session: Arc<Mutex<Session>>,
    service: broadcast::Receiver<Arc<EventFrame>>,
    forwarded: broadcast::Receiver<Arc<EventFrame>>,
    /// Received but not yet delivered, so `next` is cancel-safe.
    pending: VecDeque<Arc<EventFrame>>,
}

impl Subscription {
    pub(crate) async fn new(session: Arc<Mutex<Session>>, events: &HostEvents) -> Self {
        let forwarded = session.lock().await.forwarded.subscribe();
        Self {
            session,
            service: events.subscribe(),
            forwarded,
            pending: VecDeque::new(),
        }
    }

    /// The next frame this session may see; `None` once the service's channel closes.
    pub(crate) async fn next(&mut self) -> Option<Arc<EventFrame>> {
        loop {
            if self.pending.is_empty() {
                let received = tokio::select! {
                    event = self.service.recv() => event,
                    event = self.forwarded.recv() => event,
                };
                let frame = match received {
                    Ok(frame) => frame,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "host events stream lagged");
                        Arc::new(EventFrame::Resync)
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                };
                self.pending.push_back(frame);
            }
            let frame = Arc::clone(&self.pending[0]);
            let statuses = if matches!(frame.as_ref(), EventFrame::Resync) {
                let session = self.session.lock().await;
                session
                    .upstreams
                    .values()
                    .filter_map(|upstream| upstream.status())
                    .map(Arc::new)
                    .collect()
            } else if claimed(&self.session, &frame).await {
                Vec::new()
            } else {
                self.pending.pop_front();
                continue;
            };
            self.pending.pop_front();
            self.pending.extend(statuses);
            return Some(frame);
        }
    }
}

pub(crate) async fn run(
    session: Arc<Mutex<Session>>,
    events: HostEvents,
    connection: axome_client::transport::Connection,
    mut send: SendStream,
    mut shutdown: watch::Receiver<bool>,
) {
    let (generation, mut replaced) = {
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
        (generation, replaced)
    };
    let subscription = Subscription::new(Arc::clone(&session), &events).await;

    // Replacement must interrupt even a blocked write.
    tokio::select! {
        biased;
        _ = shutdown.changed() => {}
        _ = replaced.changed() => {}
        _ = connection.closed() => {}
        result = send_events(&mut send, subscription) => {
            if let Err(error) = result {
                tracing::debug!(%error, "host events stream closed");
            }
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

async fn send_events(
    send: &mut SendStream,
    mut subscription: Subscription,
) -> Result<(), ClientError> {
    // Both receivers now buffer changes racing the client's initial snapshot.
    let ready = Ok::<(), WireError>(());
    tokio::time::timeout(crate::peer::HANDSHAKE_TIMEOUT, write_frame(send, &ready))
        .await
        .map_err(|_| ClientError::Timeout("events acknowledgement timed out".into()))??;
    loop {
        let event = tokio::select! {
            _ = send.stopped() => return Ok(()),
            event = subscription.next() => event,
        };
        let Some(event) = event else { return Ok(()) };
        write_frame(send, event.as_ref()).await?;
    }
}

async fn claimed(session: &Mutex<Session>, frame: &EventFrame) -> bool {
    if session.lock().await.is_share_host() {
        return matches!(
            frame,
            EventFrame::Resync
                | EventFrame::Host {
                    host: None,
                    event: HostEventWire::MachinesChanged(())
                }
        );
    }
    // Remote events were already filtered by the upstream session's claims.
    let EventFrame::Host { host: None, event } = frame else {
        return true;
    };
    let folder = match event {
        HostEventWire::MachinesChanged(())
        | HostEventWire::SharesChanged(())
        | HostEventWire::ServiceConfigChanged(())
        | HostEventWire::ChatsChanged(())
        | HostEventWire::ProjectsChanged(())
        | HostEventWire::ActiveWorkChanged(())
        | HostEventWire::ModelsChanged(())
        | HostEventWire::ThemeChanged(_)
        | HostEventWire::BackgroundsChanged(())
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
        HostEventWire::BrowserPresented(event) => Some(event.folder_path.as_str()),
    };
    let session = session.lock().await;
    folder.is_some_and(|folder| session.folders.contains(Path::new(folder)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_core::{Host, HostDirs, HostOptions};
    use axome_protocol::settings::{MachineSettings, WindowSettings};
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn global_settings_change_announces_machines_only_when_machines_differ() {
        let scratch = tempfile::tempdir().unwrap();
        let (sink, mut changes) = host_sink(broadcast::channel(1).0);
        let host = Host::new(
            HostOptions::new(HostDirs::under(scratch.path()), "test.db"),
            sink,
        )
        .unwrap();
        // Isolate inventory announcements from the host's own settings notices.
        let (events, frames) = broadcast::channel(4);
        let context = ServerContext::for_test(&host, events);
        let machines = BTreeMap::from([(
            "home".to_string(),
            MachineSettings {
                id: iroh::SecretKey::from_bytes(&[1; 32]).public().to_string(),
                addresses: Vec::new(),
            },
        )]);
        host.settings_replace_machines(BTreeMap::new(), machines)
            .unwrap();
        changes.recv().await.unwrap();
        let edited = context.refresh_machines().await.unwrap();
        assert_eq!(frames.len(), 1);

        host.settings_set_window(WindowSettings {
            show_subscriptions_applet: false,
            ..WindowSettings::default()
        })
        .unwrap();
        changes.recv().await.unwrap();
        context.refresh_machines().await.unwrap();
        assert_eq!(frames.len(), 1);

        let path = host.dirs.settings_path();
        std::fs::write(&path, "{").unwrap();
        assert!(context.refresh_machines().await.is_err());
        assert_eq!(context.inventory.read().rows, edited.rows);
        std::fs::remove_file(path).unwrap();
        assert!(context.refresh_machines().await.unwrap().rows.is_empty());
        assert_eq!(frames.len(), 2);
    }
}

#[cfg(test)]
mod subscription_tests {
    use super::*;
    use crate::{route::Upstream, session::paired_session};
    use axome_protocol::machines::{MachineState, MachineStatus};

    fn chats() -> Arc<EventFrame> {
        Arc::new(EventFrame::Host {
            host: None,
            event: HostEventWire::ChatsChanged(()),
        })
    }

    fn unreachable() -> MachineStatus {
        MachineStatus {
            state: MachineState::Unreachable,
            last_error: Some("gone".into()),
            route: None,
        }
    }

    /// A session reaching machine `b`, whose only `Unreachable` frame was lost,
    /// with both of its channels holding two frames.
    async fn subscribed() -> (HostEvents, HostEvents, Subscription) {
        let session = Arc::new(paired_session("subscriber"));
        let (service, _) = broadcast::channel(2);
        let forwarded = {
            let mut session = session.lock().await;
            session.forwarded = broadcast::channel(2).0;
            session
                .upstreams
                .insert("b".into(), Upstream::failed("b", "gone"));
            session.forwarded.clone()
        };
        let subscription = Subscription::new(session, &service).await;
        (service, forwarded, subscription)
    }

    async fn expect_resync_then_status(subscription: &mut Subscription) {
        assert!(matches!(
            subscription.next().await.as_deref(),
            Some(EventFrame::Resync)
        ));
        assert!(matches!(
            subscription.next().await.as_deref(),
            Some(EventFrame::HostStatus { host, status }) if host == "b" && *status == unreachable()
        ));
    }

    #[tokio::test]
    async fn a_lag_on_the_service_channel_resyncs_with_current_statuses() {
        let (service, _forwarded, mut subscription) = subscribed().await;
        for _ in 0..3 {
            service.send(chats()).unwrap();
        }
        expect_resync_then_status(&mut subscription).await;
        // The stream goes on: the frames still buffered follow.
        assert!(matches!(
            subscription.next().await.as_deref(),
            Some(EventFrame::Host { .. })
        ));
    }

    #[tokio::test]
    async fn a_lag_on_the_forwarded_channel_resyncs_with_current_statuses() {
        let (_service, forwarded, mut subscription) = subscribed().await;
        for _ in 0..3 {
            forwarded.send(chats()).unwrap();
        }
        expect_resync_then_status(&mut subscription).await;
    }

    #[tokio::test]
    async fn a_forwarded_resync_is_followed_by_current_statuses() {
        let (_service, forwarded, mut subscription) = subscribed().await;
        forwarded.send(Arc::new(EventFrame::Resync)).unwrap();
        expect_resync_then_status(&mut subscription).await;
    }
}
