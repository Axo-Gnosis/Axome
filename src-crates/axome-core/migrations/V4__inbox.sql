CREATE TABLE chat_flags (
    session_id TEXT PRIMARY KEY NOT NULL,
    mark TEXT CHECK (mark IN ('pinned', 'done')),
    marked_at TEXT,
    unseen INTEGER NOT NULL DEFAULT 0 CHECK (unseen IN (0, 1))
);
INSERT INTO chat_flags (session_id, mark, marked_at)
    SELECT session_id, CASE mark WHEN 'archived' THEN 'done' ELSE mark END, marked_at FROM session_marks;
DROP TABLE session_marks;
DELETE FROM app_state WHERE key = 'saved_projects';
