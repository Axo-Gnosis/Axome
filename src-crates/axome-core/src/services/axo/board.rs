use std::path::Path;
use std::sync::{Arc, Weak};

use axo::SessionStore;
use axome_protocol::chat::{
    ChatBoardDelivery, ChatBoardEvent, ChatBoardMessage, ChatBoardMessageKind, ChatBoardPage,
    ChatBoardParticipant, ChatBoardRecipientStatus, ChatBoardScope, ChatBoardSender,
    ChatBoardSnapshot, ChatBoardTeamSummary,
};
use tokio::sync::broadcast;

use super::{axo_error, find_session_and_root, writable, AxoService, LiveSession};
use crate::{errors::ApiError, events::EventSink};

/// Bounded tail of messages loaded on snapshot attach.
const BOARD_SNAPSHOT_LIMIT: usize = 100;

#[derive(Default)]
pub(super) struct BoardRoom {
    is_live: bool,
    relay: Option<tokio::task::AbortHandle>,
    subscribers: Vec<(String, EventSink<ChatBoardEvent>)>,
}

impl BoardRoom {
    fn abort_relay(&mut self) {
        if let Some(handle) = self.relay.take() {
            handle.abort();
        }
    }
}

fn same_sink(a: &EventSink<ChatBoardEvent>, b: &EventSink<ChatBoardEvent>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

fn from_axo_scope(scope: &axo::RoomScope) -> ChatBoardScope {
    match scope {
        axo::RoomScope::Board => ChatBoardScope::Board,
        axo::RoomScope::Team {
            owner_session_id,
            team_id,
            name,
        } => ChatBoardScope::Team {
            owner_session_id: owner_session_id.clone(),
            team_id: team_id.clone(),
            name: name.clone(),
        },
    }
}

fn from_axo_sender(sender: &axo::Sender) -> ChatBoardSender {
    match sender {
        axo::Sender::User => ChatBoardSender::User,
        axo::Sender::Agent {
            session_id, label, ..
        } => ChatBoardSender::Agent {
            session_id: session_id.clone(),
            label: label.clone(),
        },
    }
}

fn from_axo_kind(kind: axo::MessageKind) -> ChatBoardMessageKind {
    match kind {
        axo::MessageKind::Broadcast => ChatBoardMessageKind::Broadcast,
        axo::MessageKind::Task => ChatBoardMessageKind::Task,
        axo::MessageKind::Message => ChatBoardMessageKind::Message,
        axo::MessageKind::Steer => ChatBoardMessageKind::Steer,
        axo::MessageKind::FollowUp => ChatBoardMessageKind::FollowUp,
        axo::MessageKind::Note => ChatBoardMessageKind::Note,
        axo::MessageKind::Result => ChatBoardMessageKind::Result,
    }
}

fn from_axo_status(status: &axo::RecipientStatus) -> ChatBoardRecipientStatus {
    match status {
        axo::RecipientStatus::Queued | axo::RecipientStatus::QueuedAfterTurn => {
            ChatBoardRecipientStatus::Queued
        }
        axo::RecipientStatus::Delivered { .. } => ChatBoardRecipientStatus::Delivered,
        axo::RecipientStatus::SkippedIdle
        | axo::RecipientStatus::SkippedStopped
        | axo::RecipientStatus::SkippedUnsupported
        | axo::RecipientStatus::Dropped => ChatBoardRecipientStatus::Skipped,
    }
}

fn from_axo_delivery(delivery: &axo::RecipientDelivery) -> ChatBoardDelivery {
    ChatBoardDelivery {
        session_id: delivery.session_id.clone(),
        label: delivery.label.clone(),
        status: from_axo_status(&delivery.status),
    }
}

fn from_axo_participant(participant: &axo::ParticipantRecord) -> ChatBoardParticipant {
    ChatBoardParticipant {
        session_id: participant.session_id.clone(),
        parent_session_id: participant.parent_session_id.clone(),
        job_id: participant.job_id.clone(),
        label: participant.label.clone(),
        agent: participant.agent.clone(),
        team: participant.team.as_ref().map(|team| ChatBoardTeamSummary {
            owner_session_id: team.owner_session_id.clone(),
            team_id: team.team_id.clone(),
            name: team.name.clone(),
            member: team.member.clone(),
        }),
    }
}

fn from_axo_message(message: &axo::CoordinationMessage) -> ChatBoardMessage {
    ChatBoardMessage {
        seq: message.seq,
        id: message.id.clone(),
        at_ms: message.at_ms,
        scope: from_axo_scope(&message.scope),
        from: from_axo_sender(&message.from),
        kind: from_axo_kind(message.kind),
        wake: message.wake.clone(),
        text: message.text.clone(),
        recipients: message.recipients.iter().map(from_axo_delivery).collect(),
    }
}

fn from_axo_snapshot(snapshot: axo::CoordinationSnapshot, read_only: bool) -> ChatBoardSnapshot {
    ChatBoardSnapshot {
        root_session_id: snapshot.root_session_id,
        read_only,
        participants: snapshot
            .participants
            .iter()
            .map(from_axo_participant)
            .collect(),
        messages: snapshot.messages.iter().map(from_axo_message).collect(),
        has_more: snapshot.has_more,
    }
}

fn from_axo_page(page: axo::CoordinationPage) -> ChatBoardPage {
    ChatBoardPage {
        messages: page.messages.iter().map(from_axo_message).collect(),
        has_more: page.has_more,
    }
}

fn from_axo_event(event: &axo::CoordinationEvent) -> ChatBoardEvent {
    match event {
        axo::CoordinationEvent::Participant(participant) => ChatBoardEvent::Participant {
            participant: from_axo_participant(participant),
        },
        axo::CoordinationEvent::Message(message) => ChatBoardEvent::Message {
            message: from_axo_message(message),
        },
        axo::CoordinationEvent::Receipt(update) => ChatBoardEvent::Receipt {
            message_id: update.message_id.clone(),
            session_id: update.session_id.clone(),
            status: from_axo_status(&update.status),
        },
    }
}

fn empty_snapshot(root_session_id: &str, read_only: bool) -> ChatBoardSnapshot {
    ChatBoardSnapshot {
        root_session_id: root_session_id.to_owned(),
        read_only,
        participants: Vec::new(),
        messages: Vec::new(),
        has_more: false,
    }
}

fn live_snapshot(session: &axo::Session, root_session_id: &str) -> ChatBoardSnapshot {
    session
        .coordination_snapshot(Some(BOARD_SNAPSHOT_LIMIT))
        .map(|snap| from_axo_snapshot(snap, false))
        .unwrap_or_else(|| empty_snapshot(root_session_id, false))
}

/// Spawns ONE relay task per live root that converts each `axo::CoordinationEvent` once and fans
/// it out to all attached Board subscribers, pruning dead sinks and stopping when empty.
fn spawn_board_relay(
    service: Weak<AxoService>,
    root_session_id: String,
    session: Arc<axo::Session>,
    mut rx: broadcast::Receiver<Arc<axo::CoordinationEvent>>,
    tasks: &tokio_util::task::TaskTracker,
) -> tokio::task::AbortHandle {
    tasks
        .spawn(async move {
            loop {
                let wire = match rx.recv().await {
                    Ok(event) => from_axo_event(&event),
                    Err(broadcast::error::RecvError::Lagged(_)) => ChatBoardEvent::Snapshot {
                        snapshot: Box::new(live_snapshot(&session, &root_session_id)),
                    },
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                let Some(svc) = service.upgrade() else {
                    break;
                };
                let mut rooms = svc.board_rooms.lock();
                let Some(room) = rooms.get_mut(&root_session_id) else {
                    break;
                };
                if !room.is_live {
                    break;
                }
                room.subscribers
                    .retain(|(_, sink)| sink(wire.clone()).is_ok());
                if room.subscribers.is_empty() {
                    rooms.remove(&root_session_id);
                    break;
                }
            }
        })
        .abort_handle()
}

impl AxoService {
    /// Upgrades all registered Board subscribers for `live` to live streaming with a fresh
    /// snapshot. Caller must hold `self.sessions` so lock order stays `sessions -> board_rooms`.
    pub(super) fn upgrade_board_locked(&self, live: &Arc<LiveSession>) {
        let mut rooms = self.board_rooms.lock();
        let Some(room) = rooms.get_mut(&live.id) else {
            return;
        };
        if room.subscribers.is_empty() {
            room.abort_relay();
            rooms.remove(&live.id);
            return;
        }
        room.abort_relay();
        room.is_live = true;
        let snapshot = live_snapshot(&live.session, &live.id);
        room.subscribers.retain(|(_, sink)| {
            sink(ChatBoardEvent::Snapshot {
                snapshot: Box::new(snapshot.clone()),
            })
            .is_ok()
        });
        if room.subscribers.is_empty() {
            rooms.remove(&live.id);
            return;
        }
        if let Some(rx) = live.session.subscribe_coordination() {
            room.relay = Some(spawn_board_relay(
                self.this.clone(),
                live.id.clone(),
                live.session.clone(),
                rx,
                live.tasks(),
            ));
        }
    }

    pub(super) fn abort_board_relay(&self, root_session_id: &str) {
        if let Some(room) = self.board_rooms.lock().get_mut(root_session_id) {
            room.abort_relay();
            room.is_live = false;
        }
    }

    pub(super) fn close_board(&self, root_session_id: &str) {
        let Some(mut room) = self.board_rooms.lock().remove(root_session_id) else {
            return;
        };
        room.abort_relay();
        for (_, sink) in room.subscribers {
            let _ = sink(ChatBoardEvent::Closed {
                message: "Session closed".into(),
                missing: false,
            });
        }
    }

    pub(super) fn shutdown_boards(&self) {
        for (_, mut room) in self.board_rooms.lock().drain() {
            room.abort_relay();
        }
    }

    pub(crate) fn detach_board(
        &self,
        root_session_id: &str,
        attach_id: &str,
        sink: &EventSink<ChatBoardEvent>,
    ) {
        let mut rooms = self.board_rooms.lock();
        if let Some(room) = rooms.get_mut(root_session_id) {
            room.subscribers
                .retain(|(id, existing)| !(id == attach_id && same_sink(existing, sink)));
            if room.subscribers.is_empty() {
                room.abort_relay();
                rooms.remove(root_session_id);
            }
        }
    }

    pub(crate) async fn attach_board(
        &self,
        folder: &Path,
        root_session_id: &str,
        attach_id: String,
        events: EventSink<ChatBoardEvent>,
    ) -> Result<(), ApiError> {
        loop {
            self.ensure_open()?;
            if let Some(held) = self.held(folder, root_session_id, false)? {
                let rx = held.session.subscribe_coordination();
                let snapshot = live_snapshot(&held.session, root_session_id);
                let attached = {
                    let sessions = self.sessions.lock();
                    let matches_live = sessions
                        .get(root_session_id)
                        .is_some_and(|current| Arc::ptr_eq(current, &held.live))
                        && writable(&sessions, root_session_id);
                    if matches_live {
                        let mut rooms = self.board_rooms.lock();
                        events(ChatBoardEvent::Snapshot {
                            snapshot: Box::new(snapshot),
                        })
                        .map_err(ApiError::Internal)?;
                        let room = rooms.entry(root_session_id.to_owned()).or_default();
                        room.is_live = true;
                        room.subscribers.retain(|(id, _)| id != &attach_id);
                        room.subscribers.push((attach_id.clone(), events.clone()));
                        if room.relay.is_none() {
                            if let Some(rx) = rx {
                                room.relay = Some(spawn_board_relay(
                                    self.this.clone(),
                                    root_session_id.to_owned(),
                                    held.session.clone(),
                                    rx,
                                    held.tasks(),
                                ));
                            }
                        }
                        Some(Ok(()))
                    } else {
                        None
                    }
                };
                if let Some(result) = attached {
                    return result;
                }
                continue;
            }
            // Closed, Done, mid-resume, or folder missing: register for upgrade and load read-only
            // directly from disk without calling `reopen()`.
            {
                let sessions = self.sessions.lock();
                if writable(&sessions, root_session_id) {
                    continue;
                }
                let mut rooms = self.board_rooms.lock();
                let room = rooms.entry(root_session_id.to_owned()).or_default();
                room.subscribers.retain(|(id, _)| id != &attach_id);
                room.subscribers.push((attach_id.clone(), events.clone()));
            }
            let infos = match self.store.list(folder).await.map_err(axo_error) {
                Ok(infos) => infos,
                Err(error) => {
                    self.detach_board(root_session_id, &attach_id, &events);
                    return Err(error);
                }
            };
            let root_path = match find_session_and_root(&infos, root_session_id) {
                Ok((info, root)) => root.unwrap_or(info).path.clone(),
                Err(error) => {
                    self.detach_board(root_session_id, &attach_id, &events);
                    return Err(error);
                }
            };
            let loaded = tokio::task::spawn_blocking(move || {
                axo::load_coordination(&root_path, Some(BOARD_SNAPSHOT_LIMIT))
            })
            .await
            .map_err(|error| ApiError::Internal(format!("loading board failed: {error}")))
            .and_then(|res| res.map_err(axo_error));
            let mut rooms = self.board_rooms.lock();
            let still_readonly = rooms.get(root_session_id).is_some_and(|room| {
                !room.is_live
                    && room
                        .subscribers
                        .iter()
                        .any(|(id, sink)| id == &attach_id && same_sink(sink, &events))
            });
            // Already upgraded to live, replaced, or detached while reading disk.
            if !still_readonly {
                return Ok(());
            }
            let sent = loaded.and_then(|snap| {
                events(ChatBoardEvent::Snapshot {
                    snapshot: Box::new(from_axo_snapshot(snap, true)),
                })
                .map_err(ApiError::Internal)
            });
            if sent.is_err() {
                if let Some(room) = rooms.get_mut(root_session_id) {
                    room.subscribers
                        .retain(|(id, sink)| !(id == &attach_id && same_sink(sink, &events)));
                    if room.subscribers.is_empty() {
                        room.abort_relay();
                        rooms.remove(root_session_id);
                    }
                }
            }
            return sent;
        }
    }

    pub(crate) async fn board_post(
        &self,
        folder: &Path,
        root_session_id: &str,
        text: String,
        wake: Option<Vec<String>>,
    ) -> Result<(), ApiError> {
        let held = self.admitted(folder, root_session_id).await?;
        held.session.broadcast(&text, wake).await.map_err(axo_error)?;
        Ok(())
    }

    pub(crate) async fn board_history(
        &self,
        folder: &Path,
        root_session_id: &str,
        before_seq: Option<u64>,
        limit: u32,
    ) -> Result<ChatBoardPage, ApiError> {
        self.ensure_open()?;
        let limit = limit as usize;
        if let Some(held) = self.held(folder, root_session_id, false)? {
            let page = held
                .session
                .coordination_history(before_seq, limit)
                .map(from_axo_page)
                .unwrap_or(ChatBoardPage {
                    messages: Vec::new(),
                    has_more: false,
                });
            return Ok(page);
        }
        let infos = self.store.list(folder).await.map_err(axo_error)?;
        let (info, root) = find_session_and_root(&infos, root_session_id)?;
        let root_path = root.unwrap_or(info).path.clone();
        let page = tokio::task::spawn_blocking(move || {
            axo::load_coordination_history(&root_path, before_seq, limit)
        })
        .await
        .map_err(|error| ApiError::Internal(format!("loading board history failed: {error}")))?
        .map_err(axo_error)?;
        Ok(from_axo_page(page))
    }
}
