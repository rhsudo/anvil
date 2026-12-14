-- Orchestration (issue b8edd650): a repository whose session keeps its work queue filled. A row means the switch is
-- on; off deletes it. `budget` is how many issues it may queue this time on, `queued` how many it has.
CREATE TABLE orchestration (
  cwd TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  budget INTEGER NOT NULL,
  queued INTEGER NOT NULL DEFAULT 0,
  on_ms INTEGER NOT NULL
);
