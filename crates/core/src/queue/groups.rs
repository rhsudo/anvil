//! Ported from the donor's `lib/queue-groups.ts`: "Group by" for the queue and saved views. Grouping by action uses
//! the Overview's lanes (`overview::overview_action_groups`). Collapsing a group is view state in the UI, so the
//! donor's collapsed-group storage is not ported.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::ai::overview::{
    ActionGroups, OVERVIEW_ACTION_GROUPS, OverviewActionGroup, action_group_of,
};
use crate::pr::lifecycle::is_open_pr;
use crate::workbench::QueueItem;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    #[default]
    None,
    Action,
    Repository,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueGroup {
    /// `repository:klang/engine`. Stable, so the UI can remember a collapsed group.
    pub key: String,
    pub label: String,
    pub count: usize,
}

#[derive(Clone, Debug)]
pub struct QueueGrouping {
    pub groups: Vec<QueueGroup>,
    /// The entries group by group, in the queue's order within each.
    pub items: Vec<QueueItem>,
    /// Each entry's group key, by subject id.
    pub group_of: HashMap<String, String>,
}

pub fn repository_group_key(repo: &str) -> String {
    format!("repository:{}", repo.to_lowercase())
}

/// The repository an entry is listed under: its first open PR's, else its first PR's.
pub fn repository_of(item: &QueueItem) -> String {
    let members = &item.subject.members;
    members
        .iter()
        .find(|m| is_open_pr(m))
        .or(members.first())
        .map(|m| m.repo.clone())
        .unwrap_or_default()
}

pub fn action_group_key(group: OverviewActionGroup) -> String {
    format!("action:{}", group.id())
}

/// `group_queue_items_with` before the Overview lanes are known: Action puts every entry in Other.
pub fn group_queue_items(items: &[QueueItem], group_by: GroupBy) -> Option<QueueGrouping> {
    group_queue_items_with(items, group_by, None)
}

/// Splits sorted entries into groups, keeping the order inside each. `None` when the list is not grouped. Action
/// groups follow the Overview's order and hide when empty; repositories go alphabetically.
pub fn group_queue_items_with(
    items: &[QueueItem],
    group_by: GroupBy,
    action_groups: Option<&ActionGroups>,
) -> Option<QueueGrouping> {
    if group_by == GroupBy::None {
        return None;
    }
    let empty = ActionGroups::new();
    let mut buckets: Vec<(String, String, Vec<QueueItem>)> = vec![];
    for item in items {
        let (key, label) = if group_by == GroupBy::Action {
            let group = action_group_of(item, action_groups.unwrap_or(&empty));
            (action_group_key(group), group.label().to_string())
        } else {
            let label = repository_of(item);
            (repository_group_key(&label), label)
        };
        match buckets.iter_mut().find(|(k, _, _)| *k == key) {
            Some((_, _, list)) => list.push(item.clone()),
            None => buckets.push((key, label, vec![item.clone()])),
        }
    }
    if group_by == GroupBy::Action {
        let order: Vec<String> = OVERVIEW_ACTION_GROUPS
            .iter()
            .map(|g| action_group_key(*g))
            .collect();
        buckets.sort_by_key(|b| order.iter().position(|k| *k == b.0));
    } else {
        // shortcut: byte order of lowercased keys, not ICU `localeCompare`; punctuation may order differently.
        buckets.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let mut grouping = QueueGrouping {
        groups: vec![],
        items: vec![],
        group_of: HashMap::new(),
    };
    for (key, label, list) in buckets {
        grouping.groups.push(QueueGroup {
            key: key.clone(),
            label,
            count: list.len(),
        });
        for item in list {
            grouping
                .group_of
                .insert(item.subject.id.clone(), key.clone());
            grouping.items.push(item);
        }
    }
    Some(grouping)
}
