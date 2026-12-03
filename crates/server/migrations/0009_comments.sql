-- G10: review drafts, kept until submitted or deleted, and threads the reader resolved in Anvil (Forgejo's API cannot
-- resolve conversations). Both are the signed-in account's.
CREATE TABLE review_drafts (
  id TEXT PRIMARY KEY,
  account TEXT NOT NULL,
  pr TEXT NOT NULL, -- the PR's url
  path TEXT NOT NULL,
  side TEXT NOT NULL, -- before | after
  line INTEGER NOT NULL,
  body TEXT NOT NULL,
  head_sha TEXT NOT NULL,
  reply_to TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL
);
CREATE INDEX review_drafts_pr ON review_drafts (account, pr);

CREATE TABLE resolved_threads (
  account TEXT NOT NULL,
  pr TEXT NOT NULL,
  thread TEXT NOT NULL,
  resolved_ms INTEGER NOT NULL,
  PRIMARY KEY (account, pr, thread)
);
