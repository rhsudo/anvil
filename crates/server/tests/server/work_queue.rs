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
        issue(&a, true).await,
        issue(&a, true).await,
        issue(&a, true).await,
        issue(&a, true).await,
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
            json!({ "issueId": id, "next": next }),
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
        .refused("WorkService/AddWork", json!({ "issueId": unsaved }))
        .await;
    assert!(r.contains("Save the issue"), "{r}");
    let saved = issue(&a, true).await;
    ready(&a, &saved).await;
    a.ok("WorkService/AddWork", json!({ "issueId": saved }))
        .await;
    let r = a
        .refused(
            "WorkService/AddWork",
            json!({ "issueId": saved, "next": true }),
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
    let [one, two] = [issue(&a, true).await, issue(&a, true).await];
    for id in [&one, &two] {
        ready(&a, id).await;
        a.ok("WorkService/AddWork", json!({ "issueId": id })).await;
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

/// An issue saved in its own repository folder (a fresh one), so each runs on its own.
async fn issue_in(a: &Anvil, dir: &std::path::Path) -> String {
    let id = issue(a, true).await;
    sqlx::query("UPDATE issues SET cwd = ? WHERE id = ?")
        .bind(dir.to_string_lossy().as_ref())
        .bind(&id)
        .execute(&a.pool().await)
        .await
        .unwrap();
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

#[tokio::test]
async fn plan_starts_group_one_of_a_queued_goal_and_only_of_a_queued_one() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let queued = issue(&a, true).await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let (setup_session, _) = setup_argv(&a, &goal).await;
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    // No Start: group 1 runs with the goal's agent and model.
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
    // The other repository's issue first: queued before it, the second would be set up ahead on the free agent.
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
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state) VALUES (?, 1, 'One', 'closed')",
    )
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

/// A goal the reader set up for an issue queued further down doesn't hold the head: the head starts (it waited for
/// good, as the queue did on 2026-12-18).
#[tokio::test]
async fn a_goal_set_up_for_a_later_queued_issue_doesnt_hold_the_head() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    crate::goals::repository(&a);
    let first = issue(&a, true).await;
    let later = issue(&a, true).await;
    // Set up and approved by the reader: its setup session is over, its goal ready.
    let (_, session) = start_setup(&a, &later).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    for id in [&first, &later] {
        ready(&a, id).await;
        a.ok("WorkService/AddWork", json!({ "issueId": id })).await;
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
    queue(&a, &mine).await;
    let (_, adopted, agent) = item_until(&a, &mine, |i| i.0 == "running").await;
    assert_eq!((adopted.as_str(), agent), (goal.as_str(), None));
    let goals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE issue_id = ?")
        .bind(&mine)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(goals, 1, "no second setup");
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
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
    let [first, second] = [issue(&a, true).await, issue(&a, true).await];
    ready(&a, &first).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": first, "oneShot": true }),
    )
    .await;
    queue(&a, &second).await;
    let (_, goal, agent) = item_until(&a, &first, |i| i.0 == "running").await;
    assert_eq!(agent, Some(0));
    let (progress, setup): (String, String) =
        sqlx::query_as("SELECT progress, session_id FROM goals WHERE id = ?")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(
        (progress.as_str(), setup.as_str()),
        ("ready", ""),
        "no setup"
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
    let [first, second] = [issue(&a, true).await, issue(&a, true).await];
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
    let queued = issue(a, true).await;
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

#[tokio::test]
async fn skip_an_agent_whose_session_keeps_exiting() {
    let a = setup().await;
    crate::goals::repository(&a);
    // pi exits at once, every time it starts.
    commands(&a, FAKE, "false").await;
    skipped(
        &a,
        ("AGENT_KIND_PI", ""),
        "its session kept exiting right after it started",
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
    let first = issue(&a, true).await;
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
async fn skip_a_start_that_fails_keeps_the_issue_queued() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let gone = tempfile::tempdir().unwrap();
    let queued = issue_in(&a, gone.path()).await;
    drop(gone);
    queue(&a, &queued).await;
    passes(&a, &queued).await;
    // The session couldn't start in a folder that's gone: the issue stays, for when it can.
    assert_eq!(item(&a, &queued).await.0, "queued");
}

#[tokio::test]
async fn skip_a_group_one_that_fails_to_start_is_sent_once_and_told() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let queued = issue(&a, true).await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let (session, _) = setup_argv(&a, &goal).await;
    // Group 1's branch exists already: its worktree can't be made, every time.
    let slug: String = sqlx::query_scalar("SELECT slug FROM goals WHERE id = ?")
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    let made = std::process::Command::new("git")
        .args(["branch", &format!("{slug}-1")])
        .current_dir(a.work.path())
        .status()
        .unwrap();
    assert!(made.success());
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    passes(&a, &queued).await;
    assert_eq!(group_one(&a, &goal).await.0, "not_started");
    let told = threads(&a, "A queued goal's group 1 didn't start").await;
    assert_eq!(told.len(), 1, "{told:?}");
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
    let queued = issue(&a, true).await;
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
    let queued = issue(&a, true).await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let (session, _) = setup_argv(&a, &goal).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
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
    let queued = issue(&a, true).await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let (session, _) = setup_argv(&a, &goal).await;
    through_plan_with(&a, &session, "DECISION_APPROVE", crate::goals::GROUPS).await;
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

#[tokio::test]
async fn a_follow_up_that_cant_be_queued_is_told() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (goal, _) = start_setup(&a, &issue(&a, true).await).await;
    // A follow-up session's issue closed before the runner looked (one with a goal of its own is queued and adopted).
    let follow = issue(&a, true).await;
    let pool = a.pool().await;
    let session: String = sqlx::query_scalar("SELECT session_id FROM issues WHERE id = ?")
        .bind(&follow)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE issues SET state = 'closed' WHERE id = ?")
        .bind(&follow)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO work_follow_ups (session_id, goal_id) VALUES (?, ?)")
        .bind(&session)
        .bind(&goal)
        .execute(&pool)
        .await
        .unwrap();
    passes(&a, &follow).await;
    let told = threads(&a, "A follow-up wasn't queued").await;
    assert_eq!(told.len(), 1, "{told:?}");
}

/// Only an issue the reader marked ready for work joins the queue; clearing the mark leaves a queued item where it is,
/// and it still starts.
#[tokio::test]
async fn only_a_ready_issue_is_queued_and_clearing_the_mark_keeps_it_queued() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let id = issue(&a, true).await;
    unready(&a, &id).await;
    let r = a
        .refused("WorkService/AddWork", json!({ "issueId": id }))
        .await;
    assert!(
        r.contains("isn't marked ready for work, and only the reader grooms an issue"),
        "{r}"
    );
    ready(&a, &id).await;
    a.ok("WorkService/AddWork", json!({ "issueId": id })).await;
    a.ok(
        "IssueService/SetIssueReady",
        json!({ "id": id, "ready": false }),
    )
    .await;
    assert_eq!(item(&a, &id).await.0, "queued");
    control(&a, &id, "WORK_CONTROL_STARTED").await;
    item_until(&a, &id, |i| i.0 == "running").await;
}

/// The reader clears an issue's mark (`SetIssueReady` false).
async fn unready(a: &Anvil, issue: &str) {
    a.ok(
        "IssueService/SetIssueReady",
        json!({ "id": issue, "ready": false }),
    )
    .await;
}

/// A follow-up the reader approved is groomed, so it joins the head of the queue, queued as Anvil's.
#[tokio::test]
async fn a_follow_up_the_reader_approved_joins_the_head_as_anvils() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (goal, _) = start_setup(&a, &issue(&a, true).await).await;
    let waiting = issue(&a, true).await;
    a.ok("WorkService/AddWork", json!({ "issueId": waiting }))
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
    assert_eq!(order, [follow.clone(), waiting], "the follow-up leads");
    assert_eq!(
        crate::goals::last_actor(&a, &follow, "queued").await,
        ("system".to_owned(), "anvil".to_owned())
    );
}

/// A follow-up whose mark the reader cleared isn't queued, and the inbox says why.
#[tokio::test]
async fn a_follow_up_not_marked_ready_is_not_queued_and_is_told_why() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (goal, _) = start_setup(&a, &issue(&a, true).await).await;
    let follow = issue(&a, true).await;
    unready(&a, &follow).await;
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
    let told = threads(&a, "A follow-up wasn't queued").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(body.contains("isn't marked ready for work"), "{body}");
    let queued: Option<String> =
        sqlx::query_scalar("SELECT state FROM work_queue WHERE issue_id = ?")
            .bind(&follow)
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert_eq!(queued, None);
}

/// Main's CI as the watcher records it (`base_ci`) for the repository at `dir`, then any recorded change, which runs
/// the queue.
async fn base_ci(a: &Anvil, dir: &std::path::Path, issue: &str, state: &str) {
    base_ci_at(a, dir, issue, state, "m1").await;
}

/// `base_ci` at main's commit `sha`.
async fn base_ci_at(a: &Anvil, dir: &std::path::Path, issue: &str, state: &str, sha: &str) {
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'forgejo', 'ci', 'o/r:main', 'base_ci', 'null', ?)",
    )
    .bind(
        json!({ "cwd": dir.to_string_lossy(), "sha": sha, "state": state,
                "url": format!("http://forge/o/r/commit/{sha}") })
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

#[tokio::test]
async fn main_pending_or_red_holds_the_next_item_and_green_lets_it_start() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let next = issue_in(&a, repo.path()).await;
    base_ci(&a, repo.path(), &next, "pending").await;
    queue(&a, &next).await;
    for state in ["pending", "failed"] {
        base_ci(&a, repo.path(), &next, state).await;
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        assert_eq!(item(&a, &next).await.0, "queued", "main {state}");
    }
    base_ci(&a, repo.path(), &next, "passed").await;
    item_until(&a, &next, |i| i.0 == "running").await;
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
        json!({ "issueId": other, "next": true }),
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
    event(
        &a,
        T + 40,
        ("system", "forgejo"),
        ("goal", "g-ran"),
        "pr_event",
        null.clone(),
        json!({ "kind": "merged", "group": 1 }),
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
    let one = issue(&a, true).await;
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

/// Queues `issue` without touching its repository's control.
async fn add(a: &Anvil, issue: &str) {
    ready(a, issue).await;
    a.ok("WorkService/AddWork", json!({ "issueId": issue }))
        .await;
}

/// Whether a goal's setup session still runs.
async fn setup_live(a: &Anvil, goal: &str) -> bool {
    let (session, _) = setup_argv(a, goal).await;
    sqlx::query_scalar::<_, Option<i64>>("SELECT ended_ms FROM terminals WHERE id = ?")
        .bind(session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
        .is_none()
}

#[tokio::test]
async fn queue_control_stopped_by_default_starts_nothing() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let one = issue(&a, true).await;
    add(&a, &one).await;
    // The runner acts on the ledger's commit within milliseconds: a second is ample.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &one).await.0, "queued");
}

#[tokio::test]
async fn queue_control_start_starts_the_head() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let one = issue(&a, true).await;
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
         VALUES ('kept', ?, '', 'claude', 'Kept', 'x', 'saved', 0, 0, 'work', 'open', 1)",
    )
    .bind(&cwd)
    .execute(&first.actors.pool)
    .await
    .unwrap();
    first
        .call("WorkService/AddWork", json!({ "issueId": "kept" }))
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
    let [first, second] = [issue(a, true).await, issue(a, true).await];
    add(a, &first).await;
    add(a, &second).await;
    control(a, &first, "WORK_CONTROL_STARTED").await;
    let (_, goal, _) = item_until(a, &first, |i| i.0 == "running").await;
    (first, second, goal)
}

#[tokio::test]
async fn queue_control_stop_leaves_the_running_goal_alone() {
    let a = setup().await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let (first, second, goal) = running_pair(&a).await;
    control(&a, &first, "WORK_CONTROL_STOPPED").await;
    control_until(&mut rx, &here, "WORK_CONTROL_STOPPED").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(item(&a, &first).await.0, "running");
    assert!(setup_live(&a, &goal).await, "its setup session runs on");

    let (session, _) = setup_argv(&a, &goal).await;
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
    let one = issue(&a, true).await;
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

#[tokio::test]
async fn queue_control_stopped_starts_no_setup_ahead() {
    let a = setup().await;
    agents(
        &a,
        &[("AGENT_KIND_CLAUDE", "opus"), ("AGENT_KIND_PI", "qwen")],
    )
    .await;
    let [first, second] = [issue(&a, true).await, issue(&a, true).await];
    queue(&a, &first).await;
    item_until(&a, &first, |i| i.0 == "running").await;
    control(&a, &first, "WORK_CONTROL_STOPPED").await;
    // A free agent and a running item: a started queue would set the next issue up ahead.
    add(&a, &second).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(
        item(&a, &second).await,
        ("queued".into(), String::new(), None)
    );
}

// Ahead (goal "Queued goals: interview and facts ahead"): while a repository runs a goal, its next queued issues get
// their setup started, one at a time.

async fn progress(a: &Anvil, goal: &str) -> String {
    sqlx::query_scalar("SELECT progress FROM goals WHERE id = ?")
        .bind(goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

#[tokio::test]
async fn ahead_the_next_queued_issue_gets_a_setup_while_the_repository_runs_a_goal() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""); 3]).await;
    let here = tempfile::tempdir().unwrap();
    let mut issues = vec![];
    for _ in 0..5 {
        issues.push(issue_in(&a, here.path()).await);
    }
    queue(&a, &issues[0]).await;
    assert_eq!(
        item_until(&a, &issues[0], |i| i.0 == "running").await.2,
        Some(0)
    );
    for i in &issues[1..] {
        queue(&a, i).await;
    }
    // The next queued issue is set up ahead on a free agent, and stays queued.
    let (state, ahead, agent) = item_until(&a, &issues[1], |i| !i.1.is_empty()).await;
    assert_eq!((state.as_str(), agent), ("queued", Some(1)));
    let (session, argv) = setup_argv(&a, &ahead).await;
    assert!(argv.contains("ahead of its turn"), "{argv}");
    assert_eq!(turn(&a).await, 1, "an ahead start leaves the heads' turn");
    // One ahead session per repository, though an agent is free.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(item(&a, &issues[2]).await.1, "");

    // The reader cancels it: that issue is not set up again, and the next one is.
    let mut cancelled = vec![(issues[1].clone(), ahead)];
    let mut session = session;
    for next in &issues[2..4] {
        a.ok("TerminalService/CancelSession", json!({ "id": session }))
            .await;
        let (state, ahead, agent) = item_until(&a, next, |i| !i.1.is_empty()).await;
        assert_eq!(state, "queued");
        assert!(agent.is_some());
        session = setup_argv(&a, &ahead).await.0;
        cancelled.push((next.clone(), ahead));
    }
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    // Only the next 3: the fifth issue (the fourth queued) is never set up ahead.
    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    assert_eq!(item(&a, &issues[4]).await.1, "");
    for (issue, goal) in &cancelled {
        assert_eq!(
            &item(&a, issue).await.1,
            goal,
            "it keeps its cancelled goal"
        );
        assert_eq!(progress(&a, goal).await, "setup_cancelled");
    }
}

#[tokio::test]
async fn ahead_accepted_facts_end_the_session_and_leave_the_goal_facts_accepted_holding_nothing() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""); 2]).await;
    let here = tempfile::tempdir().unwrap();
    let mut issues = vec![];
    for _ in 0..4 {
        issues.push(issue_in(&a, here.path()).await);
    }
    queue(&a, &issues[0]).await;
    let (_, running, _) = item_until(&a, &issues[0], |i| i.0 == "running").await;
    for i in &issues[1..] {
        queue(&a, i).await;
    }
    let (_, ahead, _) = item_until(&a, &issues[1], |i| !i.1.is_empty()).await;
    let session = setup_argv(&a, &ahead).await.0;

    // No plan ahead: it is written at the issue's turn.
    let refused = a
        .tool(&session, "propose_plan", json!({ "markdown": PLAN }))
        .await
        .unwrap();
    assert!(refused.contains("turn"), "{refused}");
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(
        &a,
        &session,
        "DECISION_APPROVE_WITH_FEEDBACK",
        "Keep the spinner.",
        accepted(),
    )
    .await;
    assert!(f.await.unwrap().starts_with("accepted"));
    // Accepted, the ahead session ends, and its goal waits as facts accepted.
    session_until(&a.base, &session, |s| s["state"] == "closed").await;
    assert_eq!(progress(&a, &ahead).await, "facts_accepted");
    assert_eq!(
        get_goal(&a, &ahead).await["goal"]["progress"],
        "facts_accepted"
    );
    let (from, to): (String, String) = sqlx::query_as(
        "SELECT from_json, to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'progress'",
    )
    .bind(&ahead)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(
        (from.as_str(), to.as_str()),
        (
            r#"{"progress":"setup"}"#,
            r#"{"progress":"facts_accepted"}"#
        )
    );
    assert_eq!(item(&a, &issues[1]).await.0, "queued");

    // It holds no agent: the freed one sets up the next queued issue ahead.
    let (_, next, agent) = item_until(&a, &issues[2], |i| !i.1.is_empty()).await;
    assert_eq!(agent, Some(1));
    assert_eq!(progress(&a, &next).await, "setup");

    // Goals set up ahead don't make the repository busy: once its running goal stops, the head starts at once.
    a.ok(
        "WorkService/MoveWork",
        json!({ "issueId": issues[3], "to": 0 }),
    )
    .await;
    let first = setup_argv(&a, &running).await.0;
    a.ok("TerminalService/CancelSession", json!({ "id": first }))
        .await;
    assert_eq!(
        item_until(&a, &issues[3], |i| i.0 == "running").await.2,
        Some(0)
    );
    assert_eq!(
        item(&a, &issues[1]).await.0,
        "queued",
        "it waits for its turn"
    );
}

async fn issue_state(a: &Anvil, issue: &str) -> String {
    sqlx::query_scalar("SELECT state FROM issues WHERE id = ?")
        .bind(issue)
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

#[tokio::test]
async fn ahead_removing_a_queued_issue_stops_its_ahead_session_and_cancels_its_goal() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""); 2]).await;
    let here = tempfile::tempdir().unwrap();
    let mut issues = vec![];
    for _ in 0..3 {
        issues.push(issue_in(&a, here.path()).await);
    }
    queue(&a, &issues[0]).await;
    item_until(&a, &issues[0], |i| i.0 == "running").await;
    for i in &issues[1..] {
        queue(&a, i).await;
    }
    // Set up ahead, then removed: its session ends, its goal is cancelled and its issue open again.
    let (_, ahead, _) = item_until(&a, &issues[1], |i| !i.1.is_empty()).await;
    let session = setup_argv(&a, &ahead).await.0;
    assert_eq!(issue_state(&a, &issues[1]).await, "in_progress");
    a.ok("WorkService/RemoveWork", json!({ "issueId": issues[1] }))
        .await;
    session_until(&a.base, &session, |s| s["state"] == "cancelled").await;
    assert_eq!(progress(&a, &ahead).await, "setup_cancelled");
    assert_eq!(issue_state(&a, &issues[1]).await, "open");

    // Its facts accepted, then removed: cancelled too, from facts accepted.
    let (_, ahead, _) = item_until(&a, &issues[2], |i| !i.1.is_empty()).await;
    let session = setup_argv(&a, &ahead).await.0;
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    session_until(&a.base, &session, |s| s["state"] == "closed").await;
    a.ok("WorkService/RemoveWork", json!({ "issueId": issues[2] }))
        .await;
    assert_eq!(progress(&a, &ahead).await, "setup_cancelled");
    assert_eq!(issue_state(&a, &issues[2]).await, "open");
    let from: String = sqlx::query_scalar(
        "SELECT from_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'progress' \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(&ahead)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(from, r#"{"progress":"facts_accepted"}"#);
}

#[tokio::test]
async fn ahead_at_its_turn_a_fresh_session_writes_the_plan_from_the_accepted_facts() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(
        &a,
        &[
            ("AGENT_KIND_CLAUDE", "opus"),
            ("AGENT_KIND_CLAUDE", "sonnet"),
        ],
    )
    .await;
    let (first, later) = (issue(&a, true).await, issue(&a, true).await);
    queue(&a, &first).await;
    let (_, running, _) = item_until(&a, &first, |i| i.0 == "running").await;
    queue(&a, &later).await;
    let (_, goal, _) = item_until(&a, &later, |i| !i.1.is_empty()).await;
    let ahead = setup_argv(&a, &goal).await.0;

    // Ahead: the interview answered, the facts accepted; the session ends.
    let q = a.tool(
        &ahead,
        "propose_interview",
        json!({ "questions": [{ "id": "q1", "prompt": "Which tab?", "options": [{ "id": "c", "label": "Changes" }],
                                "recommended": ["c"] }] }),
    );
    waiting(&a, &ahead, "interview").await;
    decide(
        &a,
        &ahead,
        "DECISION_APPROVE",
        "",
        json!({ "answers": [{ "questionId": "q1", "prompt": "Which tab?", "answer": "Changes", "note": "big diffs only" }] }),
    )
    .await;
    q.await.unwrap();
    let f = a.tool(&ahead, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &ahead, "facts").await;
    decide(&a, &ahead, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    session_until(&a.base, &ahead, |s| s["state"] == "closed").await;
    assert_eq!(progress(&a, &goal).await, "facts_accepted");

    // Its turn: the running goal stops, and a fresh session sets the same goal up from its accepted facts.
    let first_session = setup_argv(&a, &running).await.0;
    a.ok(
        "TerminalService/CancelSession",
        json!({ "id": first_session }),
    )
    .await;
    let (_, same, agent) = item_until(&a, &later, |i| i.0 == "running").await;
    assert_eq!(same, goal, "the goal is kept");
    let (turn, argv) = setup_argv(&a, &goal).await;
    assert_ne!(turn, ahead, "a fresh session");
    for want in [
        "The Changes tab scrolls smoothly.",
        "The reader sees a progress bar.",
        "Changes",
        "big diffs only",
    ] {
        assert!(argv.contains(want), "{want:?} missing: {argv}");
    }
    assert!(!argv.contains("ahead of its turn"), "{argv}");
    assert_eq!(progress(&a, &goal).await, "setup");
    let (kind, model): (String, String) =
        sqlx::query_as("SELECT kind, model FROM goals WHERE id = ?")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    let want = ["opus", "sonnet"][agent.unwrap() as usize];
    assert_eq!((kind.as_str(), model.as_str()), ("claude", want));

    // Re-proposed facts are decided, and the session goes on to the plan.
    let f = a.tool(&turn, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &turn, "facts").await;
    decide(&a, &turn, "DECISION_APPROVE", "", accepted()).await;
    assert!(f.await.unwrap().starts_with("accepted"));
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        session_until(&a.base, &turn, |_| true).await["state"],
        "running"
    );
    // The plan waits for a decision: Anvil never approves it.
    let p = a.tool(
        &turn,
        "propose_plan",
        json!({ "markdown": crate::goals::GROUPS }),
    );
    waiting(&a, &turn, "plan").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(progress(&a, &goal).await, "setup");
    decide(&a, &turn, "DECISION_APPROVE", "", serde_json::Value::Null).await;
    p.await.unwrap();
    assert_eq!(progress(&a, &goal).await, "ready");
    session_until(&a.base, &turn, |s| s["state"] == "closed").await;
    let mut one = group_one(&a, &goal).await;
    for _ in 0..300 {
        if one.0 == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        one = group_one(&a, &goal).await;
    }
    assert_eq!(one.0, "running", "{one:?}");
}

#[tokio::test]
async fn ahead_at_its_turn_an_issue_closed_meanwhile_cancels_its_goal_and_leaves_the_queue() {
    let a = setup().await;
    // The inbox thread needs a repository.
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", ""); 2]).await;
    let (first, later) = (issue(&a, true).await, issue(&a, true).await);
    queue(&a, &first).await;
    let (_, running, _) = item_until(&a, &first, |i| i.0 == "running").await;
    queue(&a, &later).await;
    let (_, goal, _) = item_until(&a, &later, |i| !i.1.is_empty()).await;
    let ahead = setup_argv(&a, &goal).await.0;
    let f = a.tool(&ahead, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &ahead, "facts").await;
    decide(&a, &ahead, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    session_until(&a.base, &ahead, |s| s["state"] == "closed").await;

    // Closed while it waited: at its turn the issue can't start, so its goal is cancelled and it leaves the queue.
    sqlx::query("UPDATE issues SET state = 'closed' WHERE id = ?")
        .bind(&later)
        .execute(&a.pool().await)
        .await
        .unwrap();
    let first_session = setup_argv(&a, &running).await.0;
    a.ok(
        "TerminalService/CancelSession",
        json!({ "id": first_session }),
    )
    .await;
    assert_eq!(item_until(&a, &later, |i| i.0 == "done").await.1, goal);
    assert_eq!(progress(&a, &goal).await, "setup_cancelled");
    let titles: Vec<String> = sqlx::query_scalar("SELECT subject FROM inbox_threads")
        .fetch_all(&a.pool().await)
        .await
        .unwrap();
    assert!(
        titles.iter().any(|t| t == "A queued issue couldn't start"),
        "{titles:?}"
    );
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
    let [one, other] = [issue(&a, true).await, issue(&a, true).await];
    let pi = json!({ "kind": "AGENT_KIND_PI", "model": "qwen" });
    ready(&a, &one).await;
    a.ok(
        "WorkService/AddWork",
        json!({ "issueId": one, "agent": pi }),
    )
    .await;
    listed_agent(&mut rx, &one, pi.clone()).await;

    // The pool changes; the pick is a copy and stays.
    agents(&a, &[("AGENT_KIND_CLAUDE", "sonnet")]).await;
    add(&a, &other).await;
    listed_agent(&mut rx, &other, serde_json::Value::Null).await;
    listed_agent(&mut rx, &one, pi.clone()).await;

    // Not in the pool now: refused, at queuing and on a queued item.
    a.refused(
        "WorkService/SetWorkAgent",
        json!({ "issueId": other, "agent": pi }),
    )
    .await;
    let unqueued = issue(&a, true).await;
    a.refused(
        "WorkService/AddWork",
        json!({ "issueId": unqueued, "agent": pi }),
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
        json!({ "issueId": issue, "agent": { "kind": agent.0, "model": agent.1 } }),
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
    let one = issue(&a, true).await;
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
    let one = issue(&a, true).await;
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
    let named = issue(&a, true).await;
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
    let third = issue(&a, true).await;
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
    let named = issue(&a, true).await;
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
    let one = issue(&a, true).await;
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
    main_ci(&a, &da, "pending").await;
    main_ci(&a, &db, "pending").await;
    add(&a, &first).await;
    add_named(&a, &picked, ("AGENT_KIND_PI", "m1")).await;
    control(&a, &first, "WORK_CONTROL_STARTED").await;
    control(&a, &picked, "WORK_CONTROL_STARTED").await;
    main_ci(&a, &da, "success").await;
    main_ci(&a, &db, "success").await;
    passes(&a, &first).await;
    // The turn's pool agent (pi, m1) takes the first; the pick on the same CLI and model waits.
    assert_eq!(
        item_until(&a, &first, |i| i.0 == "running").await.2,
        Some(0)
    );
    passes(&a, &picked).await;
    assert_eq!(item(&a, &picked).await.0, "queued");
}

#[tokio::test]
async fn named_agent_whose_session_keeps_exiting_falls_to_the_pool_and_is_told_once() {
    let a = setup().await;
    crate::goals::repository(&a);
    commands(&a, FAKE, "false").await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""), ("AGENT_KIND_PI", "")]).await;
    let named = issue(&a, true).await;
    add_named(&a, &named, ("AGENT_KIND_PI", "")).await;
    control(&a, &named, "WORK_CONTROL_STARTED").await;
    // Its pi session keeps exiting: requeued, then the pool's Claude Code takes it.
    let (_, _, agent) = item_until(&a, &named, |i| i.0 == "running" && i.2.is_some()).await;
    assert_eq!(agent, Some(0));
    assert_eq!(pick(&a, &named).await, (String::new(), String::new()));
    let told = threads(&a, "A picked agent was passed over").await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].to_string().contains("kept exiting"), "{}", told[0]);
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
        issue(&a, true).await,
        issue(&a, true).await,
        issue(&a, true).await,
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
        assert!(line(&text, id).starts_with("- queued · goal · "), "{text}");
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

/// The watcher's record that `goal`'s PR merged or closed, then a comment on `issue`, which runs the queue.
async fn pr_ended(a: &Anvil, goal: &str, kind: &str, issue: &str) {
    event(
        a,
        0,
        ("system", "forgejo"),
        ("goal", goal),
        "pr_event",
        serde_json::Value::Null,
        json!({ "kind": kind, "group": 1 }),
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
    let [first, second] = [issue(&a, true).await, issue(&a, true).await];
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
}

/// Issue 2759b5fe: the reader's Stop or "Stop after the current goal" turns Orchestrate off; Start alone leaves it off.
#[tokio::test]
async fn stopping_the_queue_turns_orchestrate_off() {
    let a = setup().await;
    crate::goals::repository(&a);
    contact_with(&a, &[]).await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let here = a.work.path().to_string_lossy().into_owned();
    let one = issue(&a, true).await;
    add(&a, &one).await;
    let switch = |on: bool| json!({ "cwd": here, "on": on });

    a.ok("WorkService/SetOrchestration", switch(true)).await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STARTED").await,
        1
    );
    control(&a, &one, "WORK_CONTROL_STOPPING").await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STOPPED").await,
        0
    );

    a.ok("WorkService/SetOrchestration", switch(true)).await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STARTED").await,
        1
    );
    control(&a, &one, "WORK_CONTROL_STOPPED").await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STOPPED").await,
        0
    );

    control(&a, &one, "WORK_CONTROL_STARTED").await;
    assert_eq!(
        orchestrations_when(&mut rx, &here, "WORK_CONTROL_STARTED").await,
        0
    );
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
    let first = issue(&a, true).await;
    ready(&a, &first).await;
    a.ok("WorkService/AddWork", json!({ "issueId": first }))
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
    let next = issue(&a, true).await;
    ready(&a, &next).await;
    a.ok("WorkService/AddWork", json!({ "issueId": next }))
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
async fn status_until(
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
async fn status_of(a: &Anvil, dir: &std::path::Path, kind: &str) -> serde_json::Value {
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
async fn status_main_ci_pending_then_failed_then_green() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let repo = tempfile::tempdir().unwrap();
    let next = issue_in(&a, repo.path()).await;
    base_ci(&a, repo.path(), &next, "pending").await;
    queue(&a, &next).await;
    let st = status_of(&a, repo.path(), "MAIN_CI_PENDING").await;
    assert_eq!(st["text"], "Waiting for main's CI (pending)", "{st}");
    assert_eq!(st["url"], "http://forge/o/r/commit/m1", "{st}");
    base_ci(&a, repo.path(), &next, "failed").await;
    let st = status_of(&a, repo.path(), "MAIN_CI_FAILED").await;
    assert_eq!(st["text"], "Waiting for main's CI (failed)", "{st}");
    base_ci(&a, repo.path(), &next, "passed").await;
    item_until(&a, &next, |i| i.0 == "running").await;
    status_of(&a, repo.path(), "RUNNING").await;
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
    let (head, other) = (issue(&a, true).await, issue(&a, true).await);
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
    let named = issue(&a, true).await;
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
async fn status_setup_ahead() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", ""); 2]).await;
    let here = tempfile::tempdir().unwrap();
    let (first, second) = (
        issue_in(&a, here.path()).await,
        issue_in(&a, here.path()).await,
    );
    queue(&a, &first).await;
    item_until(&a, &first, |i| i.0 == "running").await;
    queue(&a, &second).await;
    let (_, ahead, _) = item_until(&a, &second, |i| !i.1.is_empty()).await;
    let (session, _) = setup_argv(&a, &ahead).await;
    // The running item ends: the next head's own setup still runs.
    end_item(&a, &first).await;
    let st = status_of(&a, here.path(), "SETUP_AHEAD").await;
    assert_eq!(st["text"], "Its goal is being set up ahead", "{st}");
    assert_eq!(st["sessionId"], session.as_str(), "{st}");
    assert_eq!(st["goalId"], ahead.as_str(), "{st}");
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    item_until(&a, &second, |i| i.0 == "running").await;
    status_of(&a, here.path(), "RUNNING").await;
}

#[tokio::test]
async fn status_running_names_its_title_and_group() {
    let a = setup().await;
    crate::goals::repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let queued = issue(&a, true).await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let (setup_session, _) = setup_argv(&a, &goal).await;
    let dir = cwd_of(&a, &queued).await;
    let st = status_of(&a, &dir, "RUNNING").await;
    assert_eq!(st["text"], "Running: Speed up reviews (setting up)", "{st}");
    assert_eq!(st["sessionId"], setup_session.as_str(), "{st}");
    assert_eq!(st["goalId"], goal.as_str(), "{st}");
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", crate::goals::GROUPS).await;
    let st = status_until(&a, &dir, |s| {
        s["text"] == "Running: Speed up reviews (group 1 of 2)"
    })
    .await;
    let (state, session) = group_one(&a, &goal).await;
    assert_eq!(state, "running");
    assert_eq!(st["sessionId"], session.as_str(), "{st}");
    assert_eq!(st["goalId"], goal.as_str(), "{st}");
}

#[tokio::test]
async fn status_running_waits_on_its_plan() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let queued = issue(&a, true).await;
    queue(&a, &queued).await;
    let (_, goal, _) = item_until(&a, &queued, |i| i.0 == "running").await;
    let (session, _) = setup_argv(&a, &goal).await;
    let dir = cwd_of(&a, &queued).await;
    let f = a.tool(&session, "propose_facts", json!({ "facts": facts() }));
    waiting(&a, &session, "facts").await;
    decide(&a, &session, "DECISION_APPROVE", "", accepted()).await;
    f.await.unwrap();
    let _plan = a.tool(
        &session,
        "propose_plan",
        json!({ "markdown": crate::goals::GROUPS }),
    );
    waiting(&a, &session, "plan").await;
    status_until(&a, &dir, |s| {
        s["text"] == "Running: Speed up reviews (setting up), waits on you: its plan"
    })
    .await;
    // Orchestrate on: the point of contact answers it.
    sqlx::query("INSERT INTO orchestration (cwd, session_id, on_ms) VALUES (?, 'contact', 0)")
        .bind(dir.to_string_lossy().as_ref())
        .execute(&a.pool().await)
        .await
        .unwrap();
    a.ok(
        "IssueService/AddIssueComment",
        json!({ "id": queued, "body": "on" }),
    )
    .await;
    status_until(&a, &dir, |s| {
        s["text"]
            == "Running: Speed up reviews (setting up), waits on the point of contact: its plan"
    })
    .await;
    // Decided: it waits on no one.
    decide(
        &a,
        &session,
        "DECISION_APPROVE",
        "",
        serde_json::Value::Null,
    )
    .await;
    status_until(&a, &dir, |s| {
        s["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("Running: ") && !t.contains("waits on"))
    })
    .await;
}

#[tokio::test]
async fn status_stopped_counts_waiting() {
    let a = setup().await;
    agents(&a, &[("AGENT_KIND_CLAUDE", "opus")]).await;
    let (one, two) = (issue(&a, true).await, issue(&a, true).await);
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
    let one = issue(&a, true).await;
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
async fn a_queued_issue_shows_its_anvil_key_not_its_itsaplan_key() {
    let a = setup().await;
    let id = issue(&a, true).await;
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
    // Filed on itsaplan too: the queue row's own key is the itsaplan one.
    sqlx::query("INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key) VALUES (?, 40, 'ANVI-40')")
        .bind(&id)
        .execute(&a.pool().await)
        .await
        .unwrap();
    ready(&a, &id).await;
    let mut rx = support::stream(&a.base, "WorkService/WatchWork", json!({})).await;
    a.ok("WorkService/AddWork", json!({ "issueId": id })).await;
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
