//! The queue through Anvil's API against the mock Forgejo: rows, stars, mutes, snoozes and saved views, and that
//! each survives a restart. Translates the donor's store and service cases:
//! - saved-views.test.ts:58 (views per account, case-insensitive login, survive a restart) and :104 (draft and
//!   reset survive a restart);
//! - starred-prs.test.ts:48/76/95/131 (star survives restart, starred PR stays listed after it leaves discovery,
//!   starred first), stack parts dropped;
//! - muted-prs.test.ts:56/83/103/244/310/322 (mute hides everywhere, survives restart, unmute restores without a
//!   read), stack, review and briefing parts dropped;
//! - snooze.test.ts:223/247/279 (snooze hides and lists, undo once, a past time fails, a push wakes it, a snooze that
//!   ended while stopped comes back with its time);
//! - pr-inactivity.test.ts:68/131 (old PRs leave, starred old PRs stay, 0 keeps all) — see also tests/sync.rs.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000; // 2026-11-17T…Z

async fn forge_with_two() -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1"),
            pr(&base, "o/r", 2, "ben", "2026-11-15T10:00:00Z", "h2"),
        ];
        f.search
            .insert("review_requested", vec![key("o/r", 1), key("o/r", 2)]);
    }
    (base, forge)
}

fn has(url: &str) -> impl Fn(&Value) -> bool + '_ {
    move |s| idle(s) && rows(s).iter().any(|u| u == url)
}

#[tokio::test]
async fn signed_out_the_queue_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    let s = a.snapshot(|s| s["sync"]["status"] == "paused").await;
    assert_eq!(s["sync"]["message"], "Sign in to load your queue.");
    let (status, _) = call(
        &a.base,
        "QueueService/SetStarred",
        json!({"urls": ["x"], "starred": true}),
    )
    .await;
    assert_eq!(status, 400, "Actions need a signed-in account");
}

#[tokio::test]
async fn star_mute_and_views_survive_a_restart() {
    let (forge_url, _forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let (u1, u2) = (
        format!("{forge_url}/o/r/pulls/1"),
        format!("{forge_url}/o/r/pulls/2"),
    );
    {
        let (now, _) = clock(NOW);
        let a = anvil(&db, now).await;
        a.sign_in(&forge_url).await;
        let s = a.snapshot(has(&u2)).await;
        assert_eq!(rows(&s), vec![u1.clone(), u2.clone()]);
        assert_eq!(s["rows"][0]["attention"], "requested");
        assert_eq!(s["login"], LOGIN);

        a.call(
            "QueueService/SetStarred",
            json!({"urls": [u2], "starred": true}),
        )
        .await;
        let s = a.snapshot(|s| s["rows"][0]["starred"] == true).await;
        assert_eq!(rows(&s)[0], u2, "Starred first");

        a.call(
            "QueueService/SetMuted",
            json!({"urls": [u1], "muted": true}),
        )
        .await;
        let s = a
            .snapshot(|s| s["muted"].as_array().is_some_and(|m| m.len() == 1))
            .await;
        assert_eq!(rows(&s), vec![u2.clone()]);

        let id = a
            .call(
                "QueueService/ViewAction",
                json!({"create": {"name": "Ben"}}),
            )
            .await["id"]
            .as_str()
            .unwrap()
            .to_string();
        a.call(
            "QueueService/EditViewFilters",
            json!({"filters": {"author": "ben", "targetBranch": "release/*"}}),
        )
        .await;
        a.call("QueueService/ViewAction", json!({"update": id}))
            .await;
        a.call(
            "QueueService/EditViewFilters",
            json!({"filters": {"author": "ben", "targetBranch": "release/2.*"}}),
        )
        .await;
        let s = a
            .snapshot(|s| {
                s["views"]["modified"]
                    .as_array()
                    .is_some_and(|m| m.len() == 1)
            })
            .await;
        assert_eq!(s["views"]["activeId"], id);
    }
    // A restart on the same database: the same account sees everything again.
    let (now, _) = clock(NOW);
    let a = anvil(&db, now).await;
    let s = a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    assert_eq!(s["muted"][0]["member"]["url"], u1);
    let views = &s["views"];
    assert_eq!(views["views"][0]["name"], "Ben");
    assert_eq!(views["views"][0]["filters"]["targetBranch"], "release/*");
    assert_eq!(views["views"][0]["draft"]["targetBranch"], "release/2.*");
    assert_eq!(
        s["filters"]["targetBranch"], "release/2.*",
        "The active view's draft applies"
    );
    assert!(rows(&s).is_empty(), "No PR targets release/2.*");
    let id = views["activeId"].as_str().unwrap();
    a.call("QueueService/ViewAction", json!({"reset": id}))
        .await;
    let s = a
        .snapshot(|s| s["filters"]["targetBranch"] == "release/*")
        .await;
    assert!(
        s["views"]["modified"]
            .as_array()
            .is_none_or(|m| m.is_empty())
    );
    a.call("QueueService/ViewAction", json!({"activate": ""}))
        .await;
    let s = a
        .snapshot(|s| {
            s["views"]["activeId"]
                .as_str()
                .unwrap_or_default()
                .is_empty()
                && !rows(s).is_empty()
        })
        .await;
    assert_eq!(rows(&s), vec![u2.clone()], "Still muted after the restart");
    assert_eq!(
        s["rows"][0]["starred"], true,
        "Still starred after the restart"
    );
    a.call(
        "QueueService/SetMuted",
        json!({"urls": [u1], "muted": false}),
    )
    .await;
    let s = a.snapshot(|s| rows(s).len() == 2).await;
    assert_eq!(
        rows(&s),
        vec![u2, u1],
        "Unmute restores the PR without a sync"
    );
}

#[tokio::test]
async fn a_starred_pr_stays_listed_after_it_leaves_discovery() {
    let (forge_url, forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u1 = format!("{forge_url}/o/r/pulls/1");
    a.snapshot(has(&u1)).await;
    a.call(
        "QueueService/SetStarred",
        json!({"urls": [u1], "starred": true}),
    )
    .await;
    forge
        .lock()
        .unwrap()
        .search
        .insert("review_requested", vec![key("o/r", 2)]);
    a.call("QueueService/Refresh", json!({})).await;
    let s = a
        .snapshot(|s| idle(s) && s["sync"]["checkedAt"].as_str().is_some())
        .await;
    assert!(rows(&s).contains(&u1), "{:?}", rows(&s));
}

#[tokio::test]
async fn snooze_hides_lists_undoes_once_and_wakes_on_a_push() {
    let (forge_url, forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, at) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u1 = format!("{forge_url}/o/r/pulls/1");
    a.snapshot(has(&u1)).await;

    let (status, _) = call(
        &a.base,
        "QueueService/Snooze",
        json!({"urls": [u1], "until": (NOW - 1).to_string()}),
    )
    .await;
    assert_eq!(status, 400, "A time in the past fails");

    let token = a
        .call(
            "QueueService/Snooze",
            json!({"urls": [u1], "on": ["activity"]}),
        )
        .await["undoToken"]
        .as_str()
        .unwrap()
        .to_string();
    let s = a
        .snapshot(|s| s["snoozed"].as_array().is_some_and(|x| x.len() == 1))
        .await;
    assert!(!rows(&s).contains(&u1));
    assert!(
        s["snoozed"][0]["wakes"]
            .as_str()
            .unwrap()
            .starts_with("Wakes on new activity, or by "),
        "{}",
        s["snoozed"][0]
    );
    a.call("QueueService/UndoSnooze", json!({"token": token}))
        .await;
    a.snapshot(|s| s["snoozed"].as_array().is_none_or(|x| x.is_empty()) && rows(s).contains(&u1))
        .await;
    let (status, _) = call(&a.base, "QueueService/UndoSnooze", json!({"token": token})).await;
    assert_eq!(status, 400, "A token works once");

    // Snoozed until new activity: someone else's push brings it back, saying why.
    a.call(
        "QueueService/Snooze",
        json!({"urls": [u1], "on": ["activity"]}),
    )
    .await;
    a.snapshot(|s| !rows(s).contains(&u1)).await;
    at.store(NOW + 60_000, std::sync::atomic::Ordering::SeqCst);
    forge.lock().unwrap().prs[0] = pr(
        &forge_url,
        "o/r",
        1,
        "ana",
        "2026-11-17T10:00:00Z",
        "h1-pushed",
    );
    a.call("QueueService/Refresh", json!({})).await;
    let s = a.snapshot(|s| idle(s) && rows(s).contains(&u1)).await;
    let row = s["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["member"]["url"] == u1.as_str())
        .unwrap();
    assert!(
        row["backLine"].as_str().unwrap().starts_with("Back: "),
        "{row}"
    );
}

#[tokio::test]
async fn a_timed_snooze_ends_on_the_clock() {
    let (forge_url, _forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, at) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u2 = format!("{forge_url}/o/r/pulls/2");
    a.snapshot(has(&u2)).await;
    a.call(
        "QueueService/Snooze",
        json!({"urls": [u2], "until": (NOW + 3_600_000).to_string()}),
    )
    .await;
    a.snapshot(|s| !rows(s).contains(&u2)).await;
    at.store(NOW + 3_600_001, std::sync::atomic::Ordering::SeqCst);
    a.call("QueueService/Refresh", json!({})).await;
    let s = a.snapshot(|s| idle(s) && rows(s).contains(&u2)).await;
    let row = s["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["member"]["url"] == u2.as_str())
        .unwrap();
    assert_eq!(row["backLine"], "Back: snooze ended · snoozed 1 hour");
}

#[tokio::test]
async fn filters_narrow_the_rows_and_describe_themselves() {
    let (forge_url, _forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    a.snapshot(|s| idle(s) && rows(s).len() == 2).await;
    a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"author": "ben"}}),
    )
    .await;
    let s = a.snapshot(|s| rows(s).len() == 1).await;
    assert_eq!(rows(&s), vec![format!("{forge_url}/o/r/pulls/2")]);
    assert!(
        s["description"].as_str().unwrap().contains("ben"),
        "{}",
        s["description"]
    );
    assert_eq!(s["total"], 2);
    assert_eq!(s["options"]["authors"], json!(["ana", "ben"]));
    // Each active filter is a chip with the key that clears it; a row says how long since its last update.
    assert_eq!(
        s["chips"],
        json!([{"key": "author", "label": "Author: ben"}])
    );
    assert!(
        !s["rows"][0]["age"].as_str().unwrap_or_default().is_empty(),
        "{}",
        s["rows"][0]
    );
    a.call("QueueService/ClearQueueFilter", json!({"key": "author"}))
        .await;
    let s = a.snapshot(|s| rows(s).len() == 2).await;
    assert!(
        s["chips"].as_array().is_none_or(|c| c.is_empty()),
        "{}",
        s["chips"]
    );
    let presets = a
        .call("QueueService/SnoozePresets", json!({"own": true}))
        .await;
    let ids: Vec<_> = presets["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert!(
        ids.contains(&"tomorrow".to_string()) && ids.contains(&"checks".to_string()),
        "{ids:?}"
    );
}

#[tokio::test]
async fn starred_only_lists_the_starred_prs() {
    let (forge_url, _forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u2 = format!("{forge_url}/o/r/pulls/2");
    a.snapshot(|s| idle(s) && rows(s).len() == 2).await;
    a.call(
        "QueueService/SetStarred",
        json!({"urls": [u2], "starred": true}),
    )
    .await;
    a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"starredOnly": true}}),
    )
    .await;
    let s = a.snapshot(|s| rows(s).len() == 1).await;
    assert_eq!(rows(&s), vec![u2]);
}

#[tokio::test]
async fn signing_out_clears_the_queue() {
    let (forge_url, _forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u1 = format!("{forge_url}/o/r/pulls/1");
    a.snapshot(has(&u1)).await;
    a.call("AuthService/ClearToken", json!({})).await;
    let s = a
        .snapshot(|s| s["sync"]["status"] == "paused" && rows(s).is_empty())
        .await;
    assert_eq!(s["sync"]["message"], "Sign in to load your queue.");
    let (status, _) = call(
        &a.base,
        "QueueService/SetStarred",
        json!({"urls": [u1], "starred": true}),
    )
    .await;
    assert_eq!(status, 400, "Actions need a signed-in account");
}

#[tokio::test]
async fn a_snooze_past_the_calendar_fails_and_the_queue_lives() {
    let (forge_url, _forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let (u1, u2) = (
        format!("{forge_url}/o/r/pulls/1"),
        format!("{forge_url}/o/r/pulls/2"),
    );
    a.snapshot(has(&u1)).await;
    let (status, _) = call(
        &a.base,
        "QueueService/Snooze",
        json!({"urls": [u1], "until": "9000000000000000"}),
    )
    .await;
    assert_eq!(status, 400, "A time chrono cannot show fails");
    a.call(
        "QueueService/SetStarred",
        json!({"urls": [u2], "starred": true}),
    )
    .await;
    let s = a
        .snapshot(|s| {
            s["rows"]
                .as_array()
                .is_some_and(|r| r.iter().any(|r| r["starred"] == true))
        })
        .await;
    assert!(rows(&s).contains(&u1), "The queue still answers");
}

/// Opens Local PR 1 (feature into main) in a new repository under `dir`: its url in the queue.
async fn local_pr(a: &Anvil, dir: &std::path::Path) -> (std::path::PathBuf, String) {
    let repo = crate::local_prs::repo(dir);
    let path = repo.display().to_string();
    a.call(
        "LocalService/CreateLocalPr",
        json!({"path": path, "head": "feature", "base": "main", "title": "Feature", "body": ""}),
    )
    .await;
    (repo, format!("local:{path}#1"))
}

#[tokio::test]
async fn a_local_pr_is_listed_with_no_sign_in_and_leaves_once_merged() {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.snapshot(|s| s["sync"]["status"] == "paused").await;
    let (repo, url) = local_pr(&a, dir.path()).await;
    a.snapshot(has(&url)).await;

    let path = repo.display().to_string();
    let pr = json!({"local": {"path": path}, "index": 1});
    let head = crate::local_prs::git(&repo, &["rev-parse", "feature"]);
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
    // Nothing left and no sign-in: the queue asks to sign in again.
    a.snapshot(|s| s["sync"]["status"] == "paused" && !rows(s).contains(&url))
        .await;
}

/// A Local PR's row, once it satisfies `ok` after a sync asked for now.
async fn local_row(a: &Anvil, url: &str, ok: impl Fn(&Value) -> bool) -> Value {
    a.call("QueueService/Refresh", json!({})).await;
    let row = |s: &Value| {
        let rows = s["rows"].as_array()?;
        rows.iter().find(|r| r["member"]["url"] == url).cloned()
    };
    let s = a.snapshot(|s| row(s).is_some_and(|r| ok(&r))).await;
    row(&s).unwrap()
}

#[tokio::test]
async fn a_local_pr_row_shows_its_review_state_checks_and_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    let (repo, url) = local_pr(&a, dir.path()).await;
    let git = |args: &[&str]| crate::local_prs::git(&repo, args);
    let path = repo.display().to_string();
    let review = async |event: &str| {
        a.call(
            "PrService/SubmitReview",
            json!({"pr": {"local": {"path": path}, "index": 1}, "event": event, "body": "Said.",
                   "headSha": git(&["rev-parse", "feature"])}),
        )
        .await;
    };
    let says = |label: &'static str| move |r: &Value| r["reviewStatus"]["label"] == label;

    let row = local_row(&a, &url, says("Awaiting review")).await;
    assert_eq!(row["conflict"], "clear", "{row}");
    assert_eq!(row["checks"]["state"], "neutral", "{row}");
    review("approve").await;
    local_row(&a, &url, says("Approved")).await;
    // A comment leaves the decision as it is.
    review("comment").await;
    local_row(&a, &url, says("Approved")).await;
    review("request-changes").await;
    let row = local_row(&a, &url, says("Changes requested")).await;
    assert!(!row.to_string().contains("Forgejo"), "{row}");

    // Its checks: a workflow at the head, and a finished run of it.
    git(&["checkout", "-q", "feature"]);
    std::fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    std::fs::write(
        repo.join(".github/workflows/ci.yml"),
        "on: pull_request\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "CI"]);
    git(&["checkout", "-q", "main"]);
    let pool = &a.actors.pool;
    let run: i64 = sqlx::query_scalar(
        "INSERT INTO local_check_runs (repo_path, sha, number, head, base, state) \
         VALUES (?, ?, 1, 'feature', 'main', 'finished') RETURNING id",
    )
    .bind(&path)
    .bind(git(&["rev-parse", "feature"]))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO local_check_jobs (run_id, name, state) \
         VALUES (?1, 'ci/t', 'success'), (?1, 'ci/u', 'failure')",
    )
    .bind(run)
    .execute(pool)
    .await
    .unwrap();
    let row = local_row(&a, &url, |r| r["checks"]["state"] == "failure").await;
    let checks = &row["checks"];
    assert_eq!(
        (&checks["passed"], &checks["total"]),
        (&json!(1), &json!(2))
    );

    // The base changes the same line.
    std::fs::write(repo.join("a.txt"), "a3\n").unwrap();
    git(&["commit", "-qam", "main moves"]);
    local_row(&a, &url, |r| r["conflict"] == "conflicts").await;
}

#[tokio::test]
async fn a_local_pr_row_knows_the_readers_review_whatever_their_forgejo_login() {
    let (forge_url, _forge) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let (repo, url) = local_pr(&a, dir.path()).await;
    let git = |args: &[&str]| crate::local_prs::git(&repo, args);
    a.call(
        "PrService/SubmitReview",
        json!({"pr": {"local": {"path": repo.display().to_string()}, "index": 1}, "event": "approve",
               "body": "", "headSha": git(&["rev-parse", "feature"])}),
    )
    .await;
    let row = local_row(&a, &url, |r| r["reviewStatus"]["label"] == "Approved").await;
    assert_eq!(row["attention"], "other", "{row}");

    git(&["checkout", "-q", "feature"]);
    git(&["commit", "-q", "--allow-empty", "-m", "More"]);
    let row = local_row(&a, &url, |r| {
        r["reviewStatus"]["label"] == "Awaiting review"
    })
    .await;
    assert_eq!(row["attention"], "updated", "{row}");
}

#[tokio::test]
async fn a_failing_forgejo_leaves_local_prs_listed_with_its_failure_as_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    // Signed in to a Forgejo nobody answers on.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    sqlx::query("INSERT INTO settings (key, value) VALUES ('forgejo_base_url', ?)")
        .bind(dead)
        .execute(&a.actors.pool)
        .await
        .unwrap();
    std::fs::write(dir.path().join("state.dat"), TOKEN).unwrap();
    let (_, url) = local_pr(&a, dir.path()).await;
    let s = a
        .snapshot(|s| rows(s).contains(&url) && s["sync"]["status"] == "error")
        .await;
    let message = s["sync"]["message"].as_str().unwrap();
    assert!(message.starts_with("Forgejo: "), "{message}");
}

/// The work queue's open PRs as its list shows them for `cwd`, once they equal `want` under `control`.
async fn work_open_prs(a: &Anvil, cwd: &str, control: &str, want: i64) {
    let mut rx = stream(&a.base, "WorkService/WatchWork", json!({})).await;
    let mut last = Value::Null;
    let wait = async {
        while let Some(v) = rx.recv().await {
            if let Some(r) = v["repositories"]
                .as_array()
                .and_then(|rs| rs.iter().find(|r| r["cwd"] == cwd))
            {
                last = r.clone();
                if r["control"] == control && r["openPrs"].as_i64().unwrap_or_default() == want {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!("the work queue never showed {want} open PRs; last {last}");
    }
}

/// A PR the reader snoozed or muted in this queue holds no slot of the work queue's PR limit: they set it aside.
#[tokio::test]
async fn a_snoozed_or_muted_pr_holds_no_work_queue_slot() {
    let (forge_url, forge) = forge_with_two().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let (u1, u2) = (
        format!("{forge_url}/o/r/pulls/1"),
        format!("{forge_url}/o/r/pulls/2"),
    );
    a.snapshot(|s| has(&u1)(s) && has(&u2)(s)).await;

    // Three items of a repository's work queue, each done with its PR open: two in this queue, one elsewhere.
    let repo = tempfile::tempdir().unwrap();
    let cwd = repo.path().to_string_lossy().into_owned();
    let pool = &a.actors.pool;
    for (n, url) in [
        (1, u1.clone()),
        (2, u2.clone()),
        (3, format!("{forge_url}/o/x/pulls/3")),
    ] {
        let (issue, goal) = (format!("i{n}"), format!("g{n}"));
        sqlx::query(
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms, ready) \
             VALUES (?, ?, 'n', 'claude', 'T', 'B', 'saved', 'open', 0, 0, 1)",
        )
        .bind(&issue)
        .bind(&cwd)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES (?, ?, ?, 'Open', ?, 'claude', 'ready', 0, 0)",
        )
        .bind(&goal)
        .bind(&issue)
        .bind(&goal)
        .bind(&cwd)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO goal_groups (goal_id, n, title, state, pr_url, pr_number) VALUES (?, 1, 'One', 'closed', ?, ?)",
        )
        .bind(&goal)
        .bind(&url)
        .bind(n)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms) VALUES (?, ?, -1, 'done', ?, 0)",
        )
        .bind(&issue)
        .bind(&cwd)
        .bind(&goal)
        .execute(pool)
        .await
        .unwrap();
    }
    let look = || async {
        a.call(
            "WorkService/SetWorkControl",
            json!({"cwd": cwd, "control": "WORK_CONTROL_STOPPED"}),
        )
        .await;
    };
    look().await;
    work_open_prs(&a, &cwd, "WORK_CONTROL_STOPPED", 3).await;

    a.call(
        "QueueService/Snooze",
        json!({"urls": [u1], "on": ["activity"]}),
    )
    .await;
    a.call(
        "QueueService/SetMuted",
        json!({"urls": [u2], "muted": true}),
    )
    .await;
    a.call(
        "WorkService/SetWorkControl",
        json!({"cwd": cwd, "control": "WORK_CONTROL_STARTED"}),
    )
    .await;
    work_open_prs(&a, &cwd, "WORK_CONTROL_STARTED", 1).await;

    // PR 1 leaves discovery while snoozed (no longer requested): its snooze stays, and so does its free slot.
    forge
        .lock()
        .unwrap()
        .search
        .insert("review_requested", vec![key("o/r", 2)]);
    a.call("QueueService/Refresh", json!({})).await;
    a.snapshot(|s| {
        idle(s)
            && s["sync"]["checkedAt"].as_str().is_some()
            && s["snoozed"].as_array().is_some_and(|x| x.len() == 1)
    })
    .await;
    look().await;
    work_open_prs(&a, &cwd, "WORK_CONTROL_STOPPED", 1).await;
}
