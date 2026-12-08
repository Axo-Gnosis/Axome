//! Axo journal listings replace one folder's cache atomically.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use axome_protocol::session::{IndexedSession, LastMessage, MessageRole, SessionIndexSnapshot};
use chrono::{SecondsFormat, Utc};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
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

pub(super) fn commit_listing(
    conn: &Connection,
    folder: &str,
    refreshed_at: &str,
    sessions: &[HistoryRow],
    warning: Option<&str>,
) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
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
    tx.commit()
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

pub(super) fn load_snapshot(
    conn: &Connection,
    folder: &str,
    refreshing: bool,
) -> rusqlite::Result<SessionIndexSnapshot> {
    let tx = conn.unchecked_transaction()?;
    let (last_refreshed_at, error, warning) = tx
        .query_row(
            "SELECT refreshed_at, error, warning FROM session_index_folders WHERE folder_path = ?1",
            [folder],
            |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?)),
        )
        .optional()?
        .unwrap_or_default();
    let mut statement = tx.prepare(
        "SELECT i.session_id, i.title, i.updated_at, i.model, i.last_message, i.last_message_role,
                i.message_count, m.mark IS 'archived', i.icon, m.mark IS 'pinned'
         FROM indexed_sessions i
         LEFT JOIN session_marks m USING (session_id)
         WHERE i.folder_path = ?1 ORDER BY i.updated_at DESC, i.session_id",
    )?;
    let rows = statement.query_map([folder], |row| {
        let Some(session_id) = text(row, 0)? else {
            return Ok(None);
        };
        let role = match row.get_ref(5)?.as_str().ok() {
            Some("user") => Some(MessageRole::User),
            Some("agent") => Some(MessageRole::Agent),
            _ => None,
        };
        let last_message = role
            .zip(text(row, 4)?)
            .map(|(role, text)| LastMessage { role, text });
        Ok(Some(IndexedSession {
            session_id,
            title: text(row, 1)?,
            icon: text(row, 8)?,
            updated_at: text(row, 2)?,
            model: text(row, 3)?,
            last_message,
            message_count: row.get(6)?,
            archived: row.get(7)?,
            pinned: row.get(9)?,
        }))
    })?;
    Ok(SessionIndexSnapshot {
        sessions: rows
            .filter_map(Result::transpose)
            .collect::<rusqlite::Result<_>>()?,
        refreshing,
        last_refreshed_at,
        error,
        warning,
    })
}

/// A session carries at most one mark; setting one replaces the other.
#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Pinned,
    Archived,
}

impl Mark {
    fn as_str(self) -> &'static str {
        match self {
            Mark::Pinned => "pinned",
            Mark::Archived => "archived",
        }
    }
}

fn set_mark_row(conn: &Connection, session_id: &str, mark: Mark, on: bool) -> rusqlite::Result<()> {
    if on {
        conn.execute(
            "INSERT INTO session_marks (session_id, mark, marked_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (session_id) DO UPDATE SET mark = excluded.mark, marked_at = excluded.marked_at",
            params![session_id, mark.as_str(), now()],
        )?;
    } else {
        conn.execute(
            "DELETE FROM session_marks WHERE session_id = ?1 AND mark = ?2",
            params![session_id, mark.as_str()],
        )?;
    }
    Ok(())
}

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
    active: HashMap<PathBuf, Job>,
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
            permits: Semaphore::new(2),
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

    fn emit(&self, folder: &Path) {
        if !self.jobs.lock().closed {
            deliver(
                &self.events,
                HostEvent::SessionsChanged(folder.to_string_lossy().into_owned()),
            );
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
        let Some(handle) = self.runtime() else {
            tracing::warn!(folder = %folder.display(), "session index refresh requested outside any runtime");
            return;
        };
        let mut jobs = self.jobs.lock();
        if jobs.closed {
            return;
        }
        if let Some(job) = jobs.active.get_mut(folder) {
            job.dirty = true;
            return;
        }
        let task = handle.spawn(Arc::clone(self).drain(folder.to_owned()));
        jobs.active.insert(
            folder.to_owned(),
            Job {
                dirty: false,
                abort: task.abort_handle(),
            },
        );
    }

    async fn drain(self: Arc<Self>, folder: PathBuf) {
        loop {
            let Ok(permit) = self.permits.acquire().await else {
                return;
            };
            // The refresh RPC can finish before this pass starts. Keep admission
            // with the blocking scan even if the waiting task is cancelled.
            let admission = Arc::clone(&self.admission).read_owned().await;
            let this = Arc::clone(&self);
            let target = folder.clone();
            match tokio::task::spawn_blocking(move || {
                let _admission = admission;
                this.pass(&target)
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(folder = %folder.display(), %error, "session index refresh failed")
                }
                Err(error) => {
                    tracing::warn!(folder = %folder.display(), %error, "session index worker failed")
                }
            }
            drop(permit);
            let again = {
                let mut jobs = self.jobs.lock();
                let Some(job) = jobs.active.get_mut(&folder) else {
                    return;
                };
                let again = std::mem::take(&mut job.dirty);
                if !again {
                    jobs.active.remove(&folder);
                }
                again
            };
            self.emit(&folder);
            if !again {
                return;
            }
        }
    }

    fn pass(&self, folder: &Path) -> rusqlite::Result<()> {
        if self.jobs.lock().closed {
            return Ok(());
        }
        let listing = match resolve_folder(&folder.to_string_lossy()) {
            Ok(current) if current == folder => self.axo.list_history(folder),
            Ok(_) => Err(format!("Folder changed: {}", folder.display())),
            Err(error) => Err(error.to_string()),
        };
        self.save_pass(folder, listing)
    }

    fn save_pass(
        &self,
        folder: &Path,
        listing: Result<(Vec<HistoryRow>, usize), String>,
    ) -> rusqlite::Result<()> {
        let folder = folder.to_string_lossy();
        let db = self.db.write();
        // Serialize the final write with shutdown: aborting the task cannot stop a blocking worker.
        let jobs = self.jobs.lock();
        if jobs.closed {
            return Ok(());
        }
        match listing {
            Ok((rows, skipped)) => {
                let warning = match skipped {
                    0 => None,
                    1 => Some("1 history entry couldn't be read".into()),
                    count => Some(format!("{count} history entries couldn't be read")),
                };
                if let Err(error) =
                    commit_listing(db.conn(), &folder, &now(), &rows, warning.as_deref())
                {
                    tracing::warn!(%folder, %error, "could not replace cached session listing");
                    record_failure(db.conn(), &folder, &error.to_string())?;
                }
                Ok(())
            }
            Err(error) => record_failure(db.conn(), &folder, &error),
        }
    }

    pub(crate) fn folder_snapshot(&self, folder: &Path) -> Result<SessionIndexSnapshot, ApiError> {
        let refreshing = self.jobs.lock().active.contains_key(folder);
        Ok(load_snapshot(
            self.db.read().conn(),
            &folder.to_string_lossy(),
            refreshing,
        )?)
    }

    /// Set or clear a mark. Marking a session the index has not seen yet schedules a refresh.
    pub(crate) fn set_mark(
        self: &Arc<Self>,
        folder: &Path,
        session_id: &str,
        mark: Mark,
        on: bool,
    ) -> Result<SessionIndexSnapshot, ApiError> {
        let needs_refresh = {
            let db = self.db.write();
            let jobs = self.jobs.lock();
            if jobs.closed {
                return Err(ApiError::Internal("session index is shut down".into()));
            }
            set_mark_row(db.conn(), session_id, mark, on)?;
            on && db
                .conn()
                .query_row(
                    "SELECT 1 FROM indexed_sessions WHERE folder_path = ?1 AND session_id = ?2",
                    params![folder.to_string_lossy(), session_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_none()
        };
        if needs_refresh {
            self.schedule(folder);
        }
        self.emit(folder);
        self.folder_snapshot(folder)
    }

    pub(crate) fn refresh_folder(
        self: &Arc<Self>,
        folder: &Path,
    ) -> Result<SessionIndexSnapshot, ApiError> {
        self.schedule(folder);
        self.folder_snapshot(folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{services::notes::NotesService, HostDirs};
    use axome_protocol::server_config::Supervision;

    #[test]
    fn replacement_is_atomic_and_archive_survives_removal() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseService::new(dir.path().join("test.db")).unwrap();
        let writer = db.write();
        let conn = writer.conn();
        let folder = "/work/project";
        let row = HistoryRow {
            id: "one".into(),
            ..Default::default()
        };
        commit_listing(
            conn,
            folder,
            "t1",
            std::slice::from_ref(&row),
            Some("skipped a file"),
        )
        .unwrap();
        commit_listing(conn, "/work/other", "t1", std::slice::from_ref(&row), None).unwrap();
        set_mark_row(conn, "one", Mark::Archived, true).unwrap();

        record_failure(conn, folder, "listing failed").unwrap();
        // Even if the replacement fails after DELETE, the previous rows and timestamp survive.
        assert!(commit_listing(conn, folder, "t2", &[row.clone(), row.clone()], None).is_err());
        let snapshot = load_snapshot(conn, folder, false).unwrap();
        assert_eq!(snapshot.sessions.len(), 1);
        assert_eq!(snapshot.sessions[0].session_id, "one");
        assert!(snapshot.sessions[0].archived);
        assert_eq!(snapshot.last_refreshed_at.as_deref(), Some("t1"));
        assert_eq!(snapshot.error.as_deref(), Some("listing failed"));
        assert_eq!(snapshot.warning.as_deref(), Some("skipped a file"));

        commit_listing(conn, folder, "t3", &[], None).unwrap();
        assert!(load_snapshot(conn, folder, false)
            .unwrap()
            .sessions
            .is_empty());
        assert_eq!(
            load_snapshot(conn, "/work/other", false)
                .unwrap()
                .sessions
                .len(),
            1
        );
        commit_listing(conn, folder, "t4", &[row], None).unwrap();
        assert!(load_snapshot(conn, folder, false).unwrap().sessions[0].archived);
        // Pinning clears archive and survives index replacement; archiving clears pin.
        set_mark_row(conn, "one", Mark::Pinned, true).unwrap();
        // Clearing the other mark leaves this one alone.
        set_mark_row(conn, "one", Mark::Archived, false).unwrap();
        let snapshot = load_snapshot(conn, folder, false).unwrap();
        assert!(snapshot.sessions[0].pinned);
        assert!(!snapshot.sessions[0].archived);
        set_mark_row(conn, "one", Mark::Archived, true).unwrap();
        let snapshot = load_snapshot(conn, folder, false).unwrap();
        assert!(snapshot.sessions[0].archived);
        assert!(!snapshot.sessions[0].pinned);
        set_mark_row(conn, "one", Mark::Archived, false).unwrap();
        let snapshot = load_snapshot(conn, folder, false).unwrap();
        assert!(!snapshot.sessions[0].archived);
        assert!(!snapshot.sessions[0].pinned);
        assert_eq!(snapshot.error, None);
        assert_eq!(snapshot.warning, None);
    }

    #[tokio::test]
    async fn overlapping_refreshes_complete_again_and_shutdown_fences_a_late_pass() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(DatabaseService::new(dir.path().join("test.db")).unwrap());
        let folder = dir.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let events: EventSink<HostEvent> = Arc::new(move |event| {
            if let HostEvent::SessionsChanged(path) = event {
                let _ = send.send(path);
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
        let admission = Arc::new(RwLock::new(()));
        let service = SessionIndexService::new(db, events, axo, Arc::clone(&admission));

        // Hold the worker at entry so both requests overlap deterministically.
        let permits = service.permits.acquire_many(2).await.unwrap();
        assert!(service.refresh_folder(&folder).unwrap().refreshing);
        assert!(service.refresh_folder(&folder).unwrap().refreshing);
        assert!(
            receive.try_recv().is_err(),
            "no notifications when refresh starts"
        );
        drop(permits);
        for _ in 0..2 {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), receive.recv())
                .await
                .unwrap();
            assert_eq!(event.as_deref(), folder.to_str());
        }
        let completed = service.folder_snapshot(&folder).unwrap();
        assert!(!completed.refreshing);
        assert!(completed.last_refreshed_at.is_some(), "{completed:?}");

        service
            .save_pass(&folder, Err("journal is unreadable".into()))
            .unwrap();
        let failed = service.folder_snapshot(&folder).unwrap();
        assert_eq!(failed.last_refreshed_at, completed.last_refreshed_at);
        assert_eq!(failed.error.as_deref(), Some("journal is unreadable"));

        // Model removal winning admission after the RPC scheduled its scan.
        let removal = admission.write().await;
        assert!(service.refresh_folder(&folder).unwrap().refreshing);
        std::fs::remove_dir(&folder).unwrap();
        drop(removal);
        let event = tokio::time::timeout(std::time::Duration::from_secs(10), receive.recv())
            .await
            .unwrap();
        assert_eq!(event.as_deref(), folder.to_str());
        let failed = service.folder_snapshot(&folder).unwrap();
        assert!(!failed.refreshing);
        assert_eq!(failed.last_refreshed_at, completed.last_refreshed_at);
        assert!(failed
            .error
            .as_deref()
            .unwrap()
            .contains("Folder not found"));

        service.shutdown();
        service
            .save_pass(
                &folder,
                Ok((
                    vec![HistoryRow {
                        id: "late".into(),
                        ..Default::default()
                    }],
                    0,
                )),
            )
            .unwrap();
        assert_eq!(service.folder_snapshot(&folder).unwrap(), failed);
    }
}
