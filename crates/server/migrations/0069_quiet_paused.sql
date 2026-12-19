-- Quiet mode (AI off): the agent sessions going quiet paused or stopped, so Assistant mode relaunches only those. A
-- session the reader paused never has it. Owned by the terminals server.
ALTER TABLE terminals ADD COLUMN quiet_paused INTEGER NOT NULL DEFAULT 0;
