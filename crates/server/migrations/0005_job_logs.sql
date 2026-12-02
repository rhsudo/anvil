-- G5c: Actions job logs, stored once a job has completed, zstd-compressed. Keyed by attempt: Forgejo reruns a job in
-- place with a new attempt, so an earlier failure's log stays. Kept until Settings › Job logs limits, if any.
CREATE TABLE job_logs (
  repo TEXT NOT NULL,
  job_id INTEGER NOT NULL,
  attempt INTEGER NOT NULL,
  fetched_at INTEGER NOT NULL,
  bytes INTEGER NOT NULL,
  data BLOB NOT NULL,
  PRIMARY KEY (repo, job_id, attempt)
);
