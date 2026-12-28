//! One PR per group (ANVIL-430): how each group of a plan leaves main working, and the choice kept with the plan.

use crate::goals::{
    GROUPS, TITLE, approve_planned, at_plan, council, git, one_shot, pass_gate, plan_of,
    ready_groups_on_forgejo, ready_here, start_group, worktree, write_description,
};
use crate::local_goal_flow::{
    bare_repository, call_tool, commit_files, contact, issue_of, local_group_one, local_prs,
    merge_pr, pr_url, queued_at, reader_merges, steps_and_finish,
};
use crate::support;
use crate::work_queue::group_state;

use serde_json::{Value, json};
use support::goals::*;

/// Fact 18: a plan of several groups is refused until each says how it leaves main working, and the council reads
/// what each says.
#[tokio::test]
async fn a_plan_says_how_each_group_leaves_main_working() {
    let a = setup().await;
    a.council_reply(SILENT);
    let (_, session) = at_plan(&a).await;
    let line = "Leaves main working: unused. Nothing reads it yet.\n";
    assert!(PLAN.contains(line), "{PLAN}");
    let refused = async |markdown: String| {
        let got = mcp(
            &a.socket(),
            &a.token(),
            &session,
            "propose_plan",
            json!({ "markdown": markdown }),
        )
        .await;
        assert!(got.starts_with("refused"), "{got}");
        got
    };

    let got = refused(PLAN.replace(line, "")).await;
    assert!(
        got.contains("(Group 1)") && got.contains("Leaves main working:"),
        "{got}"
    );
    let got = refused(PLAN.replace(line, "Leaves main working: mostly. It should.\n")).await;
    assert!(got.contains("This line is unclear"), "{got}");

    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let c = council(&a).await;
    assert!(c["prompt"].as_str().unwrap().contains(line.trim()), "{c}");
    p.abort();
}

async fn choice(a: &Anvil, goal: &str) -> String {
    get_goal(a, goal).await["goal"]["prs"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The choice made with the plan's approval is the goal's, and can change while a group is left to start; each choice
/// is in the record.
#[tokio::test]
async fn the_choice_is_kept_with_the_plan() {
    let a = setup().await;
    let decided = |session: &str, decision: &str, prs: &str| json!({ "sessionId": session, "decision": decision, "prs": prs });
    let (goal, session) = at_plan(&a).await;
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;

    // Only an approval makes it; the plan refused with one still waits.
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            decided(&session, "DECISION_DENY", "GOAL_PRS_PER_GROUP"),
        )
        .await;
    assert!(r.contains("only with an approved plan"), "{r}");
    let set = |prs: &str| json!({ "goalId": goal, "prs": prs });
    let r = a
        .refused("GoalService/SetGoalPrs", set("GOAL_PRS_PER_GROUP"))
        .await;
    assert!(r.contains("Only a goal being worked on"), "{r}");
    a.ok(
        "GoalService/DecideGoalProposal",
        decided(&session, "DECISION_APPROVE", "GOAL_PRS_PER_GROUP"),
    )
    .await;
    assert!(p.await.unwrap().starts_with("approved"));
    assert_eq!(choice(&a, &goal).await, "GOAL_PRS_PER_GROUP");

    let got = a
        .ok("GoalService/SetGoalPrs", set("GOAL_PRS_WHOLE_GOAL"))
        .await;
    assert_eq!(got["goal"]["prs"], "GOAL_PRS_WHOLE_GOAL", "{got}");
    assert_eq!(choice(&a, &goal).await, "GOAL_PRS_WHOLE_GOAL");
    let r = a
        .refused("GoalService/SetGoalPrs", json!({ "goalId": goal }))
        .await;
    assert!(r.contains("Choose one pull request per group"), "{r}");
    let events: Vec<(String, String)> = sqlx::query_as(
        "SELECT json_extract(from_json, '$.prs'), json_extract(to_json, '$.prs') FROM events \
         WHERE subject = 'goal' AND subject_id = ? AND action = 'prs' ORDER BY id",
    )
    .bind(&goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    let kept = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    assert_eq!(
        events,
        [
            kept("whole_goal", "per_group"),
            kept("per_group", "whole_goal")
        ]
    );

    // No group left to start: nothing for a change to reach.
    sqlx::query("UPDATE goal_groups SET state = 'closed' WHERE goal_id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let r = a
        .refused("GoalService/SetGoalPrs", set("GOAL_PRS_PER_GROUP"))
        .await;
    assert!(r.contains("Every group of this goal has started"), "{r}");
}

/// A plan of one group has nothing to choose: it opens one PR.
#[tokio::test]
async fn a_one_group_plan_has_no_choice() {
    let a = setup().await;
    let (goal, session) = at_plan(&a).await;
    let one = "# Plan: p\n\n## Group 1: One\n\nFacts: 1, 2\n\n- [ ] Do it — verify: `true`\n";
    let p = a.tool(&session, "propose_plan", json!({ "markdown": one }));
    waiting(&a, &session, "plan").await;
    let r = a
        .refused(
            "GoalService/DecideGoalProposal",
            json!({ "sessionId": session, "decision": "DECISION_APPROVE", "prs": "GOAL_PRS_PER_GROUP" }),
        )
        .await;
    assert!(r.contains("two or more groups"), "{r}");
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
    assert_eq!(choice(&a, &goal).await, "GOAL_PRS_WHOLE_GOAL");
    let r = a
        .refused(
            "GoalService/SetGoalPrs",
            json!({ "goalId": goal, "prs": "GOAL_PRS_PER_GROUP" }),
        )
        .await;
    assert!(r.contains("one group"), "{r}");
}

/// The choice survives an approval that doesn't close the setup: the later Close reads it from the decision.
#[tokio::test]
async fn a_choice_survives_a_close_after_the_approval() {
    let a = setup().await;
    let (goal, session) = at_plan(&a).await;
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    let purpose = async |to: &str| {
        sqlx::query("UPDATE terminals SET purpose = ? WHERE id = ?")
            .bind(to)
            .bind(&session)
            .execute(&a.pool().await)
            .await
            .unwrap();
    };
    purpose("").await;
    a.ok(
        "GoalService/DecideGoalProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE", "prs": "GOAL_PRS_PER_GROUP" }),
    )
    .await;
    p.await.unwrap();
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "setup");
    purpose("work").await;
    a.ok("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "ready");
    assert_eq!(choice(&a, &goal).await, "GOAL_PRS_PER_GROUP");
}

async fn set_choice(a: &Anvil, goal: &str, prs: &str) {
    a.ok(
        "GoalService/SetGoalPrs",
        json!({ "goalId": goal, "prs": prs }),
    )
    .await;
}

/// The reader ticks group 1's second step, which no command checks.
async fn tick(a: &Anvil, goal: &str, step: &str) {
    a.ok(
        "GoalService/TickStep",
        json!({ "goalId": goal, "stepId": step }),
    )
    .await;
}

/// Each final gate kept for the goal: how many.
async fn gates(a: &Anvil, goal: &str) -> usize {
    let got = get_goal(a, goal).await;
    let stages = got["stages"].as_array().unwrap();
    stages.iter().filter(|s| s["stage"] == "final").count()
}

/// Fact 14: with one pull request for the goal, both groups go into it and one final gate follows the last. A goal of
/// one group and a one-shot run the same way.
#[tokio::test]
async fn one_pr_for_the_goal_runs_as_before() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    set_choice(&a, &goal, "GOAL_PRS_WHOLE_GOAL").await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    commit_files(&wt, &[("a.txt", "a\n")], "Add a");
    let r = call_tool(&a, &session, "complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    tick(&a, &goal, "1.2").await;
    let r = steps_and_finish(&a, &session, &[]).await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("Group 2 is still open"), "{r}");
    approve_planned(&a, &goal, 2).await;
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    let r = steps_and_finish(&a, &session, &["2.1"]).await;
    assert!(r.contains("Now call final_gate"), "{r}");
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    assert_eq!(gates(&a, &goal).await, 1);
    let prs = local_prs(&a).await;
    assert_eq!(prs.len(), 1, "{prs:?}");
    assert_eq!(
        (prs[0].0.as_str(), prs[0].1.as_str()),
        (format!("{slug}-1").as_str(), "main")
    );
    let got = get_goal(&a, &goal).await;
    assert_eq!(pr_url(&got, 1), pr_url(&got, 2), "{got}");

    // One group.
    let a = setup().await;
    bare_repository(&a);
    let (goal, session) = at_plan(&a).await;
    let one = "# Plan: p\n\n## Group 1: One\n\nFacts: 1, 2\n\n- [ ] Write a.txt — verify: `test -f a.txt`\n";
    let p = a.tool(&session, "propose_plan", json!({ "markdown": one }));
    waiting(&a, &session, "plan").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
    set_aside(&a, &session).await;
    let session = start_group(&a, &goal, 1).await;
    closes_with_one_gate(&a, &goal, &session).await;

    // A one-shot.
    let a = setup().await;
    bare_repository(&a);
    let issue = issue(&a, true).await;
    let (goal, session) = one_shot(&a, &issue, false).await;
    let plan = plan_of("- [ ] Write a.txt — verify: `test -f a.txt`");
    let p = a.tool(&session, "propose_steps", json!({ "markdown": plan }));
    waiting(&a, &session, "draft").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(p.await.unwrap().starts_with("approved"));
    closes_with_one_gate(&a, &goal, &session).await;
}

/// The goal's only group built, gated and described, into the default branch, with one pull request.
async fn closes_with_one_gate(a: &Anvil, goal: &str, session: &str) {
    commit_files(&worktree(a, goal, 1), &[("a.txt", "a\n")], "Add a");
    let r = steps_and_finish(a, session, &["1.1"]).await;
    assert!(r.contains("Now call final_gate"), "{r}");
    pass_gate(a, session).await;
    let r = write_description(a, session).await;
    assert!(r.contains("the work is done"), "{r}");
    assert_eq!(gates(a, goal).await, 1);
    let prs = local_prs(a).await;
    assert_eq!(prs.len(), 1, "{prs:?}");
    assert_eq!(prs[0].1, "main");
}

/// Group 1 of `goal`, now with one pull request per group, built and closed: its session, and finish_group's answer.
async fn first_group_closed(a: &Anvil, goal: &str) -> (String, String) {
    set_choice(a, goal, "GOAL_PRS_PER_GROUP").await;
    let session = start_group(a, goal, 1).await;
    commit_files(&worktree(a, goal, 1), &[("a.txt", "a\n")], "Add a");
    let r = call_tool(a, &session, "complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    tick(a, goal, "1.2").await;
    let r = steps_and_finish(a, &session, &[]).await;
    (session, r)
}

/// The pull request's gate passed and its description written: the answer, which starts the next group.
async fn gated(a: &Anvil, session: &str) -> String {
    pass_gate(a, session).await;
    write_description(a, session).await
}

/// Facts 2 and 3, on Local: group 2 starts in the same session and worktree, on a branch of its own from group 1's, and
/// its pull request opens there at once, into group 1's branch. A cancelled group goes back to both.
#[tokio::test]
async fn each_group_opens_its_own_local_pr_on_the_one_before() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let (session, _) = first_group_closed(&a, &goal).await;
    let r = gated(&a, &session).await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    let wt = worktree(&a, &goal, 1);
    let (one, two) = (format!("{slug}-1"), format!("{slug}-2"));
    assert_eq!(git(&wt, &["branch", "--show-current"]).trim(), two);
    let title = get_goal(&a, &goal).await["goal"]["title"]
        .as_str()
        .unwrap()
        .to_owned();
    let open = |head: &str, base: &str, title: String| {
        (head.to_owned(), base.to_owned(), "open".to_owned(), title)
    };
    let prs = [
        open(&one, "main", TITLE.into()),
        open(&two, &one, format!("WIP: {title}: Second file")),
    ];
    assert_eq!(local_prs(&a).await, prs);

    commit_files(&wt, &[("lost.txt", "lost\n")], "Lost");
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let session = start_group(&a, &goal, 2).await;
    assert_eq!(git(&wt, &["branch", "--show-current"]).trim(), two);
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    let r = steps_and_finish(&a, &session, &["2.1"]).await;
    assert!(r.contains("Now call final_gate"), "{r}");
    assert_eq!(local_prs(&a).await, prs);
    let got = get_goal(&a, &goal).await;
    assert_ne!(pr_url(&got, 1), pr_url(&got, 2), "{got}");
    let files = |range: String| git(&wt, &["diff", "--name-only", &range]).trim().to_owned();
    assert_eq!(files(format!("main...{one}")), "a.txt");
    assert_eq!(files(format!("{one}...{two}")), "b.txt");
}

/// Facts 2 and 3, on Forgejo: group 2's branch is pushed with its empty start commit, and its pull request opens into
/// group 1's branch at its start; its Close pushes to it and opens no other.
#[tokio::test]
async fn each_group_opens_its_own_forgejo_pr_on_the_one_before() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let (session, _) = first_group_closed(&a, &goal).await;
    let r = gated(&a, &session).await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    let (one, two) = (format!("{slug}-1"), format!("{slug}-2"));
    let opened = || -> Vec<(String, String, String)> {
        let of = |b: &Value, k: &str| b[k].as_str().unwrap().to_owned();
        let writes = &shared.lock().unwrap().writes;
        let mut opened = writes
            .iter()
            .filter(|(c, _)| c == "POST /api/v1/repos/rh/anvil/pulls")
            .map(|(_, b)| (of(b, "head"), of(b, "base"), of(b, "title")))
            .collect::<Vec<_>>();
        opened.sort();
        opened
    };
    let title = "WIP: Speed up reviews: Second file".to_owned();
    assert_eq!(opened().len(), 2);
    assert_eq!(opened()[1], (two.clone(), one.clone(), title));
    let (bare, wt) = (a.dir.path().join("origin.git"), worktree(&a, &goal, 1));
    assert_eq!(
        git(&bare, &["log", "--format=%s", &format!("{one}..{two}")]).trim(),
        "Start: Speed up reviews: Second file"
    );

    approve_planned(&a, &goal, 2).await;
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    steps_and_finish(&a, &session, &["2.1"]).await;
    assert_eq!(opened().len(), 2, "no other pull request");
    assert_eq!(
        git(&bare, &["diff", "--name-only", &one, &two]).trim(),
        "b.txt"
    );
}

/// The `final` stages kept for the goal: the last group of each one's pull request, and its json.
async fn kept_gates(a: &Anvil, goal: &str) -> Vec<(i64, Value)> {
    let got = get_goal(a, goal).await;
    let stages = got["stages"].as_array().unwrap().iter();
    stages
        .filter(|s| s["stage"] == "final")
        .map(|s| serde_json::from_str::<Value>(s["json"].as_str().unwrap()).unwrap())
        .map(|j| (j["group"].as_i64().unwrap_or_default(), j))
        .collect()
}

/// The fact ids a gate checked.
fn facts(gate: &Value) -> Vec<&str> {
    let facts = gate["facts"].as_array().unwrap().iter();
    facts.map(|f| f["id"].as_str().unwrap()).collect()
}

/// Fact 4: each pull request keeps a gate of its own over its group's facts and steps, against the branch it goes into; the
/// last one's covers every group's. A gate kept per goal, before that, is its last group's.
#[tokio::test]
async fn a_gate_is_kept_per_pull_request() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let (session, _) = first_group_closed(&a, &goal).await;
    let wt = worktree(&a, &goal, 1);
    let sha = |rev: &str| git(&wt, &["rev-parse", rev]).trim().to_owned();
    // The gate passes at once: group 2's open step and its fact aren't this pull request's.
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.starts_with("passed"), "{r}");
    write_description(&a, &session).await;
    let gates = kept_gates(&a, &goal).await;
    assert_eq!(gates.len(), 1, "{gates:?}");
    let first = gates[0].clone();
    assert_eq!((first.0, facts(&first.1)), (1, vec!["1"]));
    assert_eq!(first.1["base"], sha("main"));

    approve_planned(&a, &goal, 2).await;
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    steps_and_finish(&a, &session, &["2.1"]).await;
    let state = async || get_goal(&a, &goal).await["goal"]["state"].clone();
    assert_eq!(state().await, "final_checks");
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.starts_with("passed"), "{r}");
    let gates = kept_gates(&a, &goal).await;
    assert_eq!(gates.len(), 2, "{gates:?}");
    assert_eq!(gates[0], first, "group 1's gate stays as it was");
    assert_eq!((gates[1].0, facts(&gates[1].1)), (2, vec!["1", "2"]));
    assert_eq!(gates[1].1["base"], sha(&format!("{slug}-1")));
    write_description(&a, &session).await;
    assert_eq!(state().await, "waiting_to_merge");

    // Kept per goal, by an Anvil before each pull request had its own.
    let pool = a.pool().await;
    for sql in [
        "DELETE FROM goal_stages WHERE stage = 'final' AND n = 1",
        "UPDATE goal_stages SET n = 1, json = json_remove(json, '$.group') WHERE stage = 'final'",
        "UPDATE goal_groups SET ends_pr = 0",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    assert_eq!(state().await, "waiting_to_merge");
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("has passed at this commit already"), "{r}");
}

/// Facts 4 and 5: the next group waits for the closed one's gate and description, whoever starts it, then starts in the
/// same session. Its start stays the reader's when the session is paused meanwhile.
#[tokio::test]
async fn each_groups_pr_passes_its_own_gate_before_the_next_group_starts() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, GROUPS).await;
    let (session, r) = first_group_closed(&a, &goal).await;
    assert!(r.contains("Now call final_gate"), "{r}");
    assert!(!r.contains("has started"), "{r}");
    let start = json!({ "goalId": goal, "n": 2, "kind": "claude" });
    let waits = async || {
        let r = a.refused("GoalService/StartGroup", start.clone()).await;
        assert!(r.contains("once group 1's pull request has passed"), "{r}");
        let got = get_goal(&a, &goal).await;
        assert_eq!(got["groups"][1]["state"], "not_started", "{got}");
    };
    waits().await;
    let r = call_tool(
        &a,
        &session,
        "write_pr_description",
        json!({ "title": TITLE, "body": "x" }),
    )
    .await;
    assert!(r.contains("call final_gate first"), "{r}");
    pass_gate(&a, &session).await;
    waits().await;
    let r = write_description(&a, &session).await;
    assert!(r.contains("Group 2 has started in this session"), "{r}");
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["groups"][1]["state"], "running", "{got}");
    assert_eq!(got["groups"][1]["sessionId"], session, "{got}");
}

/// Fact 5: a queued goal's next group never starts before the closed one's gate is done, and a queue stopped meanwhile
/// starts it once it runs again.
#[tokio::test(flavor = "multi_thread")]
async fn each_groups_pr_passes_its_own_gate_before_the_next_group_starts_from_the_queue() {
    use crate::work_queue::{group_runs, group_state, queued_and_built, stays};
    let a = setup().await;
    let (mine, goal, work) = queued_and_built(&a).await;
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    steps_and_finish(&a, &work, &[]).await;
    // The queue looks for a group to start, as for a goal queued again now.
    sqlx::query("UPDATE work_queue SET held = 1 WHERE goal_id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    stays(&a, &work, "running").await;
    assert_eq!(group_state(&a, &goal, 2).await, "not_started");

    // Stopped, with the session still at work, as when the reader resumed it by hand.
    sqlx::query("UPDATE work_control SET state = 'stopped'")
        .execute(&a.pool().await)
        .await
        .unwrap();
    let r = gated(&a, &work).await;
    assert!(r.contains("Group 2 did not start"), "{r}");
    assert_eq!(group_state(&a, &goal, 2).await, "not_started");
    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    assert_eq!(group_runs(&a, &goal, 2).await, work);
}

/// Each group's branch, and the pull requests' heads.
async fn branches(a: &Anvil, goal: &str) -> (Vec<String>, Vec<String>) {
    let got = get_goal(a, goal).await;
    let groups = got["groups"].as_array().unwrap().iter();
    let of = |g: &Value| g["branch"].as_str().unwrap_or_default().to_owned();
    let heads = local_prs(a).await.into_iter().map(|p| p.0);
    (groups.map(of).collect(), heads.collect())
}

/// Group `n` built in `session` with its one step, and closed: finish_group's answer.
async fn builds(a: &Anvil, goal: &str, session: &str, n: i32) -> String {
    approve_planned(a, goal, n).await;
    let file = format!("{n}.txt");
    commit_files(&worktree(a, goal, 1), &[(&file, "x\n")], "Add a file");
    steps_and_finish(a, session, &[&format!("{n}.1")]).await
}

/// A plan of `count` groups, each writing its own file; facts 1 and 2 are the first two groups'.
pub(crate) fn groups_plan(count: i32) -> String {
    let group = |n: i32| {
        let facts = if n < 3 {
            format!("Facts: {n}\n")
        } else {
            String::new()
        };
        format!(
            "\n## Group {n}: Part {n}\n\n{facts}Leaves main working: unused. Nothing reads it yet.\n\n\
             - [ ] Write {n}.txt — verify: `test -f {n}.txt`\n"
        )
    };
    format!(
        "# Plan: files\n{}",
        (1..=count).map(group).collect::<String>()
    )
}

/// Fact 5's choice, changed while the goal runs, both ways: it applies from the next group not started. To one pull
/// request, the groups left share the next one's. To one per group, the shared one ends with the closed groups: gated and
/// described, it lets the next branch off.
#[tokio::test]
async fn the_choice_changes_from_the_next_group_not_started() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(4)).await;
    let on = |n: i32| format!("{slug}-{n}");
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    let session = start_group(&a, &goal, 1).await;
    set_choice(&a, &goal, "GOAL_PRS_WHOLE_GOAL").await;
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    commit_files(&worktree(&a, &goal, 1), &[("1.txt", "x\n")], "Add 1");
    steps_and_finish(&a, &session, &["1.1"]).await;

    // To one: group 1's pull request still ends, and groups 2 and 3 share the next.
    set_choice(&a, &goal, "GOAL_PRS_WHOLE_GOAL").await;
    let r = gated(&a, &session).await;
    assert!(r.contains("Group 2 has started"), "{r}");
    commit_files(a.work.path(), &[("moved.txt", "x\n")], "Main moved");
    let r = builds(&a, &goal, &session, 2).await;
    assert!(r.contains("Group 3 has started"), "{r}");
    // To one per group while group 3 runs: it stays on the pull request it shares, which ends with it.
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    let r = builds(&a, &goal, &session, 3).await;
    assert!(r.contains("Now call final_gate"), "{r}");
    pass_gate(&a, &session).await;
    assert_eq!(kept_gates(&a, &goal).await[1].0, 3);
    let r = write_description(&a, &session).await;
    assert!(r.contains("Group 4 has started"), "{r}");
    let (groups, heads) = branches(&a, &goal).await;
    assert_eq!(groups, [on(1), on(2), on(2), on(4)]);
    assert_eq!(heads, [on(1), on(2), on(4)]);
    let prs = local_prs(&a).await;
    assert_eq!((&prs[1].1, &prs[2].1), (&on(1), &on(2)));
    // Group 3 joined a branch that goes into group 1's, so `main`'s new commit stayed out of its pull request.
    let range = format!("{}...{}", on(1), on(2));
    assert_eq!(
        git(a.work.path(), &["diff", "--name-only", &range]).trim(),
        "2.txt\n3.txt"
    );

    // To one per group between two groups: the closed group's shared pull request ends there. Group 2 had started on it.
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(2)).await;
    set_choice(&a, &goal, "GOAL_PRS_WHOLE_GOAL").await;
    let session = start_group(&a, &goal, 1).await;
    commit_files(&worktree(&a, &goal, 1), &[("1.txt", "x\n")], "Add 1");
    let r = steps_and_finish(&a, &session, &["1.1"]).await;
    assert!(r.contains("Group 2 has started"), "{r}");
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    let start = json!({ "goalId": goal, "n": 2, "kind": "claude" });
    let r = a.refused("GoalService/StartGroup", start).await;
    assert!(r.contains("once group 1's pull request has passed"), "{r}");
    let r = gated(&a, &session).await;
    assert!(r.contains("Group 2 has started"), "{r}");
    let got = get_goal(&a, &goal).await;
    assert_ne!(pr_url(&got, 1), pr_url(&got, 2), "{got}");
    let (groups, heads) = branches(&a, &goal).await;
    assert_eq!(groups, [format!("{slug}-1"), format!("{slug}-2")]);
    assert_eq!(heads, groups);
}

/// A closed group whose pull request the reader closed unmerged stays in the stack: the next group is cut from its
/// branch once the reader marks it done, so its commits don't drop out of the goal without a word. They land with the next
/// one's pull request, which goes into `main` once its group is built.
#[tokio::test]
async fn a_group_whose_pr_is_gone_stays_in_the_stack() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let (session, _) = first_group_closed(&a, &goal).await;
    pass_gate(&a, &session).await;
    sqlx::query("UPDATE local_prs SET state = 'closed'")
        .execute(&a.pool().await)
        .await
        .unwrap();
    write_description(&a, &session).await;
    let start = json!({ "goalId": goal, "n": 2, "kind": "claude" });
    let r = a.refused("GoalService/StartGroup", start).await;
    assert!(r.contains("#1 was closed without a merge"), "{r}");
    let done = json!({ "goalId": goal, "n": 1 });
    a.ok("GoalService/GroupDone", done).await;
    start_group(&a, &goal, 2).await;
    assert!(worktree(&a, &goal, 1).join("a.txt").is_file());
    let prs = local_prs(&a).await;
    assert_eq!(prs[1].1, format!("{slug}-1"), "{prs:?}");

    commit_files(&worktree(&a, &goal, 1), &[("b.txt", "b\n")], "Add b");
    steps_and_finish(&a, &session, &["2.1"]).await;
    gated(&a, &session).await;
    assert_eq!(local_prs(&a).await[1].1, "main");
    let repo = a.work.path();
    assert_eq!(changes(repo, "main", &format!("{slug}-2")), "a.txt b.txt");
    assert_eq!(blocked(&a, local(&a, 2)).await, FREE);
    reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 2)).await;
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    assert_eq!(git(repo, &["show", "main:a.txt"]), "a");
}

/// Three finished pull requests on Local, the `gone` one closed and its group marked done: the one above goes where that
/// one went, with its commits, and everything lands.
async fn a_given_up_one_lands_with_the_next(gone: usize) {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(3)).await;
    built(&a, &goal, 3).await;
    let (repo, on) = (a.work.path(), |n: usize| format!("{slug}-{n}"));
    let run = json!({ "pr": local(&a, gone), "kind": "close" });
    a.ok("PrService/RunPrAction", run).await;
    get_goal(&a, &goal).await;
    let done = json!({ "goalId": goal, "n": gone });
    a.ok("GoalService/GroupDone", done).await;
    get_goal(&a, &goal).await;
    let into = match gone {
        1 => "main".to_owned(),
        n => on(n - 1),
    };
    let next = gone + 1;
    assert_eq!(local_prs(&a).await[next - 1].1, into);
    assert_eq!(
        changes(repo, &into, &on(next)),
        format!("{gone}.txt {next}.txt same.txt")
    );
    for n in (1..=3).filter(|n| *n != gone) {
        assert_eq!(blocked(&a, local(&a, n)).await, FREE, "{n} of {gone}");
        let url = pr_url(&get_goal(&a, &goal).await, n as i64);
        reader_merges(&a, &url).await;
        get_goal(&a, &goal).await;
    }
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    let files = git(repo, &["ls-tree", "--name-only", "main"]);
    for file in ["1.txt", "2.txt", "3.txt"] {
        assert!(files.lines().any(|f| f == file), "{file}: {files}");
    }
    assert_eq!(git(repo, &["show", "main:same.txt"]), "group 3");
}

/// The same on Forgejo, where the reader deletes the closed one's branch too, which closes the one above.
async fn a_given_up_one_lands_with_the_next_on_forgejo() {
    let a = setup().await;
    let (goal, slug, shared, bare) = forgejo_goal(&a, 2).await;
    built(&a, &goal, 2).await;
    let close = |n: usize| shared.lock().unwrap().prs[n - 1]["state"] = json!("closed");
    close(1);
    get_goal(&a, &goal).await;
    let done = json!({ "goalId": goal, "n": 1 });
    a.ok("GoalService/GroupDone", done).await;
    git(&bare, &["branch", "-D", &format!("{slug}-1")]);
    close(2);
    a.notify.check().await.unwrap();
    get_goal(&a, &goal).await;
    assert_eq!(pull(&shared, 2), open("main"));
    let two = format!("{slug}-2");
    assert_eq!(changes(&bare, "main", &two), "1.txt 2.txt same.txt");
    assert_eq!(git(&bare, &["branch", "--list", &format!("{slug}-1")]), "");
    forgejo_squashes(&a, &shared, 2, Above::Kept);
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
}

#[tokio::test]
async fn given_up_ones_land_with_the_next() {
    tokio::join!(
        a_given_up_one_lands_with_the_next(1),
        a_given_up_one_lands_with_the_next(2),
        a_given_up_one_lands_with_the_next_on_forgejo(),
    );
}

/// Step 3.1: a pull request's base moves to another branch on Local and on Forgejo; Local refuses a branch that isn't
/// there, the head itself, and a merged one.
#[tokio::test]
async fn a_prs_base_can_be_changed_on_both_forges() {
    use anvil_server::forge::{Forge, PrEdit, PrWrite, forge_for};
    let s = crate::local_prs::setup().await;
    let to = async |repo: &str, base: &str| {
        let edit = PrWrite::Edit(PrEdit {
            base: Some(base.to_owned()),
            ..Default::default()
        });
        let forge = forge_for(&s.actors.forges, repo).await.unwrap();
        forge.write(repo, 1, edit).await.map_err(|e| e.to_string())
    };
    git(&s.repo, &["branch", "below"]);
    s.create("feature", "below").await.unwrap();
    let local = anvil_server::forge::local::repo_key(&s.path());
    to(&local, "main").await.unwrap();
    assert_eq!(s.get(1).await.base, "main");
    assert!(to(&local, "gone").await.unwrap_err().contains("no branch"));
    assert!(to(&local, "feature").await.unwrap_err().contains("same"));
    sqlx::query("UPDATE local_prs SET state = 'merged'")
        .execute(&s.actors.pool)
        .await
        .unwrap();
    assert!(to(&local, "below").await.unwrap_err().contains("is merged"));
    assert_eq!(s.get(1).await.base, "main");

    let (forge, shared) = support::start().await;
    let settings = json!({ "settings": { "forgejoBaseUrl": forge } });
    support::call(&s.base, "SettingsService/UpdateSettings", settings).await;
    let token = json!({ "token": support::TOKEN });
    support::call(&s.base, "AuthService/SetToken", token).await;
    let pr = support::pr(
        &forge,
        "rh/anvil",
        1,
        support::LOGIN,
        "2026-12-05T09:00:00Z",
        "a",
    );
    shared.lock().unwrap().prs.push(pr);
    to("rh/anvil", "below").await.unwrap();
    assert_eq!(shared.lock().unwrap().prs[0]["base"]["ref"], "below");
    shared.lock().unwrap().prs[0]["state"] = json!("closed");
    assert!(to("rh/anvil", "main").await.is_err());
}

/// Three stacked branches in a new repository, each changing the same line of `a.txt` and adding a file of its own. Then
/// `main` gets `other.txt`.
fn stacked(dir: &std::path::Path) -> std::path::PathBuf {
    let r = crate::local_prs::repo(dir);
    let mut from = "main".to_owned();
    for n in 1..=3 {
        git(&r, &["checkout", "-q", "-b", &format!("g{n}"), &from]);
        let own = format!("{n}.txt");
        let line = format!("group {n}\n");
        commit_files(
            &r,
            &[("a.txt", &line), (&own, "x\n")],
            &format!("Group {n}"),
        );
        from = format!("g{n}");
    }
    git(&r, &["checkout", "-q", "main"]);
    commit_files(&r, &[("other.txt", "other\n")], "Other work");
    r
}

/// The sync, on real repositories: two groups changed the same line, and `main` holds other work.
#[tokio::test]
async fn a_branch_above_takes_a_squash_without_a_conflict() {
    use anvil_server::local::goals::{Landed, Stop, sync};
    let above = ["g2".to_owned(), "g3".to_owned()];
    let run = async |r: &std::path::Path, landed: &Landed| {
        sync(&r.display().to_string(), Some(landed), &above)
            .await
            .unwrap()
    };
    let own = |r: &std::path::Path, base: &str, head: &str| {
        let range = format!("{base}...{head}");
        git(r, &["diff", "--name-only", &range]).trim().to_owned()
    };
    let tips = |r: &std::path::Path| git(r, &["rev-parse", "g2", "g3"]);
    let landed = |r: &std::path::Path| Landed {
        commit: git(r, &["rev-parse", "main"]).trim().to_owned(),
        head: git(r, &["rev-parse", "g1"]).trim().to_owned(),
    };
    let checked = |r: &std::path::Path| {
        assert_eq!(own(r, "main", "g2"), "2.txt\na.txt");
        assert_eq!(own(r, "g2", "g3"), "3.txt\na.txt");
        assert_eq!(git(r, &["show", "g2:a.txt"]).trim(), "group 2");
        assert_eq!(git(r, &["show", "g3:a.txt"]).trim(), "group 3");
        assert_eq!(git(r, &["show", "g3:other.txt"]).trim(), "other");
        // It lands on main without a conflict, and main's other work is still there.
        git(r, &["merge", "-q", "--squash", "g2"]);
        git(r, &["commit", "-q", "-m", "Land 2"]);
        assert!(r.join("other.txt").is_file() && r.join("2.txt").is_file());
    };

    // A squash, then main moving on after it.
    let dir = tempfile::tempdir().unwrap();
    let r = stacked(dir.path());
    git(&r, &["merge", "-q", "--squash", "g1"]);
    git(&r, &["commit", "-q", "-m", "Land 1"]);
    let squash = landed(&r);
    commit_files(&r, &[("later.txt", "x\n")], "Later work");
    assert_eq!(run(&r, &squash).await, None);
    let after = tips(&r);
    assert_eq!(run(&r, &squash).await, None);
    assert_eq!(tips(&r), after, "a second run changes nothing");
    checked(&r);

    // Cut short after g2 moved: the next run brings g3 along.
    let dir = tempfile::tempdir().unwrap();
    let r = stacked(dir.path());
    git(&r, &["merge", "-q", "--squash", "g1"]);
    git(&r, &["commit", "-q", "-m", "Land 1"]);
    let squash = landed(&r);
    let path = r.display().to_string();
    let stop = sync(&path, Some(&squash), &above[..1]).await.unwrap();
    assert_eq!(stop, None);
    assert_eq!(run(&r, &squash).await, None);
    checked(&r);

    // Other merge styles: a merge commit, and a rebase, which leaves the group's own commits on main.
    for style in [
        &["merge", "-q", "--no-ff", "--no-edit", "g1"][..],
        &["cherry-pick", "g1"],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let r = stacked(dir.path());
        git(&r, style);
        assert_eq!(run(&r, &landed(&r)).await, None, "{style:?}");
        checked(&r);
    }

    // A squash edited by hand is merged as it landed.
    let dir = tempfile::tempdir().unwrap();
    let r = stacked(dir.path());
    git(&r, &["merge", "-q", "--squash", "g1"]);
    std::fs::write(r.join("edited.txt"), "edited\n").unwrap();
    git(&r, &["checkout", "main", "--", "a.txt"]);
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "Land 1, edited"]);
    assert_eq!(run(&r, &landed(&r)).await, None);
    assert_eq!(git(&r, &["show", "g3:edited.txt"]).trim(), "edited");
    checked(&r);

    // Main added g2's file before the merge: g2 conflicts, and no ref moves.
    let dir = tempfile::tempdir().unwrap();
    let r = stacked(dir.path());
    commit_files(&r, &[("2.txt", "main's\n")], "The same file");
    let conflicts = git(&r, &["rev-parse", "main"]).trim().to_owned();
    git(&r, &["merge", "-q", "--squash", "g1"]);
    git(&r, &["commit", "-q", "-m", "Land 1"]);
    let before = tips(&r);
    let stop = Stop {
        branch: "g2".into(),
        with: conflicts,
    };
    assert_eq!(run(&r, &landed(&r)).await, Some(stop));
    assert_eq!(tips(&r), before);
}

/// Group `n`'s work in the goal's worktree: a line of `same.txt` every group changes, and a file of its own.
fn writes(a: &Anvil, goal: &str, n: i32) {
    let (line, own) = (format!("group {n}\n"), format!("{n}.txt"));
    let files = [("same.txt", line.as_str()), (&own, "x\n")];
    commit_files(&worktree(a, goal, 1), &files, &format!("Group {n}"));
}

/// A goal of `count` groups with a pull request each, all built, gated and described.
pub(crate) async fn built(a: &Anvil, goal: &str, count: i32) -> String {
    set_choice(a, goal, "GOAL_PRS_PER_GROUP").await;
    let session = start_group(a, goal, 1).await;
    for n in 1..=count {
        if n > 1 {
            approve_planned(a, goal, n).await;
        }
        writes(a, goal, n);
        steps_and_finish(a, &session, &[&format!("{n}.1")]).await;
        gated(a, &session).await;
    }
    session
}

/// The files that `head` changes on top of `base`.
fn changes(repo: &std::path::Path, base: &str, head: &str) -> String {
    let range = format!("{base}...{head}");
    git(repo, &["diff", "--name-only", &range]).replace('\n', " ")
}

/// Fact 6: three finished pull requests that all change the same line land oldest first. After each merge, the ones above
/// have it and main's other work, still show only their own group's changes, and keep what their gates passed at.
#[tokio::test]
async fn local_prs_land_oldest_first_and_stay_in_sync() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(3)).await;
    built(&a, &goal, 3).await;
    let (repo, wt) = (a.work.path(), worktree(&a, &goal, 1));
    let on = |n: i32| format!("{slug}-{n}");
    let standing = async || -> Vec<(String, String)> {
        let prs = local_prs(&a).await.into_iter();
        prs.map(|(_, base, state, _)| (base, state)).collect()
    };
    let is = |base: &str, state: &str| (base.to_owned(), state.to_owned());
    commit_files(repo, &[("other.txt", "other\n")], "Other work");

    reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group_state(&a, &goal, 1).await, "done");
    let one = on(1);
    assert_eq!(
        standing().await,
        [is("main", "merged"), is("main", "open"), is(&on(2), "open")]
    );
    assert_eq!(changes(repo, "main", &on(2)), "2.txt same.txt");
    assert_eq!(changes(repo, &on(2), &on(3)), "3.txt same.txt");
    assert_eq!(git(&wt, &["show", "HEAD:same.txt"]), "group 3");
    assert_eq!(git(&wt, &["show", "HEAD:other.txt"]), "other");
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    assert_eq!(git(repo, &["branch", "--list", &one]), "", "{got}");
    let gates = kept_gates(&a, &goal).await;
    for n in [2, 3] {
        let tip = git(repo, &["rev-parse", &on(n)]);
        let gate = &gates.iter().find(|g| g.0 == i64::from(n)).unwrap().1;
        assert_eq!(
            (&gate["passed"], &gate["described"]),
            (&json!(tip), &json!(tip))
        );
        let finished: String =
            sqlx::query_scalar("SELECT finished_head FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&goal)
                .bind(n)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
        assert_eq!(finished, tip);
    }

    for n in [2, 3] {
        reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, n)).await;
        get_goal(&a, &goal).await;
        assert_eq!(
            standing().await[usize::try_from(n).unwrap() - 1],
            is("main", "merged")
        );
    }
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    let files = git(repo, &["ls-tree", "--name-only", "main"]);
    for file in ["1.txt", "2.txt", "3.txt", "other.txt"] {
        assert!(files.lines().any(|f| f == file), "{file}: {files}");
    }
    assert_eq!(git(repo, &["show", "main:same.txt"]), "group 3");
    assert_eq!(git(repo, &["branch", "--list", &format!("{slug}-*")]), "");
}

/// Fact 6, for a group still being built: group 1 merges while group 2 has uncommitted work and `main` holds another
/// change. Nothing of group 2 moves until its group closes; then, before its gate, it takes both in.
#[tokio::test]
async fn a_merge_during_a_build_syncs_when_the_group_finishes() {
    let build = async |conflict: bool| {
        let a = setup().await;
        bare_repository(&a);
        let (goal, slug) = ready_here(&a, &groups_plan(2)).await;
        let session = built(&a, &goal, 1).await;
        let (repo, wt) = (a.work.path(), worktree(&a, &goal, 1));
        let (one, two) = (format!("{slug}-1"), format!("{slug}-2"));
        approve_planned(&a, &goal, 2).await;
        writes(&a, &goal, 2);
        std::fs::write(wt.join("draft.txt"), "half\n").unwrap();
        let file = if conflict { "2.txt" } else { "other.txt" };
        commit_files(repo, &[(file, "main\n")], "Other work");
        let tip = git(&wt, &["rev-parse", "HEAD"]);

        reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
        get_goal(&a, &goal).await;
        assert_eq!(group_state(&a, &goal, 1).await, "done");
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]), tip);
        assert_eq!(git(&wt, &["status", "--porcelain"]), "?? draft.txt");
        assert_eq!(local_prs(&a).await[1].1, one);
        assert_eq!(changes(repo, &one, &two), "2.txt same.txt");

        std::fs::remove_file(wt.join("draft.txt")).unwrap();
        steps_and_finish(&a, &session, &["2.1"]).await;
        if conflict {
            // The branch and its base are as they were, and the gate sends the session to the conflict.
            assert_eq!(git(&wt, &["rev-parse", "HEAD"]), tip);
            assert_eq!(local_prs(&a).await[1].1, one);
            let r = call_tool(&a, &session, "final_gate", json!({})).await;
            assert!(r.contains("call merge_main"), "{r}");
            let r = call_tool(&a, &session, "merge_main", json!({})).await;
            assert!(r.contains("`2.txt`") && !r.contains("same.txt"), "{r}");
            std::fs::write(wt.join("2.txt"), "both\n").unwrap();
            let resolved = json!({ "message": "Merge main" });
            call_tool(&a, &session, "commit", resolved).await;
        }
        gated(&a, &session).await;
        assert_eq!(local_prs(&a).await[1].1, "main");
        assert_eq!(changes(repo, "main", &two), "2.txt same.txt");
        assert!(wt.join(file).is_file() && wt.join("1.txt").is_file());
        assert_eq!(git(repo, &["branch", "--list", &one]), "");
        reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 2)).await;
        assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
        assert_eq!(git(repo, &["show", "main:same.txt"]), "group 2");
    };
    tokio::join!(build(false), build(true));
}

/// How Forgejo leaves the pull request above a merged one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Above {
    /// The merged branch stays, and so does the one above.
    Kept,
    /// The merged branch is deleted, which closes the one above.
    Closed,
    /// The merged branch is deleted, and the one above points at `main`.
    Retargeted,
}

/// Forgejo squashes pull request `n` into its base, as its page's button does.
fn forgejo_squashes(a: &Anvil, shared: &support::Shared, n: usize, above: Above) {
    let bare = a.dir.path().join("origin.git");
    let mut f = shared.lock().unwrap();
    let head = f.prs[n - 1]["head"]["ref"].as_str().unwrap().to_owned();
    let base = f.prs[n - 1]["base"]["ref"].as_str().unwrap().to_owned();
    let tip = git(&bare, &["rev-parse", &head]);
    let tree = git(&bare, &["merge-tree", "--write-tree", &base, &head]);
    let me = ["-c", "user.name=F", "-c", "user.email=f@example.com"];
    let squash = [&me[..], &["commit-tree", &tree, "-p", &base, "-m", "Land"]].concat();
    let squash = git(&bare, &squash);
    git(
        &bare,
        &["update-ref", &format!("refs/heads/{base}"), &squash],
    );
    let p = &mut f.prs[n - 1];
    p["merged"] = json!(true);
    p["state"] = json!("closed");
    p["merged_at"] = json!("2026-12-05T10:00:00Z");
    p["merge_commit_sha"] = json!(squash);
    p["head"]["sha"] = json!(tip);
    if above == Above::Kept {
        return;
    }
    git(&bare, &["branch", "-D", &head]);
    for p in f
        .prs
        .iter_mut()
        .filter(|p| p["base"]["ref"] == head.as_str())
    {
        match above {
            Above::Closed => p["state"] = json!("closed"),
            _ => p["base"]["ref"] = json!("main"),
        }
    }
}

/// Another commit on origin's `main`.
fn main_moves(a: &Anvil, file: &str) {
    commit_files(a.work.path(), &[(file, "main\n")], "Other work");
    git(a.work.path(), &["push", "-q", "origin", "main"]);
}

/// Pull request `n`'s state and base on the mock.
fn pull(shared: &support::Shared, n: usize) -> (String, String) {
    let p = &shared.lock().unwrap().prs[n - 1];
    let of = |v: &Value| v.as_str().unwrap().to_owned();
    (of(&p["state"]), of(&p["base"]["ref"]))
}

fn open(base: &str) -> (String, String) {
    ("open".to_owned(), base.to_owned())
}

/// A goal of `count` groups on the Forgejo mock: its id, slug, the mock and the bare origin.
async fn forgejo_goal(
    a: &Anvil,
    count: i32,
) -> (String, String, support::Shared, std::path::PathBuf) {
    crate::goals::repository(a);
    let shared = crate::goals::on_forgejo(a).await;
    let (goal, slug) = ready_here(a, &groups_plan(count)).await;
    (goal, slug, shared, a.dir.path().join("origin.git"))
}

/// Three finished ones land oldest first.
async fn finished_ones_land(above: Above) {
    let a = setup().await;
    let (goal, slug, shared, bare) = forgejo_goal(&a, 3).await;
    let on = |n: i32| format!("{slug}-{n}");
    built(&a, &goal, 3).await;
    main_moves(&a, "other.txt");
    forgejo_squashes(&a, &shared, 1, above);
    // The watcher looks first, and must not take Forgejo's close for the reader's.
    a.notify.check().await.unwrap();
    get_goal(&a, &goal).await;
    assert_eq!(pull(&shared, 2), open("main"), "{above:?}");
    assert_eq!(pull(&shared, 3), open(&on(2)), "{above:?}");
    assert_eq!(changes(&bare, "main", &on(2)), "2.txt same.txt");
    assert_eq!(changes(&bare, &on(2), &on(3)), "3.txt same.txt");
    let other = git(&bare, &["show", &format!("{}:other.txt", on(3))]);
    assert_eq!(other, "main");
    let left = git(&bare, &["branch", "--list", &on(1)]);
    assert_eq!(left.is_empty(), above != Above::Kept, "{above:?}");
    for n in [2, 3] {
        forgejo_squashes(&a, &shared, n, above);
        get_goal(&a, &goal).await;
    }
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
    assert_eq!(git(&bare, &["show", "main:same.txt"]), "group 3");
    assert_eq!(git(&bare, &["show", "main:other.txt"]), "main");
}

/// One lands while the one above is being built.
async fn one_lands_during_a_build(above: Above) {
    let a = setup().await;
    let (goal, slug, shared, bare) = forgejo_goal(&a, 2).await;
    let on = |n: i32| format!("{slug}-{n}");
    let session = built(&a, &goal, 1).await;
    approve_planned(&a, &goal, 2).await;
    writes(&a, &goal, 2);
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("draft.txt"), "half\n").unwrap();
    let tip = git(&wt, &["rev-parse", "HEAD"]);
    main_moves(&a, "other.txt");
    forgejo_squashes(&a, &shared, 1, above);
    get_goal(&a, &goal).await;
    assert_eq!(pull(&shared, 2), open(&on(1)), "{above:?}");
    assert_ne!(git(&bare, &["branch", "--list", &on(1)]), "");
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), tip);
    std::fs::remove_file(wt.join("draft.txt")).unwrap();
    steps_and_finish(&a, &session, &["2.1"]).await;
    gated(&a, &session).await;
    assert_eq!(pull(&shared, 2), open("main"), "{above:?}");
    assert_eq!(changes(&bare, "main", &on(2)), "2.txt same.txt");
    let left = git(&bare, &["branch", "--list", &on(1)]);
    assert_eq!(left.is_empty(), above != Above::Kept, "{above:?}");
}

/// Fact 7: the two cases of fact 6 on Forgejo, whatever it does to the pull request above the merged one.
#[tokio::test]
async fn forgejo_prs_land_oldest_first_and_stay_in_sync() {
    use Above::*;
    tokio::join!(
        finished_ones_land(Kept),
        finished_ones_land(Closed),
        finished_ones_land(Retargeted),
        one_lands_during_a_build(Kept),
        one_lands_during_a_build(Closed),
        one_lands_during_a_build(Retargeted),
    );
}

/// Group `n`'s review, with an important finding: answered, or not yet.
async fn finding(a: &Anvil, goal: &str, n: i32, answer: &str) {
    let review = json!({ "group": n, "findings": "1. [important] x", "report": answer });
    sqlx::query(
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) \
         SELECT ?1, 'review', COALESCE(MAX(n), 0) + 1, '', ?2, 0 FROM goal_stages WHERE goal_id = ?1 AND stage = 'review'",
    )
    .bind(goal)
    .bind(review.to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
}

/// Why the pull request page's Merge is off for `pr`.
async fn blocked(a: &Anvil, pr: Value) -> String {
    let got = a.ok("PrService/GetPrActions", json!({ "pr": pr })).await;
    let why = &got["actions"]["blocked"]["merge"];
    why.as_str().unwrap_or_default().to_owned()
}

/// The point of contact's session, with Orchestrate and "merges PRs" on, and the queued goal's issue.
async fn orchestrated(a: &Anvil, goal: &str) -> (String, String) {
    queued_at(a, goal, 1).await;
    let session = contact(a, true).await;
    sqlx::query(
        "INSERT INTO orchestration (cwd, session_id, on_ms) SELECT cwd, ?, 0 FROM goals WHERE id = ?",
    )
    .bind(&session)
    .bind(goal)
    .execute(&a.pool().await)
    .await
    .unwrap();
    (session, issue_of(a, goal).await)
}

/// The pull request the point of contact was last told it may merge, and its head.
async fn mergeable(a: &Anvil, goal: &str) -> (i64, String) {
    a.notify.check().await.unwrap();
    sqlx::query_as(
        "SELECT json_extract(to_json, '$.pr'), json_extract(to_json, '$.head') FROM events \
         WHERE action = 'merge_ready' AND subject_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap()
}

async fn local_ones_merge_oldest_first() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, &groups_plan(3)).await;
    built(&a, &goal, 3).await;
    let (session, issue) = orchestrated(&a, &goal).await;
    let urls: Vec<String> = {
        let got = get_goal(&a, &goal).await;
        (1..=3).map(|n| pr_url(&got, n)).collect()
    };
    let path = urls[1].strip_prefix("local:").unwrap();
    let path = path.rsplit_once('#').unwrap().0.to_owned();
    let page = |n: u32| json!({ "local": { "path": path }, "index": n });

    for (n, first) in [(2, "#1"), (3, "#2")] {
        let why = blocked(&a, page(n)).await;
        let want = format!("stacked on {first}: {first} merges first");
        assert!(why.contains(&want), "{why}");
    }
    assert!(!blocked(&a, page(1)).await.contains("stacked"));
    let merge = json!({ "pr": page(2), "kind": "merge", "method": "squash" });
    let got = a.refused("PrService/RunPrAction", merge).await;
    assert!(got.contains("#1 merges first"), "{got}");

    // A finding on the second holds the second only.
    finding(&a, &goal, 2, "").await;
    for n in 1..=3 {
        if n == 2 {
            let r = merge_pr(&a, &session, &issue).await;
            assert!(r.contains("finding has no verdict"), "{r}");
            finding(&a, &goal, 2, "1. Fixed").await;
        }
        assert_eq!(mergeable(&a, &goal).await.0, i64::from(n));
        let r = merge_pr(&a, &session, &issue).await;
        assert!(r.starts_with("merged:"), "{n}: {r}");
        let states: Vec<String> = local_prs(&a).await.into_iter().map(|p| p.2).collect();
        let merged = states.iter().filter(|s| *s == "merged").count();
        assert_eq!(merged, usize::try_from(n).unwrap(), "{states:?}");
        assert_eq!(states[merged - 1], "merged", "{states:?}");
        get_goal(&a, &goal).await;
    }
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
}

/// One pull request for the goal, based on an earlier group's branch because that group's worktree was gone: it merges
/// there, as before.
async fn one_pr_for_the_goal_merges_into_an_earlier_branch() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    git(a.work.path(), &["branch", "earlier", "main"]);
    let pool = a.pool().await;
    for sql in [
        "UPDATE goal_groups AS g SET state = 'closed', base = 'earlier', branch = o.branch, pr_number = o.pr_number, \
         pr_url = o.pr_url, finished_head = o.finished_head FROM goal_groups o \
         WHERE g.goal_id = ?1 AND g.n = 2 AND o.goal_id = ?1 AND o.n = 1",
        "UPDATE goal_groups SET state = 'done', done_by = 'merge', branch = 'earlier', pr_number = NULL, pr_url = '' \
         WHERE goal_id = ?1 AND n = 1",
        "UPDATE local_prs SET base = 'earlier', title = 'Add a' WHERE ?1 != ''",
    ] {
        sqlx::query(sql).bind(&goal).execute(&pool).await.unwrap();
    }
    queued_at(&a, &goal, 1).await;
    let session = contact(&a, true).await;
    let r = merge_pr(&a, &session, &issue_of(&a, &goal).await).await;
    assert!(r.starts_with("merged:"), "{url}: {r}");
    assert_eq!(git(a.work.path(), &["show", "earlier:a.txt"]), "a");
}

/// The second one merged on Forgejo's own page, into the first one's branch: it lands with the first one's merge.
async fn one_merged_into_the_one_below_lands_with_it() {
    let a = setup().await;
    let (goal, slug, shared, bare) = forgejo_goal(&a, 3).await;
    let on = |n: i32| format!("{slug}-{n}");
    built(&a, &goal, 3).await;
    let (session, issue) = orchestrated(&a, &goal).await;
    let tip = |n: i32| git(&bare, &["rev-parse", &on(n)]);
    let at = |n: usize, sha: &str| shared.lock().unwrap().prs[n - 1]["head"]["sha"] = json!(sha);
    at(1, &tip(1));
    // The pull request page needs the account, which the review queue's first sync reads.
    a.ok("QueueService/Refresh", json!({})).await;
    let mut queue = support::stream(&a.base, "QueueService/Watch", json!({})).await;
    while queue.recv().await.unwrap()["snapshot"]["sync"]["status"] != "idle" {}
    let why = blocked(&a, json!({ "owner": "rh", "repo": "anvil", "index": 3 })).await;
    assert!(why.contains("#2 merges first"), "{why}");
    assert_eq!(mergeable(&a, &goal).await, (1, tip(1)));

    forgejo_squashes(&a, &shared, 2, Above::Kept);
    at(1, &tip(1));
    for _ in 0..2 {
        a.notify.check().await.unwrap();
        get_goal(&a, &goal).await;
    }
    for n in [1, 2] {
        assert_eq!(group_state(&a, &goal, n).await, "closed", "{n}");
    }
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["waitingPrs"], json!([pr_url(&got, 1), pr_url(&got, 3)]));
    assert_eq!(pull(&shared, 3), open(&on(2)));
    assert_eq!(mergeable(&a, &goal).await, (1, tip(1)));
    finding(&a, &goal, 2, "").await;
    let e = merge_pr(&a, &session, &issue).await;
    assert!(e.contains("finding has no verdict"), "{e}");
    finding(&a, &goal, 2, "1. Fixed").await;
    // A commit no group finished at is still refused.
    let read = tip(1);
    let me = ["-c", "user.name=F", "-c", "user.email=f@example.com"];
    let empty = git(&bare, &["mktree"]);
    let stray = [
        &me[..],
        &["commit-tree", &empty, "-p", &read, "-m", "Stray"],
    ]
    .concat();
    let stray = git(&bare, &stray);
    let first = format!("refs/heads/{}", on(1));
    git(&bare, &["update-ref", &first, &stray]);
    at(1, &stray);
    let e = merge_pr(&a, &session, &issue).await;
    assert!(e.contains("its head isn't the one"), "{e}");
    git(&bare, &["update-ref", &first, &read]);

    forgejo_squashes(&a, &shared, 1, Above::Closed);
    get_goal(&a, &goal).await;
    for n in [1, 2] {
        assert_eq!(group_state(&a, &goal, n).await, "done", "{n}");
    }
    assert_eq!(pull(&shared, 3), open("main"));
    assert_eq!(changes(&bare, "main", &on(3)), "3.txt same.txt");
    assert_eq!(git(&bare, &["show", "main:same.txt"]), "group 2");
}

/// Fact 8: the oldest open pull request is the only one that merges, for the contact and the reader, and only its own
/// findings hold it. A goal with one pull request merges as before.
#[tokio::test]
async fn the_contact_merges_only_the_oldest_pr_into_main() {
    tokio::join!(
        local_ones_merge_oldest_first(),
        one_pr_for_the_goal_merges_into_an_earlier_branch(),
        one_merged_into_the_one_below_lands_with_it(),
    );
}

/// Fact 9: the third group builds while the first two wait for the reader, who is asked for the oldest only, once.
#[tokio::test]
async fn the_goal_names_the_prs_that_wait_for_the_reader() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, &groups_plan(3)).await;
    let session = built(&a, &goal, 2).await;
    approve_planned(&a, &goal, 3).await;
    let got = get_goal(&a, &goal).await;
    let (one, two) = (pr_url(&got, 1), pr_url(&got, 2));
    let title = got["goal"]["title"].as_str().unwrap();
    // Each pull request's "Ready to merge" threads, as whether they are closed.
    let asked = async |n: usize| -> Vec<bool> {
        for _ in 0..3 {
            a.notify.check().await.unwrap();
        }
        let group = got["groups"][n - 1]["title"].as_str().unwrap();
        let subject = format!("Ready to merge: {title}: {group}");
        let found = crate::work_queue::threads(&a, &subject).await;
        found.iter().map(|t| t["closed"] == true).collect()
    };
    let status = async || {
        let args = json!({ "goal": goal });
        call_tool(&a, &session, "goal_status", args).await
    };

    assert_eq!(got["waitingPrs"], json!([one, two]));
    let said = status().await;
    assert!(said.contains(&format!("{one}, {two}")), "{said}");
    assert!(said.contains("group 3 of 3."), "{said}");
    assert_eq!(asked(1).await, [false]);
    assert_eq!(asked(2).await, [] as [bool; 0]);

    reader_merges(&a, &one).await;
    let after = get_goal(&a, &goal).await;
    assert_eq!(after["waitingPrs"], json!([two]));
    assert_eq!(after["groups"][2]["state"], "running");
    assert_eq!(asked(1).await, [true]);
    assert_eq!(asked(2).await, [false]);
    let said = status().await;
    assert!(
        said.contains(&two) && !said.contains(&format!("{one}, ")),
        "{said}"
    );
}

/// Fact 10: the first merge leaves the goal, its issue and one it covers open, also when a session linked that pull
/// request to the covered one. The last merge ends the goal and closes both; only its description says `Closes`.
#[tokio::test]
async fn only_the_last_merge_closes_the_issue() {
    let a = setup().await;
    let (goal, _, shared, _) = forgejo_goal(&a, 2).await;
    let (own, covered) = (issue_of(&a, &goal).await, issue(&a, true).await);
    let pool = a.pool().await;
    for (sql, on) in [
        (
            "UPDATE issues SET forgejo_url = 'http://forge.test/rh/anvil/issues/7' WHERE id = ?",
            &own,
        ),
        (
            "INSERT INTO goal_covers (goal_id, issue_id) SELECT id, ? FROM goals WHERE progress = 'ready'",
            &covered,
        ),
    ] {
        sqlx::query(sql).bind(on).execute(&pool).await.unwrap();
    }
    built(&a, &goal, 2).await;
    let settings = a.ok("SettingsService/GetSettings", json!({})).await["settings"].take();
    let forge = settings["forgejoBaseUrl"].as_str().unwrap();
    let link = json!({ "id": covered, "url": format!("{forge}/rh/anvil/pulls/1") });
    a.ok("IssueService/LinkIssuePr", link).await;
    let said = |n: usize| {
        let f = shared.lock().unwrap();
        let at = format!("/pulls/{n}");
        let edits = f.writes.iter().filter(|(call, _)| call.ends_with(&at));
        let bodies: Vec<&str> = edits.filter_map(|(_, w)| w["body"].as_str()).collect();
        (*bodies.last().unwrap()).to_owned()
    };
    assert!(said(1).contains("Part of #7") && !said(1).contains("Closes"));
    assert!(said(2).contains("Closes #7"), "{}", said(2));

    for (n, state, progress) in [(1, "open", "ready"), (2, "closed", "done")] {
        forgejo_squashes(&a, &shared, n, Above::Kept);
        // The second look finds the group done and the linked pull request merged.
        for _ in 0..2 {
            a.notify.check().await.unwrap();
        }
        assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], progress);
        for id in [&own, &covered] {
            let now: String = sqlx::query_scalar("SELECT state FROM issues WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(now == "closed", state == "closed", "{n}: {id} is {now}");
        }
    }
}

/// A stacked Local pull request the reader closes stays closed, also while its branch waits for a sync that conflicts:
/// no forge closed it with the merged branch below.
#[tokio::test]
async fn a_local_pr_the_reader_closes_stays_closed() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(2)).await;
    built(&a, &goal, 2).await;
    // A remote that is no forge of Anvil's: the pull requests are Local, and no group's branch is there.
    let origin = a.dir.path().join("elsewhere.git");
    let origin = origin.to_str().unwrap();
    git(a.work.path(), &["init", "-q", "--bare", origin]);
    git(a.work.path(), &["remote", "add", "origin", origin]);
    commit_files(a.work.path(), &[("2.txt", "main\n")], "Other work");
    let two = pr_url(&get_goal(&a, &goal).await, 2);
    reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["waitingPrs"], json!([two]));
    assert_eq!(
        local_prs(&a).await[1].1,
        format!("{slug}-1"),
        "it conflicts"
    );

    let path = two
        .strip_prefix("local:")
        .unwrap()
        .rsplit_once('#')
        .unwrap()
        .0;
    let pr = json!({ "local": { "path": path }, "index": 2 });
    a.ok(
        "PrService/RunPrAction",
        json!({ "pr": pr, "kind": "close" }),
    )
    .await;
    let got = get_goal(&a, &goal).await;
    assert!(
        got["waitingPrs"].as_array().is_none_or(Vec::is_empty),
        "{got}"
    );
    assert_ne!(got["groups"][1]["prOpen"], true, "{got}");
    a.notify.check().await.unwrap();
    assert_eq!(local_prs(&a).await[1].2, "closed");
}

/// The AI review of the pull request at `url` finished `ms` after the epoch, with an important finding.
async fn reviewed(a: &Anvil, url: &str, ms: i64) {
    sqlx::query(
        "INSERT INTO ai_reviews (pr, run_id, head_sha, model, prompt, written_ms, summary) \
         VALUES (?1, 'r', 'h', 'm', 'p', ?2, '{\"important\":1}') \
         ON CONFLICT(pr) DO UPDATE SET written_ms = excluded.written_ms",
    )
    .bind(url)
    .bind(ms)
    .execute(&a.pool().await)
    .await
    .unwrap();
}

/// Pull request `n` of the stack as the pages name it.
fn local(a: &Anvil, n: usize) -> Value {
    let path = std::fs::canonicalize(a.work.path()).unwrap();
    json!({ "local": { "path": path }, "index": n })
}

/// What the goal says its session has to look at, per group.
pub(crate) async fn looks(a: &Anvil, goal: &str) -> Vec<String> {
    let got = get_goal(a, goal).await;
    let groups = got["groups"].as_array().unwrap().iter();
    groups
        .map(|g| g["look"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Why a pull request that nothing of its stack holds can't merge yet.
const FREE: &str = "Not merged: it needs your approval at its current head.";

/// Step 4.1: findings on the first pull request while the third group is built hold it and the one above, for the reader
/// and the point of contact. The session isn't told while it builds. A session that ended holds nothing.
#[tokio::test]
async fn a_pr_that_owes_a_fix_holds_the_ones_above() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, &groups_plan(3)).await;
    let session = built(&a, &goal, 2).await;
    approve_planned(&a, &goal, 3).await;
    let (point, issue) = orchestrated(&a, &goal).await;
    assert_eq!(blocked(&a, local(&a, 1)).await, FREE);
    reviewed(&a, &pr_url(&get_goal(&a, &goal).await, 1), 1).await;
    // Seen twice, it is owed once.
    for _ in 0..2 {
        a.notify.check().await.unwrap();
    }
    let what = "#1: the AI review finished (review_findings 1)";
    assert_eq!(looks(&a, &goal).await, [what, "", ""]);
    let why = blocked(&a, local(&a, 1)).await;
    assert!(why.contains(what), "{why}");
    let why = blocked(&a, local(&a, 2)).await;
    assert!(why.contains("#1 merges first"), "{why}");
    let r = merge_pr(&a, &point, &issue).await;
    assert!(r.contains(what), "{r}");
    let r = call_tool(&a, &session, "goal_status", json!({ "goal": goal })).await;
    assert!(
        r.contains("needs the session before it merges: #1: the AI"),
        "{r}"
    );
    let woken: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notify_handoffs WHERE wakes != ''")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(woken, 0);
    let wt = worktree(&a, &goal, 1);
    let on = git(&wt, &["branch", "--show-current"]);
    assert!(on.ends_with("-3"), "the build goes on: {on}");

    a.terminals.end(&session, "closed").await.unwrap();
    assert_eq!(blocked(&a, local(&a, 1)).await, FREE);
}

/// On Local: an event during the third group waits for its description. The session then fixes the first pull request;
/// Anvil carries the fix up, leaves the conflict it makes in the second's files, and only then starts the fourth group.
async fn a_fix_goes_up_before_the_next_group() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(4)).await;
    let session = built(&a, &goal, 2).await;
    let (repo, wt) = (a.work.path(), worktree(&a, &goal, 1));
    let on = |n: i32| format!("{slug}-{n}");
    let here = || git(&wt, &["branch", "--show-current"]);
    approve_planned(&a, &goal, 3).await;
    writes(&a, &goal, 3);
    reviewed(&a, &pr_url(&get_goal(&a, &goal).await, 1), 1).await;
    a.notify.check().await.unwrap();
    steps_and_finish(&a, &session, &["3.1"]).await;
    assert_eq!(here(), on(3));
    let r = gated(&a, &session).await;
    assert!(
        r.contains("Before anything else: #1: the AI review finished (review_findings 1)"),
        "{r}"
    );
    assert_eq!(here(), on(1));
    assert_eq!(group_state(&a, &goal, 4).await, "not_started");
    let start = json!({ "goalId": goal, "n": 4, "kind": "claude" });
    let why = a.refused("GoalService/StartGroup", start).await;
    assert!(why.contains("has looked at #1"), "{why}");

    let gate = async || call_tool(&a, &session, "final_gate", json!({})).await;
    let commits = async |message: &str| {
        let r = call_tool(&a, &session, "commit", json!({ "message": message })).await;
        assert!(r.starts_with("committed"), "{r}");
    };
    std::fs::write(wt.join("same.txt"), "group 1, fixed\n").unwrap();
    std::fs::write(wt.join("fix.txt"), "fix\n").unwrap();
    commits("Fix the first").await;
    // Seen while the session looks: another look, after this one.
    reviewed(&a, &pr_url(&get_goal(&a, &goal).await, 1), 2).await;
    a.notify.check().await.unwrap();
    let r = gate().await;
    assert!(r.starts_with("passed"), "{r}");
    assert!(r.contains("Before anything else: #1: the AI"), "{r}");
    // The conflict was found meanwhile, and waits its turn.
    let owed = looks(&a, &goal).await;
    assert_eq!(owed[1], "#2 conflicts with the pull request below it");
    let r = gate().await;
    assert!(
        r.contains("Before anything else: #2 conflicts") && r.contains("in `same.txt`"),
        "{r}"
    );
    assert_eq!(here(), on(2));
    let r = gate().await;
    assert!(r.contains("Commit or remove these first"), "{r}");
    std::fs::write(wt.join("same.txt"), "group 2\n").unwrap();
    commits("Take the fix in").await;
    let r = gate().await;
    assert!(r.contains("Group 4 has started in this session"), "{r}");
    assert_eq!(here(), on(4));
    assert_eq!(looks(&a, &goal).await, ["", "", "", ""]);
    for n in 1..=4 {
        let fix = git(repo, &["show", &format!("{}:fix.txt", on(n))]);
        assert_eq!(fix, "fix", "{n}");
    }
    assert_eq!(
        git(repo, &["show", &format!("{}:same.txt", on(3))]),
        "group 3"
    );
    assert_eq!(changes(repo, &on(1), &on(2)), "2.txt same.txt");
    assert_eq!(blocked(&a, local(&a, 1)).await, FREE);
}

/// On Forgejo, with every group built and the session at rest: a comment on the first pull request wakes it on that
/// branch. A file it left behind is saved. The fix reaches origin's branches above, and the worktree goes back to the last.
async fn a_session_at_rest_wakes_on_the_branch() {
    let a = setup().await;
    printing_cli(&a).await;
    let (goal, slug, shared, bare) = forgejo_goal(&a, 2).await;
    let session = built(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    let on = |n: i32| format!("{slug}-{n}");
    let here = || git(&wt, &["branch", "--show-current"]);
    shared.lock().unwrap().prs[0]["comments"] = json!(1);
    a.notify.check().await.unwrap();
    let owed = "#1 has a new comment (pr_comments 1)";
    assert_eq!(looks(&a, &goal).await[0], owed);
    assert_eq!(here(), on(2), "the session still runs");
    std::fs::write(wt.join("left.txt"), "left\n").unwrap();
    crate::local_goal_flow::until("the session rests", async || {
        a.terminals.rest(&session).await.unwrap()
    })
    .await;
    session_until(&a.base, &session, |s| s["state"] == "awaiting").await;
    a.notify.check().await.unwrap();
    session_until(&a.base, &session, |s| s["running"] == true).await;
    assert_eq!(here(), on(1));
    shows(&a, &session, &format!("[Anvil] {owed}.")).await;
    let saved = std::fs::read_dir(a.dir.path().join("patches"))
        .unwrap()
        .count();
    assert_eq!(saved, 1);
    assert!(!wt.join("left.txt").exists());

    commit_files(&wt, &[("fix.txt", "fix\n")], "Fix");
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.starts_with("passed") && r.ends_with("Stop here."), "{r}");
    for n in [1, 2] {
        let fix = git(&bare, &["show", &format!("{}:fix.txt", on(n))]);
        assert_eq!(fix, "fix", "{n}");
    }
    assert_eq!(here(), on(2));
    assert_eq!(looks(&a, &goal).await, ["", ""]);
}

/// A queued goal whose work session ended while its next group waits for it, by the reader or by crashing, waits on the
/// reader: before a gate, and before a look. Resumed, the session goes on with it.
async fn an_ended_session_is_named() {
    let a = setup().await;
    let (_, goal, work) = crate::work_queue::queued_and_built(&a).await;
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    steps_and_finish(&a, &work, &[]).await;
    let says = async |want: &str, there: bool| {
        crate::work_queue::status_until(&a, a.work.path(), |s| {
            s["text"].as_str().unwrap_or_default().contains(want) == there
        })
        .await;
    };
    let resumed = async || {
        a.ok("TerminalService/ResumeSession", json!({ "id": work }))
            .await;
        session_until(&a.base, &work, |s| s["running"] == true).await;
        says("waits on you", false).await;
    };
    says("waits on you", false).await;
    a.terminals.end(&work, "closed").await.unwrap();
    let gate = "waits on you: its work session, which ended before group 1's final gate";
    says(gate, true).await;
    resumed().await;

    pass_gate(&a, &work).await;
    reviewed(&a, &pr_url(&get_goal(&a, &goal).await, 1), 1).await;
    a.notify.check().await.unwrap();
    let r = write_description(&a, &work).await;
    assert!(r.contains("Before anything else"), "{r}");
    a.terminals.end(&work, "crashing").await.unwrap();
    let look = "waits on you: its work session, which ended before it looked at #1";
    says(look, true).await;
    assert_eq!(group_state(&a, &goal, 2).await, "not_started");
    resumed().await;
    let r = call_tool(&a, &work, "final_gate", json!({})).await;
    assert!(r.starts_with("passed"), "{r}");
    crate::local_goal_flow::until("the second group starts", async || {
        group_state(&a, &goal, 2).await == "running"
    })
    .await;
}

/// Fact 12.
#[tokio::test]
async fn an_earlier_prs_fix_waits_for_the_group_and_is_carried_up() {
    tokio::join!(
        a_fix_goes_up_before_the_next_group(),
        a_session_at_rest_wakes_on_the_branch(),
        an_ended_session_is_named(),
    );
}

/// On Local: the first pull request closed while the second group is built. Nothing above it merges and the third group
/// waits, until it is reopened: then it starts by itself.
async fn a_closed_one_stops_the_stack() {
    let a = setup().await;
    printing_cli(&a).await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, &groups_plan(3)).await;
    let session = built(&a, &goal, 1).await;
    let act = async |kind: &str| {
        let run = json!({ "pr": local(&a, 1), "kind": kind });
        a.ok("PrService/RunPrAction", run).await;
    };
    act("close").await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(got["groups"][0]["prClosed"], true, "{got}");
    assert_ne!(got["groups"][0]["prOpen"], true, "{got}");
    approve_planned(&a, &goal, 2).await;
    writes(&a, &goal, 2);
    steps_and_finish(&a, &session, &["2.1"]).await;
    let r = gated(&a, &session).await;
    assert!(
        r.contains("Group 3 waits: #1 was closed without a merge"),
        "{r}"
    );
    let why = blocked(&a, local(&a, 2)).await;
    assert!(why.contains("stacked on #1"), "{why}");
    let r = call_tool(&a, &session, "goal_status", json!({ "goal": goal })).await;
    assert!(r.contains("closed without a merge"), "{r}");
    let waiting = get_goal(&a, &goal).await["waitingPrs"].clone();
    assert_eq!(waiting, json!([pr_url(&got, 2)]));
    a.notify.check().await.unwrap();
    assert_eq!(group_state(&a, &goal, 3).await, "not_started");

    act("reopen").await;
    a.notify.check().await.unwrap();
    crate::local_goal_flow::until("the third group starts", async || {
        group_state(&a, &goal, 3).await == "running"
    })
    .await;
    let got = get_goal(&a, &goal).await;
    assert_ne!(got["groups"][0]["prClosed"], true, "{got}");
    assert_eq!(got["groups"][2]["sessionId"], session);
    assert_eq!(blocked(&a, local(&a, 1)).await, FREE);
}

/// On Forgejo: the reader closes the second one, then the first merges and its branch is deleted. The second stays closed
/// with its base kept on origin, so it can be reopened, and is synced once it is.
async fn a_closed_one_keeps_its_base() {
    let a = setup().await;
    let (goal, slug, shared, bare) = forgejo_goal(&a, 2).await;
    built(&a, &goal, 2).await;
    let one = format!("{slug}-1");
    let state = |to: &str| shared.lock().unwrap().prs[1]["state"] = json!(to);
    state("closed");
    get_goal(&a, &goal).await;
    forgejo_squashes(&a, &shared, 1, Above::Closed);
    for _ in 0..2 {
        a.notify.check().await.unwrap();
    }
    assert_eq!(pull(&shared, 2), ("closed".to_owned(), one.clone()));
    assert_ne!(git(&bare, &["branch", "--list", &one]), "");
    state("open");
    get_goal(&a, &goal).await;
    assert_eq!(pull(&shared, 2), open("main"));
    assert_eq!(git(&bare, &["branch", "--list", &one]), "");
}

/// Fact 13.
#[tokio::test]
async fn a_pr_closed_unmerged_stops_the_ones_above() {
    tokio::join!(
        a_closed_one_stops_the_stack(),
        a_closed_one_keeps_its_base(),
        the_queue_moves_past_a_closed_one(),
    );
}

/// A queued goal stopped by a closed pull request waits on the reader, and holds no head of the queue.
async fn the_queue_moves_past_a_closed_one() {
    use crate::work_queue::queued_and_built;
    let a = setup().await;
    let (_, goal, work) = queued_and_built(&a).await;
    set_choice(&a, &goal, "GOAL_PRS_PER_GROUP").await;
    steps_and_finish(&a, &work, &[]).await;
    sqlx::query("UPDATE local_prs SET state = 'closed'")
        .execute(&a.pool().await)
        .await
        .unwrap();
    let r = gated(&a, &work).await;
    assert!(r.contains("was closed without a merge"), "{r}");
    let said = crate::work_queue::status_of(&a, a.work.path(), "RUNNING").await["text"].to_string();
    assert!(said.contains("waits on you: #1, closed"), "{said}");
    // Its page says so too, and leads to the pull request.
    let got = get_goal(&a, &goal).await;
    let build = got["goal"]["phases"].as_array().unwrap().iter();
    let build = build.clone().find(|p| p["name"] == "Build").unwrap();
    let line = "Your turn: look at #1, closed without a merge.";
    assert_eq!(build["line"], line, "{build}");
    assert_eq!(build["prUrl"], pr_url(&got, 1), "{build}");
}

/// A goal of two groups on a small crate, each fact proven by its group's own test: its id and work session, group 1 built
/// and closed.
async fn proven_goal(a: &Anvil) -> (String, String) {
    use crate::local_goal_flow::{crate_repository, ready_with, with_cargo};
    crate_repository(a);
    let group = |n: i32, test: &str| {
        let verify = with_cargo(&format!(
            "cargo test --offline --test {test} {test}_is_{test}"
        ));
        format!(
            "\n## Group {n}: Part {n}\n\nFacts: {n}\nLeaves main working: unused. Nothing reads it yet.\n\n- [ ] Do {n} — verify: `{verify}`\n"
        )
    };
    let plan = format!("# Plan: values\n{}{}", group(1, "two"), group(2, "three"));
    let tests = [
        ("1", "tests/two.rs › two_is_two"),
        ("2", "tests/three.rs › three_is_three"),
    ];
    let goal = ready_with(a, &tests, &plan).await;
    set_choice(a, &goal, "GOAL_PRS_PER_GROUP").await;
    let session = start_group(a, &goal, 1).await;
    adds(a, &goal, "two", 2);
    steps_and_finish(a, &session, &["1.1"]).await;
    (goal, session)
}

/// A function of `proven_goal`'s crate that gives `value`, and its test, committed.
fn adds(a: &Anvil, goal: &str, name: &str, value: i32) {
    let wt = worktree(a, goal, 1);
    let was = std::fs::read_to_string(wt.join("src/lib.rs")).unwrap();
    let lib = format!("{was}\npub fn {name}() -> i32 {{\n    {value}\n}}\n");
    let test = format!(
        "#[test]\nfn {name}_is_{name}() {{\n    assert_eq!(proof::{name}(), {value});\n}}\n"
    );
    let files = [
        ("src/lib.rs", lib.as_str()),
        (&format!("tests/{name}.rs"), &test),
    ];
    commit_files(&wt, &files, &format!("Add {name}"));
}

/// Group 1's pull request never had a gate: given up, its fact is checked at the base of the one its commits land with;
/// merged by the reader, nothing can be seen of it, and the report says so.
#[tokio::test]
async fn a_fact_with_no_gate_of_its_own_is_never_called_proven() {
    let last_gate = async |merged: bool| {
        let a = setup().await;
        let (goal, _) = proven_goal(&a).await;
        if merged {
            reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
        } else {
            let run = json!({ "pr": local(&a, 1), "kind": "close" });
            a.ok("PrService/RunPrAction", run).await;
            get_goal(&a, &goal).await;
            let done = json!({ "goalId": goal, "n": 1 });
            a.ok("GoalService/GroupDone", done).await;
        }
        get_goal(&a, &goal).await;
        let session = start_group(&a, &goal, 2).await;
        adds(&a, &goal, "three", 3);
        steps_and_finish(&a, &session, &["2.1"]).await;
        let r = call_tool(&a, &session, "final_gate", json!({})).await;
        let gate = kept_gates(&a, &goal).await.pop().unwrap().1;
        (gate["facts"][0]["at_base"].clone(), r)
    };
    let (given_up, merged) = tokio::join!(last_gate(false), last_gate(true));
    assert_eq!(given_up.0, "does_not_compile", "{}", given_up.1);
    assert_eq!(merged.0, "not_proven", "{}", merged.1);
    assert!(merged.1.contains("not proven at the base"), "{}", merged.1);
}

/// Fact 11: the last pull request's gate runs every fact's test at its head, and at its base only its own group's: of an
/// earlier one it says what that one's own gate saw. The AI
/// then reviews the whole goal once: the merged first group is in the diff, what others did on `main` isn't. The pull
/// request stays WIP until the gate passed.
#[tokio::test]
async fn the_whole_goal_is_reviewed_once_before_the_last_pr() {
    use crate::local_goal_flow::{MODEL, choose_model};
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let (goal, session) = proven_goal(&a).await;
    let (repo, wt) = (a.work.path(), worktree(&a, &goal, 1));
    gated(&a, &session).await;
    assert_eq!(a.pi_prompts(), "", "the group's review read this diff");
    let first = kept_gates(&a, &goal).await.pop().unwrap().1;
    commit_files(repo, &[("other.txt", "other\n")], "Other work");
    reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;

    approve_planned(&a, &goal, 2).await;
    let wip = async || {
        let pr: String = sqlx::query_scalar("SELECT title FROM local_prs WHERE number = 2")
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        pr.starts_with("WIP:")
    };
    adds(&a, &goal, "three", 3);
    steps_and_finish(&a, &session, &["2.1"]).await;
    assert!(wip().await);
    a.review_reply(FINDING);
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    let gate = kept_gates(&a, &goal).await.pop().unwrap().1;
    assert_eq!(facts(&gate), ["1", "2"]);
    let ran = |n: usize, at: &str| gate["facts"][n][at].clone();
    assert_eq!(
        (ran(0, "at_head"), ran(1, "at_head")),
        (json!("passed"), json!("passed"))
    );
    assert_eq!(first["facts"][0]["at_base"], "does_not_compile");
    assert_eq!(ran(0, "at_base"), first["facts"][0]["at_base"]);
    assert!(
        r.contains("does not compile against the base of its own pull request"),
        "{r}"
    );
    assert_ne!(ran(1, "at_base"), Value::Null);
    let sent: Vec<Value> = a
        .pi_prompts()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let prompt = sent[0]["prompt"].as_str().unwrap();
    let base = prompt
        .split("against base '")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap();
    assert!(git(&wt, &["show", "HEAD:other.txt"]).contains("other"));
    let changed = git(&wt, &["diff", "--name-only", base, "HEAD"]);
    assert_eq!(changed, "src/lib.rs\ntests/three.rs\ntests/two.rs");
    assert!(git(&wt, &["diff", base, "HEAD"]).contains("+pub fn two()"));
    assert!(wip().await);

    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    assert_eq!(a.pi_prompts().lines().count(), 1, "one review");
    assert_eq!(blocked(&a, local(&a, 2)).await, FREE);
}

async fn ends(a: &Anvil, goal: &str) {
    let end = json!({ "id": goal, "reason": "Enough." });
    a.ok("GoalService/EndGoal", end).await;
}

async fn states(a: &Anvil, goal: &str) -> Vec<String> {
    let got = get_goal(a, goal).await;
    let groups = got["groups"].as_array().unwrap().iter();
    groups
        .map(|g| g["state"].as_str().unwrap().to_owned())
        .collect()
}

/// One merged, one waiting, one being built.
async fn a_goal_ended_with_all_three_kinds() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, &groups_plan(3)).await;
    let session = built(&a, &goal, 2).await;
    let (repo, wt) = (a.work.path(), worktree(&a, &goal, 1));
    let on = |n: i32| format!("{slug}-{n}");
    reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
    get_goal(&a, &goal).await;
    approve_planned(&a, &goal, 3).await;
    writes(&a, &goal, 3);
    std::fs::write(wt.join("draft.txt"), "half\n").unwrap();

    // Cancel first: the group's own work goes, and nothing below it moves.
    let two = git(repo, &["rev-parse", &on(2)]);
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(states(&a, &goal).await, ["done", "closed", "not_started"]);
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), two);
    start_group(&a, &goal, 3).await;
    writes(&a, &goal, 3);
    std::fs::write(wt.join("draft.txt"), "half\n").unwrap();

    ends(&a, &goal).await;
    assert_eq!(states(&a, &goal).await, ["done", "carried", "carried"]);
    let prs: Vec<String> = local_prs(&a).await.into_iter().map(|p| p.2).collect();
    assert_eq!(prs, ["merged", "open", "open"]);
    assert!(!wt.exists(), "no branch needs it");
    assert_eq!(git(repo, &["rev-parse", &on(2)]), two);
    assert_eq!(git(repo, &["show", "main:1.txt"]), "x");
    let patch = get_goal(&a, &goal).await["groups"][2]["patchPath"].clone();
    let patch = std::fs::read_to_string(patch.as_str().unwrap()).unwrap();
    assert!(
        patch.contains("draft.txt") && patch.contains("3.txt"),
        "{patch}"
    );
    // The reader's from now on: nothing of the stack holds it.
    assert_eq!(blocked(&a, local(&a, 2)).await, FREE);
}

/// One merged and one being built, ended by the reader or by the issue's close: the worktree goes all the same.
async fn a_goal_ended_after_its_only_pr_merged(by_issue: bool) {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, &groups_plan(2)).await;
    built(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
    get_goal(&a, &goal).await;
    if by_issue {
        let close = json!({ "id": issue_of(&a, &goal).await, "state": "closed", "evidenceKind": "note", "evidence": "Not needed." });
        a.ok("IssueService/SetIssueState", close).await;
    } else {
        ends(&a, &goal).await;
    }
    crate::local_goal_flow::until("the worktree goes", async || !wt.exists()).await;
    assert_eq!(states(&a, &goal).await[0], "done");
}

/// Step 4.5.
#[tokio::test]
async fn a_goal_ended_halfway_keeps_what_merged() {
    tokio::join!(
        a_goal_ended_with_all_three_kinds(),
        a_goal_ended_after_its_only_pr_merged(false),
        a_goal_ended_after_its_only_pr_merged(true),
    );
}

/// Fact 1: a plan of two or more groups approved without a choice opens one pull request per group. A goal approved
/// before there was a choice keeps its one.
#[tokio::test]
async fn per_group_is_the_default_for_two_or_more_groups() {
    let a = setup().await;
    let (goal, session) = at_plan(&a).await;
    let p = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    waiting(&a, &session, "plan").await;
    let approve = json!({ "sessionId": session, "decision": "DECISION_APPROVE" });
    a.ok("GoalService/DecideGoalProposal", approve).await;
    assert!(p.await.unwrap().starts_with("approved"));
    assert_eq!(choice(&a, &goal).await, "GOAL_PRS_PER_GROUP");
    let before: String =
        sqlx::query_scalar("SELECT dflt_value FROM pragma_table_info('goals') WHERE name = 'prs'")
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(before, "'whole_goal'");
}

/// Fact 17: past 5,000 changed lines, the commit's and the step's answers and the goal page say so, and nothing is held.
/// Lockfiles, the generated client and fixtures don't count. The next group on the same pull request hears it too.
#[tokio::test]
async fn a_large_pr_says_so_while_it_is_built() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _) = ready_here(&a, &groups_plan(2)).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let large = async |n: usize| {
        let said = get_goal(&a, &goal).await["groups"][n - 1]["largePr"].clone();
        said.as_str().unwrap_or_default().to_owned()
    };
    std::fs::create_dir_all(wt.join("tests/fixtures")).unwrap();
    let files = [
        ("1.txt", 5000),
        ("package-lock.json", 900),
        ("goal_pb.ts", 900),
        ("tests/fixtures/a.txt", 900),
    ];
    for (file, lines) in files {
        std::fs::write(wt.join(file), "x\n".repeat(lines)).unwrap();
    }
    let r = call_tool(&a, &session, "commit", json!({ "message": "At the limit" })).await;
    assert!(
        r.starts_with("committed") && !r.contains("changed lines"),
        "{r}"
    );
    assert_eq!(large(1).await, "");

    std::fs::write(wt.join("same.txt"), "one\n").unwrap();
    let r = call_tool(&a, &session, "commit", json!({ "message": "One more" })).await;
    let says = "This pull request has 5,001 changed lines, over 5,000.";
    assert!(r.starts_with("committed") && r.contains(says), "{r}");
    assert!(large(1).await.starts_with(says));
    let r = call_tool(&a, &session, "complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed") && r.contains(says), "{r}");
    steps_and_finish(&a, &session, &[]).await;
    assert_eq!(group_state(&a, &goal, 2).await, "running");
    assert!(large(2).await.starts_with(says));
}
