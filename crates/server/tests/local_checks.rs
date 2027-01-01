//! Local checks (issue d91b8a40): a repository's own workflows run through act, recorded per commit and job. Its own
//! test binary: it puts a fake `act` and `docker` first on PATH for the whole process, and sets host markers
//! (`GITHUB_TOKEN`, …) act must never see.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anvil_core::local::checks::{
    COMMANDS_JOB, CheckCommand, ChecksSource, HeadChecks, act_container, checks_image,
};
use anvil_server::local::checks::{
    AtHead, DOCKER_DOWN, Jobs, Latest, Log, Run, Runs, SaveCommands, Setup, SetupAt, Stop,
};
use serde_json::Value;

/// The fake `act`: replays its workdir's committed `.fake-act`, one line at a time. `sleep N`, `stderr TEXT` and
/// `exit N` do what they say; `env`, `pwd` and `base` write act's environment, its working directory and
/// `origin/<base>` as job `CI/env`'s output; any other line is written as it is. With no `.fake-act`, a run of saved
/// commands runs each step of its generated workflow with `sh`.
const FAKE_ACT: &str = include_str!("../../../tests/fake-act/act");

/// The fake `docker`: logs its arguments to `$FAKE_DOCKER_LOG` when set; `info` fails when `.docker-down` is in its
/// working directory; `build` replays the context's `.fake-docker-build`.
const FAKE_DOCKER: &str = include_str!("../../../tests/fake-act/docker");

/// The fakes' folder, first on PATH, and the markers set once before any test reads the environment.
fn fakes() -> &'static Path {
    static DIR: LazyLock<tempfile::TempDir> = LazyLock::new(|| {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in [("act", FAKE_ACT), ("docker", FAKE_DOCKER)] {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!(
            "{}:{}",
            dir.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        // SAFETY: every test calls `fakes()` first, so no test reads the environment while it is set.
        unsafe {
            std::env::set_var("PATH", path);
            std::env::set_var("FAKE_DOCKER_LOG", dir.path().join("docker.log"));
            std::env::set_var("GITHUB_TOKEN", "host-token-marker");
            std::env::set_var("ANVIL_TEST_MARKER", "marker");
        }
        dir
    });
    DIR.path()
}

fn docker_log() -> String {
    std::fs::read_to_string(fakes().join("docker.log")).unwrap_or_default()
}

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

struct S {
    dir: tempfile::TempDir,
    repo: PathBuf,
    actors: anvil_server::Actors,
}

async fn setup() -> S {
    fakes();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "base"]);
    let actors = start(dir.path()).await;
    S { dir, repo, actors }
}

async fn start(dir: &Path) -> anvil_server::Actors {
    let pool = anvil_server::open_db(&dir.join("a.db")).await.unwrap();
    anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap()
}

const WORKFLOW: (&str, &str) = (".forgejo/workflows/ci.yml", "on: pull_request\n");

impl S {
    fn repo(&self) -> String {
        self.repo.to_str().unwrap().to_owned()
    }

    /// A branch off `main` with these files committed: its head.
    fn branch(&self, name: &str, files: &[(&str, &str)]) -> String {
        git(&self.repo, &["checkout", "-qb", name, "main"]);
        for (path, body) in files {
            let p = self.repo.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        git(&self.repo, &["add", "."]);
        git(&self.repo, &["commit", "-qm", name]);
        let sha = git(&self.repo, &["rev-parse", "HEAD"]);
        git(&self.repo, &["checkout", "-q", "main"]);
        sha
    }

    /// A branch with the workflow and this fake act script.
    fn act_branch(&self, name: &str, script: &str) -> String {
        self.branch(name, &[WORKFLOW, (".fake-act", script)])
    }

    async fn run(&self, number: u64, head: &str, sha: &str) -> Result<Option<i64>, String> {
        self.actors
            .local_checks
            .send(Run {
                repo: self.repo(),
                number,
                head: head.into(),
                base: "main".into(),
                title: "T".into(),
                sha: sha.into(),
                folder: String::new(),
                tree: String::new(),
            })
            .await
            .unwrap()
            .map_err(|e| format!("{e:?}"))
    }

    async fn at_head(&self, sha: &str) -> HeadChecks {
        self.actors
            .local_checks
            .send(AtHead {
                repo: self.repo(),
                sha: sha.into(),
            })
            .await
            .unwrap()
            .unwrap()
    }

    /// The head's checks once its run has ended.
    async fn settle(&self, sha: &str) -> HeadChecks {
        let start = Instant::now();
        loop {
            let c = self.at_head(sha).await;
            if c != HeadChecks::Running || start.elapsed() > Duration::from_secs(30) {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn runs(&self, sha: &str) -> Vec<Value> {
        self.actors
            .local_checks
            .send(Runs {
                repo: self.repo(),
                sha: sha.into(),
            })
            .await
            .unwrap()
            .unwrap()
    }

    async fn jobs(&self, sha: &str) -> Vec<Value> {
        let run_ids = self
            .runs(sha)
            .await
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        self.actors
            .local_checks
            .send(Jobs {
                repo: self.repo(),
                run_ids,
            })
            .await
            .unwrap()
            .unwrap()
    }

    /// The jobs once the running run has recorded one.
    async fn wait_job(&self, sha: &str) -> Vec<Value> {
        let start = Instant::now();
        loop {
            let jobs = self.jobs(sha).await;
            if !jobs.is_empty() {
                return jobs;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "no job started");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn log(&self, job: &Value, step: Option<u32>) -> String {
        let bytes = self
            .actors
            .local_checks
            .send(Log {
                repo: self.repo(),
                job: job["id"].as_i64().unwrap(),
                step,
            })
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    async fn stop(&self, number: u64) {
        self.actors
            .local_checks
            .send(Stop {
                repo: self.repo(),
                number,
                folder: String::new(),
            })
            .await
            .unwrap()
            .unwrap();
    }

    /// The folder's newest working-tree run: its commit, and whether the files changed since.
    async fn latest(&self) -> Option<(String, bool)> {
        self.actors
            .local_checks
            .send(Latest {
                repo: self.repo(),
                folder: self.repo(),
            })
            .await
            .unwrap()
            .unwrap()
            .run
            .map(|l| (l.sha, l.stale))
    }

    /// Stops the main checkout's working-tree run.
    async fn stop_folder(&self) {
        self.actors
            .local_checks
            .send(Stop {
                repo: self.repo(),
                number: 0,
                folder: self.repo(),
            })
            .await
            .unwrap()
            .unwrap();
    }

    /// Commits these files on the checked-out branch.
    fn commit(&self, files: &[(&str, &str)]) {
        for (path, body) in files {
            let p = self.repo.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        git(&self.repo, &["add", "."]);
        git(&self.repo, &["commit", "-qm", "files"]);
    }

    /// Anvil's API on a port of its own: its base URL.
    async fn serve(&self) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = anvil_server::app(&self.actors);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    fn checks_dir(&self) -> PathBuf {
        self.dir.path().join("local-checks")
    }
}

fn job<'a>(jobs: &'a [Value], name: &str) -> &'a Value {
    jobs.iter()
        .find(|j| j["name"] == name)
        .unwrap_or_else(|| panic!("no job {name} in {jobs:?}"))
}

const BUILD_PASSES: &str = r#"{"job":"CI/build  ","step":"Set up job","msg":"⭐ Run Set up job"}
{"job":"CI/build  ","step":"Set up job","msg":"✅  Success - Set up job","stepResult":"success"}
{"job":"CI/build  ","step":"Run make","msg":"built it\n","raw_output":true}
{"job":"CI/build  ","step":"Run make","msg":"✅  Success - Run make","stepResult":"success"}
{"job":"CI/build  ","msg":"🏁  Job succeeded","jobResult":"success"}
"#;

#[tokio::test]
async fn a_run_records_each_job_and_step_with_its_log() {
    let s = setup().await;
    let lint_fails = r#"{"job":"CI/lint","step":"Run lint","msg":"lint broke\n","raw_output":true}
{"job":"CI/lint","step":"Run lint","msg":"❌  Failure - Run lint","stepResult":"failure"}
{"job":"CI/lint","msg":"🏁  Job failed","jobResult":"failure"}
exit 1"#;
    let bad = s.act_branch("bad", &format!("{BUILD_PASSES}{lint_fails}"));
    assert!(s.run(1, "bad", &bad).await.unwrap().is_some());
    assert_eq!(s.settle(&bad).await, HeadChecks::Failed);

    let runs = s.runs(&bad).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["commit_sha"], bad.as_str());
    assert_eq!(runs[0]["status"], "finished");
    let jobs = s.jobs(&bad).await;
    assert_eq!(jobs.len(), 2);
    let build = job(&jobs, "CI/build");
    assert_eq!(build["status"], "success");
    let steps: Vec<&str> = build["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["Set up job", "Run make"]);
    assert_eq!(build["steps"][1]["status"], "success");
    assert!(s.log(build, Some(1)).await.contains("built it"));
    let lint = job(&jobs, "CI/lint");
    assert_eq!(lint["status"], "failure");
    assert!(s.log(lint, None).await.contains("lint broke"));
    // The Checks tab's reader of Forgejo's jobs reads them.
    let check = anvil_core::pr::checks::from_forgejo_job(lint, &runs[0]);
    assert_eq!(
        (check.status.as_str(), check.conclusion.as_deref()),
        ("completed", Some("failure"))
    );

    let good = s.act_branch("good", BUILD_PASSES);
    s.run(2, "good", &good).await.unwrap();
    assert_eq!(s.settle(&good).await, HeadChecks::Passed);
}

#[tokio::test]
async fn stop_ends_a_running_run_and_nothing_waits_on_act() {
    let s = setup().await;
    let sha = s.act_branch(
        "slow",
        r#"{"job":"CI/slow","step":"Run wait","msg":"waiting\n","raw_output":true}
sleep 30"#,
    );
    s.run(1, "slow", &sha).await.unwrap();
    s.wait_job(&sha).await;
    let quick = Duration::from_secs(2);
    let at = tokio::time::timeout(quick, s.at_head(&sha)).await;
    assert_eq!(at.expect("AtHead waited on act"), HeadChecks::Running);
    tokio::time::timeout(quick, s.stop(1))
        .await
        .expect("Stop waited on act");
    let at = tokio::time::timeout(quick, s.at_head(&sha)).await;
    assert_eq!(at.unwrap(), HeadChecks::Stopped);
    let jobs = s.jobs(&sha).await;
    assert_eq!(job(&jobs, "CI/slow")["status"], "cancelled");
    assert_eq!(s.runs(&sha).await[0]["status"], "stopped");
}

#[tokio::test]
async fn docker_down_posts_one_notice_and_records_nothing() {
    let s = setup().await;
    let sha = s.act_branch("feature", BUILD_PASSES);
    std::fs::write(s.repo.join(".docker-down"), "").unwrap();
    for _ in 0..2 {
        let e = s.run(1, "feature", &sha).await.unwrap_err();
        assert!(e.contains("Docker is not running"), "{e}");
    }
    let notices = |s: &S| {
        s.actors
            .inbox
            .watch()
            .borrow()
            .threads
            .iter()
            .filter(|t| t.subject == DOCKER_DOWN)
            .count()
    };
    let start = Instant::now();
    while notices(&s) == 0 && start.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(notices(&s), 1);
    assert!(s.runs(&sha).await.is_empty());
    assert_eq!(s.at_head(&sha).await, HeadChecks::NotRun);
}

#[tokio::test]
async fn no_workflows_and_no_stages_are_no_workflows() {
    let s = setup().await;
    let plain = s.branch("plain", &[("b.txt", "b\n")]);
    assert_eq!(s.run(1, "plain", &plain).await.unwrap(), None);
    assert_eq!(s.at_head(&plain).await, HeadChecks::NoWorkflows);
    assert!(s.runs(&plain).await.is_empty());

    let none = s.act_branch(
        "none",
        "stderr Error: Could not find any stages to run. View the valid jobs with `act --list`. Use `act --help` to find how to filter by Job ID/Workflow/Event Name\nexit 1",
    );
    s.run(2, "none", &none).await.unwrap();
    assert_eq!(s.settle(&none).await, HeadChecks::NoWorkflows);
}

#[tokio::test]
async fn an_unsupported_job_holds_and_a_silent_skipped_job_does_not() {
    let s = setup().await;
    let mac = s.act_branch(
        "mac",
        &format!(
            "{{\"job\":\"CI/mac\",\"level\":\"info\",\"msg\":\"🚧  Skipping unsupported platform -- Try running with `-P macos-14=...`\"}}\n{BUILD_PASSES}"
        ),
    );
    s.run(1, "mac", &mac).await.unwrap();
    assert_eq!(
        s.settle(&mac).await,
        HeadChecks::Unsupported("macos-14".into())
    );
    // A job skipped by its `if:` prints nothing without -v: the build alone passes.
    let skipped = s.act_branch("skipped", BUILD_PASSES);
    s.run(2, "skipped", &skipped).await.unwrap();
    assert_eq!(s.settle(&skipped).await, HeadChecks::Passed);
}

#[tokio::test]
async fn act_gets_none_of_the_hosts_environment() {
    let s = setup().await;
    let sha = s.act_branch(
        "env",
        r#"env
pwd
base
{"job":"CI/env","step":"env","msg":"done","stepResult":"success"}
{"job":"CI/env","msg":"🏁  Job succeeded","jobResult":"success"}"#,
    );
    s.run(1, "env", &sha).await.unwrap();
    assert_eq!(s.settle(&sha).await, HeadChecks::Passed);
    let jobs = s.jobs(&sha).await;
    let log = s.log(job(&jobs, "CI/env"), None).await;
    let home = s.checks_dir().join("home");
    assert!(log.contains(&format!("HOME={}\n", home.display())), "{log}");
    assert!(log.contains(&format!("XDG_CONFIG_HOME={}\n", home.display())));
    assert!(
        log.contains("DOCKER_HOST=unix:///fake/docker.sock\n"),
        "{log}"
    );
    let host_home = std::env::var("HOME").unwrap_or_default();
    if !host_home.is_empty() {
        assert!(!log.contains(&format!("HOME={host_home}\n")), "{log}");
    }
    for marker in [
        "GITHUB_TOKEN=",
        "host-token-marker",
        "ANVIL_TEST_MARKER",
        "FAKE_DOCKER_LOG",
    ] {
        assert!(!log.contains(marker), "{marker} reached act: {log}");
    }
    let main = git(&s.repo, &["rev-parse", "main"]);
    assert!(log.contains(&format!("base={main}")), "{log}");
    let pwd = log
        .lines()
        .find_map(|l| l.strip_prefix("pwd="))
        .unwrap()
        .to_owned();
    assert!(
        Path::new(&pwd).starts_with(s.checks_dir()),
        "{pwd} is not a run's clone"
    );
}

#[tokio::test]
async fn the_clone_stands_alone_and_leaves_the_worktrees_alone() {
    let s = setup().await;
    let worktrees = git(&s.repo, &["worktree", "list", "--porcelain"]);
    let sha = s.act_branch(
        "clone",
        r#"{"job":"CI/clone","step":"Run wait","msg":"waiting\n","raw_output":true}
sleep 30"#,
    );
    let id = s.run(1, "clone", &sha).await.unwrap().unwrap();
    s.wait_job(&sha).await;
    let clone = s.checks_dir().join(id.to_string());
    assert!(clone.join(".git").is_dir(), "{}", clone.display());
    let copy = s.dir.path().join("copy");
    let cp = Command::new("cp")
        .arg("-R")
        .arg(&clone)
        .arg(&copy)
        .status()
        .unwrap();
    assert!(cp.success());
    assert_eq!(git(&copy, &["log", "-1", "--format=%H"]), sha);
    assert_eq!(
        git(&copy, &["rev-parse", "origin/main"]),
        git(&s.repo, &["rev-parse", "main"])
    );
    assert_eq!(
        git(&s.repo, &["worktree", "list", "--porcelain"]),
        worktrees
    );
    s.stop(1).await;
}

#[tokio::test]
async fn a_restart_interrupts_a_running_run_and_cleans_only_its_own() {
    let mut s = setup().await;
    let name = "CI/restart only";
    let sha = s.act_branch(
        "restart",
        &format!(
            "{{\"job\":\"{name}\",\"step\":\"Run wait\",\"msg\":\"waiting\\n\",\"raw_output\":true}}\nsleep 30"
        ),
    );
    let id = s.run(1, "restart", &sha).await.unwrap().unwrap();
    s.wait_job(&sha).await;
    let clone = s.checks_dir().join(id.to_string());
    assert!(clone.is_dir());
    let other = s.checks_dir().join("not-a-run");
    std::fs::create_dir_all(&other).unwrap();

    std::sync::Arc::get_mut(&mut s.actors.root)
        .unwrap()
        .shutdown()
        .await;
    s.actors = start(s.dir.path()).await;

    assert_eq!(s.at_head(&sha).await, HeadChecks::NotRun);
    assert_eq!(s.runs(&sha).await[0]["status"], "interrupted");
    let container = act_container(name);
    let start = Instant::now();
    let want = [
        format!("rm -f {container}"),
        format!("volume rm {container} {container}-env"),
    ];
    while !want.iter().all(|w| docker_log().contains(w.as_str())) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{want:?} not in {}",
            docker_log()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!clone.exists());
    assert!(other.is_dir(), "a folder no run recorded was removed");
}

// The wiring: Local PRs' merge gate, their heads watched, the Local forge and the PR API.

use anvil_core::pr::review_write::ReviewEvent;
use anvil_server::local::prs::{AddReview, Create, Merge};

const SLOW: &str = r#"{"job":"CI/slow","step":"Run wait","msg":"waiting\n","raw_output":true}
sleep 30"#;
const LINT_FAILS: &str = r#"{"job":"CI/lint","step":"Run lint","msg":"lint broke\n","raw_output":true}
{"job":"CI/lint","step":"Run lint","msg":"❌  Failure - Run lint","stepResult":"failure"}
{"job":"CI/lint","msg":"🏁  Job failed","jobResult":"failure"}
exit 1"#;
const MAC: &str = r#"{"job":"CI/mac","level":"info","msg":"🚧  Skipping unsupported platform -- Try running with `-P macos-14=...`"}"#;

impl S {
    /// Opens a Local PR from `head` into main, approved at its head: its number.
    async fn open(&self, head: &str) -> u64 {
        self.open_titled(head, "Feature").await
    }

    async fn open_titled(&self, head: &str, title: &str) -> u64 {
        let pr = self
            .actors
            .local_prs
            .send(Create {
                repo: self.repo(),
                head: head.into(),
                base: "main".into(),
                title: title.into(),
                body: String::new(),
            })
            .await
            .unwrap()
            .unwrap();
        self.actors
            .local_prs
            .send(AddReview {
                repo: pr.repo.clone(),
                number: pr.number,
                event: ReviewEvent::Approve,
                body: String::new(),
                comments: serde_json::json!([]),
                head_sha: git(&self.repo, &["rev-parse", head]),
            })
            .await
            .unwrap()
            .unwrap();
        pr.number
    }

    async fn merge(&self, number: u64) -> Result<String, String> {
        self.actors
            .local_prs
            .send(Merge {
                contact_merges: false,
                skip_checks: None,
                repo: self.repo(),
                number,
                head_sha: String::new(),
                title: String::new(),
                message: String::new(),
            })
            .await
            .unwrap()
            .map(|m| m.sha)
            .map_err(|e| format!("{e:?}"))
    }

    /// The head's checks once a watched run has started and ended.
    async fn ran(&self, sha: &str) -> HeadChecks {
        let start = Instant::now();
        loop {
            let c = self.at_head(sha).await;
            if !matches!(c, HeadChecks::Running | HeadChecks::NotRun)
                || start.elapsed() > Duration::from_secs(40)
            {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until `sha` has `n` runs.
    async fn runs_reach(&self, sha: &str, n: usize) {
        let start = Instant::now();
        while self.runs(sha).await.len() < n {
            assert!(
                start.elapsed() < Duration::from_secs(40),
                "{sha} never got {n} runs"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn refused(r: Result<String, String>, words: &str) {
    let e = r.expect_err("merged");
    assert!(e.contains(words), "{e} does not say {words}");
}

#[tokio::test]
async fn forge_the_merge_waits_on_the_checks_and_goes_through_once_they_pass() {
    let s = setup().await;
    let slow = s.act_branch("slow", SLOW);
    let bad = s.act_branch("bad", LINT_FAILS);
    let mac = s.act_branch("mac", &format!("{MAC}\n{BUILD_PASSES}"));
    let good = s.act_branch("good", BUILD_PASSES);
    let plain = s.branch("plain", &[("b.txt", "b\n")]);

    let n = s.open("slow").await;
    s.wait_job(&slow).await;
    refused(s.merge(n).await, "checks are still running at the head");
    s.stop(n).await;
    refused(s.merge(n).await, "checks were stopped at the head");

    let n = s.open("bad").await;
    assert_eq!(s.ran(&bad).await, HeadChecks::Failed);
    refused(s.merge(n).await, "checks failed at the head");

    let n = s.open("mac").await;
    assert_eq!(
        s.ran(&mac).await,
        HeadChecks::Unsupported("macos-14".into())
    );
    refused(s.merge(n).await, "a job needs runs-on macos-14");

    let n = s.open("good").await;
    assert_eq!(s.ran(&good).await, HeadChecks::Passed);
    s.merge(n).await.unwrap();

    let n = s.open("plain").await;
    assert_eq!(s.at_head(&plain).await, HeadChecks::NoWorkflows);
    s.merge(n).await.unwrap();
    // The stopped head was never run again.
    assert_eq!(s.runs(&slow).await.len(), 1);
}

#[tokio::test]
async fn forge_the_merge_waits_when_the_checks_could_not_run() {
    let s = setup().await;
    s.act_branch("feature", BUILD_PASSES);
    std::fs::write(s.repo.join(".docker-down"), "").unwrap();
    let n = s.open("feature").await;
    refused(s.merge(n).await, "checks have not run at the head");
}

/// ANVIL-365 fact 14, on Local: a `WIP:` PR runs no checks; taking the prefix off starts one run, and putting it on and
/// off again at the head that passed starts none.
#[tokio::test]
async fn local_checks_skip_a_wip_pr() {
    use anvil_server::local::prs::Edit;
    let s = setup().await;
    let sha = s.act_branch("feature", BUILD_PASSES);
    let n = s.open_titled("feature", "WIP: Feature").await;
    let titled = async |title: &str| {
        s.actors
            .local_prs
            .send(Edit {
                repo: s.repo(),
                number: n,
                title: Some(title.into()),
                body: None,
                base: None,
            })
            .await
            .unwrap()
            .unwrap();
    };
    // Longer than the 10 s poll.
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert!(s.runs(&sha).await.is_empty(), "a WIP PR's checks ran");
    titled("Feature").await;
    s.runs_reach(&sha, 1).await;
    assert_eq!(s.ran(&sha).await, HeadChecks::Passed);
    titled("WIP: Feature").await;
    titled("Feature").await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(s.runs(&sha).await.len(), 1);
}

#[tokio::test]
async fn forge_a_new_commit_on_the_head_starts_a_new_run() {
    let s = setup().await;
    let first = s.act_branch("feature", BUILD_PASSES);
    s.open("feature").await;
    assert_eq!(s.ran(&first).await, HeadChecks::Passed);
    git(&s.repo, &["checkout", "-q", "feature"]);
    std::fs::write(s.repo.join("c.txt"), "c\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "more"]);
    let second = git(&s.repo, &["rev-parse", "HEAD"]);
    git(&s.repo, &["checkout", "-q", "main"]);
    s.runs_reach(&second, 1).await;
    assert_eq!(s.ran(&second).await, HeadChecks::Passed);
}

#[tokio::test]
async fn forge_after_a_restart_an_interrupted_head_runs_again_and_a_stopped_one_does_not() {
    let mut s = setup().await;
    let stopped = s.act_branch("stopped", SLOW);
    let cut = s.act_branch("cut", SLOW);
    let a = s.open("stopped").await;
    s.wait_job(&stopped).await;
    s.stop(a).await;
    let b = s.open("cut").await;
    s.wait_job(&cut).await;

    std::sync::Arc::get_mut(&mut s.actors.root)
        .unwrap()
        .shutdown()
        .await;
    s.actors = start(s.dir.path()).await;

    // Both heads are in the poll that runs the interrupted one again.
    s.runs_reach(&cut, 2).await;
    assert_eq!(s.at_head(&cut).await, HeadChecks::Running);
    assert_eq!(s.runs(&stopped).await.len(), 1);
    assert_eq!(s.at_head(&stopped).await, HeadChecks::Stopped);
    s.stop(b).await;
}

#[tokio::test]
async fn forge_get_checks_and_job_log_read_a_local_pr() {
    let s = setup().await;
    let bad = s.act_branch("bad", &format!("{BUILD_PASSES}{LINT_FAILS}"));
    s.open("bad").await;
    assert_eq!(s.ran(&bad).await, HeadChecks::Failed);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&s.actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let call = |method: &str, body: Value| {
        let url = format!("{base}/api/anvil.v1.{method}");
        async move {
            let res = reqwest::Client::new()
                .post(url)
                .json(&body)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status().as_u16(), 200);
            res.json::<Value>().await.unwrap()
        }
    };
    let pr = serde_json::json!({"local": {"path": s.repo()}, "index": 1});
    let checks = call("PrService/GetChecks", serde_json::json!({ "pr": pr })).await;
    assert_eq!(checks["headSha"], bad.as_str());
    let all = checks["checks"].as_array().unwrap();
    let names: Vec<&str> = all.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 2, "{checks}");
    let lint = all.iter().find(|c| c["name"] == "CI/lint").unwrap();
    assert_eq!(lint["group"], "attention");
    let log = call(
        "PrService/GetJobLog",
        serde_json::json!({ "pr": pr, "jobId": lint["jobId"] }),
    )
    .await;
    assert!(log.to_string().contains("lint broke"), "{log}");

    // One job never runs again alone: the PR's own Run again runs them all.
    assert!(lint.get("canRerun").is_none(), "{lint}");
    let again = serde_json::json!({ "pr": pr, "jobId": lint["jobId"] });
    let (status, refused) = post(&base, "PrService/RerunCheck", again).await;
    assert_ne!(status, 200, "{refused}");
    assert_eq!(refused["message"], lint["noRerun"]);
    assert!(refused["message"].as_str().unwrap().contains("together"));
}

#[tokio::test]
async fn forge_checks_say_queued_then_stopped() {
    let s = setup().await;
    let slow = s.act_branch("slow", SLOW);
    let waits = s.act_branch("waits", BUILD_PASSES);
    let first = s.open("slow").await;
    s.wait_job(&slow).await;
    let second = s.open("waits").await;
    s.runs_reach(&waits, 1).await;
    let base = s.serve().await;
    let checks = async |number: u64| {
        let pr = serde_json::json!({"local": {"path": s.repo()}, "index": number});
        let (status, v) = post(
            &base,
            "PrService/GetChecks",
            serde_json::json!({ "pr": pr }),
        )
        .await;
        assert_eq!(status, 200, "{v}");
        v
    };
    assert_eq!(checks(first).await["runState"], "LOCAL_RUN_STATE_RUNNING");
    // The second PR's run waits behind the first's: no job yet, and the tab still learns it is queued.
    let queued = checks(second).await;
    assert_eq!(queued["headSha"], waits.as_str());
    assert!(queued["checks"].is_null(), "{queued}");
    assert_eq!(queued["runState"], "LOCAL_RUN_STATE_QUEUED", "{queued}");
    s.stop(second).await;
    let stopped = checks(second).await;
    assert_eq!(stopped["runState"], "LOCAL_RUN_STATE_STOPPED", "{stopped}");
    s.stop(first).await;
}

// The session tools: `ci_status` and `job_log` read local checks in a folder with no Forgejo origin.

#[path = "support/mod.rs"]
mod support;

#[tokio::test]
async fn tools_ci_status_and_job_log_read_a_local_only_repository() {
    fakes();
    let a = support::goals::setup().await;
    let work = a.work.path();
    git(work, &["init", "-q"]);
    git(work, &["config", "user.name", "T"]);
    git(work, &["config", "user.email", "t@example.com"]);
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git(work, &["add", "."]);
    git(work, &["commit", "-qm", "base"]);
    git(work, &["branch", "-M", "main"]);
    git(work, &["checkout", "-qb", "bad"]);
    for (path, body) in [
        WORKFLOW,
        (".fake-act", &format!("{BUILD_PASSES}{LINT_FAILS}")),
    ] {
        let p = work.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    git(work, &["add", "."]);
    git(work, &["commit", "-qm", "bad"]);
    let head = git(work, &["rev-parse", "HEAD"]);
    a.ok(
        "LocalService/CreateLocalPr",
        serde_json::json!({"path": work, "head": "bad", "base": "main", "title": "Feature"}),
    )
    .await;
    let session = support::goals::start(&a, work, "repo").await;
    let (socket, token) = (a.socket(), a.token());
    let tool = |name: &str, args: Value| {
        let (socket, token, session, name) = (
            socket.clone(),
            token.clone(),
            session.clone(),
            name.to_owned(),
        );
        async move { support::goals::mcp(&socket, &token, &session, &name, args).await }
    };

    // The folder's HEAD, then its Local PR by number: the run's jobs once it has finished.
    let start = Instant::now();
    let status = loop {
        let r = tool("ci_status", serde_json::json!({ "wait": true })).await;
        if r.contains("CI/lint") && !r.contains("Running") {
            break r;
        }
        assert!(start.elapsed() < Duration::from_secs(40), "{r}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(status.starts_with(&format!("head {head}")), "{status}");
    let by_pr = tool("ci_status", serde_json::json!({ "pr": 1 })).await;
    assert!(
        by_pr.contains("CI/lint") && by_pr.contains("CI/build"),
        "{by_pr}"
    );
    let job: i64 = status
        .lines()
        .find(|l| l.contains("CI/lint"))
        .and_then(|l| l.rsplit("(job ").next())
        .and_then(|j| j.trim_end_matches(')').parse().ok())
        .unwrap_or_else(|| panic!("no lint job id in {status}"));
    let log = tool("job_log", serde_json::json!({ "job": job, "pr": 1 })).await;
    assert!(log.contains("lint broke"), "{log}");
}

/// A folder with no Forgejo origin, Anvil on it, and a session's id: `main` and a branch per `(name, act script)`.
async fn local_only(branches: &[(&str, &str)]) -> (support::goals::Anvil, String) {
    fakes();
    let a = support::goals::setup().await;
    let work = a.work.path();
    git(work, &["init", "-q"]);
    git(work, &["config", "user.name", "T"]);
    git(work, &["config", "user.email", "t@example.com"]);
    git(work, &["commit", "-q", "--allow-empty", "-m", "base"]);
    for (name, script) in branches {
        git(work, &["checkout", "-qb", name, "main"]);
        for (path, body) in [WORKFLOW, (".fake-act", script)] {
            let p = work.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        git(work, &["add", "."]);
        git(work, &["commit", "-qm", name]);
    }
    git(work, &["checkout", "-q", "main"]);
    let session = support::goals::start(&a, work, "repo").await;
    (a, session)
}

/// Opens a Local PR from `head`.
async fn open_pr(a: &support::goals::Anvil, head: &str) {
    a.ok(
        "LocalService/CreateLocalPr",
        serde_json::json!({"path": a.work.path(), "head": head, "base": "main", "title": head}),
    )
    .await;
}

/// Waits until PR `number`'s newest run is in `state`.
async fn run_is(a: &support::goals::Anvil, number: u64, state: &str) {
    let start = Instant::now();
    loop {
        let pr = serde_json::json!({"local": {"path": a.work.path()}, "index": number});
        let v = a
            .ok("PrService/GetChecks", serde_json::json!({ "pr": pr }))
            .await;
        if v["runState"] == state {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(40), "{state}: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The run ahead outlasts the 20 s `ci_status` gives a run to be listed: the queued one is still waited for.
#[tokio::test]
async fn tools_ci_status_waits_for_a_queued_run() {
    let slow = SLOW.replace("sleep 30", "sleep 45");
    let (a, session) = local_only(&[("slow", &slow), ("waits", BUILD_PASSES)]).await;
    open_pr(&a, "slow").await;
    run_is(&a, 1, "LOCAL_RUN_STATE_RUNNING").await;
    open_pr(&a, "waits").await;
    run_is(&a, 2, "LOCAL_RUN_STATE_QUEUED").await;

    let args = serde_json::json!({ "pr": 2, "wait": true });
    let r = a.tool(&session, "ci_status", args).await.unwrap();
    assert!(r.starts_with("head ") && r.contains("CI/build"), "{r}");
    assert!(!r.contains("Running"), "{r}");
}

/// The jobs of an earlier run at the same commit don't end the wait while the new run is queued.
#[tokio::test]
async fn tools_ci_status_waits_for_a_queued_rerun() {
    let (a, session) = local_only(&[("again", BUILD_PASSES), ("slow", SLOW)]).await;
    let status = |args: Value| a.tool(&session, "ci_status", args);
    open_pr(&a, "again").await;
    run_is(&a, 1, "LOCAL_RUN_STATE_FINISHED").await;
    let before = status(serde_json::json!({ "pr": 1 })).await.unwrap();
    assert!(before.contains("CI/build"), "{before}");
    open_pr(&a, "slow").await;
    run_is(&a, 2, "LOCAL_RUN_STATE_RUNNING").await;
    let at = |n: u64| serde_json::json!({"path": a.work.path(), "number": n});
    a.ok("LocalService/RunLocalChecks", at(1)).await;
    run_is(&a, 1, "LOCAL_RUN_STATE_QUEUED").await;

    let mut wait = status(serde_json::json!({ "pr": 1, "wait": true }));
    // Longer than the 5 s between two reads.
    if let Ok(r) = tokio::time::timeout(Duration::from_secs(8), &mut wait).await {
        panic!("answered while the new run was queued: {r:?}");
    }
    a.ok("LocalService/StopLocalChecks", at(2)).await;
    let after = wait.await.unwrap();
    assert!(after.contains("CI/build"), "{after}");
    assert_ne!(after, before, "the earlier run's jobs");
}

#[tokio::test]
async fn api_run_then_stop_through_local_service() {
    let s = setup().await;
    let sha = s.act_branch("slow", SLOW);
    let n = s.open("slow").await;
    s.wait_job(&sha).await;
    s.stop(n).await;
    assert_eq!(s.runs(&sha).await.len(), 1);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&s.actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let call = |method: &str, body: Value| {
        let url = format!("{base}/api/anvil.v1.LocalService/{method}");
        async move {
            let res = reqwest::Client::new()
                .post(url)
                .json(&body)
                .send()
                .await
                .unwrap();
            (res.status().as_u16(), res.json::<Value>().await.unwrap())
        }
    };
    let at = serde_json::json!({"path": s.repo(), "number": n});

    // Run: the stopped head runs again, at once.
    let (status, v) = call("RunLocalChecks", at.clone()).await;
    assert_eq!((status, v["ran"].as_bool()), (200, Some(true)), "{v}");
    s.runs_reach(&sha, 2).await;
    assert_eq!(s.at_head(&sha).await, HeadChecks::Running);
    // Stop: it ends as stopped, without waiting on act.
    let (status, _) = call("StopLocalChecks", at.clone()).await;
    assert_eq!(status, 200);
    assert_eq!(s.at_head(&sha).await, HeadChecks::Stopped);

    // Docker down: refused in words, nothing recorded.
    std::fs::write(s.repo.join(".docker-down"), "").unwrap();
    let (status, v) = call("RunLocalChecks", at).await;
    assert_ne!(status, 200);
    assert!(
        v["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Docker is not running"),
        "{v}"
    );
    assert_eq!(s.runs(&sha).await.len(), 2);
}

#[tokio::test]
async fn a_step_name_repeated_in_a_job_is_two_steps() {
    let s = setup().await;
    let sha = s.act_branch(
        "twice",
        r#"{"job":"CI/build","step":"Run make","msg":"first\n","raw_output":true}
{"job":"CI/build","step":"Run make","msg":"✅  Success - Run make","stepResult":"success"}
{"job":"CI/build","step":"Run make","msg":"second\n","raw_output":true}
{"job":"CI/build","step":"Run make","msg":"❌  Failure - Run make","stepResult":"failure"}
{"job":"CI/build","msg":"🏁  Job failed","jobResult":"failure"}"#,
    );
    s.run(1, "twice", &sha).await.unwrap();
    assert_eq!(s.settle(&sha).await, HeadChecks::Failed);
    let jobs = s.jobs(&sha).await;
    let build = job(&jobs, "CI/build");
    let steps: Vec<(&str, &str)> = build["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["status"].as_str().unwrap()))
        .collect();
    assert_eq!(steps, [("Run make", "success"), ("Run make", "failure")]);
    let (first, second) = (s.log(build, Some(0)).await, s.log(build, Some(1)).await);
    assert!(
        first.contains("first") && !first.contains("second"),
        "{first}"
    );
    assert!(
        second.contains("second") && !second.contains("first"),
        "{second}"
    );
}

#[tokio::test]
async fn forge_a_failed_poll_does_not_stop_the_watch() {
    let s = setup().await;
    let sha = s.act_branch("good", BUILD_PASSES);
    let db =
        sqlx::SqlitePool::connect(&format!("sqlite://{}", s.dir.path().join("a.db").display()))
            .await
            .unwrap();
    let rename = |from: &'static str, to: &'static str| {
        let db = db.clone();
        async move {
            sqlx::query(&format!("ALTER TABLE {from} RENAME TO {to}"))
                .execute(&db)
                .await
                .unwrap();
        }
    };
    // The PR's first poll reads a table that is not there.
    rename("local_check_runs", "held_runs").await;
    s.open("good").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    rename("held_runs", "local_check_runs").await;
    // The next tick polls again and runs it.
    s.runs_reach(&sha, 1).await;
    assert_eq!(s.ran(&sha).await, HeadChecks::Passed);
}

#[tokio::test]
async fn forge_closing_and_reopening_runs_the_head_again() {
    use anvil_core::local::pr::LocalPrState;
    use anvil_server::local::prs::SetState;
    let s = setup().await;
    let sha = s.act_branch("slow", SLOW);
    let n = s.open("slow").await;
    s.wait_job(&sha).await;
    for state in [LocalPrState::Closed, LocalPrState::Open] {
        s.actors
            .local_prs
            .send(SetState {
                repo: s.repo(),
                number: n,
                state,
            })
            .await
            .unwrap()
            .unwrap();
    }
    // Closing cut the run short; the reader never stopped it, so the reopened head runs again.
    s.runs_reach(&sha, 2).await;
    assert_eq!(s.runs(&sha).await[1]["status"], "interrupted");
    s.stop(n).await;
}

/// Calls `Service/Method` on Anvil's API: the status and the JSON answer.
async fn post(base: &str, method: &str, body: Value) -> (u16, Value) {
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.{method}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.json::<Value>().await.unwrap())
}

/// Runs the folder's working tree through the API: `ran`.
async fn run_folder(base: &str, s: &S) -> bool {
    let at = serde_json::json!({"path": s.repo(), "number": 0});
    let (status, v) = post(base, "LocalService/RunLocalChecks", at).await;
    assert_eq!(status, 200, "{v}");
    v["ran"].as_bool().unwrap_or(false)
}

/// Every file under `dir` but `.git`, with its bytes.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.file_name().unwrap() == ".git" {
            continue;
        }
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.push((p.clone(), std::fs::read(&p).unwrap()));
        }
    }
    out.sort();
    out
}

#[tokio::test]
async fn local_changes_run_runs_the_working_tree() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    // The fake act reads `.fake-act` from the run's clone: untracked here, so only the snapshot carries it.
    std::fs::write(s.repo.join(".fake-act"), BUILD_PASSES).unwrap();
    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);

    let (sha, stale) = s.latest().await.expect("a run of the folder");
    assert!(!stale);
    assert_eq!(s.settle(&sha).await, HeadChecks::Passed);
    assert_eq!(job(&s.jobs(&sha).await, "CI/build")["status"], "success");
    // A commit on HEAD that no ref names.
    assert_eq!(
        git(&s.repo, &["rev-parse", &format!("{sha}^")]),
        git(&s.repo, &["rev-parse", "HEAD"])
    );
    assert!(git(&s.repo, &["for-each-ref", "--contains", &sha]).is_empty());
}

#[tokio::test]
async fn local_changes_leaves_the_folder_untouched() {
    let s = setup().await;
    s.commit(&[WORKFLOW, ("b.txt", "b\n"), (".gitignore", "*.log\n")]);
    // A stash entry, a staged change, an unstaged change, an ignored file, and the untracked act script.
    std::fs::write(s.repo.join("a.txt"), "stashed\n").unwrap();
    git(&s.repo, &["stash", "-q"]);
    std::fs::write(s.repo.join("a.txt"), "staged\n").unwrap();
    git(&s.repo, &["add", "a.txt"]);
    std::fs::write(s.repo.join("b.txt"), "unstaged\n").unwrap();
    std::fs::write(s.repo.join("x.log"), "ignored\n").unwrap();
    let script = BUILD_PASSES.replace("built it", "untracked says hi");
    std::fs::write(s.repo.join(".fake-act"), &script).unwrap();
    let state = |s: &S| {
        let g = |args: &[&str]| git(&s.repo, args);
        (
            g(&["for-each-ref"]),
            g(&["stash", "list"]),
            g(&["diff", "--cached"]),
            g(&["ls-files", "-s"]),
            g(&["status", "--porcelain"]),
            files(&s.repo),
        )
    };
    let before = state(&s);

    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (sha, _) = s.latest().await.unwrap();
    assert_eq!(s.settle(&sha).await, HeadChecks::Passed);
    let build = job(&s.jobs(&sha).await, "CI/build").clone();
    assert!(s.log(&build, None).await.contains("untracked says hi"));

    assert_eq!(state(&s), before);
    let tree = git(&s.repo, &["ls-tree", "-r", "--name-only", &sha]);
    let names: Vec<&str> = tree.lines().collect();
    assert!(names.contains(&".fake-act"), "{names:?}");
    assert!(!names.contains(&"x.log"), "{names:?}");
    assert_eq!(git(&s.repo, &["show", &format!("{sha}:a.txt")]), "staged");
    assert_eq!(git(&s.repo, &["show", &format!("{sha}:b.txt")]), "unstaged");
    // No temporary index is left behind.
    let left = std::fs::read_dir(s.checks_dir().join("snapshots")).map_or(0, |d| d.count());
    assert_eq!(left, 0);
}

/// The folder's checks, as the Checks tab of Local changes reads them.
async fn folder_checks(base: &str, s: &S) -> Value {
    let pr = serde_json::json!({"local": {"path": s.repo()}, "index": 0});
    let (status, v) = post(base, "PrService/GetChecks", serde_json::json!({ "pr": pr })).await;
    assert_eq!(status, 200, "{v}");
    v
}

/// The snapshot, for a run and for the stale check, runs nothing a nested repository's own config names, and records that
/// repository's current commit.
#[tokio::test]
async fn local_changes_run_nothing_from_a_nested_repository() {
    let s = setup().await;
    let (sub, swapped) = (s.repo.join("sub"), s.dir.path().join("swapped"));
    std::fs::create_dir(&sub).unwrap();
    git(&sub, &["init", "-q"]);
    let commit = |name: &str| {
        std::fs::write(sub.join(name), "x\n").unwrap();
        git(&sub, &["add", "."]);
        let me = ["-c", "user.name=N", "-c", "user.email=n@example.com"];
        git(&sub, &[&me[..], &["commit", "-qm", name]].concat());
    };
    std::fs::write(sub.join(".gitattributes"), "* filter=x\n").unwrap();
    commit("f");
    s.commit(&[WORKFLOW]);
    std::fs::write(s.repo.join(".fake-act"), BUILD_PASSES).unwrap();
    let clean = format!("touch '{}'; cat", swapped.display());
    git(&sub, &["config", "filter.x.clean", &clean]);
    std::fs::write(sub.join("f"), "changed\n").unwrap();

    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (sha, _) = s.latest().await.unwrap();
    s.settle(&sha).await;
    assert!(!swapped.exists(), "the run's snapshot ran the program");
    let checks = folder_checks(&base, &s).await;
    assert!(!swapped.exists(), "the stale check ran the program");
    assert!(!checks["stale"].as_bool().unwrap_or(false), "{checks}");

    // A new commit there is a change here.
    commit("g");
    let _ = std::fs::remove_file(&swapped);
    let checks = folder_checks(&base, &s).await;
    assert_eq!(checks["stale"], true, "{checks}");
    assert!(run_folder(&base, &s).await);
    let (sha, _) = s.latest().await.unwrap();
    s.settle(&sha).await;
    assert!(!swapped.exists(), "the second run ran the program");
    assert_eq!(
        git(&s.repo, &["rev-parse", &format!("{sha}:sub")]),
        git(&sub, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn local_changes_reads_the_latest_run_and_marks_it_stale() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    std::fs::write(s.repo.join(".fake-act"), BUILD_PASSES).unwrap();
    let base = s.serve().await;
    // No run yet: nothing to show, not an error.
    let none = folder_checks(&base, &s).await;
    assert!(
        none["checks"].as_array().is_none_or(Vec::is_empty),
        "{none}"
    );

    assert!(run_folder(&base, &s).await);
    let (sha, _) = s.latest().await.unwrap();
    s.settle(&sha).await;
    let checks = folder_checks(&base, &s).await;
    assert_eq!(checks["headSha"], sha.as_str(), "{checks}");
    assert!(!checks["stale"].as_bool().unwrap_or(false), "{checks}");
    let build = checks["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "CI/build")
        .unwrap_or_else(|| panic!("{checks}"))
        .clone();
    let pr = serde_json::json!({"local": {"path": s.repo()}, "index": 0});
    let (status, log) = post(
        &base,
        "PrService/GetJobLog",
        serde_json::json!({ "pr": pr, "jobId": build["jobId"] }),
    )
    .await;
    assert_eq!(status, 200, "{log}");
    assert!(log.to_string().contains("built it"), "{log}");

    // The files change: the same run, marked stale, and reading it writes nothing to the repository's objects.
    let objects = git(&s.repo, &["count-objects", "-v"]);
    std::fs::write(s.repo.join("a.txt"), "changed\n").unwrap();
    std::fs::write(s.repo.join("new.txt"), "new\n").unwrap();
    let after = folder_checks(&base, &s).await;
    assert_eq!(after["headSha"], sha.as_str(), "{after}");
    assert_eq!(after["stale"], true, "{after}");
    folder_checks(&base, &s).await;
    assert_eq!(git(&s.repo, &["count-objects", "-v"]), objects);
    let left = std::fs::read_dir(s.checks_dir().join("snapshots")).map_or(0, |d| d.count());
    assert_eq!(left, 0);
}

#[tokio::test]
async fn local_changes_nothing_runs_without_run() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    std::fs::write(s.repo.join(".fake-act"), BUILD_PASSES).unwrap();
    let base = s.serve().await;
    folder_checks(&base, &s).await;
    std::fs::write(s.repo.join("a.txt"), "changed\n").unwrap();
    // Past the watcher's 10 s poll: still no run, by reading or by the change.
    tokio::time::sleep(Duration::from_secs(11)).await;
    let checks = folder_checks(&base, &s).await;
    assert!(
        checks["checks"].as_array().is_none_or(Vec::is_empty),
        "{checks}"
    );
    assert_eq!(s.latest().await, None);
}

#[tokio::test]
async fn local_changes_stop_leaves_the_run_stopped() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    std::fs::write(s.repo.join(".fake-act"), SLOW).unwrap();
    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (sha, _) = s.latest().await.unwrap();
    s.wait_job(&sha).await;
    let at = serde_json::json!({"path": s.repo(), "number": 0});
    let stop = post(&base, "LocalService/StopLocalChecks", at);
    let (status, v) = tokio::time::timeout(Duration::from_secs(2), stop)
        .await
        .expect("Stop waited on act");
    assert_eq!(status, 200, "{v}");
    assert_eq!(s.at_head(&sha).await, HeadChecks::Stopped);
    assert_eq!(job(&s.jobs(&sha).await, "CI/slow")["status"], "cancelled");
    assert_eq!(s.runs(&sha).await[0]["status"], "stopped");
}

#[tokio::test]
async fn local_changes_without_workflows_has_nothing_to_run() {
    let s = setup().await;
    std::fs::write(s.repo.join(".fake-act"), BUILD_PASSES).unwrap();
    let base = s.serve().await;
    let objects = git(&s.repo, &["count-objects", "-v"]);
    assert!(!run_folder(&base, &s).await);
    assert_eq!(s.latest().await, None);
    // Nothing to run writes nothing to the repository.
    assert_eq!(git(&s.repo, &["count-objects", "-v"]), objects);
}

#[tokio::test]
async fn local_changes_docker_down_is_refused_like_a_local_pr() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    std::fs::write(s.repo.join(".fake-act"), BUILD_PASSES).unwrap();
    std::fs::write(s.repo.join(".docker-down"), "").unwrap();
    let base = s.serve().await;
    let objects = git(&s.repo, &["count-objects", "-v"]);
    let at = serde_json::json!({"path": s.repo(), "number": 0});
    let (status, v) = post(&base, "LocalService/RunLocalChecks", at).await;
    assert_ne!(status, 200);
    assert_eq!(git(&s.repo, &["count-objects", "-v"]), objects);
    // The inbox notice fits a folder too: no PR's Checks tab to go back to.
    let start = Instant::now();
    let body = loop {
        let threads = s.actors.inbox.watch().borrow().threads.clone();
        if let Some(t) = threads.iter().find(|t| t.subject == DOCKER_DOWN) {
            break t.messages[0].body.clone();
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no notice");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(!body.contains("the PR's Checks tab"), "{body}");
    // The Local PR's refusal, word for word.
    let said = v["message"].as_str().unwrap_or_default();
    assert!(
        said.starts_with("Local checks can't run: Docker is not running or act is missing."),
        "{v}"
    );
    assert_eq!(s.latest().await, None);
}

#[tokio::test]
async fn local_changes_two_worktrees_keep_their_own_runs() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    let other = s.dir.path().join("other");
    git(
        &s.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            other.to_str().unwrap(),
        ],
    );
    std::fs::write(s.repo.join(".fake-act"), SLOW).unwrap();
    std::fs::write(other.join(".fake-act"), BUILD_PASSES).unwrap();
    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (slow, _) = s.latest().await.unwrap();
    s.wait_job(&slow).await;
    // The other worktree's run and its Stop leave the main checkout's run going.
    let at = serde_json::json!({"path": other.to_str().unwrap(), "number": 0});
    let (status, v) = post(&base, "LocalService/RunLocalChecks", at.clone()).await;
    assert_eq!((status, v["ran"].as_bool()), (200, Some(true)), "{v}");
    let (status, _) = post(&base, "LocalService/StopLocalChecks", at).await;
    assert_eq!(status, 200);
    assert_eq!(s.at_head(&slow).await, HeadChecks::Running);
    let theirs = s
        .actors
        .local_checks
        .send(Latest {
            repo: s.repo(),
            folder: other.to_str().unwrap().to_owned(),
        })
        .await
        .unwrap()
        .unwrap()
        .run
        .unwrap();
    assert_ne!(theirs.sha, slow);
    // Theirs was queued behind the running one: stopped all the same.
    assert_eq!(s.runs(&theirs.sha).await[0]["status"], "stopped");
    s.stop_folder().await;
    assert_eq!(s.at_head(&slow).await, HeadChecks::Stopped);
}

#[tokio::test]
async fn local_changes_checks_say_queued_then_stopped() {
    let s = setup().await;
    s.commit(&[WORKFLOW]);
    let other = s.dir.path().join("other");
    git(
        &s.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            other.to_str().unwrap(),
        ],
    );
    std::fs::write(s.repo.join(".fake-act"), SLOW).unwrap();
    std::fs::write(other.join(".fake-act"), BUILD_PASSES).unwrap();
    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (slow, _) = s.latest().await.unwrap();
    s.wait_job(&slow).await;
    assert_eq!(
        folder_checks(&base, &s).await["runState"],
        "LOCAL_RUN_STATE_RUNNING"
    );

    // The other folder's run waits behind it: no job yet, and the tab still learns it is queued.
    let at = serde_json::json!({"path": other.to_str().unwrap(), "number": 0});
    let (status, v) = post(&base, "LocalService/RunLocalChecks", at.clone()).await;
    assert_eq!((status, v["ran"].as_bool()), (200, Some(true)), "{v}");
    let theirs = |base: String| {
        let pr = serde_json::json!({"local": {"path": other.to_str().unwrap()}, "index": 0});
        async move {
            post(
                &base,
                "PrService/GetChecks",
                serde_json::json!({ "pr": pr }),
            )
            .await
            .1
        }
    };
    let queued = theirs(base.clone()).await;
    assert_eq!(queued["runState"], "LOCAL_RUN_STATE_QUEUED", "{queued}");
    let (status, _) = post(&base, "LocalService/StopLocalChecks", at).await;
    assert_eq!(status, 200);
    let stopped = theirs(base.clone()).await;
    assert_eq!(stopped["runState"], "LOCAL_RUN_STATE_STOPPED", "{stopped}");
    s.stop_folder().await;
    assert_eq!(
        folder_checks(&base, &s).await["runState"],
        "LOCAL_RUN_STATE_STOPPED"
    );
}

#[tokio::test]
async fn local_changes_a_restart_reads_back_as_interrupted() {
    let mut s = setup().await;
    s.commit(&[WORKFLOW]);
    std::fs::write(s.repo.join(".fake-act"), SLOW).unwrap();
    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (sha, _) = s.latest().await.unwrap();
    s.wait_job(&sha).await;

    std::sync::Arc::get_mut(&mut s.actors.root)
        .unwrap()
        .shutdown()
        .await;
    s.actors = start(s.dir.path()).await;
    let base = s.serve().await;
    let checks = folder_checks(&base, &s).await;
    assert_eq!(
        checks["runState"], "LOCAL_RUN_STATE_INTERRUPTED",
        "{checks}"
    );
}

/// The notice that Docker is down closes once local checks reach it again.
#[tokio::test]
async fn settled_when_local_checks_reach_docker() {
    let s = setup().await;
    let sha = s.act_branch("a", BUILD_PASSES);
    let closed = async |want: bool| {
        let mut inbox = s.actors.inbox.watch();
        let there = inbox.wait_for(|i| {
            i.threads
                .iter()
                .any(|t| t.subject == DOCKER_DOWN && t.closed == want)
        });
        tokio::time::timeout(Duration::from_secs(10), there)
            .await
            .unwrap_or_else(|_| panic!("the notice never had closed = {want}"))
            .unwrap();
    };
    std::fs::write(s.repo.join(".docker-down"), "").unwrap();
    s.run(1, "a", &sha).await.unwrap_err();
    closed(false).await;
    std::fs::remove_file(s.repo.join(".docker-down")).unwrap();
    s.run(1, "a", &sha).await.unwrap();
    closed(true).await;
}

// Saved commands: what runs when a commit has no workflow files.

fn command(name: &str, command: &str) -> CheckCommand {
    CheckCommand {
        name: name.into(),
        command: command.into(),
    }
}

impl S {
    async fn setup_at(&self, sha: &str) -> Setup {
        let (repo, sha) = (self.repo(), sha.to_owned());
        let at = SetupAt { repo, sha };
        self.actors.local_checks.send(at).await.unwrap().unwrap()
    }

    async fn replace(&self, was: &[CheckCommand], now: &[CheckCommand]) -> Result<(), String> {
        self.actors
            .local_checks
            .send(SaveCommands {
                repo: self.repo(),
                was: was.to_vec(),
                commands: now.to_vec(),
            })
            .await
            .unwrap()
            .map_err(|e| format!("{e:?}"))
    }

    /// Saves these commands over whatever is saved.
    async fn save(&self, commands: &[CheckCommand]) {
        let was = self.setup_at("main").await.commands;
        self.replace(&was, commands).await.unwrap();
    }

    /// Runs a new branch with these files as PR `number`: its head, its checks once over and its one job.
    async fn run_branch(
        &self,
        number: u64,
        name: &str,
        files: &[(&str, &str)],
    ) -> (HeadChecks, Value) {
        let sha = self.branch(name, files);
        assert!(self.run(number, name, &sha).await.unwrap().is_some());
        let checks = self.settle(&sha).await;
        let jobs = self.jobs(&sha).await;
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        (checks, job(&jobs, COMMANDS_JOB).clone())
    }
}

/// A job's steps: their names and states.
fn steps(job: &Value) -> Vec<(&str, &str)> {
    job["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["status"].as_str().unwrap()))
        .collect()
}

#[tokio::test]
async fn commands_are_kept_in_order_and_a_stale_edit_is_refused() {
    let s = setup().await;
    let (tests, lint) = (command("Tests", "just test"), command("Lint", "make lint"));
    let first = [tests.clone(), lint.clone()];
    s.replace(&[], &first).await.unwrap();
    assert_eq!(s.setup_at("main").await.commands, first);
    let moved = [lint.clone(), tests.clone()];
    s.replace(&first, &moved).await.unwrap();

    // Another page still has the first order.
    let e = s.replace(&first, &[]).await.unwrap_err();
    assert!(e.contains("changed somewhere else"), "{e}");
    for (bad, why) in [
        (command(" ", "x"), "needs a name"),
        (command("Lint", "x"), "Two commands"),
        (command("a", " "), "needs a command line"),
        (command("a\nb", "x"), "one line"),
    ] {
        let now = [lint.clone(), bad];
        let e = s.replace(&moved, &now).await.unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    // A restarted Anvil reads them again, in their order; another repository has none.
    let again = start(s.dir.path()).await;
    let read = async |repo: String| {
        let sha = "main".into();
        let at = SetupAt { repo, sha };
        again.local_checks.send(at).await.unwrap().unwrap()
    };
    assert_eq!(read(s.repo()).await.commands, moved);
    assert_eq!(read("/elsewhere".into()).await.commands, []);
    assert_eq!(git(&s.repo, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn commands_run_in_order_when_there_are_no_workflows() {
    let s = setup().await;
    s.save(&[
        command("One", "echo first > made.txt; echo '${{ typed }}'"),
        command("Two", "cat made.txt a.txt; false"),
        command("Three", "echo never"),
    ])
    .await;
    // A PR's new head runs by itself.
    let sha = s.branch("feature", &[("b.txt", "b\n")]);
    s.open("feature").await;
    s.runs_reach(&sha, 1).await;
    assert_eq!(s.settle(&sha).await, HeadChecks::Failed);
    let jobs = s.jobs(&sha).await;
    let ran = job(&jobs, COMMANDS_JOB);
    let want = [
        ("Set up job", "success"),
        ("Check out", "success"),
        ("One", "success"),
        ("Two", "failure"),
    ];
    assert_eq!(steps(ran), want);
    assert!(s.log(ran, Some(2)).await.contains("${{ typed }}"));
    assert!(s.log(ran, Some(3)).await.contains("first\na\n"));

    // So does its next commit. A command saved while a run waits counts from the next run.
    s.save(&[command("Slow", "sleep 2")]).await;
    let other = s.branch("other", &[("c.txt", "c\n")]);
    s.run(7, "other", &other).await.unwrap();
    git(&s.repo, &["checkout", "-q", "feature"]);
    s.commit(&[("b.txt", "bb\n")]);
    let next = git(&s.repo, &["rev-parse", "HEAD"]);
    git(&s.repo, &["checkout", "-q", "main"]);
    s.runs_reach(&next, 1).await;
    assert_eq!(s.settle(&next).await, HeadChecks::Passed);
    let waits = s.branch("waits", &[("d.txt", "d\n")]);
    s.run(7, "other", &other).await.unwrap();
    s.run(8, "waits", &waits).await.unwrap();
    s.save(&[command("New", "cat new.txt")]).await;
    assert_eq!(s.settle(&waits).await, HeadChecks::Passed);
    let jobs = s.jobs(&waits).await;
    assert_eq!(steps(&jobs[0])[2].0, "Slow");

    // A folder's working tree, its untracked files too.
    std::fs::write(s.repo.join("new.txt"), "untracked\n").unwrap();
    let base = s.serve().await;
    assert!(run_folder(&base, &s).await);
    let (sha, stale) = s.latest().await.unwrap();
    assert!(!stale);
    assert_eq!(s.settle(&sha).await, HeadChecks::Passed);
    let jobs = s.jobs(&sha).await;
    assert!(s.log(&jobs[0], None).await.contains("untracked"));
    // Nothing of a run stays behind.
    let left = |ext: &str| {
        let files = std::fs::read_dir(s.checks_dir()).unwrap();
        files
            .filter(|f| {
                let p = f.as_ref().unwrap().path();
                p.extension().is_some_and(|e| e == ext)
            })
            .count()
    };
    let start = Instant::now();
    while left("yml") + left("json") > 0 {
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    s.save(&[]).await;
    assert!(!run_folder(&base, &s).await);
}

#[tokio::test]
async fn workflow_files_win_over_commands() {
    let s = setup().await;
    let saved = [command("Tests", "echo from the command")];
    s.save(&saved).await;
    let both = s.act_branch("both", BUILD_PASSES);
    assert_eq!(s.at_head(&both).await, HeadChecks::NotRun);
    s.run(1, "both", &both).await.unwrap();
    assert_eq!(s.settle(&both).await, HeadChecks::Passed);
    let jobs = s.jobs(&both).await;
    assert_eq!(
        (jobs.len(), jobs[0]["name"].as_str()),
        (1, Some("CI/build"))
    );
    let at = s.setup_at(&both).await;
    assert_eq!(at.source, ChecksSource::Workflows(".forgejo/workflows"));
    assert_eq!(at.commands, saved);

    // Without the files the commands hold the merge, until there are none.
    let plain = s.branch("plain", &[("b.txt", "b\n")]);
    assert_eq!(s.setup_at(&plain).await.source, ChecksSource::Commands);
    assert_eq!(s.at_head(&plain).await, HeadChecks::NotRun);
    s.save(&[]).await;
    assert_eq!(s.setup_at(&plain).await.source, ChecksSource::Nothing);
    assert_eq!(s.at_head(&plain).await, HeadChecks::NoWorkflows);
}

#[tokio::test]
async fn a_failed_command_holds_the_merge_with_its_log() {
    let s = setup().await;
    s.save(&[
        command("Fine", "true"),
        command("Tests", "echo it broke; false"),
    ])
    .await;
    let bad = s.branch("bad", &[("b.txt", "b\n")]);
    let n = s.open("bad").await;
    s.runs_reach(&bad, 1).await;
    assert_eq!(s.settle(&bad).await, HeadChecks::Failed);
    refused(s.merge(n).await, "checks failed");

    s.save(&[command("Slow", "sleep 30")]).await;
    let slow = s.branch("slow", &[("c.txt", "c\n")]);
    let stopped = s.open("slow").await;
    s.wait_job(&slow).await;
    s.stop(stopped).await;
    assert_eq!(s.at_head(&slow).await, HeadChecks::Stopped);
    refused(s.merge(stopped).await, "checks were stopped");

    let anyway = Merge {
        contact_merges: false,
        skip_checks: Some("Known broken".into()),
        repo: s.repo(),
        number: n,
        head_sha: String::new(),
        title: String::new(),
        message: String::new(),
    };
    s.actors.local_prs.send(anyway).await.unwrap().unwrap();
}

/// The same through the tools agents already have.
#[tokio::test]
async fn a_failed_command_holds_the_merge_with_its_log_in_the_tools() {
    let (a, session) = local_only(&[]).await;
    let work = a.work.path();
    let saved = serde_json::json!([{"name": "Fine", "command": "true"},
                                   {"name": "Tests", "command": "echo it broke; false"}]);
    let save = serde_json::json!({"path": work, "commands": saved});
    a.ok("LocalService/SaveCheckCommands", save).await;
    git(work, &["branch", "bad", "main"]);
    git(work, &["checkout", "-q", "bad"]);
    git(work, &["commit", "-q", "--allow-empty", "-m", "bad"]);
    git(work, &["checkout", "-q", "main"]);
    open_pr(&a, "bad").await;
    run_is(&a, 1, "LOCAL_RUN_STATE_FINISHED").await;
    let args = serde_json::json!({ "pr": 1 });
    let status = a.tool(&session, "ci_status", args).await.unwrap();
    let line = status.lines().find(|l| l.contains(COMMANDS_JOB));
    let job: i64 = line
        .and_then(|l| l.rsplit("(job ").next())
        .and_then(|j| j.trim_end_matches(')').parse().ok())
        .unwrap_or_else(|| panic!("no job in {status}"));
    let args = serde_json::json!({ "job": job, "pr": 1, "step": "Tests" });
    let log = a.tool(&session, "job_log", args).await.unwrap();
    assert!(log.contains("it broke"), "{log}");
}

#[tokio::test]
async fn a_dockerfile_is_built_and_the_commands_run_in_it() {
    let s = setup().await;
    s.save(&[command("Tests", "just test || true")]).await;
    let forgejo = (".forgejo/Dockerfile", "FROM forgejo\n");
    let github = (".github/Dockerfile", "FROM github\n");
    let fine = (".fake-docker-build", "Step 1/1 : FROM\n");
    let image = checks_image(&s.repo());

    let (checks, ran) = s.run_branch(1, "both", &[forgejo, github, fine]).await;
    assert_eq!(checks, HeadChecks::Passed);
    let first = s.log(&ran, Some(0)).await;
    assert_eq!(steps(&ran)[0], ("Build the container", "success"));
    assert!(first.contains(".forgejo/Dockerfile"), "{first}");
    assert!(first.contains("Step 1/1 : FROM"), "{first}");
    let set_up = s.log(&ran, Some(1)).await;
    assert!(set_up.contains(&format!("image={image}")), "{set_up}");
    // The project's own container: Anvil installs nothing in it.
    assert!(steps(&ran).iter().all(|s| s.0 != "Install just"));

    // The next build replaces the repository's one image, which stays while another tag names it.
    let built = || {
        let id = std::fs::read_to_string(fakes().join(format!("{image}.image"))).unwrap();
        format!("sha256:{}", id.trim())
    };
    let removed = |id: &str| docker_log().lines().any(|l| l == format!("rmi {id}"));
    let shared = built();
    std::fs::write(fakes().join(format!("{shared}.tagged")), "").unwrap();
    s.run_branch(1, "again", &[forgejo, fine]).await;
    assert!(!removed(&shared), "another tag's image went");
    let own = built();
    assert_ne!(own, shared);
    let (_, ran) = s.run_branch(1, "github", &[github, fine]).await;
    let first = s.log(&ran, Some(0)).await;
    assert!(first.contains(".github/Dockerfile"), "{first}");
    let builds: Vec<String> = docker_log()
        .lines()
        .filter(|l| l.starts_with("build ") && l.contains(&image))
        .map(str::to_owned)
        .collect();
    assert_eq!(builds.len(), 3);
    let dir = s.checks_dir().display().to_string();
    for b in &builds {
        let context = b.rsplit(' ').next().unwrap();
        assert!(context.starts_with(&dir), "{b} is not the clone");
        assert!(!b.contains("--build-arg") && !b.contains("--secret"), "{b}");
    }
    assert!(removed(&own));

    // A failed build fails the job with its output, and no command runs.
    let broken = (".fake-docker-build", "no such package\nexit 1\n");
    let (checks, ran) = s.run_branch(2, "broken", &[forgejo, broken]).await;
    assert_eq!(checks, HeadChecks::Failed);
    assert_eq!(steps(&ran), [("Build the container", "failure")]);
    assert!(s.log(&ran, None).await.contains("no such package"));

    // A link could name a file on this Mac: never followed.
    let secret = s.dir.path().join("secret");
    std::fs::write(&secret, "FROM secret\n").unwrap();
    std::fs::create_dir(s.dir.path().join("linked")).unwrap();
    std::fs::write(s.dir.path().join("linked/Dockerfile"), "FROM x\n").unwrap();
    for (n, path, to) in [
        (3, ".forgejo/Dockerfile", secret.clone()),
        (4, ".forgejo", s.dir.path().join("linked")),
        (5, ".dockerignore", secret.clone()),
    ] {
        let name = format!("link{n}");
        git(&s.repo, &["checkout", "-qb", &name, "main"]);
        if path == ".dockerignore" {
            s.commit(&[forgejo]);
        } else if path != ".forgejo" {
            std::fs::create_dir_all(s.repo.join(".forgejo")).unwrap();
        }
        std::os::unix::fs::symlink(to, s.repo.join(path)).unwrap();
        git(&s.repo, &["add", "."]);
        git(&s.repo, &["commit", "-qm", "link"]);
        git(&s.repo, &["checkout", "-q", "main"]);
        let sha = git(&s.repo, &["rev-parse", &name]);
        s.run(n, &name, &sha).await.unwrap();
        assert_eq!(s.settle(&sha).await, HeadChecks::Failed, "{path}");
        let jobs = s.jobs(&sha).await;
        assert_eq!(steps(&jobs[0]), [("Build the container", "failure")]);
        let log = s.log(&jobs[0], None).await;
        assert!(log.contains("symbolic link"), "{log}");
    }

    // Stop ends a build, and the next run goes.
    let slow = (".fake-docker-build", "building\nsleep 60\n");
    let sha = s.branch("slow", &[forgejo, slow]);
    s.run(6, "slow", &sha).await.unwrap();
    s.wait_job(&sha).await;
    s.stop(6).await;
    assert_eq!(s.at_head(&sha).await, HeadChecks::Stopped);
    let (checks, _) = s.run_branch(7, "after", &[forgejo, fine]).await;
    assert_eq!(checks, HeadChecks::Passed);
}

#[tokio::test]
async fn the_standard_container_gets_just_when_a_command_uses_it() {
    let s = setup().await;
    s.save(&[command("Make", "true")]).await;
    let (checks, ran) = s.run_branch(1, "make", &[("b.txt", "b\n")]).await;
    assert_eq!(checks, HeadChecks::Passed);
    let set_up = s.log(&ran, Some(0)).await;
    assert!(set_up.contains("image=node:24-bookworm"), "{set_up}");
    let names = |j: &Value| steps(j).iter().map(|s| s.0.to_owned()).collect::<Vec<_>>();
    assert_eq!(names(&ran), ["Set up job", "Check out", "Make"]);

    s.save(&[
        command("Make", "true"),
        command("Just", "just test || true"),
    ])
    .await;
    let (_, ran) = s.run_branch(2, "just", &[("c.txt", "c\n")]).await;
    let want = ["Set up job", "Check out", "Install just", "Make", "Just"];
    assert_eq!(names(&ran), want);
    let install = s.log(&ran, Some(2)).await;
    for part in [
        "/download/1.60.0/",
        "sha256sum -c",
        "0f87f3faa0b6de4316e75e599543d9011476299702015191ad085870466125ca",
        "c8f0c3c43a4ad4061857a491dce23427f2828f24cff2ebb6dd8d8024ba79a131",
    ] {
        assert!(install.contains(part), "{part}: {install}");
    }
}

#[tokio::test]
async fn commands_and_builds_get_none_of_the_hosts_environment() {
    let s = setup().await;
    s.save(&[command("Env", "env")]).await;
    let files = [
        (".forgejo/Dockerfile", "FROM x\n"),
        (".fake-docker-build", "env\n"),
    ];
    let (checks, ran) = s.run_branch(1, "env", &files).await;
    assert_eq!(checks, HeadChecks::Passed);
    let home = s.checks_dir().join("home").display().to_string();
    let build = s.log(&ran, Some(0)).await;
    let commands = s.log(&ran, Some(3)).await;
    for log in [&build, &commands] {
        assert!(log.contains(&format!("HOME={home}\n")), "{log}");
        assert!(
            log.contains("DOCKER_HOST=unix:///fake/docker.sock\n"),
            "{log}"
        );
        for marker in ["host-token-marker", "ANVIL_TEST_MARKER", "FAKE_DOCKER_LOG"] {
            assert!(!log.contains(marker), "{marker}: {log}");
        }
    }
    assert!(
        build.contains(&format!("DOCKER_CONFIG={home}\n")),
        "{build}"
    );
    // Nothing else is set; the rest are the shell's own.
    let known = [
        "PATH",
        "HOME",
        "DOCKER_HOST",
        "DOCKER_CONFIG",
        "PWD",
        "SHLVL",
        "_",
        "OLDPWD",
    ];
    for l in build.lines().filter_map(|l| l.split_once('=')) {
        assert!(known.contains(&l.0), "{} reached the build", l.0);
    }
}

#[tokio::test]
async fn agents_have_no_tool_that_changes_commands() {
    use anvil_server::access;
    // No session lists a tool for them.
    let (a, session) = local_only(&[]).await;
    let meta = serde_json::json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                   "io.modelcontextprotocol/clientCapabilities": {} });
    let list = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list",
                                   "params": { "_meta": meta } });
    let (socket, key) = (a.socket(), a.token());
    let list = support::mcp_relay(&socket, Some(&key), &session, &list)
        .await
        .unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"ci_status"), "{names:?}");
    for n in names {
        assert!(!n.contains("command") && !n.contains("save_check"), "{n}");
    }

    // The call itself is a page's: a session's token opens nothing.
    let s = setup().await;
    let password = access::Password::new("correct horse battery".into());
    access::set_password(&s.actors.access, password, access::By::Desktop)
        .await
        .unwrap();
    let on = access::SetState(access::State::ThisMac);
    s.actors.access.send(on).await.unwrap().unwrap();
    let served = anvil_server::serve_loopback(&s.actors, "127.0.0.1:0")
        .await
        .unwrap();
    let body = serde_json::json!({"path": s.repo(),
                                  "commands": [{"name": "Tests", "command": "make"}]});
    let method = "LocalService/SaveCheckCommands";
    let token = anvil_server::local::cli_dirs::session_token(&key, &session);
    let res = reqwest::Client::new()
        .post(format!("{served}/api/anvil.v1.{method}"))
        .header("Origin", &served)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(res.status().is_client_error(), "{}", res.status());
    assert_eq!(s.setup_at("main").await.commands, []);

    // The same call from the app's own window saves, and the page reads what runs: before any run, and on a PR.
    let base = s.serve().await;
    let checks = async |index: u64| {
        let local = match index {
            0 => serde_json::json!({"path": s.repo(), "mode": "working", "base": ""}),
            _ => serde_json::json!({"path": s.repo()}),
        };
        let pr = serde_json::json!({"pr": {"local": local, "index": index}});
        let (status, v) = post(&base, "PrService/GetChecks", pr).await;
        assert_eq!(status, 200, "{v}");
        v
    };
    assert_eq!(checks(0).await["source"], "LOCAL_CHECKS_SOURCE_NOTHING");
    let (status, v) = post(&base, method, body.clone()).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = post(&base, method, body.clone()).await;
    assert_ne!(status, 200, "the same edit again is stale: {v}");
    s.branch("plain", &[("b.txt", "b\n")]);
    s.act_branch("files", BUILD_PASSES);
    let (plain, files) = (s.open("plain").await, s.open("files").await);
    for (index, source) in [
        (0, "LOCAL_CHECKS_SOURCE_COMMANDS"),
        (plain, "LOCAL_CHECKS_SOURCE_COMMANDS"),
        (files, "LOCAL_CHECKS_SOURCE_WORKFLOWS"),
    ] {
        let v = checks(index).await;
        assert_eq!(v["source"], source, "{v}");
        assert_eq!(v["commands"], body["commands"], "{v}");
    }
}
