//! A group's review session (.ai/review-session.md): finish_group starts it at the group's head instead of the pi
//! review in the model queue. A fresh session in the group's worktree, fenced read-only like the verifier (cli_dirs.rs),
//! briefed with the group's commit range, its facts and its steps' checks with their output, never a builder's notes,
//! brief, plan prose or PR description. It reports once with `record_review`; its findings take the pi review's place
//! in the group's checkpoint, so `record_verdicts`, the merge gates and the PR's text read them unchanged.

use super::*;
use crate::local::terminals::REVIEW;
use anvil_core::ai::review::{Finding, findings_markdown, validate};

/// A fact's verdict, as a review session records it.
const VERDICTS: [&str; 2] = ["APPROVE", "REJECT"];

/// The review session's first words: its skill, the range, the group's facts and its steps with their checks' output.
fn brief(
    goal: &str,
    n: i64,
    worktree: &str,
    (base, head): (&str, &str),
    facts: &[(String, String)],
    steps: &[GoalStep],
) -> String {
    let mut out = format!(
        "Use the reviewer skill. You review group {n} of the goal \"{goal}\" in its worktree {worktree}: its own \
         commits, `git diff {base}..{head}`. Report once with record_review. You change nothing and run no build or \
         test.\n\n## The group's facts\n\n"
    );
    if facts.is_empty() {
        out += "None: review the code only, and record_review with an empty `facts` list.\n";
    }
    for (id, text) in facts {
        out += &format!("- {id}: {text}\n");
    }
    out += "\n## Its steps, the check Anvil ran for each and that check's output\n";
    for s in steps {
        out += &format!("\n### {} {}\n\n", s.id, s.text);
        out += &match (s.manual, s.verify.as_str()) {
            (true, _) => "Checked by hand".to_owned(),
            (false, v) => format!("Check: `{v}`"),
        };
        out += &match s.output.trim() {
            "" => "\n".to_owned(),
            o => format!("\n\n```\n{o}\n```\n"),
        };
    }
    out
}

/// What `record_review` was sent: the review in the pi review's shape, and a verdict for each of the group's facts.
pub(super) fn report(
    output: &Value,
    facts: &Value,
    group_facts: &[String],
    base: &str,
) -> Result<(String, Value), AppError> {
    let Some(mut out) = validate(output) else {
        return Err(AppError::Invalid(
            "The review must be {\"findings\": [{file, line, end_line, severity (important | nit | pre_existing), \
             description, reasoning}], \"summary\": {correctness, explanation, confidence}}."
                .into(),
        ));
    };
    let verdicts = facts.as_array().cloned().unwrap_or_default();
    for v in &verdicts {
        let id = v["id"].as_str().unwrap_or_default();
        if !group_facts.iter().any(|f| f == id) {
            return Err(AppError::Invalid(format!(
                "{id:?} is not one of this group's facts: {}.",
                group_facts.join(", ")
            )));
        }
        if !VERDICTS.contains(&v["verdict"].as_str().unwrap_or_default()) {
            return Err(AppError::Invalid(format!(
                "Fact {id}: the verdict is APPROVE or REJECT."
            )));
        }
    }
    let missing: Vec<&str> = group_facts
        .iter()
        .filter(|f| !verdicts.iter().any(|v| v["id"] == f.as_str()))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        return Err(AppError::Invalid(format!(
            "Every fact of the group needs a verdict; missing: {}.",
            missing.join(", ")
        )));
    }
    // A fact its checks don't prove is an important finding, so the session answers it and the merge gate holds.
    for v in verdicts.iter().filter(|v| v["verdict"] == "REJECT") {
        out.findings.push(Finding {
            file: None,
            line: None,
            end_line: None,
            severity: "important".into(),
            description: format!(
                "Fact {} is not proven: {}",
                v["id"].as_str().unwrap_or_default(),
                v["evidence"].as_str().unwrap_or_default()
            ),
            reasoning: String::new(),
        });
    }
    Ok((
        findings_markdown(base, &out.findings),
        Value::Array(verdicts),
    ))
}

impl GoalsServer {
    /// Group `n`'s facts as the approved plan names them, with their accepted text.
    async fn group_facts(&self, goal: &str, n: i64) -> Result<Vec<(String, String)>, AppError> {
        let plan: Plan = self
            .latest(goal, "groups")
            .await?
            .and_then(|(_, j)| serde_json::from_value(j).ok())
            .unwrap_or_default();
        let facts = self.accepted_facts(goal).await?;
        let ids = plan
            .groups
            .iter()
            .find(|g| i64::from(g.n) == n)
            .map(|g| g.facts.clone())
            .unwrap_or_default();
        Ok(ids
            .into_iter()
            .map(|id| {
                let text = facts
                    .iter()
                    .find(|f| f["id"] == id.as_str())
                    .and_then(|f| f["text"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                (id, text)
            })
            .collect())
    }
}

impl HandleCall<goal::StartReview> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartReview,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartReview> {
        let prepared = async {
            // One recorded at this head is kept, and one still running at it is joined.
            let rows: Vec<(String, bool)> = sqlx::query_as(
                "SELECT session_id, recorded_ms IS NOT NULL FROM review_sessions \
                 WHERE goal_id = ? AND n = ? AND head = ? ORDER BY started_ms DESC",
            )
            .bind(&m.goal)
            .bind(m.n)
            .bind(&m.head)
            .fetch_all(self.pool())
            .await?;
            for (session, recorded) in rows {
                let state = self.terminals.purpose_state(&session).await?;
                let ended = matches!(
                    state.as_ref().map(|(_, s)| s.as_str()),
                    Some("cancelled" | "closed") | None
                );
                if recorded || !ended {
                    return Ok(Err(session));
                }
            }
            let got = self.get(&m.goal).await?;
            let title = got
                .goal
                .as_option()
                .map(|g| g.title.clone())
                .unwrap_or_default();
            let steps = got
                .groups
                .iter()
                .find(|g| i64::from(g.n) == m.n)
                .map(|g| g.steps.clone())
                .unwrap_or_default();
            let facts = self.group_facts(&m.goal, m.n).await?;
            let prompt = brief(&title, m.n, &m.worktree, (&m.base, &m.head), &facts, &steps);
            let (kind, mut model) = crate::actors::review_session(self.pool()).await?;
            if model.is_empty() && kind == Kind::Pi {
                model = crate::actors::ai(self.pool()).await?.model;
            }
            let command = self.terminals.command(kind).await?;
            Ok::<_, AppError>(Ok(StartSession {
                kind: kind.as_str().to_owned(),
                cwd: m.worktree.clone(),
                prompt,
                command,
                model,
                size: (0, 0),
                purpose: REVIEW.to_owned(),
                issue_type: String::new(),
                resume: String::new(),
            }))
        };
        let start = match prepared.await {
            Ok(Ok(start)) => start,
            Ok(Err(joined)) => return Reply::now(Ok(joined)),
            Err(e) => return Reply::now(Err(e)),
        };
        // Started and linked in this message, as a setup session is: the session's record_review is a later message,
        // so it always finds its row.
        let kind = start.kind.clone();
        let session = match self.terminals.start_session(start).await {
            Ok(s) => s.id,
            Err(e) => return Reply::now(Err(e)),
        };
        let linked = async {
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query(
                "INSERT INTO review_sessions (session_id, goal_id, n, base, head, started_ms) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&session)
            .bind(&m.goal)
            .bind(m.n)
            .bind(&m.base)
            .bind(&m.head)
            .bind(now_ms())
            .execute(&mut *tx)
            .await?;
            let change = Change {
                subject: Subject::Goal,
                id: &m.goal,
                action: "review_start",
                from: Value::Null,
                to: json!({ "group": m.n, "session": session, "kind": kind, "head": m.head }),
            };
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            self.ledger.commit(tx).await
        }
        .await;
        if let Err(e) = linked {
            // A review session no group knows could never report: end it. The write's error is the one returned.
            if let Err(u) = self.terminals.end(&session, "cancelled").await {
                eprintln!("anvil: ending an unlinked review session failed: {u:?}");
            }
            return Reply::now(Err(e));
        }
        Reply::now(Ok(session))
    }
}

impl HandleCall<goal::RecordReview> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordReview,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordReview> {
        let done = async {
            let row: Option<(String, i64, String, bool)> = sqlx::query_as(
                "SELECT goal_id, n, base, recorded_ms IS NOT NULL FROM review_sessions WHERE session_id = ?",
            )
            .bind(&m.session)
            .fetch_optional(self.pool())
            .await?;
            let Some((goal, n, base, recorded)) = row else {
                return Err(AppError::Precondition(
                    "This session reviews no group: record_review works only in a review session."
                        .into(),
                ));
            };
            if recorded {
                return Err(AppError::Precondition(
                    "This review is recorded already: stop here.".into(),
                ));
            }
            let ids: Vec<String> = self
                .group_facts(&goal, n)
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            let (findings, facts) = report(&m.output, &m.facts, &ids, &base)?;
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query(
                "UPDATE review_sessions SET recorded_ms = ?, findings = ?, facts = ? WHERE session_id = ?",
            )
            .bind(now_ms())
            .bind(&findings)
            .bind(facts.to_string())
            .bind(&m.session)
            .execute(&mut *tx)
            .await?;
            let change = Change {
                subject: Subject::Goal,
                id: &goal,
                action: "review_recorded",
                from: Value::Null,
                to: json!({ "group": n, "session": m.session, "facts": facts, "clean": findings.is_empty() }),
            };
            ledger::record(&mut tx, &Actor::Session(m.session.clone()), change).await?;
            self.ledger.commit(tx).await
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::ReviewResult> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ReviewResult,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ReviewResult> {
        let got = async {
            let recorded: Option<Option<String>> = sqlx::query_scalar(
                "SELECT CASE WHEN recorded_ms IS NULL THEN NULL ELSE findings END FROM review_sessions \
                 WHERE session_id = ?",
            )
            .bind(&m.session)
            .fetch_optional(self.pool())
            .await?;
            if let Some(Some(findings)) = recorded {
                return Ok(Some(findings));
            }
            match self
                .terminals
                .purpose_state(&m.session)
                .await?
                .map(|(_, s)| s)
            {
                Some(s) if matches!(s.as_str(), "running" | "paused") => Ok(None),
                Some(s) if s == "crashing" => Err(AppError::Precondition(
                    "The review session's CLI kept exiting, so it can't report. Call finish_group again to run a new \
                     one."
                        .into(),
                )),
                _ => Err(AppError::Precondition(
                    "The review session ended without recording a review. Call finish_group again to run a new one."
                        .into(),
                )),
            }
        };
        Reply::now(got.await)
    }
}

impl HandleCall<goal::StopReview> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StopReview,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StopReview> {
        let recorded: Result<bool, sqlx::Error> = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM review_sessions WHERE session_id = ? AND recorded_ms IS NOT NULL)",
        )
        .bind(&m.session)
        .fetch_one(self.pool())
        .await;
        match recorded {
            Ok(true) => Reply::now(Ok(())),
            Ok(false) => {
                let terminals = self.terminals.clone();
                Reply::then(async move {
                    let ended = terminals.end(&m.session, "cancelled").await;
                    move |_: &mut GoalsServer| ended
                })
            }
            Err(e) => Reply::now(Err(e.into())),
        }
    }
}
