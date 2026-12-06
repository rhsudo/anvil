//! Ported from the donor's `tests/starred-prs.test.ts` (the pure ordering case, 120).
//!
//! Moves to crates/server/tests/queue.rs (store or workbench service):
//! - "stars persist independently of queue discovery, stay account scoped and are idempotent" (48): starring
//!   #1,#2 as `Alice` then #1 as `alice` keeps 2 rows for `ALICE` after restart, none for `bob`; unstarring #1
//!   leaves [2]; a PR whose URL is not on the configured host is refused.
//! - "a rejected change leaves the previous bookmark set intact" (76): a failed save keeps [1].
//! - "update saves only changed members and copies them from the live queue" (95): refreshing starred members
//!   saves only those that changed (keeping their order and `starredAt`); the saved copy survives a restart.
//! - "starring uses no host reads, pins stacks and retains completed PRs…" (131): minus stacks — starring needs no
//!   Forgejo request; `starredOnly` matches the row and a saved view counts it; a starred PR that merged and left
//!   discovery is still listed, merged, after a restart, and matches a title query.

use anvil_core::queue::starred_prs::order_queue_items;
use anvil_core::workbench::{Attention, QueueItem, ReviewMember, ReviewSubject};

fn member(number: u64) -> ReviewMember {
    ReviewMember {
        number,
        url: format!("https://forgejo.example/owner/repo/pulls/{number}"),
        ..Default::default()
    }
}

#[test]
fn starred_prs_precede_every_attention_category_while_keeping_existing_order_within_groups() {
    let items: Vec<QueueItem> = (1..=4)
        .map(|n| QueueItem {
            subject: ReviewSubject::single(member(n)),
            attention: match n {
                1 => Attention::Updated,
                2 => Attention::Requested,
                _ => Attention::Other,
            },
            starred: Some(n >= 3),
            ..Default::default()
        })
        .collect();
    let order: Vec<u64> = order_queue_items(items)
        .iter()
        .map(|i| i.subject.members[0].number)
        .collect();
    assert_eq!(order, [3, 4, 1, 2]);
}
