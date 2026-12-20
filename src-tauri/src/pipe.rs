use crate::{
    service::{ConnectMode, Live, LocalService},
    EventSink,
};
use axome_client::{
    client::is_quit,
    transport::SendStream,
    wire::{read_tagged_buffer, write_tagged_bytes},
    Client, ClientError,
};
use axome_protocol::{
    errors::ApiError,
    rpc::{EventFrame, Open, Request, Response, Routed, MAX_FRAME_BYTES},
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

#[derive(Default, Serialize)]
struct Closed {
    /// `"quit"` when the service closed on a requested quit; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip)]
    initiate_quit: bool,
}

#[derive(Default)]
pub struct Pipes {
    documents: Mutex<HashMap<String, Document>>,
    next_stream: AtomicU32,
}

/// Reserve the label before dialing, so a slow open cannot undo a reload.
enum Document {
    Opening(String),
    Active(Arc<Pipe>),
    // A racing pipe_send rejection must not beat the channel's typed close.
    Quit,
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Self::Active(pipe) = self {
            pipe.client.close();
        }
    }
}

struct Pipe {
    client: Client,
    live: Live,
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
        match self.documents.lock().get(label) {
            Some(Document::Active(pipe)) => Ok(pipe.clone()),
            _ => Err(closed()),
        }
    }

    fn finish(&self, label: &str, pipe: &Arc<Pipe>, requested: bool) -> Closed {
        let mut docs = self.documents.lock();
        if !matches!(docs.get(label), Some(Document::Active(current)) if Arc::ptr_eq(current, pipe))
        {
            return Closed::default();
        }
        if !requested {
            docs.remove(label);
            return Closed::default();
        }
        docs.insert(label.to_owned(), Document::Quit);
        Closed {
            reason: Some("quit"),
            initiate_quit: pipe.live.begin_quit(),
        }
    }

    pub async fn open(
        self: &Arc<Self>,
        label: String,
        service: Arc<LocalService>,
        mode: ConnectMode,
        messages: EventSink<String>,
        quit: impl Fn() + Send + 'static,
    ) -> Result<String, ApiError> {
        let id = uuid::Uuid::new_v4().to_string();
        self.documents
            .lock()
            .insert(label.clone(), Document::Opening(id.clone()));
        let (client, live) = service.connect(mode).await?;
        let events = client.events().await.map_err(ApiError::from)?;
        let pipe = Arc::new(Pipe {
            client,
            live,
            messages: Mutex::new(Some(messages)),
            streams: Mutex::default(),
        });
        {
            let mut documents = self.documents.lock();
            if !matches!(documents.get(&label), Some(Document::Opening(current)) if current == &id)
            {
                pipe.client.close();
                return Err(closed());
            }
            documents.insert(label.clone(), Document::Active(pipe.clone()));
        }
        pipe.live.pipe_ready();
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
            let requested = is_quit(&pipe.client.closed().await);
            let closed = pipes
                .upgrade()
                .map(|pipes| pipes.finish(&label, &pipe, requested))
                .unwrap_or_default();
            let initiate = closed.initiate_quit;
            if let (Some(sink), Ok(text)) = (
                pipe.messages.lock().take(),
                serde_json::to_string(&Message::Closed { closed }),
            ) {
                let _ = sink(text);
            }
            if initiate {
                quit();
                pipe.live.quit_announced();
            }
        });
        Ok(id)
    }

    pub fn send(&self, label: &str, text: &str) -> Result<(), ApiError> {
        let pipe = match self.documents.lock().get(label) {
            Some(Document::Active(pipe)) => pipe.clone(),
            Some(Document::Quit) => return Ok(()),
            _ => return Err(closed()),
        };
        let Call { id, host, request } = serde_json::from_str(text).map_err(invalid)?;
        tokio::spawn(async move {
            let response = match pipe.client.call(host.as_deref(), &request).await {
                Ok(reply) => Ok(reply),
                Err(ClientError::Wire(error)) => Err(error),
                // The watcher settles every outstanding call with the typed
                // close, even if this RPC noticed the transport failure first.
                Err(_) if pipe.client.closed_by_quit() => return,
                Err(error) => Err(ApiError::from(error).into()),
            };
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
            .map_err(ApiError::from)?;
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
                let frame = tokio::select! {
                    biased;
                    _ = &mut closed => break,
                    result = read_tagged_buffer(&mut recv, MAX_FRAME_BYTES) => match result {
                        Ok(frame) => frame,
                        Err(_) => break,
                    }
                };
                // ponytail: Tauri's channel is unbounded, so a stalled webview
                // reader buffers without limit here and the service's per-stream
                // bound never engages for the desktop. Unmeasured; measure native
                // and webview memory with a stalled reader before adding a credit window.
                if frames(frame).is_err() {
                    break;
                }
            }
            pipe.streams.lock().remove(&id);
            // Every frame carries its tag, so only this empty buffer means closed.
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
            .map_err(ApiError::from)
    }

    pub fn stream_close(&self, label: &str, stream: u32) {
        if let Ok(pipe) = self.pipe(label) {
            pipe.streams.lock().remove(&stream);
        }
    }
}
