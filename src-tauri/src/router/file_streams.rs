use super::{
    target::{remote_error, Target},
    RouterInner, WorkspaceRouter,
};
use axome_core::errors::ApiError;
use axome_protocol::rpc::{FileWatchDown, Open};
use parking_lot::Mutex;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::watch;

fn cancelled() -> ApiError {
    ApiError::InvalidArgument("File read cancelled".into())
}

struct StreamGuard<'a>(&'a FileStreams, (String, String));
impl Drop for StreamGuard<'_> {
    fn drop(&mut self) {
        self.0.reads.lock().remove(&self.1);
    }
}

/// Each streamed assembly holds up to 256 MiB; more than this queue.
const MAX_FILE_STREAMS: usize = 2;

fn append_file_chunk(bytes: &mut Vec<u8>, chunk: &[u8], total: u64) -> Result<(), ApiError> {
    let cap = axome_protocol::rpc::MAX_STREAM_FILE_BYTES;
    if chunk.len() > cap.saturating_sub(bytes.len())
        || bytes.len() as u64 + chunk.len() as u64 > total
    {
        return Err(ApiError::InvalidArgument(
            "File stream exceeds size limit".into(),
        ));
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

pub(super) struct FileStreams {
    reads: Mutex<HashMap<(String, String), tokio::sync::watch::Sender<bool>>>,
    permits: tokio::sync::Semaphore,
}

impl FileStreams {
    pub(super) fn new() -> Self {
        Self {
            reads: Mutex::new(HashMap::new()),
            permits: tokio::sync::Semaphore::new(MAX_FILE_STREAMS),
        }
    }

    pub(super) fn release_owner(&self, owner: &str) {
        self.reads.lock().retain(|(window, _), cancel| {
            if window != owner {
                return true;
            }
            let _ = cancel.send(true);
            false
        });
    }

    pub(super) fn cancel(&self, owner: &str, request_id: &str) {
        let key = (owner.to_owned(), request_id.to_owned());
        let mut reads = self.reads.lock();
        // Keep a cancelled tombstone: cancellation may arrive before invocation.
        let cancel = reads
            .entry(key)
            .or_insert_with(|| tokio::sync::watch::channel(false).0);
        cancel.send_replace(true);
    }

    fn start(
        &self,
        owner: &str,
        request_id: &str,
    ) -> Result<(StreamGuard<'_>, watch::Receiver<bool>), ApiError> {
        if request_id.is_empty() || request_id.len() > 128 {
            return Err(ApiError::InvalidArgument(
                "Invalid file-read request id".into(),
            ));
        }
        let key = (owner.to_owned(), request_id.to_owned());
        let mut reads = self.reads.lock();
        if let Some(existing) = reads.get(&key) {
            if *existing.borrow() {
                reads.remove(&key);
                return Err(cancelled());
            }
            return Err(ApiError::InvalidArgument(
                "File-stream request id already in use".into(),
            ));
        }
        let (send, recv) = watch::channel(false);
        reads.insert(key.clone(), send);
        Ok((StreamGuard(self, key), recv))
    }

    async fn read(
        &self,
        inner: &Arc<RouterInner>,
        owner: &str,
        request_id: &str,
        project_path: String,
        file_path: String,
        version: String,
        size: u64,
        progress: impl Fn(u64, u64) + Send,
    ) -> Result<(Vec<u8>, String), ApiError> {
        let (_guard, mut stop) = self.start(owner, request_id)?;
        let cancellation = stop.clone();
        let progress = move |bytes, total| {
            progress(bytes, total);
            // Buffered frames can complete in one poll, before select! polls
            // its cancellation branch again. Stop at each chunk boundary too.
            if *cancellation.borrow() {
                return Err(cancelled());
            }
            Ok(())
        };
        tokio::select! {
            biased;
            _ = stop.changed() => Err(cancelled()),
            result = self.assemble(inner, project_path, file_path, version, size, progress) => {
                if *stop.borrow() {
                    Err(cancelled())
                } else {
                    result
                }
            },
        }
    }

    /// `version` and `size` are the caller's approved stat. The open on the
    /// side holding the file checks that identity once and pins it for every
    /// chunk, so nothing here stats again.
    async fn assemble(
        &self,
        inner: &Arc<RouterInner>,
        project_path: String,
        file_path: String,
        version: String,
        size: u64,
        progress: impl Fn(u64, u64) -> Result<(), ApiError> + Send,
    ) -> Result<(Vec<u8>, String), ApiError> {
        use axome_protocol::rpc::{FileReadDown, MAX_FILE_CHUNK_BYTES, MAX_STREAM_FILE_BYTES};
        use axome_remote::wire::{read_tagged_frame_with_limit, Frame};
        use sha2::{Digest, Sha256};
        if size > MAX_STREAM_FILE_BYTES as u64 {
            return Err(ApiError::TooLarge {
                size,
                limit: MAX_STREAM_FILE_BYTES as u64,
            });
        }
        // Held until this future ends by any path; waiting here stays
        // cancellable because the caller selects on cancellation.
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        let mut bytes = Vec::with_capacity(size as usize);
        progress(0, size)?;
        let final_version = if let Target::Remote { server, path } = Target::parse(&project_path)? {
            let client = inner.client(server).await?;
            let (mut send, mut recv) = client
                .open_stream(Open::FileRead {
                    project_path: path.into(),
                    file_path,
                    version,
                })
                .await
                .map_err(|error| remote_error(server, error))?;
            let _ = send.finish();
            let mut hash = Sha256::new();
            loop {
                match read_tagged_frame_with_limit::<FileReadDown>(&mut recv, MAX_FILE_CHUNK_BYTES)
                    .await
                    .map_err(|error| remote_error(server, error))?
                {
                    Frame::Raw(chunk) => {
                        append_file_chunk(&mut bytes, &chunk, size)?;
                        hash.update(&chunk);
                        progress(bytes.len() as u64, size)?;
                    }
                    // The daemon's version is trusted only once our own hash agrees.
                    Frame::Json(FileReadDown::Complete { version }) => {
                        if axome_core::encode_hex(&hash.finalize()) != version {
                            return Err(ApiError::Remote("File stream hash mismatch".into()));
                        }
                        break version;
                    }
                    Frame::Json(FileReadDown::Error { error }) => return Err(error.into()),
                }
            }
        } else {
            let mut reader = inner
                .local(move |host| host.file_open_read_stream(project_path, file_path, version))
                .await?;
            // Chunks land straight in the presized buffer; the reader hashes
            // exactly the bytes it appends, so its version is this content's.
            loop {
                let (next_reader, next_bytes, count) = tokio::task::spawn_blocking(move || {
                    let count = reader.read_chunk(&mut bytes);
                    (reader, bytes, count)
                })
                .await?;
                reader = next_reader;
                bytes = next_bytes;
                if count? == 0 {
                    break reader.version();
                }
                progress(bytes.len() as u64, size)?;
            }
        };
        if bytes.len() as u64 != size {
            return Err(ApiError::Remote("File stream size mismatch".into()));
        }
        Ok((bytes, final_version))
    }
}

impl WorkspaceRouter {
    pub fn cancel_file_read(&self, owner: &str, request_id: &str) {
        self.inner.file_streams.cancel(owner, request_id);
    }

    pub async fn read_file_stream(
        &self,
        owner: &str,
        request_id: &str,
        project_path: String,
        file_path: String,
        version: String,
        size: u64,
        progress: impl Fn(u64, u64) + Send,
    ) -> Result<axome_protocol::files::FileContent, ApiError> {
        let (bytes, version) = self
            .inner
            .file_streams
            .read(
                &self.inner,
                owner,
                request_id,
                project_path,
                file_path,
                version,
                size,
                progress,
            )
            .await?;
        let content = String::from_utf8(bytes)
            .map_err(|_| ApiError::InvalidArgument("File is not valid UTF-8".into()))?;
        Ok(axome_protocol::files::FileContent { content, version })
    }

    pub async fn read_file_bytes(
        &self,
        owner: &str,
        request_id: &str,
        project_path: String,
        file_path: String,
        version: String,
        size: u64,
    ) -> Result<Vec<u8>, ApiError> {
        let (bytes, _) = self
            .inner
            .file_streams
            .read(
                &self.inner,
                owner,
                request_id,
                project_path,
                file_path,
                version,
                size,
                |_, _| {},
            )
            .await?;
        Ok(bytes)
    }

    pub async fn watch_file(
        &self,
        owner: &str,
        request_id: &str,
        project_path: String,
        file_path: String,
        events: tauri::ipc::Channel<FileWatchDown>,
    ) -> Result<(), ApiError> {
        let (_guard, mut stop) = self.inner.file_streams.start(owner, request_id)?;
        tokio::select! {
            biased;
            _ = stop.changed() => Ok(()),
            result = self.watch_file_updates(project_path, file_path, events) => result,
        }
    }

    async fn watch_file_updates(
        &self,
        project_path: String,
        file_path: String,
        events: tauri::ipc::Channel<FileWatchDown>,
    ) -> Result<(), ApiError> {
        let emit = |event| {
            events
                .send(event)
                .map_err(|error| ApiError::Internal(error.to_string()))
        };
        if let Target::Remote { server, path } = Target::parse(&project_path)? {
            let client = self.inner.client(server).await?;
            let (mut send, mut recv) = client
                .open_stream(Open::FileWatch {
                    project_path: path.to_owned(),
                    file_path,
                })
                .await
                .map_err(|error| remote_error(server, error))?;
            let _ = send.finish();
            loop {
                match axome_remote::wire::read_frame(&mut recv)
                    .await
                    .map_err(|error| remote_error(server, error))?
                {
                    FileWatchDown::Error { error } => return Err(error.into()),
                    event => emit(event)?,
                }
            }
        }
        let mut watch = self
            .local(move |host| host.file_watch(project_path, file_path))
            .await?;
        emit(FileWatchDown::Ready)?;
        while watch.changed().await {
            emit(FileWatchDown::Changed)?;
        }
        Ok(())
    }
}
