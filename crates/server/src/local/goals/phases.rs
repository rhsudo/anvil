//! A goal's row of phases: what the goals actor knows of it, read for `anvil_core::local::phase`, which decides the words.

use super::gate::Held;
use super::*;
use crate::proto::anvil::v1::{GoalPhase, GoalPhaseKind, GoalPhaseState, InboxThread};
use anvil_core::local::goal::GoalState;
use anvil_core::local::phase::{
    self, Build, Ci, Council, Decides, Over, Phase, PhaseState, Pr, Said, Seen, Session, Setup,
    Stage, To, Who, Work,
};

/// Who acts in the reader's place, and what waits on the reader, over every goal: read once for a list.
pub(super) struct Whose {
    /// The point of contact answers everything.
    contact_decides: bool,
    /// The goals whose pull requests it merges.
    contact_merges: HashSet<String>,
    /// What only the reader can move on, by goal, with its url when it is a pull request.
    standing: HashMap<String, (String, Option<String>)>,
    /// The issues and lanes in the work queue.
    queued: HashSet<(Option<String>, Option<i64>)>,
    /// The repositories whose point of contact fills the queue.
    orchestrated: Vec<String>,
}

/// The inbox thread a goal waits on: one waiting for an answer whose last session message is one of the goal's
/// `sessions` (setup or a group), and that is still open for the goal: a choice question unanswered,
/// a message held, or nobody else (the reader, another session) has written since the goal's first message in it.
/// An agent's thank-you after the answer doesn't hold the goal.
fn waiting_thread<'a>(sessions: &[String], threads: &'a [InboxThread]) -> Option<&'a InboxThread> {
    let ours = |id: &str| !id.is_empty() && sessions.iter().any(|s| s == id);
    threads.iter().find(|t| {
        let ms = &t.messages;
        let open = ms
            .iter()
            .any(|m| m.held || m.questions.iter().any(|q| q.answer.is_empty()));
        let answered = ms
            .iter()
            .skip_while(|m| !ours(&m.session_id))
            .any(|m| !ours(&m.session_id));
        t.waiting
            && (open || !answered)
            && ms
                .iter()
                .rev()
                .find(|m| !m.session_id.is_empty())
                .is_some_and(|m| ours(&m.session_id))
    })
}

fn stage(name: &str) -> Option<Stage> {
    Some(match name {
        "interview" => Stage::Interview,
        "facts" => Stage::Facts,
        "council" => Stage::Council,
        "plan" => Stage::Plan,
        _ => return None,
    })
}

/// The reader's decision, as its stage keeps it; `None` while it has none.
fn said(json: &Value) -> Option<Said> {
    let is = |d| json["decision"].as_str() == word(d);
    if json["decision"].is_null() {
        None
    } else if is(Decision::DECISION_TALK) {
        Some(Said::Talked)
    } else if is(Decision::DECISION_DENY) {
        Some(Said::Denied)
    } else {
        Some(Said::Approved)
    }
}

fn proto(c: phase::Card) -> GoalPhase {
    let kind = match c.phase {
        Phase::Interview => GoalPhaseKind::GOAL_PHASE_KIND_INTERVIEW,
        Phase::Facts => GoalPhaseKind::GOAL_PHASE_KIND_FACTS,
        Phase::Plan => GoalPhaseKind::GOAL_PHASE_KIND_PLAN,
        Phase::Council => GoalPhaseKind::GOAL_PHASE_KIND_COUNCIL,
        Phase::Approval => GoalPhaseKind::GOAL_PHASE_KIND_APPROVAL,
        Phase::Build => GoalPhaseKind::GOAL_PHASE_KIND_BUILD,
        Phase::Checks => GoalPhaseKind::GOAL_PHASE_KIND_CHECKS,
        Phase::Merge => GoalPhaseKind::GOAL_PHASE_KIND_MERGE,
        Phase::Done => GoalPhaseKind::GOAL_PHASE_KIND_DONE,
    };
    let state = match c.state {
        PhaseState::Done => GoalPhaseState::GOAL_PHASE_STATE_DONE,
        PhaseState::Current => GoalPhaseState::GOAL_PHASE_STATE_CURRENT,
        PhaseState::YourTurn => GoalPhaseState::GOAL_PHASE_STATE_YOUR_TURN,
        PhaseState::Stopped => GoalPhaseState::GOAL_PHASE_STATE_STOPPED,
        PhaseState::ToCome => GoalPhaseState::GOAL_PHASE_STATE_TO_COME,
    };
    let (session_id, thread_id) = match c.to {
        Some(To::Session(id)) => (id, String::new()),
        Some(To::Thread(id)) => (String::new(), id),
        None => Default::default(),
    };
    GoalPhase {
        kind: kind.into(),
        state: state.into(),
        name: c.phase.name().into(),
        line: c.line,
        current: c.current,
        session_id,
        thread_id,
        pr_url: c.pr.unwrap_or_default(),
        ..Default::default()
    }
}

impl GoalsServer {
    pub(super) async fn whose_turns(&self) -> Result<Whose, AppError> {
        Ok(Whose {
            contact_decides: crate::actors::contact(self.pool())
                .await?
                .is_some_and(|c| c.decides),
            contact_merges: self
                .merge_candidates()
                .await?
                .into_iter()
                .map(|(_, goal)| goal)
                .collect(),
            standing: self
                .standing()
                .await?
                .into_iter()
                .map(|(goal, what, pr)| (goal, (what, pr)))
                .collect(),
            queued: self.queued_owners().await?,
            orchestrated: self.orchestrated().await?,
        })
    }

    /// The goal's row, left to right.
    pub(super) async fn phases(
        &self,
        goal: &Goal,
        whose: &Whose,
    ) -> Result<Vec<GoalPhase>, AppError> {
        let progress = Progress::parse(&goal.progress);
        let setup = if self.was_one_shot(&goal.id).await? {
            None
        } else {
            Some(self.seen_setup(goal).await?)
        };
        let thread = self.asked_in(goal, whose).await?;
        let thread = thread.map(|t| (t.id, t.subject));
        let over = match progress {
            Some(Progress::Setup | Progress::Ready) | None => None,
            Some(Progress::SetupFailed) => Some(Over::SetupFailed),
            Some(Progress::SetupCancelled) => Some(Over::SetupCancelled),
            Some(Progress::Ended) => Some(Over::Ended(goal.ended_reason.clone())),
            Some(Progress::Done) => Some(Over::Done {
                merged: sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND done_by = 'merge')",
                )
                .bind(&goal.id)
                .fetch_one(self.pool())
                .await?,
            }),
        };
        let seen = Seen {
            setup,
            build: self.seen_build(goal, whose).await?,
            thread,
            over,
        };
        Ok(phase::phases(&seen).into_iter().map(proto).collect())
    }

    /// The inbox thread whose answer the goal waits on the reader for: none while the contact answers (`waiting_goals`).
    pub(super) async fn asked_in(
        &self,
        goal: &Goal,
        whose: &Whose,
    ) -> Result<Option<InboxThread>, AppError> {
        if whose.contact_decides {
            return Ok(None);
        }
        let mut sessions: Vec<String> = sqlx::query_scalar(
            "SELECT session_id FROM goal_groups WHERE goal_id = ? AND COALESCE(session_id, '') != ''",
        )
        .bind(&goal.id)
        .fetch_all(self.pool())
        .await?;
        sessions.push(goal.session_id.clone());
        let inbox = self.inbox.watch().borrow().clone();
        Ok(waiting_thread(&sessions, &inbox.threads).cloned())
    }

    async fn session_seen(&self, id: &str) -> Result<Option<(String, Session)>, AppError> {
        if id.is_empty() {
            return Ok(None);
        }
        let state = self.terminals.purpose_session_state(id).await?;
        let seen = match state.map(|(_, s)| s) {
            Some(SessionState::Running | SessionState::Awaiting | SessionState::Waiting) => {
                Session::Live
            }
            Some(SessionState::Paused) => Session::Paused,
            Some(SessionState::Crashing) => Session::Crashing,
            Some(SessionState::Cancelled | SessionState::Closed) | None => Session::Gone,
        };
        Ok(Some((id.to_owned(), seen)))
    }

    async fn seen_setup(&self, goal: &Goal) -> Result<Setup, AppError> {
        // The latest first, as `gate::talking` reads them.
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT stage, json FROM goal_stages WHERE goal_id = ? \
             AND stage IN ('interview', 'facts', 'council', 'plan') ORDER BY created_ms DESC, rowid DESC",
        )
        .bind(&goal.id)
        .fetch_all(self.pool())
        .await?;
        let stages: Vec<(Stage, Value)> = rows
            .into_iter()
            .filter_map(|(name, json)| {
                Some((
                    stage(&name)?,
                    serde_json::from_str(&json).unwrap_or_default(),
                ))
            })
            .collect();
        let latest = stages.first().map(|(stage, json)| (*stage, said(json)));
        let questions = stages
            .iter()
            .find(|(s, j)| *s == Stage::Interview && said(j) == Some(Said::Approved))
            .and_then(|(_, j)| j["proposal"]["questions"].as_array().map(Vec::len))
            .unwrap_or_default();
        let groups = stages
            .iter()
            .find(|(s, _)| *s == Stage::Plan)
            .and_then(|(_, j)| j["proposal"]["plan"]["groups"].as_array().map(Vec::len))
            .unwrap_or_default();
        // Set up by its repository's session: the one that proposed last.
        let by = match goal.session_id.is_empty() {
            false => goal.session_id.as_str(),
            true => stages
                .iter()
                .find_map(|(_, j)| j["session"].as_str())
                .unwrap_or_default(),
        };
        let council = self.council(&goal.id).await?;
        let list = self.board.watch();
        let card = list.borrow().proposals.iter().any(|p| p.goal_id == goal.id);
        Ok(Setup {
            latest,
            card,
            questions,
            facts: self.accepted_facts(&goal.id).await?.len(),
            groups,
            council: match &council {
                Some(c) => Some(self.council_seen(c).await?),
                None => None,
            },
            council_session: council.map(|c| c.council).unwrap_or_default(),
            session: self.session_seen(by).await?,
        })
    }

    async fn council_seen(&self, council: &council::Council) -> Result<Council, AppError> {
        if let Some((challenges, open)) = council.counts() {
            return Ok(Council::Reported { challenges, open });
        }
        if council.council.is_empty() {
            return Ok(Council::Silent);
        }
        let state = self
            .terminals
            .purpose_session_state(&council.council)
            .await?;
        // `council_reads`' rule: anything else is over.
        Ok(match state.map(|(_, s)| s) {
            Some(SessionState::Running) => Council::Reads,
            Some(SessionState::Waiting) => Council::Waits,
            Some(SessionState::Paused) => Council::Paused,
            _ => Council::Silent,
        })
    }

    async fn seen_build(&self, goal: &Goal, whose: &Whose) -> Result<Option<Build>, AppError> {
        let groups: Vec<(i64, String)> =
            sqlx::query_as("SELECT n, state FROM goal_groups WHERE goal_id = ? ORDER BY n")
                .bind(&goal.id)
                .fetch_all(self.pool())
                .await?;
        if groups.is_empty() {
            return Ok(None);
        }
        Ok(Some(Build {
            groups: groups.len() as i64,
            work: self.work_seen(goal, &groups, whose).await?,
            session: self.session_seen(&goal.session_id).await?,
            prs: self.prs_seen(goal).await?,
            contact_merges: whose.contact_merges.contains(&goal.id),
        }))
    }

    async fn work_seen(
        &self,
        goal: &Goal,
        groups: &[(i64, String)],
        whose: &Whose,
    ) -> Result<Work, AppError> {
        let id = goal.id.as_str();
        if let Some((n, _)) = groups.iter().find(|(_, s)| s == "running") {
            let planned: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL)",
            )
            .bind(id)
            .bind(n)
            .fetch_one(self.pool())
            .await?;
            return Ok(Work::Group {
                n: *n,
                planned,
                asks: self.group_asks(id, *n, whose).await?,
            });
        }
        if let Some((what, pr)) = whose.standing.get(id) {
            return Ok(Work::Stuck {
                what: what.clone(),
                pr: pr.clone(),
            });
        }
        let key = (
            Some(goal.issue_id.clone()).filter(|i| !i.is_empty()),
            Some(goal.lane_id).filter(|l| *l != 0),
        );
        let queued = whose.queued.contains(&key) || self.busy.contains(id);
        if groups.iter().all(|(_, s)| s == "not_started") {
            let filled = whose
                .orchestrated
                .iter()
                .any(|c| crate::local::terminals::same_folder(c, &goal.cwd));
            return Ok(Work::NotStarted {
                waits: queued || filled,
            });
        }
        if let Some((n, _)) = groups.iter().find(|(_, s)| s == "not_started") {
            return Ok(match gate::holds(self.pool(), id).await? {
                Some(Held::Gate(m)) => Work::Finishing {
                    what: format!("group {m}'s pull request"),
                    pr: gate::pr_of(self.pool(), id, m).await?,
                },
                Some(Held::Look { pr, url }) => Work::Finishing {
                    what: pr,
                    pr: Some(url).filter(|u| !u.is_empty()),
                },
                Some(Held::Closed { pr, url }) => Work::Stuck {
                    what: format!("{pr}, closed without a merge"),
                    pr: Some(url).filter(|u| !u.is_empty()),
                },
                None => Work::Next {
                    n: *n,
                    waits: queued,
                },
            });
        }
        Ok(match GoalState::parse(&goal.state) {
            Some(GoalState::FinalChecks) => Work::Gate,
            Some(GoalState::WaitingToMerge) if gate::last_pr(self.pool(), id).await?.is_none() => {
                Work::Branch
            }
            _ => Work::Built,
        })
    }

    /// What running group `n` waits on besides its session: a proposal, or a step it asked someone to check.
    async fn group_asks(
        &self,
        goal: &str,
        n: i64,
        whose: &Whose,
    ) -> Result<Option<(Decides, Who)>, AppError> {
        let waits = self.board.watch();
        let proposal = waits
            .borrow()
            .proposals
            .iter()
            .find(|p| p.goal_id == goal)
            .cloned();
        if let Some(p) = proposal {
            let what = match ProposalKind::of(&p) {
                Some(ProposalKind::Verify) => Decides::Verify,
                _ => Decides::Plan,
            };
            let who = match whose.contact_decides && !readers_alone(&p) {
                true => Who::Contact,
                false => Who::Reader,
            };
            return Ok(Some((what, who)));
        }
        let asked: Option<String> = sqlx::query_scalar(
            "SELECT id FROM goal_steps WHERE goal_id = ? AND group_n = ? AND asked_ms IS NOT NULL \
             AND done_ms IS NULL AND replaced_ms IS NULL LIMIT 1",
        )
        .bind(goal)
        .bind(n)
        .fetch_optional(self.pool())
        .await?;
        let who = match whose.contact_decides {
            true => Who::Contact,
            false => Who::Reader,
        };
        Ok(asked.map(|id| (Decides::Step(id), who)))
    }

    /// The goal's pull requests past their final gate that wait for their merge, oldest first.
    async fn prs_seen(&self, goal: &Goal) -> Result<Vec<Pr>, AppError> {
        let id = goal.id.as_str();
        let mut urls = group::stack::waiting(self.pool(), id).await?;
        let last = matches!(
            GoalState::parse(&goal.state),
            Some(GoalState::WaitingOnCi | GoalState::WaitingToMerge)
        );
        if urls.is_empty() && last {
            urls.extend(gate::last_pr(self.pool(), id).await?);
        }
        let mut prs = vec![];
        for url in urls {
            let closed: Option<(i64, i64)> = sqlx::query_as(
                "SELECT n, pr_number FROM goal_groups WHERE goal_id = ? AND pr_url = ? AND pr_number IS NOT NULL \
                 AND state = 'closed' ORDER BY n DESC LIMIT 1",
            )
            .bind(id)
            .bind(&url)
            .fetch_optional(self.pool())
            .await?;
            let Some((n, number)) = closed else { continue };
            let gate = gate::kept_for(self.pool(), id, n)
                .await?
                .unwrap_or_default();
            let passed_at = gate["passed"].as_str().unwrap_or_default();
            // CI's last result at the commit the gate passed at, as the watcher recorded it.
            let result: Option<String> = sqlx::query_scalar(
                "SELECT json_extract(to_json, '$.result') FROM events WHERE subject = 'goal' AND subject_id = ? \
                 AND action = 'pr_event' AND json_extract(to_json, '$.pr') = ? AND json_extract(to_json, '$.sha') = ? \
                 AND json_extract(to_json, '$.kind') IN (?, ?) ORDER BY id DESC LIMIT 1",
            )
            .bind(id)
            .bind(number)
            .bind(passed_at)
            .bind(PrChange::Ci.as_str())
            .bind(PrChange::Rerun.as_str())
            .fetch_optional(self.pool())
            .await?;
            let ci = match result.as_deref() {
                Some("failed") => Ci::Failed,
                _ if gate["ci_at"] != gate["passed"] => Ci::Waiting,
                Some(_) => Ci::Passed,
                None => Ci::NoneRan,
            };
            prs.push(Pr {
                name: format!("#{number}"),
                local: crate::forge::local::parse_pr_url(&url).is_some(),
                url,
                ci,
            });
        }
        Ok(prs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::anvil::v1::{InboxMessage, InboxQuestion};

    #[test]
    fn a_goal_waits_on_a_thread_its_session_wrote_last_in_until_someone_answers() {
        let msg = |session: &str| InboxMessage {
            session_id: session.into(),
            ..Default::default()
        };
        let waits = |ms: Vec<InboxMessage>| {
            let thread = InboxThread {
                waiting: true,
                messages: ms,
                ..Default::default()
            };
            waiting_thread(&["s1".into()], &[thread]).is_some()
        };
        assert!(waits(vec![msg("s1")]));
        assert!(!waits(vec![msg("other")]));
        // Once someone else answered, the goal session's thank-you doesn't hold the goal.
        for answerer in ["", "poc"] {
            assert!(!waits(vec![msg("s1"), msg(answerer), msg("s1")]));
        }
        // An unanswered choice question still holds it, answered or not. So does a held message.
        let ask = InboxMessage {
            questions: vec![InboxQuestion::default()],
            ..msg("s1")
        };
        assert!(waits(vec![msg("s1"), msg(""), ask]));
        let held = InboxMessage {
            held: true,
            ..msg("s1")
        };
        assert!(waits(vec![msg("s1"), msg(""), held]));
    }
}
