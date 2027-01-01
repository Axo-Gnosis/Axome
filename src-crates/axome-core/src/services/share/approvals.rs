//! Suspended `oneshot` approval registry and ephemeral per-session auto-approve store.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use axome_protocol::share::{valid_artifact_slug, ArtifactApproveInput, ChatArtifactApproval};
use parking_lot::Mutex;
use tokio::sync::oneshot;

use crate::errors::ApiError;

pub(crate) type ApprovalChangeCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub(crate) enum ApprovalOutcome {
    Approve {
        input: ArtifactApproveInput,
        reply_tx: oneshot::Sender<Result<(), ApiError>>,
    },
    Decline(Option<String>),
}

enum SlotState {
    Pending(oneshot::Sender<ApprovalOutcome>),
    Publishing,
}

struct PendingSlot {
    approval: ChatArtifactApproval,
    state: SlotState,
}

/// Pending artifact publish requests keyed by `(session_id, call_id)`.
#[derive(Default)]
pub(crate) struct PendingArtifactApprovals {
    slots: Mutex<HashMap<(String, String), PendingSlot>>,
    on_change: OnceLock<ApprovalChangeCallback>,
}

impl PendingArtifactApprovals {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn bind_notifier(&self, callback: ApprovalChangeCallback) {
        let _ = self.on_change.set(callback);
    }

    /// Invokes the change callback. MUST be called only after dropping `self.slots.lock()`
    /// to preserve the `sessions -> slots` lock order.
    fn notify(&self, session_id: &str) {
        if let Some(cb) = self.on_change.get() {
            cb(session_id);
        }
    }

    pub(crate) fn register(
        self: &Arc<Self>,
        session_id: String,
        call_id: String,
        approval: ChatArtifactApproval,
    ) -> (oneshot::Receiver<ApprovalOutcome>, WithdrawGuard) {
        let (tx, rx) = oneshot::channel();
        self.slots.lock().insert(
            (session_id.clone(), call_id.clone()),
            PendingSlot {
                approval,
                state: SlotState::Pending(tx),
            },
        );
        self.notify(&session_id);
        let guard = WithdrawGuard {
            approvals: Arc::clone(self),
            session_id,
            call_id,
            active: true,
        };
        (rx, guard)
    }

    pub(crate) fn rearm(
        &self,
        session_id: &str,
        call_id: &str,
    ) -> Option<oneshot::Receiver<ApprovalOutcome>> {
        let (tx, rx) = oneshot::channel();
        let mut slots = self.slots.lock();
        if let Some(slot) = slots.get_mut(&(session_id.to_owned(), call_id.to_owned())) {
            slot.state = SlotState::Pending(tx);
            Some(rx)
        } else {
            None
        }
    }

    pub(crate) fn finish(&self, session_id: &str, call_id: &str) {
        if self.remove(session_id, call_id) {
            self.notify(session_id);
        }
    }

    pub(crate) fn pending_for_session(&self, session_id: &str) -> Vec<ChatArtifactApproval> {
        let mut out: Vec<ChatArtifactApproval> = self
            .slots
            .lock()
            .iter()
            .filter_map(|((sid, _), slot)| (sid == session_id).then(|| slot.approval.clone()))
            .collect();
        out.sort_by(|a, b| a.call_id.cmp(&b.call_id));
        out
    }

    pub(crate) async fn approve(
        &self,
        session_id: &str,
        call_id: &str,
        input: ArtifactApproveInput,
    ) -> Result<(), ApiError> {
        if let Some(slug) = input.custom_slug.as_deref() {
            valid_artifact_slug(slug).map_err(ApiError::InvalidArgument)?;
        }
        let key = (session_id.to_owned(), call_id.to_owned());
        let tx = {
            let mut slots = self.slots.lock();
            let slot = slots
                .get_mut(&key)
                .ok_or_else(|| ApiError::NotFound("No pending artifact approval".into()))?;
            if matches!(slot.state, SlotState::Publishing) {
                return Err(ApiError::InvalidArgument(
                    "Artifact publish is already in progress".into(),
                ));
            }
            let SlotState::Pending(tx) = std::mem::replace(&mut slot.state, SlotState::Publishing)
            else {
                unreachable!("checked SlotState::Publishing above");
            };
            tx
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        if tx
            .send(ApprovalOutcome::Approve { input, reply_tx })
            .is_err()
        {
            if self.remove(session_id, call_id) {
                self.notify(session_id);
            }
            return Err(ApiError::InvalidArgument(
                "Artifact publish request was cancelled".into(),
            ));
        }
        reply_rx.await.map_err(|_| {
            ApiError::InvalidArgument("Artifact publish request was cancelled".into())
        })?
    }

    pub(crate) fn decline(
        &self,
        session_id: &str,
        call_id: &str,
        reason: Option<String>,
    ) -> Result<(), ApiError> {
        let key = (session_id.to_owned(), call_id.to_owned());
        let tx = {
            let mut slots = self.slots.lock();
            match slots.get(&key) {
                None => return Err(ApiError::NotFound("No pending artifact approval".into())),
                Some(slot) if matches!(slot.state, SlotState::Publishing) => {
                    return Err(ApiError::InvalidArgument(
                        "Artifact publish is already in progress".into(),
                    ));
                }
                Some(_) => {}
            }
            let slot = slots.remove(&key).expect("checked slot exists");
            let SlotState::Pending(tx) = slot.state else {
                unreachable!("checked SlotState::Publishing above");
            };
            tx
        };
        self.notify(session_id);
        tx.send(ApprovalOutcome::Decline(reason))
            .map_err(|_| ApiError::InvalidArgument("Artifact publish request was cancelled".into()))
    }

    fn remove(&self, session_id: &str, call_id: &str) -> bool {
        self.slots
            .lock()
            .remove(&(session_id.to_owned(), call_id.to_owned()))
            .is_some()
    }
}

/// RAII guard ensuring cancelled or aborted tool calls withdraw their pending approval
/// and notify the relay so the UI clears immediately and nothing is published.
pub(crate) struct WithdrawGuard {
    approvals: Arc<PendingArtifactApprovals>,
    session_id: String,
    call_id: String,
    active: bool,
}

impl WithdrawGuard {
    pub(crate) fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for WithdrawGuard {
    fn drop(&mut self) {
        if self.active && self.approvals.remove(&self.session_id, &self.call_id) {
            self.approvals.notify(&self.session_id);
        }
    }
}

/// Ephemeral per-live-session auto-approve toggles keyed by `(session_id, artifact_id)`.
/// Cleared when the session closes/retires.
#[derive(Default)]
pub(crate) struct AutoApproveStore {
    entries: Mutex<HashSet<(String, String)>>,
}

impl AutoApproveStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_enabled(&self, session_id: &str, artifact_id: &str) -> bool {
        self.entries
            .lock()
            .contains(&(session_id.to_owned(), artifact_id.to_owned()))
    }

    pub(crate) fn set(&self, session_id: &str, artifact_id: &str, enabled: bool) {
        let key = (session_id.to_owned(), artifact_id.to_owned());
        let mut entries = self.entries.lock();
        if enabled {
            entries.insert(key);
        } else {
            entries.remove(&key);
        }
    }

    pub(crate) fn clear_session(&self, session_id: &str) {
        self.entries.lock().retain(|(sid, _)| sid != session_id);
    }
}
