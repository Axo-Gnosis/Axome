-- The saved-project catalog owns both creation and last-opened times.
WITH
source_lists AS (
  SELECT key, CASE WHEN typeof(value_json) = 'text' AND json_valid(value_json)
    THEN CASE WHEN json_type(value_json) = 'array' THEN value_json END
  END AS list
  FROM app_state
  WHERE key IN ('saved_projects', 'recent_folders')
),
objects AS (
  SELECT source_lists.key, entry.key AS position,
    CASE WHEN entry.type = 'object' THEN entry.value END AS object
  FROM source_lists CROSS JOIN json_each(source_lists.list) AS entry
),
fields AS (
  SELECT key, position,
    CASE WHEN json_type(object, '$.path') = 'text' THEN object ->> '$.path' END AS path,
    CASE WHEN json_type(object, '$.target') = 'text' THEN object ->> '$.target' END AS target,
    CASE
      WHEN json_type(object, '$.addedAt') = 'integer' THEN object ->> '$.addedAt'
      WHEN json_type(object, '$.added_at') = 'integer' THEN object ->> '$.added_at'
    END AS added_at,
    CASE WHEN json_type(object, '$.opened_at') = 'text' THEN object ->> '$.opened_at' END AS opened_at
  FROM objects
),
routed_rows AS (
  SELECT key, position, added_at, opened_at,
    CASE
      WHEN substr(path, 1, 8) = 'axome://' THEN
        CASE WHEN instr(substr(path, 9), '/') > 1 THEN path END
      WHEN path = '' THEN NULL
      WHEN key = 'recent_folders' OR target = 'local' THEN path
      WHEN target <> '' AND instr(target, '/') = 0 THEN 'axome://' || target ||
        CASE WHEN substr(path, 1, 1) = '/' THEN path ELSE '/' || path END
    END AS path
  FROM fields
),
recent_stamps AS (
  SELECT path, position, opened_at,
    CASE
      WHEN upper(substr(opened_at, -1)) = 'Z' THEN 'Z'
      WHEN substr(opened_at, -6) GLOB '[+-][0-9][0-9]:[0-9][0-9]' THEN substr(opened_at, -6)
    END AS zone
  FROM routed_rows
  WHERE key = 'recent_folders' AND path IS NOT NULL
),
recent_parts AS (
  SELECT path, position, upper(substr(opened_at, 1, 19)) AS seconds, zone,
    substr(opened_at, 20, length(opened_at) - 19 - length(zone)) AS fraction
  FROM recent_stamps
  WHERE length(opened_at) >= 19 + length(zone)
),
recent_times AS (
  -- Strip subseconds before SQLite parses the time: the old reader truncated
  -- to milliseconds, while SQLite can round across a millisecond boundary.
  SELECT path, position, unixepoch(seconds || zone) * 1000 +
    CAST(substr(substr(fraction, 2) || '000', 1, 3) AS INTEGER) AS opened_at
  FROM recent_parts
  WHERE seconds GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]'
    AND (fraction = '' OR (fraction GLOB '.[0-9]*' AND substr(fraction, 2) NOT GLOB '*[^0-9]*'))
),
recent_paths AS (
  SELECT path, min(position) AS position,
    min(opened_at) AS first_opened_at, max(opened_at) AS last_opened_at
  FROM recent_times
  WHERE opened_at IS NOT NULL
  GROUP BY path
),
catalog_rows AS (
  SELECT saved.path, saved.position, saved.added_at,
    coalesce(recent.last_opened_at, saved.added_at) AS last_opened_at
  FROM routed_rows AS saved LEFT JOIN recent_paths AS recent USING (path)
  WHERE saved.key = 'saved_projects' AND saved.path IS NOT NULL AND typeof(saved.added_at) = 'integer'
  UNION ALL
  SELECT path, position, first_opened_at, last_opened_at
  FROM recent_paths
  WHERE NOT EXISTS (SELECT 1 FROM source_lists WHERE key = 'saved_projects')
),
catalog AS (
  SELECT path, min(position) AS position, min(added_at) AS added_at, max(last_opened_at) AS last_opened_at
  FROM catalog_rows
  GROUP BY path
)
INSERT INTO app_state (key, value_json, updated_at)
SELECT 'saved_projects',
  json_group_array(json_object('path', path, 'addedAt', added_at, 'lastOpenedAt', last_opened_at) ORDER BY position),
  strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM catalog
-- An empty array is authoritative. A malformed catalog must stay readable
-- as an error, not be replaced with recents or trigger a database reset.
HAVING count(*) > 0 OR EXISTS (SELECT 1 FROM source_lists WHERE key = 'saved_projects' AND list IS NOT NULL)
ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at;

DELETE FROM app_state WHERE key IN ('recent_folders', 'web_workbench_manifest');
