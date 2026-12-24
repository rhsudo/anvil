//! G14: local reviews on real temporary Git repositories (as the donor's tests build them), with no Forgejo sign-in,
//! and the worktree's chat against the fake pi.
//!
//! From the donor's `tests/worktree-explanation.test.ts`: "withheld files are not in the diff…" and "the planner request
//! holds the included code and nothing of the withheld files" (`a_local_guide_sends_the_code_but_never_a_secret`); the
//! secret flags are in core `local_changes.rs`, "never a host read" in `forgejo_only_reads_refuse_a_local_review`, and
//! renames in `each_mode_lists_its_files_without_a_forgejo_sign_in`. Left out: the pinned list, its eviction and "the
//! worktree moved" (the donor's renderer cache; Anvil reads Git on each request).

use crate::support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anvil_server::ai::agent::{Agent, PiConfig};
use serde_json::{Value, json};
use support::call;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/fake-pi.mjs"
);
const MODELS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/models.json"
);

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "init.defaultBranch=main",
        ])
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

fn write(dir: &Path, path: &str, text: &str) {
    std::fs::write(dir.join(path), text).unwrap();
}

/// A secret-looking value, built at run time so no scanner flags this file.
fn secret() -> String {
    ["AK", "IA", &"Q".repeat(16)].concat()
}

/// `main` with a, b, c and old; `feature` commits an edit to a, the rename old → new and the deletion of c, then
/// stages an edit to b, leaves a second edit to a unstaged, and adds untracked u.txt and .env.
fn repo(dir: &Path) -> PathBuf {
    let r = dir.join("repo");
    std::fs::create_dir(&r).unwrap();
    git(&r, &["init", "-q"]);
    // The reader's own global ignores (`.env*` is a common one) must not change what the tests see.
    git(&r, &["config", "core.excludesFile", "/dev/null"]);
    for (p, t) in [
        ("a.txt", "a1\n"),
        ("b.txt", "b1\n"),
        ("c.txt", "c1\n"),
        ("old.txt", "same\nlines\nhere\n"),
    ] {
        write(&r, p, t);
    }
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "base"]);
    git(&r, &["checkout", "-qb", "feature"]);
    write(&r, "a.txt", "a2\n");
    git(&r, &["mv", "old.txt", "new.txt"]);
    git(&r, &["rm", "-q", "c.txt"]);
    git(&r, &["commit", "-qam", "feature work\n\nWith a body."]);
    write(&r, "b.txt", "b2\n");
    git(&r, &["add", "b.txt"]);
    write(&r, "a.txt", "a3\n");
    write(&r, "u.txt", "untracked\n");
    write(&r, ".env", &format!("KEY={}\n", secret()));
    r.canonicalize().unwrap()
}

struct Local {
    base: String,
    argv: PathBuf,
    prompts: PathBuf,
    _dir: tempfile::TempDir,
    repo: PathBuf,
}

fn fake_agent(agent: &Agent, dir: &Path) -> Agent {
    let agent_dir = dir.join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    let p = |n: &str| dir.join(n).display().to_string();
    agent.with_config(PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vec![
            ("FAKE_PI_LOG".into(), p("argv.jsonl")),
            ("FAKE_PI_PROMPTS".into(), p("prompts.jsonl")),
        ],
        timeout: Duration::from_secs(5),
    })
}

/// Anvil on `db` with the fake pi, never signed in.
async fn serve(dir: &Path, db: &Path) -> String {
    let pool = anvil_server::open_db(db).await.unwrap();
    let mut actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    actors.set_agent(fake_agent(&actors.agent, dir));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::mem::forget(actors);
    base
}

async fn setup() -> Local {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo(dir.path());
    let base = serve(dir.path(), &dir.path().join("a.db")).await;
    Local {
        base,
        argv: dir.path().join("argv.jsonl"),
        prompts: dir.path().join("prompts.jsonl"),
        repo,
        _dir: dir,
    }
}

impl Local {
    fn pr(&self, mode: &str, base: &str) -> Value {
        json!({"local": {"path": self.repo.display().to_string(), "mode": mode, "base": base}})
    }
    async fn ok(&self, method: &str, body: Value) -> Value {
        let (status, v) = call(&self.base, method, body.clone()).await;
        assert_eq!(status, 200, "{method} {body} → {v}");
        v
    }
    async fn files(&self, mode: &str, base: &str) -> Vec<String> {
        let v = self
            .ok("PrService/GetPr", json!({"pr": self.pr(mode, base)}))
            .await;
        let mut paths: Vec<String> = v["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect();
        paths.sort();
        paths
    }
}

#[tokio::test]
async fn each_mode_lists_its_files_without_a_forgejo_sign_in() {
    let l = setup().await;
    assert_eq!(
        l.files("all", "").await,
        [".env", "a.txt", "b.txt", "c.txt", "new.txt", "u.txt"]
    );
    assert_eq!(
        l.files("committed", "").await,
        ["a.txt", "c.txt", "new.txt"]
    );
    assert_eq!(
        l.files("uncommitted", "").await,
        [".env", "a.txt", "b.txt", "u.txt"]
    );
    assert_eq!(l.files("staged", "").await, ["b.txt"]);
    assert_eq!(l.files("unstaged", "").await, [".env", "a.txt", "u.txt"]);
    assert_eq!(
        l.files("last-commit", "").await,
        ["a.txt", "c.txt", "new.txt"]
    );

    let v = l
        .ok("PrService/GetPr", json!({"pr": l.pr("all", "")}))
        .await;
    assert_eq!(v["pr"]["title"], "feature vs main");
    let a = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "new.txt")
        .unwrap();
    assert_eq!(a["previousPath"], "old.txt", "a rename is found: {a}");

    // The working-tree side is read from disk, the index side from the index, the old side from the commit.
    let parts = |mode: &str| {
        l.ok(
            "PrService/GetFileParts",
            json!({"pr": l.pr(mode, ""), "path": "a.txt", "structure": true}),
        )
    };
    let text = |v: &Value| v.to_string();
    assert!(text(&parts("unstaged").await).contains("a3"));
    assert!(text(&parts("committed").await).contains("a2"));
    let staged = l
        .ok(
            "PrService/GetFileParts",
            json!({"pr": l.pr("staged", ""), "path": "b.txt", "structure": true}),
        )
        .await;
    assert!(text(&staged).contains("b2"));

    // The commits since the base, newest first.
    let c = l
        .ok("PrService/GetCommits", json!({"pr": l.pr("all", "")}))
        .await;
    let commits = c["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0]["subject"], "feature work");
    // The branch's stats (issue 65c23407): working from its first commit to its last (one commit: no time), then
    // idle since; a branch doesn't end, so no lead time.
    let states: Vec<&str> = c["stats"]["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["idle"], "one commit: its first is its last");
    assert!(c["stats"].get("leadMs").is_none(), "{}", c["stats"]);
    let sha = commits[0]["sha"].as_str().unwrap();
    let one = l
        .ok(
            "PrService/GetCommit",
            json!({"pr": l.pr("all", ""), "sha": sha}),
        )
        .await;
    assert!(one.to_string().contains("new.txt"), "{one}");

    // Viewed marks need no account: local reviews keep their own.
    let v = l
        .ok(
            "PrService/SetViewed",
            json!({"pr": l.pr("all", ""), "paths": ["b.txt"], "viewed": true}),
        )
        .await;
    assert!(v.to_string().contains("b.txt"));
    let again = l
        .ok("PrService/GetPr", json!({"pr": l.pr("uncommitted", "")}))
        .await;
    let b = again["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "b.txt")
        .unwrap();
    assert_eq!(
        b["viewed"], true,
        "the mark follows the content across modes: {b}"
    );
}

#[tokio::test]
async fn a_base_branch_or_commit_and_the_base_menu() {
    let l = setup().await;
    let head = git(&l.repo, &["rev-parse", "HEAD"]);
    // Compared with the branch's own commit: only what is not committed.
    assert_eq!(
        l.files("all", &head).await,
        [".env", "a.txt", "b.txt", "u.txt"]
    );
    assert_eq!(l.files("committed", &head).await, Vec::<String>::new());
    git(&l.repo, &["branch", "other", "main"]);
    assert_eq!(
        l.files("committed", "other").await,
        ["a.txt", "c.txt", "new.txt"]
    );
    let refused = call(
        &l.base,
        "PrService/GetPr",
        json!({"pr": l.pr("all", "--output=/tmp/x")}),
    )
    .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
    let missing = call(
        &l.base,
        "PrService/GetPr",
        json!({"pr": l.pr("all", "nope")}),
    )
    .await;
    assert!(
        missing.1["message"].as_str().unwrap().contains("nope"),
        "{}",
        missing.1
    );

    let b = l
        .ok(
            "LocalService/GetBases",
            json!({"local": l.pr("all", "")["local"]}),
        )
        .await;
    assert_eq!(b["defaultBranch"], "main");
    assert_eq!(b["subject"], "feature vs main");
    assert!(
        b["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "other")
    );
    assert_eq!(b["modes"].as_array().unwrap().len(), 6);
    assert!(
        b["commits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["subject"] == "feature work")
    );
}

#[tokio::test]
async fn the_fingerprint_moves_on_an_edit_of_an_already_modified_file() {
    let l = setup().await;
    let fp = || async {
        l.ok(
            "LocalService/GetFingerprint",
            json!({"local": l.pr("all", "")["local"]}),
        )
        .await["fingerprint"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let first = fp().await;
    assert_eq!(fp().await, first, "a plain re-read keeps it");
    write(&l.repo, "a.txt", "a4 longer\n");
    let second = fp().await;
    assert_ne!(second, first);
    // And the review follows: the new text is read.
    let v = l
        .ok(
            "PrService/GetFileParts",
            json!({"pr": l.pr("unstaged", ""), "path": "a.txt", "structure": true}),
        )
        .await;
    assert!(v.to_string().contains("a4 longer"));
}

#[tokio::test]
async fn repositories_list_their_worktrees_with_counts() {
    let l = setup().await;
    let wt = l.repo.parent().unwrap().join("repo-wt");
    git(
        &l.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    // Adding a linked worktree adds its repository.
    let added = l
        .ok(
            "LocalService/AddRepo",
            json!({"path": wt.display().to_string()}),
        )
        .await;
    assert_eq!(added["path"], l.repo.display().to_string());
    let v = l.ok("LocalService/GetLocal", json!({})).await;
    let repo = &v["repos"][0];
    assert_eq!(repo["name"], "repo");
    assert_eq!(repo["defaultBranch"], "main");
    let all: Vec<&Value> = repo["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .chain(repo["more"].as_array().into_iter().flatten())
        .collect();
    let feature = all.iter().find(|w| w["branch"] == "feature").unwrap();
    assert_eq!(feature["main"], true);
    assert_eq!(feature["ahead"], 1);
    assert_eq!(feature["uncommitted"], 4, "{feature}");
    assert_eq!(feature["label"], "repo");
    let side = all.iter().find(|w| w["branch"] == "side").unwrap();
    assert_eq!(side["label"], "repo-wt");
    assert!(side.get("uncommitted").is_none_or(|u| u == 0), "{side}");
    l.ok(
        "LocalService/RemoveRepo",
        json!({"path": l.repo.display().to_string()}),
    )
    .await;
    let v = l.ok("LocalService/GetLocal", json!({})).await;
    assert!(v["repos"].as_array().is_none_or(|r| r.is_empty()));
}

#[tokio::test]
async fn a_repository_with_no_origin_lists_no_remotes_and_its_local_default() {
    let l = setup().await;
    l.ok(
        "LocalService/AddRepo",
        json!({"path": l.repo.display().to_string()}),
    )
    .await;
    let v = l.ok("LocalService/GetLocal", json!({})).await;
    let repo = &v["repos"][0];
    assert!(
        repo.get("remotes")
            .is_none_or(|r| r.as_array().unwrap().is_empty()),
        "{repo}"
    );
    assert_eq!(repo["defaultBranch"], "main");
    assert!(
        repo.get("forgejoRepo").is_none_or(|r| r == ""),
        "PRs open on Local: {repo}"
    );
}

#[tokio::test]
async fn remotes_are_listed_without_credentials() {
    let l = setup().await;
    git(
        &l.repo,
        &["remote", "add", "origin", "https://example.invalid/o/r.git"],
    );
    git(
        &l.repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://u:sekrit@example.invalid/o/r.git",
        ],
    );
    l.ok(
        "LocalService/AddRepo",
        json!({"path": l.repo.display().to_string()}),
    )
    .await;
    let v = l.ok("LocalService/GetLocal", json!({})).await;
    let remotes = &v["repos"][0]["remotes"];
    assert_eq!(remotes[0]["name"], "origin");
    assert_eq!(remotes[0]["url"], "https://example.invalid/o/r.git");
    assert!(!v.to_string().contains("sekrit"), "{v}");
}

#[tokio::test]
async fn a_repositorys_config_never_runs_a_command() {
    let l = setup().await;
    let marker = l.repo.parent().unwrap().join("ran");
    let touch = format!("touch {}", marker.display());
    git(&l.repo, &["config", "core.fsmonitor", &touch]);
    git(&l.repo, &["config", "diff.external", &touch]);
    git(&l.repo, &["config", "diff.evil.textconv", &touch]);
    git(&l.repo, &["config", "core.hooksPath", ".hooks"]);
    write(&l.repo, ".gitattributes", "*.txt diff=evil\n");
    for mode in [
        "all",
        "committed",
        "uncommitted",
        "staged",
        "unstaged",
        "last-commit",
    ] {
        l.files(mode, "").await;
        let path = if mode == "staged" { "b.txt" } else { "a.txt" };
        l.ok(
            "PrService/GetFileParts",
            json!({"pr": l.pr(mode, ""), "path": path, "structure": true}),
        )
        .await;
    }
    l.ok(
        "LocalService/GetFingerprint",
        json!({"local": l.pr("all", "")["local"]}),
    )
    .await;
    assert!(!marker.exists(), "a repository setting ran a command");
}

#[tokio::test]
async fn forgejo_only_reads_refuse_a_local_review() {
    let l = setup().await;
    // GetThreads answers since G14b (local drafts); sending them still is not. GetChecks answers too: the folder's
    // local check runs (tests/local_checks.rs, `local_changes_*`).
    for method in [
        "PrService/SubmitReview",
        "PrService/GetSummary",
        "PrService/GetPrActions",
    ] {
        let (status, v) = call(&l.base, method, json!({"pr": l.pr("all", "")})).await;
        assert_ne!(status, 200, "{method}");
        assert_eq!(v["message"], "Not available for local reviews.", "{method}");
    }
}

fn lines(p: &Path) -> Vec<Value> {
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn the_worktrees_chat_knows_the_review_but_never_a_secret() {
    let l = setup().await;
    let ws = l.pr("all", "")["local"].clone();
    let open = l
        .ok(
            "AgentService/OpenChat",
            json!({"model": "local/fast", "workspace": ws}),
        )
        .await;
    let id = open["chatId"].as_str().unwrap().to_string();
    let ctx = &open["context"];
    assert_eq!(ctx["mode"], "All changes");
    assert_eq!(ctx["base"], "main");
    assert!(
        !ctx["files"].as_array().unwrap().iter().any(|f| f == ".env"),
        "{ctx}"
    );
    assert_eq!(ctx["leftOut"][0]["path"], ".env");
    // Once per worktree, whichever mode is open.
    let again = l
        .ok(
            "AgentService/OpenChat",
            json!({"model": "local/fast", "workspace": l.pr("staged", "")["local"]}),
        )
        .await;
    assert_eq!(again["chatId"], id.as_str());

    l.ok(
        "AgentService/Send",
        json!({"chatId": id, "text": "what changed?"}),
    )
    .await;
    let mut argv = vec![];
    for _ in 0..50 {
        argv = lines(&l.argv);
        if !argv.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let args = argv[0]["argv"].to_string();
    assert!(
        args.contains("--system-prompt") && args.contains("+a3"),
        "the diff is in the prompt: {args}"
    );
    assert!(!args.contains(&secret()), "the secret never reaches pi");
    assert!(args.contains("--no-tools"), "pi stays isolated");

    // The review moved on: the chat's key no longer matches, and Update sends the new diff as a message.
    let k = l
        .ok("AgentService/GetChatContext", json!({"workspace": ws}))
        .await;
    assert_eq!(k["chatKey"], k["context"]["key"]);
    write(&l.repo, "a.txt", "a5\n");
    let k = l
        .ok("AgentService/GetChatContext", json!({"workspace": ws}))
        .await;
    assert_ne!(k["chatKey"], k["context"]["key"]);
    l.ok(
        "AgentService/UpdateChatContext",
        json!({"chatId": id, "workspace": ws}),
    )
    .await;
    let mut prompts = vec![];
    for _ in 0..50 {
        prompts = lines(&l.prompts);
        if prompts
            .iter()
            .any(|p| p["prompt"].as_str().unwrap().contains("+a5"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let update = prompts
        .iter()
        .find(|p| p["prompt"].as_str().unwrap().contains("+a5"));
    assert!(update.is_some(), "the update reached pi: {prompts:?}");
    assert!(!update.unwrap().to_string().contains(&secret()));
    let k = l
        .ok("AgentService/GetChatContext", json!({"workspace": ws}))
        .await;
    assert_eq!(k["chatKey"], k["context"]["key"]);
}

#[tokio::test]
async fn the_worktrees_chat_reopens_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo(dir.path());
    let db = dir.path().join("a.db");
    let ws = json!({"path": repo.display().to_string(), "mode": "all"});
    let first = serve(dir.path(), &db).await;
    let (_, a) = call(
        &first,
        "AgentService/OpenChat",
        json!({"model": "local/fast", "workspace": ws}),
    )
    .await;
    let second = serve(dir.path(), &db).await;
    let (_, b) = call(
        &second,
        "AgentService/OpenChat",
        json!({"model": "local/fast", "workspace": ws}),
    )
    .await;
    assert_eq!(a["chatId"], b["chatId"]);
    assert!(a["chatId"].as_str().is_some_and(|s| !s.is_empty()));
}

#[tokio::test]
async fn a_local_guide_sends_the_code_but_never_a_secret() {
    let l = setup().await;
    l.ok(
        "GuideService/Generate",
        json!({"pr": l.pr("all", ""), "options": {"model": "local/fast", "thinking": "low"}}),
    )
    .await;
    let mut prompts = vec![];
    for _ in 0..50 {
        prompts = lines(&l.prompts);
        if !prompts.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let sent = prompts[0]["prompt"].as_str().unwrap();
    assert!(sent.contains("+a3"), "the included code is sent: {sent}");
    assert!(
        sent.contains("diff --git a/c.txt b/c.txt") && sent.contains("-c1"),
        "a deletion is sent with its removed lines"
    );
    assert!(
        !sent.contains(&secret()),
        "the secret's contents never reach pi"
    );
    assert!(!sent.contains(".env"), "nor the withheld file's name");
}

/// Plain values that no content rule knows: only the files' names give them away.
#[tokio::test]
async fn a_tracked_env_file_never_reaches_pi() {
    let l = setup().await;
    write(&l.repo, ".env", "PORT=1\n");
    let staging = "HOST=a\nPORT=1\nNAME=b\nPASSWORD=staging-pw\n";
    write(&l.repo, ".env.staging", staging);
    write(&l.repo, ".env.local", "PASSWORD=local-pw\n");
    git(&l.repo, &["add", "."]);
    git(&l.repo, &["commit", "-qm", "track the env files"]);
    write(&l.repo, ".env", "PORT=1\nPASSWORD=added-pw\n");
    git(&l.repo, &["mv", ".env.staging", "settings.txt"]);
    write(&l.repo, "settings.txt", &format!("{staging}MORE=c\n"));
    git(&l.repo, &["rm", "-q", ".env.local"]);
    write(&l.repo, "a.txt", "a4\n");

    l.ok(
        "GuideService/Generate",
        json!({"pr": l.pr("uncommitted", ""), "options": {"model": "local/fast", "thinking": "low"}}),
    )
    .await;
    let mut prompts = vec![];
    for _ in 0..50 {
        prompts = lines(&l.prompts);
        if !prompts.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let sent = prompts[0]["prompt"].as_str().unwrap();
    assert!(sent.contains("+a4"), "the included code is sent: {sent}");
    for value in ["added-pw", "local-pw", "staging-pw"] {
        assert!(!sent.contains(value), "{value} was sent: {sent}");
    }
}
