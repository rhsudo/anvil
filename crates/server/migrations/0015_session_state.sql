-- Supervised sessions (goals/group-sessions): a purpose session's state. NULL for an ordinary session.
ALTER TABLE terminals ADD state TEXT; -- running | paused | crashing | cancelled | closed

-- New issue sessions from before: open ones are supervised from now on, ended ones are done.
UPDATE terminals SET state = CASE WHEN ended_ms IS NULL THEN 'running' ELSE 'closed' END WHERE purpose != '';
