-- Who sets the goal up: work_session (its own) | repository (a session of its repository, with no work session until a
-- group starts). Owned by the goals server.
ALTER TABLE goals ADD COLUMN setup_by TEXT NOT NULL DEFAULT 'work_session';
