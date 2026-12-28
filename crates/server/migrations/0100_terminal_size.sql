-- A session's size, set by the view used last, so a restarted Anvil still knows it. NULL until a view sets it.
-- Written by the Terminals server only.
ALTER TABLE terminals ADD COLUMN cols INTEGER;
ALTER TABLE terminals ADD COLUMN rows INTEGER;
