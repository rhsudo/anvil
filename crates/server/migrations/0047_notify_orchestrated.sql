-- What Anvil's notifier last told each orchestrating session of its repository's queue (the issues queued or running,
-- a JSON array), so a restart doesn't say "Orchestrate is on" again when nothing changed. Owned by the notify actor.
CREATE TABLE notify_orchestrated (
  session_id TEXT PRIMARY KEY,
  issues TEXT NOT NULL
);
