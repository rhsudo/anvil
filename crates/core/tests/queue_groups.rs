//! Ported from the donor's `tests/overview-frontpage.test.ts`, the grouping cases that do not need the Overview.
//!
//! Ported: "groupBy is normalized, defaults to none, and is not a filter" (150); "saved views and the saved queue keep
//! their grouping" (162, saved-view half; the saved queue is not ported); "Repository groups go alphabetically…"
//! (242, without collapsing: collapse is UI view state, and without the merged-stack-base assertion: stacks).
//! 191 "Action groups follow the Overview lanes…" is in tests/overview.rs, beside the lanes it needs. Dropped: 178 deep
//! links (G15), 233 "a stack goes to the first group…" (stacks), 260 collapsed-group storage (UI state).

use anvil_core::queue::filters::{
    QueueFilters, active_queue_filter_count, describe_queue_filters, normalize_queue_filters,
};
use anvil_core::queue::groups::*;
use anvil_core::queue::saved_views::*;
use anvil_core::workbench::*;
use serde_json::json;

fn item(n: u64, repo: &str) -> QueueItem {
    let m = ReviewMember {
        number: n,
        repo: repo.into(),
        url: format!("https://forgejo.example/{repo}/pulls/{n}"),
        ..Default::default()
    };
    QueueItem {
        subject: ReviewSubject::single(m),
        ..Default::default()
    }
}

#[test]
fn group_by_is_normalized_defaults_to_none_and_is_not_a_filter() {
    assert_eq!(QueueFilters::default().group_by, GroupBy::None);
    assert_eq!(
        normalize_queue_filters(&json!({})).group_by,
        GroupBy::None,
        "filters saved before grouping are unchanged"
    );
    assert_eq!(
        normalize_queue_filters(&json!({"groupBy": "action"})).group_by,
        GroupBy::Action
    );
    assert_eq!(
        normalize_queue_filters(&json!({"groupBy": "repository"})).group_by,
        GroupBy::Repository
    );
    assert_eq!(
        normalize_queue_filters(&json!({"groupBy": "author"})).group_by,
        GroupBy::None
    );
    assert_eq!(
        normalize_queue_filters(&json!({"groupBy": 3})).group_by,
        GroupBy::None
    );
    let grouped = normalize_queue_filters(&json!({"groupBy": "action"}));
    assert_eq!(
        active_queue_filter_count(&grouped),
        0,
        "grouping, like sort, is not counted as a filter"
    );
    assert!(describe_queue_filters(&grouped).is_empty());
}

#[test]
fn saved_views_keep_their_grouping() {
    let mut state = normalize_views(
        &json!({"views": [{"id": "a", "name": "Mine", "filters": {"groupBy": "repository"}}, {"id": "b", "name": "Old", "filters": {"involvement": "mine"}}], "activeId": "a"}),
        None,
    );
    assert_eq!(state.views[0].filters.group_by, GroupBy::Repository);
    assert_eq!(
        state.views[1].filters.group_by,
        GroupBy::None,
        "a view saved before grouping is unchanged"
    );
    assert!(!view_is_modified(&state.views[1], None));
    // Changing the grouping is an edit to the view, saved with Update like a sort.
    state.views[1].draft.group_by = GroupBy::Action;
    assert!(view_is_modified(&state.views[1], None));
    state = apply_view_action(
        &state,
        &QueueViewAction::Update { id: "b".into() },
        &mut || "x".into(),
    )
    .unwrap();
    let restored = normalize_views(&serde_json::to_value(&state).unwrap(), None);
    assert_eq!(restored.views[1].filters.group_by, GroupBy::Action);
}

#[test]
fn repository_groups_go_alphabetically_ignoring_case() {
    let entries = [
        item(1, "klang/engine"),
        item(2, "Acme/web"),
        item(3, "klang/cli"),
        item(4, "klang/engine"),
    ];
    let grouping = group_queue_items(&entries, GroupBy::Repository).unwrap();
    assert_eq!(
        grouping
            .groups
            .iter()
            .map(|g| (g.label.as_str(), g.count))
            .collect::<Vec<_>>(),
        [("Acme/web", 1), ("klang/cli", 1), ("klang/engine", 2)]
    );
    assert_eq!(grouping.groups[0].key, "repository:acme/web");
    assert_eq!(
        grouping
            .items
            .iter()
            .map(|i| i.subject.members[0].number)
            .collect::<Vec<_>>(),
        [2, 3, 1, 4]
    );
    assert_eq!(
        grouping.group_of[&entries[0].subject.id],
        "repository:klang/engine"
    );
    assert!(
        group_queue_items(&entries, GroupBy::None).is_none(),
        "None leaves the list as it was"
    );
    let before_lanes = group_queue_items(&entries, GroupBy::Action).unwrap();
    assert_eq!(
        before_lanes
            .groups
            .iter()
            .map(|g| g.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Other"],
        "before the lanes are known, everything is Other"
    );
}
