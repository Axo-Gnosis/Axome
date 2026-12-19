use crate::{
    chat_stream, chat_transfer,
    dispatch::ServerContext,
    file_stream,
    folders::{require_absolute, FolderOperation},
    lsp_stream, pty_stream,
    route::Destination,
    session::Session,
    stream::{StreamReader, StreamWriter},
};
use axome_core::Host;
use axome_protocol::rpc::{
    ChatDown, ChatExportDown, ChatImportDown, FileReadDown, FileWatchDown, Open, WireError,
};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{watch, Mutex},
    time::timeout,
};

const REFUSAL_ACK_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) enum OpenOutcome {
    Complete,
    Unauthorized,
}

/// Serve a data open after the transport has checked its connection policy.
pub(crate) async fn serve_open(
    destination: Destination,
    open: Open,
    host: Arc<Host>,
    context: Arc<ServerContext>,
    session: &Mutex<Session>,
    writer: StreamWriter,
    reader: StreamReader,
    shutdown: watch::Receiver<bool>,
) -> OpenOutcome {
    if let Destination::Machine(upstream) = destination {
        upstream.stream(open, writer, reader, shutdown).await;
        return OpenOutcome::Complete;
    }
    match open {
        Open::Pty {
            run_id,
            folder_path,
            terminal,
            cursor,
        } => {
            pty_stream::run(
                host,
                context.runs.fanout(&run_id),
                run_id,
                folder_path,
                terminal,
                cursor,
                writer,
                reader,
                shutdown,
            )
            .await;
        }
        Open::Chat {
            attach_id,
            folder_path,
            session_id,
        } => {
            match claim_folder(&host, &context, session, &folder_path, "folder_path").await {
                Ok(folder) => drop(folder),
                Err(error) => {
                    return reject_claim(writer, reader, error, |error| ChatDown::Closed { error })
                        .await;
                }
            }
            chat_stream::run(
                host,
                attach_id,
                folder_path,
                session_id,
                writer,
                reader,
                shutdown,
            )
            .await;
        }
        Open::ChatExport {
            folder_path,
            session_id,
        } => {
            if let Err(error) = authorize_path(session, &folder_path, "folder_path").await {
                return reject_claim(writer, reader, error, |error| ChatExportDown::Error {
                    error,
                })
                .await;
            }
            chat_transfer::export(host, folder_path, session_id, writer, reader, shutdown).await;
        }
        Open::ChatImport { folder_path } => {
            if let Err(error) = authorize_path(session, &folder_path, "folder_path").await {
                return reject_claim(writer, reader, error, |error| ChatImportDown::Error {
                    error,
                })
                .await;
            }
            chat_transfer::import(host, folder_path, writer, reader, shutdown).await;
        }
        Open::Lsp { session_id } => {
            let owner = session.lock().await.subscriber_id.clone();
            lsp_stream::run(host, context, session_id, owner, writer, reader, shutdown).await;
        }
        Open::FileRead {
            project_path,
            file_path,
            version,
        } => {
            if let Err(error) = authorize_path(session, &project_path, "project_path").await {
                return reject_claim(writer, reader, error, |error| FileReadDown::Error { error })
                    .await;
            }
            file_stream::run(
                host,
                project_path,
                file_path,
                version,
                writer,
                reader,
                shutdown,
            )
            .await;
        }
        Open::FileWatch {
            project_path,
            file_path,
        } => {
            if let Err(error) = authorize_path(session, &project_path, "project_path").await {
                return reject_claim(writer, reader, error, |error| FileWatchDown::Error {
                    error,
                })
                .await;
            }
            file_stream::watch(host, project_path, file_path, writer, reader, shutdown).await;
        }
        Open::Rpc(_) | Open::Events => unreachable!("not a data stream"),
    }
    OpenOutcome::Complete
}

async fn authorize_path(
    session: &Mutex<Session>,
    path: &str,
    field: &str,
) -> Result<(), WireError> {
    session.lock().await.require_paired()?;
    require_absolute(path, field)
}

async fn claim_folder(
    host: &Arc<Host>,
    context: &ServerContext,
    session: &Mutex<Session>,
    path: &str,
    field: &str,
) -> Result<FolderOperation, WireError> {
    session.lock().await.require_paired()?;
    context.folders.claim(host, session, path, field).await
}

async fn reject_claim<T: Serialize>(
    mut writer: StreamWriter,
    reader: StreamReader,
    error: WireError,
    frame: impl FnOnce(WireError) -> T,
) -> OpenOutcome {
    let unauthorized = matches!(error, WireError::Unauthorized { .. });
    let _ = writer.write_json(&frame(error)).await;
    let _ = writer.finish().await;
    if unauthorized {
        // Signal the WebSocket writer too: this rejected stream has no reader task.
        drop(reader);
        // Let the peer receive the error before QUIC closes the connection.
        let _ = timeout(REFUSAL_ACK_TIMEOUT, writer.stopped()).await;
        OpenOutcome::Unauthorized
    } else {
        OpenOutcome::Complete
    }
}
