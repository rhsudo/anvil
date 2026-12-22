-- A work session with nothing left to do rests (state `awaiting`, its CLI stopped) until its pull request needs it
-- (ANVIL-365 group 8). `wake`: the lines still to type into it, one per line; empty when none waits.
ALTER TABLE terminals ADD COLUMN wake TEXT NOT NULL DEFAULT '';
