//! Ported from the donor's `tests/diff-files.test.ts`.
//!
//! Dropped: "a PR whose file list is capped falls back to the whole diff" (141) — it drives the donor's old host client
//! through a mocked request pool. Anvil always reads the whole diff (Forgejo's files list has no patches), which
//! `crates/server/tests/pr.rs` covers.
//! Added: `binary` is set for git's `Binary files … differ` line (the donor's file list got it from the host).
//!
//! Also ported here: `tests/moved-files.test.ts` ("pure moves require matching contents, including images and LFS
//! objects"), as `is_unchanged_move`. The donor compared the two fetched sides (text, image data URL, LFS pointer);
//! Anvil reads git's `similarity index 100%` from the diff instead, which holds for every kind of file, so the case's
//! content comparisons become similarity values: equal contents are 100%, changed ones less.

use anvil_core::diff::files::{ChangedFile, FileStatus, files_of_unified_diff, is_unchanged_move};

// `git diff` output from a real repository (git 2.x, default core.quotePath). Covers CRLF content, octal-escaped
// non-ASCII paths, a quoted path with an escaped quote, paths with spaces (git ends their ---/+++ lines with a tab),
// an empty new file, a deletion, a binary change, a mode-only change, a rename with and without edits, and a file
// with no newline at its end.
const DIFF: &str = concat!(
    "diff --git a/crlf.txt b/crlf.txt\n",
    "index c30dea8..57213eb 100644\n",
    "--- a/crlf.txt\n",
    "+++ b/crlf.txt\n",
    "@@ -1,2 +1,2 @@\n",
    " a\r\n",
    "-b\r\n",
    "+B\r\n",
    "diff --git \"a/docs/caf\\303\\251.md\" \"b/docs/caf\\303\\251.md\"\n",
    "index 572eb43..bf7243d 100644\n",
    "--- \"a/docs/caf\\303\\251.md\"\n",
    "+++ \"b/docs/caf\\303\\251.md\"\n",
    "@@ -1 +1 @@\n",
    "-café\n",
    "+café au lait\n",
    "diff --git \"a/docs/na\\303\\257ve \\\"quote\\\".md\" \"b/docs/na\\303\\257ve \\\"quote\\\".md\"\n",
    "new file mode 100644\n",
    "index 0000000..3e75765\n",
    "--- /dev/null\n",
    "+++ \"b/docs/na\\303\\257ve \\\"quote\\\".md\"\t\n",
    "@@ -0,0 +1 @@\n",
    "+new\n",
    "diff --git a/docs/with space.md b/docs/with space.md\n",
    "index 587be6b..975fbec 100644\n",
    "--- a/docs/with space.md\t\n",
    "+++ b/docs/with space.md\t\n",
    "@@ -1 +1 @@\n",
    "-x\n",
    "+y\n",
    "diff --git a/empty.txt b/empty.txt\n",
    "new file mode 100644\n",
    "index 0000000..e69de29\n",
    "diff --git a/gone.txt b/gone.txt\n",
    "deleted file mode 100644\n",
    "index 286c5f5..0000000\n",
    "--- a/gone.txt\n",
    "+++ /dev/null\n",
    "@@ -1 +0,0 @@\n",
    "-gone\n",
    "diff --git a/logo.png b/logo.png\n",
    "index d0463d4..c3d368a 100644\n",
    "Binary files a/logo.png and b/logo.png differ\n",
    "diff --git a/run.sh b/run.sh\n",
    "old mode 100644\n",
    "new mode 100755\n",
    "diff --git a/src/moved.ts \"b/src/d\\303\\251plac\\303\\251.ts\"\n",
    "similarity index 83%\n",
    "rename from src/moved.ts\n",
    "rename to \"src/d\\303\\251plac\\303\\251.ts\"\n",
    "index 0970e47..a514be7 100644\n",
    "--- a/src/moved.ts\n",
    "+++ \"b/src/d\\303\\251plac\\303\\251.ts\"\n",
    "@@ -3,4 +3,4 @@ l2\n",
    " l3\n",
    " l4\n",
    " l5\n",
    "-l6\n",
    "+L6\n",
    "diff --git a/src/main.ts b/src/main.ts\n",
    "index 4cb29ea..f04eb26 100644\n",
    "--- a/src/main.ts\n",
    "+++ b/src/main.ts\n",
    "@@ -1,3 +1,3 @@\n",
    " one\n",
    "-two\n",
    "+2\n",
    " three\n",
    "diff --git a/src/old-name.ts b/src/new-name.ts\n",
    "similarity index 100%\n",
    "rename from src/old-name.ts\n",
    "rename to src/new-name.ts\n",
    "diff --git a/tail.txt b/tail.txt\n",
    "index 20cbb4d..db1dabe 100644\n",
    "--- a/tail.txt\n",
    "+++ b/tail.txt\n",
    "@@ -1 +1 @@\n",
    "-no newline\n",
    "\\ No newline at end of file\n",
    "+no newline, changed\n",
    "\\ No newline at end of file\n",
);

fn find<'a>(files: &'a [ChangedFile], name: &str) -> &'a ChangedFile {
    files.iter().find(|f| f.filename == name).unwrap()
}

#[test]
fn a_whole_diff_splits_into_files_with_paths_statuses_counts_patches_and_abbreviated_blob_shas() {
    use FileStatus::*;
    let files = files_of_unified_diff(DIFF);
    let got: Vec<_> = files
        .iter()
        .map(|f| {
            (
                f.filename.as_str(),
                f.status,
                f.previous_filename.as_deref(),
                f.additions,
                f.deletions,
                f.patch.is_some(),
                f.sha.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("crlf.txt", Modified, None, 1, 1, true, Some("57213eb")),
            ("docs/café.md", Modified, None, 1, 1, true, Some("bf7243d")),
            (
                "docs/naïve \"quote\".md",
                Added,
                None,
                1,
                0,
                true,
                Some("3e75765")
            ),
            (
                "docs/with space.md",
                Modified,
                None,
                1,
                1,
                true,
                Some("975fbec")
            ),
            ("empty.txt", Added, None, 0, 0, false, Some("e69de29")),
            ("gone.txt", Deleted, None, 0, 1, true, None),
            ("logo.png", Modified, None, 0, 0, false, Some("c3d368a")),
            ("run.sh", Modified, None, 0, 0, false, None),
            (
                "src/déplacé.ts",
                Renamed,
                Some("src/moved.ts"),
                1,
                1,
                true,
                Some("a514be7")
            ),
            ("src/main.ts", Modified, None, 1, 1, true, Some("f04eb26")),
            (
                "src/new-name.ts",
                Renamed,
                Some("src/old-name.ts"),
                0,
                0,
                false,
                None
            ),
            ("tail.txt", Modified, None, 1, 1, true, Some("db1dabe")),
        ]
    );
    assert!(find(&files, "logo.png").binary);
    assert!(!find(&files, "src/main.ts").binary);
}

#[test]
fn patches_start_at_the_first_hunk_keep_crs_and_no_newline_markers_and_match_the_files_api() {
    let files = files_of_unified_diff(DIFF);
    let patch = |name| find(&files, name).patch.clone().unwrap();
    assert_eq!(
        patch("src/main.ts"),
        "@@ -1,3 +1,3 @@\n one\n-two\n+2\n three"
    );
    assert_eq!(patch("crlf.txt"), "@@ -1,2 +1,2 @@\n a\r\n-b\r\n+B\r");
    assert_eq!(
        patch("tail.txt"),
        "@@ -1 +1 @@\n-no newline\n\\ No newline at end of file\n+no newline, changed\n\\ No newline at end of file"
    );
    assert_eq!(
        patch("src/déplacé.ts"),
        "@@ -3,4 +3,4 @@ l2\n l3\n l4\n l5\n-l6\n+L6"
    );
}

#[test]
fn empty_and_malformed_diffs_give_no_files() {
    assert!(files_of_unified_diff("").is_empty());
    assert!(files_of_unified_diff("\n").is_empty());
    assert!(files_of_unified_diff("not a diff\n").is_empty());
    // A header with no readable paths is skipped; its neighbours are kept.
    let names: Vec<_> = files_of_unified_diff(
        "diff --git nonsense\ndiff --git a/x b/x\nindex 1111111..2222222 100644\n",
    )
    .into_iter()
    .map(|f| f.filename)
    .collect();
    assert_eq!(names, vec!["x"]);
}

#[test]
fn quoted_header_paths_decode_escapes_unquoted_paths_with_b_pick_the_equal_split() {
    let files = files_of_unified_diff(concat!(
        "diff --git \"a/t\\tab\" \"b/t\\tab\"\nindex 1111111..2222222 100644\n",
        "diff --git a/x b/y b/x b/y\nindex 1111111..3333333 100644\n",
        "diff --git a/src.ts b/copy.ts\nsimilarity index 100%\ncopy from src.ts\ncopy to copy.ts\n",
    ));
    assert_eq!(files[0].filename, "t\tab");
    assert_eq!(files[1].filename, "x b/y");
    assert_eq!(
        (
            files[2].filename.as_str(),
            files[2].status,
            files[2].previous_filename.as_deref()
        ),
        ("copy.ts", FileStatus::Added, None)
    );
}

#[test]
fn renames_keep_their_similarity_index() {
    let files = files_of_unified_diff(DIFF);
    assert_eq!(find(&files, "src/new-name.ts").similarity, Some(100));
    assert_eq!(find(&files, "src/déplacé.ts").similarity, Some(83));
    assert_eq!(find(&files, "src/main.ts").similarity, None);
}

#[test]
fn pure_moves_require_matching_contents_including_images_and_lfs_objects() {
    let file = ChangedFile {
        filename: "new.ts".into(),
        previous_filename: Some("old.ts".into()),
        status: FileStatus::Renamed,
        additions: 0,
        deletions: 0,
        ..Default::default()
    };
    // The donor's "no contents" case: nothing says the content is the same.
    assert!(!is_unchanged_move(&file));
    let same = ChangedFile {
        similarity: Some(100),
        ..file.clone()
    };
    assert!(is_unchanged_move(&same));
    assert!(!is_unchanged_move(&ChangedFile {
        similarity: Some(98),
        ..file.clone()
    }));
    assert!(!is_unchanged_move(&ChangedFile {
        additions: 1,
        ..same.clone()
    }));
    assert!(!is_unchanged_move(&ChangedFile {
        status: FileStatus::Added,
        ..same.clone()
    }));
    // An image or an LFS pointer renamed unchanged: git's 100% is about bytes, whatever the file holds.
    let image = files_of_unified_diff(
        "diff --git a/logo.png b/img/logo.png\nsimilarity index 100%\nrename from logo.png\nrename to img/logo.png\n",
    );
    assert!(is_unchanged_move(&image[0]));
    let changed_image = files_of_unified_diff(concat!(
        "diff --git a/logo.png b/img/logo.png\nsimilarity index 61%\nrename from logo.png\nrename to img/logo.png\n",
        "index d0463d4..c3d368a 100644\nBinary files a/logo.png and b/img/logo.png differ\n",
    ));
    assert!(!is_unchanged_move(&changed_image[0]));
    // The fixture's pure rename is one; its rename with an edit is not.
    let files = files_of_unified_diff(DIFF);
    assert!(is_unchanged_move(find(&files, "src/new-name.ts")));
    assert!(!is_unchanged_move(find(&files, "src/déplacé.ts")));
}
