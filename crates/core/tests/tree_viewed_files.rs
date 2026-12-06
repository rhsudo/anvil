//! Ported from the donor's `tests/tree-viewed-files.test.ts`: all 3 cases.

use std::collections::HashSet;

use anvil_core::diff::tree_viewed_files::*;

struct Entry {
    key: String,
}
fn entries() -> Vec<Entry> {
    [
        "01 · repo #1/src/a.ts",
        "01 · repo #1/src/nested/b.ts",
        "01 · repo #1/src-other/c.ts",
        "02 · repo #2/src/a.ts",
    ]
    .into_iter()
    .map(|key| Entry { key: key.into() })
    .collect()
}
fn keys(list: Vec<&Entry>) -> Vec<&str> {
    list.into_iter().map(|e| e.key.as_str()).collect()
}
fn dir(path: &str) -> TreeItem {
    TreeItem {
        kind: TreeItemKind::Directory,
        path: path.into(),
    }
}
fn key(e: &Entry) -> &str {
    &e.key
}

#[test]
fn a_folder_includes_descendants_but_not_adjacent_prefixes_or_other_prs() {
    let all = entries();
    let first_two = vec![all[0].key.as_str(), all[1].key.as_str()];
    assert_eq!(
        keys(tree_viewed_files(
            &all,
            key,
            &dir("01 · repo #1/src/"),
            None
        )),
        first_two
    );
    assert_eq!(
        keys(tree_viewed_files(&all, key, &dir("01 · repo #1/src"), None)),
        first_two
    );
}

#[test]
fn search_narrows_the_already_filtered_inventory_without_expanding_collapsed_folders() {
    let all = entries();
    let only = HashSet::from([all[1].key.clone()]);
    assert_eq!(
        keys(tree_viewed_files(
            &all,
            key,
            &dir("01 · repo #1/src/"),
            Some(&only)
        )),
        vec![all[1].key.as_str()]
    );
    assert!(
        tree_viewed_files(&all, key, &dir("01 · repo #1/src/"), Some(&HashSet::new())).is_empty()
    );
    assert_eq!(
        keys(tree_viewed_files(
            &all[1..],
            key,
            &dir("01 · repo #1/src/"),
            None
        )),
        vec![all[1].key.as_str()]
    );
}

#[test]
fn file_actions_affect_exactly_one_file() {
    let all = entries();
    let item = TreeItem {
        kind: TreeItemKind::File,
        path: all[0].key.clone(),
    };
    assert_eq!(
        keys(tree_viewed_files(&all, key, &item, None)),
        vec![all[0].key.as_str()]
    );
}
