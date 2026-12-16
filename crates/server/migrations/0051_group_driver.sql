-- A group's plan stage (.ai/plan-stage.md): a plan session plans the group first, then Anvil hands the approved plan to
-- the session that builds it. The repository or group session that started the group (group_start, the next group of a
-- close) is that session, kept here while the plan session runs; empty: Anvil starts a group session.
ALTER TABLE goal_groups ADD COLUMN driver TEXT NOT NULL DEFAULT '';
-- The group's latest plan session, kept once it ends (session_id moves to the session that builds): its title and goal.
ALTER TABLE goal_groups ADD COLUMN plan_session_id TEXT NOT NULL DEFAULT '';

-- A group's approved plan replaces its steps (the outline the goal's setup wrote, or an earlier plan of a restarted
-- group). Nothing is deleted: a replaced step is kept with `replaced_ms` and every read skips it, so its id is unique
-- only among the live steps. SQLite can't change a primary key in place: the table is rebuilt.
CREATE TABLE goal_steps_live (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  group_n INTEGER NOT NULL,
  id TEXT NOT NULL,               -- N.M
  text TEXT NOT NULL,
  verify TEXT,                    -- NULL: verify: manual
  done_ms INTEGER,
  output TEXT NOT NULL DEFAULT '',
  ticked_reason TEXT NOT NULL DEFAULT '',
  asked_ms INTEGER,
  ask TEXT NOT NULL DEFAULT '',
  ticked_by TEXT NOT NULL DEFAULT '',
  ticked_command TEXT NOT NULL DEFAULT '',
  replaced_ms INTEGER
);
INSERT INTO goal_steps_live (goal_id, group_n, id, text, verify, done_ms, output, ticked_reason, asked_ms, ask,
                             ticked_by, ticked_command)
  SELECT goal_id, group_n, id, text, verify, done_ms, output, ticked_reason, asked_ms, ask, ticked_by, ticked_command
  FROM goal_steps ORDER BY rowid;
DROP TABLE goal_steps;
ALTER TABLE goal_steps_live RENAME TO goal_steps;
CREATE UNIQUE INDEX goal_steps_id ON goal_steps (goal_id, id) WHERE replaced_ms IS NULL;
