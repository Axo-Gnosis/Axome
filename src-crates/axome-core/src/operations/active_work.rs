use crate::errors::ApiError;
use crate::events::HostEvent;
use crate::host::Host;
use crate::services::{completed_runs::RunIdentity, folders::resolve_folder, pty::PtyRunState};
use axome_protocol::{
    active_work::ActiveWorkSnapshot,
    pty::{CompletedTerminalItem, PtyKind, TerminalAction},
};

impl Host {
    pub fn active_work_list(&self) -> Result<ActiveWorkSnapshot, ApiError> {
        let chats = self.axo.active_chats();
        let run_ids = self.pty.live_run_ids();
        let terminals = self.runs.describe_active(&run_ids);
        Ok(ActiveWorkSnapshot { chats, terminals })
    }

    pub fn list_completed_terminals(
        &self,
        folder_path: String,
    ) -> Result<Vec<CompletedTerminalItem>, ApiError> {
        self.runs
            .completed(&resolve_folder(&folder_path)?, &self.pty)
    }

    /// Stop keeps the finished run; Close discards it and is idempotent.
    pub fn terminal_action(
        &self,
        folder_path: String,
        run_id: String,
        terminal: PtyKind,
        action: TerminalAction,
    ) -> Result<(), ApiError> {
        let expected = RunIdentity {
            folder: resolve_folder(&folder_path)?,
            kind: terminal,
        };
        let closed_finished = self.runs.with_run(&run_id, |runs| match action {
            TerminalAction::Stop => runs.finish(&run_id, &expected, &self.pty).map(|()| false),
            TerminalAction::Close => {
                let live = self.pty.run_state(&run_id) == Some(PtyRunState::Live);
                let closed = runs.close(&run_id, &expected, &self.pty)?;
                self.forget_run(&run_id);
                Ok(closed && !live)
            }
        })?;
        // A live run's exit or removal already reports its liveness change.
        if closed_finished {
            self.emit(HostEvent::ActiveWorkChanged);
        }
        Ok(())
    }
}
