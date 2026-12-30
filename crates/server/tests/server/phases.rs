//! A goal's row of phases, followed through the server: what GetGoal and ListGoals say, and goal_status in its words.

use crate::goals::{
    at_plan, ci_at, council, gated_with_a_workflow, git, one_shot, plan_of, repository,
    write_description,
};
use crate::support;

use serde_json::{Value, json};
use support::goals::*;

const QUIET: &str = "Nothing for you to do yet.";

/// The goal's cards as the page gets them.
async fn row(a: &Anvil, goal: &str) -> Vec<Value> {
    let got = a.ok("GoalService/GetGoal", json!({ "id": goal })).await;
    got["goal"]["phases"].as_array().unwrap().clone()
}

/// The current card, as (name, state, line). The board's list says the same row.
async fn now(a: &Anvil, goal: &str) -> (String, String, String) {
    let row = row(a, goal).await;
    let list = a.ok("GoalService/ListGoals", json!({})).await;
    let listed = list["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == goal)
        .unwrap();
    assert_eq!(listed["phases"], json!(row), "the board says the page's");
    let at: Vec<&Value> = row.iter().filter(|c| c["current"] == true).collect();
    assert_eq!(at.len(), 1, "{row:?}");
    let s = |k: &str| at[0][k].as_str().unwrap_or_default().to_owned();
    (
        s("name"),
        s("state").trim_start_matches("GOAL_PHASE_STATE_").into(),
        s("line"),
    )
}

/// `now` once its line is `line`: a session's state reaches the row after its call is answered.
async fn now_is(a: &Anvil, goal: &str, name: &str, state: &str, line: &str) {
    let want = (name.to_owned(), state.to_owned(), line.to_owned());
    let mut last = now(a, goal).await;
    for _ in 0..100 {
        if last == want {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        last = now(a, goal).await;
    }
    assert_eq!(last, want);
}

/// What the card named `name` says.
async fn line(a: &Anvil, goal: &str, name: &str) -> String {
    let row = row(a, goal).await;
    let card = row.iter().find(|c| c["name"] == name).unwrap();
    card["line"].as_str().unwrap().to_owned()
}

fn names(row: &[Value]) -> Vec<&str> {
    row.iter().map(|c| c["name"].as_str().unwrap()).collect()
}

/// From the interview to the approval: the council is a phase of its own, its challenges send the plan back, and so does
/// the reader's denial. goal_status says each in the page's words.
#[tokio::test]
async fn a_setup_is_followed_from_its_interview_to_its_approval() {
    let a = setup().await;
    a.council_reply(SILENT);
    let issue = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue).await;
    assert_eq!(
        names(&row(&a, &goal).await),
        [
            "Interview",
            "Facts",
            "Plan",
            "Council",
            "Your approval",
            "Build",
            "Checks",
            "Merge",
            "Done"
        ]
    );
    let q = a.tool(
        &session,
        "propose_interview",
        json!({ "questions": [{ "id": "q1", "prompt": "Which tab?",
                "options": [{ "id": "c", "label": "Changes" }], "recommended": ["c"] }] }),
    );
    waiting(&a, &session, "interview").await;
    now_is(
        &a,
        &goal,
        "Interview",
        "YOUR_TURN",
        "Your turn: answer the interview.",
    )
    .await;
    let answers =
        json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes" }] });
    decide(&a, &session, "DECISION_APPROVE", "", answers).await;
    q.await.unwrap();
    let writes = format!("The session is writing the facts. {QUIET}");
    now_is(&a, &goal, "Facts", "CURRENT", &writes).await;
    assert_eq!(line(&a, &goal, "Interview").await, "1 question answered");

    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    let turn = "Your turn: accept the facts.";
    now_is(&a, &goal, "Facts", "YOUR_TURN", turn).await;
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    let writes = format!("The session is writing the plan. {QUIET}");
    now_is(&a, &goal, "Plan", "CURRENT", &writes).await;
    assert_eq!(line(&a, &goal, "Facts").await, "2 facts accepted");

    // The council reads: nothing for the reader, though the plan is written.
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let id = council(&a).await["id"].as_str().unwrap().to_owned();
    let reads = format!("The council is reading the plan. {QUIET}");
    now_is(&a, &goal, "Council", "CURRENT", &reads).await;
    assert_eq!(line(&a, &goal, "Plan").await, "Written");
    let call = async |session: &str, name: &str, args: Value| {
        mcp(&a.socket(), &a.token(), session, name, args).await
    };
    let r = call(
        &id,
        "record_council",
        json!({ "challenges": ["Group 1 has no test."] }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    assert!(p.await.unwrap().starts_with("challenged"));
    let answers = format!("The session is answering the council's 1 challenge. {QUIET}");
    now_is(&a, &goal, "Plan", "CURRENT", &answers).await;
    let being = "1 challenge, being answered";
    assert_eq!(line(&a, &goal, "Council").await, being);

    // Answered, it is the reader's, and a denial takes it back to the plan.
    let answered = json!({ "markdown": PLAN, "resolutions": [{ "id": "1", "resolution": "Named its test." }] });
    let p = a.tool(&session, "propose_plan", answered);
    waiting(&a, &session, "plan").await;
    let turn = "Your turn: read and approve the plan.";
    now_is(&a, &goal, "Your approval", "YOUR_TURN", turn).await;
    assert_eq!(line(&a, &goal, "Plan").await, "2 groups");
    let said = "1 challenge, answered";
    assert_eq!(line(&a, &goal, "Council").await, said);
    decide(&a, &session, "DECISION_DENY", "Smaller.", Value::Null).await;
    p.await.unwrap();
    let back = format!("You sent the plan back: the session is revising it. {QUIET}");
    now_is(&a, &goal, "Plan", "CURRENT", &back).await;
}

/// A council the reader stops and a session they pause: each says so, and the goal goes on where it was.
#[tokio::test]
async fn a_stopped_phase_says_so() {
    let a = setup().await;
    a.council_reply(SILENT);
    let (goal, session) = at_plan(&a).await;
    let pause = async |id: &str, method: &str| {
        let method = format!("TerminalService/{method}");
        a.ok(&method, json!({ "id": id })).await;
    };
    pause(&session, "PauseSession").await;
    let paused = "The session is paused: resume it to go on.";
    now_is(&a, &goal, "Plan", "STOPPED", paused).await;
    pause(&session, "ResumeSession").await;
    let writes = format!("The session is writing the plan. {QUIET}");
    now_is(&a, &goal, "Plan", "CURRENT", &writes).await;

    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let id = council(&a).await["id"].as_str().unwrap().to_owned();
    pause(&id, "PauseSession").await;
    let paused = "The council is paused: resume it, or stop it to go on without it.";
    now_is(&a, &goal, "Council", "STOPPED", paused).await;
    pause(&id, "CancelSession").await;
    waiting(&a, &session, "plan").await;
    let turn = "Your turn: read and approve the plan.";
    now_is(&a, &goal, "Your approval", "YOUR_TURN", turn).await;
    let row = row(&a, &goal).await;
    let council = row.iter().find(|c| c["name"] == "Council").unwrap();
    assert_eq!(council["line"], "Did not report", "{council}");
    assert_eq!(council["state"], "GOAL_PHASE_STATE_STOPPED", "{council}");
}

/// A one-shot has no setup: its row starts at Build.
#[tokio::test]
async fn a_one_shot_shows_only_its_phases() {
    let a = setup().await;
    repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    let row = row(&a, &goal).await;
    assert_eq!(names(&row), ["Build", "Checks", "Merge", "Done"]);
    now_is(&a, &goal, "Build", "CURRENT", "Planning group 1 of 1.").await;
    let steps = plan_of("- [ ] Write a.txt — verify: `test -f a.txt`");
    let p = a.tool(&session, "propose_steps", json!({ "markdown": steps }));
    waiting(&a, &session, "draft").await;
    let turn = "Your turn: decide group 1's plan.";
    now_is(&a, &goal, "Build", "YOUR_TURN", turn).await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    p.await.unwrap();
    now_is(&a, &goal, "Build", "CURRENT", "Building group 1 of 1.").await;
}

/// A pull request past its gate: CI's, then the point of contact's to merge, and the reader's with "merges PRs" off.
#[tokio::test]
async fn a_pull_request_waits_on_ci_then_on_whoever_merges_it() {
    let a = setup().await;
    let (shared, wt, session) = gated_with_a_workflow(&a).await;
    let goal: String = sqlx::query_scalar("SELECT id FROM goals WHERE session_id = ?")
        .bind(&session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    let forge = git(a.work.path(), &["config", "remote.origin.url"]);
    let merges = async |on: bool| {
        let agents =
            json!({ "contact": "AGENT_KIND_CLAUDE", "contactDecides": true, "contactMerges": on });
        a.ok(
            "SettingsService/UpdateSettings",
            json!({ "settings": { "forgejoBaseUrl": forge.trim_end_matches("/rh/anvil.git"), "agents": agents } }),
        )
        .await;
    };
    merges(true).await;
    let on = json!({ "cwd": a.work.path(), "on": true });
    let r = a.ok("WorkService/SetOrchestration", on).await;
    let contact = r["sessionId"].as_str().unwrap().to_owned();
    session_until(&a.base, &contact, |s| s["running"] == true).await;
    sqlx::query(
        "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms, reader_merges) \
         SELECT issue_id, cwd, 0, 'done', id, 0, 0 FROM goals WHERE id = ?",
    )
    .bind(&goal)
    .execute(&a.pool().await)
    .await
    .unwrap();
    let head = git(&wt, &["rev-parse", "HEAD"]);
    ci_at(&shared, &head, "running");
    write_description(&a, &session).await;
    a.notify.check().await.unwrap();
    now_is(&a, &goal, "Checks", "CURRENT", "Waiting on CI: #1").await;

    ci_at(&shared, &head, "success");
    for _ in 0..3 {
        a.notify.check().await.unwrap();
    }
    let contacts = "Passed: your point of contact merges #1";
    now_is(&a, &goal, "Merge", "CURRENT", contacts).await;
    assert_eq!(line(&a, &goal, "Checks").await, "CI passed");

    merges(false).await;
    now_is(&a, &goal, "Merge", "YOUR_TURN", "Your turn: merge #1").await;
    let row = row(&a, &goal).await;
    let merge = row.iter().find(|c| c["name"] == "Merge").unwrap();
    assert_eq!(merge["prUrl"], "http://forge.test/rh/anvil/pulls/1");
}

/// goal_status quotes the goal page's current card, whoever's turn it is.
#[tokio::test]
async fn goal_status_says_the_pages_words() {
    let a = setup().await;
    let (goal, session) = at_plan(&a).await;
    let status = async || {
        let args = json!({ "goal": goal });
        let said = mcp(&a.socket(), &a.token(), &session, "goal_status", args).await;
        let (name, _, line) = now(&a, &goal).await;
        assert!(said.contains(&format!("phase {name} (")), "{said}");
        assert!(said.contains(&format!("\"{line}\"")), "{line}: {said}");
        said
    };
    assert!(status().await.contains("(not the reader's turn)"));
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    assert!(status().await.contains("(waits on the reader)"));
}

/// Only a goal the queue holds says "Queued": with Orchestrate on, an approved goal nobody queued is still the reader's.
#[tokio::test]
async fn queued_shows_only_for_a_goal_the_queue_holds() {
    let a = setup().await;
    repository(&a);
    let (goal, issue) = ready_goal(&a).await;
    let not = "Your turn: it isn't queued. Queue it, or start it now.";
    now_is(&a, &goal, "Build", "YOUR_TURN", not).await;
    let agents = json!({ "contact": "AGENT_KIND_CLAUDE", "contactDecides": true });
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": agents } }),
    )
    .await;
    let on = json!({ "cwd": a.work.path(), "on": true });
    let r = a.ok("WorkService/SetOrchestration", on).await;
    let contact = r["sessionId"].as_str().unwrap().to_owned();
    now_is(&a, &goal, "Build", "YOUR_TURN", not).await;
    let args = json!({ "goal": goal });
    let said = mcp(&a.socket(), &a.token(), &contact, "goal_status", args).await;
    assert!(said.contains(not), "{said}");

    // Stopped (which ends Orchestrate too), so what is queued stays queued.
    let stop = json!({ "cwd": a.work.path(), "control": "WORK_CONTROL_STOPPED" });
    a.ok("WorkService/SetWorkControl", stop).await;
    let item = json!({ "issueId": issue });
    a.ok("WorkService/AddWork", item.clone()).await;
    let queued = "Queued: it starts in its turn.";
    now_is(&a, &goal, "Build", "CURRENT", queued).await;
    a.ok("WorkService/RemoveWork", item).await;
    now_is(&a, &goal, "Build", "YOUR_TURN", not).await;
}
