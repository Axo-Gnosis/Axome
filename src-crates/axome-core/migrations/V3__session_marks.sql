-- One exclusive mark per journal session ID, so an index refresh never clears it.
CREATE TABLE session_marks (
  session_id TEXT PRIMARY KEY NOT NULL,
  mark       TEXT NOT NULL CHECK (mark IN ('pinned', 'archived')),
  marked_at  TEXT NOT NULL
);
INSERT INTO session_marks (session_id, mark, marked_at)
  SELECT session_id, 'archived', archived_at FROM archived_sessions;
DROP TABLE archived_sessions;
