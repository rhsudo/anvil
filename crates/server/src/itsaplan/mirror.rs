//! A goal run on an itsaplan issue shows its progress there by itself (`docs/decisions.md`, itsaplan, "The mirror"):
//! the plan as a doc, a subtask per group with its steps as a checklist, each step ticked. Each write is queued in the
//! same transaction as the change it mirrors (`enqueue`) and sent later by the outbox, in order per goal; a failed
//! write waits and is tried again, so itsaplan being down never stops a goal. The outbox also notices teammates'
//! changes to the goal's issue, and only reports them.

use anvil_core::local::issue::Priority;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool};

use super::host::{Client, Failure};
use super::{Itsaplan, MAX_SCOPES};
use crate::actors::AppError;
use crate::local::issues::Issues;
use crate::local::ledger::Actor;
use crate::otp::{CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1::GoalItsaplan;
use crate::{casts, requests};

/// The goals whose issue is watched for teammates' changes: those running (ready), not in setup, ended or done.
const WATCHED: &str = "SELECT m.goal_id FROM itsaplan_mirror m JOIN goals g ON g.id = m.goal_id \
     WHERE g.progress = 'ready'";

/// The itsaplan issues of open Anvil issues, whose lane and priority follow itsaplan: id, lane, priority and marker.
const LANES: &str = "SELECT ii.itsaplan_id, ii.lane_id, ii.lane, ii.priority, ii.rev FROM itsaplan_issues ii \
     JOIN issues i ON i.id = ii.issue_id WHERE i.state IN ('open', 'in_progress') AND i.archived_ms IS NULL";

/// The longest a failed write waits before it is tried again.
const MAX_WAIT_MS: i64 = 10 * 60 * 1000;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// Queues a write mirroring a change to `goal`, in the change's own transaction; nothing when the goal's issue isn't
/// an itsaplan one.
pub async fn enqueue(
    tx: &mut SqliteConnection,
    goal: &str,
    kind: &str,
    payload: Value,
) -> Result<(), AppError> {
    let link: Option<(i64, String)> = sqlx::query_as(
        "SELECT ii.itsaplan_id, ii.itsaplan_key FROM goals g \
         JOIN itsaplan_issues ii ON ii.issue_id = g.issue_id WHERE g.id = ?",
    )
    .bind(goal)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, key)) = link else {
        return Ok(());
    };
    sqlx::query(
        "INSERT OR IGNORE INTO itsaplan_mirror (goal_id, itsaplan_id, itsaplan_key) VALUES (?, ?, ?)",
    )
    .bind(goal)
    .bind(id)
    .bind(&key)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO itsaplan_outbox (goal_id, kind, payload, created_ms) VALUES (?, ?, ?, ?)",
    )
    .bind(goal)
    .bind(kind)
    .bind(payload.to_string())
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Queues the move of `issue`'s itsaplan issue to a completed column, in the close's own transaction; nothing when
/// the issue isn't an itsaplan one. It belongs to no goal, so it needs no mirror.
pub async fn enqueue_issue(tx: &mut SqliteConnection, issue: &str) -> Result<(), AppError> {
    let id: Option<i64> =
        sqlx::query_scalar("SELECT itsaplan_id FROM itsaplan_issues WHERE issue_id = ?")
            .bind(issue)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(id) = id else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO itsaplan_outbox (goal_id, issue_id, kind, payload, created_ms) VALUES ('', ?, 'issue_done', ?, ?)",
    )
    .bind(issue)
    .bind(json!({ "id": id }).to_string())
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// An itsaplan issue and its project's first completed column, if the project has one.
pub(super) async fn completed_column(
    c: &Client,
    id: i64,
) -> Result<(super::host::Issue, Option<super::host::Column>), Failure> {
    let issue = c.issue(id).await?;
    let project = c
        .projects()
        .await?
        .into_iter()
        .find(|p| p.id == issue.project_id);
    let columns = match project {
        Some(p) => c.project(&p.r#ref).await?.columns,
        None => vec![],
    };
    let done = columns.into_iter().find(|c| c.state_type == "completed");
    Ok((issue, done))
}

/// Anvil moved `id` itself: its goal's watch looks at it afresh instead of reporting a teammate's change.
pub(super) async fn forget_seen(pool: &SqlitePool, id: i64) -> Result<(), AppError> {
    sqlx::query("UPDATE itsaplan_mirror SET rev = NULL, seen = NULL WHERE itsaplan_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// What a group's branch starts with: the goal issue's Anvil key, then its itsaplan key after a `/` (itsaplan links a
/// branch to a key at its start or right after a `/`), then a dash; either alone and a dash; or nothing.
pub fn branch_prefix(key: &str, itsaplan_key: &str) -> String {
    match (key, itsaplan_key) {
        ("", "") => String::new(),
        (key, "") => format!("{key}-"),
        ("", it) => format!("{it}-"),
        (key, it) => format!("{key}/{it}-"),
    }
}

/// A goal's mirror as its page shows it; none when the goal mirrors nothing.
pub async fn state(pool: &SqlitePool, goal: &str) -> Result<Option<GoalItsaplan>, AppError> {
    let row: Option<Mirror> = sqlx::query_as(&format!(
        "SELECT {MIRROR} FROM itsaplan_mirror WHERE goal_id = ?"
    ))
    .bind(goal)
    .fetch_optional(pool)
    .await?;
    let Some(m) = row else {
        return Ok(None);
    };
    let (waiting, error): (i32, Option<String>) = sqlx::query_as(
        "SELECT COUNT(*), (SELECT error FROM itsaplan_outbox WHERE goal_id = ?1 AND sent_ms IS NULL \
         ORDER BY id LIMIT 1) FROM itsaplan_outbox WHERE goal_id = ?1 AND sent_ms IS NULL",
    )
    .bind(goal)
    .fetch_one(pool)
    .await?;
    Ok(Some(GoalItsaplan {
        issue_id: m.itsaplan_id,
        key: m.itsaplan_key,
        doc_id: m.doc_id.unwrap_or_default(),
        project_ref: m.project_ref.unwrap_or_default(),
        waiting,
        error: error.unwrap_or_default(),
        conflict: m.conflict,
        changed: serde_json::from_str(&m.changed).unwrap_or_default(),
        ..Default::default()
    }))
}

/// Why a write wasn't made: itsaplan's answer, or Anvil's own refusal (both tried again later, the goal's other
/// writes waiting); or Anvil's database, which stops the pass.
enum Failed {
    Host(Failure),
    Refused(String),
    Db(AppError),
}

impl From<Failure> for Failed {
    fn from(f: Failure) -> Self {
        Self::Host(f)
    }
}

impl From<AppError> for Failed {
    fn from(e: AppError) -> Self {
        match e {
            AppError::Invalid(m) | AppError::Precondition(m) | AppError::Host(m, _) => {
                Self::Refused(m)
            }
            e @ AppError::Db(_) => Self::Db(e),
        }
    }
}

impl From<sqlx::Error> for Failed {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e.into())
    }
}

/// A mirror row's columns, as `Mirror` reads them.
const MIRROR: &str = "goal_id, itsaplan_id, itsaplan_key, project_ref, doc_id, doc_version, doc_base, conflict, \
     rev, seen, changed";

#[derive(sqlx::FromRow)]
struct Mirror {
    goal_id: String,
    itsaplan_id: i64,
    itsaplan_key: String,
    project_ref: Option<String>,
    doc_id: Option<i64>,
    doc_version: Option<i64>,
    doc_base: Option<String>,
    conflict: bool,
    rev: Option<String>,
    seen: Option<String>,
    changed: String,
}

/// The first column of the first state type that has one.
fn first_of(columns: &[super::host::Column], types: &[&str]) -> Option<i64> {
    types
        .iter()
        .find_map(|t| columns.iter().find(|c| c.state_type == *t))
        .map(|c| c.id)
}

/// The first column of the first state type that has one, else the project's first column.
fn column_of(columns: &[super::host::Column], types: &[&str]) -> Option<i64> {
    first_of(columns, types).or(columns.first().map(|c| c.id))
}

impl Itsaplan {
    async fn mirror(&self, goal: &str) -> Result<Mirror, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {MIRROR} FROM itsaplan_mirror WHERE goal_id = ?"
        ))
        .bind(goal)
        .fetch_one(&self.pool)
        .await?)
    }

    async fn id_of(&self, goal: &str, name: &str) -> Result<Option<i64>, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT itsaplan_id FROM itsaplan_mirror_refs WHERE goal_id = ? AND ref = ?",
        )
        .bind(goal)
        .bind(name)
        .fetch_optional(&self.pool)
        .await?)
    }

    async fn keep_id(&self, goal: &str, name: &str, id: i64) -> Result<(), AppError> {
        sqlx::query(
            "INSERT OR REPLACE INTO itsaplan_mirror_refs (goal_id, ref, itsaplan_id) VALUES (?, ?, ?)",
        )
        .bind(goal)
        .bind(name)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The project the goal's issue is in, by its ref (itsaplan's routes want it); asked once, then kept.
    async fn project_ref(&self, c: &Client, m: &Mirror) -> Result<String, Failed> {
        if let Some(r) = &m.project_ref {
            return Ok(r.clone());
        }
        let issue = c.issue(m.itsaplan_id).await?;
        let r = c
            .projects()
            .await?
            .into_iter()
            .find(|p| p.id == issue.project_id)
            .map(|p| p.r#ref)
            .ok_or_else(|| {
                AppError::Precondition(format!(
                    "The project of itsaplan issue {} isn't one of yours.",
                    m.itsaplan_id
                ))
            })?;
        sqlx::query("UPDATE itsaplan_mirror SET project_ref = ? WHERE goal_id = ?")
            .bind(&r)
            .bind(&m.goal_id)
            .execute(&self.pool)
            .await?;
        Ok(r)
    }

    /// The doc's text: the facts and plan as published, then the goal's corrections, each with what it replaces.
    async fn doc_text(&self, goal: &str, base: &str) -> Result<String, AppError> {
        let corrections: Vec<(String, String)> = sqlx::query_as(
            "SELECT replaces, text FROM goal_corrections WHERE goal_id = ?1 \
             UNION ALL SELECT replaces, body FROM issues \
             WHERE goal_id = ?1 AND type = 'correction' AND archived_ms IS NULL",
        )
        .bind(goal)
        .fetch_all(&self.pool)
        .await?;
        if corrections.is_empty() {
            return Ok(base.to_owned());
        }
        let mut text = format!("{base}\n\n## Corrections\n\n");
        for (replaces, now) in corrections {
            text += &format!("- {now}");
            if !replaces.is_empty() {
                text += &format!(" (was: {replaces})");
            }
            text += "\n";
        }
        Ok(text)
    }

    /// One queued write made: a line for its Anvil issue's history, if it has one. A write whose earlier write never
    /// happened (a tick before its checklist) is dropped.
    async fn send(
        &self,
        c: &Client,
        goal: &str,
        kind: &str,
        p: &Value,
    ) -> Result<Option<(i64, Value)>, Failed> {
        if kind == "issue_done" {
            // Reopened since its close: the move is no longer wanted.
            let state: Option<Option<String>> = sqlx::query_scalar(
                "SELECT i.state FROM itsaplan_issues ii JOIN issues i ON i.id = ii.issue_id \
                 WHERE ii.itsaplan_id = ?",
            )
            .bind(p["id"].as_i64())
            .fetch_optional(&self.pool)
            .await?;
            if state.flatten().is_some_and(|s| s != "closed") {
                return Ok(None);
            }
            let (issue, done) = completed_column(c, p["id"].as_i64().unwrap_or_default()).await?;
            let Some(col) = done else {
                return Err(Failed::Refused(format!(
                    "{}'s project has no completed column.",
                    issue.identifier
                )));
            };
            c.move_issue(issue.id, col.id).await?;
            forget_seen(&self.pool, issue.id).await?;
            let write = super::Write::Move {
                issue: issue.id,
                key: issue.identifier.clone(),
                column_id: col.id,
                column: col.name.clone(),
            };
            let made = format!("Moved {} to {}.", issue.identifier, col.name);
            return Ok(Some((
                issue.id,
                json!({ "write": write, "key": issue.identifier, "made": made }),
            )));
        }
        let m = self.mirror(goal).await?;
        match kind {
            "doc" => {
                let r = self.project_ref(c, &m).await?;
                let doc = match m.doc_id {
                    Some(d) => d,
                    None => {
                        let base = p["base"].as_str().unwrap_or_default();
                        let text = self.doc_text(goal, base).await?;
                        let title = p["title"].as_str().unwrap_or("Goal");
                        let made = c.create_document(&r, title, &text).await?;
                        sqlx::query(
                            "UPDATE itsaplan_mirror SET doc_id = ?, doc_version = ?, doc_base = ? WHERE goal_id = ?",
                        )
                        .bind(made.id)
                        .bind(made.version)
                        .bind(base)
                        .bind(goal)
                        .execute(&self.pool)
                        .await?;
                        made.id
                    }
                };
                c.link_document(&r, doc, m.itsaplan_id).await?;
            }
            "doc_update" => {
                let (Some(doc), Some(version), Some(base)) = (m.doc_id, m.doc_version, &m.doc_base)
                else {
                    // Not published yet: the doc, when it is, has the correction already.
                    return Ok(None);
                };
                if m.conflict {
                    return Ok(None);
                }
                let r = self.project_ref(c, &m).await?;
                let text = self.doc_text(goal, base).await?;
                match c.update_document(&r, doc, version, &text).await {
                    Ok(v) => {
                        sqlx::query("UPDATE itsaplan_mirror SET doc_version = ? WHERE goal_id = ?")
                            .bind(v.version)
                            .bind(goal)
                            .execute(&self.pool)
                            .await?;
                    }
                    // A teammate edited it since: their edit stays, and the goal page says so.
                    Err(f) if f.kind == anvil_core::host_access::HostFailure::Other(409) => {
                        sqlx::query("UPDATE itsaplan_mirror SET conflict = 1 WHERE goal_id = ?")
                            .bind(goal)
                            .execute(&self.pool)
                            .await?;
                    }
                    Err(f) => return Err(f.into()),
                }
            }
            "move_started" | "goal_done" => {
                let to = if kind == "goal_done" {
                    "completed"
                } else {
                    "started"
                };
                let r = self.project_ref(c, &m).await?;
                let columns = c.project(&r).await?.columns;
                if let Some(col) = first_of(&columns, &[to]) {
                    c.move_issue(m.itsaplan_id, col).await?;
                    // Anvil's own move: looked at afresh, not reported as a teammate's.
                    sqlx::query(
                        "UPDATE itsaplan_mirror SET rev = NULL, seen = NULL WHERE goal_id = ?",
                    )
                    .bind(goal)
                    .execute(&self.pool)
                    .await?;
                }
            }
            "subtask" => {
                let name = format!("group:{}", p["n"]);
                if self.id_of(goal, &name).await?.is_none() {
                    let r = self.project_ref(c, &m).await?;
                    let columns = c.project(&r).await?.columns;
                    let column =
                        column_of(&columns, &["backlog", "unstarted"]).ok_or_else(|| {
                            AppError::Precondition(format!("itsaplan project {r} has no columns."))
                        })?;
                    let made = c
                        .create_subtask(
                            &r,
                            m.itsaplan_id,
                            p["title"].as_str().unwrap_or_default(),
                            p["summary"].as_str().unwrap_or_default(),
                            column,
                        )
                        .await?;
                    self.keep_id(goal, &name, made.id).await?;
                }
            }
            "subtask_done" | "subtask_canceled" => {
                let Some(issue) = self.id_of(goal, &format!("group:{}", p["n"])).await? else {
                    return Ok(None);
                };
                let types: &[&str] = if kind == "subtask_canceled" {
                    &["canceled", "completed"]
                } else {
                    &["completed"]
                };
                let r = self.project_ref(c, &m).await?;
                let columns = c.project(&r).await?.columns;
                if let Some(col) = first_of(&columns, types) {
                    c.move_issue(issue, col).await?;
                }
            }
            "checklist" => {
                let Some(issue) = self.id_of(goal, &format!("group:{}", p["n"])).await? else {
                    return Ok(None);
                };
                let name = format!("checklist:{}", p["n"]);
                let list = match self.id_of(goal, &name).await? {
                    Some(l) => l,
                    None => {
                        let l = c.create_checklist(issue, "Steps").await?;
                        self.keep_id(goal, &name, l).await?;
                        l
                    }
                };
                let steps: Vec<(String, String)> = p["steps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|s| {
                        let id = s["id"].as_str().unwrap_or_default().to_owned();
                        let text = format!("{id} {}", s["text"].as_str().unwrap_or_default());
                        (id, text)
                    })
                    .collect();
                if steps.is_empty()
                    || self
                        .id_of(goal, &format!("step:{}", steps[0].0))
                        .await?
                        .is_some()
                {
                    return Ok(None);
                }
                let texts: Vec<String> = steps.iter().map(|(_, t)| t.clone()).collect();
                let items = c.add_items(list, &texts).await?;
                for ((id, _), item) in steps.iter().zip(items) {
                    self.keep_id(goal, &format!("step:{id}"), item).await?;
                }
            }
            "tick" => {
                let step = p["step"].as_str().unwrap_or_default();
                if let Some(item) = self.id_of(goal, &format!("step:{step}")).await? {
                    c.tick(item).await?;
                }
            }
            other => eprintln!("anvil: an itsaplan write of an unknown kind ({other}) was dropped"),
        }
        Ok(None)
    }

    /// Sends each goal's waiting writes in order, stopping at a goal's first failure, then looks for teammates'
    /// changes: the number of writes made, and the lines for their Anvil issues' histories (itsaplan id, line). A
    /// write that belongs to no goal is in order with its issue's. A write waiting out its retry is sent only when
    /// `now` (a check).
    pub async fn mirror_pass(
        &self,
        now: bool,
    ) -> Result<(usize, Vec<(i64, Value)>, Vec<Follow>), AppError> {
        let waiting: Vec<(i64, String, String, String, i64, i64)> = sqlx::query_as(
            "SELECT id, CASE goal_id WHEN '' THEN 'issue:' || issue_id ELSE goal_id END AS k, kind, payload, \
             attempts, next_ms FROM itsaplan_outbox WHERE sent_ms IS NULL ORDER BY k, id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mirrored: Vec<String> = sqlx::query_scalar(WATCHED).fetch_all(&self.pool).await?;
        let lanes: Vec<(i64, i64, String, String, Option<String>)> =
            sqlx::query_as(LANES).fetch_all(&self.pool).await?;
        if waiting.is_empty() && mirrored.is_empty() && lanes.is_empty() {
            return Ok((0, vec![], vec![]));
        }
        // Signed out: the writes wait, and the goal page counts them.
        let Ok(c) = self.client().await else {
            return Ok((0, vec![], vec![]));
        };
        let (at, mut sent, mut notes) = (now_ms(), 0, vec![]);
        let mut stopped: Option<String> = None;
        for (id, goal, kind, payload, attempts, next_ms) in waiting {
            if stopped.as_deref() == Some(goal.as_str()) {
                continue;
            }
            if next_ms > at && !now {
                stopped = Some(goal);
                continue;
            }
            let p: Value = serde_json::from_str(&payload).unwrap_or_default();
            match self.send(&c, &goal, &kind, &p).await {
                Ok(note) => {
                    notes.extend(note);
                    sqlx::query(
                        "UPDATE itsaplan_outbox SET sent_ms = ?, error = NULL WHERE id = ?",
                    )
                    .bind(now_ms())
                    .bind(id)
                    .execute(&self.pool)
                    .await?;
                    sent += 1;
                }
                Err(Failed::Db(e)) => return Err(e),
                Err(Failed::Host(f)) => {
                    self.wait_again(id, attempts, at, &f.message, f.retry_after)
                        .await?;
                    stopped = Some(goal);
                }
                Err(Failed::Refused(m)) => {
                    self.wait_again(id, attempts, at, &m, None).await?;
                    stopped = Some(goal);
                }
            }
        }
        self.watch_mirrored(&c).await?;
        let follows = self.watch_lanes(&c, &lanes).await?;
        Ok((sent, notes, follows))
    }

    /// A write that failed waits: as long as itsaplan asked (`Retry-After`), else 5 s doubling to 10 min; its reason is
    /// what the goal page shows.
    async fn wait_again(
        &self,
        id: i64,
        attempts: i64,
        at: i64,
        why: &str,
        retry_after: Option<u64>,
    ) -> Result<(), AppError> {
        let wait = retry_after
            .map(|s| s as i64 * 1000)
            .unwrap_or_else(|| (5_000_i64 << attempts.min(7)).min(MAX_WAIT_MS));
        sqlx::query(
            "UPDATE itsaplan_outbox SET attempts = attempts + 1, next_ms = ?, error = ? WHERE id = ?",
        )
        .bind(at + wait)
        .bind(why)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The open Anvil issues' itsaplan issues whose marker moved since Anvil last read them: their lane and priority
    /// as itsaplan has them now, for the Anvil issue to follow, with a line for its history when either changed.
    async fn watch_lanes(
        &self,
        c: &Client,
        lanes: &[(i64, i64, String, String, Option<String>)],
    ) -> Result<Vec<Follow>, AppError> {
        let mut follows = vec![];
        for chunk in lanes.chunks(MAX_SCOPES) {
            let scopes: Vec<String> = chunk.iter().map(|l| format!("issue:{}", l.0)).collect();
            let Ok(revs) = c.revs(&scopes).await else {
                continue;
            };
            for ((id, lane_id, lane, priority, seen), scope) in chunk.iter().zip(&scopes) {
                let rev = revs.get(scope).cloned();
                if rev.is_none() || rev == *seen {
                    continue;
                }
                let Ok(issue) = c.issue(*id).await else {
                    continue;
                };
                let now = issue.lane();
                sqlx::query(
                    "UPDATE itsaplan_issues SET lane_id = ?, lane = ?, priority = ?, rev = ? WHERE itsaplan_id = ?",
                )
                .bind(now.id)
                .bind(&now.title)
                .bind(&now.priority)
                .bind(&rev)
                .bind(id)
                .execute(&self.pool)
                .await?;
                // A first read (no marker kept yet) is where the lane stands, not a change made on itsaplan.
                let mut line = None;
                if seen.is_some() && (now.id, &now.priority) != (*lane_id, priority) {
                    let said = |t: &str| {
                        if t.is_empty() {
                            "none".to_owned()
                        } else {
                            t.to_owned()
                        }
                    };
                    let made = format!(
                        "{} is in lane {} with priority {} (was {}, {})",
                        issue.identifier,
                        said(&now.title),
                        said(&now.priority),
                        said(lane),
                        said(priority)
                    );
                    line =
                        Some(json!({ "made": made, "lane": now.title, "priority": now.priority }));
                }
                follows.push(Follow {
                    itsaplan_id: *id,
                    initiative: (now.id > 0).then(|| (now.id, now.title.clone())),
                    priority: Priority::parse(&now.priority),
                    line,
                });
            }
        }
        Ok(follows)
    }

    /// Teammates' changes to the mirrored goals' issues: their title, description and column, compared with what
    /// Anvil saw last. Reported on the goal page only; nothing in the goal changes.
    async fn watch_mirrored(&self, c: &Client) -> Result<(), AppError> {
        let mirrors: Vec<Mirror> = sqlx::query_as(&format!(
            "SELECT {MIRROR} FROM itsaplan_mirror WHERE goal_id IN ({WATCHED})"
        ))
        .fetch_all(&self.pool)
        .await?;
        for chunk in mirrors.chunks(MAX_SCOPES) {
            let scopes: Vec<String> = chunk
                .iter()
                .map(|m| format!("issue:{}", m.itsaplan_id))
                .collect();
            let Ok(revs) = c.revs(&scopes).await else {
                continue;
            };
            for (m, scope) in chunk.iter().zip(&scopes) {
                let rev = revs.get(scope).cloned();
                if rev.is_none() || rev == m.rev {
                    continue;
                }
                let Ok(issue) = c.issue(m.itsaplan_id).await else {
                    continue;
                };
                let now = json!({ "title": issue.title, "description": issue.description, "column": issue.column_id });
                let mut lines = vec![];
                if let Some(before) = m
                    .seen
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                {
                    if before["title"] != now["title"] {
                        lines.push(format!("Title changed to \"{}\"", issue.title));
                    }
                    if before["description"] != now["description"] {
                        lines.push("Description edited".to_owned());
                    }
                    if before["column"] != now["column"] {
                        let column = match &m.project_ref {
                            Some(r) => c.project(r).await.ok().and_then(|p| {
                                p.columns.into_iter().find(|col| col.id == issue.column_id)
                            }),
                            None => None,
                        };
                        lines.push(match column {
                            Some(col)
                                if ["completed", "canceled"].contains(&col.state_type.as_str()) =>
                            {
                                format!("Closed ({})", col.name)
                            }
                            Some(col) => format!("Moved to {}", col.name),
                            None => "Moved to another column".to_owned(),
                        });
                    }
                }
                sqlx::query(
                    "UPDATE itsaplan_mirror SET rev = ?, seen = ?, \
                     changed = (SELECT json_group_array(value) FROM \
                       (SELECT value FROM json_each(changed) UNION ALL SELECT value FROM json_each(?))) \
                     WHERE goal_id = ?",
                )
                .bind(rev)
                .bind(now.to_string())
                .bind(serde_json::to_string(&lines).unwrap_or_else(|_| "[]".into()))
                .bind(&m.goal_id)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(())
    }
}

/// An itsaplan issue's lane and priority as itsaplan has them now, read after its marker moved: its Anvil issue
/// follows them (`Issues::follow_itsaplan_lane`), with `line` in its history when it isn't Anvil's first read.
pub struct Follow {
    pub itsaplan_id: i64,
    pub initiative: Option<(i64, String)>,
    pub priority: Option<Priority>,
    pub line: Option<Value>,
}

/// The worker that sends the outbox: every `every`, and at once on `check`.
#[derive(Clone)]
pub struct Outbox {
    server: Handle<OutboxServer>,
}

impl Default for Outbox {
    fn default() -> Self {
        Self {
            server: Handle::new(),
        }
    }
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Anvil's itsaplan outbox is unavailable: {e}"))
}

impl Outbox {
    pub fn child_spec(&self, itsaplan: Itsaplan, issues: Issues, every: Duration) -> ChildSpec {
        ChildSpec::worker("itsaplan_outbox", &self.server, (itsaplan, issues, every))
    }

    /// Sends now, as the timer would, without waiting out a failed write's retry: the writes made.
    pub async fn check(&self) -> Result<usize, AppError> {
        self.server.send(outbox::Check).await.map_err(down)?
    }
}

pub mod outbox {
    use super::*;

    pub struct Check;

    requests!(OutboxServer, Call {
        Check => Result<usize, AppError>, timeout = INFINITY;
    });
    casts!(OutboxServer, Cast {});
}

pub enum Info {
    Send,
}

/// How often the timer reads linked repositories' default branches.
const READ_MAIN_EVERY: Duration = Duration::from_secs(60);

/// The longest a pass waits for that read before it sends its writes.
const READ_MAIN_WAIT: Duration = Duration::from_secs(5);

pub struct OutboxServer {
    itsaplan: Itsaplan,
    issues: Issues,
    every: Duration,
    read_main_at: Option<Instant>,
}

impl OutboxServer {
    /// One pass, each write it made noted in its Anvil issue's history.
    async fn pass(&mut self, now: bool) -> Result<usize, AppError> {
        // Main closes issues first, so their moves go in this pass. At most once a minute on the timer.
        if now
            || self
                .read_main_at
                .is_none_or(|t| t.elapsed() >= READ_MAIN_EVERY)
        {
            self.read_main_at = Some(Instant::now());
            // A Forgejo that never answers doesn't hold up the writes: the read goes on alone, off the issues loop.
            match tokio::time::timeout(READ_MAIN_WAIT, self.issues.read_main()).await {
                Ok(Err(e)) => eprintln!("anvil: reading main for closed issues failed: {e:?}"),
                Err(_) => {
                    eprintln!("anvil: reading main for closed issues is slow; sending without it")
                }
                Ok(Ok(())) => {}
            }
        }
        let (sent, notes, follows) = self.itsaplan.mirror_pass(now).await?;
        for f in follows {
            // Its marker is kept: the lane is read again only after the next change on itsaplan.
            if let Err(e) = self.issues.follow_itsaplan_lane(f).await {
                eprintln!("anvil: following an itsaplan issue's lane failed: {e:?}");
            }
        }
        for (id, to) in notes {
            // The write stands either way; only its line in the Anvil issue's history is missing.
            if let Err(e) = self
                .issues
                .note_itsaplan(Actor::System("itsaplan"), id, to)
                .await
            {
                eprintln!("anvil: noting an itsaplan write in its issue's history failed: {e:?}");
            }
        }
        Ok(sent)
    }
}

impl GenServer for OutboxServer {
    type Args = (Itsaplan, Issues, Duration);
    type Call = outbox::Call;
    type Cast = outbox::Cast;
    type Info = Info;

    async fn init((itsaplan, issues, every): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        me.send_after(every, Info::Send);
        Ok(Self {
            itsaplan,
            issues,
            every,
            read_main_at: None,
        })
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Send => {
                if let Err(e) = self.pass(false).await {
                    eprintln!("anvil: sending writes to itsaplan failed: {e:?}");
                }
                me.send_after(self.every, Info::Send);
            }
        }
        Flow::Continue
    }
}

impl HandleCall<outbox::Check> for OutboxServer {
    async fn handle_call(&mut self, _: outbox::Check, _: &Ctx<Self>) -> Reply<Self, outbox::Check> {
        Reply::now(self.pass(true).await)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn branch_prefix_puts_the_itsaplan_key_after_a_slash() {
        use super::branch_prefix;
        assert_eq!(branch_prefix("ANVIL-12", "ANV-99"), "ANVIL-12/ANV-99-");
        assert_eq!(branch_prefix("ANVIL-12", ""), "ANVIL-12-");
        assert_eq!(branch_prefix("", "ANV-99"), "ANV-99-");
        assert_eq!(branch_prefix("", ""), "");
    }

    use super::*;

    fn col(id: i64, state_type: &str) -> super::super::host::Column {
        super::super::host::Column {
            id,
            name: String::new(),
            state_type: state_type.into(),
        }
    }

    #[test]
    fn a_canceled_subtask_falls_back_to_completed() {
        let with = [
            col(10, "backlog"),
            col(12, "completed"),
            col(13, "canceled"),
        ];
        let without = [col(10, "backlog"), col(12, "completed")];
        assert_eq!(first_of(&with, &["canceled", "completed"]), Some(13));
        assert_eq!(first_of(&without, &["canceled", "completed"]), Some(12));
        assert_eq!(first_of(&[col(10, "backlog")], &["completed"]), None);
    }
}
