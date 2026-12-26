//! A goal's timings for the `timings` tool: its stats and spans, its setup stages, every proposal with who decided it,
//! each group's stages and counts, and its sessions. Derived from what is already recorded (the ledger, the stages,
//! the spans, the review sessions and the terminals' list), so past goals have them too.

use std::collections::{BTreeMap, HashMap};

use anvil_core::ai::review::{Severity, severities};
use anvil_core::workbench::iso_ms;
use serde_json::{Map, Value, json};

use super::{GoalsServer, goal};
use crate::actors::AppError;
use crate::local::issues::{stats_json, stats_proto};
use crate::local::proposals::ProposalKind;
use crate::local::spans::{self, Span};
use crate::local::terminals::Purpose;
use crate::otp::{Ctx, HandleCall, Reply};
use crate::proto::anvil::v1 as pb;

/// A stretch of a goal's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Interview,
    Facts,
    Plan,
    /// A group's plan session: the group's start to its plan's approval.
    GroupPlan,
    /// The approval to the first finish_group.
    Build,
    Review,
    Ci,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Stage::Interview => "interview",
            Stage::Facts => "facts",
            Stage::Plan => "plan",
            Stage::GroupPlan => "group_plan",
            Stage::Build => "build",
            Stage::Review => "review",
            Stage::Ci => "ci",
        }
    }
}

/// Who decided a proposal: the reader (through the UI), the point of contact (a session, through `decide`) or Anvil (a
/// group plan that is the goal plan's own, approved at once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decider {
    Reader,
    Contact,
    Anvil,
}

impl Decider {
    /// From the ledger's `actor` column.
    fn parse(actor: &str) -> Option<Decider> {
        match actor {
            "reader" => Some(Decider::Reader),
            "session" => Some(Decider::Contact),
            "system" => Some(Decider::Anvil),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Decider::Reader => "reader",
            Decider::Contact => "contact",
            Decider::Anvil => "anvil",
        }
    }
}

/// How a proposal was decided, as the ledger's `decided` event words it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Approved,
    ApprovedWithFeedback,
    Denied,
    TalkedThrough,
}

impl Outcome {
    const ALL: [Outcome; 4] = [
        Outcome::Approved,
        Outcome::ApprovedWithFeedback,
        Outcome::Denied,
        Outcome::TalkedThrough,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Outcome::Approved => "approved",
            Outcome::ApprovedWithFeedback => "approved_with_feedback",
            Outcome::Denied => "denied",
            Outcome::TalkedThrough => "talked_through",
        }
    }

    fn parse(s: &str) -> Option<Outcome> {
        Outcome::ALL.into_iter().find(|o| o.as_str() == s)
    }

    fn approved(self) -> bool {
        matches!(self, Outcome::Approved | Outcome::ApprovedWithFeedback)
    }
}

struct Decision {
    at_ms: i64,
    outcome: Outcome,
    by: Option<Decider>,
}

pub(super) struct Proposal {
    kind: ProposalKind,
    /// A group plan's or verify correction's group; 0 for setup's.
    group: i64,
    n: i64,
    session: String,
    proposed_ms: i64,
    decision: Option<Decision>,
}

impl Proposal {
    fn decided_ms(&self) -> i64 {
        self.decision.as_ref().map_or(0, |d| d.at_ms)
    }

    fn outcome(&self) -> Option<Outcome> {
        self.decision.as_ref().map(|d| d.outcome)
    }

    fn approved(&self) -> bool {
        self.outcome().is_some_and(Outcome::approved)
    }
}

fn stage(stage: Stage, started_ms: i64, ended_ms: i64) -> Value {
    json!({ "stage": stage.as_str(), "started_ms": started_ms, "ended_ms": ended_ms })
}

impl GoalsServer {
    async fn timings(&self, issue: &str) -> Result<Vec<Value>, AppError> {
        let goals: Vec<(String, i64, String)> = sqlx::query_as(
            "SELECT id, created_ms, session_id FROM goals WHERE issue_id = ? ORDER BY created_ms",
        )
        .bind(issue)
        .fetch_all(self.pool())
        .await?;
        let now = spans::now_ms();
        let mut out = vec![];
        for (id, created, setup) in goals {
            let stats = spans::goal_stats(self.pool(), &id, created, now).await?;
            let mut one = stats_json(&stats_proto(stats));
            one["goal"] = json!(id);
            one["spans"] = json!(spans::of_goal(self.pool(), &id).await?);
            for (k, v) in self.goal_timings(&id, created, &setup).await? {
                one[k] = v;
            }
            out.push(one);
        }
        Ok(out)
    }

    async fn proposals(&self, goal: &str) -> Result<Vec<Proposal>, AppError> {
        let decided: Vec<(i64, String, String, String)> = sqlx::query_as(
            "SELECT at_ms, actor, from_json, to_json FROM events \
             WHERE subject = 'goal' AND subject_id = ? AND action = 'decided' ORDER BY at_ms, id",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        let mut decisions: HashMap<(ProposalKind, i64), Decision> = HashMap::new();
        for (at, actor, from, to) in decided {
            let from: Value = serde_json::from_str(&from).unwrap_or_default();
            let to: Value = serde_json::from_str(&to).unwrap_or_default();
            let (Some(kind), Some(n), Some(outcome)) = (
                from["stage"].as_str().and_then(ProposalKind::parse),
                from["n"].as_i64(),
                to["decision"].as_str().and_then(Outcome::parse),
            ) else {
                continue;
            };
            let by = Decider::parse(&actor);
            decisions.insert(
                (kind, n),
                Decision {
                    at_ms: at,
                    outcome,
                    by,
                },
            );
        }
        let rows: Vec<(String, i64, String, i64)> = sqlx::query_as(
            "SELECT stage, n, json, created_ms FROM goal_stages WHERE goal_id = ? ORDER BY created_ms, n",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(stage, n, json, created)| {
                // `groups` and `review` stages are records, not proposals.
                let kind = ProposalKind::parse(&stage)?;
                let json: Value = serde_json::from_str(&json).unwrap_or_default();
                Some(Proposal {
                    kind,
                    group: json["proposal"]["group"].as_i64().unwrap_or(0),
                    n,
                    session: json["session"].as_str().unwrap_or_default().to_owned(),
                    proposed_ms: created,
                    decision: decisions.remove(&(kind, n)),
                })
            })
            .collect())
    }

    /// The goal's setup stages, proposals and each group's stages and counts, from the stages, the ledger, the spans
    /// and the review sessions, with every session id they name. Reads no terminals: GetGoal calls it too.
    pub(super) async fn derive(&self, goal: &str, created_ms: i64) -> Result<Derived, AppError> {
        let proposals = self.proposals(goal).await?;
        let pool = self.pool();
        let groups: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT n, COALESCE(session_id, ''), plan_session_id FROM goal_groups WHERE goal_id = ? ORDER BY n",
        )
        .bind(goal)
        .fetch_all(pool)
        .await?;
        let runs: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT group_n, started_ms FROM spans WHERE goal_id = ? AND kind = 'group'",
        )
        .bind(goal)
        .fetch_all(pool)
        .await?;
        let rows: Vec<(String, i64, String, i64, i64, String)> = sqlx::query_as(
            "SELECT kind, group_n, ref, started_ms, COALESCE(ended_ms, 0), COALESCE(outcome, '') FROM spans \
             WHERE goal_id = ? AND kind != 'group' ORDER BY started_ms, id",
        )
        .bind(goal)
        .fetch_all(pool)
        .await?;
        let work: Vec<(Span, i64, String, i64, i64)> = rows
            .into_iter()
            .filter_map(|(kind, n, reference, started, ended, outcome)| {
                let span = Span::parse(&kind, &outcome)?;
                Some((span, n, reference, started, ended))
            })
            .collect();
        let reviews: Vec<(String, i64, i64, i64, String)> = sqlx::query_as(
            "SELECT session_id, n, started_ms, COALESCE(recorded_ms, 0), findings FROM review_sessions \
             WHERE goal_id = ? ORDER BY started_ms",
        )
        .bind(goal)
        .fetch_all(pool)
        .await?;
        let setups: Vec<String> = sqlx::query_scalar(
            "SELECT to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'setup_session'",
        )
        .bind(goal)
        .fetch_all(pool)
        .await?;

        // Setup: each stage from the one before's approval (the goal's creation for the first) to its own last.
        let mut setup = vec![];
        let mut from = created_ms;
        for (kind, name) in [
            (ProposalKind::Interview, Stage::Interview),
            (ProposalKind::Facts, Stage::Facts),
            (ProposalKind::Plan, Stage::Plan),
        ] {
            let mine: Vec<&Proposal> = proposals.iter().filter(|p| p.kind == kind).collect();
            if mine.is_empty() {
                continue;
            }
            let end = mine
                .iter()
                .filter(|p| p.approved())
                .map(|p| p.decided_ms())
                .max()
                .unwrap_or(0);
            setup.push(SetupStage {
                stage: name,
                started_ms: from,
                ended_ms: end,
                waits: mine
                    .iter()
                    .map(|p| (p.proposed_ms, p.decided_ms()))
                    .collect(),
            });
            if end > 0 {
                from = end;
            }
        }

        let mut per_group = vec![];
        for (n, _, _) in &groups {
            let n = *n;
            let mine = |kind: ProposalKind| {
                proposals
                    .iter()
                    .filter(move |p| p.kind == kind && p.group == n)
            };
            let mut stages = vec![];
            // A restarted group shows its last run's plan and build.
            if let Some(ok) = mine(ProposalKind::Draft)
                .filter(|p| p.approved())
                .map(Proposal::decided_ms)
                .max()
            {
                if let Some(start) = runs
                    .iter()
                    .filter(|(g, s)| *g == n && *s <= ok)
                    .map(|(_, s)| *s)
                    .max()
                {
                    stages.push((Stage::GroupPlan, start, ok));
                }
                let built = work
                    .iter()
                    .filter(|(s, g, _, at, _)| {
                        matches!(s, Span::Finish { .. }) && *g == n && *at >= ok
                    })
                    .map(|(_, _, _, at, _)| *at)
                    .min()
                    .unwrap_or(0);
                stages.push((Stage::Build, ok, built));
            }
            let mut findings = Severity::ALL.map(|s| (s, 0));
            for (_, _, started, recorded, text) in reviews.iter().filter(|r| r.1 == n) {
                stages.push((Stage::Review, *started, *recorded));
                for (total, (_, count)) in findings.iter_mut().zip(severities(text)) {
                    total.1 += count;
                }
            }
            for (_, _, _, started, ended) in work
                .iter()
                .filter(|(s, g, ..)| matches!(s, Span::Ci(_)) && *g == n)
            {
                stages.push((Stage::Ci, *started, *ended));
            }
            let mut failed = BTreeMap::<String, usize>::new();
            for (_, _, step, ..) in work
                .iter()
                .filter(|(s, g, ..)| *s == Span::Verify { passed: false } && *g == n)
            {
                *failed.entry(step.clone()).or_insert(0) += 1;
            }
            per_group.push(GroupTimings {
                n,
                stages,
                plan_denials: mine(ProposalKind::Draft)
                    .filter(|p| p.outcome() == Some(Outcome::Denied))
                    .count(),
                failed,
                verify_corrections: mine(ProposalKind::Verify).filter(|p| p.approved()).count(),
                findings,
            });
        }

        let mut sessions: Vec<String> = setups
            .iter()
            .filter_map(|to| {
                let to: Value = serde_json::from_str(to).ok()?;
                to["session"].as_str().map(str::to_owned)
            })
            .collect();
        sessions.extend(proposals.iter().map(|p| p.session.clone()));
        for (_, act, plan) in &groups {
            sessions.extend([act.clone(), plan.clone()]);
        }
        sessions.extend(reviews.iter().map(|r| r.0.clone()));
        Ok(Derived {
            setup,
            proposals,
            groups: per_group,
            sessions,
        })
    }

    async fn goal_timings(
        &self,
        goal: &str,
        created_ms: i64,
        setup_session: &str,
    ) -> Result<Map<String, Value>, AppError> {
        let d = self.derive(goal, created_ms).await?;
        let setup: Vec<Value> = d
            .setup
            .iter()
            .map(|s| {
                let mut v = stage(s.stage, s.started_ms, s.ended_ms);
                v["waits"] = s
                    .waits
                    .iter()
                    .map(|(proposed, decided)| json!({ "proposed_ms": proposed, "decided_ms": decided }))
                    .collect();
                v
            })
            .collect();
        let per_group: Vec<Value> = d
            .groups
            .iter()
            .map(|g| {
                let findings: Map<String, Value> = g
                    .findings
                    .iter()
                    .map(|(s, count)| (s.as_str().to_owned(), json!(count)))
                    .collect();
                json!({
                    "n": g.n,
                    "stages": g.stages.iter().map(|(s, a, b)| stage(*s, *a, *b)).collect::<Vec<_>>(),
                    "counts": {
                        "plan_denials": g.plan_denials,
                        "failed_verifies": g.failed,
                        "verify_corrections": g.verify_corrections,
                        "findings": findings,
                    },
                })
            })
            .collect();

        // Every session of the goal still in the terminals' list (a dismissed one is gone), oldest first.
        let mut sessions: Vec<(i64, Value)> = {
            let list = self.terminals.watch();
            let list = list.borrow();
            let mut seen = std::collections::HashSet::new();
            std::iter::once(setup_session)
                .chain(d.sessions.iter().map(String::as_str))
                .filter(|id| !id.is_empty() && seen.insert(*id))
                .filter_map(|id| list.sessions.iter().find(|s| s.id == id))
                .map(|s| {
                    let started = iso_ms(&s.started_at).unwrap_or(0);
                    let purpose = Purpose::parse(&s.purpose).map_or("", Purpose::as_str);
                    let json = json!({ "id": s.id, "purpose": purpose, "started_ms": started,
                                       "ended_ms": iso_ms(&s.ended_at).unwrap_or(0) });
                    (started, json)
                })
                .collect()
        };
        sessions.sort_by_key(|(started, _)| *started);

        let mut out = Map::new();
        out.insert("setup".into(), json!(setup));
        out.insert(
            "proposals".into(),
            d.proposals
                .iter()
                .map(|p| {
                    let d = p.decision.as_ref();
                    json!({
                        "kind": p.kind.as_str(),
                        "group": p.group,
                        "n": p.n,
                        "proposed_ms": p.proposed_ms,
                        "decided_ms": p.decided_ms(),
                        "decision": d.map_or("", |d| d.outcome.as_str()),
                        "decided_by": d.and_then(|d| d.by).map_or("", Decider::as_str),
                    })
                })
                .collect(),
        );
        out.insert("groups".into(), json!(per_group));
        out.insert(
            "sessions".into(),
            sessions.into_iter().map(|(_, s)| s).collect(),
        );
        Ok(out)
    }
}

/// A goal's timings, typed: [`GoalsServer::derive`].
pub(super) struct Derived {
    pub setup: Vec<SetupStage>,
    pub proposals: Vec<Proposal>,
    pub groups: Vec<GroupTimings>,
    /// The session ids its records name (setup, plan, group, review), with repeats.
    sessions: Vec<String>,
}

pub(super) struct SetupStage {
    stage: Stage,
    started_ms: i64,
    /// 0 until approved.
    ended_ms: i64,
    /// Each proposal's (proposed_ms, decided_ms; 0 undecided).
    waits: Vec<(i64, i64)>,
}

pub(super) struct GroupTimings {
    pub n: i64,
    /// (stage, started_ms, ended_ms; 0 while it lasts).
    stages: Vec<(Stage, i64, i64)>,
    plan_denials: usize,
    /// Failed verifies by step id.
    failed: BTreeMap<String, usize>,
    verify_corrections: usize,
    findings: [(Severity, usize); 3],
}

impl GroupTimings {
    /// Its stages as Stats; an open one counts up to `open_until`, or not at all without one.
    pub fn stats(&self, open_until: Option<i64>) -> pb::Stats {
        stage_stats(&self.stages, open_until)
    }

    pub fn counts(&self) -> pb::GoalGroupCounts {
        let found = |s: Severity| {
            self.findings
                .iter()
                .find(|(x, _)| *x == s)
                .map_or(0, |(_, c)| *c as i32)
        };
        pb::GoalGroupCounts {
            plan_denials: self.plan_denials as i32,
            failed_verifies: self.failed.values().sum::<usize>() as i32,
            verify_corrections: self.verify_corrections as i32,
            important: found(Severity::Important),
            nit: found(Severity::Nit),
            pre_existing: found(Severity::PreExisting),
            ..Default::default()
        }
    }
}

/// The setup's stages as Stats; an open one counts up to `open_until`, or not at all without one.
pub(super) fn setup_stats(setup: &[SetupStage], open_until: Option<i64>) -> pb::Stats {
    let stages: Vec<(Stage, i64, i64)> = setup
        .iter()
        .map(|s| (s.stage, s.started_ms, s.ended_ms))
        .collect();
    stage_stats(&stages, open_until)
}

/// Stages as Stats for a stage bar: each a stretch, oldest first (`ended_ms` 0 while open), totals per stage in
/// first-entry order, an open one up to `open_until` while its record lives (none once it is finished, so it stops
/// growing). Stages may overlap, so there is no lead or cycle time.
fn stage_stats(stages: &[(Stage, i64, i64)], open_until: Option<i64>) -> pb::Stats {
    let mut stages = stages.to_vec();
    stages.sort_by_key(|(_, started, _)| *started);
    let mut totals: Vec<(Stage, i64)> = vec![];
    for (s, started, ended) in &stages {
        let end = if *ended > 0 {
            *ended
        } else {
            open_until.unwrap_or(*started)
        };
        let ms = (end - started).max(0);
        match totals.iter_mut().find(|(x, _)| x == s) {
            Some((_, total)) => *total += ms,
            None => totals.push((*s, ms)),
        }
    }
    pb::Stats {
        timeline: stages
            .iter()
            .map(|(s, started, ended)| pb::StatsStretch {
                state: s.as_str().into(),
                started_ms: *started,
                ended_ms: *ended,
                ..Default::default()
            })
            .collect(),
        totals: totals
            .into_iter()
            .map(|(s, ms)| pb::StatsTotal {
                state: s.as_str().into(),
                ms,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

pub(super) fn proposal_proto(p: &Proposal) -> pb::GoalProposal {
    let d = p.decision.as_ref();
    pb::GoalProposal {
        kind: p.kind.as_str().into(),
        group_n: p.group as i32,
        n: p.n as i32,
        proposed_ms: p.proposed_ms,
        decided_ms: p.decided_ms(),
        decision: d.map_or("", |d| d.outcome.as_str()).into(),
        decided_by: d.and_then(|d| d.by).map_or("", Decider::as_str).into(),
        ..Default::default()
    }
}

impl HandleCall<goal::Timings> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::Timings(issue): goal::Timings,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::Timings> {
        Reply::now(self.timings(&issue).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_bars_timeline_is_oldest_first_and_a_finished_ones_open_stage_counts_nothing() {
        // Review and CI overlap: CI started first, though derive lists review stretches first.
        let stages = [
            (Stage::Build, 10, 20),
            (Stage::Review, 25, 40),
            (Stage::Ci, 22, 30),
            (Stage::Review, 50, 0),
        ];
        let s = stage_stats(&stages, None);
        let order: Vec<&str> = s.timeline.iter().map(|t| t.state.as_str()).collect();
        assert_eq!(order, ["build", "ci", "review", "review"]);
        let totals: Vec<(&str, i64)> = s.totals.iter().map(|t| (t.state.as_str(), t.ms)).collect();
        assert_eq!(totals, [("build", 10), ("ci", 8), ("review", 15)]);
        let live = stage_stats(&stages, Some(60));
        assert_eq!(live.totals[2].ms, 25, "the open review counts up to now");
    }
}
