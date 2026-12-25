//! Quiet mode (goal "AI off", group 2): one switch, kept by the server, under which Anvil starts no model or agent.

use serde_json::{Value, json};

use crate::support::{call, serve};

async fn mode(base: &str) -> Value {
    let (status, r) = call(base, "SettingsService/GetSettings", json!({})).await;
    assert_eq!(status, 200, "{r}");
    r["settings"]["mode"].clone()
}

async fn set_mode(base: &str, mode: &str) -> (u16, Value) {
    call(base, "SettingsService/SetMode", json!({ "mode": mode })).await
}

#[tokio::test]
async fn quiet_mode_setting_survives_a_restart_and_defaults_to_assistant() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let base = serve(&db).await;
    assert_eq!(mode(&base).await, "MODE_ASSISTANT");
    let (status, r) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "watchedRepos": ["rh/anvil"] } }),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    let (status, r) = set_mode(&base, "MODE_QUIET").await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["settings"]["mode"], "MODE_QUIET", "{r}");
    assert_eq!(
        r["settings"]["watchedRepos"],
        json!(["rh/anvil"]),
        "SetMode keeps the rest"
    );
    let (status, r) = set_mode(&base, "MODE_UNSPECIFIED").await;
    assert_eq!(status, 400, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Assistant, Pair or Quiet"),
        "{r}"
    );
    assert_eq!(mode(&base).await, "MODE_QUIET");

    // A new Anvil on the same database: still quiet.
    let again = serve(&db).await;
    assert_eq!(mode(&again).await, "MODE_QUIET");
}

#[tokio::test]
async fn quiet_mode_refuses_an_ai_review() {
    let t = crate::ai_review::setup(&[]).await;
    let pr = t.local();
    let start = || {
        call(
            &t.a.base,
            "AiReviewService/StartAiReview",
            json!({"pr": pr, "options": {"model": "local/fast", "prompt": "standard"}}),
        )
    };
    assert_eq!(set_mode(&t.a.base, "MODE_QUIET").await.0, 200);
    let (status, r) = start().await;
    assert_ne!(status, 200, "{r}");
    assert!(r.to_string().contains("Quiet mode"), "{r}");
    assert!(t.log("argv.jsonl").is_empty(), "pi never started");

    assert_eq!(set_mode(&t.a.base, "MODE_ASSISTANT").await.0, 200);
    let (status, r) = start().await;
    assert_eq!(status, 200, "{r}");
    let s = t.settled(&pr).await;
    assert!(s["result"].is_object(), "{s}");
}

#[tokio::test]
async fn quiet_mode_refuses_group_start() {
    use crate::support::goals::{issue, mcp, setup, start, through_plan_with};
    let a = setup().await;
    crate::goals::repository(&a);
    let issue = issue(&a, true).await;
    let repo = start(&a, a.work.path(), "repo").await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &repo,
        "goal_create",
        json!({ "issue": issue }),
    )
    .await;
    assert!(r.starts_with("created goal"), "{r}");
    let goal = r
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .unwrap()
        .0
        .to_owned();
    // The goal's own work session sets it up, in the goal's worktree.
    let work = crate::support::goals::get_goal(&a, &goal).await["goal"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    through_plan_with(&a, &work, "DECISION_APPROVE", crate::goals::GROUPS).await;

    assert_eq!(set_mode(&a.base, "MODE_QUIET").await.0, 200);
    let (socket, token) = (a.socket(), a.token());
    let group_start = || {
        mcp(
            &socket,
            &token,
            &repo,
            "group_start",
            json!({ "goal": goal, "n": 1 }),
        )
    };
    let r = group_start().await;
    assert!(r.contains("Quiet mode"), "{r}");
    // The goal's worktree was made at its start; refused, group 1 is not started.
    let g = crate::support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        g["groups"][0]["state"], "not_started",
        "nothing started: {g}"
    );

    assert_eq!(set_mode(&a.base, "MODE_ASSISTANT").await.0, 200);
    crate::support::goals::session_until(&a.base, &repo, |s| s["state"] == "running").await;
    let r = group_start().await;
    assert!(
        r.starts_with("started group 1: the goal's work session"),
        "{r}"
    );
}

/// A chat on the fake pi, mid-reply (pi answers after `FAKE_PI_DELAY_MS`): its id.
async fn chat_mid_reply(t: &crate::ai_review::T) -> String {
    let (status, open) = call(
        &t.a.base,
        "AgentService/OpenChat",
        json!({ "model": "local/fast" }),
    )
    .await;
    assert_eq!(status, 200, "{open}");
    let id = open["chatId"].as_str().unwrap().to_owned();
    let (status, r) = call(
        &t.a.base,
        "AgentService/Send",
        json!({ "chatId": id, "text": "hello" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    chat_until(t, &id, true).await;
    id
}

/// Waits for the chat's `running` to be `want`.
async fn chat_until(t: &crate::ai_review::T, id: &str, want: bool) {
    let mut rx =
        crate::support::stream(&t.a.base, "AgentService/WatchChat", json!({ "chatId": id })).await;
    let wait = async {
        while let Some(v) = rx.recv().await {
            if v["running"].as_bool().unwrap_or(false) == want {
                return;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(2), wait)
        .await
        .unwrap_or_else(|_| panic!("the chat's running never became {want}"));
}

#[tokio::test]
async fn quiet_mode_switch_stops_a_running_chat() {
    // pi would answer after 10 s: a stop within 2 s is Quiet mode's.
    let t = crate::ai_review::setup(&[("FAKE_PI_DELAY_MS", "10000".into())]).await;
    let id = chat_mid_reply(&t).await;
    assert_eq!(set_mode(&t.a.base, "MODE_QUIET").await.0, 200);
    chat_until(&t, &id, false).await;
    let (status, r) = call(
        &t.a.base,
        "AgentService/Send",
        json!({ "chatId": id, "text": "again" }),
    )
    .await;
    assert_ne!(status, 200, "{r}");
    assert!(r.to_string().contains("Quiet mode"), "{r}");
}

#[tokio::test]
async fn quiet_mode_switch_preview_lists_both() {
    if !crate::terminals::may_open_pty() {
        return;
    }
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let t = crate::ai_review::setup(&[("FAKE_PI_DELAY_MS", "10000".into())]).await;
    let (status, r) = call(
        &t.a.base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": "sh -c 'sleep 60' fake", "piCommand": "" } } }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (status, r) = call(
        &t.a.base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": t.dir.path(), "prompt": "", "cols": 100, "rows": 30 }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let session = r["session"]["id"].as_str().unwrap().to_owned();
    let (status, r) = call(
        &t.a.base,
        "TerminalService/StartTerminal",
        json!({ "kind": "shell", "cwd": t.dir.path(), "prompt": "", "cols": 100, "rows": 30 }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let chat = chat_mid_reply(&t).await;

    let mut last = Value::Null;
    for _ in 0..50 {
        let (status, r) = call(
            &t.a.base,
            "SettingsService/PreviewMode",
            json!({"mode": "MODE_QUIET"}),
        )
        .await;
        assert_eq!(status, 200, "{r}");
        let ids = |k: &str| -> Vec<String> {
            r[k].as_array()
                .into_iter()
                .flatten()
                .map(|i| i["id"].as_str().unwrap_or_default().to_owned())
                .collect()
        };
        if ids("pause") == [session.clone()] && ids("stop") == [chat.clone()] {
            return;
        }
        last = r;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the preview never listed the session and the chat once each (no shell): {last}");
}

#[tokio::test]
async fn going_quiet_cancels_a_running_ai_review() {
    let t = crate::ai_review::setup(&[("FAKE_PI_DELAY_MS", "3000".into())]).await;
    let pr = t.local();
    let (status, r) = call(
        &t.a.base,
        "AiReviewService/StartAiReview",
        json!({"pr": pr, "options": {"model": "local/fast", "prompt": "standard"}}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while t.log("prompts.jsonl").is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("pi started");
    assert_eq!(set_mode(&t.a.base, "MODE_QUIET").await.0, 200);
    let s = t.settled(&pr).await;
    assert!(
        s.get("result").is_none() && s.get("failed").is_none(),
        "{s}"
    );
}

/// Every window follows the mode live, on the stream it already holds.
#[tokio::test]
async fn quiet_mode_is_pushed_on_the_terminals_stream() {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    let mut rx = crate::support::stream(&base, "TerminalService/WatchTerminals", json!({})).await;
    let first = next(&mut rx).await;
    assert_eq!(first["mode"], "MODE_ASSISTANT", "{first}");
    assert_eq!(set_mode(&base, "MODE_QUIET").await.0, 200);
    let m = next(&mut rx).await;
    assert_eq!(m["mode"], "MODE_QUIET", "{m}");
    assert_eq!(m["sessions"], first["sessions"], "no session changed");
}

async fn next(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("a message")
        .expect("the stream stays open")
}
