-- Goals (goals/group-sessions): a saved issue set up as a goal (interview, facts, plan) in a setup session, then
-- worked group by group. Every stage is kept, markdown with its JSON beside it, as issues' are.
CREATE TABLE goals (
  id TEXT PRIMARY KEY,
  issue_id TEXT NOT NULL,
  continues_id TEXT,              -- the goal this one continues (Continue as new goal)
  session_id TEXT NOT NULL DEFAULT '', -- the setup session
  slug TEXT NOT NULL,             -- branch names in group sessions: <slug>-<n>
  title TEXT NOT NULL,
  cwd TEXT NOT NULL,              -- the repository
  kind TEXT NOT NULL,             -- claude | pi
  progress TEXT NOT NULL,         -- setup | setup_cancelled | ready | ended | done
  ended_reason TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE INDEX goals_session ON goals (session_id);
CREATE INDEX goals_issue ON goals (issue_id);

CREATE TABLE goal_stages (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  stage TEXT NOT NULL,            -- interview | facts | plan | groups
  n INTEGER NOT NULL,             -- 1, 2… within the stage
  markdown TEXT NOT NULL,
  json TEXT NOT NULL,             -- what was proposed, then the reader's decision, feedback and result
  created_ms INTEGER NOT NULL,
  PRIMARY KEY (goal_id, stage, n)
);

CREATE TABLE goal_groups (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  n INTEGER NOT NULL,
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL DEFAULT 'not_started', -- not_started | running | closed | done | carried
  branch TEXT NOT NULL DEFAULT '',
  worktree TEXT NOT NULL DEFAULT '',
  pr_url TEXT NOT NULL DEFAULT '',
  pr_number INTEGER,
  patch_path TEXT NOT NULL DEFAULT '',
  done_by TEXT NOT NULL DEFAULT '', -- merge | reader (Group done)
  PRIMARY KEY (goal_id, n)
);

CREATE TABLE goal_steps (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  group_n INTEGER NOT NULL,
  id TEXT NOT NULL,               -- N.M
  text TEXT NOT NULL,
  verify TEXT,                    -- NULL: verify: manual
  done_ms INTEGER,
  output TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (goal_id, id)
);

CREATE TABLE goal_deviations (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  group_n INTEGER NOT NULL,
  text TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);

-- The reader's corrections to a frozen plan: dated, with the wording each replaces.
CREATE TABLE goal_corrections (
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  created_ms INTEGER NOT NULL,
  replaces TEXT NOT NULL DEFAULT '',
  text TEXT NOT NULL
);
