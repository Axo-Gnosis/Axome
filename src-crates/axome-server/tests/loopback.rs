use crate::support;
use anyhow::{bail, Context, Result};
use axome_client::{
    wire::{read_frame, read_tagged_frame, write_frame, write_raw_frame, Frame},
    Fingerprint, Identity, RemoteClient, RemoteError,
};
use axome_protocol::{
    files::DirEntry,
    git::GitSummary,
    lsp::LspEvent,
    pty::{PtyEvent, PtyKind, TerminalAction},
    rpc::{
        HostEventWire, LspDown, LspUp, Open, PtyCursor, PtyDown, Reply, Request, Response, Routed,
        RunStatus, WireError, MAX_REQUEST_FRAME_BYTES, MAX_STREAMS_PER_CONNECTION,
        MAX_WHOLE_FILE_BYTES,
    },
};
use axome_server::auth;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use support::{
    enable_fake_lsp, init_repo, mkfifo, next_host_event, once_task, Daemon, StalledTask,
    FAKE_LSP_SERVER_ID,
};
use tokio::time::{sleep, timeout};

const SHORT_TIMEOUT: Duration = Duration::from_secs(5);
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(15);

fn assert_unauthorized<T>(result: Result<T, RemoteError>) {
    assert!(matches!(
        result,
        Err(RemoteError::Wire(WireError::Unauthorized { .. }))
    ));
}

async fn wait_closed(client: &RemoteClient) {
    timeout(Duration::from_secs(3), client.closed())
        .await
        .expect("server did not close connection");
}

async fn root_entries(
    client: &RemoteClient,
    project_path: &str,
) -> Result<Vec<DirEntry>, RemoteError> {
    client
        .call_as(
            None,
            &Request::FilesReadDir {
                project_path: project_path.to_owned(),
                dir_path: String::new(),
                show_hidden: false,
            },
            Reply::files_read_dir,
        )
        .await
}

async fn wait_for_src(client: &RemoteClient, project_path: &str, present: bool) -> Result<()> {
    timeout(SHORT_TIMEOUT, async {
        loop {
            let entries = root_entries(client, project_path).await?;
            if entries.iter().any(|entry| entry.name == "src") == present {
                return Ok::<(), RemoteError>(());
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("settings change was not reflected in directory listing")??;
    Ok(())
}

async fn files_changed_within(
    recv: &mut quinn::RecvStream,
    folder_path: &str,
    deadline: Duration,
) -> Result<bool> {
    match timeout(deadline, async {
        loop {
            if let HostEventWire::FilesChanged(event) = next_host_event(recv).await? {
                if event.folder_path == folder_path {
                    assert!(
                        event.dirs.iter().any(String::is_empty),
                        "watched root missing from event"
                    );
                    return Ok(true);
                }
            }
        }
    })
    .await
    {
        Ok(result) => result,
        Err(_) => Ok(false),
    }
}

async fn wait_for_files_changed(recv: &mut quinn::RecvStream, folder_path: &str) -> Result<()> {
    assert!(
        files_changed_within(recv, folder_path, SHORT_TIMEOUT).await?,
        "no files-changed event for {folder_path}"
    );
    Ok(())
}

async fn assert_no_files_changed(recv: &mut quinn::RecvStream, folder_path: &str) -> Result<()> {
    assert!(
        !files_changed_within(recv, folder_path, Duration::from_millis(750)).await?,
        "released subscriber received files-changed for {folder_path}"
    );
    Ok(())
}

async fn wait_for_created_file(
    recv: &mut quinn::RecvStream,
    folder_path: &str,
    path: &Path,
) -> Result<()> {
    timeout(SHORT_TIMEOUT, async {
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

async fn run_status(client: &RemoteClient, run_id: &str) -> Result<RunStatus> {
    Ok(client
        .call_as(
            None,
            &Request::RunStatus {
                run_id: run_id.to_owned(),
            },
            Reply::run_status,
        )
        .await?)
}

async fn start_terminal(client: &RemoteClient, run_id: &str, folder_path: &str) -> Result<()> {
    Ok(client
        .call_as(
            None,
            &Request::ShellStart {
                run_id: run_id.to_owned(),
                folder_path: folder_path.to_owned(),
                preset: None,
                cols: 80,
                rows: 24,
            },
            Reply::shell_start,
        )
        .await?)
}

async fn start_task(
    client: &RemoteClient,
    run_id: &str,
    folder_path: &str,
) -> Result<(), RemoteError> {
    client
        .call_as(
            None,
            &Request::TasksStart {
                run_id: run_id.to_owned(),
                folder_path: folder_path.to_owned(),
                task_id: "once".to_owned(),
                active_file_path: None,
                cols: 80,
                rows: 24,
            },
            Reply::tasks_start,
        )
        .await
}

async fn attach_task(
    client: &RemoteClient,
    run_id: &str,
    folder_path: &str,
) -> Result<(), RemoteError> {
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
            Frame::Json(PtyDown::Closed { error }) => return Err(RemoteError::Wire(error)),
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

async fn next_pty(recv: &mut quinn::RecvStream, cursor: &mut PtyCursor) -> Result<ObservedPty> {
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
    recv: &mut quinn::RecvStream,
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

async fn wait_synced(recv: &mut quinn::RecvStream, cursor: &mut PtyCursor) -> Result<()> {
    timeout(SHORT_TIMEOUT, async {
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
    client: &RemoteClient,
    run_id: &str,
    folder_path: &str,
    mut cursor: PtyCursor,
) -> Result<(quinn::SendStream, quinn::RecvStream, PtyCursor)> {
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
    recv: &mut quinn::RecvStream,
    cursor: &mut PtyCursor,
    run_id: &str,
) -> Result<Option<i32>> {
    timeout(SHORT_TIMEOUT, async {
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

#[tokio::test(flavor = "multi_thread")]
async fn pairing_persists_and_dispatches_host_operations() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let project_path = repo.path().to_string_lossy().into_owned();

    // An unpaired peer's oversized request dies at the server's 64KiB
    // unauthenticated intake, not at a client-side limit: the reset stream
    // surfaces as a transport failure, never a dispatched reply.
    let oversized_request = fixture.client().await?;
    let oversized_result = oversized_request
        .call_as(
            None,
            &Request::FileRead {
                project_path: format!("/{}", "x".repeat(MAX_REQUEST_FRAME_BYTES)),
                file_path: "ignored".to_string(),
            },
            Reply::file_read,
        )
        .await;
    assert!(matches!(oversized_result, Err(RemoteError::Transport(_))));
    oversized_request.close();
    let unpaired = fixture.client().await?;
    assert_unauthorized(
        unpaired
            .call_as(
                None,
                &Request::FilesReadDir {
                    project_path: project_path.clone(),
                    dir_path: String::new(),
                    show_hidden: false,
                },
                Reply::files_read_dir,
            )
            .await,
    );
    wait_closed(&unpaired).await;

    let unpaired = fixture.client().await?;
    let (_send, mut recv) = unpaired
        .open_stream(
            None,
            Open::FileRead {
                project_path: "relative-path".into(),
                file_path: "unused".into(),
                version: String::new(),
            },
        )
        .await?;
    assert!(matches!(
        timeout(SHORT_TIMEOUT, read_frame(&mut recv)).await??,
        axome_protocol::rpc::FileReadDown::Error {
            error: WireError::Unauthorized { .. }
        }
    ));
    wait_closed(&unpaired).await;

    let bad_token = fixture.client().await?;
    assert_unauthorized(bad_token.pair("not-the-token", "intruder", false).await);
    wait_closed(&bad_token).await;

    fs::write(
        fixture.config.path().join("pairing-token"),
        r#"{"token":"expired-token","expires_at":0,"join":false}"#,
    )?;
    let expired_token = fixture.client().await?;
    assert_unauthorized(
        expired_token
            .pair("expired-token", "old client", false)
            .await,
    );
    wait_closed(&expired_token).await;

    fs::create_dir(fixture.config.path().join("authorized_keys"))?;
    let doomed_token = auth::write_pairing_token(fixture.config.path(), false)?;
    let persistence_failure = fixture.client().await?;
    let result = persistence_failure
        .pair(&doomed_token, "cannot persist", false)
        .await;
    assert!(matches!(
        result,
        Err(RemoteError::Wire(WireError::Io { message }))
            if message.contains("persist authorized client")
    ));
    assert!(!fixture.config.path().join("pairing-token").exists());
    persistence_failure.close();
    fs::remove_dir(fixture.config.path().join("authorized_keys"))?;

    let token = auth::write_pairing_token(fixture.config.path(), false)?;
    assert_eq!(
        fs::metadata(fixture.config.path().join("pairing-token"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let pairing_client = fixture.client().await?;
    pairing_client.pair(&token, "test\nlaptop", false).await?;
    assert_eq!(
        fs::read_to_string(fixture.config.path().join("authorized_keys"))?,
        format!("{} test-laptop\n", fixture.identity.fingerprint())
    );
    assert_eq!(
        fs::metadata(fixture.config.path().join("authorized_keys"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(!fixture.config.path().join("pairing-token").exists());

    let client = fixture.client().await?;
    let entries = client
        .call_as(
            None,
            &Request::FilesReadDir {
                project_path: project_path.clone(),
                dir_path: String::new(),
                show_hidden: false,
            },
            Reply::files_read_dir,
        )
        .await?;
    assert!(entries
        .iter()
        .any(|entry| entry.name == "hello.txt" && !entry.is_dir));
    assert!(entries
        .iter()
        .any(|entry| entry.name == "src" && entry.is_dir));

    let contents = client
        .call_as(
            None,
            &Request::FileRead {
                project_path: project_path.clone(),
                file_path: "hello.txt".to_string(),
            },
            Reply::file_read,
        )
        .await?;
    assert_eq!(contents.content, "sentinel\n");
    assert!(!contents.version.is_empty());

    let oversized_path = repo.path().join("oversized.txt");
    fs::File::create(&oversized_path)?.set_len(MAX_WHOLE_FILE_BYTES as u64 + 1)?;
    let oversized = client
        .call_as(
            None,
            &Request::FileRead {
                project_path: project_path.clone(),
                file_path: "oversized.txt".to_string(),
            },
            Reply::file_read,
        )
        .await;
    assert!(matches!(
        oversized,
        Err(RemoteError::Wire(WireError::TooLarge { size, limit }))
            if size == MAX_WHOLE_FILE_BYTES as u64 + 1 && limit == MAX_WHOLE_FILE_BYTES as u64
    ));
    fs::remove_file(oversized_path)?;

    let summary: GitSummary = client
        .call_as(
            None,
            &Request::GitGetSummary {
                path: project_path.clone(),
            },
            Reply::git_get_summary,
        )
        .await?;
    assert!(summary.is_repo);
    assert_eq!(summary.untracked_count, 2);

    let traversal = client
        .call_as(
            None,
            &Request::FileRead {
                project_path: project_path.clone(),
                file_path: "../outside".to_string(),
            },
            Reply::file_read,
        )
        .await;
    assert!(matches!(
        traversal,
        Err(RemoteError::Wire(WireError::InvalidArgument { message }))
            if message.contains("Invalid file path")
    ));

    let relative_project = client
        .call_as(
            None,
            &Request::FileRead {
                project_path: "relative/project".to_string(),
                file_path: "hello.txt".to_string(),
            },
            Reply::file_read,
        )
        .await;
    assert!(matches!(
        relative_project,
        Err(RemoteError::Wire(WireError::InvalidArgument { message }))
            if message.contains("must be absolute")
    ));

    let missing = client
        .call_as(
            None,
            &Request::FilesReadDir {
                project_path: fixture
                    .config
                    .path()
                    .join("missing-project")
                    .to_string_lossy()
                    .into_owned(),
                dir_path: String::new(),
                show_hidden: false,
            },
            Reply::files_read_dir,
        )
        .await;
    assert!(matches!(
        missing,
        Err(RemoteError::Wire(error)) if !matches!(error, WireError::Unauthorized { .. })
    ));

    let bad_pin = RemoteClient::connect(
        &fixture.endpoint,
        fixture.handle.local_addr,
        &fixture.identity,
        Fingerprint([0; 32]),
    )
    .await;
    assert!(matches!(
        bad_pin,
        Err(RemoteError::Transport(message)) if message.contains("fingerprint mismatch")
    ));

    client.close();
    pairing_client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn file_read_stream_assembles_and_caps() -> Result<()> {
    use axome_client::wire::read_tagged_frame_with_limit;
    use axome_protocol::rpc::{FileReadDown, MAX_FILE_CHUNK_BYTES};
    use sha2::Digest;

    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let path = repo.path().join("large.txt");
    let contents: Vec<u8> = (0..20 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    fs::write(&path, &contents)?;
    let expected_version = hex::encode(sha2::Sha256::digest(&contents));
    let stat = client
        .call_as(
            None,
            &Request::FileStat {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
            },
            Reply::file_stat,
        )
        .await?;
    assert_eq!(stat.size, contents.len() as u64);
    assert!(stat.regular);
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::FileRead {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
                version: stat.version,
            },
        )
        .await?;
    let mut assembled = Vec::new();
    loop {
        match timeout(
            OUTPUT_TIMEOUT,
            read_tagged_frame_with_limit::<FileReadDown>(&mut recv, MAX_FILE_CHUNK_BYTES),
        )
        .await??
        {
            Frame::Raw(chunk) => assembled.extend_from_slice(&chunk),
            Frame::Json(FileReadDown::Complete { version }) => {
                assert_eq!(version, expected_version);
                break;
            }
            Frame::Json(FileReadDown::Error { error }) => {
                bail!("unexpected stream error: {error:?}")
            }
        }
    }
    assert_eq!(assembled, contents);
    let stat = client
        .call_as(
            None,
            &Request::FileStat {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
            },
            Reply::file_stat,
        )
        .await?;
    fs::write(&path, b"changed")?;
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::FileRead {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
                version: stat.version,
            },
        )
        .await?;
    assert!(matches!(
        timeout(
            SHORT_TIMEOUT,
            read_tagged_frame_with_limit::<FileReadDown>(&mut recv, MAX_FILE_CHUNK_BYTES)
        )
        .await??,
        Frame::Json(FileReadDown::Error {
            error: WireError::Conflict { .. }
        })
    ));
    fs::File::create(&path)?.set_len(300 * 1024 * 1024)?;
    let stat = client
        .call_as(
            None,
            &Request::FileStat {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
            },
            Reply::file_stat,
        )
        .await?;
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::FileRead {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
                version: stat.version,
            },
        )
        .await?;
    assert!(matches!(
        timeout(
            SHORT_TIMEOUT,
            read_tagged_frame_with_limit::<FileReadDown>(&mut recv, MAX_FILE_CHUNK_BYTES)
        )
        .await??,
        Frame::Json(FileReadDown::Error {
            error: WireError::TooLarge { .. }
        })
    ));
    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn one_use_token_has_one_winner_across_connections() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let token = auth::write_pairing_token(fixture.config.path(), false)?;
    let first = fixture.client().await?;
    let second = fixture.client_as_new_identity().await?;

    let (first_result, second_result) = tokio::join!(
        first.pair(&token, "first", false),
        second.pair(&token, "second", false)
    );
    assert_eq!(
        usize::from(first_result.is_ok()) + usize::from(second_result.is_ok()),
        1
    );
    let losing_result = if first_result.is_err() {
        first_result
    } else {
        second_result
    };
    assert_unauthorized(losing_result);
    assert_eq!(
        fs::read_to_string(fixture.config.path().join("authorized_keys"))?
            .lines()
            .count(),
        1
    );
    assert!(!fixture.config.path().join("pairing-token").exists());

    fixture.handle.shutdown().await;
    Ok(())
}

/// The fully declarative (sops/agenix) path: both keys provisioned up front, so
/// each side's fingerprint is known before the daemon ever starts.
#[tokio::test(flavor = "multi_thread")]
async fn provisioned_keys_admit_without_pairing() -> Result<()> {
    let keys = tempfile::tempdir()?;
    let server_key = keys.path().join("server.pem");
    let server_fingerprint = Identity::create(&server_key)?.fingerprint();
    let desktop = Identity::create(&keys.path().join("desktop.pem"))?;
    let declared = keys.path().join("authorized");
    fs::write(&declared, format!("{} desktop\n", desktop.fingerprint()))?;
    let fixture = Daemon::start(Some(serde_json::json!({
        "identityFile": server_key,
        "authorizedKeysFile": declared,
    })))
    .await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    assert_eq!(fixture.handle.fingerprint, server_fingerprint);

    let client = RemoteClient::connect(
        &fixture.endpoint,
        fixture.handle.local_addr,
        &desktop,
        server_fingerprint,
    )
    .await?;
    let entries = root_entries(&client, &repo.path().to_string_lossy()).await?;
    assert!(entries.iter().any(|entry| entry.name == "src"));
    assert!(!fixture.config.path().join("authorized_keys").exists());

    let undeclared = fixture.client().await?;
    assert_unauthorized(root_entries(&undeclared, &repo.path().to_string_lossy()).await);

    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn fifo_read_is_rejected_and_shutdown_stays_prompt() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let fifo_path = repo.path().join("pipe");
    mkfifo(&fifo_path)?;

    let result = timeout(
        SHORT_TIMEOUT,
        client.call_as(
            None,
            &Request::FileRead {
                project_path: repo.path().to_string_lossy().into_owned(),
                file_path: "pipe".to_string(),
            },
            Reply::file_read,
        ),
    )
    .await
    .context("FIFO read did not return promptly")?;
    assert!(matches!(
        result,
        Err(RemoteError::Wire(WireError::InvalidArgument { message }))
            if message.contains("not a regular file")
    ));

    timeout(SHORT_TIMEOUT, fixture.handle.shutdown())
        .await
        .context("server shutdown stalled after FIFO read")?;
    Ok(())
}

/// Past the request-frame ceiling, and shaped so JSON escaping has real work
/// to do: quotes, backslashes, and multi-byte characters all have to survive
/// the round trip byte for byte.
fn large_unicode_content() -> String {
    let unit = "λ ünïcødé \"quoted\" \\ escaped\ttab\n";
    unit.repeat(256 * 1024 / unit.len() + 1)
}

/// A save carries the file, so a paired client's frame budget has to follow
/// the payload rather than the smallest control frame — without loosening the
/// write limit or the version check the editor relies on.
#[tokio::test(flavor = "multi_thread")]
async fn paired_client_writes_a_large_file_and_still_loses_a_stale_write() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let project_path = repo.path().to_string_lossy().into_owned();

    let seed = client
        .call_as(
            None,
            &Request::FileWrite {
                project_path: project_path.to_owned(),
                file_path: ("big.txt").to_owned(),
                content: ("seed\n").to_owned(),
                expected_version: None,
            },
            Reply::file_write,
        )
        .await?;

    let content = large_unicode_content();
    assert!(content.len() > MAX_REQUEST_FRAME_BYTES);
    let version = timeout(
        OUTPUT_TIMEOUT,
        client.call_as(
            None,
            &Request::FileWrite {
                project_path: project_path.to_owned(),
                file_path: ("big.txt").to_owned(),
                content: content.to_owned(),
                expected_version: Some(seed.clone()),
            },
            Reply::file_write,
        ),
    )
    .await
    .context("large write did not complete")??;
    assert_ne!(version, seed);

    let stored = timeout(
        OUTPUT_TIMEOUT,
        client.call_as(
            None,
            &Request::FileRead {
                project_path: project_path.to_owned(),
                file_path: ("big.txt").to_owned(),
            },
            Reply::file_read,
        ),
    )
    .await
    .context("large read did not complete")??;
    assert_eq!(stored.content, content);
    assert_eq!(stored.version, version);

    // Payload frames are large, not unbounded: writes stop where reads do.
    let oversized = timeout(
        OUTPUT_TIMEOUT,
        client.call_as(
            None,
            &Request::FileWrite {
                project_path: project_path.to_owned(),
                file_path: ("big.txt").to_owned(),
                content: "a".repeat(MAX_WHOLE_FILE_BYTES + 1),
                expected_version: Some(version.clone()),
            },
            Reply::file_write,
        ),
    )
    .await
    .context("oversized write did not return promptly")?;
    assert!(matches!(
        oversized,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));

    let stale = client
        .call_as(
            None,
            &Request::FileWrite {
                project_path: project_path.to_owned(),
                file_path: ("big.txt").to_owned(),
                content: ("clobbered\n").to_owned(),
                expected_version: Some(seed),
            },
            Reply::file_write,
        )
        .await;
    assert!(matches!(
        stale,
        Err(RemoteError::Wire(WireError::Conflict { current_version }))
            if current_version == version
    ));

    let unchanged = timeout(
        OUTPUT_TIMEOUT,
        client.call_as(
            None,
            &Request::FileRead {
                project_path: project_path.to_owned(),
                file_path: ("big.txt").to_owned(),
            },
            Reply::file_read,
        ),
    )
    .await
    .context("read after the refused writes did not complete")??;
    assert_eq!(unchanged.content, content);
    assert_eq!(unchanged.version, version);

    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

/// Unauthenticated intake stays small: an unpaired peer cannot make the daemon
/// size a buffer for, or wait on, a body it never sends.
#[tokio::test(flavor = "multi_thread")]
async fn oversized_unauthenticated_open_frame_is_refused_without_dispatch() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let paired = fixture.paired_client().await?;
    let intruder = fixture.client_as_new_identity().await?;

    let (mut send, mut recv) = intruder.connection().open_bi().await?;
    send.write_all(&(MAX_REQUEST_FRAME_BYTES as u32 + 1).to_be_bytes())
        .await?;
    // The daemon may refuse on the header alone, before this byte is written.
    let _ = send.write_all(&[0u8]).await;

    let refused = timeout(SHORT_TIMEOUT, read_frame::<Response>(&mut recv))
        .await
        .context("oversized unauthenticated frame was not refused promptly")?;
    assert!(matches!(refused, Err(RemoteError::Transport(_))));
    // A dispatched request from an unpaired client answers and then closes the
    // connection; a refused header never reaches dispatch, so it stays open.
    assert!(
        timeout(Duration::from_millis(500), intruder.closed())
            .await
            .is_err(),
        "oversized open frame reached dispatch"
    );

    let entries = timeout(
        SHORT_TIMEOUT,
        root_entries(&paired, &repo.path().to_string_lossy()),
    )
    .await
    .context("daemon stopped serving after refusing an oversized frame")??;
    assert!(entries.iter().any(|entry| entry.name == "src"));

    paired.close();
    intruder.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_settings_changes_refresh_directory_listing() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let project_path = repo.path().to_string_lossy().into_owned();
    let axome_dir = repo.path().join(".axome");
    fs::create_dir_all(&axome_dir)?;

    let first = fixture.paired_client().await?;
    assert!(root_entries(&first, &project_path)
        .await?
        .iter()
        .any(|entry| entry.name == "src"));
    let second = fixture.client().await?;
    assert!(root_entries(&second, &project_path)
        .await?
        .iter()
        .any(|entry| entry.name == "src"));

    let settings_path = axome_dir.join("settings.jsonc");
    fs::write(&settings_path, r#"{"explorer":{"exclude":{"src":true}}}"#)?;
    wait_for_src(&first, &project_path, false).await?;
    wait_for_src(&second, &project_path, false).await?;

    first.close();
    sleep(Duration::from_millis(100)).await;
    fs::write(&settings_path, r#"{"explorer":{"exclude":{}}}"#)?;
    wait_for_src(&second, &project_path, true).await?;

    second.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_streams_do_not_starve_paired_requests() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let idle = fixture.client().await?;
    let paired = fixture.paired_client().await?;
    let body = serde_json::to_vec(&Routed {
        host: None,
        open: Open::Rpc(Request::FileRead {
            project_path: repo.path().to_string_lossy().into_owned(),
            file_path: "hello.txt".to_owned(),
        }),
    })?;

    let mut idle_streams = Vec::new();
    for _ in 0..MAX_STREAMS_PER_CONNECTION {
        let (mut send, recv) = idle.connection().open_bi().await?;
        send.write_all(&(body.len() as u32).to_be_bytes()).await?;
        send.write_all(&[0, body[0]]).await?;
        idle_streams.push((send, recv));
    }
    sleep(Duration::from_millis(100)).await;

    let entries = timeout(
        SHORT_TIMEOUT,
        root_entries(&paired, &repo.path().to_string_lossy()),
    )
    .await
    .context("idle streams starved a paired request")??;
    assert!(entries.iter().any(|entry| entry.name == "src"));

    drop(idle_streams);
    paired.close();
    idle.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn events_stream_delivers_only_claimed_folder_changes() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let first = fixture.paired_client().await?;
    let second = fixture.client().await?;
    let other = tempfile::tempdir()?;
    let project_path = repo.path().to_string_lossy().into_owned();
    let other_path = other.path().to_string_lossy().into_owned();
    let (_first_send, mut first_events) = first.open_stream(None, Open::Events).await?;
    let (_second_send, mut second_events) = second.open_stream(None, Open::Events).await?;

    first
        .call_as(
            None,
            &Request::FilesWatchDirs {
                project_path: project_path.to_owned(),
                dirs: vec![String::new()],
            },
            Reply::files_watch_dirs,
        )
        .await?;
    second
        .call_as(
            None,
            &Request::FilesWatchDirs {
                project_path: other_path.to_owned(),
                dirs: vec![String::new()],
            },
            Reply::files_watch_dirs,
        )
        .await?;
    fs::write(other.path().join("stream-ready"), "ready\n")?;
    wait_for_files_changed(&mut second_events, &other_path).await?;

    fs::write(repo.path().join("claimed-change"), "changed\n")?;
    wait_for_files_changed(&mut first_events, &project_path).await?;
    assert!(
        !files_changed_within(
            &mut second_events,
            &project_path,
            Duration::from_millis(750)
        )
        .await?,
        "unclaimed folder event crossed connections"
    );

    first.close();
    second.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_folder_claims_keep_each_clients_watch_and_release_independent() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder = repo.path().canonicalize()?;
    let folder_path = folder.to_string_lossy().into_owned();
    let first = fixture.paired_client().await?;
    let second = fixture.client().await?;
    let (_first_send, mut first_events) = first.open_stream(None, Open::Events).await?;
    let (_second_send, mut second_events) = second.open_stream(None, Open::Events).await?;

    first
        .call_as(
            None,
            &Request::FolderClaim {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_claim,
        )
        .await?;
    first
        .call_as(
            None,
            &Request::FolderClaim {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_claim,
        )
        .await?;
    second
        .call_as(
            None,
            &Request::FolderClaim {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_claim,
        )
        .await?;
    first
        .call_as(
            None,
            &Request::FilesWatchDirs {
                project_path: folder_path.to_owned(),
                dirs: vec![String::new()],
            },
            Reply::files_watch_dirs,
        )
        .await?;
    second
        .call_as(
            None,
            &Request::FilesWatchDirs {
                project_path: folder_path.to_owned(),
                dirs: vec![String::new()],
            },
            Reply::files_watch_dirs,
        )
        .await?;
    fs::write(folder.join("both-ready"), "ready\n")?;
    wait_for_files_changed(&mut first_events, &folder_path).await?;
    wait_for_files_changed(&mut second_events, &folder_path).await?;

    first
        .call_as(
            None,
            &Request::FolderRelease {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_release,
        )
        .await?;
    fs::write(folder.join("second-only"), "second\n")?;
    wait_for_files_changed(&mut second_events, &folder_path).await?;
    assert_no_files_changed(&mut first_events, &folder_path).await?;

    first
        .call_as(
            None,
            &Request::FolderRelease {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_release,
        )
        .await?;
    fs::write(folder.join("still-second"), "second\n")?;
    wait_for_files_changed(&mut second_events, &folder_path).await?;
    assert_no_files_changed(&mut first_events, &folder_path).await?;

    second
        .call_as(
            None,
            &Request::FolderRelease {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_release,
        )
        .await?;
    fs::write(folder.join("nobody-watching"), "unwatched\n")?;
    assert_no_files_changed(&mut second_events, &folder_path).await?;

    first
        .call_as(
            None,
            &Request::FolderClaim {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_claim,
        )
        .await?;
    first
        .call_as(
            None,
            &Request::FilesWatchDirs {
                project_path: folder_path.to_owned(),
                dirs: vec![String::new()],
            },
            Reply::files_watch_dirs,
        )
        .await?;
    fs::write(folder.join("rearmed"), "watched\n")?;
    wait_for_files_changed(&mut first_events, &folder_path).await?;
    assert_no_files_changed(&mut second_events, &folder_path).await?;

    fs::remove_dir_all(&folder)?;
    first
        .call_as(
            None,
            &Request::FolderRelease {
                folder_path: folder_path.to_owned(),
            },
            Reply::folder_release,
        )
        .await?;
    first.close();
    second.close();
    fixture.handle.shutdown().await;
    Ok(())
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
    let project_path = repo.path().to_string_lossy().into_owned();
    let run_id = "loopback-idempotent-session";

    assert_eq!(
        run_status(&client, "unknown-loopback-run").await?,
        RunStatus {
            live: false,
            exited: None,
        }
    );
    start_terminal(&client, run_id, &project_path).await?;
    let (mut original_send, mut original_recv, mut original_cursor) =
        open_shell(&client, run_id, &project_path, PtyCursor::default()).await?;
    assert_eq!(
        run_status(&client, run_id).await?,
        RunStatus {
            live: true,
            exited: None,
        }
    );
    start_terminal(&client, run_id, &project_path).await?;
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
        start_terminal(&client, concurrent_id, &project_path),
        start_terminal(&client, concurrent_id, &project_path),
    );
    first?;
    second?;
    assert!(run_status(&client, concurrent_id).await?.live);
    let (_concurrent_send, _concurrent_recv, _) =
        open_shell(&client, concurrent_id, &project_path, PtyCursor::default()).await?;
    assert_eq!(
        fs::read(repo.path().join("shell-starts"))?,
        b"xx",
        "only one concurrent start can spawn"
    );
    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (concurrent_id).to_owned(),
                folder_path: project_path.clone(),
            },
            Reply::terminal_action,
        )
        .await?;

    let other = tempfile::tempdir()?;
    let conflicting = client
        .call_as(
            None,
            &Request::ShellStart {
                run_id: run_id.to_owned(),
                folder_path: other.path().to_string_lossy().into_owned(),
                preset: None,
                cols: 80,
                rows: 24,
            },
            Reply::shell_start,
        )
        .await;
    assert!(matches!(
        conflicting,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));

    let wrong_kind = client
        .call_as(
            None,
            &Request::TasksStart {
                run_id: run_id.to_owned(),
                folder_path: project_path.clone(),
                task_id: "unconfigured-task".to_owned(),
                active_file_path: None,
                cols: 80,
                rows: 24,
            },
            Reply::tasks_start,
        )
        .await;
    assert!(matches!(
        wrong_kind,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert!(run_status(&client, run_id).await?.live);
    let (mut send, mut recv, mut cursor) =
        open_shell(&client, run_id, &project_path, PtyCursor::default()).await?;
    write_raw_frame(&mut send, b"exit 7\n").await?;
    assert_eq!(
        wait_for_exit(&mut recv, &mut cursor, run_id).await?,
        Some(7)
    );
    assert_eq!(
        run_status(&client, run_id).await?,
        RunStatus {
            live: false,
            exited: Some(Some(7)),
        }
    );

    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: project_path.clone(),
            },
            Reply::terminal_action,
        )
        .await?;
    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: project_path.clone(),
            },
            Reply::terminal_action,
        )
        .await?;
    assert_eq!(
        run_status(&client, run_id).await?,
        RunStatus {
            live: false,
            exited: None,
        }
    );

    // A canceled lease cannot operate on a new incarnation with the same ID.
    start_terminal(&client, run_id, &project_path).await?;
    let (mut fresh_send, mut fresh_recv, mut fresh_cursor) =
        open_shell(&client, run_id, &project_path, PtyCursor::default()).await?;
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
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: project_path.clone(),
            },
            Reply::terminal_action,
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
        Err(RemoteError::Wire(WireError::NotFound { .. }))
    ));
    assert!(
        !counter.exists(),
        "missing restored run must not execute task"
    );
    assert!(!run_status(&client, run_id).await?.live);

    start_task(&client, run_id, &folder).await?;
    timeout(SHORT_TIMEOUT, async {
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
    assert!(run_status(&client, run_id).await?.live);
    assert_eq!(fs::read(&counter)?, b"x", "restoration restarted task");

    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Task {
                    task_id: "once".into(),
                },
                action: TerminalAction::Close,
                run_id: run_id.into(),
                folder_path: folder.clone(),
            },
            Reply::terminal_action,
        )
        .await?;
    assert!(matches!(
        attach_task(&client, run_id, &folder).await,
        Err(RemoteError::Wire(WireError::NotFound { .. }))
    ));
    assert_eq!(
        fs::read(&counter)?,
        b"x",
        "stopped task restarted on restore"
    );
    start_task(&client, run_id, &folder).await?;
    timeout(SHORT_TIMEOUT, async {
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
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Task {
                    task_id: "once".into(),
                },
                action: TerminalAction::Close,
                run_id: run_id.into(),
                folder_path: folder.clone(),
            },
            Reply::terminal_action,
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
    timeout(SHORT_TIMEOUT, reached)
        .await
        .context("task start never opened the FIFO")??;

    // Host start A is blocked reading its task definition. B must start,
    // stream bidirectional shell data, and stop before A's FIFO is released.
    let b = "loopback-independent-pty";
    timeout(SHORT_TIMEOUT, start_terminal(&other, b, &folder))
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
        SHORT_TIMEOUT,
        other.call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (b).to_owned(),
                folder_path: folder.clone(),
            },
            Reply::terminal_action,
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
    timeout(SHORT_TIMEOUT, async {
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
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Task {
                    task_id: "once".into(),
                },
                action: TerminalAction::Close,
                run_id: run_id.into(),
                folder_path: folder.clone(),
            },
            Reply::terminal_action,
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
    timeout(SHORT_TIMEOUT, reached)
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
    timeout(SHORT_TIMEOUT, start_terminal(&stopper, b, &folder))
        .await
        .context("unrelated start blocked behind pending stop")??;
    stopper
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (b).to_owned(),
                folder_path: folder.clone(),
            },
            Reply::terminal_action,
        )
        .await?;
    stalled.unblock()?;
    pending.await??;
    timeout(SHORT_TIMEOUT, read_frame::<Response>(&mut stop_recv))
        .await
        .context("stop remained blocked after startup")??
        .and_then(|reply| reply.terminal_action())
        .map_err(RemoteError::Wire)?;
    assert!(
        !run_status(&stopper, run_id).await?.live,
        "stop left a live process"
    );
    assert!(matches!(
        attach_task(&stopper, run_id, &folder).await,
        Err(RemoteError::Wire(WireError::NotFound { .. }))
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
        timeout(SHORT_TIMEOUT, next_pty(&mut recv, &mut cursor)).await??,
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
    assert!(run_status(&client, run_id).await?.live);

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
        timeout(SHORT_TIMEOUT, next_pty(&mut recv, &mut cursor)).await??,
        ObservedPty::Event(PtyEvent::Synced { exited: false, .. })
    ));

    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: run_id.to_owned(),
                folder_path: folder,
            },
            Reply::terminal_action,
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
    start_terminal(&client, run_id, &repo.path().to_string_lossy()).await?;

    let (mut send, mut recv, mut cursor) = open_shell(
        &client,
        run_id,
        &repo.path().to_string_lossy(),
        PtyCursor::default(),
    )
    .await?;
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

    let fixture = fixture.restart().await?;
    let client = fixture.client().await?;
    let status = run_status(&client, run_id).await?;
    assert!(!status.live);
    assert_eq!(
        status.exited,
        Some(Some(7)),
        "a restarted daemon must still know how the run ended"
    );

    let (_send, mut resumed) = client
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
                terminal: PtyKind::Shell { preset: None },
                cursor: finished_cursor,
            },
        )
        .await?;
    let mut cursor = finished_cursor;
    assert!(matches!(
        timeout(SHORT_TIMEOUT, next_pty(&mut resumed, &mut cursor)).await??,
        ObservedPty::Event(PtyEvent::Synced { exited: true, .. })
    ));
    assert_eq!(cursor, finished_cursor);

    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
                terminal: PtyKind::Shell { preset: None },
                cursor: PtyCursor::default(),
            },
        )
        .await?;
    let mut cursor = PtyCursor::default();
    read_until_occurrences(&mut recv, &mut cursor, TAIL, 1).await?;
    assert_eq!(
        wait_for_exit(&mut recv, &mut cursor, run_id).await?,
        Some(7)
    );

    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
            },
            Reply::terminal_action,
        )
        .await?;
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
                terminal: PtyKind::Shell { preset: None },
                cursor: PtyCursor::default(),
            },
        )
        .await?;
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
    assert!(run_status(&client, run_id).await?.live);

    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
            },
            Reply::terminal_action,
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

    client
        .call_as(
            None,
            &Request::FolderRelease {
                folder_path: folder_path.clone(),
            },
            Reply::folder_release,
        )
        .await?;
    client.close();
    wait_closed(&client).await;
    drop(send);
    drop(recv);
    fs::write(repo.path().join("reconnect-trigger"), "continue\n")?;
    let produced = repo.path().join("reconnect-produced");
    timeout(SHORT_TIMEOUT, async {
        while !produced.is_file() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("shell did not produce output after folder release and disconnect")?;

    let reconnected = fixture.client().await?;
    assert!(run_status(&reconnected, run_id).await?.live);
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
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: run_id.to_owned(),
                folder_path,
            },
            Reply::terminal_action,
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
    let project_path = repo.path().to_string_lossy().into_owned();
    let (_events_send, mut events_recv) = client.open_stream(None, Open::Events).await?;
    client
        .call_as(
            None,
            &Request::FilesWatchDirs {
                project_path: project_path.to_owned(),
                dirs: vec![String::new()],
            },
            Reply::files_watch_dirs,
        )
        .await?;
    start_terminal(&client, run_id, &project_path).await?;

    let (mut send, mut recv, mut cursor) =
        open_shell(&client, run_id, &project_path, PtyCursor::default()).await?;
    let output_start = cursor.output_offset;
    write_raw_frame(
        &mut send,
        b"yes x | tr -d '\\n' | head -c 20971520; touch slow-produced; printf '%s%s\\n' 'SLOW-DONE-' '7f3c9a'\n",
    )
    .await?;

    wait_for_created_file(
        &mut events_recv,
        &project_path,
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

    assert!(run_status(&client, run_id).await?.live);
    client
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: project_path.clone(),
            },
            Reply::terminal_action,
        )
        .await?;
    fixture.handle.shutdown().await;
    Ok(())
}

async fn open_fake_lsp(
    client: &RemoteClient,
    repo: &Path,
    session_id: &str,
) -> Result<(quinn::SendStream, quinn::RecvStream, u32)> {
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
    match timeout(SHORT_TIMEOUT, read_frame::<LspDown>(&mut recv)).await?? {
        LspDown::Ready => {}
        other => bail!("expected a ready frame, got {other:?}"),
    }

    client
        .call_as(
            None,
            &Request::LspStart {
                session_id: session_id.to_owned(),
                folder_path: repo.to_string_lossy().into_owned(),
                server_definition_id: FAKE_LSP_SERVER_ID.to_owned(),
                root_path: repo.to_string_lossy().into_owned(),
            },
            Reply::lsp_start,
        )
        .await?;

    let pid = match next_lsp_event(&mut recv).await? {
        LspEvent::Started { pid, .. } => pid.context("started event carried no pid")?,
        other => bail!("expected a started event, got {other:?}"),
    };
    Ok((send, recv, pid))
}

async fn next_lsp_event(recv: &mut quinn::RecvStream) -> Result<LspEvent> {
    match timeout(SHORT_TIMEOUT, read_frame::<LspDown>(recv))
        .await
        .context("LSP stream went quiet")??
    {
        LspDown::Event { event } => Ok(event),
        LspDown::Ready => bail!("LSP stream announced itself twice"),
    }
}

/// Servers interleave chatter, so scan a bounded number of frames.
async fn wait_for_lsp_message(recv: &mut quinn::RecvStream, needle: &str) -> Result<()> {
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
    timeout(SHORT_TIMEOUT, async {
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
        .call_as(
            None,
            &Request::LspStart {
                session_id: session_id.to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
                server_definition_id: FAKE_LSP_SERVER_ID.to_owned(),
                root_path: repo.path().to_string_lossy().into_owned(),
            },
            Reply::lsp_start,
        )
        .await;
    assert!(
        matches!(
            &refused,
            Err(RemoteError::Wire(WireError::LspAlreadyActive { session_id: named }))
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
    start_terminal(&client, run_id, &repo.path().to_string_lossy()).await?;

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
        run_status(&reconnected, run_id).await?.live,
        "disconnect killed the PTY run along with the LSP session"
    );

    reconnected
        .call_as(
            None,
            &Request::TerminalAction {
                terminal: PtyKind::Shell { preset: None },
                action: TerminalAction::Close,
                run_id: (run_id).to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
            },
            Reply::terminal_action,
        )
        .await?;
    fixture.handle.shutdown().await;
    Ok(())
}

/// Round-trip a request through the stream: the reply proves this stream still
/// reaches a live server's stdin.
async fn assert_lsp_answers(
    send: &mut quinn::SendStream,
    recv: &mut quinn::RecvStream,
) -> Result<()> {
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
    match timeout(SHORT_TIMEOUT, read_frame::<LspDown>(&mut duplicate_recv)).await?? {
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
    let stopped = intruder
        .call_as(
            None,
            &Request::LspStop {
                session_id: session_id.to_owned(),
            },
            Reply::lsp_stop,
        )
        .await;
    assert!(
        matches!(
            &stopped,
            Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
        ),
        "a foreign connection was allowed to stop the session: {stopped:?}"
    );
    let started = intruder
        .call_as(
            None,
            &Request::LspStart {
                session_id: session_id.to_owned(),
                folder_path: repo.path().to_string_lossy().into_owned(),
                server_definition_id: FAKE_LSP_SERVER_ID.to_owned(),
                root_path: repo.path().to_string_lossy().into_owned(),
            },
            Reply::lsp_start,
        )
        .await;
    assert!(
        matches!(
            &started,
            Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
        ),
        "a foreign connection was allowed to start into the session: {started:?}"
    );

    assert_lsp_answers(&mut send, &mut recv).await?;
    assert!(
        process_alive(pid),
        "a foreign connection killed the session's LSP server"
    );

    // The lease holder still owns the stop.
    client
        .call_as(
            None,
            &Request::LspStop {
                session_id: session_id.to_owned(),
            },
            Reply::lsp_stop,
        )
        .await?;
    wait_process_exited(pid).await?;

    intruder.close();
    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

async fn list_completed(
    client: &RemoteClient,
    folder_path: &str,
) -> Result<Vec<axome_protocol::pty::CompletedTerminalItem>> {
    Ok(client
        .call_as(
            None,
            &Request::ListCompletedTerminals {
                folder_path: folder_path.to_owned(),
            },
            Reply::list_completed_terminals,
        )
        .await?)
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
    let action = |action| Request::TerminalAction {
        folder_path: folder.clone(),
        run_id: run_id.into(),
        terminal: task.clone(),
        action,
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
    a.call_as(None, &action(TerminalAction::Stop), Reply::terminal_action)
        .await?;
    let code = wait_for_exit(&mut live, &mut cursor, run_id).await?;

    // Client B never attached; the finished run is listed once its archive lands.
    let listed = timeout(SHORT_TIMEOUT, async {
        loop {
            let items = list_completed(&b, &folder).await?;
            if !items.is_empty() {
                return Ok::<_, anyhow::Error>(items);
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("stopped task was never listed")??;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].run_id, run_id);
    assert_eq!(listed[0].exit_code, code);
    assert!(listed[0].output_available);
    let (_send, mut tail) = b.open_stream(None, open()).await?;
    let mut tail_cursor = PtyCursor::default();
    read_until_occurrences(&mut tail, &mut tail_cursor, b"TAIL-marker", 1).await?;

    b.call_as(None, &action(TerminalAction::Close), Reply::terminal_action)
        .await?;
    assert!(list_completed(&a, &folder).await?.is_empty());
    assert!(list_completed(&b, &folder).await?.is_empty());
    Ok(())
}
