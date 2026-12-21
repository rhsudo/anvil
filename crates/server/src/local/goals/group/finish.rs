//! finish_group: before a group closes, Anvil pushes its commits to the goal's PR, where CI runs, and runs one local
//! review of its commits against the group's base meanwhile; it answers once both are done, with the red checks and
//! the findings together, or returns early with what is done and what still runs on red CI, an inbox tag to the group
//! session, or Stop (the review stays in the background unless stopped). No test runs on this machine. The session
//! records its verdicts, fixes what they confirm and calls finish_group again, which pushes and waits for CI only.
//! The group closes itself once CI is green at its head and every finding has a verdict. The review runs because the
//! reader started the group (invariant 6); the session page shows the phase and Stop ends it (`StopFinish`). The
//! review deadline lives in the Goals actor's tick from `review_sessions.started_ms`.

use crate::local::spans;
use tokio::sync::watch;

use super::*;
use crate::local::checks::{AtHead, LocalChecks};
use crate::local::inbox::Inbox;
use crate::local::issues::{PrHome, StoredPr};
use crate::otp::Handle;
use crate::review::pr::{GetChecks, PrActor};
use anvil_core::local::checks::{FinishCi, HeadChecks, finish_ci};
use std::time::Duration;

/// What a finish_group call runs: the first, CI and the review; after the verdicts, CI only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Round {
    Review,
    Retest,
}

/// A finish_group call Anvil let start: the goal is busy until its `Ending` drops.
pub struct Job {
    goal: String,
    n: i64,
    worktree: String,
    base: String,
    round: Round,
    /// What `publish` needs: the group, the PR's text (still `WIP:`), the store.
    running: Running,
    pr: Pr,
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    /// Turns true on Stop.
    stop: watch::Receiver<bool>,
}

/// CI at a group's head, as its checkpoint records it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ci {
    /// No CI: origin isn't on Forgejo, or no run came for the commit.
    None,
    Green,
    Red,
    /// CI has not answered yet (only for a state line on an early return).
    Running,
}

impl Ci {
    pub(in crate::local::goals) fn as_str(self) -> &'static str {
        match self {
            Ci::None => "none",
            Ci::Green => "green",
            Ci::Red => "red",
            Ci::Running => "running",
        }
    }

    /// The group may close on it.
    fn passes(self) -> bool {
        matches!(self, Ci::Green | Ci::None)
    }
}

/// What a group runs now, for the session page and goal_status (`goal_groups.finishing`; '' when nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finishing {
    Nothing,
    /// finish_group pushes (set by finish_begin).
    Push,
    /// finish_group waits for the PR's CI and the review, both still running.
    Ci,
    /// The review is done; CI still runs.
    CiLeft,
    /// CI is done; the review still runs.
    ReviewLeft,
    /// run_tests runs.
    Tests,
}

impl Finishing {
    pub fn as_str(self) -> &'static str {
        match self {
            Finishing::Nothing => "",
            Finishing::Push => "push",
            Finishing::Ci => "ci",
            Finishing::CiLeft => "ci_left",
            Finishing::ReviewLeft => "review_left",
            Finishing::Tests => "tests",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Finishing::Nothing,
            Finishing::Push,
            Finishing::Ci,
            Finishing::CiLeft,
            Finishing::ReviewLeft,
            Finishing::Tests,
        ]
        .into_iter()
        .find(|f| f.as_str() == s)
    }
}

/// What a finish_group call reports as it goes.
pub enum Step {
    /// What runs now, for the session page.
    Phase(Finishing),
    /// The first round's review, as markdown ('' when it found nothing), with CI at `head`.
    Reviewed {
        head: String,
        findings: String,
        ci: Ci,
    },
    /// CI passed at `head` after the review: the group is ready.
    Ready { head: String, ci: Ci },
}

/// A group's checkpoint, from its review stage: its commits, CI at its head, the review's findings, the session's
/// verdicts and what it fixed after. The goal page shows it as a stage; the PR's description lists every group's.
fn stage_markdown(n: i64, j: &Value) -> String {
    let field = |k: &str| j[k].as_str().unwrap_or_default().trim().to_owned();
    let list = |k: &str| -> Vec<String> {
        j[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|l| format!("- {l}\n"))
            .collect()
    };
    let mut md = match field("title") {
        t if t.is_empty() => format!("## Group {n}\n\n"),
        t => format!("## Group {n}: {t}\n\n"),
    };
    let commits = list("commits");
    if !commits.is_empty() {
        md += &format!("Commits:\n\n{}\n", commits.concat());
    }
    // The checkpoint's commit: where CI last passed (`at`), else the reviewed one.
    let head: String = match field("at") {
        at if at.is_empty() => field("head"),
        at => at,
    }
    .chars()
    .take(10)
    .collect();
    md += &match field("ci").as_str() {
        "" => String::new(),
        "none" => format!("CI at `{head}`: none (no CI for this commit)\n\n"),
        ci => format!("CI at `{head}`: {ci}\n\n"),
    };
    md += "### Review\n\n";
    let findings = field("findings");
    if findings.is_empty() {
        md += "The review found nothing.\n";
        return md;
    }
    md += &format!("{findings}\n");
    let report = field("report");
    if !report.is_empty() {
        md += &format!("\n### Verdicts\n\n{report}\n");
    }
    let fixed = list("fixed");
    if !fixed.is_empty() {
        md += &format!("\n### Fixed after the review\n\n{}", fixed.concat());
    }
    md
}

/// A group's finish state as the goal page shows it, from its `finishing, finished_head, base_fails, skips`
/// columns: what runs now, whether it may Close, the commands the reader may skip, and the skips with their reasons.
pub(in crate::local::goals) fn shown(
    (finishing, head, fails, skips): (String, String, String, String),
) -> (String, bool, Vec<String>, Vec<String>) {
    let skips: Vec<Value> = serde_json::from_str(&skips).unwrap_or_default();
    let skipped = |c: &String| skips.iter().any(|s| s["command"] == c.as_str());
    let fails: Vec<String> = serde_json::from_str(&fails).unwrap_or_default();
    (
        // Parsed where it leaves the database: an unknown phase shows as none.
        Finishing::parse(&finishing)
            .unwrap_or(Finishing::Nothing)
            .as_str()
            .to_owned(),
        !head.is_empty(),
        fails.into_iter().filter(|c| !skipped(c)).collect(),
        skips
            .iter()
            .map(|s| {
                let field = |k: &str| s[k].as_str().unwrap_or_default().to_owned();
                format!("{} — {}", field("command"), field("reason"))
            })
            .collect(),
    )
}

/// The last of the merges of the default branch that open the group's own line since `base` (a conflict at start left
/// them to the session): the group's work starts after it. None when its line doesn't open with one, so a merge of
/// main after the group's own commits never moves the base past them.
async fn synced_base(worktree: &str, base: &str, main: &str) -> Result<Option<String>, AppError> {
    let line = git_text(
        worktree,
        &[
            "rev-list",
            "--first-parent",
            "--reverse",
            &format!("{base}..HEAD"),
        ],
    )
    .await?;
    let mut found = None;
    for c in line.lines() {
        // `c^2` fails for a commit that isn't a merge: the group's own work begins there.
        let second = format!("{c}^2");
        if crate::local::git(worktree, &["merge-base", "--is-ancestor", &second, main])
            .await
            .is_err()
        {
            break;
        }
        found = Some(c.to_owned());
    }
    Ok(found)
}

fn stopped() -> AppError {
    AppError::Precondition(
        "Stopped by the reader: finish_group ended. Wait for the reader before calling it again."
            .into(),
    )
}

/// Writes what the group runs now (finish_group's phase, or `tests` for run_tests; '' when it ends), with its event:
/// [`GoalsServer::set_finishing`], and run_tests' own work off the loop.
pub(in crate::local::goals) async fn write_finishing(
    pool: &SqlitePool,
    ledger: &Ledger,
    actor: &Actor,
    goal: &str,
    n: i64,
    phase: Finishing,
) -> Result<(), AppError> {
    let phase = phase.as_str();
    let mut tx = crate::begin(pool).await?;
    sqlx::query("UPDATE goal_groups SET finishing = ? WHERE goal_id = ? AND n = ?")
        .bind(phase)
        .bind(goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
    let change = group_change(goal, n, "finishing", Value::Null, json!({ "phase": phase }));
    ledger::record(&mut tx, actor, change).await?;
    ledger.commit(tx).await
}

/// Undoes what a finish_group call leaves behind however it ends (done, refused, stopped, or the agent's call
/// dropped): the goal stops being busy and its finishing phase clears. A review it leaves running stays running.
struct Ending {
    goals: Goals,
    session: String,
    goal: String,
    n: i64,
    /// Ended in the call: nothing left for the drop.
    ended: bool,
}

impl Ending {
    /// Ends the finish before the call returns, so what follows (the group's close) finds the goal free.
    async fn end(mut self) {
        self.ended = true;
        end(
            self.goals.clone(),
            self.session.clone(),
            self.goal.clone(),
            self.n,
        )
        .await;
    }
}

/// What a finish leaves: the goal free.
async fn end(goals: Goals, session: String, goal: String, n: i64) {
    goals.finish_end(&session, &goal, n).await;
}

impl Drop for Ending {
    // The call was dropped (the session went): end it off the loop.
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let (goals, session, goal, n) = (
            self.goals.clone(),
            self.session.clone(),
            self.goal.clone(),
            self.n,
        );
        tokio::spawn(end(goals, session, goal, n));
    }
}

/// What the session is told after the review's findings.
const AFTER_FINDINGS: &str = "Next, in this order:\n\
1. Check every finding above against the code. Call record_verdicts with a report giving each finding a verdict \
(Confirmed / Partly / Not a bug / Intended), concise code evidence, and whether the change introduced it, it was \
there before, or it is deliberate scope.\n\
2. Fix every Confirmed and Partly finding (and red CI), each with a test that fails without the fix. Commit.\n\
3. Call finish_group again: Anvil pushes and waits for CI (there is no second review), and the group closes when it is \
green.";

/// finish_group: the push, then CI and (first round) the review together. Ok: what the session reads next; Err: what
/// it must fix first, or why Anvil refused.
pub async fn finish_group(
    goals: &Goals,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    inbox: &Inbox,
    session: &str,
    notes: &str,
) -> Result<String, AppError> {
    let began = spans::now_ms();
    let job = goals.finish_begin(session, notes).await?;
    let (pool, goal, n, started) = (job.pool.clone(), job.goal.clone(), job.n, spans::now_ms());
    let ending = Ending {
        goals: goals.clone(),
        session: session.to_owned(),
        goal: job.goal.clone(),
        n: job.n,
        ended: false,
    };
    let done = finish(goals, pr, checks, inbox, session, job, began).await;
    ending.end().await;
    let span = spans::Span::Finish {
        refused: done.is_err(),
    };
    spans::ran(&pool, span, &goal, n, "", started).await;
    done
}

/// How long finish waits for Local checks to pick a head up before saying why not.
const LOCAL_PICKUP: Duration = Duration::from_secs(60);
/// How long finish waits for Local checks to end before answering with them still running.
const LOCAL_AT_MOST: Duration = Duration::from_secs(60 * 60);
const LOCAL_POLL: Duration = Duration::from_secs(2);

/// CI at `head` on the PR's home (none without one), and its failing checks as lines for the session.
pub(in crate::local::goals) async fn ci_at(
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    home: Option<PrHome>,
    head: &str,
) -> Result<(Ci, String), AppError> {
    let repo = match home {
        None => return Ok((Ci::None, String::new())),
        Some(PrHome::Forgejo(repo)) => repo,
        Some(PrHome::Local(path)) => {
            let ci = local_ci(checks, &path, head).await?;
            if ci != Ci::Red {
                return Ok((ci, String::new()));
            }
            // Red: the failing jobs, read as Forgejo's are.
            let home = PrHome::Local(path);
            let (got, _) =
                crate::review::pr::wait_checks(pr, get_checks(home.key(), head), false).await?;
            let red = red_lines(&got);
            return Ok((
                Ci::Red,
                if red.is_empty() {
                    "- the Local checks failed\n".into()
                } else {
                    red
                },
            ));
        }
    };
    let (got, gave_up) = crate::review::pr::wait_checks(pr, get_checks(repo, head), true).await?;
    if got.checks.is_empty() {
        return Ok((Ci::None, String::new()));
    }
    if got.running > 0 {
        return Err(AppError::Precondition(format!(
            "{gave_up}CI at {head}: {}. Call finish_group again to keep waiting.",
            got.summary
        )));
    }
    let red = red_lines(&got);
    Ok(if red.is_empty() {
        (Ci::Green, String::new())
    } else {
        (Ci::Red, red)
    })
}

fn get_checks(repo: String, head: &str) -> GetChecks {
    GetChecks {
        repo,
        number: 0,
        sha: head.to_owned(),
    }
}

/// CI at `head` read once, without waiting: green, red, none, or still running. Used for the state line of a Stop.
async fn ci_state_at(
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    home: Option<PrHome>,
    head: &str,
) -> Result<Ci, AppError> {
    match home {
        None => Ok(Ci::None),
        Some(PrHome::Forgejo(repo)) => {
            let (got, _) =
                crate::review::pr::wait_checks(pr, get_checks(repo, head), false).await?;
            if got.checks.is_empty() {
                return Ok(Ci::None);
            }
            if got.running > 0 {
                return Ok(Ci::Running);
            }
            Ok(if red_lines(&got).is_empty() {
                Ci::Green
            } else {
                Ci::Red
            })
        }
        Some(PrHome::Local(path)) => {
            let at = checks
                .send(AtHead {
                    repo: path,
                    sha: head.to_owned(),
                })
                .await
                .map_err(crate::local::checks::down)??;
            Ok(match finish_ci(&at) {
                FinishCi::NoChecks => Ci::None,
                FinishCi::Green => Ci::Green,
                FinishCi::Red => Ci::Red,
                FinishCi::Wait => Ci::Running,
                FinishCi::Held(_) => Ci::Red,
            })
        }
    }
}

/// The group session is told this when the reader stops a review, in finish_group's answer or its inbox.
fn review_stopped(head: &str, ci: Ci) -> String {
    format!(
        "review stopped by the reader. CI at {head}: {}. Call finish_group again to review the current head.",
        ci.as_str()
    )
}

/// finish_group's answer when the reader stopped its review: the CI state read once without blocking, unless the
/// CI wait already finished (then its state is used). A Retest round has no review and keeps the old stop refusal.
async fn stopped_finish(
    review: Option<&str>,
    ci_done: &Option<Result<(Ci, String), AppError>>,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    home: Option<&PrHome>,
    head: &str,
) -> Result<String, AppError> {
    if review.is_none() {
        return Err(stopped());
    }
    let known = match ci_done {
        Some(Ok((ci, _))) => Some(*ci),
        _ => None,
    };
    let ci = match known {
        Some(ci) => ci,
        None => ci_state_at(pr, checks, home.cloned(), head)
            .await
            .unwrap_or(Ci::Running),
    };
    Ok(review_stopped(head, ci))
}

/// The failing checks, one line each with its job for job_log.
fn red_lines(got: &crate::proto::anvil::v1::GetChecksResponse) -> String {
    got.checks
        .iter()
        .filter(|c| c.group == "attention")
        .map(|c| {
            let job = if c.job_id > 0 {
                format!(" (job_log job {})", c.job_id)
            } else {
                String::new()
            };
            format!("- {}: {}{job}\n", c.name, c.label)
        })
        .collect()
}

/// The Local checks at `head` once they end: Green or Red, `None` with no workflow; refused while they can't start or
/// can't pass here.
async fn local_ci(checks: &Handle<LocalChecks>, path: &str, head: &str) -> Result<Ci, AppError> {
    let began = std::time::Instant::now();
    loop {
        let at = checks
            .send(AtHead {
                repo: path.to_owned(),
                sha: head.to_owned(),
            })
            .await
            .map_err(crate::local::checks::down)??;
        match finish_ci(&at) {
            FinishCi::NoChecks => return Ok(Ci::None),
            FinishCi::Green => return Ok(Ci::Green),
            FinishCi::Red => return Ok(Ci::Red),
            FinishCi::Held(why) => {
                return Err(AppError::Precondition(format!(
                    "The Local checks at {head} can't pass here: {why}."
                )));
            }
            FinishCi::Wait if at == HeadChecks::NotRun && began.elapsed() >= LOCAL_PICKUP => {
                return Err(AppError::Precondition(format!(
                    "The Local checks have not started at {head} after a minute (the inbox says why when Docker or \
                     act is missing). Call finish_group again to keep waiting."
                )));
            }
            FinishCi::Wait if began.elapsed() >= LOCAL_AT_MOST => {
                return Err(AppError::Precondition(format!(
                    "The Local checks at {head} are still running after 60 min. Call finish_group again to keep \
                     waiting."
                )));
            }
            FinishCi::Wait => tokio::time::sleep(LOCAL_POLL).await,
        }
    }
}

async fn finish(
    goals: &Goals,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    inbox: &Inbox,
    session: &str,
    mut job: Job,
    began: i64,
) -> Result<String, AppError> {
    let (worktree, base) = (job.worktree.clone(), job.base.clone());
    let head = git_text(&worktree, &["rev-parse", "HEAD"]).await?;
    // No commits (the group's work landed elsewhere, or it had none): nothing to push, test or review.
    if git_text(&worktree, &["rev-list", &format!("{base}..HEAD")])
        .await?
        .is_empty()
    {
        goals
            .finish_step(session, &job, Step::Ready { head, ci: Ci::None })
            .await?;
        return Ok(
            "finished: no commits since the base, so nothing to test or review. Stop here: the reader closes the \
             session (a repository session calls group_close)."
                .into(),
        );
    }
    // Close's commit checks first: a commit it would refuse never reaches origin, where its rewrite couldn't follow.
    check_commits(&worktree, &base).await?;
    // finish_begin set the phase: push.
    let pushing = spans::now_ms();
    let published = publish(&job.running, &job.pool, &job.forges, &job.ledger, &job.pr).await?;
    let span = spans::Span::Push {
        local: !published.pushed,
    };
    spans::ran(&job.pool, span, &job.goal, job.n, &head, pushing).await;
    // The review session runs while CI does (a session in the dock, CI on Forgejo). finish_group answers when both
    // are done, or returns early (below): the review it leaves running stays in the background.
    let reviewing = spans::now_ms();
    let review = match job.round {
        Round::Review => Some(
            goals
                .start_review(&job.goal, job.n, &worktree, &base, &head)
                .await?,
        ),
        Round::Retest => None,
    };
    let (pool, goal, n) = (job.pool.clone(), job.goal.clone(), job.n);
    let first = if review.is_some() {
        Finishing::Ci
    } else {
        Finishing::CiLeft
    };
    goals.phase(session, &goal, n, first).await?;
    let home_for_stop = published.home.clone();
    let waited = {
        let (pool, goal, head) = (pool.clone(), goal.clone(), head.clone());
        async move {
            let waiting = spans::now_ms();
            let got = ci_at(pr, checks, published.home, &head).await;
            let outcome = match &got {
                Ok((Ci::Green, _)) => spans::Ci::Green,
                Ok((Ci::Red, _)) => spans::Ci::Red,
                Ok((Ci::None, _)) => spans::Ci::None,
                Ok((Ci::Running, _)) | Err(_) => spans::Ci::Waiting,
            };
            spans::ran(&pool, spans::Span::Ci(outcome), &goal, n, &head, waiting).await;
            got
        }
    };
    let reviewed = {
        let review = review.clone();
        async move {
            match review {
                Some(session) => reviewed(goals, &session).await.map(Some),
                None => Ok(None),
            }
        }
    };
    let log_review = |got: &Result<Option<String>, AppError>| {
        let outcome = match got {
            Ok(Some(md)) if md.is_empty() => spans::Review::Clean,
            Ok(_) => spans::Review::Findings,
            Err(_) => spans::Review::Failed,
        };
        let span = spans::Span::Review(outcome);
        let (pool, goal, head) = (pool.clone(), goal.clone(), head.clone());
        async move { spans::ran(&pool, span, &goal, n, &head, reviewing).await }
    };
    let mut ci_fut = Box::pin(waited);
    let mut review_fut = Box::pin(reviewed);
    let mut ci_done: Option<Result<(Ci, String), AppError>> = None;
    let mut review_done: Option<Result<Option<String>, AppError>> = None;
    // A tag created since this call began is checked every half second without consuming it: the session's hook
    // still gets the message, and an old pending tag never returns a later call early.
    let mut tags = tokio::time::interval_at(tokio::time::Instant::now() + TAG_POLL, TAG_POLL);
    tags.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (ci, red, findings) = loop {
        let is_stopped = *job.stop.borrow();
        if is_stopped {
            return stopped_finish(
                review.as_deref(),
                &ci_done,
                pr,
                checks,
                home_for_stop.as_ref(),
                &head,
            )
            .await;
        }
        if ci_done.is_some() && review_done.is_some() {
            let (ci, red) = ci_done.take().expect("CI done")?;
            let findings = review_done.take().expect("review done")?;
            break (ci, red, findings);
        }
        // Red CI returns early with its failing checks unless the review has already finished to be handed back with
        // it (a later call on the same head picks the review's result up).
        if review_done.is_none()
            && matches!(&ci_done, Some(Ok((Ci::Red, _))))
            && let Some(session) = &review
        {
            match goals.review_result(session).await {
                Ok(Some(findings)) => {
                    let got = Ok(Some(findings));
                    log_review(&got).await;
                    review_done = Some(got);
                    continue;
                }
                Ok(None) => {
                    let red = match ci_done.as_ref() {
                        Some(Ok((_, red))) => red.clone(),
                        _ => String::new(),
                    };
                    let red = format!(
                        "CI is red at {head}:\n{red}\nRead each failing job with job_log, fix the cause, commit, and \
                         call finish_group again.\n\nThe review session {session} started and still runs in the \
                         background: call finish_group again on this head to pick up its result."
                    );
                    return Err(AppError::Precondition(format!("failed: {red}")));
                }
                Err(e) => {
                    let got = Err(e);
                    log_review(&got).await;
                    review_done = Some(got);
                    continue;
                }
            }
        }
        tokio::select! {
            _ = async { job.stop.wait_for(|s| *s).await.is_ok() } => {
                return stopped_finish(
                    review.as_deref(),
                    &ci_done,
                    pr,
                    checks,
                    home_for_stop.as_ref(),
                    &head,
                )
                .await;
            }
            _ = tags.tick() => {
                if inbox.pending_tags(session, began).await? {
                    let ci_state = match &ci_done {
                        Some(Ok((ci, _))) => ci.as_str(),
                        _ => Ci::Running.as_str(),
                    };
                    let review_state = match (&review, &review_done) {
                        (Some(id), Some(Ok(_))) => format!("review session {id} finished"),
                        (Some(id), Some(Err(_))) => format!("review session {id} ended without a result"),
                        (Some(id), None) => format!("review session {id} still runs"),
                        (None, _) => "no review this round".to_owned(),
                    };
                    return Ok(format!(
                        "finish_group returned early: an inbox message tagged this session. CI at {head}: {ci_state}; \
                         {review_state}. Read the message, then call finish_group again to collect what is left."
                    ));
                }
            }
            res = ci_fut.as_mut(), if ci_done.is_none() => {
                let done = res.is_ok();
                ci_done = Some(res);
                if done && review_done.is_none() && review.is_some() {
                    goals.phase(session, &goal, n, Finishing::ReviewLeft).await?;
                }
            }
            res = review_fut.as_mut(), if review_done.is_none() => {
                if review.is_some() {
                    log_review(&res).await;
                }
                let ci_left = ci_done.is_none();
                review_done = Some(res);
                if ci_left {
                    goals.phase(session, &goal, n, Finishing::CiLeft).await?;
                }
            }
        }
    };
    let red = if ci == Ci::Red {
        format!(
            "CI is red at {head}:\n{red}\nRead each failing job with job_log, fix the cause, commit, and call \
             finish_group again."
        )
    } else {
        String::new()
    };
    let Some(findings) = findings else {
        if !red.is_empty() {
            return Err(AppError::Precondition(format!("failed: {red}")));
        }
        goals
            .finish_step(session, &job, Step::Ready { head, ci })
            .await?;
        return Ok(format!(
            "finished: {}. Stop here: the reader closes the session (a repository session calls group_close).",
            passed(ci)
        ));
    };
    goals
        .finish_step(
            session,
            &job,
            Step::Reviewed {
                head,
                findings: findings.clone(),
                ci,
            },
        )
        .await?;
    match (findings.is_empty(), red.is_empty()) {
        (true, true) => Ok(format!(
            "finished: {} and the review found nothing. Stop here: the reader closes the session (a repository \
             session calls group_close).",
            passed(ci)
        )),
        (true, false) => Err(AppError::Precondition(format!(
            "failed: {red}\n\nThe review found nothing."
        ))),
        (false, _) => Ok(format!(
            "{}\n\nThe review found:\n\n{findings}\n\n---\n\n{AFTER_FINDINGS}",
            if red.is_empty() {
                format!("{}.", passed(ci))
            } else {
                red
            }
        )),
    }
}

/// The review session's findings once it records them ('' when it found nothing). The overall review deadline is
/// enforced by the Goals actor's tick (from `review_sessions.started_ms` and Settings › AI's review time limit), so it
/// also ends a review left running after an early return.
async fn reviewed(goals: &Goals, session: &str) -> Result<String, AppError> {
    loop {
        if let Some(findings) = goals.review_result(session).await? {
            return Ok(findings);
        }
        tokio::time::sleep(REVIEW_POLL).await;
    }
}

/// How often finish_group looks for the review session's report.
const REVIEW_POLL: Duration = Duration::from_millis(500);
/// How often finish_group checks whether an inbox message tags the group session.
const TAG_POLL: Duration = Duration::from_millis(500);

/// An unrecorded, unfailed review session still live for a goal, for the one Stop action.
#[derive(Clone)]
pub(in crate::local::goals) struct ActiveReview {
    pub(in crate::local::goals) session: String,
    pub(in crate::local::goals) goal: String,
    pub(in crate::local::goals) n: i64,
    pub(in crate::local::goals) head: String,
}

/// One unrecorded, unfailed review session still live for `goal` (if any), read off the actor loop.
pub(in crate::local::goals) async fn review_for_goal(
    pool: &SqlitePool,
    terminals: &Terminals,
    goal: &str,
) -> Result<Option<ActiveReview>, AppError> {
    let rows: Vec<(String, String, i64, String)> = sqlx::query_as(
        "SELECT session_id, goal_id, n, head FROM review_sessions \
         WHERE goal_id = ? AND recorded_ms IS NULL AND failed_ms IS NULL AND failure IS NULL \
         ORDER BY started_ms DESC",
    )
    .bind(goal)
    .fetch_all(pool)
    .await?;
    for (session, goal, n, head) in rows {
        if terminals.purpose_live(&session).await? {
            return Ok(Some(ActiveReview {
                session,
                goal,
                n,
                head,
            }));
        }
    }
    Ok(None)
}

/// The slow half of the one Stop action, run off the Goals actor loop: ends the active review through Terminals, and
/// when no finish wait is active and `notify` is set, tells the group session in its inbox tagged to it.
#[allow(clippy::too_many_arguments)]
pub(in crate::local::goals) async fn finish_stop(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &Inbox,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    review: Option<ActiveReview>,
    wait_active: bool,
    notify: bool,
) -> Result<(), AppError> {
    let Some(review) = review else {
        return Ok(());
    };
    terminals.end(&review.session, "cancelled").await?;
    if !wait_active && notify {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT COALESCE(gg.session_id, ''), g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE gg.goal_id = ? AND gg.n = ?",
        )
        .bind(&review.goal)
        .bind(review.n)
        .fetch_optional(pool)
        .await?;
        if let Some((session, cwd)) = row
            && !session.is_empty()
        {
            let ci = goal_ci_state(pool, pr, checks, &review).await;
            let message = crate::local::inbox::Message {
                actor: Actor::System("anvil"),
                body: review_stopped(&review.head, ci),
                tags: vec![session],
                questions: vec![],
                info: false,
            };
            inbox
                .start_thread(&cwd, "Review stopped by the reader", message)
                .await?;
        }
    }
    Ok(())
}

/// CI at the review's head read once without blocking, from the goal's PR home.
async fn goal_ci_state(
    pool: &SqlitePool,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    review: &ActiveReview,
) -> Ci {
    let pr_url: Option<String> = sqlx::query_scalar(
        "SELECT COALESCE(pr_url, '') FROM goal_groups WHERE goal_id = ? AND n = ?",
    )
    .bind(&review.goal)
    .bind(review.n)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some(pr_url) = pr_url else {
        return Ci::Running;
    };
    let home = if pr_url.is_empty() {
        None
    } else {
        match crate::local::issues::stored_pr(pool, &pr_url).await {
            Ok(StoredPr::Found(home, _)) => Some(home),
            _ => return Ci::Running,
        }
    };
    ci_state_at(pr, checks, home, &review.head)
        .await
        .unwrap_or(Ci::Running)
}

/// What a passing CI says.
fn passed(ci: Ci) -> &'static str {
    match ci {
        Ci::Green => "CI is green at the head",
        _ => "there is no CI for this commit",
    }
}

impl GoalsServer {
    /// The session's review stage for group `n`: its number and JSON.
    async fn review_stage(
        &self,
        goal: &str,
        n: i64,
        session: &str,
    ) -> Result<Option<(i64, Value)>, AppError> {
        let row: Option<(i64, String)> = sqlx::query_as(
            "SELECT n, json FROM goal_stages WHERE goal_id = ? AND stage = 'review' \
             AND json_extract(json, '$.group') = ? AND json_extract(json, '$.session') = ? ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .bind(n)
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(n, j)| (n, serde_json::from_str(&j).unwrap_or_default())))
    }

    /// A checkpoint's group title and commits (their subjects, oldest first; merges of the default branch left out).
    async fn checkpoint_of(
        &self,
        goal: &str,
        n: i64,
        head: &str,
    ) -> Result<(String, Vec<String>), AppError> {
        let (title, worktree, base): (String, String, String) = sqlx::query_as(
            "SELECT title, worktree, base FROM goal_groups WHERE goal_id = ? AND n = ?",
        )
        .bind(goal)
        .bind(n)
        .fetch_one(self.pool())
        .await?;
        let range = format!("{base}..{head}");
        let log = git_text(
            &worktree,
            &["log", "--no-merges", "--reverse", "--format=%s", &range],
        )
        .await?;
        Ok((title, log.lines().map(str::to_owned).collect()))
    }

    /// Writes the review stage in the caller's transaction (its caller records the change).
    async fn set_review_stage(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        group: i64,
        stage: i64,
        j: &Value,
    ) -> Result<(), AppError> {
        sqlx::query(
            "UPDATE goal_stages SET json = ?, markdown = ? WHERE goal_id = ? AND stage = 'review' AND n = ?",
        )
        .bind(j.to_string())
        .bind(stage_markdown(group, j))
        .bind(goal)
        .bind(stage)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// What finish_group or run_tests runs now, for the session page.
    pub(in crate::local::goals) async fn set_finishing(
        &self,
        actor: &Actor,
        goal: &str,
        n: i64,
        phase: Finishing,
    ) -> Result<(), AppError> {
        write_finishing(&self.pool, &self.ledger, actor, goal, n, phase).await
    }

    async fn finish_begin(&mut self, session: &str, notes: &str) -> Result<Job, AppError> {
        let r = self.running(session).await?;
        if !self.has_steps(&r.goal, r.n).await? {
            return Err(AppError::Precondition(
                "This group has no steps yet: propose your plan with its steps (propose_steps) and wait for its approval first.".into(),
            ));
        }
        if let Some((id, _)) = self.next_step(&r.goal, r.n).await? {
            let step: Option<(i64, String)> = sqlx::query_as(
                "SELECT condition, text FROM goal_steps WHERE goal_id = ? AND group_n = ? AND id = ? \
                 AND replaced_ms IS NULL",
            )
            .bind(&r.goal)
            .bind(r.n)
            .bind(&id)
            .fetch_optional(self.pool())
            .await?;
            if let Some((1, text)) = step {
                return Err(AppError::Precondition(format!(
                    "Approval condition {id} ({text:?}) is still open: every condition must be resolved before \
                     finish_group. Call complete_step with `evidence` for {id}, or record_deviation with `condition` \
                     set to {id:?} and why the condition is not met."
                )));
            }
            return Err(AppError::Precondition(format!(
                "Step {id} is still open: every step must pass before finish_group."
            )));
        }
        on_branch(&r.worktree, &r.branch).await?;
        let status = git_text(&r.worktree, &["status", "--porcelain"]).await?;
        if !status.is_empty() {
            return Err(AppError::Precondition(format!(
                "Commit or remove these first: finish_group tests and reviews the commits.\n\n{status}"
            )));
        }
        let mut r = r;
        // A conflict at start left the merge of the default branch to the session: its merge commit, not the start,
        // is where the group's own work begins, so what the default branch brought in is neither tested nor reviewed.
        let main = base_branch(self.pool(), &r.goal, &r.cwd).await?;
        if let Some(merged) = synced_base(&r.worktree, &r.base, &main).await? {
            sqlx::query("UPDATE goal_groups SET base = ? WHERE goal_id = ? AND n = ?")
                .bind(&merged)
                .bind(&r.goal)
                .bind(r.n)
                .execute(self.pool())
                .await?;
            r.base = merged;
        }
        let round = match self.review_stage(&r.goal, r.n, session).await? {
            None => Round::Review,
            Some((_, j))
                if !j["findings"].as_str().unwrap_or_default().is_empty()
                    && j["report"].as_str().unwrap_or_default().is_empty() =>
            {
                return Err(AppError::Precondition(
                    "Record your verdicts first: call record_verdicts with a verdict for each finding, fix the \
                     Confirmed and Partly ones, then call finish_group again."
                        .into(),
                ));
            }
            Some(_) => Round::Retest,
        };
        self.refuse_ending(&r.goal)?;
        if !self.busy.insert(r.goal.clone()) {
            return Err(AppError::Precondition(
                "This goal's group is busy (a verify, a start or a finish_group): wait for it."
                    .into(),
            ));
        }
        let written = async {
            let mut tx = crate::begin(self.pool()).await?;
            // Each run starts with nothing to skip: a red run lists its base failures again. After the review the PR's
            // notes are the first round's, when it had any; the fixes list under "Fixed after the review" (bug
            // f0746de4). The event records the notes kept.
            let stored: String = sqlx::query_scalar(
                "UPDATE goal_groups SET finishing = ?, finished_head = '', base_fails = '[]', \
                 notes = CASE WHEN ? = '' OR (? AND notes != '') THEN notes ELSE ? END WHERE goal_id = ? AND n = ? \
                 RETURNING notes",
            )
            .bind(Finishing::Push.as_str())
            .bind(notes.trim())
            .bind(round == Round::Retest)
            .bind(notes.trim())
            .bind(&r.goal)
            .bind(r.n)
            .fetch_one(&mut *tx)
            .await?;
            let round = if round == Round::Review {
                "review"
            } else {
                "retest"
            };
            let to = json!({ "phase": "push", "round": round, "notes": stored });
            let change = group_change(&r.goal, r.n, "finishing", Value::Null, to);
            ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
            self.ledger.commit(tx).await
        }
        .await;
        // The PR's text at the push, with the notes just kept: still `WIP:`, as the goal isn't done until this group
        // closes.
        let pr = match written {
            Ok(()) => self.pr_text(&r.goal).await,
            Err(e) => Err(e),
        };
        let pr = match pr {
            Ok(pr) => pr,
            Err(e) => {
                self.busy.remove(&r.goal);
                // The phase written above ends with the call: the pages don't show a push that never runs.
                let actor = Actor::Session(session.to_owned());
                if let Err(u) = self
                    .set_finishing(&actor, &r.goal, r.n, Finishing::Nothing)
                    .await
                {
                    eprintln!("anvil: clearing finish_group's state failed: {u:?}");
                }
                return Err(e);
            }
        };
        let (tx, stop) = watch::channel(false);
        self.stops.insert(r.goal.clone(), tx);
        Ok(Job {
            goal: r.goal.clone(),
            n: r.n,
            worktree: r.worktree.clone(),
            base: r.base.clone(),
            round,
            running: r,
            pr,
            pool: self.pool.clone(),
            forges: self.forges.clone(),
            ledger: self.ledger.clone(),
            stop,
        })
    }

    async fn finish_step(
        &mut self,
        session: &str,
        goal: &str,
        n: i64,
        step: Step,
    ) -> Result<(), AppError> {
        let actor = Actor::Session(session.to_owned());
        match step {
            Step::Phase(p) => self.set_finishing(&actor, goal, n, p).await,
            Step::Reviewed { head, findings, ci } => {
                let (title, commits) = self.checkpoint_of(goal, n, &head).await?;
                let j = json!({
                    "group": n, "session": session, "head": head, "findings": findings, "report": "",
                    "ci": ci.as_str(), "title": title, "commits": commits,
                });
                self.put_stage(session, goal, "review", &stage_markdown(n, &j), &j)
                    .await?;
                if !findings.is_empty() || !ci.passes() {
                    return Ok(());
                }
                let mut tx = crate::begin(self.pool()).await?;
                self.ready(&mut tx, &actor, goal, n, &head).await?;
                self.ledger.commit(tx).await
            }
            Step::Ready { head, ci } => {
                let mut tx = crate::begin(self.pool()).await?;
                if let Some((stage, mut j)) = self.review_stage(goal, n, session).await?
                    && let Some(reviewed) = j["head"]
                        .as_str()
                        .filter(|h| !h.is_empty())
                        .map(str::to_owned)
                {
                    j["ci"] = json!(ci.as_str());
                    // `head` stays the reviewed commit, which the fixes count from.
                    j["at"] = json!(head);
                    j["commits"] = json!(self.checkpoint_of(goal, n, &head).await?.1);
                    let worktree: String = sqlx::query_scalar(
                        "SELECT worktree FROM goal_groups WHERE goal_id = ? AND n = ?",
                    )
                    .bind(goal)
                    .bind(n)
                    .fetch_one(self.pool())
                    .await?;
                    let range = format!("{reviewed}..{head}");
                    let log =
                        git_text(&worktree, &["log", "--reverse", "--format=%s", &range]).await?;
                    j["fixed"] = json!(log.lines().collect::<Vec<_>>());
                    self.set_review_stage(&mut tx, goal, n, stage, &j).await?;
                }
                // The "finished" event records the head; the fixes are in the stage it points at.
                self.ready(&mut tx, &actor, goal, n, &head).await?;
                self.ledger.commit(tx).await
            }
        }
    }

    /// The group may Close at `head`, in the caller's transaction.
    async fn ready(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        actor: &Actor,
        goal: &str,
        n: i64,
        head: &str,
    ) -> Result<(), AppError> {
        sqlx::query("UPDATE goal_groups SET finished_head = ? WHERE goal_id = ? AND n = ?")
            .bind(head)
            .bind(goal)
            .bind(n)
            .execute(&mut **tx)
            .await?;
        let notes: String =
            sqlx::query_scalar("SELECT notes FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(goal)
                .bind(n)
                .fetch_one(&mut **tx)
                .await?;
        let change = group_change(
            goal,
            n,
            "finished",
            Value::Null,
            json!({ "notes": notes, "head": head }),
        );
        ledger::record(tx, actor, change).await
    }

    async fn finish_end(&mut self, session: &str, goal: &str, n: i64) {
        self.busy.remove(goal);
        self.stops.remove(goal);
        let actor = Actor::Session(session.to_owned());
        if let Err(e) = self
            .set_finishing(&actor, goal, n, Finishing::Nothing)
            .await
        {
            eprintln!("anvil: clearing finish_group's state failed: {e:?}");
        }
    }

    async fn record_verdicts(&self, session: &str, report: &str) -> Result<(), AppError> {
        let r = self.running(session).await?;
        let Some((stage, mut j)) = self.review_stage(&r.goal, r.n, session).await? else {
            return Err(AppError::Precondition(
                "No review to give verdicts on: call finish_group first.".into(),
            ));
        };
        if j["findings"].as_str().unwrap_or_default().is_empty() {
            return Err(AppError::Precondition(
                "The review found nothing: there are no verdicts to record.".into(),
            ));
        }
        let report = report.trim();
        if report.is_empty() {
            return Err(AppError::Invalid(
                "Give each finding a verdict (Confirmed / Partly / Not a bug / Intended) with its evidence.".into(),
            ));
        }
        j["report"] = json!(report);
        let mut tx = crate::begin(self.pool()).await?;
        self.set_review_stage(&mut tx, &r.goal, r.n, stage, &j)
            .await?;
        let change = group_change(
            &r.goal,
            r.n,
            "verdicts",
            Value::Null,
            json!({ "stage": "review", "n": stage }),
        );
        ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        self.ledger.commit(tx).await
    }

    /// One unrecorded, unfailed review session still live for `goal` (if any).
    pub(in crate::local::goals) async fn active_review_for_goal(
        &self,
        goal: &str,
    ) -> Result<Option<ActiveReview>, AppError> {
        review_for_goal(self.pool(), &self.terminals, goal).await
    }

    /// One unrecorded, unfailed review session still live for `session` (if any).
    pub(in crate::local::goals) async fn active_review_for_session(
        &self,
        session: &str,
    ) -> Result<Option<ActiveReview>, AppError> {
        let row: Option<(String, String, i64, String)> = sqlx::query_as(
            "SELECT session_id, goal_id, n, head FROM review_sessions \
             WHERE session_id = ? AND recorded_ms IS NULL AND failed_ms IS NULL AND failure IS NULL",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some((session, goal, n, head)) = row else {
            return Ok(None);
        };
        Ok(self
            .terminals
            .purpose_live(&session)
            .await?
            .then_some(ActiveReview {
                session,
                goal,
                n,
                head,
            }))
    }

    /// The reader skips a red test command that also fails on the base, with a reason.
    async fn skip_test(
        &self,
        goal: &str,
        n: i64,
        command: &str,
        reason: &str,
        actor: &Actor,
    ) -> Result<(), AppError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AppError::Invalid("Say why the test may be skipped.".into()));
        }
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT base_fails, skips FROM goal_groups WHERE goal_id = ? AND n = ? AND state = 'running'")
                .bind(goal)
                .bind(n)
                .fetch_optional(self.pool())
                .await?;
        let Some((fails, skips)) = row else {
            return Err(AppError::Precondition("The group is not running.".into()));
        };
        let fails: Vec<String> = serde_json::from_str(&fails).unwrap_or_default();
        if !fails.iter().any(|f| f == command) {
            return Err(AppError::Precondition(format!(
                "`{command}` did not fail on the base in the last finish_group: only such a test may be skipped."
            )));
        }
        let mut skips: Vec<Value> = serde_json::from_str(&skips).unwrap_or_default();
        skips.retain(|s| s["command"] != command);
        skips.push(json!({ "command": command, "reason": reason }));
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query("UPDATE goal_groups SET skips = ? WHERE goal_id = ? AND n = ?")
            .bind(json!(skips).to_string())
            .bind(goal)
            .bind(n)
            .execute(&mut *tx)
            .await?;
        let change = group_change(
            goal,
            n,
            "skipped",
            Value::Null,
            json!({ "command": command, "reason": reason }),
        );
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }
}

impl HandleCall<goal::FinishBegin> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::FinishBegin,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::FinishBegin> {
        Reply::now(self.finish_begin(&m.session, &m.notes).await)
    }
}

impl HandleCall<goal::FinishStep> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::FinishStep,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::FinishStep> {
        Reply::now(self.finish_step(&m.session, &m.goal, m.n, m.step).await)
    }
}

impl HandleCall<goal::FinishEnd> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::FinishEnd,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::FinishEnd> {
        self.finish_end(&m.session, &m.goal, m.n).await;
        Reply::now(())
    }
}

impl HandleCall<goal::RecordVerdicts> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordVerdicts,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordVerdicts> {
        Reply::now(self.record_verdicts(&m.session, &m.report).await)
    }
}

impl HandleCall<goal::StopFinish> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StopFinish,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StopFinish> {
        let wait_active = self.stops.contains_key(&m.goal_id);
        let review = match self.active_review_for_goal(&m.goal_id).await {
            Ok(review) => review,
            Err(e) => return Reply::now(Err(e)),
        };
        if review.is_none() && !wait_active {
            return Reply::now(Err(AppError::Precondition(
                "finish_group is not running for this goal.".into(),
            )));
        }
        if wait_active && let Some(tx) = self.stops.get(&m.goal_id) {
            tx.send_replace(true);
        }
        let Some(review) = review else {
            return Reply::now(Ok(()));
        };
        let (pool, terminals, inbox, pr, checks) = (
            self.pool.clone(),
            self.terminals.clone(),
            self.inbox.clone(),
            self.pr.clone(),
            self.local_checks.clone(),
        );
        Reply::then(async move {
            let result = finish_stop(
                &pool,
                &terminals,
                &inbox,
                &pr,
                &checks,
                Some(review),
                wait_active,
                true,
            )
            .await;
            move |_: &mut GoalsServer| result
        })
    }
}

impl HandleCall<goal::SkipTest> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::SkipTest,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::SkipTest> {
        let actor = m.session.map_or(Actor::Reader, Actor::Session);
        Reply::now(
            self.skip_test(&m.goal_id, m.n, &m.command, &m.reason, &actor)
                .await,
        )
    }
}

impl Goals {
    async fn finish_begin(&self, session: &str, notes: &str) -> Result<Job, AppError> {
        let msg = goal::FinishBegin {
            session: session.to_owned(),
            notes: notes.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Notes what group `n`'s finish_group waits on now.
    async fn phase(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        phase: Finishing,
    ) -> Result<(), AppError> {
        let msg = goal::FinishStep {
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
            step: Step::Phase(phase),
        };
        self.server.send(msg).await.map_err(down)?
    }

    async fn finish_step(&self, session: &str, job: &Job, step: Step) -> Result<(), AppError> {
        let msg = goal::FinishStep {
            session: session.to_owned(),
            goal: job.goal.clone(),
            n: job.n,
            step,
        };
        self.server.send(msg).await.map_err(down)?
    }

    async fn finish_end(&self, session: &str, goal: &str, n: i64) {
        let msg = goal::FinishEnd {
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
        };
        if let Err(e) = self.server.send(msg).await {
            eprintln!("anvil: ending finish_group failed: {e}");
        }
    }

    /// record_verdicts: the session's verdict report on its review's findings.
    pub async fn record_verdicts(&self, session: &str, report: &str) -> Result<(), AppError> {
        let msg = goal::RecordVerdicts {
            session: session.to_owned(),
            report: report.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Stop on the session page while finish_group runs its tests or review.
    pub async fn stop_finish(&self, goal_id: &str) -> Result<(), AppError> {
        let msg = goal::StopFinish {
            goal_id: goal_id.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader skips a red test that also fails on the base.
    pub async fn skip_test(
        &self,
        goal_id: &str,
        n: i64,
        command: &str,
        reason: &str,
        session: Option<&str>,
    ) -> Result<(), AppError> {
        let msg = goal::SkipTest {
            goal_id: goal_id.to_owned(),
            n,
            command: command.to_owned(),
            reason: reason.to_owned(),
            session: session.map(str::to_owned),
        };
        self.server.send(msg).await.map_err(down)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_review_stage_reads_findings_then_verdicts_then_fixes() {
        let j = json!({ "findings": "# Code Review\n\n- a bug", "report": "Confirmed: a bug.", "fixed": ["Fix a"] });
        let md = stage_markdown(2, &j);
        let at = |s: &str| md.find(s).unwrap_or_else(|| panic!("{s} in {md}"));
        assert!(
            at("a bug") < at("## Verdicts")
                && at("Confirmed") < at("## Fixed")
                && at("- Fix a") > 0
        );
        assert!(stage_markdown(1, &json!({ "findings": "" })).contains("found nothing"));
    }
}
