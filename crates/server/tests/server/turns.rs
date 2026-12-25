//! Group reviews and plan councils take turns per CLI and model, across repositories (ANVIL-392): "Calls at once per
//! model" of them run, the others wait in the order they were asked for.

use crate::goals::{GROUPS, group_one_done};
use crate::support;
use anvil_server::local::terminals::Input;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use support::goals::*;
use support::stream;

/// Group 1 built in the repository `dir`, ready for finish_group: its goal and work session.
pub(crate) async fn built(a: &Anvil, dir: &Path) -> (String, String) {
    let issue = issue(a, true).await;
    sqlx::query("UPDATE issues SET cwd = ? WHERE id = ?")
        .bind(dir.to_string_lossy().as_ref())
        .bind(&issue)
        .execute(&a.pool().await)
        .await
        .unwrap();
    committed(a, &issue).await;
    let (goal, setup) = start_setup(a, &issue).await;
    through_plan_with(a, &setup, "DECISION_APPROVE", GROUPS).await;
    set_aside(a, &setup).await;
    let session = crate::goals::start_group(a, &goal, 1).await;
    group_one_done(a, &goal, &session, "a\n").await;
    (goal, session)
}

fn finish(a: &Anvil, (goal, session): (String, String)) -> Finishing {
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    (goal, session, call)
}

/// The goal's one review session as the pages see it, once `ok` holds.
pub(crate) async fn review_until(a: &Anvil, goal: &str, ok: impl Fn(&Value) -> bool) -> Value {
    until(a, goal, "review", ok).await
}

/// The goal's session of `purpose` as the pages see it, once `ok` holds.
async fn until(a: &Anvil, goal: &str, purpose: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let mut rx = stream(&a.base, "TerminalService/WatchTerminals", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            let found = m["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["purpose"] == purpose && s["goalId"] == goal && ok(s));
            if let Some(s) = found {
                return s.clone();
            }
        }
        panic!("the terminals stream ended");
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .unwrap_or_else(|_| panic!("the goal's {purpose} never got there"))
}

pub(crate) fn id(session: &Value) -> String {
    session["id"].as_str().unwrap().to_owned()
}

fn waits(s: &Value) -> bool {
    s["state"] == "waiting"
}

pub(crate) fn runs(s: &Value) -> bool {
    s["state"] == "running" && s["running"] == true
}

async fn calls_at_once(a: &Anvil, n: u32) {
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "modelCalls": { "atOnce": n } } }),
    )
    .await;
}

/// Longer than a round of the terminals actor (2 s), so a session it would start has started.
async fn a_round() {
    tokio::time::sleep(Duration::from_millis(4500)).await;
}

/// A goal, its work session and its open finish_group call.
type Finishing = (String, String, tokio::task::JoinHandle<String>);

/// Two goals in two repositories, both finishing with a silent reviewer: the first's review runs, then the second's is
/// asked for. Both are built before either finishes: a plan council would wait behind the first's review.
async fn two(a: &Anvil, dirs: &(tempfile::TempDir, tempfile::TempDir)) -> (Finishing, Finishing) {
    a.review_reply(SILENT);
    let (first, second) = (built(a, dirs.0.path()).await, built(a, dirs.1.path()).await);
    let first = finish(a, first);
    review_until(a, &first.0, runs).await;
    let second = finish(a, second);
    (first, second)
}

fn dirs() -> (tempfile::TempDir, tempfile::TempDir) {
    (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
}

#[tokio::test]
async fn the_second_review_waits_its_turn_and_starts_when_the_first_ends() {
    let (a, dirs) = (setup().await, dirs());
    let ((first, _, first_call), (second, work, second_call)) = two(&a, &dirs).await;
    let waiting = review_until(&a, &second, waits).await;
    let repo = dirs.0.path().file_name().unwrap().to_string_lossy();
    assert_eq!(
        waiting["waitsFor"],
        format!("a review in {repo} uses this model"),
        "{waiting}"
    );
    assert!(waiting["running"].is_null(), "no process: {waiting}");
    assert!(waiting["endedAt"].is_null(), "it hasn't ended: {waiting}");
    a_round().await;
    review_until(&a, &second, waits).await;
    assert!(!second_call.is_finished(), "finish_group waits with it");
    let says = format!("Waiting: a review in {repo} uses this model");
    let status = a
        .tool(&work, "goal_status", json!({ "goal": second }))
        .await
        .unwrap();
    assert!(status.contains(&says), "{status}");
    // A message ends the call, not the wait.
    a.ok(
        "InboxService/StartThread",
        json!({
            "repo": dirs.1.path().canonicalize().unwrap(),
            "subject": "A note",
            "body": "Read this.",
            "tags": [work],
        }),
    )
    .await;
    let r = second_call.await.unwrap();
    assert!(
        r.contains("returned early") && r.contains(&format!("has not started ({says})")),
        "{r}"
    );
    let second_call = a.tool(&work, "finish_group", json!({ "notes": "" }));

    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    let started = review_until(&a, &second, runs).await;
    assert_eq!(id(&started), id(&waiting), "the one that waited");
    assert!(started["waitsFor"].is_null(), "{started}");
    // The first one ended seconds after its report, so its answer arrived.
    let ran_on: i64 = sqlx::query_scalar(
        "SELECT t.ended_ms - r.recorded_ms FROM review_sessions r JOIN terminals t ON t.id = r.session_id \
         WHERE r.goal_id = ?",
    )
    .bind(&first)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert!(ran_on >= 4_500, "ended {ran_on} ms after its report");
    assert!(first_call.await.unwrap().starts_with("finished"));
    assert!(a.answer_review(1, CLEAN).await.starts_with("recorded"));
    let r = second_call.await.unwrap();
    assert!(r.starts_with("finished"), "{r}");
    assert_ne!(first, second);
}

#[tokio::test]
async fn stopping_the_running_review_starts_the_waiting_one() {
    let (a, dirs) = (setup().await, dirs());
    let ((first, _, first_call), (second, ..)) = two(&a, &dirs).await;
    review_until(&a, &second, waits).await;
    a.ok("GoalService/StopFinish", json!({ "goalId": first }))
        .await;
    assert!(first_call.await.unwrap().contains("review stopped"));
    review_until(&a, &second, runs).await;
}

#[tokio::test]
async fn at_a_limit_of_two_both_reviews_run() {
    let (a, dirs) = (setup().await, dirs());
    calls_at_once(&a, 2).await;
    let ((first, ..), (second, ..)) = two(&a, &dirs).await;
    review_until(&a, &second, runs).await;
    review_until(&a, &first, runs).await;
}

#[tokio::test]
async fn a_waiting_review_is_stopped_like_a_running_one() {
    let (a, dirs) = (setup().await, dirs());
    let ((first, ..), (second, work, second_call)) = two(&a, &dirs).await;
    let waiting = review_until(&a, &second, waits).await;
    a_round().await;
    // It hasn't ended: nothing clears it away, and the timings give it no end.
    let r = a
        .refused(
            "TerminalService/DismissTerminal",
            json!({ "id": id(&waiting) }),
        )
        .await;
    assert!(r.contains("before dismissing it"), "{r}");
    let issue: String = sqlx::query_scalar("SELECT issue_id FROM goals WHERE id = ?")
        .bind(&second)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    let t = a.tool(&work, "timings", json!({ "id": issue })).await;
    let t: Value = serde_json::from_str(&t.unwrap()).unwrap();
    let session = t["goals"][0]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == waiting["id"])
        .unwrap_or_else(|| panic!("the review in {t}"));
    assert_eq!(session["ended_ms"], 0, "{session}");
    a.ok("GoalService/StopFinish", json!({ "goalId": second }))
        .await;
    assert!(second_call.await.unwrap().contains("review stopped"));
    let stopped = review_until(&a, &second, |s| s["state"] == "cancelled").await;
    assert!(stopped["waitsFor"].is_null(), "{stopped}");
    // It ended when it was stopped, not when it was asked for.
    let ran: i64 = sqlx::query_scalar("SELECT ended_ms - started_ms FROM terminals WHERE id = ?")
        .bind(id(&stopped))
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(ran >= 4_000, "{ran} ms after it was asked for");
    // The first one's turn ends, and the stopped one still never starts.
    a.ok("GoalService/StopFinish", json!({ "goalId": first }))
        .await;
    a_round().await;
    review_until(&a, &second, |s| s["state"] == "cancelled").await;
    assert_eq!(a.reviews().lines().count(), 1, "{}", a.reviews());

    // It never had a conversation, so the next finish_group starts one instead of resuming it.
    let _again = a.tool(&work, "finish_group", json!({ "notes": "" }));
    let (fresh, _) = a.review_session(1).await;
    let (argv, conversation): (String, String) =
        sqlx::query_as("SELECT argv, agent_session_id FROM terminals WHERE id = ?")
            .bind(&fresh)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(conversation, fresh);
    assert!(argv.contains("Use the reviewer skill"), "{argv}");
}

/// One that can't start at its turn leaves the line instead of blocking it, its finish_group says so, and the next call
/// starts a fresh review.
#[tokio::test]
async fn a_waiting_review_that_cannot_start_leaves_the_line() {
    let a = setup().await;
    a.review_reply(SILENT);
    let dirs: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut goals = vec![];
    for dir in &dirs {
        goals.push(built(&a, dir.path()).await);
    }
    let work = goals[1].1.clone();
    let mut open = vec![];
    for (i, goal) in goals.into_iter().enumerate() {
        let (goal, _, call) = finish(&a, goal);
        let ok = if i == 0 { runs } else { waits };
        let review = review_until(&a, &goal, ok).await;
        open.push((goal, call, review));
    }
    let (third, _, _) = open.pop().unwrap();
    let (second, second_call, review) = open.pop().unwrap();
    let folder = Path::new(review["cwd"].as_str().unwrap()).to_owned();
    let away = folder.with_extension("away");
    std::fs::rename(&folder, &away).unwrap();
    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    review_until(&a, &second, |s| s["state"] == "crashing").await;
    let r = second_call.await.unwrap();
    assert!(r.contains("Call finish_group again"), "{r}");
    review_until(&a, &third, runs).await;

    std::fs::rename(&away, &folder).unwrap();
    let _again = a.tool(&work, "finish_group", json!({ "notes": "" }));
    let fresh = review_until(&a, &second, waits).await;
    assert_ne!(id(&fresh), id(&review));
    review_until(&a, &second, |s| {
        s["id"] == review["id"] && s["state"] == "cancelled"
    })
    .await;
}

/// A data directory with the database as `a` leaves it now, for the Anvil after a restart.
async fn left_by(a: &Anvil) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    sqlx::query("VACUUM INTO ?")
        .bind(dir.path().join("anvil.db").to_str().unwrap())
        .execute(&a.pool().await)
        .await
        .unwrap();
    dir
}

/// A review runs on for seconds after its report, so its answer arrives. Anvil restarted in between still ends it, and
/// its turn is free.
#[tokio::test]
async fn a_restart_right_after_a_report_frees_the_turn() {
    let (a, dirs) = (setup().await, dirs());
    let ((first, ..), (second, ..)) = two(&a, &dirs).await;
    review_until(&a, &second, waits).await;
    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    let dir = left_by(&a).await;
    let ended = "SELECT ended_ms IS NOT NULL FROM terminals WHERE id = ?";
    let (reported, _) = a.review_session(0).await;
    let over: bool = sqlx::query_scalar(ended)
        .bind(&reported)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert!(!over, "it still runs as Anvil stops");

    let b = setup_on(dir, a.work).await;
    review_until(&b, &first, |s| s["state"] == "closed").await;
    // Its reviewer answers it at once, so it may be over already.
    review_until(&b, &second, |s| runs(s) || s["state"] == "closed").await;
}

/// The line is in the database: a restarted Anvil runs the review that ran on, then the one that waited, each once.
#[tokio::test]
async fn a_restart_keeps_the_line() {
    let (a, dirs) = (setup().await, dirs());
    let ((first, ..), (second, ..)) = two(&a, &dirs).await;
    let before = [
        id(&review_until(&a, &first, runs).await),
        id(&review_until(&a, &second, waits).await),
    ];
    let dir = left_by(&a).await;
    // Its reviewer answers each review that runs.
    let b = setup_on(dir, a.work).await;
    let mut rx = stream(&b.base, "TerminalService/WatchTerminals", json!({})).await;
    let mut ran: Vec<String> = vec![];
    let wait = async {
        while let Some(m) = rx.recv().await {
            let now: Vec<String> = m["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["purpose"] == "review" && s["state"] == "running")
                .map(id)
                .collect();
            assert!(now.len() < 2, "two at once: {now:?}");
            ran.extend(now);
            let recorded: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM review_sessions WHERE recorded_ms IS NOT NULL",
            )
            .fetch_one(&b.pool().await)
            .await
            .unwrap();
            if recorded == 2 {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(60), wait)
        .await
        .expect("both reviews are recorded");
    ran.dedup();
    assert_eq!(ran, before, "each once, in order");
    let reviews: Vec<String> =
        sqlx::query_scalar("SELECT id FROM terminals WHERE purpose = 'review' ORDER BY rowid")
            .fetch_all(&b.pool().await)
            .await
            .unwrap();
    assert_eq!(reviews, before, "no new session");
}

#[tokio::test]
async fn the_time_limit_counts_from_the_turn() {
    let (a, at) = setup_at(0).await;
    let dirs = dirs();
    let set = |ms| at.store(ms, std::sync::atomic::Ordering::SeqCst);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewLimit": { "minutes": 1 } } }),
    )
    .await;
    let ((_, _, first_call), (second, _, second_call)) = two(&a, &dirs).await;
    review_until(&a, &second, waits).await;
    // The first is out of time; the second, asked for as long ago, only waited.
    set(60_000);
    assert!(first_call.await.unwrap().contains("time limit"));
    review_until(&a, &second, runs).await;
    set(119_999);
    a_round().await;
    review_until(&a, &second, runs).await;
    assert!(!second_call.is_finished());
    set(120_000);
    assert!(second_call.await.unwrap().contains("time limit"));
}

#[tokio::test]
async fn a_plan_council_waits_behind_another_goals_review() {
    let (a, dirs) = (setup().await, dirs());
    let first = built(&a, dirs.0.path()).await;
    let (goal, setup) = crate::goals::at_plan(&a).await;
    a.review_reply(SILENT);
    let first = finish(&a, first);
    review_until(&a, &first.0, runs).await;
    let plan = a.tool(&setup, "propose_plan", json!({ "markdown": PLAN }));
    let council = until(&a, &goal, "council", waits).await;
    let repo = dirs.0.path().file_name().unwrap().to_string_lossy();
    assert_eq!(
        council["waitsFor"],
        format!("a review in {repo} uses this model")
    );
    a_round().await;
    until(&a, &goal, "council", waits).await;
    assert!(!plan.is_finished(), "propose_plan waits with it");
    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    assert_eq!(crate::goals::card(&a, &setup).await["reported"], true);
}

#[tokio::test]
async fn a_stopped_review_resumed_into_the_line_is_told_to_go_on() {
    let (a, dirs) = (setup().await, dirs());
    printing_cli(&a).await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewSession": { "kind": "AGENT_KIND_CLAUDE" } } }),
    )
    .await;
    calls_at_once(&a, 2).await;
    let (_, (second, work, call)) = two(&a, &dirs).await;
    review_until(&a, &second, runs).await;
    a.ok("GoalService/StopFinish", json!({ "goalId": second }))
        .await;
    assert!(call.await.unwrap().contains("review stopped"));
    calls_at_once(&a, 1).await;
    let _again = a.tool(&work, "finish_group", json!({ "notes": "" }));
    let waiting = review_until(&a, &second, waits).await;
    assert!(a.answer_review(0, CLEAN).await.starts_with("recorded"));
    let started = review_until(&a, &second, runs).await;
    assert_eq!(id(&started), id(&waiting));

    // Unsent text in its prompt holds the line, and the session says so, until the text is sent.
    let (keys, typed) = tokio::sync::mpsc::unbounded_channel();
    let mut screen = a.terminals.attach(&id(&started), typed).await.unwrap();
    tokio::spawn(async move { while screen.recv().await.is_some() {} });
    keys.send(Input::Bytes(b"half".to_vec())).unwrap();
    review_until(&a, &second, |s| !s["heldSinceMs"].is_null()).await;
    keys.send(Input::Bytes(b"\r".to_vec())).unwrap();
    shows(&a, &id(&started), "The reader stopped this review").await;
    review_until(&a, &second, |s| runs(s) && s["heldSinceMs"].is_null()).await;
}

/// ANVIL-318: a pause spends none of a review's time, and its Resume starts the limit again.
#[tokio::test]
async fn paused_review_spends_none_of_its_time_limit() {
    let (a, at) = setup_at(0).await;
    let dir = tempfile::tempdir().unwrap();
    let set = |ms| at.store(ms, std::sync::atomic::Ordering::SeqCst);
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "reviewLimit": { "minutes": 1 } } }),
    )
    .await;
    let work = built(&a, dir.path()).await;
    a.review_reply(SILENT);
    let (goal, _, call) = finish(&a, work);
    let review = id(&review_until(&a, &goal, runs).await);
    a.ok("TerminalService/PauseSession", json!({ "id": review }))
        .await;
    set(600_000);
    a_round().await;
    review_until(&a, &goal, |s| s["state"] == "paused").await;
    a.ok("TerminalService/ResumeSession", json!({ "id": review }))
        .await;
    set(659_999);
    a_round().await;
    review_until(&a, &goal, runs).await;
    assert!(!call.is_finished());
    set(660_000);
    assert!(call.await.unwrap().contains("time limit"));
}
