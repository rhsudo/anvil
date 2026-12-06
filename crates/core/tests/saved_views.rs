//! Ported from the donor's `tests/saved-views.test.ts`.
//!
//! Moves to crates/server/tests/queue.rs (they need the saved-view store):
//! - "view order, active selection and drafts persist separately for each <host> account" (58): views created as
//!   `alice` survive a restart, are read back for `ALICE` (login is case-insensitive) with the same active view,
//!   modified draft and saved filters, and `bob` sees none.
//! - "target branch views persist across restart and keep independent drafts" (104): a view saved with
//!   `release/*` and a draft of `release/2.*` restores both after a restart; Reset brings back `release/*`.

use anvil_core::queue::filters::ReadStatus;
use anvil_core::queue::pr_label_filter::{LabelMatch, PrLabelFilter};
use anvil_core::queue::saved_views::*;
use serde_json::{Value, json};

fn act(
    state: &QueueViewsState,
    action: QueueViewAction,
    new_id: &mut dyn FnMut() -> String,
) -> QueueViewsState {
    apply_view_action(state, &action, new_id).unwrap()
}

fn with(state: &QueueViewsState, patch: Value) -> Value {
    let mut v = serde_json::to_value(active_view_filters(state)).unwrap();
    v.as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    v
}

fn restore(state: &QueueViewsState) -> QueueViewsState {
    normalize_views(&serde_json::to_value(state).unwrap(), None)
}

#[test]
fn saved_filters_and_per_view_drafts_are_independent_through_switching_updates_reset_and_duplication()
 {
    let mut id = 0;
    let mut new_id = || {
        id += 1;
        id.to_string()
    };
    let mut state = normalize_views(
        &json!(null),
        Some(&json!({"repo": "a/repo", "createdWithin": 30})),
    );
    state = act(
        &state,
        QueueViewAction::Create {
            name: "Recent".into(),
        },
        &mut new_id,
    );
    state = edit_view_filters(&state, &json!({"repo": "a/repo", "createdWithin": 7}));
    assert!(view_is_modified(&state.views[0], None));
    state = act(
        &state,
        QueueViewAction::Create {
            name: "This week".into(),
        },
        &mut new_id,
    );
    assert_eq!(state.views[0].filters.created_within, 30);
    assert_eq!(state.views[1].filters.created_within, 7);
    state = act(
        &state,
        QueueViewAction::Activate {
            id: Some("1".into()),
            filters: None,
        },
        &mut new_id,
    );
    assert_eq!(active_view_filters(&state).created_within, 7);
    state = act(
        &state,
        QueueViewAction::Duplicate { id: "1".into() },
        &mut new_id,
    );
    assert_eq!(
        state.views[2].filters.created_within, 30,
        "Duplicate copies the saved definition"
    );
    state = act(
        &state,
        QueueViewAction::Update { id: "1".into() },
        &mut new_id,
    );
    assert_eq!(state.views[0].filters.created_within, 7);
    state = act(
        &state,
        QueueViewAction::Activate {
            id: Some("1".into()),
            filters: None,
        },
        &mut new_id,
    );
    state = edit_view_filters(&state, &json!({"author": "alice"}));
    state = act(
        &state,
        QueueViewAction::Reset { id: "1".into() },
        &mut new_id,
    );
    assert_eq!(active_view_filters(&state).created_within, 7);
    assert!(!view_is_modified(&state.views[0], None));
    state = act(
        &state,
        QueueViewAction::Activate {
            id: None,
            filters: None,
        },
        &mut new_id,
    );
    assert_eq!(
        active_view_filters(&state).created_within,
        30,
        "Review queue keeps its own filters"
    );
}

#[test]
fn names_ordering_and_deletion_are_deterministic_and_invalid_actions_do_not_mutate_state() {
    let mut id = 0;
    let mut next_id = || {
        id += 1;
        id.to_string()
    };
    let mut state = normalize_views(&json!(null), None);
    for name in ["Mine", "Recent", "Drafts"] {
        state = act(
            &state,
            QueueViewAction::Create { name: name.into() },
            &mut next_id,
        );
    }
    let err = apply_view_action(
        &state,
        &QueueViewAction::Rename {
            id: "2".into(),
            name: " mine ".into(),
        },
        &mut next_id,
    );
    assert!(err.unwrap_err().contains("already"));
    let err = apply_view_action(
        &state,
        &QueueViewAction::Create { name: " ".into() },
        &mut next_id,
    );
    assert!(err.unwrap_err().contains("Enter"));
    state = act(
        &state,
        QueueViewAction::Move {
            id: "3".into(),
            before_id: Some("1".into()),
        },
        &mut next_id,
    );
    assert_eq!(
        state
            .views
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["Drafts", "Mine", "Recent"]
    );
    state = act(
        &state,
        QueueViewAction::Move {
            id: "3".into(),
            before_id: None,
        },
        &mut next_id,
    );
    assert_eq!(
        state
            .views
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["Mine", "Recent", "Drafts"]
    );
    state = act(
        &state,
        QueueViewAction::Delete { id: "3".into() },
        &mut next_id,
    );
    assert_eq!(state.active_id, None);
    assert_eq!(state.views.len(), 2);
}

#[test]
fn saved_views_retain_read_status_and_labels_and_migrate_the_old_unread_toggle() {
    let mut state = normalize_views(
        &json!(null),
        Some(&json!({"unreadOnly": true, "label": "bug"})),
    );
    assert_eq!(active_view_filters(&state).read_status, ReadStatus::Unread);
    state = act(
        &state,
        QueueViewAction::Create {
            name: "Unread bugs".into(),
        },
        &mut || "bugs".into(),
    );
    state = edit_view_filters(&state, &with(&state, json!({"readStatus": "read"})));
    let restored = restore(&state);
    assert_eq!(active_view_filters(&restored).read_status, ReadStatus::Read);
    assert_eq!(active_view_filters(&restored).labels.names, ["bug"]);
    assert_eq!(restored.views[0].filters.read_status, ReadStatus::Unread);
    assert!(view_is_modified(&restored.views[0], None));
    state = act(
        &restored,
        QueueViewAction::Reset { id: "bugs".into() },
        &mut || "unused".into(),
    );
    assert_eq!(active_view_filters(&state).read_status, ReadStatus::Unread);
    assert_eq!(active_view_filters(&state).labels.names, ["bug"]);
}

#[test]
fn multiple_label_names_and_matching_mode_survive_saved_views_and_clearing() {
    let mut state = normalize_views(
        &json!(null),
        Some(&json!({"labels": {"names": ["urgent", "bug"], "match": "all"}})),
    );
    state = act(
        &state,
        QueueViewAction::Create {
            name: "Urgent bugs".into(),
        },
        &mut || "labels".into(),
    );
    let restored = restore(&state);
    assert_eq!(
        active_view_filters(&restored).labels,
        PrLabelFilter {
            names: vec!["bug".into(), "urgent".into()],
            match_: LabelMatch::All,
            unlabelled: false
        }
    );
    state = edit_view_filters(
        &restored,
        &with(&restored, json!({"labels": {"unlabelled": true}})),
    );
    assert_eq!(
        active_view_filters(&state).labels,
        PrLabelFilter {
            names: vec![],
            match_: LabelMatch::Any,
            unlabelled: true
        }
    );
    assert!(view_is_modified(&state.views[0], None));
    state = act(
        &state,
        QueueViewAction::Reset {
            id: "labels".into(),
        },
        &mut || "unused".into(),
    );
    assert_eq!(active_view_filters(&state).labels.names, ["bug", "urgent"]);
}
