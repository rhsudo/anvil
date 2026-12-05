//! The issue work record (goals/new-issue): issues an agent proposed in a New issue session, each stage stored as
//! markdown with its JSON beside it, and the proposals waiting for the reader's decision.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anvil_core::terminal::uuid_v4;
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::{oneshot, watch};

use crate::actors::AppError;
use crate::proto::anvil::v1::{Decision, Proposal, WatchProposalsResponse};

/// What the agent learns from the reader.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Decided {
        decision: Decision,
        feedback: String,
    },
    /// The session ended, the agent gave up waiting, or a newer proposal replaced this one.
    Cancelled,
}

struct Waiting {
    proposal: Proposal,
    reply: oneshot::Sender<Answer>,
}

struct Inner {
    pool: SqlitePool,
    /// One waiting proposal per session.
    pending: Mutex<HashMap<String, Waiting>>,
    list: watch::Sender<WatchProposalsResponse>,
}

/// The issue record and its waiting proposals: a cheap handle.
#[derive(Clone)]
pub struct Issues(Arc<Inner>);

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Issues {
    pub fn new(pool: SqlitePool) -> Self {
        Self(Arc::new(Inner {
            pool,
            pending: Mutex::default(),
            list: watch::channel(WatchProposalsResponse::default()).0,
        }))
    }

    pub fn watch(&self) -> watch::Receiver<WatchProposalsResponse> {
        self.0.list.subscribe()
    }

    fn publish(&self) {
        let mut proposals: Vec<Proposal> = self
            .0
            .pending
            .lock()
            .unwrap()
            .values()
            .map(|w| w.proposal.clone())
            .collect();
        proposals.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        self.0.list.send_if_modified(|old| {
            let changed = old.proposals != proposals;
            old.proposals = proposals;
            changed
        });
    }

    /// Records a proposal from `session` (creating its issue at the first one) and waits for the reader through the
    /// returned receiver. A proposal still waiting from the same session is cancelled.
    pub async fn propose(
        &self,
        session: &str,
        kind: &str,
        cwd: &str,
        title: &str,
        body: &str,
    ) -> Result<oneshot::Receiver<Answer>, AppError> {
        let (title, body) = (title.trim(), body.trim());
        if title.is_empty() {
            return Err(AppError::Invalid("The issue needs a title.".into()));
        }
        let now = now_ms();
        let existing: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM issues WHERE session_id = ? ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(&self.0.pool)
        .await?;
        let id = match existing {
            Some((id,)) => {
                sqlx::query(
                    "UPDATE issues SET title = ?, body = ?, progress = 'drafted', updated_ms = ? WHERE id = ?",
                )
                .bind(title)
                .bind(body)
                .bind(now)
                .bind(&id)
                .execute(&self.0.pool)
                .await?;
                id
            }
            None => {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).expect("the system's random source");
                let id = uuid_v4(bytes);
                sqlx::query(
                    "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
                     VALUES (?, ?, ?, ?, ?, ?, 'drafted', ?, ?)",
                )
                .bind(&id)
                .bind(cwd)
                .bind(session)
                .bind(kind)
                .bind(title)
                .bind(body)
                .bind(now)
                .bind(now)
                .execute(&self.0.pool)
                .await?;
                id
            }
        };
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(n), 0) + 1 FROM issue_stages WHERE issue_id = ? AND stage = 'proposal'",
        )
        .bind(&id)
        .fetch_one(&self.0.pool)
        .await?;
        sqlx::query(
            "INSERT INTO issue_stages (issue_id, stage, n, markdown, json, created_ms) VALUES (?, 'proposal', ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(n)
        .bind(format!("# {title}\n\n{body}\n"))
        .bind(json!({ "title": title, "body": body }).to_string())
        .bind(now)
        .execute(&self.0.pool)
        .await?;
        let (tx, rx) = oneshot::channel();
        let proposal = Proposal {
            session_id: session.to_owned(),
            issue_id: id,
            n: n as i32,
            title: title.to_owned(),
            body: body.to_owned(),
            body_html: anvil_core::markdown::render(body, &Default::default(), 2),
            ..Default::default()
        };
        let old = self.0.pending.lock().unwrap().insert(
            session.to_owned(),
            Waiting {
                proposal,
                reply: tx,
            },
        );
        if let Some(old) = old {
            let _ = old.reply.send(Answer::Cancelled);
        }
        self.publish();
        Ok(rx)
    }

    /// The reader's decision on `session`'s waiting proposal: recorded with the proposal, and sent to the agent.
    pub async fn decide(
        &self,
        session: &str,
        decision: Decision,
        feedback: &str,
    ) -> Result<(), AppError> {
        let word = match decision {
            Decision::DECISION_APPROVE => "approved",
            Decision::DECISION_APPROVE_WITH_FEEDBACK => "approved_with_feedback",
            Decision::DECISION_DENY => "denied",
            _ => return Err(AppError::Invalid("Choose a decision.".into())),
        };
        // Read, not taken: a failed write below must leave the proposal waiting for another try.
        let Some(p) = self
            .0
            .pending
            .lock()
            .unwrap()
            .get(session)
            .map(|w| w.proposal.clone())
        else {
            return Err(AppError::Precondition(
                "No proposal is waiting in that session.".into(),
            ));
        };
        let p = &p;
        let record =
            json!({ "title": p.title, "body": p.body, "decision": word, "feedback": feedback });
        sqlx::query(
            "UPDATE issue_stages SET json = ? WHERE issue_id = ? AND stage = 'proposal' AND n = ?",
        )
        .bind(record.to_string())
        .bind(&p.issue_id)
        .bind(p.n)
        .execute(&self.0.pool)
        .await?;
        if decision != Decision::DECISION_DENY {
            sqlx::query("UPDATE issues SET progress = 'approved', updated_ms = ? WHERE id = ?")
                .bind(now_ms())
                .bind(&p.issue_id)
                .execute(&self.0.pool)
                .await?;
        }
        let waiting = {
            let mut pending = self.0.pending.lock().unwrap();
            // Only if it is still the proposal just recorded (not withdrawn or replaced meanwhile).
            match pending.get(session) {
                Some(w) if w.proposal.n == p.n => pending.remove(session),
                _ => None,
            }
        };
        let Some(waiting) = waiting else {
            return Err(AppError::Precondition(
                "No proposal is waiting in that session.".into(),
            ));
        };
        let _ = waiting.reply.send(Answer::Decided {
            decision,
            feedback: feedback.trim().to_owned(),
        });
        self.publish();
        Ok(())
    }

    /// Withdraws `session`'s waiting proposal (the session ended, or the agent stopped waiting).
    pub fn cancel(&self, session: &str) {
        let gone = self.0.pending.lock().unwrap().remove(session);
        if let Some(w) = gone {
            let _ = w.reply.send(Answer::Cancelled);
            self.publish();
        }
    }
}
