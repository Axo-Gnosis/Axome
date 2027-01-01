use crate::ClientError;
use axome_protocol::rpc::{WireError, MAX_FRAME_BYTES};
use bytes::Bytes;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Write};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const JSON_TAG: u8 = 0;
pub const RAW_TAG: u8 = 1;

/// One decoded tagged frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame<T> {
    Json(T),
    Raw(Bytes),
}

/// Decode one frame body by its tag, which the reader already checked.
pub fn decode<T: DeserializeOwned>(tag: u8, body: Bytes) -> Result<Frame<T>, ClientError> {
    match tag {
        JSON_TAG => serde_json::from_slice(&body)
            .map(Frame::Json)
            .map_err(|error| ClientError::transport("decode frame", error)),
        RAW_TAG => Ok(Frame::Raw(body)),
        _ => Err(ClientError::Transport(format!("unknown frame tag {tag}"))),
    }
}

/// Encode a JSON tag and body, limiting the body without counting the tag.
pub fn encode_json<T: Serialize>(value: &T, limit: usize) -> Result<Vec<u8>, ClientError> {
    let mut body = LimitedBuffer::new(limit);
    serde_json::to_writer(&mut body, value)
        .map_err(|error| ClientError::transport("encode frame", error))?;
    Ok(body.bytes)
}

/// Write `u32 body length + JSON tag + JSON body`.
pub async fn write_frame<T: Serialize>(
    send: &mut (impl AsyncWrite + Unpin),
    value: &T,
) -> Result<(), ClientError> {
    write_frame_with_limit(send, value, MAX_FRAME_BYTES).await
}

/// Write one JSON frame with a caller-selected body limit.
pub async fn write_frame_with_limit<T: Serialize>(
    send: &mut (impl AsyncWrite + Unpin),
    value: &T,
    limit: usize,
) -> Result<(), ClientError> {
    let bytes = encode_json(value, limit)?;
    write_tagged_bytes(send, JSON_TAG, &bytes[1..], limit).await
}

/// Write `u32 body length + raw tag + bytes`.
pub async fn write_raw_frame(
    send: &mut (impl AsyncWrite + Unpin),
    bytes: &[u8],
) -> Result<(), ClientError> {
    write_raw_frame_parts(send, &[], bytes, MAX_FRAME_BYTES).await
}

/// Write one raw frame without copying its prefix and body into a new buffer.
pub async fn write_raw_frame_parts<W: AsyncWrite + Unpin>(
    send: &mut W,
    prefix: &[u8],
    bytes: &[u8],
    limit: usize,
) -> Result<(), ClientError> {
    write_parts(send, RAW_TAG, prefix, bytes, limit).await
}

/// Write a bounded frame without interpreting its body.
pub async fn write_tagged_bytes(
    send: &mut (impl AsyncWrite + Unpin),
    tag: u8,
    body: &[u8],
    limit: usize,
) -> Result<(), ClientError> {
    write_parts(send, tag, &[], body, limit).await
}

fn check_tag(tag: u8) -> Result<(), ClientError> {
    match tag {
        JSON_TAG | RAW_TAG => Ok(()),
        _ => Err(ClientError::Transport(format!("unknown frame tag {tag}"))),
    }
}

async fn write_parts(
    send: &mut (impl AsyncWrite + Unpin),
    tag: u8,
    prefix: &[u8],
    bytes: &[u8],
    limit: usize,
) -> Result<(), ClientError> {
    check_tag(tag)?;
    let body_length = prefix
        .len()
        .checked_add(bytes.len())
        .ok_or_else(|| ClientError::Transport("stream frame size overflow".to_owned()))?;
    if body_length > limit {
        return Err(ClientError::Transport(format!(
            "frame of {body_length} bytes exceeds {limit}-byte limit"
        )));
    }
    let length = u32::try_from(body_length).map_err(|_| {
        ClientError::Transport(format!("frame of {body_length} bytes exceeds u32 length"))
    })?;
    let mut header = [0; 5];
    header[..4].copy_from_slice(&length.to_be_bytes());
    header[4] = tag;
    send.write_all(&header)
        .await
        .map_err(|error| ClientError::transport("write frame header", error))?;
    send.write_all(prefix)
        .await
        .map_err(|error| ClientError::transport("write frame prefix", error))?;
    send.write_all(bytes)
        .await
        .map_err(|error| ClientError::transport("write frame body", error))?;
    Ok(())
}

/// Read one tagged JSON or raw frame, bounded by the protocol ceiling.
pub async fn read_tagged_frame<T: DeserializeOwned>(
    recv: &mut (impl AsyncRead + Unpin),
) -> Result<Frame<T>, ClientError> {
    read_tagged_frame_with_limit(recv, MAX_FRAME_BYTES).await
}

/// Read one tagged JSON or raw frame with a caller-selected body limit.
pub async fn read_tagged_frame_with_limit<T: DeserializeOwned>(
    recv: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> Result<Frame<T>, ClientError> {
    let (tag, body) = read_tagged_bytes(recv, limit).await?;
    decode(tag, body)
}

/// Read a bounded frame without interpreting its body.
pub async fn read_tagged_bytes(
    recv: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> Result<(u8, Bytes), ClientError> {
    let frame = Bytes::from(read_tagged_buffer(recv, limit).await?);
    Ok((frame[0], frame.slice(1..)))
}

/// Read a bounded frame as one buffer: its tag followed by its body, so a
/// forwarder passes it on without copying. Never empty, even for an empty body.
pub async fn read_tagged_buffer(
    recv: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> Result<Vec<u8>, ClientError> {
    let mut length = [0; 4];
    recv.read_exact(&mut length)
        .await
        .map_err(|error| ClientError::transport("read frame length", error))?;
    let length = u32::from_be_bytes(length) as usize;
    if length > limit {
        return Err(ClientError::Transport(format!(
            "frame of {length} bytes exceeds {limit}-byte limit"
        )));
    }

    let mut tag = [0];
    recv.read_exact(&mut tag)
        .await
        .map_err(|error| ClientError::transport("read frame tag", error))?;
    check_tag(tag[0])?;

    let mut frame = vec![0; 1 + length];
    frame[0] = tag[0];
    recv.read_exact(&mut frame[1..])
        .await
        .map_err(|error| ClientError::transport("read frame body", error))?;
    Ok(frame)
}

/// Read one JSON frame, rejecting raw frames.
pub async fn read_frame<T: DeserializeOwned>(
    recv: &mut (impl AsyncRead + Unpin),
) -> Result<T, ClientError> {
    read_frame_with_limit(recv, MAX_FRAME_BYTES).await
}

/// Read one JSON frame with a caller-selected body limit, rejecting raw frames.
pub async fn read_frame_with_limit<T: DeserializeOwned>(
    recv: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> Result<T, ClientError> {
    match read_tagged_frame_with_limit(recv, limit).await? {
        Frame::Json(value) => Ok(value),
        Frame::Raw(_) => Err(ClientError::Transport(
            "expected JSON frame, received raw frame".to_owned(),
        )),
    }
}

/// Read one raw binary frame with a caller-selected body limit, rejecting JSON frames.
pub async fn read_raw_frame_with_limit(
    recv: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> Result<Bytes, ClientError> {
    match read_tagged_bytes(recv, limit).await? {
        (RAW_TAG, body) => Ok(body),
        _ => Err(ClientError::Transport(
            "expected raw frame, received JSON frame".to_owned(),
        )),
    }
}

/// The `Response::Err` frame a service sends instead of serving a stream.
#[derive(Deserialize)]
struct Refusal {
    #[serde(rename = "Err")]
    error: WireError,
}

/// Decode a data stream's JSON frame. A stream the service will not serve is
/// refused with one `Response::Err` frame instead, which decodes as `Err`.
pub fn decode_stream_frame<T: DeserializeOwned>(
    body: &[u8],
) -> Result<Result<T, WireError>, ClientError> {
    serde_json::from_slice(body).map(Ok).or_else(|error| {
        serde_json::from_slice::<Refusal>(body)
            .map(|refusal| Err(refusal.error))
            .map_err(|_| ClientError::transport("decode frame", error))
    })
}

/// Read a data stream's next JSON frame, or the refusal that replaces it.
pub async fn read_stream_frame<T: DeserializeOwned>(
    recv: &mut (impl AsyncRead + Unpin),
) -> Result<Result<T, WireError>, ClientError> {
    match read_tagged_bytes(recv, MAX_FRAME_BYTES).await? {
        (JSON_TAG, body) => decode_stream_frame(&body),
        _ => Err(ClientError::Transport(
            "expected JSON frame, received raw frame".to_owned(),
        )),
    }
}

struct LimitedBuffer {
    bytes: Vec<u8>,
    limit: usize,
}

impl LimitedBuffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: vec![JSON_TAG],
            limit,
        }
    }
}

impl Write for LimitedBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len() - 1) {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!("frame exceeds {}-byte limit", self.limit),
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::duplex;

    #[tokio::test]
    async fn tagged_json_and_raw_frames_round_trip() {
        let (mut send, mut recv) = duplex(128);

        write_frame(&mut send, &json!({"answer": 42}))
            .await
            .unwrap();
        write_raw_frame(&mut send, b"\0raw").await.unwrap();

        assert_eq!(
            read_tagged_frame::<serde_json::Value>(&mut recv)
                .await
                .unwrap(),
            Frame::Json(json!({"answer": 42}))
        );
        assert_eq!(
            read_tagged_frame::<serde_json::Value>(&mut recv)
                .await
                .unwrap(),
            Frame::Raw(Bytes::from_static(b"\0raw"))
        );
    }

    #[tokio::test]
    async fn raw_layout_is_length_then_tag_then_body() {
        let (mut send, mut recv) = duplex(16);
        write_raw_frame_parts(&mut send, b"a", b"bc", 3)
            .await
            .unwrap();

        let mut encoded = [0; 8];
        recv.read_exact(&mut encoded).await.unwrap();
        assert_eq!(encoded, [0, 0, 0, 3, RAW_TAG, b'a', b'b', b'c']);
    }

    #[tokio::test]
    async fn length_is_checked_before_allocating_or_reading_body() {
        let (mut send, mut recv) = duplex(16);
        send.write_all(&5u32.to_be_bytes()).await.unwrap();

        let error = read_tagged_frame_with_limit::<serde_json::Value>(&mut recv, 4)
            .await
            .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)));
    }

    #[tokio::test]
    async fn unknown_tag_is_rejected() {
        let (mut send, mut recv) = duplex(16);
        send.write_all(&0u32.to_be_bytes()).await.unwrap();
        send.write_all(&[2]).await.unwrap();

        let error = read_tagged_frame_with_limit::<serde_json::Value>(&mut recv, 4)
            .await
            .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)));
    }

    #[tokio::test]
    async fn json_reader_rejects_raw_frame() {
        let (mut send, mut recv) = duplex(16);
        write_raw_frame(&mut send, b"x").await.unwrap();

        let error = read_frame::<serde_json::Value>(&mut recv)
            .await
            .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)));
    }

    #[tokio::test]
    async fn raw_writer_enforces_body_limit() {
        let mut send = Vec::new();

        let error = write_raw_frame_parts(&mut send, b"too ", b"long", 7)
            .await
            .unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)));
        assert!(send.is_empty(), "rejected frame wrote partial bytes");
    }

    #[tokio::test]
    async fn json_body_limit_excludes_tag_and_rejects_before_writing() {
        assert_eq!(encode_json(&42, 2).unwrap(), [JSON_TAG, b'4', b'2']);
        assert!(encode_json(&42, 1).is_err());

        let mut send = Vec::new();
        assert!(write_frame_with_limit(&mut send, &42, 1).await.is_err());
        assert!(send.is_empty(), "rejected frame wrote partial bytes");
        write_frame_with_limit(&mut send, &42, 2).await.unwrap();
        assert_eq!(send, [0, 0, 0, 2, JSON_TAG, b'4', b'2']);
        assert_eq!(
            read_frame_with_limit::<u32>(&mut send.as_slice(), 2)
                .await
                .unwrap(),
            42
        );
    }

    #[tokio::test]
    async fn raw_reader_accepts_raw_and_rejects_json_or_oversized() {
        let mut send = Vec::new();
        write_raw_frame_parts(&mut send, b"\0", b"xyz", 4)
            .await
            .unwrap();
        assert_eq!(
            read_raw_frame_with_limit(&mut send.as_slice(), 4)
                .await
                .unwrap(),
            Bytes::from_static(b"\0xyz")
        );
        assert!(matches!(
            read_raw_frame_with_limit(&mut send.as_slice(), 3).await,
            Err(ClientError::Transport(_))
        ));

        let mut json_buf = Vec::new();
        write_frame_with_limit(&mut json_buf, &42, 8).await.unwrap();
        assert!(matches!(
            read_raw_frame_with_limit(&mut json_buf.as_slice(), 8).await,
            Err(ClientError::Transport(_))
        ));
    }
}
