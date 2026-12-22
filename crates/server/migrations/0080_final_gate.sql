-- The goal's work session writes its PR's description once the final gate passed (ANVIL-365 group 7): no session of its
-- own does. A stored one becomes a review session, which changes no files.
UPDATE terminals SET purpose = 'review' WHERE purpose = 'describe';
DROP TABLE describe_sessions;

-- No run filled the skippable tests any more, so none could be skipped (ANVIL-366).
ALTER TABLE goal_groups DROP COLUMN base_fails;
ALTER TABLE goal_groups DROP COLUMN skips;
