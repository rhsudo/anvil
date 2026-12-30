//! The Overview dashboard's issue rows (`Issues::dashboard`): raw rows from the issues actor's own tables and its
//! issue events, for `local::stats` to count. Nothing here buckets or counts.

use std::collections::HashMap;

use anvil_core::local::issue::{Priority, State, Type};

use super::{Db, state_of};
use crate::actors::AppError;
use crate::proto::anvil::v1::Milestone;

/// An issue past its proposal, not archived.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    /// Anvil's key (PREFIX-N); empty when none.
    pub key: String,
    pub title: String,
    pub state: State,
    pub priority: Option<Priority>,
    /// Its lane's name; empty for none (the Inbox).
    pub lane: String,
    /// Its milestone's id; 0 for none.
    pub milestone: i64,
    /// Its repository's main checkout.
    pub repo: String,
    pub created_ms: i64,
    /// When it last moved to closed, while it is closed.
    pub closed_ms: Option<i64>,
    /// Its state changes `(at_ms, state)`, oldest first; an issue with no recorded change has one, its current state
    /// from its creation (rows older than the ledger).
    pub changes: Vec<(i64, State)>,
}

/// A recorded change to an issue.
#[derive(Clone, Debug)]
pub struct Event {
    pub at_ms: i64,
    /// "reader", the session's id, or the system's name.
    pub who: String,
    pub action: String,
    pub id: String,
    pub title: String,
    pub key: String,
    pub repo: String,
}

/// What a lane or project event changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Planned {
    Lane,
    Project,
}

/// A recorded change to a lane or a project.
#[derive(Clone, Debug)]
pub struct PlanEvent {
    pub at_ms: i64,
    /// "reader", the session's id, or the system's name.
    pub who: String,
    pub subject: Planned,
    pub action: String,
    /// The lane's or project's name.
    pub name: String,
    /// A lane's repository; empty for a project.
    pub repo: String,
}

/// A closed bug that a pull request's merge closed.
#[derive(Clone, Debug)]
pub struct MergedBug {
    pub id: String,
    pub title: String,
    pub repo: String,
    pub at_ms: i64,
    /// The url it closed with as evidence.
    pub closed_by: String,
    /// The pull requests linked to it, by url.
    pub links: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Dashboard {
    pub issues: Vec<Item>,
    /// Every milestone, in the reader's order.
    pub milestones: Vec<Milestone>,
    /// Every issue event since the asked time, as (at_ms, repository).
    pub events: Vec<(i64, String)>,
    /// The newest 20 issue events, newest first.
    pub recent: Vec<Event>,
    /// Every issue's repository by its id, proposals (no state yet) included: a waiting proposal's.
    pub repo_of: HashMap<String, String>,
    pub merged_bugs: Vec<MergedBug>,
    /// The pull requests bugs were traced to, by url.
    pub blamed: Vec<String>,
    /// When a cause was first recorded: the history's time, as another answer replaces the cause's own.
    pub first_cause_ms: Option<i64>,
}

/// id, key, title, state, priority, lane, milestone, repository, created.
type ItemRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    String,
    i64,
);

/// An issue's repository: `repo`, or its folder on rows from before `repo`.
const REPO: &str = "COALESCE(i.repo, i.cwd)";
const KEY: &str = "COALESCE(p.prefix || '-' || i.key_n, '')";
/// Who made a change, as the feed names them.
const WHO: &str = "CASE e.actor WHEN 'reader' THEN 'reader' ELSE e.actor_ref END";

impl Db {
    pub(super) async fn dashboard(&self, since_ms: i64) -> Result<Dashboard, AppError> {
        let rows: Vec<ItemRow> =
            sqlx::query_as(&format!(
                "SELECT i.id, {KEY}, i.title, i.state, COALESCE(pl.priority, ''), l.name, \
                 COALESCE(pl.milestone_id, 0), {REPO}, i.created_ms \
                 FROM issues i LEFT JOIN projects p ON p.id = i.project_id \
                 LEFT JOIN issue_planning pl ON pl.issue_id = i.id LEFT JOIN lanes l ON l.id = pl.lane_id \
                 WHERE i.state IS NOT NULL AND i.archived_ms IS NULL ORDER BY i.created_ms DESC"
            ))
            .fetch_all(&self.pool)
            .await?;
        let moves: Vec<(String, i64, String)> = sqlx::query_as(
            "SELECT subject_id, at_ms, to_json FROM events WHERE subject = 'issue' AND to_json LIKE '%\"state\"%' \
             ORDER BY at_ms, id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut closed: HashMap<String, i64> = HashMap::new();
        let mut changes: HashMap<String, Vec<(i64, State)>> = HashMap::new();
        for (id, at, to) in moves {
            let Some(state) = state_of(&to) else { continue };
            if state == State::Closed {
                closed.insert(id.clone(), at);
            }
            changes.entry(id).or_default().push((at, state));
        }
        let issues = rows
            .into_iter()
            .filter_map(
                |(id, key, title, state, priority, lane, milestone, repo, created_ms)| {
                    let state = State::parse(&state)?;
                    let closed_ms = (state == State::Closed)
                        .then(|| closed.get(&id).copied())
                        .flatten();
                    // No recorded change (older than the ledger): its current state since its creation.
                    let changes = changes
                        .remove(&id)
                        .unwrap_or_else(|| vec![(created_ms, state)]);
                    Some(Item {
                        changes,
                        key,
                        title,
                        state,
                        priority: Priority::parse(&priority),
                        lane: lane.unwrap_or_default(),
                        milestone,
                        repo,
                        created_ms,
                        closed_ms,
                        id,
                    })
                },
            )
            .collect();
        let events = sqlx::query_as(&format!(
            "SELECT e.at_ms, {REPO} FROM events e JOIN issues i ON i.id = e.subject_id \
             WHERE e.subject = 'issue' AND e.at_ms >= ? ORDER BY e.at_ms, e.id"
        ))
        .bind(since_ms)
        .fetch_all(&self.pool)
        .await?;
        let recent = self.events_since(i64::MIN, 20).await?;
        let repo_of = sqlx::query_as::<_, (String, String)>(&format!(
            "SELECT i.id, {REPO} FROM issues i WHERE i.archived_ms IS NULL"
        ))
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect();
        let mut links: HashMap<String, Vec<String>> = HashMap::new();
        for (id, url) in
            sqlx::query_as::<_, (String, String)>("SELECT issue_id, url FROM issue_links")
                .fetch_all(&self.pool)
                .await?
        {
            links.entry(id).or_default().push(url);
        }
        // SQLite takes `ref` from the row that has the MAX.
        let closed: Vec<(String, String, String, String, i64)> = sqlx::query_as(&format!(
            "SELECT i.id, i.title, {REPO}, v.ref, MAX(v.at_ms) FROM issues i \
             JOIN issue_evidence v ON v.issue_id = i.id AND v.kind = 'pr' \
             WHERE i.type = ? AND i.state = ? AND i.archived_ms IS NULL GROUP BY i.id"
        ))
        .bind(Type::Bug.as_str())
        .bind(State::Closed.as_str())
        .fetch_all(&self.pool)
        .await?;
        let merged_bugs = closed
            .into_iter()
            .map(|(id, title, repo, closed_by, at_ms)| MergedBug {
                links: links.remove(&id).unwrap_or_default(),
                id,
                title,
                repo,
                at_ms,
                closed_by,
            })
            .collect();
        let blamed = sqlx::query_scalar(
            "SELECT c.pr_url FROM issue_causes c JOIN issues i ON i.id = c.issue_id WHERE c.kind = 'pr' AND i.type = ?",
        )
        .bind(Type::Bug.as_str())
        .fetch_all(&self.pool)
        .await?;
        let first_cause_ms = sqlx::query_scalar(
            "SELECT MIN(at_ms) FROM events WHERE subject = 'issue' AND action = 'cause'",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(Dashboard {
            issues,
            milestones: self.milestones().await?,
            events,
            recent,
            repo_of,
            merged_bugs,
            blamed,
            first_cause_ms,
        })
    }

    /// The issue events since `since_ms`, newest first; at most `limit` (-1: all).
    pub(super) async fn events_since(
        &self,
        since_ms: i64,
        limit: i64,
    ) -> Result<Vec<Event>, AppError> {
        let rows: Vec<(i64, String, String, String, String, String, String)> =
            sqlx::query_as(&format!(
                "SELECT e.at_ms, {WHO}, e.action, i.id, i.title, {KEY}, {REPO} FROM events e \
             JOIN issues i ON i.id = e.subject_id LEFT JOIN projects p ON p.id = i.project_id \
             WHERE e.subject = 'issue' AND e.at_ms >= ? ORDER BY e.at_ms DESC, e.id DESC LIMIT ?"
            ))
            .bind(since_ms)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(at_ms, who, action, id, title, key, repo)| Event {
                at_ms,
                who,
                action,
                id,
                title,
                key,
                repo,
            })
            .collect())
    }

    /// The lane and project events since `since_ms`, newest first.
    pub(super) async fn plan_events_since(
        &self,
        since_ms: i64,
    ) -> Result<Vec<PlanEvent>, AppError> {
        let rows: Vec<(i64, String, String, String, String, String)> = sqlx::query_as(&format!(
            "SELECT e.at_ms, {WHO}, e.subject, e.action, COALESCE(l.name, p.name, ''), COALESCE(l.path, '') \
             FROM events e \
             LEFT JOIN lanes l ON e.subject = 'lane' AND CAST(l.id AS TEXT) = e.subject_id \
             LEFT JOIN projects p ON e.subject = 'project' AND CAST(p.id AS TEXT) = e.subject_id \
             WHERE e.subject IN ('lane', 'project') AND e.at_ms >= ? ORDER BY e.at_ms DESC, e.id DESC"
        ))
        .bind(since_ms)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(at_ms, who, subject, action, name, repo)| {
                let subject = match subject.as_str() {
                    "lane" => Planned::Lane,
                    "project" => Planned::Project,
                    _ => return None,
                };
                Some(PlanEvent {
                    at_ms,
                    who,
                    subject,
                    action,
                    name,
                    repo,
                })
            })
            .collect())
    }
}
