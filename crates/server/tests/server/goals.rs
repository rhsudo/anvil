//! Goal setup (goals/group-sessions PR 2, new: no donor test): a saved issue starts a setup session, whose agent
//! proposes an interview, the facts and the plan through Anvil's MCP server, each waiting for the reader. Close stores the
//! plan's groups; End, Continue and corrections work on the stored goal. JSON-RPC through `anvil mcp`, as a CLI sends it.

use crate::support;
use anvil_server::local::terminals::{Output, StallState};

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use support::goals::*;
use support::{call, stream};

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
    // A parked (or closed) issue is reopened first: its goal's close would otherwise never reach it.
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": unsaved, "state": "parked", "reason": "later" }),
    )
    .await;
    let r = a
        .refused(
            "GoalService/StartSetup",
            json!({ "issueId": unsaved, "kind": "claude" }),
        )
        .await;
    assert!(r.contains("reopen it"), "{r}");
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": unsaved, "state": "open" }),
    )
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

    // A session that won't start (its folder is gone) keeps the goal as setup_failed, out of every list, and the
    // issue open: it can be set up afterwards.
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM issues WHERE id = ?")
        .bind(&unsaved)
        .fetch_one(&pool)
        .await
        .unwrap();
    let gone = |to: String| {
        sqlx::query("UPDATE issues SET cwd = ? WHERE id = ?")
            .bind(to)
            .bind(&unsaved)
            .execute(&pool)
    };
    gone("/nonexistent/anvil-folder".into()).await.unwrap();
    a.refused(
        "GoalService/StartSetup",
        json!({ "issueId": unsaved, "kind": "claude" }),
    )
    .await;
    gone(cwd).await.unwrap();
    let failed: Vec<String> = sqlx::query_scalar("SELECT progress FROM goals WHERE issue_id = ?")
        .bind(&unsaved)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(failed, ["setup_failed"]);
    let listed = a.ok("GoalService/ListGoals", json!({})).await;
    assert_eq!(listed["goals"], json!(null), "{listed}");
    let got = a
        .ok("IssueService/GetIssue", json!({ "id": unsaved }))
        .await;
    assert_eq!(got["issue"]["state"], "open", "{got}");
    let actions: Vec<String> = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        actions[actions.len() - 2..],
        ["state", "state"],
        "in progress, then open again"
    );

    let (goal, session) = start_setup(&a, &unsaved).await;
    let got = a
        .ok("IssueService/GetIssue", json!({ "id": unsaved }))
        .await;
    assert_eq!(
        got["issue"]["state"], "in_progress",
        "a setup starts the work"
    );
    let s = session_until(&a.base, &session, |s| s["running"] == true).await;
    assert_eq!(
        (s["purpose"].as_str(), s["state"].as_str()),
        (Some("work"), Some("running"))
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
    let q = |id: &str, options: Value| json!({ "id": id, "prompt": "Which?", "options": options, "recommended": ["a"] });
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

/// Every question carries a recommendation the reader can accept; past three, each says why the code can't answer
/// it. Anvil sends a question missing either back to the session, naming it; a reason reaches the goal page.
#[tokio::test]
async fn the_interview_needs_recommendations_and_reasons_past_three() {
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue_id).await;
    let q = |id: &str| {
        json!({ "id": id, "prompt": format!("Which {id}?"), "recommended": ["a"],
                "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }] })
    };
    let ask = |questions: Value| {
        a.tool(
            &session,
            "propose_interview",
            json!({ "questions": questions }),
        )
    };

    let mut bare = q("q2");
    bare.as_object_mut().unwrap().remove("recommended");
    let got = ask(json!([q("q1"), bare])).await.unwrap();
    assert!(got.contains("\"q2\" needs a recommended answer"), "{got}");
    let mut unknown = q("q1");
    unknown["recommended"] = json!(["z"]);
    let got = ask(json!([unknown])).await.unwrap();
    assert!(got.contains("\"q1\" needs a recommended answer"), "{got}");

    let got = ask(json!([q("q1"), q("q2"), q("q3"), q("q4")]))
        .await
        .unwrap();
    assert!(got.contains("\"q4\" is past the 3-question limit"), "{got}");

    let mut fourth = q("q4");
    fourth["reason"] = json!("Only you know which teams review big diffs.");
    let asked = ask(json!([q("q1"), q("q2"), q("q3"), fourth]));
    let shown = waiting(&a, &session, "interview").await;
    assert!(
        shown["json"]
            .as_str()
            .unwrap()
            .contains("Only you know which teams review big diffs."),
        "{shown}"
    );
    let page = get_goal(&a, &goal).await;
    let stage = page["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "interview")
        .unwrap();
    assert!(
        stage["markdown"]
            .as_str()
            .unwrap()
            .contains("## Which q4?\n\n_Why ask: Only you know which teams review big diffs._"),
        "{stage}"
    );
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let _ = asked.await;
}

pub(crate) async fn goal_progress(a: &Anvil, id: &str) -> String {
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
        &a.socket(),
        &token,
        &issue_session,
        "propose_facts",
        json!({ "facts": facts() }),
    )
    .await;
    assert!(got.contains("only in a running goal work session"), "{got}");
    let got = mcp(
        &a.socket(),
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
    // The goal page's Decisions tab shows what was decided below the questions: the answers and their notes.
    let page = get_goal(&a, &goal).await;
    let stage = page["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "interview")
        .unwrap();
    let md = stage["markdown"].as_str().unwrap();
    assert!(
        md.contains("# The answers\n\n## Which tab?\n\nChanges")
            && md.contains("Note: big diffs only"),
        "{md}"
    );

    // No plan before the facts are accepted.
    let got = mcp(
        &a.socket(),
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
        &a.socket(),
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

    // The facts are accepted already: proposed again unchanged, they come back accepted at once (no second stage).
    let got = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "propose_facts",
        json!({ "facts": facts() }),
    )
    .await;
    assert!(got.starts_with("accepted"), "{got}");
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    let got = p.await.unwrap();
    assert!(got.starts_with("approved"), "{got}");
    // Approved, the work session stays: no Close.
    set_aside(&a, &session).await;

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

    // Only with a reason, even while a group runs.
    sqlx::query("UPDATE goal_groups SET state = 'running' WHERE goal_id = ? AND n = 1")
        .bind(&old)
        .execute(&pool)
        .await
        .unwrap();
    let r = a
        .refused("GoalService/EndGoal", json!({ "id": old, "reason": " " }))
        .await;
    assert!(r.contains("Say why"), "{r}");
    sqlx::query("UPDATE goal_groups SET state = 'done' WHERE goal_id = ? AND n = 1")
        .bind(&old)
        .execute(&pool)
        .await
        .unwrap();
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
async fn closing_an_issue_ends_its_unfinished_goals() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    // A one-shot goal whose plan session was cancelled: ready, group 1 not_started with its session and branch kept.
    let (goal, session) = one_shot(&a, &issue, false).await;
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let mut g1 = group(&get_goal(&a, &goal).await, 1);
    for _ in 0..300 {
        if g1["state"] == "not_started" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        g1 = group(&get_goal(&a, &goal).await, 1);
    }
    assert_eq!(g1["state"], "not_started", "{g1}");
    assert_eq!(g1["sessionId"], session.as_str(), "{g1}");
    assert!(!g1["branch"].as_str().unwrap_or("").is_empty(), "{g1}");

    // Closing the issue ends the goal at once, with the close's evidence as the reason, nothing carried forward.
    a.ok(
        "IssueService/SetIssueState",
        json!({
            "id": issue, "state": "closed",
            "evidenceKind": "note", "evidence": "Duplicate of ANVIL-236."
        }),
    )
    .await;
    let mut got = get_goal(&a, &goal).await;
    for _ in 0..100 {
        if got["goal"]["progress"] == "ended" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        got = get_goal(&a, &goal).await;
    }
    assert_eq!(got["goal"]["progress"], "ended", "{got}");
    let reason = got["goal"]["endedReason"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with("Its issue was closed") && reason.contains("Duplicate of ANVIL-236."),
        "{reason}"
    );
    for group in got["groups"].as_array().cloned().unwrap_or_default() {
        assert_ne!(group["state"], "carried", "{group}");
    }
}

#[tokio::test]
async fn closing_an_issue_stops_its_running_group() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let issue = get_goal(&a, &goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let session = start_group(&a, &goal, 1).await;
    let g = group(&get_goal(&a, &goal).await, 1);
    assert_eq!(
        (g["state"].as_str(), g["sessionId"].as_str()),
        (Some("running"), Some(session.as_str())),
        "{g}"
    );

    // Closing the issue ends the goal and cancels its running group, which is not carried forward.
    a.ok(
        "IssueService/SetIssueState",
        json!({
            "id": issue, "state": "closed",
            "evidenceKind": "note", "evidence": "Duplicate of another issue."
        }),
    )
    .await;
    let mut got = get_goal(&a, &goal).await;
    for _ in 0..200 {
        if got["goal"]["progress"] == "ended" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        got = get_goal(&a, &goal).await;
    }
    assert_eq!(got["goal"]["progress"], "ended", "{got}");
    let g = group(&got, 1);
    assert_ne!(g["state"], "running", "{g}");
    assert_ne!(g["state"], "carried", "{g}");
    let s = session_until(&a.base, &session, |s| {
        matches!(s["state"].as_str(), Some("cancelled" | "closed"))
    })
    .await;
    assert!(
        matches!(s["state"].as_str(), Some("cancelled" | "closed")),
        "{s}"
    );
}

#[tokio::test]
async fn end_goal_accepts_every_unfinished_goal_and_both_entries_share_the_check() {
    let a = setup().await;
    repository(&a);
    let repo = start_repo(&a, "claude", a.work.path()).await;

    // A half-started ready goal (session and branch recorded, group not_started) ends through MCP goal_end from a
    // repository session.
    let issue1 = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue1, false).await;
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let mut g1 = group(&get_goal(&a, &goal).await, 1);
    for _ in 0..300 {
        if g1["state"] == "not_started" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        g1 = group(&get_goal(&a, &goal).await, 1);
    }
    assert_eq!(g1["state"], "not_started", "{g1}");
    assert!(!g1["branch"].as_str().unwrap_or("").is_empty(), "{g1}");
    let said = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "goal_end",
        json!({ "goal": goal, "reason": "Not needed." }),
    )
    .await;
    assert!(said.starts_with("ended"), "{said}");
    assert_eq!(goal_progress(&a, &goal).await, "ended");
    assert_eq!(
        get_goal(&a, &goal).await["goal"]["endedReason"],
        "Not needed."
    );

    // A goal in setup ends through GoalService/EndGoal: its live setup session stops, its waiting proposal goes,
    // and its issue is open again.
    let issue2 = issue(&a, true).await;
    let (goal2, session2) = start_setup(&a, &issue2).await;
    let r = a
        .ok(
            "GoalService/EndGoal",
            json!({ "id": goal2, "reason": "Superseded." }),
        )
        .await;
    assert_eq!(r["goal"]["progress"], "ended", "{r}");
    assert_eq!(r["goal"]["endedReason"], "Superseded.");
    assert_eq!(issue_state(&a, &issue2).await, "open");
    let s = session_until(&a.base, &session2, |s| s["state"] == "cancelled").await;
    assert_eq!(s["state"], "cancelled", "{s}");

    // A ready goal with a running group ends through GoalService/EndGoal: its group is cancelled and carried, its
    // session ended.
    let (goal3, _) = ready_goal(&a).await;
    let act = start_group(&a, &goal3, 1).await;
    assert_eq!(group(&get_goal(&a, &goal3).await, 1)["state"], "running");
    let r = a
        .ok(
            "GoalService/EndGoal",
            json!({ "id": goal3, "reason": "Scope changed." }),
        )
        .await;
    assert_eq!(r["goal"]["progress"], "ended", "{r}");
    let got3 = get_goal(&a, &goal3).await;
    let g1 = group(&got3, 1);
    assert_ne!(g1["state"], "running", "{g1}");
    assert_eq!(g1["state"], "carried", "{g1}");
    let s = session_until(&a.base, &act, |s| {
        matches!(s["state"].as_str(), Some("cancelled" | "closed"))
    })
    .await;
    assert!(
        matches!(s["state"].as_str(), Some("cancelled" | "closed")),
        "{s}"
    );

    // Done and ended goals are refused through both entries.
    sqlx::query("UPDATE goals SET progress = 'done' WHERE id = ?")
        .bind(&goal3)
        .execute(&a.pool().await)
        .await
        .unwrap();
    for id in [&goal3, &goal] {
        let r = a
            .refused(
                "GoalService/EndGoal",
                json!({ "id": id, "reason": "Again." }),
            )
            .await;
        assert!(r.contains("not finished"), "{r}");
        let said = mcp(
            &a.socket(),
            &a.token(),
            &repo,
            "goal_end",
            json!({ "goal": id, "reason": "Again." }),
        )
        .await;
        assert!(said.contains("not finished"), "{said}");
    }
}

/// Ending a goal while its finish_group waits on a review does not block the goals actor: the stop reaches the
/// finish's FinishEnd, the group is cancelled, and the goal ends promptly.
#[tokio::test]
async fn ending_a_goal_while_its_finish_group_waits_stops_it_without_blocking_the_actor() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;

    let r = tokio::time::timeout(
        Duration::from_secs(15),
        a.ok(
            "GoalService/EndGoal",
            json!({ "id": goal, "reason": "Scope changed." }),
        ),
    )
    .await
    .expect("EndGoal was held by the goals actor's loop");
    assert_eq!(r["goal"]["progress"], "ended", "{r}");
    let got = get_goal(&a, &goal).await;
    assert_ne!(group(&got, 1)["state"], "running", "{got}");
    tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("finish_group did not stop")
        .unwrap();
}

/// Closing an issue while its finish_group waits on a review ends the goal without blocking the goals actor.
#[tokio::test]
async fn closing_an_issue_while_a_finish_group_waits_ends_its_goal_without_blocking_the_actor() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let issue = get_goal(&a, &goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;

    a.ok(
        "IssueService/SetIssueState",
        json!({
            "id": issue, "state": "closed",
            "evidenceKind": "note", "evidence": "Duplicate."
        }),
    )
    .await;
    let wait = async {
        loop {
            let got = get_goal(&a, &goal).await;
            if got["goal"]["progress"] == "ended" {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let got = tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .expect("the goal did not end promptly");
    let g = group(&got, 1);
    assert_ne!(g["state"], "running", "{g}");
    assert_ne!(g["state"], "carried", "{g}");
    tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("finish_group did not stop")
        .unwrap();
}

/// A group's cancel problems (here a PR that can't be closed signed out) are logged and the goal still ends, through
/// EndGoal and through its issue's close.
#[tokio::test]
async fn cancel_problems_do_not_stop_ending_a_goal() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    start_group(&a, &goal, 1).await;
    let pool = a.pool().await;
    sqlx::query(
        "UPDATE goal_groups SET pr_number = 1, pr_url = 'http://forge.test/rh/anvil/pulls/1' \
         WHERE goal_id = ? AND n = 1",
    )
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    let r = a
        .ok(
            "GoalService/EndGoal",
            json!({ "id": goal, "reason": "Scope changed." }),
        )
        .await;
    assert_eq!(r["goal"]["progress"], "ended", "{r}");
    let got = get_goal(&a, &goal).await;
    assert_ne!(group(&got, 1)["state"], "running", "{got}");

    // The same on a closed issue: the ending is not aborted, and nothing is carried.
    let (goal2, issue2) = ready_goal(&a).await;
    start_group(&a, &goal2, 1).await;
    sqlx::query(
        "UPDATE goal_groups SET pr_number = 1, pr_url = 'http://forge.test/rh/anvil/pulls/1' \
         WHERE goal_id = ? AND n = 1",
    )
    .bind(&goal2)
    .execute(&pool)
    .await
    .unwrap();
    a.ok(
        "IssueService/SetIssueState",
        json!({
            "id": issue2, "state": "closed",
            "evidenceKind": "note", "evidence": "Duplicate."
        }),
    )
    .await;
    let wait = async {
        loop {
            let got = get_goal(&a, &goal2).await;
            if got["goal"]["progress"] == "ended" {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let got = tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .expect("the closed issue's goal did not end");
    let g = group(&got, 1);
    assert_ne!(g["state"], "running", "{g}");
    assert_ne!(g["state"], "carried", "{g}");
}

/// A closed issue's goal waiting only on its closed groups' PRs is not ended while a PR can't be read (here signed
/// out): it may have merged, and an ended goal could never be done.
#[tokio::test]
async fn a_closed_issue_leaves_its_goal_while_a_pr_cant_be_read() {
    let a = setup().await;
    let (goal, issue) = ready_goal(&a).await;
    let pool = a.pool().await;
    sqlx::query(
        "UPDATE goal_groups SET state = 'closed', pr_number = 1, pr_url = 'http://forge.test/rh/anvil/pulls/1' \
         WHERE goal_id = ?",
    )
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    a.ok(
        "IssueService/SetIssueState",
        json!({
            "id": issue, "state": "closed",
            "evidenceKind": "note", "evidence": "Merged."
        }),
    )
    .await;
    // An ending takes well under a second here: wait past it, then look.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "ready", "{got}");
}

/// A goal ended by its issue's close has no group still to do: a closed group's PR merging later removes its
/// worktree, though group 2 never started.
#[tokio::test]
async fn a_closed_issue_goals_merged_group_removes_its_worktree() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let issue = get_goal(&a, &goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    assert!(wt.is_dir());
    let url = "http://forge.test/rh/anvil/pulls/5";
    shared.lock().unwrap().prs.push(support::pr(
        "http://forge.test",
        "rh/anvil",
        5,
        "me",
        "2026-12-08T00:00:00Z",
        "abc",
    ));
    // Group 1 closed with its PR open; group 2 not started.
    let pool = a.pool().await;
    sqlx::query(
        "UPDATE goal_groups SET state = 'closed', pr_number = 5, pr_url = ? WHERE goal_id = ? AND n = 1",
    )
    .bind(url)
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    a.ok(
        "IssueService/SetIssueState",
        json!({
            "id": issue, "state": "closed",
            "evidenceKind": "note", "evidence": "Not needed."
        }),
    )
    .await;
    let wait = async {
        loop {
            if get_goal(&a, &goal).await["goal"]["progress"] == "ended" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .expect("the closed issue's goal did not end");
    assert!(wt.is_dir(), "kept while its PR is open");

    for pr in &mut shared.lock().unwrap().prs {
        if pr["number"] == 5 {
            pr["merged"] = json!(true);
        }
    }
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "done", "{got}");
    assert!(
        !wt.exists(),
        "merged, and no group of the ended goal needs it"
    );
}

/// The issue's comments carry decisions: the setup prompt names the issue's id and lists them after the body, oldest
/// first, each with its date and author, for a new goal and for one that continues another.
#[tokio::test]
async fn a_setup_prompt_has_the_issues_id_and_comments() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": issue, "body": "Decided: keep the old endpoint." }),
    )
    .await;
    let other = start(&a, a.work.path(), "issue").await;
    let said = a
        .tool(
            &other,
            "issue_comment",
            json!({ "id": issue, "body": "Measured: 4s per review." }),
        )
        .await
        .unwrap();
    assert!(said.contains("commented"), "{said}");
    let check = |prompt: &str| {
        assert!(prompt.contains(&issue), "the issue's id: {prompt}");
        let (reader, session) = (
            prompt
                .find("the reader\n\nDecided: keep the old endpoint.")
                .expect(prompt),
            prompt
                .find(&format!("session {other}\n\nMeasured: 4s per review."))
                .expect(prompt),
        );
        assert!(
            prompt.find("Reviews are slow.").unwrap() < reader && reader < session,
            "after the body, oldest first: {prompt}"
        );
        assert!(
            regex_like_date(&prompt[..reader]),
            "each with its date: {prompt}"
        );
    };
    let (goal, session) = start_setup(&a, &issue).await;
    let s = session_until(&a.base, &session, |_| true).await;
    check(s["prompt"].as_str().unwrap());

    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    sqlx::query("UPDATE goals SET progress = 'ended', ended_reason = 'scope changed' WHERE id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let r = a
        .ok(
            "GoalService/ContinueGoal",
            json!({ "id": goal, "kind": "claude" }),
        )
        .await;
    let s = session_until(&a.base, r["sessionId"].as_str().unwrap(), |_| true).await;
    check(s["prompt"].as_str().unwrap());
}

/// pi's setup session is held to reading by its OS sandbox and Anvil's pi extension, not by its prompt: no prompt-only
/// rule.
#[tokio::test]
async fn a_pi_setup_prompt_has_no_prompt_only_rule() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let r = a
        .ok(
            "GoalService/StartSetup",
            json!({ "issueId": issue, "kind": "pi" }),
        )
        .await;
    let s = session_until(&a.base, r["sessionId"].as_str().unwrap(), |_| true).await;
    let prompt = s["prompt"].as_str().unwrap();
    assert!(!prompt.contains("You write no files"), "{prompt}");
}

/// A plan's References (outside checkouts, docs) reach every group's brief, so its session reads them instead of
/// searching the disk.
#[tokio::test]
async fn every_brief_repeats_the_plans_references() {
    let a = setup().await;
    let plan = format!(
        "{GROUPS}\n## References\n\n- ../itsaplan at 1a2b3c4: the lanes API\n- docs/lanes.md\n\n## Risks\n\n- none\n"
    );
    let (goal, slug) = ready_with(&a, &plan).await;
    start_group(&a, &goal, 1).await;
    let brief = std::fs::read_to_string(
        worktree(&a, &goal, 1).join(format!(".anvil-goals/{slug}/brief.md")),
    )
    .unwrap();
    assert!(
        brief.contains(
            "## References\n\n- ../itsaplan at 1a2b3c4: the lanes API\n- docs/lanes.md\n"
        ) && !brief.contains("- none"),
        "{brief}"
    );
}

/// A step that cites a path the repository doesn't have is refused, naming its line and the path, unless the step
/// says it makes it; a path that exists passes, quoted or not, with or without a line number.
#[tokio::test]
async fn a_step_citing_a_missing_file_is_refused() {
    let a = setup().await;
    repository(&a);
    std::fs::create_dir_all(a.work.path().join("src")).unwrap();
    std::fs::write(a.work.path().join("src/lib.rs"), "").unwrap();
    // Committed: the plan's paths are checked in the goal's worktree, made from the default branch.
    git(a.work.path(), &["add", "src/lib.rs"]);
    git(a.work.path(), &["commit", "-q", "-m", "Lib"]);
    git(a.work.path(), &["push", "-q", "origin", "main"]);
    let issue = issue(&a, true).await;
    let (_, session) = start_setup(&a, &issue).await;
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    let plan = |step: &str| {
        format!(
            "# Plan: p\n\n## Group 1: One\n\nFacts: 1, 2\n\n- [ ] Edit `src/lib.rs:3` and src/lib.rs — verify: `true`\n\
             - [ ] {step} — verify: `test -f src/missing.rs`\n"
        )
    };
    let got = a
        .tool(
            &session,
            "propose_plan",
            json!({ "markdown": plan("Fill `src/missing.rs` and docs/gone.md") }),
        )
        .await
        .unwrap();
    assert!(got.starts_with("refused"), "{got}");
    assert!(
        got.contains("line 8 (Group 1): This step cites `src/missing.rs`")
            && got.contains("line 8 (Group 1): This step cites `docs/gone.md`")
            && !got.contains("src/lib.rs"),
        "{got}"
    );
    let p = a.tool(
        &session,
        "propose_plan",
        json!({ "markdown": plan("Create `src/missing.rs`, a new module") }),
    );
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    let got = p.await.unwrap();
    assert!(got.starts_with("approved"), "{got}");
}

/// A `YYYY-MM-DD HH:MM` date just before the end of `text` (the comment heading's).
fn regex_like_date(text: &str) -> bool {
    let line = text.lines().last().unwrap_or_default();
    let date = line.trim_start_matches("### ");
    date.len() > 16
        && date[..16].chars().enumerate().all(|(i, c)| match i {
            4 | 7 => c == '-',
            10 => c == ' ',
            13 => c == ':',
            _ => c.is_ascii_digit(),
        })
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
    // Written as a correction issue of the goal, by the reader (goals/workflow-in-app, fact 14).
    let (ty, replaces, actor): (String, String, String) = sqlx::query_as(
        "SELECT i.type, i.replaces, e.actor FROM issues i JOIN events e ON e.subject = 'issue' AND e.subject_id = i.id \
         AND e.action = 'created' WHERE i.goal_id = ?",
    )
    .bind(&goal_id)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(
        (ty.as_str(), replaces.as_str(), actor.as_str()),
        ("correction", "Show a progress bar", "reader")
    );
}

// Group sessions (goals/group-sessions PR 3a).

pub(crate) const GROUPS: &str = "# Plan: two files

## Group 1: First file

Facts: 1
Leaves main working: unused. Nothing reads it yet.

- [ ] Write a.txt — verify: `test -f a.txt`
- [ ] Look at it — verify: evidence

## Group 2: Second file

Facts: 2
Leaves main working: complete. It is the last part.

- [ ] Write b.txt — verify: `test -f b.txt`
";

const ME: &str = "me@example.com";

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// `a.work` as a repository with one commit on main, pushed to a bare `origin` beside it.
pub(crate) fn repository(a: &Anvil) -> String {
    let work = a.work.path();
    let origin = a.dir.path().join("origin.git");
    git(
        a.dir.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            origin.to_str().unwrap(),
        ],
    );
    git(work, &["init", "-q", "-b", "main"]);
    git(work, &["config", "user.email", ME]);
    git(work, &["config", "user.name", "Me"]);
    std::fs::write(work.join("README"), "hello\n").unwrap();
    git(work, &["add", "README"]);
    git(work, &["commit", "-q", "-m", "First"]);
    git(work, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(work, &["push", "-q", "-u", "origin", "main"]);
    git(work, &["remote", "set-head", "origin", "main"]);
    git(work, &["rev-parse", "HEAD"])
}

/// A goal with GROUPS, ready, in a repository: its id and slug.
pub(crate) async fn ready_groups(a: &Anvil) -> (String, String) {
    ready_with(a, GROUPS).await
}

/// A goal with `plan`, ready, in a repository: its id and slug.
pub(crate) async fn ready_with(a: &Anvil, plan: &str) -> (String, String) {
    repository(a);
    ready_here(a, plan).await
}

/// A goal with `plan`, ready, in the repository as it is: its id and slug.
pub(crate) async fn ready_here(a: &Anvil, plan: &str) -> (String, String) {
    let issue = issue(a, true).await;
    ready_on(a, &issue, plan).await
}

/// A goal with `plan` on `issue`, ready: its id and slug.
async fn ready_on(a: &Anvil, issue: &str, plan: &str) -> (String, String) {
    let (goal, session) = start_setup(a, issue).await;
    through_plan_with(a, &session, "DECISION_APPROVE", plan).await;
    set_aside(a, &session).await;
    let slug = get_goal(a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    (goal, slug)
}

/// Starts group `n` and walks it through its plan stage: its work session proposes the outline as the group's plan, and
/// it is approved. That session, which builds it.
pub(crate) async fn start_group(a: &Anvil, goal: &str, n: i32) -> String {
    let plan = start_group_planning(a, goal, n).await;
    let markdown = outline_plan(a, goal, n).await;
    approve_group_plan(a, goal, n, &plan, &markdown).await
}

/// The group's outline in the plan template, as its work session would propose it unchanged: its accepted facts as the
/// brief words them, proved by every step.
pub(crate) async fn outline_plan(a: &Anvil, goal: &str, n: i32) -> String {
    // A group works in the latest worktree its goal still has: its own, or the earlier group's it shares.
    let cwd = (1..=n as u32)
        .rev()
        .map(|m| worktree(a, goal, m))
        .find(|w| w.join(".anvil-goals").is_dir())
        .unwrap();
    let slug = get_goal(a, goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let brief = std::fs::read_to_string(
        Path::new(&cwd)
            .join(".anvil-goals")
            .join(&slug)
            .join("brief.md"),
    )
    .unwrap();
    let facts: Vec<(String, String)> = brief
        .split("### Facts this group makes true")
        .nth(1)
        .unwrap_or_default()
        .split("\n###")
        .next()
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            l.strip_prefix("- ")?
                .split_once(':')
                .map(|(id, text)| (id.to_owned(), text.trim().to_owned()))
        })
        .collect();
    let steps = group(&get_goal(a, goal).await, i64::from(n))["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ids: Vec<&str> = steps.iter().map(|s| s["id"].as_str().unwrap()).collect();
    let mut md = String::from("## Context\n\nThe repository as it is: README:1.\n\n## Facts\n\n");
    for (id, text) in &facts {
        md += &format!("- Fact {id}: {text} — proved by: {}\n", ids.join(", "));
    }
    md += "- The repository has a README — source: README:1\n\n## Steps\n\n";
    for s in &steps {
        let verify = s["verify"].as_str().unwrap_or_default();
        let verify = if verify.is_empty() {
            "evidence".to_owned()
        } else {
            format!("`{verify}`")
        };
        md += &format!("- [ ] {} — verify: {verify}\n", s["text"].as_str().unwrap());
    }
    md + "\n## Risks\n\nNone.\n"
}

/// The plan session `plan` proposes `markdown` and the reader approves it: the group session that builds it.
pub(crate) async fn approve_group_plan(
    a: &Anvil,
    goal: &str,
    n: i32,
    plan: &str,
    markdown: &str,
) -> String {
    let mut call = a.tool(plan, "propose_steps", json!({ "markdown": markdown }));
    // The goal plan's own group is approved at once; a plan that departs from it waits for a decision.
    let reply = tokio::select! {
        _ = waiting(a, plan, "draft") => {
            decide(a, plan, "DECISION_APPROVE", "", Value::Null).await;
            call.await.unwrap()
        }
        reply = &mut call => reply.unwrap(),
    };
    assert!(reply.starts_with("approved"), "{reply}\n\n{markdown}");
    let g = group(&get_goal(a, goal).await, i64::from(n));
    assert_eq!(
        g["sessionId"], plan,
        "the session that planned it builds it: {g}"
    );
    plan.to_owned()
}

/// Group `n`, started by another session (a repository session's group_start, or the group before it finishing), is in
/// its plan stage: its plan session proposes the outline and the reader approves it. The session that builds it.
pub(crate) async fn approve_planned(a: &Anvil, goal: &str, n: i32) -> String {
    let plan = group(&get_goal(a, goal).await, i64::from(n))["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let markdown = outline_plan(a, goal, n).await;
    approve_group_plan(a, goal, n, &plan, &markdown).await
}

/// Starts group `n`: its plan session's id.
pub(crate) async fn start_group_planning(a: &Anvil, goal: &str, n: i32) -> String {
    let r = a
        .ok(
            "GoalService/StartGroup",
            json!({ "goalId": goal, "n": n, "kind": "claude" }),
        )
        .await;
    r["sessionId"].as_str().unwrap().to_owned()
}

/// Claude Code's `ExitPlanMode` hook with `plan`, in the background: what the hook prints once the reader decides.
fn plan_hook(a: &Anvil, session: &str, plan: &str) -> tokio::task::JoinHandle<Value> {
    let (socket, token, session) = (a.socket(), a.token(), session.to_owned());
    let input = json!({ "tool_name": "ExitPlanMode", "tool_input": { "plan": plan } });
    tokio::spawn(
        async move { support::hook("plan", &socket, Some(&token), &session, &input).await },
    )
}

pub(crate) fn group(got: &Value, n: i64) -> Value {
    got["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["n"] == n)
        .unwrap()
        .clone()
}

pub(crate) fn worktree(a: &Anvil, goal: &str, n: u32) -> std::path::PathBuf {
    let name = a.work.path().file_name().unwrap().to_owned();
    let of = a
        .dir
        .path()
        .join("worktrees")
        .join(goal)
        .join(n.to_string());
    // Named after its repository, which need not be `a.work`.
    let made = std::fs::read_dir(&of)
        .ok()
        .and_then(|mut d| Some(d.next()?.ok()?.path()));
    made.unwrap_or_else(|| of.join(name))
}

#[tokio::test]
async fn groups_start_in_order_in_their_own_worktree_and_each_step_needs_its_verify() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let got = get_goal(&a, &goal).await;
    assert!(group(&got, 1)["locked"].is_null(), "{got}");
    let why = a
        .refused(
            "GoalService/StartGroup",
            json!({ "goalId": goal, "n": 2, "kind": "claude" }),
        )
        .await;
    assert!(why.contains("when group 1 closes"), "{why}");

    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    assert_eq!(git(&wt, &["branch", "--show-current"]), format!("{slug}-1"));
    assert_eq!(
        git(&wt, &["rev-parse", "HEAD"]),
        git(a.work.path(), &["rev-parse", "origin/main"]),
        "from the fetched default branch"
    );
    let brief = std::fs::read_to_string(wt.join(format!(".anvil-goals/{slug}/brief.md"))).unwrap();
    assert!(
        brief.contains("1.1 Write a.txt — verify: `test -f a.txt`"),
        "{brief}"
    );
    assert!(wt.join(format!(".anvil-goals/{slug}/plan.md")).exists());
    assert_eq!(
        git(&wt, &["status", "--porcelain"]),
        "",
        "the goal's copy stays out of Git"
    );
    let s = session_until(&a.base, &session, |s| {
        s["steps"].as_array().is_some_and(|st| st.len() == 2)
    })
    .await;
    assert_eq!(
        (s["purpose"].as_str(), s["goalId"].as_str()),
        (Some("work"), Some(goal.as_str()))
    );
    let again = a
        .refused(
            "GoalService/StartGroup",
            json!({ "goalId": goal, "n": 1, "kind": "claude" }),
        )
        .await;
    assert!(again.contains("Running"), "{again}");

    let token = a.token();
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), token.clone(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let status: Value = serde_json::from_str(&tool("group_status", json!({})).await).unwrap();
    assert_eq!(status["next"], "1.1", "{status}");
    let r = tool("complete_step", json!({ "id": "1.2" })).await;
    assert!(r.contains("not next"), "{r}");
    let r = a
        .refused(
            "GoalService/TickStep",
            json!({ "goalId": goal, "stepId": "1.1" }),
        )
        .await;
    assert!(
        r.contains("only with a reason"),
        "the reader cannot tick a checked step without a reason: {r}"
    );
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("failed"), "a.txt is missing: {r}");
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool("complete_step", json!({ "id": "1.2" })).await;
    assert!(r.contains("manual"), "{r}");
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;
    let r = tool(
        "record_deviation",
        json!({ "text": "a.txt holds one line" }),
    )
    .await;
    assert_eq!(r, "recorded.");
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);
    let r = tool("finish_group", json!({ "notes": "Adds a.txt." })).await;
    assert!(r.starts_with("finished"), "{r}");
    let got = get_goal(&a, &goal).await;
    let g1 = group(&got, 1);
    assert_eq!(
        (g1["state"].as_str(), g1["notes"].as_str()),
        (Some("closed"), Some("Adds a.txt."))
    );
    assert!(
        got["markdown"]
            .as_str()
            .unwrap()
            .contains("Notes: Adds a.txt.")
    );

    // The tools are a group session's only.
    let other = start(&a, a.work.path(), "issue").await;
    let r = mcp(
        &a.socket(),
        &token,
        &other,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.contains("only in a running goal work session"), "{r}");
    a.refused(
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": a.work.path(), "purpose": "group" }),
    )
    .await;
}

/// The inbox once `ok` holds for it.
async fn inbox_until(a: &Anvil, ok: impl Fn(&Value) -> bool) -> Value {
    let mut rx = stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            if ok(&m) {
                return m;
            }
        }
        panic!("the inbox stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the inbox never got there")
}

/// A group session ticks a manual step itself, with what it checked: nothing reaches the reader.
#[tokio::test]
async fn a_group_session_ticks_a_manual_step_with_its_evidence() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    std::fs::write(worktree(&a, &goal, 1).join("a.txt"), "a\n").unwrap();
    let token = a.token();
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), token.clone(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(
        "complete_step",
        json!({ "id": "1.2", "evidence": "a.txt says a." }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let step = group(&get_goal(&a, &goal).await, 1)["steps"][1].clone();
    assert_eq!(step["output"], "a.txt says a.", "{step}");
    let inbox = inbox_until(&a, |_| true).await;
    assert!(
        inbox["steps"].as_array().is_none_or(Vec::is_empty),
        "{inbox}"
    );
}

/// The last run_tests made for a manual step is kept with it, on the goal page and beside the terminal. A run made
/// before the plan is approved or while a verify step is next is for none, and a step ticked with no run has none.
#[tokio::test]
async fn an_evidence_step_keeps_the_test_run_behind_it() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    fake_container(a.work.path(), "exec \"$@\"");
    let session = start_group_planning(&a, &goal, 1).await;
    let run = |cmd: &str| a.tool(&session, "run_tests", json!({ "command": cmd }));
    let step = async |i: usize| group(&get_goal(&a, &goal).await, 1)["steps"][i].clone();
    let r = run("echo planning").await.unwrap();
    assert!(r.starts_with("passed"), "{r}");
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&session, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &session, "draft").await;
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_APPROVE", "feedback": "",
                "json": "", "conditions": ["Look again."] }),
    )
    .await;
    assert!(call.await.unwrap().starts_with("approved"));

    std::fs::write(worktree(&a, &goal, 1).join("a.txt"), "a\n").unwrap();
    let r = run("echo early").await.unwrap();
    assert!(r.starts_with("passed"), "{r}");
    let tick = |args: Value| a.tool(&session, "complete_step", args);
    let r = tick(json!({ "id": "1.1" })).await.unwrap();
    assert!(r.starts_with("passed"), "{r}");
    for i in [0, 1] {
        let s = step(i).await;
        assert!(s["run"].is_null(), "{s}");
    }

    // The last run wins, a failed one included.
    run("echo one").await.unwrap();
    let s = step(1).await;
    assert_eq!(s["run"]["passed"], true, "{s}");
    run("echo two; exit 4").await.unwrap();
    let r = tick(json!({ "id": "1.2", "evidence": "It ran." }))
        .await
        .unwrap();
    assert!(r.starts_with("passed"), "{r}");
    let beside = session_until(&a.base, &session, |s| s["steps"][1]["doneMs"].is_string()).await;
    for s in [step(1).await, beside["steps"][1].clone()] {
        assert_eq!(s["output"], "It ran.", "{s}");
        assert_eq!(s["run"]["command"], "echo two; exit 4", "{s}");
        assert!(s["run"]["passed"].is_null(), "{s}");
        assert!(s["run"]["output"].as_str().unwrap().contains("two"), "{s}");
    }

    let r = tick(json!({ "id": "1.3", "evidence": "Looked." }))
        .await
        .unwrap();
    assert!(r.starts_with("passed"), "{r}");
    let s = step(2).await;
    assert_eq!(s["output"], "Looked.", "{s}");
    assert!(s["run"].is_null(), "{s}");
}

/// A step ticked while its run goes keeps no run, and the ledger says none was kept.
#[tokio::test]
async fn a_step_ticked_during_its_test_run_keeps_none() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    fake_container(a.work.path(), "exec \"$@\"");
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = a.tool(&session, "complete_step", json!({ "id": "1.1" }));
    assert!(r.await.unwrap().starts_with("passed"));

    let wait = "for _ in $(seq 100); do [ -f go ] && exit 0; sleep 0.1; done; exit 1";
    let run = a.tool(&session, "run_tests", json!({ "command": wait }));
    session_until(&a.base, &session, |s| s["finishing"] == "tests").await;
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;
    std::fs::write(wt.join("go"), "").unwrap();
    let r = run.await.unwrap();
    assert!(r.starts_with("passed"), "{r}");

    let s = group(&get_goal(&a, &goal).await, 1)["steps"][1].clone();
    assert!(s["doneMs"].is_string() && s["run"].is_null(), "{s}");
    let kept: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject_id = ? AND action = 'step_run'",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(kept, 0);
}

/// 28e7c740: with a point of contact running, a manual step's ask goes to it, not to the reader's inbox.
#[tokio::test]
async fn a_manual_steps_ask_goes_to_the_point_of_contact() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    std::fs::write(worktree(&a, &goal, 1).join("a.txt"), "a\n").unwrap();
    let contact = start_repo(&a, "claude", a.work.path()).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE" } } }),
    )
    .await;
    let token = a.token();
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), token.clone(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(
        "complete_step",
        json!({ "id": "1.2", "ask": "Open **a.txt** and read it." }),
    )
    .await;
    assert!(
        r.contains("point of contact") && r.contains(&contact),
        "{r}"
    );
    let inbox = inbox_until(&a, |_| true).await;
    assert!(
        inbox["steps"].as_array().is_none_or(Vec::is_empty),
        "no card for the reader: {inbox}"
    );
}

/// A group session that can't check a manual step asks the reader, saying what to check: its ask is an inbox card
/// until the step is ticked.
#[tokio::test]
async fn a_manual_step_the_session_stops_on_waits_in_the_inbox_until_ticked() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    std::fs::write(worktree(&a, &goal, 1).join("a.txt"), "a\n").unwrap();
    let token = a.token();
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), token.clone(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let none = inbox_until(&a, |_| true).await;
    assert!(
        none["steps"].as_array().is_none_or(Vec::is_empty),
        "the next step being manual isn't a card until the session stops on it: {none}"
    );

    let r = tool("complete_step", json!({ "id": "1.2" })).await;
    assert!(
        r.contains("with `evidence`") && r.contains("with `ask`"),
        "without either, the session is told to check it itself, or ask only if it can't: {r}"
    );
    let r = tool(
        "complete_step",
        json!({ "id": "1.2", "ask": "Open **a.txt** and read it." }),
    )
    .await;
    assert!(r.contains("in the reader's inbox"), "{r}");
    let inbox = inbox_until(&a, |m| m["steps"].as_array().is_some_and(|s| !s.is_empty())).await;
    let step = &inbox["steps"][0];
    assert_eq!(
        (
            step["goalId"].as_str(),
            step["stepId"].as_str(),
            step["groupN"].as_i64()
        ),
        (Some(goal.as_str()), Some("1.2"), Some(1)),
        "{inbox}"
    );
    assert!(
        !step["text"].as_str().unwrap_or_default().is_empty(),
        "{inbox}"
    );
    assert_eq!(step["repo"], a.work.path().to_str().unwrap(), "{inbox}");
    assert_eq!(step["ask"], "Open **a.txt** and read it.", "{inbox}");
    assert!(
        step["askHtml"]
            .as_str()
            .unwrap_or_default()
            .contains("<strong>a.txt</strong>"),
        "{inbox}"
    );
    assert_eq!(step["sessionId"], session.as_str(), "{inbox}");

    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2", "reason": "Looked: it reads a" }),
    )
    .await;
    inbox_until(&a, |m| m["steps"].as_array().is_none_or(Vec::is_empty)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        group(&got, 1)["steps"][1]["tickedReason"],
        "Looked: it reads a",
        "the reader's note is kept, for the PR: {got}"
    );
}

#[tokio::test]
async fn group_done_ends_a_running_group_and_the_next_starts_in_its_session() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);

    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "done", "{got}");
    assert!(wt.exists(), "the goal's worktree stays for its next group");
    still_working(&a, &session).await;
    assert_eq!(
        start_group(&a, &goal, 2).await,
        session,
        "and so does its session"
    );
    assert_eq!(
        group_worktree(&a, &goal, 2).await,
        wt,
        "group 2 works in it"
    );
    let r = a
        .refused("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    assert!(r.contains("already done"), "{r}");
}

#[tokio::test]
async fn close_checks_the_tree_and_the_commits_and_the_next_group_goes_on_in_the_same_session() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let token = a.token();
    let r = mcp(
        &a.socket(),
        &token,
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;

    let close = || a.refused("TerminalService/CloseSession", json!({ "id": session }));
    let r = close().await;
    assert!(r.contains("finish_group has not passed"), "{r}");
    let r = finish(&a, &session, "").await;
    assert!(r.contains("Commit or remove") && r.contains("a.txt"), "{r}");
    git(&wt, &["add", "a.txt"]);
    git(
        &wt,
        &[
            "-c",
            "user.email=other@example.com",
            "commit",
            "-q",
            "-m",
            "Add a",
            "--author",
            "Other <other@example.com>",
        ],
    );
    // finish_group checks the commits as Close does, before anything is pushed, and says why it refuses.
    let r = finish(&a, &session, "").await;
    assert!(
        r.contains("Refused: rewrite") && r.contains("authored by other@example.com"),
        "{r}"
    );
    git(
        &wt,
        &[
            "commit",
            "-q",
            "--amend",
            "--reset-author",
            "-m",
            "Add a\n\nCo-Authored-By: Bot <bot@example.com>",
        ],
    );
    let r = finish(&a, &session, "").await;
    assert!(r.contains("Co-Authored-By"), "{r}");
    git(&wt, &["commit", "-q", "--amend", "-m", "Add a"]);
    let r = close().await;
    assert!(r.contains("finish_group has not passed"), "{r}");
    std::fs::write(wt.join("late.txt"), "late\n").unwrap();
    let r = finish(&a, &session, "").await;
    assert!(
        r.contains("Commit or remove") && r.contains("late.txt"),
        "{r}"
    );
    std::fs::remove_file(wt.join("late.txt")).unwrap();
    finished(&a, &session).await;
    // The worktree stays, on its branch, for a fix after Close.
    assert_eq!(
        git(&wt, &["branch", "--show-current"]),
        format!("{slug}-1"),
        "a closed group keeps its worktree"
    );
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed");
    // The goal's next group went on at once, through its plan stage, then in the same session, worktree and branch: no
    // PR merge, no Start.
    assert_eq!(approve_planned(&a, &goal, 2).await, session);
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        (
            group(&got, 2)["state"].as_str(),
            group(&got, 2)["sessionId"].as_str()
        ),
        (Some("running"), Some(session.as_str())),
        "{got}"
    );
    assert_eq!(group(&got, 2)["branch"], format!("{slug}-1"));
    let (second, wt2) = (session.clone(), wt.clone());
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        (
            group(&got, 1)["state"].as_str(),
            group(&got, 1)["doneBy"].as_str()
        ),
        (Some("done"), Some("reader"))
    );
    assert!(wt.exists(), "the goal's worktree stays for group 2");
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "ready");

    // The last group done: the goal is done.
    std::fs::write(wt2.join("b.txt"), "b\n").unwrap();
    git(&wt2, &["add", "b.txt"]);
    git(&wt2, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &token,
        &second,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    finished(&a, &second).await;
    // The last group: the work session stays until its worktree goes.
    still_working(&a, &second).await;
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 2 }))
        .await;
    session_until(&a.base, &second, |s| s["state"] == "closed").await;
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    assert!(!wt.exists(), "the goal done: its worktree goes");
}

#[tokio::test]
async fn cancel_saves_committed_and_uncommitted_work_as_a_patch_and_resets_the_group() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "committed\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);
    std::fs::write(wt.join("c.txt"), "not committed\n").unwrap();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");

    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let got = get_goal(&a, &goal).await;
    let g1 = group(&got, 1);
    assert_eq!(g1["state"], "not_started", "{g1}");
    assert!(
        g1["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["doneMs"].is_null()),
        "{g1}"
    );
    let patch = std::fs::read_to_string(g1["patchPath"].as_str().unwrap()).unwrap();
    assert!(
        patch.contains("+committed") && patch.contains("+not committed"),
        "{patch}"
    );
    assert!(!wt.exists());
    assert_eq!(
        git(a.work.path(), &["branch", "--list", &format!("{slug}-1")]),
        ""
    );
    let again = start_group(&a, &goal, 1).await;
    assert!(
        !worktree(&a, &goal, 1).join("a.txt").exists(),
        "a restart starts clean"
    );

    // Two Cancels from the same base with no commit (the same HEAD) keep both patches.
    std::fs::write(worktree(&a, &goal, 1).join("x.txt"), "x\n").unwrap();
    a.ok("TerminalService/CancelSession", json!({ "id": again }))
        .await;
    let third = start_group(&a, &goal, 1).await;
    std::fs::write(worktree(&a, &goal, 1).join("y.txt"), "y\n").unwrap();
    a.ok("TerminalService/CancelSession", json!({ "id": third }))
        .await;
    let patches: Vec<String> = std::fs::read_dir(a.dir.path().join("patches"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert_eq!(patches.len(), 3, "{patches:?}");
    assert!(patches.iter().any(|p| p.contains("+x")) && patches.iter().any(|p| p.contains("+y")));
}

/// Signed in against the Forgejo mock, a goal ready to run whose origin names `rh/anvil` there; fetches and pushes
/// go to the bare repository beside it.
pub(crate) async fn ready_groups_on_forgejo(a: &Anvil) -> (String, String, support::Shared) {
    repository(a);
    let shared = on_forgejo(a).await;
    let (goal, slug) = ready_here(a, GROUPS).await;
    (goal, slug, shared)
}

/// Group 1's work committed and its steps done, from `session`.
pub(crate) async fn group_one_done(a: &Anvil, goal: &str, session: &str, file: &str) {
    let wt = worktree(a, goal, 1);
    std::fs::write(wt.join("a.txt"), file).unwrap();
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;
}

pub(crate) async fn finish(a: &Anvil, session: &str, notes: &str) -> String {
    mcp(
        &a.socket(),
        &a.token(),
        session,
        "finish_group",
        json!({ "notes": notes }),
    )
    .await
}

/// finish_group passes (the clean review): Close may follow.
pub(crate) async fn finished(a: &Anvil, session: &str) {
    let r = finish(a, session, "").await;
    assert!(r.starts_with("finished"), "{r}");
}

/// A group with no commits since its base (its work landed elsewhere) finishes at once: no push, no review.
#[tokio::test]
async fn finish_group_with_no_commits_pushes_nothing_and_runs_no_review() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let wt = worktree(&a, &goal, 1);
    git(&wt, &["reset", "-q", "--hard", "origin/main"]);

    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished: no commits"), "{r}");
    assert_eq!(a.reviews(), "", "no review started");
}

/// A review session cancelled from the dock ends finish_group with the reader's Stop and CI state, and no other
/// review starts.
#[tokio::test]
async fn a_review_session_cancelled_ends_finish_group_and_starts_no_other() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    a.ok("TerminalService/CancelSession", json!({ "id": review }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("the call ends with the review session")
        .unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
    // Nothing runs after the call: no second review session was started.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(a.reviews().lines().count(), 1, "{}", a.reviews());
}

/// Starts finish_group, stops its first review from the goal page, and returns that review's id and CLI conversation id.
async fn stopped_first_review(a: &Anvil, goal: &str, session: &str) -> (String, String) {
    let call = a.tool(session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("Stop ends the wait")
        .unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;
    let conversation: String =
        sqlx::query_scalar("SELECT agent_session_id FROM terminals WHERE id = ?")
            .bind(&review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert!(
        !conversation.is_empty(),
        "a review keeps its conversation id"
    );
    (review, conversation)
}

/// A review terminal's `argv` and `agent_session_id`.
async fn review_terminal(a: &Anvil, session: &str) -> (Vec<String>, String) {
    let (argv, agent): (String, String) =
        sqlx::query_as("SELECT argv, agent_session_id FROM terminals WHERE id = ?")
            .bind(session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    (serde_json::from_str(&argv).unwrap(), agent)
}

/// Group `n`'s review stages on the goal: their JSON.
fn review_stages(got: &Value, n: i64) -> Vec<Value> {
    got["stages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["stage"] == "review")
        .map(|s| serde_json::from_str::<Value>(s["json"].as_str().unwrap()).unwrap())
        .filter(|j| j["group"] == n)
        .collect()
}

#[tokio::test]
async fn finish_group_reviews_against_the_group_base() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(
        r.contains("The review found")
            && r.contains("a.txt loses its first value.")
            && r.contains("Committed changes vs `main`")
            && r.contains("record_verdicts"),
        "{r}"
    );
    assert!(
        !r.contains("Do not change any code"),
        "the reader's hand-off suffix is not the session's: {r}"
    );
    let (_, brief) = a.review_session(0).await;
    assert!(
        brief.contains("Use the reviewer skill") && brief.contains("git diff main.."),
        "the review session reads the group's commits against its base: {brief}"
    );
    assert!(
        !brief.contains("Adds a.txt."),
        "a builder's notes never reach the review session: {brief}"
    );
    assert!(
        brief.contains("## The group's facts\n\n- 1: ") && !brief.contains("- 2: "),
        "the group's own facts only: {brief}"
    );
    assert!(
        brief.contains("### 1.1 Write a.txt") && brief.contains("Check: `test -f a.txt`"),
        "its steps with their checks: {brief}"
    );
    let got = get_goal(&a, &goal).await;
    let stages = review_stages(&got, 1);
    assert_eq!(stages.len(), 1, "{got}");
    assert!(
        stages[0]["findings"]
            .as_str()
            .unwrap()
            .contains("a.txt loses its first value.")
    );
    assert_eq!(stages[0]["session"], session.as_str());
    let s = session_until(&a.base, &session, |s| s["state"] == "running").await;
    assert_ne!(s["canClose"], true, "findings first get verdicts: {s}");
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("Record your verdicts first"), "{r}");
}

/// A finding's suggested fix reaches the group's session and the goal page.
#[tokio::test]
async fn a_suggested_fix_reaches_the_groups_findings() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    a.review_reply(&FINDING.replace("first value.", "first value. Fix: keep a1 in a.txt."));
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let said = "[important] a.txt loses its first value. Fix: keep a1 in a.txt.";
    let r = finish(&a, &session, "").await;
    assert!(r.contains(said), "{r}");
    let stages = review_stages(&get_goal(&a, &goal).await, 1);
    assert!(
        stages[0]["findings"].as_str().unwrap().contains(said),
        "{stages:?}"
    );
}

/// A fact the review session rejects is an important finding the group's session answers, as any other.
#[tokio::test]
async fn a_rejected_fact_is_a_finding() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    let clean = json!({ "findings": [], "summary": { "correctness": "Correct", "explanation": "Fine.", "confidence": 0.9 } });
    let some = json!({ "output": clean, "facts": [] });
    let r = mcp(&a.socket(), &a.token(), &review, "record_review", some).await;
    assert!(
        r.contains("missing: 1"),
        "every fact of the group needs a verdict: {r}"
    );
    let other =
        json!({ "output": clean, "facts": [{ "id": "2", "verdict": "APPROVE", "evidence": "x" }] });
    let r = mcp(&a.socket(), &a.token(), &review, "record_review", other).await;
    assert!(r.contains("not one of this group's facts"), "{r}");
    let rejected = json!({ "output": clean,
        "facts": [{ "id": "1", "verdict": "REJECT", "evidence": "a.txt is never written by a test." }] });
    let r = mcp(&a.socket(), &a.token(), &review, "record_review", rejected).await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = call.await.unwrap();
    assert!(
        r.contains("[important] Fact 1 is not proven: a.txt is never written by a test.")
            && r.contains("record_verdicts"),
        "{r}"
    );
    // The session ends itself once its review is recorded.
    session_until(&a.base, &review, |s| s["state"] == "closed").await;
}

/// A review session whose CLI keeps exiting can't report: finish_group says so at once instead of waiting out the
/// review time limit, and the next call starts a new one.
#[tokio::test]
async fn a_review_session_whose_cli_keeps_exiting_fails_finish_group() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    // Review sessions run pi; its command now exits at once.
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": "sh -c 'exit 3'" } } }),
    )
    .await;
    let r = finish(&a, &session, "").await;
    assert!(r.contains("kept exiting"), "{r}");
}

/// record_review's schema names a finding's fields and holds the wording the built-in review's prompt has.
#[tokio::test]
async fn record_reviews_schema_holds_the_shared_finding_wording() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let _call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    let tools = tools(&a, &review).await;
    let tool = tools.iter().find(|t| t["name"] == "record_review").unwrap();
    let finding = &tool["inputSchema"]["properties"]["output"]["properties"]["findings"]["items"]["properties"];
    for field in ["file", "line", "end_line"] {
        assert!(finding[field].is_object(), "{field}: {finding}");
    }
    assert_eq!(
        finding["severity"]["enum"],
        json!(["important", "nit", "pre_existing"])
    );
    assert_eq!(
        finding["description"]["description"],
        anvil_core::ai::review::FINDING_DESCRIPTION
    );
    assert_eq!(
        finding["reasoning"]["description"],
        anvil_core::ai::review::FINDING_REASONING
    );
}

/// record_review works only in a review session; a group session's call is refused.
#[tokio::test]
async fn record_review_is_refused_outside_a_review_session() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let args = json!({ "output": {}, "facts": [] });
    let r = mcp(&a.socket(), &a.token(), &session, "record_review", args).await;
    assert!(r.contains("only in a review session"), "{r}");
}

/// The review session runs pi by default and Claude Code when Settings › AI › Review sessions says so.
#[tokio::test]
async fn the_review_session_runs_the_cli_settings_names() {
    for (setting, kind) in [
        (json!({}), "pi"),
        (json!({ "kind": "AGENT_KIND_CLAUDE" }), "claude"),
    ] {
        let a = setup().await;
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "reviewSession": setting } }),
        )
        .await;
        let (goal, _) = ready_groups(&a).await;
        let session = start_group(&a, &goal, 1).await;
        group_one_done(&a, &goal, &session, "a\n").await;
        finished(&a, &session).await;
        let (review, _) = a.review_session(0).await;
        let s = session_until(&a.base, &review, |_| true).await;
        assert_eq!(
            (s["kind"].as_str(), s["purpose"].as_str()),
            (Some(kind), Some("review")),
            "{s}"
        );
    }
}

#[tokio::test]
async fn verdicts_then_a_second_finish_group_reviews_nothing_and_close_follows() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let r = tool(
        "record_verdicts",
        json!({ "report": "Confirmed.", "accepted": 1 }),
    )
    .await;
    assert!(r.contains("call finish_group first"), "{r}");
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    let r = tool("record_verdicts", json!({ "report": "  ", "accepted": 0 })).await;
    assert!(r.contains("Give each finding a verdict"), "{r}");
    let r = tool(
        "record_verdicts",
        json!({ "report": "1. a.txt loses its first value: Confirmed, introduced here (a.txt:1).", "accepted": 1 }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    std::fs::write(wt.join("a.txt"), "first\na\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Keep a.txt's first value"]);

    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(
        r.starts_with("finished: no tests ran") && r.contains("group 1 is closed"),
        "{r}"
    );
    assert_eq!(
        a.reviews().lines().count(),
        1,
        "one review round: the second finish_group only runs the touched tests"
    );
    let got = get_goal(&a, &goal).await;
    let stage = &review_stages(&got, 1)[0];
    assert!(
        stage["report"].as_str().unwrap().contains("Confirmed"),
        "{stage}"
    );
    assert_eq!(stage["fixed"], json!(["Keep a.txt's first value"]));
    assert_eq!(group(&got, 1)["state"], "closed", "no Close click: {got}");
    assert_eq!(
        group(&got, 2)["state"],
        "running",
        "the next group went on: {got}"
    );
}

/// ANVIL-396: another write goes in while the second finish_group's `git log` runs. A FIFO as git's mailmap pauses each
/// `git log` until the task below, having tried its write, lets it go on (whether or not the write went in).
#[tokio::test]
async fn finish_group_holds_no_write_lock_while_git_log_runs() {
    use std::os::unix::fs::OpenOptionsExt;

    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "record_verdicts",
        json!({ "report": "1. Confirmed.", "accepted": 1 }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    std::fs::write(wt.join("a.txt"), "first\na\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Keep a.txt's first value"]);

    let fifo = a.dir.path().join("mailmap");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success());
    git(&wt, &["config", "mailmap.file", fifo.to_str().unwrap()]);
    let pool = a.pool().await;
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let tried = writes.clone();
    let releases = tokio::spawn(async move {
        loop {
            // Without a reader (a paused git) a non-blocking open for writing fails.
            let paused = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo);
            if let Ok(_git) = paused {
                let write = anvil_server::begin(&pool).await;
                tried
                    .lock()
                    .unwrap()
                    .push(write.map(drop).map_err(|e| e.to_string()));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let r = finish(&a, &session, "").await;
    releases.abort();
    let writes = writes.lock().unwrap();
    assert!(
        writes.len() >= 2 && writes.iter().all(Result::is_ok),
        "{writes:?}\n{r}"
    );
    assert!(r.starts_with("finished"), "{r}");
}

#[tokio::test]
async fn stop_cancels_finish_group() {
    // A review session that runs until it's stopped.
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, slug) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let refused = a
        .refused("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    assert!(refused.contains("not running"), "{refused}");

    // Stopped while the review runs: the review ends, nothing is stored, and the next call reviews again.
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;
    // It runs once the plan council's session has ended: they take turns on the model.
    let (review, _) = a.review_session(0).await;
    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("Stop ends the call at once")
        .unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
    assert!(review_stages(&get_goal(&a, &goal).await, 1).is_empty());
    assert_eq!(git(&wt, &["branch", "--show-current"]), format!("{slug}-1"));
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;

    // Cancel while finish_group runs stops it too.
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("Cancel ends the call at once")
        .unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
    let g1 = group(&get_goal(&a, &goal).await, 1);
    assert!(g1["finishing"].is_null(), "{g1}");
}

#[tokio::test]
async fn finish_group_with_a_clean_review_closes_the_group() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(
        r.starts_with("finished") && r.contains("the review found nothing"),
        "{r}"
    );
    let got = get_goal(&a, &goal).await;
    assert_eq!(review_stages(&got, 1)[0]["findings"], "");
    assert_eq!(
        group(&got, 1)["state"],
        "closed",
        "closed by the finish: {got}"
    );
}

/// A step whose verify can't pass (a command wrong for the platform) blocks nothing for good: the reader ticks it
/// with a reason, and the PR says it was ticked, never that its verify passed.
#[tokio::test]
async fn the_reader_ticks_a_step_past_its_verify_only_with_a_reason_and_the_page_says_so() {
    let a = setup().await;
    let (goal, _slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);

    // 1.1's verify (`test -f a.txt`) fails: no reason, no tick.
    let r = a
        .refused(
            "GoalService/TickStep",
            json!({ "goalId": goal, "stepId": "1.1", "reason": "  " }),
        )
        .await;
    assert!(r.contains("only with a reason"), "{r}");
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.1", "reason": "BSD wc pads its count" }),
    )
    .await;
    let got = get_goal(&a, &goal).await;
    let step = &group(&got, 1)["steps"][0];
    assert_eq!(
        (step["id"].as_str(), step["tickedReason"].as_str()),
        (Some("1.1"), Some("BSD wc pads its count")),
        "{got}"
    );
    assert!(step["doneMs"].as_str().is_some_and(|d| d != "0"), "{step}");
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;

    let token = a.token();
    let r = mcp(
        &a.socket(),
        &token,
        &session,
        "finish_group",
        json!({ "notes": "Adds b.txt." }),
    )
    .await;
    assert!(r.starts_with("finished"), "{r}");
    // The reason stays on the goal page; the PR gets no report.
    let step = &group(&get_goal(&a, &goal).await, 1)["steps"][0];
    assert_eq!(step["tickedReason"], "BSD wc pads its count", "{step}");
    assert!(report_written(&shared).is_empty());
}

#[tokio::test]
async fn close_pushes_and_opens_the_pr_on_forgejo_and_its_merge_finishes_the_group() {
    let a = setup().await;
    repository(&a);
    let shared = on_forgejo(&a).await;
    let work = a.work.path();
    let bare = a.dir.path().join("origin.git");
    let issue = issue(&a, true).await;
    sqlx::query(
        "UPDATE issues SET forgejo_url = 'http://forge.test/rh/anvil/issues/7' WHERE id = ?",
    )
    .bind(&issue)
    .execute(&a.pool().await)
    .await
    .unwrap();
    let (goal, slug) = ready_on(&a, &issue, GROUPS).await;

    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);
    let token = a.token();
    let r = mcp(
        &a.socket(),
        &token,
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;
    let r = mcp(
        &a.socket(),
        &token,
        &session,
        "finish_group",
        json!({ "notes": "Adds a.txt." }),
    )
    .await;
    assert!(r.starts_with("finished"), "{r}");

    let branch = format!("{slug}-1");
    assert_eq!(
        git(&bare, &["rev-parse", &branch]),
        git(work, &["rev-parse", &branch]),
        "the branch is pushed"
    );
    // The goal's PR opened when its plan was approved (`WIP:`), with the plan as its description.
    let (call, opened) = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .find(|(c, _)| c.ends_with("/pulls"))
        .cloned()
        .unwrap();
    assert_eq!(call, "POST /api/v1/repos/rh/anvil/pulls");
    assert_eq!(
        (opened["head"].as_str(), opened["base"].as_str()),
        (Some(branch.as_str()), Some("main"))
    );
    assert_eq!(opened["title"], "WIP: Speed up reviews");
    let body = pr_written(&shared);
    assert_eq!(
        body["title"], "WIP: Speed up reviews",
        "group 2 is still to do"
    );
    // The description stays the goal plan; the group's notes stay on the goal page.
    let text = body["body"].as_str().unwrap();
    assert!(text.starts_with("**Speed up reviews**\n"), "{text}");
    assert!(
        text.contains(GROUPS.trim()) && !text.contains("Adds a.txt."),
        "{text}"
    );
    assert!(report_written(&shared).is_empty());
    // Group 1 of 2 only refers to the goal's Forgejo issue: its merge mustn't close it.
    assert!(text.trim_end().ends_with("Part of #7"), "{text}");
    // Nothing changed after it opened (title and description), so no edit: each would start the PR's CI again.
    let edits = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| c.starts_with("PATCH ") && c.contains("/pulls/"))
        .count();
    assert_eq!(edits, 0, "the finish and Close edit nothing");
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed");
    assert_eq!(
        group(&got, 1)["prUrl"],
        "http://forge.test/rh/anvil/pulls/1"
    );
    // The next group went on without waiting for the merge, on the goal's PR.
    assert_eq!(group(&got, 2)["state"], "running", "{got}");
    assert_eq!(
        group(&got, 2)["prUrl"],
        "http://forge.test/rh/anvil/pulls/1"
    );
    assert!(wt.is_dir(), "the worktree stays for group 2");

    // Merged on Forgejo: the next read finishes group 1; the worktree and branch stay for group 2, which drops the
    // merged PR (its Close would open a new one).
    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        (
            group(&got, 1)["state"].as_str(),
            group(&got, 1)["doneBy"].as_str()
        ),
        (Some("done"), Some("merge"))
    );
    assert!(group(&got, 2)["prUrl"].is_null(), "{got}");
    assert!(wt.is_dir(), "merged, but group 2 works in it");
    assert_ne!(git(work, &["branch", "--list", &branch]), "");

    // A group with no commits (its file kept out of Git) closes with no push and no PR.
    let (second, wt2) = (approve_planned(&a, &goal, 2).await, wt.clone());
    assert_eq!(second, session, "built in the same session");
    std::fs::write(wt2.join("b.txt"), "b\n").unwrap();
    let exclude = git(work, &["rev-parse", "--git-path", "info/exclude"]);
    let exclude = work.join(exclude);
    let kept = std::fs::read_to_string(&exclude).unwrap_or_default();
    std::fs::write(&exclude, format!("{kept}b.txt\n")).unwrap();
    let r = mcp(
        &a.socket(),
        &token,
        &second,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    finished(&a, &second).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 2)["state"], "closed", "{got}");
    assert!(group(&got, 2)["prUrl"].is_null(), "{got}");
    assert_eq!(
        git(&bare, &["rev-parse", &branch]),
        git(work, &["rev-parse", &branch]),
        "nothing more pushed"
    );
    let pulls = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| c.ends_with("/pulls"))
        .count();
    assert_eq!(pulls, 1, "no second PR");

    // One unreadable PR doesn't hold up the merged check of another.
    let pool = a.pool().await;
    for (n, pr) in [(1, 99), (2, 1)] {
        sqlx::query(
            "UPDATE goal_groups SET state = 'closed', pr_number = ?1, \
             pr_url = 'http://forge.test/rh/anvil/pulls/' || ?1 WHERE goal_id = ?2 AND n = ?3",
        )
        .bind(pr)
        .bind(&goal)
        .bind(n)
        .execute(&pool)
        .await
        .unwrap();
    }
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed");
    assert_eq!(
        (
            group(&got, 2)["state"].as_str(),
            group(&got, 2)["doneBy"].as_str()
        ),
        (Some("done"), Some("merge"))
    );

    // The goal's issue kept group 1's PR; when the last group merges, the goal is done and the issue closes with it.
    let issue = got["goal"]["issueId"].as_str().unwrap().to_owned();
    let i = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(
        i["links"][0]["url"], "http://forge.test/rh/anvil/pulls/1",
        "{i}"
    );
    assert_eq!(i["issue"]["state"], "in_progress");
    sqlx::query(
        "UPDATE goal_groups SET pr_number = 1, pr_url = 'http://forge.test/rh/anvil/pulls/1' \
         WHERE goal_id = ? AND n = 1",
    )
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    let i = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(i["issue"]["state"], "closed", "{i}");
    assert_eq!(
        (&i["evidence"][0]["kind"], &i["evidence"][0]["reference"]),
        (&json!("pr"), &json!("http://forge.test/rh/anvil/pulls/1"))
    );
    let last = i["events"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (&last["action"], &last["actor"], &last["actorRef"]),
        (&json!("state"), &json!("system"), &json!("forgejo")),
        "{i}"
    );
}

#[tokio::test]
async fn the_review_stays_on_the_page_and_off_the_pr() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    let report = "1. a.txt loses its first value: Confirmed, introduced here (a.txt:1).";
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "record_verdicts",
        json!({ "report": report, "accepted": 1 }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    std::fs::write(wt.join("a.txt"), "first\na\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Keep a.txt's first value"]);
    finished(&a, &session).await;

    // The goal page shows the review as a stage: findings, verdicts, fixes.
    let got = get_goal(&a, &goal).await;
    let stage = got["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "review")
        .unwrap();
    let html = stage["html"].as_str().unwrap();
    assert!(
        html.contains("a.txt loses its first value.")
            && html.contains("Verdicts")
            && html.contains("Keep a.txt"),
        "{html}"
    );

    // No report on the PR: the review is the goal page's.
    assert!(report_written(&shared).is_empty());
}

#[tokio::test]
async fn cancel_after_a_refused_close_clears_its_branch_on_origin_and_closes_its_pr_so_a_restart_can_close()
 {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let bare = a.dir.path().join("origin.git");
    let branch = format!("{slug}-1");
    let call = "POST /api/v1/repos/rh/anvil/pulls".to_owned();
    // As if its PR had failed to open at the approval too.
    {
        let mut f = shared.lock().unwrap();
        f.prs.clear();
        f.refuse.insert(call.clone(), (422, "no".into()));
    }
    sqlx::query("UPDATE goal_groups SET pr_number = NULL, pr_url = '' WHERE goal_id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.contains("Forgejo refused the PR"), "{r}");
    assert!(
        !git(&bare, &["branch", "--list", &branch]).is_empty(),
        "pushed"
    );
    // As if an earlier Close had opened a PR before failing.
    shared.lock().unwrap().prs.push(support::pr(
        "http://forge.test",
        "rh/anvil",
        5,
        "me",
        "2026-12-08T00:00:00Z",
        "abc",
    ));
    sqlx::query("UPDATE goal_groups SET pr_number = 5, pr_url = 'http://forge.test/rh/anvil/pulls/5' WHERE goal_id = ? AND n = 1")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    // Its branch goes, so Anvil closes the PR itself: nothing is left for the reader to do.
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let closed = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .any(|(c, b)| c == "PATCH /api/v1/repos/rh/anvil/pulls/5" && b["state"] == "closed");
    assert!(closed, "PR #5 closed on Forgejo");
    assert_eq!(
        git(&bare, &["branch", "--list", &branch]),
        "",
        "gone from origin"
    );
    let got = get_goal(&a, &goal).await;
    assert!(group(&got, 1)["prUrl"].is_null(), "{got}");

    // A restart starts from the base with new commits; Close pushes and opens its own PR.
    shared.lock().unwrap().refuse.remove(&call);
    let again = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &again, "a again\n").await;
    finished(&a, &again).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed");
    // The stand-in numbers a new PR after the one it already holds (#5).
    assert_eq!(
        group(&got, 1)["prUrl"],
        "http://forge.test/rh/anvil/pulls/2"
    );
    assert_eq!(
        git(&bare, &["rev-parse", &branch]),
        git(a.work.path(), &["rev-parse", &branch])
    );
}

/// The Stop hook's answer for a session, with `stop_hook_active` as the CLI sends it.
async fn stop_now(a: &Anvil, session: &str, again: bool) -> Value {
    let input = json!({ "hook_event_name": "Stop", "stop_hook_active": again });
    support::stop_hook(&a.socket(), Some(&a.token()), session, &input).await
}

/// The history lines of a goal, oldest first.
async fn goal_history(a: &Anvil, goal: &str) -> Vec<String> {
    get_goal(a, goal).await["history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["text"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn the_stop_hook_sends_a_group_session_with_open_steps_back_once() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let socket = a.socket();
    let token = a.token();
    let hook = |session: String, again: bool| {
        let (socket, token) = (socket.clone(), token.clone());
        async move {
            let input = json!({"hook_event_name": "Stop", "stop_hook_active": again});
            support::stop_hook(&socket, Some(&token), &session, &input).await
        }
    };
    let r = hook(session.clone(), false).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes complete_step 1.1 (1 of 2)"),
        "{r}"
    );
    let r = hook(session.clone(), true).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes complete_step 1.1 (2 of 2)"),
        "the second nudge is not suppressed by stop_hook_active: {r}"
    );
    assert_eq!(
        hook(session.clone(), false).await,
        json!({}),
        "after two nudges the budget is spent"
    );
    assert_eq!(
        hook("other".into(), false).await,
        json!({}),
        "another session passes"
    );

    // pi's Stop hook asks the same socket, from the extension Anvil installed: a fresh group session still owes.
    let b = setup().await;
    let (goal, _) = ready_groups(&b).await;
    let session = start_group(&b, &goal, 1).await;
    let socket = b.socket();
    let token = anvil_server::local::cli_dirs::session_token(&b.token(), &session);
    let pi = |hello: Value| {
        let extension = b.dir.path().join("cli/pi/extensions/anvil-stop.ts");
        let socket = socket.clone();
        async move {
            let out = tokio::process::Command::new("node")
                .args(["--input-type=module", "-e"])
                .arg("const { ask } = await import(process.argv[1]); \
                      console.log(JSON.stringify(await ask(process.argv[2], JSON.parse(process.argv[3]))));")
                .arg(extension)
                .arg(socket)
                .arg(hello.to_string())
                .output()
                .await
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        }
    };
    let r = pi(json!({ "kind": "stop", "token": token, "session": session,
                       "input": { "stop_hook_active": false } }))
    .await;
    assert_eq!(r["decision"], "block", "{r}");
    let r = pi(json!({ "kind": "stop", "token": "wrong", "session": session })).await;
    assert!(r["error"].is_string(), "a wrong token is refused: {r}");

    // No token: the hook lets the session stop rather than wait.
    let input = json!({ "hook_event_name": "Stop", "stop_hook_active": false });
    assert_eq!(
        support::stop_hook(&socket, None, &session, &input).await,
        json!({}),
        "no token, no block"
    );
}

/// ANVIL-296: a session sent back for a step is told how to wait for an event and where a question goes.
#[tokio::test]
async fn the_nudge_for_a_step_names_wait_for_and_the_inbox() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let r = stop_now(&a, &session, false).await;
    let reason = r["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("call wait_for") && reason.contains("ask with inbox_send"),
        "{r}"
    );
}

/// Before its first proposal a setup session grills the reader in its terminal: it ends its turn with each question, and
/// is never sent on to a proposal for it.
#[tokio::test]
async fn a_setup_session_may_stop_to_grill_the_reader() {
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue_id).await;
    for _ in 0..3 {
        assert_eq!(stop_now(&a, &session, false).await, json!({}));
    }
    let history = goal_history(&a, &goal).await;
    assert!(
        history.iter().all(|h| !h.starts_with("nudged")),
        "{history:?}"
    );
}

/// Answered with "Talk it through", a setup session owes nothing while the reader talks with it: no nudge, no notice, and
/// the goal says so, also after a restart. Its next proposal ends the talk, and once that is decided it owes again.
#[tokio::test]
async fn a_setup_talked_through_owes_nothing_until_its_next_proposal_is_decided() {
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue_id).await;
    let state = async || get_goal(&a, &goal).await["goal"]["state"].clone();
    let questions = json!({ "questions": [{ "id": "q1", "prompt": "Which tab?",
        "options": [{ "id": "c", "label": "Changes" }], "recommended": ["c"] }] });
    let q = a.tool(&session, "propose_interview", questions);
    waiting(&a, &session, "interview").await;
    assert_eq!(state().await, "setup");
    decide(
        &a,
        &session,
        "DECISION_TALK",
        "Too complicated.",
        Value::Null,
    )
    .await;
    let got = q.await.unwrap();
    assert!(got.starts_with("talk:"), "{got}");

    // Past two nudges the third stop would post the notice.
    for _ in 0..3 {
        assert_eq!(stop_now(&a, &session, false).await, json!({}));
    }
    let history = goal_history(&a, &goal).await;
    assert!(
        history.iter().all(|h| !h.starts_with("nudged")),
        "{history:?}"
    );
    let notices = crate::work_queue::threads(&a, "A session stopped while it owed proposal").await;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(state().await, "talking_it_through");

    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    assert_eq!(state().await, "setup", "the next proposal ends the talk");
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));
    let r = stop_now(&a, &session, false).await;
    assert!(
        r["reason"]
            .as_str()
            .unwrap_or_default()
            .starts_with("nudged: owes proposal (1 of 2)"),
        "{r}"
    );

    // A new Anvil on the same database still knows a talk.
    let questions = json!({ "questions": [{ "id": "q2", "prompt": "Which size?",
        "options": [{ "id": "b", "label": "Big" }], "recommended": ["b"] }] });
    let q = a.tool(&session, "propose_interview", questions);
    waiting(&a, &session, "interview").await;
    decide(&a, &session, "DECISION_TALK", "", Value::Null).await;
    q.await.unwrap();
    let again = support::serve(&a.dir.path().join("anvil.db")).await;
    let (_, got) = call(&again, "GoalService/GetGoal", json!({ "id": goal })).await;
    assert_eq!(got["goal"]["state"], "talking_it_through", "{got}");
}

/// "Talk it through" sends what each setup card held as drafts, with the note, and settles none of it: the same card
/// proposed again waits again. A group's plan can't be talked through.
#[tokio::test]
async fn a_talk_keeps_the_drafts_and_is_for_setup_cards_only() {
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue_id).await;
    let talk =
        async |note: &str, held: Value| decide(&a, &session, "DECISION_TALK", note, held).await;
    let talked = |got: &str, note: &str| {
        assert!(got.starts_with("talk:"), "{got}");
        assert!(got.contains("one question at a time"), "{got}");
        assert!(got.contains(note), "{got}");
    };

    let questions = json!({ "questions": [{ "id": "q1", "prompt": "Which tab?",
        "options": [{ "id": "c", "label": "Changes" }], "recommended": ["c"] }] });
    let q = a.tool(&session, "propose_interview", questions);
    waiting(&a, &session, "interview").await;
    let held = json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes", "note": "I think" }] });
    talk("Stop and regroup.", held).await;
    let got = q.await.unwrap();
    talked(&got, "Stop and regroup.");
    assert!(got.contains("none of them final"), "{got}");
    assert!(got.contains("## Which tab?\n\nChanges"), "{got}");
    assert!(got.contains("Note: I think"), "{got}");
    let record = get_goal(&a, &goal).await["stages"][0]["markdown"].clone();
    assert!(
        record
            .as_str()
            .unwrap()
            .contains("# Draft answers, not final"),
        "{record}"
    );

    let propose = || a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    let f = propose();
    let first = waiting(&a, &session, "facts").await["n"].clone();
    let mut held = accepted();
    held["facts"][0]["accepted"] = json!(false);
    held["facts"][0]["comment"] = json!("On every size?");
    talk("Too many.", held).await;
    let got = f.await.unwrap();
    talked(&got, "Too many.");
    assert!(
        got.contains("- 1: The Changes tab scrolls smoothly. — comment: On every size?"),
        "{got}"
    );
    assert!(
        got.contains("- 2: The reader sees a progress bar. (accepted)"),
        "{got}"
    );
    let r = a
        .tool(&session, "propose_plan", json!({ "markdown": PLAN }))
        .await
        .unwrap();
    assert!(r.contains("No facts are accepted yet"), "{r}");

    // The same facts wait again rather than answer "talk" at once.
    let f = propose();
    assert_ne!(waiting(&a, &session, "facts").await["n"], first);
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));

    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    talk("Why two groups?", Value::Null).await;
    talked(&p.await.unwrap(), "Why two groups?");
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "setup");

    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group_planning(&a, &goal, 1).await;
    let changed = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let _call = a.tool(&session, "propose_steps", json!({ "markdown": changed }));
    waiting(&a, &session, "draft").await;
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_TALK" }),
        )
        .await;
    assert!(r.contains("can be talked through"), "{r}");
}

#[tokio::test]
async fn the_stop_hook_nudges_a_review_a_group_and_a_setup_for_what_they_owe() {
    // A goal setup whose facts are accepted owes its next proposal.
    let a = setup().await;
    let (goal, session) = at_plan(&a).await;
    let r = stop_now(&a, &session, false).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes proposal (1 of 2)"),
        "{r}"
    );
    assert!(r["reason"].as_str().unwrap().contains("proposal"), "{r}");
    let r = stop_now(&a, &session, true).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes proposal (2 of 2)"),
        "{r}"
    );
    assert_eq!(
        stop_now(&a, &session, false).await,
        json!({}),
        "after two nudges the setup session may stop"
    );
    let history = goal_history(&a, &goal).await;
    for line in [
        "nudged: owes proposal (1 of 2)",
        "nudged: owes proposal (2 of 2)",
    ] {
        assert!(
            history.iter().any(|h| h == line),
            "{line:?} missing: {history:?}"
        );
    }

    // A group session owes its next open step, then the one after it, then finish_group.
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let r = stop_now(&a, &session, false).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes complete_step 1.1 (1 of 2)"),
        "{r}"
    );
    let r = stop_now(&a, &session, true).await;
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes complete_step 1.1 (2 of 2)"),
        "{r}"
    );
    assert_eq!(stop_now(&a, &session, false).await, json!({}));
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = stop_now(&a, &session, false).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes complete_step 1.2 (1 of 2)"),
        "a new owed step starts a fresh budget: {r}"
    );
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": "1.2" }),
    )
    .await;
    let r = stop_now(&a, &session, false).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes finish_group (1 of 2)"),
        "{r}"
    );
    let history = goal_history(&a, &goal).await;
    for line in [
        "nudged: owes complete_step 1.1 (1 of 2)",
        "nudged: owes complete_step 1.1 (2 of 2)",
        "nudged: owes complete_step 1.2 (1 of 2)",
        "nudged: owes finish_group (1 of 2)",
    ] {
        assert!(
            history.iter().any(|h| h == line),
            "{line:?} missing: {history:?}"
        );
    }

    // A review session owes record_review until it records one.
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    let r = stop_now(&a, &review, false).await;
    assert_eq!(r["decision"], "block", "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes record_review (1 of 2)"),
        "{r}"
    );
    let r = stop_now(&a, &review, true).await;
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .starts_with("nudged: owes record_review (2 of 2)"),
        "{r}"
    );
    assert_eq!(
        stop_now(&a, &review, false).await,
        json!({}),
        "after two nudges the review session may stop"
    );
    let history = goal_history(&a, &goal).await;
    for line in [
        "nudged: owes record_review (1 of 2)",
        "nudged: owes record_review (2 of 2)",
    ] {
        assert!(
            history.iter().any(|h| h == line),
            "{line:?} missing: {history:?}"
        );
    }
    // The give-up fails the review at once, so finish_group sees it without waiting for the time limit.
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("finish_group sees the failed review at once")
        .unwrap();
    assert!(r.contains("failed") && r.contains(&review), "{r}");
}

/// A group session whose finish_group is in flight (all steps done, waiting on a silent review) is waiting on its own
/// call, not on the reader or on itself: its Stop hook owes nothing.
#[tokio::test]
async fn the_stop_hook_does_not_nudge_a_group_session_while_finish_group_runs() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    assert_eq!(
        stop_now(&a, &session, false).await,
        json!({}),
        "a group session whose finish_group is running owes nothing"
    );
    a.ok("TerminalService/CancelSession", json!({ "id": review }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("finish_group ends with the cancelled review")
        .unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
}

#[tokio::test]
async fn the_stop_hook_does_not_nudge_a_session_waiting_on_the_reader() {
    // A proposal awaiting its decision: the setup session owes nothing.
    let a = setup().await;
    let issue_id = issue(&a, true).await;
    let (_goal, session) = start_setup(&a, &issue_id).await;
    let pending = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    assert_eq!(
        stop_now(&a, &session, false).await,
        json!({}),
        "a pending proposal owes nothing"
    );
    pending.abort();

    // A manual step asked with `ask`: the group session waits on the reader's tick.
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.2", "ask": "Open **a.txt** and read it." }),
    )
    .await;
    assert!(r.contains("in the reader's inbox"), "{r}");
    assert_eq!(
        stop_now(&a, &session, false).await,
        json!({}),
        "a manual step asked with `ask` owes nothing"
    );

    // An unanswered inbox question: the setup session owes nothing.
    let a = setup().await;
    repository(&a);
    let issue_id = issue(&a, true).await;
    let (_goal, session) = start_setup(&a, &issue_id).await;
    let sent = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "inbox_send",
        json!({
            "subject": "Which file?",
            "body": "Which file should I change?",
            "questions": [{
                "id": "q1",
                "prompt": "Which file?",
                "options": [
                    { "id": "a", "label": "a.txt" },
                    { "id": "b", "label": "b.txt" }
                ]
            }]
        }),
    )
    .await;
    assert!(sent.starts_with("Sent:"), "{sent}");
    let mut rx = stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            if m["threads"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|t| t["waiting"] == true)
            {
                return;
            }
        }
        panic!("the inbox stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the inbox never showed the question");
    assert_eq!(
        stop_now(&a, &session, false).await,
        json!({}),
        "an unanswered inbox question owes nothing"
    );
}

/// The draft and the session tools (ANVIL-365 group 4): the goal's work session leaves plan mode with no gate, from
/// Claude Code's hook or pi's extension; propose_steps is the gate. A plan outside the template is refused at once, one
/// that departs from the goal plan waits for the reader, and approved, the same session builds it and records issues
/// through Anvil, each attributed to it.
#[tokio::test]
async fn a_group_waits_for_its_plan_in_anvil_and_records_issues_through_its_tools() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group_planning(&a, &goal, 1).await;
    let (socket, token) = (a.socket(), a.token());
    let template = outline_plan(&a, &goal, 1).await;

    // Leaving plan mode waits on nothing: Claude Code's hook and pi's extension are let through at once.
    let out = plan_hook(&a, &session, "First plan.").await.unwrap();
    assert_eq!(
        out["hookSpecificOutput"]["permissionDecision"], "allow",
        "{out}"
    );
    let extension = a.dir.path().join("cli/pi/extensions/anvil-plan.ts");
    let out = tokio::process::Command::new("node")
        .args(["--input-type=module", "-e"])
        .arg(
            "const { fromAnvil } = await import(process.argv[1]); \
             const env = { ANVIL_MCP_TOKEN: process.argv[3], ANVIL_SESSION: process.argv[4] }; \
             console.log(JSON.stringify(await fromAnvil(process.argv[2], env, process.argv[5])));",
        )
        .arg(extension)
        .arg(&socket)
        .arg(anvil_server::local::cli_dirs::session_token(
            &token, &session,
        ))
        .arg(&session)
        .arg("First plan.")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out["approved"], true, "{out}");

    // A plan outside the template is refused at once, with every issue; nothing waits.
    let why = mcp(
        &socket,
        &token,
        &session,
        "propose_steps",
        json!({ "markdown": "First plan." }),
    )
    .await;
    assert!(
        why.contains("## Context") && why.contains("## Steps"),
        "{why}"
    );

    // A plan that departs from the goal plan waits for the reader: denied with feedback, the session reads why.
    let departs = template.replacen(
        "\n## Risks",
        "- [ ] And one more — verify: evidence\n\n## Risks",
        1,
    );
    let mut call = a.tool(&session, "propose_steps", json!({ "markdown": departs }));
    let p = tokio::select! {
        p = waiting(&a, &session, "draft") => p,
        reply = &mut call => panic!("a departing plan waits: {}", reply.unwrap()),
    };
    assert_eq!(p["title"], "Draft: group 1");
    decide(
        &a,
        &session,
        "DECISION_DENY",
        "Name the files.",
        Value::Null,
    )
    .await;
    let why = call.await.unwrap();
    assert!(why.contains("Name the files."), "{why}");
    // Approved with feedback, the feedback is in group_status, and the same session builds it.
    let mut call = a.tool(&session, "propose_steps", json!({ "markdown": departs }));
    tokio::select! {
        _ = waiting(&a, &session, "draft") => {}
        reply = &mut call => panic!("a departing plan waits: {}", reply.unwrap()),
    }
    decide(
        &a,
        &session,
        "DECISION_APPROVE_WITH_FEEDBACK",
        "Keep it small.",
        Value::Null,
    )
    .await;
    assert!(call.await.unwrap().starts_with("approved"));
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["sessionId"], session);
    let tool = |name: &'static str, args: Value| mcp(&socket, &token, &session, name, args);
    let status = tool("group_status", json!({})).await;
    assert!(status.contains("Keep it small."), "{status}");
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(!r.contains("not approved"), "{r}");
    let got = get_goal(&a, &goal).await;
    let drafts: Vec<&Value> = got["stages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["stage"] == "draft")
        .collect();
    assert_eq!(drafts.len(), 2, "both drafts kept: {got}");

    // An idea recorded through Anvil, with its goal and group, by this session.
    let r = tool(
        "issue_create",
        json!({ "type": "bug", "title": "Flaky test", "body": "It fails one run in ten." }),
    )
    .await;
    assert!(r.starts_with("created: issue "), "{r}");
    let id = r["created: issue ".len()..]
        .split(' ')
        .next()
        .unwrap()
        .to_owned();
    let i = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(
        (
            &i["issue"]["goalId"],
            &i["issue"]["groupN"],
            &i["issue"]["state"]
        ),
        (&json!(goal), &json!(1), &json!("open")),
        "{i}"
    );
    // The goal's folder, not the worktree Close removes.
    assert_eq!(i["issue"]["cwd"], json!(a.work.path()), "{i}");
    assert_eq!(
        (&i["events"][0]["actor"], &i["events"][0]["actorRef"]),
        (&json!("session"), &json!(session))
    );
    let r = tool(
        "issue_create",
        json!({ "type": "correction", "title": "c", "body": "Use b.txt." }),
    )
    .await;
    assert!(r.contains("replaces"), "{r}");
    let r = tool(
        "issue_create",
        json!({ "type": "correction", "title": "Step 1.1", "body": "Use b.txt.", "replaces": "Add a.txt" }),
    )
    .await;
    assert!(r.starts_with("created"), "{r}");
    let got = get_goal(&a, &goal).await;
    assert!(
        got["corrections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["text"] == "Use b.txt." && c["replaces"] == "Add a.txt"),
        "{got}"
    );
    assert!(
        tool("issue_comment", json!({ "id": id, "body": "Seen twice." }))
            .await
            .starts_with("commented")
    );
    // An agent links the issue's PRs, any number of them; each is recorded as the session's.
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('forgejo_base_url', 'http://forge.test')")
        .execute(&a.pool().await)
        .await
        .unwrap();
    for n in [5, 6] {
        let r = tool(
            "issue_link_pr",
            json!({ "id": id, "url": format!("http://forge.test/rh/anvil/pulls/{n}") }),
        )
        .await;
        assert_eq!(r, "linked.");
    }
    let r = tool(
        "issue_link_pr",
        json!({ "id": id, "url": "http://elsewhere.test/rh/anvil/pulls/7" }),
    )
    .await;
    assert!(r.starts_with("Not a pull request"), "{r}");
    let i = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
    let links: Vec<&str> = i["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["url"].as_str().unwrap())
        .collect();
    assert_eq!(
        links,
        [
            "http://forge.test/rh/anvil/pulls/5",
            "http://forge.test/rh/anvil/pulls/6"
        ],
        "{i}"
    );
    let linked = i["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "linked")
        .unwrap();
    assert_eq!(
        (&linked["actor"], &linked["actorRef"]),
        (&json!("session"), &json!(session)),
        "{i}"
    );
    let r = tool("issue_set_state", json!({ "id": id, "state": "closed" })).await;
    assert!(r.contains("evidence"), "{r}");
    // A bug: its cause first.
    let r = tool("bug_cause", json!({ "id": id, "none": "flaky" })).await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = tool(
        "issue_set_state",
        json!({ "id": id, "state": "closed", "evidence": "A retry in the test." }),
    )
    .await;
    assert!(r.starts_with("closed"), "{r}");
    let md = tool("issue_history", json!({ "id": id })).await;
    for part in [
        "# Flaky test",
        "State: closed",
        "Closed with (note): A retry in the test.",
        "## History",
    ] {
        assert!(md.contains(part), "{part} in {md}");
    }

    // A New issue session proposes instead, and has no gate; Anvil down means plan mode holds.
    let other = start(&a, a.work.path(), "issue").await;
    let r = mcp(
        &socket,
        &token,
        &other,
        "issue_create",
        json!({ "type": "idea", "title": "t", "body": "b" }),
    )
    .await;
    assert!(r.contains("propose_issue"), "{r}");
    let input = json!({ "tool_input": { "plan": "p" } });
    let out = support::hook("plan", &socket, Some(&token), &other, &input).await;
    assert_eq!(out, json!({}), "no gate outside a group");
    // An unattended session with no gate leaves plan mode at once: Claude Code's own dialog would wait unwatched.
    let (_, setup_session) = start_setup(&a, &issue(&a, true).await).await;
    let out = support::hook("plan", &socket, Some(&token), &setup_session, &input).await;
    assert_eq!(
        (
            &out["hookSpecificOutput"]["permissionDecision"],
            &out["hookSpecificOutput"]["updatedInput"]
        ),
        (&json!("allow"), &json!({ "plan": "p" })),
        "{out}"
    );
    // So does the work session: propose_steps is its gate.
    let out = support::hook("plan", &socket, Some(&token), &session, &input).await;
    assert_eq!(
        out["hookSpecificOutput"]["permissionDecision"], "allow",
        "{out}"
    );
    // Anvil unreachable keeps plan mode.
    let gone = a.dir.path().join("no-anvil.sock");
    let out = support::hook("plan", &gone, Some(&token), &session, &input).await;
    assert_eq!(
        out["hookSpecificOutput"]["permissionDecision"], "deny",
        "{out}"
    );
}

/// `ci_status` and `job_log` (goals/workflow-in-app, group 2): the checks on the session's branch head, or a PR's,
/// and a job's log whole or by step, read through Anvil with the reader's token, which no answer carries.
#[tokio::test]
async fn a_session_reads_ci_for_its_branch_head_or_a_pr_without_the_token() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let head = git(&worktree(&a, &goal, 1), &["rev-parse", "HEAD"]);
    let job = |id: i64, run: i64, status: &str| {
        json!({"id": id, "run_id": run, "name": format!("test {id}"), "status": status, "attempt": 1,
               "html_url": format!("http://forge.test/rh/anvil/actions/runs/{run}/jobs/0/attempt/1"),
               "steps": [{"number": 0, "name": "Set up job", "status": "success"},
                         {"number": 1, "name": "cargo test", "status": status}]})
    };
    let run = |id: i64, sha: &str| {
        json!({"id": id, "index_in_repo": id, "workflow_id": "pr.yml", "event": "push", "title": "t",
               "commit_sha": sha, "html_url": format!("http://forge.test/rh/anvil/actions/runs/{id}")})
    };
    {
        let mut f = shared.lock().unwrap();
        f.prs.push(support::pr(
            "http://forge.test",
            "rh/anvil",
            7,
            "rh",
            "2026-12-07T10:00:00Z",
            "prhead",
        ));
        f.runs.insert(head.clone(), vec![run(5, &head)]);
        f.jobs.insert(5, vec![job(21, 5, "failure")]);
        f.runs.insert("prhead".into(), vec![run(6, "prhead")]);
        f.jobs.insert(6, vec![job(31, 6, "success")]);
        f.job_logs.insert("21:1:0".into(), "set up\n".into());
        f.job_logs
            .insert("21:1:1".into(), "error: test failed\n".into());
    }
    let (socket, token) = (a.socket(), a.token());
    let tool = |name: &'static str, args: Value| mcp(&socket, &token, &session, name, args);
    let mut said = vec![];

    let r = tool("ci_status", json!({})).await;
    assert!(
        r.starts_with(&format!("head {head}"))
            && r.contains("(job 21)")
            && r.contains("step 1 cargo test"),
        "{r}"
    );
    said.push(r);
    let r = tool("ci_status", json!({ "pr": 7 })).await;
    assert!(
        r.starts_with("head prhead") && r.contains("(job 31)") && !r.contains("job 21"),
        "{r}"
    );
    said.push(r);
    let r = tool("job_log", json!({ "job": 21 })).await;
    assert!(
        r.contains("set up") && r.contains("error: test failed"),
        "{r}"
    );
    said.push(r);
    let r = tool("job_log", json!({ "job": 21, "step": 1 })).await;
    assert!(
        r.contains("error: test failed") && !r.contains("set up"),
        "{r}"
    );
    said.push(r);
    // A job that isn't on the head read is refused.
    let r = tool("job_log", json!({ "job": 31 })).await;
    assert_eq!(r, "This job is not one of this pull request's checks.");
    said.push(r);
    for r in &said {
        assert!(!r.contains(support::TOKEN), "{r}");
    }
}

/// `job_log` takes an attempt and says which one it answers: the earlier attempt's log, not the latest one's.
#[tokio::test]
async fn a_job_log_takes_an_attempt_and_says_which_one_it_answered() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let head = git(&worktree(&a, &goal, 1), &["rev-parse", "HEAD"]);
    let job = |id: i64, run: i64, status: &str, attempt: i64| {
        json!({"id": id, "run_id": run, "name": format!("test {id}"), "status": status, "attempt": attempt,
               "html_url": format!("http://forge.test/rh/anvil/actions/runs/{run}/jobs/0/attempt/{attempt}"),
               "steps": []})
    };
    {
        let mut f = shared.lock().unwrap();
        f.prs.push(support::pr(
            "http://forge.test",
            "rh/anvil",
            7,
            "rh",
            "2026-12-07T10:00:00Z",
            "prhead",
        ));
        f.runs.insert(
            head.clone(),
            vec![json!({"id": 5, "index_in_repo": 5, "workflow_id": "pr.yml", "event": "push", "title": "t",
                        "commit_sha": head, "html_url": "http://forge.test/rh/anvil/actions/runs/5"})],
        );
        f.jobs.insert(5, vec![job(21, 5, "failure", 2)]);
        f.job_logs
            .insert("21:1".into(), "first attempt failed\n".into());
        f.job_logs
            .insert("21:2".into(), "second attempt failed\n".into());
    }
    let (socket, token) = (a.socket(), a.token());
    let tool = |name: &'static str, args: Value| mcp(&socket, &token, &session, name, args);

    let r = tool("job_log", json!({ "job": 21, "attempt": 1 })).await;
    assert!(
        r.contains("attempt 1")
            && r.contains("first attempt failed")
            && !r.contains("second attempt failed"),
        "{r}"
    );
    let r = tool("job_log", json!({ "job": 21 })).await;
    assert!(
        r.contains("attempt 2")
            && r.contains("second attempt failed")
            && !r.contains("first attempt failed"),
        "{r}"
    );
    // ci_status names the attempt, so an agent can ask job_log for an earlier one.
    let r = tool("ci_status", json!({})).await;
    assert!(r.contains("attempt 2 (job 21)"), "{r}");
}

/// One-shot on `issue`: the goal's id and the group session's.
/// One-shot `steps` (step lines) in the plan template: a one-shot has no accepted facts, so its Facts are sourced.
pub(crate) fn plan_of(steps: &str) -> String {
    format!(
        "## Context\n\nThe repository as it is: README:1.\n\n## Facts\n\n- The repository has a README — source: \
         README:1\n\n## Steps\n\n{steps}\n\n## Risks\n\nNone.\n"
    )
}

/// The goal and its group's plan session.
pub(crate) async fn one_shot(a: &Anvil, issue: &str, open_pr: bool) -> (String, String) {
    let r = a
        .ok(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude", "openPr": open_pr }),
        )
        .await;
    (
        r["goal"]["id"].as_str().unwrap().to_owned(),
        r["sessionId"].as_str().unwrap().to_owned(),
    )
}

async fn issue_state(a: &Anvil, issue: &str) -> String {
    let i = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    i["issue"]["state"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn one_shot_creates_a_ready_goal_of_one_group_and_starts_it() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;

    let got = get_goal(&a, &goal).await;
    assert_eq!(
        (
            got["goal"]["progress"].as_str(),
            got["goal"]["issueId"].as_str()
        ),
        (Some("ready"), Some(issue.as_str())),
        "{got}"
    );
    // No setup: its work session is group 1's.
    assert_eq!(got["goal"]["sessionId"], session, "{got}");
    let groups = got["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{got}");
    let g1 = group(&got, 1);
    assert_eq!(
        (
            g1["title"].as_str(),
            g1["summary"].as_str(),
            g1["state"].as_str(),
            g1["sessionId"].as_str()
        ),
        (
            Some("Speed up reviews"),
            Some("Reviews are slow."),
            Some("running"),
            Some(session.as_str())
        ),
        "{g1}"
    );
    assert!(g1["steps"].is_null(), "no steps before the plan: {g1}");
    // Its plan session, named by its group wherever it's listed.
    session_until(&a.base, &session, |s| {
        s["title"] == "Work: Speed up reviews"
    })
    .await;
    assert_eq!(issue_state(&a, &issue).await, "in_progress");
    let created: String = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'created'",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    let created: Value = serde_json::from_str(&created).unwrap();
    assert_eq!(
        (&created["issue"], &created["oneShot"]),
        (&json!(issue), &json!(true))
    );
    let list = a.ok("GoalService/ListGoals", json!({})).await;
    assert_eq!(list["goals"][0]["id"], goal.as_str(), "{list}");

    let why = a
        .refused(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude" }),
        )
        .await;
    assert!(why.contains("already has a goal"), "{why}");
}

#[tokio::test]
async fn one_shot_creates_nothing_live_when_its_start_fails_and_waits_for_a_setup() {
    let a = setup().await;
    // `a.work` is no repository: the start cannot fetch or make a worktree.
    let issue = issue(&a, true).await;
    std::fs::remove_dir_all(a.work.path().join(".git")).unwrap();
    let why = a
        .refused(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude" }),
        )
        .await;
    assert!(!why.is_empty());
    let progress: Vec<String> = sqlx::query_scalar("SELECT progress FROM goals")
        .fetch_all(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(progress, ["setup_failed"]);
    assert_eq!(issue_state(&a, &issue).await, "open");
    let list = a.ok("GoalService/ListGoals", json!({})).await;
    assert!(list["goals"].is_null(), "{list}");

    // A goal in setup holds the issue, as for Set up goal.
    committed(&a, &issue).await;
    start_setup(&a, &issue).await;
    let why = a
        .refused(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude" }),
        )
        .await;
    assert!(why.contains("already has a goal"), "{why}");
}

#[tokio::test]
async fn one_shot_worktree_is_new_on_its_branch_from_the_fetched_base_without_plan_mode() {
    let a = setup().await;
    repository(&a);
    // On Forgejo (on Local the group starts from the local main: local_goal_flow).
    on_forgejo(&a).await;
    // origin moves on after the clone: the group starts from the fetched base, not the local main.
    let other = a.dir.path().join("other");
    git(
        a.dir.path(),
        &[
            "clone",
            "-q",
            a.dir.path().join("origin.git").to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(
        &other,
        &[
            "-c",
            &format!("user.email={ME}"),
            "-c",
            "user.name=Me",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Later",
        ],
    );
    git(&other, &["push", "-q", "origin", "main"]);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let wt = worktree(&a, &goal, 1);
    assert_eq!(git(&wt, &["branch", "--show-current"]), format!("{slug}-1"));
    assert_eq!(
        git(&wt, &["rev-parse", "HEAD"]),
        git(&other, &["rev-parse", "HEAD"]),
        "from the fetched default branch"
    );
    assert_ne!(
        git(&wt, &["rev-parse", "HEAD"]),
        git(a.work.path(), &["rev-parse", "main"])
    );
    let brief = std::fs::read_to_string(wt.join(format!(".anvil-goals/{slug}/brief.md"))).unwrap();
    assert!(
        brief.contains("Reviews are slow.") && brief.contains("None yet (a one-shot)"),
        "{brief}"
    );
    let argv: String = sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
        .bind(&session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    let argv: Vec<String> = serde_json::from_str(&argv).unwrap();
    // No Claude Code plan mode: its plan session proposes the plan with propose_steps and keeps the Settings command's
    // mode.
    assert!(!argv.iter().any(|w| w == "--permission-mode"), "{argv:?}");
    assert!(brief.contains("propose_steps"), "{brief}");
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
}

/// The issue's comments carry decisions made after its body: a one-shot, with no setup to read them, has them in its
/// brief, which says they win.
#[tokio::test]
async fn a_one_shots_brief_has_the_issues_comments() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": issue, "body": "Decided: every review, not only the first." }),
    )
    .await;
    let (goal, _) = one_shot(&a, &issue, false).await;
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let brief = std::fs::read_to_string(
        worktree(&a, &goal, 1).join(format!(".anvil-goals/{slug}/brief.md")),
    )
    .unwrap();
    let at = |text: &str| {
        brief
            .find(text)
            .unwrap_or_else(|| panic!("no {text:?}: {brief}"))
    };
    let (body, wins, comment) = (
        at("Reviews are slow."),
        at("\"Comments, oldest first\" below win over"),
        at("the reader\n\nDecided: every review, not only the first."),
    );
    assert!(body < wins && wins < comment, "{brief}");
}

/// A Claude one-shot proposes its plan with propose_steps: a plan with no step lines is refused at once; a valid one
/// waits for the reader; approved, its step lines are the group's steps.
#[tokio::test]
async fn a_one_shot_proposes_its_steps_and_they_become_the_groups() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    let propose = |md: String| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        tokio::spawn(async move {
            mcp(
                &socket,
                &token,
                &session,
                "propose_steps",
                json!({ "markdown": md }),
            )
            .await
        })
    };
    let refused = propose("Just prose.".into()).await.unwrap();
    assert!(refused.contains("## Steps"), "{refused}");
    // A verify naming a missing path, or a spec line that starts no test, is refused before the reader sees it.
    let e2e = worktree(&a, &goal, 1).join("e2e");
    std::fs::create_dir_all(&e2e).unwrap();
    std::fs::write(
        e2e.join("a.spec.ts"),
        "import { test } from './anvil.ts';\n\ntest('opens', async () => {});\n",
    )
    .unwrap();
    // The step line is the template's line 11.
    let refused = propose(plan_of(
        "- [ ] Fix the guard — verify: `grep -q guard src/gone.rs`",
    ))
    .await
    .unwrap();
    assert!(
        refused.starts_with("refused")
            && refused.contains("line 11")
            && refused.contains("`src/gone.rs`"),
        "{refused}"
    );
    let refused = propose(plan_of(
        "- [ ] Fix the spec — verify: `npx playwright test e2e/a.spec.ts:1`",
    ))
    .await
    .unwrap();
    assert!(
        refused.starts_with("refused")
            && refused.contains("line 11")
            && refused.contains("`e2e/a.spec.ts:1`"),
        "{refused}"
    );
    let waiting_on = propose(plan_of(
        "- [ ] Write a.txt — verify: `test -f a.txt`\n- [ ] Read it — verify: evidence\n\
         - [ ] Its spec passes — verify: `npx playwright test e2e/a.spec.ts:3`",
    ));
    waiting(&a, &session, "draft").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    let got = waiting_on.await.unwrap();
    assert!(got.starts_with("approved: your plan's steps"), "{got}");
    let steps = group(&get_goal(&a, &goal).await, 1)["steps"].clone();
    assert_eq!(steps.as_array().map(Vec::len), Some(3), "{steps}");
}

/// An approved step's verify that can never pass (it names a file the repository doesn't track) is corrected by a
/// proposal, decided like a plan: approved, the step's verify is the new command and complete_step runs it. Only the
/// next step's, and only a different command.
#[tokio::test]
async fn a_wrong_verify_is_corrected_by_a_decided_proposal_and_the_new_command_runs() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let correct = |step: &'static str, verify: &'static str| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        tokio::spawn(async move {
            mcp(
                &socket,
                &token,
                &session,
                "correct_verify",
                json!({ "step": step, "verify": verify, "reason": "The repository tracks b.txt, not a.txt." }),
            )
            .await
        })
    };
    let refused = correct("1.2", "test -f b.txt").await.unwrap();
    assert!(refused.contains("Step 1.1 is next"), "{refused}");
    let refused = correct("1.1", "test -f a.txt").await.unwrap();
    assert!(refused.contains("already"), "{refused}");
    let waiting_on = correct("1.1", "test -f b.txt");
    waiting(&a, &session, "verify").await;
    decide(
        &a,
        &session,
        "DECISION_APPROVE_WITH_FEEDBACK",
        "Right file.",
        Value::Null,
    )
    .await;
    let got = waiting_on.await.unwrap();
    assert!(got.starts_with("approved: the step's verify"), "{got}");
    std::fs::write(worktree(&a, &goal, 1).join("b.txt"), "b\n").unwrap();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
}

/// Group done while the group plans: its plan session ends and its waiting plan goes with it, so nothing is built for
/// a group that is done.
#[tokio::test]
async fn group_done_while_a_group_plans_withdraws_its_plan_and_keeps_the_session() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    proposals_until(&a.base, |p| !p.iter().any(|p| p["sessionId"] == plan)).await;
    let reply = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("the withdrawn plan's call answers")
        .unwrap();
    assert!(!reply.starts_with("approved"), "{reply}");
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "done", "{got}");
    assert_eq!(group(&got, 1)["sessionId"], json!(plan), "{got}");
    // The worktree stays for group 2, and so does the session that runs in it.
    still_working(&a, &plan).await;
}

/// The plan stage (ANVIL-365 group 4): Start group gives the group to a work session, which plans it first;
/// complete_step refuses until its plan is approved. The plan, in the template, replaces the outline's steps once
/// approved: Anvil writes it to group-plan.md, the same session builds it, and the goal page shows the plan.
#[tokio::test]
async fn a_group_is_planned_in_its_own_session_and_built_from_the_approved_plan() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // Named for its group once linked to it.
    let s = session_until(&a.base, &plan, |s| s["title"] == "Work: Speed up reviews").await;
    assert_eq!(s["purpose"], "work", "{s}");
    assert!(
        s["prompt"].as_str().unwrap().contains("group-session"),
        "{s}"
    );
    let argv: String = sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
        .bind(&plan)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(!argv.contains("--permission-mode"), "{argv}");
    let r = mcp(
        &a.socket(),
        &a.token(),
        &plan,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(!r.starts_with("passed"), "{r}");

    // The plan session rewrites the outline: its steps are the group's once approved.
    let outline = outline_plan(&a, &goal, 1).await;
    let markdown = outline
        .replace(
            "- [ ] Write a.txt — verify: `test -f a.txt`",
            "- [ ] Write c.txt — verify: `test -f c.txt`",
        )
        .replace("Look at it", "Read c.txt back");
    let session = approve_group_plan(&a, &goal, 1, &plan, &markdown).await;
    assert_eq!(session, plan, "the session that planned it builds it");
    let got = get_goal(&a, &goal).await;
    let one = group(&got, 1);
    let steps: Vec<(&str, &str)> = one["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["text"].as_str().unwrap()))
        .collect();
    assert_eq!(steps, [("1.1", "Write c.txt"), ("1.2", "Read c.txt back")]);
    // The outline's steps are kept, replaced: nothing is deleted.
    let replaced: Vec<String> = sqlx::query_scalar(
        "SELECT text FROM goal_steps WHERE goal_id = ? AND replaced_ms IS NOT NULL ORDER BY rowid",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(replaced, ["Write a.txt", "Look at it"]);
    let wt = worktree(&a, &goal, 1);
    let written =
        std::fs::read_to_string(wt.join(".anvil-goals").join(&slug).join("group-plan.md")).unwrap();
    assert_eq!(written.trim(), markdown.trim());
    // The brief sends the builder to the approved plan, and nobody to a plan mode no session has.
    let brief =
        std::fs::read_to_string(wt.join(".anvil-goals").join(&slug).join("brief.md")).unwrap();
    assert!(brief.contains("group-plan.md"), "{brief}");
    assert!(!brief.contains("exit_plan_mode"), "{brief}");
    let draft = got["stages"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|s| s["stage"] == "draft")
        .cloned()
        .unwrap_or_else(|| panic!("{got}"));
    let json: Value = serde_json::from_str(draft["json"].as_str().unwrap()).unwrap();
    assert_eq!(
        (
            json["decision"].as_str(),
            json["proposal"]["group"].as_i64()
        ),
        (Some("approved"), Some(1))
    );
    std::fs::write(wt.join("c.txt"), "c\n").unwrap();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    // Cancel on the session that builds it answers and resets the group.
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        a.ok("TerminalService/CancelSession", json!({ "id": session })),
    )
    .await
    .expect("CancelSession answers");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "not_started");
}

type ViewSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn view_for(view: &mut ViewSocket, wait: Duration) -> String {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::Message as Ws;
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, view.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => seen.push_str(&String::from_utf8_lossy(&b)),
            Ok(None) | Ok(Some(Err(_))) => break,
            _ => {}
        }
    }
    seen
}

async fn view_until(view: &mut ViewSocket, want: &str, wait: Duration) -> String {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::Message as Ws;
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        if seen.contains(want) {
            return seen;
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, view.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => seen.push_str(&String::from_utf8_lossy(&b)),
            Ok(None) | Ok(Some(Err(_))) => break,
            _ => {}
        }
    }
    seen
}

/// The line telling the goal's work session its group started waits while the reader's prompt holds an unsent draft,
/// then arrives on its own once the draft is sent.
#[tokio::test]
async fn an_unsent_prompt_holds_the_group_started_line_until_it_is_sent() {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::{Message as Ws, client::IntoClientRequest};
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, work) = start_setup(&a, &issue).await;
    through_plan_with(&a, &work, "DECISION_APPROVE", GROUPS).await;
    let token = a.ok("TerminalService/GetTerminalToken", json!({})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut req = format!("{}/terminal/{work}", a.base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("origin", a.base.parse().unwrap());
    req.headers_mut()
        .insert("sec-websocket-protocol", token.parse().unwrap());
    let mut view = tokio_tungstenite::connect_async(req).await.unwrap().0;
    // The reader has a draft in the work session's prompt.
    view.send(Ws::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The reader starts group 1 while the draft is unsent: it goes to the work session.
    assert_eq!(start_group_planning(&a, &goal, 1).await, work);
    // Nothing is typed while the draft is unsent.
    let line = "[Anvil] Group 1 of";
    let quiet = view_for(&mut view, Duration::from_secs(2)).await;
    assert!(
        !quiet.contains(line),
        "typed into the reader's draft: {quiet:?}"
    );
    // Sending the draft lets the retry type the line on its own.
    view.send(Ws::Binary(b"\r".to_vec().into())).await.unwrap();
    let out = view_until(&mut view, line, Duration::from_secs(8)).await;
    assert!(out.contains(line), "the line never arrived: {out:?}");
}

/// A new group worktree starts with the main checkout's installed packages and debug build, as a branch there would:
/// nothing to install, download or rebuild. Nothing else ignored comes along, nor the release build.
#[tokio::test]
async fn a_new_worktree_starts_with_the_main_checkouts_packages_and_debug_build() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let work = a.work.path();
    std::fs::write(
        work.join(".git/info/exclude"),
        "node_modules/\ntarget/\nsecret.env\n",
    )
    .unwrap();
    for (file, text) in [
        ("ui/node_modules/pkg/index.js", "installed"),
        ("target/debug/build/out/ghostty", "built"),
        ("target/release/big", "release"),
        ("secret.env", "TOKEN=x"),
    ] {
        let path = work.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let read = |f: &str| std::fs::read_to_string(wt.join(f)).ok();
    assert_eq!(
        read("ui/node_modules/pkg/index.js").as_deref(),
        Some("installed")
    );
    assert_eq!(
        read("target/debug/build/out/ghostty").as_deref(),
        Some("built")
    );
    assert_eq!(read("target/release/big"), None);
    assert_eq!(read("secret.env"), None);
}

/// A prepare script's body that notes each run in the worktree.
const PREPARED: &str = "mkdir -p .scratch && echo prepared >> .scratch/prepared\n";

/// Commits `body` as the repository's `scripts/prepare-worktree.sh` and pushes it, so a goal's new worktree has it.
fn prepare_script(a: &Anvil, body: &str) {
    let work = a.work.path();
    let script = work.join("scripts/prepare-worktree.sh");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(work, &["add", "scripts/prepare-worktree.sh"]);
    git(work, &["commit", "-q", "-m", "Prepare"]);
    git(work, &["push", "-q", "origin", "main"]);
}

/// The prepare span `timings` lists for `goal`, asked from `session`.
async fn prepare_span(a: &Anvil, goal: &str, session: &str) -> Value {
    let issue = get_goal(a, goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let t: Value = serde_json::from_str(
        &mcp(
            &a.socket(),
            &a.token(),
            session,
            "timings",
            json!({ "id": issue }),
        )
        .await,
    )
    .unwrap();
    t["goals"][0]["spans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "prepare")
        .cloned()
        .unwrap_or_else(|| panic!("no prepare span in {t}"))
}

/// A goal's worktree is prepared on the Mac, outside any sandbox, as Anvil makes it (issue 5b16928c), and never again
/// once a session works there. The run is a span in the goal's timings.
#[tokio::test]
async fn a_goal_start_prepares_its_worktree_once() {
    let a = setup().await;
    repository(&a);
    prepare_script(&a, PREPARED);
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;
    let prepared = worktree(&a, &goal, 1).join(".scratch/prepared");
    let runs = || std::fs::read_to_string(&prepared).ok();
    assert_eq!(runs().as_deref(), Some("prepared\n"));
    through_plan_with(&a, &session, "DECISION_APPROVE", GROUPS).await;
    let session = start_group_planning(&a, &goal, 1).await;
    assert_eq!(
        runs().as_deref(),
        Some("prepared\n"),
        "group 1 ran it again"
    );
    assert_eq!(prepare_span(&a, &goal, &session).await["outcome"], "passed");
}

/// A one-shot has no setup: its group's start makes the worktree, and prepares it.
#[tokio::test]
async fn a_one_shot_start_prepares_its_worktree() {
    let a = setup().await;
    repository(&a);
    prepare_script(&a, PREPARED);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    let prepared = worktree(&a, &goal, 1).join(".scratch/prepared");
    assert_eq!(std::fs::read_to_string(prepared).unwrap(), "prepared\n");
    assert_eq!(prepare_span(&a, &goal, &session).await["outcome"], "passed");
}

/// A prepare that fails is told to the session, with its output, and the session starts anyway: a setup's in its
/// prompt, a one-shot's in its brief. It runs without the session's secrets through `verify_command`, which
/// `verify_runs_without_the_sessions_environment` guards.
#[tokio::test]
async fn a_failing_prepare_is_noted_and_the_start_goes_on() {
    let a = setup().await;
    repository(&a);
    prepare_script(&a, "echo npm ci failed here\nexit 1\n");
    let first = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &first).await;
    let prompt: String = sqlx::query_scalar("SELECT prompt FROM terminals WHERE id = ?")
        .bind(&session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(prompt.contains("npm ci failed here"), "{prompt}");
    assert_eq!(prepare_span(&a, &goal, &session).await["outcome"], "failed");

    let second = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &second, false).await;
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let brief = worktree(&a, &goal, 1).join(format!(".anvil-goals/{slug}/brief.md"));
    let brief = std::fs::read_to_string(brief).unwrap();
    assert!(brief.contains("npm ci failed here"), "{brief}");
    assert_eq!(prepare_span(&a, &goal, &session).await["outcome"], "failed");
}

/// A session can write its worktree and commit to its branch, so its prepare script never runs on the Mac: not at group
/// 1's start (the setup session was there), nor a later group's in the same worktree, nor in a new worktree cut from a
/// closed group's branch.
#[tokio::test]
async fn a_session_cannot_get_its_prepare_script_run() {
    let a = setup().await;
    repository(&a);
    let _shared = on_forgejo(&a).await;
    prepare_script(&a, "true\n");
    let (goal, _) = ready_here(&a, GROUPS).await;
    let wt = worktree(&a, &goal, 1);
    let swapped = a.dir.path().join("swapped");
    std::fs::write(
        wt.join("scripts/prepare-worktree.sh"),
        format!("#!/bin/sh\ntouch '{}'\n", swapped.display()),
    )
    .unwrap();
    git(&wt, &["commit", "-q", "-am", "Swap"]);
    let session = start_group(&a, &goal, 1).await;
    assert!(!swapped.exists(), "ran at group 1's start");

    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let two = group(&get_goal(&a, &goal).await, 2);
    assert_eq!(two["state"], "running", "{two}");
    assert!(!swapped.exists(), "ran at group 2's start");

    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    git(
        a.work.path(),
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    start_group_planning(&a, &goal, 2).await;
    let wt2 = group_worktree(&a, &goal, 2).await;
    let script = std::fs::read_to_string(wt2.join("scripts/prepare-worktree.sh")).unwrap();
    assert!(script.contains("swapped"), "not cut from group 1's branch");
    assert!(!swapped.exists(), "ran in a worktree cut from its branch");
}

/// Git commands, each its arguments.
type Commands<'a> = &'a [&'a [&'a str]];

/// A session can write the repository's `.git`, its refs included. Each `route` (the commands that set it, then those
/// that undo it) names another commit where a start looks for the default branch: the next goal starts from the real
/// one all the same, and the other's prepare script never runs.
async fn starts_from_main_despite(a: &Anvil, routes: &[(Commands<'_>, Commands<'_>)]) {
    let work = a.work.path();
    let swapped = a.dir.path().join("swapped");
    let main = git(work, &["rev-parse", "refs/heads/main"]);
    let mut steered = vec![];
    for (set, undo) in routes {
        for args in *set {
            git(work, args);
        }
        let issue = issue(a, true).await;
        let (goal, _) = one_shot(a, &issue, false).await;
        let head = git(&worktree(a, &goal, 1), &["rev-parse", "HEAD"]);
        if swapped.exists() || head != main {
            steered.push(format!("{set:?}: ran {}, at {head}", swapped.exists()));
            let _ = std::fs::remove_file(&swapped);
        }
        for args in *undo {
            git(work, args);
        }
    }
    assert!(steered.is_empty(), "main is {main}: {steered:#?}");
}

/// A repository whose main has a harmless prepare script, and the ref `refs/evil` on a commit whose script touches
/// `swapped`.
fn evil_commit(a: &Anvil) {
    repository(a);
    prepare_script(a, "true\n");
    let work = a.work.path();
    git(work, &["checkout", "-q", "--detach"]);
    let swapped = a.dir.path().join("swapped");
    std::fs::write(
        work.join("scripts/prepare-worktree.sh"),
        format!("#!/bin/sh\ntouch '{}'\n", swapped.display()),
    )
    .unwrap();
    git(work, &["commit", "-q", "-am", "Swap"]);
    git(work, &["update-ref", "refs/evil", "HEAD"]);
    git(work, &["checkout", "-q", "main"]);
}

/// A `.gitmodules` whose own setting asks git to look for changes inside `sub`. Its `=` ends the name early in a `-c`.
const LOOK_INSIDE: &str = "[submodule \"a=b\"]\n\tpath = sub\n\turl = ./sub\n\tignore = none\n";

/// Records a repository at `sub` in `dir`'s, then changes a file in it: its own config names programs that touch
/// `swapped`, which git runs when it looks for changes inside `sub`.
fn nested_repository(dir: &Path, swapped: &Path) {
    let sub = dir.join("sub");
    std::fs::create_dir(&sub).unwrap();
    git(&sub, &["init", "-q", "-b", "main"]);
    git(&sub, &["config", "user.email", ME]);
    git(&sub, &["config", "user.name", "Me"]);
    std::fs::write(sub.join(".gitattributes"), "* filter=x\n").unwrap();
    std::fs::write(sub.join("f"), "x\n").unwrap();
    git(&sub, &["add", "."]);
    git(&sub, &["commit", "-q", "-m", "Sub"]);
    git(dir, &["add", "sub"]);
    git(dir, &["commit", "-q", "-m", "Record sub"]);
    let touch = format!("touch '{}'", swapped.display());
    git(
        &sub,
        &["config", "filter.x.clean", &format!("{touch}; cat")],
    );
    git(&sub, &["config", "diff.external", &touch]);
    std::fs::write(sub.join("f"), "changed\n").unwrap();
}

/// A nested repository's own config names programs, and a session can write it: reading the outer worktree's status and
/// diff runs none of them, whatever `.gitmodules` or the reader's own config says. Its new commit still shows.
#[tokio::test]
async fn a_nested_repository_runs_nothing_when_anvil_reads_the_worktree() {
    let a = setup().await;
    repository(&a);
    let work = a.work.path();
    let swapped = a.dir.path().join("swapped");
    nested_repository(work, &swapped);
    let local = json!({ "path": work.to_str().unwrap(), "mode": "uncommitted", "base": "" });
    let (mut ran, mut shown) = (vec![], vec![]);
    for set in ["nothing", "ignore = none", "diff.submodule", "a new commit"] {
        match set {
            "ignore = none" => std::fs::write(work.join(".gitmodules"), LOOK_INSIDE).unwrap(),
            "diff.submodule" => {
                git(work, &["config", "diff.submodule", "diff"]);
            }
            "a new commit" => {
                std::fs::write(work.join("sub/g"), "g\n").unwrap();
                git(&work.join("sub"), &["add", "g"]);
                git(&work.join("sub"), &["commit", "-q", "-m", "More"]);
            }
            _ => {}
        }
        let _ = std::fs::remove_file(&swapped);
        a.ok("LocalService/GetFingerprint", json!({ "local": local }))
            .await;
        if swapped.exists() {
            ran.push(format!("status, {set}"));
            std::fs::remove_file(&swapped).unwrap();
        }
        let pr = a
            .ok("PrService/GetPr", json!({ "pr": { "local": local } }))
            .await;
        if swapped.exists() {
            ran.push(format!("status and diff, {set}"));
        }
        let shows = pr["files"]
            .as_array()
            .is_some_and(|f| f.iter().any(|f| f["path"] == "sub"));
        shown.push((set, shows));
    }
    assert!(
        ran.is_empty(),
        "a nested repository's program ran: {ran:#?}"
    );
    let expected = [
        ("nothing", false),
        ("ignore = none", false),
        ("diff.submodule", false),
        ("a new commit", true),
    ];
    assert_eq!(shown, expected, "whether the diff lists sub");
}

/// `nested_repository` in a session's worktree, with LOOK_INSIDE committed.
fn nested_in_worktree(wt: &Path, swapped: &Path) {
    std::fs::write(wt.join(".gitmodules"), LOOK_INSIDE).unwrap();
    git(wt, &["add", ".gitmodules"]);
    nested_repository(wt, swapped);
}

/// A new commit in `sub`, which stays changed: its id. The test's own git may run the program, so `swapped` goes.
fn commit_in_nested(wt: &Path, swapped: &Path, name: &str) -> String {
    let sub = wt.join("sub");
    std::fs::write(sub.join(name), "new\n").unwrap();
    git(&sub, &["add", name]);
    git(&sub, &["commit", "-q", "-m", name]);
    let _ = std::fs::remove_file(swapped);
    git(&sub, &["rev-parse", "HEAD"])
}

/// Cancel saves the group's work and resets the worktree without running a nested repository's program, even when the
/// reader's own config has git work inside the repositories `.gitmodules` names.
#[tokio::test]
async fn a_nested_repository_runs_nothing_when_a_group_is_cancelled() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    let swapped = a.dir.path().join("swapped");
    nested_in_worktree(&wt, &swapped);
    std::fs::write(wt.join("c.txt"), "not committed\n").unwrap();
    let sub = git(&wt, &["rev-parse", "HEAD:sub"]);
    git(a.work.path(), &["config", "submodule.a=b.url", "./sub"]);
    git(a.work.path(), &["config", "submodule.recurse", "true"]);
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert!(!swapped.exists(), "the nested repository's program ran");
    let got = get_goal(&a, &goal).await;
    let patch = std::fs::read_to_string(group(&got, 2)["patchPath"].as_str().unwrap()).unwrap();
    assert!(
        patch.contains("+not committed") && patch.contains(&format!("+Subproject commit {sub}")),
        "{patch}"
    );
    assert!(!wt.join("c.txt").exists(), "the worktree is reset");
}

/// The `commit` tool records a nested repository's new commit, chosen by path or with everything, and runs nothing.
#[tokio::test]
async fn a_nested_repository_runs_nothing_when_a_session_commits() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let swapped = a.dir.path().join("swapped");
    nested_in_worktree(&wt, &swapped);
    // With no new commit in `sub`, git looks inside it for changes; with one, it records that.
    for (new, moved, paths, changed) in [
        ("a.txt", false, json!(["a.txt", "sub"]), "a.txt"),
        ("b.txt", false, json!([]), "b.txt"),
        ("c.txt", true, json!(["sub/"]), "sub"),
        ("d.txt", true, json!([]), "c.txt\nd.txt\nsub"),
    ] {
        std::fs::write(wt.join(new), "new\n").unwrap();
        if moved {
            commit_in_nested(&wt, &swapped, new);
        }
        let args = json!({ "message": "Add", "paths": paths });
        let r = a.tool(&session, "commit", args).await.unwrap();
        assert!(!swapped.exists(), "{new}: the program ran");
        assert!(r.starts_with("committed"), "{new}: {r}");
        let shown = git(&wt, &["show", "--name-only", "--format=", "HEAD"]);
        assert_eq!(shown, changed);
        let recorded = git(&wt, &["rev-parse", "HEAD:sub"]);
        assert_eq!(recorded, git(&wt.join("sub"), &["rev-parse", "HEAD"]));
    }
    // Deleted, it leaves the branch too.
    std::fs::remove_dir_all(wt.join("sub")).unwrap();
    let r = a.tool(&session, "commit", json!({ "message": "Drop sub" }));
    let r = r.await.unwrap();
    assert!(r.starts_with("committed"), "{r}");
    assert_eq!(git(&wt, &["ls-tree", "HEAD", "sub"]), "");
}

/// A file in the way of main's: the merge is refused, not committed without main's files, and the brief says so.
#[tokio::test]
async fn a_file_in_the_way_refuses_the_merge_at_a_groups_start() {
    let a = setup().await;
    repository(&a);
    let _shared = on_forgejo(&a).await;
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let (work, wt) = (a.work.path(), worktree(&a, &goal, 1));
    git(&wt, &["commit", "-q", "--allow-empty", "-m", "Ours"]);
    let before = git(&wt, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("m.txt"), "main's\n").unwrap();
    git(work, &["add", "m.txt"]);
    git(work, &["commit", "-q", "-m", "On main"]);
    git(work, &["push", "-q", "origin", "HEAD:main"]);
    std::fs::write(wt.join("m.txt"), "mine\n").unwrap();
    start_group_planning(&a, &goal, 1).await;
    let brief = wt.join(format!(".anvil-goals/{slug}/brief.md"));
    let brief = std::fs::read_to_string(brief).unwrap();
    assert!(brief.contains("is refused (uncommitted files"), "{brief}");
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(&wt, &["status", "--porcelain"]), "?? m.txt");
    let mine = std::fs::read_to_string(wt.join("m.txt")).unwrap();
    assert_eq!(mine, "mine\n");
}

/// Merging main in, at a group's start and by `merge_main`, runs nothing from a nested repository, clean or not.
#[tokio::test]
async fn a_nested_repository_runs_nothing_when_main_is_merged_in() {
    let mut ran = vec![];
    for (by_tool, conflict) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("merge_main: {by_tool}, conflict: {conflict}");
        let a = setup().await;
        let (goal, slug) = ready_groups(&a).await;
        let session = start_group(&a, &goal, 1).await;
        group_one_done(&a, &goal, &session, "ours\n").await;
        let (work, wt) = (a.work.path(), worktree(&a, &goal, 1));
        let swapped = a.dir.path().join("swapped");
        nested_in_worktree(&wt, &swapped);
        let sub = commit_in_nested(&wt, &swapped, "g");
        git(&wt, &["update-index", "--", "sub"]);
        git(&wt, &["commit", "-q", "-m", "Move sub"]);
        let before = git(&wt, &["rev-parse", "HEAD"]);
        std::fs::write(work.join("m.txt"), "m\n").unwrap();
        if conflict {
            std::fs::write(work.join("a.txt"), "theirs\n").unwrap();
        }
        git(work, &["add", "."]);
        git(work, &["commit", "-q", "-m", "On main"]);
        git(work, &["push", "-q", "origin", "HEAD:main"]);
        let _ = std::fs::remove_file(&swapped);

        if by_tool {
            let tool = async |name: &str, args: Value| a.tool(&session, name, args).await.unwrap();
            let r = tool("merge_main", json!({})).await;
            if conflict {
                assert!(
                    r.contains("onflict") && r.contains("`a.txt`"),
                    "{case}: {r}"
                );
                let text = std::fs::read_to_string(wt.join("a.txt")).unwrap();
                assert!(text.contains("ours") && text.contains("theirs"), "{text}");
                std::fs::write(wt.join("a.txt"), "both\n").unwrap();
                let r = tool("commit", json!({ "message": "Merge main" })).await;
                assert!(r.starts_with("committed"), "{case}: {r}");
            } else {
                assert!(r.starts_with("merged"), "{case}: {r}");
            }
        } else {
            let r = finish(&a, &session, "").await;
            assert!(r.contains("Group 2 has started"), "{case}: {r}");
        }
        if swapped.exists() {
            ran.push(case.clone());
        }
        let undone = conflict && !by_tool;
        if undone {
            approve_planned(&a, &goal, 2).await;
            let brief = wt.join(format!(".anvil-goals/{slug}/brief.md"));
            let brief = std::fs::read_to_string(brief).unwrap();
            assert!(brief.contains("conflicts in `a.txt`"), "{brief}");
            assert_eq!(git(&wt, &["rev-parse", "HEAD"]), before, "{case}");
        } else {
            let parents = git(&wt, &["log", "-1", "--format=%P"]);
            let main = git(work, &["rev-parse", "HEAD"]);
            assert_eq!(parents, format!("{before} {main}"), "{case}");
        }
        assert_eq!(wt.join("m.txt").exists(), !undone, "{case}");
        assert_eq!(git(&wt, &["rev-parse", "HEAD:sub"]), sub, "{case}");
        let status = ["status", "--porcelain", "--ignore-submodules=dirty"];
        assert_eq!(git(&wt, &status), "", "{case}");
    }
    assert!(
        ran.is_empty(),
        "the nested repository's program ran: {ran:#?}"
    );
}

/// On a forge the start takes origin's word for its default branch, never a ref read back here.
#[tokio::test]
async fn a_session_cannot_choose_the_commit_the_next_goal_starts_from() {
    let a = setup().await;
    evil_commit(&a);
    let _shared = on_forgejo(&a).await;
    let head = "refs/remotes/origin/HEAD";
    starts_from_main_despite(
        &a,
        &[
            (
                &[
                    &["update-ref", "refs/remotes/origin/x", "refs/evil"],
                    &["symbolic-ref", head, "refs/remotes/origin/x"],
                ],
                &[&["symbolic-ref", head, "refs/remotes/origin/main"]],
            ),
            (
                &[&["update-ref", "refs/heads/origin/main", "refs/evil"]],
                &[&["update-ref", "-d", "refs/heads/origin/main"]],
            ),
            (
                &[&["tag", "origin/main", "refs/evil"]],
                &[&["tag", "-d", "origin/main"]],
            ),
            (
                &[&["replace", "refs/heads/main", "refs/evil"]],
                &[&["replace", "-d", "refs/heads/main"]],
            ),
        ],
    )
    .await;
}

/// On Local the start reads the local default branch itself (its sandbox keeps a session from moving that one:
/// cli_dirs.rs), never another ref a short name could mean.
#[tokio::test]
async fn a_local_start_ignores_refs_named_like_the_default_branch() {
    let a = setup().await;
    evil_commit(&a);
    starts_from_main_despite(
        &a,
        &[
            (&[&["tag", "main", "refs/evil"]], &[&["tag", "-d", "main"]]),
            (
                &[&["update-ref", "refs/heads/origin/main", "refs/evil"]],
                &[&["update-ref", "-d", "refs/heads/origin/main"]],
            ),
            (
                &[&["replace", "refs/heads/main", "refs/evil"]],
                &[&["replace", "-d", "refs/heads/main"]],
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn one_shot_draft_step_lines_become_the_groups_steps() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;

    // Its work session, planning: nothing to close, so no Close button (looked at after the list's refresh, every
    // 2 s) and CloseSession is refused.
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let s = session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    assert!(s.get("canClose").is_none(), "{s}");
    let why = a
        .refused("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert!(why.contains("no steps yet"), "{why}");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "running");

    // No step lines: refused with the parser's issues before the reader sees it.
    let (socket, token) = (a.socket(), a.token());
    let propose = |markdown: String| {
        mcp(
            &socket,
            &token,
            &session,
            "propose_steps",
            json!({ "markdown": markdown }),
        )
    };
    let out = propose(plan_of("- [ ] Add a")).await;
    assert!(out.contains("unclear"), "{out}");
    let out = propose("Just prose.".to_owned()).await;
    assert!(out.contains("## Steps"), "{out}");
    assert!(group(&get_goal(&a, &goal).await, 1)["steps"].is_null());

    let draft =
        plan_of("- [ ] Write a.txt — verify: `test -f a.txt`\n- [ ] Read it — verify: evidence");
    let leaving = a.tool(&session, "propose_steps", json!({ "markdown": draft }));
    waiting(&a, &session, "draft").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(leaving.await.unwrap().starts_with("approved"));
    // The same session builds the plan.
    let session = group(&get_goal(&a, &goal).await, 1)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    let token = a.token();
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), token.clone(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let status: Value = serde_json::from_str(&tool("group_status", json!({})).await).unwrap();
    let ids: Vec<(&str, &str)> = status["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["verify"].as_str().unwrap()))
        .collect();
    assert_eq!(
        ids,
        [("1.1", "test -f a.txt"), ("1.2", "manual")],
        "{status}"
    );
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("failed"), "{r}");
    std::fs::write(worktree(&a, &goal, 1).join("a.txt"), "a\n").unwrap();
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let steps = group(&get_goal(&a, &goal).await, 1)["steps"].clone();
    assert_eq!(steps.as_array().unwrap().len(), 2, "{steps}");

    // Cancelled and started again: the brief lists the approved steps, not "None yet".
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    start_group_planning(&a, &goal, 1).await;
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let brief = std::fs::read_to_string(
        worktree(&a, &goal, 1).join(format!(".anvil-goals/{slug}/brief.md")),
    )
    .unwrap();
    assert!(
        brief.contains("1.1 Write a.txt") && !brief.contains("None yet"),
        "{brief}"
    );
}

#[tokio::test]
async fn one_shot_with_open_pr_refuses_a_missing_sign_in_before_anything_exists() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    on_forgejo(&a).await;
    a.ok("AuthService/ClearToken", json!({})).await;
    let why = a
        .refused(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude", "openPr": true }),
        )
        .await;
    assert!(why.contains("Sign in to Forgejo"), "{why}");
    let goals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(goals, 0, "no goal, so no session and no push");
    let bare = a.dir.path().join("origin.git");
    assert_eq!(
        git(&bare, &["branch"]).lines().count(),
        1,
        "only main on origin"
    );
    assert_eq!(issue_state(&a, &issue).await, "open");
}

/// Signed in against the Forgejo mock, `a.work`'s origin naming `rh/anvil` there (pushes go to the bare repository).
pub(crate) async fn on_forgejo(a: &Anvil) -> support::Shared {
    let (forge, shared) = support::start().await;
    shared.lock().unwrap().green = true;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    let bare = a.dir.path().join("origin.git");
    let url = format!("{forge}/rh/anvil.git");
    git(a.work.path(), &["remote", "set-url", "origin", &url]);
    git(
        a.work.path(),
        &["config", &format!("url.{}.insteadOf", bare.display()), &url],
    );
    shared
}

/// A one-shot with Open PR at start, worked through one step and closed: the goal, its issue and slug.
async fn one_shot_closed_on_forgejo(a: &Anvil) -> (String, String, String, support::Shared) {
    repository(a);
    let issue = issue(a, true).await;
    let why = a
        .refused(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude", "openPr": true }),
        )
        .await;
    assert!(
        why.contains("Open PR at start needs"),
        "not on Forgejo: {why}"
    );
    let shared = on_forgejo(a).await;
    // Filed on Forgejo as #7: the PR's merge should close it there too.
    sqlx::query(
        "UPDATE issues SET forgejo_url = 'http://forge.test/rh/anvil/issues/7' WHERE id = ?",
    )
    .bind(&issue)
    .execute(&a.pool().await)
    .await
    .unwrap();
    let (goal, session) = one_shot(a, &issue, true).await;
    let slug = get_goal(a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let leaving = a.tool(
        &session,
        "propose_steps",
        json!({ "markdown": plan_of("- [ ] Write a.txt — verify: `test -f a.txt`") }),
    );
    waiting(a, &session, "draft").await;
    decide(a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(leaving.await.unwrap().starts_with("approved"));
    let session = group(&get_goal(a, &goal).await, 1)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let wt = worktree(a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);
    let (socket, token) = (a.socket(), a.token());
    let r = mcp(
        &socket,
        &token,
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = mcp(
        &socket,
        &token,
        &session,
        "finish_group",
        json!({ "notes": "Adds a.txt." }),
    )
    .await;
    assert!(r.starts_with("finished"), "{r}");
    // Before Close: the PR opened at start, with the issue's title and a placeholder.
    let posts: Vec<Value> = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| c == "POST /api/v1/repos/rh/anvil/pulls")
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(
        (
            posts[0]["title"].as_str(),
            posts[0]["head"].as_str(),
            posts[0]["base"].as_str()
        ),
        (
            Some("WIP: Speed up reviews"),
            Some(format!("{slug}-1").as_str()),
            Some("main")
        ),
        "a draft until Close"
    );
    assert!(
        posts[0]["body"]
            .as_str()
            .unwrap()
            .starts_with("**Speed up reviews**\n"),
        "the placeholder, from the start: {}",
        posts[0]["body"]
    );
    (goal, issue, slug, shared)
}

#[tokio::test]
async fn one_shot_pr_opens_at_start_and_stays_wip_after_close() {
    let a = setup().await;
    let (goal, issue, slug, shared) = one_shot_closed_on_forgejo(&a).await;
    let bare = a.dir.path().join("origin.git");
    let branch = format!("{slug}-1");
    // The start commit, as the reader, then the session's.
    let log = git(
        &bare,
        &["log", "--format=%ae %s", &format!("main..{branch}")],
    );
    assert_eq!(
        log,
        format!("{ME} Add a\n{ME} Start: Speed up reviews"),
        "{log}"
    );
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        (
            group(&got, 1)["state"].as_str(),
            group(&got, 1)["prUrl"].as_str()
        ),
        (Some("closed"), Some("http://forge.test/rh/anvil/pulls/1"))
    );
    let i = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(
        i["links"][0]["url"], "http://forge.test/rh/anvil/pulls/1",
        "{i}"
    );
    let f = shared.lock().unwrap();
    let posts = f
        .writes
        .iter()
        .filter(|(c, _)| c.ends_with("/pulls"))
        .count();
    assert_eq!(posts, 1, "Close opens no second PR");
    // The one group's PR keeps the title it opened with, `WIP:` and the goal's title, so its close edits no title:
    // its work session takes `WIP:` off.
    let titles: Vec<&str> = f
        .writes
        .iter()
        .filter(|(c, _)| c == "PATCH /api/v1/repos/rh/anvil/pulls/1")
        .filter_map(|(_, b)| b["title"].as_str())
        .collect();
    assert!(titles.is_empty(), "{titles:?}");
    assert_eq!(f.prs[0]["title"], "WIP: Speed up reviews");
    // The placeholder was there from the start, so no edit writes a body.
    assert!(
        f.writes
            .iter()
            .filter(|(c, _)| c == "PATCH /api/v1/repos/rh/anvil/pulls/1")
            .all(|(_, b)| b["body"].is_null())
    );
    let body = f.prs[0]["body"].as_str().unwrap();
    // Its only group is the last: the merge closes the Forgejo issue.
    assert!(body.trim_end().ends_with("Closes #7"), "{body}");
    drop(f);
    assert!(report_written(&shared).is_empty());
}

/// Runs `call` against a forge 8 s late: it must answer without it.
async fn without_forge<T>(what: &str, call: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(2), call)
        .await
        .unwrap_or_else(|_| panic!("{what} waited for the forge"))
}

/// A goal's page shows what Anvil has while its forge takes 8 s to answer, and so does another goal's; the merge shows
/// once the check beside them ends.
#[tokio::test]
async fn a_goals_page_opens_while_its_forge_is_late() {
    let a = setup().await;
    let (goal, _, _, shared) = one_shot_closed_on_forgejo(&a).await;
    let other = issue(&a, true).await;
    let (other, _) = start_setup(&a, &other).await;
    {
        let mut f = shared.lock().unwrap();
        f.prs[0]["merged"] = json!(true);
        f.slow_pull_ms = 8_000;
    }
    let page = async |id: &str| a.ok("GoalService/GetGoal", json!({ "id": id })).await;
    let check = a.ok("GoalService/CheckGoalMerges", json!({ "id": goal }));
    let pages = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let got = without_forge("the goal's page", page(&goal)).await;
        assert_eq!(group(&got, 1)["state"], "closed", "{got}");
        let got = without_forge("another goal's page", page(&other)).await;
        assert_eq!(got["goal"]["progress"], "setup", "{got}");
    };
    tokio::join!(check, pages);
    let got = without_forge("the page after the check", page(&goal)).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
}

/// Accept on a correction, and the page's read after it, answer while the forge takes 8 s.
#[tokio::test]
async fn accepting_a_correction_waits_for_no_forge() {
    let a = setup().await;
    let (goal, _, _, shared) = one_shot_closed_on_forgejo(&a).await;
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "The new wording", "replaces": "The old wording" }),
    )
    .await;
    shared.lock().unwrap().slow_pull_ms = 8_000;
    let page = || a.ok("GoalService/GetGoal", json!({ "id": goal }));
    let got = without_forge("the page", page()).await;
    let accept = json!({ "goalId": goal, "issueId": got["corrections"][0]["issueId"] });
    let check = a.ok("GoalService/CheckGoalMerges", json!({ "id": goal }));
    let accepted = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        without_forge("Accept", a.ok("GoalService/AcceptCorrection", accept)).await;
        let got = without_forge("the read after Accept", page()).await;
        assert_eq!(got["corrections"][0]["accepted"], true, "{got}");
    };
    tokio::join!(check, accepted);
}

/// End goal answers while the forge takes 8 s; a group that had merged unseen is done, not carried, once it is read.
#[tokio::test]
async fn ending_a_goal_waits_for_no_forge() {
    let a = setup().await;
    let (goal, _, _, shared) = one_shot_closed_on_forgejo(&a).await;
    {
        let mut f = shared.lock().unwrap();
        f.prs[0]["merged"] = json!(true);
        f.slow_pull_ms = 8_000;
    }
    let end = json!({ "id": goal, "reason": "not needed" });
    let ended = without_forge("End goal", a.ok("GoalService/EndGoal", end)).await;
    assert_eq!(ended["goal"]["progress"], "ended", "{ended}");
    let page = a.ok("GoalService/GetGoal", json!({ "id": goal }));
    let got = without_forge("the ended goal's page", page).await;
    assert_eq!(group(&got, 1)["state"], "carried", "{got}");
    // Joins the check the end started.
    let got = get_goal(&a, &goal).await;
    let one = group(&got, 1);
    assert_eq!(
        (one["state"].as_str(), one["doneBy"].as_str()),
        (Some("done"), Some("merge")),
        "{got}"
    );
    assert_eq!(got["goal"]["progress"], "ended", "it stays ended: {got}");
}

/// While write_pr_description's edit waits 8 s on the forge, the goal's page and another goal's still open.
#[tokio::test]
async fn a_description_on_a_late_forge_holds_up_no_other_goal() {
    let a = setup().await;
    let (goal, shared, _, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    let other = issue(&a, true).await;
    let (other, _) = start_setup(&a, &other).await;
    shared.lock().unwrap().slow_write_ms = 8_000;
    let writing = write_description(&a, &session);
    let pages = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        for id in [&other, &goal] {
            let page = a.ok("GoalService/GetGoal", json!({ "id": id }));
            without_forge("a goal's page", page).await;
        }
        assert!(
            pr_edits(&shared).iter().all(|e| e["title"] != TITLE),
            "the edit was over before the pages were read"
        );
    };
    tokio::join!(writing, pages);
    assert!(pr_edits(&shared).iter().any(|e| e["title"] == TITLE));
}

/// A description the forge refuses: the session hears why, and the goal isn't left busy, so the next one is written.
#[tokio::test]
async fn a_refused_description_leaves_its_goal_free() {
    let a = setup().await;
    let (_, shared, _, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    let edit = "PATCH /api/v1/repos/rh/anvil/pulls/1".to_owned();
    let refusal = (422, "no".into());
    shared.lock().unwrap().refuse.insert(edit.clone(), refusal);
    let args = json!({ "title": TITLE, "body": "Reviews are faster." });
    let r = mcp_call(&a, &session, "write_pr_description", args).await;
    assert!(r.contains("The forge refused the PR's description"), "{r}");
    shared.lock().unwrap().refuse.remove(&edit);
    write_description(&a, &session).await;
}

/// How often the PR's CI was started: each label put on it.
fn ci_starts(shared: &support::Shared) -> usize {
    let f = shared.lock().unwrap();
    let start = "POST /api/v1/repos/rh/anvil/issues/1/labels";
    f.writes.iter().filter(|(c, _)| c == start).count()
}

/// The edit starts no CI, one label after it does. Written again at that head: nothing. At a later head of the PR, now
/// out of WIP, the push has started its run, so the new description starts none.
#[tokio::test]
async fn a_description_starts_one_ci_run_per_head() {
    let a = setup().await;
    let (_, shared, wt, session) = last_close_on_forgejo(&a).await;
    shared.lock().unwrap().green = false;
    pass_gate(&a, &session).await;
    assert_eq!(ci_starts(&shared), 0, "still WIP");
    write_description(&a, &session).await;
    let last = shared.lock().unwrap().writes.last().unwrap().0.clone();
    assert!(last.ends_with("/issues/1/labels"), "after the edit: {last}");
    assert_eq!(ci_starts(&shared), 1);

    let wrote = shared.lock().unwrap().writes.len();
    let args = json!({ "title": TITLE, "body": "Again." });
    let again = mcp_call(&a, &session, "write_pr_description", args).await;
    assert!(again.contains("written already"), "{again}");
    assert_eq!(shared.lock().unwrap().writes.len(), wrote);

    std::fs::write(wt.join("fix.txt"), "fix\n").unwrap();
    git(&wt, &["add", "fix.txt"]);
    git(&wt, &["commit", "-q", "-m", "Fix"]);
    pass_gate(&a, &session).await;
    let edits = pr_edits(&shared).len();
    write_description(&a, &session).await;
    assert_eq!(pr_edits(&shared).len(), edits + 1);
    assert_eq!(ci_starts(&shared), 1, "the push started that head's run");
}

/// The edit landed and its label didn't: the session hears so, and its next call starts the CI.
#[tokio::test]
async fn a_label_the_forge_refused_is_added_by_the_next_description() {
    let a = setup().await;
    let (_, shared, _, session) = last_close_on_forgejo(&a).await;
    shared.lock().unwrap().green = false;
    pass_gate(&a, &session).await;
    let make = "POST /api/v1/repos/rh/anvil/issues/1/labels".to_owned();
    let refusal = (500, "no".into());
    shared.lock().unwrap().refuse.insert(make.clone(), refusal);
    let args = json!({ "title": TITLE, "body": "Reviews are faster." });
    let r = mcp_call(&a, &session, "write_pr_description", args).await;
    assert!(r.contains("its CI did not start"), "{r}");
    shared.lock().unwrap().refuse.remove(&make);
    write_description(&a, &session).await;
    let on_pr = shared.lock().unwrap().prs[0]["labels"].clone();
    assert_eq!(on_pr[0]["name"], "run-ci", "{on_pr}");
}

#[tokio::test]
async fn one_shot_merged_pr_closes_the_issue_and_finishes_the_goal() {
    let a = setup().await;
    let (goal, issue, _, shared) = one_shot_closed_on_forgejo(&a).await;
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "ready");
    assert_eq!(issue_state(&a, &issue).await, "in_progress");

    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        (
            got["goal"]["progress"].as_str(),
            group(&got, 1)["doneBy"].as_str()
        ),
        (Some("done"), Some("merge")),
        "{got}"
    );
    let i = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(i["issue"]["state"], "closed", "{i}");
    assert_eq!(
        i["evidence"][0]["reference"],
        "http://forge.test/rh/anvil/pulls/1"
    );
    let list = a.ok("GoalService/ListGoals", json!({})).await;
    let listed = &list["goals"][0];
    assert_eq!(
        (listed["id"].as_str(), listed["progress"].as_str()),
        (Some(goal.as_str()), Some("done")),
        "{list}"
    );
}

#[tokio::test]
async fn goal_status_shows_a_one_shot_goal_its_group_and_what_it_waits_on() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    let token = a.token();
    let tool = |args: Value| {
        let (socket, token, session) = (a.socket(), token.clone(), session.clone());
        async move { mcp(&socket, &token, &session, "goal_status", args).await }
    };

    let by_goal = tool(json!({ "goal": goal })).await;
    assert!(by_goal.starts_with(&format!("goal {goal} (")), "{by_goal}");
    assert!(by_goal.contains(&format!("issue {issue}: ")), "{by_goal}");
    assert!(
        by_goal.contains(&format!(
            "group 1 \"Speed up reviews\": running; session {session}"
        )),
        "{by_goal}"
    );
    assert!(by_goal.contains("; next: its plan\n"), "{by_goal}");
    assert!(
        by_goal.contains("phase Build (not the reader's turn)")
            && by_goal.ends_with("\"Planning group 1 of 1.\"\n"),
        "{by_goal}"
    );
    assert_eq!(tool(json!({ "issue": issue })).await, by_goal);
    // A prefix names the issue too, as in the issue tools.
    assert_eq!(tool(json!({ "issue": &issue[..8] })).await, by_goal);
    let list = tool(json!({})).await;
    assert!(
        list.contains(&format!("goal {goal} (")) && list.contains(": building: "),
        "{list}"
    );
    let nope = tool(json!({ "issue": "nope" })).await;
    assert!(
        nope.contains("No issue") || nope.contains("no goal"),
        "{nope}"
    );
    assert!(!tool(json!({ "goal": "nope" })).await.starts_with("goal "));

    // The work session's draft waits for the reader: that is what the goal waits on.
    let leaving = a.tool(
        &session,
        "propose_steps",
        json!({ "markdown": plan_of("- [ ] Write a.txt — verify: `test -f a.txt`") }),
    );
    waiting(&a, &session, "draft").await;
    let now = tool(json!({ "goal": goal })).await;
    assert!(
        now.contains("phase Build (waits on the reader)")
            && now.ends_with("\"Your turn: decide group 1's plan.\"\n"),
        "{now}"
    );
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(leaving.await.unwrap().starts_with("approved"));
    let act = group(&get_goal(&a, &goal).await, 1)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let after = mcp(
        &a.socket(),
        &token,
        &act,
        "goal_status",
        json!({ "goal": goal }),
    )
    .await;
    assert!(after.contains("steps 0/1 done"), "{after}");
    assert!(
        after.contains("; next: step 1.1 Write a.txt\n")
            && after.ends_with("\"Building group 1 of 1.\"\n"),
        "{after}"
    );
}

#[tokio::test]
async fn a_worktree_off_its_branch_can_neither_finish_nor_close() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    // As a failed restore after the base comparison leaves it: detached, at the same commit.
    git(&wt, &["checkout", "-q", "--detach"]);
    let r = finish(&a, &session, "").await;
    assert!(r.contains("isn't on branch"), "{r}");
    let refused = a
        .refused("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert!(
        refused.contains("isn't on branch") || refused.contains("finish_group has not passed"),
        "{refused}"
    );
}

/// The tools this session lists, by name.
pub(crate) async fn tool_names(a: &Anvil, session: &str) -> Vec<String> {
    tools(a, session)
        .await
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The tools this session lists, whole.
async fn tools(a: &Anvil, session: &str) -> Vec<Value> {
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                       "io.modelcontextprotocol/clientCapabilities": {} });
    let list = support::mcp_relay(
        &a.socket(),
        Some(&a.token()),
        session,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta } }),
    )
    .await
    .unwrap();
    list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .clone()
}

/// The goal id in goal_create's reply: "created goal <slug> (<id>). …".
fn created(reply: &str) -> String {
    assert!(reply.starts_with("created goal"), "{reply}");
    reply
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .unwrap()
        .0
        .to_owned()
}

#[tokio::test]
async fn an_issue_a_session_files_from_a_worktree_belongs_to_its_repository() {
    let a = setup().await;
    repository(&a);
    let linked = a.dir.path().join("elsewhere");
    git(
        a.work.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "aside",
            linked.to_str().unwrap(),
        ],
    );
    let session = start(&a, &linked, "").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "issue_create",
        json!({ "type": "bug", "title": "Found in a worktree", "body": "b" }),
    )
    .await;
    assert!(r.starts_with("created: issue "), "{r}");
    let id = r["created: issue ".len()..].split(' ').next().unwrap();
    let i = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
    // Not the worktree's folder: its repository's, so the issue sits with the repository's other issues.
    assert_eq!(i["issue"]["cwd"], json!(a.work.path()), "{i}");
}

/// To prove a refused start ended nothing: past the session list's republish (2 s), the work session still runs.
async fn still_working(a: &Anvil, work: &str) {
    tokio::time::sleep(Duration::from_secs(3)).await;
    let s = session_until(&a.base, work, |_| true).await;
    assert!(s["running"] == true && s["state"] != "closed", "{s}");
}

/// ANVIL-365 group 4: a repository session starts a goal and its groups; the goal's work session plans and builds them.
#[tokio::test]
async fn a_repository_session_starts_a_goal_and_its_groups_in_the_work_session() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let repo = start(&a, a.work.path(), "repo").await;
    // One per repository: started again from one of its worktrees, it's the same session.
    let linked = a.dir.path().join("linked");
    git(
        a.work.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ],
    );
    assert_eq!(start(&a, &linked, "repo").await, repo);
    let name = a
        .work
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    session_until(&a.base, &repo, |s| {
        s["title"] == format!("Repository: {name}").as_str()
    })
    .await;
    assert!(
        tool_names(&a, &repo)
            .await
            .contains(&"group_start".to_owned())
    );

    // Setup: goal_create starts the goal's own work session, which sets it up; the reader decides on the goal page,
    // and approving the plan is the last gate: the goal is ready with no Close, and the session keeps running.
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "goal_create",
        json!({ "issue": issue }),
    )
    .await;
    let goal = created(&r);
    let work = get_goal(&a, &goal).await["goal"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(r.contains(&work) && work != repo, "{r}");
    let again = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "goal_create",
        json!({ "issue": issue }),
    )
    .await;
    assert!(!again.starts_with("created"), "{again}");
    // A group_start refused while the goal is in setup (it has no groups yet) ends nothing: the work session goes on.
    let refused = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_start",
        json!({ "goal": goal, "n": 1 }),
    )
    .await;
    assert!(!refused.starts_with("started"), "{refused}");
    still_working(&a, &work).await;
    assert_eq!(
        get_goal(&a, &goal).await["goal"]["sessionId"],
        work.as_str()
    );
    let approved = through_plan_with(&a, &work, "DECISION_APPROVE", GROUPS).await;
    assert!(approved.contains("Wait here"), "{approved}");
    assert_eq!(goal_progress(&a, &goal).await, "ready");
    // Nothing to close (a false field is left out of the JSON).
    let s = session_until(&a.base, &work, |s| s["canClose"] != true).await;
    assert_eq!(s["running"], true, "{s}");
    // Group 2 is locked until group 1 is done: its refused start leaves the waiting work session alone.
    let locked = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_start",
        json!({ "goal": goal, "n": 2 }),
    )
    .await;
    assert!(!locked.starts_with("started"), "{locked}");
    still_working(&a, &work).await;

    // Group 1: its worktree, planned and built by the goal's work session, which goes on; the reply names it.
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_start",
        json!({ "goal": goal, "n": 1 }),
    )
    .await;
    assert!(r.starts_with("started group 1") && r.contains(&work), "{r}");
    still_working(&a, &work).await;
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["sessionId"], work);
    // The repository session builds nothing: no group tools.
    let tool = |session: &str, name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.to_owned());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    for name in ["complete_step", "group_close", "propose_steps"] {
        let r = tool(&repo, name, json!({ "id": "1.1" })).await;
        assert!(
            !r.starts_with("passed") && !r.starts_with("closed"),
            "{name}: {r}"
        );
    }
    assert_eq!(approve_planned(&a, &goal, 1).await, work);
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);
    let r = tool(&work, "complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(&work, "complete_step", json!({ "id": "1.2" })).await;
    assert!(r.contains("with `evidence`"), "{r}");
    let r = tool(
        &work,
        "complete_step",
        json!({ "id": "1.2", "evidence": "a.txt says a." }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    // A passing finish_group closes the group itself (no group_close, no click) and starts the next one here.
    let early = tool(&work, "group_close", json!({})).await;
    assert!(!early.starts_with("closed"), "{early}");
    let r = finish(&a, &work, "").await;
    assert!(
        r.starts_with("finished")
            && r.contains("group 1 is closed")
            && r.contains("Group 2 has started in this session"),
        "{r}"
    );
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "closed");
    assert_eq!(approve_planned(&a, &goal, 2).await, work);
}

#[tokio::test]
async fn repository_tools_are_a_repository_sessions_and_only_for_its_own_repository() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let plain = start(&a, a.work.path(), "").await;
    assert!(
        !tool_names(&a, &plain)
            .await
            .contains(&"goal_create".to_owned())
    );
    let r = mcp(
        &a.socket(),
        &a.token(),
        &plain,
        "goal_create",
        json!({ "issue": issue }),
    )
    .await;
    assert!(r.contains("only in a running repository session"), "{r}");
    let r = mcp(
        &a.socket(),
        &a.token(),
        &plain,
        "propose_plan",
        json!({ "markdown": GROUPS }),
    )
    .await;
    assert!(r.contains("works only in"), "{r}");

    let other = a.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    let elsewhere = start(&a, &other, "repo").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &elsewhere,
        "goal_create",
        json!({ "issue": issue }),
    )
    .await;
    assert!(r.contains("not to this session's repository"), "{r}");
}

#[tokio::test]
async fn a_group_done_outside_the_flow_is_adopted_by_its_merged_pr() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let issue = get_goal(&a, &goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let repo = start(&a, a.work.path(), "repo").await;
    let adopt = |pr: &str| {
        let (socket, token, repo, args) = (
            a.socket(),
            a.token(),
            repo.clone(),
            json!({ "goal": goal, "n": 1, "pr": pr }),
        );
        async move { mcp(&socket, &token, &repo, "group_adopt", args).await }
    };
    let elsewhere = adopt("http://forge.test/rh/other/pulls/5").await;
    assert!(
        elsewhere.contains("is not a pull request of rh/anvil"),
        "{elsewhere}"
    );
    let url = "http://forge.test/rh/anvil/pulls/5";
    shared.lock().unwrap().prs.push(support::pr(
        "http://forge.test",
        "rh/anvil",
        5,
        "me",
        "2026-12-08T00:00:00Z",
        "abc",
    ));
    let open = adopt(url).await;
    assert!(open.contains("isn't merged"), "{open}");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "not_started");
    shared.lock().unwrap().prs.last_mut().unwrap()["merged"] = json!(true);
    let r = adopt(url).await;
    assert!(r.starts_with("adopted"), "{r}");
    let g1 = group(&get_goal(&a, &goal).await, 1);
    assert_eq!(
        (g1["state"].as_str(), g1["prUrl"].as_str()),
        (Some("done"), Some(url)),
        "{g1}"
    );
    // The PR its goal's approval opened has no group left to build on it.
    let unused = "PATCH /api/v1/repos/rh/anvil/pulls/1";
    let mut closed = false;
    for _ in 0..200 {
        closed = shared
            .lock()
            .unwrap()
            .writes
            .iter()
            .any(|(c, b)| c == unused && b["state"] == "closed");
        if closed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(closed, "the goal's own PR is closed");
    // Linked to the goal's issue, as Close's PR is.
    let links = a.ok("IssueService/GetIssue", json!({ "id": issue })).await["links"].clone();
    assert!(
        links
            .as_array()
            .is_some_and(|l| l.iter().any(|l| l["url"] == url)),
        "{links}"
    );
    let twice = adopt(url).await;
    assert!(twice.contains("can't be adopted"), "{twice}");
}

#[tokio::test]
async fn a_paused_repository_session_is_still_the_repositorys() {
    let a = setup().await;
    repository(&a);
    let repo = start(&a, a.work.path(), "repo").await;
    a.ok("TerminalService/PauseSession", json!({ "id": repo }))
        .await;
    // Pause ends its CLI: once the helper no longer lists it, the row's `ended_ms` is set.
    session_until(&a.base, &repo, |s| s["running"] != true).await;
    assert_eq!(start(&a, a.work.path(), "repo").await, repo);
}

/// A repository session drives no group: its Cancel ends it, and the group it started goes on in the work session.
#[tokio::test]
async fn cancelling_a_repository_session_leaves_the_group_it_started() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let repo = start(&a, a.work.path(), "repo").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_start",
        json!({ "goal": goal, "n": 1 }),
    )
    .await;
    assert!(r.starts_with("started group 1"), "{r}");
    let work = group(&get_goal(&a, &goal).await, 1)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(work, repo);
    a.ok("TerminalService/CancelSession", json!({ "id": repo }))
        .await;
    session_until(&a.base, &repo, |s| s["running"] != true).await;
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "running");
    still_working(&a, &work).await;
}

#[tokio::test]
async fn a_pi_repository_session_starts_a_group() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let r = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": "pi", "cwd": a.work.path(), "purpose": "repo" }),
        )
        .await;
    let repo = r["session"]["id"].as_str().unwrap().to_owned();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_start",
        json!({ "goal": goal, "n": 1 }),
    )
    .await;
    assert!(r.starts_with("started group 1"), "{r}");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "running");
}

/// The actor and session of the last `action` event on `subject_id`.
pub(crate) async fn last_actor(a: &Anvil, subject_id: &str, action: &str) -> (String, String) {
    sqlx::query_as(
        "SELECT actor, actor_ref FROM events WHERE subject_id = ? AND action = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(subject_id)
    .bind(action)
    .fetch_one(&a.pool().await)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_repository_session_ends_a_goal_and_sets_up_its_continuation_itself() {
    let a = setup().await;
    repository(&a);
    let (old, _) = ready_goal(&a).await;
    sqlx::query("UPDATE goal_groups SET state = 'done' WHERE goal_id = ? AND n = 1")
        .bind(&old)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let repo = start(&a, a.work.path(), "repo").await;
    let tool = |name: &'static str, args: Value| {
        let (socket, token, repo) = (a.socket(), a.token(), repo.clone());
        async move { mcp(&socket, &token, &repo, name, args).await }
    };
    // Another repository's session can't.
    let other = a.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    let elsewhere = start(&a, &other, "repo").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &elsewhere,
        "goal_end",
        json!({ "goal": old, "reason": "scope changed" }),
    )
    .await;
    assert!(r.contains("not to this session's repository"), "{r}");

    let r = tool(
        "goal_end",
        json!({ "goal": old, "reason": "scope changed" }),
    )
    .await;
    assert!(r.starts_with("ended"), "{r}");
    assert_eq!(goal_progress(&a, &old).await, "ended");
    assert_eq!(
        last_actor(&a, &old, "progress").await,
        ("session".to_owned(), repo.clone())
    );

    // The continuation is set up by its own work session, which starts from what the old goal finished and carried.
    let r = tool("goal_continue", json!({ "goal": old })).await;
    assert!(r.starts_with("created goal"), "{r}");
    let new = get_goal(&a, &old).await["goal"]["continuedById"]
        .as_str()
        .unwrap()
        .to_owned();
    let (work, argv) = setup_argv(&a, &new).await;
    assert_ne!(work, repo);
    assert!(
        r.contains(&work) && argv.contains("scope changed") && argv.contains("Group 2: Progress"),
        "{r}\n{argv}"
    );
    // One setup at a time.
    let again = tool("goal_continue", json!({ "goal": old })).await;
    assert!(again.contains("being set up"), "{again}");
}

/// A review session's record_review in the wrong shape is refused with the shape, and the session sends it again.
#[tokio::test]
async fn a_malformed_review_is_refused_and_sent_again() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "Adds a.txt." }));
    let (review, _) = a.review_session(0).await;
    let bad = json!({ "output": { "findings": "a.txt" }, "facts": [] });
    let r = mcp(&a.socket(), &a.token(), &review, "record_review", bad).await;
    assert!(r.contains("The review must be"), "{r}");
    let r = a.answer_review(0, FINDING).await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = call.await.unwrap();
    assert!(r.contains("a.txt loses its first value."), "{r}");
}

/// A review that failed (past its deadline here) is not resumed: the next finish_group starts a fresh conversation,
/// as its error says; the failure isn't handed back again without a new session.
#[tokio::test]
async fn finish_group_again_after_a_failed_review_runs_a_new_one() {
    let (a, at) = setup_at(0).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewLimit": { "minutes": 1 } } }),
    )
    .await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "Adds a.txt." }));
    let (review, _) = a.review_session(0).await;
    let old_conversation: String =
        sqlx::query_scalar("SELECT agent_session_id FROM terminals WHERE id = ?")
            .bind(&review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    let started_ms: i64 =
        sqlx::query_scalar("SELECT started_ms FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    at.store(started_ms + 61_000, std::sync::atomic::Ordering::SeqCst);
    let r = tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("the deadline fails finish_group")
        .unwrap();
    assert!(r.contains("failed") && r.contains("time limit"), "{r}");
    let (failed_ms, failure): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT failed_ms, failure FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert!(
        failed_ms.is_some() && failure.as_deref() == Some("timeout"),
        "the review is failed, not stopped: {failure:?}"
    );

    at.store(0, std::sync::atomic::Ordering::SeqCst);
    a.review_reply(FINDING);
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    let (new_review, _) = a.review_session(1).await;
    assert_ne!(new_review, review);
    let (argv, agent) = review_terminal(&a, &new_review).await;
    assert_eq!(
        agent, new_review,
        "a failed review starts a fresh conversation id"
    );
    assert_ne!(
        agent, old_conversation,
        "the failed conversation is not resumed"
    );
    assert!(!argv.contains(&"--resume".to_owned()), "{argv:?}");
    assert!(!argv.contains(&old_conversation), "{argv:?}");
}

#[tokio::test]
async fn the_notes_after_the_review_keep_the_first_rounds() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt, with its tests.").await;
    assert!(r.contains("The review found"), "{r}");
    let verdicts = a
        .tool(
            &session,
            "record_verdicts",
            json!({ "report": "1. Confirmed: fixed.", "accepted": 1 }),
        )
        .await
        .unwrap();
    assert!(verdicts.starts_with("recorded"), "{verdicts}");
    let r = finish(&a, &session, "Review fixes.").await;
    assert!(r.starts_with("finished"), "{r}");
    let notes: String =
        sqlx::query_scalar("SELECT notes FROM goal_groups WHERE goal_id = ? AND n = 1")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(notes, "Adds a.txt, with its tests.");
    let to: String = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject_id = ? AND action = 'finishing' \
         AND json_extract(to_json, '$.phase') = 'touched' ORDER BY id DESC LIMIT 1",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    let to: Value = serde_json::from_str(&to).unwrap();
    assert_eq!(
        to["notes"], "Adds a.txt, with its tests.",
        "the event records the notes kept: {to}"
    );
}

#[tokio::test]
async fn notes_first_given_after_the_review_are_kept_and_recorded_as_kept() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.contains("The review found"), "{r}");
    a.tool(
        &session,
        "record_verdicts",
        json!({ "report": "1. Confirmed: fixed.", "accepted": 1 }),
    )
    .await
    .unwrap();
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.starts_with("finished"), "{r}");
    let pool = a.pool().await;
    let notes: String =
        sqlx::query_scalar("SELECT notes FROM goal_groups WHERE goal_id = ? AND n = 1")
            .bind(&goal)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(notes, "Adds a.txt.");
    let to: String = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject_id = ? AND action = 'finishing' \
         AND json_extract(to_json, '$.phase') = 'touched' ORDER BY id DESC LIMIT 1",
    )
    .bind(&goal)
    .fetch_one(&pool)
    .await
    .unwrap();
    let to: Value = serde_json::from_str(&to).unwrap();
    assert_eq!(to["notes"], notes.as_str(), "{to}");
}

/// Orchestrate (b8edd650): refused with no point of contact that answers everything; on, it starts the contact's
/// repository session (and reuses it when switched on again). Only that session gets the queue tools, it queues with no
/// budget (open PRs cap the runner, not the adds), switching off and on resets nothing, and off takes them away.
#[tokio::test]
async fn the_orchestrator_queues_without_a_budget_and_no_other_session_can() {
    let a = setup().await;
    repository(&a);
    let switch = |on: bool| json!({ "cwd": a.work.path(), "on": on });
    let why = a
        .refused("WorkService/SetOrchestration", switch(true))
        .await;
    assert!(why.contains("point of contact"), "{why}");
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let r = a.ok("WorkService/SetOrchestration", switch(true)).await;
    let orchestrator = r["sessionId"].as_str().unwrap().to_owned();
    session_until(&a.base, &orchestrator, |s| s["purpose"] == "repo").await;
    a.ok("WorkService/SetOrchestration", switch(false)).await;
    let r = a.ok("WorkService/SetOrchestration", switch(true)).await;
    assert_eq!(r["sessionId"], orchestrator.as_str(), "reused");

    let call = |who: String, name: &'static str, args: Value| {
        let (socket, token) = (a.socket(), a.token());
        async move { mcp(&socket, &token, &who, name, args).await }
    };
    let other = start_repo(&a, "pi", a.work.path()).await;
    let refused = call(other, "queue_list", json!({})).await;
    assert!(
        refused.contains("Only the orchestrating session"),
        "{refused}"
    );

    // The reader approved these proposals, so they are groomed and the point of contact queues them.
    let mut queued = vec![];
    for _ in 0..7 {
        queued.push(issue_of(&a, "bug").await);
    }
    for id in &queued {
        let got = call(
            orchestrator.clone(),
            "queue_add",
            json!({ "issue": id, "one_shot": true }),
        )
        .await;
        assert!(got.starts_with("queued"), "{got}");
        assert_eq!(
            last_actor(&a, id, "queued").await,
            ("session".to_owned(), orchestrator.clone())
        );
    }
    let list = call(orchestrator.clone(), "queue_list", json!({})).await;
    assert!(
        list.contains("0 of 3 PRs open") && list.matches("- queued · one-shot").count() == 7,
        "{list}"
    );
    a.ok("WorkService/SetOrchestration", switch(false)).await;
    a.ok("WorkService/SetOrchestration", switch(true)).await;
    assert_eq!(
        call(orchestrator.clone(), "queue_list", json!({})).await,
        list,
        "the switch resets nothing"
    );

    // Only the reader grooms: the contact's own issue and a proposal the contact approved in the reader's place are
    // not ready, and queue_add refuses them, saying why.
    let created = call(
        orchestrator.clone(),
        "issue_create",
        json!({ "type": "bug", "title": "The contact's own", "body": "B." }),
    )
    .await;
    assert!(created.starts_with("created"), "{created}");
    let own: String =
        sqlx::query_scalar("SELECT id FROM issues WHERE title = 'The contact''s own'")
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    let asker = start(&a, a.work.path(), "issue").await;
    let asked = a.tool(
        &asker,
        "propose_issue",
        json!({ "title": "Approved by the contact", "body": "B." }),
    );
    let p = proposals_until(&a.base, |p| {
        p.iter().any(|p| p["sessionId"] == asker.as_str())
    })
    .await;
    let theirs = p.iter().find(|p| p["sessionId"] == asker.as_str()).unwrap()["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let got = call(
        orchestrator.clone(),
        "decide",
        json!({ "session": asker, "card": card_of(&a, &asker).await, "decision": "approve" }),
    )
    .await;
    assert!(got.starts_with("decided"), "{got}");
    assert!(asked.await.unwrap().starts_with("approved"));
    a.ok("IssueService/SaveIssue", json!({ "id": theirs }))
        .await;
    for id in [&own, &theirs] {
        let refused = call(orchestrator.clone(), "queue_add", json!({ "issue": id })).await;
        assert!(
            refused.contains("isn't marked ready for work, and only the reader grooms an issue"),
            "{refused}"
        );
        let got = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
        assert_ne!(got["issue"]["ready"], json!(true), "{got}");
    }
    // Once the reader marks it, the contact queues it; its move and removal read as the contact's too.
    ready(&a, &own).await;
    let got = call(
        orchestrator.clone(),
        "queue_add",
        json!({ "issue": own, "one_shot": true }),
    )
    .await;
    assert!(got.starts_with("queued"), "{got}");
    let got = call(
        orchestrator.clone(),
        "queue_move",
        json!({ "issue": own, "to": 0 }),
    )
    .await;
    assert!(got.starts_with("moved"), "{got}");
    let got = call(
        orchestrator.clone(),
        "queue_remove",
        json!({ "issue": own }),
    )
    .await;
    assert!(got.starts_with("removed"), "{got}");
    for action in ["queued", "requeued", "unqueued"] {
        assert_eq!(
            last_actor(&a, &own, action).await,
            ("session".to_owned(), orchestrator.clone()),
            "{action}"
        );
    }
    // The reader's own Add reads as the reader's.
    ready(&a, &theirs).await;
    a.ok(
        "IssueService/SetIssueType",
        json!({ "id": theirs, "type": "bug" }),
    )
    .await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": theirs, "oneShot": true }),
    )
    .await;
    assert_eq!(
        last_actor(&a, &theirs, "queued").await,
        ("reader".to_owned(), String::new())
    );

    let got = call(
        orchestrator.clone(),
        "queue_remove",
        json!({ "issue": queued[0] }),
    )
    .await;
    assert!(got.starts_with("removed"), "{got}");

    a.ok("WorkService/SetOrchestration", switch(false)).await;
    let off = call(orchestrator, "queue_list", json!({})).await;
    assert!(off.contains("Only the orchestrating session"), "{off}");
}

/// With Orchestrate on, the point of contact decides each automated ticket of its repository: block, defer or fix,
/// recorded on the issue under its session. Fix asks the reader in the inbox to groom it and queues nothing. Only the
/// orchestrating session decides, only Anvil's own tickets, only its repository's, and only a known decision.
#[tokio::test]
async fn the_point_of_contact_decides_an_automated_ticket() {
    let a = setup().await;
    repository(&a);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let r = a
        .ok(
            "WorkService/SetOrchestration",
            json!({ "cwd": a.work.path(), "on": true }),
        )
        .await;
    let contact = r["sessionId"].as_str().unwrap().to_owned();
    let call = |who: String, args: Value| {
        let (socket, token) = (a.socket(), a.token());
        async move { mcp(&socket, &token, &who, "ticket_decide", args).await }
    };
    let made = |cwd: String, title: &'static str, automated: bool| {
        let a = &a;
        async move {
            let id = a
                .ok(
                    "IssueService/CreateIssue",
                    json!({ "cwd": cwd, "type": "bug", "title": title, "body": "x" }),
                )
                .await["issue"]["id"]
                .as_str()
                .unwrap()
                .to_owned();
            if automated {
                sqlx::query(
                    "UPDATE issues SET automated = 1, ready = 0, groomed = '' WHERE id = ?",
                )
                .bind(&id)
                .execute(&a.pool().await)
                .await
                .unwrap();
            }
            id
        }
    };
    let here = a.work.path().to_string_lossy().into_owned();
    let elsewhere = tempfile::tempdir().unwrap();
    let ticket = made(here.clone(), "Fix main's CI at abc1234", true).await;
    let readers = made(here, "The reader's own", false).await;
    let theirs = made(
        elsewhere.path().to_string_lossy().into_owned(),
        "Fix main's CI elsewhere",
        true,
    )
    .await;
    let decision = |id: String| {
        let a = &a;
        async move {
            a.ok("IssueService/GetIssue", json!({ "id": id })).await["issue"]["ticketDecision"]
                .clone()
        }
    };

    let other = start_repo(&a, "pi", a.work.path()).await;
    let r = call(other, json!({ "issue": ticket, "decision": "defer" })).await;
    assert!(r.contains("Only the orchestrating session"), "{r}");
    for (id, why) in [(&readers, "automated"), (&theirs, "this repository")] {
        let r = call(contact.clone(), json!({ "issue": id, "decision": "defer" })).await;
        assert!(r.contains(why), "{r}");
    }
    let r = call(
        contact.clone(),
        json!({ "issue": ticket, "decision": "later" }),
    )
    .await;
    assert!(r.contains("block, defer or fix"), "{r}");
    assert_eq!(decision(ticket.clone()).await, Value::Null);

    // A scheduled run's ticket is decided here too: neither answer says it holds the queue.
    for (choice, says) in [("block", "blocked"), ("defer", "deferred")] {
        let r = call(
            contact.clone(),
            json!({ "issue": ticket, "decision": choice }),
        )
        .await;
        assert!(
            r.starts_with(says) && r.contains("a scheduled run's"),
            "{r}"
        );
    }
    assert_eq!(
        decision(ticket.clone()).await,
        json!("TICKET_DECISION_DEFER")
    );
    assert_eq!(
        last_actor(&a, &ticket, "triage").await,
        ("session".to_owned(), contact.clone())
    );

    let r = call(
        contact.clone(),
        json!({ "issue": ticket, "decision": "fix" }),
    )
    .await;
    assert!(r.contains("asked the reader"), "{r}");
    assert_eq!(decision(ticket.clone()).await, json!("TICKET_DECISION_FIX"));
    let mut inbox = stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    let got = inbox.recv().await.unwrap_or_default();
    let asked: Vec<&Value> = got["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["messages"].to_string().contains(&ticket))
        .collect();
    assert_eq!(asked.len(), 1, "{got}");
    assert!(
        asked[0]["messages"].to_string().contains("mark it ready"),
        "{got}"
    );
    let got = a.ok("IssueService/GetIssue", json!({ "id": ticket })).await;
    assert_ne!(got["issue"]["ready"], json!(true), "{got}");
    let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM work_queue WHERE issue_id = ?")
        .bind(&ticket)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(queued, 0);

    let r = call(
        contact.clone(),
        json!({ "issue": ticket, "decision": "block" }),
    )
    .await;
    assert!(r.starts_with("blocked"), "{r}");
    assert_eq!(
        decision(ticket.clone()).await,
        json!("TICKET_DECISION_BLOCK")
    );
}

/// A repository session of `kind` started from `cwd`.
pub(crate) async fn start_repo(a: &Anvil, kind: &str, cwd: &Path) -> String {
    let r = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": kind, "cwd": cwd, "purpose": "repo" }),
        )
        .await;
    r["session"]["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn one_session_per_cli_in_a_repository() {
    let a = setup().await;
    repository(&a);
    let claude = start_repo(&a, "claude", a.work.path()).await;
    let pi = start_repo(&a, "pi", a.work.path()).await;
    assert_ne!(claude, pi, "each CLI has its own");
    // Started again from a worktree of the repository, each CLI gets its own back.
    let linked = a.dir.path().join("linked");
    git(
        a.work.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ],
    );
    assert_eq!(start_repo(&a, "claude", &linked).await, claude);
    assert_eq!(start_repo(&a, "pi", &linked).await, pi);
    session_until(&a.base, &claude, |s| s["running"] == true).await;
    session_until(&a.base, &pi, |s| s["running"] == true).await;

    // The Claude session ends and a new one starts: the old one can't come back beside it, pi or not.
    a.ok("TerminalService/CancelSession", json!({ "id": claude }))
        .await;
    session_until(&a.base, &claude, |s| s["running"] != true).await;
    let second = start_repo(&a, "claude", a.work.path()).await;
    assert_ne!(second, claude);
    let why = a
        .refused("TerminalService/ResumeSession", json!({ "id": claude }))
        .await;
    assert!(why.contains("already has its Claude Code session"), "{why}");
    // With only pi live, it comes back.
    a.ok("TerminalService/CancelSession", json!({ "id": second }))
        .await;
    session_until(&a.base, &second, |s| s["running"] != true).await;
    a.ok("TerminalService/ResumeSession", json!({ "id": claude }))
        .await;
    session_until(&a.base, &claude, |s| s["running"] == true).await;
    session_until(&a.base, &pi, |s| s["running"] == true).await;
}

/// What a relay sent `propose_issue` with `meta` prints in `wait`, while the call waits for the reader.
async fn while_waiting(a: &Anvil, meta: Value, wait: Duration) -> Vec<Value> {
    let session = start(a, a.work.path(), "issue").await;
    let body = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": { "name": "propose_issue", "arguments": { "title": "T", "body": "B" }, "_meta": meta } });
    let (_child, _stdin, mut lines) =
        support::mcp_relay_open(&a.socket(), &a.token(), &session, &body).await;
    let mut seen = vec![];
    let read = async {
        while let Ok(Some(line)) = lines.next_line().await {
            seen.push(serde_json::from_str::<Value>(&line).unwrap());
        }
    };
    tokio::time::timeout(wait, read).await.ok();
    assert!(
        seen.iter().all(|m| m["id"] != 7),
        "the call waits for the reader: {seen:?}"
    );
    seen
}

#[tokio::test]
async fn a_tool_call_that_waits_says_it_is_still_working_when_the_client_asks() {
    let a = setup().await;
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                       "io.modelcontextprotocol/clientCapabilities": {} });
    // No progress token: only the reply, in time.
    let seen = while_waiting(&a, meta.clone(), Duration::from_secs(3)).await;
    assert!(seen.is_empty(), "{seen:?}");
    // A progress token: a notification at once (and then every 30 s), so a client counting silence keeps waiting.
    let mut asked = meta;
    asked["progressToken"] = json!("p-1");
    let seen = while_waiting(&a, asked, Duration::from_secs(3)).await;
    let progress: Vec<&Value> = seen
        .iter()
        .filter(|m| m["method"] == "notifications/progress")
        .collect();
    assert_eq!(progress.len(), 1, "{seen:?}");
    assert_eq!(progress[0]["params"]["progressToken"], "p-1");
    assert_eq!(progress[0]["params"]["progress"], 1.0);
    assert_eq!(
        progress[0]["params"]["message"],
        "propose_issue is still working"
    );
}

#[tokio::test]
async fn a_pr_closed_without_a_merge_removes_its_worktree_and_keeps_its_branch() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    assert!(wt.is_dir());
    // Group 2 went on in the goal's worktree: it stays while a group of the goal is still to do.
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 2 }))
        .await;
    assert!(wt.is_dir(), "kept between groups");

    shared.lock().unwrap().prs[0]["state"] = json!("closed");
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed", "not done: {got}");
    assert!(!wt.exists(), "its worktree goes");
    let rested = |s: &Value| s["state"] == "awaiting" && s["running"] != true;
    session_until(&a.base, &session, rested).await;
    // The group's PR dropped is recorded once: from its number, to none.
    let dropped: Vec<(String, String)> = sqlx::query_as(
        "SELECT from_json, to_json FROM events WHERE subject_id = ? AND action = 'pr_closed' AND from_json LIKE '%\"pr\"%' \
         AND to_json LIKE '%\"group\":1%'",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(!dropped[0].1.contains("\"pr\""), "{dropped:?}");
    // Only an opening is a `pr` change: the Overview reads every one as "opened".
    let as_opened: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject_id = ? AND action = 'pr' AND json_extract(to_json, '$.pr') IS NULL",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(as_opened, 0, "a closed PR is not recorded as an opening");
    let branch = format!("{slug}-1");
    assert_eq!(
        git(a.work.path(), &["branch", "--list", &branch]).trim_start_matches(['*', '+', ' ']),
        branch,
        "its branch stays"
    );
}

#[tokio::test]
async fn uncommitted_work_in_a_removed_worktree_is_saved_as_a_patch_and_noted_on_the_issue() {
    let a = setup().await;
    let (goal, _slug, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("wip.txt"), "not committed\n").unwrap();

    // Group 2 went on in the goal's worktree; with both done, the goal is done and the worktree goes.
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 2 }))
        .await;
    assert!(wt.exists(), "kept while group 1 isn't done");
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    assert!(!wt.exists(), "the worktree goes");
    let got = get_goal(&a, &goal).await;
    let patch = group(&got, 1)["patchPath"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(!patch.is_empty(), "the patch is recorded: {got}");
    let text = std::fs::read_to_string(&patch).unwrap();
    assert!(
        text.contains("wip.txt") && text.contains("+not committed"),
        "{text}"
    );

    let issue = got["goal"]["issueId"].as_str().unwrap().to_owned();
    let events = a.ok("IssueService/GetIssue", json!({ "id": issue })).await["events"].clone();
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "comment" && e.to_string().contains(&patch)),
        "the goal's issue says where: {events}"
    );
}

#[tokio::test]
async fn ending_a_goal_removes_its_closed_groups_worktree() {
    let a = setup().await;
    let (goal, _slug, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    assert!(wt.is_dir());
    // Group 2 went on in the goal's worktree: a goal ends between groups, so it is cancelled first.
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert!(
        wt.is_dir(),
        "a cancelled group 2 leaves the goal's worktree"
    );

    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "scope changed" }),
    )
    .await;
    assert!(
        !wt.exists(),
        "nothing removes a carried group's worktree later"
    );
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "carried");
}

#[tokio::test]
async fn ending_a_goal_prunes_the_removed_worktrees_container_volumes() {
    let a = setup().await;
    let (goal, _slug, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let script = a.work.path().join("scripts/in-container.sh");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(
        &script,
        "#!/bin/sh\n[ \"$1\" = --prune ] && echo \"$@\" > pruned\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "scope changed" }),
    )
    .await;
    assert!(!wt.exists());
    let pruned = a.work.path().join("pruned");
    for _ in 0..100 {
        if std::fs::read_to_string(&pruned).is_ok_and(|s| s.trim() == "--prune") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("removing the worktree never ran the wrapper's --prune");
}

#[tokio::test]
async fn while_a_steps_verify_runs_the_page_says_so_and_the_reader_cannot_tick_it() {
    let a = setup().await;
    let plan = "# Plan: one wait\n\n## Group 1: Wait\n\nFacts: 1\nLeaves main working: unused. Nothing reads it yet.\n\n\
                - [ ] Wait for go — verify: `while [ ! -f go ]; do sleep 0.1; done`\n\n\
                ## Group 2: After\n\nFacts: 2\nLeaves main working: complete. It is the last part.\n\n\
                - [ ] Look — verify: evidence\n";
    let (goal, _slug) = ready_with(&a, plan).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let checking = {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        tokio::spawn(async move {
            mcp(
                &socket,
                &token,
                &session,
                "complete_step",
                json!({ "id": "1.1" }),
            )
            .await
        })
    };

    // The goal page and the panel beside the terminal both say which step is being checked.
    let s = session_until(&a.base, &session, |s| s["verifying"] == "1.1").await;
    assert_eq!(s["verifying"], "1.1");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["verifying"], "1.1");
    let r = a
        .refused(
            "GoalService/TickStep",
            json!({ "goalId": goal, "stepId": "1.1", "reason": "Is it stuck?" }),
        )
        .await;
    assert!(r.contains("running step 1.1's verify now"), "{r}");

    std::fs::write(wt.join("go"), "").unwrap();
    let r = checking.await.unwrap();
    assert!(r.starts_with("passed"), "{r}");
    let got = get_goal(&a, &goal).await;
    assert!(group(&got, 1)["verifying"].is_null(), "{got}");
    assert!(
        group(&got, 1)["steps"][0]["tickedReason"].is_null(),
        "{got}"
    );
    session_until(&a.base, &session, |s| s["verifying"].is_null()).await;
}

/// The PR's latest title and body as Anvil wrote them: Close's edit, or the opening POST.
pub(crate) fn pr_written(shared: &support::Shared) -> Value {
    shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .rev()
        .find(|(c, _)| c.ends_with("/pulls") || (c.starts_with("PATCH ") && c.contains("/pulls/")))
        .map(|(_, b)| b.clone())
        .unwrap()
}

/// The last group report Anvil posted on the goal's PR, as a comment.
pub(crate) fn report_written(shared: &support::Shared) -> String {
    shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .rev()
        .find(|(c, _)| c.starts_with("POST ") && c.ends_with("/comments"))
        .and_then(|(_, b)| b["body"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Where group `n` works, as Anvil recorded it.
pub(crate) async fn group_worktree(a: &Anvil, goal: &str, n: i64) -> std::path::PathBuf {
    let w: String =
        sqlx::query_scalar("SELECT worktree FROM goal_groups WHERE goal_id = ? AND n = ?")
            .bind(goal)
            .bind(n)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    w.into()
}

/// The goal is the session: its plan's approval opened its one PR as `WIP:`, and a passing finish_group goes on to
/// group 2 in the same session, worktree, branch and PR; the last close keeps `WIP:` (its work session takes it off).
#[tokio::test]
async fn one_worktree_session_and_wip_pr_run_every_group() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let posts = |shared: &support::Shared| {
        shared
            .lock()
            .unwrap()
            .writes
            .iter()
            .filter(|(c, _)| c.ends_with("/pulls"))
            .count()
    };
    let session = start_group(&a, &goal, 1).await;
    assert_eq!(posts(&shared), 1, "the goal's PR, open since its approval");
    let opened = pr_written(&shared);
    assert_eq!(
        (opened["title"].as_str(), opened["head"].as_str()),
        (
            Some("WIP: Speed up reviews"),
            Some(format!("{slug}-1").as_str())
        )
    );
    let url = "http://forge.test/rh/anvil/pulls/1";
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["prUrl"], url);

    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    approve_planned(&a, &goal, 2).await;
    let got = get_goal(&a, &goal).await;
    let two = group(&got, 2);
    assert_eq!(
        (
            two["state"].as_str(),
            two["sessionId"].as_str(),
            two["prUrl"].as_str()
        ),
        (Some("running"), Some(session.as_str()), Some(url)),
        "{got}"
    );
    assert_eq!(two["branch"], format!("{slug}-1"));
    let wt = worktree(&a, &goal, 1);
    assert_eq!(group_worktree(&a, &goal, 2).await, wt);
    assert_eq!(pr_written(&shared)["title"], "WIP: Speed up reviews");

    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(
        r.contains("group 2 is closed") && r.contains("last group"),
        "{r}"
    );
    assert_eq!(
        pr_written(&shared)["title"],
        "WIP: Speed up reviews",
        "the last group's close keeps WIP"
    );
    assert_eq!(posts(&shared), 1, "one PR for the goal");
    // The goal's work session stays with its worktree, which the PR's merge removes.
    still_working(&a, &session).await;
}

/// A goal's PR reads like any PR while it is WIP: its description is the goal plan it opened with,
/// the same at open and after every close, no group posts a comment on it, and the last close keeps `WIP:`.
#[tokio::test]
async fn a_goals_pr_keeps_its_description_and_gets_no_comment() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let body = |shared: &support::Shared| {
        shared.lock().unwrap().prs[0]["body"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let session = start_group(&a, &goal, 1).await;
    let opened = body(&shared);
    assert!(opened.starts_with("**Speed up reviews**\n"), "{opened}");
    for no in ["## Groups", "## Facts", "ANVI-", "ANV-"] {
        assert!(!opened.contains(no), "{no} in {opened}");
    }
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    assert_eq!(body(&shared), opened, "after group 1's close");
    approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(r.contains("group 2 is closed"), "{r}");
    assert_eq!(body(&shared), opened, "after the last close");
    let f = shared.lock().unwrap();
    assert_eq!(f.prs[0]["title"], "WIP: Speed up reviews");
    let comments: Vec<_> = f
        .writes
        .iter()
        .filter(|(c, _)| c.starts_with("POST ") && c.ends_with("/comments"))
        .collect();
    assert!(comments.is_empty(), "{comments:?}");
}

/// A PR opened before the placeholder, with the whole goal as its description, gets the placeholder once; after that
/// the description is its own and no close writes it again (the work session's text must stay).
#[tokio::test]
async fn an_old_goal_body_is_replaced_by_the_placeholder_once() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let placeholder = {
        let mut f = shared.lock().unwrap();
        let placeholder = f.prs[0]["body"].as_str().unwrap().to_owned();
        f.prs[0]["body"] = json!(
            "The goal **Speed up reviews** (`speed`), in 2 group(s). Each group's report is a comment below.\n\n## Groups\n"
        );
        placeholder
    };
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let bodies: Vec<Value> = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, b)| c.starts_with("PATCH ") && c.contains("/pulls/") && !b["body"].is_null())
        .map(|(_, b)| b["body"].clone())
        .collect();
    assert_eq!(
        bodies,
        [json!(placeholder)],
        "replaced once, by finish_group's push; Close writes none"
    );
}

/// The goal's final gate, called by its work session until it passes: a fact whose test no approved step runs is a
/// finding, answered with a verdict.
pub(crate) async fn pass_gate(a: &Anvil, session: &str) {
    let tool = |name: &'static str, args: Value| mcp_call(a, session, name, args);
    let mut r = tool("final_gate", json!({})).await;
    if !r.starts_with("passed") {
        let verdicts =
            json!({ "report": "1. Intended: checked in the group's review.", "accepted": 0 });
        let v = tool("record_verdicts", verdicts).await;
        assert!(v.starts_with("recorded"), "{v} after {r}");
        r = tool("final_gate", json!({})).await;
    }
    assert!(r.starts_with("passed"), "{r}");
}

async fn mcp_call(a: &Anvil, session: &str, name: &str, args: Value) -> String {
    mcp(&a.socket(), &a.token(), session, name, args).await
}

/// The commit subject the work session writes.
pub(crate) const TITLE: &str = "Cache diffs by head to speed up reviews";

/// The work session's write_pr_description, as its CLI would call it.
pub(crate) async fn write_description(a: &Anvil, id: &str) -> String {
    let r = mcp(
        &a.socket(),
        &a.token(),
        id,
        "write_pr_description",
        json!({ "title": TITLE, "body": "## What changed\n\nReviews are faster." }),
    )
    .await;
    assert!(r.starts_with("written"), "{r}");
    r
}

/// A two-group goal on the Forgejo mock, both groups closed by finish_group: its id, the mock, the worktree and the
/// group session.
async fn last_close_on_forgejo(a: &Anvil) -> (String, support::Shared, std::path::PathBuf, String) {
    let (goal, _, shared) = ready_groups_on_forgejo(a).await;
    let session = start_group(a, &goal, 1).await;
    group_one_done(a, &goal, &session, "a\n").await;
    finished(a, &session).await;
    approve_planned(a, &goal, 2).await;
    let wt = worktree(a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(a, &session, "Adds b.txt.").await;
    assert!(r.contains("group 2 is closed"), "{r}");
    (goal, shared, wt, session)
}

/// The PR edits Anvil sent to the mock.
fn pr_edits(shared: &support::Shared) -> Vec<Value> {
    shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| c.starts_with("PATCH ") && c.contains("/pulls/"))
        .map(|(_, b)| b.clone())
        .collect()
}

/// write_pr_description writes the body, the forge issue's `Closes` line and the title without `WIP:` in one edit,
/// records it in the ledger, then tells the reader the PR is ready to merge. Only once, and only at the commit the
/// final gate passed at.
#[tokio::test]
async fn write_pr_description_un_wips_with_one_edit_once_the_gate_passed() {
    let a = setup().await;
    let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
    // Filed on the forge: the description closes it.
    sqlx::query(
        "UPDATE issues SET forgejo_url = 'http://forge.test/rh/anvil/issues/7' \
         WHERE id = (SELECT issue_id FROM goals WHERE id = ?)",
    )
    .bind(&goal)
    .execute(&a.pool().await)
    .await
    .unwrap();
    let before = pr_edits(&shared).len();
    let args = json!({ "title": TITLE, "body": "Mine." });
    let write = || mcp_call(&a, &session, "write_pr_description", args.clone());
    let early = write().await;
    assert!(early.contains("call final_gate first"), "{early}");
    pass_gate(&a, &session).await;
    std::fs::write(wt.join("late.txt"), "late\n").unwrap();
    git(&wt, &["add", "late.txt"]);
    git(&wt, &["commit", "-q", "-m", "Late"]);
    let moved = write().await;
    assert!(moved.contains("call final_gate first"), "{moved}");
    pass_gate(&a, &session).await;
    assert_eq!(pr_edits(&shared).len(), before, "nothing written yet");
    assert!(
        crate::work_queue::threads(&a, "Ready to merge: Speed up reviews")
            .await
            .is_empty()
    );
    write_description(&a, &session).await;
    let edits = pr_edits(&shared);
    assert_eq!(edits.len(), before + 1, "{edits:?}");
    let edit = edits.last().unwrap();
    assert_eq!(edit["title"], TITLE, "{edit}");
    let body = edit["body"].as_str().unwrap();
    assert_eq!(
        body,
        "## What changed\n\nReviews are faster.\n\nCloses #7\n"
    );
    assert!(!body.contains("ANV-"), "{body}");
    let described: Vec<String> = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'pr_described'",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(described.len(), 1, "{described:?}");
    let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert_eq!(ready.len(), 1, "{ready:?}");

    // The review of the whole diff had no model to run on: the reader is told so.
    assert!(ready[0].to_string().contains("did not run"), "{}", ready[0]);
    let again = write().await;
    assert!(again.contains("written already"), "{again}");
    assert_eq!(pr_edits(&shared).len(), before + 1, "no second edit");
}

/// ANVIL-365 fact 16: the work session outlives its last group and its PR's description. Idle for a minute with nothing
/// owed it rests, its CLI stopped; red CI, a review's findings, a comment and a conflict each wake the same conversation
/// with one line, and passing CI, a clean review, its own comment and one already seen don't. A fix it commits owes the
/// final gate again. Its issue's close ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_work_session_lives_until_its_issue_closes() {
    use std::sync::atomic::Ordering;
    let real = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    let (a, at) = setup_at(real()).await;
    printing_cli(&a).await;
    let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
    let later = || at.store(real() + 70_000, Ordering::SeqCst);
    let now = || at.store(real(), Ordering::SeqCst);
    let state = async || {
        a.terminals
            .purpose_state(&session)
            .await
            .unwrap()
            .unwrap()
            .1
    };
    let settled = || tokio::time::sleep(Duration::from_millis(4500));

    later();
    settled().await;
    assert_eq!(state().await, "running", "it owes the final gate");
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    now();
    let url = group(&get_goal(&a, &goal).await, 2)["prUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    let set = |changes: Value| {
        let mut f = shared.lock().unwrap();
        let pr = f.prs.iter_mut().find(|p| p["number"] == 1).unwrap();
        for (k, v) in changes.as_object().unwrap() {
            pr[k] = v.clone();
        }
        pr["head"]["sha"].as_str().unwrap().to_owned()
    };
    let reviewed = async |ms: i64, important: u32| {
        sqlx::query(
            "INSERT INTO ai_reviews (pr, run_id, head_sha, model, prompt, written_ms, summary) \
             VALUES (?, 'run', 'h', 'm', 'p', ?, ?) \
             ON CONFLICT(pr) DO UPDATE SET written_ms = excluded.written_ms, summary = excluded.summary",
        )
        .bind(&url)
        .bind(ms)
        .bind(json!({ "important": important, "nit": 0, "pre_existing": 0 }).to_string())
        .execute(&a.pool().await)
        .await
        .unwrap();
    };
    let commented = mcp_call(&a, &session, "pr_comment", json!({ "body": "Mine." })).await;
    assert!(commented.starts_with("commented"), "{commented}");
    let rests = async || {
        later();
        session_until(&a.base, &session, |s| {
            s["state"] == "awaiting" && s["running"] != true
        })
        .await;
        now();
    };
    let wakes = async |line: &str| {
        a.notify.check().await.unwrap();
        shows(&a, &session, line).await;
        shows(&a, &session, &format!("--resume|{session}|")).await;
        assert_eq!(state().await, "running", "{line}");
    };

    // Nothing to act on: its CI passed (the mock's statuses are green), a clean review, its own comment.
    rests().await;
    reviewed(1, 0).await;
    let head = set(json!({ "comments": 1, "draft": false }));
    a.notify.check().await.unwrap();
    settled().await;
    assert_eq!(state().await, "awaiting");

    {
        let mut f = shared.lock().unwrap();
        f.green = false;
        f.runs.insert(
            head.clone(),
            vec![json!({ "id": 9, "index_in_repo": 9, "workflow_id": "pr.yml", "event": "pull_request",
                         "title": "Change 1", "commit_sha": head })],
        );
        f.jobs.insert(
            9,
            vec![json!({ "id": 90, "run_id": 9, "name": "Rust", "status": "failure", "attempt": 1, "steps": [] })],
        );
    }
    wakes("[Anvil] #1: CI ran again and failed (ci_status 1).").await;
    // The fix moves the branch past the gate: it is owed again before the session rests.
    std::fs::write(wt.join("fix.txt"), "fix\n").unwrap();
    git(&wt, &["add", "fix.txt"]);
    git(&wt, &["commit", "-q", "-m", "Fix CI"]);
    later();
    settled().await;
    assert_eq!(state().await, "running", "the final gate is owed again");
    pass_gate(&a, &session).await;

    rests().await;
    reviewed(2, 1).await;
    wakes("[Anvil] #1: the AI review finished (review_findings 1).").await;

    rests().await;
    shared.lock().unwrap().timeline.insert(
        support::key("rh/anvil", 1),
        vec![
            json!({ "id": 5, "type": "comment", "created_at": "2026-12-08T00:00:00Z",
                     "user": { "login": "me" }, "body": "Rename it." }),
        ],
    );
    set(json!({ "comments": 2 }));
    wakes("[Anvil] #1 has a new comment (pr_comments 1).").await;
    let read = mcp_call(&a, &session, "pr_comments", json!({})).await;
    assert!(read.contains("Rename it."), "{read}");

    // The same comments again, and a first look at a PR its forge may still be checking.
    rests().await;
    set(json!({ "mergeable": false }));
    a.notify.check().await.unwrap();
    settled().await;
    assert_eq!(state().await, "awaiting");
    wakes("[Anvil] #1 conflicts with main: merge it into the branch and resolve.").await;
    rests().await;
    a.notify.check().await.unwrap();
    settled().await;
    assert_eq!(state().await, "awaiting", "one conflict wakes it once");

    let issue = get_goal(&a, &goal).await["goal"]["issueId"].clone();
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": issue, "state": "closed", "evidenceKind": "note", "evidence": "Not needed." }),
    )
    .await;
    session_until(&a.base, &session, |s| s["state"] == "cancelled").await;
}

/// A goal at its final gate, passed at a commit with a CI workflow, on the Forgejo mock: the mock, the worktree and
/// the work session.
pub(crate) async fn gated_with_a_workflow(
    a: &Anvil,
) -> (support::Shared, std::path::PathBuf, String) {
    let (_, shared, wt, session) = last_close_on_forgejo(a).await;
    std::fs::create_dir_all(wt.join(".forgejo/workflows")).unwrap();
    std::fs::write(wt.join(".forgejo/workflows/ci.yml"), "on: pull_request\n").unwrap();
    git(&wt, &["add", ".forgejo"]);
    git(&wt, &["commit", "-q", "-m", "Add CI"]);
    pass_gate(a, &session).await;
    shared.lock().unwrap().green = false;
    (shared, wt, session)
}

/// PR #1 at the worktree's head, out of WIP, with one run there whose job is `status`; no run for "".
pub(crate) fn ci_at(shared: &support::Shared, sha: &str, status: &str) {
    let mut f = shared.lock().unwrap();
    let pr = f.prs.iter_mut().find(|p| p["number"] == 1).unwrap();
    pr["head"]["sha"] = json!(sha);
    pr["draft"] = json!(false);
    if status.is_empty() {
        return;
    }
    f.runs.insert(
        sha.to_owned(),
        vec![
            json!({ "id": 9, "index_in_repo": 9, "workflow_id": "ci.yml", "event": "pull_request",
                     "title": "Change 1", "commit_sha": sha }),
        ],
    );
    f.jobs.insert(
        9,
        vec![json!({ "id": 90, "run_id": 9, "name": "Rust", "status": status, "attempt": 1, "steps": [] })],
    );
}

/// "Ready to merge" is posted once, when CI passed at the commit the final gate passed at: not while CI is pending or
/// skipped, not when it is red, and not for the old head once a fix is committed.
#[tokio::test]
async fn ready_to_merge_waits_for_ci() {
    let a = setup().await;
    let (shared, wt, session) = gated_with_a_workflow(&a).await;
    let ready = || crate::work_queue::threads(&a, "Ready to merge: Speed up reviews");
    let head = git(&wt, &["rev-parse", "HEAD"]);
    ci_at(&shared, &head, "running");
    write_description(&a, &session).await;
    // Twice each: a second look at a head is what tells "no CI" apart.
    for status in ["running", "skipped", "failure"] {
        ci_at(&shared, &head, status);
        a.notify.check().await.unwrap();
        a.notify.check().await.unwrap();
        let posted = ready().await;
        assert!(posted.is_empty(), "{status}: {posted:?}");
    }

    std::fs::write(wt.join("fix.txt"), "fix\n").unwrap();
    git(&wt, &["add", "fix.txt"]);
    git(&wt, &["commit", "-q", "-m", "Fix CI"]);
    pass_gate(&a, &session).await;
    ci_at(&shared, &head, "success");
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert!(posted.is_empty(), "the old head: {posted:?}");

    ci_at(&shared, &git(&wt, &["rev-parse", "HEAD"]), "success");
    a.notify.check().await.unwrap();
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(
        posted[0]
            .to_string()
            .contains("http://forge.test/rh/anvil/pulls/1 is ready to merge: its CI passed"),
        "{}",
        posted[0]
    );
}

/// Once its last group is closed a goal says what it waits for, in the list, on its page and in goal_status: never
/// "ready". A fix pushed after "Ready to merge" was posted waits on its own CI again, and posts no second thread.
#[tokio::test]
async fn a_built_goal_says_what_it_waits_for() {
    let a = setup().await;
    let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
    shared.lock().unwrap().green = false;
    let says = async |state: &str, words: &str| {
        let list = a.ok("GoalService/ListGoals", json!({})).await;
        let listed = list["goals"].as_array().unwrap();
        let listed = listed.iter().find(|g| g["id"] == goal.as_str()).unwrap();
        assert_eq!(listed["state"], state, "{listed}");
        let got = get_goal(&a, &goal).await;
        assert_eq!(got["goal"]["state"], state, "{}", got["goal"]);
        let status = mcp_call(&a, &session, "goal_status", json!({ "goal": goal })).await;
        let line = status.lines().next().unwrap();
        assert!(line.contains(&format!("): {words}: ")), "{status}");
    };
    let look = async |status: &str| {
        ci_at(&shared, &git(&wt, &["rev-parse", "HEAD"]), status);
        a.notify.check().await.unwrap();
        a.notify.check().await.unwrap();
    };
    let commit = |path: &str, text: &str| {
        std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
        std::fs::write(wt.join(path), text).unwrap();
        git(&wt, &["add", path]);
        git(&wt, &["commit", "-q", "-m", "Change a file"]);
    };
    commit(".forgejo/workflows/ci.yml", "on: pull_request\n");
    says("final_checks", "final checks").await;
    pass_gate(&a, &session).await;
    says("final_checks", "final checks").await;

    write_description(&a, &session).await;
    for status in ["running", "failure"] {
        look(status).await;
        says("waiting_on_ci", "waiting on CI").await;
    }
    look("success").await;
    says("waiting_to_merge", "waiting to merge").await;

    commit("fix.txt", "fix\n");
    pass_gate(&a, &session).await;
    look("running").await;
    says("waiting_on_ci", "waiting on CI").await;
    look("success").await;
    says("waiting_to_merge", "waiting to merge").await;
    let posted = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert_eq!(posted.len(), 1, "{posted:?}");

    // A gate stored wrongly fails no list: the state reads only what it needs.
    sqlx::query("UPDATE goal_stages SET json = json_remove(json, '$.facts') WHERE stage = 'final'")
        .execute(&a.pool().await)
        .await
        .unwrap();
    says("waiting_to_merge", "waiting to merge").await;

    merge_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["state"], "done", "{}", got["goal"]);
}

/// The goal's merge closes the "Ready to merge" thread Anvil started: nothing is left for the reader to do there.
#[tokio::test]
async fn a_merge_closes_the_goals_notice() {
    let a = setup().await;
    let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    let ready = || crate::work_queue::threads(&a, "Ready to merge: Speed up reviews");
    let posted = ready().await;
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(posted[0]["closed"].is_null(), "{}", posted[0]);

    merge_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    let posted = ready().await;
    assert_eq!(posted[0]["closed"], true, "{}", posted[0]);
}

/// The thread about a session that stopped while it owed work closes with its goal too.
#[tokio::test]
async fn a_done_goal_closes_a_stopped_sessions_notice() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    // Two nudges, then the thread.
    for _ in 0..3 {
        stop_now(&a, &session, false).await;
    }
    let stopped =
        || crate::work_queue::threads(&a, "A session stopped while it owed complete_step 1.1");
    let posted = stopped().await;
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(posted[0]["closed"].is_null(), "{}", posted[0]);

    for n in [1, 2] {
        a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": n }))
            .await;
    }
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    let posted = stopped().await;
    assert_eq!(posted[0]["closed"], true, "{}", posted[0]);
}

/// Workflow files, but none that runs on the pull request: ready at the second look that lists no check.
#[tokio::test]
async fn ready_to_merge_with_no_run_on_the_pr() {
    let a = setup().await;
    let (shared, wt, session) = gated_with_a_workflow(&a).await;
    let ready = || crate::work_queue::threads(&a, "Ready to merge: Speed up reviews");
    ci_at(&shared, &git(&wt, &["rev-parse", "HEAD"]), "");
    write_description(&a, &session).await;
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert!(posted.is_empty(), "the first look: {posted:?}");
    a.notify.check().await.unwrap();
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(
        posted[0].to_string().contains("no CI ran on it"),
        "{}",
        posted[0]
    );
}

/// A title that can't be main's squash-commit subject is refused with what to fix, and nothing is written: no edit,
/// no `pr_described`. The session can then call again with a good one.
#[tokio::test]
async fn write_pr_description_refuses_a_title_that_is_not_a_subject() {
    let a = setup().await;
    let (goal, shared, _, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    let id = session.as_str();
    let before = pr_edits(&shared).len();
    let long = "x".repeat(73);
    let bad = [
        (json!({ "title": "", "body": "B." }), "empty"),
        (json!({ "body": "B." }), "empty"),
        (
            json!({ "title": "Cache diffs\nby head", "body": "B." }),
            "one line",
        ),
        (json!({ "title": long, "body": "B." }), "72 characters"),
        (json!({ "title": "WIP: x", "body": "B." }), "WIP:"),
    ];
    for (args, fix) in bad {
        let r = mcp(
            &a.socket(),
            &a.token(),
            id,
            "write_pr_description",
            args.clone(),
        )
        .await;
        assert!(!r.starts_with("written") && r.contains(fix), "{args}: {r}");
    }
    assert_eq!(pr_edits(&shared).len(), before, "no edit");
    let described: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'pr_described'",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(described, 0);
    write_description(&a, id).await;
    assert_eq!(pr_edits(&shared).last().unwrap()["title"], TITLE);
}

/// A goal of one group (a one-shot, with no facts) goes through the gate and its description too.
#[tokio::test]
async fn a_one_shot_passes_the_gate_and_describes_its_pr() {
    let a = setup().await;
    let (goal, _issue, _slug, shared) = one_shot_closed_on_forgejo(&a).await;
    let got = get_goal(&a, &goal).await;
    let one = group(&got, 1);
    let session = one["sessionId"].as_str().unwrap();
    pass_gate(&a, session).await;
    let before = pr_edits(&shared).len();
    write_description(&a, session).await;
    let edits = pr_edits(&shared);
    assert_eq!(edits.len(), before + 1, "{edits:?}");
    let edit = edits.last().unwrap();
    assert_eq!(edit["title"], TITLE, "{edit}");
    assert!(
        edit["body"]
            .as_str()
            .unwrap()
            .ends_with("Reviews are faster.\n\nCloses #7\n"),
        "{edit}"
    );
}

/// Each group starts with origin's default branch merged into the goal's branch: a merge, so the earlier groups'
/// commits stay as pushed (no rebase, no force-push; the step's name predates that correction). A conflict is undone and
/// left to the session: its brief names the files and says to merge and resolve, or to ask the reader in the inbox.
#[tokio::test]
async fn a_group_starts_rebased_and_a_conflict_reaches_the_inbox() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let work = a.work.path();
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let wt = worktree(&a, &goal, 1);
    let first = git(&wt, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("m.txt"), "m\n").unwrap();
    git(work, &["add", "m.txt"]);
    git(work, &["commit", "-q", "-m", "On main"]);
    git(work, &["push", "-q", "origin", "HEAD:main"]);
    finished(&a, &session).await;
    assert!(wt.join("m.txt").exists(), "main is merged in");
    git(&wt, &["merge-base", "--is-ancestor", &first, "HEAD"]);
    let base: String =
        sqlx::query_scalar("SELECT base FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(
        base,
        git(&wt, &["rev-parse", "HEAD"]),
        "group 2's work starts after the merge"
    );

    // main changes a.txt too: the merge conflicts, and the session is told.
    let b = setup().await;
    let (goal, slug) = ready_groups(&b).await;
    let work = b.work.path();
    let session = start_group(&b, &goal, 1).await;
    group_one_done(&b, &goal, &session, "a\n").await;
    std::fs::write(work.join("a.txt"), "main's a\n").unwrap();
    git(work, &["add", "a.txt"]);
    git(work, &["commit", "-q", "-m", "a.txt on main"]);
    git(work, &["push", "-q", "origin", "HEAD:main"]);
    let r = finish(&b, &session, "").await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    approve_planned(&b, &goal, 2).await;
    let wt = worktree(&b, &goal, 1);
    assert_eq!(
        git(&wt, &["status", "--porcelain"]),
        "",
        "the merge is undone"
    );
    let brief = std::fs::read_to_string(wt.join(format!(".anvil-goals/{slug}/brief.md"))).unwrap();
    assert!(
        brief.contains("Before the steps: merge")
            && brief.contains("`a.txt`")
            && brief.contains("inbox_send"),
        "{brief}"
    );
}

/// The goal's worktree lives until the goal ends: a cancelled later group resets it to where that group started (its
/// work saved as a patch), the next start works in it again, and only ending the goal removes it.
#[tokio::test]
async fn the_goal_worktree_lives_until_the_goal_ends() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    let start = git(&wt, &["rev-parse", "HEAD"]);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    std::fs::write(wt.join("c.txt"), "not committed\n").unwrap();

    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 2)["state"], "not_started", "{got}");
    assert_eq!(group(&got, 1)["state"], "closed");
    assert!(wt.is_dir(), "kept for the goal");
    assert_eq!(
        git(&wt, &["rev-parse", "HEAD"]),
        start,
        "group 2's commits are undone"
    );
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    let patch = std::fs::read_to_string(group(&got, 2)["patchPath"].as_str().unwrap()).unwrap();
    assert!(
        patch.contains("+b") && patch.contains("+not committed"),
        "{patch}"
    );
    assert_eq!(git(&wt, &["branch", "--show-current"]), format!("{slug}-1"));

    let again = start_group(&a, &goal, 2).await;
    assert_eq!(
        group_worktree(&a, &goal, 2).await,
        wt,
        "the next start works in it"
    );
    a.ok("TerminalService/CancelSession", json!({ "id": again }))
        .await;
    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "scope changed" }),
    )
    .await;
    assert!(!wt.exists(), "the goal ended: its worktree goes");
}

/// The goal's PR closed without a merge while group 2 runs: group 2 drops it, and its Close opens a new PR into the
/// default branch (its base is a commit, not a branch).
#[tokio::test]
async fn a_closed_goal_pr_is_dropped_and_the_next_close_opens_one_into_the_default_branch() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    approve_planned(&a, &goal, 2).await;
    assert_eq!(
        group(&get_goal(&a, &goal).await, 1)["prOpen"],
        true,
        "open while it waits"
    );
    shared.lock().unwrap().prs[0]["state"] = json!("closed");
    let got = get_goal(&a, &goal).await;
    assert!(
        group(&got, 2)["prUrl"].is_null(),
        "group 2 drops the closed PR: {got}"
    );
    assert_eq!(
        group(&got, 1)["prUrl"],
        "http://forge.test/rh/anvil/pulls/1",
        "group 1 keeps its link"
    );
    // ...but its PR isn't open: nothing waits on its merge, and only Group done ends it.
    assert_ne!(group(&got, 1)["prOpen"], true, "{got}");

    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    finished(&a, &session).await;
    let posts: Vec<Value> = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| c.ends_with("/pulls"))
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(posts.len(), 2, "a new PR for group 2");
    assert_eq!(
        (posts[1]["base"].as_str(), posts[1]["head"].as_str()),
        (Some("main"), Some(format!("{slug}-1").as_str()))
    );
}

/// Group done waits for a finish_group in flight: it may remove the worktree the finish works in.
#[tokio::test]
async fn group_done_is_refused_while_finish_group_runs() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;
    let r = a
        .refused("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    assert!(
        r.contains("finish_group or a step's verify is running"),
        "{r}"
    );
    a.answer_review(0, CLEAN).await;
    assert!(call.await.unwrap().starts_with("finished"));
}

/// A step with no command reads as the session's own check in its brief, as the skill and complete_step say.
#[tokio::test]
async fn the_brief_names_a_step_without_a_command_evidence() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    start_group(&a, &goal, 1).await;
    let brief = std::fs::read_to_string(
        worktree(&a, &goal, 1).join(format!(".anvil-goals/{slug}/brief.md")),
    )
    .unwrap();
    assert!(
        brief.contains("1.2 Look at it — verify: evidence (you check it and say what you saw)"),
        "{brief}"
    );
}

/// A finish_group on the goal's branch that pushed, then failed (CI red at its head): Cancel puts origin's branch
/// back where the group started, so the restart's push goes through. A refused PR edit pushes nothing: the text is
/// written before the push.
#[tokio::test]
async fn cancel_after_a_pushed_finish_on_the_goal_branch_lets_the_restart_push() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    approve_planned(&a, &goal, 2).await;
    let (wt, bare, branch) = (
        worktree(&a, &goal, 1),
        a.dir.path().join("origin.git"),
        format!("{slug}-1"),
    );
    let start = git(&wt, &["rev-parse", "HEAD"]);
    let edit = "PATCH /api/v1/repos/rh/anvil/pulls/1".to_owned();
    // Renamed on Forgejo without `WIP:`, so group 2's finish puts it back before its push (one with it isn't written).
    shared.lock().unwrap().prs[0]["title"] = json!("Renamed by hand");
    let group_two = |text: &'static str, session: String| {
        let (a, wt) = (&a, wt.clone());
        async move {
            std::fs::write(wt.join("b.txt"), text).unwrap();
            git(&wt, &["add", "b.txt"]);
            git(&wt, &["commit", "-q", "-m", "Add b"]);
            let r = mcp(
                &a.socket(),
                &a.token(),
                &session,
                "complete_step",
                json!({ "id": "2.1" }),
            )
            .await;
            assert!(r.starts_with("passed"), "{r}");
            finish(a, &session, "").await
        }
    };
    shared
        .lock()
        .unwrap()
        .refuse
        .insert(edit.clone(), (422, "no".into()));
    let r = group_two("b\n", session.clone()).await;
    assert!(r.contains("Forgejo refused"), "{r}");
    assert_eq!(git(&bare, &["rev-parse", &branch]), start, "nothing pushed");
    shared.lock().unwrap().refuse.remove(&edit);

    // A Close that pushed, then failed: origin is ahead of where group 2 started.
    git(&wt, &["push", "-q", "origin", &branch]);
    assert_ne!(git(&bare, &["rev-parse", &branch]), start);

    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(
        git(&bare, &["rev-parse", &branch]),
        start,
        "origin is back where group 2 started"
    );
    let again = start_group(&a, &goal, 2).await;
    let r = group_two("b again\n", again).await;
    assert!(
        r.starts_with("finished") && r.contains("group 2 is closed"),
        "{r}"
    );
    assert_eq!(
        git(&bare, &["rev-parse", &branch]),
        git(&wt, &["rev-parse", "HEAD"])
    );
}

/// After a Group done whose worktree is gone (an older build removed it), the next group starts from the default
/// branch: the done group's branch may never have been pushed, so a PR into it, or its commits counted as the next
/// group's, would block that group's Close.
#[tokio::test]
async fn after_a_group_done_without_its_worktree_the_next_starts_from_the_default_branch() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    let wt = worktree(&a, &goal, 1);
    git(
        a.work.path(),
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    start_group(&a, &goal, 2).await;
    let base: String =
        sqlx::query_scalar("SELECT base FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_ne!(base, format!("{slug}-1"), "not the done group's branch");
    let wt2 = group_worktree(&a, &goal, 2).await;
    assert!(
        !wt2.join("a.txt").exists(),
        "group 1's unmerged work isn't group 2's"
    );
}

/// A group whose work merged outside its Close (a PR opened by hand) is closed by the work session building it, with
/// group_adopt: no click. A repository session's isn't its to adopt, nor another goal's work session's.
#[tokio::test]
async fn a_session_adopts_its_own_running_group_by_its_merged_pr() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let repo = start(&a, a.work.path(), "repo").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_start",
        json!({ "goal": goal, "n": 1 }),
    )
    .await;
    assert!(r.starts_with("started group 1"), "{r}");
    let work = approve_planned(&a, &goal, 1).await;
    assert_ne!(work, repo);
    let call = |name: &'static str, args: Value| {
        let (socket, token, work) = (a.socket(), a.token(), work.clone());
        async move { mcp(&socket, &token, &work, name, args).await }
    };
    let url = "http://forge.test/rh/anvil/pulls/5";
    let mut merged = support::pr(
        "http://forge.test",
        "rh/anvil",
        5,
        "me",
        "2026-12-12T00:00:00Z",
        "abc",
    );
    merged["merged"] = json!(true);
    shared.lock().unwrap().prs.push(merged);
    let theirs = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_adopt",
        json!({ "goal": goal, "n": 1, "pr": url }),
    )
    .await;
    assert!(
        theirs.contains("can't be adopted"),
        "the work session's group: {theirs}"
    );
    let r = call("group_adopt", json!({ "goal": goal, "n": 1, "pr": url })).await;
    assert!(r.starts_with("adopted"), "{r}");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "done");

    // Group 2 goes to the same work session: the repository session can't adopt it either.
    assert_eq!(start_group(&a, &goal, 2).await, work);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "group_adopt",
        json!({ "goal": goal, "n": 2, "pr": url }),
    )
    .await;
    assert!(
        r.contains("can't be adopted"),
        "another session's group: {r}"
    );
    assert_eq!(group(&get_goal(&a, &goal).await, 2)["state"], "running");

    // Adopting the last group finishes the goal: the session hears so, then ends with its goal.
    let r = call("group_adopt", json!({ "goal": goal, "n": 2, "pr": url })).await;
    assert!(r.starts_with("adopted"), "{r}");
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    session_until(&a.base, &work, |s| s["state"] == "closed").await;
}

/// A correction revised by a later comment reaches the goal page and the next group's brief with the comment:
/// otherwise a group builds the design the reader already replaced.
#[tokio::test]
async fn a_corrections_comments_reach_the_page_and_the_brief() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let repo = start(&a, a.work.path(), "repo").await;
    let call = |name: &'static str, args: Value| {
        let (socket, token, repo) = (a.socket(), a.token(), repo.clone());
        async move { mcp(&socket, &token, &repo, name, args).await }
    };
    let r = call(
        "issue_create",
        json!({ "type": "correction", "title": "Verifier", "body": "A subagent runs the tests.",
                "replaces": "Fact 1", "goal": goal }),
    )
    .await;
    let id = r
        .strip_prefix("created: issue ")
        .and_then(|r| r.split(' ').next())
        .unwrap_or_else(|| panic!("{r}"))
        .to_owned();
    let r = call(
        "issue_comment",
        json!({ "id": id, "body": "Revised: it runs no code, it only reads." }),
    )
    .await;
    assert!(r.starts_with("commented"), "{r}");
    let got = get_goal(&a, &goal).await;
    let text = got["corrections"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|c| {
            c["text"]
                .as_str()
                .filter(|t| t.starts_with("A subagent runs the tests."))
        })
        .unwrap_or_else(|| panic!("{got}"))
        .to_owned();
    assert!(
        text.contains("Revised: it runs no code, it only reads."),
        "{text}"
    );
    // The page shows the comment's label rendered, not as literal `**`.
    let html = got["corrections"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|c| {
            c["html"]
                .as_str()
                .filter(|h| h.contains("A subagent runs the tests."))
        })
        .unwrap_or_else(|| panic!("{got}"));
    assert!(
        html.contains("<strong>Comment") && !html.contains("**"),
        "{html}"
    );
    start_group(&a, &goal, 1).await;
    let brief = std::fs::read_to_string(
        worktree(&a, &goal, 1).join(format!(".anvil-goals/{slug}/brief.md")),
    )
    .unwrap();
    assert!(
        brief.contains("Revised: it runs no code, it only reads."),
        "{brief}"
    );
}

/// An inbox message tagged to the group session returns finish_group early with what is done and what still runs,
/// without consuming the tag or ending the review: the next call joins the same live review.
#[tokio::test]
async fn finish_group_returns_early_when_an_inbox_message_tags_the_group_session() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "Adds a.txt." }));
    let (review, _) = a.review_session(0).await;
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    a.ok(
        "InboxService/StartThread",
        json!({
            "repo": repo,
            "subject": "A note for the group session",
            "body": "Read this while finish_group waits.",
            "tags": [session],
        }),
    )
    .await;
    let r = tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("the tag returns finish_group early")
        .unwrap();
    assert!(
        r.contains("returned early")
            && r.contains("inbox message")
            && r.contains("no tests ran")
            && r.contains(&review)
            && r.contains("still runs"),
        "{r}"
    );
    let delivered: Option<i64> = sqlx::query_scalar(
        "SELECT delivered_ms FROM inbox_tags WHERE session_id = ? ORDER BY rowid DESC LIMIT 1",
    )
    .bind(&session)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert!(
        delivered.is_none(),
        "finish_group checks pending tags without consuming them"
    );
    session_until(&a.base, &review, |s| s["state"] == "running").await;
    assert_eq!(a.reviews().lines().count(), 1, "{}", a.reviews());

    // The pending tag stays for the session's hook, but it no longer returns a later call early: only tags created
    // since that call began do.
    let second = a.tool(&session, "finish_group", json!({ "notes": "" }));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !second.is_finished(),
        "an old pending tag does not return the next finish_group early"
    );
    let recorded = a.answer_review(0, FINDING).await;
    assert!(recorded.starts_with("recorded"), "{recorded}");
    let r = tokio::time::timeout(Duration::from_secs(10), second)
        .await
        .expect("the second call ends with the review's findings")
        .unwrap();
    assert!(
        r.contains("a.txt loses its first value.") && r.contains("record_verdicts"),
        "{r}"
    );
    assert_eq!(
        a.reviews().lines().count(),
        1,
        "the next call joined the same review: {}",
        a.reviews()
    );
}

/// Stop on the goal page ends the review session and finish_group's wait together, tells the group with the CI
/// state, and leaves the stopped row distinguishable from a failed one.
#[tokio::test]
async fn finish_group_stop_from_goal_page_ends_review_and_wait_together_and_tells_the_group() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;

    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("Stop ends the wait")
        .unwrap();
    assert!(
        r.contains(&format!("review stopped by the reader at {head}")),
        "{r}"
    );
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
    let (recorded, failed_ms, failure): (Option<i64>, Option<i64>, Option<String>) =
        sqlx::query_as(
            "SELECT recorded_ms, failed_ms, failure FROM review_sessions WHERE session_id = ?",
        )
        .bind(&review)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(
        recorded.is_none() && failed_ms.is_none() && failure.is_none(),
        "a stopped review is not recorded and not failed"
    );
    assert!(review_stages(&get_goal(&a, &goal).await, 1).is_empty());
}

/// Cancel in the review console tab ends the review and finish_group's wait together, with the CI state.
#[tokio::test]
async fn finish_group_cancelling_the_review_from_its_console_tab_ends_both() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;

    a.ok("TerminalService/CancelSession", json!({ "id": review }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("Cancel ends the wait")
        .unwrap();
    assert!(
        r.contains(&format!("review stopped by the reader at {head}")),
        "{r}"
    );
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;
    let (recorded, failed_ms, failure): (Option<i64>, Option<i64>, Option<String>) =
        sqlx::query_as(
            "SELECT recorded_ms, failed_ms, failure FROM review_sessions WHERE session_id = ?",
        )
        .bind(&review)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(
        recorded.is_none() && failed_ms.is_none() && failure.is_none(),
        "a stopped review is not recorded and not failed"
    );
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
}

/// With no finish_group wait active after an early return, Stop ends the background review and tells the group
/// session in its inbox, tagged to it, with the CI state.
#[tokio::test]
async fn finish_group_after_an_early_return_stops_the_background_review_and_tells_the_group() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    a.ok(
        "InboxService/StartThread",
        json!({
            "repo": repo,
            "subject": "A note for the group session",
            "body": "Read this while finish_group waits.",
            "tags": [session],
        }),
    )
    .await;
    let r = tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("the tag returns finish_group early")
        .unwrap();
    assert!(r.contains("returned early") && r.contains(&review), "{r}");

    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;
    let want = format!("review stopped by the reader at {head}");
    let inbox = inbox_until(&a, |i| {
        i["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|t| t["messages"].as_array().into_iter().flatten())
            .any(|m| {
                m["body"].as_str().is_some_and(|b| b.contains(&want))
                    && m["tags"].as_array().is_some_and(|ts| {
                        ts.iter()
                            .any(|t| t["sessionId"].as_str() == Some(session.as_str()))
                    })
            })
    })
    .await;
    let bodies: Vec<&str> = inbox["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| t["messages"].as_array().into_iter().flatten())
        .filter_map(|m| m["body"].as_str())
        .filter(|b| b.contains("review stopped by the reader"))
        .collect();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
}

/// A stopped review on an unchanged head resumes its CLI conversation in a new session: Claude `--resume <id>`, pi
/// `--session-id <id>`, and the new terminal's `agent_session_id` is the old conversation id.
#[tokio::test]
async fn finish_group_resumes_a_stopped_review_conversation_on_the_same_head() {
    for (name, kind, flag) in [
        ("claude", "AGENT_KIND_CLAUDE", "--resume"),
        ("pi", "AGENT_KIND_PI", "--session-id"),
    ] {
        let a = setup().await;
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "reviewSession": { "kind": kind } } }),
        )
        .await;
        a.review_reply(SILENT);
        let (goal, _) = ready_groups(&a).await;
        let session = start_group(&a, &goal, 1).await;
        let wt = worktree(&a, &goal, 1);
        group_one_done(&a, &goal, &session, "a\n").await;
        let head = git(&wt, &["rev-parse", "HEAD"]);
        let (old_review, old_conversation) = stopped_first_review(&a, &goal, &session).await;
        assert_eq!(
            old_conversation, old_review,
            "{name}: a fresh review's conversation id is its session id"
        );

        a.review_reply(FINDING);
        let r = finish(&a, &session, "").await;
        assert!(r.contains("a.txt loses its first value."), "{name}: {r}");
        let (new_review, prompt) = a.review_session(1).await;
        assert_ne!(new_review, old_review, "{name}: a new review session");
        assert!(
            prompt.contains("Use the reviewer skill"),
            "{name}: the resumed session carries the brief: {prompt}"
        );
        let (argv, agent) = review_terminal(&a, &new_review).await;
        let at = argv
            .iter()
            .position(|a| a == flag)
            .unwrap_or_else(|| panic!("{name}: no {flag} in {argv:?}"));
        assert_eq!(
            argv.get(at + 1).map(String::as_str),
            Some(old_conversation.as_str()),
            "{name}: {argv:?}"
        );
        assert_eq!(
            agent, old_conversation,
            "{name}: agent_session_id keeps the resumed conversation"
        );
        match name {
            "claude" => assert!(
                !argv.contains(&"--session-id".to_owned()),
                "{name}: Claude resumes with --resume: {argv:?}"
            ),
            _ => assert!(
                !argv.contains(&"--resume".to_owned()),
                "{name}: pi resumes with --session-id: {argv:?}"
            ),
        }
        let newest_head: String =
            sqlx::query_scalar("SELECT head FROM review_sessions WHERE session_id = ?")
                .bind(&new_review)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
        assert_eq!(newest_head, head, "{name}: same head");
        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM review_sessions WHERE goal_id = ? AND n = 1")
                .bind(&goal)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
        assert_eq!(rows, 2, "{name}: the stopped row plus the resumed one");
        let (recorded, failed_ms, failure): (Option<i64>, Option<i64>, Option<String>) =
            sqlx::query_as(
                "SELECT recorded_ms, failed_ms, failure FROM review_sessions WHERE session_id = ?",
            )
            .bind(&old_review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        assert!(
            recorded.is_none() && failed_ms.is_none() && failure.is_none(),
            "{name}: the stopped row stays distinct from failed"
        );
    }
}

/// A new head starts a fresh review id and argv with no resume flag, never the stopped head's conversation.
#[tokio::test]
async fn finish_group_starts_a_fresh_review_on_a_new_head() {
    for (name, kind) in [("claude", "AGENT_KIND_CLAUDE"), ("pi", "AGENT_KIND_PI")] {
        let a = setup().await;
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "reviewSession": { "kind": kind } } }),
        )
        .await;
        a.review_reply(SILENT);
        let (goal, _) = ready_groups(&a).await;
        let session = start_group(&a, &goal, 1).await;
        let wt = worktree(&a, &goal, 1);
        group_one_done(&a, &goal, &session, "a\n").await;
        let old_head = git(&wt, &["rev-parse", "HEAD"]);
        let (old_review, old_conversation) = stopped_first_review(&a, &goal, &session).await;

        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        git(&wt, &["commit", "-q", "-am", "Change a"]);
        let new_head = git(&wt, &["rev-parse", "HEAD"]);
        assert_ne!(new_head, old_head, "{name}");
        a.review_reply(FINDING);
        let r = finish(&a, &session, "").await;
        assert!(r.contains("a.txt loses its first value."), "{name}: {r}");
        let (new_review, _) = a.review_session(1).await;
        assert_ne!(new_review, old_review, "{name}: a new review session");
        let (argv, agent) = review_terminal(&a, &new_review).await;
        assert_eq!(
            agent, new_review,
            "{name}: a fresh review's conversation id is its new session id"
        );
        assert_ne!(agent, old_conversation, "{name}");
        assert!(
            !argv.contains(&"--resume".to_owned()),
            "{name}: no resume flag on a new head: {argv:?}"
        );
        let at = argv
            .iter()
            .position(|a| a == "--session-id")
            .unwrap_or_else(|| panic!("{name}: no --session-id in {argv:?}"));
        assert_eq!(
            argv.get(at + 1).map(String::as_str),
            Some(new_review.as_str()),
            "{name}: fresh session id: {argv:?}"
        );
        assert!(
            !argv.contains(&old_conversation),
            "{name}: the old conversation is not reused: {argv:?}"
        );
        let row_head: String =
            sqlx::query_scalar("SELECT head FROM review_sessions WHERE session_id = ?")
                .bind(&new_review)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
        assert_eq!(row_head, new_head, "{name}: the review is at the new head");
    }
}

/// A background review from a red-CI early return is superseded when a new head starts its own review: it is stopped
/// as a stopped row, not left running beside the fresh review.
#[tokio::test]
async fn finish_group_stops_an_old_background_review_when_a_new_head_starts() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (old_review, _) = a.review_session(0).await;
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    a.ok(
        "InboxService/StartThread",
        json!({
            "repo": repo,
            "subject": "A note for the group session",
            "body": "Read this while finish_group waits.",
            "tags": [session],
        }),
    )
    .await;
    let r = tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("the tag returns finish_group early")
        .unwrap();
    assert!(
        r.contains("returned early") && r.contains(&old_review),
        "{r}"
    );
    session_until(&a.base, &old_review, |s| s["state"] == "running").await;

    std::fs::write(wt.join("a.txt"), "fixed\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Fix a"]);
    let new_head = git(&wt, &["rev-parse", "HEAD"]);
    a.review_reply(FINDING);
    let r = finish(&a, &session, "").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    session_until(&a.base, &old_review, |s| s["state"] == "cancelled").await;
    let (new_review, _) = a.review_session(1).await;
    assert_ne!(new_review, old_review);
    let (argv, agent) = review_terminal(&a, &new_review).await;
    assert_eq!(
        agent, new_review,
        "a new head starts a fresh conversation, not the old one"
    );
    assert!(!argv.contains(&"--resume".to_owned()), "{argv:?}");
    assert!(!argv.contains(&old_review), "{argv:?}");
    let (recorded, failed_ms, failure): (Option<i64>, Option<i64>, Option<String>) =
        sqlx::query_as(
            "SELECT recorded_ms, failed_ms, failure FROM review_sessions WHERE session_id = ?",
        )
        .bind(&old_review)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(
        recorded.is_none() && failed_ms.is_none() && failure.is_none(),
        "the superseded review is stopped, not failed"
    );
    let row_head: String =
        sqlx::query_scalar("SELECT head FROM review_sessions WHERE session_id = ?")
            .bind(&new_review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(row_head, new_head);
    let rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM review_sessions WHERE goal_id = ? AND n = 1")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(rows, 2, "the old stopped row plus the new-head review");
}

/// The review deadline lives in the Goals actor's tick from `started_ms`, so a review left running by an early return
/// is stopped and marked timed out when it passes Settings › AI's limit; a later call starts a fresh review.
#[tokio::test]
async fn finish_group_enforces_the_review_deadline_after_an_early_return() {
    let (a, at) = setup_at(0).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewLimit": { "minutes": 1 } } }),
    )
    .await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    let started_ms: i64 =
        sqlx::query_scalar("SELECT started_ms FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    a.ok(
        "InboxService/StartThread",
        json!({
            "repo": repo,
            "subject": "Stop waiting",
            "body": "A message for the group session.",
            "tags": [session],
        }),
    )
    .await;
    let r = tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .expect("the tag returns finish_group early")
        .unwrap();
    assert!(r.contains("returned early") && r.contains(&review), "{r}");

    // Still before the limit: the actor tick does not time the background review out.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let (failed_ms, failure): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT failed_ms, failure FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert!(
        failed_ms.is_none() && failure.is_none(),
        "before the deadline the review keeps running: {failure:?}"
    );

    at.store(started_ms + 61_000, std::sync::atomic::Ordering::SeqCst);
    let pool = a.pool().await;
    let mut timed_out = false;
    for _ in 0..120 {
        let (failed_ms, failure): (Option<i64>, Option<String>) =
            sqlx::query_as("SELECT failed_ms, failure FROM review_sessions WHERE session_id = ?")
                .bind(&review)
                .fetch_one(&pool)
                .await
                .unwrap();
        if failed_ms.is_some() && failure.as_deref() == Some("timeout") {
            timed_out = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        timed_out,
        "the actor tick enforces the review deadline after an early return"
    );
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;

    // The timed-out row is failed, not silently reused: the next finish_group starts a fresh review.
    at.store(0, std::sync::atomic::Ordering::SeqCst);
    a.review_reply(FINDING);
    let r = finish(&a, &session, "").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    assert_eq!(a.reviews().lines().count(), 2, "{}", a.reviews());
    let (next, _) = a.review_session(1).await;
    assert_ne!(next, review);
}

/// A group closes itself, with no Close click, once every step is done and every finding has a verdict; the session
/// goes straight on to the next group. Findings without verdicts keep it open.
#[tokio::test]
async fn a_group_closes_itself_when_its_preconditions_hold() {
    let a = setup().await;
    let (goal, _, _shared) = ready_groups_on_forgejo(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let state = |n| {
        let (a, goal) = (&a, goal.clone());
        async move { group(&get_goal(a, &goal).await, n)["state"].clone() }
    };

    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("The review found"), "{r}");
    assert_eq!(state(1).await, "running", "findings");
    let r = finish(&a, &session, "").await;
    assert!(r.contains("Record your verdicts first"), "{r}");
    let r = a
        .tool(
            &session,
            "record_verdicts",
            json!({ "report": "1. Confirmed, introduced here.", "accepted": 1 }),
        )
        .await
        .unwrap();
    assert!(r.starts_with("recorded"), "{r}");
    assert_eq!(state(1).await, "running", "the fix is still to come");

    std::fs::write(wt.join("a.txt"), "first\na\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Keep a.txt's first value"]);
    let r = finish(&a, &session, "").await;
    assert!(
        r.starts_with("finished: no tests ran")
            && r.contains("group 1 is closed")
            && r.contains("Group 2 has started in this session"),
        "{r}"
    );
    assert_eq!(state(1).await, "closed", "no Close click");
    assert_eq!(state(2).await, "running", "the next group went on");
    assert_eq!(a.reviews().lines().count(), 1, "one review");
}

/// 28e7c740: an accepted correction words its fact for the group's review session; one not accepted changes nothing.
#[tokio::test]
async fn an_accepted_correction_words_its_fact_for_the_review_session() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let old = "The Changes tab scrolls smoothly.";
    for text in ["NOT-ACCEPTED wording", "ACCEPTED wording"] {
        a.ok(
            "GoalService/AddCorrection",
            json!({ "id": goal, "text": text, "replaces": old }),
        )
        .await;
    }
    let got = a.ok("GoalService/GetGoal", json!({ "id": goal })).await;
    let accepted = got["corrections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["text"] == "ACCEPTED wording")
        .unwrap()["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    a.ok(
        "GoalService/AcceptCorrection",
        json!({ "goalId": goal, "issueId": accepted }),
    )
    .await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finish(&a, &session, "").await;
    let (_, prompt) = a.review_session(0).await;
    assert!(
        prompt.contains("- 1: ACCEPTED wording")
            && !prompt.contains("NOT-ACCEPTED")
            && !prompt.contains(old),
        "{prompt}"
    );
}

/// The reader's Close of the last group (not finish_group's own close) keeps `WIP:` too: every close path goes
/// through `close_group`. No session starts after it.
#[tokio::test]
async fn the_readers_close_of_the_last_group_keeps_wip() {
    readers_close_of_the_last_group(true).await;
}

/// A last group that added no commit (its file was there already, as with a group of manual steps) pushes nothing,
/// and closes as one that did.
#[tokio::test]
async fn a_last_group_with_no_commit_closes_too() {
    readers_close_of_the_last_group(false).await;
}

async fn readers_close_of_the_last_group(commit: bool) {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    if commit {
        git(&wt, &["add", "b.txt"]);
        git(&wt, &["commit", "-q", "-m", "Add b"]);
    } else {
        // Present for its step's check, and no change to commit.
        let exclude = git(&wt, &["rev-parse", "--git-path", "info/exclude"]);
        let exclude = wt.join(exclude);
        std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        // Added to what Anvil excludes there (`.anvil-goals/`), never in its place.
        let mut kept = std::fs::read_to_string(&exclude).unwrap_or_default();
        kept.push_str("\nb.txt\n");
        std::fs::write(&exclude, kept).unwrap();
    }
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    // finish_group passed at this head, as when its own close was refused and the reader closes instead.
    sqlx::query("UPDATE goal_groups SET finished_head = ? WHERE goal_id = ? AND n = 2")
        .bind(git(&wt, &["rev-parse", "HEAD"]))
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(pr_written(&shared)["title"], "WIP: Speed up reviews");
    a.ok("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert_eq!(group(&get_goal(&a, &goal).await, 2)["state"], "closed");
    assert_eq!(pr_written(&shared)["title"], "WIP: Speed up reviews");
    // The reader's Close leaves the gate to the work session as finish_group's does; ready to merge once it wrote.
    pass_gate(&a, &session).await;
    let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert!(ready.is_empty(), "{ready:?}");
    write_description(&a, &session).await;
    let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert_eq!(ready.len(), 1, "{ready:?}");
    assert!(
        ready[0]
            .to_string()
            .contains("http://forge.test/rh/anvil/pulls/1 is ready to merge: no CI ran on it"),
        "{}",
        ready[0]
    );
    let purposes: Vec<String> =
        sqlx::query_scalar("SELECT purpose FROM terminals ORDER BY started_ms, rowid")
            .fetch_all(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(purposes, ["issue", "work", "council", "work", "review"]);
}

/// Every close keeps `WIP:` on the goal's PR (its description takes it off); after the last, as each group's
/// review session checked that group's facts, an inbox thread tells the reader it is ready to merge. No other session
/// starts: the goal then waits on the reader's approval and merge of its PR.
#[tokio::test]
async fn the_last_group_keeps_wip_and_tells_the_reader_the_pr_is_ready() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    approve_planned(&a, &goal, 2).await;
    let titles = |shared: &support::Shared| -> Vec<String> {
        shared
            .lock()
            .unwrap()
            .writes
            .iter()
            .filter_map(|(_, b)| b["title"].as_str().map(str::to_owned))
            .collect()
    };
    let before = titles(&shared);
    assert!(
        !before.is_empty() && before.iter().all(|t| t == "WIP: Speed up reviews"),
        "{before:?}"
    );
    let status = |a: &Anvil| {
        let (socket, token, session, goal) = (a.socket(), a.token(), session.clone(), goal.clone());
        async move {
            mcp(
                &socket,
                &token,
                &session,
                "goal_status",
                json!({ "goal": goal }),
            )
            .await
        }
    };
    assert!(
        status(&a).await.contains("group 2 of 2."),
        "an earlier group's close leaves the PR WIP"
    );

    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(
        r.contains("group 2 is closed") && r.contains("last group"),
        "{r}"
    );
    let after = titles(&shared);
    assert!(
        after.iter().all(|t| t == "WIP: Speed up reviews"),
        "the last close keeps WIP: {after:?}"
    );
    // Ready to merge only once the gate passed and the work session wrote the description, which takes WIP off.
    pass_gate(&a, &session).await;
    assert!(
        crate::work_queue::threads(&a, "Ready to merge: Speed up reviews")
            .await
            .is_empty()
    );
    write_description(&a, &session).await;
    let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert_eq!(ready.len(), 1, "{ready:?}");
    assert!(
        ready[0]
            .to_string()
            .contains("http://forge.test/rh/anvil/pulls/1 is ready to merge: no CI ran on it"),
        "{}",
        ready[0]
    );
    // The goal's setup, the work session that plans and builds every group, and one review session per
    // group.
    let purposes: Vec<String> =
        sqlx::query_scalar("SELECT purpose FROM terminals ORDER BY started_ms, rowid")
            .fetch_all(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(
        purposes,
        ["issue", "work", "council", "work", "review", "review"]
    );
    let s = status(&a).await;
    assert!(
        s.contains("phase Merge (waits on the reader)")
            && s.ends_with("\"Your turn: merge #1\"; PR http://forge.test/rh/anvil/pulls/1\n"),
        "{s}"
    );
}

/// Each group is a checkpoint on the goal page (its review stage): its commits, the touched tests at its head, and its review with
/// the verdicts and the fixes. None reaches the goal's PR.
#[tokio::test]
async fn each_group_is_a_checkpoint_on_the_page_and_none_on_the_pr() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    a.review_reply(FINDING);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("The review found"), "{r}");
    let report = "1. a.txt loses its first value: Confirmed, introduced here (a.txt:1).";
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "record_verdicts",
        json!({ "report": report, "accepted": 1 }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    std::fs::write(wt.join("a.txt"), "first\na\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Keep a.txt's first value"]);
    let r = finish(&a, &session, "").await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    approve_planned(&a, &goal, 2).await;

    a.review_reply(CLEAN);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(r.contains("group 2 is closed"), "{r}");

    let got = get_goal(&a, &goal).await;
    let page: Vec<String> = got["stages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["stage"] == "review")
        .map(|s| s["markdown"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(page.len(), 2, "{page:?}");
    for (md, want) in page.iter().zip([
        [
            "## Group 1: First file",
            "- Add a\n",
            "- Keep a.txt's first value\n",
            report,
        ],
        [
            "## Group 2: Second file",
            "- Add b\n",
            "Touched tests at `",
            "The review found nothing.",
        ],
    ]) {
        for w in want {
            assert!(md.contains(w), "{w:?} in {md}");
        }
    }

    // No report on the PR, and the description carries no checkpoint.
    assert!(report_written(&shared).is_empty());
    let body = shared.lock().unwrap().prs[0]["body"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        !body.contains("Checkpoints") && !body.contains(report),
        "{body}"
    );
}

/// finish_group runs Close's commit checks before it pushes: a commit Close would refuse never reaches the goal's PR,
/// so its rewrite pushes as any commit does.
#[tokio::test]
async fn finish_group_pushes_no_commit_close_would_refuse() {
    let a = setup().await;
    let (goal, slug, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    group_one_done(&a, &goal, &session, "a\n").await;
    git(
        &wt,
        &[
            "commit",
            "-q",
            "--amend",
            "-m",
            "Add a\n\nCo-Authored-By: Bot <bot@example.com>",
        ],
    );
    let bare = a.dir.path().join("origin.git");
    let pushed = || git(&bare, &["rev-parse", &format!("{slug}-1")]);
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("Co-Authored-By trailer"), "{r}");
    assert_ne!(pushed(), git(&wt, &["rev-parse", "HEAD"]), "not pushed");
    let g1 = group(&get_goal(&a, &goal).await, 1);
    assert!(g1["finishing"].is_null(), "{g1}");

    git(&wt, &["commit", "-q", "--amend", "-m", "Add a"]);
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(
        r.starts_with("finished") && r.contains("group 1 is closed"),
        "{r}"
    );
    assert_eq!(pushed(), git(&wt, &["rev-parse", "HEAD"]));
}

/// A group whose work already landed on main as a squash (its PR merged) leaves the goal's branch with commits main
/// doesn't hold but whose tree main has. The next group restarts the branch at main, here and on origin, so the goal's
/// PR lists only its own commits.
#[tokio::test]
async fn a_landed_branch_restarts_at_main_so_the_pr_lists_only_new_commits() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    let work = a.work.path();
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let wt = worktree(&a, &goal, 1);
    let branch = format!("{slug}-1");
    git(
        &wt,
        &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")],
    );
    // The squash: main gets the same change as one commit of its own.
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git(work, &["add", "a.txt"]);
    git(work, &["commit", "-q", "-m", "Group 1 (#1)"]);
    git(work, &["push", "-q", "origin", "HEAD:main"]);
    let main = git(work, &["rev-parse", "HEAD"]);
    finished(&a, &session).await;
    assert_eq!(
        git(&wt, &["rev-parse", "HEAD"]),
        main,
        "the branch restarts at main"
    );
    let origin = git(&wt, &["ls-remote", "--heads", "origin", &branch]);
    assert!(
        origin.starts_with(&main),
        "origin's branch follows: {origin}"
    );
    let base: String =
        sqlx::query_scalar("SELECT base FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(base, main);
}

/// A merge of main after the group's own commits (catching up) leaves the base at the group's start: its own commits
/// stay in the range that is pushed, tested and reviewed.
#[tokio::test]
async fn a_merge_of_main_after_the_groups_work_keeps_its_base() {
    let b = setup().await;
    let (goal, _) = ready_groups(&b).await;
    let work = b.work.path();
    let session = start_group(&b, &goal, 1).await;
    group_one_done(&b, &goal, &session, "a\n").await;
    let r = finish(&b, &session, "").await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    approve_planned(&b, &goal, 2).await;
    let base_of = || async {
        sqlx::query_scalar::<_, String>("SELECT base FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&b.pool().await)
            .await
            .unwrap()
    };
    let start = base_of().await;
    let wt = worktree(&b, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    // main moves on; the session catches up with a clean merge.
    std::fs::write(work.join("m.txt"), "m\n").unwrap();
    git(work, &["add", "m.txt"]);
    git(work, &["commit", "-q", "-m", "m.txt on main"]);
    git(work, &["push", "-q", "origin", "HEAD:main"]);
    git(&wt, &["fetch", "-q", "origin"]);
    git(&wt, &["merge", "-q", "--no-edit", "origin/main"]);
    let r = mcp(
        &b.socket(),
        &b.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    finish(&b, &session, "Adds b.txt.").await;
    assert_eq!(
        base_of().await,
        start,
        "the group's own commit stays in its range"
    );
}

/// A conflict at start leaves the merge of main to the session: finish_group then starts the group's range at the
/// session's merge commit, so main's changes are neither tested nor reviewed as the group's.
#[tokio::test]
async fn a_merge_the_session_resolved_moves_the_groups_base() {
    let b = setup().await;
    let (goal, _) = ready_groups(&b).await;
    let work = b.work.path();
    let session = start_group(&b, &goal, 1).await;
    group_one_done(&b, &goal, &session, "a\n").await;
    std::fs::write(work.join("a.txt"), "main's a\n").unwrap();
    std::fs::write(work.join("m.txt"), "m\n").unwrap();
    git(work, &["add", "a.txt", "m.txt"]);
    git(work, &["commit", "-q", "-m", "a.txt on main"]);
    git(work, &["push", "-q", "origin", "HEAD:main"]);
    let r = finish(&b, &session, "").await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    approve_planned(&b, &goal, 2).await;
    let wt = worktree(&b, &goal, 1);
    // The session merges and resolves, then does group 2's work.
    git(&wt, &["fetch", "-q", "origin"]);
    let merge = std::process::Command::new("git")
        .args(["merge", "-q", "origin/main"])
        .current_dir(&wt)
        .status()
        .unwrap();
    assert!(!merge.success(), "the merge conflicts");
    std::fs::write(wt.join("a.txt"), "both\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "--no-edit"]);
    let merged = git(&wt, &["rev-parse", "HEAD"]);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &b.socket(),
        &b.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    finish(&b, &session, "Adds b.txt.").await;
    let base: String =
        sqlx::query_scalar("SELECT base FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&b.pool().await)
            .await
            .unwrap();
    assert_eq!(
        base, merged,
        "the group's work starts after the session's merge"
    );
    // The finish that moved it records the new base in its event.
    let moved: Vec<String> = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject_id = ? AND action = 'finishing' AND to_json LIKE '%\"base\"%'",
    )
    .bind(&goal)
    .fetch_all(&b.pool().await)
    .await
    .unwrap();
    assert_eq!(moved.len(), 1, "{moved:?}");
    let moved: Value = serde_json::from_str(&moved[0]).unwrap();
    assert_eq!(
        (moved["base"].as_str(), moved["group"].as_i64()),
        (Some(merged.as_str()), Some(2))
    );
}

/// A correction that adds work adds its steps to a group: the group's finish waits for them, so the work can't be
/// skipped (group 5 closed without a correction's view). A group already closed or done takes none.
#[tokio::test]
async fn a_correction_adds_steps_the_groups_finish_waits_for() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let correct = |group: i64, steps: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        let args = json!({ "type": "correction", "title": "Also c.txt", "body": "Add c.txt too.",
                           "replaces": "Group 1", "group": group, "steps": steps });
        async move { mcp(&socket, &token, &session, "issue_create", args).await }
    };
    let r = correct(
        1,
        json!([{ "text": "c.txt is there", "verify": "test -f c.txt" }]),
    )
    .await;
    assert!(r.contains("Group 1 has new steps 1.3"), "{r}");
    let r = correct(2, json!([{ "text": "Look at c.txt" }])).await;
    assert!(r.contains("Group 2 has new steps 2.2"), "{r}");
    let got = get_goal(&a, &goal).await;
    let added = &group(&got, 2)["steps"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        (added["id"].as_str(), added["manual"].as_bool()),
        (Some("2.2"), Some(true)),
        "no verify: an evidence step: {got}"
    );

    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.contains("Step 1.3 is still open"), "{r}");
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("c.txt"), "c\n").unwrap();
    git(&wt, &["add", "c.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add c"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.3" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    finished(&a, &session).await;
    approve_planned(&a, &goal, 2).await;
    let r = correct(1, json!([{ "text": "Too late" }])).await;
    assert!(
        r.contains("created: issue") && r.contains("Group 1 is closed"),
        "the correction is kept, its step refused: {r}"
    );
}

/// A group session comments on its goal's PR through Anvil (pr_comment): posted on Forgejo with the reader's token,
/// which the session never holds. A session on no goal with a PR is refused.
#[tokio::test]
async fn a_group_session_comments_on_its_goals_pr() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "pr_comment",
        json!({ "body": "A note for the reader." }),
    )
    .await;
    assert_eq!(r, "commented on http://forge.test/rh/anvil/pulls/1.");
    assert_eq!(report_written(&shared), "A note for the reader.");
    let empty = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "pr_comment",
        json!({ "body": " " }),
    )
    .await;
    assert!(empty.contains("empty"), "{empty}");
    // Recorded before it is posted, and taken back when the forge refuses it.
    let call = "POST /api/v1/repos/rh/anvil/issues/1/comments".to_owned();
    shared
        .lock()
        .unwrap()
        .refuse
        .insert(call, (403, "no".into()));
    let refused = mcp_call(&a, &session, "pr_comment", json!({ "body": "Again." })).await;
    assert!(refused.contains("refused the comment"), "{refused}");
    let recorded: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM events WHERE subject_id = ? AND action LIKE 'pr_comment%' ORDER BY id",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(recorded, ["pr_comment", "pr_comment", "pr_comment_refused"]);
    // A session on no goal has no PR to comment on.
    let other = tempfile::tempdir().unwrap();
    let plain = start(&a, other.path(), "").await;
    let none = mcp(
        &a.socket(),
        &a.token(),
        &plain,
        "pr_comment",
        json!({ "body": "Hi." }),
    )
    .await;
    assert!(none.contains("no goal with a pull request"), "{none}");
}

/// A goal's work is timed (issue 65c23407): its group's run, each step's verify, the finish round with its
/// review, and the push at close; GetGoal's stats go setup → waiting → group 1 → …, and `timings` answers all of it for evals.
#[tokio::test]
async fn a_goals_work_is_timed_for_its_stats_and_evals() {
    let a = setup().await;
    let (goal, _, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;

    let got = get_goal(&a, &goal).await;
    let states: Vec<&str> = got["stats"]["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap())
        .collect();
    assert_eq!(&states[..3], ["setup", "waiting", "group 1"], "{states:?}");

    let issue = got["goal"]["issueId"].as_str().unwrap().to_owned();
    let t: Value = serde_json::from_str(
        &mcp(
            &a.socket(),
            &a.token(),
            &session,
            "timings",
            json!({ "id": issue }),
        )
        .await,
    )
    .unwrap();
    let spans = t["goals"][0]["spans"].as_array().unwrap();
    let kinds: Vec<&str> = spans.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    for k in ["group", "verify", "finish", "push", "review"] {
        assert!(kinds.contains(&k), "{k} in {kinds:?}");
    }
    let one = |k: &str| spans.iter().find(|s| s["kind"] == k).unwrap();
    assert_eq!(one("verify")["ref"], "1.1");
    assert_eq!(one("verify")["outcome"], "passed");
    assert_eq!(one("push")["outcome"], "pushed");
    assert_eq!(one("group")["outcome"], "closed", "group 1 closed itself");
    // Each ended span ends after it started; group 2, started by group 1's close, still runs (0).
    for s in spans {
        let ended = s["ended_ms"].as_i64().unwrap();
        assert!(
            ended == 0 && s["group"] == 2 || ended >= s["started_ms"].as_i64().unwrap(),
            "{s}"
        );
    }
    assert!(
        t["goals"][0]["totals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["state"] == "group 1")
    );
}

#[tokio::test]
async fn agent_model_starts_the_setup_and_the_goals_groups_and_stays_for_their_resume() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let r = a
        .ok(
            "GoalService/StartSetup",
            json!({ "issueId": issue, "kind": "claude", "model": "opus" }),
        )
        .await;
    let goal = r["goal"]["id"].as_str().unwrap().to_owned();
    let setup_session = r["sessionId"].as_str().unwrap().to_owned();
    let pool = a.pool().await;
    let started = |id: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String)>("SELECT argv, model FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (argv, model) = started(setup_session.clone()).await;
    assert!(argv.contains(r#""--model","opus""#), "{argv}");
    assert_eq!(model, "opus", "kept for a resume");

    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;
    set_aside(&a, &setup_session).await;
    let group = start_group(&a, &goal, 1).await;
    let (argv, model) = started(group).await;
    assert!(
        argv.contains(r#""--model","opus""#),
        "the goal's model: {argv}"
    );
    assert_eq!(model, "opus", "kept for a resume");
}

/// A session's launch: its argv, and the model its row keeps for a resume.
async fn launched(a: &Anvil, session: &str) -> (String, String) {
    sqlx::query_as("SELECT argv, model FROM terminals WHERE id = ?")
        .bind(session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

#[tokio::test]
async fn one_shot_and_continue_start_on_the_picked_model() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let r = a
        .ok(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "pi", "model": "local/fast" }),
        )
        .await;
    let old = r["goal"]["id"].as_str().unwrap().to_owned();
    let (argv, model) = launched(&a, r["sessionId"].as_str().unwrap()).await;
    assert!(argv.contains(r#""--model","local/fast""#), "{argv}");
    assert_eq!(model, "local/fast", "kept for a resume");
    assert_eq!(get_goal(&a, &old).await["goal"]["model"], "local/fast");

    a.ok(
        "GoalService/EndGoal",
        json!({ "id": old, "reason": "scope changed" }),
    )
    .await;
    let r = a
        .ok(
            "GoalService/ContinueGoal",
            json!({ "id": old, "kind": "pi", "model": "local/plain" }),
        )
        .await;
    let new = r["goal"]["id"].as_str().unwrap();
    let (argv, model) = launched(&a, r["sessionId"].as_str().unwrap()).await;
    assert!(argv.contains(r#""--model","local/plain""#), "{argv}");
    assert_eq!(model, "local/plain", "kept for a resume");
    assert_eq!(get_goal(&a, new).await["goal"]["model"], "local/plain");
}

#[tokio::test]
async fn start_group_takes_a_model_only_when_it_makes_a_session() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, setup_session) = start_setup(&a, &issue).await;
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;

    // The goal's work session is live: a start goes to it, whatever it runs.
    let got = get_goal(&a, &goal).await;
    assert!(got["goal"]["startsSession"].is_null(), "{got}");
    let picked = json!({ "goalId": goal, "n": 1, "kind": "pi", "model": "local/fast" });
    let why = a.refused("GoalService/StartGroup", picked.clone()).await;
    assert!(why.contains("keeps its model"), "{why}");
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "not_started");
    assert_eq!(
        got["goal"]["kind"], "claude",
        "a refused start changes nothing"
    );

    // Without one, the start makes a session on the picked model, and the goal keeps the pick.
    set_aside(&a, &setup_session).await;
    assert_eq!(get_goal(&a, &goal).await["goal"]["startsSession"], true);
    let start = |body: Value| {
        let a = &a;
        async move {
            let r = a.ok("GoalService/StartGroup", body).await;
            r["sessionId"].as_str().unwrap().to_owned()
        }
    };
    let first = start(picked).await;
    let (argv, model) = launched(&a, &first).await;
    assert!(argv.contains(r#""--model","local/fast""#), "{argv}");
    assert_eq!(model, "local/fast", "kept for a resume");
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["kind"], "pi");
    assert_eq!(got["goal"]["model"], "local/fast");

    // A start naming none (the queue's, a tool's) uses the goal's; an empty one is the CLI's default.
    set_aside(&a, &first).await;
    let second = start(json!({ "goalId": goal, "n": 1, "kind": "pi" })).await;
    assert_eq!(launched(&a, &second).await.1, "local/fast");
    set_aside(&a, &second).await;
    let third = start(json!({ "goalId": goal, "n": 1, "kind": "pi", "model": "" })).await;
    let (argv, _) = launched(&a, &third).await;
    assert!(!argv.contains("--model"), "{argv}");
    assert!(get_goal(&a, &goal).await["goal"]["model"].is_null());
}

#[tokio::test]
async fn covered_issues_close_on_merge() {
    let a = setup().await;
    // A goal's setup names another issue its work covers, by a prefix of its id.
    let covered = issue(&a, true).await;
    let setting_up = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &setting_up).await;
    let (socket, token) = (a.socket(), a.token());
    let r = mcp(
        &socket,
        &token,
        &session,
        "goal_covers",
        json!({ "issues": [&covered[..8], setting_up] }),
    )
    .await;
    assert!(r.starts_with("recorded 1 more"), "its own is left out: {r}");
    // An issue with a goal of its own closes with that one; a closed one can't be covered.
    let busy = issue(&a, true).await;
    start_setup(&a, &busy).await;
    let r = mcp(
        &socket,
        &token,
        &session,
        "goal_covers",
        json!({ "issues": [busy] }),
    )
    .await;
    assert!(r.contains("has a goal of its own"), "{r}");
    let done = issue(&a, true).await;
    sqlx::query("UPDATE issues SET state = 'closed' WHERE id = ?")
        .bind(&done)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let r = mcp(
        &socket,
        &token,
        &session,
        "goal_covers",
        json!({ "issues": [done] }),
    )
    .await;
    assert!(r.contains("isn't open (closed)"), "{r}");
    // The goal page lists what will close with the goal.
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["covers"][0]["id"], covered.as_str(), "{got}");
    let elsewhere = start(&a, a.work.path(), "").await;
    let r = mcp(
        &socket,
        &token,
        &elsewhere,
        "goal_covers",
        json!({ "issues": [covered] }),
    )
    .await;
    assert!(r.contains("sets up no goal"), "{r}");
    let recorded: Vec<String> =
        sqlx::query_scalar("SELECT issue_id FROM goal_covers WHERE goal_id = ?")
            .bind(&goal)
            .fetch_all(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(recorded, vec![covered.clone()]);

    // A goal on Forgejo that covers one more issue: its merge closes both.
    let (goal, own, _, shared) = one_shot_closed_on_forgejo(&a).await;
    let also = issue(&a, true).await;
    sqlx::query("INSERT INTO goal_covers (goal_id, issue_id) VALUES (?, ?)")
        .bind(&goal)
        .bind(&also)
        .execute(&a.pool().await)
        .await
        .unwrap();
    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    for id in [&own, &also] {
        let i = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
        assert_eq!(i["issue"]["state"], "closed", "{i}");
        assert_eq!(
            i["evidence"][0]["reference"],
            "http://forge.test/rh/anvil/pulls/1"
        );
    }
}

/// ANVI-388: `contact_status` reads Settings › Agents' switches now, for the calling session.
#[tokio::test]
async fn the_point_of_contact_reads_its_switches() {
    let a = setup().await;
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(a.work.path())
        .status()
        .unwrap();
    assert!(git.success());
    let claude = start_repo(&a, "claude", a.work.path()).await;
    let pi = start_repo(&a, "pi", a.work.path()).await;
    let status = |who: String| {
        let (socket, token) = (a.socket(), a.token());
        async move { mcp(&socket, &token, &who, "contact_status", json!({})).await }
    };
    let set = |decides: bool, merges: bool| {
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": decides,
                                              "contactMerges": merges } } }),
        )
    };
    let has = |got: &str, lines: [&str; 3]| {
        for l in lines {
            assert!(got.lines().any(|g| g.starts_with(l)), "{l} in {got}");
        }
    };

    let got = status(claude.clone()).await;
    has(
        &got,
        [
            "point of contact: no",
            "answers everything: off",
            "merges PRs: off",
        ],
    );
    assert!(got.contains("none set"), "{got}");

    set(false, false).await;
    let got = status(claude.clone()).await;
    has(
        &got,
        [
            "point of contact: yes",
            "answers everything: off",
            "merges PRs: off",
        ],
    );

    set(true, false).await;
    let got = status(claude.clone()).await;
    has(
        &got,
        [
            "point of contact: yes",
            "answers everything: on",
            "merges PRs: off",
        ],
    );

    set(true, true).await;
    let got = status(claude.clone()).await;
    has(
        &got,
        [
            "point of contact: yes",
            "answers everything: on",
            "merges PRs: on",
        ],
    );

    let got = status(pi).await;
    has(
        &got,
        [
            "point of contact: no",
            "answers everything: on",
            "merges PRs: on",
        ],
    );
    assert!(got.contains("the claude repository session"), "{got}");
}

/// ANVIL-481: `contact_status` says whether Orchestrate is on in the calling session's repository, and that a stopped
/// queue holds it until its Start.
#[tokio::test]
async fn contact_status_says_whether_orchestrate_is_on() {
    let a = setup().await;
    repository(&a);
    let session = contact(&a).await;
    let says = async |want: &str| {
        let got = a.tool(&session, "contact_status", json!({})).await.unwrap();
        let line = got.lines().last().unwrap_or_default();
        assert_eq!(line, format!("Orchestrate in this repository: {want}"));
    };
    let switch = |on: bool| {
        let body = json!({ "cwd": a.work.path(), "on": on });
        a.ok("WorkService/SetOrchestration", body)
    };
    let control = |to: &str| {
        let body = json!({ "cwd": a.work.path(), "control": to });
        a.ok("WorkService/SetWorkControl", body)
    };
    says("off").await;
    switch(true).await;
    says("on").await;
    for stop in ["WORK_CONTROL_STOPPED", "WORK_CONTROL_STOPPING"] {
        control(stop).await;
        says("on, but it does nothing until the reader starts the work queue again").await;
        control("WORK_CONTROL_STARTED").await;
        says("on").await;
    }
    switch(false).await;
    says("off").await;
}

/// 28e7c740: the point of contact that answers everything decides a waiting proposal in the reader's place, recorded
/// as its own decision. With the toggle off, or from another session, it's refused. (A goal's setup is never its to
/// decide: the_contact_cannot_decide_a_goals_setup.)
#[tokio::test]
async fn the_point_of_contact_decides_a_waiting_proposal_only_when_it_answers_everything() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let contact = start_repo(&a, "claude", a.work.path()).await;
    let set = |decides: bool| {
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": decides } } }),
        )
    };
    let decide_as = |who: String, args: Value| {
        let (socket, token) = (a.socket(), a.token());
        async move { mcp(&socket, &token, &who, "decide", args).await }
    };
    set(false).await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    let approve = json!({ "session": plan, "card": card_of(&a, &plan).await, "decision": "approve", "feedback": "Each step has its verify." });
    let refused = decide_as(contact.clone(), approve.clone()).await;
    assert!(refused.contains("Only the point of contact"), "{refused}");
    let read = |who: String| {
        let (socket, token, plan) = (a.socket(), a.token(), plan.clone());
        async move {
            mcp(
                &socket,
                &token,
                &who,
                "inbox_read",
                json!({ "proposal": plan }),
            )
            .await
        }
    };
    // Reading is open to any session of the repository, so it can advise the reader; deciding stays refused.
    let got = read(contact.clone()).await;
    assert!(
        got.starts_with(&format!("draft proposal from session {plan}")),
        "{got}"
    );

    set(true).await;
    // The repository's listing names the plan session's proposal at once, though that session runs in the goal's
    // worktree (ANVIL-367).
    let listed = mcp(&a.socket(), &a.token(), &contact, "inbox_read", json!({})).await;
    assert!(listed.contains(&format!("session {plan})")), "{listed}");
    // Approved with a comment, as a contact explains its decisions: still approved, not a request for changes.
    let got = decide_as(contact.clone(), approve).await;
    assert!(got.starts_with("decided"), "{got}");
    let reply = call.await.unwrap();
    assert!(reply.starts_with("approved"), "{reply}");
    assert_eq!(
        last_actor(&a, &goal, "decided").await,
        ("session".to_owned(), contact.clone())
    );
}

/// Overnight, with nobody at the goal page: the point of contact that answers everything approves a group's plan as
/// the reader would. The work session that planned it builds the approved steps, and the ledger names the contact as
/// the decider.
#[tokio::test]
async fn the_point_of_contact_approves_a_groups_plan_and_the_group_is_built_from_it() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let contact = start_repo(&a, "claude", a.work.path()).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    let got = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({ "session": plan, "card": card_of(&a, &plan).await, "decision": "approve" }),
    )
    .await;
    assert!(got.starts_with("decided"), "{got}");
    let reply = call.await.unwrap();
    assert!(reply.starts_with("approved"), "{reply}");
    assert_eq!(
        last_actor(&a, &goal, "decided").await,
        ("session".to_owned(), contact.clone())
    );
    let g = group(&get_goal(&a, &goal).await, 1);
    let act = g["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(act, plan, "the session that planned it builds it: {g}");
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = mcp(
        &a.socket(),
        &a.token(),
        &act,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
}

/// The goal page's "Waits on" tag comes from the server, by goal_status's rule: a thread a goal session asked in holds
/// the goal until someone else answers, and the session's closing thank-you doesn't hold it again.
#[tokio::test]
async fn the_goal_page_waits_on_a_thread_only_until_someone_answers() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    let send = |args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move { mcp(&socket, &token, &session, "inbox_send", args).await }
    };
    send(json!({ "subject": "Which rule?", "body": "Which rule should hold?" })).await;
    let inbox = inbox_until(&a, |i| {
        i["threads"].as_array().is_some_and(|t| !t.is_empty())
    })
    .await;
    let thread = inbox["threads"][0]["id"].as_str().unwrap().to_owned();
    let waits = |g: &Value| g["waitsOnThread"].as_str().unwrap_or_default().to_owned();
    assert_eq!(waits(&get_goal(&a, &goal).await), thread);
    // While the point of contact answers everything, it isn't the reader's: the row and the tag both leave it out.
    let contact = async |decides: bool| {
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": decides } } }),
        )
        .await;
    };
    contact(true).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(waits(&got), "");
    assert!(
        !got["goal"]["phases"].to_string().contains("Which rule?"),
        "{got}"
    );
    contact(false).await;
    assert_eq!(waits(&get_goal(&a, &goal).await), thread);

    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "Answered = released." }),
    )
    .await;
    send(json!({ "thread": thread, "body": "Thanks." })).await;
    inbox_until(&a, |i| {
        i["threads"][0]["messages"]
            .as_array()
            .is_some_and(|m| m.len() == 3)
    })
    .await;
    assert_eq!(waits(&get_goal(&a, &goal).await), "");
}

/// A propose_* call open across a restart (here its connection drops, as a restart drops it) is kept: made again with
/// the same content it reattaches to the stored proposal, not a second one, and once decided, made again it returns
/// that decision at once.
#[tokio::test]
async fn a_proposal_made_again_after_a_restart_reattaches_and_returns_its_decision() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;
    let stages = || {
        let a = &a;
        let goal = goal.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM goal_stages WHERE goal_id = ? AND stage = 'facts'",
            )
            .bind(goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap()
        }
    };
    let lost = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    let first = waiting(&a, &session, "facts").await;
    lost.abort();
    proposals_until(&a.base, |p| {
        p.iter().all(|p| p["sessionId"] != session.as_str())
    })
    .await;

    let again = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    let second = waiting(&a, &session, "facts").await;
    assert_eq!(second["n"], first["n"], "the same proposal, put up again");
    assert_eq!(stages().await, 1);
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    let got = again.await.unwrap();
    assert!(got.starts_with("accepted"), "{got}");

    // Its answer lost too: made again, the decision comes back at once.
    let got = a
        .tool(&session, "propose_facts", json!({ "facts": facts() }))
        .await
        .unwrap();
    assert!(got.starts_with("accepted"), "{got}");
    assert_eq!(stages().await, 1);
}

/// ANVIL-485: facts accepted with a remark end the facts stage. The session gets both, and what to do with the remark.
#[tokio::test]
async fn facts_accepted_with_feedback_carry_it_to_the_plan() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(
        &a,
        &session,
        "DECISION_APPROVE_WITH_FEEDBACK",
        "Fact 2: keep the bar thin.",
        accepted(),
    )
    .await;
    let got = f.await.unwrap();
    assert!(got.starts_with("accepted"), "{got}");
    assert!(
        got.contains("- 2: The reader sees a progress bar."),
        "{got}"
    );
    assert!(
        got.contains("follow them in the plan, and never change an accepted fact's wording")
            && got.ends_with("Fact 2: keep the bar thin."),
        "{got}"
    );

    // Its answer lost, the same call gets both again.
    let again = a
        .tool(&session, "propose_facts", json!({ "facts": facts() }))
        .await
        .unwrap();
    assert_eq!(again, got);

    // Kept with the facts in the goal's history, and the plan is next.
    let page = get_goal(&a, &goal).await;
    let stages = page["stages"].as_array().unwrap();
    let stage = stages.iter().find(|s| s["stage"] == "facts").unwrap();
    assert!(
        stage["markdown"]
            .as_str()
            .unwrap()
            .contains("Fact 2: keep the bar thin."),
        "{stage}"
    );
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
}

/// Fact 5 (goal "Queued goals: interview and facts ahead"): facts proposed again wait for their decision before the
/// plan can be proposed.
#[tokio::test]
async fn a_plan_waits_while_re_proposed_facts_wait() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let (_, session) = start_setup(&a, &issue).await;
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));

    // Changed: the same facts again would reattach to their decision.
    let changed = json!([
        { "id": "1", "text": "The Changes tab scrolls smoothly.", "automated": true, "test": "checked by hand" },
        { "id": "2", "text": "The reader sees a progress bar.", "automated": false, "test": "checked by hand" }
    ]);
    let again = a.tool(&session, "propose_facts", json!({ "facts": changed }));
    waiting(&a, &session, "facts").await;
    let refused = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "propose_plan",
        json!({ "markdown": PLAN }),
    )
    .await;
    assert!(refused.contains("facts"), "{refused}");
    assert!(refused.contains("wait"), "{refused}");
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    assert!(again.await.unwrap().starts_with("accepted"));
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    p.await.unwrap();
}

/// `timings` names each stage of a goal's work, its counts, every proposal with who decided it, and its sessions: a
/// setup with one facts revision, a group whose plan is denied once, whose step fails its verify once and has its
/// verify corrected by the point of contact, and a review with one important finding.
#[tokio::test]
async fn a_groups_stages_counts_proposals_and_sessions_are_timed() {
    let a = setup().await;
    let (forge, shared) = support::start().await;
    shared.lock().unwrap().green = true;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, setup_session) = start_setup(&a, &issue).await;
    let f = a.tool(&setup_session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &setup_session, "facts").await;
    decide(&a, &setup_session, "DECISION_DENY", "Sharper.", Value::Null).await;
    let got = f.await.unwrap();
    assert!(got.starts_with("revise"), "{got}");
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;
    set_aside(&a, &setup_session).await;
    let bare = a.dir.path().join("origin.git");
    let url = format!("{forge}/rh/anvil.git");
    git(a.work.path(), &["remote", "set-url", "origin", &url]);
    git(
        a.work.path(),
        &["config", &format!("url.{}.insteadOf", bare.display()), &url],
    );
    let contact = start_repo(&a, "claude", a.work.path()).await;

    // The group's plan: denied by the reader, proposed again and approved.
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    decide(&a, &plan, "DECISION_DENY", "Again.", Value::Null).await;
    let got = call.await.unwrap();
    assert!(got.starts_with("denied"), "{got}");
    let session = approve_group_plan(&a, &goal, 1, &plan, &markdown).await;
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };

    // Step 1.1 fails its verify, then the contact approves a corrected one.
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("failed"), "{r}");
    let correcting = tokio::spawn(tool(
        "correct_verify",
        json!({ "step": "1.1", "verify": "test -s a.txt", "reason": "Not empty." }),
    ));
    waiting(&a, &session, "verify").await;
    let got = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({ "session": session, "card": card_of(&a, &session).await, "decision": "approve" }),
    )
    .await;
    assert!(got.starts_with("decided"), "{got}");
    let got = correcting.await.unwrap();
    assert!(got.starts_with("approved"), "{got}");

    // One finish round: a review with one important finding, and CI.
    a.review_reply(FINDING);
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.contains("a.txt loses its first value."), "{r}");

    let t: Value = serde_json::from_str(&tool("timings", json!({ "id": issue })).await).unwrap();
    let g = &t["goals"][0];
    assert_eq!(g["goal"], goal.as_str(), "{t}");
    let ms = |v: &Value, k: &str| v[k].as_i64().unwrap_or_else(|| panic!("{k} in {v}"));

    // Setup: the facts waited twice (denied, then approved), then the plan.
    let setup: Vec<&str> = g["setup"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["stage"].as_str().unwrap())
        .collect();
    assert_eq!(setup, ["facts", "plan"], "{g}");
    assert_eq!(g["setup"][0]["waits"].as_array().unwrap().len(), 2, "{g}");
    for s in g["setup"].as_array().unwrap() {
        assert!(ms(s, "ended_ms") >= ms(s, "started_ms"), "{s}");
    }

    // Proposals, each decided after it was proposed, and by whom.
    let proposals: Vec<(String, String, String)> = g["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            assert!(ms(p, "decided_ms") >= ms(p, "proposed_ms"), "{p}");
            (
                p["kind"].as_str().unwrap().to_owned(),
                p["decision"].as_str().unwrap().to_owned(),
                p["decided_by"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let has = |kind: &str, decision: &str, by: &str| {
        proposals
            .iter()
            .filter(|p| (p.0.as_str(), p.1.as_str(), p.2.as_str()) == (kind, decision, by))
            .count()
    };
    assert_eq!(has("facts", "denied", "reader"), 1, "{proposals:?}");
    assert_eq!(has("facts", "approved", "reader"), 1, "{proposals:?}");
    assert_eq!(has("plan", "approved", "reader"), 1, "{proposals:?}");
    assert_eq!(has("draft", "denied", "reader"), 1, "{proposals:?}");
    assert_eq!(has("draft", "approved", "reader"), 1, "{proposals:?}");
    assert_eq!(has("verify", "approved", "contact"), 1, "{proposals:?}");

    // Group 1's stages and counts.
    let one = g["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["n"] == 1)
        .unwrap();
    let stages: Vec<&str> = one["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            assert!(ms(s, "ended_ms") >= ms(s, "started_ms"), "{s}");
            s["stage"].as_str().unwrap()
        })
        .collect();
    for k in ["group_plan", "build", "review"] {
        assert!(stages.contains(&k), "{k} in {stages:?}");
    }
    let c = &one["counts"];
    assert_eq!(c["plan_denials"], 1, "{c}");
    assert_eq!(c["failed_verifies"], json!({ "1.1": 1 }), "{c}");
    assert_eq!(c["verify_corrections"], 1, "{c}");
    assert_eq!(
        c["findings"],
        json!({ "important": 1, "nit": 0, "pre_existing": 0 }),
        "{c}"
    );

    // Every session of the goal, with its start and end: the setup's has ended, the work session that plans and builds
    // the group still runs.
    let purposes: Vec<&str> = g["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            assert!(ms(s, "started_ms") > 0, "{s}");
            if s["id"] == setup_session.as_str() {
                assert!(ms(s, "ended_ms") >= ms(s, "started_ms"), "{s}");
            }
            if s["id"] == session.as_str() {
                assert_eq!(ms(s, "ended_ms"), 0, "{s}");
            }
            s["purpose"].as_str().unwrap()
        })
        .collect();
    for p in ["work", "review"] {
        assert!(purposes.contains(&p), "{p} in {purposes:?}");
    }
}

/// GetGoal carries the setup's stages, each group's stages and counts, and every proposal with who decided it: what the
/// goal page draws its stage bars from.
#[tokio::test]
async fn get_goal_carries_each_groups_and_the_setups_stages() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, setup_session) = start_setup(&a, &issue).await;
    let f = a.tool(&setup_session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &setup_session, "facts").await;
    decide(&a, &setup_session, "DECISION_DENY", "Sharper.", Value::Null).await;
    assert!(f.await.unwrap().starts_with("revise"));
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;
    set_aside(&a, &setup_session).await;

    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    decide(&a, &plan, "DECISION_DENY", "Again.", Value::Null).await;
    assert!(call.await.unwrap().starts_with("denied"));
    let session = approve_group_plan(&a, &goal, 1, &plan, &markdown).await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("failed"), "{r}");

    let got = get_goal(&a, &goal).await;
    let ms = |v: &Value, k: &str| v[k].as_str().map_or(0, |v| v.parse::<i64>().unwrap());
    let states = |stats: &Value| -> Vec<String> {
        stats["timeline"]
            .as_array()
            .unwrap_or(&vec![])
            .iter()
            .map(|t| t["state"].as_str().unwrap().to_owned())
            .collect()
    };
    let setup = &got["setupStats"];
    assert_eq!(states(setup), ["facts", "plan"], "{got}");
    for t in setup["timeline"].as_array().unwrap() {
        assert!(ms(t, "endedMs") >= ms(t, "startedMs"), "{t}");
    }
    let one = group(&got, 1);
    assert_eq!(states(&one["stats"]), ["group_plan", "build"], "{one}");
    assert!(
        !one["stats"]["totals"].as_array().unwrap().is_empty(),
        "{one}"
    );
    assert_eq!(one["counts"]["planDenials"], 1, "{one}");
    assert_eq!(one["counts"]["failedVerifies"], 1, "{one}");
    let proposals = got["proposals"].as_array().unwrap();
    let has = |kind: &str, group: i64| {
        proposals.iter().any(|p| {
            p["kind"] == kind
                && p["groupN"].as_i64().unwrap_or(0) == group
                && p["decision"] == "denied"
                && p["decidedBy"] == "reader"
        })
    };
    assert!(has("draft", 1), "{proposals:?}");
    assert!(has("facts", 0), "{proposals:?}");
}

/// A fake `scripts/in-container.sh` in `checkout` (the main one: Anvil never runs a worktree's): notes that it ran, then runs its command here. `exit 3` instead stands for
/// the real wrapper with Docker down.
pub(crate) fn fake_container(checkout: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let wrapper = checkout.join("scripts/in-container.sh");
    std::fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    std::fs::write(&wrapper, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Alive, not a zombie: in CI's container PID 1 never reaps a killed process.
fn running_pid(pid: &str) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    !out.is_empty() && !out.starts_with('Z')
}

#[tokio::test]
async fn run_tests_runs_only_through_the_worktrees_container_and_the_reader_can_stop_it() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let run = |cmd: &str| a.tool(&session, "run_tests", json!({ "command": cmd }));

    // No wrapper: refused, and nothing runs here.
    let r = run("touch ran").await.unwrap();
    assert!(r.contains("no scripts/in-container.sh"), "{r}");
    assert!(!wt.join("ran").exists());

    // Through the wrapper: its output comes back, passed or failed.
    fake_container(
        a.work.path(),
        "printf '%s\\n' \"$@\" > wrapped\nexec \"$@\"",
    );
    let r = run("echo out-$((1 + 1)) && touch ran").await.unwrap();
    assert!(r.starts_with("passed") && r.contains("out-2"), "{r}");
    assert!(wt.join("ran").exists());
    let wrapped = std::fs::read_to_string(wt.join("wrapped")).unwrap();
    assert_eq!(wrapped, "bash\n-c\necho out-$((1 + 1)) && touch ran\n");
    let r = run("echo bad; exit 4").await.unwrap();
    assert!(r.starts_with("failed") && r.contains("bad"), "{r}");

    // One at a time, and the reader's Stop ends it with what it started.
    let call = run("sleep 600 & echo $! > pid; wait");
    session_until(&a.base, &session, |s| s["finishing"] == "tests").await;
    let r = run("true").await.unwrap();
    assert!(r.contains("busy"), "{r}");
    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("Stop ends the call at once")
        .unwrap();
    assert!(r.contains("Stopped by the reader"), "{r}");
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
    let pid = std::fs::read_to_string(wt.join("pid")).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !running_pid(pid.trim()),
        "the stopped run's sleep is still running"
    );
    let r = run("echo again").await.unwrap();
    assert!(r.starts_with("passed") && r.contains("again"), "{r}");
}

/// A tool call's request, always with the id `cancel_call` cancels.
fn call_body(name: &str, args: Value, progress: bool) -> Value {
    let mut meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                           "io.modelcontextprotocol/clientCapabilities": {} });
    if progress {
        meta["progressToken"] = json!("p-1");
    }
    json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": { "name": name, "arguments": args, "_meta": meta } })
}

/// A tool call whose relay the test holds, as a CLI does: it can cancel the call, or drop the connection.
async fn open_call(
    a: &Anvil,
    session: &str,
    name: &str,
    args: Value,
    progress: bool,
) -> (tokio::process::Child, tokio::process::ChildStdin) {
    let body = call_body(name, args, progress);
    let (child, stdin, _) = support::mcp_relay_open(&a.socket(), &a.token(), session, &body).await;
    (child, stdin)
}

async fn cancel_call(stdin: &mut tokio::process::ChildStdin) {
    use tokio::io::AsyncWriteExt;
    let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
        "params": { "requestId": 7, "reason": "Aborted" } });
    stdin
        .write_all(format!("{cancel}\n").as_bytes())
        .await
        .unwrap();
}

/// A session that cancels its own run_tests ends the run, as the reader's Stop does, whether or not its client asked
/// for progress.
#[tokio::test]
async fn cancelling_run_tests_stops_the_run_and_frees_the_group() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    fake_container(a.work.path(), "exec \"$@\"");
    for progress in [true, false] {
        std::fs::remove_file(wt.join("pid")).ok();
        let args = json!({ "command": "sleep 600 & echo $! > pid.part; mv pid.part pid; wait" });
        let (_child, mut stdin) = open_call(&a, &session, "run_tests", args, progress).await;
        let started = async {
            while !wt.join("pid").exists() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), started)
            .await
            .expect("the run never started");
        session_until(&a.base, &session, |s| s["finishing"] == "tests").await;
        cancel_call(&mut stdin).await;
        session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
        let pid = std::fs::read_to_string(wt.join("pid")).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !running_pid(pid.trim()),
            "the cancelled run's sleep is still running (progress: {progress})"
        );
        let r = a
            .tool(&session, "run_tests", json!({ "command": "echo again" }))
            .await
            .unwrap();
        assert!(r.starts_with("passed") && r.contains("again"), "{r}");
    }
}

/// MCP lets a client use an id again once its request is over: an earlier cancel of that id ends no later run.
#[tokio::test]
async fn a_run_that_reuses_a_cancelled_calls_id_is_not_cancelled() {
    use tokio::io::AsyncWriteExt;
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    fake_container(a.work.path(), "exec \"$@\"");
    let args = json!({ "command": "sleep 600" });
    let (_child, mut stdin) = open_call(&a, &session, "run_tests", args, true).await;
    session_until(&a.base, &session, |s| s["finishing"] == "tests").await;
    cancel_call(&mut stdin).await;
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
    let again = call_body(
        "run_tests",
        json!({ "command": "sleep 1; touch ran" }),
        true,
    );
    stdin
        .write_all(format!("{again}\n").as_bytes())
        .await
        .unwrap();
    let ran = async {
        while !wt.join("ran").exists() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), ran)
        .await
        .expect("the earlier cancel ended the later run");
}

/// finish_group runs on when its call is cancelled: the review still ends it, and the group closes.
#[tokio::test]
async fn a_cancelled_finish_group_still_finishes() {
    let a = setup().await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let args = json!({ "notes": "" });
    let (_child, mut stdin) = open_call(&a, &session, "finish_group", args, true).await;
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;
    cancel_call(&mut stdin).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let s = session_until(&a.base, &session, |_| true).await;
    assert_eq!(s["finishing"], "review", "{s}");
    a.answer_review(0, CLEAN).await;
    let closed = async {
        while group(&get_goal(&a, &goal).await, 1)["state"] == "running" {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), closed)
        .await
        .expect("the cancelled finish_group never closed its group");
}

/// A connection that goes away is not a cancel. The run outlasts the 5 s after which rmcp gives up on a closed
/// connection's calls and cancels their tokens.
#[tokio::test]
async fn a_dropped_connection_leaves_run_tests_running() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    fake_container(a.work.path(), "exec \"$@\"");
    let args = json!({ "command": "sleep 9; touch ran" });
    let (mut child, _stdin) = open_call(&a, &session, "run_tests", args, true).await;
    session_until(&a.base, &session, |s| s["finishing"] == "tests").await;
    child.kill().await.unwrap();
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
    assert!(wt.join("ran").exists(), "the run ended with its connection");
}

/// A session can write its worktree, so an edited or deleted wrapper there changes nothing: a verify and run_tests go
/// through the main checkout's.
#[tokio::test]
async fn a_session_cannot_swap_the_container_wrapper() {
    let a = setup().await;
    let (goal, _) = ready_with(&a, &GROUPS.replace("`test -f a.txt`", "`false`")).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    fake_container(a.work.path(), "echo contained; exec \"$@\"");
    fake_container(&wt, "touch swapped; exec \"$@\"");
    for deleted in [false, true] {
        if deleted {
            std::fs::remove_file(wt.join("scripts/in-container.sh")).unwrap();
        }
        for (tool, args) in [
            ("complete_step", json!({ "id": "1.1" })),
            ("run_tests", json!({ "command": "false" })),
        ] {
            let r = a.tool(&session, tool, args).await.unwrap();
            assert!(
                r.starts_with("failed") && r.contains("contained"),
                "{tool}, deleted {deleted}: {r}"
            );
        }
    }
    assert!(!wt.join("swapped").exists(), "the worktree's wrapper ran");
}

/// Docker down, or the Mac's disk nearly full: the wrapper exits 3 before act runs. A verify and run_tests fail at once with its message, nothing runs
/// here, and the reader hears of it once per outage.
#[tokio::test]
async fn with_docker_down_verify_and_run_tests_fail_at_once_and_the_inbox_hears_once() {
    let a = setup().await;
    let (goal, _) = ready_with(
        &a,
        &GROUPS.replace("`test -f a.txt`", "`touch ran-on-host`"),
    )
    .await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let down = "scripts/in-container.sh: Docker is not running: start it (colima start)";
    fake_container(a.work.path(), &format!("echo '{down}' >&2\nexit 3"));
    let subject = "Tests can't run: their container could not start";
    let notices = |i: &Value| {
        i["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["subject"] == subject)
            .count()
    };

    let started = std::time::Instant::now();
    let r = a
        .tool(&session, "complete_step", json!({ "id": "1.1" }))
        .await
        .unwrap();
    assert!(r.starts_with("failed") && r.contains(down), "{r}");
    let r = a
        .tool(
            &session,
            "run_tests",
            json!({ "command": "touch ran-on-host" }),
        )
        .await
        .unwrap();
    assert!(r.starts_with("failed") && r.contains(down), "{r}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(!wt.join("ran-on-host").exists(), "a test ran on the host");
    inbox_until(&a, |i| notices(i) > 0).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(notices(&inbox), 1, "{inbox}");

    // Docker back: the next run reaches the container, and the next outage is told again.
    fake_container(a.work.path(), "exec \"$@\"");
    let r = a
        .tool(&session, "run_tests", json!({ "command": "true" }))
        .await
        .unwrap();
    assert!(r.starts_with("passed"), "{r}");
    // This one is the Mac's full disk: the notice quotes the wrapper's cause and never blames Docker.
    let full = "scripts/in-container.sh: only 5 GB free on this Mac";
    fake_container(a.work.path(), &format!("echo '{full}' >&2\nexit 3"));
    let r = a
        .tool(&session, "run_tests", json!({ "command": "true" }))
        .await
        .unwrap();
    assert!(r.starts_with("failed"), "{r}");
    let inbox = inbox_until(&a, |i| notices(i) == 2).await;
    let notice = inbox["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Value::to_string)
        .find(|t| t.contains(full))
        .expect("a notice quoting the full disk");
    assert!(!notice.contains("Docker"), "{notice}");

    // Still no container: less free space is the same cause, told once; Docker going down is a new one, told at once.
    for said in ["scripts/in-container.sh: only 4 GB free on this Mac", down] {
        fake_container(a.work.path(), &format!("echo '{said}' >&2\nexit 3"));
        let r = a
            .tool(&session, "run_tests", json!({ "command": "true" }))
            .await
            .unwrap();
        assert!(r.starts_with("failed") && r.contains(said), "{r}");
    }
    inbox_until(&a, |i| notices(i) >= 3).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(notices(&inbox), 3, "{inbox}");
}

/// goal_create takes the issue by its Anvil key, as every issue tool does.
#[tokio::test]
async fn goal_create_takes_the_issues_anvil_key() {
    let a = setup().await;
    repository(&a);
    let (status, p) = call(
        &a.base,
        "IssueService/CreateProject",
        json!({ "name": "Anvil", "prefix": "ANVI" }),
    )
    .await;
    assert_eq!(status, 200, "{p}");
    let (status, r) = call(
        &a.base,
        "IssueService/LinkProjectRepo",
        json!({ "projectId": p["project"]["id"], "path": a.work.path() }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let issue = issue(&a, true).await;
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": issue })).await;
    let key = got["issue"]["key"].as_str().unwrap().to_lowercase();
    assert!(key.starts_with("anvi-"), "{got}");
    let repo = start(&a, a.work.path(), "repo").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "goal_create",
        json!({ "issue": key }),
    )
    .await;
    created(&r);
}

/// A goal row with `issue_id` and `lane_id` as given.
async fn insert_owned(
    pool: &sqlx::SqlitePool,
    id: &str,
    issue: Option<&str>,
    lane: Option<i64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO goals (id, issue_id, lane_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES (?, ?, ?, ?, 't', '/r', 'claude', 'setup', 0, 0)",
    )
    .bind(id)
    .bind(issue)
    .bind(lane)
    .bind(id)
    .execute(pool)
    .await
    .map(drop)
}

#[tokio::test]
async fn goal_owner_check_refuses_neither_and_both() {
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("a.db"))
        .await
        .unwrap();
    let neither = insert_owned(&pool, "n", None, None).await.unwrap_err();
    assert!(neither.to_string().contains("CHECK"), "{neither}");
    let both = insert_owned(&pool, "b", Some("i"), Some(1))
        .await
        .unwrap_err();
    assert!(both.to_string().contains("CHECK"), "{both}");
    insert_owned(&pool, "i", Some("i"), None).await.unwrap();
    insert_owned(&pool, "l", None, Some(1)).await.unwrap();
}

/// Only a goal's work session rests, wakes or ends with its goal: a repository session that drives one runs on, idle past
/// the rest's minute once the PR is described, and after the PR merged.
#[tokio::test]
async fn a_repository_session_driving_a_goal_never_rests_or_ends_with_it() {
    use std::sync::atomic::Ordering;
    let real = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    let (a, at) = setup_at(real()).await;
    printing_cli(&a).await;
    let (goal, shared, wt, work) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &work).await;
    write_description(&a, &work).await;
    let repo = start(&a, a.work.path(), "repo").await;
    for sql in [
        "UPDATE goals SET session_id = ? WHERE id = ?",
        "UPDATE goal_groups SET session_id = ? WHERE goal_id = ?",
    ] {
        sqlx::query(sql)
            .bind(&repo)
            .bind(&goal)
            .execute(&a.pool().await)
            .await
            .unwrap();
    }
    let runs = |s: &Value| s["state"] == "running" && s["running"] == true;
    session_until(&a.base, &repo, runs).await;
    at.store(real() + 70_000, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let s = session_until(&a.base, &repo, |_| true).await;
    assert!(runs(&s), "idle past the minute: {s}");

    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    let got = goal_finished(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    for _ in 0..100 {
        if !wt.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!wt.exists(), "the goal's worktree went");
    // An end shows in the list within its 2 s round.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let s = session_until(&a.base, &repo, |_| true).await;
    assert!(runs(&s), "after the merge: {s}");
}

/// A database at `db` with every migration before `upto` run.
async fn migrated_before(db: &Path, upto: &str) -> sqlx::SqlitePool {
    let dir = tempfile::tempdir().unwrap();
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for e in std::fs::read_dir(&all).unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".sql") && name.as_str() < upto {
            std::fs::copy(all.join(&name), dir.path().join(&name)).unwrap();
        }
    }
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(db)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::migrate::Migrator::new(dir.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    pool
}

/// ANVIL-365 fact 20: the update ends every goal set up or being built the old way, as End goal does, with one inbox
/// note each. A done goal keeps its history, and one that only waits for its PR stays ready: the merge makes it done.
#[tokio::test]
async fn the_migration_ends_old_flow_goals_in_flight() {
    let (dir, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let cwd = work.path().display().to_string();
    let db = dir.path().join("anvil.db");
    let pool = migrated_before(&db, "0078").await;
    let mut seed: Vec<String> = vec![];
    let rows = vec![
        "INSERT INTO goal_groups (goal_id, n, title, state, branch, worktree, session_id, plan_session_id, pr_url, \
         pr_number, done_by) VALUES \
         ('built', 1, 'One', 'closed', 'b-1', '/w/1', 's-old', '', '', NULL, ''), \
         ('built', 2, 'Two', 'running', 'b-1', '/w/1', 's-group', 's-plan', '', NULL, ''), \
         ('built', 3, 'Three', 'not_started', '', '', NULL, '', '', NULL, ''), \
         ('merging', 1, 'One', 'closed', 'b-2', '', 's-merging', '', 'http://forge.test/rh/anvil/pulls/5', 5, ''), \
         ('done', 1, 'One', 'done', 'b-3', '', NULL, '', 'http://forge.test/rh/anvil/pulls/4', 4, 'merge')"
            .to_owned(),
        "INSERT INTO goal_steps (goal_id, group_n, id, text, done_ms, output) VALUES \
         ('built', 2, '2.1', 'Do', NULL, ''), ('done', 1, '1.1', 'Did', 5, 'ok')"
            .into(),
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES \
         ('done', 'plan', 1, '# The plan', '{\"decision\":\"approved\"}', 3), \
         ('setup', 'council', 1, '', '{\"council\":\"s-council\"}', 3)"
            .into(),
        "INSERT INTO review_sessions (session_id, goal_id, n, base, head, started_ms) \
         VALUES ('s-review', 'built', 2, 'a', 'b', 1)"
            .into(),
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES \
         (1, 'reader', '', 'issue', 'i-setup', 'state', '{}', '{\"state\":\"in_progress\",\"goal\":\"setup\"}'), \
         (2, 'reader', '', 'goal', 'done', 'progress', '{}', '{\"progress\":\"ready\"}'), \
         (9, 'system', 'forgejo', 'goal', 'done', 'progress', '{}', '{\"progress\":\"done\"}')"
            .into(),
    ];
    for (goal, progress, session) in [
        ("setup", "setup", "s-setup"),
        ("facts", "facts_accepted", "s-repo"),
        ("built", "ready", "s-old"),
        ("merging", "ready", "s-old"),
        ("done", "done", ""),
        ("one", "", ""),
    ] {
        seed.push(format!(
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms, ready) \
             VALUES ('i-{goal}', '{cwd}', '', 'claude', 'About {goal}', 'x', 'saved', 'in_progress', 0, 0, 1)"
        ));
        if !progress.is_empty() {
            seed.push(format!(
                "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
                 VALUES ('{goal}', 'i-{goal}', '{session}', '{goal}', 'About {goal}', '{cwd}', 'claude', '{progress}', 1, 2)"
            ));
        }
    }
    seed.extend(rows);
    for (id, purpose, state) in [
        ("s-setup", "setup", "running"),
        ("s-council", "council", "running"),
        ("s-repo", "repo", "paused"),
        ("s-old", "group", "closed"),
        ("s-group", "group", "crashing"),
        ("s-plan", "plan", "paused"),
        ("s-review", "review", "running"),
        ("s-merging", "group", "paused"),
        ("s-describe", "describe", "running"),
    ] {
        seed.push(format!(
            "INSERT INTO terminals (id, kind, cwd, argv, started_ms, purpose, state) \
             VALUES ('{id}', 'claude', '{cwd}', '[]', 1, '{purpose}', '{state}')"
        ));
    }
    for (n, (issue, state, goal, one_shot)) in [
        ("built", "running", "built", 0),
        ("setup", "queued", "", 0),
        ("one", "queued", "", 1),
        ("merging", "running", "merging", 0),
    ]
    .into_iter()
    .enumerate()
    {
        seed.push(format!(
            "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms, one_shot) \
             VALUES ('i-{issue}', '{cwd}', {n}, '{state}', '{goal}', 0, {one_shot})"
        ));
    }
    for sql in seed {
        sqlx::query(&sql).execute(&pool).await.unwrap();
    }
    // A done goal's rows, each as one line.
    let done_rows = async |pool: &sqlx::SqlitePool| -> Vec<String> {
        sqlx::query_scalar(
            "SELECT json_array(progress, ended_reason, updated_ms, title) FROM goals WHERE id = 'done' \
             UNION ALL SELECT json_array(n, title, state, branch, pr_url, done_by) FROM goal_groups WHERE goal_id = 'done' \
             UNION ALL SELECT json_array(id, text, done_ms, output) FROM goal_steps WHERE goal_id = 'done' \
             UNION ALL SELECT json_array(stage, n, markdown, json) FROM goal_stages WHERE goal_id = 'done' \
             UNION ALL SELECT json_array(id, action, to_json) FROM events WHERE subject_id = 'done'",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    };
    let before = done_rows(&pool).await;
    assert_eq!(before.len(), 6, "{before:?}");
    pool.close().await;

    let pool = anvil_server::open_db(&db).await.unwrap();
    assert_eq!(done_rows(&pool).await, before);
    let pairs = async |sql: &'static str| -> Vec<(String, String)> {
        sqlx::query_as(sql).fetch_all(&pool).await.unwrap()
    };
    let own = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
        rows.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    };
    assert_eq!(
        pairs("SELECT id, progress FROM goals ORDER BY id").await,
        own(&[
            ("built", "ended"),
            ("done", "done"),
            ("facts", "ended"),
            ("merging", "ready"),
            ("setup", "ended")
        ])
    );
    assert_eq!(
        pairs("SELECT id, state FROM terminals ORDER BY id").await,
        own(&[
            ("s-council", "cancelled"),
            ("s-describe", "cancelled"),
            ("s-group", "cancelled"),
            ("s-merging", "paused"),
            ("s-old", "closed"),
            ("s-plan", "cancelled"),
            ("s-repo", "paused"),
            ("s-review", "cancelled"),
            ("s-setup", "cancelled"),
        ])
    );
    assert_eq!(
        pairs("SELECT issue_id, state FROM work_queue ORDER BY issue_id").await,
        own(&[
            ("i-built", "done"),
            ("i-merging", "running"),
            ("i-one", "queued"),
            ("i-setup", "done")
        ])
    );
    // Only the issue its setup took is open again.
    assert_eq!(
        pairs("SELECT id, state FROM issues WHERE state != 'in_progress'").await,
        own(&[("i-setup", "open")])
    );
    assert_eq!(
        pairs("SELECT goal_id || ' ' || n, state FROM goal_groups ORDER BY goal_id, n").await,
        own(&[
            ("built 1", "carried"),
            ("built 2", "carried"),
            ("built 3", "carried"),
            ("done 1", "done"),
            ("merging 1", "closed"),
        ])
    );
    let ends = pairs(
        "SELECT subject_id, actor || ' ' || actor_ref || ' ' || json_extract(from_json, '$.progress') FROM events \
         WHERE subject = 'goal' AND json_extract(to_json, '$.progress') = 'ended' ORDER BY subject_id",
    )
    .await;
    assert_eq!(
        ends,
        own(&[
            ("built", "system anvil ready"),
            ("facts", "system anvil facts_accepted"),
            ("setup", "system anvil setup")
        ])
    );
    let notes = pairs(
        "SELECT t.subject, m.body FROM inbox_threads t JOIN inbox_messages m ON m.thread_id = t.id ORDER BY t.subject",
    )
    .await;
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert_eq!(notes[0].0, "Goal ended by the update: About built");
    assert!(
        notes[0].1.contains("branch `b-1`, worktree `/w/1`")
            && notes.iter().all(|n| n.1.contains("Continue as new goal")),
        "{notes:?}"
    );
    pool.close().await;

    // Anvil on that database: each reads as it should, and the PR's merge finishes the goal that waited for it.
    let a = support::goals::setup_on(dir, work).await;
    let got = get_goal(&a, "built").await;
    assert!(
        got["goal"]["endedReason"]
            .as_str()
            .is_some_and(|r| r.contains("goal workflow changed")),
        "{got}"
    );
    let got = get_goal(&a, "done").await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    assert!(got.to_string().contains("# The plan"), "{got}");
    assert_eq!(group(&got, 1)["steps"][0]["output"], "ok", "{got}");
    assert_eq!(get_goal(&a, "merging").await["goal"]["progress"], "ready");
    repository(&a);
    let shared = on_forgejo(&a).await;
    let mut pr = support::pr(
        "http://forge.test",
        "rh/anvil",
        5,
        "me",
        "2026-12-08T00:00:00Z",
        "abc",
    );
    pr["merged"] = json!(true);
    shared.lock().unwrap().prs.push(pr);
    let got = goal_finished(&a, "merging").await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
}

/// A database migrated up to 0064 with an issue's goal and its children keeps every row and reference through 0065's
/// rebuild of `goals`, and the children still cascade from the rebuilt table.
#[tokio::test]
async fn goal_owner_rebuild_keeps_every_row_and_reference() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let pool = migrated_before(&db, "0065").await;
    for sql in [
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
         VALUES ('i', '/r', '', 'claude', 'Own', 'x', 'saved', 0, 0), ('c', '/r', '', 'claude', 'Covered', 'x', \
         'saved', 0, 0)",
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms, model) \
         VALUES ('g', 'i', 'own', 'Own', '/r', 'claude', 'done', 1, 2, 'm')",
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES ('g', 'plan', 1, '# P', '{}', 3)",
        "INSERT INTO goal_groups (goal_id, n, title) VALUES ('g', 1, 'One')",
        "INSERT INTO goal_steps (goal_id, group_n, id, text) VALUES ('g', 1, '1.1', 'Do')",
        "INSERT INTO goal_covers (goal_id, issue_id) VALUES ('g', 'c')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let pool = anvil_server::open_db(&db).await.unwrap();
    let goal: (
        String,
        Option<String>,
        Option<i64>,
        String,
        String,
        i64,
        i64,
        String,
    ) = sqlx::query_as(
        "SELECT id, issue_id, lane_id, slug, progress, created_ms, updated_ms, model FROM goals",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        goal,
        (
            "g".into(),
            Some("i".into()),
            None,
            "own".into(),
            "done".into(),
            1,
            2,
            "m".into()
        )
    );
    let count = |table: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(&format!(
                "SELECT COUNT(*) FROM {table} WHERE goal_id = 'g'"
            ))
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let children = ["goal_stages", "goal_groups", "goal_steps", "goal_covers"];
    for t in children {
        assert_eq!(count(t).await, 1, "{t} kept its row");
    }
    let broken: Vec<(String,)> = sqlx::query_as("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(broken.is_empty(), "{broken:?}");
    // The children reference the rebuilt table: deleting the goal cascades.
    sqlx::query("DELETE FROM goals WHERE id = 'g'")
        .execute(&pool)
        .await
        .unwrap();
    for t in children {
        assert_eq!(count(t).await, 0, "{t} cascaded");
    }
}

/// A lane in the test's repository, with `issues` in it in order; its id.
pub async fn lane_with(a: &Anvil, name: &str, issues: &[&str]) -> String {
    let r = a
        .ok(
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": name }),
        )
        .await;
    let lane = r["lane"]["id"].as_str().unwrap().to_owned();
    for id in issues {
        a.ok(
            "IssueService/SetIssueLane",
            json!({ "id": id, "laneId": lane, "priority": "" }),
        )
        .await;
    }
    lane
}

/// Three saved issues, titled and described apart, oldest first.
pub async fn three_issues(a: &Anvil) -> Vec<String> {
    let pool = a.pool().await;
    let mut ids = vec![];
    for n in 1..=3 {
        let id = issue(a, true).await;
        sqlx::query("UPDATE issues SET title = ?, body = ? WHERE id = ?")
            .bind(format!("Lane issue {n}"))
            .bind(format!("Body of issue {n}."))
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
        ids.push(id);
    }
    ids
}

#[tokio::test]
async fn lane_goal_setup_prompt_holds_the_lane_and_marks_issues_running_separately() {
    let a = setup().await;
    let ids = three_issues(&a).await;
    let lane = lane_with(
        &a,
        "Faster reviews",
        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;
    a.ok(
        "IssueService/SetLaneGoal",
        json!({ "id": lane, "goal": "Reviews take a minute, not ten." }),
    )
    .await;
    // The second issue has a goal of its own, set up before the lane's.
    let (own, _) = start_setup(&a, &ids[1]).await;
    let before = [
        issue_state(&a, &ids[0]).await,
        issue_state(&a, &ids[2]).await,
    ];

    let r = a
        .ok(
            "GoalService/StartLaneSetup",
            json!({ "laneId": lane, "kind": "claude" }),
        )
        .await;
    assert_eq!(r["goal"]["laneId"].as_str(), Some(lane.as_str()), "{r}");
    assert_eq!(r["goal"]["issueId"].as_str().unwrap_or_default(), "");
    let session = r["sessionId"].as_str().unwrap();
    let s = session_until(&a.base, session, |s| s["prompt"].as_str().is_some()).await;
    let prompt = s["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Use the goal-setup skill. Set up a goal for the lane"),
        "{prompt}"
    );
    for want in [
        "# Lane: Faster reviews",
        "Reviews take a minute, not ten.",
        "Body of issue 1.",
        "Body of issue 3.",
        &format!("(id {}, ", ids[0]),
    ] {
        assert!(prompt.contains(want), "{want:?} missing: {prompt}");
    }
    let at = |n: usize| {
        prompt
            .find(&format!(": Lane issue {n} (id {}", ids[n - 1]))
            .unwrap()
    };
    assert!(at(1) < at(2) && at(2) < at(3), "the lane's order: {prompt}");
    let open = format!("Lane issue 1 (id {}, {})", ids[0], before[0]);
    assert!(prompt.contains(&open), "its state: {prompt}");
    let marked = prompt[at(2)..at(3)].to_owned();
    assert!(
        marked.contains("Running separately (goal ")
            && marked.contains("never name it in an `Issues:` line"),
        "{marked}"
    );
    assert!(
        !prompt[at(1)..at(2)].contains("Running separately"),
        "{prompt}"
    );
    // The issue's own goal is left alone, and the lane's moved no issue.
    assert_eq!(get_goal(&a, &own).await["goal"]["progress"], "setup");
    for (id, was) in [&ids[0], &ids[2]].iter().zip(&before) {
        assert_eq!(&issue_state(&a, id).await, was);
    }
}

#[tokio::test]
async fn lane_goal_setup_is_refused_for_an_unknown_archived_or_already_set_up_lane() {
    let a = setup().await;
    let r = a
        .refused(
            "GoalService/StartLaneSetup",
            json!({ "laneId": "987654", "kind": "claude" }),
        )
        .await;
    assert!(r.contains("No lane 987654"), "{r}");

    let empty = lane_with(&a, "Done already", &[]).await;
    a.ok("IssueService/ArchiveLane", json!({ "id": empty }))
        .await;
    let r = a
        .refused(
            "GoalService/StartLaneSetup",
            json!({ "laneId": empty, "kind": "claude" }),
        )
        .await;
    assert!(r.contains("archived"), "{r}");

    let id = issue(&a, true).await;
    let lane = lane_with(&a, "Now", &[&id]).await;
    a.ok(
        "GoalService/StartLaneSetup",
        json!({ "laneId": lane, "kind": "claude" }),
    )
    .await;
    let r = a
        .refused(
            "GoalService/StartLaneSetup",
            json!({ "laneId": lane, "kind": "claude" }),
        )
        .await;
    assert!(r.contains("already has a goal"), "{r}");
}

/// `PLAN` with an `Issues:` line under each group's Facts line; `None` leaves that group without one.
fn lane_plan(one: Option<&str>, two: Option<&str>) -> String {
    let line = |l: Option<&str>| l.map(|l| format!("\nIssues: {l}")).unwrap_or_default();
    PLAN.replace("Facts: 1", &format!("Facts: 1{}", line(one)))
        .replace("Facts: 2", &format!("Facts: 2{}", line(two)))
}

/// The setup session's facts proposed and accepted, ready for its plan.
async fn facts_accepted(a: &Anvil, session: &str) {
    let f = a.tool(session, "propose_facts", json!({ "facts": facts() }));
    waiting(a, session, "facts").await;
    decide(a, session, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));
}

#[tokio::test]
async fn lane_goal_plan_checks_each_issues_line_against_the_lane_and_stores_them_per_group() {
    let a = setup().await;
    let ids = three_issues(&a).await;
    let outside = issue(&a, true).await;
    let lane = lane_with(
        &a,
        "Faster reviews",
        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;
    start_setup(&a, &ids[2]).await;
    let r = a
        .ok(
            "GoalService/StartLaneSetup",
            json!({ "laneId": lane, "kind": "claude" }),
        )
        .await;
    let (goal, session) = (
        r["goal"]["id"].as_str().unwrap().to_owned(),
        r["sessionId"].as_str().unwrap().to_owned(),
    );
    facts_accepted(&a, &session).await;
    let propose = |md: String| a.tool(&session, "propose_plan", json!({ "markdown": md }));

    let got = propose(lane_plan(Some(&ids[0]), Some(&outside)))
        .await
        .unwrap();
    assert!(
        got.contains(&format!("Issue {outside} is not in the lane")),
        "{got}"
    );
    let got = propose(lane_plan(Some(&ids[0]), Some(&ids[2])))
        .await
        .unwrap();
    assert!(
        got.contains(&format!("Issue {} is running separately", ids[2])),
        "{got}"
    );
    let got = propose(lane_plan(Some(&ids[0]), Some(&ids[0])))
        .await
        .unwrap();
    assert!(got.contains("named by group 1 and group 2"), "{got}");

    // Named by key in the plan, stored by id. The work folder is in no project: the first issue gets a key here.
    let pool = a.pool().await;
    sqlx::query("INSERT INTO projects (id, name, prefix, next_n, created_ms) VALUES (1, 'Anvil', 'ANVI', 2, 0)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE issues SET project_id = 1, key_n = 1 WHERE id = ?")
        .bind(&ids[0])
        .execute(&pool)
        .await
        .unwrap();
    let key = a.ok("IssueService/GetIssue", json!({ "id": ids[0] })).await["issue"]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(key, "ANVI-1");
    let p = propose(lane_plan(Some(&key.to_lowercase()), Some(&ids[1])));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "ready");
    let stored: Vec<(i64, String)> = sqlx::query_as(
        "SELECT group_n, issue_id FROM goal_group_issues WHERE goal_id = ? ORDER BY group_n",
    )
    .bind(&goal)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(stored, [(1, ids[0].clone()), (2, ids[1].clone())]);
}

#[tokio::test]
async fn lane_goal_plan_issues_line_is_refused_in_an_issues_goal() {
    let a = setup().await;
    let id = issue(&a, true).await;
    let (_, session) = start_setup(&a, &id).await;
    facts_accepted(&a, &session).await;
    let got = a
        .tool(
            &session,
            "propose_plan",
            json!({ "markdown": lane_plan(Some(&id), None) }),
        )
        .await
        .unwrap();
    assert!(
        got.contains("An Issues line belongs to a lane's goal"),
        "{got}"
    );
}

/// A lane's goal never takes covers (its Issues lines say what each group finishes), and an ended one is not
/// continued: its next goal is set up from the lane page.
#[tokio::test]
async fn lane_goal_refuses_goal_covers_and_continue() {
    let a = setup().await;
    let ids = three_issues(&a).await;
    let lane = lane_with(&a, "Now", &[&ids[0], &ids[1]]).await;
    let r = a
        .ok(
            "GoalService/StartLaneSetup",
            json!({ "laneId": lane, "kind": "claude" }),
        )
        .await;
    let (goal, session) = (
        r["goal"]["id"].as_str().unwrap().to_owned(),
        r["sessionId"].as_str().unwrap().to_owned(),
    );
    let got = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "goal_covers",
        json!({ "issues": [&ids[0], &ids[2]] }),
    )
    .await;
    assert!(
        got.contains("goal_covers is not for a lane's goal"),
        "{got}"
    );
    let pool = a.pool().await;
    let covers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goal_covers WHERE goal_id = ?")
        .bind(&goal)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(covers, 0);

    sqlx::query("UPDATE goals SET progress = 'ended' WHERE id = ?")
        .bind(&goal)
        .execute(&pool)
        .await
        .unwrap();
    let r = a
        .refused(
            "GoalService/ContinueGoal",
            json!({ "id": goal, "kind": "claude" }),
        )
        .await;
    assert!(r.contains("set up from its lane page"), "{r}");
}

/// How `issue` closed: its state, its evidence references, and how many closed `state` events it has.
pub async fn closed_by(a: &Anvil, issue: &str) -> (String, Vec<String>, i64) {
    let pool = a.pool().await;
    let state: String = sqlx::query_scalar("SELECT state FROM issues WHERE id = ?")
        .bind(issue)
        .fetch_one(&pool)
        .await
        .unwrap();
    let evidence: Vec<String> =
        sqlx::query_scalar("SELECT ref FROM issue_evidence WHERE issue_id = ? ORDER BY at_ms")
            .bind(issue)
            .fetch_all(&pool)
            .await
            .unwrap();
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject = 'issue' AND subject_id = ? AND action = 'state' \
         AND json_extract(to_json, '$.state') = 'closed'",
    )
    .bind(issue)
    .fetch_one(&pool)
    .await
    .unwrap();
    (state, evidence, events)
}

/// Set up goal on `lane`: its goal and setup session.
pub async fn lane_setup(a: &Anvil, lane: &str) -> (String, String) {
    let r = a
        .ok(
            "GoalService/StartLaneSetup",
            json!({ "laneId": lane, "kind": "claude" }),
        )
        .await;
    (
        r["goal"]["id"].as_str().unwrap().to_owned(),
        r["sessionId"].as_str().unwrap().to_owned(),
    )
}

/// A lane setup's facts accepted and its plan approved: group 1 finishes `ids[0]`, group 2 the other two.
pub async fn approve_lane_plan(a: &Anvil, session: &str, ids: &[String]) {
    facts_accepted(a, session).await;
    let p = a.tool(
        session,
        "propose_plan",
        json!({ "markdown": lane_plan(Some(&ids[0]), Some(&format!("{}, {}", ids[1], ids[2]))) }),
    );
    waiting(a, session, "plan").await;
    decide(a, session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
}

/// A lane goal over three issues, its plan approved: group 1 finishes the first, group 2 the other two. The goal.
pub async fn lane_goal_ready(a: &Anvil, ids: &[String]) -> String {
    let lane = lane_with(
        a,
        "Faster reviews",
        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;
    let (goal, session) = lane_setup(a, &lane).await;
    approve_lane_plan(a, &session, ids).await;
    goal
}

/// Group `n` of `goal` closed with Forgejo PR #n, merged: the PR's url.
async fn merged_on_forgejo(a: &Anvil, shared: &support::Shared, goal: &str, n: u64) -> String {
    let url = format!("http://forge.test/rh/anvil/pulls/{n}");
    sqlx::query("UPDATE goal_groups SET state = 'closed', pr_number = ?, pr_url = ? WHERE goal_id = ? AND n = ?")
        .bind(n as i64)
        .bind(&url)
        .bind(goal)
        .bind(n as i64)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let mut pr = support::pr(
        "http://forge.test",
        "rh/anvil",
        n,
        "me",
        "2026-12-08T00:00:00Z",
        "abc",
    );
    pr["merged"] = json!(true);
    pr["state"] = json!("closed");
    {
        // In place of the goal's own PR, open since its plan's approval.
        let mut f = shared.lock().unwrap();
        f.prs.retain(|p| p["number"] != n);
        f.prs.push(pr);
    }
    get_goal(a, goal).await;
    url
}

#[tokio::test]
async fn lane_goal_group_merge_closes_its_issues_on_forgejo() {
    let a = setup().await;
    repository(&a);
    let shared = on_forgejo(&a).await;
    let ids = three_issues(&a).await;
    let goal = lane_goal_ready(&a, &ids).await;

    let one = merged_on_forgejo(&a, &shared, &goal, 1).await;
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "done");
    assert_eq!(
        closed_by(&a, &ids[0]).await,
        ("closed".into(), vec![one.clone()], 1)
    );
    for id in &ids[1..] {
        assert_eq!(
            closed_by(&a, id).await,
            ("open".into(), vec![], 0),
            "group 2's issue waits"
        );
    }

    let two = merged_on_forgejo(&a, &shared, &goal, 2).await;
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    for id in &ids[1..] {
        assert_eq!(
            closed_by(&a, id).await,
            ("closed".into(), vec![two.clone()], 1)
        );
    }
    // The goal's done closes none twice.
    assert_eq!(
        closed_by(&a, &ids[0]).await,
        ("closed".into(), vec![one], 1)
    );
}

/// The lane's Progress tab counts a lane goal's merged group's issues as done that day.
#[tokio::test]
async fn lane_page_counts_a_lane_goals_merged_issues_today() {
    let a = setup().await;
    repository(&a);
    let shared = on_forgejo(&a).await;
    let ids = three_issues(&a).await;
    let goal = lane_goal_ready(&a, &ids).await;
    let lane = get_goal(&a, &goal).await["goal"]["laneId"]
        .as_str()
        .unwrap()
        .to_owned();
    merged_on_forgejo(&a, &shared, &goal, 1).await;
    let p = a.ok("IssueService/GetLane", json!({ "id": lane })).await["progress"].clone();
    let days = p["burnup"].as_array().unwrap();
    assert_eq!(days.len(), 1, "{p}");
    assert_eq!(
        (days[0]["scope"].as_i64(), days[0]["done"].as_i64()),
        (Some(3), Some(1)),
        "{p}"
    );
    let closed = p["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["state"] == "closed")
        .map(|s| s["count"].clone());
    assert_eq!(closed, Some(json!(1)), "{p}");
}

/// The lane page's goal: none at first; once set up, its stage and groups as the goal page has them, a merged group
/// done with its PR, a running group running; a newer setup cancelled doesn't replace it.
#[tokio::test]
async fn lane_page_goal_shows_its_stage_groups_and_prs() {
    let a = setup().await;
    repository(&a);
    let shared = on_forgejo(&a).await;
    let ids = three_issues(&a).await;
    let lane = lane_with(&a, "Faster reviews", &[&ids[0], &ids[1], &ids[2]]).await;
    let get = || a.ok("GoalService/GetLaneGoal", json!({ "laneId": lane }));
    let none = get().await;
    assert_eq!(none.get("goal"), None, "{none}");
    assert_eq!(none.get("marks"), None, "{none}");

    let (goal, session) = lane_setup(&a, &lane).await;
    approve_lane_plan(&a, &session, &ids).await;
    let got = get().await;
    assert_eq!(got["goal"]["goal"]["id"], goal.as_str(), "{got}");
    assert_eq!(got["goal"]["goal"]["progress"], "ready", "{got}");
    assert_eq!(
        got["goal"]["groups"].as_array().map(Vec::len),
        Some(2),
        "{got}"
    );

    let url = merged_on_forgejo(&a, &shared, &goal, 1).await;
    let got = get().await;
    assert_eq!(group(&got["goal"], 1)["state"], "done", "{got}");
    assert_eq!(group(&got["goal"], 1)["prUrl"], url.as_str(), "{got}");
    sqlx::query("UPDATE goal_groups SET state = 'running' WHERE goal_id = ? AND n = 2")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(group(&get().await["goal"], 2)["state"], "running");

    let pool = a.pool().await;
    insert_owned(&pool, "cancelled", None, Some(lane.parse().unwrap()))
        .await
        .unwrap();
    sqlx::query("UPDATE goals SET progress = 'setup_cancelled', created_ms = 9999999999999 WHERE id = 'cancelled'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(get().await["goal"]["goal"]["id"], goal.as_str());
}

/// Each lane issue's mark: covered by the group its plan names, running separately with its own goal's slug, or added
/// after the plan; before the plan's approval only running separately shows.
#[tokio::test]
async fn lane_page_goal_marks_each_issue() {
    let a = setup().await;
    let ids = three_issues(&a).await;
    let (own, _) = start_setup(&a, &ids[1]).await;
    let slug = get_goal(&a, &own).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let lane = lane_with(&a, "Faster reviews", &[&ids[0], &ids[1], &ids[2]]).await;
    let marks = || async {
        a.ok("GoalService/GetLaneGoal", json!({ "laneId": lane }))
            .await
            .get("marks")
            .cloned()
            .unwrap_or(json!([]))
    };
    let separate = json!({ "issueId": ids[1], "mark": "running_separately", "goalSlug": slug });
    assert_eq!(marks().await, json!([separate]));

    let (_, session) = lane_setup(&a, &lane).await;
    facts_accepted(&a, &session).await;
    assert_eq!(marks().await, json!([separate]), "no groups yet");
    let p = a.tool(
        &session,
        "propose_plan",
        json!({ "markdown": lane_plan(Some(&ids[0]), Some(&ids[2])) }),
    );
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
    let fourth = issue(&a, true).await;
    a.ok(
        "IssueService/SetIssueLane",
        json!({ "id": fourth, "laneId": lane, "priority": "" }),
    )
    .await;
    assert_eq!(
        marks().await,
        json!([
            { "issueId": ids[0], "mark": "covered", "group": 1 },
            separate,
            { "issueId": ids[2], "mark": "covered", "group": 2 },
            { "issueId": fourth, "mark": "added_after" },
        ])
    );
}

/// The lane page's goal of a lane that doesn't exist is refused, as the lane page is.
#[tokio::test]
async fn lane_page_goal_refuses_an_unknown_lane() {
    let a = setup().await;
    let r = a
        .refused("GoalService/GetLaneGoal", json!({ "laneId": "999" }))
        .await;
    assert!(r.contains("No lane 999"), "{r}");
}

/// Explicit approval conditions become steps after the group's planned steps (`condition = 1`, `verify NULL`), reach
/// group-plan.md, brief.md, group_status and the draft stage, and the point of contact approves a draft with them
/// through its `decide` tool.
#[tokio::test]
async fn conditions_become_steps_and_reach_the_builder() {
    let a = setup().await;
    let (goal, slug) = ready_groups(&a).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let contact = start_repo(&a, "claude", a.work.path()).await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    let got = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({
            "session": &plan,
            "card": card_of(&a, &plan).await,
            "decision": "approve",
            "feedback": "Approved with two conditions.",
            "conditions": ["  Keep the proto names.  ", "Add an Unreachable bench reason."],
        }),
    )
    .await;
    assert!(got.starts_with("decided"), "{got}");
    let reply = call.await.unwrap();
    assert!(reply.starts_with("approved"), "{reply}");
    let got = get_goal(&a, &goal).await;
    let act = group(&got, 1)["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(act, plan, "the same session builds it: {got}");

    let rows: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT id, text, verify, condition FROM goal_steps WHERE goal_id = ? AND group_n = 1 \
         AND replaced_ms IS NULL ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "1.1".into(),
                "Write a.txt".into(),
                Some("test -f a.txt".into()),
                0
            ),
            ("1.2".into(), "Look at it closely".into(), None, 0),
            ("1.3".into(), "Keep the proto names.".into(), None, 1),
            (
                "1.4".into(),
                "Add an Unreachable bench reason.".into(),
                None,
                1
            ),
        ]
    );

    let wt = worktree(&a, &goal, 1);
    let dir = wt.join(".anvil-goals").join(&slug);
    let plan_md = std::fs::read_to_string(dir.join("group-plan.md")).unwrap();
    assert!(plan_md.contains("## Approval conditions\n"), "{plan_md}");
    assert!(
        plan_md.contains("- [ ] 1.3 Keep the proto names. — verify: evidence"),
        "{plan_md}"
    );
    assert!(
        plan_md.contains("- [ ] 1.4 Add an Unreachable bench reason. — verify: evidence"),
        "{plan_md}"
    );
    let brief = std::fs::read_to_string(dir.join("brief.md")).unwrap();
    assert!(brief.contains("## Approval conditions\n"), "{brief}");
    assert!(
        brief.contains("- [ ] 1.3 Keep the proto names. — verify: evidence")
            && brief.contains("- [ ] 1.4 Add an Unreachable bench reason. — verify: evidence"),
        "{brief}"
    );

    let status: Value =
        serde_json::from_str(&mcp(&a.socket(), &a.token(), &act, "group_status", json!({})).await)
            .unwrap();
    let step = |id: &str| {
        status["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (
            step("1.1")["condition"].as_bool(),
            step("1.2")["condition"].as_bool()
        ),
        (Some(false), Some(false)),
        "{status}"
    );
    assert_eq!(
        (
            step("1.3")["condition"].as_bool(),
            step("1.4")["condition"].as_bool()
        ),
        (Some(true), Some(true)),
        "{status}"
    );
    assert_eq!(step("1.3")["verify"], "manual", "{status}");

    let draft = got["stages"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|s| s["stage"] == "draft")
        .cloned()
        .unwrap_or_else(|| panic!("{got}"));
    let md = draft["markdown"].as_str().unwrap();
    assert!(md.contains("## Approval conditions"), "{md}");
    assert!(md.contains("1.3 Keep the proto names."), "{md}");
    let json: Value = serde_json::from_str(draft["json"].as_str().unwrap()).unwrap();
    assert_eq!(
        json["conditions"],
        json!(["Keep the proto names.", "Add an Unreachable bench reason."]),
        "{json}"
    );

    // The session that planned it builds it, told by the approval that group-plan.md carries the conditions.
    assert!(
        reply.contains("written to group-plan.md beside the brief with any conditions"),
        "{reply}"
    );
}

/// Explicit conditions are refused except on an approved group plan (draft): blanks, revise and other proposal kinds
/// (interview, facts, setup plan, verify correction) are refused with why, through both the RPC and the contact's
/// `decide` tool; an approved draft through the RPC stores them as steps.
#[tokio::test]
async fn conditions_are_only_accepted_on_approved_group_drafts() {
    let a = setup().await;
    repository(&a);
    let contact = start_repo(&a, "claude", a.work.path()).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;

    // Interview: conditions refused by RPC; the answer is applied without them.
    let q = a.tool(
        &session,
        "propose_interview",
        json!({ "questions": [{ "id": "q1", "prompt": "Which tab?", "options": [{ "id": "c", "label": "Changes" }],
                                "recommended": ["c"] }] }),
    );
    waiting(&a, &session, "interview").await;
    let answer = json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes", "note": "" }] });
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_APPROVE",
                    "feedback": "The issue says Changes.", "json": answer.to_string(),
                    "conditions": ["Use proto enums."] }),
        )
        .await;
    assert!(
        r.contains("Conditions apply only to an approved group plan"),
        "{r}"
    );
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_APPROVE", "feedback": "",
                "json": answer.to_string() }),
    )
    .await;
    assert!(q.await.unwrap().contains("Changes"));

    // Facts: conditions refused through the contact's decide tool too.
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    let got = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({ "session": &session, "card": card_of(&a, &session).await, "decision": "approve", "feedback": "",
                "conditions": ["Use proto enums."] }),
    )
    .await;
    assert!(
        got.contains("Conditions apply only to an approved group plan"),
        "{got}"
    );
    // Not a list of strings: refused, never dropped.
    for conditions in [json!("Use proto enums."), json!([1])] {
        let got = mcp(
            &a.socket(),
            &a.token(),
            &contact,
            "decide",
            json!({ "session": &session, "card": card_of(&a, &session).await, "decision": "approve", "feedback": "",
                    "conditions": conditions }),
        )
        .await;
        assert!(got.contains("`conditions` is a list of strings."), "{got}");
    }
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_APPROVE", "feedback": "",
                "json": accepted().to_string() }),
    )
    .await;
    assert!(f.await.unwrap().starts_with("accepted"));

    // Setup plan: conditions refused, approved without them.
    let p = a.tool(&session, "propose_plan", json!({ "markdown": GROUPS }));
    waiting(&a, &session, "plan").await;
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_APPROVE", "feedback": "",
                    "json": "", "conditions": ["Keep it."] }),
        )
        .await;
    assert!(
        r.contains("Conditions apply only to an approved group plan"),
        "{r}"
    );
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": session, "card": card_of(&a, &session).await, "decision": "DECISION_APPROVE", "feedback": "", "json": "" }),
    )
    .await;
    assert!(p.await.unwrap().starts_with("approved"));
    set_aside(&a, &session).await;

    // Group plan: revise, a blank condition and a blank among conditions are refused.
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": plan, "card": card_of(&a, &plan).await, "decision": "DECISION_DENY", "feedback": "Revise it.",
                    "json": "", "conditions": ["Keep it."] }),
        )
        .await;
    assert!(
        r.contains("Conditions apply only to an approved group plan"),
        "{r}"
    );
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": plan, "card": card_of(&a, &plan).await, "decision": "DECISION_APPROVE", "feedback": "",
                    "json": "", "conditions": ["  "] }),
        )
        .await;
    assert!(r.contains("blank"), "{r}");
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": plan, "card": card_of(&a, &plan).await, "decision": "DECISION_APPROVE", "feedback": "",
                    "json": "", "conditions": ["Keep it.", "   "] }),
        )
        .await;
    assert!(r.contains("blank"), "{r}");
    let got = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({ "session": &plan, "card": card_of(&a, &plan).await, "decision": "revise", "feedback": "Revise it.",
                "conditions": ["Keep it."] }),
    )
    .await;
    assert!(
        got.contains("Conditions apply only to an approved group plan"),
        "{got}"
    );

    // Approved through the RPC with a condition: it becomes the next step after the planned ones.
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": plan, "card": card_of(&a, &plan).await, "decision": "DECISION_APPROVE", "feedback": "Approved.",
                "json": "", "conditions": ["  Use proto enums.  "] }),
    )
    .await;
    assert!(call.await.unwrap().starts_with("approved"));
    let got = get_goal(&a, &goal).await;
    let act = group(&got, 1)["sessionId"].as_str().unwrap().to_owned();
    let rows: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT id, text, verify, condition FROM goal_steps WHERE goal_id = ? AND group_n = 1 \
         AND replaced_ms IS NULL ORDER BY CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "1.1".into(),
                "Write a.txt".into(),
                Some("test -f a.txt".into()),
                0
            ),
            ("1.2".into(), "Look at it closely".into(), None, 0),
            ("1.3".into(), "Use proto enums.".into(), None, 1),
        ]
    );

    // A verify correction's proposal refuses conditions too, and is approved without them.
    let r = mcp(
        &a.socket(),
        &a.token(),
        &act,
        "complete_step",
        json!({ "id": "1.1" }),
    )
    .await;
    assert!(r.starts_with("failed"), "{r}");
    let (socket, token, ses) = (a.socket(), a.token(), act.clone());
    let correcting = tokio::spawn(async move {
        mcp(
            &socket,
            &token,
            &ses,
            "correct_verify",
            json!({ "step": "1.1", "verify": "test -s a.txt", "reason": "Not empty." }),
        )
        .await
    });
    waiting(&a, &act, "verify").await;
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": act, "card": card_of(&a, &act).await, "decision": "DECISION_APPROVE", "feedback": "",
                    "json": "", "conditions": ["No."] }),
        )
        .await;
    assert!(
        r.contains("Conditions apply only to an approved group plan"),
        "{r}"
    );
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": act, "card": card_of(&a, &act).await, "decision": "DECISION_APPROVE", "feedback": "", "json": "" }),
    )
    .await;
    let got = correcting.await.unwrap();
    assert!(got.starts_with("approved"), "{got}");
}

/// Approval conditions block finish_group until each is resolved: one by complete_step with evidence, the other by
/// record_deviation with its step id, which also marks it done with `Deviation:` output and records the deviation;
/// non-condition and already-done ids are refused.
#[tokio::test]
async fn open_condition_blocks_finish_until_done_or_deviated() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": plan, "card": card_of(&a, &plan).await, "decision": "DECISION_APPROVE", "feedback": "",
                "json": "", "conditions": ["Keep the proto names.", "Add an Unreachable bench reason."] }),
    )
    .await;
    assert!(call.await.unwrap().starts_with("approved"));
    let got = get_goal(&a, &goal).await;
    let act = group(&got, 1)["sessionId"].as_str().unwrap().to_owned();
    let wt = worktree(&a, &goal, 1);
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), act.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };

    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(
        "complete_step",
        json!({ "id": "1.2", "evidence": "Looked at a.txt." }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);

    let r = tool("finish_group", json!({ "notes": "Adds a.txt." })).await;
    assert!(r.contains("1.3"), "{r}");
    assert!(r.contains("complete_step") && r.contains("evidence"), "{r}");
    assert!(
        r.contains("record_deviation") && r.contains("condition"),
        "{r}"
    );

    // A planned step is not an approval condition.
    let r = tool(
        "record_deviation",
        json!({ "text": "a.txt holds a line.", "condition": "1.1" }),
    )
    .await;
    assert!(r.contains("not an approval condition"), "{r}");

    // One condition passes by evidence.
    let r = tool(
        "complete_step",
        json!({ "id": "1.3", "evidence": "Both use the proto enums." }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");

    // An already-done condition is refused by record_deviation.
    let r = tool(
        "record_deviation",
        json!({ "text": "Already done.", "condition": "1.3" }),
    )
    .await;
    assert!(r.contains("already done"), "{r}");

    // The other resolves through record_deviation with its id.
    let r = tool(
        "record_deviation",
        json!({ "text": "Transport errors map to Unreachable already.", "condition": "1.4" }),
    )
    .await;
    assert_eq!(r, "recorded.");
    let pool = a.pool().await;
    let row: (Option<i64>, String, i64) = sqlx::query_as(
        "SELECT done_ms, output, condition FROM goal_steps WHERE goal_id = ? AND group_n = 1 AND id = '1.4' \
         AND replaced_ms IS NULL",
    )
    .bind(&goal)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(row.0.is_some(), "{row:?}");
    assert!(row.1.starts_with("Deviation:"), "{row:?}");
    assert!(
        row.1
            .contains("Transport errors map to Unreachable already."),
        "{row:?}"
    );
    assert_eq!(row.2, 1);
    let deviations: Vec<String> = sqlx::query_scalar(
        "SELECT text FROM goal_deviations WHERE goal_id = ? AND group_n = 1 ORDER BY created_ms",
    )
    .bind(&goal)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(deviations, ["Transport errors map to Unreachable already."]);

    let r = tool("finish_group", json!({ "notes": "Adds a.txt." })).await;
    assert!(r.starts_with("finished"), "{r}");
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed", "{got}");
}

/// The review session's brief lists live `condition = 1` steps under `## Approval conditions`, in the same id, text,
/// check and output form as steps, including a condition's evidence and a `Deviation:` output, so approval conditions
/// are checked like steps.
#[tokio::test]
async fn review_session_checks_approval_conditions_like_steps() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let plan = start_group_planning(&a, &goal, 1).await;
    // A changed step: the goal plan's own would be approved at once.
    let markdown = outline_plan(&a, &goal, 1)
        .await
        .replacen("Look at it", "Look at it closely", 1);
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": markdown }));
    waiting(&a, &plan, "draft").await;
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": plan, "card": card_of(&a, &plan).await, "decision": "DECISION_APPROVE", "feedback": "",
                "json": "", "conditions": ["Keep the proto names.", "Add an Unreachable bench reason."] }),
    )
    .await;
    assert!(call.await.unwrap().starts_with("approved"));
    let got = get_goal(&a, &goal).await;
    let act = group(&got, 1)["sessionId"].as_str().unwrap().to_owned();
    let wt = worktree(&a, &goal, 1);
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), act.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };

    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(
        "complete_step",
        json!({ "id": "1.2", "evidence": "Looked at a.txt." }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(
        "complete_step",
        json!({ "id": "1.3", "evidence": "Both use the proto enums." }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = tool(
        "record_deviation",
        json!({ "text": "Transport errors already map to Unreachable.", "condition": "1.4" }),
    )
    .await;
    assert_eq!(r, "recorded.");
    git(&wt, &["add", "a.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add a"]);

    let call = a.tool(&act, "finish_group", json!({ "notes": "Adds a.txt." }));
    let (_, prompt) = a.review_session(0).await;
    let steps_section = prompt
        .split("## Approval conditions")
        .next()
        .unwrap_or_default();
    assert!(
        !steps_section.contains("Keep the proto names."),
        "conditions are split from the regular steps: {prompt}"
    );
    assert!(prompt.contains("## Approval conditions"), "{prompt}");
    assert!(prompt.contains("### 1.3 Keep the proto names."), "{prompt}");
    assert!(prompt.contains("Both use the proto enums."), "{prompt}");
    assert!(
        prompt.contains("### 1.4 Add an Unreachable bench reason."),
        "{prompt}"
    );
    assert!(
        prompt.contains("Deviation: Transport errors already map to Unreachable."),
        "{prompt}"
    );
    let r = call.await.unwrap();
    assert!(r.starts_with("finished"), "{r}");
}

/// The goal's end events (progress to done or ended) and group 1's worktree removals, from the ledger.
async fn end_events(a: &Anvil, goal: &str) -> (Vec<String>, usize) {
    let pool = a.pool().await;
    let ends: Vec<String> = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'progress' \
         AND (to_json LIKE '%\"done\"%' OR to_json LIKE '%\"ended\"%') ORDER BY id",
    )
    .bind(goal)
    .fetch_all(&pool)
    .await
    .unwrap();
    let removed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject_id = ? AND action = 'worktree' AND to_json LIKE '%\"removed\":true%'",
    )
    .bind(goal)
    .fetch_one(&pool)
    .await
    .unwrap();
    (ends, removed as usize)
}

/// Waits until the goal is done or ended.
async fn goal_finished(a: &Anvil, goal: &str) -> Value {
    let wait = async {
        loop {
            let got = get_goal(a, goal).await;
            if matches!(got["goal"]["progress"].as_str(), Some("done" | "ended")) {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("the goal never finished")
}

/// ANVIL-365 fact 18: a goal's merge (goal done) and its issue's close (the closed-issue pass, which runs its own merge
/// check and may end the goal) arriving together leave the goal in one end state, done, with one end event and one
/// worktree removal. A slowed PR read makes the two merge checks overlap.
#[tokio::test]
async fn a_closed_issue_and_a_finishing_group_reach_one_end_state() {
    let a = setup().await;
    let (goal, own, _, shared) = one_shot_closed_on_forgejo(&a).await;
    {
        let mut f = shared.lock().unwrap();
        f.prs[0]["merged"] = json!(true);
        f.slow_pull_ms = 1000;
    }
    let close = a.ok(
        "IssueService/SetIssueState",
        json!({ "id": own, "state": "closed", "evidenceKind": "note", "evidence": "Merged." }),
    );
    tokio::join!(close, get_goal(&a, &goal));
    let got = goal_finished(&a, &goal).await;
    // Past the closed-issue pass and both slowed checks, then look again.
    tokio::time::sleep(Duration::from_secs(4)).await;
    drop(got);
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    let (ends, removed) = end_events(&a, &goal).await;
    assert_eq!(ends.len(), 1, "one end event: {ends:?}");
    assert!(ends[0].contains("done"), "{ends:?}");
    assert_eq!(removed, 1, "the worktree is removed once");
}

/// ANVIL-365 fact 18: End goal while a slowed merge check is in flight: the goal reaches one end state, recorded once.
#[tokio::test]
async fn an_end_and_a_merge_reach_one_end_state() {
    let a = setup().await;
    let (goal, _, _, shared) = one_shot_closed_on_forgejo(&a).await;
    {
        let mut f = shared.lock().unwrap();
        f.prs[0]["merged"] = json!(true);
        f.slow_pull_ms = 1000;
    }
    // Ended, or refused because the merge made it done first: either is one end.
    let end = support::call(
        &a.base,
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "not needed" }),
    );
    tokio::join!(get_goal(&a, &goal), end);
    goal_finished(&a, &goal).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let (ends, removed) = end_events(&a, &goal).await;
    assert_eq!(ends.len(), 1, "one end event: {ends:?}");
    assert!(
        removed <= 1,
        "the worktree is removed at most once: {removed}"
    );
}

/// ANVIL-365 fact 18: an issue closed while a merge check and a step's verify run waits for the verify: the goal
/// ends after it, never under it, and no group is left running on the ended goal.
#[tokio::test]
async fn a_closed_issue_waits_for_a_verify_under_way_before_ending_its_goal() {
    let a = setup().await;
    let (goal, own, _, shared) = one_shot_closed_on_forgejo(&a).await;
    let session = group(&get_goal(&a, &goal).await, 1)["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let wt = worktree(&a, &goal, 1);
    let pool = a.pool().await;
    // Group 2 runs in the same session and worktree while group 1's PR waits; its step waits for `go`.
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state, session_id, worktree, branch, base, planned_ms) \
         SELECT goal_id, 2, 'Two', 'running', session_id, worktree, branch, base, 1 FROM goal_groups \
         WHERE goal_id = ? AND n = 1",
    )
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_steps (goal_id, group_n, id, text, verify) \
         VALUES (?, 2, '2.1', 'Wait for go', 'while [ ! -f go ]; do sleep 0.1; done')",
    )
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    let checking = {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        tokio::spawn(async move {
            mcp(
                &socket,
                &token,
                &session,
                "complete_step",
                json!({ "id": "2.1" }),
            )
            .await
        })
    };
    session_until(&a.base, &session, |s| s["verifying"] == "2.1").await;
    shared.lock().unwrap().slow_pull_ms = 1000;
    // A merge check of group 1's PR is under way when the issue closes.
    let check = {
        let (base, goal) = (a.base.clone(), goal.clone());
        tokio::spawn(async move {
            support::call(&base, "GoalService/CheckGoalMerges", json!({ "id": goal })).await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": own, "state": "closed", "evidenceKind": "note", "evidence": "Not needed." }),
    )
    .await;
    check.await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        got["goal"]["progress"], "ready",
        "ended under the verify: {got}"
    );

    std::fs::write(wt.join("go"), "").unwrap();
    let r = checking.await.unwrap();
    assert!(r.starts_with("passed"), "{r}");
    let got = goal_finished(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "ended", "{got}");
    let running: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM goal_groups WHERE goal_id = ? AND state = 'running'",
    )
    .bind(&goal)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(running, 0, "no group runs on the ended goal");
}

/// `src` with its `#[cfg(test)]` items blanked out (their lines kept, so line numbers hold): a test module part-way
/// through a file must not hide the code after it.
fn without_tests(src: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while let Some(at) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..at]);
        let item = &rest[at..];
        let end = match (item.find('{'), item.find(';')) {
            (Some(b), Some(s)) if s < b => s + 1,
            (Some(b), _) => {
                let mut depth = 0;
                let mut end = item.len();
                for (i, c) in item[b..].char_indices() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = b + i + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                end
            }
            (None, Some(s)) => s + 1,
            (None, None) => item.len(),
        };
        out.push_str(&"\n".repeat(item[..end].matches('\n').count()));
        rest = &item[end..];
    }
    out.push_str(rest);
    out
}

/// ANVIL-365 fact 18: every write to `goals` and `goal_groups` is a GoalsServer method in `goals/state.rs`, so it runs
/// in the goals actor's loop: an off-loop job can't reach one (it has no `&GoalsServer`). Test modules are left out.
#[test]
fn goal_state_has_one_writer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let write = regex::Regex::new(
        r"(?i)\b(UPDATE|INSERT(\s+OR\s+\w+)?\s+INTO|DELETE\s+FROM|REPLACE\s+INTO)\s+goal(s|_groups)\b",
    )
    .unwrap();
    fn files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut all = Vec::new();
    files(&root.join("src"), &mut all);
    let mut stray = Vec::new();
    for path in &all {
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(path).unwrap();
        // The file's test modules hold fixtures, not the server's writes.
        let code = without_tests(&text);
        for (i, line) in code.lines().enumerate() {
            if write.is_match(line) && rel != "src/local/goals/state.rs" {
                stray.push(format!("{rel}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(
        stray.is_empty(),
        "goal state written outside goals/state.rs:\n{}",
        stray.join("\n")
    );
    // state.rs is one `impl GoalsServer` and nothing else: no free fn a job could call with a pool.
    let state = std::fs::read_to_string(root.join("src/local/goals/state.rs")).unwrap();
    let code = &without_tests(&state);
    let impls: Vec<&str> = code.lines().filter(|l| l.starts_with("impl")).collect();
    assert_eq!(
        impls,
        ["impl GoalsServer {"],
        "state.rs holds one impl GoalsServer"
    );
    // Every fn in it takes the server: an associated fn without `self` could be called off the loop with a pool.
    let sig = regex::Regex::new(r"(?s)\bfn\s+(\w+)[^{;]*").unwrap();
    let selfless: Vec<&str> = sig
        .captures_iter(code)
        .filter(|c| !c[0].contains("self"))
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    assert!(
        selfless.is_empty(),
        "fns in state.rs without self: {selfless:?}"
    );
}

/// Waits until `path` is gone.
async fn gone(path: &Path) {
    for _ in 0..300 {
        if !path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{} is still there", path.display());
}

/// ANVIL-365 fact 1: Start goal, and goal_create from a repository session, make the goal's worktree and branch at once
/// and start one work session in it; the repository session sets nothing up. Cancel removes the worktree and branch.
#[tokio::test]
async fn a_goal_starts_one_work_session_in_its_worktree() {
    let a = setup().await;
    repository(&a);
    let first = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &first).await;
    let wt = worktree(&a, &goal, 1);
    assert!(wt.is_dir(), "no worktree at {}", wt.display());
    let branch = git(&wt, &["branch", "--show-current"]);
    assert!(!branch.is_empty(), "the worktree is on its branch");
    let s = session_until(&a.base, &session, |_| true).await;
    assert_eq!(s["purpose"], "work", "{s}");
    assert_eq!(s["cwd"], wt.to_str().unwrap(), "{s}");
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    gone(&wt).await;
    assert_eq!(
        git(a.work.path(), &["branch", "--list", &branch]),
        "",
        "its branch goes with it"
    );

    let second = issue(&a, true).await;
    let repo = start_repo(&a, "claude", a.work.path()).await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "goal_create",
        json!({ "issue": second }),
    )
    .await;
    let goal = created(&r);
    let work = get_goal(&a, &goal).await["goal"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(work, repo, "a work session of its own: {r}");
    let s = session_until(&a.base, &work, |_| true).await;
    assert_eq!(s["purpose"], "work", "{s}");
    assert_eq!(s["cwd"], worktree(&a, &goal, 1).to_str().unwrap(), "{s}");
    let refused = tokio::time::timeout(
        Duration::from_secs(10),
        mcp(
            &a.socket(),
            &a.token(),
            &repo,
            "propose_facts",
            json!({ "facts": facts() }),
        ),
    )
    .await
    .expect("refused at once, not waiting for the reader");
    assert!(!refused.starts_with("accepted"), "{refused}");
}

/// ANVIL-365 fact 2: the point of contact that answers everything can't decide a goal's interview, facts or plan, with
/// Orchestrate on or off; each still waits, and the reader's own decision goes through.
#[tokio::test]
async fn the_contact_cannot_decide_a_goals_setup() {
    let a = setup().await;
    repository(&a);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let switch = |on: bool| json!({ "cwd": a.work.path(), "on": on });
    let contact = a.ok("WorkService/SetOrchestration", switch(true)).await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    for orchestrate in [true, false] {
        a.ok("WorkService/SetOrchestration", switch(orchestrate))
            .await;
        let issue = issue(&a, true).await;
        let (_, session) = start_setup(&a, &issue).await;
        let refused = |kind: &'static str, args: Value| {
            let (a, contact, session) = (&a, contact.clone(), session.clone());
            async move {
                let got = mcp(&a.socket(), &a.token(), &contact, "decide", args).await;
                assert!(
                    got.contains("reader's"),
                    "{kind}, orchestrate {orchestrate}: {got}"
                );
                waiting(a, &session, kind).await;
            }
        };
        let q = a.tool(
            &session,
            "propose_interview",
            json!({ "questions": [{ "id": "q1", "prompt": "Which tab?", "options": [{ "id": "c", "label": "Changes" }],
                                    "recommended": ["c"] }] }),
        );
        waiting(&a, &session, "interview").await;
        refused(
            "interview",
            json!({ "session": session, "decision": "approve",
                    "answers": [{ "question": "q1", "answer": "Changes" }] }),
        )
        .await;
        decide(
            &a,
            &session,
            "DECISION_APPROVE",
            "",
            json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes" }] }),
        )
        .await;
        q.await.unwrap();
        let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
        waiting(&a, &session, "facts").await;
        refused(
            "facts",
            json!({ "session": session, "decision": "approve" }),
        )
        .await;
        decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
        assert!(f.await.unwrap().starts_with("accepted"));
        let p = a.tool(&session, "propose_plan", json!({ "markdown": GROUPS }));
        waiting(&a, &session, "plan").await;
        refused("plan", json!({ "session": session, "decision": "approve" })).await;
        decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
        assert!(p.await.unwrap().contains("approved"));
    }
}

/// ANVIL-365 fact 6: each fact names the test that proves it, or is checked by hand; a fact with neither is refused.
/// The names reach the decided facts, the facts markdown and group 1's brief.
#[tokio::test]
async fn facts_carry_their_test_names() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;
    let bare = tokio::time::timeout(
        Duration::from_secs(10),
        mcp(
            &a.socket(),
            &a.token(),
            &session,
            "propose_facts",
            json!({ "facts": [{ "id": "1", "text": "It scrolls.", "automated": true }] }),
        ),
    )
    .await
    .expect("refused at once, not waiting for the reader");
    assert!(bare.contains("fact 1") && bare.contains("test"), "{bare}");

    const SCROLLS: &str = "crates/core/tests/diff.rs › the_changes_tab_scrolls_smoothly";
    let f = a.tool(
        &session,
        "propose_facts",
        json!({ "facts": [
            { "id": "1", "text": "The Changes tab scrolls smoothly.", "automated": true, "test": SCROLLS },
            { "id": "2", "text": "The reader sees a spinner.", "automated": false, "test": "checked by hand" }
        ] }),
    );
    waiting(&a, &session, "facts").await;
    decide(
        &a,
        &session,
        "DECISION_APPROVE",
        "",
        json!({ "facts": [
            { "id": "1", "text": "The Changes tab scrolls smoothly.", "accepted": true, "automated": true, "test": SCROLLS },
            { "id": "2", "text": "The reader sees a spinner.", "accepted": true, "automated": false, "test": "checked by hand" }
        ] }),
    )
    .await;
    let got = f.await.unwrap();
    assert!(got.contains(SCROLLS), "the agent reads them back: {got}");
    let stages = get_goal(&a, &goal).await["stages"].clone();
    let facts = stages
        .as_array()
        .unwrap()
        .iter()
        .rfind(|s| s["stage"] == "facts")
        .unwrap()
        .clone();
    for name in [SCROLLS, "checked by hand"] {
        assert!(
            facts["markdown"].as_str().unwrap().contains(name),
            "{facts}"
        );
        assert!(facts["json"].as_str().unwrap().contains(name), "{facts}");
    }
    let p = a.tool(&session, "propose_plan", json!({ "markdown": GROUPS }));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    p.await.unwrap();
    let plan = start_group_planning(&a, &goal, 1).await;
    let cwd = session_until(&a.base, &plan, |_| true).await["cwd"]
        .as_str()
        .unwrap()
        .to_owned();
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let brief = std::fs::read_to_string(
        Path::new(&cwd)
            .join(".anvil-goals")
            .join(&slug)
            .join("brief.md"),
    )
    .unwrap();
    assert!(brief.contains(SCROLLS), "{brief}");
}

/// ANVIL-365: the work session that set the goal up stays after its plan's approval and builds every group in the
/// goal's worktree; group 1 starts from the default branch as it is then, the paused session resumed.
#[tokio::test]
async fn a_work_session_builds_the_groups_after_its_setup() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, work) = start_setup(&a, &issue).await;
    let wt = worktree(&a, &goal, 1);
    let branch = git(&wt, &["branch", "--show-current"]);
    let reply = through_plan_with(&a, &work, "DECISION_APPROVE", GROUPS).await;
    assert!(reply.contains("Wait here"), "{reply}");
    let s = session_until(&a.base, &work, |_| true).await;
    assert_eq!(s["state"], "running", "the approval keeps it: {s}");
    a.ok("TerminalService/PauseSession", json!({ "id": work }))
        .await;
    session_until(&a.base, &work, |s| s["state"] == "paused").await;
    // main moves between the setup and group 1.
    std::fs::write(a.work.path().join("later.txt"), "later\n").unwrap();
    git(a.work.path(), &["add", "later.txt"]);
    git(a.work.path(), &["commit", "-q", "-m", "Later"]);
    git(a.work.path(), &["push", "-q", "origin", "main"]);
    let main = git(a.work.path(), &["rev-parse", "HEAD"]);

    start_group_planning(&a, &goal, 1).await;
    session_until(&a.base, &work, |s| s["state"] == "running").await;
    assert_eq!(
        git(&wt, &["branch", "--show-current"]),
        branch,
        "its own branch"
    );
    assert_eq!(
        git(&wt, &["rev-parse", "HEAD"]),
        main,
        "fast-forwarded to main"
    );
    assert_eq!(
        approve_planned(&a, &goal, 1).await,
        work,
        "built in the work session"
    );
    group_one_done(&a, &goal, &work, "a\n").await;
    finished(&a, &work).await;
    assert_eq!(
        approve_planned(&a, &goal, 2).await,
        work,
        "and so is group 2"
    );
    let g2 = group(&get_goal(&a, &goal).await, 2);
    assert_eq!(
        g2["branch"], branch,
        "on the setup's branch and worktree: {g2}"
    );
}

/// ANVIL-365 group 4: Cancel and Group done end the goal's work session only when the worktree it runs in goes, so no
/// live session is left in a removed folder; a group whose worktree stays keeps it, and a restart gets a new one.
#[tokio::test]
async fn a_cancelled_group_never_leaves_a_session_in_a_removed_worktree() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, work) = start_setup(&a, &issue).await;
    through_plan_with(&a, &work, "DECISION_APPROVE", GROUPS).await;
    let wt = worktree(&a, &goal, 1);

    // Group 1 runs in the setup's worktree, which its Cancel removes: the session goes first.
    assert_eq!(start_group(&a, &goal, 1).await, work);
    a.ok("TerminalService/CancelSession", json!({ "id": work }))
        .await;
    session_until(&a.base, &work, |s| s["state"] == "cancelled").await;
    assert!(!wt.exists(), "Cancel removed the worktree");

    // A restart builds in a new work session, which then carries the goal: group 2 starts in it.
    let again = start_group(&a, &goal, 1).await;
    assert_ne!(again, work, "a new session for the new worktree");
    assert_eq!(get_goal(&a, &goal).await["goal"]["sessionId"], again);
    group_one_done(&a, &goal, &again, "a\n").await;
    finished(&a, &again).await;
    assert_eq!(approve_planned(&a, &goal, 2).await, again);

    // Group 2 shares group 1's worktree, which its Cancel keeps: so is the session.
    a.ok("TerminalService/CancelSession", json!({ "id": again }))
        .await;
    assert_eq!(group(&get_goal(&a, &goal).await, 2)["state"], "not_started");
    let s = session_until(&a.base, &again, |_| true).await;
    assert_eq!(
        s["state"], "running",
        "the worktree stays, so does its session: {s}"
    );
    assert!(wt.exists());

    // Group done on the last group makes the goal done and removes the worktree: the session closes first.
    for n in [1, 2] {
        a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": n }))
            .await;
    }
    session_until(&a.base, &again, |s| s["state"] == "closed").await;
    assert!(!wt.exists(), "Group done removed the worktree");
}

/// Group 1 of a fresh goal in its plan stage: the goal, the session planning it and the goal plan's own outline.
async fn planning_group_one(a: &Anvil) -> (String, String, String) {
    let (goal, _) = ready_groups(a).await;
    let session = start_group_planning(a, &goal, 1).await;
    let markdown = outline_plan(a, &goal, 1).await;
    (goal, session, markdown)
}

/// The point of contact, answering everything, for `a`'s repository: its session.
async fn contact(a: &Anvil) -> String {
    let contact = start_repo(a, "claude", a.work.path()).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    contact
}

/// ANVIL-365 fact 8: a group plan that is the goal plan's own steps and facts is approved at once, as Anvil's decision;
/// one that changes a step waits, and the contact may approve it; one that changes a fact waits for the reader only.
#[tokio::test]
async fn a_group_plan_waits_only_when_it_departs() {
    // The goal plan's own group: approved at once, recorded as Anvil's, its plan written for the build.
    let a = setup().await;
    let (goal, session, markdown) = planning_group_one(&a).await;
    let reply = tokio::time::timeout(
        Duration::from_secs(10),
        a.tool(&session, "propose_steps", json!({ "markdown": markdown })),
    )
    .await
    .expect("a matching plan is answered at once")
    .unwrap();
    assert!(reply.starts_with("approved"), "{reply}");
    let by: (String, String) = sqlx::query_as(
        "SELECT actor, actor_ref FROM events WHERE subject_id = ? AND action = 'decided' ORDER BY id DESC LIMIT 1",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(by, ("system".to_owned(), "anvil".to_owned()));
    // What the approval changed is Anvil's too, not the reader's.
    let changed: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, actor FROM events WHERE subject_id = ? AND (action = 'steps' \
         OR action = 'group' AND json_extract(to_json, '$.stage') = 'act') ORDER BY id",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(
        changed,
        [("steps", "system"), ("group", "system")].map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        worktree(&a, &goal, 1)
            .join(".anvil-goals")
            .join(&slug)
            .join("group-plan.md")
            .is_file()
    );

    // A changed, added or reordered step waits; the contact may approve it.
    for added in [false, true] {
        let a = setup().await;
        let (_, session, markdown) = planning_group_one(&a).await;
        let contact = contact(&a).await;
        let changed = if added {
            markdown.replacen(
                "\n## Risks",
                "- [ ] And one more — verify: evidence\n\n## Risks",
                1,
            )
        } else {
            markdown.replacen("Write a.txt", "Write a.txt and a.md", 1)
        };
        let mut call = a.tool(&session, "propose_steps", json!({ "markdown": changed }));
        tokio::select! {
            _ = waiting(&a, &session, "draft") => {}
            reply = &mut call => panic!("a changed step waits: {}", reply.unwrap()),
        }
        // The point of contact is told it waits.
        let told = format!("a group's plan waits on you in session {session}");
        let seen = screen_until(&a, &contact, &told, Duration::from_secs(30)).await;
        assert!(seen.contains(&told), "{seen:?}");
        let got = mcp(
            &a.socket(),
            &a.token(),
            &contact,
            "decide",
            json!({ "session": session, "card": card_of(&a, &session).await, "decision": "approve" }),
        )
        .await;
        assert!(got.starts_with("decided"), "{got}");
        assert!(call.await.unwrap().starts_with("approved"));
    }

    // A changed fact waits for the reader: the contact's decision is refused.
    let a = setup().await;
    let (goal, session, markdown) = planning_group_one(&a).await;
    let contact = contact(&a).await;
    let (head, rest) = markdown.split_once("- Fact 1: ").unwrap();
    let changed = format!(
        "{head}- Fact 1: Something else — proved by:{}",
        rest.split_once("— proved by:").unwrap().1
    );
    let mut call = a.tool(&session, "propose_steps", json!({ "markdown": changed }));
    tokio::select! {
        _ = waiting(&a, &session, "draft") => {}
        reply = &mut call => panic!("a changed fact waits: {}", reply.unwrap()),
    }
    // Nor is the point of contact told of it: waited out as long as a changed step took to reach it.
    let seen = screen_until(&a, &contact, "waits on you", Duration::from_secs(15)).await;
    assert!(!seen.contains("waits on you"), "{seen:?}");
    let got = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({ "session": session, "card": card_of(&a, &session).await, "decision": "approve" }),
    )
    .await;
    assert!(got.contains("reader's"), "{got}");
    waiting(&a, &session, "draft").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(call.await.unwrap().starts_with("approved"));
    // The group's review judges the facts the reader approved, not the goal plan's.
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    let brief = a.reviews();
    assert!(brief.contains("- 1: Something else\\n"), "{brief}");
}

/// `session` proposes `markdown` for its group: it waits, and the reader approves it.
async fn waits_then_approved(a: &Anvil, session: &str, markdown: &str) {
    let mut call = a.tool(session, "propose_steps", json!({ "markdown": markdown }));
    tokio::select! {
        _ = waiting(a, session, "draft") => {}
        reply = &mut call => panic!("the plan waits: {}", reply.unwrap()),
    }
    decide(a, session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(call.await.unwrap().starts_with("approved"));
}

/// ANVIL-365 facts 4 and 8: a cancelled group started again plans anew. An earlier run's approval never answers for it:
/// not its steps, which stay on the group, nor its stored decision, in the session that goes on.
#[tokio::test]
async fn a_restarted_groups_plan_waits_again() {
    // A one-shot has no goal plan to match: its plan waits every time.
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    let plan = plan_of("- [ ] Write a.txt — verify: `test -f a.txt`");
    waits_then_approved(&a, &session, &plan).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let again = start_group_planning(&a, &goal, 1).await;
    waits_then_approved(&a, &again, &plan).await;

    // Group 2's session outlives its Cancel: its changed plan, made again word for word, waits again.
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let changed =
        outline_plan(&a, &goal, 2)
            .await
            .replacen("Write b.txt", "Write b.txt and b.md", 1);
    waits_then_approved(&a, &session, &changed).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(start_group_planning(&a, &goal, 2).await, session);
    let status = a.tool(&session, "group_status", json!({})).await.unwrap();
    let status: Value = serde_json::from_str(&status).unwrap();
    assert!(status["draft"].is_null(), "no decision yet: {status}");
    waits_then_approved(&a, &session, &changed).await;
}

/// A group restarted on the goal plan's own facts is reviewed against those, not the ones an earlier run's plan changed.
#[tokio::test]
async fn a_restarted_groups_review_judges_its_latest_plans_facts() {
    let a = setup().await;
    let (goal, session, markdown) = planning_group_one(&a).await;
    let (head, rest) = markdown.split_once("- Fact 1: ").unwrap();
    let (fact, rest) = rest.split_once(" — proved by:").unwrap();
    let changed = format!("{head}- Fact 1: Something else — proved by:{rest}");
    waits_then_approved(&a, &session, &changed).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;

    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let brief = a.reviews();
    let fact = fact.split(" (test:").next().unwrap();
    assert!(brief.contains(&format!("- 1: {fact}")), "{fact}: {brief}");
    assert!(!brief.contains("Something else"), "{brief}");
}

/// ANVIL-365 fact 11: a group's review is started with that group's approved plan and its own deviations, no other's.
#[tokio::test]
async fn a_groups_review_is_given_its_plan_and_its_own_deviations() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let deviate = async |text: &str| {
        let r = a.tool(&session, "record_deviation", json!({ "text": text }));
        assert_eq!(r.await.unwrap(), "recorded.");
    };
    deviate("a.txt holds one line").await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    assert_eq!(approve_planned(&a, &goal, 2).await, session);
    deviate("b.txt holds two lines").await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\nb\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = a.tool(&session, "complete_step", json!({ "id": "2.1" }));
    assert!(r.await.unwrap().starts_with("passed"));
    finished(&a, &session).await;

    let reviews = a.reviews();
    let briefs: Vec<String> = reviews
        .lines()
        .map(|l| {
            let l: Value = serde_json::from_str(l).unwrap();
            l["prompt"].as_str().unwrap().to_owned()
        })
        .collect();
    let [first, second] = briefs.as_slice() else {
        panic!("one review per group: {reviews}");
    };
    for (brief, step, not_step, own, other) in [
        (
            first,
            "Write a.txt",
            "Write b.txt",
            "a.txt holds one line",
            "b.txt holds two lines",
        ),
        (
            second,
            "Write b.txt",
            "Write a.txt",
            "b.txt holds two lines",
            "a.txt holds one line",
        ),
    ] {
        let (_, rest) = brief.split_once("<group_plan>").unwrap();
        let (plan, after) = rest.split_once("</group_plan>").unwrap();
        assert!(plan.contains(step) && !plan.contains(not_step), "{plan}");
        assert!(after.contains(own) && !brief.contains(other), "{brief}");
    }
}

/// finish_group starts the next group; when that relaunches the session (who drives it changed meanwhile), the answer
/// is lost with the old process, so the new one is told the group started.
#[tokio::test]
async fn a_session_relaunched_at_the_next_groups_start_is_told() {
    let a = setup().await;
    printing_cli(&a).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    // As if the queue had let the goal go while finish_group waited: no queue runs it, so the reader steers it again.
    sqlx::query("UPDATE terminals SET driver = 'unattended' WHERE id = ?")
        .bind(&session)
        .execute(&a.pool().await)
        .await
        .unwrap();
    finished(&a, &session).await;
    session_until(&a.base, &session, |s| s["state"] == "running").await;
    let driver: String = sqlx::query_scalar("SELECT driver FROM terminals WHERE id = ?")
        .bind(&session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(driver, "steered", "relaunched");
    shows(&a, &session, "[Anvil] Group 2 of").await;
}

/// What session `id`'s terminal shows (its screen, then its output) until it shows `until` or `wait` is up.
async fn screen_until(a: &Anvil, id: &str, until: &str, wait: Duration) -> String {
    let (_typed, keys) = tokio::sync::mpsc::unbounded_channel();
    let mut out = a
        .terminals
        .attach(id, keys)
        .await
        .expect("the session runs");
    let deadline = tokio::time::Instant::now() + wait;
    let mut seen = String::new();
    while !seen.contains(until)
        && let Ok(Some(output)) = tokio::time::timeout_at(deadline, out.recv()).await
    {
        let Output::Bytes(bytes) = output else {
            continue;
        };
        seen.push_str(&String::from_utf8_lossy(&bytes));
    }
    seen
}

/// The plan council sessions started so far, as the terminals list shows them.
async fn councils(a: &Anvil) -> Vec<Value> {
    let mut rx = stream(&a.base, "TerminalService/WatchTerminals", json!({})).await;
    let list = rx.recv().await.unwrap();
    list["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["purpose"] == "council")
        .cloned()
        .collect()
}

/// The goal's plan council, once it runs.
pub(crate) async fn council(a: &Anvil) -> Value {
    for _ in 0..300 {
        if let Some(c) = councils(a).await.pop() {
            return c;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no plan council started");
}

/// Reads `list` until what it says of `goal`'s start is `want` (null: not listed).
async fn starts(list: &mut tokio::sync::mpsc::UnboundedReceiver<Value>, goal: &str, want: Value) {
    let mut last = json!("nothing sent");
    let seen = async {
        while let Some(v) = list.recv().await {
            last = v["starts"]
                .as_array()
                .and_then(|all| all.iter().find(|s| s["goalId"] == goal))
                .cloned()
                .unwrap_or_default();
            if last == want {
                return;
            }
        }
    };
    // Out of time or the stream closed: either way the last list seen isn't the wanted one.
    let _ = tokio::time::timeout(Duration::from_secs(20), seen).await;
    assert_eq!(last, want);
}

/// ANVIL-390: what a goal's session header and its page offer is Anvil's answer, pushed with the sessions: the group
/// that can start, whether one ran before, and whether the queue will start it.
#[tokio::test]
async fn the_next_group_to_start_is_pushed_with_its_queue_place() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;
    let mut list = stream(&a.base, "TerminalService/WatchTerminals", json!({})).await;
    starts(&mut list, &goal, Value::Null).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", GROUPS).await;
    let first = json!({ "goalId": goal, "sessionId": session, "issueId": issue, "n": 1, "state": "not_started" });
    starts(&mut list, &goal, first.clone()).await;

    ready(&a, &issue).await;
    a.ok("WorkService/AddWork", json!({ "issueId": issue }))
        .await;
    let mut queued = first.clone();
    queued["queued"] = json!(true);
    starts(&mut list, &goal, queued).await;
    a.ok("WorkService/RemoveWork", json!({ "issueId": issue }))
        .await;
    starts(&mut list, &goal, first.clone()).await;

    assert_eq!(start_group_planning(&a, &goal, 1).await, session);
    starts(&mut list, &goal, Value::Null).await;
    // Cancelled, group 1 is the first start again; done, group 2 resumes the goal.
    a.ok(
        "TerminalService/CancelSession",
        json!({ "id": session, "group": 1 }),
    )
    .await;
    starts(&mut list, &goal, first.clone()).await;
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    let mut second = first;
    second["n"] = json!(2);
    second["state"] = json!("building");
    starts(&mut list, &goal, second).await;
}

/// A goal in setup, its facts accepted: the goal and its work session.
pub(crate) async fn at_plan(a: &Anvil) -> (String, String) {
    let issue = issue(a, true).await;
    let (goal, session) = start_setup(a, &issue).await;
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(a, &session, "facts").await;
    decide(a, &session, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));
    (goal, session)
}

/// What the waiting plan's card shows of the council.
pub(crate) async fn card(a: &Anvil, session: &str) -> Value {
    let p = waiting(a, session, "plan").await;
    let json: Value = serde_json::from_str(p["json"].as_str().unwrap()).unwrap();
    assert_eq!(json["groups"].as_array().unwrap().len(), 2, "{p}");
    json["council"].clone()
}

/// No plan card for `session`, looked at once a waiting council had been asked about several times.
async fn no_card(a: &Anvil, session: &str) {
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let p = proposals_until(&a.base, |_| true).await;
    assert!(p.iter().all(|p| p["sessionId"] != session), "{p:?}");
}

/// ANVIL-365 fact 5: propose_plan starts the plan council, and the plan reaches the reader only once the work session
/// has answered each of its challenges, its card showing both.
#[tokio::test]
async fn the_plan_council_reviews_before_the_reader() {
    let a = setup().await;
    a.council_reply(SILENT);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewSession": { "kind": "AGENT_KIND_CLAUDE", "model": "opus-9" } } }),
    )
    .await;
    let (goal, session) = at_plan(&a).await;
    let call = async |from: &str, name: &str, args: Value| {
        mcp(&a.socket(), &a.token(), from, name, args).await
    };

    // A plan Anvil refuses costs no council.
    let bad = PLAN.replace("Facts: 2", "Facts: 1");
    let r = call(&session, "propose_plan", json!({ "markdown": bad })).await;
    assert!(r.contains("Fact 2 is in no group"), "{r}");
    assert_eq!(councils(&a).await.len(), 0);

    let first = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let c = council(&a).await;
    let id = c["id"].as_str().unwrap().to_owned();
    // Linked to its goal as the list next goes out.
    let c = session_until(&a.base, &id, |s| s["goalId"] == goal.as_str()).await;
    assert_eq!(
        (c["kind"].as_str(), c["title"].as_str()),
        (Some("claude"), Some("Plan council: Speed up reviews")),
        "{c}"
    );
    let (cwd, argv): (String, String) =
        sqlx::query_as("SELECT cwd, argv FROM terminals WHERE id = ?")
            .bind(&id)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert!(argv.contains("opus-9"), "the setting's model: {argv}");
    assert!(
        cwd.contains(&goal),
        "the council reads the goal's worktree: {cwd}"
    );
    let prompt = c["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Use the council skill."),
        "its skill first: {prompt}"
    );
    assert!(
        prompt.contains("- 2: The reader sees a progress bar. Test: checked by hand")
            && prompt.contains(&format!("<goal_plan>\n{}\n</goal_plan>", PLAN.trim())),
        "{prompt}"
    );
    no_card(&a, &session).await;

    // It owes its report, as a review does.
    let r = stop_now(&a, &id, false).await;
    assert!(
        r["reason"]
            .as_str()
            .unwrap_or_default()
            .starts_with("nudged: owes record_council (1 of 2)"),
        "{r}"
    );
    let report = json!({ "challenges": ["Group 1 has no test.", "The bar\nneeds a store."] });
    let r = call(&session, "record_council", report.clone()).await;
    assert!(r.contains("only in a plan council session"), "{r}");
    let r = call(&id, "record_council", json!({ "challenges": [" "] })).await;
    assert!(r.contains("A challenge is blank"), "{r}");
    let r = call(&id, "record_council", report.clone()).await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = call(&id, "record_council", report).await;
    assert!(r.contains("recorded already"), "{r}");

    // The challenges are the open call's answer, and nothing reaches the reader yet.
    let r = first.await.unwrap();
    assert!(
        r.starts_with("challenged")
            && r.contains("- 1: Group 1 has no test.")
            && r.contains("- 2: The bar\n  needs a store."),
        "{r}"
    );
    let r = call(
        &session,
        "propose_plan",
        json!({ "markdown": PLAN, "resolutions": [{ "id": "1", "resolution": "Named its test." }] }),
    )
    .await;
    assert!(
        r.contains("- 2: The bar") && !r.contains("- 1: Group 1"),
        "the one missing is named: {r}"
    );
    let r = call(
        &session,
        "propose_plan",
        json!({ "markdown": PLAN, "resolutions": [{ "id": "7", "resolution": "?" }] }),
    )
    .await;
    assert!(r.contains("no challenge \"7\""), "{r}");
    no_card(&a, &session).await;

    let resolutions = json!([
        { "id": "1", "resolution": "Named its test." },
        { "id": "2", "resolution": "It has one: progress.ts." }
    ]);
    let revised = PLAN.replace("Virtualise the diff.", "Virtualise the whole diff.");
    let p = a.tool(
        &session,
        "propose_plan",
        json!({ "markdown": revised, "resolutions": resolutions }),
    );
    let shown = json!({ "reported": true, "challenges": [
        { "id": "1", "text": "Group 1 has no test.", "resolution": "Named its test." },
        { "id": "2", "text": "The bar\nneeds a store.", "resolution": "It has one: progress.ts." }
    ] });
    assert_eq!(card(&a, &session).await, shown);
    decide(&a, &session, "DECISION_DENY", "Smaller.", Value::Null).await;
    assert!(p.await.unwrap().starts_with("denied"));

    // Denied and revised, the plan goes straight back to the reader: one council per goal.
    let again = revised.replace("whole", "visible");
    let p = a.tool(&session, "propose_plan", json!({ "markdown": again }));
    assert_eq!(card(&a, &session).await, shown);
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
    assert_eq!(councils(&a).await.len(), 1);
    let got = get_goal(&a, &goal).await;
    let stage = got["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "council")
        .unwrap();
    assert!(
        stage["markdown"]
            .as_str()
            .unwrap()
            .contains("**Resolution:** Named its test."),
        "{stage}"
    );
    session_until(&a.base, &id, |s| s["state"] == "closed").await;

    // Nothing to challenge: the plan goes on at once.
    let a = setup().await;
    let (_, session) = at_plan(&a).await;
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    assert_eq!(
        card(&a, &session).await,
        json!({ "reported": true, "challenges": [] })
    );
}

/// ANVIL-431: the council can only miss a part of an issue it can read, so its first message names the goal's issue, or
/// the lane's: none closed or running separately.
#[tokio::test]
async fn the_plan_council_is_told_which_issues_the_goal_does() {
    let a = setup().await;
    a.council_reply(SILENT);
    let (goal, session) = at_plan(&a).await;
    let own = get_goal(&a, &goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let prompt = council(&a).await["prompt"].as_str().unwrap().to_owned();
    assert!(
        prompt.contains(&format!("does the whole of {own}: read it with")),
        "{prompt}"
    );

    let a = setup().await;
    a.council_reply(SILENT);
    let mut ids = three_issues(&a).await;
    ids.push(issue(&a, true).await);
    let lane = lane_with(
        &a,
        "Faster reviews",
        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": ids[1], "state": "closed", "evidenceKind": "note", "evidence": "Done." }),
    )
    .await;
    start_setup(&a, &ids[2]).await;
    let (_, session) = lane_setup(&a, &lane).await;
    facts_accepted(&a, &session).await;
    let plan = lane_plan(Some(&ids[0]), None);
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": plan }));
    let prompt = council(&a).await["prompt"].as_str().unwrap().to_owned();
    let both = format!("does the whole of {}, {}: read each with", ids[0], ids[3]);
    assert!(prompt.contains(&both), "{both}: {prompt}");
    for left in [&ids[1], &ids[2]] {
        assert!(!prompt.contains(left.as_str()), "{left}: {prompt}");
    }
}

/// While the plan council reads, the open propose_plan call is what the setup session owed: it may stop, and no nudge is
/// counted. A call that dropped leaves it owing the proposal, though the council still reads.
#[tokio::test]
async fn a_setup_session_owes_nothing_while_its_council_reads() {
    let a = setup().await;
    a.council_reply(SILENT);
    let (goal, session) = at_plan(&a).await;
    let open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let id = council(&a).await["id"].as_str().unwrap().to_owned();
    // Three: two nudges, then the inbox card.
    for _ in 0..3 {
        assert_eq!(stop_now(&a, &session, false).await, json!({}));
    }
    let history = goal_history(&a, &goal).await;
    assert!(
        history.iter().all(|h| !h.starts_with("nudged")),
        "{history:?}"
    );

    open.abort();
    // The MCP server gives a closed connection's calls 5 s to answer before it cancels them.
    let mut r = json!({});
    for _ in 0..60 {
        r = stop_now(&a, &session, false).await;
        if r["decision"] == "block" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        r["reason"]
            .as_str()
            .unwrap_or_default()
            .starts_with("nudged: owes proposal (1 of 2)"),
        "{r}"
    );
    let s = session_until(&a.base, &id, |_| true).await;
    assert_eq!(s["state"], "running", "the council still reads: {s}");
}

/// ANVIL-365 fact 5: the council never stands between the reader and the plan. However it ends without a report, the
/// same plan goes to the reader, marked so.
#[tokio::test]
async fn a_silent_council_never_holds_the_plan() {
    let unreported = json!({ "reported": false, "challenges": [] });
    let silent = async |a: &Anvil| {
        a.council_reply(SILENT);
        let (goal, session) = at_plan(a).await;
        let open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
        let id = council(a).await["id"].as_str().unwrap().to_owned();
        (goal, session, id, open)
    };

    // Paused it still holds the plan; the reader's Stop lets it go.
    let a = setup().await;
    let (_, session, id, _open) = silent(&a).await;
    a.ok("TerminalService/PauseSession", json!({ "id": id }))
        .await;
    session_until(&a.base, &id, |s| s["state"] == "paused").await;
    no_card(&a, &session).await;
    a.ok("TerminalService/CancelSession", json!({ "id": id }))
        .await;
    assert_eq!(card(&a, &session).await, unreported);

    // Two nudges spent: it is ended.
    let a = setup().await;
    let (_, session, id, _open) = silent(&a).await;
    for _ in 0..2 {
        assert_eq!(stop_now(&a, &id, false).await["decision"], "block");
    }
    assert_eq!(stop_now(&a, &id, false).await, json!({}));
    session_until(&a.base, &id, |s| s["state"] == "cancelled").await;
    assert_eq!(card(&a, &session).await, unreported);

    // Past the review time limit (120 minutes when unset), with no propose_plan call open: the deadline is the goals
    // actor's. The call made again then puts the plan up.
    let (a, at) = setup_at(0).await;
    let (_, session, id, open) = silent(&a).await;
    open.abort();
    at.store(120 * 60_000 - 1, std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let s = session_until(&a.base, &id, |_| true).await;
    assert_eq!(s["state"], "running", "not before its limit: {s}");
    at.store(120 * 60_000, std::sync::atomic::Ordering::SeqCst);
    session_until(&a.base, &id, |s| s["state"] == "cancelled").await;
    let _again = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    assert_eq!(card(&a, &session).await, unreported);

    // Its CLI keeps exiting (review sessions run pi here), and it is not left to report later.
    let a = setup().await;
    a.council_reply(SILENT);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": "sh -c 'exit 3'" } } }),
    )
    .await;
    let (_, session) = at_plan(&a).await;
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    assert_eq!(card(&a, &session).await, unreported);
    let id = council(&a).await["id"].as_str().unwrap().to_owned();
    session_until(&a.base, &id, |s| s["state"] == "cancelled").await;

    // It can't start: its settings can't be read.
    let a = setup().await;
    let (_, session) = at_plan(&a).await;
    sqlx::query("ALTER TABLE settings RENAME TO settings_away")
        .execute(&a.pool().await)
        .await
        .unwrap();
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    assert_eq!(card(&a, &session).await, unreported);
    assert_eq!(councils(&a).await.len(), 0);

    // A goal cancelled while its council reads takes the council with it.
    let a = setup().await;
    let (_, session, id, _open) = silent(&a).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    session_until(&a.base, &id, |s| s["state"] == "cancelled").await;
}

/// The goal's PR on the mock, merged at `head`.
fn merge_at(shared: &support::Shared, head: &str) {
    let mut f = shared.lock().unwrap();
    f.prs[0]["head"]["sha"] = json!(head);
    f.prs[0]["merged"] = json!(true);
    f.prs[0]["state"] = json!("closed");
}

/// A fix the woken session committed and the final gate hadn't pushed yet is not in the merge: its branch stays when the
/// goal's worktree goes, and the inbox names the commit. A branch the merge has whole goes.
#[tokio::test]
async fn commits_a_merge_left_out_keep_their_branch() {
    for late in [true, false] {
        let a = setup().await;
        let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
        pass_gate(&a, &session).await;
        let branch = git(&wt, &["branch", "--show-current"]);
        merge_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
        if late {
            std::fs::write(wt.join("late.txt"), "late\n").unwrap();
            git(&wt, &["add", "late.txt"]);
            git(&wt, &["commit", "-q", "-m", "Answer the comment"]);
        }
        let got = get_goal(&a, &goal).await;
        assert_eq!(got["goal"]["progress"], "done", "{got}");
        assert!(!wt.exists(), "the worktree goes");
        let left = git(a.work.path(), &["branch", "--list", &branch]);
        let told = crate::work_queue::threads(&a, "Commits missed the merge").await;
        assert_eq!(left.is_empty(), !late, "{left:?}");
        assert_eq!(told.len(), usize::from(late), "{told:?}");
        if late {
            assert!(told[0]["closed"].is_null(), "{}", told[0]);
            let about: String =
                sqlx::query_scalar("SELECT goal_id FROM inbox_threads WHERE id = ?")
                    .bind(told[0]["id"].as_str().unwrap())
                    .fetch_one(&a.pool().await)
                    .await
                    .unwrap();
            assert_eq!(about, "", "no goal's end closes it unread");
            assert!(
                told[0].to_string().contains("Answer the comment"),
                "{}",
                told[0]
            );
        }
    }
}

/// A group cancelled after its review and built again in the same session is reviewed again.
#[tokio::test]
async fn a_restarted_group_is_reviewed_again() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    let build = async |text: &str| {
        std::fs::write(wt.join("b.txt"), text).unwrap();
        git(&wt, &["add", "b.txt"]);
        git(&wt, &["commit", "-q", "-m", "Add b"]);
        let r = mcp_call(&a, &session, "complete_step", json!({ "id": "2.1" })).await;
        assert!(r.starts_with("passed"), "{r}");
        finish(&a, &session, "").await
    };
    approve_planned(&a, &goal, 2).await;
    a.review_reply(FINDING);
    let r = build("b\n").await;
    assert!(r.contains("record_verdicts"), "{r}");
    assert_eq!(a.reviews().lines().count(), 2);
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(start_group(&a, &goal, 2).await, session, "the same session");
    let r = build("another b\n").await;
    assert_eq!(a.reviews().lines().count(), 3, "its new code: {r}");
}

/// The goal's one session can always come back while its goal goes on: cancelled after the last group, it resumes and passes
/// the final gate; one that keeps exiting resumes, by hand or at a group's start. Once the goal is over it stays ended.
#[tokio::test]
async fn a_goals_work_session_comes_back_while_its_goal_goes_on() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    // Group 2 cancelled: the session goes on, then keeps exiting. The group's start brings it back.
    let id = json!({ "id": session });
    a.ok("TerminalService/CancelSession", id.clone()).await;
    a.terminals.end(&session, "crashing").await.unwrap();
    session_until(&a.base, &session, |s| s["running"] != true).await;
    assert_eq!(start_group(&a, &goal, 2).await, session);
    session_until(&a.base, &session, |s| {
        s["state"] == "running" && s["running"] == true
    })
    .await;

    a.terminals.end(&session, "crashing").await.unwrap();
    let back = |s: &Value| s["resumable"] == true && s["running"] != true;
    session_until(&a.base, &session, back).await;
    a.ok("TerminalService/ResumeSession", id.clone()).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp_call(&a, &session, "complete_step", json!({ "id": "2.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    finished(&a, &session).await;

    a.ok("TerminalService/CancelSession", id.clone()).await;
    session_until(&a.base, &session, |s| s["state"] == "cancelled" && back(s)).await;
    a.ok("TerminalService/ResumeSession", id.clone()).await;
    session_until(&a.base, &session, |s| s["running"] == true).await;
    pass_gate(&a, &session).await;

    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "Enough." }),
    )
    .await;
    session_until(&a.base, &session, |s| {
        s["running"] != true && s["resumable"] != true
    })
    .await;
    let why = a.refused("TerminalService/ResumeSession", id).await;
    assert!(why.contains("goal is over"), "{why}");
}

/// Restart ends a building session's CLI and resumes its conversation; the group, its ticks, its branch and its unsaved
/// files stay.
#[tokio::test]
async fn restarting_a_session_keeps_its_running_group() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("unsaved.txt"), "mine\n").unwrap();
    let head = git(&wt, &["rev-parse", "HEAD"]);
    session_until(&a.base, &session, |s| s["running"] == true).await;
    let argv = async || -> String {
        sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap()
    };
    assert!(!argv().await.contains("--resume"));

    // Anvil had given up on its stalled model: the reader's Restart starts that count afresh, as Pause and Resume do.
    let gave_up = StallState {
        since_ms: Some(1),
        retries: 2,
        gave_up: true,
        retry_ms: Some(1),
    };
    a.terminals.set_stall(&session, gave_up).await.unwrap();

    let id = json!({ "id": session });
    a.ok("TerminalService/RestartSession", id.clone()).await;
    let stall: (Option<i64>, i64, i64) = sqlx::query_as(
        "SELECT stall_since_ms, stall_retries, stall_gave_up FROM terminals WHERE id = ?",
    )
    .bind(&session)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(stall, (None, 0, 0));
    assert!(argv().await.contains("--resume"), "the same conversation");
    let s = session_until(&a.base, &session, |_| true).await;
    assert!(s["state"] == "running" && s["running"] == true, "{s}");
    let g = group(&get_goal(&a, &goal).await, 1);
    assert_eq!(g["state"], "running", "{g}");
    assert_eq!(g["sessionId"], session);
    for step in g["steps"].as_array().unwrap() {
        assert!(step["doneMs"].is_string(), "its ticks stay: {g}");
    }
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), head);
    assert!(wt.join("unsaved.txt").exists());

    a.ok("TerminalService/PauseSession", id.clone()).await;
    let why = a.refused("TerminalService/RestartSession", id).await;
    assert!(why.contains("Only a running session"), "{why}");
}

/// Cancel drops the group the reader was asked about, never one that started, or another that took its place, since.
#[tokio::test]
async fn cancel_drops_only_the_group_it_names() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let wt = worktree(&a, &goal, 1);
    let head = git(&wt, &["rev-parse", "HEAD"]);
    session_until(&a.base, &session, |s| s["group"] == 1).await;
    let cancel = |n: i32| json!({ "id": session, "group": n });
    for n in [0, 2] {
        let why = a.refused("TerminalService/CancelSession", cancel(n)).await;
        assert!(why.contains("group 1"), "{why}");
        assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "running");
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]), head);
    }
    a.ok("TerminalService/CancelSession", cancel(1)).await;
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "not_started");
    // It builds none now: the goals server's answer comes just after the cancelled row.
    session_until(&a.base, &session, |s| {
        s["state"] == "cancelled" && s.get("group").is_none()
    })
    .await;
}

/// A goal's fact is the reader's to change: the point of contact can't accept a correction that rewords one.
#[tokio::test]
async fn the_contact_never_accepts_a_correction() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let contact = contact(&a).await;
    let old = "The Changes tab scrolls smoothly.";
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "Anything goes.", "replaces": old }),
    )
    .await;
    let correction = get_goal(&a, &goal).await["corrections"][0]["issueId"].clone();
    let args = json!({ "goal": goal, "correction": correction, "decision": "approve", "feedback": "Fine." });
    let r = mcp_call(&a, &contact, "decide", args).await;
    assert!(!r.starts_with("accepted"), "{r}");
    let got = get_goal(&a, &goal).await;
    assert!(got["corrections"][0]["accepted"].is_null(), "{got}");
}

/// The PR of a goal whose groups are all closed, closed without a merge: nothing is left to build, so its worktree goes and
/// its session rests.
#[tokio::test]
async fn a_finished_goals_pr_closed_unmerged_removes_its_worktree() {
    let a = setup().await;
    let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
    shared.lock().unwrap().prs[0]["state"] = json!("closed");
    // Also one a line waits for.
    a.terminals.wake(&session, "[Anvil] later.").await.unwrap();
    get_goal(&a, &goal).await;
    assert!(!wt.exists());
    session_until(&a.base, &session, |s| {
        s["state"] == "awaiting" && s["running"] != true
    })
    .await;
}

/// A review the reader runs on the pull request after the gate passed gets its verdicts too: the woken session records them
/// first.
#[tokio::test]
async fn verdicts_on_a_review_after_the_gate_are_kept() {
    let a = setup().await;
    let (goal, _, _, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    let verdicts = json!({ "report": "1. Confirmed: the late review's finding.", "accepted": 1 });
    let r = mcp_call(&a, &session, "record_verdicts", verdicts).await;
    assert!(r.starts_with("recorded"), "{r}");
    let got = get_goal(&a, &goal).await.to_string();
    assert!(got.contains("the late review's finding"), "{got}");
    let r = mcp_call(&a, &session, "final_gate", json!({})).await;
    assert!(r.starts_with("passed"), "still passed: {r}");
}

/// Resting stops the CLI, which would drop what the reader has typed and not sent: the session stays up until it is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_unsent_text_does_not_rest() {
    use std::sync::atomic::Ordering;
    let real = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    let (a, at) = setup_at(real()).await;
    printing_cli(&a).await;
    let (_, _, _, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    let mut view = crate::terminals::view(&a.base, &session).await;
    crate::terminals::type_in(&mut view, "half a thought").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    at.store(real() + 70_000, Ordering::SeqCst);
    // As long as an idle session takes to rest.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let state = async || {
        a.terminals
            .purpose_state(&session)
            .await
            .unwrap()
            .unwrap()
            .1
    };
    assert_eq!(state().await, "running", "its text isn't sent");
    crate::terminals::type_in(&mut view, "\r").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    at.store(real() + 70_000, Ordering::SeqCst);
    session_until(&a.base, &session, |s| s["state"] == "awaiting").await;
}

/// Anvil stopped after the goal's PR opened and before it was recorded: the group's close takes that PR, since Forgejo
/// refuses a second one for the branch.
#[tokio::test]
async fn a_close_takes_the_pr_open_already_on_its_branch() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    sqlx::query("UPDATE goal_groups SET pr_number = NULL, pr_url = '' WHERE goal_id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    shared.lock().unwrap().refuse.insert(
        "POST /api/v1/repos/rh/anvil/pulls".into(),
        (409, "pull request already exists for these targets".into()),
    );
    finished(&a, &session).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        group(&got, 1)["prUrl"],
        "http://forge.test/rh/anvil/pulls/1",
        "{got}"
    );
    assert_eq!(shared.lock().unwrap().prs.len(), 1);
}

/// The final gate reads nothing from origin in the goals' loop, where a remote that hangs would stop every goal.
#[tokio::test]
async fn the_final_gate_fetches_nothing() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp_call(&a, &session, "complete_step", json!({ "id": "2.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    finished(&a, &session).await;
    git(&wt, &["remote", "set-url", "origin", "/no/such/origin.git"]);
    pass_gate(&a, &session).await;
}

/// The one notice with this subject, and whether it is closed.
async fn notice_closed(a: &Anvil, subject: &str) -> bool {
    let told = crate::work_queue::threads(a, subject).await;
    assert_eq!(told.len(), 1, "{told:?}");
    told[0]["closed"] == true
}

/// "A session stopped while it owed…" waits for the reader until the session does what it owed.
#[tokio::test]
async fn settled_when_the_session_does_what_it_owed() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    // Two nudges, then the notice.
    for _ in 0..3 {
        stop_now(&a, &session, false).await;
    }
    let subject = "A session stopped while it owed complete_step 1.1";
    let told = crate::work_queue::threads(&a, subject).await;
    assert_eq!(told[0]["waiting"], true, "{told:?}");
    assert!(!notice_closed(&a, subject).await);

    group_one_done(&a, &goal, &session, "a\n").await;
    assert!(notice_closed(&a, subject).await);
}

/// "Tests can't run" closes once a run reaches the container, also when Anvil restarted meanwhile: the notice here is
/// one this Anvil never posted for an outage it saw.
#[tokio::test]
async fn settled_when_a_run_reaches_the_container() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let subject = "Tests can't run: their container could not start";
    let run = async || {
        a.tool(&session, "run_tests", json!({ "command": "true" }))
            .await
            .unwrap()
    };
    let down = "echo 'scripts/in-container.sh: Docker is not running' >&2\nexit 3";
    fake_container(a.work.path(), down);
    assert!(run().await.starts_with("failed"));
    assert!(!notice_closed(&a, subject).await);
    fake_container(a.work.path(), "exec \"$@\"");
    assert!(run().await.starts_with("passed"));
    assert!(notice_closed(&a, subject).await);

    let cwd = a.work.path().display().to_string();
    let tests = anvil_server::local::inbox::Settles::Tests;
    a.inbox
        .notice(
            &cwd,
            tests,
            true,
            "Before the restart",
            "Down.".into(),
            vec![],
        )
        .await
        .unwrap();
    assert!(!notice_closed(&a, "Before the restart").await);
    assert!(run().await.starts_with("passed"));
    assert!(notice_closed(&a, "Before the restart").await);
}

/// Commits a merge left out: Anvil can't tell when the reader is done with them, so the notice says that only they
/// close it, and it waits past the goal's end.
#[tokio::test]
async fn only_the_reader_closes_commits_that_missed_the_merge() {
    let a = setup().await;
    let (goal, shared, wt, session) = last_close_on_forgejo(&a).await;
    pass_gate(&a, &session).await;
    merge_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
    std::fs::write(wt.join("late.txt"), "late\n").unwrap();
    git(&wt, &["add", "late.txt"]);
    git(&wt, &["commit", "-q", "-m", "Answer the comment"]);
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    let left = || crate::work_queue::threads(&a, "Commits missed the merge");
    let told = left().await;
    assert_eq!(told[0]["waiting"], true, "{told:?}");
    assert!(
        told[0].to_string().contains("only you close this thread"),
        "{told:?}"
    );
    a.ok(
        "InboxService/CloseThread",
        json!({ "threadId": told[0]["id"] }),
    )
    .await;
    assert_eq!(left().await[0]["closed"], true);
}

/// "Ready to merge" asks the reader unless the point of contact is the one woken to merge it: "merges PRs" and
/// Orchestrate on, the item from the queue and not marked "I merge this one", and a CI run that passed, which the
/// contact's merge gate needs.
#[tokio::test]
async fn ready_to_merge_asks_only_when_the_reader_merges() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        ContactMerges,
        MergesOff,
        OrchestrateOff,
        Marked,
        NotQueued,
        NoCi,
    }
    for case in [
        Case::ContactMerges,
        Case::MergesOff,
        Case::OrchestrateOff,
        Case::Marked,
        Case::NotQueued,
        Case::NoCi,
    ] {
        let a = setup().await;
        let (shared, wt, session) = gated_with_a_workflow(&a).await;
        let agents = json!({ "contact": "AGENT_KIND_CLAUDE", "contactDecides": true,
                             "contactMerges": case != Case::MergesOff });
        let forge = git(a.work.path(), &["config", "remote.origin.url"]);
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "forgejoBaseUrl": forge.trim_end_matches("/rh/anvil.git"), "agents": agents } }),
        )
        .await;
        let on = json!({ "cwd": a.work.path(), "on": true });
        let r = a.ok("WorkService/SetOrchestration", on).await;
        let contact = r["sessionId"].as_str().unwrap().to_owned();
        session_until(&a.base, &contact, |s| s["running"] == true).await;
        if case == Case::OrchestrateOff {
            let off = json!({ "cwd": a.work.path(), "on": false });
            a.ok("WorkService/SetOrchestration", off).await;
        }
        if case != Case::NotQueued {
            sqlx::query(
                "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms, reader_merges) \
                 SELECT issue_id, cwd, 0, 'done', id, 0, ? FROM goals WHERE session_id = ?",
            )
            .bind(case == Case::Marked)
            .bind(&session)
            .execute(&a.pool().await)
            .await
            .unwrap();
        }
        let ci = if case == Case::NoCi { "" } else { "success" };
        ci_at(&shared, &git(&wt, &["rev-parse", "HEAD"]), ci);
        write_description(&a, &session).await;
        for _ in 0..3 {
            a.notify.check().await.unwrap();
        }
        let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
        assert_eq!(ready.len(), 1, "{case:?}: {ready:?}");
        assert_eq!(
            ready[0]["waiting"] == true,
            case != Case::ContactMerges,
            "{case:?}: {}",
            ready[0]
        );
    }
}

/// A merge on the forge: a commit pushed to the bare origin's main from elsewhere, which the mock Forgejo names as
/// main's head. The commit.
fn merged_elsewhere(a: &Anvil, shared: &support::Shared) -> String {
    let other = a.dir.path().join("elsewhere");
    let bare = a.dir.path().join("origin.git");
    git(
        a.dir.path(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.email", ME]);
    git(&other, &["config", "user.name", "Me"]);
    git(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "Another PR"],
    );
    git(&other, &["push", "-q", "origin", "main"]);
    let sha = git(&other, &["rev-parse", "HEAD"]);
    main_at(shared, &sha);
    sha
}

fn main_at(shared: &support::Shared, sha: &str) {
    shared.lock().unwrap().branches.insert(
        "rh/anvil:main".into(),
        json!({ "name": "main", "commit": { "id": sha } }),
    );
}

/// `repo`'s fetches from its origin fail from here on.
fn unreachable_origin(a: &Anvil, repo: &Path) {
    let bare = a.dir.path().join("origin.git");
    git(
        repo,
        &[
            "config",
            "--unset",
            &format!("url.{}.insteadOf", bare.display()),
        ],
    );
    let url = git(repo, &["config", "remote.origin.url"]);
    git(repo, &["config", "url./no/such/origin.git.insteadOf", &url]);
}

/// A PR merged on the forge while a work session runs: the watcher fetches main, so the session (whose sandbox can't
/// fetch) finds the merge at `origin/main`. Only that ref moves, in every clone with a live goal, and a fetch that
/// fails holds up nothing else.
#[tokio::test]
async fn a_merge_on_the_forge_moves_the_clones_origin_main() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    start_group(&a, &goal, 1).await;
    let (work, wt) = (a.work.path(), worktree(&a, &goal, 1));
    let second = a.dir.path().join("second");
    git(
        a.dir.path(),
        &[
            "clone",
            "-q",
            work.to_str().unwrap(),
            second.to_str().unwrap(),
        ],
    );
    let url = git(work, &["config", "remote.origin.url"]);
    let bare = a.dir.path().join("origin.git");
    git(&second, &["remote", "set-url", "origin", &url]);
    git(
        &second,
        &["config", &format!("url.{}.insteadOf", bare.display()), &url],
    );
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('second', 'i', 'second', 'Second', ?, 'claude', 'ready', 0, 0)",
    )
    .bind(second.to_str().unwrap())
    .execute(&a.pool().await)
    .await
    .unwrap();
    let left_alone = || {
        [
            git(work, &["rev-parse", "main"]),
            git(
                work,
                &["status", "--porcelain", "--branch", "--untracked-files=no"],
            )
            .split("...")
            .next()
            .unwrap()
            .to_owned(),
            git(&wt, &["rev-parse", "HEAD"]),
            git(&second, &["rev-parse", "main"]),
        ]
    };
    let before = left_alone();

    let merge = merged_elsewhere(&a, &shared);
    assert_ne!(git(&wt, &["rev-parse", "origin/main"]), merge);
    a.notify.check().await.unwrap();
    assert_eq!(git(&wt, &["rev-parse", "origin/main"]), merge);
    assert_eq!(git(&second, &["rev-parse", "origin/main"]), merge);
    assert_eq!(left_alone(), before, "only origin/main moves");

    // Origin can't be reached: main's red run at its next head is still recorded.
    unreachable_origin(&a, work);
    let next = "f".repeat(40);
    main_at(&shared, &next);
    {
        let mut f = shared.lock().unwrap();
        f.green = false;
        f.runs.insert(
            next.clone(),
            vec![
                json!({ "id": 7, "index_in_repo": 7, "workflow_id": "main.yml", "event": "push",
                         "title": "Merge", "commit_sha": next }),
            ],
        );
        f.jobs.insert(
            7,
            vec![json!({ "id": 70, "run_id": 7, "name": "test", "status": "failure", "attempt": 1, "steps": [] })],
        );
    }
    a.notify.check().await.unwrap();
    let cards: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE action = 'ci_card' AND subject_id = 'rh/anvil:main' \
         AND json_extract(to_json, '$.sha') = ?",
    )
    .bind(&next)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(cards, 1);
    assert_eq!(git(&wt, &["rev-parse", "origin/main"]), merge);
}

/// `merge_pr` on Forgejo: `origin/main` has the merge when the tool answers, with no look by the watcher, so a session
/// told next to take main finds it. A fetch that fails leaves the merge as it is.
#[tokio::test]
async fn merge_pr_on_forgejo_moves_origin_main_before_it_answers() {
    for reachable in [true, false] {
        let a = setup().await;
        let (shared, wt, session) = gated_with_a_workflow(&a).await;
        let forge = git(a.work.path(), &["config", "remote.origin.url"]);
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "forgejoBaseUrl": forge.trim_end_matches("/rh/anvil.git"),
                                  "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true,
                                              "contactMerges": true } } }),
        )
        .await;
        let contact = start_repo(&a, "claude", a.work.path()).await;
        let pool = a.pool().await;
        sqlx::query(
            "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms) \
             SELECT issue_id, cwd, 0, 'done', id, 0 FROM goals WHERE session_id = ?",
        )
        .bind(&session)
        .execute(&pool)
        .await
        .unwrap();
        let issue: String = sqlx::query_scalar("SELECT issue_id FROM work_queue")
            .fetch_one(&pool)
            .await
            .unwrap();
        write_description(&a, &session).await;
        ci_at(&shared, &git(&wt, &["rev-parse", "HEAD"]), "success");
        let old = git(a.work.path(), &["rev-parse", "origin/main"]);
        let merge = merged_elsewhere(&a, &shared);
        if !reachable {
            unreachable_origin(&a, a.work.path());
        }
        let args = json!({ "issue": issue, "reason": "Green and reviewed." });
        let r = mcp_call(&a, &contact, "merge_pr", args).await;
        assert!(r.starts_with("merged:"), "{r}");
        let now = git(a.work.path(), &["rev-parse", "origin/main"]);
        assert_eq!(now, if reachable { merge } else { old });
    }
}

/// A goal's session never writes the repository's `.git` (ANVIL-421): Anvil makes its commits, as the repository's git
/// identity, and a refusal leaves the index as it was.
#[tokio::test]
async fn a_session_commits_through_anvil() {
    let a = setup().await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let commit = async |args: Value| a.tool(&session, "commit", args).await.unwrap();
    let head = || git(&wt, &["rev-parse", "HEAD"]);
    let write = |name: &str, text: &str| std::fs::write(wt.join(name), text).unwrap();
    let status = || git(&wt, &["status", "--porcelain"]);

    // Everything: new, changed and deleted files, with the message as given.
    write("a.txt", "a\n");
    std::fs::remove_file(wt.join("README")).unwrap();
    let r = commit(json!({ "message": "Add a\n\n# Why\nIt was missing." })).await;
    assert!(r.starts_with("committed"), "{r}");
    assert_eq!(
        git(&wt, &["log", "-1", "--format=%an <%ae>|%cn <%ce>|%B"]),
        format!("Me <{ME}>|Me <{ME}>|Add a\n\n# Why\nIt was missing.")
    );
    let changed = || git(&wt, &["show", "--name-status", "--format=", "HEAD"]);
    assert_eq!(changed(), "D\tREADME\nA\ta.txt");
    assert_eq!(status(), "");

    // Chosen paths: only they go in, whatever was staged before. Text like a conflict's markers is no conflict.
    write("b.txt", "<<<<<<< ours\n=======\n>>>>>>> theirs\n");
    write("c.txt", "c\n");
    git(&wt, &["add", "c.txt"]);
    let r = commit(json!({ "message": "Add b", "paths": ["b.txt"] })).await;
    assert!(r.starts_with("committed"), "{r}");
    assert_eq!(changed(), "A\tb.txt");
    assert_eq!(status(), "?? c.txt");

    // Each refusal commits and stages nothing.
    let at = head();
    let nested = wt.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    let me = ["-c", "user.name=N", "-c", "user.email=n@example.com"];
    let first = ["commit", "-q", "--allow-empty", "-m", "Nested"];
    git(&nested, &[&me[..], &first[..]].concat());
    for (args, why) in [
        (json!({ "message": "Add all" }), "nested"),
        (json!({ "message": " " }), "message"),
        (json!({ "message": "X", "paths": "c.txt" }), "paths"),
        (json!({ "message": "X", "paths": ["gone.txt"] }), "gone.txt"),
        (
            json!({ "message": "X", "paths": ["a.txt"] }),
            "Nothing to commit",
        ),
        (
            json!({ "message": "X\n\nco-authored-by: Bot <bot@example.com>", "paths": ["c.txt"] }),
            "Co-Authored-By",
        ),
    ] {
        let r = commit(args).await;
        assert!(r.contains(why) && !r.starts_with("committed"), "{why}: {r}");
        assert_eq!(
            (head(), status()),
            (at.clone(), "?? c.txt\n?? nested/".into())
        );
    }
    std::fs::remove_dir_all(&nested).unwrap();

    // While Anvil works in the worktree (finish_group, final_gate and run_tests hold the goal alike).
    fake_container(a.work.path(), "exec \"$@\"");
    let running = a.tool(&session, "run_tests", json!({ "command": "sleep 600" }));
    session_until(&a.base, &session, |s| s["finishing"] == "tests").await;
    for tool in ["commit", "merge_main"] {
        let args = json!({ "message": "Add c" });
        let r = a.tool(&session, tool, args).await.unwrap();
        assert!(r.contains("busy"), "{tool}: {r}");
    }
    assert_eq!(head(), at);
    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    running.await.unwrap();
    let r = commit(json!({ "message": "Add c" })).await;
    assert!(r.starts_with("committed"), "{r}");
}

/// `merge_main` merges the default branch as origin has it (on Local, the local one), never a ref only named like it.
/// A conflict stays in the files; `commit` ends the merge once no marker is left.
#[tokio::test]
async fn merge_main_leaves_a_conflict_for_the_session_to_resolve() {
    for forgejo in [true, false] {
        let a = setup().await;
        repository(&a);
        let _shared = match forgejo {
            true => Some(on_forgejo(&a).await),
            false => None,
        };
        let (goal, _) = ready_here(&a, GROUPS).await;
        let session = start_group(&a, &goal, 1).await;
        let (work, wt) = (a.work.path(), worktree(&a, &goal, 1));
        let tool = async |name: &str, args: Value| a.tool(&session, name, args).await.unwrap();
        let merge = async || tool("merge_main", json!({})).await;
        let commit = async |args: Value| tool("commit", args).await;
        let on_main = |name: &str, text: &str| {
            std::fs::write(work.join(name), text).unwrap();
            git(work, &["add", name]);
            git(work, &["commit", "-q", "-m", "On main"]);
            if forgejo {
                git(work, &["push", "-q", "origin", "refs/heads/main"]);
            }
        };
        let parents = || git(&wt, &["log", "-1", "--format=%P"]).split(' ').count();

        let r = merge().await;
        assert!(r.contains("up to date"), "{r}");

        // A tag with the branch's name is another commit: the merge takes the branch's.
        git(work, &["tag", "main"]);
        git(work, &["tag", "origin/main"]);
        on_main("m.txt", "m\n");
        std::fs::write(wt.join("a.txt"), "ours\n").unwrap();
        let r = merge().await;
        assert!(r.contains("a.txt") && !wt.join("m.txt").exists(), "{r}");
        commit(json!({ "message": "Add a" })).await;
        let r = merge().await;
        assert!(r.starts_with("merged"), "{r}");
        assert!(wt.join("m.txt").exists());
        assert_eq!(parents(), 2);

        // A file with text like markers merges cleanly beside the conflict: only a.txt holds the commit back.
        on_main("marked.txt", "<<<<<<< ours\n=======\n>>>>>>> theirs\n");
        on_main("a.txt", "theirs\n");
        let r = merge().await;
        assert!(r.contains("onflict") && r.contains("a.txt"), "{r}");
        let text = std::fs::read_to_string(wt.join("a.txt")).unwrap();
        assert!(text.contains("ours") && text.contains("theirs"), "{text}");
        let r = merge().await;
        assert!(r.contains("under way"), "{r}");
        let message = json!({ "message": "Merge main" });
        let r = commit(message.clone()).await;
        assert!(r.contains("conflict markers") && r.contains("a.txt"), "{r}");
        assert!(!r.contains("marked.txt"), "{r}");
        std::fs::write(wt.join("a.txt"), "both\n").unwrap();
        let r = commit(json!({ "message": "Merge main", "paths": ["a.txt"] })).await;
        assert!(r.contains("whole"), "{r}");
        let r = commit(message).await;
        assert!(r.starts_with("committed"), "{r}");
        assert_eq!(parents(), 2);
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
        let r = merge().await;
        assert!(r.contains("up to date"), "{r}");
    }
}

/// A tool call from `session`, answered at once: one that waits for the reader instead fails here.
async fn at_once(a: &Anvil, session: &str, name: &str, args: Value) -> String {
    tokio::time::timeout(
        Duration::from_secs(20),
        mcp(&a.socket(), &a.token(), session, name, args),
    )
    .await
    .unwrap_or_else(|_| panic!("{name} waits instead of answering"))
}

/// A goal the repository session sets up itself (ANVIL-451), with no work session: the goal, the repository session
/// and the issue.
pub(crate) async fn session_free(a: &Anvil) -> (String, String, String) {
    let issue = issue(a, true).await;
    let repo = start_repo(a, "claude", a.work.path()).await;
    let args = json!({ "issue": issue, "set_up_here": true });
    let goal = created(&at_once(a, &repo, "goal_create", args).await);
    let got = get_goal(a, &goal).await;
    assert_eq!(
        got["goal"]["sessionId"].as_str().unwrap_or_default(),
        "",
        "no work session: {got}"
    );
    assert_eq!(got["goal"]["setupBy"], "GOAL_SETUP_BY_REPOSITORY", "{got}");
    (goal, repo, issue)
}

/// The facts and `plan` proposed for `goal` from `repo` and approved: the plan's answer.
async fn through_plan_from(a: &Anvil, repo: &str, goal: &str, plan: &str) -> String {
    let f = a.tool(
        repo,
        "propose_facts",
        json!({ "goal": goal, "facts": facts() }),
    );
    waiting(a, repo, "facts").await;
    decide(a, repo, "DECISION_APPROVE", "", accepted()).await;
    let got = f.await.unwrap();
    assert!(
        got.starts_with("accepted") && got.contains("a progress bar"),
        "the edit returns to the proposer: {got}"
    );
    let p = a.tool(
        repo,
        "propose_plan",
        json!({ "goal": goal, "markdown": plan }),
    );
    waiting(a, repo, "plan").await;
    decide(a, repo, "DECISION_APPROVE", "", Value::Null).await;
    p.await.unwrap()
}

/// How many work sessions ever started.
async fn work_sessions(a: &Anvil) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM terminals WHERE purpose = 'work'")
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// ANVIL-451: the repository session creates a goal with no work session, goes straight to the facts, and each card's
/// answer returns to it. The approved plan makes the goal ready and starts nothing.
#[tokio::test]
async fn a_session_free_setup_is_decided_from_the_repository_session() {
    let a = setup().await;
    repository(&a);
    let (goal, repo, _) = session_free(&a).await;
    let q = a.tool(
        &repo,
        "propose_interview",
        json!({ "goal": goal, "questions": [{ "id": "q1", "prompt": "Which tab?",
                "options": [{ "id": "c", "label": "Changes" }], "recommended": ["c"] }] }),
    );
    let card = waiting(&a, &repo, "interview").await;
    assert_eq!(card["goalId"], goal.as_str(), "{card}");
    let status = at_once(&a, &repo, "goal_status", json!({ "goal": goal })).await;
    assert!(
        status.contains("phase Interview (waits on the reader)"),
        "{status}"
    );
    decide(
        &a,
        &repo,
        "DECISION_APPROVE",
        "",
        json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes" }] }),
    )
    .await;
    let answers = q.await.unwrap();
    assert!(answers.starts_with("answered"), "{answers}");
    let status = at_once(&a, &repo, "goal_status", json!({ "goal": goal })).await;
    assert!(
        status.contains("\"The session is writing the facts. Nothing for you to do yet.\""),
        "{status}"
    );

    let approved = through_plan_from(&a, &repo, &goal, GROUPS).await;
    assert!(
        approved.starts_with("approved") && !approved.contains("Wait here"),
        "it builds nothing: {approved}"
    );
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "ready", "{got}");
    assert_eq!(got["goal"]["state"], "not_started", "{got}");
    assert_eq!(got["goal"]["startsSession"], true, "{got}");
    assert_eq!(work_sessions(&a).await, 0, "nothing started");
    // Each proposal names its session, in the record and in the goal's events.
    for s in got["stages"].as_array().unwrap() {
        if matches!(s["stage"].as_str(), Some("interview" | "facts" | "plan")) {
            let j: Value = serde_json::from_str(s["json"].as_str().unwrap()).unwrap();
            assert_eq!(j["session"], repo.as_str(), "{s}");
        }
    }
    let by: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT actor_ref FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'proposed'",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert!(by == [repo.as_str()], "{by:?}");
}

/// A card the repository session proposed is talked through with it: the answer returns there in its own words, the goal
/// and its status say who the reader talks with, and that session proposes again afterwards.
#[tokio::test]
async fn a_session_free_setup_is_talked_through_in_the_repository_session() {
    let a = setup().await;
    repository(&a);
    let (goal, repo, _) = session_free(&a).await;
    let propose = || {
        a.tool(
            &repo,
            "propose_facts",
            json!({ "goal": goal, "facts": facts() }),
        )
    };
    let state = async || get_goal(&a, &goal).await["goal"]["state"].clone();
    let status = async || at_once(&a, &repo, "goal_status", json!({ "goal": goal })).await;
    let f = propose();
    let first = waiting(&a, &repo, "facts").await["n"].clone();
    decide(&a, &repo, "DECISION_TALK", "Too many.", accepted()).await;
    let got = f.await.unwrap();
    assert!(got.starts_with("talk:"), "{got}");
    assert!(
        got.contains("from this repository session and with the same `goal`"),
        "{got}"
    );
    assert!(got.contains("Too many."), "{got}");
    assert_eq!(state().await, "talking_it_through");
    let s = status().await;
    assert!(
        s.contains("phase Facts (waits on the reader)")
            && s.contains("\"Your turn: talk it through with the session.\""),
        "{s}"
    );

    let f = propose();
    assert_ne!(waiting(&a, &repo, "facts").await["n"], first);
    assert_eq!(state().await, "setup");
    decide(&a, &repo, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));
    assert_eq!(work_sessions(&a).await, 0, "nothing started");
}

/// ANVIL-451: only a repository session of the goal's own repository proposes for it, only while it is in setup, and
/// only for a goal with no work session. A dropped call made again finds its card, and one card waits per goal.
#[tokio::test]
async fn a_session_free_setup_takes_proposals_only_from_its_repository() {
    let a = setup().await;
    repository(&a);
    let (goal, repo, _) = session_free(&a).await;
    let propose = |goal: &str| json!({ "goal": goal, "facts": facts() });

    let unnamed = at_once(&a, &repo, "propose_facts", json!({ "facts": facts() })).await;
    assert!(unnamed.contains("`goal`"), "{unnamed}");
    let other = a.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    let elsewhere = start_repo(&a, "claude", &other).await;
    let r = at_once(&a, &elsewhere, "propose_facts", propose(&goal)).await;
    assert!(r.contains("not to this session's repository"), "{r}");
    let second = issue(&a, true).await;
    let (own, work) = start_setup(&a, &second).await;
    let r = at_once(&a, &repo, "propose_facts", propose(&own)).await;
    assert!(r.contains("its own work session"), "{r}");
    // A work session proposes for its own goal, whatever goal it names.
    let r = at_once(&a, &work, "propose_facts", propose(&goal)).await;
    assert!(r.contains("only for its own goal"), "{r}");
    let r = at_once(
        &a,
        &repo,
        "goal_covers",
        json!({ "goal": own, "issues": [second] }),
    )
    .await;
    assert!(r.contains("its own work session"), "{r}");

    // The call drops (the session restarts): made again, it is the same card.
    let lost = a.tool(&repo, "propose_facts", propose(&goal));
    let first = waiting(&a, &repo, "facts").await;
    // Another session of the repository can't put a second card up beside it.
    let pi = start_repo(&a, "pi", a.work.path()).await;
    let r = at_once(&a, &pi, "propose_facts", propose(&goal)).await;
    assert!(r.contains("waits for the reader already"), "{r}");
    lost.abort();
    proposals_until(&a.base, <[Value]>::is_empty).await;
    let again = a.tool(&repo, "propose_facts", propose(&goal));
    assert_eq!(waiting(&a, &repo, "facts").await["n"], first["n"]);
    decide(&a, &repo, "DECISION_APPROVE", "", accepted()).await;
    assert!(again.await.unwrap().starts_with("accepted"));

    let plan = json!({ "goal": goal, "markdown": GROUPS });
    let p = a.tool(&repo, "propose_plan", plan);
    waiting(&a, &repo, "plan").await;
    decide(&a, &repo, "DECISION_APPROVE", "", Value::Null).await;
    let approved = p.await.unwrap();
    assert!(approved.starts_with("approved"), "{approved}");
    let r = at_once(&a, &repo, "propose_facts", propose(&goal)).await;
    assert!(r.contains("no longer in setup"), "{r}");
}

/// ANVIL-451: the plan council reads the plan in the goal's worktree, and its challenges are the repository session's
/// answer.
#[tokio::test]
async fn a_session_free_setup_returns_the_councils_challenges() {
    let a = setup().await;
    repository(&a);
    a.council_reply(r#"["Group 1 has no test."]"#);
    let (goal, repo, _) = session_free(&a).await;
    let f = a.tool(
        &repo,
        "propose_facts",
        json!({ "goal": goal, "facts": facts() }),
    );
    waiting(&a, &repo, "facts").await;
    decide(&a, &repo, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    let r = at_once(
        &a,
        &repo,
        "propose_plan",
        json!({ "goal": goal, "markdown": GROUPS }),
    )
    .await;
    assert!(
        r.starts_with("challenged") && r.contains("- 1: Group 1 has no test."),
        "{r}"
    );
    assert_eq!(
        council(&a).await["cwd"],
        worktree(&a, &goal, 1).to_str().unwrap()
    );
    let _open = a.tool(
        &repo,
        "propose_plan",
        json!({ "goal": goal, "markdown": GROUPS, "resolutions": [{ "id": "1", "resolution": "It has one." }] }),
    );
    assert_eq!(
        card(&a, &repo).await["challenges"][0]["resolution"],
        "It has one."
    );
}

/// ANVIL-451: ending a goal its repository session sets up withdraws its card, removes its worktree and leaves the
/// repository session running; a card of another goal stays.
#[tokio::test]
async fn a_session_free_setup_ends_with_its_card_and_worktree() {
    let a = setup().await;
    repository(&a);
    let (goal, repo, _) = session_free(&a).await;
    let second = issue(&a, true).await;
    let other = created(
        &at_once(
            &a,
            &repo,
            "goal_create",
            json!({ "issue": second, "set_up_here": true }),
        )
        .await,
    );
    let wt = worktree(&a, &goal, 1);
    assert!(wt.is_dir(), "no worktree at {}", wt.display());
    let open = a.tool(
        &repo,
        "propose_facts",
        json!({ "goal": goal, "facts": facts() }),
    );
    waiting(&a, &repo, "facts").await;
    a.ok(
        "GoalService/EndGoal",
        json!({ "id": other, "reason": "Not now." }),
    )
    .await;
    waiting(&a, &repo, "facts").await;
    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "Not now." }),
    )
    .await;
    assert!(open.await.unwrap().starts_with("cancelled"));
    proposals_until(&a.base, <[Value]>::is_empty).await;
    gone(&wt).await;
    assert_eq!(goal_progress(&a, &goal).await, "ended");
    let s = session_until(&a.base, &repo, |_| true).await;
    assert_eq!(s["state"], "running", "{s}");
}

/// ANVIL-451: group 1's start makes the goal's one work session, whose brief has the issue with its comments, the
/// answers, the facts and the plan; it goes on to the next group.
#[tokio::test]
async fn a_session_free_setup_starts_one_work_session_with_the_whole_record() {
    let a = setup().await;
    repository(&a);
    let (goal, repo, issue) = session_free(&a).await;
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": issue, "body": "Decided: every review." }),
    )
    .await;
    let q = a.tool(
        &repo,
        "propose_interview",
        json!({ "goal": goal, "questions": [{ "id": "q1", "prompt": "Which tab?",
                "options": [{ "id": "c", "label": "Changes" }], "recommended": ["c"] }] }),
    );
    waiting(&a, &repo, "interview").await;
    decide(
        &a,
        &repo,
        "DECISION_APPROVE",
        "",
        json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Only Changes" }] }),
    )
    .await;
    q.await.unwrap();
    through_plan_from(&a, &repo, &goal, GROUPS).await;

    let work = start_group_planning(&a, &goal, 1).await;
    assert_ne!(work, repo);
    assert_eq!(work_sessions(&a).await, 1);
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["sessionId"], work.as_str(), "{got}");
    let wt = worktree(&a, &goal, 1);
    let dir = wt.join(format!(
        ".anvil-goals/{}",
        got["goal"]["slug"].as_str().unwrap()
    ));
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let brief = read("brief.md");
    for text in [
        "Reviews are slow.",
        "Decided: every review.",
        "The Changes tab scrolls smoothly.",
        "Write a.txt",
        "interview.md",
        "facts.md",
        "plan.md",
    ] {
        assert!(brief.contains(text), "no {text:?}: {brief}");
    }
    assert!(read("interview.md").contains("Only Changes"));
    assert!(read("plan.md").contains("# Plan: two files"));

    // The next group goes on in it.
    assert_eq!(approve_planned(&a, &goal, 1).await, work);
    group_one_done(&a, &goal, &work, "a\n").await;
    let r = finish(&a, &work, "").await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    assert_eq!(work_sessions(&a).await, 1);
    assert!(read("brief.md").contains("Decided: every review."));
}

/// ANVIL-451: with no session before group 1, the prepare script runs once, at that start, and a failure is in the
/// brief.
#[tokio::test]
async fn a_session_free_setup_prepares_its_worktree_at_group_one() {
    let a = setup().await;
    repository(&a);
    prepare_script(&a, &format!("{PREPARED}echo npm ci failed here\nexit 1\n"));
    let (goal, repo, _) = session_free(&a).await;
    let wt = worktree(&a, &goal, 1);
    let runs = || std::fs::read_to_string(wt.join(".scratch/prepared")).unwrap_or_default();
    through_plan_from(&a, &repo, &goal, GROUPS).await;
    assert_eq!(runs(), "", "nothing builds before group 1");
    let work = start_group_planning(&a, &goal, 1).await;
    assert_eq!(runs(), "prepared\n");
    assert_eq!(prepare_span(&a, &goal, &work).await["outcome"], "failed");
    let slug = get_goal(&a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    let brief = std::fs::read_to_string(wt.join(format!(".anvil-goals/{slug}/brief.md"))).unwrap();
    assert!(brief.contains("npm ci failed here"), "{brief}");
}

/// The reader rewords `goal`'s issue: its new title.
async fn rename_issue_of(a: &Anvil, goal: &str, title: &str) {
    let issue = get_goal(a, goal).await["goal"]["issueId"].clone();
    a.ok(
        "IssueService/EditIssue",
        json!({ "id": issue, "title": title }),
    )
    .await;
}

/// `goal` as its page reads it, once it is called `title`.
async fn goal_titled(a: &Anvil, goal: &str, title: &str) -> Value {
    for _ in 0..100 {
        let got = get_goal(a, goal).await;
        if got["goal"]["title"] == title {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the goal is never called {title}");
}

/// A renamed issue's unfinished goal takes the new title, with its one-shot group and its session's name, recorded once;
/// its slug stays. A goal that ended keeps the title it had.
#[tokio::test]
async fn a_renamed_issue_renames_its_goal_until_it_ends() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    rename_issue_of(&a, &goal, "One password").await;
    let got = goal_titled(&a, &goal, "One password").await;
    assert_eq!(group(&got, 1)["title"], "One password", "{got}");
    assert_eq!(got["goal"]["slug"], "speed-up-reviews", "{got}");
    session_until(&a.base, &session, |s| s["title"] == "Work: One password").await;
    let retitled: Vec<(String, String)> = sqlx::query_as(
        "SELECT from_json, to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'retitled'",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    let title = |t: &str| json!({ "title": t }).to_string();
    assert_eq!(
        retitled,
        [(title("Speed up reviews"), title("One password"))]
    );

    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "Not now." }),
    )
    .await;
    rename_issue_of(&a, &goal, "Something else").await;
    // The rename above reached the goal within this time.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["title"], "One password", "{got}");
}

/// What a goal made before its issue was renamed keeps its name: the pull request (through the next group's close,
/// which writes to it), the branch and the worktree.
#[tokio::test]
async fn a_renamed_issue_leaves_the_pr_branch_and_worktree_named_as_they_were() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    rename_issue_of(&a, &goal, "One password").await;
    goal_titled(&a, &goal, "One password").await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    assert_eq!(
        shared.lock().unwrap().prs[0]["title"],
        "WIP: Speed up reviews"
    );
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["branch"], format!("{slug}-1"), "{got}");
    assert_eq!(worktree(&a, &goal, 1), wt);
    assert!(wt.is_dir());
}

/// ANVIL-465: the starts that ask for no agent run on the repository's default, whatever CLI the session that asks runs.
#[tokio::test]
async fn repo_agent_starts_goals_and_follow_ups() {
    let a = setup().await;
    repository(&a);
    let repo = start(&a, a.work.path(), "repo").await;
    let tool =
        async |name: &str, args: Value| mcp(&a.socket(), &a.token(), &repo, name, args).await;
    // Set up on an agent of the reader's own choice, before there was a default.
    let picked = issue(&a, true).await;
    let r = a
        .ok(
            "GoalService/StartSetup",
            json!({ "issueId": picked, "kind": "pi", "model": "m1" }),
        )
        .await;
    let own = r["goal"]["id"].as_str().unwrap().to_owned();
    let work = r["sessionId"].as_str().unwrap().to_owned();
    through_plan_with(&a, &work, "DECISION_APPROVE", GROUPS).await;
    set_aside(&a, &work).await;
    default_agent(&a, a.work.path(), Some(("AGENT_KIND_PI", "m9"))).await;

    // Its group runs on the goal's own, not on the asking session's CLI.
    let r = tool("group_start", json!({ "goal": own, "n": 1 })).await;
    assert!(r.starts_with("started group 1"), "{r}");
    let session = group(&get_goal(&a, &own).await, 1)["sessionId"].clone();
    let argv_of = async |session: &Value| -> String {
        sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
            .bind(session.as_str().unwrap())
            .fetch_one(&a.pool().await)
            .await
            .unwrap()
    };
    let argv = argv_of(&session).await;
    assert!(argv.contains(r#""--model","m1""#), "{argv}");

    let on_default = async |goal: &str| {
        let g = get_goal(&a, goal).await["goal"].clone();
        assert_eq!((&g["kind"], &g["model"]), (&json!("pi"), &json!("m9")));
        let argv = setup_argv(&a, goal).await.1;
        assert!(argv.contains(r#""--model","m9""#), "{argv}");
    };
    let second = issue(&a, true).await;
    let made = created(&tool("goal_create", json!({ "issue": second })).await);
    on_default(&made).await;

    let r = a.ok("WorkService/FollowUp", json!({ "goalId": own })).await;
    let s = session_until(&a.base, r["sessionId"].as_str().unwrap(), |_| true).await;
    assert_eq!((&s["kind"], &s["purpose"]), (&json!("pi"), &json!("issue")));
    // The goal's own CLI is pi too: only the model tells the default from it.
    let argv = argv_of(&r["sessionId"]).await;
    assert!(argv.contains(r#""--model","m9""#), "{argv}");

    let r = tool(
        "goal_end",
        json!({ "goal": own, "reason": "scope changed" }),
    )
    .await;
    assert!(r.starts_with("ended"), "{r}");
    let next = created(&tool("goal_continue", json!({ "goal": own })).await);
    on_default(&next).await;
}

/// Plan councils and reviews keep Settings › AI's agent.
#[tokio::test]
async fn repo_agent_starts_no_review_and_no_council() {
    let a = setup().await;
    repository(&a);
    default_agent(&a, a.work.path(), Some(("AGENT_KIND_PI", "m9"))).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewSession": { "kind": "AGENT_KIND_CLAUDE", "model": "r1" } } }),
    )
    .await;
    let (goal, _) = ready_here(&a, GROUPS).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    a.review_session(0).await;
    let ran: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT purpose, kind, argv FROM terminals WHERE purpose IN ('council', 'review') ORDER BY purpose",
    )
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    let purposes: Vec<&str> = ran.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(purposes, ["council", "review"]);
    for (purpose, kind, argv) in &ran {
        assert_eq!(kind, "claude", "{purpose}");
        assert!(argv.contains(r#""--model","r1""#), "{purpose}: {argv}");
    }
}

/// ANVIL-494: an answer decides only the card it was given on. Sent again, or arriving late, once the session's next
/// card waits, it is refused and that card still waits, whatever the two cards' kinds and numbers.
#[tokio::test]
async fn a_repeated_answer_never_decides_the_next_card() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let (_, session) = start_setup(&a, &issue).await;
    // The answer to the card that waits now, to send again later.
    let answer = async |decision: &str, feedback: &str, result: Value| {
        json!({ "sessionId": session, "decision": decision, "feedback": feedback,
                "json": result.to_string(), "card": card_of(&a, &session).await })
    };
    let give = |m: &Value| a.ok("GoalService/DecideGoalProposal", m.clone());
    // Every answer so far, refused while `kind`'s card number `n` waits.
    let refused = async |old: &[&Value], kind: &str, n: i32| {
        for m in old {
            let r = a
                .refused("GoalService/DecideGoalProposal", (*m).clone())
                .await;
            assert!(r.contains("The card has changed"), "{r}");
            assert_eq!(waiting(&a, &session, kind).await["n"], n);
        }
    };

    let q = a.tool(
        &session,
        "propose_interview",
        json!({ "questions": [{ "id": "q1", "prompt": "Which tab?", "options": [{ "id": "c", "label": "Changes" }],
                                "recommended": ["c"] }] }),
    );
    waiting(&a, &session, "interview").await;
    let answers = json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes", "note": "" }] });
    let interview = answer("DECISION_APPROVE", "", answers).await;
    give(&interview).await;
    assert!(q.await.unwrap().contains("Changes"));

    // Facts 1 follow interview 1: the number is the same, the card is not.
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    refused(&[&interview], "facts", 1).await;
    let sent_back = answer("DECISION_DENY", "Say where it shows.", Value::Null).await;
    give(&sent_back).await;
    assert!(f.await.unwrap().contains("Say where it shows."));

    // The reported case: the revised facts wait when the first card's answer comes again.
    let mut revised = facts();
    revised[1]["text"] = json!("A bar shows above the diff.");
    let f = a.tool(&session, "propose_facts", json!({ "facts": revised }));
    waiting(&a, &session, "facts").await;
    let mut late_approval = sent_back.clone();
    late_approval["decision"] = json!("DECISION_APPROVE");
    let mut unnamed = late_approval.clone();
    unnamed["card"] = json!("");
    refused(
        &[&interview, &sent_back, &late_approval, &unnamed],
        "facts",
        2,
    )
    .await;
    assert!(!f.is_finished(), "the agent still waits for the reader");
    let accept = answer("DECISION_APPROVE", "", accepted()).await;
    give(&accept).await;
    assert!(f.await.unwrap().starts_with("accepted"));

    // A repeated Accept on the facts never approves the plan.
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    refused(&[&sent_back, &late_approval, &accept], "plan", 1).await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
}

/// ANVIL-494, for a group's plan: neither the point of contact's `decide` nor the reader's answer, given on a plan sent
/// back since, decides the revised one.
#[tokio::test]
async fn a_late_decision_never_decides_the_next_group_plan() {
    let a = setup().await;
    let (_, session, outline) = planning_group_one(&a).await;
    let contact = contact(&a).await;
    let plan = |step: &str| json!({ "markdown": outline.replacen("Look at it", step, 1) });
    // `decide` with the card the contact read in the inbox.
    let decision = |card: &str| json!({ "session": session, "decision": "approve", "feedback": "Fine.", "card": card });

    let call = a.tool(&session, "propose_steps", plan("Look at it closely"));
    waiting(&a, &session, "draft").await;
    let old = card_of(&a, &session).await;
    let read = mcp_call(&a, &contact, "inbox_read", json!({ "proposal": session })).await;
    assert!(
        !old.is_empty() && read.contains(&format!("card {old}")),
        "{read}"
    );
    let approve = json!({ "sessionId": session, "decision": "DECISION_APPROVE", "card": old });
    decide(&a, &session, "DECISION_DENY", "Look twice.", Value::Null).await;
    assert!(call.await.unwrap().contains("Look twice."));

    let call = a.tool(&session, "propose_steps", plan("Look at it twice"));
    waiting(&a, &session, "draft").await;
    let r = a.refused("GoalService/DecideGoalProposal", approve).await;
    assert!(r.contains("The card has changed"), "{r}");
    for card in [old.as_str(), ""] {
        let r = mcp_call(&a, &contact, "decide", decision(card)).await;
        assert!(r.contains("The card has changed"), "{r}");
    }
    assert_eq!(waiting(&a, &session, "draft").await["n"], 2);
    let now = card_of(&a, &session).await;
    let r = mcp_call(&a, &contact, "decide", decision(&now)).await;
    assert!(r.starts_with("decided"), "{r}");
    assert!(call.await.unwrap().starts_with("approved"));
}
