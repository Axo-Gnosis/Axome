use crate::common;
use anyhow::Context;
use axome_client::wire::RAW_TAG;
use axome_lib::{
    pipe::Pipes,
    service::{ConnectMode, LocalService, LocalServiceStatus},
    EventSink,
};
use axome_protocol::local::HostDirs;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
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
    let (id, mut incoming) = open_pipe(&pipes, &service, "work", ConnectMode::Bootstrap).await?;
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
    let (next, _replacement) = open_pipe(&pipes, &service, "work", ConnectMode::Discover).await?;
    assert_ne!(id, next);
    assert!(!check_close(incoming, json!({"closed":{}})).await?);
    pipes.revoke("work");
    server.shutdown().await;
    Ok(())
}

/// Put a marker on the same queue so we check close-before-callback.
async fn open_pipe(
    pipes: &Arc<Pipes>,
    service: &Arc<LocalService>,
    label: &str,
    mode: ConnectMode,
) -> anyhow::Result<(String, mpsc::UnboundedReceiver<String>)> {
    let (messages, incoming) = channel();
    let marker = messages.clone();
    let id = pipes
        .open(label.into(), service.clone(), mode, messages, move || {
            let _ = marker("quit callback".into());
        })
        .await?;
    Ok((id, incoming))
}

/// Drain through channel teardown so even a late callback is counted.
async fn check_close(
    mut incoming: mpsc::UnboundedReceiver<String>,
    expected: Value,
) -> anyhow::Result<bool> {
    timeout(Duration::from_secs(5), async {
        loop {
            let message: Value = serde_json::from_str(&incoming.recv().await.expect("no close"))?;
            assert!(message["response"].get("Err").is_none(), "{message}");
            if message.get("closed").is_some() {
                assert_eq!(message, expected);
                break;
            }
        }
        let Some(marker) = incoming.recv().await else {
            return Ok(false);
        };
        assert_eq!(marker, "quit callback");
        assert!(incoming.recv().await.is_none());
        Ok(true)
    })
    .await?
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
    let open = |label, mode| open_pipe(&pipes, &service, label, mode);
    let (_, incoming) = open("work", ConnectMode::Bootstrap).await?;
    let (_, sibling) = open("other", ConnectMode::Bootstrap).await?;
    request_quit(&pipes, server).await?;
    let quit = json!({"closed":{"reason":"quit"}});
    let first = check_close(incoming, quit.clone()).await?;
    let second = check_close(sibling, quit.clone()).await?;
    assert_ne!(first, second, "one attempt per shutdown");
    // Simulate a veto. A new window must not start the service.
    assert!(open("new", ConnectMode::Bootstrap).await.is_err());
    assert!(matches!(
        service.status(),
        LocalServiceStatus::Unavailable {
            can_start: true,
            ..
        }
    ));
    // Isolation disables systemd startup. Even a later external start must
    // not make that failed Retry count as consent to resume automatically.
    assert!(open("work", ConnectMode::Retry).await.is_err());
    let next = common::start_service(&dirs).await?;
    // A second Retry dials but never installs a pipe (subscription failed or
    // its document disappeared). The gate must still hold.
    let pending = service.connect(ConnectMode::Retry).await?;
    assert_ne!(service.status(), LocalServiceStatus::Connected);
    drop(pending);
    for mode in [ConnectMode::Bootstrap, ConnectMode::Discover] {
        assert!(open("work", mode).await.is_err());
    }
    let (_, retry) = open("work", ConnectMode::Retry).await?;
    assert_eq!(service.status(), LocalServiceStatus::Connected);
    let (_, reconnected) = open("other", ConnectMode::Discover).await?;
    pipes.revoke("other");
    request_quit(&pipes, next).await?;
    assert!(!check_close(reconnected, json!({"closed":{}})).await?);
    assert!(check_close(retry, quit).await?);
    Ok(())
}

async fn request_quit(pipes: &Pipes, server: axome_server::ServerHandle) -> anyhow::Result<()> {
    pipes.send(
        "work",
        r#"{"id":1,"request":{"method":"service_quit","params":{}}}"#,
    )?;
    timeout(Duration::from_secs(5), server.quit_requested()).await?;
    server.shutdown().await;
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
    let (_, incoming) = open_pipe(&pipes, &service, "work", ConnectMode::Bootstrap).await?;
    // As for SIGTERM: shutdown without a requested quit.
    server.shutdown().await;
    assert!(!check_close(incoming, json!({"closed":{}})).await?);
    // The reconnect timer only discovers, so the gate offers a start.
    assert!(open_pipe(&pipes, &service, "work", ConnectMode::Discover)
        .await
        .is_err());
    assert_eq!(
        service.status(),
        LocalServiceStatus::Unavailable {
            message: "Axome service is not running. Retry starts it.".into(),
            can_start: true,
        }
    );
    Ok(())
}
