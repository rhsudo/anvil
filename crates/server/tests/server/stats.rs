//! The Overview dashboard's numbers: each owner's message (issues, goals, the review queue) and the `Stats` server
//! that counts them and pushes them through `OverviewService/WatchStats`.

use crate::support;

use anvil_core::local::issue::{Priority, State};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

async fn setup() -> (Anvil, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    (anvil(&dir.path().join("a.db"), now).await, dir)
}

async fn sql(a: &Anvil, q: &str) {
    sqlx::query(q).execute(&a.actors.pool).await.unwrap();
}

/// An issue in `/r` (or `repo`), created at `created`, in `state`.
async fn issue(a: &Anvil, id: &str, repo: &str, state: &str, created: i64) {
    sqlx::query(
        "INSERT INTO issues (id, cwd, repo, session_id, kind, title, body, progress, created_ms, updated_ms, type, state) \
         VALUES (?, ?, ?, '', 'claude', ?, 'x', 'saved', ?, ?, 'work', ?)",
    )
    .bind(id)
    .bind(repo)
    .bind(repo)
    .bind(format!("Title {id}"))
    .bind(created)
    .bind(created)
    .bind(state)
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

/// A ledger event by `actor` (`reader`, or a session's id).
async fn event(a: &Anvil, at: i64, actor: &str, subject: &str, id: &str, action: &str, to: &str) {
    let (kind, r) = if actor == "reader" {
        ("reader", "")
    } else {
        ("session", actor)
    };
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, ?, ?, ?, ?, ?, 'null', ?)",
    )
    .bind(at)
    .bind(kind)
    .bind(r)
    .bind(subject)
    .bind(id)
    .bind(action)
    .bind(to)
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn issues_dashboard_a_closed_issue_carries_its_closing_time() {
    let (a, _dir) = setup().await;
    issue(&a, "c", "/r", "closed", NOW - 10 * DAY).await;
    issue(&a, "o", "/r", "open", NOW - 5 * DAY).await;
    event(
        &a,
        NOW - 9 * DAY,
        "reader",
        "issue",
        "c",
        "state",
        r#"{"state":"closed"}"#,
    )
    .await;
    event(
        &a,
        NOW - 8 * DAY,
        "reader",
        "issue",
        "c",
        "state",
        r#"{"state":"open"}"#,
    )
    .await;
    event(
        &a,
        NOW - 3 * DAY,
        "reader",
        "issue",
        "c",
        "state",
        r#"{"state":"closed"}"#,
    )
    .await;
    let d = a.actors.issues.dashboard(0).await.unwrap();
    let c = d.issues.iter().find(|i| i.id == "c").unwrap();
    assert_eq!((c.state, c.closed_ms), (State::Closed, Some(NOW - 3 * DAY)));
    assert_eq!((c.created_ms, c.repo.as_str()), (NOW - 10 * DAY, "/r"));
    let o = d.issues.iter().find(|i| i.id == "o").unwrap();
    assert_eq!((o.state, o.closed_ms), (State::Open, None));
}

#[tokio::test]
async fn issues_dashboard_priority_and_lane_come_back() {
    let (a, _dir) = setup().await;
    issue(&a, "p", "/r", "open", NOW).await;
    issue(&a, "q", "/r", "parked", NOW).await;
    sql(
        &a,
        "INSERT INTO lanes (id, path, name, position, created_ms) VALUES (7, '/r', 'Now', 0, 0)",
    )
    .await;
    sql(
        &a,
        "INSERT INTO issue_planning (issue_id, lane_id, priority) VALUES ('p', 7, 'urgent')",
    )
    .await;
    let d = a.actors.issues.dashboard(0).await.unwrap();
    let p = d.issues.iter().find(|i| i.id == "p").unwrap();
    assert_eq!(
        (p.priority, p.lane.as_str()),
        (Some(Priority::Urgent), "Now")
    );
    let q = d.issues.iter().find(|i| i.id == "q").unwrap();
    assert_eq!(
        (q.state, q.priority, q.lane.as_str()),
        (State::Parked, None, "")
    );
}

#[tokio::test]
async fn issues_dashboard_leaves_out_older_events_and_proposals() {
    let (a, _dir) = setup().await;
    issue(&a, "i", "/r", "open", NOW).await;
    sql(&a, "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
             VALUES ('draft', '/r', '', 'claude', 'Draft', 'x', 'drafted', 0, 0)").await;
    event(&a, NOW - 200 * DAY, "reader", "issue", "i", "created", "{}").await;
    event(
        &a,
        NOW - DAY,
        "reader",
        "issue",
        "i",
        "state",
        r#"{"state":"in_progress"}"#,
    )
    .await;
    event(&a, NOW - DAY, "reader", "goal", "g", "progress", "{}").await;
    let d = a.actors.issues.dashboard(NOW - 30 * DAY).await.unwrap();
    assert_eq!(d.events, [(NOW - DAY, "/r".to_owned())]);
    assert_eq!(d.issues.len(), 1, "a proposal is no issue yet");
}

#[tokio::test]
async fn issues_dashboard_recent_events_come_newest_first() {
    let (a, _dir) = setup().await;
    issue(&a, "i", "/r", "open", NOW).await;
    event(&a, NOW - 2 * DAY, "reader", "issue", "i", "created", "{}").await;
    event(&a, NOW - DAY, "s1", "issue", "i", "comment", "{}").await;
    let d = a.actors.issues.dashboard(0).await.unwrap();
    let got: Vec<_> = d
        .recent
        .iter()
        .map(|e| (e.at_ms, e.who.as_str(), e.action.as_str(), e.title.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (NOW - DAY, "s1", "comment", "Title i"),
            (NOW - 2 * DAY, "reader", "created", "Title i")
        ]
    );
}

/// A goal in `/r` set up at `created`, with `progress`.
async fn goal(a: &Anvil, id: &str, progress: &str, created: i64) {
    goal_in(a, id, "/r", progress, created).await
}

async fn goal_in(a: &Anvil, id: &str, cwd: &str, progress: &str, created: i64) {
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES (?, 'i', ?, ?, ?, 'claude', ?, ?, ?)",
    )
    .bind(id)
    .bind(id)
    .bind(format!("Goal {id}"))
    .bind(cwd)
    .bind(progress)
    .bind(created)
    .bind(created)
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

async fn group(a: &Anvil, goal: &str, n: i64, state: &str, session: &str, pr_url: &str) {
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state, session_id, pr_url) VALUES (?, ?, 'G', ?, ?, ?)",
    )
    .bind(goal)
    .bind(n)
    .bind(state)
    .bind(session)
    .bind(pr_url)
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

async fn step(a: &Anvil, goal: &str, id: &str, done: bool, replaced: bool) {
    sqlx::query(
        "INSERT INTO goal_steps (goal_id, group_n, id, text, done_ms, replaced_ms) VALUES (?, ?, ?, 'S', ?, ?)",
    )
    .bind(goal)
    .bind(id[..1].parse::<i64>().unwrap())
    .bind(id)
    .bind(done.then_some(NOW))
    .bind(replaced.then_some(NOW))
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn goals_dashboard_running_goals_show_n_of_m_steps_and_pr_ci() {
    use anvil_server::local::goals::dashboard::PrCi;
    let (a, _dir) = setup().await;
    goal(&a, "g", "ready", NOW).await;
    group(&a, "g", 1, "closed", "s1", "http://f/o/r/pulls/4").await;
    group(&a, "g", 2, "running", "s2", "").await;
    group(&a, "g", 3, "not_started", "", "").await;
    step(&a, "g", "2.1", true, false).await;
    step(&a, "g", "2.2", false, false).await;
    step(&a, "g", "2.3", true, true).await;
    step(&a, "g", "1.1", true, false).await;
    event(
        &a,
        NOW - 2,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"ci","result":"failed","pr":4}"#,
    )
    .await;
    event(
        &a,
        NOW - 1,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"rerun","result":"passed","pr":4}"#,
    )
    .await;
    goal(&a, "ended", "ended", NOW).await;
    group(&a, "ended", 1, "running", "", "").await;
    let d = a.actors.goals.dashboard(0).await.unwrap();
    assert_eq!(d.running.len(), 1, "an ended goal is not running");
    let g = &d.running[0];
    assert_eq!(
        (g.group_n, g.groups, g.steps_done, g.steps_total),
        (2, 3, 1, 2)
    );
    assert_eq!(
        (g.session_id.as_str(), g.pr_url.as_str(), g.pr_ci),
        ("s2", "http://f/o/r/pulls/4", PrCi::Passed)
    );
    assert_eq!((g.issue_id.as_str(), g.cwd.as_str()), ("i", "/r"));
}

#[tokio::test]
async fn closed_issue_goal_leaves_dashboard_and_now() {
    let (a, _dir) = setup().await;
    issue(&a, "i", "/r", "open", NOW).await;
    goal(&a, "g", "ready", NOW).await;
    group(&a, "g", 1, "not_started", "", "").await;
    let before = a.actors.goals.dashboard(0).await.unwrap();
    assert_eq!(before.running.len(), 1, "the ready goal is running");
    let cards = |v: &Value| v["now"].as_array().map_or(0, Vec::len);
    let before = stats(&a, "").await;
    assert_eq!(cards(&before), 1, "{before}");

    a.call(
        "IssueService/SetIssueState",
        json!({ "id": "i", "state": "closed", "evidenceKind": "note", "evidence": "Done." }),
    )
    .await;
    // The goals actor reconciles from the ledger watch: wait for the goal to be ended.
    let mut progress = String::new();
    for _ in 0..300 {
        progress = sqlx::query_scalar("SELECT progress FROM goals WHERE id = 'g'")
            .fetch_one(&a.actors.pool)
            .await
            .unwrap();
        if progress == "ended" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(progress, "ended");

    let d = a.actors.goals.dashboard(0).await.unwrap();
    assert!(d.running.is_empty(), "{:?}", d.running);
    let after = stats(&a, "").await;
    assert_eq!(cards(&after), 0, "{after}");
}

#[tokio::test]
async fn goals_dashboard_pairs_setup_with_pr_and_pr_with_merge() {
    use anvil_server::local::goals::dashboard::Merged;
    let (a, _dir) = setup().await;
    goal(&a, "g", "done", NOW - 5 * DAY).await;
    event(
        &a,
        NOW - 3 * DAY,
        "s1",
        "goal",
        "g",
        "pr",
        r#"{"group":1,"pr":4}"#,
    )
    .await;
    event(
        &a,
        NOW - DAY,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"merged","group":1,"pr":4}"#,
    )
    .await;
    let d = a.actors.goals.dashboard(0).await.unwrap();
    assert_eq!(d.to_pr, [("/r".to_owned(), NOW - 5 * DAY, NOW - 3 * DAY)]);
    assert_eq!(
        d.merged,
        [Merged {
            cwd: "/r".into(),
            number: 4,
            opened_ms: Some(NOW - 3 * DAY),
            at_ms: NOW - DAY
        }]
    );
}

#[tokio::test]
async fn goals_dashboard_a_failed_base_ci_reads_failed() {
    use anvil_server::local::goals::dashboard::MainCi;
    let (a, _dir) = setup().await;
    event(
        &a,
        NOW - 2,
        "reader",
        "ci",
        "/r",
        "base_ci",
        r#"{"cwd":"/r","sha":"a","state":"passed"}"#,
    )
    .await;
    event(
        &a,
        NOW - 1,
        "reader",
        "ci",
        "/r",
        "base_ci",
        r#"{"cwd":"/r","sha":"b","state":"failed"}"#,
    )
    .await;
    event(
        &a,
        NOW - 1,
        "reader",
        "ci",
        "/s",
        "base_ci",
        r#"{"cwd":"/s","sha":"c","state":"pending"}"#,
    )
    .await;
    let mut d = a.actors.goals.dashboard(0).await.unwrap();
    d.main_ci.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        d.main_ci,
        [
            ("/r".to_owned(), MainCi::Failed),
            ("/s".to_owned(), MainCi::Pending)
        ]
    );
}

#[tokio::test]
async fn goals_dashboard_event_rows_since_and_recent_newest_first() {
    let (a, _dir) = setup().await;
    goal(&a, "g", "ready", NOW).await;
    event(&a, NOW - 100 * DAY, "reader", "goal", "g", "progress", "{}").await;
    event(&a, NOW - 2 * DAY, "s1", "goal", "g", "step", "{}").await;
    event(
        &a,
        NOW - DAY,
        "reader",
        "ci",
        "/r",
        "base_ci",
        r#"{"cwd":"/r","state":"passed"}"#,
    )
    .await;
    event(
        &a,
        NOW,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"merged","pr":4}"#,
    )
    .await;
    event(
        &a,
        NOW - 3 * DAY,
        "s1",
        "goal",
        "g",
        "pr_closed",
        r#"{"group":1}"#,
    )
    .await;
    let d = a.actors.goals.dashboard(NOW - 30 * DAY).await.unwrap();
    let at: Vec<i64> = d.events.iter().map(|e| e.0).collect();
    assert_eq!(at, [NOW - 3 * DAY, NOW - 2 * DAY, NOW - DAY, NOW]);
    assert!(d.events.iter().all(|e| e.1 == "/r"));
    let got: Vec<_> = d
        .recent
        .iter()
        .map(|e| (e.who.as_str(), e.what.as_str(), e.pr))
        .collect();
    assert_eq!(
        got,
        [
            ("reader", "merged", true),
            ("s1", "step", false),
            ("s1", "closed", true),
            ("reader", "progress", false)
        ]
    );
}

async fn open_prs(a: &Anvil) -> Vec<anvil_server::review::queue::OpenPr> {
    let mut prs = a
        .actors
        .queue
        .send(anvil_server::review::queue::OpenPrs)
        .await
        .unwrap();
    prs.sort_by_key(|p| p.number);
    prs
}

#[tokio::test]
async fn queue_open_prs_holds_every_open_pr_muted_included_with_review_waits() {
    let (forge_url, _forge) = crate::overview::forge_with_lanes().await;
    let (a, _dir) = setup().await;
    a.sign_in(&forge_url).await;
    let u = |n: u64| format!("{forge_url}/o/r/pulls/{n}");
    a.snapshot(|s| idle(s) && rows(s).len() == 4).await;
    a.call(
        "QueueService/SetMuted",
        serde_json::json!({"urls": [u(2)], "muted": true}),
    )
    .await;
    a.snapshot(|s| rows(s).len() == 3).await;
    let prs = open_prs(&a).await;
    let got: Vec<_> = prs
        .iter()
        .map(|p| (p.number, p.repo.as_str(), p.local, p.review_waits))
        .collect();
    assert_eq!(
        got,
        [
            (1, "o/r", false, true),
            (2, "o/r", false, false),
            (3, "o/r", false, false),
            (4, "o/r", false, false)
        ]
    );
    assert!(prs.iter().all(|p| p.created_ms > 0));
}

#[tokio::test]
async fn queue_open_prs_names_a_local_prs_repository_by_its_folder() {
    let (a, dir) = setup().await;
    let repo = crate::local_prs::repo(dir.path());
    let path = repo.display().to_string();
    a.call(
        "LocalService/CreateLocalPr",
        serde_json::json!({"path": path, "head": "feature", "base": "main", "title": "Feature", "body": ""}),
    )
    .await;
    let url = format!("local:{path}#1");
    a.snapshot(|s| rows(s).contains(&url)).await;
    let got: Vec<_> = open_prs(&a)
        .await
        .into_iter()
        .map(|p| (p.url, p.repo, p.number, p.local))
        .collect();
    assert_eq!(got, [(url, path, 1, true)]);
}

// The dashboard, through OverviewService/WatchStats.

use serde_json::{Value, json};

/// Two added repositories, `r` and `s`, each a real Git repository (main and feature).
async fn two_repos(a: &Anvil, dir: &std::path::Path) -> (String, String) {
    let mut out = vec![];
    for name in ["r", "s"] {
        let at = dir.join(name);
        std::fs::create_dir(&at).unwrap();
        let repo = crate::local_prs::repo(&at);
        let v = a
            .call(
                "LocalService/AddRepo",
                json!({ "path": repo.display().to_string() }),
            )
            .await;
        out.push(v["path"].as_str().unwrap().to_owned());
    }
    (out.remove(0), out.remove(0))
}

/// The first dashboard the stream sends for `repo` ("" for all), at UTC.
async fn stats(a: &Anvil, repo: &str) -> Value {
    stats_at(&a.base, repo).await
}

pub async fn stats_at(base: &str, repo: &str) -> Value {
    let mut rx = stream(
        base,
        "OverviewService/WatchStats",
        json!({ "repo": repo, "utcOffsetMinutes": 0 }),
    )
    .await;
    let v = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
        .await
        .expect("no dashboard")
        .unwrap();
    assert!(v.get("error").is_none(), "{v}");
    v
}

/// A number, 0 when proto3 JSON left it out; 64-bit ones come as strings.
fn n(v: &Value) -> i64 {
    match v {
        Value::String(s) => s.parse().unwrap(),
        v => v.as_i64().unwrap_or(0),
    }
}

fn tiles(v: &Value) -> [i64; 6] {
    let t = &v["tiles"];
    [
        "open",
        "inProgress",
        "queued",
        "parked",
        "needsYou",
        "prsOpen",
    ]
    .map(|k| n(&t[k]))
}

/// A ready bug queued in its repository.
async fn queued(a: &Anvil, id: &str, repo: &str) {
    issue(a, id, repo, "open", NOW).await;
    sqlx::query("UPDATE issues SET ready = 1, type = 'bug' WHERE id = ?")
        .bind(id)
        .execute(&a.actors.pool)
        .await
        .unwrap();
    a.call(
        "WorkService/AddWork",
        json!({ "issueId": id, "oneShot": true }),
    )
    .await;
}

async fn local_pr(a: &Anvil, repo: &str) {
    a.call(
        "LocalService/CreateLocalPr",
        json!({"path": repo, "head": "feature", "base": "main", "title": "Feature", "body": ""}),
    )
    .await;
}

#[tokio::test]
async fn dashboard_tiles_count_for_one_repository_and_for_all() {
    let (a, dir) = setup().await;
    let (r, s) = two_repos(&a, dir.path()).await;
    issue(&a, "a", &r, "open", NOW).await;
    issue(&a, "b", &r, "in_progress", NOW).await;
    issue(&a, "c", &r, "parked", NOW).await;
    queued(&a, "q", &r).await;
    issue(&a, "d", &s, "open", NOW).await;
    issue(&a, "e", &s, "closed", NOW).await;
    local_pr(&a, &r).await;
    let to = json!({ "cwd": r, "sha": "b", "state": "failed" }).to_string();
    event(&a, NOW, "reader", "ci", &r, "base_ci", &to).await;
    let question = anvil_server::local::inbox::Message {
        actor: anvil_server::local::ledger::Actor::Session("s1".into()),
        body: "Which one?".into(),
        tags: vec![],
        questions: vec![],
        info: false,
    };
    a.actors
        .inbox
        .start_thread(&r, "A question", question)
        .await
        .unwrap();

    let one = stats(&a, &r).await;
    assert_eq!(tiles(&one), [2, 1, 1, 1, 1, 1], "{}", one["tiles"]);
    assert_eq!(
        one["tiles"]["mainCi"],
        json!([{ "repo": r, "state": "MAIN_CI_STATE_FAILED" }])
    );
    let other = stats(&a, &s).await;
    assert_eq!(tiles(&other), [1, 0, 0, 0, 0, 0], "{}", other["tiles"]);
    assert_eq!(
        other["tiles"]["mainCi"],
        json!([{ "repo": s, "state": "MAIN_CI_STATE_NONE" }])
    );
    let all = stats(&a, "").await;
    assert_eq!(tiles(&all), [3, 1, 1, 1, 1, 1], "{}", all["tiles"]);
    assert_eq!(all["tiles"]["mainCi"].as_array().unwrap().len(), 2);
    let names: Vec<_> = all["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].clone())
        .collect();
    assert_eq!(
        names,
        [json!("repo"), json!("repo")],
        "each repository by its folder"
    );
}

#[tokio::test]
async fn dashboard_throughput_weeks_and_pulse_days_from_seeded_events() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    // NOW is Wednesday 2026-11-18; its week starts Monday 2026-11-16.
    issue(&a, "now", &r, "closed", NOW).await;
    issue(&a, "last", &r, "open", NOW - 7 * DAY).await;
    issue(&a, "old", &r, "open", NOW - 400 * DAY).await;
    let closed = r#"{"state":"closed"}"#;
    event(&a, NOW, "reader", "issue", "now", "state", closed).await;
    event(&a, NOW, "reader", "issue", "last", "comment", "{}").await;
    event(&a, NOW - DAY, "reader", "issue", "last", "comment", "{}").await;
    event(
        &a,
        NOW - 400 * DAY,
        "reader",
        "issue",
        "old",
        "created",
        "{}",
    )
    .await;
    // One PR merged last week, recorded both as a goal's PR and as a Local PR: counted once.
    goal_in(&a, "g", &r, "done", NOW - 10 * DAY).await;
    event(
        &a,
        NOW - 8 * DAY,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"merged","pr":7}"#,
    )
    .await;
    sqlx::query(
        "INSERT INTO local_prs (repo_path, number, head, base, title, state, merged_ms, created_ms, updated_ms) \
         VALUES (?, 7, 'h', 'main', 'T', 'merged', ?, ?, ?)",
    )
    .bind(&r)
    .bind(NOW - 8 * DAY)
    .bind(NOW - 9 * DAY)
    .bind(NOW - 8 * DAY)
    .execute(&a.actors.pool)
    .await
    .unwrap();

    let v = stats(&a, &r).await;
    let weeks = v["throughput"].as_array().unwrap();
    assert_eq!(weeks.len(), 12);
    let monday = (NOW / DAY - 2) * DAY;
    assert_eq!(n(&weeks[11]["weekStartMs"]), monday);
    assert_eq!(n(&weeks[0]["weekStartMs"]), monday - 11 * 7 * DAY);
    let week = |w: &Value| [n(&w["created"]), n(&w["closed"]), n(&w["merged"])];
    assert_eq!(week(&weeks[11]), [1, 1, 0]);
    assert_eq!(week(&weeks[10]), [1, 0, 1]);
    assert!(
        weeks[..10].iter().all(|w| week(w) == [0, 0, 0]),
        "{weeks:?}"
    );

    let pulse = &v["pulse"];
    let days: Vec<i64> = pulse["days"].as_array().unwrap().iter().map(n).collect();
    assert_eq!(days.len(), 371);
    assert_eq!((days[370], days[369], days[362]), (2, 1, 1));
    assert_eq!((n(&pulse["total"]), n(&pulse["activeDays"])), (4, 3));
    assert_eq!(n(&pulse["firstDayMs"]), (NOW / DAY - 370) * DAY);

    // The daily view: the last 28 days, today last. Today: "now" created and closed; 7 days ago: "last" created;
    // 8 days ago: the PR merged.
    let tp_days = v["throughputDays"].as_array().unwrap();
    assert_eq!(tp_days.len(), 28);
    assert_eq!(n(&tp_days[27]["dayStartMs"]), (NOW / DAY) * DAY);
    assert_eq!(week(&tp_days[27]), [1, 1, 0]);
    assert_eq!(week(&tp_days[20]), [1, 0, 0]);
    assert_eq!(week(&tp_days[19]), [0, 0, 1]);
    assert_eq!(
        tp_days
            .iter()
            .map(|d| week(d).iter().sum::<i64>())
            .sum::<i64>(),
        4
    );
}

#[tokio::test]
async fn dashboard_speed_takes_each_median_over_30_days() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    let closed = r#"{"state":"closed"}"#;
    for (id, took, at) in [("x", 1, 1), ("y", 3, 2), ("z", 5, 3), ("old", 1, 40)] {
        issue(&a, id, &r, "closed", NOW - (at + took) * DAY).await;
        event(&a, NOW - at * DAY, "reader", "issue", id, "state", closed).await;
    }
    sqlx::query(
        "INSERT INTO local_prs (repo_path, number, head, base, title, state, merged_ms, created_ms, updated_ms) \
         VALUES (?, 3, 'h', 'main', 'T', 'merged', ?, ?, ?)",
    )
    .bind(&r)
    .bind(NOW - DAY)
    .bind(NOW - DAY - 2 * 3600 * 1000)
    .bind(NOW)
    .execute(&a.actors.pool)
    .await
    .unwrap();
    goal_in(&a, "g", &r, "ready", NOW - 5 * DAY).await;
    event(
        &a,
        NOW - 3 * DAY,
        "s1",
        "goal",
        "g",
        "pr",
        r#"{"group":1,"pr":4}"#,
    )
    .await;

    let v = stats(&a, &r).await;
    let speed = &v["speed"];
    assert_eq!(n(&speed["issue"]["medianMs"]), 3 * DAY);
    assert_eq!(n(&speed["issue"]["count"]), 3);
    assert_eq!(n(&speed["pr"]["medianMs"]), 2 * 3600 * 1000);
    assert_eq!(n(&speed["goal"]["medianMs"]), 2 * DAY);
    let points: Vec<i64> = speed["issue"]["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(n)
        .collect();
    assert_eq!(points.len(), 30);
    assert_eq!(
        (points[28], points[27], points[26]),
        (DAY, 3 * DAY, 5 * DAY)
    );
}

#[tokio::test]
async fn dashboard_priorities_leave_out_queued_issues() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    issue(&a, "u", &r, "open", NOW - 1).await;
    issue(&a, "h", &r, "open", NOW).await;
    issue(&a, "m", &r, "open", NOW).await;
    queued(&a, "uq", &r).await;
    for (id, p) in [
        ("u", "urgent"),
        ("h", "high"),
        ("m", "medium"),
        ("uq", "urgent"),
    ] {
        sqlx::query("INSERT INTO issue_planning (issue_id, priority) VALUES (?, ?)")
            .bind(id)
            .bind(p)
            .execute(&a.actors.pool)
            .await
            .unwrap();
    }
    let v = stats(&a, &r).await;
    let got: Vec<_> = v["priorities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["id"].as_str().unwrap(), i["priority"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("u", "DASHBOARD_PRIORITY_URGENT"),
            ("h", "DASHBOARD_PRIORITY_HIGH")
        ]
    );
}

#[tokio::test]
async fn dashboard_next_shows_three_queued_items_and_the_open_pr_count() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    for id in ["q1", "q2", "q3", "q4"] {
        queued(&a, id, &r).await;
    }
    let v = stats(&a, &r).await;
    let next = v["next"].as_array().unwrap();
    assert_eq!(next.len(), 1, "{next:?}");
    let ids: Vec<_> = next[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["issueId"].clone())
        .collect();
    assert_eq!(ids, [json!("q1"), json!("q2"), json!("q3")]);
    assert_eq!((n(&next[0]["openPrs"]), n(&next[0]["prLimit"])), (0, 3));
    assert_eq!(n(&v["tiles"]["queued"]), 4);
}

#[tokio::test]
async fn dashboard_main_ci_reads_red_after_a_failed_base_ci() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    let ci = |state: &str| json!({ "cwd": r, "sha": "s", "state": state }).to_string();
    event(&a, NOW - 1, "reader", "ci", &r, "base_ci", &ci("passed")).await;
    assert_eq!(
        stats(&a, &r).await["tiles"]["mainCi"][0]["state"],
        "MAIN_CI_STATE_PASSED"
    );
    event(&a, NOW, "reader", "ci", &r, "base_ci", &ci("failed")).await;
    assert_eq!(
        stats(&a, &r).await["tiles"]["mainCi"][0]["state"],
        "MAIN_CI_STATE_FAILED"
    );
}

#[tokio::test]
async fn dashboard_with_no_forge_and_no_model_has_every_section_and_counts_local_prs() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    issue(&a, "i", &r, "open", NOW).await;
    event(&a, NOW, "reader", "issue", "i", "created", "{}").await;
    local_pr(&a, &r).await;
    let v = stats(&a, "").await;
    assert_eq!(n(&v["tiles"]["prsOpen"]), 1, "{}", v["tiles"]);
    assert_eq!(n(&v["tiles"]["sessionLimit"]), 0, "no limit");
    assert_eq!(v["throughput"].as_array().unwrap().len(), 12);
    assert_eq!(v["pulse"]["days"].as_array().unwrap().len(), 371);
    for s in ["issue", "pr", "goal"] {
        assert_eq!(v["speed"][s]["points"].as_array().unwrap().len(), 30, "{s}");
    }
    assert_eq!(v["breakdownState"].as_array().unwrap().len(), 3);
    assert_eq!(v["breakdownLane"], json!([{ "count": 1 }]));
    assert_eq!(v["recentIssues"][0]["id"], "i");
    assert_eq!(v["activity"][0]["subject"], "DASHBOARD_SUBJECT_ISSUE");
    assert_eq!(v["repositories"].as_array().unwrap().len(), 2);
}

/// Every milestone's numbers count only its own issues, parked ones left out, soonest due first; a finished one is left
/// out, an empty one only when a repository is asked. The day edges are the reader's.
#[tokio::test]
async fn dashboard_milestones() {
    let (a, dir) = setup().await;
    let (r, s) = two_repos(&a, dir.path()).await;
    // NOW is 2026-11-18, 11:06 UTC.
    sql(
        &a,
        "INSERT INTO milestones (id, name, position, due, created_ms) VALUES \
         (1, 'Undated', 0, NULL, 0), (2, 'Later', 1, '2026-12-31', 0), (3, 'Soon', 2, '2026-11-20', 0), \
         (4, 'Empty', 3, '2026-12-01', 0), (5, 'Finished', 4, '2026-11-01', 0)",
    )
    .await;
    let closed = r#"{"state":"closed"}"#;
    // (issue, repository, state, milestone (0: none), days since it closed)
    for (id, repo, state, m, at) in [
        ("u1", &r, "closed", 1, 1),
        ("u2", &r, "open", 1, 0),
        ("l1", &r, "closed", 2, 27),
        ("l2", &s, "in_progress", 2, 0),
        ("l3", &s, "parked", 2, 0),
        ("s1", &r, "closed", 3, 28),
        ("s2", &r, "open", 3, 0),
        ("f1", &r, "closed", 5, 2),
        ("f2", &r, "parked", 5, 0),
        ("n1", &r, "open", 0, 0),
        ("n2", &s, "in_progress", 0, 0),
        ("n3", &r, "parked", 0, 0),
    ] {
        issue(&a, id, repo, state, NOW - 40 * DAY).await;
        if state == "closed" {
            event(
                &a,
                NOW - 40 * DAY,
                "reader",
                "issue",
                id,
                "state",
                r#"{"state":"open"}"#,
            )
            .await;
            event(&a, NOW - at * DAY, "reader", "issue", id, "state", closed).await;
        }
        if m != 0 {
            sql(
                &a,
                &format!(
                    "INSERT INTO issue_planning (issue_id, milestone_id) VALUES ('{id}', {m})"
                ),
            )
            .await;
        }
    }
    // name, done, total, in progress, forecast, days late, finish.
    type Row = (String, [i64; 3], String, i64, String);
    let rows = |v: &Value| -> Vec<Row> {
        let all = v["milestones"].as_array().cloned().unwrap_or_default();
        all.iter()
            .map(|m| {
                let text = |k: &str| m[k].as_str().unwrap_or_default().to_owned();
                (
                    text("name"),
                    ["done", "total", "inProgress"].map(|k| n(&m[k])),
                    text("forecast").replace("DASHBOARD_FORECAST_", ""),
                    n(&m["lateDays"]),
                    text("finish"),
                )
            })
            .collect()
    };
    let row = |name: &str, counts: [i64; 3], forecast: &str, late: i64, finish: &str| -> Row {
        (name.into(), counts, forecast.into(), late, finish.into())
    };
    let all = stats(&a, "").await;
    assert_eq!(
        rows(&all),
        [
            // Closed 28 days ago: out of the pace.
            row("Soon", [1, 2, 0], "NO_PACE", 0, ""),
            row("Empty", [0, 0, 0], "NO_PACE", 0, ""),
            // One closed 27 days ago, one left: 28 days from today, 2026-12-16.
            row("Later", [1, 2, 1], "ON_TRACK", 0, ""),
            row("Undated", [1, 2, 0], "FINISH", 0, "2026-12-16"),
        ]
    );
    assert_eq!(n(&all["noMilestone"]), 2, "parked left out");
    let slice = |v: &Value| (v["label"].as_str().unwrap_or("").to_owned(), n(&v["count"]));
    let slices: Vec<_> = all["breakdownMilestone"]
        .as_array()
        .unwrap()
        .iter()
        .map(slice)
        .collect();
    let want = [
        ("", 3),
        ("Later", 2),
        ("Finished", 1),
        ("Soon", 1),
        ("Undated", 1),
    ];
    assert_eq!(slices, want.map(|(l, c)| (l.to_owned(), c)));
    let burnup = all["milestones"][2]["burnup"].as_array().unwrap();
    assert_eq!(burnup.len(), 84);
    let day = |back: usize| {
        let d = &burnup[83 - back];
        [n(&d["scope"]), n(&d["done"])]
    };
    assert_eq!([day(0), day(27), day(28)], [[2, 1], [2, 1], [2, 0]]);

    // One repository: only its issues, and no milestone without one. Later has only its closed issue here.
    let one = stats(&a, &r).await;
    assert_eq!(
        rows(&one),
        [
            row("Soon", [1, 2, 0], "NO_PACE", 0, ""),
            row("Undated", [1, 2, 0], "FINISH", 0, "2026-12-16"),
        ]
    );
    assert_eq!(n(&one["noMilestone"]), 1);
    let other = stats(&a, &s).await;
    assert_eq!(rows(&other), [row("Later", [0, 1, 1], "NO_PACE", 0, "")]);

    // 14 hours east it is already 2026-11-19: the finish is a day later, past a due day of 2026-12-16.
    sql(&a, "UPDATE milestones SET due = '2026-12-16' WHERE id = 2").await;
    assert_eq!(
        rows(&stats(&a, "").await)[2],
        row("Later", [1, 2, 1], "ON_TRACK", 0, "")
    );
    let mut rx = stream(
        &a.base,
        "OverviewService/WatchStats",
        json!({ "repo": "", "utcOffsetMinutes": 14 * 60 }),
    )
    .await;
    let east = rx.recv().await.unwrap();
    assert_eq!(rows(&east)[2], row("Later", [1, 2, 1], "LATE", 1, ""));
    assert_eq!(rows(&east)[3].4, "2026-12-17");
}

// Pushed as the owners change, a burst coalesced into one update.

fn system_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Reads `rx` until a dashboard satisfies `ok`: it, and how many came.
async fn until(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>,
    ok: impl Fn(&Value) -> bool,
) -> (Value, usize) {
    let mut seen = 0;
    let wait = async {
        while let Some(v) = rx.recv().await {
            seen += 1;
            if ok(&v) {
                return v;
            }
        }
        Value::Null
    };
    let v = tokio::time::timeout(std::time::Duration::from_secs(10), wait)
        .await
        .expect("no matching dashboard");
    (v, seen)
}

async fn watch(a: &Anvil, repo: &str) -> tokio::sync::mpsc::UnboundedReceiver<Value> {
    stream(
        &a.base,
        "OverviewService/WatchStats",
        json!({ "repo": repo, "utcOffsetMinutes": 0 }),
    )
    .await
}

async fn create_issue(base: String, cwd: String, title: String) {
    let (status, v) = call(
        &base,
        "IssueService/CreateIssue",
        json!({ "cwd": cwd, "type": "work", "title": title, "body": "B." }),
    )
    .await;
    assert_eq!(status, 200, "{v}");
}

#[tokio::test]
async fn push_creating_an_issue_moves_open() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    let mut rx = watch(&a, &r).await;
    until(&mut rx, |v| n(&v["tiles"]["open"]) == 0).await;
    create_issue(a.base.clone(), r.clone(), "New".into()).await;
    until(&mut rx, |v| n(&v["tiles"]["open"]) == 1).await;
}

#[tokio::test]
async fn push_adding_or_removing_a_repository_moves_the_list() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    let mut rx = watch(&a, "").await;
    let count = |v: &Value| v["repositories"].as_array().map_or(0, Vec::len);
    until(&mut rx, |v| count(v) == 2).await;
    for (method, want) in [
        ("LocalService/RemoveRepo", 1),
        ("LocalService/AddRepo", 2),
        ("LocalService/RemoveRepo", 1),
        ("LocalService/AddRepo", 2),
    ] {
        a.call(method, json!({ "path": r })).await;
        let seen = until(&mut rx, |v| count(v) == want);
        tokio::time::timeout(std::time::Duration::from_millis(1500), seen)
            .await
            .unwrap_or_else(|_| panic!("{method} sent no update of its own"));
    }
}

#[tokio::test]
async fn push_merging_a_local_pr_moves_the_merged_count() {
    let dir = tempfile::tempdir().unwrap();
    // Local PRs record their merge on the system clock.
    let (now, _) = clock(system_ms());
    let a = anvil(&dir.path().join("a.db"), now).await;
    let (r, _) = two_repos(&a, dir.path()).await;
    local_pr(&a, &r).await;
    let merged = |v: &Value| {
        v["throughput"]
            .as_array()
            .map_or(0, |w| w.iter().map(|w| n(&w["merged"])).sum::<i64>())
    };
    let mut rx = watch(&a, &r).await;
    until(&mut rx, |v| {
        n(&v["tiles"]["prsOpen"]) == 1 && merged(v) == 0
    })
    .await;
    let pr = json!({"local": {"path": r}, "index": 1});
    let head = crate::local_prs::git(std::path::Path::new(&r), &["rev-parse", "feature"]);
    a.call(
        "PrService/SubmitReview",
        json!({"pr": pr, "event": "approve", "body": "", "headSha": head}),
    )
    .await;
    a.call(
        "PrService/RunPrAction",
        json!({"pr": pr, "kind": "merge", "headSha": head, "method": "squash"}),
    )
    .await;
    until(&mut rx, |v| {
        merged(v) == 1 && n(&v["tiles"]["prsOpen"]) == 0
    })
    .await;
}

#[tokio::test]
async fn push_a_burst_of_ten_changes_sends_fewer_than_ten_updates_and_the_last_shows_all() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    let mut rx = watch(&a, &r).await;
    until(&mut rx, |v| n(&v["tiles"]["open"]) == 0).await;
    let burst = (0..10).map(|i| create_issue(a.base.clone(), r.clone(), format!("Issue {i}")));
    futures::future::join_all(burst).await;
    let (_, updates) = until(&mut rx, |v| n(&v["tiles"]["open"]) == 10).await;
    assert!(updates < 10, "{updates} updates for a burst of ten");
}

/// Reads `rx` until nothing came for 5 s: over two of the Goals server's 2 s ticks.
async fn quiet(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>, what: &str) {
    let settled = async {
        while let Ok(got) = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await
        {
            got.expect("the stream ended");
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), settled)
        .await
        .unwrap_or_else(|_| panic!("{what} is sent again while nothing changes"));
}

#[tokio::test]
async fn push_nothing_while_nothing_changes() {
    let (a, dir) = setup().await;
    let (r, _) = two_repos(&a, dir.path()).await;
    queued(&a, "i1", &r).await;
    let mut numbers = watch(&a, "").await;
    let mut work = stream(&a.base, "WorkService/WatchWork", json!({})).await;
    tokio::join!(
        quiet(&mut numbers, "the dashboard"),
        quiet(&mut work, "the work list")
    );
    // A change still arrives on both.
    a.call("WorkService/RemoveWork", json!({ "issueId": "i1" }))
        .await;
    until(&mut numbers, |v| n(&v["tiles"]["queued"]) == 0).await;
    until(&mut work, |v| !v.to_string().contains("\"i1\"")).await;
}

#[tokio::test]
async fn push_a_new_local_day_moves_today() {
    const HOUR: i64 = 60 * 60 * 1000;
    let dir = tempfile::tempdir().unwrap();
    // 8 s before midnight an hour east of UTC.
    let midnight = (NOW / DAY + 1) * DAY - HOUR;
    let (now, at) = clock(midnight - 8_000);
    let a = anvil(&dir.path().join("a.db"), now).await;
    let mut rx = stream(
        &a.base,
        "OverviewService/WatchStats",
        json!({ "repo": "", "utcOffsetMinutes": 60 }),
    )
    .await;
    let first_day = |v: &Value| n(&v["pulse"]["firstDayMs"]);
    let before = first_day(&rx.recv().await.unwrap());
    quiet(&mut rx, "the dashboard").await;
    at.store(midnight, std::sync::atomic::Ordering::SeqCst);
    until(&mut rx, |v| first_day(v) == before + DAY).await;
}

#[tokio::test]
async fn goals_dashboard_pairs_each_merge_with_its_own_prs_opening() {
    use anvil_server::local::goals::dashboard::Merged;
    let (a, _dir) = setup().await;
    goal(&a, "g", "ready", NOW - 6 * DAY).await;
    event(
        &a,
        NOW - 5 * DAY,
        "s1",
        "goal",
        "g",
        "pr",
        r#"{"group":1,"pr":4}"#,
    )
    .await;
    event(
        &a,
        NOW - 3 * DAY,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"merged","group":1,"pr":4}"#,
    )
    .await;
    event(
        &a,
        NOW - 2 * DAY,
        "s2",
        "goal",
        "g",
        "pr",
        r#"{"group":2,"pr":9}"#,
    )
    .await;
    event(
        &a,
        NOW - DAY,
        "reader",
        "goal",
        "g",
        "pr_event",
        r#"{"kind":"merged","group":2,"pr":9}"#,
    )
    .await;
    let mut d = a.actors.goals.dashboard(0).await.unwrap();
    d.merged.sort_by_key(|m| m.number);
    let merged = |number, opened, at| Merged {
        cwd: "/r".into(),
        number,
        opened_ms: Some(opened),
        at_ms: at,
    };
    assert_eq!(
        d.merged,
        [
            merged(4, NOW - 5 * DAY, NOW - 3 * DAY),
            merged(9, NOW - 2 * DAY, NOW - DAY)
        ]
    );
    assert_eq!(
        d.to_pr,
        [("/r".to_owned(), NOW - 6 * DAY, NOW - 5 * DAY)],
        "setup to its first PR"
    );
}

#[tokio::test]
async fn dashboard_needs_you_counts_a_waiting_proposal_in_its_repository() {
    let (a, dir) = setup().await;
    let (r, s) = two_repos(&a, dir.path()).await;
    let p = a
        .actors
        .issues
        .propose("s1", "claude", &r, "Proposed", "Why.")
        .await
        .unwrap();
    let issues = a.actors.issues.clone();
    tokio::spawn(async move { issues.put(p).await });
    let mut rx = watch(&a, "").await;
    until(&mut rx, |v| n(&v["tiles"]["needsYou"]) == 1).await;
    assert_eq!(n(&stats(&a, &r).await["tiles"]["needsYou"]), 1);
    assert_eq!(n(&stats(&a, &s).await["tiles"]["needsYou"]), 0);
}

/// The Overview's burnup (goal "Overview becomes a dashboard", fact 14): 84 days of the filtered issues' scope and
/// done, today last, built from their state events as the lane page's burnup is.
#[tokio::test]
async fn dashboard_burnup_counts_scope_and_done_per_local_day_for_the_filtered_issues() {
    let (a, dir) = setup().await;
    let (r, s) = two_repos(&a, dir.path()).await;
    let open = r#"{"state":"open"}"#;
    issue(&a, "a", &r, "open", NOW - 10 * DAY).await;
    event(&a, NOW - 10 * DAY, "reader", "issue", "a", "created", open).await;
    issue(&a, "b", &r, "closed", NOW - 5 * DAY).await;
    event(&a, NOW - 5 * DAY, "reader", "issue", "b", "created", open).await;
    event(
        &a,
        NOW - 2 * DAY,
        "reader",
        "issue",
        "b",
        "state",
        r#"{"state":"closed"}"#,
    )
    .await;
    // Last parked: out of scope.
    issue(&a, "p", &r, "parked", NOW - 8 * DAY).await;
    event(&a, NOW - 8 * DAY, "reader", "issue", "p", "created", open).await;
    event(
        &a,
        NOW - 4 * DAY,
        "reader",
        "issue",
        "p",
        "state",
        r#"{"state":"parked"}"#,
    )
    .await;
    // No event (older than the ledger): counted from its creation in its state.
    issue(&a, "old", &r, "open", NOW - 100 * DAY).await;
    issue(&a, "x", &s, "open", NOW - DAY).await;
    event(&a, NOW - DAY, "reader", "issue", "x", "created", open).await;

    let v = stats(&a, &r).await;
    let days = v["burnup"].as_array().unwrap();
    assert_eq!(days.len(), 84);
    let day = |back: usize| {
        let d = &days[days.len() - 1 - back];
        [n(&d["dayMs"]), n(&d["scope"]), n(&d["done"])]
    };
    let today = (NOW / DAY) * DAY;
    assert_eq!(day(0), [today, 3, 1]);
    assert_eq!(day(3), [today - 3 * DAY, 3, 0]);
    assert_eq!(day(6), [today - 6 * DAY, 2, 0]);
    assert_eq!(day(83), [today - 83 * DAY, 1, 0]);

    let all = stats(&a, "").await;
    let last = all["burnup"].as_array().unwrap().last().unwrap().clone();
    assert_eq!([n(&last["scope"]), n(&last["done"])], [4, 1]);
}
