use crate::support::{enable_fake_lsp, init_repo, wait_closed, Daemon, FAKE_LSP_SERVER_ID, WAIT};
use anyhow::{bail, Context, Result};
use axome_client::{
    transport::{RecvStream, SendStream},
    wire::{read_frame, write_frame},
    Client, ClientError,
};
use axome_protocol::{
    lsp::LspEvent,
    pty::{PtyKind, TerminalAction},
    rpc::{LspDown, LspUp, Open, WireError},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{sleep, timeout};

async fn open_fake_lsp(
    client: &Client,
    repo: &Path,
    session_id: &str,
) -> Result<(SendStream, RecvStream, u32)> {
    let (send, mut recv) = client
        .open_stream(
            None,
            Open::Lsp {
                session_id: session_id.to_owned(),
            },
        )
        .await?;
    // The daemon registers the session before it answers, so the start below
    // can never outrun its own event sink.
    match timeout(WAIT, read_frame::<LspDown>(&mut recv)).await?? {
        LspDown::Ready => {}
        other => bail!("expected a ready frame, got {other:?}"),
    }

    client
        .lsp_start(
            session_id.to_owned(),
            repo.to_string_lossy().into_owned(),
            FAKE_LSP_SERVER_ID.to_owned(),
            repo.to_string_lossy().into_owned(),
        )
        .await?;

    let pid = match next_lsp_event(&mut recv).await? {
        LspEvent::Started { pid, .. } => pid.context("started event carried no pid")?,
        other => bail!("expected a started event, got {other:?}"),
    };
    Ok((send, recv, pid))
}

async fn next_lsp_event(recv: &mut RecvStream) -> Result<LspEvent> {
    match timeout(WAIT, read_frame::<LspDown>(recv))
        .await
        .context("LSP stream went quiet")??
    {
        LspDown::Event { event } => Ok(event),
        LspDown::Ready => bail!("LSP stream announced itself twice"),
    }
}

/// Servers interleave chatter, so scan a bounded number of frames.
async fn wait_for_lsp_message(recv: &mut RecvStream, needle: &str) -> Result<()> {
    for _ in 0..16 {
        match next_lsp_event(recv).await? {
            LspEvent::Message { payload_json, .. } if payload_json.contains(needle) => {
                return Ok(())
            }
            LspEvent::Message { .. } | LspEvent::Trace { .. } | LspEvent::Started { .. } => {}
            other => bail!("LSP session ended before {needle}: {other:?}"),
        }
    }
    bail!("no LSP message contained {needle}")
}

/// The daemon reaps its LSP children, so a killed one loses its `/proc` entry.
async fn wait_process_exited(pid: u32) -> Result<()> {
    let path = PathBuf::from(format!("/proc/{pid}"));
    timeout(WAIT, async {
        while path.exists() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .with_context(|| format!("LSP process {pid} outlived its stream"))?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn lsp_stream_forwards_events_and_kills_on_close() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;

    enable_fake_lsp(repo.path())?;

    let (mut send, mut recv, pid) = open_fake_lsp(&client, repo.path(), "loopback-lsp").await?;
    // The server speaks first: daemon -> desktop forwarding works.
    wait_for_lsp_message(&mut recv, "fake-lsp-started").await?;

    write_frame(
        &mut send,
        &LspUp::Message {
            payload_json:
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n"
                    .to_owned(),
        },
    )
    .await?;
    // Its reply proves the up-frame reached the process stdin.
    wait_for_lsp_message(&mut recv, "\"id\":1").await?;

    // No retention: closing the stream is the kill signal.
    drop(send);
    drop(recv);
    wait_process_exited(pid).await?;

    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_lsp_server_is_refused_by_name_not_by_message() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;

    enable_fake_lsp(repo.path())?;

    let session_id = "loopback-lsp-restart";
    let (send, mut recv, pid) = open_fake_lsp(&client, repo.path(), session_id).await?;
    wait_for_lsp_message(&mut recv, "fake-lsp-started").await?;

    // A reloaded webview forgets its instances while their servers keep
    // running. The desktop replaces its own orphan and must leave every other
    // start failure alone, so the refusal has to be identifiable as itself.
    let refused = client
        .lsp_start(
            session_id.to_owned(),
            repo.path().to_string_lossy().into_owned(),
            FAKE_LSP_SERVER_ID.to_owned(),
            repo.path().to_string_lossy().into_owned(),
        )
        .await;
    assert!(
        matches!(
            &refused,
            Err(ClientError::Wire(WireError::LspAlreadyActive { session_id: named }))
                if named == session_id
        ),
        "a duplicate start must name the live session, got {refused:?}"
    );
    assert!(
        process_alive(pid),
        "a refused duplicate start killed the live LSP server"
    );

    drop(send);
    drop(recv);
    wait_process_exited(pid).await?;
    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn connection_drop_kills_lsp_and_keeps_pty_alive() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;

    enable_fake_lsp(repo.path())?;
    let run_id = "loopback-lsp-pty";
    client
        .shell_start(
            run_id.to_owned(),
            repo.path().to_string_lossy().into_owned(),
            None,
            80,
            24,
        )
        .await?;

    let (send, recv, pid) = open_fake_lsp(&client, repo.path(), "loopback-lsp-drop").await?;

    client.close();
    wait_closed(&client).await;
    drop(send);
    drop(recv);

    // A language server holds no state worth keeping, so it dies with its
    // connection. A terminal does, so the same disconnect must spare it.
    wait_process_exited(pid).await?;
    let reconnected = fixture.client().await?;
    assert!(
        reconnected.run_status(run_id.to_owned()).await?.live,
        "disconnect killed the PTY run along with the LSP session"
    );

    reconnected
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

/// Round-trip a request through the stream: the reply proves this stream still
/// reaches a live server's stdin.
async fn assert_lsp_answers(send: &mut SendStream, recv: &mut RecvStream) -> Result<()> {
    write_frame(
        send,
        &LspUp::Message {
            payload_json:
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n"
                    .to_owned(),
        },
    )
    .await?;
    // The fake server answers `initialize` with id 1.
    wait_for_lsp_message(recv, "\"id\":1").await
}

fn process_alive(pid: u32) -> bool {
    PathBuf::from(format!("/proc/{pid}")).exists()
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_lsp_stream_is_refused_and_spares_the_live_session() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;

    enable_fake_lsp(repo.path())?;

    let session_id = "loopback-lsp-duplicate";
    let (mut send, mut recv, pid) = open_fake_lsp(&client, repo.path(), session_id).await?;
    wait_for_lsp_message(&mut recv, "fake-lsp-started").await?;

    // The session id is leased, so a second stream for it is refused instead of
    // taking the first stream's server over.
    let (duplicate_send, mut duplicate_recv) = client
        .open_stream(
            None,
            Open::Lsp {
                session_id: session_id.to_owned(),
            },
        )
        .await?;
    match timeout(WAIT, read_frame::<LspDown>(&mut duplicate_recv)).await?? {
        LspDown::Event {
            event: LspEvent::Error { message, .. },
        } => assert!(
            message.contains("already has an open stream"),
            "second stream was refused for the wrong reason: {message}"
        ),
        other => bail!("second stream was not refused: {other:?}"),
    }
    // The refused stream owns no lease, so its teardown must kill nothing.
    drop(duplicate_send);
    drop(duplicate_recv);

    assert_lsp_answers(&mut send, &mut recv).await?;
    assert!(
        process_alive(pid),
        "a refused duplicate stream killed the live LSP server"
    );

    // The lease holder is still the one that decides: closing it kills.
    drop(send);
    drop(recv);
    wait_process_exited(pid).await?;

    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_connection_cannot_start_or_stop_a_leased_lsp_session() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;

    enable_fake_lsp(repo.path())?;

    let session_id = "loopback-lsp-foreign";
    let (mut send, mut recv, pid) = open_fake_lsp(&client, repo.path(), session_id).await?;
    wait_for_lsp_message(&mut recv, "fake-lsp-started").await?;

    // Paired, but holding no lease on this session id.
    let intruder = fixture.client().await?;
    let stopped = intruder.lsp_stop(session_id.to_owned()).await;
    assert!(
        matches!(
            &stopped,
            Err(ClientError::Wire(WireError::InvalidArgument { .. }))
        ),
        "a foreign connection was allowed to stop the session: {stopped:?}"
    );
    let started = intruder
        .lsp_start(
            session_id.to_owned(),
            repo.path().to_string_lossy().into_owned(),
            FAKE_LSP_SERVER_ID.to_owned(),
            repo.path().to_string_lossy().into_owned(),
        )
        .await;
    assert!(
        matches!(
            &started,
            Err(ClientError::Wire(WireError::InvalidArgument { .. }))
        ),
        "a foreign connection was allowed to start into the session: {started:?}"
    );

    assert_lsp_answers(&mut send, &mut recv).await?;
    assert!(
        process_alive(pid),
        "a foreign connection killed the session's LSP server"
    );

    // The lease holder still owns the stop.
    client.lsp_stop(session_id.to_owned()).await?;
    wait_process_exited(pid).await?;

    intruder.close();
    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}
