use super::RouterInner;
use crate::host_events::EventSink;
use axome_client::wire::read_frame;
use axome_protocol::errors::ApiError;
use axome_protocol::{
    chat::ChatEvent,
    rpc::{ChatDown, Open, WireError},
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Weak,
    },
    time::Duration,
};
use tokio::task::JoinHandle;

pub(crate) struct ChatAttachments {
    attachments: Mutex<HashMap<String, Attachment>>,
    next_generation: AtomicU64,
}

struct Attachment {
    owner: String,
    generation: u64,
    task: JoinHandle<()>,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ChatAttachments {
    pub(crate) fn new() -> Self {
        Self {
            attachments: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(1),
        }
    }

    pub(crate) fn attach(
        &self,
        router: Weak<RouterInner>,
        attach_id: String,
        owner: String,
        server: String,
        path: String,
        session_id: String,
        events: EventSink<ChatEvent>,
    ) {
        let mut attachments = self.attachments.lock();
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        // Register under the lock so a fast pump cannot finish before insertion.
        let task = tokio::spawn(pump(
            router,
            attach_id.clone(),
            server,
            path,
            session_id,
            generation,
            events,
        ));
        attachments.insert(
            attach_id,
            Attachment {
                owner,
                generation,
                task,
            },
        );
    }

    pub(crate) fn detach(&self, attach_id: &str) {
        self.attachments.lock().remove(attach_id);
    }

    pub(crate) fn release_owner(&self, owner: &str) {
        self.attachments
            .lock()
            .retain(|_, attachment| attachment.owner != owner);
    }

    fn current(&self, attach_id: &str, generation: u64) -> bool {
        self.attachments
            .lock()
            .get(attach_id)
            .is_some_and(|attachment| attachment.generation == generation)
    }

    fn finish(&self, attach_id: &str, generation: u64) {
        let mut attachments = self.attachments.lock();
        if attachments
            .get(attach_id)
            .is_some_and(|attachment| attachment.generation == generation)
        {
            attachments.remove(attach_id);
        }
    }
}

fn current(router: &Weak<RouterInner>, attach_id: &str, generation: u64) -> bool {
    router
        .upgrade()
        .is_some_and(|router| router.chats.current(attach_id, generation))
}

async fn pump(
    router: Weak<RouterInner>,
    attach_id: String,
    server: String,
    path: String,
    session_id: String,
    generation: u64,
    events: EventSink<ChatEvent>,
) {
    let mut attempt = 0;
    'reconnect: while current(&router, &attach_id, generation) {
        let Some(router_now) = router.upgrade() else {
            break;
        };
        let client = router_now.client(&server).await;
        drop(router_now);
        if let Ok(client) = client {
            if let Ok((send, mut recv)) = client
                .open_stream(
                    None,
                    Open::Chat {
                        attach_id: attach_id.clone(),
                        folder_path: path.clone(),
                        session_id: session_id.clone(),
                    },
                )
                .await
            {
                while current(&router, &attach_id, generation) {
                    let frame = read_frame::<ChatDown>(&mut recv).await;
                    if !current(&router, &attach_id, generation) {
                        break 'reconnect;
                    }
                    match frame {
                        Ok(ChatDown::Event { event }) => {
                            let event = *event;
                            if matches!(&event, ChatEvent::Snapshot { .. }) {
                                attempt = 0;
                            }
                            let closed = matches!(&event, ChatEvent::Closed { .. });
                            if events(event).is_err() || closed {
                                break 'reconnect;
                            }
                        }
                        Ok(ChatDown::Closed { error }) => {
                            let missing = matches!(&error, WireError::NotFound { .. });
                            let _ = events(ChatEvent::Closed {
                                message: ApiError::from(error).to_string(),
                                missing,
                            });
                            break 'reconnect;
                        }
                        Err(_) => break,
                    }
                }
                // The server watches this half for detach; keep it open while reading.
                drop(send);
            }
            if let Some(router_now) = router.upgrade() {
                router_now.evict(&server, &client).await;
            }
        }
        if !current(&router, &attach_id, generation) {
            break;
        }
        if events(ChatEvent::Reconnecting).is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_secs((1_u64 << attempt).min(30))).await;
        attempt = (attempt + 1).min(5);
    }
    if let Some(router) = router.upgrade() {
        router.chats.finish(&attach_id, generation);
    }
}
