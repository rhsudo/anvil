//! `LocalPrs`: the one owner of Local PRs (issue ea8ea532, "The Local forge"). A Local PR is a head branch and a base
//! branch in a repository's main checkout, with a title, a description, a state and its reviews, in Anvil's database
//! only: nothing is written to the repository but the merge itself. The Local forge (`forge/local.rs`) asks it.

use serde_json::Value;
use sqlx::SqlitePool;

use anvil_core::local::changes::valid_ref_name;
use anvil_core::local::pr::{Gate, GateInput, GateKind, LocalPrState, MergedBy, gates, refusal};
use anvil_core::pr::review_write::ReviewEvent;

use crate::actors::AppError;
use crate::local::checks::{self, AtHead, LocalChecks, Unwatch, Watch};
use crate::local::goals::Goals;
use crate::local::issues::Issues;
use crate::local::notify::Notify;
use crate::otp::{Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::review::queue::{QueueActor, Resync};
use crate::{casts, requests};

/// One Local PR as its table holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPr {
    /// The repository's main checkout.
    pub repo: String,
    pub number: u64,
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub state: LocalPrState,
    /// The squash commit, once merged.
    pub merged_sha: String,
    pub merged_ms: i64,
    /// Who merged it, once merged.
    pub merged_by: Option<MergedBy>,
    /// The checks the reader merged it past and why, as markdown; empty when they had passed.
    pub skipped_checks: String,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// A review posted on a Local PR.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredReview {
    pub id: i64,
    pub event: ReviewEvent,
    pub body: String,
    /// The planned code comments (`[{path, line, side, body}]`).
    pub comments: Value,
    pub head_sha: String,
    pub at_ms: i64,
}

/// Opens a PR from `head` into `base` in the repository at `repo` (any folder of it): the PR as kept, its `repo` the
/// main checkout.
pub struct Create {
    pub repo: String,
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
}
pub struct Get {
    pub repo: String,
    pub number: u64,
}
/// The PRs of one repository, or of every one; only the open ones with `open`.
pub struct List {
    pub repo: Option<String>,
    pub open: bool,
}
/// Changes the title, the description or the base, whichever is set.
pub struct Edit {
    pub repo: String,
    pub number: u64,
    pub title: Option<String>,
    pub body: Option<String>,
    /// A branch of the repository; refused once merged.
    pub base: Option<String>,
}
/// Closes or reopens. Merged is the merge's alone.
pub struct SetState {
    pub repo: String,
    pub number: u64,
    pub state: LocalPrState,
}
/// Keeps a review: its id.
pub struct AddReview {
    pub repo: String,
    pub number: u64,
    pub event: ReviewEvent,
    pub body: String,
    pub comments: Value,
    pub head_sha: String,
}
/// A PR's reviews, oldest first.
pub struct Reviews {
    pub repo: String,
    pub number: u64,
}

/// A merge done: the squash commit, and how "always sync" went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub sha: String,
    /// `None` when the repository is not marked "always sync"; otherwise each remote's push, `Err` with Git's words.
    pub synced: Option<Vec<(String, Result<(), String>)>>,
}

/// Squash-merges the PR into its base, at `head_sha` when it is set: the squash commit. The message is `title`, a blank
/// line and `message`; empty, the PR's own.
pub struct Merge {
    pub repo: String,
    pub number: u64,
    pub head_sha: String,
    pub title: String,
    pub message: String,
    /// The point of contact merges, with "merges PRs" on: it stands in for the reader's approval, and is recorded.
    pub contact_merges: bool,
    /// The reader merges past the checks gate, and only that one: why, kept on the PR. Never the point of contact's.
    pub skip_checks: Option<String>,
}

/// Marks a repository (its main checkout) "always sync", or not.
pub struct SetAlwaysSync {
    pub repo: String,
    pub always: bool,
}
/// The repositories marked "always sync".
pub struct AlwaysSynced;

/// Pushes what Always sync would (the default branch, every open PR's base and head, the bases that failed before) to
/// `remotes` (empty: every remote), on request: each remote's result, `Err` with Git's words.
pub struct Push {
    pub repo: String,
    pub remotes: Vec<String>,
}

/// A base branch the last push didn't get to a remote, and Git's words for why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedPush {
    pub remote: String,
    pub base: String,
    pub why: String,
}

/// The repository's failed pushes, to the remotes it still has.
pub struct FailedPushes {
    pub repo: String,
}

/// A push to one remote is over: the bases that are there now, and those that aren't. Sent by `push_all` only.
pub struct Pushed {
    repo: String,
    remote: String,
    arrived: Vec<String>,
    missed: Vec<String>,
    why: String,
}

/// The gates a merge would meet now, in order; the point of contact's merge with `contact_merges`.
pub struct Gates {
    pub repo: String,
    pub number: u64,
    pub contact_merges: bool,
}

/// `Gates`' second half, on the loop. Sent by `Gates` only.
pub struct GatesAt {
    repo: String,
    number: u64,
    unanswered: bool,
    contact_merges: bool,
}

/// The merge's second half, on the loop, with what Goals said of the head's findings. Sent by `Merge` only.
pub struct Squash {
    merge: Merge,
    unanswered: bool,
}

pub mod msg {
    use super::*;
    requests!(LocalPrs, Call {
        Create => Result<LocalPr, AppError>;
        Get => Result<LocalPr, AppError>;
        List => Result<Vec<LocalPr>, AppError>;
        Edit => Result<(), AppError>;
        SetState => Result<(), AppError>;
        AddReview => Result<i64, AppError>;
        Reviews => Result<Vec<StoredReview>, AppError>;
        Merge => Result<Merged, AppError>, timeout = INFINITY;
        Squash => Result<String, AppError>, timeout = INFINITY;
        SetAlwaysSync => Result<(), AppError>;
        AlwaysSynced => Result<Vec<String>, AppError>;
        Push => Result<Vec<(String, Result<(), String>)>, AppError>, timeout = INFINITY;
        FailedPushes => Result<Vec<FailedPush>, AppError>;
        Pushed => Result<(), AppError>;
        Gates => Result<Vec<Gate>, AppError>, timeout = INFINITY;
        GatesAt => Result<Vec<Gate>, AppError>, timeout = INFINITY;
    });
    casts!(LocalPrs, Cast {});
}

pub struct LocalPrs {
    pool: SqlitePool,
    /// The merge's findings gate.
    goals: Goals,
    queue: Handle<QueueActor>,
    /// The checks gate's answer, and the runs of each open PR's head.
    checks: Handle<LocalChecks>,
    /// A PR from a Start work branch links itself to its issue; a merge closes the issues it was linked to.
    issues: Issues,
    /// The PR watcher, which records a goal PR's merge: it looks at once after one.
    notify: Notify,
}

impl GenServer for LocalPrs {
    type Args = (
        SqlitePool,
        Goals,
        Handle<QueueActor>,
        Handle<LocalChecks>,
        Issues,
        Notify,
    );
    type Call = msg::Call;
    type Cast = msg::Cast;
    type Info = ();

    async fn init(
        (pool, goals, queue, checks, issues, notify): Self::Args,
        _: &Ctx<Self>,
    ) -> Result<Self, String> {
        let me = Self {
            pool,
            goals,
            queue,
            checks,
            issues,
            notify,
        };
        // Started before this actor: it runs again what a restart interrupted.
        for pr in me.list(None, true).await.map_err(|e| format!("{e:?}"))? {
            // Its record can be lost after Git moved the base (a power cut). The queue's first sync reads it, and the
            // PR watcher's first look closes its group and issues.
            match lost_squash(&pr).await {
                Some((sha, at)) => me
                    .record_merge(&pr, (&sha, at), "", "")
                    .await
                    .map_err(|e| format!("{e:?}"))?,
                None => me.watch(&pr),
            }
        }
        Ok(me)
    }
}

/// The calls' failure when the actor is down.
pub fn down(e: crate::otp::CallError) -> AppError {
    AppError::Precondition(format!("Anvil's Local PRs are unavailable: {e}"))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The main checkout of the repository `path` is in: the first worktree Git lists.
pub(crate) async fn main_checkout(path: &str) -> Result<String, AppError> {
    let top = crate::local::top_level(path).await?;
    let list = crate::local::git_text(&top, &["worktree", "list", "--porcelain"]).await?;
    Ok(list
        .lines()
        .find_map(|l| l.strip_prefix("worktree "))
        .map(str::to_owned)
        .unwrap_or(top))
}

/// A local branch's commit, or why there is none.
pub(crate) async fn branch_sha(repo: &str, branch: &str) -> Result<String, AppError> {
    if !valid_ref_name(branch) {
        return Err(AppError::Invalid(format!("{branch} is not a branch name.")));
    }
    crate::local::commit_of(repo, &format!("refs/heads/{branch}"))
        .await
        .ok_or_else(|| AppError::Invalid(format!("There is no branch {branch} here.")))
}

type Row = (
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    i64,
    String,
    String,
);
const COLUMNS: &str = "repo_path, number, head, base, title, body, state, merged_sha, merged_ms, created_ms, updated_ms, merged_by, skipped_checks";

fn pr_of(r: Row) -> LocalPr {
    LocalPr {
        repo: r.0,
        number: u64::try_from(r.1).unwrap_or_default(),
        head: r.2,
        base: r.3,
        title: r.4,
        body: r.5,
        // The table holds only what `as_str` wrote.
        state: LocalPrState::parse(&r.6).unwrap_or(LocalPrState::Closed),
        merged_sha: r.7,
        merged_ms: r.8,
        created_ms: r.9,
        updated_ms: r.10,
        merged_by: MergedBy::parse(&r.11),
        skipped_checks: r.12,
    }
}

impl LocalPrs {
    async fn get(&self, repo: &str, number: u64) -> Result<LocalPr, AppError> {
        let row: Option<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM local_prs WHERE repo_path = ? AND number = ?"
        ))
        .bind(repo)
        .bind(number as i64)
        .fetch_optional(&self.pool)
        .await?;
        row.map(pr_of)
            .ok_or_else(|| AppError::Invalid(format!("There is no local PR #{number} here.")))
    }

    /// Another open PR from `head` in `repo`, other than `number`.
    async fn open_on(&self, repo: &str, head: &str, number: u64) -> Result<Option<u64>, AppError> {
        let n: Option<i64> = sqlx::query_scalar(
            "SELECT number FROM local_prs WHERE repo_path = ? AND head = ? AND state = 'open' AND number != ?",
        )
        .bind(repo)
        .bind(head)
        .bind(number as i64)
        .fetch_optional(&self.pool)
        .await?;
        Ok(n.map(|n| n as u64))
    }

    fn watch(&self, pr: &LocalPr) {
        let _ = self.checks.cast(Watch {
            repo: pr.repo.clone(),
            number: pr.number,
            head: pr.head.clone(),
            base: pr.base.clone(),
            title: pr.title.clone(),
        });
    }

    fn unwatch(&self, repo: &str, number: u64) {
        let _ = self.checks.cast(Unwatch {
            repo: repo.to_owned(),
            number,
        });
    }

    /// The queue lists open Local PRs: it reads them again after each change.
    fn changed(&self) {
        let _ = self.queue.cast(Resync);
    }

    async fn create(&self, c: Create) -> Result<LocalPr, AppError> {
        let title = c.title.trim();
        if title.is_empty() {
            return Err(AppError::Invalid("Give the PR a title.".into()));
        }
        if c.head == c.base {
            return Err(AppError::Invalid(
                "The head and the base are the same branch.".into(),
            ));
        }
        let repo = main_checkout(&c.repo).await?;
        branch_sha(&repo, &c.head).await?;
        branch_sha(&repo, &c.base).await?;
        if let Some(n) = self.open_on(&repo, &c.head, 0).await? {
            return Err(AppError::Precondition(format!(
                "Local PR #{n} is already open from {}.",
                c.head
            )));
        }
        let now = now_ms();
        let mut tx = crate::begin(&self.pool).await?;
        let number: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM local_prs WHERE repo_path = ?",
        )
        .bind(&repo)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO local_prs (repo_path, number, head, base, title, body, state, created_ms, updated_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&repo)
        .bind(number)
        .bind(&c.head)
        .bind(&c.base)
        .bind(title)
        .bind(&c.body)
        .bind(LocalPrState::Open.as_str())
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.changed();
        let pr = self.get(&repo, number as u64).await?;
        self.watch(&pr);
        Ok(pr)
    }

    async fn list(&self, repo: Option<String>, open: bool) -> Result<Vec<LocalPr>, AppError> {
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM local_prs WHERE (?1 IS NULL OR repo_path = ?1) AND (?2 = 0 OR state = 'open') \
             ORDER BY repo_path, number"
        ))
        .bind(repo)
        .bind(open)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(pr_of).collect())
    }

    async fn edit(&self, e: Edit) -> Result<(), AppError> {
        let pr = self.get(&e.repo, e.number).await?;
        if let Some(base) = &e.base {
            if pr.state == LocalPrState::Merged {
                return Err(AppError::Precondition(format!(
                    "Local PR #{} is merged: its base stays.",
                    pr.number
                )));
            }
            if *base == pr.head {
                return Err(AppError::Invalid(
                    "The head and the base are the same branch.".into(),
                ));
            }
            branch_sha(&pr.repo, base).await?;
        }
        if e.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
            return Err(AppError::Invalid("Give the PR a title.".into()));
        }
        sqlx::query(
            "UPDATE local_prs SET title = COALESCE(?, title), body = COALESCE(?, body), \
             base = COALESCE(?, base), updated_ms = MAX(updated_ms + 1, ?) \
             WHERE repo_path = ? AND number = ?",
        )
        .bind(e.title.as_deref().map(str::trim))
        .bind(e.body)
        .bind(e.base)
        .bind(now_ms())
        .bind(&e.repo)
        .bind(e.number as i64)
        .execute(&self.pool)
        .await?;
        self.changed();
        // The checks learn the new title at once: taking `WIP:` off runs them.
        let pr = self.get(&e.repo, e.number).await?;
        if pr.state == LocalPrState::Open {
            self.watch(&pr);
        }
        Ok(())
    }

    async fn set_state(&self, s: SetState) -> Result<(), AppError> {
        let pr = self.get(&s.repo, s.number).await?;
        match (pr.state, s.state) {
            (_, LocalPrState::Merged) => {
                return Err(AppError::Invalid("Only a merge marks a PR merged.".into()));
            }
            (LocalPrState::Merged, _) => {
                return Err(AppError::Precondition(format!(
                    "Local PR #{} is merged.",
                    s.number
                )));
            }
            (from, to) if from == to => return Ok(()),
            (_, LocalPrState::Open) => {
                if let Some(n) = self.open_on(&pr.repo, &pr.head, pr.number).await? {
                    return Err(AppError::Precondition(format!(
                        "Local PR #{n} is already open from {}.",
                        pr.head
                    )));
                }
            }
            _ => {}
        }
        sqlx::query(
            "UPDATE local_prs SET state = ?, updated_ms = MAX(updated_ms + 1, ?) WHERE repo_path = ? AND number = ?",
        )
        .bind(s.state.as_str())
        .bind(now_ms())
        .bind(&s.repo)
        .bind(s.number as i64)
        .execute(&self.pool)
        .await?;
        self.changed();
        match s.state {
            LocalPrState::Open => self.watch(&pr),
            _ => self.unwatch(&pr.repo, pr.number),
        }
        Ok(())
    }

    async fn add_review(&self, r: AddReview) -> Result<i64, AppError> {
        let pr = self.get(&r.repo, r.number).await?;
        if pr.state != LocalPrState::Open {
            return Err(AppError::Precondition(
                "This PR is no longer open for review.".into(),
            ));
        }
        let id = sqlx::query(
            "INSERT INTO local_pr_reviews (repo_path, number, event, body, comments, head_sha, at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&r.repo)
        .bind(r.number as i64)
        .bind(r.event.forgejo())
        .bind(&r.body)
        .bind(r.comments.to_string())
        .bind(&r.head_sha)
        .bind(now_ms())
        .execute(&self.pool)
        .await?
        .last_insert_rowid();
        // A review updates the PR, as on Forgejo: what is cached by its update time is read again.
        sqlx::query(
            "UPDATE local_prs SET updated_ms = MAX(updated_ms + 1, ?) WHERE repo_path = ? AND number = ?",
        )
        .bind(now_ms())
        .bind(&r.repo)
        .bind(r.number as i64)
        .execute(&self.pool)
        .await?;
        self.changed();
        Ok(id)
    }

    async fn reviews(&self, repo: &str, number: u64) -> Result<Vec<StoredReview>, AppError> {
        let rows: Vec<(i64, String, String, String, String, i64)> = sqlx::query_as(
            "SELECT id, event, body, comments, head_sha, at_ms FROM local_pr_reviews \
             WHERE repo_path = ? AND number = ? ORDER BY id",
        )
        .bind(repo)
        .bind(number as i64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, event, body, comments, head_sha, at_ms)| {
                Some(StoredReview {
                    id,
                    event: ReviewEvent::from_forgejo(&event)?,
                    body,
                    comments: serde_json::from_str(&comments).unwrap_or(Value::Array(vec![])),
                    head_sha,
                    at_ms,
                })
            })
            .collect())
    }
}

impl LocalPrs {
    /// The gates at `head`, given what Goals said of its findings.
    async fn gates_now(
        &self,
        pr: &LocalPr,
        head: &str,
        unanswered: bool,
        contact_merges: bool,
    ) -> Result<Vec<Gate>, AppError> {
        let reviews: Vec<_> = self
            .reviews(&pr.repo, pr.number)
            .await?
            .into_iter()
            .map(|r| (r.event, r.head_sha))
            .collect();
        let checks = self
            .checks
            .send(AtHead {
                repo: pr.repo.clone(),
                sha: head.to_owned(),
            })
            .await
            .map_err(checks::down)??;
        Ok(gates(&GateInput {
            state: pr.state,
            title: &pr.title,
            reviews: &reviews,
            head_sha: head,
            unanswered,
            checks,
            contact_merges,
        }))
    }

    async fn merge(&self, m: Merge, unanswered: bool) -> Result<String, AppError> {
        let reason = m.skip_checks.as_deref().map(str::trim);
        if reason == Some("") {
            return Err(AppError::Invalid(
                "Not merged: say why it can merge without its checks.".into(),
            ));
        }
        let pr = self.get(&m.repo, m.number).await?;
        if pr.state != LocalPrState::Open {
            return Err(AppError::Precondition(format!(
                "Not merged: the PR is {}.",
                pr.state.as_str()
            )));
        }
        let head = branch_sha(&pr.repo, &pr.head).await?;
        if !m.head_sha.is_empty() && m.head_sha != head {
            return Err(AppError::Precondition(
                "Not merged: the head moved since it was loaded. Reload and look again.".into(),
            ));
        }
        let gates = self
            .gates_now(&pr, &head, unanswered, m.contact_merges)
            .await?;
        // The checks gate is the last: held first, it is the only one that holds.
        let skipped = match (gates.iter().find(|g| !g.passed), reason) {
            (Some(g), Some(why)) if g.kind == GateKind::Checks && !m.contact_merges => {
                format!("Merged without passing checks: {}.\n\n{why}", g.says)
            }
            _ => match refusal(&gates) {
                Some(why) => return Err(AppError::Precondition(why)),
                None => String::new(),
            },
        };
        let title = match m.title.trim() {
            "" => pr.title.clone(),
            t => t.to_owned(),
        };
        let message = match m.message.trim() {
            "" => pr.body.trim().to_owned(),
            t => t.to_owned(),
        };
        let (sha, at) = match lost_squash(&pr).await {
            Some(lost) => lost,
            None => (squash(&pr, &head, &title, &message).await?, now_ms()),
        };
        let by = match m.contact_merges {
            true => MergedBy::Contact,
            false => MergedBy::Reader,
        };
        self.record_merge(&pr, (&sha, at), by.as_str(), &skipped)
            .await?;
        self.changed();
        self.unwatch(&pr.repo, pr.number);
        Ok(sha)
    }

    /// Records the squash `sha`, made at `at`, by a `MergedBy`'s name (empty: not known).
    async fn record_merge(
        &self,
        pr: &LocalPr,
        (sha, at): (&str, i64),
        by: &str,
        skipped: &str,
    ) -> Result<(), AppError> {
        sqlx::query(
            "UPDATE local_prs SET state = ?, merged_sha = ?, merged_by = ?, skipped_checks = ?, merged_ms = ?, \
             updated_ms = MAX(updated_ms + 1, ?) WHERE repo_path = ? AND number = ?",
        )
        .bind(LocalPrState::Merged.as_str())
        .bind(sha)
        .bind(by)
        .bind(skipped)
        .bind(at)
        .bind(now_ms())
        .bind(&pr.repo)
        .bind(pr.number as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Git's refusal, as the merge's.
fn not_merged(e: AppError) -> AppError {
    match e {
        AppError::Precondition(s) | AppError::Invalid(s) => {
            AppError::Precondition(format!("Not merged: {s}"))
        }
        e => e,
    }
}

/// The worktree that has `branch` checked out, if any.
pub(crate) async fn checked_out(repo: &str, branch: &str) -> Result<Option<String>, AppError> {
    let list = crate::local::git_text(repo, &["worktree", "list", "--porcelain"]).await?;
    let want = format!("branch refs/heads/{branch}");
    let mut path = None;
    for line in list.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(p.to_owned());
        } else if line == want {
            return Ok(path);
        }
    }
    Ok(None)
}

/// Moves `branch` from `from` to `to`, a commit on top of it, with `reason` in its reflog. Checked out, it is
/// fast-forwarded in its worktree, which must be clean; otherwise the ref moves only if it still is at `from`
/// (compare-and-swap).
pub(crate) async fn advance(
    repo: &str,
    branch: &str,
    (from, to): (&str, &str),
    reason: &str,
) -> Result<(), AppError> {
    let git = crate::local::git_text;
    let Some(wt) = checked_out(repo, branch).await? else {
        let reference = format!("refs/heads/{branch}");
        git(repo, &["update-ref", "-m", reason, &reference, to, from]).await?;
        return Ok(());
    };
    let dirty = git(&wt, &["status", "--porcelain", "--untracked-files=no"]).await?;
    if !dirty.is_empty() {
        return Err(AppError::Precondition(format!(
            "{branch} is checked out in {wt} with uncommitted changes. Commit or stash them first."
        )));
    }
    let args = ["merge", "--ff-only", "--quiet", to];
    let out = crate::local::git_output_env(&wt, &args, &[("GIT_REFLOG_ACTION", reason)]).await?;
    if !out.status.success() {
        return Err(crate::local::git_failed(&args, &out.stderr));
    }
    Ok(())
}

/// What the base's reflog says of PR `number`'s squash: `lost_squash` finds it by this.
fn squash_reason(number: u64) -> String {
    format!("anvil: squash local PR #{number}")
}

/// The squash of an open PR whose merge record was lost, and its commit time (ms), from the base's reflog. None unless
/// it is still on the base, isn't older than the PR (a lost PR's number is given again) and has all of the head's work.
/// A head that is gone was deleted after its merge.
async fn lost_squash(pr: &LocalPr) -> Option<(String, i64)> {
    let base = format!("refs/heads/{}", pr.base);
    let log = ["log", "-g", "--format=%H %T %ct %gs", &base, "--"];
    let log = crate::local::git_text(&pr.repo, &log).await.ok()?;
    let reason = squash_reason(pr.number);
    // A fast-forward adds ": Fast-forward" to it.
    let (sha, tree, at) = log.lines().find_map(|l| {
        let mut parts = l.splitn(4, ' ');
        let (sha, tree, at, says) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let after = says.strip_prefix(&reason)?;
        (after.is_empty() || after.starts_with(':')).then_some((sha, tree, at))
    })?;
    let at = at.parse::<i64>().ok()? * 1000;
    // Git's times are whole seconds.
    if at + 999 < pr.created_ms {
        return None;
    }
    let on_base = ["merge-base", "--is-ancestor", sha, &base];
    crate::local::git(&pr.repo, &on_base).await.ok()?;
    let head = format!("refs/heads/{}", pr.head);
    if let Some(head) = crate::local::commit_of(&pr.repo, &head).await {
        let merged = crate::local::merge_tree(&pr.repo, &format!("{sha}^"), &head).await;
        if merged.ok()?? != tree {
            return None;
        }
    }
    Some((sha.to_owned(), at))
}

/// Squashes `head` (at `head_sha`) onto the PR's base with Git's plumbing, then moves the base: one commit whose
/// parent is the base and whose tree is the merge's. Nothing is touched when the two conflict, or when the base already
/// has it all.
async fn squash(
    pr: &LocalPr,
    head_sha: &str,
    title: &str,
    message: &str,
) -> Result<String, AppError> {
    let base = branch_sha(&pr.repo, &pr.base).await?;
    let tree = crate::local::merge_tree(&pr.repo, &base, head_sha)
        .await
        .map_err(not_merged)?;
    let Some(tree) = tree else {
        return Err(AppError::Precondition(format!(
            "Not merged: {} does not merge cleanly into {}. Merge {} into it and resolve the conflicts first.",
            pr.head, pr.base, pr.base
        )));
    };
    if crate::local::git_text(&pr.repo, &["rev-parse", &format!("{base}^{{tree}}")])
        .await
        .map_err(not_merged)?
        == tree
    {
        return Err(AppError::Precondition(format!(
            "Not merged: {} already has everything in {}. Close the PR instead.",
            pr.base, pr.head
        )));
    }
    let mut args = vec!["commit-tree", &tree, "-p", &base, "-m", title];
    if !message.is_empty() {
        args.extend(["-m", message]);
    }
    let commit = crate::local::git_text(&pr.repo, &args)
        .await
        .map_err(not_merged)?;
    let reason = squash_reason(pr.number);
    advance(&pr.repo, &pr.base, (&base, &commit), &reason)
        .await
        .map_err(not_merged)?;
    Ok(commit)
}

impl HandleCall<Merge> for LocalPrs {
    async fn handle_call(&mut self, m: Merge, me: &Ctx<Self>) -> Reply<Self, Merge> {
        // Goals is asked off the loop: a Goals handler that asks this actor must not wait on it. The squash re-reads
        // the PR and its head on the loop, so what Goals answered for is still what merges.
        let (me, goals, issues) = (me.handle(), self.goals.clone(), self.issues.clone());
        let notify = self.notify.clone();
        Reply::off(async move {
            let pr = me
                .send(Get {
                    repo: m.repo.clone(),
                    number: m.number,
                })
                .await
                .map_err(down)??;
            let unanswered = goals.unanswered(&pr.repo, &pr.head).await?;
            let sha = me
                .send(Squash {
                    merge: m,
                    unanswered,
                })
                .await
                .map_err(down)??;
            // The issues it was linked to close now, without their pages open. A failure leaves the merge.
            let key = crate::forge::local::repo_key(&pr.repo);
            if let Err(e) = issues.pr_merged(&key, pr.number as i64).await {
                eprintln!(
                    "anvil: closing the issues of Local PR #{}: {e:?}",
                    pr.number
                );
            }
            // Not on a close: the watcher records one for good, and the reader may reopen the PR.
            notify.look();
            // Off the loop too: a push waits on the network. A failed push leaves the merge as it is.
            let always = me.send(AlwaysSynced).await.map_err(down)??;
            let synced = match always.contains(&pr.repo) {
                false => None,
                true => {
                    let open = me
                        .send(List {
                            repo: Some(pr.repo.clone()),
                            open: true,
                        })
                        .await
                        .map_err(down)??;
                    let heads = open.into_iter().map(|p| p.head).collect();
                    Some(push_all(&me, &pr.repo, &[], vec![pr.base.clone()], heads).await?)
                }
            };
            Ok(Merged { sha, synced })
        })
    }
}

impl HandleCall<Push> for LocalPrs {
    async fn handle_call(&mut self, p: Push, me: &Ctx<Self>) -> Reply<Self, Push> {
        // Off the loop, as `Merge`'s push: it waits on the network.
        let me = me.handle();
        Reply::off(async move {
            let open = me
                .send(List {
                    repo: Some(p.repo.clone()),
                    open: true,
                })
                .await
                .map_err(down)??;
            let mut bases = vec![crate::local::local_default_branch(&p.repo).await?];
            let mut heads = vec![];
            for pr in open {
                bases.push(pr.base);
                heads.push(pr.head);
            }
            push_all(&me, &p.repo, &p.remotes, bases, heads).await
        })
    }
}

/// Pushes `bases`, the bases that failed before and `heads` to each of `only` (empty: every remote of the repository),
/// never forced: each remote's result. The actor keeps which bases didn't arrive.
async fn push_all(
    me: &Handle<LocalPrs>,
    repo: &str,
    only: &[String],
    mut bases: Vec<String>,
    heads: Vec<String>,
) -> Result<Vec<(String, Result<(), String>)>, AppError> {
    let all = crate::local::git_text(repo, &["remote"])
        .await
        .unwrap_or_default();
    let all: Vec<&str> = all.lines().filter(|r| !r.is_empty()).collect();
    if let Some(unknown) = only.iter().find(|r| !all.contains(&r.as_str())) {
        return Err(AppError::Invalid(format!(
            "This repository has no remote named {unknown}."
        )));
    }
    let remotes: Vec<&str> = match only.is_empty() {
        true => all,
        false => only.iter().map(String::as_str).collect(),
    };
    let failed = me
        .send(FailedPushes { repo: repo.into() })
        .await
        .map_err(down)??;
    bases.extend(failed.into_iter().map(|f| f.base));
    let mut seen = std::collections::HashSet::new();
    bases.retain(|b| seen.insert(b.clone()));
    // A branch deleted meanwhile would fail the whole push: only the ones still there go.
    let (mut refspecs, mut sent) = (vec![], vec![]);
    for b in bases
        .iter()
        .chain(heads.iter().filter(|h| !seen.contains(*h)))
    {
        if let Ok(sha) = branch_sha(repo, b).await {
            refspecs.push(format!("refs/heads/{b}:refs/heads/{b}"));
            sent.push((b, sha));
        }
    }
    let mut out = vec![];
    for remote in remotes {
        let mut args = vec!["push", "--quiet", remote];
        args.extend(refspecs.iter().map(String::as_str));
        let pushed = crate::local::git(repo, &args)
            .await
            .map(drop)
            .map_err(|e| match e {
                AppError::Precondition(s) | AppError::Invalid(s) => s,
                e => format!("{e:?}"),
            });
        // Git can refuse one branch and take the others: a base is missing only when the remote doesn't have it.
        let mut missed = vec![];
        if pushed.is_err() {
            for (b, sha) in sent.iter().filter(|(b, _)| bases.contains(b)) {
                let there = format!("refs/remotes/{remote}/{b}");
                if crate::local::commit_of(repo, &there).await.as_ref() != Some(sha) {
                    missed.push(b.to_string());
                }
            }
        }
        let report = Pushed {
            repo: repo.into(),
            remote: remote.into(),
            arrived: bases
                .iter()
                .filter(|b| !missed.contains(b))
                .cloned()
                .collect(),
            missed,
            why: pushed.as_ref().err().cloned().unwrap_or_default(),
        };
        // Never fails what was pushed, nor the merge before it.
        if let Err(e) = me.send(report).await.map_err(down).and_then(|r| r) {
            eprintln!("anvil: keeping how the push to {remote} went: {e:?}");
        }
        out.push((remote.to_owned(), pushed));
    }
    Ok(out)
}

impl HandleCall<FailedPushes> for LocalPrs {
    async fn handle_call(&mut self, f: FailedPushes, _: &Ctx<Self>) -> Reply<Self, FailedPushes> {
        let read = async {
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT remote, base, why FROM local_pr_failed_pushes WHERE repo_path = ? ORDER BY remote, base",
            )
            .bind(&f.repo)
            .fetch_all(&self.pool)
            .await?;
            if rows.is_empty() {
                return Ok(vec![]);
            }
            let remotes = crate::local::git_text(&f.repo, &["remote"])
                .await
                .unwrap_or_default();
            Ok(rows
                .into_iter()
                .filter(|(remote, ..)| remotes.lines().any(|r| r == remote))
                .map(|(remote, base, why)| FailedPush { remote, base, why })
                .collect())
        };
        Reply::now(read.await)
    }
}

impl HandleCall<Pushed> for LocalPrs {
    async fn handle_call(&mut self, p: Pushed, _: &Ctx<Self>) -> Reply<Self, Pushed> {
        let keep = async {
            for base in &p.arrived {
                sqlx::query(
                    "DELETE FROM local_pr_failed_pushes WHERE repo_path = ? AND remote = ? AND base = ?",
                )
                .bind(&p.repo)
                .bind(&p.remote)
                .bind(base)
                .execute(&self.pool)
                .await?;
            }
            for base in &p.missed {
                sqlx::query(
                    "INSERT OR REPLACE INTO local_pr_failed_pushes (repo_path, remote, base, why, at_ms) \
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(&p.repo)
                .bind(&p.remote)
                .bind(base)
                .bind(&p.why)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
            }
            Ok(())
        };
        Reply::now(keep.await)
    }
}

impl HandleCall<Gates> for LocalPrs {
    async fn handle_call(&mut self, g: Gates, me: &Ctx<Self>) -> Reply<Self, Gates> {
        // As `Merge`: Goals off the loop.
        let (me, goals) = (me.handle(), self.goals.clone());
        Reply::off(async move {
            let pr = me
                .send(Get {
                    repo: g.repo.clone(),
                    number: g.number,
                })
                .await
                .map_err(down)??;
            let unanswered = goals.unanswered(&pr.repo, &pr.head).await?;
            me.send(GatesAt {
                repo: g.repo,
                number: g.number,
                unanswered,
                contact_merges: g.contact_merges,
            })
            .await
            .map_err(down)?
        })
    }
}

impl HandleCall<GatesAt> for LocalPrs {
    async fn handle_call(&mut self, g: GatesAt, _: &Ctx<Self>) -> Reply<Self, GatesAt> {
        let at = async {
            let pr = self.get(&g.repo, g.number).await?;
            // A finished PR's head may be gone; its gates hold on the state alone.
            let head = match pr.state {
                LocalPrState::Open => branch_sha(&pr.repo, &pr.head).await?,
                _ => String::new(),
            };
            self.gates_now(&pr, &head, g.unanswered, g.contact_merges)
                .await
        };
        Reply::now(at.await)
    }
}

impl HandleCall<Squash> for LocalPrs {
    async fn handle_call(&mut self, s: Squash, _: &Ctx<Self>) -> Reply<Self, Squash> {
        Reply::now(self.merge(s.merge, s.unanswered).await)
    }
}

impl HandleCall<SetAlwaysSync> for LocalPrs {
    async fn handle_call(&mut self, s: SetAlwaysSync, _: &Ctx<Self>) -> Reply<Self, SetAlwaysSync> {
        let set = sqlx::query(
            "INSERT INTO local_pr_sync (repo_path, always) VALUES (?, ?) \
             ON CONFLICT (repo_path) DO UPDATE SET always = excluded.always",
        )
        .bind(&s.repo)
        .bind(s.always)
        .execute(&self.pool)
        .await;
        Reply::now(set.map(drop).map_err(Into::into))
    }
}

impl HandleCall<AlwaysSynced> for LocalPrs {
    async fn handle_call(&mut self, _: AlwaysSynced, _: &Ctx<Self>) -> Reply<Self, AlwaysSynced> {
        let rows = sqlx::query_scalar("SELECT repo_path FROM local_pr_sync WHERE always = 1")
            .fetch_all(&self.pool)
            .await;
        Reply::now(rows.map_err(Into::into))
    }
}

impl HandleCall<Create> for LocalPrs {
    async fn handle_call(&mut self, c: Create, _: &Ctx<Self>) -> Reply<Self, Create> {
        let created = self.create(c).await;
        if let Ok(pr) = &created {
            // Issues answers it off its loop and never waits on this actor there. A failure never fails the PR.
            if let Err(e) = self.issues.branch_pr(&pr.repo, &pr.head, pr.number).await {
                eprintln!("anvil: linking Local PR #{} to its issue: {e:?}", pr.number);
            }
        }
        Reply::now(created)
    }
}

impl HandleCall<Get> for LocalPrs {
    async fn handle_call(&mut self, g: Get, _: &Ctx<Self>) -> Reply<Self, Get> {
        Reply::now(self.get(&g.repo, g.number).await)
    }
}

impl HandleCall<List> for LocalPrs {
    async fn handle_call(&mut self, l: List, _: &Ctx<Self>) -> Reply<Self, List> {
        Reply::now(self.list(l.repo, l.open).await)
    }
}

impl HandleCall<Edit> for LocalPrs {
    async fn handle_call(&mut self, e: Edit, _: &Ctx<Self>) -> Reply<Self, Edit> {
        Reply::now(self.edit(e).await)
    }
}

impl HandleCall<SetState> for LocalPrs {
    async fn handle_call(&mut self, s: SetState, _: &Ctx<Self>) -> Reply<Self, SetState> {
        Reply::now(self.set_state(s).await)
    }
}

impl HandleCall<AddReview> for LocalPrs {
    async fn handle_call(&mut self, r: AddReview, _: &Ctx<Self>) -> Reply<Self, AddReview> {
        Reply::now(self.add_review(r).await)
    }
}

impl HandleCall<Reviews> for LocalPrs {
    async fn handle_call(&mut self, r: Reviews, _: &Ctx<Self>) -> Reply<Self, Reviews> {
        Reply::now(self.reviews(&r.repo, r.number).await)
    }
}
