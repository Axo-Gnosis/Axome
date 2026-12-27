use crate::stream::{StreamReader, StreamWriter};
use axome_core::{errors::ApiError, events::EventSink, Host};
use axome_protocol::{
    chat::{ChatBoardEvent, ChatEvent},
    rpc::{EventDown, WireError},
};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::{mpsc, watch, Notify};

async fn run_event_stream<E>(
    label: &'static str,
    target_id: String,
    attach_id: String,
    reconnecting: E,
    is_closed: fn(&E) -> bool,
    attach: impl FnOnce(EventSink<E>) -> Result<(), ApiError> + Send + 'static,
    detach: impl FnOnce(EventSink<E>) + Send + 'static,
    mut send: StreamWriter,
    mut recv: StreamReader,
    mut shutdown: watch::Receiver<bool>,
) where
    E: Serialize + Send + 'static,
{
    let (sender, mut events) = mpsc::channel::<E>(1024);
    let lagged = Arc::new(AtomicBool::new(false));
    let lag_notify = Arc::new(Notify::new());
    let sink_lagged = Arc::clone(&lagged);
    let sink_notify = Arc::clone(&lag_notify);
    let sink: EventSink<E> = Arc::new(move |event| {
        sender.try_send(event).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                sink_lagged.store(true, Ordering::Release);
                sink_notify.notify_one();
                format!("{label} stream lagging")
            }
            mpsc::error::TrySendError::Closed(_) => format!("{label} stream closed"),
        })
    });
    // Weak, so the channel still closes when the host drops this subscriber.
    let stream_sink = Arc::downgrade(&sink);
    let attached = tokio::task::spawn_blocking(move || attach(sink))
        .await
        .map_err(ApiError::from)
        .and_then(|result| result);
    if let Err(error) = attached {
        let _ = send
            .write_json(&EventDown::<E>::Closed {
                error: WireError::from(error),
            })
            .await;
        let _ = send.finish().await;
        return;
    }

    // Keep the read future alive across events so a partial frame is never cancelled.
    let input = async { while recv.read_tagged::<serde::de::IgnoredAny>().await.is_ok() {} };
    tokio::pin!(input);
    let mut reconnecting = Some(reconnecting);
    loop {
        if lagged.load(Ordering::Acquire) {
            tracing::warn!(%target_id, %attach_id, "{label} stream lagged; closing for reconnect");
            // Send Reconnecting (not Closed) and finish so clients reopen for a fresh snapshot.
            if let Some(event) = reconnecting.take() {
                let _ = send
                    .write_json(&EventDown::Event {
                        event: Box::new(event),
                    })
                    .await;
            }
            break;
        }
        let event = tokio::select! {
            _ = lag_notify.notified() => continue,
            event = events.recv() => event,
            _ = &mut input => break,
            _ = shutdown.changed() => break,
        };
        if lagged.load(Ordering::Acquire) {
            continue;
        }
        let Some(event) = event else {
            break;
        };
        let closed = is_closed(&event);
        if send
            .write_json(&EventDown::Event {
                event: Box::new(event),
            })
            .await
            .is_err()
            || closed
        {
            break;
        }
    }
    let _ = send.finish().await;
    // A dead sink has no registration left to remove.
    let Some(stream_sink) = stream_sink.upgrade() else {
        return;
    };
    if let Err(error) = tokio::task::spawn_blocking(move || detach(stream_sink)).await {
        tracing::warn!(%error, "{label} stream detach task failed");
    }
}

pub(crate) async fn run_chat(
    host: Arc<Host>,
    attach_id: String,
    folder_path: String,
    session_id: String,
    send: StreamWriter,
    recv: StreamReader,
    shutdown: watch::Receiver<bool>,
) {
    let attach_host = Arc::clone(&host);
    let attach_session = session_id.clone();
    let attach_key = attach_id.clone();
    let detach_session = session_id.clone();
    let detach_key = attach_id.clone();
    run_event_stream(
        "chat",
        session_id,
        attach_id,
        ChatEvent::Reconnecting,
        |event| matches!(event, ChatEvent::Closed { .. }),
        move |sink| attach_host.chat_attach(folder_path, attach_session, attach_key, sink),
        move |sink| host.chat_detach_sink(&detach_session, &detach_key, &sink),
        send,
        recv,
        shutdown,
    )
    .await;
}

pub(crate) async fn run_board(
    host: Arc<Host>,
    attach_id: String,
    folder_path: String,
    root_session_id: String,
    send: StreamWriter,
    recv: StreamReader,
    shutdown: watch::Receiver<bool>,
) {
    let attach_host = Arc::clone(&host);
    let attach_root = root_session_id.clone();
    let attach_key = attach_id.clone();
    let detach_root = root_session_id.clone();
    let detach_key = attach_id.clone();
    run_event_stream(
        "board",
        root_session_id,
        attach_id,
        ChatBoardEvent::Reconnecting,
        |event| matches!(event, ChatBoardEvent::Closed { .. }),
        move |sink| attach_host.chat_board_attach(folder_path, attach_root, attach_key, sink),
        move |sink| host.chat_board_detach_sink(&detach_root, &detach_key, &sink),
        send,
        recv,
        shutdown,
    )
    .await;
}
