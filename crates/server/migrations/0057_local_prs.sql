-- Local PRs (issue ea8ea532): a head and a base branch in a repository, kept only here, never in the repository.
-- Owned by the LocalPrs actor (local/prs.rs).
CREATE TABLE local_prs (
  repo_path TEXT NOT NULL,          -- the repository's main checkout
  number INTEGER NOT NULL,          -- 1, 2, … per repository
  head TEXT NOT NULL,               -- branch names
  base TEXT NOT NULL,
  title TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL DEFAULT 'open', -- open | merged | closed
  merged_sha TEXT NOT NULL DEFAULT '',
  merged_ms INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_path, number)
);

-- The reviews posted on a Local PR, as Forgejo would keep them: the approval gate reads them.
CREATE TABLE local_pr_reviews (
  repo_path TEXT NOT NULL,
  number INTEGER NOT NULL,
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  event TEXT NOT NULL,              -- APPROVED | REQUEST_CHANGES | COMMENT
  body TEXT NOT NULL DEFAULT '',
  comments TEXT NOT NULL DEFAULT '[]', -- the planned code comments, JSON
  head_sha TEXT NOT NULL,
  at_ms INTEGER NOT NULL
);
CREATE INDEX local_pr_reviews_pr ON local_pr_reviews (repo_path, number);

-- A repository marked "always sync" pushes its base and open heads to its remotes after a merge.
CREATE TABLE local_pr_sync (
  repo_path TEXT PRIMARY KEY,
  always INTEGER NOT NULL
);
