//! Real HTTP/WS daemon regressions. The test binary relaunches itself so HOME/XDG
//! are scratch paths before Tokio, Host, or global settings are initialized.
use crate::support;

use anyhow::{bail, Context, Result};
use axome_protocol::{
    chat::ChatEvent,
    git::{GitWorktreeOp, GitWorktreeResult},
    lsp::LspEvent,
    pty::{PtyEvent, PtyKind, TerminalAction},
    rpc::{
        ChatDown, FileReadDown, LspDown, Open, PtyCursor, PtyDown, PtyUp, Reply, Request, Response,
        Routed, WireError,
    },
};
use axome_server::{serve, ServerHandle, WebHeartbeat};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    time::Duration,
};
use support::{enable_fake_lsp, init_repo, serve_dirs, StalledTask, FAKE_LSP_SERVER_ID};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
    MaybeTlsStream, WebSocketStream,
};

#[path = "support/chat_worktree.rs"]
mod chat_worktree;
use chat_worktree::{add_linked_worktree, seed_chat, write_test_models, SESSION_ID, TEST_MODEL};

const WAIT: Duration = Duration::from_secs(8);
const STATE_KEY: &str = "test:opaque";
const STATE_VALUE: &str = "{  \"values\": [1,  2], \"label\": \"keep spaces\"  }";
/// The fixture's `web.allowedOrigins` entry, standing in for the Vite dev server.
const TRUSTED_ORIGIN: &str = "http://trusted.example:1430";
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Fixture {
    home: PathBuf,
    repo: PathBuf,
    handle: ServerHandle,
}

impl Fixture {
    async fn start(home: &Path) -> Result<Self> {
        Self::start_with(home, WebHeartbeat::default()).await
    }
    async fn start_with(home: &Path, heartbeat: WebHeartbeat) -> Result<Self> {
        let config = home.join("server-config");
        let data = home.join("server-data");
        let assets = home.join("assets");
        let repo = home.join("repo");
        for dir in [&config, &data, &assets] {
            fs::create_dir_all(dir)?;
        }
        fs::write(
            assets.join("index.html"),
            "<html>AXOME-WEB-INDEX-7751</html>",
        )?;
        fs::write(assets.join("app.js"), "window.axomeAsset = 7751;")?;
        fs::write(
            config.join("server.jsonc"),
            serde_json::json!({ "web": {
                "listen": "127.0.0.1:0",
                "assetsDir": assets,
                "allowedOrigins": [TRUSTED_ORIGIN],
            } })
            .to_string(),
        )?;
        write_test_models(&config)?;
        init_repo(&repo)?;
        let mut options = serve_dirs(&config, &data);
        options.web_heartbeat = heartbeat;
        let handle = serve(options).await?;
        Ok(Self {
            home: home.into(),
            repo,
            handle,
        })
    }
    fn addr(&self) -> SocketAddr {
        self.handle.web_addr.expect("enabled web listener")
    }
    fn folder(&self) -> String {
        self.repo.to_string_lossy().into_owned()
    }
    fn origin(&self) -> String {
        format!("http://{}", self.addr())
    }
    async fn local_client(&self) -> Result<axome_client::RemoteClient> {
        let dirs = serve_dirs(
            &self.home.join("server-config"),
            &self.home.join("server-data"),
        )
        .dirs;
        let service = axome_client::local::discover(&dirs)?;
        Ok(axome_client::local::connect(&dirs, &service).await?)
    }
    async fn control(&self) -> Result<(Socket, String)> {
        let mut ws = connect(self.addr(), "/ws", Some(&self.origin())).await?;
        ws.send(Message::Text(json!({"hello":{}}).to_string().into()))
            .await?;
        let ready = next_text(&mut ws)
            .await
            .context("hello awaiting first frame")?;
        let connection = ready["ready"]["connection_id"]
            .as_str()
            .with_context(|| format!("ready lacked connection_id: {ready}"))?
            .to_owned();
        Ok((ws, connection))
    }
    async fn stream(&self, id: &str, open: Open) -> Result<Socket> {
        let mut ws = connect(
            self.addr(),
            &format!("/ws/stream?connection_id={id}"),
            Some(&self.origin()),
        )
        .await?;
        ws.send(Message::Binary(
            serde_json::to_vec(&Routed { host: None, open })?.into(),
        ))
        .await?;
        Ok(ws)
    }
    async fn attach_shell(&self, connection: &str, run: &str, cursor: PtyCursor) -> Result<Socket> {
        self.stream(
            connection,
            Open::Pty {
                run_id: run.into(),
                folder_path: self.folder(),
                terminal: PtyKind::Shell { preset: None },
                cursor,
            },
        )
        .await
    }
    async fn open_shell(&self, connection: &str, run: &str) -> Result<(Socket, PtyCursor)> {
        let mut cursor = PtyCursor::default();
        let mut pty = self.attach_shell(connection, run, cursor).await?;
        pty_synced(&mut pty, &mut cursor).await?;
        raw(
            &mut pty,
            b"stty -echo; printf '%s%s\\n' 'ECHO-' 'OFF-3310'\n",
        )
        .await?;
        pty_until(&mut pty, &mut cursor, b"ECHO-OFF-3310").await?;
        Ok((pty, cursor))
    }
}

fn ws_request(
    addr: SocketAddr,
    route: &str,
    origin: Option<&str>,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>> {
    let mut request = format!("ws://{addr}{route}").into_client_request()?;
    if let Some(origin) = origin {
        request.headers_mut().insert("Origin", origin.parse()?);
    }
    Ok(request)
}
async fn connect(addr: SocketAddr, route: &str, origin: Option<&str>) -> Result<Socket> {
    Ok(
        timeout(WAIT, connect_async(ws_request(addr, route, origin)?))
            .await
            .context("websocket handshake timed out")??
            .0,
    )
}
async fn rejected(addr: SocketAddr, route: &str, origin: Option<&str>, code: u16) -> Result<()> {
    rejected_request(ws_request(addr, route, origin)?, code).await
}
async fn rejected_request(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
    code: u16,
) -> Result<()> {
    let err = timeout(WAIT, connect_async(request))
        .await
        .context("websocket rejection timed out")?
        .expect_err("unexpected websocket upgrade");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(response) => {
            assert_eq!(response.status().as_u16(), code)
        }
        other => bail!("expected HTTP {code}, got {other}"),
    }
    Ok(())
}
async fn wait_stream_refused(addr: SocketAddr, id: &str) -> Result<()> {
    let route = format!("/ws/stream?connection_id={id}");
    timeout(WAIT, async {
        loop {
            let request = ws_request(addr, &route, Some(&format!("http://{addr}")))?;
            match connect_async(request).await {
                Err(tokio_tungstenite::tungstenite::Error::Http(response))
                    if response.status().as_u16() == 403 =>
                {
                    return Ok::<(), anyhow::Error>(());
                }
                Ok((mut socket, _)) => {
                    socket.close(None).await?;
                }
                Err(other) => bail!("stream handshake failed unexpectedly: {other}"),
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("disconnected control retained stream admission")?
}
async fn wait_socket_end(ws: &mut Socket) -> Result<()> {
    timeout(WAIT, async {
        while let Some(Ok(message)) = ws.next().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    })
    .await
    .context("socket did not close")
}
async fn next_message(ws: &mut Socket) -> Result<Message> {
    timeout(WAIT, async {
        loop {
            match ws.next().await.context("websocket ended without frame")?? {
                Message::Ping(_) | Message::Pong(_) => continue,
                message => return Ok(message),
            }
        }
    })
    .await
    .context("websocket frame timed out")?
}
async fn next_text(ws: &mut Socket) -> Result<Value> {
    loop {
        match next_message(ws).await? {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text)?;
                if let Some(ping) = value.get("ping") {
                    ws.send(Message::Text(json!({"pong": ping}).to_string().into()))
                        .await?;
                } else {
                    return Ok(value);
                }
            }
            other => bail!("expected control text: {other:?}"),
        }
    }
}
async fn next_tagged<T: serde::de::DeserializeOwned>(ws: &mut Socket) -> Result<Tagged<T>> {
    match next_message(ws).await? {
        Message::Binary(bytes) if bytes.first() == Some(&0) => {
            Ok(Tagged::Json(serde_json::from_slice(&bytes[1..])?))
        }
        Message::Binary(bytes) if bytes.first() == Some(&1) => Ok(Tagged::Raw(bytes[1..].to_vec())),
        other => bail!("unexpected stream frame: {other:?}"),
    }
}
#[derive(Debug)]
enum Tagged<T> {
    Json(T),
    Raw(Vec<u8>),
}
trait CheckedWire<T> {
    fn checked(self) -> Result<T>;
}
impl<T> CheckedWire<T> for std::result::Result<T, WireError> {
    fn checked(self) -> Result<T> {
        self.map_err(|error| anyhow::anyhow!("{error:?}"))
    }
}
async fn raw(ws: &mut Socket, bytes: &[u8]) -> Result<()> {
    let mut body = Vec::with_capacity(bytes.len() + 1);
    body.push(1);
    body.extend_from_slice(bytes);
    ws.send(Message::Binary(body.into())).await?;
    Ok(())
}
async fn next_reply(ws: &mut Socket) -> Result<Value> {
    loop {
        let value = next_text(ws).await?;
        if value.get("event").is_none() {
            return Ok(value);
        }
    }
}
async fn rpc(ws: &mut Socket, id: u64, request: Request) -> Result<Response> {
    ws.send(request_frame(id, request)).await?;
    let value = timeout(WAIT, next_reply(ws))
        .await
        .context("RPC timed out")??;
    assert_eq!(value["id"], id, "response correlation failed: {value}");
    Ok(serde_json::from_value(value["response"].clone())?)
}
async fn success(ws: &mut Socket, id: u64, request: Request) -> Result<Reply> {
    rpc(ws, id, request)
        .await?
        .map_err(|e| anyhow::anyhow!("RPC failed: {e:?}"))
}
async fn http(addr: SocketAddr, route: &str) -> Result<String> {
    http_with_host(addr, route, &addr.to_string()).await
}
async fn http_with_host(addr: SocketAddr, route: &str, host: &str) -> Result<String> {
    let mut socket = TcpStream::connect(addr).await?;
    socket
        .write_all(
            format!("GET {route} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await?;
    let mut response = Vec::new();
    timeout(WAIT, socket.read_to_end(&mut response)).await??;
    Ok(String::from_utf8(response)?)
}

/// The daemon must refuse this first control frame with a bare close.
async fn rejects_first_frame(f: &Fixture, first: Message, code: u16) -> Result<()> {
    let mut ws = connect(f.addr(), "/ws", Some(&f.origin())).await?;
    ws.send(first).await?;
    match next_message(&mut ws).await? {
        Message::Close(Some(frame)) => assert_eq!(u16::from(frame.code), code),
        other => bail!("invalid first control frame was answered with {other:?}"),
    }
    Ok(())
}

fn terminal_start(f: &Fixture, run: &str) -> Request {
    Request::ShellStart {
        run_id: run.into(),
        folder_path: f.folder(),
        preset: None,
        cols: 80,
        rows: 24,
    }
}
fn task_start(f: &Fixture, run: &str) -> Request {
    Request::TasksStart {
        run_id: run.into(),
        folder_path: f.folder(),
        task_id: "once".into(),
        active_file_path: None,
        cols: 80,
        rows: 24,
    }
}

async fn shell_pid(pty: &mut Socket, cursor: &mut PtyCursor) -> Result<u32> {
    raw(pty, b"printf 'SHELL-PID-%s-END\\n' \"$$\"\n").await?;
    let output = pty_until(pty, cursor, b"-END").await?;
    Ok(String::from_utf8_lossy(&output)
        .split_once("SHELL-PID-")
        .context("PID marker missing")?
        .1
        .split_once("-END")
        .context("PID suffix missing")?
        .0
        .parse()?)
}
fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}
async fn wait_exit(pid: u32, what: &str) -> Result<()> {
    timeout(WAIT, async {
        while alive(pid) {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .with_context(|| format!("{what} PID {pid} survived"))
}

async fn event(ws: &mut Socket, kind: &str) -> Result<Value> {
    timeout(WAIT, async {
        loop {
            let frame = next_text(ws).await?;
            if frame["event"]["event"]["kind"] == kind {
                assert_eq!(frame["event"]["type"], "host");
                assert!(frame["event"].get("host").is_none());
                return Ok(frame["event"]["event"]["payload"].clone());
            }
        }
    })
    .await
    .context("event absent")?
}
fn request_frame(id: u64, request: Request) -> Message {
    Message::Text(json!({"id": id, "request": request}).to_string().into())
}
async fn put_state(ws: &mut Socket, id: u64, key: &str, value: &str) -> Result<()> {
    success(
        ws,
        id,
        Request::AppStatePut {
            key: key.into(),
            value_json: value.into(),
        },
    )
    .await?
    .app_state_put()
    .checked()
}
async fn get_state(ws: &mut Socket, id: u64, key: &str) -> Result<Option<String>> {
    success(ws, id, Request::AppStateGet { key: key.into() })
        .await?
        .app_state_get()
        .checked()
}

async fn startup_and_policy(f: &Fixture) -> Result<()> {
    assert!(http(f.addr(), "/").await?.contains("AXOME-WEB-INDEX-7751"));
    assert!(http(f.addr(), "/app.js")
        .await?
        .contains("window.axomeAsset = 7751"));
    assert!(http(f.addr(), "/workspace/deep/link")
        .await?
        .contains("AXOME-WEB-INDEX-7751"));
    // DNS rebinding: the browser sends a matching Host and Origin to loopback.
    let mut rebound = ws_request(f.addr(), "/ws", Some("http://evil.example"))?;
    rebound
        .headers_mut()
        .insert("Host", "evil.example".parse()?);
    rejected_request(rebound, 403).await?;
    assert!(http_with_host(f.addr(), "/", "evil.example")
        .await?
        .starts_with("HTTP/1.1 403"));

    let (mut owner, id) = f.control().await?;
    let stream_route = format!("/ws/stream?connection_id={id}");
    for origin in [
        None,
        Some("null"),
        Some("https://foreign.example"),
        Some("not-an-origin"),
        Some("http://trusted.example"),
        Some("https://trusted.example:1430"),
    ] {
        rejected(f.addr(), "/ws", origin, 403).await?;
        rejected(f.addr(), &stream_route, origin, 403).await?;
    }
    connect(f.addr(), "/ws", Some(TRUSTED_ORIGIN)).await?;
    connect(f.addr(), &stream_route, Some(TRUSTED_ORIGIN)).await?;
    rejects_first_frame(
        f,
        Message::Text(r#"{"hello":{"unexpected":1}}"#.into()),
        1008,
    )
    .await?;
    assert!(matches!(
        rpc(
            &mut owner,
            30,
            Request::Pair {
                token: "unused".into(),
                name: "browser".into(),
                join: false
            }
        )
        .await?,
        Err(WireError::InvalidArgument { .. })
    ));
    rejected(
        f.addr(),
        "/ws/stream?connection_id=unknown",
        Some(&f.origin()),
        403,
    )
    .await?;
    let mut control = f.control().await?.0;
    control
        .send(Message::Binary(b"binary-control".to_vec().into()))
        .await?;
    match next_message(&mut control).await? {
        Message::Close(Some(frame)) => assert_eq!(u16::from(frame.code), 1008),
        other => bail!("binary control did not close with 1008: {other:?}"),
    }
    for open in [Open::Events, Open::Rpc(Request::AppRuntimeInfo {})] {
        let mut ws = f.stream(&id, open).await?;
        match next_message(&mut ws).await? {
            Message::Close(Some(frame)) => assert_eq!(u16::from(frame.code), 1008),
            other => bail!("unsupported Open did not close with 1008: {other:?}"),
        }
    }
    let mut ws = connect(f.addr(), &stream_route, Some(&f.origin())).await?;
    ws.send(Message::Binary(vec![b'x'; 70 * 1024].into()))
        .await?;
    match next_message(&mut ws).await? {
        Message::Close(Some(frame)) => assert_eq!(u16::from(frame.code), 1009),
        other => bail!("oversized Open did not close with 1009: {other:?}"),
    }
    let mut unopened = connect(f.addr(), &stream_route, Some(&f.origin())).await?;
    owner.close(None).await?;
    wait_stream_refused(f.addr(), &id).await?;
    // A dispatched Open would send a typed error for the relative folder path.
    let open = Open::Chat {
        attach_id: "late-attachment".into(),
        folder_path: "relative-path".into(),
        session_id: "unused".into(),
    };
    let _ = unopened
        .send(Message::Binary(
            serde_json::to_vec(&Routed { host: None, open })?.into(),
        ))
        .await;
    match timeout(WAIT, unopened.next()).await? {
        None | Some(Ok(Message::Close(_)) | Err(_)) => {}
        other => bail!("retired control dispatched a stream open: {other:?}"),
    }
    Ok(())
}

/// The web page is never a client on this computer, whatever origin it has.
async fn local_only_rows_refuse_the_web(f: &Fixture) -> Result<()> {
    let (mut ws, _) = f.control().await?;
    for (id, request) in (1..).zip(support::local_only_requests()) {
        let response = rpc(&mut ws, id, request.clone()).await?;
        assert!(
            matches!(&response, Err(WireError::Unauthorized { message }) if message == "only available to clients on this computer"),
            "{request:?}: {response:?}"
        );
    }
    // The same socket still serves the rows the page may call.
    put_state(&mut ws, 100, STATE_KEY, STATE_VALUE).await?;
    ws.close(None).await?;
    Ok(())
}

async fn disconnect_during_task_start(f: &Fixture) -> Result<()> {
    let run = "web-delayed-task";
    let tasks = f.repo.join(".axome/tasks.jsonc");
    let counter = f.repo.join("delayed-counter");
    let (mut stalled, reached) =
        StalledTask::new(tasks.clone(), "printf x >> delayed-counter; exec sleep 30")?;
    let (mut control, id) = f.control().await?;
    control.send(request_frame(100, task_start(f, run))).await?;
    timeout(WAIT, reached)
        .await
        .context("task start did not reach gated config read")??;
    let quick = timeout(
        Duration::from_secs(2),
        get_state(&mut control, 101, STATE_KEY),
    )
    .await
    .context("independent RPC on the same control blocked by start")??;
    assert_eq!(quick.as_deref(), Some(STATE_VALUE));

    control.close(None).await?;
    wait_stream_refused(f.addr(), &id).await?;
    stalled.unblock()?;
    let (mut replacement, new_id) = f.control().await?;
    timeout(WAIT, async {
        loop {
            if run_status(&mut replacement, run).await? && counter.is_file() {
                return Ok::<(), anyhow::Error>(());
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("disconnected start never published a retained run")??;

    // Smoke-test the browser's task stream on the run that finished starting.
    let mut cursor = PtyCursor::default();
    let mut stream = f
        .stream(
            &new_id,
            Open::Pty {
                run_id: run.into(),
                folder_path: f.folder(),
                terminal: PtyKind::Task {
                    task_id: "once".into(),
                },
                cursor,
            },
        )
        .await?;
    pty_synced(&mut stream, &mut cursor).await?;
    success(
        &mut replacement,
        102,
        Request::TerminalAction {
            terminal: PtyKind::Task {
                task_id: "once".into(),
            },
            action: TerminalAction::Close,
            run_id: run.into(),
            folder_path: f.folder(),
        },
    )
    .await?
    .terminal_action()
    .checked()?;
    assert_eq!(fs::read(counter)?, b"x");
    fs::remove_file(tasks)?;
    Ok(())
}

async fn events_and_correlation(f: &Fixture) -> Result<()> {
    let (mut first, _) = f.control().await?;
    let (mut second, _) = f.control().await?;
    put_state(&mut first, 1, STATE_KEY, STATE_VALUE).await?;
    assert_eq!(
        get_state(&mut second, 2, STATE_KEY).await?.as_deref(),
        Some(STATE_VALUE)
    );
    first.send(request_frame(10, Request::ChatsList {})).await?;
    first
        .send(request_frame(
            11,
            Request::AppStateGet {
                key: STATE_KEY.into(),
            },
        ))
        .await?;
    let mut replies = std::collections::HashMap::new();
    while replies.len() < 2 {
        let response = next_text(&mut first).await?;
        if let Some(id) = response["id"].as_u64() {
            replies.insert(id, response["response"].clone());
        }
    }
    assert!(serde_json::from_value::<Response>(
        replies.remove(&10).context("missing chats reply")?
    )?
    .unwrap()
    .chats_list()
    .checked()?
    .chats
    .is_empty());
    assert_eq!(
        serde_json::from_value::<Response>(replies.remove(&11).context("missing state reply")?)?
            .unwrap()
            .app_state_get()
            .checked()?
            .as_deref(),
        Some(STATE_VALUE)
    );
    let folder = f.folder();
    let other = f.home.join("other-repo");
    fs::create_dir_all(&other)?;
    success(
        &mut first,
        12,
        Request::FolderClaim {
            folder_path: folder.clone(),
        },
    )
    .await?
    .folder_claim()
    .checked()?;
    success(
        &mut second,
        13,
        Request::FolderClaim {
            folder_path: other.to_string_lossy().into_owned(),
        },
    )
    .await?
    .folder_claim()
    .checked()?;
    // Folder-scoped notifications must not leak across independent claims.
    success(
        &mut first,
        15,
        Request::FilesWatchDirs {
            project_path: folder.clone(),
            dirs: vec![String::new()],
        },
    )
    .await?
    .files_watch_dirs()
    .checked()?;
    success(
        &mut second,
        16,
        Request::FilesWatchDirs {
            project_path: other.to_string_lossy().into_owned(),
            dirs: vec![String::new()],
        },
    )
    .await?
    .files_watch_dirs()
    .checked()?;
    fs::write(f.repo.join("web-watch.txt"), "changed")?;
    let changed = event(&mut first, "files_changed").await?;
    assert_eq!(changed["folder_path"], folder);
    let foreign = timeout(Duration::from_millis(500), async {
        loop {
            let frame = next_text(&mut second).await?;
            if frame["event"]["event"]["kind"] == "files_changed"
                && frame["event"]["event"]["payload"]["folder_path"] == folder
            {
                return Ok::<(), anyhow::Error>(());
            }
        }
    })
    .await;
    assert!(foreign.is_err(), "foreign control received folder event");
    fs::write(other.join("other-watch.txt"), "changed")?;
    let changed = event(&mut second, "files_changed").await?;
    assert_eq!(changed["folder_path"], other.to_string_lossy().as_ref());
    let foreign = timeout(Duration::from_millis(500), async {
        loop {
            let frame = next_text(&mut first).await?;
            if frame["event"]["event"]["kind"] == "files_changed"
                && frame["event"]["event"]["payload"]["folder_path"]
                    == other.to_string_lossy().as_ref()
            {
                return Ok::<(), anyhow::Error>(());
            }
        }
    })
    .await;
    assert!(
        foreign.is_err(),
        "first control received second folder's event"
    );
    Ok(())
}

enum PtyFrame {
    Reset,
    Output(Vec<u8>),
    Event(PtyEvent),
}

async fn pty_frame(ws: &mut Socket, cursor: &mut PtyCursor) -> Result<PtyFrame> {
    match next_tagged::<PtyDown>(ws).await? {
        Tagged::Raw(bytes) => {
            if bytes.len() < 8 {
                bail!("short PTY offset");
            }
            let offset = u64::from_be_bytes(bytes[..8].try_into()?);
            assert_eq!(offset, cursor.output_offset, "PTY cursor discontinuity");
            cursor.output_offset += (bytes.len() - 8) as u64;
            Ok(PtyFrame::Output(bytes[8..].to_vec()))
        }
        Tagged::Json(PtyDown::Event { sequence, event }) => {
            if !matches!(event, PtyEvent::Synced { .. }) {
                cursor.event_sequence = cursor.event_sequence.max(sequence);
            }
            Ok(PtyFrame::Event(event))
        }
        Tagged::Json(PtyDown::Reset {
            cursor: next,
            lost_bytes,
        }) => {
            anyhow::ensure!(
                lost_bytes == 0,
                "unexpected PTY history gap of {lost_bytes} bytes"
            );
            assert!(next.incarnation.is_some());
            *cursor = next;
            Ok(PtyFrame::Reset)
        }
        Tagged::Json(PtyDown::Closed { error }) => bail!("PTY attachment rejected: {error:?}"),
    }
}
// Opening the socket does not install the attachment. Wait before writing input.
async fn pty_synced(ws: &mut Socket, cursor: &mut PtyCursor) -> Result<Vec<u8>> {
    timeout(WAIT, async {
        let mut replay = Vec::new();
        loop {
            match pty_frame(ws, cursor).await? {
                PtyFrame::Output(bytes) => replay.extend(bytes),
                PtyFrame::Event(PtyEvent::Synced { .. }) => return Ok(replay),
                PtyFrame::Event(_) | PtyFrame::Reset => {}
            }
        }
    })
    .await
    .context("PTY did not acknowledge replay")?
}

async fn pty_until(ws: &mut Socket, cursor: &mut PtyCursor, marker: &[u8]) -> Result<Vec<u8>> {
    timeout(WAIT, async {
        let mut bytes = Vec::new();
        loop {
            if let PtyFrame::Output(chunk) = pty_frame(ws, cursor).await? {
                bytes.extend(chunk);
                if bytes.windows(marker.len()).any(|part| part == marker) {
                    return Ok(bytes);
                }
            }
        }
    })
    .await
    .context("PTY output timed out")?
}
async fn run_status(ws: &mut Socket, run_id: &str) -> Result<bool> {
    Ok(success(
        ws,
        70,
        Request::RunStatus {
            run_id: run_id.into(),
        },
    )
    .await?
    .run_status()
    .checked()?
    .live)
}
async fn terminal_resumes_after_control_loss(f: &Fixture) -> Result<()> {
    let run = "web-terminal-retained";
    let (mut control, id) = f.control().await?;
    success(&mut control, 1, terminal_start(f, run))
        .await?
        .shell_start()
        .checked()?;
    let (mut pty, mut cursor) = f.open_shell(&id, run).await?;
    let pid = shell_pid(&mut pty, &mut cursor).await?;
    control.close(None).await?;
    wait_stream_refused(f.addr(), &id).await?;
    wait_socket_end(&mut pty)
        .await
        .context("old attachment was not detached")?;
    let (mut replacement, new_id) = f.control().await?;
    assert!(
        run_status(&mut replacement, run).await?,
        "control loss killed retained PTY"
    );
    let mut resumed = f.attach_shell(&new_id, run, cursor).await?;
    let mut output = pty_synced(&mut resumed, &mut cursor).await?;
    raw(
        &mut resumed,
        b"printf 'WEB-RESUMED-%s-MARK-2188\\n' \"$$\"\n",
    )
    .await?;
    output.extend(pty_until(&mut resumed, &mut cursor, b"MARK-2188").await?);
    let text = String::from_utf8_lossy(&output);
    assert!(
        text.contains(&format!("WEB-RESUMED-{pid}-MARK-2188")),
        "PTY PID changed: {text}"
    );
    assert!(
        !text.contains("SHELL-PID-"),
        "cursor replay duplicated consumed output"
    );
    success(
        &mut replacement,
        2,
        Request::TerminalAction {
            terminal: PtyKind::Shell { preset: None },
            action: TerminalAction::Close,
            run_id: run.into(),
            folder_path: f.folder(),
        },
    )
    .await?
    .terminal_action()
    .checked()?;
    assert!(!run_status(&mut replacement, run).await?);
    wait_exit(pid, "explicitly stopped terminal").await?;
    Ok(())
}

async fn lsp_event(ws: &mut Socket) -> Result<LspEvent> {
    match next_tagged::<LspDown>(ws).await? {
        Tagged::Json(LspDown::Event { event }) => Ok(event),
        _ => bail!("expected LSP event"),
    }
}
async fn lsp_ownership(f: &Fixture) -> Result<()> {
    enable_fake_lsp(&f.repo)?;
    let (mut owner, id) = f.control().await?;
    let (mut other, _) = f.control().await?;
    let pty_run = "web-lsp-surviving-pty";
    success(&mut owner, 1, terminal_start(f, pty_run))
        .await?
        .shell_start()
        .checked()?;
    let session = "web-lsp-owned";
    let mut stream = f
        .stream(
            &id,
            Open::Lsp {
                session_id: session.into(),
            },
        )
        .await?;
    assert!(matches!(
        next_tagged::<LspDown>(&mut stream).await?,
        Tagged::Json(LspDown::Ready)
    ));
    let start = |session: &str| Request::LspStart {
        session_id: session.into(),
        folder_path: f.folder(),
        server_definition_id: FAKE_LSP_SERVER_ID.into(),
        root_path: f.folder(),
    };
    assert!(matches!(
        rpc(&mut other, 1, start(session)).await?,
        Err(WireError::InvalidArgument { .. })
    ));
    success(&mut owner, 2, start(session))
        .await?
        .lsp_start()
        .checked()?;
    let pid = match lsp_event(&mut stream).await? {
        LspEvent::Started { pid: Some(pid), .. } => pid,
        other => bail!("missing LSP PID: {other:?}"),
    };
    assert!(alive(pid));
    owner.close(None).await?;
    wait_exit(pid, "LSP after control loss").await?;
    let (mut replacement, new_id) = f.control().await?;
    assert!(
        run_status(&mut replacement, pty_run).await?,
        "LSP teardown killed simultaneously running PTY"
    );
    let mut fresh = f
        .stream(
            &new_id,
            Open::Lsp {
                session_id: session.into(),
            },
        )
        .await?;
    assert!(matches!(
        next_tagged::<LspDown>(&mut fresh).await?,
        Tagged::Json(LspDown::Ready)
    ));
    success(&mut replacement, 3, start(session))
        .await?
        .lsp_start()
        .checked()?;
    let new_pid = match lsp_event(&mut fresh).await? {
        LspEvent::Started { pid: Some(pid), .. } => pid,
        other => bail!("replacement LSP PID missing: {other:?}"),
    };
    drop(stream);
    sleep(Duration::from_millis(100)).await;
    assert!(alive(new_pid), "stale lease killed replacement");
    success(
        &mut replacement,
        4,
        Request::LspStop {
            session_id: session.into(),
        },
    )
    .await?
    .lsp_stop()
    .checked()?;
    wait_exit(new_pid, "replacement LSP after stop").await?;
    success(
        &mut replacement,
        5,
        Request::TerminalAction {
            terminal: PtyKind::Shell { preset: None },
            action: TerminalAction::Close,
            run_id: pty_run.into(),
            folder_path: f.folder(),
        },
    )
    .await?
    .terminal_action()
    .checked()?;
    Ok(())
}

fn process_read_chars() -> Result<u64> {
    let io = fs::read_to_string("/proc/self/io")?;
    let value = io
        .lines()
        .find_map(|line| line.strip_prefix("rchar:"))
        .context("Linux process read counter missing")?;
    Ok(value.trim().parse()?)
}
async fn file_read_and_shutdown(f: Fixture) -> Result<()> {
    let (mut control, id) = f.control().await?;
    let file = f.repo.join("stream.bin");
    let bytes = [0, 1, 128, 255];
    fs::write(&file, bytes)?;
    let stat = Request::FileStat {
        project_path: f.folder(),
        file_path: "stream.bin".into(),
    };
    let open = |version| Open::FileRead {
        project_path: f.folder(),
        file_path: "stream.bin".into(),
        version,
    };
    let version = success(&mut control, 1, stat.clone())
        .await?
        .file_stat()
        .checked()?
        .version;
    // QUIC covers multi-chunk assembly; here check both WebSocket frame tags.
    let mut stream = f.stream(&id, open(version.clone())).await?;
    assert!(matches!(
        next_tagged::<FileReadDown>(&mut stream).await?,
        Tagged::Raw(chunk) if chunk == bytes
    ));
    let digest = hex::encode(Sha256::digest(bytes));
    match next_tagged::<FileReadDown>(&mut stream).await? {
        Tagged::Json(FileReadDown::Complete { version }) => assert_eq!(version, digest),
        other => bail!("expected FileRead completion: {other:?}"),
    }

    fs::write(f.home.join("outside.bin"), bytes)?;
    let mut escaped = f
        .stream(
            &id,
            Open::FileRead {
                project_path: f.folder(),
                file_path: "../outside.bin".into(),
                version,
            },
        )
        .await?;
    assert!(matches!(
        next_tagged::<FileReadDown>(&mut escaped).await?,
        Tagged::Json(FileReadDown::Error {
            error: WireError::InvalidArgument { .. } | WireError::NotFound { .. }
        })
    ));
    fs::File::create(&file)?.set_len(128 * 1024 * 1024)?;
    let version = success(&mut control, 2, stat)
        .await?
        .file_stat()
        .checked()?
        .version;
    let read_before_cancel = process_read_chars()?;
    let mut cancelled = f.stream(&id, open(version.clone())).await?;
    assert!(matches!(
        next_tagged::<FileReadDown>(&mut cancelled).await?,
        Tagged::Raw(_)
    ));
    cancelled.close(None).await?;
    let _ = timeout(WAIT, cancelled.next())
        .await
        .context("file producer did not notice close")?;
    sleep(Duration::from_millis(500)).await;
    assert!(
        process_read_chars()?.saturating_sub(read_before_cancel) < 64 * 1024 * 1024,
        "closed file stream continued reading the full 128 MiB file"
    );
    let run_id = "web-shutdown-terminal";
    success(&mut control, 3, terminal_start(&f, run_id))
        .await?
        .shell_start()
        .checked()?;
    let (mut active, mut cursor) = f.open_shell(&id, run_id).await?;
    let pid = shell_pid(&mut active, &mut cursor).await?;
    let mut stalled = f.stream(&id, open(version)).await?;
    assert!(matches!(
        next_tagged::<FileReadDown>(&mut stalled).await?,
        Tagged::Raw(_)
    ));
    // Stop draining a 128 MiB stream so shutdown interrupts socket backpressure.
    sleep(Duration::from_millis(500)).await;
    timeout(WAIT, f.handle.shutdown())
        .await
        .context("shutdown held open WS upgrade tasks")?;
    wait_exit(pid, "PTY after shutdown").await?;
    wait_socket_end(&mut active).await?;
    Ok(())
}

async fn pong(ws: &mut Socket, ping: &Value) -> Result<()> {
    ws.send(Message::Text(json!({"pong": ping}).to_string().into()))
        .await?;
    Ok(())
}

/// Runs on its own server: at the real 10 s interval the contract would take most of a
/// minute, and at this one every other scenario's sockets would have to answer pings.
async fn heartbeat_liveness(home: &Path) -> Result<()> {
    let f = Fixture::start_with(
        &home.join("heartbeat"),
        WebHeartbeat {
            interval: Duration::from_millis(200),
            pong_deadline: Duration::from_secs(1),
        },
    )
    .await?;
    let (mut healthy, _) = f.control().await?;
    let (mut silent, id) = f.control().await?;
    timeout(WAIT, async {
        let silent_dropped = async {
            while let Some(message) = silent.next().await {
                if matches!(message?, Message::Close(_)) {
                    break;
                }
            }
            wait_stream_refused(f.addr(), &id).await
        };
        tokio::pin!(silent_dropped);
        // The healthy client keeps answering while the silent one expires, and beyond.
        let (mut dropped, mut acknowledged) = (false, 0);
        while !dropped || acknowledged < 4 {
            tokio::select! {
                result = &mut silent_dropped, if !dropped => {
                    result?;
                    dropped = true;
                }
                message = healthy.next() => {
                    if let Message::Text(text) = message.context("healthy control closed")?? {
                        let value: Value = serde_json::from_str(&text)?;
                        if let Some(ping) = value.get("ping") {
                            pong(&mut healthy, ping).await?;
                            acknowledged += 1;
                        }
                    }
                }
            }
        }
        healthy
            .send(request_frame(1, Request::ChatsList {}))
            .await?;
        loop {
            let value = next_text(&mut healthy).await?;
            if let Some(ping) = value.get("ping") {
                pong(&mut healthy, ping).await?;
            } else if value.get("event").is_none() {
                assert_eq!(value["id"], 1, "response correlation failed: {value}");
                let response: Response = serde_json::from_value(value["response"].clone())?;
                response.map_err(|e| anyhow::anyhow!("RPC failed: {e:?}"))?;
                break;
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("unacknowledged heartbeat did not expire within its deadline")??;
    healthy.close(None).await?;
    f.handle.shutdown().await;
    Ok(())
}

async fn global_active_work(f: &Fixture) -> Result<()> {
    let (mut client_a, _) = f.control().await?;
    let snapshot = success(&mut client_a, 3, Request::ActiveWorkList {})
        .await?
        .active_work_list()
        .checked()?;
    assert!(snapshot.chats.is_empty());

    client_a.close(None).await?;
    Ok(())
}

async fn multi_client_pty_and_chat_fanout(f: &Fixture) -> Result<()> {
    let (mut client_a, conn_a) = f.control().await?;
    let (mut client_b, conn_b) = f.control().await?;
    assert_ne!(conn_a, conn_b, "concurrent controls shared a connection id");

    // Both controls bind independent data sockets to the same run.
    let run_id = "web-multi-client-pty";
    success(&mut client_a, 1, terminal_start(f, run_id))
        .await?
        .shell_start()
        .checked()?;

    let (mut pty_a, mut cursor_a) = f.open_shell(&conn_a, run_id).await?;
    // Client B's scrollback includes output produced before it attached.
    raw(&mut pty_a, b"printf 'SCROLLBACK-4411\\n'\n").await?;
    pty_until(&mut pty_a, &mut cursor_a, b"SCROLLBACK-4411").await?;
    let mut cursor_b = PtyCursor::default();
    let mut pty_b = f.attach_shell(&conn_b, run_id, cursor_b).await?;
    let replay = pty_synced(&mut pty_b, &mut cursor_b).await?;
    assert!(String::from_utf8_lossy(&replay).contains("SCROLLBACK-4411"));

    // Client B writes and resizes; both A and B receive the live output.
    let resize_frame = {
        let mut frame = vec![0u8];
        frame.extend_from_slice(&serde_json::to_vec(&PtyUp::Resize {
            cols: 100,
            rows: 30,
        })?);
        frame
    };
    pty_b.send(Message::Binary(resize_frame.into())).await?;
    raw(&mut pty_b, b"printf 'BOTH-LIVE-4412\\n'\n").await?;
    pty_until(&mut pty_a, &mut cursor_a, b"BOTH-LIVE-4412").await?;
    pty_until(&mut pty_b, &mut cursor_b, b"BOTH-LIVE-4412").await?;

    // Disconnect client A's PTY stream; client B must keep receiving live output.
    pty_a.close(None).await?;
    raw(&mut pty_b, b"printf 'AFTER-A-LEFT-4413\\n'\n").await?;
    pty_until(&mut pty_b, &mut cursor_b, b"AFTER-A-LEFT-4413").await?;

    pty_b.close(None).await?;
    success(
        &mut client_b,
        1,
        Request::TerminalAction {
            terminal: PtyKind::Shell { preset: None },
            action: TerminalAction::Close,
            run_id: run_id.into(),
            folder_path: f.folder(),
        },
    )
    .await?
    .terminal_action()
    .checked()?;

    // Both clients can also attach to one chat session without eviction.
    let session_id = success(
        &mut client_a,
        2,
        Request::ChatCreate {
            folder_path: f.folder(),
            model: TEST_MODEL.into(),
            thinking: axome_protocol::chat::ChatThinking::Off,
            service_tier: axome_protocol::chat::ChatServiceTier::default(),
        },
    )
    .await?
    .chat_create()
    .checked()?;
    let mut chat_a = f
        .stream(
            &conn_a,
            Open::Chat {
                attach_id: "attach-a".into(),
                folder_path: f.folder(),
                session_id: session_id.clone(),
            },
        )
        .await?;
    let mut chat_b = f
        .stream(
            &conn_b,
            Open::Chat {
                attach_id: "attach-b".into(),
                folder_path: f.folder(),
                session_id: session_id.clone(),
            },
        )
        .await?;
    // Both streams receive their initial ChatDown::Event concurrently without evicting each other.
    let down_a = next_tagged::<ChatDown>(&mut chat_a).await?;
    let down_b = next_tagged::<ChatDown>(&mut chat_b).await?;
    assert!(
        matches!(down_a, Tagged::Json(ChatDown::Event { .. })),
        "client A did not receive chat event: {down_a:?}"
    );
    assert!(
        matches!(down_b, Tagged::Json(ChatDown::Event { .. })),
        "client B did not receive chat event: {down_b:?}"
    );
    chat_a.close(None).await?;
    chat_b.close(None).await?;

    client_a.close(None).await?;
    client_b.close(None).await?;
    Ok(())
}

#[test]
fn browser_closes_attached_chat_after_worktree_removal() -> Result<()> {
    let Some(home) = support::test_support::isolated(
        "web_transport::browser_closes_attached_chat_after_worktree_removal",
    ) else {
        return Ok(());
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let host = Fixture::start(&home.join("owning-host")).await?;
            let other = Fixture::start(&home.join("other-host")).await?;
            let result = browser_chat_worktree_scenario(&host, &other).await;
            host.handle.shutdown().await;
            other.handle.shutdown().await;
            result
        })
}

#[test]
fn web_control_reaches_another_machine() -> Result<()> {
    let Some(home) =
        support::test_support::isolated("web_transport::web_control_reaches_another_machine")
    else {
        return Ok(());
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let hub = Fixture::start(&home.join("hub")).await?;
            let machine = Fixture::start(&home.join("machine")).await?;
            let result = routed_control_scenario(&hub, &machine).await;
            hub.handle.shutdown().await;
            machine.handle.shutdown().await;
            result
        })
}

async fn routed_control_scenario(hub: &Fixture, machine: &Fixture) -> Result<()> {
    let link = machine
        .local_client()
        .await?
        .pairing_create(Some("127.0.0.1".into()), false)
        .await?;
    let id = hub
        .local_client()
        .await?
        .machine_pair(link, "B".into(), false)
        .await?
        .id;
    // A value only B holds proves B answered.
    let (mut direct, _) = machine.control().await?;
    put_state(&mut direct, 1, STATE_KEY, "held-by-b").await?;
    let (mut ws, _) = hub.control().await?;
    let routed = |request_id: u64, request: Request| {
        Message::Text(
            json!({"id": request_id, "host": id, "request": request})
                .to_string()
                .into(),
        )
    };
    ws.send(routed(
        1,
        Request::AppStateGet {
            key: STATE_KEY.into(),
        },
    ))
    .await?;
    let reply = timeout(WAIT, next_reply(&mut ws)).await??;
    assert_eq!(reply["id"], 1);
    let value = serde_json::from_value::<Response>(reply["response"].clone())?
        .checked()?
        .app_state_get()
        .checked()?;
    assert_eq!(value.as_deref(), Some("held-by-b"));
    // B's folder events arrive on the hub's control socket tagged with B.
    let folder = machine.folder();
    ws.send(routed(
        2,
        Request::FilesWatchDirs {
            project_path: folder.clone(),
            dirs: vec![String::new()],
        },
    ))
    .await?;
    let reply = timeout(WAIT, next_reply(&mut ws)).await??;
    assert_eq!(reply["id"], 2);
    serde_json::from_value::<Response>(reply["response"].clone())?
        .checked()?
        .files_watch_dirs()
        .checked()?;
    fs::write(machine.repo.join("routed-watch.txt"), "changed")?;
    timeout(WAIT, async {
        loop {
            let frame = next_text(&mut ws).await?;
            if frame["event"]["event"]["kind"] == "files_changed" {
                assert_eq!(frame["event"]["host"], id.as_str());
                assert_eq!(frame["event"]["event"]["payload"]["folder_path"], folder);
                return Ok::<_, anyhow::Error>(());
            }
        }
    })
    .await
    .context("forwarded event absent")??;
    Ok(())
}

async fn browser_chat_worktree_scenario(host: &Fixture, other: &Fixture) -> Result<()> {
    async fn attach(f: &Fixture, connection: &str, folder_path: &str) -> Result<Socket> {
        let mut chat = f
            .stream(
                connection,
                Open::Chat {
                    attach_id: "chat-view".into(),
                    folder_path: folder_path.into(),
                    session_id: SESSION_ID.into(),
                },
            )
            .await?;
        let attached = next_tagged::<ChatDown>(&mut chat).await?;
        assert!(
            matches!(&attached, Tagged::Json(ChatDown::Event { event })
                if matches!(&**event, ChatEvent::Snapshot { state } if !state.read_only && state.session_id == SESSION_ID)),
            "expected live chat snapshot, got {attached:?}"
        );
        Ok(chat)
    }

    async fn listed(ws: &mut Socket, id: u64) -> Result<bool> {
        Ok(success(ws, id, Request::ActiveWorkList {})
            .await?
            .active_work_list()
            .checked()?
            .chats
            .iter()
            .any(|row| row.session_id == SESSION_ID))
    }

    async fn close(ws: &mut Socket, chat: &mut Socket, id: u64, folder_path: String) -> Result<()> {
        success(
            ws,
            id,
            Request::ChatClose {
                folder_path,
                session_id: SESSION_ID.into(),
            },
        )
        .await?
        .chat_close()
        .checked()?;
        timeout(WAIT, async {
            loop {
                match next_tagged::<ChatDown>(chat).await? {
                    Tagged::Json(ChatDown::Event { event }) => {
                        if let ChatEvent::Closed { message, missing } = *event {
                            assert!(!missing);
                            assert_eq!(message, "Session closed");
                            return Ok(());
                        }
                    }
                    other => bail!("expected host chat close event, got {other:?}"),
                }
            }
        })
        .await
        .context("attached chat did not receive explicit close")?
    }

    let linked = host.home.join("linked");
    add_linked_worktree(&host.repo, &linked)?;
    for (f, folder) in [(host, linked.as_path()), (other, other.repo.as_path())] {
        seed_chat(
            &f.home.join("server-config"),
            &f.home.join("server-data"),
            folder,
        )?;
    }
    let folder = fs::canonicalize(&linked)?.to_str().unwrap().to_owned();
    let (mut control, connection) = host.control().await?;
    let (mut remover, _) = host.control().await?;
    let (mut other_control, other_connection) = other.control().await?;
    // The first inbox sweep may have filed either seeded journal under Done.
    for (ws, folder_path) in [
        (&mut control, folder.clone()),
        (&mut other_control, other.folder()),
    ] {
        success(
            ws,
            10,
            Request::ChatResume {
                folder_path,
                session_id: SESSION_ID.into(),
            },
        )
        .await?
        .chat_resume()
        .checked()?;
    }
    let mut chat = attach(host, &connection, &folder).await?;
    let mut other_chat = attach(other, &other_connection, &other.folder()).await?;

    // The worktree flow releases folder ownership but doesn't close chat streams.
    success(
        &mut control,
        1,
        Request::FolderRelease {
            folder_path: folder.clone(),
        },
    )
    .await?
    .folder_release()
    .checked()?;
    let removed = success(
        &mut remover,
        1,
        Request::GitWorktree {
            path: host.folder(),
            op: GitWorktreeOp::Remove {
                worktree_path: folder.clone(),
                force: false,
            },
        },
    )
    .await?
    .git_worktree()
    .checked()?;
    assert!(matches!(removed, GitWorktreeResult::Removed));
    assert!(!linked.exists());
    assert!(
        listed(&mut control, 2).await?,
        "removing the worktree stopped the chat"
    );

    close(&mut control, &mut chat, 3, folder).await?;
    assert!(
        !listed(&mut control, 4).await?,
        "the owning host still lists the closed chat"
    );
    assert!(
        listed(&mut other_control, 1).await?,
        "close affected another host's same-ID chat"
    );
    close(&mut other_control, &mut other_chat, 2, other.folder()).await
}

async fn run(home: &Path) -> Result<()> {
    let disabled_config = home.join("disabled-config");
    let disabled_data = home.join("disabled-data");
    fs::create_dir_all(&disabled_config)?;
    fs::create_dir_all(&disabled_data)?;
    let disabled = serve(serve_dirs(&disabled_config, &disabled_data)).await?;
    let startup_config = home.join("startup-config");
    let startup_data = home.join("startup-data");
    fs::create_dir_all(&startup_config)?;
    fs::create_dir_all(&startup_data)?;
    let options = || serve_dirs(&startup_config, &startup_data);
    let missing = home.join("missing-web-assets");
    let write_web = |web: serde_json::Value| {
        fs::write(
            startup_config.join("server.jsonc"),
            serde_json::json!({ "web": web }).to_string(),
        )
    };
    write_web(serde_json::json!({ "listen": "127.0.0.1:0", "assetsDir": missing }))?;
    fs::create_dir_all(home.join("assets"))?;
    fs::write(
        home.join("assets/index.html"),
        "<html>startup sentinel</html>",
    )?;
    assert!(
        serve(options()).await.is_err(),
        "missing web assets started successfully"
    );
    write_web(serde_json::json!({
        "listen": "127.0.0.1:0",
        "assetsDir": home.join("assets"),
        "allowedOrigins": ["http://127.0.0.1:1430/"],
    }))?;
    assert!(
        serve(options()).await.is_err(),
        "malformed allowed origin started successfully"
    );
    let occupied = TcpListener::bind("127.0.0.1:0")?;
    write_web(serde_json::json!({
        "listen": occupied.local_addr()?.to_string(),
        "assetsDir": home.join("assets"),
    }))?;
    assert!(
        serve(options()).await.is_err(),
        "occupied web bind started successfully"
    );
    drop(occupied);
    write_web(serde_json::json!({ "assetsDir": home.join("assets") }))?;
    let mut default_web_config = axome_server::config::load(&startup_config.join("server.jsonc"))?
        .web
        .context("default web configuration missing")?;
    assert!(
        default_web_config.listen.ip().is_loopback(),
        "default bind exposed non-loopback interface",
    );
    // Exercise the default interface without competing with a running daemon.
    default_web_config.listen.set_port(0);
    write_web(serde_json::json!({
        "listen": default_web_config.listen.to_string(),
        "assetsDir": default_web_config.assets_dir,
    }))?;
    let default_web = serve(options()).await?;
    assert!(
        default_web
            .web_addr
            .expect("default web listener missing")
            .ip()
            .is_loopback(),
        "default bind exposed non-loopback interface"
    );
    default_web.shutdown().await;
    write_web(serde_json::json!({ "listen": "0.0.0.0:0", "assetsDir": home.join("assets") }))?;
    let exposed = serve(options()).await?;
    assert!(
        exposed
            .web_addr
            .expect("explicit web bind missing")
            .ip()
            .is_unspecified(),
        "configured exposure was silently rewritten to loopback"
    );
    exposed.shutdown().await;
    assert_eq!(disabled.web_addr, None);
    disabled.shutdown().await;
    heartbeat_liveness(home)
        .await
        .context("scenario heartbeat_liveness")?;
    let f = Fixture::start(home).await?;
    startup_and_policy(&f)
        .await
        .context("scenario startup_and_policy")?;
    local_only_rows_refuse_the_web(&f)
        .await
        .context("scenario local_only_rows_refuse_the_web")?;
    events_and_correlation(&f)
        .await
        .context("scenario events_and_correlation")?;
    disconnect_during_task_start(&f)
        .await
        .context("scenario disconnect_during_task_start")?;
    terminal_resumes_after_control_loss(&f)
        .await
        .context("scenario terminal_resumes_after_control_loss")?;
    lsp_ownership(&f).await.context("scenario lsp_ownership")?;
    global_active_work(&f)
        .await
        .context("scenario global_active_work")?;
    multi_client_pty_and_chat_fanout(&f)
        .await
        .context("scenario multi_client_pty_and_chat_fanout")?;
    file_read_and_shutdown(f)
        .await
        .context("scenario file_read_and_shutdown")?;
    Ok(())
}

#[test]
fn web_transport_contract() -> Result<()> {
    let Some(home) = support::test_support::isolated("web_transport::web_transport_contract")
    else {
        return Ok(());
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run(&home))
}
