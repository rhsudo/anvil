-- A goal's owner (a lane's goal): an issue or a lane, exactly one. SQLite can't drop a NOT NULL in place, so `goals`
-- is rebuilt (https://www.sqlite.org/lang_altertable.html#otheralter). `open_db` runs migrations with foreign keys
-- off, so the drop deletes no child row and the children's references follow the rename.
CREATE TABLE goals_new (
  id TEXT PRIMARY KEY,
  issue_id TEXT,                  -- an issue's goal
  lane_id INTEGER,                -- a lane's goal
  continues_id TEXT,
  session_id TEXT NOT NULL DEFAULT '',
  slug TEXT NOT NULL,
  title TEXT NOT NULL,
  cwd TEXT NOT NULL,
  kind TEXT NOT NULL,
  progress TEXT NOT NULL,
  ended_reason TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL,
  model TEXT NOT NULL DEFAULT '',
  CHECK ((issue_id IS NULL) != (lane_id IS NULL))
);
INSERT INTO goals_new (id, issue_id, continues_id, session_id, slug, title, cwd, kind, progress, ended_reason,
  created_ms, updated_ms, model)
SELECT id, issue_id, continues_id, session_id, slug, title, cwd, kind, progress, ended_reason, created_ms,
  updated_ms, model FROM goals;
DROP TABLE goals;
ALTER TABLE goals_new RENAME TO goals;
CREATE INDEX goals_session ON goals (session_id);
CREATE INDEX goals_issue ON goals (issue_id);
CREATE INDEX goals_lane ON goals (lane_id);

-- A lane goal's groups and the lane issues each finishes (its plan's `Issues:` lines), stored on approval.
CREATE TABLE goal_group_issues (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  group_n INTEGER NOT NULL,
  issue_id TEXT NOT NULL,
  PRIMARY KEY (goal_id, issue_id)
);
