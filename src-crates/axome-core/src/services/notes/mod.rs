//! Project-local notes, their attachment files, and axo's comment history.

mod axo;

use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

use axome_protocol::{
    chat::{ChatPart, MAX_CONTENT_BYTES},
    notes::{Note, NoteComment, NoteDeleted, NoteInput, NoteSaved},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use parking_lot::Mutex;
use rusqlite::{
    params, types::Type, Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior,
};
use serde::{de::DeserializeOwned, Serialize};

use crate::{
    errors::ApiError,
    events::{deliver, EventSink, HostEvent},
};

const NOTES_DB_REL: &str = ".axome/notes.db";
const NOTES_FILES_REL: &str = ".axome/notes";
const SCHEMA: &str = "
PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
PRAGMA busy_timeout=5000;
CREATE TABLE IF NOT EXISTS notes (
  id TEXT PRIMARY KEY,
  parts TEXT NOT NULL,
  tags TEXT NOT NULL DEFAULT '[]',
  color TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  archived INTEGER NOT NULL DEFAULT 0,
  closed_by_axo INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS note_comments (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  text TEXT NOT NULL,
  closed INTEGER NOT NULL DEFAULT 0,
  session_id TEXT,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS note_comments_note_id ON note_comments(note_id);
";
const NOTE_COLUMNS: &str =
    "id, parts, tags, color, pinned, archived, closed_by_axo, created_at, updated_at";

// ponytail: one connection per folder; add a reader pool if list ever waits on a write
type Db = Arc<Mutex<Connection>>;

/// A folder's connection: cached while open, weakly kept after eviction until
/// its last in-flight operation finishes, so a reopen never gets a second mutex.
enum Entry {
    Open(Db),
    Evicted(Weak<Mutex<Connection>>),
}

pub(crate) struct NotesService {
    dbs: Mutex<HashMap<PathBuf, Entry>>,
    events: EventSink<HostEvent>,
}

impl NotesService {
    pub(crate) fn new(events: EventSink<HostEvent>) -> Arc<Self> {
        Arc::new(Self {
            dbs: Mutex::new(HashMap::new()),
            events,
        })
    }

    pub(crate) fn evict(&self, folder: &Path) {
        let mut dbs = self.dbs.lock();
        let held = match dbs.get(folder) {
            Some(Entry::Open(db)) => (Arc::strong_count(db) > 1).then(|| Arc::downgrade(db)),
            Some(Entry::Evicted(weak)) => (weak.strong_count() > 0).then(|| weak.clone()),
            None => None,
        };
        match held {
            Some(weak) => dbs.insert(folder.to_owned(), Entry::Evicted(weak)),
            None => dbs.remove(folder),
        };
    }

    fn db(&self, folder: &Path) -> Result<Db, ApiError> {
        let mut dbs = self.dbs.lock();
        dbs.retain(|_, entry| !matches!(entry, Entry::Evicted(weak) if weak.strong_count() == 0));
        let live = match dbs.get(folder) {
            Some(Entry::Open(db)) => return Ok(Arc::clone(db)),
            Some(Entry::Evicted(weak)) => weak.upgrade(),
            None => None,
        };
        if let Some(db) = live {
            dbs.insert(folder.to_owned(), Entry::Open(Arc::clone(&db)));
            return Ok(db);
        }
        let relative = Path::new(NOTES_DB_REL);
        storage_directory(folder, relative.parent().unwrap(), true)?;
        let conn = Connection::open_with_flags(
            folder.join(relative),
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.execute_batch(SCHEMA)?;
        let db = Arc::new(Mutex::new(conn));
        dbs.insert(folder.to_owned(), Entry::Open(Arc::clone(&db)));
        Ok(db)
    }

    pub(crate) fn list(&self, folder: &Path) -> Result<Vec<Note>, ApiError> {
        let db = self.db(folder)?;
        let conn = db.lock();
        let mut statement = conn.prepare(&format!(
            "SELECT {NOTE_COLUMNS} FROM notes ORDER BY created_at DESC, rowid DESC"
        ))?;
        let mut notes = statement
            .query_map([], read_note)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for note in &mut notes {
            note.comments = comments(&conn, &note.id)?;
        }
        Ok(notes)
    }

    fn get(&self, folder: &Path, id: &str) -> Result<Note, ApiError> {
        get_note(&self.db(folder)?.lock(), id)
    }

    pub(crate) fn save(&self, folder: &Path, mut input: NoteInput) -> Result<NoteSaved, ApiError> {
        let editing = input.id.is_some();
        let id = input
            .id
            .take()
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string()[..8].to_owned());
        validate_name(&id)?;
        let prefix = format!("note://{id}/");
        let uploads = pending_uploads(&input.parts, &prefix)?;
        let db = self.db(folder)?;
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if editing {
            require_note(&tx, &id)?;
        }
        let dir = storage_directory(
            folder,
            &Path::new(NOTES_FILES_REL).join(&id),
            !uploads.is_empty(),
        )?;

        // New files are provisional until SQLite commits the parts that reference them.
        let mut created = Vec::new();
        let result = (|| {
            for (index, name, bytes) in uploads {
                let name = write_upload(&dir, &name, &bytes, &mut created)?;
                input.parts[index] = ChatPart::Saved {
                    url: format!("{prefix}{name}"),
                    image: is_image(&name),
                };
            }
            let tags = dedup(input.tags.iter().map(|tag| normalize_tag(tag)));
            let params = params![
                id,
                json(&input.parts)?,
                json(&tags)?,
                input.color.map(|color| json(&color)).transpose()?,
                input.pinned,
                now(&tx)?
            ];
            if editing {
                tx.execute("UPDATE notes SET parts=?2, tags=?3, color=?4, pinned=?5, updated_at=?6 WHERE id=?1", params)?;
            } else {
                tx.execute("INSERT INTO notes (id, parts, tags, color, pinned, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)", params)?;
            }
            let note = get_note(&tx, &id)?;
            tx.commit()?;
            Ok::<_, ApiError>(note)
        })();
        let note = match result {
            Ok(note) => note,
            Err(error) => {
                for path in created {
                    if let Err(error) = fs::remove_file(&path) {
                        tracing::warn!(%error, path = %path.display(), "Could not roll back note attachment");
                    }
                }
                return Err(error);
            }
        };
        let cleanup_warning = cleanup_warning(&id, prune_files(&dir, &prefix, &note.parts));
        drop(conn);
        self.changed(folder);
        Ok(NoteSaved {
            note,
            cleanup_warning,
        })
    }

    pub(crate) fn archive(&self, folder: &Path, id: &str, archived: bool) -> Result<(), ApiError> {
        let db = self.db(folder)?;
        let conn = db.lock();
        let count = conn.execute(
            "UPDATE notes SET archived=?2, closed_by_axo=0, updated_at=?3 WHERE id=?1",
            params![id, archived, now(&conn)?],
        )?;
        drop(conn);
        if count == 0 {
            return Err(note_not_found(id));
        }
        self.changed(folder);
        Ok(())
    }

    pub(crate) fn delete(&self, folder: &Path, id: &str) -> Result<NoteDeleted, ApiError> {
        validate_name(id)?;
        let db = self.db(folder)?;
        let conn = db.lock();
        let dir = storage_directory(folder, &Path::new(NOTES_FILES_REL).join(id), false)?;
        if conn.execute("DELETE FROM notes WHERE id=?1", [id])? == 0 {
            return Err(note_not_found(id));
        }
        let cleanup_warning = cleanup_warning(id, ignore_missing(fs::remove_dir_all(dir)));
        drop(conn);
        self.changed(folder);
        Ok(NoteDeleted { cleanup_warning })
    }

    pub(crate) fn rename_tag(
        &self,
        folder: &Path,
        from: &str,
        to: Option<&str>,
    ) -> Result<(), ApiError> {
        let from = normalize_tag(from);
        let to = to.map(normalize_tag);
        if from.is_empty() || to.as_ref().is_some_and(String::is_empty) {
            return Err(ApiError::InvalidArgument("Tag cannot be blank".into()));
        }
        let db = self.db(folder)?;
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = {
            let mut statement = tx.prepare("SELECT id, tags FROM notes")?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, read_json::<Vec<String>>(row, 1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let now = now(&tx)?;
        for (id, tags) in rows {
            if tags.contains(&from) {
                let tags = dedup(tags.into_iter().filter_map(|tag| {
                    if tag == from {
                        to.clone()
                    } else {
                        Some(tag)
                    }
                }));
                tx.execute(
                    "UPDATE notes SET tags=?2, updated_at=?3 WHERE id=?1",
                    params![id, json(&tags)?, now],
                )?;
            }
        }
        tx.commit()?;
        drop(conn);
        self.changed(folder);
        Ok(())
    }

    fn comment(
        &self,
        folder: &Path,
        id: &str,
        text: &str,
        close: bool,
        session_id: Option<&str>,
    ) -> Result<Note, ApiError> {
        if text.trim().is_empty() {
            return Err(ApiError::InvalidArgument("Comment cannot be blank".into()));
        }
        let db = self.db(folder)?;
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now(&tx)?;
        if tx.execute(
            "UPDATE notes SET archived=archived OR ?2, closed_by_axo=closed_by_axo OR ?2, updated_at=?3 WHERE id=?1",
            params![id, close, now],
        )? == 0 {
            return Err(note_not_found(id));
        }
        tx.execute("INSERT INTO note_comments (note_id, text, closed, session_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, text, close, session_id, now])?;
        let note = get_note(&tx, id)?;
        tx.commit()?;
        drop(conn);
        self.changed(folder);
        Ok(note)
    }

    /// An existing note's regular, non-symlinked attachment file.
    pub(crate) fn attachment(
        &self,
        folder: &Path,
        id: &str,
        name: &str,
    ) -> Result<PathBuf, ApiError> {
        validate_name(id)?;
        validate_name(name)?;
        let db = self.db(folder)?;
        let conn = db.lock();
        require_note(&conn, id)?;
        let path =
            storage_directory(folder, &Path::new(NOTES_FILES_REL).join(id), false)?.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => Ok(path),
            Ok(_) => Err(ApiError::NotFound(format!("Note attachment {id}/{name}"))),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Err(ApiError::NotFound(format!("Note attachment {id}/{name}")))
            }
            Err(error) => Err(error.into()),
        }
    }

    fn changed(&self, folder: &Path) {
        deliver(
            &self.events,
            HostEvent::NotesChanged(folder.to_string_lossy().into_owned()),
        );
    }
}

fn note_not_found(id: &str) -> ApiError {
    ApiError::NotFound(format!("Note {id}"))
}

fn require_note(conn: &Connection, id: &str) -> Result<(), ApiError> {
    conn.query_row("SELECT 1 FROM notes WHERE id=?1", [id], |_| Ok(()))
        .optional()?
        .ok_or_else(|| note_not_found(id))
}

fn get_note(conn: &Connection, id: &str) -> Result<Note, ApiError> {
    let mut note = conn
        .query_row(
            &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE id=?1"),
            [id],
            read_note,
        )
        .optional()?
        .ok_or_else(|| note_not_found(id))?;
    note.comments = comments(conn, id)?;
    Ok(note)
}

fn read_note(row: &Row<'_>) -> rusqlite::Result<Note> {
    let parts: Vec<ChatPart> = read_json(row, 1)?;
    Ok(Note {
        id: row.get(0)?,
        title: title(&parts),
        parts,
        tags: read_json(row, 2)?,
        color: row
            .get::<_, Option<String>>(3)?
            .map(|color| parse_json(&color, 3))
            .transpose()?,
        pinned: row.get(4)?,
        archived: row.get(5)?,
        closed_by_axo: row.get(6)?,
        comments: Vec::new(),
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn comments(conn: &Connection, id: &str) -> rusqlite::Result<Vec<NoteComment>> {
    let mut statement = conn.prepare_cached("SELECT id, text, closed, session_id, created_at FROM note_comments WHERE note_id=?1 ORDER BY id")?;
    let rows = statement.query_map([id], |row| {
        Ok(NoteComment {
            id: row.get(0)?,
            text: row.get(1)?,
            closed: row.get(2)?,
            session_id: row.get(3)?,
            created_at: row.get(4)?,
        })
    })?;
    rows.collect()
}

fn now(conn: &Connection) -> rusqlite::Result<String> {
    conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |row| {
        row.get(0)
    })
}

fn json(value: &impl Serialize) -> Result<String, ApiError> {
    serde_json::to_string(value).map_err(|error| ApiError::Internal(error.to_string()))
}

fn read_json<T: DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    parse_json(&row.get::<_, String>(column)?, column)
}

fn parse_json<T: DeserializeOwned>(value: &str, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
    })
}

fn normalize_tag(tag: &str) -> String {
    let tag = tag.trim();
    tag.strip_prefix('#').unwrap_or(tag).trim().to_lowercase()
}

fn dedup(tags: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.filter(|tag| !tag.is_empty() && seen.insert(tag.clone()))
        .collect()
}

fn flatten(parts: &[ChatPart], reference: impl Fn(&mut String, &str)) -> String {
    let mut body = String::new();
    for part in parts {
        match part {
            ChatPart::Text { text } | ChatPart::Paste { text } => body.push_str(text),
            ChatPart::File { path } => reference(&mut body, path),
            ChatPart::Saved { url, .. } => reference(&mut body, url),
            ChatPart::Content { name, .. } => reference(&mut body, name),
        }
    }
    body
}

fn title(parts: &[ChatPart]) -> String {
    let body = flatten(parts, |body, path| {
        body.push_str(last_segment(path.trim_end_matches(['/', '\\'])))
    });
    let line = body
        .lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let line = line
        .strip_prefix("- [ ] ")
        .or_else(|| line.strip_prefix("- [x] "))
        .unwrap_or(line)
        .trim();
    if line.is_empty() {
        "Untitled note".into()
    } else {
        line.chars().take(80).collect()
    }
}

fn last_segment(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

fn validate_name(name: &str) -> Result<(), ApiError> {
    if name.contains(['/', '\\', '\0'])
        || Path::new(name).file_name().and_then(|part| part.to_str()) != Some(name)
    {
        return Err(ApiError::InvalidArgument(format!(
            "Invalid note path component: {name:?}"
        )));
    }
    Ok(())
}

/// Never follow a preexisting symlink from the project into another directory.
fn storage_directory(folder: &Path, relative: &Path, create: bool) -> Result<PathBuf, ApiError> {
    let mut path = folder.to_owned();
    for component in relative {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => {
                return Err(ApiError::InvalidArgument(format!(
                    "Not a local notes directory: {}",
                    path.display()
                )))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if !create {
                    return Ok(folder.join(relative));
                }
                fs::create_dir(&path)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

fn pending_uploads(
    parts: &[ChatPart],
    prefix: &str,
) -> Result<Vec<(usize, String, Vec<u8>)>, ApiError> {
    let too_large =
        || ApiError::InvalidArgument("A note can contain at most 20 MiB of content.".into());
    let mut remaining = MAX_CONTENT_BYTES;
    let mut uploads = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        match part {
            ChatPart::Content { name, bytes } => {
                let name = last_segment(name);
                validate_name(name)?;
                if bytes.len() > remaining.div_ceil(3) * 4 {
                    return Err(too_large());
                }
                let bytes = STANDARD.decode(bytes).map_err(|error| {
                    ApiError::InvalidArgument(format!("Invalid content bytes: {error}"))
                })?;
                remaining = remaining.checked_sub(bytes.len()).ok_or_else(too_large)?;
                uploads.push((index, name.to_owned(), bytes));
            }
            ChatPart::Saved { url, .. } => {
                let name = url.strip_prefix(prefix).ok_or_else(|| {
                    ApiError::InvalidArgument("Saved attachments must belong to this note".into())
                })?;
                validate_name(name)?;
            }
            _ => (),
        }
    }
    Ok(uploads)
}

fn write_upload(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    created: &mut Vec<PathBuf>,
) -> Result<String, ApiError> {
    let (stem, extension) = name
        .rfind('.')
        .filter(|&dot| dot > 0)
        .map_or((name, ""), |dot| name.split_at(dot));
    let mut suffix = 1;
    loop {
        let candidate = if suffix == 1 {
            name.to_owned()
        } else {
            format!("{stem}-{suffix}{extension}")
        };
        let path = dir.join(&candidate);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                created.push(path);
                file.write_all(bytes)?;
                file.sync_all()?;
                return Ok(candidate);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => suffix += 1,
            Err(error) => return Err(error.into()),
        }
    }
}

fn is_image(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "gif", "webp", "bmp"]
                .iter()
                .any(|image| ext.eq_ignore_ascii_case(image))
        })
}

fn prune_files(dir: &Path, prefix: &str, parts: &[ChatPart]) -> std::io::Result<()> {
    let keep: HashSet<_> = parts
        .iter()
        .filter_map(|part| match part {
            ChatPart::Saved { url, .. } => url.strip_prefix(prefix),
            _ => None,
        })
        .collect();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => return ignore_missing(Err(error)),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            && !entry
                .file_name()
                .to_str()
                .is_some_and(|name| keep.contains(name))
        {
            ignore_missing(fs::remove_file(entry.path()))?;
        }
    }
    Ok(())
}

/// The mutation already committed; a failed file cleanup only leaves stray files behind.
fn cleanup_warning(id: &str, result: std::io::Result<()>) -> Option<String> {
    #[cfg(test)]
    let result = result.and(tests::injected_cleanup());
    let error = result.err()?;
    tracing::warn!(%error, note = id, "Could not clean up note attachments");
    Some(format!(
        "Could not clean up attachment files of note {id}: {error}"
    ))
}

fn ignore_missing(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Arc<NotesService>) {
        (
            tempfile::tempdir().unwrap(),
            NotesService::new(Arc::new(|_| Ok(()))),
        )
    }

    fn input() -> NoteInput {
        NoteInput {
            id: None,
            parts: Vec::new(),
            tags: Vec::new(),
            color: None,
            pinned: false,
        }
    }

    fn content(name: &str) -> ChatPart {
        ChatPart::Content {
            name: name.into(),
            bytes: STANDARD.encode(b"sample"),
        }
    }

    #[test]
    fn attachment_paths_stay_in_the_note() {
        let (folder, notes) = setup();
        let note = notes
            .save(
                folder.path(),
                NoteInput {
                    parts: vec![content("../../evil.png")],
                    ..input()
                },
            )
            .unwrap()
            .note;
        assert_eq!(
            note.parts,
            vec![ChatPart::Saved {
                url: format!("note://{}/evil.png", note.id),
                image: true
            }]
        );
        let path = notes
            .attachment(folder.path(), &note.id, "evil.png")
            .unwrap();
        assert_eq!(
            path,
            folder
                .path()
                .join(NOTES_FILES_REL)
                .join(&note.id)
                .join("evil.png")
        );
        assert_eq!(fs::read(&path).unwrap(), b"sample");
        assert!(matches!(
            notes.attachment(folder.path(), &note.id, "../x"),
            Err(ApiError::InvalidArgument(_))
        ));
        let foreign = NoteInput {
            id: Some(note.id.clone()),
            parts: vec![ChatPart::Saved {
                url: "note://elsewhere/evil.png".into(),
                image: true,
            }],
            ..input()
        };
        assert!(matches!(
            notes.save(folder.path(), foreign),
            Err(ApiError::InvalidArgument(_))
        ));
        #[cfg(unix)]
        {
            let target = folder.path().join("outside.txt");
            fs::write(&target, "outside the notes directory").unwrap();
            std::os::unix::fs::symlink(&target, path.with_file_name("symlink.txt")).unwrap();
            assert!(matches!(
                notes.attachment(folder.path(), &note.id, "symlink.txt"),
                Err(ApiError::NotFound(_))
            ));

            // A symlinked note directory never leads outside the project's notes.
            let other = notes.save(folder.path(), input()).unwrap().note;
            let outside = folder.path().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("evil.png"), "outside").unwrap();
            std::os::unix::fs::symlink(
                &outside,
                folder.path().join(NOTES_FILES_REL).join(&other.id),
            )
            .unwrap();
            assert!(matches!(
                notes.attachment(folder.path(), &other.id, "evil.png"),
                Err(ApiError::InvalidArgument(_))
            ));
        }
        assert!(matches!(
            notes.attachment(folder.path(), &note.id, "missing.png"),
            Err(ApiError::NotFound(_))
        ));
        assert!(matches!(
            notes.attachment(folder.path(), "nonexistent", "evil.png"),
            Err(ApiError::NotFound(_))
        ));
    }

    thread_local! {
        static FAIL_CLEANUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn injected_cleanup() -> std::io::Result<()> {
        if FAIL_CLEANUP.get() {
            return Err(std::io::Error::other("injected cleanup failure"));
        }
        Ok(())
    }

    #[test]
    fn failed_cleanup_still_reports_the_committed_mutation() {
        let folder = tempfile::tempdir().unwrap();
        let events = Arc::new(parking_lot::Mutex::new(0));
        let counted = Arc::clone(&events);
        let notes = NotesService::new(Arc::new(move |_| {
            *counted.lock() += 1;
            Ok(())
        }));
        FAIL_CLEANUP.set(true);
        let saved = notes.save(folder.path(), input()).unwrap();
        assert!(saved.cleanup_warning.is_some());
        assert_eq!(notes.list(folder.path()).unwrap(), vec![saved.note.clone()]);
        assert_eq!(*events.lock(), 1);
        let deleted = notes.delete(folder.path(), &saved.note.id).unwrap();
        assert!(deleted.cleanup_warning.is_some());
        assert!(notes.list(folder.path()).unwrap().is_empty());
        assert_eq!(*events.lock(), 2);
        FAIL_CLEANUP.set(false);
        assert!(notes
            .save(folder.path(), input())
            .unwrap()
            .cleanup_warning
            .is_none());
    }

    #[test]
    fn eviction_keeps_one_connection_while_an_operation_holds_it() {
        let (folder, notes) = setup();
        let other = tempfile::tempdir().unwrap();
        let held = notes.db(folder.path()).unwrap();
        notes.evict(folder.path());
        notes.evict(folder.path());
        let reopened = notes.db(folder.path()).unwrap();
        assert!(Arc::ptr_eq(&held, &reopened));

        notes.evict(folder.path());
        drop((held, reopened));
        notes.db(other.path()).unwrap();
        assert!(!notes.dbs.lock().contains_key(folder.path()));

        let fresh = notes.db(folder.path()).unwrap();
        drop(fresh);
        notes.evict(folder.path());
        assert!(!notes.dbs.lock().contains_key(folder.path()));
    }

    #[test]
    fn dropping_saved_parts_and_deleting_notes_remove_files() {
        let (folder, notes) = setup();
        let note = notes
            .save(
                folder.path(),
                NoteInput {
                    parts: vec![content("one.txt"), content("two.txt")],
                    ..input()
                },
            )
            .unwrap()
            .note;
        let removed = notes
            .attachment(folder.path(), &note.id, "one.txt")
            .unwrap();
        let kept = notes
            .attachment(folder.path(), &note.id, "two.txt")
            .unwrap();
        notes
            .save(
                folder.path(),
                NoteInput {
                    id: Some(note.id.clone()),
                    parts: vec![note.parts[1].clone()],
                    ..input()
                },
            )
            .unwrap();
        assert!(!removed.exists());
        assert!(kept.is_file());
        notes.delete(folder.path(), &note.id).unwrap();
        assert!(!kept.parent().unwrap().exists());
    }

    #[test]
    fn user_can_reopen_a_note_closed_by_axo() {
        let (folder, notes) = setup();
        let note = notes.save(folder.path(), input()).unwrap().note;
        let note = notes
            .comment(folder.path(), &note.id, "Done", true, Some("session"))
            .unwrap();
        assert!(note.archived && note.closed_by_axo && note.comments[0].closed);
        notes
            .save(
                folder.path(),
                NoteInput {
                    id: Some(note.id.clone()),
                    ..input()
                },
            )
            .unwrap();
        let closed = notes.get(folder.path(), &note.id).unwrap();
        assert!(closed.archived && closed.closed_by_axo);
        notes.archive(folder.path(), &note.id, false).unwrap();
        let open = notes.get(folder.path(), &note.id).unwrap();
        assert!(!open.archived && !open.closed_by_axo);
        assert!(open.comments[0].closed);
    }

    #[test]
    fn renaming_tags_merges_and_removes_across_notes() {
        let (folder, notes) = setup();
        for tags in [vec![" #Bug ", "release", "BUG"], vec!["bug", "other"]] {
            notes
                .save(
                    folder.path(),
                    NoteInput {
                        tags: tags.into_iter().map(String::from).collect(),
                        ..input()
                    },
                )
                .unwrap();
        }
        notes
            .rename_tag(folder.path(), "#BUG", Some("Release"))
            .unwrap();
        let tags: Vec<_> = notes
            .list(folder.path())
            .unwrap()
            .into_iter()
            .map(|note| note.tags)
            .collect();
        assert_eq!(tags, vec![vec!["release", "other"], vec!["release"]]);
        notes.rename_tag(folder.path(), "release", None).unwrap();
        let tags: Vec<_> = notes
            .list(folder.path())
            .unwrap()
            .into_iter()
            .map(|note| note.tags)
            .collect();
        assert_eq!(tags, vec![vec!["other"], vec![]]);
    }
}
