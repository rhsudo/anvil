//! Ported from the donor's `lib/saved-views.ts`. The onboarding `setup` action is not ported.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::queue::filters::{QueueFilters, normalize_queue_filters};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQueueView {
    pub id: String,
    pub name: String,
    /// The saved definition.
    pub filters: QueueFilters,
    /// What the view shows now; differs from `filters` until Update or Reset.
    pub draft: QueueFilters,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueViewsState {
    pub views: Vec<SavedQueueView>,
    pub active_id: Option<String>,
    /// The filters of the plain queue, when no view is active.
    pub queue_draft: QueueFilters,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum QueueViewAction {
    Create {
        name: String,
    },
    /// `id: None` returns to the plain queue; `filters` (a partial `QueueFilters`) then edits its draft.
    Activate {
        id: Option<String>,
        #[serde(default)]
        filters: Option<Value>,
    },
    Update {
        id: String,
    },
    Reset {
        id: String,
    },
    Delete {
        id: String,
    },
    Duplicate {
        id: String,
    },
    Rename {
        id: String,
        name: String,
    },
    Move {
        id: String,
        before_id: Option<String>,
    },
}

const MAX_VIEWS: usize = 100;
const MAX_NAME: usize = 60;

pub fn normalize_views(value: &Value, fallback: Option<&Value>) -> QueueViewsState {
    let mut ids = vec![];
    let mut names = vec![];
    let mut views = vec![];
    for view in value
        .get("views")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let (Some(id), Some(name)) = (
            view.get("id").and_then(Value::as_str),
            view.get("name").and_then(Value::as_str),
        ) else {
            continue;
        };
        let name: String = name.trim().chars().take(MAX_NAME).collect();
        let lower = name.to_lowercase();
        if name.is_empty() || ids.contains(&id) || names.contains(&lower) {
            continue;
        }
        ids.push(id);
        names.push(lower);
        let filters = view.get("filters").unwrap_or(&Value::Null);
        views.push(SavedQueueView {
            id: id.to_string(),
            name,
            filters: normalize_queue_filters(filters),
            draft: normalize_queue_filters(view.get("draft").unwrap_or(filters)),
        });
    }
    views.truncate(MAX_VIEWS);
    let active_id = value
        .get("activeId")
        .and_then(Value::as_str)
        .filter(|a| views.iter().any(|v| v.id == *a))
        .map(String::from);
    let queue_draft = value.get("queueDraft").or(fallback).unwrap_or(&Value::Null);
    QueueViewsState {
        views,
        active_id,
        queue_draft: normalize_queue_filters(queue_draft),
    }
}

pub fn active_view_filters(state: &QueueViewsState) -> &QueueFilters {
    state
        .views
        .iter()
        .find(|v| Some(&v.id) == state.active_id.as_ref())
        .map_or(&state.queue_draft, |v| &v.draft)
}

fn normalized(f: &QueueFilters) -> QueueFilters {
    normalize_queue_filters(&serde_json::to_value(f).unwrap_or_default())
}

/// The view's draft (or `draft`) differs from its saved definition.
pub fn view_is_modified(view: &SavedQueueView, draft: Option<&QueueFilters>) -> bool {
    normalized(&view.filters) != normalized(draft.unwrap_or(&view.draft))
}

/// The active view's draft, or the plain queue's filters, replaced by `filters`.
pub fn edit_view_filters(state: &QueueViewsState, filters: &Value) -> QueueViewsState {
    let mut next = state.clone();
    let normalized = normalize_queue_filters(filters);
    match next
        .views
        .iter_mut()
        .find(|v| Some(&v.id) == state.active_id.as_ref())
    {
        Some(view) => view.draft = normalized,
        None => next.queue_draft = normalized,
    }
    next
}

/// Pure local transitions. On error the state is unchanged and the message is shown to the user.
pub fn apply_view_action(
    state: &QueueViewsState,
    action: &QueueViewAction,
    new_id: &mut dyn FnMut() -> String,
) -> Result<QueueViewsState, String> {
    let mut next = state.clone();
    let find = |next: &QueueViewsState, id: &str| {
        next.views
            .iter()
            .position(|v| v.id == id)
            .ok_or_else(|| "This saved view no longer exists.".to_string())
    };
    let name = |next: &QueueViewsState, value: &str, id: Option<&str>| {
        let value = value.trim();
        if value.is_empty() {
            return Err("Enter a name for this view.".to_string());
        }
        if value.chars().count() > MAX_NAME {
            return Err("Use a name with 60 characters or fewer.".into());
        }
        let lower = value.to_lowercase();
        if next
            .views
            .iter()
            .any(|v| Some(v.id.as_str()) != id && v.name.to_lowercase() == lower)
        {
            return Err("A view already has that name. Choose another name.".into());
        }
        Ok(value.to_string())
    };
    let mut create = |next: &mut QueueViewsState, label: &str, filters: QueueFilters| {
        if next.views.len() >= MAX_VIEWS {
            return Err(
                "You can save up to 100 views. Delete a view before adding another.".to_string(),
            );
        }
        let view = SavedQueueView {
            id: new_id(),
            name: name(next, label, None)?,
            filters: filters.clone(),
            draft: filters,
        };
        next.active_id = Some(view.id.clone());
        next.views.push(view);
        Ok(())
    };
    match action {
        QueueViewAction::Create { name } => {
            let filters = active_view_filters(&next).clone();
            create(&mut next, name, filters)?;
        }
        QueueViewAction::Activate { id, filters } => {
            if let Some(id) = id {
                find(&next, id)?;
            }
            next.active_id = id.clone();
            if let (None, Some(patch)) = (id, filters) {
                let mut merged = serde_json::to_value(&next.queue_draft).unwrap_or_default();
                if let (Some(base), Some(patch)) = (merged.as_object_mut(), patch.as_object()) {
                    base.extend(patch.clone());
                }
                next.queue_draft = normalize_queue_filters(&merged);
            }
        }
        QueueViewAction::Update { id } => {
            let i = find(&next, id)?;
            next.views[i].filters = next.views[i].draft.clone();
        }
        QueueViewAction::Reset { id } => {
            let i = find(&next, id)?;
            next.views[i].draft = next.views[i].filters.clone();
        }
        QueueViewAction::Rename { id, name: label } => {
            let i = find(&next, id)?;
            next.views[i].name = name(&next, label, Some(id))?;
        }
        QueueViewAction::Delete { id } => {
            find(&next, id)?;
            next.views.retain(|v| v.id != *id);
            if next.active_id.as_ref() == Some(id) {
                next.active_id = None;
            }
        }
        QueueViewAction::Duplicate { id } => {
            let view = next.views[find(&next, id)?].clone();
            let base: String = view.name.chars().take(48).collect();
            let mut label = format!("{base} copy");
            let mut suffix = 2;
            while next
                .views
                .iter()
                .any(|v| v.name.to_lowercase() == label.to_lowercase())
            {
                label = format!("{base} copy {suffix}");
                suffix += 1;
            }
            create(&mut next, &label, view.filters)?;
        }
        QueueViewAction::Move { id, before_id } => {
            let i = find(&next, id)?;
            if before_id.as_ref() == Some(id) {
                return Ok(next);
            }
            if let Some(before) = before_id {
                find(&next, before)?;
            }
            let view = next.views.remove(i);
            let index = match before_id {
                None => next.views.len(),
                Some(before) => find(&next, before)?,
            };
            next.views.insert(index, view);
        }
    }
    Ok(next)
}
