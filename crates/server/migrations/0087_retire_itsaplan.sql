-- The itsaplan integration and filing issues on Forgejo are gone (ANVIL-307): issues live in Anvil only. The sign-in,
-- the links, the mapping and the mirror go. Issues, lanes, priorities and history (which names each old itsaplan key
-- and Forgejo page) stay; issue_lanes was copied into issue_planning long ago.
DELETE FROM settings WHERE key IN ('itsaplan_url', 'itsaplan_key');
DROP TABLE itsaplan_mirror_refs;
DROP TABLE itsaplan_mirror;
DROP TABLE itsaplan_outbox;
DROP TABLE itsaplan_issues;
DROP TABLE itsaplan_links;
DROP TABLE issue_lanes;
-- How far the default branch was read for commits naming itsaplan keys.
DROP TABLE main_cursors;
DROP INDEX lanes_itsaplan;
ALTER TABLE lanes DROP COLUMN itsaplan_id;
-- A filed issue is a saved one: `forgejo_url` keeps its page.
UPDATE issues SET progress = 'saved' WHERE progress = 'filed';
