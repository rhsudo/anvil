//! G7b: briefings against the mock Forgejo and the fake pi (`tests/fake-pi/fake-pi.mjs`, `briefing-reply.txt` and
//! `overview-reply.txt`). The donor's `workbench-service.test.ts` briefing cases test its automatic queue, daily budget,
//! provider pauses and deferrals; Anvil briefs only when asked, so these cases follow the user's design instead:
//! Brief all briefs what is missing or out of date; the Overview's briefing replaced the daily one.

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anvil_core::ai::briefing::Window;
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
    Setup {
        briefings: fake_pi(&a, dir.path(), replies, env),
        a,
        forge,
        prompts: dir.path().join("prompts.jsonl"),
        argv: dir.path().join("argv.jsonl"),
        dir,
    }
}

/// Anvil's briefings written by the fake pi, which records its prompts and argv in `dir` (`replies`: answers in order).
fn fake_pi(a: &Anvil, dir: &Path, replies: Option<&[&str]>, env: &[(&str, &str)]) -> Briefings {
    let agent_dir = dir.join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    let path = |p: &Path| p.display().to_string();
    let mut vars = vec![
        (
            "FAKE_PI_PROMPTS".to_string(),
            path(&dir.join("prompts.jsonl")),
        ),
        ("FAKE_PI_LOG".to_string(), path(&dir.join("argv.jsonl"))),
    ];
    if let Some(replies) = replies {
        let file = dir.join("replies.txt");
        std::fs::write(&file, replies.join("\n=====\n")).unwrap();
        vars.push(("FAKE_PI_REPLIES".into(), path(&file)));
        vars.push(("FAKE_PI_REPLIES_N".into(), path(&dir.join("replies.n"))));
    }
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let agent = a.actors.agent.with_config(PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vars,
        timeout: Duration::from_secs(5),
    });
    a.actors.briefings.with_agent(agent)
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
async fn brief_all_briefs_every_row_and_writes_no_daily_briefing() {
    let s = setup(None, &[]).await;
    let before = s.a.snapshot(|_| true).await;
    assert_eq!(before["briefings"]["toBrief"], 2);
    assert_eq!(before["briefings"]["none"], 2);

    s.briefings.brief_all().await.unwrap();
    let v = s.a.snapshot(|v| !running(v)).await;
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
    assert!(v["daily"].is_null());
    assert_eq!(
        read_lines(&s.prompts).len(),
        2,
        "two briefings, nothing more"
    );
    for run in read_lines(&s.argv) {
        let argv = run["argv"].to_string();
        assert!(
            argv.contains("--no-tools") && argv.contains("\"low\""),
            "{argv}"
        );
    }
}

#[tokio::test]
async fn a_briefing_never_sends_a_secret() {
    let s = setup(None, &[]).await;
    let key_ = ["AK", "IA", &"Q".repeat(16)].concat();
    let diff = format!(
        "{DIFF}diff --git a/.env b/.env\nnew file mode 100644\nindex 0000000..2222222\n--- /dev/null\n+++ b/.env\n\
         @@ -0,0 +1,1 @@\n+PASSWORD=hunter2\n\
         diff --git a/src/key.ts b/src/key.ts\nindex 1111111..2222222 100644\n--- a/src/key.ts\n+++ b/src/key.ts\n\
         @@ -1,1 +1,1 @@\n-a\n+{key_}\n"
    );
    s.forge.lock().unwrap().diffs.insert(key("o/r", 1), diff);
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| !running(v)).await;
    let sent = std::fs::read_to_string(&s.prompts).unwrap();
    assert!(sent.contains("return 3;"), "the code is sent: {sent}");
    assert!(!sent.contains("hunter2") && !sent.contains(&key_), "{sent}");
    assert!(
        sent.contains("Secret-like file name (.env*)") && sent.contains("src/key.ts"),
        "the model is told what it was not shown: {sent}"
    );
}

#[tokio::test]
async fn a_second_brief_all_briefs_nothing() {
    let s = setup(None, &[]).await;
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| !running(v)).await;
    s.briefings.brief_all().await.unwrap();
    let v = s.a.snapshot(|v| !running(v)).await;
    assert!(v["daily"].is_null());
    assert_eq!(read_lines(&s.prompts).len(), 2);
}

#[tokio::test]
async fn a_new_commit_marks_the_briefing_out_of_date_and_only_that_pr_is_briefed_again() {
    let s = setup(None, &[]).await;
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| !running(v)).await;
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
    assert_eq!(prompts.len(), 3, "2, then one briefing");
    assert!(prompts[2]["prompt"].as_str().unwrap().contains("pulls/2"));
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
    let v = s.a.snapshot(|v| !running(v)).await;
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
    let v = s.a.snapshot(|v| !running(v)).await;
    assert_eq!(row(&v, 1)["briefing"]["status"], "ready", "{}", row(&v, 1));
    assert_eq!(row(&v, 1)["briefing"]["model"], "local/fast");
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

// The Overview's briefing: a report from every owner, no forge needed.

const DAY: i64 = 24 * 60 * 60 * 1000;

/// Anvil with no forge and no sign-in.
async fn local_anvil() -> (Anvil, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    (anvil(&dir.path().join("a.db"), now).await, dir)
}

async fn sql(a: &Anvil, q: &str) {
    sqlx::query(q).execute(&a.actors.pool).await.unwrap();
}

/// Project ANVI, issue `i1` (ANVI-12, open) and `u1` (ANVI-13, urgent) in `/r`, and a running goal `parser-goal`.
async fn seed(a: &Anvil) {
    for q in [
        "INSERT INTO projects (id, name, prefix, next_n, created_ms) VALUES (1, 'Anvil', 'ANVI', 20, 0)",
        "INSERT INTO issues (id, cwd, repo, session_id, kind, title, body, progress, created_ms, updated_ms, type, \
         state, project_id, key_n) VALUES \
         ('i1', '/r', '/r', '', 'claude', 'Fix the parser', 'x', 'saved', 0, 0, 'work', 'open', 1, 12), \
         ('u1', '/r', '/r', '', 'claude', 'Hot fire', 'x', 'saved', 0, 0, 'work', 'open', 1, 13)",
        "INSERT INTO issue_planning (issue_id, priority) VALUES ('u1', 'urgent')",
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) VALUES \
         ('g1', 'i1', 'parser-goal', 'Parse it', '/r', 'claude', 'ready', 0, 0)",
        "INSERT INTO goal_groups (goal_id, n, title, state, session_id, pr_url) VALUES ('g1', 1, 'G', 'running', '', '')",
    ] {
        sql(a, q).await;
    }
}

async fn event(a: &Anvil, at: i64, subject: &str, id: &str, action: &str) {
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, 'reader', '', ?, ?, ?, 'null', '{}')",
    )
    .bind(at)
    .bind(subject)
    .bind(id)
    .bind(action)
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

fn has_ref(r: &anvil_server::ai::overview_report::Report, text: &str, href: &str) -> bool {
    r.refs.iter().any(|x| x.text == text && x.href == href)
}

#[tokio::test]
async fn overview_report_names_issues_goals_and_urgent_issues_by_their_refs() {
    let (a, _dir) = local_anvil().await;
    seed(&a).await;
    event(&a, NOW - 60_000, "issue", "i1", "created").await;
    let r = a
        .actors
        .briefings
        .overview_report(Window::Day)
        .await
        .unwrap();
    let t = &r.text;
    assert!(
        t.contains("reader created: ANVI-12 \"Fix the parser\""),
        "{t}"
    );
    assert!(
        t.contains("goal parser-goal \"Parse it\": group 1 of 1"),
        "{t}"
    );
    assert!(t.contains("- urgent [r] ANVI-13 \"Hot fire\""), "{t}");
    assert!(
        t.contains("# Numbers") && t.contains("Open issues 2"),
        "{t}"
    );
    assert!(has_ref(&r, "ANVI-12", "/local/issue?id=i1"), "{:?}", r.refs);
    assert!(has_ref(&r, "ANVI-13", "/local/issue?id=u1"), "{:?}", r.refs);
    assert!(
        has_ref(&r, "parser-goal", "/local/goal?id=g1"),
        "{:?}",
        r.refs
    );
    assert_eq!((r.from_ms, r.now), (NOW - DAY, NOW));
}

#[tokio::test]
async fn overview_report_covers_only_its_window() {
    let (a, _dir) = local_anvil().await;
    seed(&a).await;
    event(&a, NOW - 2 * DAY, "issue", "i1", "renamed").await;
    event(&a, NOW - 5 * DAY, "issue", "i1", "created").await;
    event(&a, NOW - 2 * DAY, "goal", "g1", "progress").await;
    event(&a, NOW - 5 * DAY, "goal", "g1", "setup").await;
    let shown = |t: &str| {
        (
            t.contains("renamed: ANVI-12"),
            t.contains("created: ANVI-12"),
            t.contains("progress: goal parser-goal"),
            t.contains("setup: goal parser-goal"),
        )
    };
    let report = |w| {
        let b = a.actors.briefings.clone();
        async move { b.overview_report(w).await.unwrap().text }
    };
    let day = report(Window::Day).await;
    assert_eq!(shown(&day), (false, false, false, false), "{day}");
    let three = report(Window::ThreeDays).await;
    assert_eq!(shown(&three), (true, false, true, false), "{three}");
    let week = report(Window::Week).await;
    assert_eq!(shown(&week), (true, true, true, true), "{week}");
    // With no briefing yet, since the last one is 24 hours.
    let since = a
        .actors
        .briefings
        .overview_report(Window::SinceLast)
        .await
        .unwrap();
    assert_eq!(since.from_ms, NOW - DAY);
    assert_eq!(shown(&since.text), (false, false, false, false));
}

/// Anvil with no forge, seeded, its briefings model set, and the fake pi writing.
struct Local {
    a: Anvil,
    briefings: Briefings,
    clock: std::sync::Arc<std::sync::atomic::AtomicI64>,
    prompts: PathBuf,
    argv: PathBuf,
    _dir: tempfile::TempDir,
}

async fn local_setup(replies: Option<&[&str]>, env: &[(&str, &str)]) -> Local {
    let dir = tempfile::tempdir().unwrap();
    let (now, clock) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    seed(&a).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({"settings": {"prInactivityDays": 30,
            "briefings": {"model": "local/fast", "thinking": "low"}}}),
    )
    .await;
    Local {
        briefings: fake_pi(&a, dir.path(), replies, env),
        a,
        clock,
        prompts: dir.path().join("prompts.jsonl"),
        argv: dir.path().join("argv.jsonl"),
        _dir: dir,
    }
}

/// An int64 as proto JSON writes it (a string).
fn ms(v: &Value) -> i64 {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or(v.as_i64())
        .unwrap_or(0)
}

fn overview(s: &Value) -> &Value {
    &s["overviewBriefing"]
}

/// The run is over: not running, and written at `written` or with an error.
fn settled(s: &Value) -> bool {
    overview(s)["running"] != true
}

#[tokio::test]
async fn overview_runs_with_no_forge_and_no_prs_and_links_only_the_reports_refs() {
    let l = local_setup(None, &[]).await;
    l.briefings.brief_overview(Window::Day).await.unwrap();
    let v =
        l.a.snapshot(|v| settled(v) && ms(&overview(v)["writtenMs"]) > 0)
            .await;
    let o = overview(&v);
    assert!(o["error"].is_null(), "{o}");
    assert_eq!(o["window"], "BRIEFING_WINDOW_DAY");
    assert_eq!(o["chosen"], "BRIEFING_WINDOW_DAY");
    assert_eq!(ms(&o["fromMs"]), NOW - DAY);
    assert_eq!(ms(&o["writtenMs"]), NOW);
    assert_eq!(o["model"], "local/fast");
    assert_eq!(o["priorities"][0]["why"], "It is urgent.");
    let html = o["html"].as_str().unwrap();
    let at = |h: &str| {
        html.find(h)
            .unwrap_or_else(|| panic!("{h} missing in {html}"))
    };
    let order = [
        at(">In short<"),
        at(">What happened<"),
        at(">Now<"),
        at(">Next 24 hours<"),
        at(">Proposed priorities<"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{html}");
    // The report's first key is the urgent issue's: linked to its page. The agent's URLs are not links.
    assert!(html.contains("href=\"/local/issue?id=u1\""), "{html}");
    assert!(html.contains(">ANVI-13</a>"), "{html}");
    assert!(html.contains("https://example.com/x"), "{html}");
    assert!(!html.contains("href=\"https"), "{html}");

    let prompts = read_lines(&l.prompts);
    assert_eq!(prompts.len(), 1);
    let prompt = prompts[0]["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("# Numbers") && prompt.contains("ANVI-13"),
        "{prompt}"
    );
    // The same stripped-down agent and model as PR briefings: no tools, the briefings model.
    let argv = read_lines(&l.argv);
    assert_eq!(argv.len(), 1);
    let argv = argv[0]["argv"].to_string();
    assert!(argv.contains("--no-tools"), "{argv}");
    assert!(
        argv.contains("local/fast") && argv.contains("\"low\""),
        "{argv}"
    );
}

#[tokio::test]
async fn overview_since_last_starts_at_the_stored_briefing() {
    let l = local_setup(None, &[]).await;
    l.briefings.brief_overview(Window::Week).await.unwrap();
    l.a.snapshot(|v| settled(v) && ms(&overview(v)["writtenMs"]) == NOW)
        .await;
    let later = NOW + 3_600_000;
    l.clock.store(later, std::sync::atomic::Ordering::SeqCst);
    l.briefings.brief_overview(Window::SinceLast).await.unwrap();
    let v =
        l.a.snapshot(|v| settled(v) && ms(&overview(v)["writtenMs"]) == later)
            .await;
    assert_eq!(overview(&v)["window"], "BRIEFING_WINDOW_SINCE_LAST");
    assert_eq!(ms(&overview(&v)["fromMs"]), NOW);
    let prompts = read_lines(&l.prompts);
    assert!(
        prompts[1]["prompt"]
            .as_str()
            .unwrap()
            .contains("since the last briefing")
    );
}

#[tokio::test]
async fn overview_an_unreadable_answer_keeps_the_old_briefing_and_says_why() {
    let good = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fake-pi/overview-reply.txt"
    ))
    .unwrap();
    let l = local_setup(Some(&[&good, "no block here"]), &[]).await;
    l.briefings.brief_overview(Window::Day).await.unwrap();
    let v =
        l.a.snapshot(|v| settled(v) && ms(&overview(v)["writtenMs"]) > 0)
            .await;
    let first = overview(&v).clone();
    l.briefings.brief_overview(Window::Week).await.unwrap();
    let v =
        l.a.snapshot(|v| settled(v) && overview(v)["error"].is_string())
            .await;
    let o = overview(&v);
    assert!(
        o["error"]
            .as_str()
            .unwrap()
            .contains("no complete briefing block"),
        "{o}"
    );
    assert_eq!(o["html"], first["html"]);
    assert_eq!(o["writtenMs"], first["writtenMs"]);
    assert_eq!(o["window"], "BRIEFING_WINDOW_DAY");
    assert_eq!(o["chosen"], "BRIEFING_WINDOW_WEEK");
}

#[tokio::test]
async fn overview_stop_keeps_the_old_briefing() {
    let l = local_setup(None, &[("FAKE_PI_DELAY_MS", "300")]).await;
    l.briefings.brief_overview(Window::Day).await.unwrap();
    let v =
        l.a.snapshot(|v| settled(v) && ms(&overview(v)["writtenMs"]) > 0)
            .await;
    let first = overview(&v).clone();
    l.briefings.brief_overview(Window::Week).await.unwrap();
    let v =
        l.a.snapshot(|v| overview(v)["running"] == true && overview(v)["chatId"].is_string())
            .await;
    assert!(
        overview(&v)["chatId"]
            .as_str()
            .unwrap()
            .starts_with("overview-")
    );
    assert!(
        l.briefings.brief_overview(Window::Day).await.is_err(),
        "one run at a time"
    );
    l.briefings.cancel_overview().await.unwrap();
    let v = l.a.snapshot(settled).await;
    let o = overview(&v);
    assert_eq!(o["error"], "Stopped.");
    assert!(o["chatId"].is_null(), "{o}");
    assert_eq!(o["html"], first["html"]);
    assert_eq!(o["writtenMs"], first["writtenMs"]);
    // The stopped run writes nothing later either.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let stored: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'overview_briefing'")
            .fetch_optional(&l.a.actors.pool)
            .await
            .unwrap();
    let stored: Value = serde_json::from_str(&stored.unwrap()).unwrap();
    assert_eq!(stored["window"], "day");
}

#[tokio::test]
async fn overview_shows_its_chat_only_once_it_is_open() {
    // The Overview's log watches the chat as soon as it is shown: one not open yet reads "no chat".
    let l = local_setup(None, &[("FAKE_PI_DELAY_MS", "300")]).await;
    l.briefings.brief_overview(Window::Day).await.unwrap();
    let v = l.a.snapshot(|v| overview(v)["chatId"].is_string()).await;
    let chat = overview(&v)["chatId"].as_str().unwrap();
    assert!(
        l.a.actors.agent.is_open(chat).await.unwrap(),
        "{chat} shown before it was open"
    );
    l.a.snapshot(settled).await;
}

#[tokio::test]
async fn overview_nothing_runs_without_a_request() {
    let l = local_setup(None, &[]).await;
    // As long as a run would take to start and answer.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!l.prompts.exists() && !l.argv.exists(), "pi ran unasked");
    let stored: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'overview_briefing'")
            .fetch_optional(&l.a.actors.pool)
            .await
            .unwrap();
    assert!(stored.is_none());
}

#[tokio::test]
async fn overview_refused_in_quiet_mode() {
    let l = local_setup(None, &[]).await;
    l.a.call("SettingsService/SetMode", json!({"mode": "MODE_QUIET"}))
        .await;
    assert!(l.briefings.brief_overview(Window::Day).await.is_err());
    let refused =
        l.a.refused(
            "QueueService/BriefOverview",
            json!({"window": "BRIEFING_WINDOW_WEEK"}),
        )
        .await;
    assert!(!refused.is_empty());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !l.prompts.exists() && !l.argv.exists(),
        "pi ran in Quiet mode"
    );
}

#[tokio::test]
async fn overview_leaves_pr_briefings_alone() {
    let s = setup(None, &[]).await;
    s.briefings.brief_overview(Window::Day).await.unwrap();
    let v =
        s.a.snapshot(|v| settled(v) && ms(&overview(v)["writtenMs"]) > 0)
            .await;
    assert!(overview(&v)["error"].is_null(), "{}", overview(&v));
    assert!(row(&v, 1)["briefing"].is_null());
    assert!(row(&v, 2)["briefing"].is_null());
    assert!(v["daily"].is_null());
    assert!(!running(&v));
    assert_eq!(read_lines(&s.prompts).len(), 1);
    let briefed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM briefings")
        .fetch_one(&s.a.actors.pool)
        .await
        .unwrap();
    assert_eq!(briefed, 0);
    // Brief all still runs beside it.
    s.briefings.brief_all().await.unwrap();
    s.a.snapshot(|v| !running(v)).await;
}

async fn ledger(a: &Anvil, at: i64, subject: &str, id: &str, action: &str, to: &str) {
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, 'system', 'forgejo', ?, ?, ?, 'null', ?)",
    )
    .bind(at)
    .bind(subject)
    .bind(id)
    .bind(action)
    .bind(to)
    .execute(&a.actors.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn overview_report_lists_ci_runs_and_lane_changes_in_the_window() {
    let (a, _dir) = local_anvil().await;
    seed(&a).await;
    sql(
        &a,
        "INSERT INTO lanes (id, path, name, position, created_ms) VALUES (7, '/r', 'Now', 0, 0)",
    )
    .await;
    ledger(&a, NOW - 2 * DAY, "lane", "7", "renamed", "{}").await;
    ledger(&a, NOW - 5 * DAY, "project", "1", "created", "{}").await;
    let card = |target: &str, result: &str| {
        json!({"repo": "/r", "target": target, "result": result, "url": ""}).to_string()
    };
    ledger(
        &a,
        NOW - 2 * DAY,
        "ci",
        "c1",
        "ci_card",
        &card("main", "failed"),
    )
    .await;
    ledger(
        &a,
        NOW - 5 * DAY,
        "ci",
        "c2",
        "ci_card",
        &card("release", "passed"),
    )
    .await;
    let shown = |t: &str| {
        (
            t.contains("renamed: lane \"Now\""),
            t.contains("created: project \"Anvil\""),
            t.contains("CI on the default branch (main) failed"),
            t.contains("CI on the default branch (release) passed"),
        )
    };
    let three = a
        .actors
        .briefings
        .overview_report(Window::ThreeDays)
        .await
        .unwrap()
        .text;
    assert_eq!(shown(&three), (true, false, true, false), "{three}");
    let week = a
        .actors
        .briefings
        .overview_report(Window::Week)
        .await
        .unwrap()
        .text;
    assert_eq!(shown(&week), (true, true, true, true), "{week}");
}

#[tokio::test]
async fn overview_report_keeps_now_and_next_after_a_day_of_long_decisions() {
    let (a, _dir) = local_anvil().await;
    seed(&a).await;
    let feedback = format!("Approved: first line.\n\n{}", "A long note. ".repeat(400));
    for i in 0..30 {
        sqlx::query(
            "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
             VALUES (?, 'session', 's1', 'goal', 'parser-goal', 'decided', '{\"stage\":\"draft\"}', ?)",
        )
        .bind(NOW - 60_000 + i)
        .bind(json!({"decision": "approved", "feedback": feedback}).to_string())
        .execute(&a.actors.pool)
        .await
        .unwrap();
    }
    let t = a
        .actors
        .briefings
        .overview_report(Window::Day)
        .await
        .unwrap()
        .text;
    assert!(!t.contains("The report was cut"), "{}", t.len());
    assert!(t.contains("# Now") && t.contains("ANVI-13"), "{t}");
    assert!(
        t.contains("(10 older decisions in the window are not listed.)"),
        "{t}"
    );
    assert!(
        t.contains("approved the draft proposal for") && t.contains(": Approved: first line."),
        "{t}"
    );
    assert!(!t.contains("A long note."), "{t}");
}

#[tokio::test]
async fn overview_report_lists_the_whole_work_queue() {
    let (a, dir) = local_anvil().await;
    let at = dir.path().join("r");
    std::fs::create_dir(&at).unwrap();
    let repo = crate::local_prs::repo(&at);
    let r = a
        .call(
            "LocalService/AddRepo",
            json!({ "path": repo.display().to_string() }),
        )
        .await["path"]
        .as_str()
        .unwrap()
        .to_owned();
    for id in ["q1", "q2", "q3", "q4"] {
        sqlx::query(
            "INSERT INTO issues (id, cwd, repo, session_id, kind, title, body, progress, created_ms, updated_ms, \
             type, state, ready) VALUES (?, ?, ?, '', 'claude', ?, 'x', 'saved', ?, ?, 'bug', 'open', 1)",
        )
        .bind(id)
        .bind(&r)
        .bind(&r)
        .bind(format!("Task {id}"))
        .bind(NOW)
        .bind(NOW)
        .execute(&a.actors.pool)
        .await
        .unwrap();
        a.call(
            "WorkService/AddWork",
            json!({ "issueId": id, "oneShot": true }),
        )
        .await;
    }
    let t = a
        .actors
        .briefings
        .overview_report(Window::Day)
        .await
        .unwrap()
        .text;
    let queue = &t[t.find("## The work queue").expect("no queue section")..];
    for id in ["q1", "q2", "q3", "q4"] {
        assert!(
            queue.contains(&format!("queued issue \"Task {id}\"")),
            "{t}"
        );
    }
}
