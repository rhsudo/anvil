//! G7b: briefings against the mock Forgejo and the fake pi (`tests/fake-pi/fake-pi.mjs`, `briefing-reply.txt` and
//! `daily-reply.txt`). The donor's `workbench-service.test.ts` briefing cases test its automatic queue, daily budget,
//! provider pauses and deferrals; Anvil briefs only when asked, so these cases follow the user's design instead:
//! Brief all briefs what is missing or out of date, then writes the daily briefing.

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anvil_server::ai::agent::PiConfig;
use anvil_server::ai::briefings::Briefings;
use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/fake-pi.mjs"
);
const MODELS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/models.json"
);
const DIFF: &str = "diff --git a/src/main.ts b/src/main.ts\nindex 1111111..2222222 100644\n--- a/src/main.ts\n\
+++ b/src/main.ts\n@@ -1,1 +1,1 @@\n-return 1;\n+return 3;\n";

struct Setup {
    a: Anvil,
    briefings: Briefings,
    forge: Shared,
    prompts: PathBuf,
    argv: PathBuf,
    dir: tempfile::TempDir,
}

/// Anvil with two PRs in its queue and briefings written by the fake pi (`replies`: briefing answers in order).
async fn setup(replies: Option<&[&str]>, env: &[(&str, &str)]) -> Setup {
    setup_with(replies, env, true).await
}

async fn setup_with(replies: Option<&[&str]>, env: &[(&str, &str)], model: bool) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let (forge_url, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&forge_url, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1"),
            pr(&forge_url, "o/r", 2, "bo", "2026-11-16T09:00:00Z", "k1"),
        ];
        f.search
            .insert("review_requested", vec![key("o/r", 1), key("o/r", 2)]);
        for n in [1, 2] {
            f.diffs.insert(key("o/r", n), DIFF.into());
        }
    }
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    if model {
        a.call(
            "SettingsService/UpdateSettings",
            json!({"settings": {"forgejoBaseUrl": forge_url, "prInactivityDays": 30,
                "briefings": {"model": "local/fast", "thinking": "low"}}}),
        )
        .await;
    }
    a.snapshot(|s| idle(s) && rows(s).len() == 2).await;
    let agent_dir = dir.path().join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    let path = |p: &Path| p.display().to_string();
    let mut vars = vec![
        (
            "FAKE_PI_PROMPTS".to_string(),
            path(&dir.path().join("prompts.jsonl")),
        ),
        (
            "FAKE_PI_LOG".to_string(),
            path(&dir.path().join("argv.jsonl")),
        ),
    ];
    if let Some(replies) = replies {
        let file = dir.path().join("replies.txt");
        std::fs::write(&file, replies.join("\n=====\n")).unwrap();
        vars.push(("FAKE_PI_REPLIES".into(), path(&file)));
        vars.push((
            "FAKE_PI_REPLIES_N".into(),
            path(&dir.path().join("replies.n")),
        ));
    }
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let agent = a.actors.agent.with_config(PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vars,
        timeout: Duration::from_secs(5),
    });
    Setup {
        briefings: a.actors.briefings.with_agent(agent),
        a,
        forge,
        prompts: dir.path().join("prompts.jsonl"),
        argv: dir.path().join("argv.jsonl"),
        dir,
    }
}

fn read_lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn running(s: &Value) -> bool {
    s["briefings"]["running"] == true
}

fn row(s: &Value, n: u64) -> &Value {
    s["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["member"]["number"] == n)
        .unwrap()
}

#[tokio::test]
async fn brief_all_briefs_every_row_then_writes_the_daily_briefing() {
    let s = setup(None, &[]).await;
    let before = s.a.snapshot(|_| true).await;
    assert_eq!(before["briefings"]["toBrief"], 2);
    assert_eq!(before["briefings"]["none"], 2);

    s.briefings.brief_all().await.unwrap();
    let v =
        s.a.snapshot(|v| !running(v) && v["daily"].is_object())
            .await;
    for n in [1, 2] {
        let b = &row(&v, n)["briefing"];
        assert_eq!(b["status"], "ready", "{b}");
        assert_eq!(
            b["summary"],
            "Uploads now retry three times before giving up."
        );
        assert_eq!(b["systems"], json!(["uploads", "retry policy"]));
        assert_eq!(b["model"], "local/fast");
        assert!(b["stale"].is_null());
    }
    assert_eq!(v["briefings"]["ready"], 2);
    assert!(v["briefings"]["toBrief"].is_null());
    // The daily briefing keeps only PRs it was given, each linked to its row.
    let daily = &v["daily"];
    assert_eq!(daily["prs"], 2);
    assert_eq!(daily["items"].as_array().unwrap().len(), 1, "{daily}");
    assert_eq!(daily["items"][0]["url"], row(&v, 1)["member"]["url"]);

    let prompts = read_lines(&s.prompts);
    assert_eq!(prompts.len(), 3, "two briefings and the daily briefing");
    // The daily briefing reads the briefings, not the diffs.
    assert!(!prompts[2]["prompt"].as_str().unwrap().contains("return 3"));
    for run in read_lines(&s.argv) {
        let argv = run["argv"].to_string();
        assert!(
            argv.contains("--no-tools") && argv.contains("\"low\""),
            "{argv}"
        );
    }
}

#[tokio::test]
async fn a_second_brief_all_briefs_nothing_and_only_writes_the_daily_briefing() {
    let s = setup(None, &[]).await;
    s.briefings.brief_all().await.unwrap();
    let v =
        s.a.snapshot(|v| !running(v) && v["daily"].is_object())
            .await;
    let first = v["daily"]["writtenMs"].clone();
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| !running(v) && v["daily"]["writtenMs"] != first)
        .await;
    assert_eq!(read_lines(&s.prompts).len(), 4);
}

#[tokio::test]
async fn a_new_commit_marks_the_briefing_out_of_date_and_only_that_pr_is_briefed_again() {
    let s = setup(None, &[]).await;
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| !running(v) && v["daily"].is_object())
        .await;
    {
        let mut f = s.forge.lock().unwrap();
        f.prs[1]["head"]["sha"] = json!("k2");
        f.prs[1]["updated_at"] = json!("2026-11-16T11:00:00Z");
    }
    s.a.call("QueueService/Refresh", json!({})).await;
    let v =
        s.a.snapshot(|v| row(v, 2)["briefing"]["stale"] == true)
            .await;
    assert!(row(&v, 1)["briefing"]["stale"].is_null());
    assert_eq!(v["briefings"]["toBrief"], 1);
    assert_eq!(v["briefings"]["stale"], 1);
    // The Out of date filter shows it alone.
    s.a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"briefing": "stale"}}),
    )
    .await;
    let v = s.a.snapshot(|v| rows(v).len() == 1).await;
    assert_eq!(row(&v, 2)["briefing"]["stale"], true);
    s.a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"briefing": "all"}}),
    )
    .await;
    s.a.snapshot(|v| rows(v).len() == 2).await;

    s.briefings.brief_all().await.unwrap();
    let v =
        s.a.snapshot(|v| !running(v) && v["briefings"]["stale"].is_null())
            .await;
    assert_eq!(v["briefings"]["ready"], 2);
    let prompts = read_lines(&s.prompts);
    assert_eq!(
        prompts.len(),
        5,
        "3, then one briefing and the daily briefing"
    );
    assert!(prompts[3]["prompt"].as_str().unwrap().contains("pulls/2"));
}

#[tokio::test]
async fn an_unreadable_answer_fails_that_pr_and_the_run_goes_on() {
    let s = setup(
        Some(&[
            "no block here",
            "<anvil-briefing:{NONCE}>{\"summary\": \"Second.\"}</anvil-briefing:{NONCE}>",
        ]),
        &[],
    )
    .await;
    s.briefings.brief_all().await.unwrap();
    let v =
        s.a.snapshot(|v| !running(v) && v["daily"].is_object())
            .await;
    let first = &row(&v, 1)["briefing"];
    assert_eq!(first["status"], "failed");
    assert!(
        first["error"]
            .as_str()
            .unwrap()
            .contains("no complete briefing block")
    );
    assert_eq!(row(&v, 2)["briefing"]["summary"], "Second.");
    assert_eq!(v["briefings"]["failed"], 1);
    // Brief all tries a failed PR again.
    assert_eq!(v["briefings"]["toBrief"], 1);
}

#[tokio::test]
async fn brief_on_one_row_writes_no_daily_briefing_and_survives_a_restart() {
    let s = setup(None, &[]).await;
    let url = row(&s.a.snapshot(|_| true).await, 2)["member"]["url"]
        .as_str()
        .unwrap()
        .to_string();
    s.briefings.brief(&url).await.unwrap();
    let v =
        s.a.snapshot(|v| !running(v) && row(v, 2)["briefing"]["status"] == "ready")
            .await;
    assert!(v["daily"].is_null());
    assert!(row(&v, 1)["briefing"].is_null());
    assert_eq!(read_lines(&s.prompts).len(), 1);

    // A new Anvil on the same database shows it again.
    let (now, _) = clock(NOW);
    let b = anvil(&s.dir.path().join("a.db"), now).await;
    b.call("QueueService/Refresh", json!({})).await;
    let v = b
        .snapshot(|v| idle(v) && rows(v).len() == 2 && row(v, 2)["briefing"].is_object())
        .await;
    assert_eq!(row(&v, 2)["briefing"]["status"], "ready");
}

#[tokio::test]
async fn cancel_stops_the_run_and_keeps_what_was_written() {
    let s = setup(None, &[("FAKE_PI_DELAY_MS", "400")]).await;
    s.briefings.brief_all().await.unwrap();
    let v =
        s.a.snapshot(|v| running(v) && row(v, 1)["briefing"]["status"] == "generating")
            .await;
    assert_eq!(row(&v, 2)["briefing"]["status"], "queued");
    assert!(s.briefings.brief_all().await.is_err(), "one run at a time");
    s.briefings.cancel().await.unwrap();
    let v = s.a.snapshot(|v| !running(v)).await;
    assert!(row(&v, 1)["briefing"].is_null());
    assert!(row(&v, 2)["briefing"].is_null());
    assert!(v["daily"].is_null());
}

#[tokio::test]
async fn with_no_model_saved_anywhere_briefings_use_pis_first_model() {
    let s = setup_with(None, &[], false).await;
    s.briefings.brief_all().await.unwrap();
    let v =
        s.a.snapshot(|v| !running(v) && v["daily"].is_object())
            .await;
    assert_eq!(row(&v, 1)["briefing"]["status"], "ready", "{}", row(&v, 1));
    assert_eq!(row(&v, 1)["briefing"]["model"], "local/fast");
    assert_eq!(v["daily"]["model"], "local/fast");
}

#[tokio::test]
async fn going_quiet_stops_a_briefing_run() {
    let s = setup(None, &[("FAKE_PI_DELAY_MS", "1500")]).await;
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| running(v) && row(v, 1)["briefing"]["status"] == "generating")
        .await;
    let (status, r) = call(
        &s.a.base,
        "SettingsService/SetMode",
        json!({"mode": "MODE_QUIET"}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let v = s.a.snapshot(|v| !running(v)).await;
    assert!(row(&v, 1)["briefing"].is_null(), "{}", row(&v, 1));
    assert!(row(&v, 2)["briefing"].is_null(), "{}", row(&v, 2));
    assert!(v["daily"].is_null());
}
