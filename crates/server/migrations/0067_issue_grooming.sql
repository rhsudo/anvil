-- How the reader groomed an issue (marked it ready for work): '' when not groomed. `ready` stays the one flag; this
-- only says how. An issue already ready was marked by the reader on its page.
ALTER TABLE issues ADD COLUMN groomed TEXT NOT NULL DEFAULT ''
  CHECK (groomed IN ('', 'created', 'approved', 'lane_priority', 'marked'));
UPDATE issues SET groomed = 'marked' WHERE ready = 1;
-- Anvil made it (a watcher, automation), not the reader or an agent: its `created` event's actor is the system.
ALTER TABLE issues ADD COLUMN automated INTEGER NOT NULL DEFAULT 0;
UPDATE issues SET automated = 1 WHERE id IN (
  SELECT subject_id FROM events WHERE subject = 'issue' AND action = 'created' AND actor = 'system');
