-- On the last group of a stacked pull request, owned by the goals server: what changed on it that the goal's session
-- hasn't been told ('' for nothing), what the session is reading now, and whether it was closed without a merge.
ALTER TABLE goal_groups ADD COLUMN look TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_groups ADD COLUMN looking TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_groups ADD COLUMN pr_closed INTEGER NOT NULL DEFAULT 0;
