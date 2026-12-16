use super::App;
use crate::state::{AppState, DrawerKind};
use crate::transcript::build_turn_change_groups;
use anyhow::Result;
use axome_protocol::memory::{MemoryCaptureQuery, MemoryCaptureRun};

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

impl App<'_> {
    pub(super) async fn refresh_inspector(&mut self, kind: DrawerKind) {
        self.refresh_reads(
            kind == DrawerKind::Changes,
            matches!(kind, DrawerKind::Changes | DrawerKind::Plan),
            Some(kind),
        )
        .await;
    }

    async fn read_changes(
        &self,
        chat: &axome_protocol::chat::ChatState,
    ) -> Result<axome_protocol::chat::ChatChanges> {
        self.backend
            .chat_changes(
                self.state.folder.clone(),
                chat.session_id.clone(),
                build_turn_change_groups(&chat.entries),
            )
            .await
    }

    async fn read_local_files(&self, id: &str) -> Result<axome_protocol::chat::ChatLocalFiles> {
        self.backend
            .chat_local_files(self.state.folder.clone(), id.into())
            .await
    }

    async fn read_context(&self, id: &str) -> Result<axome_protocol::chat::ChatContextDetails> {
        self.backend
            .chat_context_details(self.state.folder.clone(), id.into())
            .await
    }

    async fn read_captures(&self, id: &str) -> Result<Vec<MemoryCaptureRun>> {
        self.backend
            .memory_captures(MemoryCaptureQuery {
                session_id: Some(id.into()),
                bank: None,
                limit: CAPTURE_LIMIT,
            })
            .await
    }

    pub(super) async fn refresh_reads(
        &mut self,
        changes: bool,
        local: bool,
        visible: Option<DrawerKind>,
    ) {
        let id = self.state.session_id();
        let memory = visible == Some(DrawerKind::Memory);
        let notes_needed = visible == Some(DrawerKind::Notes);
        let (changes, files, context, captures, status, extensions, notes) = tokio::join!(
            for_session(changes, self.state.chat.as_ref(), |chat| self
                .read_changes(chat)),
            for_session(local, id, |id| self.read_local_files(id)),
            for_session(visible == Some(DrawerKind::Session), id, |id| self
                .read_context(id)),
            for_session(memory, id, |id| self.read_captures(id)),
            when(memory, self.backend.memory_status()),
            when(visible == Some(DrawerKind::Extensions), async {
                self.backend
                    .axo_extensions_get(Some(self.state.folder.clone()))
                    .await
            }),
            when(
                notes_needed,
                self.backend.notes_list(self.state.folder.clone())
            ),
        );
        if let Some(result) = changes {
            self.state.changes = self.state.read_result("changes", result);
        }
        if let Some(result) = context {
            self.state.context_details = self.state.read_result("context", result);
        }
        if let Some(result) = captures {
            self.state.memory_captures = self
                .state
                .read_result("captures", result)
                .unwrap_or_default();
        }
        if let Some(result) = status {
            self.state.memory_status = self.state.read_result("memory status", result);
        }
        if let Some(result) = extensions {
            self.state.extensions = self.state.read_result("extensions", result);
        }
        if let Some(result) = notes {
            if let Some(list) = self.state.read_result("notes", result) {
                self.state.notes = list;
            }
        }
        if let Some(result) = files {
            self.state.local_files = self.state.read_result("local files", result);
            self.refresh_preview().await;
        }
    }
}

async fn when<T>(enabled: bool, read: impl std::future::Future<Output = T>) -> Option<T> {
    if enabled {
        Some(read.await)
    } else {
        None
    }
}

async fn for_session<'a, T: ?Sized, F: std::future::Future>(
    enabled: bool,
    id: Option<&'a T>,
    read: impl FnOnce(&'a T) -> F,
) -> Option<F::Output> {
    if enabled {
        Some(read(id?).await)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::memory::{MemoryCaptureTrigger, MemoryCapturedFact, MemoryFactOutcome};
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
}
