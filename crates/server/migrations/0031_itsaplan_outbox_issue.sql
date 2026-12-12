-- A write that belongs to no goal (an Anvil issue closed: its itsaplan issue moves to done) names its issue instead;
-- such a write has goal_id ''.
ALTER TABLE itsaplan_outbox ADD COLUMN issue_id TEXT NOT NULL DEFAULT '';
