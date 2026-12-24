-- When a review or plan council that waited its turn on its model got its CLI: its time limit counts from here. Null for
-- one that never waited. Owned by the Terminals actor.
ALTER TABLE terminals ADD COLUMN turn_ms INTEGER;
