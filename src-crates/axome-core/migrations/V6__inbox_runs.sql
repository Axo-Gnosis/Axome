ALTER TABLE indexed_sessions ADD COLUMN run_id TEXT;
ALTER TABLE indexed_sessions ADD COLUMN run_outcome TEXT CHECK (run_outcome IN ('done', 'failed', 'interrupted'));
ALTER TABLE indexed_sessions ADD COLUMN run_detail TEXT;
ALTER TABLE chat_flags ADD COLUMN unseen_run_id TEXT;
ALTER TABLE chat_flags DROP COLUMN unseen;
-- Unread marks from before V6 named no run; rows that held nothing else go with them.
DELETE FROM chat_flags WHERE mark IS NULL;
