use crate::{dispatch::ServerContext, session::Session};
use axome_client::wire::write_frame;
use axome_core::events::{EventSink, HostEvent};
use axome_protocol::{
    rpc::{EventFrame, HostEventWire},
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
pub(crate) type GlobalSettingsChanges = mpsc::UnboundedReceiver<()>;

/// The host's event sink. It exists before `ServerContext`, so global settings
/// changes go through a channel instead of a handle to the context, and
/// sending never blocks the host's notifier.
pub(crate) fn host_sink(events: HostEvents) -> (EventSink<HostEvent>, GlobalSettingsChanges) {
    let (global, changes) = mpsc::unbounded_channel();
    let sink: EventSink<HostEvent> = Arc::new(move |event| {
        if let HostEvent::SettingsChanged(SettingsChangedEvent {
            layer: SettingsLayerKind::Global,
            ..
        }) = &event
        {
            let _ = global.send(());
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
        // The diff reads the current file, so one pass covers every queued change.
        while changes.try_recv().is_ok() {}
        let Some(context) = context.upgrade() else {
            return;
        };
        if tokio::task::spawn_blocking(move || context.global_settings_changed())
            .await
            .is_err()
        {
            return;
        }
    }
}

fn to_wire(event: HostEvent) -> Option<HostEventWire> {
    match event {
        HostEvent::FilesChanged(event) => Some(HostEventWire::FilesChanged(event)),
        HostEvent::GitChanged(event) => Some(HostEventWire::GitChanged(event)),
        HostEvent::SettingsChanged(event) => Some(HostEventWire::SettingsChanged(event)),
        HostEvent::ChatsChanged => Some(HostEventWire::ChatsChanged(())),
        HostEvent::ActiveWorkChanged => Some(HostEventWire::ActiveWorkChanged(())),
        HostEvent::TasksChanged(folder) => Some(HostEventWire::TasksChanged(folder)),
        HostEvent::NixChanged(folder) => Some(HostEventWire::NixChanged(folder)),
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
    mut send: axome_client::transport::SendStream,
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
    let mut subscription = Subscription::new(Arc::clone(&session), &events).await;

    loop {
        let event = tokio::select! {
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
            event = subscription.next() => event,
        };
        let Some(event) = event else {
            break;
        };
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

async fn claimed(session: &Mutex<Session>, frame: &EventFrame) -> bool {
    // Remote events were already filtered by the upstream session's claims.
    let EventFrame::Host { host: None, event } = frame else {
        return true;
    };
    let folder = match event {
        HostEventWire::MachinesChanged(())
        | HostEventWire::ServiceConfigChanged(())
        | HostEventWire::ChatsChanged(())
        | HostEventWire::ActiveWorkChanged(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use axome_core::{Host, HostDirs, HostOptions};
    use axome_protocol::settings::{MachineSettings, WindowSettings};
    use std::collections::BTreeMap;

    /// Hands every queued global change to the diff, as `announce_machines`
    /// does, and counts the `MachinesChanged` frames it broadcast.
    async fn announced(
        context: &ServerContext,
        changes: &mut GlobalSettingsChanges,
        frames: &mut broadcast::Receiver<Arc<EventFrame>>,
    ) -> usize {
        changes.recv().await.expect("global settings change");
        while changes.try_recv().is_ok() {}
        context.global_settings_changed();
        let mut count = 0;
        while let Ok(frame) = frames.try_recv() {
            if matches!(
                frame.as_ref(),
                EventFrame::Host {
                    host: None,
                    event: HostEventWire::MachinesChanged(())
                }
            ) {
                count += 1;
            }
        }
        count
    }

    #[tokio::test]
    async fn global_settings_change_announces_machines_only_when_machines_differ() {
        let scratch = tempfile::tempdir().unwrap();
        let (events, mut frames) = broadcast::channel(64);
        let (sink, mut changes) = host_sink(events.clone());
        let host = Host::new(
            HostOptions::new(HostDirs::under(scratch.path()), "test.db"),
            sink,
        )
        .unwrap();
        let context = ServerContext::for_test(&host, events);

        let machines = BTreeMap::from([(
            "home".to_string(),
            MachineSettings {
                id: "a".repeat(64),
                addresses: Vec::new(),
            },
        )]);
        host.settings_replace_machines(BTreeMap::new(), machines)
            .unwrap();
        assert_eq!(announced(&context, &mut changes, &mut frames).await, 1);

        host.settings_set_window(WindowSettings {
            show_subscriptions_applet: false,
            ..WindowSettings::default()
        })
        .unwrap();
        assert_eq!(announced(&context, &mut changes, &mut frames).await, 0);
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
                .insert("b".into(), Upstream::reported("b", Some(unreachable())));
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
