-- A goal's PR description session: started when its last group closes, read-only, it writes the PR's description
-- once with write_pr_description. Owned by the Goals actor.
CREATE TABLE describe_sessions (
  session_id TEXT PRIMARY KEY,
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  base TEXT NOT NULL,             -- merge-base of the PR's target and head
  head TEXT NOT NULL,             -- the last group's finished head
  pr_number INTEGER NOT NULL,
  started_ms INTEGER NOT NULL,
  written_ms INTEGER,             -- NULL until write_pr_description
  ended_ms INTEGER                -- set when it ended without writing (Cancel or Close in the dock)
);
CREATE INDEX describe_sessions_goal ON describe_sessions (goal_id);
