//! The final gate (docs/goal-spec-workflow.md): once the goal's last group is closed, its work session calls
//! `final_gate`. The goal verify runs each fact's named test at the goal's head and at its base
//! (`anvil_core::local::proof`), and reports what is still open. What it found is the goal's `final` stage, kept per
//! head, so a call on the same head runs nothing again. A goal of two or more groups then gets the final review: the
//! built-in AI review of its whole diff, in the AI review panel, given the goal plan and what the verify found.
//! What both found comes back together, for one fix round: the session records its verdicts, fixes, and calls again; the
//! fixes' touched tests and every fact's test run, no second review, and the gate passes with the fixes pushed.
//! Then the session writes the PR's title and description (`write_pr_description`): one edit, out of `WIP:`.

use super::group::finish::{Ending, Finishing, Step, TOUCHED, unchanged};
use super::group::{
    GoalIssue, Ran, Running, VERIFY_LIMIT, check_commits, git_text, on_branch, pr_target,
    prune_volumes, ready_to_merge, run_whole, seed, tail, worktree_path,
};
use super::*;
use crate::ai::review::{AiReviews, Options};
use crate::local::LocalRef;
use crate::local::issues::{PrHome, StoredPr};
use crate::proto::anvil::v1::watch_ai_review_response::State as ReviewState;
use anvil_core::local::changes::Mode;
use anvil_core::local::goal::{GoalState, Progress};
use anvil_core::local::proof::{self, AtBase, AtHead};
use std::path::{Path, PathBuf};
use tokio::sync::watch;

/// What the final gate found, as the goal's `final` stage keeps it (one row per goal).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Gate {
    session: String,
    /// The first call's commit: what the final review read, and what the fixes count from.
    head: String,
    /// The commit the facts' results are of; empty before the first verify ends.
    at: String,
    /// Where the goal's work left the default branch.
    base: String,
    facts: Vec<Proof>,
    /// Completeness: steps still open and accepted facts in no group.
    open: Vec<String>,
    /// Coherence: how each group's plan departed from the goal plan, beside the deviations it recorded.
    groups: Vec<Kept>,
    /// `None` until the verify is done and the review ended.
    review: Option<Review>,
    /// The session's verdicts on what was found.
    report: String,
    /// The findings those verdicts answer: only another one needs a verdict again.
    answered: Vec<String>,
    /// The commit the fixes' touched tests passed at.
    tested: String,
    /// The commits made for the findings, once the gate passed.
    fixed: Vec<String>,
    /// The commit the gate passed at.
    passed: Option<String>,
    /// The commit the PR's description was written at.
    described: Option<String>,
    /// "Ready to merge" waits for the PR's CI at `passed` (`ci_ended`).
    #[serde(default)]
    awaits_ci: bool,
    /// The commit whose CI ended well, or that has none to wait for.
    #[serde(default)]
    ci_at: Option<String>,
}

/// How the final review ended. One that didn't run never holds the goal.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", content = "text", rename_all = "snake_case")]
enum Review {
    /// The AI's findings as markdown; empty when it found nothing.
    Findings(String),
    /// A goal of one group: its group review read the same diff.
    NotNeeded,
    /// Why it didn't run.
    NotRun(String),
}

impl Review {
    fn markdown(&self) -> String {
        match self {
            Review::Findings(f) if f.is_empty() => "The review found nothing.\n".into(),
            Review::Findings(f) => format!("{}\n", f.trim_end()),
            Review::NotNeeded => {
                "Not needed: the goal has one group, whose review read the same diff.\n".into()
            }
            Review::NotRun(why) => format!(
                "It did not run: {why}. The reader can start it from the AI review panel.\n"
            ),
        }
    }

    /// What "Ready to merge" says of a review that didn't run.
    fn missing(&self) -> String {
        match self {
            Review::NotRun(why) => format!(
                " The final review of its whole diff did not run ({why}): you can start it from the AI review panel."
            ),
            Review::Findings(_) | Review::NotNeeded => String::new(),
        }
    }

    fn found(&self) -> bool {
        matches!(self, Review::Findings(f) if !f.is_empty())
    }
}

/// One accepted fact and what its test proves; no results for one checked by hand.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Proof {
    id: String,
    text: String,
    test: String,
    /// The approved verify that runs its test.
    command: Option<String>,
    at_head: Option<AtHead>,
    at_base: Option<AtBase>,
    /// The end of what its run at the head printed, when it didn't pass there.
    output: String,
}

/// One group's departure from the goal plan and its deviations.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Kept {
    n: i64,
    title: String,
    departure: Option<String>,
    deviations: Vec<String>,
}

impl Proof {
    /// What is wrong with it; None when it is proven, or only marked.
    fn finding(&self) -> Option<String> {
        let (id, text, test) = (&self.id, &self.text, &self.test);
        let said = match self.at_head? {
            AtHead::Failed => format!("its test fails at the goal's head (`{test}`)"),
            AtHead::NotRun if self.command.is_none() => {
                format!("no approved step's verify runs its test (`{test}`)")
            }
            AtHead::NotRun => format!(
                "its command passed without running its test (`{test}`): `{}`",
                self.command.as_deref().unwrap_or_default()
            ),
            AtHead::Passed if self.at_base.is_some_and(AtBase::finding) => format!(
                "its test passes without the goal's change too, so it proves nothing (`{test}`)"
            ),
            AtHead::Passed => return None,
        };
        Some(format!("Fact {id} ({text}): {said}"))
    }

    /// Its line in the report.
    fn line(&self) -> String {
        let head = match self.at_head {
            None => return format!("- Fact {} ({}): checked by hand", self.id, self.text),
            Some(AtHead::Passed) => "passes at the head",
            Some(AtHead::Failed) => "fails at the head",
            Some(AtHead::NotRun) => "was not run",
        };
        let base = match self.at_base {
            None => "not run at the base",
            Some(AtBase::Fails) => "fails at the base",
            Some(AtBase::Passes) => "passes at the base",
            Some(AtBase::DoesNotCompile) => "does not compile against the base",
            Some(AtBase::NotProven) => "not proven at the base",
        };
        format!(
            "- Fact {} ({}): `{}` {head}, {base}",
            self.id, self.text, self.test
        )
    }
}

impl Gate {
    fn findings(&self) -> Vec<String> {
        let open = self.open.iter().cloned();
        open.chain(self.facts.iter().filter_map(Proof::finding))
            .collect()
    }

    /// A fact's test fails at the head: only a fix clears it, never a verdict.
    fn failing(&self) -> bool {
        self.facts.iter().any(|f| f.at_head == Some(AtHead::Failed))
    }

    /// Whether findings wait for the session's verdicts: the first round's, whatever they are, and later only a new one
    /// that a fix alone doesn't settle.
    fn unanswered(&self) -> bool {
        if self.report.is_empty() {
            return !self.findings().is_empty() || self.review.as_ref().is_some_and(Review::found);
        }
        let open = self.open.iter().cloned();
        let facts = self.facts.iter();
        let facts = facts.filter(|f| f.at_head != Some(AtHead::Failed));
        open.chain(facts.filter_map(Proof::finding))
            .any(|f| !self.answered.contains(&f))
    }

    /// What the session does next about what was found.
    fn next(&self) -> &'static str {
        if self.unanswered() {
            AFTER_FINDINGS
        } else {
            "Next: make every fact's test pass, commit, and call final_gate again."
        }
    }

    /// The stage's text on the goal page, and the report in the tool's answer.
    fn markdown(&self) -> String {
        let mut md = self.verified();
        if let Some(review) = &self.review {
            md += &format!("\n## Final review\n\n{}", review.markdown());
        }
        if !self.report.is_empty() {
            md += &format!("\n## Verdicts\n\n{}\n", self.report);
        }
        if !self.fixed.is_empty() {
            let fixed: String = self.fixed.iter().map(|c| format!("- {c}\n")).collect();
            md += &format!("\n## Fixed after the final gate\n\n{fixed}");
        }
        md
    }

    /// What the final review is given beside the diff: the goal plan, and the goal verify with every deviation.
    fn context(&self, plan: &str) -> String {
        format!(
            "\n\n## What this change is\n\nThe whole work of one goal, built group by group; each group's own commits were \
             reviewed already. Look for what only the whole shows: groups that don't fit together, a fact a later \
             group broke, a decision of the plan that wasn't followed and has no deviation. Judge from the diff the \
             facts checked by hand, and the tests that don't compile against the base or aren't proven there: would \
             they fail without this change?\n\n<goal_plan>\n{}\n</goal_plan>\n\n{}",
            plan.trim(),
            self.verified()
        )
    }

    fn verified(&self) -> String {
        let short = |sha: &str| sha.chars().take(10).collect::<String>();
        let mut md = format!(
            "## Goal verify\n\nAt `{}`, against the base `{}`.\n\n",
            short(&self.at),
            short(&self.base)
        );
        if self.facts.is_empty() {
            md += "The goal has no accepted facts.\n";
        }
        for f in &self.facts {
            md += &format!("{}\n", f.line());
        }
        let kept: String = self
            .groups
            .iter()
            .filter(|g| g.departure.is_some() || !g.deviations.is_empty())
            .map(Kept::markdown)
            .collect();
        if !kept.is_empty() {
            md += &format!("\n### Where the work left the goal plan\n\n{kept}");
        }
        let findings: String = self
            .findings()
            .iter()
            .map(|f| format!("- {}\n", f.replace('\n', "\n  ")))
            .collect();
        md += "\n### Findings\n\n";
        md += if findings.is_empty() {
            "None.\n"
        } else {
            &findings
        };
        for f in self.facts.iter().filter(|f| !f.output.is_empty()) {
            md += &format!(
                "\nFact {}'s test at the head printed:\n\n```\n{}\n```\n",
                f.id,
                f.output.trim_end()
            );
        }
        md
    }
}

impl Kept {
    fn markdown(&self) -> String {
        let departed = match &self.departure {
            Some(d) => format!("its approved plan changed the goal plan's {d}"),
            None => "its plan is the goal plan's".into(),
        };
        let deviations: String = self
            .deviations
            .iter()
            .map(|d| format!("  - Deviation: {}\n", d.trim().replace('\n', "\n    ")))
            .collect();
        format!(
            "- Group {} ({}): {departed}\n{deviations}",
            self.n, self.title
        )
    }
}

/// A final_gate call Anvil let start: the goal is busy until its `Ending` drops.
pub struct Job {
    goal: String,
    /// The goal's last closed group, whose row carries the phase.
    n: i64,
    cwd: String,
    worktree: String,
    /// The last group's base: the commits since it are checked as its Close checks them.
    group_base: String,
    branch: String,
    /// Whether the goal's PR is on Forgejo, so the fixes are pushed.
    push: bool,
    /// Whether the goal has a PR, whose description the session writes next.
    pr: bool,
    /// HEAD when the call began.
    head: String,
    /// The branch the goal's PR goes into.
    into: String,
    /// The base's own worktree while its tests run.
    tree: PathBuf,
    /// The gate as far as the database tells: no result yet, or the last call's at this head.
    gate: Gate,
    /// The approved goal plan, for the final review.
    plan: String,
    /// The approved steps' commands, in plan order.
    verifies: Vec<String>,
    /// Turns true on Stop.
    stop: watch::Receiver<bool>,
}

impl Job {
    /// What the session does once the gate passed.
    fn after(&self) -> &'static str {
        if self.pr {
            "Now write the pull request's title and description: call write_pr_description once (the group-session \
             skill's Final gate section says how)."
        } else {
            "The goal has no pull request, and the reader is told that it is ready: stop here."
        }
    }
}

/// What the session is told after the gate's findings.
const AFTER_FINDINGS: &str = "Next, in this order:\n\
1. Check every finding above against the code. Call record_verdicts with a report giving each finding a verdict \
(Confirmed / Partly / Not a bug / Intended) with concise code evidence.\n\
2. Fix every Confirmed and Partly finding, and every other place in the goal's change with the same cause, each with a \
test that fails without the fix. A finding's `Fix:` is a suggestion: check it first. Commit.\n\
3. Call final_gate again: Anvil runs the tests the fixes touch and every fact's test (there is no second review), and \
the gate passes when they do.";

/// Whether the goal's final gate has passed.
pub fn gate_passed(got: &GetGoalResponse) -> bool {
    got.stages
        .iter()
        .find(|s| s.stage == "final")
        .and_then(|s| serde_json::from_str::<Value>(&s.json).ok())
        .is_some_and(|j| j["passed"].is_string())
}

/// The PR's description: the session's text, `Closes` the goal's forge issue when it has one, and the Anvil key.
fn body(description: &str, issue: &GoalIssue) -> String {
    let description = description.trim_end();
    let forge = match &issue.forge {
        Some(forge) => format!("\nCloses {forge}\n"),
        None => String::new(),
    };
    format!("{description}\n{forge}{}", issue.line())
}

/// Why a PR title the session gives can't be main's squash-commit subject, if it can't.
fn title_refusal(title: &str) -> Option<&'static str> {
    let title = title.trim();
    if title.is_empty() {
        Some("The title is empty: write the commit subject in `title`.")
    } else if title.contains(['\n', '\r']) {
        Some("The title spans more than one line: write one subject line.")
    } else if title.chars().count() > 72 {
        Some("The title is longer than 72 characters: shorten it to one subject line.")
    } else if title
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("WIP:"))
    {
        Some("The title starts with `WIP:`: leave it out, Anvil takes the PR out of WIP.")
    } else {
        None
    }
}

/// Where the goal is, as the reader sees it.
pub(super) async fn state_of(
    pool: &SqlitePool,
    goal: &str,
    progress: Progress,
) -> Result<GoalState, AppError> {
    match progress {
        Progress::Setup => return Ok(GoalState::Setup),
        Progress::SetupFailed => return Ok(GoalState::SetupFailed),
        Progress::SetupCancelled => return Ok(GoalState::SetupCancelled),
        Progress::Done => return Ok(GoalState::Done),
        Progress::Ended => return Ok(GoalState::Ended),
        Progress::Ready => {}
    }
    let started: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state != 'not_started')",
    )
    .bind(goal)
    .fetch_one(pool)
    .await?;
    if !started {
        return Ok(GoalState::NotStarted);
    }
    if !all_closed(pool, goal).await? {
        return Ok(GoalState::Building);
    }
    // Read by field, not as a `Gate`: one goal's gate stored wrongly must not fail every goal's list.
    let gate = super::latest(pool, goal, "final").await?;
    let gate = gate.map(|(_, json)| json).unwrap_or_default();
    if !gate["passed"].is_string() {
        return Ok(GoalState::FinalChecks);
    }
    Ok(if pr_of(pool, goal).await?.is_none() {
        GoalState::WaitingToMerge
    } else if !gate["described"].is_string() {
        GoalState::FinalChecks
    } else if gate["ci_at"] == gate["passed"] {
        GoalState::WaitingToMerge
    } else {
        GoalState::WaitingOnCi
    })
}

/// The url of the goal's PR, from its latest group that has one.
async fn pr_of(pool: &SqlitePool, goal: &str) -> Result<Option<String>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_number IS NOT NULL AND pr_url != '' \
         ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_optional(pool)
    .await?)
}

/// No group of the goal is still to run.
async fn all_closed(pool: &SqlitePool, goal: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state IN ('not_started', 'running'))",
    )
    .bind(goal)
    .fetch_one(pool)
    .await
}

/// An inbox notice from Anvil in the goal's repository, which asks the reader until `settles`.
pub(super) async fn notice(
    pool: &SqlitePool,
    inbox: &crate::local::inbox::Inbox,
    goal: &str,
    settles: Settles,
    subject: &str,
    body: String,
) -> Result<(), AppError> {
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
        .bind(goal)
        .fetch_one(pool)
        .await?;
    inbox
        .notice(&cwd, settles, true, subject, body, vec![])
        .await
        .map(|_| ())
}

fn stopped() -> AppError {
    AppError::Precondition(
        "Stopped by the reader: final_gate ended. Wait for the reader before calling it again."
            .into(),
    )
}

/// final_gate: what the work session reads next, or why Anvil refused.
pub async fn final_gate(goals: &Goals, ai: &AiReviews, session: &str) -> Result<String, AppError> {
    let msg = goal::GateBegin {
        session: session.to_owned(),
    };
    let mut job = goals.server.send(msg).await.map_err(down)??;
    let ending = Ending::new(goals, session, &job.goal, job.n);
    let done = gate(goals, ai, session, &mut job).await;
    ending.end().await;
    done
}

async fn gate(
    goals: &Goals,
    ai: &AiReviews,
    session: &str,
    job: &mut Job,
) -> Result<String, AppError> {
    let head = job.head.clone();
    if job.gate.passed.as_ref() == Some(&head) {
        return Ok(format!(
            "passed: the final gate has passed at this commit already. {}\n\n{}",
            job.after(),
            job.gate.markdown()
        ));
    }
    // What the push would refuse is fixed before the tests.
    check_commits(&job.worktree, &job.group_base).await?;
    if job.gate.review.is_none() {
        if job.gate.at != head {
            goal_verify(goals, session, job).await?;
        }
        let phase = Finishing::FinalReview;
        goals.phase(session, &job.goal, job.n, phase).await?;
        job.gate.review = Some(final_review(ai, job).await?);
        unchanged(&job.worktree, &head, "final_gate").await?;
        keep(goals, job, "final_review").await?;
    } else {
        touched_tests(goals, session, job).await?;
        if job.gate.at != head || job.gate.failing() {
            goal_verify(goals, session, job).await?;
        }
    }
    if job.gate.unanswered() || job.gate.failing() {
        return Ok(format!(
            "The final gate found:\n\n{}\n{}",
            job.gate.markdown(),
            job.gate.next()
        ));
    }
    if job.push {
        // Anvil's git: the reader's pre-push hooks don't run.
        let push = ["push", "--quiet", "-u", "origin", &job.branch];
        crate::local::git(&job.worktree, &push).await?;
    }
    let range = format!("{}..{head}", job.gate.head);
    let log = git_text(&job.worktree, &["log", "--reverse", "--format=%s", &range]).await?;
    job.gate.fixed = log.lines().map(str::to_owned).collect();
    job.gate.passed = Some(head);
    keep(goals, job, "final_gate").await?;
    Ok(format!(
        "passed: nothing is left at the final gate. {}\n\n{}",
        job.after(),
        job.gate.markdown()
    ))
}

/// The tests the fixes since the first call touch, once per head.
async fn touched_tests(goals: &Goals, session: &str, job: &mut Job) -> Result<(), AppError> {
    let head = job.head.clone();
    if head == job.gate.head
        || head == job.gate.tested
        || !Path::new(&job.worktree).join(TOUCHED).is_file()
    {
        return Ok(());
    }
    let command = format!("{TOUCHED} {}", job.gate.head);
    let (ok, output) = run(goals, session, job, &job.worktree.clone(), &command).await?;
    unchanged(&job.worktree, &head, "final_gate").await?;
    if !ok {
        return Err(AppError::Precondition(format!(
            "failed: the tests your fixes touch fail at {head}:\n\n{}\n\nFix the cause, commit, and call final_gate \
             again.",
            tail(&output).trim()
        )));
    }
    job.gate.tested = head;
    Ok(())
}

async fn keep(goals: &Goals, job: &Job, action: &'static str) -> Result<(), AppError> {
    let msg = goal::GateKeep {
        goal: job.goal.clone(),
        n: job.n,
        gate: job.gate.clone(),
        action,
    };
    goals.server.send(msg).await.map_err(down)?
}

/// The AI review of the goal's whole diff, on the options last used in the AI review panel, where it shows and can be
/// stopped. Err only for what the session must do again: Stop, Quiet mode, or a review of the reader's in its place.
async fn final_review(ai: &AiReviews, job: &mut Job) -> Result<Review, AppError> {
    if job.gate.groups.len() < 2 {
        return Ok(Review::NotNeeded);
    }
    let key = LocalRef {
        path: job.worktree.clone(),
        mode: Mode::Committed.name().into(),
        base: job.gate.base.clone(),
    }
    .key();
    let setup = ai.setup(&key).await?;
    if !setup.unavailable.is_empty() {
        return Ok(Review::NotRun(setup.unavailable));
    }
    let saved = setup.options.into_option().unwrap_or_default();
    if !setup.models.iter().any(|m| m.id == saved.model) {
        return Ok(Review::NotRun(if saved.model.is_empty() {
            "no AI model is chosen in Settings › AI".into()
        } else {
            format!("pi has no model {:?}", saved.model)
        }));
    }
    let (_, mut state) = ai.watch(&key, 0).await?;
    let written = |s: &crate::proto::anvil::v1::WatchAiReviewResponse| {
        s.result.as_option().map(|r| r.written_ms)
    };
    let before = written(&state.borrow_and_update());
    let options = Options {
        model: saved.model,
        thinking: saved.thinking,
        prompt: saved.prompt,
    };
    ai.start(&key, 0, options, &job.gate.context(&job.plan))
        .await?;
    let ended = tokio::select! {
        ended = async {
            state
                .wait_for(|s| !matches!(s.state, Some(ReviewState::Running(_))))
                .await
                .map(|s| s.clone())
        } => Some(ended),
        _ = async { job.stop.wait_for(|s| *s).await.map(|s| *s) } => None,
    };
    let Some(ended) = ended else {
        ai.cancel(&key, 0).await?;
        return Err(stopped());
    };
    let ended = ended.map_err(|_| {
        AppError::Precondition(
            "The AI reviews restarted during the final review: call final_gate again.".into(),
        )
    })?;
    Ok(match &ended.state {
        Some(ReviewState::Failed(f)) => Review::NotRun(f.message.clone()),
        _ if written(&ended) != before => Review::Findings(ai.findings(&key, 0).await?),
        _ => {
            // Quiet or Pair mode ended it: refused as its start would be, so a later call starts it again.
            ai.refuse_start()?;
            Review::NotRun("it was stopped in the AI review panel".into())
        }
    })
}

/// Runs each fact's test at the goal's head and, when that can tell something new, at its base; keeps the results.
async fn goal_verify(goals: &Goals, session: &str, job: &mut Job) -> Result<(), AppError> {
    let head = job.head.clone();
    let base = git_text(&job.worktree, &["merge-base", &job.into, &head]).await?;
    let last = std::mem::replace(&mut job.gate.at, head.clone());
    // The head's test files go over the base: any that changed can turn a test that failed there into one that passes.
    let moved = base != job.gate.base
        || !test_files(&job.worktree, "--diff-filter=ADM", &last, &head)
            .await?
            .is_empty();
    job.gate.base = base;
    let (mut at_the_head, mut at_the_base): (Vec<String>, Vec<String>) = (vec![], vec![]);
    for f in &mut job.gate.facts {
        let Some((file, name)) = proof::named(&f.test) else {
            continue;
        };
        f.command = proof::command_for(name, &job.verifies).map(str::to_owned);
        let Some(command) = &f.command else {
            f.at_head = Some(AtHead::NotRun);
            continue;
        };
        if !at_the_head.contains(command) {
            at_the_head.push(command.clone());
        }
        if !proof::is_test_file(file) {
            // It can't go over the base without the change it tests, so nothing runs there for it.
            f.at_base = Some(AtBase::NotProven);
            continue;
        }
        let again = moved || (last != head && f.at_base != Some(AtBase::Fails));
        if (again || f.at_base.is_none()) && !at_the_base.contains(command) {
            at_the_base.push(command.clone());
        }
    }
    for command in &at_the_head {
        let (ok, output) = run(goals, session, job, &job.worktree.clone(), command).await?;
        for (f, (file, name)) in running(&mut job.gate.facts, command) {
            let at = AtHead::of(command, (&file, &name), ok, &output);
            f.at_head = Some(at);
            f.output = if at == AtHead::Failed {
                tail(&output)
            } else {
                String::new()
            };
        }
    }
    if !at_the_base.is_empty() {
        let tree = BaseTree::make(job).await?;
        let ran = at_base(goals, session, job, &at_the_base).await;
        // Removed before the answer; its drop covers a call that ends here.
        tree.remove().await;
        ran?;
    }
    unchanged(&job.worktree, &head, "final_gate").await?;
    keep(goals, job, "goal_verify").await
}

/// The test files that differ between two commits, as `filter` (git's `--diff-filter`) picks them.
async fn test_files(
    worktree: &str,
    filter: &str,
    from: &str,
    to: &str,
) -> Result<Vec<String>, AppError> {
    if from.is_empty() {
        return Ok(vec![]);
    }
    let args = [
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        filter,
        from,
        to,
    ];
    let out = crate::local::git(worktree, &args).await?;
    Ok(String::from_utf8_lossy(&out)
        .split('\0')
        .filter(|f| proof::is_test_file(f))
        .map(str::to_owned)
        .collect())
}

/// The facts whose test `command` runs, with the test's file and name.
fn running<'a>(
    facts: &'a mut [Proof],
    command: &str,
) -> impl Iterator<Item = (&'a mut Proof, (String, String))> {
    facts
        .iter_mut()
        .filter(move |f| f.command.as_deref() == Some(command))
        .filter_map(|f| {
            let (file, name) = proof::named(&f.test)?;
            let test = (file.to_owned(), name.to_owned());
            Some((f, test))
        })
}

/// Each command in the base's worktree, as it ran at the head.
async fn at_base(
    goals: &Goals,
    session: &str,
    job: &mut Job,
    commands: &[String],
) -> Result<(), AppError> {
    let tree = job.tree.to_string_lossy().into_owned();
    for command in commands {
        let (ok, output) = run(goals, session, job, &tree, command).await?;
        for (f, (file, name)) in running(&mut job.gate.facts, command) {
            f.at_base = Some(AtBase::of(command, (&file, &name), ok, &output));
        }
    }
    Ok(())
}

/// Runs `command` in `folder` with its whole output; ends on Stop, and refuses when its container could not start.
async fn run(
    goals: &Goals,
    session: &str,
    job: &mut Job,
    folder: &str,
    command: &str,
) -> Result<(bool, String), AppError> {
    // Dropping the run on Stop kills everything it started.
    let (ran, output) = tokio::select! {
        ran = run_whole(&job.cwd, folder, command, VERIFY_LIMIT) => ran,
        _ = job.stop.wait_for(|s| *s) => return Err(stopped()),
    };
    let step = Step::Tested {
        cwd: job.cwd.clone(),
        ran,
        output: tail(&output),
    };
    goals.group_step(session, &job.goal, job.n, step).await?;
    if ran == Ran::NoContainer {
        return Err(AppError::Precondition(format!(
            "failed: the tests' container could not start, so nothing was verified:\n\n{}\n\nThe reader is told; call \
             final_gate again once its cause is fixed.",
            tail(&output)
        )));
    }
    Ok((ran == Ran::Passed, output))
}

/// The goal's base checked out in a worktree of its own, with the head's test files over it. It goes when this drops.
struct BaseTree {
    cwd: String,
    path: PathBuf,
    removed: bool,
}

impl BaseTree {
    async fn make(job: &Job) -> Result<Self, AppError> {
        // One left behind by a killed Anvil.
        drop_tree(&job.cwd, &job.tree).await;
        let tree = Self {
            cwd: job.cwd.clone(),
            path: job.tree.clone(),
            removed: false,
        };
        let path = job.tree.to_string_lossy().into_owned();
        let (base, head) = (job.gate.base.as_str(), job.head.as_str());
        // Forced: git may still list one whose folder is gone.
        let add = [
            "worktree", "add", "--force", "--quiet", "--detach", &path, base,
        ];
        crate::local::git(&job.cwd, &add).await?;
        seed(&job.cwd, &job.tree).await?;
        // The test files the goal added or changed, then the ones it deleted.
        let over = test_files(&path, "--diff-filter=d", base, head).await?;
        // In parts: a command line has a longest length.
        for files in over.chunks(200) {
            let mut args = vec!["--literal-pathspecs", "checkout", "--quiet", head, "--"];
            args.extend(files.iter().map(String::as_str));
            crate::local::git(&path, &args).await?;
        }
        let gone = test_files(&path, "--diff-filter=D", base, head).await?;
        for files in gone.chunks(200) {
            let mut args = vec!["--literal-pathspecs", "rm", "--quiet", "--force", "--"];
            args.extend(files.iter().map(String::as_str));
            crate::local::git(&path, &args).await?;
        }
        Ok(tree)
    }

    async fn remove(mut self) {
        self.removed = true;
        drop_tree(&self.cwd, &self.path).await;
    }
}

impl Drop for BaseTree {
    // The call was dropped, stopped or failed: removed off the loop.
    fn drop(&mut self) {
        if self.removed {
            return;
        }
        let (cwd, path) = (self.cwd.clone(), self.path.clone());
        tokio::spawn(async move { drop_tree(&cwd, &path).await });
    }
}

/// Removes the base's worktree when there is one, and its container volumes with it. Git forgets a worktree whose folder
/// it could not delete (a container may still have been writing there), so what it leaves is deleted here. A failure is
/// only logged: the next call tries again.
async fn drop_tree(cwd: &str, path: &Path) {
    if !path.exists() {
        return;
    }
    let at = path.to_string_lossy();
    if let Err(e) = crate::local::git(cwd, &["worktree", "remove", "--force", &at]).await {
        eprintln!("anvil: removing the base's worktree {at} failed, deleting its folder: {e:?}");
        if path.exists()
            && let Err(e) = tokio::fs::remove_dir_all(path).await
        {
            eprintln!("anvil: deleting {at} failed: {e}");
        }
    }
    prune_volumes(cwd);
}

/// A goal's last close with no live work session to call final_gate: the reader hears that the gate waits.
pub(super) async fn waits(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &crate::local::inbox::Inbox,
    goal: &str,
) -> Result<(), AppError> {
    if !all_closed(pool, goal).await? {
        return Ok(());
    }
    let (session, title): (String, String) =
        sqlx::query_as("SELECT session_id, title FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(pool)
            .await?;
    if terminals.purpose_live(&session).await? {
        return Ok(());
    }
    let body = format!(
        "The last group of **{title}** is closed, but its work session has ended, so nothing runs the final gate \
         (each fact's test at the goal's head and base, and the review of the whole diff). The goal's pull request \
         stays `WIP:` until it passes."
    );
    notice(
        pool,
        inbox,
        goal,
        Settles::Work(goal.to_owned()),
        &format!("The final gate waits: {title}"),
        body,
    )
    .await
}

impl GoalsServer {
    async fn gate_begin(&mut self, session: &str) -> Result<Job, AppError> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT id, cwd FROM goals WHERE session_id = ? AND progress = 'ready'")
                .bind(session)
                .fetch_optional(self.pool())
                .await?;
        let Some((goal, cwd)) = row else {
            return Err(AppError::Precondition(
                "This session builds no goal that waits for its final gate.".into(),
            ));
        };
        let open: Option<i64> = sqlx::query_scalar(
            "SELECT n FROM goal_groups WHERE goal_id = ? AND state IN ('not_started', 'running') ORDER BY n LIMIT 1",
        )
        .bind(&goal)
        .fetch_optional(self.pool())
        .await?;
        if let Some(n) = open {
            return Err(AppError::Precondition(format!(
                "Group {n} is still open: the final gate runs once, after the goal's last group is closed."
            )));
        }
        let last: Option<(i64, String, String, String)> = sqlx::query_as(
            "SELECT n, worktree, branch, base FROM goal_groups WHERE goal_id = ? AND state = 'closed' \
             ORDER BY n DESC LIMIT 1",
        )
        .bind(&goal)
        .fetch_optional(self.pool())
        .await?;
        let Some((n, worktree, branch, group_base)) = last else {
            return Err(AppError::Precondition(
                "No group of the goal is closed and waits for its merge: there is nothing to check.".into(),
            ));
        };
        on_branch(&worktree, &branch, "final_gate").await?;
        let status = git_text(&worktree, &["status", "--porcelain"]).await?;
        if !status.is_empty() {
            return Err(AppError::Precondition(format!(
                "Commit or remove these first: the final gate checks the commits.\n\n{status}"
            )));
        }
        let head = git_text(&worktree, &["rev-parse", "HEAD"]).await?;
        let into = pr_target(self.pool(), &self.forges, &goal, &cwd, &group_base).await?;
        let now = self.gate_facts(session, &goal, &head).await?;
        // One whose review never ended starts over on another head: nothing of it was answered.
        let kept = self.gate(&goal).await?;
        let gate = match kept.filter(|g| g.review.is_some() || g.head == head) {
            Some(kept) => Gate {
                open: now.open,
                groups: now.groups,
                ..kept
            },
            None => now,
        };
        if gate.review.is_some() && gate.unanswered() {
            return Err(AppError::Precondition(format!(
                "What the final gate found waits for your verdicts: call record_verdicts first.\n\n{}\n{}",
                gate.markdown(),
                gate.next()
            )));
        }
        let url = self.goal_pr(&goal).await?;
        let pr = url.is_some();
        let push = match url {
            None => false,
            Some(url) => match crate::local::issues::stored_pr(&self.forges, &url).await? {
                StoredPr::Found(home, _) => matches!(home, PrHome::Forgejo(_)),
                StoredPr::SignedOut => return Err(crate::local::issues::sign_in_for(&url)),
            },
        };
        let verifies: Vec<String> = sqlx::query_scalar(
            "SELECT verify FROM goal_steps WHERE goal_id = ? AND replaced_ms IS NULL ORDER BY group_n, \
             CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
        )
        .bind(&goal)
        .fetch_all(self.pool())
        .await?;
        let plan = self.approved_plan(&goal).await?;
        if !self.busy.insert(goal.clone()) {
            return Err(AppError::Precondition(
                "This goal is busy (a verify, a start or run_tests): wait for it.".into(),
            ));
        }
        let actor = Actor::Session(session.to_owned());
        let phase = Finishing::GoalVerify;
        if let Err(e) = self.set_finishing(&actor, &goal, n, phase).await {
            self.busy.remove(&goal);
            return Err(e);
        }
        let (tx, stop) = watch::channel(false);
        self.stops.insert(goal.clone(), tx);
        Ok(Job {
            tree: worktree_path(&self.data_dir(), &goal, "base", &cwd),
            goal,
            n,
            cwd,
            worktree,
            group_base,
            branch,
            push,
            pr,
            head,
            into,
            gate,
            plan,
            verifies,
            stop,
        })
    }

    async fn goal_pr(&self, goal: &str) -> Result<Option<String>, AppError> {
        pr_of(self.pool(), goal).await
    }

    /// The last closed group of the goal `session` built, once no group of it is left to run: what the final gate's
    /// tools work on.
    pub(super) async fn at_gate(&self, session: &str) -> Result<Option<Running>, AppError> {
        let row: Option<(String, i64, String, String, String, String)> = sqlx::query_as(
            "SELECT gg.goal_id, gg.n, gg.worktree, gg.base, gg.branch, g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE g.session_id = ? AND g.progress = 'ready' AND gg.state = 'closed' \
             AND NOT EXISTS (SELECT 1 FROM goal_groups o WHERE o.goal_id = g.id AND o.state IN ('not_started', 'running')) \
             ORDER BY gg.n DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(goal, n, worktree, base, branch, cwd)| Running {
            goal,
            n,
            worktree,
            base,
            branch,
            cwd,
        }))
    }

    /// What a work session owes once its goal's last group is closed: the final gate until it passed, then its PR's
    /// description. A commit after it passed (a fix after red CI) owes the gate again.
    pub(super) async fn gate_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let Some(r) = self.at_gate(session).await? else {
            return Ok(None);
        };
        // Its own call still runs.
        if self.stops.contains_key(&r.goal) {
            return Ok(None);
        }
        // A worktree that is gone (its PR closed) has nothing left to check.
        let Ok(head) = git_text(&r.worktree, &["rev-parse", "HEAD"]).await else {
            return Ok(None);
        };
        let gate = self.gate(&r.goal).await?;
        let owed = match gate.filter(|g| g.passed.as_ref() == Some(&head)) {
            None => Owed::FinalGate,
            Some(g) if g.described.is_none() && self.goal_pr(&r.goal).await?.is_some() => {
                Owed::WriteDescription
            }
            Some(_) => return Ok(None),
        };
        Ok(Some(OwedItem {
            owed,
            goal: r.goal,
            group: r.n,
        }))
    }

    /// record_verdicts on what the final gate found, or on a later review of the pull request.
    pub(super) async fn gate_verdicts(
        &self,
        session: &str,
        goal: &str,
        report: &str,
    ) -> Result<(), AppError> {
        let gate = self.gate(goal).await?.filter(|g| g.review.is_some());
        let Some(mut gate) = gate else {
            return Err(AppError::Precondition(
                "The final gate has found nothing yet: call final_gate first.".into(),
            ));
        };
        // Once it passed, these answer a review the reader ran on the pull request since, which woke the session.
        if gate.passed.is_none()
            && gate.findings().is_empty()
            && !gate.review.as_ref().is_some_and(Review::found)
        {
            return Err(AppError::Precondition(
                "The final gate found nothing: there are no verdicts to record.".into(),
            ));
        }
        if report.is_empty() {
            return Err(AppError::Invalid(super::group::finish::NO_VERDICTS.into()));
        }
        // A later round's verdicts follow the first's.
        gate.report = format!("{}\n\n{report}", gate.report).trim().to_owned();
        gate.answered = gate.findings();
        self.keep_gate(goal, &gate, "verdicts", &Actor::Session(session.to_owned()))
            .await
    }

    async fn keep_gate(
        &self,
        goal: &str,
        gate: &Gate,
        action: &'static str,
        by: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        self.gate_in(&mut tx, goal, gate, action, by).await?;
        self.ledger.commit(tx).await
    }

    async fn gate_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        gate: &Gate,
        action: &'static str,
        by: &Actor,
    ) -> Result<(), AppError> {
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action,
            from: Value::Null,
            to: serde_json::to_value(gate).expect("serializes"),
        };
        self.keep_stage(tx, "final", &gate.markdown(), change, by)
            .await
    }

    /// What a call found, or its pass: with it the last group's finished head becomes the commit it passed at, which
    /// is the one merge_pr takes.
    async fn gate_kept(&self, m: goal::GateKeep) -> Result<(), AppError> {
        self.refuse_finished(&m.goal).await?;
        let by = Actor::Session(m.gate.session.clone());
        let first =
            m.gate.passed.is_some() && self.gate(&m.goal).await?.is_none_or(|g| g.passed.is_none());
        let mut tx = crate::begin(self.pool()).await?;
        self.gate_in(&mut tx, &m.goal, &m.gate, m.action, &by)
            .await?;
        if let Some(head) = &m.gate.passed {
            let finished: String = sqlx::query_scalar(
                "SELECT finished_head FROM goal_groups WHERE goal_id = ? AND n = ?",
            )
            .bind(&m.goal)
            .bind(m.n)
            .fetch_one(&mut *tx)
            .await?;
            if finished != *head {
                self.ready(&mut tx, &by, &m.goal, m.n, head).await?;
            }
        }
        self.ledger.commit(tx).await?;
        // With no PR there is no description to write: the goal is ready now.
        if first && self.goal_pr(&m.goal).await?.is_none() {
            self.tell_ready(&m.goal, &m.gate, CiEnd::NoneRan).await?;
        }
        Ok(())
    }

    async fn tell_ready(&self, goal: &str, gate: &Gate, ci: CiEnd) -> Result<(), AppError> {
        let missing = gate.review.as_ref().map(Review::missing);
        let missing = missing.unwrap_or_default();
        let theirs = self.merge_candidates().await?;
        let contact = theirs.iter().any(|(_, g)| g == goal);
        ready_to_merge(self.pool(), &self.inbox, goal, &missing, ci, contact).await
    }

    /// The PR's CI ended well at `head`, said at every look while it stays so: kept once per commit the gate passed at.
    /// The reader hears once that the goal is ready to merge, not again after a later fix.
    async fn ci_ended(&self, m: goal::CiEnded) -> Result<(), AppError> {
        // A final gate that runs holds a copy of the gate, and would write `awaits_ci` and `ci_at` back.
        if self.stops.contains_key(&m.goal) {
            return Ok(());
        }
        let gate = self.gate(&m.goal).await?;
        let Some(mut gate) = gate
            .filter(|g| g.passed.as_ref() == Some(&m.head) && (g.awaits_ci || g.ci_at != g.passed))
        else {
            return Ok(());
        };
        let action = if gate.awaits_ci {
            // Posted first: a crash in between repeats the thread rather than losing it.
            self.tell_ready(&m.goal, &gate, m.ci).await?;
            "ready_to_merge"
        } else {
            "ci_ended"
        };
        gate.awaits_ci = false;
        gate.ci_at = Some(m.head);
        self.keep_gate(&m.goal, &gate, action, &Actor::System("anvil"))
            .await
    }

    /// write_pr_description: the PR's title, out of `WIP:`, and its body in one edit, once per commit the gate passed
    /// at. After the first, the reader hears that it is ready to merge: now when the commit has no CI workflow, else once
    /// its CI ends (`ci_ended`).
    async fn write_description(&self, m: goal::WriteDescription) -> Result<(), AppError> {
        let refuse = |why: &str| Err(AppError::Precondition(why.into()));
        let Some(r) = self.at_gate(&m.session).await? else {
            return refuse(
                "write_pr_description comes last: once the goal's last group is closed and its final gate has passed.",
            );
        };
        let head = git_text(&r.worktree, &["rev-parse", "HEAD"]).await?;
        let gate = self.gate(&r.goal).await?;
        let Some(mut gate) = gate.filter(|g| g.passed.as_ref() == Some(&head)) else {
            return refuse("The final gate hasn't passed at this commit: call final_gate first.");
        };
        if gate.described.as_ref() == Some(&head) {
            return refuse("The description is written already: stop here.");
        }
        if m.body.trim().is_empty() {
            return Err(AppError::Invalid(
                "The description is empty: write it in `body`.".into(),
            ));
        }
        if let Some(why) = title_refusal(&m.title) {
            return Err(AppError::Invalid(why.into()));
        }
        let Some(url) = self.goal_pr(&r.goal).await? else {
            return refuse("The goal has no pull request to describe: stop here.");
        };
        let (home, number) = match crate::local::issues::stored_pr(&self.forges, &url).await? {
            StoredPr::Found(home, number) => (home.key(), number),
            StoredPr::SignedOut => return Err(crate::local::issues::sign_in_for(&url)),
        };
        let got = self.get(&r.goal).await?;
        let issue = self
            .goal_issue(&got.goal.as_option().cloned().unwrap_or_default())
            .await?;
        // One edit, body and title together: taking `WIP:` off starts the PR's CI. Forgejo starts two
        // runs for it, and the second skips a commit the first passed (docs/continuous-integration.md).
        let edit = crate::forge::PrEdit {
            body: Some(body(&m.body, &issue)),
            title: Some(m.title.trim().to_owned()),
            ..Default::default()
        };
        forge_for(&self.forges, &home)
            .await?
            .write(&home, number, crate::forge::PrWrite::Edit(edit))
            .await
            .map_err(|e| {
                AppError::Precondition(format!("The forge refused the PR's description: {e}"))
            })?;
        let first = gate.described.is_none();
        let has_ci = crate::local::checks::workflows_at(&r.worktree, &head)
            .await
            .is_some();
        if !has_ci {
            gate.ci_at = Some(head.clone());
        }
        gate.described = Some(head);
        gate.awaits_ci |= first && has_ci;
        self.keep_gate(&r.goal, &gate, "pr_described", &Actor::Session(m.session))
            .await?;
        if first && !has_ci {
            self.tell_ready(&r.goal, &gate, CiEnd::NoneRan).await?;
        }
        Ok(())
    }

    /// The goal's gate as last kept.
    pub(super) async fn gate(&self, goal: &str) -> Result<Option<Gate>, AppError> {
        self.latest(goal, "final")
            .await?
            .map(|(_, json)| serde_json::from_value(json))
            .transpose()
            .map_err(|e| {
                AppError::Precondition(format!("Goal {goal}'s final gate is stored wrongly: {e}"))
            })
    }

    /// A gate at `head` before anything ran: the accepted facts, and what the database says of completeness and
    /// coherence.
    async fn gate_facts(&self, session: &str, goal: &str, head: &str) -> Result<Gate, AppError> {
        let got = self.get(goal).await?;
        let steps: Vec<(String, String)> = sqlx::query_as(
            "SELECT s.id, s.text FROM goal_steps s JOIN goal_groups g ON g.goal_id = s.goal_id AND g.n = s.group_n \
             WHERE s.goal_id = ? AND s.done_ms IS NULL AND s.replaced_ms IS NULL AND g.state = 'closed' ORDER BY s.group_n",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        let mut open: Vec<String> = steps
            .into_iter()
            .map(|(id, text)| format!("Step {id} is still open: {text}"))
            .collect();
        let (mut held, mut groups) = (vec![], vec![]);
        // The facts of the group plans the reader approved with changed ones: these are the ones to prove.
        let mut changed: Vec<(String, String, Option<String>)> = vec![];
        for g in &got.groups {
            let n = i64::from(g.n);
            let departure = self
                .approved_draft(goal, n)
                .await?
                .and_then(|d| d.departure)
                .filter(|d| *d != Departure::Same);
            for (id, text) in self.group_facts(goal, n).await? {
                held.push(id.clone());
                if departure == Some(Departure::Facts) {
                    let (text, test) = plan::fact_test(&text);
                    changed.push((id, text, test));
                }
            }
            groups.push(Kept {
                n,
                title: g.title.clone(),
                departure: departure.map(|d| d.as_str().to_owned()),
                deviations: got
                    .deviations
                    .iter()
                    .filter(|d| d.group_n == g.n)
                    .map(|d| d.text.clone())
                    .collect(),
            });
        }
        let mut named: Vec<(String, String, String)> = self
            .accepted_facts(goal)
            .await?
            .iter()
            .map(|f| {
                let of = |k: &str| f[k].as_str().unwrap_or_default().to_owned();
                (of("id"), of("text"), of("test"))
            })
            .collect();
        for (id, text, test) in changed {
            match named.iter_mut().find(|f| f.0 == id) {
                Some(f) => {
                    f.1 = text;
                    f.2 = test.unwrap_or_else(|| f.2.clone());
                }
                None => named.push((id, text, test.unwrap_or_default())),
            }
        }
        let facts: Vec<Proof> = named
            .into_iter()
            .map(|(id, text, test)| Proof {
                id,
                text,
                test,
                command: None,
                at_head: None,
                at_base: None,
                output: String::new(),
            })
            .collect();
        open.extend(
            facts
                .iter()
                .filter(|f| !held.contains(&f.id))
                .map(|f| format!("Fact {} is in no group: {}", f.id, f.text)),
        );
        Ok(Gate {
            session: session.to_owned(),
            head: head.to_owned(),
            at: String::new(),
            base: String::new(),
            facts,
            open,
            groups,
            review: None,
            report: String::new(),
            answered: vec![],
            tested: String::new(),
            fixed: vec![],
            passed: None,
            described: None,
            awaits_ci: false,
            ci_at: None,
        })
    }
}

impl HandleCall<goal::GateBegin> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::GateBegin,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::GateBegin> {
        Reply::now(self.gate_begin(&m.session).await)
    }
}

impl HandleCall<goal::GateKeep> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::GateKeep,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::GateKeep> {
        Reply::now(self.gate_kept(m).await)
    }
}

impl HandleCall<goal::CiEnded> for GoalsServer {
    async fn handle_call(&mut self, m: goal::CiEnded, _: &Ctx<Self>) -> Reply<Self, goal::CiEnded> {
        Reply::now(self.ci_ended(m).await)
    }
}

impl HandleCall<goal::WriteDescription> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::WriteDescription,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::WriteDescription> {
        Reply::now(self.write_description(m).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_closes_the_forge_issue_only_when_there_is_one() {
        let forge = |f: Option<&str>, key: &str| GoalIssue {
            forge: f.map(str::to_owned),
            key: key.into(),
            ..Default::default()
        };
        assert_eq!(
            body("Text.\n", &forge(Some("#7"), "")),
            "Text.\n\nCloses #7\n"
        );
        assert_eq!(body("Text.", &forge(None, "")), "Text.\n");
        assert_eq!(
            body("Text.", &forge(Some("#7"), "ANVIL-12")),
            "Text.\n\nCloses #7\n\nAnvil issue ANVIL-12\n"
        );
    }

    #[test]
    fn a_title_is_one_short_subject_without_wip() {
        assert!(title_refusal("").unwrap().contains("empty"));
        assert!(title_refusal("  ").unwrap().contains("empty"));
        assert!(
            title_refusal("Cache diffs\nby head")
                .unwrap()
                .contains("one line")
        );
        assert!(
            title_refusal("Cache diffs\r").is_none(),
            "trailing whitespace is trimmed"
        );
        assert!(
            title_refusal(&"x".repeat(73))
                .unwrap()
                .contains("72 characters")
        );
        assert!(title_refusal("WIP: x").unwrap().contains("WIP:"));
        assert!(title_refusal("wip: x").unwrap().contains("WIP:"));
        assert_eq!(title_refusal(&"x".repeat(60)), None);
        assert_eq!(title_refusal(&"é".repeat(72)), None);
        assert_eq!(
            title_refusal("Cache diffs by head to speed up reviews"),
            None
        );
    }
}
