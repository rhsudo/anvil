//! finish_group (goals/before-close-a-group-finishes-through-an): before Close, Anvil runs the group's touched tests
//! and one local review of its commits against the group's base. The session records its verdicts, fixes what they
//! confirm and calls finish_group again, which reruns only the tests. Close needs HEAD to be the commit that passed.
//! The tests and the review run because the reader started the group (invariant 6); the session page shows them and
//! Stop ends them (`StopFinish`).

use tokio::sync::watch;

use super::*;
use crate::ai::review::{AiReviews, Options};
use anvil_core::ai::review::{REVIEW_APPROVED, REVIEW_DENIED_SUFFIX};

/// How long one touched test command may run.
const TEST_LIMIT: Duration = Duration::from_secs(30 * 60);

/// What a finish_group call runs: the first, the tests and the review; after the verdicts, the tests only.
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
    branch: String,
    round: Round,
    /// The commands the reader skipped.
    skips: Vec<String>,
    /// Turns true on Stop.
    stop: watch::Receiver<bool>,
}

/// What a finish_group call reports as it goes.
pub enum Step {
    /// What runs now, for the session page: tests | base | review.
    Phase(&'static str),
    /// The red commands that also fail on the base.
    BaseFails(Vec<String>),
    /// The first round's review, as markdown ('' when it found nothing: the group is ready at `head`).
    Reviewed { head: String, findings: String },
    /// The tests passed at `head` after the review: the group is ready.
    Ready { head: String },
}

/// The review stage's markdown: the findings, the session's verdicts and what it fixed after.
fn stage_markdown(n: i64, j: &Value) -> String {
    let field = |k: &str| j[k].as_str().unwrap_or_default().trim().to_owned();
    let findings = field("findings");
    let mut md = format!("## Group {n}: review before Close\n\n");
    if findings.is_empty() {
        md += "The review found nothing.\n";
        return md;
    }
    md += &format!("{findings}\n");
    let report = field("report");
    if !report.is_empty() {
        md += &format!("\n## Verdicts\n\n{report}\n");
    }
    let fixed: Vec<&str> = j["fixed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !fixed.is_empty() {
        md += "\n## Fixed after the review\n\n";
        for f in fixed {
            md += &format!("- {f}\n");
        }
    }
    md
}

/// The PR description's review section for group `n`: the last review stage of its session, if any.
pub(super) fn pr_section(got: &GetGoalResponse, n: i64, session: &str) -> String {
    let Some(j) = got
        .stages
        .iter()
        .filter(|s| s.stage == "review")
        .filter_map(|s| serde_json::from_str::<Value>(&s.json).ok())
        .rfind(|j| j["group"] == n && j["session"] == session)
    else {
        return String::new();
    };
    // Its headings one level down, under the PR's own.
    stage_markdown(n, &j).replacen(
        &format!("## Group {n}: review before Close"),
        "## Review before Close",
        1,
    )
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

/// The touched tests' commands: `scripts/test-changed.sh -n <base>`'s plan. No script, no tests.
async fn test_commands(
    worktree: &str,
    base: &str,
    stop: &mut watch::Receiver<bool>,
) -> Result<Vec<String>, AppError> {
    let script = Path::new(worktree).join("scripts/test-changed.sh");
    if !script.is_file() {
        return Ok(vec![]);
    }
    let base = shlex::try_quote(base).map_err(|e| {
        AppError::Invalid(format!("The group's base {base:?} can't be quoted: {e}"))
    })?;
    let plan = format!("scripts/test-changed.sh -n {base}");
    let (ok, out) = stoppable(stop, run_verify(worktree, &plan, TEST_LIMIT)).await?;
    if !ok {
        return Err(AppError::Precondition(format!(
            "scripts/test-changed.sh could not list the touched tests:\n\n{out}"
        )));
    }
    // Its plan: the commands, two spaces in, after a line ending in "Running:".
    Ok(out
        .lines()
        .skip_while(|l| !l.ends_with("Running:"))
        .skip(1)
        .filter_map(|l| l.strip_prefix("  "))
        .map(str::to_owned)
        .collect())
}

/// Whether a test command can run on a tree with these files: each test file it names (`--test <name>`, a
/// `….rs` or `….spec.ts` path) is there.
fn runs_at(command: &str, files: &[&str]) -> bool {
    let words = shlex::split(command).unwrap_or_default();
    let named = words
        .windows(2)
        .filter(|w| w[0] == "--test")
        .map(|w| format!("/tests/{}.rs", w[1]));
    let paths = words
        .iter()
        .filter(|w| w.ends_with(".rs") || w.ends_with(".spec.ts"))
        .cloned();
    let mut wanted = named.map(|t| (t, true)).chain(paths.map(|p| (p, false)));
    wanted.all(|(t, suffix)| {
        files
            .iter()
            .any(|f| if suffix { f.ends_with(&t) } else { *f == t })
    })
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
/// The newest merge of the default branch on the group's own line since `base`: a commit on the first-parent line
/// whose second parent the default branch holds. None when the group made no such merge.
async fn synced_base(worktree: &str, base: &str) -> Result<Option<String>, AppError> {
    let Some(main) = crate::local::default_branch(worktree).await else {
        return Ok(None);
    };
    let merges = git_text(
        worktree,
        &[
            "rev-list",
            "--first-parent",
            "--merges",
            &format!("{base}..HEAD"),
        ],
    )
    .await?;
    for m in merges.lines() {
        let second = format!("{m}^2");
        if crate::local::git(worktree, &["merge-base", "--is-ancestor", &second, &main])
            .await
            .is_ok()
        {
            return Ok(Some(m.to_owned()));
        }
    }
    Ok(None)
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
/// is kept and one running is joined (however it was started: a review the reader ran on the worktree counts);
/// otherwise one starts.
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
        let now = rx.borrow();
        if now.state.is_some() || reviewed_at(&now, heads) {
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
/// dropped): the goal stops being busy, the worktree is back on its branch, and a review it started is stopped.
struct Ending {
    goals: Goals,
    session: String,
    goal: String,
    n: i64,
    /// The worktree and its branch, while the base is checked out.
    restore: Option<(String, String)>,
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
            self.restore.take(),
            self.review.take(),
        )
        .await;
    }
}

/// What a finish leaves: the branch checked out again, its review stopped, the goal free.
async fn end(
    goals: Goals,
    session: String,
    goal: String,
    n: i64,
    restore: Option<(String, String)>,
    review: Option<(AiReviews, String)>,
) {
    if let Some((worktree, branch)) = restore
        && let Err(e) = crate::local::git(&worktree, &["checkout", "--quiet", &branch]).await
    {
        eprintln!("anvil: checking {branch} out again in {worktree} failed: {e:?}");
    }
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
        let (restore, review) = (self.restore.take(), self.review.take());
        tokio::spawn(end(goals, session, goal, n, restore, review));
    }
}

/// What the session is told after the review's findings.
const AFTER_FINDINGS: &str = "Next, in this order:\n\
1. Check every finding above against the code. Call record_verdicts with a report giving each finding a verdict \
(Confirmed / Partly / Not a bug / Intended), concise code evidence, and whether the change introduced it, it was \
there before, or it is deliberate scope.\n\
2. Fix every Confirmed and Partly finding, each with a test that fails without the fix. Commit.\n\
3. Call finish_group again: Anvil reruns the touched tests (there is no second review), and the group closes when they pass.";

/// finish_group: the touched tests, then (first round) the review. Ok: what the session reads next; Err: what it
/// must fix first, or why Anvil refused.
pub async fn finish_group(
    goals: &Goals,
    ai: &AiReviews,
    session: &str,
    notes: &str,
) -> Result<String, AppError> {
    let job = goals.finish_begin(session, notes).await?;
    let mut ending = Ending {
        goals: goals.clone(),
        session: session.to_owned(),
        goal: job.goal.clone(),
        n: job.n,
        restore: None,
        review: None,
        ended: false,
    };
    let done = finish(goals, ai, session, job, &mut ending).await;
    ending.end().await;
    done
}

async fn finish(
    goals: &Goals,
    ai: &AiReviews,
    session: &str,
    mut job: Job,
    ending: &mut Ending,
) -> Result<String, AppError> {
    let (worktree, base) = (job.worktree.clone(), job.base.clone());
    let head = git_text(&worktree, &["rev-parse", "HEAD"]).await?;
    // No commits (the group's work landed elsewhere, or it had none): nothing to test or review.
    if git_text(&worktree, &["rev-list", &format!("{base}..HEAD")])
        .await?
        .is_empty()
    {
        goals
            .finish_step(session, &job, Step::Ready { head })
            .await?;
        return Ok(
            "finished: no commits since the base, so nothing to test or review. Stop here: the reader closes the \
             session (a repository session calls group_close)."
                .into(),
        );
    }
    // The review runs while the tests do (pi on a model, the tests on this machine). Red tests or Stop end it with
    // the call: red tests check the base out in this worktree, which the review reads.
    let heads = heads_of(&worktree, &base, &head).await?;
    let (key, mut started) = match job.round {
        Round::Review => {
            let (key, started) = review_at(ai, &worktree, &base, &heads).await?;
            (Some(key), started)
        }
        Round::Retest => (None, false),
    };
    if let Some(key) = &key {
        ending.review = Some((ai.clone(), key.clone()));
    }
    let commands = test_commands(&worktree, &base, &mut job.stop).await?;
    let mut red = vec![];
    let mut skipped = vec![];
    for c in &commands {
        if job.skips.contains(c) {
            skipped.push(c.clone());
            continue;
        }
        let (ok, out) = stoppable(&mut job.stop, run_verify(&worktree, c, TEST_LIMIT)).await?;
        if !ok {
            red.push((c.clone(), out));
        }
    }
    if !red.is_empty() {
        if let Some((ai, key)) = ending.review.take() {
            ai.cancel(&key, 0).await?;
        }
        goals
            .finish_step(session, &job, Step::Phase("base"))
            .await?;
        // The tree is clean (finish_begin checked) and the session waits on this call: the base can be checked out
        // here, with this worktree's builds, and `ending` puts the branch back however this ends.
        // A command whose test file this change adds can't run on the base: it isn't compared, nor skippable.
        let at_base = git_text(&worktree, &["ls-tree", "-r", "--name-only", &base]).await?;
        let at_base: Vec<&str> = at_base.lines().collect();
        ending.restore = Some((worktree.clone(), job.branch.clone()));
        crate::local::git(&worktree, &["checkout", "--quiet", "--detach", &base]).await?;
        let mut base_fails = vec![];
        let mut base_out = std::collections::HashMap::new();
        let mut new_here = vec![];
        for (c, _) in &red {
            if !runs_at(c, &at_base) {
                new_here.push(c.clone());
                continue;
            }
            let (ok, out) = stoppable(&mut job.stop, run_verify(&worktree, c, TEST_LIMIT)).await?;
            if !ok {
                base_fails.push(c.clone());
                base_out.insert(c.clone(), out);
            }
        }
        crate::local::git(&worktree, &["checkout", "--quiet", &job.branch]).await?;
        ending.restore = None;
        goals
            .finish_step(session, &job, Step::BaseFails(base_fails.clone()))
            .await?;
        let mut out = String::from(
            "failed: the touched tests are red. Fix the cause, commit, and call finish_group again.\n",
        );
        for (c, output) in &red {
            let on_base = if let Some(base) = base_out.get(c) {
                format!(
                    "it fails on the base too: the reader may skip it on the goal page, with a reason. On the base:\n\n{base}\n"
                )
            } else if new_here.contains(c) {
                "its test is new in this change, so it can't run on the base: this change must make it pass".into()
            } else {
                "it passes on the base: this change broke it".into()
            };
            out += &format!("\n## `{c}` ({on_base})\n\n{output}\n");
        }
        return Err(AppError::Precondition(out));
    }
    let skipped = if skipped.is_empty() {
        String::new()
    } else {
        format!(
            " (skipped: {})",
            skipped
                .iter()
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let Some(key) = key else {
        goals
            .finish_step(session, &job, Step::Ready { head })
            .await?;
        return Ok(format!(
            "finished: the touched tests pass{skipped}. Stop here: the reader closes the session (a repository \
             session calls group_close)."
        ));
    };
    goals
        .finish_step(session, &job, Step::Phase("review"))
        .await?;
    // A review joined while it ran may be of an older head: then one runs at this head, once. One this call started
    // that ends without a result (stopped from the model queue) ends the call: nothing is left running unwatched.
    ending.review = Some((ai.clone(), key.clone()));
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
            stoppable(&mut job.stop, rx.changed())
                .await?
                .map_err(|_| AppError::Precondition("The review ended without a result.".into()))?;
        }
        if reviewed_at(&rx.borrow(), &heads) {
            break;
        }
        if started {
            return Err(AppError::Precondition(
                "The review ended without a result for this commit (stopped?). Call finish_group again to run it \
                 again."
                    .into(),
            ));
        }
        (_, started) = review_at(ai, &worktree, &base, &heads).await?;
    }
    ending.review = None;
    let md = ai.markdown(&key, 0).await?;
    let findings = if md == REVIEW_APPROVED {
        String::new()
    } else {
        md.strip_suffix(REVIEW_DENIED_SUFFIX)
            .unwrap_or(&md)
            .trim()
            .to_owned()
    };
    let none = findings.is_empty();
    goals
        .finish_step(
            session,
            &job,
            Step::Reviewed {
                head,
                findings: findings.clone(),
            },
        )
        .await?;
    Ok(if none {
        format!(
            "finished: the touched tests pass{skipped} and the review found nothing. Stop here: the reader closes \
             the session (a repository session calls group_close)."
        )
    } else {
        format!(
            "The touched tests pass{skipped}. The review found:\n\n{findings}\n\n---\n\n{AFTER_FINDINGS}"
        )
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

    async fn finish_begin(&mut self, session: &str, notes: &str) -> Result<Job, AppError> {
        let r = self.running(session).await?;
        if !self.has_steps(&r.goal, r.n).await? {
            return Err(AppError::Precondition(
                "This group has no steps yet: leave plan mode with your plan and pass its steps first.".into(),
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
        let skips: String =
            sqlx::query_scalar("SELECT skips FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&r.goal)
                .bind(r.n)
                .fetch_one(self.pool())
                .await?;
        let skips: Vec<Value> = serde_json::from_str(&skips).unwrap_or_default();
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
                "UPDATE goal_groups SET finishing = 'tests', finished_head = '', base_fails = '[]', \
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
            let to = json!({ "phase": "tests", "round": round, "notes": stored });
            let change = group_change(&r.goal, r.n, "finishing", Value::Null, to);
            ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
            self.ledger.commit(tx).await
        }
        .await;
        if let Err(e) = written {
            self.busy.remove(&r.goal);
            return Err(e);
        }
        let (tx, stop) = watch::channel(false);
        self.stops.insert(r.goal.clone(), tx);
        Ok(Job {
            goal: r.goal,
            n: r.n,
            worktree: r.worktree,
            base: r.base,
            branch: r.branch,
            round,
            skips: skips
                .iter()
                .filter_map(|s| s["command"].as_str().map(str::to_owned))
                .collect(),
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
            Step::BaseFails(fails) => {
                let mut tx = crate::begin(self.pool()).await?;
                sqlx::query("UPDATE goal_groups SET base_fails = ? WHERE goal_id = ? AND n = ?")
                    .bind(json!(fails).to_string())
                    .bind(goal)
                    .bind(n)
                    .execute(&mut *tx)
                    .await?;
                let change = group_change(
                    goal,
                    n,
                    "tests_red",
                    Value::Null,
                    json!({ "base_fails": fails }),
                );
                ledger::record(&mut tx, &actor, change).await?;
                self.ledger.commit(tx).await
            }
            Step::Reviewed { head, findings } => {
                let j = json!({
                    "group": n, "session": session, "head": head, "findings": findings, "report": "",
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
            Step::Ready { head } => {
                let mut tx = crate::begin(self.pool()).await?;
                if let Some((stage, mut j)) = self.review_stage(goal, n, session).await?
                    && let Some(reviewed) = j["head"].as_str().filter(|h| !h.is_empty())
                {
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

impl Goals {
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
}
