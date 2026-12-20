-- Stall tracking for a running session whose model call has gone silent: the first stale miss's log timestamp, the
-- retries attempted and whether Anvil gave up. Cleared when the session leaves running or a new non-awaiting entry
-- arrives. Owned by the Terminals actor.
ALTER TABLE terminals ADD COLUMN stall_since_ms INTEGER;
ALTER TABLE terminals ADD COLUMN stall_retries INTEGER NOT NULL DEFAULT 0;
ALTER TABLE terminals ADD COLUMN stall_gave_up INTEGER NOT NULL DEFAULT 0;
