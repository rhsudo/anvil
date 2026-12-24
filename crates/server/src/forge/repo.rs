//! `RepoForge`: one forge a repository resolves to. Each method hands the call to that forge's adapter.

use std::collections::HashMap;

use anvil_core::pr::base_ci::{BaseCi, Merge};
use anvil_core::pr::review_threads::ReviewComment;
use anvil_core::pr::review_write::ReviewPlan;
use anvil_core::queue::signals::{Checks, ChecksState, HeadActors, Readiness, SignalReview};
use anvil_core::workbench::{ReviewMember, Role};

use super::{
    ActionSources, BaseRules, BranchCommit, Cached, Candidates, Discovered, Forge, ForgeError,
    Found, PrWrite, Prefs, SummarySources, Tracker,
};
use crate::actors::AppError;
use crate::forgejo::{Client, host, sync};

use super::local::LocalForge;

/// A forge a repository is on: Forgejo, or Local (PRs between branches on this machine).
#[derive(Clone)]
pub enum RepoForge {
    Forgejo(Client),
    Local(LocalForge),
}

impl std::fmt::Debug for RepoForge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Forgejo(c) => write!(f, "Forgejo({})", c.base()),
            Self::Local(_) => f.write_str("Local"),
        }
    }
}

/// Force-pushes `to` onto `origin`'s `branch` in the checkout at `cwd`, with a lease on `theirs`: the only copy of the
/// lease, for a forge's `push_branch` and for a repository with no forge.
pub(crate) async fn push_lease(
    cwd: &str,
    branch: &str,
    to: &str,
    theirs: &str,
) -> Result<(), AppError> {
    let lease = format!("--force-with-lease=refs/heads/{branch}:{theirs}");
    let refspec = format!("{to}:refs/heads/{branch}");
    crate::local::git(cwd, &["push", "--quiet", &lease, "origin", &refspec])
        .await
        .map(drop)
}

const H: fn(anvil_core::host_access::HostFailure) -> ForgeError = ForgeError::Host;

fn refused(e: AppError) -> ForgeError {
    match e {
        AppError::Host(_, f) => ForgeError::Host(f),
        AppError::Invalid(s) | AppError::Precondition(s) => ForgeError::Refused(s),
        AppError::Db(e) => ForgeError::Refused(e.to_string()),
    }
}

impl Forge for RepoForge {
    async fn account(&self) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::login(c.api()).await.map_err(H),
            Self::Local(l) => l.account().await,
        }
    }

    async fn discover(&self, prefs: &Prefs, now: i64) -> Result<Discovered, ForgeError> {
        match self {
            Self::Forgejo(c) => sync::discover(c.api(), prefs, now).await.map_err(H),
            Self::Local(l) => l.discover(prefs, now).await,
        }
    }

    async fn refresh(
        &self,
        login: &str,
        found: Vec<Found>,
        watched: Vec<ReviewMember>,
        cache: &HashMap<String, Cached>,
        prefs: &Prefs,
        now: i64,
    ) -> Result<(Vec<Cached>, Vec<String>), ForgeError> {
        match self {
            Self::Forgejo(c) => sync::refresh(c.api(), login, found, watched, cache, prefs, now)
                .await
                .map_err(H),
            Self::Local(l) => l.refresh(login, found, watched, cache, prefs, now).await,
        }
    }

    async fn base_ci(
        &self,
        login: &str,
        watched: &[String],
        previous: &[BaseCi],
        now: i64,
    ) -> Vec<BaseCi> {
        match self {
            Self::Forgejo(c) => {
                sync::base_ci(c.api(), login, watched, previous, c.base(), now).await
            }
            Self::Local(l) => l.base_ci(login, watched, previous, now).await,
        }
    }

    async fn list_open_prs(&self, repo: &str) -> Result<Vec<ReviewMember>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::list_open_pulls(c.api(), repo).await.map_err(H),
            Self::Local(l) => l.list_open_prs(repo).await,
        }
    }

    async fn pull(&self, repo: &str, number: u64, role: Role) -> Result<ReviewMember, ForgeError> {
        match self {
            Self::Forgejo(c) => host::pull(c.api(), repo, number, role).await.map_err(H),
            Self::Local(l) => l.pull(repo, number, role).await,
        }
    }

    async fn pull_with_base(
        &self,
        repo: &str,
        number: u64,
        role: Role,
    ) -> Result<(ReviewMember, String), ForgeError> {
        match self {
            Self::Forgejo(c) => host::pull_with_base(c.api(), repo, number, role)
                .await
                .map_err(H),
            Self::Local(l) => l.pull_with_base(repo, number, role).await,
        }
    }

    async fn pull_text(&self, repo: &str, number: u64) -> Result<(String, String), ForgeError> {
        match self {
            Self::Forgejo(c) => host::pull_text(c.api(), repo, number).await.map_err(H),
            Self::Local(l) => l.pull_text(repo, number).await,
        }
    }

    async fn create_pull(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(i64, String), ForgeError> {
        match self {
            Self::Forgejo(c) => host::create_pull(c.api(), repo, head, base, title, body)
                .await
                .map_err(ForgeError::Refused),
            Self::Local(l) => l.create_pull(repo, head, base, title, body).await,
        }
    }

    async fn write(&self, repo: &str, number: u64, write: PrWrite) -> Result<(), ForgeError> {
        match self {
            Self::Forgejo(c) => host::write_pull(c.api(), repo, number, write).await,
            Self::Local(l) => l.write(repo, number, write).await,
        }
    }

    async fn pull_diff(&self, repo: &str, number: u64) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::pull_diff(c.api(), repo, number).await.map_err(H),
            Self::Local(l) => l.pull_diff(repo, number).await,
        }
    }

    async fn pull_commits(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<Vec<serde_json::Value>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::pull_commits(c.api(), repo, number).await.map_err(H),
            Self::Local(l) => l.pull_commits(repo, number).await,
        }
    }

    async fn commit_diff(&self, repo: &str, sha: &str) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::commit_diff(c.api(), repo, sha).await.map_err(H),
            Self::Local(l) => l.commit_diff(repo, sha).await,
        }
    }

    async fn raw_file(&self, repo: &str, path: &str, sha: &str) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::raw_file(c.api(), repo, path, sha).await.map_err(H),
            Self::Local(l) => l.raw_file(repo, path, sha).await,
        }
    }

    async fn branch_head(&self, repo: &str, branch: &str) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::branch_head(c.api(), repo, branch).await.map_err(H),
            Self::Local(l) => l.branch_head(repo, branch).await,
        }
    }

    async fn branch_exists(&self, repo: &str, branch: &str) -> Result<bool, ForgeError> {
        match self {
            Self::Forgejo(c) => host::branch_exists(c.api(), repo, branch).await.map_err(H),
            Self::Local(l) => l.branch_exists(repo, branch).await,
        }
    }

    async fn branch_commits(
        &self,
        repo: &str,
        branch: &str,
        since: Option<&str>,
    ) -> Result<Vec<BranchCommit>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::branch_commits(c.api(), repo, branch, since)
                .await
                .map_err(H),
            Self::Local(l) => l.branch_commits(repo, branch, since).await,
        }
    }

    async fn default_branch(&self, repo: &str) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::default_branch(c.api(), repo).await.map_err(H),
            Self::Local(l) => l.default_branch(repo).await,
        }
    }

    async fn push_branch(
        &self,
        cwd: &str,
        branch: &str,
        to: &str,
        theirs: &str,
    ) -> Result<(), ForgeError> {
        match self {
            // A Forgejo repository is the checkout's `origin`; git holds the credentials.
            Self::Forgejo(_) => push_lease(cwd, branch, to, theirs).await.map_err(refused),
            Self::Local(l) => l.push_branch(cwd, branch, to, theirs).await,
        }
    }

    async fn action_runs(
        &self,
        repo: &str,
        head_sha: &str,
    ) -> Result<Vec<serde_json::Value>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::action_runs(c.api(), repo, head_sha).await.map_err(H),
            Self::Local(l) => l.action_runs(repo, head_sha).await,
        }
    }

    async fn branch_runs(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Vec<serde_json::Value>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::branch_runs(c.api(), repo, branch).await.map_err(H),
            Self::Local(l) => l.branch_runs(repo, branch).await,
        }
    }

    async fn run_jobs(
        &self,
        repo: &str,
        run_ids: &[i64],
    ) -> Result<Vec<serde_json::Value>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::run_jobs(c.api(), repo, run_ids).await.map_err(H),
            Self::Local(l) => l.run_jobs(repo, run_ids).await,
        }
    }

    async fn action_job(&self, repo: &str, job_id: i64) -> Result<serde_json::Value, ForgeError> {
        match self {
            Self::Forgejo(c) => host::action_job(c.api(), repo, job_id).await.map_err(H),
            Self::Local(l) => l.action_job(repo, job_id).await,
        }
    }

    async fn job_log(
        &self,
        repo: &str,
        job_id: i64,
        attempt: u32,
        step: Option<u32>,
    ) -> Result<Vec<u8>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::job_log(c.api(), repo, job_id, attempt, step)
                .await
                .map_err(H),
            Self::Local(l) => l.job_log(repo, job_id, attempt, step).await,
        }
    }

    async fn rerun_job(&self, repo: &str, job_id: i64) -> Result<(), ForgeError> {
        match self {
            Self::Forgejo(c) => host::rerun_job(c.api(), repo, job_id).await.map_err(H),
            Self::Local(l) => l.rerun_job(repo, job_id).await,
        }
    }

    async fn commit_statuses(
        &self,
        repo: &str,
        sha: &str,
    ) -> Result<Vec<serde_json::Value>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::commit_statuses(c.api(), repo, sha).await.map_err(H),
            Self::Local(l) => l.commit_statuses(repo, sha).await,
        }
    }

    async fn combined_status(&self, repo: &str, sha: &str) -> Result<Checks, ForgeError> {
        match self {
            Self::Forgejo(c) => host::combined_status(c.api(), repo, sha).await.map_err(H),
            Self::Local(l) => l.combined_status(repo, sha).await,
        }
    }

    async fn combined_status_json(
        &self,
        repo: &str,
        sha: &str,
    ) -> Result<serde_json::Value, ForgeError> {
        match self {
            Self::Forgejo(c) => host::combined_status_json(c.api(), repo, sha)
                .await
                .map_err(H),
            Self::Local(l) => l.combined_status_json(repo, sha).await,
        }
    }

    async fn head_commit(
        &self,
        repo: &str,
        sha: &str,
    ) -> Result<(HeadActors, Option<String>), ForgeError> {
        match self {
            Self::Forgejo(c) => host::head_commit(c.api(), repo, sha).await.map_err(H),
            Self::Local(l) => l.head_commit(repo, sha).await,
        }
    }

    async fn merged(&self, repo: &str, number: u64) -> Result<Option<Merge>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::pull_merge(c.api(), repo, number).await.map_err(H),
            Self::Local(l) => l.merged(repo, number).await,
        }
    }

    async fn summary_sources(&self, repo: &str, number: u64) -> Result<SummarySources, ForgeError> {
        match self {
            Self::Forgejo(c) => host::summary_sources(c.api(), repo, number)
                .await
                .map_err(H),
            Self::Local(l) => l.summary_sources(repo, number).await,
        }
    }

    async fn action_sources(&self, repo: &str, number: u64) -> Result<ActionSources, ForgeError> {
        match self {
            Self::Forgejo(c) => host::action_sources(c.api(), repo, number).await.map_err(H),
            Self::Local(l) => l.action_sources(repo, number).await,
        }
    }

    async fn base_rules(&self, repo: &str, branch: &str) -> Result<BaseRules, ForgeError> {
        match self {
            Self::Forgejo(c) => host::base_rules(c.api(), repo, branch).await.map_err(H),
            Self::Local(l) => l.base_rules(repo, branch).await,
        }
    }

    async fn behind_by(&self, member: &ReviewMember) -> Option<u32> {
        match self {
            Self::Forgejo(c) => host::behind_by(c.api(), member).await,
            Self::Local(l) => l.behind_by(member).await,
        }
    }

    fn readiness(
        &self,
        member: &ReviewMember,
        opinions: &[SignalReview],
        checks: ChecksState,
        rules: BaseRules,
        behind_by: Option<u32>,
    ) -> Readiness {
        match self {
            Self::Forgejo(_) => host::readiness(member, opinions, checks, rules, behind_by),
            Self::Local(l) => l.readiness(member, opinions, checks, rules, behind_by),
        }
    }

    async fn candidates(&self, repo: &str) -> Result<Candidates, ForgeError> {
        match self {
            Self::Forgejo(c) => host::candidates(c.api(), repo).await.map_err(H),
            Self::Local(l) => l.candidates(repo).await,
        }
    }

    async fn review_comments(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<Vec<ReviewComment>, ForgeError> {
        match self {
            Self::Forgejo(c) => host::review_comments(c.api(), repo, number)
                .await
                .map_err(H),
            Self::Local(l) => l.review_comments(repo, number).await,
        }
    }

    async fn create_review(
        &self,
        repo: &str,
        number: u64,
        plan: &ReviewPlan,
        head_sha: &str,
    ) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::create_review(c.api(), repo, number, plan, head_sha)
                .await
                .map_err(ForgeError::Refused),
            Self::Local(l) => l.create_review(repo, number, plan, head_sha).await,
        }
    }
}

impl Tracker for RepoForge {
    async fn file_issue(&self, repo: &str, title: &str, body: &str) -> Result<String, ForgeError> {
        match self {
            Self::Forgejo(c) => host::create_issue(c.api(), repo, title, body)
                .await
                .map_err(ForgeError::Refused),
            // Anvil keeps its own issues; Local files none elsewhere.
            Self::Local(_) => Err(ForgeError::Refused(
                "A local repository has no issue tracker to file on.".into(),
            )),
        }
    }
}
