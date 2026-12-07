-- Session tools and PR links (goals/workflow-in-app, groups 2 and 3). An issue an agent records knows the goal and
-- group its session worked on; a correction keeps the wording it replaces. An issue's pull requests are kept here,
-- never in the PR's text: when the last one merges, the issue closes with it as evidence.
ALTER TABLE issues ADD COLUMN goal_id TEXT;      -- the goal of the session that recorded it
ALTER TABLE issues ADD COLUMN group_n INTEGER;   -- and its group, from a group session
ALTER TABLE issues ADD COLUMN replaces TEXT NOT NULL DEFAULT ''; -- a correction's old wording ("Was: …")
CREATE TABLE issue_links (
  issue_id TEXT NOT NULL, repo TEXT NOT NULL, number INTEGER NOT NULL, url TEXT NOT NULL, added_ms INTEGER NOT NULL,
  PRIMARY KEY (issue_id, repo, number)
);
