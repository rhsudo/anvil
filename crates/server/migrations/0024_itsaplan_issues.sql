-- An Anvil issue's itsaplan issue: the one it was filed as, or the one it was made from (Set up goal). One each way.
CREATE TABLE itsaplan_issues (
    issue_id TEXT PRIMARY KEY NOT NULL,
    itsaplan_id INTEGER NOT NULL UNIQUE,
    itsaplan_key TEXT NOT NULL
);
