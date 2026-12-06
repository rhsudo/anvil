//! The files a Changes tree row's Viewed action covers. Ported from the donor's `lib/tree-viewed-files.ts`. Entries
//! are anything with a key (`key` reads it).

use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeItemKind {
    File,
    Directory,
}

/// A tree row: a file, or a directory (its path with or without a trailing slash).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeItem {
    pub kind: TreeItemKind,
    pub path: String,
}

/// Input already obeys file-type and Viewed filters; search comes from the tree's matcher (`matching_paths`).
pub fn tree_viewed_files<'a, T>(
    entries: &'a [T],
    key: impl Fn(&T) -> &str,
    item: &TreeItem,
    matching_paths: Option<&HashSet<String>>,
) -> Vec<&'a T> {
    let prefix = if item.path.ends_with('/') {
        item.path.clone()
    } else {
        format!("{}/", item.path)
    };
    entries
        .iter()
        .filter(|entry| {
            let k = key(entry);
            (match item.kind {
                TreeItemKind::Directory => k.starts_with(&prefix),
                TreeItemKind::File => k == item.path,
            }) && matching_paths.is_none_or(|m| m.contains(k))
        })
        .collect()
}

/// A folder and its selected descendants contribute each matching file only once.
pub fn selected_tree_files<'a, T>(
    entries: &'a [T],
    key: impl Fn(&T) -> &str,
    selected_paths: &[String],
    matching_paths: Option<&HashSet<String>>,
) -> Vec<&'a T> {
    let selected: HashSet<&str> = selected_paths.iter().map(String::as_str).collect();
    let directories: Vec<&str> = selected_paths
        .iter()
        .filter(|p| p.ends_with('/'))
        .map(String::as_str)
        .collect();
    entries
        .iter()
        .filter(|entry| {
            let k = key(entry);
            matching_paths.is_none_or(|m| m.contains(k))
                && (selected.contains(k) || directories.iter().any(|d| k.starts_with(d)))
        })
        .collect()
}
