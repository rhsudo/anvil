//! finish_group: before a group closes, Anvil pushes its commits to the goal's PR, where CI runs, and runs one local
//! review of its commits against the group's base meanwhile; it answers once both are done, with the red checks and
//! the findings together. No test runs on this machine. The session records its verdicts, fixes what they confirm and
//! calls finish_group again, which pushes and waits for CI only. The group closes itself once CI is green at its head
//! and every finding has a verdict. The review runs because the reader started the group (invariant 6); the session
//! page shows the phase and Stop ends it (`StopFinish`).

use crate::local::spans;
use tokio::sync::watch;

use super::*;
use crate::ai::review::{AiReviews, Options};
use crate::otp::Handle;
use crate::review::pr::{GetChecks, PrActor};
use anvil_core::ai::review::{REVIEW_APPROVED, REVIEW_DENIED_SUFFIX};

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
}

impl Ci {
    pub(in crate::local::goals) fn as_str(self) -> &'static str {
        match self {
            Ci::None => "none",
            Ci::Green => "green",
            Ci::Red => "red",
        }
    }

    /// The group may close on it.
    fn passes(self) -> bool {
        self != Ci::Red
    }
}

/// What a finish_group call reports as it goes.
pub enum Step {
    /// What runs now, for the session page: push (set by finish_begin) | ci.
    Phase(&'static str),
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

/// `md` with its headings one level down; a fenced code block's lines (a shell comment) are kept as they are.
fn demoted(md: &str) -> String {
    let mut fenced = false;
    md.lines()
        .map(|l| {
            if l.trim_start().starts_with("```") {
                fenced = !fenced;
            }
            if !fenced && l.starts_with('#') {
                format!("#{l}\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect()
}

/// The PR description's checkpoints: each group's last review stage, in order, its headings one level down under the
/// PR's own.
pub(super) fn checkpoints(got: &GetGoalResponse, only: i64) -> String {
    let mut out = String::new();
    for g in got.groups.iter().filter(|g| i64::from(g.n) == only) {
        let n = i64::from(g.n);
        let Some(j) = got
            .stages
            .iter()
            .filter(|s| s.stage == "review")
            .filter_map(|s| serde_json::from_str::<Value>(&s.json).ok())
            .rfind(|j| j["group"] == n)
        else {
            continue;
        };
        out += &demoted(&stage_markdown(n, &j));
        out.push('\n');
    }
    if out.is_empty() {
        return out;
    }
    format!("## Checkpoints\n\n{out}")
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
        finishing,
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

/// Whether the review's last result is of one of `heads` (see `heads_of`).
fn reviewed_at(state: &crate::proto::anvil::v1::WatchAiReviewResponse, heads: &[String]) -> bool {
    state
        .result
        .as_option()
        .is_some_and(|r| heads.contains(&r.head_sha))
}

/// The heads a review of this worktree at this commit is stored under: the commit (a committed review), and the
/// working tree's token (the Local page's default, All changes). The tree is clean here, and its token hashes the
/// commit, so either names this commit's changes.
/// The last of the merges of the default branch that open the group's own line since `base` (a conflict at start left
/// them to the session): the group's work starts after it. None when its line doesn't open with one, so a merge of
/// main after the group's own commits never moves the base past them.
async fn synced_base(worktree: &str, base: &str) -> Result<Option<String>, AppError> {
    let Some(main) = crate::local::default_branch(worktree).await else {
        return Ok(None);
    };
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
        if crate::local::git(worktree, &["merge-base", "--is-ancestor", &second, &main])
            .await
            .is_err()
        {
            break;
        }
        found = Some(c.to_owned());
    }
    Ok(found)
}

async fn heads_of(worktree: &str, base: &str, head: &str) -> Result<Vec<String>, AppError> {
    let all = crate::local::local_ref(&crate::proto::anvil::v1::LocalRef {
        path: worktree.to_owned(),
        mode: "all".into(),
        base: base.to_owned(),
        ..Default::default()
    })?;
    let all = crate::local::resolve(&all).await?;
    Ok(vec![head.to_owned(), all.after])
}

/// The group's review at `heads`, by its key, and whether this call started it: one already written for these heads
/// is kept and one running is joined (however it was started: a
/// review the reader ran on the worktree counts); otherwise one starts.
async fn review_at(
    ai: &AiReviews,
    worktree: &str,
    base: &str,
    heads: &[String],
) -> Result<(String, bool), AppError> {
    let r = crate::proto::anvil::v1::LocalRef {
        path: worktree.to_owned(),
        mode: "committed".into(),
        base: base.to_owned(),
        ..Default::default()
    };
    let key = crate::local::local_ref(&r)?.key();
    let (_, rx) = ai.watch(&key, 0).await?;
    {
        use crate::proto::anvil::v1::watch_ai_review_response::State;
        // A running review is joined and a written one kept; a failed one runs again, as its error says.
        let now = rx.borrow();
        if matches!(now.state, Some(State::Running(_))) || reviewed_at(&now, heads) {
            return Ok((key, false));
        }
    }
    let setup = ai.setup(&key).await?;
    if !setup.unavailable.is_empty() {
        return Err(AppError::Precondition(format!(
            "The review cannot run: {}",
            setup.unavailable
        )));
    }
    let o = setup.options.as_option().cloned().unwrap_or_default();
    let model = if o.model.is_empty() {
        setup
            .models
            .first()
            .map(|m| m.id.clone())
            .unwrap_or_default()
    } else {
        o.model
    };
    let options = Options {
        model,
        thinking: o.thinking,
        prompt: o.prompt,
    };
    ai.start(&key, 0, options).await?;
    Ok((key, true))
}

fn stopped() -> AppError {
    AppError::Precondition(
        "Stopped by the reader: finish_group ended. Wait for the reader before calling it again."
            .into(),
    )
}

/// `work`, unless the reader stops it first (dropping it kills its command).
async fn stoppable<T>(
    stop: &mut watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Result<T, AppError> {
    tokio::select! {
        t = work => Ok(t),
        _ = stop.wait_for(|s| *s) => Err(stopped()),
    }
}

/// Undoes what a finish_group call leaves behind however it ends (done, refused, stopped, or the agent's call
/// dropped): the goal stops being busy, and a review it started is stopped.
struct Ending {
    goals: Goals,
    session: String,
    goal: String,
    n: i64,
    /// The review running, by its key.
    review: Option<(AiReviews, String)>,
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
            self.review.take(),
        )
        .await;
    }
}

/// What a finish leaves: its review stopped, the goal free.
async fn end(
    goals: Goals,
    session: String,
    goal: String,
    n: i64,
    review: Option<(AiReviews, String)>,
) {
    if let Some((ai, key)) = review
        && let Err(e) = ai.cancel(&key, 0).await
    {
        eprintln!("anvil: stopping finish_group's review failed: {e:?}");
    }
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
        tokio::spawn(end(goals, session, goal, n, self.review.take()));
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
    ai: &AiReviews,
    pr: &Handle<PrActor>,
    session: &str,
    notes: &str,
) -> Result<String, AppError> {
    let job = goals.finish_begin(session, notes).await?;
    let (pool, goal, n, started) = (job.pool.clone(), job.goal.clone(), job.n, spans::now_ms());
    let mut ending = Ending {
        goals: goals.clone(),
        session: session.to_owned(),
        goal: job.goal.clone(),
        n: job.n,
        review: None,
        ended: false,
    };
    let done = finish(goals, ai, pr, session, job, &mut ending).await;
    ending.end().await;
    let span = spans::Span::Finish {
        refused: done.is_err(),
    };
    spans::ran(&pool, span, &goal, n, "", started).await;
    done
}

/// A rejected verifier round's fix, made by the goal's last group session: its group stays closed (its work was
/// finished and reviewed), so the fix is pushed with no review, no CI wait and no Close, and the next round starts.
pub struct Fix {
    running: Running,
    pr: Pr,
    pool: SqlitePool,
    ledger: Ledger,
    /// The CLI the verifier runs: the group session's.
    kind: String,
    /// The rejected round's head: a fix is a commit after it.
    round_head: String,
}

/// finish_group from the session a rejected round handed its failures: the fix is pushed and the next verifier round
/// starts, which reads CI at the new head itself. `None` when the session runs a group (finish_group proper).
pub async fn fix_round(goals: &Goals, session: &str) -> Result<Option<String>, AppError> {
    let Some(fix) = goals.fix_begin(session).await? else {
        return Ok(None);
    };
    let r = &fix.running;
    let head = git_text(&r.worktree, &["rev-parse", "HEAD"]).await?;
    if head == fix.round_head {
        return Err(AppError::Precondition(
            "No commit since the rejected round: fix each failure at its cause, commit, then call finish_group.".into(),
        ));
    }
    on_branch(&r.worktree, &r.branch).await?;
    check_commits(&r.worktree, &r.base).await?;
    let pushing = spans::now_ms();
    let repo = publish(r, &fix.pool, &fix.ledger, &fix.pr).await?;
    let span = spans::Span::Push {
        local: repo.is_none(),
    };
    spans::ran(&fix.pool, span, &r.goal, r.n, &head, pushing).await;
    let started = match goals.start_verify(&r.goal, &fix.kind).await {
        Ok(_) => "The next verifier round has started at it.".to_owned(),
        Err(AppError::Invalid(m) | AppError::Precondition(m)) => {
            format!("The next verifier round did not start: {m}")
        }
        Err(e) => return Err(e),
    };
    Ok(Some(format!(
        "pushed: Anvil pushed the fix ({head}) to the goal's pull request, with no review and no CI wait. {started}"
    )))
}

/// CI at `head` on `repo` (none without one), and its failing checks as lines for the session.
pub(in crate::local::goals) async fn ci_at(
    pr: &Handle<PrActor>,
    repo: Option<String>,
    head: &str,
) -> Result<(Ci, String), AppError> {
    let Some(repo) = repo else {
        return Ok((Ci::None, String::new()));
    };
    let msg = GetChecks {
        repo,
        number: 0,
        sha: head.to_owned(),
    };
    let (got, gave_up) = crate::review::pr::wait_checks(pr, msg, true).await?;
    if got.checks.is_empty() {
        return Ok((Ci::None, String::new()));
    }
    if got.running > 0 {
        return Err(AppError::Precondition(format!(
            "{gave_up}CI at {head}: {}. Call finish_group again to keep waiting.",
            got.summary
        )));
    }
    let red: Vec<String> = got
        .checks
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
        .collect();
    Ok(if red.is_empty() {
        (Ci::Green, String::new())
    } else {
        (Ci::Red, red.concat())
    })
}

async fn finish(
    goals: &Goals,
    ai: &AiReviews,
    pr: &Handle<PrActor>,
    session: &str,
    mut job: Job,
    ending: &mut Ending,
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
    let repo = publish(&job.running, &job.pool, &job.ledger, &job.pr).await?;
    let span = spans::Span::Push {
        local: repo.is_none(),
    };
    spans::ran(&job.pool, span, &job.goal, job.n, &head, pushing).await;
    // The review runs while CI does (pi on a model, CI on Forgejo); Stop ends both with the call.
    let heads = heads_of(&worktree, &base, &head).await?;
    let reviewing = spans::now_ms();
    let review = match job.round {
        Round::Review => {
            let (key, started) = review_at(ai, &worktree, &base, &heads).await?;
            ending.review = Some((ai.clone(), key.clone()));
            Some((key, started))
        }
        Round::Retest => None,
    };
    goals.finish_step(session, &job, Step::Phase("ci")).await?;
    let (pool, goal, n) = (job.pool.clone(), job.goal.clone(), job.n);
    let reviewed = async {
        let got = match review {
            Some((key, started)) => reviewed(ai, &worktree, &base, &heads, key, started)
                .await
                .map(Some),
            None => return Ok(None),
        };
        let outcome = match &got {
            Ok(Some(md)) if md.is_empty() => spans::Review::Clean,
            Ok(_) => spans::Review::Findings,
            Err(_) => spans::Review::Failed,
        };
        let span = spans::Span::Review(outcome);
        spans::ran(&pool, span, &goal, n, &head, reviewing).await;
        got
    };
    let waited = async {
        let waiting = spans::now_ms();
        let got = ci_at(pr, repo, &head).await;
        let outcome = match &got {
            Ok((Ci::Green, _)) => spans::Ci::Green,
            Ok((Ci::Red, _)) => spans::Ci::Red,
            Ok((Ci::None, _)) => spans::Ci::None,
            Err(_) => spans::Ci::Waiting,
        };
        spans::ran(&pool, spans::Span::Ci(outcome), &goal, n, &head, waiting).await;
        got
    };
    let (ci, findings) = stoppable(&mut job.stop, async { tokio::join!(waited, reviewed) }).await?;
    ending.review = None;
    let (ci, red) = ci?;
    let findings = findings?;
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

/// What a passing CI says.
fn passed(ci: Ci) -> &'static str {
    match ci {
        Ci::Green => "CI is green at the head",
        _ => "there is no CI for this commit",
    }
}

/// The review at `heads` once it has written, as findings ('' when it found nothing). A review joined while it ran
/// may be of an older head: then one runs at this head, once. One this call started that ends without a result
/// (stopped from the model queue) ends the call: nothing is left running unwatched.
async fn reviewed(
    ai: &AiReviews,
    worktree: &str,
    base: &str,
    heads: &[String],
    key: String,
    mut started: bool,
) -> Result<String, AppError> {
    loop {
        let (_, mut rx) = ai.watch(&key, 0).await?;
        loop {
            {
                use crate::proto::anvil::v1::watch_ai_review_response::State;
                match &rx.borrow_and_update().state {
                    Some(State::Running(_)) => {}
                    Some(State::Failed(f)) => {
                        // An answer Anvil couldn't read may still hold the findings (bug 3a68b908): the session reads
                        // them here, as running it again replaces this run.
                        let answer = match f.answer.trim() {
                            "" => String::new(),
                            a => format!("\n\nIts answer, which Anvil couldn't read:\n\n{a}"),
                        };
                        return Err(AppError::Precondition(format!(
                            "The review failed: {}. Call finish_group again to run it again.{answer}",
                            f.message
                        )));
                    }
                    None => break,
                }
            }
            rx.changed()
                .await
                .map_err(|_| AppError::Precondition("The review ended without a result.".into()))?;
        }
        if reviewed_at(&rx.borrow(), heads) {
            break;
        }
        if started {
            return Err(AppError::Precondition(
                "The review ended without a result for this commit (stopped?). Call finish_group again to run it \
                 again."
                    .into(),
            ));
        }
        (_, started) = review_at(ai, worktree, base, heads).await?;
    }
    let md = ai.markdown(&key, 0).await?;
    Ok(if md == REVIEW_APPROVED {
        String::new()
    } else {
        md.strip_suffix(REVIEW_DENIED_SUFFIX)
            .unwrap_or(&md)
            .trim()
            .to_owned()
    })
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

    /// What finish_group runs now (tests | base | review; '' when it ends), for the session page, with its event.
    async fn set_finishing(
        &self,
        actor: &Actor,
        goal: &str,
        n: i64,
        phase: &str,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query("UPDATE goal_groups SET finishing = ? WHERE goal_id = ? AND n = ?")
            .bind(phase)
            .bind(goal)
            .bind(n)
            .execute(&mut *tx)
            .await?;
        let change = group_change(goal, n, "finishing", Value::Null, json!({ "phase": phase }));
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    /// The goal's PR text while group `n` finishes: `WIP:` until its close (one group's goal too: its PR opened as
    /// `WIP:`, and only the last close may take that off).
    async fn wip_pr_text(&self, goal: &str, n: i64) -> Result<Pr, AppError> {
        let mut pr = self.pr_text(goal, n).await?;
        if !pr.title.starts_with("WIP: ") {
            pr.title = format!("WIP: {}", pr.title);
        }
        Ok(pr)
    }

    async fn finish_begin(&mut self, session: &str, notes: &str) -> Result<Job, AppError> {
        let r = self.running(session).await?;
        if !self.has_steps(&r.goal, r.n).await? {
            return Err(AppError::Precondition(
                "This group has no steps yet: propose your plan with its steps (propose_steps) and wait for its approval first.".into(),
            ));
        }
        if let Some((id, _)) = self.next_step(&r.goal, r.n).await? {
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
        if let Some(merged) = synced_base(&r.worktree, &r.base).await? {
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
                "UPDATE goal_groups SET finishing = 'push', finished_head = '', base_fails = '[]', \
                 notes = CASE WHEN ? = '' OR (? AND notes != '') THEN notes ELSE ? END WHERE goal_id = ? AND n = ? \
                 RETURNING notes",
            )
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
            Ok(()) => self.wip_pr_text(&r.goal, r.n).await,
            Err(e) => Err(e),
        };
        let pr = match pr {
            Ok(pr) => pr,
            Err(e) => {
                self.busy.remove(&r.goal);
                // The phase written above ends with the call: the pages don't show a push that never runs.
                let actor = Actor::Session(session.to_owned());
                if let Err(u) = self.set_finishing(&actor, &r.goal, r.n, "").await {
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
        if let Err(e) = self.set_finishing(&actor, goal, n, "").await {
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

    /// The reader's Stop on a running finish_group.
    pub(super) fn stop_finish(&self, goal: &str) -> Result<(), AppError> {
        match self.stops.get(goal) {
            Some(tx) => {
                tx.send_replace(true);
                Ok(())
            }
            None => Err(AppError::Precondition(
                "finish_group is not running for this goal.".into(),
            )),
        }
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
        Reply::now(self.stop_finish(&m.goal_id))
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

impl HandleCall<goal::FixBegin> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::FixBegin,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::FixBegin> {
        Reply::now(self.fix_begin(&m.session).await)
    }
}

impl GoalsServer {
    /// The fix `session` makes for its goal's rejected round: the goal's last group is the session's, closed, and the
    /// goal's latest round rejected it. `None` when the session runs a group; refused when it does neither.
    async fn fix_begin(&self, session: &str) -> Result<Option<Fix>, AppError> {
        if self.running(session).await.is_ok() {
            return Ok(None);
        }
        let row: Option<(String, i64, String, String, String, String, String)> = sqlx::query_as(
            "SELECT gg.goal_id, gg.n, gg.worktree, gg.base, gg.branch, g.cwd, vr.head FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id JOIN verify_rounds vr ON vr.goal_id = gg.goal_id \
             WHERE gg.session_id = ? AND gg.state = 'closed' \
             AND gg.n = (SELECT MAX(n) FROM goal_groups WHERE goal_id = gg.goal_id AND state != 'carried') \
             AND vr.n = (SELECT MAX(n) FROM verify_rounds WHERE goal_id = gg.goal_id) \
             AND vr.conclusion = 'rejected' ORDER BY vr.ended_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some((goal, n, worktree, base, branch, cwd, round_head)) = row else {
            return Err(AppError::Precondition(
                "This session works on no running group.".into(),
            ));
        };
        let kind: String = sqlx::query_scalar("SELECT kind FROM terminals WHERE id = ?")
            .bind(session)
            .fetch_one(self.pool())
            .await?;
        let pr = self.wip_pr_text(&goal, n).await?;
        Ok(Some(Fix {
            running: Running {
                goal,
                n,
                worktree,
                base,
                branch,
                cwd,
            },
            pr,
            pool: self.pool.clone(),
            ledger: self.ledger.clone(),
            kind,
            round_head,
        }))
    }
}

impl Goals {
    async fn fix_begin(&self, session: &str) -> Result<Option<Fix>, AppError> {
        let msg = goal::FixBegin {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    async fn finish_begin(&self, session: &str, notes: &str) -> Result<Job, AppError> {
        let msg = goal::FinishBegin {
            session: session.to_owned(),
            notes: notes.to_owned(),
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

    #[test]
    fn a_checkpoint_in_the_pr_demotes_headings_but_not_code() {
        let md = "## Group 1\n\n```sh\n# a comment\n```\n### Review\n";
        assert_eq!(
            demoted(md),
            "### Group 1\n\n```sh\n# a comment\n```\n#### Review\n"
        );
    }
}
