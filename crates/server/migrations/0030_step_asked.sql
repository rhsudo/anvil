-- A group session's ask on a manual step: what the reader should check and how, and when. The step is then an inbox
-- card until it is ticked.
ALTER TABLE goal_steps ADD COLUMN asked_ms INTEGER;
ALTER TABLE goal_steps ADD COLUMN ask TEXT NOT NULL DEFAULT '';
