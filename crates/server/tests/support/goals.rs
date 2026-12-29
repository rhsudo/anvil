//! Goal setup's helpers: an Anvil with the fake pi and a fake
//! agent CLI, a saved issue, and a setup session taken through facts and plan as the reader decides them.

use std::path::Path;
use std::time::Duration;

use anvil_server::local::terminals::Output;
use serde_json::{Value, json};

use super::{call, serve_with_clock, stream};

/// An agent CLI stand-in that only waits: the test calls the MCP server itself (`anvil mcp`), as the CLI would.
pub const FAKE: &str = "sh -c 'exec cat' fake";

/// The fake pi, for the AI the tests still run through it. finish_group's review is a review session now, answered by
/// `reviewer` with the review in `review.txt` (CLEAN unless a test writes another).
pub const FAKE_PI: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/fake-pi.mjs"
);
pub const MODELS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/models.json"
);
pub const CLEAN: &str = "Read the diff.\n<anvil-review:{NONCE}>\n{\"findings\": [], \"summary\": {\"correctness\": \
                     \"Correct\", \"explanation\": \"Fine.\", \"confidence\": 0.9}}\n</anvil-review:{NONCE}>\n";
/// A reply the review sessions' stand-in leaves unanswered: the session runs until it is stopped.
pub const SILENT: &str = "Still reading.";
/// One important finding.
pub const FINDING: &str = "Read the diff.\n<anvil-review:{NONCE}>\n{\"findings\": [{\"file\": \"a.txt\", \"line\": 1, \
                       \"end_line\": 1, \"severity\": \"important\", \"description\": \"a.txt loses its first value.\", \
                       \"reasoning\": \"Traced its reader.\"}], \"summary\": {\"correctness\": \"Incorrect\", \
                       \"explanation\": \"One bug.\", \"confidence\": 0.9}}\n</anvil-review:{NONCE}>\n";

pub struct Anvil {
    pub dir: tempfile::TempDir,
    pub base: String,
    pub work: tempfile::TempDir,
    /// The PR watcher, to look at the goals' PRs now.
    pub notify: anvil_server::local::notify::Notify,
    /// The terminals handle, for tests of stall restarts and session state.
    pub terminals: anvil_server::local::terminals::Terminals,
    /// The inbox, to post as Anvil does.
    pub inbox: anvil_server::local::inbox::Inbox,
}

impl Anvil {
    /// What the fake pi answers finish_group's next review with.
    pub fn review_reply(&self, reply: &str) {
        std::fs::write(self.dir.path().join("review.txt"), reply).unwrap();
    }

    /// What the plan councils from now on report: a JSON list of challenges, or anything else for no report.
    pub fn council_reply(&self, reply: &str) {
        std::fs::write(self.dir.path().join("council.json"), reply).unwrap();
    }

    /// The review sessions finish_group started, one JSON line each (`session`, `prompt`: its brief).
    pub fn reviews(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("reviews.jsonl")).unwrap_or_default()
    }

    /// The prompts the fake pi was sent.
    pub fn pi_prompts(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("prompts.jsonl")).unwrap_or_default()
    }

    pub fn socket(&self) -> std::path::PathBuf {
        self.dir.path().join("anvil.sock")
    }

    pub fn token(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("cli/mcp-key")).unwrap()
    }

    pub async fn pool(&self) -> sqlx::SqlitePool {
        sqlx::SqlitePool::connect(&format!(
            "sqlite://{}",
            self.dir.path().join("anvil.db").display()
        ))
        .await
        .unwrap()
    }

    pub async fn ok(&self, method: &str, body: Value) -> Value {
        let (status, r) = call(&self.base, method, body).await;
        assert_eq!(status, 200, "{method}: {r}");
        r
    }

    pub async fn refused(&self, method: &str, body: Value) -> String {
        let (status, r) = call(&self.base, method, body).await;
        assert_ne!(status, 200, "{method} should be refused: {r}");
        r.to_string()
    }

    /// Calls a tool from `session` in the background; the CLI's call waits for the reader.
    pub fn tool(&self, session: &str, name: &str, args: Value) -> tokio::task::JoinHandle<String> {
        let (socket, token, session, name) = (
            self.socket(),
            self.token(),
            session.to_owned(),
            name.to_owned(),
        );
        tokio::spawn(async move { mcp(&socket, &token, &session, &name, args).await })
    }
}

pub async fn setup() -> Anvil {
    setup_with(&[]).await
}

/// `setup` with an injected clock (for stall tests): the Anvil and the atomic clock tests advance.
pub async fn setup_at(start: i64) -> (Anvil, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    let (now, at) = super::clock(start);
    (setup_env_with_clock(&[], now).await, at)
}

/// `setup`, with `env` added to the fake pi's environment.
pub async fn setup_with(env: &[(&str, &str)]) -> Anvil {
    setup_env_with_clock(env, anvil_server::review::queue::system_clock()).await
}

async fn setup_env_with_clock(
    env: &[(&str, &str)],
    now: anvil_server::review::queue::Clock,
) -> Anvil {
    let (dir, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    setup_in(dir, work, env, now).await
}

/// `setup` on the database already at `dir`/anvil.db, with `work` as its work folder.
pub async fn setup_on(dir: tempfile::TempDir, work: tempfile::TempDir) -> Anvil {
    setup_in(dir, work, &[], anvil_server::review::queue::system_clock()).await
}

async fn setup_in(
    dir: tempfile::TempDir,
    work: tempfile::TempDir,
    env: &[(&str, &str)],
    now: anvil_server::review::queue::Clock,
) -> Anvil {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let agent_dir = dir.path().join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    std::fs::write(dir.path().join("review.txt"), CLEAN).unwrap();
    std::fs::write(dir.path().join("council.json"), "[]").unwrap();
    let p = |n: &str| dir.path().join(n).display().to_string();
    let config = anvil_server::ai::agent::PiConfig {
        bin: FAKE_PI.into(),
        agent_dir,
        env: vec![
            ("FAKE_PI_REPLIES".into(), p("review.txt")),
            ("FAKE_PI_PROMPTS".into(), p("prompts.jsonl")),
        ]
        .into_iter()
        .chain(env.iter().map(|(k, v)| ((*k).into(), (*v).into())))
        .collect(),
        timeout: Duration::from_secs(5),
    };
    let (base, notify, terminals, inbox) =
        serve_with_clock(&dir.path().join("anvil.db"), Some(config), now).await;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    assert_eq!(status, 200);
    tokio::spawn(reviewer(base.clone(), dir.path().to_owned()));
    Anvil {
        dir,
        base,
        work,
        notify,
        terminals,
        inbox,
    }
}

/// The review sessions' stand-in (a review session runs the fake CLI, which only waits): it answers each one once, as
/// its CLI would, with `record_review`: the findings in `review.txt` (the pi review's reply, between its markers) and
/// APPROVE for each fact its brief names. A `review.txt` with no markers is not answered: the session runs on. Each
/// review session it saw is a line of `reviews.jsonl`, with its brief. A goal's plan council gets the challenges in
/// `council.json` (none unless a test writes some), and no answer when that isn't JSON.
async fn reviewer(base: String, dir: std::path::PathBuf) {
    let mut rx = stream(&base, "TerminalService/WatchTerminals", json!({})).await;
    let mut seen = std::collections::HashSet::new();
    while let Some(m) = rx.recv().await {
        for s in m["sessions"].as_array().into_iter().flatten() {
            let id = s["id"].as_str().unwrap_or_default().to_owned();
            let council = s["purpose"] == "council";
            if !(council || s["purpose"] == "review")
                || s["state"] != "running"
                || !seen.insert(id.clone())
            {
                continue;
            }
            let (socket, token) = (dir.join("anvil.sock"), dir.join("cli/mcp-key"));
            if council {
                let report = std::fs::read_to_string(dir.join("council.json")).unwrap_or_default();
                let Ok(challenges) = serde_json::from_str::<Value>(&report) else {
                    continue;
                };
                tokio::spawn(async move {
                    let token = std::fs::read_to_string(token).unwrap_or_default();
                    let args = json!({ "challenges": challenges });
                    let r = mcp(&socket, &token, &id, "record_council", args).await;
                    if !r.starts_with("recorded") {
                        eprintln!(
                            "the council stand-in's record_council for {id} was refused: {r}"
                        );
                    }
                });
                continue;
            }
            let prompt = s["prompt"].as_str().unwrap_or_default();
            let line = json!({ "session": id, "prompt": prompt }).to_string() + "\n";
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("reviews.jsonl"))
                .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()))
                .unwrap();
            let reply = std::fs::read_to_string(dir.join("review.txt")).unwrap_or_default();
            let Some(args) = review_args(&reply, prompt) else {
                continue;
            };
            tokio::spawn(async move {
                let token = std::fs::read_to_string(token).unwrap_or_default();
                let r = mcp(&socket, &token, &id, "record_review", args).await;
                if !r.starts_with("recorded") {
                    eprintln!("the review stand-in's record_review for {id} was refused: {r}");
                }
            });
        }
    }
}

/// `record_review`'s arguments for a pi-style `reply` (its JSON between the markers; `None` without them), approving
/// each fact the session's brief (`prompt`) names.
fn review_args(reply: &str, prompt: &str) -> Option<Value> {
    let output = reply
        .split_once("<anvil-review:{NONCE}>")
        .and_then(|(_, r)| r.split_once("</anvil-review:{NONCE}>"))
        .and_then(|(j, _)| serde_json::from_str::<Value>(j.trim()).ok())?;
    let facts: Vec<Value> = prompt
        .split_once("## The group's facts\n\n")
        .map(|(_, r)| r.split("\n\n").next().unwrap_or_default())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("- ")?.split_once(": "))
        .map(|(id, _)| json!({ "id": id, "verdict": "APPROVE", "evidence": "Its test." }))
        .collect();
    Some(json!({ "output": output, "facts": facts }))
}

impl Anvil {
    /// The `nth` review session finish_group started (from 0), once the stand-in saw it: its id and brief.
    pub async fn review_session(&self, nth: usize) -> (String, String) {
        let wait = async {
            loop {
                if let Some(l) = self.reviews().lines().nth(nth) {
                    let v: Value = serde_json::from_str(l).unwrap();
                    return (
                        v["session"].as_str().unwrap().to_owned(),
                        v["prompt"].as_str().unwrap().to_owned(),
                    );
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), wait)
            .await
            .expect("no review session started")
    }

    /// Answers the `nth` review session with a pi-style `reply`, as its CLI would: record_review's answer.
    pub async fn answer_review(&self, nth: usize, reply: &str) -> String {
        let (id, prompt) = self.review_session(nth).await;
        let args = review_args(reply, &prompt).expect("a reply with its markers");
        mcp(&self.socket(), &self.token(), &id, "record_review", args).await
    }
}

/// One tool call through the relay a CLI runs (`anvil mcp`): its text answer, or the JSON-RPC error message.
pub async fn mcp(socket: &Path, token: &str, session: &str, name: &str, args: Value) -> String {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": args,
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } });
    let r = super::mcp_relay(socket, Some(token), session, &body)
        .await
        .unwrap();
    r["result"]["content"][0]["text"]
        .as_str()
        .or(r["error"]["message"].as_str())
        .unwrap_or_default()
        .to_owned()
}

pub async fn proposals_until(base: &str, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let mut rx = stream(base, "IssueService/WatchProposals", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            let p = m["proposals"].as_array().cloned().unwrap_or_default();
            if ok(&p) {
                return p;
            }
        }
        panic!("the proposals stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the proposals never got there")
}

pub async fn session_until(base: &str, id: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let mut rx = stream(base, "TerminalService/WatchTerminals", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            if let Some(s) = m["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == id)
                && ok(s)
            {
                return s.clone();
            }
        }
        panic!("the terminals stream ended");
    };
    // Generous: under the full suite's load a session takes several seconds to get there.
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("the session never got there")
}

pub async fn start(a: &Anvil, cwd: &Path, purpose: &str) -> String {
    let r = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": cwd, "prompt": "Reviews are slow", "purpose": purpose }),
        )
        .await;
    r["session"]["id"].as_str().unwrap().to_owned()
}

/// An issue proposed and approved in a New issue session; saved unless `save` is false.
pub async fn issue(a: &Anvil, save: bool) -> String {
    let session = start(a, a.work.path(), "issue").await;
    let waiting = a.tool(
        &session,
        "propose_issue",
        json!({ "title": "Speed up reviews", "body": "Reviews are slow." }),
    );
    let p = proposals_until(&a.base, |p| {
        p.iter().any(|p| p["sessionId"] == session.as_str())
    })
    .await;
    let id = p
        .iter()
        .find(|p| p["sessionId"] == session.as_str())
        .unwrap()["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    a.ok(
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE", "card": card_of(a, &session).await }),
    )
    .await;
    assert!(waiting.await.unwrap().starts_with("approved"));
    if save {
        a.ok("IssueService/SaveIssue", json!({ "id": id })).await;
    }
    // A goal starts in a worktree of its folder.
    committed(a, &id).await;
    id
}

/// A saved issue of `kind`. [`issue`] saves Work, which gets a goal; the queue takes only a bug as a one-shot.
pub async fn issue_of(a: &Anvil, kind: &str) -> String {
    let id = issue(a, true).await;
    a.ok(
        "IssueService/SetIssueType",
        json!({ "id": id, "type": kind }),
    )
    .await;
    id
}

/// The issue's folder as a repository with a commit, as a goal's start needs: made when it has none.
pub async fn committed(a: &Anvil, issue: &str) {
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM issues WHERE id = ?")
        .bind(issue)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(&cwd)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
    };
    if git(&["rev-parse", "--verify", "--quiet", "HEAD"])
        .status
        .success()
    {
        return;
    }
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "me@example.com"],
        &["config", "user.name", "Me"],
        &["commit", "-q", "--allow-empty", "-m", "First"],
    ] {
        let out = git(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Start goal on `issue`: the goal and its work session.
pub async fn start_setup(a: &Anvil, issue: &str) -> (String, String) {
    let r = a
        .ok(
            "GoalService/StartSetup",
            json!({ "issueId": issue, "kind": "claude" }),
        )
        .await;
    (
        r["goal"]["id"].as_str().unwrap().to_owned(),
        r["sessionId"].as_str().unwrap().to_owned(),
    )
}

pub async fn waiting(a: &Anvil, session: &str, kind: &str) -> Value {
    let p = proposals_until(&a.base, |p| {
        p.iter()
            .any(|p| p["sessionId"] == session && p["kind"] == kind)
    })
    .await;
    p.into_iter().find(|p| p["sessionId"] == session).unwrap()
}

/// The card `session` waits on now, as an answer names it; empty when none waits.
pub async fn card_of(a: &Anvil, session: &str) -> String {
    let p = proposals_until(&a.base, |_| true).await;
    let p = p.iter().find(|p| p["sessionId"] == session);
    p.and_then(|p| p["card"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// The reader's decision on what `session` proposed. A plan of two or more groups is approved with one pull request for
/// the goal, not Anvil's default: `group_prs` tests the other choice.
pub async fn decide(a: &Anvil, session: &str, decision: &str, feedback: &str, result: Value) {
    let mut call = json!({ "sessionId": session, "decision": decision, "feedback": feedback });
    let proposed = proposals_until(&a.base, |_| true).await;
    if let Some(p) = proposed.iter().find(|p| p["sessionId"] == session) {
        call["card"] = p["card"].clone();
    }
    let groups = |p: &Value| -> usize {
        let plan: Value = serde_json::from_str(p["json"].as_str().unwrap_or("null")).unwrap();
        plan["groups"].as_array().map_or(0, Vec::len)
    };
    if !matches!(decision, "DECISION_DENY" | "DECISION_TALK")
        && proposed
            .iter()
            .any(|p| p["sessionId"] == session && p["kind"] == "plan" && groups(p) > 1)
    {
        call["prs"] = json!("GOAL_PRS_WHOLE_GOAL");
    }
    let json = if result.is_null() {
        String::new()
    } else {
        result.to_string()
    };
    call["json"] = json!(json);
    a.ok("GoalService/DecideGoalProposal", call).await;
}

pub fn facts() -> Value {
    json!([
        { "id": "1", "text": "The Changes tab scrolls smoothly.", "automated": true, "test": "checked by hand" },
        { "id": "2", "text": "The reader sees a spinner.", "automated": false, "test": "checked by hand" }
    ])
}

/// Both facts accepted, the second edited.
pub fn accepted() -> Value {
    json!({ "facts": [
        { "id": "1", "text": "The Changes tab scrolls smoothly.", "accepted": true, "automated": true, "test": "checked by hand" },
        { "id": "2", "text": "The reader sees a progress bar.", "accepted": true, "automated": false, "test": "checked by hand" }
    ] })
}

pub const PLAN: &str = "# Plan: faster reviews

Virtualise the diff.

## Group 1: Virtual list

Facts: 1
Leaves main working: unused. Nothing reads it yet.

- [ ] Render only visible rows — verify: `cargo test -p anvil-core`

## Group 2: Progress

Facts: 2
Leaves main working: complete. It is the last part.

- [ ] Show a progress bar — verify: evidence

## Risks

- Scroll position.
";

/// Facts accepted, then the plan proposed and decided: the setup session is ready to close.
pub async fn through_plan(a: &Anvil, session: &str, decision: &str) -> String {
    through_plan_with(a, session, decision, PLAN).await
}

pub async fn through_plan_with(a: &Anvil, session: &str, decision: &str, plan: &str) -> String {
    let f = a.tool(session, "propose_facts", json!({ "facts": facts() }));
    waiting(a, session, "facts").await;
    decide(a, session, "DECISION_APPROVE", "", accepted()).await;
    let got = f.await.unwrap();
    assert!(got.starts_with("accepted"), "{got}");
    assert!(
        got.contains("- 2: The reader sees a progress bar. (manual check)"),
        "the edit reaches the agent: {got}"
    );
    let p = a.tool(session, "propose_plan", json!({ "markdown": plan }));
    let shown = waiting(a, session, "plan").await;
    let groups: Value = serde_json::from_str(shown["json"].as_str().unwrap()).unwrap();
    let count = plan.matches("\n## Group ").count();
    assert_eq!(groups["groups"].as_array().unwrap().len(), count, "{shown}");
    decide(a, session, decision, "", Value::Null).await;
    p.await.unwrap()
}

/// A goal set up and closed: ready, two groups.
/// Approved, a goal's work session stays to build group 1: it still runs, and is cancelled here so a test's group
/// starts its own group session.
pub async fn set_aside(a: &Anvil, work: &str) {
    let s = session_until(&a.base, work, |_| true).await;
    assert_eq!(
        s["state"], "running",
        "the approval keeps the work session: {s}"
    );
    a.ok("TerminalService/CancelSession", json!({ "id": work }))
        .await;
    session_until(&a.base, work, |s| s["state"] == "cancelled").await;
}

pub async fn ready_goal(a: &Anvil) -> (String, String) {
    let issue = issue(a, true).await;
    let (goal, session) = start_setup(a, &issue).await;
    through_plan(a, &session, "DECISION_APPROVE").await;
    set_aside(a, &session).await;
    (goal, issue)
}

/// The goal once its merges are checked, as its page shows it in the end.
pub async fn get_goal(a: &Anvil, id: &str) -> Value {
    a.ok("GoalService/CheckGoalMerges", json!({ "id": id }))
        .await;
    a.ok("GoalService/GetGoal", json!({ "id": id })).await
}

// The work queue, for its tests and the inbox's.

/// Settings › Agents, in order: (kind, model).
pub async fn agents(a: &Anvil, list: &[(&str, &str)]) {
    let agents: Vec<serde_json::Value> = list
        .iter()
        .map(|(kind, model)| json!({ "kind": kind, "model": model }))
        .collect();
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "agents": agents } } }),
    )
    .await;
}

/// Gives the repository in `dir` its default agent (kind, model), or takes it away.
pub async fn default_agent(a: &Anvil, dir: &std::path::Path, agent: Option<(&str, &str)>) {
    let agent = agent.map(|(kind, model)| json!({ "kind": kind, "model": model }));
    let mut change = json!({ "cwd": dir });
    if let Some(agent) = agent {
        change["agent"] = agent;
    }
    let r = a
        .ok(
            "SettingsService/ChangeSetting",
            json!({ "repoAgent": change }),
        )
        .await;
    assert!(r["saved"].is_object(), "{r}");
}

/// A queue item as stored: (state, goal, agent).
pub type Item = (String, String, Option<i64>);

pub async fn item(a: &Anvil, issue: &str) -> Item {
    sqlx::query_as("SELECT state, goal_id, agent FROM work_queue WHERE issue_id = ?")
        .bind(issue)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

pub async fn item_until(a: &Anvil, issue: &str, ok: impl Fn(&Item) -> bool) -> Item {
    let mut last = item(a, issue).await;
    for _ in 0..300 {
        if ok(&last) {
            return last;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        last = item(a, issue).await;
    }
    panic!("the item never got there: {last:?}");
}

/// The session a goal runs in, its argv as started: its work session, or for a one-shot (no setup) its group 1's (planning, then building).
/// Waited for, as the queue starts it off the loop.
pub async fn setup_argv(a: &Anvil, goal: &str) -> (String, String) {
    let pool = a.pool().await;
    for _ in 0..200 {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT t.id, t.argv FROM goals g JOIN terminals t ON t.id = COALESCE(NULLIF(g.session_id, ''), \
             (SELECT COALESCE(NULLIF(gg.session_id, ''), gg.plan_session_id) FROM goal_groups gg \
             WHERE gg.goal_id = g.id AND gg.n = 1)) WHERE g.id = ?",
        )
        .bind(goal)
        .fetch_optional(&pool)
        .await
        .unwrap();
        if let Some(row) = row {
            return row;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("goal {goal} never got its work session");
}

/// The reader marks `issue` ready for work, as its page's button does; only a ready issue can be queued.
pub async fn ready(a: &Anvil, issue: &str) {
    a.ok(
        "IssueService/SetIssueReady",
        json!({ "id": issue, "ready": true }),
    )
    .await;
}

/// Queues `issue` and starts its repository's queue: with its goal's plan approved, as that goal; otherwise as a
/// one-shot (the queue takes no goal the reader hasn't approved).
pub async fn queue(a: &Anvil, issue: &str) {
    ready(a, issue).await;
    let approved: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goals WHERE issue_id = ? AND progress = 'ready')",
    )
    .bind(issue)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": issue, "oneShot": !approved }),
    )
    .await;
    control(a, issue, "WORK_CONTROL_STARTED").await;
}

/// Starts (or stops…) the queue of `issue`'s repository.
pub async fn control(a: &Anvil, issue: &str, to: &str) {
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM issues WHERE id = ?")
        .bind(issue)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    a.ok(
        "WorkService/SetWorkControl",
        json!({ "cwd": cwd, "control": to }),
    )
    .await;
}

/// From now on sessions run a CLI that prints its arguments as it starts, as a real one draws its screen: a relaunch
/// shows, and Anvil's typed lines wait for that first output.
pub async fn printing_cli(a: &Anvil) {
    let cli = r#"sh -c 'printf "%s|" "$@"; exec cat' fake"#;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": cli, "piCommand": FAKE } } }),
    )
    .await;
}

/// Waits until session `id`'s terminal shows `want`, however its lines wrap; a relaunch in between is waited out.
pub async fn shows(a: &Anvil, id: &str, want: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut seen = String::new();
    while tokio::time::Instant::now() < deadline {
        let (_typed, keys) = tokio::sync::mpsc::unbounded_channel();
        if let Some(mut out) = a.terminals.attach(id, keys).await {
            seen.clear();
            let until = deadline.min(tokio::time::Instant::now() + Duration::from_secs(5));
            while let Ok(Some(output)) = tokio::time::timeout_at(until, out.recv()).await {
                let Output::Bytes(bytes) = output else {
                    continue;
                };
                seen.push_str(&String::from_utf8_lossy(&bytes));
                if seen.replace("\r\n", "").contains(want) {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("session {id} never showed {want:?}: {seen:?}");
}
