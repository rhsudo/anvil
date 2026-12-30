-- What caused each bug, as the session that fixed it named it (the bug_cause tool): the last answer; every one is an
-- event in the issue's history. Owned by the issues actor.
CREATE TABLE issue_causes (
  issue_id TEXT PRIMARY KEY NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
  kind TEXT NOT NULL,              -- pr | commit | none
  pr_url TEXT NOT NULL DEFAULT '', -- pr: its url, never a bare number (a repository can have a Local and a forge PR 5)
  sha TEXT NOT NULL DEFAULT '',    -- commit: pushed straight to the default branch
  reason TEXT NOT NULL DEFAULT '', -- none: why
  at_ms INTEGER NOT NULL
);
