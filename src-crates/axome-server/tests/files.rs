use crate::support::{
    init_repo, mkfifo, next_host_event, open_events, root_entries, Daemon, OUTPUT_TIMEOUT, WAIT,
};
use anyhow::{bail, Context, Result};
use axome_client::{transport::RecvStream, wire::Frame, Client, ClientError};
use axome_protocol::{
    git::GitSummary,
    rpc::{HostEventWire, Open, WireError, MAX_REQUEST_FRAME_BYTES, MAX_WHOLE_FILE_BYTES},
};
use std::{fs, time::Duration};
use tokio::time::{sleep, timeout};

async fn wait_for_src(client: &Client, folder_path: &str, present: bool) -> Result<()> {
    timeout(WAIT, async {
        loop {
            let entries = root_entries(client, folder_path).await?;
            if entries.iter().any(|entry| entry.name == "src") == present {
                return Ok::<(), ClientError>(());
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("settings change was not reflected in directory listing")??;
    Ok(())
}

async fn files_changed_within(
    recv: &mut RecvStream,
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

async fn wait_for_files_changed(recv: &mut RecvStream, folder_path: &str) -> Result<()> {
    assert!(
        files_changed_within(recv, folder_path, WAIT).await?,
        "no files-changed event for {folder_path}"
    );
    Ok(())
}

async fn assert_no_files_changed(recv: &mut RecvStream, folder_path: &str) -> Result<()> {
    assert!(
        !files_changed_within(recv, folder_path, Duration::from_millis(750)).await?,
        "released subscriber received files-changed for {folder_path}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_client_reads_files_and_git_within_valid_paths() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder_path = repo.path().to_string_lossy().into_owned();
    let client = fixture.paired_client().await?;
    let entries = client
        .files_read_dir(folder_path.clone(), String::new(), false)
        .await?;
    assert!(entries
        .iter()
        .any(|entry| entry.name == "hello.txt" && !entry.is_dir));
    assert!(entries
        .iter()
        .any(|entry| entry.name == "src" && entry.is_dir));

    let contents = client
        .file_read(folder_path.clone(), "hello.txt".to_string())
        .await?;
    assert_eq!(contents.content, "sentinel\n");
    assert!(!contents.version.is_empty());

    let oversized_path = repo.path().join("oversized.txt");
    fs::File::create(&oversized_path)?.set_len(MAX_WHOLE_FILE_BYTES as u64 + 1)?;
    let oversized = client
        .file_read(folder_path.clone(), "oversized.txt".to_string())
        .await;
    assert!(matches!(
        oversized,
        Err(ClientError::Wire(WireError::TooLarge { size, limit }))
            if size == MAX_WHOLE_FILE_BYTES as u64 + 1 && limit == MAX_WHOLE_FILE_BYTES as u64
    ));
    fs::remove_file(oversized_path)?;

    let summary: GitSummary = client.git_get_summary(folder_path.clone()).await?;
    assert!(summary.is_repo);
    assert_eq!(summary.untracked_count, 2);

    let traversal = client
        .file_read(folder_path.clone(), "../outside".to_string())
        .await;
    assert!(matches!(
        traversal,
        Err(ClientError::Wire(WireError::InvalidArgument { message }))
            if message.contains("Invalid file path")
    ));

    let relative_project = client
        .file_read("relative/project".to_string(), "hello.txt".to_string())
        .await;
    assert!(matches!(
        relative_project,
        Err(ClientError::Wire(WireError::InvalidArgument { message }))
            if message.contains("must be absolute")
    ));

    let missing = client
        .files_read_dir(
            fixture
                .config
                .path()
                .join("missing-project")
                .to_string_lossy()
                .into_owned(),
            String::new(),
            false,
        )
        .await;
    assert!(matches!(
        missing,
        Err(ClientError::Wire(error)) if !matches!(error, WireError::Unauthorized { .. })
    ));

    client.close();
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
        .file_stat(
            repo.path().to_string_lossy().into_owned(),
            "large.txt".to_owned(),
        )
        .await?;
    assert_eq!(stat.size, contents.len() as u64);
    assert!(stat.regular);
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::FileRead {
                folder_path: repo.path().to_string_lossy().into_owned(),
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
        .file_stat(
            repo.path().to_string_lossy().into_owned(),
            "large.txt".to_owned(),
        )
        .await?;
    fs::write(&path, b"changed")?;
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::FileRead {
                folder_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
                version: stat.version,
            },
        )
        .await?;
    assert!(matches!(
        timeout(
            WAIT,
            read_tagged_frame_with_limit::<FileReadDown>(&mut recv, MAX_FILE_CHUNK_BYTES)
        )
        .await??,
        Frame::Json(FileReadDown::Error {
            error: WireError::Conflict { .. }
        })
    ));
    fs::File::create(&path)?.set_len(300 * 1024 * 1024)?;
    let stat = client
        .file_stat(
            repo.path().to_string_lossy().into_owned(),
            "large.txt".to_owned(),
        )
        .await?;
    let (_send, mut recv) = client
        .open_stream(
            None,
            Open::FileRead {
                folder_path: repo.path().to_string_lossy().into_owned(),
                file_path: "large.txt".to_owned(),
                version: stat.version,
            },
        )
        .await?;
    assert!(matches!(
        timeout(
            WAIT,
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
async fn fifo_read_is_rejected_and_shutdown_stays_prompt() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let client = fixture.paired_client().await?;
    let fifo_path = repo.path().join("pipe");
    mkfifo(&fifo_path)?;

    let result = timeout(
        WAIT,
        client.file_read(
            repo.path().to_string_lossy().into_owned(),
            "pipe".to_string(),
        ),
    )
    .await
    .context("FIFO read did not return promptly")?;
    assert!(matches!(
        result,
        Err(ClientError::Wire(WireError::InvalidArgument { message }))
            if message.contains("not a regular file")
    ));

    timeout(WAIT, fixture.handle.shutdown())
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
    let folder_path = repo.path().to_string_lossy().into_owned();

    let seed = client
        .file_write(
            folder_path.to_owned(),
            "big.txt".to_owned(),
            "seed\n".to_owned(),
            None,
        )
        .await?;

    let content = large_unicode_content();
    assert!(content.len() > MAX_REQUEST_FRAME_BYTES);
    let version = timeout(
        OUTPUT_TIMEOUT,
        client.file_write(
            folder_path.to_owned(),
            "big.txt".to_owned(),
            content.to_owned(),
            Some(seed.clone()),
        ),
    )
    .await
    .context("large write did not complete")??;
    assert_ne!(version, seed);

    let stored = timeout(
        OUTPUT_TIMEOUT,
        client.file_read(folder_path.to_owned(), "big.txt".to_owned()),
    )
    .await
    .context("large read did not complete")??;
    assert_eq!(stored.content, content);
    assert_eq!(stored.version, version);

    // Payload frames are large, not unbounded: writes stop where reads do.
    let oversized = timeout(
        OUTPUT_TIMEOUT,
        client.file_write(
            folder_path.to_owned(),
            "big.txt".to_owned(),
            "a".repeat(MAX_WHOLE_FILE_BYTES + 1),
            Some(version.clone()),
        ),
    )
    .await
    .context("oversized write did not return promptly")?;
    assert!(matches!(
        oversized,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));

    let stale = client
        .file_write(
            folder_path.to_owned(),
            "big.txt".to_owned(),
            "clobbered\n".to_owned(),
            Some(seed),
        )
        .await;
    assert!(matches!(
        stale,
        Err(ClientError::Wire(WireError::Conflict { current_version }))
            if current_version == version
    ));

    let unchanged = timeout(
        OUTPUT_TIMEOUT,
        client.file_read(folder_path.to_owned(), "big.txt".to_owned()),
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
async fn folder_settings_changes_refresh_directory_listing() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder_path = repo.path().to_string_lossy().into_owned();
    let axome_dir = repo.path().join(".axome");
    fs::create_dir_all(&axome_dir)?;

    let first = fixture.paired_client().await?;
    assert!(root_entries(&first, &folder_path)
        .await?
        .iter()
        .any(|entry| entry.name == "src"));
    let second = fixture.client().await?;
    assert!(root_entries(&second, &folder_path)
        .await?
        .iter()
        .any(|entry| entry.name == "src"));

    let settings_path = axome_dir.join("settings.jsonc");
    fs::write(&settings_path, r#"{"explorer":{"exclude":{"src":true}}}"#)?;
    wait_for_src(&first, &folder_path, false).await?;
    wait_for_src(&second, &folder_path, false).await?;

    first.close();
    sleep(Duration::from_millis(100)).await;
    fs::write(&settings_path, r#"{"explorer":{"exclude":{}}}"#)?;
    wait_for_src(&second, &folder_path, true).await?;

    second.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn events_open_reports_refusal_and_replaces_an_idle_subscription() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let stranger = daemon.client().await?;
    assert!(matches!(
        timeout(WAIT, stranger.events()).await?,
        Err(ClientError::Wire(WireError::Unauthorized { .. }))
    ));

    let client = daemon.local_client().await?;
    let mut first = open_events(&client).await?;
    let mut replacement = open_events(&client).await?;
    // Trigger a notice immediately, before polling either subscription.
    let _paired = daemon.paired_client().await?;
    timeout(WAIT, first.read_to_end(1024 * 1024)).await??;
    crate::support::machines_changed(&mut replacement).await?;
    daemon.handle.shutdown().await;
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
    let folder_path = repo.path().to_string_lossy().into_owned();
    let other_path = other.path().to_string_lossy().into_owned();
    let mut first_events = open_events(&first).await?;
    let mut second_events = open_events(&second).await?;

    first
        .files_watch_dirs(folder_path.to_owned(), vec![String::new()])
        .await?;
    second
        .files_watch_dirs(other_path.to_owned(), vec![String::new()])
        .await?;
    fs::write(other.path().join("stream-ready"), "ready\n")?;
    wait_for_files_changed(&mut second_events, &other_path).await?;

    fs::write(repo.path().join("claimed-change"), "changed\n")?;
    wait_for_files_changed(&mut first_events, &folder_path).await?;
    assert!(
        !files_changed_within(&mut second_events, &folder_path, Duration::from_millis(750)).await?,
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
    let mut first_events = open_events(&first).await?;
    let mut second_events = open_events(&second).await?;

    first.folder_claim(folder_path.to_owned()).await?;
    first.folder_claim(folder_path.to_owned()).await?;
    second.folder_claim(folder_path.to_owned()).await?;
    first
        .files_watch_dirs(folder_path.to_owned(), vec![String::new()])
        .await?;
    second
        .files_watch_dirs(folder_path.to_owned(), vec![String::new()])
        .await?;
    fs::write(folder.join("both-ready"), "ready\n")?;
    wait_for_files_changed(&mut first_events, &folder_path).await?;
    wait_for_files_changed(&mut second_events, &folder_path).await?;

    first.folder_release(folder_path.to_owned()).await?;
    fs::write(folder.join("second-only"), "second\n")?;
    wait_for_files_changed(&mut second_events, &folder_path).await?;
    assert_no_files_changed(&mut first_events, &folder_path).await?;

    first.folder_release(folder_path.to_owned()).await?;
    fs::write(folder.join("still-second"), "second\n")?;
    wait_for_files_changed(&mut second_events, &folder_path).await?;
    assert_no_files_changed(&mut first_events, &folder_path).await?;

    second.folder_release(folder_path.to_owned()).await?;
    fs::write(folder.join("nobody-watching"), "unwatched\n")?;
    assert_no_files_changed(&mut second_events, &folder_path).await?;

    first.folder_claim(folder_path.to_owned()).await?;
    first
        .files_watch_dirs(folder_path.to_owned(), vec![String::new()])
        .await?;
    fs::write(folder.join("rearmed"), "watched\n")?;
    wait_for_files_changed(&mut first_events, &folder_path).await?;
    assert_no_files_changed(&mut second_events, &folder_path).await?;

    fs::remove_dir_all(&folder)?;
    first.folder_release(folder_path.to_owned()).await?;
    first.close();
    second.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn rename_reaches_another_claimed_client() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let writer = daemon.paired_client().await?;
    let reader = daemon.client().await?;
    let folder = tempfile::tempdir()?;
    let path = folder.path().canonicalize()?.to_string_lossy().into_owned();
    fs::write(folder.path().join("old"), "hello")?;
    reader.folder_claim(path.clone()).await?;
    let mut events = open_events(&reader).await?;
    writer
        .file_rename(path.clone(), "old".into(), "new".into())
        .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let HostEventWire::FileMoved {
                folder_path,
                old_path,
                new_path,
                replace_destination,
            } = next_host_event(&mut events).await?
            {
                assert_eq!(folder_path, path);
                assert_eq!(old_path, format!("{path}/old"));
                assert_eq!(new_path, format!("{path}/new"));
                assert!(!replace_destination);
                return Ok::<(), anyhow::Error>(());
            }
        }
    })
    .await??;
    reader.close();
    writer.close();
    daemon.handle.shutdown().await;
    Ok(())
}
