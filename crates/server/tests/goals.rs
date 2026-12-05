//! Goal setup (goals/group-sessions PR 2, new: no donor test): a saved issue starts a setup session, whose agent
//! proposes an interview, the facts and the plan through `/mcp`, each waiting for the reader. Close stores the plan's
//! groups; End, Continue and corrections work on the stored goal. Raw JSON-RPC, as a CLI sends it.

mod support;

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use support::{call, serve, stream};

/// An agent CLI stand-in that only waits: the test calls `/mcp` itself, as the CLI would.
const FAKE: &str = "sh -c 'exec cat' fake";

struct Anvil {
    dir: tempfile::TempDir,
    base: String,
    work: tempfile::TempDir,
}

impl Anvil {
    fn token(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("cli/mcp-token")).unwrap()
    }

    async fn pool(&self) -> sqlx::SqlitePool {
        sqlx::SqlitePool::connect(&format!(
            "sqlite://{}",
            self.dir.path().join("anvil.db").display()
        ))
        .await
        .unwrap()
    }

    async fn ok(&self, method: &str, body: Value) -> Value {
        let (status, r) = call(&self.base, method, body).await;
        assert_eq!(status, 200, "{method}: {r}");
        r
    }

    async fn refused(&self, method: &str, body: Value) -> String {
        let (status, r) = call(&self.base, method, body).await;
        assert_ne!(status, 200, "{method} should be refused: {r}");
        r.to_string()
    }

    /// Calls a tool from `session` in the background; the CLI's call waits for the reader.
    fn tool(&self, session: &str, name: &str, args: Value) -> tokio::task::JoinHandle<String> {
        let (base, token, session, name) = (
            self.base.clone(),
            self.token(),
            session.to_owned(),
            name.to_owned(),
        );
        tokio::spawn(async move { mcp(&base, &token, &session, &name, args).await })
    }
}

async fn setup() -> Anvil {
    anvil_server::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    assert_eq!(status, 200);
    Anvil {
        dir,
        base,
        work: tempfile::tempdir().unwrap(),
    }
}

/// One tool call to `/mcp`: its text answer, or the JSON-RPC error message.
async fn mcp(base: &str, token: &str, session: &str, name: &str, args: Value) -> String {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": args,
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } });
    let r: Value = reqwest::Client::new()
        .post(format!("{base}/mcp"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", name)
        .header("X-Anvil-Session", session)
        .header("Authorization", format!("Bearer {token}"))
        .timeout(Duration::from_secs(60))
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    r["result"]["content"][0]["text"]
        .as_str()
        .or(r["error"]["message"].as_str())
        .unwrap_or_default()
        .to_owned()
}

async fn proposals_until(base: &str, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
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

async fn session_until(base: &str, id: &str, ok: impl Fn(&Value) -> bool) -> Value {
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
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the session never got there")
}

async fn start(a: &Anvil, cwd: &Path, purpose: &str) -> String {
    let r = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": cwd, "prompt": "Reviews are slow", "purpose": purpose }),
        )
        .await;
    r["session"]["id"].as_str().unwrap().to_owned()
}

/// An issue proposed and approved in a New issue session; saved unless `save` is false.
async fn issue(a: &Anvil, save: bool) -> String {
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
        json!({ "sessionId": session, "decision": "DECISION_APPROVE" }),
    )
    .await;
    assert!(waiting.await.unwrap().starts_with("approved"));
    if save {
        a.ok("IssueService/SaveIssue", json!({ "id": id })).await;
    }
    id
}

async fn start_setup(a: &Anvil, issue: &str) -> (String, String) {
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

async fn waiting(a: &Anvil, session: &str, kind: &str) -> Value {
    let p = proposals_until(&a.base, |p| {
        p.iter()
            .any(|p| p["sessionId"] == session && p["kind"] == kind)
    })
    .await;
    p.into_iter().find(|p| p["sessionId"] == session).unwrap()
}

async fn decide(a: &Anvil, session: &str, decision: &str, feedback: &str, result: Value) {
    let json = if result.is_null() {
        String::new()
    } else {
        result.to_string()
    };
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": session, "decision": decision, "feedback": feedback, "json": json }),
    )
    .await;
}

fn facts() -> Value {
    json!([
        { "id": "1", "text": "The Changes tab scrolls smoothly.", "automated": true },
        { "id": "2", "text": "The reader sees a spinner.", "automated": false }
    ])
}

/// Both facts accepted, the second edited.
fn accepted() -> Value {
    json!({ "facts": [
        { "id": "1", "text": "The Changes tab scrolls smoothly.", "accepted": true, "automated": true },
        { "id": "2", "text": "The reader sees a progress bar.", "accepted": true, "automated": false }
    ] })
}

const PLAN: &str = "# Plan: faster reviews

Virtualise the diff.

## Group 1: Virtual list

Facts: 1

- [ ] Render only visible rows — verify: `cargo test -p anvil-core`

## Group 2: Progress

Facts: 2

- [ ] Show a progress bar — verify: manual

## Risks

- Scroll position.
";

/// Facts accepted, then the plan proposed and decided: the setup session is ready to close.
async fn through_plan(a: &Anvil, session: &str, decision: &str) -> String {
    let f = a.tool(session, "propose_facts", json!({ "facts": facts() }));
    waiting(a, session, "facts").await;
    decide(a, session, "DECISION_APPROVE", "", accepted()).await;
    let got = f.await.unwrap();
    assert!(got.starts_with("accepted"), "{got}");
    assert!(
        got.contains("- 2: The reader sees a progress bar. (manual check)"),
        "the edit reaches the agent: {got}"
    );
    let p = a.tool(session, "propose_plan", json!({ "markdown": PLAN }));
    let shown = waiting(a, session, "plan").await;
    let groups: Value = serde_json::from_str(shown["json"].as_str().unwrap()).unwrap();
    assert_eq!(groups["groups"].as_array().unwrap().len(), 2, "{shown}");
    decide(a, session, decision, "", Value::Null).await;
    p.await.unwrap()
}

/// A goal set up and closed: ready, two groups.
async fn ready_goal(a: &Anvil) -> (String, String) {
    let issue = issue(a, true).await;
    let (goal, session) = start_setup(a, &issue).await;
    through_plan(a, &session, "DECISION_APPROVE").await;
    session_until(&a.base, &session, |s| s["canClose"] == true).await;
    a.ok("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    (goal, issue)
}

async fn get_goal(a: &Anvil, id: &str) -> Value {
    a.ok("GoalService/GetGoal", json!({ "id": id })).await
}

#[tokio::test]
async fn setup_needs_a_saved_issue_and_one_live_goal_at_a_time() {
    let a = setup().await;
    let unsaved = issue(&a, false).await;
    let r = a
        .refused(
            "GoalService/StartSetup",
            json!({ "issueId": unsaved, "kind": "claude" }),
        )
        .await;
    assert!(r.contains("Save the issue"), "{r}");
    a.ok("IssueService/SaveIssue", json!({ "id": unsaved }))
        .await;

    // A start that fails before its session leaves no goal behind: the issue can be set up afterwards.
    let pool = a.pool().await;
    sqlx::query("ALTER TABLE settings RENAME TO settings_away")
        .execute(&pool)
        .await
        .unwrap();
    a.refused(
        "GoalService/StartSetup",
        json!({ "issueId": unsaved, "kind": "claude" }),
    )
    .await;
    sqlx::query("ALTER TABLE settings_away RENAME TO settings")
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE issue_id = ?")
        .bind(&unsaved)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    let (goal, session) = start_setup(&a, &unsaved).await;
    let s = session_until(&a.base, &session, |s| s["running"] == true).await;
    assert_eq!(
        (s["purpose"].as_str(), s["state"].as_str()),
        (Some("setup"), Some("running"))
    );
    let r = a
        .refused(
            "GoalService/StartSetup",
            json!({ "issueId": unsaved, "kind": "pi" }),
        )
        .await;
    assert!(r.contains("already has a goal"), "{r}");

    // Cancel leaves it "setup cancelled", and the issue can be set up again.
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(goal_progress(&a, &goal).await, "setup_cancelled");
    start_setup(&a, &unsaved).await;
}

#[tokio::test]
async fn two_set_ups_of_one_issue_at_once_make_one_goal() {
    let a = setup().await;
    let saved = issue(&a, true).await;
    let start = || {
        let (base, issue) = (a.base.clone(), saved.clone());
        tokio::spawn(async move {
            call(
                &base,
                "GoalService/StartSetup",
                json!({ "issueId": issue, "kind": "claude" }),
            )
            .await
        })
    };
    let (one, two) = (start(), start());
    let (one, two) = (one.await.unwrap(), two.await.unwrap());
    let mut statuses = [one.0, two.0];
    statuses.sort();
    assert_eq!(statuses[0], 200, "{one:?} {two:?}");
    assert_ne!(statuses[1], 200, "{one:?} {two:?}");
    let goals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE issue_id = ?")
        .bind(&saved)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(goals, 1);
}

#[tokio::test]
async fn an_interview_with_a_repeated_question_or_option_id_is_refused() {
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (_, session) = start_setup(&a, &issue_id).await;
    let q = |id: &str, options: Value| json!({ "id": id, "prompt": "Which?", "options": options });
    let opts = json!([{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }]);
    let got = a
        .tool(
            &session,
            "propose_interview",
            json!({ "questions": [q("x", opts.clone()), q("x", opts.clone())] }),
        )
        .await
        .unwrap();
    assert!(got.contains("used twice"), "{got}");
    let same = json!([{ "id": "a", "label": "A" }, { "id": "a", "label": "B" }]);
    let got = a
        .tool(
            &session,
            "propose_interview",
            json!({ "questions": [q("x", same)] }),
        )
        .await
        .unwrap();
    assert!(got.contains("own id"), "{got}");
}

async fn goal_progress(a: &Anvil, id: &str) -> String {
    get_goal(a, id).await["goal"]["progress"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn each_tool_works_only_in_a_session_of_its_purpose() {
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (_, setup_session) = start_setup(&a, &issue_id).await;
    let issue_session = start(&a, a.work.path(), "issue").await;
    let token = a.token();
    let got = mcp(
        &a.base,
        &token,
        &issue_session,
        "propose_facts",
        json!({ "facts": facts() }),
    )
    .await;
    assert!(
        got.contains("only in a running goal setup session"),
        "{got}"
    );
    let got = mcp(
        &a.base,
        &token,
        &setup_session,
        "propose_issue",
        json!({ "title": "x", "body": "y" }),
    )
    .await;
    assert!(got.contains("only in a running New issue session"), "{got}");
}

#[tokio::test]
async fn interview_facts_and_plan_wait_for_the_reader_and_close_stores_the_groups() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;

    // The interview: the answers and notes come back.
    let q = a.tool(
        &session,
        "propose_interview",
        json!({ "questions": [{ "id": "q1", "prompt": "Which tab?", "options": [{ "id": "c", "label": "Changes" }],
                                "recommended": ["c"] }] }),
    );
    let shown = waiting(&a, &session, "interview").await;
    assert!(shown["json"].as_str().unwrap().contains("Which tab?"));
    decide(
        &a,
        &session,
        "DECISION_APPROVE",
        "",
        json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes", "note": "big diffs only" }] }),
    )
    .await;
    let got = q.await.unwrap();
    assert!(
        got.contains("## Which tab?\n\nChanges") && got.contains("Note: big diffs only"),
        "{got}"
    );

    // No plan before the facts are accepted.
    let got = mcp(
        &a.base,
        &a.token(),
        &session,
        "propose_plan",
        json!({ "markdown": PLAN }),
    )
    .await;
    assert!(got.contains("call propose_facts first"), "{got}");

    // Facts with comments go back to be revised.
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(
        &a,
        &session,
        "DECISION_DENY",
        "Fact 2 is vague.",
        json!({ "facts": [] }),
    )
    .await;
    let got = f.await.unwrap();
    assert!(
        got.starts_with("revise") && got.contains("Fact 2 is vague."),
        "{got}"
    );

    // An invalid plan is refused at once with its lines, and never reaches the reader.
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    let bad = "## Group 1: A\nFacts: 1, 9\n- [ ] no check here\n";
    let got = mcp(
        &a.base,
        &a.token(),
        &session,
        "propose_plan",
        json!({ "markdown": bad }),
    )
    .await;
    assert!(got.starts_with("refused"), "{got}");
    assert!(got.contains("line 2 (Group 1): Fact 9"), "{got}");
    assert!(
        got.contains("line 3 (Group 1): This step line is unclear"),
        "{got}"
    );
    assert!(got.contains("Fact 2 is in no group"), "{got}");
    let p = proposals_until(&a.base, |_| true).await;
    assert!(
        p.iter().all(|p| p["sessionId"] != session.as_str()),
        "{p:?}"
    );

    // Close waits for an approved plan.
    let r = a
        .refused("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert!(r.contains("Approve the plan"), "{r}");
    let s = session_until(&a.base, &session, |_| true).await;
    assert!(s.get("canClose").is_none(), "{s}");

    // A denied plan goes back to be revised, and still cannot be closed.
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_DENY", "Split group 1.", Value::Null).await;
    let got = p.await.unwrap();
    assert!(
        got.starts_with("denied") && got.contains("Split group 1."),
        "{got}"
    );
    let r = a
        .refused("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert!(r.contains("Approve the plan"), "{r}");

    let got = through_plan(&a, &session, "DECISION_APPROVE").await;
    assert!(got.starts_with("approved"), "{got}");
    session_until(&a.base, &session, |s| s["canClose"] == true).await;
    a.ok("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    session_until(&a.base, &session, |s| s["state"] == "closed").await;

    let g = get_goal(&a, &goal).await;
    assert_eq!(g["goal"]["progress"], "ready");
    assert_eq!(g["goal"]["slug"], "speed-up-reviews");
    let groups = g["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["title"], "Virtual list");
    assert_eq!(groups[0]["steps"][0]["id"], "1.1");
    assert_eq!(groups[0]["steps"][0]["verify"], "cargo test -p anvil-core");
    assert_eq!(groups[1]["steps"][0]["manual"], true);
    let stages: Vec<&str> = g["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["stage"].as_str().unwrap())
        .collect();
    assert!(
        stages.contains(&"interview") && stages.contains(&"plan") && stages.contains(&"groups"),
        "{stages:?}"
    );
    let md = g["markdown"].as_str().unwrap();
    assert!(
        md.contains("### Group 1: Virtual list") && md.contains("Fact 2 is vague."),
        "{md}"
    );
    let list = a.ok("GoalService/ListGoals", json!({})).await;
    assert_eq!(list["goals"][0]["issueTitle"], "Speed up reviews");
}

#[tokio::test]
async fn end_waits_for_groups_to_stop_and_continue_links_the_goals_and_seeds_the_facts() {
    let a = setup().await;
    let (old, issue) = ready_goal(&a).await;
    let pool = a.pool().await;

    // Not while a group runs, and only with a reason.
    sqlx::query("UPDATE goal_groups SET state = 'running' WHERE goal_id = ? AND n = 1")
        .bind(&old)
        .execute(&pool)
        .await
        .unwrap();
    let r = a
        .refused(
            "GoalService/EndGoal",
            json!({ "id": old, "reason": "scope changed" }),
        )
        .await;
    assert!(r.contains("A group is running"), "{r}");
    sqlx::query("UPDATE goal_groups SET state = 'done' WHERE goal_id = ? AND n = 1")
        .bind(&old)
        .execute(&pool)
        .await
        .unwrap();
    a.refused("GoalService/EndGoal", json!({ "id": old, "reason": " " }))
        .await;
    a.refused(
        "GoalService/ContinueGoal",
        json!({ "id": old, "kind": "claude" }),
    )
    .await;
    let r = a
        .ok(
            "GoalService/EndGoal",
            json!({ "id": old, "reason": "scope changed" }),
        )
        .await;
    assert_eq!(r["goal"]["progress"], "ended");
    let g = get_goal(&a, &old).await;
    let states: Vec<&str> = g["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["done", "carried"]);

    // Continue: a new goal on the same issue, linked both ways, its prompt seeded, the old facts beside the new.
    let r = a
        .ok(
            "GoalService/ContinueGoal",
            json!({ "id": old, "kind": "claude" }),
        )
        .await;
    let (new, session) = (
        r["goal"]["id"].as_str().unwrap().to_owned(),
        r["sessionId"].as_str().unwrap().to_owned(),
    );
    assert_eq!(r["goal"]["continuesId"], old.as_str());
    assert_eq!(r["goal"]["issueId"], issue.as_str());
    assert_eq!(r["goal"]["slug"], "speed-up-reviews-2");
    assert_eq!(
        get_goal(&a, &old).await["goal"]["continuedById"],
        new.as_str()
    );
    let s = session_until(&a.base, &session, |_| true).await;
    let prompt = s["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("scope changed") && prompt.contains("Group 2: Progress"),
        "{prompt}"
    );
    assert!(
        prompt.contains("- 2: The reader sees a progress bar."),
        "{prompt}"
    );
    let _f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    let shown = waiting(&a, &session, "facts").await;
    let j: Value = serde_json::from_str(shown["json"].as_str().unwrap()).unwrap();
    assert_eq!(
        j["previous"][1]["text"], "The reader sees a progress bar.",
        "{j}"
    );

    // A done goal can be continued too.
    sqlx::query("UPDATE goals SET progress = 'done' WHERE id = ?")
        .bind(&new)
        .execute(&pool)
        .await
        .unwrap();
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let r = a
        .ok(
            "GoalService/ContinueGoal",
            json!({ "id": new, "kind": "pi" }),
        )
        .await;
    assert_eq!(r["goal"]["continuesId"], new.as_str());
}

#[tokio::test]
async fn a_correction_is_kept_with_its_date_and_the_wording_it_replaces() {
    let a = setup().await;
    let (goal_id, _) = ready_goal(&a).await;
    a.refused(
        "GoalService/AddCorrection",
        json!({ "id": goal_id, "text": "  " }),
    )
    .await;
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal_id, "text": "Use a spinner after all.", "replaces": "Show a progress bar" }),
    )
    .await;
    let g = get_goal(&a, &goal_id).await;
    assert_eq!(g["corrections"][0]["text"], "Use a spinner after all.");
    assert_eq!(g["corrections"][0]["replaces"], "Show a progress bar");
    assert!(
        g["corrections"][0]["createdMs"]
            .as_str()
            .is_some_and(|ms| ms != "0")
    );
    let md = g["markdown"].as_str().unwrap();
    assert!(
        md.contains("Use a spinner after all. (replaces: \"Show a progress bar\")"),
        "{md}"
    );
}
