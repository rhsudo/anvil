-- One work session sets a goal up, builds every group and answers its pull request (ANVIL-365). A goal set up or being
-- built the old way, with a session per stage, can't go on: it ends here as End goal does, and its worktree and branch
-- stay. A goal whose groups are all over only waits for its pull request, which works as before: it is left alone.
CREATE TEMP TABLE old_goals AS
SELECT g.id, g.issue_id, g.lane_id, g.cwd, g.session_id, g.progress,
  COALESCE(NULLIF(g.title, ''), (SELECT i.title FROM issues i WHERE i.id = g.issue_id), g.slug) AS title,
  'Anvil''s goal workflow changed: one session now sets a goal up and builds it. This goal began the old way.' AS reason,
  CAST(strftime('%s', 'now') AS INTEGER) * 1000 AS now
FROM goals g
WHERE g.progress IN ('setup', 'facts_accepted')
  OR (g.progress = 'ready' AND (
    NOT EXISTS (SELECT 1 FROM goal_groups gg WHERE gg.goal_id = g.id)
    OR EXISTS (SELECT 1 FROM goal_groups gg WHERE gg.goal_id = g.id AND gg.state NOT IN ('closed', 'done', 'carried'))));

-- One note for each in its repository's inbox, naming what it leaves (read before its groups are carried).
INSERT INTO inbox_threads (id, repo, subject, created_ms, updated_ms)
SELECT 'ended-0082-' || id, cwd, 'Goal ended by the update: ' || title, now, now FROM old_goals;
INSERT INTO inbox_messages (id, thread_id, at_ms, author, author_session, author_name, body, questions_json, answers_json, held)
SELECT 'note-0082-' || o.id, 'ended-0082-' || o.id, o.now, 'reader', '', '',
  o.reason || COALESCE((
    SELECT char(10) || char(10) || 'Its work is kept: branch `' || gg.branch || '`, worktree `' || gg.worktree || '`.'
    FROM goal_groups gg WHERE gg.goal_id = o.id AND gg.worktree != '' ORDER BY gg.n DESC LIMIT 1), '')
    || char(10) || char(10) || 'To go on, open the goal and choose Continue as new goal.',
  '[]', '{}', 0
FROM old_goals o;
INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json)
SELECT o.now, 'system', 'anvil', 'thread', t.id, 'start', 'null', json_object('repo', t.repo, 'subject', t.subject)
FROM old_goals o JOIN inbox_threads t ON t.id = 'ended-0082-' || o.id;
INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json)
SELECT o.now, 'system', 'anvil', 'thread', m.thread_id, 'message', 'null',
  json_object('message', m.id, 'author', '', 'body', m.body, 'questions', json('[]'), 'held', json('false'), 'info', json('false'))
FROM old_goals o JOIN inbox_messages m ON m.id = 'note-0082-' || o.id;

-- Its sessions, by purpose: a repository session that drove a goal runs on. A stored description session (a review
-- session since 0080) serves no goal any more. The helper stops the CLI of a row that ended.
UPDATE terminals SET state = 'cancelled', wake = '',
  ended_ms = COALESCE(ended_ms, CAST(strftime('%s', 'now') AS INTEGER) * 1000)
WHERE purpose IN ('work', 'review', 'council') AND state IN ('running', 'paused', 'awaiting', 'crashing') AND (
  id IN (SELECT session_id FROM old_goals)
  OR id IN (SELECT gg.session_id FROM goal_groups gg JOIN old_goals o ON o.id = gg.goal_id WHERE gg.session_id IS NOT NULL)
  OR id IN (SELECT gg.plan_session_id FROM goal_groups gg JOIN old_goals o ON o.id = gg.goal_id)
  OR id IN (SELECT r.session_id FROM review_sessions r JOIN old_goals o ON o.id = r.goal_id)
  OR id IN (SELECT json_extract(s.json, '$.council') FROM goal_stages s JOIN old_goals o ON o.id = s.goal_id
    WHERE s.stage = 'council')
  OR (purpose = 'review' AND id NOT IN (SELECT session_id FROM review_sessions)));

-- Its place in the work queue. A queued one-shot has no goal yet: it stays.
CREATE TEMP TABLE old_items AS
SELECT q.rowid AS item, q.issue_id, q.lane_id, o.now FROM work_queue q JOIN old_goals o
  ON q.goal_id = o.id OR (q.state = 'queued' AND q.one_shot = 0 AND (q.issue_id = o.issue_id OR q.lane_id = o.lane_id))
WHERE q.state != 'done' GROUP BY q.rowid;
INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json)
SELECT now, 'system', 'anvil', CASE WHEN issue_id IS NULL THEN 'lane' ELSE 'issue' END,
  COALESCE(issue_id, CAST(lane_id AS TEXT)), 'work_done', 'null', json_object('why', 'ended') FROM old_items;
UPDATE work_queue SET state = 'done' WHERE rowid IN (SELECT item FROM old_items);

-- An issue its setup moved to in progress is open again.
CREATE TEMP TABLE old_issues AS
SELECT i.id, o.id AS goal, o.now FROM issues i JOIN old_goals o ON o.issue_id = i.id
WHERE o.progress != 'ready' AND i.state = 'in_progress' AND EXISTS (
  SELECT 1 FROM events e WHERE e.subject = 'issue' AND e.subject_id = i.id AND e.action = 'state'
  AND json_extract(e.to_json, '$.state') = 'in_progress' AND json_extract(e.to_json, '$.goal') = o.id);
UPDATE issues SET state = 'open', updated_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000
WHERE id IN (SELECT id FROM old_issues);
INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json)
SELECT now, 'system', 'anvil', 'issue', id, 'state', json_object('state', 'in_progress'),
  json_object('state', 'open', 'goal', goal) FROM old_issues;

UPDATE goal_groups SET state = 'carried', finishing = '', verifying = ''
WHERE state != 'done' AND goal_id IN (SELECT id FROM old_goals);
INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json)
SELECT now, 'system', 'anvil', 'goal', id, 'progress', json_object('progress', progress),
  json_object('progress', 'ended', 'reason', reason) FROM old_goals;
UPDATE goals SET progress = 'ended', updated_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000,
  ended_reason = (SELECT reason FROM old_goals o WHERE o.id = goals.id)
WHERE id IN (SELECT id FROM old_goals);

DROP TABLE old_issues;
DROP TABLE old_items;
DROP TABLE old_goals;
