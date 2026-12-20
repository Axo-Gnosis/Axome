//! Durable transcripts of completed service runs. A run can finish without
//! any clients attached; storing its output here frees memory and preserves
//! replay across service restarts.

use crate::services::db::DatabaseService;
use axome_protocol::{
    pty::{CompletedTerminalItem, PtyEvent, PtyKind, PtyReplay},
    rpc::PtyCursor,
};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RunIdentity {
    pub folder: PathBuf,
    pub kind: PtyKind,
}
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension};
use std::sync::Arc;

/// Everything a reconnecting desktop needs to replay a finished run.
pub struct CompletedRun {
    pub run_id: String,
    pub incarnation: uuid::Uuid,
    pub(crate) identity: Option<RunIdentity>,
    pub exit_code: Option<i32>,
    /// Offset of the first retained output byte. Earlier bytes were trimmed
    /// out of the rolling window before the run exited.
    pub output_start: u64,
    pub output: Vec<u8>,
    /// Lifecycle events with the sequence numbers the run assigned them.
    pub events: Vec<(u64, PtyEvent)>,
}

impl CompletedRun {
    pub fn replay(mut self, mut cursor: PtyCursor) -> impl Iterator<Item = PtyReplay> {
        let end = PtyCursor {
            incarnation: Some(self.incarnation),
            output_offset: self.output_start + self.output.len() as u64,
            event_sequence: self.events.last().map_or(0, |(sequence, _)| *sequence),
        };
        let reset = cursor
            .resync(end, self.output_start)
            .map(|(next, lost_bytes)| {
                cursor = next;
                PtyReplay::Reset { cursor, lost_bytes }
            });
        let skip = (cursor.output_offset - self.output_start) as usize;
        let output = (skip < self.output.len()).then(|| {
            self.output.drain(..skip);
            PtyReplay::Output {
                start_offset: cursor.output_offset,
                bytes: self.output,
            }
        });
        reset
            .into_iter()
            .chain(output)
            .chain(
                self.events
                    .into_iter()
                    .filter_map(move |(sequence, event)| {
                        (sequence > cursor.event_sequence)
                            .then_some(PtyReplay::Event { sequence, event })
                    }),
            )
            .chain(std::iter::once(PtyReplay::Event {
                sequence: end.event_sequence,
                event: PtyEvent::Synced {
                    run_id: self.run_id,
                    exited: true,
                },
            }))
    }
}

/// Transcript store, pruned by age and count on every insert. Pruning clears a
/// verified run's output but keeps its row until the run is closed.
pub struct CompletedRunStore {
    db: Arc<DatabaseService>,
    keep: usize,
    max_age: Duration,
}

impl CompletedRunStore {
    pub fn new(db: Arc<DatabaseService>, keep: usize, max_age: Duration) -> Self {
        Self { db, keep, max_age }
    }

    /// Publish metadata while the archive write lock still excludes newer completions.
    pub fn put(&self, run: &CompletedRun, published: impl FnOnce(&[String])) -> Result<(), String> {
        let events = serde_json::to_string(&run.events)
            .map_err(|error| format!("encode completed run events: {error}"))?;
        let identity = run
            .identity
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| format!("encode completed run identity: {error}"))?;
        let db = self.db.write();
        db.conn()
            .execute(
                "INSERT INTO completed_runs
                   (run_id, exit_code, output_start, output, events_json, finished_at, identity_json, incarnation)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(run_id) DO UPDATE SET
                   exit_code = excluded.exit_code,
                   output_start = excluded.output_start,
                   output = excluded.output,
                   events_json = excluded.events_json,
                   finished_at = excluded.finished_at,
                   identity_json = excluded.identity_json,
                   incarnation = excluded.incarnation,
                   output_expired = 0",
                rusqlite::params![
                    run.run_id,
                    run.exit_code,
                    run.output_start as i64,
                    run.output,
                    events,
                    Utc::now().to_rfc3339(),
                    identity,
                    run.incarnation.to_string(),
                ],
            )
            .map_err(|error| format!("store completed run: {error}"))?;
        let pruned = self.prune(db.conn())?;
        published(&pruned);
        Ok(())
    }

    pub fn get(&self, run_id: &str) -> Result<Option<CompletedRun>, String> {
        let db = self.db.read();
        let row = db
            .conn()
            .query_row(
                "SELECT exit_code, output_start, output, events_json, identity_json, incarnation
                   FROM completed_runs WHERE run_id = ?1 AND output_expired = 0",
                rusqlite::params![run_id],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| format!("read completed run: {error}"))?;
        let Some((exit_code, output_start, output, events_json, identity, incarnation)) = row
        else {
            return Ok(None);
        };
        let events = serde_json::from_str(&events_json)
            .map_err(|error| format!("decode completed run events: {error}"))?;
        Ok(Some(CompletedRun {
            run_id: run_id.to_owned(),
            identity: decode_identity(identity)?,
            incarnation: uuid::Uuid::parse_str(&incarnation)
                .map_err(|error| format!("decode completed run incarnation: {error}"))?,
            exit_code: exit_code.map(|code| code as i32),
            output_start: u64::try_from(output_start)
                .map_err(|error| format!("decode completed run output offset: {error}"))?,
            output,
            events,
        }))
    }

    pub(crate) fn identity(&self, run_id: &str) -> Result<Option<RunIdentity>, String> {
        let raw: Option<Option<String>> = self
            .db
            .read()
            .conn()
            .query_row(
                "SELECT identity_json FROM completed_runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("read completed run identity: {error}"))?;
        decode_identity(raw.flatten())
    }

    /// Read only the exit marker for status/identity checks, without copying
    /// the (up to 8 MiB) retained transcript.
    pub fn exit_status(&self, run_id: &str) -> Result<Option<Option<i32>>, String> {
        self.db
            .read()
            .conn()
            .query_row(
                "SELECT exit_code FROM completed_runs WHERE run_id = ?1",
                rusqlite::params![run_id],
                |row| row.get::<_, Option<i32>>(0),
            )
            .optional()
            .map_err(|error| format!("read completed run status: {error}"))
    }

    /// Finished runs, newest first, without reading their output.
    pub(crate) fn list(&self) -> Result<Vec<CompletedTerminalItem>, String> {
        let db = self.db.read();
        let read_error = |error| format!("list completed runs: {error}");
        let mut statement = db
            .conn()
            .prepare(
                "SELECT run_id, identity_json, finished_at, exit_code, output_expired
                   FROM completed_runs
                  ORDER BY finished_at DESC",
            )
            .map_err(read_error)?;
        let mut rows = statement.query([]).map_err(read_error)?;
        let mut items = Vec::new();
        while let Some(row) = rows.next().map_err(read_error)? {
            let Some(identity) = decode_identity(row.get(1).map_err(read_error)?)? else {
                continue;
            };
            let finished_at: String = row.get(2).map_err(read_error)?;
            items.push(CompletedTerminalItem {
                run_id: row.get(0).map_err(read_error)?,
                folder_path: identity.folder.to_string_lossy().into_owned(),
                kind: identity.kind,
                finished_at: DateTime::parse_from_rfc3339(&finished_at)
                    .map_err(|error| format!("decode completed run timestamp: {error}"))?
                    .timestamp_millis(),
                exit_code: row.get(3).map_err(read_error)?,
                output_available: !row.get::<_, bool>(4).map_err(read_error)?,
            });
        }
        Ok(items)
    }

    /// Find archived runs by their verified project root, including after restart.
    pub(crate) fn ids_in_roots(&self, roots: &[PathBuf]) -> Result<Vec<String>, String> {
        let matches = |folder: &Path| roots.iter().any(|root| folder.starts_with(root));
        let db = self.db.read();
        let read_error = |error| format!("read completed run identities: {error}");
        let mut statement = db
            .conn()
            .prepare(
                "SELECT run_id, identity_json FROM completed_runs WHERE identity_json IS NOT NULL",
            )
            .map_err(read_error)?;
        let mut rows = statement.query([]).map_err(read_error)?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().map_err(read_error)? {
            let raw: String = row.get(1).map_err(read_error)?;
            if decode_identity(Some(raw))?.is_some_and(|identity| matches(&identity.folder)) {
                ids.push(row.get(0).map_err(read_error)?);
            }
        }
        Ok(ids)
    }

    /// Drop a transcript whose run was removed; report whether a row was deleted.
    pub fn delete(&self, run_id: &str) -> rusqlite::Result<bool> {
        self.db
            .write()
            .conn()
            .execute("DELETE FROM completed_runs WHERE run_id = ?1", [run_id])
            .map(|rows| rows != 0)
    }

    /// Rows without a verified identity are deleted; the rest only lose their output.
    fn prune(&self, conn: &Connection) -> Result<Vec<String>, String> {
        const STALE: &str = "(finished_at < ?1 OR run_id NOT IN (
            SELECT run_id FROM completed_runs ORDER BY finished_at DESC LIMIT ?2))";
        let cutoff: DateTime<Utc> = Utc::now() - self.max_age;
        let mut pruned = Vec::new();
        for query in [
            format!("DELETE FROM completed_runs WHERE identity_json IS NULL AND {STALE} RETURNING run_id"),
            format!(
                "UPDATE completed_runs SET output = x'', events_json = '[]', output_expired = 1
                  WHERE output_expired = 0 AND {STALE} RETURNING run_id"
            ),
        ] {
            let mut statement = conn
                .prepare(&query)
                .map_err(|error| format!("prepare completed run pruning: {error}"))?;
            let ids = statement
                .query_map(
                    rusqlite::params![cutoff.to_rfc3339(), self.keep as i64],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|error| format!("prune completed runs: {error}"))?;
            for id in ids {
                pruned.push(id.map_err(|error| format!("read pruned completed runs: {error}"))?);
            }
        }
        Ok(pruned)
    }
}

fn decode_identity(raw: Option<String>) -> Result<Option<RunIdentity>, String> {
    raw.as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|error| format!("decode completed run identity: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Drops the database file the store was built on.
    struct TempDb(PathBuf);

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(keep: usize, max_age: Duration) -> (TempDb, CompletedRunStore) {
        let dir = std::env::temp_dir().join(format!("axome-completed-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let db = Arc::new(DatabaseService::new(dir.join("test.db")).expect("database"));
        (TempDb(dir), CompletedRunStore::new(db, keep, max_age))
    }

    fn run(run_id: &str) -> CompletedRun {
        CompletedRun {
            run_id: run_id.to_owned(),
            incarnation: uuid::Uuid::new_v4(),
            identity: Some(RunIdentity {
                folder: "/repo".into(),
                kind: PtyKind::Shell { preset: None },
            }),
            exit_code: Some(7),
            output_start: 4,
            output: b"tail".to_vec(),
            events: vec![(
                3,
                PtyEvent::Exit {
                    run_id: run_id.to_owned(),
                    code: Some(7),
                },
            )],
        }
    }

    #[test]
    fn stores_and_reads_a_transcript() {
        let (_dir, store) = store(8, Duration::days(7));
        let original = run("one");
        store.put(&original, |_| {}).expect("put");

        let stored = store.get("one").expect("get").expect("stored run");
        assert_eq!(stored.exit_code, Some(7));
        assert_eq!(stored.output_start, 4);
        assert_eq!(stored.output, b"tail");

        let cursor = PtyCursor {
            incarnation: Some(original.incarnation),
            output_offset: 6,
            event_sequence: 2,
        };
        let frames: Vec<_> = stored.replay(cursor).collect();
        assert!(matches!(
            frames.as_slice(),
            [PtyReplay::Output { start_offset: 6, bytes },
             PtyReplay::Event { sequence: 3, event: PtyEvent::Exit { code: Some(7), .. } },
             PtyReplay::Event { sequence: 3, event: PtyEvent::Synced { exited: true, .. } }]
             if bytes == b"il"
        ));

        assert!(store.delete("one").unwrap());
        assert!(!store.delete("one").unwrap());
        assert!(store.get("one").expect("get").is_none());
    }

    #[test]
    fn keeps_only_the_newest_transcripts() {
        let (_dir, store) = store(2, Duration::days(7));
        for run_id in ["one", "two", "three"] {
            store.put(&run(run_id), |_| {}).expect("put");
            // finished_at has second resolution at RFC3339 formatting edges.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }

        assert!(store.get("one").expect("get").is_none());
        assert!(store.get("two").expect("get").is_some());
        assert!(store.get("three").expect("get").is_some());
    }

    #[test]
    fn pruning_expires_output_but_keeps_the_run_until_closed() {
        let root = std::env::temp_dir().join(format!("axome-expired-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let _cleanup = TempDb(root.clone());
        let host = crate::Host::new(
            crate::HostOptions::new(crate::HostDirs::under(&root), "test.db"),
            Arc::new(|_| Ok(())),
        )
        .unwrap();
        let store = Arc::new(CompletedRunStore::new(
            Arc::clone(&host.db),
            1,
            Duration::days(7),
        ));
        let folder = root.canonicalize().unwrap().join("deleted");
        let folder_path = folder.to_string_lossy().into_owned();
        let shell = PtyKind::Shell { preset: None };
        let mut old = run("old");
        old.identity = Some(RunIdentity {
            folder: folder.clone(),
            kind: shell.clone(),
        });
        store.put(&old, |_| {}).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.put(&run("new"), |_| {}).unwrap();

        let listed = host.list_completed_terminals().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].run_id, "new");
        assert_eq!(listed[0].folder_path, "/repo");
        assert!(listed[0].output_available);
        assert_eq!(listed[1].run_id, "old");
        assert_eq!(listed[1].exit_code, Some(7));
        assert!(!listed[1].output_available);
        let attach = host.pty_attach_stream(
            "old",
            &folder_path,
            shell.clone(),
            Arc::new(|_| Ok(())),
            PtyCursor::default(),
        );
        assert!(matches!(
            attach,
            Err(crate::errors::ApiError::NotFound(message)) if message == "Terminal output expired"
        ));

        let close = axome_protocol::pty::TerminalAction::Close;
        host.terminal_action(folder_path.clone(), "old".into(), shell, close)
            .unwrap();
        let remaining = host.list_completed_terminals().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].run_id, "new");
        assert_eq!(store.exit_status("old").unwrap(), None);
        assert!(!folder.exists());

        let mut unverifiable = run("unknown");
        unverifiable.identity = None;
        store.put(&unverifiable, |_| {}).unwrap();
        assert!(matches!(
            host.terminal_action(
                folder_path,
                "unknown".into(),
                PtyKind::Shell { preset: None },
                close
            ),
            Err(crate::errors::ApiError::NotFound(_))
        ));
        assert!(store.exit_status("unknown").unwrap().is_some());
        host.shutdown();
    }

    #[test]
    fn drops_transcripts_past_their_age() {
        let (_dir, store) = store(8, Duration::zero());
        store.put(&run("stale"), |_| {}).expect("put");
        assert!(store.get("stale").expect("get").is_none());
    }
}
