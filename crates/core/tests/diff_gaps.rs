//! Ported from the donor's `tests/diff-gaps.test.ts`: 17 of its 20 cases (the pinned-crumb case since G4a).
//!
//! The donor parses patches with its diff renderer's `processFile`; Anvil parses them in Rust (`parse_patch`), so
//! each `hunksFromDiff(parse(…))` here is `parse_patch(…)`, and assertions on the renderer's parsed slice are
//! assertions on the slice's patch text, which the UI hands to that renderer.
//!
//! Dropped:
//! - "line endings and a byte order mark…" (101): its last assertion trims context with the renderer's
//!   `trimPatchContext`; Anvil has no context-lines setting yet (Forgejo's diff has three). The rest is kept.
//! - "whole-file diffs, without a patch, give the same gaps" (328): needs the renderer's own diff algorithm
//!   (`parseDiffFromFile`); deferred with the context-lines setting.
//! - "a topic keeps its saved changes…" (374) and "a topic that leaves out changes…" (398): explanation topics → G7.

#[path = "support/diff_gaps_fixture.rs"]
mod fixture;

use anvil_core::diff::files::FileStatus;
use anvil_core::diff::gaps::*;

fn hunks() -> Vec<GapHunk> {
    parse_patch(&fixture::gaps_patch())
}
fn lines() -> Vec<String> {
    after_lines(&fixture::diff_gaps_after())
}
fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}
fn range(part: &GapPart) -> String {
    match part {
        GapPart::Gap {
            start, end, hidden, ..
        } => format!(
            "gap {start}-{} ({})",
            end.map_or("?".into(), |e| e.to_string()),
            hidden.map_or("?".into(), |h| h.to_string())
        ),
        GapPart::Hunk { hunk, .. } => {
            let news = hunk.rows.iter().filter(|r| r.kind != RowKind::Del).count() as i64;
            format!(
                "hunk +{}-{} -{}",
                hunk.new_start,
                hunk.new_start + news - 1,
                hunk.old_start
            )
        }
    }
}
fn ranges(parts: &[GapPart]) -> Vec<String> {
    parts.iter().map(range).collect()
}
fn gap(index: usize, new_start: i64, new_end: Option<i64>, old_offset: i64) -> DiffGap {
    DiffGap {
        index,
        new_start,
        new_end,
        old_offset,
    }
}

#[test]
fn gaps_come_from_the_patch_before_the_first_hunk_between_hunks_and_after_the_last() {
    let hunks = hunks();
    let shape: Vec<_> = hunks
        .iter()
        .map(|h| (h.old_start, h.new_start, h.rows.len()))
        .collect();
    assert_eq!(shape, vec![(47, 47, 9), (147, 148, 8)]);
    assert_eq!(
        diff_gaps(&hunks, None).unwrap(),
        vec![
            gap(0, 1, Some(46), 0),
            gap(1, 55, Some(147), -1),
            // The file's length is unknown until the after text arrives.
            gap(2, 155, None, -1),
        ]
    );
    let known = diff_gaps(&hunks, Some(lines().len() as i64)).unwrap();
    assert_eq!(known[2], gap(2, 155, Some(201), -1));
    assert_eq!(
        known.iter().map(gap_size).collect::<Vec<_>>(),
        vec![Some(46), Some(93), Some(47)]
    );
}

#[test]
fn a_gap_that_hides_a_different_number_of_lines_on_each_side_has_nothing_to_reveal() {
    let broken = parse_patch("@@ -10,1 +10,1 @@\n-a\n+b\n@@ -20,1 +25,1 @@\n-c\n+d");
    assert_eq!(diff_gaps(&broken, None), None);
    assert_eq!(diff_gaps(&[], None), None);
}

#[test]
fn zero_length_sides_name_the_line_before_them() {
    let inserted = parse_patch("@@ -5,0 +6,2 @@\n+x\n+y");
    assert_eq!((inserted[0].old_start, inserted[0].new_start), (6, 6));
    assert_eq!(
        diff_gaps(&inserted, Some(10)).unwrap(),
        vec![gap(0, 1, Some(5), 0), gap(1, 8, Some(10), -2)]
    );
}

#[test]
fn a_patch_that_ends_without_a_line_feed_has_no_gap_below_it() {
    let end = parse_patch(
        "@@ -3,2 +3,2 @@\n a\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file",
    );
    assert!(end[0].no_eof_new);
    let gaps = diff_gaps(&end, None).unwrap();
    assert_eq!(gap_size(&gaps[1]), Some(0));
    assert!(matches_after(&end, &strs(&["1", "2", "a", "c"])));
    assert!(!matches_after(&end, &strs(&["1", "2", "a", "c", "extra"])));
}

#[test]
fn line_endings_and_a_byte_order_mark_never_make_a_file_look_stale() {
    // The host's patch keeps the carriage returns of a CRLF file, as the file does.
    let crlf = parse_patch("@@ -1,3 +1,3 @@\r\n a\r\n-b\r\n+B\r\n c\r");
    assert!(matches_after(&crlf, &after_lines("a\r\nB\r\nc\r\n")));
    // Another source can lose them: still the same lines.
    let lf = parse_patch("@@ -1,3 +1,3 @@\n a\n-b\n+B\n c");
    assert!(matches_after(&lf, &after_lines("a\r\nB\r\nc\r\n")));
    assert!(matches_after(&crlf, &after_lines("a\nB\nc\n")));
    // A decoder may drop a leading BOM that the patch keeps.
    let bom = parse_patch("@@ -1,3 +1,3 @@\n \u{feff}a\n-b\n+B\n c");
    assert!(matches_after(&bom, &after_lines("a\nB\nc\n")));
    assert!(matches_after(&lf, &after_lines("\u{feff}a\nB\nc\n")));
    // Only on line 1: a BOM anywhere else is text.
    let later = parse_patch("@@ -2,2 +2,2 @@\n \u{feff}a\n-b\n+B");
    assert!(!matches_after(&later, &after_lines("x\na\nB\n")));
    // A file without a final line feed matches a patch that says so, with or without CRLF.
    let no_eof = parse_patch("@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\\ No newline at end of file");
    assert!(matches_after(&no_eof, &after_lines("a\nB\nc")));
    assert!(matches_after(&no_eof, &after_lines("a\r\nB\r\nc")));
    let crlf_no_eof = parse_patch("@@ -1,2 +1,2 @@\n a\r\n-b\r\n+B\n\\ No newline at end of file");
    assert!(matches_after(&crlf_no_eof, &after_lines("a\r\nB")));
    // And one that gained a final line feed is the same lines.
    assert!(matches_after(&no_eof, &after_lines("a\nB\nc\n")));
    // A real change is still one.
    assert!(!matches_after(&lf, &after_lines("a\r\nX\r\nc\r\n")));
}

#[test]
fn a_mismatch_names_its_first_line_and_how_the_patch_and_the_file_end_their_lines() {
    let lf = parse_patch("@@ -1,3 +1,3 @@\n a\n-b\n+B\n c");
    assert_eq!(first_mismatch(&lf, &after_lines("a\nB\nc\n")), None);
    assert_eq!(first_mismatch(&lf, &after_lines("a\nX\nc\n")), Some(2));
    assert_eq!(first_mismatch(&lf, &strs(&["a"])), Some(2));
    let no_eof = parse_patch("@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\\ No newline at end of file");
    assert_eq!(
        first_mismatch(&no_eof, &after_lines("a\nB\nc\nmore\n")),
        Some(4),
        "The line after the patch's last"
    );
    let le = |endings, final_newline, bom| LineEndings {
        endings,
        final_newline,
        bom,
    };
    assert_eq!(patch_line_endings(&lf), le(Endings::Lf, true, false));
    assert_eq!(patch_line_endings(&no_eof), le(Endings::Lf, false, false));
    assert_eq!(
        patch_line_endings(&parse_patch("@@ -1,2 +1,2 @@\n \u{feff}a\r\n-b\r\n+B\r")),
        le(Endings::Crlf, true, true)
    );
    assert_eq!(line_endings("a\r\nb\r\n"), le(Endings::Crlf, true, false));
    assert_eq!(
        line_endings("\u{feff}a\nb\r\nc"),
        le(Endings::Mixed, false, true)
    );
    assert_eq!(line_endings("one line"), le(Endings::None, false, false));
}

#[test]
fn the_after_text_must_agree_with_every_new_side_line_of_the_patch() {
    let (hunks, lines) = (hunks(), lines());
    assert!(matches_after(&hunks, &lines));
    assert!(!matches_after(
        &hunks,
        &after_lines(&fixture::diff_gaps_before())
    ));
    let mut stale = lines.clone();
    stale[148] = "changed since".into();
    assert!(!matches_after(&hunks, &stale));
    assert_eq!(after_lines("a\nb\n"), strs(&["a", "b"]));
    assert_eq!(after_lines("a\r\nb"), strs(&["a\r", "b"]));
}

#[test]
fn without_the_after_text_reveals_wait_and_the_patch_shows_as_it_is() {
    let hunks = hunks();
    let gaps = diff_gaps(&hunks, None).unwrap();
    let reveals = reveal_gap(
        &GapReveals::new(),
        &gaps[1],
        hunks.len(),
        GapDirection::Down,
        GAP_STEP,
    );
    assert_eq!(
        ranges(&revealed_parts(&hunks, &gaps, &reveals, None, SMALL_GAP)),
        vec![
            "gap 1-46 (46)",
            "hunk +47-54 -47",
            "gap 55-147 (93)",
            "hunk +148-154 -147",
            "gap 155-? (?)"
        ]
    );
}

#[test]
fn each_click_reveals_20_lines_next_to_a_hunk_numbering_the_old_side_by_the_gap_offset() {
    let (hunks, lines) = (hunks(), lines());
    let n = hunks.len();
    let gaps = diff_gaps(&hunks, Some(lines.len() as i64)).unwrap();
    let mut reveals = reveal_gap(
        &GapReveals::new(),
        &gaps[1],
        n,
        GapDirection::Down,
        GAP_STEP,
    );
    assert_eq!(
        reveals,
        GapReveals::from([(
            1,
            GapReveal {
                down: GAP_STEP,
                up: 0
            }
        )])
    );
    let parts = revealed_parts(&hunks, &gaps, &reveals, Some(&lines[..]), SMALL_GAP);
    assert_eq!(
        ranges(&parts),
        vec![
            "gap 1-46 (46)",
            "hunk +47-74 -47",
            "gap 75-147 (73)",
            "hunk +148-154 -147",
            "gap 155-201 (47)"
        ]
    );
    reveals = reveal_gap(&reveals, &gaps[1], n, GapDirection::Up, GAP_STEP);
    // The edges of the file reveal towards their only hunk, whichever way was asked.
    reveals = reveal_gap(&reveals, &gaps[0], n, GapDirection::Down, GAP_STEP);
    reveals = reveal_gap(&reveals, &gaps[2], n, GapDirection::Up, GAP_STEP);
    let parts = revealed_parts(&hunks, &gaps, &reveals, Some(&lines[..]), SMALL_GAP);
    assert_eq!(
        ranges(&parts),
        vec![
            "gap 1-26 (26)",
            "hunk +27-74 -27",
            "gap 75-127 (53)",
            "hunk +128-174 -127",
            "gap 175-201 (27)"
        ]
    );
    let shown = shown_lines(&parts);
    // New line 128 is old line 127: the first change added a line.
    assert_eq!(shown.after[&128], "export const g127 = 127;");
    assert_eq!(shown.before[&127], "export const g127 = 127;");
    assert_eq!(shown.after[&151], "export const g150 = 1500;");
    assert_eq!(shown.before[&150], "export const g150 = 150;");
    assert!(!shown.after.contains_key(&100));
}

#[test]
fn revealing_a_whole_gap_joins_the_hunks_around_it() {
    let (hunks, lines) = (hunks(), lines());
    let n = hunks.len();
    let gaps = diff_gaps(&hunks, Some(lines.len() as i64)).unwrap();
    let one = reveal_gap(&GapReveals::new(), &gaps[1], n, GapDirection::All, GAP_STEP);
    assert_eq!(
        ranges(&revealed_parts(
            &hunks,
            &gaps,
            &one,
            Some(&lines[..]),
            SMALL_GAP
        )),
        vec!["gap 1-46 (46)", "hunk +47-154 -47", "gap 155-201 (47)"]
    );
    let all = gaps.iter().fold(GapReveals::new(), |r, g| {
        reveal_gap(&r, g, n, GapDirection::All, GAP_STEP)
    });
    let whole = revealed_parts(&hunks, &gaps, &all, Some(&lines[..]), SMALL_GAP);
    assert_eq!(ranges(&whole), vec!["hunk +1-201 -1"]);
    let shown = shown_lines(&whole);
    let join = |m: &std::collections::BTreeMap<i64, String>| {
        m.values().cloned().collect::<Vec<_>>().join("\n") + "\n"
    };
    assert_eq!(join(&shown.after), fixture::diff_gaps_after());
    assert_eq!(join(&shown.before), fixture::diff_gaps_before());
    // Small steps that meet in the middle also join, without revealing a line twice.
    let mut steps = GapReveals::new();
    for _ in 0..3 {
        steps = reveal_gap(&steps, &gaps[1], n, GapDirection::Down, GAP_STEP);
        steps = reveal_gap(&steps, &gaps[1], n, GapDirection::Up, GAP_STEP);
    }
    assert_eq!(
        ranges(&revealed_parts(
            &hunks,
            &gaps,
            &steps,
            Some(&lines[..]),
            SMALL_GAP
        ))[1],
        "hunk +47-154 -47"
    );
}

#[test]
fn gaps_of_up_to_3_lines_between_hunks_show_their_lines_once_the_after_text_is_known() {
    let many =
        parse_patch("@@ -2,1 +2,1 @@\n-a\n+A\n@@ -6,1 +6,1 @@\n-b\n+B\n@@ -20,1 +20,1 @@\n-c\n+C");
    let mut text: Vec<String> = (1..=30).map(|i| i.to_string()).collect();
    text[1] = "A".into();
    text[5] = "B".into();
    text[19] = "C".into();
    let gaps = diff_gaps(&many, Some(text.len() as i64)).unwrap();
    let none = GapReveals::new();
    assert_eq!(
        ranges(&revealed_parts(&many, &gaps, &none, None, SMALL_GAP)),
        vec![
            "gap 1-1 (1)",
            "hunk +2-2 -2",
            "gap 3-5 (3)",
            "hunk +6-6 -6",
            "gap 7-19 (13)",
            "hunk +20-20 -20",
            "gap 21-30 (10)"
        ]
    );
    // The 3-line gap joins its hunks; the edges of the file and longer gaps keep their bars.
    assert_eq!(
        ranges(&revealed_parts(
            &many,
            &gaps,
            &none,
            Some(&text[..]),
            SMALL_GAP
        )),
        vec![
            "gap 1-1 (1)",
            "hunk +2-6 -2",
            "gap 7-19 (13)",
            "hunk +20-20 -20",
            "gap 21-30 (10)"
        ]
    );
}

#[test]
fn a_jump_finds_the_gap_that_hides_its_line_on_either_side() {
    let gaps = diff_gaps(&hunks(), Some(lines().len() as i64)).unwrap();
    let at = |side, line| gap_containing(&gaps, side, line).map(|g| g.index);
    assert_eq!(at(Side::After, 100), Some(1));
    assert_eq!(at(Side::Before, 146), Some(1));
    assert_eq!(at(Side::After, 147), Some(1));
    assert_eq!(at(Side::After, 50), None);
    assert_eq!(at(Side::After, 201), Some(2));
}

#[test]
fn long_hunks_render_as_200_row_slices_that_keep_their_source_numbers() {
    let added = parse_patch(&fixture::huge_patch());
    let slices = hunk_slices(
        "h0",
        &added[0],
        FileStatus::Added,
        HUNK_SLICE_LIMIT,
        HUNK_SLICE_SIZE,
    );
    assert_eq!(slices.len(), 15);
    assert_eq!(slices[1].new_lines, (201, 400));
    assert_eq!(slices[1].key, "h0:1");
    // The renderer reads an added file from these headers.
    assert!(
        slices[1]
            .patch
            .contains("new file mode 100644\n--- /dev/null\n+++ b/source\n")
    );
    assert_eq!(slices[1].unified_rows, 200);
    let huge = fixture::huge_lines();
    assert!(slices[14].patch.ends_with(&format!("+{}\n", huge[2999])));
    assert!(slices[14].patch.contains("\n@@ -0,0 +2801,200 @@\n"));
    // A short hunk stays one diff with the hunk's own key.
    let short = hunk_slices(
        "h1",
        &hunks()[1],
        FileStatus::Modified,
        HUNK_SLICE_LIMIT,
        HUNK_SLICE_SIZE,
    );
    let shape: Vec<_> = short
        .iter()
        .map(|s| (s.key.as_str(), s.old_lines, s.new_lines))
        .collect();
    assert_eq!(shape, vec![("h1", (147, 153), (148, 154))]);
    assert!(short[0].patch.contains("\n@@ -147,7 +148,7 @@\n"));
}

#[test]
fn slices_keep_a_missing_final_line_feed() {
    let end = parse_patch(
        "@@ -3,2 +3,2 @@\n a\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file",
    );
    let slice = &hunk_slices(
        "h0",
        &end[0],
        FileStatus::Modified,
        HUNK_SLICE_LIMIT,
        HUNK_SLICE_SIZE,
    )[0];
    assert!(
        slice
            .patch
            .ends_with("-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n")
    );
    // And the slice reads back the same way.
    let again = parse_patch(&slice.patch[slice.patch.find("@@").unwrap()..]);
    assert!(again[0].no_eof_old && again[0].no_eof_new);
}

#[test]
fn a_selection_across_hidden_lines_numbers_each_shown_line() {
    let (hunks, lines) = (hunks(), lines());
    let gaps = diff_gaps(&hunks, Some(lines.len() as i64)).unwrap();
    let shown = shown_lines(&revealed_parts(
        &hunks,
        &gaps,
        &GapReveals::new(),
        Some(&lines[..]),
        SMALL_GAP,
    ));
    assert_eq!(
        shown_selection(&shown.after, 47, 49, true),
        "export const g47 = 47;\nexport const g48 = 48;\nexport const g49 = 49;"
    );
    assert_eq!(
        shown_selection(&shown.after, 54, 56, true),
        "54: export const g53 = 53;"
    );
}

#[test]
fn a_hunk_names_its_lines_for_a_pinned_header_without_structure() {
    let rows = |types: &str| -> Vec<DiffRow> {
        types
            .chars()
            .map(|c| DiffRow {
                kind: match c {
                    '+' => RowKind::Add,
                    '-' => RowKind::Del,
                    _ => RowKind::Context,
                },
                text: String::new(),
            })
            .collect()
    };
    let r = |old_start, new_start, types: &str| hunk_range(old_start, new_start, &rows(types));
    let hr = |label: &str, spoken: &str| HunkRange {
        label: label.into(),
        spoken: spoken.into(),
    };
    assert_eq!(r(120, 120, " -+-+ "), hr("L120–123", "Lines 120 to 123"));
    assert_eq!(r(4, 4, "+"), hr("L4", "Line 4"));
    assert_eq!(r(9, 9, "---"), hr("old L9–11", "Old lines 9 to 11"));
    // A hunk that only deletes is where its deleted lines were, on the old side, context and all.
    assert_eq!(r(9, 7, " -- "), hr("old L9–12", "Old lines 9 to 12"));
    assert_eq!(
        r(1200, 1201, &" ".repeat(10)),
        hr("L1201–1210", "Lines 1201 to 1210")
    );
    // The header shows the new lines; old lines that differ are in the words, for the tooltip and screen readers.
    assert_eq!(
        r(9, 12, " -+ "),
        hr("L12–14", "Lines 12 to 14 (old lines 9 to 11)")
    );
    assert_eq!(r(120, 120, " -+ "), hr("L120–122", "Lines 120 to 122"));
    assert_eq!(r(4, 4, " ++ "), hr("L4–7", "Lines 4 to 7"));
    assert_eq!(
        hunk_counts(&rows(" ++-+ ")),
        HunkCounts {
            added: 3,
            deleted: 1
        }
    );
    assert_eq!(
        hunk_counts(&rows("  ")),
        HunkCounts {
            added: 0,
            deleted: 0
        }
    );
}

#[test]
fn a_pinned_crumb_finds_its_line_without_revealing_anything_a_row_or_the_gap_that_hides_it() {
    let two = parse_patch("@@ -5,3 +5,4 @@\n a\n-b\n+B\n+B2\n c\n@@ -20,2 +21,1 @@\n-x\n y");
    let gaps = diff_gaps(&two, Some(25)).unwrap();
    let parts = revealed_parts(&two, &gaps, &GapReveals::new(), None, SMALL_GAP);
    assert_eq!(
        ranges(&parts),
        [
            "gap 1-4 (4)",
            "hunk +5-8 -5",
            "gap 9-20 (12)",
            "hunk +21-21 -20",
            "gap 22-25 (4)"
        ]
    );
    let row = |key: &str, row: usize, line: i64| LinePlace::Row {
        key: key.into(),
        row,
        line,
    };
    // Shown rows, on each side in its own numbers.
    assert_eq!(place_of_line(&parts, Side::After, 6), row("h0", 2, 6));
    assert_eq!(place_of_line(&parts, Side::Before, 6), row("h0", 1, 6));
    assert_eq!(place_of_line(&parts, Side::After, 8), row("h0", 4, 8));
    assert_eq!(place_of_line(&parts, Side::Before, 20), row("h1", 0, 20));
    assert_eq!(place_of_line(&parts, Side::After, 21), row("h1", 1, 21));
    // Hidden lines: the bar of their gap. Old lines map through the gap's offset.
    assert_eq!(
        place_of_line(&parts, Side::After, 2),
        LinePlace::Gap { gap: 0 }
    );
    assert_eq!(
        place_of_line(&parts, Side::After, 15),
        LinePlace::Gap { gap: 1 }
    );
    assert_eq!(
        place_of_line(&parts, Side::Before, 19),
        LinePlace::Gap { gap: 1 }
    );
    assert_eq!(
        place_of_line(&parts, Side::Before, 8),
        LinePlace::Gap { gap: 1 }
    );
    assert_eq!(
        place_of_line(&parts, Side::After, 24),
        LinePlace::Gap { gap: 2 }
    );
    // Past everything: the nearest place above. Before everything: the top.
    assert_eq!(
        place_of_line(&parts, Side::After, 90),
        LinePlace::Gap { gap: 2 }
    );
    assert_eq!(place_of_line(&parts, Side::After, 0), LinePlace::Top);
    // Revealed lines are rows of the hunk they joined; nothing else changes.
    let text: Vec<String> = (1..=25).map(|i| format!("l{i}")).collect();
    let opened = revealed_parts(
        &two,
        &gaps,
        &reveal_gap(
            &GapReveals::new(),
            &gaps[1],
            two.len(),
            GapDirection::Down,
            GAP_STEP,
        ),
        Some(&text),
        SMALL_GAP,
    );
    assert_eq!(place_of_line(&opened, Side::After, 15), row("h0", 11, 15));
    assert_eq!(place_of_line(&opened, Side::Before, 6), row("h0", 1, 6));
    // Reveals are in new numbers: old lines map through their gap, a deleted row to the new line where it sits.
    assert_eq!(new_line_at(&parts, Side::After, 15), Some(15));
    assert_eq!(new_line_at(&parts, Side::Before, 19), Some(20));
    assert_eq!(new_line_at(&parts, Side::Before, 6), Some(6));
    assert_eq!(new_line_at(&parts, Side::Before, 7), Some(8));
    assert_eq!(new_line_at(&parts, Side::Before, 20), Some(21));
    assert_eq!(new_line_at(&parts, Side::Before, 2), Some(2));
    // A jump reveals only when a line between the definition and the reader is hidden.
    assert!(hidden_between(&parts, 2, 6));
    assert!(!hidden_between(&parts, 5, 8));
    assert!(hidden_between(&parts, 15, 21));
    let all = reveal_gap(
        &GapReveals::new(),
        &gaps[1],
        two.len(),
        GapDirection::All,
        GAP_STEP,
    );
    assert!(!hidden_between(
        &revealed_parts(&two, &gaps, &all, Some(&text), SMALL_GAP),
        9,
        21
    ));
}
