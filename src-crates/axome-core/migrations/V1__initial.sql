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

-- Key/value state: window manifest, per-window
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
CREATE TABLE indexed_sessions (
  folder_path       TEXT NOT NULL,
  session_id        TEXT NOT NULL,
  title             TEXT,
  updated_at        TEXT,
  model             TEXT,
  last_message      TEXT,
  last_message_role TEXT CHECK (last_message_role IN ('user', 'agent')),
  message_count     INTEGER CHECK (message_count >= 0 AND message_count <= 4294967295),
  icon              TEXT,
  run_id            TEXT,
  run_outcome       TEXT CHECK (run_outcome IN ('done', 'failed', 'interrupted')),
  run_detail        TEXT,
  PRIMARY KEY (folder_path, session_id)
);

-- Durable chat flags keyed by journal session ID, so an index refresh never clears them.
CREATE TABLE chat_flags (
  session_id    TEXT PRIMARY KEY NOT NULL,
  done          INTEGER NOT NULL DEFAULT 0 CHECK (done IN (0, 1)),
  unseen_run_id TEXT
);

-- Folders this host remembers as projects. "Open" is client state and is not stored.
CREATE TABLE projects (
  folder_path TEXT PRIMARY KEY NOT NULL,
  pinned      INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
  opened_at   TEXT NOT NULL
);
