-- How many pull requests the goal opens: per_group | whole_goal, chosen with its plan's approval. Every goal set up
-- before the choice opens one for the whole goal. Owned by the goals server.
ALTER TABLE goals ADD COLUMN prs TEXT NOT NULL DEFAULT 'whole_goal';
