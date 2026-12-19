//! The Overview dashboard's issue rows (`Issues::dashboard`): raw rows from the issues actor's own tables and its
//! issue events, for `local::stats` to count. Nothing here buckets or counts.

use std::collections::HashMap;

use anvil_core::local::issue::{Priority, State};

use super::{Db, state_of};
use crate::actors::AppError;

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

#[derive(Clone, Debug, Default)]
pub struct Dashboard {
    pub issues: Vec<Item>,
    /// Every issue event since the asked time, as (at_ms, repository).
    pub events: Vec<(i64, String)>,
    /// The newest 20 issue events, newest first.
    pub recent: Vec<Event>,
    /// Every issue's repository by its id, proposals (no state yet) included: a waiting proposal's.
    pub repo_of: HashMap<String, String>,
}

/// id, key, title, state, priority, lane, repository, created.
type ItemRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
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
                "SELECT i.id, {KEY}, i.title, i.state, COALESCE(pl.priority, ''), l.name, {REPO}, i.created_ms \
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
                |(id, key, title, state, priority, lane, repo, created_ms)| {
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
        let recent: Vec<(i64, String, String, String, String, String, String)> =
            sqlx::query_as(&format!(
                "SELECT e.at_ms, {WHO}, e.action, i.id, i.title, {KEY}, {REPO} FROM events e \
                 JOIN issues i ON i.id = e.subject_id LEFT JOIN projects p ON p.id = i.project_id \
                 WHERE e.subject = 'issue' ORDER BY e.at_ms DESC, e.id DESC LIMIT 20"
            ))
            .fetch_all(&self.pool)
            .await?;
        let recent = recent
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
            .collect();
        let repo_of = sqlx::query_as::<_, (String, String)>(&format!(
            "SELECT i.id, {REPO} FROM issues i WHERE i.archived_ms IS NULL"
        ))
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect();
        Ok(Dashboard {
            issues,
            events,
            recent,
            repo_of,
        })
    }
}
