//! Quiet changes (#396): whitespace-only, formatting-only and comment-only changes, from the two sides' syntax trees.
//! Ported from the donor's `lib/semantic-noise.ts`.
//!
//! A diff's unit here is a change block: a run of added and deleted lines with no unchanged line between them. A
//! hunk holds one or more; a view that joins hunks (a revealed gap) still shows the same blocks. Each block is
//! - `whitespace` when both sides have the same tokens as written, in the same tree: only indentation, line breaks,
//!   spaces and blank lines differ;
//! - `formatting` when the tokens differ only by the equivalences below, which a formatter writes;
//! - `comments` when the code is the same as written and only comments differ (doc comments too), at the same layout;
//! - `whitespace-comments` and `formatting-comments` when comments differ along with whitespace or formatting;
//! - `code` otherwise, and whenever the comparison is in doubt.
//! - `imports` only when the caller asks for it, in place of `code`: a block of a hunk that only widens imports the
//!   file already has, by Reduce noise's rule (`import_only_hunk`, `import_noise.rs`).
//!
//! The comparison is structural: each tree is read as a sequence of events (a node opens, a token, the node closes),
//! with comments left out, once with the equivalences and once as written. Comparing structure as well as tokens is
//! what keeps whitespace-sensitive languages safe: a Python line that changes indentation changes which `block` holds
//! it, a YAML key that changes indentation changes which mapping holds it, and a JavaScript line break after `return`
//! changes the statements. Those trees differ, so the block is code. When the two whole files read the same, every
//! block is quiet, however the line diff paired their lines.
//!
//! Safeguards, so that a quiet label is never wrong:
//! - Either side with a parse error (an ERROR or MISSING node anywhere) makes every block code.
//! - Strings, template strings, regexes, characters and YAML scalars are compared whole, as written: a change of
//!   whitespace inside one is a change of the program. Text inside a node that no child covers is compared too.
//! - A string or other token across a block's edge makes every block it reaches code once the string changed.
//! - The unchanged lines between blocks must give the same events on both sides. Where they do not (a change made a
//!   comment swallow code, or regrouped the code around it), the blocks whose nodes reach the difference are code, and
//!   if no block reaches it, every block is.
//! - Comments that tools read are code: `//go:build`, `// +build`, `@ts-ignore`, `/// <reference …>`, `# type:`,
//!   `eslint-disable`, `prettier-ignore`, and the like.
//! - Import order is never formatting: a module can run code when it is imported.
//!
//! Equivalences (formatting), each exact in its grammar; FLATTEN and `optional` hold the structural ones:
//! - A trailing comma before `)`, `]`, `}` or `>` in argument, parameter, array, object, import, type and pattern lists,
//!   per language, and in tuples of two or more. Never in a one-element tuple, a Python subscript, or a macro.
//! - Single or double quotes around a simple string in JavaScript, TypeScript and Python (no escapes, no quotes inside,
//!   no prefix), and around a simple quoted YAML scalar. JSX text as React reads it.
//! - Number spelling: digit separators, letter case, and in JavaScript the value (`1.50` is `1.5`).
//! - JavaScript and TypeScript: optional `;`, parentheses where they group nothing, one arrow parameter's parentheses,
//!   a union's leading `|`, braces around one statement. Python: parentheses around a whole value. Rust: a match arm's or
//!   closure's `{ expr }`, a match arm's `,`. Java and C#: braces around one statement.
//! - A Python docstring (a string alone as the first statement of a module, class or function) is a doc comment.
//!
//! The donor ran the wasm runtime in a worker; Anvil links the same grammar versions natively. Offsets are UTF-8 bytes,
//! not UTF-16 units, so `SUMMARY_MIN` and the summarised length count bytes: both sides count alike. JavaScript's
//! number value (`numberText`) is printed by Rust's shortest round-trip `f64` form, not `String(number)`: equal values
//! still print alike and different ones differ, which is all the comparison reads.
//!
//! Not ported here: `formattingEquivalent` (only the merge-conflict checks use it; a later group). The donor's
//! `scripts/noise-audit.ts` (a formatter and mutation audit over real code) is a script, not a module.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;
use tree_sitter::{InputEdit, Node, Parser, Point, Tree};

use crate::code::syntax_scope::SyntaxLanguage;
use crate::diff::gaps::{DiffRow, GapHunk, RowKind, Side};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoiseKind {
    Whitespace,
    Formatting,
    Comments,
    WhitespaceComments,
    FormattingComments,
    Imports,
    /// Imports that only changed order (`import_order.rs`).
    SortedImports,
    Code,
}

impl NoiseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Whitespace => "whitespace",
            Self::Formatting => "formatting",
            Self::Comments => "comments",
            Self::WhitespaceComments => "whitespace-comments",
            Self::FormattingComments => "formatting-comments",
            Self::Imports => "imports",
            Self::SortedImports => "sorted-imports",
            Self::Code => "code",
        }
    }
}

/// A run of changed lines. Starts are 1-based line numbers; a side with no lines names the line its change sits before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeBlock {
    pub old_start: i64,
    pub old_count: i64,
    pub new_start: i64,
    pub new_count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoiseBlock {
    pub old_start: i64,
    pub old_count: i64,
    pub new_start: i64,
    pub new_count: i64,
    pub kind: NoiseKind,
    /// Why a block is code, for tests and diagnostics: `tokens`, `context`, `edge`, `parse-error`, `mismatch`, `safety`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

impl NoiseBlock {
    fn of(block: ChangeBlock, kind: NoiseKind, reason: Option<&'static str>) -> Self {
        NoiseBlock {
            old_start: block.old_start,
            old_count: block.old_count,
            new_start: block.new_start,
            new_count: block.new_count,
            kind,
            reason,
        }
    }
}

/// The change blocks of a diff's hunks, in order.
pub fn change_blocks(hunks: &[GapHunk]) -> Vec<ChangeBlock> {
    let mut blocks: Vec<ChangeBlock> = Vec::new();
    for hunk in hunks {
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        let mut open = false;
        for row in &hunk.rows {
            if row.kind == RowKind::Context {
                open = false;
                old_line += 1;
                new_line += 1;
                continue;
            }
            if !open {
                blocks.push(ChangeBlock {
                    old_start: old_line,
                    old_count: 0,
                    new_start: new_line,
                    new_count: 0,
                });
                open = true;
            }
            let block = blocks.last_mut().expect("an open block");
            if row.kind == RowKind::Del {
                block.old_count += 1;
                old_line += 1;
            } else {
                block.new_count += 1;
                new_line += 1;
            }
        }
    }
    blocks
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// A patch as hunks of rows, for a file whose diff is not on screen (prefetch). None for no patch.
pub fn patch_hunks(patch: Option<&str>) -> Option<Vec<GapHunk>> {
    static HEADER: OnceLock<Regex> = OnceLock::new();
    let patch = patch.filter(|p| !p.is_empty())?;
    let mut hunks: Vec<GapHunk> = Vec::new();
    for line in patch.split('\n') {
        if let Some(header) =
            regex(&HEADER, r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").captures(line)
        {
            // A side with no lines names the line before the change, as in `@@ -5,0 +6,2 @@`.
            let number = |i: usize| header[i].parse::<i64>().unwrap_or(0);
            let empty = |i: usize| header.get(i).is_some_and(|m| m.as_str() == "0");
            hunks.push(GapHunk {
                old_start: number(1) + i64::from(empty(2)),
                new_start: number(3) + i64::from(empty(4)),
                rows: Vec::new(),
                no_eof_old: false,
                no_eof_new: false,
            });
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        let kind = match line.chars().next() {
            Some(' ') => RowKind::Context,
            Some('+') => RowKind::Add,
            Some('-') => RowKind::Del,
            _ => continue,
        };
        hunk.rows.push(DiffRow {
            kind,
            text: line[1..].to_string(),
        });
    }
    (!hunks.is_empty()).then_some(hunks)
}

/// A block's identity in a view, by where it starts on both sides.
pub fn block_key(old_start: i64, new_start: i64) -> String {
    format!("{old_start},{new_start}")
}

/// Every block's identity, for a cache key: blocks are the same whatever context the view shows around them.
pub fn blocks_signature(blocks: &[ChangeBlock]) -> String {
    blocks
        .iter()
        .map(|b| {
            format!(
                "{},{},{},{}",
                b.old_start, b.old_count, b.new_start, b.new_count
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

const BOM: char = '\u{feff}';
fn clean(line: &str, first: bool) -> String {
    let mut text = line.strip_suffix('\r').unwrap_or(line);
    if first {
        text = text.strip_prefix(BOM).unwrap_or(text);
    }
    text.to_string()
}

/// Where each block sits in the two texts the comparison parses, by 0-based row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SideBlock {
    pub old_row: usize,
    pub old_count: usize,
    pub new_row: usize,
    pub new_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonTexts {
    pub before: String,
    pub after: String,
    pub blocks: Vec<SideBlock>,
}

/// The two texts to compare, from the new side and the hunks: the old text is the new one with each hunk's change
/// undone, so the lines between hunks are the same on both sides by construction. Hunks that are some of a file's (an
/// Explanation topic's) undo only their own changes, so each block is compared with everything else as it is now.
/// Line endings and a byte order mark are left out on both sides: they are whitespace. None when the hunks do not
/// match the text.
pub fn comparison_texts(after: &str, hunks: &[GapHunk]) -> Option<ComparisonTexts> {
    let mut lines: Vec<&str> = after.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let new_lines: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| clean(line, i == 0))
        .collect();
    let new_line = |next: i64| -> Option<&String> {
        if next < 1 {
            None
        } else {
            new_lines.get((next - 1) as usize)
        }
    };
    let mut old_lines: Vec<String> = Vec::new();
    let mut blocks: Vec<SideBlock> = Vec::new();
    let mut next: i64 = 1; // The next new line to copy.
    for hunk in hunks {
        if hunk.new_start < next {
            return None;
        }
        while next < hunk.new_start {
            old_lines.push(new_line(next)?.clone());
            next += 1;
        }
        let mut open = false;
        for row in &hunk.rows {
            let text = clean(&row.text, next == 1 && row.kind != RowKind::Del);
            if row.kind == RowKind::Context {
                open = false;
                if new_line(next) != Some(&text) {
                    return None;
                }
                old_lines.push(text);
                next += 1;
                continue;
            }
            if !open {
                blocks.push(SideBlock {
                    old_row: old_lines.len(),
                    old_count: 0,
                    new_row: (next - 1) as usize,
                    new_count: 0,
                });
                open = true;
            }
            if row.kind == RowKind::Del {
                old_lines.push(clean(&row.text, old_lines.is_empty()));
                blocks.last_mut()?.old_count += 1;
            } else {
                if new_line(next) != Some(&text) {
                    return None;
                }
                blocks.last_mut()?.new_count += 1;
                next += 1;
            }
        }
    }
    while next <= new_lines.len() as i64 {
        old_lines.push(new_lines[(next - 1) as usize].clone());
        next += 1;
    }
    let joined = |lines: &[String]| {
        if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", lines.join("\n"))
        }
    };
    Some(ComparisonTexts {
        before: joined(&old_lines),
        after: joined(&new_lines),
        blocks,
    })
}

// ── Per-language rules ──────────────────────────────────────────────────────

pub const COMMENTS: [&str; 6] = [
    "comment",
    "line_comment",
    "block_comment",
    "html_comment",
    "doc_comment",
    "multiline_comment",
];
/// Extras that only join lines. Python's `\` continuation changes nothing once the tree is the same.
const LAYOUT_EXTRAS: [&str; 1] = ["line_continuation"];

pub(crate) const STRINGS: [&str; 15] = [
    "string",
    "template_string",
    "string_literal",
    "raw_string_literal",
    "char_literal",
    "character_literal",
    "rune_literal",
    "interpreted_string_literal",
    "verbatim_string_literal",
    "interpolated_string_expression",
    "interpolated_verbatim_string_expression",
    "text_block",
    "regex",
    "jsx_text",
    "heredoc_body",
];
/// Nodes compared whole, as written.
fn atom(language: SyntaxLanguage, kind: &str) -> bool {
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx | Javascript | Rust | Go | Java | Csharp => STRINGS.contains(&kind),
        Python => STRINGS.contains(&kind) || kind == "concatenated_string",
        Json => kind == "string",
        Yaml => [
            "double_quote_scalar",
            "single_quote_scalar",
            "block_scalar",
            "plain_scalar",
            "alias",
            "anchor",
            "tag",
        ]
        .contains(&kind),
    }
}

const SCRIPT_LISTS: [&str; 13] = [
    "arguments",
    "formal_parameters",
    "array",
    "object",
    "object_pattern",
    "array_pattern",
    "named_imports",
    "export_clause",
    "enum_body",
    "type_arguments",
    "type_parameters",
    "object_type",
    "tuple_type",
];
/// Parents in which a comma right before the closing bracket is optional and means nothing.
fn trailing_comma(language: SyntaxLanguage) -> &'static [&'static str] {
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx | Javascript => &SCRIPT_LISTS,
        Rust => &[
            "arguments",
            "parameters",
            "array_expression",
            "field_initializer_list",
            "field_declaration_list",
            "enum_variant_list",
            "use_list",
            "type_arguments",
            "type_parameters",
            "struct_pattern",
            "tuple_struct_pattern",
            "slice_pattern",
            "ordered_field_declaration_list",
        ],
        Go => &[
            "argument_list",
            "parameter_list",
            "literal_value",
            "type_arguments",
            "type_parameter_list",
        ],
        Python => &[
            "argument_list",
            "parameters",
            "list",
            "dictionary",
            "set",
            "import_from_statement",
        ],
        Java => &["array_initializer", "element_value_array_initializer"],
        Csharp => &[
            "initializer_expression",
            "enum_member_declaration_list",
            "collection_expression",
            "switch_expression",
        ],
        Json => &[],
        // YAML flow collections allow a comma before their closing bracket.
        Yaml => &["flow_sequence", "flow_mapping"],
    }
}

/// Rows a node read as one event must keep clear of, as running counts (`count[row]` rows guarded before `row`): next to
/// each block, the unchanged lines that repeat one of the block's lines, and one more. A line diff may pair such a line
/// with either copy, so the two sides could read the same node once whole and once token by token. Reading every node
/// there token by token keeps the two readings comparable.
fn guards(
    texts: &ComparisonTexts,
    blocks: &[SideBlock],
    old_rows: usize,
    new_rows: usize,
) -> (Vec<i64>, Vec<i64>) {
    let old_lines: Vec<&str> = texts.before.split('\n').collect();
    let new_lines: Vec<&str> = texts.after.split('\n').collect();
    let mut old_mark = vec![0u8; old_rows + 1];
    let mut new_mark = vec![0u8; new_rows + 1];
    for block in blocks {
        let mut own: HashSet<&str> = HashSet::new();
        for r in block.old_row..block.old_row + block.old_count {
            own.insert(old_lines.get(r).copied().unwrap_or("").trim());
        }
        for r in block.new_row..block.new_row + block.new_count {
            own.insert(new_lines.get(r).copied().unwrap_or("").trim());
        }
        let mark = |lines: &[&str], marks: &mut [u8], from: i64, step: i64| {
            let mut r = from;
            while r >= 0 && (r as usize) < lines.len() && own.contains(lines[r as usize].trim()) {
                marks[r as usize] = 1;
                r += step;
            }
            if r >= 0 && (r as usize) < marks.len() {
                marks[r as usize] = 1;
            }
        };
        mark(&old_lines, &mut old_mark, block.old_row as i64 - 1, -1);
        mark(
            &old_lines,
            &mut old_mark,
            (block.old_row + block.old_count) as i64,
            1,
        );
        mark(&new_lines, &mut new_mark, block.new_row as i64 - 1, -1);
        mark(
            &new_lines,
            &mut new_mark,
            (block.new_row + block.new_count) as i64,
            1,
        );
    }
    let counts = |marks: &[u8]| {
        let mut result = vec![0i64; marks.len() + 1];
        for r in 0..marks.len() {
            result[r + 1] = result[r] + i64::from(marks[r]);
        }
        result
    };
    (counts(&old_mark), counts(&new_mark))
}

/// Whether a node's text may start or end with a comment: a node read whole stands for its rows, while one read token
/// by token stands for its first and last code tokens' rows, and a comment at its edge would set the two apart. Any
/// comment marker on its first or last line counts.
fn comment_at_edge(text: &str, start: usize, end: usize) -> bool {
    let line_end = text[start..].find('\n').map_or(end, |i| start + i);
    let head = &text[start..end.min(line_end)];
    let last_break = text[..end].rfind('\n').map_or(0, |i| i + 1);
    let tail = &text[start.max(last_break)..end];
    static MARKER: OnceLock<Regex> = OnceLock::new();
    let marker = regex(&MARKER, r"//|/\*|\*/|#|<!--|-->");
    marker.is_match(head) || marker.is_match(tail)
}
/// Nodes this long or longer that lie wholly in unchanged lines are read as one event (see `read`).
const SUMMARY_MIN: usize = 32;
/// Tuples, where a trailing comma is optional once there are two elements: `(a, b,)` is `(a, b)`, but `(a,)` is a tuple
/// and `(a)` is not.
const TUPLES: [&str; 4] = ["tuple_expression", "tuple_pattern", "tuple_type", "tuple"];
const CLOSERS: [&str; 4] = [")", "]", "}", ">"];

/// Comments that tools read: changing one changes the build, the type check or the bundle.
pub fn directive() -> &'static Regex {
    static DIRECTIVE: OnceLock<Regex> = OnceLock::new();
    regex(
        &DIRECTIVE,
        r"^//go:|^//\s*\+build\b|^//export\s|^//line\s|@ts-(ignore|expect-error|nocheck|check)\b|^///\s*<(reference|amd)|@jsx(Runtime|ImportSource|Frag)?\b|#__PURE__|@__PURE__|webpackChunkName|^#\s*type:|^#\s*-\*-|^#!|^#\s*(pyright|mypy):|^#\s*(noqa|pylint)\b|eslint-disable|prettier-ignore|^#\s*yaml-language-server|#cgo\b|#include\b|sourceMappingURL|@vite-ignore|webpack(Ignore|Mode|Prefetch|Preload)|@flow\b|(istanbul|c8) ignore|\bnolint\b|NOLINT|pragma: ?no ?cover|fmt: ?(off|on|skip)\b|@formatter:(off|on)|biome-ignore|deno-lint-ignore|oxlint-disable|#\s*nosec\b|@(jest|vitest)-environment\b",
    )
}
/// JSDoc that type-checks JavaScript (`checkJs`): its types are code to the checker, so a change to one is code. Prose
/// in the same comment is a comment. TypeScript's own JSDoc types are ignored by its checker, so there it is prose.
fn jsdoc_types() -> &'static Regex {
    static JSDOC_TYPES: OnceLock<Regex> = OnceLock::new();
    regex(
        &JSDOC_TYPES,
        r"@(import|type|typedef|callback|template|satisfies|overload|implements|extends|augments|enum|this)\b|@(param|returns?|property|prop|arg|argument)\s*\{",
    )
}

/// JSX text as React and every JSX compiler read it (Babel's `cleanJSXElementLiteralChild`): each line is trimmed where
/// it meets a line break, lines with nothing left are dropped, and line breaks between the rest become one space. Text
/// that differs only in that layout is the same text on the page.
pub fn jsx_text(value: &str) -> String {
    let rows: Vec<&str> = value
        .split("\r\n")
        .flat_map(|r| r.split(['\n', '\r']))
        .collect();
    let mut last_non_empty = 0;
    for (i, row) in rows.iter().enumerate() {
        if row.chars().any(|c| c != ' ' && c != '\t') {
            last_non_empty = i;
        }
    }
    let mut result = String::new();
    for (i, row) in rows.iter().enumerate() {
        let spaced = row.replace('\t', " ");
        let mut trimmed = spaced.as_str();
        if i > 0 {
            trimmed = trimmed.trim_start_matches(' ');
        }
        if i < rows.len() - 1 {
            trimmed = trimmed.trim_end_matches(' ');
        }
        if trimmed.is_empty() {
            continue;
        }
        result.push_str(trimmed);
        if i != last_non_empty {
            result.push(' ');
        }
    }
    result
}

/// Numeric literals, by grammar: their spelling is formatting (`1_000`, `0xFF`, `1E3`), their value is not.
fn number(language: SyntaxLanguage, kind: &str) -> bool {
    use SyntaxLanguage::*;
    let kinds: &[&str] = match language {
        Typescript | Tsx | Javascript => &["number"],
        Rust => &["integer_literal", "float_literal"],
        Go => &["int_literal", "float_literal", "imaginary_literal"],
        Python => &["integer", "float"],
        Java => &[
            "decimal_integer_literal",
            "hex_integer_literal",
            "octal_integer_literal",
            "binary_integer_literal",
            "decimal_floating_point_literal",
            "hex_floating_point_literal",
        ],
        Csharp => &["integer_literal", "real_literal"],
        // JSON and YAML values are read by many parsers, some exact: their numbers stay as written.
        Json | Yaml => &[],
    };
    kinds.contains(&kind)
}

fn script(language: SyntaxLanguage) -> bool {
    matches!(
        language,
        SyntaxLanguage::Typescript | SyntaxLanguage::Tsx | SyntaxLanguage::Javascript
    )
}

/// JavaScript's `Number()` of a literal `number_text` already matched: a radix prefix or a decimal.
fn js_number(value: &str) -> f64 {
    let radix = match value.get(..2) {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => return value.parse::<f64>().unwrap_or(f64::NAN),
    };
    // shortcut: digits past 2^53 round at each step here, where JavaScript rounds once; such literals are rare.
    value[2..]
        .chars()
        .try_fold(0f64, |n, c| {
            c.to_digit(radix)
                .map(|d| n * f64::from(radix) + f64::from(d))
        })
        .unwrap_or(f64::NAN)
}

/// A number as compared. Digit separators go and letters are lower-cased in every language with numbers here: case never
/// changes a literal's value or type (`0XFF`, `1E3`, `10L`, `1F`). JavaScript's numbers are doubles, so their spelling
/// reduces to the value (`1.50` is `1.5`), except a legacy octal (`017`) and a BigInt, which keep their digits.
pub fn number_text(language: SyntaxLanguage, text: &str) -> String {
    static OCTAL: OnceLock<Regex> = OnceLock::new();
    static LITERAL: OnceLock<Regex> = OnceLock::new();
    let value = text.replace('_', "").to_lowercase();
    if !script(language) {
        return value;
    }
    if regex(&OCTAL, r"^0\d").is_match(&value) || value.ends_with('n') {
        return value;
    }
    if !regex(
        &LITERAL,
        r"^(0[xob][0-9a-f]+|(\d+\.?\d*|\.\d+)(e[+-]?\d+)?)$",
    )
    .is_match(&value)
    {
        return value;
    }
    let number = js_number(&value);
    if number.is_finite() {
        number.to_string()
    } else {
        value
    }
}

/// A string as compared: simple strings in quote-insensitive languages lose their quote style.
fn atom_text(language: SyntaxLanguage, kind: &str, text: &str) -> String {
    if kind == "jsx_text" {
        return jsx_text(text);
    }
    if (kind == "string" && (script(language) || language == SyntaxLanguage::Python))
        || ((kind == "double_quote_scalar" || kind == "single_quote_scalar")
            && language == SyntaxLanguage::Yaml)
    {
        // `^(['"])([^'"\\\n]*)\1$`, without a backreference.
        let quote = text.chars().next();
        if text.len() >= 2
            && matches!(quote, Some('\'' | '"'))
            && text.ends_with(quote.unwrap_or(' '))
        {
            let inner = &text[1..text.len() - 1];
            if !inner.contains(['\'', '"', '\\', '\n']) {
                return format!("\"{inner}\"");
            }
        }
    }
    text.to_string()
}
/// The node type a compared string goes by: YAML's two quoted scalars are one kind once their quotes are equal.
fn atom_type(kind: &str) -> &str {
    if kind == "single_quote_scalar" {
        "double_quote_scalar"
    } else {
        kind
    }
}

// ── Reading a tree ──────────────────────────────────────────────────────────

/// One event of a tree's reading. `seg` is the segment of the side it falls in; `a`–`b`, its node's rows.
#[derive(Clone, Debug)]
struct Event {
    sig: String,
    seg: i64,
    a: i64,
    b: i64,
}
#[derive(Clone, Debug)]
struct Comment {
    a: i64,
    b: i64,
    start: usize,
    end: usize,
    text: String,
}
/// A token that crosses a block's edge (a multi-line string): the segment it starts in, and the blocks it reaches.
struct Edge {
    seg: i64,
    blocks: Vec<usize>,
}
struct Reading {
    events: Vec<Event>,
    /// The same reading with no equivalence: every token as written, every node. Two sides with equal strict readings
    /// differ only in whitespace; equal readings but different strict ones, in formatting.
    strict: Vec<Event>,
    comments: Vec<Comment>,
    /// Tokens that cross a block's edge: they matter only when they changed, which the segment they start in shows.
    edges: Vec<Edge>,
}

/// Each row's segment: `2i + 1` inside block i, `2j` in the unchanged lines before block j (and after the last).
fn segments(rows: usize, blocks: &[(usize, usize)]) -> Vec<i64> {
    let mut seg = vec![0i64; rows + 1];
    let mut b = 0;
    for (row, slot) in seg.iter_mut().enumerate() {
        while b < blocks.len()
            && (if blocks[b].1 > 0 {
                blocks[b].0 + blocks[b].1 <= row
            } else {
                blocks[b].0 <= row
            })
        {
            b += 1;
        }
        let inside = b < blocks.len() && blocks[b].1 > 0 && row >= blocks[b].0;
        *slot = if inside {
            2 * b as i64 + 1
        } else {
            2 * b as i64
        };
    }
    seg
}

/// The delimiters a node drops when an equivalence leaves it out (see `flatten`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flat {
    Parens,
    Nothing,
    Braces,
    Lead(&'static str),
}
impl Flat {
    fn has(self, kind: &str) -> bool {
        match self {
            Flat::Parens => kind == "(" || kind == ")",
            Flat::Nothing => false,
            Flat::Braces => kind == "{" || kind == "}",
            Flat::Lead(lead) => kind == lead,
        }
    }
}

struct Frame<'a> {
    kind: &'a str,
    /// The index of its enter event in `events`; none for a flattened node.
    enter: Option<usize>,
    strict_enter: usize,
    first: i64,
    last_row: i64,
    /// End of the last child, for text no child covers.
    covered: usize,
    end: usize,
    /// A comma held back until the next sibling shows whether it is trailing.
    comma: Option<Event>,
    /// The previous non-comment sibling was a named node.
    after_named: bool,
    /// The first non-comment child is still to come: a Python docstring is the first statement.
    first_child: bool,
    parent_type: &'a str,
    /// An equivalence leaves this node out (FLATTEN): no events of its own, and these delimiters among its children.
    flat: Option<Flat>,
    /// A one-parameter arrow function's parentheses are left out: so is its parameter's wrapper.
    flat_parameter: bool,
    /// Children seen so far, for a delimiter that only counts as the first child.
    children: usize,
    /// Named children seen so far: a tuple of two or more may end in a comma.
    named: usize,
}

struct Reader<'a> {
    text: &'a str,
    seg: &'a [i64],
    events: Vec<Event>,
    strict: Vec<Event>,
    comments: Vec<Comment>,
    edges: Vec<Edge>,
    stack: Vec<Frame<'a>>,
}

impl<'a> Reader<'a> {
    fn seg_of(&self, row: i64) -> i64 {
        let last = self.seg.len() - 1;
        self.seg[(row.max(0) as usize).min(last)]
    }
    fn push_strict(&mut self, sig: String, a: i64) -> usize {
        let seg = self.seg_of(a);
        self.strict.push(Event { sig, seg, a, b: a });
        self.strict.len() - 1
    }
    /// A token's rows go to the innermost open node; each node hands its rows to its parent when it closes.
    fn touch(&mut self, row: i64, end_row: i64) {
        if let Some(frame) = self.stack.last_mut() {
            if frame.first < 0 {
                frame.first = row;
            }
            frame.last_row = end_row;
        }
    }
    fn push(&mut self, sig: String, a: i64, b: i64, closer: bool) -> usize {
        if let Some(comma) = self.stack.last_mut().and_then(|f| f.comma.take()) {
            // A comma right before a closing bracket is the trailing comma the list allows.
            if !closer {
                self.events.push(comma);
            }
        }
        let seg = self.seg_of(a);
        self.events.push(Event { sig, seg, a, b });
        self.events.len() - 1
    }
    fn leaf(&mut self, kind: &str, value: &str, a: i64, b: i64, raw: Option<String>) {
        let sig = format!("{kind}\u{0}{value}");
        self.push_strict(raw.unwrap_or_else(|| sig.clone()), a);
        let (from, to) = (self.seg_of(a), self.seg_of(b));
        if from != to {
            let reached = (from..=to)
                .filter(|s| s % 2 == 1)
                .map(|s| ((s - 1) / 2) as usize)
                .collect();
            self.edges.push(Edge {
                seg: from,
                blocks: reached,
            });
        }
        self.push(sig, a, b, CLOSERS.contains(&kind));
        self.touch(a, b);
    }
    fn gap(&mut self, from: usize, to: usize, row: i64) {
        if to <= from {
            return;
        }
        let between = &self.text[from..to];
        let blank = between.chars().all(|c| {
            matches!(
                c,
                ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{b}' | '\u{feff}' | '\u{a0}'
            )
        });
        if blank {
            return;
        }
        if between.chars().any(|c| !c.is_whitespace()) {
            let squashed = between.split_whitespace().collect::<Vec<_>>().join(" ");
            self.leaf("\u{1}text", &squashed, row, row, None);
        }
    }
    /// Closes a node (already off the stack): text no child covered, a held comma, its exit events, and its rows handed
    /// to its parent.
    fn close_frame(&mut self, frame: Frame<'a>) {
        self.gap(frame.covered, frame.end, frame.last_row.max(0));
        if let Some(comma) = frame.comma {
            self.events.push(comma);
        }
        if frame.first < 0 {
            self.strict.remove(frame.strict_enter);
        } else {
            let seg = self.seg_of(frame.first);
            self.strict[frame.strict_enter].seg = seg;
            let seg = self.seg_of(frame.last_row);
            self.strict.push(Event {
                sig: "<".into(),
                seg,
                a: frame.first,
                b: frame.last_row,
            });
        }
        if let Some(enter) = frame.enter {
            if frame.first < 0 {
                // A node with no tokens (all comments, or empty): no events.
                self.events.remove(enter);
            } else {
                let seg = self.seg_of(frame.first);
                let event = &mut self.events[enter];
                event.a = frame.first;
                event.b = frame.last_row;
                event.seg = seg;
                let seg = self.seg_of(frame.last_row);
                self.events.push(Event {
                    sig: "<".into(),
                    seg,
                    a: frame.first,
                    b: frame.last_row,
                });
            }
        }
        if let Some(parent) = self.stack.last_mut() {
            parent.after_named = true;
            if frame.first >= 0 {
                if parent.first < 0 {
                    parent.first = frame.first;
                }
                parent.last_row = frame.last_row;
            }
        }
    }
}

fn read<'a>(
    tree: &'a Tree,
    text: &'a str,
    language: SyntaxLanguage,
    seg: &'a [i64],
    line_starts: &[usize],
    // Rows near a block a line diff could have paired either way: a node there is always read token by token.
    guarded: &[i64],
) -> Reading {
    let row_of = |index: usize| -> i64 { line_starts.partition_point(|&s| s <= index) as i64 - 1 };
    let last = seg.len() - 1;
    let seg_at = |row: i64| seg[(row as usize).min(last)];
    let guard_at = |row: i64| guarded[(row as usize).min(guarded.len() - 1)];
    let leaf_end = |row: i64, column: usize, start_row: i64| {
        if column == 0 && row > start_row {
            row - 1
        } else {
            row
        }
    };
    let mut r = Reader {
        text,
        seg,
        events: Vec::new(),
        strict: Vec::new(),
        comments: Vec::new(),
        edges: Vec::new(),
        stack: Vec::new(),
    };
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        let kind = node.kind();
        let (start, end) = (node.start_byte(), node.end_byte());
        let a = row_of(start);
        let end_row = row_of(end);
        let b = leaf_end(
            end_row,
            usize::from(line_starts[end_row as usize] != end),
            a,
        );
        let has_parent = !r.stack.is_empty();
        if let Some(covered) = r.stack.last().map(|p| p.covered) {
            r.gap(covered, start, a);
            let parent = r.stack.last_mut().expect("a parent");
            parent.covered = parent.covered.max(end);
        }
        let mut descend = false;
        // A node wholly in unchanged lines reads as one event, its type and length: its text is the same on both sides,
        // so a node there with the same type and length on the other side is the same subtree (as tree-sitter's own
        // incremental parsing assumes). A difference here still shows: the other side has another node, or none.
        // Short nodes, such as a closing bracket a trailing comma waits for, are read as usual. The node's last offset,
        // not its last line, decides: a node whose text ends with a line break (Go's statements and their blank lines)
        // touches the next line, which may be a block's.
        if has_parent
            && end - start >= SUMMARY_MIN
            && seg_at(a) % 2 == 0
            && seg_at(a) == seg_at(end_row)
            && !COMMENTS.contains(&kind)
            && !comment_at_edge(text, start, end)
            && guard_at(end_row + 1) == guard_at(a)
        {
            let parent = r.stack.last_mut().expect("a parent");
            parent.children += 1;
            parent.first_child = false;
            r.leaf(&format!("={kind}"), &(end - start).to_string(), a, b, None);
            r.stack.last_mut().expect("a parent").after_named = true;
            loop {
                if cursor.goto_next_sibling() {
                    break;
                }
                let Some(frame) = r.stack.pop() else {
                    break 'walk;
                };
                r.close_frame(frame);
                if !cursor.goto_parent() {
                    break 'walk;
                }
            }
            continue;
        }
        if let Some(parent) = r.stack.last_mut() {
            parent.children += 1;
            if TUPLES.contains(&parent.kind) && node.is_named() && !COMMENTS.contains(&kind) {
                parent.named += 1;
            }
        }
        let docstring = language == SyntaxLanguage::Python
            && kind == "expression_statement"
            && r.stack.last().is_some_and(|p| {
                p.first_child
                    && (p.kind == "module"
                        || (p.kind == "block"
                            && (p.parent_type == "function_definition"
                                || p.parent_type == "class_definition")))
            })
            && is_docstring(node);
        if COMMENTS.contains(&kind) || docstring {
            let value = &text[start..end];
            if !docstring
                && (directive().is_match(value.trim())
                    || (language == SyntaxLanguage::Javascript && jsdoc_types().is_match(value)))
            {
                r.leaf("\u{1}directive", value.trim(), a, b, None);
            } else {
                r.comments.push(Comment {
                    a,
                    b,
                    start,
                    end,
                    text: value.to_string(),
                });
            }
        } else {
            if let Some(parent) = r.stack.last_mut() {
                parent.first_child = false;
            }
            let parent_type = r.stack.last().map_or("", |p| p.kind);
            let flat = if flatten_candidate(language, kind) {
                r.stack
                    .last()
                    .and_then(|p| flatten(language, kind, p, node))
            } else {
                None
            };
            if LAYOUT_EXTRAS.contains(&kind) {
                // Joins two lines and nothing else.
            } else if atom(language, kind) {
                let written = &text[start..end];
                let value = atom_text(language, kind, written);
                // JSX text that is only layout is no child at all.
                if !value.is_empty() || kind != "jsx_text" {
                    r.leaf(
                        atom_type(kind),
                        &value,
                        a,
                        b,
                        Some(format!("{kind}\u{0}{written}")),
                    );
                } else {
                    r.push_strict(format!("{kind}\u{0}{written}"), a);
                }
                if let Some(parent) = r.stack.last_mut() {
                    parent.after_named = true;
                }
            } else if flat.is_some() && cursor.goto_first_child() {
                let strict_enter = r.push_strict(format!(">{kind}"), a);
                r.stack.push(Frame {
                    kind,
                    enter: None,
                    strict_enter,
                    first: -1,
                    last_row: -1,
                    covered: start,
                    end,
                    comma: None,
                    after_named: false,
                    first_child: true,
                    parent_type,
                    flat,
                    flat_parameter: kind == "formal_parameters",
                    children: 0,
                    named: 0,
                });
                descend = true;
            } else if cursor.goto_first_child() {
                let enter = r.push(format!(">{kind}"), a, a, false);
                let strict_enter = r.push_strict(format!(">{kind}"), a);
                r.stack.push(Frame {
                    kind,
                    enter: Some(enter),
                    strict_enter,
                    first: -1,
                    last_row: -1,
                    covered: start,
                    end,
                    comma: None,
                    after_named: false,
                    first_child: true,
                    parent_type,
                    flat: None,
                    flat_parameter: false,
                    children: 0,
                    named: 0,
                });
                descend = true;
            } else {
                let value = &text[start..end];
                let named = node.is_named();
                let trailing = trailing_comma(language);
                let optional_here = r.stack.last().is_some_and(|p| optional(language, kind, p));
                let held = kind == ","
                    && r.stack.last().is_some_and(|p| {
                        (trailing.contains(&p.kind) || (TUPLES.contains(&p.kind) && p.named >= 2))
                            && p.after_named
                    });
                if optional_here {
                    // A delimiter an equivalence leaves out (FLATTEN, optional): no event, and the rows stay.
                    r.push_strict(format!("{kind}\u{0}{value}"), a);
                } else if held {
                    // Held until the next sibling: dropped before a closing bracket.
                    r.push_strict(",\u{0},".into(), a);
                    let seg = r.seg_of(a);
                    let parent = r.stack.last_mut().expect("a parent");
                    let previous = parent.comma.replace(Event {
                        sig: ",\u{0},".into(),
                        seg,
                        a,
                        b: a,
                    });
                    if let Some(comma) = previous {
                        r.events.push(comma);
                    }
                    r.touch(a, a);
                } else if number(language, kind) {
                    r.leaf(
                        kind,
                        &number_text(language, value),
                        a,
                        b,
                        Some(format!("{kind}\u{0}{value}")),
                    );
                } else {
                    let shown = if value.chars().any(|c| !c.is_whitespace()) {
                        value
                    } else {
                        ""
                    };
                    r.leaf(kind, shown, a, b, None);
                }
                if let Some(parent) = r.stack.last_mut() {
                    parent.after_named = named;
                }
            }
        }
        if descend {
            continue;
        }
        // Up and along: close every frame that has no next sibling.
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            let Some(frame) = r.stack.pop() else {
                break 'walk;
            };
            r.close_frame(frame);
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    Reading {
        events: r.events,
        strict: r.strict,
        comments: r.comments,
        edges: r.edges,
    }
}

// Equivalences of structure, each exact in its grammar: the left side and the right side are one program.
// - JavaScript and TypeScript: `(expr)` where a whole expression goes (a return value, an initializer, an argument, an
//   arrow's body…) is `expr`: the tree already holds the grouping, and those places take the expression whole. Not
//   around a sequence (`a, b`). Around a JSX element, a name or a literal, anywhere. `(x) => …` is `x => …` for one
//   plain parameter. A union or intersection type's leading `|` or `&` (`| A | B`) is `A | B`. A `;` is left out
//   everywhere but a `for` header: where it ends a statement, the tree's statements already say so, and a `;` that
//   changes them (ASI) changes the tree.
// - Python: `(expr)` as a return value, an assigned value, an argument or a statement is `expr`.
// - Rust: a match arm's or closure's body `{ expr }` is `expr` (rustfmt writes one for the other), and a match arm's
//   `,` is optional.
// Redundant parentheses elsewhere stay: inside an operator they can change precedence, and `(a?.b).c` is not `a?.b.c`.
const SCRIPT_WHOLE: [&str; 16] = [
    "return_statement",
    "variable_declarator",
    "assignment_expression",
    "augmented_assignment_expression",
    "arrow_function",
    "jsx_expression",
    "arguments",
    "array",
    "pair",
    "template_substitution",
    "await_expression",
    "spread_element",
    "yield_expression",
    "throw_statement",
    "expression_statement",
    "export_statement",
];
const SCRIPT_PRIMARY: [&str; 12] = [
    "jsx_element",
    "jsx_self_closing_element",
    "jsx_fragment",
    "identifier",
    "number",
    "string",
    "template_string",
    "true",
    "false",
    "null",
    "undefined",
    "this",
];
const PYTHON_WHOLE: [&str; 6] = [
    "return_statement",
    "assignment",
    "augmented_assignment",
    "keyword_argument",
    "argument_list",
    "expression_statement",
];
const SCRIPT_FLATTEN: [&str; 6] = [
    "parenthesized_expression",
    "formal_parameters",
    "required_parameter",
    "union_type",
    "intersection_type",
    "statement_block",
];
fn flatten_candidate(language: SyntaxLanguage, kind: &str) -> bool {
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx | Javascript => SCRIPT_FLATTEN.contains(&kind),
        Python => kind == "parenthesized_expression",
        Rust => kind == "block" || kind == "expression_statement",
        Java | Csharp => kind == "block",
        Go | Json | Yaml => false,
    }
}
const SCRIPT_BRACED: [&str; 6] = [
    "if_statement",
    "else_clause",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
];
/// Statements whose body may be one statement with or without braces.
fn braced(language: SyntaxLanguage) -> &'static [&'static str] {
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx | Javascript => &SCRIPT_BRACED,
        Java => &[
            "if_statement",
            "for_statement",
            "enhanced_for_statement",
            "while_statement",
            "do_statement",
        ],
        Csharp => &[
            "if_statement",
            "else_clause",
            "for_statement",
            "foreach_statement",
            "while_statement",
            "do_statement",
        ],
        _ => &[],
    }
}
fn child_kind<'t>(node: Node<'t>, i: usize) -> &'t str {
    node.child(i as u32).map_or("", |c| c.kind())
}
/// The delimiters a node drops when an equivalence leaves it out, or none when it stays.
fn flatten(language: SyntaxLanguage, kind: &str, parent: &Frame, node: Node) -> Option<Flat> {
    static INNER_KEEPS: OnceLock<Regex> = OnceLock::new();
    static DECLARATION: OnceLock<Regex> = OnceLock::new();
    static RUST_STATEMENT: OnceLock<Regex> = OnceLock::new();
    if kind == "parenthesized_expression" {
        if node.named_child_count() != 1 {
            return None;
        }
        let inner = node.named_child(0).map_or("", |c| c.kind());
        // Around a primary expression (a JSX element, a name, a literal), parentheses change nothing anywhere: there is
        // no operator inside for them to group. Calls and member accesses are left out: `(a?.b).c` is not `a?.b.c`.
        if language != SyntaxLanguage::Python && SCRIPT_PRIMARY.contains(&inner) {
            return Some(Flat::Parens);
        }
        let whole: &[&str] = if language == SyntaxLanguage::Python {
            &PYTHON_WHOLE
        } else {
            &SCRIPT_WHOLE
        };
        if !whole.contains(&parent.kind) {
            return None;
        }
        return (!regex(&INNER_KEEPS, "sequence|comment|yield|generator|tuple").is_match(inner))
            .then_some(Flat::Parens);
    }
    if kind == "formal_parameters" {
        if parent.kind != "arrow_function" || node.named_child_count() != 1 {
            return None;
        }
        let only = node.named_child(0)?;
        if only.kind() == "identifier" {
            return Some(Flat::Parens);
        }
        // TypeScript: `required_parameter` with a plain name and nothing else: no type, default, modifier or `...`.
        return (only.kind() == "required_parameter"
            && only.child_count() == 1
            && child_kind(only, 0) == "identifier")
            .then_some(Flat::Parens);
    }
    if kind == "required_parameter" {
        return (parent.flat_parameter && parent.flat.is_some()).then_some(Flat::Nothing);
    }
    if kind == "union_type" || kind == "intersection_type" {
        let lead = if kind == "union_type" { "|" } else { "&" };
        return (node.child_count() == 2 && child_kind(node, 0) == lead)
            .then_some(Flat::Lead(lead));
    }
    if (kind == "statement_block" || kind == "block") && braced(language).contains(&parent.kind) {
        // `if (a) { b(); }` is `if (a) b();`: one statement, braced or not. The tree says which `if` an `else` belongs
        // to, so braces that move an `else` change the tree. Declarations are left alone: they cannot stand unbraced.
        if node.child_count() != 3 || child_kind(node, 0) != "{" || child_kind(node, 2) != "}" {
            return None;
        }
        let inner = child_kind(node, 1);
        return (inner.ends_with("_statement")
            && !regex(&DECLARATION, "declaration|labeled|local_function").is_match(inner))
        .then_some(Flat::Braces);
    }
    if kind == "block" && language == SyntaxLanguage::Rust {
        if parent.kind != "match_arm" && parent.kind != "closure_expression" {
            return None;
        }
        if node.child_count() != 3 || child_kind(node, 0) != "{" || child_kind(node, 2) != "}" {
            return None;
        }
        let inner = node.child(1)?;
        if !inner.is_named() {
            return None;
        }
        // A block-like expression (`match`, `if`, `loop`) at the end of a block reads as an expression statement
        // without a `;`: it is still the block's value.
        if inner.kind() == "expression_statement" {
            return (inner.child_count() == 1).then_some(Flat::Braces);
        }
        return (!regex(
            &RUST_STATEMENT,
            "statement|declaration|_item$|comment|^label$",
        )
        .is_match(inner.kind()))
        .then_some(Flat::Braces);
    }
    if kind == "expression_statement" && language == SyntaxLanguage::Rust {
        return (parent.kind == "block"
            && parent.flat == Some(Flat::Braces)
            && node.child_count() == 1)
            .then_some(Flat::Nothing);
    }
    None
}
/// A token that is left out: a flattened node's delimiter, or a token the language never needs (see FLATTEN).
fn optional(language: SyntaxLanguage, kind: &str, parent: &Frame) -> bool {
    if parent.flat.is_some_and(|flat| flat.has(kind)) {
        return if parent.kind != "union_type" && parent.kind != "intersection_type" {
            true
        } else {
            parent.children == 1
        };
    }
    if kind == ";" && script(language) {
        return parent.kind != "for_statement" && parent.kind != "for_in_statement";
    }
    if kind == "," && language == SyntaxLanguage::Rust {
        return parent.kind == "match_arm";
    }
    false
}

fn is_docstring(node: Node) -> bool {
    node.named_child_count() == 1
        && node
            .named_child(0)
            .is_some_and(|only| only.kind() == "string")
}

// ── Comparing ───────────────────────────────────────────────────────────────

fn same<'a>(
    a: impl IntoIterator<Item = &'a Event>,
    b: impl IntoIterator<Item = &'a Event>,
) -> bool {
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.sig == y.sig => {}
            _ => return false,
        }
    }
}
fn by_segment(events: &[Event], count: usize) -> Vec<Vec<&Event>> {
    let mut groups: Vec<Vec<&Event>> = vec![Vec::new(); count];
    for event in events {
        if let Some(group) = groups.get_mut(event.seg as usize) {
            group.push(event);
        }
    }
    groups
}
/// Whether rows `a`–`b` reach a block of `count` rows from `row`; a block of no rows sits between `row - 1` and `row`.
fn reaches(a: i64, b: i64, row: usize, count: usize) -> bool {
    let (row, count) = (row as i64, count as i64);
    if count > 0 {
        a < row + count && b >= row
    } else {
        a < row && b >= row
    }
}

/// The block's lines with comments blanked out and blank lines dropped: what changed besides comments.
fn layout(
    text: &str,
    line_starts: &[usize],
    row: usize,
    count: usize,
    comments: &[Comment],
) -> Vec<String> {
    let slice = |from: usize, to: usize| -> &str {
        let to = to.min(text.len());
        if from >= to { "" } else { &text[from..to] }
    };
    let mut result = Vec::new();
    for r in row..row + count {
        let from = line_starts[r];
        let to = line_starts.get(r + 1).copied().unwrap_or(text.len() + 1) - 1;
        let mut line = String::new();
        let mut at = from;
        for comment in comments {
            if comment.end <= from || comment.start >= to {
                continue;
            }
            line.push_str(slice(at, at.max(comment.start)));
            at = at.max(comment.end);
        }
        line.push_str(slice(at.min(to), to));
        let line = line.trim_end();
        if !line.is_empty() {
            result.push(line.to_string());
        }
    }
    result
}
/// The byte each line of `text` starts at.
pub(crate) fn starts(text: &str) -> Vec<usize> {
    let mut result = vec![0];
    result.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    result
}
fn comment_texts(comments: &[Comment], row: usize, count: usize) -> Vec<String> {
    comments
        .iter()
        .filter(|c| reaches(c.a, c.b, row, count))
        .map(|c| c.text.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Blocks compared together at most, and the unchanged lines between two of them: about one hunk.
const JOIN_BLOCKS: usize = 48;
const JOIN_GAP: usize = 40;

/// Files larger than this are not compared: a comparison parses both sides, and a long one would hold up the next
/// file's breadcrumbs.
pub const NOISE_MAX_CHARACTERS: usize = 400_000;

/// A parser for the comparison, set to `language`'s grammar.
pub fn noise_parser(language: SyntaxLanguage) -> Option<Parser> {
    let mut parser = Parser::new();
    parser.set_language(&language.grammar()).ok()?;
    Some(parser)
}

/// Both sides' trees for `texts` (`comparison_texts`): the new side parses whole; the old side reuses it, edited block
/// by block from the last up, since the two texts differ only in the blocks' lines. Every edit starts and ends at a
/// line start.
pub fn comparison_trees(
    parser: &mut Parser,
    texts: &ComparisonTexts,
) -> (Option<Tree>, Option<Tree>) {
    let (old_starts, new_starts) = (starts(&texts.before), starts(&texts.after));
    let new_tree = parser.parse(&texts.after, None);
    let Some(new_tree) = new_tree else {
        return (None, None);
    };
    let mut edited = new_tree.clone();
    let at = |list: &[usize], i: usize, len: usize| list.get(i).copied().unwrap_or(len);
    for block in texts.blocks.iter().rev() {
        let start_byte = at(&new_starts, block.new_row, texts.after.len());
        let old_end_byte = at(
            &new_starts,
            block.new_row + block.new_count,
            texts.after.len(),
        );
        let length = at(
            &old_starts,
            block.old_row + block.old_count,
            texts.before.len(),
        ) - at(&old_starts, block.old_row, texts.before.len());
        edited.edit(&InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte: start_byte + length,
            start_position: Point::new(block.new_row, 0),
            old_end_position: Point::new(block.new_row + block.new_count, 0),
            new_end_position: Point::new(block.new_row + block.old_count, 0),
        });
    }
    let old_tree = parser.parse(&texts.before, Some(&edited));
    (old_tree, Some(new_tree))
}

/// Reads both trees once the comparison has them: moved symbols fingerprint from the same parse; Quiet changes' imports
/// read their import nodes.
pub type TreesReader<'a> = &'a mut dyn FnMut(&ComparisonTexts, Option<&Tree>, Option<&Tree>);

/// Classifies each block of `texts` (`comparison_texts`) with `parser`, set to `language`'s grammar.
pub fn classify_blocks(
    parser: &mut Parser,
    language: SyntaxLanguage,
    texts: &ComparisonTexts,
    trees: Option<TreesReader<'_>>,
) -> Vec<(NoiseKind, Option<&'static str>)> {
    if texts.blocks.is_empty() {
        return Vec::new();
    }
    let (old_tree, new_tree) = comparison_trees(parser, texts);
    let result = classify_trees(language, texts, old_tree.as_ref(), new_tree.as_ref());
    if let Some(trees) = trees {
        trees(texts, old_tree.as_ref(), new_tree.as_ref());
    }
    result
}

fn classify_trees(
    language: SyntaxLanguage,
    texts: &ComparisonTexts,
    old_tree: Option<&Tree>,
    new_tree: Option<&Tree>,
) -> Vec<(NoiseKind, Option<&'static str>)> {
    let blocks = &texts.blocks;
    let all = |reason: &'static str| {
        blocks
            .iter()
            .map(|_| (NoiseKind::Code, Some(reason)))
            .collect::<Vec<_>>()
    };
    let (Some(old_tree), Some(new_tree)) = (old_tree, new_tree) else {
        return all("parse-error");
    };
    if old_tree.root_node().has_error() || new_tree.root_node().has_error() {
        return all("parse-error");
    }
    let (old_starts, new_starts) = (starts(&texts.before), starts(&texts.after));
    let old_seg = segments(
        old_starts.len(),
        &blocks
            .iter()
            .map(|b| (b.old_row, b.old_count))
            .collect::<Vec<_>>(),
    );
    let new_seg = segments(
        new_starts.len(),
        &blocks
            .iter()
            .map(|b| (b.new_row, b.new_count))
            .collect::<Vec<_>>(),
    );
    let (old_guard, new_guard) = guards(texts, blocks, old_starts.len(), new_starts.len());
    let before = read(
        old_tree,
        &texts.before,
        language,
        &old_seg,
        &old_starts,
        &old_guard,
    );
    let after = read(
        new_tree,
        &texts.after,
        language,
        &new_seg,
        &new_starts,
        &new_guard,
    );
    let count = 2 * blocks.len() + 1;
    let old_groups = by_segment(&before.events, count);
    let new_groups = by_segment(&after.events, count);
    let mut reasons: Vec<Option<&'static str>> = vec![None; blocks.len()];
    // The whole program reads the same: every block is formatting or comments, however the line diff paired lines.
    // Blocks compared together (a join below), so their strict readings are compared together too.
    let mut groups: Vec<(usize, usize)> = (0..blocks.len()).map(|i| (i, i)).collect();
    let strict_same = |groups: &[(usize, usize)], i: usize| {
        let (from, to) = groups[i];
        let (low, high) = (2 * from as i64 + 1, 2 * to as i64 + 1);
        let picked = |e: &&Event| e.seg >= low && e.seg <= high;
        same(
            before.strict.iter().filter(picked),
            after.strict.iter().filter(picked),
        )
    };
    if same(&before.events, &after.events) {
        let whole = same(&before.strict, &after.strict);
        return quiet_kinds(
            texts,
            &before,
            &after,
            &old_starts,
            &new_starts,
            &reasons,
            |i| whole || strict_same(&groups, i),
        );
    }
    for (i, reason) in reasons.iter_mut().enumerate() {
        if !same(
            old_groups[2 * i + 1].iter().copied(),
            new_groups[2 * i + 1].iter().copied(),
        ) {
            reason.get_or_insert("tokens");
        }
    }
    // The unchanged lines must read the same. Where they do not, the blocks whose nodes reach the difference are code.
    let mut context_differs: Vec<bool> = Vec::new();
    for j in 0..=blocks.len() {
        let (o, n) = (&old_groups[2 * j], &new_groups[2 * j]);
        let differs = !same(o.iter().copied(), n.iter().copied());
        context_differs.push(differs);
        if !differs {
            continue;
        }
        let mut head = 0;
        while head < o.len() && head < n.len() && o[head].sig == n[head].sig {
            head += 1;
        }
        let mut tail = 0;
        while tail < o.len() - head
            && tail < n.len() - head
            && o[o.len() - 1 - tail].sig == n[n.len() - 1 - tail].sig
        {
            tail += 1;
        }
        let mut blame = |events: &[&Event], old: bool| {
            let mut unreached = false;
            for event in events {
                let mut found = false;
                for (i, block) in blocks.iter().enumerate() {
                    let (row, rows) = if old {
                        (block.old_row, block.old_count)
                    } else {
                        (block.new_row, block.new_count)
                    };
                    if !reaches(event.a, event.b, row, rows) {
                        continue;
                    }
                    found = true;
                    reasons[i].get_or_insert("context");
                }
                if !found {
                    unreached = true;
                }
            }
            !unreached
        };
        let reached =
            blame(&o[head..o.len() - tail], true) && blame(&n[head..n.len() - tail], false);
        if reached {
            continue;
        }
        // Nodes wholly in these unchanged lines read differently. A difference that runs up to a block is that block's:
        // a node that now ends inside the block below (Python's loop that takes in the next line, YAML's mapping that
        // gives up a key), or code the block above swallowed (a comment it opened). One that touches neither block is
        // not traced: every block is code.
        let above = head == 0 && j > 0;
        let below = tail == 0 && j < blocks.len();
        if !above && !below {
            return all("context");
        }
        if above {
            reasons[j - 1].get_or_insert("context");
        }
        if below {
            reasons[j].get_or_insert("context");
        }
    }
    // A token across a block's edge (a multi-line string) is compared in the segment it starts in; when that segment
    // differs, every block it reaches is code.
    let mut changed = true;
    while changed {
        changed = false;
        for edge in before.edges.iter().chain(after.edges.iter()) {
            let start = if edge.seg % 2 == 1 {
                reasons[((edge.seg - 1) / 2) as usize].is_some()
            } else {
                context_differs[(edge.seg / 2) as usize]
            };
            if !start {
                continue;
            }
            for &index in &edge.blocks {
                if reasons[index].is_none() {
                    reasons[index] = Some("edge");
                    changed = true;
                }
            }
        }
    }
    // A line diff can pair lines across blocks, such as a closing brace of a reindented block matched to another
    // one: no single block reads the same, though together they do. Neighbouring blocks that differ only in their
    // tokens are compared together, unchanged lines between them included.
    fn joined<'e>(from: usize, to: usize, groups: &[Vec<&'e Event>]) -> Vec<&'e Event> {
        groups[2 * from + 1..2 * to + 2]
            .iter()
            .flatten()
            .copied()
            .collect()
    }
    let mut i = 0;
    while i < blocks.len() {
        if reasons[i] == Some("tokens") {
            let mut k = i + 1;
            while k < blocks.len() && k <= i + JOIN_BLOCKS {
                if blocks[k].new_row - (blocks[k - 1].new_row + blocks[k - 1].new_count) > JOIN_GAP
                {
                    break;
                }
                if reasons[k].is_some_and(|r| r != "tokens") {
                    break;
                }
                if same(joined(i, k, &old_groups), joined(i, k, &new_groups)) {
                    for m in i..=k {
                        reasons[m] = None;
                        groups[m] = (i, k);
                    }
                    i = k;
                    break;
                }
                k += 1;
            }
        }
        i += 1;
    }
    quiet_kinds(
        texts,
        &before,
        &after,
        &old_starts,
        &new_starts,
        &reasons,
        |i| strict_same(&groups, i),
    )
}

/// Each block's kind: code for a reason, else formatting, comments or both, by its comments and its layout.
fn quiet_kinds(
    texts: &ComparisonTexts,
    before: &Reading,
    after: &Reading,
    old_starts: &[usize],
    new_starts: &[usize],
    reasons: &[Option<&'static str>],
    // The block's tokens are the same as written, not only equivalent: whitespace, not formatting.
    strict_same: impl Fn(usize) -> bool,
) -> Vec<(NoiseKind, Option<&'static str>)> {
    texts
        .blocks
        .iter()
        .enumerate()
        .map(|(i, block)| {
            if let Some(reason) = reasons[i] {
                return (NoiseKind::Code, Some(reason));
            }
            let old_comments = comment_texts(&before.comments, block.old_row, block.old_count);
            let new_comments = comment_texts(&after.comments, block.new_row, block.new_count);
            let commented = old_comments != new_comments;
            let written = strict_same(i);
            if !commented {
                return (
                    if written {
                        NoiseKind::Whitespace
                    } else {
                        NoiseKind::Formatting
                    },
                    None,
                );
            }
            if !written {
                return (NoiseKind::FormattingComments, None);
            }
            let old_layout = layout(
                &texts.before,
                old_starts,
                block.old_row,
                block.old_count,
                &before.comments,
            );
            let new_layout = layout(
                &texts.after,
                new_starts,
                block.new_row,
                block.new_count,
                &after.comments,
            );
            let moved = old_layout != new_layout;
            (
                if moved {
                    NoiseKind::WhitespaceComments
                } else {
                    NoiseKind::Comments
                },
                None,
            )
        })
        .collect()
}

/// Classifies every change block of a diff, from the new side's text and its hunks. Blocks keep the hunks' own line
/// numbers. Every block is code when the hunks do not match the text. `trees` reads the two texts and their trees; it
/// is not called when the hunks do not match.
pub fn classify_noise(
    parser: &mut Parser,
    language: SyntaxLanguage,
    after: &str,
    hunks: &[GapHunk],
    trees: Option<TreesReader<'_>>,
) -> Vec<NoiseBlock> {
    let blocks = change_blocks(hunks);
    let texts = comparison_texts(after, hunks);
    let Some(texts) = texts.filter(|t| t.blocks.len() == blocks.len()) else {
        return blocks
            .into_iter()
            .map(|block| NoiseBlock::of(block, NoiseKind::Code, Some("mismatch")))
            .collect();
    };
    let kinds = classify_blocks(parser, language, &texts, trees);
    blocks
        .into_iter()
        .zip(kinds)
        .map(|(block, (kind, reason))| NoiseBlock::of(block, kind, reason))
        .collect()
}

/// The blocks with the safety rules applied (`diff/safety.rs`): one that holds a line that always shows is code, so no
/// filter hides or dims it. It comes after every pass that makes a block quiet.
pub fn kept_open(path: &str, hunks: &[GapHunk], mut blocks: Vec<NoiseBlock>) -> Vec<NoiseBlock> {
    let shown = crate::diff::safety::always_shown(path, hunks);
    for block in &mut blocks {
        if shown.iter().any(|&(side, line)| match side {
            Side::Before => (block.old_start..block.old_start + block.old_count).contains(&line),
            Side::After => (block.new_start..block.new_start + block.new_count).contains(&line),
        }) {
            block.kind = NoiseKind::Code;
            block.reason = Some("safety");
        }
    }
    blocks
}

// ── Views ───────────────────────────────────────────────────────────────────

/// What the reader chose to hide (Diff appearance). Hiding formatting hides whitespace too: a formatter's change is
/// whitespace and equivalent tokens, so the reader who hides one hides the lesser.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct NoiseFilter {
    pub whitespace: bool,
    pub formatting: bool,
    pub comments: bool,
    /// Hunks that only add names from modules the file already imports.
    pub imports: bool,
    /// Hunks that only reorder imports, where order never matters.
    pub sorted_imports: bool,
}
pub const NO_NOISE_FILTER: NoiseFilter = NoiseFilter {
    whitespace: false,
    formatting: false,
    comments: false,
    imports: false,
    sorted_imports: false,
};
pub fn noise_filter_on(filter: &NoiseFilter) -> bool {
    filter.whitespace
        || filter.formatting
        || filter.comments
        || filter.imports
        || filter.sorted_imports
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    Whitespace,
    Formatting,
}
/// The parts of a kind: its code's layout or spelling (whitespace or formatting), comments, and imports.
struct Parts {
    layout: Option<Layout>,
    comments: bool,
    imports: bool,
    sorted_imports: bool,
}
fn parts(kind: NoiseKind) -> Parts {
    let (layout, comments, imports) = match kind {
        NoiseKind::Imports => (None, false, true),
        NoiseKind::Whitespace => (Some(Layout::Whitespace), false, false),
        NoiseKind::Formatting => (Some(Layout::Formatting), false, false),
        NoiseKind::Comments => (None, true, false),
        NoiseKind::WhitespaceComments => (Some(Layout::Whitespace), true, false),
        NoiseKind::FormattingComments => (Some(Layout::Formatting), true, false),
        NoiseKind::Code | NoiseKind::SortedImports => (None, false, false),
    };
    Parts {
        layout,
        comments,
        imports,
        sorted_imports: kind == NoiseKind::SortedImports,
    }
}

/// Whether the filter hides a block of this kind: a mixed kind only when the filter hides each of its parts.
pub fn hidden(kind: Option<NoiseKind>, filter: &NoiseFilter) -> bool {
    let Some(kind) = kind.filter(|k| *k != NoiseKind::Code) else {
        return false;
    };
    if kind == NoiseKind::Imports {
        return filter.imports;
    }
    if kind == NoiseKind::SortedImports {
        return filter.sorted_imports;
    }
    let Parts {
        layout, comments, ..
    } = parts(kind);
    let layout_hidden = match layout {
        None => true,
        Some(Layout::Whitespace) => filter.whitespace || filter.formatting,
        Some(Layout::Formatting) => filter.formatting,
    };
    layout_hidden && (!comments || filter.comments)
}

/// The kinds of quiet change a run holds, leading first: its layout (formatting includes whitespace), comments, imports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QuietPart {
    Whitespace,
    Formatting,
    Comments,
    Imports,
    SortedImports,
}
impl QuietPart {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Whitespace => "whitespace",
            Self::Formatting => "formatting",
            Self::Comments => "comments",
            Self::Imports => "imports",
            Self::SortedImports => "sorted imports",
        }
    }
}
pub fn quiet_parts(kinds: impl IntoIterator<Item = NoiseKind>) -> Vec<QuietPart> {
    let (mut whitespace, mut formatting, mut comments) = (false, false, false);
    let (mut imports, mut sorted_imports) = (false, false);
    for kind in kinds {
        let p = parts(kind);
        whitespace |= p.layout == Some(Layout::Whitespace);
        formatting |= p.layout == Some(Layout::Formatting);
        comments |= p.comments;
        imports |= p.imports;
        sorted_imports |= p.sorted_imports;
    }
    let layout = if formatting {
        Some(QuietPart::Formatting)
    } else if whitespace {
        Some(QuietPart::Whitespace)
    } else {
        None
    };
    [
        layout,
        comments.then_some(QuietPart::Comments),
        imports.then_some(QuietPart::Imports),
        sorted_imports.then_some(QuietPart::SortedImports),
    ]
    .into_iter()
    .flatten()
    .collect()
}
/// The kind that leads a run, for its icon.
pub fn quiet_kind(kinds: impl IntoIterator<Item = NoiseKind>) -> QuietPart {
    quiet_parts(kinds)
        .first()
        .copied()
        .unwrap_or(QuietPart::Comments)
}

/// A hidden run's label: "Whitespace only", "Formatting only", "Comments only", "Imports only", or the parts together,
/// "Formatting and comments", "Whitespace, comments and imports".
pub fn noise_label(kinds: impl IntoIterator<Item = NoiseKind>) -> String {
    let words: Vec<&str> = quiet_parts(kinds)
        .into_iter()
        .map(QuietPart::as_str)
        .collect();
    let Some(lead) = words.first() else {
        return "Comments only".into();
    };
    let first = format!("{}{}", lead[..1].to_uppercase(), &lead[1..]);
    if words.len() == 1 {
        return format!("{first} only");
    }
    let mut head = vec![first.as_str()];
    head.extend(&words[1..words.len() - 1]);
    format!("{} and {}", head.join(", "), words[words.len() - 1])
}
/// Whether a run is comments alone, for its icon.
pub fn comments_only(kinds: &[NoiseKind]) -> bool {
    quiet_kind(kinds.iter().copied()) == QuietPart::Comments
        && quiet_parts(kinds.iter().copied()).len() == 1
}

/// One hunk of a view, as the filter sees it: hidden when every change in it is, with what it hides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct HunkNoise {
    pub hidden: bool,
    /// The kinds of its hidden blocks.
    pub kinds: Vec<NoiseKind>,
    /// Lines of hidden blocks: added and deleted.
    pub added: i64,
    pub deleted: i64,
    /// New lines of hidden blocks, for dimming them in a hunk that also changes code.
    pub lines: Vec<(Side, i64)>,
}

/// How the filter treats a hunk the view shows: its change blocks are looked up by where they start (`block_key`). A
/// block the classification does not know (a different diff of the same file) is code.
pub fn hunk_noise(
    hunk: &GapHunk,
    kinds: &HashMap<String, NoiseKind>,
    filter: &NoiseFilter,
) -> HunkNoise {
    let mut result = HunkNoise::default();
    let (mut changed, mut quiet) = (0, 0);
    for block in change_blocks(std::slice::from_ref(hunk)) {
        changed += 1;
        let kind = kinds
            .get(&block_key(block.old_start, block.new_start))
            .copied();
        let Some(kind) = kind.filter(|k| hidden(Some(*k), filter)) else {
            continue;
        };
        quiet += 1;
        result.kinds.push(kind);
        result.added += block.new_count;
        result.deleted += block.old_count;
        result
            .lines
            .extend((0..block.old_count).map(|i| (Side::Before, block.old_start + i)));
        result
            .lines
            .extend((0..block.new_count).map(|i| (Side::After, block.new_start + i)));
    }
    result.hidden = changed > 0 && quiet == changed;
    result
}

/// Hidden lines by what they are: a block of formatting and comments counts as formatting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct NoiseLines {
    pub whitespace: i64,
    pub formatting: i64,
    pub comments: i64,
    pub imports: i64,
    pub sorted_imports: i64,
}

/// A file as the filter sees it: whether all its changes are hidden, and how many of its lines are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FileNoise {
    /// Every change block is hidden by the filter.
    pub all: bool,
    pub kinds: Vec<NoiseKind>,
    pub added: i64,
    pub deleted: i64,
    pub lines: NoiseLines,
    /// Lines of the changes that show: code, and noise the filter does not hide.
    pub shown: i64,
    /// Every change is whitespace or formatting, across several hunks or many lines: the file reads as one run of a
    /// formatter. Only then does it say "Reformatted".
    pub reformatted: bool,
}
/// Hunks, or changed lines, a quiet file needs before it reads as reformatted.
const REFORMATTED_BLOCKS: usize = 3;
const REFORMATTED_LINES: i64 = 20;
pub fn file_noise(blocks: &[NoiseBlock], filter: &NoiseFilter) -> FileNoise {
    let mut result = FileNoise {
        all: !blocks.is_empty(),
        ..FileNoise::default()
    };
    for block in blocks {
        let lines = block.new_count + block.old_count;
        if !hidden(Some(block.kind), filter) {
            result.all = false;
            result.shown += lines;
            continue;
        }
        result.kinds.push(block.kind);
        result.added += block.new_count;
        result.deleted += block.old_count;
        let p = parts(block.kind);
        *match p.layout {
            Some(Layout::Whitespace) => &mut result.lines.whitespace,
            Some(Layout::Formatting) => &mut result.lines.formatting,
            None if p.imports => &mut result.lines.imports,
            None if p.sorted_imports => &mut result.lines.sorted_imports,
            None => &mut result.lines.comments,
        } += lines;
    }
    let layout_only = result
        .kinds
        .iter()
        .all(|k| matches!(k, NoiseKind::Whitespace | NoiseKind::Formatting));
    result.reformatted = result.all
        && layout_only
        && (blocks.len() >= REFORMATTED_BLOCKS
            || result.added + result.deleted >= REFORMATTED_LINES);
    result
}

/// A count as `toLocaleString()` writes it in English: `1,234`.
pub(crate) fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The hidden lines in words, quietly, largest first: "90 formatting · 12 comments".
pub fn noise_stat(lines: &NoiseLines) -> Option<String> {
    let mut words: Vec<(&str, i64)> = [
        ("formatting", lines.formatting),
        ("whitespace", lines.whitespace),
        ("comments", lines.comments),
        ("imports", lines.imports),
        ("sorted imports", lines.sorted_imports),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .collect();
    // A stable sort, as the donor's: ties keep this order.
    words.sort_by(|a, b| b.1.cmp(&a.1));
    (!words.is_empty()).then(|| {
        words
            .iter()
            .map(|(key, n)| format!("{} {key}", grouped(*n)))
            .collect::<Vec<_>>()
            .join(" · ")
    })
}
