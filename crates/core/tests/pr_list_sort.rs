//! Ported from the donor's `tests/pr-list-sort.test.ts`.
//!
//! Dropped: "stacks use member aggregates and keep dependency order" (30, stacks are not in the port); "saved reviews
//! sort locally…" (63, `sortSavedReviews` arrives with saved explanations in G7). Trimmed: the stack row of "review
//! status uses matching cached revisions…" (51); the `prioritizeBriefings` half of "unread sorts and briefing
//! eligibility…" (58, briefings group).

use anvil_core::queue::filters::{active_queue_filter_count, normalize_queue_filters};
use anvil_core::queue::pr_list_sort::*;
use anvil_core::queue::saved_views::*;
use anvil_core::queue::signals::{QueueSignals, Readiness};
use anvil_core::workbench::*;
use serde_json::json;

fn member(n: u64) -> ReviewMember {
    ReviewMember {
        number: n,
        url: format!("https://forgejo.example/org/repo/pulls/{n}"),
        repo: "org/repo".into(),
        title: format!("PR {n}"),
        author: "alice".into(),
        head_sha: format!("head{n}"),
        created_at: "2026-10-01".into(),
        updated_at: "2026-10-20".into(),
        additions: Some(5),
        deletions: Some(2),
        ..Default::default()
    }
}

fn item(id: &str, m: ReviewMember) -> QueueItem {
    QueueItem {
        subject: ReviewSubject {
            id: id.into(),
            ..ReviewSubject::single(m)
        },
        ..Default::default()
    }
}

fn sort(key: PrSortKey, direction: SortDirection, starred_first: bool) -> PrListSort {
    PrListSort {
        key,
        direction,
        starred_first,
    }
}

fn ids(items: Vec<QueueItem>) -> Vec<String> {
    items.into_iter().map(|i| i.subject.id).collect()
}

use PrSortKey as K;
use SortDirection::{Asc, Desc};

#[test]
fn sort_settings_migrate_independently_from_filters_and_reject_unsupported_values() {
    assert_eq!(
        normalize_pr_list_sort(&json!(null), false),
        PrListSort::default()
    );
    assert_eq!(
        normalize_pr_list_sort(
            &json!({"key": "invalid", "direction": "desc", "starredFirst": false}),
            false
        ),
        PrListSort {
            starred_first: false,
            ..Default::default()
        }
    );
    assert_eq!(
        normalize_pr_list_sort(&json!({"key": "updated"}), false).direction,
        Desc
    );
    assert_eq!(
        normalize_pr_list_sort(&json!({"key": "unread", "direction": "desc"}), false).direction,
        Asc
    );
    assert_eq!(
        normalize_pr_list_sort(&json!({"key": "generated"}), false).key,
        K::Priority
    );
    assert_eq!(
        normalize_pr_list_sort(&json!({"key": "generated"}), true).key,
        K::Generated
    );
    let filters = normalize_queue_filters(&json!({"sort": sort(K::Title, Asc, false)}));
    assert_eq!(active_queue_filter_count(&filters), 0);
}

#[test]
fn explicit_sorts_cross_attention_groups_stars_are_optional_and_missing_values_stay_last_both_ways()
{
    let a = QueueItem {
        attention: Attention::Updated,
        ..item(
            "a",
            ReviewMember {
                title: "Zebra".into(),
                additions: Some(100),
                ..member(1)
            },
        )
    };
    let b = QueueItem {
        starred: Some(true),
        ..item(
            "b",
            ReviewMember {
                title: "Apple".into(),
                ..member(2)
            },
        )
    };
    let missing = item(
        "missing",
        ReviewMember {
            additions: None,
            ..member(3)
        },
    );
    let ab = [a.clone(), b.clone()];
    assert_eq!(
        ids(sort_queue_items(&ab, &sort(K::Title, Asc, false), &[])),
        ["b", "a"]
    );
    assert_eq!(
        ids(sort_queue_items(&ab, &sort(K::Size, Desc, true), &[])),
        ["b", "a"]
    );
    assert_eq!(
        ids(sort_queue_items(&ab, &sort(K::Size, Desc, false), &[])),
        ["a", "b"]
    );
    for direction in [Asc, Desc] {
        let sorted = sort_queue_items(
            &[missing.clone(), a.clone(), b.clone()],
            &sort(K::Size, direction, false),
            &[],
        );
        assert_eq!(sorted.last().unwrap().subject.id, "missing");
    }
    assert_eq!(
        ids(sort_queue_items(
            &[b, a],
            &sort(K::Priority, Asc, false),
            &[]
        )),
        ["a", "b"]
    );
    assert_eq!(
        ids(sort_queue_items(
            &[item("z", member(7)), item("a", member(8))],
            &sort(K::Priority, Asc, false),
            &[]
        )),
        ["z", "a"]
    );
}

#[test]
fn review_status_uses_matching_cached_revisions_and_the_earliest_member_status() {
    let rows = [
        item("unknown", member(1)),
        item("approved", member(2)),
        item("requested", member(3)),
        item(
            "draft",
            ReviewMember {
                is_draft: true,
                ..member(4)
            },
        ),
        item(
            "merged",
            ReviewMember {
                merged: true,
                ..member(5)
            },
        ),
        item(
            "closed",
            ReviewMember {
                state: PrState::Closed,
                ..member(6)
            },
        ),
    ];
    let signal = |n: u64, head: &str, decision: &str| QueueSignals {
        url: member(n).url,
        head_sha: head.into(),
        readiness: Some(Readiness {
            review_decision: Some(decision.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let signals = [
        signal(1, "old", "CHANGES_REQUESTED"),
        signal(2, "head2", "APPROVED"),
        signal(3, "head3", "REVIEW_REQUIRED"),
    ];
    assert_eq!(
        ids(sort_queue_items(
            &rows,
            &sort(K::Status, Asc, false),
            &signals
        )),
        [
            "requested",
            "approved",
            "draft",
            "merged",
            "closed",
            "unknown"
        ]
    );
}

#[test]
fn unread_sorts_first() {
    let a = item(
        "a",
        ReviewMember {
            title: "Apple".into(),
            ..member(1)
        },
    );
    let z = QueueItem {
        unread_urls: Some(vec![member(2).url]),
        ..item(
            "z",
            ReviewMember {
                title: "Zebra".into(),
                author: "bob".into(),
                ..member(2)
            },
        )
    };
    assert_eq!(
        ids(sort_queue_items(&[a, z], &sort(K::Unread, Asc, false), &[])),
        ["z", "a"]
    );
}

#[test]
fn saved_views_preserve_independent_sorting_update_reset_and_migration() {
    let with_sort = |state: &QueueViewsState, s: PrListSort| {
        let mut v = serde_json::to_value(active_view_filters(state)).unwrap();
        v["sort"] = serde_json::to_value(s).unwrap();
        edit_view_filters(state, &v)
    };
    let mut state = normalize_views(
        &json!(null),
        Some(&json!({"sort": sort(K::Size, Desc, false)})),
    );
    state = apply_view_action(
        &state,
        &QueueViewAction::Create {
            name: "Small PRs".into(),
        },
        &mut || "one".into(),
    )
    .unwrap();
    state = with_sort(&state, sort(K::Size, Asc, false));
    assert!(view_is_modified(&state.views[0], None));
    state = apply_view_action(
        &state,
        &QueueViewAction::Reset { id: "one".into() },
        &mut || "unused".into(),
    )
    .unwrap();
    assert_eq!(active_view_filters(&state).sort.direction, Desc);
    state = with_sort(&state, sort(K::Title, Asc, false));
    state = apply_view_action(
        &state,
        &QueueViewAction::Update { id: "one".into() },
        &mut || "unused".into(),
    )
    .unwrap();
    state = normalize_views(&serde_json::to_value(&state).unwrap(), None);
    assert_eq!(active_view_filters(&state).sort.key, K::Title);
    state = apply_view_action(
        &state,
        &QueueViewAction::Activate {
            id: None,
            filters: None,
        },
        &mut || "unused".into(),
    )
    .unwrap();
    assert_eq!(active_view_filters(&state).sort, sort(K::Size, Desc, false));
}
