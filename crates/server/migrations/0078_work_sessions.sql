-- A goal's setup session is its work session now (ANVIL-365 group 3): it sets the goal up in the goal's worktree and
-- then builds its groups. Stored setup sessions keep their history under the new name.
UPDATE terminals SET purpose = 'work' WHERE purpose = 'setup';
