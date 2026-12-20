use crate::{
    service::{Live, LocalService},
    EventSink,
};
use axome_client::{
    client::is_quit,
    transport::SendStream,
    wire::{read_tagged_bytes, write_tagged_bytes},
    RemoteClient, RemoteError,
};
use axome_protocol::{
    errors::ApiError,
    rpc::{EventFrame, Open, Request, Response, Routed, WireError, MAX_FRAME_BYTES},
};
use futures_util::StreamExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: u64,
    host: Option<String>,
    request: Request,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Message {
    Reply { id: u64, response: Response },
    Event { event: EventFrame },
    Closed { closed: Closed },
}

#[derive(Serialize)]
struct Closed {
    /// `"quit"` when the service closed on a requested quit; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

#[derive(Default)]
pub struct Pipes {
    documents: Mutex<HashMap<String, Document>>,
    next_stream: AtomicU32,
}

/// Reserve the label before dialing, so a slow open cannot undo a reload.
struct Document {
    id: String,
    pipe: Option<Arc<Pipe>>,
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Some(pipe) = &self.pipe {
            pipe.client.close();
        }
    }
}

struct Pipe {
    client: RemoteClient,
    _live: Live,
    messages: Mutex<Option<EventSink<String>>>,
    streams: Mutex<HashMap<u32, Stream>>,
}

struct Stream {
    writer: Arc<AsyncMutex<SendStream>>,
    // Removing the entry wakes the pump even if the peer never sends again.
    _close: oneshot::Sender<()>,
}

fn closed() -> ApiError {
    ApiError::Service("Desktop pipe is closed".into())
}

fn invalid(error: serde_json::Error) -> ApiError {
    ApiError::InvalidArgument(error.to_string())
}

fn service_error(error: RemoteError) -> ApiError {
    ApiError::Service(error.to_string())
}

impl Pipe {
    fn push(&self, message: Message) -> bool {
        let Ok(text) = serde_json::to_string(&message) else {
            return false;
        };
        self.messages
            .lock()
            .as_ref()
            .is_some_and(|sink| sink(text).is_ok())
    }
}

impl Pipes {
    pub fn revoke(&self, label: &str) {
        self.documents.lock().remove(label);
    }

    fn pipe(&self, label: &str) -> Result<Arc<Pipe>, ApiError> {
        self.documents
            .lock()
            .get(label)
            .and_then(|doc| doc.pipe.clone())
            .ok_or_else(closed)
    }

    pub async fn open(
        self: &Arc<Self>,
        label: String,
        service: Arc<LocalService>,
        start: bool,
        messages: EventSink<String>,
        quit: impl Fn() + Send + 'static,
    ) -> Result<String, ApiError> {
        let id = uuid::Uuid::new_v4().to_string();
        self.documents.lock().insert(
            label.clone(),
            Document {
                id: id.clone(),
                pipe: None,
            },
        );
        let (client, live) = service.connect(start).await?;
        let events = client.events().await.map_err(service_error)?;
        let pipe = Arc::new(Pipe {
            client,
            _live: live,
            messages: Mutex::new(Some(messages)),
            streams: Mutex::default(),
        });
        {
            let mut documents = self.documents.lock();
            let Some(doc) = documents.get_mut(&label).filter(|doc| doc.id == id) else {
                pipe.client.close();
                return Err(closed());
            };
            doc.pipe = Some(pipe.clone());
        }
        // The pump can end while the connection lives on (the webview stopped
        // reading, the event stream ended), so it closes the connection; the
        // watcher owns cleanup and reports why the connection ended.
        let pump = pipe.clone();
        tokio::spawn(async move {
            tokio::pin!(events);
            while let Some(Ok(event)) = events.next().await {
                if !pump.push(Message::Event { event }) {
                    break;
                }
            }
            pump.client.close();
        });
        let pipes = Arc::downgrade(self);
        tokio::spawn(async move {
            let quit_observed = is_quit(&pipe.client.closed().await);
            if let Some(pipes) = pipes.upgrade() {
                let mut docs = pipes.documents.lock();
                if docs
                    .get(&label)
                    .and_then(|d| d.pipe.as_ref())
                    .is_some_and(|current| Arc::ptr_eq(current, &pipe))
                {
                    docs.remove(&label);
                }
            }
            // Each window's pipe is the one owner of "the service quit".
            if quit_observed {
                quit();
            }
            let closed = Message::Closed {
                closed: Closed {
                    reason: quit_observed.then_some("quit"),
                },
            };
            if let (Some(sink), Ok(text)) =
                (pipe.messages.lock().take(), serde_json::to_string(&closed))
            {
                let _ = sink(text);
            }
        });
        Ok(id)
    }

    pub fn send(&self, label: &str, text: &str) -> Result<(), ApiError> {
        let pipe = self.pipe(label)?;
        let Call { id, host, request } = serde_json::from_str(text).map_err(invalid)?;
        tokio::spawn(async move {
            let response = pipe
                .client
                .call(host.as_deref(), &request)
                .await
                .map_err(|error| match error {
                    RemoteError::Wire(error) => error,
                    error => WireError::HostUnavailable {
                        host: host.unwrap_or_default(),
                        message: error.to_string(),
                    },
                });
            if !pipe.push(Message::Reply { id, response }) {
                pipe.client.close();
            }
        });
        Ok(())
    }

    pub async fn stream_open(
        &self,
        label: &str,
        open: &str,
        frames: EventSink<Vec<u8>>,
    ) -> Result<u32, ApiError> {
        let pipe = self.pipe(label)?;
        let Routed::<Open> { host, open } = serde_json::from_str(open).map_err(invalid)?;
        let (send, mut recv) = pipe
            .client
            .open_stream(host.as_deref(), open)
            .await
            .map_err(service_error)?;
        let id = self.next_stream.fetch_add(1, Ordering::Relaxed);
        let (close, mut closed) = oneshot::channel();
        pipe.streams.lock().insert(
            id,
            Stream {
                writer: Arc::new(AsyncMutex::new(send)),
                _close: close,
            },
        );
        tokio::spawn(async move {
            loop {
                let (tag, body) = tokio::select! {
                    biased;
                    _ = &mut closed => break,
                    result = read_tagged_bytes(&mut recv, MAX_FRAME_BYTES) => match result {
                        Ok(frame) => frame,
                        Err(_) => break,
                    }
                };
                let mut frame = Vec::with_capacity(1 + body.len());
                frame.push(tag);
                frame.extend_from_slice(&body);
                // ponytail: Tauri's channel is unbounded, so a stalled webview
                // reader buffers without limit here and the service's per-stream
                // bound never engages for the desktop. Unmeasured; measure native
                // and webview memory with a stalled reader before adding a credit window.
                if frames(frame).is_err() {
                    break;
                }
            }
            pipe.streams.lock().remove(&id);
            let _ = frames(Vec::new());
        });
        Ok(id)
    }

    pub async fn stream_send(
        &self,
        label: &str,
        stream: u32,
        frame: &[u8],
    ) -> Result<(), ApiError> {
        let (&tag, body) = frame
            .split_first()
            .ok_or_else(|| ApiError::InvalidArgument("Missing frame tag".into()))?;
        let pipe = self.pipe(label)?;
        let writer = pipe
            .streams
            .lock()
            .get(&stream)
            .ok_or_else(closed)?
            .writer
            .clone();
        let mut send = writer.lock().await;
        write_tagged_bytes(&mut *send, tag, body, MAX_FRAME_BYTES)
            .await
            .map_err(service_error)
    }

    pub fn stream_close(&self, label: &str, stream: u32) {
        if let Ok(pipe) = self.pipe(label) {
            pipe.streams.lock().remove(&stream);
        }
    }
}
