//! The Local forge (issue ea8ea532): PRs between two branches of a repository on this machine, with no remote. Their
//! records and reviews are the `LocalPrs` actor's; code is read from Git. It speaks the forge's JSON, so the readers in
//! `anvil_core` take it as they take Forgejo's. Its CI documents are the `LocalChecks` actor's runs of the repository's
//! own workflows ("Local checks", d91b8a40), and what needs a remote is refused in words.

use std::collections::HashMap;

use serde_json::{Value, json};

use anvil_core::local::checks::HeadChecks;
use anvil_core::local::pr::{Gate, GateKind, LocalPrState, MergedBy, decision_at, refusal};
use anvil_core::pr::actions::{Field, Kind, Unsupported, wip_title};
use anvil_core::pr::base_ci::{BaseCi, Merge};
use anvil_core::pr::review_threads::ReviewComment;
use anvil_core::pr::review_write::{ReviewEvent, ReviewPlan};
use anvil_core::queue::signals::{
    Checks, ChecksState, HeadActors, QueueSignals, Readiness, SignalReview,
};
use anvil_core::workbench::{PrState, ReviewMember, Role, ms_iso};

use super::{
    ActionSources, BaseRules, Cached, Candidates, Discovered, Forge, ForgeError, Found,
    MergeMethod, PrWrite, Prefs, SummarySources,
};
use crate::actors::AppError;
use crate::local::checks::{self, LocalChecks};
use crate::local::prs::{self, LocalPr, LocalPrs, StoredReview};
use crate::local::{LOCAL_ACCOUNT, LocalRef, git_text, parse_key};
use crate::otp::Handle;

/// The Local forge: the actor that keeps Local PRs.
#[derive(Clone)]
pub struct LocalForge {
    pub prs: Handle<LocalPrs>,
    pub checks: Handle<LocalChecks>,
}

const PREFIX: &str = "local:";

/// The repository key a Local PR's calls carry: a local review key for the main checkout.
pub fn repo_key(path: &str) -> String {
    LocalRef {
        path: path.to_owned(),
        mode: String::new(),
        base: String::new(),
    }
    .key()
}

/// A Local PR's page: `local:<main checkout>#<number>`.
pub fn pr_url(path: &str, number: u64) -> String {
    format!("{PREFIX}{path}#{number}")
}

/// The main checkout and number a Local PR's url names.
pub fn parse_pr_url(url: &str) -> Option<(String, u64)> {
    let (path, n) = url.strip_prefix(PREFIX)?.rsplit_once('#')?;
    Some((path.to_owned(), n.parse().ok()?))
}

/// Who merged the PR, as its page names them: the local account, or the point of contact standing in for the
/// reader's approval.
fn merger(pr: &LocalPr) -> &'static str {
    match pr.merged_by {
        Some(MergedBy::Contact) => MergedBy::Contact.says(),
        _ => LOCAL_ACCOUNT,
    }
}

fn refused(e: AppError) -> ForgeError {
    match e {
        AppError::Host(_, f) => ForgeError::Host(f),
        AppError::Invalid(s) | AppError::Precondition(s) => ForgeError::Refused(s),
        AppError::Db(e) => ForgeError::Refused(e.to_string()),
    }
}

fn no(what: &str) -> ForgeError {
    ForgeError::Refused(what.to_owned())
}

fn cannot(what: Unsupported) -> ForgeError {
    no(what.refusal())
}

/// The folder a repository key names.
fn path_of(repo: &str) -> Result<String, ForgeError> {
    parse_key(repo)
        .map(|r| r.path)
        .ok_or_else(|| no(&format!("{repo} is not a local repository.")))
}

async fn git(path: &str, args: &[&str]) -> Result<String, ForgeError> {
    git_text(path, args).await.map_err(refused)
}

/// The head's commit; none for a finished PR whose branch was deleted in Git: its page still opens, with no code to
/// show. Looked up once per read: a merge's clean-up can delete the branch between two calls, and the commit stays.
async fn head_sha(pr: &LocalPr) -> Result<Option<String>, ForgeError> {
    match prs::branch_sha(&pr.repo, &pr.head).await {
        Ok(sha) => Ok(Some(sha)),
        Err(_) if pr.state != LocalPrState::Open => Ok(None),
        Err(e) => Err(refused(e)),
    }
}

/// Where the PR's head (`head_sha`, as this read found it) left its base: what its diff and commits start from. The base
/// itself once the head is gone.
async fn merge_base(pr: &LocalPr, head: Option<&str>) -> Result<String, ForgeError> {
    match head {
        Some(head) => git(&pr.repo, &["merge-base", &pr.base, head]).await,
        None => prs::branch_sha(&pr.repo, &pr.base).await.map_err(refused),
    }
}

/// The PR's line and file counts, as Forgejo gives them: `base...head`, a binary file counting no lines.
async fn numstat(repo: &str, base: &str, head: &str) -> (Option<u64>, Option<u64>, Option<u64>) {
    let Ok(out) = git(
        repo,
        &["diff", "--numstat", &format!("{base}...{head}"), "--"],
    )
    .await
    else {
        return (None, None, None);
    };
    let (mut a, mut d, mut n) = (0u64, 0u64, 0u64);
    for line in out.lines() {
        let mut cols = line.split('\t');
        a += cols.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        d += cols.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        n += 1;
    }
    (Some(a), Some(d), Some(n))
}

/// Whether `head`, the commit this read found, merges into the base with no conflict.
async fn merges_cleanly(pr: &LocalPr, head: &str) -> bool {
    git(&pr.repo, &["merge-tree", "--write-tree", &pr.base, head])
        .await
        .is_ok()
}

fn review_json(r: &StoredReview) -> Value {
    json!({
        "id": r.id,
        "user": {"login": LOCAL_ACCOUNT},
        "state": r.event.forgejo(),
        "body": r.body,
        "commit_id": r.head_sha,
        "submitted_at": ms_iso(r.at_ms),
        "dismissed": false,
        "official": true,
        "stale": false,
        "comments_count": r.comments.as_array().map_or(0, Vec::len),
        "html_url": "",
    })
}

/// A review as the queue's signals hold one.
fn signal_review(pr: &str, r: &StoredReview) -> SignalReview {
    SignalReview {
        url: pr.to_owned(),
        author: LOCAL_ACCOUNT.into(),
        state: match r.event {
            ReviewEvent::Approve => "APPROVED",
            ReviewEvent::RequestChanges => "CHANGES_REQUESTED",
            ReviewEvent::Comment => "COMMENTED",
        }
        .into(),
        submitted_at: ms_iso(r.at_ms),
        head_sha: Some(r.head_sha.clone()),
    }
}

/// The checks gate alone holds the merge: it is the last, so the first that fails.
fn checks_hold(gates: &[Gate]) -> Option<&Gate> {
    gates
        .iter()
        .find(|g| !g.passed)
        .filter(|g| g.kind == GateKind::Checks)
}

/// What a Local PR can't do.
const UNSUPPORTED: [Unsupported; 10] = [
    Unsupported::Action(Kind::UpdateMerge),
    Unsupported::Action(Kind::UpdateRebase),
    Unsupported::Action(Kind::DeleteBranch),
    Unsupported::Action(Kind::AutoMerge),
    Unsupported::Action(Kind::CancelAutoMerge),
    Unsupported::Field(Field::Reviewers),
    Unsupported::Field(Field::Assignees),
    Unsupported::Field(Field::Labels),
    Unsupported::Field(Field::Milestone),
    Unsupported::ClosingComment,
];

/// A commit as Forgejo lists it, from `git log`'s fields.
fn commit_json(f: &[&str]) -> Value {
    let [
        sha,
        parents,
        author,
        authored,
        committer,
        committed,
        message,
    ] = f[..]
    else {
        return Value::Null;
    };
    json!({
        "sha": sha,
        "html_url": "",
        "commit": {
            "message": message.trim_end(),
            "author": {"name": author, "date": authored},
            "committer": {"name": committer, "date": committed},
        },
        "parents": parents.split(' ').filter(|p| !p.is_empty()).map(|p| json!({"sha": p})).collect::<Vec<_>>(),
    })
}

/// The commits in `range`, newest first, as Forgejo lists them.
async fn commits(path: &str, range: &str) -> Result<Vec<Value>, ForgeError> {
    let out = git(
        path,
        &[
            "log",
            "--topo-order",
            "-n250",
            "--format=%H%x00%P%x00%an%x00%aI%x00%cn%x00%cI%x00%B%x1e",
            range,
            "--",
        ],
    )
    .await?;
    Ok(out
        .split('\x1e')
        .map(|rec| rec.trim_start_matches('\n'))
        .filter(|rec| !rec.is_empty())
        .map(|rec| commit_json(&rec.splitn(7, '\0').collect::<Vec<_>>()))
        .filter(|c| !c.is_null())
        .collect())
}

impl LocalForge {
    async fn get(&self, repo: &str, number: u64) -> Result<LocalPr, ForgeError> {
        // PRs are kept under the main checkout (as `Create` keeps them); a key may name one of its worktrees.
        let path = path_of(repo)?;
        let repo = prs::main_checkout(&path).await.unwrap_or(path);
        self.prs
            .send(prs::Get { repo, number })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)
    }

    async fn reviews(&self, pr: &LocalPr) -> Result<Vec<StoredReview>, ForgeError> {
        self.prs
            .send(prs::Reviews {
                repo: pr.repo.clone(),
                number: pr.number,
            })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)
    }

    /// The PR as the queue and the PR page hold one.
    async fn member(&self, pr: &LocalPr, role: Role) -> Result<ReviewMember, ForgeError> {
        let open = pr.state == LocalPrState::Open;
        let head_sha = match open {
            true => prs::branch_sha(&pr.repo, &pr.head).await.map_err(refused)?,
            // A finished PR's head branch may be gone.
            false => prs::branch_sha(&pr.repo, &pr.head)
                .await
                .unwrap_or_default(),
        };
        let base_sha = prs::branch_sha(&pr.repo, &pr.base)
            .await
            .unwrap_or_default();
        // The head commit's Git author: the local account is the reviewer, and Anvil refuses an approval of one's own
        // PR as Forgejo does.
        let author = match head_sha.is_empty() {
            true => String::new(),
            false => git(&pr.repo, &["show", "-s", "--format=%an", &head_sha, "--"])
                .await
                .unwrap_or_default(),
        };
        let mergeable = match open {
            true => Some(merges_cleanly(pr, &head_sha).await),
            false => None,
        };
        let reviews = self.reviews(pr).await?;
        // An approval's words ask for nothing.
        let said = |r: &&StoredReview| r.event != ReviewEvent::Approve && !r.body.trim().is_empty();
        let (additions, deletions, files) = match head_sha.is_empty() || base_sha.is_empty() {
            true => (None, None, None),
            false => numstat(&pr.repo, &base_sha, &head_sha).await,
        };
        Ok(ReviewMember {
            url: pr_url(&pr.repo, pr.number),
            number: pr.number,
            repo: std::path::Path::new(&pr.repo)
                .file_name()
                .map_or_else(|| pr.repo.clone(), |n| n.to_string_lossy().into_owned()),
            role,
            title: pr.title.clone(),
            description: pr.body.clone(),
            author,
            base_branch: pr.base.clone(),
            head_branch: pr.head.clone(),
            base_sha,
            head_sha,
            merged: pr.state == LocalPrState::Merged,
            state: match open {
                true => PrState::Open,
                false => PrState::Closed,
            },
            created_at: ms_iso(pr.created_ms),
            updated_at: ms_iso(pr.updated_ms),
            mergeable,
            is_draft: wip_title(&pr.title, false) != pr.title,
            additions,
            deletions,
            changed_file_count: files,
            comment_count: Some(reviews.iter().filter(said).count() as u64),
            review_comment_count: Some(
                reviews
                    .iter()
                    .map(|r| r.comments.as_array().map_or(0, Vec::len) as u64)
                    .sum(),
            ),
            ..Default::default()
        })
    }

    async fn open_members(&self, repo: Option<String>) -> Result<Vec<ReviewMember>, ForgeError> {
        let list = self
            .prs
            .send(prs::List { repo, open: true })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)?;
        let mut out = vec![];
        for pr in &list {
            out.push(self.member(pr, Role::Watched).await?);
        }
        Ok(out)
    }

    /// The gates a merge would meet now.
    async fn gates(&self, pr: &LocalPr) -> Result<Vec<Gate>, ForgeError> {
        self.prs
            .send(prs::Gates {
                contact_merges: false,
                repo: pr.repo.clone(),
                number: pr.number,
            })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)
    }

    /// What the queue shows of an open PR: its reviews, checks, and what its gates say of the merge.
    async fn signals(&self, member: &ReviewMember, now: i64) -> Result<QueueSignals, ForgeError> {
        let (path, number) =
            parse_pr_url(&member.url).ok_or_else(|| no("This is not a Local PR."))?;
        let repo = repo_key(&path);
        let pr = self.get(&repo, number).await?;
        let (reviews, checks, gates, rules, behind_by) = futures::try_join!(
            self.reviews(&pr),
            self.combined_status(&repo, &member.head_sha),
            self.gates(&pr),
            self.base_rules(&repo, &pr.base),
            async { Ok(self.behind_by(member).await) },
        )?;
        let given: Vec<_> = reviews
            .iter()
            .map(|r| (r.event, r.head_sha.clone()))
            .collect();
        // The standing decision is the last review of its kind.
        let opinions: Vec<SignalReview> = decision_at(&given, &member.head_sha)
            .and_then(|d| reviews.iter().rev().find(|r| r.event == d))
            .map(|r| signal_review(&member.url, r))
            .into_iter()
            .collect();
        let latest = reviews.last().map(|r| signal_review(&member.url, r));
        Ok(QueueSignals {
            url: member.url.clone(),
            head_sha: member.head_sha.clone(),
            checked_at: now,
            comments: (member.comment_count.unwrap_or(0) + member.review_comment_count.unwrap_or(0))
                as u32,
            readiness: Some(
                self.readiness(member, &opinions, checks.state, rules, behind_by)
                    .gated(refusal(&gates), checks_hold(&gates).is_some()),
            ),
            // Every review is the reader's.
            mine: Some(latest.clone()),
            latest_review: Some(latest),
            opinions: Some(opinions),
            checks,
            ..Default::default()
        })
    }

    fn pull_json(member: &ReviewMember) -> Value {
        json!({
            "number": member.number,
            "html_url": member.url,
            "title": member.title,
            "body": member.description,
            "user": {"login": member.author},
            "state": if member.state == PrState::Open { "open" } else { "closed" },
            "merged": member.merged,
            "draft": member.is_draft,
            "mergeable": member.mergeable,
            "base": {"ref": member.base_branch, "sha": member.base_sha},
            "head": {"ref": member.head_branch, "sha": member.head_sha},
            "milestone": null,
            "labels": [],
            "assignees": [],
            "requested_reviewers": [],
        })
    }
}

impl Forge for LocalForge {
    async fn account(&self) -> Result<String, ForgeError> {
        Ok(LOCAL_ACCOUNT.into())
    }

    /// Every open Local PR, as watched members.
    async fn discover(&self, _: &Prefs, _: i64) -> Result<Discovered, ForgeError> {
        let list = self
            .prs
            .send(prs::List {
                repo: None,
                open: true,
            })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)?;
        let (mut members, mut warnings) = (vec![], vec![]);
        // One PR that can't be read (its folder moved, its branch deleted) is a warning; the others still list.
        for pr in &list {
            match self.member(pr, Role::Author).await {
                Ok(m) => members.push(m),
                Err(e) => warnings.push(format!("Local PR #{} in {}: {e}", pr.number, pr.repo)),
            }
        }
        Ok((vec![], members, warnings))
    }

    async fn refresh(
        &self,
        _: &str,
        _: Vec<Found>,
        watched: Vec<ReviewMember>,
        _: &HashMap<String, Cached>,
        _: &Prefs,
        now: i64,
    ) -> Result<(Vec<Cached>, Vec<String>), ForgeError> {
        let (mut prs, mut warnings) = (vec![], vec![]);
        for member in watched {
            // A PR whose signals can't be read still lists, without them.
            let signals = match self.signals(&member, now).await {
                Ok(s) => Some(s),
                Err(e) => {
                    warnings.push(format!(
                        "Local PR #{} in {}: its status could not be read: {e}",
                        member.number, member.repo
                    ));
                    None
                }
            };
            prs.push(Cached { member, signals });
        }
        Ok((prs, warnings))
    }

    async fn base_ci(&self, _: &str, _: &[String], _: &[BaseCi], _: i64) -> Vec<BaseCi> {
        vec![]
    }

    async fn list_open_prs(&self, repo: &str) -> Result<Vec<ReviewMember>, ForgeError> {
        self.open_members(Some(path_of(repo)?)).await
    }

    async fn pull(&self, repo: &str, number: u64, role: Role) -> Result<ReviewMember, ForgeError> {
        let pr = self.get(repo, number).await?;
        self.member(&pr, role).await
    }

    async fn pull_with_base(
        &self,
        repo: &str,
        number: u64,
        role: Role,
    ) -> Result<(ReviewMember, String), ForgeError> {
        let pr = self.get(repo, number).await?;
        let member = self.member(&pr, role).await?;
        let head = Some(member.head_sha.as_str()).filter(|h| !h.is_empty());
        let from = merge_base(&pr, head).await?;
        Ok((member, from))
    }

    async fn pull_text(&self, repo: &str, number: u64) -> Result<(String, String), ForgeError> {
        let pr = self.get(repo, number).await?;
        Ok((pr.title, pr.body))
    }

    async fn create_pull(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(i64, String), ForgeError> {
        let pr = self
            .prs
            .send(prs::Create {
                repo: path_of(repo)?,
                head: head.into(),
                base: base.into(),
                title: title.into(),
                body: body.into(),
            })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)?;
        Ok((pr.number as i64, pr_url(&pr.repo, pr.number)))
    }

    async fn write(&self, repo: &str, number: u64, write: PrWrite) -> Result<(), ForgeError> {
        let pr = self.get(repo, number).await?;
        let sent = match write {
            // The local checks learn the new title from the edit, and run.
            PrWrite::Edit(e) | PrWrite::Ready(e) => {
                if e.assignees.is_some() || e.milestone.is_some() {
                    return Err(cannot(Unsupported::Field(Field::Assignees)));
                }
                if e.title.is_some() || e.body.is_some() || e.base.is_some() {
                    self.prs
                        .send(prs::Edit {
                            repo: pr.repo.clone(),
                            number,
                            title: e.title,
                            body: e.body,
                            base: e.base,
                        })
                        .await
                        .map_err(prs::down)
                        .and_then(|r| r)
                        .map_err(refused)?;
                }
                match e.state {
                    Some(s) => self
                        .prs
                        .send(prs::SetState {
                            repo: pr.repo,
                            number,
                            state: match s {
                                PrState::Open => LocalPrState::Open,
                                PrState::Closed => LocalPrState::Closed,
                            },
                        })
                        .await
                        .map_err(prs::down)
                        .and_then(|r| r),
                    None => Ok(()),
                }
            }
            PrWrite::Merge {
                method,
                title,
                message,
                head_sha,
                delete_branch,
                when_checks_succeed,
                skip_checks,
            } => {
                if method != MergeMethod::Squash {
                    return Err(no("Local PRs merge by squash only."));
                }
                if when_checks_succeed {
                    // shortcut: no auto-merge on Local yet; edb96a4d merges a Local PR when its checks pass.
                    return Err(cannot(Unsupported::Action(Kind::AutoMerge)));
                }
                if delete_branch {
                    return Err(no(
                        "Local PRs keep their head branch: merge without deleting it.",
                    ));
                }
                self.prs
                    .send(prs::Merge {
                        contact_merges: false,
                        skip_checks,
                        repo: pr.repo,
                        number,
                        head_sha,
                        title,
                        message,
                    })
                    .await
                    .map_err(prs::down)
                    .and_then(|r| r)
                    .map(drop)
            }
            PrWrite::CancelAutoMerge => {
                return Err(cannot(Unsupported::Action(Kind::CancelAutoMerge)));
            }
            PrWrite::Update(_) => {
                return Err(cannot(Unsupported::Action(Kind::UpdateMerge)));
            }
            PrWrite::Comment(_) => {
                return Err(cannot(Unsupported::ClosingComment));
            }
            PrWrite::RequestReviewers(_) | PrWrite::RemoveReviewers(_) => {
                return Err(cannot(Unsupported::Field(Field::Reviewers)));
            }
            PrWrite::AddLabels(_) | PrWrite::RemoveLabel(_) => {
                return Err(cannot(Unsupported::Field(Field::Labels)));
            }
            PrWrite::DeleteBranch { .. } => {
                return Err(cannot(Unsupported::Action(Kind::DeleteBranch)));
            }
        };
        sent.map_err(refused)
    }

    fn unsupported(&self) -> &'static [Unsupported] {
        &UNSUPPORTED
    }

    async fn pull_diff(&self, repo: &str, number: u64) -> Result<String, ForgeError> {
        let pr = self.get(repo, number).await?;
        let Some(head) = head_sha(&pr).await? else {
            return Ok(String::new());
        };
        let from = merge_base(&pr, Some(&head)).await?;
        crate::local::diff(&pr.repo, &[from, head])
            .await
            .map_err(refused)
    }

    async fn pull_commits(&self, repo: &str, number: u64) -> Result<Vec<Value>, ForgeError> {
        let pr = self.get(repo, number).await?;
        let Some(head) = head_sha(&pr).await? else {
            return Ok(vec![]);
        };
        let from = merge_base(&pr, Some(&head)).await?;
        commits(&pr.repo, &format!("{from}..{head}")).await
    }

    async fn commit_diff(&self, repo: &str, sha: &str) -> Result<String, ForgeError> {
        let path = path_of(repo)?;
        let r = LocalRef {
            path: path.clone(),
            mode: String::new(),
            base: String::new(),
        };
        let parent = crate::local::commit_of(&path, &format!("{sha}^1")).await;
        crate::local::commit_diff(&r, sha, parent.as_deref())
            .await
            .map_err(refused)
    }

    async fn raw_file(&self, repo: &str, path: &str, sha: &str) -> Result<String, ForgeError> {
        let r = LocalRef {
            path: path_of(repo)?,
            mode: String::new(),
            base: String::new(),
        };
        crate::local::read_text(&r, path, sha)
            .await
            .map_err(refused)
    }

    async fn branch_head(&self, repo: &str, branch: &str) -> Result<String, ForgeError> {
        prs::branch_sha(&path_of(repo)?, branch)
            .await
            .map_err(refused)
    }

    async fn branch_exists(&self, repo: &str, branch: &str) -> Result<bool, ForgeError> {
        Ok(prs::branch_sha(&path_of(repo)?, branch).await.is_ok())
    }

    /// The default branch as a local branch: `origin/main` names `main`.
    async fn default_branch(&self, repo: &str) -> Result<String, ForgeError> {
        crate::local::local_default_branch(&path_of(repo)?)
            .await
            .map_err(refused)
    }

    async fn push_branch(&self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ForgeError> {
        Err(no(
            "Local has no remote to push to; the goal flow on Local adds it.",
        ))
    }

    async fn action_runs(&self, repo: &str, sha: &str) -> Result<Vec<Value>, ForgeError> {
        let (repo, sha) = (path_of(repo)?, sha.to_owned());
        self.checks
            .send(checks::Runs { repo, sha })
            .await
            .map_err(|e| refused(checks::down(e)))?
            .map_err(refused)
    }

    /// None: local checks run for a PR's head, never on a schedule.
    async fn branch_runs(&self, _: &str, _: &str) -> Result<Vec<Value>, ForgeError> {
        Ok(vec![])
    }

    async fn run_jobs(&self, repo: &str, run_ids: &[i64]) -> Result<Vec<Value>, ForgeError> {
        let (repo, run_ids) = (path_of(repo)?, run_ids.to_vec());
        self.checks
            .send(checks::Jobs { repo, run_ids })
            .await
            .map_err(|e| refused(checks::down(e)))?
            .map_err(refused)
    }

    async fn action_job(&self, repo: &str, id: i64) -> Result<Value, ForgeError> {
        let repo = path_of(repo)?;
        self.checks
            .send(checks::Job { repo, id })
            .await
            .map_err(|e| refused(checks::down(e)))?
            .map_err(refused)
    }

    async fn job_log(
        &self,
        repo: &str,
        job: i64,
        _: u32,
        step: Option<u32>,
    ) -> Result<Vec<u8>, ForgeError> {
        let repo = path_of(repo)?;
        self.checks
            .send(checks::Log { repo, job, step })
            .await
            .map_err(|e| refused(checks::down(e)))?
            .map_err(refused)
    }

    async fn rerun_job(&self, _: &str, _: i64) -> Result<(), ForgeError> {
        Err(no("Run the checks again from the PR's Checks tab."))
    }

    async fn commit_statuses(&self, _: &str, _: &str) -> Result<Vec<Value>, ForgeError> {
        Ok(vec![])
    }

    async fn combined_status(&self, repo: &str, sha: &str) -> Result<Checks, ForgeError> {
        let path = path_of(repo)?;
        let at = self
            .checks
            .send(checks::AtHead {
                repo: path,
                sha: sha.to_owned(),
            })
            .await
            .map_err(|e| refused(checks::down(e)))?
            .map_err(refused)?;
        let runs = self.action_runs(repo, sha).await?;
        let newest: Vec<i64> = runs
            .iter()
            .take(1)
            .filter_map(|r| r["id"].as_i64())
            .collect();
        let jobs = self.run_jobs(repo, &newest).await?;
        Ok(checks_of(&at, &jobs))
    }

    async fn combined_status_json(&self, _: &str, _: &str) -> Result<Value, ForgeError> {
        Ok(json!({"statuses": []}))
    }

    async fn head_commit(
        &self,
        repo: &str,
        sha: &str,
    ) -> Result<(HeadActors, Option<String>), ForgeError> {
        let out = git(
            &path_of(repo)?,
            &["show", "-s", "--format=%an%x00%cn%x00%cI", sha, "--"],
        )
        .await?;
        let f: Vec<&str> = out.splitn(3, '\0').collect();
        let at = |i: usize| f.get(i).map(|s| s.to_string()).filter(|s| !s.is_empty());
        Ok((
            HeadActors {
                author: at(0),
                committer: at(1),
            },
            at(2),
        ))
    }

    async fn merged(&self, repo: &str, number: u64) -> Result<Option<Merge>, ForgeError> {
        let pr = self.get(repo, number).await?;
        if pr.state != LocalPrState::Merged {
            return Ok(None);
        }
        Ok(Some(Merge {
            member: self.member(&pr, Role::Watched).await?,
            merged_at: pr.merged_ms,
            merged_by: merger(&pr).into(),
            merge_sha: pr.merged_sha.clone(),
            default_branch: self.default_branch(repo).await.unwrap_or_default(),
        }))
    }

    /// The reviews, each with its timeline entry (the Summary lists reviews from there), and the commits.
    async fn summary_sources(&self, repo: &str, number: u64) -> Result<SummarySources, ForgeError> {
        let pr = self.get(repo, number).await?;
        let reviews = self.reviews(&pr).await?;
        let mut timeline: Vec<Value> = reviews
            .iter()
            .map(|r| {
                json!({"id": r.id, "type": "review", "review_id": r.id, "created_at": ms_iso(r.at_ms),
                       "user": {"login": LOCAL_ACCOUNT}, "html_url": ""})
            })
            .collect();
        if !pr.skipped_checks.is_empty() {
            timeline.push(
                json!({"id": 0, "type": "comment", "created_at": ms_iso(pr.merged_ms),
                                 "user": {"login": LOCAL_ACCOUNT}, "body": pr.skipped_checks}),
            );
        }
        Ok(SummarySources {
            timeline,
            reviews: reviews.iter().map(review_json).collect(),
            commits: self.pull_commits(repo, number).await?,
        })
    }

    async fn action_sources(&self, repo: &str, number: u64) -> Result<ActionSources, ForgeError> {
        let pr = self.get(repo, number).await?;
        let member = self.member(&pr, Role::Watched).await?;
        let reviews = self.reviews(&pr).await?;
        let default = self.default_branch(repo).await.unwrap_or_default();
        let mut pull = Self::pull_json(&member);
        if pr.state == LocalPrState::Merged {
            pull["merged_by"] = json!({ "login": merger(&pr) });
        }
        let gates = match pr.state {
            LocalPrState::Open => self.gates(&pr).await?,
            _ => vec![],
        };
        let failed_pushes = match pr.state {
            LocalPrState::Merged => {
                let repo = pr.repo.clone();
                let failed = self.prs.send(prs::FailedPushes { repo }).await;
                let failed = failed.map_err(prs::down).and_then(|r| r).map_err(refused)?;
                failed.into_iter().filter(|f| f.base == pr.base).collect()
            }
            _ => vec![],
        };
        Ok(ActionSources {
            pull,
            repo: json!({
                "allow_squash_merge": true,
                "default_merge_style": "squash",
                "default_delete_branch_after_merge": false,
                "permissions": {"push": true, "admin": true, "pull": true},
                "archived": false,
                "default_branch": default,
            }),
            reviews: reviews
                .iter()
                .map(|r| {
                    let mut v = review_json(r);
                    // An approval of an older head no longer stands, as the gate reads it.
                    v["dismissed"] = json!(
                        pr.state == LocalPrState::Open
                            && r.event == ReviewEvent::Approve
                            && r.head_sha != member.head_sha
                    );
                    v
                })
                .collect(),
            timeline: vec![],
            held: refusal(&gates),
            skips: checks_hold(&gates).map(|g| format!("Only the checks hold it: {}.", g.says)),
            failed_pushes,
        })
    }

    async fn base_rules(&self, _: &str, _: &str) -> Result<BaseRules, ForgeError> {
        Ok(BaseRules {
            required_approvals: 1,
            can_merge: true,
            must_be_current: false,
            requires_checks: false,
            admin_may_skip: false,
        })
    }

    async fn behind_by(&self, member: &ReviewMember) -> Option<u32> {
        let (path, _) = parse_pr_url(&member.url)?;
        let range = format!(
            "refs/heads/{}..refs/heads/{}",
            member.head_branch, member.base_branch
        );
        git(&path, &["rev-list", "--count", &range])
            .await
            .ok()?
            .parse()
            .ok()
    }

    async fn fork_point(
        &self,
        repo: &str,
        base: &str,
        sha: &str,
    ) -> Result<Option<String>, ForgeError> {
        let base = format!("refs/heads/{base}");
        Ok(git(&path_of(repo)?, &["merge-base", &base, sha]).await.ok())
    }

    /// The PR as Git and the reviews have it. The gates decide its merge state: `Readiness::gated`.
    fn readiness(
        &self,
        member: &ReviewMember,
        opinions: &[SignalReview],
        _: ChecksState,
        _: BaseRules,
        behind_by: Option<u32>,
    ) -> Readiness {
        let has = |state: &str| opinions.iter().any(|o| o.state == state);
        let review_decision = if has("CHANGES_REQUESTED") {
            "CHANGES_REQUESTED"
        } else if has("APPROVED") {
            "APPROVED"
        } else {
            "REVIEW_REQUIRED"
        };
        let (mergeable, merge_state) = match member.mergeable {
            Some(true) => ("MERGEABLE", "BLOCKED"),
            Some(false) => ("CONFLICTING", "DIRTY"),
            None => ("UNKNOWN", "UNKNOWN"),
        };
        Readiness {
            state: match (member.merged, member.state) {
                (true, _) => "MERGED",
                (false, PrState::Closed) => "CLOSED",
                _ => "OPEN",
            }
            .into(),
            is_draft: member.is_draft,
            mergeable: mergeable.into(),
            merge_state: merge_state.into(),
            review_decision: Some(review_decision.into()),
            base_branch: member.base_branch.clone(),
            base_sha: member.base_sha.clone(),
            behind_by,
            merge_queue: false,
            queue_state: None,
            held: None,
        }
    }

    async fn candidates(&self, _: &str) -> Result<Candidates, ForgeError> {
        Ok(Candidates {
            reviewers: vec![],
            assignees: vec![],
            labels: vec![],
            milestones: vec![],
        })
    }

    async fn review_comments(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<Vec<ReviewComment>, ForgeError> {
        let pr = self.get(repo, number).await?;
        let mut out = vec![];
        for r in self.reviews(&pr).await? {
            for (i, c) in r.comments.as_array().into_iter().flatten().enumerate() {
                let new = c["new_position"].as_u64().unwrap_or(0);
                let old = c["old_position"].as_u64().unwrap_or(0);
                out.push(ReviewComment {
                    id: r.id * 10_000 + i as i64,
                    review_id: r.id,
                    author: LOCAL_ACCOUNT.into(),
                    body: c["body"].as_str().unwrap_or_default().into(),
                    created_at: ms_iso(r.at_ms),
                    path: c["path"].as_str().unwrap_or_default().into(),
                    side: if new > 0 {
                        anvil_core::diff::gaps::Side::After
                    } else {
                        anvil_core::diff::gaps::Side::Before
                    },
                    line: u32::try_from(if new > 0 { new } else { old }).unwrap_or_default(),
                    diff_hunk: String::new(),
                    resolver: None,
                });
            }
        }
        Ok(out)
    }

    /// Keeps the review: an approval at the head is what the merge's gate reads.
    async fn create_review(
        &self,
        repo: &str,
        number: u64,
        plan: &ReviewPlan,
        head_sha: &str,
    ) -> Result<String, ForgeError> {
        let pr = self.get(repo, number).await?;
        let event = ReviewEvent::from_forgejo(plan.event)
            .ok_or_else(|| no(&format!("Unknown review event {}.", plan.event)))?;
        let comments: Vec<Value> = plan
            .comments
            .iter()
            .map(|c| {
                json!({"path": c.path, "body": c.body, "new_position": c.new_position,
                       "old_position": c.old_position})
            })
            .collect();
        self.prs
            .send(prs::AddReview {
                repo: pr.repo.clone(),
                number,
                event,
                body: plan.body.clone(),
                comments: Value::Array(comments),
                head_sha: head_sha.into(),
            })
            .await
            .map_err(prs::down)
            .and_then(|r| r)
            .map_err(refused)?;
        Ok(pr_url(&pr.repo, number))
    }
}

/// The head's checks as the queue's signal: its state, and the newest run's jobs counted.
fn checks_of(at: &HeadChecks, jobs: &[Value]) -> Checks {
    let count = |want: &[&str]| {
        jobs.iter()
            .filter(|j| want.contains(&j["status"].as_str().unwrap_or_default()))
            .count() as u32
    };
    let some = |n: u32| (n > 0).then_some(n);
    let state = match at {
        HeadChecks::Passed => ChecksState::Success,
        HeadChecks::Running => ChecksState::Pending,
        HeadChecks::NoWorkflows | HeadChecks::NotRun => ChecksState::Neutral,
        HeadChecks::Failed
        | HeadChecks::Stopped
        | HeadChecks::Empty
        | HeadChecks::Unsupported(_) => ChecksState::Failure,
    };
    Checks {
        state,
        passed: count(&["success"]),
        failed: some(count(&["failure", "cancelled"])),
        running: some(count(&["running", "waiting"])),
        skipped: some(count(&["skipped"])),
        awaiting_approval: None,
        total: jobs.len() as u32,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use anvil_core::pr::actions::{methods, reviewer_verdicts};
    use anvil_core::pr::commits::commits_from_forgejo;

    use super::*;
    use crate::forge::{RepoForge, forge_for};

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "init.defaultBranch=main"])
            .args(args)
            .env_remove("GIT_DIR")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// `main` with a.txt; `feature` changes it in one commit; on `main`.
    fn repo(dir: &Path) -> String {
        let r = dir.join("repo");
        std::fs::create_dir(&r).unwrap();
        git(&r, &["init", "-q"]);
        git(&r, &["config", "user.name", "T"]);
        git(&r, &["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a1\n").unwrap();
        git(&r, &["add", "."]);
        git(&r, &["commit", "-qm", "base"]);
        git(&r, &["checkout", "-qb", "feature"]);
        std::fs::write(r.join("a.txt"), "a2\n").unwrap();
        git(&r, &["commit", "-qam", "Change a\n\nBecause."]);
        git(&r, &["checkout", "-q", "main"]);
        r.display().to_string()
    }

    /// A merge deletes its goal's branch while the page reads the PR again: a read that found the head keeps to it.
    #[tokio::test]
    async fn a_merged_prs_read_outlives_its_branch() {
        let dir = tempfile::tempdir().unwrap();
        let path = repo(dir.path());
        let at = Path::new(&path);
        let left = git(at, &["rev-parse", "main"]);
        git(at, &["commit", "-qm", "main moved on", "--allow-empty"]);
        let mut pr = LocalPr {
            repo: path.clone(),
            number: 1,
            head: "feature".into(),
            base: "main".into(),
            title: String::new(),
            body: String::new(),
            state: LocalPrState::Merged,
            merged_sha: String::new(),
            merged_ms: 0,
            merged_by: None,
            skipped_checks: String::new(),
            created_ms: 0,
            updated_ms: 0,
        };
        let head = head_sha(&pr).await.unwrap();
        assert_eq!(head, Some(git(at, &["rev-parse", "feature"])));
        git(at, &["branch", "-qD", "feature"]);
        assert_eq!(merge_base(&pr, head.as_deref()).await.unwrap(), left);
        assert!(merges_cleanly(&pr, head.as_deref().unwrap()).await);
        // A read that starts after it has no code to show; an open PR says its branch is missing.
        assert_eq!(head_sha(&pr).await.unwrap(), None);
        let base = git(at, &["rev-parse", "main"]);
        assert_eq!(merge_base(&pr, None).await.unwrap(), base);
        pr.state = LocalPrState::Open;
        assert!(head_sha(&pr).await.is_err());
    }

    #[tokio::test]
    async fn a_local_pr_through_the_trait_with_no_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = repo(dir.path());
        let pool = crate::open_db(&dir.path().join("a.db")).await.unwrap();
        let actors = crate::start_actors(pool, std::time::Duration::from_secs(60))
            .await
            .unwrap();
        let key = repo_key(&path);
        let f = forge_for(&actors.forges, &key).await.unwrap();
        assert!(matches!(f, RepoForge::Local(_)), "{f:?}");
        assert_eq!(f.account().await.unwrap(), "local");

        let (n, url) = f
            .create_pull(&key, "feature", "main", "Feature", "Why.")
            .await
            .unwrap();
        assert_eq!((n, url.as_str()), (1, format!("local:{path}#1").as_str()));
        let (member, base) = f.pull_with_base(&key, 1, Role::Watched).await.unwrap();
        assert_eq!(
            (
                member.title.as_str(),
                member.head_branch.as_str(),
                member.base_branch.as_str()
            ),
            ("Feature", "feature", "main")
        );
        assert_eq!(
            member.head_sha,
            git(Path::new(&path), &["rev-parse", "feature"])
        );
        assert_eq!(base, git(Path::new(&path), &["rev-parse", "main"]));
        assert_eq!(member.mergeable, Some(true));
        // a1 -> a2: one line in, one out, one file.
        assert_eq!(
            (
                member.additions,
                member.deletions,
                member.changed_file_count
            ),
            (Some(1), Some(1), Some(1))
        );
        assert!(f.pull_diff(&key, 1).await.unwrap().contains("+a2"));
        let commits = commits_from_forgejo(&f.pull_commits(&key, 1).await.unwrap());
        assert_eq!(commits.len(), 1);
        assert_eq!(
            (
                commits[0].subject.as_str(),
                commits[0].body.as_str(),
                commits[0].author.as_str()
            ),
            ("Change a", "Because.", "T")
        );
        assert_eq!(commits[0].parents, std::slice::from_ref(&base));

        // Squash only, and held until approved.
        let s = f.action_sources(&key, 1).await.unwrap();
        let m: Vec<&str> = methods(&s.repo).iter().map(|m| m.id).collect();
        assert_eq!(m, ["squash"]);
        assert!(s.held.unwrap().contains("needs your approval"));
        let merge = || PrWrite::Merge {
            method: MergeMethod::Squash,
            title: String::new(),
            message: String::new(),
            head_sha: member.head_sha.clone(),
            delete_branch: false,
            when_checks_succeed: false,
            skip_checks: None,
        };
        assert!(f.write(&key, 1, merge()).await.is_err());

        let plan = ReviewPlan {
            event: ReviewEvent::Approve.forgejo(),
            body: "Good.".into(),
            comments: vec![],
            folded: 0,
        };
        f.create_review(&key, 1, &plan, &member.head_sha)
            .await
            .unwrap();
        let s = f.action_sources(&key, 1).await.unwrap();
        assert_eq!(s.held, None);
        assert_eq!(
            reviewer_verdicts(&s.reviews, &[]),
            [("local".to_string(), "approved")]
        );

        f.write(&key, 1, merge()).await.unwrap();
        let after = f.pull(&key, 1, Role::Watched).await.unwrap();
        assert!(after.merged);
        let merged = f.merged(&key, 1).await.unwrap().unwrap();
        assert_eq!(
            merged.merge_sha,
            git(Path::new(&path), &["rev-parse", "main"])
        );
        assert_eq!(
            git(Path::new(&path), &["log", "-1", "--format=%B", "main"]),
            "Feature\n\nWhy."
        );
        assert!(f.list_open_prs(&key).await.unwrap().is_empty());
        // What Local can't do is refused in words, never a panic.
        assert!(f.push_branch(&path, "main", "x", "y").await.is_err());
        assert!(f.job_log(&key, 1, 0, None).await.is_err());
        assert_eq!(f.combined_status(&key, "x").await.unwrap().passed, 0);
    }
}
