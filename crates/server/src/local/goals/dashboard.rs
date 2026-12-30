//! The Overview dashboard's goal rows (`Goals::dashboard`): raw rows from the goals actor's tables and the goal and
//! CI events it reads, each state parsed once here, for `local::stats` to count. Nothing here buckets or counts.

use std::collections::HashMap;

use serde_json::Value;
use sqlx::SqlitePool;

use super::{GoalsServer, goal};
use crate::actors::AppError;
use crate::otp::{Ctx, HandleCall, Reply};

/// A repository's main branch CI, as the base CI watcher last recorded it (`base_ci`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainCi {
    None,
    Pending,
    Passed,
    Failed,
}

impl MainCi {
    pub fn parse(s: &str) -> MainCi {
        match s {
            "pending" => MainCi::Pending,
            "passed" => MainCi::Passed,
            "failed" => MainCi::Failed,
            _ => MainCi::None,
        }
    }
}

/// A goal PR's last finished CI (`pr_event` ci or rerun).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrCi {
    None,
    Passed,
    Failed,
}

/// A goal being worked: set up, not ended or done.
#[derive(Clone, Debug)]
pub struct Running {
    pub goal_id: String,
    /// Empty for a lane's goal.
    pub issue_id: String,
    pub title: String,
    pub cwd: String,
    /// Its first group not yet closed (the last one once all are), of `groups`.
    pub group_n: u32,
    pub groups: u32,
    pub steps_done: u32,
    pub steps_total: u32,
    /// The group's session; empty before it starts.
    pub session_id: String,
    /// The goal's PR, once a group opened it.
    pub pr_url: String,
    pub pr_ci: PrCi,
}

/// A goal PR's opening and merge, by its repository and number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub cwd: String,
    pub number: i64,
    /// When its PR was opened, when recorded.
    pub opened_ms: Option<i64>,
    pub at_ms: i64,
}

/// A goal's pull request.
#[derive(Clone, Debug)]
pub struct GoalPr {
    pub goal_id: String,
    pub title: String,
    pub cwd: String,
    pub url: String,
    pub merged: bool,
    /// When the goal last had a group's pull request merged, when recorded.
    pub last_merge_ms: Option<i64>,
}

/// A recorded change to a goal.
#[derive(Clone, Debug)]
pub struct Event {
    pub at_ms: i64,
    /// "reader", the session's id, or the system's name.
    pub who: String,
    /// The action; a PR event's kind (merged, ci…).
    pub what: String,
    /// A change to the goal's PR (opened, its CI, merged or closed).
    pub pr: bool,
    pub goal_id: String,
    pub title: String,
    pub cwd: String,
}

#[derive(Clone, Debug, Default)]
pub struct Dashboard {
    pub running: Vec<Running>,
    /// Each goal with a PR: (repository, set up at, PR opened at).
    pub to_pr: Vec<(String, i64, i64)>,
    pub merged: Vec<Merged>,
    /// Every goal's pull requests, each once.
    pub prs: Vec<GoalPr>,
    /// Every goal and CI event since the asked time, as (at_ms, repository).
    pub events: Vec<(i64, String)>,
    /// The newest 20 goal events, newest first.
    pub recent: Vec<Event>,
    /// Each repository's main CI, by folder.
    pub main_ci: Vec<(String, MainCi)>,
}

const WHO: &str = "CASE e.actor WHEN 'reader' THEN 'reader' ELSE e.actor_ref END";

async fn dashboard(pool: &SqlitePool, since_ms: i64) -> Result<Dashboard, AppError> {
    type Row = (
        String,
        String,
        String,
        String,
        i64,
        i64,
        String,
        String,
        i64,
        i64,
    );
    // Each live goal's first group not closed (or its last), its counts and its PR.
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, COALESCE(g.issue_id, ''), g.title, g.cwd, gg.n, \
           (SELECT COUNT(*) FROM goal_groups a WHERE a.goal_id = g.id), COALESCE(gg.session_id, ''), \
           COALESCE((SELECT pr_url FROM goal_groups b WHERE b.goal_id = g.id AND b.pr_url != '' ORDER BY b.n DESC LIMIT 1), ''), \
           (SELECT COUNT(*) FROM goal_steps s WHERE s.goal_id = g.id AND s.group_n = gg.n AND s.replaced_ms IS NULL \
              AND s.done_ms IS NOT NULL), \
           (SELECT COUNT(*) FROM goal_steps s WHERE s.goal_id = g.id AND s.group_n = gg.n AND s.replaced_ms IS NULL) \
         FROM goals g JOIN goal_groups gg ON gg.goal_id = g.id AND gg.n = COALESCE( \
           (SELECT MIN(n) FROM goal_groups c WHERE c.goal_id = g.id AND c.state IN ('not_started', 'running')), \
           (SELECT MAX(n) FROM goal_groups c WHERE c.goal_id = g.id)) \
         WHERE g.progress = 'ready' ORDER BY g.created_ms",
    )
    .fetch_all(pool)
    .await?;
    // Each goal's last finished PR CI.
    let ci: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT subject_id, json_extract(to_json, '$.result') FROM events WHERE id IN (SELECT MAX(id) FROM events \
           WHERE subject = 'goal' AND action = 'pr_event' AND json_extract(to_json, '$.kind') IN ('ci', 'rerun') \
           GROUP BY subject_id)",
    )
    .fetch_all(pool)
    .await?;
    let ci: HashMap<String, PrCi> = ci
        .into_iter()
        .map(|(goal, result)| {
            let ci = match result.as_deref() {
                Some("passed") => PrCi::Passed,
                Some("failed") => PrCi::Failed,
                _ => PrCi::None,
            };
            (goal, ci)
        })
        .collect();
    let running = rows
        .into_iter()
        .map(
            |(goal_id, issue_id, title, cwd, n, groups, session_id, pr_url, done, total)| {
                let pr_ci = ci.get(&goal_id).copied().unwrap_or(PrCi::None);
                Running {
                    issue_id,
                    title,
                    cwd,
                    group_n: n as u32,
                    groups: groups as u32,
                    steps_done: done as u32,
                    steps_total: total as u32,
                    session_id,
                    pr_ci: if pr_url.is_empty() { PrCi::None } else { pr_ci },
                    pr_url,
                    goal_id,
                }
            },
        )
        .collect();
    // Each PR's opening (its `pr` change), by goal and number.
    let opened: Vec<(String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT g.id, g.cwd, g.created_ms, COALESCE(json_extract(e.to_json, '$.pr'), 0), MIN(e.at_ms) FROM goals g \
         JOIN events e ON e.subject = 'goal' AND e.subject_id = g.id AND e.action = 'pr' \
         GROUP BY g.id, json_extract(e.to_json, '$.pr')",
    )
    .fetch_all(pool)
    .await?;
    let opened_at: HashMap<(&str, i64), i64> = opened
        .iter()
        .map(|(g, _, _, pr, at)| ((g.as_str(), *pr), *at))
        .collect();
    let merges: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT g.id, g.cwd, COALESCE(json_extract(e.to_json, '$.pr'), 0), MIN(e.at_ms) FROM events e \
           JOIN goals g ON g.id = e.subject_id WHERE e.subject = 'goal' AND e.action = 'pr_event' \
           AND json_extract(e.to_json, '$.kind') = 'merged' GROUP BY g.id, json_extract(e.to_json, '$.pr')",
    )
    .fetch_all(pool)
    .await?;
    let merged = merges
        .into_iter()
        .map(|(goal, cwd, number, at_ms)| Merged {
            opened_ms: opened_at.get(&(goal.as_str(), number)).copied(),
            cwd,
            number,
            at_ms,
        })
        .collect();
    let prs: Vec<(String, String, String, String, bool, Option<i64>)> = sqlx::query_as(
        "SELECT g.id, g.title, g.cwd, gg.pr_url, MAX(gg.state = 'done' AND gg.done_by = 'merge'), \
           (SELECT MAX(e.at_ms) FROM events e WHERE e.subject = 'goal' AND e.subject_id = g.id AND e.action = 'group' \
              AND json_extract(e.to_json, '$.state') = 'done' AND json_extract(e.to_json, '$.by') IN ('merge', 'adopted')) \
         FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id WHERE gg.pr_url != '' GROUP BY g.id, gg.pr_url",
    )
    .fetch_all(pool)
    .await?;
    let prs = prs
        .into_iter()
        .map(|(goal_id, title, cwd, url, merged, last_merge_ms)| GoalPr {
            goal_id,
            title,
            cwd,
            url,
            merged,
            last_merge_ms,
        })
        .collect();
    // Setup to the goal's first PR.
    let mut first: HashMap<&str, (&str, i64, i64)> = HashMap::new();
    for (goal, cwd, created, _, at) in &opened {
        let e = first
            .entry(goal.as_str())
            .or_insert((cwd.as_str(), *created, *at));
        e.2 = e.2.min(*at);
    }
    let to_pr = first
        .into_values()
        .map(|(cwd, created, pr)| (cwd.to_owned(), created, pr))
        .collect();
    let mut events: Vec<(i64, String)> = sqlx::query_as(
        "SELECT e.at_ms, g.cwd FROM events e JOIN goals g ON g.id = e.subject_id \
         WHERE e.subject = 'goal' AND e.at_ms >= ?1 \
         UNION ALL SELECT at_ms, json_extract(to_json, '$.cwd') FROM events \
         WHERE subject = 'ci' AND at_ms >= ?1 AND json_extract(to_json, '$.cwd') IS NOT NULL",
    )
    .bind(since_ms)
    .fetch_all(pool)
    .await?;
    events.sort_by_key(|e| e.0);
    let recent = events_since(pool, i64::MIN, 20).await?;
    let main: Vec<(String, String)> = sqlx::query_as(
        "SELECT json_extract(to_json, '$.cwd'), COALESCE(json_extract(to_json, '$.state'), '') FROM events \
         WHERE id IN (SELECT MAX(id) FROM events WHERE subject = 'ci' AND action = 'base_ci' \
           GROUP BY json_extract(to_json, '$.cwd')) AND json_extract(to_json, '$.cwd') IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    let main_ci = main
        .into_iter()
        .map(|(cwd, state)| (cwd, MainCi::parse(&state)))
        .collect();
    Ok(Dashboard {
        running,
        to_pr,
        merged,
        prs,
        events,
        recent,
        main_ci,
    })
}

/// The goal events since `since_ms`, newest first; at most `limit` (-1: all).
async fn events_since(
    pool: &SqlitePool,
    since_ms: i64,
    limit: i64,
) -> Result<Vec<Event>, AppError> {
    let rows: Vec<(i64, String, String, String, String, String, String)> =
        sqlx::query_as(&format!(
            "SELECT e.at_ms, {WHO}, e.action, e.to_json, g.id, g.title, g.cwd FROM events e \
         JOIN goals g ON g.id = e.subject_id WHERE e.subject = 'goal' AND e.at_ms >= ? \
         ORDER BY e.at_ms DESC, e.id DESC LIMIT ?"
        ))
        .bind(since_ms)
        .bind(limit)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(at_ms, who, action, to, goal_id, title, cwd)| {
            let pr = matches!(action.as_str(), "pr" | "pr_event" | "pr_closed");
            let what = match action.as_str() {
                "pr_event" => serde_json::from_str::<Value>(&to)
                    .ok()
                    .and_then(|v| v["kind"].as_str().map(str::to_owned)),
                // A group's PR closed without a merge: "closed PR of …", never read as its opening (`pr`).
                "pr_closed" => Some("closed".to_owned()),
                _ => None,
            };
            Event {
                at_ms,
                who,
                what: what.unwrap_or(action),
                pr,
                goal_id,
                title,
                cwd,
            }
        })
        .collect())
}

impl HandleCall<goal::EventsSince> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::EventsSince(since): goal::EventsSince,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::EventsSince> {
        let pool = self.pool.clone();
        Reply::off(async move { events_since(&pool, since, -1).await })
    }
}

impl HandleCall<goal::Dashboard> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::Dashboard(since): goal::Dashboard,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::Dashboard> {
        let pool = self.pool.clone();
        Reply::off(async move { dashboard(&pool, since).await })
    }
}
