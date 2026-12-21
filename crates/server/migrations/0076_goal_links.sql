-- A goal's PR linked to the goal's issue: the goal's done closes the issue, not the PR's merge (an earlier group's
-- merge would close it, and end the goal, with groups still to do).
ALTER TABLE issue_links ADD COLUMN by_goal INTEGER NOT NULL DEFAULT 0;

UPDATE issue_links SET by_goal = 1 WHERE EXISTS (
  SELECT 1 FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id
  WHERE g.issue_id = issue_links.issue_id AND gg.pr_url = issue_links.url
);
