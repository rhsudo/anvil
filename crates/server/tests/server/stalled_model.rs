//! A model call gone silent (goals/silent model): terminals restart a live stalled pane, and the goal actor detects a
//! stale log tail, retries twice, posts inbox cards and gives up (failing a review at once).

use super::goals::{at_plan, card, council, group_one_done, ready_groups, repository, start_group};
use anvil_core::local::terminal::TypeOutcome;

use crate::support::goals::*;
use crate::support::stream;

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use anvil_server::local::terminals::StallState;
use chrono::TimeZone;
use serde_json::{Value, json};

/// A fixed epoch-ms clock for these tests, and a log entry's timestamps are relative to it.
const NOW: i64 = 1_800_000_000_000;
const STALE: i64 = NOW - 10 * 60_000;

fn write_log(a: &Anvil, kind: &str, session: &str, at_ms: i64, entry: Value) {
    let folder = match kind {
        "claude" => a.dir.path().join("cli/claude/projects/test"),
        "pi" => a.dir.path().join("cli/pi/sessions/test"),
        _ => panic!("unknown kind {kind}"),
    };
    std::fs::create_dir_all(&folder).unwrap();
    let name = match kind {
        "claude" => format!("{session}.jsonl"),
        _ => format!("1700000000000_{session}.jsonl"),
    };
    let mut entry = entry;
    entry["timestamp"] = json!(anvil_core::workbench::ms_iso(at_ms));
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(name))
        .unwrap();
    writeln!(f, "{entry}").unwrap();
}

pub(crate) fn claude_awaiting(a: &Anvil, session: &str, at_ms: i64) {
    write_log(
        a,
        "claude",
        session,
        at_ms,
        json!({"type": "user", "message": {"role": "user", "content": "Go on."}}),
    );
}

pub(crate) fn claude_tool_running(a: &Anvil, session: &str, at_ms: i64) {
    write_log(
        a,
        "claude",
        session,
        at_ms,
        json!({"type": "assistant", "message": {
            "role": "assistant",
            "stop_reason": "tool_use",
            "content": [{"type": "tool_use", "name": "Read", "input": {}}]
        }}),
    );
}

fn pi_awaiting(a: &Anvil, session: &str, at_ms: i64) {
    write_log(
        a,
        "pi",
        session,
        at_ms,
        json!({"type": "message", "message": {
            "role": "user",
            "content": [{"type": "text", "text": "Review."}]
        }}),
    );
}

/// A CLI command that stays alive reading its input and appends what is typed to a log, so `continue` is observable.
async fn use_cli_script(a: &Anvil) -> std::path::PathBuf {
    let log = a.dir.path().join("typed.log");
    let script = a.dir.path().join("cli.sh");
    let quoted = log.display().to_string().replace('\'', "'\\''");
    std::fs::write(&script, format!("#!/bin/sh\nexec cat >> '{quoted}'\n")).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    let cmd = script.display().to_string();
    a.ok(
        "SettingsService/UpdateSettings",
        json!({"settings": {"terminals": {"claudeCommand": cmd, "piCommand": cmd}}}),
    )
    .await;
    log
}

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
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .expect("the inbox never got there")
}

/// How many cards in the inbox mention both `session` and `text` (subject or body).
fn cards(inbox: &Value, session: &str, text: &str) -> usize {
    inbox["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| {
            let subject = t["subject"].as_str().unwrap_or_default().to_owned();
            t["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |m| format!("{subject}\n{}", m["body"].as_str().unwrap_or_default()))
        })
        .filter(|all| all.contains(session) && all.contains(text))
        .count()
}

fn hhmm(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .with_timezone(&chrono::Local)
        .format("%H:%M")
        .to_string()
}

async fn wait_session_running(a: &Anvil, session: &str) {
    session_until(&a.base, session, |s| {
        s["running"] == true && s["state"] == "running"
    })
    .await;
}

#[tokio::test]
async fn restarting_a_stalled_session_reuses_its_id_keeps_it_running_and_leaves_no_duplicate() {
    let a = setup().await;
    let typed = use_cli_script(&a).await;
    let session = start(&a, a.work.path(), "issue").await;
    wait_session_running(&a, &session).await;
    let pool = a.pool().await;
    let (before_started, before_argv): (i64, String) =
        sqlx::query_as("SELECT started_ms, argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!before_argv.contains("--resume"), "{before_argv}");

    a.terminals.restart_cli(&session).await.unwrap();

    let rows: Vec<(String, String, Option<i64>, i64, String)> =
        sqlx::query_as("SELECT id, state, ended_ms, started_ms, argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 1, "no duplicate row: {rows:?}");
    let (id, state, ended, started, argv) = &rows[0];
    assert_eq!(id, &session, "same session id");
    assert_eq!(state, "running", "still running");
    assert!(ended.is_none(), "ended_ms stays NULL: {ended:?}");
    assert!(*started >= before_started);
    assert!(
        argv.contains("--resume") && argv.contains(&session),
        "reopened with the CLI's resume flag: {argv}"
    );
    assert!(
        a.terminals.running(&session).await,
        "the reopened pane runs under the same id"
    );
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM terminals")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 1, "no duplicate session row");
    let listed = a.terminals.watch().borrow().sessions.clone();
    assert_eq!(
        listed.iter().filter(|s| s.id == session).count(),
        1,
        "one published session with this id: {listed:?}"
    );

    // A line typed after the restart reaches the reopened CLI.
    assert_eq!(
        a.terminals.type_line(&session, "continue").await,
        TypeOutcome::Typed
    );
    let mut saw = false;
    for _ in 0..100 {
        if std::fs::read_to_string(&typed)
            .unwrap_or_default()
            .contains("continue")
        {
            saw = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(saw, "typed continue reached the reopened session");
}

#[tokio::test]
async fn a_stale_awaiting_model_is_retried_twice_with_cards_and_then_gives_up() {
    let (a, _at) = setup_at(NOW).await;
    let typed = use_cli_script(&a).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    let pool = a.pool().await;

    // First stale miss: one retry, card 1, reopen the same conversation and type continue.
    claude_awaiting(&a, &session, STALE);
    inbox_until(&a, |i| cards(i, &session, "retry 1 of 2") == 1).await;
    let mut restarted = false;
    for _ in 0..150 {
        let row: (String, Option<i64>, Option<i64>, i64, i64, String) = sqlx::query_as(
            "SELECT state, ended_ms, stall_since_ms, stall_retries, stall_gave_up, argv \
             FROM terminals WHERE id = ?",
        )
        .bind(&session)
        .fetch_one(&pool)
        .await
        .unwrap();
        let said = std::fs::read_to_string(&typed).unwrap_or_default();
        if row.1.is_none() && row.3 == 1 && row.5.contains("--resume") && said.contains("continue")
        {
            assert_eq!(row.0, "running");
            assert_eq!(row.2, Some(STALE), "first miss timestamp kept");
            assert_eq!(row.4, 0);
            restarted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(restarted, "the session was restarted and typed continue");
    let got = get_goal(&a, &goal).await;
    let g = &got["groups"][0];
    assert_eq!(g["stallSinceMs"], json!(STALE.to_string()), "{got}");
    assert_ne!(g["stallReview"], true, "{got}");
    let status = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "goal_status",
        json!({ "goal": goal }),
    )
    .await;
    assert!(
        status.contains(&format!(
            "stall: group 1: no reply from the model since {}",
            hhmm(STALE)
        )),
        "{status}"
    );
    let inbox = inbox_until(&a, |i| cards(i, &session, "retry 1 of 2") == 1).await;
    let first = inbox["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| t["messages"].as_array().into_iter().flatten())
        .map(|m| m["body"].as_str().unwrap_or_default().to_owned())
        .find(|b| b.contains(&session) && b.contains("retry 1 of 2"))
        .unwrap_or_default();
    assert!(
        first.contains("Speed up reviews"),
        "names the goal: {first}"
    );

    // A new stale awaiting entry after continue is retry 2.
    let second_at = STALE + 60_000;
    claude_awaiting(&a, &session, second_at);
    inbox_until(&a, |i| cards(i, &session, "retry 2 of 2") == 1).await;
    let mut retried = false;
    for _ in 0..100 {
        let (since, retries, gave_up, argv): (Option<i64>, i64, i64, String) = sqlx::query_as(
            "SELECT stall_since_ms, stall_retries, stall_gave_up, argv FROM terminals WHERE id = ?",
        )
        .bind(&session)
        .fetch_one(&pool)
        .await
        .unwrap();
        if retries == 2 && argv.contains("--resume") {
            assert_eq!(since, Some(STALE));
            assert_eq!(gave_up, 0);
            retried = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(retried, "second retry recorded");

    // The next stale miss gives up once with a card.
    let third_at = STALE + 120_000;
    claude_awaiting(&a, &session, third_at);
    let inbox = inbox_until(&a, |i| cards(i, &session, "Anvil gave up") == 1).await;
    assert_eq!(cards(&inbox, &session, "Anvil gave up"), 1);
    let mut gave_up = false;
    for _ in 0..100 {
        let (since, retries, flag, ended): (Option<i64>, i64, i64, Option<i64>) =
            sqlx::query_as(
                "SELECT stall_since_ms, stall_retries, stall_gave_up, ended_ms FROM terminals WHERE id = ?",
            )
            .bind(&session)
            .fetch_one(&pool)
            .await
            .unwrap();
        if flag == 1 {
            assert_eq!(since, Some(STALE));
            assert_eq!(retries, 2);
            assert!(
                ended.is_none(),
                "the stalled session stays visible and stoppable"
            );
            gave_up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gave_up, "gave up recorded");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(
        cards(&inbox, &session, "Anvil gave up"),
        1,
        "one give-up card only"
    );
    assert_eq!(cards(&inbox, &session, "retry 1 of 2"), 1);
    assert_eq!(cards(&inbox, &session, "retry 2 of 2"), 1);
    let typed = std::fs::read_to_string(&typed).unwrap_or_default();
    assert_eq!(
        typed.matches("continue").count(),
        2,
        "two retries typed continue: {typed:?}"
    );
}

#[tokio::test]
async fn stall_labels_and_proto_carry_a_stalled_setup_session() {
    let at = chrono::Local
        .with_ymd_and_hms(2026, 1, 2, 9, 5, 0)
        .single()
        .unwrap()
        .timestamp_millis();
    assert_eq!(
        anvil_core::local::stall::label(false, at),
        "no reply from the model since 09:05"
    );
    assert_eq!(
        anvil_core::local::stall::label(true, at),
        "review: no output since 09:05"
    );

    let (a, _at) = setup_at(NOW).await;
    repository(&a);
    let issue_id = issue(&a, true).await;
    let (goal, session) = start_setup(&a, &issue_id).await;
    wait_session_running(&a, &session).await;
    claude_awaiting(&a, &session, STALE);
    inbox_until(&a, |i| cards(i, &session, "retry 1 of 2") == 1).await;

    let sessions = a.terminals.watch().borrow().sessions.clone();
    let terminal = sessions.iter().find(|s| s.id == session).unwrap();
    assert_eq!(terminal.stall_since_ms, STALE);
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        got["goal"]["stallSinceMs"],
        json!(STALE.to_string()),
        "{got}"
    );
    let status = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "goal_status",
        json!({ "goal": goal }),
    )
    .await;
    let line = format!("stall: no reply from the model since {}", hhmm(STALE));
    assert!(status.contains(&line), "{status}");
}

#[tokio::test]
async fn a_missing_log_is_not_a_stall() {
    let (a, _at) = setup_at(NOW).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let (since, retries, gave_up): (Option<i64>, i64, i64) = sqlx::query_as(
        "SELECT stall_since_ms, stall_retries, stall_gave_up FROM terminals WHERE id = ?",
    )
    .bind(&session)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!((since, retries, gave_up), (None, 0, 0));
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(cards(&inbox, &session, "stalled"), 0);
    assert_eq!(cards(&inbox, &session, "Anvil gave up"), 0);
}

#[tokio::test]
async fn a_stale_running_tool_call_is_never_flagged_and_clears_the_stall_episode() {
    let (a, _at) = setup_at(NOW).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    let pool = a.pool().await;
    let (started, _): (i64, String) =
        sqlx::query_as("SELECT started_ms, argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&pool)
            .await
            .unwrap();
    // An active episode from before: a new tool call clears it, and running tools are never stalls.
    a.terminals
        .set_stall(
            &session,
            StallState {
                since_ms: Some(STALE),
                retries: 1,
                gave_up: false,
                retry_ms: None,
            },
        )
        .await
        .unwrap();
    claude_tool_running(&a, &session, STALE);
    tokio::time::sleep(Duration::from_millis(2500)).await;

    let (since, retries, gave_up, argv): (Option<i64>, i64, i64, String) = sqlx::query_as(
        "SELECT stall_since_ms, stall_retries, stall_gave_up, argv FROM terminals WHERE id = ?",
    )
    .bind(&session)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(since, None, "tool call clears the episode");
    assert_eq!(retries, 0);
    assert_eq!(gave_up, 0);
    assert!(!argv.contains("--resume"), "never restarted: {argv}");
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(cards(&inbox, &session, "stalled"), 0);
    assert_eq!(cards(&inbox, &session, "stopped replying"), 0);
    let _ = started;
}

#[tokio::test]
async fn a_slow_review_appending_fresh_entries_is_never_flagged_retried_or_failed() {
    let (a, _at) = setup_at(NOW).await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    let pool = a.pool().await;

    // Fresh awaiting-entries keep the review alive without a stall.
    pi_awaiting(&a, &review, NOW - 10_000);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    pi_awaiting(&a, &review, NOW);
    tokio::time::sleep(Duration::from_millis(2500)).await;

    let (failed_ms, failure): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT failed_ms, failure FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(failed_ms.is_none(), "fresh entries never fail the review");
    assert_eq!(failure, None);
    let (since, retries): (Option<i64>, i64) =
        sqlx::query_as("SELECT stall_since_ms, stall_retries FROM terminals WHERE id = ?")
            .bind(&review)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(since, None);
    assert_eq!(retries, 0);
    assert!(
        !call.is_finished(),
        "finish_group still waits before its limit"
    );
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(cards(&inbox, &review, "retry"), 0);
    assert_eq!(cards(&inbox, &review, "Anvil gave up"), 0);

    a.ok("TerminalService/CancelSession", json!({ "id": review }))
        .await;
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("finish_group ends with the cancelled review")
        .unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
}

#[tokio::test]
async fn a_stalled_review_gives_up_posts_a_card_and_fails_finish_group_at_once() {
    let (a, _at) = setup_at(NOW).await;
    let typed = use_cli_script(&a).await;
    a.review_reply(SILENT);
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    wait_session_running(&a, &review).await;
    let pool = a.pool().await;
    let before_argv: String = sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
        .bind(&review)
        .fetch_one(&pool)
        .await
        .unwrap();

    pi_awaiting(&a, &review, STALE);
    inbox_until(&a, |i| cards(i, &review, "retry 1 of 2") == 1).await;
    let mut first = false;
    for _ in 0..150 {
        let (state, ended, retries, argv): (String, Option<i64>, i64, String) = sqlx::query_as(
            "SELECT state, ended_ms, stall_retries, argv FROM terminals WHERE id = ?",
        )
        .bind(&review)
        .fetch_one(&pool)
        .await
        .unwrap();
        if state == "running"
            && ended.is_none()
            && retries == 1
            && argv != before_argv
            && std::fs::read_to_string(&typed)
                .unwrap_or_default()
                .contains("continue")
        {
            first = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(first, "the review was reopened and told continue");
    let got = get_goal(&a, &goal).await;
    let g = &got["groups"][0];
    assert_eq!(g["stallSinceMs"], json!(STALE.to_string()), "{got}");
    assert_eq!(g["stallReview"], true, "{got}");
    let sessions = a.terminals.watch().borrow().sessions.clone();
    assert_eq!(
        sessions
            .iter()
            .find(|s| s.id == review)
            .unwrap()
            .stall_since_ms,
        STALE
    );
    let status = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "goal_status",
        json!({ "goal": goal }),
    )
    .await;
    assert!(
        status.contains(&format!(
            "stall: group 1: review: no output since {}",
            hhmm(STALE)
        )),
        "{status}"
    );

    pi_awaiting(&a, &review, STALE + 60_000);
    inbox_until(&a, |i| cards(i, &review, "retry 2 of 2") == 1).await;
    pi_awaiting(&a, &review, STALE + 120_000);
    let inbox = inbox_until(&a, |i| cards(i, &review, "Anvil gave up") == 1).await;
    let card = inbox["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| t["messages"].as_array().into_iter().flatten())
        .map(|m| m["body"].as_str().unwrap_or_default().to_owned())
        .find(|b| {
            b.contains(&review) && b.contains("gave up")
                || b.contains(&review) && b.contains("review failed")
        })
        .unwrap_or_default();
    assert!(
        card.contains(&review) && card.contains("review failed"),
        "give-up card names the review and its failure: {card}"
    );
    let (failed_ms, failure): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT failed_ms, failure FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(failed_ms.is_some());
    assert_eq!(failure.as_deref(), Some("stalled"));

    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("finish_group sees the failed review at once")
        .unwrap();
    assert!(
        r.contains("failed") && r.contains("stalled") && r.contains(&review),
        "{r}"
    );
}

/// ANVIL-365 fact 5: a council whose model goes silent is retried twice like a review, then ended, and the plan goes to
/// the reader well before the review time limit (the clock here never moves).
#[tokio::test]
async fn a_stalled_council_is_retried_then_ended_and_the_plan_goes_on() {
    let (a, _at) = setup_at(NOW).await;
    let typed = use_cli_script(&a).await;
    a.council_reply(SILENT);
    let (goal, session) = at_plan(&a).await;
    let _open = a.tool(&session, "propose_plan", json!({ "markdown": PLAN }));
    let id = council(&a).await["id"].as_str().unwrap().to_owned();
    wait_session_running(&a, &id).await;

    pi_awaiting(&a, &id, STALE);
    let inbox = inbox_until(&a, |i| cards(i, &id, "retry 1 of 2") == 1).await;
    assert_eq!(cards(&inbox, &id, "plan council of"), 1, "{inbox}");
    let got = get_goal(&a, &goal).await;
    assert_eq!(
        got["goal"]["stallSinceMs"],
        json!(STALE.to_string()),
        "{got}"
    );
    pi_awaiting(&a, &id, STALE + 60_000);
    inbox_until(&a, |i| cards(i, &id, "retry 2 of 2") == 1).await;
    pi_awaiting(&a, &id, STALE + 120_000);
    inbox_until(&a, |i| {
        cards(i, &id, "the plan goes on without its report") == 1
    })
    .await;
    let said = std::fs::read_to_string(&typed).unwrap_or_default();
    assert_eq!(said.matches("continue").count(), 2, "{said:?}");
    session_until(&a.base, &id, |s| s["state"] == "cancelled").await;
    assert_eq!(
        card(&a, &session).await,
        json!({ "reported": false, "challenges": [] })
    );
}

#[tokio::test]
async fn streaming_output_keeps_a_slow_model_alive_until_it_goes_silent() {
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let (a, at) = setup_at(wall).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;

    // A line typed into the PTY produces output activity at the current wall time.
    assert_eq!(
        a.terminals.type_line(&session, "thinking").await,
        TypeOutcome::Typed
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    let activity = a.terminals.activity(&session).await.unwrap_or_default();
    assert!(
        activity.last_output.is_some(),
        "the PTY output activity is recorded"
    );

    // The transcript's last entry is stale, but output arrived after it and is recent: the model looks alive.
    let stale = wall - 10 * 60_000;
    claude_awaiting(&a, &session, stale);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(
        cards(&inbox, &session, "retry 1 of 2"),
        0,
        "recent PTY output is never flagged while the log entry is stale"
    );
    let (since, retries): (Option<i64>, i64) =
        sqlx::query_as("SELECT stall_since_ms, stall_retries FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!((since, retries), (None, 0));

    // Age past the limit with no further output: now the same stale entry retries.
    at.store(wall + 6 * 60_000, std::sync::atomic::Ordering::SeqCst);
    inbox_until(&a, |i| cards(i, &session, "retry 1 of 2") == 1).await;
}

#[tokio::test]
async fn a_lost_continue_still_retries_then_gives_up_without_a_new_log_entry() {
    let (a, at) = setup_at(NOW).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    let pool = a.pool().await;

    claude_awaiting(&a, &session, STALE);
    inbox_until(&a, |i| cards(i, &session, "retry 1 of 2") == 1).await;
    let mut first = false;
    for _ in 0..100 {
        let (retries, retry_ms): (i64, Option<i64>) =
            sqlx::query_as("SELECT stall_retries, stall_retry_ms FROM terminals WHERE id = ?")
                .bind(&session)
                .fetch_one(&pool)
                .await
                .unwrap();
        if retries == 1 && retry_ms.is_some() {
            first = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(first, "first retry recorded with its time");

    // No new log entry is written: once the limit passes since the retry, the same miss must still count.
    at.store(NOW + 6 * 60_000, std::sync::atomic::Ordering::SeqCst);
    inbox_until(&a, |i| cards(i, &session, "retry 2 of 2") == 1).await;
    at.store(NOW + 12 * 60_000, std::sync::atomic::Ordering::SeqCst);
    inbox_until(&a, |i| cards(i, &session, "Anvil gave up") == 1).await;
    let (retries, gave_up): (i64, i64) =
        sqlx::query_as("SELECT stall_retries, stall_gave_up FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((retries, gave_up), (2, 1));
}

#[tokio::test]
async fn leaving_running_clears_a_sessions_stall_state() {
    let (a, _at) = setup_at(NOW).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    a.terminals
        .set_stall(
            &session,
            StallState {
                since_ms: Some(STALE),
                retries: 2,
                gave_up: true,
                retry_ms: None,
            },
        )
        .await
        .unwrap();
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    let pool = a.pool().await;
    let mut cleared = false;
    for _ in 0..100 {
        let row: (String, Option<i64>, i64, i64) = sqlx::query_as(
            "SELECT state, stall_since_ms, stall_retries, stall_gave_up FROM terminals WHERE id = ?",
        )
        .bind(&session)
        .fetch_one(&pool)
        .await
        .unwrap();
        if row.0 == "cancelled" {
            assert_eq!(row.1, None);
            assert_eq!(row.2, 0);
            assert_eq!(row.3, 0);
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(cleared, "the cancelled session cleared its stall state");
}

/// A stalled session's notice closes once the session goes on: its next recorded step.
#[tokio::test]
async fn settled_when_a_stalled_session_goes_on() {
    let (a, _at) = setup_at(NOW).await;
    use_cli_script(&a).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    claude_awaiting(&a, &session, STALE);
    let stalled = |i: &Value, closed: bool| {
        i["threads"].as_array().into_iter().flatten().any(|t| {
            t["subject"] == format!("Session {session} stalled: retry 1 of 2")
                && (t["closed"] == true) == closed
        })
    };
    let inbox = inbox_until(&a, |i| stalled(i, false)).await;
    assert!(inbox["waiting"].is_null(), "a report: {inbox}");
    group_one_done(&a, &goal, &session, "a\n").await;
    inbox_until(&a, |i| stalled(i, true)).await;
}

/// ANVIL-318: a session reopened after a long pause has an old log entry and has printed nothing yet. It is not taken
/// for a stalled one while its `continue` waits to be typed.
#[tokio::test]
async fn reopened_session_is_not_stalled_while_its_continue_waits() {
    let (a, at) = setup_at(NOW).await;
    let (goal, _) = ready_groups(&a).await;
    let session = start_group(&a, &goal, 1).await;
    wait_session_running(&a, &session).await;
    claude_awaiting(&a, &session, NOW);
    a.terminals
        .queue_pause(vec![session.clone()])
        .await
        .unwrap();
    session_until(&a.base, &session, |s| s["endedAt"].is_string()).await;
    at.store(NOW + 60 * 60_000, std::sync::atomic::Ordering::SeqCst);
    a.terminals
        .queue_resume(vec![session.clone()])
        .await
        .unwrap();
    wait_session_running(&a, &session).await;
    // Two of the stall watch's rounds.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let wake: String = sqlx::query_scalar("SELECT wake FROM terminals WHERE id = ?")
        .bind(&session)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(
        wake, "continue",
        "this CLI prints nothing, so it still waits"
    );
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(cards(&inbox, &session, "retry 1 of 2"), 0, "{inbox}");
}
