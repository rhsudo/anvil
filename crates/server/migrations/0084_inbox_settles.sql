-- What settles a notice Anvil posted, so its thread closes then (`Settles` in local/inbox.rs). '' for a thread that is
-- no notice, and for the notices posted before this. Owned by the inbox actor.
ALTER TABLE inbox_threads ADD COLUMN settles TEXT NOT NULL DEFAULT '';
-- What the condition is about (an issue or lane, a pool agent, a branch); a goal's is in goal_id.
ALTER TABLE inbox_threads ADD COLUMN settles_on TEXT NOT NULL DEFAULT '';
