-- The index keeps rows only: per-folder refresh status had no reader. Rows are copied so
-- the inbox stays intact until the next sweep replaces them.
CREATE TABLE indexed_sessions_v5 (
  folder_path       TEXT NOT NULL,
  session_id        TEXT NOT NULL,
  title             TEXT,
  updated_at        TEXT,
  model             TEXT,
  last_message      TEXT,
  last_message_role TEXT CHECK (last_message_role IN ('user', 'agent')),
  message_count     INTEGER CHECK (message_count >= 0 AND message_count <= 4294967295),
  icon              TEXT,
  PRIMARY KEY (folder_path, session_id)
);
INSERT INTO indexed_sessions_v5
  SELECT folder_path, session_id, title, updated_at, model, last_message, last_message_role, message_count, icon
  FROM indexed_sessions;
DROP TABLE indexed_sessions;
ALTER TABLE indexed_sessions_v5 RENAME TO indexed_sessions;
DROP TABLE session_index_folders;
-- The one-off inbox cutover is gone with this version; so is its marker.
DELETE FROM app_state WHERE key = 'inbox_cutover';
