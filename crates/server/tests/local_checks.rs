//! Local checks (issue d91b8a40): a repository's own workflows run through act, recorded per commit and job. Its own
//! test binary: it puts a fake `act` and `docker` first on PATH for the whole process, and sets host markers
//! (`GITHUB_TOKEN`, …) act must never see.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anvil_core::local::checks::{HeadChecks, act_container};
use anvil_server::local::checks::{AtHead, DOCKER_DOWN, Jobs, Log, Run, Runs, Stop};
use serde_json::Value;

/// The fake `act`: replays its workdir's committed `.fake-act`, one line at a time. `sleep N`, `stderr TEXT` and
/// `exit N` do what they say; `env`, `pwd` and `base` write act's environment, its working directory and
/// `origin/<base>` as job `CI/env`'s output; any other line is written as it is.
const FAKE_ACT: &str = r#"#!/usr/bin/env node
const fs = require('fs'), cp = require('child_process');
const a = process.argv.slice(2), arg = k => a[a.indexOf(k) + 1];
const dir = arg('-C'), event = JSON.parse(fs.readFileSync(arg('-e'), 'utf8'));
let script = '';
try { script = fs.readFileSync(dir + '/.fake-act', 'utf8'); } catch {}
const put = s => fs.writeSync(1, s + '\n');
const out = msg => put(JSON.stringify({ job: 'CI/env', step: 'env', msg, raw_output: true }));
(async () => {
  for (const line of script.split('\n')) {
    const [cmd, ...rest] = line.split(' '), text = rest.join(' ');
    if (!line) continue;
    else if (cmd === 'sleep') await new Promise(r => setTimeout(r, Number(text) * 1000));
    else if (cmd === 'stderr') fs.writeSync(2, text + '\n');
    else if (cmd === 'exit') process.exit(Number(text));
    else if (cmd === 'env') for (const [k, v] of Object.entries(process.env)) out(`${k}=${v}\n`);
    else if (cmd === 'pwd') out(`pwd=${process.cwd()}\n`);
    else if (cmd === 'base') out('base=' + cp.execSync(`git rev-parse origin/${event.pull_request.base.ref}`, { cwd: dir }));
    else put(line);
  }
})();
"#;

/// The fake `docker`: logs its arguments; `info` fails when `.docker-down` is in its working directory.
const FAKE_DOCKER: &str = r#"#!/bin/sh
echo "$*" >> "$FAKE_DOCKER_LOG"
case "$1" in
  info) if [ -e .docker-down ]; then echo "Cannot connect to the Docker daemon" >&2; exit 1; fi; echo 27.0 ;;
  context) echo unix:///fake/docker.sock ;;
esac
exit 0
"#;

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
            })
            .await
            .unwrap()
            .unwrap();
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
        let pr = self
            .actors
            .local_prs
            .send(Create {
                repo: self.repo(),
                head: head.into(),
                base: "main".into(),
                title: "Feature".into(),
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
