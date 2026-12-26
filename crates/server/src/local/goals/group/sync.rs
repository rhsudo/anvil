//! The branches above a merged pull request, brought up to date. A plain merge of the default branch would conflict
//! wherever two groups changed the same line, since a squash shares no history with the branch it came from. So each step
//! is made with Git's plumbing, and a branch moves only once all of its own steps are clean.

use crate::actors::AppError;
use crate::local::prs::{advance, branch_sha};
use crate::local::{git, git_text, merge_tree};

/// A pull request that merged: its merge's commit on the branch it went into, and the head it merged at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Landed {
    pub commit: String,
    pub head: String,
}

/// Where the sync stopped: `branch` conflicts with `with`, so it and the ones above it are as they were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub branch: String,
    pub with: String,
}

async fn contains(repo: &str, tip: &str, commit: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", commit, tip])
        .await
        .is_ok()
}

async fn commit(
    repo: &str,
    tree: &str,
    parents: [&str; 2],
    message: &str,
) -> Result<String, AppError> {
    let [ours, theirs] = parents;
    let args = ["commit-tree", tree, "-p", ours, "-p", theirs, "-m", message];
    git_text(repo, &args).await
}

/// `tip` with `theirs` merged: the new tip, or `None` on a conflict.
async fn merged(
    repo: &str,
    tip: &str,
    theirs: &str,
    message: &str,
) -> Result<Option<String>, AppError> {
    if contains(repo, tip, theirs).await {
        return Ok(Some(tip.to_owned()));
    }
    match merge_tree(repo, tip, theirs).await? {
        Some(tree) => commit(repo, &tree, [tip, theirs], message).await.map(Some),
        None => Ok(None),
    }
}

/// `tip`, cut from the branch that `landed`, with that merge taken in: the new tip, or the commit it conflicts with.
async fn take(repo: &str, tip: &str, landed: &Landed) -> Result<Result<String, String>, AppError> {
    if contains(repo, tip, &landed.commit).await {
        return Ok(Ok(tip.to_owned()));
    }
    let before = git_text(repo, &["rev-parse", &format!("{}^1", landed.commit)]).await?;
    let Some(tip) = merged(
        repo,
        tip,
        &before,
        "Merge what the default branch had before",
    )
    .await?
    else {
        return Ok(Err(before));
    };
    // What this branch has of the merged one. When the merge holds exactly that, this branch has it all already: it is
    // recorded as merged with the tree unchanged.
    let shared = git_text(repo, &["merge-base", &landed.head, &tip]).await;
    if let Ok(shared) = shared
        && let Some(tree) = merge_tree(repo, &before, &shared).await?
        && tree == git_text(repo, &["rev-parse", &format!("{}^{{tree}}", landed.commit)]).await?
    {
        let ours = git_text(repo, &["rev-parse", &format!("{tip}^{{tree}}")]).await?;
        let message = "Record the merge of the pull request below";
        return Ok(Ok(
            commit(repo, &ours, [&tip, &landed.commit], message).await?
        ));
    }
    let message = "Merge the pull request below as it landed";
    Ok(merged(repo, &tip, &landed.commit, message)
        .await?
        .ok_or_else(|| landed.commit.clone()))
}

/// Brings `branches`, oldest first and each cut from the one before, up to date after the one below the first `landed`
/// (`None`: only with one another). Every branch moves on its own, so a run cut short is completed by the next.
pub async fn sync(
    repo: &str,
    landed: Option<&Landed>,
    branches: &[String],
) -> Result<Option<Stop>, AppError> {
    let mut below: Option<String> = None;
    for branch in branches {
        let tip = branch_sha(repo, branch).await?;
        let next = match (&below, landed) {
            (Some(below), _) => merged(repo, &tip, below, "Merge the branch below")
                .await?
                .ok_or_else(|| below.clone()),
            (None, Some(landed)) => take(repo, &tip, landed).await?,
            (None, None) => Ok(tip.clone()),
        };
        let next = match next {
            Ok(next) => next,
            Err(with) => {
                return Ok(Some(Stop {
                    branch: branch.clone(),
                    with,
                }));
            }
        };
        if next != tip {
            advance(repo, branch, (&tip, &next), "anvil: sync after a merge").await?;
        }
        below = Some(next);
    }
    Ok(None)
}
