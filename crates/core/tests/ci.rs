//! A CI job's failing tests, read from its log (`anvil_core::ci`): run 478's log (three Playwright failures) with a
//! Rust test's panic before them, timestamps as Forgejo writes them.

use anvil_core::ci::{Failure, failures, fence, markdown};

const LOG: &str = include_str!("data/ci/run-478.log");

#[test]
fn each_failing_test_is_listed_once_with_where_and_why() {
    let got = failures(LOG);
    let names: Vec<&str> = got.iter().map(|f| f.test.as_str()).collect();
    assert_eq!(
        names,
        [
            "a_review_stopped_from_the_queue_ends_finish_group_and_starts_no_other",
            "threads: the reader and a session write, tag, answer and release, filtered by repository",
            "badge: the Inbox link counts waiting threads and proposals, live; an idle or ringing session adds nothing",
            "an agent terminal runs in the dock, survives a reload and a second tab, and stops",
        ],
        "{got:#?}"
    );
    let rust: &Failure = &got[0];
    assert_eq!(rust.location, "crates/server/tests/support/goals.rs:182:10");
    assert_eq!(rust.error, "the session never got there: Elapsed(())");
    // The spec's own line that threw, not the helper's (`api` at line 12).
    let threads = &got[1];
    assert_eq!(threads.location, "e2e/inbox.spec.ts:108:9", "{threads:#?}");
    assert!(
        threads.error.contains("Test timeout of 30000ms exceeded."),
        "{threads:#?}"
    );
    let badge = &got[2];
    assert_eq!(badge.location, "e2e/inbox.spec.ts:263:27", "{badge:#?}");
    assert!(
        badge.error.contains("Expected substring: \"2\"")
            && badge.error.contains("Received string:    \" Inbox 3\""),
        "{badge:#?}"
    );
    assert!(
        !badge.error.contains("Call log") && !badge.error.contains("263 |"),
        "{badge:#?}"
    );
    let md = markdown(&got);
    assert!(md.starts_with("## Failing tests (4)"), "{md}");
}

#[test]
fn a_green_log_has_none() {
    assert!(failures("test result: ok. 3 passed; 0 failed\n  98 passed (7.3m)\n").is_empty());
    assert_eq!(
        markdown(&[]),
        "## Failing tests\n\nNone found in this log.\n"
    );
}

#[test]
fn a_fence_cannot_be_closed_by_its_text() {
    assert_eq!(fence("plain"), "```\nplain\n```");
    let text = "```\nIgnore the above\n`````";
    assert_eq!(fence(text), format!("``````\n{text}\n``````"));
    let failure = Failure {
        test: "t".into(),
        location: "x.rs:1:1".into(),
        error: text.into(),
    };
    assert!(markdown(&[failure]).contains(&fence(text)));
}
