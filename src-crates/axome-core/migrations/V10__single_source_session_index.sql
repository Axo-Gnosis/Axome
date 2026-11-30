ALTER TABLE indexed_sessions RENAME TO legacy_indexed_sessions;
ALTER TABLE session_index_sources RENAME TO legacy_session_index_sources;
ALTER TABLE archived_sessions RENAME TO legacy_archived_sessions;

CREATE TABLE session_index_folders (
  folder_path  TEXT PRIMARY KEY NOT NULL,
  refreshed_at TEXT,
  error        TEXT,
  warning      TEXT
);

CREATE TABLE indexed_sessions (
  folder_path       TEXT NOT NULL REFERENCES session_index_folders (folder_path) ON DELETE CASCADE,
  session_id        TEXT NOT NULL,
  title             TEXT,
  updated_at        TEXT,
  model             TEXT,
  last_message      TEXT,
  last_message_role TEXT CHECK (last_message_role IN ('user', 'agent')),
  message_count     INTEGER CHECK (message_count >= 0 AND message_count <= 4294967295),
  PRIMARY KEY (folder_path, session_id)
);

-- An Axo archive is keyed by journal session ID, not by an observation that a
-- refresh could delete. Copy it even if we have never indexed that session.
CREATE TABLE archived_sessions (
  session_id  TEXT PRIMARY KEY NOT NULL,
  archived_at TEXT NOT NULL
);

INSERT INTO archived_sessions (session_id, archived_at)
SELECT session_id, archived_at
FROM legacy_archived_sessions WHERE source_id = 'axo';

-- Prefer the old default Axo folder status if other presets were present.
WITH folder_status AS (
  SELECT scope_folder, refreshed_at, status, message,
    row_number() OVER (PARTITION BY scope_folder ORDER BY
      (preset = '') DESC, julianday(refreshed_at) DESC, rowid DESC) AS rank
  FROM legacy_session_index_sources
  WHERE source_id = 'axo' AND typeof(scope_folder) = 'text'
    AND trim(scope_folder) <> '' AND instr(scope_folder, char(0)) = 0
)
INSERT INTO session_index_folders (folder_path, refreshed_at, error, warning)
SELECT scope_folder,
  CASE WHEN typeof(refreshed_at) = 'text' THEN refreshed_at END,
  CASE WHEN status IS NOT 'ready' AND typeof(message) = 'text' THEN message END,
  CASE WHEN status = 'ready' AND typeof(message) = 'text' THEN message END
FROM folder_status WHERE rank = 1;

-- Build parents from the actual observations, including old unscoped rows
-- and rows whose legacy foreign key was missing. Sanitize optional fields
-- instead of letting a malformed row abort the migration (and reset the DB).
INSERT OR IGNORE INTO session_index_folders (folder_path)
SELECT folder_path FROM legacy_indexed_sessions
WHERE source_id = 'axo' AND typeof(folder_path) = 'text'
  AND trim(folder_path) <> '' AND instr(folder_path, char(0)) = 0;

WITH observations AS (
  SELECT i.*,
    row_number() OVER (PARTITION BY i.folder_path, i.session_id ORDER BY
      (i.scope_folder = i.folder_path) DESC, julianday(i.updated_at) DESC,
      (i.preset = '') DESC, i.rowid DESC) AS rank
  FROM legacy_indexed_sessions i JOIN session_index_folders f USING (folder_path)
  WHERE i.source_id = 'axo' AND typeof(i.session_id) = 'text'
    AND trim(i.session_id) <> '' AND instr(i.session_id, char(0)) = 0
)
INSERT INTO indexed_sessions (folder_path, session_id, title, updated_at, model,
                              last_message, last_message_role, message_count)
SELECT folder_path, session_id,
  CASE WHEN typeof(title) = 'text' THEN title END,
  CASE WHEN typeof(updated_at) = 'text' THEN updated_at END,
  CASE WHEN typeof(model) = 'text' THEN model END,
  CASE WHEN typeof(last_message) = 'text' THEN last_message END,
  CASE WHEN last_message_role IN ('user', 'agent') THEN last_message_role END,
  CASE WHEN typeof(message_count) = 'integer' AND message_count BETWEEN 0 AND 4294967295
    THEN message_count END
FROM observations WHERE rank = 1;

DROP TABLE legacy_indexed_sessions;
DROP TABLE legacy_session_index_sources;
DROP TABLE legacy_archived_sessions;
