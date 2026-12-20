-- When Anvil last reopened a stalled session and typed continue, so a lost continue still counts the next miss once
-- the stall limit passes. Owned by the Terminals actor.
ALTER TABLE terminals ADD COLUMN stall_retry_ms INTEGER;
