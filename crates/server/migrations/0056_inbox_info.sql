-- A message that asks the reader nothing: it never makes its thread wait. Owned by the inbox actor.
ALTER TABLE inbox_messages ADD COLUMN info INTEGER NOT NULL DEFAULT 0;
