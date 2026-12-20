use crate::common;
use anyhow::Context;
use axome_client::{client::is_quit, local, wire::RAW_TAG};
use axome_lib::{
    pipe::Pipes,
    service::{LocalService, LocalServiceStatus},
    EventSink,
};
use axome_protocol::local::HostDirs;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

fn channel<T: Send + 'static>() -> (EventSink<T>, mpsc::UnboundedReceiver<T>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Arc::new(move |v| tx.send(v).map_err(|e| e.to_string())), rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn call_event_and_pty() -> anyhow::Result<()> {
    let Some(home) = common::isolated("pipe::call_event_and_pty") else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = Arc::new(LocalService::new(dirs, Arc::new(|_| Ok(()))));
    let pipes = Arc::new(Pipes::default());
    let folder = home.join("repo");
    common::init_repo(&folder)?;
    // Interactive fish probes the terminal before accepting input. Use a
    // deterministic echo process instead of emulating a terminal in the test.
    std::fs::create_dir_all(folder.join(".axome"))?;
    std::fs::write(
        folder.join(".axome/settings.jsonc"),
        json!({"shell": {
            "binaryPathOverride": "/bin/sh",
            "extraArgs": ["-c", r#"read -r line; printf 'PIPE-%s\n' "$line"; read -r line"#]
        }})
        .to_string(),
    )?;
    let (messages, mut incoming) = channel();
    let id = pipes
        .open("work".into(), service.clone(), true, messages, || {})
        .await?;
    let mut active = false;
    for (id, method, params) in [
        (1, "folder_claim", json!({"folder_path":folder})),
        (
            2,
            "shell_start",
            json!({"run_id":"pipe-test", "folder_path":folder,"preset":null,"cols":80,"rows":24}),
        ),
    ] {
        pipes.send(
            "work",
            &json!({"id":id,"request":{"method":method,"params":params}}).to_string(),
        )?;
        timeout(Duration::from_secs(10), async {
            let mut replied = false;
            while !replied || (id == 2 && !active) {
                let text = incoming.recv().await.expect("control closed");
                let message: Value = serde_json::from_str(&text).unwrap();
                if message.get("id").is_some() {
                    assert_eq!(
                        message,
                        json!({"id":id,"response":{"Ok":{"method":method,"params":null}}})
                    );
                    replied = true;
                } else if message["event"]["event"]["kind"] == "active_work_changed" {
                    assert_eq!(message["event"]["type"], "host");
                    assert!(message["event"].get("host").is_none());
                    active = true;
                }
            }
        })
        .await
        .with_context(|| format!("waiting for {method} reply and event, active={active}"))?;
    }
    let (frames, mut output) = channel();
    let open = json!({"open":{"kind":"pty", "run_id":"pipe-test", "folder_path":folder,
        "terminal":{"type":"shell","preset":null}, "cursor":{"incarnation":null,"output_offset":0,"event_sequence":0}}});
    let stream = pipes.stream_open("work", &open.to_string(), frames).await?;
    assert!(pipes
        .stream_send("other", stream, &[RAW_TAG])
        .await
        .is_err());
    // The server ignores input until it has attached the PTY.
    timeout(Duration::from_secs(5), async {
        loop {
            let frame = output.recv().await.expect("PTY closed before sync");
            assert!(!frame.is_empty(), "PTY ended before sync");
            if frame[0] == axome_client::wire::JSON_TAG {
                let message: Value = serde_json::from_slice(&frame[1..]).unwrap();
                if message["event"]["type"] == "synced" {
                    break;
                }
            }
        }
    })
    .await
    .context("waiting for PTY attachment")?;
    pipes.stream_send("work", stream, b"\x01OK\n").await?;
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(10), async {
        loop {
            let frame = output.recv().await.expect("missing PTY output");
            assert!(!frame.is_empty(), "PTY ended before echo");
            if frame[0] == RAW_TAG {
                bytes.extend_from_slice(&frame[9..]); // tag and big-endian output offset
                if String::from_utf8_lossy(&bytes).contains("PIPE-OK") {
                    break;
                }
            }
        }
    })
    .await
    .with_context(|| {
        format!(
            "waiting for PTY echo, got {:?}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    pipes.stream_close("work", stream);
    timeout(Duration::from_secs(5), async {
        while !output.recv().await.unwrap().is_empty() {}
        assert!(output.recv().await.is_none());
    })
    .await?;
    let (replacement, _next) = channel();
    assert_ne!(
        id,
        pipes
            .open("work".into(), service, false, replacement, || {})
            .await?
    );
    timeout(Duration::from_secs(5), async {
        while incoming.recv().await.unwrap() != r#"{"closed":{}}"# {}
        assert!(incoming.recv().await.is_none());
    })
    .await?;
    pipes.revoke("work");
    server.shutdown().await;
    Ok(())
}

/// Open window `label`'s pipe; the receiver gets its messages, the flag its quit.
async fn open_pipe(
    pipes: &Arc<Pipes>,
    service: &Arc<LocalService>,
    label: &str,
) -> anyhow::Result<(mpsc::UnboundedReceiver<String>, Arc<AtomicBool>)> {
    let (messages, incoming) = channel();
    let quit = Arc::new(AtomicBool::new(false));
    let flag = quit.clone();
    pipes
        .open(label.into(), service.clone(), false, messages, move || {
            flag.store(true, Ordering::SeqCst)
        })
        .await?;
    Ok((incoming, quit))
}

async fn closed_message(incoming: &mut mpsc::UnboundedReceiver<String>) -> anyhow::Result<Value> {
    let closed = timeout(Duration::from_secs(5), async {
        loop {
            let message: Value = serde_json::from_str(&incoming.recv().await.expect("no close"))?;
            if message.get("closed").is_some() {
                return anyhow::Ok(message);
            }
        }
    })
    .await??;
    Ok(closed)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_requested_quit_closes_every_local_connection_as_quit() -> anyhow::Result<()> {
    let Some(home) =
        common::isolated("pipe::a_requested_quit_closes_every_local_connection_as_quit")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = Arc::new(LocalService::new(dirs.clone(), Arc::new(|_| Ok(()))));
    let pipes = Arc::new(Pipes::default());
    let (mut incoming, quit) = open_pipe(&pipes, &service, "work").await?;
    let other = local::connect(&dirs, &local::discover(&dirs)?).await?;
    // A connection still in its handshake when shutdown starts gets an ordinary close.
    other.server_config_get().await?;
    pipes.send(
        "work",
        &json!({"id":1,"request":{"method":"service_quit","params":{}}}).to_string(),
    )?;
    // As the service's main loop does: shut down as soon as the quit is requested.
    timeout(Duration::from_secs(5), server.quit_requested()).await?;
    server.shutdown().await;
    assert_eq!(
        closed_message(&mut incoming).await?,
        json!({"closed":{"reason":"quit"}})
    );
    assert!(quit.load(Ordering::SeqCst));
    let error = timeout(Duration::from_secs(5), other.closed()).await?;
    assert!(is_quit(&error), "{error:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ordinary_stop_is_a_plain_close() -> anyhow::Result<()> {
    let Some(home) = common::isolated("pipe::an_ordinary_stop_is_a_plain_close") else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = Arc::new(LocalService::new(dirs, Arc::new(|_| Ok(()))));
    let pipes = Arc::new(Pipes::default());
    let (mut incoming, quit) = open_pipe(&pipes, &service, "work").await?;
    // As for SIGTERM: shutdown without a requested quit.
    server.shutdown().await;
    assert_eq!(closed_message(&mut incoming).await?, json!({"closed":{}}));
    assert!(!quit.load(Ordering::SeqCst));
    // The reconnect timer only discovers, so the gate offers a start.
    assert!(open_pipe(&pipes, &service, "work").await.is_err());
    assert_eq!(
        service.status(),
        LocalServiceStatus::Unavailable {
            message: "Axome service is not running. Retry starts it.".into(),
            can_start: true,
        }
    );
    Ok(())
}
