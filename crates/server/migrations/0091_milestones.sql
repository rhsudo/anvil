-- Milestones are Anvil's own and no repository's: a stream of work, named and ordered, with a goal statement (markdown)
-- and the calendar day it is due (YYYY-MM-DD, the same day in every time zone; NULL for none). Read and written only by
-- the issues actor. An issue is in one at most, kept beside its lane; NULL is "No milestone", so none is named that.
CREATE TABLE milestones (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    position INTEGER NOT NULL,
    goal TEXT NOT NULL DEFAULT '',
    due TEXT,
    created_ms INTEGER NOT NULL
);
ALTER TABLE issue_planning ADD COLUMN milestone_id INTEGER REFERENCES milestones(id) ON DELETE SET NULL;
