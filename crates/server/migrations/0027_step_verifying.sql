-- The step whose verify complete_step is running now, '' when none: the goal page and the session's panel say
-- "Checking…" there, and the reader can't tick it meanwhile. Cleared when the verify ends and when Anvil starts.
ALTER TABLE goal_groups ADD COLUMN verifying TEXT NOT NULL DEFAULT '';
