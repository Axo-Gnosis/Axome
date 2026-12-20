use axome_client::transport::{Connection, RecvStream, SendStream};
use axome_client::wire::{self, JSON_TAG, RAW_TAG};
use axome_protocol::rpc::{Response, WireError, MAX_FRAME_BYTES};
use axum::{
    body::Bytes,
    extract::ws::{CloseFrame, Message, WebSocket},
};
use futures_util::{
    stream::{SplitSink, SplitStream},
    SinkExt, StreamExt,
};
use serde::{de::DeserializeOwned, Serialize};
use std::time::Duration;
use tokio::{sync::watch, time::timeout};

const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

type WebSink = SplitSink<WebSocket, Message>;
type WebStream = SplitStream<WebSocket>;

pub(crate) enum Frame<T> {
    Json(T),
    Raw(Bytes),
}

/// A framed output stream. The web variant writes directly into the socket sink:
/// accepting a frame is never just enqueueing it in an unbounded writer actor.
pub(crate) enum StreamWriter {
    Quic {
        send: SendStream,
        connection: Connection,
    },
    Web {
        sink: WebSink,
        stop: watch::Receiver<Option<u16>>,
        policy_closed: bool,
    },
}

/// One input stream; dropping its web half signals the associated writer.
pub(crate) enum StreamReader {
    Quic(RecvStream),
    Web {
        stream: WebStream,
        stop: watch::Sender<Option<u16>>,
    },
}

impl StreamWriter {
    pub(crate) fn quic(send: SendStream, connection: Connection) -> Self {
        Self::Quic { send, connection }
    }

    pub(crate) fn web(sink: WebSink, stop: watch::Receiver<Option<u16>>) -> Self {
        Self::Web {
            sink,
            stop,
            policy_closed: false,
        }
    }

    pub(crate) async fn write_json<T: Serialize>(&mut self, value: &T) -> Result<(), String> {
        match self {
            Self::Quic { send, .. } => timeout(WRITE_TIMEOUT, wire::write_frame(send, value))
                .await
                .map_err(|_| "stream write timed out".to_owned())?
                .map_err(|error| error.to_string()),
            Self::Web { sink, .. } => {
                let bytes =
                    wire::encode_json(value, MAX_FRAME_BYTES).map_err(|error| error.to_string())?;
                timeout(WRITE_TIMEOUT, sink.send(Message::Binary(bytes.into())))
                    .await
                    .map_err(|_| "stream write timed out".to_owned())?
                    .map_err(|error| format!("write stream frame: {error}"))
            }
        }
    }

    /// Turn a stream away before it serves: every stream kind's refusal is one
    /// `Response::Err` frame, then the end of the stream.
    pub(crate) async fn refuse(&mut self, error: WireError) {
        if self.write_json(&Response::Err(error)).await.is_ok() {
            let _ = self.finish().await;
        }
    }

    pub(crate) async fn write_raw(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.write_raw_parts(&[], bytes).await
    }

    /// Keep PTY's offset and output in one final frame, without constructing
    /// another tagged body just to copy it into a WebSocket message.
    pub(crate) async fn write_raw_parts(
        &mut self,
        prefix: &[u8],
        bytes: &[u8],
    ) -> Result<(), String> {
        match self {
            Self::Quic { send, .. } => timeout(
                WRITE_TIMEOUT,
                wire::write_raw_frame_parts(send, prefix, bytes, MAX_FRAME_BYTES),
            )
            .await
            .map_err(|_| "stream write timed out".to_owned())?
            .map_err(|error| error.to_string()),
            Self::Web { sink, .. } => write_web(sink, RAW_TAG, prefix, bytes).await,
        }
    }

    pub(crate) async fn write_tagged_bytes(&mut self, tag: u8, body: &[u8]) -> Result<(), String> {
        match self {
            Self::Quic { send, .. } => timeout(
                WRITE_TIMEOUT,
                wire::write_tagged_bytes(send, tag, body, MAX_FRAME_BYTES),
            )
            .await
            .map_err(|_| "stream write timed out".to_owned())?
            .map_err(|error| error.to_string()),
            Self::Web { sink, .. } => write_web(sink, tag, &[], body).await,
        }
    }

    pub(crate) async fn reset(&mut self) {
        match self {
            Self::Quic { send, .. } => {
                let _ = send.reset(0u32.into());
            }
            Self::Web { sink, .. } => {
                let _ = send_policy_close(sink, 1011).await;
            }
        }
    }

    pub(crate) async fn finish(&mut self) -> Result<(), String> {
        match self {
            Self::Quic { send, .. } => send.finish().map_err(|error| error.to_string()),
            Self::Web {
                sink,
                stop,
                policy_closed,
            } => {
                let code = *stop.borrow();
                if !*policy_closed && matches!(code, Some(1008 | 1009)) {
                    send_policy_close(sink, code.unwrap()).await?;
                    *policy_closed = true;
                }
                timeout(WRITE_TIMEOUT, sink.close())
                    .await
                    .map_err(|_| "stream close timed out".to_owned())?
                    .map_err(|error| format!("close stream: {error}"))
            }
        }
    }

    pub(crate) async fn stopped(&mut self) {
        match self {
            Self::Quic { send, connection } => {
                tokio::select! { _ = send.stopped() => {}, _ = connection.closed() => {} }
            }
            Self::Web {
                sink,
                stop,
                policy_closed,
            } => {
                while stop.borrow().is_none() {
                    if stop.changed().await.is_err() {
                        return;
                    }
                }
                let code = *stop.borrow();
                if !*policy_closed && matches!(code, Some(1008 | 1009)) {
                    *policy_closed = true;
                    let _ = send_policy_close(sink, code.unwrap()).await;
                }
            }
        }
    }
}

async fn write_web(sink: &mut WebSink, tag: u8, prefix: &[u8], bytes: &[u8]) -> Result<(), String> {
    let length = prefix
        .len()
        .checked_add(bytes.len())
        .ok_or_else(|| "stream frame size overflow".to_owned())?;
    if length > MAX_FRAME_BYTES {
        return Err(format!("frame exceeds {MAX_FRAME_BYTES}-byte limit"));
    }
    let mut frame = Vec::with_capacity(length + 1);
    frame.push(tag);
    frame.extend_from_slice(prefix);
    frame.extend_from_slice(bytes);
    timeout(WRITE_TIMEOUT, sink.send(Message::Binary(frame.into())))
        .await
        .map_err(|_| "stream write timed out".to_owned())?
        .map_err(|error| format!("write stream frame: {error}"))
}

async fn send_policy_close(sink: &mut WebSink, code: u16) -> Result<(), String> {
    timeout(
        WRITE_TIMEOUT,
        sink.send(Message::Close(Some(CloseFrame {
            code,
            reason: "".into(),
        }))),
    )
    .await
    .map_err(|_| "stream policy close timed out".to_owned())?
    .map_err(|error| format!("close stream: {error}"))
}

fn signal_stop(stop: &watch::Sender<Option<u16>>, code: u16) {
    if stop.borrow().is_none() {
        let _ = stop.send(Some(code));
    }
}

impl StreamReader {
    pub(crate) fn quic(recv: RecvStream) -> Self {
        Self::Quic(recv)
    }

    pub(crate) fn web(stream: WebStream, stop: watch::Sender<Option<u16>>) -> Self {
        Self::Web { stream, stop }
    }

    pub(crate) fn is_web(&self) -> bool {
        matches!(self, Self::Web { .. })
    }

    /// FileRead accepts no client application frames. Watch the web half solely
    /// for disconnect/control frames; unexpected input ends its writer.
    pub(crate) async fn observe_close(&mut self) -> Result<(), String> {
        if let Self::Web { stream, stop } = self {
            loop {
                let (result, code) = match stream.next().await {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => (Ok(()), 1000),
                    Some(Ok(Message::Binary(_) | Message::Text(_))) => (
                        Err("unexpected FileRead application input".to_owned()),
                        1008,
                    ),
                    Some(Err(error)) => (Err(format!("read file stream: {error}")), 1000),
                };
                signal_stop(stop, code);
                return result;
            }
        }
        Ok(())
    }

    pub(crate) async fn read_tagged<T: DeserializeOwned>(&mut self) -> Result<Frame<T>, String> {
        match self.read_tagged_bytes().await? {
            Some((JSON_TAG, body)) => {
                serde_json::from_slice(&body)
                    .map(Frame::Json)
                    .map_err(|error| {
                        if let Self::Web { stop, .. } = self {
                            signal_stop(stop, 1008);
                        }
                        format!("decode stream frame: {error}")
                    })
            }
            Some((RAW_TAG, body)) => Ok(Frame::Raw(body)),
            Some(_) => unreachable!(),
            None => Err("stream closed".to_owned()),
        }
    }

    pub(crate) async fn read_tagged_bytes(&mut self) -> Result<Option<(u8, Bytes)>, String> {
        match self {
            Self::Quic(recv) => {
                // Distinguish a FIN between frames from a truncated body: the wire
                // codec deliberately treats all short reads as transport errors.
                use tokio::io::AsyncReadExt;
                let Some(first) = recv
                    .read_chunk(1)
                    .await
                    .map_err(|error| error.to_string())?
                else {
                    return Ok(None);
                };
                wire::read_tagged_bytes(&mut first.chain(recv), MAX_FRAME_BYTES)
                    .await
                    .map(Some)
                    .map_err(|error| error.to_string())
            }
            Self::Web { stream, stop } => loop {
                let message = match stream.next().await {
                    Some(Ok(message)) => message,
                    Some(Err(error)) => {
                        signal_stop(stop, 1000);
                        return Err(format!("read stream frame: {error}"));
                    }
                    None => {
                        signal_stop(stop, 1000);
                        return Err("stream closed".to_owned());
                    }
                };
                match message {
                    Message::Binary(bytes) => {
                        if bytes.len() > MAX_FRAME_BYTES + 1 {
                            signal_stop(stop, 1009);
                            return Err("stream frame exceeds size limit".to_owned());
                        }
                        if let Some(&tag @ (JSON_TAG | RAW_TAG)) = bytes.first() {
                            return Ok(Some((tag, bytes.slice(1..))));
                        }
                        signal_stop(stop, 1008);
                        return Err("unknown or missing stream frame tag".to_owned());
                    }
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Close(_) => {
                        signal_stop(stop, 1000);
                        return Ok(None);
                    }
                    Message::Text(_) => {
                        signal_stop(stop, 1008);
                        return Err("expected binary stream frame".to_owned());
                    }
                }
            },
        }
    }

    pub(crate) async fn read_json<T: DeserializeOwned>(&mut self) -> Result<T, String> {
        match self {
            Self::Quic(recv) => wire::read_frame(recv)
                .await
                .map_err(|error| error.to_string()),
            Self::Web { .. } => match self.read_tagged().await? {
                Frame::Json(value) => Ok(value),
                Frame::Raw(_) => {
                    if let Self::Web { stop, .. } = self {
                        signal_stop(stop, 1008);
                    }
                    Err("expected JSON frame, received raw frame".to_owned())
                }
            },
        }
    }
}

impl Drop for StreamReader {
    fn drop(&mut self) {
        if let Self::Web { stop, .. } = self {
            signal_stop(stop, 1000);
        }
    }
}
