-- Start work (an issue worked by hand): the branch and worktree made for an issue. Owned by the Issues actor. A Local
-- PR opened from the branch links itself to the issue.
CREATE TABLE issue_branches (
  issue_id TEXT NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
  repo_path TEXT NOT NULL,   -- the main checkout
  branch TEXT NOT NULL,
  worktree TEXT NOT NULL,
  started_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_path, branch)
);
CREATE INDEX issue_branches_issue ON issue_branches (issue_id);
