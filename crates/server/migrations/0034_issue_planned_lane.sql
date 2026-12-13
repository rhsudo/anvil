-- An issue's lane (its itsaplan initiative: id and title, 0 and empty when none) and priority (urgent, high, medium, low
-- or empty), set before it is filed: filing on itsaplan uses them. Once filed, itsaplan_issues holds them.
CREATE TABLE issue_lanes (
    issue_id TEXT PRIMARY KEY NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    lane_id INTEGER NOT NULL DEFAULT 0,
    lane TEXT NOT NULL DEFAULT '',
    priority TEXT NOT NULL DEFAULT ''
);
