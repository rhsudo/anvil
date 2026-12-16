//! The Summary tab through Anvil's API against the mock Forgejo: the description rendered and sanitized, the
//! timeline from a real Forgejo capture (this repository's PR #9: pushes, a force push, the merge), a review joined
//! to its verdict, the cache, and a missing PR.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;

fn data(name: &str) -> Vec<Value> {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn pr_ref(index: u64) -> Value {
    json!({"owner": "o", "repo": "r", "index": index})
}

fn publish(forge: &Shared, base: &str, updated_at: &str) {
    let mut f = forge.lock().unwrap();
    let mut p = pr(base, "o/r", 1, "ana", updated_at, "h1");
    p["body"] = json!(
        "# Why\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- [ ] check it\n\n<script>alert(1)</script>\n\nSee [the doc](docs/x.md)."
    );
    f.prs = vec![p];
    let mut timeline = data("forgejo-timeline.json");
    // The capture is a one-person repository: no review. Add one in Forgejo's shape.
    timeline.push(json!({
        "id": 9001, "type": "review", "review_id": 77, "body": "", "user": {"login": "bo"},
        "created_at": "2026-12-01T23:00:00Z", "updated_at": "2026-12-01T23:00:00Z"
    }));
    f.timeline.insert(key("o/r", 1), timeline);
    f.reviews.insert(
        key("o/r", 1),
        vec![json!({"id": 77, "state": "APPROVED", "body": "Looks **right**.", "user": {"login": "bo"},
                    "submitted_at": "2026-12-01T23:00:00Z", "dismissed": false})],
    );
    f.commits
        .insert(key("o/r", 1), data("forgejo-pr-commits.json"));
}

async fn ready(forge_url: &str, db: &std::path::Path) -> Anvil {
    let (now, _) = clock(NOW);
    let a = anvil(db, now).await;
    a.sign_in(forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    a
}

fn kinds(s: &Value) -> Vec<String> {
    s["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            ["description", "item", "bots", "commits", "event", "events"]
                .into_iter()
                .find(|k| e.get(*k).is_some())
                .unwrap()
                .to_string()
        })
        .collect()
}

fn timeline_reads(forge: &Shared) -> usize {
    let f = forge.lock().unwrap();
    f.calls.iter().filter(|c| c.ends_with("/timeline")).count()
}

#[tokio::test]
async fn the_summary_renders_the_description_and_the_timeline_in_order() {
    let (base, forge) = start().await;
    publish(&forge, &base, "2026-12-02T00:00:00Z");
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let s = a
        .call("PrService/GetSummary", json!({"pr": pr_ref(1)}))
        .await;

    let html = s["descriptionHtml"].as_str().unwrap();
    assert!(html.contains("<table>"), "{html}");
    assert!(html.contains("disabled"), "{html}");
    assert!(!html.contains("<script"), "{html}");
    assert!(
        html.contains(&format!("{base}/o/r/src/commit/h1/docs/x.md")),
        "{html}"
    );

    let kinds = kinds(&s);
    assert_eq!(
        kinds.first().map(String::as_str),
        Some("description"),
        "{kinds:?}"
    );
    // The force push sits between pushes; the merge closes the PR; the review comes last.
    assert!(kinds.iter().any(|k| k == "commits"), "{kinds:?}");
    let entries = s["entries"].as_array().unwrap();
    let events: Vec<&str> = entries
        .iter()
        .filter_map(|e| e["event"]["kind"].as_str())
        .collect();
    assert!(events.contains(&"force-push"), "{events:?}");
    assert!(events.contains(&"merged"), "{events:?}");
    let review = entries
        .iter()
        .find(|e| e["item"]["kind"] == "review")
        .unwrap();
    assert_eq!(review["item"]["verdict"], "APPROVED");
    assert_eq!(review["item"]["author"], "bo");
    assert!(
        review["item"]["bodyHtml"]
            .as_str()
            .unwrap()
            .contains("<strong>right</strong>")
    );
    // Pushed commits carry their subjects from the PR's commit list.
    let subjects: Vec<&str> = entries
        .iter()
        .flat_map(|e| e["commits"]["commits"].as_array().into_iter().flatten())
        .filter_map(|c| c["subject"].as_str())
        .collect();
    assert!(
        subjects.iter().any(|s| s.starts_with("G4b review")),
        "{subjects:?}"
    );
    assert_eq!(s["author"], "ana");
}

#[tokio::test]
async fn a_second_read_is_cached_until_the_pr_changes() {
    let (base, forge) = start().await;
    publish(&forge, &base, "2026-12-02T00:00:00Z");
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call("PrService/GetSummary", json!({"pr": pr_ref(1)}))
        .await;
    a.call("PrService/GetSummary", json!({"pr": pr_ref(1)}))
        .await;
    assert_eq!(timeline_reads(&forge), 1);
    // A new comment moves the PR's update time: the timeline is read again.
    publish(&forge, &base, "2026-12-02T01:00:00Z");
    a.call("PrService/GetSummary", json!({"pr": pr_ref(1)}))
        .await;
    assert_eq!(timeline_reads(&forge), 2);
}

#[tokio::test]
async fn a_missing_pr_is_an_error() {
    let (base, forge) = start().await;
    publish(&forge, &base, "2026-12-02T00:00:00Z");
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let (status, body) = call(&a.base, "PrService/GetSummary", json!({"pr": pr_ref(2)})).await;
    assert_ne!(status, 200, "{body}");
}

/// Its stats (issue 65c23407): the capture's PR is opened, approved by bo's review, then merged; lead time is opened
/// to merged, cycle time approved (its first review state) to merged, and the cached summary keeps them.
#[tokio::test]
async fn the_summary_carries_the_prs_time_in_each_state() {
    let (base, forge) = start().await;
    publish(&forge, &base, "2026-12-02T00:00:00Z");
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    for _ in 0..2 {
        let s = a
            .call("PrService/GetSummary", json!({"pr": pr_ref(1)}))
            .await;
        let stats = &s["stats"];
        let states: Vec<&str> = stats["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, ["open", "approved", "merged"], "{stats}");
        let ms = |v: &Value| v.as_str().unwrap().parse::<i64>().unwrap();
        let started = |i: usize| ms(&stats["timeline"][i]["startedMs"]);
        assert_eq!(ms(&stats["leadMs"]), started(2) - started(0), "{stats}");
        assert_eq!(ms(&stats["cycleMs"]), started(2) - started(1), "{stats}");
    }
    assert_eq!(timeline_reads(&forge), 1, "the second read is the cache's");
}

/// A merged PR's final state is a point in time: its stats are the same at two reads, and the merged stretch ends
/// where it starts.
#[tokio::test]
async fn a_merged_prs_final_state_stops_counting() {
    let (base, forge) = start().await;
    publish(&forge, &base, "2026-12-02T00:00:00Z");
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let read = || async {
        a.call("PrService/GetSummary", json!({"pr": pr_ref(1)}))
            .await["stats"]
            .clone()
    };
    let first = read().await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let second = read().await;
    assert_eq!(first["totals"], second["totals"], "{first} {second}");
    let last = first["timeline"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["state"], "merged", "{first}");
    assert_eq!(last["endedMs"], last["startedMs"], "{first}");
}
