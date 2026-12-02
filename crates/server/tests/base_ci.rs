//! CI on the base branch after a merge (plan.md G5 "Adds") through Anvil's API against the mock Forgejo: a PR the
//! user merged into `main`, then `main`'s head status. Failing: a Fix row on the Overview, linking to the failing job,
//! and a status line on the merged PR's page. Pending: no row until a later sync reads it failing. Passing: nothing.

mod support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;

fn iso(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ms / 1000)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// `o/r#5`, by the user, merged by the user at `merged_at` as commit `m5`, into `main` (the default branch).
fn merged(base: &str, merged_at: i64) -> Value {
    let mut p = pr(base, "o/r", 5, LOGIN, &iso(merged_at), "head5");
    p["state"] = json!("closed");
    p["merged"] = json!(true);
    p["merged_at"] = json!(iso(merged_at));
    p["merged_by"] = json!({"login": LOGIN});
    p["merge_commit_sha"] = json!("m5");
    p["base"]["ref"] = json!("main");
    p["base"]["repo"]["default_branch"] = json!("main");
    p
}

fn publish(forge: &Shared, base: &str, merged_at: i64, state: &str) {
    let mut f = forge.lock().unwrap();
    f.prs = vec![merged(base, merged_at)];
    f.search.insert("created", vec![key("o/r", 5)]);
    f.branches.insert(
        "o/r:main".into(),
        json!({"name": "main", "commit": {"id": "m5"}}),
    );
    f.diffs.insert(key("o/r", 5), String::new());
    set_status(&mut f, state);
}

fn set_status(f: &mut Forge, state: &str) {
    f.statuses.insert(
        "m5".into(),
        vec![
            json!({"id": 1, "context": "ci / test (push)", "status": state,
                    "target_url": "/o/r/actions/runs/9/jobs/0"}),
        ],
    );
}

fn fix_rows(s: &Value) -> Vec<Value> {
    s["overview"]["lanes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["id"] == "fix")
        .flat_map(|l| l["rows"].as_array().cloned().unwrap_or_default())
        .collect()
}

#[actix_rt::test]
async fn a_failing_base_branch_after_your_merge_is_a_fix_row() {
    let (base, forge) = start().await;
    publish(&forge, &base, NOW - 2 * HOUR, "failure");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    let s = a.snapshot(|s| idle(s) && !fix_rows(s).is_empty()).await;
    let row = &fix_rows(&s)[0];
    assert_eq!(row["title"], "main is failing after #5 merged", "{row}");
    assert_eq!(row["link"], format!("{base}/o/r/actions/runs/9/jobs/0"));
    assert_eq!(row["member"]["url"], format!("{base}/o/r/pulls/5"));
}

#[actix_rt::test]
async fn pending_is_read_again_and_passing_shows_nothing() {
    let (base, forge) = start().await;
    publish(&forge, &base, NOW - 2 * HOUR, "pending");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    let s = a
        .snapshot(|s| idle(s) && s["sync"]["checkedAt"].as_str().is_some())
        .await;
    assert!(fix_rows(&s).is_empty(), "pending: no row yet");

    set_status(&mut forge.lock().unwrap(), "failure");
    a.call("QueueService/Refresh", json!({})).await;
    let s = a.snapshot(|s| idle(s) && !fix_rows(s).is_empty()).await;
    assert_eq!(fix_rows(&s).len(), 1);

    set_status(&mut forge.lock().unwrap(), "success");
    a.call("QueueService/Refresh", json!({})).await;
    a.snapshot(|s| idle(s) && fix_rows(s).is_empty()).await;
}

#[actix_rt::test]
async fn a_merge_older_than_a_week_is_left_alone() {
    let (base, forge) = start().await;
    publish(&forge, &base, NOW - 8 * 24 * HOUR, "failure");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    let s = a
        .snapshot(|s| idle(s) && s["sync"]["checkedAt"].as_str().is_some())
        .await;
    assert!(fix_rows(&s).is_empty());
}

#[actix_rt::test]
async fn the_merged_prs_page_carries_the_base_branch_status() {
    let (base, forge) = start().await;
    // The page reads the real clock: merged an hour ago.
    let real_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    publish(&forge, &base, real_now - HOUR, "failure");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    // Let the sign-in's sync finish: a sync still running when the test ends drops a database connection after the
    // runtime is gone, which aborts the test binary.
    a.snapshot(idle).await;
    let r = a
        .call(
            "PrService/GetPr",
            json!({"pr": {"owner": "o", "repo": "r", "index": 5}}),
        )
        .await;
    assert_eq!(r["baseCi"]["state"], "failure", "{r}");
    assert_eq!(r["baseCi"]["branch"], "main");
    assert_eq!(r["baseCi"]["headIsMerge"], true);
    assert_eq!(
        r["baseCi"]["failingUrl"],
        format!("{base}/o/r/actions/runs/9/jobs/0")
    );

    set_status(&mut forge.lock().unwrap(), "success");
    let r = a
        .call(
            "PrService/GetPr",
            json!({"pr": {"owner": "o", "repo": "r", "index": 5}}),
        )
        .await;
    assert!(r.get("baseCi").is_none(), "passing: no line");
}
