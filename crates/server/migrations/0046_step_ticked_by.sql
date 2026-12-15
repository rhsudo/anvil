-- A step the point of contact ticked in the reader's place (goals/overnight-work): its session, and the corrected
-- command it ran first. Both empty for the reader's own tick.
ALTER TABLE goal_steps ADD COLUMN ticked_by TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_steps ADD COLUMN ticked_command TEXT NOT NULL DEFAULT '';
