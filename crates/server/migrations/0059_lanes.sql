-- Lanes and priorities are Anvil's own (goal "Lanes and priorities are Anvil's own"): a repository's lanes, named and
-- ordered, keyed by its main checkout (`path`, as itsaplan_links is). A repository linked to itsaplan maps a lane onto
-- one of its project's initiatives (`itsaplan_id`); a lane with none is Anvil's only. No lane is the Inbox, so no lane
-- is named that. Read and written only by the issues actor.
CREATE TABLE lanes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL,
    name TEXT NOT NULL,
    position INTEGER NOT NULL,
    itsaplan_id INTEGER,
    created_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX lanes_name ON lanes (path, name COLLATE NOCASE);
CREATE UNIQUE INDEX lanes_itsaplan ON lanes (path, itsaplan_id);

-- An issue's lane (NULL: the Inbox) and priority (urgent, high, medium, low, or empty for none), filed or not. A
-- cleared lane keeps its row. issue_lanes and itsaplan_issues' lane columns are copied here once, at the actor's start,
-- where an issue has no row yet; issue_lanes is no longer read.
CREATE TABLE issue_planning (
    issue_id TEXT PRIMARY KEY NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    lane_id INTEGER REFERENCES lanes(id) ON DELETE SET NULL,
    priority TEXT NOT NULL DEFAULT ''
);
