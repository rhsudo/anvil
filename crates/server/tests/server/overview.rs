//! The Overview lanes through Anvil's API against the mock Forgejo: each lane gets its PR, snoozed and muted PRs leave,
//! and the queue groups and filters by lane. The lane rules themselves are tested in crates/core/tests/overview.rs.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000; // 2026-11-18T…Z
const RECENT: &str = "2026-11-17T08:00:00Z";

/// #1 asks the user for review; #2 is the user's with a failing check; #3 is the user's, approved and mergeable;
/// #4 is the user's, waiting on a requested reviewer.
pub(crate) async fn forge_with_lanes() -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        let mut waiting = pr(&base, "o/r", 4, LOGIN, RECENT, "h4");
        waiting["requested_reviewers"] = json!([{"login": "cy"}]);
        let mut requested = pr(&base, "o/r", 1, "ana", RECENT, "h1");
        requested["requested_reviewers"] = json!([{"login": LOGIN}]);
        f.prs = vec![
            requested,
            pr(&base, "o/r", 2, LOGIN, RECENT, "h2"),
            pr(&base, "o/r", 3, LOGIN, RECENT, "h3"),
            waiting,
        ];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.search
            .insert("created", vec![key("o/r", 2), key("o/r", 3), key("o/r", 4)]);
        for (sha, state) in [
            ("h1", "success"),
            ("h2", "failure"),
            ("h3", "success"),
            ("h4", "pending"),
        ] {
            f.statuses
                .insert(sha.into(), vec![json!({"status": state, "context": "ci"})]);
        }
        f.reviews.insert(
            key("o/r", 3),
            vec![json!({"id": 1, "user": {"login": "ben"}, "state": "APPROVED", "submitted_at": RECENT,
                        "commit_id": "h3", "official": true, "dismissed": false})],
        );
    }
    (base, forge)
}

fn lane_urls(s: &Value, lane: &str) -> Vec<String> {
    s["overview"]["lanes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["id"] == lane)
        .flat_map(|l| l["rows"].as_array().cloned().unwrap_or_default())
        .map(|r| r["member"]["url"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn each_pr_lands_in_its_lane_and_leaves_when_snoozed_or_muted() {
    let (forge_url, _forge) = forge_with_lanes().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u = |n: u64| format!("{forge_url}/o/r/pulls/{n}");
    let s = a.snapshot(|s| idle(s) && rows(s).len() == 4).await;

    assert_eq!(lane_urls(&s, "review"), vec![u(1)], "{}", s["overview"]);
    assert_eq!(lane_urls(&s, "fix"), vec![u(2)]);
    assert_eq!(lane_urls(&s, "merge"), vec![u(3)]);
    assert_eq!(lane_urls(&s, "waiting"), vec![u(4)]);
    assert_eq!(lane_urls(&s, "answer"), Vec::<String>::new());
    assert_eq!(s["overview"]["actionable"], 3);
    let lanes: Vec<_> = s["overview"]["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(lanes, ["merge", "answer", "review", "fix", "waiting"]);
    assert!(
        s["overview"]["briefing"]
            .as_str()
            .unwrap()
            .contains("review"),
        "{}",
        s["overview"]["briefing"]
    );

    a.call(
        "QueueService/Snooze",
        json!({"urls": [u(1)], "on": ["activity"]}),
    )
    .await;
    a.call(
        "QueueService/SetMuted",
        json!({"urls": [u(2)], "muted": true}),
    )
    .await;
    let s = a
        .snapshot(|s| lane_urls(s, "review").is_empty() && lane_urls(s, "fix").is_empty())
        .await;
    assert_eq!(lane_urls(&s, "merge"), vec![u(3)]);

    // The briefing's report leaves the snoozed and the muted PR out of its open PRs too.
    let prs = |t: &str| {
        let open = t.split("## Open PRs").nth(1).unwrap_or_default();
        open.split("\n#").next().unwrap_or_default().to_owned()
    };
    let mut open = String::new();
    for _ in 0..100 {
        let r = a
            .actors
            .briefings
            .overview_report(anvil_core::ai::briefing::Window::Day)
            .await
            .unwrap();
        open = prs(&r.text);
        if !open.contains("#1") && !open.contains("#2") && open.contains("#3") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the report's open PRs still list a muted or snoozed PR:\n{open}");
}

#[tokio::test]
async fn the_queue_groups_by_action_and_filters_by_lane() {
    let (forge_url, _forge) = forge_with_lanes().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u = |n: u64| format!("{forge_url}/o/r/pulls/{n}");
    a.snapshot(|s| idle(s) && rows(s).len() == 4).await;

    a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"groupBy": "action"}}),
    )
    .await;
    let s = a
        .snapshot(|s| s["groups"].as_array().is_some_and(|g| !g.is_empty()))
        .await;
    let keys: Vec<_> = s["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "action:review",
            "action:merge",
            "action:fix",
            "action:waiting"
        ],
        "{}",
        s["groups"]
    );
    assert_eq!(rows(&s)[0], u(1), "Rows follow the group order");

    a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"lane": "fix"}}),
    )
    .await;
    let s = a.snapshot(|s| rows(s).len() == 1).await;
    assert_eq!(rows(&s), vec![u(2)]);
    assert!(
        s["description"].as_str().unwrap().contains("Fix"),
        "{}",
        s["description"]
    );
}

/// Forgejo's `mergeable` is git-level only; the base branch's protection decides whether approvals or merge rights
/// are missing, so a mergeable PR with passing checks is not ready until those are met.
#[tokio::test]
async fn branch_protection_keeps_unready_prs_out_of_merge() {
    let (forge_url, forge) = forge_with_lanes().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs.push(pr(&forge_url, "o/p", 5, LOGIN, RECENT, "h5"));
        f.prs.push(pr(&forge_url, "o/q", 6, LOGIN, RECENT, "h6"));
        f.search
            .get_mut("created")
            .unwrap()
            .extend([key("o/p", 5), key("o/q", 6)]);
        for sha in ["h5", "h6"] {
            f.statuses.insert(
                sha.into(),
                vec![json!({"status": "success", "context": "ci"})],
            );
        }
        f.branches.insert(
            "o/p:main".into(),
            json!({"name": "main", "protected": true, "required_approvals": 1, "user_can_merge": true}),
        );
        f.branches.insert(
            "o/q:main".into(),
            json!({"name": "main", "protected": true, "required_approvals": 0, "user_can_merge": false}),
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let s = a.snapshot(|s| idle(s) && rows(s).len() == 6).await;
    assert_eq!(
        lane_urls(&s, "merge"),
        vec![format!("{forge_url}/o/r/pulls/3")],
        "Missing approvals (#5) and no merge rights (#6) are not ready: {}",
        s["overview"]
    );
}

#[tokio::test]
async fn your_pr_with_a_reply_waiting_lands_in_answer() {
    let (forge_url, forge) = forge_with_lanes().await;
    {
        let mut f = forge.lock().unwrap();
        // Your PR #4: ben asked on a line and you have not answered.
        f.reviews.insert(
            key("o/r", 4),
            vec![json!({"id": 40, "user": {"login": "ben"}, "state": "COMMENT", "submitted_at": RECENT,
                        "comments_count": 1, "official": true, "dismissed": false})],
        );
        f.review_comments.insert(
            40,
            vec![
                json!({"id": 401, "pull_request_review_id": 40, "path": "a.ts", "position": 1,
                        "user": {"login": "ben"}, "body": "Why?", "created_at": RECENT}),
            ],
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let s = a.snapshot(|s| idle(s) && rows(s).len() == 4).await;
    assert_eq!(
        lane_urls(&s, "answer"),
        vec![format!("{forge_url}/o/r/pulls/4")],
        "{}",
        s["overview"]
    );
}

/// Not in the donor: when the base branch's rules require an up-to-date branch and your PR falls behind, it needs an
/// update (Fix lane). Refresh reads every PR's status again, so it shows at once rather than when the status TTL ends
/// (the clock here never moves).
#[tokio::test]
async fn refresh_shows_at_once_that_your_pr_needs_an_update() {
    let (forge_url, forge) = forge_with_lanes().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    let u3 = format!("{forge_url}/o/r/pulls/3");
    a.snapshot(|s| idle(s) && lane_urls(s, "merge") == [u3.clone()])
        .await;

    // main moves on, and its protection blocks outdated branches.
    {
        let mut f = forge.lock().unwrap();
        f.branches.insert(
            "o/r:main".into(),
            json!({"name": "main", "protected": true, "effective_branch_protection_name": "main"}),
        );
        f.protections.insert(
            "o/r:main".into(),
            json!({"rule_name": "main", "block_on_outdated_branch": true}),
        );
        f.compares.insert("o/r:h3...main".into(), 2);
    }
    a.call("QueueService/Refresh", json!({})).await;
    let s = a
        .snapshot(|s| idle(s) && lane_urls(s, "fix").contains(&u3))
        .await;
    assert!(lane_urls(&s, "merge").is_empty(), "{}", s["overview"]);
    let row = s["overview"]["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["id"] == "fix")
        .flat_map(|l| l["rows"].as_array().unwrap().clone())
        .find(|r| r["member"]["url"] == u3.as_str())
        .unwrap();
    assert!(row.to_string().contains("update-required"), "{row}");
}
