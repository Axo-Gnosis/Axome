use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, ensure, Context, Result};
use axome_protocol::chat::ChatLinkTarget;

use crate::state::{DrawerKind, PlanPreview, PlanPreviewFile, PlanTarget};

use super::App;

impl App<'_> {
    pub(super) async fn refresh_preview(&mut self) {
        self.update_preview(false).await;
    }

    pub(super) async fn poll_preview(&mut self) -> bool {
        if !self.state.drawer.open || self.state.drawer.active != DrawerKind::Plan {
            return false;
        }
        self.update_preview(true).await
    }

    pub(super) async fn open_plan_draft_in_editor(&mut self) {
        // Resolve the session URL again rather than opening a cached filesystem path.
        self.refresh_preview().await;
        let Some(preview) = self.state.plan_preview.as_ref() else {
            self.state
                .set_toast("No local:// plan draft file found.", false);
            return;
        };
        let Some(file) = preview.file.as_ref() else {
            return;
        };
        let path = file.path.clone();
        let result = self.open_in_external_editor(&path);
        self.refresh_preview().await;
        if let Err(err) = result {
            self.state.set_toast(format!("Editor error: {err}"), true);
        }
    }

    async fn update_preview(&mut self, polling: bool) -> bool {
        let Some((session_id, target)) = self
            .state
            .session_id()
            .zip(self.state.plan_preview_target())
        else {
            return self.state.plan_preview.take().is_some();
        };
        let current = self
            .state
            .plan_preview
            .as_ref()
            .filter(|preview| preview.target.borrowed() == target);
        let checked_at = Instant::now();
        if polling
            && current.is_some_and(|preview| {
                target.relative.is_none()
                    || checked_at.duration_since(preview.checked_at) < Duration::from_secs(1)
            })
        {
            return false;
        }
        let previous = if polling {
            current.and_then(|preview| preview.file.as_ref())
        } else {
            None
        };
        let result = self.load_preview(session_id, target, previous).await;
        if matches!(result, Ok(None))
            || (polling && result.is_err() && current.is_some_and(|preview| preview.file.is_none()))
        {
            if let Some(preview) = self.state.plan_preview.as_mut() {
                preview.checked_at = checked_at;
            }
            return false;
        }

        let target = target.into_owned();
        let file = match result {
            Ok(file) => file,
            Err(err) => {
                self.state
                    .set_toast(format!("Plan draft unavailable: {err:#}"), true);
                None
            }
        };
        self.state.plan_preview = Some(PlanPreview {
            target,
            file,
            checked_at,
        });
        true
    }

    async fn load_preview(
        &self,
        session_id: &str,
        target: PlanTarget<&str>,
        previous: Option<&PlanPreviewFile>,
    ) -> Result<Option<PlanPreviewFile>> {
        let (path, stamp) = if let Some(previous) = previous {
            (previous.path.clone(), Some(previous.stamp))
        } else {
            let relative = target
                .relative
                .context("review does not name a local:// file")?;
            let link = self
                .backend
                .in_folder(&self.state.folder, {
                    let (session_id, url) = (session_id.to_owned(), format!("local://{relative}"));
                    async |c, folder| c.chat_resolve_link(folder, session_id, url).await
                })
                .await?;
            (preview_file_path(link)?, None)
        };
        tokio::task::spawn_blocking(move || check_preview_file(path, stamp)).await?
    }
}

fn preview_file_path(link: ChatLinkTarget) -> Result<PathBuf> {
    match link {
        ChatLinkTarget::File {
            path,
            is_dir: false,
            ..
        } => Ok(path.into()),
        _ => bail!("local:// target is not a file"),
    }
}

/// Returns no replacement when the already-loaded file has not changed.
fn check_preview_file(
    path: PathBuf,
    previous: Option<(SystemTime, u64)>,
) -> Result<Option<PlanPreviewFile>> {
    let metadata = path
        .metadata()
        .with_context(|| path.display().to_string())?;
    ensure!(
        metadata.is_file(),
        "{} is not a regular file",
        path.display()
    );
    let stamp = (metadata.modified()?, metadata.len());
    if Some(stamp) == previous {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    Ok(Some(PlanPreviewFile { path, stamp, text }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::chat::{ChatEvent, ChatLocalFile, ChatLocalFiles, ChatReview};
    use serde_json::json;

    use crate::state::{test_chat, AppState};

    fn set_review(state: &mut AppState, review: Option<ChatReview>) {
        let mut live = state.chat.as_ref().unwrap().live.clone();
        live.reviews = review.into_iter().collect();
        state.apply_chat_event(ChatEvent::Live {
            live: Box::new(live),
        });
    }

    #[test]
    fn review_file_overrides_browsing_and_cache_tracks_url_and_call_id() {
        let mut state = AppState::new("project".into());
        state.install_chat(Box::new(test_chat()));
        state.local_files = Some(ChatLocalFiles {
            root: "/scratch".into(),
            files: ["a.md", "b.md"]
                .map(|path| ChatLocalFile {
                    path: path.into(),
                    size: 0,
                })
                .into(),
        });
        assert_eq!(state.plan_preview_target().unwrap().relative, Some("a.md"));

        let mut review = ChatReview {
            call_id: "one".into(),
            mode: "plan:roadmap".into(),
            result: json!({
                "file": "local://b.md",
                "saveAs": "effort/roadmap.md",
                "draft": "local://a.md",
            }),
            plan: true,
        };
        set_review(&mut state, Some(review.clone()));
        let target = state.plan_preview_target().unwrap();
        assert_eq!(target.relative, Some("b.md"));
        assert_eq!(
            state.review_draft.as_ref().unwrap().save_as,
            "effort/roadmap.md"
        );
        state.plan_preview = Some(PlanPreview {
            target: target.into_owned(),
            checked_at: Instant::now(),
            file: Some(PlanPreviewFile {
                path: "/scratch/b.md".into(),
                stamp: (SystemTime::UNIX_EPOCH, 6),
                text: "Plan B".into(),
            }),
        });
        assert_eq!(
            state.plan_preview_text(state.plan_preview_target().unwrap()),
            Some("Plan B")
        );

        review.result["file"] = json!("local://a.md");
        set_review(&mut state, Some(review.clone()));
        let target = state.plan_preview_target().unwrap();
        assert_eq!(target.relative, Some("a.md"));
        assert!(state.plan_preview_text(target).is_none());

        review.call_id = "two".into();
        review.mode = "plan:step".into();
        review.result = json!({ "file": "local://b.md", "saveAs": "effort/01-step.md" });
        set_review(&mut state, Some(review.clone()));
        let target = state.plan_preview_target().unwrap();
        assert_eq!(target.relative, Some("b.md"));
        assert!(state.plan_preview_text(target).is_none());
        assert_eq!(
            state.review_draft.as_ref().unwrap().save_as,
            "effort/01-step.md"
        );

        review.call_id = "three".into();
        review.result = json!({
            "file": "virtual://b.md",
            "draft": "local://b.md",
            "suggestedPath": "unused.md",
        });
        set_review(&mut state, Some(review));
        let target = state.plan_preview_target().unwrap();
        assert_eq!(target.relative, None);
        assert!(state.plan_preview_text(target).is_none());
        assert!(state.review_draft.as_ref().unwrap().save_as.is_empty());
    }

    #[test]
    fn preview_rejects_non_file_links() {
        for link in [
            ChatLinkTarget::Virtual {
                text: "not a file".into(),
            },
            ChatLinkTarget::Unhandled,
            ChatLinkTarget::File {
                path: "/scratch".into(),
                is_dir: true,
                read_only: false,
            },
        ] {
            assert!(preview_file_path(link).is_err());
        }
    }

    #[test]
    fn file_preview_tracks_external_edits_and_recovers_after_removal() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let scratch = Scratch(
            std::env::temp_dir().join(format!("axome-cli-preview-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&scratch.0).unwrap();
        let path = scratch.0.join("draft.md");
        std::fs::write(&path, "# Original").unwrap();
        let first = check_preview_file(path.clone(), None).unwrap().unwrap();
        assert_eq!(first.text, "# Original");
        assert!(check_preview_file(path.clone(), Some(first.stamp))
            .unwrap()
            .is_none());

        std::fs::write(&path, "# Updated!").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(first.stamp.0 + Duration::from_secs(5))
            .unwrap();
        let edited = check_preview_file(path.clone(), Some(first.stamp))
            .unwrap()
            .unwrap();
        assert_eq!(edited.text, "# Updated!");

        std::fs::write(&path, [0xff]).unwrap();
        assert!(check_preview_file(path.clone(), Some(edited.stamp)).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(check_preview_file(path.clone(), Some(edited.stamp)).is_err());

        std::fs::write(&path, "# Recreated").unwrap();
        assert_eq!(
            check_preview_file(path, None).unwrap().unwrap().text,
            "# Recreated"
        );
    }
}
