-- A queue item's owner (a lane's goal queued as one item): an issue or a lane, exactly one. `work_queue` is rebuilt
-- to make `issue_id` nullable; `open_db` runs migrations with foreign keys off. Each owner is queued once at a time.
CREATE TABLE work_queue_new (
  issue_id TEXT UNIQUE REFERENCES issues (id) ON DELETE CASCADE, -- an issue's item
  lane_id INTEGER UNIQUE,             -- a lane's item: its goal, set up on the lane page
  cwd TEXT NOT NULL,
  position INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done')),
  goal_id TEXT NOT NULL DEFAULT '',
  added_ms INTEGER NOT NULL,
  agent INTEGER,
  one_shot INTEGER NOT NULL DEFAULT 0,
  reader_merges INTEGER NOT NULL DEFAULT 0,
  agent_kind TEXT NOT NULL DEFAULT '' CHECK (agent_kind IN ('', 'claude', 'pi')),
  agent_model TEXT NOT NULL DEFAULT '',
  CHECK ((issue_id IS NULL) != (lane_id IS NULL))
);
INSERT INTO work_queue_new (issue_id, cwd, position, state, goal_id, added_ms, agent, one_shot, reader_merges,
  agent_kind, agent_model)
SELECT issue_id, cwd, position, state, goal_id, added_ms, agent, one_shot, reader_merges, agent_kind, agent_model
FROM work_queue;
DROP TABLE work_queue;
ALTER TABLE work_queue_new RENAME TO work_queue;
CREATE INDEX work_queue_cwd ON work_queue (cwd, position);
