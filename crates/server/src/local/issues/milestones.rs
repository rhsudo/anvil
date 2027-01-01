//! Milestones are Anvil's own and no repository's: named, ordered, each with a goal and an optional due day, in
//! `milestones`; an issue's is in `issue_planning`. Read and written only by the issues actor.

use chrono::{Datelike, NaiveDate};

use super::*;
use crate::proto::anvil::v1::Milestone;

/// No milestone: never a milestone's name.
pub const NO_MILESTONE: &str = "No milestone";

/// The reader's change to a milestone.
pub enum MilestoneEdit {
    Rename(String),
    /// Its goal statement, markdown.
    Goal(String),
    /// The day it is due; `None` clears it.
    Due(Option<NaiveDate>),
    /// To this place among the milestones not completed, from 0.
    Move(i32),
    /// Marked complete; refused while an issue in it is open or in progress.
    Complete,
    /// Back at the end of the order.
    Reopen,
}

/// A due day as text comes in (the wire): empty for none, else YYYY-MM-DD.
pub fn due_day(text: &str) -> Result<Option<NaiveDate>, AppError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        // A year of 4 digits: kept as text, days then sort as they are.
        .filter(|d| (0..=9999).contains(&d.year()))
        .map(Some)
        .ok_or_else(|| AppError::Invalid(format!("{text:?} is not a date: write YYYY-MM-DD.")))
}

/// Two names of one milestone: any case.
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The open and in-progress issues of milestone `id`, by key (its title without one), oldest first. Archived ones and
/// those not saved yet don't count, as in its total.
async fn open_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    id: i64,
) -> Result<Vec<String>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(p.prefix || '-' || i.key_n, '“' || i.title || '”') FROM issue_planning pl \
         JOIN issues i ON i.id = pl.issue_id LEFT JOIN projects p ON p.id = i.project_id \
         WHERE pl.milestone_id = ? AND i.progress IN ('saved', 'filed') AND i.archived_ms IS NULL \
         AND i.state IN (?, ?) ORDER BY i.created_ms, i.key_n",
    )
    .bind(id)
    .bind(State::Open.as_str())
    .bind(State::InProgress.as_str())
    .fetch_all(&mut **tx)
    .await?)
}

/// Why milestone `name` can't be completed: the first five of `left`, then how many more.
fn still_open(name: &str, left: &[String]) -> String {
    let one = left.len() == 1;
    let more = match left.len().saturating_sub(5) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "{name} has {} open issue{}: {}{more}. Close or park {} first.",
        left.len(),
        if one { "" } else { "s" },
        left[..left.len().min(5)].join(", "),
        if one { "it" } else { "them" },
    )
}

/// Milestone `id` back at the end of the order, with its event, inside `tx`.
async fn reopen(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    id: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE milestones SET completed_ms = NULL, \
         position = (SELECT COALESCE(MAX(position) + 1, 0) FROM milestones WHERE completed_ms IS NULL) WHERE id = ?",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    let change = Change {
        subject: Subject::Milestone,
        id: &id.to_string(),
        action: "reopened",
        from: Value::Null,
        to: Value::Null,
    };
    ledger::record(tx, actor, change).await
}

/// After a write that can make `issue` open: its milestone, when completed, reopens with it, so a completed one never
/// holds open work.
pub(super) async fn reopen_of(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    issue: &str,
) -> Result<(), AppError> {
    let completed: Option<i64> = sqlx::query_scalar(
        "SELECT m.id FROM issue_planning p JOIN milestones m ON m.id = p.milestone_id WHERE p.issue_id = ? \
         AND m.completed_ms IS NOT NULL",
    )
    .bind(issue)
    .fetch_optional(&mut **tx)
    .await?;
    match completed {
        Some(m) if !open_in(tx, m).await?.is_empty() => reopen(tx, actor, m).await,
        _ => Ok(()),
    }
}

impl Db {
    /// Every milestone, in order, then the completed ones, the latest first; each with its done of total: its saved
    /// issues, not archived or parked, as a lane's.
    pub(super) async fn milestones(&self) -> Result<Vec<Milestone>, AppError> {
        type Row = (i64, String, i64, String, Option<String>, i64, i64, i64);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT m.id, m.name, m.position, m.goal, m.due, \
                    COUNT(CASE WHEN i.state = ? THEN 1 END), COUNT(i.id), COALESCE(m.completed_ms, 0) \
             FROM milestones m LEFT JOIN issue_planning p ON p.milestone_id = m.id \
             LEFT JOIN issues i ON i.id = p.issue_id AND i.progress IN ('saved', 'filed') \
                  AND i.archived_ms IS NULL AND COALESCE(i.state, '') != ? \
             GROUP BY m.id ORDER BY m.completed_ms IS NOT NULL, m.completed_ms DESC, m.position, m.id",
        )
        .bind(State::Closed.as_str())
        .bind(State::Parked.as_str())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(id, name, position, goal, due, done, total, completed_ms)| Milestone {
                    id,
                    name,
                    position: position as i32,
                    goal,
                    due: due.unwrap_or_default(),
                    done: done as i32,
                    total: total as i32,
                    completed_ms,
                    ..Default::default()
                },
            )
            .collect())
    }

    async fn milestone_or_refuse(&self, id: i64) -> Result<Milestone, AppError> {
        self.milestones()
            .await?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| AppError::Invalid(format!("No milestone {id}.")))
    }

    /// `name` as a milestone other than `except` (0: none) can have it, trimmed, or refused with the reason.
    async fn milestone_name(&self, name: &str, except: i64) -> Result<String, AppError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::Invalid("Name the milestone first.".into()));
        }
        if same_name(name, NO_MILESTONE) {
            return Err(AppError::Invalid(format!(
                "{NO_MILESTONE} is how an issue outside every milestone shows: name the milestone something else."
            )));
        }
        let all = self.milestones().await?;
        if all
            .iter()
            .any(|m| m.id != except && same_name(&m.name, name))
        {
            return Err(AppError::Invalid(format!(
                "There is a milestone {name:?} already."
            )));
        }
        Ok(name.to_owned())
    }

    /// A new milestone at the end, by `actor`.
    pub(super) async fn create_milestone(
        &self,
        actor: &Actor,
        name: &str,
    ) -> Result<Milestone, AppError> {
        let name = self.milestone_name(name, 0).await?;
        let mut tx = crate::begin(&self.pool).await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO milestones (name, position, created_ms) \
             VALUES (?, (SELECT COALESCE(MAX(position) + 1, 0) FROM milestones WHERE completed_ms IS NULL), ?) RETURNING id",
        )
        .bind(&name)
        .bind(now_ms())
        .fetch_one(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Milestone,
            id: &id.to_string(),
            action: "created",
            from: Value::Null,
            to: json!({ "name": name }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        self.milestone_or_refuse(id).await
    }

    /// `actor`'s change to milestone `id`, in one transaction with its event; every milestone after it.
    pub(super) async fn edit_milestone(
        &self,
        actor: &Actor,
        id: i64,
        edit: &MilestoneEdit,
    ) -> Result<Vec<Milestone>, AppError> {
        let was = self.milestone_or_refuse(id).await?;
        let completed = was.completed_ms != 0;
        match edit {
            MilestoneEdit::Complete if completed => return self.milestones().await,
            MilestoneEdit::Reopen if !completed => return self.milestones().await,
            MilestoneEdit::Reopen => {}
            _ if completed => {
                return Err(AppError::Precondition(format!(
                    "{} is completed: reopen it first.",
                    was.name
                )));
            }
            _ => {}
        }
        let all = self.milestones().await?;
        let mut ids: Vec<i64> = all
            .iter()
            .filter(|m| m.completed_ms == 0)
            .map(|m| m.id)
            .collect();
        let name = match edit {
            MilestoneEdit::Rename(name) => self.milestone_name(name, id).await?,
            _ => String::new(),
        };
        let mut tx = crate::begin(&self.pool).await?;
        let (action, from, to) = match edit {
            MilestoneEdit::Rename(_) => {
                sqlx::query("UPDATE milestones SET name = ? WHERE id = ?")
                    .bind(&name)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                ("renamed", json!(was.name), json!(name))
            }
            MilestoneEdit::Goal(goal) => {
                sqlx::query("UPDATE milestones SET goal = ? WHERE id = ?")
                    .bind(goal)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                ("goal", json!(was.goal), json!(goal))
            }
            MilestoneEdit::Due(day) => {
                let day = day.map(|d| d.to_string());
                sqlx::query("UPDATE milestones SET due = ? WHERE id = ?")
                    .bind(&day)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                let from = (!was.due.is_empty()).then_some(was.due);
                ("due", json!(from), json!(day))
            }
            MilestoneEdit::Move(to) => {
                let from = ids.iter().position(|m| *m == id).unwrap_or_default();
                ids.retain(|m| *m != id);
                let to = (*to).clamp(0, ids.len() as i32) as usize;
                ids.insert(to, id);
                for (n, m) in ids.iter().enumerate() {
                    sqlx::query("UPDATE milestones SET position = ? WHERE id = ?")
                        .bind(n as i64)
                        .bind(m)
                        .execute(&mut *tx)
                        .await?;
                }
                ("moved", json!(from), json!(to))
            }
            MilestoneEdit::Complete => {
                let left = open_in(&mut tx, id).await?;
                if !left.is_empty() {
                    return Err(AppError::Precondition(still_open(&was.name, &left)));
                }
                sqlx::query("UPDATE milestones SET completed_ms = ?, position = 0 WHERE id = ?")
                    .bind(now_ms())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                // No gap in the order of the rest.
                sqlx::query(
                    "UPDATE milestones SET position = position - 1 WHERE completed_ms IS NULL AND position > ?",
                )
                .bind(was.position)
                .execute(&mut *tx)
                .await?;
                ("completed", Value::Null, Value::Null)
            }
            MilestoneEdit::Reopen => {
                reopen(&mut tx, actor, id).await?;
                self.ledger.commit(tx).await?;
                return self.milestones().await;
            }
        };
        let change = Change {
            subject: Subject::Milestone,
            id: &id.to_string(),
            action,
            from,
            to,
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        self.milestones().await
    }

    /// Puts an issue of any repository in milestone `milestone` (0: none), with a line in its history; nothing when it
    /// is there already. A completed one is refused. It never grooms the issue: only its lane and priority do.
    pub(super) async fn set_milestone(
        &self,
        actor: &Actor,
        id: &str,
        milestone: i64,
    ) -> Result<Issue, AppError> {
        let was = self.issue(id).await?;
        if was.milestone_id == milestone {
            return Ok(was);
        }
        let name = match milestone {
            0 => String::new(),
            m => {
                let to = self.milestone_or_refuse(m).await?;
                if to.completed_ms != 0 {
                    return Err(AppError::Precondition(format!(
                        "{} is completed: it takes no issue until the reader reopens it.",
                        to.name
                    )));
                }
                to.name
            }
        };
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(
            "INSERT INTO issue_planning (issue_id, milestone_id) VALUES (?, ?) \
             ON CONFLICT (issue_id) DO UPDATE SET milestone_id = excluded.milestone_id",
        )
        .bind(id)
        .bind((milestone != 0).then_some(milestone))
        .execute(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Issue,
            id,
            action: "milestone",
            from: json!({ "milestone": was.milestone }),
            to: json!({ "milestone": name }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        self.issue(id).await
    }
}
