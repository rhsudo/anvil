-- A message's short sender (goals/inbox-read-shows-only-threads-agents-can, group 1): "Setup session", "Group 1 session",
-- "Verifier", "Repository: anvil", fixed when it was written, and the goal its session works on ('' for none).
ALTER TABLE inbox_messages ADD COLUMN sender TEXT NOT NULL DEFAULT '';
ALTER TABLE inbox_messages ADD COLUMN goal_id TEXT NOT NULL DEFAULT '';
