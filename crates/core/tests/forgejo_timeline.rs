//! Forgejo's issue timeline mapped to Summary events and items. No donor counterpart: it replaces the dropped-host-only
//! `feedbackEvents` half of the donor's "the Feedback timeline reads oldest first…" (feedback.test.ts 469), whose
//! assertions are kept in `forgejo_events_map_as_the_donor_events_did`. The capture is PR #9 of this repo.

use anvil_core::pr::forgejo_timeline::feedback;
use serde_json::{Value, json};

fn captured() -> (Vec<Value>, Vec<Value>) {
    let timeline = serde_json::from_str(include_str!(
        "../../server/tests/data/forgejo-timeline.json"
    ))
    .unwrap();
    let commits = serde_json::from_str(include_str!(
        "../../server/tests/data/forgejo-pr-commits.json"
    ))
    .unwrap();
    (timeline, commits)
}

fn item(id: i64, kind: &str, login: &str, at: &str, extra: Value) -> Value {
    let mut item = json!({
        "id": id, "type": kind, "user": {"login": login}, "body": "", "created_at": at, "review_id": 0,
        "html_url": format!("https://git.example/o/r/pulls/1#issuecomment-{id}"), "assignee": null, "assignee_team": null,
    });
    item.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    item
}

fn push(id: i64, at: &str, force: bool, ids: &[&str]) -> Value {
    item(
        id,
        "pull_push",
        "oddur",
        at,
        json!({"body": json!({"is_force_push": force, "commit_ids": ids}).to_string()}),
    )
}

#[test]
fn the_capture_maps_pushes_a_force_push_and_the_merge() {
    let (timeline, commits) = captured();
    let (events, items) = feedback(&timeline, &[], &commits);
    assert!(items.is_empty());
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    let mut expected = vec!["commit", "force-push"];
    expected.extend(["commit"; 10]);
    expected.push("merged");
    assert_eq!(kinds, expected, "delete_branch and commit_ref are dropped");
    // The first push's commit was force-pushed away: not in the PR's commits, so its message is unknown.
    assert_eq!(events[0].message, "(no longer on the branch)");
    assert_eq!(events[0].actor.as_deref(), Some("rh"));
    assert_eq!(
        events[0].id,
        "1108:ab7e91a70a3a232cab2cf318789f63e61865d44f"
    );
    assert_eq!(events[1].before, "ab7e91a70a3a232cab2cf318789f63e61865d44f");
    assert_eq!(events[1].after, "f418bec3af442aaa89adaec79b8e4ab87f866ce6");
    assert_eq!(events[1].id, "1112");
    // Commits on the branch: the message's first line, by the pusher (the git author `rhsudo` is no Forgejo account).
    assert_eq!(events[2].sha, "9210afbfdf824532dff327d6cebfcb28e8a9cbfd");
    assert_eq!(
        events[2].message,
        "G4b: tree and outline without checkboxes; outline is sticky"
    );
    assert_eq!(events[2].actor.as_deref(), Some("rh"));
    assert_eq!(
        events[2].at, "2026-12-01T21:53:44-05:00",
        "A commit reads at its push"
    );
    assert_eq!(events[12].actor.as_deref(), Some("rh"));
}

#[test]
fn forgejo_events_map_as_the_donor_events_did() {
    let commits = vec![
        json!({"sha": "a".repeat(40), "commit": {"message": "One\n\nbody", "author": {"name": "Oddur"}}, "author": {"login": "oddur"}}),
        json!({"sha": "b".repeat(40), "commit": {"message": "Two", "author": {"name": "Oddur"}}, "author": null}),
    ];
    let timeline = vec![
        push(
            1,
            "2026-11-01T09:00:00Z",
            false,
            &[&"a".repeat(40), &"b".repeat(40)],
        ),
        push(
            2,
            "2026-11-01T11:00:00Z",
            true,
            &[&"b".repeat(40), &"c".repeat(40)],
        ),
        item(
            3,
            "review_request",
            "oddur",
            "2026-11-01T12:00:00Z",
            json!({"assignee_team": {"name": "core-team"}}),
        ),
        item(
            4,
            "review_request",
            "oddur",
            "2026-11-01T12:00:00Z",
            json!({}),
        ),
        item(
            5,
            "review_request",
            "oddur",
            "2026-11-01T12:00:00Z",
            json!({"assignee": {"login": "maya"}, "removed_assignee": true}),
        ),
        item(
            6,
            "code",
            "maya",
            "2026-11-01T12:30:00Z",
            json!({"body": "inline"}),
        ),
        item(7, "merge_pull", "maya", "2026-11-02T08:00:00Z", json!({})),
        item(8, "close", "maya", "2026-11-02T09:00:00Z", json!({})),
        item(9, "reopen", "maya", "2026-11-02T10:00:00Z", json!({})),
        item(10, "label", "maya", "2026-11-02T10:00:00Z", json!({})),
    ];
    let (events, items) = feedback(&timeline, &[], &commits);
    assert_eq!(
        events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        [
            "commit",
            "commit",
            "force-push",
            "review-requested",
            "merged",
            "closed",
            "reopened"
        ],
        "Requests with no reviewer, withdrawn requests, code comments and labels are skipped"
    );
    assert!(items.is_empty());
    assert_eq!(
        (events[0].message.as_str(), events[0].actor.as_deref()),
        ("One", Some("oddur"))
    );
    assert_eq!(
        (events[1].message.as_str(), events[1].actor.as_deref()),
        ("Two", Some("oddur")),
        "A push reads as its pusher's, whatever the commits' author names"
    );
    assert_eq!(events[3].reviewer, "core-team");
    assert_eq!(events[4].actor.as_deref(), Some("maya"));
}

#[test]
fn comments_and_reviews_become_items_joined_to_their_review() {
    let reviews = vec![
        json!({"id": 51, "state": "APPROVED", "body": "Ship it", "user": {"login": "maya"}, "submitted_at": "2026-11-01T10:05:00Z", "dismissed": false, "comments_count": 0, "html_url": "https://git.example/o/r/pulls/1#issuecomment-21"}),
        json!({"id": 52, "state": "REQUEST_CHANGES", "body": "Fix it", "user": {"login": "jan"}, "submitted_at": "2026-11-01T10:06:00Z", "dismissed": true, "comments_count": 0}),
        json!({"id": 53, "state": "REQUEST_CHANGES", "body": "Again", "user": {"login": "jan"}, "submitted_at": "2026-11-01T10:07:00Z", "dismissed": false, "comments_count": 1}),
        json!({"id": 54, "state": "COMMENT", "body": "", "user": {"login": "jan"}, "submitted_at": "2026-11-01T10:08:00Z", "dismissed": false, "comments_count": 2}),
        json!({"id": 55, "state": "PENDING", "body": "draft", "user": {"login": "jan"}, "submitted_at": "2026-11-01T10:09:00Z", "dismissed": false, "comments_count": 0}),
    ];
    let timeline = vec![
        item(
            20,
            "comment",
            "maya",
            "2026-11-01T10:00:00Z",
            json!({"body": "Keep the guard."}),
        ),
        item(
            21,
            "review",
            "maya",
            "2026-11-01T10:05:00Z",
            json!({"review_id": 51}),
        ),
        item(
            22,
            "review",
            "jan",
            "2026-11-01T10:06:00Z",
            json!({"review_id": 52}),
        ),
        item(
            23,
            "review",
            "jan",
            "2026-11-01T10:07:00Z",
            json!({"review_id": 53}),
        ),
        item(
            24,
            "review",
            "jan",
            "2026-11-01T10:08:00Z",
            json!({"review_id": 54}),
        ),
        item(
            25,
            "review",
            "jan",
            "2026-11-01T10:09:00Z",
            json!({"review_id": 55}),
        ),
        item(
            26,
            "review",
            "jan",
            "2026-11-01T10:10:00Z",
            json!({"review_id": 99}),
        ),
    ];
    let (events, mut items) = feedback(&timeline, &reviews, &[]);
    assert!(events.is_empty());
    items.sort_by(|a, b| a.id.cmp(&b.id));
    let summary: Vec<(&str, &str, &str, &str)> = items
        .iter()
        .map(|i| {
            (
                i.id.as_str(),
                i.kind.as_str(),
                i.verdict.as_str(),
                i.body.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("20", "comment", "", "Keep the guard."),
            ("21", "review", "APPROVED", "Ship it"),
            ("22", "review", "DISMISSED", "Fix it"),
            ("23", "review", "CHANGES_REQUESTED", "Again"),
        ],
        "An empty comment review wrapping inline comments, a pending review and an unknown review are skipped"
    );
    assert_eq!(items[1].author, "maya");
    assert_eq!(items[1].at, "2026-11-01T10:05:00Z");
    assert_eq!(
        items[1].url,
        "https://git.example/o/r/pulls/1#issuecomment-21"
    );
}
