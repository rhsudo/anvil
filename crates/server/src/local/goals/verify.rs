//! A goal's verifier (goals/a-verifier-agent-per-goal-it-proves-each), in the likeness of Factree's
//! (`src/server/verify/`, MIT, factree-dev/factree at e00aed9): after the goal's last group closes, a fresh `verify`
//! session in the goal's worktree proves each of the goal's facts. It is fenced (cli_dirs.rs: it edits nothing) and
//! briefed by Anvil with the goal's facts and plan steps only, never a builder's notes, deviations, brief or transcript.

use super::*;
use crate::local::terminals::{StartSession, VERIFY};

/// The verifier's first words: its skill, the worktree, the goal's facts and every group's steps. Nothing a builder
/// wrote: no notes, deviations, corrections, brief.md or transcript.
pub(super) fn brief(goal: &Goal, groups: &[GoalGroup], facts: &[Value], worktree: &str) -> String {
    let mut out = format!(
        "Use the verifier skill. You verify the goal \"{}\" in its worktree {worktree}: prove each fact below from the \
         PR's CI result, the code and its tests, and record a verdict for every one. You change nothing.\n\n## Facts\n\n",
        goal.title
    );
    for f in facts {
        out += &format!(
            "- {}: {}\n",
            f["id"].as_str().unwrap_or_default(),
            f["text"].as_str().unwrap_or_default()
        );
    }
    out += "\n## The plan's steps\n";
    for g in groups {
        out += &format!("\n### Group {}: {}\n\n", g.n, g.title);
        for s in &g.steps {
            match s.verify.as_str() {
                "" => out += &format!("- {} {}\n", s.id, s.text),
                v => out += &format!("- {} {} — verify: `{v}`\n", s.id, s.text),
            }
        }
    }
    out
}

impl GoalsServer {
    /// What a verifier round needs: the goal's worktree (its last group's), the brief and the round's number. Refused
    /// for a goal with no accepted facts (nothing to prove) or a round already running.
    async fn prepare_verify(&self, goal_id: &str) -> Result<(String, String, i64), AppError> {
        let got = self.get(goal_id).await?;
        let goal = got.goal.as_option().cloned().unwrap_or_default();
        let facts = self.accepted_facts(goal_id).await?;
        if facts.is_empty() {
            return Err(AppError::Precondition(
                "This goal has no facts to verify.".into(),
            ));
        }
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM verify_rounds WHERE goal_id = ? AND ended_ms IS NULL)",
        )
        .bind(goal_id)
        .fetch_one(self.pool())
        .await?;
        if running {
            return Err(AppError::Precondition(
                "A verifier round of this goal is running already.".into(),
            ));
        }
        let worktrees: Vec<String> = sqlx::query_scalar(
            "SELECT worktree FROM goal_groups WHERE goal_id = ? AND worktree != '' ORDER BY n DESC",
        )
        .bind(goal_id)
        .fetch_all(self.pool())
        .await?;
        let worktree = worktrees
            .into_iter()
            .find(|w| std::path::Path::new(w).is_dir())
            .ok_or_else(|| AppError::Precondition("The goal has no worktree to verify.".into()))?;
        let n: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(n), 0) + 1 FROM verify_rounds WHERE goal_id = ?",
        )
        .bind(goal_id)
        .fetch_one(self.pool())
        .await?;
        let prompt = brief(&goal, &got.groups, &facts, &worktree);
        Ok((worktree, prompt, n))
    }

    /// Whether the goal has facts and a verifier has not approved them yet: its PR stays `WIP:`.
    pub(super) async fn unverified(&self, goal: &str) -> Result<bool, AppError> {
        if self.accepted_facts(goal).await?.is_empty() {
            return Ok(false);
        }
        let approved: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM verify_rounds WHERE goal_id = ? AND conclusion = 'approved')",
        )
        .bind(goal)
        .fetch_one(self.pool())
        .await?;
        Ok(!approved)
    }
}

impl HandleCall<goal::StartVerify> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartVerify,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartVerify> {
        let kind = match Kind::parse(&m.kind).filter(|k| *k != Kind::Shell) {
            Some(k) => k,
            None => {
                return Reply::now(Err(AppError::Invalid(format!(
                    "Verify with claude or pi, not {:?}.",
                    m.kind
                ))));
            }
        };
        let (worktree, prompt, n) = match self.prepare_verify(&m.goal_id).await {
            Ok(p) => p,
            Err(e) => return Reply::now(Err(e)),
        };
        let command = match self.terminals.command(kind).await {
            Ok(c) => c,
            Err(e) => return Reply::now(Err(e.into())),
        };
        let (pool, ledger, terminals, goal) = (
            self.pool.clone(),
            self.ledger.clone(),
            self.terminals.clone(),
            m.goal_id,
        );
        // The round is recorded first, so a second start is refused while the CLI starts.
        let claimed = async {
            let mut tx = crate::begin(&pool).await?;
            sqlx::query("INSERT INTO verify_rounds (goal_id, n, started_ms) VALUES (?, ?, ?)")
                .bind(&goal)
                .bind(n)
                .bind(now_ms())
                .execute(&mut *tx)
                .await?;
            let change = round_change(
                &goal,
                "verify_start",
                json!({ "round": n, "kind": kind.as_str() }),
            );
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            ledger.commit(tx).await
        };
        if let Err(e) = claimed.await {
            return Reply::now(Err(e));
        }
        Reply::then(async move {
            let started = async {
                let session = terminals
                    .start_session(StartSession {
                        kind: kind.as_str().to_owned(),
                        cwd: worktree,
                        prompt,
                        command,
                        size: (0, 0),
                        purpose: VERIFY.to_owned(),
                        issue_type: String::new(),
                        resume: String::new(),
                    })
                    .await?
                    .id;
                let mut tx = crate::begin(&pool).await?;
                sqlx::query("UPDATE verify_rounds SET session_id = ? WHERE goal_id = ? AND n = ?")
                    .bind(&session)
                    .bind(&goal)
                    .bind(n)
                    .execute(&mut *tx)
                    .await?;
                let change = Change {
                    subject: Subject::Goal,
                    id: &goal,
                    action: "verify",
                    from: Value::Null,
                    to: json!({ "round": n, "session": session, "kind": kind.as_str() }),
                };
                ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
                ledger.commit(tx).await?;
                Ok::<_, AppError>(session)
            }
            .await;
            // A round whose session never started ends at once, `stopped`, so the next start goes ahead; the start's
            // error is the one returned.
            let started = match started {
                Err(why) => match unstarted(&pool, &ledger, &goal, n, &why).await {
                    Ok(()) => Err(why),
                    Err(e) => Err(AppError::Precondition(format!(
                        "The verifier did not start ({why:?}), and its round could not be ended: {e:?}"
                    ))),
                },
                ok => ok,
            };
            move |_: &mut GoalsServer| started
        })
    }
}

/// A fact's verdict, as the verifier records it.
const VERDICTS: [&str; 3] = ["APPROVE", "REJECT", "INCOMPLETE"];

/// What a round needs from the store: its goal and number, the worktree, the repository on Forgejo (empty without
/// one), the head its review was recorded at (empty: not yet) and whether its CI there is recorded.
pub struct Round {
    goal: String,
    n: i64,
    worktree: String,
    repo: String,
    head: String,
    ci_known: bool,
}

/// verify_status: the round's review of the whole PR (the default branch to its head) and its CI at that head, run by
/// Anvil together, each recorded as soon as it is done: a call that returns while CI still runs keeps the review, so
/// the next call waits for CI only. Then the round as the verifier reads it.
pub async fn verify_status(
    goals: &Goals,
    ai: &crate::ai::review::AiReviews,
    pr: &crate::otp::Handle<crate::review::pr::PrActor>,
    session: &str,
) -> Result<String, AppError> {
    use super::group::finish;
    let round = goals.verify_round(session).await?;
    if !round.ci_known {
        let wt = round.worktree.as_str();
        let head = match round.head.as_str() {
            "" => crate::local::git_text(wt, &["rev-parse", "HEAD"]).await?,
            h => h.to_owned(),
        };
        let review = async {
            if !round.head.is_empty() {
                return Ok(());
            }
            let main = crate::local::default_branch(wt).await.ok_or_else(|| {
                AppError::Precondition("The worktree has no default branch to review from.".into())
            })?;
            let base = crate::local::git_text(wt, &["merge-base", &main, "HEAD"]).await?;
            let heads = finish::heads_of(wt, &base, &head).await?;
            let (key, started) = finish::review_at(ai, wt, &base, &heads, true).await?;
            // The AI run's findings alone, numbered as listed: a reader's own draft on the same review is not one.
            let (review, total) =
                finish::reviewed(ai, wt, &base, &heads, key, started, true).await?;
            let total = total as i64;
            goals
                .record_round(
                    session,
                    &round.goal,
                    round.n,
                    &head,
                    Some((review, total)),
                    None,
                )
                .await
        };
        let repo = (!round.repo.is_empty()).then(|| round.repo.clone());
        let (ci, reviewed) = tokio::join!(finish::ci_at(pr, repo, &head), review);
        let again = |e: AppError| match e {
            AppError::Precondition(m) => {
                AppError::Precondition(m.replace("finish_group", "verify_status").replace(
                    "Call verify_status again to run it again.",
                    "Call verify_status again.",
                ))
            }
            e => e,
        };
        reviewed.map_err(again)?;
        let (ci, red) = ci.map_err(again)?;
        let ci = json!({ "state": ci.as_str(), "red": red });
        goals
            .record_round(session, &round.goal, round.n, &head, None, Some(ci))
            .await?;
    }
    goals.verify_report(session).await
}

impl Goals {
    pub async fn verify_round(&self, session: &str) -> Result<Round, AppError> {
        let msg = goal::VerifyRound {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The round's review at `head`, or its CI there: whichever is given.
    async fn record_round(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        head: &str,
        review: Option<(String, i64)>,
        ci: Option<Value>,
    ) -> Result<(), AppError> {
        let msg = goal::RecordRound {
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
            head: head.to_owned(),
            review,
            ci,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader ended verifier session `session` (Close or Cancel): its round ends with it, `stopped`, so it
    /// neither blocks the goal's next round nor waits for a conclusion that cannot come.
    pub async fn stop_round(&self, session: &str, why: &str) -> Result<(), AppError> {
        let msg = goal::StopRound {
            session: session.to_owned(),
            why: why.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    pub async fn verify_report(&self, session: &str) -> Result<String, AppError> {
        let msg = goal::VerifyReport {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// record_fact: the verifier's verdict on one fact of the goal, replacing an earlier one.
    pub async fn record_fact(&self, session: &str, fact: &Value) -> Result<(), AppError> {
        let msg = goal::RecordFact {
            session: session.to_owned(),
            fact: fact.clone(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// record_finding_verdicts: the verifier's verdict on each of the round's review findings.
    pub async fn record_finding_verdicts(
        &self,
        session: &str,
        verdicts: &Value,
    ) -> Result<(), AppError> {
        let msg = goal::RecordFindingVerdicts {
            session: session.to_owned(),
            verdicts: verdicts.clone(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Forward: the goal's PR gets its approved text (no `WIP:`). Its URL; `None` when the goal has no PR.
    pub async fn ready_pr(&self, goal_id: &str) -> Result<Option<String>, AppError> {
        let msg = goal::ReadyPr {
            goal_id: goal_id.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Backward: the goal's last group runs again in its session (refused once its PR merged or closed).
    pub async fn reopen(&self, goal_id: &str, session: &str) -> Result<Reopened, AppError> {
        let msg = goal::Reopen {
            goal_id: goal_id.to_owned(),
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The PR watcher saw CI finish at `head`: a fresh round starts when the goal is being verified, no round runs,
    /// its last group is closed (a reopened one starts the next round at its own close), and either `head` is one the
    /// last round did not verify or CI went red after an approval. True when one started.
    pub async fn verify_on_ci(
        &self,
        goal_id: &str,
        head: &str,
        red: bool,
    ) -> Result<bool, AppError> {
        let msg = goal::Again {
            goal_id: goal_id.to_owned(),
            head: head.to_owned(),
            red,
        };
        let Some(kind) = self.server.send(msg).await.map_err(down)?? else {
            return Ok(false);
        };
        self.start_verify(goal_id, &kind).await.map(|_| true)
    }

    /// The reader's Verify again: a fresh round with the last group's CLI. Its session.
    pub async fn verify_again(&self, goal_id: &str) -> Result<String, AppError> {
        let msg = goal::ReaderVerify {
            goal_id: goal_id.to_owned(),
        };
        let kind = self.server.send(msg).await.map_err(down)??;
        self.start_verify(goal_id, &kind).await
    }

    /// The reader's Stop: the running round ends `stopped` and its session is cancelled.
    pub async fn stop_verify(&self, goal_id: &str) -> Result<(), AppError> {
        let msg = goal::StopVerify {
            goal_id: goal_id.to_owned(),
        };
        let session = self.server.send(msg).await.map_err(down)??;
        self.stop_round(&session, "the reader stopped it").await
    }

    /// verify_conclude: the round ends, approved or rejected, once the guard finds nothing missing.
    pub async fn conclude(&self, session: &str) -> Result<Concluded, AppError> {
        let msg = goal::Conclude {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }
}

/// The running round of a verifier session, as stored.
#[derive(sqlx::FromRow)]
struct RoundRow {
    goal_id: String,
    n: i64,
    head: String,
    /// JSON: state (green, red, none) and the red jobs; empty until recorded.
    ci: String,
    review: String,
    /// JSON: fact id → verdict, evidence, expected, got.
    facts: String,
    /// JSON: finding number → verdict, evidence.
    findings: String,
    findings_total: i64,
}

/// The finding verdicts a verifier gives (record_finding_verdicts); Confirmed and Partly are open: the builder fixes them.
const FINDING_VERDICTS: [&str; 4] = ["Confirmed", "Partly", "Not a bug", "Intended"];

/// What a round's record says, by the guard (no model): what is still missing for a conclusion, ids that are not the
/// goal's, and, once nothing is missing, whether it goes forward (every fact APPROVE, CI green or none, no open
/// finding) and the failures that send it back.
#[derive(Debug, Default, PartialEq)]
struct Assessment {
    missing: Vec<String>,
    unknown: Vec<String>,
    forward: bool,
    failures: Vec<String>,
}

/// The guard over a round: `facts` the goal's accepted facts (id, text), the rest as stored on the round.
fn assess(facts: &[Value], round: &RoundRow) -> Assessment {
    let verdicts: Value = serde_json::from_str(&round.facts).unwrap_or_else(|_| json!({}));
    let findings: Value = serde_json::from_str(&round.findings).unwrap_or_else(|_| json!({}));
    let ci: Value = serde_json::from_str(&round.ci).unwrap_or_default();
    let mut a = Assessment::default();
    let ids: Vec<&str> = facts.iter().filter_map(|f| f["id"].as_str()).collect();
    for (id, v) in verdicts.as_object().into_iter().flatten() {
        if !ids.contains(&id.as_str()) {
            a.unknown.push(format!("fact {id}"));
            continue;
        }
        match v["verdict"].as_str().unwrap_or_default() {
            "APPROVE" => {}
            "REJECT" => a.failures.push(format!(
                "Fact {id} is rejected: expected {}; got {}. Evidence: {}",
                v["expected"].as_str().unwrap_or_default(),
                v["got"].as_str().unwrap_or_default(),
                v["evidence"].as_str().unwrap_or_default()
            )),
            other => a.failures.push(format!(
                "Fact {id} is {other}: {}",
                v["evidence"].as_str().unwrap_or_default()
            )),
        }
    }
    for id in &ids {
        if verdicts[*id]["verdict"].as_str().is_none() {
            a.missing.push(format!("fact {id}"));
        }
    }
    match ci["state"].as_str() {
        None => a.missing.push("CI at the round's head".to_owned()),
        Some("red") => a.failures.push(format!(
            "CI is red at {}:\n{}",
            round.head,
            ci["red"].as_str().unwrap_or_default().trim_end()
        )),
        Some(_) => {}
    }
    for (k, _) in findings.as_object().into_iter().flatten() {
        if !k
            .parse::<i64>()
            .is_ok_and(|f| (1..=round.findings_total).contains(&f))
        {
            a.unknown.push(format!("finding {k}"));
        }
    }
    for f in 1..=round.findings_total {
        let v = &findings[f.to_string()];
        match v["verdict"].as_str() {
            None => a.missing.push(format!("finding {f}")),
            Some(verdict @ ("Confirmed" | "Partly")) => a.failures.push(format!(
                "Finding {f} of the review is {verdict}: {}",
                v["evidence"].as_str().unwrap_or_default()
            )),
            Some(_) => {}
        }
    }
    a.forward = a.missing.is_empty() && a.unknown.is_empty() && a.failures.is_empty();
    a
}

impl GoalsServer {
    /// The running round `session` verifies.
    async fn round_of(&self, session: &str) -> Result<RoundRow, AppError> {
        sqlx::query_as(
            "SELECT goal_id, n, head, ci, review, facts, findings, findings_total FROM verify_rounds \
             WHERE session_id = ? AND ended_ms IS NULL",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| AppError::Precondition("This session verifies no running round.".into()))
    }
}

/// A change to one of a goal's verifier rounds, for the ledger.
fn round_change<'a>(goal: &'a str, action: &'a str, to: Value) -> Change<'a> {
    Change {
        subject: Subject::Goal,
        id: goal,
        action,
        from: Value::Null,
        to,
    }
}

/// Round `n`, whose session did not start, ends `stopped`, with why.
async fn unstarted(
    pool: &SqlitePool,
    ledger: &Ledger,
    goal: &str,
    n: i64,
    why: &AppError,
) -> Result<(), AppError> {
    let mut tx = crate::begin(pool).await?;
    sqlx::query(
        "UPDATE verify_rounds SET ended_ms = ?, conclusion = 'stopped' WHERE goal_id = ? AND n = ?",
    )
    .bind(now_ms())
    .bind(goal)
    .bind(n)
    .execute(&mut *tx)
    .await?;
    let to = json!({ "round": n, "conclusion": "stopped", "why": format!("its session did not start: {why:?}") });
    ledger::record(
        &mut tx,
        &Actor::System("anvil"),
        round_change(goal, "verify_end", to),
    )
    .await?;
    ledger.commit(tx).await
}

/// A round row for the goal page: n, session, head, ci, review, facts, findings, started, ended, conclusion, and how
/// many findings the review listed.
type PageRow = (
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    String,
    i64,
);

impl GoalsServer {
    /// The goal's verifier rounds, oldest first, for its page.
    pub(super) async fn verify_rounds(&self, goal: &str) -> Result<Vec<VerifyRound>, AppError> {
        let rows: Vec<PageRow> = sqlx::query_as(
            "SELECT n, session_id, head, ci, review, facts, findings, started_ms, ended_ms, conclusion, \
             findings_total FROM verify_rounds WHERE goal_id = ? ORDER BY n",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    n,
                    session_id,
                    head,
                    ci,
                    review,
                    facts,
                    findings,
                    started_ms,
                    ended,
                    conclusion,
                    findings_total,
                )| {
                    let ci: Value = serde_json::from_str(&ci).unwrap_or_default();
                    let facts: Value = serde_json::from_str(&facts).unwrap_or_default();
                    let findings: Value = serde_json::from_str(&findings).unwrap_or_default();
                    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
                    VerifyRound {
                        n: n as i32,
                        session_id,
                        head,
                        ci: text(&ci, "state"),
                        ci_red: text(&ci, "red"),
                        review,
                        facts: facts
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(id, v)| crate::proto::anvil::v1::FactVerdict {
                                fact_id: id.clone(),
                                verdict: text(v, "verdict"),
                                evidence: text(v, "evidence"),
                                expected: text(v, "expected"),
                                got: text(v, "got"),
                                ..Default::default()
                            })
                            .collect(),
                        finding_verdicts: (1..=findings_total)
                            .filter_map(|f| {
                                let v = &findings[f.to_string()];
                                v["verdict"].as_str()?;
                                Some(crate::proto::anvil::v1::FindingVerdict {
                                    finding: f as u32,
                                    verdict: text(v, "verdict"),
                                    evidence: text(v, "evidence"),
                                    ..Default::default()
                                })
                            })
                            .collect(),
                        findings_total: findings_total as u32,
                        started_ms,
                        ended_ms: ended.unwrap_or_default(),
                        conclusion,
                        ..Default::default()
                    }
                },
            )
            .collect())
    }
}

impl HandleCall<goal::StopRound> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StopRound,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StopRound> {
        let done = async {
            let mut tx = crate::begin(self.pool()).await?;
            let open: Option<(String, i64)> = sqlx::query_as(
                "SELECT goal_id, n FROM verify_rounds WHERE session_id = ? AND ended_ms IS NULL",
            )
            .bind(&m.session)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((goal, n)) = open else {
                return Ok(());
            };
            sqlx::query(
                "UPDATE verify_rounds SET ended_ms = ?, conclusion = 'stopped' WHERE goal_id = ? AND n = ?",
            )
            .bind(now_ms())
            .bind(&goal)
            .bind(n)
            .execute(&mut *tx)
            .await?;
            let change = Change {
                subject: Subject::Goal,
                id: &goal,
                action: "verify_end",
                from: Value::Null,
                to: json!({ "round": n, "session": m.session, "conclusion": "stopped", "why": m.why }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
            self.ledger.commit(tx).await
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::VerifyRound> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::VerifyRound,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::VerifyRound> {
        let got = async {
            let RoundRow {
                goal_id: goal,
                n,
                head,
                ci,
                ..
            } = self.round_of(&m.session).await?;
            let worktree: String = sqlx::query_scalar("SELECT cwd FROM terminals WHERE id = ?")
                .bind(&m.session)
                .fetch_one(self.pool())
                .await?;
            let cwd = self.row(&goal).await?.6;
            let repo = crate::local::issues::repo_of(self.pool(), &cwd).await;
            Ok(Round {
                goal,
                n,
                worktree,
                repo,
                head,
                ci_known: !ci.is_empty(),
            })
        };
        Reply::now(got.await)
    }
}

impl HandleCall<goal::RecordRound> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordRound,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordRound> {
        // Each part is written once: a second call that raced the first changes nothing and records nothing.
        let done = async {
            let mut tx = crate::begin(self.pool()).await?;
            let (written, action, to) = match (&m.review, &m.ci) {
                (Some((review, total)), _) => (
                    sqlx::query(
                        "UPDATE verify_rounds SET head = ?, review = ?, findings_total = ? \
                         WHERE goal_id = ? AND n = ? AND head = ''",
                    )
                    .bind(&m.head)
                    .bind(review)
                    .bind(total)
                    .bind(&m.goal)
                    .bind(m.n)
                    .execute(&mut *tx)
                    .await?,
                    "verify_review",
                    json!({ "round": m.n, "head": m.head, "review": review, "findings": total }),
                ),
                (None, Some(ci)) => (
                    sqlx::query(
                        "UPDATE verify_rounds SET ci = ? WHERE goal_id = ? AND n = ? AND head = ? AND ci = ''",
                    )
                    .bind(ci.to_string())
                    .bind(&m.goal)
                    .bind(m.n)
                    .bind(&m.head)
                    .execute(&mut *tx)
                    .await?,
                    "verify_ci",
                    json!({ "round": m.n, "head": m.head, "ci": ci }),
                ),
                (None, None) => return Ok(()),
            };
            if written.rows_affected() == 0 {
                return Ok(());
            }
            let actor = Actor::Session(m.session.clone());
            ledger::record(&mut tx, &actor, round_change(&m.goal, action, to)).await?;
            self.ledger.commit(tx).await
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::RecordFact> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordFact,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordFact> {
        let done = async {
            let RoundRow {
                goal_id: goal,
                n,
                facts,
                ..
            } = self.round_of(&m.session).await?;
            let field = |k: &str| m.fact[k].as_str().unwrap_or_default().trim().to_owned();
            let (id, verdict, evidence) = (field("id"), field("verdict"), field("evidence"));
            let known: Vec<String> = self
                .accepted_facts(&goal)
                .await?
                .iter()
                .filter_map(|f| f["id"].as_str().map(str::to_owned))
                .collect();
            if !known.contains(&id) {
                return Err(AppError::Invalid(format!(
                    "No fact {id:?} in this goal: its facts are {}.",
                    known.join(", ")
                )));
            }
            if !VERDICTS.contains(&verdict.as_str()) {
                return Err(AppError::Invalid(format!(
                    "A verdict is APPROVE, REJECT or INCOMPLETE, not {verdict:?}."
                )));
            }
            if evidence.is_empty() {
                return Err(AppError::Invalid("A verdict needs its evidence.".into()));
            }
            let (expected, got) = (field("expected"), field("got"));
            if verdict == "REJECT" && (expected.is_empty() || got.is_empty()) {
                return Err(AppError::Invalid(
                    "A REJECT says what you expected and what you got.".into(),
                ));
            }
            let mut facts: Value = serde_json::from_str(&facts).unwrap_or_else(|_| json!({}));
            let entry = json!({ "verdict": verdict, "evidence": evidence, "expected": expected, "got": got });
            facts[&id] = entry.clone();
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query("UPDATE verify_rounds SET facts = ? WHERE goal_id = ? AND n = ?")
                .bind(facts.to_string())
                .bind(&goal)
                .bind(n)
                .execute(&mut *tx)
                .await?;
            let mut to = entry;
            to["round"] = json!(n);
            to["fact"] = json!(id);
            let actor = Actor::Session(m.session.clone());
            ledger::record(&mut tx, &actor, round_change(&goal, "verify_fact", to)).await?;
            self.ledger.commit(tx).await
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::RecordFindingVerdicts> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordFindingVerdicts,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordFindingVerdicts> {
        let done = async {
            let round = self.round_of(&m.session).await?;
            if round.head.is_empty() {
                return Err(AppError::Precondition(
                    "The round's review has not run yet: call verify_status first.".into(),
                ));
            }
            if round.findings_total == 0 {
                return Err(AppError::Precondition(
                    "The review found nothing: there are no findings to judge.".into(),
                ));
            }
            let given = m
                .verdicts
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    AppError::Invalid(
                        "Give `verdicts`: one entry per finding (finding, verdict, evidence)."
                            .into(),
                    )
                })?;
            let mut findings: Value =
                serde_json::from_str(&round.findings).unwrap_or_else(|_| json!({}));
            for v in given {
                let finding = v["finding"].as_i64().unwrap_or_default();
                if !(1..=round.findings_total).contains(&finding) {
                    return Err(AppError::Invalid(format!(
                        "No finding {} in this round's review: its findings are 1 to {}, in the order it lists them.",
                        v["finding"], round.findings_total
                    )));
                }
                let verdict = v["verdict"].as_str().unwrap_or_default();
                if !FINDING_VERDICTS.contains(&verdict) {
                    return Err(AppError::Invalid(format!(
                        "Finding {finding}: a verdict is Confirmed, Partly, Not a bug or Intended, not {verdict:?}."
                    )));
                }
                let evidence = v["evidence"].as_str().unwrap_or_default().trim();
                if evidence.is_empty() {
                    return Err(AppError::Invalid(format!(
                        "Finding {finding}: a verdict needs its evidence."
                    )));
                }
                findings[finding.to_string()] = json!({ "verdict": verdict, "evidence": evidence });
            }
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query("UPDATE verify_rounds SET findings = ? WHERE goal_id = ? AND n = ?")
                .bind(findings.to_string())
                .bind(&round.goal_id)
                .bind(round.n)
                .execute(&mut *tx)
                .await?;
            let to = json!({ "round": round.n, "verdicts": given });
            let actor = Actor::Session(m.session.clone());
            ledger::record(
                &mut tx,
                &actor,
                round_change(&round.goal_id, "verify_findings", to),
            )
            .await?;
            self.ledger.commit(tx).await
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::VerifyReport> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::VerifyReport,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::VerifyReport> {
        let done = async {
            let round = self.round_of(&m.session).await?;
            let facts = self.accepted_facts(&round.goal_id).await?;
            let ci: Value = serde_json::from_str(&round.ci).unwrap_or_default();
            let verdicts: Value = serde_json::from_str(&round.facts).unwrap_or_else(|_| json!({}));
            let findings: Value =
                serde_json::from_str(&round.findings).unwrap_or_else(|_| json!({}));
            let mut out = format!(
                "Round {} at {}.\n\nCI: {}\n",
                round.n,
                round.head,
                ci["state"].as_str().unwrap_or("unknown")
            );
            if let Some(red) = ci["red"].as_str().filter(|r| !r.is_empty()) {
                out += &format!("{red}\n");
            }
            out += "\n## Facts\n\n";
            for f in &facts {
                let id = f["id"].as_str().unwrap_or_default();
                let v = &verdicts[id];
                out += &match v["verdict"].as_str() {
                    Some(verdict) => format!(
                        "- {id}: {verdict} — {}\n",
                        v["evidence"].as_str().unwrap_or_default()
                    ),
                    None => format!(
                        "- {id}: no verdict yet — {}\n",
                        f["text"].as_str().unwrap_or_default()
                    ),
                };
            }
            out += "\n## Review of the whole PR\n\n";
            if round.findings_total == 0 {
                out += "It found nothing.\n";
            } else {
                out += &format!(
                    "{}\n\nIts {} finding(s) are numbered 1 to {} in the order listed above.\n\n### Your verdicts\n\n",
                    round.review, round.findings_total, round.findings_total
                );
                for f in 1..=round.findings_total {
                    let v = &findings[f.to_string()];
                    out += &match v["verdict"].as_str() {
                        Some(verdict) => format!(
                            "{f}. {verdict} — {}\n",
                            v["evidence"].as_str().unwrap_or_default()
                        ),
                        None => format!("{f}. no verdict yet\n"),
                    };
                }
            }
            let a = assess(&facts, &round);
            out += &match (a.missing.as_slice(), a.unknown.as_slice()) {
                ([], []) => {
                    "\nEvery fact and finding has a verdict: call verify_conclude.".to_owned()
                }
                (missing, unknown) => {
                    let mut left = vec![];
                    if !missing.is_empty() {
                        left.push(format!("Still to record: {}.", missing.join(", ")));
                    }
                    if !unknown.is_empty() {
                        left.push(format!("Not the goal's: {}.", unknown.join(", ")));
                    }
                    format!("\n{}", left.join(" "))
                }
            };
            Ok(out)
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::Conclude> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::Conclude,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::Conclude> {
        let done = async {
            let round = self.round_of(&m.session).await?;
            let facts = self.accepted_facts(&round.goal_id).await?;
            let a = assess(&facts, &round);
            if !a.missing.is_empty() || !a.unknown.is_empty() {
                let mut why = vec![];
                if !a.missing.is_empty() {
                    why.push(format!("still to record: {}", a.missing.join(", ")));
                }
                if !a.unknown.is_empty() {
                    why.push(format!("not the goal's: {}", a.unknown.join(", ")));
                }
                return Err(AppError::Precondition(format!(
                    "refused: the round cannot conclude yet ({}). Call verify_status for the round.",
                    why.join("; ")
                )));
            }
            let held = if a.forward {
                None
            } else {
                self.limit(&round).await?
            };
            let conclusion = match (a.forward, &held) {
                (true, _) => "approved",
                (false, None) => "rejected",
                (false, Some(_)) => "held",
            };
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query(
                "UPDATE verify_rounds SET ended_ms = ?, conclusion = ? WHERE goal_id = ? AND n = ? AND ended_ms IS NULL",
            )
            .bind(now_ms())
            .bind(conclusion)
            .bind(&round.goal_id)
            .bind(round.n)
            .execute(&mut *tx)
            .await?;
            let to = json!({ "round": round.n, "conclusion": conclusion, "failures": a.failures, "held": held });
            let actor = Actor::Session(m.session.clone());
            ledger::record(
                &mut tx,
                &actor,
                round_change(&round.goal_id, "verify_end", to),
            )
            .await?;
            self.ledger.commit(tx).await?;
            Ok(Concluded {
                goal: round.goal_id,
                n: round.n,
                forward: a.forward,
                held,
                review: if a.failures.iter().any(|f| f.starts_with("Finding ")) {
                    round.review
                } else {
                    String::new()
                },
                failures: a.failures,
            })
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::ReadyPr> for GoalsServer {
    async fn handle_call(&mut self, m: goal::ReadyPr, _: &Ctx<Self>) -> Reply<Self, goal::ReadyPr> {
        let prepared = async {
            let last: Option<(i64, i64, String)> = sqlx::query_as(
                "SELECT n, pr_number, pr_url FROM goal_groups WHERE goal_id = ? AND pr_number IS NOT NULL \
                 ORDER BY n DESC LIMIT 1",
            )
            .bind(&m.goal_id)
            .fetch_optional(self.pool())
            .await?;
            let Some((n, number, url)) = last else {
                return Ok(None);
            };
            // Approved now, so the text has no `WIP:`.
            let pr = self.pr_text(&m.goal_id, n).await?;
            let cwd = self.row(&m.goal_id).await?.6;
            let repo = crate::local::issues::repo_of(self.pool(), &cwd).await;
            Ok::<_, AppError>(Some((number, url, pr, repo)))
        };
        let (number, url, pr, repo) = match prepared.await {
            Ok(Some(p)) => p,
            Ok(None) => return Reply::now(Ok(None)),
            Err(e) => return Reply::now(Err(e)),
        };
        let (pool, ledger, goal) = (self.pool.clone(), self.ledger.clone(), m.goal_id);
        Reply::then(async move {
            let done = async {
                let forgejo = crate::review::pr::client(&pool).await?;
                let edit = serde_json::from_value(json!({ "title": pr.title, "body": pr.body }))
                    .expect("an EditPullRequestOption");
                crate::forgejo::host::write_pull(
                    &forgejo,
                    &repo,
                    number as u64,
                    crate::forgejo::host::PrWrite::Edit(Box::new(edit)),
                )
                .await
                .map_err(|e| {
                    AppError::Precondition(format!("Forgejo refused the PR's ready title: {e}"))
                })?;
                let mut tx = crate::begin(&pool).await?;
                let to = json!({ "pr": number, "url": url, "title": pr.title });
                ledger::record(
                    &mut tx,
                    &Actor::System("anvil"),
                    round_change(&goal, "verify_ready", to),
                )
                .await?;
                ledger.commit(tx).await?;
                Ok(Some(url))
            }
            .await;
            move |_: &mut GoalsServer| done
        })
    }
}

/// A round's conclusion: forward (approved) or back, with what failed.
pub struct Concluded {
    pub goal: String,
    pub n: i64,
    pub forward: bool,
    /// The loop's limit stopped it (why): no group reopens and no session starts; the reader decides.
    pub held: Option<String>,
    pub failures: Vec<String>,
    /// The round's review when a Confirmed or Partly finding failed it ('' otherwise): its findings, numbered in order.
    pub review: String,
}

/// The group a rejected round reopened: it runs again, in its session.
pub struct Reopened {
    pub n: i64,
    pub session: String,
}

/// Rejected rounds in a row, this one included, that stop the loop.
const BACKWARD_LIMIT: usize = 3;

impl GoalsServer {
    /// Whether rejecting `round` stops the loop, and why: a fact the last rejected round found INCOMPLETE is INCOMPLETE
    /// again on this fresh rerun, or this is the third rejected round in a row (an approval or an earlier stop resets
    /// the count; a stopped round neither counts nor resets).
    async fn limit(&self, round: &RoundRow) -> Result<Option<String>, AppError> {
        let earlier: Vec<(String, String)> = sqlx::query_as(
            "SELECT conclusion, facts FROM verify_rounds WHERE goal_id = ? AND n < ? AND conclusion != 'stopped' \
             ORDER BY n DESC",
        )
        .bind(&round.goal_id)
        .bind(round.n)
        .fetch_all(self.pool())
        .await?;
        let incomplete = |facts: &str| -> Vec<String> {
            let v: Value = serde_json::from_str(facts).unwrap_or_default();
            let mut ids: Vec<String> = v
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, f)| f["verdict"] == "INCOMPLETE")
                .map(|(id, _)| id.clone())
                .collect();
            ids.sort();
            ids
        };
        if let Some((_, facts)) = earlier.first().filter(|(c, _)| c == "rejected") {
            let before = incomplete(facts);
            let again: Vec<String> = incomplete(&round.facts)
                .into_iter()
                .filter(|id| before.contains(id))
                .collect();
            if !again.is_empty() {
                return Ok(Some(format!(
                    "fact {} came back INCOMPLETE on a fresh rerun",
                    again.join(", ")
                )));
            }
        }
        let backward = 1 + earlier.iter().take_while(|(c, _)| c == "rejected").count();
        Ok((backward >= BACKWARD_LIMIT)
            .then(|| format!("this is rejected round {backward} in a row")))
    }
}

impl HandleCall<goal::Again> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Again, _: &Ctx<Self>) -> Reply<Self, goal::Again> {
        let done = async {
            let last: Option<(String, String, Option<i64>)> = sqlx::query_as(
                "SELECT head, conclusion, ended_ms FROM verify_rounds WHERE goal_id = ? ORDER BY n DESC LIMIT 1",
            )
            .bind(&m.goal_id)
            .fetch_optional(self.pool())
            .await?;
            // Never verified (its groups still build), or a round runs.
            let Some((head, conclusion, Some(_))) = last else {
                return Ok(None);
            };
            if head == m.head && !(m.red && conclusion == "approved") {
                return Ok(None);
            }
            // The last group's CLI, as at its close.
            let group: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT gg.state, t.kind FROM goal_groups gg LEFT JOIN terminals t ON t.id = gg.session_id \
                 WHERE gg.goal_id = ? AND gg.state != 'carried' ORDER BY gg.n DESC LIMIT 1",
            )
            .bind(&m.goal_id)
            .fetch_optional(self.pool())
            .await?;
            Ok(match group {
                Some((state, Some(kind))) if state == "closed" => Some(kind),
                _ => None,
            })
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::ReaderVerify> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ReaderVerify,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ReaderVerify> {
        let done = async {
            let running: Option<i64> = sqlx::query_scalar(
                "SELECT n FROM goal_groups WHERE goal_id = ? AND state = 'running' ORDER BY n LIMIT 1",
            )
            .bind(&m.goal_id)
            .fetch_optional(self.pool())
            .await?;
            if let Some(n) = running {
                return Err(AppError::Precondition(format!(
                    "Group {n} is running: verify again once it closes."
                )));
            }
            let round: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM verify_rounds WHERE goal_id = ? AND ended_ms IS NULL)",
            )
            .bind(&m.goal_id)
            .fetch_one(self.pool())
            .await?;
            if round {
                return Err(AppError::Precondition(
                    "A verifier round of this goal is running already.".into(),
                ));
            }
            // The last group's CLI, as at its close; the goal's when that session is gone.
            let kind: Option<String> = sqlx::query_scalar(
                "SELECT COALESCE(t.kind, g.kind) FROM goals g LEFT JOIN goal_groups gg ON gg.goal_id = g.id \
                 AND gg.state != 'carried' LEFT JOIN terminals t ON t.id = gg.session_id WHERE g.id = ? \
                 ORDER BY gg.n DESC LIMIT 1",
            )
            .bind(&m.goal_id)
            .fetch_optional(self.pool())
            .await?;
            kind.ok_or_else(|| AppError::Invalid("No such goal.".into()))
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::StopVerify> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StopVerify,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StopVerify> {
        let session: Result<Option<String>, sqlx::Error> = sqlx::query_scalar(
            "SELECT session_id FROM verify_rounds WHERE goal_id = ? AND ended_ms IS NULL",
        )
        .bind(&m.goal_id)
        .fetch_optional(self.pool())
        .await;
        let session = match session {
            Err(e) => return Reply::now(Err(e.into())),
            Ok(None) => {
                return Reply::now(Err(AppError::Precondition(
                    "No verifier round of this goal is running.".into(),
                )));
            }
            Ok(Some(s)) if s.is_empty() => {
                return Reply::now(Err(AppError::Precondition(
                    "The verifier is starting: stop it in a moment.".into(),
                )));
            }
            Ok(Some(s)) => s,
        };
        // Its session ends first (as the terminal's Cancel does); the caller then ends the round.
        let terminals = self.terminals.clone();
        Reply::then(async move {
            let ended = terminals.end(&session, "cancelled").await.map(|()| session);
            move |_: &mut GoalsServer| ended
        })
    }
}

impl HandleCall<goal::Reopen> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Reopen, _: &Ctx<Self>) -> Reply<Self, goal::Reopen> {
        let done = async {
            // The last group: every other one is closed, done or carried once a verifier runs.
            let last: Option<(i64, String, String, Option<i64>, String)> = sqlx::query_as(
                "SELECT n, state, session_id, pr_number, pr_url FROM goal_groups WHERE goal_id = ? \
                 AND state != 'carried' ORDER BY n DESC LIMIT 1",
            )
            .bind(&m.goal_id)
            .fetch_optional(self.pool())
            .await?;
            let Some((n, state, session, number, url)) = last else {
                return Err(AppError::Precondition(
                    "The goal has no group to reopen.".into(),
                ));
            };
            // A merged PR made the group done; a PR closed without a merge lost its number but kept its url.
            if state == "done" {
                return Err(AppError::Precondition(format!(
                    "The goal's pull request has merged: group {n} is done and is not reopened."
                )));
            }
            if number.is_none() && !url.is_empty() {
                return Err(AppError::Precondition(format!(
                    "The goal's pull request {url} was closed without a merge: group {n} is not reopened."
                )));
            }
            if state != "closed" {
                return Err(AppError::Precondition(format!(
                    "Group {n} is {state}, not closed: there is nothing to reopen."
                )));
            }
            // finish_group runs again before its Close (its review is kept, so the run is a retest: CI only).
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query(
                "UPDATE goal_groups SET state = 'running', finished_head = '', finishing = '' \
                 WHERE goal_id = ? AND n = ? AND state = 'closed'",
            )
            .bind(&m.goal_id)
            .bind(n)
            .execute(&mut *tx)
            .await?;
            let change = super::group::group_change(
                &m.goal_id,
                n,
                "group",
                json!({ "state": "closed" }),
                json!({ "state": "running", "by": "verifier" }),
            );
            ledger::record(&mut tx, &Actor::Session(m.session.clone()), change).await?;
            self.ledger.commit(tx).await?;
            Ok(Reopened { n, session })
        };
        Reply::now(done.await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(facts: Value, ci: &str, total: i64, findings: Value) -> RoundRow {
        RoundRow {
            goal_id: "g".into(),
            n: 1,
            head: "abc".into(),
            ci: if ci.is_empty() {
                String::new()
            } else {
                json!({ "state": ci, "red": "- ci: failed (job_log job 7)\n" }).to_string()
            },
            review: String::new(),
            facts: facts.to_string(),
            findings: findings.to_string(),
            findings_total: total,
        }
    }

    /// A verdict on a fact the goal no longer has (its facts changed), or on a finding the review didn't list, is
    /// named, and the round cannot conclude on it.
    #[test]
    fn verdicts_on_ids_the_goal_or_review_lacks_are_named() {
        let facts = vec![json!({ "id": "1" })];
        let a = assess(
            &facts,
            &round(
                json!({ "1": { "verdict": "APPROVE" }, "7": { "verdict": "APPROVE" } }),
                "green",
                1,
                json!({ "1": { "verdict": "Intended" }, "3": { "verdict": "Intended" } }),
            ),
        );
        assert_eq!(a.unknown, ["fact 7", "finding 3"]);
        assert!(a.missing.is_empty() && !a.forward);
    }

    /// Forward only on every fact APPROVE, CI green or none, and no open finding; an INCOMPLETE or red CI is a failure.
    #[test]
    fn forward_needs_every_fact_approved_ci_not_red_and_no_open_finding() {
        let facts = vec![json!({ "id": "1" }), json!({ "id": "2" })];
        let approved = json!({ "1": { "verdict": "APPROVE" }, "2": { "verdict": "APPROVE" } });
        assert!(assess(&facts, &round(approved.clone(), "none", 0, json!({}))).forward);
        let red = assess(&facts, &round(approved.clone(), "red", 0, json!({})));
        assert_eq!(
            red.failures,
            ["CI is red at abc:\n- ci: failed (job_log job 7)"]
        );
        let incomplete = json!({ "1": { "verdict": "APPROVE" }, "2": { "verdict": "INCOMPLETE", "evidence": "no spec" } });
        let a = assess(&facts, &round(incomplete, "green", 0, json!({})));
        assert_eq!(a.failures, ["Fact 2 is INCOMPLETE: no spec"]);
        let unknown_ci = assess(&facts, &round(approved, "", 0, json!({})));
        assert_eq!(unknown_ci.missing, ["CI at the round's head"]);
    }
}
