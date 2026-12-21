//! Group sessions (goals/group-sessions PR 3): a ready goal's groups run one at a time, each in its own worktree and
//! `group` terminal session. The agent ticks steps through Anvil's MCP tools (Anvil runs each verify command), the
//! reader ticks manual ones, Close checks the commits, and Group done unlocks the next group without a merge.

use crate::local::spans;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use super::*;
use crate::local::checks::LocalChecks;
use crate::local::inbox::Inbox;
use crate::local::issues::{PrHome, StoredPr};
use crate::local::terminals::{Purpose, StartSession};
use crate::review::pr::PrActor;

pub(super) mod finish;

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
const VERIFY_LIMIT: Duration = Duration::from_secs(60 * 60);
/// How long a group's `scripts/prepare-worktree.sh` may run as it starts: a cold `npm ci` takes minutes.
const PREPARE_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The repository's script that installs a worktree's packages and fetches the workbench server.
const PREPARE: &str = "scripts/prepare-worktree.sh";
/// How much of a verify's output is kept: its last lines.
const OUTPUT_LINES: usize = 200;

/// Why group `n` cannot start now; empty when it can. `groups` are `(n, state)`.
pub(super) fn locked(progress: Option<Progress>, groups: &[(i64, String)], n: i64) -> String {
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
struct Running {
    goal: String,
    n: i64,
    worktree: String,
    base: String,
    branch: String,
    cwd: String,
}

/// The last `OUTPUT_LINES` lines of a command's output.
fn tail(s: &str) -> String {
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

/// What a new worktree starts with from the main checkout at `main`, as a branch there would: each ignored `node_modules`
/// and the debug build (`target/debug`, the build scripts' downloads and output included), copied on write (APFS
/// clones on macOS, reflinks where the filesystem has them), so nothing is installed, downloaded or rebuilt again.
/// Only the build is copied, never `target` itself: a debug build reads `packages/web/build` from the path it was built at.
async fn seed(main: &str, worktree: &Path) -> Result<(), AppError> {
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

/// The worktree's container wrapper: a repository that has it runs its tests only there, never on the Mac.
const CONTAINER: &str = "scripts/in-container.sh";

/// How a verify (or a run_tests command) ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ran {
    Passed,
    Failed,
    /// The container wrapper couldn't start the container (Docker or act missing or down): its exit 3, before act runs,
    /// so nothing ran.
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
/// environment. A worktree with [`CONTAINER`] runs it through that, the verify passed as an argument, never pasted
/// into the script.
fn verify_command(cwd: &str, verify: &str, wrapped: bool) -> tokio::process::Command {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = tokio::process::Command::new(shell);
    if wrapped {
        cmd.args([
            "-l",
            "-c",
            &format!("exec 2>&1\nexec {CONTAINER} bash -c \"$1\""),
            "anvil-verify",
            verify,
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
async fn run_verify(cwd: &str, verify: &str, limit: Duration) -> (Ran, String) {
    let wrapped = Path::new(cwd).join(CONTAINER).is_file();
    run_shell(cwd, verify, limit, wrapped).await
}

/// [`run_verify`]'s run, in CI's container when `wrapped`, else on this machine.
async fn run_shell(cwd: &str, verify: &str, limit: Duration, wrapped: bool) -> (Ran, String) {
    let mut cmd = verify_command(cwd, verify, wrapped);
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
                Some(NO_CONTAINER) if wrapped => Ran::NoContainer,
                _ => Ran::Failed,
            };
            (ran, tail(&String::from_utf8_lossy(&out)))
        }
    }
}

/// How long a prune of removed worktrees' container volumes may run.
const PRUNE_LIMIT: Duration = Duration::from_secs(5 * 60);

/// After a goal worktree is removed: the main checkout's [`CONTAINER`] drops the Docker volumes of every worktree that
/// is gone (`--prune`), on the host, detached so removal never waits on Docker. Only a wrapper that knows `--prune`
/// runs it: an older one would take it as a command to run in the container. A failure (Docker down) is only logged.
fn prune_volumes(cwd: &str) {
    let has_prune = std::fs::read_to_string(Path::new(cwd).join(CONTAINER))
        .is_ok_and(|s| s.contains("--prune"));
    if !has_prune {
        return;
    }
    let cwd = cwd.to_owned();
    tokio::spawn(async move {
        let (ran, out) = run_shell(&cwd, &format!("{CONTAINER} --prune"), PRUNE_LIMIT, false).await;
        if !ran.passed() {
            eprintln!("anvil: pruning removed worktrees' container volumes failed: {out}");
        }
    });
}

/// What Start group needs, gathered in the server's loop; [`StartJob::run`] does the slow part off it.
struct StartJob {
    goal: String,
    n: i64,
    kind: Kind,
    cwd: String,
    slug: String,
    /// The goal's title: its PR's, opened when group 1 starts.
    title: String,
    data: PathBuf,
    /// The previous group's branch after a Group done; `None`: the default branch, fetched.
    base: Option<String>,
    command: String,
    /// The goal's model, when the group runs the goal's CLI.
    model: String,
    brief: String,
    /// The latest stage of each kind, as `<stage>.md`.
    stages: Vec<(String, String)>,
    /// The repository or group session that builds the group once its plan is approved; `None`: Anvil starts a group
    /// session then.
    driver: Option<String>,
    /// The goal's worktree, branch and open PR from an earlier group: every group of a goal works in them.
    shared: Option<Shared>,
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

/// Whether the goal's PRs are Local: its stored PR's home, else where a new one would open.
async fn on_local(pool: &SqlitePool, goal: &str, cwd: &str) -> Result<bool, AppError> {
    let url: Option<String> = sqlx::query_scalar(
        "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_url != '' ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_optional(pool)
    .await?;
    Ok(match url {
        Some(url) => matches!(
            crate::local::issues::stored_pr(pool, &url).await?,
            StoredPr::Found(PrHome::Local(_), _)
        ),
        None => matches!(
            crate::local::issues::pr_home(pool, cwd).await?,
            PrHome::Local(_)
        ),
    })
}

/// The branch the goal's groups start from and its PR goes into: on Local the local default branch (a Local merge
/// moves only it, never `origin/main`), else the default branch as last fetched (`origin/main`).
pub(super) async fn base_branch(
    pool: &SqlitePool,
    goal: &str,
    cwd: &str,
) -> Result<String, AppError> {
    if on_local(pool, goal, cwd).await? {
        return crate::local::local_default_branch(cwd).await;
    }
    crate::local::default_branch(cwd).await.ok_or_else(|| {
        AppError::Precondition(
            "No default branch to start from (origin/HEAD, main, master…).".into(),
        )
    })
}

/// `base_branch`, fetched from origin first when there is one, with a note for the brief when Local's branch is
/// behind its remote (Anvil leaves the reader's branch alone).
async fn start_branch(
    pool: &SqlitePool,
    goal: &str,
    cwd: &str,
) -> Result<(String, Option<String>), AppError> {
    let origin = git_text(cwd, &["remote"])
        .await?
        .lines()
        .any(|r| r == "origin");
    if origin {
        crate::local::git(cwd, &["fetch", "--quiet", "origin"]).await?;
    }
    let main = base_branch(pool, goal, cwd).await?;
    let remote = format!("origin/{main}");
    let behind = origin
        && !main.starts_with("origin/")
        && crate::local::commit_of(cwd, &format!("refs/remotes/{remote}"))
            .await
            .is_some()
        && git_text(cwd, &["rev-list", "--count", &format!("{main}..{remote}")]).await? != "0";
    let note = behind.then(|| {
        format!(
            "\n## Before the steps: {main} is behind {remote}\n\nThe goal's PR is Local, so this group starts from the \
             local `{main}`, which is behind `{remote}`. Anvil leaves `{main}` alone: the reader updates it.\n"
        )
    });
    Ok((main, note))
}

/// Where a group's PR goes: a group on the goal's branch has a commit as its base, so its PR goes into the default
/// branch; otherwise into its base branch.
pub(super) async fn pr_target(
    pool: &SqlitePool,
    goal: &str,
    cwd: &str,
    base: &str,
) -> Result<String, AppError> {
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
        Ok(start_branch(pool, goal, cwd).await?.0)
    } else {
        Ok(base.to_owned())
    }
}

/// Another group of the goal is still to do: the goal's worktree and branch stay for it. An ended goal (its issue closed
/// with groups left) has none still to do.
async fn goal_continues(pool: &SqlitePool, goal: &str, n: i64) -> Result<bool, sqlx::Error> {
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

impl StartJob {
    /// The group's worktree: `<data>/worktrees/<goal>/<n>/<repo>`.
    fn path(&self) -> PathBuf {
        let repo = Path::new(&self.cwd)
            .file_name()
            .map_or_else(|| "repo".into(), |n| n.to_string_lossy().into_owned());
        self.data
            .join("worktrees")
            .join(&self.goal)
            .join(self.n.to_string())
            .join(repo)
    }

    /// Makes (or reuses) the worktree, writes the goal's copy into it, and starts the group session.
    async fn run(
        mut self,
        pool: SqlitePool,
        ledger: Ledger,
        terminals: Terminals,
    ) -> Result<String, AppError> {
        let shared = self.shared.take();
        let path = shared
            .as_ref()
            .map_or_else(|| self.path(), |s| PathBuf::from(&s.worktree));
        let path_s = path.to_string_lossy().into_owned();
        let branch = match &shared {
            Some(s) => s.branch.clone(),
            None => format!("{}{}-{}", self.prefix, self.slug, self.n),
        };
        let base = match (&shared, self.base.clone()) {
            (Some(_), _) => self.merge_default(&pool, &path_s, &branch).await?,
            (None, Some(b)) => b,
            (None, None) => {
                let (main, note) = start_branch(&pool, &self.goal, &self.cwd).await?;
                self.brief += note.as_deref().unwrap_or_default();
                main
            }
        };
        let pr = shared.and_then(|s| s.pr);
        // A worktree left by an earlier start (or a Cancel that kept it) is reused as it is.
        if !path.is_dir() {
            add_worktree(&self.cwd, &path, &branch, &base).await?;
        }
        self.prepare(&pool, &path).await;
        self.write_copy(&path).await?;
        // The group's first stage: a fresh plan session, fenced read-only, plans it against the code as it is. Its
        // approved plan goes to the driver, or to a group session Anvil starts then (`start_act`).
        let prompt = format!(
            "Use the group-planner skill. You're planning group {} of {}. Read .anvil-goals/{}/brief.md first.",
            self.n, self.slug, self.slug
        );
        let session = terminals
            .start_session(StartSession {
                kind: self.kind.as_str().to_owned(),
                cwd: path_s.clone(),
                prompt,
                command: match self.command.trim() {
                    "" => self.kind.default_command().to_owned(),
                    c => c.to_owned(),
                },
                model: self.model.clone(),
                size: (0, 0),
                purpose: Purpose::Plan,
                issue_type: String::new(),
                resume: String::new(),
            })
            .await?
            .id;
        let linked = async {
            let mut tx = crate::begin(&pool).await?;
            sqlx::query(
                "UPDATE goal_groups SET state = 'running', session_id = ?1, plan_session_id = ?1, driver = ?2, \
                 branch = ?3, worktree = ?4, base = ?5, patch_path = '', finished_head = '', finishing = '', \
                 base_fails = '[]', skips = '[]' WHERE goal_id = ?6 AND n = ?7",
            )
            .bind(&session)
            .bind(self.driver.as_deref().unwrap_or_default())
            .bind(&branch)
            .bind(&path_s)
            .bind(&base)
            .bind(&self.goal)
            .bind(self.n)
            .execute(&mut *tx)
            .await?;
            if let Some((number, url)) = &pr {
                sqlx::query("UPDATE goal_groups SET pr_number = ?, pr_url = ? WHERE goal_id = ? AND n = ?")
                    .bind(number)
                    .bind(url)
                    .bind(&self.goal)
                    .bind(self.n)
                    .execute(&mut *tx)
                    .await?;
            }
            let change = group_change(
                &self.goal,
                self.n,
                "group",
                json!({ "state": "not_started" }),
                json!({ "state": "running", "session": session, "branch": branch }),
            );
            ledger::record(&mut tx, &Actor::Reader, change).await?;
            ledger.commit(tx).await
        }
        .await;
        if let Err(e) = linked {
            // A session no group knows could never be closed: end it. The write's error is the one returned.
            if let Err(u) = terminals.end(&session, "cancelled").await {
                eprintln!("anvil: ending an unlinked group session failed: {u:?}");
            }
            return Err(e);
        }
        Ok(session)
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
        let (main, note) = start_branch(pool, &self.goal, &self.cwd).await?;
        self.brief += note.as_deref().unwrap_or_default();
        let merged = crate::local::git(worktree, &["merge", "--no-edit", "--quiet", &main]).await;
        // The branch's work already landed (its PR squash-merged): its tree is the default branch's, and only its old
        // commits differ. It restarts at the default branch, so the goal's PR lists this group's commits alone.
        if merged.is_ok()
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
            rewind_remote(pool, &self.forges, &self.cwd, branch, &main).await?;
        }
        if merged.is_err() {
            let files = git_text(worktree, &["diff", "--name-only", "--diff-filter=U"])
                .await
                .unwrap_or_default();
            crate::local::git(worktree, &["merge", "--abort"]).await?;
            let named = files
                .lines()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ");
            self.brief += &format!(
                "\n## Before the steps: merge {main}\n\nMerging {main} into this branch conflicts in {named}. Run \
                 `git merge {main}`, resolve it and commit. If you can't resolve it, send the reader an inbox thread \
                 (`inbox_send`) naming the files, and wait for their answer.\n"
            );
        }
        git_text(worktree, &["rev-parse", "HEAD"]).await
    }

    /// Runs the repository's [`PREPARE`] on this machine, outside any session's sandbox (which can't unpack the
    /// workbench server), on every start: it does nothing once the worktree is ready. A failure is a span and a note in
    /// the brief, never a failed start; a repository without the script is left alone.
    async fn prepare(&mut self, pool: &SqlitePool, path: &Path) {
        if !path.join(PREPARE).is_file() {
            return;
        }
        let started = spans::now_ms();
        let (ran, output) = run_shell(&path.to_string_lossy(), PREPARE, PREPARE_LIMIT, false).await;
        let passed = ran.passed();
        spans::ran(
            pool,
            spans::Span::Prepare { passed },
            &self.goal,
            self.n,
            "",
            started,
        )
        .await;
        if !passed {
            self.brief += &format!(
                "\n## Before the steps: the worktree isn't prepared\n\nAnvil ran `{PREPARE}` here as the group \
                 started, and it failed:\n\n````\n{output}\n````\n\nDon't rerun it in your sandbox: it can't \
                 unpack the workbench server there. If a build needs it, send the reader an inbox thread \
                 (`inbox_send`) with the error, and wait for their answer.\n"
            );
        }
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

/// `brief.md`: what the group session reads first (grill decision 8).
fn brief(got: &GetGoalResponse, plan: &Plan, facts: &[Value], n: i64) -> String {
    let goal = got.goal.as_option().cloned().unwrap_or_default();
    let mine = plan.groups.iter().find(|g| i64::from(g.n) == n);
    let title = mine.map(|g| g.title.as_str()).unwrap_or_default();
    let mut out = format!(
        "# Group {n} of {}: {title}\n\n## The goal\n\n{}\n\nThe goal is done when every group's steps pass. This \
         group closes when every step below passes and finish_group passes; the goal's next group then starts in this \
         session, worktree and branch, with its own brief.\n",
        goal.slug, goal.title
    );
    if let Some(g) = mine {
        if !g.summary.trim().is_empty() {
            out += &format!("\n## This group\n\n{}\n", g.summary.trim());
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
    let text = |id: &str| {
        facts
            .iter()
            .find(|f| f["id"] == id)
            .and_then(|f| f["text"].as_str())
            .unwrap_or_default()
            .to_owned()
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
                "- {}: {}\n",
                f["id"].as_str().unwrap_or_default(),
                t.lines().next().unwrap_or_default()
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
    out += "\n## The plan\n\nThe group's plan session plans it against the code and proposes it with propose_steps; \
            the reader approves it in Anvil. The approved plan is group-plan.md beside this brief: its steps replace the \
            steps above, and complete_step refuses until then. group_status shows the decision and its feedback.\n";

    out += "\n## How to finish\n\n\
            1. Work the steps in order. Commit as yourself, with no Co-Authored-By trailers.\n\
            2. After each step, call complete_step with its id: Anvil runs its verify command here. A failing verify \
            returns its output; fix the cause and call complete_step again.\n\
            3. A manual step waits for the reader to tick it on the goal page; group_status shows when it is.\n\
            4. Call record_deviation when the work departs from the plan. Record a bug, an idea or a correction \
            with issue_create, never in a file.\n\
            5. When every step passes and everything is committed, call finish_group with short notes for the pull \
            request: Anvil pushes to the goal's PR and waits for its CI and one review. Red CI: fix and call it again. \
            Findings: call record_verdicts first, then fix every Confirmed and Partly one with a test, then call \
            finish_group again (CI only). When it says finished, stop: the reader closes the session.\n";
    out
}

/// The goal's PR: its title (`WIP:` until Group 2's describe session writes its description) and its placeholder
/// description, the same for every group: an edit would start CI again.
#[derive(Clone)]
pub(super) struct Pr {
    pub(super) title: String,
    pub(super) body: String,
}

/// The goal's issue as its PR and branch name it: its body, its reference on the PR's forge when it was filed there,
/// and its Anvil and itsaplan keys.
#[derive(Default)]
pub(super) struct GoalIssue {
    pub(super) body: String,
    pub(super) forge: Option<String>,
    pub(super) key: String,
    pub(super) itsaplan_key: String,
}

impl GoalIssue {
    /// The PR's line naming the Anvil key, or "". Never the itsaplan key: after a closing word itsaplan would close
    /// its issue at the merge without the reader, and `issue` is no word itsaplan reads.
    pub(super) fn line(&self) -> String {
        match self.key.as_str() {
            "" => String::new(),
            key => format!("\nAnvil issue {key}\n"),
        }
    }
}

/// The PR's text: the goal's title and one line on what is being built (`line`), the forge's own issue reference
/// (`issue.forge`): `Closes` for a one-group goal, `Part of` otherwise, so no group's merge closes a goal half built;
/// and the Anvil key. No group, fact, step, review or itsaplan key: those stay on the goal page.
fn pr_text(got: &GetGoalResponse, line: &str, issue: &GoalIssue) -> Pr {
    let goal = got.goal.as_option().cloned().unwrap_or_default();
    let mut body = format!("**{}**\n", goal.title);
    if !line.is_empty() {
        body += &format!("\n{line}\n");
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
    Pr {
        title: format!("WIP: {}", goal.title),
        body,
    }
}

/// What the goal builds, in one line: the first sentence of the plan's approach (the prose between `# Plan:` and the
/// first `## `), else the issue body's first non-empty line, else "".
fn what_is_built(plan_md: &str, issue_body: &str) -> String {
    let approach: Vec<&str> = plan_md
        .lines()
        .skip_while(|l| !l.starts_with("# "))
        .skip(1)
        .skip_while(|l| l.trim().is_empty())
        .take_while(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(str::trim)
        .collect();
    let approach = approach.join(" ");
    // shortcut: cuts at the first ". ", so "e.g. " ends it early; fine for a placeholder Group 2's description replaces.
    if let Some(first) = approach.split_inclusive(". ").next().map(str::trim)
        && !first.is_empty()
    {
        return first.to_owned();
    }
    issue_body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_owned()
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
async fn on_branch(worktree: &str, branch: &str) -> Result<(), AppError> {
    if git_text(worktree, &["branch", "--show-current"]).await? == branch {
        return Ok(());
    }
    Err(AppError::Precondition(format!(
        "The worktree isn't on branch {branch}: check it out (git checkout {branch}), then call finish_group again."
    )))
}

async fn check_commits(worktree: &str, base: &str) -> Result<(), AppError> {
    let status = git_text(worktree, &["status", "--porcelain"]).await?;
    if !status.is_empty() {
        return Err(AppError::Precondition(format!(
            "Close refused: commit or remove these first.\n{status}"
        )));
    }
    let me = git_text(worktree, &["config", "user.email"])
        .await
        .unwrap_or_default();
    if me.is_empty() {
        return Err(AppError::Precondition(
            "Close refused: set git config user.email, so the commits can be checked as yours."
                .into(),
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
        if body
            .lines()
            .any(|l| l.trim().to_ascii_lowercase().starts_with("co-authored-by:"))
        {
            problems.push(format!("{short}: has a Co-Authored-By trailer"));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::Precondition(format!(
            "Close refused: rewrite these commits and close again.\n- {}",
            problems.join("\n- ")
        )));
    }
    Ok(())
}

/// Cancel's patch: the group's work since its base, committed and not, untracked files included. Empty: nothing to
/// save, and no file.
async fn save_patch(r: &Running, data: &Path) -> Result<String, AppError> {
    let wt = r.worktree.as_str();
    crate::local::git(wt, &["add", "--all", "--intent-to-add"]).await?;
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

    /// The running group `driver` waits on while its plan session plans it: that session's id, and the group.
    async fn planned_by(&self, driver: &str) -> Result<Option<(String, Running)>, AppError> {
        let row: Option<(String, String, i64, String, String, String, String)> = sqlx::query_as(
            "SELECT gg.session_id, gg.goal_id, gg.n, gg.worktree, gg.base, gg.branch, g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE gg.driver = ? AND gg.state = 'running'",
        )
        .bind(driver)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(plan, goal, n, worktree, base, branch, cwd)| {
            (
                plan,
                Running {
                    goal,
                    n,
                    worktree,
                    base,
                    branch,
                    cwd,
                },
            )
        }))
    }

    /// The cancelling of one running group: signal a finish_group to stop now, then off the loop stop its review,
    /// end its plan and group sessions (never a repository's own session), and reset the group to not_started.
    async fn cancel_group_off_loop(
        &mut self,
        r: Running,
    ) -> impl std::future::Future<Output = Result<(), AppError>> + Send + 'static {
        let review = finish::review_for_goal(&self.pool, &self.terminals, &r.goal)
            .await
            .ok()
            .flatten();
        let wait_active = self.stops.contains_key(&r.goal);
        if wait_active && let Some(tx) = self.stops.get(&r.goal) {
            tx.send_replace(true);
        }
        let (pool, ledger, data) = (self.pool.clone(), self.ledger.clone(), self.data_dir());
        let (terminals, inbox, pr, checks, forges) = (
            self.terminals.clone(),
            self.inbox.clone(),
            self.pr.clone(),
            self.local_checks.clone(),
            self.forges.clone(),
        );
        async move {
            cancel_group_now(
                &pool,
                &terminals,
                &inbox,
                &pr,
                &checks,
                &forges,
                &ledger,
                data,
                r,
                review,
                wait_active,
            )
            .await
        }
    }

    pub(super) async fn pr_text(&self, goal: &str) -> Result<Pr, AppError> {
        let got = self.get(goal).await?;
        let g = got.goal.as_option().cloned().unwrap_or_default();
        let plan_md = self
            .latest(goal, "plan")
            .await?
            .filter(|(_, j)| {
                matches!(
                    j["decision"].as_str(),
                    Some("approved" | "approved_with_feedback")
                )
            })
            .and_then(|(_, j)| j["proposal"]["markdown"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let issue = self.goal_issue(&g).await?;
        let line = what_is_built(&plan_md, &issue.body);
        Ok(pr_text(&got, &line, &issue))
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
            itsaplan_key: issue.itsaplan_key,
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

    async fn next_step(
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

    async fn prepare_start(&self, m: &goal::StartGroup) -> Result<StartJob, AppError> {
        let kind = Kind::parse(&m.kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| {
                AppError::Invalid(format!("Start with claude or pi, not {:?}.", m.kind))
            })?;
        self.refuse_ending(&m.goal_id)?;
        if self.busy.contains(&m.goal_id) {
            return Err(AppError::Precondition(
                "This goal's group is starting, closing or verifying a step: try again in a moment.".into(),
            ));
        }
        let got = self.get(&m.goal_id).await?;
        let goal = got.goal.as_option().cloned().unwrap_or_default();
        let Some(group) = got.groups.iter().find(|g| i64::from(g.n) == m.n) else {
            return Err(AppError::Invalid("No such group.".into()));
        };
        if !group.locked.is_empty() {
            return Err(AppError::Precondition(group.locked.clone()));
        }
        let previous = got.groups.iter().find(|g| i64::from(g.n) == m.n - 1);
        // Without the earlier group's worktree (removed by hand, or by an older build), the group starts a branch of
        // its own: from that group's while its PR waits (closed), else from the default branch. A Group done branch
        // may never have been pushed or reviewed, so neither its commits nor a PR into it are this group's.
        let base = previous
            .filter(|p| p.state == "closed" && !p.branch.is_empty())
            .map(|p| p.branch.clone());
        let plan: Plan = self
            .latest(&m.goal_id, "groups")
            .await?
            .and_then(|(_, j)| serde_json::from_value(j).ok())
            .unwrap_or_default();
        let facts = self.accepted_facts(&m.goal_id).await?;
        let brief = brief(&got, &plan, &facts, m.n);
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
        let prefix = crate::itsaplan::mirror::branch_prefix(&keys.key, &keys.itsaplan_key);
        Ok(StartJob {
            prefix,
            goal: m.goal_id.clone(),
            n: m.n,
            kind,
            cwd: goal.cwd,
            slug: goal.slug,
            title: goal.title,
            data: self.data_dir(),
            base,
            command: self.terminals.command(kind).await?,
            model: super::goal_model(self.pool(), &m.goal_id, kind).await?,
            brief,
            stages,
            driver: m.driver.clone(),
            shared,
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
        // The group's accepted facts, which the plan maps to the steps that prove them (none for a one-shot).
        let plan: Plan = self
            .latest(&r.goal, "groups")
            .await?
            .and_then(|(_, j)| serde_json::from_value(j).ok())
            .unwrap_or_default();
        let accepted: Vec<String> = plan
            .groups
            .iter()
            .find(|g| i64::from(g.n) == r.n)
            .map(|g| g.facts.clone())
            .unwrap_or_default();
        // Each step's cited paths, and its verify's paths and test lines, are checked in the worktree before the
        // reader sees the plan: a verify that runs nothing would pass nothing.
        let root = std::path::Path::new(&r.worktree);
        let exists = |p: &str| root.join(p).exists();
        let parsed = plan::group_plan(markdown, r.n as u32, &accepted);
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
        let steps = parsed.ok();
        let md = format!("# Draft: group {}\n\n{markdown}", r.n);
        let n = self
            .put_stage(
                session,
                &r.goal,
                "draft",
                &md,
                &json!({ "proposal": { "markdown": markdown, "group": r.n, "steps": steps } }),
            )
            .await?;
        Ok(Some(self.put_up(
            session,
            &r.goal,
            ProposalKind::Draft,
            n,
            Proposal {
                title: format!("Draft: group {}", r.n),
                body: markdown.to_owned(),
                body_html: anvil_core::markdown::render(markdown, &Default::default(), 1),
                ..Default::default()
            },
        )))
    }

    /// A group's plan was approved (`propose_steps`, decided): the plan goes to `.anvil-goals/<slug>/group-plan.md`,
    /// the session that builds the group takes it over (the driver that started the group, told in its terminal, or a
    /// group session Anvil starts), and the plan session ends.
    pub(super) async fn start_act(
        &self,
        plan_session: &str,
        goal: &str,
        n: i64,
        markdown: &str,
        conditions: &[String],
    ) -> Result<(), AppError> {
        let (slug, worktree, driver): (String, String, String) = sqlx::query_as(
            "SELECT g.slug, gg.worktree, gg.driver FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ? AND gg.n = ? AND gg.session_id = ? AND gg.state = 'running'",
        )
        .bind(goal)
        .bind(n)
        .bind(plan_session)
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
        let mut alive = None;
        for purpose in [Purpose::Repo, Purpose::Group] {
            if alive.is_none() && !driver.is_empty() {
                alive = self.terminals.purpose_session(&driver, purpose).await;
            }
        }
        let act = if alive.is_some() {
            let told = format!(
                "[Anvil] Group {n}'s plan is approved. Read {file}, which includes its conditions, then \
                 complete_step each step in order and finish_group, as before."
            );
            match self.terminals.type_line(&driver, &told).await {
                TypeOutcome::Typed => {}
                TypeOutcome::Gone => {
                    return Err(AppError::Precondition(
                        "The session that started this group stopped answering: start the group again."
                            .into(),
                    ));
                }
                // The reader's prompt has unsent text: retry off the actor loop until it is typed or the session goes.
                TypeOutcome::Waiting => {
                    let terminals = self.terminals.clone();
                    let (driver, told) = (driver.clone(), told);
                    tokio::spawn(async move {
                        loop {
                            match terminals.type_line(&driver, &told).await {
                                TypeOutcome::Typed => return,
                                TypeOutcome::Gone => {
                                    eprintln!(
                                        "anvil: typing the approved plan into session {driver} failed: the session is gone"
                                    );
                                    return;
                                }
                                TypeOutcome::Waiting => {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                }
                            }
                        }
                    });
                }
            }
            driver
        } else {
            let (kind, _) = self
                .terminals
                .purpose_session(plan_session, Purpose::Plan)
                .await
                .ok_or_else(|| AppError::Precondition("The plan session has ended.".into()))?;
            let command = self.terminals.command(kind).await?;
            self.terminals
                .start_session(StartSession {
                    kind: kind.as_str().to_owned(),
                    cwd: worktree.clone(),
                    prompt: format!(
                        "Use the group-session skill. You're on group {n} of {slug}. Read .anvil-goals/{slug}/brief.md \
                         and {file} first; group-plan.md includes its approval conditions."
                    ),
                    command: match command.trim() {
                        "" => kind.default_command().to_owned(),
                        c => c.to_owned(),
                    },
                    model: super::goal_model(self.pool(), goal, kind).await?,
                    size: (0, 0),
                    purpose: Purpose::Group,
                    issue_type: String::new(),
                    resume: String::new(),
                })
                .await?
                .id
        };
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query(
            "UPDATE goal_groups SET session_id = ?, driver = '' WHERE goal_id = ? AND n = ?",
        )
        .bind(&act)
        .bind(goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
        let change = group_change(
            goal,
            n,
            "group",
            json!({ "stage": "plan", "session": plan_session }),
            json!({ "stage": "act", "session": act }),
        );
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await?;
        self.terminals.end(plan_session, "closed").await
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

    /// The decision on group `n`'s latest draft and its feedback; `None` while none is decided.
    pub(super) async fn draft_decision(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Option<(String, String)>, AppError> {
        let drafts: Vec<String> = sqlx::query_scalar(
            "SELECT json FROM goal_stages WHERE goal_id = ? AND stage = 'draft' ORDER BY n DESC",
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
        let r = self.running(session).await?;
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
        crate::itsaplan::mirror::enqueue(&mut tx, goal, "tick", json!({ "step": step })).await?;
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
        crate::itsaplan::mirror::enqueue(&mut tx, goal, "tick", json!({ "step": step })).await?;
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
    /// group's own session ends; a repository session working on it carries on.
    pub(super) async fn group_done(&self, goal: &str, n: i64) -> Result<(), AppError> {
        self.refuse_ending(goal)?;
        // A finish_group or a verify still works in the worktree, which Group done may remove.
        if self.busy.contains(goal) {
            return Err(AppError::Precondition(
                "finish_group or a step's verify is running for this goal: Stop it (or let it end), then Group done."
                    .into(),
            ));
        }
        let mut tx = crate::begin(self.pool()).await?;
        let was: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT state, session_id FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(goal)
                .bind(n)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((state, session)) = was.filter(|(s, _)| !matches!(s.as_str(), "done" | "carried"))
        else {
            return Err(AppError::Precondition("That group is already done.".into()));
        };
        sqlx::query(
            "UPDATE goal_groups SET state = 'done', done_by = 'reader' WHERE goal_id = ? AND n = ?",
        )
        .bind(goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
        let change = group_change(
            goal,
            n,
            "group",
            json!({ "state": state }),
            json!({ "state": "done", "by": "reader" }),
        );
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        crate::itsaplan::mirror::enqueue(&mut tx, goal, "subtask_done", json!({ "n": n })).await?;
        goal_done(&mut tx, &Actor::Reader, goal).await?;
        self.ledger.commit(tx).await?;
        if state == "running"
            && let Some(session) = session
            && let Ok(Some((purpose, _))) = self.terminals.purpose_state(&session).await
            // Its builder, or its plan session: ending that withdraws the plan waiting for the reader.
            && matches!(purpose, Purpose::Group | Purpose::Plan)
            && let Err(e) = self.terminals.end(&session, "cancelled").await
        {
            eprintln!("anvil: ending group {n}'s session after Group done failed: {e:?}");
        }
        if goal_continues(self.pool(), goal, n).await? {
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
        let place = (cwd.as_str(), worktree.as_str(), self.data_dir());
        remove_worktree(self.pool(), &self.ledger, &Actor::Reader, (goal, n), place).await;
        Ok(())
    }
}

/// A closed group's worktree, kept since Close, goes once the group is done, its PR is closed or its goal ends: forced,
/// as its work is pushed and its build is ignored files. Work left uncommitted (a slip in the workflow) is saved first
/// as a patch, as Cancel saves a group's, recorded on the group and commented on the goal's issue; if it can't be saved,
/// the worktree is kept. Failing to remove it is logged; the group's state doesn't wait on it.
/// `group`: the goal and the group's number; `place`: the main checkout, the worktree and Anvil's data directory.
pub(super) async fn remove_worktree(
    pool: &SqlitePool,
    ledger: &Ledger,
    actor: &Actor,
    (goal, n): (&str, i64),
    (cwd, worktree, data): (&str, &str, PathBuf),
) {
    if worktree.is_empty() {
        return;
    }
    let mut patch = String::new();
    let removed = if Path::new(worktree).is_dir() {
        // From HEAD: the committed work is on the branch already, so only what isn't committed goes in the patch.
        let r = Running {
            goal: goal.to_owned(),
            n,
            worktree: worktree.to_owned(),
            base: "HEAD".into(),
            branch: String::new(),
            cwd: cwd.to_owned(),
        };
        match save_patch(&r, &data).await {
            Ok(p) => patch = p,
            Err(e) => {
                eprintln!(
                    "anvil: saving {worktree}'s uncommitted work failed, so it is kept: {e:?}"
                );
                return;
            }
        }
        crate::local::git(cwd, &["worktree", "remove", "--force", worktree]).await
    } else {
        // Deleted by hand: git forgets it.
        crate::local::git(cwd, &["worktree", "prune"]).await
    };
    if let Err(e) = removed {
        eprintln!("anvil: removing the worktree {worktree} failed: {e:?}");
        return;
    }
    prune_volumes(cwd);
    let cleared = async {
        let mut tx = crate::begin(pool).await?;
        sqlx::query(
            "UPDATE goal_groups SET worktree = '', patch_path = COALESCE(NULLIF(?, ''), patch_path) \
             WHERE goal_id = ? AND n = ?",
        )
        .bind(&patch)
        .bind(goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
        let change = group_change(
            goal,
            n,
            "worktree",
            json!({ "worktree": worktree }),
            json!({ "worktree": "", "removed": true, "patch": patch }),
        );
        ledger::record(&mut tx, actor, change).await?;
        let issue: Option<String> = sqlx::query_scalar(
            "SELECT issue_id FROM goals WHERE id = ? AND issue_id IS NOT NULL AND issue_id != ''",
        )
        .bind(goal)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(issue) = issue.filter(|_| !patch.is_empty()) {
            let body = format!(
                "Group {n}'s worktree had uncommitted work when it was removed. It is saved as `{patch}`; \
                 apply it with `git apply`. Its PR holds only the committed work."
            );
            let comment = Change {
                subject: Subject::Issue,
                id: &issue,
                action: "comment",
                from: serde_json::Value::Null,
                to: json!({ "body": body }),
            };
            ledger::record(&mut tx, actor, comment).await?;
        }
        ledger.commit(tx).await
    }
    .await;
    if let Err(e) = cleared {
        eprintln!("anvil: forgetting the removed worktree {worktree} failed: {e:?}");
    }
}

/// The last group done: the goal is done, in the same transaction as the group.
async fn goal_done(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    goal: &str,
) -> Result<(), AppError> {
    let done = sqlx::query(
        "UPDATE goals SET progress = 'done', updated_ms = ? WHERE id = ? AND progress = 'ready' \
         AND NOT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state != 'done')",
    )
    .bind(now_ms())
    .bind(goal)
    .bind(goal)
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() > 0 {
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action: "progress",
            from: json!({ "progress": "ready" }),
            to: json!({ "progress": "done" }),
        };
        ledger::record(tx, actor, change).await?;
        crate::itsaplan::mirror::enqueue(tx, goal, "goal_done", json!({})).await?;
        close_issue(tx, actor, goal).await?;
        crate::local::inbox::close_goal_threads(tx, actor, goal).await?;
    }
    Ok(())
}

/// The goal is done: its issue, every issue it covers (`goal_covers`) and a lane goal's group issues left open (a
/// group the reader marked done), still open or in progress, close with the goal's last PR as evidence (or, with no
/// PR, a note that every group is done).
async fn close_issue(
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
async fn close_group_issues(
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
    // The goal's own issue moves on itsaplan with the goal (`goal_done`); a covered one moves on its own.
    let own: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM goals WHERE id = ? AND issue_id = ?)")
            .bind(goal)
            .bind(issue)
            .fetch_one(&mut **tx)
            .await?;
    if !own {
        crate::itsaplan::mirror::enqueue_issue(tx, issue).await?;
    }
    Ok(())
}

/// A closed group with a PR, waiting for it to merge.
#[derive(sqlx::FromRow)]
struct Waiting {
    n: i64,
    pr_number: i64,
    pr_url: String,
    branch: String,
    worktree: String,
    cwd: String,
}

/// Checks `goal`'s closed groups' PRs for merges: a merged PR marks its group done, and the goal done once its last
/// group is. GetGoal and a closed issue's goal ending both run it. The PRs it could not read (signed out, unreachable),
/// by count: those groups are neither merged nor known unmerged.
pub(super) async fn check_goal_merged(
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    goal: String,
    data: PathBuf,
) -> Result<usize, AppError> {
    let rows: Vec<Waiting> = sqlx::query_as(
        "SELECT gg.n, gg.pr_number, gg.pr_url, gg.branch, gg.worktree, g.cwd FROM goal_groups gg \
         JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.goal_id = ? AND gg.state = 'closed' AND gg.pr_number IS NOT NULL",
    )
    .bind(&goal)
    .fetch_all(&pool)
    .await?;
    let Some(cwd) = rows.first().map(|w| w.cwd.clone()) else {
        return Ok(0);
    };
    check_merged(pool, forges, ledger, goal, cwd, rows, data).await
}

/// The merged check off the loop: each closed group whose PR merged is done (`done_by = merge`) and its branch
/// deleted in the main checkout. Each row's PR is read where its url says (one goal may hold PRs of both homes); a
/// Forgejo PR is skipped quietly while signed out.
async fn check_merged(
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    goal: String,
    cwd: String,
    waiting: Vec<Waiting>,
    data: PathBuf,
) -> Result<usize, AppError> {
    let mut unread = 0;
    for Waiting {
        n,
        pr_number: number,
        pr_url,
        branch,
        worktree,
        ..
    } in waiting
    {
        let (home, at) = match crate::local::issues::stored_pr(&pool, &pr_url).await {
            Ok(StoredPr::Found(home, at)) => (home, at),
            Ok(StoredPr::SignedOut) => {
                unread += 1;
                continue;
            }
            Err(e) => {
                eprintln!("anvil: reading the PR {pr_url} failed: {e:?}");
                unread += 1;
                continue;
            }
        };
        let repo = home.key();
        let pr = match forge_for(&forges, &repo).await {
            Ok(forge) => {
                forge
                    .pull(&repo, at, anvil_core::workbench::Role::Author)
                    .await
            }
            Err(e) => {
                eprintln!("anvil: no forge for {pr_url}: {e:?}");
                unread += 1;
                continue;
            }
        };
        // One unreadable PR (deleted, a renamed repository) doesn't hold up the others.
        let pr = match pr {
            Ok(pr) => pr,
            Err(e) => {
                eprintln!("anvil: reading {pr_url} failed: {e:?}");
                unread += 1;
                continue;
            }
        };
        let forgejo = match home {
            PrHome::Forgejo(_) => Actor::System("forgejo"),
            PrHome::Local(_) => Actor::System("anvil"),
        };
        if !pr.merged {
            // Closed without a merge: no later group commits to it (one still running drops it, so its Close opens a new
            // PR), and it is no longer watched; the group keeps its link. Its worktree goes once no group of the goal
            // needs it; the branch stays, as the group does, for the reader.
            if pr.state == anvil_core::workbench::PrState::Closed {
                sqlx::query(
                    "UPDATE goal_groups SET pr_number = NULL, \
                     pr_url = CASE WHEN state IN ('running', 'not_started') THEN '' ELSE pr_url END \
                     WHERE goal_id = ? AND pr_number = ?",
                )
                .bind(&goal)
                .bind(number)
                .execute(&pool)
                .await?;
            }
            if pr.state == anvil_core::workbench::PrState::Closed
                && !goal_continues(&pool, &goal, n).await?
            {
                remove_worktree(
                    &pool,
                    &ledger,
                    &forgejo,
                    (&goal, n),
                    (&cwd, &worktree, data.clone()),
                )
                .await;
            }
            continue;
        }
        let mut tx = crate::begin(&pool).await?;
        let done = sqlx::query(
            "UPDATE goal_groups SET state = 'done', done_by = 'merge' WHERE goal_id = ? AND n = ? \
             AND state = 'closed'",
        )
        .bind(&goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
        // A group still on the goal's branch had this PR too: merged, it is finished, so that group's Close opens a
        // new one.
        sqlx::query(
            "UPDATE goal_groups SET pr_number = NULL, pr_url = '' WHERE goal_id = ? AND pr_number = ? \
             AND state IN ('running', 'not_started')",
        )
        .bind(&goal)
        .bind(number)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() > 0 {
            let change = group_change(
                &goal,
                n,
                "group",
                json!({ "state": "closed" }),
                json!({ "state": "done", "by": "merge", "pr": number }),
            );
            ledger::record(&mut tx, &forgejo, change).await?;
            crate::itsaplan::mirror::enqueue(&mut tx, &goal, "subtask_done", json!({ "n": n }))
                .await?;
            close_group_issues(&mut tx, &forgejo, &goal, n, &pr_url).await?;
            goal_done(&mut tx, &forgejo, &goal).await?;
        }
        ledger.commit(tx).await?;
        // The goal's worktree and branch stay until its last group is done.
        if goal_continues(&pool, &goal, n).await? {
            continue;
        }
        // The worktree first: git won't delete a branch a worktree has checked out.
        remove_worktree(
            &pool,
            &ledger,
            &forgejo,
            (&goal, n),
            (&cwd, &worktree, data.clone()),
        )
        .await;
        // Squashed (always on Local, often on Forgejo), so `-D`: git can't see the merge locally.
        if !branch.is_empty()
            && let Err(e) = crate::local::git(&cwd, &["branch", "-D", &branch]).await
        {
            eprintln!("anvil: deleting merged branch {branch} failed: {e:?}");
        }
    }
    Ok(unread)
}

/// A group's PR, opened: kept on the group, and linked to the goal's issue (never its text). The goal's done closes
/// the issue: an earlier group's merge must not.
/// `pr`: its repository, number and url.
async fn store_pr(
    pool: &SqlitePool,
    ledger: &Ledger,
    actor: &Actor,
    goal: &str,
    n: i64,
    (repo, number, url): (&str, i64, &str),
) -> Result<(), AppError> {
    let mut tx = crate::begin(pool).await?;
    sqlx::query("UPDATE goal_groups SET pr_number = ?, pr_url = ? WHERE goal_id = ? AND n = ?")
        .bind(number)
        .bind(url)
        .bind(goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
    let change = group_change(
        goal,
        n,
        "pr",
        Value::Null,
        json!({ "pr": number, "url": url }),
    );
    ledger::record(&mut tx, actor, change).await?;
    // The goal's issue keeps the link (never the PR's text); the goal's done closes the issue, not the PR's merge.
    let issue: Option<String> = sqlx::query_scalar("SELECT issue_id FROM goals WHERE id = ?")
        .bind(goal)
        .fetch_one(&mut *tx)
        .await?;
    // A lane's goal has no issue of its own: its groups' issues close with their PRs.
    if let Some(issue) = issue {
        sqlx::query(
            "INSERT INTO issue_links (issue_id, repo, number, url, added_ms, by_goal) VALUES (?, ?, ?, ?, ?, 1) \
             ON CONFLICT DO UPDATE SET by_goal = 1",
        )
        .bind(&issue)
        .bind(repo)
        .bind(number)
        .bind(url)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        let linked = Change {
            subject: Subject::Issue,
            id: &issue,
            action: "linked",
            from: Value::Null,
            to: json!({ "repo": repo, "pr": number, "url": url, "goal": goal, "group": n }),
        };
        ledger::record(&mut tx, actor, linked).await?;
    }
    ledger.commit(tx).await
}

/// What `publish` did: the PR's home when the group has commits on it (its CI to wait for), and whether the branch
/// went to origin (never on Local).
pub(super) struct Published {
    pub(super) home: Option<PrHome>,
    pub(super) pushed: bool,
}

/// The group's commits on the goal's PR: its text written (the PR opened when the goal has none, into the default
/// branch for a group on the goal's branch), then, on Forgejo, its branch pushed. A new PR's home is Forgejo when
/// origin is on the signed-in Forgejo, else Local (nothing pushed); an existing PR's is its stored url's. Nothing
/// when there is nothing to publish.
async fn publish(
    r: &Running,
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    ledger: &Ledger,
    pr: &Pr,
) -> Result<Published, AppError> {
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
        Some(url) => match crate::local::issues::stored_pr(pool, url).await? {
            // The goal's PR is updated, never a second one opened: its title before the push, only if it changed, so
            // the PR's CI runs once, for the push. Its description stays the placeholder until the describe session.
            StoredPr::Found(home, number) => {
                sync_pr(forges, &home.key(), number, pr).await?;
                Some(home)
            }
            StoredPr::SignedOut => return Err(crate::local::issues::sign_in_for(url)),
        },
        None if ahead => Some(crate::local::issues::pr_home(pool, &r.cwd).await?),
        None => None,
    };
    let pushed = ahead && matches!(home, Some(PrHome::Forgejo(_)));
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
        let into = pr_target(pool, &r.goal, &r.cwd, &r.base).await?;
        let base = into.strip_prefix("origin/").unwrap_or(&into);
        let (number, url) = forge
            .create_pull(&repo, &r.branch, base, &pr.title, &pr.body)
            .await
            .map_err(|e| {
                AppError::Precondition(match home {
                    PrHome::Forgejo(_) => {
                        format!("The branch is pushed, but Forgejo refused the PR: {e}")
                    }
                    PrHome::Local(_) => format!("Anvil could not open the Local PR: {e}"),
                })
            })?;
        store_pr(
            pool,
            ledger,
            &Actor::Reader,
            &r.goal,
            r.n,
            (&repo, number, &url),
        )
        .await?;
    }
    Ok(Published {
        home: home.filter(|_| ahead),
        pushed,
    })
}

/// Close off the loop: the checks; when origin is on the configured Forgejo, the push and the PR. The worktree stays,
/// with its build, so a CI fix is made there; it goes when the group is done or its PR is closed (`remove_worktree`).
async fn close(
    r: Running,
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    pr: Pr,
    finished: String,
) -> Result<(), AppError> {
    on_branch(&r.worktree, &r.branch).await?;
    check_commits(&r.worktree, &r.base).await?;
    if git_text(&r.worktree, &["rev-parse", "HEAD"]).await? != finished {
        return Err(AppError::Precondition(
            "There are commits since finish_group passed: the session calls finish_group again first.".into(),
        ));
    }
    let publish = publish(&r, &pool, &forges, &ledger, &pr).await?.pushed;
    let mut tx = crate::begin(&pool).await?;
    sqlx::query("UPDATE goal_groups SET state = 'closed' WHERE goal_id = ? AND n = ?")
        .bind(&r.goal)
        .bind(r.n)
        .execute(&mut *tx)
        .await?;
    let change = group_change(
        &r.goal,
        r.n,
        "group",
        json!({ "state": "running" }),
        json!({ "state": "closed", "pushed": publish }),
    );
    ledger::record(&mut tx, &Actor::Reader, change).await?;
    ledger.commit(tx).await?;
    spans::end_group(&pool, &r.goal, r.n, spans::GroupEnd::Closed).await;
    Ok(())
}

/// When no group of the goal is still to run and its PR is out of `WIP:` (its description written, or no PR), each
/// group's review session checked that group's facts, so an inbox thread tells the reader it is ready to merge. Anvil is the
/// author: a notice, not a session's question, so the goal waits on the merge, not on an answer.
pub(super) async fn ready_to_merge(
    pool: &SqlitePool,
    inbox: &crate::local::inbox::Inbox,
    goal: &str,
) -> Result<(), AppError> {
    let left: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state IN ('not_started', 'running'))",
    )
    .bind(goal)
    .fetch_one(pool)
    .await?;
    if left {
        return Ok(());
    }
    let (title, cwd): (String, String) =
        sqlx::query_as("SELECT title, cwd FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(pool)
            .await?;
    let url: Option<String> = sqlx::query_scalar(
        "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_url != '' ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_optional(pool)
    .await?;
    // A Local PR is named by its number: its url is a folder, not a page.
    let named = url.map(|url| match crate::forge::local::parse_pr_url(&url) {
        Some((_, n)) => format!("Local PR #{n}"),
        None => url,
    });
    let body = match named {
        Some(pr) => format!(
            "The last group of **{title}** closed, each group's review checked its facts and CI ran: {pr} is ready \
             to merge."
        ),
        None => format!(
            "The last group of **{title}** closed and each group's review checked its facts. The goal has no pull \
             request: its branch is ready."
        ),
    };
    let message = crate::local::inbox::Message {
        actor: Actor::System("anvil"),
        body,
        tags: vec![],
        questions: vec![],
        info: false,
    };
    inbox
        .start_thread(&cwd, &format!("Ready to merge: {title}"), message)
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
    rewind_remote(pool, forges, &r.cwd, &r.branch, &r.base).await
}

/// Origin's `branch` goes back to `to` when it holds commits `to` doesn't: a force-push with a lease on what origin
/// holds, and only on a group's own branch.
async fn rewind_remote(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    cwd: &str,
    branch: &str,
    to: &str,
) -> Result<(), AppError> {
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
    let repo = crate::local::issues::repo_of(pool, cwd).await;
    match forge_for(forges, &repo).await {
        Ok(forge) if !repo.is_empty() => forge
            .push_branch(cwd, branch, to, theirs)
            .await
            .map_err(crate::review::pr::host_error(&repo)),
        _ => crate::forge::push_lease(cwd, branch, to, theirs).await,
    }
}

/// Cancels one running group off the actor loop: stops its review/finish wait, ends its plan and group sessions
/// (never a repository's own session), then runs the existing cancel reset. A problem after the reset comes back
/// as an error; the group is reset either way.
#[allow(clippy::too_many_arguments)]
async fn cancel_group_now(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &Inbox,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    forges: &Handle<Forges>,
    ledger: &Ledger,
    data: PathBuf,
    r: Running,
    review: Option<finish::ActiveReview>,
    wait_active: bool,
) -> Result<(), AppError> {
    let sessions: Vec<String> = sqlx::query_scalar(
        "SELECT session_id FROM goal_groups WHERE goal_id = ? AND n = ? AND session_id != '' \
         UNION SELECT driver FROM goal_groups WHERE goal_id = ? AND n = ? AND driver != ''",
    )
    .bind(&r.goal)
    .bind(r.n)
    .bind(&r.goal)
    .bind(r.n)
    .fetch_all(pool)
    .await?;
    if (review.is_some() || wait_active)
        && let Err(e) = finish::finish_stop(
            pool,
            terminals,
            inbox,
            pr,
            checks,
            review,
            wait_active,
            false,
        )
        .await
    {
        eprintln!("anvil: stopping the group's finish/review failed: {e:?}");
    }
    for session in sessions {
        if let Some((purpose, state)) = terminals.purpose_session_state(&session).await?
            && matches!(purpose, Purpose::Plan | Purpose::Group)
            && state.live()
        {
            terminals.end(&session, "cancelled").await?;
        }
    }
    cancel(r, pool.clone(), forges.clone(), ledger.clone(), data).await
}

/// Cancels every running group of `goal` off the actor loop. A group's cancel problems are logged and the next
/// group still goes; ending the goal never waits on them.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) async fn cancel_goal_groups(
    pool: &SqlitePool,
    terminals: &Terminals,
    inbox: &Inbox,
    pr: &Handle<PrActor>,
    checks: &Handle<LocalChecks>,
    forges: &Handle<Forges>,
    ledger: &Ledger,
    data: PathBuf,
    goal: &str,
    wait_active: bool,
) {
    let rows: Result<Vec<(String, i64, String, String, String, String)>, sqlx::Error> =
        sqlx::query_as(
            "SELECT gg.goal_id, gg.n, gg.worktree, gg.base, gg.branch, g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE gg.goal_id = ? AND gg.state = 'running' ORDER BY gg.n",
        )
        .bind(goal)
        .fetch_all(pool)
        .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("anvil: reading goal {goal}'s running groups to cancel failed: {e:?}");
            return;
        }
    };
    let review = finish::review_for_goal(pool, terminals, goal)
        .await
        .ok()
        .flatten();
    for (goal, n, worktree, base, branch, cwd) in rows {
        let r = Running {
            goal,
            n,
            worktree,
            base,
            branch,
            cwd,
        };
        let goal_id = r.goal.clone();
        if let Err(e) = cancel_group_now(
            pool,
            terminals,
            inbox,
            pr,
            checks,
            forges,
            ledger,
            data.clone(),
            r,
            review.clone(),
            wait_active,
        )
        .await
        {
            eprintln!("anvil: cancelling goal {goal_id}'s running group {n} failed: {e:?}");
        }
    }
}

/// Closes the goal's PR at `url` where it lives; closing a closed PR is no change. Signed out of its Forgejo: refused,
/// saying to sign in.
async fn close_pr(pool: &SqlitePool, forges: &Handle<Forges>, url: &str) -> Result<(), String> {
    let (repo, number) = match crate::local::issues::stored_pr(pool, url).await {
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

/// Cancel off the loop: the work is saved as a patch, the worktree and branch go, and the group is not started
/// again. Work that cannot be saved keeps its worktree; the group is reset either way, and what went wrong returned.
async fn cancel(
    r: Running,
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    data: PathBuf,
) -> Result<(), AppError> {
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
    if !shared
        && !r.branch.is_empty()
        && !crate::local::issues::repo_of(&pool, &r.cwd)
            .await
            .is_empty()
    {
        match git_text(&r.cwd, &["ls-remote", "--heads", "origin", &r.branch]).await {
            Ok(found) if found.is_empty() => {}
            Ok(_) => {
                if let Err(e) = crate::local::git(
                    &r.cwd,
                    &["push", "--quiet", "origin", "--delete", &r.branch],
                )
                .await
                {
                    problems.push(format!(
                        "deleting branch {} on origin failed: {e:?}",
                        r.branch
                    ));
                }
            }
            Err(e) => problems.push(format!("reading origin's branches failed: {e:?}")),
        }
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
        && let Err(e) = close_pr(&pool, &forges, &url).await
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
    let mut tx = crate::begin(&pool).await?;
    sqlx::query(
        "UPDATE goal_groups SET state = 'not_started', patch_path = ?, worktree = ?, notes = '', \
         pr_number = CASE WHEN ? THEN pr_number END, pr_url = CASE WHEN ? THEN pr_url ELSE '' END, \
         finished_head = '', finishing = '', base_fails = '[]', skips = '[]' WHERE goal_id = ? AND n = ?",
    )
    .bind(&patch)
    .bind(&kept)
    .bind(shared)
    .bind(shared)
    .bind(&r.goal)
    .bind(r.n)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE goal_steps SET done_ms = NULL, output = '', ticked_reason = '', ticked_by = '', \
         ticked_command = '' WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL",
    )
    .bind(&r.goal)
    .bind(r.n)
    .execute(&mut *tx)
    .await?;
    let change = group_change(
        &r.goal,
        r.n,
        "group",
        json!({ "state": "running" }),
        json!({ "state": "not_started", "cancelled": true, "patch": patch, "kept": kept }),
    );
    ledger::record(&mut tx, &Actor::Reader, change).await?;
    ledger.commit(tx).await?;
    spans::end_group(&pool, &r.goal, r.n, spans::GroupEnd::Cancelled).await;
    if !problems.is_empty() {
        return Err(AppError::Precondition(format!(
            "The group is cancelled, but {}.",
            problems.join("; ")
        )));
    }
    Ok(())
}

impl HandleCall<goal::AdoptGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::AdoptGroup,
        _: &Ctx<Self>,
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
        // Reading the PR on Forgejo is slow: off the loop.
        let (pool, forges, ledger) = (self.pool.clone(), self.forges.clone(), self.ledger.clone());
        Reply::then(async move {
            let adopted = adopt_group(pool, forges, ledger, cwd, m).await;
            move |_: &mut GoalsServer| adopted
        })
    }
}

/// group_adopt: a group of a ready goal, not started, done outside the recorded flow by its PR, which must be merged
/// and in the goal's repository. The PR is linked to the goal's issue as Close's would be.
async fn adopt_group(
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    cwd: String,
    m: goal::AdoptGroup,
) -> Result<(), AppError> {
    let url = m.pr_url.trim().trim_end_matches('/');
    let (home, number) = match crate::local::issues::stored_pr(&pool, url).await {
        Ok(StoredPr::Found(home, n)) => (home, n),
        Ok(StoredPr::SignedOut) => return Err(crate::local::issues::sign_in_for(url)),
        Err(_) => {
            return Err(AppError::Invalid(format!(
                "{:?} is not a pull request's page.",
                m.pr_url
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
            "{:?} is not a pull request of {ours}.",
            m.pr_url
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
    let number = number as i64;
    let actor = Actor::Session(m.session.clone());
    let mut tx = crate::begin(&pool).await?;
    let was: Option<String> =
        sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = ?")
            .bind(&m.goal_id)
            .bind(m.n)
            .fetch_optional(&mut *tx)
            .await?;
    // Not started, or this session's own running group whose work merged outside its Close (no finish running).
    let done = sqlx::query(
        "UPDATE goal_groups SET state = 'done', done_by = 'merge' \
         WHERE goal_id = ? AND n = ? \
         AND (state = 'not_started' OR (state = 'running' AND session_id = ? AND finishing = '')) \
         AND EXISTS (SELECT 1 FROM goals WHERE id = ? AND progress = 'ready')",
    )
    .bind(&m.goal_id)
    .bind(m.n)
    .bind(&m.session)
    .bind(&m.goal_id)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::Precondition(format!(
            "Group {} of this goal can't be adopted: the goal must be ready (its plan approved and closed) and the \
             group not started, or running in this session with no finish_group in flight.",
            m.n
        )));
    }
    let change = group_change(
        &m.goal_id,
        m.n,
        "group",
        json!({ "state": was }),
        json!({ "state": "done", "by": "adopted", "pr": number }),
    );
    ledger::record(&mut tx, &actor, change).await?;
    crate::itsaplan::mirror::enqueue(&mut tx, &m.goal_id, "subtask_done", json!({ "n": m.n }))
        .await?;
    close_group_issues(&mut tx, &actor, &m.goal_id, m.n, &m.pr_url).await?;
    ledger.commit(tx).await?;
    // Linked as Close links its PR; then the goal may be done, closing its issue with the PR as evidence.
    store_pr(
        &pool,
        &ledger,
        &actor,
        &m.goal_id,
        m.n,
        (&repo, number, &m.pr_url),
    )
    .await?;
    let mut tx = crate::begin(&pool).await?;
    goal_done(&mut tx, &actor, &m.goal_id).await?;
    ledger.commit(tx).await
}

impl HandleCall<goal::StartGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartGroup,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartGroup> {
        if let Some(session) = &m.driver {
            let driving: Result<Option<(String, i64)>, sqlx::Error> = sqlx::query_as(
                // A session waiting for its group's plan is that group's `driver`, not yet its `session_id`.
                "SELECT g.slug, gg.n FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                 WHERE (gg.session_id = ?1 OR gg.driver = ?1) AND gg.state = 'running' LIMIT 1",
            )
            .bind(session)
            .fetch_optional(self.pool())
            .await;
            match driving {
                Ok(None) => {}
                Ok(Some((slug, n))) => {
                    return Reply::now(Err(AppError::Precondition(format!(
                        "This session is working on group {n} of {slug} already: close it (group_close) or the \
                         reader Cancels it first."
                    ))));
                }
                Err(e) => return Reply::now(Err(e.into())),
            }
        }
        let job = match self.prepare_start(&m).await {
            Ok(j) => j,
            Err(e) => return Reply::now(Err(e)),
        };
        // The goal's description, written once when its PR opens.
        let described = if m.n == 1 {
            match self.pr_text(&m.goal_id).await {
                Ok(pr) => pr.body,
                Err(e) => return Reply::now(Err(e)),
            }
        } else {
            String::new()
        };
        // Marked busy in the loop, so a second Start (or a Close) is refused while the worktree is made.
        self.busy.insert(m.goal_id.clone());
        let n = m.n;
        let (pool, ledger, terminals, goal) = (
            self.pool.clone(),
            self.ledger.clone(),
            self.terminals.clone(),
            m.goal_id,
        );
        let forges = self.forges.clone();
        let first = (n == 1).then(|| (job.title.clone(), described));
        Reply::then(async move {
            let started = job.run(pool.clone(), ledger.clone(), terminals).await;
            if started.is_ok() {
                spans::begin_group(&pool, &goal, n).await;
            }
            // The goal's one PR, as `WIP:` until its last group: a failure only waits for Close to open it.
            if started.is_ok()
                && let Some((title, body)) = first
                && let Err(e) = open_goal_pr(&pool, &forges, &ledger, &goal, &title, &body).await
            {
                eprintln!(
                    "anvil: opening goal {goal}'s PR at its start failed, Close opens it: {e:?}"
                );
            }
            move |s: &mut GoalsServer| {
                s.busy.remove(&goal);
                started
            }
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

/// The goal's PR brought to `pr`'s title. Its description is written only while it has none of its own (empty, an
/// older PR's placeholder or goal body), so the description Group 2's describe session writes is never overwritten.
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
    if title != pr.title {
        edit.title = Some(pr.title.clone());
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

/// When group 1 starts on a repository on Forgejo: the goal's PR, unless the group has one.
async fn open_goal_pr(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    ledger: &Ledger,
    goal: &str,
    title: &str,
    body: &str,
) -> Result<(), AppError> {
    let (cwd, opened): (String, Option<i64>) = sqlx::query_as(
        "SELECT g.cwd, gg.pr_number FROM goals g JOIN goal_groups gg ON gg.goal_id = g.id WHERE g.id = ? AND gg.n = 1",
    )
    .bind(goal)
    .fetch_one(pool)
    .await?;
    if opened.is_some() || crate::local::issues::repo_of(pool, &cwd).await.is_empty() {
        return Ok(());
    }
    open_pr_at_start(pool, forges, ledger, goal, title, body).await
}

/// Open PR at start (One-shot): the new branch, with an empty start commit as the reader when it has none (Forgejo
/// opens no PR without one), pushed and opened as a PR with the issue's title.
async fn open_pr_at_start(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    ledger: &Ledger,
    goal: &str,
    title: &str,
    body: &str,
) -> Result<(), AppError> {
    let (worktree, base, branch, cwd): (String, String, String, String) = sqlx::query_as(
        "SELECT gg.worktree, gg.base, gg.branch, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.goal_id = ? AND gg.n = 1",
    )
    .bind(goal)
    .fetch_one(pool)
    .await?;
    let repo = crate::local::issues::repo_of(pool, &cwd).await;
    if git_text(&worktree, &["rev-list", &format!("{base}..HEAD")])
        .await?
        .is_empty()
    {
        let message = format!("Start: {title}");
        crate::local::git(
            &worktree,
            &["commit", "--quiet", "--allow-empty", "-m", &message],
        )
        .await?;
    }
    crate::local::git(&worktree, &["push", "--quiet", "-u", "origin", &branch]).await?;
    let forge = forge_for(forges, &repo).await?;
    let into = base.strip_prefix("origin/").unwrap_or(&base);
    let (number, url) =
        // A draft until Close: Forgejo's `WIP:` prefix keeps the empty start commit from looking ready to merge.
        forge.create_pull(&repo, &branch, into, &format!("WIP: {title}"), body)
            .await
            .map_err(|e| AppError::Precondition(format!("Forgejo refused the PR: {e}")))?;
    store_pr(pool, ledger, &Actor::Reader, goal, 1, (&repo, number, &url)).await
}

impl HandleCall<goal::OneShot> for GoalsServer {
    async fn handle_call(&mut self, m: goal::OneShot, _: &Ctx<Self>) -> Reply<Self, goal::OneShot> {
        let (id, started) = match self.one_shot_goal(&m.issue_id, &m.kind, m.open_pr).await {
            Ok(made) => made,
            Err(e) => return Reply::now(Err(e)),
        };
        let start = goal::StartGroup {
            goal_id: id.clone(),
            n: 1,
            kind: m.kind,
            driver: None,
        };
        let prepared =
            async { Ok((self.prepare_start(&start).await?, self.goal(&id).await?)) }.await;
        let (pool, ledger) = (self.pool.clone(), self.ledger.clone());
        let (job, goal) = match prepared {
            Ok(p) => p,
            Err(e) => {
                let why = format!("{e:?}");
                if let Err(u) = setup_failed(
                    &pool,
                    &ledger,
                    &id,
                    &Owner::Issue(m.issue_id.clone()),
                    started,
                    &why,
                )
                .await
                {
                    eprintln!("anvil: marking a one-shot that never started failed: {u:?}");
                }
                return Reply::now(Err(e));
            }
        };
        let described = match m.open_pr {
            true => match self.pr_text(&id).await {
                Ok(pr) => pr.body,
                Err(e) => return Reply::now(Err(e)),
            },
            false => String::new(),
        };
        self.busy.insert(id.clone());
        let (terminals, forges) = (self.terminals.clone(), self.forges.clone());
        let (cwd, worktree) = (job.cwd.clone(), job.path());
        let open_pr = m.open_pr;
        Reply::then(async move {
            let branch = format!("{}{}-1", job.prefix, job.slug);
            let started_run = job
                .run(pool.clone(), ledger.clone(), terminals.clone())
                .await;
            if started_run.is_ok() {
                spans::begin_group(&pool, &id, 1).await;
            }
            let run = match started_run {
                Ok(session) if open_pr => {
                    match open_pr_at_start(&pool, &forges, &ledger, &id, &goal.title, &described)
                        .await
                    {
                        Ok(()) => Ok(session),
                        Err(e) => {
                            if let Err(u) = terminals.end(&session, "cancelled").await {
                                eprintln!("anvil: ending a one-shot whose PR failed: {u:?}");
                            }
                            Err(e)
                        }
                    }
                }
                run => run,
            };
            if let Err(e) = &run {
                // A worktree made before the failure (the session refused, say) would refuse the retry's branch.
                if worktree.is_dir() {
                    undo_start(&cwd, &worktree, &branch, open_pr).await;
                }
                let why = format!("{e:?}");
                if let Err(u) = setup_failed(
                    &pool,
                    &ledger,
                    &id,
                    &Owner::Issue(m.issue_id.clone()),
                    started,
                    &why,
                )
                .await
                {
                    eprintln!("anvil: marking a one-shot that never started failed: {u:?}");
                }
            }
            move |s: &mut GoalsServer| {
                s.busy.remove(&id);
                run.map(|session| (goal, session))
            }
        })
    }
}

impl GoalsServer {
    /// What a running group session owes: its next live open step (`complete_step <id>`), `finish_group` when every
    /// step is done, and nothing while the next step waits on the reader (`asked_ms` set by `complete_step` with
    /// `ask`), while a `finish_group` is in flight (`finishing` set), or when the group isn't running.
    pub(super) async fn group_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT goal_id, n FROM goal_groups WHERE session_id = ? AND state = 'running' \
             AND finishing = ''",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some((goal, n)) = row else {
            return Ok(None);
        };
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
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::CompleteStep> {
        let r = match self.running(&m.session).await {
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
                    "The group's plan is not approved in Anvil yet: its plan session proposes it with \
                     propose_steps; wait for the reader."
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
                    // The contact's own ask is the reader's.
                    Ok(Some(contact)) if !m.ask.trim().is_empty() && contact != m.session => {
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
        if let Err(e) = self.refuse_ending(&r.goal) {
            return Reply::now(Err(e));
        }
        if !self.busy.insert(r.goal.clone()) {
            return Reply::now(Err(AppError::Precondition(
                "A verify is running already: wait for its result.".into(),
            )));
        }
        let (pool, ledger, id) = (
            self.pool.clone(),
            self.ledger.clone(),
            m.id.trim().to_owned(),
        );
        let actor = Actor::Session(m.session.clone());
        // The page says "Checking…" on this step meanwhile, and the reader can't tick it.
        let marked = async {
            let mut tx = crate::begin(&pool).await?;
            verifying(&mut tx, &r.goal, r.n, &id).await?;
            let change = group_change(
                &r.goal,
                r.n,
                "verifying",
                Value::Null,
                json!({ "step": id }),
            );
            ledger::record(&mut tx, &actor, change).await?;
            ledger.commit(tx).await
        };
        if let Err(e) = marked.await {
            self.busy.remove(&r.goal);
            return Reply::now(Err(e));
        }
        Reply::then(async move {
            let ran_at = spans::now_ms();
            let (ran, output) = run_verify(&r.worktree, &verify, VERIFY_LIMIT).await;
            let passed = ran.passed();
            let span = spans::Span::Verify { passed };
            spans::ran(&pool, span, &r.goal, r.n, &id, ran_at).await;
            let written = async {
                let mut tx = crate::begin(&pool).await?;
                sqlx::query(
                    "UPDATE goal_steps SET output = ?, done_ms = ? WHERE goal_id = ? AND id = ? AND done_ms IS NULL AND replaced_ms IS NULL",
                )
                .bind(&output)
                .bind(passed.then(now_ms))
                .bind(&r.goal)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
                if passed {
                    crate::itsaplan::mirror::enqueue(&mut tx, &r.goal, "tick", json!({ "step": id }))
                        .await?;
                }
                let change = group_change(
                    &r.goal,
                    r.n,
                    "step",
                    Value::Null,
                    json!({ "step": id, "done": passed, "verified": true }),
                );
                ledger::record(&mut tx, &actor, change).await?;
                // The result and the end of "Checking…" are one change.
                verifying(&mut tx, &r.goal, r.n, "").await?;
                ledger.commit(tx).await
            }
            .await;
            move |s: &mut GoalsServer| {
                s.busy.remove(&r.goal);
                s.container_ran(&r.cwd, ran, &output);
                written.map(|_| (passed, output))
            }
        })
    }
}

impl GoalsServer {
    /// After a verify or run_tests: the first run that finds the repository's container down tells the reader, once
    /// until a run reaches it again.
    fn container_ran(&mut self, cwd: &str, ran: Ran, output: &str) {
        if ran != Ran::NoContainer {
            self.no_container.remove(cwd);
            return;
        }
        if !self.no_container.insert(cwd.to_owned()) {
            return;
        }
        let message = crate::local::inbox::Message {
            actor: Actor::System("anvil"),
            body: format!(
                "A verify or run_tests in this repository could not start its container, so nothing ran (tests \
                 never run on this Mac). Start Docker (`colima start`); they fail until then.\n\n```\n{}\n```",
                output.trim()
            ),
            tags: vec![],
            questions: vec![],
            info: false,
        };
        let (inbox, cwd) = (self.inbox.clone(), cwd.to_owned());
        tokio::spawn(async move {
            let subject = "Tests can't run: Docker is not running";
            if let Err(e) = inbox.start_thread(&cwd, subject, message).await {
                eprintln!("anvil: posting \"{subject}\" to the inbox failed: {e:?}");
            }
        });
    }
}

impl HandleCall<goal::RunTests> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RunTests,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RunTests> {
        let r = match self.running(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        if m.command.trim().is_empty() {
            return Reply::now(Err(AppError::Invalid("Give the command to run.".into())));
        }
        // Never on the Mac: a repository without the container runs no tests through Anvil.
        if !Path::new(&r.worktree).join(CONTAINER).is_file() {
            return Reply::now(Err(AppError::Precondition(format!(
                "This repository has no {CONTAINER}: run_tests runs only in its container."
            ))));
        }
        if let Err(e) = self.refuse_ending(&r.goal) {
            return Reply::now(Err(e));
        }
        if !self.busy.insert(r.goal.clone()) {
            return Reply::now(Err(AppError::Precondition(
                "This goal's group is busy (a verify, a finish_group or run_tests): wait for it."
                    .into(),
            )));
        }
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
        let (pool, ledger) = (self.pool.clone(), self.ledger.clone());
        Reply::then(async move {
            // Dropping the run on Stop kills everything it started.
            let ran = tokio::select! {
                ran = run_verify(&r.worktree, &m.command, VERIFY_LIMIT) => Ok(ran),
                _ = stop.wait_for(|s| *s) => Err(AppError::Precondition(
                    "Stopped by the reader: run_tests ended.".into(),
                )),
            };
            let cleared = finish::write_finishing(
                &pool,
                &ledger,
                &actor,
                &r.goal,
                r.n,
                finish::Finishing::Nothing,
            )
            .await;
            move |s: &mut GoalsServer| {
                s.busy.remove(&r.goal);
                s.stops.remove(&r.goal);
                if let Ok((ran, output)) = &ran {
                    s.container_ran(&r.cwd, *ran, output);
                }
                cleared?;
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
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::CheckMerged> {
        let check = check_goal_merged(
            self.pool.clone(),
            self.forges.clone(),
            self.ledger.clone(),
            m.id,
            self.data_dir(),
        );
        // The page shows the groups as they are: a PR it couldn't read is checked on the next GetGoal.
        Reply::off(async move { check.await.map(drop) })
    }
}

impl HandleCall<goal::CloseGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CloseGroup,
        ctx: &Ctx<Self>,
    ) -> Reply<Self, goal::CloseGroup> {
        let me = ctx.handle();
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
                    "finish_group has not passed: the session runs it after its last step (CI and a review), then Close."
                        .into(),
                )));
            }
            Ok(h) => h,
        };
        let pr = match self.pr_text(&r.goal).await {
            Ok(pr) => pr,
            Err(e) => return Reply::now(Err(e)),
        };
        if let Err(e) = self.refuse_ending(&r.goal) {
            return Reply::now(Err(e));
        }
        if !self.busy.insert(r.goal.clone()) {
            return Reply::now(Err(AppError::Precondition(
                "This goal's group is busy (a verify or a start): try again in a moment.".into(),
            )));
        }
        let (pool, ledger, goal) = (self.pool.clone(), self.ledger.clone(), r.goal.clone());
        let (inbox, forges) = (self.inbox.clone(), self.forges.clone());
        Reply::then(async move {
            let closed = match close(r, pool.clone(), forges, ledger, pr, finished).await {
                Ok(()) => super::describe::after_close(&pool, &inbox, &goal, me).await,
                Err(e) => Err(e),
            };
            move |s: &mut GoalsServer| {
                s.busy.remove(&goal);
                closed
            }
        })
    }
}

impl HandleCall<goal::CancelGroup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CancelGroup,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::CancelGroup> {
        let r = match self.running(&m.session).await {
            Ok(r) => r,
            // A session waiting for the plan of a group it drives cancels that group, and its plan session ends.
            Err(e) => match self.planned_by(&m.session).await {
                Ok(Some((_, r))) => r,
                Ok(None) => return Reply::now(Err(e)),
                Err(e) => return Reply::now(Err(e)),
            },
        };
        Reply::off(self.cancel_group_off_loop(r).await)
    }
}

/// Marks `step` as the group's step whose verify runs now ('' when none), in the caller's transaction (it records the
/// change).
async fn verifying(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    goal: &str,
    n: i64,
    step: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE goal_groups SET verifying = ? WHERE goal_id = ? AND n = ?")
        .bind(step)
        .bind(goal)
        .bind(n)
        .execute(&mut **tx)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        CONTAINER, GoalIssue, Ran, issue_ref, locked, pr_text, prune_volumes, run_verify,
        verify_command, what_is_built,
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
            itsaplan_key: if key.is_empty() {
                String::new()
            } else {
                "ANV-99".into()
            },
            ..Default::default()
        };
        let one = pr_text(&got, "Cache the diffs.", &forge(Some("#7"), ""));
        assert_eq!(
            one.body,
            "**Speed up reviews**\n\nCache the diffs.\n\nPart of #7\n"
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
        let pr = pr_text(&single, "", &forge(Some("#7"), ""));
        assert_eq!(pr.body, "**Speed up reviews**\n\nCloses #7\n");
        assert_eq!(pr.title, "WIP: Speed up reviews");
        assert_eq!(
            pr_text(&single, "", &forge(None, "")).body,
            "**Speed up reviews**\n"
        );
        // A keyed issue: the Anvil key, after the forge line; never its itsaplan key, in the body or the title.
        let keyed = pr_text(&single, "", &forge(Some("#7"), "ANVIL-12"));
        assert_eq!(
            keyed.body,
            "**Speed up reviews**\n\nCloses #7\n\nAnvil issue ANVIL-12\n"
        );
        assert!(
            !keyed.body.contains("ANV-99") && !keyed.title.contains("ANVIL"),
            "{}",
            keyed.body
        );
    }

    #[test]
    fn what_is_built_takes_the_approachs_first_sentence_else_the_issues_first_line() {
        let plan =
            "# Plan: Speed up\n\nCache the diffs\nby head. Then the rest.\n\n## Group 1: Cache\n";
        assert_eq!(what_is_built(plan, "Ignored"), "Cache the diffs by head.");
        let bare = "# Plan: Speed up\n\n## Group 1: Cache\n";
        assert_eq!(
            what_is_built(bare, "\n\nReviews are slow.\nMore.\n"),
            "Reviews are slow."
        );
        assert_eq!(what_is_built("", ""), "");
    }

    #[test]
    fn verify_runs_without_the_sessions_environment() {
        let cmd = verify_command("/", "true", false);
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
    async fn a_worktree_with_the_container_wrapper_runs_its_verify_through_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        let verify = "echo \"it's $((1 + 1))\" && touch ran";
        // Without the wrapper: run here, as before; an exit 3 is just a failure.
        let (ran, out) = run_verify(cwd, verify, std::time::Duration::from_secs(60)).await;
        assert!(ran.passed() && out.contains("it's 2"), "{out}");
        let (ran, _) = run_verify(cwd, "exit 3", std::time::Duration::from_secs(60)).await;
        assert_eq!(ran, Ran::Failed);
        assert!(!dir.path().join("wrapped").exists());
        // With it: the wrapper gets `bash -c <verify>`, the verify untouched, and its output comes back.
        std::fs::remove_file(dir.path().join("ran")).unwrap();
        let wrapper = dir.path().join("scripts/in-container.sh");
        std::fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        std::fs::write(
            &wrapper,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > wrapped\nexec \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (ran, out) = run_verify(cwd, verify, std::time::Duration::from_secs(60)).await;
        assert!(ran.passed() && out.contains("it's 2"), "{out}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("wrapped")).unwrap(),
            format!("bash\n-c\n{verify}\n")
        );
        assert!(dir.path().join("ran").exists());
        // The wrapper's own exit 3 (act exits 1 for any failed job): its container didn't start, nothing ran.
        std::fs::write(
            &wrapper,
            "#!/bin/sh\necho 'Docker is not running' >&2\nexit 3\n",
        )
        .unwrap();
        let (ran, out) = run_verify(cwd, "touch host", std::time::Duration::from_secs(60)).await;
        assert!(
            ran == Ran::NoContainer && out.contains("Docker is not running"),
            "{out}"
        );
        assert!(!dir.path().join("host").exists());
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
        assert_eq!(locked(Some(Progress::Ready), &g, 1), "");
        assert!(locked(Some(Progress::Ready), &g, 2).contains("when group 1 closes"));
        assert!(locked(Some(Progress::FactsAccepted), &g, 1).contains("facts accepted"));
        let g = groups(&["running", "not_started"]);
        assert!(locked(Some(Progress::Ready), &g, 2).starts_with("Group 1 is running"));
        // A closed group's PR needn't merge first.
        let g = groups(&["closed", "not_started"]);
        assert_eq!(locked(Some(Progress::Ready), &g, 2), "");
        let g = groups(&["done", "not_started", "not_started"]);
        assert_eq!(locked(Some(Progress::Ready), &g, 2), "");
        assert!(locked(Some(Progress::Ready), &g, 3).contains("when group 2 closes"));
    }
}
