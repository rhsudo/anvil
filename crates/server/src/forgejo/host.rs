//! The only module that talks to `forgejo_api`. An API bump touches this file alone.

use std::collections::{BTreeMap, HashSet};

use anvil_core::host_access::HostFailure;
use anvil_core::host_actors::is_automation;
use anvil_core::pr::actions::wip_title;
use anvil_core::queue::signals::{
    Activity, ActivityKind, ActivityRef, Checks, ChecksState, HeadActors, Readiness,
    RecentActivity, SignalReview,
};
use anvil_core::workbench::{PrState, ReviewMember, Role};
use forgejo_api::structs::{
    CombinedStatus, Comment, CommitStatusState, CreatePullReviewComment, CreatePullReviewOptions,
    IssueGetCommentsAndTimelineQuery, IssueGetCommentsQuery, IssueSearchIssuesQuery,
    IssueSearchIssuesQueryState, IssueSearchIssuesQueryType, ListActionRunsQuery, PullRequest,
    PullReview, PullReviewComment, RepoDownloadPullDiffOrPatchQuery, RepoGetActionJobLogsQuery,
    RepoGetPullRequestCommitsQuery, RepoGetRawFileQuery, RepoGetSingleCommitQuery,
    RepoListPullRequestsQuery, RepoListPullRequestsQueryState, RepoListStatusesQuery, StateType,
};
use forgejo_api::{ApiErrorKind, Auth, Forgejo, ForgejoError};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use url::Url;

pub use crate::forge::types::{
    ActionSources, BaseRules, Candidates, Found, PrWrite, SummarySources,
};
use crate::forge::types::{ForgeError, MergeMethod, PrEdit, UpdateStyle};
pub use crate::forge::types::{Secret, base_url};

pub fn client(base: &str, token: &Secret) -> Result<Forgejo, HostFailure> {
    // shortcut: forgejo-api joins absolute "/api/v1/…" paths, so an instance under a sub-path (https://h/forgejo) is not reachable; fix in host.rs if one appears.
    let url = Url::parse(base).map_err(|_| HostFailure::Network)?;
    Forgejo::with_user_agent(
        Auth::Token(&token.0),
        url,
        concat!("anvil/", env!("CARGO_PKG_VERSION")),
    )
    .map_err(classify)
}

/// A Forgejo client and the base URL it was built for. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    api: std::sync::Arc<Forgejo>,
    base: String,
}

impl Client {
    pub fn new(base: &str, token: &Secret) -> Result<Self, HostFailure> {
        Ok(Self {
            api: std::sync::Arc::new(client(base, token)?),
            base: base.to_owned(),
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn api(&self) -> &Forgejo {
        &self.api
    }
}

pub struct Identity {
    pub login: String,
    pub version: String,
}

/// Who the token belongs to, and which Forgejo answered.
pub async fn whoami(forgejo: &Forgejo) -> Result<Identity, HostFailure> {
    let user = forgejo.user_get_current().await.map_err(classify)?;
    let version = forgejo.get_version().await.map_err(classify)?;
    Ok(Identity {
        login: user.login.unwrap_or_default(),
        version: version.version.unwrap_or_default(),
    })
}

/// The signed-in account's login.
pub async fn login(forgejo: &Forgejo) -> Result<String, HostFailure> {
    let user = forgejo.user_get_current().await.map_err(classify)?;
    Ok(user.login.unwrap_or_default())
}

fn iso(t: Option<OffsetDateTime>) -> String {
    t.and_then(|t| t.format(&Rfc3339).ok()).unwrap_or_default()
}

fn split(repo: &str) -> (&str, &str) {
    repo.split_once('/').unwrap_or((repo, ""))
}

/// Open PRs the signed-in user is involved in with this role. Other roles return nothing.
pub async fn search_prs(forgejo: &Forgejo, role: Role) -> Result<Vec<Found>, HostFailure> {
    let mut query = IssueSearchIssuesQuery {
        r#type: Some(IssueSearchIssuesQueryType::Pulls),
        state: Some(IssueSearchIssuesQueryState::Open),
        ..Default::default()
    };
    match role {
        Role::Author => query.created = Some(true),
        Role::Assigned => query.assigned = Some(true),
        Role::ReviewRequested => query.review_requested = Some(true),
        Role::Watched => return Ok(vec![]),
    }
    let issues = forgejo
        .issue_search_issues(query)
        .all()
        .await
        .map_err(classify)?;
    Ok(issues
        .into_iter()
        .filter_map(|i| {
            Some(Found {
                repo: i.repository?.full_name?,
                number: i.number? as u64,
                role,
                updated_at: iso(i.updated_at),
            })
        })
        .collect())
}

/// A Forgejo PR as a queue member.
pub fn member(pr: PullRequest, role: Role) -> ReviewMember {
    let login = |u: Option<forgejo_api::structs::User>| u.and_then(|u| u.login).unwrap_or_default();
    type Branch = forgejo_api::structs::PRBranchInfo;
    let full = |b: &Option<Branch>| b.as_ref()?.repo.as_ref()?.full_name.clone();
    let field = |b: &Option<Branch>, f: fn(&Branch) -> Option<String>| {
        b.as_ref().and_then(f).unwrap_or_default()
    };
    let (base, head) = (&pr.base, &pr.head);
    let base_repo = full(base);
    let archived = base.as_ref().and_then(|b| b.repo.as_ref()?.archived);
    ReviewMember {
        url: pr.html_url.map(|u| u.to_string()).unwrap_or_default(),
        number: pr.number.unwrap_or_default() as u64,
        repo: base_repo.clone().unwrap_or_default(),
        head_repo: full(head),
        base_repo,
        role,
        title: pr.title.unwrap_or_default(),
        description: pr.body.unwrap_or_default(),
        author: login(pr.user),
        assignees: pr
            .assignees
            .map(|a| a.into_iter().filter_map(|u| u.login).collect()),
        base_branch: field(base, |b| b.r#ref.clone()),
        head_branch: field(head, |b| b.r#ref.clone()),
        base_sha: field(base, |b| b.sha.clone()),
        head_sha: field(head, |b| b.sha.clone()),
        merged: pr.merged.unwrap_or(false),
        state: match pr.state {
            Some(StateType::Closed) => PrState::Closed,
            _ => PrState::Open,
        },
        created_at: iso(pr.created_at),
        updated_at: iso(pr.updated_at),
        labels: pr
            .labels
            .unwrap_or_default()
            .into_iter()
            .filter_map(|l| l.name)
            .collect(),
        mergeable: pr.mergeable,
        is_draft: pr.draft.unwrap_or(false),
        requested_reviewers: pr
            .requested_reviewers
            .unwrap_or_default()
            .into_iter()
            .filter_map(|u| u.login)
            .collect(),
        requested_teams: pr
            .requested_reviewers_teams
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.name)
            .collect(),
        repo_archived: archived,
        comment_count: pr.comments.map(|c| c as u64),
        review_comment_count: pr.review_comments.map(|c| c as u64),
        changed_file_count: pr.changed_files.map(|c| c as u64),
        additions: pr.additions.map(|c| c as u64),
        deletions: pr.deletions.map(|c| c as u64),
    }
}

/// Every open PR of a watched repository, read in full.
pub async fn list_open_pulls(
    forgejo: &Forgejo,
    repo: &str,
) -> Result<Vec<ReviewMember>, HostFailure> {
    let (owner, name) = split(repo);
    let query = RepoListPullRequestsQuery {
        state: Some(RepoListPullRequestsQueryState::Open),
        ..Default::default()
    };
    let pulls = forgejo
        .repo_list_pull_requests(owner, name, query)
        .all()
        .await
        .map_err(classify)?;
    Ok(pulls
        .into_iter()
        .map(|p| member(p, Role::Watched))
        .collect())
}

pub async fn pull(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
    role: Role,
) -> Result<ReviewMember, HostFailure> {
    Ok(pull_with_base(forgejo, repo, number, role).await?.0)
}

/// The PR and its merge base: the commit its diff is taken from, which the old side of a file is read at. Falls back
/// to the base branch's head when Forgejo leaves it out.
pub async fn pull_with_base(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
    role: Role,
) -> Result<(ReviewMember, String), HostFailure> {
    let (owner, name) = split(repo);
    let mut pr = forgejo
        .repo_get_pull_request(owner, name, number as i64)
        .await
        .map_err(classify)?;
    let merge_base = pr.merge_base.take().filter(|b| !b.is_empty());
    let member = member(pr, role);
    let merge_base = merge_base.unwrap_or_else(|| member.base_sha.clone());
    Ok((member, merge_base))
}

/// The PR's title and description as Forgejo holds them.
pub async fn pull_text(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
) -> Result<(String, String), HostFailure> {
    let (owner, name) = split(repo);
    let pr = forgejo
        .repo_get_pull_request(owner, name, number as i64)
        .await
        .map_err(classify)?;
    Ok((pr.title.unwrap_or_default(), pr.body.unwrap_or_default()))
}

/// The PR's whole diff as git writes it (`GET /pulls/{n}.diff`): Forgejo's files list carries no patches.
pub async fn pull_diff(forgejo: &Forgejo, repo: &str, number: u64) -> Result<String, HostFailure> {
    let (owner, name) = split(repo);
    forgejo
        .repo_download_pull_diff_or_patch(
            owner,
            name,
            number as i64,
            "diff",
            RepoDownloadPullDiffOrPatchQuery { binary: None },
        )
        .await
        .map_err(classify)
}

/// A file's text at a commit. Bytes that are not UTF-8 are replaced, so such a file disagrees with its patch.
pub async fn raw_file(
    forgejo: &Forgejo,
    repo: &str,
    path: &str,
    sha: &str,
) -> Result<String, HostFailure> {
    let (owner, name) = split(repo);
    // forgejo-api sends `/` in the path as `%2F`; Forgejo 15 accepts it (checked against a live instance).
    let bytes = forgejo
        .repo_get_raw_file(
            owner,
            name,
            path,
            RepoGetRawFileQuery {
                r#ref: Some(sha.to_owned()),
            },
        )
        .await
        .map_err(classify)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Forgejo's review states in the donor's vocabulary. `None`: not a submitted review.
fn review_state(state: &str) -> Option<&'static str> {
    match state {
        "APPROVED" => Some("APPROVED"),
        "REQUEST_CHANGES" => Some("CHANGES_REQUESTED"),
        "COMMENT" => Some("COMMENTED"),
        _ => None,
    }
}

/// Reviews and conversation activity of one PR, mapped onto the donor's status fields.
#[derive(Clone, Debug, Default)]
pub struct ReviewSignals {
    pub latest_review: Option<SignalReview>,
    pub opinions: Vec<SignalReview>,
    pub mine: Option<SignalReview>,
    pub activity: Activity,
}

pub fn review_signals(
    pr_url: &str,
    reviews: Vec<PullReview>,
    comments: Vec<Comment>,
    login: &str,
) -> ReviewSignals {
    struct R {
        review: SignalReview,
        id: String,
        dismissed: bool,
        official: bool,
    }
    let mut submitted: Vec<R> = reviews
        .into_iter()
        .filter_map(|r| {
            let state = review_state(r.state.as_deref()?)?;
            let id = r.id.unwrap_or_default();
            Some(R {
                review: SignalReview {
                    url: r
                        .html_url
                        .map(|u| u.to_string())
                        .unwrap_or_else(|| format!("{pr_url}#issuecomment-{id}")),
                    author: r.user.and_then(|u| u.login).unwrap_or_default(),
                    state: state.into(),
                    submitted_at: iso(r.submitted_at),
                    head_sha: r.commit_id.filter(|c| !c.is_empty()),
                },
                id: id.to_string(),
                dismissed: r.dismissed.unwrap_or(false),
                official: r.official.unwrap_or(true),
            })
        })
        .collect();
    submitted.sort_by(|a, b| a.review.submitted_at.cmp(&b.review.submitted_at));
    let visible = || submitted.iter().filter(|r| !r.dismissed);
    let latest_review = visible().next_back().map(|r| r.review.clone());
    let mine = visible()
        .rfind(|r| r.review.author.eq_ignore_ascii_case(login))
        .map(|r| r.review.clone());
    // Each official reviewer's latest approval or request for changes; a dismissal removes it.
    let mut opinions: Vec<&R> = vec![];
    for r in submitted
        .iter()
        .filter(|r| r.official && r.review.state != "COMMENTED")
    {
        opinions.retain(|o| !o.review.author.eq_ignore_ascii_case(&r.review.author));
        opinions.push(r);
    }
    let opinions: Vec<SignalReview> = opinions
        .into_iter()
        .filter(|r| !r.dismissed)
        .map(|r| r.review.clone())
        .collect();

    let mut recent: Vec<RecentActivity> = comments
        .iter()
        .map(|c| {
            let author = c
                .user
                .as_ref()
                .and_then(|u| u.login.clone())
                .unwrap_or_default();
            RecentActivity {
                kind: ActivityKind::Comment,
                id: c.id.unwrap_or_default().to_string(),
                at: iso(c.created_at),
                automated: is_automation(Some(&author)),
                author,
                minimized: None,
                state: None,
            }
        })
        .chain(visible().map(|r| RecentActivity {
            kind: ActivityKind::Review,
            id: r.id.clone(),
            at: r.review.submitted_at.clone(),
            author: r.review.author.clone(),
            automated: is_automation(Some(&r.review.author)),
            minimized: None,
            state: Some(r.review.state.clone()),
        }))
        .collect();
    recent.sort_by(|a, b| a.at.cmp(&b.at));
    let last = |kind: ActivityKind| {
        recent
            .iter()
            .rev()
            .find(|a| a.kind == kind)
            .map(|a| ActivityRef {
                id: a.id.clone(),
                at: a.at.clone(),
                author: a.author.clone(),
                state: a.state.clone(),
            })
    };
    let activity = Activity {
        comment: last(ActivityKind::Comment),
        review: last(ActivityKind::Review),
        recent: Some(recent[recent.len().saturating_sub(10)..].to_vec()),
        head: None,
    };
    ReviewSignals {
        latest_review,
        opinions,
        mine,
        activity,
    }
}

/// Reviews and conversation comments of one PR.
pub async fn reviews(
    forgejo: &Forgejo,
    member: &ReviewMember,
    login: &str,
) -> Result<ReviewSignals, HostFailure> {
    let (owner, name) = split(&member.repo);
    let index = member.number as i64;
    let (reviews, comments) = futures::try_join!(
        forgejo.repo_list_pull_reviews(owner, name, index).all(),
        forgejo
            .issue_get_comments(owner, name, index, IssueGetCommentsQuery::default())
            .all(),
    )
    .map_err(classify)?;
    Ok(review_signals(&member.url, reviews, comments, login))
}

/// What the Summary tab reads, as Forgejo's JSON: the PR's timeline, its reviews (the timeline names a review only
/// by id) and its commits (a push names commits only by sha).
pub async fn summary_sources(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
) -> Result<SummarySources, HostFailure> {
    let (owner, name) = split(repo);
    let index = number as i64;
    let (timeline, reviews, commits) = futures::try_join!(
        async {
            forgejo
                .issue_get_comments_and_timeline(
                    owner,
                    name,
                    index,
                    IssueGetCommentsAndTimelineQuery::default(),
                )
                .all()
                .await
                .map_err(classify)
        },
        async {
            forgejo
                .repo_list_pull_reviews(owner, name, index)
                .all()
                .await
                .map_err(classify)
        },
        pull_commits(forgejo, repo, number),
    )?;
    Ok(SummarySources {
        timeline: json_list(timeline),
        reviews: json_list(reviews),
        commits,
    })
}

/// The PR's commits as Forgejo's JSON, oldest first; without signatures or file lists, which the list needs neither.
pub async fn pull_commits(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
) -> Result<Vec<serde_json::Value>, HostFailure> {
    let (owner, name) = split(repo);
    let query = RepoGetPullRequestCommitsQuery {
        verification: Some(false),
        files: Some(false),
    };
    forgejo
        .repo_get_pull_request_commits(owner, name, number as i64, query)
        .all()
        .await
        .map(json_list)
        .map_err(classify)
}

/// One commit's diff against its first parent, as git writes it (`GET /git/commits/{sha}.diff`).
pub async fn commit_diff(forgejo: &Forgejo, repo: &str, sha: &str) -> Result<String, HostFailure> {
    let (owner, name) = split(repo);
    forgejo
        .repo_download_commit_diff_or_patch(owner, name, sha, "diff")
        .await
        .map_err(classify)
}

/// The Actions runs of one commit, as Forgejo's JSON.
// shortcut: one page (Forgejo's default size); a commit with more runs than that loses the oldest. Page if it shows.
pub async fn action_runs(
    forgejo: &Forgejo,
    repo: &str,
    head_sha: &str,
) -> Result<Vec<serde_json::Value>, HostFailure> {
    let (owner, name) = split(repo);
    let query = ListActionRunsQuery {
        head_sha: Some(head_sha.to_string()),
        ..Default::default()
    };
    let runs = forgejo
        .list_action_runs(owner, name, query)
        .await
        .map_err(classify)?;
    Ok(json_list(runs.workflow_runs.unwrap_or_default()))
}

/// A branch's newest Actions runs, at any commit, as Forgejo's JSON.
// shortcut: the newest 50; a scheduled run that ends after 50 newer runs of the branch is missed. Page if it shows.
pub async fn branch_runs(
    forgejo: &Forgejo,
    repo: &str,
    branch: &str,
) -> Result<Vec<serde_json::Value>, HostFailure> {
    let (owner, name) = split(repo);
    let query = ListActionRunsQuery {
        r#ref: Some(format!("refs/heads/{branch}")),
        ..Default::default()
    };
    let runs = forgejo
        .list_action_runs(owner, name, query)
        .page_size(50)
        .await
        .map_err(classify)?;
    Ok(json_list(runs.workflow_runs.unwrap_or_default()))
}

/// How many Forgejo requests a fan-out (queue sync, checks, merges) has in flight at once.
pub const CONCURRENCY: usize = 6;

/// The jobs of these runs, each read on its own (Forgejo lists jobs without their steps); each carries its `run_id`.
pub async fn run_jobs(
    forgejo: &Forgejo,
    repo: &str,
    run_ids: &[i64],
) -> Result<Vec<serde_json::Value>, HostFailure> {
    use futures::{StreamExt, TryStreamExt};
    let (owner, name) = split(repo);
    let lists: Vec<Vec<_>> = futures::stream::iter(
        run_ids
            .iter()
            .map(|&run| async move {
                forgejo
                    .list_action_run_jobs(owner, name, run)
                    .await
                    .map_err(classify)
            })
            .collect::<Vec<_>>(),
    )
    .buffered(CONCURRENCY)
    .try_collect()
    .await?;
    let jobs: Vec<_> = futures::stream::iter(
        lists
            .into_iter()
            .flatten()
            .filter_map(|j| j.id)
            .map(|id| async move {
                forgejo
                    .repo_get_action_job(owner, name, id)
                    .await
                    .map_err(classify)
            })
            .collect::<Vec<_>>(),
    )
    .buffered(CONCURRENCY)
    .try_collect()
    .await?;
    Ok(json_list(jobs))
}

/// One job, with its steps.
pub async fn action_job(
    forgejo: &Forgejo,
    repo: &str,
    job_id: i64,
) -> Result<serde_json::Value, HostFailure> {
    let (owner, name) = split(repo);
    let job = forgejo
        .repo_get_action_job(owner, name, job_id)
        .await
        .map_err(classify)?;
    Ok(serde_json::to_value(job).unwrap_or_default())
}

/// A job's plaintext log, of one attempt (0: the latest).
/// A job's log, or one step's (`step`): Forgejo's step logs are consecutive slices of the whole log.
pub async fn job_log(
    forgejo: &Forgejo,
    repo: &str,
    job_id: i64,
    attempt: u32,
    step: Option<u32>,
) -> Result<Vec<u8>, HostFailure> {
    let (owner, name) = split(repo);
    let query = RepoGetActionJobLogsQuery {
        attempt: (attempt > 0).then_some(attempt as i64),
        step,
        format: None,
        q: None,
        qi: None,
    };
    forgejo
        .repo_get_action_job_logs(owner, name, job_id, query)
        .await
        .map(|b| b.to_vec())
        .map_err(classify)
}

/// Every status of a commit, as Forgejo's JSON (newest first; a context's earlier states included).
pub async fn commit_statuses(
    forgejo: &Forgejo,
    repo: &str,
    sha: &str,
) -> Result<Vec<serde_json::Value>, HostFailure> {
    let (owner, name) = split(repo);
    forgejo
        .repo_list_statuses(owner, name, sha, RepoListStatusesQuery::default())
        .all()
        .await
        .map(json_list)
        .map_err(classify)
}

/// A merged PR as a base-CI candidate; None unless merged.
pub fn merge_of(pr: PullRequest) -> Option<anvil_core::pr::base_ci::Merge> {
    let merged_at = pr.merged_at?.unix_timestamp() * 1000;
    let merged_by = pr
        .merged_by
        .as_ref()
        .and_then(|u| u.login.clone())
        .unwrap_or_default();
    let merge_sha = pr.merge_commit_sha.clone().unwrap_or_default();
    let default_branch = pr
        .base
        .as_ref()
        .and_then(|b| b.repo.as_ref())
        .and_then(|r| r.default_branch.clone())
        .unwrap_or_default();
    let member = member(pr, Role::Author);
    member.merged.then_some(anvil_core::pr::base_ci::Merge {
        member,
        merged_at,
        merged_by,
        merge_sha,
        default_branch,
    })
}

/// The PR as a base-CI candidate when it has merged; `None` when it has not.
pub async fn pull_merge(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
) -> Result<Option<anvil_core::pr::base_ci::Merge>, HostFailure> {
    let (owner, name) = split(repo);
    let pr = forgejo
        .repo_get_pull_request(owner, name, number as i64)
        .await
        .map_err(classify)?;
    Ok(merge_of(pr))
}

/// The latest closed PRs of a repository (one page, most recently updated first), merged ones only.
pub async fn recent_merges(
    forgejo: &Forgejo,
    repo: &str,
) -> Result<Vec<anvil_core::pr::base_ci::Merge>, HostFailure> {
    let (owner, name) = split(repo);
    let query = RepoListPullRequestsQuery {
        state: Some(RepoListPullRequestsQueryState::Closed),
        sort: Some(forgejo_api::structs::RepoListPullRequestsQuerySort::Recentupdate),
        ..Default::default()
    };
    let (_, pulls) = forgejo
        .repo_list_pull_requests(owner, name, query)
        .await
        .map_err(classify)?;
    Ok(pulls.into_iter().filter_map(merge_of).collect())
}

/// PRs the user created or reviewed that merged since `since`, read in full (the search has no merger).
pub async fn searched_merges(
    forgejo: &Forgejo,
    since: OffsetDateTime,
) -> Result<Vec<anvil_core::pr::base_ci::Merge>, HostFailure> {
    let search = |created: bool| {
        let query = IssueSearchIssuesQuery {
            r#type: Some(IssueSearchIssuesQueryType::Pulls),
            state: Some(IssueSearchIssuesQueryState::Closed),
            since: Some(since),
            created: created.then_some(true),
            reviewed: (!created).then_some(true),
            ..Default::default()
        };
        async move {
            forgejo
                .issue_search_issues(query)
                .all()
                .await
                .map_err(classify)
        }
    };
    let (created, reviewed) = futures::try_join!(search(true), search(false))?;
    let mut hits: Vec<(String, i64)> = created
        .into_iter()
        .chain(reviewed)
        .filter(|i| i.pull_request.as_ref().and_then(|p| p.merged) == Some(true))
        .filter_map(|i| Some((i.repository?.full_name?, i.number?)))
        .collect();
    hits.sort();
    hits.dedup();
    use futures::{StreamExt, TryStreamExt};
    let pulls: Vec<PullRequest> = futures::stream::iter(
        hits.iter()
            .map(|(repo, n)| async move {
                let (owner, name) = split(repo);
                forgejo
                    .repo_get_pull_request(owner, name, *n)
                    .await
                    .map_err(classify)
            })
            .collect::<Vec<_>>(),
    )
    .buffered(CONCURRENCY)
    .try_collect()
    .await?;
    Ok(pulls.into_iter().filter_map(merge_of).collect())
}

/// Runs an Actions job (and the jobs that depend on it) again. NotFound: this Forgejo has no rerun, or not the job.
pub async fn rerun_job(forgejo: &Forgejo, repo: &str, job_id: i64) -> Result<(), HostFailure> {
    let (owner, name) = split(repo);
    forgejo
        .repo_rerun_action_job(owner, name, job_id)
        .await
        .map_err(classify)
}

/// How long the list of API calls may take: the checks wait for it.
const LIST_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether the Forgejo at `base` can run a job again: the list of API calls it serves names it. A list that can't be
/// read (turned off, behind a sign-in, late) says yes, and `rerun_job` finds out. It is public: read without the token.
pub async fn serves_rerun(base: &str) -> bool {
    let read = async {
        reqwest::Client::new()
            .get(format!("{base}/swagger.v1.json"))
            .timeout(LIST_WAIT)
            .send()
            .await?
            .error_for_status()?
            .json::<serde_json::Value>()
            .await
    };
    let Ok(list) = read.await else { return true };
    list["paths"].as_object().is_none_or(|paths| {
        paths
            .keys()
            .any(|p| p.contains("/actions/jobs/") && p.ends_with("/rerun"))
    })
}

/// A repository's default branch.
pub async fn default_branch(forgejo: &Forgejo, repo: &str) -> Result<String, HostFailure> {
    let (owner, name) = split(repo);
    let r = forgejo.repo_get(owner, name).await.map_err(classify)?;
    Ok(r.default_branch.unwrap_or_else(|| "main".into()))
}

/// A branch's head commit.
pub async fn branch_head(
    forgejo: &Forgejo,
    repo: &str,
    branch: &str,
) -> Result<String, HostFailure> {
    let (owner, name) = split(repo);
    let b = forgejo
        .repo_get_branch(owner, name, branch)
        .await
        .map_err(classify)?;
    Ok(b.commit.and_then(|c| c.id).unwrap_or_default())
}

/// A commit's combined status. With no statuses (a repository without CI) Forgejo sends `state` blank, which
/// `CombinedStatus` can't read: blank is none.
async fn read_combined_status(
    forgejo: &Forgejo,
    repo: &str,
    sha: &str,
) -> Result<CombinedStatus, HostFailure> {
    let (owner, name) = split(repo);
    let mut body = forgejo
        .repo_get_combined_status_by_ref(owner, name, sha)
        .response_type::<BTreeMap<String, serde_json::Value>>()
        .await
        .map_err(classify)?;
    body.retain(|key, value| key != "state" || value != "");
    serde_json::from_value(body.into_iter().collect()).map_err(|_| HostFailure::Other(0))
}

/// A commit's combined status as Forgejo's JSON (`state`, and the latest status per context).
pub async fn combined_status_json(
    forgejo: &Forgejo,
    repo: &str,
    sha: &str,
) -> Result<serde_json::Value, HostFailure> {
    let status = read_combined_status(forgejo, repo, sha).await?;
    Ok(serde_json::to_value(status).unwrap_or_default())
}

fn json_list<T: serde::Serialize>(v: Vec<T>) -> Vec<serde_json::Value> {
    v.into_iter()
        .filter_map(|x| serde_json::to_value(x).ok())
        .collect()
}

/// Check counts from a commit's combined status. No statuses: neutral, never passing.
pub fn checks(status: CombinedStatus) -> Checks {
    let (mut passed, mut failed, mut running, mut skipped) = (0, 0, 0, 0);
    let statuses = status.statuses.unwrap_or_default();
    for s in &statuses {
        match s.status {
            Some(CommitStatusState::Success | CommitStatusState::Warning) => passed += 1,
            Some(CommitStatusState::Failure | CommitStatusState::Error) => failed += 1,
            Some(CommitStatusState::Pending) | None => running += 1,
            Some(CommitStatusState::Skipped) => skipped += 1,
        }
    }
    Checks {
        state: if failed > 0 {
            ChecksState::Failure
        } else if running > 0 {
            ChecksState::Pending
        } else if statuses.is_empty() {
            ChecksState::Neutral
        } else {
            ChecksState::Success
        },
        passed,
        failed: Some(failed),
        running: Some(running),
        skipped: Some(skipped),
        awaiting_approval: None,
        total: statuses.len() as u32,
    }
}

pub async fn combined_status(
    forgejo: &Forgejo,
    repo: &str,
    sha: &str,
) -> Result<Checks, HostFailure> {
    Ok(checks(read_combined_status(forgejo, repo, sha).await?))
}

/// The head commit's author and committer accounts, and when it was committed.
pub async fn head_commit(
    forgejo: &Forgejo,
    repo: &str,
    sha: &str,
) -> Result<(HeadActors, Option<String>), HostFailure> {
    let (owner, name) = split(repo);
    let query = RepoGetSingleCommitQuery {
        stat: Some(false),
        verification: Some(false),
        files: Some(false),
    };
    let commit = forgejo
        .repo_get_single_commit(owner, name, sha, query)
        .await
        .map_err(classify)?;
    let committed = commit
        .commit
        .as_ref()
        .and_then(|c| c.committer.as_ref())
        .and_then(|c| c.date);
    Ok((
        HeadActors {
            author: commit.author.and_then(|u| u.login),
            committer: commit.committer.and_then(|u| u.login),
        },
        committed.map(|d| iso(Some(d))),
    ))
}

/// The base branch's merge rules. A branch Forgejo no longer has asks for nothing.
pub async fn base_rules(
    forgejo: &Forgejo,
    repo: &str,
    branch: &str,
) -> Result<BaseRules, HostFailure> {
    let (owner, name) = split(repo);
    let b = match forgejo.repo_get_branch(owner, name, branch).await {
        Ok(b) => b,
        Err(e) => {
            return match classify(e) {
                HostFailure::NotFound => Ok(BaseRules::default()),
                other => Err(other),
            };
        }
    };
    // The protection rule itself; Forgejo shows it to repository admins only, so to others it asks nothing more.
    let rule = b.effective_branch_protection_name.filter(|n| !n.is_empty());
    let protection = match rule {
        Some(rule) if b.protected == Some(true) => forgejo
            .repo_get_branch_protection(owner, name, &rule)
            .await
            .ok(),
        _ => None,
    };
    let required_approvals = b.required_approvals.unwrap_or(0).max(0) as u32;
    Ok(BaseRules {
        required_approvals,
        can_merge: b.user_can_merge.unwrap_or(true),
        must_be_current: protection
            .as_ref()
            .and_then(|p| p.block_on_outdated_branch)
            .unwrap_or(false),
        requires_checks: b.protected == Some(true) && b.enable_status_check == Some(true),
        // What Anvil doesn't read of a PR (its protected files, its official requests, stale approvals) it can't say
        // is met.
        admin_may_skip: protection.is_some_and(|p| {
            p.apply_to_admins == Some(false)
                && p.block_on_official_review_requests != Some(true)
                && p.protected_file_patterns
                    .is_none_or(|f| f.trim().is_empty())
                && (required_approvals == 0 || p.ignore_stale_approvals != Some(true))
        }),
    })
}

/// How many commits the base branch has that the PR's head lacks; `None` when Forgejo cannot compare them.
pub async fn behind_by(forgejo: &Forgejo, member: &ReviewMember) -> Option<u32> {
    let (owner, name) = split(&member.repo);
    let basehead = format!("{}...{}", member.head_sha, member.base_branch);
    let query = forgejo_api::structs::RepoCompareDiffQuery {
        verification: Some(false),
        files: Some(false),
    };
    let compare = forgejo
        .repo_compare_diff(owner, name, &basehead, query)
        .await
        .ok()?;
    compare.total_commits.map(|n| n.max(0) as u32)
}

/// More places than this where commits meet the base are not told apart.
const FORK_CANDIDATES: usize = 8;

/// The merge base of the branch `base` and `sha`, a commit that was a PR's head. Forgejo names one only for a PR's head
/// now, so it is worked out: the parents of the commits `sha` has over `base` that are not among them are all on `base`,
/// and the one that holds every other is the merge base. `None` when that can't be told.
pub async fn fork_point(
    forgejo: &Forgejo,
    repo: &str,
    base: &str,
    sha: &str,
) -> Result<Option<String>, HostFailure> {
    let (owner, name) = split(repo);
    // The commits `to` has over `from`; none when Forgejo lacks a side.
    let over = async |from: &str, to: &str| {
        let query = forgejo_api::structs::RepoCompareDiffQuery {
            verification: Some(false),
            files: Some(false),
        };
        match forgejo
            .repo_compare_diff(owner, name, &format!("{from}...{to}"), query)
            .await
            .map_err(classify)
        {
            Ok(c) => Ok(Some(c)),
            Err(HostFailure::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    };
    let Some(compare) = over(base, sha).await? else {
        return Ok(None);
    };
    let commits = compare.commits.unwrap_or_default();
    // A list cut short would name a commit of the PR's own as its fork point.
    if compare.total_commits != Some(commits.len() as i64) {
        return Ok(None);
    }
    let own: HashSet<&str> = commits.iter().filter_map(|c| c.sha.as_deref()).collect();
    let mut outside: Vec<&str> = Vec::new();
    for parent in commits.iter().flat_map(|c| c.parents.iter().flatten()) {
        if let Some(p) = parent.sha.as_deref()
            && !own.contains(p)
            && !outside.contains(&p)
        {
            outside.push(p);
        }
    }
    if outside.len() > FORK_CANDIDATES {
        return Ok(None);
    }
    let mut outside = outside.into_iter();
    let Some(mut fork) = outside.next() else {
        return Ok(None);
    };
    let holds = async |from: &str, to: &str| {
        let ahead = over(from, to).await?.and_then(|c| c.total_commits);
        Ok::<_, HostFailure>(ahead == Some(0))
    };
    for other in outside {
        if holds(fork, other).await? {
            continue;
        }
        if !holds(other, fork).await? {
            return Ok(None);
        }
        fork = other;
    }
    Ok(Some(fork.to_owned()))
}

/// The donor's readiness fields from what Forgejo reports: `mergeable`, the combined status, the official approvals
/// the base branch's rules and how far behind it the PR is. No merge queue (docs/decisions.md). A mergeable PR is BEHIND
/// when the rules require an up-to-date branch and it is not, CLEAN once its checks pass and the branch rules are met,
/// BLOCKED while checks the rules ask for run, approvals are missing or the user may not merge, and UNSTABLE when checks
/// fail, or run with no rule asking for them.
pub fn readiness(
    member: &ReviewMember,
    opinions: &[SignalReview],
    checks: ChecksState,
    rules: BaseRules,
    behind_by: Option<u32>,
) -> Readiness {
    let has = |state: &str| opinions.iter().filter(|o| o.state == state).count();
    // shortcut: counts every official approval, also on older commits; read `dismiss_stale_approvals` from the
    // branch protection if stale approvals turn out to count wrongly.
    let required = rules.required_approvals as usize;
    let review_decision = if has("CHANGES_REQUESTED") > 0 {
        Some("CHANGES_REQUESTED")
    } else if required == 0 {
        None
    } else if has("APPROVED") >= required {
        Some("APPROVED")
    } else {
        Some("REVIEW_REQUIRED")
    }
    .map(String::from);
    let review_blocks = review_decision.as_deref() == Some("REVIEW_REQUIRED");
    let (mergeable, merge_state) = match member.mergeable {
        Some(true) => (
            "MERGEABLE",
            match checks {
                // Updating reruns the checks, so it comes first.
                _ if rules.must_be_current && behind_by.is_some_and(|b| b > 0) => "BEHIND",
                // The base must be current, but the compare failed: not known to be mergeable.
                _ if rules.must_be_current && behind_by.is_none() => "UNKNOWN",
                ChecksState::Pending if rules.requires_checks => "BLOCKED",
                ChecksState::Failure => "UNSTABLE",
                _ if review_blocks || !rules.can_merge => "BLOCKED",
                // Forgejo merges past checks no rule asks for.
                ChecksState::Pending => "UNSTABLE",
                _ => "CLEAN",
            },
        ),
        // Forgejo never reports a draft (a WIP title) as mergeable, so for a draft `false` says nothing.
        Some(false) if member.is_draft => ("UNKNOWN", "UNKNOWN"),
        // shortcut: also what Forgejo answers while it checks for conflicts; the next sync reads it again.
        Some(false) => ("CONFLICTING", "DIRTY"),
        None => ("UNKNOWN", "UNKNOWN"),
    };
    Readiness {
        state: if member.merged {
            "MERGED"
        } else if member.state == PrState::Closed {
            "CLOSED"
        } else {
            "OPEN"
        }
        .into(),
        is_draft: member.is_draft,
        mergeable: mergeable.into(),
        merge_state: merge_state.into(),
        review_decision,
        base_branch: member.base_branch.clone(),
        base_sha: member.base_sha.clone(),
        behind_by,
        merge_queue: false,
        queue_state: None,
        held: None,
    }
}

/// The PR's submitted code comments, from every review that has any. Pending reviews (started in Forgejo's web page,
/// not submitted) are not anyone's comments yet.
pub async fn review_comments(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
) -> Result<Vec<anvil_core::pr::review_threads::ReviewComment>, HostFailure> {
    let (owner, name) = split(repo);
    let index = number as i64;
    let reviews = forgejo
        .repo_list_pull_reviews(owner, name, index)
        .all()
        .await
        .map_err(classify)?;
    let ids: Vec<i64> = reviews
        .iter()
        .filter(|r| r.comments_count.unwrap_or(0) > 0 && r.state.as_deref() != Some("PENDING"))
        .filter_map(|r| r.id)
        .collect();
    let lists = futures::future::try_join_all(ids.iter().map(|&id| async move {
        forgejo
            .repo_get_pull_review_comments(owner, name, index, id)
            .await
            .map(|list| (id, list))
    }))
    .await
    .map_err(classify)?;
    Ok(lists
        .into_iter()
        .flat_map(|(id, list)| list.into_iter().filter_map(move |c| review_comment(id, c)))
        .collect())
}

/// Forgejo reports a comment's line as `position` on the new side, or `original_position` on the old side.
fn review_comment(
    review: i64,
    c: PullReviewComment,
) -> Option<anvil_core::pr::review_threads::ReviewComment> {
    use anvil_core::diff::gaps::Side;
    let (side, line) = match (c.position.unwrap_or(0), c.original_position.unwrap_or(0)) {
        (0, 0) => return None,
        (0, old) => (Side::Before, old),
        (new, _) => (Side::After, new),
    };
    Some(anvil_core::pr::review_threads::ReviewComment {
        id: c.id?,
        review_id: c.pull_request_review_id.unwrap_or(review),
        author: c.user.and_then(|u| u.login).unwrap_or_default(),
        body: c.body.unwrap_or_default(),
        created_at: iso(c.created_at),
        path: c.path?,
        side,
        line: u32::try_from(line).ok()?,
        diff_hunk: c.diff_hunk.unwrap_or_default(),
        resolver: c.resolver.and_then(|u| u.login).filter(|l| !l.is_empty()),
    })
}

/// Posts a review. Its url, when Forgejo gives one. A refusal carries Forgejo's own words.
pub async fn create_review(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
    plan: &anvil_core::pr::review_write::ReviewPlan,
    head_sha: &str,
) -> Result<String, String> {
    let (owner, name) = split(repo);
    let options = CreatePullReviewOptions {
        body: Some(plan.body.clone()),
        event: Some(plan.event.forgejo().into()),
        commit_id: Some(head_sha.into()),
        comments: Some(
            plan.comments
                .iter()
                .map(|c| CreatePullReviewComment {
                    body: Some(c.body.clone()),
                    path: Some(c.path.clone()),
                    new_position: Some(c.new_position.into()),
                    old_position: Some(c.old_position.into()),
                    extra_lines_count: None,
                })
                .collect(),
        ),
    };
    match forgejo
        .repo_create_pull_review(owner, name, number as i64, options)
        .await
    {
        Ok(r) => Ok(r.html_url.map(|u| u.to_string()).unwrap_or_default()),
        Err(ForgejoError::ApiError(api))
            if !matches!(api.error_kind(), ApiErrorKind::Unauthorized)
                && api.message().is_some_and(|m| !m.is_empty()) =>
        {
            Err(format!(
                "Forgejo refused it: {}",
                api.message().unwrap_or_default()
            ))
        }
        Err(e) => Err(anvil_core::host_access::access_message(
            &classify(e),
            Some(repo),
        )),
    }
}

/// A write's failure for the user: Forgejo's own words when it gave a reason, else the access message.
fn refused(e: ForgejoError, repo: &str) -> String {
    match e {
        ForgejoError::ApiError(api)
            if !matches!(api.error_kind(), ApiErrorKind::Unauthorized)
                && api.message().is_some_and(|m| !m.is_empty()) =>
        {
            format!("Forgejo refused it: {}", api.message().unwrap_or_default())
        }
        // Merge's 405 comes without its reason (the client drops the body).
        ForgejoError::ApiError(api)
            if matches!(api.error_kind(), ApiErrorKind::Other(s) if s.as_u16() == 405) =>
        {
            "Forgejo would not merge it now: an approval, a check or a branch rule is not met. Its PR page says which."
                .into()
        }
        e => anvil_core::host_access::access_message(&classify(e), Some(repo)),
    }
}

pub async fn action_sources(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
) -> Result<ActionSources, HostFailure> {
    let (owner, name) = split(repo);
    let index = number as i64;
    let (pull, repository, reviews, timeline) = futures::try_join!(
        async {
            forgejo
                .repo_get_pull_request(owner, name, index)
                .await
                .map_err(classify)
        },
        async { forgejo.repo_get(owner, name).await.map_err(classify) },
        async {
            forgejo
                .repo_list_pull_reviews(owner, name, index)
                .all()
                .await
                .map_err(classify)
        },
        async {
            forgejo
                .issue_get_comments_and_timeline(
                    owner,
                    name,
                    index,
                    IssueGetCommentsAndTimelineQuery::default(),
                )
                .all()
                .await
                .map_err(classify)
        },
    )?;
    Ok(ActionSources {
        pull: serde_json::to_value(pull).unwrap_or_default(),
        repo: serde_json::to_value(repository).unwrap_or_default(),
        reviews: json_list(reviews),
        timeline: json_list(timeline),
        held: None,
        skips: None,
        failed_pushes: vec![],
    })
}

/// Whether a branch is there; a 404 means no.
pub async fn branch_exists(
    forgejo: &Forgejo,
    repo: &str,
    branch: &str,
) -> Result<bool, HostFailure> {
    let (owner, name) = split(repo);
    match forgejo
        .repo_get_branch(owner, name, branch)
        .await
        .map_err(classify)
    {
        Ok(_) => Ok(true),
        Err(HostFailure::NotFound) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Opens a PR from `head` into `base` (group sessions' Close): its number and page.
pub async fn create_pull(
    forgejo: &Forgejo,
    repo: &str,
    head: &str,
    base: &str,
    title: &str,
    body: &str,
) -> Result<(i64, String), String> {
    let (owner, name) = split(repo);
    let option = forgejo_api::structs::CreatePullRequestOption {
        assignee: None,
        assignees: None,
        base: Some(base.to_owned()),
        body: Some(body.to_owned()),
        due_date: None,
        head: Some(head.to_owned()),
        labels: None,
        milestone: None,
        title: Some(title.to_owned()),
    };
    let pr = forgejo
        .repo_create_pull_request(owner, name, option)
        .await
        .map_err(|e| refused(e, repo))?;
    Ok((
        pr.number.unwrap_or_default(),
        pr.html_url.map(|u| u.to_string()).unwrap_or_default(),
    ))
}

pub async fn write_pull(
    forgejo: &Forgejo,
    repo: &str,
    number: u64,
    write: PrWrite,
) -> Result<(), ForgeError> {
    use forgejo_api::structs::*;
    let (owner, name) = split(repo);
    let index = number as i64;
    let some = |s: String| Some(s).filter(|s| !s.is_empty());
    let reviewers = |logins: Vec<String>| PullReviewRequestOptions {
        reviewers: Some(logins),
        team_reviewers: None,
    };
    let result = match write {
        PrWrite::Merge {
            method,
            title,
            message,
            head_sha,
            delete_branch,
            when_checks_succeed,
            skip_checks,
        } => {
            let body = MergePullRequestOption {
                r#do: merge_do(method),
                merge_commit_id: None,
                merge_message_field: some(message),
                merge_title_field: some(title),
                delete_branch_after_merge: Some(delete_branch),
                force_merge: skip_checks.is_some().then_some(true),
                head_commit_id: Some(head_sha),
                merge_when_checks_succeed: Some(when_checks_succeed),
            };
            // Forgejo answers 201 when it schedules the merge for later; `forgejo-api` only takes merge's 200.
            match forgejo
                .repo_merge_pull_request(owner, name, index, body)
                .await
            {
                Err(ForgejoError::UnexpectedStatusCode(s))
                    if when_checks_succeed && s.as_u16() == 201 =>
                {
                    Ok(())
                }
                Err(ForgejoError::ApiError(api))
                    if skip_checks.is_some()
                        && matches!(api.error_kind(), ApiErrorKind::Other(s) if s.as_u16() == 405) =>
                {
                    return Err(ForgeError::Refused(
                        "Forgejo refused to merge past the checks, and nothing was merged: you aren't an administrator of this repository, its branch rule applies to administrators too, or something else holds the merge. Its PR page says which."
                            .into(),
                    ));
                }
                other => other,
            }
        }
        PrWrite::CancelAutoMerge => {
            forgejo
                .repo_cancel_scheduled_auto_merge(owner, name, index)
                .await
        }
        PrWrite::Update(style) => {
            let style = Some(match style {
                UpdateStyle::Rebase => RepoUpdatePullRequestQueryStyle::Rebase,
                UpdateStyle::Merge => RepoUpdatePullRequestQueryStyle::Merge,
            });
            forgejo
                .repo_update_pull_request(owner, name, index, RepoUpdatePullRequestQuery { style })
                .await
        }
        PrWrite::Edit(edit) => forgejo
            .repo_edit_pull_request(owner, name, index, edit_option(edit))
            .await
            .map(drop),
        PrWrite::Ready(edit) => return ready(forgejo, repo, number, edit).await,
        PrWrite::Comment(body) => forgejo
            .issue_create_comment(
                owner,
                name,
                index,
                CreateIssueCommentOption {
                    body,
                    updated_at: None,
                },
            )
            .await
            .map(drop),
        PrWrite::RequestReviewers(logins) => forgejo
            .repo_create_pull_review_requests(owner, name, index, reviewers(logins))
            .await
            .map(drop),
        PrWrite::RemoveReviewers(logins) => {
            forgejo
                .repo_delete_pull_review_requests(owner, name, index, reviewers(logins))
                .await
        }
        PrWrite::AddLabels(ids) => forgejo
            .issue_add_label(
                owner,
                name,
                index,
                IssueLabelsOption {
                    labels: Some(ids.into_iter().map(serde_json::Value::from).collect()),
                    updated_at: None,
                },
            )
            .await
            .map(drop),
        PrWrite::RemoveLabel(id) => {
            forgejo
                .issue_remove_label(
                    owner,
                    name,
                    index,
                    &id.to_string(),
                    DeleteLabelsOption { updated_at: None },
                )
                .await
        }
        PrWrite::DeleteBranch { repo: head, branch } => {
            let (o, n) = split(&head);
            return forgejo
                .repo_delete_branch(o, n, &branch)
                .await
                .map_err(|e| ForgeError::Refused(refused(e, &head)));
        }
    };
    result.map_err(|e| ForgeError::Refused(refused(e, repo)))
}

/// The label that starts a ready PR's CI. The workflows name it too (docs/continuous-integration.md).
const RUN_CI: &str = "run-ci";

/// `PrWrite::Ready`: a title or description edit starts no CI, the label does, so it comes after the edit. Adding a
/// label the PR has starts nothing: one left from before is taken off first, while the PR is still `WIP:`.
async fn ready(forgejo: &Forgejo, repo: &str, number: u64, edit: PrEdit) -> Result<(), ForgeError> {
    use forgejo_api::structs::{CreateLabelOption, IssueListLabelsQuery, Label};
    let (owner, name) = split(repo);
    let find = |labels: &[Label]| {
        let ours = labels.iter().find(|l| l.name.as_deref() == Some(RUN_CI));
        ours.and_then(|l| l.id)
    };
    let write = |w| Box::pin(write_pull(forgejo, repo, number, w));
    let pr = forgejo
        .repo_get_pull_request(owner, name, number as i64)
        .await
        .map_err(|e| ForgeError::Host(classify(e)))?;
    let title = pr.title.unwrap_or_default();
    let mut on_pr = find(&pr.labels.unwrap_or_default());
    if wip_title(&title, false) != title
        && let Some(id) = on_pr.take()
    {
        write(PrWrite::RemoveLabel(id)).await?;
    }
    write(PrWrite::Edit(edit)).await?;
    if on_pr.is_some() {
        return Ok(());
    }
    let start = async {
        let sha = pr.head.and_then(|h| h.sha).unwrap_or_default();
        let checks = combined_status(forgejo, repo, &sha)
            .await
            .map_err(ForgeError::Host)?;
        if checks.total > 0 && checks.passed == checks.total {
            return Ok(());
        }
        let labels = forgejo
            .issue_list_labels(owner, name, IssueListLabelsQuery::default())
            .all()
            .await
            .map_err(|e| ForgeError::Host(classify(e)))?;
        let id = match find(&labels) {
            Some(id) => id,
            None => {
                let label = CreateLabelOption {
                    color: "#0e8a16".into(),
                    description: Some("Starts CI on a pull request that is out of WIP".into()),
                    exclusive: None,
                    is_archived: None,
                    name: RUN_CI.into(),
                };
                let made = forgejo.issue_create_label(owner, name, label).await;
                made.map_err(|e| ForgeError::Refused(refused(e, repo)))?
                    .id
                    .unwrap_or_default()
            }
        };
        write(PrWrite::AddLabels(vec![id])).await
    };
    start.await.map_err(|e: ForgeError| {
        ForgeError::Refused(format!(
            "The PR is out of WIP, but its CI did not start. Add the label `{RUN_CI}` to it. {e}"
        ))
    })
}

/// The only place a `MergeMethod` becomes Forgejo's `Do`.
fn merge_do(method: MergeMethod) -> forgejo_api::structs::MergePullRequestOptionDo {
    use forgejo_api::structs::MergePullRequestOptionDo as Do;
    match method {
        MergeMethod::Merge => Do::Merge,
        MergeMethod::Rebase => Do::Rebase,
        MergeMethod::RebaseMerge => Do::RebaseMerge,
        MergeMethod::Squash => Do::Squash,
        MergeMethod::FastForwardOnly => Do::FastForwardOnly,
    }
}

/// The only place a `PrEdit` becomes Forgejo's edit body.
fn edit_option(edit: PrEdit) -> forgejo_api::structs::EditPullRequestOption {
    forgejo_api::structs::EditPullRequestOption {
        allow_maintainer_edit: None,
        assignee: None,
        assignees: edit.assignees,
        base: edit.base,
        body: edit.body,
        due_date: None,
        labels: None,
        milestone: edit.milestone,
        state: edit.state.map(|s| {
            match s {
                PrState::Open => "open",
                PrState::Closed => "closed",
            }
            .to_owned()
        }),
        title: edit.title,
        unset_due_date: None,
    }
}

pub async fn candidates(forgejo: &Forgejo, repo: &str) -> Result<Candidates, HostFailure> {
    use forgejo_api::structs::{IssueGetMilestonesListQuery, IssueListLabelsQuery};
    let (owner, name) = split(repo);
    let logins = |users: Vec<forgejo_api::structs::User>| {
        users
            .into_iter()
            .filter_map(|u| u.login)
            .collect::<Vec<_>>()
    };
    // `/reviewers` and `/assignees` are not paged and send no X-Total-Count, which `.all()` needs.
    let (reviewers, assignees, labels, milestones) = futures::try_join!(
        async {
            forgejo
                .repo_get_reviewers(owner, name)
                .await
                .map(|(_, users)| users)
                .map_err(classify)
        },
        async {
            forgejo
                .repo_get_assignees(owner, name)
                .await
                .map(|(_, users)| users)
                .map_err(classify)
        },
        async {
            forgejo
                .issue_list_labels(owner, name, IssueListLabelsQuery::default())
                .all()
                .await
                .map_err(classify)
        },
        async {
            forgejo
                .issue_get_milestones_list(
                    owner,
                    name,
                    IssueGetMilestonesListQuery {
                        state: Some("open".into()),
                        ..Default::default()
                    },
                )
                .all()
                .await
                .map_err(classify)
        },
    )?;
    Ok(Candidates {
        reviewers: logins(reviewers),
        assignees: logins(assignees),
        labels: json_list(labels),
        milestones: json_list(milestones),
    })
}

fn classify(e: ForgejoError) -> HostFailure {
    match e {
        ForgejoError::ApiError(api) => {
            let message = api.message().unwrap_or_default().to_owned();
            match api.error_kind() {
                ApiErrorKind::Unauthorized => HostFailure::Unauthorized,
                ApiErrorKind::Forbidden => HostFailure::from_status(403, &message),
                ApiErrorKind::NotFound { .. } => HostFailure::NotFound,
                ApiErrorKind::Other(s) => HostFailure::from_status(s.as_u16(), &message),
                _ => HostFailure::Other(0),
            }
        }
        ForgejoError::UnexpectedStatusCode(s) => HostFailure::from_status(s.as_u16(), ""),
        ForgejoError::ReqwestError(_) => HostFailure::Network,
        // A non-ASCII or oversized token cannot be sent at all: Forgejo would reject it anyway.
        ForgejoError::KeyNotAscii | ForgejoError::AuthTooLong => HostFailure::Unauthorized,
        _ => HostFailure::Other(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_edit_matches_the_old_bodies() {
        use serde_json::json;
        let s = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        let cases = [
            (
                json!({ "title": "T" }),
                PrEdit {
                    title: Some("T".into()),
                    ..Default::default()
                },
            ),
            (
                json!({ "state": "closed" }),
                PrEdit {
                    state: Some(PrState::Closed),
                    ..Default::default()
                },
            ),
            (
                json!({ "state": "open" }),
                PrEdit {
                    state: Some(PrState::Open),
                    ..Default::default()
                },
            ),
            (
                json!({ "base": "main" }),
                PrEdit {
                    base: Some("main".into()),
                    ..Default::default()
                },
            ),
            (
                json!({ "assignees": ["a", "b"] }),
                PrEdit {
                    assignees: s(&["a", "b"]),
                    ..Default::default()
                },
            ),
            (
                json!({ "milestone": 7 }),
                PrEdit {
                    milestone: Some(7),
                    ..Default::default()
                },
            ),
            (
                json!({ "body": "B", "title": "T" }),
                PrEdit {
                    body: Some("B".into()),
                    title: Some("T".into()),
                    ..Default::default()
                },
            ),
        ];
        for (old, edit) in cases {
            let old: forgejo_api::structs::EditPullRequestOption =
                serde_json::from_value(old).unwrap();
            assert_eq!(
                serde_json::to_value(edit_option(edit)).unwrap(),
                serde_json::to_value(old).unwrap()
            );
        }
    }

    #[test]
    fn secret_debug_is_redacted() {
        assert_eq!(format!("{:?}", Secret("abc123".into())), "Secret(***)");
    }

    #[test]
    fn base_url_accepts_http_and_trims_the_slash() {
        assert_eq!(
            base_url("https://forge.example/").unwrap(),
            "https://forge.example"
        );
        assert_eq!(
            base_url(" http://127.0.0.1:3000 ").unwrap(),
            "http://127.0.0.1:3000"
        );
        assert!(base_url("ftp://x").is_err());
        assert!(base_url("not a url").is_err());
    }
}
