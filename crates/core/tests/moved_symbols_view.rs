//! Ported from the pure cases of the donor's `tests/moved-symbols-store.test.ts`: where a move's note sits, its words,
//! which lines dim and its label (`moved_symbols_view`); the marks made from a family's moves (`moved_marks`); what is
//! planned and read (`moved_symbols_plan`, `moved_marks::move_input`, `moved_symbols::patch_may_move`).
//!
//! Adapted:
//! - "A topic's file with some of the hunks is fingerprinted from the PR's whole patch" (line 133): the store is not
//!   ported, so this checks that `move_input` reads the file's whole patch, as the store did for any view of it.
//! - "A file of a family whose language is off keeps the family from matching" (224) and "Languages without functions
//!   are not planned…" (249): their `movesFilePlan` checks only; the family states and the file limit are the store's.
//! - "Marks are made when a view first shows the file…" (423) and "The old side of a move has its own kept lines…"
//!   (434): `move_marks` over the fake worker's one move; that marks are made once and cached is the store's.
//!
//! Dropped with the store (`moved_marks`' header): "A PR tracked again after it left shows each note once" (174), "PRs
//! leave least recently used first…" (191), "A new head replaces the PR's old revision…" (206), "A side with more
//! candidates than it keeps refuses its family" (263; the matcher's refusal is in `tests/moved_symbols.rs`), "A shown
//! PR is the last to leave…" (375), "New Settings or another file list plan the PR again" (388), "A read refused or
//! failed for good marks the family incomplete…" (404), "A subscription told at once…" (487), "PRs a view holds never
//! leave…" (508), "A moves read that ends without the file fails its family…" (540, `movesFailureKey`), "Only the
//! member's current file list counts…" (555, `currentChanges`), "A moves read out of tries is mended…" (576), "A
//! recoverable failure never replaces a lasting one…" (611), "A failure does not undo a file whose fingerprints…"
//! (629), "A PR a view holds counts as used now…" (644), "Another view's file list joins a PR a view holds…" (660), "A
//! file list read for a member is kept only when its base differs…" (685, `keptRead`), "The app's calls pass a
//! recoverable failure through…" (710, `movesApi`) and "A family matched again leaves no stale marks…" (728).

#[path = "support/move_marks.rs"]
mod move_marks;

use anvil_core::code::moved_marks::{MarkEdits, MoveMark, move_input, move_marks};
use anvil_core::code::moved_symbols::{
    MoveEnd, MoveLines, SymbolMove, SymbolsInput, move_edits, patch_may_move,
};
use anvil_core::code::moved_symbols_plan::{MovesFilePlan, MovesUnread, moves_file_plan};
use anvil_core::code::moved_symbols_view::*;
use anvil_core::code::syntax_scope::SyntaxLanguage;
use anvil_core::diff::files::{ChangedFile, FileStatus};
use anvil_core::diff::gaps::{DiffRow, GapHunk, GapPart, RowKind, Side};

fn run(sign: char, n: usize, at: usize) -> String {
    let header = match sign {
        '-' => format!("@@ -{at},{n} +{at},0 @@"),
        _ => format!("@@ -{at},0 +{at},{n} @@"),
    };
    std::iter::once(header)
        .chain((0..n).map(|i| format!("{sign}line {i}")))
        .collect::<Vec<_>>()
        .join("\n")
}
/// A modified file whose patch has two hunks, each removing a run of lines.
fn modified(path: &str) -> ChangedFile {
    ChangedFile {
        filename: path.into(),
        status: FileStatus::Modified,
        additions: 0,
        deletions: 8,
        patch: Some(format!(
            "{}\n{}",
            run('-', 4, 1),
            run('-', 4, 20).replace("@@ -20,4 +20,0 @@", "@@ -20,4 +16,0 @@")
        )),
        ..Default::default()
    }
}
fn added(path: &str) -> ChangedFile {
    ChangedFile {
        filename: path.into(),
        status: FileStatus::Added,
        additions: 4,
        deletions: 0,
        patch: Some(run('+', 4, 1)),
        ..Default::default()
    }
}

#[test]
fn a_topics_file_with_some_of_the_hunks_is_read_from_the_prs_whole_patch() {
    let input = move_input(&modified("src/a.ts"), Some(&"x\n".repeat(20)), None);
    let Some(SymbolsInput::Modified { hunks, .. }) = input else {
        panic!("A modified file: {input:?}");
    };
    assert_eq!(hunks.len(), 2, "Both hunks of the PR's patch");
    // A modified file waits for its new side.
    assert_eq!(move_input(&modified("src/a.ts"), None, None), None);
    // An added file's patch is its whole text.
    assert_eq!(
        move_input(&added("src/b.ts"), None, None),
        Some(SymbolsInput::Added {
            text: "line 0\nline 1\nline 2\nline 3\n".into()
        })
    );
}

#[test]
fn a_file_whose_language_is_off_is_planned_unread() {
    // JavaScript is off; TypeScript is on: one family, so the JavaScript file could hold a rival.
    let on = |path: &str| !path.ends_with(".js");
    assert_eq!(
        moves_file_plan(&added("src/c.js"), &on),
        Some(MovesFilePlan {
            language: SyntaxLanguage::Javascript,
            readable: false,
            reason: Some(MovesUnread::Off),
        })
    );
    assert_eq!(
        moves_file_plan(&added("src/b.ts"), &on),
        Some(MovesFilePlan {
            language: SyntaxLanguage::Typescript,
            readable: true,
            reason: None,
        })
    );
}

#[test]
fn languages_without_functions_are_not_planned() {
    let allowed = |_: &str| true;
    assert_eq!(moves_file_plan(&added("config/app.json"), &allowed), None);
    assert_eq!(moves_file_plan(&added("config/app.yaml"), &allowed), None);
}

// ── Where a note sits, and which lines dim ──────────────────────────────────

fn mark(side: Side, start: i64, kept: &[i64]) -> MoveMark {
    let other = if side == Side::After {
        Side::Before
    } else {
        Side::After
    };
    MoveMark {
        end: start + 3,
        edits: Some(MarkEdits {
            changed: vec![],
            kept: kept.to_vec(),
        }),
        ..move_marks::mark(
            side,
            "f",
            start,
            move_marks::end("src/a.ts", "src/a.ts", other, "f", 1),
        )
    }
}
fn hunk(old_start: i64, new_start: i64, rows: &str) -> GapPart {
    keyed("h0", old_start, new_start, rows)
}
fn keyed(key: &str, old_start: i64, new_start: i64, rows: &str) -> GapPart {
    GapPart::Hunk {
        key: key.into(),
        hunk: GapHunk {
            old_start,
            new_start,
            rows: rows
                .chars()
                .map(|c| DiffRow {
                    kind: match c {
                        '+' => RowKind::Add,
                        '-' => RowKind::Del,
                        _ => RowKind::Context,
                    },
                    text: String::new(),
                })
                .collect(),
            no_eof_old: false,
            no_eof_new: false,
        },
    }
}
fn line(side: Side, line: i64) -> Option<MoveNoteAt> {
    Some(MoveNoteAt::Line { side, line })
}
fn heads(key: &str) -> Option<MoveNoteAt> {
    Some(MoveNoteAt::Hunk { hunk: key.into() })
}
fn note(parts: &[GapPart], m: &MoveMark, split: bool) -> Option<MoveNoteAt> {
    move_note_lines(parts, std::slice::from_ref(m), split)
        .into_iter()
        .next()
        .flatten()
}

#[test]
fn a_note_sits_under_the_row_the_diff_shows_right_above_its_symbol_on_either_side() {
    // Unified rows: context (new 10), three deleted rows (old 11–13), then the added symbol at new 11.
    let deleted_above = hunk(10, 10, " ---++++");
    let into = mark(Side::After, 11, &[]);
    assert_eq!(
        note(std::slice::from_ref(&deleted_above), &into, false),
        line(Side::Before, 13),
        "Unified: under the last deleted row"
    );
    assert_eq!(
        note(std::slice::from_ref(&deleted_above), &into, true),
        line(Side::After, 10),
        "Split: under its own side's row"
    );
    assert_eq!(
        note(&[hunk(10, 10, " ++++")], &into, false),
        line(Side::After, 10),
        "Context right above: under it"
    );
    let out_of = mark(Side::Before, 11, &[]);
    assert_eq!(
        note(&[hunk(10, 10, " ----")], &out_of, false),
        line(Side::Before, 10)
    );
    assert_eq!(
        note(&[hunk(20, 20, " ++")], &into, false),
        None,
        "Not shown: no note"
    );
}

#[test]
fn a_symbol_on_its_hunks_first_row_has_its_note_head_the_hunk_not_under_its_own_first_line() {
    let first = mark(Side::After, 1, &[]);
    let added = keyed("h1", 0, 1, "++++");
    assert_eq!(
        note(std::slice::from_ref(&added), &first, false),
        heads("h1")
    );
    assert_eq!(
        note(std::slice::from_ref(&added), &first, true),
        heads("h1")
    );
    // Split: deleted rows head the hunk, but nothing on the symbol's side is above it.
    let replaced = keyed("h2", 1, 1, "--++");
    assert_eq!(
        note(std::slice::from_ref(&replaced), &first, true),
        heads("h2")
    );
    assert_eq!(
        note(std::slice::from_ref(&replaced), &first, false),
        line(Side::Before, 2)
    );
}

fn words(side: Side, start: i64, other: i64, parts: &[GapPart], same_file: bool) -> MoveWords {
    let other_side = if side == Side::After {
        Side::Before
    } else {
        Side::After
    };
    let m = MoveMark {
        same_file,
        other: MoveEnd {
            start: other,
            ..move_marks::end("src/a.ts", "src/a.ts", other_side, "f", other)
        },
        ..mark(side, start, &[])
    };
    move_words(&m, parts)
}

#[test]
fn a_move_within_the_file_says_which_way_it_went_by_its_order_in_the_new_file() {
    assert_eq!(
        words(Side::After, 3, 22, &[], true),
        MoveWords {
            verb: "Moved up from".into(),
            place: "line 22".into(),
            r#where: "line 22 of this file, old side".into(),
        }
    );
    assert_eq!(
        words(Side::After, 40, 10, &[], true).verb,
        "Moved down from"
    );
    assert_eq!(words(Side::Before, 22, 3, &[], true).verb, "Moved up to");
    assert_eq!(words(Side::Before, 10, 40, &[], true).verb, "Moved down to");
    assert_eq!(
        words(Side::After, 3, 10, &[], false),
        MoveWords {
            verb: "Moved from".into(),
            place: "src/a.ts:10".into(),
            r#where: "src/a.ts, line 10".into(),
        }
    );
    // 31 lines dropped from the top, then `first` (old 32–35) moved below `second` (old 36–39, new 1–4): down, though
    // its new line 5 is a smaller number than its old 32.
    let dropped = hunk(
        1,
        1,
        &format!("{}{}{}", "-".repeat(35), " ".repeat(4), "++++"),
    );
    assert_eq!(
        words(Side::After, 5, 32, std::slice::from_ref(&dropped), true).verb,
        "Moved down from"
    );
    assert_eq!(
        words(Side::Before, 32, 5, std::slice::from_ref(&dropped), true).verb,
        "Moved down to"
    );
    // The old line placed where the new one is: no way to say.
    assert_eq!(words(Side::After, 10, 10, &[], true).verb, "Moved from");
}

#[test]
fn in_a_split_diff_a_hunk_opening_with_a_moved_deleted_and_a_moved_added_symbol_heads_with_both_notes()
 {
    let into = mark(Side::After, 1, &[]);
    let out_of = mark(Side::Before, 1, &[]);
    let replaced = [keyed("h3", 1, 1, "----++++")];
    let marks = [into, out_of];
    assert_eq!(
        move_note_lines(&replaced, &marks, true),
        [heads("h3"), heads("h3")]
    );
    // Unified, the added one follows the deleted rows: only the deleted one heads the hunk.
    assert_eq!(
        move_note_lines(&replaced, &marks, false),
        [line(Side::Before, 4), heads("h3")]
    );
}

#[test]
fn only_lines_the_body_diff_matched_dim_a_comment_line_added_in_the_move_keeps_its_colour() {
    // Lines 11–14: 12 is a comment the line diff skipped, so it is neither an edit nor kept.
    assert_eq!(
        moved_line_keys(&[mark(Side::After, 11, &[11, 13, 14])]),
        ["a11", "a13", "a14"]
    );
    assert_eq!(moved_line_keys(&[mark(Side::Before, 5, &[5])]), ["b5"]);
}

// ── A family's moves as marks ───────────────────────────────────────────────

/// The donor's fake worker's one match: `f` (lines 1–4) moved from `src/a.ts` to `src/b.ts`.
fn fake_move() -> SymbolMove {
    let end = |file: &str, side: Side| MoveEnd {
        end: 4,
        label: "f()".into(),
        ..move_marks::end(file, file, side, "f", 1)
    };
    SymbolMove {
        from: end("src/a.ts", Side::Before),
        to: end("src/b.ts", Side::After),
        exact: true,
        renamed: false,
        similarity: 1.0,
        comments_changed: false,
        lines: MoveLines {
            before: vec![1, 2, 3, 4],
            after: vec![1, 2, 3, 4],
        },
        block: None,
    }
}

#[test]
fn marks_are_made_from_a_familys_moves_with_the_line_diff() {
    let marks = move_marks(&[fake_move()], "src/b.ts");
    assert_eq!(marks.len(), 1);
    assert_eq!(
        marks[0].edits,
        Some(MarkEdits {
            changed: vec![],
            kept: vec![1, 2, 3, 4]
        })
    );
    assert!(move_marks(&[fake_move()], "src/c.ts").is_empty());
}

#[test]
fn the_old_side_of_a_move_has_its_own_kept_lines_which_dim_as_b_side_lines() {
    let marks = move_marks(&[fake_move()], "src/a.ts");
    assert_eq!(marks[0].side, Side::Before);
    assert_eq!(
        marks[0].edits,
        Some(MarkEdits {
            changed: vec![],
            kept: vec![1, 2, 3, 4]
        })
    );
    assert_eq!(moved_line_keys(&marks), ["b1", "b2", "b3", "b4"]);
}

#[test]
fn moved_symbol_labels_exact_moves_by_their_tokens_comments_on_their_own_long_bodies_not_counted() {
    let label =
        |exact: bool, renamed: bool, comments_changed: bool, edits: Option<(&[i64], &[i64])>| {
            move_edits_label(&MoveMark {
                exact,
                renamed,
                comments_changed,
                edits: edits.map(|(changed, kept)| MarkEdits {
                    changed: changed.to_vec(),
                    kept: kept.to_vec(),
                }),
                ..mark(Side::After, 1, &[])
            })
        };
    let none: Option<(&[i64], &[i64])> = Some((&[], &[]));
    assert_eq!(label(true, false, false, none), "unchanged");
    assert_eq!(
        label(true, true, false, Some((&[3], &[]))),
        "body unchanged"
    );
    assert_eq!(
        label(true, false, false, Some((&[3, 4], &[]))),
        "reformatted"
    );
    assert_eq!(
        label(true, false, true, none),
        "comments edited",
        "An exact move whose comments changed"
    );
    assert_eq!(
        label(true, false, false, None),
        "unchanged",
        "Too long to diff, exact by its tokens"
    );
    assert_eq!(label(true, true, false, None), "body unchanged");
    assert_eq!(
        label(false, false, false, None),
        "too large to compare",
        "Not every line edited"
    );
    assert_eq!(
        label(false, false, false, Some((&[1, 2], &[3]))),
        "2 lines edited"
    );
}

#[test]
fn a_long_body_is_not_diffed_no_edits_nothing_dims() {
    let long: Vec<u32> = (1..=3000).collect();
    let m = SymbolMove {
        lines: MoveLines {
            before: long.clone(),
            after: long,
        },
        ..fake_move()
    };
    assert_eq!(move_edits(&m), None);
    let undiffed = MoveMark {
        end: 3000,
        edits: None,
        ..mark(Side::After, 1, &[])
    };
    assert!(moved_line_keys(&[undiffed]).is_empty());
}

#[test]
fn only_marks_with_a_note_dim_a_symbol_whose_first_line_is_not_shown_keeps_its_colour() {
    let marks = [
        mark(Side::After, 11, &[11, 12]),
        mark(Side::After, 40, &[40, 41]),
    ];
    let notes = move_note_lines(&[hunk(10, 10, " ++++")], &marks, false);
    let noted = marks
        .iter()
        .zip(&notes)
        .filter(|(_, n)| n.is_some())
        .map(|(m, _)| m);
    assert_eq!(moved_line_keys(noted), ["a11", "a12"]);
}

#[test]
fn a_whole_patchs_removed_or_added_lines_count_in_any_hunk_as_permissive_as_the_candidates() {
    // Three removed lines in three hunks: a candidate's changed lines can sit apart.
    let spread = [
        "@@ -1,1 +1,0 @@",
        "-a",
        "@@ -10,1 +9,0 @@",
        "-b",
        "@@ -20,1 +18,0 @@",
        "-c",
    ]
    .join("\n");
    assert!(patch_may_move(Some(&spread)));
    assert!(!patch_may_move(Some(
        &["@@ -1,2 +1,2 @@", "-a", "+b", " c"].join("\n")
    )));
}
