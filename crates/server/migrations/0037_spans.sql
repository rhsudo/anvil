-- Start and end times of each piece of a goal's work, for its stats and for evals (issue 65c23407): a group's run, each
-- step's verify, each finish round with its push, CI wait and review. Kept locally, never sent anywhere.
CREATE TABLE spans (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,                -- group | verify | finish | push | ci | review
    goal_id TEXT NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
    group_n INTEGER NOT NULL,
    ref TEXT NOT NULL DEFAULT '',      -- the step's id (verify), the head (ci, review)
    started_ms INTEGER NOT NULL,
    ended_ms INTEGER,                  -- NULL while it lasts
    outcome TEXT NOT NULL DEFAULT ''   -- passed | failed | closed | cancelled | green | red | …
);
CREATE INDEX spans_goal ON spans (goal_id, started_ms);
