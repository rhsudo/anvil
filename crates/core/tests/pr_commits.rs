//! Ported from the donor's `tests/pr-commits.test.ts`, the single-commit parts. Anvil shows one commit at a time
//! against its first parent (ranges and the merge-parent picker are not ported, by the user's choice, 2026-12-02).
//!
//! Ported:
//! - "invalid membership, parents, reverse ranges, wrong baseline, and file injection are rejected" (193): a sha that
//!   is not 40 hex or not in the PR is refused; the range, reverse-range and parent cases have no single-commit
//!   counterpart; the wrong-baseline and file-injection cases live in the server (`tests/commits.rs`).
//! - "initial commit has no before side…" (266): an initial commit's parent is empty; the range half is dropped.
//! - "commit content cache cannot alias full-PR content…" (360): a commit's Viewed mark never equals the PR's mark
//!   for the same file change (the server keeps commit diffs apart from the PR's, `tests/commits.rs`).
//! - "a newly discovered revision bypasses the previous saved commit catalog" (392): the list's cache key moves with
//!   the head.
//!
//! Dropped:
//! - "lists coalesce, paginate…, compare beyond the 250 cap" (140): the dropped host's paging and caps.
//! - "single-commit pagination, range endpoints, merge parents, file sides" (158): the dropped host's files[] and ranges.
//! - "incomplete lists, racing pushes, file caps…" (213): the dropped host's caps and its confirm flow.
//! - "capped ranges load every file from the whole diff" (237): ranges.
//! - "lists, comparisons and files survive restart…" (288): the donor's persistent cache; Anvil re-reads on start.
//! - "stack dedupe follows ancestors…" (322): stacks.
//! - "speculative reads respect the background budget" (373): the donor's scheduler.
//! - "lists commits first, then confirms once" (401) and "restarts from fresh metadata when the head moved" (415):
//!   the dropped host's metadata reads; Anvil reads the PR then its commits.

use anvil_core::diff::viewed::file_mark;
use anvil_core::pr::commits::{
    commit_mark, commit_viewed_mark, commits_cache_key, commits_from_forgejo, selected_commit,
};
use serde_json::json;

fn sha(n: u32) -> String {
    format!("{n:040x}")
}

fn forgejo(n: u32, parents: &[u32], message: &str) -> serde_json::Value {
    json!({
        "sha": sha(n),
        "html_url": format!("https://forge/o/r/commit/{}", sha(n)),
        "author": {"login": "ana"},
        "committer": null,
        "created": "2026-11-01T10:00:00Z",
        "parents": parents.iter().map(|p| json!({"sha": sha(*p)})).collect::<Vec<_>>(),
        "commit": {
            "message": message,
            "author": {"name": "Ana Git", "date": format!("2026-11-01T1{n}:00:00Z")},
            "committer": {"name": "Bo Git", "date": format!("2026-11-01T1{n}:30:00Z")},
        },
    })
}

#[test]
fn forgejo_commits_keep_forgejos_newest_first_order_with_subject_and_body() {
    // Forgejo lists a PR's commits newest first (the capture in `crates/server/tests/data/forgejo-pr-commits.json`).
    let list = commits_from_forgejo(&[
        forgejo(2, &[1], "Add the store\n\nIt keeps\nthe rows.\n"),
        forgejo(1, &[], "Start\n"),
    ]);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].sha, sha(2), "newest first");
    assert_eq!(list[0].subject, "Add the store");
    assert_eq!(list[0].body, "It keeps\nthe rows.");
    assert_eq!(list[0].author, "ana", "the Forgejo login");
    assert_eq!(
        list[0].committer, "Bo Git",
        "no committer account: the git name"
    );
    assert_eq!(list[0].authored_at, "2026-11-01T12:00:00Z");
    assert_eq!(list[0].parents, [sha(1)]);
    assert_eq!(list[1].body, "");
}

#[test]
fn only_a_full_sha_of_the_prs_commits_is_chosen() {
    let list = commits_from_forgejo(&[forgejo(1, &[], "a"), forgejo(0xab, &[1], "b")]);
    assert_eq!(selected_commit(&list, &sha(0xab)).unwrap().subject, "b");
    assert!(selected_commit(&list, &sha(500)).is_err(), "not in the PR");
    assert!(selected_commit(&list, "abc").is_err(), "not a full sha");
    assert!(
        selected_commit(&list, &sha(0xab).to_uppercase()).is_err(),
        "not lowercase hex"
    );
}

#[test]
fn an_initial_commit_has_no_parent() {
    let list = commits_from_forgejo(&[forgejo(1, &[], "a")]);
    assert!(list[0].parents.is_empty());
}

#[test]
fn commit_marks_never_alias_the_prs_marks() {
    let key = "same-change";
    assert_ne!(commit_mark(&sha(1), key), file_mark(key));
    assert_ne!(commit_mark(&sha(1), key), commit_mark(&sha(2), key));
    assert_ne!(commit_viewed_mark(&sha(1)), commit_mark(&sha(1), key));
}

#[test]
fn a_new_head_reads_the_list_again() {
    assert_ne!(
        commits_cache_key("u", &sha(1)),
        commits_cache_key("u", &sha(999))
    );
}
