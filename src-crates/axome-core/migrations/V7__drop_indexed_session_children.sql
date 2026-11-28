-- Nested subagent rows and subagent-model search were retired from the
-- Sessions sidebar (subagents live in the chat's AgentsPanel).
ALTER TABLE indexed_sessions DROP COLUMN children_json;
