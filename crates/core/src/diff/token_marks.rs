//! Which syntax tokens of a change block changed, from the donor's `lib/token-diff.ts` (506f9011), read from the two
//! trees the quiet changes comparison already parses (`code/semantic_noise.rs`), so they cost no parse of their own.
//!
//! A block's removed lines and added lines are each read as atoms: the tree's leaf tokens, with strings, comments and
//! leaves that hold spaces split into words. The two lists are diffed across the whole block, not line by line, so a
//! call spread over several lines lines up with the one-line call it was, and only a new argument is marked.
//!
//! Marks are display only: they never hide a line. A block that can't be read this way has none, and the diff keeps the
//! renderer's word marks: a side with a syntax error in the block, a very long line, too many atoms or edits, or a block
//! that only adds or only removes lines (which the renderer doesn't mark either).
//!
//! Diverges from the donor: a block that is mostly rewritten keeps the renderer's marks too, where the donor's has the
//! line colour alone.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use tree_sitter::Tree;

use crate::code::semantic_noise::{COMMENTS, ChangeBlock, ComparisonTexts, STRINGS, starts};
use crate::diff::gaps::Side;

/// The renderer's own `maxLineDiffLength`: a longer line has no marks there either.
const MAX_LINE: usize = 1000;
/// Atoms on one side of a block, at most.
const MAX_ATOMS: usize = 4000;
/// Atoms added and removed in a block, at most.
const MAX_EDITS: usize = 600;
/// Atoms read in one file, at most: its later blocks keep the renderer's marks.
const FILE_ATOMS: usize = 60_000;
/// How long one block's diff may look for the shortest answer: past it, what it gives has too many edits.
const DEADLINE: Duration = Duration::from_millis(50);
/// A block with more than this share of both sides' characters changed is a rewrite.
const REWRITE_SHARE: f64 = 0.7;
/// An unchanged run this short between two marks joins them, when one of them is at least `JOIN_NEAR` long.
const JOIN_GAP: u32 = 4;
const JOIN_NEAR: u32 = 6;

/// String nodes `STRINGS` leaves to each language's own rules.
const MORE_STRINGS: [&str; 4] = [
    "concatenated_string",
    "double_quote_scalar",
    "single_quote_scalar",
    "block_scalar",
];

/// Words, runs of spaces, and single other characters.
static WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{L}\p{N}\p{M}_$]+|[^\S\n]+|[^\s\p{L}\p{N}\p{M}_$]").expect("a valid pattern")
});

/// One changed line's marks, in UTF-16 code units, the browser's columns. None in `spans`: only its layout changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMark {
    /// The line's length: a line drawn with another length is not the text that was compared.
    pub length: u32,
    pub spans: Vec<(u32, u32)>,
}

/// The marks of a file's changed lines, by side and line number. A line that isn't here keeps the renderer's.
pub type LineMarks = HashMap<(Side, i64), LineMark>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum AtomKind {
    Comment,
    String,
    /// Text of a leaf that holds spaces, or that no leaf covers.
    Text,
    Token,
}

struct Atom<'a> {
    /// What two atoms compare by; any run of spaces is one space.
    key: (AtomKind, &'a str),
    row: usize,
    /// Its bytes in the side's text.
    start: usize,
    end: usize,
}

/// One side of a block: its rows in the side's text.
struct BlockSide<'a> {
    tree: &'a Tree,
    text: &'a str,
    starts: &'a [usize],
    row: usize,
    count: usize,
}

impl<'a> BlockSide<'a> {
    fn at(&self, row: usize) -> usize {
        self.starts.get(row).copied().unwrap_or(self.text.len())
    }
    /// Its lines, without their line breaks; none when one is too long.
    fn lines(&self) -> Option<Vec<&'a str>> {
        (self.row..self.row + self.count)
            .map(|r| {
                let line = &self.text[self.at(r)..self.at(r + 1)];
                let line = line.strip_suffix('\n').unwrap_or(line);
                (line.encode_utf16().count() <= MAX_LINE).then_some(line)
            })
            .collect()
    }

    /// Its atoms; none when an error or a missing node reaches it, or it has more than `limit`.
    fn atoms(&self, limit: usize) -> Option<Vec<Atom<'a>>> {
        let (from, to) = (self.at(self.row), self.at(self.row + self.count));
        let mut atoms = Vec::new();
        let mut covered = from;
        let mut cursor = self.tree.walk();
        'walk: loop {
            let node = cursor.node();
            let (start, end) = (node.start_byte(), node.end_byte());
            // The rest of the tree starts after the block.
            if start >= to {
                break;
            }
            let apart = end < from || (end == from && start < from);
            if !apart {
                if node.is_error() || node.is_missing() {
                    return None;
                }
                let kind = node.kind();
                let comment = COMMENTS.contains(&kind);
                let string = STRINGS.contains(&kind) || MORE_STRINGS.contains(&kind);
                // The first child that reaches the block: a long file's nodes before it aren't walked one by one.
                let inside = !comment
                    && !string
                    && if start < from {
                        cursor.goto_first_child_for_byte(from).is_some()
                    } else {
                        cursor.goto_first_child()
                    };
                if inside {
                    continue;
                }
                let (a, b) = (start.max(from), end.min(to));
                if b > a {
                    if a > covered {
                        self.words(AtomKind::Text, covered, a, &mut atoms);
                    }
                    covered = covered.max(b);
                    if comment {
                        self.words(AtomKind::Comment, a, b, &mut atoms);
                    } else if string {
                        self.words(AtomKind::String, a, b, &mut atoms);
                    } else if self.text[a..b].contains(char::is_whitespace) {
                        self.words(AtomKind::Text, a, b, &mut atoms);
                    } else {
                        self.push((AtomKind::Token, &self.text[a..b]), a, b, &mut atoms);
                    }
                    if atoms.len() > limit {
                        return None;
                    }
                }
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break 'walk;
                }
            }
        }
        if covered < to {
            self.words(AtomKind::Text, covered, to, &mut atoms);
        }
        (atoms.len() <= limit).then_some(atoms)
    }

    fn push(&self, key: (AtomKind, &'a str), start: usize, end: usize, atoms: &mut Vec<Atom<'a>>) {
        let row = self.starts.partition_point(|&s| s <= start) - 1;
        atoms.push(Atom {
            key,
            row,
            start,
            end,
        });
    }

    /// Splits text into words. Spaces count in strings only.
    fn words(&self, kind: AtomKind, start: usize, end: usize, atoms: &mut Vec<Atom<'a>>) {
        for word in WORDS.find_iter(&self.text[start..end]) {
            let blank = word.as_str().trim().is_empty();
            if blank && kind != AtomKind::String {
                continue;
            }
            let text = if blank { " " } else { word.as_str() };
            self.push(
                (kind, text),
                start + word.start(),
                start + word.end(),
                atoms,
            );
        }
    }

    /// Each line's marks, from its atoms and which of them changed.
    fn marks(&self, lines: &[&str], atoms: &[Atom], changed: &[bool]) -> Vec<LineMark> {
        let mut spans: Vec<Vec<(usize, usize)>> = vec![Vec::new(); lines.len()];
        for (atom, _) in atoms.iter().zip(changed).filter(|(_, c)| **c) {
            let list = &mut spans[atom.row - self.row];
            match list.last_mut() {
                // Changed atoms join across the spaces between them.
                Some(last) if self.text[last.1..atom.start].trim().is_empty() => last.1 = atom.end,
                _ => list.push((atom.start, atom.end)),
            }
        }
        lines
            .iter()
            .zip(spans)
            .enumerate()
            .map(|(k, (line, spans))| {
                let base = self.at(self.row + k);
                let column = |byte: usize| line[..byte - base].encode_utf16().count() as u32;
                let mut joined: Vec<(u32, u32)> = Vec::new();
                for (start, end) in spans {
                    let (start, end) = (column(start), column(end));
                    match joined.last_mut() {
                        Some(last)
                            if start - last.1 <= JOIN_GAP
                                && (last.1 - last.0).max(end - start) >= JOIN_NEAR =>
                        {
                            last.1 = end;
                        }
                        _ => joined.push((start, end)),
                    }
                }
                LineMark {
                    length: line.encode_utf16().count() as u32,
                    spans: joined,
                }
            })
            .collect()
    }
}

/// How much of a side's text changed, spaces left out.
fn share(atoms: &[Atom], changed: &[bool]) -> f64 {
    let (mut all, mut edited) = (0, 0);
    for (atom, changed) in atoms.iter().zip(changed) {
        if atom.key.1 == " " {
            continue;
        }
        all += atom.end - atom.start;
        if *changed {
            edited += atom.end - atom.start;
        }
    }
    if all == 0 {
        0.0
    } else {
        edited as f64 / all as f64
    }
}

/// One block's marks, its removed lines' and its added lines'; none when it keeps the renderer's. `budget` is how many
/// atoms the file may still read.
fn block_marks(
    before: &BlockSide,
    after: &BlockSide,
    budget: &mut usize,
) -> Option<(Vec<LineMark>, Vec<LineMark>)> {
    if before.count == 0 || after.count == 0 {
        return None;
    }
    let (old_lines, new_lines) = (before.lines()?, after.lines()?);
    let old = before.atoms(MAX_ATOMS.min(*budget))?;
    *budget -= old.len();
    let new = after.atoms(MAX_ATOMS.min(*budget))?;
    *budget -= new.len();
    let old_keys: Vec<_> = old.iter().map(|a| a.key).collect();
    let new_keys: Vec<_> = new.iter().map(|a| a.key).collect();
    let ops = capture_diff_slices_deadline(
        Algorithm::Myers,
        &old_keys,
        &new_keys,
        Some(Instant::now() + DEADLINE),
    );
    let (mut old_changed, mut new_changed) = (vec![false; old.len()], vec![false; new.len()]);
    let mut edits = 0;
    for op in ops {
        if !matches!(op, DiffOp::Equal { .. }) {
            old_changed[op.old_range()].fill(true);
            new_changed[op.new_range()].fill(true);
            edits += op.old_range().len() + op.new_range().len();
        }
    }
    if edits > MAX_EDITS
        || (share(&old, &old_changed) > REWRITE_SHARE && share(&new, &new_changed) > REWRITE_SHARE)
    {
        return None;
    }
    Some((
        before.marks(&old_lines, &old, &old_changed),
        after.marks(&new_lines, &new, &new_changed),
    ))
}

/// The marks of every block of a comparison, from its two trees. `blocks` are the same blocks by the diff's own line
/// numbers.
pub fn line_marks(
    texts: &ComparisonTexts,
    blocks: &[ChangeBlock],
    before_tree: &Tree,
    after_tree: &Tree,
) -> LineMarks {
    let (old_starts, new_starts) = (starts(&texts.before), starts(&texts.after));
    let mut budget = FILE_ATOMS;
    let mut marks = LineMarks::new();
    for (at, block) in texts.blocks.iter().zip(blocks) {
        let before = BlockSide {
            tree: before_tree,
            text: &texts.before,
            starts: &old_starts,
            row: at.old_row,
            count: at.old_count,
        };
        let after = BlockSide {
            tree: after_tree,
            text: &texts.after,
            starts: &new_starts,
            row: at.new_row,
            count: at.new_count,
        };
        let Some((old, new)) = block_marks(&before, &after, &mut budget) else {
            continue;
        };
        marks.extend((block.old_start..).map(|n| (Side::Before, n)).zip(old));
        marks.extend((block.new_start..).map(|n| (Side::After, n)).zip(new));
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::import_noise::file_noise_blocks;
    use crate::code::syntax_scope::syntax_language;
    use crate::diff::gaps::parse_patch;

    /// The marked text of each changed line that has marks of its own, by side and line.
    fn marked(path: &str, before: &str, after: &str) -> Vec<(Side, i64, Vec<String>)> {
        let language = syntax_language(path).unwrap();
        let patch = similar::TextDiff::from_lines(before, after)
            .unified_diff()
            .to_string();
        let noise = file_noise_blocks(language, after, &parse_patch(&patch), None).unwrap();
        let mut found: Vec<_> = noise
            .marks
            .iter()
            .map(|(&(side, n), mark)| {
                let text = if side == Side::Before { before } else { after };
                let line: Vec<u16> = text
                    .lines()
                    .nth(n as usize - 1)
                    .unwrap()
                    .encode_utf16()
                    .collect();
                assert_eq!(mark.length as usize, line.len());
                let words = mark
                    .spans
                    .iter()
                    .map(|&(a, b)| String::from_utf16(&line[a as usize..b as usize]).unwrap())
                    .collect();
                (side, n, words)
            })
            .collect();
        found.sort();
        found
    }
    fn words(path: &str, before: &str, after: &str) -> Vec<Vec<String>> {
        marked(path, before, after)
            .into_iter()
            .map(|(_, _, w)| w)
            .collect()
    }

    #[test]
    fn a_reflowed_call_marks_only_its_new_argument() {
        let after = "call(\n  alpha,\n  beta,\n  gamma\n);\n";
        assert_eq!(
            words("a.ts", "call(alpha, beta);\n", after),
            [vec![], vec![], vec![], vec![","], vec!["gamma"], vec![]] as [Vec<&str>; 6]
        );
        // Below lines that shifted, each side by its own line number.
        let found = marked(
            "a.ts",
            "one();\nconst x = call(alpha, beta);\n",
            "zero();\none();\nconst x = call(alpha, beta, gamma);\n",
        );
        assert_eq!(
            found,
            [
                (Side::Before, 2, vec![]),
                (Side::After, 3, vec![", gamma".to_owned()])
            ]
        );
    }

    #[test]
    fn only_the_words_that_changed_are_marked() {
        for (path, before, after, old, new) in [
            // A renamed function.
            (
                "a.ts",
                "export function fooBar(value: number) {}\n",
                "export function bazQux(value: number) {}\n",
                "fooBar",
                "bazQux",
            ),
            // A word of a string.
            (
                "a.py",
                "message = \"hello world\"\n",
                "message = \"hello there\"\n",
                "world",
                "there",
            ),
            // Columns are UTF-16, past a character that takes two.
            (
                "a.ts",
                "const s = \"😀 one\";\n",
                "const s = \"😀 two\";\n",
                "one",
                "two",
            ),
            // A short unchanged run between two marks joins them.
            (
                "a.rs",
                "// keeps the longest of them\nfn a() {}\n",
                "// keeps the shortest in them\nfn a() {}\n",
                "longest of",
                "shortest in",
            ),
        ] {
            assert_eq!(words(path, before, after), [vec![old], vec![new]], "{path}");
        }
    }

    #[test]
    fn what_cannot_be_read_keeps_todays_marks() {
        // An unknown language has no grammar, so its files are never compared.
        assert_eq!(syntax_language("a.zig"), None);
        let none = |why: &str, path: &str, before: &str, after: &str| {
            assert!(marked(path, before, after).is_empty(), "{why}");
        };
        none(
            "a syntax error",
            "a.ts",
            "const x = call(alpha);\n",
            "const x = call(alpha,, ];\n",
        );
        none(
            "a rewrite",
            "a.ts",
            "const total = sum(values);\n",
            "throw new Error(\"unreachable branch\");\n",
        );
        none(
            "only added lines",
            "a.ts",
            "a();\nb();\n",
            "a();\nx();\nb();\n",
        );
        let long = "x".repeat(MAX_LINE);
        none(
            "a very long line",
            "a.ts",
            &format!("const s = \"{long}\";\n"),
            &format!("const s = \"{long}!\";\n"),
        );
        let lines = |n: usize, f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<String>();
        // 15 atoms a line at most, 3 of them new.
        none(
            "too many edits",
            "a.ts",
            &lines(250, &|i| {
                format!("const total{i} = first(alphabet, betamax, {i});\n")
            }),
            &lines(250, &|i| {
                format!("const total{i} = first(alphabet, betamax, {i}, -1);\n")
            }),
        );
        // 47 atoms a line, one of them another.
        let wide = |last: &str| {
            lines(100, &|i| {
                format!("const total{i} = [{}{last}];\n", "alphabet, ".repeat(20))
            })
        };
        none("too many atoms", "a.ts", &wide("one"), &wide("two"));
        // An error elsewhere in the file leaves the other blocks theirs.
        let broken = "const y = ];\n1;\n2;\n3;\n4;\n5;\n6;\n7;\n8;\n";
        assert_eq!(
            words(
                "a.ts",
                &format!("{broken}const x = call(alpha);\n"),
                &format!("{broken}const x = call(alpha, beta);\n"),
            ),
            [vec![], vec![", beta"]] as [Vec<&str>; 2]
        );
    }
}
