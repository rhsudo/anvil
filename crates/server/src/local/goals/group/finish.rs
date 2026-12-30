//! finish_group: before a group closes, Anvil runs the tests its commits touch (scripts/test-changed.sh, in CI's
//! container where the repository has one), then one review of its commits against the group's base; a clean review
//! closes the group, which pushes it to the goal's PR. It never waits on CI: the PR stays `WIP:`, and its CI runs when
//! the prefix comes off. It returns early with the failing tests, on an inbox tag to the group session once the review
//! runs, or on Stop (the review stays in the background unless stopped). The session records its verdicts, fixes what
//! they confirm and calls finish_group again: the touched tests on the fixes, no second review. The review runs because
//! the reader started the group (invariant 6); the session page shows the phase and Stop ends it (`StopFinish`). The
//! review deadline lives in the Goals actor's tick, from the review's start (its turn, when it waited for one).

use crate::local::spans;
use tokio::sync::watch;

use super::*;
use crate::local::causes::{Causes, Fix, listed};
use crate::local::inbox::Inbox;
use std::time::Duration;

/// Runs the tests of the files changed since the ref it is given, where a repository has it.
pub(in crate::local::goals) const TOUCHED: &str = "scripts/test-changed.sh";

/// A finish_group call Anvil let start: the goal is busy until its `Ending` drops.
pub struct Job {
    goal: String,
    n: i64,
    cwd: String,
    worktree: String,
    base: String,
    /// The commit it started on: what its tests and review are of.
    head: String,
    /// Whether this call reviews: the first does; after the verdicts, only the fixes' touched tests run.
    reviews: bool,
    /// The touched tests passed at `head` in an earlier call (its review started, which only follows them).
    tested: bool,
    pool: SqlitePool,
    /// Turns true on Stop.
    stop: watch::Receiver<bool>,
}

/// What a group's work fixes, and where its commits are.
#[derive(Clone, Debug)]
pub struct Fixing {
    /// The goal's own issue, a lane group's (`Issues:`) and, at the goal's last group, the issues the goal covers.
    pub issues: Vec<String>,
    pub worktree: String,
    pub base: String,
}

/// The touched tests at a group's head, as its checkpoint records them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Touched {
    Passed,
    /// The repository has no scripts/test-changed.sh, or the group no commits.
    None,
}

impl Touched {
    fn as_str(self) -> &'static str {
        match self {
            Touched::Passed => "passed",
            Touched::None => "none",
        }
    }

    /// What finish_group's answer says of them.
    fn words(self) -> String {
        match self {
            Touched::Passed => "the touched tests passed".into(),
            Touched::None => format!("no tests ran (this repository has no {TOUCHED})"),
        }
    }
}

/// What a group runs now, for the session page and goal_status (`goal_groups.finishing`; '' when nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finishing {
    Nothing,
    /// finish_group runs the touched tests (set by finish_begin).
    Touched,
    /// finish_group waits for the review.
    Review,
    /// run_tests runs.
    Tests,
    /// final_gate runs the facts' tests, at the head and at the base.
    GoalVerify,
    /// final_gate waits for the AI review of the whole diff.
    FinalReview,
}

impl Finishing {
    pub fn as_str(self) -> &'static str {
        match self {
            Finishing::Nothing => "",
            Finishing::Touched => "touched",
            Finishing::Review => "review",
            Finishing::Tests => "tests",
            Finishing::GoalVerify => "goal_verify",
            Finishing::FinalReview => "final_review",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Finishing::Nothing,
            Finishing::Touched,
            Finishing::Review,
            Finishing::Tests,
            Finishing::GoalVerify,
            Finishing::FinalReview,
        ]
        .into_iter()
        .find(|f| f.as_str() == s)
    }
}

/// What a finish_group call reports as it goes.
pub enum Step {
    /// What runs now, for the session page.
    Phase(Finishing),
    /// How the touched tests' run ended, for the reader when their container could not start.
    Tested {
        cwd: String,
        ran: Ran,
        output: String,
    },
    /// The review, as markdown ('' when it found nothing), of `head`.
    Reviewed {
        head: String,
        findings: String,
        touched: Touched,
    },
    /// After the verdicts, nothing left at `head`: the group is ready.
    Ready { head: String, touched: Touched },
}

/// A group's checkpoint, from its review stage: its commits, the touched tests at its head, the review's findings, the session's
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
    // The checkpoint's commit: where the tests last passed (`at`), else the reviewed one.
    let head: String = match field("at") {
        at if at.is_empty() => field("head"),
        at => at,
    }
    .chars()
    .take(10)
    .collect();
    md += &match field("tests").as_str() {
        "" => String::new(),
        "none" => format!("Touched tests at `{head}`: none (no {TOUCHED})\n\n"),
        tests => format!("Touched tests at `{head}`: {tests}\n\n"),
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

/// What runs now as the goal page shows it, parsed where it leaves the database: an unknown phase shows as none.
pub(in crate::local::goals) fn shown(finishing: &str) -> String {
    Finishing::parse(finishing)
        .unwrap_or(Finishing::Nothing)
        .as_str()
        .to_owned()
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

pub(in crate::local::goals) fn stopped() -> AppError {
    AppError::Precondition(
        "Stopped by the reader: finish_group ended. Wait for the reader before calling it again."
            .into(),
    )
}

/// Undoes what a finish_group call leaves behind however it ends (done, refused, stopped, or the agent's call
/// dropped): the goal stops being busy and its finishing phase clears. A review it leaves running stays running.
pub(in crate::local::goals) struct Ending {
    goals: Goals,
    session: String,
    goal: String,
    n: i64,
    /// Ended in the call: nothing left for the drop.
    ended: bool,
}

impl Ending {
    pub(in crate::local::goals) fn new(goals: &Goals, session: &str, goal: &str, n: i64) -> Self {
        Self {
            goals: goals.clone(),
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
            ended: false,
        }
    }

    /// Ends the finish before the call returns, so what follows (the group's close) finds the goal free.
    pub(in crate::local::goals) async fn end(mut self) {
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

/// record_verdicts without a report.
pub(in crate::local::goals) const NO_VERDICTS: &str =
    "Give each finding a verdict (Confirmed / Partly / Not a bug / Intended) with its evidence.";

/// What the session is told after the review's findings.
const AFTER_FINDINGS: &str = "Next, in this order:\n\
1. Check every finding above against the code. Call record_verdicts with a report giving each finding a verdict \
(Confirmed / Partly / Not a bug / Intended), concise code evidence, and whether the change introduced it, it was \
there before, or it is deliberate scope.\n\
2. Fix every Confirmed and Partly finding, and every other place in the goal's change with the same cause, each with a \
test that fails without the fix. A finding's `Fix:` is a suggestion: check it first. Commit.\n\
3. Call finish_group again: Anvil runs the tests the fixes touch (there is no second review), and the group closes when \
they pass.";

/// finish_group: the touched tests, then (first round) the review. Ok: what the session reads next; Err: what it must
/// fix first, or why Anvil refused.
pub async fn finish_group(
    goals: &Goals,
    inbox: &Inbox,
    terminals: &Terminals,
    causes: (&Issues, &Causes),
    session: &str,
    notes: &str,
) -> Result<String, AppError> {
    let began = spans::now_ms();
    let job = goals.finish_begin(session, notes).await?;
    let (pool, goal, n, started) = (job.pool.clone(), job.goal.clone(), job.n, spans::now_ms());
    let ending = Ending::new(goals, session, &job.goal, job.n);
    // Off the actors' loops: git reads the candidates, and the issues actor may be waiting on this one.
    let done = match causes_named(goals, causes, session).await {
        Ok(()) => finish(goals, inbox, terminals, session, job, began).await,
        Err(e) => Err(e),
    };
    ending.end().await;
    let span = spans::Span::Finish {
        refused: done.is_err(),
    };
    spans::ran(&pool, span, &goal, n, "", started).await;
    done
}

/// Refuses while a bug the group fixes has no cause, naming each and the changes git finds behind the fixed lines.
async fn causes_named(
    goals: &Goals,
    (issues, causes): (&Issues, &Causes),
    session: &str,
) -> Result<(), AppError> {
    let fixing = goals.fixing(session).await?;
    let open = issues.uncaused(fixing.issues).await?;
    if open.is_empty() {
        return Ok(());
    }
    let bugs: Vec<String> = open
        .iter()
        .map(|b| {
            let id = if b.key.is_empty() { &b.id } else { &b.key };
            format!("- {id}: {}", b.title)
        })
        .collect();
    // The hint never stands in the way of the answer.
    let hint = match causes
        .candidates(&fixing.worktree, &Fix::Since(fixing.base))
        .await
    {
        Ok(all) => listed(&all),
        Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
            format!("The candidates couldn't be read: {m}")
        }
        Err(e) => return Err(e),
    };
    Err(AppError::Precondition(format!(
        "refused: name what caused each bug this group fixes, then call finish_group again. No test ran and no review \
         started. Without a cause:\n{}\n\n{hint}\n\nCall bug_cause for each with its `id` and one of: `pr` (the merged \
         pull request that caused it), `commit` (one pushed straight to the default branch), or `none` with the reason \
         no merged change did (\"it never worked\", \"flaky\").",
        bugs.join("\n")
    )))
}

/// The group session is told this when the reader stops a review, in finish_group's answer or its inbox.
fn review_stopped(head: &str) -> String {
    format!(
        "review stopped by the reader at {head}. Call finish_group again to review the current head."
    )
}

/// Refuses when the group's commits or files changed while its tests ran: they tested something else.
pub(in crate::local::goals) async fn unchanged(
    worktree: &str,
    head: &str,
    tool: &str,
) -> Result<(), AppError> {
    let now = git_text(worktree, &["rev-parse", "HEAD"]).await?;
    let status = git_text(worktree, &["status", "--porcelain"]).await?;
    if now == head && status.is_empty() {
        return Ok(());
    }
    Err(AppError::Precondition(format!(
        "The tests ran on changing code: they started at {head}, and now HEAD is {now}{}. Nothing counts as tested and \
         no review started. Commit what belongs to the work, then call {tool} again and change nothing until it \
         answers.",
        if status.is_empty() {
            String::new()
        } else {
            format!(" with uncommitted changes:\n\n{status}\n\n")
        }
    )))
}

/// The tests the group's commits touch, at the job's head: run once per head, before its review.
async fn touched_tests(goals: &Goals, session: &str, job: &mut Job) -> Result<Touched, AppError> {
    if !Path::new(&job.worktree).join(TOUCHED).is_file() {
        return Ok(Touched::None);
    }
    if job.tested {
        return Ok(Touched::Passed);
    }
    let commit = format!("{}^{{commit}}", job.base);
    let base = git_text(&job.worktree, &["rev-parse", &commit]).await?;
    let command = format!("{TOUCHED} {base}");
    // Dropping the run on Stop kills everything it started.
    let (ran, output) = tokio::select! {
        ran = run_verify(&job.cwd, &job.worktree, &command, VERIFY_LIMIT) => ran,
        _ = job.stop.wait_for(|s| *s) => return Err(stopped()),
    };
    let said = output.trim().to_owned();
    let cwd = job.cwd.clone();
    goals
        .finish_step(session, job, Step::Tested { cwd, ran, output })
        .await?;
    let head = &job.head;
    match ran {
        Ran::Passed => {}
        Ran::Failed => {
            return Err(AppError::Precondition(format!(
                "failed: the touched tests fail at {head}, so no review started:\n\n{said}\n\nFix the cause, commit, \
                 and call finish_group again."
            )));
        }
        Ran::NoContainer => {
            return Err(AppError::Precondition(format!(
                "failed: the touched tests' container could not start, so nothing ran and no review started:\n\n\
                 {said}\n\nThe reader is told; call finish_group again once its cause is fixed."
            )));
        }
    }
    unchanged(&job.worktree, head, "finish_group").await?;
    Ok(Touched::Passed)
}

async fn finish(
    goals: &Goals,
    inbox: &Inbox,
    terminals: &Terminals,
    session: &str,
    mut job: Job,
    began: i64,
) -> Result<String, AppError> {
    let (worktree, base, head) = (job.worktree.clone(), job.base.clone(), job.head.clone());
    // No commits (the group's work landed elsewhere, or it had none): nothing to test or review.
    if git_text(&worktree, &["rev-list", &format!("{base}..HEAD")])
        .await?
        .is_empty()
    {
        let touched = Touched::None;
        goals
            .finish_step(session, &job, Step::Ready { head, touched })
            .await?;
        return Ok(
            "finished: no commits since the base, so nothing to test or review. Stop here: the reader closes the \
             session (a repository session calls group_close)."
                .into(),
        );
    }
    // Close's commit checks first: what it would refuse is fixed before the tests and the review.
    check_commits(&worktree, &base).await?;
    let touched = touched_tests(goals, session, &mut job).await?;
    if !job.reviews {
        goals
            .finish_step(session, &job, Step::Ready { head, touched })
            .await?;
        return Ok(format!(
            "finished: {}. Stop here: the reader closes the session (a repository session calls group_close).",
            touched.words()
        ));
    }
    if *job.stop.borrow() {
        return Err(stopped());
    }
    let reviewing = spans::now_ms();
    let review = goals
        .start_review(&job.goal, job.n, &worktree, &base, &head)
        .await?;
    goals
        .phase(session, &job.goal, job.n, Finishing::Review)
        .await?;
    let mut review_fut = Box::pin(reviewed(goals, &review));
    // A tag created since this call began is checked every half second without consuming it: the session's hook
    // still gets the message, and an old pending tag never returns a later call early.
    let mut tags = tokio::time::interval_at(tokio::time::Instant::now() + TAG_POLL, TAG_POLL);
    tags.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let got = loop {
        // Stop first: it also ends the review, whose end must not read as a failure.
        tokio::select! {
            biased;
            _ = async { job.stop.wait_for(|s| *s).await.is_ok() } => {
                return Ok(review_stopped(&head));
            }
            got = review_fut.as_mut() => break got,
            _ = tags.tick() => {
                if inbox.pending_tags(session, began).await? {
                    let review_is = match terminals.goal_waits_for(&job.goal) {
                        Some(what) => format!("has not started (Waiting: {what})"),
                        None => "still runs".to_owned(),
                    };
                    return Ok(format!(
                        "finish_group returned early: an inbox message tagged this session. At {head}, {}; review \
                         session {review} {review_is}. Read the message, then call finish_group again to collect its \
                         result.",
                        touched.words()
                    ));
                }
            }
        }
    };
    let outcome = match &got {
        Ok(findings) if findings.is_empty() => spans::Review::Clean,
        Ok(_) => spans::Review::Findings,
        Err(_) => spans::Review::Failed,
    };
    let span = spans::Span::Review(outcome);
    spans::ran(&job.pool, span, &job.goal, job.n, &head, reviewing).await;
    let findings = got?;
    let said = if findings.is_empty() {
        format!(
            "finished: {} and the review found nothing. Stop here: the reader closes the session (a repository \
             session calls group_close).",
            touched.words()
        )
    } else {
        format!(
            "At {head}, {}.\n\nThe review found:\n\n{findings}\n\n---\n\n{AFTER_FINDINGS}",
            touched.words()
        )
    };
    let done = Step::Reviewed {
        head,
        findings,
        touched,
    };
    goals.finish_step(session, &job, done).await?;
    Ok(said)
}

/// The review session's findings once it records them ('' when it found nothing). The overall review deadline is
/// enforced by the Goals actor's tick (from the review's start, or its turn, and Settings › AI's review time limit), so it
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
pub(in crate::local::goals) async fn finish_stop(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &Inbox,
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
            inbox
                .notice(
                    &cwd,
                    Settles::Work(review.goal.clone()),
                    false,
                    "Review stopped by the reader",
                    review_stopped(&review.head),
                    vec![session],
                )
                .await?;
        }
    }
    Ok(())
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
             AND json_extract(json, '$.group') = ? AND json_extract(json, '$.session') = ? \
             AND json_extract(json, '$.cancelled') IS NULL ORDER BY n DESC LIMIT 1",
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

    async fn fixing(&self, session: &str) -> Result<Fixing, AppError> {
        let r = self.running_or_at_gate(session).await?;
        let issues = sqlx::query_scalar(
            "SELECT issue_id FROM goals WHERE id = ?1 AND issue_id IS NOT NULL UNION ALL \
             SELECT issue_id FROM goal_group_issues WHERE goal_id = ?1 AND group_n = ?2 UNION ALL \
             SELECT issue_id FROM goal_covers WHERE goal_id = ?1 \
             AND ?2 = (SELECT MAX(n) FROM goal_groups WHERE goal_id = ?1)",
        )
        .bind(&r.goal)
        .bind(r.n)
        .fetch_all(self.pool())
        .await?;
        Ok(Fixing {
            issues,
            worktree: r.worktree,
            base: r.base,
        })
    }

    async fn finish_begin(&mut self, session: &str, notes: &str) -> Result<Job, AppError> {
        let r = self.building(session).await?;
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
        on_branch(&r.worktree, &r.branch, "finish_group").await?;
        let status = git_text(&r.worktree, &["status", "--porcelain"]).await?;
        if !status.is_empty() {
            return Err(AppError::Precondition(format!(
                "Commit or remove these first: finish_group tests and reviews the commits.\n\n{status}"
            )));
        }
        let mut r = r;
        let head = git_text(&r.worktree, &["rev-parse", "HEAD"]).await?;
        // A conflict at start left the merge of the default branch to the session: its merge commit, not the start,
        // is where the group's own work begins, so what the default branch brought in is neither tested nor reviewed.
        let main = base_branch(self.pool(), &self.forges, &r.goal, &r.cwd).await?;
        let moved = synced_base(&r.worktree, &r.base, &main).await?;
        let reviews = match self.review_stage(&r.goal, r.n, session).await? {
            None => true,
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
            Some(_) => false,
        };
        // Its review started here, which only follows the touched tests passing.
        let tested: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM review_sessions WHERE goal_id = ? AND n = ? AND head = ?)",
        )
        .bind(&r.goal)
        .bind(r.n)
        .bind(&head)
        .fetch_one(self.pool())
        .await?;
        self.refuse_finished(&r.goal).await?;
        if !self.busy.insert(r.goal.clone()) {
            return Err(AppError::Precondition(
                "This goal's group is busy (a verify, a start or a finish_group): wait for it."
                    .into(),
            ));
        }
        let actor = Actor::Session(session.to_owned());
        if let Err(e) = self
            .finish_began(&r, moved.as_deref(), notes, reviews, &actor)
            .await
        {
            self.busy.remove(&r.goal);
            return Err(e);
        }
        if let Some(merged) = moved {
            r.base = merged;
        }
        let (tx, stop) = watch::channel(false);
        self.stops.insert(r.goal.clone(), tx);
        Ok(Job {
            goal: r.goal,
            n: r.n,
            cwd: r.cwd,
            worktree: r.worktree,
            base: r.base,
            head,
            reviews,
            tested,
            pool: self.pool.clone(),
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
            Step::Tested { cwd, ran, output } => {
                self.container_ran(&cwd, ran, &output);
                Ok(())
            }
            Step::Reviewed {
                head,
                findings,
                touched,
            } => {
                let (title, commits) = self.checkpoint_of(goal, n, &head).await?;
                let j = json!({
                    "group": n, "session": session, "head": head, "findings": findings, "report": "",
                    "tests": touched.as_str(), "title": title, "commits": commits,
                });
                self.put_stage(session, goal, "review", &stage_markdown(n, &j), &j)
                    .await?;
                if !findings.is_empty() {
                    return Ok(());
                }
                let mut tx = crate::begin(self.pool()).await?;
                self.ready(&mut tx, &actor, goal, n, &head).await?;
                self.ledger.commit(tx).await
            }
            Step::Ready { head, touched } => {
                // The reads and git come before the transaction: it holds the database's one write lock.
                let mut stage = self.review_stage(goal, n, session).await?;
                if let Some((_, j)) = &mut stage
                    && let Some(reviewed) = j["head"]
                        .as_str()
                        .filter(|h| !h.is_empty())
                        .map(str::to_owned)
                {
                    j["tests"] = json!(touched.as_str());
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
                }
                let mut tx = crate::begin(self.pool()).await?;
                if let Some((stage, j)) = stage {
                    self.set_review_stage(&mut tx, goal, n, stage, &j).await?;
                }
                // The "finished" event records the head; the fixes are in the stage it points at.
                self.ready(&mut tx, &actor, goal, n, &head).await?;
                self.ledger.commit(tx).await
            }
        }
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

    /// The verdicts on a group's review, or on what the final gate found; the tool to call after the fixes.
    async fn record_verdicts(
        &self,
        session: &str,
        report: &str,
        accepted: u32,
    ) -> Result<Owed, AppError> {
        if let Some(r) = self.at_gate(session).await? {
            self.gate_verdicts(session, &r.goal, r.n, report.trim(), accepted)
                .await?;
            return Ok(Owed::FinalGate);
        }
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
            return Err(AppError::Invalid(NO_VERDICTS.into()));
        }
        j["report"] = json!(report);
        j["accepted"] = json!(accepted);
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
        self.ledger.commit(tx).await?;
        Ok(Owed::FinishGroup)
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
}

impl HandleCall<goal::ReadFixing> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::ReadFixing(session): goal::ReadFixing,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ReadFixing> {
        Reply::now(self.fixing(&session).await)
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
        if let Some((step, run)) = &m.run
            && let Err(e) = self.keep_run(&m.session, &m.goal, m.n, step, run).await
        {
            eprintln!("anvil: keeping step {step}'s test run failed: {e:?}");
        }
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
        Reply::now(
            self.record_verdicts(&m.session, &m.report, m.accepted)
                .await,
        )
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
        let (pool, terminals, inbox) = (
            self.pool.clone(),
            self.terminals.clone(),
            self.inbox.clone(),
        );
        Reply::then(async move {
            let result =
                finish_stop(&pool, &terminals, &inbox, Some(review), wait_active, true).await;
            move |_: &mut GoalsServer| result
        })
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
    pub(in crate::local::goals) async fn phase(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        phase: Finishing,
    ) -> Result<(), AppError> {
        self.group_step(session, goal, n, Step::Phase(phase)).await
    }

    async fn finish_step(&self, session: &str, job: &Job, step: Step) -> Result<(), AppError> {
        self.group_step(session, &job.goal, job.n, step).await
    }

    pub(in crate::local::goals) async fn group_step(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        step: Step,
    ) -> Result<(), AppError> {
        let msg = goal::FinishStep {
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
            step,
        };
        self.server.send(msg).await.map_err(down)?
    }

    async fn finish_end(&self, session: &str, goal: &str, n: i64) {
        let msg = goal::FinishEnd {
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
            run: None,
        };
        if let Err(e) = self.server.send(msg).await {
            eprintln!("anvil: ending finish_group failed: {e}");
        }
    }

    /// record_verdicts: the session's verdict report on what was found; the tool to call after the fixes.
    /// `accepted`: how many findings it judges Confirmed or Partly.
    pub async fn record_verdicts(
        &self,
        session: &str,
        report: &str,
        accepted: u32,
    ) -> Result<Owed, AppError> {
        let msg = goal::RecordVerdicts {
            session: session.to_owned(),
            report: report.to_owned(),
            accepted,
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
