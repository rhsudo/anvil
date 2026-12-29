-- What a group's open step waits on outside its goal (the wait_for tool): Anvil's watcher wakes its session when it is
-- over. Owned by the goals server. Both given: both must hold. Neither: the step waits on nothing.
ALTER TABLE goal_steps ADD COLUMN waits_pr INTEGER;                   -- this pull request, to merge
ALTER TABLE goal_steps ADD COLUMN waits_ref TEXT NOT NULL DEFAULT ''; -- CI, to pass at this branch or full commit sha
-- The branch's head whose CI had failed already when the wait began: only a later head's failure ends the wait.
ALTER TABLE goal_steps ADD COLUMN waits_red TEXT NOT NULL DEFAULT '';
-- A step that is done or replaced, by whatever way, waits on nothing.
CREATE TRIGGER goal_steps_wait_ends AFTER UPDATE OF done_ms, replaced_ms ON goal_steps
WHEN new.done_ms IS NOT NULL OR new.replaced_ms IS NOT NULL BEGIN
  UPDATE goal_steps SET waits_pr = NULL, waits_ref = '', waits_red = '' WHERE rowid = new.rowid;
END;
