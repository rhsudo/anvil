-- How far Anvil has read the default branch of each repository linked to an itsaplan project (`owner/name` on
-- Forgejo): the newest commit seen. A commit after it whose title names issue keys closes those issues.
CREATE TABLE main_cursors (
    repo TEXT PRIMARY KEY NOT NULL,
    sha TEXT NOT NULL
);
