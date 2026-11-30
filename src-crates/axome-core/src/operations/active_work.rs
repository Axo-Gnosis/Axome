use crate::errors::ApiError;
use crate::host::Host;
use axome_protocol::active_work::ActiveWorkSnapshot;

impl Host {
    pub fn active_work_list(&self) -> Result<ActiveWorkSnapshot, ApiError> {
        let chats = self.axo.active_chats();
        let run_ids = self.pty.live_run_ids();
        let terminals = self.runs.describe_active(&run_ids);
        Ok(ActiveWorkSnapshot {
            chats,
            terminals,
            unreachable: Vec::new(),
        })
    }
}
