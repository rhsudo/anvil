-- The last group on its pull request: its final gate runs once it is closed, before the goal's next group starts.
ALTER TABLE goal_groups ADD COLUMN ends_pr INTEGER NOT NULL DEFAULT 0;
