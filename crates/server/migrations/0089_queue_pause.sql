-- The queue's Stop pauses its running item's sessions as Pair and Quiet mode do, and Start reopens them (ANVIL-318).
-- `reopen`: Anvil paused it, and reopens it once nothing holds it; one the reader paused never has it. `queue_held`: the
-- queue's Stop holds it (Pair and Quiet mode's hold is the mode itself). `was_working`: it was mid-turn, so it is told
-- to continue. Owned by the terminals server.
ALTER TABLE terminals RENAME COLUMN quiet_paused TO reopen;
ALTER TABLE terminals ADD COLUMN queue_held INTEGER NOT NULL DEFAULT 0;
ALTER TABLE terminals ADD COLUMN was_working INTEGER NOT NULL DEFAULT 0;
-- The running item's next group was due while its queue was stopped or AI was off: the queue starts it. Owned by the
-- goals server.
ALTER TABLE work_queue ADD COLUMN held INTEGER NOT NULL DEFAULT 0;
