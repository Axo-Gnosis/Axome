use crate::support::{
    init_repo, next_host_event, once_task, wait_closed, Daemon, StalledTask, OUTPUT_TIMEOUT, WAIT,
};
use anyhow::{bail, Context, Result};
use axome_client::{
    transport::{RecvStream, SendStream},
    wire::{read_frame, read_tagged_frame, write_frame, write_raw_frame, Frame},
    Client, ClientError,
};
use axome_protocol::{
    pty::{CompletedTerminalItem, PtyEvent, PtyKind, TerminalAction},
    rpc::{HostEventWire, Open, PtyCursor, PtyDown, Request, Response, RunStatus, WireError},
};
use std::{fs, path::Path, time::Duration};
use tokio::time::{sleep, timeout};

async fn wait_for_created_file(
    recv: &mut RecvStream,
    folder_path: &str,
    path: &Path,
) -> Result<()> {
    timeout(WAIT, async {
        loop {
            if let HostEventWire::FilesChanged(event) = next_host_event(recv).await? {
                if event.folder_path == folder_path
                    && event.dirs.iter().any(String::is_empty)
                    && path.is_file()
                {
                    return Ok::<(), anyhow::Error>(());
                }
            }
        }
    })
    .await
    .with_context(|| format!("file was not created: {}", path.display()))??;
    Ok(())
}

async fn start_terminal(client: &Client, run_id: &str, folder_path: &str) -> Result<()> {
    Ok(client
        .shell_start(run_id.to_owned(), folder_path.to_owned(), None, 80, 24)
        .await?)
}

async fn start_task(client: &Client, run_id: &str, folder_path: &str) -> Result<(), ClientError> {
    client
        .tasks_start(
            run_id.to_owned(),
            folder_path.to_owned(),
            "once".to_owned(),
            None,
            80,
            24,
        )
        .await
}

async fn attach_task(client: &Client, run_id: &str, folder_path: &str) -> Result<(), ClientError> {
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: folder_path.to_owned(),
                terminal: PtyKind::Task {
                    task_id: "once".into(),
                },
                cursor: PtyCursor::default(),
            },
        )
        .await?;
    loop {
        match read_tagged_frame::<PtyDown>(&mut recv).await? {
            Frame::Json(PtyDown::Event {
                event: PtyEvent::Synced { .. },
                ..
            }) => return Ok(()),
            Frame::Json(PtyDown::Closed { error }) => return Err(ClientError::Wire(error)),
            _ => {}
        }
    }
}

#[derive(Debug)]
enum ObservedPty {
    Output(Vec<u8>),
    Gap(u64),
    Event(PtyEvent),
}

async fn next_pty(recv: &mut RecvStream, cursor: &mut PtyCursor) -> Result<ObservedPty> {
    match read_tagged_frame::<PtyDown>(recv).await? {
        Frame::Raw(body) => {
            if body.len() < 8 {
                bail!("PTY output frame omitted its offset");
            }
            let start_offset = u64::from_be_bytes(body[..8].try_into().unwrap());
            assert_eq!(
                start_offset, cursor.output_offset,
                "PTY output offsets must be contiguous"
            );
            let bytes = body[8..].to_vec();
            cursor.output_offset += bytes.len() as u64;
            Ok(ObservedPty::Output(bytes))
        }
        Frame::Json(PtyDown::Reset {
            cursor: next,
            lost_bytes,
        }) => {
            assert!(next.incarnation.is_some());
            assert_eq!(next.event_sequence, 0);
            *cursor = next;
            Ok(ObservedPty::Gap(lost_bytes))
        }
        Frame::Json(PtyDown::Event { sequence, event }) => {
            assert!(sequence >= cursor.event_sequence);
            if !matches!(event, PtyEvent::Synced { .. }) {
                cursor.event_sequence = sequence;
            }
            Ok(ObservedPty::Event(event))
        }
        Frame::Json(PtyDown::Closed { error }) => bail!("PTY stream closed: {error:?}"),
    }
}

fn occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

async fn read_until_occurrences(
    recv: &mut RecvStream,
    cursor: &mut PtyCursor,
    needle: &[u8],
    count: usize,
) -> Result<Vec<u8>> {
    timeout(OUTPUT_TIMEOUT, async {
        let mut output = Vec::new();
        loop {
            match next_pty(recv, cursor).await? {
                ObservedPty::Output(bytes) => {
                    output.extend_from_slice(&bytes);
                    if occurrences(&output, needle) >= count {
                        return Ok::<Vec<u8>, anyhow::Error>(output);
                    }
                }
                ObservedPty::Gap(lost) if lost > 0 => bail!("unexpected {lost}-byte PTY gap"),
                ObservedPty::Gap(_) => {}
                ObservedPty::Event(PtyEvent::Error { message, .. }) => {
                    bail!("PTY error before marker: {message}")
                }
                ObservedPty::Event(_) => {}
            }
        }
    })
    .await
    .context("PTY marker timed out")?
}

async fn wait_synced(recv: &mut RecvStream, cursor: &mut PtyCursor) -> Result<()> {
    timeout(WAIT, async {
        loop {
            if matches!(
                next_pty(recv, cursor).await?,
                ObservedPty::Event(PtyEvent::Synced { .. })
            ) {
                return Ok(());
            }
        }
    })
    .await
    .context("PTY did not acknowledge replay")?
}

async fn open_shell(
    client: &Client,
    run_id: &str,
    folder_path: &str,
    mut cursor: PtyCursor,
) -> Result<(SendStream, RecvStream, PtyCursor)> {
    let (mut send, mut recv) = client
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: folder_path.to_owned(),
                terminal: PtyKind::Shell { preset: None },
                cursor,
            },
        )
        .await?;
    wait_synced(&mut recv, &mut cursor).await?;
    const MARKER: &[u8] = b"AXOME-ECHO-OFF-6a314f";
    write_raw_frame(
        &mut send,
        b"stty -echo; printf '%s%s\\n' 'AXOME-ECHO-' 'OFF-6a314f'\n",
    )
    .await?;
    read_until_occurrences(&mut recv, &mut cursor, MARKER, 1).await?;
    Ok((send, recv, cursor))
}

async fn wait_for_exit(
    recv: &mut RecvStream,
    cursor: &mut PtyCursor,
    run_id: &str,
) -> Result<Option<i32>> {
    timeout(WAIT, async {
        loop {
            match next_pty(recv, cursor).await? {
                ObservedPty::Event(PtyEvent::Exit {
                    run_id: exited_run,
                    code,
                }) if exited_run == run_id => return Ok::<Option<i32>, anyhow::Error>(code),
                ObservedPty::Gap(lost) if lost > 0 => {
                    bail!("unexpected {lost}-byte gap before PTY exit")
                }
                ObservedPty::Gap(_) => {}
                ObservedPty::Event(PtyEvent::Error { message, .. }) => {
                    bail!("PTY error before exit: {message}")
                }
                ObservedPty::Output(_) | ObservedPty::Event(_) => {}
            }
        }
    })
    .await
    .context("PTY exit event timed out")?
}

// Exit can reach the live stream before archive publication.
async fn wait_for_archive(client: &Client) -> Result<CompletedTerminalItem> {
    timeout(WAIT, async {
        loop {
            let mut items = client.list_completed_terminals().await?;
            if let Some(item) = items.pop() {
                assert!(items.is_empty());
                return Ok(item);
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("finished run was never listed")?
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_start_status_and_stop_are_idempotent() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    fs::write(
        repo.path().join(".axome/settings.jsonc"),
        serde_json::json!({
            "shell": {
                "binaryPathOverride": "sh",
                "extraArgs": ["-c", "printf x >> shell-starts; exec sh"]
            }
        })
        .to_string(),
    )?;
    let client = fixture.paired_client().await?;
    let folder_path = repo.path().to_string_lossy().into_owned();
    let run_id = "loopback-idempotent-session";

    assert_eq!(
        client.run_status("unknown-loopback-run".to_owned()).await?,
        RunStatus {
            live: false,
            exited: None,
        }
    );
    start_terminal(&client, run_id, &folder_path).await?;
    let (mut original_send, mut original_recv, mut original_cursor) =
        open_shell(&client, run_id, &folder_path, PtyCursor::default()).await?;
    assert_eq!(
        client.run_status(run_id.to_owned()).await?,
        RunStatus {
            live: true,
            exited: None,
        }
    );
    start_terminal(&client, run_id, &folder_path).await?;
    write_raw_frame(&mut original_send, b"printf '%s\\n' 'REUSED-SHELL-9b21'\n").await?;
    read_until_occurrences(
        &mut original_recv,
        &mut original_cursor,
        b"REUSED-SHELL-9b21",
        1,
    )
    .await?;
    assert_eq!(fs::read(repo.path().join("shell-starts"))?, b"x");

    let concurrent_id = "loopback-concurrent-session";
    let (first, second) = tokio::join!(
        start_terminal(&client, concurrent_id, &folder_path),
        start_terminal(&client, concurrent_id, &folder_path),
    );
    first?;
    second?;
    assert!(client.run_status(concurrent_id.to_owned()).await?.live);
    let (_concurrent_send, _concurrent_recv, _) =
        open_shell(&client, concurrent_id, &folder_path, PtyCursor::default()).await?;
    assert_eq!(
        fs::read(repo.path().join("shell-starts"))?,
        b"xx",
        "only one concurrent start can spawn"
    );
    client
        .terminal_action(
            folder_path.clone(),
            concurrent_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;

    let other = tempfile::tempdir()?;
    let conflicting = client
        .shell_start(
            run_id.to_owned(),
            other.path().to_string_lossy().into_owned(),
            None,
            80,
            24,
        )
        .await;
    assert!(matches!(
        conflicting,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));

    let wrong_kind = client
        .tasks_start(
            run_id.to_owned(),
            folder_path.clone(),
            "unconfigured-task".to_owned(),
            None,
            80,
            24,
        )
        .await;
    assert!(matches!(
        wrong_kind,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert!(client.run_status(run_id.to_owned()).await?.live);
    let (mut send, mut recv, mut cursor) =
        open_shell(&client, run_id, &folder_path, PtyCursor::default()).await?;
    write_raw_frame(&mut send, b"exit 7\n").await?;
    assert_eq!(
        wait_for_exit(&mut recv, &mut cursor, run_id).await?,
        Some(7)
    );
    assert_eq!(
        client.run_status(run_id.to_owned()).await?,
        RunStatus {
            live: false,
            exited: Some(Some(7)),
        }
    );

    client
        .terminal_action(
            folder_path.clone(),
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    client
        .terminal_action(
            folder_path.clone(),
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    assert_eq!(
        client.run_status(run_id.to_owned()).await?,
        RunStatus {
            live: false,
            exited: None,
        }
    );

    // A canceled lease cannot operate on a new incarnation with the same ID.
    start_terminal(&client, run_id, &folder_path).await?;
    let (mut fresh_send, mut fresh_recv, mut fresh_cursor) =
        open_shell(&client, run_id, &folder_path, PtyCursor::default()).await?;
    let _ = write_raw_frame(&mut send, b"touch stale-incarnation-command\n").await;
    write_raw_frame(
        &mut fresh_send,
        b"printf '%s\\n' 'FRESH-INCARNATION-2e51'\n",
    )
    .await?;
    read_until_occurrences(
        &mut fresh_recv,
        &mut fresh_cursor,
        b"FRESH-INCARNATION-2e51",
        1,
    )
    .await?;
    assert!(!repo.path().join("stale-incarnation-command").exists());
    client
        .terminal_action(
            folder_path.clone(),
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;

    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn restored_task_never_executes_unknown_run_and_reuses_existing_one() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder = repo.path().to_string_lossy().into_owned();
    fs::write(
        repo.path().join(".axome/tasks.jsonc"),
        once_task("printf x >> task-counter; sleep 30"),
    )?;
    let client = fixture.paired_client().await?;
    let run_id = "loopback-restored-task";
    let counter = repo.path().join("task-counter");

    assert!(matches!(
        attach_task(&client, run_id, &folder).await,
        Err(ClientError::Wire(WireError::NotFound { .. }))
    ));
    assert!(
        !counter.exists(),
        "missing restored run must not execute task"
    );
    assert!(!client.run_status(run_id.to_owned()).await?.live);

    start_task(&client, run_id, &folder).await?;
    timeout(WAIT, async {
        loop {
            if fs::read(&counter).is_ok_and(|bytes| bytes == b"x") {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("fresh task did not execute")?;
    attach_task(&client, run_id, &folder).await?;
    assert!(client.run_status(run_id.to_owned()).await?.live);
    assert_eq!(fs::read(&counter)?, b"x", "restoration restarted task");

    client
        .terminal_action(
            folder.clone(),
            run_id.into(),
            PtyKind::Task {
                task_id: "once".into(),
            },
            TerminalAction::Close,
        )
        .await?;
    assert!(matches!(
        attach_task(&client, run_id, &folder).await,
        Err(ClientError::Wire(WireError::NotFound { .. }))
    ));
    assert_eq!(
        fs::read(&counter)?,
        b"x",
        "stopped task restarted on restore"
    );
    start_task(&client, run_id, &folder).await?;
    timeout(WAIT, async {
        loop {
            if fs::read(&counter).is_ok_and(|bytes| bytes == b"xx") {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("explicit restart did not execute task")?;
    client
        .terminal_action(
            folder.clone(),
            run_id.into(),
            PtyKind::Task {
                task_id: "once".into(),
            },
            TerminalAction::Close,
        )
        .await?;
    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_start_does_not_block_unrelated_rpc_or_pty_input() -> Result<()> {
    const MARKER: &[u8] = b"INDEPENDENT-PTY-4b29";
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let first = fixture.paired_client().await?;
    let other = fixture.client().await?;
    let folder = repo.path().to_string_lossy().into_owned();
    let run_id = "loopback-blocked-task-start";
    let (mut stalled, reached) = StalledTask::new(
        repo.path().join(".axome/tasks.jsonc"),
        "printf x >> task-counter; sleep 30",
    )?;
    let first_folder = folder.clone();
    let pending = tokio::spawn(async move { start_task(&first, run_id, &first_folder).await });
    timeout(WAIT, reached)
        .await
        .context("task start never opened the FIFO")??;

    // Host start A is blocked reading its task definition. B must start,
    // stream bidirectional shell data, and stop before A's FIFO is released.
    let b = "loopback-independent-pty";
    timeout(WAIT, start_terminal(&other, b, &folder))
        .await
        .context("unrelated start waited on blocked run")??;
    let (mut send, mut recv, mut cursor) =
        open_shell(&other, b, &folder, PtyCursor::default()).await?;
    write_frame(
        &mut send,
        &axome_protocol::rpc::PtyUp::Resize { cols: 81, rows: 25 },
    )
    .await?;
    write_raw_frame(&mut send, b"printf '%s%s\\n' 'INDEPENDENT-PTY-' '4b29'\n").await?;
    read_until_occurrences(&mut recv, &mut cursor, MARKER, 1).await?;
    timeout(
        WAIT,
        other.terminal_action(
            folder.clone(),
            b.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        ),
    )
    .await
    .context("unrelated stop waited on blocked run")??;
    assert!(!repo.path().join("task-counter").exists());

    // Same-ID fresh requests must not spawn twice once A is released.
    let repeated = fixture.client().await?;
    let repeated_folder = folder.clone();
    let second = tokio::spawn(async move { start_task(&repeated, run_id, &repeated_folder).await });

    stalled.unblock()?;
    pending.await??;
    second.await??;
    let counter = repo.path().join("task-counter");
    timeout(WAIT, async {
        loop {
            if fs::read(&counter).is_ok_and(|bytes| bytes == b"x") {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("stalled task failed to execute once")?;
    attach_task(&other, run_id, &folder).await?;
    assert_eq!(
        fs::read(counter)?,
        b"x",
        "reattachment executed the task again"
    );
    other
        .terminal_action(
            folder.clone(),
            run_id.into(),
            PtyKind::Task {
                task_id: "once".into(),
            },
            TerminalAction::Close,
        )
        .await?;
    other.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_during_stalled_start_invalidates_the_published_run() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let starter = fixture.paired_client().await?;
    let stopper = fixture.client().await?;
    let folder = repo.path().to_string_lossy().into_owned();
    let run_id = "loopback-stalled-stop";
    let (mut stalled, reached) = StalledTask::new(
        repo.path().join(".axome/tasks.jsonc"),
        "printf x >> task-counter; sleep 30",
    )?;
    let started_folder = folder.clone();
    let pending = tokio::spawn(async move { start_task(&starter, run_id, &started_folder).await });
    timeout(WAIT, reached)
        .await
        .context("start did not enter task read")??;

    // Send Stop while startup is stalled. The gate unit test establishes
    // queued ordering; QUIC only proves the external post-stop outcome here.
    let (mut stop_send, mut stop_recv) = stopper
        .open_stream(
            None,
            Open::Rpc(Request::TerminalAction {
                terminal: PtyKind::Task {
                    task_id: "once".into(),
                },
                action: TerminalAction::Close,
                run_id: run_id.to_owned(),
                folder_path: folder.clone(),
            }),
        )
        .await?;
    stop_send.finish()?;
    let b = "loopback-stop-barrier";
    timeout(WAIT, start_terminal(&stopper, b, &folder))
        .await
        .context("unrelated start blocked behind pending stop")??;
    stopper
        .terminal_action(
            folder.clone(),
            b.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    stalled.unblock()?;
    pending.await??;
    timeout(WAIT, read_frame::<Response>(&mut stop_recv))
        .await
        .context("stop remained blocked after startup")??
        .and_then(|reply| reply.terminal_action())
        .map_err(ClientError::Wire)?;
    assert!(
        !stopper.run_status(run_id.to_owned()).await?.live,
        "stop left a live process"
    );
    assert!(matches!(
        attach_task(&stopper, run_id, &folder).await,
        Err(ClientError::Wire(WireError::NotFound { .. }))
    ));
    stopper.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_stream_replays_from_cursor_without_killing_run() -> Result<()> {
    const PREFIX: &[u8] = b"history:\xe2";
    const SUFFIX: &[u8] = b"\x82\xac";
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    fs::write(
        repo.path().join(".axome/settings.jsonc"),
        serde_json::json!({"shell": {
            "binaryPathOverride": "/bin/sh",
            "extraArgs": ["-c", r"stty -echo; printf 'history:\342'; read -r line; printf '\202\254'; read -r line"]
        }}).to_string(),
    )?;
    let client = fixture.paired_client().await?;
    let run_id = "loopback-cursor-replay";
    let folder = repo.path().to_string_lossy().into_owned();
    start_terminal(&client, run_id, &folder).await?;
    let open = |cursor| {
        client.open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: folder.clone(),
                terminal: PtyKind::Shell { preset: None },
                cursor,
            },
        )
    };

    let mut cursor = PtyCursor::default();
    let (send, mut recv) = open(cursor).await?;
    assert_eq!(
        read_until_occurrences(&mut recv, &mut cursor, PREFIX, 1).await?,
        PREFIX
    );
    drop((send, recv));

    // The child is waiting on input, so the first frame must be Synced: zero
    // bytes, no reset, and no retained lifecycle events before it.
    let saved = cursor;
    let (send, mut recv) = open(saved).await?;
    assert!(matches!(
        timeout(WAIT, next_pty(&mut recv, &mut cursor)).await??,
        ObservedPty::Event(PtyEvent::Synced { exited: false, .. })
    ));
    assert_eq!(cursor, saved);
    drop((send, recv));

    // A fresh second view has its own history. Let it drive output while the
    // original view is detached, splitting one UTF-8 character across detach.
    let mut other_cursor = PtyCursor::default();
    let (mut other_send, mut other_recv) = open(other_cursor).await?;
    assert_eq!(
        read_until_occurrences(&mut other_recv, &mut other_cursor, PREFIX, 1).await?,
        PREFIX
    );
    write_raw_frame(&mut other_send, b"continue\n").await?;
    assert_eq!(
        read_until_occurrences(&mut other_recv, &mut other_cursor, SUFFIX, 1).await?,
        SUFFIX
    );
    assert!(client.run_status(run_id.to_owned()).await?.live);

    let (_send, mut recv) = open(saved).await?;
    assert_eq!(
        read_until_occurrences(&mut recv, &mut cursor, SUFFIX, 1).await?,
        SUFFIX
    );
    assert_eq!(cursor, other_cursor);
    assert_eq!(
        cursor.output_offset - saved.output_offset,
        SUFFIX.len() as u64
    );
    assert!(matches!(
        timeout(WAIT, next_pty(&mut recv, &mut cursor)).await??,
        ObservedPty::Event(PtyEvent::Synced { exited: false, .. })
    ));

    client
        .terminal_action(
            folder,
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn completed_run_replays_from_disk_after_daemon_restart() -> Result<()> {
    const TAIL: &[u8] = b"TRANSCRIPT-TAIL-4be71c";
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let run_id = "loopback-completed-transcript";
    let folder = repo.path().to_string_lossy().into_owned();
    start_terminal(&client, run_id, &folder).await?;
    let (mut send, mut recv, mut cursor) =
        open_shell(&client, run_id, &folder, PtyCursor::default()).await?;
    write_raw_frame(
        &mut send,
        b"printf '%s%s\\n' 'TRANSCRIPT-TAIL-' '4be71c'; exit 7\n",
    )
    .await?;
    read_until_occurrences(&mut recv, &mut cursor, TAIL, 1).await?;
    assert_eq!(
        wait_for_exit(&mut recv, &mut cursor, run_id).await?,
        Some(7)
    );
    let finished_cursor = cursor;
    drop(send);
    drop(recv);

    wait_for_archive(&client).await?;
    fs::remove_dir_all(repo.path())?;
    let fixture = fixture.restart().await?;
    let client = fixture.client().await?;
    let status = client.run_status(run_id.to_owned()).await?;
    assert!(!status.live);
    assert_eq!(
        status.exited,
        Some(Some(7)),
        "a restarted daemon must still know how the run ended"
    );

    let close = |preset| {
        client.terminal_action(
            folder.clone(),
            run_id.into(),
            PtyKind::Shell { preset },
            TerminalAction::Close,
        )
    };
    assert!(matches!(
        close(Some("other".into())).await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert!(matches!(
        attach_task(&client, run_id, &folder).await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    let open = |cursor| {
        client.open_stream(
            None,
            Open::Pty {
                run_id: run_id.into(),
                folder_path: folder.clone(),
                terminal: PtyKind::Shell { preset: None },
                cursor,
            },
        )
    };
    let (_send, mut resumed) = open(finished_cursor).await?;
    let mut cursor = finished_cursor;
    assert!(matches!(
        timeout(WAIT, next_pty(&mut resumed, &mut cursor)).await??,
        ObservedPty::Event(PtyEvent::Synced { exited: true, .. })
    ));
    assert_eq!(cursor, finished_cursor);

    let mut cursor = PtyCursor::default();
    let (_send, mut recv) = open(cursor).await?;
    read_until_occurrences(&mut recv, &mut cursor, TAIL, 1).await?;
    assert_eq!(
        wait_for_exit(&mut recv, &mut cursor, run_id).await?,
        Some(7)
    );

    close(None).await?;
    close(None).await?;
    assert!(client.list_completed_terminals().await?.is_empty());
    assert!(!repo.path().exists());
    let (_send, mut recv) = open(PtyCursor::default()).await?;
    assert!(
        matches!(
            read_tagged_frame::<PtyDown>(&mut recv).await?,
            Frame::Json(PtyDown::Closed { .. })
        ),
        "stopping a finished run must drop its transcript"
    );

    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_stream_reopen_fans_out_to_both_streams() -> Result<()> {
    const LIVE_BOTH: &[u8] = b"FANOUT-BOTH-d17b39";
    const LIVE_SECOND_ONLY: &[u8] = b"FANOUT-SECOND-9a4c12";
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let run_id = "loopback-stream-fanout";
    start_terminal(&client, run_id, &repo.path().to_string_lossy()).await?;

    let (mut first_send, mut first_recv, mut cursor_a) = open_shell(
        &client,
        run_id,
        &repo.path().to_string_lossy(),
        PtyCursor::default(),
    )
    .await?;
    let mut cursor_b = cursor_a;
    let (mut second_send, mut second_recv) = client
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
                terminal: PtyKind::Shell { preset: None },
                cursor: cursor_b,
            },
        )
        .await?;
    wait_synced(&mut second_recv, &mut cursor_b).await?;

    write_raw_frame(
        &mut second_send,
        b"printf '%s%s\\n' 'FANOUT-BOTH-' 'd17b39'\n",
    )
    .await?;
    read_until_occurrences(&mut first_recv, &mut cursor_a, LIVE_BOTH, 1).await?;
    read_until_occurrences(&mut second_recv, &mut cursor_b, LIVE_BOTH, 1).await?;

    // Closing the first stream leaves the second stream receiving live output.
    let _ = first_send.finish();
    drop(first_send);
    drop(first_recv);

    write_raw_frame(
        &mut second_send,
        b"printf '%s%s\\n' 'FANOUT-SECOND-' '9a4c12'\n",
    )
    .await?;
    read_until_occurrences(&mut second_recv, &mut cursor_b, LIVE_SECOND_ONLY, 1).await?;
    assert!(client.run_status(run_id.to_owned()).await?.live);

    client
        .terminal_action(
            repo.path().to_string_lossy().into_owned(),
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_stream_resumes_after_folder_release_and_quic_disconnect() -> Result<()> {
    const BEFORE: &[u8] = b"PID-BEFORE-";
    const DETACHED: &[u8] = b"OUTPUT-WHILE-DETACHED-0b7e26";
    const AFTER: &[u8] = b"AFTER-RECONNECT-7df621";
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let run_id = "loopback-reconnect";
    let folder_path = repo.path().to_string_lossy().into_owned();
    start_terminal(&client, run_id, &folder_path).await?;

    let (mut send, mut recv, mut cursor) =
        open_shell(&client, run_id, &folder_path, PtyCursor::default()).await?;
    write_raw_frame(
        &mut send,
        b"printf 'PID-BEFORE-%s-END\\n' \"$$\"; \
          while [ ! -f reconnect-trigger ]; do sleep 0.02; done; \
          printf 'OUTPUT-WHILE-DETACHED-0b7e26\\n'; touch reconnect-produced\n",
    )
    .await?;
    let recorded = read_until_occurrences(&mut recv, &mut cursor, b"-END", 1).await?;
    let pid: u32 = String::from_utf8_lossy(&recorded)
        .split_once("PID-BEFORE-")
        .context("shell PID marker absent")?
        .1
        .split_once("-END")
        .context("shell PID terminator absent")?
        .0
        .parse()?;

    client.folder_release(folder_path.clone()).await?;
    client.close();
    wait_closed(&client).await;
    drop(send);
    drop(recv);
    fs::write(repo.path().join("reconnect-trigger"), "continue\n")?;
    let produced = repo.path().join("reconnect-produced");
    timeout(WAIT, async {
        while !produced.is_file() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("shell did not produce output after folder release and disconnect")?;

    let reconnected = fixture.client().await?;
    assert!(reconnected.run_status(run_id.to_owned()).await?.live);
    let (mut send, mut recv) = reconnected
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: folder_path.clone(),
                terminal: PtyKind::Shell { preset: None },
                cursor,
            },
        )
        .await?;
    let mut output = read_until_occurrences(&mut recv, &mut cursor, DETACHED, 1).await?;
    write_raw_frame(
        &mut send,
        b"printf 'PID-AFTER-%s;AFTER-RECONNECT-7df621\\n' \"$$\"\n",
    )
    .await?;
    output.extend(read_until_occurrences(&mut recv, &mut cursor, AFTER, 1).await?);
    assert!(
        String::from_utf8_lossy(&output)
            .contains(&format!("PID-AFTER-{pid};AFTER-RECONNECT-7df621")),
        "reconnected shell has a different PID"
    );
    assert_eq!(
        occurrences(&output, BEFORE),
        0,
        "saved cursor replayed consumed PID marker"
    );
    reconnected
        .terminal_action(
            folder_path,
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_client_recovers_twenty_mebibytes_with_contiguous_offsets() -> Result<()> {
    const OUTPUT_BYTES: u64 = 20 * 1024 * 1024;
    const DONE: &[u8] = b"SLOW-DONE-7f3c9a";
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let run_id = "loopback-slow-reader";
    let folder_path = repo.path().to_string_lossy().into_owned();
    let mut events_recv = crate::support::open_events(&client).await?;
    client
        .files_watch_dirs(folder_path.to_owned(), vec![String::new()])
        .await?;
    start_terminal(&client, run_id, &folder_path).await?;

    let (mut send, mut recv, mut cursor) =
        open_shell(&client, run_id, &folder_path, PtyCursor::default()).await?;
    let output_start = cursor.output_offset;
    write_raw_frame(
        &mut send,
        b"yes x | tr -d '\\n' | head -c 20971520; touch slow-produced; printf '%s%s\\n' 'SLOW-DONE-' '7f3c9a'\n",
    )
    .await?;

    wait_for_created_file(
        &mut events_recv,
        &folder_path,
        &repo.path().join("slow-produced"),
    )
    .await?;
    timeout(Duration::from_secs(30), async {
        let mut gaps = 0usize;
        let mut lost = 0u64;
        let mut received = 0u64;
        let mut matched = 0usize;
        loop {
            match next_pty(&mut recv, &mut cursor).await? {
                ObservedPty::Output(bytes) => {
                    received += bytes.len() as u64;
                    for byte in bytes {
                        matched = if byte == DONE[matched] {
                            matched + 1
                        } else if byte == DONE[0] {
                            1
                        } else {
                            0
                        };
                        if matched == DONE.len() {
                            assert!(gaps <= 1, "slow-reader recovery emitted {gaps} gaps");
                            assert!(
                                received + lost >= OUTPUT_BYTES,
                                "output accounting omitted generated bytes: received={received}, lost={lost}, cursor={cursor:?}"
                            );
                            assert!(
                                cursor.output_offset - output_start >= OUTPUT_BYTES,
                                "cursor did not span generated output"
                            );
                            return Ok::<(), anyhow::Error>(());
                        }
                    }
                }
                ObservedPty::Gap(bytes) => {
                    gaps += 1;
                    lost += bytes;
                    matched = 0;
                    assert!(gaps <= 1, "slow-reader recovery emitted multiple gaps");
                }
                ObservedPty::Event(PtyEvent::Error { message, .. }) => {
                    bail!("PTY error during slow-reader recovery: {message}")
                }
                ObservedPty::Event(_) => {}
            }
        }
    })
    .await
    .context("slow reader did not self-heal")??;

    assert!(client.run_status(run_id.to_owned()).await?.live);
    client
        .terminal_action(
            folder_path.clone(),
            run_id.to_owned(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        )
        .await?;
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_task_is_shared_until_any_client_closes_it() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder = repo.path().to_string_lossy().into_owned();
    fs::write(
        repo.path().join(".axome/tasks.jsonc"),
        once_task("printf 'TAIL-%s\\n' marker; sleep 30"),
    )?;
    let a = fixture.paired_client().await?;
    let b = fixture.paired_client().await?;
    let run_id = "loopback-stopped-task";
    let task = PtyKind::Task {
        task_id: "once".into(),
    };
    let open = || Open::Pty {
        run_id: run_id.into(),
        folder_path: folder.clone(),
        terminal: task.clone(),
        cursor: PtyCursor::default(),
    };

    start_task(&a, run_id, &folder).await?;
    let (_send, mut live) = a.open_stream(None, open()).await?;
    let mut cursor = PtyCursor::default();
    read_until_occurrences(&mut live, &mut cursor, b"TAIL-marker", 1).await?;
    a.terminal_action(
        folder.clone(),
        run_id.into(),
        task.clone(),
        TerminalAction::Stop,
    )
    .await?;
    let code = wait_for_exit(&mut live, &mut cursor, run_id).await?;

    // Client B never attached; the finished run is listed once its archive lands.
    let listed = wait_for_archive(&b).await?;
    assert_eq!(listed.run_id, run_id);
    assert_eq!(listed.exit_code, code);
    assert!(listed.output_available);
    let moved = tempfile::tempdir()?;
    fs::rename(repo.path(), moved.path().join("renamed"))?;
    let hub = Daemon::start(None).await?;
    let remote = hub.local_client().await?;
    let id = remote
        .machine_pair(fixture.pair_link(false).await?, "runner".into(), false)
        .await?
        .id;
    let (_send, mut tail) = remote.open_stream(Some(&id), open()).await?;
    let mut tail_cursor = PtyCursor::default();
    read_until_occurrences(&mut tail, &mut tail_cursor, b"TAIL-marker", 1).await?;

    let mut events = crate::support::open_events(&a).await?;
    remote
        .call(
            Some(&id),
            &Request::TerminalAction {
                folder_path: folder.clone(),
                run_id: run_id.into(),
                terminal: task.clone(),
                action: TerminalAction::Close,
            },
        )
        .await?;
    timeout(WAIT, async {
        while !matches!(
            next_host_event(&mut events).await?,
            HostEventWire::ActiveWorkChanged(())
        ) {}
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert!(!repo.path().exists());
    assert!(a.list_completed_terminals().await?.is_empty());
    assert!(b.list_completed_terminals().await?.is_empty());
    hub.handle.shutdown().await;
    fixture.handle.shutdown().await;
    Ok(())
}
