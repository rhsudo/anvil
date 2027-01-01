//! Comments and reviews (G10). Ported from the donor's `tests/review-comment.test.ts` (the patch-line inventory, one
//! line at a time: Forgejo has no ranges) and `tests/review-write.test.ts` (rejections, folding, a moved head). Not
//! ported: ranges, gutter drag selections and the item-under-review composer session (no ranges, no V/n review),
//! suggestions (G12), the signature (none), and the old host's transport cases (no-cache headers, the revision read twice
//! around the file list, file pages, replayed writes). `review-threads.test.ts` is GraphQL reads and caches, except
//! the placement rule, ported as the outdated cases here.

use std::collections::HashSet;

use anvil_core::diff::gaps::Side::{After, Before};
use anvil_core::diff::lines::patch_lines;
use anvil_core::pr::review_threads::*;
use anvil_core::pr::review_write::*;
use anvil_core::queue::response_needed::{response_needed, thread_signals};
use anvil_core::queue::signals::SignalReview;

const PATCH: &str = "@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n d\n@@ -19,2 +20,3 @@\n x\n+y\n z";

fn lines() -> DiffLines {
    [("queue.ts".to_string(), patch_lines(PATCH))].into()
}

#[test]
fn only_lines_of_the_patch_take_a_comment_on_their_side() {
    let l = patch_lines(PATCH);
    for key in [
        (After, 1),
        (After, 2),
        (After, 3),
        (After, 4),
        (Before, 1),
        (Before, 2),
        (Before, 3),
    ] {
        assert!(l.contains_key(&key), "{key:?}");
    }
    assert_eq!(l[&(After, 2)], "B");
    // The gap between hunks, and old line 4, are not in the patch.
    for key in [(After, 5), (After, 19), (Before, 4), (After, 23)] {
        assert!(!l.contains_key(&key), "{key:?}");
    }
    assert!(l.contains_key(&(After, 21)) && l.contains_key(&(Before, 20)));
}

fn pr(head: &str) -> PrNow<'_> {
    PrNow {
        open: true,
        local: false,
        is_author: false,
        head_sha: head,
    }
}

#[test]
fn a_comment_posted_now_goes_on_its_side_and_line() {
    let c = plan_comment(
        "queue.ts",
        After,
        3,
        "Why C?",
        false,
        "head",
        &pr("head"),
        &lines(),
    )
    .unwrap();
    assert_eq!((c.new_position, c.old_position), (3, 0));
    let c = plan_comment(
        "queue.ts",
        Before,
        2,
        "Kept b?",
        false,
        "head",
        &pr("head"),
        &lines(),
    )
    .unwrap();
    assert_eq!((c.new_position, c.old_position), (0, 2));
}

#[test]
fn a_comment_refuses_unknown_files_lines_outside_the_diff_and_empty_text() {
    let l = lines();
    let p = pr("head");
    assert!(plan_comment("wrong.ts", After, 3, "x", false, "head", &p, &l).is_err());
    assert!(plan_comment("queue.ts", After, 999, "x", false, "head", &p, &l).is_err());
    assert!(plan_comment("queue.ts", Before, 4, "x", false, "head", &p, &l).is_err());
    // A reply follows its thread, wherever that is now.
    assert!(plan_comment("queue.ts", After, 999, "x", true, "head", &p, &l).is_ok());
    assert!(plan_comment("queue.ts", After, 3, " ", false, "head", &p, &l).is_err());
    assert!(
        plan_comment(
            "queue.ts",
            After,
            3,
            &"x".repeat(65_537),
            false,
            "head",
            &p,
            &l
        )
        .is_err()
    );
}

#[test]
fn a_moved_head_or_a_closed_pr_never_posts_and_keeps_the_drafts() {
    let e = plan_comment(
        "queue.ts",
        After,
        3,
        "x",
        false,
        "old",
        &pr("head"),
        &lines(),
    )
    .unwrap_err();
    assert!(e.contains("changed") && e.contains(KEPT));
    let e = plan_review(ReviewEvent::Approve, "", &[], "old", &pr("head"), &lines()).unwrap_err();
    assert!(e.contains("changed"));
    let closed = PrNow {
        open: false,
        ..pr("head")
    };
    assert!(plan_review(ReviewEvent::Approve, "", &[], "head", &closed, &lines()).is_err());
}

fn draft(line: u32, body: &str, head: &str) -> DraftComment {
    DraftComment {
        path: "queue.ts".into(),
        side: After,
        line,
        body: body.into(),
        head_sha: head.into(),
    }
}

#[test]
fn a_review_sends_drafts_inline_and_folds_the_rest_into_its_body() {
    let drafts = [
        draft(3, "Inline", "head"),
        draft(99, "Outside", "head"),
        draft(2, "Earlier", "old"),
    ];
    let r = plan_review(
        ReviewEvent::Comment,
        "Summary",
        &drafts,
        "head",
        &pr("head"),
        &lines(),
    )
    .unwrap();
    assert_eq!(r.event, ReviewEvent::Comment);
    assert_eq!(r.comments.len(), 1);
    assert_eq!(r.comments[0].body, "Inline");
    assert_eq!(r.folded, 2);
    assert!(r.body.starts_with("Summary"));
    assert!(r.body.contains("**queue.ts:99** — Outside") && r.body.contains("Earlier"));
}

#[test]
fn a_range_posts_on_its_last_line_and_file_or_general_notes_fold_without_a_line() {
    // Forgejo takes one line: an AI finding on lines 2–3 posts on 3 and names its range (G14b).
    assert_eq!(ranged(2, 3, "Leaks"), "Lines 2–3: Leaks");
    assert_eq!(ranged(0, 3, "One"), "One");
    assert_eq!(ranged(3, 3, "Same"), "Same");
    let file = DraftComment {
        line: 0,
        ..draft(0, "Split it", "head")
    };
    let general = DraftComment {
        path: String::new(),
        ..draft(0, "Overall fine", "head")
    };
    let r = plan_review(
        ReviewEvent::Comment,
        "",
        &[file, general],
        "head",
        &pr("head"),
        &lines(),
    )
    .unwrap();
    assert_eq!(r.folded, 2);
    assert!(r.body.contains("**queue.ts** — Split it"), "{}", r.body);
    assert!(r.body.ends_with("\n\nOverall fine"), "{}", r.body);
}

#[test]
fn a_review_needs_words_unless_it_approves_and_the_author_only_comments() {
    let (l, p) = (lines(), pr("head"));
    assert!(plan_review(ReviewEvent::Comment, " ", &[], "head", &p, &l).is_err());
    assert!(plan_review(ReviewEvent::RequestChanges, "", &[], "head", &p, &l).is_err());
    assert_eq!(
        plan_review(ReviewEvent::Approve, "", &[], "head", &p, &l)
            .unwrap()
            .event,
        ReviewEvent::Approve
    );
    // Comments alone are enough.
    assert!(
        plan_review(
            ReviewEvent::Comment,
            "",
            &[draft(3, "x", "head")],
            "head",
            &p,
            &l
        )
        .is_ok()
    );
    let mine = PrNow {
        is_author: true,
        ..pr("head")
    };
    assert!(plan_review(ReviewEvent::Approve, "", &[], "head", &mine, &l).is_err());
    assert!(plan_review(ReviewEvent::RequestChanges, "No", &[], "head", &mine, &l).is_err());
    assert!(plan_review(ReviewEvent::Comment, "Note", &[], "head", &mine, &l).is_ok());
    // A Local PR is refused in Anvil's name.
    let local = PrNow {
        local: true,
        ..mine
    };
    let why = plan_review(ReviewEvent::Approve, "", &[], "head", &local, &l).unwrap_err();
    assert_eq!(why, "You can only comment on your own PR.");
    // An empty draft stops the review.
    assert!(
        plan_review(
            ReviewEvent::Comment,
            "x",
            &[draft(3, "", "head")],
            "head",
            &p,
            &l
        )
        .is_err()
    );
}

fn comment(id: i64, author: &str, line: u32, at: &str, hunk: &str) -> ReviewComment {
    ReviewComment {
        id,
        review_id: 1,
        author: author.into(),
        body: format!("c{id}"),
        created_at: at.into(),
        path: "queue.ts".into(),
        side: After,
        line,
        diff_hunk: hunk.into(),
        resolver: None,
    }
}

#[test]
fn comments_on_one_line_are_one_thread_oldest_first() {
    let threads = group_threads(
        vec![
            comment(3, "ann", 3, "2026-01-03", "@@ -1 +1 @@\n+C"),
            comment(1, "bob", 3, "2026-01-01", "@@ -1 +1 @@\n+C"),
            comment(2, "bob", 2, "2026-01-02", ""),
        ],
        &lines(),
    );
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].line, 2);
    let t = &threads[1];
    assert_eq!(t.id, "1", "the first comment names the thread");
    assert_eq!(t.comments.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 3]);
    assert!(!t.outdated);
}

#[test]
fn a_thread_is_outdated_when_its_line_left_the_diff_or_now_reads_differently() {
    let threads = group_threads(
        vec![
            comment(1, "bob", 99, "1", ""),
            comment(2, "bob", 2, "2", "@@ -1 +1 @@\n+not B"),
            ReviewComment {
                path: "gone.ts".into(),
                ..comment(3, "bob", 2, "3", "")
            },
            ReviewComment {
                resolver: Some("ann".into()),
                ..comment(4, "bob", 3, "4", "@@ -1 +1 @@\n context\n+C")
            },
        ],
        &lines(),
    );
    let by = |id: &str| threads.iter().find(|t| t.id == id).unwrap();
    assert!(by("1").outdated && by("2").outdated && by("3").outdated);
    assert!(!by("4").outdated);
    assert_eq!(by("4").resolved_by.as_deref(), Some("ann"));
}

#[test]
fn your_pr_needs_a_response_when_someone_else_spoke_last_or_asked_for_changes() {
    let threads = group_threads(
        vec![
            comment(1, "me", 2, "1", ""),
            comment(2, "bob", 2, "2", ""),
            comment(3, "bob", 3, "3", ""),
            comment(4, "me", 3, "4", ""),
            comment(5, "renovate[bot]", 4, "5", ""),
        ],
        &lines(),
    );
    let none = HashSet::new();
    let t = thread_signals(&threads, "me", "me");
    let r = response_needed(true, "me", "me", Some(&t), &none, &[]);
    assert_eq!(
        (
            r.unresolved_threads,
            r.awaiting_reply,
            r.changes_requested,
            r.complete
        ),
        (3, 1, false, true)
    );
    // Resolved in Anvil: no longer waiting.
    let r = response_needed(
        true,
        "me",
        "me",
        Some(&t),
        &HashSet::from(["1".to_string()]),
        &[],
    );
    assert_eq!((r.unresolved_threads, r.awaiting_reply), (2, 0));
    let asks = SignalReview {
        url: String::new(),
        author: "bob".into(),
        state: "CHANGES_REQUESTED".into(),
        submitted_at: String::new(),
        head_sha: None,
    };
    assert!(
        response_needed(true, "me", "me", None, &none, std::slice::from_ref(&asks))
            .changes_requested
    );
    // Unread threads: not complete.
    assert!(!response_needed(true, "me", "me", None, &none, &[]).complete);
    // Someone else's PR, or a closed one, asks nothing.
    assert_eq!(
        response_needed(
            true,
            "bob",
            "me",
            Some(&t),
            &none,
            std::slice::from_ref(&asks)
        )
        .awaiting_reply,
        0
    );
    assert!(!response_needed(false, "me", "me", Some(&t), &none, &[asks]).changes_requested);
}

#[test]
fn a_reply_quotes_the_comment_it_answers_for_forgejo() {
    let to = ReviewComment {
        body: format!("Why **three**?\nReally.{}", "x".repeat(400)),
        ..comment(11, "ben", 3, "1", "")
    };
    let r = quoted_reply(&to, "http://forge/o/r/pulls/1#issuecomment-11", "Because.");
    let (quote, reply) = r.split_once("\n\n").unwrap();
    assert!(quote.starts_with(
        "> **@ben** [wrote](http://forge/o/r/pulls/1#issuecomment-11):\n> Why **three**?\n> Really."
    ));
    assert!(
        quote.ends_with('…') && quote.chars().count() < 400,
        "capped at 300 characters"
    );
    assert_eq!(reply, "Because.");
}

#[test]
fn a_deleted_line_that_reads_like_a_file_header_is_still_a_line() {
    let l = patch_lines(
        "diff --git a/m.sql b/m.sql\n--- a/m.sql\n+++ b/m.sql\n@@ -1,3 +1,2 @@\n keep\n--- drop the column\n-- also gone\n+++ added\n\\ No newline at end of file",
    );
    assert_eq!(l[&(Before, 2)], "-- drop the column");
    assert_eq!(l[&(Before, 3)], "- also gone");
    assert_eq!(l[&(After, 2)], "++ added");
    assert_eq!(
        l.len(),
        5,
        "keep on both sides, two deleted, one added; the headers are not lines"
    );
}
