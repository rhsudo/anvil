-- A group's review session (.ai/review-session.md): started by finish_group at the group's head, read-only, its
-- findings and fact verdicts recorded once with record_review. Owned by the Goals actor.
CREATE TABLE review_sessions (
  session_id TEXT PRIMARY KEY,
  goal_id TEXT NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
  n INTEGER NOT NULL,             -- the group
  base TEXT NOT NULL,
  head TEXT NOT NULL,             -- the commit it reviews
  started_ms INTEGER NOT NULL,
  recorded_ms INTEGER,            -- NULL until record_review
  findings TEXT NOT NULL DEFAULT '', -- markdown, as the pi review's; '' when it found nothing
  facts TEXT NOT NULL DEFAULT '[]'   -- [{id, verdict, evidence}]
);
CREATE INDEX review_sessions_group ON review_sessions (goal_id, n);
