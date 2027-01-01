//! `wait_for`: a group's step that waits on something outside its goal, a pull request's merge or CI at a ref. The wait is
//! kept on the step, so it outlives the session's turn and a restart; the watcher (`local/notify.rs`) looks at each every
//! minute and the session is woken once it is over.

use anvil_core::workbench::{PrState, Role};

use super::group::{group_change, newest_pr};
use super::*;
use crate::local::issues::StoredPr;
use crate::proto::anvil::v1::{GetChecksResponse, LocalRunState};
use crate::review::pr::{GetChecks, PrActor, run_live};

/// What a step waits on: with both, both must hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wait {
    /// The pull request to merge.
    pub pr: Option<u64>,
    /// The branch or full commit sha whose CI is to pass; empty for none.
    pub at: String,
    /// The branch's head whose CI had failed already when the wait began: it ends no wait.
    pub red: String,
}

/// An open step's wait, with the session it wakes.
#[derive(Clone, Debug)]
pub struct Waiting {
    pub goal: String,
    pub n: i64,
    pub step: String,
    pub session: String,
    /// The goal's repository.
    pub cwd: String,
    /// The goal's newest pull request: what it waits on is read where that is.
    pub pr_url: Option<String>,
    pub wait: Wait,
}

/// CI at a ref, as a wait reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ci {
    /// No check is listed.
    Unseen,
    /// Runs, or has no result yet.
    Pending,
    Passed,
    Failed,
    /// Stopped with nothing failed: a newer push, or someone, cancelled it.
    Cancelled,
    /// The branch no longer exists.
    Gone,
}

impl Ci {
    fn of(got: &GetChecksResponse) -> Self {
        let run = got.run_state.as_known().unwrap_or_default();
        if got.checks.is_empty() && run == LocalRunState::LOCAL_RUN_STATE_UNSPECIFIED {
            Ci::Unseen
        } else if got.running > 0 || run_live(got) {
            Ci::Pending
        } else if got.attention > got.cancelled {
            Ci::Failed
        } else if got.cancelled > 0 {
            Ci::Cancelled
        } else if got.checks.iter().any(|c| c.group == "passed") {
            Ci::Passed
        } else {
            // No job ran, or all skipped: no result.
            Ci::Pending
        }
    }
}

/// How a wait ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// Everything it waited on holds.
    Held,
    /// The pull request was closed without merging.
    Closed,
    CiFailed,
    CiCancelled,
    BranchGone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pull {
    Open,
    Merged,
    Closed,
}

/// What a wait's look read.
struct Seen {
    pull: Option<Pull>,
    /// The ref's commit and its CI.
    ci: Option<(String, Ci)>,
}

/// Whether `at` names one commit, not a branch.
fn is_sha(at: &str) -> bool {
    at.len() == 40 && at.chars().all(|c| c.is_ascii_hexdigit())
}

impl Wait {
    fn from_row(pr: Option<i64>, at: String, red: String) -> Option<Self> {
        let pr = pr.and_then(|n| u64::try_from(n).ok());
        (pr.is_some() || !at.is_empty()).then_some(Wait { pr, at, red })
    }

    /// What it waits on, in words.
    pub fn what(&self) -> String {
        let pr = self.pr.map(|n| format!("#{n} to merge"));
        let ci = (!self.at.is_empty()).then(|| format!("CI to pass at {}", self.at));
        [pr, ci]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// How it ended, in Anvil's own words: never a check's name or a log.
    fn said(&self, end: End) -> String {
        let (pr, at) = (self.pr.unwrap_or_default(), &self.at);
        match end {
            End::Held => {
                let pr = self.pr.map(|n| format!("#{n} merged"));
                let ci = (!at.is_empty()).then(|| format!("CI passed at {at}"));
                [pr, ci]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" and ")
            }
            End::Closed => format!("#{pr} was closed without merging"),
            End::CiFailed => format!("CI failed at {at} (ci_status with ref {at})"),
            End::CiCancelled => format!("CI was cancelled at {at}, so no result will come"),
            End::BranchGone => format!("the branch {at} is gone"),
        }
    }

    fn end(&self, seen: &Seen) -> Option<End> {
        match seen.pull {
            Some(Pull::Open) => return None,
            Some(Pull::Closed) => return Some(End::Closed),
            Some(Pull::Merged) | None => {}
        }
        let Some((sha, ci)) = &seen.ci else {
            return Some(End::Held);
        };
        match ci {
            Ci::Passed => Some(End::Held),
            Ci::Failed if *sha != self.red => Some(End::CiFailed),
            // A branch's next head may still pass; a commit's result is final.
            Ci::Cancelled if is_sha(&self.at) => Some(End::CiCancelled),
            Ci::Gone => Some(End::BranchGone),
            Ci::Failed | Ci::Cancelled | Ci::Pending | Ci::Unseen => None,
        }
    }

    /// Looks at it: the pull request first, so a branch read after its merge has it.
    async fn look(
        &self,
        forges: &Handle<Forges>,
        pr: &Handle<PrActor>,
        repo: &str,
    ) -> Result<Seen, AppError> {
        let forge = forge_for(forges, repo).await?;
        let pull = match self.pr {
            None => None,
            Some(n) => {
                let got = forge
                    .pull(repo, n, Role::Author)
                    .await
                    .map_err(|e| AppError::Precondition(format!("Reading #{n}: {e:?}")))?;
                Some(match got.state {
                    _ if got.merged => Pull::Merged,
                    PrState::Open => Pull::Open,
                    PrState::Closed => Pull::Closed,
                })
            }
        };
        if self.at.is_empty() {
            return Ok(Seen { pull, ci: None });
        }
        let sha = match ref_head(forges, repo, &self.at).await {
            Ok(sha) => sha,
            Err(_) if matches!(forge.branch_exists(repo, &self.at).await, Ok(false)) => {
                let ci = Some((String::new(), Ci::Gone));
                return Ok(Seen { pull, ci });
            }
            Err(e) => return Err(e),
        };
        let msg = GetChecks {
            repo: repo.to_owned(),
            number: 0,
            sha: sha.clone(),
        };
        let got = pr
            .send(msg)
            .await
            .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??;
        let ci = Some((sha, Ci::of(&got)));
        Ok(Seen { pull, ci })
    }
}

/// The repository a session's tools read, by its key: where `pr_url`, its goal's pull request, is. With none, Local's
/// when the repository at `cwd` keeps its pull requests in Anvil or its origin is not on the configured Forgejo, else
/// its Forgejo one.
async fn repo_key(
    forges: &Handle<Forges>,
    issues: &Issues,
    pr_url: Option<&str>,
    cwd: &str,
) -> Result<String, AppError> {
    if let Some(url) = pr_url {
        return match crate::local::issues::stored_pr(forges, url).await? {
            StoredPr::Found(home, _) => Ok(home.key()),
            StoredPr::SignedOut => Err(crate::local::issues::sign_in_for(url)),
        };
    }
    if !crate::forge::keeps_prs(forges, cwd).await? {
        let repo = issues.repo(cwd).await?;
        if !repo.is_empty() {
            return Ok(repo);
        }
    }
    let main = crate::local::prs::main_checkout(cwd).await?;
    Ok(crate::forge::local::repo_key(&main))
}

/// The commit `at` names in `repo`: a full sha itself, or a branch's head on its forge.
pub(crate) async fn ref_head(
    forges: &Handle<Forges>,
    repo: &str,
    at: &str,
) -> Result<String, AppError> {
    if is_sha(at) {
        return Ok(at.to_owned());
    }
    forge_for(forges, repo)
        .await?
        .branch_head(repo, at)
        .await
        .map_err(|e| AppError::Precondition(format!("Reading {at}: {e:?}")))
}

impl Goals {
    /// The repository `session`'s tools read (`repo_key`), from its folder `cwd`.
    pub(crate) async fn repo_of_session(
        &self,
        forges: &Handle<Forges>,
        issues: &Issues,
        session: &str,
        cwd: &str,
    ) -> Result<String, AppError> {
        let msg = goal::SessionPr(session.to_owned());
        let url = self.server.send(msg).await.map_err(down)??;
        repo_key(forges, issues, url.as_deref(), cwd).await
    }

    /// `wait_for`: has the next step of `session`'s group wait on `wait`, unless that is over already. `cwd`: the session's
    /// folder.
    pub async fn wait_for(
        &self,
        (forges, pr, issues): (&Handle<Forges>, &Handle<PrActor>, &Issues),
        session: &str,
        cwd: &str,
        mut wait: Wait,
    ) -> Result<String, AppError> {
        if wait.pr.is_none() && wait.at.is_empty() {
            return Err(AppError::Invalid(
                "Name what to wait for: `pr` (a pull request to merge), `ref` (CI to pass there), or both."
                    .into(),
            ));
        }
        let repo = self.repo_of_session(forges, issues, session, cwd).await?;
        let seen = wait.look(forges, pr, &repo).await?;
        match &seen.ci {
            Some((_, Ci::Gone)) => {
                return Err(AppError::Invalid(format!("No branch {} here.", wait.at)));
            }
            // Local checks run for a pull request's branch only: none will come.
            Some((_, Ci::Unseen)) if crate::local::parse_key(&repo).is_some() => {
                return Err(AppError::Invalid(format!(
                    "No checks run at {} here: local checks run for a Local PR's branch. Wait for the pull request alone.",
                    wait.at
                )));
            }
            Some((sha, Ci::Failed)) if !is_sha(&wait.at) => wait.red = sha.clone(),
            _ => {}
        }
        if let Some(end) = wait.end(&seen) {
            // It replaces an earlier wait all the same.
            let msg = goal::DropWait(session.to_owned());
            self.server.send(msg).await.map_err(down)??;
            return Ok(format!("over already: {}. Go on.", wait.said(end)));
        }
        let what = wait.what();
        let msg = goal::Wait {
            session: session.to_owned(),
            wait,
        };
        let step = self.server.send(msg).await.map_err(down)??;
        Ok(format!(
            "waiting: step {step} waits for {what}. End your turn now: Anvil types a line here when it is over. Don't \
             poll, and don't ask the reader."
        ))
    }

    /// Every wait of a running group's open step.
    async fn waits(&self) -> Result<Vec<Waiting>, AppError> {
        self.server.send(goal::Waits).await.map_err(down)?
    }

    /// Looks at every wait, and wakes the session of each that is over. One that can't be read holds up no other.
    pub(crate) async fn look_at_waits(
        &self,
        forges: &Handle<Forges>,
        pr: &Handle<PrActor>,
        issues: &Issues,
    ) -> Result<(), AppError> {
        for w in self.waits().await? {
            let over = async {
                let repo = repo_key(forges, issues, w.pr_url.as_deref(), &w.cwd).await?;
                let seen = w.wait.look(forges, pr, &repo).await?;
                let Some(end) = w.wait.end(&seen) else {
                    return Ok(());
                };
                let msg = goal::WaitOver {
                    said: w.wait.said(end),
                    waiting: w.clone(),
                };
                self.server.send(msg).await.map_err(down)?
            };
            if let Err(e) = over.await {
                eprintln!(
                    "anvil: looking at what step {} of goal {} waits for failed: {e:?}",
                    w.step, w.goal
                );
            }
        }
        Ok(())
    }
}

/// A wait's history line on the goal page.
pub(super) fn history_line(action: &str, e: &Value) -> String {
    let text = |k: &str| e[k].as_str().unwrap_or_default();
    match action {
        "wait" => format!("step {} waits for {}", text("step"), text("what")),
        _ => format!("step {}'s wait is over: {}", text("step"), text("said")),
    }
}

type WaitRow = (
    String,
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    String,
    String,
);

impl GoalsServer {
    async fn wait(&self, session: &str, wait: &Wait) -> Result<String, AppError> {
        let r = self.building(session).await?;
        let Some((step, _)) = self.next_step(&r.goal, r.n).await? else {
            return Err(AppError::Invalid(
                "Every step is done, so none waits: call finish_group.".into(),
            ));
        };
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query(
            "UPDATE goal_steps SET waits_pr = ?, waits_ref = ?, waits_red = ? WHERE goal_id = ? AND id = ? \
             AND done_ms IS NULL AND replaced_ms IS NULL",
        )
        .bind(wait.pr.map(|n| n as i64))
        .bind(&wait.at)
        .bind(&wait.red)
        .bind(&r.goal)
        .bind(&step)
        .execute(&mut *tx)
        .await?;
        let to = json!({ "step": step, "what": wait.what() });
        let change = group_change(&r.goal, r.n, "wait", Value::Null, to);
        ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        self.ledger.commit(tx).await?;
        Ok(step)
    }

    async fn waits(&self) -> Result<Vec<Waiting>, AppError> {
        let rows: Vec<WaitRow> = sqlx::query_as(
            "SELECT s.goal_id, s.group_n, s.id, gg.session_id, g.cwd, \
             (SELECT p.pr_url FROM goal_groups p WHERE p.goal_id = s.goal_id AND p.pr_url != '' ORDER BY p.n DESC LIMIT 1), \
             s.waits_pr, s.waits_ref, s.waits_red \
             FROM goal_steps s JOIN goal_groups gg ON gg.goal_id = s.goal_id AND gg.n = s.group_n \
             JOIN goals g ON g.id = s.goal_id \
             WHERE (s.waits_pr IS NOT NULL OR s.waits_ref != '') AND s.done_ms IS NULL AND s.replaced_ms IS NULL \
             AND gg.state = 'running' AND gg.session_id IS NOT NULL",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(goal, n, step, session, cwd, pr_url, pr, at, red)| {
                Some(Waiting {
                    goal,
                    n,
                    step,
                    session,
                    cwd,
                    pr_url,
                    wait: Wait::from_row(pr, at, red)?,
                })
            })
            .collect())
    }

    /// The wait of `goal`'s step, while it is open.
    pub(super) async fn step_wait(&self, goal: &str, step: &str) -> Result<Option<Wait>, AppError> {
        let row: Option<(Option<i64>, String, String)> = sqlx::query_as(
            "SELECT waits_pr, waits_ref, waits_red FROM goal_steps WHERE goal_id = ? AND id = ? \
             AND done_ms IS NULL AND replaced_ms IS NULL",
        )
        .bind(goal)
        .bind(step)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.and_then(|(pr, at, red)| Wait::from_row(pr, at, red)))
    }

    /// Wakes the session, then forgets the wait: a stop in between says it twice rather than never. Nothing when the step
    /// was done, or waits on something else, since the look.
    async fn wait_over(&self, w: &Waiting, said: &str) -> Result<(), AppError> {
        if self.step_wait(&w.goal, &w.step).await?.as_ref() != Some(&w.wait) {
            return Ok(());
        }
        let line = format!(
            "[Anvil] What step {} waited for is over: {said}. Go on with the step.",
            w.step
        );
        match self.terminals.wake(&w.session, &line).await {
            Ok(()) => {}
            // Its folder is gone: no later try helps. Any other failure leaves the wait for the next look.
            Err(e @ AppError::Invalid(_)) => {
                eprintln!("anvil: waking session {} failed: {e:?}", w.session);
            }
            Err(e) => return Err(e),
        }
        self.end_wait(&w.goal, w.n, &w.step, said).await
    }

    /// The next step of `session`'s group waits on nothing any more; nothing when it didn't.
    async fn drop_wait(&self, session: &str) -> Result<(), AppError> {
        let r = self.building(session).await?;
        if let Some((step, _)) = self.next_step(&r.goal, r.n).await?
            && self.step_wait(&r.goal, &step).await?.is_some()
        {
            self.end_wait(&r.goal, r.n, &step, "its session waits on something else")
                .await?;
        }
        Ok(())
    }

    async fn end_wait(&self, goal: &str, n: i64, step: &str, said: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query(
            "UPDATE goal_steps SET waits_pr = NULL, waits_ref = '', waits_red = '' WHERE goal_id = ? AND id = ? \
             AND replaced_ms IS NULL",
        )
        .bind(goal)
        .bind(step)
        .execute(&mut *tx)
        .await?;
        let to = json!({ "step": step, "said": said });
        let change = group_change(goal, n, "wait_over", Value::Null, to);
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await
    }
}

impl HandleCall<goal::Wait> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Wait, _: &Ctx<Self>) -> Reply<Self, goal::Wait> {
        Reply::now(self.wait(&m.session, &m.wait).await)
    }
}

impl HandleCall<goal::DropWait> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::DropWait(session): goal::DropWait,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::DropWait> {
        Reply::now(self.drop_wait(&session).await)
    }
}

impl HandleCall<goal::SessionPr> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::SessionPr(session): goal::SessionPr,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::SessionPr> {
        let read = async {
            Ok(match self.goal_of_session(&session).await? {
                Some((goal, ..)) => newest_pr(self.pool(), &goal).await?,
                None => None,
            })
        };
        Reply::now(read.await)
    }
}

impl HandleCall<goal::Waits> for GoalsServer {
    async fn handle_call(&mut self, _: goal::Waits, _: &Ctx<Self>) -> Reply<Self, goal::Waits> {
        Reply::now(self.waits().await)
    }
}

impl HandleCall<goal::WaitOver> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::WaitOver,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::WaitOver> {
        Reply::now(self.wait_over(&m.waiting, &m.said).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An earlier run's result at the same commit is not the queued run's.
    #[test]
    fn a_queued_rerun_is_pending() {
        let at = |run: LocalRunState, attention: u32, group: &str| {
            Ci::of(&GetChecksResponse {
                attention,
                run_state: run.into(),
                checks: vec![crate::proto::anvil::v1::PrCheck {
                    group: group.into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
        };
        for (attention, group, ended) in [(0, "passed", Ci::Passed), (1, "attention", Ci::Failed)] {
            for live in [
                LocalRunState::LOCAL_RUN_STATE_QUEUED,
                LocalRunState::LOCAL_RUN_STATE_RUNNING,
            ] {
                assert_eq!(at(live, attention, group), Ci::Pending);
            }
            let done = LocalRunState::LOCAL_RUN_STATE_FINISHED;
            assert_eq!(at(done, attention, group), ended);
        }
    }
}
