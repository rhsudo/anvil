-- The work queue (goal "A work queue…", group 2): issues the reader queued, per repository, in order. Their order is
-- the priority. The goals server owns it.
CREATE TABLE work_queue (
  issue_id TEXT PRIMARY KEY REFERENCES issues (id) ON DELETE CASCADE, -- queued once at a time
  cwd TEXT NOT NULL,                  -- its repository
  position INTEGER NOT NULL,          -- 0, 1, … within the repository
  state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done')),
  goal_id TEXT NOT NULL DEFAULT '',   -- the goal running it, once the runner starts one
  added_ms INTEGER NOT NULL
);
CREATE INDEX work_queue_cwd ON work_queue (cwd, position);
