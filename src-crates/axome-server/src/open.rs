use crate::{
    chat_stream, chat_transfer,
    context::ServerContext,
    file_stream,
    folders::require_absolute,
    lsp_stream, pty_stream,
    route::Destination,
    session::Session,
    stream::{StreamReader, StreamWriter},
};
use axome_core::Host;
use axome_protocol::rpc::{Open, WireError};
use std::sync::Arc;
use tokio::sync::{watch, Mutex};

async fn claim_chat_folder(
    context: &ServerContext,
    host: &Arc<Host>,
    session: &Mutex<Session>,
    folder_path: &str,
) -> Result<(), WireError> {
    match context
        .folders
        .claim(host, session, folder_path, "folder_path")
        .await
    {
        Ok(folder) => {
            drop(folder);
            Ok(())
        }
        // A chat outlives its folder: it is served read-only, without a claim.
        Err(WireError::FolderMissing { .. }) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Serve a data open after the transport has checked its connection policy,
/// pairing included. A check that fails here refuses the stream with one
/// `Response::Err` frame, whatever its kind.
pub(crate) async fn serve_open(
    destination: Destination,
    open: Open,
    host: Arc<Host>,
    context: Arc<ServerContext>,
    session: &Mutex<Session>,
    mut writer: StreamWriter,
    reader: StreamReader,
    shutdown: watch::Receiver<bool>,
) {
    if let Destination::Machine(upstream) = destination {
        upstream.stream(open, writer, reader, shutdown).await;
        return;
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
            if let Err(error) = claim_chat_folder(&context, &host, session, &folder_path).await {
                return writer.refuse(error).await;
            }
            chat_stream::run_chat(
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
        Open::ChatBoard {
            attach_id,
            folder_path,
            root_session_id,
        } => {
            if let Err(error) = claim_chat_folder(&context, &host, session, &folder_path).await {
                return writer.refuse(error).await;
            }
            chat_stream::run_board(
                host,
                attach_id,
                folder_path,
                root_session_id,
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
            if let Err(error) = require_absolute(&folder_path, "folder_path") {
                return writer.refuse(error).await;
            }
            chat_transfer::export(host, folder_path, session_id, writer, reader, shutdown).await;
        }
        Open::ChatImport { folder_path } => {
            if let Err(error) = require_absolute(&folder_path, "folder_path") {
                return writer.refuse(error).await;
            }
            chat_transfer::import(host, folder_path, writer, reader, shutdown).await;
        }
        Open::Lsp { session_id } => {
            let owner = session.lock().await.subscriber_id.clone();
            lsp_stream::run(host, context, session_id, owner, writer, reader, shutdown).await;
        }
        Open::FileRead {
            folder_path,
            file_path,
            version,
        } => {
            if let Err(error) = require_absolute(&folder_path, "folder_path") {
                return writer.refuse(error).await;
            }
            file_stream::run(
                host,
                folder_path,
                file_path,
                version,
                writer,
                reader,
                shutdown,
            )
            .await;
        }
        Open::FileWatch {
            folder_path,
            file_path,
        } => {
            if let Err(error) = require_absolute(&folder_path, "folder_path") {
                return writer.refuse(error).await;
            }
            file_stream::watch(host, folder_path, file_path, writer, reader, shutdown).await;
        }
        Open::Rpc(_) | Open::Events => unreachable!("not a data stream"),
    }
}
