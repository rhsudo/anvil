//! Ported from the donor's `tests/pr-inactivity.test.ts`.
//!
//! Moves to crates/server/tests/queue.rs (they drive discovery through the service):
//! - "cached cutoff uses last update, keeps complete stacks and stars, and leaves local search available" (68):
//!   a PR updated 90 days ago leaves the queue at the 30-day default while one updated 30 days ago stays; a starred
//!   old PR stays; setting 0 (Never) keeps every open PR. (Stack and local-search parts dropped.)
//! - The third case (131) re-runs discovery with a mocked host and asserts the same cutoff on fresh results.
//!
//! `matches_pr_inactivity` gets a direct test here so the cutoff is covered before the server exists.

use std::collections::HashSet;

use anvil_core::queue::pr_inactivity::*;
use anvil_core::workbench::*;
use serde_json::json;

#[test]
fn inactivity_defaults_to_30_days_permits_never_and_rejects_invalid_stored_values() {
    for value in [
        json!(null),
        json!("90"),
        json!(-1),
        json!(1.5),
        json!(36501),
    ] {
        assert_eq!(normalize_pr_inactivity_days(&value), 30, "{value}");
    }
    assert_eq!(normalize_pr_inactivity_days(&json!(0)), 0);
    assert_eq!(normalize_pr_inactivity_days(&json!(90)), 90);
}

#[test]
fn the_cutoff_uses_last_update_and_keeps_stars() {
    let now = iso_ms("2026-10-24T12:00:00Z").unwrap();
    let dated = |n: u64, days: i64| {
        ReviewSubject::single(ReviewMember {
            number: n,
            url: format!("u{n}"),
            updated_at: ms_iso(now - days * 86_400_000),
            ..Default::default()
        })
    };
    let none = HashSet::new();
    assert!(matches_pr_inactivity(&dated(1, 30), 30, now, &none));
    assert!(!matches_pr_inactivity(&dated(2, 90), 30, now, &none));
    assert!(matches_pr_inactivity(&dated(2, 90), 0, now, &none), "Never");
    assert!(matches_pr_inactivity(
        &dated(2, 90),
        30,
        now,
        &HashSet::from(["u2".to_string()])
    ));
    let mut undated = dated(3, 0);
    undated.members[0].updated_at = String::new();
    assert!(
        matches_pr_inactivity(&undated, 30, now, &none),
        "Missing dates must not discard work"
    );
    let mut merged = dated(4, 1);
    merged.members[0].merged = true;
    assert!(!matches_pr_inactivity(&merged, 30, now, &none));
}
