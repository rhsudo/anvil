//! Start work (an issue worked by hand): a worktree on a new branch named from the issue's key, a shell there, and the
//! issue in progress. No model runs. Owns no table: the branch is recorded through the Issues actor (`issue::Started`).

use std::path::Path;

use anvil_core::local::issue::State;

use super::{Issues, issue};
use crate::actors::AppError;
use crate::local::terminals::{Purpose, StartSession, Terminals};
use crate::proto::anvil::v1::Issue;

/// What Start work made: the issue after it, the shell session, the branch and the worktree.
pub struct Started {
    pub issue: Issue,
    pub session_id: String,
    pub branch: String,
    pub worktree: String,
}

/// The branch Start work makes for an issue: its keys' prefix and its title's slug, or `issue-<id8>-<slug>` with no key.
pub fn branch_name(i: &Issue) -> String {
    let slug = crate::local::goals::slugify(&i.title);
    match crate::itsaplan::mirror::branch_prefix(&i.key, &i.itsaplan_key) {
        p if p.is_empty() => format!("issue-{}-{slug}", &i.id[..i.id.len().min(8)]),
        p => format!("{p}{slug}"),
    }
}

/// Starts work on issue `id`: in `<data>/worktrees/issues/<id>/<repo>`, on its branch from the default branch (or the
/// branch and worktree it was started with before), with an ordinary shell there. The issue moves in progress.
pub async fn start_work(
    issues: &Issues,
    terminals: &Terminals,
    data: &Path,
    id: &str,
) -> Result<Started, AppError> {
    let got = issues.get(id).await?;
    let i = got.issue.into_option().unwrap_or_default();
    if !matches!(
        State::parse(&i.state),
        Some(State::Open | State::InProgress)
    ) {
        return Err(AppError::Precondition(
            "Only a saved issue that is open or in progress can be started.".into(),
        ));
    }
    let (main, branch, worktree) = match issues.started_branch(id).await? {
        Some(found) => found,
        None => {
            let main = crate::local::prs::main_checkout(&i.cwd).await?;
            let branch = branch_name(&i);
            let repo = Path::new(&main)
                .file_name()
                .map_or_else(|| "repo".into(), |n| n.to_string_lossy().into_owned());
            let path = data.join("worktrees").join("issues").join(id).join(repo);
            let path_s = path.to_string_lossy().into_owned();
            // This issue's own worktree on its branch, left unrecorded by a start that failed after making it: reused.
            if crate::local::prs::branch_sha(&main, &branch).await.is_ok()
                && !own_worktree(&path_s, &branch).await
            {
                return Err(AppError::Precondition(format!(
                    "The branch {branch} exists already: rename or delete it to start work here."
                )));
            }
            (main, branch, path_s)
        }
    };
    let path = Path::new(&worktree);
    if !path.is_dir() {
        if crate::local::prs::branch_sha(&main, &branch).await.is_ok() {
            // Started before, its worktree since removed: the branch gets a worktree again.
            crate::local::git(&main, &["worktree", "prune"]).await?;
            crate::local::git(&main, &["worktree", "add", "--quiet", &worktree, &branch]).await?;
        } else {
            let base = crate::local::local_default_branch(&main).await?;
            crate::local::goals::add_worktree(&main, path, &branch, &base).await?;
        }
    }
    // Recorded before the shell starts: a failed shell leaves a start to retry, never an unrecorded branch.
    let issue = issues
        .started(issue::Started {
            id: id.to_owned(),
            repo_path: main,
            branch: branch.clone(),
            worktree: worktree.clone(),
        })
        .await?;
    let session = terminals
        .start_session(StartSession {
            kind: "shell".into(),
            cwd: worktree.clone(),
            prompt: String::new(),
            command: String::new(),
            model: String::new(),
            size: (0, 0),
            purpose: Purpose::Ordinary,
            driver: crate::local::terminals::Driver::Steered,
            issue_type: String::new(),
            resume: String::new(),
        })
        .await?;
    Ok(Started {
        issue,
        session_id: session.id,
        branch,
        worktree,
    })
}

/// Whether `path` is a worktree with `branch` checked out.
async fn own_worktree(path: &str, branch: &str) -> bool {
    Path::new(path).is_dir()
        && crate::local::git_text(path, &["branch", "--show-current"])
            .await
            .is_ok_and(|b| b.trim() == branch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_is_named_from_the_issues_keys_else_its_id() {
        let issue = |key: &str, itsaplan_key: &str| Issue {
            id: "0123456789abcdef".into(),
            title: "Fix the slow Queue!".into(),
            key: key.into(),
            itsaplan_key: itsaplan_key.into(),
            ..Default::default()
        };
        assert_eq!(
            branch_name(&issue("ANVI-3", "")),
            "ANVI-3-fix-the-slow-queue"
        );
        assert_eq!(branch_name(&issue("", "AP-9")), "AP-9-fix-the-slow-queue");
        assert_eq!(
            branch_name(&issue("ANVI-3", "AP-9")),
            "ANVI-3/AP-9-fix-the-slow-queue"
        );
        assert_eq!(
            branch_name(&issue("", "")),
            "issue-01234567-fix-the-slow-queue"
        );
    }
}
