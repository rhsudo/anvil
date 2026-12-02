-- Each step's length in bytes, in order, so a stored log splits back into its steps (G5c: per-step logs).
-- '[]': not split (a job without steps, an earlier attempt, or a log stored before this column).
ALTER TABLE job_logs ADD COLUMN steps TEXT NOT NULL DEFAULT '[]';
