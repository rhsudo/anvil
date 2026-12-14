-- A queued issue can run as a one-shot (one group, no interview, facts or verifier) instead of a goal.
ALTER TABLE work_queue ADD COLUMN one_shot INTEGER NOT NULL DEFAULT 0;
