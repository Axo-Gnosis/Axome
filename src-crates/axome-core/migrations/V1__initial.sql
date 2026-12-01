-- Per-folder Nix environment configuration and cached evaluation results.
CREATE TABLE folder_nix_envs (
  folder_path   TEXT PRIMARY KEY,
  nix_file      TEXT NOT NULL,
  status        TEXT NOT NULL DEFAULT 'pending',
  env_json      TEXT,
  error_message TEXT,
  evaluated_at  TEXT,
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL
);

-- Key/value state: the saved-project catalog, window manifest, per-window
-- workbench layouts, and other frontend-owned preferences.
CREATE TABLE app_state (
  key        TEXT PRIMARY KEY,
  value_json TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

-- Finished terminal runs. A daemon outlives its clients, so a run can finish
-- while nobody is attached. Pruning clears `output` and `events_json` and sets
-- `output_expired`; the row and its exit code stay until the run is closed.
CREATE TABLE completed_runs (
  run_id         TEXT PRIMARY KEY,
  exit_code      INTEGER,
  output_start   INTEGER NOT NULL,
  output         BLOB NOT NULL,
  events_json    TEXT NOT NULL,
  finished_at    TEXT NOT NULL,
  identity_json  TEXT,             -- folder and kind; a row without it is never listed
  incarnation    TEXT NOT NULL,    -- replay cursor identity
  output_expired INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX completed_runs_finished_at ON completed_runs (finished_at);

-- Sidebar cache of chat history, rebuilt from axo's session journals.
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

-- Keyed by journal session ID, so an index refresh never clears an archive.
CREATE TABLE archived_sessions (
  session_id  TEXT PRIMARY KEY NOT NULL,
  archived_at TEXT NOT NULL
);
