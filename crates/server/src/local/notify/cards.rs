//! Red CI as inbox cards (goal anvil-does-the-upkeep-the-repository-ses, group 5). Each live goal's PR and each goal
//! repository's default branch is a CI target. A finished run whose checks changed is one `ci_card` event (subject
//! `ci`, id `<owner/name>:<target>`): red, with each failing test from its job's log, marked as touched by the change
//! or as a known flake; or green, which clears the card. Each workflow a schedule runs on that branch is a target of
//! its own, at the commit its newest run took: the branch may have moved on since. A target no longer watched (its PR
//! merged or closed) is cleared too. The inbox shows each target's last event while it is red.

use std::path::Path;

use anvil_core::ci::Failure;
use anvil_core::host_access::HostFailure;
use anvil_core::local::issue::State;
use anvil_core::pr::checks::{SCHEDULE, latest_scheduled};

use super::*;
use crate::forge::ForgeError;
use crate::proto::anvil::v1::PrCheck;
use crate::review::pr::GetJobLog;

/// One target's last run, as the card shows it.
struct Target {
    cwd: String,
    repo: String,
    /// The PR's number; 0 for the default branch.
    number: u64,
    /// "#<n>", the branch's name, or "<branch> (<workflow>)" for a scheduled one.
    name: String,
    /// The PR's page; for the branch, its commit's page (with the head once read).
    url: String,
    /// The branch, for its head (empty for a PR).
    branch: String,
    /// The branch's scheduled workflow this is, and the commit its newest run took.
    scheduled: Option<(String, String)>,
    /// The default branch's: every folder watched here that is a clone of `repo`.
    clones: Vec<String>,
}

impl Target {
    /// What is red or green here, in a ticket's words: "main's CI", or "main's scheduled browser.yml".
    fn what(&self) -> String {
        match &self.scheduled {
            Some((workflow, _)) => format!("{}'s scheduled {workflow}", self.branch),
            None => format!("{}'s CI", self.branch),
        }
    }

    /// Keeps of a branch's checks only this target's: the scheduled workflow's, or all that no schedule started.
    fn narrow(&self, got: &mut GetChecksResponse) {
        got.checks.retain(|c| match &self.scheduled {
            Some((workflow, _)) => c.event == SCHEDULE && c.workflow == *workflow,
            None => c.event != SCHEDULE,
        });
        let count = |group: &str| got.checks.iter().filter(|c| c.group == group).count() as u32;
        (got.running, got.attention) = (count("running"), count("attention"));
        let cancelled = |c: &&PrCheck| c.group == "attention" && c.label == "Cancelled";
        got.cancelled = got.checks.iter().filter(cancelled).count() as u32;
    }

    fn id(&self) -> String {
        format!("{}:{}", self.repo, self.name)
    }
}

/// Whether a failure at `location` is in the change: its file changed, or a source file of the same name in its crate
/// did (`scripts/test-changed.sh` runs a module's test of the same name).
fn touched(location: &str, changed: &[String]) -> bool {
    let file = location.split(':').next().unwrap_or_default();
    if file.is_empty() {
        return false;
    }
    if changed.iter().any(|c| c == file) {
        return true;
    }
    let stem = |p: &str| {
        Path::new(p)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
    };
    let krate = |p: &str| {
        p.split_once("/src/")
            .or(p.split_once("/tests/"))
            .map(|(k, _)| k.to_owned())
    };
    file.contains("/tests/")
        && changed
            .iter()
            .any(|c| c.contains("/src/") && stem(c) == stem(file) && krate(c) == krate(file))
}

impl Pass {
    /// Records each target's finished run once: the events recorded.
    pub(super) async fn cards(&self) -> Result<usize, AppError> {
        let (targets, unread) = self.targets().await?;
        let mut recorded = 0;
        for t in &targets {
            match self.card(t).await {
                Ok(true) => recorded += 1,
                Ok(false) => {}
                // One unreadable target (Forgejo down, a renamed repository) doesn't hold up the others.
                Err(e) => eprintln!("anvil: reading CI on {} failed: {e:?}", t.id()),
            }
        }
        // A red card whose target isn't watched any more (its PR merged or closed) goes.
        let ids: Vec<String> = targets.iter().map(Target::id).collect();
        for (id, last) in self.last_cards().await? {
            // A repository Forgejo didn't answer for this time keeps its card.
            // The name after the last ':' (a Local key has its own).
            let repo = id.rsplit_once(':').map_or(id.as_str(), |(r, _)| r);
            if last["result"] == "failed"
                && !ids.contains(&id)
                && !unread.iter().any(|u| u == repo)
                && !self.still_scheduled(repo, &last).await
            {
                let to = json!({ "result": "gone", "key": "", "target": last["target"] });
                self.record_card(&id, to).await?;
                recorded += 1;
            }
        }
        Ok(recorded)
    }

    /// Every live goal's PR (once, however many groups share it), and each goal repository's default branch; and the
    /// repositories whose default branch Forgejo didn't give (skipped, so the others still get their cards).
    async fn targets(&self) -> Result<(Vec<Target>, Vec<String>), AppError> {
        let live = "g.progress NOT IN ('done', 'ended', 'setup', 'setup_failed')";
        let prs: Vec<(String, i64, String)> = sqlx::query_as(&format!(
            "SELECT DISTINCT g.cwd, gg.pr_number, gg.pr_url FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.pr_number IS NOT NULL AND gg.state IN ('running', 'closed') AND {live}"
        ))
        .fetch_all(&self.pool)
        .await?;
        let mut cwds: Vec<String> =
            sqlx::query_scalar(&format!("SELECT DISTINCT g.cwd FROM goals g WHERE {live}"))
                .fetch_all(&self.pool)
                .await?;
        // A repository with a work queue: its main's CI holds the queue (`base`).
        for cwd in self.queue_cwds() {
            if !cwds.contains(&cwd) {
                cwds.push(cwd);
            }
        }
        let mut out = vec![];
        for (cwd, number, url) in prs {
            // Where the PR's url says; a Forgejo PR is skipped quietly while signed out.
            let found = crate::local::issues::stored_pr(&self.forges, &url).await;
            if let Ok(crate::local::issues::StoredPr::Found(home, _)) = found {
                out.push(Target {
                    cwd,
                    repo: home.key(),
                    number: number as u64,
                    name: format!("#{number}"),
                    url,
                    branch: String::new(),
                    scheduled: None,
                    clones: vec![],
                });
            }
        }
        let mut unread = vec![];
        if cwds.is_empty() {
            return Ok((out, unread));
        }
        let base = crate::actors::load(&self.pool).await?.forgejo_base_url;
        for cwd in cwds {
            let repo = crate::local::issues::repo_of(&self.pool, &cwd).await;
            if repo.is_empty() {
                continue;
            }
            let main = |t: &&mut Target| t.repo == repo && t.number == 0 && t.scheduled.is_none();
            if let Some(t) = out.iter_mut().find(main) {
                t.clones.push(cwd);
                continue;
            }
            let forge = forge_for(&self.forges, &repo).await?;
            let branch = match forge.default_branch(&repo).await {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("anvil: reading {repo}'s default branch failed: {e:?}");
                    unread.push(repo);
                    continue;
                }
            };
            let url = format!("{}/{repo}/commit/", base.trim_end_matches('/'));
            let runs = forge.branch_runs(&repo, &branch).await.unwrap_or_else(|e| {
                eprintln!("anvil: reading {repo}'s scheduled runs failed: {e:?}");
                vec![]
            });
            for (workflow, sha) in latest_scheduled(&runs) {
                out.push(Target {
                    cwd: cwd.clone(),
                    url: url.clone(),
                    repo: repo.clone(),
                    number: 0,
                    name: format!("{branch} ({workflow})"),
                    branch: branch.clone(),
                    scheduled: Some((workflow, sha)),
                    clones: vec![],
                });
            }
            out.push(Target {
                clones: vec![cwd.clone()],
                cwd,
                url,
                repo,
                number: 0,
                name: branch.clone(),
                branch,
                scheduled: None,
            });
        }
        Ok((out, unread))
    }

    /// Whether a card is a scheduled workflow's that its branch still has: its run only left the newest ones, and it
    /// stays red until a later one passes. Kept too when the forge can't say.
    async fn still_scheduled(&self, repo: &str, card: &Value) -> bool {
        let (Some(workflow), Some(branch)) = (card["workflow"].as_str(), card["branch"].as_str())
        else {
            return false;
        };
        let Ok(forge) = forge_for(&self.forges, repo).await else {
            return true;
        };
        for dir in [".forgejo", ".gitea", ".github"] {
            let path = format!("{dir}/workflows/{workflow}");
            match forge.raw_file(repo, &path, branch).await {
                Err(ForgeError::Host(HostFailure::NotFound)) => {}
                _ => return true,
            }
        }
        false
    }

    /// Each target's last card event: its id and JSON.
    async fn last_cards(&self) -> Result<Vec<(String, Value)>, AppError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT subject_id, to_json FROM events e WHERE subject = 'ci' AND action = 'ci_card' \
             AND id = (SELECT MAX(id) FROM events WHERE subject = 'ci' AND action = 'ci_card' AND subject_id = e.subject_id)",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, j)| (id, serde_json::from_str(&j).unwrap_or_default()))
            .collect())
    }

    async fn record_card(&self, id: &str, to: Value) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let change = Change {
            subject: Subject::Ci,
            id,
            action: "ci_card",
            from: Value::Null,
            to,
        };
        ledger::record(&mut tx, &Actor::System("forgejo"), change).await?;
        self.ledger.commit(tx).await
    }

    /// The target's run, recorded if it finished and isn't recorded yet: whether it was.
    async fn card(&self, t: &Target) -> Result<bool, AppError> {
        let sha = if let Some((_, sha)) = &t.scheduled {
            sha.clone()
        } else if t.branch.is_empty() {
            String::new()
        } else {
            let head = forge_for(&self.forges, &t.repo)
                .await?
                .branch_head(&t.repo, &t.branch)
                .await
                .map_err(|e| AppError::Precondition(format!("{e:?}")))?;
            // A PR merged, by anyone: a work session's sandbox can't fetch, so its clone's `origin/<branch>` follows here.
            let tracked = format!("refs/remotes/origin/{}", t.branch);
            for cwd in &t.clones {
                if crate::local::commit_of(cwd, &tracked).await.as_ref() != Some(&head)
                    && let Err(e) = crate::local::fetch_branch(cwd, &t.branch).await
                {
                    eprintln!("anvil: fetching {} in {cwd} failed: {e:?}", t.branch);
                }
            }
            head
        };
        let mut got = match self.read.get(&(t.repo.clone(), t.number)) {
            Some(got) if t.number > 0 => got.clone(),
            _ => self
                .pr
                .send(GetChecks {
                    repo: t.repo.clone(),
                    number: t.number,
                    sha,
                })
                .await
                .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??,
        };
        if t.number == 0 {
            t.narrow(&mut got);
        }
        if t.number == 0
            && self.queue_cwds().contains(&t.cwd)
            && let Err(e) = self.base(t, &got).await
        {
            eprintln!("anvil: holding {}'s queue on its CI failed: {e:?}", t.id());
        }
        if got.running > 0 || got.checks.is_empty() {
            return Ok(false);
        }
        let key = run_key(&got);
        let id = t.id();
        let last = self
            .last_cards()
            .await?
            .into_iter()
            .find(|(i, _)| *i == id)
            .map(|(_, j)| j);
        if last.as_ref().is_some_and(|j| j["key"] == key.as_str()) {
            return Ok(false);
        }
        let url = if t.number == 0 {
            format!("{}{}", t.url, got.head_sha)
        } else {
            t.url.clone()
        };
        let mut to = json!({
            "repo": t.cwd, "target": t.name, "url": url, "sha": got.head_sha, "key": key, "number": t.number,
        });
        if let Some((workflow, _)) = &t.scheduled {
            to["workflow"] = json!(workflow);
            to["branch"] = json!(t.branch);
        }
        if got.attention == 0 {
            to["result"] = json!("passed");
            // A green first run is nothing to clear.
            if last.is_none() {
                return Ok(false);
            }
            self.record_card(&id, to).await?;
            return Ok(true);
        }
        // Only cancelled (most often a newer commit's run replaced it): nothing failed, so no red card.
        if got.attention == got.cancelled {
            return Ok(false);
        }
        let mut failures = vec![];
        for c in got.checks.iter().filter(|c| c.group == "attention") {
            let parsed = if c.job_id > 0 {
                self.failures(t, c, &got.head_sha).await
            } else {
                vec![]
            };
            if parsed.is_empty() {
                failures.push(json!({ "check": c.name, "error": c.label, "job_id": c.job_id }));
            }
            for f in parsed {
                failures.push(json!({
                    "check": c.name, "test": f.test, "location": f.location, "error": f.error, "job_id": c.job_id,
                }));
            }
        }
        self.triage(t, &got.head_sha, &url, &mut failures).await;
        to["result"] = json!("failed");
        to["rerun"] = json!(failures.iter().all(|f| f["mark"] == "flake"));
        to["failures"] = json!(failures);
        self.record_card(&id, to).await?;
        Ok(true)
    }

    /// The repositories with a work queue (queued or running items, or open PRs), not those only started.
    fn queue_cwds(&self) -> Vec<String> {
        let work = self.goals.watch_work();
        let list = work.borrow();
        list.repositories
            .iter()
            .filter(|r| !r.items.is_empty() || r.open_prs > 0)
            .map(|r| r.cwd.clone())
            .collect()
    }

    /// A target's last event of `action` (subject `ci`).
    async fn last_event(&self, id: &str, action: &str) -> Result<Option<Value>, AppError> {
        let j: Option<String> = sqlx::query_scalar(
            "SELECT to_json FROM events WHERE subject = 'ci' AND action = ? AND subject_id = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(action)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(j.and_then(|j| serde_json::from_str(&j).ok()))
    }

    async fn record_ci(
        &self,
        id: &str,
        action: &str,
        by: Actor,
        to: Value,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let change = Change {
            subject: Subject::Ci,
            id,
            action,
            from: Value::Null,
            to,
        };
        ledger::record(&mut tx, &by, change).await?;
        self.ledger.commit(tx).await
    }

    /// A branch target's CI, for the work queue: main's is recorded (`base_state`) and holds the queue from a red run
    /// until one passes; a scheduled workflow's never does. Either one red is rerun once (its failing Actions jobs);
    /// red again (or nothing to rerun), an automated ticket is filed (`base_fix`), and the inbox asks the reader to mark it ready and
    /// queue it: nothing is queued that the reader didn't mark ready. Queued, main's fix runs despite the hold. A
    /// ticket is never filed again at its commit; while it is open and not deferred, a new red commit comments on it instead of filing.
    async fn base(&self, t: &Target, got: &GetChecksResponse) -> Result<(), AppError> {
        let id = t.id();
        let sha = got.head_sha.as_str();
        let red = match t.scheduled {
            // Only cancelled: nothing failed.
            Some(_) => got.running == 0 && got.attention > got.cancelled,
            None => self.base_state(t, got).await? == "failed",
        };
        let rerun = self
            .last_event(&id, "ci_rerun")
            .await?
            .filter(|j| j["sha"] == sha);
        if !red {
            if got.running == 0
                && got.attention == 0
                && !got.checks.is_empty()
                && let Some(r) = &rerun
            {
                self.unreliable(t, sha, r).await?;
            }
            return Ok(());
        }
        let scheduled = t.scheduled.is_some();
        let key = run_key(got);
        match rerun {
            None => {
                let mut jobs: Vec<i64> = got
                    .checks
                    .iter()
                    .filter(|c| c.group == "attention" && c.job_id > 0)
                    .map(|c| c.job_id)
                    .collect();
                jobs.dedup();
                // Read each failing job's log before the rerun starts: the attempt that failed, or none could be
                // read. A log that can't be read never stops the rerun.
                let mut tests: Vec<String> = vec![];
                let mut unreadable: Vec<i64> = vec![];
                let mut readable_jobs = 0usize;
                for c in got
                    .checks
                    .iter()
                    .filter(|c| c.group == "attention" && c.job_id > 0)
                {
                    match self.read_failures(t, c, sha).await {
                        Some(found) => {
                            readable_jobs += 1;
                            for f in found {
                                if !tests.contains(&f.test) {
                                    tests.push(f.test);
                                }
                            }
                        }
                        None => {
                            if !unreadable.contains(&c.job_id) {
                                unreadable.push(c.job_id);
                            }
                        }
                    }
                }
                // A job Forgejo won't run again (no rerun there) is skipped: the rerun is spent either way, so the
                // next pass doesn't try again and a red main still gets its fix.
                let failed_jobs = jobs.clone();
                let mut rerun = vec![];
                if !jobs.is_empty() {
                    let forge = forge_for(&self.forges, &t.repo).await?;
                    for job in jobs {
                        match forge.rerun_job(&t.repo, job).await {
                            Ok(()) => rerun.push(job),
                            Err(e) => eprintln!(
                                "anvil: Forgejo refused to run {}'s job {job} again: {e:?}",
                                t.id()
                            ),
                        }
                    }
                    let mut to = json!({
                        "how": "rerun", "jobs": rerun, "failed_jobs": failed_jobs,
                        "sha": sha, "key": key, "auto": true,
                    });
                    if !tests.is_empty() {
                        to["tests"] = json!(tests);
                    } else if unreadable.is_empty() && readable_jobs > 0 {
                        to["no_test_names"] = json!(true);
                    } else {
                        to["tests_unread"] = json!(true);
                    }
                    if !unreadable.is_empty() {
                        to["unreadable_jobs"] = json!(unreadable);
                    }
                    self.record_ci(&id, "ci_rerun", Actor::System("anvil"), to)
                        .await?;
                }
                if !rerun.is_empty() {
                    return Ok(());
                }
            }
            // The rerun hasn't ended: this is still the run it reran (a rerun Forgejo refused every job of waits on nothing).
            Some(r)
                if r["key"] == key.as_str()
                    && r["jobs"].as_array().is_some_and(|j| !j.is_empty()) =>
            {
                return Ok(());
            }
            Some(_) => {}
        }
        // A ticket already covers this commit (filed or commented at it), whatever became of it.
        let last_fix = self.last_event(&id, "base_fix").await?;
        if last_fix.as_ref().is_some_and(|j| j["sha"] == sha) {
            return Ok(());
        }
        let short = &sha[..sha.len().min(10)];
        let failing: Vec<String> = got
            .checks
            .iter()
            .filter(|c| c.group == "attention")
            .map(|c| format!("- {}", c.name))
            .collect();
        // A ticket of the branch still open and not deferred, the newest first, takes the new red commit as a comment.
        let tickets: Vec<String> = sqlx::query_scalar(
            "SELECT json_extract(to_json, '$.issue') FROM events WHERE subject = 'ci' AND action = 'base_fix' \
             AND subject_id = ? GROUP BY 1 ORDER BY MAX(id) DESC",
        )
        .bind(&id)
        .fetch_all(&self.pool)
        .await?;
        for open in &tickets {
            let i = self
                .issues
                .get(open)
                .await?
                .issue
                .into_option()
                .unwrap_or_default();
            let live = matches!(
                State::parse(&i.state),
                Some(State::Open | State::InProgress)
            );
            let deferred = i.ticket_decision.as_known()
                == Some(crate::proto::anvil::v1::TicketDecision::TICKET_DECISION_DEFER);
            if live && !deferred {
                let body = format!(
                    "{} is red again at `{sha}` ({}{sha}). Failing:\n\n{}",
                    t.what(),
                    t.url,
                    failing.join("\n")
                );
                self.issues
                    .comment(Actor::System("anvil"), open, &body)
                    .await?;
                let to = json!({ "cwd": t.cwd, "sha": sha, "issue": open, "comment": true, "scheduled": scheduled });
                return self
                    .record_ci(&id, "base_fix", Actor::System("anvil"), to)
                    .await;
            }
        }
        let what = t.what();
        let (holds, until) = match scheduled {
            true => ("It doesn't hold the work queue.", ".".to_owned()),
            false => (
                "The work queue holds until it is green.",
                format!(": the queue holds until {} is green.", t.branch),
            ),
        };
        let issue = self
            .issues
            .create(crate::local::issues::NewIssue {
                actor: Actor::System("anvil"),
                session: String::new(),
                kind: String::new(),
                cwd: t.cwd.clone(),
                r#type: "bug".into(),
                title: format!("Fix {what} at {short}"),
                body: format!(
                    "{what} is red at `{sha}` ({}{sha}), and again after one rerun. {holds} Failing:\n\n{}",
                    t.url,
                    failing.join("\n")
                ),
                goal: String::new(),
                replaces: String::new(),
            })
            .await?;
        let to = json!({ "cwd": t.cwd, "sha": sha, "issue": issue.id, "scheduled": scheduled });
        self.record_ci(&id, "base_fix", Actor::System("anvil"), to)
            .await?;
        let subject = format!("Fix {what}");
        let body = format!(
            "Anvil filed {} \"{}\". Mark it ready for work and queue it to fix {what}{until}",
            issue.id, issue.title
        );
        if let Err(e) = self
            .inbox
            .notice(
                &t.cwd,
                crate::local::inbox::Settles::Branch(id),
                true,
                &subject,
                body,
                vec![],
            )
            .await
        {
            eprintln!("anvil: posting \"{subject}\" to the inbox failed: {e:?}");
        }
        Ok(())
    }

    /// Main's CI as the work queue reads it: `base_ci` (pending, passed or failed at its head), recorded when it
    /// changes, its address too: the check that decides the state (`run`), else the commit.
    async fn base_state(
        &self,
        t: &Target,
        got: &GetChecksResponse,
    ) -> Result<&'static str, AppError> {
        let id = t.id();
        let sha = got.head_sha.as_str();
        let last = self.last_event(&id, "base_ci").await?;
        // Passes in a row that found no run at this head.
        let mut empty = 0;
        let state = if got.running > 0 {
            "pending"
        } else if got.checks.is_empty() {
            // No run yet at a new head, in a repository that has CI: it is on its way, for a few passes. A commit no
            // workflow runs on (a path filter) has none: then it is `none`, which leaves the queue as it was.
            let Some(last) = &last else {
                return Ok("none");
            };
            match last["state"].as_str().filter(|_| last["sha"] == sha) {
                Some("none") => "none",
                Some("pending") => {
                    empty = last["empty"].as_i64().unwrap_or(0) + 1;
                    if empty > EMPTY_PASSES {
                        "none"
                    } else {
                        "pending"
                    }
                }
                _ => {
                    empty = 1;
                    "pending"
                }
            }
        } else if got.attention > 0 {
            "failed"
        } else {
            "passed"
        };
        let group = match state {
            "failed" => "attention",
            _ => "running",
        };
        // One going before one waiting, one that failed before one cancelled.
        let run = got
            .checks
            .iter()
            .filter(|c| c.group == group && !c.url.is_empty())
            .min_by_key(|c| matches!(c.label.as_str(), "Queued" | "Cancelled"));
        let url = run.map_or_else(|| format!("{}{sha}", t.url), |c| c.url.clone());
        if last.as_ref().is_none_or(|j| {
            j["sha"] != sha
                || j["state"] != state
                || j["url"] != url
                || j["empty"].as_i64().unwrap_or(0) != empty
        }) {
            let mut to = json!({ "cwd": t.cwd, "sha": sha, "state": state, "url": url, "run": run.is_some() });
            if empty > 0 && state == "pending" {
                to["empty"] = json!(empty);
            }
            self.record_ci(&id, "base_ci", Actor::System("forgejo"), to)
                .await?;
        }
        Ok(state)
    }

    /// A red run whose automatic rerun passed: record at that commit that its failing tests (or the failed job whose
    /// log couldn't be read) are unreliable, in the Orchestration thread or an info notice. Once per commit.
    async fn unreliable(&self, t: &Target, sha: &str, rerun: &Value) -> Result<(), AppError> {
        let id = t.id();
        if rerun["jobs"].as_array().is_none_or(|j| j.is_empty()) {
            return Ok(());
        }
        let recorded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM events WHERE subject = 'ci' AND action = 'ci_unreliable' \
             AND subject_id = ? AND json_extract(to_json, '$.sha') = ?)",
        )
        .bind(&id)
        .bind(sha)
        .fetch_one(&self.pool)
        .await?;
        if recorded {
            return Ok(());
        }
        let tests: Vec<String> = rerun["tests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let jobs: Vec<i64> = rerun["failed_jobs"]
            .as_array()
            .or_else(|| rerun["jobs"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_i64())
            .collect();
        let unread = rerun["tests_unread"] == true
            || rerun["unreadable_jobs"]
                .as_array()
                .is_some_and(|j| !j.is_empty());
        let no_test_names = rerun["no_test_names"] == true;
        let mut to = json!({ "cwd": t.cwd, "target": t.name, "sha": sha, "jobs": jobs });
        if !tests.is_empty() {
            to["tests"] = json!(tests);
        } else if unread {
            to["tests_unread"] = json!(true);
        } else if no_test_names {
            to["no_test_names"] = json!(true);
        } else {
            to["tests_not_recorded"] = json!(true);
        }
        self.record_ci(&id, "ci_unreliable", Actor::System("anvil"), to)
            .await?;
        let what = t.what();
        let job_list = jobs
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let body = if !tests.is_empty() {
            let names = tests.join("\n");
            format!(
                "{what} at `{sha}` failed, then passed on its rerun. Recorded as unreliable at that commit:\n\n{}",
                anvil_core::ci::fence(&names)
            )
        } else if unread {
            format!(
                "{what} at `{sha}` failed in job {job_list}, then passed on its rerun. The failing tests couldn't \
                 be read, so the run is recorded as unreliable at that commit."
            )
        } else if no_test_names {
            format!(
                "{what} at `{sha}` failed in job {job_list}, then passed on its rerun. The log named no failing \
                 test, so the run is recorded as unreliable at that commit."
            )
        } else {
            format!(
                "{what} at `{sha}` failed in job {job_list}, then passed on its rerun. Its failing tests weren't \
                 recorded, so the run is recorded as unreliable at that commit."
            )
        };
        self.inbox.orchestration_note(&t.cwd, body).await;
        Ok(())
    }

    /// The failing tests a check's log names, or `None` when the log couldn't be read; of the attempt that failed:
    /// `base` may have started the next one just before.
    async fn read_failures(&self, t: &Target, check: &PrCheck, sha: &str) -> Option<Vec<Failure>> {
        let job_id = check.job_id;
        let got = self
            .pr
            .send(GetJobLog {
                repo: t.repo.clone(),
                number: t.number,
                job_id,
                attempt: check.attempt,
                checked: false,
                skip: vec![],
                sha: sha.to_owned(),
            })
            .await;
        let got = match got {
            Ok(Ok(g)) => g,
            Ok(Err(e)) => {
                eprintln!("anvil: reading job {job_id}'s log failed: {e:?}");
                return None;
            }
            Err(e) => {
                eprintln!("anvil: reading job {job_id}'s log failed: {e:?}");
                return None;
            }
        };
        let whole: String = if got.steps.is_empty() {
            got.text
        } else {
            got.steps.iter().map(|s| format!("{}\n", s.text)).collect()
        };
        Some(anvil_core::ci::failures(&whole))
    }

    /// The failing tests a check's log names (none when it can't be read), of the attempt that failed.
    async fn failures(&self, t: &Target, check: &PrCheck, sha: &str) -> Vec<Failure> {
        self.read_failures(t, check, sha).await.unwrap_or_default()
    }

    /// Marks each failure: `touched` when its test's file is in the change, else `flake` when an open "Flaky …" issue
    /// of the repository names its test (the occurrence is commented there). One that names no test gets no mark.
    async fn triage(&self, t: &Target, sha: &str, url: &str, failures: &mut [Value]) {
        let changed = changed_files(&self.forges, t, sha).await;
        let flaky: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT id, title, body FROM issues WHERE cwd = ? AND state IN ('open', 'in_progress') \
             AND lower(title) LIKE 'flaky%'",
        )
        .bind(&t.cwd)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        for f in failures.iter_mut() {
            let field = |k: &str| f[k].as_str().unwrap_or_default().to_owned();
            let (location, test, error) = (field("location"), field("test"), field("error"));
            if touched(&location, &changed) {
                f["mark"] = json!("touched");
                continue;
            }
            let Some((issue, _, _)) = flaky
                .iter()
                .find(|(_, title, body)| names(title, &test) || names(body, &test))
            else {
                continue;
            };
            f["mark"] = json!("flake");
            f["issue_id"] = json!(issue);
            let body = format!(
                "Failed again on {} at `{sha}` ({url}):\n\n{}",
                t.name,
                anvil_core::ci::fence(&format!("{test} at {location}\n{error}"))
            );
            if let Err(e) = self.issues.comment(Actor::System("ci"), issue, &body).await {
                eprintln!("anvil: commenting flaky issue {issue} failed: {e:?}");
            }
        }
    }
}

/// Rerun on a card of known flakes alone: its failing jobs run again on Forgejo; a PR's, on a Forgejo without rerun,
/// by an empty commit pushed to the goal's branch. Recorded as `ci_rerun`; the card stays until the new run ends.
pub(crate) async fn rerun(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    ledger: &Ledger,
    id: &str,
) -> Result<String, AppError> {
    let last: Option<String> = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject = 'ci' AND action = 'ci_card' AND subject_id = ? \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let card: Value = last
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    if card["result"] != "failed" {
        return Err(AppError::Precondition(
            "This CI card is not red any more.".into(),
        ));
    }
    if card["rerun"] != true {
        return Err(AppError::Precondition(
            "Rerun is for a card whose failures are all known flakes: fix the others.".into(),
        ));
    }
    let repo = id.split_once(':').map_or(id, |(r, _)| r);
    let mut jobs: Vec<i64> = card["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["job_id"].as_i64())
        .filter(|j| *j > 0)
        .collect();
    jobs.dedup();
    let pr_card = card["number"].as_u64().unwrap_or_default() > 0;
    let forge = forge_for(forges, repo).await?;
    let mut how = "rerun";
    // Failures from commit statuses have no Actions job to run again: a PR's CI runs again on a new commit.
    if jobs.is_empty() {
        if !pr_card {
            return Err(AppError::Precondition(
                "Nothing to rerun: these failures aren't Forgejo Actions jobs. Run that CI again where it runs.".into(),
            ));
        }
        empty_commit(pool, &card).await?;
        how = "empty commit";
    }
    for job in &jobs {
        match forge.rerun_job(repo, *job).await {
            Ok(()) => {}
            Err(ForgeError::Host(HostFailure::NotFound)) if pr_card => {
                empty_commit(pool, &card).await?;
                how = "empty commit";
                break;
            }
            Err(e) => {
                return Err(AppError::Precondition(format!(
                    "Forgejo refused to run job {job} again: {e:?}"
                )));
            }
        }
    }
    let mut tx = crate::begin(pool).await?;
    let change = Change {
        subject: Subject::Ci,
        id,
        action: "ci_rerun",
        from: Value::Null,
        // The red run's key: the work queue's watcher waits for this rerun to end before calling main red again.
        to: json!({ "how": how, "jobs": jobs, "sha": card["sha"], "key": card["key"] }),
    };
    ledger::record(&mut tx, &Actor::Reader, change).await?;
    ledger.commit(tx).await?;
    Ok(how.to_owned())
}

/// Passes with no run at main's head before it reads `none`, not `pending` (a commit no workflow runs on).
const EMPTY_PASSES: i64 = 5;

/// A run's identity: its head and each check's id, attempt and group. A rerun changes it.
fn run_key(got: &GetChecksResponse) -> String {
    let mut parts: Vec<String> = got
        .checks
        .iter()
        .map(|c| format!("{}:{}:{}", c.id, c.attempt, c.group))
        .collect();
    parts.sort();
    format!("{}|{}", got.head_sha, parts.join(","))
}

/// Whether `text` names `name` on its own: not as part of a longer name (`tests::slow` in `tests::slow_one`).
fn names(text: &str, name: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':');
    !name.is_empty()
        && text.match_indices(name).any(|(at, _)| {
            !part(text[..at].chars().next_back()) && !part(text[at + name.len()..].chars().next())
        })
}

/// An empty commit on the goal's branch, pushed: the PR's CI runs again. In the goal's worktree, as the reader.
async fn empty_commit(pool: &SqlitePool, card: &Value) -> Result<(), AppError> {
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT gg.worktree, gg.branch FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.pr_number = ? AND g.cwd = ? AND gg.worktree != '' AND gg.branch != '' ORDER BY gg.n DESC LIMIT 1",
    )
    .bind(card["number"].as_i64())
    .bind(card["repo"].as_str())
    .fetch_optional(pool)
    .await?;
    let Some((worktree, branch)) = found.filter(|(w, _)| Path::new(w).is_dir()) else {
        return Err(AppError::Precondition(
            "This Forgejo can't rerun a job, and the PR's worktree is gone: push to it to run CI again.".into(),
        ));
    };
    // `--allow-empty` still commits the index: a session's staged work would be pushed under this message.
    if crate::local::git(&worktree, &["diff", "--cached", "--quiet"])
        .await
        .is_err()
    {
        return Err(AppError::Precondition(
            "A session has staged changes in the PR's worktree: rerun once it has committed them."
                .into(),
        ));
    }
    crate::local::git(
        &worktree,
        &[
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Run CI again (known flakes)",
        ],
    )
    .await?;
    crate::local::git(&worktree, &["push", "--quiet", "origin", &branch]).await?;
    Ok(())
}

/// The files the run's change touches, from Forgejo's diff (no git here: the watcher must not wait on a fetch): the
/// PR's whole diff, or the branch head's commit. None when Forgejo can't say.
async fn changed_files(forges: &Handle<Forges>, t: &Target, sha: &str) -> Vec<String> {
    let diff = async {
        let forge = forge_for(forges, &t.repo).await?;
        let got = if t.number == 0 {
            forge.commit_diff(&t.repo, sha).await
        } else {
            forge.pull_diff(&t.repo, t.number).await
        };
        got.map_err(|e| AppError::Precondition(format!("{e:?}")))
    };
    match diff.await {
        Ok(d) => diff_files(&d),
        Err(e) => {
            eprintln!("anvil: listing {}'s changed files failed: {e:?}", t.id());
            vec![]
        }
    }
}

/// The files a unified diff changes (their new paths).
fn diff_files(diff: &str) -> Vec<String> {
    diff.lines()
        .filter_map(|l| l.strip_prefix("diff --git a/"))
        .filter_map(|l| l.rsplit_once(" b/").map(|(_, b)| b.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_touched_by_its_file_or_its_module() {
        let changed = vec![
            "crates/core/src/ci.rs".to_owned(),
            "e2e/inbox.spec.ts".to_owned(),
        ];
        assert!(touched("e2e/inbox.spec.ts:39:1", &changed));
        assert!(touched("crates/core/tests/ci.rs:12:5", &changed));
        assert!(
            !touched("crates/server/tests/ci.rs:12:5", &changed),
            "another crate"
        );
        assert!(!touched("crates/core/tests/queue.rs:1:1", &changed));
        assert!(!touched("", &changed));
    }

    #[test]
    fn a_diff_names_its_files() {
        let d = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\ndiff --git a/old.rs b/new.rs\n";
        assert_eq!(diff_files(d), ["src/a.rs", "new.rs"]);
    }
}
