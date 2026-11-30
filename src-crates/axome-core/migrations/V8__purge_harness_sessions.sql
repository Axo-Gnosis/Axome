-- Purge external CLI harness session rows after removing external CLI harness support.
DELETE FROM indexed_sessions WHERE source_id LIKE 'harness:%';
DELETE FROM session_index_sources WHERE source_id LIKE 'harness:%';
DELETE FROM archived_sessions WHERE source_id LIKE 'harness:%';
