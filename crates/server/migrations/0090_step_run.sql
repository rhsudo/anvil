-- The last run_tests a session made for a step with no verify command: its command, result and output.
-- An empty command: no run.
ALTER TABLE goal_steps ADD COLUMN run_command TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_steps ADD COLUMN run_passed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE goal_steps ADD COLUMN run_output TEXT NOT NULL DEFAULT '';
