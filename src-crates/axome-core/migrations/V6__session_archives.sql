-- User-archived sessions in the Sessions sidebar. Stored separately from
-- indexed_sessions so atomic source refreshes never clobber archive state.
CREATE TABLE archived_sessions (
  source_id   TEXT NOT NULL, -- 'harness:<harness id>' | 'axo'
  session_id  TEXT NOT NULL,
  archived_at TEXT NOT NULL,
  PRIMARY KEY (source_id, session_id)
);
