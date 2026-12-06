//! Ported from the donor's `lib/pr-list-sort.ts`. `sortSavedReviews` arrives with saved explanations (G7); the
//! option labels are UI text and live in the Svelte UI.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::collate::natural_cmp;
use crate::pr::review_status::{ReviewStatusKind, pr_review_status};
use crate::queue::signals::{QueueSignals, queue_signal_key};
use crate::workbench::{Attention, QueueItem, ReviewMember, iso_ms};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrSortKey {
    #[default]
    Priority,
    Updated,
    Created,
    Size,
    Unread,
    Status,
    Author,
    Repo,
    Title,
    /// Saved explanations only (G7).
    Generated,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrListSort {
    pub key: PrSortKey,
    pub direction: SortDirection,
    pub starred_first: bool,
}

impl Default for PrListSort {
    fn default() -> Self {
        PrListSort {
            key: PrSortKey::Priority,
            direction: SortDirection::Asc,
            starred_first: true,
        }
    }
}

pub fn reversible_sort(key: PrSortKey) -> bool {
    !matches!(
        key,
        PrSortKey::Priority | PrSortKey::Unread | PrSortKey::Status
    )
}

pub fn default_sort_direction(key: PrSortKey) -> SortDirection {
    match key {
        PrSortKey::Updated | PrSortKey::Created | PrSortKey::Generated => SortDirection::Desc,
        _ => SortDirection::Asc,
    }
}

pub fn normalize_pr_list_sort(value: &Value, saved_reviews: bool) -> PrListSort {
    let field = |k: &str| value.get(k).cloned().unwrap_or(Value::Null);
    let key = serde_json::from_value::<PrSortKey>(field("key"))
        .ok()
        .filter(|k| saved_reviews || *k != PrSortKey::Generated)
        .unwrap_or_default();
    let direction = serde_json::from_value::<SortDirection>(field("direction"))
        .ok()
        .filter(|_| reversible_sort(key))
        .unwrap_or_else(|| default_sort_direction(key));
    PrListSort {
        key,
        direction,
        starred_first: value.get("starredFirst") != Some(&Value::Bool(false)),
    }
}

const STATUS_ORDER: [ReviewStatusKind; 6] = [
    ReviewStatusKind::ChangesRequested,
    ReviewStatusKind::AwaitingReview,
    ReviewStatusKind::Approved,
    ReviewStatusKind::Draft,
    ReviewStatusKind::Merged,
    ReviewStatusKind::Closed,
];

fn timestamp(members: &[ReviewMember], updated: bool) -> Option<i64> {
    let dates: Option<Vec<i64>> = members
        .iter()
        .map(|m| {
            iso_ms(if updated {
                &m.updated_at
            } else {
                &m.created_at
            })
        })
        .collect();
    let dates = dates?;
    if updated {
        dates.into_iter().max()
    } else {
        dates.into_iter().min()
    }
}

fn changed_lines(members: &[ReviewMember]) -> Option<u64> {
    if members.is_empty() {
        return None;
    }
    members
        .iter()
        .map(|m| Some(m.additions? + m.deletions?))
        .sum()
}

enum Key {
    Text(String),
    Num(f64),
}

fn non_empty(s: &str) -> Option<Key> {
    (!s.is_empty()).then(|| Key::Text(s.to_string()))
}

fn sort_value(
    item: &QueueItem,
    key: PrSortKey,
    by_revision: &HashMap<String, &QueueSignals>,
) -> Option<Key> {
    let members = &item.subject.members;
    let root = members.first();
    match key {
        PrSortKey::Priority => Some(Key::Num(match item.attention {
            Attention::Updated => 0.0,
            Attention::Requested => 1.0,
            Attention::Other => 2.0,
        })),
        PrSortKey::Updated => timestamp(members, true).map(|t| Key::Num(t as f64)),
        PrSortKey::Created => timestamp(members, false).map(|t| Key::Num(t as f64)),
        // Queue items carry no generation date.
        PrSortKey::Generated => None,
        PrSortKey::Size => changed_lines(members).map(|n| Key::Num(n as f64)),
        PrSortKey::Unread => {
            let unread = item.unread_urls.as_ref().is_some_and(|u| !u.is_empty());
            Some(Key::Num(if unread { 0.0 } else { 1.0 }))
        }
        PrSortKey::Title => non_empty(root.map_or(&item.subject.title, |m| &m.title)),
        PrSortKey::Author => root.and_then(|m| non_empty(&m.author)),
        PrSortKey::Repo => root.and_then(|m| non_empty(&m.repo)),
        PrSortKey::Status => members
            .iter()
            .filter_map(|m| {
                let signals = by_revision
                    .get(&queue_signal_key(&m.url, &m.head_sha))
                    .copied();
                let kind = pr_review_status(m, signals, false, 0).kind;
                STATUS_ORDER.iter().position(|k| *k == kind)
            })
            .min()
            .map(|rank| Key::Num(rank as f64)),
    }
}

pub fn sort_queue_items(
    items: &[QueueItem],
    sort: &PrListSort,
    signals: &[QueueSignals],
) -> Vec<QueueItem> {
    let by_revision: HashMap<String, &QueueSignals> = signals
        .iter()
        .map(|s| (queue_signal_key(&s.url, &s.head_sha), s))
        .collect();
    let mut rows: Vec<_> = items
        .iter()
        .map(|item| (item, sort_value(item, sort.key, &by_revision)))
        .collect();
    let starred = |item: &QueueItem| item.starred == Some(true);
    rows.sort_by(|(a, av), (b, bv)| {
        if sort.starred_first && starred(a) != starred(b) {
            return if starred(a) {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let id = || natural_cmp(&a.subject.id, &b.subject.id);
        let (av, bv) = match (av, bv) {
            (Some(av), Some(bv)) => (av, bv),
            // Missing values go last in both directions.
            _ => return av.is_none().cmp(&bv.is_none()).then_with(id),
        };
        let compared = match (av, bv) {
            (Key::Text(x), Key::Text(y)) => natural_cmp(x, y),
            (Key::Num(x), Key::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
            _ => Ordering::Equal,
        };
        if compared != Ordering::Equal {
            return if sort.direction == SortDirection::Desc {
                compared.reverse()
            } else {
                compared
            };
        }
        if sort.key == PrSortKey::Priority {
            // Newest update first; equal dates keep discovery order (the sort is stable).
            let updated = |i: &QueueItem| timestamp(&i.subject.members, true).unwrap_or(0);
            return updated(b).cmp(&updated(a));
        }
        id()
    });
    rows.into_iter().map(|(item, _)| item.clone()).collect()
}
