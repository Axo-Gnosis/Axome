use super::App;
use crate::state::{AppState, ChatInvalidation, DrawerKind};
use crate::transcript::build_turn_change_groups;
use axome_protocol::{
    axo::AxoExtensions,
    chat::{ChatChanges, ChatContextDetails, ChatLocalFiles},
    errors::ApiError,
    memory::{MemoryCaptureQuery, MemoryCaptureRun, MemoryStatus},
    notes::Note,
};

type Result<T> = std::result::Result<T, ApiError>;

const CAPTURE_LIMIT: u32 = 10;

impl AppState {
    pub(super) fn update_capture(&mut self, run: MemoryCaptureRun) {
        if self.session_id() != Some(run.session_id.as_str()) {
            return;
        }
        if let Some(slot) = self.memory_captures.iter_mut().find(|c| c.id == run.id) {
            *slot = run;
        } else {
            self.memory_captures.insert(0, run);
            self.memory_captures.truncate(CAPTURE_LIMIT as usize);
        }
    }

    pub(super) fn undo_target(&self) -> Option<i64> {
        self.memory_captures
            .iter()
            .filter(|run| Some(run.session_id.as_str()) == self.session_id())
            .flat_map(|run| &run.facts)
            .find(|fact| !fact.reverted)
            .map(|fact| fact.id)
    }

    /// Shows a pending plan review in the drawer without taking focus.
    pub(super) fn show_pending_plan(&mut self) {
        if self
            .review_draft
            .as_ref()
            .is_some_and(|draft| draft.is_plan)
        {
            self.drawer.open = true;
            self.drawer.active = DrawerKind::Plan;
            self.drawer.reset_selection();
        }
    }

    fn read_result<T>(&mut self, name: &str, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(err) => {
                self.set_toast(format!("Could not load {name}: {err}"), true);
                None
            }
        }
    }
}

/// Backend reads one trigger needs; overlapping triggers merge here so each runs once.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct InspectorReads {
    /// Session file changes, which the transcript uses even with the drawer hidden.
    pub(super) changes: bool,
    /// Panel being entered or kept current; hidden panels read on their next entry.
    pub(super) panel: Option<DrawerKind>,
}

impl InspectorReads {
    pub(super) fn entry(kind: DrawerKind) -> Self {
        Self {
            changes: false,
            panel: Some(kind),
        }
    }

    pub(super) fn attach(visible: Option<DrawerKind>) -> Self {
        Self {
            changes: true,
            panel: visible,
        }
    }

    /// Changes, Plan, and Session depend on live state; a changed or dismissed
    /// review re-enters Plan so it returns to the current drafts.
    pub(super) fn invalidated(changed: ChatInvalidation, visible: Option<DrawerKind>) -> Self {
        let panel = visible.filter(|kind| match kind {
            DrawerKind::Changes => changed.files,
            DrawerKind::Plan => changed.files || changed.review || changed.review_dismissed,
            DrawerKind::Session => changed.backend,
            _ => false,
        });
        Self {
            changes: changed.branch || changed.files,
            panel,
        }
    }
}

/// One panel's fetched data, applied after every concurrent read finished.
enum PanelData {
    Context(Result<ChatContextDetails>),
    Memory(Result<MemoryStatus>, Option<Result<Vec<MemoryCaptureRun>>>),
    Notes(Result<Vec<Note>>),
    Extensions(Result<AxoExtensions>),
    Local(Result<ChatLocalFiles>),
}

impl App<'_> {
    pub(super) async fn read_inspector(&mut self, reads: InspectorReads) {
        let chat = self.state.chat.as_ref();
        let changes = reads.changes || reads.panel == Some(DrawerKind::Changes);
        let (changes, panel) = tokio::join!(
            async {
                match chat {
                    Some(chat) if changes => Some(self.read_changes(chat).await),
                    _ => None,
                }
            },
            async {
                match reads.panel {
                    Some(kind) => self.read_panel(kind).await,
                    None => None,
                }
            },
        );
        if let Some(result) = changes {
            self.state.changes = self.state.read_result("changes", result);
        }
        match panel {
            Some(PanelData::Context(result)) => {
                self.state.context_details = self.state.read_result("context", result);
            }
            Some(PanelData::Memory(status, captures)) => {
                self.state.memory_status = self.state.read_result("memory status", status);
                if let Some(result) = captures {
                    self.state.memory_captures = self
                        .state
                        .read_result("captures", result)
                        .unwrap_or_default();
                }
            }
            Some(PanelData::Notes(result)) => {
                if let Some(list) = self.state.read_result("notes", result) {
                    self.state.notes = list;
                }
            }
            Some(PanelData::Extensions(result)) => {
                self.state.extensions = self.state.read_result("extensions", result);
            }
            Some(PanelData::Local(result)) => {
                self.state.local_files = self.state.read_result("local files", result);
            }
            None => {}
        }
        if reads.panel == Some(DrawerKind::Plan) {
            self.refresh_preview().await;
        }
    }

    async fn read_panel(&self, kind: DrawerKind) -> Option<PanelData> {
        let (backend, folder) = (self.backend, self.state.folder.as_str());
        let id = self.state.session_id().map(ToOwned::to_owned);
        Some(match kind {
            DrawerKind::Session => {
                let id = id?;
                PanelData::Context(
                    backend
                        .in_folder(folder, async |c, folder| {
                            c.chat_context_details(folder, id).await
                        })
                        .await,
                )
            }
            DrawerKind::Memory => {
                let captures = async {
                    let query = MemoryCaptureQuery {
                        session_id: Some(id?),
                        bank: None,
                        limit: CAPTURE_LIMIT,
                    };
                    Some(backend.call(async |c| c.memory_captures(query).await).await)
                };
                let (status, captures) =
                    tokio::join!(backend.call(async |c| c.memory_status().await), captures);
                PanelData::Memory(status, captures)
            }
            DrawerKind::Notes => PanelData::Notes(
                backend
                    .in_folder(folder, async |c, folder| c.notes_list(folder).await)
                    .await,
            ),
            DrawerKind::Extensions => PanelData::Extensions(
                backend
                    .in_folder(folder, async |c, folder| {
                        c.axo_extensions_get(Some(folder)).await
                    })
                    .await,
            ),
            DrawerKind::Changes | DrawerKind::Plan => {
                let id = id?;
                PanelData::Local(
                    backend
                        .in_folder(folder, async |c, folder| {
                            c.chat_local_files(folder, id).await
                        })
                        .await,
                )
            }
            DrawerKind::Subagents | DrawerKind::Jobs | DrawerKind::Toolbox => return None,
        })
    }

    async fn read_changes(&self, chat: &axome_protocol::chat::ChatState) -> Result<ChatChanges> {
        let (sid, groups) = (
            chat.session_id.clone(),
            build_turn_change_groups(&chat.entries),
        );
        self.backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_changes(folder, sid, groups).await
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Focus;
    use axome_protocol::chat::{ChatEvent, ChatLive, ChatReview};
    use axome_protocol::memory::{MemoryCaptureTrigger, MemoryCapturedFact, MemoryFactOutcome};

    fn live_reads(state: &mut AppState, live: &ChatLive) -> InspectorReads {
        let changed = state.apply_chat_event(ChatEvent::Live {
            live: Box::new(live.clone()),
        });
        if changed.review {
            state.show_pending_plan();
        }
        InspectorReads::invalidated(changed, state.drawer.visible())
    }

    fn review(plan: bool) -> ChatReview {
        ChatReview {
            call_id: "call".into(),
            mode: if plan { "plan:roadmap" } else { "review" }.into(),
            result: serde_json::json!({ "file": "local://plan.md" }),
            plan,
        }
    }

    #[test]
    fn live_updates_read_only_what_visible_consumers_need() {
        let mut state = AppState::new(String::new());
        state.install_chat(Box::new(crate::state::test_chat()));
        state.drawer.open = false;
        state.focus = Focus::Composer;
        let mut live = state.chat.as_ref().unwrap().live.clone();

        // Unrelated live updates read nothing, even with Changes visible.
        live.running = !live.running;
        assert_eq!(live_reads(&mut state, &live), InspectorReads::default());
        state.drawer.open = true;
        state.drawer.active = DrawerKind::Changes;
        live.running = !live.running;
        assert_eq!(live_reads(&mut state, &live), InspectorReads::default());
        state.drawer.open = false;

        // A plan arriving while typing with a file revision: one Plan entry read
        // plus transcript changes, drawer shown without taking focus.
        live.files_revision += 1;
        live.reviews = vec![review(true)];
        assert_eq!(
            live_reads(&mut state, &live),
            InspectorReads {
                changes: true,
                panel: Some(DrawerKind::Plan),
            }
        );
        assert_eq!(state.drawer.visible(), Some(DrawerKind::Plan));
        assert_eq!(state.focus, Focus::Composer);

        // Plan and non-plan dismissals with an identical revision re-enter visible Plan only.
        for plan in [true, false] {
            live.reviews = vec![review(plan)];
            live_reads(&mut state, &live);
            live.reviews.clear();
            assert_eq!(
                live_reads(&mut state, &live),
                InspectorReads::entry(DrawerKind::Plan)
            );
            live.reviews = vec![review(plan)];
            live_reads(&mut state, &live);
            state.drawer.open = false;
            live.reviews.clear();
            assert_eq!(live_reads(&mut state, &live), InspectorReads::default());
            state.drawer.open = true;
            state.drawer.active = DrawerKind::Plan;
        }

        // A revision refreshes only Changes/Plan panels, never unrelated ones.
        state.drawer.active = DrawerKind::Memory;
        live.files_revision += 1;
        assert_eq!(
            live_reads(&mut state, &live),
            InspectorReads {
                changes: true,
                panel: None,
            }
        );
    }
    #[test]
    fn foreign_capture_cannot_become_undo_target() {
        let mut state = AppState::new(String::new());
        state.install_chat(Box::new(crate::state::test_chat()));
        let mut run = MemoryCaptureRun {
            id: 1,
            session_id: state.session_id().unwrap().into(),
            folder_path: String::new(),
            title: None,
            bank: "same".into(),
            trigger: MemoryCaptureTrigger::Close,
            anchor_entry_id: None,
            started_at: String::new(),
            ended_at: None,
            error: None,
            no_model: false,
            facts: vec![MemoryCapturedFact {
                id: 9,
                outcome: MemoryFactOutcome::New,
                category: String::new(),
                text: String::new(),
                previous: None,
                note: String::new(),
                path: String::new(),
                reverted: false,
            }],
        };
        for id in 0..12 {
            run.id = id;
            state.update_capture(run.clone());
        }
        run.session_id = "other".into();
        run.facts[0].id = 42;
        state.update_capture(run);
        assert_eq!(state.memory_captures.len(), 10);
        assert_eq!(state.undo_target(), Some(9));
    }

    #[test]
    fn backend_changed_invalidates_only_visible_session_drawer() {
        use axome_protocol::chat::{ChatBackend, ChatCapabilities};

        let mut state = AppState::new(String::new());
        state.install_chat(Box::new(crate::state::test_chat()));
        let event = || ChatEvent::BackendChanged {
            backend: ChatBackend::Driver {
                driver: "agy".into(),
            },
            capabilities: ChatCapabilities::default(),
        };

        state.drawer.open = false;
        let changed = state.apply_chat_event(event());
        assert!(changed.backend);
        assert_eq!(
            InspectorReads::invalidated(changed, state.drawer.visible()),
            InspectorReads::default()
        );

        state.drawer.open = true;
        state.drawer.active = DrawerKind::Changes;
        let changed = state.apply_chat_event(event());
        assert_eq!(
            InspectorReads::invalidated(changed, state.drawer.visible()),
            InspectorReads::default()
        );

        state.drawer.active = DrawerKind::Session;
        let changed = state.apply_chat_event(event());
        assert_eq!(
            InspectorReads::invalidated(changed, state.drawer.visible()),
            InspectorReads {
                changes: false,
                panel: Some(DrawerKind::Session),
            }
        );
    }
}
