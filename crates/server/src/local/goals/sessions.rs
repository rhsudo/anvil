//! What the goals say of each terminal session: the terminals' list shows it beside what its own rows hold.

use std::collections::HashMap;

use serde_json::json;
use sqlx::SqlitePool;

use super::{Goals, GoalsServer, goal, step_run};
use crate::local::terminals::Purpose;
use crate::otp::{Ctx, HandleCall, Reply};
use crate::proto::anvil::v1::GoalStep;

/// One session's goal; each text is empty, and `group` 0, when it has none.
#[derive(Clone, Debug, Default, PartialEq, sqlx::FromRow)]
pub struct OfSession {
    /// What it is for: "Work: …", "Review: … · group 1", "Plan council: …".
    pub title: String,
    pub goal: String,
    /// The goal's folder: a goal's session works in a worktree of it.
    pub cwd: String,
    /// The running group it builds.
    #[sqlx(rename = "n")]
    pub group: i64,
    /// Nothing is left for it to do: its plan is approved, or its group finished with every step done.
    pub can_close: bool,
    /// Its goal is ready and not over, so it can come back though it ended.
    pub goes_on: bool,
    /// The steps of its latest group, and that group's: what runs for it now, and its worktree.
    #[sqlx(skip)]
    pub steps: Vec<GoalStep>,
    #[sqlx(skip)]
    pub finishing: String,
    #[sqlx(skip)]
    pub verifying: String,
    #[sqlx(skip)]
    pub worktree: String,
}

/// A group session's step: session, goal, id, text, verify, done, output, its group's finishing, worktree and
/// verifying, then its last run.
type StepRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    String,
    String,
    String,
    String,
    String,
    bool,
    String,
);

/// The sessions asked about, as the queries below read them.
const ASKED: &str = "WITH terminals (id, purpose) AS \
     (SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]') FROM json_each(?))";

async fn of_sessions(
    pool: &SqlitePool,
    sessions: &[(String, Purpose)],
) -> Result<HashMap<String, OfSession>, sqlx::Error> {
    let asked: Vec<_> = sessions
        .iter()
        .map(|(id, p)| json!([id, p.as_str()]))
        .collect();
    let asked = json!(asked).to_string();
    let rows = sqlx::query(&format!(
        "{ASKED} SELECT id, \
         COALESCE(CASE purpose \
           WHEN 'work' THEN COALESCE((SELECT 'Work: ' || COALESCE(NULLIF(g.title, ''), i.title) \
                 FROM goals g LEFT JOIN issues i ON i.id = g.issue_id WHERE g.session_id = terminals.id LIMIT 1), \
                 (SELECT 'Work: ' || g.title FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                 WHERE gg.session_id = terminals.id OR gg.plan_session_id = terminals.id LIMIT 1)) \
                 WHEN 'review' THEN (SELECT 'Review: ' || g.title || ' · group ' || rs.n \
                 FROM review_sessions rs JOIN goals g ON g.id = rs.goal_id WHERE rs.session_id = terminals.id LIMIT 1) \
                 WHEN 'council' THEN (SELECT 'Plan council: ' || COALESCE(NULLIF(g.title, ''), i.title) \
                 FROM goal_stages s JOIN goals g ON g.id = s.goal_id LEFT JOIN issues i ON i.id = g.issue_id \
                 WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = terminals.id LIMIT 1) \
             END, '') AS title, \
         COALESCE((SELECT rs.goal_id FROM review_sessions rs WHERE rs.session_id = terminals.id LIMIT 1), \
               (SELECT gg.goal_id FROM goal_groups gg WHERE gg.session_id = terminals.id \
                ORDER BY gg.state = 'running' DESC, gg.n DESC LIMIT 1), \
               (SELECT gg.goal_id FROM goal_groups gg WHERE gg.plan_session_id = terminals.id LIMIT 1), \
               (SELECT g.id FROM goals g WHERE g.session_id = terminals.id AND terminals.purpose = 'work' LIMIT 1), \
               CASE purpose WHEN 'council' THEN (SELECT s.goal_id FROM goal_stages s \
                WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = terminals.id LIMIT 1) END, \
               '') AS goal, \
         COALESCE((SELECT g.cwd FROM goals g WHERE g.session_id = terminals.id), \
               (SELECT g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                WHERE gg.session_id = terminals.id LIMIT 1), \
               (SELECT g.cwd FROM review_sessions rs JOIN goals g ON g.id = rs.goal_id \
                WHERE rs.session_id = terminals.id LIMIT 1), \
               (SELECT g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                WHERE gg.plan_session_id = terminals.id LIMIT 1), \
               CASE purpose WHEN 'council' THEN (SELECT g.cwd FROM goal_stages s JOIN goals g ON g.id = s.goal_id \
                WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = terminals.id LIMIT 1) END, '') AS cwd, \
         CASE purpose WHEN 'work' THEN COALESCE((SELECT gg.n FROM goal_groups gg \
               WHERE gg.session_id = terminals.id AND gg.state = 'running' LIMIT 1), 0) ELSE 0 END AS n, \
         COALESCE(purpose = 'work' AND EXISTS (\
                 SELECT 1 FROM goals g JOIN goal_stages s ON s.goal_id = g.id \
                 WHERE g.session_id = terminals.id AND g.progress = 'setup' AND s.stage = 'plan' \
                 AND s.n = (SELECT MAX(n) FROM goal_stages WHERE goal_id = g.id AND stage = 'plan') \
                 AND json_extract(s.json, '$.decision') IN ('approved', 'approved_with_feedback')) \
               OR purpose = 'work' AND EXISTS (\
                 SELECT 1 FROM goal_groups gg WHERE gg.session_id = terminals.id AND gg.state = 'running' \
                 AND gg.finished_head != '' AND gg.finishing = '' \
                 AND EXISTS (SELECT 1 FROM goal_steps st WHERE st.goal_id = gg.goal_id AND st.group_n = gg.n \
                   AND st.replaced_ms IS NULL) \
                 AND NOT EXISTS (SELECT 1 FROM goal_steps st WHERE st.goal_id = gg.goal_id \
                   AND st.group_n = gg.n AND st.done_ms IS NULL AND st.replaced_ms IS NULL)), 0) AS can_close, \
         EXISTS (SELECT 1 FROM goals g WHERE g.session_id = terminals.id AND g.progress = 'ready') AS goes_on \
         FROM terminals"
    ))
    .bind(&asked)
    .fetch_all(pool)
    .await?;
    // Its latest group's only, since one session runs every group of a goal.
    let steps: Vec<StepRow> = sqlx::query_as(&format!(
        "{ASKED} SELECT gg.session_id, gg.goal_id, st.id, st.text, st.verify, st.done_ms, st.output, gg.finishing, \
                 COALESCE(gg.worktree, ''), gg.verifying, st.run_command, st.run_passed, st.run_output \
                 FROM goal_groups gg JOIN goal_steps st ON st.goal_id = gg.goal_id AND st.group_n = gg.n \
                 AND st.replaced_ms IS NULL \
                 WHERE gg.session_id IS NOT NULL AND (gg.state = 'running' OR NOT EXISTS (\
                   SELECT 1 FROM terminals t WHERE t.id = gg.session_id AND t.purpose = 'repo')) \
                 AND gg.n = (SELECT MAX(g2.n) FROM goal_groups g2 \
                   WHERE g2.goal_id = gg.goal_id AND g2.session_id = gg.session_id) \
                 ORDER BY CAST(substr(st.id, instr(st.id, '.') + 1) AS INTEGER)"
    ))
    .bind(&asked)
    .fetch_all(pool)
    .await?;
    let mut out: HashMap<String, OfSession> = HashMap::new();
    for row in rows {
        let id = sqlx::Row::try_get(&row, "id")?;
        out.insert(id, sqlx::FromRow::from_row(&row)?);
    }
    for (
        id,
        goal,
        step,
        text,
        verify,
        done,
        output,
        finishing,
        worktree,
        verifying,
        run,
        passed,
        said,
    ) in steps
    {
        let Some(s) = out.get_mut(&id) else {
            continue;
        };
        if s.steps.is_empty() {
            (s.goal, s.finishing, s.worktree, s.verifying) = (goal, finishing, worktree, verifying);
        }
        s.steps.push(GoalStep {
            id: step,
            text,
            manual: verify.is_none(),
            verify: verify.unwrap_or_default(),
            done_ms: done.unwrap_or_default(),
            output,
            run: step_run(&run, passed, &said).into(),
            ..Default::default()
        });
    }
    Ok(out)
}

impl HandleCall<goal::OfSessions> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::OfSessions(sessions): goal::OfSessions,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::OfSessions> {
        let pool = self.pool.clone();
        Reply::off(async move {
            of_sessions(&pool, &sessions)
                .await
                .inspect_err(|e| eprintln!("anvil: reading the sessions' goals failed: {e}"))
                .ok()
        })
    }
}

impl Goals {
    /// What the goals say of each of these sessions; `None` while they can't (the server is down, or the read failed).
    /// It waits for a busy goals server, so never from a handler of a server that one calls.
    pub async fn of_sessions(
        &self,
        sessions: Vec<(String, Purpose)>,
    ) -> Option<HashMap<String, OfSession>> {
        self.server.send(goal::OfSessions(sessions)).await.ok()?
    }
}
