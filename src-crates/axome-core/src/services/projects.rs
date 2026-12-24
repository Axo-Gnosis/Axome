//! Folders this host remembers as projects: when each was last opened, and which are pinned.

use axome_protocol::folder::ProjectRow;
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection};

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Every remembered project, most recently opened first.
pub(crate) fn list(conn: &Connection) -> rusqlite::Result<Vec<ProjectRow>> {
    conn.prepare(
        "SELECT folder_path, pinned, opened_at, dismissed_at FROM projects ORDER BY opened_at DESC, folder_path",
    )?
    .query_map([], |row| {
        Ok(ProjectRow {
            folder_path: row.get(0)?,
            pinned: row.get(1)?,
            opened_at: row.get(2)?,
            dismissed_at: row.get(3)?,
            exists: false,
        })
    })?
    .collect()
}

pub(crate) fn opened(conn: &Connection, folder_path: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO projects (folder_path, opened_at, dismissed_at) VALUES (?1, ?2, NULL)
         ON CONFLICT (folder_path) DO UPDATE SET opened_at = excluded.opened_at, dismissed_at = NULL",
        params![folder_path, now()],
    )?;
    Ok(())
}

/// Returns whether anything changed. Unpinning keeps the row, so the folder stays listed,
/// but never inserts one for an absent folder.
pub(crate) fn set_pinned(
    conn: &Connection,
    folder_path: &str,
    pinned: bool,
) -> rusqlite::Result<bool> {
    let changed = if pinned {
        conn.execute(
            "INSERT INTO projects (folder_path, pinned, opened_at, dismissed_at) VALUES (?1, 1, ?2, NULL)
             ON CONFLICT (folder_path) DO UPDATE SET pinned = 1, dismissed_at = NULL
             WHERE pinned = 0 OR dismissed_at IS NOT NULL",
            params![folder_path, now()],
        )?
    } else {
        conn.execute(
            "UPDATE projects SET pinned = 0 WHERE folder_path = ?1 AND pinned = 1",
            params![folder_path],
        )?
    };
    Ok(changed != 0)
}

/// Marks a project as dismissed from Recent (and unpins it if pinned).
/// Inserts a row if the folder only existed through done chats.
pub(crate) fn dismiss(conn: &Connection, folder_path: &str) -> rusqlite::Result<()> {
    let ts = now();
    conn.execute(
        "INSERT INTO projects (folder_path, pinned, opened_at, dismissed_at) VALUES (?1, 0, '', ?2)
         ON CONFLICT (folder_path) DO UPDATE SET pinned = 0, dismissed_at = excluded.dismissed_at",
        params![folder_path, ts],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{thread::sleep, time::Duration};

    use super::*;
    use crate::services::db::DatabaseService;

    #[test]
    fn opens_and_pins_are_remembered_per_folder() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseService::new(dir.path().join("test.db")).unwrap();
        let db = db.write();
        let conn = db.conn();
        // Timestamps have millisecond resolution.
        let tick = || sleep(Duration::from_millis(2));
        let folders = || -> Vec<(String, bool)> {
            list(conn)
                .unwrap()
                .into_iter()
                .map(|row| (row.folder_path, row.pinned))
                .collect()
        };

        opened(conn, "/a").unwrap();
        let first = list(conn).unwrap().remove(0).opened_at;
        tick();
        assert!(set_pinned(conn, "/b", true).unwrap());
        assert_eq!(folders(), [("/b".into(), true), ("/a".into(), false)]);

        tick();
        opened(conn, "/a").unwrap();
        assert!(list(conn).unwrap()[0].opened_at > first);
        assert_eq!(folders(), [("/a".into(), false), ("/b".into(), true)]);

        assert!(!set_pinned(conn, "/b", true).unwrap());
        assert!(set_pinned(conn, "/b", false).unwrap());
        assert_eq!(folders(), [("/a".into(), false), ("/b".into(), false)]);
    }

    #[test]
    fn unpinning_absent_project_does_not_insert_row() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseService::new(dir.path().join("test.db")).unwrap();
        let db = db.write();
        let conn = db.conn();

        assert!(!set_pinned(conn, "/absent", false).unwrap());
        assert!(list(conn).unwrap().is_empty());

        opened(conn, "/existing").unwrap();
        let opened_at = list(conn).unwrap().remove(0).opened_at;
        sleep(Duration::from_millis(2));
        assert!(!set_pinned(conn, "/existing", false).unwrap());
        assert_eq!(list(conn).unwrap()[0].opened_at, opened_at);

        assert!(set_pinned(conn, "/existing", true).unwrap());
        sleep(Duration::from_millis(2));
        assert!(set_pinned(conn, "/existing", false).unwrap());
        let rows = list(conn).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].pinned);
        assert_eq!(rows[0].opened_at, opened_at);
    }

    #[test]
    fn dismiss_sets_dismissed_at_and_open_or_pin_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseService::new(dir.path().join("test.db")).unwrap();
        let db = db.write();
        let conn = db.conn();

        dismiss(conn, "/only-done").unwrap();
        let rows = list(conn).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].pinned);
        assert!(rows[0].opened_at.is_empty());
        assert!(rows[0].dismissed_at.is_some());

        opened(conn, "/only-done").unwrap();
        let rows = list(conn).unwrap();
        assert!(!rows[0].opened_at.is_empty());
        assert!(rows[0].dismissed_at.is_none());

        dismiss(conn, "/only-done").unwrap();
        assert!(list(conn).unwrap()[0].dismissed_at.is_some());

        assert!(set_pinned(conn, "/only-done", true).unwrap());
        let rows = list(conn).unwrap();
        assert!(rows[0].pinned);
        assert!(rows[0].dismissed_at.is_none());
    }
}
