//! The point of contact merges a queued item's PR (goals/overnight-work, "merges PRs"): only once every gate Anvil
//! checks in code passes. The reader's setting is on, the reader didn't mark the item "I merge this one", the PR isn't
//! WIP, CI passed at its head, no important review finding waits for a verdict, and that head is the one the goal's last
//! group finished at (its review session read it). The merge itself is the PR page's (`PrWrite::Merge` through `PrActions`).
//! A Local PR goes through Local PRs' own gates, with "merges PRs" standing in for the reader's approval (and only
//! that), and its squash records the point of contact as the merger.

use sqlx::SqlitePool;

use crate::actors::AppError;
use crate::forge::Forges;
use crate::local::goals::Goals;
use crate::local::issues::{PrHome, StoredPr};
use crate::local::prs::{self, LocalPrs};
use crate::otp::Handle;
use crate::proto::anvil::v1 as pb;
use crate::review::pr::{GetChecks, PrActor};
use crate::review::pr_actions::{Op, PrActions};

/// What the goals actor's records say of a running item's PR.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub cwd: String,
    pub goal_id: String,
    pub number: u64,
    pub pr_url: String,
    pub reader_merges: bool,
    /// A group's review has an important finding with no verdict report.
    pub unanswered: bool,
    /// The head the goal's last closed group finished at: the one its review read. Empty while none closed.
    pub reviewed: String,
    /// Why it can't merge yet, when it goes into another group's branch.
    pub stacked: Option<String>,
    /// The pull requests stacked on it, lowest first: the head each finished at, and whether a finding is unanswered.
    pub above: Vec<(String, bool)>,
}

/// A PR every gate lets through.
#[derive(Clone, Debug)]
pub struct Ready {
    pub target: Target,
    pub repo: String,
    pub head: String,
    /// The repository's first allowed merge style.
    pub method: String,
    pub home: PrHome,
}

/// What `always sync` did after a Local merge: each remote's push. `None` on Forgejo, or when the repository isn't
/// marked "always sync".
pub type Synced = Option<Vec<(String, Result<(), String>)>>;

/// Every gate, in order; the first that holds the merge says why.
pub async fn check(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goals: &Goals,
    pr: &Handle<PrActor>,
    local_prs: &Handle<LocalPrs>,
    issue_id: &str,
) -> Result<Ready, AppError> {
    let refuse = |why: &str| Err(AppError::Precondition(format!("Not merged: {why}.")));
    if !crate::actors::contact(pool)
        .await?
        .is_some_and(|c| c.merges)
    {
        return refuse("\"merges PRs\" is off in Settings › Agents; the reader merges");
    }
    let target = goals.merge_target(issue_id).await?;
    if target.reader_merges {
        return refuse("the reader marked it \"I merge this one\"");
    }
    if let Some(why) = &target.stacked {
        return Err(AppError::Precondition(format!("Not merged: {why}")));
    }
    if target.unanswered {
        return refuse("an important review finding has no verdict yet");
    }
    let (home, number) = match crate::local::issues::stored_pr(forges, &target.pr_url).await? {
        StoredPr::Found(home, n) => (home, n),
        StoredPr::SignedOut => return refuse("its PR is on Forgejo: sign in to Forgejo first"),
    };
    let repo = match home {
        PrHome::Forgejo(repo) => repo,
        PrHome::Local(path) => return check_local(local_prs, target, path, number).await,
    };
    let down = |e| AppError::Precondition(format!("Anvil's PR server: {e:?}"));
    let now = pr
        .send(PrActions {
            repo: repo.clone(),
            number: target.number,
            op: Op::Get,
        })
        .await
        .map_err(down)??;
    if now.state != "open" {
        return refuse(&format!("the PR is {}", now.state));
    }
    if now.draft || anvil_core::pr::actions::wip_title(&now.title, false) != now.title {
        return refuse("the PR is WIP");
    }
    let checks = pr
        .send(GetChecks {
            repo: repo.clone(),
            number: target.number,
            sha: now.head_sha.clone(),
        })
        .await
        .map_err(down)??;
    if checks.attention > 0 {
        return refuse("CI is red at its head");
    }
    // A skipped run (a `WIP:` title's) is not a pass.
    if checks.running > 0 || !checks.checks.iter().any(|c| c.group == "passed") {
        return refuse("CI hasn't passed at its head yet");
    }
    let read = match target.reviewed == now.head_sha {
        true => &[][..],
        false => with_above(&target, &now.head_branch, &now.head_sha).await?,
    };
    if read.iter().any(|(_, unanswered)| *unanswered) {
        return refuse("an important review finding has no verdict yet");
    }
    if target.reviewed != now.head_sha && read.is_empty() {
        return refuse(
            "its head isn't the one the goal's last group finished at, which its review read",
        );
    }
    let method = now
        .methods
        .first()
        .map(|m| m.id.clone())
        .unwrap_or_default();
    Ok(Ready {
        target,
        repo: repo.clone(),
        head: now.head_sha,
        method,
        home: PrHome::Forgejo(repo),
    })
}

/// The pull requests above that were merged into this one's branch, when that is all its new head holds: the same files as
/// the last of them finished at, which its review read. Else none.
async fn with_above<'a>(
    target: &'a Target,
    branch: &str,
    head: &str,
) -> Result<&'a [(String, bool)], AppError> {
    if target.above.is_empty() {
        return Ok(&[]);
    }
    let from = format!("refs/heads/{branch}");
    // No remote-tracking branch moves: the sync reads those.
    let fetch = ["fetch", "-q", "--no-tags", "--refmap=", "origin", &from];
    crate::local::git(&target.cwd, &fetch).await?;
    let tree = async |sha: &str| {
        crate::local::git_text(&target.cwd, &["rev-parse", &format!("{sha}^{{tree}}")]).await
    };
    let now = tree(head).await?;
    for (i, (finished, _)) in target.above.iter().enumerate() {
        if tree(finished).await? == now {
            return Ok(&target.above[..=i]);
        }
    }
    Ok(&[])
}

/// A Local PR's gates, as Local PRs check them for the point of contact (every gate but the reader's approval), then
/// the head its review read.
async fn check_local(
    local_prs: &Handle<LocalPrs>,
    target: Target,
    path: String,
    number: u64,
) -> Result<Ready, AppError> {
    let gates = local_prs
        .send(prs::Gates {
            repo: path.clone(),
            number,
            contact_merges: true,
        })
        .await
        .map_err(prs::down)??;
    if let Some(why) = anvil_core::local::pr::refusal(&gates) {
        return Err(AppError::Precondition(why));
    }
    let pr = local_prs
        .send(prs::Get {
            repo: path.clone(),
            number,
        })
        .await
        .map_err(prs::down)??;
    let head = prs::branch_sha(&pr.repo, &pr.head).await?;
    if target.reviewed != head {
        return Err(AppError::Precondition(
            "Not merged: its head isn't the one the goal's last group finished at, which its review read.".into(),
        ));
    }
    let home = PrHome::Local(path);
    Ok(Ready {
        target,
        repo: home.key(),
        head,
        method: "squash".into(),
        home,
    })
}

/// Merges a PR `check` let through, at the head it checked: on Local, what "always sync" pushed.
pub async fn merge(
    pr: &Handle<PrActor>,
    local_prs: &Handle<LocalPrs>,
    ready: &Ready,
) -> Result<Synced, AppError> {
    if let PrHome::Local(path) = &ready.home {
        let merged = local_prs
            .send(prs::Merge {
                repo: path.clone(),
                number: ready.target.number,
                head_sha: ready.head.clone(),
                title: String::new(),
                message: String::new(),
                contact_merges: true,
                skip_checks: None,
            })
            .await
            .map_err(prs::down)??;
        return Ok(merged.synced);
    }
    let after = pr
        .send(PrActions {
            repo: ready.repo.clone(),
            number: ready.target.number,
            op: Op::Run(pb::RunPrActionRequest {
                kind: "merge".into(),
                head_sha: ready.head.clone(),
                method: ready.method.clone(),
                ..Default::default()
            }),
        })
        .await
        .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??;
    if after.state != "merged" {
        return Err(AppError::Precondition(format!(
            "Forgejo did not merge #{}: it is {}.",
            ready.target.number, after.state
        )));
    }
    Ok(None)
}
