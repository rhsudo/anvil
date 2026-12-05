-- Group sessions (goals/group-sessions PR 3): a group's session, the ref its worktree started from, and the agent's
-- finish_group notes. branch, worktree, patch_path and done_by (0016) are written from now on.
ALTER TABLE goal_groups ADD COLUMN session_id TEXT;
ALTER TABLE goal_groups ADD COLUMN base TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_groups ADD COLUMN notes TEXT NOT NULL DEFAULT '';
