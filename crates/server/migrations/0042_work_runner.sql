-- The work queue's runner (goal "A work queue…", group 3): which agent (its index in Settings › Agents) runs an item,
-- and whose turn is next, kept across restarts. The goals server owns both.
ALTER TABLE work_queue ADD COLUMN agent INTEGER;
CREATE TABLE work_turn (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  next INTEGER NOT NULL
);
