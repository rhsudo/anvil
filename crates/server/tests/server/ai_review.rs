//! G14b: the AI code review against the fake pi, on a local review (real temporary Git repositories) and on a Forgejo
//! PR (the mock Forgejo), with and without a local checkout of the PR's repository.

use crate::support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anvil_server::ai::agent::PiConfig;
use serde_json::{Value, json};
use support::*;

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

/// `main` with a.txt and b.txt; `feature` changes both in a commit.
fn repo(dir: &Path) -> PathBuf {
    let r = dir.join("repo");
    std::fs::create_dir(&r).unwrap();
    git(&r, &["init", "-q"]);
    git(&r, &["config", "core.excludesFile", "/dev/null"]);
    std::fs::write(r.join("a.txt"), "a1\n").unwrap();
    std::fs::write(r.join("b.txt"), "b1\nb2\nb3\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "base"]);
    git(&r, &["checkout", "-qb", "feature"]);
    std::fs::write(r.join("a.txt"), "a2\n").unwrap();
    std::fs::write(r.join("b.txt"), "B1\nB2\nB3\n").unwrap();
    git(&r, &["commit", "-qam", "feature work"]);
    r.canonicalize().unwrap()
}

pub(crate) struct T {
    pub(crate) a: Anvil,
    forge: Shared,
    forge_url: String,
    pub(crate) dir: tempfile::TempDir,
    repo: PathBuf,
}

/// Anvil signed in to the mock Forgejo, with pi the fake (`env` added to its environment).
pub(crate) async fn setup(env: &[(&str, String)]) -> T {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo(dir.path());
    let (forge_url, forge) = start().await;
    let agent_dir = dir.path().join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    let p = |n: &str| dir.path().join(n).display().to_string();
    let mut vars = vec![
        ("FAKE_PI_LOG".to_string(), p("argv.jsonl")),
        ("FAKE_PI_PROMPTS".to_string(), p("prompts.jsonl")),
    ];
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let config = PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vars,
        timeout: Duration::from_secs(5),
    };
    let (now, _) = clock(1_795_000_000_000);
    let a = anvil_with(&dir.path().join("a.db"), now, Some(config)).await;
    a.sign_in(&forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    T {
        a,
        forge,
        forge_url,
        dir,
        repo,
    }
}

impl T {
    pub(crate) fn local(&self) -> Value {
        json!({"local": {"path": self.repo.display().to_string(), "mode": "all", "base": ""}})
    }
    pub(crate) fn log(&self, name: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join(name))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    /// The last pi start's folder and arguments.
    fn last_start(&self) -> (String, Vec<String>) {
        let last = self.log("argv.jsonl").pop().expect("pi started");
        let argv = last["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        (last["cwd"].as_str().unwrap().to_string(), argv)
    }
    fn last_prompt(&self) -> String {
        self.log("prompts.jsonl").pop().unwrap()["prompt"]
            .as_str()
            .unwrap()
            .to_string()
    }
    async fn start(&self, pr: &Value, prompt: &str) {
        self.a
            .call(
                "AiReviewService/StartAiReview",
                json!({"pr": pr, "options": {"model": "local/fast", "prompt": prompt}}),
            )
            .await;
    }
    /// Waits for the run to end: its state with no `running`.
    pub(crate) async fn settled(&self, pr: &Value) -> Value {
        let mut rx = stream(
            &self.a.base,
            "AiReviewService/WatchAiReview",
            json!({"pr": pr}),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let v = rx.recv().await.expect("the watch stays open");
                if v.get("running").is_none() {
                    return v;
                }
            }
        })
        .await
        .expect("the review ends")
    }
    async fn drafts(&self, pr: &Value) -> Vec<Value> {
        let v = self.a.call("PrService/GetThreads", json!({"pr": pr})).await;
        v["threads"]["drafts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
}

fn place(d: &Value) -> String {
    format!(
        "{}:{}-{} {} ai={}",
        d["path"].as_str().unwrap_or(""),
        d["startLine"].as_u64().unwrap_or(0),
        d["line"].as_u64().unwrap_or(0),
        d["severity"].as_str().unwrap_or(""),
        d["ai"].as_bool().unwrap_or(false)
    )
}

#[tokio::test]
async fn a_local_review_runs_pi_in_the_worktree_and_places_every_finding_as_a_draft() {
    let t = setup(&[]).await;
    let pr = t.local();
    t.start(&pr, "standard").await;
    let s = t.settled(&pr).await;
    let r = &s["result"];
    // The verdict comes from the counts: one important finding, whatever pi said.
    assert_eq!(r["correctness"], "Issues Found", "{s}");
    assert!((r["confidence"].as_f64().unwrap() - 0.8).abs() < 1e-9);
    assert_eq!(
        (
            r["important"].as_u64(),
            r["nit"].as_u64(),
            r["preExisting"].as_u64()
        ),
        (Some(1), Some(3), Some(1))
    );
    let (cwd, argv) = t.last_start();
    assert_eq!(cwd, t.repo.display().to_string(), "pi runs in the worktree");
    assert!(
        argv.windows(2)
            .any(|w| w == ["--exclude-tools", "edit,write"]),
        "{argv:?}"
    );
    assert!(
        argv.iter().any(|a| a == "--no-approve"),
        "the checkout's own pi settings never load"
    );
    assert!(argv.iter().any(|a| a == "--session-id"), "{argv:?}");
    for isolated in ["--no-tools", "--agent-dir", "--no-skills"] {
        assert!(
            !argv.iter().any(|a| a == isolated),
            "{isolated} in {argv:?}"
        );
    }
    let prompt = t.last_prompt();
    assert!(prompt.starts_with("# Code Review\n"), "the standard prompt");
    assert!(
        prompt.contains("git merge-base main HEAD"),
        "All changes against main"
    );
    let mut places: Vec<String> = t.drafts(&pr).await.iter().map(place).collect();
    places.sort();
    assert_eq!(
        places,
        [
            ":0-0 pre_existing ai=true",
            "a.txt:0-0 nit ai=true",
            "a.txt:0-1 important ai=true",
            "b.txt:1-3 nit ai=true",
            "src/app.ts:0-4 nit ai=true"
        ],
        "a general note, a whole-file one, a line and a range (its absolute path made relative)"
    );
    // The deep prompt, when picked.
    t.start(&pr, "deep").await;
    t.settled(&pr).await;
    assert!(t.last_prompt().contains("Pass 1"));
}

#[tokio::test]
async fn a_rerun_replaces_untouched_findings_and_keeps_an_edited_one() {
    let t = setup(&[]).await;
    let pr = t.local();
    t.start(&pr, "standard").await;
    t.settled(&pr).await;
    let drafts = t.drafts(&pr).await;
    let mut edited = drafts
        .iter()
        .find(|d| d["severity"] == "important")
        .unwrap()
        .clone();
    edited["body"] = json!("My own words now.");
    t.a.call("PrService/SaveDraft", json!({"pr": pr, "draft": edited}))
        .await;
    t.start(&pr, "standard").await;
    t.settled(&pr).await;
    let after = t.drafts(&pr).await;
    assert_eq!(after.len(), 6, "five new findings and the edited one");
    let mine = after.iter().find(|d| d["id"] == edited["id"]).unwrap();
    assert_eq!(mine["body"], "My own words now.");
    assert!(
        mine["ai"].as_bool() != Some(true),
        "an edited finding is the reader's"
    );
    assert_eq!(after.iter().filter(|d| d["ai"] == true).count(), 5);
}

#[tokio::test]
async fn an_unreadable_answer_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let replies = dir.path().join("replies.txt");
    std::fs::write(
        &replies,
        "No block here, <anvil-review:{NONCE}> only an opening.",
    )
    .unwrap();
    let t = setup(&[("FAKE_PI_REPLIES", replies.display().to_string())]).await;
    let pr = t.local();
    t.start(&pr, "standard").await;
    let s = t.settled(&pr).await;
    assert!(
        s["failed"]["message"]
            .as_str()
            .unwrap()
            .contains("unparseable"),
        "{s}"
    );
    // What pi answered is kept for the reader, with the model its saved session reopens with.
    assert!(
        s["failed"]["answer"]
            .as_str()
            .unwrap()
            .starts_with("No block here")
    );
    assert!(
        !s["failed"]["model"].as_str().unwrap_or("").is_empty(),
        "{s}"
    );
    let (_, argv) = t.last_start();
    assert!(
        argv.windows(2).any(|w| w[0] == "--session-id"),
        "the run is saved, so its log can be read: {argv:?}"
    );
    assert!(t.drafts(&pr).await.is_empty());

    // What pi did: the saved run reopens by its file (pi finds an id only among sessions from the same cwd, and the
    // review ran in the checkout), with the prompt in its history.
    let chat = s["failed"]["chatId"].clone();
    t.a.call(
        "AgentService/OpenChat",
        json!({"chatId": chat, "model": s["failed"]["model"]}),
    )
    .await;
    let mut rx = stream(&t.a.base, "AgentService/WatchChat", json!({"chatId": chat})).await;
    let first = rx.recv().await.unwrap();
    assert!(
        first["history"][0]["text"]
            .as_str()
            .is_some_and(|p| p.starts_with("# Code Review")),
        "{first}"
    );
    let (_, argv) = t.last_start();
    assert!(
        argv.windows(2)
            .any(|w| w[0] == "--session"
                && w[1].ends_with(&format!("{}.jsonl", chat.as_str().unwrap()))),
        "{argv:?}"
    );
}

#[tokio::test]
async fn local_drafts_are_kept_never_sent_and_copied_as_markdown() {
    let t = setup(&[]).await;
    let pr = t.local();
    t.a.call(
        "PrService/SaveDraft",
        json!({"pr": pr, "draft": {"path": "a.txt", "side": "after", "line": 1, "body": "Mine."}}),
    )
    .await;
    assert_eq!(t.drafts(&pr).await.len(), 1);
    let refused =
        t.a.refused(
            "PrService/SubmitReview",
            json!({"pr": pr, "event": "comment", "body": "x", "headSha": "h"}),
        )
        .await;
    assert_eq!(refused, "Not available for local reviews.");
    t.start(&pr, "standard").await;
    t.settled(&pr).await;
    let md =
        t.a.call("AiReviewService/GetReviewMarkdown", json!({"pr": pr}))
            .await;
    let text = md["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "# Code Review Feedback\n\n**Diff:** All changes since `main` (committed + uncommitted + untracked)\n\n\
             ## Global comments\n\n[pre_existing] The repo has no tests.\n\n**Reasoning:** Looked for them.\n\n"
        ),
        "{text}"
    );
    assert!(text.contains("### Line 1 (new)\nMine.\n"), "{text}");
    // Plannotator's suffix: the agent checks each finding and changes nothing yet.
    assert!(
        text.ends_with(
            "Do not change any code until we have discussed the verdicts and validated findings."
        ),
        "{text}"
    );
    assert!(
        text.contains("### Lines 1-3 (new)\n[nit] b.txt's block reads oddly."),
        "{text}"
    );
}

/// A bare "Forgejo" repository holding `repo`'s branches and the PR's head as `refs/pull/1/head`; `repo`'s origin
/// names it by the mock Forgejo's URL (rewritten to the bare folder), so Anvil matches it to the PR.
fn as_forgejo_checkout(t: &T) -> String {
    let bare = t.dir.path().join("forge.git");
    git(
        t.dir.path(),
        &["init", "-q", "--bare", bare.to_str().unwrap()],
    );
    let url = format!("{}/o/r.git", t.forge_url);
    git(&t.repo, &["remote", "add", "origin", &url]);
    git(
        &t.repo,
        &["config", &format!("url.{}.insteadOf", bare.display()), &url],
    );
    git(
        &t.repo,
        &[
            "push",
            "-q",
            "origin",
            "main",
            "feature",
            "feature:refs/pull/1/head",
        ],
    );
    git(&t.repo, &["checkout", "-q", "main"]);
    git(&t.repo, &["rev-parse", "feature"])
}

fn add_pr(t: &T, head: &str) {
    let diff = git(&t.repo, &["diff", "main", head]) + "\n";
    let mut f = t.forge.lock().unwrap();
    f.prs = vec![pr(
        &t.forge_url,
        "o/r",
        1,
        "ana",
        "2026-11-16T10:00:00Z",
        head,
    )];
    f.diffs.insert(key("o/r", 1), diff);
}

fn forgejo() -> Value {
    json!({"owner": "o", "repo": "r", "index": 1})
}

#[tokio::test]
async fn a_pr_with_an_added_checkout_is_reviewed_in_a_worktree_at_its_head_removed_after() {
    let t = setup(&[]).await;
    let head = as_forgejo_checkout(&t);
    add_pr(&t, &head);
    t.a.call(
        "LocalService/AddRepo",
        json!({"path": t.repo.display().to_string()}),
    )
    .await;
    let setup =
        t.a.call("AiReviewService/GetAiReviewSetup", json!({"pr": forgejo()}))
            .await;
    assert!(setup.get("diffOnly").is_none(), "{setup}");
    t.start(&forgejo(), "standard").await;
    let s = t.settled(&forgejo()).await;
    assert_eq!(s["result"]["correctness"], "Issues Found", "{s}");
    let (cwd, _) = t.last_start();
    assert_ne!(cwd, t.repo.display().to_string());
    assert!(t.last_prompt().contains("git diff origin/main...HEAD"));
    // The worktree is gone once the run ended, and git forgot it.
    let gone = async {
        while Path::new(&cwd).exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .expect("removed");
    assert!(!git(&t.repo, &["worktree", "list"]).contains(&cwd));
    // The findings are this account's drafts; a range sent to Forgejo names its lines.
    let drafts = t.drafts(&forgejo()).await;
    assert_eq!(drafts.len(), 5);
    t.a.call(
        "PrService/SubmitReview",
        json!({"pr": forgejo(), "event": "comment", "body": "", "headSha": head}),
    )
    .await;
    let posts = format!("{:?}", t.forge.lock().unwrap().posts);
    assert!(
        posts.contains("Lines 1–3: b.txt's block reads oddly."),
        "{posts}"
    );
}

#[tokio::test]
async fn a_pr_without_a_checkout_sends_its_diff() {
    let t = setup(&[]).await;
    let head = git(&t.repo, &["rev-parse", "feature"]);
    add_pr(&t, &head);
    let setup =
        t.a.call("AiReviewService/GetAiReviewSetup", json!({"pr": forgejo()}))
            .await;
    assert!(
        setup["diffOnly"]
            .as_str()
            .unwrap()
            .contains("add this repository on Local")
    );
    t.start(&forgejo(), "standard").await;
    t.settled(&forgejo()).await;
    let prompt = t.last_prompt();
    assert!(
        prompt.contains("```diff\ndiff --git a/a.txt b/a.txt"),
        "{prompt}"
    );
}

#[tokio::test]
async fn a_diff_only_review_never_sends_a_secret() {
    let t = setup(&[]).await;
    let key = ["AK", "IA", &"Q".repeat(16)].concat();
    std::fs::write(t.repo.join(".env"), "PASSWORD=hunter2\n").unwrap();
    std::fs::write(t.repo.join("b.txt"), format!("{key}\n")).unwrap();
    git(&t.repo, &["add", "-f", "."]);
    git(&t.repo, &["commit", "-qm", "secrets"]);
    let head = git(&t.repo, &["rev-parse", "feature"]);
    add_pr(&t, &head);
    t.start(&forgejo(), "standard").await;
    let s = t.settled(&forgejo()).await;
    let prompt = t.last_prompt();
    assert!(prompt.contains("+a2"), "the code is sent: {prompt}");
    assert!(
        !prompt.contains("hunter2") && !prompt.contains(&key),
        "{prompt}"
    );
    let told = s["result"]["explanation"].as_str().unwrap();
    for text in [prompt.as_str(), told] {
        assert!(
            text.contains(".env (Secret-like file name (.env*))")
                && text.contains("b.txt (Has lines that look like an AWS access key)"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn cancel_ends_the_run_and_removes_its_worktree() {
    let t = setup(&[("FAKE_PI_DELAY_MS", "3000".into())]).await;
    let head = as_forgejo_checkout(&t);
    add_pr(&t, &head);
    t.a.call(
        "LocalService/AddRepo",
        json!({"path": t.repo.display().to_string()}),
    )
    .await;
    t.start(&forgejo(), "standard").await;
    // Wait until pi started in its worktree.
    let started = async {
        loop {
            if !t.log("prompts.jsonl").is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), started)
        .await
        .expect("pi started");
    let (cwd, _) = t.last_start();
    assert!(Path::new(&cwd).exists());
    t.a.call("AiReviewService/CancelAiReview", json!({"pr": forgejo()}))
        .await;
    let s = t.settled(&forgejo()).await;
    assert!(
        s.get("result").is_none() && s.get("failed").is_none(),
        "{s}"
    );
    let gone = async {
        while Path::new(&cwd).exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .expect("removed");
    assert!(t.drafts(&forgejo()).await.is_empty());
}

#[tokio::test]
async fn a_local_review_belongs_to_its_branch() {
    let t = setup(&[]).await;
    let pr = t.local();
    t.start(&pr, "standard").await;
    assert!(t.settled(&pr).await["result"].is_object());
    assert!(!t.drafts(&pr).await.is_empty());
    // Another branch in the same folder starts with no review and no drafts.
    git(&t.repo, &["checkout", "-qb", "other"]);
    let s = t.settled(&pr).await;
    assert!(s.get("result").is_none(), "{s}");
    assert!(t.drafts(&pr).await.is_empty());
    // Back on the branch, its review and drafts are there again.
    git(&t.repo, &["checkout", "-q", "feature"]);
    assert!(t.settled(&pr).await["result"].is_object());
    assert!(!t.drafts(&pr).await.is_empty());
}

/// A review folder Anvil left behind (stopped mid-review, so no cleanup ran) is removed at the next start, with its
/// worktree's registration, however recently it was made; a running review's folder (its lock held, here or in another
/// Anvil), one still being made (its lock not yet named `.lock`) and folders that are not Anvil's stay.
#[test]
fn a_review_folder_left_behind_is_swept_with_its_worktree_and_a_running_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo(dir.path());
    let temp = dir.path().join("tmp");
    let folder = |name: &str, lock: Option<&str>| {
        let d = temp.join(name);
        std::fs::create_dir_all(&d).unwrap();
        lock.map(|l| std::fs::File::create(d.join(l)).unwrap())
    };
    // Left behind seconds ago: Anvil stopped right after starting the review.
    folder("anvil-review-anvil-32-aaaaaa", Some(".lock"));
    let left = temp.join("anvil-review-anvil-32-aaaaaa/checkout");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            left.to_str().unwrap(),
            "main",
        ],
    );
    folder("anvil-review-anvil-35-dddddd", Some(".lock"));
    let running = folder("anvil-review-anvil-33-bbbbbb", Some(".lock")).unwrap();
    running.try_lock().unwrap();
    // Still being made: its lock is not yet named `.lock`.
    folder("anvil-review-anvil-34-cccccc", Some(".lock.new"));
    folder("anvil-review-Q7QPEl", None);
    folder("elsewhere", Some(".lock"));

    assert_eq!(anvil_server::ai::review::sweep(&temp), 2);
    let mut kept: Vec<_> = std::fs::read_dir(&temp)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    kept.sort();
    assert_eq!(
        kept,
        [
            "anvil-review-Q7QPEl",
            "anvil-review-anvil-33-bbbbbb",
            "anvil-review-anvil-34-cccccc",
            "elsewhere"
        ]
    );
    assert!(!git(&repo, &["worktree", "list"]).contains("anvil-32"));
    drop(running);
}

#[tokio::test]
async fn a_run_outlives_its_ipc_watcher() {
    use anvil_server::ipc::{Frame, Ipc, Request};
    let t = setup(&[("FAKE_PI_DELAY_MS", "200".into())]).await;
    let pr = t.local();
    t.start(&pr, "standard").await;
    // The app's page watches the run over IPC, as a Connect stream.
    let ipc = Ipc::new(anvil_server::app(&t.a.actors));
    let json = json!({"pr": pr}).to_string().into_bytes();
    let mut envelope = vec![0u8];
    envelope.extend((json.len() as u32).to_be_bytes());
    envelope.extend(json);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    ipc.fetch(
        1,
        Request {
            method: "POST".into(),
            path: "/api/anvil.v1.AiReviewService/WatchAiReview".into(),
            headers: vec![("content-type".into(), "application/connect+json".into())],
            body: envelope,
        },
        move |frame| tx.send(frame).is_ok(),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(frame) = rx.recv().await {
            if let Frame::Chunk(bytes) = frame
                && String::from_utf8_lossy(&bytes).contains("\"running\"")
            {
                return;
            }
        }
        panic!("the watch ended before the run was seen running");
    })
    .await
    .expect("the run is seen running");
    // Leaving the page ends the watch, never the run.
    ipc.cancel(1);
    assert!(t.settled(&pr).await["result"].is_object());
}

/// An ordinary terminal session in `T::repo`, calling Anvil's tools as its CLI does.
struct Agent {
    socket: PathBuf,
    token: String,
    session: String,
}

impl Agent {
    async fn start(t: &T) -> Agent {
        anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
        let socket = t.dir.path().join("anvil.sock");
        let actors = &t.a.actors;
        anvil_server::local::mcp::serve(&socket, actors).unwrap();
        actors.terminals.cli().write(&socket).unwrap();
        t.a.call(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "terminals": { "claudeCommand": "sh -c 'exec cat' fake" } } }),
        )
        .await;
        let r =
            t.a.call(
                "TerminalService/StartTerminal",
                json!({ "kind": "claude", "cwd": t.repo, "prompt": "", "purpose": "" }),
            )
            .await;
        Agent {
            socket,
            token: std::fs::read_to_string(t.dir.path().join("cli/mcp-key")).unwrap(),
            session: r["session"]["id"].as_str().unwrap().to_owned(),
        }
    }

    async fn request(&self, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                  "io.modelcontextprotocol/clientCapabilities": {} });
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        mcp_relay(&self.socket, Some(&self.token), &self.session, &body)
            .await
            .unwrap()
    }

    /// The tool's text, and whether it refused.
    async fn call(&self, name: &str, args: Value) -> (String, bool) {
        let r = self
            .request("tools/call", json!({ "name": name, "arguments": args }))
            .await;
        let text = r["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"));
        (text.to_owned(), r["result"]["isError"] == true)
    }
}

/// `review_status` and `review_findings` (goals/terminal-agents-can-read-a-pr-s-ai-revie): an ordinary terminal
/// session reads its folder's AI review, missing, running, done and reviewed at an older head; never starting one.
#[tokio::test]
async fn a_terminal_agent_reads_its_folders_ai_review() {
    let t = setup(&[("FAKE_PI_DELAY_MS", "1500".into())]).await;
    let agent = Agent::start(&t).await;
    let tool = async |name: &str| agent.call(name, json!({})).await.0;

    let list = agent.request("tools/list", json!({})).await;
    let names = list["result"]["tools"].to_string();
    assert!(
        names.contains("\"review_status\"") && names.contains("\"review_findings\""),
        "{names}"
    );

    // Missing.
    for name in ["review_status", "review_findings"] {
        assert!(tool(name).await.starts_with("none: no AI review yet"));
    }

    // Running: marked unfinished, with nothing finished yet.
    let pr = t.local();
    t.start(&pr, "standard").await;
    let r = tool("review_findings").await;
    assert!(r.starts_with("running"), "{r}");
    assert!(!r.contains("last review"), "{r}");

    // Done, at the current head: the findings are Copy as Markdown's text.
    let head = t.settled(&pr).await["result"]["headSha"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = tool("review_status").await;
    assert!(
        r.starts_with("done.\n")
            && r.contains(&format!("head {head} (the current head)"))
            && r.contains("1 important, 3 nit, 1 pre-existing"),
        "{r}"
    );
    let md =
        t.a.call("AiReviewService/GetReviewMarkdown", json!({"pr": pr}))
            .await;
    let r = tool("review_findings").await;
    assert!(r.ends_with(md["text"].as_str().unwrap()), "{r}");
    assert!(r.contains("[pre_existing] The repo has no tests."), "{r}");
    assert!(
        r.contains("[important] a.txt loses its first value. Fix: keep a1 in a.txt."),
        "a suggested fix is part of the finding: {r}"
    );

    // An edit moves the head: the findings are about an older one.
    std::fs::write(t.repo.join("a.txt"), "changed after the review\n").unwrap();
    let r = tool("review_findings").await;
    assert!(r.contains(&format!("head {head} (an older head")), "{r}");
}

/// ANVIL-359: `path` names another worktree of the session's repository, whose local review the tools then read; any
/// other folder is refused.
#[tokio::test]
async fn a_terminal_agent_reads_a_local_review_of_another_worktree() {
    let t = setup(&[]).await;
    let agent = Agent::start(&t).await;
    let second = t.dir.path().canonicalize().unwrap().join("second");
    let second = second.to_str().unwrap();
    git(&t.repo, &["worktree", "add", "-qb", "other", second]);
    let inside = Path::new(second).join("sub");
    std::fs::create_dir(&inside).unwrap();
    let linked = t.dir.path().join("linked");
    std::os::unix::fs::symlink(second, &linked).unwrap();

    let pr = json!({"local": {"path": second, "mode": "all", "base": ""}});
    t.start(&pr, "standard").await;
    t.settled(&pr).await;
    let md =
        t.a.call("AiReviewService/GetReviewMarkdown", json!({"pr": pr}))
            .await;
    for path in [second, inside.to_str().unwrap(), linked.to_str().unwrap()] {
        let (r, refused) = agent.call("review_status", json!({"path": path})).await;
        assert!(!refused && r.starts_with("done.\n"), "{path}: {r}");
        let (r, refused) = agent.call("review_findings", json!({"path": path})).await;
        assert!(
            !refused && r.ends_with(md["text"].as_str().unwrap()),
            "{path}: {r}"
        );
    }

    let elsewhere = t.dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let theirs = repo(&elsewhere);
    for name in ["review_status", "review_findings"] {
        // The session's own folder has no review.
        let (r, _) = agent.call(name, json!({})).await;
        assert!(r.starts_with("none: no AI review yet"), "{r}");
        for (args, why) in [
            (json!({"path": theirs}), "not a worktree of this session's"),
            (json!({"path": elsewhere}), "not inside a Git repository"),
            (json!({"path": "."}), "absolute path"),
            (json!({"path": 7}), "absolute path"),
            (json!({"path": second, "pr": 1}), "not both"),
        ] {
            let (r, refused) = agent.call(name, args.clone()).await;
            assert!(refused && r.contains(why), "{name} {args}: {r}");
        }
    }
}
