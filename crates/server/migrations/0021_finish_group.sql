-- finish_group runs the touched tests and one local review before Close (goals/before-close-a-group-finishes-through-an).
-- finished_head: the commit finish_group passed on ('' until then); Close needs HEAD to still be it.
-- finishing: what finish_group runs now (tests | base | review; '' when nothing), for the session page.
-- base_fails: the red test commands that also failed on the group's base, JSON [command]: the reader may skip these.
-- skips: the reader's skips, JSON [{command, reason}].
ALTER TABLE goal_groups ADD COLUMN finished_head TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_groups ADD COLUMN finishing TEXT NOT NULL DEFAULT '';
ALTER TABLE goal_groups ADD COLUMN base_fails TEXT NOT NULL DEFAULT '[]';
ALTER TABLE goal_groups ADD COLUMN skips TEXT NOT NULL DEFAULT '[]';
