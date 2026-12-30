//! Ported from the donor's `tests/semantic-noise.test.ts`: formatting-only and comment-only changes (#396), with the
//! real tree-sitter runtime and the grammars Anvil links. The corpus's rule: no change of meaning may ever be called
//! formatting or comments. Every case that changes the program expects `code`.
//!
//! The corpus (the donor's `add(...)` calls) is `tests/fixtures/semantic-noise-corpus.json`, extracted once with a
//! script outside the repo: it evaluated the donor's `add(...)` lines as written and stored each case with the hunks
//! jsdiff 9.0.0's `structuredPatch` (the donor's diff, three lines of context) gives it, so the corpus reads the
//! donor's own hunks. The other tests build hunks with `similar` (`hunks_of`), with an ambiguous run slid down to
//! jsdiff's cut (`support/slid_hunks.rs`); they assert the hunk count where the donor did.
//!
//! The donor's corpus ran one test per case; here one test runs them all and lists every failing case.

#[path = "support/slid_hunks.rs"]
mod slid_hunks;
mod support;

use std::collections::HashMap;

use anvil_core::code::import_noise::{WithImports, noise};
use anvil_core::code::semantic_noise::*;
use anvil_core::code::syntax_scope::SyntaxLanguage;
use anvil_core::diff::gaps::{DiffRow, GapHunk, RowKind, Side, parse_patch};
use anvil_core::diff::quiet_changes::{
    DEFAULT_QUIET_TOGGLES, QuietToggles, noise_filter_of, quiet_header, toggled_quiet_changes,
};
use regex::Regex;
use serde::Deserialize;

/// The hunks of a diff of two texts, with `context` unchanged lines around each change, as a host's patches have.
fn hunks_of(before: &str, after: &str, context: usize) -> Vec<GapHunk> {
    let diff = similar::TextDiff::from_lines(before, after);
    slid_hunks::slid(parse_patch(
        &diff.unified_diff().context_radius(context).to_string(),
    ))
}
/// Each change block's kind, in order.
fn kinds_with(
    language: SyntaxLanguage,
    before: &str,
    after: &str,
    context: usize,
) -> Vec<NoiseKind> {
    let hunks = hunks_of(before, after, context);
    assert!(!hunks.is_empty(), "The texts must differ");
    noise(language, after, &hunks, WithImports::None)
        .blocks
        .iter()
        .map(|b| b.kind)
        .collect()
}
fn kinds(language: SyntaxLanguage, before: &str, after: &str) -> Vec<NoiseKind> {
    kinds_with(language, before, after, 3)
}
fn lines(rows: &[&str]) -> String {
    format!("{}\n", rows.join("\n"))
}
fn row(kind: RowKind, text: &str) -> DiffRow {
    DiffRow {
        kind,
        text: text.into(),
    }
}
fn hunk(old_start: i64, new_start: i64, rows: Vec<DiffRow>) -> GapHunk {
    GapHunk {
        old_start,
        new_start,
        rows,
        no_eof_old: false,
        no_eof_new: false,
    }
}
use NoiseKind::*;

// ── The corpus ──────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct CorpusRow {
    #[serde(rename = "type")]
    kind: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CorpusHunk {
    old_start: i64,
    new_start: i64,
    rows: Vec<CorpusRow>,
}
#[derive(Deserialize)]
struct Case {
    language: String,
    name: String,
    after: String,
    expected: Vec<String>,
    hunks: Vec<CorpusHunk>,
}
fn corpus() -> Vec<Case> {
    serde_json::from_str(&support::read_fixture_str("semantic-noise-corpus.json"))
        .expect("the corpus")
}
fn case_kinds(case: &Case) -> Vec<&'static str> {
    let language = SyntaxLanguage::parse(&case.language).expect("a language");
    let hunks: Vec<GapHunk> = case
        .hunks
        .iter()
        .map(|h| {
            let rows = h
                .rows
                .iter()
                .map(|r| {
                    let kind = match r.kind.as_str() {
                        "+" => RowKind::Add,
                        "-" => RowKind::Del,
                        _ => RowKind::Context,
                    };
                    row(kind, &r.text)
                })
                .collect();
            hunk(h.old_start, h.new_start, rows)
        })
        .collect();
    assert!(!hunks.is_empty(), "The texts must differ");
    noise(language, &case.after, &hunks, WithImports::None)
        .blocks
        .iter()
        .map(|b| b.kind.as_str())
        .collect()
}

#[test]
fn semantic_noise_corpus() {
    let cases = corpus();
    assert_eq!(cases.len(), 160);
    let mut failures = Vec::new();
    for case in &cases {
        let got = case_kinds(case);
        // A change of meaning may span more than one block; each of them is code.
        let ok = if case.expected == ["code"] {
            !got.is_empty() && got.iter().all(|k| *k == "code")
        } else {
            got == case.expected
        };
        if !ok {
            failures.push(format!(
                "{}: {}: got {got:?}, expected {:?}",
                case.language, case.name, case.expected
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failing:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn no_change_of_meaning_is_ever_filtered() {
    // A tally across the corpus, for the report: every `code` case stays code.
    let mut wrong = 0;
    for case in corpus() {
        for (i, kind) in case_kinds(&case).iter().enumerate() {
            if case.expected.get(i).unwrap_or(&case.expected[0]) == "code" && *kind != "code" {
                wrong += 1;
            }
        }
    }
    assert_eq!(wrong, 0);
}

// ── Across a file ───────────────────────────────────────────────────────────

#[test]
fn each_block_is_classified_alone_formatting_next_to_a_code_change_stays_formatting() {
    let rows: Vec<String> = (0..30).map(|i| format!("const v{i} = {i};")).collect();
    let before = format!("{}\n", rows.join("\n"));
    let after = before
        .replace("const v2 = 2;", "const  v2 = 2;")
        .replace("const v20 = 20;", "const v20 = 21;");
    assert_eq!(
        kinds(SyntaxLanguage::Typescript, &before, &after),
        vec![Whitespace, Code]
    );
}

#[test]
fn blocks_in_one_hunk_are_classified_apart() {
    let before = lines(&["a();", "b();", "c();", "d();", "e();"]);
    let after = lines(&["a( );", "b();", "c();", "d(1);", "e();"]);
    assert_eq!(hunks_of(&before, &after, 3).len(), 1);
    assert_eq!(
        kinds(SyntaxLanguage::Typescript, &before, &after),
        vec![Whitespace, Code]
    );
}

#[test]
fn a_change_that_regroups_the_code_around_it_makes_the_blocks_that_reach_it_code() {
    // Adding `.c()` regroups the whole chain, whose first lines are unchanged.
    let before = lines(&["const x = a", "  .b();", "f( 1 );"]);
    let after = lines(&["const x = a", "  .b()", "  .c();", "f(1);"]);
    let result = kinds_with(SyntaxLanguage::Typescript, &before, &after, 0);
    assert_eq!(result[0], Code);
}

#[test]
fn python_a_line_the_loop_takes_in_is_code_and_a_respaced_signature_further_down_is_formatting() {
    let filler: Vec<String> = (0..12).map(|i| format!("V{i} = {i}")).collect();
    let filler: Vec<&str> = filler.iter().map(String::as_str).collect();
    let side = |log: &str, signature: &str, body: &str| {
        let mut rows = vec![
            "def run(items):",
            "    for item in items:",
            "        total(item)",
            log,
            "",
        ];
        rows.extend(&filler);
        rows.extend(["", signature, body]);
        lines(&rows)
    };
    let before = side("    log(item)", "def other(a,b):", "    return a+b");
    let after = side("        log(item)", "def other(a, b):", "    return a + b");
    assert_eq!(
        kinds(SyntaxLanguage::Python, &before, &after),
        vec![Code, Whitespace]
    );
}

#[test]
fn yaml_a_key_that_leaves_its_mapping_is_code_and_a_respaced_value_further_down_is_formatting() {
    let filler: Vec<String> = (0..12).map(|i| format!("k{i}: {i}")).collect();
    let filler: Vec<&str> = filler.iter().map(String::as_str).collect();
    let side = |host: &str, retries: &str| {
        let mut rows = vec!["server:", "  port: 80", host];
        rows.extend(&filler);
        rows.push(retries);
        lines(&rows)
    };
    let before = side("  host: x", "retries:   3");
    let after = side("host: x", "retries: 3");
    assert_eq!(
        kinds(SyntaxLanguage::Yaml, &before, &after),
        vec![Code, Whitespace]
    );
}

#[test]
fn a_difference_in_unchanged_lines_that_no_block_reaches_makes_every_block_code() {
    // A string opened in the first block and closed in the second: the lines between change from code to text.
    let middle: Vec<String> = (0..10).map(|i| format!("f{i}();")).collect();
    let middle: Vec<&str> = middle.iter().map(String::as_str).collect();
    let side = |first: &str, last: &str| {
        let mut rows = vec![first];
        rows.extend(&middle);
        rows.push(last);
        lines(&rows)
    };
    let before = side("a( );", "b();");
    let after = side("a( ); const s = `", "b(); `;");
    let result = kinds(SyntaxLanguage::Typescript, &before, &after);
    assert!(result.iter().all(|k| *k == Code), "{result:?}");
}

#[test]
fn the_whole_patch_as_a_file_of_many_hunks_with_crlf_line_endings_matches_its_hunks() {
    let before = "a();\r\nb();\r\n";
    let after = "a( );\r\nb();\r\n";
    let hunks = hunks_of(before, after, 3);
    let blocks = noise(SyntaxLanguage::Typescript, after, &hunks, WithImports::None).blocks;
    assert_eq!(
        blocks.iter().map(|b| b.kind).collect::<Vec<_>>(),
        vec![Whitespace]
    );
}

#[test]
fn line_endings_alone_are_formatting() {
    let hunks = vec![hunk(
        1,
        1,
        vec![row(RowKind::Del, "a();\r"), row(RowKind::Add, "a();")],
    )];
    let blocks = noise(
        SyntaxLanguage::Typescript,
        "a();\n",
        &hunks,
        WithImports::None,
    )
    .blocks;
    assert_eq!(
        blocks.iter().map(|b| b.kind).collect::<Vec<_>>(),
        vec![Whitespace]
    );
}

#[test]
fn hunks_that_do_not_match_the_text_are_code() {
    let hunks = vec![hunk(
        1,
        1,
        vec![row(RowKind::Del, "a();"), row(RowKind::Add, "b( );")],
    )];
    let blocks = noise(
        SyntaxLanguage::Typescript,
        "c();\n",
        &hunks,
        WithImports::None,
    )
    .blocks;
    assert_eq!(
        blocks
            .iter()
            .map(|b| (b.kind, b.reason))
            .collect::<Vec<_>>(),
        vec![(Code, Some("mismatch"))]
    );
}

#[test]
fn an_explanation_topics_subset_of_hunks_is_compared_with_everything_else_as_it_is_now() {
    let rows: Vec<String> = (0..20).map(|i| format!("f{i}();")).collect();
    let before = format!("{}\n", rows.join("\n"));
    let after = before
        .replace("f1();", "f1( );")
        .replace("f15();", "g15();");
    let all = hunks_of(&before, &after, 3);
    assert_eq!(all.len(), 2);
    // Only the first hunk: the old text keeps the second change.
    let first = noise(
        SyntaxLanguage::Typescript,
        &after,
        &all[..1],
        WithImports::None,
    )
    .blocks;
    assert_eq!(
        first.iter().map(|b| b.kind).collect::<Vec<_>>(),
        vec![Whitespace]
    );
    let second = noise(
        SyntaxLanguage::Typescript,
        &after,
        &all[1..],
        WithImports::None,
    )
    .blocks;
    assert_eq!(
        second.iter().map(|b| b.kind).collect::<Vec<_>>(),
        vec![Code]
    );
}

// ── Helpers ─────────────────────────────────────────────────────────────────

#[test]
fn change_blocks_keep_the_hunks_line_numbers() {
    let blocks = change_blocks(&[hunk(
        10,
        12,
        vec![
            row(RowKind::Context, "a"),
            row(RowKind::Del, "b"),
            row(RowKind::Add, "B"),
            row(RowKind::Add, "C"),
            row(RowKind::Context, "d"),
            row(RowKind::Add, "e"),
        ],
    )]);
    assert_eq!(
        blocks,
        vec![
            ChangeBlock {
                old_start: 11,
                old_count: 1,
                new_start: 13,
                new_count: 2
            },
            ChangeBlock {
                old_start: 13,
                old_count: 0,
                new_start: 16,
                new_count: 1
            },
        ]
    );
}

#[test]
fn the_old_text_is_the_new_one_with_the_hunks_undone() {
    let texts = comparison_texts(
        "a\nB\nc\n",
        &[hunk(
            2,
            2,
            vec![row(RowKind::Del, "b"), row(RowKind::Add, "B")],
        )],
    );
    assert_eq!(
        texts,
        Some(ComparisonTexts {
            before: "a\nb\nc\n".into(),
            after: "a\nB\nc\n".into(),
            blocks: vec![SideBlock {
                old_row: 1,
                old_count: 1,
                new_row: 1,
                new_count: 1
            }],
        })
    );
}

fn f(whitespace: bool, formatting: bool, comments: bool) -> NoiseFilter {
    NoiseFilter {
        whitespace,
        formatting,
        comments,
        ..NO_NOISE_FILTER
    }
}

#[test]
fn each_kind_hides_by_its_own_toggle_formatting_hides_whitespace_too_mixed_kinds_need_both_toggles()
{
    assert!(hidden(Some(Whitespace), &f(true, false, false)));
    assert!(
        hidden(Some(Whitespace), &f(false, true, false)),
        "Formatting includes whitespace"
    );
    assert!(
        !hidden(Some(Formatting), &f(true, false, false)),
        "Whitespace does not include formatting"
    );
    assert!(hidden(Some(Formatting), &f(false, true, false)));
    assert!(!hidden(Some(Comments), &f(true, true, false)));
    assert!(hidden(Some(Comments), &f(false, false, true)));
    assert!(!hidden(Some(WhitespaceComments), &f(true, false, false)));
    assert!(hidden(Some(WhitespaceComments), &f(true, false, true)));
    assert!(!hidden(Some(FormattingComments), &f(true, false, true)));
    assert!(hidden(Some(FormattingComments), &f(false, true, true)));
    assert!(!hidden(Some(Code), &f(true, true, true)));
    assert!(!hidden(None, &f(true, true, true)));
}

#[test]
fn a_hunk_is_hidden_only_when_every_block_in_it_is() {
    let h = hunk(
        1,
        1,
        vec![
            row(RowKind::Del, "a"),
            row(RowKind::Add, "a "),
            row(RowKind::Context, "b"),
            row(RowKind::Del, "c"),
            row(RowKind::Add, "d"),
        ],
    );
    let mut both = HashMap::from([(block_key(1, 1), Formatting), (block_key(3, 3), Code)]);
    let filter = NoiseFilter {
        formatting: true,
        ..NO_NOISE_FILTER
    };
    let mixed = hunk_noise(&h, &both, &filter);
    assert!(!mixed.hidden);
    assert_eq!(mixed.lines, vec![(Side::Before, 1), (Side::After, 1)]);
    both.insert(block_key(3, 3), Formatting);
    assert!(hunk_noise(&h, &both, &filter).hidden);
    assert!(!hunk_noise(&h, &HashMap::new(), &filter).hidden);
}

fn block(
    old_start: i64,
    old_count: i64,
    new_start: i64,
    new_count: i64,
    kind: NoiseKind,
) -> NoiseBlock {
    NoiseBlock {
        old_start,
        old_count,
        new_start,
        new_count,
        kind,
        reason: None,
    }
}
const ALL: NoiseFilter = NoiseFilter {
    whitespace: true,
    formatting: true,
    comments: true,
    imports: true,
    sorted_imports: true,
};

#[test]
fn labels_and_stats_say_what_is_hidden() {
    assert_eq!(noise_label([Whitespace]), "Whitespace only");
    assert_eq!(noise_label([Formatting]), "Formatting only");
    assert_eq!(
        noise_label([Whitespace, Formatting]),
        "Formatting only",
        "Formatting includes whitespace"
    );
    assert_eq!(noise_label([Comments, Comments]), "Comments only");
    assert_eq!(
        noise_label([Formatting, Comments]),
        "Formatting and comments"
    );
    assert_eq!(noise_label([WhitespaceComments]), "Whitespace and comments");
    assert_eq!(
        noise_label([FormattingComments, Whitespace]),
        "Formatting and comments"
    );
    let blocks = vec![
        block(1, 2, 1, 3, Formatting),
        block(5, 1, 6, 1, Whitespace),
        block(9, 1, 10, 1, Code),
    ];
    let noise = file_noise(&blocks, &ALL);
    assert!(!noise.all);
    assert_eq!(noise.shown, 2);
    assert_eq!(
        noise_stat(&noise.lines).as_deref(),
        Some("5 formatting · 2 whitespace")
    );
    assert!(file_noise(&blocks[..2], &ALL).all);
    assert!(
        !file_noise(&blocks[..2], &ALL).reformatted,
        "Two small hunks are not a formatter run"
    );
    let many: Vec<NoiseBlock> = (0..4)
        .map(|i| block(i * 10 + 1, 1, i * 10 + 1, 1, Whitespace))
        .collect();
    assert!(file_noise(&many, &ALL).reformatted);
    let mut with_comment = many.clone();
    with_comment.push(NoiseBlock {
        old_start: 90,
        new_start: 90,
        kind: Comments,
        ..many[0].clone()
    });
    assert!(
        !file_noise(&with_comment, &ALL).reformatted,
        "Comments are not a formatter run"
    );
    assert!(!file_noise(&[], &ALL).all);
}

// ── Imports ─────────────────────────────────────────────────────────────────

#[test]
fn imports_hide_only_by_their_own_toggle_and_are_never_layout_or_comments() {
    let f = |imports: bool| NoiseFilter {
        whitespace: true,
        formatting: true,
        comments: true,
        imports,
        sorted_imports: true,
    };
    assert!(
        !hidden(Some(Imports), &f(false)),
        "Every other toggle on does not hide imports"
    );
    assert!(hidden(
        Some(Imports),
        &NoiseFilter {
            imports: true,
            ..NO_NOISE_FILTER
        }
    ));
    // Sorted imports have a switch of their own.
    let sorted = NoiseFilter {
        sorted_imports: true,
        ..NO_NOISE_FILTER
    };
    assert!(hidden(Some(SortedImports), &sorted) && !hidden(Some(Imports), &sorted));
    assert!(!hidden(
        Some(SortedImports),
        &NoiseFilter {
            sorted_imports: false,
            ..ALL
        }
    ));
    assert_eq!(
        noise_label([Imports, SortedImports]),
        "Imports and sorted imports"
    );
    assert_eq!(noise_label([Imports]), "Imports only");
    assert_eq!(noise_label([Formatting, Imports]), "Formatting and imports");
    assert_eq!(
        noise_label([WhitespaceComments, Imports]),
        "Whitespace, comments and imports"
    );
    let blocks = vec![block(1, 0, 1, 2, Imports), block(9, 1, 11, 1, Whitespace)];
    let noise = file_noise(&blocks, &f(true));
    assert_eq!(
        noise.lines,
        NoiseLines {
            whitespace: 2,
            formatting: 0,
            comments: 0,
            imports: 2,
            sorted_imports: 0,
        }
    );
    assert!(!noise.reformatted, "Imports are not a formatter run");
    assert_eq!(
        noise_stat(&noise.lines).as_deref(),
        Some("2 whitespace · 2 imports")
    );
    assert_eq!(
        quiet_header(&file_noise(&blocks[..1], &f(true)), 2, 0).text,
        "Imports only"
    );
    assert_eq!(
        quiet_header(&file_noise(&blocks[..1], &f(true)), 2, 0).kind,
        QuietPart::Imports
    );
    assert_eq!(
        file_noise(&blocks, &f(false)).shown,
        2,
        "With the toggle off, the import lines show"
    );
    assert_eq!(
        quiet_kind([Imports, Whitespace]),
        QuietPart::Whitespace,
        "Layout leads"
    );
    assert_eq!(quiet_kind([Imports]), QuietPart::Imports);
    let mixed = quiet_header(&file_noise(&blocks, &f(true)), 3, 1);
    assert_eq!(mixed.text, "Whitespace and imports");
    let each = Regex::new(r"Whitespace: .*syntax is the same.* Imports: Names added from modules the file already imports").unwrap();
    assert!(each.is_match(&mixed.title), "Each part says its own why");
    assert!(
        !quiet_header(&file_noise(&blocks[..1], &f(true)), 2, 0)
            .title
            .contains("syntax"),
        "Imports never claim the syntax is the same"
    );
}

// ── Settings and words ──────────────────────────────────────────────────────

fn toggles(
    whitespace: Option<bool>,
    formatting: Option<bool>,
    comments: Option<bool>,
    imports: Option<bool>,
) -> QuietToggles {
    QuietToggles {
        hide_whitespace: whitespace,
        hide_formatting: formatting,
        hide_comments: comments,
        hide_imports: imports,
        hide_sorted_imports: Some(false),
    }
}
fn filter(whitespace: bool, formatting: bool, comments: bool, imports: bool) -> NoiseFilter {
    NoiseFilter {
        whitespace,
        formatting,
        comments,
        imports,
        sorted_imports: false,
    }
}

#[test]
fn saved_preferences_from_before_formatting_had_its_own_toggle_keep_hiding_what_they_hid() {
    assert_eq!(
        noise_filter_of(None),
        filter(true, true, false, false),
        "Defaults: imports shown"
    );
    assert_eq!(
        noise_filter_of(Some(&toggles(Some(false), None, None, None))),
        filter(false, false, false, false),
        "Whitespace off meant formatting off"
    );
    assert_eq!(
        noise_filter_of(Some(&toggles(Some(true), None, Some(true), None))),
        filter(true, true, true, false)
    );
    assert_eq!(
        noise_filter_of(Some(&toggles(Some(true), Some(false), None, None))),
        filter(true, false, false, false)
    );
    assert_eq!(
        noise_filter_of(Some(&toggles(Some(false), None, None, Some(true)))),
        filter(false, false, false, true)
    );
}

#[test]
fn w_hides_or_shows_every_quiet_change_and_brings_back_the_readers_own_choice() {
    let base = DEFAULT_QUIET_TOGGLES;
    let none = toggles(Some(false), Some(false), Some(false), Some(false));
    assert_eq!(toggled_quiet_changes(&base, None), none);
    let off = none;
    assert_eq!(
        toggled_quiet_changes(&off, None),
        toggles(Some(true), Some(true), Some(false), Some(false)),
        "Defaults"
    );
    let last = toggles(Some(true), Some(false), Some(true), None);
    assert_eq!(toggled_quiet_changes(&off, Some(last)), last);
    assert_eq!(
        toggled_quiet_changes(
            &QuietToggles {
                hide_imports: Some(true),
                ..off
            },
            None
        ),
        none,
        "Imports alone count as on"
    );
}

#[test]
fn number_spelling_reduces_to_the_value_only_where_the_language_makes_it_the_same() {
    use SyntaxLanguage::{Rust, Typescript};
    assert_eq!(
        number_text(Typescript, "1_000"),
        number_text(Typescript, "1000")
    );
    assert_eq!(
        number_text(Typescript, "0xFF"),
        number_text(Typescript, "255")
    );
    assert_eq!(
        number_text(Typescript, "1.50"),
        number_text(Typescript, "1.5")
    );
    assert_ne!(
        number_text(Typescript, "017"),
        number_text(Typescript, "17")
    );
    assert_ne!(
        number_text(Typescript, "10n"),
        number_text(Typescript, "10")
    );
    assert_eq!(number_text(Rust, "1_000U32"), "1000u32");
    assert_ne!(
        number_text(Rust, "1.50"),
        number_text(Rust, "1.5"),
        "Only JavaScript reduces to the value"
    );
}

#[test]
fn a_file_header_names_a_whole_quiet_file_or_gives_the_codes_own_counts_first() {
    let run: Vec<NoiseBlock> = (0..4)
        .map(|i| block(i * 10 + 1, 1, i * 10 + 1, 1, Formatting))
        .collect();
    assert_eq!(
        quiet_header(&file_noise(&run, &ALL), 4, 4).text,
        "Reformatted"
    );
    let one = vec![block(1, 1, 1, 1, Whitespace)];
    assert_eq!(
        quiet_header(&file_noise(&one, &ALL), 1, 1).text,
        "Whitespace only"
    );
    let mut mixed = one.clone();
    mixed.push(block(9, 2, 9, 3, Code));
    let header = quiet_header(&file_noise(&mixed, &ALL), 4, 3);
    assert_eq!(header.code, Some((3, 2)));
    assert_eq!(header.text, "2 whitespace");
}
