//! Ported from the donor's `tests/explanation-noise.test.ts`, the rule-routing cases: "a hunk is quiet only when every
//! block is" (as a cut, with its label), "when rules and planner together would cut every hunk, nothing is cut"
//! (rules alone here), and "each entry names the changed lines, on the old side for a deletion" (with `leftOutLabel`).
//! The classification itself (which blocks are noise) is G3's, tested in `semantic_noise` and `import_noise`. The
//! planner cases are not ported (the planner's list is in `ideas.md`); "Off cuts nothing" is the server not calling
//! `cut_noise` when noise reduction is off.

use anvil_core::ai::guide_noise::{LeftOut, NoiseFile, changed_range, cut_noise};
use anvil_core::code::semantic_noise::{NoiseBlock, NoiseKind, change_blocks};
use anvil_core::diff::gaps::parse_patch;

/// Classifies every change block of `patch` with `kinds`, in order.
fn blocks(patch: &str, kinds: &[NoiseKind]) -> Vec<NoiseBlock> {
    change_blocks(&parse_patch(patch))
        .into_iter()
        .zip(kinds)
        .map(|(b, kind)| NoiseBlock {
            old_start: b.old_start,
            old_count: b.old_count,
            new_start: b.new_start,
            new_count: b.new_count,
            kind: *kind,
            reason: None,
        })
        .collect()
}

const TWO_HUNKS: &str =
    "@@ -1,3 +1,3 @@\n a\n-b( 1 );\n+b(1);\n c\n@@ -20,3 +20,3 @@\n x\n-y = 1\n+y = 2\n z\n";
const CODE: &str = "@@ -5,2 +5,2 @@\n p\n-q = 1\n+q = 3\n";

#[test]
fn a_hunk_is_cut_only_when_every_block_in_it_is_noise() {
    let quiet = blocks(TWO_HUNKS, &[NoiseKind::Formatting, NoiseKind::Code]);
    let (patches, left_out) = cut_noise(&[NoiseFile {
        path: "src/a.ts",
        patch: TWO_HUNKS,
        blocks: &quiet,
    }]);
    assert_eq!(patches, vec!["@@ -20,3 +20,3 @@\n x\n-y = 1\n+y = 2\n z\n"]);
    assert_eq!(
        left_out,
        vec![LeftOut {
            path: "src/a.ts".into(),
            after: true,
            start_line: 2,
            end_line: 2,
            reason: "Formatting only".into()
        }]
    );

    let mixed = "@@ -1,5 +1,5 @@\n a\n-b( 1 );\n+b(1);\n m\n-c = 1\n+c = 2\n";
    let one_block_each = blocks(mixed, &[NoiseKind::Formatting, NoiseKind::Code]);
    let (patches, left_out) = cut_noise(&[NoiseFile {
        path: "m.ts",
        patch: mixed,
        blocks: &one_block_each,
    }]);
    assert_eq!(patches, vec![mixed], "a mixed hunk is kept whole");
    assert!(left_out.is_empty());

    let unknown = cut_noise(&[NoiseFile {
        path: "src/a.ts",
        patch: TWO_HUNKS,
        blocks: &[],
    }]);
    assert_eq!(unknown.0, vec![TWO_HUNKS], "unclassified blocks are code");
}

#[test]
fn when_every_hunk_would_be_cut_nothing_is() {
    let all_noise = blocks(TWO_HUNKS, &[NoiseKind::Whitespace, NoiseKind::Comments]);
    let (patches, left_out) = cut_noise(&[NoiseFile {
        path: "src/a.ts",
        patch: TWO_HUNKS,
        blocks: &all_noise,
    }]);
    assert_eq!(patches, vec![TWO_HUNKS]);
    assert!(left_out.is_empty());

    // Across files: noise in one file is cut while another holds code.
    let (patches, left_out) = cut_noise(&[
        NoiseFile {
            path: "b.ts",
            patch: TWO_HUNKS,
            blocks: &all_noise,
        },
        NoiseFile {
            path: "a.ts",
            patch: CODE,
            blocks: &[],
        },
    ]);
    assert_eq!(patches, vec!["".to_string(), CODE.to_string()]);
    assert_eq!(
        left_out.iter().map(LeftOut::label).collect::<Vec<_>>(),
        vec!["b.ts:2", "b.ts:21"]
    );
}

#[test]
fn each_entry_names_the_changed_lines_on_the_old_side_for_a_deletion() {
    assert_eq!(
        changed_range("@@ -10,4 +10,5 @@\n a\n-b\n+c\n+d\n e\n f\n"),
        (true, 11, 12)
    );
    assert_eq!(
        changed_range("@@ -10,3 +10,1 @@\n a\n-b\n-c\n"),
        (false, 11, 12)
    );
    let entry = |start_line, end_line| LeftOut {
        path: "src/a.ts".into(),
        after: true,
        start_line,
        end_line,
        reason: String::new(),
    };
    assert_eq!(entry(4, 9).label(), "src/a.ts:4-9");
    assert_eq!(entry(4, 4).label(), "src/a.ts:4");
}
