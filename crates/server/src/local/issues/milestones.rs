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
    /// To this place among the milestones, from 0.
    Move(i32),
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

impl Db {
    /// Every milestone, in order, with its done of total: its saved issues, not archived or parked, as a lane's.
    pub(super) async fn milestones(&self) -> Result<Vec<Milestone>, AppError> {
        type Row = (i64, String, i64, String, Option<String>, i64, i64);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT m.id, m.name, m.position, m.goal, m.due, \
                    COUNT(CASE WHEN i.state = ? THEN 1 END), COUNT(i.id) \
             FROM milestones m LEFT JOIN issue_planning p ON p.milestone_id = m.id \
             LEFT JOIN issues i ON i.id = p.issue_id AND i.progress IN ('saved', 'filed') \
                  AND i.archived_ms IS NULL AND COALESCE(i.state, '') != ? \
             GROUP BY m.id ORDER BY m.position, m.id",
        )
        .bind(State::Closed.as_str())
        .bind(State::Parked.as_str())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, name, position, goal, due, done, total)| Milestone {
                id,
                name,
                position: position as i32,
                goal,
                due: due.unwrap_or_default(),
                done: done as i32,
                total: total as i32,
                ..Default::default()
            })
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
             VALUES (?, (SELECT COALESCE(MAX(position) + 1, 0) FROM milestones), ?) RETURNING id",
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
        let mut ids: Vec<i64> = self.milestones().await?.iter().map(|m| m.id).collect();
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
    /// is there already. It never grooms the issue: only its lane and priority do.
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
            m => self.milestone_or_refuse(m).await?.name,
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
