//! Ported from the donor's `tests/muted-prs.test.ts`. Every donor case goes through the store or the workbench
//! service; only the summary half of "rows carry summary fields only" (244) is pure and is kept here.
//!
//! Dropped:
//! - "search removes muted saved content and recents immediately…" (185): command search is G15.
//! - "a saved mute file imports once…" (277): migrates the donor's pre-database file; Anvil never had one.
//!
//! Moves to crates/server/tests/queue.rs:
//! - "mutes persist independently of queue discovery, stay account scoped and are idempotent" (56): muting #1,#2
//!   as `Alice` then #1 as `alice` keeps 2 rows for `ALICE` after restart, none for `bob`; unmuting #1 by URL leaves
//!   [2]; a PR whose URL is not on the configured host is refused.
//! - "a rejected change leaves the previous mute set intact" (83): a failed save keeps [1].
//! - "muting projects stacks, hides saved reviews and stars, stops briefings and restores without network" (103):
//!   minus stacks, reviews and briefings — a muted PR leaves the queue and the starred list; unmuting brings it back
//!   with no Forgejo request.
//! - "rows carry summary fields only" (244), store half: the full PR (a 10 000-character description) stays
//!   readable for an unmute.
//! - "description survives restart" (310): the full muted PR reads back equal after a restart.
//! - "order survives restart" (322): mute [3,1], [2], unmute 3, mute 3, re-mute 1 renamed → rows [1,2,3]; the
//!   re-muted #1 keeps its place and first `mutedAt` but takes the new title.

use std::collections::HashSet;

use anvil_core::queue::muted_prs::{summary_of, without_muted_members};
use anvil_core::workbench::{ReviewMember, ReviewSubject};

fn member(number: u64) -> ReviewMember {
    ReviewMember {
        number,
        repo: "owner/repo".into(),
        url: format!("https://forgejo.example/owner/repo/pulls/{number}"),
        title: format!("PR {number}"),
        description: "x".repeat(10_000),
        ..Default::default()
    }
}

#[test]
fn rows_carry_summary_fields_only() {
    let value = serde_json::to_value(summary_of(&member(1))).unwrap();
    let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "author", "isDraft", "merged", "number", "repo", "state", "title", "url"
        ]
    );
}

#[test]
fn a_muted_pr_leaves_its_subject() {
    let subject = ReviewSubject::single(member(1));
    assert_eq!(
        without_muted_members(&subject, &HashSet::from([member(1).url])),
        None
    );
    assert_eq!(
        without_muted_members(&subject, &HashSet::from([member(2).url])),
        Some(subject)
    );
}
