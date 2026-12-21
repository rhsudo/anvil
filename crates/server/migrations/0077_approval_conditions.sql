-- A group plan approved with explicit conditions: each condition is a goal step numbered after the planned steps,
-- with verify NULL (checked as evidence), that blocks finish_group until completed or recorded as a deviation.
ALTER TABLE goal_steps ADD COLUMN condition INTEGER NOT NULL DEFAULT 0;
