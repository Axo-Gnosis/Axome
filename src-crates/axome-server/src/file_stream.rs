use crate::stream::{StreamReader, StreamWriter};
use axome_core::{errors::ApiError, services::folders::resolve_folder, Host};
use axome_protocol::rpc::{FileReadDown, FileWatchDown, WireError, MAX_FILE_CHUNK_BYTES};
use std::sync::Arc;
use tokio::{sync::watch, task::JoinSet};

pub(crate) async fn run(
    host: Arc<Host>,
    project_path: String,
    file_path: String,
    version: String,
    mut send: StreamWriter,
    mut recv: StreamReader,
    shutdown: watch::Receiver<bool>,
) {
    // FileRead has no application input. Its only reader observes peer closure
    // (or rejects unsolicited frames), then signals the writer. Join it before
    // returning: no upgraded WebSocket reader may outlive its file stream.
    let mut readers = JoinSet::new();
    if recv.is_web() {
        readers.spawn(async move {
            if let Err(error) = recv.observe_close().await {
                tracing::debug!(%error, "FileRead reader stopped");
            }
        });
    }
    produce(host, project_path, file_path, version, &mut send, shutdown).await;
    readers.abort_all();
    while readers.join_next().await.is_some() {}
}

/// The data stream owns the exact watch, not the session's project claims.
/// Admission protects installation only: an idle watcher must not fence removal.
pub(crate) async fn watch(
    host: Arc<Host>,
    project_path: String,
    file_path: String,
    mut send: StreamWriter,
    mut recv: StreamReader,
    mut shutdown: watch::Receiver<bool>,
) {
    let web = recv.is_web();
    tokio::select! {
        biased;
        _ = shutdown.changed() => return,
        _ = recv.observe_close(), if web => {},
        _ = watch_updates(host, project_path, file_path, &mut send) => {},
    }
    let _ = send.finish().await;
}

async fn watch_updates(
    host: Arc<Host>,
    project_path: String,
    file_path: String,
    send: &mut StreamWriter,
) {
    let result = tokio::select! {
        biased;
        _ = send.stopped() => return,
        result = async move {
            let admission = Arc::clone(&host.admission).read_owned().await;
            tokio::task::spawn_blocking(move || {
                let _admission = admission;
                host.file_watch(project_path, file_path)
            }).await.map_err(ApiError::from)?
        } => result,
    };
    let mut watcher = match result {
        Ok(watcher) => watcher,
        Err(error) => {
            let _ = send
                .write_json(&FileWatchDown::Error {
                    error: error.into(),
                })
                .await;
            return;
        }
    };
    if send.write_json(&FileWatchDown::Ready).await.is_err() {
        return;
    }
    loop {
        let changed = tokio::select! {
            biased;
            _ = send.stopped() => return,
            changed = watcher.changed() => changed,
        };
        if !changed || send.write_json(&FileWatchDown::Changed).await.is_err() {
            return;
        }
    }
}

async fn produce(
    host: Arc<Host>,
    project_path: String,
    file_path: String,
    version: String,
    send: &mut StreamWriter,
    mut shutdown: watch::Receiver<bool>,
) {
    let result = tokio::select! {
        biased;
        _ = shutdown.changed() => return,
        _ = send.stopped() => return,
        result = async move {
            let admission = Arc::clone(&host.admission).read_owned().await;
            tokio::task::spawn_blocking(move || {
                resolve_folder(&project_path)?;
                host.file_open_read_stream(project_path, file_path, version)
                    .map(|reader| (reader, admission))
            })
            .await
            .map_err(ApiError::from)?
        } => result,
    };
    let terminal = match result {
        Err(error) => FileReadDown::Error {
            error: error.into(),
        },
        Ok((mut reader, mut admission)) => {
            // One chunk buffer for the whole stream, moved into each blocking read and back.
            let mut chunk = Vec::with_capacity(MAX_FILE_CHUNK_BYTES);
            loop {
                // At most one chunk is in flight. Dropping this future can leave only
                // that bounded disk read running, never a detached full-file producer.
                let read = tokio::task::spawn_blocking(move || {
                    chunk.clear();
                    let count = reader.read_chunk(&mut chunk);
                    (reader, admission, chunk, count)
                });
                let result = tokio::select! {
                    biased;
                    _ = shutdown.changed() => return,
                    _ = send.stopped() => return,
                    result = read => result,
                };
                let (next_reader, next_admission, next_chunk, count) = match result {
                    Ok(result) => result,
                    Err(error) => {
                        break FileReadDown::Error {
                            error: WireError::Internal {
                                message: error.to_string(),
                            },
                        }
                    }
                };
                reader = next_reader;
                admission = next_admission;
                chunk = next_chunk;
                match count {
                    Err(error) => {
                        break FileReadDown::Error {
                            error: error.into(),
                        }
                    }
                    Ok(0) => {
                        break FileReadDown::Complete {
                            version: reader.version(),
                        }
                    }
                    Ok(_) => {
                        tokio::select! {
                            biased;
                            _ = shutdown.changed() => return,
                            result = send.write_raw(&chunk) => if result.is_err() { return; },
                        }
                    }
                }
            }
        }
    };
    tokio::select! {
        biased;
        _ = shutdown.changed() => {},
        _ = async {
            if send.write_json(&terminal).await.is_ok() {
                let _ = send.finish().await;
            }
        } => {},
    }
}
