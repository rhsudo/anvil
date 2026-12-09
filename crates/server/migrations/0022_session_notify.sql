-- Whether Anvil types a line into the session when its group's CI, AI review or PR changes (goal "One session per
-- repository", group 4). On by default; only repository sessions are typed into.
ALTER TABLE terminals ADD COLUMN notify INTEGER NOT NULL DEFAULT 1;
