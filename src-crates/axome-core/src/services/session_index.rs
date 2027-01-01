//! Machine-wide root chat index, refreshed by a startup sweep and per-folder events.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use axome_protocol::session::{
    ChatList, ChatRow, ChatRunSummary, LastMessage, MessageRole, SettledOutcome,
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use tokio::{
    runtime::Handle,
    sync::{RwLock, Semaphore},
    task::AbortHandle,
};

use crate::{
    errors::ApiError,
    events::{deliver, EventSink, HostEvent},
    services::{
        axo::{history::HistoryRow, AxoService},
        db::DatabaseService,
        folders::resolve_folder,
    },
};

/// Adds a folder's listed rows; the caller has already deleted the rows they replace.
fn insert_rows(
    tx: &Transaction<'_>,
    folder: &str,
    sessions: &[HistoryRow],
    skipped: usize,
) -> rusqlite::Result<()> {
    if skipped != 0 {
        tracing::warn!(folder, skipped, "some chat journals could not be read");
    }
    {
        let mut insert = tx.prepare(
            "INSERT INTO indexed_sessions
               (folder_path, session_id, title, updated_at, model, last_message, last_message_role,
                message_count, icon, run_id, run_outcome, run_detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )?;
        for session in sessions {
            let preview = session.last_message.as_ref();
            let run = session.last_run.as_ref();
            insert.execute(params![
                folder,
                session.id,
                session.title,
                session.updated_at,
                session.model,
                preview.map(|message| message.text.as_str()),
                preview.map(|message| match message.role {
                    MessageRole::User => "user",
                    MessageRole::Agent => "agent",
                }),
                session.message_count,
                session.icon,
                run.map(|run| run.run_id.as_str()),
                run.map(|run| outcome_text(run.outcome)),
                run.and_then(|run| run.detail.as_deref()),
            ])?;
        }
    }
    Ok(())
}

// Older SQLite cache rows can contain invalid UTF-8 even in TEXT columns.
fn text(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(row.get_ref(index)?.as_str().ok().map(str::to_owned))
}

fn outcome_text(outcome: SettledOutcome) -> &'static str {
    match outcome {
        SettledOutcome::Done => "done",
        SettledOutcome::Failed => "failed",
        SettledOutcome::Interrupted => "interrupted",
    }
}

fn read_chats(conn: &Connection) -> rusqlite::Result<Vec<ChatRow>> {
    let mut statement = conn.prepare(
        "SELECT i.folder_path, i.session_id, i.title, i.updated_at, i.model,
                i.last_message, i.last_message_role, i.message_count, i.icon, COALESCE(f.done, 0),
                i.run_id, i.run_outcome, i.run_detail, f.unseen_run_id
         FROM indexed_sessions i LEFT JOIN chat_flags f USING (session_id)
         ORDER BY i.updated_at DESC, i.session_id",
    )?;
    let rows = statement.query_map([], |row| {
        let (Some(folder_path), Some(session_id)) = (text(row, 0)?, text(row, 1)?) else {
            return Ok(None);
        };
        let role = match row.get_ref(6)?.as_str().ok() {
            Some("user") => Some(MessageRole::User),
            Some("agent") => Some(MessageRole::Agent),
            _ => None,
        };
        let done: i64 = row.get(9)?;
        let outcome = match row.get_ref(11)?.as_str().ok() {
            Some("done") => Some(SettledOutcome::Done),
            Some("failed") => Some(SettledOutcome::Failed),
            Some("interrupted") => Some(SettledOutcome::Interrupted),
            _ => None,
        };
        let last_run = match (text(row, 10)?, outcome) {
            (Some(run_id), Some(outcome)) if !run_id.is_empty() => Some(ChatRunSummary {
                run_id,
                outcome,
                detail: text(row, 12)?,
            }),
            _ => None,
        };
        Ok(Some(ChatRow {
            folder_path,
            folder_exists: false,
            session_id,
            title: text(row, 2)?,
            updated_at: text(row, 3)?,
            model: text(row, 4)?,
            last_message: role
                .zip(text(row, 5)?)
                .map(|(role, text)| LastMessage { role, text }),
            message_count: row.get(7)?,
            icon: text(row, 8)?,
            done: done != 0,
            last_run,
            unseen_run_id: text(row, 13)?,
        }))
    })?;
    rows.filter_map(Result::transpose).collect()
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Target {
    Folder(PathBuf),
    Sweep,
}

const WORKERS: u32 = 2;

struct Job {
    dirty: bool,
    abort: AbortHandle,
}

#[derive(Default)]
struct Jobs {
    closed: bool,
    active: HashMap<Target, Job>,
}

pub(crate) struct SessionIndexService {
    db: Arc<DatabaseService>,
    events: EventSink<HostEvent>,
    axo: Arc<AxoService>,
    admission: Arc<RwLock<()>>,
    runtime: OnceLock<Handle>,
    permits: Semaphore,
    jobs: Mutex<Jobs>,
}

impl SessionIndexService {
    pub(crate) fn new(
        db: Arc<DatabaseService>,
        events: EventSink<HostEvent>,
        axo: Arc<AxoService>,
        admission: Arc<RwLock<()>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            events,
            axo,
            admission,
            runtime: OnceLock::new(),
            permits: Semaphore::new(WORKERS as usize),
            jobs: Mutex::new(Jobs::default()),
        })
    }

    fn runtime(&self) -> Option<&Handle> {
        self.runtime.get().or_else(|| {
            let handle = Handle::try_current().ok()?;
            Some(self.runtime.get_or_init(|| handle))
        })
    }

    // ponytail: payload-less ChatsChanged makes every client refetch the whole list per
    // change; send changed rows or a folder scope if lists get large.
    pub(crate) fn emit(&self) {
        if !self.jobs.lock().closed {
            deliver(&self.events, HostEvent::ChatsChanged);
        }
    }

    pub(crate) fn shutdown(&self) {
        let mut jobs = self.jobs.lock();
        jobs.closed = true;
        for (_, job) in jobs.active.drain() {
            job.abort.abort();
        }
    }

    pub(crate) fn schedule(self: &Arc<Self>, folder: &Path) {
        self.enqueue(Target::Folder(folder.to_owned()));
    }

    pub(crate) fn sweep(self: &Arc<Self>) {
        self.enqueue(Target::Sweep);
    }

    fn enqueue(self: &Arc<Self>, target: Target) {
        let Some(handle) = self.runtime() else {
            tracing::warn!(
                ?target,
                "session index refresh requested outside any runtime"
            );
            return;
        };
        let mut jobs = self.jobs.lock();
        if jobs.closed {
            return;
        }
        if let Some(job) = jobs.active.get_mut(&target) {
            job.dirty = true;
            return;
        }
        let task = handle.spawn(Arc::clone(self).drain(target.clone()));
        jobs.active.insert(
            target,
            Job {
                dirty: false,
                abort: task.abort_handle(),
            },
        );
    }

    async fn drain(self: Arc<Self>, target: Target) {
        // A stale sweep must never overwrite a newer folder refresh.
        let permits = if matches!(target, Target::Sweep) {
            WORKERS
        } else {
            1
        };
        loop {
            let Ok(permit) = self.permits.acquire_many(permits).await else {
                return;
            };
            // Keep admission with the blocking scan even if the waiting task is cancelled.
            // Teardown waits for exclusive admission, so a background holder of this shared
            // hold must stay bounded file I/O: never build the engine or wait on it here.
            let admission = Arc::clone(&self.admission).read_owned().await;
            let this = Arc::clone(&self);
            let scan = target.clone();
            match tokio::task::spawn_blocking(move || {
                let _admission = admission;
                this.pass(&scan)
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(?target, %error, "session index refresh failed")
                }
                Err(error) => {
                    tracing::warn!(?target, %error, "session index worker failed")
                }
            }
            drop(permit);
            let again = {
                let mut jobs = self.jobs.lock();
                let Some(job) = jobs.active.get_mut(&target) else {
                    return;
                };
                let again = std::mem::take(&mut job.dirty);
                if !again {
                    jobs.active.remove(&target);
                }
                again
            };
            self.emit();
            if !again {
                return;
            }
        }
    }

    fn pass(&self, target: &Target) -> Result<(), ApiError> {
        if self.jobs.lock().closed {
            return Ok(());
        }
        match target {
            Target::Sweep => {
                // ponytail: a sweep re-summarizes every root journal once per service start; persist (len, mtime) per row if startup scans get slow
                let listing = self.axo.list_all_history().map_err(ApiError::Internal)?;
                self.save_sweep(listing)
            }
            Target::Folder(folder) => {
                let listing = match resolve_folder(&folder.to_string_lossy()) {
                    Ok(current) if current == *folder => self.axo.list_history(folder),
                    Ok(_) => Err(format!("Folder changed: {}", folder.display())),
                    Err(error) => Err(error.to_string()),
                };
                let folder = folder.to_string_lossy();
                let db = self.db.write();
                // Serialize the final write with shutdown: aborting cannot stop a blocking worker.
                let jobs = self.jobs.lock();
                if !jobs.closed {
                    let result = listing.and_then(|(rows, skipped)| {
                        let tx = db
                            .conn()
                            .unchecked_transaction()
                            .map_err(|e| e.to_string())?;
                        tx.execute(
                            "DELETE FROM indexed_sessions WHERE folder_path = ?1",
                            [&*folder],
                        )
                        .and_then(|_| insert_rows(&tx, &folder, &rows, skipped))
                        .and_then(|_| tx.commit())
                        .map_err(|e| e.to_string())
                    });
                    result.map_err(ApiError::Internal)?;
                }
                Ok(())
            }
        }
    }

    fn save_sweep(&self, listing: Vec<(PathBuf, Vec<HistoryRow>, usize)>) -> Result<(), ApiError> {
        let db = self.db.write();
        let jobs = self.jobs.lock();
        if jobs.closed {
            return Ok(());
        }
        let tx = db.conn().unchecked_transaction()?;
        tx.execute("DELETE FROM indexed_sessions", [])?;
        for (folder, rows, skipped) in listing {
            insert_rows(&tx, &folder.to_string_lossy(), &rows, skipped)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn folder_ready(&self, folder: &Path) -> bool {
        let jobs = self.jobs.lock();
        !jobs.active.contains_key(&Target::Sweep)
            && !jobs.active.contains_key(&Target::Folder(folder.to_owned()))
    }

    pub(crate) fn list(&self) -> Result<ChatList, ApiError> {
        let refreshing = !self.jobs.lock().active.is_empty();
        let mut chats = read_chats(self.db.read().conn())?;
        let mut folder_exists = HashMap::<String, bool>::new();
        for chat in &mut chats {
            chat.folder_exists = *folder_exists
                .entry(chat.folder_path.clone())
                .or_insert_with(|| Path::new(&chat.folder_path).is_dir());
        }
        Ok(ChatList { chats, refreshing })
    }

    pub(crate) fn contains(&self, id: &str) -> Result<bool, ApiError> {
        Ok(self.db.read().conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM indexed_sessions WHERE session_id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn is_done(&self, id: &str) -> bool {
        self.db
            .read()
            .conn()
            .query_row(
                "SELECT done FROM chat_flags WHERE session_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map(|done| done == Some(1))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, id, "cannot check Done; keeping chat read-only");
                true
            })
    }

    fn write_flags(
        &self,
        id: &str,
        write: impl FnOnce(&Connection) -> rusqlite::Result<usize>,
    ) -> Result<bool, ApiError> {
        let db = self.db.write();
        let jobs = self.jobs.lock();
        if jobs.closed {
            return Err(ApiError::Internal("session index is shut down".into()));
        }
        let tx = db.conn().unchecked_transaction()?;
        let changed = write(&tx)? != 0;
        tx.execute(
            "DELETE FROM chat_flags WHERE session_id = ?1 AND done = 0 AND unseen_run_id IS NULL",
            [id],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    /// Persists Done without emitting a change event, for a caller holding a lock no event may be
    /// delivered under; it calls `emit` once that lock is released if this returns `true`.
    /// Only an explicit reopen (`done == false`) can clear Done.
    pub(crate) fn write_done(&self, id: &str, done: bool) -> Result<bool, ApiError> {
        self.write_flags(id, |conn| {
            if done {
                conn.execute(
                    "INSERT INTO chat_flags (session_id, done) VALUES (?1, 1)
                     ON CONFLICT (session_id) DO UPDATE SET done = 1, unseen_run_id = NULL
                     WHERE done = 0",
                    [id],
                )
            } else {
                conn.execute(
                    "UPDATE chat_flags SET done = 0 WHERE session_id = ?1 AND done = 1",
                    [id],
                )
            }
        })
    }

    pub(crate) fn mark_unseen(&self, id: &str, run_id: &str) -> Result<bool, ApiError> {
        self.update_unseen(
            id,
            run_id,
            "INSERT INTO chat_flags (session_id, unseen_run_id) VALUES (?1, ?2)
             ON CONFLICT (session_id) DO UPDATE SET unseen_run_id = excluded.unseen_run_id
             WHERE done = 0 AND unseen_run_id IS NOT excluded.unseen_run_id",
        )
    }

    /// Acknowledge only the completion the client saw.
    pub(crate) fn mark_seen(&self, id: &str, run_id: &str) -> Result<bool, ApiError> {
        self.update_unseen(
            id,
            run_id,
            "UPDATE chat_flags SET unseen_run_id = NULL
             WHERE session_id = ?1 AND unseen_run_id = ?2",
        )
    }

    fn update_unseen(&self, id: &str, run_id: &str, sql: &str) -> Result<bool, ApiError> {
        let changed = self.write_flags(id, |conn| conn.execute(sql, params![id, run_id]))?;
        if changed {
            self.emit();
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{services::notes::NotesService, HostDirs};
    use axome_protocol::server_config::Supervision;

    fn fixture() -> (
        tempfile::TempDir,
        Arc<SessionIndexService>,
        tokio::sync::mpsc::UnboundedReceiver<()>,
    ) {
        fixture_in(tempfile::tempdir().unwrap())
    }

    fn fixture_in(
        dir: tempfile::TempDir,
    ) -> (
        tempfile::TempDir,
        Arc<SessionIndexService>,
        tokio::sync::mpsc::UnboundedReceiver<()>,
    ) {
        let db = Arc::new(DatabaseService::new(dir.path().join("test.db")).unwrap());
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        let events: EventSink<HostEvent> = Arc::new(move |event| {
            if let HostEvent::ChatsChanged = event {
                let _ = send.send(());
            }
            Ok(())
        });
        let axo = AxoService::new(
            Arc::clone(&db),
            HostDirs::under(dir.path()),
            Supervision::ProcessGroup,
            None,
            Arc::clone(&events),
            NotesService::new(Arc::clone(&events)),
            Arc::new(axome_browser::BrowserService::new()),
            crate::services::share::ShareService::noop(
                HostDirs::under(dir.path()),
                Arc::clone(&events),
            ),
        );
        let service = SessionIndexService::new(db, events, axo, Arc::new(RwLock::new(())));
        (dir, service, receive)
    }

    fn listing(folder: &str, id: &str, time: &str) -> (PathBuf, Vec<HistoryRow>, usize) {
        (
            folder.into(),
            vec![HistoryRow {
                id: id.into(),
                updated_at: Some(time.into()),
                ..Default::default()
            }],
            0,
        )
    }

    #[test]
    fn list_spans_folders_with_flags() {
        let (_dir, index, _) = fixture();
        index.save_sweep(vec![]).unwrap();
        index
            .save_sweep(vec![listing("/a", "one", "t1"), listing("/b", "two", "t2")])
            .unwrap();
        assert!(index.write_done("one", true).unwrap());
        assert!(index.mark_unseen("two", "a").unwrap());
        let chats = index.list().unwrap().chats;
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].folder_path, "/b");
        assert!(chats[0].unseen_run_id.is_some());
        assert_eq!(chats[1].folder_path, "/a");
        assert!(chats[1].done);
        assert!(index.mark_seen("two", "a").unwrap());
        assert!(!index.mark_seen("two", "a").unwrap());
    }

    #[test]
    fn seen_is_bound_to_the_observed_completion_and_keeps_the_indexed_failure() {
        let (dir, index, changes) = fixture();
        let mut folder = listing("/a", "one", "t1");
        let chat = || index.list().unwrap().chats.pop().unwrap();
        let reply = ChatRunSummary {
            run_id: "a".into(),
            outcome: SettledOutcome::Done,
            detail: Some("Previous answer".into()),
        };
        folder.1[0].last_run = Some(reply.clone());
        index.save_sweep(vec![folder.clone()]).unwrap();
        assert!(index.mark_unseen("one", "a").unwrap());
        assert!(!index.mark_unseen("one", "a").unwrap());
        assert_eq!(chat().unseen_run_id.as_deref(), Some("a"));

        // Notification arrives before the index has refreshed.
        assert!(index.mark_unseen("one", "b").unwrap());
        assert_eq!(chat().last_run, Some(reply));
        assert!(!index.mark_seen("one", "a").unwrap());
        assert_eq!(changes.len(), 2);

        let failure = ChatRunSummary {
            run_id: "b".into(),
            outcome: SettledOutcome::Failed,
            detail: Some("Connection lost".into()),
        };
        folder.1[0].last_run = Some(failure.clone());
        index.save_sweep(vec![folder]).unwrap();
        let unread = chat();
        assert_eq!(unread.unseen_run_id.as_deref(), Some("b"));
        assert_eq!(unread.last_run.as_ref(), Some(&failure));
        assert!(index.mark_seen("one", "b").unwrap());
        let seen = chat();
        assert_eq!(seen.unseen_run_id, None);
        assert_eq!(seen.last_run, Some(failure));
        assert_eq!(changes.len(), 3);

        drop(index);
        let (_dir, restarted, _) = fixture_in(dir);
        assert_eq!(restarted.list().unwrap().chats, [seen]);
        restarted
            .save_sweep(vec![listing("/a", "one", "t2")])
            .unwrap();
        assert!(restarted.list().unwrap().chats[0].last_run.is_none());
    }

    #[test]
    fn done_clears_unseen_and_blocks_new_unread() {
        let (_dir, index, changes) = fixture();
        index.save_sweep(vec![listing("/a", "one", "t1")]).unwrap();
        assert!(index.mark_unseen("one", "a").unwrap());
        assert_eq!(
            index.list().unwrap().chats[0].unseen_run_id.as_deref(),
            Some("a")
        );
        assert!(index.write_done("one", true).unwrap());
        assert!(!index.mark_unseen("one", "b").unwrap());
        let chat = index.list().unwrap().chats.pop().unwrap();
        assert!(chat.done);
        assert_eq!(chat.unseen_run_id, None);
        assert_eq!(changes.len(), 1);
        assert!(!index.write_done("one", true).unwrap());
        assert!(index.is_done("one"));
        assert_eq!(changes.len(), 1);
        assert!(index.write_done("one", false).unwrap());
        assert!(!index.is_done("one"));
        assert_eq!(changes.len(), 1);
        let flag_rows: i64 = index
            .db
            .read()
            .conn()
            .query_row(
                "SELECT count(*) FROM chat_flags WHERE session_id = 'one'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(flag_rows, 0);
    }

    /// Done and unseen flags live outside `indexed_sessions`, so sweeps and failed sweeps
    /// must leave them intact and must not infer flags from journals.
    #[test]
    fn chat_flags_survive_sweep_and_stay_done_or_unseen() {
        let (_dir, index, _) = fixture();
        let flags = |chats: &[ChatRow]| -> Vec<_> {
            let mut rows: Vec<_> = chats
                .iter()
                .map(|chat| {
                    (
                        chat.session_id.clone(),
                        chat.done,
                        chat.unseen_run_id.clone(),
                    )
                })
                .collect();
            rows.sort();
            rows
        };
        index
            .save_sweep(vec![
                (
                    "/a".into(),
                    vec![
                        HistoryRow {
                            id: "done".into(),
                            updated_at: Some("t3".into()),
                            ..Default::default()
                        },
                        HistoryRow {
                            id: "plain".into(),
                            updated_at: Some("t1".into()),
                            ..Default::default()
                        },
                    ],
                    0,
                ),
                listing("/b", "unseen", "t2"),
            ])
            .unwrap();
        assert!(index.write_done("done", true).unwrap());
        assert!(index.mark_unseen("unseen", "r1").unwrap());
        assert!(index.is_done("done"));
        assert!(!index.is_done("unseen"));
        assert!(!index.is_done("plain"));

        let before = index.list().unwrap().chats;
        assert_eq!(
            flags(&before),
            [
                ("done".into(), true, None),
                ("plain".into(), false, None),
                ("unseen".into(), false, Some("r1".into())),
            ]
        );

        let mut bad = listing("/b", "bad", "t4");
        bad.1.push(bad.1[0].clone());
        assert!(index
            .save_sweep(vec![listing("/a", "new", "t4"), bad])
            .is_err());
        assert_eq!(index.list().unwrap().chats, before);
        assert!(index.is_done("done"));
        assert!(!index.is_done("unseen"));
        assert!(!index.is_done("plain"));

        // `/a` is gone from disk; `/b` gained a chat and `unseen` gained an interrupted run.
        let interruption = ChatRunSummary {
            run_id: "recovered".into(),
            outcome: SettledOutcome::Interrupted,
            detail: None,
        };
        index
            .save_sweep(vec![(
                "/b".into(),
                ["unseen", "new"]
                    .map(|id| HistoryRow {
                        id: id.into(),
                        updated_at: Some("t5".into()),
                        last_run: (id == "unseen").then(|| interruption.clone()),
                        ..Default::default()
                    })
                    .into(),
                0,
            )])
            .unwrap();
        let after = index.list().unwrap().chats;
        assert_eq!(
            flags(&after),
            [
                ("new".into(), false, None),
                ("unseen".into(), false, Some("r1".into())),
            ]
        );
        let unseen = after
            .iter()
            .find(|chat| chat.session_id == "unseen")
            .unwrap();
        assert_eq!(unseen.last_run.as_ref(), Some(&interruption));
        assert!(index.is_done("done"));

        // Re-indexing `done` later preserves its flag.
        index.save_sweep(vec![listing("/a", "done", "t6")]).unwrap();
        assert_eq!(
            flags(&index.list().unwrap().chats),
            [("done".into(), true, None)]
        );
    }

    #[test]
    fn failed_replacement_rolls_back_the_whole_sweep() {
        let (_dir, index, _) = fixture();
        index.save_sweep(vec![listing("/a", "one", "t1")]).unwrap();
        let before = index.list().unwrap();
        let mut bad = listing("/b", "bad", "t2");
        bad.1.push(bad.1[0].clone());
        assert!(index
            .save_sweep(vec![listing("/a", "new", "t2"), bad])
            .is_err());
        assert_eq!(index.list().unwrap(), before);
    }

    #[tokio::test]
    async fn overlapping_refreshes_complete_again_and_shutdown_fences_a_late_pass() {
        let (dir, service, mut receive) = fixture();
        let permits = service.permits.acquire_many(2).await.unwrap();
        service.schedule(dir.path());
        service.schedule(dir.path());
        assert!(service.list().unwrap().refreshing);
        assert!(!service.folder_ready(dir.path()));
        assert!(service.folder_ready(Path::new("/other")));
        assert!(receive.try_recv().is_err());
        drop(permits);
        for _ in 0..2 {
            tokio::time::timeout(std::time::Duration::from_secs(10), receive.recv())
                .await
                .unwrap()
                .unwrap();
        }
        assert!(!service.list().unwrap().refreshing);
        assert!(service.folder_ready(dir.path()));
        let _permits = service.permits.acquire_many(WORKERS).await.unwrap();
        service.sweep();
        assert!(!service.folder_ready(dir.path()));
        assert!(!service.folder_ready(Path::new("/other")));
        service.shutdown();
        service
            .save_sweep(vec![listing("/a", "late", "t1")])
            .unwrap();
        assert!(!service.contains("late").unwrap());
    }
}
