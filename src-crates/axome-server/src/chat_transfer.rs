use crate::{
    context::{on_host, ServerContext},
    route::{self, Destination},
    session::Session,
    stream::{StreamReader, StreamWriter},
};
use axome_client::wire::{decode_stream_frame, JSON_TAG};
use axome_core::{
    errors::{self, ApiError},
    Host,
};
use axome_protocol::{
    rpc::{
        ChatExportDown, ChatImportDown, ChatImportUp, Open, Request, WireError,
        MAX_FILE_CHUNK_BYTES,
    },
    session::{ChatCopied, ChatMoved},
};
use serde::de::DeserializeOwned;
use std::{path::Path, sync::Arc};
use tempfile::{NamedTempFile, TempPath};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{watch, Mutex},
};

#[cfg(not(test))]
use axome_protocol::rpc::MAX_CHAT_ARCHIVE_BYTES;
#[cfg(test)]
const MAX_CHAT_ARCHIVE_BYTES: u64 = MAX_FILE_CHUNK_BYTES as u64;

fn internal(message: impl ToString) -> WireError {
    WireError::Internal {
        message: message.to_string(),
    }
}

/// A refused transfer stream keeps the other machine's structured error.
fn reply<T: DeserializeOwned>(body: &[u8]) -> Result<T, WireError> {
    decode_stream_frame(body).unwrap_or_else(|_| Err(internal("unexpected reply")))
}

async fn send_file(writer: &mut StreamWriter, archive: &Path) -> Result<(), WireError> {
    let mut file = File::open(archive).await.map_err(ApiError::from)?;
    let mut buf = vec![0; MAX_FILE_CHUNK_BYTES];
    loop {
        let count = tokio::select! {
            biased;
            _ = writer.stopped() => return Err(internal("stream stopped")),
            result = file.read(&mut buf) => result.map_err(ApiError::from)?,
        };
        if count == 0 {
            return Ok(());
        }
        writer.write_raw(&buf[..count]).await.map_err(internal)?;
    }
}

// Keep cleanup armed until the terminal frame confirms the entire archive.
async fn receive_file(
    host: &Host,
    reader: &mut StreamReader,
    terminal: impl FnOnce(&[u8]) -> Result<(), WireError>,
) -> Result<TempPath, WireError> {
    let dir = host.dirs.transfer();
    let (file, archive) = tokio::task::spawn_blocking(move || NamedTempFile::new_in(dir))
        .await
        .map_err(ApiError::from)?
        .map_err(ApiError::from)?
        .into_parts();
    let mut file = File::from_std(file);
    let mut size = 0u64;
    while let Some((tag, bytes)) = reader.read_tagged_bytes().await.map_err(internal)? {
        if tag == JSON_TAG {
            terminal(&bytes)?;
            file.flush().await.map_err(ApiError::from)?;
            return Ok(archive);
        }
        size += bytes.len() as u64;
        if size > MAX_CHAT_ARCHIVE_BYTES {
            return Err(errors::chat_too_large_to_copy(size).into());
        }
        file.write_all(&bytes).await.map_err(ApiError::from)?;
    }
    Err(internal("incomplete chat archive"))
}

pub(crate) async fn export(
    host: Arc<Host>,
    folder_path: String,
    session_id: String,
    mut writer: StreamWriter,
    mut reader: StreamReader,
    mut shutdown: watch::Receiver<bool>,
) {
    let produce = async {
        let archive = tokio::select! {
            biased;
            _ = writer.stopped() => return,
            result = on_host(&host, move |host| host.chat_export(folder_path, session_id)) => result,
        };
        let result = match archive {
            Ok(path) => send_file(&mut writer, &path).await,
            Err(error) => Err(error),
        };
        let terminal = match result {
            Ok(()) => ChatExportDown::Complete,
            Err(error) => ChatExportDown::Error { error },
        };
        if writer.write_json(&terminal).await.is_ok() {
            let _ = writer.finish().await;
        }
    };
    tokio::select! {
        biased;
        _ = shutdown.changed() => {},
        _ = reader.observe_close(), if reader.is_web() => {},
        _ = produce => {},
    }
}

pub(crate) async fn import(
    host: Arc<Host>,
    folder_path: String,
    mut writer: StreamWriter,
    mut reader: StreamReader,
    mut shutdown: watch::Receiver<bool>,
) {
    let consume = async {
        let archive = receive_file(&host, &mut reader, |body| {
            let ChatImportUp::End = serde_json::from_slice(body).map_err(internal)?;
            Ok(())
        })
        .await?;
        on_host(&host, move |host| host.chat_import(&archive, folder_path)).await
    };
    tokio::select! {
        biased;
        _ = shutdown.changed() => {},
        _ = async {
            let result = tokio::select! {
                biased;
                _ = writer.stopped() => return,
                result = consume => result,
            };
            let terminal = match result {
                Ok(copy) => ChatImportDown::Complete { session_id: copy.session_id },
                Err(error) => ChatImportDown::Error { error },
            };
            if writer.write_json(&terminal).await.is_ok() {
                let _ = writer.finish().await;
            }
        } => {},
    }
}

/// Moves a chat: stops what it is running, copies it to the target, marks the original
/// Done and carries its pin. Nothing is copied unless the chat stopped; once the copy
/// exists it is kept, and a failure to close the original is reported in the result.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn move_chat(
    context: &Arc<ServerContext>,
    host: &Arc<Host>,
    session: &Arc<Mutex<Session>>,
    source_host: Option<String>,
    folder_path: String,
    session_id: String,
    target_host: Option<String>,
    target_folder: String,
) -> Result<ChatMoved, WireError> {
    let source = route::destination(context, session, source_host.as_deref()).await?;
    let target = route::destination(context, session, target_host.as_deref()).await?;
    if let (Destination::Machine(a), Destination::Machine(b)) = (&source, &target) {
        if a.id() == b.id() {
            return a
                .call(&Request::ChatMove {
                    source_host: None,
                    folder_path,
                    session_id,
                    target_host: None,
                    target_folder,
                })
                .await?
                .chat_move();
        }
    }
    let pinned = match &source {
        Destination::Here => {
            let id = session_id.clone();
            on_host(host, move |host| host.chat_release(id)).await?
        }
        Destination::Machine(remote) => remote
            .call(&Request::ChatRelease {
                session_id: session_id.clone(),
            })
            .await?
            .chat_release()?,
    };
    let copied = copy(
        host,
        &source,
        &target,
        folder_path,
        session_id.clone(),
        target_folder,
    )
    .await?;
    let done = match &source {
        Destination::Here => on_host(host, move |host| host.chat_done(session_id)).await,
        Destination::Machine(remote) => remote
            .call(&Request::ChatDone { session_id })
            .await
            .and_then(|reply| reply.chat_done()),
    };
    if pinned {
        let id = copied.session_id.clone();
        let pin = match &target {
            Destination::Here => on_host(host, move |host| host.chat_set_pinned(id, true)).await,
            Destination::Machine(remote) => remote
                .call(&Request::ChatSetPinned {
                    session_id: id,
                    pinned: true,
                })
                .await
                .and_then(|reply| reply.chat_set_pinned()),
        };
        if let Err(error) = pin {
            tracing::warn!(?error, "a moved chat lost its pin");
        }
    }
    Ok(ChatMoved {
        folder_path: copied.folder_path,
        session_id: copied.session_id,
        source_open: done.err().map(|error| ApiError::from(error).to_string()),
    })
}

async fn copy(
    host: &Arc<Host>,
    source: &Destination,
    target: &Destination,
    folder_path: String,
    session_id: String,
    target_folder: String,
) -> Result<ChatCopied, WireError> {
    if let (Destination::Here, Destination::Here) = (source, target) {
        return on_host(host, move |host| {
            host.chat_copy(folder_path, session_id, target_folder)
        })
        .await;
    }
    let archive = match source {
        Destination::Here => {
            on_host(host, move |host| host.chat_export(folder_path, session_id)).await?
        }
        Destination::Machine(remote) => {
            let (_writer, mut reader) = remote
                .open(Open::ChatExport {
                    folder_path,
                    session_id,
                })
                .await?;
            receive_file(host, &mut reader, |body| match reply(body)? {
                ChatExportDown::Complete => Ok(()),
                ChatExportDown::Error { error } => Err(error),
            })
            .await?
        }
    };
    match target {
        Destination::Here => {
            on_host(host, move |host| host.chat_import(&archive, target_folder)).await
        }
        Destination::Machine(remote) => {
            let (mut writer, mut reader) = remote
                .open(Open::ChatImport {
                    folder_path: target_folder.clone(),
                })
                .await?;
            // A refusal can arrive before the upload finishes. Prefer its wire error
            // over the corresponding transport stop on the sending half.
            let sent = async {
                send_file(&mut writer, &archive).await?;
                writer
                    .write_json(&ChatImportUp::End)
                    .await
                    .map_err(internal)
            }
            .await;
            let _ = writer.finish().await;
            let body = match reader.read_tagged_bytes().await {
                Ok(Some((JSON_TAG, body))) => body,
                Err(error) => {
                    sent?;
                    return Err(internal(error));
                }
                _ => {
                    sent?;
                    return Err(internal("unexpected reply"));
                }
            };
            match reply(&body)? {
                ChatImportDown::Complete { session_id } => {
                    sent?;
                    Ok(ChatCopied {
                        folder_path: target_folder,
                        session_id,
                    })
                }
                ChatImportDown::Error { error } => Err(error),
            }
        }
    }
}

#[cfg(test)]
#[tokio::test(flavor = "multi_thread")]
async fn import_refuses_an_oversized_archive() -> anyhow::Result<()> {
    use axome_client::{
        local,
        wire::{read_frame, write_raw_frame},
    };
    let root = tempfile::tempdir()?;
    let dirs = axome_core::HostDirs::under(root.path());
    let transfer = dirs.transfer();
    std::fs::create_dir_all(&transfer)?;
    std::fs::write(transfer.join("stale"), b"leftover")?;
    let server = crate::serve(crate::ServeOptions {
        dirs: dirs.clone(),
        listen: None,
        config_file: None,
        desktop_command: None,
        web_assets_dir: None,
        bun: None,
        web_heartbeat: Default::default(),
    })
    .await?;
    let client = local::connect(&dirs, &local::discover(&dirs)?).await?;
    let (mut send, mut recv) = client
        .open_stream(
            None,
            Open::ChatImport {
                folder_path: root.path().to_string_lossy().into_owned(),
            },
        )
        .await?;
    write_raw_frame(&mut send, &vec![0; MAX_FILE_CHUNK_BYTES]).await?;
    write_raw_frame(&mut send, &[1]).await?;
    send.finish()?;
    let response = read_frame::<ChatImportDown>(&mut recv).await?;
    assert!(
        matches!(&response, ChatImportDown::Error { error: WireError::InvalidArgument { message } }
        if message.contains(&format!("too large to copy ({})", MAX_CHAT_ARCHIVE_BYTES + 1))),
        "{response:?}"
    );
    assert!(transfer.read_dir()?.next().is_none());
    client.close();
    server.shutdown().await;
    Ok(())
}
