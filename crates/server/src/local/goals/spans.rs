//! Start and end times of a goal's work (migration 0037, issue 65c23407): the goals server's, written as each piece
//! runs, read by the goal's stats and the `timings` tool. Work off its loop casts its own ([`ran`]). A failure to write
//! one is reported, never fails the work it times.

use anvil_core::local::goal::Progress;
use anvil_core::stats::{GoalPhase, Phase};
use serde_json::{Value, json};

use super::{GoalsServer, goal, now_ms};
use crate::actors::AppError;
use crate::otp::{Ctx, Flow, Handle, HandleCast};

/// A finished piece of a goal's work, with how it went. Stored by its `kind` and `outcome` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    /// A `finish_group` round: answered, or refused with an error.
    Finish {
        refused: bool,
    },
    /// Its push: to origin, or kept local (no origin on Forgejo).
    Push {
        local: bool,
    },
    Review(Review),
    Ci(Ci),
    /// A step's verify command.
    Verify {
        passed: bool,
    },
    /// The worktree's `scripts/prepare-worktree.sh`, run once, as Anvil makes the worktree.
    Prepare {
        passed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Clean,
    Findings,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ci {
    Green,
    Red,
    /// No check ran at the head.
    None,
    /// The wait ended before CI did.
    Waiting,
}

impl Span {
    const ALL: [Span; 15] = [
        Span::Finish { refused: false },
        Span::Finish { refused: true },
        Span::Push { local: false },
        Span::Push { local: true },
        Span::Review(Review::Clean),
        Span::Review(Review::Findings),
        Span::Review(Review::Failed),
        Span::Ci(Ci::Green),
        Span::Ci(Ci::Red),
        Span::Ci(Ci::None),
        Span::Ci(Ci::Waiting),
        Span::Verify { passed: true },
        Span::Verify { passed: false },
        Span::Prepare { passed: true },
        Span::Prepare { passed: false },
    ];

    /// A stored span's `kind` and `outcome`, read back; `None` for a group's run, which is no `Span`.
    pub fn parse(kind: &str, outcome: &str) -> Option<Span> {
        Span::ALL
            .into_iter()
            .find(|s| s.kind() == kind && s.outcome() == outcome)
    }

    fn kind(self) -> &'static str {
        match self {
            Span::Finish { .. } => "finish",
            Span::Push { .. } => "push",
            Span::Review(_) => "review",
            Span::Ci(_) => "ci",
            Span::Verify { .. } => "verify",
            Span::Prepare { .. } => "prepare",
        }
    }

    fn outcome(self) -> &'static str {
        match self {
            Span::Finish { refused: false } => "answered",
            Span::Finish { refused: true } => "refused",
            Span::Push { local: false } => "pushed",
            Span::Push { local: true } => "local",
            Span::Review(Review::Clean) => "clean",
            Span::Review(Review::Findings) => "findings",
            Span::Review(Review::Failed) => "failed",
            Span::Ci(Ci::Green) => "green",
            Span::Ci(Ci::Red) => "red",
            Span::Ci(Ci::None) => "none",
            Span::Ci(Ci::Waiting) => "waiting",
            Span::Verify { passed: true } => "passed",
            Span::Verify { passed: false } => "failed",
            Span::Prepare { passed: true } => "passed",
            Span::Prepare { passed: false } => "failed",
        }
    }
}

/// How a group's run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupEnd {
    Closed,
    Cancelled,
}

impl GroupEnd {
    fn name(self) -> &'static str {
        match self {
            GroupEnd::Closed => "closed",
            GroupEnd::Cancelled => "cancelled",
        }
    }
}

/// Has the server record `span` of group `n`, from `started_ms` to now; `reference` is its head sha or step id. For work
/// off its loop: a cast, so the work never waits for the write, and it is in before the work's end is handled.
pub(super) fn ran(
    goals: &Handle<GoalsServer>,
    span: Span,
    goal: &str,
    n: i64,
    reference: &str,
    started_ms: i64,
) {
    let ran = goal::Ran {
        span,
        goal: goal.to_owned(),
        n,
        reference: reference.to_owned(),
        started_ms,
        ended_ms: now_ms(),
    };
    if let Err(e) = goals.cast(ran) {
        let kind = span.kind();
        eprintln!("anvil: recording a {kind} span of goal {goal} failed: {e}");
    }
}

impl HandleCast<goal::Ran> for GoalsServer {
    async fn handle_cast(&mut self, m: goal::Ran, _: &Ctx<Self>) -> Flow {
        let kind = m.span.kind();
        let wrote = sqlx::query(
            "INSERT INTO spans (kind, goal_id, group_n, ref, started_ms, ended_ms, outcome) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(&m.goal)
        .bind(m.n)
        .bind(&m.reference)
        .bind(m.started_ms)
        .bind(m.ended_ms)
        .bind(m.span.outcome())
        .execute(self.pool())
        .await;
        if let Err(e) = wrote {
            eprintln!(
                "anvil: recording a {kind} span of goal {} failed: {e:?}",
                m.goal
            );
        }
        Flow::Continue
    }
}

impl GoalsServer {
    /// Group `n` of `goal` starts running: its span stays open until [`Self::end_group`].
    pub(super) async fn begin_group(&self, goal: &str, n: i64) {
        let wrote = sqlx::query(
            "INSERT INTO spans (kind, goal_id, group_n, started_ms) VALUES ('group', ?, ?, ?)",
        )
        .bind(goal)
        .bind(n)
        .bind(now_ms())
        .execute(self.pool())
        .await;
        if let Err(e) = wrote {
            eprintln!("anvil: recording group {n}'s start of goal {goal} failed: {e:?}");
        }
    }

    /// A group's run ends: every run of it still open.
    pub(super) async fn end_group(&self, goal: &str, n: i64, end: GroupEnd) {
        let wrote = sqlx::query(
        "UPDATE spans SET ended_ms = ?, outcome = ? WHERE kind = 'group' AND goal_id = ? AND group_n = ? AND ended_ms IS NULL",
    )
    .bind(now_ms())
    .bind(end.name())
    .bind(goal)
    .bind(n)
    .execute(self.pool())
    .await;
        if let Err(e) = wrote {
            eprintln!("anvil: recording group {n}'s end of goal {goal} failed: {e:?}");
        }
    }

    /// A goal's spans, oldest first, as JSON for `timings`: kind, group, ref, started_ms, ended_ms (0 while it lasts),
    /// outcome.
    pub(super) async fn spans(&self, goal: &str) -> Result<Vec<Value>, AppError> {
        let rows: Vec<(String, i64, String, i64, Option<i64>, String)> = sqlx::query_as(
        "SELECT kind, group_n, ref, started_ms, ended_ms, outcome FROM spans WHERE goal_id = ? ORDER BY started_ms, id",
    )
    .bind(goal)
    .fetch_all(self.pool())
    .await?;
        Ok(rows
            .into_iter()
            .map(|(kind, n, reference, started, ended, outcome)| {
                json!({ "kind": kind, "group": n, "ref": reference, "started_ms": started,
                    "ended_ms": ended.unwrap_or(0), "outcome": outcome })
            })
            .collect())
    }

    /// A goal's time in each state: `setup` from its creation, each `group N` while it runs, `waiting` between them (for the
    /// reader, or the next start), then `done` or `ended`. From the ledger's progress changes and the group spans; lead time
    /// runs from creation, cycle time from the first group's start, both to done.
    pub(super) async fn goal_stats(
        &self,
        goal: &str,
        created_ms: i64,
        now_ms: i64,
    ) -> Result<anvil_core::stats::Stats<GoalPhase>, AppError> {
        // (at, order, phase): at one moment an end (0) sorts before a start (1), so the next run follows it.
        let mut changes: Vec<(i64, u8, GoalPhase)> = vec![(created_ms, 1, GoalPhase::Setup)];
        let progress: Vec<(i64, String)> = sqlx::query_as(
        "SELECT at_ms, to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'progress' ORDER BY at_ms, id",
    )
    .bind(goal)
    .fetch_all(self.pool())
    .await?;
        for (at, to) in progress {
            let to: Value = serde_json::from_str(&to).unwrap_or_default();
            // The ledger's progress, as the goals table stores it.
            let phase = match to["progress"].as_str().and_then(Progress::parse) {
                Some(Progress::Ready) => (0, GoalPhase::Waiting),
                Some(Progress::Done) => (1, GoalPhase::Done),
                Some(Progress::Ended | Progress::SetupFailed | Progress::SetupCancelled) => {
                    (1, GoalPhase::Ended)
                }
                Some(Progress::Setup) | None => continue,
            };
            changes.push((at, phase.0, phase.1));
        }
        let groups: Vec<(i64, i64, Option<i64>)> = sqlx::query_as(
            "SELECT group_n, started_ms, ended_ms FROM spans WHERE goal_id = ? AND kind = 'group'",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        for (n, started, ended) in groups {
            changes.push((started, 1, GoalPhase::Group(n)));
            if let Some(ended) = ended {
                changes.push((ended, 0, GoalPhase::Waiting));
            }
        }
        changes.sort_by_key(|(at, order, _)| (*at, *order));
        // Nothing counts after the goal ended.
        if let Some(end) = changes.iter().position(|(_, _, p)| p.done()) {
            changes.truncate(end + 1);
        }
        let list: Vec<(i64, GoalPhase)> = changes.iter().map(|(at, _, p)| (*at, *p)).collect();
        Ok(anvil_core::stats::stats(&list, now_ms))
    }
}
