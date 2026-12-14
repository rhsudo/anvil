-- Goal "A work queue…", group 4. Both tables are the goals server's.
-- A goal's Follow-up: the New issue session it started; its saved issue joins the head of the repository's queue.
CREATE TABLE work_follow_ups (
  session_id TEXT PRIMARY KEY,
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE
);
-- The issues a goal covers besides its own (`goal_covers`): they close with it on merge.
CREATE TABLE goal_covers (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  issue_id TEXT NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
  PRIMARY KEY (goal_id, issue_id)
);
