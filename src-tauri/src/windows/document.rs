use crate::host_events::EventSink;
use axome_protocol::{pty::PtyReplay, rpc::PtyCursor};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

static NEXT_ATTACHMENT: AtomicU64 = AtomicU64::new(1);

/// Revoked on reload or close. Launches may finish; only views are revoked.
#[derive(Clone)]
pub struct WindowDocument {
    label: String,
    revoked: Arc<AtomicBool>,
}

impl WindowDocument {
    pub fn new(label: String) -> Self {
        Self {
            label,
            revoked: Arc::default(),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }

    pub fn same_document(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.revoked, &other.revoked)
    }
}

#[derive(Clone)]
pub struct RunView {
    pub window: WindowDocument,
    pub id: String,
}

impl RunView {
    pub fn same_view(&self, other: &Self) -> bool {
        self.window.label() == other.window.label() && self.id == other.id
    }
}

#[derive(Clone)]
pub struct RunViewSubscriber {
    pub view: RunView,
    pub cursor: PtyCursor,
    pub sink: EventSink<PtyReplay>,
}

pub(crate) fn next_attachment() -> u64 {
    NEXT_ATTACHMENT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(1)
        })
        .expect("PTY attachment sequence overflow")
}
