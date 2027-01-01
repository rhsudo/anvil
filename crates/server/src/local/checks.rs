//! `LocalChecks`: the one owner of local checks (issue d91b8a40). A Local PR's head runs the repository's own
//! workflow files (`.forgejo/workflows`, else `.github/workflows`), else the commands saved for the repository, through
//! act, in containers only, in a clone of the main checkout; each run and its jobs, with their steps' logs, are kept per
//! commit. The Local forge reads them as Forgejo's Actions, and Local PRs' merge gate reads `AtHead`.
//!
//! No handler waits on a child process: act, Docker, git and the clean-ups run in spawned tasks that report back by
//! message. One run goes at a time, first in first out.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anvil_core::local::checks::{
    COMMANDS_JOB, CheckCommand, CheckState, ChecksSource, HeadChecks, JobSummary, RunState,
    act_args, act_container, checks_image, commands_refusal, commands_workflow, head_checks,
    parse_act_line,
};
use anvil_core::pr::actions::wip_title;
use anvil_core::workbench::ms_iso;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

use crate::actors::AppError;
use crate::local::inbox::{Inbox, Settles};
use crate::otp::{Ctx, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY, Reply};
use crate::{casts, requests};

/// The inbox thread posted when checks can't reach Docker or act.
pub const DOCKER_DOWN: &str = "Local checks can't run: Docker is not running";
const NO_STAGES: &str = "Could not find any stages to run";
/// How long a stopped act gets to stop its containers before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(90);
/// How long a run of saved commands may take, and how long the build of their container may.
const COMMANDS_LIMIT: Duration = Duration::from_secs(60 * 60);
/// How often watched heads are read for a new commit.
const POLL_EVERY: Duration = Duration::from_secs(10);

/// Runs the checks of a Local PR's head at `sha` (in `repo`, its main checkout): the run's id, or none when there is
/// nothing to run (`ChecksSource`). Saved commands are the ones saved now: a later edit counts from the next run. A
/// newer run for the PR stops its older one. Refused, with nothing recorded, when act or Docker is missing.
///
/// With `folder` set (a worktree's top level, `number` 0), the run is the folder's working tree as `git status` shows
/// it: `sha` and `tree` are left empty and filled from a snapshot of it, taken off the loop.
pub struct Run {
    pub repo: String,
    pub number: u64,
    pub head: String,
    pub base: String,
    pub title: String,
    pub sha: String,
    /// The worktree's top level for a folder's run; empty for a Local PR's.
    pub folder: String,
    /// The snapshot's tree for a folder's run.
    pub tree: String,
}
/// Stops the PR's (or, with `folder` set, the folder's) queued and running runs.
pub struct Stop {
    pub repo: String,
    pub number: u64,
    pub folder: String,
}
/// A folder's working tree: its newest run, if it has had one, and what a run would run. Never starts one.
pub struct Latest {
    pub repo: String,
    pub folder: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderChecks {
    pub run: Option<LatestRun>,
    pub setup: Setup,
}
/// What a repository's checks are at a commit or in a folder, and its saved commands, used there or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    pub source: ChecksSource,
    pub commands: Vec<CheckCommand>,
}
/// What the checks at `sha` are.
pub struct SetupAt {
    pub repo: String,
    pub sha: String,
}
/// Replaces the repository's saved commands with `commands`, in this order. Refused when they are no longer `was`, the
/// list that was edited.
pub struct SaveCommands {
    pub repo: String,
    pub was: Vec<CheckCommand>,
    pub commands: Vec<CheckCommand>,
}
/// A folder's newest run: its commit, and whether the files have changed since (stale).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestRun {
    pub sha: String,
    pub stale: bool,
}
/// What the checks at `sha` mean for a merge.
pub struct AtHead {
    pub repo: String,
    pub sha: String,
}
/// The runs at `sha`, newest first, as Forgejo's Actions runs.
pub struct Runs {
    pub repo: String,
    pub sha: String,
}
/// The jobs of these runs, as Forgejo's Actions jobs with their steps.
pub struct Jobs {
    pub repo: String,
    pub run_ids: Vec<i64>,
}
/// One job, as Forgejo's.
pub struct Job {
    pub repo: String,
    pub id: i64,
}
/// A job's log: one step's (by its number), or every step's.
pub struct Log {
    pub repo: String,
    pub job: i64,
    pub step: Option<u32>,
}

/// Runs an open Local PR's head whenever it has a commit with no run, or one Anvil interrupted: never one the reader
/// stopped. Sent by Local PRs when a PR opens, reopens, or Anvil starts.
pub struct Watch {
    pub repo: String,
    pub number: u64,
    pub head: String,
    pub base: String,
    pub title: String,
}
/// Stops watching the PR (closed or merged) and stops its runs.
pub struct Unwatch {
    pub repo: String,
    pub number: u64,
}

/// `Run`'s second half, on the loop, with what the checks found off it. Sent by `Run` only.
pub struct Enqueue {
    run: Run,
    ready: Result<Option<Ready>, String>,
}
/// `AtHead`'s second half, on the loop. Sent by `AtHead` only.
pub struct HeadAt {
    repo: String,
    sha: String,
    has_checks: bool,
}

pub mod msg {
    use super::*;
    requests!(LocalChecks, Call {
        Run => Result<Option<i64>, AppError>, timeout = INFINITY;
        Enqueue => Result<Option<i64>, AppError>;
        Stop => Result<(), AppError>;
        Latest => Result<FolderChecks, AppError>, timeout = INFINITY;
        SetupAt => Result<Setup, AppError>, timeout = INFINITY;
        SaveCommands => Result<(), AppError>;
        AtHead => Result<HeadChecks, AppError>, timeout = INFINITY;
        HeadAt => Result<HeadChecks, AppError>;
        Runs => Result<Vec<Value>, AppError>;
        Jobs => Result<Vec<Value>, AppError>;
        Job => Result<Value, AppError>;
        Log => Result<Vec<u8>, AppError>;
    });
    casts!(LocalChecks, Cast { Watch, Unwatch });
}

/// What a run's task, and the poll of watched heads, tell the actor.
pub enum Info {
    /// Time to read the watched heads.
    Tick,
    /// Each watched PR's head commit, as read off the loop.
    Heads(Vec<((String, u64), String)>),
    /// The runs a poll asked for have been asked.
    Polled,
    Line {
        run: i64,
        line: String,
    },
    Exited {
        run: i64,
        no_stages: bool,
        /// Why act could not run, or what it said when it failed before any job.
        failed: Option<String>,
    },
}

/// A run's start needs: what it runs, and where Docker is.
struct Ready {
    setup: Setup,
    docker_host: String,
}

struct Pending {
    id: i64,
    run: Run,
    ready: Ready,
}

struct Current {
    id: i64,
    repo: String,
    number: u64,
    folder: String,
    stopped: bool,
    /// Sent: stop. Dropped (Anvil stopping): kill.
    stop: Option<oneshot::Sender<()>>,
    jobs: Vec<LiveJob>,
}

#[derive(Clone, Debug)]
struct LiveJob {
    id: i64,
    run_id: i64,
    name: String,
    state: CheckState,
    unsupported: Option<String>,
    steps: Vec<Step>,
    started_ms: i64,
    ended_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Step {
    name: String,
    state: CheckState,
    started_ms: i64,
    ended_ms: i64,
    log: String,
}

pub struct LocalChecks {
    pool: SqlitePool,
    inbox: Inbox,
    /// Anvil's data folder: the runs' clones, act's home and cache.
    dir: PathBuf,
    queue: VecDeque<Pending>,
    current: Option<Current>,
    /// Repositories told Docker is down, until a run reaches it again.
    no_docker: HashSet<String>,
    /// Open Local PRs, by repository and number: their head, base and title.
    watched: BTreeMap<(String, u64), (String, String, String)>,
    /// A poll of the watched heads is under way: one at a time.
    polling: bool,
}

impl GenServer for LocalChecks {
    type Args = (SqlitePool, Inbox, PathBuf);
    type Call = msg::Call;
    type Cast = msg::Cast;
    type Info = Info;

    async fn init((pool, inbox, dir): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        // Runs a stopped Anvil left queued or running are interrupted: their clones and their jobs' containers go.
        let gone: Vec<(i64, String)> = sqlx::query_as(
            "UPDATE local_check_runs SET state = ?, ended_ms = ? WHERE state IN (?, ?) RETURNING id, clone_dir",
        )
        .bind(RunState::Interrupted.as_str())
        .bind(now_ms())
        .bind(RunState::Queued.as_str())
        .bind(RunState::Running.as_str())
        .fetch_all(&pool)
        .await
        .map_err(|e| e.to_string())?;
        let mut jobs = vec![];
        for (id, _) in &gone {
            let names: Vec<String> =
                sqlx::query_scalar("SELECT name FROM local_check_jobs WHERE run_id = ?")
                    .bind(id)
                    .fetch_all(&pool)
                    .await
                    .map_err(|e| e.to_string())?;
            jobs.extend(names);
        }
        let clones = gone.into_iter().map(|(_, c)| c).collect();
        tokio::spawn(clean_up(clones, jobs));
        // Temporary indexes a stopped Anvil left behind.
        let _ = std::fs::remove_dir_all(snapshots(&dir));
        me.send_after(POLL_EVERY, Info::Tick);
        Ok(Self {
            pool,
            inbox,
            dir,
            queue: VecDeque::new(),
            current: None,
            no_docker: HashSet::new(),
            watched: BTreeMap::new(),
            polling: false,
        })
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        let done = match msg {
            Info::Tick => {
                me.send_after(POLL_EVERY, Info::Tick);
                self.poll(me);
                Ok(())
            }
            Info::Heads(heads) => {
                let read = self.heads(heads, me).await;
                // A failed read ends the poll here: the next tick polls again.
                if read.is_err() {
                    self.polling = false;
                }
                read
            }
            Info::Polled => {
                self.polling = false;
                Ok(())
            }
            Info::Line { run, line } => self.line(run, &line).await,
            Info::Exited {
                run,
                no_stages,
                failed,
            } => self.exited(run, no_stages, failed, me).await,
        };
        if let Err(e) = done {
            eprintln!("anvil: local checks: {e:?}");
        }
        Flow::Continue
    }
}

/// The calls' failure when the actor is down.
pub fn down(e: crate::otp::CallError) -> AppError {
    AppError::Precondition(format!("Anvil's local checks are unavailable: {e}"))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn iso(ms: i64) -> String {
    if ms == 0 { String::new() } else { ms_iso(ms) }
}

/// The folder of workflow files at `sha`: `.forgejo/workflows` wins over `.github/workflows`.
pub(crate) async fn workflows_at(repo: &str, sha: &str) -> Option<&'static str> {
    // With the trailing slash, ls-tree lists a folder's files rather than the folder.
    let args = [
        "ls-tree",
        "--name-only",
        sha,
        "--",
        ".forgejo/workflows/",
        ".github/workflows/",
    ];
    workflows_in(&crate::local::git_text(repo, &args).await.ok()?)
}

/// The workflows' folder in `ls-tree --name-only <tree> -- .forgejo/workflows/ .github/workflows/`'s output.
fn workflows_in(out: &str) -> Option<&'static str> {
    const DIRS: [&str; 2] = [".forgejo/workflows", ".github/workflows"];
    DIRS.into_iter().find(|d| {
        out.lines().any(|l| {
            l.strip_prefix(*d)
                .and_then(|f| f.strip_prefix('/'))
                .is_some_and(|f| !f.contains('/') && (f.ends_with(".yml") || f.ends_with(".yaml")))
        })
    })
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|d| {
            std::fs::metadata(d.join(name)).is_ok_and(|m| {
                m.is_file()
                    && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0
            })
        })
    })
}

/// Runs `docker` in `cwd`: whether it succeeded, and what it said.
async fn docker(cwd: &str, args: &[&str]) -> (bool, String) {
    let mut cmd = Command::new("docker");
    cmd.current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
        Ok(Ok(o)) => {
            let mut said = String::from_utf8_lossy(&o.stdout).into_owned();
            said.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), said)
        }
        Ok(Err(e)) => (false, format!("Could not run docker: {e}")),
        Err(_) => (false, "docker took too long to answer.".into()),
    }
}

/// What the checks at `sha` are, given the repository's saved commands.
async fn setup_at(repo: &str, sha: &str, commands: Vec<CheckCommand>) -> Setup {
    let source = ChecksSource::of(workflows_at(repo, sha).await, &commands);
    Setup { source, commands }
}

/// What a run needs, found off the loop: none when there is nothing to run; why not when act or Docker is missing.
async fn ready(setup: Setup, repo: &str) -> Result<Option<Ready>, String> {
    if setup.source == ChecksSource::Nothing {
        return Ok(None);
    }
    let docker_host = tools(repo).await?;
    Ok(Some(Ready { setup, docker_host }))
}

/// Where Docker is, once act and Docker are found: why not when either is missing.
async fn tools(repo: &str) -> Result<String, String> {
    if !on_path("act") {
        return Err("act is not installed: it is not on Anvil's PATH.".into());
    }
    let (up, said) = docker(repo, &["info", "--format", "{{.ServerVersion}}"]).await;
    if !up {
        return Err(said);
    }
    let (_, host) = docker(
        repo,
        &[
            "context",
            "inspect",
            "--format",
            "{{.Endpoints.docker.Host}}",
        ],
    )
    .await;
    Ok(match host.trim() {
        h if h.starts_with("unix://") || h.starts_with("tcp://") => h.to_owned(),
        _ => std::env::var("DOCKER_HOST").unwrap_or_default(),
    })
}

/// Where folder snapshots' temporary indexes go: Anvil's own data folder, never the repository's `.git`.
fn snapshots(dir: &Path) -> PathBuf {
    dir.join("local-checks").join("snapshots")
}

/// The working tree of `folder` as `git status` shows it (tracked changes and untracked files that aren't ignored)
/// written as a tree, and with `commit` (the repository's saved commands) a commit of it on HEAD when it has anything to
/// run. The folder's index, refs and files are untouched: the temporary index in `scratch` is removed on every path.
/// Only a commit (a Run) writes objects to the repository; without one (the stale check, on every read) they go to a
/// temporary object folder, removed with it.
async fn snapshot(
    folder: &str,
    scratch: &Path,
    commit: Option<&[CheckCommand]>,
) -> Result<Snapshot, AppError> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    tokio::fs::create_dir_all(scratch)
        .await
        .map_err(|e| AppError::Precondition(format!("Could not make a temporary index: {e}")))?;
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let index = scratch.join(format!("{}-{n}", std::process::id()));
    let objects = index.with_extension("objects");
    if commit.is_none() {
        tokio::fs::create_dir_all(&objects).await.map_err(|e| {
            AppError::Precondition(format!("Could not make a temporary object folder: {e}"))
        })?;
    }
    let made = snapshot_with(folder, &index, commit.ok_or(&*objects)).await;
    let _ = tokio::fs::remove_file(&index).await;
    let _ = tokio::fs::remove_file(index.with_extension("lock")).await;
    let _ = tokio::fs::remove_dir_all(&objects).await;
    made
}

/// `Err(objects)`: the tree only, its objects written there (the repository's read as alternates). `Ok(commands)`: a
/// commit too, when the tree has workflow files or there are commands.
async fn snapshot_with(
    folder: &str,
    index: &Path,
    commit: Result<&[CheckCommand], &Path>,
) -> Result<Snapshot, AppError> {
    use crate::local::{add_all, commit_of, git_text, git_with_index};
    let head = commit_of(folder, "HEAD").await;
    let (own_objects, temp_objects);
    let env: &[(&str, &str)] = match commit {
        Err(dir) => {
            own_objects = git_text(
                folder,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "objects",
                ],
            )
            .await?;
            temp_objects = dir.to_str().ok_or_else(|| {
                AppError::Precondition("The temporary object folder's path is not UTF-8.".into())
            })?;
            &[
                ("GIT_OBJECT_DIRECTORY", temp_objects),
                ("GIT_ALTERNATE_OBJECT_DIRECTORIES", own_objects.as_str()),
            ]
        }
        Ok(_) => &[],
    };
    let own = git_text(
        folder,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )
    .await?;
    // A copy of the folder's index keeps `add` to the changed files; one it can't read (a split or sparse index) is
    // rebuilt from HEAD instead, slower but the same tree.
    let copied = tokio::fs::copy(&own, index).await.is_ok();
    if !copied || add_all(folder, index, &[], &[], env).await.is_err() {
        let _ = tokio::fs::remove_file(index).await;
        if head.is_some() {
            git_with_index(folder, index, &["read-tree", "HEAD"], env).await?;
        }
        add_all(folder, index, &[], &[], env).await?;
    }
    let tree = git_with_index(folder, index, &["write-tree"], env).await?;
    let listed = git_with_index(
        folder,
        index,
        &[
            "ls-tree",
            "--name-only",
            &tree,
            "--",
            ".forgejo/workflows/",
            ".github/workflows/",
        ],
        env,
    )
    .await?;
    let workflows = workflows_in(&listed);
    if !commit.is_ok_and(|c| ChecksSource::of(workflows, c) != ChecksSource::Nothing) {
        return Ok(Snapshot {
            sha: String::new(),
            tree,
            workflows,
        });
    }
    let mut args = vec!["commit-tree", "--no-gpg-sign", "-m", "Local changes"];
    if let Some(h) = &head {
        args.extend(["-p", h.as_str()]);
    }
    args.push(&tree);
    let who = [
        ("GIT_AUTHOR_NAME", "Anvil"),
        ("GIT_AUTHOR_EMAIL", "anvil@localhost"),
        ("GIT_COMMITTER_NAME", "Anvil"),
        ("GIT_COMMITTER_EMAIL", "anvil@localhost"),
    ];
    let sha = git_with_index(folder, index, &args, &who).await?;
    Ok(Snapshot {
        sha,
        tree,
        workflows,
    })
}

/// A folder's snapshot: its commit (empty when none was asked for or there is nothing to run), its tree, and its
/// workflows' folder.
struct Snapshot {
    sha: String,
    tree: String,
    workflows: Option<&'static str>,
}

/// Removes interrupted runs' clones (and their event and workflow files) and their recorded jobs' containers and
/// volumes.
// shortcut: a job's service containers (named from its container and the service id) are left; remove them too once
// a workflow here uses `services:`.
async fn clean_up(clones: Vec<String>, jobs: Vec<String>) {
    for c in clones.iter().filter(|c| !c.is_empty()) {
        let _ = tokio::fs::remove_dir_all(c).await;
        let _ = tokio::fs::remove_file(format!("{c}.json")).await;
        let _ = tokio::fs::remove_file(format!("{c}.yml")).await;
    }
    let cwd = std::env::temp_dir();
    let cwd = cwd.to_str().unwrap_or("/");
    for j in jobs {
        let name = act_container(&j);
        docker(cwd, &["rm", "-f", &name]).await;
        docker(cwd, &["volume", "rm", &name, &format!("{name}-env")]).await;
    }
}

fn signal(pid: i32, sig: i32) {
    if pid > 0 {
        // SAFETY: a signal to the process group act leads (its own, from `process_group(0)`).
        unsafe { libc::kill(-pid, sig) };
    }
}

/// A child that leads its own process group, with nothing of the reader's: no token, no `~/.actrc`, no registry
/// credentials, no Docker sign-in. Docker only through DOCKER_HOST.
fn contained(program: &str, cwd: &str, home: &Path, docker_host: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if !docker_host.is_empty() {
        cmd.env("DOCKER_HOST", docker_host);
    }
    cmd
}

/// How a run's child ended.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    /// By itself: whether it succeeded.
    Exited(bool),
    /// The reader stopped it, or Anvil is stopping.
    Stopped,
    /// It took longer than its limit.
    TimedOut,
}

/// Waits for a `contained` child, and ends it when it is stopped or its time is up: SIGINT, so it stops its containers,
/// then SIGKILL.
async fn ended(
    child: &mut Child,
    stop: &mut oneshot::Receiver<()>,
    limit: Option<Duration>,
) -> Ended {
    let pid = child.id().map_or(0, |p| p as i32);
    let time_up = async {
        match limit {
            Some(l) => tokio::time::sleep(l).await,
            None => std::future::pending().await,
        }
    };
    let (how, gently) = tokio::select! {
        s = child.wait() => return Ended::Exited(s.is_ok_and(|s| s.success())),
        asked = stop => (Ended::Stopped, asked.is_ok()),
        () = time_up => (Ended::TimedOut, true),
    };
    if gently {
        signal(pid, libc::SIGINT);
        if tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok() {
            return how;
        }
    }
    // Not gently: Anvil is stopping, and nothing is left to wait for it.
    signal(pid, libc::SIGKILL);
    let _ = child.wait().await;
    how
}

/// The Dockerfile of a commit checked out in `clone`: `.forgejo`'s, else `.github`'s. Refused when it, its folder or an
/// ignore file Docker reads with it is a symbolic link, which could name a file on this Mac.
fn dockerfile(clone: &Path) -> Result<Option<&'static str>, String> {
    let kind = |p: &str| std::fs::symlink_metadata(clone.join(p)).map(|m| m.file_type());
    for (dir, file) in [
        (".forgejo", ".forgejo/Dockerfile"),
        (".github", ".github/Dockerfile"),
    ] {
        if kind(file).is_err() {
            continue;
        }
        if kind(dir).is_ok_and(|t| t.is_symlink()) {
            return Err(format!(
                "{dir} is a symbolic link: Anvil builds only a Dockerfile in a folder of the repository's own."
            ));
        }
        let ignore = format!("{file}.dockerignore");
        for read in [file, &ignore, ".dockerignore"] {
            if kind(read).is_ok_and(|t| !t.is_file()) {
                return Err(format!(
                    "{read} is not a regular file (a symbolic link, say): Anvil doesn't build with it."
                ));
            }
        }
        return Ok(Some(file));
    }
    Ok(None)
}

/// Forwards what a build prints, a line at a time, as its step's output.
async fn forward(from: Option<impl tokio::io::AsyncRead + Unpin>, say: impl Fn(Value)) {
    let Some(from) = from else { return };
    let (mut from, mut line) = (BufReader::new(from), vec![]);
    while from.read_until(b'\n', &mut line).await.is_ok_and(|n| n > 0) {
        say(json!({ "msg": String::from_utf8_lossy(&line), "raw_output": true }));
        line.clear();
    }
}

/// Builds the image the commands run in from the commit's Dockerfile, as the first step of their job: its tag, or none
/// when there is no Dockerfile. `Err`: it failed or was stopped, and its step says why.
async fn build(
    id: i64,
    repo: &str,
    clone: &Path,
    home: &Path,
    docker_host: &str,
    me: &Handle<LocalChecks>,
    stop: &mut oneshot::Receiver<()>,
) -> Result<Option<String>, ()> {
    let say = |mut line: Value| {
        line["job"] = COMMANDS_JOB.into();
        line["step"] = "Build the container".into();
        let line = line.to_string();
        let _ = me.info(Info::Line { run: id, line });
    };
    let failed = |why: &str| {
        say(json!({ "msg": why, "stepResult": CheckState::Failure }));
        let line =
            json!({ "job": COMMANDS_JOB, "msg": "Job failed", "jobResult": CheckState::Failure });
        let line = line.to_string();
        let _ = me.info(Info::Line { run: id, line });
    };
    let file = match dockerfile(clone) {
        Ok(Some(f)) => f,
        Ok(None) => return Ok(None),
        Err(why) => {
            failed(&why);
            return Err(());
        }
    };
    let c = clone.to_str().unwrap_or_default();
    let tag = checks_image(repo);
    say(json!({ "msg": format!("Building {file}") }));
    let image = async || {
        let (found, id) = docker(c, &["image", "inspect", "--format", "{{.Id}}", &tag]).await;
        found.then(|| id.trim().to_owned())
    };
    let before = image().await;
    let mut cmd = contained("docker", c, home, docker_host);
    cmd.env("DOCKER_CONFIG", home)
        .args(["build", "--force-rm", "-t", &tag, "-f"])
        .arg(clone.join(file))
        .arg(c);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            failed(&format!("Could not run docker: {e}"));
            return Err(());
        }
    };
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let (how, ..) = tokio::join!(
        ended(&mut child, stop, Some(COMMANDS_LIMIT)),
        forward(out, say),
        forward(err, say)
    );
    match how {
        Ended::Exited(true) => {}
        Ended::Exited(false) => {
            failed("The container could not be built.");
            return Err(());
        }
        Ended::TimedOut => {
            failed("Stopped: the build took more than an hour.");
            return Err(());
        }
        Ended::Stopped => return Err(()),
    }
    // The image this one replaces goes, so a repository keeps one; not when another tag (another repository's, or the
    // reader's own) names it too.
    if let Some(old) = before
        && image().await.is_some_and(|new| new != old)
    {
        let tags = ["image", "inspect", "--format", "{{len .RepoTags}}", &old];
        if docker(c, &tags).await.1.trim() == "0" {
            docker(c, &["rmi", &old]).await;
        }
    }
    say(json!({ "msg": "Built", "stepResult": CheckState::Success }));
    Ok(Some(tag))
}

/// One run, start to end, off the loop: the clone, act, and the clean-up. Every line act writes goes to the actor.
async fn run_task(
    id: i64,
    run: Run,
    ready: Ready,
    clone: PathBuf,
    dir: PathBuf,
    me: Handle<LocalChecks>,
    stop: oneshot::Receiver<()>,
) {
    let (no_stages, failed) = match act(id, &run, &ready, &clone, &dir, &me, stop).await {
        Ok(r) => r,
        Err(e) => (false, Some(e)),
    };
    let _ = tokio::fs::remove_dir_all(&clone).await;
    let _ = tokio::fs::remove_file(clone.with_extension("json")).await;
    let _ = tokio::fs::remove_file(clone.with_extension("yml")).await;
    let _ = me.info(Info::Exited {
        run: id,
        no_stages,
        failed,
    });
}

async fn act(
    id: i64,
    run: &Run,
    ready: &Ready,
    clone: &Path,
    dir: &Path,
    me: &Handle<LocalChecks>,
    mut stop: oneshot::Receiver<()>,
) -> Result<(bool, Option<String>), String> {
    let c = clone.to_str().ok_or("The run's folder is not UTF-8.")?;
    let git = |cwd: &str, args: &[&str]| {
        let (cwd, args): (String, Vec<String>) =
            (cwd.to_owned(), args.iter().map(|a| a.to_string()).collect());
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::local::git_text(&cwd, &args)
                .await
                .map_err(|e| format!("{e:?}"))
        }
    };
    let home = dir.join("local-checks").join("home");
    tokio::fs::create_dir_all(&home)
        .await
        .map_err(|e| e.to_string())?;
    // A clone of its own (objects hard-linked, never shared, never a worktree): `origin/<base>` resolves, and the
    // repository's worktrees are untouched.
    git(
        &run.repo,
        &["clone", "--no-checkout", "--quiet", "--", &run.repo, c],
    )
    .await?;
    git(c, &["checkout", "--quiet", "--detach", &run.sha]).await?;
    let base_sha = git(c, &["rev-parse", &format!("origin/{}", run.base)])
        .await
        .unwrap_or_default();
    let name = Path::new(&run.repo)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repo");
    let event = json!({
        "number": run.number,
        "pull_request": {
            "number": run.number,
            "title": run.title,
            "head": { "ref": run.head, "sha": run.sha },
            "base": { "ref": run.base, "sha": base_sha },
        },
        "repository": { "full_name": format!("local/{name}"), "name": name },
    });
    let event_path = clone.with_extension("json");
    tokio::fs::write(&event_path, event.to_string())
        .await
        .map_err(|e| e.to_string())?;
    let (workflows, limit) = match ready.setup.source {
        ChecksSource::Workflows(dir) => (clone.join(dir), None),
        ChecksSource::Commands | ChecksSource::Nothing => {
            let host = &ready.docker_host;
            let Ok(image) = build(id, &run.repo, clone, &home, host, me, &mut stop).await else {
                // Its job says so already.
                return Ok((false, None));
            };
            // Beside the clone, never in it: the commands see the commit's own files only.
            let file = clone.with_extension("yml");
            let text = commands_workflow(image.as_deref(), &ready.setup.commands);
            tokio::fs::write(&file, text)
                .await
                .map_err(|e| e.to_string())?;
            (file, Some(COMMANDS_LIMIT))
        }
    };
    let mut cmd = contained("act", c, &home, &ready.docker_host);
    cmd.args(act_args(
        workflows.to_str().unwrap_or_default(),
        event_path.to_str().unwrap_or_default(),
        name,
    ))
    .args(["-C", c])
    .env("XDG_CONFIG_HOME", &home)
    .env("XDG_CACHE_HOME", dir.join("act-cache"));
    let mut child = cmd.spawn().map_err(|e| format!("Could not run act: {e}"))?;
    let (stdout, mut stderr) = (child.stdout.take(), child.stderr.take());
    let err = tokio::spawn(async move {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s).await;
        }
        s
    });
    let out = tokio::spawn({
        let me = me.clone();
        async move {
            let (mut no_stages, mut jobs) = (false, false);
            if let Some(o) = stdout {
                let mut lines = BufReader::new(o).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    no_stages |= line.contains(NO_STAGES);
                    jobs |= parse_act_line(&line).is_some_and(|l| !l.job.is_empty());
                    let _ = me.info(Info::Line { run: id, line });
                }
            }
            (no_stages, jobs)
        }
    });
    let how = ended(&mut child, &mut stop, limit).await;
    let (no_stdout_stages, jobs) = out.await.unwrap_or_default();
    let said = err.await.unwrap_or_default();
    let no_stages = no_stdout_stages || said.contains(NO_STAGES);
    if how == Ended::TimedOut {
        let msg = "Stopped: the commands took more than an hour.";
        // Whatever act said of the job as it was ended.
        let line = json!({ "job": COMMANDS_JOB, "msg": msg, "jobResult": CheckState::Failure });
        let line = line.to_string();
        let _ = me.info(Info::Line { run: id, line });
    }
    let ok = how == Ended::Exited(true);
    let failed = (!ok && !jobs && !no_stages).then(|| {
        let tail: Vec<&str> = said.lines().rev().take(40).collect();
        tail.into_iter().rev().collect::<Vec<_>>().join("\n")
    });
    Ok((no_stages, failed))
}

type JobRow = (i64, i64, String, String, Option<String>, String, i64, i64);
const JOB_COLUMNS: &str =
    "j.id, j.run_id, j.name, j.state, j.unsupported, j.steps, j.started_ms, j.ended_ms";

fn job_of(r: JobRow) -> LiveJob {
    LiveJob {
        id: r.0,
        run_id: r.1,
        name: r.2,
        // The table holds only what `as_str` wrote.
        state: CheckState::parse(&r.3).unwrap_or(CheckState::Failure),
        unsupported: r.4,
        steps: serde_json::from_str(&r.5).unwrap_or_default(),
        started_ms: r.6,
        ended_ms: r.7,
    }
}

fn job_json(j: &LiveJob) -> Value {
    let steps: Vec<Value> = j
        .steps
        .iter()
        .enumerate()
        .map(|(n, s)| {
            json!({
                "number": n,
                "name": s.name,
                "status": s.state.as_str(),
                "started": iso(s.started_ms),
                "stopped": iso(s.ended_ms),
            })
        })
        .collect();
    json!({
        "id": j.id,
        "run_id": j.run_id,
        "name": j.name,
        "status": j.state.as_str(),
        "attempt": 1,
        "html_url": "",
        "unsupported": j.unsupported,
        "started": iso(j.started_ms),
        "stopped": iso(j.ended_ms),
        "steps": steps,
    })
}

async fn write_job(pool: &SqlitePool, j: &LiveJob) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE local_check_jobs SET state = ?, unsupported = ?, steps = ?, ended_ms = ? WHERE id = ?",
    )
    .bind(j.state.as_str())
    .bind(&j.unsupported)
    .bind(serde_json::to_string(&j.steps).unwrap_or_else(|_| "[]".into()))
    .bind(j.ended_ms)
    .bind(j.id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Ends what is still going in a job: its unfinished steps cancelled, and the job as `state` if it is unfinished.
fn end_job(j: &mut LiveJob, state: CheckState, now: i64) {
    for s in j.steps.iter_mut().filter(|s| !s.state.finished()) {
        s.state = CheckState::Cancelled;
        s.ended_ms = now;
    }
    if !j.state.finished() {
        j.state = state;
        j.ended_ms = now;
    }
}

impl LocalChecks {
    async fn commands(&self, repo: &str) -> Result<Vec<CheckCommand>, AppError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT name, command FROM local_check_commands WHERE repo_path = ? ORDER BY position",
        )
        .bind(repo)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(name, command)| CheckCommand { name, command })
            .collect())
    }

    async fn save_commands(&self, s: SaveCommands) -> Result<(), AppError> {
        if let Some(why) = commands_refusal(&s.commands) {
            return Err(AppError::Invalid(format!("Not saved: {why}")));
        }
        if self.commands(&s.repo).await? != s.was {
            return Err(AppError::Precondition(
                "Not saved: the commands were changed somewhere else meanwhile. Look at them again, then save.".into(),
            ));
        }
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query("DELETE FROM local_check_commands WHERE repo_path = ?")
            .bind(&s.repo)
            .execute(&mut *tx)
            .await?;
        for (n, c) in s.commands.iter().enumerate() {
            sqlx::query(
                "INSERT INTO local_check_commands (repo_path, position, name, command) VALUES (?, ?, ?, ?)",
            )
            .bind(&s.repo)
            .bind(n as i64)
            .bind(c.name.trim())
            .bind(&c.command)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn set_run(&self, id: i64, state: RunState) -> Result<(), AppError> {
        sqlx::query("UPDATE local_check_runs SET state = ?, ended_ms = ? WHERE id = ?")
            .bind(state.as_str())
            .bind(if state.ended() { now_ms() } else { 0 })
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    fn docker_down(&mut self, repo: &str, why: &str) {
        if !self.no_docker.insert(repo.to_owned()) {
            return;
        }
        let body = format!(
            "Local checks run in containers through act, never on this Mac, and \
                 could not reach them, so nothing ran (a Local PR's merge waits on its checks). Start Docker \
                 (`colima start`), or install act, then run them again from the Checks tab.\n\n```\n{}\n```",
            why.trim()
        );
        let (inbox, repo) = (self.inbox.clone(), repo.to_owned());
        tokio::spawn(async move {
            if let Err(e) = inbox
                .notice(&repo, Settles::Checks, true, DOCKER_DOWN, body, vec![])
                .await
            {
                eprintln!("anvil: posting \"{DOCKER_DOWN}\" to the inbox failed: {e:?}");
            }
        });
    }

    async fn enqueue(&mut self, e: Enqueue, me: &Ctx<Self>) -> Result<Option<i64>, AppError> {
        let r = e.run;
        let ready = match e.ready {
            Err(why) => {
                self.docker_down(&r.repo, &why);
                let first = why.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                return Err(AppError::Precondition(format!(
                    "Local checks can't run: Docker is not running or act is missing. {}",
                    first.trim()
                )));
            }
            Ok(ready) => ready,
        };
        self.no_docker.remove(&r.repo);
        let Some(ready) = ready else {
            return Ok(None);
        };
        // At every run: after a restart no outage is remembered, and its notice is still open.
        let (inbox, repo) = (self.inbox.clone(), r.repo.clone());
        tokio::spawn(async move {
            if let Err(e) = inbox.settled(&repo, Settles::Checks).await {
                eprintln!("anvil: closing \"{DOCKER_DOWN}\" failed: {e:?}");
            }
        });
        self.stop_pr(&r.repo, r.number, &r.folder, RunState::Stopped)
            .await?;
        let id = sqlx::query(
            "INSERT INTO local_check_runs (repo_path, sha, number, head, base, title, state, folder, tree) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&r.repo)
        .bind(&r.sha)
        .bind(r.number as i64)
        .bind(&r.head)
        .bind(&r.base)
        .bind(&r.title)
        .bind(RunState::Queued.as_str())
        .bind(&r.folder)
        .bind(&r.tree)
        .execute(&self.pool)
        .await?
        .last_insert_rowid();
        self.queue.push_back(Pending { id, run: r, ready });
        self.start_next(me).await?;
        Ok(Some(id))
    }

    async fn start_next(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        if self.current.is_some() {
            return Ok(());
        }
        let Some(p) = self.queue.pop_front() else {
            return Ok(());
        };
        let clone = self.dir.join("local-checks").join(p.id.to_string());
        sqlx::query(
            "UPDATE local_check_runs SET state = ?, started_ms = ?, clone_dir = ? WHERE id = ?",
        )
        .bind(RunState::Running.as_str())
        .bind(now_ms())
        .bind(clone.to_string_lossy())
        .bind(p.id)
        .execute(&self.pool)
        .await?;
        let (tx, rx) = oneshot::channel();
        self.current = Some(Current {
            id: p.id,
            repo: p.run.repo.clone(),
            number: p.run.number,
            folder: p.run.folder.clone(),
            stopped: false,
            stop: Some(tx),
            jobs: vec![],
        });
        tokio::spawn(run_task(
            p.id,
            p.run,
            p.ready,
            clone,
            self.dir.clone(),
            me.handle(),
            rx,
        ));
        Ok(())
    }

    /// Stops the PR's (or the folder's) queued and running runs, recorded as `state`: Stopped when the reader or a newer
    /// run stopped them, Interrupted when the PR closed or merged, so a reopen runs its head again.
    async fn stop_pr(
        &mut self,
        repo: &str,
        number: u64,
        folder: &str,
        state: RunState,
    ) -> Result<(), AppError> {
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue)
            .into_iter()
            .partition(|p| p.run.repo == repo && p.run.number == number && p.run.folder == folder);
        self.queue = keep.into();
        for p in gone {
            self.set_run(p.id, state).await?;
        }
        let now = now_ms();
        let Some(cur) = self
            .current
            .as_mut()
            .filter(|c| c.repo == repo && c.number == number && c.folder == folder && !c.stopped)
        else {
            return Ok(());
        };
        cur.stopped = true;
        if let Some(tx) = cur.stop.take() {
            let _ = tx.send(());
        }
        let id = cur.id;
        for j in &mut cur.jobs {
            end_job(j, CheckState::Cancelled, now);
            write_job(&self.pool, j).await?;
        }
        self.set_run(id, state).await
    }

    async fn line(&mut self, run: i64, text: &str) -> Result<(), AppError> {
        let pool = &self.pool;
        let Some(cur) = self.current.as_mut().filter(|c| c.id == run && !c.stopped) else {
            return Ok(());
        };
        let Some(l) = parse_act_line(text).filter(|l| !l.job.is_empty()) else {
            return Ok(());
        };
        let now = now_ms();
        let at = match cur.jobs.iter().position(|j| j.name == l.job) {
            Some(i) => i,
            None => {
                let id = sqlx::query(
                    "INSERT INTO local_check_jobs (run_id, name, state, started_ms) VALUES (?, ?, ?, ?)",
                )
                .bind(run)
                .bind(&l.job)
                .bind(CheckState::Running.as_str())
                .bind(now)
                .execute(pool)
                .await?
                .last_insert_rowid();
                cur.jobs.push(LiveJob {
                    id,
                    run_id: run,
                    name: l.job.clone(),
                    state: CheckState::Running,
                    unsupported: None,
                    steps: vec![],
                    started_ms: now,
                    ended_ms: 0,
                });
                cur.jobs.len() - 1
            }
        };
        let job = &mut cur.jobs[at];
        let mut ended = false;
        // A line outside a step goes to the step before it, or to "Set up job" before any.
        let step_at = match &l.step {
            // The last step of that name still going: a finished one is an earlier step with the same name.
            Some(name) => job
                .steps
                .iter()
                .rposition(|s| &s.name == name)
                .filter(|&i| !job.steps[i].state.finished()),
            None => job.steps.len().checked_sub(1),
        };
        let step_at = step_at.unwrap_or_else(|| {
            job.steps.push(Step {
                name: l.step.clone().unwrap_or_else(|| "Set up job".into()),
                state: CheckState::Running,
                started_ms: now,
                ended_ms: 0,
                log: String::new(),
            });
            job.steps.len() - 1
        });
        let step = &mut job.steps[step_at];
        step.log.push_str(l.output.as_deref().unwrap_or(&l.msg));
        if !step.log.ends_with('\n') {
            step.log.push('\n');
        }
        if let Some(r) = l.step_result {
            step.state = r;
            step.ended_ms = now;
            ended = true;
        }
        if let Some(label) = l.unsupported {
            job.unsupported = Some(label);
            end_job(job, CheckState::Skipped, now);
            ended = true;
        }
        if let Some(r) = l.job_result {
            job.state = r;
            end_job(job, r, now);
            ended = true;
        }
        if ended {
            write_job(pool, job).await?;
        }
        Ok(())
    }

    async fn exited(
        &mut self,
        run: i64,
        no_stages: bool,
        failed: Option<String>,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        let Some(mut cur) = self.current.take_if(|c| c.id == run) else {
            return Ok(());
        };
        if !cur.stopped {
            let now = now_ms();
            for j in &mut cur.jobs {
                // act ended without the job's result.
                end_job(j, CheckState::Failure, now);
                write_job(&self.pool, j).await?;
            }
            if let Some(why) = failed {
                // act failed before any job: its words, as a failed job of its own, so the Checks tab shows them.
                let steps = vec![Step {
                    name: "Set up job".into(),
                    state: CheckState::Failure,
                    started_ms: now,
                    ended_ms: now,
                    log: format!("{}\n", why.trim_end()),
                }];
                sqlx::query(
                    "INSERT INTO local_check_jobs (run_id, name, state, steps, started_ms, ended_ms) VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(run)
                .bind("act")
                .bind(CheckState::Failure.as_str())
                .bind(serde_json::to_string(&steps).unwrap_or_default())
                .bind(now)
                .bind(now)
                .execute(&self.pool)
                .await?;
            }
            let state = if no_stages && cur.jobs.is_empty() {
                RunState::NoJobs
            } else {
                RunState::Finished
            };
            self.set_run(run, state).await?;
        }
        self.start_next(me).await
    }

    /// Reads the watched heads off the loop; `Heads` takes it from there.
    fn poll(&mut self, me: &Ctx<Self>) {
        if self.polling || self.watched.is_empty() {
            return;
        }
        self.polling = true;
        let watched: Vec<_> = self
            .watched
            .iter()
            .map(|(k, (head, ..))| (k.clone(), head.clone()))
            .collect();
        let me = me.handle();
        tokio::spawn(async move {
            let mut heads = vec![];
            for (key, head) in watched {
                // A head deleted meanwhile has nothing to run.
                if let Ok(sha) = crate::local::prs::branch_sha(&key.0, &head).await {
                    heads.push((key, sha));
                }
            }
            let _ = me.info(Info::Heads(heads));
        });
    }

    /// Runs each still-watched head of a PR that isn't WIP whose commit has no run, or an interrupted one; then the poll is done.
    async fn heads(
        &mut self,
        heads: Vec<((String, u64), String)>,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        let mut runs = vec![];
        for (key, sha) in heads {
            let Some((head, base, title)) = self.watched.get(&key) else {
                continue;
            };
            // A `WIP:` PR isn't ready for CI: its checks run once the prefix comes off.
            if wip_title(title, false) != *title {
                continue;
            }
            let newest: Option<String> = sqlx::query_scalar(
                "SELECT state FROM local_check_runs WHERE repo_path = ? AND sha = ? ORDER BY id DESC LIMIT 1",
            )
            .bind(&key.0)
            .bind(&sha)
            .fetch_optional(&self.pool)
            .await?;
            let due = newest.is_none_or(|s| RunState::parse(&s) == Some(RunState::Interrupted));
            if due {
                runs.push(Run {
                    repo: key.0.clone(),
                    number: key.1,
                    head: head.clone(),
                    base: base.clone(),
                    title: title.clone(),
                    sha,
                    folder: String::new(),
                    tree: String::new(),
                });
            }
        }
        let me = me.handle();
        tokio::spawn(async move {
            for r in runs {
                // Refused (Docker down): the inbox has been told; the next poll tries again.
                let _ = me.send(r).await;
            }
            let _ = me.info(Info::Polled);
        });
        Ok(())
    }

    async fn head_at(&self, h: HeadAt) -> Result<HeadChecks, AppError> {
        let run: Option<(i64, String)> = sqlx::query_as(
            "SELECT id, state FROM local_check_runs WHERE repo_path = ? AND sha = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(&h.repo)
        .bind(&h.sha)
        .fetch_optional(&self.pool)
        .await?;
        let Some((id, state)) = run else {
            return Ok(head_checks(h.has_checks, None));
        };
        let rows: Vec<(String, Option<String>)> =
            sqlx::query_as("SELECT state, unsupported FROM local_check_jobs WHERE run_id = ?")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let jobs: Vec<JobSummary> = rows
            .into_iter()
            .map(|(s, unsupported)| JobSummary {
                state: CheckState::parse(&s).unwrap_or(CheckState::Failure),
                unsupported,
            })
            .collect();
        let state = RunState::parse(&state).unwrap_or(RunState::Interrupted);
        Ok(head_checks(h.has_checks, Some((state, &jobs))))
    }

    /// The job as it is now: the running run's from memory, any other's from its row; none outside `repo`.
    async fn jobs_of(&self, repo: &str, run_ids: &[i64]) -> Result<Vec<LiveJob>, AppError> {
        let mut out = vec![];
        for run in run_ids {
            let rows: Vec<JobRow> = sqlx::query_as(&format!(
                "SELECT {JOB_COLUMNS} FROM local_check_jobs j JOIN local_check_runs r ON r.id = j.run_id \
                 WHERE r.repo_path = ? AND j.run_id = ? ORDER BY j.id"
            ))
            .bind(repo)
            .bind(run)
            .fetch_all(&self.pool)
            .await?;
            out.extend(rows.into_iter().map(job_of));
        }
        Ok(out.into_iter().map(|j| self.live(j)).collect())
    }

    fn live(&self, j: LiveJob) -> LiveJob {
        self.current
            .as_ref()
            .and_then(|c| c.jobs.iter().find(|l| l.id == j.id))
            .cloned()
            .unwrap_or(j)
    }

    async fn job(&self, repo: &str, id: i64) -> Result<LiveJob, AppError> {
        let row: Option<JobRow> = sqlx::query_as(&format!(
            "SELECT {JOB_COLUMNS} FROM local_check_jobs j JOIN local_check_runs r ON r.id = j.run_id \
             WHERE r.repo_path = ? AND j.id = ?"
        ))
        .bind(repo)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|r| self.live(job_of(r)))
            .ok_or_else(|| AppError::Invalid(format!("There is no local check job {id} here.")))
    }
}

impl HandleCall<Run> for LocalChecks {
    async fn handle_call(&mut self, mut r: Run, me: &Ctx<Self>) -> Reply<Self, Run> {
        let commands = match self.commands(&r.repo).await {
            Ok(c) => c,
            Err(e) => return Reply::now(Err(e)),
        };
        let me = me.handle();
        let scratch = snapshots(&self.dir);
        Reply::off(async move {
            let ready = if r.folder.is_empty() {
                ready(setup_at(&r.repo, &r.sha, commands).await, &r.repo).await
            } else {
                // Nothing is written to the repository until the run will go: the workflows are read from a tree in
                // a temporary object folder, then act and Docker are checked, then the snapshot is committed.
                let found = snapshot(&r.folder, &scratch, None).await?.workflows;
                let source = ChecksSource::of(found, &commands);
                match ready(Setup { source, commands }, &r.repo).await {
                    Ok(Some(mut ready)) => {
                        let commands = &ready.setup.commands;
                        let s = snapshot(&r.folder, &scratch, Some(commands)).await?;
                        // The files may have changed between the two: the committed snapshot decides.
                        ready.setup.source = ChecksSource::of(s.workflows, commands);
                        (r.sha, r.tree) = (s.sha, s.tree);
                        Ok((ready.setup.source != ChecksSource::Nothing).then_some(ready))
                    }
                    other => other,
                }
            };
            me.send(Enqueue { run: r, ready }).await.map_err(down)?
        })
    }
}

impl HandleCall<Enqueue> for LocalChecks {
    async fn handle_call(&mut self, e: Enqueue, me: &Ctx<Self>) -> Reply<Self, Enqueue> {
        Reply::now(self.enqueue(e, me).await)
    }
}

impl HandleCall<Stop> for LocalChecks {
    async fn handle_call(&mut self, s: Stop, _: &Ctx<Self>) -> Reply<Self, Stop> {
        Reply::now(
            self.stop_pr(&s.repo, s.number, &s.folder, RunState::Stopped)
                .await,
        )
    }
}

impl HandleCall<Latest> for LocalChecks {
    async fn handle_call(&mut self, l: Latest, _: &Ctx<Self>) -> Reply<Self, Latest> {
        let commands = match self.commands(&l.repo).await {
            Ok(c) => c,
            Err(e) => return Reply::now(Err(e)),
        };
        let row: Result<Option<(String, String)>, _> = sqlx::query_as(
            "SELECT sha, tree FROM local_check_runs WHERE repo_path = ? AND folder = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(&l.repo)
        .bind(&l.folder)
        .fetch_optional(&self.pool)
        .await;
        let row = match row {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e.into())),
        };
        let scratch = snapshots(&self.dir);
        Reply::off(async move {
            let now = snapshot(&l.folder, &scratch, None).await?;
            Ok(FolderChecks {
                run: row.map(|(sha, tree)| LatestRun {
                    sha,
                    stale: now.tree != tree,
                }),
                setup: Setup {
                    source: ChecksSource::of(now.workflows, &commands),
                    commands,
                },
            })
        })
    }
}

impl HandleCall<SetupAt> for LocalChecks {
    async fn handle_call(&mut self, a: SetupAt, _: &Ctx<Self>) -> Reply<Self, SetupAt> {
        match self.commands(&a.repo).await {
            Ok(commands) => {
                Reply::off(async move { Ok(setup_at(&a.repo, &a.sha, commands).await) })
            }
            Err(e) => Reply::now(Err(e)),
        }
    }
}

impl HandleCall<SaveCommands> for LocalChecks {
    async fn handle_call(&mut self, s: SaveCommands, _: &Ctx<Self>) -> Reply<Self, SaveCommands> {
        Reply::now(self.save_commands(s).await)
    }
}

impl HandleCall<AtHead> for LocalChecks {
    async fn handle_call(&mut self, a: AtHead, me: &Ctx<Self>) -> Reply<Self, AtHead> {
        let commands = match self.commands(&a.repo).await {
            Ok(c) => c,
            Err(e) => return Reply::now(Err(e)),
        };
        let me = me.handle();
        Reply::off(async move {
            let setup = setup_at(&a.repo, &a.sha, commands).await;
            me.send(HeadAt {
                repo: a.repo,
                sha: a.sha,
                has_checks: setup.source != ChecksSource::Nothing,
            })
            .await
            .map_err(down)?
        })
    }
}

impl HandleCall<HeadAt> for LocalChecks {
    async fn handle_call(&mut self, h: HeadAt, _: &Ctx<Self>) -> Reply<Self, HeadAt> {
        Reply::now(self.head_at(h).await)
    }
}

impl HandleCall<Runs> for LocalChecks {
    async fn handle_call(&mut self, r: Runs, _: &Ctx<Self>) -> Reply<Self, Runs> {
        let rows = sqlx::query_as::<_, (i64, String, String, String)>(
            "SELECT id, sha, title, state FROM local_check_runs WHERE repo_path = ? AND sha = ? ORDER BY id DESC",
        )
        .bind(&r.repo)
        .bind(&r.sha)
        .fetch_all(&self.pool)
        .await;
        Reply::now(rows.map_err(Into::into).map(|rows| {
            rows.into_iter()
                .map(|(id, sha, title, state)| {
                    json!({
                        "id": id,
                        "index_in_repo": id,
                        "workflow_id": "local",
                        "event": "pull_request",
                        "title": title,
                        "commit_sha": sha,
                        "html_url": "",
                        "status": state,
                    })
                })
                .collect()
        }))
    }
}

impl HandleCall<Jobs> for LocalChecks {
    async fn handle_call(&mut self, j: Jobs, _: &Ctx<Self>) -> Reply<Self, Jobs> {
        let jobs = self.jobs_of(&j.repo, &j.run_ids).await;
        Reply::now(jobs.map(|jobs| jobs.iter().map(job_json).collect()))
    }
}

impl HandleCall<Job> for LocalChecks {
    async fn handle_call(&mut self, j: Job, _: &Ctx<Self>) -> Reply<Self, Job> {
        Reply::now(self.job(&j.repo, j.id).await.map(|j| job_json(&j)))
    }
}

impl HandleCall<Log> for LocalChecks {
    async fn handle_call(&mut self, l: Log, _: &Ctx<Self>) -> Reply<Self, Log> {
        let log = self.job(&l.repo, l.job).await.map(|j| match l.step {
            Some(n) => j
                .steps
                .get(n as usize)
                .map(|s| s.log.clone())
                .unwrap_or_default(),
            None => j.steps.iter().map(|s| s.log.as_str()).collect(),
        });
        Reply::now(log.map(String::into_bytes))
    }
}

impl HandleCast<Watch> for LocalChecks {
    async fn handle_cast(&mut self, w: Watch, me: &Ctx<Self>) -> Flow {
        self.watched
            .insert((w.repo, w.number), (w.head, w.base, w.title));
        self.poll(me);
        Flow::Continue
    }
}

impl HandleCast<Unwatch> for LocalChecks {
    async fn handle_cast(&mut self, u: Unwatch, _: &Ctx<Self>) -> Flow {
        self.watched.remove(&(u.repo.clone(), u.number));
        if let Err(e) = self
            .stop_pr(&u.repo, u.number, "", RunState::Interrupted)
            .await
        {
            eprintln!("anvil: local checks: stopping #{} failed: {e:?}", u.number);
        }
        Flow::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_child_past_its_limit_is_ended() {
        let home = std::env::temp_dir();
        let cwd = home.to_str().unwrap();
        let start = std::time::Instant::now();
        let mut child = contained("sleep", cwd, &home, "")
            .arg("30")
            .spawn()
            .unwrap();
        let (_tx, mut stop) = oneshot::channel();
        let how = ended(&mut child, &mut stop, Some(Duration::from_millis(50))).await;
        assert_eq!(how, Ended::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(10));
        let mut child = contained("true", cwd, &home, "").spawn().unwrap();
        assert_eq!(
            ended(&mut child, &mut stop, None).await,
            Ended::Exited(true)
        );
    }
}
