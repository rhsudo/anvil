-- The file a pi session saves its conversation in, as pi reported it: Resume opens it. Empty until pi reports one, and
-- for every other session. Owned by the Terminals actor.
ALTER TABLE terminals ADD COLUMN agent_session_file TEXT NOT NULL DEFAULT '';
