//! A group's review session (.ai/review-session.md): finish_group starts it at the group's head instead of the pi
//! review in the model queue. A fresh session in the group's worktree, fenced read-only like setup (cli_dirs.rs),
//! briefed with the group's commit range, its facts, its steps' checks with their output, its approved plan and its
//! deviations, never a builder's notes, brief or PR description. It reports once with `record_review`; its findings take the pi review's place
//! in the group's checkpoint, so `record_verdicts`, the merge gates and the PR's text read them unchanged.

use super::*;
use anvil_core::ai::review::{Finding, findings_markdown, validate};

/// A review row for [`GoalsServer::review_owed`]: goal, group, failed_ms, failure.
type ReviewOwedRow = (String, i64, Option<i64>, Option<String>);
/// A review row at a head for [`goal::StartReview`]: session, recorded, failed_ms, failure.
type ReviewHeadRow = (String, bool, bool, Option<String>);
/// A review row for [`goal::RecordReview`]: goal, group, base, recorded, failed_ms, failure.
type ReviewRecordRow = (String, i64, String, bool, bool, Option<String>);
/// A review row for [`goal::ReviewResult`]: recorded_ms, findings, failed_ms, failure.
type ReviewResultRow = (Option<i64>, String, Option<i64>, Option<String>);

/// A group's approved plan, as stored.
pub(super) struct ApprovedDraft {
    /// As the builder got it: with its approval conditions.
    markdown: String,
    /// As it was proposed.
    proposed: String,
    pub(super) departure: Option<Departure>,
}

/// A fact's verdict, as a review session records it.
const VERDICTS: [&str; 2] = ["APPROVE", "REJECT"];

/// Why a review session failed without recording a review (invariant 9: an enum, never a string).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewFailure {
    /// The model stopped without calling record_review after two nudges.
    Nudges,
    /// The model stalled and did not recover after two retries.
    Stalled,
    /// The review ran past Settings › AI's review time limit.
    Timeout,
}

impl ReviewFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewFailure::Nudges => "nudges",
            ReviewFailure::Stalled => "stalled",
            ReviewFailure::Timeout => "timeout",
        }
    }

    pub fn parse(s: &str) -> Option<ReviewFailure> {
        match s {
            "nudges" => Some(ReviewFailure::Nudges),
            "stalled" => Some(ReviewFailure::Stalled),
            "timeout" => Some(ReviewFailure::Timeout),
            _ => None,
        }
    }

    /// What the reader and finish_group are told.
    pub fn cause(self) -> &'static str {
        match self {
            ReviewFailure::Nudges => {
                "the model stopped without calling record_review after 2 nudges"
            }
            ReviewFailure::Stalled => {
                "the model stalled without calling record_review after 2 retries"
            }
            ReviewFailure::Timeout => "the review ran past the review time limit (Settings › AI)",
        }
    }
}

/// Parses the stored failure once: NULL is none; a non-empty cause Anvil doesn't know is an error, never a silent
/// success.
pub(super) fn parse_failure(raw: Option<&str>) -> Result<Option<ReviewFailure>, AppError> {
    match raw {
        None => Ok(None),
        Some(text) => ReviewFailure::parse(text).map(Some).ok_or_else(|| {
            AppError::Precondition(format!(
                "The review session's failure is not one Anvil knows: {text:?}."
            ))
        }),
    }
}

/// What a review session's first words are made of (`brief`).
struct Brief<'a> {
    goal: &'a str,
    n: i64,
    worktree: &'a str,
    base: &'a str,
    head: &'a str,
    facts: &'a [(String, String)],
    steps: &'a [GoalStep],
    conditions: &'a [GoalStep],
    /// The approved group plan's markdown; empty when none is stored.
    plan: &'a str,
    deviations: &'a [&'a str],
}

/// The review session's first words: its skill, the range, the group's facts, its steps with their checks' output, its
/// approval conditions in the same id, text, check and output form, then the approved plan and the group's deviations.
fn brief(b: &Brief) -> String {
    let Brief {
        goal,
        n,
        worktree,
        base,
        head,
        facts,
        steps,
        conditions,
        plan,
        deviations,
    } = b;
    let mut out = format!(
        "Use the reviewer skill. You review group {n} of the goal \"{goal}\" in its worktree {worktree}: its own \
         commits, `git diff {base}..{head}`. Report once with record_review. You change nothing and run no build or \
         test.\n\n## The group's facts\n\n"
    );
    if facts.is_empty() {
        out += "None: review the code only, and record_review with an empty `facts` list.\n";
    }
    for (id, text) in *facts {
        out += &format!("- {id}: {text}\n");
    }
    out += "\n## Its steps, the check Anvil ran for each and that check's output\n";
    for s in *steps {
        out += &check(s);
    }
    if !conditions.is_empty() {
        out += "\n## Approval conditions\n";
        for s in *conditions {
            out += &check(s);
        }
    }
    // Tagged: the plan has headings of its own.
    if !plan.trim().is_empty() {
        out += &format!(
            "\n## The approved group plan\n\n<group_plan>\n{}\n</group_plan>\n",
            plan.trim()
        );
    }
    if !deviations.is_empty() {
        out += "\n## Deviations recorded for the group\n\n";
        for d in *deviations {
            out += &format!("- {}\n", d.trim().replace('\n', "\n  "));
        }
    }
    out
}

/// One step or approval condition in the review session's prompt: its id and text, its check or hand check, and its
/// output (a failed check's output, a hand check's evidence, or `Deviation: ...`).
fn check(s: &GoalStep) -> String {
    let mut out = format!("\n### {} {}\n\n", s.id, s.text);
    out += &match (s.manual, s.verify.as_str()) {
        (true, _) => "Checked by hand".to_owned(),
        (false, v) => format!("Check: `{v}`"),
    };
    out += &match s.output.trim() {
        "" => "\n".to_owned(),
        o => format!("\n\n```\n{o}\n```\n"),
    };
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
    pub(super) async fn group_facts(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Vec<(String, String)>, AppError> {
        // A group plan the reader approved with changed facts: those are the facts the group makes true.
        if let Some(draft) = self.approved_draft(goal, n).await?
            && draft.departure == Some(Departure::Facts)
            && let Ok(approved) = plan::group_plan(&draft.proposed, n as u32)
        {
            return Ok(approved.facts);
        }
        self.plan_facts(goal, n).await
    }

    /// Group `n`'s latest approved plan. Only the latest counts: a restarted group's may be back on the goal plan's
    /// facts.
    pub(super) async fn approved_draft(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Option<ApprovedDraft>, AppError> {
        let row: Option<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT markdown, json_extract(json, '$.proposal.markdown'), json_extract(json, '$.departure') \
             FROM goal_stages WHERE goal_id = ? AND stage = 'draft' AND json_extract(json, '$.proposal.group') = ? \
             AND json_extract(json, '$.decision') IN ('approved', 'approved_with_feedback') ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .bind(n)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(markdown, proposed, departure)| ApprovedDraft {
            markdown,
            proposed,
            departure: departure.as_deref().and_then(Departure::parse),
        }))
    }

    /// Group `n` as the approved goal plan has it.
    pub(super) async fn planned_group(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Option<plan::Group>, AppError> {
        let plan: Plan = self
            .latest(goal, "groups")
            .await?
            .and_then(|(_, j)| serde_json::from_value(j).ok())
            .unwrap_or_default();
        Ok(plan.groups.into_iter().find(|g| i64::from(g.n) == n))
    }

    /// Group `n`'s accepted facts as the goal plan gives them: `(id, text)`.
    pub(super) async fn plan_facts(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Vec<(String, String)>, AppError> {
        let facts = self.accepted_facts(goal).await?;
        let ids = self
            .planned_group(goal, n)
            .await?
            .map(|g| g.facts)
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

impl GoalsServer {
    /// What a review session owes: `record_review` until it records one (none once recorded, failed, ended or waiting
    /// on the reader).
    pub(super) async fn review_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let row: Option<ReviewOwedRow> = sqlx::query_as(
            "SELECT goal_id, n, failed_ms, failure FROM review_sessions \
             WHERE session_id = ? AND recorded_ms IS NULL",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some((goal, n, failed_ms, failure)) = row else {
            return Ok(None);
        };
        let cause = parse_failure(failure.as_deref())?;
        if failed_ms.is_some() || cause.is_some() {
            return Ok(None);
        }
        Ok(Some(OwedItem {
            owed: Owed::RecordReview,
            goal,
            group: n,
        }))
    }
}

impl GoalsServer {
    /// The CLI and model a group review or plan council runs on, from Settings › AI. For pi, the model it would pick is
    /// named, so that "pi's default" and that model by name take turns as one.
    pub(super) async fn review_model(&self) -> Result<(Kind, String), AppError> {
        let (kind, mut model) = crate::actors::review_session(self.pool()).await?;
        if kind != Kind::Pi {
            return Ok((kind, model));
        }
        if model.is_empty() {
            model = crate::actors::ai(self.pool()).await?.model;
        }
        let dir = self.terminals.cli().dir(Kind::Pi);
        let read = |name: &str| -> Value {
            std::fs::read_to_string(dir.join(name))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default()
        };
        let model = pi_model(&model, &read("settings.json"), &read("models.json"));
        Ok((kind, model))
    }
}

/// `chosen` as pi's `provider/id`: the default of pi's `settings` when empty, and a bare id with its provider when
/// `models` has it under exactly one. Empty when pi has no default: it picks one itself.
fn pi_model(chosen: &str, settings: &Value, models: &Value) -> String {
    let default = |key: &str| settings[key].as_str().unwrap_or_default().trim();
    let model = match (chosen.trim(), default("defaultProvider")) {
        ("", "") => default("defaultModel").to_owned(),
        ("", _) if default("defaultModel").is_empty() => String::new(),
        ("", provider) => format!("{provider}/{}", default("defaultModel")),
        (chosen, _) => chosen.to_owned(),
    };
    let known = crate::ai::agent::models_in(models);
    let mut named = known
        .iter()
        .filter(|m| m.id.split_once('/').is_some_and(|(_, id)| id == model));
    match (named.next(), named.next()) {
        (Some(only), None) if known.iter().all(|m| m.id != model) => only.id.clone(),
        _ => model,
    }
}

impl HandleCall<goal::StartReview> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartReview,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartReview> {
        // Stopped (by the reader, or with the queue) between finish_group's last look and here.
        if self.stops.get(&m.goal).is_some_and(|s| *s.borrow()) {
            return Reply::now(Err(super::group::finish::stopped()));
        }
        let prepared = async {
            // At this head: one recorded is kept, one still running is joined, a failed one starts fresh, and a stopped
            // one (ended/cancelled without recorded/failed/failure) has its CLI conversation resumed in a new session.
            let rows: Vec<ReviewHeadRow> = sqlx::query_as(
                "SELECT session_id, recorded_ms IS NOT NULL, failed_ms IS NOT NULL, failure FROM review_sessions \
                 WHERE goal_id = ? AND n = ? AND head = ? ORDER BY started_ms DESC",
            )
            .bind(&m.goal)
            .bind(m.n)
            .bind(&m.head)
            .fetch_all(self.pool())
            .await?;
            let mut resume = String::new();
            if let Some((session, recorded, failed_ms, failure)) = rows.into_iter().next() {
                let cause = parse_failure(failure.as_deref())?;
                if recorded {
                    return Ok(Err(session));
                }
                // The newest same-head row failed: start fresh. Stopped, not failed: reopen its CLI conversation
                // (empty when the row has no conversation id). A live one is joined, but one that keeps exiting can't
                // report: a fresh one replaces it.
                let state = self.terminals.purpose_session_state(&session).await?;
                let state = state.map(|(_, state)| state);
                if !failed_ms && cause.is_none() && state != Some(SessionState::Crashing) {
                    if state.is_some_and(SessionState::live) {
                        return Ok(Err(session));
                    }
                    resume = self
                        .terminals
                        .conversation(&session)
                        .await?
                        .trim()
                        .to_owned();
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
            let condition_ids: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL \
                 AND condition = 1 ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
            )
            .bind(&m.goal)
            .bind(m.n)
            .fetch_all(self.pool())
            .await?;
            let (conditions, steps): (Vec<GoalStep>, Vec<GoalStep>) = steps
                .into_iter()
                .partition(|s| condition_ids.contains(&s.id));
            let facts = self.group_facts(&m.goal, m.n).await?;
            let plan = self
                .approved_draft(&m.goal, m.n)
                .await?
                .map(|d| d.markdown)
                .unwrap_or_default();
            let deviations: Vec<&str> = got
                .deviations
                .iter()
                .filter(|d| i64::from(d.group_n) == m.n)
                .map(|d| d.text.as_str())
                .collect();
            let prompt = brief(&Brief {
                goal: &title,
                n: m.n,
                worktree: &m.worktree,
                base: &m.base,
                head: &m.head,
                facts: &facts,
                steps: &steps,
                conditions: &conditions,
                plan: &plan,
                deviations: &deviations,
            });
            let (kind, model) = self.review_model().await?;
            let command = self.terminals.command(kind).await?;
            Ok::<_, AppError>(Ok(StartSession {
                kind: kind.as_str().to_owned(),
                cwd: m.worktree.clone(),
                prompt,
                command,
                model,
                size: (0, 0),
                purpose: Purpose::Review,
                driver: crate::local::terminals::Driver::Unattended,
                issue_type: String::new(),
                resume,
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
        let resumed = !start.resume.trim().is_empty();
        // Starting a new review (fresh or resumed) supersedes any other live review of this group: an old-head or
        // failed-row background review is stopped as a stopped row (unrecorded/unfailed, terminal cancelled).
        let superseded: Vec<String> = match sqlx::query_scalar(
            "SELECT session_id FROM review_sessions WHERE goal_id = ? AND n = ? \
             AND recorded_ms IS NULL AND failed_ms IS NULL AND failure IS NULL",
        )
        .bind(&m.goal)
        .bind(m.n)
        .fetch_all(self.pool())
        .await
        {
            Ok(rows) => rows,
            Err(e) => return Reply::now(Err(e.into())),
        };
        for old in superseded {
            match self.terminals.purpose_live(&old).await {
                Ok(true) => {
                    if let Err(e) = self.terminals.end(&old, "cancelled").await {
                        eprintln!("anvil: stopping superseded review session {old} failed: {e:?}");
                    }
                }
                Ok(false) => {}
                Err(e) => return Reply::now(Err(e)),
            }
        }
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
            .bind((self.clock)())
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
        if resumed {
            // `--resume` / `--session-id` opens the conversation without a prompt: it is told why it is back once its
            // CLI has started (it may wait its turn first) and drawn its prompt.
            let told = "The reader stopped this review; the head is unchanged. Continue the review and call \
                        record_review.";
            if let Err(e) = self.terminals.wake(&session, told).await {
                eprintln!("anvil: telling the resumed review {session} to go on failed: {e:?}");
            }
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
            let row: Option<ReviewRecordRow> = sqlx::query_as(
                "SELECT goal_id, n, base, recorded_ms IS NOT NULL, failed_ms IS NOT NULL, failure \
                 FROM review_sessions WHERE session_id = ?",
            )
            .bind(&m.session)
            .fetch_optional(self.pool())
            .await?;
            let Some((goal, n, base, recorded, failed_ms, failure)) = row else {
                return Err(AppError::Precondition(
                    "This session reviews no group: record_review works only in a review session."
                        .into(),
                ));
            };
            let cause = parse_failure(failure.as_deref())?;
            if failed_ms || cause.is_some() {
                return Err(AppError::Precondition(format!(
                    "This review session failed: {}. Call finish_group again to run a new one.",
                    cause.map_or("it failed", |f| f.cause())
                )));
            }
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
            let row: Option<ReviewResultRow> = sqlx::query_as(
                "SELECT recorded_ms, findings, failed_ms, failure FROM review_sessions WHERE session_id = ?",
            )
            .bind(&m.session)
            .fetch_optional(self.pool())
            .await?;
            if let Some((recorded_ms, findings, failed_ms, failure)) = row {
                let cause = parse_failure(failure.as_deref())?;
                if failed_ms.is_some() || cause.is_some() {
                    let why = cause.map_or("it failed", |f| f.cause());
                    return Err(AppError::Precondition(format!(
                        "The review session {} failed: {why}. Call finish_group again to run a new one.",
                        m.session
                    )));
                }
                if recorded_ms.is_some() {
                    return Ok(Some(findings));
                }
            }
            match self
                .terminals
                .purpose_session_state(&m.session)
                .await?
                .map(|(_, s)| s)
            {
                Some(SessionState::Running | SessionState::Waiting | SessionState::Paused) => {
                    Ok(None)
                }
                Some(SessionState::Crashing) => Err(AppError::Precondition(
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
        let review = match self.active_review_for_session(&m.session).await {
            Ok(review) => review,
            Err(e) => return Reply::now(Err(e)),
        };
        let wait_active = review
            .as_ref()
            .is_some_and(|review| self.stops.contains_key(&review.goal));
        if wait_active
            && let Some(review) = &review
            && let Some(tx) = self.stops.get(&review.goal)
        {
            tx.send_replace(true);
        }
        let terminals = self.terminals.clone();
        let Some(review) = review else {
            return Reply::then(async move {
                let ended = terminals.end(&m.session, "cancelled").await;
                move |_: &mut GoalsServer| ended
            });
        };
        let (pool, inbox) = (self.pool.clone(), self.inbox.clone());
        Reply::then(async move {
            let result = super::group::finish::finish_stop(
                &pool,
                &terminals,
                &inbox,
                Some(review),
                wait_active,
                true,
            )
            .await;
            move |_: &mut GoalsServer| result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ANVIL-365 fact 11.
    #[test]
    fn the_review_brief_holds_the_plan_and_deviations() {
        let facts = [("1".to_owned(), "a.txt is there".to_owned())];
        let steps = [GoalStep {
            id: "1.1".into(),
            text: "Write a.txt".into(),
            verify: "test -f a.txt".into(),
            ..Default::default()
        }];
        let of = |plan: &str, deviations: &[&str]| {
            brief(&Brief {
                goal: "Two files",
                n: 1,
                worktree: "/w",
                base: "b0",
                head: "h1",
                facts: &facts,
                steps: &steps,
                conditions: &[],
                plan,
                deviations,
            })
        };
        let plan = "# Draft: group 1\n\n## Context\n\nOut of scope: b.txt.\n\n## Risks\n\n- **Decided:** plain text.\n";
        let whole = of(
            plan,
            &["Wrote a.md too.", "Skipped the look.\nIt was seen."],
        );
        let bare = of("", &[]);
        assert!(bare.contains("- 1: a.txt is there") && bare.contains("### 1.1 Write a.txt"));
        assert!(
            !bare.contains("group plan") && !bare.contains("Deviations"),
            "no empty section: {bare}"
        );
        // At the end, after everything the brief held before.
        assert_eq!(
            whole.strip_prefix(&bare),
            Some(
                format!(
                    "\n## The approved group plan\n\n<group_plan>\n{}\n</group_plan>\n\n\
                     ## Deviations recorded for the group\n\n- Wrote a.md too.\n- Skipped the look.\n  It was seen.\n",
                    plan.trim()
                )
                .as_str()
            ),
            "{whole}"
        );
    }

    #[test]
    fn pi_model_names_what_pi_runs() {
        let models = json!({ "providers": {
            "local": { "models": [{ "id": "fast" }, { "id": "both" }] },
            "far": { "models": [{ "id": "both" }, { "id": "org/big" }] },
        } });
        let default = json!({ "defaultProvider": "local", "defaultModel": "fast" });
        let of = |chosen: &str, settings: &Value| pi_model(chosen, settings, &models);
        assert_eq!(of("", &default), "local/fast", "pi's default");
        assert_eq!(of("local/fast", &default), "local/fast", "by name");
        assert_eq!(of("fast", &default), "local/fast", "by its bare id");
        assert_eq!(of("", &json!({ "defaultModel": "fast" })), "local/fast");
        assert_eq!(of("org/big", &default), "far/org/big", "an id with a slash");
        assert_eq!(of("both", &default), "both", "two providers have it");
        assert_eq!(of("new/one", &default), "new/one", "not listed");
        assert_eq!(of("", &json!({ "defaultProvider": "local" })), "");
        assert_eq!(of("", &Value::Null), "", "pi picks");
    }
}
