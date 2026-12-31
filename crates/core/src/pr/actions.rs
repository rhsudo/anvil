//! What can be done to a PR, and why not: the rules of the donor's `lib/pr-actions.ts` (merge, auto-merge, branch
//! update, draft, close, reopen, delete branch) and `src/pr-metadata-write-service.ts` (reviewers, assignees, labels,
//! milestone), on Forgejo's terms. Forgejo has no draft field: a draft is a title with a WIP prefix. It has
//! "merge when checks succeed" for auto-merge. Stacks and the merge queue have no Forgejo counterpart and are not here.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host_actors::{is_automation, same_login};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Merge,
    /// Merges past the checks that hold it, when they alone do: the reader's only.
    MergeAnyway,
    AutoMerge,
    CancelAutoMerge,
    UpdateMerge,
    UpdateRebase,
    MarkReady,
    ConvertDraft,
    Close,
    Reopen,
    DeleteBranch,
}

pub const KINDS: [Kind; 11] = [
    Kind::Merge,
    Kind::MergeAnyway,
    Kind::AutoMerge,
    Kind::CancelAutoMerge,
    Kind::UpdateMerge,
    Kind::UpdateRebase,
    Kind::MarkReady,
    Kind::ConvertDraft,
    Kind::Close,
    Kind::Reopen,
    Kind::DeleteBranch,
];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Merge => "merge",
            Kind::MergeAnyway => "merge-anyway",
            Kind::AutoMerge => "auto-merge",
            Kind::CancelAutoMerge => "cancel-auto-merge",
            Kind::UpdateMerge => "update-merge",
            Kind::UpdateRebase => "update-rebase",
            Kind::MarkReady => "mark-ready",
            Kind::ConvertDraft => "convert-draft",
            Kind::Close => "close",
            Kind::Reopen => "reopen",
            Kind::DeleteBranch => "delete-branch",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        KINDS.into_iter().find(|k| k.name() == s)
    }
}

/// What `people_blocked` rules on: the PR's fields its people edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Reviewers,
    Assignees,
    Labels,
    Milestone,
}

impl Field {
    pub const ALL: [Self; 4] = [
        Self::Reviewers,
        Self::Assignees,
        Self::Labels,
        Self::Milestone,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Reviewers => "reviewers",
            Self::Assignees => "assignees",
            Self::Labels => "labels",
            Self::Milestone => "milestone",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }
}

/// Something a forge can't do on a PR (`Forge::unsupported`): the pages leave it out, and a request for it is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    Action(Kind),
    Field(Field),
    ClosingComment,
}

impl Unsupported {
    pub fn name(self) -> &'static str {
        match self {
            Self::Action(k) => k.name(),
            Self::Field(f) => f.name(),
            Self::ClosingComment => "closing-comment",
        }
    }

    /// Why a Local PR, the only kind that lacks anything, refuses it.
    pub fn refusal(self) -> &'static str {
        match self {
            Self::Action(Kind::UpdateMerge | Kind::UpdateRebase) => {
                "Update the head branch in Git: merge or rebase its base into it."
            }
            Self::Action(Kind::DeleteBranch) => "Delete a Local PR's head branch in Git.",
            Self::Action(Kind::AutoMerge) => {
                "Local PRs can't merge when checks succeed yet: merge it once they pass."
            }
            Self::Action(Kind::CancelAutoMerge) => "Local PRs have no auto-merge.",
            Self::Action(_) => "Local PRs can't do this.",
            Self::Field(Field::Reviewers) => "Local PRs have no reviewers but you.",
            Self::Field(Field::Labels) => "Local PRs have no labels.",
            Self::Field(Field::Assignees | Field::Milestone) => {
                "Local PRs have no assignees or milestones."
            }
            Self::ClosingComment => {
                "Local PRs keep no conversation comments yet: post a review instead."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lifecycle {
    #[default]
    Open,
    Closed,
    Merged,
}

/// The PR as Forgejo reported it just now, with the reader's rights.
#[derive(Clone, Debug, Default)]
pub struct ActionState {
    /// A Local PR: its reasons never name Forgejo.
    pub local: bool,
    pub lifecycle: Lifecycle,
    pub draft: bool,
    pub archived: bool,
    /// Push (write) on the base repository.
    pub can_write: bool,
    pub is_author: bool,
    /// Forgejo's `mergeable`; `None` while it has not said.
    pub mergeable: Option<bool>,
    /// The head's checks are still running.
    pub checks_pending: bool,
    pub auto_merge_scheduled: bool,
    /// Whether the head branch is still there; `None` when not read.
    pub head_branch_exists: Option<bool>,
    /// The head branch is in another repository (a fork).
    pub cross_repository: bool,
    /// The head branch is its repository's default branch.
    pub head_is_default: bool,
    /// Merge styles the repository allows (`methods`).
    pub methods: Vec<Method>,
    /// Why the forge's own gates hold a merge now (a Local PR's), in its words; `None` when they don't.
    pub held: Option<String>,
    /// The checks that hold the merge, in words, when they alone do and this account may merge past them.
    pub skips: Option<String>,
}

/// Why `kind` cannot be done now; `None` when it can. Forgejo still has the last word on a write it refuses (branch
/// protection, required approvals or checks), and its refusal is shown as it says it.
pub fn blocked(s: &ActionState, kind: Kind) -> Option<String> {
    let no = |r: &str| Some(r.to_string());
    if s.archived {
        return no("This repository is archived.");
    }
    let open = s.lifecycle == Lifecycle::Open;
    let gone = |what: &str| match s.lifecycle {
        Lifecycle::Merged => Some("This PR is already merged.".to_string()),
        Lifecycle::Closed => Some(format!("This PR is closed{what}.")),
        Lifecycle::Open => None,
    };
    let own = s.can_write || s.is_author;
    match kind {
        Kind::Merge | Kind::MergeAnyway | Kind::AutoMerge => {
            if !open {
                return gone("");
            }
            if !s.can_write {
                return no("You need write permission to merge this PR.");
            }
            if s.draft {
                return no("Mark this PR ready for review first.");
            }
            if s.mergeable == Some(false) {
                return no("Resolve merge conflicts before merging.");
            }
            if s.methods.is_empty() {
                return no("This repository allows no merge style.");
            }
            let past_checks = kind == Kind::MergeAnyway && s.skips.is_some();
            if let Some(why) = s.held.as_ref().filter(|_| !past_checks) {
                return Some(why.clone());
            }
            if kind == Kind::MergeAnyway && !past_checks {
                return no(
                    "Merge anyway is only for checks that alone hold the merge, on a repository you administer.",
                );
            }
            if kind != Kind::AutoMerge {
                if s.mergeable.is_none() {
                    return no(if s.local {
                        "Anvil has not confirmed this PR can merge. Refresh its status."
                    } else {
                        "Forgejo has not confirmed this PR can merge. Refresh its status."
                    });
                }
                return None;
            }
            if s.auto_merge_scheduled {
                return no("Auto-merge is already scheduled.");
            }
            if !s.checks_pending {
                return no("No checks are running: merge it now instead.");
            }
            None
        }
        Kind::CancelAutoMerge => {
            if !s.auto_merge_scheduled {
                return no("No auto-merge is scheduled.");
            }
            (!s.can_write).then(|| "You need write permission to cancel auto-merge.".into())
        }
        Kind::UpdateMerge | Kind::UpdateRebase => {
            if !open {
                return no("Only open PRs can update their branch.");
            }
            if s.mergeable == Some(false) {
                return no(if s.local {
                    "Resolve merge conflicts in Git before updating this branch."
                } else {
                    "Resolve merge conflicts locally or on Forgejo before updating this branch."
                });
            }
            (!own).then(|| {
                "Only the PR author or someone with write permission can update its branch.".into()
            })
        }
        Kind::MarkReady | Kind::ConvertDraft => {
            if !open {
                return no("Only open PRs can change draft status.");
            }
            if !own {
                return no(
                    "Only the PR author or someone with write permission can change draft status.",
                );
            }
            if s.draft != (kind == Kind::MarkReady) {
                return no(if s.draft {
                    "This PR is already a draft."
                } else {
                    "This PR is already ready for review."
                });
            }
            None
        }
        Kind::Close => {
            if !open {
                return gone(" already");
            }
            (!own).then(|| {
                "Only the PR author or someone with write permission can close this PR.".into()
            })
        }
        Kind::Reopen => match s.lifecycle {
            Lifecycle::Merged => no("A merged PR cannot be reopened."),
            Lifecycle::Open => no("This PR is already open."),
            Lifecycle::Closed if s.head_branch_exists == Some(false) => no(if s.local {
                "Its branch is deleted. Restore the branch in Git first."
            } else {
                "Its branch is deleted. Restore the branch on Forgejo first."
            }),
            Lifecycle::Closed => (!own).then(|| {
                "Only the PR author or someone with write permission can reopen this PR.".into()
            }),
        },
        Kind::DeleteBranch => {
            if open {
                return no("Merge or close this PR before deleting its branch.");
            }
            if s.cross_repository {
                return no("The branch is in another repository.");
            }
            match s.head_branch_exists {
                None => return no("Refresh this PR to check its branch."),
                Some(false) => return no("The branch is already deleted."),
                Some(true) => {}
            }
            if s.head_is_default {
                return no("This is its repository's default branch.");
            }
            (!s.can_write).then(|| "You need write permission to the branch's repository.".into())
        }
    }
}

/// A merge style Forgejo takes (`Do`), with its button text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Method {
    pub id: &'static str,
    pub label: &'static str,
}

const METHODS: [(&str, &str, &str); 5] = [
    ("merge", "allow_merge_commits", "Create a merge commit"),
    ("rebase", "allow_rebase", "Rebase and merge"),
    (
        "rebase-merge",
        "allow_rebase_explicit",
        "Rebase and create a merge commit",
    ),
    ("squash", "allow_squash_merge", "Squash and merge"),
    (
        "fast-forward-only",
        "allow_fast_forward_only_merge",
        "Fast-forward only",
    ),
];

/// The styles a repository (Forgejo's `Repository` JSON) allows, its default first.
pub fn methods(repo: &Value) -> Vec<Method> {
    let default = repo["default_merge_style"].as_str().unwrap_or("merge");
    let mut out: Vec<Method> = METHODS
        .iter()
        .filter(|(_, flag, _)| repo[*flag].as_bool() == Some(true))
        .map(|(id, _, label)| Method { id, label })
        .collect();
    out.sort_by_key(|m| m.id != default);
    out
}

const WIP: [&str; 2] = ["WIP:", "[WIP]"];

/// The title as a draft (`WIP: ` in front) or ready (its WIP prefix taken off), as Forgejo reads drafts.
pub fn wip_title(title: &str, draft: bool) -> String {
    let prefix = WIP.iter().find(|p| {
        title
            .get(..p.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(p))
    });
    match (prefix, draft) {
        (Some(_), true) | (None, false) => title.to_string(),
        (None, true) => format!("WIP: {title}"),
        // The prefix is ASCII, so its end is a char boundary.
        (Some(p), false) => title[p.len()..].trim_start().to_string(),
    }
}

/// Whether the timeline's last auto-merge event schedules one (Forgejo's issue timeline JSON).
pub fn auto_merge_scheduled(timeline: &[Value]) -> bool {
    timeline
        .iter()
        .filter_map(|e| e["type"].as_str())
        .rfind(|t| *t == "pull_scheduled_merge" || *t == "pull_cancel_scheduled_merge")
        == Some("pull_scheduled_merge")
}

/// Each reviewer's current verdict (the donor's `reviewerVerdicts`): the latest approval, change request or dismissal
/// wins over later comments; someone still requested without a decision is pending. `reviews` are Forgejo's
/// `PullReview` JSON.
pub fn reviewer_verdicts(reviews: &[Value], requested: &[String]) -> Vec<(String, &'static str)> {
    let mut sorted: Vec<&Value> = reviews
        .iter()
        .filter(|r| r["state"] != "PENDING" && r["state"] != "REQUEST_REVIEW")
        .collect();
    sorted.sort_by_key(|r| r["submitted_at"].as_str().unwrap_or_default().to_string());
    let mut out: Vec<(String, &'static str)> = vec![];
    for r in sorted {
        let Some(login) = r["user"]["login"].as_str() else {
            continue;
        };
        let verdict = if r["dismissed"] == true {
            "dismissed"
        } else {
            match r["state"].as_str() {
                Some("APPROVED") => "approved",
                Some("REQUEST_CHANGES") => "changes-requested",
                _ => "commented",
            }
        };
        match out.iter_mut().find(|(l, _)| l == login) {
            Some((_, current)) if verdict == "commented" && *current != "commented" => {}
            Some((_, current)) => *current = verdict,
            None => out.push((login.to_string(), verdict)),
        }
    }
    for login in requested {
        match out.iter_mut().find(|(l, _)| l == login) {
            Some((_, v)) if *v == "commented" => *v = "pending",
            Some(_) => {}
            None => out.push((login.clone(), "pending")),
        }
    }
    out
}

/// Who may edit reviewers, assignees, labels and the milestone: write permission, never on an archived repository.
/// Review requests need an open PR; labels and assignees do not.
pub fn people_blocked(s: &ActionState, field: &str, repo: &str) -> Option<String> {
    if s.archived {
        return Some("This repository is archived.".into());
    }
    if !s.can_write {
        return Some(format!("You need write access to {repo} to change this."));
    }
    (field == "reviewers" && s.lifecycle != Lifecycle::Open)
        .then(|| "Review requests need an open PR.".into())
}

/// Review requests to send: never the author or a bot (Forgejo refuses them), only those not already requested; and
/// requests to withdraw, only those that are requested.
pub fn reviewer_edit(
    requested: &[String],
    author: &str,
    add: &[String],
    remove: &[String],
) -> Result<(Vec<String>, Vec<String>), String> {
    if let Some(bad) = add
        .iter()
        .find(|l| same_login(Some(l), Some(author)) || is_automation(Some(l)))
    {
        return Err(format!("Forgejo does not take a review request for {bad}."));
    }
    let has = |l: &String| requested.iter().any(|r| same_login(Some(r), Some(l)));
    Ok((
        add.iter().filter(|l| !has(l)).cloned().collect(),
        remove.iter().filter(|l| has(l)).cloned().collect(),
    ))
}

/// Labels to add in one request and to remove one by one, by id: never a replace, so a label someone else added
/// meanwhile stays. A label the repository lacks is refused, never created.
pub fn label_edit(
    on_pr: &[i64],
    in_repo: &[(i64, String)],
    add: &[i64],
    remove: &[i64],
) -> Result<(Vec<i64>, Vec<i64>), String> {
    if let Some(id) = add.iter().find(|id| !in_repo.iter().any(|(r, _)| r == *id)) {
        return Err(format!(
            "This repository has no label {id}. Pick one from its list."
        ));
    }
    Ok((
        add.iter()
            .filter(|id| !on_pr.contains(id))
            .copied()
            .collect(),
        remove
            .iter()
            .filter(|id| on_pr.contains(id))
            .copied()
            .collect(),
    ))
}
