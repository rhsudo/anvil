//! Ported from the donor's `lib/starred-prs.ts`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::workbench::{Attention, QueueItem, ReviewMember, ReviewSubject};

/// A starred PR. The full member is kept, so a PR that closes or leaves discovery stays listed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarredPr {
    pub member: ReviewMember,
    pub starred_at: String,
}

pub fn is_starred_subject(subject: &ReviewSubject, urls: &HashSet<String>) -> bool {
    subject.members.iter().any(|m| urls.contains(&m.url))
}

/// Stable partition keeps the existing priority within each group.
pub fn starred_first<T>(items: Vec<T>, starred: impl Fn(&T) -> bool) -> Vec<T> {
    let (mut first, rest): (Vec<T>, Vec<T>) = items.into_iter().partition(|i| starred(i));
    first.extend(rest);
    first
}

/// Updated, then requested, then other; starred items first within that order.
pub fn order_queue_items(items: Vec<QueueItem>) -> Vec<QueueItem> {
    let mut by_attention = items;
    // `sort_by_key` is stable, like the donor's per-category filters.
    by_attention.sort_by_key(|i| match i.attention {
        Attention::Updated => 0,
        Attention::Requested => 1,
        Attention::Other => 2,
    });
    starred_first(by_attention, |i| i.starred == Some(true))
}
