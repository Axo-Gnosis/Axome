use std::time::Duration;

use anyhow::{anyhow, Result};
use axome_protocol::{
    chat::{ChatModelCatalog, ChatPart, ChatServiceTier, ChatThinking},
    errors::ApiError,
    session::ChatRow,
};
use tokio::time::Instant;

use crate::backend::{Backend, HostNotice, HostNotices};
use crate::state::{thinking_label, tier_label};

/// How long `-c` waits for an index refresh before deciding with the rows it has.
const INDEX_SETTLE: Duration = Duration::from_secs(3);
/// Fall back to polling readiness if the completion notice is delayed or lost.
const INDEX_POLL: Duration = Duration::from_millis(250);

/// Reads the machine-wide chat list once this folder is ready, or
/// after [`INDEX_SETTLE`] with whatever rows exist. `notices` must be subscribed
/// before the call so the refresh's closing `ChatsChanged` is not missed; other
/// notices received meanwhile are dropped (callers load their state afterwards).
pub(crate) async fn settled_chats(
    backend: &Backend,
    folder: &str,
    notices: &mut HostNotices,
) -> Result<Vec<ChatRow>, ApiError> {
    let deadline = Instant::now() + INDEX_SETTLE;
    while Instant::now() < deadline {
        let ready = backend.in_folder(folder, async |c, path| c.chats_folder_ready(path).await);
        let Ok(result) = tokio::time::timeout_at(deadline, ready).await else {
            break;
        };
        if result? {
            break;
        }
        let poll = deadline.min(Instant::now() + INDEX_POLL);
        while Instant::now() < poll {
            match tokio::time::timeout_at(poll, notices.recv()).await {
                Ok(Some(HostNotice::ChatsChanged | HostNotice::Resync)) | Err(_) => break,
                Ok(Some(_)) => {}
                Ok(None) => {
                    tokio::time::sleep_until(poll).await;
                    break;
                }
            }
        }
    }
    backend.chats().await
}

#[derive(Default)]
pub(crate) struct LaunchOptions {
    pub(crate) resume: Option<String>,
    pub(crate) continue_latest: bool,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<ChatThinking>,
    pub(crate) tier: Option<ChatServiceTier>,
    pub(crate) mode: Option<String>,
    pub(crate) persona: Option<String>,
}

/// The chats in `folder`, in the service's order (newest first). The one
/// folder scope behind the welcome list, `/resume` completion and `-c`.
pub(crate) fn folder_chats<'a>(
    chats: &'a [ChatRow],
    folder: &'a str,
) -> impl Iterator<Item = &'a ChatRow> {
    chats.iter().filter(move |row| row.folder_path == folder)
}

impl LaunchOptions {
    /// Whether [`Self::target`] depends on the chat list (`-c` without `-r`).
    pub(crate) fn reads_list(&self) -> bool {
        self.continue_latest && self.resume.is_none()
    }

    /// The chat to open: `-r` always; `-c` the newest chat in `folder` that is
    /// not Done (never reopening one); otherwise none, so a new chat is created.
    pub(crate) fn target(&self, chats: &[ChatRow], folder: &str) -> Option<String> {
        if let Some(id) = &self.resume {
            return Some(id.clone());
        }
        if !self.continue_latest {
            return None;
        }
        folder_chats(chats, folder)
            .find(|session| !session.done)
            .map(|session| session.session_id.clone())
    }

    pub(crate) fn model<'a>(&'a self, catalog: &'a ChatModelCatalog) -> Option<&'a str> {
        self.model
            .as_deref()
            .or(catalog.default_model.as_deref())
            .or_else(|| catalog.models.first().map(|model| model.selector.as_str()))
    }

    fn creation_settings<'a>(
        &'a self,
        catalog: &'a ChatModelCatalog,
    ) -> Option<(&'a str, ChatThinking, ChatServiceTier)> {
        Some((
            self.model(catalog)?,
            self.effort.unwrap_or(catalog.default_thinking),
            self.tier.unwrap_or(catalog.default_service_tier),
        ))
    }

    pub(crate) async fn create(
        &self,
        backend: &Backend,
        folder: &str,
        catalog: &ChatModelCatalog,
    ) -> Result<String> {
        let (model, thinking, tier) = self.creation_settings(catalog).ok_or_else(|| {
            anyhow!("no configured models available; run `axome-cli` and open Providers (Ctrl+L) to configure credentials")
        })?;
        let model = model.to_owned();
        backend
            .in_folder(folder, async |c, folder| {
                c.chat_create(folder, model, thinking, tier).await
            })
            .await
            .map_err(Into::into)
    }

    fn override_commands(
        &self,
        apply_overrides: bool,
    ) -> impl Iterator<Item = (&'static str, &'static str, &str)> {
        apply_overrides
            .then(|| {
                [
                    ("model", "model", self.model.as_deref()),
                    ("thinking", "level", self.effort.map(thinking_label)),
                    ("tier", "tier", self.tier.map(tier_label)),
                ]
            })
            .into_iter()
            .flatten()
            .filter_map(|(command, key, value)| Some((command, key, value?)))
    }

    pub(crate) async fn setup(
        &self,
        backend: &Backend,
        folder: &str,
        id: &str,
        parts: Vec<ChatPart>,
        apply_overrides: bool,
    ) -> Result<()> {
        if let Some(persona) = &self.persona {
            let agent = (!persona.eq_ignore_ascii_case("default")).then(|| persona.clone());
            let id = id.to_owned();
            backend
                .in_folder(folder, async |c, folder| {
                    c.chat_set_agent(folder, id, agent).await
                })
                .await?;
        }
        for (command, key, value) in self.override_commands(apply_overrides) {
            let (id, args) = (id.to_owned(), serde_json::json!({ (key): value }));
            backend
                .in_folder(folder, async |c, folder| {
                    c.chat_run_command(folder, id, command.into(), args).await
                })
                .await?;
        }
        match &self.mode {
            Some(mode) => {
                let (id, mode) = (id.to_owned(), mode.clone());
                backend
                    .in_folder(folder, async |c, folder| {
                        c.chat_set_mode(folder, id, Some(mode), parts).await
                    })
                    .await
            }
            None if parts.is_empty() => Ok(()),
            None => {
                let (id, request_id) = (id.to_owned(), uuid::Uuid::new_v4().to_string());
                backend
                    .in_folder(folder, async |c, folder| {
                        c.chat_prompt(folder, id, request_id, parts).await
                    })
                    .await
            }
        }
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::chat::{ChatModel, ChatModelRole};

    fn indexed(folder: &str, id: &str, done: bool, pinned: bool) -> ChatRow {
        ChatRow {
            session_id: id.into(),
            folder_path: folder.into(),
            unseen_run_id: None,
            last_run: None,
            title: None,
            icon: None,
            last_message: None,
            message_count: None,
            updated_at: None,
            model: None,
            done,
            pinned,
        }
    }

    #[test]
    fn resume_beats_continue_and_continue_skips_done_and_other_folders() {
        let all = vec![
            indexed("other", "elsewhere", false, false),
            indexed("here", "done", true, false),
            indexed("here", "latest", false, false),
            indexed("here", "older-pinned", false, true),
        ];
        let mut launch = LaunchOptions {
            resume: Some("requested".into()),
            continue_latest: true,
            ..Default::default()
        };
        assert_eq!(launch.target(&all, "here").as_deref(), Some("requested"));
        launch.resume = None;
        assert_eq!(launch.target(&all, "here").as_deref(), Some("latest"));
        assert_eq!(launch.target(&all, "nowhere"), None);
        // The picker deliberately orders pins ahead of the launch target.
        let rows = crate::overlays::filter_sessions(&all, Some("here"), "");
        assert_eq!(rows[0].session_id, "older-pinned");
        assert_eq!(rows.len(), 2);
        let rows = crate::overlays::filter_sessions(&all, None, "is:done is:pinned");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].session_id, "done");
        let rows = crate::overlays::filter_sessions(&all, None, "path:other");
        assert_eq!(rows[0].session_id, "elsewhere");
    }

    #[test]
    fn creation_uses_catalog_defaults_and_explicit_settings_override_them() {
        let mut catalog = ChatModelCatalog {
            models: vec![ChatModel {
                selector: "provider/first".into(),
                provider: "provider".into(),
                provider_name: "Provider".into(),
                via: None,
                origin: None,
                backend: axome_protocol::chat::ChatBackend::Native,
                name: "First".into(),
                thinking: vec![ChatThinking::Low],
                service_tiers: Default::default(),
                context_window: 8192,
                images: false,
            }],
            roles: vec![ChatModelRole {
                name: "default".into(),
                model: Some("provider/default".into()),
            }],
            default_model: Some("provider/default".into()),
            default_thinking: ChatThinking::Low,
            default_service_tier: ChatServiceTier::Flex,
            keeps_service_tier: false,
        };
        let defaults = LaunchOptions::default();
        assert_eq!(
            defaults.creation_settings(&catalog),
            Some(("provider/default", ChatThinking::Low, ChatServiceTier::Flex)),
        );
        let overrides = LaunchOptions {
            model: Some("@coding".into()),
            effort: Some(ChatThinking::High),
            tier: Some(ChatServiceTier::Fast),
            ..Default::default()
        };
        assert_eq!(
            overrides.creation_settings(&catalog),
            Some(("@coding", ChatThinking::High, ChatServiceTier::Fast)),
        );
        catalog.default_model = None;
        assert_eq!(defaults.model(&catalog), Some("provider/first"));
        catalog.models.clear();
        assert_eq!(defaults.model(&catalog), None);
        assert_eq!(overrides.model(&catalog), Some("@coding"));
    }

    #[test]
    fn post_attach_overrides_are_explicit_and_print_only() {
        let launch = LaunchOptions {
            model: Some("provider/preferred".into()),
            effort: Some(ChatThinking::Off),
            tier: Some(ChatServiceTier::Standard),
            ..Default::default()
        };
        assert_eq!(
            launch.override_commands(true).collect::<Vec<_>>(),
            [
                ("model", "model", "provider/preferred"),
                ("thinking", "level", "off"),
                ("tier", "tier", "standard"),
            ],
        );
        assert!(launch.override_commands(false).next().is_none());
        assert!(LaunchOptions::default()
            .override_commands(true)
            .next()
            .is_none());
    }
}
