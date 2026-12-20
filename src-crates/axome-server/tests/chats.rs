use crate::{
    service::local_client,
    support::{init_repo, next_host_event, test_support::isolated, Daemon},
};
use anyhow::{bail, Result};
use axome_client::{
    wire::{read_frame, read_stream_frame},
    RemoteClient, RemoteError,
};
use axome_protocol::{
    chat::{ChatBlock, ChatEntryBody, ChatEvent, ChatNotice, ChatPart, ChatThinking},
    rpc::{ChatDown, HostEventWire, Open, Reply, Request, WireError},
    session::ChatRow,
};
use std::{fs, time::Duration};

#[test]
fn transfer_copies_a_chat_between_machines() -> Result<()> {
    if isolated("chats::transfer_copies_a_chat_between_machines").is_none() {
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async { tokio::time::timeout(Duration::from_secs(30), transfer()).await? })
}

async fn transfer() -> Result<()> {
    // Exercise a real submission without credentials or an external model.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/v1", listener.local_addr()?);
    let app = axum::Router::new().route("/v1/chat/completions", axum::routing::post(|| async {
        ([("content-type", "text/event-stream")], concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hello back\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ))
    }));
    let model = tokio::spawn(async move { axum::serve(listener, app).await });
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    for daemon in [&a, &b] {
        fs::write(
            daemon.config.path().join("models.jsonc"),
            serde_json::json!({"providers": {"test": {
                "api": "openai-completions", "baseUrl": url, "apiKey": "offline",
                "models": [{"id": "m", "input": ["text"]}]
            }}})
            .to_string(),
        )?;
    }
    let a = a.restart().await?;
    let b = b.restart().await?;
    let client = local_client(&a).await?;
    let target = local_client(&b).await?;
    let machine = client
        .machine_pair(b.pair_link(false).await?, "B".into(), false)
        .await?;
    let source = tempfile::tempdir()?;
    let dest = tempfile::tempdir()?;
    init_repo(source.path())?;
    init_repo(dest.path())?;
    let folder_path = source.path().to_string_lossy().into_owned();
    let target_folder = dest.path().to_string_lossy().into_owned();
    let session_id = client
        .call_as(
            None,
            &Request::ChatCreate {
                folder_path: folder_path.clone(),
                model: "test/m".into(),
                thinking: ChatThinking::Off,
                service_tier: Default::default(),
            },
            Reply::chat_create,
        )
        .await?;
    let (_send, mut chat) = client
        .open_stream(
            None,
            Open::Chat {
                folder_path: folder_path.clone(),
                session_id: session_id.clone(),
                attach_id: "source".into(),
            },
        )
        .await?;
    let _ = read_frame::<ChatDown>(&mut chat).await?;
    client
        .call(
            None,
            &Request::ChatPrompt {
                folder_path: folder_path.clone(),
                session_id: session_id.clone(),
                request_id: "prompt".into(),
                parts: vec![ChatPart::Text {
                    text: "hello".into(),
                }],
            },
        )
        .await?;
    let mut replied = false;
    loop {
        match read_frame::<ChatDown>(&mut chat).await? {
            ChatDown::Closed { error } => bail!("{error:?}"),
            ChatDown::Event { event } => match *event {
                ChatEvent::Entry { entry }
                    if matches!(entry.body, ChatEntryBody::Assistant { .. }) =>
                {
                    replied = true
                }
                ChatEvent::Live { live } if replied && !live.running => break,
                ChatEvent::Error { message } => bail!("{message}"),
                _ => {}
            },
        }
    }
    let (_events, mut changes) = target.open_stream(None, Open::Events).await?;
    let copy = client
        .call_as(
            None,
            &Request::ChatTransfer {
                source_host: None,
                folder_path: folder_path.clone(),
                session_id: session_id.clone(),
                target_host: Some(machine.id.clone()),
                target_folder: target_folder.clone(),
            },
            Reply::chat_transfer,
        )
        .await?;
    assert_ne!(copy.session_id, session_id);
    assert_eq!(copy.folder_path, target_folder);
    loop {
        let list = target
            .call_as(None, &Request::ChatsList {}, Reply::chats_list)
            .await?;
        if list
            .chats
            .iter()
            .any(|row| row.session_id == copy.session_id && row.folder_path == target_folder)
        {
            break;
        }
        while !matches!(
            next_host_event(&mut changes).await?,
            HostEventWire::ChatsChanged(())
        ) {}
    }
    let (_send, mut chat) = target
        .open_stream(
            None,
            Open::Chat {
                folder_path: target_folder.clone(),
                session_id: copy.session_id.clone(),
                attach_id: "copy".into(),
            },
        )
        .await?;
    let ChatDown::Event { event } = read_frame(&mut chat).await? else {
        bail!("copy closed")
    };
    let ChatEvent::Snapshot { state } = *event else {
        bail!("missing snapshot")
    };
    assert!(state.entries.iter().any(|entry| matches!(&entry.body, ChatEntryBody::User { parts, .. } if matches!(parts.as_slice(), [ChatPart::Text { text }] if text == "hello"))));
    assert!(state.entries.iter().any(|entry| matches!(&entry.body, ChatEntryBody::Assistant { blocks, .. } if matches!(blocks.as_slice(), [ChatBlock::Text { text }] if text == "hello back"))), "{:?}", state.entries);
    assert!(state.entries.iter().any(|entry| matches!(&entry.body, ChatEntryBody::Notice { notice: ChatNotice::Host { text } } if text.contains("copied from") && text.contains(&folder_path) && text.contains(&target_folder))));
    // Reverse direction exercises the export stream and local import.
    let back = client
        .call_as(
            None,
            &Request::ChatTransfer {
                source_host: Some(machine.id.clone()),
                folder_path: target_folder.clone(),
                session_id: copy.session_id.clone(),
                target_host: None,
                target_folder: folder_path.clone(),
            },
            Reply::chat_transfer,
        )
        .await?;
    assert_eq!(back.folder_path, folder_path);
    assert_ne!(back.session_id, session_id);
    // Both ends on one other machine: the hub forwards the transfer, and the copy stays there.
    let beside = tempfile::tempdir()?;
    init_repo(beside.path())?;
    let beside_folder = beside.path().to_string_lossy().into_owned();
    let same = client
        .call_as(
            None,
            &Request::ChatTransfer {
                source_host: Some(machine.id.clone()),
                folder_path: target_folder.clone(),
                session_id: copy.session_id.clone(),
                target_host: Some(machine.id.clone()),
                target_folder: beside_folder.clone(),
            },
            Reply::chat_transfer,
        )
        .await?;
    assert_eq!(same.folder_path, beside_folder);
    assert_has_prompt(&target, &beside_folder, &same.session_id).await?;
    // The other machine refuses an export or an import stream before serving it;
    // the copy reports that machine's own error.
    for (source_host, source_folder, target_host, target_folder) in [
        (
            Some(machine.id.clone()),
            "relative",
            None,
            folder_path.as_str(),
        ),
        (
            None,
            folder_path.as_str(),
            Some(machine.id.clone()),
            "relative",
        ),
    ] {
        let refused = client
            .call_as(
                None,
                &Request::ChatTransfer {
                    source_host,
                    folder_path: source_folder.into(),
                    session_id: session_id.clone(),
                    target_host,
                    target_folder: target_folder.into(),
                },
                Reply::chat_transfer,
            )
            .await;
        match refused {
            Err(RemoteError::Wire(WireError::InvalidArgument { message })) => {
                assert_eq!(message, "remote folder_path must be absolute: relative")
            }
            other => bail!("expected the other machine's refusal, got {other:?}"),
        }
    }

    // A chat whose folder was deleted cannot be attached, but can be continued elsewhere.
    fs::remove_dir_all(source.path())?;
    let (_send, mut gone) = client
        .open_stream(
            None,
            Open::Chat {
                folder_path: folder_path.clone(),
                session_id: session_id.clone(),
                attach_id: "gone".into(),
            },
        )
        .await?;
    // The attach is refused before it serves, so the refusal is the one shape every stream uses.
    match read_stream_frame::<ChatDown>(&mut gone).await? {
        Err(WireError::FolderMissing { path }) => assert_eq!(path, folder_path),
        frame => bail!("expected a FolderMissing refusal, got {frame:?}"),
    }
    let elsewhere = tempfile::tempdir()?;
    init_repo(elsewhere.path())?;
    let elsewhere_folder = elsewhere.path().to_string_lossy().into_owned();
    let local = client
        .call_as(
            None,
            &Request::ChatTransfer {
                source_host: None,
                folder_path: folder_path.clone(),
                session_id: session_id.clone(),
                target_host: None,
                target_folder: elsewhere_folder.clone(),
            },
            Reply::chat_transfer,
        )
        .await?;
    assert_eq!(local.folder_path, elsewhere_folder);
    assert_has_prompt(&client, &elsewhere_folder, &local.session_id).await?;
    // Continue marks the source Done; its folder is not needed for that.
    client
        .call(
            None,
            &Request::ChatDone {
                session_id: session_id.clone(),
            },
        )
        .await?;
    let list = client
        .call_as(None, &Request::ChatsList {}, Reply::chats_list)
        .await?;
    assert!(list
        .chats
        .iter()
        .any(|row| row.session_id == session_id && row.folder_path == folder_path && row.done));
    // Routed: the export stream on the other machine packs from a deleted folder too.
    fs::remove_dir_all(dest.path())?;
    let routed = client
        .call_as(
            None,
            &Request::ChatTransfer {
                source_host: Some(machine.id.clone()),
                folder_path: target_folder,
                session_id: copy.session_id.clone(),
                target_host: None,
                target_folder: elsewhere_folder.clone(),
            },
            Reply::chat_transfer,
        )
        .await?;
    assert_has_prompt(&client, &elsewhere_folder, &routed.session_id).await?;
    // Marks are routed by the envelope: they change the other machine's index, not this one's.
    // Pinned and Done are one mark, so each is checked before the next replaces it.
    let remote = Some(machine.id.as_str());
    let pin = Request::ChatSetPinned {
        session_id: copy.session_id.clone(),
        pinned: true,
    };
    client.call(remote, &pin).await?;
    assert!(chat_row(&target, &copy.session_id).await?.pinned);
    let seen = Request::ChatSeen {
        session_id: copy.session_id.clone(),
    };
    client.call(remote, &seen).await?;
    assert!(!chat_row(&target, &copy.session_id).await?.unseen);
    let done = Request::ChatDone {
        session_id: copy.session_id.clone(),
    };
    client.call(remote, &done).await?;
    assert!(chat_row(&target, &copy.session_id).await?.done);
    let local = client
        .call_as(None, &Request::ChatsList {}, Reply::chats_list)
        .await?;
    assert!(!local
        .chats
        .iter()
        .any(|row| row.session_id == copy.session_id));
    client.close();
    target.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    model.abort();
    Ok(())
}

async fn chat_row(client: &RemoteClient, session_id: &str) -> Result<ChatRow> {
    let list = client
        .call_as(None, &Request::ChatsList {}, Reply::chats_list)
        .await?;
    list.chats
        .into_iter()
        .find(|row| row.session_id == session_id)
        .ok_or_else(|| anyhow::anyhow!("chat {session_id} is not listed"))
}

async fn assert_has_prompt(
    client: &RemoteClient,
    folder_path: &str,
    session_id: &str,
) -> Result<()> {
    let (_send, mut chat) = client
        .open_stream(
            None,
            Open::Chat {
                folder_path: folder_path.into(),
                session_id: session_id.into(),
                attach_id: format!("check-{session_id}"),
            },
        )
        .await?;
    let ChatDown::Event { event } = read_frame(&mut chat).await? else {
        bail!("copy closed")
    };
    let ChatEvent::Snapshot { state } = *event else {
        bail!("missing snapshot")
    };
    assert!(state.entries.iter().any(|entry| matches!(&entry.body, ChatEntryBody::User { parts, .. } if matches!(parts.as_slice(), [ChatPart::Text { text }] if text == "hello"))));
    Ok(())
}
