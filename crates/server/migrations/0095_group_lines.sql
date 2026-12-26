-- The changed lines of the pull request a group is on, counted at its session's last commit. Owned by the goals server.
ALTER TABLE goal_groups ADD COLUMN lines INTEGER NOT NULL DEFAULT 0;
