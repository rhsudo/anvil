//! Chase's chunker tests (crates/chase-index/src/chunker.rs at 8074ebd), and the query, rescan and snippet rules.

use anvil_core::code::index::{chunk_text, fts_query, reconcile_targets, snippet};
use std::path::{Path, PathBuf};

fn numbered(n: usize) -> String {
    (1..=n)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn empty_content_produces_no_chunks() {
    assert!(chunk_text("").is_empty());
}

#[test]
fn short_file_is_single_chunk() {
    let chunks = chunk_text(&numbered(10));
    assert_eq!(chunks.len(), 1);
    assert_eq!((chunks[0].start_line, chunks[0].end_line), (1, 10));
}

#[test]
fn overlap_produces_multiple_windows() {
    let chunks = chunk_text(&numbered(100));
    assert_eq!(chunks.len(), 2);
    assert_eq!((chunks[0].start_line, chunks[0].end_line), (1, 80));
    assert_eq!((chunks[1].start_line, chunks[1].end_line), (61, 100));
    assert!(chunks[1].text.starts_with("line 61\n"));
}

#[test]
fn query_terms_are_quoted_so_operators_are_searched_for() {
    assert_eq!(fts_query("  foo   OR bar* "), r#""foo" "OR" "bar*""#);
    assert_eq!(fts_query(r#"say "hi""#), r#""say" """hi""""#);
    assert_eq!(fts_query("   "), "");
}

#[test]
fn changed_paths_collapse_and_an_ignore_file_rescans_everything() {
    let root = Path::new("/r");
    let p = |s: &str| PathBuf::from(s);
    assert_eq!(
        reconcile_targets(
            root,
            [
                p("/r/src/a.rs"),
                p("/r/src"),
                p("/r/.git/index"),
                p("/elsewhere/x"),
                p("/r/b.rs")
            ]
        ),
        vec![p("/r/b.rs"), p("/r/src")]
    );
    assert_eq!(
        reconcile_targets(root, [p("/r/a.rs"), p("/r/sub/.gitignore")]),
        vec![p("/r")]
    );
    assert_eq!(
        reconcile_targets(root, (0..300).map(|n| p(&format!("/r/{n}")))),
        vec![p("/r")]
    );
}

#[test]
fn snippet_is_the_first_line_with_a_term() {
    let text = "fn a() {}\n    let Needle = 1;  \nneedle again";
    assert_eq!(snippet(text, 61, "needle"), (62, "let Needle = 1;".into()));
    assert_eq!(snippet(text, 1, "absent"), (1, "fn a() {}".into()));
    assert_eq!(snippet(&"x".repeat(500), 1, "x").1.len(), 200);
}
