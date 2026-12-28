//! Comments and reviews (G10) through Anvil's API against the mock Forgejo: drafts kept in SQLite across a restart,
//! a review sending every draft in one write, the refusals that keep drafts, a comment posted now and a reply on its
//! thread's line, comments on several lines, threads resolved in Anvil only, and threads placed on the current diff.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const DIFF: &str = "diff --git a/queue.ts b/queue.ts\nindex 1111111..2222222 100644\n--- a/queue.ts\n+++ b/queue.ts\n\
                    @@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n d\n";

async fn forge_with(author: &str) -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, author, "2026-11-16T10:00:00Z", "h1")];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.diffs.insert(key("o/r", 1), DIFF.into());
    }
    (base, forge)
}

async fn ready(forge_url: &str, db: &std::path::Path) -> Anvil {
    let (now, _) = clock(NOW);
    let a = anvil(db, now).await;
    a.sign_in(forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    a
}

fn pr_ref() -> Value {
    json!({"owner": "o", "repo": "r", "index": 1})
}

async fn threads(a: &Anvil) -> Value {
    a.call("PrService/GetThreads", json!({"pr": pr_ref()}))
        .await["threads"]
        .clone()
}

async fn draft(a: &Anvil, line: u32, body: &str) -> Value {
    a.call(
        "PrService/SaveDraft",
        json!({"pr": pr_ref(), "draft": {"path": "queue.ts", "side": "after", "line": line, "body": body}}),
    )
    .await["threads"]
        .clone()
}

/// The answer to a new comment on lines `start`–`line` of one side, saved as a draft.
async fn draft_range(a: &Anvil, side: &str, start: u32, line: u32) -> (u16, Value) {
    call(
        &a.base,
        "PrService/SaveDraft",
        json!({"pr": pr_ref(), "draft": {"path": "queue.ts", "side": side, "startLine": start, "line": line, "body": "Together"}}),
    )
    .await
}

fn posts(forge: &Shared) -> Vec<(String, Value)> {
    forge.lock().unwrap().posts.clone()
}

fn len(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

#[tokio::test]
async fn drafts_survive_a_restart_and_a_review_sends_them_in_one_write() {
    let (base, forge) = forge_with("ana").await;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    {
        let a = ready(&base, &db).await;
        let t = draft(&a, 3, "Why C?").await;
        assert_eq!(t["drafts"][0]["headSha"], "h1");
        assert!(
            t["lines"]["queue.ts"]["keys"]
                .as_array()
                .unwrap()
                .contains(&json!("a3"))
        );
    }
    let a = ready(&base, &db).await;
    let t = threads(&a).await;
    assert_eq!(t["drafts"][0]["body"], "Why C?", "kept across the restart");
    assert!(posts(&forge).is_empty(), "a draft is not posted");

    let r = a
        .call(
            "PrService/SubmitReview",
            json!({"pr": pr_ref(), "event": "approve", "headSha": "h1"}),
        )
        .await;
    let p = posts(&forge);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].0, "/api/v1/repos/o/r/pulls/1/reviews");
    assert_eq!(p[0].1["event"], "APPROVED");
    assert_eq!(p[0].1["commit_id"], "h1");
    assert_eq!(
        p[0].1["comments"],
        json!([{"path": "queue.ts", "body": "Why C?", "new_position": 3, "old_position": 0, "extra_lines_count": null}])
    );
    let t = &r["threads"];
    assert_eq!(len(&t["drafts"]), 0, "sent drafts are gone");
    assert_eq!(t["threads"][0]["line"], 3);
    assert_eq!(t["threads"][0]["comments"][0]["author"], LOGIN);
    assert_eq!(
        t["threads"][0]["outdated"],
        json!(null),
        "on the diff: not outdated"
    );
}

#[tokio::test]
async fn a_draft_whose_line_is_not_in_the_diff_is_written_into_the_body() {
    let (base, forge) = forge_with("ana").await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    draft(&a, 99, "Far away").await;
    let r = a
        .call(
            "PrService/SubmitReview",
            json!({"pr": pr_ref(), "event": "comment", "body": "Overall fine", "headSha": "h1"}),
        )
        .await;
    assert_eq!(r["folded"], 1);
    let body = posts(&forge)[0].1.clone();
    assert_eq!(body["comments"], json!([]));
    let text = body["body"].as_str().unwrap();
    assert!(
        text.starts_with("Overall fine") && text.contains("**queue.ts:99** — Far away"),
        "{text}"
    );
}

#[tokio::test]
async fn refusals_post_nothing_and_keep_the_drafts() {
    // A moved head.
    let (base, forge) = forge_with("ana").await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    draft(&a, 3, "x").await;
    let (status, e) = call(
        &a.base,
        "PrService/SubmitReview",
        json!({"pr": pr_ref(), "event": "approve", "headSha": "old"}),
    )
    .await;
    assert_ne!(status, 200);
    assert!(
        e["message"].as_str().unwrap().contains("drafts are kept"),
        "{e}"
    );
    assert!(posts(&forge).is_empty());
    assert_eq!(len(&threads(&a).await["drafts"]), 1);

    // Your own PR: comments only.
    let (base, forge) = forge_with(LOGIN).await;
    let a = ready(&base, &dir.path().join("b.db")).await;
    assert_eq!(threads(&a).await["isAuthor"], true);
    let (status, e) = call(
        &a.base,
        "PrService/SubmitReview",
        json!({"pr": pr_ref(), "event": "approve", "headSha": "h1"}),
    )
    .await;
    assert_ne!(status, 200);
    assert!(e["message"].as_str().unwrap().contains("own PR"), "{e}");
    assert!(posts(&forge).is_empty());
}

#[tokio::test]
async fn a_comment_posted_now_starts_a_thread_and_a_reply_joins_it() {
    let (base, forge) = forge_with("ana").await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let t = a
        .call(
            "PrService/PostComment",
            json!({"pr": pr_ref(), "path": "queue.ts", "side": "before", "line": 2, "body": "Why drop b?", "headSha": "h1"}),
        )
        .await["threads"]
        .clone();
    let id = t["threads"][0]["id"].clone();
    assert_eq!(t["threads"][0]["side"], "before");
    let t = a
        .call(
            "PrService/PostComment",
            json!({"pr": pr_ref(), "path": "queue.ts", "side": "before", "line": 2, "body": "Never mind", "headSha": "h1", "replyTo": id}),
        )
        .await["threads"]
        .clone();
    assert_eq!(len(&t["threads"]), 1);
    assert_eq!(len(&t["threads"][0]["comments"]), 2);
    let p = posts(&forge);
    assert_eq!(p.len(), 2);
    assert_eq!(p[1].1["event"], "COMMENT");
    assert_eq!(p[1].1["comments"][0]["old_position"], 2);
    // Forgejo's API cannot join a conversation: the reply quotes what it answers.
    let body = p[1].1["comments"][0]["body"].as_str().unwrap();
    assert!(
        body.starts_with("> **@me** [wrote](")
            && body.contains("> Why drop b?")
            && body.ends_with("\n\nNever mind"),
        "{body}"
    );
    // A line outside the diff takes no new comment.
    let (status, _) = call(
        &a.base,
        "PrService/PostComment",
        json!({"pr": pr_ref(), "path": "queue.ts", "side": "after", "line": 50, "body": "x", "headSha": "h1"}),
    )
    .await;
    assert_ne!(status, 200);
}

#[tokio::test]
async fn a_thread_resolved_in_anvil_stays_resolved_and_forgejo_never_hears_of_it() {
    let (base, forge) = forge_with("ana").await;
    {
        let mut f = forge.lock().unwrap();
        f.reviews.insert(
            key("o/r", 1),
            vec![json!({"id": 7, "state": "COMMENT", "body": "", "user": {"login": "bo"}, "comments_count": 2,
                        "submitted_at": "2026-11-15T00:00:00Z"})],
        );
        f.review_comments.insert(
            7,
            vec![
                json!({"id": 71, "pull_request_review_id": 7, "path": "queue.ts", "position": 3, "original_position": 0,
                       "body": "C?", "user": {"login": "bo"}, "created_at": "2026-11-15T00:00:00Z",
                       "diff_hunk": "@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C"}),
                json!({"id": 72, "pull_request_review_id": 7, "path": "queue.ts", "position": 9, "original_position": 0,
                       "body": "gone", "user": {"login": "bo"}, "created_at": "2026-11-15T00:00:01Z", "diff_hunk": "",
                       "resolver": {"login": "ana"}}),
            ],
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    {
        let a = ready(&base, &db).await;
        let t = threads(&a).await;
        let by = |line: u64| {
            t["threads"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["line"] == line)
                .unwrap()
                .clone()
        };
        assert_eq!(by(3)["outdated"], json!(null));
        assert_eq!(by(9)["outdated"], true, "its line left the diff");
        assert_eq!(by(9)["forgejoResolvedBy"], "ana");
        let r = a
            .call(
                "PrService/SetThreadResolved",
                json!({"pr": pr_ref(), "threadId": "71", "resolved": true}),
            )
            .await;
        assert_eq!(r["threads"]["threads"][0]["localResolved"], true);
    }
    let a = ready(&base, &db).await;
    assert_eq!(
        threads(&a).await["threads"][0]["localResolved"],
        true,
        "kept across the restart"
    );
    assert!(posts(&forge).is_empty());
    let r = a
        .call(
            "PrService/SetThreadResolved",
            json!({"pr": pr_ref(), "threadId": "71", "resolved": false}),
        )
        .await;
    assert_eq!(r["threads"]["threads"][0]["localResolved"], json!(null));
}

/// Two hunks: new lines 1–4 and 21–23, old lines 1–3 and 20–21.
const TWO_HUNKS: &str = "diff --git a/queue.ts b/queue.ts\nindex 1111111..2222222 100644\n--- a/queue.ts\n+++ b/queue.ts\n\
                         @@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n d\n@@ -20,2 +21,3 @@\n x\n+Y\n z\n";

#[tokio::test]
async fn a_comment_on_several_lines_keeps_them_and_is_sent_with_them() {
    let (base, forge) = forge_with("ana").await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let (status, r) = draft_range(&a, "after", 2, 3).await;
    assert_eq!(status, 200, "{r}");
    let d = threads(&a).await["drafts"][0].clone();
    assert_eq!((&d["startLine"], &d["line"]), (&json!(2), &json!(3)));

    // An edit changes its lines too.
    let edit = json!({"id": d["id"], "path": "queue.ts", "side": "after", "startLine": 1, "line": 4, "body": "All of it"});
    a.call(
        "PrService/SaveDraft",
        json!({"pr": pr_ref(), "draft": edit}),
    )
    .await;
    let t = threads(&a).await;
    assert_eq!(len(&t["drafts"]), 1);
    let d = &t["drafts"][0];
    assert_eq!((&d["startLine"], &d["line"]), (&json!(1), &json!(4)));

    a.call(
        "PrService/SubmitReview",
        json!({"pr": pr_ref(), "event": "comment", "headSha": "h1"}),
    )
    .await;
    // One alone, on the old side.
    let post = json!({"pr": pr_ref(), "path": "queue.ts", "side": "before", "startLine": 1, "line": 2, "body": "Was fine", "headSha": "h1"});
    a.call("PrService/PostComment", post).await;
    // Its lines are not words: an empty one is refused still.
    let blank = json!({"pr": pr_ref(), "path": "queue.ts", "side": "after", "startLine": 1, "line": 2, "body": " ", "headSha": "h1"});
    assert_ne!(call(&a.base, "PrService/PostComment", blank).await.0, 200);
    let sent: Vec<Value> = posts(&forge)
        .iter()
        .map(|(_, p)| p["comments"][0].clone())
        .collect();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["body"], "Lines 1–4: All of it");
    assert_eq!(sent[0]["new_position"], 4);
    assert_eq!(sent[1]["body"], "Lines 1–2: Was fine");
    assert_eq!(sent[1]["old_position"], 2);
}

#[tokio::test]
async fn lines_that_do_not_follow_each_other_in_the_diff_are_refused() {
    let (base, forge) = forge_with("ana").await;
    forge
        .lock()
        .unwrap()
        .diffs
        .insert(key("o/r", 1), TWO_HUNKS.into());
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    for (what, side, start, line) in [
        ("outside the diff", "after", 22, 30),
        ("across the gap between two hunks", "after", 4, 21),
        ("onto a line only the other side has", "before", 3, 4),
        ("backwards", "after", 4, 2),
    ] {
        let (status, e) = draft_range(&a, side, start, line).await;
        assert_ne!(status, 200, "{what}");
        assert!(
            e["message"].as_str().unwrap().contains("follow each other"),
            "{what}: {e}"
        );
        let post = json!({"pr": pr_ref(), "path": "queue.ts", "side": side, "startLine": start, "line": line, "body": "x", "headSha": "h1"});
        let (status, _) = call(&a.base, "PrService/PostComment", post).await;
        assert_ne!(status, 200, "{what}, posted now");
    }
    assert_eq!(len(&threads(&a).await["drafts"]), 0);
    assert!(posts(&forge).is_empty());

    // Lines the diff no longer has don't stand in the way of an edit's text; new ones are looked up.
    let (status, _) = draft_range(&a, "after", 21, 23).await;
    assert_eq!(status, 200);
    let id = threads(&a).await["drafts"][0]["id"].clone();
    forge
        .lock()
        .unwrap()
        .diffs
        .insert(key("o/r", 1), DIFF.into());
    let a = ready(&base, &dir.path().join("a.db")).await;
    let edit = |line: u32| json!({"pr": pr_ref(), "draft": {"id": id, "path": "queue.ts", "side": "after", "startLine": 21, "line": line, "body": "Still"}});
    assert_eq!(
        a.call("PrService/SaveDraft", edit(23)).await["threads"]["drafts"][0]["body"],
        "Still"
    );
    assert_ne!(call(&a.base, "PrService/SaveDraft", edit(24)).await.0, 200);
}
