-- Closing a thread (goals/inbox-read-shows-only-threads-agents-can, group 2): when the reader closed it (NULL while it is
-- open; a message written in it reopens it), and the goal of the session that started it ('' for none), whose done
-- closes it.
ALTER TABLE inbox_threads ADD COLUMN closed_ms INTEGER;
ALTER TABLE inbox_threads ADD COLUMN goal_id TEXT NOT NULL DEFAULT '';
