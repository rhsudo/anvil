//! Ported from the donor's `tests/feedback.test.ts`: the parts of `lib/feedback.ts` the Summary timeline needs. The
//! timeline cases (469, 512) are in `feedback_timeline.rs`; Forgejo's events replace `feedbackEvents` in
//! `forgejo_timeline.rs`.
//!
//! Dropped:
//! - "feedback loads and paginates reviews/comments in the shared discussion read" (92): the dropped host's API and cache.
//! - "general replies validate ownership and link their source…" (101): comment writing.
//! - "review requests refresh permissions and decisions, target one reviewer…" (113): writing actions.
//! - "unread is account/source scoped…" (128): read fingerprints not ported.
//! - "later approvals/dismissals supersede change requests…" (145): response-needed, not the timeline.
//! - "stack-wide activity ordering includes replies and edits…" (154): stacks.
//! - "disk hydration displays immediately…" (168): the dropped host's discussion cache.
//! - "<host> Actions filter hides either login spelling…" (197): dropped-host-only filter.
//! - "Code feedback uses current coordinates only on the matching revision and side" (211): code context, later group.
//! - "Feedback carries both revision SHAs for safe links back to Changes" (227): code threads, later group.
//! - "response evidence excludes own/resolved/automation-only threads…" (243): response-needed.
//! - "changes requested persists through a comment…" (267): response-needed.
//! - "response decisions use current revision signals…" (280): response-needed.
//! - "response links select the exact kind of outstanding feedback…" (294): response targets not ported.
//! - "a thread waits for you when its last human comment is from someone else…" (323): threads, unread.
//! - "the unresolved count matches <host>…" (341): threads, notifications.
//! - "your pending review comments are marked, never counted and never unread" (375): threads, unread.
//! - "hidden comments never make feedback unread" (418): unread.
//! - "newer signals carry resolutions made on <host>…" (427): queue signals, threads.
//! - "the Changes file tree counts conversations open on the current diff" (452): code threads.
//! - "a review indexes its code threads by file path…" (581): `threadIndex` not ported (no code threads yet).
//!
//! From 545 only `plainCommentText` and `chronologicalThread` are ported; `mentionsAccount`, `diffHunkAnchor` and
//! `sortFeedback` are not.

use anvil_core::pr::feedback::{
    FeedbackItem, chronological_thread, feedback_items, feedback_key, plain_comment_text,
};

fn review(id: &str, verdict: &str, body: &str) -> FeedbackItem {
    FeedbackItem {
        id: id.into(),
        kind: "review".into(),
        verdict: verdict.into(),
        author: "maya".into(),
        at: "2026-11-01T10:00:00Z".into(),
        body: body.into(),
        url: format!("https://forgejo.example/o/r/pulls/1#{id}"),
    }
}

#[test]
fn an_inline_comment_appears_once_not_also_as_its_empty_comment_review() {
    // The inline comment itself (thread T9) is a code comment, shown by a later group; here only the reviews.
    let reviews = vec![
        // Forgejo's wrapper for the inline comment: COMMENTED, no body.
        (review("R9", "COMMENTED", ""), true),
        // A comment review with a summary is its own feedback.
        (review("R10", "COMMENTED", "Two small things inline."), true),
        // An empty comment review whose thread is gone stays as an event.
        (review("R11", "COMMENTED", ""), false),
        // A pending review is not submitted yet.
        (review("R12", "PENDING", "draft"), false),
    ];
    let mut ids: Vec<String> = feedback_items(vec![], reviews)
        .into_iter()
        .map(|item| item.id)
        .collect();
    ids.sort();
    assert_eq!(ids, ["R10", "R11"]);
}

#[test]
fn items_are_newest_first_and_keyed_by_pr() {
    let mut older = review("C1", "", "hi");
    older.kind = "comment".into();
    let mut newer = review("R1", "APPROVED", "");
    newer.at = "2026-11-01T06:00:00-05:00".into(); // 11:00Z, after the comment
    let items = feedback_items(vec![older], vec![(newer, false)]);
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["R1", "C1"]
    );
    assert_eq!(
        feedback_key("https://forgejo.example/o/r/pulls/1", &items[0]),
        "https://forgejo.example/o/r/pulls/1#R1"
    );
}

#[test]
fn previews_read_bot_html_as_text_and_threads_read_oldest_first() {
    // A Linear link-back comment showed its raw tags in the list.
    assert_eq!(
        plain_comment_text(
            "<!-- linear-linkback -->\n<details>\n<summary><a href=\"https://linear.app/x\">SEED-412 Confirm uploads</a></summary>\n<p>Linked &amp; tracked.</p>\n</details>"
        ),
        "SEED-412 Confirm uploads Linked & tracked."
    );
    assert_eq!(
        plain_comment_text("## Keep [the guard](https://x) on **`retries`**"),
        "Keep the guard on retries"
    );
    let out = chronological_thread(&["2026-11-02", "2026-11-01"], |c| c);
    assert_eq!(out, ["2026-11-01", "2026-11-02"]);
    // Forgejo sends local offsets: 04:00-05:00 is 09:00Z, before 10:00Z, though its text sorts first either way here,
    // and 06:00-05:00 (11:00Z) is after 10:00Z though its text sorts before it.
    let out = chronological_thread(
        &[
            "2026-11-01T10:00:00Z",
            "2026-11-01T06:00:00-05:00",
            "2026-11-01T04:00:00-05:00",
        ],
        |c| c,
    );
    assert_eq!(
        out,
        [
            "2026-11-01T04:00:00-05:00",
            "2026-11-01T10:00:00Z",
            "2026-11-01T06:00:00-05:00"
        ]
    );
}
