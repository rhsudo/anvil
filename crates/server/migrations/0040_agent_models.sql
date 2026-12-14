-- An agent's model (Settings › Agents): the one a session started with (`--model`), so a resume keeps it, and the
-- one a goal's sessions start with (its CLI is goals.kind). Empty: the CLI's own default.
ALTER TABLE terminals ADD COLUMN model TEXT NOT NULL DEFAULT '';
ALTER TABLE goals ADD COLUMN model TEXT NOT NULL DEFAULT '';
