-- The end-of-goal verifier is gone (2026-12-15: each group's review session checks its facts). A verifier session or
-- round still open at the upgrade ends here, so nothing resumes a session no tool serves. Their rows stay as history.
UPDATE terminals SET state = 'cancelled', ended_ms = COALESCE(ended_ms, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
WHERE purpose = 'verify' AND state IN ('running', 'paused', 'crashing');
UPDATE verify_rounds SET ended_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000, conclusion = 'stopped'
WHERE ended_ms IS NULL;
-- The merge gate now reads the head the goal's last group finished at. A verifier's fix pushed past it without moving
-- it, so the last group takes the head the goal's latest approved round read: the gate passes what it passed before.
UPDATE goal_groups SET finished_head = (
  SELECT v.head FROM verify_rounds v WHERE v.goal_id = goal_groups.goal_id AND v.conclusion = 'approved' AND v.head != ''
  ORDER BY v.n DESC LIMIT 1)
WHERE n = (SELECT MAX(g.n) FROM goal_groups g WHERE g.goal_id = goal_groups.goal_id AND g.state IN ('closed', 'done'))
  AND EXISTS (SELECT 1 FROM verify_rounds v WHERE v.goal_id = goal_groups.goal_id AND v.conclusion = 'approved'
    AND v.head != '');
