//! The work queue (goal "A work queue…", group 2): issues the reader queues per repository, in order, through the
//! WorkService; the goals server keeps it.

use crate::support;

use serde_json::json;
use support::goals::*;

#[tokio::test]
async fn table_queues_an_issue_once_and_only_in_a_known_state() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let pool = a.pool().await;
    let insert = |state: &'static str| {
        let (pool, issue) = (pool.clone(), issue.clone());
        async move {
            sqlx::query(
                "INSERT INTO work_queue (issue_id, cwd, position, state, added_ms) VALUES (?, '/w', 0, ?, 0)",
            )
            .bind(issue)
            .bind(state)
            .execute(&pool)
            .await
        }
    };
    assert!(insert("waiting").await.is_err(), "an unknown state");
    insert("queued").await.unwrap();
    assert!(insert("queued").await.is_err(), "queued twice");
}

/// Each repository's queued issue ids, in order, once the live list matches `want`.
async fn queue_until(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    want: &[(&str, Vec<&str>)],
) {
    let ids = |v: &serde_json::Value| -> Vec<(String, Vec<String>)> {
        v["repositories"]
            .as_array()
            .map(|rs| {
                rs.iter()
                    .map(|r| {
                        let items = r["items"]
                            .as_array()
                            .map(|is| {
                                is.iter()
                                    .map(|i| i["issueId"].as_str().unwrap_or_default().to_owned())
                                    .collect()
                            })
                            .unwrap_or_default();
                        (r["cwd"].as_str().unwrap_or_default().to_owned(), items)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let want: Vec<(String, Vec<String>)> = want
        .iter()
        .map(|(cwd, items)| {
            (
                (*cwd).to_owned(),
                items.iter().map(|i| (*i).to_owned()).collect(),
            )
        })
        .collect();
    let mut last = vec![];
    let wait = async {
        while let Some(v) = rx.recv().await {
            last = ids(&v);
            if last == want {
                return;
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("the queue never became {want:?}; last {last:?}");
    }
}

#[tokio::test]
async fn add_next_move_and_remove_keep_each_repositorys_order_and_the_list_is_live() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let [one, two, three, other] = [
        issue_of(&a, "bug").await,
        issue_of(&a, "bug").await,
        issue_of(&a, "bug").await,
        issue_of(&a, "bug").await,
    ];
    // `other` is in a second repository.
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere = elsewhere.path().to_string_lossy().into_owned();
    sqlx::query("UPDATE issues SET cwd = ? WHERE id = ?")
        .bind(&elsewhere)
        .bind(&other)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let here = a.work.path().to_string_lossy().into_owned();
    let add = |id: &str, next: bool| {
        a.ok(
            "WorkService/AddWork",
            json!({ "issueId": id, "next": next, "oneShot": true }),
        )
    };
    for id in [&one, &two, &three, &other] {
        ready(&a, id).await;
    }
    add(&one, false).await;
    add(&two, false).await;
    add(&other, false).await;
    add(&three, true).await;
    let mut repos = vec![
        (
            here.as_str(),
            vec![three.as_str(), one.as_str(), two.as_str()],
        ),
        (elsewhere.as_str(), vec![other.as_str()]),
    ];
    repos.sort();
    queue_until(&mut rx, &repos).await;

    a.ok("WorkService/MoveWork", json!({ "issueId": two, "to": 0 }))
        .await;
    let mut repos = vec![
        (
            here.as_str(),
            vec![two.as_str(), three.as_str(), one.as_str()],
        ),
        (elsewhere.as_str(), vec![other.as_str()]),
    ];
    repos.sort();
    queue_until(&mut rx, &repos).await;

    a.ok("WorkService/RemoveWork", json!({ "issueId": three }))
        .await;
    a.ok("WorkService/RemoveWork", json!({ "issueId": other }))
        .await;
    queue_until(
        &mut rx,
        &[(here.as_str(), vec![two.as_str(), one.as_str()])],
    )
    .await;
}

#[tokio::test]
async fn work_queue_refuses_an_unsaved_issue_a_second_add_and_an_unknown_item() {
    let a = setup().await;
    let unsaved = issue(&a, false).await;
    let r = a
        .refused(
            "WorkService/AddWork",
            json!({ "issueId": unsaved, "oneShot": true }),
        )
        .await;
    assert!(r.contains("Save the issue"), "{r}");
    let saved = issue_of(&a, "bug").await;
    ready(&a, &saved).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": saved, "oneShot": true }),
    )
    .await;
    let r = a
        .refused(
            "WorkService/AddWork",
            json!({ "issueId": saved, "next": true, "oneShot": true }),
        )
        .await;
    assert!(r.contains("in the queue already"), "{r}");
    for method in ["WorkService/MoveWork", "WorkService/RemoveWork"] {
        let r = a.refused(method, json!({ "issueId": unsaved })).await;
        assert!(r.contains("not in the queue"), "{method}: {r}");
    }
}

#[tokio::test]
async fn the_live_list_follows_an_issues_edits_and_a_move_is_in_its_history() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let [one, two] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    for id in [&one, &two] {
        ready(&a, id).await;
        a.ok(
            "WorkService/AddWork",
            json!({ "issueId": id, "oneShot": true }),
        )
        .await;
    }
    // Any recorded change to an issue (here a comment, after its title changed) reaches the open queue page.
    sqlx::query("UPDATE issues SET title = 'Renamed' WHERE id = ?")
        .bind(&one)
        .execute(&a.pool().await)
        .await
        .unwrap();
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": one, "body": "renamed" }),
    )
    .await;
    let wait = async {
        while let Some(v) = rx.recv().await {
            if v["repositories"][0]["items"][0]["title"] == "Renamed" {
                return;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .expect("the queue never showed the new title");

    a.ok("WorkService/MoveWork", json!({ "issueId": two, "to": 0 }))
        .await;
    let got = a.ok("IssueService/GetIssue", json!({ "id": two })).await;
    let actions: Vec<&str> = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    assert!(actions.contains(&"requeued"), "{actions:?}");
}

// The runner (group 3): agents take queued issues in turn, one goal per repository.

/// A bug saved in its own repository folder (a fresh one), so each runs on its own.
async fn issue_in(a: &Anvil, dir: &std::path::Path) -> String {
    let id = issue_of(a, "bug").await;
    sqlx::query("UPDATE issues SET cwd = ? WHERE id = ?")
        .bind(dir.to_string_lossy().as_ref())
        .bind(&id)
        .execute(&a.pool().await)
        .await
        .unwrap();
    committed(a, &id).await;
    id
}

async fn turn(a: &Anvil) -> i64 {
    sqlx::query_scalar("SELECT next FROM work_turn WHERE id = 1")
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

#[tokio::test]
async fn runner_starts_each_head_with_the_next_free_agent_in_turn_wrapping_around() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let repos: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut issues = vec![];
    for r in &repos {
        issues.push(issue_in(&a, r.path()).await);
    }
    // Queued and started (`queue` presses Start): the first agent, Claude Code with its model, sets up the first issue.
    queue(&a, &issues[0]).await;
    let (state, goal, agent) = item_until(&a, &issues[0], |i| i.0 == "running").await;
    assert_eq!((state.as_str(), agent), ("running", Some(0)));
    let (first, argv) = setup_argv(&a, &goal).await;
    assert!(argv.contains(r#""--model","opus""#), "{argv}");
    assert_eq!(turn(&a).await, 1, "stored, so a restart keeps it");

    // The next issue goes to the next agent, pi with its model.
    queue(&a, &issues[1]).await;
    let (_, goal, agent) = item_until(&a, &issues[1], |i| i.0 == "running").await;
    assert_eq!(agent, Some(1));
    let kind: String = sqlx::query_scalar("SELECT kind FROM goals WHERE id = ?")
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(kind, "pi");
    assert!(
        setup_argv(&a, &goal)
            .await
            .1
            .contains(r#""--model","qwen""#)
    );
    assert_eq!(turn(&a).await, 0, "wraps around");

    // Both agents are busy: the third waits, then takes the first agent once its goal stops.
    queue(&a, &issues[2]).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(item(&a, &issues[2]).await.0, "queued");
    a.ok("TerminalService/CancelSession", json!({ "id": first }))
        .await;
    assert_eq!(
        item_until(&a, &issues[0], |i| i.0 == "done").await.0,
        "done"
    );
    let (_, _, agent) = item_until(&a, &issues[2], |i| i.0 == "running").await;
    assert_eq!(agent, Some(0));
}

async fn group_one(a: &Anvil, goal: &str) -> (String, String) {
    sqlx::query_as("SELECT state, session_id FROM goal_groups WHERE goal_id = ? AND n = 1")
        .bind(goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// A queued one-shot's group 1 runs with its agent's model, with no Start of its own; a goal the reader set up and
/// approved but didn't queue waits for the reader's Start.
#[tokio::test]
async fn group_one_starts_for_a_queued_item_and_only_for_a_queued_one() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let queued = issue_of(&a, "bug").await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    let argv: String = sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
        .bind(&started.1)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(argv.contains(r#""--model","opus""#), "{argv}");

    // A goal set up from its issue page waits for the reader's Start.
    let other = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &other).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(group_one(&a, &goal).await.0, "not_started");
}

#[tokio::test]
async fn one_per_repository_the_next_starts_when_the_last_group_closes_and_repositories_run_side_by_side()
 {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""), ("AGENT_KIND_CLAUDE", "")]).await;
    let (here, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let [first, second] = [
        issue_in(&a, here.path()).await,
        issue_in(&a, here.path()).await,
    ];
    let other = issue_in(&a, elsewhere.path()).await;
    // The other repository's issue between them: it takes the free agent while the second waits for the first.
    for i in [&first, &other, &second] {
        queue(&a, i).await;
    }
    // One goal in a repository at a time, though an agent is free; the other repository runs beside it.
    let (_, goal, agent) = item_until(&a, &first, |i| i.0 == "running").await;
    assert_eq!(agent, Some(0));
    assert_eq!(
        item_until(&a, &other, |i| i.0 == "running").await.2,
        Some(1)
    );
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(item(&a, &second).await.0, "queued");

    // The first goal's last group closed (its PR waits on the reader): it is done, and the repository's next issue
    // starts. A goal with facts finishes like a one-shot: each group's review session checked its facts.
    let pool = a.pool().await;
    sqlx::query("UPDATE goals SET progress = 'ready' WHERE id = ?")
        .bind(&goal)
        .execute(&pool)
        .await
        .unwrap();
    let facts = r#"{"facts": [{"id": "1", "text": "It works.", "accepted": true}]}"#;
    sqlx::query(
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES (?, 'facts', 1, '', ?, 0)",
    )
    .bind(&goal)
    .bind(facts)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE goal_groups SET state = 'closed' WHERE goal_id = ? AND n = 1")
        .bind(&goal)
        .execute(&pool)
        .await
        .unwrap();
    // A recorded change wakes the runner, as the close's does.
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": first, "body": "approved" }),
    )
    .await;
    assert_eq!(item_until(&a, &first, |i| i.0 == "done").await.0, "done");
    assert_eq!(
        item_until(&a, &second, |i| i.0 == "running").await.2,
        Some(0)
    );
}

/// A goal the reader set up and approved, then left out of the queue, runs nothing: the queue's head starts (it waited
/// for good, as ANVIL-316's goal held it on 2026-12-22).
#[tokio::test]
async fn an_approved_goal_left_out_of_the_queue_doesnt_hold_it() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    crate::goals::repository(&a);
    let [bug, deferred] = [issue_of(&a, "bug").await, issue(&a, true).await];
    let (_, session) = start_setup(&a, &deferred).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    ready(&a, &bug).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": bug, "oneShot": true }),
    )
    .await;
    control(&a, &bug, "WORK_CONTROL_STARTED").await;
    assert_eq!(
        item_until(&a, &bug, |i| i.0 == "running").await.0,
        "running"
    );
}

/// A goal the reader set up for an issue queued further down doesn't hold the head: the head starts (it waited for
/// good, as the queue did on 2026-12-18).
#[tokio::test]
async fn a_goal_set_up_for_a_later_queued_issue_doesnt_hold_the_head() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    crate::goals::repository(&a);
    let first = issue_of(&a, "bug").await;
    let later = issue(&a, true).await;
    // Set up and approved by the reader: its setup session is over, its goal ready.
    let (_, session) = start_setup(&a, &later).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    for id in [&first, &later] {
        ready(&a, id).await;
        a.ok(
            "WorkService/AddWork",
            json!({ "issueId": id, "oneShot": *id == first }),
        )
        .await;
    }
    control(&a, &first, "WORK_CONTROL_STARTED").await;
    assert_eq!(
        item_until(&a, &first, |i| i.0 == "running").await.0,
        "running"
    );
}

/// 28e7c740: an issue whose goal the reader set up is queued, and when its turn comes the queue runs that goal (no
/// second setup, no agent taken), starting its group 1 once the plan is approved.
#[tokio::test]
async fn a_goal_the_reader_set_up_is_adopted_when_its_issue_comes_up() {
    let a = setup().await;
    crate::goals::repository(&a);
    let mine = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &mine).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    queue(&a, &mine).await;
    let (_, adopted, agent) = item_until(&a, &mine, |i| i.0 == "running").await;
    assert_eq!((adopted.as_str(), agent), (goal.as_str(), None));
    let goals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE issue_id = ?")
        .bind(&mine)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(goals, 1, "no second goal");
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
}

/// 28e7c740: an issue queued as a one-shot starts a ready goal of one group (no setup session) and runs its group;
/// once that group closes (its PR waits on the reader) the item is done and the repository's next issue starts.
#[tokio::test]
async fn a_one_shot_runs_its_group_and_lets_the_next_issue_start_once_it_closes() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let [first, second] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    queue(&a, &second).await;
    let (_, goal, agent) = item_until(&a, &first, |i| i.0 == "running").await;
    assert_eq!(agent, Some(0));
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    // No setup: the goal is ready, and its work session is group 1's.
    let (progress, work): (String, String) =
        sqlx::query_as("SELECT progress, session_id FROM goals WHERE id = ?")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!((progress.as_str(), work), ("ready", started.1.clone()));
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(item(&a, &second).await.0, "queued");

    sqlx::query("UPDATE goal_groups SET state = 'closed' WHERE goal_id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": first, "body": "closed" }),
    )
    .await;
    assert_eq!(item_until(&a, &first, |i| i.0 == "done").await.0, "done");
    assert_eq!(
        item_until(&a, &second, |i| i.0 == "running").await.0,
        "running"
    );
}

/// A queued one-shot whose group session the reader cancels leaves the queue: the queue doesn't start its group again
/// (it went back to `not_started`), and the repository's next issue starts.
#[tokio::test]
async fn a_queued_group_the_reader_cancels_leaves_the_queue() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let [first, second] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    queue(&a, &second).await;
    let (_, goal, _) = item_until(&a, &first, |i| i.0 == "running").await;
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    a.ok("TerminalService/CancelSession", json!({ "id": started.1 }))
        .await;
    assert_eq!(item_until(&a, &first, |i| i.0 == "done").await.0, "done");
    assert_eq!(
        item_until(&a, &second, |i| i.0 == "running").await.0,
        "running"
    );
    // Waited out a few runner ticks: still not started again.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(group_one(&a, &goal).await.0, "not_started");
}

/// Waits until the goal's group `n` runs; its session.
pub(crate) async fn group_runs(a: &Anvil, goal: &str, n: i64) -> String {
    let pool = a.pool().await;
    let mut last = (String::new(), String::new());
    for _ in 0..300 {
        last =
            sqlx::query_as("SELECT state, session_id FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(goal)
                .bind(n)
                .fetch_one(&pool)
                .await
                .unwrap();
        if last.0 == "running" {
            return last.1;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("group {n} never ran: {last:?}");
}

/// ANVIL-361: a cancel takes the item off the queue once; the reader queues the issue again, and that old cancel
/// doesn't finish it before its group starts.
#[tokio::test]
async fn a_goal_queued_again_after_a_cancel_starts_that_group() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let mine = issue_of(&a, "bug").await;
    queue(&a, &mine).await;
    let (_, goal, _) = item_until(&a, &mine, |i| i.0 == "running").await;
    let session = group_runs(&a, &goal, 1).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    item_until(&a, &mine, |i| i.0 == "done").await;

    queue(&a, &mine).await;
    group_runs(&a, &goal, 1).await;
    passes(&a, &mine).await;
    let (state, adopted, _) = item(&a, &mine).await;
    assert_eq!((state.as_str(), adopted), ("running", goal));
}

/// A goal whose first group closed before its issue was queued goes on with the next one: ready means its setup is
/// finished, not its work.
#[tokio::test]
async fn a_goal_queued_between_groups_starts_its_next_group() {
    let a = setup().await;
    crate::goals::repository(&a);
    let mine = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &mine).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    sqlx::query("UPDATE goal_groups SET state = 'closed' WHERE goal_id = ? AND n = 1")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    queue(&a, &mine).await;
    group_runs(&a, &goal, 2).await;
    passes(&a, &mine).await;
    assert_eq!(item(&a, &mine).await.0, "running");
}

/// A group that closes while its item runs is followed by finish_group, which starts the next one itself: the queue
/// leaves that group alone and keeps the item running.
#[tokio::test]
async fn a_group_closed_while_its_item_runs_leaves_the_next_to_finish_group() {
    let a = setup().await;
    crate::goals::repository(&a);
    let mine = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &mine).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    queue(&a, &mine).await;
    group_runs(&a, &goal, 1).await;
    // The close as `close_running` records it, without finish_group's start of group 2 after it.
    for sql in [
        "UPDATE goal_groups SET state = 'closed' WHERE goal_id = ? AND n = 1",
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         SELECT added_ms + 60000, 'reader', '', 'goal', goal_id, 'group', '{\"state\":\"running\"}', \
         '{\"state\":\"closed\"}' FROM work_queue WHERE goal_id = ?",
    ] {
        let done = sqlx::query(sql)
            .bind(&goal)
            .execute(&a.pool().await)
            .await
            .unwrap();
        assert_eq!(done.rows_affected(), 1);
    }
    passes(&a, &mine).await;
    // Waited out as long as a start takes: still not started.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let next: String =
        sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(next, "not_started");
    assert_eq!(item(&a, &mine).await.0, "running");
}

/// A start that failed isn't sent again while its item runs; the goal queued again is a new try.
#[tokio::test]
async fn a_failed_start_is_sent_again_when_its_goal_is_queued_again() {
    let a = setup().await;
    crate::goals::repository(&a);
    let mine = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &mine).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    let wt = crate::goals::worktree(&a, &goal, 1);
    let wt = wt.to_str().unwrap();
    let branch = crate::goals::git(wt.as_ref(), &["branch", "--show-current"]);
    crate::goals::git(a.work.path(), &["worktree", "remove", "--force", wt]);
    queue(&a, &mine).await;
    for _ in 0..300 {
        if !threads(&a, "A queued goal's group 1 didn't start")
            .await
            .is_empty()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(group_one(&a, &goal).await.0, "not_started");

    // The reader puts it right, starts the group by hand and cancels it.
    crate::goals::git(a.work.path(), &["worktree", "add", wt, &branch]);
    let started = crate::goals::start_group_planning(&a, &goal, 1).await;
    a.ok("TerminalService/CancelSession", json!({ "id": started }))
        .await;
    item_until(&a, &mine, |i| i.0 == "done").await;

    queue(&a, &mine).await;
    group_runs(&a, &goal, 1).await;
}

/// A goal waiting on something only the reader can answer holds no head: with the point of contact answering
/// everything, a waiting proposal is the contact's to decide except a goal's setup — so its facts, undecided, must
/// not hold the queue overnight (ANVIL-327's night). The goal goes on when the reader decides; the item started
/// past it is untouched.
#[tokio::test]
async fn the_queue_moves_past_a_setup_goal_whose_facts_wait_on_the_reader() {
    let a = setup().await;
    crate::goals::repository(&a);
    // One pool agent to run the head and a point of contact answering everything, in one save.
    contact_with(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    // The reader set up a goal in the repository: its setup holds the queue's head.
    let held = issue(&a, true).await;
    let (_, session) = start_setup(&a, &held).await;
    let bug = issue_of(&a, "bug").await;
    queue(&a, &bug).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        item(&a, &bug).await.0,
        "queued",
        "the setup goal holds the head"
    );
    // Its facts wait on the reader's decision — the contact cannot decide them: the queue moves past the goal.
    let facts = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    assert_eq!(
        item_until(&a, &bug, |i| i.0 == "running").await.0,
        "running",
        "a facts decision the contact cannot make does not hold the queue"
    );
    // The reader decides: the goal is no longer waiting, its session has its answer, and the started item stays.
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    assert!(
        facts.await.unwrap().starts_with("accepted"),
        "the setup goes on"
    );
    assert_eq!(item(&a, &bug).await.0, "running");
}

/// With no point of contact answering, an asked step of a running group is the reader's to tick: the goal waits and
/// the queue moves past it. A group that is building (nothing asked) still holds the head.
#[tokio::test]
async fn the_queue_moves_past_a_goal_whose_running_group_asks_the_reader() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let (goal, _) = crate::goals::ready_groups(&a).await;
    let session = crate::goals::start_group(&a, &goal, 1).await;
    let bug = issue_of(&a, "bug").await;
    queue(&a, &bug).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        item(&a, &bug).await.0,
        "queued",
        "a goal that is building holds the head"
    );
    // Its group completes the verify step and asks the reader to tick the manual one: the goal now waits.
    let wt = crate::goals::worktree(&a, &goal, 1);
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
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        item(&a, &bug).await.0,
        "queued",
        "a step done and none asked is not a wait"
    );
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "1.2", "ask": "Run the app and read the log." }),
    )
    .await;
    assert!(r.contains("in the reader's inbox"), "{r}");
    assert_eq!(
        item_until(&a, &bug, |i| i.0 == "running").await.0,
        "running",
        "the asked step waits on the reader alone: the queue moves past"
    );
}

/// A queued goal whose running group proposes a plan that changes the reader's accepted facts waits on the reader
/// alone even with the contact answering everything: the next queued item starts beside it, and when the reader
/// decides, both go on — each running item settles on its own row.
#[tokio::test]
async fn the_queue_moves_past_a_queued_goal_whose_plan_changes_its_facts() {
    let a = setup().await;
    crate::goals::repository(&a);
    contact_with(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    // The reader set up a goal and its issue is queued: the queue adopts it and starts its group 1.
    let mine = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &mine).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    queue(&a, &mine).await;
    let (_, adopted, _) = item_until(&a, &mine, |i| i.0 == "running").await;
    assert_eq!(adopted, goal);
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" && !started.1.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    let plan = started.1.clone();
    let bug = issue_of(&a, "bug").await;
    queue(&a, &bug).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        item(&a, &bug).await.0,
        "queued",
        "a goal planning its group holds the head"
    );
    // The group's plan changes the fact the reader accepted: its decision is the reader's alone.
    let md = crate::goals::outline_plan(&a, &goal, 1).await.replacen(
        "scrolls smoothly",
        "scrolls fast",
        1,
    );
    let call = a.tool(&plan, "propose_steps", json!({ "markdown": md }));
    waiting(&a, &plan, "draft").await;
    assert_eq!(
        item_until(&a, &bug, |i| i.0 == "running").await.0,
        "running",
        "the queue moves past a goal waiting on a facts decision"
    );
    // The reader decides: the goal goes on beside the item that started past it, and neither stops the other.
    decide(&a, &plan, "DECISION_APPROVE", "", serde_json::Value::Null).await;
    assert!(
        call.await.unwrap().starts_with("approved"),
        "the group builds on"
    );
    // Waited out a few runner passes: the answered goal and the item started past it both still run.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(
        item(&a, &mine).await.0,
        "running",
        "the answered goal is still the queue's running item"
    );
    assert_eq!(
        item(&a, &bug).await.0,
        "running",
        "the item started past it was not stopped or skipped"
    );
    // And the repository is one running item again: the answered goal holds the head by itself. The passed item
    // leaves the queue (its group closed, as the sibling tests do), so what keeps a third one queued is the resumed
    // goal counted again, not a busy agent: the pool's one agent stands free once the passed item is done.
    let (_, bug_goal, _) = item(&a, &bug).await;
    let third = issue_of(&a, "bug").await;
    ready(&a, &third).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": third, "oneShot": true }),
    )
    .await;
    sqlx::query("UPDATE goal_groups SET state = 'closed' WHERE goal_id = ?")
        .bind(&bug_goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    // A recorded change wakes the runner, as the close's does.
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": bug, "body": "closed" }),
    )
    .await;
    assert_eq!(
        item_until(&a, &bug, |i| i.0 == "done").await.0,
        "done",
        "the passed item leaves once its group closes"
    );
    // Waited as long as a start takes: the resumed goal holds the third, as any running item does.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(
        item(&a, &third).await.0,
        "queued",
        "the answered goal holds the head again: no third one starts early"
    );
}

/// With no point of contact answering (the default), any waiting proposal is the reader's to decide: a queued
/// one-shot whose group plan waits does not hold the next item. The decides-off branch of `waiting_goals`: with
/// it dropped, the default configuration would hold the queue again on an ordinary plan.
#[tokio::test]
async fn the_queue_moves_past_a_goal_whose_plan_waits_for_the_reader_with_no_contact() {
    let a = setup().await;
    crate::goals::repository(&a);
    // Two agents: the running one-shot holds one, the second item starts on the other.
    agents(&a, &[("AGENT_KIND_CLAUDE", ""), ("AGENT_KIND_CLAUDE", "")]).await;
    let first = issue_of(&a, "bug").await;
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    control(&a, &first, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &first, |i| i.0 == "running").await;
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" && !started.1.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    // Its plan is up: no contact exists, so that decision is the reader's alone.
    let call = a.tool(
        &started.1,
        "propose_steps",
        json!({ "markdown": ONE_SHOT_PLAN }),
    );
    waiting(&a, &started.1, "draft").await;
    let second = issue_of(&a, "bug").await;
    queue(&a, &second).await;
    assert_eq!(
        item_until(&a, &second, |i| i.0 == "running").await.0,
        "running",
        "with no contact, a waiting plan does not hold the queue"
    );
    drop(call);
}

/// The queue runs one item at a time on purpose. A running one-shot whose group plan merely waits on the point of
/// contact (a plan that names no accepted fact) is NOT waiting on the reader alone, so it still holds the next item.
/// This passes today; it fails the moment the rule counts every waiting proposal.
#[tokio::test]
async fn a_queued_goal_whose_plan_waits_for_the_contact_still_holds_the_queue() {
    let a = setup().await;
    crate::goals::repository(&a);
    // Two agents so a free one is never the reason the next item waits; the contact answers everything.
    contact_with(&a, &[("AGENT_KIND_CLAUDE", ""), ("AGENT_KIND_CLAUDE", "")]).await;
    let first = issue_of(&a, "bug").await;
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    control(&a, &first, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &first, |i| i.0 == "running").await;
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" && !started.1.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    // Its group plan is up for the contact's decision: an ordinary departing plan, not a facts change.
    let call = a.tool(
        &started.1,
        "propose_steps",
        json!({ "markdown": ONE_SHOT_PLAN }),
    );
    waiting(&a, &started.1, "draft").await;
    let second = issue_of(&a, "bug").await;
    ready(&a, &second).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": second, "oneShot": true }),
    )
    .await;
    // Wait as long as a start would take: the second stays queued, a contact-decidable plan holds the head.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(
        item(&a, &second).await.0,
        "queued",
        "the contact can decide this plan, so the goal does not wait on the reader alone"
    );
    drop(call);
}

async fn commands(a: &Anvil, claude: &str, pi: &str) {
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": claude, "piCommand": pi } } }),
    )
    .await;
}

/// The first agent (pi, `model`) can't run: the second (Claude Code) takes the queued issue, the inbox says why, and
/// the skipped agent gets the next turn.
async fn skipped(a: &Anvil, first: (&str, &str), why: &str) {
    let mut inbox = support::stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    agents(a, &[first, ("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue_of(a, "bug").await;
    queue(a, &queued).await;
    // A session that keeps exiting runs with the first agent until it gives up.
    let (_, _, agent) = item_until(a, &queued, |i| i.0 == "running" && i.2 == Some(1)).await;
    assert_eq!(agent, Some(1), "the next agent took it");
    assert_eq!(turn(a).await, 0, "the skipped agent gets the next turn");
    let wait = async {
        while let Some(v) = inbox.recv().await {
            let found = v["threads"].as_array().into_iter().flatten().find(|t| {
                t["subject"] == "Agent 1 skipped"
                    && t["messages"][0]["body"]
                        .as_str()
                        .is_some_and(|b| b.contains(why))
            });
            if found.is_some() {
                return;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), wait)
        .await
        .expect("no inbox thread names the skipped agent and why");
}

#[tokio::test]
async fn skip_an_agent_whose_cli_isnt_found() {
    let a = setup().await;
    crate::goals::repository(&a);
    commands(&a, FAKE, "/nonexistent/pi").await;
    skipped(
        &a,
        ("AGENT_KIND_PI", ""),
        "its CLI `/nonexistent/pi` isn't found",
    )
    .await;
}

#[tokio::test]
async fn skip_a_pi_agent_whose_model_host_doesnt_answer() {
    let a = setup().await;
    crate::goals::repository(&a);
    // A port nothing listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // Anvil links the reader's own models.json here: replace the link, never write through it.
    let models = a.dir.path().join("cli/pi/models.json");
    std::fs::create_dir_all(models.parent().unwrap()).unwrap();
    if std::fs::symlink_metadata(&models).is_ok() {
        std::fs::remove_file(&models).unwrap();
    }
    std::fs::write(
        &models,
        json!({ "providers": { "local": { "baseUrl": format!("http://127.0.0.1:{port}/v1") } } })
            .to_string(),
    )
    .unwrap();
    skipped(
        &a,
        ("AGENT_KIND_PI", "local/m"),
        &format!("its model's host 127.0.0.1:{port} doesn't answer"),
    )
    .await;
}

/// Inbox threads with this subject, once the inbox has settled for a moment (or after 5 s of changes, which a
/// thread posted on every pass would make).
pub(crate) async fn threads(a: &Anvil, subject: &str) -> Vec<serde_json::Value> {
    let mut inbox = support::stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    let mut last = json!({});
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < until
        && let Ok(Some(v)) =
            tokio::time::timeout(std::time::Duration::from_millis(500), inbox.recv()).await
    {
        last = v;
    }
    last["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["subject"] == subject)
        .cloned()
        .collect()
}

/// Several recorded changes, each a pass of the runner.
async fn passes(a: &Anvil, issue: &str) {
    for n in 0..3 {
        a.ok(
            "IssueService/AddIssueComment",
            json!({ "id": issue, "body": format!("pass {n}") }),
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn skip_is_told_once_while_the_agent_still_cant_run() {
    let a = setup().await;
    crate::goals::repository(&a);
    commands(&a, FAKE, "/nonexistent/pi").await;
    agents(&a, &[("AGENT_KIND_PI", ""), ("AGENT_KIND_CLAUDE", "")]).await;
    let first = issue_of(&a, "bug").await;
    queue(&a, &first).await;
    item_until(&a, &first, |i| i.2 == Some(1)).await;
    // A second repository's issue waits for an agent: pi is passed over again on every pass.
    let elsewhere = tempfile::tempdir().unwrap();
    // A repository, so a thread can be posted there.
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(elsewhere.path())
            .status()
            .unwrap()
            .success()
    );
    let second = issue_in(&a, elsewhere.path()).await;
    queue(&a, &second).await;
    passes(&a, &second).await;
    assert_eq!(item(&a, &second).await.0, "queued");
    assert_eq!(threads(&a, "Agent 1 skipped").await.len(), 1);
}

#[tokio::test]
async fn skip_a_group_one_that_fails_to_start_is_sent_once_and_told() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &queued).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    // The setup's worktree is gone and its branch stays: group 1's worktree can't be made, every time.
    let wt = crate::goals::worktree(&a, &goal, 1);
    crate::goals::git(
        a.work.path(),
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    queue(&a, &queued).await;
    item_until(&a, &queued, |i| i.0 == "running").await;
    passes(&a, &queued).await;
    assert_eq!(group_one(&a, &goal).await.0, "not_started");
    let told = threads(&a, "A queued goal's group 1 didn't start").await;
    assert_eq!(told.len(), 1, "{told:?}");
}

/// Anvil stopped after the queue took an item and before its group 1 started: the next Anvil starts it, and the inbox
/// hears of no failure.
#[tokio::test]
async fn a_restart_starts_the_group_one_the_last_anvil_left() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue_of(&a, "bug").await;
    add(&a, &queued).await;
    // The queue is stopped, so nothing starts here: the rows are what the stopped Anvil left.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    sqlx::query("VACUUM INTO ?")
        .bind(db.to_str().unwrap())
        .execute(&a.pool().await)
        .await
        .unwrap();
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", db.display()))
        .await
        .unwrap();
    for sql in [
        "INSERT INTO goals (id, slug, issue_id, title, cwd, kind, progress, created_ms, updated_ms) \
         SELECT 'left', 'left', id, title, cwd, 'claude', 'ready', 1, 1 FROM issues WHERE id = ?1",
        "INSERT INTO goal_groups (goal_id, n, title, state) SELECT 'left', 1, title, 'not_started' FROM issues \
         WHERE id = ?1",
        "UPDATE work_queue SET state = 'running', goal_id = 'left', agent = 0, position = 0 WHERE issue_id = ?1",
        "INSERT OR REPLACE INTO work_control (cwd, state) SELECT cwd, 'started' FROM issues WHERE id = ?1",
    ] {
        sqlx::query(sql).bind(&queued).execute(&pool).await.unwrap();
    }
    pool.close().await;
    let b = support::goals::setup_on(dir, a.work).await;
    let mut group = group_one(&b, "left").await;
    for _ in 0..300 {
        if group.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        group = group_one(&b, "left").await;
    }
    let told = threads(&b, "A queued goal's group 1 didn't start").await;
    assert_eq!(group.0, "running", "{told:?}");
    assert!(told.is_empty(), "{told:?}");
}

/// A port whose listener's backlog is full: a connection to it waits until it times out.
async fn silent_port() -> (tokio::net::TcpListener, Vec<tokio::net::TcpStream>, u16) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(1).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut held = vec![];
    while let Ok(Ok(s)) = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    {
        held.push(s);
        assert!(held.len() < 64, "the backlog never filled");
    }
    (listener, held, port)
}

#[tokio::test]
async fn skip_a_silent_model_host_without_holding_up_the_goals() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (_listener, _held, port) = silent_port().await;
    let models = a.dir.path().join("cli/pi/models.json");
    std::fs::create_dir_all(models.parent().unwrap()).unwrap();
    if std::fs::symlink_metadata(&models).is_ok() {
        std::fs::remove_file(&models).unwrap();
    }
    std::fs::write(
        &models,
        json!({ "providers": { "local": { "baseUrl": format!("http://127.0.0.1:{port}/v1") } } })
            .to_string(),
    )
    .unwrap();
    agents(
        &a,
        &[("AGENT_KIND_PI", "local/m"), ("AGENT_KIND_CLAUDE", "")],
    )
    .await;
    let queued = issue_of(&a, "bug").await;
    // The probe waits on the host away from the goals server, which answers meanwhile.
    let asked = std::time::Instant::now();
    queue(&a, &queued).await;
    a.ok("GoalService/ListGoals", json!({})).await;
    assert!(
        asked.elapsed() < std::time::Duration::from_secs(1),
        "the goals server waited {:?}",
        asked.elapsed()
    );
    assert_eq!(item_until(&a, &queued, |i| i.2 == Some(1)).await.2, Some(1));
    let told = threads(&a, "Agent 1 skipped").await;
    assert!(
        told[0]["messages"][0]["body"]
            .as_str()
            .unwrap()
            .contains("doesn't answer"),
        "{told:?}"
    );
}

// Nothing waits unseen (group 4).

#[tokio::test]
async fn stops_reach_the_inbox_when_a_queued_goals_group_session_crashes() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue_of(&a, "bug").await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let mut group = group_one(&a, &goal).await;
    for _ in 0..300 {
        if group.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        group = group_one(&a, &goal).await;
    }
    // Its CLI kept exiting: the terminals server leaves it so (`set_state`).
    sqlx::query("UPDATE terminals SET state = 'crashing' WHERE id = ?")
        .bind(&group.1)
        .execute(&a.pool().await)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    passes(&a, &queued).await;
    let told = threads(&a, "Group 1 of a queued goal stopped").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains("its session kept exiting") && body.contains("End the goal"),
        "{body}"
    );
}

#[tokio::test]
async fn stops_reach_the_inbox_not_for_a_session_the_reader_cancelled() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue_of(&a, "bug").await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let mut group = group_one(&a, &goal).await;
    for _ in 0..300 {
        if group.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        group = group_one(&a, &goal).await;
    }
    // Cancel ends the session before the group's own state catches up.
    sqlx::query("UPDATE terminals SET state = 'cancelled' WHERE id = ?")
        .bind(&group.1)
        .execute(&a.pool().await)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    passes(&a, &queued).await;
    assert!(
        threads(&a, "Group 1 of a queued goal stopped")
            .await
            .is_empty()
    );
}

/// Only an issue the reader marked ready for work joins the queue.
#[tokio::test]
async fn only_a_ready_issue_is_queued() {
    let a = setup().await;
    let id = issue_of(&a, "bug").await;
    unready(&a, &id).await;
    let add = json!({ "issueId": id, "oneShot": true });
    let r = a.refused("WorkService/AddWork", add.clone()).await;
    assert!(
        r.contains("isn't marked ready for work, and only the reader grooms an issue"),
        "{r}"
    );
    ready(&a, &id).await;
    a.ok("WorkService/AddWork", add).await;
    assert_eq!(item(&a, &id).await.0, "queued");
}

/// Clearing the mark takes a waiting issue, and only it, out of the queue in the same call, with the reason in its
/// history. Marked again, it stays out: queuing is the reader's choice.
#[tokio::test]
async fn clearing_the_mark_unqueues_a_waiting_issue_and_marking_it_again_does_not_requeue_it() {
    let a = setup().await;
    let [id, other] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    for i in [&id, &other] {
        ready(&a, i).await;
        a.ok(
            "WorkService/AddWork",
            json!({ "issueId": i, "oneShot": true }),
        )
        .await;
    }
    let pool = a.pool().await;
    let queued = async || -> Vec<String> {
        sqlx::query_scalar("SELECT issue_id FROM work_queue ORDER BY position")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    unready(&a, &id).await;
    assert_eq!(queued().await, std::slice::from_ref(&other));
    // Cleared twice, it is recorded once.
    unready(&a, &id).await;
    let events: Vec<(String, String)> = sqlx::query_as(
        "SELECT actor, json_extract(to_json, '$.reason') FROM events WHERE subject = 'issue' AND subject_id = ? \
         AND action = 'unqueued'",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(events, [("reader".into(), "marked not ready".into())]);

    ready(&a, &id).await;
    passes(&a, &id).await;
    assert_eq!(queued().await, [other]);
}

/// An issue that runs already keeps running when its mark is cleared.
#[tokio::test]
async fn clearing_the_mark_leaves_a_running_issue_running() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let id = issue_of(&a, "bug").await;
    queue(&a, &id).await;
    item_until(&a, &id, |i| i.0 == "running").await;
    unready(&a, &id).await;
    passes(&a, &id).await;
    assert_eq!(item(&a, &id).await.0, "running");
    let got = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
    assert_ne!(got["issue"]["ready"], json!(true), "{got}");
}

/// The reader clears an issue's mark (`SetIssueReady` false).
async fn unready(a: &Anvil, issue: &str) {
    a.ok(
        "IssueService/SetIssueReady",
        json!({ "id": issue, "ready": false }),
    )
    .await;
}

/// A follow-up the reader approved and saved doesn't join the queue (it has no approved goal): the inbox says to set
/// up its goal or queue it as a one-shot.
#[tokio::test]
async fn a_saved_follow_up_is_not_queued_and_the_inbox_says_what_to_do() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (goal, _) = start_setup(&a, &issue(&a, true).await).await;
    let waiting = issue_of(&a, "bug").await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": waiting, "oneShot": true }),
    )
    .await;
    let follow = issue(&a, true).await;
    let pool = a.pool().await;
    let session: String = sqlx::query_scalar("SELECT session_id FROM issues WHERE id = ?")
        .bind(&follow)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO work_follow_ups (session_id, goal_id) VALUES (?, ?)")
        .bind(&session)
        .bind(&goal)
        .execute(&pool)
        .await
        .unwrap();
    passes(&a, &follow).await;
    let order: Vec<String> = sqlx::query_scalar(
        "SELECT issue_id FROM work_queue WHERE state = 'queued' ORDER BY position",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(order, [waiting], "the follow-up isn't queued");
    let told = threads(&a, "A follow-up is saved").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains(&follow) && body.contains("Set up its goal") && body.contains("one-shot"),
        "{body}"
    );
}

/// Main's CI as the watcher records it (`base_ci`) for the repository at `dir`, then any recorded change, which runs
/// the queue.
async fn base_ci(a: &Anvil, dir: &std::path::Path, issue: &str, state: &str) {
    base_ci_at(a, dir, issue, state, "m1").await;
}

/// `base_ci` at main's commit `sha`, with no run's address.
async fn base_ci_at(a: &Anvil, dir: &std::path::Path, issue: &str, state: &str, sha: &str) {
    let url = format!("http://forge/o/r/commit/{sha}");
    base_ci_link(a, dir, issue, state, sha, &url, false).await;
}

/// `base_ci` at main's commit `sha`, linking `url`: a run's (`run`) or the commit's.
async fn base_ci_link(
    a: &Anvil,
    dir: &std::path::Path,
    issue: &str,
    state: &str,
    sha: &str,
    url: &str,
    run: bool,
) {
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'forgejo', 'ci', 'o/r:main', 'base_ci', 'null', ?)",
    )
    .bind(
        json!({ "cwd": dir.to_string_lossy(), "sha": sha, "state": state, "url": url, "run": run })
            .to_string(),
    )
    .execute(&a.pool().await)
    .await
    .unwrap();
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": issue, "body": state }),
    )
    .await;
}

/// ANVIL-471: a run still going holds nothing: only a red one does.
#[tokio::test]
async fn main_pending_after_a_green_run_starts_the_next_item() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let next = issue_in(&a, repo.path()).await;
    base_ci_at(&a, repo.path(), &next, "passed", "m1").await;
    base_ci_at(&a, repo.path(), &next, "pending", "m2").await;
    queue(&a, &next).await;
    item_until(&a, &next, |i| i.0 == "running").await;
}

/// ANVIL-471: a run going at a new commit, or a commit no workflow runs on, doesn't prove a red main is fixed.
#[tokio::test]
async fn a_red_main_holds_the_next_item_until_a_run_passes() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let next = issue_in(&a, repo.path()).await;
    base_ci_at(&a, repo.path(), &next, "failed", "m1").await;
    queue(&a, &next).await;
    for (state, sha) in [("failed", "m1"), ("pending", "m2"), ("none", "m2")] {
        base_ci_at(&a, repo.path(), &next, state, sha).await;
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        assert_eq!(item(&a, &next).await.0, "queued", "main {state}");
    }
    base_ci_at(&a, repo.path(), &next, "passed", "m3").await;
    item_until(&a, &next, |i| i.0 == "running").await;
}

/// The watcher's ticket for a red main at `m1`: `issue` is its fix.
async fn base_fix(a: &Anvil, dir: &std::path::Path, issue: &str) {
    event(
        a,
        0,
        ("system", "anvil"),
        ("ci", "o/r:main"),
        "base_fix",
        serde_json::Value::Null,
        json!({ "cwd": dir.to_string_lossy(), "sha": "m1", "issue": issue }),
    )
    .await;
}

#[tokio::test]
async fn only_the_fix_starts_while_the_run_after_a_red_one_is_pending() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    for _ in 0..3 {
        open_pr(&a, repo.path()).await;
    }
    let (other, fix) = (
        issue_in(&a, repo.path()).await,
        issue_in(&a, repo.path()).await,
    );
    base_ci_at(&a, repo.path(), &fix, "failed", "m1").await;
    base_fix(&a, repo.path(), &fix).await;
    base_ci_at(&a, repo.path(), &fix, "pending", "m2").await;
    add(&a, &other).await;
    queue(&a, &fix).await;
    item_until(&a, &fix, |i| i.0 == "running").await;
    assert_eq!(item(&a, &other).await.0, "queued", "main holds it");
}

#[tokio::test]
async fn a_red_mains_fix_runs_while_the_queue_holds_even_behind_another_item() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let (fix, other) = (
        issue_in(&a, repo.path()).await,
        issue_in(&a, repo.path()).await,
    );
    base_ci(&a, repo.path(), &fix, "failed").await;
    ready(&a, &fix).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": fix, "oneShot": true }),
    )
    .await;
    // The watcher's fix for this red main, then the reader queues another item ahead of it.
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'anvil', 'ci', 'o/r:main', 'base_fix', 'null', ?)",
    )
    .bind(json!({ "cwd": repo.path().to_string_lossy(), "sha": "m1", "issue": fix }).to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
    ready(&a, &other).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": other, "next": true, "oneShot": true }),
    )
    .await;
    control(&a, &fix, "WORK_CONTROL_STARTED").await;
    item_until(&a, &fix, |i| i.0 == "running").await;
    assert_eq!(item(&a, &other).await.0, "queued", "main holds it");
}

/// A deferred ticket lifts the hold only at the red commits it was filed or commented at: a new red commit holds the
/// queue again, block keeps it held, and the latest decision, a defer, lets the next item start.
#[tokio::test]
async fn a_deferred_ticket_lifts_the_hold_for_its_red_commit_only() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let cwd = repo.path().to_string_lossy().into_owned();
    let (next, first, second) = (
        issue_in(&a, repo.path()).await,
        issue_in(&a, repo.path()).await,
        issue_in(&a, repo.path()).await,
    );
    let fix = |ticket: String, sha: &'static str| {
        let (a, cwd) = (&a, cwd.clone());
        async move {
            event(
                a,
                0,
                ("system", "anvil"),
                ("ci", "o/r:main"),
                "base_fix",
                serde_json::Value::Null,
                json!({ "cwd": cwd, "sha": sha, "issue": ticket }),
            )
            .await;
        }
    };
    let decide = |ticket: String, decision: &'static str| {
        let a = &a;
        async move {
            event(
                a,
                0,
                ("session", "contact"),
                ("issue", &ticket),
                "triage",
                serde_json::Value::Null,
                json!({ "decision": decision }),
            )
            .await;
        }
    };
    let held = |why: &'static str| {
        let (a, next) = (&a, next.clone());
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            assert_eq!(item(a, &next).await.0, "queued", "{why}");
        }
    };
    // The first ticket, at m1, deferred: main red again at m2 still holds.
    fix(first.clone(), "m1").await;
    decide(first.clone(), "defer").await;
    base_ci_at(&a, repo.path(), &next, "failed", "m2").await;
    queue(&a, &next).await;
    held("a defer at m1 lifts nothing at m2").await;
    // The ticket at m2, blocked: still held.
    fix(second.clone(), "m2").await;
    decide(second.clone(), "block").await;
    base_ci_at(&a, repo.path(), &next, "failed", "m2").await;
    held("blocked").await;
    // Deferred: the next item starts while main stays red at m2.
    decide(second.clone(), "defer").await;
    base_ci_at(&a, repo.path(), &next, "failed", "m2").await;
    item_until(&a, &next, |i| i.0 == "running").await;
}

/// One ledger event, as recorded.
async fn event(
    a: &Anvil,
    at: i64,
    actor: (&str, &str),
    subject: (&str, &str),
    action: &str,
    from: serde_json::Value,
    to: serde_json::Value,
) {
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(at)
    .bind(actor.0)
    .bind(actor.1)
    .bind(subject.0)
    .bind(subject.1)
    .bind(action)
    .bind(from.to_string())
    .bind(to.to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
}

/// "Since you left" (goal overnight-work, group 6): from the ledger since a time, each queue item that ran with its PR
/// and state, each decision a session made in the reader's place with its reason, and what waits on the reader.
#[tokio::test]
async fn since_you_left_lists_what_ran_what_the_contact_decided_and_what_waits() {
    let a = setup().await;
    let pool = a.pool().await;
    let repo = a.work.path().to_string_lossy().into_owned();
    const T: i64 = 1_000_000;
    for (id, title) in [("ran", "Speed up the diff"), ("old", "An old one")] {
        sqlx::query(
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
             VALUES (?, ?, '', 'claude', ?, 'x', 'saved', 0, 0)",
        )
        .bind(id)
        .bind(&repo)
        .bind(title)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms) VALUES (?, ?, 0, 'done', ?, 0)",
        )
        .bind(id)
        .bind(&repo)
        .bind(format!("g-{id}"))
        .execute(&pool)
        .await
        .unwrap();
    }
    // Goal g-ran: PR #7 merged; its group 1 asked the reader to tick a manual step (what waits).
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g-ran', 'ran', 'ran', 'Ran', ?, 'claude', 'ready', 0, 0)",
    )
    .bind(&repo)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state, pr_url, pr_number) \
         VALUES ('g-ran', 1, 'One', 'running', 'https://forge.example/o/r/pulls/7', 7)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_steps (goal_id, group_n, id, text, asked_ms, ask) \
         VALUES ('g-ran', 1, '1.1', 'Check the page', ?, 'Look.')",
    )
    .bind(T)
    .execute(&pool)
    .await
    .unwrap();
    let contact = ("session", "contact-1");
    let null = serde_json::Value::Null;
    event(
        &a,
        T - 50,
        ("system", "anvil"),
        ("issue", "old"),
        "work_done",
        null.clone(),
        json!({ "why": "done" }),
    )
    .await;
    event(
        &a,
        T + 10,
        ("system", "anvil"),
        ("issue", "ran"),
        "work_started",
        null.clone(),
        json!({ "goal": "g-ran" }),
    )
    .await;
    event(
        &a,
        T + 20,
        contact,
        ("goal", "g-ran"),
        "decided",
        json!({ "stage": "plan", "n": 1 }),
        json!({ "decision": "approved_with_feedback", "feedback": "It covers every fact." }),
    )
    .await;
    // The reader's own decision is not the contact's.
    event(
        &a,
        T + 21,
        ("reader", ""),
        ("goal", "g-ran"),
        "decided",
        json!({ "stage": "facts", "n": 1 }),
        json!({ "decision": "approved", "feedback": "" }),
    )
    .await;
    event(&a, T + 30, contact, ("goal", "g-ran"), "step", null.clone(),
        json!({ "group": 1, "step": "1.2", "done": true, "reason": "CLAUDE.md is AGENTS.md here", "command": "grep -q x AGENTS.md" })).await;
    // A group session's own tick is not a decision in the reader's place.
    event(
        &a,
        T + 31,
        ("session", "group-1"),
        ("goal", "g-ran"),
        "step",
        null.clone(),
        json!({ "group": 1, "step": "1.3", "done": true, "evidence": "seen" }),
    )
    .await;
    let pr = pr_number(&a, "g-ran").await;
    event(
        &a,
        T + 40,
        ("system", "forgejo"),
        ("goal", "g-ran"),
        "pr_event",
        null.clone(),
        json!({ "kind": "merged", "group": 1, "pr": pr }),
    )
    .await;
    event(
        &a,
        T + 41,
        contact,
        ("goal", "g-ran"),
        "contact_merge",
        null.clone(),
        json!({ "pr": 7, "head": "abcdef0123456789", "reason": "CI green and reviewed." }),
    )
    .await;
    event(
        &a,
        T + 50,
        ("system", "anvil"),
        ("issue", "ran"),
        "work_done",
        null.clone(),
        json!({ "why": "done" }),
    )
    .await;
    // Any recorded change refreshes the inbox's lists.
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": "ran", "body": "x" }),
    )
    .await;

    let mut report = json!(null);
    for _ in 0..50 {
        report = a
            .ok("WorkService/GetSinceReport", json!({ "sinceMs": T }))
            .await;
        if report["waits"].as_array().is_some_and(|w| !w.is_empty()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "only what ran since: {report}");
    let item = &items[0];
    assert_eq!(item["issueId"], "ran");
    assert_eq!(item["title"], "Speed up the diff");
    assert_eq!(item["state"], "WORK_STATE_DONE");
    assert_eq!(item["prNumber"], "7");
    assert_eq!(item["prState"], "SINCE_PR_STATE_MERGED");
    assert_eq!(item["ended"], "done");
    // Each decision in the reader's words, with the goal it was for.
    assert!(
        report["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["title"] == "Ran"),
        "{report}"
    );
    let decisions: Vec<(String, String)> = report["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["what"].as_str().unwrap().to_owned(),
                d["reason"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        decisions,
        [
            (
                "approved the plan proposal with a note".into(),
                "It covers every fact.".into()
            ),
            (
                "ticked step 1.2 after running `grep -q x AGENTS.md`".into(),
                "CLAUDE.md is AGENTS.md here".into()
            ),
            (
                "merged #7 at abcdef0123".into(),
                "CI green and reviewed.".into()
            ),
        ]
    );
    let waits = report["waits"].as_array().unwrap();
    // What waits shows its title, and opens on the Inbox page.
    assert!(
        waits.iter().any(|w| w["kind"] == "manual step"
            && w["title"] == "Check the page"
            && w["open"] == "step=g-ran 1.1"),
        "{report}"
    );
}

#[tokio::test]
async fn queue_control_table_keeps_one_known_state_per_repository() {
    let a = setup().await;
    let pool = a.pool().await;
    let insert = |state: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query("INSERT INTO work_control (cwd, state) VALUES ('/w', ?)")
                .bind(state)
                .execute(&pool)
                .await
        }
    };
    assert!(insert("paused").await.is_err(), "an unknown state");
    insert("started").await.unwrap();
    assert!(
        insert("stopped").await.is_err(),
        "a second row for one repository"
    );
}

/// Each repository's control on the live list, once `ok` holds.
async fn control_until(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    cwd: &str,
    want: &str,
) {
    let mut last = String::new();
    let wait = async {
        while let Some(v) = rx.recv().await {
            let got = v["repositories"].as_array().and_then(|rs| {
                rs.iter()
                    .find(|r| r["cwd"] == cwd)
                    .map(|r| r["control"].as_str().unwrap_or_default().to_owned())
            });
            last = got.unwrap_or_default();
            if last == want {
                return;
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("{cwd}'s control never became {want}; last {last:?}");
    }
}

#[tokio::test]
async fn queue_control_is_stopped_by_default_and_set_work_control_shows_on_the_list() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let one = issue_of(&a, "bug").await;
    let here = a.work.path().to_string_lossy().into_owned();
    queue(&a, &one).await;
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;

    control(&a, &one, "WORK_CONTROL_STARTED").await;
    control_until(&mut rx, &here, "WORK_CONTROL_STARTED").await;
    let (from, to): (String, String) = sqlx::query_as(
        "SELECT from_json, to_json FROM events WHERE subject = 'repo' AND subject_id = ? AND action = 'work_control'",
    )
    .bind(&here)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert!(
        from.contains("stopped") && to.contains("started"),
        "{from} → {to}"
    );

    a.refused(
        "WorkService/SetWorkControl",
        json!({ "cwd": here, "control": "WORK_CONTROL_UNSPECIFIED" }),
    )
    .await;
    a.refused(
        "WorkService/SetWorkControl",
        json!({ "cwd": "", "control": "WORK_CONTROL_STARTED" }),
    )
    .await;
}

/// ANVIL-278: the Work queue page called every repository with nothing queued Stopped, whatever its control.
#[tokio::test]
async fn a_started_repository_with_nothing_queued_is_listed_with_its_control() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let set = |to: &str| {
        a.ok(
            "WorkService/SetWorkControl",
            json!({ "cwd": here, "control": to }),
        )
    };
    set("WORK_CONTROL_STARTED").await;
    control_until(&mut rx, &here, "WORK_CONTROL_STARTED").await;
    set("WORK_CONTROL_STOPPED").await;
    queue_until(&mut rx, &[]).await;
}

/// Queues `issue` without touching its repository's control.
async fn add(a: &Anvil, issue: &str) {
    ready(a, issue).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": issue, "oneShot": true }),
    )
    .await;
}

#[tokio::test]
async fn queue_control_stopped_by_default_starts_nothing() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let one = issue_of(&a, "bug").await;
    add(&a, &one).await;
    // The runner acts on the ledger's commit within milliseconds: a second is ample.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &one).await.0, "queued");
}

#[tokio::test]
async fn queue_control_start_starts_the_head() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let one = issue_of(&a, "bug").await;
    add(&a, &one).await;
    control(&a, &one, "WORK_CONTROL_STARTED").await;
    assert_eq!(
        item_until(&a, &one, |i| i.0 == "running").await.0,
        "running"
    );
}

#[tokio::test]
async fn queue_control_kept_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let repo = dir.path().join("repo");
    let cwd = repo.to_string_lossy().into_owned();
    let (now, _) = support::clock(0);
    let first = support::anvil(&db, now.clone()).await;
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state, ready) \
         VALUES ('kept', ?, '', 'claude', 'Kept', 'x', 'saved', 0, 0, 'bug', 'open', 1)",
    )
    .bind(&cwd)
    .execute(&first.actors.pool)
    .await
    .unwrap();
    first
        .call(
            "WorkService/AddWork",
            json!({ "issueId": "kept", "oneShot": true }),
        )
        .await;
    first
        .call(
            "WorkService/SetWorkControl",
            json!({ "cwd": cwd, "control": "WORK_CONTROL_STARTED" }),
        )
        .await;
    drop(first);
    let again = support::anvil(&db, now).await;
    let mut rx = support::stream(&again.base, "WorkService/WatchWork", json!({})).await;
    control_until(&mut rx, &cwd, "WORK_CONTROL_STARTED").await;
}

/// Two issues queued in one repository, its queue started and the first running: (first, second, first's goal).
async fn running_pair(a: &Anvil) -> (String, String, String) {
    agents(
        a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let [first, second] = [issue_of(a, "bug").await, issue_of(a, "bug").await];
    add(a, &first).await;
    add(a, &second).await;
    control(a, &first, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(a, &first, |i| i.0 == "running").await;
    (first, second, goal)
}

#[tokio::test]
async fn queue_control_stop_keeps_the_running_item_and_starts_no_other() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let (first, second, goal) = running_pair(&a).await;
    control(&a, &first, "WORK_CONTROL_STOPPED").await;
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &first).await.0, "running");
    let (session, _) = setup_argv(&a, &goal).await;
    session_until(&a.base, &session, |s| s["state"] == "paused").await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(item_until(&a, &first, |i| i.0 == "done").await.0, "done");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &second).await.0, "queued");
}

#[tokio::test]
async fn queue_control_stopping_stops_after_the_running_item() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let (first, second, goal) = running_pair(&a).await;
    control(&a, &first, "WORK_CONTROL_STOPPING").await;
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPING").await;
    assert_eq!(item(&a, &first).await.0, "running");

    let (session, _) = setup_argv(&a, &goal).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(item_until(&a, &first, |i| i.0 == "done").await.0, "done");
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &second).await.0, "queued");
}

#[tokio::test]
async fn queue_control_stopping_with_none_running_stops_at_once() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let one = issue_of(&a, "bug").await;
    add(&a, &one).await;
    control(&a, &one, "WORK_CONTROL_STOPPING").await;
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;
    let by: (String, String) = sqlx::query_as(
        "SELECT actor, actor_ref FROM events WHERE subject = 'repo' AND action = 'work_control' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(by, ("system".to_owned(), "anvil".to_owned()));
    assert_eq!(item(&a, &one).await.0, "queued");
}

// Named agents (group 2): an issue's own pick from the pool, kept as a copy.

/// The live list's named agent of `issue`, once it is `want` (`Value::Null`: none).
async fn listed_agent(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    issue: &str,
    want: serde_json::Value,
) {
    let mut last = serde_json::Value::Null;
    let wait = async {
        while let Some(v) = rx.recv().await {
            let items = v["repositories"].as_array().cloned().unwrap_or_default();
            let found = items
                .iter()
                .flat_map(|r| r["items"].as_array().cloned().unwrap_or_default())
                .find(|i| i["issueId"] == issue);
            if let Some(i) = found {
                last = i["agent"].clone();
                if last == want {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("{issue}'s agent never became {want}; last {last}");
    }
}

#[tokio::test]
async fn named_agent_pick_is_a_copy_shown_on_the_list_and_cleared() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let [one, other] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    let pi = json!({ "kind": "AGENT_KIND_PI", "model": "qwen" });
    ready(&a, &one).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": one, "agent": pi, "oneShot": true }),
    )
    .await;
    listed_agent(&mut rx, &one, pi.clone()).await;

    // The pool changes; the pick is a copy and stays.
    agents(&a, &[("AGENT_KIND_CLAUDE", "sonnet")]).await;
    add(&a, &other).await;
    listed_agent(&mut rx, &other, serde_json::Value::Null).await;
    // An unchanged list isn't sent again: a new stream starts with it.
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    listed_agent(&mut rx, &one, pi.clone()).await;

    // Not in the pool now: refused, at queuing and on a queued item.
    a.refused(
        "WorkService/SetWorkAgent",
        json!({ "issueId": other, "agent": pi }),
    )
    .await;
    let unqueued = issue_of(&a, "bug").await;
    a.refused(
        "WorkService/AddWork",
        json!({ "issueId": unqueued, "agent": pi, "oneShot": true }),
    )
    .await;
    let sonnet = json!({ "kind": "AGENT_KIND_CLAUDE", "model": "sonnet" });
    a.refused(
        "WorkService/SetWorkAgent",
        json!({ "issueId": unqueued, "agent": sonnet }),
    )
    .await;
    a.ok(
        "WorkService/SetWorkAgent",
        json!({ "issueId": other, "agent": sonnet }),
    )
    .await;
    listed_agent(&mut rx, &other, sonnet).await;

    // None clears it.
    a.ok("WorkService/SetWorkAgent", json!({ "issueId": one }))
        .await;
    listed_agent(&mut rx, &one, serde_json::Value::Null).await;
}

/// Queues `issue` naming its agent (kind, model), without touching its repository's control.
async fn add_named(a: &Anvil, issue: &str, agent: (&str, &str)) {
    ready(a, issue).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": issue, "agent": { "kind": agent.0, "model": agent.1 }, "oneShot": true }),
    )
    .await;
}

/// The stored pick of an item: (agent_kind, agent_model).
async fn pick(a: &Anvil, issue: &str) -> (String, String) {
    sqlx::query_as("SELECT agent_kind, agent_model FROM work_queue WHERE issue_id = ?")
        .bind(issue)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

async fn turn_now(a: &Anvil) -> Option<i64> {
    sqlx::query_scalar("SELECT next FROM work_turn WHERE id = 1")
        .fetch_optional(&a.pool().await)
        .await
        .unwrap()
}

/// A running item's goal's setup session is cancelled, and the item leaves the queue.
async fn end_item(a: &Anvil, issue: &str) {
    let (_, goal, _) = item(a, issue).await;
    let (session, _) = setup_argv(a, &goal).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    item_until(a, issue, |i| i.0 == "done").await;
}

#[tokio::test]
async fn named_agent_runs_without_moving_the_turn() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let one = issue_of(&a, "bug").await;
    add_named(&a, &one, ("AGENT_KIND_PI", "qwen")).await;
    control(&a, &one, "WORK_CONTROL_STARTED").await;
    let (_, goal, agent) = item_until(&a, &one, |i| i.0 == "running").await;
    assert_eq!(agent, None, "no pool agent");
    assert!(
        setup_argv(&a, &goal)
            .await
            .1
            .contains(r#""--model","qwen""#)
    );
    assert_eq!(turn_now(&a).await, None, "the turn didn't move");
    assert_eq!(pick(&a, &one).await, ("pi".into(), "qwen".into()), "kept");
}

#[tokio::test]
async fn named_agent_survives_a_pool_edit() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let one = issue_of(&a, "bug").await;
    add_named(&a, &one, ("AGENT_KIND_PI", "qwen")).await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    control(&a, &one, "WORK_CONTROL_STARTED").await;
    let (_, goal, agent) = item_until(&a, &one, |i| i.0 == "running").await;
    assert_eq!(agent, None);
    let kind: String = sqlx::query_scalar("SELECT kind FROM goals WHERE id = ?")
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(kind, "pi");
    assert!(
        setup_argv(&a, &goal)
            .await
            .1
            .contains(r#""--model","qwen""#)
    );
}

#[tokio::test]
async fn named_agent_busy_waits_and_keeps_its_pick() {
    let a = setup().await;
    crate::goals::repository(&a);
    // (a) The same CLI and model already run another repository's item.
    agents(
        &a,
        &[("AGENT_KIND_PI", "qwen"), ("AGENT_KIND_CLAUDE", "opus")],
    )
    .await;
    let elsewhere = tempfile::tempdir().unwrap();
    let other = issue_in(&a, elsewhere.path()).await;
    queue(&a, &other).await;
    assert_eq!(
        item_until(&a, &other, |i| i.0 == "running").await.2,
        Some(0)
    );
    let named = issue_of(&a, "bug").await;
    add_named(&a, &named, ("AGENT_KIND_PI", "qwen")).await;
    control(&a, &named, "WORK_CONTROL_STARTED").await;
    passes(&a, &named).await;
    assert_eq!(
        item(&a, &named).await.0,
        "queued",
        "it waits, the free Claude Code doesn't take it"
    );
    assert_eq!(pick(&a, &named).await, ("pi".into(), "qwen".into()));
    assert!(
        threads(&a, "A picked agent was passed over")
            .await
            .is_empty()
    );
    end_item(&a, &other).await;
    let (_, goal, agent) = item_until(&a, &named, |i| i.0 == "running").await;
    assert_eq!(agent, None);
    assert!(
        setup_argv(&a, &goal)
            .await
            .1
            .contains(r#""--model","qwen""#)
    );
    end_item(&a, &named).await;

    // (b) Its CLI already runs 2 items, on other models.
    agents(
        &a,
        &[
            ("AGENT_KIND_PI", "m1"),
            ("AGENT_KIND_PI", "m2"),
            ("AGENT_KIND_PI", "m3"),
        ],
    )
    .await;
    control(&a, &named, "WORK_CONTROL_STOPPED").await;
    let third = issue_of(&a, "bug").await;
    add_named(&a, &third, ("AGENT_KIND_PI", "m3")).await;
    // Its model is no longer in the pool: the pool's runs are on m1 and m2, never its own.
    agents(&a, &[("AGENT_KIND_PI", "m1"), ("AGENT_KIND_PI", "m2")]).await;
    let dirs: Vec<tempfile::TempDir> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut running = vec![];
    for d in &dirs {
        let id = issue_in(&a, d.path()).await;
        queue(&a, &id).await;
        item_until(&a, &id, |i| i.0 == "running").await;
        running.push(id);
    }
    control(&a, &third, "WORK_CONTROL_STARTED").await;
    passes(&a, &third).await;
    assert_eq!(item(&a, &third).await.0, "queued");
    end_item(&a, &running[0]).await;
    assert_eq!(item_until(&a, &third, |i| i.0 == "running").await.2, None);
}

#[tokio::test]
async fn named_agent_cli_not_found_falls_to_the_pool_and_is_told_once() {
    let a = setup().await;
    crate::goals::repository(&a);
    commands(&a, FAKE, "/nonexistent/pi").await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""), ("AGENT_KIND_PI", "")]).await;
    let named = issue_of(&a, "bug").await;
    add_named(&a, &named, ("AGENT_KIND_PI", "")).await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    // The pool's only agent is busy elsewhere: the item waits, passed over on every pass.
    let elsewhere = tempfile::tempdir().unwrap();
    let other = issue_in(&a, elsewhere.path()).await;
    queue(&a, &other).await;
    item_until(&a, &other, |i| i.0 == "running").await;
    control(&a, &named, "WORK_CONTROL_STARTED").await;
    passes(&a, &named).await;
    assert_eq!(item(&a, &named).await.0, "queued");
    let told = threads(&a, "A picked agent was passed over").await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].to_string().contains("isn't found"), "{}", told[0]);
    // Queued anew with the same pick, it is told again.
    agents(&a, &[("AGENT_KIND_CLAUDE", ""), ("AGENT_KIND_PI", "")]).await;
    a.ok("WorkService/RemoveWork", json!({ "issueId": named }))
        .await;
    add_named(&a, &named, ("AGENT_KIND_PI", "")).await;
    passes(&a, &named).await;
    assert_eq!(item(&a, &named).await.0, "queued");
    assert_eq!(threads(&a, "A picked agent was passed over").await.len(), 2);
    end_item(&a, &other).await;
    assert_eq!(
        item_until(&a, &named, |i| i.0 == "running").await.2,
        Some(0),
        "the pool's agent"
    );
    assert_eq!(pick(&a, &named).await, (String::new(), String::new()));
}

#[tokio::test]
async fn named_agent_cleared_follows_the_pool() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let one = issue_of(&a, "bug").await;
    add_named(&a, &one, ("AGENT_KIND_PI", "qwen")).await;
    a.ok("WorkService/SetWorkAgent", json!({ "issueId": one }))
        .await;
    control(&a, &one, "WORK_CONTROL_STARTED").await;
    let (_, goal, agent) = item_until(&a, &one, |i| i.0 == "running").await;
    assert_eq!(agent, Some(0));
    assert!(
        setup_argv(&a, &goal)
            .await
            .1
            .contains(r#""--model","opus""#)
    );
    assert_eq!(turn_now(&a).await, Some(1));
}

/// What a goal's session was told of main's CI, in order: whether it was red.
async fn told_of_main(a: &Anvil, goal: &str) -> Vec<bool> {
    sqlx::query_scalar(
        "SELECT json_extract(to_json, '$.red') FROM events WHERE subject = 'goal' AND subject_id = ? \
         AND action = 'main_ci' ORDER BY id",
    )
    .bind(goal)
    .fetch_all(&a.pool().await)
    .await
    .unwrap()
}

/// ANVIL-471: main turning red never stops the running item: its session is told once, and once when main is green,
/// also when its item has left the queue for its final gate by then.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_item_is_told_once_that_main_is_red_and_once_that_it_is_green() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    printing_cli(&a).await;
    let mine = issue_of(&a, "bug").await;
    let repo = cwd_of(&a, &mine).await;
    add(&a, &mine).await;
    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &mine, |i| i.0 == "running").await;
    let work = group_runs(&a, &goal, 1).await;

    base_ci_at(&a, &repo, &mine, "pending", "m1").await;
    base_ci_at(&a, &repo, &mine, "failed", "m1").await;
    shows(&a, &work, "main's CI failed at m1").await;
    for (state, sha) in [("pending", "m2"), ("failed", "m2")] {
        base_ci_at(&a, &repo, &mine, state, sha).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(told_of_main(&a, &goal).await, [true], "once");
    assert_eq!(item(&a, &mine).await.0, "running");

    base_ci_at(&a, &repo, &mine, "passed", "m3").await;
    shows(&a, &work, "main is green again at m3").await;
    base_ci_at(&a, &repo, &mine, "passed", "m4").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(told_of_main(&a, &goal).await, [true, false], "once");

    base_ci_at(&a, &repo, &mine, "failed", "m5").await;
    shows(&a, &work, "main's CI failed at m5").await;
    sqlx::query("UPDATE work_queue SET state = 'done' WHERE issue_id = ?")
        .bind(&mine)
        .execute(&a.pool().await)
        .await
        .unwrap();
    base_ci_at(&a, &repo, &mine, "passed", "m6").await;
    shows(&a, &work, "main is green again at m6").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_red_mains_fix_is_not_told_that_main_is_red() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    printing_cli(&a).await;
    let fix = issue_of(&a, "bug").await;
    let repo = cwd_of(&a, &fix).await;
    base_ci(&a, &repo, &fix, "failed").await;
    base_fix(&a, &repo, &fix).await;
    queue(&a, &fix).await;
    let (_, goal, _) = item_until(&a, &fix, |i| i.0 == "running").await;
    let work = group_runs(&a, &goal, 1).await;
    in_state(&a, &work, "running").await;
    base_ci_at(&a, &repo, &fix, "failed", "m2").await;
    base_ci_at(&a, &repo, &fix, "passed", "m3").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(told_of_main(&a, &goal).await, [] as [bool; 0]);
}

/// Main's CI for `dir`, recorded with no pass of the runner.
async fn main_ci(a: &Anvil, dir: &std::path::Path, state: &str) {
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'forgejo', 'ci', 'o/r:main', 'base_ci', 'null', ?)",
    )
    .bind(json!({ "cwd": dir.to_string_lossy(), "sha": "m1", "state": state }).to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
}

#[tokio::test]
async fn named_agent_waits_for_a_pool_start_in_the_same_pass() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_PI", "m1"), ("AGENT_KIND_PI", "m2")]).await;
    // Two repositories, `a` before `b` in the runner's order; main's CI holds both until one pass releases them.
    let parent = tempfile::tempdir().unwrap();
    let (da, db) = (parent.path().join("a"), parent.path().join("b"));
    std::fs::create_dir_all(&da).unwrap();
    std::fs::create_dir_all(&db).unwrap();
    let (first, picked) = (issue_in(&a, &da).await, issue_in(&a, &db).await);
    main_ci(&a, &da, "failed").await;
    main_ci(&a, &db, "failed").await;
    add(&a, &first).await;
    add_named(&a, &picked, ("AGENT_KIND_PI", "m1")).await;
    control(&a, &first, "WORK_CONTROL_STARTED").await;
    control(&a, &picked, "WORK_CONTROL_STARTED").await;
    main_ci(&a, &da, "passed").await;
    main_ci(&a, &db, "passed").await;
    passes(&a, &first).await;
    // The turn's pool agent (pi, m1) takes the first; the pick on the same CLI and model waits.
    assert_eq!(
        item_until(&a, &first, |i| i.0 == "running").await.2,
        Some(0)
    );
    passes(&a, &picked).await;
    assert_eq!(item(&a, &picked).await.0, "queued");
}

/// The `work_queue` tool's answer to `session`, once `ok` holds (the list is republished after each pass).
async fn tool_until(a: &Anvil, session: &str, ok: impl Fn(&str) -> bool) -> String {
    let mut last = String::new();
    for _ in 0..100 {
        last = mcp(&a.socket(), &a.token(), session, "work_queue", json!({})).await;
        if ok(&last) {
            return last;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the work_queue tool never got there: {last}");
}

#[tokio::test]
async fn work_queue_tool_shows_states_agents_and_the_control() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let [one, two, three] = [
        issue_of(&a, "bug").await,
        issue_of(&a, "bug").await,
        issue_of(&a, "bug").await,
    ];
    add(&a, &one).await;
    add_named(&a, &two, ("AGENT_KIND_PI", "qwen")).await;
    add(&a, &three).await;
    let session = start(&a, a.work.path(), "").await;
    let line = |text: &str, id: &str| {
        text.lines()
            .find(|l| l.contains(id))
            .unwrap_or_default()
            .to_owned()
    };

    let text = tool_until(&a, &session, |t| t.contains(&three)).await;
    assert!(text.contains(": stopped\n"), "{text}");
    assert!(
        text.contains("status: Queue stopped: 3 waiting. Start to run them\n"),
        "{text}"
    );
    for id in [&one, &two, &three] {
        assert!(
            line(&text, id).starts_with("- queued · one-shot · "),
            "{text}"
        );
    }
    assert!(
        line(&text, &two).ends_with("agent: pi qwen (named)"),
        "{text}"
    );
    assert!(
        line(&text, &one).ends_with("agent: the pool's turn"),
        "{text}"
    );
    assert!(
        line(&text, &three).ends_with("agent: the pool's turn"),
        "{text}"
    );

    control(&a, &one, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &one, |i| i.0 == "running").await;
    let text = tool_until(&a, &session, |t| t.contains("- running")).await;
    assert!(text.contains(": started\n"), "{text}");
    assert!(line(&text, &one).starts_with("- running"), "{text}");
    assert!(
        line(&text, &one).contains(&format!("goal {goal}")),
        "{text}"
    );
    let at = |id: &str| text.find(id).unwrap();
    assert!(at(&one) < at(&two) && at(&one) < at(&three), "{text}");

    control(&a, &one, "WORK_CONTROL_STOPPING").await;
    tool_until(&a, &session, |t| {
        t.contains(": stopping after the current goal\n")
    })
    .await;
}

// Open PRs cap the queue (goal "The orchestrator is capped by open PRs…"): 3 open PRs from queued work hold the next
// item until one merges or closes; a red main's fix runs past them.

/// A done queued item in `dir` whose goal's PR is open: its goal's id.
async fn open_pr(a: &Anvil, dir: &std::path::Path) -> String {
    let issue = issue_in(a, dir).await;
    let goal = format!("g-{issue}");
    let cwd = dir.to_string_lossy().into_owned();
    let pool = a.pool().await;
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES (?, ?, ?, 'Open', ?, 'claude', 'ready', 0, 0)",
    )
    .bind(&goal)
    .bind(&issue)
    .bind(&goal)
    .bind(&cwd)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state, pr_url, pr_number) \
         VALUES (?, 1, 'One', 'closed', ?, 1)",
    )
    .bind(&goal)
    .bind(format!("http://forge/o/r/pulls/{goal}"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms) VALUES (?, ?, -1, 'done', ?, 0)",
    )
    .bind(&issue)
    .bind(&cwd)
    .bind(&goal)
    .execute(&pool)
    .await
    .unwrap();
    goal
}

async fn pr_number(a: &Anvil, goal: &str) -> i64 {
    sqlx::query_scalar("SELECT pr_number FROM goal_groups WHERE goal_id = ? AND n = 1")
        .bind(goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// The watcher's record that `goal`'s PR merged or closed, then a comment on `issue`, which runs the queue.
async fn pr_ended(a: &Anvil, goal: &str, kind: &str, issue: &str) {
    let pr = pr_number(a, goal).await;
    event(
        a,
        0,
        ("system", "forgejo"),
        ("goal", goal),
        "pr_event",
        serde_json::Value::Null,
        json!({ "kind": kind, "group": 1, "pr": pr }),
    )
    .await;
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": issue, "body": kind }),
    )
    .await;
}

/// Three open PRs in a fresh repository and a fourth issue queued there, its queue started: the goals and the issue.
async fn held_by_three(a: &Anvil, repo: &std::path::Path) -> (Vec<String>, String) {
    agents(a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let mut goals = vec![];
    for _ in 0..3 {
        goals.push(open_pr(a, repo).await);
    }
    let next = issue_in(a, repo).await;
    queue(a, &next).await;
    // As long as a start takes (the runner starts a free head at once), then look.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(item(a, &next).await.0, "queued", "3 open PRs hold it");
    (goals, next)
}

#[tokio::test]
async fn open_prs_hold_the_next_item_at_three() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let repo = tempfile::tempdir().unwrap();
    held_by_three(&a, repo.path()).await;
    let cwd = repo.path().to_string_lossy().into_owned();
    let mut last = json!(null);
    let wait = async {
        while let Some(v) = rx.recv().await {
            if let Some(r) = v["repositories"]
                .as_array()
                .and_then(|rs| rs.iter().find(|r| r["cwd"] == cwd.as_str()))
            {
                last = r.clone();
                if r["openPrs"] == 3 && r["prLimit"] == 3 {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("the list never showed 3 of 3 PRs open; last {last}");
    }
}

#[tokio::test]
async fn open_prs_a_merge_starts_the_next_item() {
    let a = setup().await;
    let repo = tempfile::tempdir().unwrap();
    let (goals, next) = held_by_three(&a, repo.path()).await;
    pr_ended(&a, &goals[0], "merged", &next).await;
    item_until(&a, &next, |i| i.0 == "running").await;
}

#[tokio::test]
async fn open_prs_a_closed_pr_frees_a_slot() {
    let a = setup().await;
    let repo = tempfile::tempdir().unwrap();
    let (goals, next) = held_by_three(&a, repo.path()).await;
    pr_ended(&a, &goals[1], "closed", &next).await;
    item_until(&a, &next, |i| i.0 == "running").await;
}

#[tokio::test]
async fn open_prs_a_red_mains_fix_runs_past_the_limit() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    for _ in 0..3 {
        open_pr(&a, repo.path()).await;
    }
    let fix = issue_in(&a, repo.path()).await;
    base_ci(&a, repo.path(), &fix, "failed").await;
    ready(&a, &fix).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": fix, "oneShot": true }),
    )
    .await;
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'anvil', 'ci', 'o/r:main', 'base_fix', 'null', ?)",
    )
    .bind(json!({ "cwd": repo.path().to_string_lossy(), "sha": "m1", "issue": fix }).to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
    control(&a, &fix, "WORK_CONTROL_STARTED").await;
    item_until(&a, &fix, |i| i.0 == "running").await;
}

#[tokio::test]
async fn open_prs_a_stale_fix_waits_once_main_is_green() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    for _ in 0..3 {
        open_pr(&a, repo.path()).await;
    }
    let fix = issue_in(&a, repo.path()).await;
    base_ci(&a, repo.path(), &fix, "failed").await;
    ready(&a, &fix).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": fix, "oneShot": true }),
    )
    .await;
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'anvil', 'ci', 'o/r:main', 'base_fix', 'null', ?)",
    )
    .bind(json!({ "cwd": repo.path().to_string_lossy(), "sha": "m1", "issue": fix }).to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
    // Main turns green before the fix runs: it is an ordinary item now, held by the 3 open PRs.
    base_ci(&a, repo.path(), &fix, "passed").await;
    control(&a, &fix, "WORK_CONTROL_STARTED").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        item(&a, &fix).await.0,
        "queued",
        "main is green: the limit holds"
    );
}

/// The orchestrations on WatchWork's list, once its control for `cwd` is `want`.
async fn orchestrations_when(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    cwd: &str,
    want: &str,
) -> usize {
    let wait = async {
        while let Some(v) = rx.recv().await {
            let got = v["repositories"].as_array().and_then(|rs| {
                rs.iter()
                    .find(|r| r["cwd"] == cwd)
                    .map(|r| r["control"].as_str().unwrap_or_default().to_owned())
            });
            if got.as_deref() == Some(want) {
                return v["orchestrations"].as_array().map_or(0, Vec::len);
            }
        }
        unreachable!("the stream ended")
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .unwrap_or_else(|_| panic!("{cwd}'s control never became {want}"))
}

/// Pool agents and a point of contact that answers everything, in one save.
async fn contact_with(a: &Anvil, pool: &[(&str, &str)]) {
    let agents: Vec<serde_json::Value> = pool
        .iter()
        .map(|(kind, model)| json!({ "kind": kind, "model": model }))
        .collect();
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": {
            "agents": agents, "contact": "AGENT_KIND_CLAUDE", "contactDecides": true
        } } }),
    )
    .await;
}

/// Issue 2759b5fe: Orchestrate on starts the queue; off leaves it "Stop after the current goal", never clearing it.
#[tokio::test]
async fn orchestrate_on_starts_the_queue_and_off_stops_it_after_the_running_item() {
    let a = setup().await;
    crate::goals::repository(&a);
    contact_with(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let [first, second] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    add(&a, &first).await;
    add(&a, &second).await;
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;

    let switch = |on: bool| json!({ "cwd": here, "on": on });
    a.ok("WorkService/SetOrchestration", switch(true)).await;
    control_until(&mut rx, &here, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &first, |i| i.0 == "running").await;

    a.ok("WorkService/SetOrchestration", switch(false)).await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STOPPING").await,
        0
    );
    assert_eq!(item(&a, &first).await.0, "running");
    assert_eq!(item(&a, &second).await.0, "queued");

    let (session, _) = setup_argv(&a, &goal).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert_eq!(item_until(&a, &first, |i| i.0 == "done").await.0, "done");
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &second).await.0, "queued");

    control(&a, &second, "WORK_CONTROL_STARTED").await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STARTED").await,
        0,
        "Start alone leaves it off"
    );
}

/// ANVIL-481: the reader's Stop or "Stop after the current goal" keeps Orchestrate's switch for the next Start, with the
/// same session, which has no queue tool until then. A switch that was off stays off.
#[tokio::test]
async fn stopping_the_queue_keeps_orchestrate_for_its_next_start() {
    let a = setup().await;
    crate::goals::repository(&a);
    contact_with(&a, &[]).await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let one = issue_of(&a, "bug").await;
    add(&a, &one).await;

    for to in [
        "WORK_CONTROL_STARTED",
        "WORK_CONTROL_STOPPED",
        "WORK_CONTROL_STARTED",
    ] {
        control(&a, &one, to).await;
        assert_eq!(orchestrations_when(&mut rx, &here, to).await, 0, "{to}");
    }

    let on = json!({ "cwd": here, "on": true });
    let r = a.ok("WorkService/SetOrchestration", on).await;
    let session = r["sessionId"].as_str().unwrap().to_owned();
    let tool = async |name: &str, args| a.tool(&session, name, args).await.unwrap();
    let got = tool("queue_list", json!({})).await;
    assert!(got.starts_with("Work queue of"), "{got}");
    for stop in ["WORK_CONTROL_STOPPED", "WORK_CONTROL_STOPPING"] {
        control(&a, &one, stop).await;
        for (name, args) in [
            ("queue_list", json!({})),
            ("queue_add", json!({ "issue": one })),
        ] {
            let refused = tool(name, args).await;
            assert!(
                refused.contains("Only the orchestrating session"),
                "{stop}, {name}: {refused}"
            );
        }
        control(&a, &one, "WORK_CONTROL_STARTED").await;
        let got = tool("queue_list", json!({})).await;
        assert!(got.starts_with("Work queue of"), "{stop}: {got}");
    }
    assert_eq!(item(&a, &one).await.0, "queued");
}

/// A queue item belongs to exactly one of an issue and a lane; an issue's row and a lane's live side by side, each
/// queued once.
#[tokio::test]
async fn table_keeps_exactly_one_owner_per_item() {
    let a = setup().await;
    let issue = issue(&a, true).await;
    let pool = a.pool().await;
    let insert = |issue: Option<String>, lane: Option<i64>| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO work_queue (issue_id, lane_id, cwd, position, state, added_ms) \
                 VALUES (?, ?, '/w', 0, 'queued', 0)",
            )
            .bind(issue)
            .bind(lane)
            .execute(&pool)
            .await
        }
    };
    let neither = insert(None, None).await.unwrap_err();
    assert!(neither.to_string().contains("CHECK"), "{neither}");
    let both = insert(Some(issue.clone()), Some(1)).await.unwrap_err();
    assert!(both.to_string().contains("CHECK"), "{both}");
    insert(Some(issue.clone()), None).await.unwrap();
    insert(None, Some(1)).await.unwrap();
    assert!(insert(None, Some(1)).await.is_err(), "a lane queued twice");
}

/// A lane queues as its goal, set up on its page, and only once that goal's plan is approved; it is listed by the
/// lane's name, and queued once.
#[tokio::test]
async fn a_lane_goal_is_queued_only_once_its_plan_is_approved() {
    let a = setup().await;
    let ids = crate::goals::three_issues(&a).await;
    let lane = crate::goals::lane_with(&a, "Faster reviews", &[&ids[0], &ids[1], &ids[2]]).await;
    let add = json!({ "laneId": lane });
    let r = a.refused("WorkService/AddWork", add.clone()).await;
    assert!(
        r.contains("has no goal: set one up on its page first"),
        "{r}"
    );
    let (goal, session) = crate::goals::lane_setup(&a, &lane).await;
    let r = a.refused("WorkService/AddWork", add.clone()).await;
    assert!(r.contains("plan isn't approved yet (setup)"), "{r}");
    let r = a
        .refused(
            "WorkService/AddWork",
            json!({ "laneId": lane, "oneShot": true }),
        )
        .await;
    assert!(r.contains("no one-shot or named agent"), "{r}");

    crate::goals::approve_lane_plan(&a, &session, &ids).await;
    a.ok("WorkService/AddWork", add.clone()).await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let list = rx.recv().await.unwrap();
    let items = &list["repositories"][0]["items"];
    assert_eq!(items.as_array().map(Vec::len), Some(1), "{list}");
    assert_eq!(items[0]["laneId"].as_str(), Some(lane.as_str()), "{list}");
    assert_eq!(items[0]["title"], "Faster reviews", "{list}");
    assert_eq!(items[0].get("issueId"), None, "{list}");
    let r = a.refused("WorkService/AddWork", add).await;
    assert!(r.contains("This lane is in the queue already"), "{r}");
    // The queue holds the lane, not its goal: nothing started while its queue is stopped.
    assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "ready");
}

/// A queued lane item as stored: (state, goal, agent).
async fn lane_item(a: &Anvil, lane: &str) -> Item {
    sqlx::query_as("SELECT state, goal_id, agent FROM work_queue WHERE lane_id = ?")
        .bind(lane.parse::<i64>().unwrap())
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// A lane over three fresh issues with its goal's plan approved: (lane, goal).
async fn lane_ready(a: &Anvil) -> (String, String) {
    let ids = crate::goals::three_issues(a).await;
    let lane = crate::goals::lane_with(a, "Faster reviews", &[&ids[0], &ids[1], &ids[2]]).await;
    let (goal, session) = crate::goals::lane_setup(a, &lane).await;
    crate::goals::approve_lane_plan(a, &session, &ids).await;
    (lane, goal)
}

async fn start_queue(a: &Anvil) {
    a.ok(
        "WorkService/SetWorkControl",
        json!({ "cwd": a.work.path(), "control": "WORK_CONTROL_STARTED" }),
    )
    .await;
}

/// At its turn a queued lane runs the goal set up on its page: no second goal, no setup session, and group 1 starts.
#[tokio::test]
async fn a_queued_lane_goal_starts_group_one_with_no_setup_session() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let (lane, goal) = lane_ready(&a).await;
    let pool = a.pool().await;
    let count = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let goals = count("SELECT COUNT(*) FROM goals").await;
    let setups = count("SELECT COUNT(*) FROM terminals WHERE purpose = 'setup'").await;
    a.ok("WorkService/AddWork", json!({ "laneId": lane })).await;
    start_queue(&a).await;
    let mut got = lane_item(&a, &lane).await;
    for _ in 0..300 {
        if got.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        got = lane_item(&a, &lane).await;
    }
    assert_eq!(
        (got.0.as_str(), got.1.as_str(), got.2),
        ("running", goal.as_str(), None)
    );
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    assert_eq!(
        count("SELECT COUNT(*) FROM goals").await,
        goals,
        "no second goal"
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM terminals WHERE purpose = 'setup'").await,
        setups,
        "no setup session"
    );
}

/// A lane queued behind an issue waits while that issue runs.
#[tokio::test]
async fn a_lane_item_behind_an_issue_waits_its_turn() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let (lane, _) = lane_ready(&a).await;
    let first = issue_of(&a, "bug").await;
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    a.ok("WorkService/AddWork", json!({ "laneId": lane })).await;
    start_queue(&a).await;
    item_until(&a, &first, |i| i.0 == "running").await;
    // As long as an adoption takes (at once, on the runner's pass), then look.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(lane_item(&a, &lane).await.0, "queued");
}

/// With 2 items' PRs open, a running lane goal is the third slot (one item, not one per issue), and the next issue
/// waits.
#[tokio::test]
async fn a_lane_item_counts_once_against_the_open_pr_limit() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    for _ in 0..2 {
        open_pr(&a, a.work.path()).await;
    }
    let (lane, _) = lane_ready(&a).await;
    a.ok("WorkService/AddWork", json!({ "laneId": lane })).await;
    let next = issue_of(&a, "bug").await;
    ready(&a, &next).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": next, "oneShot": true }),
    )
    .await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    start_queue(&a).await;
    let cwd = a.work.path().to_string_lossy().into_owned();
    let mut last = json!(null);
    let wait = async {
        while let Some(v) = rx.recv().await {
            if let Some(r) = v["repositories"]
                .as_array()
                .and_then(|rs| rs.iter().find(|r| r["cwd"] == cwd.as_str()))
            {
                last = r.clone();
                if r["openPrs"] == 3 {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("the list never showed 3 PRs open; last {last}");
    }
    assert_eq!(lane_item(&a, &lane).await.0, "running");
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(item(&a, &next).await.0, "queued");
}

/// An archived lane starts no new work: its ready goal isn't queued.
#[tokio::test]
async fn an_archived_lanes_ready_goal_is_not_queued() {
    let a = setup().await;
    let (lane, _) = lane_ready(&a).await;
    sqlx::query("UPDATE lanes SET archived_ms = 1 WHERE id = ?")
        .bind(lane.parse::<i64>().unwrap())
        .execute(&a.pool().await)
        .await
        .unwrap();
    let r = a
        .refused("WorkService/AddWork", json!({ "laneId": lane }))
        .await;
    assert!(
        r.contains("is archived: unarchive it to queue its goal"),
        "{r}"
    );
}

// The status (goal "The Work queue page says why its head isn't starting"): each repository's line on the Work queue
// page, decided by the runner and pushed through WatchWork.

/// The status of the repository at `dir` once the live list shows one `ok` accepts.
pub(crate) async fn status_until(
    a: &Anvil,
    dir: &std::path::Path,
    ok: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let cwd = dir.to_string_lossy().into_owned();
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let mut last = json!(null);
    let wait = async {
        while let Some(v) = rx.recv().await {
            if let Some(r) = v["repositories"]
                .as_array()
                .and_then(|rs| rs.iter().find(|r| r["cwd"] == cwd.as_str()))
            {
                last = r["status"].clone();
                if ok(&last) {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(10), wait)
        .await
        .is_err()
    {
        panic!("{cwd}'s status never got there; last {last}");
    }
    last
}

/// The status once it is of `kind`.
pub(crate) async fn status_of(a: &Anvil, dir: &std::path::Path, kind: &str) -> serde_json::Value {
    let kind = format!("WORK_STATUS_KIND_{kind}");
    status_until(a, dir, |s| s["kind"] == kind.as_str()).await
}

/// An issue's repository folder.
async fn cwd_of(a: &Anvil, issue: &str) -> std::path::PathBuf {
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM issues WHERE id = ?")
        .bind(issue)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    cwd.into()
}

#[tokio::test]
async fn status_main_ci_failed_then_pending_then_green() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let next = issue_in(&a, repo.path()).await;
    base_ci(&a, repo.path(), &next, "failed").await;
    queue(&a, &next).await;
    let st = status_of(&a, repo.path(), "MAIN_CI_FAILED").await;
    assert_eq!(st["text"], "Waiting for main's CI (failed)", "{st}");
    assert_eq!(st["url"], "http://forge/o/r/commit/m1", "{st}");
    base_ci_at(&a, repo.path(), &next, "pending", "m2").await;
    let st = status_of(&a, repo.path(), "MAIN_CI_PENDING").await;
    assert_eq!(st["text"], "Waiting for main's CI (pending)", "{st}");
    assert_eq!(st["url"], "http://forge/o/r/commit/m2", "{st}");
    assert!(st.get("urlIsRun").is_none(), "no run yet: {st}");
    // Its run starts: the state is the same, the link is the run's.
    let run = "http://forge/o/r/actions/runs/2";
    base_ci_link(&a, repo.path(), &next, "pending", "m2", run, true).await;
    let st = status_until(&a, repo.path(), |s| s["urlIsRun"] == true).await;
    assert_eq!(st["url"], run, "{st}");
    assert_eq!(st["kind"], "WORK_STATUS_KIND_MAIN_CI_PENDING", "{st}");
    // No run is coming at this commit: nothing is pending, and main is still red.
    base_ci_at(&a, repo.path(), &next, "none", "m2").await;
    status_of(&a, repo.path(), "MAIN_CI_FAILED").await;
    base_ci_at(&a, repo.path(), &next, "passed", "m3").await;
    item_until(&a, &next, |i| i.0 == "running").await;
    status_of(&a, repo.path(), "RUNNING").await;
}

/// Main moved to a commit no workflow runs on: the red run before it still holds the queue, so the link stays on it.
#[tokio::test]
async fn status_main_ci_links_the_red_run_past_a_commit_with_none() {
    let a = setup().await;
    let repo = tempfile::tempdir().unwrap();
    let next = issue_in(&a, repo.path()).await;
    let run = "http://forge/o/r/actions/runs/1";
    base_ci_link(&a, repo.path(), &next, "failed", "m1", run, true).await;
    queue(&a, &next).await;
    status_of(&a, repo.path(), "MAIN_CI_FAILED").await;
    base_ci_at(&a, repo.path(), &next, "pending", "m2").await;
    status_of(&a, repo.path(), "MAIN_CI_PENDING").await;
    base_ci_at(&a, repo.path(), &next, "none", "m2").await;
    let st = status_of(&a, repo.path(), "MAIN_CI_FAILED").await;
    assert_eq!(st["url"], run, "{st}");
    assert_eq!(st["urlIsRun"], true, "{st}");
}

#[tokio::test]
async fn status_main_ci_names_its_queued_fix() {
    let a = setup().await;
    let repo = tempfile::tempdir().unwrap();
    let (other, fix) = (
        issue_in(&a, repo.path()).await,
        issue_in(&a, repo.path()).await,
    );
    base_ci(&a, repo.path(), &fix, "failed").await;
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'anvil', 'ci', 'o/r:main', 'base_fix', 'null', ?)",
    )
    .bind(json!({ "cwd": repo.path().to_string_lossy(), "sha": "m1", "issue": fix }).to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
    // Another item at the head, no agent in the pool: the fix waits, and main's CI is the reason named, with the fix.
    add(&a, &other).await;
    queue(&a, &fix).await;
    let st = status_of(&a, repo.path(), "MAIN_CI_FAILED").await;
    assert_eq!(
        st["text"], "Waiting for main's CI (failed): its fix is queued",
        "{st}"
    );
    assert_eq!(st["issueId"], fix.as_str(), "{st}");
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    item_until(&a, &fix, |i| i.0 == "running").await;
    status_of(&a, repo.path(), "RUNNING").await;
}

#[tokio::test]
async fn status_pr_limit() {
    let a = setup().await;
    let repo = tempfile::tempdir().unwrap();
    let (goals, next) = held_by_three(&a, repo.path()).await;
    let st = status_of(&a, repo.path(), "PR_LIMIT").await;
    assert_eq!(
        st["text"], "3 of 3 PRs open: waiting for one to merge or close",
        "{st}"
    );
    // Done items all at position -1: the url breaks the tie.
    let mut urls: Vec<String> = goals
        .iter()
        .map(|g| format!("http://forge/o/r/pulls/{g}"))
        .collect();
    urls.sort();
    assert_eq!(st["prUrls"], json!(urls), "{st}");
    pr_ended(&a, &goals[0], "merged", &next).await;
    item_until(&a, &next, |i| i.0 == "running").await;
    status_of(&a, repo.path(), "RUNNING").await;
}

#[tokio::test]
async fn status_another_goal() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let (head, other) = (issue_of(&a, "bug").await, issue(&a, true).await);
    // The reader set up a goal for an issue not in the queue: it runs in the repository.
    let (goal, session) = start_setup(&a, &other).await;
    queue(&a, &head).await;
    let dir = cwd_of(&a, &head).await;
    let st = status_of(&a, &dir, "ANOTHER_GOAL").await;
    assert_eq!(
        st["text"], "Another goal runs in this repository: Speed up reviews",
        "{st}"
    );
    assert_eq!(st["goalId"], goal.as_str(), "{st}");
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    item_until(&a, &head, |i| i.0 == "running").await;
    status_of(&a, &dir, "RUNNING").await;
}

#[tokio::test]
async fn status_no_free_agent() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let first = issue_in(&a, dirs[0].path()).await;
    queue(&a, &first).await;
    item_until(&a, &first, |i| i.0 == "running").await;
    let mut waiting = vec![];
    for d in &dirs[1..] {
        let id = issue_in(&a, d.path()).await;
        queue(&a, &id).await;
        waiting.push(id);
    }
    // Both heads say why, though the first one found the pool full.
    let want = format!("No free agent: agent 1 (claude, opus) runs Issue {first}");
    for d in &dirs[1..] {
        let st = status_of(&a, d.path(), "NO_AGENT").await;
        assert_eq!(st["text"], want.as_str(), "{st}");
    }
    end_item(&a, &first).await;
    let mut started = false;
    for _ in 0..100 {
        for id in &waiting {
            started |= item(&a, id).await.0 == "running";
        }
        if started {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(started, "a free agent takes one of them");
}

#[tokio::test]
async fn status_picked_agent_busy() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_PI", "qwen"), ("AGENT_KIND_CLAUDE", "opus")],
    )
    .await;
    let elsewhere = tempfile::tempdir().unwrap();
    let other = issue_in(&a, elsewhere.path()).await;
    queue(&a, &other).await;
    item_until(&a, &other, |i| i.0 == "running").await;
    let named = issue_of(&a, "bug").await;
    add_named(&a, &named, ("AGENT_KIND_PI", "qwen")).await;
    control(&a, &named, "WORK_CONTROL_STARTED").await;
    let dir = cwd_of(&a, &named).await;
    let st = status_of(&a, &dir, "NO_AGENT").await;
    assert_eq!(
        st["text"], "No free agent: the picked agent (pi, qwen) is busy",
        "{st}"
    );
    end_item(&a, &other).await;
    item_until(&a, &named, |i| i.0 == "running").await;
    status_of(&a, &dir, "RUNNING").await;
}

#[tokio::test]
async fn status_running_names_its_title_and_group() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let queued = issue_of(&a, "bug").await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let dir = cwd_of(&a, &queued).await;
    let st = status_until(&a, &dir, |s| {
        s["text"] == "Running: Speed up reviews (group 1 of 1)"
    })
    .await;
    let (state, session) = group_one(&a, &goal).await;
    assert_eq!(state, "running");
    assert_eq!(st["sessionId"], session.as_str(), "{st}");
    assert_eq!(st["goalId"], goal.as_str(), "{st}");
}

#[tokio::test]
async fn status_stopped_counts_waiting() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let (one, two) = (issue_of(&a, "bug").await, issue_of(&a, "bug").await);
    add(&a, &one).await;
    add(&a, &two).await;
    let st = status_until(&a, &cwd_of(&a, &one).await, |s| {
        s["text"] == "Queue stopped: 2 waiting. Start to run them"
    })
    .await;
    assert_eq!(st["kind"], "WORK_STATUS_KIND_STOPPED", "{st}");
}

#[tokio::test]
async fn status_idle() {
    let a = setup().await;
    let repo = tempfile::tempdir().unwrap();
    // A done item whose PR is still open keeps the repository listed, with nothing queued.
    open_pr(&a, repo.path()).await;
    let one = issue_in(&a, repo.path()).await;
    add(&a, &one).await;
    status_of(&a, repo.path(), "STOPPED").await;
    a.ok("WorkService/RemoveWork", json!({ "issueId": one }))
        .await;
    let st = status_of(&a, repo.path(), "IDLE").await;
    assert_eq!(st["text"], "Nothing queued", "{st}");
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let v = rx.recv().await.unwrap();
    assert_eq!(v["idle"]["kind"], "WORK_STATUS_KIND_IDLE", "{v}");
    assert_eq!(v["idle"]["text"], "Nothing queued", "{v}");
}

#[tokio::test]
async fn status_quiet_mode() {
    let a = setup().await;
    // No agent: the head waits, then Quiet mode pauses the runner.
    let one = issue_of(&a, "bug").await;
    queue(&a, &one).await;
    let dir = cwd_of(&a, &one).await;
    status_of(&a, &dir, "NO_AGENT").await;
    a.ok("SettingsService/SetMode", json!({ "mode": "MODE_QUIET" }))
        .await;
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": one, "body": "quiet" }),
    )
    .await;
    let st = status_until(&a, &dir, |s| s["text"] == "Queue paused (Quiet mode)").await;
    assert_eq!(st["kind"], "WORK_STATUS_KIND_NO_AGENT", "{st}");
}

#[tokio::test]
async fn a_queued_issue_shows_its_key() {
    let a = setup().await;
    let id = issue_of(&a, "bug").await;
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(a.work.path())
        .status()
        .unwrap();
    assert!(init.success());
    let project = a
        .ok(
            "IssueService/CreateProject",
            json!({ "name": "Work", "prefix": "WQ" }),
        )
        .await;
    a.ok(
        "IssueService/LinkProjectRepo",
        json!({ "projectId": project["project"]["id"], "path": a.work.path() }),
    )
    .await;
    ready(&a, &id).await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": id, "oneShot": true }),
    )
    .await;
    let mut last = String::new();
    let wait = async {
        while let Some(v) = rx.recv().await {
            last = v["repositories"][0]["items"][0]["key"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if last == "WQ-1" {
                return;
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("the queued issue's key never became WQ-1; last {last:?}");
    }
}

/// ANVIL-365 fact 3: AddWork and queue_add refuse an issue with no goal and one whose goal plan waits on the reader;
/// once approved it queues. At its turn group 1's driver is the goal's work session, which builds the group once its
/// plan is approved; no other work session exists, and a second queued goal starts nothing before its turn.
#[tokio::test]
async fn the_queue_takes_only_goals_with_an_approved_plan() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let contact = a
        .ok(
            "WorkService/SetOrchestration",
            json!({ "cwd": a.work.path(), "on": true }),
        )
        .await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let queue_add = |issue: &str| {
        let (socket, token, contact) = (a.socket(), a.token(), contact.clone());
        let args = json!({ "issue": issue });
        async move { mcp(&socket, &token, &contact, "queue_add", args).await }
    };

    let bare = issue(&a, true).await;
    ready(&a, &bare).await;
    let why = a
        .refused("WorkService/AddWork", json!({ "issueId": bare }))
        .await;
    assert!(why.contains("goal"), "{why}");
    let why = queue_add(&bare).await;
    assert!(!why.starts_with("queued") && why.contains("goal"), "{why}");

    let first = issue(&a, true).await;
    ready(&a, &first).await;
    let (goal, work) = start_setup(&a, &first).await;
    let f = a.tool(&work, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &work, "facts").await;
    decide(&a, &work, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    let p = a.tool(
        &work,
        "propose_plan",
        json!({ "markdown": crate::goals::GROUPS }),
    );
    waiting(&a, &work, "plan").await;
    let why = a
        .refused("WorkService/AddWork", json!({ "issueId": first }))
        .await;
    assert!(why.contains("plan"), "{why}");
    decide(&a, &work, "DECISION_APPROVE", "", serde_json::Value::Null).await;
    p.await.unwrap();

    let second = issue(&a, true).await;
    let (other, other_work) = start_setup(&a, &second).await;
    through_plan_with(&a, &other_work, "DECISION_APPROVE", crate::goals::GROUPS).await;

    queue(&a, &first).await;
    queue(&a, &second).await;
    item_until(&a, &first, |i| i.0 == "running").await;
    let mut started = group_one(&a, &goal).await;
    for _ in 0..300 {
        if started.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(&a, &goal).await;
    }
    assert_eq!(started.0, "running", "{started:?}");
    // group 1 is planned and built by the goal's work session.
    let builder = crate::goals::approve_planned(&a, &goal, 1).await;
    assert_eq!(builder, work);

    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(item(&a, &second).await.0, "queued");
    assert_eq!(group_one(&a, &other).await.0, "not_started");
    let works: Vec<String> =
        sqlx::query_scalar("SELECT id FROM terminals WHERE purpose = 'work' ORDER BY id")
            .fetch_all(&a.pool().await)
            .await
            .unwrap();
    let mut want = vec![work, other_work];
    want.sort();
    assert_eq!(works, want, "one work session per goal, none started ahead");
}

/// A one-shot's group plan, as its work session writes it: one step, no accepted fact.
const ONE_SHOT_PLAN: &str = "## Context\n\nThe issue as saved.\n\n## Facts\n\n\
    - The issue says what to change — source: README:1\n\n## Steps\n\n\
    - [ ] Change it — verify: evidence\n\n## Risks\n\nNone.\n";

/// Group 1 of a queued one-shot `goal`: one work session, linked to the goal, plans it; its plan waits, no step can be
/// ticked before the decision, and the same session builds it. No other session starts.
async fn plans_and_builds_in_one_session(a: &Anvil, goal: &str) {
    let mut started = group_one(a, goal).await;
    for _ in 0..300 {
        if started.0 == "running" && !started.1.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        started = group_one(a, goal).await;
    }
    let session = started.1;
    session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    let pool = a.pool().await;
    let linked: String = sqlx::query_scalar("SELECT session_id FROM goals WHERE id = ?")
        .bind(goal)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(linked, session, "the goal's work session");
    let early = a
        .tool(
            &session,
            "complete_step",
            json!({ "id": "1.1", "evidence": "x" }),
        )
        .await
        .unwrap();
    assert!(early.contains("plan"), "refused before the plan: {early}");
    let mut call = a.tool(
        &session,
        "propose_steps",
        json!({ "markdown": ONE_SHOT_PLAN }),
    );
    tokio::select! {
        _ = waiting(a, &session, "draft") => {}
        reply = &mut call => panic!("a one-shot's plan waits: {}", reply.unwrap()),
    }
    decide(a, &session, "DECISION_APPROVE", "", serde_json::Value::Null).await;
    let reply = call.await.unwrap();
    assert!(reply.starts_with("approved"), "{reply}");
    assert_eq!(
        group_one(a, goal).await.1,
        session,
        "the same session builds"
    );
    let done = a
        .tool(
            &session,
            "complete_step",
            json!({ "id": "1.1", "evidence": "changed" }),
        )
        .await
        .unwrap();
    assert!(done.starts_with("passed"), "{done}");
    // The issue's own New issue session made it, before the queue.
    let others: Vec<(String, String)> = sqlx::query_as(
        "SELECT purpose, COALESCE(state, '') FROM terminals WHERE purpose NOT IN ('', 'issue') AND id != ?",
    )
    .bind(&session)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(others, [], "no other session");
}

/// ANVIL-365 fact 4: a queued one-shot, and a red main's fix, start a work session at the group plan; the plan waits.
#[tokio::test]
async fn a_one_shot_starts_its_work_session_at_the_group_plan() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let first = issue_of(&a, "bug").await;
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    control(&a, &first, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &first, |i| i.0 == "running").await;
    plans_and_builds_in_one_session(&a, &goal).await;

    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let repo = tempfile::tempdir().unwrap();
    let fix = issue_in(&a, repo.path()).await;
    base_ci(&a, repo.path(), &fix, "failed").await;
    ready(&a, &fix).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": fix, "oneShot": true }),
    )
    .await;
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'anvil', 'ci', 'o/r:main', 'base_fix', 'null', ?)",
    )
    .bind(json!({ "cwd": repo.path().to_string_lossy(), "sha": "m1", "issue": fix }).to_string())
    .execute(&a.pool().await)
    .await
    .unwrap();
    control(&a, &fix, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &fix, |i| i.0 == "running").await;
    plans_and_builds_in_one_session(&a, &goal).await;
}

/// A one-shot has no accepted facts, so a plan that names some of its own changes none: the point of contact decides it.
/// It was kept for the reader and the contact never told, so the queue stood still (ANVIL-313, 2026-12-22).
#[tokio::test]
async fn the_contact_decides_a_one_shots_plan_that_names_facts() {
    let a = setup().await;
    crate::goals::repository(&a);
    contact_with(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let first = issue_of(&a, "bug").await;
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    let contact = a
        .ok(
            "WorkService/SetOrchestration",
            json!({ "cwd": cwd_of(&a, &first).await, "on": true }),
        )
        .await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, goal, _) = item_until(&a, &first, |i| i.0 == "running").await;
    let mut session = String::new();
    for _ in 0..300 {
        let (state, s) = group_one(&a, &goal).await;
        if state == "running" && !s.is_empty() {
            session = s;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!session.is_empty(), "group 1 never started");
    let named = ONE_SHOT_PLAN.replace(
        "- The issue says",
        "- Fact fix: the buttons stay in the pane — proved by: 1.1\n- The issue says",
    );
    let call = a.tool(&session, "propose_steps", json!({ "markdown": named }));
    waiting(&a, &session, "draft").await;
    let said = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "decide",
        json!({ "session": session, "card": card_of(&a, &session).await, "decision": "approve", "feedback": "Fixes the cause." }),
    )
    .await;
    assert!(said.starts_with("decided"), "{said}");
    let reply = call.await.unwrap();
    assert!(reply.starts_with("approved"), "{reply}");
}

/// Who drives a session, as its row says.
async fn driver(a: &Anvil, session: &str) -> String {
    sqlx::query_scalar("SELECT driver FROM terminals WHERE id = ?")
        .bind(session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// Who drives `session` once it reads `want`, waited for.
async fn driver_until(a: &Anvil, session: &str, want: &str) {
    for _ in 0..300 {
        if driver(a, session).await == want {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(driver(a, session).await, want);
}

/// ANVIL-365 group 4: the reader's work session is steered (it may read the web). Queued, its goal runs unattended:
/// the queue relaunches the session so before group 1 starts in it; a group already under way is relaunched so too,
/// and told to go on. The conversation stays the same, and the reader's Resume steers it again once the queue is done.
#[tokio::test]
async fn the_queue_takes_a_steered_session_over_as_unattended() {
    for under_way in [false, true] {
        let a = setup().await;
        crate::goals::repository(&a);
        agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
        printing_cli(&a).await;
        let first = issue(&a, true).await;
        let (goal, work) = start_setup(&a, &first).await;
        through_plan_with(&a, &work, "DECISION_APPROVE", crate::goals::GROUPS).await;
        assert_eq!(driver(&a, &work).await, "steered", "the reader's setup");
        let conversation = conversation(&a, &work).await;
        if under_way {
            assert_eq!(crate::goals::start_group(&a, &goal, 1).await, work);
            assert_eq!(driver(&a, &work).await, "steered", "the reader's start");
        }

        queue(&a, &first).await;
        item_until(&a, &first, |i| i.0 == "running").await;
        driver_until(&a, &work, "unattended").await;
        let s = session_until(&a.base, &work, |s| s["state"] == "running").await;
        assert_eq!(s["state"], "running", "{s}");
        let mut started = group_one(&a, &goal).await;
        for _ in 0..300 {
            if started.0 == "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            started = group_one(&a, &goal).await;
        }
        assert_eq!(
            started,
            ("running".to_owned(), work.clone()),
            "in the same session"
        );
        // Relaunched in the same conversation, and told what to do there.
        assert_eq!(self::conversation(&a, &work).await, conversation);
        shows(&a, &work, &format!("--resume|{conversation}|")).await;
        let told = if under_way {
            "go on with group 1"
        } else {
            "[Anvil] Group 1 of"
        };
        shows(&a, &work, told).await;

        // The queue done with the goal: the reader's Resume steers the session again.
        sqlx::query("UPDATE work_queue SET state = 'done' WHERE issue_id = ?")
            .bind(&first)
            .execute(&a.pool().await)
            .await
            .unwrap();
        control(&a, &first, "WORK_CONTROL_STOPPED").await;
        a.ok("TerminalService/PauseSession", json!({ "id": work }))
            .await;
        a.ok("TerminalService/ResumeSession", json!({ "id": work }))
            .await;
        assert_eq!(driver(&a, &work).await, "steered", "the reader's Resume");
    }
}

/// The CLI's own conversation id for a session.
async fn conversation(a: &Anvil, session: &str) -> String {
    sqlx::query_scalar("SELECT agent_session_id FROM terminals WHERE id = ?")
        .bind(session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// ANVIL-365 fact 17: a session at rest counts for nothing, and one woken while two of its CLI work waits for a slot,
/// shown as waiting to wake. Another CLI's sessions have their own two.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_over_the_limit_waits_for_a_slot() {
    use crate::terminals::{start_work, start_work_on};
    let a = setup().await;
    printing_cli(&a).await;
    let (t, cwd) = (&a.terminals, a.work.path());
    let third = start_work(t, cwd).await;
    assert!(t.rest(&third).await.unwrap());
    let pi = start_work_on(t, cwd, "pi").await;
    assert!(t.rest(&pi).await.unwrap());
    let (one, _two) = (start_work(t, cwd).await, start_work(t, cwd).await);
    let at_rest = |s: &serde_json::Value| s["state"] == "awaiting" && s["running"] != true;
    let s = session_until(&a.base, &third, at_rest).await;
    assert!(s.get("waking").is_none(), "{s}");
    session_until(&a.base, &pi, at_rest).await;

    t.wake(&third, "[Anvil] look at it.").await.unwrap();
    t.wake(&pi, "[Anvil] look at it.").await.unwrap();
    session_until(&a.base, &pi, |s| s["state"] == "running").await;
    tokio::time::sleep(std::time::Duration::from_millis(4500)).await;
    let s = session_until(&a.base, &third, |_| true).await;
    assert!(at_rest(&s) && s["waking"] == true, "{s}");

    assert!(t.rest(&one).await.unwrap());
    shows(&a, &third, "[Anvil] look at it.").await;
    let s = session_until(&a.base, &third, |s| s["state"] == "running").await;
    assert!(s.get("waking").is_none(), "{s}");
}

/// ANVIL-353: a Work or Idea issue queues only as the goal the reader set up; a bug or a correction queues as a
/// one-shot. The type is read again at the item's turn.
#[tokio::test]
async fn a_work_or_idea_issue_queues_only_with_its_goal_set_up() {
    let a = setup().await;
    crate::goals::repository(&a);
    // No agent yet: Orchestrate starts the queue, and its head waits for one.
    agents(&a, &[]).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let planned = issue(&a, true).await;
    let (goal, work) = start_setup(&a, &planned).await;
    through_plan_with(&a, &work, "DECISION_APPROVE", crate::goals::GROUPS).await;
    let contact = a
        .ok(
            "WorkService/SetOrchestration",
            json!({ "cwd": a.work.path(), "on": true }),
        )
        .await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let queue_add = |issue: &str| {
        let (socket, token, contact) = (a.socket(), a.token(), contact.clone());
        let args = json!({ "issue": issue, "one_shot": true });
        async move { mcp(&socket, &token, &contact, "queue_add", args).await }
    };
    let pool = a.pool().await;
    let queued = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT issue_id FROM work_queue WHERE state = 'queued' ORDER BY position",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    for kind in ["work", "idea"] {
        let id = issue_of(&a, kind).await;
        ready(&a, &id).await;
        let page = a
            .refused(
                "WorkService/AddWork",
                json!({ "issueId": id, "oneShot": true }),
            )
            .await;
        for why in [page, queue_add(&id).await] {
            assert!(
                why.contains("Work or Idea") && why.contains("sets the goal up"),
                "{kind}: {why}"
            );
        }
    }
    assert!(queued().await.is_empty());

    let bug = issue_of(&a, "bug").await;
    let correction = issue_of(&a, "correction").await;
    for id in [&bug, &correction] {
        ready(&a, id).await;
        let got = queue_add(id).await;
        assert!(got.starts_with("queued"), "{got}");
    }
    ready(&a, &planned).await;
    a.ok("WorkService/AddWork", json!({ "issueId": planned }))
        .await;
    assert_eq!(
        queued().await,
        [bug.clone(), correction.clone(), planned.clone()]
    );

    // Work by its turn: it leaves with the reason, and starts no goal.
    a.ok("WorkService/RemoveWork", json!({ "issueId": planned }))
        .await;
    a.ok("WorkService/RemoveWork", json!({ "issueId": correction }))
        .await;
    a.ok("GoalService/EndGoal", json!({ "id": goal, "reason": "x" }))
        .await;
    a.ok(
        "IssueService/SetIssueType",
        json!({ "id": bug, "type": "work" }),
    )
    .await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    passes(&a, &bug).await;
    item_until(&a, &bug, |i| i.0 == "done").await;
    let goals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE issue_id = ?")
        .bind(&bug)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(goals, 0);
    let told = threads(&a, "A queued issue couldn't start").await;
    assert!(
        told.iter()
            .any(|t| t.to_string().contains("Work or Idea") && t.to_string().contains(&bug)),
        "{told:?}"
    );
}

/// ANVIL-353: a bug never gets a goal of its own. Start goal, goal_create and queueing it as a goal all refuse it and
/// name the one-shot; a Work issue is still set up.
#[tokio::test]
async fn a_bug_is_never_set_up_or_queued_as_a_goal() {
    let a = setup().await;
    crate::goals::repository(&a);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    // The point of contact is the repository's session, so it has goal_create and queue_add.
    let contact = a
        .ok(
            "WorkService/SetOrchestration",
            json!({ "cwd": a.work.path(), "on": true }),
        )
        .await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let call = |name: &'static str, args: serde_json::Value| {
        let (socket, token, contact) = (a.socket(), a.token(), contact.clone());
        async move { mcp(&socket, &token, &contact, name, args).await }
    };
    let bug = issue_of(&a, "bug").await;
    ready(&a, &bug).await;
    let refusals = [
        a.refused(
            "GoalService/StartSetup",
            json!({ "issueId": bug, "kind": "claude" }),
        )
        .await,
        call("goal_create", json!({ "issue": bug })).await,
        a.refused("WorkService/AddWork", json!({ "issueId": bug }))
            .await,
        call("queue_add", json!({ "issue": bug, "one_shot": false })).await,
    ];
    for why in refusals {
        assert!(
            why.contains("A bug never gets a goal") && why.contains("one-shot"),
            "{why}"
        );
    }
    let goals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(goals, 0);

    // Its one-shot is a goal's row too: ended, it isn't continued as a goal either.
    let shot = a
        .ok(
            "GoalService/OneShot",
            json!({ "issueId": bug, "kind": "claude" }),
        )
        .await["goal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.ok("GoalService/EndGoal", json!({ "id": shot, "reason": "x" }))
        .await;
    for why in [
        a.refused(
            "GoalService/ContinueGoal",
            json!({ "id": shot, "kind": "claude" }),
        )
        .await,
        call("goal_continue", json!({ "goal": shot })).await,
    ] {
        assert!(why.contains("A bug never gets a goal"), "{why}");
    }

    // A goal set up while the issue was Work goes on once it is a bug.
    let work = issue(&a, true).await;
    let made = call("goal_create", json!({ "issue": work })).await;
    assert!(made.starts_with("created goal"), "{made}");
    let goal: String = sqlx::query_scalar("SELECT id FROM goals WHERE issue_id = ?")
        .bind(&work)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    a.ok("GoalService/EndGoal", json!({ "id": goal, "reason": "x" }))
        .await;
    a.ok(
        "IssueService/SetIssueType",
        json!({ "id": work, "type": "bug" }),
    )
    .await;
    a.ok(
        "GoalService/ContinueGoal",
        json!({ "id": goal, "kind": "claude" }),
    )
    .await;
}

/// The one notice with this subject, and whether it is closed.
async fn notice_closed(a: &Anvil, subject: &str) -> bool {
    let told = threads(a, subject).await;
    assert_eq!(told.len(), 1, "{told:?}");
    told[0]["closed"] == true
}

/// "Group 1 didn't start" closes once the reader starts it from the goal page.
#[tokio::test]
async fn settled_when_group_one_starts() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &queued).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    // The setup's worktree is gone and its branch stays: group 1's worktree can't be made.
    let wt = crate::goals::worktree(&a, &goal, 1);
    let branch = crate::goals::git(&wt, &["branch", "--show-current"]);
    crate::goals::git(
        a.work.path(),
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    queue(&a, &queued).await;
    item_until(&a, &queued, |i| i.0 == "running").await;
    passes(&a, &queued).await;
    let subject = "A queued goal's group 1 didn't start";
    assert!(!notice_closed(&a, subject).await);

    crate::goals::git(
        a.work.path(),
        &["worktree", "add", "-q", wt.to_str().unwrap(), &branch],
    );
    crate::goals::start_group_planning(&a, &goal, 1).await;
    assert!(notice_closed(&a, subject).await);
}

/// "A follow-up is saved" closes once the follow-up is queued, and not on another change to it.
#[tokio::test]
async fn settled_when_a_follow_up_is_queued() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (goal, _) = start_setup(&a, &issue(&a, true).await).await;
    let follow = issue_of(&a, "bug").await;
    sqlx::query(
        "INSERT INTO work_follow_ups (session_id, goal_id) SELECT session_id, ? FROM issues WHERE id = ?",
    )
    .bind(&goal)
    .bind(&follow)
    .execute(&a.pool().await)
    .await
    .unwrap();
    passes(&a, &follow).await;
    assert!(!notice_closed(&a, "A follow-up is saved").await);
    add(&a, &follow).await;
    assert!(notice_closed(&a, "A follow-up is saved").await);
}

/// "A queued issue couldn't start" closes once the issue is queued again; its leaving the queue settles nothing.
#[tokio::test]
async fn settled_when_the_item_is_queued_again() {
    let a = setup().await;
    crate::goals::repository(&a);
    let bug = issue_of(&a, "bug").await;
    add(&a, &bug).await;
    let kind = async |to: &str| {
        let m = json!({ "id": bug, "type": to });
        a.ok("IssueService/SetIssueType", m).await;
    };
    kind("work").await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    control(&a, &bug, "WORK_CONTROL_STARTED").await;
    item_until(&a, &bug, |i| i.0 == "done").await;
    let subject = "A queued issue couldn't start";
    assert!(!notice_closed(&a, subject).await);
    kind("bug").await;
    add(&a, &bug).await;
    assert!(notice_closed(&a, subject).await);
}

/// "Agent 1 skipped" closes once that agent runs an issue; the other agent's run settles nothing.
#[tokio::test]
async fn settled_when_the_agent_runs_again() {
    let a = setup().await;
    crate::goals::repository(&a);
    commands(&a, FAKE, "/nonexistent/pi").await;
    agents(&a, &[("AGENT_KIND_PI", ""), ("AGENT_KIND_CLAUDE", "")]).await;
    let first = issue_of(&a, "bug").await;
    queue(&a, &first).await;
    item_until(&a, &first, |i| i.2 == Some(1)).await;
    assert!(!notice_closed(&a, "Agent 1 skipped").await);

    commands(&a, FAKE, FAKE).await;
    let elsewhere = tempfile::tempdir().unwrap();
    let second = issue_in(&a, elsewhere.path()).await;
    queue(&a, &second).await;
    item_until(&a, &second, |i| i.2 == Some(0)).await;
    assert!(notice_closed(&a, "Agent 1 skipped").await);
}

/// The queue runs a goal whose group 1 is planned and built, ready for finish_group: its issue, goal and work session.
pub(crate) async fn queued_and_built(a: &Anvil) -> (String, String, String) {
    crate::goals::repository(a);
    printing_cli(a).await;
    let mine = issue(a, true).await;
    let (goal, session) = start_setup(a, &mine).await;
    through_plan_with(a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    queue(a, &mine).await;
    let work = group_runs(a, &goal, 1).await;
    shows(a, &work, "[Anvil] Group 1 of").await;
    let plan = crate::goals::outline_plan(a, &goal, 1).await;
    crate::goals::approve_group_plan(a, &goal, 1, &work, &plan).await;
    crate::goals::group_one_done(a, &goal, &work, "a\n").await;
    (mine, goal, work)
}

async fn in_state(a: &Anvil, session: &str, state: &str) {
    session_until(&a.base, session, |s| s["state"] == state).await;
}

/// Longer than two rounds of the terminals actor: what would reopen has by now.
pub(crate) async fn stays(a: &Anvil, session: &str, state: &str) {
    tokio::time::sleep(std::time::Duration::from_millis(4500)).await;
    let s = session_until(&a.base, session, |_| true).await;
    assert_eq!(s["state"], state, "{s}");
}

async fn set_mode(a: &Anvil, mode: &str) {
    a.ok("SettingsService/SetMode", json!({ "mode": mode }))
        .await;
}

pub(crate) async fn group_state(a: &Anvil, goal: &str, n: i64) -> String {
    sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = ?")
        .bind(goal)
        .bind(n)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

/// ANVIL-318: Stop pauses the running item's work session, and Start reopens it in its conversation and tells it to
/// continue. A wake that comes meanwhile (red CI, say) doesn't reopen it.
#[tokio::test(flavor = "multi_thread")]
async fn queue_stop_pauses_the_work_session_and_start_types_continue() {
    let a = setup().await;
    let (mine, _, work) = queued_and_built(&a).await;
    let conversation = conversation(&a, &work).await;
    let now = chrono::Utc::now().timestamp_millis();
    crate::stalled_model::claude_tool_running(&a, &conversation, now);
    control(&a, &mine, "WORK_CONTROL_STOPPED").await;
    in_state(&a, &work, "paused").await;
    a.terminals.wake(&work, "[Anvil] CI failed.").await.unwrap();
    stays(&a, &work, "paused").await;
    assert_eq!(item(&a, &mine).await.0, "running");
    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    in_state(&a, &work, "running").await;
    shows(&a, &work, &format!("--resume|{conversation}|")).await;
    shows(&a, &work, "continue [Anvil] CI failed.").await;
}

/// ANVIL-318: Stop pauses a running review too and ends the finish_group that waits for it. After Start the next
/// finish_group joins the same review.
#[tokio::test(flavor = "multi_thread")]
async fn queue_stop_pauses_a_running_review_and_start_reopens_it() {
    use crate::turns::{id, review_until, runs};
    let a = setup().await;
    let (mine, goal, work) = queued_and_built(&a).await;
    a.review_reply(SILENT);
    let finish = || a.tool(&work, "finish_group", json!({ "notes": "" }));
    let call = finish();
    let review = id(&review_until(&a, &goal, runs).await);
    control(&a, &mine, "WORK_CONTROL_STOPPED").await;
    for s in [&review, &work] {
        in_state(&a, s, "paused").await;
    }
    call.await.unwrap();
    stays(&a, &review, "paused").await;
    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    for s in [&review, &work] {
        in_state(&a, s, "running").await;
    }
    let again = finish();
    review_until(&a, &goal, runs).await;
    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    let r = again.await.unwrap();
    assert!(r.starts_with("finished"), "{r}");
    let reviews: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM review_sessions")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(reviews, 1);
}

/// ANVIL-318: Start never reopens a session the reader paused.
#[tokio::test(flavor = "multi_thread")]
async fn queue_stop_leaves_a_session_the_reader_paused() {
    let a = setup().await;
    let (mine, _, work) = queued_and_built(&a).await;
    a.ok("TerminalService/PauseSession", json!({ "id": work }))
        .await;
    for to in ["WORK_CONTROL_STOPPED", "WORK_CONTROL_STARTED"] {
        control(&a, &mine, to).await;
    }
    stays(&a, &work, "paused").await;
}

/// ANVIL-318: Assistant mode doesn't reopen what a stopped queue holds, whichever came first, and Start does. Under
/// Stop after the current goal the running item goes on, so that lets go of it too.
#[tokio::test(flavor = "multi_thread")]
async fn queue_stop_and_quiet_mode_never_release_each_other() {
    let a = setup().await;
    let (mine, _, work) = queued_and_built(&a).await;
    control(&a, &mine, "WORK_CONTROL_STOPPED").await;
    in_state(&a, &work, "paused").await;
    set_mode(&a, "MODE_QUIET").await;
    set_mode(&a, "MODE_ASSISTANT").await;
    stays(&a, &work, "paused").await;
    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    in_state(&a, &work, "running").await;

    set_mode(&a, "MODE_QUIET").await;
    in_state(&a, &work, "paused").await;
    control(&a, &mine, "WORK_CONTROL_STOPPED").await;
    set_mode(&a, "MODE_ASSISTANT").await;
    stays(&a, &work, "paused").await;
    control(&a, &mine, "WORK_CONTROL_STOPPING").await;
    in_state(&a, &work, "running").await;
}

/// ANVIL-318: a group that finishes while the queue is stopped (the reader resumed its session by hand) leaves the next
/// one to Start.
#[tokio::test(flavor = "multi_thread")]
async fn held_group_starts_when_the_queue_starts() {
    let a = setup().await;
    let (mine, goal, work) = queued_and_built(&a).await;
    control(&a, &mine, "WORK_CONTROL_STOPPED").await;
    in_state(&a, &work, "paused").await;
    a.ok("TerminalService/ResumeSession", json!({ "id": work }))
        .await;
    in_state(&a, &work, "running").await;
    let r = crate::goals::finish(&a, &work, "").await;
    assert!(r.contains("Group 2 did not start: the work queue"), "{r}");
    passes(&a, &mine).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(group_state(&a, &goal, 2).await, "not_started");
    assert_eq!(item(&a, &mine).await.0, "running");

    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    assert_eq!(group_runs(&a, &goal, 2).await, work);
    shows(&a, &work, "[Anvil] Group 2 of").await;
    let held: i64 = sqlx::query_scalar("SELECT held FROM work_queue WHERE goal_id = ?")
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(held, 0);
}

/// ANVIL-318: a work session the reader paused while its group's review ran stays paused once the group closes: it is
/// neither ended nor reopened for the next group.
#[tokio::test(flavor = "multi_thread")]
async fn held_group_leaves_a_paused_session_open() {
    use crate::turns::{built, review_until, runs};
    let a = setup().await;
    let (goal, work) = built(&a, a.work.path()).await;
    a.review_reply(SILENT);
    let call = a.tool(&work, "finish_group", json!({ "notes": "" }));
    review_until(&a, &goal, runs).await;
    a.ok("TerminalService/PauseSession", json!({ "id": work }))
        .await;
    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    let r = call.await.unwrap();
    // Not the queue: nothing holds the group for it.
    assert!(
        r.contains("Group 2 did not start: the goal's work session is paused")
            && r.contains("the reader can start it")
            && !r.contains("queue"),
        "{r}"
    );
    assert_eq!(group_state(&a, &goal, 1).await, "closed");
    // A session that was over would end 5 s after its last answer.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    stays(&a, &work, "paused").await;
    assert_eq!(group_state(&a, &goal, 2).await, "not_started");
}

/// ANVIL-318: a stopped queue holds its own item only: a goal the reader started from its page goes on to its next group.
#[tokio::test(flavor = "multi_thread")]
async fn a_goal_outside_the_queue_goes_on_while_it_is_stopped() {
    let a = setup().await;
    let (goal, work) = crate::turns::built(&a, a.work.path()).await;
    let mine: String = sqlx::query_scalar("SELECT issue_id FROM goals WHERE id = ?")
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    control(&a, &mine, "WORK_CONTROL_STARTED").await;
    control(&a, &mine, "WORK_CONTROL_STOPPED").await;
    let r = crate::goals::finish(&a, &work, "").await;
    assert!(r.contains("Group 2 has started"), "{r}");
    assert_eq!(group_runs(&a, &goal, 2).await, work);
}

/// ANVIL-451: a goal its repository session sets up runs nothing, so the queue starts its next item beside it. One set
/// up by its own work session still holds it.
#[tokio::test]
async fn the_queue_runs_past_a_session_free_setup() {
    let a = setup().await;
    crate::goals::repository(&a);
    contact_with(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let (goal, ..) = crate::goals::session_free(&a).await;
    let bug = issue_of(&a, "bug").await;
    queue(&a, &bug).await;
    item_until(&a, &bug, |i| i.0 == "running").await;
    assert_eq!(crate::goals::goal_progress(&a, &goal).await, "setup");
}

// A repository's default agent (ANVIL-465).

/// Waits until `dir`'s status line contains `want`.
async fn says(a: &Anvil, dir: &std::path::Path, want: &str) {
    status_until(a, dir, |s| {
        s["text"].as_str().unwrap_or_default().contains(want)
    })
    .await;
}

const WAITS: &str = "A queued issue waits for its agent";

#[tokio::test]
async fn repo_agent_queue_runs_an_item_with_no_pick_on_the_default_and_one_with_a_pick_on_that() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    // Not the turn's agent, and in no pool.
    default_agent(&a, a.work.path(), Some(("AGENT_KIND_PI", "m9"))).await;
    let one = issue_of(&a, "bug").await;
    add(&a, &one).await;
    control(&a, &one, "WORK_CONTROL_STARTED").await;
    let (_, goal, agent) = item_until(&a, &one, |i| i.0 == "running").await;
    assert_eq!(agent, None, "no pool agent");
    let argv = setup_argv(&a, &goal).await.1;
    assert!(argv.contains(r#""--model","m9""#), "{argv}");
    assert_eq!(turn_now(&a).await, None, "the turn didn't move");

    let elsewhere = tempfile::tempdir().unwrap();
    default_agent(&a, elsewhere.path(), Some(("AGENT_KIND_PI", "m9"))).await;
    let two = issue_in(&a, elsewhere.path()).await;
    add_named(&a, &two, ("AGENT_KIND_CLAUDE", "opus")).await;
    control(&a, &two, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(&a, &two, |i| i.0 == "running").await;
    let argv = setup_argv(&a, &goal).await.1;
    assert!(argv.contains(r#""--model","opus""#), "{argv}");
}

/// The default runs elsewhere already: its item waits, though a pool agent is free, and the inbox hears nothing.
#[tokio::test]
async fn repo_agent_queue_waits_for_a_busy_default() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let [here, there] = [0, 1].map(|_| tempfile::tempdir().unwrap());
    for dir in [&here, &there] {
        default_agent(&a, dir.path(), Some(("AGENT_KIND_PI", "m9"))).await;
    }
    let first = issue_in(&a, there.path()).await;
    queue(&a, &first).await;
    item_until(&a, &first, |i| i.0 == "running").await;
    let waits = issue_in(&a, here.path()).await;
    queue(&a, &waits).await;
    says(
        &a,
        here.path(),
        "the repository's default agent (pi, m9) is busy",
    )
    .await;
    passes(&a, &waits).await;
    assert_eq!(item(&a, &waits).await.0, "queued");
    assert!(threads(&a, WAITS).await.is_empty());
    end_item(&a, &first).await;
    let (_, _, agent) = item_until(&a, &waits, |i| i.0 == "running").await;
    assert_eq!(agent, None);
}

/// The default can't run: its item waits, though a pool agent is free, and the queue and the inbox (once) say why. The
/// reader's new default starts it.
#[tokio::test]
async fn repo_agent_queue_waits_for_a_default_that_cant_run_and_tells_once() {
    let a = setup().await;
    commands(&a, FAKE, "/nonexistent/pi").await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let dir = a.work.path();
    default_agent(&a, dir, Some(("AGENT_KIND_PI", "m9"))).await;
    let one = issue_of(&a, "bug").await;
    queue(&a, &one).await;
    says(
        &a,
        dir,
        "the repository's default agent (pi, m9) can't run: its CLI `/nonexistent/pi` isn't found",
    )
    .await;
    passes(&a, &one).await;
    assert_eq!(item(&a, &one).await.0, "queued");
    let told = threads(&a, WAITS).await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0].to_string();
    for said in ["isn't found", "default agent", "name another agent"] {
        assert!(body.contains(said), "{said}: {body}");
    }

    // Another that can't run either is another wait: told once more.
    default_agent(&a, dir, Some(("AGENT_KIND_PI", "m8"))).await;
    says(&a, dir, "(pi, m8) can't run").await;
    passes(&a, &one).await;
    assert_eq!(threads(&a, WAITS).await.len(), 2);

    default_agent(&a, dir, Some(("AGENT_KIND_CLAUDE", "sonnet"))).await;
    let (_, goal, agent) = item_until(&a, &one, |i| i.0 == "running").await;
    assert_eq!(agent, None);
    let argv = setup_argv(&a, &goal).await.1;
    assert!(argv.contains(r#""--model","sonnet""#), "{argv}");
}

/// A pick that can't run isn't handed to the pool either, in a repository with a default. With the default taken away it
/// is, as before.
#[tokio::test]
async fn repo_agent_queue_keeps_a_pick_that_cant_run_until_the_default_is_cleared() {
    let a = setup().await;
    commands(&a, FAKE, "/nonexistent/pi").await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "m9")],
    )
    .await;
    let dir = a.work.path();
    default_agent(&a, dir, Some(("AGENT_KIND_CLAUDE", "sonnet"))).await;
    let one = issue_of(&a, "bug").await;
    add_named(&a, &one, ("AGENT_KIND_PI", "m9")).await;
    control(&a, &one, "WORK_CONTROL_STARTED").await;
    says(&a, dir, "the picked agent (pi, m9) can't run").await;
    passes(&a, &one).await;
    assert_eq!(item(&a, &one).await.0, "queued");
    assert_eq!(threads(&a, WAITS).await.len(), 1);
    default_agent(&a, dir, None).await;
    let (_, _, agent) = item_until(&a, &one, |i| i.0 == "running").await;
    assert_eq!(agent, Some(0), "the pool's turn");
}

/// The pool has nothing to do with a default's item: neither a full one nor an empty one holds it.
#[tokio::test]
async fn repo_agent_queue_needs_no_pool() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let parent = tempfile::tempdir().unwrap();
    // The runner's order: `b`'s head finds the pool full before `c`'s and `d`'s are looked at.
    let dirs = ["a", "b", "c", "d"].map(|d| parent.path().join(d));
    let mut issues = vec![];
    for dir in &dirs {
        std::fs::create_dir(dir).unwrap();
        issues.push(issue_in(&a, dir).await);
    }
    queue(&a, &issues[0]).await;
    item_until(&a, &issues[0], |i| i.0 == "running").await;
    queue(&a, &issues[1]).await;
    says(&a, &dirs[1], "runs Issue").await;
    default_agent(&a, &dirs[2], Some(("AGENT_KIND_PI", "m9"))).await;
    queue(&a, &issues[2]).await;
    item_until(&a, &issues[2], |i| i.0 == "running").await;

    agents(&a, &[]).await;
    default_agent(&a, &dirs[3], Some(("AGENT_KIND_PI", "m8"))).await;
    queue(&a, &issues[3]).await;
    item_until(&a, &issues[3], |i| i.0 == "running").await;
    assert_eq!(item(&a, &issues[1]).await.0, "queued");
}

/// Each waiting item says which agent it will run on and why that one.
#[tokio::test]
async fn repo_agent_list_says_which_agent_and_where_it_comes_from() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_PI", "qwen")]).await;
    let planned = issue(&a, true).await;
    let (_, work) = start_setup(&a, &planned).await;
    through_plan_with(&a, &work, "DECISION_APPROVE", crate::goals::GROUPS).await;
    ready(&a, &planned).await;
    a.ok("WorkService/AddWork", json!({ "issueId": planned }))
        .await;
    let [none, picked] = [issue_of(&a, "bug").await, issue_of(&a, "bug").await];
    add(&a, &none).await;
    add_named(&a, &picked, ("AGENT_KIND_PI", "qwen")).await;

    let shows = async |issue: &str, source: &str, agent: serde_json::Value| {
        // An unchanged list isn't sent again: a new stream starts with it.
        let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
        let want = (json!(source), agent);
        let mut last = Default::default();
        let wait = async {
            while let Some(v) = rx.recv().await {
                let repos = v["repositories"].as_array().cloned().unwrap_or_default();
                let mut items = repos
                    .iter()
                    .flat_map(|r| r["items"].as_array().cloned().unwrap_or_default());
                let i = items.find(|i| i["issueId"] == issue).unwrap_or_default();
                last = (i["agentSource"].clone(), i["runsOn"].clone());
                if last == want {
                    return;
                }
            }
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), wait).await;
        assert_eq!(last, want);
    };
    let claude = json!({ "kind": "AGENT_KIND_CLAUDE", "model": "opus" });
    let pi = json!({ "kind": "AGENT_KIND_PI", "model": "qwen" });
    shows(&none, "AGENT_SOURCE_POOL", serde_json::Value::Null).await;
    default_agent(&a, a.work.path(), Some(("AGENT_KIND_CLAUDE", "opus"))).await;
    shows(&none, "AGENT_SOURCE_DEFAULT", claude).await;
    shows(&picked, "AGENT_SOURCE_PICK", pi).await;
    shows(
        &planned,
        "AGENT_SOURCE_GOAL",
        json!({ "kind": "AGENT_KIND_CLAUDE" }),
    )
    .await;
}

/// The point of contact hears which agent the issue it queued will run on.
#[tokio::test]
async fn repo_agent_list_is_what_queue_add_answers() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[]).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let contact = a
        .ok(
            "WorkService/SetOrchestration",
            json!({ "cwd": a.work.path(), "on": true }),
        )
        .await["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let queue_add = async || {
        let id = issue_of(&a, "bug").await;
        ready(&a, &id).await;
        let args = json!({ "issue": id, "one_shot": true });
        mcp(&a.socket(), &a.token(), &contact, "queue_add", args).await
    };
    let r = queue_add().await;
    assert!(
        r.starts_with("queued.") && r.contains("no default agent"),
        "{r}"
    );
    default_agent(&a, a.work.path(), Some(("AGENT_KIND_PI", "m9"))).await;
    let r = queue_add().await;
    assert!(r.contains("the repository's default agent (pi, m9)"), "{r}");
}
