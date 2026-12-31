-- A base branch a push (Always sync's after a merge, or one on request) didn't get to a remote: shown until it does.
-- Owned by the LocalPrs actor (local/prs.rs).
CREATE TABLE local_pr_failed_pushes (
  repo_path TEXT NOT NULL,          -- the repository's main checkout
  remote TEXT NOT NULL,
  base TEXT NOT NULL,
  why TEXT NOT NULL,                -- Git's reason, without a login
  at_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_path, remote, base)
);
