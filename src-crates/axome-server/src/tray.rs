use crate::{context::ServerContext, instance::started_by_user_manager};
use axome_client::local::systemctl;
use axome_core::{services::env::EnvironmentService, Host};
use axome_protocol::{
    active_work::ActiveWorkSnapshot,
    rpc::{EventFrame, HostEventWire},
};
use ksni::{menu::StandardItem, menu::SubMenu, MenuItem, TrayMethods};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
};
use tokio::sync::{broadcast::error::RecvError, watch};

pub(crate) async fn run(
    desktop: PathBuf,
    host: Arc<Host>,
    context: Arc<ServerContext>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut events = context.host_events.subscribe();
    let tray = Tray {
        desktop,
        context,
        managed: started_by_user_manager(),
        working: current_count(&host),
    };
    let handle = tokio::select! {
        _ = shutdown.changed() => return,
        result = tray.spawn() => match result {
            Ok(handle) => handle,
            Err(error) => {
                tracing::debug!(%error, "desktop tray unavailable");
                return;
            }
        }
    };
    loop {
        let event = tokio::select! {
            _ = shutdown.changed() => break,
            event = events.recv() => event,
        };
        match event {
            Ok(frame) => {
                if !matches!(
                    frame.as_ref(),
                    EventFrame::Host {
                        host: None,
                        event: HostEventWire::ActiveWorkChanged(())
                    }
                ) {
                    continue;
                }
            }
            Err(RecvError::Lagged(_)) => {} // A missed event may have changed the count.
            Err(RecvError::Closed) => break,
        }
        let count = current_count(&host);
        if handle.update(|tray| tray.working = count).await.is_none() {
            break;
        }
    }
    handle.shutdown().await;
}

fn current_count(host: &Host) -> Option<usize> {
    match host.active_work_list() {
        Ok(snapshot) => Some(working_count(&snapshot)),
        Err(error) => {
            tracing::warn!(
                ?error,
                "cannot check active work; requiring quit confirmation"
            );
            None
        }
    }
}

fn working_count(snapshot: &ActiveWorkSnapshot) -> usize {
    let chats = snapshot.chats.iter().filter(|chat| {
        let summary = &chat.summary;
        summary.running || summary.active_commands > 0 || summary.active_children > 0
    });
    chats.count() + snapshot.terminals.len()
}

struct Tray {
    desktop: PathBuf,
    context: Arc<ServerContext>,
    managed: bool,
    working: Option<usize>,
}

impl Tray {
    fn open(&mut self) {
        self.launch_desktop(&["--show"]);
    }

    fn launch_desktop(&self, args: &[&str]) {
        let mut command = Command::new(&self.desktop);
        command.args(args);
        launch(command);
    }

    fn quit(&mut self) {
        self.context.request_quit();
    }
}

impl ksni::Tray for Tray {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "axome".into()
    }

    fn title(&self) -> String {
        "Axome".into()
    }

    fn icon_name(&self) -> String {
        "axome-symbolic".into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.open();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, activate: fn(&mut Self)| -> MenuItem<Self> {
            StandardItem {
                label: label.into(),
                activate: Box::new(activate),
                ..Default::default()
            }
            .into()
        };
        let mut menu = vec![
            item("Open Axome", Self::open),
            item("New Window", |tray| tray.launch_desktop(&[])),
            MenuItem::Separator,
        ];
        if self.managed {
            menu.push(item("Restart Service", |_| {
                launch(systemctl("restart", &["--no-block"]))
            }));
        }
        menu.push(match self.working {
            Some(0) => item("Quit Axome", Self::quit),
            count => SubMenu {
                label: count.map_or_else(|| "Quit Axome".into(), |n| format!("Quit ({n} working)")),
                submenu: vec![item("Stop work and quit", Self::quit)],
                ..Default::default()
            }
            .into(),
        });
        menu
    }
}

/// Run `command` detached, in the login environment rather than the service's,
/// keeping any variables the caller set explicitly.
fn launch(command: Command) {
    let mut command = tokio::process::Command::from(command);
    let program = command.as_std().get_program().to_owned();
    let explicit: Vec<_> = command
        .as_std()
        .get_envs()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.to_owned())))
        .collect();
    tokio::spawn(async move {
        let result = command
            .env_clear()
            .envs(&EnvironmentService::current().base)
            .envs(explicit)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        match result {
            Err(error) => tracing::warn!(%error, ?program, "tray launch failed"),
            Ok(status) if !status.success() => {
                tracing::warn!(%status, ?program, "tray command failed")
            }
            Ok(_) => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::{
        active_work::{ActiveChatItem, ActiveTerminalItem},
        chat::ChatLiveSummary,
        pty::PtyKind,
    };

    #[test]
    fn counts_each_busy_chat_once_and_every_live_terminal() {
        let chat = |running, active_commands, active_children| ActiveChatItem {
            session_id: String::new(),
            folder_path: String::new(),
            title: String::new(),
            icon: None,
            updated_at: 0,
            summary: ChatLiveSummary {
                running,
                pending_questions: None,
                pending_reviews: 0,
                pending_artifact_approvals: 0,
                waiting_agent_text: None,
                active_commands,
                active_children,
            },
        };
        let mut snapshot = ActiveWorkSnapshot {
            chats: vec![chat(false, 0, 0)],
            terminals: vec![],
        };
        assert_eq!(working_count(&snapshot), 0);
        snapshot.chats.extend([
            chat(true, 0, 0),
            chat(false, 2, 0),
            chat(false, 0, 3),
            chat(true, 2, 1),
        ]);
        assert_eq!(working_count(&snapshot), 4);
        snapshot.terminals.push(ActiveTerminalItem {
            run_id: "shell".into(),
            folder_path: String::new(),
            kind: PtyKind::Shell { preset: None },
            started_at: 0,
        });
        assert_eq!(working_count(&snapshot), 5);
    }
}
