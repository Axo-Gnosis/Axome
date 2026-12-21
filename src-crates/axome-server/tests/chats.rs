use crate::support::{
    chat_worktree::{add_linked_worktree, seed_chat, SESSION_ID},
    init_repo, next_host_event,
    test_support::isolated,
    Daemon,
};
use anyhow::{bail, Context, Result};
use axome_client::{
    transport::RecvStream,
    wire::{read_frame, read_stream_frame},
    Client, ClientError,
};
use axome_protocol::{
    chat::{ChatBlock, ChatBlocked, ChatEntryBody, ChatEvent, ChatPart, ChatThinking},
    git::{GitWorktreeOp, GitWorktreeResult},
    rpc::{ChatDown, HostEventWire, Open, Request, WireError},
    session::ChatRow,
};
use std::{fs, time::Duration};

#[tokio::test(flavor = "multi_thread")]
async fn inbox_actions_do_not_claim_an_unopened_worktree() -> Result<()> {
    if isolated("chats::inbox_actions_do_not_claim_an_unopened_worktree").is_none() {
        return Ok(());
    }
    tokio::time::timeout(Duration::from_secs(30), inbox_actions()).await?
}

async fn inbox_actions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let main = root.path().join("main");
    let linked = root.path().join("linked");
    let nested = linked.join("nested");
    let alias = root.path().join("alias");
    init_repo(&main)?;
    add_linked_worktree(&main, &linked)?;
    fs::create_dir(&nested)?;
    std::os::unix::fs::symlink(&nested, &alias)?;
    let daemon = Daemon::start(None).await?;
    seed_chat(daemon.config.path(), daemon.data.path(), &nested)?;
    let daemon = daemon.restart().await?;
    let inbox = daemon.local_client().await?;
    let remover = daemon.local_client().await?;
    let main = main.to_string_lossy().into_owned();
    let folder = alias.to_string_lossy().into_owned();
    inbox.folder_claim(main.clone()).await?;
    let mut changes = crate::support::open_events(&inbox).await?;
    while !inbox.chats_folder_ready(folder.clone()).await? {
        while !matches!(
            next_host_event(&mut changes).await?,
            HostEventWire::ChatsChanged(())
        ) {}
    }
    inbox.chat_done(SESSION_ID.into()).await?;
    for result in [
        inbox
            .chat_resume("relative".into(), SESSION_ID.into())
            .await,
        inbox.chat_close("relative".into(), SESSION_ID.into()).await,
    ] {
        assert!(matches!(
            result,
            Err(ClientError::Wire(WireError::InvalidArgument { .. }))
        ));
    }
    assert!(chat_row(&inbox, SESSION_ID).await?.done);
    inbox.chat_resume(folder.clone(), SESSION_ID.into()).await?;
    assert!(!chat_row(&inbox, SESSION_ID).await?.done);
    inbox.chat_close(folder.clone(), SESSION_ID.into()).await?;
    let remove = GitWorktreeOp::Remove {
        worktree_path: linked.to_string_lossy().into_owned(),
        force: false,
    };
    // A real claim still blocks removal, and Stop must not release it.
    let owner = daemon.local_client().await?;
    owner.folder_claim(folder.clone()).await?;
    owner.chat_close(folder.clone(), SESSION_ID.into()).await?;
    assert!(matches!(
        remover.git_worktree(main.clone(), remove.clone()).await,
        Err(ClientError::Wire(WireError::InvalidArgument { message })) if message.contains("window/client")
    ));
    owner.folder_release(folder.clone()).await?;
    assert!(matches!(
        remover.git_worktree(main, remove).await?,
        GitWorktreeResult::Removed
    ));
    assert!(!linked.exists());
    inbox.chat_close(folder.clone(), SESSION_ID.into()).await?;
    assert!(matches!(
        inbox.chat_resume(folder, SESSION_ID.into()).await,
        Err(ClientError::Wire(WireError::FolderMissing { .. }))
    ));
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn move_carries_a_chat_between_machines() -> Result<()> {
    if isolated("chats::move_carries_a_chat_between_machines").is_none() {
        return Ok(());
    }
    tokio::time::timeout(Duration::from_secs(30), transfer()).await?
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
    let client = a.local_client().await?;
    let target = b.local_client().await?;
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
        .chat_create(
            folder_path.clone(),
            "test/m".into(),
            ChatThinking::Off,
            Default::default(),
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
    prompt_and_wait(&client, &mut chat, &folder_path, &session_id, "hello").await?;
    let mut changes = crate::support::open_events(&target).await?;
    client.chat_set_pinned(session_id.clone(), true).await?;
    let copy = client
        .chat_move(
            None,
            folder_path.clone(),
            session_id.clone(),
            Some(machine.id.clone()),
            target_folder.clone(),
        )
        .await?;
    assert_ne!(copy.session_id, session_id);
    assert_eq!(copy.folder_path, target_folder);
    // The original is Done, and its pin went with the copy.
    assert_eq!(copy.source_open, None);
    let original = chat_row(&client, &session_id).await?;
    assert!(original.done && !original.pinned);
    loop {
        let list = target.chats_list().await?;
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
    // The model is told about the move; the transcript does not show it.
    assert!(!state
        .entries
        .iter()
        .any(|entry| matches!(&entry.body, ChatEntryBody::Notice { .. })));
    assert!(state.entries.iter().any(|entry| matches!(&entry.body, ChatEntryBody::Assistant { blocks, .. } if matches!(blocks.as_slice(), [ChatBlock::Text { text }] if text == "hello back"))), "{:?}", state.entries);
    // Imported history isn't unread. Complete a new run on the target to exercise routed Seen.
    assert!(chat_row(&target, &copy.session_id)
        .await?
        .unseen_run_id
        .is_none());
    prompt_and_wait(
        &target,
        &mut chat,
        &target_folder,
        &copy.session_id,
        "again",
    )
    .await?;
    // Marks are routed by the envelope: they change the other machine's index, not this one's.
    // The copy arrived pinned; pinning it again changes nothing.
    let remote = Some(machine.id.as_str());
    let pin = Request::ChatSetPinned {
        session_id: copy.session_id.clone(),
        pinned: true,
    };
    client.call(remote, &pin).await?;
    let row = chat_row(&target, &copy.session_id).await?;
    assert!(row.pinned);
    let run_id = row.unseen_run_id.context("the new run is unread")?;
    let seen = |run_id: &str| Request::ChatSeen {
        session_id: copy.session_id.clone(),
        run_id: run_id.into(),
    };
    client.call(remote, &seen("older-run")).await?;
    let unread = chat_row(&target, &copy.session_id).await?.unseen_run_id;
    assert_eq!(unread.as_deref(), Some(run_id.as_str()));
    client.call(remote, &seen(&run_id)).await?;
    let row = chat_row(&target, &copy.session_id).await?;
    assert!(row.pinned && row.unseen_run_id.is_none());
    // Reverse direction exercises the export stream and local import.
    let back = client
        .chat_move(
            Some(machine.id.clone()),
            target_folder.clone(),
            copy.session_id.clone(),
            None,
            folder_path.clone(),
        )
        .await?;
    assert_eq!(back.folder_path, folder_path);
    assert_ne!(back.session_id, session_id);
    // The move marked the chat Done on the other machine and carried its pin back here.
    assert!(chat_row(&target, &copy.session_id).await?.done);
    let mut arrived = chat_row(&client, &back.session_id).await;
    while arrived.is_err() {
        tokio::time::sleep(Duration::from_millis(50)).await;
        arrived = chat_row(&client, &back.session_id).await;
    }
    assert!(arrived?.pinned);
    let listed = client.chats_list().await?;
    assert!(!listed
        .chats
        .iter()
        .any(|row| row.session_id == copy.session_id));
    // Both ends on one other machine: the hub forwards the transfer, and the copy stays there.
    let beside = tempfile::tempdir()?;
    init_repo(beside.path())?;
    let beside_folder = beside.path().to_string_lossy().into_owned();
    let same = client
        .chat_move(
            Some(machine.id.clone()),
            target_folder.clone(),
            copy.session_id.clone(),
            Some(machine.id.clone()),
            beside_folder.clone(),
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
            .chat_move(
                source_host,
                source_folder.into(),
                session_id.clone(),
                target_host,
                target_folder.into(),
            )
            .await;
        match refused {
            Err(ClientError::Wire(WireError::InvalidArgument { message })) => {
                assert_eq!(message, "remote folder_path must be absolute: relative")
            }
            other => bail!("expected the other machine's refusal, got {other:?}"),
        }
    }

    // A chat whose folder was deleted opens read-only and can be moved elsewhere.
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
    match read_stream_frame::<ChatDown>(&mut gone).await? {
        Ok(ChatDown::Event { event }) => {
            let ChatEvent::Snapshot { state } = *event else {
                bail!("expected a snapshot first");
            };
            assert!(state.read_only);
            assert_eq!(
                state.blocked,
                Some(ChatBlocked::FolderMissing {
                    path: folder_path.clone()
                })
            );
        }
        frame => bail!("expected a read-only snapshot, got {frame:?}"),
    }
    let elsewhere = tempfile::tempdir()?;
    init_repo(elsewhere.path())?;
    let elsewhere_folder = elsewhere.path().to_string_lossy().into_owned();
    let local = client
        .chat_move(
            None,
            folder_path.clone(),
            session_id.clone(),
            None,
            elsewhere_folder.clone(),
        )
        .await?;
    assert_eq!(local.folder_path, elsewhere_folder);
    assert_has_prompt(&client, &elsewhere_folder, &local.session_id).await?;
    // The move marks the source Done; its folder is not needed for that.
    assert_eq!(local.source_open, None);
    let list = client.chats_list().await?;
    assert!(list
        .chats
        .iter()
        .any(|row| row.session_id == session_id && row.folder_path == folder_path && row.done));
    // Routed: the export stream on the other machine packs from a deleted folder too.
    fs::remove_dir_all(dest.path())?;
    let routed = client
        .chat_move(
            Some(machine.id.clone()),
            target_folder,
            copy.session_id.clone(),
            None,
            elsewhere_folder.clone(),
        )
        .await?;
    assert_has_prompt(&client, &elsewhere_folder, &routed.session_id).await?;
    client.close();
    target.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    model.abort();
    Ok(())
}

async fn prompt_and_wait(
    client: &Client,
    chat: &mut RecvStream,
    folder_path: &str,
    session_id: &str,
    text: &str,
) -> Result<()> {
    client
        .chat_prompt(
            folder_path.into(),
            session_id.into(),
            format!("prompt-{session_id}"),
            vec![ChatPart::Text { text: text.into() }],
        )
        .await?;
    let mut replied = false;
    loop {
        match read_frame::<ChatDown>(chat).await? {
            ChatDown::Closed { error } => bail!("{error:?}"),
            ChatDown::Event { event } => match *event {
                ChatEvent::Entry { entry }
                    if matches!(entry.body, ChatEntryBody::Assistant { .. }) =>
                {
                    replied = true
                }
                ChatEvent::Live { live } if replied && !live.running => return Ok(()),
                ChatEvent::Error { message } => bail!("{message}"),
                _ => {}
            },
        }
    }
}

async fn chat_row(client: &Client, session_id: &str) -> Result<ChatRow> {
    let list = client.chats_list().await?;
    list.chats
        .into_iter()
        .find(|row| row.session_id == session_id)
        .ok_or_else(|| anyhow::anyhow!("chat {session_id} is not listed"))
}

async fn assert_has_prompt(client: &Client, folder_path: &str, session_id: &str) -> Result<()> {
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
