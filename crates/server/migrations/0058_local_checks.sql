-- Local checks (issue d91b8a40): a repository's own workflow files run through act, per commit and job.
-- Owned by the LocalChecks actor (local/checks.rs).
CREATE TABLE local_check_runs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  repo_path TEXT NOT NULL,          -- the repository's main checkout
  sha TEXT NOT NULL,                -- the head commit it ran on
  number INTEGER NOT NULL,          -- the Local PR's
  head TEXT NOT NULL,               -- branch names
  base TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL,              -- queued | running | finished | stopped | interrupted | no_jobs
  clone_dir TEXT NOT NULL DEFAULT '', -- the run's clone, removed when it ends
  started_ms INTEGER NOT NULL DEFAULT 0,
  ended_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX local_check_runs_head ON local_check_runs (repo_path, sha);

CREATE TABLE local_check_jobs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  run_id INTEGER NOT NULL REFERENCES local_check_runs (id) ON DELETE CASCADE,
  name TEXT NOT NULL,               -- act's "<workflow name>/<job name>"
  state TEXT NOT NULL,              -- waiting | running | success | failure | cancelled | skipped
  unsupported TEXT,                 -- the runs-on label act had no image for
  steps TEXT NOT NULL DEFAULT '[]', -- [{name, state, started_ms, ended_ms, log}], JSON
  started_ms INTEGER NOT NULL DEFAULT 0,
  ended_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX local_check_jobs_run ON local_check_jobs (run_id);
