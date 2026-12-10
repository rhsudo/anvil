-- A repository on Local linked to one itsaplan project (goal "itsaplan integration", group 1). The project is kept by
-- id and key, with its name as it was when linked; removing the repository removes its link.
CREATE TABLE itsaplan_links (
    path TEXT PRIMARY KEY NOT NULL,
    project_id INTEGER NOT NULL,
    project_key TEXT NOT NULL,
    project_name TEXT NOT NULL,
    linked_ms INTEGER NOT NULL
);
