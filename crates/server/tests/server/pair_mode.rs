//! Pair mode (goal "Pair programmer", group 2): the third mode's persistence, refusals, switch effects, preview and
//! Search staying model-free in every mode. Fake pi, fake engines and a mock Forgejo only; never the network.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anvil_core::search::{Engine, RawResult};
use anvil_server::ai::agent::PiConfig;
use anvil_server::local::terminals::use_helper_bin;
use anvil_server::search::engines::{EngineSet, Outcome};
use serde_json::{Value, json};
use support::{
    Anvil, OfflineFetcher, anvil_pair, anvil_search_fetch, call, clock, mcp_relay, serve, stream,
};

use crate::support;

async fn mode(base: &str) -> Value {
    let (status, r) = call(base, "SettingsService/GetSettings", json!({})).await;
    assert_eq!(status, 200, "{r}");
    r["settings"]["mode"].clone()
}

async fn set_mode(base: &str, mode: &str) -> (u16, Value) {
    call(base, "SettingsService/SetMode", json!({ "mode": mode })).await
}

async fn set_pair_settings(base: &str) {
    let (status, r) = call(
        base,
        "SettingsService/UpdateSettings",
        json!({"settings": {"pair": {
            "model": "local/fast", "thinking": "low", "maxSearches": 3, "maxFetches": 3
        }}}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
}

fn repo_of(t: &crate::ai_review::T) -> String {
    t.local()["local"]["path"].as_str().unwrap().to_string()
}

/// One chat running on the fake pi, mid-reply.
async fn open_chat(base: &str) -> String {
    let (status, opened) = call(
        base,
        "AgentService/OpenChat",
        json!({ "model": "local/fast" }),
    )
    .await;
    assert_eq!(status, 200, "{opened}");
    let id = opened["chatId"].as_str().unwrap().to_owned();
    let (status, r) = call(
        base,
        "AgentService/Send",
        json!({ "chatId": id, "text": "hello" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    id
}

async fn chat_running(base: &str, id: &str, want: bool) {
    let mut rx = stream(base, "AgentService/WatchChat", json!({ "chatId": id })).await;
    let wait = async {
        while let Some(v) = rx.recv().await {
            if v["running"].as_bool().unwrap_or(false) == want {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .unwrap_or_else(|_| panic!("chat {id} running never became {want}"));
}

/// The current Pair snapshot (one message of WatchPair).
async fn pair_snapshot(a: &Anvil, repo: &str) -> Value {
    let mut rx = stream(&a.base, "PairService/WatchPair", json!({"path": repo})).await;
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("watch answered")
        .expect("a snapshot")
}

async fn pair_running(a: &Anvil, repo: &str) -> Value {
    let mut rx = stream(&a.base, "PairService/WatchPair", json!({"path": repo})).await;
    let wait = async {
        loop {
            let v = rx.recv().await.expect("watch stays open");
            if v.get("running").and_then(Value::as_bool) == Some(true) {
                return v;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("Pair answer is running")
}

async fn pair_until(a: &Anvil, repo: &str, mut ok: impl FnMut(&Value) -> bool) -> Value {
    let mut rx = stream(&a.base, "PairService/WatchPair", json!({"path": repo})).await;
    let wait = async {
        loop {
            let v = rx.recv().await.expect("watch stays open");
            if ok(&v) {
                return v;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .expect("Pair reached the expected state")
}

fn turns(snap: &Value) -> Vec<Value> {
    snap.get("turns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn pair_mode_setting_survives_a_restart_and_defaults_to_assistant() {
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

    let (status, r) = set_mode(&base, "MODE_PAIR").await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["settings"]["mode"], "MODE_PAIR", "{r}");
    assert_eq!(
        r["settings"]["watchedRepos"],
        json!(["rh/anvil"]),
        "SetMode keeps the rest"
    );
    let (status, r) = set_mode(&base, "MODE_UNSPECIFIED").await;
    assert_eq!(status, 400, "{r}");
    let message = r["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("Assistant, Pair or Quiet"),
        "refusal names all three modes: {message}"
    );
    assert_eq!(mode(&base).await, "MODE_PAIR");

    let again = serve(&db).await;
    assert_eq!(mode(&again).await, "MODE_PAIR");
    assert_eq!(set_mode(&again, "MODE_ASSISTANT").await.0, 200);
    assert_eq!(mode(&again).await, "MODE_ASSISTANT");
}

#[tokio::test]
async fn pair_mode_refuses_non_pair_ai_starts() {
    use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let t = crate::ai_review::setup(&[]).await;
    let pr = t.local();
    let repo = repo_of(&t);
    // A non-Pair chat opened before Pair mode, so Send can be tried in Pair mode.
    let (status, chat) = call(
        &t.a.base,
        "AgentService/OpenChat",
        json!({ "model": "local/fast" }),
    )
    .await;
    assert_eq!(status, 200, "{chat}");
    let chat_id = chat["chatId"].as_str().unwrap().to_owned();
    set_pair_settings(&t.a.base).await;

    assert_eq!(set_mode(&t.a.base, "MODE_PAIR").await.0, 200);

    let refused = |method: &'static str, body: Value| {
        let base = t.a.base.clone();
        async move {
            let (status, r) = call(&base, method, body).await;
            assert_ne!(status, 200, "{method} should be refused: {r}");
            let text = r.to_string();
            assert!(text.contains("Pair mode"), "{method}: {text}");
        }
    };

    refused(
        "AiReviewService/StartAiReview",
        json!({"pr": pr, "options": {"model": "local/fast", "prompt": "standard"}}),
    )
    .await;
    refused(
        "GuideService/Generate",
        json!({"pr": pr, "options": {"model": "local/fast", "thinking": "low"}}),
    )
    .await;
    refused("QueueService/BriefOverview", json!({})).await;
    refused("AgentService/OpenChat", json!({ "model": "local/fast" })).await;
    refused(
        "AgentService/Send",
        json!({ "chatId": chat_id, "text": "hello again" }),
    )
    .await;
    refused(
        "GoalService/StartSetup",
        json!({"issueId": "no-such-issue", "kind": "pi"}),
    )
    .await;
    refused(
        "WorkService/SetWorkControl",
        json!({"cwd": repo, "control": "WORK_CONTROL_STARTED"}),
    )
    .await;
    refused(
        "TerminalService/StartTerminal",
        json!({"kind": "claude", "cwd": repo, "prompt": "", "cols": 100, "rows": 30}),
    )
    .await;

    // An MCP tool call is refused too, with Pair mode's refusal.
    let socket = t.dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &t.a.actors).unwrap();
    let token = std::fs::read_to_string(t.dir.path().join("cli/mcp-key")).unwrap();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "issue_list", "arguments": {},
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } });
    let r = mcp_relay(&socket, Some(&token), "sess-1", &body)
        .await
        .unwrap();
    let mcp_text = r["result"]["content"][0]["text"]
        .as_str()
        .or(r["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(mcp_text.contains("Pair mode"), "MCP refusal: {r}");

    // A shell still starts in Pair mode when PTYs are allowed.
    if crate::terminals::may_open_pty() {
        let (status, r) = call(
            &t.a.base,
            "TerminalService/StartTerminal",
            json!({"kind": "shell", "cwd": repo, "prompt": "", "cols": 100, "rows": 30}),
        )
        .await;
        assert_eq!(status, 200, "a shell starts in Pair mode: {r}");
    }

    // No open pi child started from any refused non-Pair start; no prompt was sent.
    assert!(
        t.log("argv.jsonl").is_empty(),
        "no pi started: {:?}",
        t.log("argv.jsonl")
    );
    assert!(
        t.log("prompts.jsonl").is_empty(),
        "no prompt sent: {:?}",
        t.log("prompts.jsonl")
    );

    // Pair's own Ask is allowed in Pair mode.
    let (status, r) = call(
        &t.a.base,
        "PairService/Ask",
        json!({"path": repo, "text": "How do I test this?", "attachments": []}),
    )
    .await;
    assert_eq!(status, 200, "Pair Ask is allowed in Pair mode: {r}");
    let _ = pair_until(&t.a, &repo, |v| {
        v.get("running").and_then(Value::as_bool) != Some(true)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_mode_keeps_pair_answer_and_stops_other_ai() {
    use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let t = crate::ai_review::setup(&[("FAKE_PI_DELAY_MS", "3000".into())]).await;
    let pr = t.local();
    let repo = repo_of(&t);
    let (status, r) = call(
        &t.a.base,
        "SettingsService/UpdateSettings",
        json!({"settings": {
            "modelCalls": {"atOnce": 8},
            "pair": {"model": "local/fast", "thinking": "low", "maxSearches": 3, "maxFetches": 3}
        }}),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    // A running Pair answer.
    let (status, r) = call(
        &t.a.base,
        "PairService/Ask",
        json!({"path": repo, "text": "Think slowly", "attachments": []}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let running = pair_running(&t.a, &repo).await;
    assert_eq!(
        turns(&running).last().unwrap()["state"],
        "PAIR_TURN_STATE_RUNNING"
    );

    // A non-Pair chat running at the same time.
    let chat_id = open_chat(&t.a.base).await;
    chat_running(&t.a.base, &chat_id, true).await;

    // A running Guide.
    let (status, r) = call(
        &t.a.base,
        "GuideService/Generate",
        json!({"pr": pr, "options": {"model": "local/fast", "thinking": "low"}}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let mut guide_rx = stream(&t.a.base, "GuideService/WatchGuide", json!({ "pr": pr })).await;
    let wait_guide = async {
        loop {
            let v = guide_rx.recv().await.unwrap();
            if v.get("writing").is_some() {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait_guide)
        .await
        .expect("guide is writing");

    // A running AI review.
    let (status, r) = call(
        &t.a.base,
        "AiReviewService/StartAiReview",
        json!({"pr": pr, "options": {"model": "local/fast", "prompt": "standard"}}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let mut review_rx = stream(
        &t.a.base,
        "AiReviewService/WatchAiReview",
        json!({ "pr": pr }),
    )
    .await;
    let wait_review = async {
        loop {
            let v = review_rx.recv().await.unwrap();
            if v.get("running").is_some() {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait_review)
        .await
        .expect("review is running");

    // A running Overview briefing.
    let (status, r) = call(&t.a.base, "QueueService/BriefOverview", json!({})).await;
    assert_eq!(status, 200, "{r}");
    let mut queue_rx = stream(&t.a.base, "QueueService/Watch", json!({})).await;
    let wait_overview = async {
        loop {
            let v = queue_rx.recv().await.unwrap();
            if v["snapshot"]["overviewBriefing"]["running"].as_bool() == Some(true) {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait_overview)
        .await
        .expect("overview briefing is running");

    // Switching to Pair stops the other runs and leaves Pair's answer running.
    assert_eq!(set_mode(&t.a.base, "MODE_PAIR").await.0, 200);

    let still = pair_snapshot(&t.a, &repo).await;
    assert_eq!(still["running"].as_bool(), Some(true), "{still}");
    assert_eq!(
        turns(&still).last().unwrap()["state"],
        "PAIR_TURN_STATE_RUNNING"
    );

    chat_running(&t.a.base, &chat_id, false).await;

    let wait_guide_stopped = async {
        loop {
            let v = guide_rx.recv().await.unwrap();
            if v.get("writing").is_none() {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait_guide_stopped)
        .await
        .expect("guide stopped");

    let wait_review_stopped = async {
        loop {
            let v = review_rx.recv().await.unwrap();
            if v.get("running").is_none() {
                return v;
            }
        }
    };
    let settled = tokio::time::timeout(Duration::from_secs(10), wait_review_stopped)
        .await
        .expect("review stopped");
    assert!(settled.get("result").is_none(), "{settled}");

    let wait_overview_stopped = async {
        loop {
            let v = queue_rx.recv().await.unwrap();
            if v["snapshot"]["overviewBriefing"]["running"].as_bool() != Some(true) {
                return v;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait_overview_stopped)
        .await
        .expect("overview briefing stopped");

    // StopPair still ends the kept Pair answer as stopped.
    let (status, r) = call(&t.a.base, "PairService/StopPair", json!({"path": repo})).await;
    assert_eq!(status, 200, "{r}");
    let stopped = pair_until(&t.a, &repo, |v| {
        v.get("running").and_then(Value::as_bool) != Some(true)
    })
    .await;
    assert_eq!(
        turns(&stopped).last().unwrap()["state"],
        "PAIR_TURN_STATE_STOPPED"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_mode_pauses_agent_terminals_and_assistant_relaunches() {
    if !crate::terminals::may_open_pty() {
        return;
    }
    use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let t = crate::ai_review::setup(&[]).await;
    let repo = repo_of(&t);
    let (status, r) = call(
        &t.a.base,
        "SettingsService/UpdateSettings",
        json!({"settings": {"terminals": {"claudeCommand": "sh -c 'sleep 60' fake", "piCommand": ""}}}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let start = |kind: &'static str| {
        let base = t.a.base.clone();
        let repo = repo.clone();
        async move {
            let (status, r) = call(
                &base,
                "TerminalService/StartTerminal",
                json!({"kind": kind, "cwd": repo, "prompt": "", "cols": 100, "rows": 30}),
            )
            .await;
            assert_eq!(status, 200, "{r}");
            r["session"]["id"].as_str().unwrap().to_owned()
        }
    };
    let claude = start("claude").await;
    let shell = start("shell").await;

    // PreviewMode MODE_PAIR lists the agent session under pause, not the shell.
    let mut last = Value::Null;
    for _ in 0..50 {
        let (status, r) = call(
            &t.a.base,
            "SettingsService/PreviewMode",
            json!({"mode": "MODE_PAIR"}),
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
        if ids("pause") == [claude.clone()] {
            last = r;
            break;
        }
        last = r;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        last["pause"].as_array().unwrap().len(),
        1,
        "preview lists the claude session: {last}"
    );
    assert_eq!(last["pause"][0]["id"], claude, "{last}");

    assert_eq!(set_mode(&t.a.base, "MODE_PAIR").await.0, 200);
    let mut rx = stream(&t.a.base, "TerminalService/WatchTerminals", json!({})).await;
    let wait_paused = async {
        loop {
            let v = rx.recv().await.unwrap();
            let sessions = v["sessions"].as_array().cloned().unwrap_or_default();
            let c = sessions.iter().find(|s| s["id"] == claude.as_str());
            let sh = sessions.iter().find(|s| s["id"] == shell.as_str());
            if c.is_some_and(|s| s.get("running").is_none() || s["running"] != true)
                && sh.is_some_and(|s| s["running"] == true)
            {
                return v;
            }
        }
    };
    let paused = tokio::time::timeout(Duration::from_secs(10), wait_paused)
        .await
        .expect("claude paused while shell kept running");
    let sessions = paused["sessions"].as_array().unwrap();
    let c = sessions
        .iter()
        .find(|s| s["id"] == claude.as_str())
        .unwrap();
    assert_ne!(c["running"], true, "claude session paused: {c}");

    // Assistant relaunches the session.
    assert_eq!(set_mode(&t.a.base, "MODE_ASSISTANT").await.0, 200);
    let wait_back = async {
        loop {
            let v = rx.recv().await.unwrap();
            if let Some(s) = v["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == claude.as_str())
                && s["running"] == true
            {
                return v;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait_back)
        .await
        .expect("claude session relaunched in Assistant mode");
}

#[tokio::test(flavor = "multi_thread")]
async fn preview_mode_lists_pause_and_stop_correctly() {
    if !crate::terminals::may_open_pty() {
        return;
    }
    use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let t = crate::ai_review::setup(&[("FAKE_PI_DELAY_MS", "5000".into())]).await;
    let repo = repo_of(&t);
    let (status, r) = call(
        &t.a.base,
        "SettingsService/UpdateSettings",
        json!({"settings": {
            "modelCalls": {"atOnce": 8},
            "terminals": {"claudeCommand": "sh -c 'sleep 60' fake", "piCommand": ""},
            "pair": {"model": "local/fast", "thinking": "low", "maxSearches": 3, "maxFetches": 3}
        }}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    // Assistant preview is empty.
    let (status, r) = call(
        &t.a.base,
        "SettingsService/PreviewMode",
        json!({"mode": "MODE_ASSISTANT"}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert!(r.get("pause").is_none() && r.get("stop").is_none(), "{r}");
    // Unspecified preview is refused.
    let (status, r) = call(
        &t.a.base,
        "SettingsService/PreviewMode",
        json!({"mode": "MODE_UNSPECIFIED"}),
    )
    .await;
    assert_eq!(status, 400, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Choose a mode")
    );

    let (status, r) = call(
        &t.a.base,
        "TerminalService/StartTerminal",
        json!({"kind": "claude", "cwd": repo, "prompt": "", "cols": 100, "rows": 30}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let session = r["session"]["id"].as_str().unwrap().to_owned();
    let (status, r) = call(
        &t.a.base,
        "TerminalService/StartTerminal",
        json!({"kind": "shell", "cwd": repo, "prompt": "", "cols": 100, "rows": 30}),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    let (status, r) = call(
        &t.a.base,
        "PairService/Ask",
        json!({"path": repo, "text": "Slow answer", "attachments": []}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    pair_running(&t.a, &repo).await;
    let chat = open_chat(&t.a.base).await;
    chat_running(&t.a.base, &chat, true).await;

    let mut pair_last = Value::Null;
    let mut quiet_last = Value::Null;
    for _ in 0..50 {
        let (status, pair) = call(
            &t.a.base,
            "SettingsService/PreviewMode",
            json!({"mode": "MODE_PAIR"}),
        )
        .await;
        let (status2, quiet) = call(
            &t.a.base,
            "SettingsService/PreviewMode",
            json!({"mode": "MODE_QUIET"}),
        )
        .await;
        assert_eq!((status, status2), (200, 200), "{pair} {quiet}");
        let stop_has = |r: &Value, needle: &str| {
            r["stop"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c["label"].as_str().unwrap_or_default().contains(needle))
        };
        let pause_has = |r: &Value| {
            r["pause"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c["id"] == session.as_str())
        };
        if stop_has(&pair, &chat)
            && stop_has(&quiet, &chat)
            && pause_has(&pair)
            && pause_has(&quiet)
        {
            let pair_has_pair = pair["stop"].as_array().into_iter().flatten().any(|c| {
                c["label"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("Pair ·")
            });
            let quiet_has_pair = quiet["stop"].as_array().into_iter().flatten().any(|c| {
                c["label"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("Pair ·")
            });
            assert!(!pair_has_pair, "Pair preview stop excludes Pair: {pair}");
            assert!(quiet_has_pair, "Quiet preview stop includes Pair: {quiet}");
            let pause_ids: Vec<&str> = pair["pause"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|i| i["id"].as_str())
                .collect();
            assert_eq!(pause_ids, vec![session.as_str()], "no shell paused: {pair}");
            return;
        }
        pair_last = pair;
        quiet_last = quiet;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!(
        "preview never listed the Pair/chat/session once each: pair={pair_last} quiet={quiet_last}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn quiet_mode_stops_a_running_pair_answer_visibly() {
    let t = crate::ai_review::setup(&[("FAKE_PI_DELAY_MS", "5000".into())]).await;
    let repo = repo_of(&t);
    set_pair_settings(&t.a.base).await;
    let (status, r) = call(
        &t.a.base,
        "PairService/Ask",
        json!({"path": repo, "text": "Slow answer", "attachments": []}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    pair_running(&t.a, &repo).await;

    assert_eq!(set_mode(&t.a.base, "MODE_QUIET").await.0, 200);
    let stopped = pair_until(&t.a, &repo, |v| {
        v.get("running").and_then(Value::as_bool) != Some(true)
            && turns(v)
                .last()
                .is_some_and(|t| t["state"] == "PAIR_TURN_STATE_STOPPED")
    })
    .await;
    assert_eq!(
        turns(&stopped).last().unwrap()["state"],
        "PAIR_TURN_STATE_STOPPED",
        "Quiet stops Pair as stopped, not error: {stopped}"
    );
    assert_ne!(
        turns(&stopped).last().unwrap()["state"],
        "PAIR_TURN_STATE_ERROR"
    );

    let (status, r) = call(
        &t.a.base,
        "PairService/Ask",
        json!({"path": repo, "text": "Again", "attachments": []}),
    )
    .await;
    assert_ne!(status, 200, "{r}");
    assert!(r.to_string().contains("Quiet mode"), "{r}");
}

struct FakeEngine;

impl EngineSet for FakeEngine {
    fn search(
        &self,
        engine: Engine,
        query: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        let outcome = Outcome::Answered(vec![RawResult {
            title: format!("{} for {query}", engine.name()),
            url: "https://example.com/result".into(),
            snippet: "A result".into(),
        }]);
        Box::pin(async move { outcome })
    }
}

#[tokio::test]
async fn search_works_in_pair_and_quiet_modes() {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(1_795_000_000_000);
    let a = anvil_search_fetch(
        &dir.path().join("search.db"),
        now,
        Arc::new(FakeEngine),
        Arc::new(OfflineFetcher),
    )
    .await;
    for mode in ["MODE_PAIR", "MODE_QUIET"] {
        assert_eq!(set_mode(&a.base, mode).await.0, 200);
        let r = a
            .call("SearchService/Search", json!({"query": "rust std"}))
            .await;
        let results = r["results"].as_array().cloned().unwrap_or_default();
        assert!(!results.is_empty(), "Search still answers in {mode}: {r}");
    }
}

/// A briefed PR keeps its earlier briefing when Pair mode stops a new run: the run is cleared as a cancel, not stored
/// as a failed briefing with Pair mode's refusal as its error.
#[tokio::test(flavor = "multi_thread")]
async fn pair_mode_stops_a_running_pr_briefing_and_keeps_the_earlier_one() {
    const DIFF: &str = "diff --git a/src/main.ts b/src/main.ts\nindex 1111111..2222222 100644\n--- a/src/main.ts\n\
+++ b/src/main.ts\n@@ -1,1 +1,1 @@\n-return 1;\n+return 3;\n";
    let dir = tempfile::tempdir().unwrap();
    let (forge_url, forge) = support::start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![support::pr(
            &forge_url,
            "o/r",
            1,
            "ana",
            "2026-11-16T10:00:00Z",
            "h1",
        )];
        f.search
            .insert("review_requested", vec![support::key("o/r", 1)]);
        f.diffs.insert(support::key("o/r", 1), DIFF.into());
    }
    let agent_dir = dir.path().join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fake-pi/models.json"
        ),
        agent_dir.join("models.json"),
    )
    .unwrap();
    let path = |name: &str| dir.path().join(name).display().to_string();
    let config = PiConfig {
        bin: concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fake-pi/fake-pi.mjs"
        )
        .into(),
        agent_dir,
        env: vec![
            ("FAKE_PI_PROMPTS".into(), path("prompts.jsonl")),
            ("FAKE_PI_LOG".into(), path("argv.jsonl")),
            ("FAKE_PI_DELAY_MS".into(), "800".into()),
        ],
        timeout: Duration::from_secs(5),
    };
    let (now, _) = clock(1_795_000_000_000);
    let a = anvil_pair(
        &dir.path().join("pair.db"),
        now,
        Arc::new(FakeEngine),
        Arc::new(OfflineFetcher),
        Some(config),
    )
    .await;
    a.sign_in(&forge_url).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({"settings": {
            "forgejoBaseUrl": forge_url,
            "prInactivityDays": 30,
            "briefings": {"model": "local/fast", "thinking": "low"}
        }}),
    )
    .await;
    let snap = a
        .snapshot(|s| support::idle(s) && support::rows(s).len() == 1)
        .await;
    let url = support::rows(&snap)[0].clone();

    // First briefing completes and stays stored.
    a.call("QueueService/Brief", json!({"url": url})).await;
    let done = a
        .snapshot(|s| {
            s["briefings"]["running"] != true
                && s["rows"]
                    .as_array()
                    .and_then(|r| r.first())
                    .is_some_and(|r| r["briefing"]["status"] == "ready")
        })
        .await;
    let earlier = done["rows"].as_array().unwrap()[0]["briefing"].clone();
    let summary = earlier["summary"].as_str().unwrap_or_default().to_owned();
    assert!(!summary.is_empty(), "{earlier}");
    assert!(earlier.get("error").is_none(), "{earlier}");

    // A second run starts; the mode's Pair push stops its quick run with PAIR_REFUSAL. The run must end as a cancel
    // and keep the earlier briefing, not store the refusal as a failed briefing.
    a.call("QueueService/Brief", json!({"url": url})).await;
    a.snapshot(|s| s["briefings"]["running"] == true).await;
    a.actors
        .settings
        .send(anvil_server::actors::SetMode(
            anvil_server::actors::Mode::Pair,
        ))
        .await
        .unwrap()
        .unwrap();
    let stopped = a.snapshot(|s| s["briefings"]["running"] != true).await;
    let briefing = &stopped["rows"].as_array().unwrap()[0]["briefing"];
    assert_eq!(briefing["status"], "ready", "{briefing}");
    assert_eq!(briefing["summary"], summary, "the earlier briefing stayed");
    assert!(
        briefing["error"].as_str().unwrap_or_default().is_empty(),
        "Pair mode's refusal is not stored as an error: {briefing}"
    );
}
