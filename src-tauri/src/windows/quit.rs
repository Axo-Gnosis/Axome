//! All live workbenches vote, including those still loading. Each document
//! watches the latest round; reload or destruction drops its sender.

use super::{WindowRecords, Windows};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Round {
    Prepare,
    Validate,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct QuitRequest {
    attempt: u64,
    round: Round,
}

pub(super) struct Attempt {
    request: QuitRequest,
    deadline: Instant,
    pending: HashSet<String>,
}

impl WindowRecords {
    fn start(&mut self) -> Option<QuitRequest> {
        if self.exiting
            || self.quit.is_some()
            || self.creating != 0
            || self.windows.is_empty()
            || self.windows.values().any(|window| window.closing)
        {
            return None;
        }
        self.quitting_sequence += 1;
        let request = QuitRequest {
            attempt: self.quitting_sequence,
            round: Round::Prepare,
        };
        self.quit = Some(Attempt {
            request,
            deadline: Instant::now() + TIMEOUT,
            pending: self.windows.keys().cloned().collect(),
        });
        self.publish();
        Some(request)
    }

    fn publish(&self) {
        let current = self.quit.as_ref().map(|quit| quit.request);
        for window in self.windows.values() {
            if let Some(sender) = &window.quit {
                sender.send_replace(current);
            }
        }
    }

    pub(super) fn abort(&mut self) {
        if self.quit.take().is_some() {
            self.publish();
        }
    }
}

impl Windows {
    pub(crate) fn quitting(&self) -> bool {
        let records = self.records.lock();
        records.exiting || records.quit.is_some()
    }

    pub(crate) fn generation(&self, label: &str) -> Result<String, String> {
        Ok(self.records.lock().window_mut(label)?.generation.clone())
    }

    pub(crate) fn close_state(&self, label: &str, generation: &str, closing: bool) -> bool {
        let mut records = self.records.lock();
        if records.exiting {
            return false;
        }
        let quitting = records.quit.is_some();
        let Some(window) = records.windows.get_mut(label) else {
            return false;
        };
        if window.generation != generation || window.closing == closing {
            return false;
        }
        if quitting {
            records.abort();
            return false;
        }
        window.closing = closing;
        true
    }

    pub(crate) async fn wait_for_quit(
        &self,
        label: &str,
        generation: &str,
        previous: Option<QuitRequest>,
    ) -> Result<Option<QuitRequest>, String> {
        let mut receiver = {
            let mut records = self.records.lock();
            let current = records.quit.as_ref().map(|quit| quit.request);
            let window = records.window_mut(label)?;
            if window.generation != generation {
                return Err("Stale workbench document".into());
            }
            window
                .quit
                .get_or_insert_with(|| watch::Sender::new(current))
                .subscribe()
        };
        let next = receiver
            .wait_for(|request| *request != previous)
            .await
            .map_err(|_| "Workbench document closed")?;
        Ok(*next)
    }

    pub(crate) fn quit_pending(&self, label: &str, generation: &str, attempt: u64) -> bool {
        let records = self.records.lock();
        records
            .quit
            .as_ref()
            .is_some_and(|quit| quit.request.attempt == attempt)
            && records
                .windows
                .get(label)
                .is_some_and(|window| window.generation == generation)
    }

    /// True only for the final vote that committed the manifest. Exit outside the lock.
    pub(crate) fn vote(
        &self,
        label: &str,
        generation: &str,
        request: QuitRequest,
        approve: bool,
    ) -> bool {
        let mut records = self.records.lock();
        let records = &mut *records;
        let Some(quit) = &mut records.quit else {
            return false;
        };
        if quit.request.attempt != request.attempt {
            return false;
        }
        // A veto can revoke a previous yes right up to commit.
        if !approve
            || quit.request != request
            || Instant::now() >= quit.deadline
            || !records
                .windows
                .get(label)
                .is_some_and(|window| window.generation == generation)
            || !quit.pending.remove(label)
        {
            records.abort();
            return false;
        }
        if !quit.pending.is_empty() {
            return false;
        }
        if request.round == Round::Prepare {
            // An early approval may have gone stale during a sibling's prompt.
            quit.request.round = Round::Validate;
            quit.pending.extend(records.windows.keys().cloned());
            records.publish();
            return false;
        }
        if let Err(error) = self.commit_exit(records) {
            tracing::error!(%error, "Cannot quit without saving the window manifest");
            records.abort();
            return false;
        }
        true
    }
}

pub(crate) fn request_quit(app: &AppHandle) {
    let Some(request) = app.state::<Windows>().records.lock().start() else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(TIMEOUT).await;
        let windows = app.state::<Windows>();
        let mut records = windows.records.lock();
        if records.quitting_sequence == request.attempt {
            records.abort();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::tests::{add_window, windows_in};
    use super::*;

    #[tokio::test]
    async fn loading_sibling_votes_before_validation_and_only_unanimity_commits() {
        let dir = tempfile::tempdir().unwrap();
        let windows = windows_in(&dir);
        add_window(&windows, "a", 1);
        add_window(&windows, "b", 2);
        let wait = |label, previous| windows.wait_for_quit(label, "generation", previous);
        let prepare = windows.records.lock().start().unwrap();
        assert_eq!(wait("a", None).await.unwrap(), Some(prepare));
        let approve = |label, request| windows.vote(label, "generation", request, true);
        assert!(!approve("a", prepare));
        assert_eq!(wait("b", None).await.unwrap(), Some(prepare));
        assert!(!approve("b", prepare));
        let validate = wait("a", Some(prepare)).await.unwrap().unwrap();
        assert_eq!(validate.round, Round::Validate);
        assert!(!approve("a", validate));
        assert!(!windows.manifest_path.exists());
        assert!(approve("b", validate));
        assert!(!approve("b", validate));
        windows.mark_destroyed("b");
        windows.request_exit().unwrap();
        assert_eq!(windows.load_manifest().unwrap().windows.len(), 2);
    }

    #[tokio::test]
    async fn reload_veto_timeout_and_ordinary_close_invalidate_consent() {
        let dir = tempfile::tempdir().unwrap();
        let windows = windows_in(&dir);
        add_window(&windows, "a", 1);
        let start = || windows.records.lock().start().unwrap();
        let first = start();
        windows.mark_loading("a");
        assert!(windows
            .wait_for_quit("a", "generation", None)
            .await
            .is_err());
        let generation = windows.generation("a").unwrap();
        let vote = |request, approve| windows.vote("a", &generation, request, approve);
        let second = start();
        assert!(!vote(first, true));
        assert!(windows.quitting());
        assert!(!vote(second, true));
        assert!(!vote(second, false));
        assert_eq!(
            windows
                .wait_for_quit("a", &generation, Some(second))
                .await
                .unwrap(),
            None
        );
        let third = start();
        windows.records.lock().quit.as_mut().unwrap().deadline = Instant::now();
        assert!(!vote(third, true));
        start();
        assert!(!windows.close_state("a", &generation, true));
        assert!(windows.close_state("a", &generation, true));
        assert!(windows.records.lock().start().is_none());
        assert!(!windows.manifest_path.exists());
    }

    #[test]
    fn manifest_failure_cancels_even_after_validation() {
        let dir = tempfile::tempdir().unwrap();
        let windows = windows_in(&dir);
        std::fs::write(dir.path().join("desktop"), "not a directory").unwrap();
        add_window(&windows, "a", 1);
        let mut request = windows.records.lock().start().unwrap();
        for round in [Round::Prepare, Round::Validate] {
            request.round = round;
            assert!(!windows.vote("a", "generation", request, true));
        }
        assert!(!windows.quitting());
        assert!(windows.close_state("a", "generation", true));
    }
}
