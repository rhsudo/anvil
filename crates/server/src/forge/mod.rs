//! The forge interface: what Anvil asks of a forge (PRs, checks, reviews, code), whichever one hosts the repository.
//! `forgejo/` is its first implementation.

pub mod actor;
pub mod job_logs;
pub mod local;
mod repo;
pub mod types;

use std::collections::HashMap;
use std::future::Future;

use anvil_core::pr::actions::Unsupported;
use anvil_core::pr::base_ci::{BaseCi, Merge};
use anvil_core::pr::review_threads::ReviewComment;
use anvil_core::pr::review_write::ReviewPlan;
use anvil_core::queue::signals::{Checks, ChecksState, HeadActors, Readiness, SignalReview};
use anvil_core::workbench::{ReviewMember, Role};

pub use actor::{
    Attempt, Configured, ForRepo, Forges, NoReruns, RerunRefused, forge_for, forgejo_signed_in,
    keeps_prs,
};
pub use repo::RepoForge;
pub(crate) use repo::push_lease;
pub use types::*;

/// Every PR operation Anvil makes on a forge. JSON documents (runs, jobs, statuses, timelines, the repository) cross
/// as the forge's JSON, which `anvil_core` parses.
pub trait Forge {
    // The queue's sync.
    /// The signed-in account's login.
    fn account(&self) -> impl Future<Output = Result<String, ForgeError>> + Send;
    /// The PRs that need the user: search hits by role, watched repositories' open PRs, and warnings.
    fn discover(
        &self,
        prefs: &Prefs,
        now: i64,
    ) -> impl Future<Output = Result<Discovered, ForgeError>> + Send;
    /// Reads each PR in full where the cache is out of date, and its signals where they are stale.
    fn refresh(
        &self,
        login: &str,
        found: Vec<Found>,
        watched: Vec<ReviewMember>,
        cache: &HashMap<String, Cached>,
        prefs: &Prefs,
        now: i64,
    ) -> impl Future<Output = Result<(Vec<Cached>, Vec<String>), ForgeError>> + Send;
    /// CI on the base branches recent merges went into. Reads that fail leave a branch out.
    fn base_ci(
        &self,
        login: &str,
        watched: &[String],
        previous: &[BaseCi],
        now: i64,
    ) -> impl Future<Output = Vec<BaseCi>> + Send;

    // PRs.
    fn list_open_prs(
        &self,
        repo: &str,
    ) -> impl Future<Output = Result<Vec<ReviewMember>, ForgeError>> + Send;
    fn pull(
        &self,
        repo: &str,
        number: u64,
        role: Role,
    ) -> impl Future<Output = Result<ReviewMember, ForgeError>> + Send;
    /// The PR and its merge base.
    fn pull_with_base(
        &self,
        repo: &str,
        number: u64,
        role: Role,
    ) -> impl Future<Output = Result<(ReviewMember, String), ForgeError>> + Send;
    /// The PR's title and description.
    fn pull_text(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<(String, String), ForgeError>> + Send;
    /// Opens a PR from `head` into `base`: its number and page.
    fn create_pull(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> impl Future<Output = Result<(i64, String), ForgeError>> + Send;
    /// One write: edit, merge, auto-merge or cancel it, update, comment, reviewers, labels, delete the branch.
    fn write(
        &self,
        repo: &str,
        number: u64,
        write: PrWrite,
    ) -> impl Future<Output = Result<(), ForgeError>> + Send;

    /// What the forge can't do on a PR: not offered, and refused in words.
    fn unsupported(&self) -> &'static [Unsupported];

    // Code.
    fn pull_diff(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<String, ForgeError>> + Send;
    fn pull_commits(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<Vec<serde_json::Value>, ForgeError>> + Send;
    fn commit_diff(
        &self,
        repo: &str,
        sha: &str,
    ) -> impl Future<Output = Result<String, ForgeError>> + Send;
    fn raw_file(
        &self,
        repo: &str,
        path: &str,
        sha: &str,
    ) -> impl Future<Output = Result<String, ForgeError>> + Send;
    fn branch_head(
        &self,
        repo: &str,
        branch: &str,
    ) -> impl Future<Output = Result<String, ForgeError>> + Send;
    fn branch_exists(
        &self,
        repo: &str,
        branch: &str,
    ) -> impl Future<Output = Result<bool, ForgeError>> + Send;
    fn default_branch(&self, repo: &str)
    -> impl Future<Output = Result<String, ForgeError>> + Send;
    /// Force-pushes `to` onto the forge's `branch` in the checkout at `cwd`, with a lease on `theirs`.
    fn push_branch(
        &self,
        cwd: &str,
        branch: &str,
        to: &str,
        theirs: &str,
    ) -> impl Future<Output = Result<(), ForgeError>> + Send;

    // Checks.
    fn action_runs(
        &self,
        repo: &str,
        head_sha: &str,
    ) -> impl Future<Output = Result<Vec<serde_json::Value>, ForgeError>> + Send;
    /// A branch's newest runs, at any commit.
    fn branch_runs(
        &self,
        repo: &str,
        branch: &str,
    ) -> impl Future<Output = Result<Vec<serde_json::Value>, ForgeError>> + Send;
    fn run_jobs(
        &self,
        repo: &str,
        run_ids: &[i64],
    ) -> impl Future<Output = Result<Vec<serde_json::Value>, ForgeError>> + Send;
    fn action_job(
        &self,
        repo: &str,
        job_id: i64,
    ) -> impl Future<Output = Result<serde_json::Value, ForgeError>> + Send;
    /// A job's log of one attempt (0: the latest), or one step's.
    fn job_log(
        &self,
        repo: &str,
        job_id: i64,
        attempt: u32,
        step: Option<u32>,
    ) -> impl Future<Output = Result<Vec<u8>, ForgeError>> + Send;
    fn rerun_job(
        &self,
        repo: &str,
        job_id: i64,
    ) -> impl Future<Output = Result<(), ForgeError>> + Send;
    fn commit_statuses(
        &self,
        repo: &str,
        sha: &str,
    ) -> impl Future<Output = Result<Vec<serde_json::Value>, ForgeError>> + Send;
    fn combined_status(
        &self,
        repo: &str,
        sha: &str,
    ) -> impl Future<Output = Result<Checks, ForgeError>> + Send;
    fn combined_status_json(
        &self,
        repo: &str,
        sha: &str,
    ) -> impl Future<Output = Result<serde_json::Value, ForgeError>> + Send;
    /// The head commit's author and committer accounts, and when it was committed.
    fn head_commit(
        &self,
        repo: &str,
        sha: &str,
    ) -> impl Future<Output = Result<(HeadActors, Option<String>), ForgeError>> + Send;
    /// The PR as a base-CI candidate when it has merged.
    fn merged(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<Option<Merge>, ForgeError>> + Send;

    // Reviews and pickers.
    fn summary_sources(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<SummarySources, ForgeError>> + Send;
    fn action_sources(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<ActionSources, ForgeError>> + Send;
    fn base_rules(
        &self,
        repo: &str,
        branch: &str,
    ) -> impl Future<Output = Result<BaseRules, ForgeError>> + Send;
    /// How many commits the base has that the head lacks; `None` when the forge cannot compare them.
    fn behind_by(&self, member: &ReviewMember) -> impl Future<Output = Option<u32>> + Send;
    /// The commit where `sha`, once a PR's head, left the branch `base`: their merge base. `None` when the forge no
    /// longer has the commit or can't say.
    fn fork_point(
        &self,
        repo: &str,
        base: &str,
        sha: &str,
    ) -> impl Future<Output = Result<Option<String>, ForgeError>> + Send;
    /// The merge readiness the forge's rules give the PR.
    fn readiness(
        &self,
        member: &ReviewMember,
        opinions: &[SignalReview],
        checks: ChecksState,
        rules: BaseRules,
        behind_by: Option<u32>,
    ) -> Readiness;
    fn candidates(&self, repo: &str)
    -> impl Future<Output = Result<Candidates, ForgeError>> + Send;
    fn review_comments(
        &self,
        repo: &str,
        number: u64,
    ) -> impl Future<Output = Result<Vec<ReviewComment>, ForgeError>> + Send;
    /// Posts a review: its url, when the forge gives one.
    fn create_review(
        &self,
        repo: &str,
        number: u64,
        plan: &ReviewPlan,
        head_sha: &str,
    ) -> impl Future<Output = Result<String, ForgeError>> + Send;
}

/// Who `token` signs in as on the Forgejo at `base`, and which version answered. Builds a client for this one probe
/// and keeps nothing: the client a sign-in uses afterwards is the `Forges` actor's.
pub async fn identify(
    base: &str,
    token: &Secret,
) -> Result<crate::forgejo::host::Identity, anvil_core::host_access::HostFailure> {
    let client = crate::forgejo::Client::new(base, token)?;
    crate::forgejo::host::whoami(client.api()).await
}
