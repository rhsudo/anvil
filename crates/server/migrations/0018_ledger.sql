-- The issue ledger (goals/workflow-in-app, group 1): an issue lives on past `saved` with a type and a state, closes
-- only with evidence, and every change to an issue or a goal is kept in an append-only history.

-- `kind` already names the agent (claude | pi), so the issue's own kind is `type`.
ALTER TABLE issues ADD COLUMN type TEXT NOT NULL DEFAULT 'work'; -- bug | idea | correction | work
-- NULL while `progress` is drafted or approved (still a proposal); open from Save on.
ALTER TABLE issues ADD COLUMN state TEXT;                        -- open | in_progress | closed | parked
ALTER TABLE issues ADD COLUMN archived_ms INTEGER;               -- archived, never deleted
UPDATE issues SET state = 'open' WHERE progress IN ('saved', 'filed');

-- One row per change, written in the same transaction as the change; never updated or deleted. No foreign key, so
-- nothing cascades into it.
CREATE TABLE events (
  id INTEGER PRIMARY KEY,
  at_ms INTEGER NOT NULL,
  actor TEXT NOT NULL,            -- reader | session | system
  actor_ref TEXT NOT NULL,        -- the session id, or the system's name (forgejo); '' for the reader
  subject TEXT NOT NULL,          -- issue | goal
  subject_id TEXT NOT NULL,
  action TEXT NOT NULL,
  from_json TEXT NOT NULL,
  to_json TEXT NOT NULL
);
CREATE INDEX events_subject ON events (subject, subject_id, at_ms);

-- What an issue was closed with.
CREATE TABLE issue_evidence (
  issue_id TEXT NOT NULL,
  kind TEXT NOT NULL,             -- note | pr | verify
  ref TEXT NOT NULL,              -- the PR's url, or the step id; '' for a note
  text TEXT NOT NULL,
  at_ms INTEGER NOT NULL
);
CREATE INDEX issue_evidence_issue ON issue_evidence (issue_id);
