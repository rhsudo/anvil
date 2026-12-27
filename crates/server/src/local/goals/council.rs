//! The plan council (docs/goal-spec-workflow.md): once per goal, a read-only session tries to break the goal plan
//! before the reader sees it. `propose_plan` starts it and answers the work session with its challenges, like a
//! refusal; proposed again with a resolution for each, the plan goes to the reader with both. The council never holds
//! the plan: one that ends without a report (stopped, crashing, out of nudges, its model silent after two retries, past the
//! review time limit, or never started) sends it on marked so. That is read from the council's session, never stored.

use super::*;
use crate::local::terminals::SessionState;
use std::path::Path;

/// The goal's council, as its `council` stage keeps it (one row per goal).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Council {
    /// Its session; empty when it could not start.
    pub(super) council: String,
    pub(super) started_ms: i64,
    /// `None` until it reports.
    pub(super) challenges: Option<Vec<Challenge>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Challenge {
    id: String,
    text: String,
    /// The work session's answer; empty until it gives one.
    resolution: String,
}

/// The work session's answer to one challenge, as `propose_plan` takes it.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Resolution {
    pub id: String,
    pub resolution: String,
}

impl Council {
    /// The stage's text on the goal page.
    fn markdown(&self) -> String {
        match &self.challenges {
            None => "The council has not reported.".into(),
            Some(c) if c.is_empty() => "No challenges.".into(),
            Some(c) => c
                .iter()
                .map(|c| {
                    let answer = match c.resolution.as_str() {
                        "" => "not resolved yet",
                        r => r,
                    };
                    format!(
                        "- **{}.** {}\n\n  **Resolution:** {}\n",
                        c.id,
                        indented(&c.text),
                        indented(answer)
                    )
                })
                .collect(),
        }
    }

    /// What the plan card shows of it.
    pub(super) fn card(&self) -> Value {
        json!({
            "reported": self.challenges.is_some(),
            "challenges": self.challenges.as_deref().unwrap_or_default(),
        })
    }

    /// Its challenges, and how many have no resolution; `None` until it reports.
    pub(super) fn counts(&self) -> Option<(usize, usize)> {
        let all = self.challenges.as_ref()?;
        let open = all.iter().filter(|c| c.resolution.is_empty()).count();
        Some((all.len(), open))
    }

    /// Takes the work session's `answers`; refused, naming each, while a challenge has none.
    fn resolve(&mut self, answers: &[Resolution]) -> Result<(), AppError> {
        let challenges = self.challenges.as_deref_mut().unwrap_or_default();
        for a in answers {
            let Some(c) = challenges.iter_mut().find(|c| c.id == a.id.trim()) else {
                return Err(AppError::Invalid(format!(
                    "`resolutions`: the plan council has no challenge {:?}.",
                    a.id
                )));
            };
            a.resolution.trim().clone_into(&mut c.resolution);
        }
        let open: String = challenges
            .iter()
            .filter(|c| c.resolution.is_empty())
            .map(|c| format!("\n- {}: {}", c.id, indented(&c.text)))
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        Err(AppError::Invalid(format!(
            "challenged: the plan council read the plan before the reader does. Check each challenge against the code \
             and revise the plan where it is right. Then call propose_plan again with the plan and `resolutions`, one \
             for every challenge of the council: its `id` and a `resolution` (what you changed, or why the plan \
             stands). The reader sees both.\n\nWithout a resolution:\n{open}"
        )))
    }
}

/// `text` as a list item's continuation.
fn indented(text: &str) -> String {
    text.trim().replace('\n', "\n  ")
}

/// The council's first words: its skill, the issues the goal does, the accepted facts with their tests, and the plan.
fn brief(goal: &str, worktree: &str, issues: &[String], facts: &[Value], plan: &str) -> String {
    let mut out = format!(
        "Use the council skill. You are the plan council of the goal \"{goal}\", in its worktree {worktree}: read its \
         plan against the code and try to break it. Report once with record_council. You change nothing and run no \
         build or test.\n\n"
    );
    if !issues.is_empty() {
        out += &format!(
            "The goal does the whole of {}: read {} with issue_history.\n\n",
            issues.join(", "),
            if issues.len() == 1 { "it" } else { "each" }
        );
    }
    out += "## The accepted facts\n\n";
    for f in facts {
        let of = |k: &str| f[k].as_str().unwrap_or_default();
        out += &format!("- {}: {} Test: {}\n", of("id"), of("text"), of("test"));
    }
    // Tagged: the plan has headings of its own.
    out + &format!(
        "\n## The goal plan\n\n<goal_plan>\n{}\n</goal_plan>\n",
        plan.trim()
    )
}

impl GoalsServer {
    pub(super) async fn council(&self, goal: &str) -> Result<Option<Council>, AppError> {
        self.latest(goal, "council")
            .await?
            .map(|(_, json)| serde_json::from_value(json))
            .transpose()
            .map_err(|e| {
                AppError::Precondition(format!("Goal {goal}'s council is stored wrongly: {e}"))
            })
    }

    /// Keeps the goal's council as it is now, with its ledger event.
    async fn keep_council(
        &self,
        goal: &str,
        council: &Council,
        action: &'static str,
        by: &Actor,
    ) -> Result<(), AppError> {
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action,
            from: Value::Null,
            to: serde_json::to_value(council).expect("serializes"),
        };
        let mut tx = crate::begin(self.pool()).await?;
        self.keep_stage(&mut tx, "council", 1, &council.markdown(), change, by)
            .await?;
        self.ledger.commit(tx).await
    }

    /// Keeps row `n` of a goal's `stage` as it is now, with its ledger event: `change` names the goal and holds the
    /// row's json.
    pub(super) async fn keep_stage(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        stage: &'static str,
        n: i64,
        markdown: &str,
        change: Change<'_>,
        by: &Actor,
    ) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (goal_id, stage, n) DO UPDATE SET markdown = excluded.markdown, json = excluded.json",
        )
        .bind(change.id)
        .bind(stage)
        .bind(n)
        .bind(markdown)
        .bind(change.to.to_string())
        .bind(now_ms())
        .execute(&mut **tx)
        .await?;
        ledger::record(tx, by, change).await
    }

    /// The issues `goal` does whole: its own, or its lane's that are neither closed nor running separately.
    async fn whole_issues(&self, goal: &str) -> Result<Vec<String>, AppError> {
        let lane = match self.row(goal).await?.owner {
            Owner::Issue(id) => return Ok(vec![id]),
            Owner::Lane(lane) => lane,
        };
        let page = self.issues.lane(lane).await?;
        let mut ids: Vec<String> = page
            .issues
            .iter()
            .filter_map(|i| i.issue.as_option())
            .filter(|i| IssueState::parse(&i.state) != Some(IssueState::Closed))
            .map(|i| i.id.clone())
            .collect();
        let separate = self.running_separately(&ids).await?;
        ids.retain(|id| !separate.contains_key(id));
        Ok(ids)
    }

    /// Starts the goal's council on the review-session setting's CLI and model, in the goal's worktree. One that can't
    /// start is kept with no session, so the plan goes on without it.
    async fn start_council(
        &self,
        goal: &str,
        worktree: &Path,
        facts: &[Value],
        plan: &str,
    ) -> Result<Council, AppError> {
        let started = async {
            let title: String = sqlx::query_scalar(
                "SELECT COALESCE(NULLIF(g.title, ''), i.title, '') FROM goals g \
                 LEFT JOIN issues i ON i.id = g.issue_id WHERE g.id = ?",
            )
            .bind(goal)
            .fetch_one(self.pool())
            .await?;
            let (kind, model) = self.review_model().await?;
            let cwd = worktree.display().to_string();
            let issues = self.whole_issues(goal).await?;
            let start = StartSession {
                kind: kind.as_str().to_owned(),
                prompt: brief(&title, &cwd, &issues, facts, plan),
                cwd,
                command: self.terminals.command(kind).await?,
                model,
                size: (0, 0),
                purpose: Purpose::Council,
                driver: crate::local::terminals::Driver::Unattended,
                issue_type: String::new(),
                resume: String::new(),
            };
            Ok::<_, AppError>(self.terminals.start_session(start).await?.id)
        };
        let session = match started.await {
            Ok(session) => session,
            Err(e) => {
                eprintln!("anvil: goal {goal}'s plan council could not start: {e:?}");
                String::new()
            }
        };
        let council = Council {
            council: session,
            started_ms: (self.clock)(),
            challenges: None,
        };
        // Linked in the message that started it: its record_council is a later one, so it always finds its row.
        if let Err(e) = self
            .keep_council(goal, &council, "council_start", &Actor::System("anvil"))
            .await
        {
            // A council no goal knows could never report. The write's error is the one returned.
            if let Err(u) = self.end_council_session(&council).await {
                eprintln!("anvil: ending an unlinked plan council failed: {u:?}");
            }
            return Err(e);
        }
        self.terminals.relist()?;
        Ok(council)
    }

    /// Whether the council is still to report: its CLI runs, waits its turn, or is paused. A crashing one is over.
    async fn council_reads(&self, council: &Council) -> Result<bool, AppError> {
        if council.challenges.is_some() || council.council.is_empty() {
            return Ok(false);
        }
        let state = self
            .terminals
            .purpose_session_state(&council.council)
            .await?;
        Ok(state.is_some_and(|(_, s)| {
            matches!(
                s,
                SessionState::Running | SessionState::Waiting | SessionState::Paused
            )
        }))
    }

    async fn end_council_session(&self, council: &Council) -> Result<(), AppError> {
        if !council.council.is_empty() && self.terminals.purpose_live(&council.council).await? {
            self.terminals.end(&council.council, "cancelled").await?;
        }
        Ok(())
    }

    /// Ends a council still at work: its goal ended, or it is over without a report.
    pub(super) async fn end_council(&self, goal: &str) -> Result<(), AppError> {
        match self.council(goal).await? {
            Some(c) if c.challenges.is_none() => self.end_council_session(&c).await,
            _ => Ok(()),
        }
    }

    /// The council's word on a plan Anvil accepts: `None` while it reads (started here the first time), its challenges
    /// as the refusal until each has a resolution, then the council for the plan's card.
    pub(super) async fn councilled(
        &self,
        session: &str,
        goal: &str,
        worktree: &Path,
        facts: &[Value],
        plan: &str,
        answers: &[Resolution],
    ) -> Result<Option<Council>, AppError> {
        let mut council = match self.council(goal).await? {
            Some(council) => council,
            None => self.start_council(goal, worktree, facts, plan).await?,
        };
        if self.council_reads(&council).await? {
            return Ok(None);
        }
        // Over without a report: a crashing CLI is not left behind to report on a plan the reader already has.
        self.end_council(goal).await?;
        council.resolve(answers)?;
        if !answers.is_empty() {
            let by = Actor::Session(session.to_owned());
            self.keep_council(goal, &council, "council_resolved", &by)
                .await?;
        }
        Ok(Some(council))
    }

    /// What a council session owes: `record_council` until it reports.
    pub(super) async fn council_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        Ok(self
            .council_of(session)
            .await?
            .filter(|(_, c)| c.challenges.is_none())
            .map(|(goal, _)| OwedItem {
                owed: Owed::RecordCouncil,
                goal,
                group: 0,
            }))
    }

    /// Whether `session` is a goal's council that has reported.
    pub(super) async fn council_reported(&self, session: &str) -> Result<bool, AppError> {
        Ok(self
            .council_of(session)
            .await?
            .is_some_and(|(_, c)| c.challenges.is_some()))
    }

    /// The goal `session` is the council of, and that council.
    async fn council_of(&self, session: &str) -> Result<Option<(String, Council)>, AppError> {
        let goal: Option<String> = sqlx::query_scalar(
            "SELECT goal_id FROM goal_stages WHERE stage = 'council' AND json_extract(json, '$.council') = ?",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some(goal) = goal else { return Ok(None) };
        Ok(self.council(&goal).await?.map(|c| (goal, c)))
    }

    /// Ends each council past Settings › AI's review time limit, whether or not a propose_plan call waits for it.
    pub(super) async fn council_timeout_tick(&self) -> Result<(), AppError> {
        let goals: Vec<String> = sqlx::query_scalar(
            "SELECT s.goal_id FROM goal_stages s JOIN goals g ON g.id = s.goal_id \
             WHERE s.stage = 'council' AND g.progress = 'setup' AND json_extract(s.json, '$.challenges') IS NULL",
        )
        .fetch_all(self.pool())
        .await?;
        if goals.is_empty() {
            return Ok(());
        }
        let limit_ms = i64::from(crate::actors::review_minutes(self.pool()).await?) * 60_000;
        for goal in goals {
            if let Some(council) = self.council(&goal).await?
                && let Some(from) = self
                    .terminals
                    .limit_from(&council.council, council.started_ms)
                    .await?
                && (self.clock)().saturating_sub(from) >= limit_ms
            {
                self.end_council_session(&council).await?;
            }
        }
        Ok(())
    }
}

impl HandleCall<goal::CouncilReads> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CouncilReads,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::CouncilReads> {
        let reads = async {
            let goal = self.setup_goal(&m.session, &m.goal).await?;
            match self.council(&goal).await? {
                Some(council) => self.council_reads(&council).await,
                None => Ok(false),
            }
        };
        Reply::now(reads.await)
    }
}

impl HandleCall<goal::RecordCouncil> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordCouncil,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordCouncil> {
        let done = async {
            let Some((goal, mut council)) = self.council_of(&m.session).await? else {
                return Err(AppError::Precondition(
                    "This session is no goal's plan council.".into(),
                ));
            };
            if council.challenges.is_some() {
                return Err(AppError::Precondition(
                    "The report is recorded already: stop here.".into(),
                ));
            }
            if m.challenges.iter().any(|c| c.trim().is_empty()) {
                return Err(AppError::Invalid(
                    "A challenge is blank: write what is wrong with the plan, or leave it out."
                        .into(),
                ));
            }
            council.challenges = Some(
                m.challenges
                    .iter()
                    .enumerate()
                    .map(|(i, text)| Challenge {
                        id: (i + 1).to_string(),
                        text: text.trim().to_owned(),
                        resolution: String::new(),
                    })
                    .collect(),
            );
            let by = Actor::Session(m.session.clone());
            self.keep_council(&goal, &council, "council_report", &by)
                .await
        }
        .await;
        if done.is_ok() {
            self.nudges.remove(&m.session);
        }
        Reply::now(done)
    }
}
