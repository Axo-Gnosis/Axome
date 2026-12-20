//! Machine-wide root chat index, refreshed by a startup sweep and per-folder events.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use axome_protocol::session::{ChatList, ChatRow, LastMessage, MessageRole};
use chrono::{SecondsFormat, Utc};
use parking_lot::Mutex;
use rusqlite::{params, Connection, Row, Transaction};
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

fn commit_listing(
    tx: &Transaction<'_>,
    folder: &str,
    refreshed_at: &str,
    sessions: &[HistoryRow],
    skipped: usize,
) -> rusqlite::Result<()> {
    let warning = match skipped {
        0 => None,
        1 => Some("1 history entry couldn't be read".into()),
        count => Some(format!("{count} history entries couldn't be read")),
    };
    tx.execute(
        "INSERT INTO session_index_folders (folder_path, refreshed_at, warning)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (folder_path) DO UPDATE SET
           refreshed_at = excluded.refreshed_at, warning = excluded.warning, error = NULL",
        params![folder, refreshed_at, warning],
    )?;
    tx.execute(
        "DELETE FROM indexed_sessions WHERE folder_path = ?1",
        [folder],
    )?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO indexed_sessions
               (folder_path, session_id, title, updated_at, model, last_message, last_message_role, message_count, icon)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        for session in sessions {
            let preview = session.last_message.as_ref();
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
            ])?;
        }
    }
    Ok(())
}

fn record_failure(conn: &Connection, folder: &str, error: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO session_index_folders (folder_path, error)
         VALUES (?1, ?2) ON CONFLICT (folder_path) DO UPDATE SET error = excluded.error",
        params![folder, error],
    )?;
    Ok(())
}

// Older SQLite cache rows can contain invalid UTF-8 even in TEXT columns.
fn text(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(row.get_ref(index)?.as_str().ok().map(str::to_owned))
}

fn read_chats(conn: &Connection) -> rusqlite::Result<Vec<ChatRow>> {
    let mut statement = conn.prepare(
        "SELECT i.folder_path, i.session_id, i.title, i.updated_at, i.model,
                i.last_message, i.last_message_role, i.message_count, i.icon, f.mark, COALESCE(f.unseen, 0)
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
        let mark = row.get_ref(9)?.as_str().ok();
        Ok(Some(ChatRow {
            folder_path,
            session_id,
            title: text(row, 2)?,
            updated_at: text(row, 3)?,
            model: text(row, 4)?,
            last_message: role
                .zip(text(row, 5)?)
                .map(|(role, text)| LastMessage { role, text }),
            message_count: row.get(7)?,
            icon: text(row, 8)?,
            pinned: mark == Some("pinned"),
            done: mark == Some("done"),
            unseen: row.get(10)?,
        }))
    })?;
    rows.filter_map(Result::transpose).collect()
}

/// A session carries at most one mark; setting one replaces the other.
#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Pinned,
    Done,
}

impl Mark {
    fn as_str(self) -> &'static str {
        match self {
            Mark::Pinned => "pinned",
            Mark::Done => "done",
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Target {
    Folder(PathBuf),
    Sweep,
}

const WORKERS: u32 = 2;

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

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

    pub(crate) fn bind_runtime(&self) {
        let _ = self.runtime();
    }

    // ponytail: payload-less ChatsChanged makes every client refetch the whole list per
    // change; send changed rows or a folder scope if lists get large.
    fn emit(&self) {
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
                        commit_listing(&tx, &folder, &now(), &rows, skipped)
                            .and_then(|_| tx.commit())
                            .map_err(|e| e.to_string())
                    });
                    if let Err(error) = result {
                        record_failure(db.conn(), &folder, &error)?;
                        return Err(ApiError::Internal(error));
                    }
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
        let stamp = now();
        let mut folders = Vec::new();
        for (folder, rows, skipped) in listing {
            let folder = folder.to_string_lossy();
            commit_listing(&tx, &folder, &stamp, &rows, skipped)?;
            folders.push(folder.into_owned());
        }
        tx.execute(
            "DELETE FROM session_index_folders WHERE folder_path NOT IN (SELECT value FROM json_each(?1))",
            [serde_json::json!(folders).to_string()],
        )?;
        // One-off for installs that predate the inbox; delete with the inbox_cutover key once they have all started this version.
        if tx.execute(
            "INSERT INTO app_state (key, value_json, updated_at) VALUES ('inbox_cutover', 'true', ?1)
             ON CONFLICT (key) DO NOTHING", [&stamp],
        )? != 0 {
            let loaded: Vec<_> = self.axo.active_chats().into_iter().map(|item| item.session_id).collect();
            tx.execute(
                "INSERT INTO chat_flags (session_id, mark, marked_at)
                 SELECT session_id, 'done', ?1 FROM indexed_sessions
                 WHERE session_id NOT IN (SELECT value FROM json_each(?2))
                 ON CONFLICT (session_id) DO NOTHING",
                params![stamp, serde_json::json!(loaded).to_string()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn list(&self) -> Result<ChatList, ApiError> {
        let refreshing = !self.jobs.lock().active.is_empty();
        let chats = read_chats(self.db.read().conn())?;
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
                "SELECT EXISTS(SELECT 1 FROM chat_flags WHERE session_id = ?1 AND mark = 'done')",
                [id],
                |row| row.get(0),
            )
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
        let changed = {
            let db = self.db.write();
            let jobs = self.jobs.lock();
            if jobs.closed {
                return Err(ApiError::Internal("session index is shut down".into()));
            }
            let tx = db.conn().unchecked_transaction()?;
            let changed = write(&tx)? != 0;
            tx.execute(
                "DELETE FROM chat_flags WHERE session_id = ?1 AND mark IS NULL AND unseen = 0",
                [id],
            )?;
            tx.commit()?;
            changed
        };
        if changed {
            self.emit();
        }
        Ok(changed)
    }

    pub(crate) fn set_mark(&self, id: &str, mark: Mark, on: bool) -> Result<(), ApiError> {
        self.write_flags(id, |conn| if on {
            conn.execute(
                "INSERT INTO chat_flags (session_id, mark, marked_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (session_id) DO UPDATE SET mark = excluded.mark, marked_at = excluded.marked_at,
                 unseen = CASE WHEN excluded.mark = 'done' THEN 0 ELSE unseen END",
                params![id, mark.as_str(), now()],
            )
        } else {
            conn.execute(
                "UPDATE chat_flags SET mark = NULL, marked_at = NULL WHERE session_id = ?1 AND mark = ?2",
                params![id, mark.as_str()],
            )
        })?;
        Ok(())
    }

    pub(crate) fn set_unseen(&self, id: &str, on: bool) -> Result<bool, ApiError> {
        let sql = if on {
            "INSERT INTO chat_flags (session_id, unseen) VALUES (?1, 1)
             ON CONFLICT (session_id) DO UPDATE SET unseen = 1 WHERE mark IS NOT 'done' AND unseen = 0"
        } else {
            "UPDATE chat_flags SET unseen = 0 WHERE session_id = ?1 AND unseen = 1"
        };
        self.write_flags(id, |conn| conn.execute(sql, [id]))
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
        let dir = tempfile::tempdir().unwrap();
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
        index.set_mark("one", Mark::Pinned, true).unwrap();
        index.set_mark("one", Mark::Done, false).unwrap();
        assert!(index.set_unseen("two", true).unwrap());
        let chats = index.list().unwrap().chats;
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].folder_path, "/b");
        assert!(chats[0].unseen);
        assert_eq!(chats[1].folder_path, "/a");
        assert!(chats[1].pinned);
        assert!(index.set_unseen("two", false).unwrap());
        assert!(!index.set_unseen("two", false).unwrap());
    }

    #[test]
    fn done_replaces_pinned_and_clears_unseen() {
        let (_dir, index, _) = fixture();
        index.set_mark("one", Mark::Pinned, true).unwrap();
        index.save_sweep(vec![listing("/a", "one", "t1")]).unwrap();
        assert!(index.set_unseen("one", true).unwrap());
        index.set_mark("one", Mark::Done, true).unwrap();
        assert!(!index.set_unseen("one", true).unwrap());
        let chat = index.list().unwrap().chats.pop().unwrap();
        assert!(chat.done && !chat.pinned && !chat.unseen);
    }

    #[test]
    fn cutover_marks_unflagged_chats_done_once() {
        let (_dir, index, _) = fixture();
        index.set_mark("pinned", Mark::Pinned, true).unwrap();
        let first = listing("/a", "one", "t1");
        index
            .save_sweep(vec![first.clone(), listing("/b", "pinned", "t1")])
            .unwrap();
        assert!(index.is_done("one"));
        assert!(!index.is_done("pinned"));
        index.set_mark("one", Mark::Done, false).unwrap();
        index
            .save_sweep(vec![first, listing("/c", "new", "t2")])
            .unwrap();
        assert!(!index.contains("pinned").unwrap());
        assert!(index.contains("new").unwrap());
        assert!(!index.is_done("new"));
        assert!(!index.is_done("one"));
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
        assert!(receive.try_recv().is_err());
        drop(permits);
        for _ in 0..2 {
            tokio::time::timeout(std::time::Duration::from_secs(10), receive.recv())
                .await
                .unwrap()
                .unwrap();
        }
        assert!(!service.list().unwrap().refreshing);
        service.shutdown();
        service
            .save_sweep(vec![listing("/a", "late", "t1")])
            .unwrap();
        assert!(!service.contains("late").unwrap());
    }
}
