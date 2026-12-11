-- The reader's reason for ticking a step whose verify command could not pass (a verify wrong for the platform):
-- empty when the verify passed or the step is manual. The PR says so instead of "verify passed".
ALTER TABLE goal_steps ADD COLUMN ticked_reason TEXT NOT NULL DEFAULT '';
