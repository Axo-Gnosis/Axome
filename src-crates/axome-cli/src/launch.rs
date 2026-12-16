use anyhow::{anyhow, Result};
use axome_protocol::{
    chat::{ChatModelCatalog, ChatPart, ChatServiceTier, ChatThinking},
    session::SessionIndexSnapshot,
};

use crate::backend::Backend;
use crate::state::{thinking_label, tier_label};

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

impl LaunchOptions {
    pub(crate) fn target(&self, index: Option<&SessionIndexSnapshot>) -> Option<String> {
        if let Some(id) = &self.resume {
            return Some(id.clone());
        }
        if !self.continue_latest {
            return None;
        }
        index?
            .sessions
            .iter()
            .find(|session| !session.archived)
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
            .in_folder(folder, move |h, folder| {
                h.chat_create(folder, model, thinking, tier)
            })
            .await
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
        prompt: Option<String>,
        apply_overrides: bool,
    ) -> Result<()> {
        if let Some(persona) = &self.persona {
            let agent = (!persona.eq_ignore_ascii_case("default")).then(|| persona.clone());
            let id = id.to_owned();
            backend
                .in_folder(folder, move |h, folder| h.chat_set_agent(folder, id, agent))
                .await?;
        }
        for (command, key, value) in self.override_commands(apply_overrides) {
            let (id, args) = (id.to_owned(), serde_json::json!({ (key): value }));
            backend
                .in_folder(folder, move |h, folder| {
                    h.chat_run_command(folder, id, command.into(), args)
                })
                .await?;
        }
        match (&self.mode, prompt) {
            (Some(mode), prompt) => {
                let parts = prompt
                    .map(|text| ChatPart::Text { text })
                    .into_iter()
                    .collect();
                let (id, mode) = (id.to_owned(), mode.clone());
                backend
                    .in_folder(folder, move |h, folder| {
                        h.chat_set_mode(folder, id, Some(mode), parts)
                    })
                    .await
            }
            (None, Some(text)) => {
                let (id, request_id) = (id.to_owned(), uuid::Uuid::new_v4().to_string());
                backend
                    .in_folder(folder, move |h, folder| {
                        h.chat_prompt(folder, id, request_id, vec![ChatPart::Text { text }])
                    })
                    .await
            }
            (None, None) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::{
        chat::{ChatModel, ChatModelRole},
        session::IndexedSession,
    };

    fn indexed(id: &str, archived: bool, pinned: bool) -> IndexedSession {
        IndexedSession {
            session_id: id.into(),
            title: None,
            icon: None,
            last_message: None,
            message_count: None,
            updated_at: None,
            model: None,
            archived,
            pinned,
        }
    }

    #[test]
    fn resume_beats_continue_and_continue_uses_unarchived_index_order() {
        let mut index = SessionIndexSnapshot {
            sessions: vec![
                indexed("archived", true, false),
                indexed("latest", false, false),
                indexed("older-pinned", false, true),
            ],
            refreshing: false,
            last_refreshed_at: None,
            error: None,
            warning: None,
        };
        let mut launch = LaunchOptions {
            resume: Some("requested".into()),
            continue_latest: true,
            ..Default::default()
        };
        assert_eq!(launch.target(Some(&index)).as_deref(), Some("requested"));
        launch.resume = None;
        assert_eq!(launch.target(Some(&index)).as_deref(), Some("latest"));
        // The picker deliberately orders pins ahead of the launch target.
        let mut state = crate::state::AppState::new("project".into());
        state.sessions = Some(index.clone());
        let rows = crate::overlays::filter_sessions(&state, None, "");
        assert_eq!(rows[0].1.session_id, "older-pinned");
        assert_eq!(rows.len(), 2);
        let cross = [("other".into(), vec![indexed("hidden", true, true)])];
        let rows = crate::overlays::filter_sessions(&state, Some(&cross), "is:archived is:pinned");
        assert_eq!(
            (rows[0].0, rows[0].1.session_id.as_str()),
            ("other", "hidden")
        );
        index.sessions.clear();
        assert_eq!(launch.target(Some(&index)), None);
        assert_eq!(launch.target(None), None);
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
