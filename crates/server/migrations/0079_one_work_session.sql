-- One work session plans and builds each group (ANVIL-365 group 4): when its plan was approved, so the steps may be
-- built. NULL: the group's plan waits.
ALTER TABLE goal_groups ADD COLUMN planned_ms INTEGER;

-- The goal's work session is the only one that builds a group (ANVIL-365 group 4): no repository session drives one.
ALTER TABLE goal_groups DROP COLUMN driver;

-- Who drives a session (ANVIL-365 group 4): `steered` by the reader or `unattended` (the queue's goal). Only a steered
-- work session gets the reader's research servers; a crash or a stall restart keeps it.
ALTER TABLE terminals ADD COLUMN driver TEXT NOT NULL DEFAULT 'unattended';

-- The plan and group purposes went (ANVIL-365 group 4): a stored plan or group session is a work session now. Its
-- title and inbox name find its goal through goal_groups.session_id or plan_session_id.
UPDATE terminals SET purpose = 'work' WHERE purpose IN ('plan', 'group');
