//! Group sessions (goals/group-sessions PR 3): a ready goal's groups run one at a time, each in its own worktree and
//! `group` terminal session. The agent ticks steps through Anvil's MCP tools (Anvil runs each verify command), the
//! reader ticks manual ones, Close checks the commits, and Group done unlocks the next group without a merge.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::*;
use crate::local::inbox::Inbox;
use crate::local::issues::{PrHome, StoredPr};
use crate::local::terminals::{Driver, Purpose, SessionState, StartSession};

mod commit;
pub(super) mod finish;
pub(super) mod stack;
pub(super) mod sync;

/// A change to a goal's group `n`, for the ledger.
pub(super) fn group_change<'a>(
    goal: &'a str,
    n: i64,
    action: &'a str,
    from: Value,
    to: Value,
) -> Change<'a> {
    let mut to = to;
    to["group"] = json!(n);
    Change {
        subject: Subject::Goal,
        id: goal,
        action,
        from,
        to,
    }
}

/// How long a verify command may run before it is stopped and counts as failed.
pub(super) const VERIFY_LIMIT: Duration = Duration::from_secs(60 * 60);
/// How long a new worktree's `scripts/prepare-worktree.sh` may run: a cold `npm ci` takes minutes.
const PREPARE_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The repository's script that installs a worktree's packages and fetches the workbench server.
const PREPARE: &str = "scripts/prepare-worktree.sh";
/// How much of a verify's output is kept: its last lines.
const OUTPUT_LINES: usize = 200;

/// Why group `n` cannot start now; empty when it can. `groups` are `(n, state)`.
/// `held`: what of the goal's pull requests comes first (`gate::holds`).
pub(super) fn locked(
    progress: Option<Progress>,
    groups: &[(i64, String)],
    held: Option<&super::gate::Held>,
    n: i64,
) -> String {
    match progress {
        Some(Progress::Ready) => {}
        Some(p) => return format!("The goal is {}: no group starts.", p.words()),
        None => return "The goal's progress is unknown: no group starts.".into(),
    }
    let Some((_, state)) = groups.iter().find(|(m, _)| *m == n) else {
        return "No such group.".into();
    };
    match state.as_str() {
        "not_started" => {}
        "running" => return "Running.".into(),
        "closed" => return "Closed: waiting for its PR to merge, or Group done.".into(),
        "done" => return "Done.".into(),
        other => return format!("{}.", other.replace('_', " ")),
    }
    if let Some((m, s)) = groups.iter().find(|(m, s)| *m != n && s == "running") {
        return format!("Group {m} is {s}: finish it first.");
    }
    use super::gate::Held;
    match held {
        Some(Held::Gate(m)) => {
            return format!(
                "Starts in the goal's session once group {m}'s pull request has passed its final gate and has its \
                 description. If that session ended, Resume brings it back."
            );
        }
        Some(Held::Look { pr, .. }) => {
            return format!(
                "Starts once the goal's session has looked at {pr}, which needs it. If it ended, Resume brings it back."
            );
        }
        Some(Held::Closed { pr, .. }) => {
            return format!(
                "{pr} was closed without a merge: the goal goes on once it is reopened, or after its Group done."
            );
        }
        None => {}
    }
    // A closed group's PR may still be open: the next starts from its branch, without waiting for the merge.
    if n > 1
        && !groups
            .iter()
            .any(|(m, s)| *m == n - 1 && matches!(s.as_str(), "done" | "closed"))
    {
        return format!(
            "Starts in the goal's session when group {} closes (or after its Group done).",
            n - 1
        );
    }
    String::new()
}

/// A step for `group_status`: id, text, verify, done, output, condition.
type StatusRow = (String, String, Option<String>, Option<i64>, String, i64);

/// The running group a session works on.
#[derive(Clone)]
pub(super) struct Running {
    pub(super) goal: String,
    pub(super) n: i64,
    pub(super) worktree: String,
    pub(super) base: String,
    pub(super) branch: String,
    pub(super) cwd: String,
}

/// The last `OUTPUT_LINES` lines of a command's output.
pub(super) fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n")
}

/// A new worktree at `path` on a new branch `branch` from `base`, in the repository at `cwd`, seeded as `seed` says.
pub(crate) async fn add_worktree(
    cwd: &str,
    path: &Path,
    branch: &str,
    base: &str,
) -> Result<(), AppError> {
    let path_s = path.to_string_lossy();
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Precondition(format!("Cannot make {path_s}: {e}")))?;
    }
    crate::local::git(
        cwd,
        &["worktree", "add", "--quiet", "-b", branch, &path_s, base],
    )
    .await?;
    // A slower first build is all a failed seed costs: the start goes on.
    if let Err(e) = seed(cwd, path).await {
        eprintln!("anvil: seeding worktree {path_s} from {cwd}: {e:?}");
    }
    Ok(())
}

/// The goal's worktree moves to `branch`, new at `from`. One left by a start that failed, or by a cancelled run (its work
/// saved, then reset to its base), holds nothing `from` doesn't and starts again there; any other is refused.
async fn switch_to(worktree: &str, branch: &str, from: &str) -> Result<(), AppError> {
    let head = format!("refs/heads/{branch}");
    let empty = crate::local::git(worktree, &["merge-base", "--is-ancestor", &head, from])
        .await
        .is_ok();
    let create = if empty { "-C" } else { "-c" };
    let args = ["switch", "--quiet", "--no-track", create, branch, from];
    crate::local::git(worktree, &args).await.map(|_| ())
}

/// What a new worktree starts with from the main checkout at `main`, as a branch there would: each ignored `node_modules`
/// and the debug build (`target/debug`, the build scripts' downloads and output included), copied on write (APFS
/// clones on macOS, reflinks where the filesystem has them), so nothing is installed, downloaded or rebuilt again.
/// Only the build is copied, never `target` itself: a debug build reads `packages/web/build` from the path it was built at.
pub(super) async fn seed(main: &str, worktree: &Path) -> Result<(), AppError> {
    let ignored = git_text(
        main,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    )
    .await?;
    for dir in ignored.lines().map(|l| l.trim_end_matches('/')) {
        let from = match Path::new(dir).file_name().and_then(|n| n.to_str()) {
            Some("node_modules") => dir.to_owned(),
            Some("target") => format!("{dir}/debug"),
            _ => continue,
        };
        let (src, dst) = (Path::new(main).join(&from), worktree.join(&from));
        if !src.is_dir() || dst.exists() {
            continue;
        }
        if let Some(parent) = dst.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| {
                AppError::Precondition(format!("Cannot make {}: {e}", parent.display()))
            })?;
        }
        let copy = if cfg!(target_os = "macos") {
            "-cR"
        } else {
            "-R"
        };
        let mut cp = tokio::process::Command::new("cp");
        cp.arg(copy);
        if !cfg!(target_os = "macos") {
            cp.arg("--reflink=auto");
        }
        let out = cp
            .arg(&src)
            .arg(&dst)
            .output()
            .await
            .map_err(|e| AppError::Precondition(format!("cp {from}: {e}")))?;
        if !out.status.success() {
            return Err(AppError::Precondition(format!(
                "cp {from}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    Ok(())
}

pub(super) async fn git_text(cwd: &str, args: &[&str]) -> Result<String, AppError> {
    Ok(
        String::from_utf8_lossy(&crate::local::git(cwd, args).await?)
            .trim()
            .to_owned(),
    )
}

/// Kills a command's whole process group and stops reading its output when dropped: what it started (a test binary
/// under `cargo test`, say) goes with it, on Stop, a timeout or a dropped call as when it ends.
struct KillGroup(Option<u32>, tokio::task::AbortHandle);

impl KillGroup {
    fn kill(&self) {
        if let Some(pid) = self.0.and_then(|p| i32::try_from(p).ok()) {
            // SAFETY: kill only sends a signal; the group is the command's own (`process_group(0)`).
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

impl Drop for KillGroup {
    fn drop(&mut self) {
        self.kill();
        // A process that left the group (its own `setsid`) may still hold the pipe; the reader stops regardless.
        self.1.abort();
    }
}

/// The container wrapper: a repository that has it runs its tests only there, never on the Mac. Anvil runs the main
/// checkout's copy, which a session's sandbox can't write, never the worktree's.
const CONTAINER: &str = "scripts/in-container.sh";

/// How a verify (or a run_tests command) ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ran {
    Passed,
    Failed,
    /// The container wrapper couldn't start the container (Docker or act missing or down, the Mac's disk nearly full):
    /// its exit 3, before act runs, so nothing ran.
    NoContainer,
}

impl Ran {
    fn passed(self) -> bool {
        self == Ran::Passed
    }
}

/// The wrapper's exit status when it can't start the container (`die` in scripts/in-container.sh).
const NO_CONTAINER: i32 = 3;

/// The verify command: the reader's login shell in the worktree, its own process group, without the session's
/// environment. With `wrapper` ([`CONTAINER`]'s text) it runs through that, the verify passed as an argument, never
/// pasted into the script; `$0` is the worktree's path, from which the wrapper finds the worktree.
fn verify_command(cwd: &str, verify: &str, wrapper: Option<&str>) -> tokio::process::Command {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = tokio::process::Command::new(shell);
    if let Some(wrapper) = wrapper {
        cmd.args([
            "-l",
            "-c",
            &format!("exec 2>&1\nexec bash -c \"$2\" {CONTAINER} bash -c \"$1\""),
            "anvil-verify",
            verify,
            wrapper,
        ]);
    } else {
        cmd.args(["-l", "-c", &format!("exec 2>&1\n{verify}")]);
    }
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    // Anvil started from inside a session (a test run, or a dev build) would hand its session to every test it runs,
    // whose own sessions then reach the outer one (bug 02960539).
    for v in [
        "ANVIL_SESSION",
        "ANVIL_MCP_TOKEN",
        "CLAUDE_CONFIG_DIR",
        "PI_CODING_AGENT_DIR",
        "MCP_TOOL_TIMEOUT",
    ] {
        cmd.env_remove(v);
    }
    cmd
}

/// Runs a step's verify command (or a touched test command) in the worktree with the reader's login shell, stopped
/// after `limit`: passed, and its output (stdout and stderr together, the last lines). When it ends, is stopped or
/// the call is dropped, everything it started is killed.
async fn run_verify(main: &str, cwd: &str, verify: &str, limit: Duration) -> (Ran, String) {
    let (ran, output) = run_whole(main, cwd, verify, limit).await;
    (ran, tail(&output))
}

/// [`run_verify`] with everything the command printed. `main` is the main checkout, whose wrapper runs it.
pub(super) async fn run_whole(
    main: &str,
    cwd: &str,
    verify: &str,
    limit: Duration,
) -> (Ran, String) {
    let wrapper = match std::fs::read_to_string(Path::new(main).join(CONTAINER)) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            let why = format!("Nothing ran: could not read {main}/{CONTAINER}: {e}");
            return (Ran::Failed, why);
        }
    };
    if wrapper.is_none() && Path::new(cwd).join(CONTAINER).is_file() {
        let why = format!(
            "Nothing ran: this worktree has {CONTAINER}, but the main checkout ({main}) doesn't, and Anvil runs only \
             the main checkout's copy. The reader updates the main checkout, or puts the file there."
        );
        return (Ran::Failed, why);
    }
    run_shell(cwd, verify, limit, wrapper.as_deref()).await
}

/// [`run_verify`]'s run, in CI's container through `wrapper`, or on this machine without one.
async fn run_shell(
    cwd: &str,
    verify: &str,
    limit: Duration,
    wrapper: Option<&str>,
) -> (Ran, String) {
    let mut cmd = verify_command(cwd, verify, wrapper);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (Ran::Failed, format!("Could not run the command: {e}")),
    };
    // Read while it runs; the pipe ends only once every process holding it has ended, so the wait is on the shell.
    let mut stdout = child.stdout.take();
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut reading = tokio::spawn({
        let buf = buf.clone();
        async move {
            let Some(out) = stdout.as_mut() else { return };
            let mut chunk = [0u8; 8192];
            while let Ok(n @ 1..) = tokio::io::AsyncReadExt::read(out, &mut chunk).await {
                buf.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&chunk[..n]);
            }
        }
    });
    let group = KillGroup(child.id(), reading.abort_handle());
    let got = tokio::time::timeout(limit, child.wait()).await;
    group.kill();
    if tokio::time::timeout(Duration::from_secs(5), &mut reading)
        .await
        .is_err()
    {
        eprintln!("anvil: a process the command started still holds its output; reading stopped");
    }
    drop(group);
    let out = std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()));
    match got {
        Err(_) => (
            Ran::Failed,
            format!(
                "The command ran longer than {} minutes and was stopped.",
                limit.as_secs() / 60
            ),
        ),
        Ok(Err(e)) => (Ran::Failed, format!("Could not run the command: {e}")),
        Ok(Ok(status)) => {
            let ran = match status.code() {
                Some(0) => Ran::Passed,
                Some(NO_CONTAINER) if wrapper.is_some() => Ran::NoContainer,
                _ => Ran::Failed,
            };
            (ran, String::from_utf8_lossy(&out).into_owned())
        }
    }
}

/// How long a prune of removed worktrees' container volumes may run.
const PRUNE_LIMIT: Duration = Duration::from_secs(5 * 60);

/// After a goal worktree is removed: the main checkout's [`CONTAINER`] drops the Docker volumes of every worktree that
/// is gone (`--prune`), on the host, detached so removal never waits on Docker. Only a wrapper that knows `--prune`
/// runs it: an older one would take it as a command to run in the container. A failure (Docker down) is only logged.
pub(super) fn prune_volumes(cwd: &str) {
    let has_prune = std::fs::read_to_string(Path::new(cwd).join(CONTAINER))
        .is_ok_and(|s| s.contains("--prune"));
    if !has_prune {
        return;
    }
    let cwd = cwd.to_owned();
    tokio::spawn(async move {
        let (ran, out) = run_shell(&cwd, &format!("{CONTAINER} --prune"), PRUNE_LIMIT, None).await;
        if !ran.passed() {
            eprintln!(
                "anvil: pruning removed worktrees' container volumes failed: {}",
                tail(&out)
            );
        }
    });
}

/// What a group's start made off the loop, recorded by the loop (`GoalsServer::start_running`).
pub struct Started {
    pub(super) n: i64,
    pub(super) session: String,
    /// The live work session the group went to is told in its terminal once the start is recorded: started by the
    /// reader, the queue or a repository session's group_start. finish_group's next group reads it in its reply instead.
    pub(super) tell: bool,
    /// The session was started for this group (no work session was live): a start that can't be recorded ends it.
    pub(super) fresh: bool,
    /// The CLI and model the start picked for its session: the goal's from now on.
    pub(super) agent: Option<(Kind, String)>,
    pub(super) branch: String,
    pub(super) worktree: String,
    pub(super) base: String,
    /// The goal's PR from an earlier group, still open: this group's too.
    pub(super) pr: Option<(i64, String)>,
    /// The goal's PR opened at this start: its repository, number and url.
    pub(super) opened: Option<(String, i64, String)>,
}

/// Who waits for a start running off the loop, answered once the loop has recorded it.
pub(super) enum Starting {
    /// A goal's start: its worktree and work session (`to`: the caller, when one waits; the queue's start has none).
    Work {
        to: Option<ReplyTo<Result<(Goal, String), AppError>>>,
        goal: Box<Goal>,
    },
    /// Start group: the group session.
    Group(ReplyTo<Result<String, AppError>>),
    /// One-shot: the goal and its session; what to undo when its start can't be recorded.
    OneShot {
        to: ReplyTo<Result<(Goal, String), AppError>>,
        goal: Box<Goal>,
        cwd: String,
        worktree: PathBuf,
        branch: String,
        /// The start pushed the branch to origin.
        pushed: Arc<AtomicBool>,
    },
}

/// What Start group needs, gathered in the server's loop; [`StartJob::run`] does the slow part off it.
struct StartJob {
    goal: String,
    n: i64,
    kind: Kind,
    cwd: String,
    slug: String,
    data: PathBuf,
    /// The branch below: the latest earlier group's that hasn't merged. `None`: the default branch, fetched.
    base: Option<String>,
    /// The group works on a branch of its own, stacked on `base`, with a pull request of its own.
    own: bool,
    command: String,
    /// The start's own pick, else the goal's model when the group runs the goal's CLI.
    model: String,
    /// The start picked `model`: the goal keeps it, with `kind`.
    picked: bool,
    brief: String,
    /// The latest stage of each kind, as `<stage>.md`.
    stages: Vec<(String, String)>,
    /// The goal's live work session, which plans and builds the group; `None`: Anvil starts a work session for it.
    driver: Option<String>,
    /// Who drives a work session started for it (`GoalsServer::driver_for`).
    work_as: Driver,
    /// Whether `driver` is told of the group in its terminal (`Started::tell`).
    tell: bool,
    /// The goal's worktree, branch and open PR from an earlier group: every group of a goal works in them.
    shared: Option<Shared>,
    /// Its repository session set the goal up: no session has worked in its worktree yet, nor was it prepared.
    unprepared: bool,
    forges: Handle<Forges>,
    /// What a new branch starts with: the issue's keys (`mirror::branch_prefix`).
    prefix: String,
}

/// What a goal's groups share: one worktree on one branch, and its PR while that is open.
struct Shared {
    worktree: String,
    branch: String,
    pr: Option<(i64, String)>,
}

/// The url of the goal's newest stored PR.
pub(super) async fn newest_pr(
    pool: &SqlitePool,
    goal: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_url != '' ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_optional(pool)
    .await
}

/// Where the goal's next PR opens: with its newest stored one, so a goal finishes where it started, else `pr_home`.
/// None when that one is on a Forgejo Anvil is signed out of.
async fn next_home(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goal: &str,
    cwd: &str,
) -> Result<Option<PrHome>, AppError> {
    Ok(match newest_pr(pool, goal).await? {
        Some(url) => match crate::local::issues::stored_pr(forges, &url).await? {
            StoredPr::Found(home, _) => Some(home),
            StoredPr::SignedOut => None,
        },
        None => Some(crate::local::issues::pr_home(forges, cwd).await?),
    })
}

/// `next_home` for a PR about to open there.
async fn home_to_open(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goal: &str,
    cwd: &str,
) -> Result<PrHome, AppError> {
    next_home(pool, forges, goal, cwd).await?.ok_or_else(|| {
        AppError::Precondition(
            "The goal's pull requests are on Forgejo: sign in to Forgejo (Settings) to open its next one.".into(),
        )
    })
}

/// Whether the goal's next PR is Local (`next_home`).
async fn on_local(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goal: &str,
    cwd: &str,
) -> Result<bool, AppError> {
    let home = next_home(pool, forges, goal, cwd).await?;
    Ok(matches!(home, Some(PrHome::Local(_))))
}

/// The branch the goal's groups start from and its PR goes into: on Local the local default branch (a Local merge
/// moves only it, never `origin/main`), else the default branch as last fetched (`origin/main`).
pub(super) async fn base_branch(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goal: &str,
    cwd: &str,
) -> Result<String, AppError> {
    if on_local(pool, forges, goal, cwd).await? {
        return crate::local::local_default_branch(cwd).await;
    }
    crate::local::default_branch(cwd).await.ok_or_else(|| {
        AppError::Precondition(
            "No default branch to start from (origin/HEAD, main, master…).".into(),
        )
    })
}

/// Where a goal's or a group's work starts.
struct Start {
    /// The branch, as the PR's target and the brief name it: `main`, or `origin/main` on a forge.
    name: String,
    /// The commit to cut a worktree from, or to merge. A session can write refs, so nothing starts from `name`.
    commit: String,
    /// For the brief, when Local's branch is behind its remote (Anvil leaves the reader's branch alone).
    note: Option<String>,
}

/// The branch the goal's groups start from, fetched from origin first when there is one, and its commit. On a forge
/// both are origin's own answer. On Local the commit is the local branch's, which no session may move (`Sandbox`).
async fn start_branch(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goal: &str,
    cwd: &str,
) -> Result<Start, AppError> {
    let origin = git_text(cwd, &["remote"])
        .await?
        .lines()
        .any(|r| r == "origin");
    let fetch = ["fetch", "--quiet", "origin"];
    if !on_local(pool, forges, goal, cwd).await? {
        let (branch, commit) = origin_default(cwd).await?;
        crate::local::git(cwd, &fetch).await?;
        return Ok(Start {
            name: format!("origin/{branch}"),
            commit,
            note: None,
        });
    }
    if origin {
        crate::local::git(cwd, &fetch).await?;
    }
    let name = crate::local::local_default_branch(cwd).await?;
    let commit = crate::local::prs::branch_sha(cwd, &name).await?;
    let remote = format!("origin/{name}");
    let theirs = crate::local::commit_of(cwd, &format!("refs/remotes/{remote}")).await;
    let behind = match theirs.filter(|_| origin) {
        Some(theirs) => {
            let range = format!("{commit}..{theirs}");
            git_text(cwd, &["rev-list", "--count", &range]).await? != "0"
        }
        None => false,
    };
    let note = behind.then(|| {
        format!(
            "\n## Before the steps: {name} is behind {remote}\n\nThe goal's PR is Local, so this group starts from the \
             local `{name}`, which is behind `{remote}`. Anvil leaves `{name}` alone: the reader updates it.\n"
        )
    });
    Ok(Start { name, commit, note })
}

/// Origin's default branch and its commit, as origin answers now.
async fn origin_default(cwd: &str) -> Result<(String, String), AppError> {
    let listed = git_text(cwd, &["ls-remote", "--symref", "origin", "HEAD"]).await?;
    // `HEAD` also matches a branch called `x/HEAD`: only HEAD's own lines count.
    let mut own = listed.lines().filter_map(|l| l.strip_suffix("\tHEAD"));
    let branch = own.next().and_then(|l| l.strip_prefix("ref: refs/heads/"));
    match (branch, own.next()) {
        (Some(branch), Some(commit)) => Ok((branch.to_owned(), commit.to_owned())),
        _ => Err(AppError::Precondition(
            "No default branch to start from: origin names none (its HEAD).".into(),
        )),
    }
}

/// Where the PR of a group's `(branch, base)` goes: into the base of the branch's first group. A commit there (an older
/// goal) is the default branch's. Only its name: nothing is fetched, since the final gate asks in the loop.
pub(super) async fn pr_target(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    goal: &str,
    cwd: &str,
    (branch, base): (&str, &str),
) -> Result<String, AppError> {
    let first: Option<String> = sqlx::query_scalar(
        "SELECT base FROM goal_groups WHERE goal_id = ? AND branch = ? AND base != '' ORDER BY n LIMIT 1",
    )
    .bind(goal)
    .bind(branch)
    .fetch_optional(pool)
    .await?;
    let base = first.as_deref().unwrap_or(base);
    let commit = git_text(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base}^{{commit}}"),
        ],
    )
    .await
    .is_ok_and(|sha| sha == base);
    if commit {
        base_branch(pool, forges, goal, cwd).await
    } else {
        Ok(base.to_owned())
    }
}

/// Another group of the goal is still to do: the goal's worktree and branch stay for it. An ended goal (its issue closed
/// with groups left) has none still to do.
pub(super) async fn goal_continues(
    pool: &SqlitePool,
    goal: &str,
    n: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND n != ? AND state NOT IN ('done', 'carried')) \
         AND EXISTS (SELECT 1 FROM goals WHERE id = ? AND progress = 'ready')",
    )
    .bind(goal)
    .bind(n)
    .bind(goal)
    .fetch_one(pool)
    .await
}

/// The goal still has a group to build, one not started or running.
pub(super) async fn to_build(pool: &SqlitePool, goal: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
         WHERE g.id = ? AND g.progress = 'ready' AND gg.state IN ('not_started', 'running'))",
    )
    .bind(goal)
    .fetch_one(pool)
    .await
}

/// A goal's worktree for group `n`: `<data>/worktrees/<goal>/<n>/<repo>`. Group 1's is made when the goal starts, and
/// its work session sets the goal up there. The final gate's base has one too, `base` in place of the group.
pub(super) fn worktree_path(
    data: &Path,
    goal: &str,
    n: impl std::fmt::Display,
    cwd: &str,
) -> PathBuf {
    let repo = Path::new(cwd)
        .file_name()
        .map_or_else(|| "repo".into(), |n| n.to_string_lossy().into_owned());
    data.join("worktrees")
        .join(goal)
        .join(n.to_string())
        .join(repo)
}

/// Whether the workbench may open `folder` trusted: VS Code then runs programs the folder's files name, and a goal's
/// sessions write the files of its worktree. Not for a folder in one ([`worktree_path`]) or above it from `worktrees`
/// down, by its name or where its links lead, nor for one that can't be resolved. An issue's worktree
/// (`issues/start.rs`) is the reader's own.
pub fn trusted(data: &Path, folder: &Path) -> bool {
    let (Ok(real), Ok(real_data)) = (folder.canonicalize(), data.canonicalize()) else {
        return false;
    };
    let in_goal = |folder: &Path, data: &Path| {
        folder
            .strip_prefix(data.join("worktrees"))
            .is_ok_and(|rest| !rest.starts_with("issues"))
    };
    !in_goal(folder, data) && !in_goal(folder, &real_data) && !in_goal(&real, &real_data)
}

/// A goal's start, gathered in the loop; [`WorkJob::run`] makes its worktree and starts its work session off it.
pub(super) struct WorkJob {
    pub(super) goal: String,
    pub(super) cwd: String,
    pub(super) path: PathBuf,
    pub(super) branch: String,
    pub(super) kind: Kind,
    pub(super) command: String,
    pub(super) model: String,
    /// The work session's first message; `None`: no session starts, the goal's repository session sets it up.
    pub(super) prompt: Option<String>,
    pub(super) data: PathBuf,
    /// Who drives the work session (`GoalsServer::driver_for`).
    pub(super) driver: Driver,
}

impl WorkJob {
    /// The goal's worktree on its new branch from the default branch (fetched), and its work session in it: the
    /// session's id. The worktree is prepared before the session, which can write there, exists ([`prepare`]). A
    /// session that can't start takes the worktree and branch with it, so the issue can be set up again. With no session
    /// to start, group 1's start prepares the worktree.
    pub(super) async fn run(
        self,
        goals: Handle<GoalsServer>,
        pool: SqlitePool,
        forges: Handle<Forges>,
        terminals: Terminals,
    ) -> Result<Option<String>, AppError> {
        let start = start_branch(&pool, &forges, &self.goal, &self.cwd).await?;
        add_worktree(&self.cwd, &self.path, &self.branch, &start.commit).await?;
        let Some(mut prompt) = self.prompt else {
            return Ok(None);
        };
        prompt += &prepare(&goals, &self.goal, 1, &self.path).await;
        let started = terminals
            .start_session(StartSession {
                kind: self.kind.as_str().to_owned(),
                cwd: self.path.to_string_lossy().into_owned(),
                prompt,
                command: self.command,
                model: self.model,
                size: (0, 0),
                purpose: Purpose::Work,
                driver: self.driver,
                issue_type: String::new(),
                resume: String::new(),
            })
            .await;
        match started {
            Ok(s) => Ok(Some(s.id)),
            Err(e) => {
                remove_setup_worktree(self.goal, self.cwd, self.path, self.data).await;
                Err(e)
            }
        }
    }
}

/// The goal's PR opened at its plan's approval, with no group to build on it any more: closed, and its branch (the
/// setup worktree's) deleted on origin. Failures are logged.
pub(super) async fn withdraw_pr(
    pool: SqlitePool,
    forges: Handle<Forges>,
    cwd: String,
    worktree: PathBuf,
    url: String,
) {
    if let Err(e) = close_pr(&forges, &url).await {
        eprintln!("anvil: closing the PR {url} of a goal no group started failed: {e}");
    }
    let branch = git_text(&worktree.to_string_lossy(), &["branch", "--show-current"])
        .await
        .unwrap_or_default();
    // A Local PR's branch was never pushed for it: one of that name on origin is someone else's.
    if crate::forge::local::parse_pr_url(&url).is_none()
        && let Err(e) = delete_on_origin(&pool, &cwd, &branch).await
    {
        eprintln!("anvil: {e}");
    }
}

/// `branch` deleted on origin, when it is there and origin is on the configured Forgejo.
async fn delete_on_origin(pool: &SqlitePool, cwd: &str, branch: &str) -> Result<(), String> {
    if branch.is_empty() || crate::local::issues::repo_of(pool, cwd).await.is_empty() {
        return Ok(());
    }
    let found = git_text(cwd, &["ls-remote", "--heads", "origin", branch])
        .await
        .map_err(|e| format!("reading origin's branches failed: {e:?}"))?;
    if found.is_empty() {
        return Ok(());
    }
    crate::local::git(cwd, &["push", "--quiet", "origin", "--delete", branch])
        .await
        .map(|_| ())
        .map_err(|e| format!("deleting branch {branch} on origin failed: {e:?}"))
}

/// A goal's worktree that no group owns (made at its start for its setup) goes with the goal: its uncommitted work
/// saved as a patch first (kept if it can't be), then the worktree, then its branch, unless the branch holds commits of
/// its own (its PR's empty start commit is none). Off the loop; failures are logged.
pub(super) async fn remove_setup_worktree(
    goal: String,
    cwd: String,
    worktree: PathBuf,
    data: PathBuf,
) {
    if !worktree.is_dir() {
        return;
    }
    let wt = worktree.to_string_lossy().into_owned();
    let branch = git_text(&wt, &["branch", "--show-current"])
        .await
        .unwrap_or_default();
    let rm = Removal {
        goal,
        n: 1,
        cwd: cwd.clone(),
        worktree: wt,
        branch: String::new(),
        merged: String::new(),
        actor: Actor::Reader,
    };
    let Some(patch) = remove_worktree_files(&rm, &data).await else {
        return;
    };
    if !patch.is_empty() {
        eprintln!(
            "anvil: goal {}'s worktree had uncommitted work, saved as {patch}",
            rm.goal
        );
    }
    let Some(main) = crate::local::default_branch(&cwd).await else {
        return;
    };
    // The files its own commits touch: none when it has no commit but the PR's empty start commit.
    let own = format!("{main}..{branch}");
    let own = git_text(&cwd, &["log", "-m", "--format=", "--name-only", &own]).await;
    if branch.is_empty() || !matches!(own.as_deref(), Ok("")) {
        return;
    }
    if let Err(e) = crate::local::git(&cwd, &["branch", "-D", &branch]).await {
        eprintln!(
            "anvil: deleting goal {}'s branch {branch} failed: {e:?}",
            rm.goal
        );
    }
}

/// Runs the repository's [`PREPARE`] on this machine, outside any session's sandbox (which can't unpack the workbench
/// server). Only for a worktree just cut from the default branch, before any session starts there: afterwards a session
/// could have changed the script, or what it runs (`npm ci`'s own scripts). A failure is a span and the note returned
/// for the session, never a failed start; "" when it passed, or the repository has no such script.
async fn prepare(goals: &Handle<GoalsServer>, goal: &str, n: i64, path: &Path) -> String {
    if !path.join(PREPARE).is_file() {
        return String::new();
    }
    let started = now_ms();
    let (ran, output) = run_shell(&path.to_string_lossy(), PREPARE, PREPARE_LIMIT, None).await;
    let passed = ran.passed();
    spans::ran(goals, spans::Span::Prepare { passed }, goal, n, "", started);
    if passed {
        return String::new();
    }
    // The last lines only: the note may go into a session's prompt, a command-line argument.
    let output = tail(&output);
    format!(
        "\n\n## Before the steps: the worktree isn't prepared\n\nAnvil ran `{PREPARE}` here as it made the worktree, \
         and it failed:\n\n````\n{output}\n````\n\nDon't rerun it in your sandbox: it can't unpack the workbench \
         server there. If a build needs it, send the reader an inbox thread (`inbox_send`) with the error, and wait \
         for their answer.\n"
    )
}

impl StartJob {
    /// The branch a group gets when it doesn't share one.
    fn own_branch(&self) -> String {
        format!("{}{}-{}", self.prefix, self.slug, self.n)
    }

    /// The group's worktree: `<data>/worktrees/<goal>/<n>/<repo>`; the one the goal was set up in, group 1's, while it is
    /// there, since the goal's session works in that one (group 1 may be done without a start).
    fn path(&self) -> PathBuf {
        let setup = worktree_path(&self.data, &self.goal, 1, &self.cwd);
        if setup.is_dir() {
            return setup;
        }
        worktree_path(&self.data, &self.goal, self.n, &self.cwd)
    }

    /// Whether `branch` was cut from another group's, not merged yet.
    async fn stacked(&self, pool: &SqlitePool, branch: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goal_groups f JOIN goal_groups b ON b.goal_id = f.goal_id AND b.branch = f.base \
             WHERE f.goal_id = ? AND f.branch = ? AND b.branch != '' AND b.done_by != 'merge')",
        )
        .bind(&self.goal)
        .bind(branch)
        .fetch_one(pool)
        .await
    }

    /// Makes (or reuses) the worktree, writes the goal's copy into it, and starts the group session: what it made,
    /// for the loop to record.
    async fn run(
        mut self,
        goals: Handle<GoalsServer>,
        pool: SqlitePool,
        terminals: Terminals,
    ) -> Result<Started, AppError> {
        let shared = self.shared.take();
        let path = shared
            .as_ref()
            .map_or_else(|| self.path(), |s| PathBuf::from(&s.worktree));
        let path_s = path.to_string_lossy().into_owned();
        // A worktree already there (the goal's setup made it, or an earlier start left it) keeps its own branch.
        let reused = shared.is_none() && path.is_dir();
        let named = self.own_branch();
        let branch = match &shared {
            Some(_) if self.own => named,
            Some(s) => s.branch.clone(),
            None if reused => git_text(&path_s, &["rev-parse", "--abbrev-ref", "HEAD"]).await?,
            None => named,
        };
        // Its files are the default branch's alone: no session has written there (the plan council only reads), nor any
        // commit it is cut from.
        let untouched = shared.is_none() && (!reused || self.unprepared) && self.base.is_none();
        // The group's base, and what a new worktree is cut from.
        let (base, from) = match (&shared, self.base.clone()) {
            (Some(_), below) if self.own => {
                let (base, from) = match below {
                    Some(below) => (below.clone(), below),
                    None => {
                        let start =
                            start_branch(&pool, &self.forges, &self.goal, &self.cwd).await?;
                        self.brief += start.note.as_deref().unwrap_or_default();
                        (start.name, start.commit)
                    }
                };
                switch_to(&path_s, &branch, &from).await?;
                (base, from)
            }
            // A shared branch stacked on another group's: the default branch merged into it would show as this PR's work.
            (Some(_), _) if self.stacked(&pool, &branch).await? => {
                let base = git_text(&path_s, &["rev-parse", "HEAD"]).await?;
                (base.clone(), base)
            }
            (Some(_), _) => {
                let base = self.merge_default(&pool, &path_s, &branch).await?;
                (base.clone(), base)
            }
            (None, Some(b)) => (b.clone(), b),
            (None, None) => {
                let start = start_branch(&pool, &self.forges, &self.goal, &self.cwd).await?;
                self.brief += start.note.as_deref().unwrap_or_default();
                // The default branch may have moved since the setup made the worktree: the group starts with it merged.
                // Never `merge_default`: the branch may hold only the PR's empty start commit, which that would drop.
                if reused {
                    self.merge_main(&path_s, &start).await?;
                }
                (start.name, start.commit)
            }
        };
        let pr = shared.filter(|_| !self.own).and_then(|s| s.pr);
        if !reused && !path.is_dir() {
            add_worktree(&self.cwd, &path, &branch, &from).await?;
        } else if let Err(e) = seed(&self.cwd, &path).await {
            // A reused worktree (the setup's) gets what the main checkout built since: `seed` skips what it has.
            eprintln!("anvil: seeding worktree {path_s} from {}: {e:?}", self.cwd);
        }
        if untouched {
            self.brief += &prepare(&goals, &self.goal, self.n, &path).await;
        }
        self.write_copy(&path).await?;
        // One session plans and builds the group: the live one given, or a work session Anvil starts for it.
        let fresh = self.driver.is_none();
        let session = match self.driver.take() {
            Some(session) => session,
            None => {
                terminals
                    .start_session(StartSession {
                        kind: self.kind.as_str().to_owned(),
                        cwd: path_s.clone(),
                        prompt: format!(
                            "Use the group-session skill. You're on group {} of {}. Read .anvil-goals/{}/brief.md, \
                             plan the group and propose its plan (propose_steps) first.",
                            self.n, self.slug, self.slug
                        ),
                        command: match self.command.trim() {
                            "" => self.kind.default_command().to_owned(),
                            c => c.to_owned(),
                        },
                        model: self.model.clone(),
                        size: (0, 0),
                        purpose: Purpose::Work,
                        driver: self.work_as,
                        issue_type: String::new(),
                        resume: String::new(),
                    })
                    .await?
                    .id
            }
        };
        Ok(Started {
            n: self.n,
            session,
            tell: self.tell,
            fresh,
            agent: self.picked.then_some((self.kind, self.model)),
            branch,
            worktree: path_s,
            base,
            pr,
            opened: None,
        })
    }

    /// A later group starts on the goal's branch with the default branch merged in (a merge, not a rebase: the earlier
    /// groups' commits stay as they were pushed). A conflict is left to the session: the merge is undone and its brief
    /// says to merge, resolve and commit, or to ask the reader. The group's base is the commit it starts from.
    async fn merge_default(
        &mut self,
        pool: &SqlitePool,
        worktree: &str,
        branch: &str,
    ) -> Result<String, AppError> {
        let start = start_branch(pool, &self.forges, &self.goal, &self.cwd).await?;
        self.brief += start.note.as_deref().unwrap_or_default();
        let merged = self.merge_main(worktree, &start).await?;
        let main = start.commit;
        // The branch's work already landed (its PR squash-merged): its tree is the default branch's, and only its old
        // commits differ. It restarts at the default branch, so the goal's PR lists this group's commits alone.
        if merged
            && crate::local::git(worktree, &["diff", "--quiet", &main, "HEAD"])
                .await
                .is_ok()
            && git_text(worktree, &["status", "--porcelain"])
                .await?
                .is_empty()
            && !git_text(worktree, &["rev-list", &format!("{main}..HEAD")])
                .await?
                .is_empty()
        {
            crate::local::git(worktree, &["reset", "--quiet", "--hard", &main]).await?;
            rewind_remote(pool, &self.forges, (&self.goal, &self.cwd), branch, &main).await?;
        }
        git_text(worktree, &["rev-parse", "HEAD"]).await
    }

    /// The default branch merged into the worktree's branch: false when it doesn't merge, which is undone, with a note in the brief.
    async fn merge_main(&mut self, worktree: &str, start: &Start) -> Result<bool, AppError> {
        let main = &start.name;
        let why = match commit::merge(worktree, start).await? {
            commit::Merged::Clean => return Ok(true),
            // Refused before it began (uncommitted files in the way): there is nothing to undo.
            commit::Merged::Refused(_) => "is refused (uncommitted files in the way?)".to_owned(),
            commit::Merged::Conflicts(files) => {
                crate::local::git(worktree, &["merge", "--abort"]).await?;
                format!("conflicts in {files}")
            }
        };
        self.brief += &format!(
            "\n## Before the steps: merge {main}\n\nMerging {main} into this branch {why}. Call \
             merge_main, resolve it in the files, then call commit. If you can't resolve it, send the reader an inbox thread \
             (`inbox_send`) naming the files, and wait for their answer.\n"
        );
        Ok(false)
    }

    /// `.anvil-goals/<slug>/` in the worktree: the brief and the setup stages, kept out of Git by the repository's
    /// exclude, never by a global rule (a global `goals` once hid a source folder of that name).
    async fn write_copy(&self, worktree: &Path) -> Result<(), AppError> {
        let dir = worktree.join(BRIEFS).join(&self.slug);
        let fail = |e: std::io::Error| {
            AppError::Precondition(format!("Cannot write {}: {e}", dir.display()))
        };
        tokio::fs::create_dir_all(&dir).await.map_err(fail)?;
        tokio::fs::write(dir.join("brief.md"), &self.brief)
            .await
            .map_err(fail)?;
        for (stage, markdown) in &self.stages {
            tokio::fs::write(dir.join(format!("{stage}.md")), markdown)
                .await
                .map_err(fail)?;
        }
        let wt = worktree.to_string_lossy();
        let common = git_text(
            &wt,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?;
        let exclude = Path::new(&common).join("info").join("exclude");
        let line = format!("/{BRIEFS}/");
        let old = tokio::fs::read_to_string(&exclude)
            .await
            .unwrap_or_default();
        if !old.lines().any(|l| l == line) {
            if let Some(parent) = exclude.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(fail)?;
            }
            let sep = if old.is_empty() || old.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            tokio::fs::write(&exclude, format!("{old}{sep}{line}\n"))
                .await
                .map_err(fail)?;
        }
        Ok(())
    }
}

/// The worktree folder holding each goal's brief and setup stages, excluded from Git by Anvil itself.
pub(crate) const BRIEFS: &str = ".anvil-goals";

/// The brief's part for a goal its repository session set up: its issue's text, and the files beside the brief that
/// hold what the reader decided.
fn setup_record(body: &str, got: &GetGoalResponse) -> String {
    let decided: String = [
        ("interview", "the questions and the reader's answers"),
        ("facts", "the facts, with the reader's feedback"),
        ("plan", "the approved plan, with the reader's feedback"),
    ]
    .iter()
    .filter(|(stage, _)| got.stages.iter().any(|s| s.stage == *stage))
    .map(|(stage, what)| format!("- `{stage}.md`: {what}\n"))
    .collect();
    format!(
        "\n## The issue\n\n{}\n\n## What the reader decided\n\nThe reader set this goal up with the repository \
         session, before this session existed. Read what they settled, in the files beside this one, and build from it \
         without reopening it:\n\n{decided}",
        body.trim()
    )
}

/// `brief.md`: what the group session reads first (grill decision 8). `record` ([`setup_record`]) and `comments` (the
/// issue's, `issues::comments`) are for a goal whose work session didn't set it up; "" for none.
fn brief(
    got: &GetGoalResponse,
    plan: &Plan,
    facts: &[Value],
    n: i64,
    record: &str,
    comments: &str,
) -> String {
    let goal = got.goal.as_option().cloned().unwrap_or_default();
    let mine = plan.groups.iter().find(|g| i64::from(g.n) == n);
    let title = mine.map(|g| g.title.as_str()).unwrap_or_default();
    let mut out = format!(
        "# Group {n} of {}: {title}\n\n## The goal\n\n{}\n\nThe goal is done when every group's steps pass. This \
         group closes when every step below passes and finish_group passes; its answer says what comes next: the goal's \
         next group in this session and worktree, or this pull request's final gate first.\n",
        goal.slug, goal.title
    );
    out += record;
    if let Some(g) = mine {
        if !g.summary.trim().is_empty() {
            out += &format!("\n## This group\n\n{}\n", g.summary.trim());
        }
        if !comments.is_empty() {
            out += "\nThe issue's comments under \"Comments, oldest first\" below win over its text above: they hold the \
                    decisions made after it was written.\n";
        }
        out += "\n### Steps\n\n";
        // A one-shot's plan stage never gains steps: once approved they are only in goal_steps (the response's).
        let approved: Vec<plan::Step> = got
            .groups
            .iter()
            .find(|x| i64::from(x.n) == n)
            .map(|x| {
                x.steps
                    .iter()
                    .map(|s| plan::Step {
                        id: s.id.clone(),
                        text: s.text.clone(),
                        verify: (!s.manual).then(|| s.verify.clone()),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let steps = if g.steps.is_empty() {
            &approved
        } else {
            &g.steps
        };
        if steps.is_empty() {
            out += &format!(
                "None yet (a one-shot). Write them in your plan, one per line, as `{}`; the approved plan's step \
                 lines become this group's steps ({n}.1, {n}.2…).\n",
                plan::STEP_LINE
            );
        }
        for s in steps {
            let check = match &s.verify {
                Some(v) => format!("`{v}`"),
                None => "evidence (you check it and say what you saw)".into(),
            };
            out += &format!("- [ ] {} {} — verify: {check}\n", s.id, s.text);
        }
    }
    if !comments.is_empty() {
        out += &format!("\n{}\n", comments.trim());
    }
    let text = |id: &str| {
        facts
            .iter()
            .find(|f| f["id"] == id)
            .map(|f| {
                format!(
                    "{} (test: {})",
                    f["text"].as_str().unwrap_or_default(),
                    f["test"].as_str().unwrap_or_default()
                )
            })
            .unwrap_or_default()
    };
    let delivered: Vec<&String> = mine.map(|g| g.facts.iter().collect()).unwrap_or_default();
    if !delivered.is_empty() {
        out += "\n### Facts this group makes true\n\n";
        for id in &delivered {
            out += &format!("- {id}: {}\n", text(id));
        }
    }
    let others: Vec<&Value> = facts
        .iter()
        .filter(|f| !delivered.iter().any(|d| f["id"] == d.as_str()))
        .collect();
    if !others.is_empty() {
        out += "\n### The other groups' facts\n\n";
        for f in others {
            let t = f["text"].as_str().unwrap_or_default();
            out += &format!(
                "- {}: {} (test: {})\n",
                f["id"].as_str().unwrap_or_default(),
                t.lines().next().unwrap_or_default(),
                f["test"].as_str().unwrap_or_default()
            );
        }
    }
    if !plan.references.is_empty() {
        out += &format!("\n## References\n\n{}\n", plan.references);
    }
    let earlier: Vec<&GoalGroup> = got.groups.iter().filter(|g| i64::from(g.n) < n).collect();
    if !earlier.is_empty() {
        out += "\n## Earlier groups\n\n";
        for g in earlier {
            let outcome = match (g.pr_url.as_str(), g.done_by.as_str()) {
                (url, _) if !url.is_empty() => url.to_owned(),
                (_, "reader") => format!(
                    "Group done, not merged{}",
                    if i64::from(g.n) == n - 1 {
                        ": you start from the goal's branch if its worktree is still there, else from the default \
                         branch"
                    } else {
                        ""
                    }
                ),
                _ => g.state.replace('_', " "),
            };
            out += &format!("- Group {}: {} — {outcome}\n", g.n, g.title);
            for d in got.deviations.iter().filter(|d| d.group_n == g.n) {
                out += &format!("  - Deviation: {}\n", d.text);
            }
        }
    }
    if !got.corrections.is_empty() {
        out += "\n## Corrections (they win over the facts and the plan)\n\n";
        for c in &got.corrections {
            out += &format!("- {}\n", c.text);
        }
    }
    out += "\n## The plan\n\nPlan the group against the code and propose it with propose_steps: the goal plan's own \
            steps and facts, word for word, are approved at once; a plan that departs waits for a decision in Anvil. The \
            approved plan is group-plan.md beside this brief: its steps replace the steps above, and complete_step \
            refuses until then. group_status shows the decision and its feedback.\n";

    out += "\n## How to finish\n\n\
            1. Work the steps in order. Commit with the commit tool: your sandbox can't write the repository's .git.\n\
            2. After each step, call complete_step with its id: Anvil runs its verify command here. A failing verify \
            returns its output; fix the cause and call complete_step again.\n\
            3. A step with no command (evidence): check it yourself and call complete_step with `evidence`, what you \
            checked and saw.\n\
            4. Call record_deviation when the work departs from the plan. Record a bug, an idea or a correction \
            with issue_create, never in a file.\n\
            5. When every step passes and everything is committed, call finish_group with short notes for the goal \
            page: Anvil runs the tests your commits touch, then one review, and pushes to its PR when it \
            closes the group. Failing tests: fix and call it again. Findings: call record_verdicts first, then fix \
            every Confirmed and Partly one with a test, then call finish_group again (the touched tests only). When it \
            says finished, do what its answer says next: the goal's next group, or after the last one on this pull request \
            final_gate, then write_pr_description.\n";
    out
}

/// The goal's PR: its title (`WIP:` until its work session writes its description) and the description it opens
/// with, the same for every group.
#[derive(Clone)]
pub(super) struct Pr {
    pub(super) title: String,
    pub(super) body: String,
}

/// The goal's issue as its PR and branch name it: its body, its reference on the PR's forge when it was filed there,
/// and its Anvil key.
#[derive(Default)]
pub(super) struct GoalIssue {
    pub(super) body: String,
    pub(super) forge: Option<String>,
    pub(super) key: String,
}

impl GoalIssue {
    /// The PR's line naming the Anvil key, or "".
    pub(super) fn line(&self) -> String {
        match self.key.as_str() {
            "" => String::new(),
            key => format!("\nAnvil issue {key}\n"),
        }
    }
}

/// The PR's text: the goal's title and its approved goal plan (`plan`; empty for a one-shot, whose issue's first line
/// stands for it), the forge's own issue reference (`issue.forge`): `Closes` for a one-group goal, `Part of`
/// otherwise, so no group's merge closes a goal half built; and the Anvil key.
fn pr_text(got: &GetGoalResponse, plan: &str, issue: &GoalIssue, n: i64) -> Pr {
    let goal = got.goal.as_option().cloned().unwrap_or_default();
    // A PR that holds one group of several is titled by it too.
    let mine = got.groups.iter().find(|g| i64::from(g.n) == n);
    let alone = |g: &&GoalGroup| {
        let shares = |o: &GoalGroup| o.n != g.n && !g.branch.is_empty() && o.branch == g.branch;
        got.groups.len() > 1 && !got.groups.iter().any(shares)
    };
    let title = match mine.filter(|_| goal.prs == GoalPrs::GOAL_PRS_PER_GROUP) {
        Some(g) if alone(&g) => format!("WIP: {}: {}", goal.title, g.title),
        _ => format!("WIP: {}", goal.title),
    };
    let mut body = format!("**{}**\n", goal.title);
    let line = || {
        let mut lines = issue.body.lines().map(str::trim);
        lines.find(|l| !l.is_empty()).unwrap_or_default()
    };
    let built = match plan.trim() {
        "" => line(),
        plan => plan,
    };
    if !built.is_empty() {
        body += &format!("\n{built}\n");
    }
    if let Some(forge) = &issue.forge {
        let verb = if got.groups.len() == 1 {
            "Closes"
        } else {
            "Part of"
        };
        body += &format!("\n{verb} {forge}\n");
    }
    body += &issue.line();
    Pr { title, body }
}

/// The goal's issue as a Forgejo reference from a PR in `repo`: `#N` in the same repository, `owner/name#N` in
/// another; `None` for an issue never filed (no `…/owner/name/issues/N` url).
fn issue_ref(forgejo_url: &str, repo: &str) -> Option<String> {
    let (path, number) = forgejo_url.trim_end_matches('/').rsplit_once("/issues/")?;
    number.parse::<u64>().ok()?;
    let mut parts = path.rsplitn(3, '/');
    let (name, owner) = (parts.next()?, parts.next()?);
    let issue_repo = format!("{owner}/{name}");
    Some(if issue_repo == repo {
        format!("#{number}")
    } else {
        format!("{issue_repo}#{number}")
    })
}

/// Close's checks: a clean tree, and every commit since the base the reader's own, with no co-author.
/// The group's worktree must be on its branch: after a failed restore from the base comparison it may be detached,
/// and its HEAD is then not the branch Close would push.
pub(super) async fn on_branch(worktree: &str, branch: &str, tool: &str) -> Result<(), AppError> {
    if git_text(worktree, &["branch", "--show-current"]).await? == branch {
        return Ok(());
    }
    Err(AppError::Precondition(format!(
        "The worktree isn't on branch {branch}: only the reader can check it out (git checkout {branch}). Ask \
         with inbox_send, then call {tool} again."
    )))
}

/// Whether a commit's message has a `Co-Authored-By` trailer: the commits are the reader's alone.
fn co_authored(message: &str) -> bool {
    message
        .lines()
        .any(|l| l.trim().to_ascii_lowercase().starts_with("co-authored-by:"))
}

pub(super) async fn check_commits(worktree: &str, base: &str) -> Result<(), AppError> {
    let status = git_text(worktree, &["status", "--porcelain"]).await?;
    if !status.is_empty() {
        return Err(AppError::Precondition(format!(
            "Refused: commit or remove these first.\n{status}"
        )));
    }
    let me = git_text(worktree, &["config", "user.email"])
        .await
        .unwrap_or_default();
    if me.is_empty() {
        return Err(AppError::Precondition(
            "Refused: set git config user.email, so the commits can be checked as yours.".into(),
        ));
    }
    let range = format!("{base}..HEAD");
    // First parent: a merge of the default branch is checked, not the commits it brings in.
    let log = git_text(
        worktree,
        &[
            "log",
            "--first-parent",
            "--format=%H%x1f%ae%x1f%B%x1e",
            &range,
        ],
    )
    .await?;
    let mut problems = vec![];
    for record in log.split('\x1e').map(str::trim).filter(|r| !r.is_empty()) {
        let mut parts = record.splitn(3, '\x1f');
        let (sha, email, body) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let short = &sha[..sha.len().min(10)];
        if !email.eq_ignore_ascii_case(&me) {
            problems.push(format!("{short}: authored by {email}, not {me}"));
        }
        if co_authored(body) {
            problems.push(format!("{short}: has a Co-Authored-By trailer"));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::Precondition(format!(
            "Refused: rewrite these commits, which only the reader can do: ask with inbox_send, then call this again.\n- {}",
            problems.join("\n- ")
        )));
    }
    Ok(())
}

/// The worktree's own index file.
async fn own_index(worktree: &str) -> Result<PathBuf, AppError> {
    let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    Ok(git_text(worktree, &args).await?.into())
}

/// Cancel's patch: the group's work since its base, committed and not, untracked files included. Empty: nothing to
/// save, and no file.
async fn save_patch(r: &Running, data: &Path) -> Result<String, AppError> {
    let wt = r.worktree.as_str();
    let index = own_index(wt).await?;
    crate::local::add_all(wt, &index, &["--intent-to-add"], &[], &[]).await?;
    let from = match git_text(wt, &["merge-base", "HEAD", &r.base]).await {
        Ok(sha) if !sha.is_empty() => sha,
        _ => r.base.clone(),
    };
    let diff = crate::local::git(wt, &["diff", "--binary", &from]).await?;
    if diff.is_empty() {
        return Ok(String::new());
    }
    let head = git_text(wt, &["rev-parse", "--short", "HEAD"]).await?;
    let dir = data.join("patches");
    // The time too: a restart from the same base has the same HEAD, and a second Cancel must not overwrite the first.
    let path = dir.join(format!("{}-{}-{head}-{}.patch", r.goal, r.n, now_ms()));
    let fail =
        |e: std::io::Error| AppError::Precondition(format!("Cannot write {}: {e}", path.display()));
    tokio::fs::create_dir_all(&dir).await.map_err(fail)?;
    tokio::fs::write(&path, diff).await.map_err(fail)?;
    Ok(path.to_string_lossy().into_owned())
}

impl GoalsServer {
    /// Anvil's data directory: the database's folder.
    pub(super) fn data_dir(&self) -> PathBuf {
        self.pool
            .connect_options()
            .get_filename()
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    }

    /// The running group a session works on.
    async fn running(&self, session: &str) -> Result<Running, AppError> {
        let row: Option<(String, i64, String, String, String, String)> = sqlx::query_as(
            "SELECT gg.goal_id, gg.n, gg.worktree, gg.base, gg.branch, g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE gg.session_id = ? AND gg.state = 'running'",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let (goal, n, worktree, base, branch, cwd) = row.ok_or_else(|| {
            AppError::Precondition("This session works on no running group.".into())
        })?;
        Ok(Running {
            goal,
            n,
            worktree,
            base,
            branch,
            cwd,
        })
    }

    /// The group a session works on: its running one, or its goal's last while the final gate's findings are fixed.
    async fn running_or_at_gate(&self, session: &str) -> Result<Running, AppError> {
        match self.at_gate(session).await? {
            Some(r) => Ok(r),
            None => self.running(session).await,
        }
    }

    /// The running group `session` builds, once its plan is approved: complete_step, finish_group and
    /// record_deviation wait for that.
    pub(super) async fn building(&self, session: &str) -> Result<Running, AppError> {
        let r = self.running(session).await?;
        let planned: Option<i64> =
            sqlx::query_scalar("SELECT planned_ms FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&r.goal)
                .bind(r.n)
                .fetch_one(self.pool())
                .await?;
        if planned.is_none() {
            return Err(AppError::Precondition(format!(
                "Group {}'s plan isn't approved yet: plan it, propose its plan (propose_steps) and wait for the \
                 decision before building.",
                r.n
            )));
        }
        Ok(r)
    }

    /// `goal`'s running groups, read before its end changes their state: what its cleanup cancels.
    pub(super) async fn running_groups(&self, goal: &str) -> Result<Vec<Running>, AppError> {
        let rows: Vec<(String, i64, String, String, String, String)> = sqlx::query_as(
            "SELECT gg.goal_id, gg.n, gg.worktree, gg.base, gg.branch, g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE gg.goal_id = ? AND gg.state = 'running' ORDER BY gg.n",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(goal, n, worktree, base, branch, cwd)| Running {
                goal,
                n,
                worktree,
                base,
                branch,
                cwd,
            })
            .collect())
    }

    /// A finished goal's cleanup, off the loop: a finish_group's wait is told to stop now, then each of `running` is
    /// cancelled, and each of `kept` (a closed group's worktree, by group number) is removed. The cancels and the
    /// removals come back for the loop to record.
    pub(super) async fn end_cleanup(
        &self,
        goal: &str,
        running: Vec<Running>,
        kept: Vec<(i64, String, String)>,
        actor: &Actor,
    ) -> impl std::future::Future<Output = CleanedUp> + Send + 'static {
        let review = if running.is_empty() {
            None
        } else {
            finish::review_for_goal(&self.pool, &self.terminals, goal)
                .await
                .ok()
                .flatten()
        };
        let stop = self.stops.get(goal);
        if let Some(tx) = stop {
            tx.send_replace(true);
        }
        let wait_active = stop.is_some();
        let (pool, data) = (self.pool.clone(), self.data_dir());
        let (terminals, inbox, forges) = (
            self.terminals.clone(),
            self.inbox.clone(),
            self.forges.clone(),
        );
        let (goal, actor) = (goal.to_owned(), actor.clone());
        async move {
            let cancels = cancel_goal_groups(
                &pool,
                &terminals,
                &inbox,
                &forges,
                data.clone(),
                running,
                review,
                wait_active,
            )
            .await;
            let removals = kept
                .into_iter()
                .map(|(n, worktree, cwd)| Removal {
                    goal: goal.clone(),
                    n,
                    cwd,
                    worktree,
                    branch: String::new(),
                    merged: String::new(),
                    actor: actor.clone(),
                })
                .collect();
            CleanedUp {
                cancels,
                removed: remove_worktrees(removals, data).await,
            }
        }
    }

    /// The cancelling of one running group: signal a finish_group to stop now, withdraw its waiting plan, then off the
    /// loop stop its review, end its work session when the worktree goes, and reset the group to not_started.
    async fn cancel_group_off_loop(
        &mut self,
        r: Running,
    ) -> impl std::future::Future<Output = Result<Cancelled, AppError>> + Send + 'static {
        let review = finish::review_for_goal(&self.pool, &self.terminals, &r.goal)
            .await
            .ok()
            .flatten();
        // The group's plan waiting for a decision goes with it; the session may stay, on the goal's next group.
        if let Ok(session) = sqlx::query_scalar::<_, String>(
            "SELECT session_id FROM goal_groups WHERE goal_id = ? AND n = ?",
        )
        .bind(&r.goal)
        .bind(r.n)
        .fetch_one(self.pool())
        .await
        {
            self.board.withdraw(&session).await;
        }
        let wait_active = self.stops.contains_key(&r.goal);
        if wait_active && let Some(tx) = self.stops.get(&r.goal) {
            tx.send_replace(true);
        }
        let (pool, data) = (self.pool.clone(), self.data_dir());
        let (terminals, inbox, forges) = (
            self.terminals.clone(),
            self.inbox.clone(),
            self.forges.clone(),
        );
        async move {
            cancel_group_now(
                &pool,
                &terminals,
                &inbox,
                &forges,
                data,
                r,
                review,
                wait_active,
            )
            .await
        }
    }

    /// The text of the PR group `n` works on.
    pub(super) async fn pr_text(&self, goal: &str, n: i64) -> Result<Pr, AppError> {
        let got = self.get(goal).await?;
        let g = got.goal.as_option().cloned().unwrap_or_default();
        let plan_md = self.approved_plan(goal).await?;
        let issue = self.goal_issue(&g).await?;
        Ok(pr_text(&got, &plan_md, &issue, n))
    }

    /// The goal plan as approved ("": none is).
    pub(super) async fn approved_plan(&self, goal: &str) -> Result<String, AppError> {
        Ok(self
            .latest(goal, "plan")
            .await?
            .filter(|(_, j)| {
                matches!(
                    j["decision"].as_str(),
                    Some("approved" | "approved_with_feedback")
                )
            })
            .and_then(|(_, j)| j["proposal"]["markdown"].as_str().map(str::to_owned))
            .unwrap_or_default())
    }

    /// The goal's issue, read through the issues actor (`GoalIssue`).
    pub(super) async fn goal_issue(
        &self,
        g: &crate::proto::anvil::v1::Goal,
    ) -> Result<GoalIssue, AppError> {
        if g.issue_id.is_empty() {
            return Ok(Default::default());
        }
        let issue = self
            .issues
            .get(&g.issue_id)
            .await?
            .issue
            .as_option()
            .cloned()
            .unwrap_or_default();
        let repo = crate::local::issues::repo_of(self.pool(), &g.cwd).await;
        Ok(GoalIssue {
            forge: issue_ref(&issue.forgejo_url, &repo),
            body: issue.body,
            key: issue.key,
        })
    }

    /// The group's next open step: its id and verify command (`None`: manual).
    async fn has_steps(&self, goal: &str, n: i64) -> Result<bool, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL)",
        )
        .bind(goal)
        .bind(n)
        .fetch_one(self.pool())
        .await?)
    }

    pub(super) async fn next_step(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Option<(String, Option<String>)>, AppError> {
        Ok(sqlx::query_as(
            "SELECT id, verify FROM goal_steps WHERE goal_id = ? AND group_n = ? AND done_ms IS NULL \
             AND replaced_ms IS NULL \
             ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER) LIMIT 1",
        )
        .bind(goal)
        .bind(n)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Who drives the goal's work session: no one watching while the goal is its queue's running item, else the reader.
    pub(super) async fn driver_for(&self, goal: &str) -> Result<Driver, sqlx::Error> {
        let queued: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goals g JOIN work_queue w ON w.state = ?2 \
             AND (w.goal_id = g.id OR w.issue_id = g.issue_id OR w.lane_id = g.lane_id) WHERE g.id = ?1)",
        )
        .bind(goal)
        .bind(work::Stage::Running.as_str())
        .fetch_one(self.pool())
        .await?;
        Ok(if queued {
            Driver::Unattended
        } else {
            Driver::Steered
        })
    }

    /// The goal's live work session builds its groups: a start takes it, resumed (when paused, at rest or crashed) as `driver_for` decides.
    /// A running one driven otherwise is paused and resumed so: its launch gives it what that driver gets. With it,
    /// whether it was relaunched. `None`: none is live, and the start makes one.
    async fn work_driver(&self, goal: &str) -> Result<Option<(String, bool)>, AppError> {
        let Some((session, state)) = self.live_work_session(goal).await? else {
            return Ok(None);
        };
        let relaunched = self
            .drive_as(&session, state, self.driver_for(goal).await?)
            .await?;
        Ok(Some((session, relaunched)))
    }

    /// The goal's work session and its state, while it is live (running, paused, at rest or crashed): a start goes to it.
    pub(super) async fn live_work_session(
        &self,
        goal: &str,
    ) -> Result<Option<(String, SessionState)>, AppError> {
        let session: Option<String> = sqlx::query_scalar(
            "SELECT session_id FROM goals WHERE id = ? AND COALESCE(session_id, '') != ''",
        )
        .bind(goal)
        .fetch_optional(self.pool())
        .await?;
        let Some(session) = session else {
            return Ok(None);
        };
        let Some((Purpose::Work, state)) = self.terminals.purpose_session_state(&session).await?
        else {
            return Ok(None);
        };
        Ok(state.live().then_some((session, state)))
    }

    /// Live work session `session` (in `state`) driven by `driver` from now on: resumed so when paused or at rest, paused and
    /// resumed so when it runs driven otherwise. Whether it was relaunched.
    pub(super) async fn drive_as(
        &self,
        session: &str,
        state: SessionState,
        driver: Driver,
    ) -> Result<bool, AppError> {
        let now = self.terminals.driver(session).await?;
        match state {
            SessionState::Paused | SessionState::Awaiting | SessionState::Crashing => {}
            SessionState::Running if now != Some(driver) => {
                self.terminals
                    .end(session, SessionState::Paused.as_str())
                    .await?;
            }
            _ => return Ok(false),
        }
        self.terminals.resume_as(session, driver).await?;
        Ok(true)
    }

    async fn prepare_start(&self, m: &goal::StartGroup) -> Result<StartJob, AppError> {
        let kind = Kind::parse(&m.kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| {
                AppError::Invalid(format!("Start with claude or pi, not {:?}.", m.kind))
            })?;
        self.refuse_finished(&m.goal_id).await?;
        if self.busy.contains(&m.goal_id) {
            return Err(AppError::Precondition(
                "This goal's group is starting, closing or verifying a step: try again in a moment.".into(),
            ));
        }
        let got = self.get(&m.goal_id).await?;
        if m.model.is_some() && !got.goal.starts_session {
            return Err(AppError::Precondition(
                "The goal's work session is live and keeps its model: start the group without one."
                    .into(),
            ));
        }
        let goal = got.goal.as_option().cloned().unwrap_or_default();
        let Some(group) = got.groups.iter().find(|g| i64::from(g.n) == m.n) else {
            return Err(AppError::Invalid("No such group.".into()));
        };
        if !group.locked.is_empty() {
            return Err(AppError::Precondition(group.locked.clone()));
        }
        let previous = got.groups.iter().find(|g| i64::from(g.n) == m.n - 1);
        // A PR that passed its gate takes no more groups, whatever the goal's choice is now. A group cancelled on its own
        // branch goes back to it, whatever the goal's choice is now: its PR is still open.
        let own = m.n > 1
            && (goal.prs == GoalPrs::GOAL_PRS_PER_GROUP
                || !group.branch.is_empty()
                    && previous.is_some_and(|p| p.branch != group.branch)
                || sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND n = ? - 1 AND ends_pr = 1)",
                )
                .bind(&m.goal_id)
                .bind(m.n)
                .fetch_one(self.pool())
                .await?);
        // Without the earlier group's worktree (removed by hand, or by an older build), the group starts a branch of
        // its own: from that group's while its PR waits (closed), else from the default branch. A Group done branch
        // may never have been pushed or reviewed, so neither its commits nor a PR into it are this group's.
        let base = if own {
            // Merged work is in the default branch already. The latest closed group's that isn't is the branch below, its PR
            // open, closed unmerged or never opened, so no group's work drops out of the stack.
            sqlx::query_scalar(
                "SELECT branch FROM goal_groups WHERE goal_id = ? AND n < ? AND branch != '' \
                 AND (state = 'closed' OR state = 'done' AND pr_number IS NOT NULL AND done_by != 'merge') \
                 ORDER BY n DESC LIMIT 1",
            )
            .bind(&m.goal_id)
            .bind(m.n)
            .fetch_optional(self.pool())
            .await?
        } else {
            previous
                .filter(|p| p.state == "closed" && !p.branch.is_empty())
                .map(|p| p.branch.clone())
        };
        let plan: Plan = self
            .latest(&m.goal_id, "groups")
            .await?
            .and_then(|(_, j)| serde_json::from_value(j).ok())
            .unwrap_or_default();
        let facts = self.accepted_facts(&m.goal_id).await?;
        // The work session of a one-shot, or of a goal its repository session set up, never read the issue: its brief
        // has the comments, as they are now, and for the second its text and where the setup's record is.
        let by_repository = goal.setup_by == GoalSetupBy::GOAL_SETUP_BY_REPOSITORY;
        let (mut record, mut comments) = (String::new(), String::new());
        if by_repository || self.was_one_shot(&m.goal_id).await? {
            let issue = self.issues.get(&goal.issue_id).await?;
            comments = crate::local::issues::comments(&issue.events);
            if by_repository {
                record = setup_record(&issue.issue.body, &got);
            }
        }
        let brief = brief(&got, &plan, &facts, m.n, &record, &comments);
        let mut stages: Vec<(String, String)> = vec![];
        for s in &got.stages {
            match stages.iter_mut().find(|(name, _)| *name == s.stage) {
                Some(kept) => kept.1 = s.markdown.clone(),
                None => stages.push((s.stage.clone(), s.markdown.clone())),
            }
        }
        let earlier: Option<(String, String, String, Option<i64>, String)> = sqlx::query_as(
            "SELECT worktree, branch, done_by, pr_number, pr_url FROM goal_groups WHERE goal_id = ? AND n < ? \
             AND worktree != '' AND branch != '' AND state IN ('closed', 'done') ORDER BY n DESC LIMIT 1",
        )
        .bind(&m.goal_id)
        .bind(m.n)
        .fetch_optional(self.pool())
        .await?;
        let shared = earlier
            .filter(|(worktree, ..)| Path::new(worktree).is_dir())
            .map(|(worktree, branch, done_by, number, url)| Shared {
                worktree,
                branch,
                // A merged PR is finished: the branch's next commits open a new one at Close.
                pr: number.filter(|_| done_by != "merge").map(|n| (n, url)),
            });
        let keys = self.goal_issue(&goal).await?;
        let prefix = crate::local::issues::branch_prefix(&keys.key);
        Ok(StartJob {
            prefix,
            goal: m.goal_id.clone(),
            n: m.n,
            kind,
            cwd: goal.cwd,
            slug: goal.slug,
            data: self.data_dir(),
            base,
            own,
            command: self.terminals.command(kind).await?,
            model: match &m.model {
                Some(picked) => picked.trim().to_owned(),
                None => super::goal_model(self.pool(), &m.goal_id, kind).await?,
            },
            picked: m.model.is_some(),
            brief,
            stages,
            driver: None,
            work_as: self.driver_for(&m.goal_id).await?,
            tell: false,
            shared,
            unprepared: by_repository && goal.session_id.is_empty(),
            forges: self.forges.clone(),
        })
    }

    /// `group_status`: the group's steps with what each verify printed, and the next one.
    /// The draft gate: the group's plan-mode plan, kept as stage `draft` with its group, waits for the reader.
    pub(super) async fn propose_draft(
        &self,
        session: &str,
        markdown: &str,
    ) -> Result<Option<Proposal>, AppError> {
        // Only "no running group" means no gate; any other error (the database) refuses, so the plan isn't taken.
        let r = match self.running(session).await {
            Ok(r) => r,
            Err(AppError::Precondition(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let markdown = markdown.trim();
        if markdown.is_empty() {
            return Err(AppError::Invalid(
                "The plan is empty: write it, then propose it.".into(),
            ));
        }
        // Each step's cited paths, and its verify's paths and test lines, are checked in the worktree before the
        // reader sees the plan: a verify that runs nothing would pass nothing.
        let root = std::path::Path::new(&r.worktree);
        let exists = |p: &str| root.join(p).exists();
        let parsed = plan::group_plan(markdown, r.n as u32);
        let mut issues = parsed.clone().err().unwrap_or_default();
        issues.extend(plan::missing_paths(markdown, exists));
        issues.extend(plan::verify_issues(markdown, exists, |p| {
            std::fs::read_to_string(root.join(p)).ok()
        }));
        if !issues.is_empty() {
            issues.sort_by_key(|i| i.line);
            return Err(AppError::Invalid(format!(
                "refused: the plan has {} issue(s). Fix every one and propose it again.\n\n{}",
                issues.len(),
                plan::issues_text(&issues)
            )));
        }
        let proposed = parsed.unwrap_or_default();
        let departure = match plan::departure(&self.approved_group(&r.goal, r.n).await?, &proposed)
        {
            // No accepted fact to change (a one-shot has no setup): its plan's facts are its own words.
            Departure::Facts if !self.facts_accepted(&r.goal).await? => Departure::Steps,
            d => d,
        };
        let md = format!("# Draft: group {}\n\n{markdown}", r.n);
        let n = self
            .put_stage(
                session,
                &r.goal,
                "draft",
                &md,
                &json!({ "proposal": { "markdown": markdown, "group": r.n, "steps": proposed.steps },
                         "departure": departure.as_str() }),
            )
            .await?;
        let proposal = self.put_up(
            session,
            &r.goal,
            ProposalKind::Draft,
            n,
            Proposal {
                title: format!("Draft: group {}", r.n),
                body: markdown.to_owned(),
                body_html: anvil_core::markdown::render(markdown, &Default::default(), 1),
                json: json!({ "departure": departure.as_str() }).to_string(),
                ..Default::default()
            },
        );
        // The goal plan's own steps and facts, word for word: approved at once, as Anvil's decision. Made again after
        // a restart, it is decided already.
        if departure == Departure::Same {
            let decided: Option<String> = sqlx::query_scalar(
                "SELECT json_extract(json, '$.decision') FROM goal_stages WHERE goal_id = ? AND stage = 'draft' \
                 AND n = ?",
            )
            .bind(&r.goal)
            .bind(n)
            .fetch_optional(self.pool())
            .await?
            .flatten();
            if decided.is_none() {
                self.record_decision(
                    &proposal,
                    Decision::DECISION_APPROVE,
                    "",
                    Value::Null,
                    &[],
                    &Actor::System("anvil"),
                )
                .await?;
            }
        }
        Ok(Some(proposal))
    }

    /// Group `n`'s plan as the goal plan approved it: its steps and its accepted facts' lines. The live steps are the
    /// goal plan's only until something changes them: an earlier run's approved plan (a restart keeps its steps), a
    /// one-shot's own, a correction's added ones. Then, or with an approval condition still open, the group has no plan
    /// to match (its steps are empty), so a plan for it waits.
    async fn approved_group(&self, goal: &str, n: i64) -> Result<plan::GroupPlan, AppError> {
        let open_conditions: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL \
             AND condition = 1 AND done_ms IS NULL",
        )
        .bind(goal)
        .bind(n)
        .fetch_one(self.pool())
        .await?;
        let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, text, verify FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL \
             AND condition = 0 ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
        )
        .bind(goal)
        .bind(n)
        .fetch_all(self.pool())
        .await?;
        let facts = self.plan_facts(goal, n).await?;
        let live = plan::GroupPlan {
            steps: rows
                .into_iter()
                .map(|(id, text, verify)| plan::Step { id, text, verify })
                .collect(),
            facts: facts.clone(),
        };
        let approved = plan::GroupPlan {
            steps: self
                .planned_group(goal, n)
                .await?
                .map(|g| g.steps)
                .unwrap_or_default(),
            facts,
        };
        if open_conditions > 0 || plan::departure(&approved, &live) != Departure::Same {
            return Ok(plan::GroupPlan {
                steps: vec![],
                ..approved
            });
        }
        Ok(approved)
    }

    /// A group's plan was approved (`propose_steps`, decided): the plan goes to `.anvil-goals/<slug>/group-plan.md`,
    /// its conditions into the brief too, and the group is marked planned, so the session that proposed it builds it.
    /// Done before the waiting call is answered: the session reads the file once it is.
    pub(super) async fn start_act(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        markdown: &str,
        conditions: &[String],
        by: &Actor,
    ) -> Result<(), AppError> {
        let (slug, worktree): (String, String) = sqlx::query_as(
            "SELECT g.slug, gg.worktree FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ? AND gg.n = ? AND gg.session_id = ? AND gg.state = 'running'",
        )
        .bind(goal)
        .bind(n)
        .bind(session)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| AppError::Precondition("This plan's group is no longer planning.".into()))?;
        let dir = Path::new(&worktree).join(BRIEFS).join(&slug);
        let file = format!("{BRIEFS}/{slug}/group-plan.md");
        let after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL \
             AND condition = 0",
        )
        .bind(goal)
        .bind(n)
        .fetch_one(self.pool())
        .await?;
        let plan_md = plan::with_conditions(markdown, n as u32, after as u32, conditions);
        tokio::fs::create_dir_all(&dir)
            .await
            .and(tokio::fs::write(dir.join("group-plan.md"), plan_md).await)
            .map_err(|e| AppError::Precondition(format!("Cannot write {file}: {e}")))?;
        if !conditions.is_empty() {
            let brief_path = dir.join("brief.md");
            if let Ok(brief) = tokio::fs::read_to_string(&brief_path).await
                && let Err(e) = tokio::fs::write(
                    &brief_path,
                    plan::with_conditions(&brief, n as u32, after as u32, conditions),
                )
                .await
            {
                return Err(AppError::Precondition(format!(
                    "Cannot write {BRIEFS}/{slug}/brief.md: {e}"
                )));
            }
        }
        self.planned(goal, n, session, by).await
    }

    /// `correct_verify`: the next step's verify command is wrong (a path the repository doesn't track, a test line
    /// that moved), so the session proposes the right one with its reason. Decided like any proposal, by the reader
    /// or a point of contact in their place; approved, it replaces the step's verify and complete_step runs it.
    pub(super) async fn propose_verify(
        &self,
        session: &str,
        step: &str,
        verify: &str,
        reason: &str,
    ) -> Result<Proposal, AppError> {
        let r = self.running(session).await?;
        let (verify, reason) = (verify.trim(), reason.trim());
        if verify.is_empty() || reason.is_empty() {
            return Err(AppError::Invalid(
                "Give the corrected verify command and the reason the approved one is wrong."
                    .into(),
            ));
        }
        let old = match self.next_step(&r.goal, r.n).await? {
            Some((id, _)) if id != step => {
                return Err(AppError::Precondition(format!(
                    "Step {id} is next: only the next step's verify can be corrected."
                )));
            }
            Some((_, Some(old))) => old,
            Some(_) => {
                return Err(AppError::Invalid(format!(
                    "Step {step} has no verify command: check it yourself and complete_step it with evidence."
                )));
            }
            None => return Err(AppError::Precondition("Every step is done.".into())),
        };
        if old.trim() == verify {
            return Err(AppError::Invalid(
                "That is the step's verify command already.".into(),
            ));
        }
        let body = format!(
            "Step {step}'s approved verify:\n\n```sh\n{old}\n```\n\nCorrected:\n\n```sh\n{verify}\n```\n\nWhy: {reason}"
        );
        let n = self
            .put_stage(
                session,
                &r.goal,
                "verify",
                &format!("# Verify: step {step}\n\n{body}"),
                &json!({ "proposal": { "group": r.n, "step": step, "old": old, "verify": verify, "reason": reason } }),
            )
            .await?;
        Ok(self.put_up(
            session,
            &r.goal,
            ProposalKind::Verify,
            n,
            Proposal {
                title: format!("Verify: step {step}"),
                body_html: anvil_core::markdown::render(&body, &Default::default(), 1),
                body,
                ..Default::default()
            },
        ))
    }

    /// The decision on group `n`'s latest draft of this run and its feedback; `None` while none is decided.
    pub(super) async fn draft_decision(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Option<(String, String)>, AppError> {
        let drafts: Vec<String> = sqlx::query_scalar(
            "SELECT json FROM goal_stages WHERE goal_id = ? AND stage = 'draft' \
             AND json_extract(json, '$.cancelled') IS NULL ORDER BY n DESC",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        let latest = drafts
            .iter()
            .filter_map(|j| serde_json::from_str::<Value>(j).ok())
            .find(|j| j["proposal"]["group"].as_i64() == Some(n));
        Ok(latest.and_then(|j| {
            let decision = j["decision"].as_str()?.to_owned();
            Some((
                decision,
                j["feedback"].as_str().unwrap_or_default().to_owned(),
            ))
        }))
    }

    async fn group_status(&self, session: &str) -> Result<Value, AppError> {
        let r = self.running(session).await?;
        let draft = self.draft_decision(&r.goal, r.n).await?;
        let steps: Vec<StatusRow> = sqlx::query_as(
            "SELECT id, text, verify, done_ms, output, condition FROM goal_steps WHERE goal_id = ? AND group_n = ? \
             AND replaced_ms IS NULL \
             ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
        )
        .bind(&r.goal)
        .bind(r.n)
        .fetch_all(self.pool())
        .await?;
        let next = steps.iter().find(|s| s.3.is_none()).map(|s| s.0.clone());
        let waits = match &next {
            Some(step) => self.step_wait(&r.goal, step).await?.map(|w| w.what()),
            None => None,
        };
        Ok(json!({
            "goal": r.goal,
            "group": r.n,
            "state": "running",
            "worktree": r.worktree,
            "branch": r.branch,
            "steps": steps.iter().map(|(id, text, verify, done, output, condition)| json!({
                "id": id,
                "text": text,
                "verify": verify.clone().unwrap_or_else(|| "manual".into()),
                "done": done.is_some(),
                "output": output,
                "condition": *condition != 0,
            })).collect::<Vec<_>>(),
            "next": next,
            // What the next step waits for (wait_for).
            "waits_for": waits,
            // The plan-mode plan's decision in Anvil, with the reader's feedback to work in.
            "draft": draft.map(|(decision, feedback)| json!({ "decision": decision, "feedback": feedback })),
        }))
    }

    async fn record_deviation(
        &self,
        session: &str,
        text: &str,
        condition: Option<&str>,
    ) -> Result<(), AppError> {
        let r = match self.at_gate(session).await? {
            Some(r) => r,
            None => self.building(session).await?,
        };
        let text = text.trim();
        if text.is_empty() {
            return Err(AppError::Invalid(
                "Say how the work departs from the plan.".into(),
            ));
        }
        let condition = condition.map(str::trim).filter(|c| !c.is_empty());
        let mut tx = crate::begin(self.pool()).await?;
        if let Some(id) = condition {
            let row: Option<(i64, Option<i64>)> = sqlx::query_as(
                "SELECT condition, done_ms FROM goal_steps WHERE goal_id = ? AND group_n = ? AND id = ? \
                 AND replaced_ms IS NULL",
            )
            .bind(&r.goal)
            .bind(r.n)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            match row {
                None => {
                    return Err(AppError::Precondition(format!(
                        "Step {id} is not a step of group {}.",
                        r.n
                    )));
                }
                Some((0, _)) => {
                    return Err(AppError::Precondition(format!(
                        "Step {id} is not an approval condition: call record_deviation without `condition` for a \
                         planned step."
                    )));
                }
                Some((1, Some(_))) => {
                    return Err(AppError::Precondition(format!(
                        "Condition {id} is already done."
                    )));
                }
                Some((1, None)) => {}
                Some(_) => {
                    return Err(AppError::Precondition(format!(
                        "Step {id} is not an approval condition."
                    )));
                }
            }
        }
        sqlx::query(
            "INSERT INTO goal_deviations (goal_id, group_n, text, created_ms) VALUES (?, ?, ?, ?)",
        )
        .bind(&r.goal)
        .bind(r.n)
        .bind(text)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        if let Some(id) = condition {
            let output = format!("Deviation: {text}");
            sqlx::query(
                "UPDATE goal_steps SET done_ms = ?, output = ? WHERE goal_id = ? AND group_n = ? AND id = ? \
                 AND replaced_ms IS NULL AND condition = 1 AND done_ms IS NULL",
            )
            .bind(now_ms())
            .bind(&output)
            .bind(&r.goal)
            .bind(r.n)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        let change = group_change(
            &r.goal,
            r.n,
            "deviation",
            Value::Null,
            json!({ "text": text, "condition": condition }),
        );
        ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        self.ledger.commit(tx).await
    }

    /// A correction's steps join group `n`'s, numbered after its last, while the group can still do them (not started
    /// or running): the group's finish refuses until they pass, as for its planned steps.
    async fn add_steps(&self, m: goal::AddSteps) -> Result<Vec<String>, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let state: Option<String> =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&m.goal)
                .bind(m.n)
                .fetch_optional(&mut *tx)
                .await?;
        match state.as_deref() {
            None => {
                return Err(AppError::Invalid(format!(
                    "This goal has no group {}.",
                    m.n
                )));
            }
            Some("not_started" | "running") => {}
            Some(s) => {
                return Err(AppError::Precondition(format!(
                    "Group {} is {s}: a correction adds steps only to a group not started or running. Name a later \
                     group, or record the work as an issue of its own.",
                    m.n
                )));
            }
        }
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL",
        )
        .bind(&m.goal)
        .bind(m.n)
        .fetch_all(&mut *tx)
        .await?;
        let last = ids
            .iter()
            .filter_map(|id| id.rsplit_once('.').and_then(|(_, k)| k.parse::<i64>().ok()))
            .max()
            .unwrap_or(0);
        let mut added = vec![];
        for (k, (text, verify)) in m.steps.iter().enumerate() {
            let id = format!("{}.{}", m.n, last + 1 + k as i64);
            sqlx::query("INSERT INTO goal_steps (goal_id, group_n, id, text, verify) VALUES (?, ?, ?, ?, ?)")
                .bind(&m.goal)
                .bind(m.n)
                .bind(&id)
                .bind(text)
                .bind(verify)
                .execute(&mut *tx)
                .await?;
            added.push(id);
        }
        let change = group_change(
            &m.goal,
            m.n,
            "steps",
            Value::Null,
            json!({ "steps": added, "correction": m.issue }),
        );
        ledger::record(&mut tx, &Actor::Session(m.session.clone()), change).await?;
        self.ledger.commit(tx).await?;
        Ok(added)
    }

    /// A group session asks the reader to tick a manual step, saying what to check: the inbox shows it until it's
    /// ticked. A later ask replaces the text and keeps the first time.
    async fn ask_reader(
        &self,
        goal: &str,
        n: i64,
        step: &str,
        ask: &str,
        session: &str,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let asked = sqlx::query(
            "UPDATE goal_steps SET asked_ms = COALESCE(asked_ms, ?), ask = ? WHERE goal_id = ? AND id = ? \
             AND ask != ? AND replaced_ms IS NULL",
        )
        .bind(now_ms())
        .bind(ask)
        .bind(goal)
        .bind(step)
        .bind(ask)
        .execute(&mut *tx)
        .await?;
        if asked.rows_affected() > 0 {
            let change = group_change(
                goal,
                n,
                "step",
                Value::Null,
                json!({ "step": step, "ask": ask }),
            );
            ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// The last run_tests made for a manual step, kept with it unless it was ticked meanwhile.
    pub(super) async fn keep_run(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        step: &str,
        run: &StepRun,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let kept = sqlx::query(
            "UPDATE goal_steps SET run_command = ?, run_passed = ?, run_output = ? \
             WHERE goal_id = ? AND id = ? AND done_ms IS NULL AND replaced_ms IS NULL",
        )
        .bind(&run.command)
        .bind(run.passed)
        .bind(&run.output)
        .bind(goal)
        .bind(step)
        .execute(&mut *tx)
        .await?;
        if kept.rows_affected() > 0 {
            let change = group_change(
                goal,
                n,
                "step_run",
                Value::Null,
                json!({ "step": step, "command": run.command, "passed": run.passed }),
            );
            ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// A repository session ticks its group's next manual step, with its evidence as the step's output.
    async fn tick_manual(
        &self,
        goal: &str,
        n: i64,
        step: &str,
        evidence: &str,
        session: &str,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query(
            "UPDATE goal_steps SET output = ?, done_ms = ? WHERE goal_id = ? AND id = ? AND done_ms IS NULL AND replaced_ms IS NULL",
        )
        .bind(evidence)
        .bind(now_ms())
        .bind(goal)
        .bind(step)
        .execute(&mut *tx)
        .await?;
        let change = group_change(
            goal,
            n,
            "step",
            Value::Null,
            json!({ "step": step, "done": true, "evidence": evidence }),
        );
        ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    /// The reader ticks the running group's next step: a manual one, or one with a verify command that can't pass
    /// (a command wrong for the platform), with their reason, which the PR shows instead of "verify passed". Or the
    /// point of contact does in their place (`contact`: its session and the corrected command it ran): a verify step
    /// only, with both a command and a reason, recorded as its decision.
    async fn tick_step(
        &self,
        goal: &str,
        step: &str,
        reason: &str,
        contact: Option<(String, String)>,
    ) -> Result<Option<String>, AppError> {
        let reason = reason.trim();
        let (by, command) = match &contact {
            Some((session, command)) => (session.as_str(), command.trim()),
            None => ("", ""),
        };
        let running: Option<(i64, String, Option<String>)> = sqlx::query_as(
            "SELECT n, verifying, session_id FROM goal_groups WHERE goal_id = ? AND state = 'running'",
        )
        .bind(goal)
        .fetch_optional(self.pool())
        .await?;
        let Some((n, checking, session)) = running else {
            return Err(AppError::Precondition(
                "No group of this goal is running.".into(),
            ));
        };
        if checking == step {
            return Err(AppError::Precondition(format!(
                "The agent is running step {step}'s verify now: wait for its result."
            )));
        }
        match self.next_step(goal, n).await? {
            Some((id, _)) if id != step => {
                return Err(AppError::Precondition(format!(
                    "Step {id} is next: tick that one first."
                )));
            }
            Some((id, Some(_))) if reason.is_empty() => {
                return Err(AppError::Invalid(format!(
                    "Step {id} has a verify command, which proves it: the agent completes it. Tick it yourself \
                     only with a reason (its verify can't pass)."
                )));
            }
            Some((id, None)) if contact.is_some() => {
                return Err(AppError::Invalid(format!(
                    "Step {id} has no verify command: the session checks it and passes its evidence."
                )));
            }
            Some(_) if contact.is_some() && (reason.is_empty() || command.is_empty()) => {
                return Err(AppError::Invalid(
                    "Give the corrected command you ran (`command`) and why the step's own verify can't pass \
                     (`reason`)."
                        .into(),
                ));
            }
            Some(_) => {}
            None => return Err(AppError::Precondition("Every step is done.".into())),
        }
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query(
            "UPDATE goal_steps SET done_ms = ?, ticked_reason = ?, ticked_by = ?, ticked_command = ? \
             WHERE goal_id = ? AND id = ? AND replaced_ms IS NULL",
        )
        .bind(now_ms())
        .bind(reason)
        .bind(by)
        .bind(command)
        .bind(goal)
        .bind(step)
        .execute(&mut *tx)
        .await?;
        let change = group_change(
            goal,
            n,
            "step",
            Value::Null,
            json!({ "step": step, "done": true, "reason": reason, "command": command }),
        );
        let actor = match by {
            "" => Actor::Reader,
            session => Actor::Session(session.to_owned()),
        };
        ledger::record(&mut tx, &actor, change).await?;
        self.ledger.commit(tx).await?;
        Ok(session)
    }

    /// Group done: a closed group counts as done without a merge, and the next group starts from its branch.
    /// The reader's way past any group, in any state but done: its work landed elsewhere, or it isn't needed. A running
    /// group's waiting plan is withdrawn; the goal's work session ends only when the worktree it runs in goes.
    pub(super) async fn group_done(&self, goal: &str, n: i64) -> Result<(), AppError> {
        self.refuse_finished(goal).await?;
        // A finish_group or a verify still works in the worktree, which Group done may remove.
        if self.busy.contains(goal) {
            return Err(AppError::Precondition(
                "finish_group or a step's verify is running for this goal: Stop it (or let it end), then Group done."
                    .into(),
            ));
        }
        // Read before the group is done: group 1 never started, so no group builds on the PR its approval opened.
        let unused = if n == 1 {
            self.unstarted_pr(goal).await?
        } else {
            None
        };
        let Some((state, session)) = self.mark_group_done(goal, n).await? else {
            return Err(AppError::Precondition("That group is already done.".into()));
        };
        if state == "running"
            && let Some(session) = &session
        {
            self.board.withdraw(session).await;
        }
        if goal_continues(self.pool(), goal, n).await? {
            if let Some((cwd, url)) = unused {
                self.withdraw_unused(goal, cwd, url);
            }
            return Ok(());
        }
        let (worktree, cwd): (String, String) = sqlx::query_as(
            "SELECT gg.worktree, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ? AND gg.n = ?",
        )
        .bind(goal)
        .bind(n)
        .fetch_one(self.pool())
        .await?;
        self.drop_unowned_worktree(goal, &cwd, unused.map(|(_, url)| url))
            .await;
        let rm = Removal {
            goal: goal.to_owned(),
            n,
            cwd,
            worktree,
            branch: String::new(),
            merged: String::new(),
            actor: Actor::Reader,
        };
        let removed = remove_worktree(rm, self.data_dir()).await;
        self.forget_worktrees(Ok(removed.into_iter().collect()))
            .await;
        Ok(())
    }
}

/// A closed group's worktree to remove off the loop (`remove_worktree`), and the merged branch to delete after it ("":
/// the branch stays).
pub struct Removal {
    pub(super) goal: String,
    pub(super) n: i64,
    pub(super) cwd: String,
    pub(super) worktree: String,
    pub(super) branch: String,
    /// The head its pull request merged at ("": not a merge).
    pub(super) merged: String,
    pub(super) actor: Actor,
}

/// What a goal's cleanup off the loop did, for the loop to record: its groups' cancels and its worktree removals.
pub struct CleanedUp {
    pub(super) cancels: Vec<Result<Cancelled, AppError>>,
    pub(super) removed: Vec<Removed>,
}

/// A worktree removed off the loop, for the loop to forget (`GoalsServer::forget_worktree`): its group, the worktree
/// and the patch of its uncommitted work ("": none).
pub struct Removed {
    pub(super) goal: String,
    pub(super) n: i64,
    pub(super) worktree: String,
    pub(super) patch: String,
    /// The branch kept, and the commits its pull request merged without ("": none).
    pub(super) left: Option<(String, String)>,
    pub(super) actor: Actor,
}

/// A closed group's worktree, kept since Close, goes once the group is done, its PR is closed or its goal ends: forced,
/// as its work is pushed and its build is ignored files. Work left uncommitted (a slip in the workflow) is saved first
/// as a patch, as Cancel saves a group's; if it can't be saved, the worktree is kept. Failing to remove it is logged;
/// the group's state doesn't wait on it. Then a merged branch is deleted, unless it holds commits the merge left out (a
/// fix the final gate hadn't pushed yet). Off the loop: what it removed comes back for
/// the loop to forget (`None`: nothing removed).
pub(super) async fn remove_worktree(rm: Removal, data: PathBuf) -> Option<Removed> {
    let removed = remove_worktree_files(&rm, &data).await;
    // Squashed (always on Local, often on Forgejo), so `-D`: git can't see the merge locally. After the worktree: git
    // won't delete a branch a worktree has checked out.
    let mut left = None;
    if !rm.branch.is_empty() {
        left = left_out(&rm).await;
        if let Some((branch, commits)) = &left {
            eprintln!("anvil: branch {branch} is kept, its PR merged without:\n{commits}");
        } else if let Err(e) = crate::local::git(&rm.cwd, &["branch", "-D", &rm.branch]).await {
            eprintln!("anvil: deleting merged branch {} failed: {e:?}", rm.branch);
        }
    }
    let patch = removed.or_else(|| left.as_ref().map(|_| String::new()))?;
    Some(Removed {
        left,
        goal: rm.goal,
        n: rm.n,
        worktree: rm.worktree,
        patch,
        actor: rm.actor,
    })
}

/// The merged branch and its commits that the merge doesn't have, if any. Against the head the PR merged at, or, when
/// someone else pushed that one, against what this checkout last pushed. Neither known: the branch is kept.
async fn left_out(rm: &Removal) -> Option<(String, String)> {
    let pushed = format!("refs/remotes/origin/{}", rm.branch);
    for seen in [rm.merged.as_str(), &pushed] {
        if seen.is_empty() {
            continue;
        }
        let range = format!("{seen}..refs/heads/{}", rm.branch);
        if let Ok(commits) = git_text(&rm.cwd, &["log", "--format=- %h %s", &range]).await {
            return (!commits.is_empty()).then(|| (rm.branch.clone(), commits));
        }
    }
    Some((
        rm.branch.clone(),
        "- (Anvil couldn't read which commits the merge has)".into(),
    ))
}

/// Each of `removals`, in turn, off the loop.
pub(super) async fn remove_worktrees(removals: Vec<Removal>, data: PathBuf) -> Vec<Removed> {
    let mut removed = vec![];
    for rm in removals {
        removed.extend(remove_worktree(rm, data.clone()).await);
    }
    removed
}

/// The worktree's files: its uncommitted work saved as a patch (returned), then the worktree removed. `None`: kept
/// (nothing to remove, or its work couldn't be saved, or git failed).
async fn remove_worktree_files(rm: &Removal, data: &Path) -> Option<String> {
    let (cwd, worktree) = (rm.cwd.as_str(), rm.worktree.as_str());
    if worktree.is_empty() {
        return None;
    }
    let mut patch = String::new();
    let removed = if Path::new(worktree).is_dir() {
        // From HEAD: the committed work is on the branch already, so only what isn't committed goes in the patch.
        let r = Running {
            goal: rm.goal.clone(),
            n: rm.n,
            worktree: worktree.to_owned(),
            base: "HEAD".into(),
            branch: String::new(),
            cwd: cwd.to_owned(),
        };
        match save_patch(&r, data).await {
            Ok(p) => patch = p,
            Err(e) => {
                eprintln!(
                    "anvil: saving {worktree}'s uncommitted work failed, so it is kept: {e:?}"
                );
                return None;
            }
        }
        crate::local::git(cwd, &["worktree", "remove", "--force", worktree]).await
    } else {
        // Deleted by hand: git forgets it.
        crate::local::git(cwd, &["worktree", "prune"]).await
    };
    if let Err(e) = removed {
        eprintln!("anvil: removing the worktree {worktree} failed: {e:?}");
        return None;
    }
    prune_volumes(cwd);
    Some(patch)
}

/// The goal is done: its issue, every issue it covers (`goal_covers`) and a lane goal's group issues left open (a
/// group the reader marked done), still open or in progress, close with the goal's last PR as evidence (or, with no
/// PR, a note that every group is done).
pub(super) async fn close_issue(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    goal: &str,
) -> Result<(), AppError> {
    let issues: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT i.id, i.state FROM goals g JOIN issues i ON i.id = g.issue_id WHERE g.id = ?1 UNION ALL \
         SELECT i.id, i.state FROM goal_covers c JOIN issues i ON i.id = c.issue_id WHERE c.goal_id = ?1 UNION ALL \
         SELECT i.id, i.state FROM goal_group_issues x JOIN issues i ON i.id = x.issue_id WHERE x.goal_id = ?1",
    )
    .bind(goal)
    .fetch_all(&mut **tx)
    .await?;
    let pr: Option<String> = sqlx::query_scalar(
        "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_url != '' ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_optional(&mut **tx)
    .await?;
    for (issue, state) in issues {
        if let Some(from) = state.filter(|s| s == "open" || s == "in_progress") {
            close_one(tx, actor, goal, &issue, &from, pr.as_deref()).await?;
        }
    }
    Ok(())
}

/// A lane goal's group `n` merged: the lane issues it names (`goal_group_issues`), still open or in progress, close
/// with its PR as evidence.
pub(super) async fn close_group_issues(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    goal: &str,
    n: i64,
    pr_url: &str,
) -> Result<(), AppError> {
    let issues: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT i.id, i.state FROM goal_group_issues x JOIN issues i ON i.id = x.issue_id \
         WHERE x.goal_id = ? AND x.group_n = ?",
    )
    .bind(goal)
    .bind(n)
    .fetch_all(&mut **tx)
    .await?;
    let pr = Some(pr_url).filter(|u| !u.is_empty());
    for (issue, state) in issues {
        if let Some(from) = state.filter(|s| s == "open" || s == "in_progress") {
            close_one(tx, actor, goal, &issue, &from, pr).await?;
        }
    }
    Ok(())
}

async fn close_one(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    goal: &str,
    issue: &str,
    from: &str,
    pr: Option<&str>,
) -> Result<(), AppError> {
    let (kind, reference, text) = match pr {
        Some(url) => ("pr", url, ""),
        None => ("note", "", "Its goal is done: every group is done."),
    };
    let now = now_ms();
    sqlx::query("UPDATE issues SET state = 'closed', updated_ms = ? WHERE id = ?")
        .bind(now)
        .bind(issue)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "INSERT INTO issue_evidence (issue_id, kind, ref, text, at_ms) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(issue)
    .bind(kind)
    .bind(reference)
    .bind(text)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let shown = if reference.is_empty() {
        text
    } else {
        reference
    };
    let change = Change {
        subject: Subject::Issue,
        id: issue,
        action: "state",
        from: json!({ "state": from }),
        to: json!({ "state": "closed", "goal": goal, "evidence": { "kind": kind, "text": shown } }),
    };
    ledger::record(tx, actor, change).await?;
    Ok(())
}

/// A closed group with a PR, waiting for it to merge.
#[derive(sqlx::FromRow)]
pub struct Waiting {
    pub(super) n: i64,
    pub(super) pr_number: i64,
    pub(super) pr_url: String,
    pub(super) branch: String,
    pub(super) worktree: String,
    pub(super) cwd: String,
    /// Its PR was closed at the last look.
    pub(super) pr_closed: bool,
}

/// `goal`'s closed groups waiting for their PRs to merge.
pub(super) async fn waiting(pool: &SqlitePool, goal: &str) -> Result<Vec<Waiting>, AppError> {
    Ok(sqlx::query_as(
        "SELECT gg.n, gg.pr_number, gg.pr_url, gg.branch, gg.worktree, g.cwd, gg.pr_closed FROM goal_groups gg \
         JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.goal_id = ? AND gg.state = 'closed' AND gg.pr_number IS NOT NULL ORDER BY gg.n",
    )
    .bind(goal)
    .fetch_all(pool)
    .await?)
}

/// What a waiting group's PR is, read where it lives.
pub enum PrRead {
    /// At this head, into this branch.
    Merged(String, String),
    /// Closed without a merge; the branch it went into.
    Closed(String),
    Open,
    /// Couldn't be read (signed out, unreachable, deleted): neither merged nor known unmerged.
    Unread,
}

/// A waiting group's PR as read off the loop, and who the change is by (its forge).
pub struct MergeRead {
    pub(super) w: Waiting,
    pub(super) by: Actor,
    pub(super) read: PrRead,
}

/// The merge check's read, off the loop: each waiting group's PR, read where its url says (one goal may hold PRs of
/// both homes). The loop applies it (`GoalsServer::apply_merges`).
pub(super) async fn read_merges(
    pool: SqlitePool,
    forges: Handle<Forges>,
    goal: String,
    waiting: Vec<Waiting>,
) -> Vec<MergeRead> {
    let mut reads: Vec<MergeRead> = vec![];
    for w in waiting {
        let (by, mut read) = read_one(&forges, &w.pr_url).await;
        // A forge closes the ones above a merged or given up one when that one's branch is deleted: not the reader's doing,
        // so the sync opens it again. Only the reader closes a Local one.
        let forge = crate::forge::local::parse_pr_url(&w.pr_url).is_none();
        if let PrRead::Closed(base) = &read
            && forge
            && !w.pr_closed
        {
            let merged =
                |r: &MergeRead| r.w.branch == *base && matches!(r.read, PrRead::Merged(..));
            let below = stack::over(&pool, &goal, base).await;
            if (reads.iter().any(merged) || matches!(below, Ok(true)))
                && matches!(stack::on_origin(&w.cwd, base).await, Ok(false))
            {
                read = PrRead::Open;
            }
        }
        reads.push(MergeRead { w, by, read });
    }
    reads
}

async fn read_one(forges: &Handle<Forges>, url: &str) -> (Actor, PrRead) {
    let unread = (Actor::System("anvil"), PrRead::Unread);
    let (home, at) = match crate::local::issues::stored_pr(forges, url).await {
        Ok(StoredPr::Found(home, at)) => (home, at),
        Ok(StoredPr::SignedOut) => return unread,
        Err(e) => {
            eprintln!("anvil: reading the PR {url} failed: {e:?}");
            return unread;
        }
    };
    let by = match home {
        PrHome::Forgejo(_) => Actor::System("forgejo"),
        PrHome::Local(_) => Actor::System("anvil"),
    };
    let repo = home.key();
    let forge = match forge_for(forges, &repo).await {
        Ok(forge) => forge,
        Err(e) => {
            eprintln!("anvil: no forge for {url}: {e:?}");
            return unread;
        }
    };
    // One unreadable PR (deleted, a renamed repository) doesn't hold up the others.
    match forge
        .pull(&repo, at, anvil_core::workbench::Role::Author)
        .await
    {
        Ok(pr) if pr.merged => (by, PrRead::Merged(pr.head_sha, pr.base_branch)),
        Ok(pr) if pr.state == anvil_core::workbench::PrState::Closed => {
            (by, PrRead::Closed(pr.base_branch))
        }
        Ok(_) => (by, PrRead::Open),
        Err(e) => {
            eprintln!("anvil: reading {url} failed: {e:?}");
            unread
        }
    }
}

/// The group's commits on the goal's PR: its text written (the PR opened when the goal has none, into the default
/// branch for a group on the goal's branch), then, on Forgejo, its branch pushed. A new PR's home is
/// the goal's (`next_home`; Local: nothing pushed); an existing PR's is its stored url's. Nothing
/// when there is nothing to publish.
async fn publish(
    r: &Running,
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    pr: &Pr,
) -> Result<Closed, AppError> {
    let (opened, url): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT pr_number, pr_url FROM goal_groups WHERE goal_id = ? AND n = ?")
            .bind(&r.goal)
            .bind(r.n)
            .fetch_one(pool)
            .await?;
    // No commits since the base (a group of manual steps): nothing to push or review; it closes as without a PR.
    let ahead = !git_text(&r.worktree, &["rev-list", &format!("{}..HEAD", r.base)])
        .await?
        .is_empty();
    let url = url.filter(|u| opened.is_some() && !u.is_empty());
    let home = match &url {
        Some(url) => match crate::local::issues::stored_pr(forges, url).await? {
            // The goal's PR is updated, never a second one opened: its `WIP:` before the push, only if it is off, so
            // the PR's CI runs once, for the push. Its description stays the placeholder until write_pr_description.
            StoredPr::Found(home, number) => {
                sync_pr(forges, &home.key(), number, pr).await?;
                Some(home)
            }
            StoredPr::SignedOut => return Err(crate::local::issues::sign_in_for(url)),
        },
        None if ahead => Some(home_to_open(pool, forges, &r.goal, &r.cwd).await?),
        None => None,
    };
    let pushed = ahead && matches!(home, Some(PrHome::Forgejo(_)));
    let mut opened = None;
    if pushed {
        // Anvil's git: the reader's pre-push hooks don't run.
        crate::local::git(&r.worktree, &["push", "--quiet", "-u", "origin", &r.branch]).await?;
    }
    if ahead
        && url.is_none()
        && let Some(home) = &home
    {
        let repo = home.key();
        let forge = forge_for(forges, &repo).await?;
        let into = pr_target(pool, forges, &r.goal, &r.cwd, (&r.branch, &r.base)).await?;
        let base = into.strip_prefix("origin/").unwrap_or(&into);
        let (number, url) = open_pull(&forge, &repo, &r.branch, base, pr)
            .await
            .map_err(|e| {
                AppError::Precondition(match home {
                    PrHome::Forgejo(_) => {
                        format!("The branch is pushed, but Forgejo refused the PR: {e}")
                    }
                    PrHome::Local(_) => format!("Anvil could not open the Local PR: {e}"),
                })
            })?;
        opened = Some((repo, number, url));
    }
    Ok(Closed { pushed, opened })
}

/// What Close did off the loop, for the loop to record: whether the branch went to origin (never on Local), and the PR
/// it opened (its repository, number and url).
pub struct Closed {
    pub(super) pushed: bool,
    pub(super) opened: Option<(String, i64, String)>,
}

/// Who waits for a Close running off the loop, and its group.
pub(super) struct Closing {
    to: ReplyTo<Result<(), AppError>>,
    r: Running,
}

/// Who waits for a step's verify running off the loop: its group, step and who asked.
pub(super) struct Verifying {
    to: ReplyTo<Result<(bool, String), AppError>>,
    r: Running,
    id: String,
    actor: Actor,
}

/// Close off the loop: the checks; when origin is on the configured Forgejo, the push and the PR. The worktree stays,
/// with its build, so a later fix is made there; it goes when the group is done or its PR is closed (`remove_worktree`).
/// The loop records it (`GoalsServer::close_running`).
async fn close(
    goals: Handle<GoalsServer>,
    r: Running,
    pool: SqlitePool,
    forges: Handle<Forges>,
    pr: Pr,
    finished: String,
) -> Result<Closed, AppError> {
    on_branch(&r.worktree, &r.branch, "group_close").await?;
    check_commits(&r.worktree, &r.base).await?;
    if git_text(&r.worktree, &["rev-parse", "HEAD"]).await? != finished {
        return Err(AppError::Precondition(
            "There are commits since finish_group passed: the session calls finish_group again first.".into(),
        ));
    }
    let pushing = now_ms();
    let closed = publish(&r, &pool, &forges, &pr).await?;
    let span = spans::Span::Push {
        local: !closed.pushed,
    };
    spans::ran(&goals, span, &r.goal, r.n, &finished, pushing);
    Ok(closed)
}

/// When a PR (`name`, and its `url` unless there is none) is out of `WIP:` with its CI ended well, each group's review
/// session checked that group's facts, so an inbox thread tells the reader it is ready to merge. Anvil is the author: a
/// notice, not a session's question, so the goal waits on the merge, not on an answer. It asks the reader nothing when the
/// point of contact merges it (`contact_merges`).
pub(super) async fn ready_to_merge(
    pool: &SqlitePool,
    inbox: &crate::local::inbox::Inbox,
    goal: &str,
    (name, url): (&str, Option<String>),
    missing: &str,
    ci: CiEnd,
    contact_merges: bool,
) -> Result<(), AppError> {
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
        .bind(goal)
        .fetch_one(pool)
        .await?;
    let local = url
        .as_deref()
        .is_some_and(|u| crate::forge::local::parse_pr_url(u).is_some());
    // The contact's merge gate on a forge needs a passed CI run (`merge::check`): with none, the reader merges.
    let asks = anvil_core::local::phase::reader_merges(contact_merges, local, ci == CiEnd::Passed);
    let number = url.as_deref().and_then(|u| u.rsplit(['#', '/']).next());
    let settles = match number.and_then(|n| n.parse().ok()) {
        Some(number) => Settles::Merge(goal.to_owned(), number),
        None => Settles::Goal(goal.to_owned()),
    };
    // A Local PR is named by its number: its url is a folder, not a page.
    let named = url.map(|url| match crate::forge::local::parse_pr_url(&url) {
        Some((_, n)) => format!("Local PR #{n}"),
        None => url,
    });
    let ci = match ci {
        CiEnd::Passed => "its CI passed",
        CiEnd::NoneRan => "no CI ran on it",
    };
    let body = match named {
        Some(pr) => format!(
            "The final gate of **{name}** passed and its description is written: {pr} is ready to merge: {ci}.{missing}"
        ),
        None => format!(
            "The final gate of **{name}** passed. The goal has no pull request: its branch is ready.{missing}"
        ),
    };
    inbox
        .notice(
            &cwd,
            settles,
            asks,
            &format!("Ready to merge: {name}"),
            body,
            vec![],
        )
        .await
        .map(|_| ())
}

/// A cancelled group on the goal's branch whose Close pushed before it failed: origin holds commits its base doesn't,
/// so the restart's push would be refused. Origin's branch goes back to the base (the group's own push undone; the
/// goal's PR stays open). The only force-push, with a lease on what origin holds.
async fn rewind_origin(
    r: &Running,
    pool: &SqlitePool,
    forges: &Handle<Forges>,
) -> Result<(), AppError> {
    rewind_remote(pool, forges, (&r.goal, &r.cwd), &r.branch, &r.base).await
}

/// Origin's `branch` goes back to `to` when it holds commits `to` doesn't: a force-push with a lease on what origin
/// holds, and only on a group's own branch.
async fn rewind_remote(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    (goal, cwd): (&str, &str),
    branch: &str,
    to: &str,
) -> Result<(), AppError> {
    let repo = crate::local::issues::repo_of(pool, cwd).await;
    // A Local goal never writes to its repository on Forgejo.
    if !repo.is_empty() && on_local(pool, forges, goal, cwd).await? {
        return Ok(());
    }
    if branch.is_empty()
        || !git_text(cwd, &["remote"])
            .await?
            .lines()
            .any(|l| l == "origin")
    {
        return Ok(());
    }
    let listed = git_text(cwd, &["ls-remote", "--heads", "origin", branch]).await?;
    let Some(theirs) = listed.split_whitespace().next() else {
        return Ok(());
    };
    // Origin's commit may not be here yet (pushed elsewhere): fetched first, so the ancestry check can read it.
    if crate::local::git(cwd, &["cat-file", "-e", theirs])
        .await
        .is_err()
    {
        crate::local::git(cwd, &["fetch", "--quiet", "origin", branch]).await?;
    }
    let contained = crate::local::git(cwd, &["merge-base", "--is-ancestor", theirs, to]).await;
    if contained.is_ok() {
        return Ok(());
    }
    // Through the repository's forge when it has one; a plain git `origin` with none still rewinds (no forge needed).
    match forge_for(forges, &repo).await {
        Ok(forge) if !repo.is_empty() => forge
            .push_branch(cwd, branch, to, theirs)
            .await
            .map_err(crate::review::pr::host_error(&repo)),
        _ => crate::forge::push_lease(cwd, branch, to, theirs).await,
    }
}

/// Cancels one running group's I/O off the actor loop: stops its review/finish wait, ends its work session when cancel
/// removes the worktree it runs in (no other group shares it), then runs cancel's I/O. What it did comes back for the
/// loop to apply.
#[allow(clippy::too_many_arguments)]
async fn cancel_group_now(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &Inbox,
    forges: &Handle<Forges>,
    data: PathBuf,
    r: Running,
    review: Option<finish::ActiveReview>,
    wait_active: bool,
) -> Result<Cancelled, AppError> {
    let session: String =
        sqlx::query_scalar("SELECT session_id FROM goal_groups WHERE goal_id = ? AND n = ?")
            .bind(&r.goal)
            .bind(r.n)
            .fetch_one(pool)
            .await?;
    let shared: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND n != ? AND worktree = ?)",
    )
    .bind(&r.goal)
    .bind(r.n)
    .bind(&r.worktree)
    .fetch_one(pool)
    .await?;
    if (review.is_some() || wait_active)
        && let Err(e) =
            finish::finish_stop(pool, terminals, inbox, review, wait_active, false).await
    {
        eprintln!("anvil: stopping the group's finish/review failed: {e:?}");
    }
    // The session first, then its worktree: a live CLI never loses its folder.
    if !shared {
        super::end_live_work_session(terminals, &session, SessionState::Cancelled).await?;
    }
    cancel(r, pool.clone(), forges.clone(), data).await
}

/// Cancels the I/O of each of a goal's running groups (`running`, read in the loop before its end) off the actor loop,
/// one after another: every group goes, whatever an earlier one's problems.
#[allow(clippy::too_many_arguments)]
pub(super) async fn cancel_goal_groups(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &Inbox,
    forges: &Handle<Forges>,
    data: PathBuf,
    running: Vec<Running>,
    review: Option<finish::ActiveReview>,
    wait_active: bool,
) -> Vec<Result<Cancelled, AppError>> {
    let mut out = vec![];
    for r in running {
        out.push(
            cancel_group_now(
                pool,
                terminals,
                inbox,
                forges,
                data.clone(),
                r,
                review.clone(),
                wait_active,
            )
            .await,
        );
    }
    out
}

/// Closes the goal's PR at `url` where it lives; closing a closed PR is no change. Signed out of its Forgejo: refused,
/// saying to sign in.
async fn close_pr(forges: &Handle<Forges>, url: &str) -> Result<(), String> {
    let (repo, number) = match crate::local::issues::stored_pr(forges, url).await {
        Ok(StoredPr::Found(home, n)) => (home.key(), n),
        Ok(StoredPr::SignedOut) => {
            return Err(format!("{:?}", crate::local::issues::sign_in_for(url)));
        }
        Err(e) => return Err(format!("{e:?}")),
    };
    let forge = forge_for(forges, &repo)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let edit = crate::forge::PrEdit {
        state: Some(anvil_core::workbench::PrState::Closed),
        ..Default::default()
    };
    forge
        .write(&repo, number, crate::forge::PrWrite::Edit(edit))
        .await
        .map_err(|e| e.to_string())
}

/// What a group's cancel did off the loop, for the loop to record (`GoalsServer::apply_cancel`): the patch its work was
/// saved to, the worktree it kept ('' when removed), whether the worktree is shared with the goal's earlier groups, and
/// what went wrong.
pub struct Cancelled {
    pub(super) r: Running,
    pub(super) patch: String,
    pub(super) kept: String,
    pub(super) shared: bool,
    pub(super) problems: Vec<String>,
}

/// Cancel's I/O, off the loop: the work is saved as a patch, the worktree and branch go. Work that cannot be saved
/// keeps its worktree. Writes no goal state: the loop applies what it returns.
async fn cancel(
    r: Running,
    pool: SqlitePool,
    forges: Handle<Forges>,
    data: PathBuf,
) -> Result<Cancelled, AppError> {
    let mut problems = vec![];
    // A finish_group told to stop may still hold the worktree, checked out at the base: its `Ending` puts the branch
    // back, then clears `finishing`. Until then the worktree's diff and branch would read as the base's.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let finishing: String =
            sqlx::query_scalar("SELECT finishing FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&r.goal)
                .bind(r.n)
                .fetch_one(&pool)
                .await?;
        if finishing.is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            problems.push("finish_group had not stopped after a minute".to_owned());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The goal's worktree, shared with its earlier groups: only this group's work goes (saved, then reset to where the
    // group started); the worktree, the branch on origin and the goal's PR stay.
    let shared: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND n != ? AND worktree = ?)",
    )
    .bind(&r.goal)
    .bind(r.n)
    .bind(&r.worktree)
    .fetch_one(&pool)
    .await?;
    // A Close that failed after its push left the branch on origin (and maybe a PR): a restart starts from the base
    // again, so the old branch would refuse its push.
    if !shared {
        // A Local goal pushed none: one of that name there is someone else's.
        let gone = match on_local(&pool, &forges, &r.goal, &r.cwd).await {
            Ok(true) => Ok(()),
            Ok(false) => delete_on_origin(&pool, &r.cwd, &r.branch).await,
            Err(e) => Err(format!("reading where its PR opens failed: {e:?}")),
        };
        problems.extend(gone.err());
    }
    let opened: Option<(i64, String)> = sqlx::query_as(
        "SELECT pr_number, pr_url FROM goal_groups WHERE goal_id = ? AND n = ? AND pr_number IS NOT NULL",
    )
    .bind(&r.goal)
    .bind(r.n)
    .fetch_optional(&pool)
    .await?;
    // Its branch is gone from origin, so the PR has nothing left to merge: Anvil closes it (Forgejo may have already).
    if let Some((number, url)) = opened.filter(|_| !shared)
        && let Err(e) = close_pr(&forges, &url).await
    {
        problems.push(format!(
            "closing PR #{number} failed ({e}); close it at {url}"
        ));
    }
    let mut patch = String::new();
    let mut kept = String::new();
    let on_branch = if Path::new(&r.worktree).is_dir() {
        git_text(&r.worktree, &["branch", "--show-current"])
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };
    if Path::new(&r.worktree).is_dir() && on_branch.is_empty() {
        // Not on its branch (detached at the base): its diff isn't the group's work, so nothing is saved or removed.
        problems.push(format!(
            "its worktree is not on branch {}, so its work was not saved and the worktree is kept at {}",
            r.branch, r.worktree
        ));
        kept = r.worktree.clone();
    } else if Path::new(&r.worktree).is_dir() {
        match save_patch(&r, &data).await {
            Ok(p) if shared => {
                patch = p;
                kept = r.worktree.clone();
                for args in [
                    &["reset", "--quiet", "--hard", r.base.as_str()][..],
                    &["clean", "-fdq"],
                ] {
                    if let Err(e) = crate::local::git(&r.worktree, args).await {
                        problems.push(format!("git {} failed: {e:?}", args.join(" ")));
                    }
                }
                if let Err(e) = rewind_origin(&r, &pool, &forges).await {
                    problems.push(format!(
                        "putting branch {} on origin back failed: {e:?}",
                        r.branch
                    ));
                }
            }
            Ok(p) => {
                patch = p;
                let branch = on_branch;
                if let Err(e) =
                    crate::local::git(&r.cwd, &["worktree", "remove", "--force", &r.worktree]).await
                {
                    problems.push(format!("removing the worktree failed: {e:?}"));
                    kept = r.worktree.clone();
                } else if {
                    prune_volumes(&r.cwd);
                    !branch.is_empty()
                } && let Err(e) =
                    crate::local::git(&r.cwd, &["branch", "-D", &branch]).await
                {
                    problems.push(format!("deleting branch {branch} failed: {e:?}"));
                }
            }
            Err(e) => {
                problems.push(format!(
                    "its work could not be saved as a patch, so the worktree is kept at {}: {e:?}",
                    r.worktree
                ));
                kept = r.worktree.clone();
            }
        }
    }
    Ok(Cancelled {
        r,
        patch,
        kept,
        shared,
        problems,
    })
}

impl HandleCall<goal::AdoptGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::AdoptGroup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::AdoptGroup> {
        let cwd: Result<Option<String>, sqlx::Error> =
            sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
                .bind(&m.goal_id)
                .fetch_optional(self.pool())
                .await;
        let cwd = match cwd {
            Ok(Some(c)) => c,
            Ok(None) => return Reply::now(Err(AppError::Invalid("No such goal.".into()))),
            Err(e) => return Reply::now(Err(e.into())),
        };
        if self.adopts.contains_key(&m.goal_id) {
            return Reply::now(Err(AppError::Precondition(
                "A group of this goal is being adopted: try again in a moment.".into(),
            )));
        }
        // Reading the PR on Forgejo is slow: off the loop; the loop records the adoption.
        let task = tokio::spawn(read_adopted(
            self.pool.clone(),
            self.forges.clone(),
            cwd,
            m.pr_url.clone(),
        ));
        let goal = m.goal_id.clone();
        me.monitor(task, {
            let goal = goal.clone();
            move |got| work::Info::Adopted {
                goal,
                read: got.map_err(|e| e.to_string()),
            }
        });
        Reply::hold(move |s: &mut GoalsServer, to| {
            s.adopts.insert(goal, Adopting { to, m });
        })
    }
}

/// How long a work session that adopted its goal's last group has to read the answer before it ends.
const ADOPTED_READS: std::time::Duration = std::time::Duration::from_secs(3);

/// Who waits for a group_adopt whose PR is read off the loop, and what it asked.
pub(super) struct Adopting {
    to: ReplyTo<Result<(), AppError>>,
    m: goal::AdoptGroup,
}

impl GoalsServer {
    /// A group_adopt's PR, read off the loop: the adoption recorded, and the caller answered.
    pub(super) async fn adopted(
        &mut self,
        goal: &str,
        read: Result<Result<(String, i64), AppError>, String>,
    ) {
        let Some(Adopting { to, m }) = self.adopts.remove(goal) else {
            eprintln!("anvil: goal {goal}'s adoption came back with nobody waiting for it");
            return;
        };
        let read = match read {
            Err(e) => Err(AppError::Precondition(format!(
                "Reading the PR stopped: {e}"
            ))),
            Ok(read) => read,
        };
        let (repo, number) = match read {
            Ok(read) => read,
            Err(e) => return to.reply(Err(e)),
        };
        // Group 1 done elsewhere before it started: the PR its goal's approval opened has no group to build on it.
        let unused = self.unstarted_pr(goal).await;
        let adopted = self.adopt_group(&m, &repo, number).await;
        if m.n == 1
            && adopted.is_ok()
            && let Ok(Some((cwd, url))) = unused
        {
            self.withdraw_unused(goal, cwd, url);
        }
        let ended = match adopted {
            Ok(ended) => ended,
            Err(e) => return to.reply(Err(e)),
        };
        to.reply(Ok(()));
        let Some(work) = ended else {
            return;
        };
        if work != m.session {
            if let Err(e) = self.after_end(goal, &GoalEnd::Done, &work).await {
                eprintln!(
                    "anvil: ending goal {goal}'s work session after its adoption failed: {e:?}"
                );
            }
            return;
        }
        // The work session itself asked: it reads the answer before it ends.
        let terminals = self.terminals.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ADOPTED_READS).await;
            if let Err(e) =
                super::end_live_work_session(&terminals, &work, SessionState::Closed).await
            {
                eprintln!("anvil: ending the adopting work session failed: {e:?}");
            }
        });
    }

    /// `withdraw_pr` off the loop, for a goal that goes on without its group 1.
    fn withdraw_unused(&self, goal: &str, cwd: String, url: String) {
        let worktree = worktree_path(&self.data_dir(), goal, 1, &cwd);
        let (pool, forges) = (self.pool.clone(), self.forges.clone());
        tokio::spawn(withdraw_pr(pool, forges, cwd, worktree, url));
    }

    /// The PR a start opens, with the goal's folder: group 1's when it has none, because Cancel closed it or it failed to
    /// open at the plan's approval; and that of a group on a branch of its own, unless it goes back to one it opened. The
    /// PR it has may be the one it shared before it was cancelled.
    async fn missing_pr(&self, job: &StartJob) -> Result<Option<(String, Pr)>, AppError> {
        let (goal, n) = (job.goal.as_str(), job.n);
        let cwd: Option<String> = sqlx::query_scalar(
            "SELECT g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ? AND gg.n = ? AND (gg.n = 1 AND gg.pr_url = '' \
               OR ? AND (gg.pr_url = '' OR gg.branch != ?))",
        )
        .bind(goal)
        .bind(n)
        .bind(job.own)
        .bind(job.own_branch())
        .fetch_optional(self.pool())
        .await?;
        Ok(match cwd {
            Some(cwd) => Some((cwd, self.pr_text(goal, n).await?)),
            None => None,
        })
    }
}

/// group_adopt's read, off the loop: the PR, which must be merged and in the goal's repository (`cwd`). Its
/// repository and number.
async fn read_adopted(
    pool: SqlitePool,
    forges: Handle<Forges>,
    cwd: String,
    pr_url: String,
) -> Result<(String, i64), AppError> {
    let url = pr_url.trim().trim_end_matches('/');
    let (home, number) = match crate::local::issues::stored_pr(&forges, url).await {
        Ok(StoredPr::Found(home, n)) => (home, n),
        Ok(StoredPr::SignedOut) => return Err(crate::local::issues::sign_in_for(url)),
        Err(_) => {
            return Err(AppError::Invalid(format!(
                "{pr_url:?} is not a pull request's page."
            )));
        }
    };
    // The goal's own repository: its origin on Forgejo, or its main checkout on Local.
    let ours = match &home {
        PrHome::Forgejo(_) => crate::local::issues::repo_of(&pool, &cwd).await,
        PrHome::Local(_) => crate::local::prs::main_checkout(&cwd)
            .await
            .unwrap_or_default(),
    };
    if !matches!(&home, PrHome::Forgejo(r) | PrHome::Local(r) if *r == ours) {
        return Err(AppError::Invalid(format!(
            "{pr_url:?} is not a pull request of {ours}."
        )));
    }
    let repo = home.key();
    let pr = forge_for(&forges, &repo)
        .await?
        .pull(&repo, number, anvil_core::workbench::Role::Author)
        .await
        .map_err(|e| AppError::Precondition(format!("Reading {repo}#{number} failed: {e:?}")))?;
    if !pr.merged {
        return Err(AppError::Precondition(format!(
            "{repo}#{number} isn't merged: a group is adopted by its merged PR."
        )));
    }
    Ok((repo, number as i64))
}

impl HandleCall<goal::StartGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartGroup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::StartGroup> {
        // Only finish_group's start tells nothing: its reply does.
        if !m.tell
            && let Err(e) = self.next_group_waits(&m.goal_id).await
        {
            return Reply::now(Err(e));
        }
        let mut job = match self.prepare_start(&m).await {
            Ok(j) => j,
            Err(e) => return Reply::now(Err(e)),
        };
        let missing = match self.missing_pr(&job).await {
            Ok(pr) => pr,
            Err(e) => return Reply::now(Err(e)),
        };
        // Checked once the start is valid, so a refused start resumes nothing.
        if let Some((session, relaunched)) = match self.work_driver(&m.goal_id).await {
            Ok(d) => d,
            Err(e) => return Reply::now(Err(e)),
        } {
            job.driver = Some(session);
            // Relaunched, a session that waited for this start's answer (finish_group's) lost it: it is always told.
            job.tell = m.tell || relaunched;
        }
        // Marked busy in the loop, so a second Start (or a Close) is refused while the worktree is made.
        self.busy.insert(m.goal_id.clone());
        let goal = m.goal_id;
        let started_goal = goal.clone();
        let (goals, pool, terminals, forges) = (
            me.handle(),
            self.pool.clone(),
            self.terminals.clone(),
            self.forges.clone(),
        );
        let task = tokio::spawn(async move {
            let mut started = job.run(goals, pool.clone(), terminals).await?;
            if let Some((cwd, pr)) = missing {
                let (wt, base, branch) = (&started.worktree, &started.base, &started.branch);
                let at = (&pool, &forges, started_goal.as_str(), cwd.as_str());
                match open_pr_at_start(at, wt, base, branch, &pr, &AtomicBool::new(false)).await {
                    Ok(opened) => started.opened = Some(opened),
                    Err(e) => {
                        eprintln!(
                            "anvil: opening the goal's PR at its start failed, Close opens it: {e:?}"
                        )
                    }
                }
            }
            Ok(started)
        });
        let waited = goal.clone();
        me.monitor(task, move |got| work::Info::GroupStarted {
            goal: waited,
            started: got.map_err(|e| e.to_string()),
        });
        Reply::hold(move |s: &mut GoalsServer, from| {
            s.starts.insert(goal, Starting::Group(from));
        })
    }
}

/// A one-shot whose start failed after its worktree was made: the branch (on origin too, when `pushed`) and the
/// worktree go, so the issue can be tried again. Each failure is only reported: the start's error is the one returned.
async fn undo_start(cwd: &str, worktree: &Path, branch: &str, pushed: bool) {
    let mut undo: Vec<Vec<&str>> = vec![];
    if pushed {
        undo.push(vec!["push", "--quiet", "origin", "--delete", branch]);
    }
    let wt = worktree.to_string_lossy();
    let had_worktree = worktree.is_dir();
    if had_worktree {
        undo.push(vec!["worktree", "remove", "--force", &wt]);
    }
    undo.push(vec!["branch", "-D", branch]);
    for args in undo {
        if let Err(e) = crate::local::git(cwd, &args).await {
            eprintln!("anvil: undoing a one-shot's start: git {args:?} failed: {e:?}");
        }
    }
    if had_worktree && !worktree.is_dir() {
        prune_volumes(cwd);
    }
}

/// The description PRs opened at start had before the goal's own was written there (`sync_pr` replaces it once).
const OLD_PLACEHOLDER: &str = "Opened when the goal's first group started; its groups are still running, so this is a \
     draft (`WIP:`). Each group's Close replaces this description with its own.";

/// How an older goal PR's description began: the whole goal, written by Anvil (`sync_pr` replaces it once).
const OLD_GOAL_BODY: &str = "The goal **";

/// The goal's open PR back to `WIP:`, with the title it has: renaming the issue, and so the goal, never renames it. Its
/// description is written only while it has none of its own (empty, an older PR's placeholder or goal body), so the
/// description the work session writes at the end is never overwritten.
/// Forgejo is read first and only what differs is written.
pub(super) async fn sync_pr(
    forges: &Handle<Forges>,
    repo: &str,
    number: u64,
    pr: &Pr,
) -> Result<(), AppError> {
    let forge = forge_for(forges, repo).await?;
    let (title, body) = forge
        .pull_text(repo, number)
        .await
        .map_err(|e| AppError::Precondition(format!("Forgejo could not read the PR: {e:?}")))?;
    let mut edit = crate::forge::PrEdit::default();
    if !title.starts_with("WIP:") {
        edit.title = Some(format!("WIP: {title}"));
    }
    if body != pr.body
        && (body.trim().is_empty() || body == OLD_PLACEHOLDER || body.starts_with(OLD_GOAL_BODY))
    {
        edit.body = Some(pr.body.clone());
    }
    if edit == crate::forge::PrEdit::default() {
        return Ok(());
    }
    forge
        .write(repo, number, crate::forge::PrWrite::Edit(edit))
        .await
        .map_err(|e| AppError::Precondition(format!("Forgejo refused the PR's title: {e}")))
}

/// The goal's PR at its plan's approval, off the loop: from the goal's worktree and branch, into the default branch.
async fn open_goal_pr(
    pool: SqlitePool,
    forges: Handle<Forges>,
    goal: String,
    cwd: String,
    worktree: PathBuf,
    pr: Pr,
) -> Result<(String, i64, String), AppError> {
    let worktree = worktree.to_string_lossy();
    let branch = git_text(&worktree, &["branch", "--show-current"]).await?;
    let base = start_branch(&pool, &forges, &goal, &cwd).await?.name;
    let at = (&pool, &forges, goal.as_str(), cwd.as_str());
    open_pr_at_start(at, &worktree, &base, &branch, &pr, &AtomicBool::new(false)).await
}

/// Opens `head`'s PR into `base`, or takes the one open already: Anvil stopped, or the forge's answer never came, after
/// it was opened and before it was recorded. A second one is refused every time, and the group could never close.
async fn open_pull(
    forge: &impl Forge,
    repo: &str,
    head: &str,
    base: &str,
    pr: &Pr,
) -> Result<(i64, String), crate::forge::ForgeError> {
    let refused = match forge
        .create_pull(repo, head, base, &pr.title, &pr.body)
        .await
    {
        Ok(opened) => return Ok(opened),
        Err(e) => e,
    };
    let open = forge.list_open_prs(repo).await.unwrap_or_default();
    open.into_iter()
        .find(|m| {
            m.head_branch == head
                && m.base_branch == base
                && m.head_repo.as_deref().is_none_or(|r| r == repo)
        })
        .map(|m| (m.number as i64, m.url))
        .ok_or(refused)
}

/// A new branch's PR, at the goal's home (`next_home`). On Forgejo the branch gets an empty start commit as the reader when
/// it has none (Forgejo opens no PR without one) and is pushed; a Local PR needs neither. Its repository, number and
/// url, for the loop to record. `pushed` is set once the branch is on origin.
async fn open_pr_at_start(
    (pool, forges, goal, cwd): (&SqlitePool, &Handle<Forges>, &str, &str),
    worktree: &str,
    base: &str,
    branch: &str,
    pr: &Pr,
    pushed: &AtomicBool,
) -> Result<(String, i64, String), AppError> {
    let home = home_to_open(pool, forges, goal, cwd).await?;
    if matches!(home, PrHome::Forgejo(_)) {
        if git_text(worktree, &["rev-list", &format!("{base}..HEAD")])
            .await?
            .is_empty()
        {
            let message = format!("Start: {}", pr.title.trim_start_matches("WIP: "));
            crate::local::git(
                worktree,
                &["commit", "--quiet", "--allow-empty", "-m", &message],
            )
            .await?;
        }
        crate::local::git(worktree, &["push", "--quiet", "-u", "origin", branch]).await?;
        pushed.store(true, Ordering::Relaxed);
    }
    let repo = home.key();
    let forge = forge_for(forges, &repo).await?;
    let into = base.strip_prefix("origin/").unwrap_or(base);
    let (number, url) = open_pull(&forge, &repo, branch, into, pr)
        .await
        .map_err(|e| AppError::Precondition(format!("The goal's PR could not be opened: {e}")))?;
    Ok((repo, number, url))
}

impl GoalsServer {
    /// Opens the goal's one PR off the loop, its plan just approved, and answers once that is over (`pr_opened`). The
    /// goal is busy meanwhile, so group 1 starts on it.
    pub(super) async fn opens_pr<M>(&mut self, goal: String, me: &Ctx<Self>) -> Reply<Self, M>
    where
        M: Request<Self, Out = Result<(), AppError>>,
    {
        let read = async {
            let pr = self.pr_text(&goal, 1).await?;
            Ok::<_, AppError>((pr, self.goal(&goal).await?.cwd))
        };
        let (pr, cwd) = match read.await {
            Ok(got) => got,
            // The plan is approved whatever becomes of its PR.
            Err(e) => {
                eprintln!("anvil: reading goal {goal} for its PR failed, Close opens it: {e:?}");
                return Reply::now(Ok(()));
            }
        };
        self.busy.insert(goal.clone());
        let task = tokio::spawn(open_goal_pr(
            self.pool.clone(),
            self.forges.clone(),
            goal.clone(),
            cwd.clone(),
            worktree_path(&self.data_dir(), &goal, 1, &cwd),
            pr,
        ));
        let waited = goal.clone();
        me.monitor(task, move |got| work::Info::PrOpened {
            goal: waited,
            opened: got.map_err(|e| e.to_string()),
        });
        Reply::hold(move |s: &mut GoalsServer, from| {
            s.openings.insert(goal, from);
        })
    }

    /// The goal's PR, back from off the loop: kept on group 1, whose start leaves it. One that failed to open is only
    /// logged: Close opens it.
    pub(super) async fn pr_opened(
        &mut self,
        goal: &str,
        opened: Result<Result<(String, i64, String), AppError>, String>,
    ) {
        self.busy.remove(goal);
        let recorded = match opened {
            Err(e) => Err(AppError::Precondition(format!("The opening stopped: {e}"))),
            Ok(Err(e)) => Err(e),
            Ok(Ok((repo, number, url))) => {
                async {
                    let mut tx = crate::begin(self.pool()).await?;
                    let pr = (repo.as_str(), number, url.as_str());
                    self.store_pr(&mut tx, &Actor::System("anvil"), goal, 1, pr)
                        .await?;
                    self.ledger.commit(tx).await
                }
                .await
            }
        };
        if let Err(e) = recorded {
            eprintln!(
                "anvil: opening goal {goal}'s PR at its plan's approval failed, Close opens it: {e:?}"
            );
        }
        if let Some(to) = self.openings.remove(goal) {
            to.reply(Ok(()));
        }
    }
}

impl HandleCall<goal::OneShot> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::OneShot,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::OneShot> {
        let id = match self
            .one_shot_goal(&m.issue_id, &m.kind, &m.model, m.open_pr)
            .await
        {
            Ok(id) => id,
            Err(e) => return Reply::now(Err(e)),
        };
        let start = goal::StartGroup {
            goal_id: id.clone(),
            n: 1,
            kind: m.kind,
            model: None,
            tell: false,
        };
        let prepared = async {
            let job = self.prepare_start(&start).await?;
            let goal = self.goal(&id).await?;
            let described = match m.open_pr {
                true => self.pr_text(&id, 1).await?.body,
                false => String::new(),
            };
            Ok::<_, AppError>((job, goal, described))
        }
        .await;
        let (job, goal, described) = match prepared {
            Ok(p) => p,
            Err(e) => {
                self.one_shot_failed(&id, &e).await;
                return Reply::now(Err(e));
            }
        };
        self.busy.insert(id.clone());
        let (goals, pool, terminals, forges) = (
            me.handle(),
            self.pool.clone(),
            self.terminals.clone(),
            self.forges.clone(),
        );
        let (cwd, worktree) = (job.cwd.clone(), job.path());
        let branch = format!("{}{}-1", job.prefix, job.slug);
        let open_pr = m.open_pr;
        let title = goal.title.clone();
        let (undo_cwd, undo_worktree, undo_branch) =
            (cwd.clone(), worktree.clone(), branch.clone());
        let pr_cwd = cwd.clone();
        let pr_goal = id.clone();
        // Set when the start pushes its branch: only then does undoing it delete one on origin.
        let pushed = Arc::new(AtomicBool::new(false));
        let pushes = pushed.clone();
        let task = tokio::spawn(async move {
            let run = async {
                let mut started = job.run(goals, pool.clone(), terminals.clone()).await?;
                if open_pr {
                    let Started {
                        worktree,
                        base,
                        branch,
                        ..
                    } = &started;
                    let text = Pr {
                        title: format!("WIP: {title}"),
                        body: described,
                    };
                    let at = (&pool, &forges, pr_goal.as_str(), pr_cwd.as_str());
                    match open_pr_at_start(at, worktree, base, branch, &text, &pushes).await {
                        Ok(opened) => started.opened = Some(opened),
                        Err(e) => {
                            if let Err(u) = terminals.end(&started.session, "cancelled").await {
                                eprintln!("anvil: ending a one-shot whose PR failed: {u:?}");
                            }
                            return Err(e);
                        }
                    }
                }
                Ok(started)
            }
            .await;
            // A worktree made before the failure (the session refused, say) would refuse the retry's branch.
            if run.is_err() && undo_worktree.is_dir() {
                let pushed = pushes.load(Ordering::Relaxed);
                undo_start(&undo_cwd, &undo_worktree, &undo_branch, pushed).await;
            }
            run
        });
        let waited = id.clone();
        me.monitor(task, move |got| work::Info::GroupStarted {
            goal: waited,
            started: got.map_err(|e| e.to_string()),
        });
        Reply::hold(move |s: &mut GoalsServer, to| {
            s.starts.insert(
                id,
                Starting::OneShot {
                    to,
                    goal: Box::new(goal),
                    cwd,
                    worktree,
                    branch,
                    pushed,
                },
            );
        })
    }
}

impl GoalsServer {
    /// A group's start, back from off the loop (`Err`: its task stopped): recorded, and whoever waits is answered. A
    /// start that can't be recorded ends its session (a session no group knows could never be closed); a one-shot's
    /// also undoes its branch and worktree, and the goal is `setup_failed`.
    pub(super) async fn group_started(
        &mut self,
        goal: &str,
        started: Result<Result<Started, AppError>, String>,
    ) {
        self.busy.remove(goal);
        let Some(waiter) = self.starts.remove(goal) else {
            eprintln!("anvil: goal {goal}'s start came back with nobody waiting for it");
            return;
        };
        // A stopped task may have left a worktree behind; a failed one undid its own.
        let mut undo = started.is_err();
        let recorded = match started {
            Err(e) => Err(AppError::Precondition(format!("The start stopped: {e}"))),
            Ok(Err(e)) => Err(e),
            Ok(Ok(s)) => match self.start_running(goal, &s).await {
                Ok(()) => {
                    self.begin_group(goal, s.n).await;
                    if let Err(e) = self.clear_held(goal).await {
                        eprintln!("anvil: clearing goal {goal}'s held group failed: {e}");
                    }
                    if s.tell {
                        let slug = self.goal(goal).await.map(|g| g.slug).unwrap_or_default();
                        tell(
                            self.terminals.clone(),
                            s.session.clone(),
                            format!(
                                "[Anvil] Group {} of {slug} started: read .anvil-goals/{slug}/brief.md, plan it, then \
                                 propose its plan (propose_steps).",
                                s.n
                            ),
                        );
                    }
                    Ok(s.session)
                }
                Err(e) => {
                    // The write's error is the one returned. A live session the start was given is not its to end.
                    if s.fresh
                        && let Err(u) = self.terminals.end(&s.session, "cancelled").await
                    {
                        eprintln!("anvil: ending an unlinked group session failed: {u:?}");
                    }
                    undo = true;
                    Err(e)
                }
            },
        };
        match waiter {
            Starting::Group(to) => to.reply(recorded),
            Starting::OneShot {
                to,
                goal: made,
                cwd,
                worktree,
                branch,
                pushed,
            } => {
                if let Err(e) = &recorded {
                    if undo {
                        tokio::spawn(async move {
                            let pushed = pushed.load(Ordering::Relaxed);
                            undo_start(&cwd, &worktree, &branch, pushed).await;
                        });
                    }
                    self.one_shot_failed(goal, e).await;
                }
                to.reply(recorded.map(|session| (*made, session)));
            }
            // `busy` keeps a goal's start and a group's start apart: a group's result can't answer a goal's start.
            Starting::Work { to, .. } => {
                eprintln!(
                    "anvil: goal {goal}'s group start came back while the goal itself starts"
                );
                if let Some(to) = to {
                    to.reply(Err(AppError::Precondition(
                        "The goal's start was lost: try again.".into(),
                    )));
                }
            }
        }
    }

    /// A one-shot that never started is kept as `setup_failed`, and its issue is open again.
    async fn one_shot_failed(&self, goal: &str, e: &AppError) {
        let why = format!("{e:?}");
        match self
            .transition(goal, GoalEnd::SetupFailed { why }, &Actor::Reader)
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) => eprintln!("anvil: one-shot goal {goal} started already: not marked failed"),
            Err(u) => eprintln!("anvil: marking a one-shot that never started failed: {u:?}"),
        }
    }
}

impl GoalsServer {
    /// What a running group session owes: its next live open step (`complete_step <id>`), `finish_group` when every
    /// step is done, and nothing while the next step waits on the reader (`asked_ms` set by `complete_step` with
    /// `ask`) or on an event (`wait_for`), while a `finish_group` is in flight (`finishing` set), or when the group isn't
    /// running.
    pub(super) async fn group_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT goal_id, n FROM goal_groups WHERE session_id = ? AND state = 'running' \
             AND finishing = ''",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some((goal, n)) = row else {
            return self.gate_owed(session).await;
        };
        let planned: Option<i64> =
            sqlx::query_scalar("SELECT planned_ms FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&goal)
                .bind(n)
                .fetch_one(self.pool())
                .await?;
        if planned.is_none() {
            // Its plan waits for a decision: nothing is owed until it's answered.
            if self.board.get(session).await?.is_some() {
                return Ok(None);
            }
            return Ok(Some(OwedItem {
                owed: Owed::ProposeSteps,
                goal,
                group: n,
            }));
        }
        let next: Option<(String, Option<i64>)> = sqlx::query_as(
            "SELECT id, asked_ms FROM goal_steps WHERE goal_id = ? AND group_n = ? AND done_ms IS NULL \
             AND replaced_ms IS NULL \
             ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER) LIMIT 1",
        )
        .bind(&goal)
        .bind(n)
        .fetch_optional(self.pool())
        .await?;
        let owed = match next {
            None => Owed::FinishGroup,
            Some((_, Some(_))) => return Ok(None),
            Some((id, None)) if self.step_wait(&goal, &id).await?.is_some() => return Ok(None),
            Some((id, None)) => Owed::CompleteStep(id),
        };
        Ok(Some(OwedItem {
            owed,
            goal,
            group: n,
        }))
    }
}

impl HandleCall<goal::GroupStatus> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::GroupStatus,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::GroupStatus> {
        Reply::now(self.group_status(&m.session).await)
    }
}

impl HandleCall<goal::CompleteStep> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CompleteStep,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::CompleteStep> {
        let r = match self.building(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        // The draft gate, for a one-shot only: its steps come from its plan, which the reader approves first. A group
        // of the goal's approved plan has its steps already.
        match self.draft_decision(&r.goal, r.n).await {
            Err(e) => return Reply::now(Err(e)),
            Ok(Some((d, _))) if d.starts_with("approved") => {}
            Ok(_)
                if self
                    .next_step(&r.goal, r.n)
                    .await
                    .is_ok_and(|s| s.is_some()) => {}
            Ok(_) => {
                return Reply::now(Err(AppError::Precondition(
                    "The group's plan is not approved in Anvil yet: propose it with propose_steps and wait \
                     for the decision."
                        .into(),
                )));
            }
        }
        let verify = match self.next_step(&r.goal, r.n).await {
            Err(e) => return Reply::now(Err(e)),
            Ok(None) => {
                return Reply::now(Err(AppError::Invalid(
                    "Every step is done: call finish_group.".into(),
                )));
            }
            Ok(Some((id, _))) if id != m.id.trim() => {
                return Reply::now(Err(AppError::Invalid(format!(
                    "Step {} is not next: complete step {id} first.",
                    m.id.trim()
                ))));
            }
            Ok(Some((id, None))) => {
                // The reader decides the plan and the pull request; the session ticks a manual step itself, with what it
                // checked as the step's output (the reader can still tick it, and reads it on the PR). Only what it
                // can't check reaches the reader, as a blocker in their inbox.
                let evidence = m.evidence.trim();
                if !evidence.is_empty() {
                    return Reply::now(
                        self.tick_manual(&r.goal, r.n, &id, evidence, &m.session)
                            .await
                            .map(|_| (true, evidence.to_owned())),
                    );
                }
                // A point of contact answers in the reader's place: the session asks it, then passes evidence.
                let cwd: Result<String, sqlx::Error> =
                    sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
                        .bind(&r.goal)
                        .fetch_one(self.pool())
                        .await;
                let contact = match cwd {
                    Ok(cwd) => self.terminals.contact(&cwd).await.map(|(id, _)| id),
                    Err(e) => Err(e),
                };
                match contact {
                    Err(e) => return Reply::now(Err(e.into())),
                    Ok(Some(contact)) if !m.ask.trim().is_empty() => {
                        return Reply::now(Err(AppError::Precondition(format!(
                            "Step {id} is manual, and the point of contact answers in the reader's place: ask it with \
                             inbox_send, tagging {contact}, do what it says, then call complete_step again with \
                             `evidence`."
                        ))));
                    }
                    Ok(_) => {}
                }
                let how = if m.ask.trim().is_empty() {
                    "check it yourself, then call complete_step again with `evidence`: what you checked and saw. Only \
                     if you can't check it, call it with `ask` instead: what the reader should check and how, as a \
                     blocker in their inbox"
                } else {
                    if let Err(e) = self
                        .ask_reader(&r.goal, r.n, &id, m.ask.trim(), &m.session)
                        .await
                    {
                        return Reply::now(Err(e));
                    }
                    "it is in the reader's inbox with your ask. Wait for their tick (group_status shows when), then go \
                     on"
                };
                return Reply::now(Err(AppError::Invalid(format!(
                    "Step {id} is manual: {how}."
                ))));
            }
            Ok(Some((_, Some(v)))) => v,
        };
        if let Err(e) = self.refuse_finished(&r.goal).await {
            return Reply::now(Err(e));
        }
        if !self.busy.insert(r.goal.clone()) {
            return Reply::now(Err(AppError::Precondition(
                "A verify is running already: wait for its result.".into(),
            )));
        }
        let id = m.id.trim().to_owned();
        let actor = Actor::Session(m.session.clone());
        // The page says "Checking…" on this step meanwhile, and the reader can't tick it.
        if let Err(e) = self.mark_verifying(&r.goal, r.n, &id, &actor).await {
            self.busy.remove(&r.goal);
            return Reply::now(Err(e));
        }
        let (goals, main, worktree, goal, n, step) = (
            me.handle(),
            r.cwd.clone(),
            r.worktree.clone(),
            r.goal.clone(),
            r.n,
            id.clone(),
        );
        let task = tokio::spawn(async move {
            let ran_at = now_ms();
            let (ran, output) = run_verify(&main, &worktree, &verify, VERIFY_LIMIT).await;
            let span = spans::Span::Verify {
                passed: ran.passed(),
            };
            spans::ran(&goals, span, &goal, n, &step, ran_at);
            (ran, output)
        });
        let goal = r.goal.clone();
        me.monitor(task, {
            let goal = goal.clone();
            move |got| work::Info::StepVerified {
                goal: goal.clone(),
                ran: got.map_err(|e| e.to_string()),
            }
        });
        Reply::hold(move |s: &mut GoalsServer, to| {
            s.verifies.insert(goal, Verifying { to, r, id, actor });
        })
    }
}

impl GoalsServer {
    /// A step's verify, run off the loop, recorded: its output, its tick when it passed, and the end of "Checking…",
    /// in one change. A verify that stopped only ends "Checking…".
    pub(super) async fn step_verified(&mut self, goal: &str, ran: Result<(Ran, String), String>) {
        self.busy.remove(goal);
        let Some(Verifying { to, r, id, actor }) = self.verifies.remove(goal) else {
            eprintln!("anvil: goal {goal}'s verify came back with nobody waiting for it");
            return;
        };
        let (ran, output) = match ran {
            Ok(got) => got,
            Err(e) => {
                let cleared = self.clear_verifying(&r.goal, r.n, &actor).await;
                to.reply(cleared.and(Err(AppError::Precondition(format!(
                    "The verify stopped: {e}"
                )))));
                return;
            }
        };
        let passed = ran.passed();
        let written = async {
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query(
                "UPDATE goal_steps SET output = ?, done_ms = ? WHERE goal_id = ? AND id = ? AND done_ms IS NULL AND replaced_ms IS NULL",
            )
            .bind(&output)
            .bind(passed.then(now_ms))
            .bind(&r.goal)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            let change = group_change(
                &r.goal,
                r.n,
                "step",
                Value::Null,
                json!({ "step": id, "done": passed, "verified": true }),
            );
            ledger::record(&mut tx, &actor, change).await?;
            // The result and the end of "Checking…" are one change.
            self.verifying(&mut tx, &r.goal, r.n, "").await?;
            self.ledger.commit(tx).await
        }
        .await;
        self.container_ran(&r.cwd, ran, &output);
        to.reply(written.map(|_| (passed, output)));
    }

    /// A Close, run off the loop, recorded: the group closed and its PR stored, then, off the loop again, what follows
    /// a goal's last close (`gate::waits`), and the caller answered.
    pub(super) async fn group_closed(
        &mut self,
        goal: &str,
        closed: Result<Result<Closed, AppError>, String>,
    ) {
        self.busy.remove(goal);
        let Some(Closing { to, r }) = self.closes.remove(goal) else {
            eprintln!("anvil: goal {goal}'s close came back with nobody waiting for it");
            return;
        };
        let closed = match closed {
            Err(e) => Err(AppError::Precondition(format!("The close stopped: {e}"))),
            Ok(closed) => closed,
        };
        let recorded = match closed {
            Ok(c) => self.close_running(&r, &c).await,
            Err(e) => Err(e),
        };
        if let Err(e) = recorded {
            to.reply(Err(e));
            return;
        }
        self.end_group(&r.goal, r.n, spans::GroupEnd::Closed).await;
        let (pool, inbox, goal) = (self.pool.clone(), self.inbox.clone(), goal.to_owned());
        let terminals = self.terminals.clone();
        tokio::spawn(async move {
            to.reply(super::gate::waits(&pool, &terminals, &inbox, &goal).await);
        });
    }

    /// After a verify or run_tests: the first run that finds the repository's container down tells the reader, once
    /// per cause until a run reaches it again.
    fn container_ran(&mut self, cwd: &str, ran: Ran, output: &str) {
        if ran != Ran::NoContainer {
            self.no_container.remove(cwd);
            // At every run: after a restart no outage is remembered, and its notice is still open.
            let (inbox, cwd) = (self.inbox.clone(), cwd.to_owned());
            tokio::spawn(async move {
                if let Err(e) = inbox.settled(&cwd, Settles::Tests).await {
                    eprintln!("anvil: closing the notice that tests can't run failed: {e:?}");
                }
            });
            return;
        }
        // The wrapper's last line is its cause. Without its digits: a full disk's free space changes with every run.
        let cause = output.trim().lines().last().unwrap_or_default();
        let cause = cause.replace(|c: char| c.is_ascii_digit(), "");
        if self.no_container.get(cwd) == Some(&cause) {
            return;
        }
        self.no_container.insert(cwd.to_owned(), cause);
        let body = format!(
            "A verify or run_tests in this repository could not start its container, so nothing ran (tests \
                 never run on this Mac). They fail until its cause is fixed:\n\n```\n{}\n```",
            output.trim()
        );
        let (inbox, cwd) = (self.inbox.clone(), cwd.to_owned());
        tokio::spawn(async move {
            let subject = "Tests can't run: their container could not start";
            if let Err(e) = inbox
                .notice(&cwd, Settles::Tests, true, subject, body, vec![])
                .await
            {
                eprintln!("anvil: posting \"{subject}\" to the inbox failed: {e:?}");
            }
        });
    }
}

impl HandleCall<goal::RunTests> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RunTests,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::RunTests> {
        let r = match self.running_or_at_gate(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        if m.command.trim().is_empty() {
            return Reply::now(Err(AppError::Invalid("Give the command to run.".into())));
        }
        // Never on the Mac: a repository without the container runs no tests through Anvil.
        if !Path::new(&r.cwd).join(CONTAINER).is_file() {
            return Reply::now(Err(AppError::Precondition(format!(
                "The main checkout ({}) has no {CONTAINER}: run_tests runs only in its container.",
                r.cwd
            ))));
        }
        if let Err(e) = self.refuse_finished(&r.goal).await {
            return Reply::now(Err(e));
        }
        if !self.busy.insert(r.goal.clone()) {
            return Reply::now(Err(AppError::Precondition(
                "This goal's group is busy (a verify, a finish_group or run_tests): wait for it."
                    .into(),
            )));
        }
        // The manual step this run is for: the next one as it starts. A run made while planning is for none.
        let next = match self.building(&m.session).await {
            Ok(_) => self.next_step(&r.goal, r.n).await,
            Err(_) => Ok(None),
        };
        let step = match next {
            Ok(next) => next.and_then(|(id, verify)| verify.is_none().then_some(id)),
            Err(e) => {
                self.busy.remove(&r.goal);
                return Reply::now(Err(e));
            }
        };
        // The page shows it with finish_group's Stop, which group cancel presses too.
        let actor = Actor::Session(m.session.clone());
        if let Err(e) = self
            .set_finishing(&actor, &r.goal, r.n, finish::Finishing::Tests)
            .await
        {
            self.busy.remove(&r.goal);
            return Reply::now(Err(e));
        }
        let (tx, mut stop) = tokio::sync::watch::channel(false);
        self.stops.insert(r.goal.clone(), tx);
        // The run's end frees the goal through FinishEnd, in the loop, as finish_group's does.
        let server = me.handle();
        let session = m.session;
        Reply::then(async move {
            // Dropping the run on Stop or a cancel kills everything it started.
            let ran = tokio::select! {
                ran = run_verify(&r.cwd, &r.worktree, &m.command, VERIFY_LIMIT) => Ok(ran),
                _ = stop.wait_for(|s| *s) => Err(AppError::Precondition(
                    "Stopped by the reader: run_tests ended.".into(),
                )),
                () = m.cancelled => Err(AppError::Precondition(
                    "Cancelled by the session: run_tests ended.".into(),
                )),
            };
            let run = match (&ran, step) {
                // Without its container nothing ran.
                (Ok((how, output)), Some(id)) if *how != Ran::NoContainer => {
                    super::step_run(m.command.trim(), how.passed(), output).map(|run| (id, run))
                }
                _ => None,
            };
            let end = goal::FinishEnd {
                session,
                goal: r.goal.clone(),
                n: r.n,
                run,
            };
            if let Err(e) = server.send(end).await {
                eprintln!("anvil: ending run_tests failed: {e:?}");
            }
            // FinishEnd freed `busy` and `stops`; another run may hold them by now.
            move |s: &mut GoalsServer| {
                if let Ok((ran, output)) = &ran {
                    s.container_ran(&r.cwd, *ran, output);
                }
                ran.map(|(ran, output)| (ran.passed(), output))
            }
        })
    }
}

impl HandleCall<goal::RecordDeviation> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RecordDeviation,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RecordDeviation> {
        Reply::now(
            self.record_deviation(&m.session, &m.text, m.condition.as_deref())
                .await,
        )
    }
}

impl HandleCall<goal::AddSteps> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::AddSteps,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::AddSteps> {
        Reply::now(self.add_steps(m).await)
    }
}

impl HandleCall<goal::TickStep> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::TickStep,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::TickStep> {
        Reply::now(
            self.tick_step(&m.goal_id, &m.step_id, &m.reason, m.contact)
                .await,
        )
    }
}

impl HandleCall<goal::GroupDone> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::GroupDone,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::GroupDone> {
        Reply::now(self.group_done(&m.goal_id, m.n).await)
    }
}

impl HandleCall<goal::CheckMerged> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CheckMerged,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::CheckMerged> {
        // A check in flight answers this one too.
        if !self.merges.contains_key(&m.id) {
            match self.check_merges(&m.id, me).await {
                Ok(true) => {}
                Ok(false) => return Reply::now(Ok(())),
                Err(e) => return Reply::now(Err(e)),
            }
        }
        // The page shows the groups as they are: a PR it couldn't read is read at the next check.
        Reply::hold(move |s: &mut GoalsServer, to| {
            s.merges.entry(m.id).or_default().waiting.push(to);
        })
    }
}

/// A goal's merge check in flight (its read, then its worktree removals): who waits for it, and whether its closed
/// issue ends the goal after it.
#[derive(Default)]
pub(super) struct MergeCheck {
    pub(super) waiting: Vec<ReplyTo<Result<(), AppError>>>,
    pub(super) end: bool,
    /// A pull request closed without a merge is open again: the goal goes on.
    pub(super) reopened: bool,
}

impl GoalsServer {
    /// Starts `goal`'s merge check off the loop (`Info::MergesRead` brings the reads back), with an empty `MergeCheck`.
    /// `false`: no group waits on a merge, so nothing started.
    pub(super) async fn check_merges(
        &mut self,
        goal: &str,
        me: &Ctx<Self>,
    ) -> Result<bool, AppError> {
        let rows = waiting(self.pool(), goal).await?;
        if rows.is_empty() && stack::held(self.pool(), goal).await?.is_none() {
            return Ok(false);
        }
        let id = goal.to_owned();
        let task = tokio::spawn(read_merges(
            self.pool.clone(),
            self.forges.clone(),
            id.clone(),
            rows,
        ));
        me.monitor(task, move |got| work::Info::MergesRead {
            goal: id,
            reads: got.map_err(|e| e.to_string()),
        });
        self.merges.insert(goal.to_owned(), MergeCheck::default());
        Ok(true)
    }

    /// A merge check's reads, applied; the worktrees they free are removed off the loop (`Info::WorktreesRemoved`),
    /// or with none the check is over.
    pub(super) async fn merges_read(
        &mut self,
        goal: &str,
        reads: Result<Vec<MergeRead>, String>,
        me: &Ctx<Self>,
    ) {
        if let Ok(reads) = &reads
            && let Some(check) = self.merges.get_mut(goal)
        {
            check.reopened = reads
                .iter()
                .any(|r| r.w.pr_closed && matches!(r.read, PrRead::Open));
        }
        let applied = match reads {
            Ok(reads) => self.apply_merges(goal, reads).await,
            Err(e) => Err(AppError::Precondition(format!(
                "Reading the PRs stopped: {e}"
            ))),
        };
        match applied {
            Ok((removals, unread)) => match self.owed_sync(goal).await {
                Ok(Some(sync)) => {
                    let (id, holds) = (goal.to_owned(), sync.holds);
                    let task = tokio::spawn(sync.run());
                    me.monitor(task, move |got| work::Info::Synced {
                        goal: id,
                        done: got
                            .map_err(|e| e.to_string())
                            .map_err(AppError::Precondition)
                            .flatten(),
                        holds,
                        removals,
                        unread,
                    });
                }
                Ok(None) => self.free_merged(goal, removals, unread, me).await,
                Err(e) => {
                    eprintln!("anvil: reading what goal {goal}'s branches owe failed: {e:?}");
                    self.free_merged(goal, removals, unread, me).await;
                }
            },
            Err(e) => self.merges_checked(goal, Err(e), me).await,
        }
    }

    /// A merge check's sync, recorded; then what the merges freed goes. One that failed is owed still: the next look
    /// tries it again.
    pub(super) async fn branches_synced(
        &mut self,
        goal: &str,
        done: Result<stack::Synced, AppError>,
        holds: bool,
        (removals, unread): (Vec<Removal>, usize),
        me: &Ctx<Self>,
    ) {
        if holds {
            self.busy.remove(goal);
        }
        let recorded = match done {
            Ok(done) => self.synced(goal, done).await,
            Err(e) => Err(e),
        };
        if let Err(e) = recorded {
            eprintln!("anvil: syncing goal {goal}'s branches failed: {e:?}");
        }
        self.free_merged(goal, removals, unread, me).await;
    }

    /// The worktrees and branches the merges freed are removed off the loop (`Info::WorktreesRemoved`); with none the
    /// check is over.
    async fn free_merged(
        &mut self,
        goal: &str,
        mut removals: Vec<Removal>,
        unread: usize,
        me: &Ctx<Self>,
    ) {
        match self.landed_branches(goal).await {
            // The last merge's own removal has its branch already.
            Ok(free) if removals.is_empty() => removals = free,
            Ok(_) => {}
            Err(e) => eprintln!("anvil: reading goal {goal}'s merged branches failed: {e:?}"),
        }
        if removals.is_empty() {
            self.merges_checked(goal, Ok(unread), me).await;
            return;
        }
        let task = tokio::spawn(remove_worktrees(removals, self.data_dir()));
        let id = goal.to_owned();
        me.monitor(task, move |got| work::Info::WorktreesRemoved {
            goal: id,
            removed: got.map_err(|e| e.to_string()),
            unread,
        });
    }

    /// A merge check's worktree removals, recorded; the check is over.
    pub(super) async fn worktrees_removed(
        &mut self,
        goal: &str,
        removed: Result<Vec<Removed>, String>,
        unread: usize,
        me: &Ctx<Self>,
    ) {
        self.forget_worktrees(removed).await;
        self.merges_checked(goal, Ok(unread), me).await;
    }

    /// Records the worktrees a removal off the loop took away; a failure is logged (the group's state doesn't wait on
    /// it).
    pub(super) async fn forget_worktrees(&self, removed: Result<Vec<Removed>, String>) {
        match removed {
            Ok(removed) => {
                for r in removed {
                    if let Err(e) = self.forget_worktree(&r).await {
                        eprintln!(
                            "anvil: forgetting the removed worktree {} failed: {e:?}",
                            r.worktree
                        );
                    }
                }
            }
            Err(e) => eprintln!("anvil: removing worktrees stopped: {e}"),
        }
    }

    /// A merge check is over (`unread`: the PRs it couldn't read): whoever waits is answered, and a closed issue's
    /// goal with every PR read is ended (a PR that couldn't be read may have merged: the next pass checks again).
    async fn merges_checked(
        &mut self,
        goal: &str,
        unread: Result<usize, AppError>,
        me: &Ctx<Self>,
    ) {
        let check = self.merges.remove(goal).unwrap_or_default();
        if check.reopened
            && let Err(e) = self.go_on(goal, me).await
        {
            eprintln!("anvil: going on with goal {goal} after its PR's reopening failed: {e:?}");
        }
        let failed = unread.as_ref().err().map(|e| format!("{e:?}"));
        for to in check.waiting {
            to.reply(match &failed {
                Some(e) => Err(AppError::Precondition(format!(
                    "Checking the goal's merges failed: {e}"
                ))),
                None => Ok(()),
            });
        }
        match unread {
            // A start, verify, close or cleanup under way is waited out: the next pass ends the goal after it.
            Ok(0)
                if check.end
                    && !self.cleanups.contains_key(goal)
                    && !self.busy_unstoppable(goal) =>
            {
                if let Err(e) = self.end_closed(goal, me).await {
                    eprintln!("anvil: ending goal {goal} whose issue closed failed: {e:?}");
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("anvil: checking goal {goal}'s merges failed: {e:?}"),
        }
    }
}

impl HandleCall<goal::CloseGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CloseGroup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::CloseGroup> {
        let r = match self.running(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        match self.next_step(&r.goal, r.n).await {
            Err(e) => return Reply::now(Err(e)),
            Ok(Some((id, _))) => {
                return Reply::now(Err(AppError::Precondition(format!(
                    "Step {id} is still open: every step must pass before Close."
                ))));
            }
            Ok(None) => {}
        }
        // A one-shot's steps come from its approved plan: with none yet there is nothing done to close.
        match self.has_steps(&r.goal, r.n).await {
            Err(e) => return Reply::now(Err(e)),
            Ok(false) => {
                return Reply::now(Err(AppError::Precondition(
                    "This group has no steps yet: approve its plan and pass its steps before Close.".into(),
                )));
            }
            Ok(true) => {}
        }
        let finished: Result<String, sqlx::Error> =
            sqlx::query_scalar("SELECT finished_head FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&r.goal)
                .bind(r.n)
                .fetch_one(self.pool())
                .await;
        let finished = match finished {
            Err(e) => return Reply::now(Err(e.into())),
            Ok(h) if h.is_empty() => {
                return Reply::now(Err(AppError::Precondition(
                    "finish_group has not passed: the session runs it after its last step (the touched tests and a review), then Close."
                        .into(),
                )));
            }
            Ok(h) => h,
        };
        let pr = match self.pr_text(&r.goal, r.n).await {
            Ok(pr) => pr,
            Err(e) => return Reply::now(Err(e)),
        };
        if let Err(e) = self.refuse_finished(&r.goal).await {
            return Reply::now(Err(e));
        }
        if !self.busy.insert(r.goal.clone()) {
            return Reply::now(Err(AppError::Precondition(
                "This goal's group is busy (a verify or a start): try again in a moment.".into(),
            )));
        }
        let goal = r.goal.clone();
        let task = tokio::spawn(close(
            me.handle(),
            r.clone(),
            self.pool.clone(),
            self.forges.clone(),
            pr,
            finished,
        ));
        me.monitor(task, {
            let goal = goal.clone();
            move |got| work::Info::GroupClosed {
                goal: goal.clone(),
                closed: got.map_err(|e| e.to_string()),
            }
        });
        Reply::hold(move |s: &mut GoalsServer, to| {
            s.closes.insert(goal, Closing { to, r });
        })
    }
}

impl HandleCall<goal::CancelGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CancelGroup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::CancelGroup> {
        let r = match self.running(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        if m.asked.is_some_and(|n| n != r.n) {
            return Reply::now(Err(AppError::Precondition(format!(
                "This session builds group {} now: nothing was cancelled.",
                r.n
            ))));
        }
        if self.cleanups.contains_key(&r.goal) {
            return Reply::now(Err(AppError::Precondition(
                "This goal is being cancelled or ended already.".into(),
            )));
        }
        let goal = r.goal.clone();
        let work = self.cancel_group_off_loop(r).await;
        self.clean_up(
            &goal,
            async move {
                CleanedUp {
                    cancels: vec![work.await],
                    removed: vec![],
                }
            },
            me,
        );
        Reply::hold(move |s: &mut Self, from| {
            s.cleanups.insert(goal, Cleanup::Group(from));
        })
    }
}

/// Types `line` into session `id` once it is ready (a resumed CLI is still starting), off the actor loop: retried while
/// the reader's prompt holds unsent text, given up when the session goes.
pub(super) fn tell(terminals: Terminals, id: String, line: String) {
    tokio::spawn(async move {
        if !terminals
            .wait_ready(&id, Duration::from_secs(2), Duration::from_secs(3600))
            .await
        {
            eprintln!("anvil: session {id} ended before it could be told: {line}");
            return;
        }
        loop {
            match terminals.type_line(&id, &line).await {
                TypeOutcome::Typed => return,
                TypeOutcome::Gone => {
                    eprintln!("anvil: telling session {id} failed: the session is gone");
                    return;
                }
                TypeOutcome::Waiting => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        CONTAINER, GoalIssue, Ran, issue_ref, locked, pr_text, prune_volumes, run_verify,
        verify_command,
    };
    use crate::proto::anvil::v1::{GetGoalResponse, Goal, GoalGroup};
    use anvil_core::local::goal::Progress;
    use std::time::Duration;

    #[test]
    fn the_description_is_a_placeholder_titled_by_the_goal() {
        let got = GetGoalResponse {
            goal: Some(Goal {
                title: "Speed up reviews".into(),
                slug: "speed".into(),
                ..Default::default()
            })
            .into(),
            groups: (1..=2)
                .map(|n| GoalGroup {
                    n,
                    title: format!("Part {n}"),
                    notes: format!("Notes of {n}."),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let forge = |f: Option<&str>, key: &str| GoalIssue {
            forge: f.map(str::to_owned),
            key: key.into(),
            ..Default::default()
        };
        let one = pr_text(
            &got,
            "# Plan: Speed up\n\nCache the diffs.\n",
            &forge(Some("#7"), ""),
            1,
        );
        assert_eq!(
            one.body,
            "**Speed up reviews**\n\n# Plan: Speed up\n\nCache the diffs.\n\nPart of #7\n"
        );
        for no in ["## Groups", "## Facts", "Part 1", "Notes of", "Refs", "ANV"] {
            assert!(!one.body.contains(no), "{no} in {}", one.body);
        }
        assert_eq!(one.title, "WIP: Speed up reviews");
        // A one-group goal: its merge closes the issue; the goal's title too, no slug or group; still `WIP:`.
        let single = GetGoalResponse {
            groups: got.groups[..1].to_vec(),
            ..got.clone()
        };
        let pr = pr_text(&single, "", &forge(Some("#7"), ""), 1);
        assert_eq!(pr.body, "**Speed up reviews**\n\nCloses #7\n");
        assert_eq!(pr.title, "WIP: Speed up reviews");
        assert_eq!(
            pr_text(&single, "", &forge(None, ""), 1).body,
            "**Speed up reviews**\n"
        );
        // No goal plan (a one-shot): the issue's first line.
        let bare = GoalIssue {
            body: "\n\nReviews are slow.\nMore.\n".into(),
            ..Default::default()
        };
        assert_eq!(
            pr_text(&single, "", &bare, 1).body,
            "**Speed up reviews**\n\nReviews are slow.\n"
        );
        // A keyed issue: the Anvil key, after the forge line, never in the title.
        let keyed = pr_text(&single, "", &forge(Some("#7"), "ANVIL-12"), 1);
        assert_eq!(
            keyed.body,
            "**Speed up reviews**\n\nCloses #7\n\nAnvil issue ANVIL-12\n"
        );
        assert!(!keyed.title.contains("ANVIL"), "{}", keyed.body);
    }

    #[test]
    fn verify_runs_without_the_sessions_environment() {
        let cmd = verify_command("/", "true", None);
        let removed: Vec<_> = cmd
            .as_std()
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for v in [
            "ANVIL_SESSION",
            "ANVIL_MCP_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "PI_CODING_AGENT_DIR",
            "MCP_TOOL_TIMEOUT",
        ] {
            assert!(
                removed.iter().any(|r| r == v),
                "{v} reaches the verify: {removed:?}"
            );
        }
    }

    /// Dead includes a zombie: in CI's container PID 1 never reaps a killed process, and `kill -0` still finds it.
    fn alive(pid: &str) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        !out.is_empty() && !out.starts_with('Z')
    }

    #[tokio::test]
    async fn a_verify_ends_with_everything_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        // Out of time: the shell and the grandchild it left in the background both end.
        let (ran, out) = run_verify(
            cwd,
            cwd,
            "sleep 600 & echo $! > bg; sleep 600",
            std::time::Duration::from_secs(2),
        )
        .await;
        assert!(!ran.passed() && out.contains("was stopped"), "{out}");
        let bg = std::fs::read_to_string(dir.path().join("bg")).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !alive(bg.trim()),
            "the background sleep outlived the verify"
        );
        // Passed, with a server-like child still running: it ends too.
        let (ran, _) = run_verify(
            cwd,
            cwd,
            "sleep 600 & echo $! > bg2",
            std::time::Duration::from_secs(60),
        )
        .await;
        assert!(ran.passed());
        let bg = std::fs::read_to_string(dir.path().join("bg2")).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !alive(bg.trim()),
            "a background child outlived a passing verify"
        );
        // A process that leaves the group but keeps the output open can't hold the verify past a few seconds.
        let started = std::time::Instant::now();
        let (ran, out) = run_verify(
            cwd,
            cwd,
            // It keeps writing: once Anvil stops reading, its next write fails and it dies of SIGPIPE.
            "echo before; perl -e 'use POSIX; setsid(); $|=1; while (1) { print \"x\"; select(undef, undef, undef, 0.05) }' & echo $! > esc; sleep 1",
            std::time::Duration::from_secs(60),
        )
        .await;
        assert!(ran.passed() && out.contains("before"), "{out}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "{:?}",
            started.elapsed()
        );
        let esc = std::fs::read_to_string(dir.path().join("esc")).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let left = alive(esc.trim());
        if left {
            std::process::Command::new("kill")
                .arg(esc.trim())
                .status()
                .unwrap();
        }
        assert!(
            !left,
            "the escaped writer kept a reader alive in Anvil after the verify"
        );
    }

    #[tokio::test]
    async fn the_main_checkouts_wrapper_runs_never_the_worktrees() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let [main, wt] = dirs.each_ref().map(|d| d.path());
        let run = async |verify: &str| {
            let limit = std::time::Duration::from_secs(60);
            run_verify(main.to_str().unwrap(), wt.to_str().unwrap(), verify, limit).await
        };
        let write = |at: &std::path::Path, body: &str| {
            use std::os::unix::fs::PermissionsExt;
            let wrapper = at.join(CONTAINER);
            std::fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
            std::fs::write(&wrapper, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let verify = "echo \"it's $((1 + 1))\" && touch ran";
        // Neither has the wrapper: run here; an exit 3 is just a failure.
        let (ran, out) = run(verify).await;
        assert!(ran.passed() && out.contains("it's 2"), "{out}");
        assert_eq!(run("exit 3").await.0, Ran::Failed);
        std::fs::remove_file(wt.join("ran")).unwrap();
        // Only the worktree has one: it may be the session's, so nothing runs.
        let swapped = "touch swapped\nexec \"$@\"";
        write(wt, swapped);
        let (ran, out) = run(verify).await;
        assert!(
            ran == Ran::Failed && out.contains(main.to_str().unwrap()),
            "{out}"
        );
        assert!(!wt.join("swapped").exists() && !wt.join("ran").exists());
        // The main checkout's runs, in the worktree (found from `$0`, as the real one does), whatever the worktree's is:
        // the same, edited or deleted. It gets `bash -c <verify>`, the verify untouched, and its output comes back.
        let real = "cd \"$(dirname \"$0\")/..\"\nprintf '%s\\n' \"$@\" > wrapped\nexec \"$@\"";
        write(main, real);
        for worktrees in [Some(real), Some(swapped), None] {
            match worktrees {
                Some(body) => write(wt, body),
                None => std::fs::remove_file(wt.join(CONTAINER)).unwrap(),
            }
            let (ran, out) = run(verify).await;
            assert!(ran.passed() && out.contains("it's 2"), "{out}");
            assert_eq!(
                std::fs::read_to_string(wt.join("wrapped")).unwrap(),
                format!("bash\n-c\n{verify}\n")
            );
            assert!(!wt.join("swapped").exists());
            for made in ["wrapped", "ran"] {
                std::fs::remove_file(wt.join(made)).unwrap();
            }
        }
        // The wrapper's own exit 3 (act exits 1 for any failed job): its container didn't start, nothing ran.
        write(main, "echo 'Docker is not running' >&2\nexit 3");
        let (ran, out) = run("touch host").await;
        assert!(
            ran == Ran::NoContainer && out.contains("Docker is not running"),
            "{out}"
        );
        assert!(!wt.join("host").exists());
        // One that can't be read is never taken for a repository without one.
        std::fs::remove_file(main.join(CONTAINER)).unwrap();
        std::fs::create_dir(main.join(CONTAINER)).unwrap();
        let (ran, out) = run("touch host").await;
        assert!(
            ran == Ran::Failed && out.contains("could not read"),
            "{out}"
        );
        assert!(!wt.join("host").exists());
    }

    #[tokio::test]
    async fn prune_volumes_runs_the_wrappers_prune_only_when_it_has_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        // No wrapper: nothing to run.
        prune_volumes(cwd);
        // An older wrapper, without --prune, would run it as a container command: it isn't called.
        let wrapper = dir.path().join(CONTAINER);
        std::fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        std::fs::write(&wrapper, "#!/bin/sh\necho \"$@\" > called\n").unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        prune_volumes(cwd);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!dir.path().join("called").exists());
        // One that knows it is run with it.
        std::fs::write(
            &wrapper,
            "#!/bin/sh\n[ \"$1\" = --prune ] && echo \"$@\" > pruned\n",
        )
        .unwrap();
        prune_volumes(cwd);
        let pruned = dir.path().join("pruned");
        for _ in 0..100 {
            if std::fs::read_to_string(&pruned).is_ok_and(|s| s.trim() == "--prune") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the wrapper's --prune never ran");
    }

    #[test]
    fn a_filed_issue_is_referred_to_by_number_in_its_repository_and_in_full_elsewhere() {
        let url = "http://forge.test/rh/anvil/issues/91";
        assert_eq!(issue_ref(url, "rh/anvil").as_deref(), Some("#91"));
        assert_eq!(issue_ref(url, "rh/other").as_deref(), Some("rh/anvil#91"));
        assert_eq!(issue_ref("", "rh/anvil"), None);
        assert_eq!(
            issue_ref("http://forge.test/rh/anvil/pulls/9", "rh/anvil"),
            None
        );
    }

    fn groups(states: &[&str]) -> Vec<(i64, String)> {
        states
            .iter()
            .enumerate()
            .map(|(i, s)| (i as i64 + 1, (*s).to_owned()))
            .collect()
    }

    #[test]
    fn groups_start_one_at_a_time_in_order() {
        let g = groups(&["not_started", "not_started"]);
        assert_eq!(locked(Some(Progress::Ready), &g, None, 1), "");
        assert!(locked(Some(Progress::Ready), &g, None, 2).contains("when group 1 closes"));
        assert!(locked(Some(Progress::SetupFailed), &g, None, 1).contains("setup failed"));
        let g = groups(&["running", "not_started"]);
        assert!(locked(Some(Progress::Ready), &g, None, 2).starts_with("Group 1 is running"));
        // A closed group's PR needn't merge first.
        let g = groups(&["closed", "not_started"]);
        assert_eq!(locked(Some(Progress::Ready), &g, None, 2), "");
        let g = groups(&["done", "not_started", "not_started"]);
        assert_eq!(locked(Some(Progress::Ready), &g, None, 2), "");
        assert!(locked(Some(Progress::Ready), &g, None, 3).contains("when group 2 closes"));
    }
}
