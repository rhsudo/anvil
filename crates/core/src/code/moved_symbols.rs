//! Moved and renamed symbols (#398): functions, methods and classes matched across files and positions by their
//! structure, so a symbol that moved shows as "Moved from a.ts:12", or "renamed from foo", and only its real edits keep
//! their change colour. Ported from the donor's `lib/moved-symbols.ts`, with the file reading of its worker
//! (`symbols`, `sideCandidatesOf`, `symbolSidesOf` and `SymbolsInput` in `lib/syntax-scope.ts`) as `file_prints`.
//!
//! A definition is a candidate when it is a function, method, class, struct, interface, trait, impl or test, has at
//! least `MIN_LINES` lines with code, and at least 80% of those lines are removed (on the old side) or added (on the
//! new side). Its fingerprint (`SymbolPrint`) is:
//! - its tokens in order, comments and whitespace left out, with its own name masked, so a rename keeps the hash and a
//!   recursive call does too;
//! - an exact hash of that token stream;
//! - a bottom-k sketch of its distinct token 4-grams, for a similarity estimate;
//! - one hash per line, of that line's tokens, to diff the old body against the new one.
//!
//! Matching (`match_moves`) pairs removed candidates with added ones, per language family and kind group:
//! 1. Exact: the same hash on both sides, exactly one candidate on each side. A hash held by more than one candidate on
//!    either side (duplicated boilerplate, copies) is ambiguous and matches nothing, in either pass.
//! 2. Similar: the Jaccard similarity of the two 4-gram sets, for bodies of `MIN_SIMILAR_TOKENS` tokens or more whose
//!    token counts are within `SIZE_RATIO` of each other. A pair matches at `SAME_NAME` with the same name, and at the
//!    stricter `RENAMED` with another name, and only when it beats every other pair of either symbol by `MARGIN`: two
//!    near-equal candidates (overloads, sibling handlers) match nothing.
//!
//! Larger symbols match first, and a match takes the symbols inside both ends with it: a moved class is one move, not
//! one per method. A symbol whose removed and added copies sit at the same place in the same file was edited in place,
//! not moved, and never matches. Work is bounded: at most `MAX_CANDIDATES` candidates per side and `MAX_PAIRS`
//! similarity comparisons per PR; past the pair limit the similarity pass is dropped whole (exact matches stay).
//!
//! Differences from the donor:
//! - `moveEdits` diffs line hashes with `similar`'s Myers diff instead of jsdiff's `diffArrays`: where a run of equal
//!   hashes could align two ways, the lines counted as edits may differ by that run's placement.
//! - The worker parsed a modified file's old side incrementally from the new tree (`comparisonTrees`); here each side
//!   is parsed on its own, which gives the same tree. Its per-row restriction of the definitions query (an
//!   optimisation for large files) is not ported: every definition is collected.
//! - `MoveFile`'s and `MoveEnd`'s `url` and `headSha` are not ported: the server matches one PR head at a time and
//!   knows both.
//! - A Python line's hash, and the body's, hold how deep the line is in the function: the donor called a function whose
//!   last line left its loop unchanged.
//! - Hashes use the donor's functions over UTF-16 code units, but no test asserts a value; the `hash` string is hex.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser, Tree};

use crate::code::moved_blocks::{BlockKind, BlockScope, FileChanges, change_runs};
use crate::code::semantic_noise::{COMMENTS, ComparisonTexts, SideBlock, comparison_texts};
use crate::code::syntax_scope::{
    DefinitionKind, SyntaxDefinition, SyntaxLanguage, collect_definitions, query,
};
use crate::diff::gaps::{GapHunk, Side};

/// The group a kind matches within (the donor's `MOVE_GROUPS`): a function can become a method, never a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MoveGroup {
    Callable,
    Type,
    Test,
}

/// The kinds that can move, by the group they match within; none for a kind that never moves.
pub fn move_group(kind: DefinitionKind) -> Option<MoveGroup> {
    use DefinitionKind as D;
    match kind {
        D::Function | D::Method => Some(MoveGroup::Callable),
        D::Class | D::Struct | D::Interface | D::Trait | D::Impl => Some(MoveGroup::Type),
        D::Test => Some(MoveGroup::Test),
        _ => None,
    }
}

/// Grammars whose trees share token types: a JavaScript function moved into a TypeScript file still matches.
pub fn language_family(language: SyntaxLanguage) -> &'static str {
    match language {
        SyntaxLanguage::Typescript | SyntaxLanguage::Tsx | SyntaxLanguage::Javascript => "script",
        other => other.as_str(),
    }
}

/// Lines with code a candidate needs: one-line and two-line definitions (getters, stubs) never match.
pub const MIN_LINES: usize = 3;
/// Tokens a candidate needs for an exact match. A three-line getter is about 12.
pub const MIN_TOKENS: usize = 40;
/// Tokens both sides need for a similarity match: small bodies change too much with one edit to compare.
pub const MIN_SIMILAR_TOKENS: usize = 60;
/// Share of a candidate's lines with code that the diff must remove (old side) or add (new side).
pub const MIN_CHANGED: f64 = 0.8;
/// Jaccard similarity of 4-gram sets for a match under the same name, and under another name.
pub const SAME_NAME: f64 = 0.7;
pub const RENAMED: f64 = 0.85;
/// How far a match's similarity must stand above either symbol's next best pair.
pub const MARGIN: f64 = 0.1;
/// Pairs below this similarity are not kept: they are neither matches nor rivals worth a margin.
const FLOOR: f64 = 0.4;
/// The larger token count of a similarity pair is at most this many times the smaller.
pub const SIZE_RATIO: f64 = 1.5;
/// Pairs this far apart in size are still compared, as rivals: a body's 4-gram Jaccard with one `r` times its size is
/// at most about 1/r, so past 1 / (SAME_NAME - MARGIN) a rival can never come within the margin of a match.
const RIVAL_RATIO: f64 = 2.0;
/// Shingles kept per sketch. Bodies with fewer distinct 4-grams keep them all, and compare exactly.
pub const SKETCH: usize = 256;
/// Candidates per file side, per side of a PR, and similarity comparisons per PR.
pub const MAX_FILE_CANDIDATES: usize = 400;
pub const MAX_CANDIDATES: usize = 5000;
pub const MAX_PAIRS: usize = 60_000;
/// Bodies longer than this many lines match, but are not diffed line by line: every line keeps its colour.
const MAX_EDIT_LINES: usize = 4000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolPrint {
    pub kind: DefinitionKind,
    pub name: String,
    /// As a hunk header names it, such as `Store.save()`.
    pub label: String,
    /// First and last line, and the signature's last line, on the print's side.
    pub start: i64,
    pub end: i64,
    pub signature_end: i64,
    /// Tokens, comments and whitespace left out.
    pub tokens: usize,
    /// Lines with code.
    pub lines: usize,
    /// The token stream's hash, the name masked: equal hashes are the same body.
    pub hash: String,
    /// The smallest `SKETCH` hashes of its distinct 4-grams, ascending.
    pub sketch: Vec<u32>,
    /// One hash per line from `start` to `end`: its tokens as written, or 0 for a line without code.
    pub line_hashes: Vec<u32>,
    /// The hash of its comments' texts in order, whitespace squashed; 0 without comments.
    pub comments: u32,
    /// Old side of a modified file: the new lines its removed lines sat between, for the in-place check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<(i64, i64)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePrints {
    pub before: Vec<SymbolPrint>,
    pub after: Vec<SymbolPrint>,
    /// A side held more than `MAX_FILE_CANDIDATES` candidates: the ones past it went unseen, so its family is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub capped: bool,
    /// The file's change blocks, for the blocks matched after the symbols (`moved_blocks`).
    #[serde(skip)]
    pub changes: FileChanges,
}

// ── Hashing ─────────────────────────────────────────────────────────────────

pub(crate) fn fnv(text: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for unit in text.encode_utf16() {
        h = (h ^ unit as u32).wrapping_mul(0x01000193);
    }
    h
}
pub(crate) fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85ebca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2ae35);
    h ^= h >> 16;
    h
}
fn word() -> &'static Regex {
    static WORD: OnceLock<Regex> = OnceLock::new();
    WORD.get_or_init(|| Regex::new(r"[\p{L}\p{N}_$]").unwrap())
}

/// A file's tokens in order: each one's hash, its row, and whether it is a word (a name, a keyword, a number).
#[derive(Clone, Debug, Default)]
pub struct Tokens {
    pub hash: Vec<u32>,
    pub row: Vec<usize>,
    /// In Python, the blocks around each token: nothing else in the stream says a line left its loop. 0 elsewhere.
    pub depth: Vec<u32>,
    /// Rows with a word token: lines with code.
    pub word_rows: Vec<u8>,
    /// Each comment's row and the hash of its text, in order: an exact move whose comments changed is not unchanged.
    pub comments: Vec<(usize, u32)>,
}

/// Every token of a tree, comments left out. One walk with a cursor.
pub fn tree_tokens(tree: &Tree, text: &str, language: SyntaxLanguage) -> Tokens {
    let rows = text.split('\n').count();
    let mut tokens = Tokens {
        word_rows: vec![0; rows + 1],
        ..Tokens::default()
    };
    let block = |node: Node| language == SyntaxLanguage::Python && node.kind() == "block";
    let mut depth = 0;
    let mut cursor = tree.walk();
    'outer: loop {
        let node = cursor.node();
        let comment = COMMENTS.contains(&node.kind());
        if !comment && cursor.goto_first_child() {
            depth += block(node) as u32;
            continue;
        }
        let row = node.start_position().row;
        let value = text.get(node.start_byte()..node.end_byte()).unwrap_or("");
        if comment {
            let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
            if !value.is_empty() {
                tokens.comments.push((row, fnv(&value)));
            }
        } else if value.chars().any(|c| !c.is_whitespace()) {
            let value = value.trim();
            tokens.hash.push(fnv(value));
            tokens.row.push(row);
            tokens.depth.push(depth);
            if word().is_match(value)
                && let Some(w) = tokens.word_rows.get_mut(row)
            {
                *w = 1;
            }
        }
        loop {
            if cursor.goto_next_sibling() {
                continue 'outer;
            }
            if !cursor.goto_parent() {
                break 'outer;
            }
            depth -= block(cursor.node()) as u32;
        }
    }
    tokens
}

/// The first token index at or after `row`.
fn first_at(tokens: &Tokens, row: usize) -> usize {
    tokens.row.partition_point(|&r| r < row)
}

fn row_of(line: i64) -> usize {
    (line - 1).max(0) as usize
}

/// A definition's fingerprint, from its lines' tokens.
pub fn symbol_print(definition: &SyntaxDefinition, tokens: &Tokens) -> Option<SymbolPrint> {
    let from = first_at(tokens, row_of(definition.start));
    let to = first_at(tokens, definition.end.max(0) as usize);
    if to <= from {
        return None;
    }
    let count = to - from;
    // Its own name, as a name or a quoted test title, is masked: a rename keeps the body's hash.
    let name = &definition.name;
    let masked: Vec<u32> = if name.is_empty() {
        Vec::new()
    } else {
        vec![
            fnv(name),
            fnv(&format!("\"{name}\"")),
            fnv(&format!("'{name}'")),
            fnv(&format!("`{name}`")),
        ]
    };
    const NAME: u32 = 0x6e616d65;
    let (mut h1, mut h2): (u32, u32) = (0x811c9dc5, 0x9747b28c);
    // How deep a token is in the definition's own blocks: another depth is another meaning.
    let deeper = |i: usize| {
        tokens.depth[i]
            .wrapping_sub(tokens.depth[from])
            .wrapping_mul(0x9e3779b1)
    };
    let mut stream = Vec::with_capacity(count);
    for i in from..to {
        let hash = tokens.hash[i];
        let t = if masked.contains(&hash) { NAME } else { hash };
        stream.push(t);
        let t = t.wrapping_add(deeper(i));
        h1 = (h1 ^ t).wrapping_mul(0x01000193);
        h2 = mix(h2.wrapping_add(t));
    }
    let mut shingles: Vec<u32> = stream
        .windows(4)
        .map(|w| {
            let mut h = w[0];
            h = (h ^ w[1]).wrapping_mul(0x9e3779b1);
            h = (h ^ w[2]).wrapping_mul(0x85ebca6b);
            h = (h ^ w[3]).wrapping_mul(0xc2b2ae35);
            mix(h)
        })
        .collect();
    shingles.sort_unstable();
    shingles.dedup();
    shingles.truncate(SKETCH);
    let start_row = row_of(definition.start);
    let line_count = (definition.end - definition.start + 1).max(0) as usize;
    let mut line_hashes = vec![0u32; line_count];
    for i in from..to {
        if let Some(h) = line_hashes.get_mut(tokens.row[i] - start_row) {
            *h = ((*h ^ tokens.hash[i].wrapping_add(deeper(i))).wrapping_mul(0x01000193)) | 1;
        }
    }
    let end_row = definition.end.max(0) as usize;
    let lines = (start_row..end_row)
        .map(|r| tokens.word_rows.get(r).copied().unwrap_or(0) as usize)
        .sum();
    let mut comments: u32 = 0;
    for &(row, hash) in &tokens.comments {
        if row >= start_row && row < end_row {
            comments = ((comments ^ hash).wrapping_mul(0x01000193)) | 1;
        }
    }
    Some(SymbolPrint {
        kind: definition.kind,
        name: name.clone(),
        label: definition.label.clone(),
        start: definition.start,
        end: definition.end,
        signature_end: definition.signature_end,
        tokens: count,
        lines,
        hash: format!("{count:x}.{h1:x}.{h2:x}"),
        sketch: shingles,
        line_hashes,
        comments,
        at: None,
    })
}

fn changed_at(changed: &[u8], row: usize) -> bool {
    changed.get(row).is_some_and(|&c| c != 0)
}

/// The candidates of one side of a file: movable definitions with enough code, most of whose lines with code the diff
/// changed. `changed[row]` is 1 for each changed row (0-based) of the side. The flag says the side held more than
/// `MAX_FILE_CANDIDATES`: the rest went unseen.
pub fn side_candidates(
    definitions: &[SyntaxDefinition],
    tokens: &Tokens,
    changed: &[u8],
) -> (Vec<SymbolPrint>, bool) {
    let mut result = Vec::new();
    for definition in definitions {
        if move_group(definition.kind).is_none() {
            continue;
        }
        let (mut code, mut touched, mut signature) = (0usize, 0usize, true);
        for r in row_of(definition.start)..definition.end.max(0) as usize {
            if tokens.word_rows.get(r).copied().unwrap_or(0) == 0 {
                continue;
            }
            code += 1;
            touched += changed_at(changed, r) as usize;
            // Its declaration must change too: a class whose header stays lost (or gained) its members, it did not
            // move.
            if (r as i64) < definition.signature_end && !changed_at(changed, r) {
                signature = false;
            }
        }
        if !signature || code < MIN_LINES || (touched as f64) < code as f64 * MIN_CHANGED {
            continue;
        }
        let Some(print) = symbol_print(definition, tokens) else {
            continue;
        };
        if print.tokens < MIN_TOKENS {
            continue;
        }
        // Past the limit the rest go unseen: the side says so, and its family is not matched.
        if result.len() >= MAX_FILE_CANDIDATES {
            return (result, true);
        }
        result.push(print);
    }
    (result, false)
}

// ── Matching ────────────────────────────────────────────────────────────────

/// One changed file's candidates, as the matcher sees them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveFile {
    /// The file's key: where its marks are kept (`moved_marks::move_marks`).
    pub file: String,
    pub path: String,
    /// The old path of a renamed file: its old side's symbols sat there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_path: Option<String>,
    /// `language_family`.
    pub family: String,
    pub prints: FilePrints,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveEnd {
    pub file: String,
    /// Where the symbol is on its side: the old path for the old side of a renamed file.
    pub path: String,
    /// The path the diff shows the file under: the new path.
    pub diff_path: String,
    pub side: Side,
    /// Empty for a moved block's end. Its label is the function an extract or inline took it from or put it in, else
    /// empty.
    pub name: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
    pub signature_end: i64,
}

/// Each body's per-line token hashes (`SymbolPrint::line_hashes`), for the line diff a view makes when it shows the
/// move (`move_edits`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveLines {
    pub before: Vec<u32>,
    pub after: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolMove {
    pub from: MoveEnd,
    pub to: MoveEnd,
    /// The bodies' tokens are the same, the name aside.
    pub exact: bool,
    pub renamed: bool,
    /// Jaccard similarity of the two bodies' 4-grams: 1 for an exact match.
    pub similarity: f64,
    /// The two bodies' comments differ: an exact move whose comments changed is not unchanged.
    pub comments_changed: bool,
    pub lines: MoveLines,
    /// A moved block of lines (`moved_blocks`), not a symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockKind>,
}

/// Lines the line diff matched between the two bodies, on each side.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KeptLines {
    pub before: Vec<i64>,
    pub after: Vec<i64>,
}

/// A move's line diff (`move_edits`): the lines that differ, and the lines it matched, on each side.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MoveEdits {
    pub before: Vec<i64>,
    pub after: Vec<i64>,
    /// Lines the line diff matched: carried over unchanged. Lines without code (comments, blank lines) are in neither
    /// list: nothing says whether they changed.
    pub kept: KeptLines,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CandidateCounts {
    pub before: usize,
    pub after: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MovesResult {
    pub moves: Vec<SymbolMove>,
    pub candidates: CandidateCounts,
    /// Similarity comparisons made.
    pub compared: usize,
    /// A limit was reached: the similarity pass was dropped, or candidates were left out.
    pub capped: bool,
    pub ms: f64,
}

/// `match_moves`' bounds: candidates per side of a PR, and similarity comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveLimits {
    pub candidates: usize,
    pub pairs: usize,
}

impl Default for MoveLimits {
    fn default() -> Self {
        Self {
            candidates: MAX_CANDIDATES,
            pairs: MAX_PAIRS,
        }
    }
}

struct Candidate<'a> {
    print: &'a SymbolPrint,
    file: usize,
    side: Side,
    group: (&'a str, Option<MoveGroup>),
}

/// The Jaccard similarity of two sets from their bottom-k sketches: exact when both sets are smaller than k.
pub fn sketch_similarity(a: &[u32], b: &[u32]) -> f64 {
    let (mut i, mut j, mut union, mut both) = (0, 0, 0usize, 0usize);
    while union < SKETCH && (i < a.len() || j < b.len()) {
        if j >= b.len() || (i < a.len() && a[i] < b[j]) {
            i += 1;
        } else if i >= a.len() || b[j] < a[i] {
            j += 1;
        } else {
            both += 1;
            i += 1;
            j += 1;
        }
        union += 1;
    }
    if union == 0 {
        0.0
    } else {
        both as f64 / union as f64
    }
}

/// Old and new lines that differ, by a line diff of the bodies' per-line token hashes (lines without code skipped),
/// and the lines it matched. None for bodies too long to diff (`MAX_EDIT_LINES`): a view then neither dims nor counts.
pub fn move_edits(m: &SymbolMove) -> Option<MoveEdits> {
    let lines = |start: i64, all: &[u32]| -> (Vec<i64>, Vec<u32>) {
        all.iter()
            .enumerate()
            .filter(|(_, h)| **h != 0)
            .map(|(i, h)| (start + i as i64, *h))
            .unzip()
    };
    let (old_numbers, old_hashes) = lines(m.from.start, &m.lines.before);
    let (new_numbers, new_hashes) = lines(m.to.start, &m.lines.after);
    if old_hashes.len() + new_hashes.len() > MAX_EDIT_LINES {
        return None;
    }
    let mut edits = MoveEdits::default();
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &old_hashes, &new_hashes) {
        let (tag, old, new) = op.as_tag_tuple();
        if tag == similar::DiffTag::Equal {
            edits.kept.before.extend(&old_numbers[old]);
            edits.kept.after.extend(&new_numbers[new]);
        } else {
            edits.before.extend(&old_numbers[old]);
            edits.after.extend(&new_numbers[new]);
        }
    }
    Some(edits)
}

/// The PR's moved symbols, from the candidates of its changed files. Files of one language family must all be read
/// before their family is matched (the caller's job): a file left out could hold a rival.
pub fn match_moves(files: &[MoveFile], limits: MoveLimits) -> MovesResult {
    let started = Instant::now();
    let mut all: Vec<Candidate> = Vec::new();
    let (mut removed, mut added): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    let mut capped = false;
    for (index, file) in files.iter().enumerate() {
        for side in [Side::Before, Side::After] {
            let (prints, into) = match side {
                Side::Before => (&file.prints.before, &mut removed),
                Side::After => (&file.prints.after, &mut added),
            };
            for print in prints {
                if into.len() >= limits.candidates {
                    capped = true;
                    continue;
                }
                into.push(all.len());
                all.push(Candidate {
                    print,
                    file: index,
                    side,
                    group: (&file.family, move_group(print.kind)),
                });
            }
        }
    }
    // A file that held more candidates than it kept may hide a rival: nothing matches.
    if files.iter().any(|f| f.prints.capped) {
        capped = true;
    }
    let mut result = MovesResult {
        moves: Vec::new(),
        candidates: CandidateCounts {
            before: removed.len(),
            after: added.len(),
        },
        compared: 0,
        capped,
        ms: 0.0,
    };
    // Past the candidate limit a rival may be among those left out: nothing matches.
    if capped {
        result.ms = started.elapsed().as_secs_f64() * 1000.0;
        return result;
    }
    let both: Vec<usize> = removed.iter().chain(&added).copied().collect();
    let mut consumed = vec![false; all.len()];
    let mut excluded = vec![false; all.len()];
    let mut by_side: HashMap<(usize, bool), Vec<usize>> = HashMap::new();
    for &c in &both {
        by_side
            .entry((all[c].file, all[c].side == Side::After))
            .or_default()
            .push(c);
    }
    // A match takes the candidates inside it on its side: they moved with it.
    let take = |c: usize, consumed: &mut Vec<bool>| {
        consumed[c] = true;
        let (start, end) = (all[c].print.start, all[c].print.end);
        for &other in &by_side[&(all[c].file, all[c].side == Side::After)] {
            if all[other].print.start >= start && all[other].print.end <= end {
                consumed[other] = true;
            }
        }
    };
    // Removed and added copies at the same place in the same file: an edit in place.
    let in_place = |from: usize, to: usize| {
        let (from, to) = (&all[from], &all[to]);
        from.file == to.file
            && from
                .print
                .at
                .is_some_and(|(a, b)| a <= to.print.end + 1 && b >= to.print.start - 1)
    };
    // (from, to, exact, similarity)
    let mut matched: Vec<(usize, usize, bool, f64)> = Vec::new();
    // 1. Exact, largest first.
    struct Group {
        removed: Vec<usize>,
        added: Vec<usize>,
        size: usize,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut group_of: HashMap<(&str, Option<MoveGroup>, &str), usize> = HashMap::new();
    for &c in &both {
        let candidate = &all[c];
        let key = (
            candidate.group.0,
            candidate.group.1,
            candidate.print.hash.as_str(),
        );
        let g = *group_of.entry(key).or_insert_with(|| {
            groups.push(Group {
                removed: Vec::new(),
                added: Vec::new(),
                size: 0,
            });
            groups.len() - 1
        });
        let group = &mut groups[g];
        match candidate.side {
            Side::Before => group.removed.push(c),
            Side::After => group.added.push(c),
        }
        group.size = group.size.max(candidate.print.tokens);
    }
    groups.sort_by(|a, b| b.size.cmp(&a.size));
    for group in &groups {
        let r: Vec<usize> = group
            .removed
            .iter()
            .copied()
            .filter(|&c| !consumed[c])
            .collect();
        let a: Vec<usize> = group
            .added
            .iter()
            .copied()
            .filter(|&c| !consumed[c])
            .collect();
        if r.is_empty() || a.is_empty() {
            continue;
        }
        if r.len() == 1 && a.len() == 1 {
            if in_place(r[0], a[0]) {
                excluded[r[0]] = true;
                excluded[a[0]] = true;
                continue;
            }
            matched.push((r[0], a[0], true, 1.0));
            take(r[0], &mut consumed);
            take(a[0], &mut consumed);
            continue;
        }
        // The same body more than once on a side: which copy went where is unknown.
        for c in r.into_iter().chain(a) {
            excluded[c] = true;
        }
    }
    // 2. Similar. Every candidate not yet matched is compared, as a rival at least: a tie's copies and small bodies
    // never match by similarity, but an edited copy that is as near to one of them as to its own original is unknown.
    let tokens = |c: usize| all[c].print.tokens;
    let matchable = |c: usize| !excluded[c] && tokens(c) >= MIN_SIMILAR_TOKENS;
    let mut buckets: HashMap<(&str, Option<MoveGroup>), Vec<usize>> = HashMap::new();
    for &c in removed.iter().filter(|&&c| !consumed[c]) {
        buckets.entry(all[c].group).or_default().push(c);
    }
    for list in buckets.values_mut() {
        list.sort_by_key(|&c| tokens(c));
    }
    struct Pair {
        from: usize,
        to: usize,
        similarity: f64,
        /// Both may match by similarity; any pair counts as a rival.
        matchable: bool,
    }
    let mut pairs: Vec<Pair> = Vec::new();
    let mut partners: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut compared = 0usize;
    'similar: for &to in added.iter().filter(|&&c| !consumed[c]) {
        let Some(list) = buckets.get(&all[to].group) else {
            continue;
        };
        let low = tokens(to) as f64 / RIVAL_RATIO;
        let high = tokens(to) as f64 * RIVAL_RATIO;
        let first = list.partition_point(|&c| (tokens(c) as f64) < low);
        for &from in list[first..]
            .iter()
            .take_while(|&&c| tokens(c) as f64 <= high)
        {
            compared += 1;
            if compared > limits.pairs {
                capped = true;
                break 'similar;
            }
            let similarity = sketch_similarity(&all[from].print.sketch, &all[to].print.sketch);
            if similarity < FLOOR {
                continue;
            }
            let ratio = tokens(from).max(tokens(to)) as f64 / tokens(from).min(tokens(to)) as f64;
            let pair = pairs.len();
            pairs.push(Pair {
                from,
                to,
                similarity,
                matchable: matchable(from) && matchable(to) && ratio <= SIZE_RATIO,
            });
            partners.entry(from).or_default().push(pair);
            partners.entry(to).or_default().push(pair);
        }
    }
    result.compared = compared.min(limits.pairs);
    // Past the pair limit a pair's rival may not have been compared: the similarity pass is dropped whole.
    if !capped {
        let mut order: Vec<usize> = (0..pairs.len()).collect();
        order.sort_by(|&x, &y| {
            pairs[y]
                .similarity
                .total_cmp(&pairs[x].similarity)
                .then(tokens(pairs[y].to).cmp(&tokens(pairs[x].to)))
        });
        for p in order {
            let pair = &pairs[p];
            let (from, to, similarity) = (pair.from, pair.to, pair.similarity);
            if !pair.matchable || consumed[from] || consumed[to] {
                continue;
            }
            let threshold = if all[from].print.name == all[to].print.name {
                SAME_NAME
            } else {
                RENAMED
            };
            if similarity < threshold {
                continue;
            }
            let rival = |c: usize| {
                partners[&c]
                    .iter()
                    .filter(|&&o| o != p && !consumed[pairs[o].from] && !consumed[pairs[o].to])
                    .map(|&o| pairs[o].similarity)
                    .fold(0.0, f64::max)
            };
            if similarity - rival(from).max(rival(to)) < MARGIN {
                continue;
            }
            if in_place(from, to) {
                continue;
            }
            matched.push((from, to, false, similarity));
            take(from, &mut consumed);
            take(to, &mut consumed);
        }
    }
    result.capped = capped;
    // A symbol inside a matched one on both sides moved with it: the outer move says it.
    let inside = |inner: usize, outer: usize| {
        let (i, o) = (&all[inner], &all[outer]);
        inner != outer
            && i.file == o.file
            && i.side == o.side
            && i.print.start >= o.print.start
            && i.print.end <= o.print.end
    };
    let end = |c: usize| -> MoveEnd {
        let candidate = &all[c];
        let file = &files[candidate.file];
        MoveEnd {
            file: file.file.clone(),
            path: match candidate.side {
                Side::Before => file.previous_path.as_ref().unwrap_or(&file.path).clone(),
                Side::After => file.path.clone(),
            },
            diff_path: file.path.clone(),
            side: candidate.side,
            name: candidate.print.name.clone(),
            label: candidate.print.label.clone(),
            start: candidate.print.start,
            end: candidate.print.end,
            signature_end: candidate.print.signature_end,
        }
    };
    let mut moves: Vec<SymbolMove> = matched
        .iter()
        .enumerate()
        .filter(|&(i, m)| {
            !matched
                .iter()
                .enumerate()
                .any(|(j, o)| j != i && inside(m.0, o.0) && inside(m.1, o.1))
        })
        .map(|(_, &(from, to, exact, similarity))| SymbolMove {
            from: end(from),
            to: end(to),
            exact,
            renamed: all[from].print.name != all[to].print.name,
            similarity,
            comments_changed: all[from].print.comments != all[to].print.comments,
            lines: MoveLines {
                before: all[from].print.line_hashes.clone(),
                after: all[to].print.line_hashes.clone(),
            },
            block: None,
        })
        .collect();
    moves.sort_by(|x, y| x.to.file.cmp(&y.to.file).then(x.to.start.cmp(&y.to.start)));
    result.moves = moves;
    result.ms = started.elapsed().as_secs_f64() * 1000.0;
    result
}

/// Whether a patch can hold a moved symbol's end: it removes or adds at least the changed lines a candidate needs
/// (`side_candidates`: `MIN_LINES` lines with code, `MIN_CHANGED` of them changed), counted over the whole patch, since
/// a candidate's changed lines may sit in several hunks.
pub fn patch_may_move(patch: Option<&str>) -> bool {
    let Some(patch) = patch.filter(|p| !p.is_empty()) else {
        return false;
    };
    let need = (MIN_LINES as f64 * MIN_CHANGED).ceil() as usize;
    let (mut removed, mut added) = (0, 0);
    for line in patch.split('\n') {
        if line.starts_with('-') {
            removed += 1;
        } else if line.starts_with('+') {
            added += 1;
        }
        if removed >= need || added >= need {
            return true;
        }
    }
    false
}

// ── A file's two sides ──────────────────────────────────────────────────────

/// Each changed row of a side, as an array the length of its rows; `blocks` are `(row, count)`.
pub fn changed_rows(rows: usize, blocks: &[(usize, usize)]) -> Vec<u8> {
    let mut changed = vec![0u8; rows + 1];
    for &(row, count) in blocks {
        for c in &mut changed[row.min(rows + 1)..(row + count).min(rows + 1)] {
            *c = 1;
        }
    }
    changed
}

/// The before candidates' `at`: the new lines their first and last lines' blocks sit between.
pub fn place_before(
    prints: Vec<SymbolPrint>,
    at: impl Fn(usize) -> (i64, i64),
) -> Vec<SymbolPrint> {
    prints
        .into_iter()
        .map(|print| {
            let first = at(row_of(print.start));
            let last = at(row_of(print.end));
            SymbolPrint {
                at: Some((first.0.min(last.0), first.1.max(last.1))),
                ..print
            }
        })
        .collect()
}

/// What `file_prints` reads (the donor's `SymbolsInput`): a modified file as its new side and hunks, an added or
/// deleted one as its one side.
#[derive(Clone, Debug, PartialEq)]
pub enum SymbolsInput {
    Modified { text: String, hunks: Vec<GapHunk> },
    Added { text: String },
    Deleted { text: String },
}

/// One side of a file for its symbols: its text and changed rows (0-based).
struct SideText {
    text: String,
    changed: Vec<u8>,
}

/// A modified file's sides for its symbols, from the comparison's two texts (`symbolSidesOf`).
struct ModifiedSides {
    before: SideText,
    after: SideText,
    blocks: Vec<SideBlock>,
    after_lines: Vec<String>,
}

impl ModifiedSides {
    fn of(texts: ComparisonTexts) -> Self {
        let rows = |text: &str| text.split('\n').count();
        let blocks = texts.blocks;
        let after_changed = changed_rows(
            rows(&texts.after),
            &blocks
                .iter()
                .map(|b| (b.new_row, b.new_count))
                .collect::<Vec<_>>(),
        );
        let before_changed = changed_rows(
            rows(&texts.before),
            &blocks
                .iter()
                .map(|b| (b.old_row, b.old_count))
                .collect::<Vec<_>>(),
        );
        Self {
            after_lines: texts.after.split('\n').map(String::from).collect(),
            before: SideText {
                text: texts.before,
                changed: before_changed,
            },
            after: SideText {
                text: texts.after,
                changed: after_changed,
            },
            blocks,
        }
    }

    /// A new line that only separates changes (blank, or punctuation alone) or is itself changed belongs to the same
    /// change region: a removed block and an added one parted by blank context lines are one edit in place.
    fn joins(&self, line: i64) -> bool {
        line >= 1
            && line as usize <= self.after_lines.len()
            && (changed_at(&self.after.changed, line as usize - 1)
                || !word().is_match(&self.after_lines[line as usize - 1]))
    }

    fn place(&self, row: usize) -> (i64, i64) {
        let mut offset: i64 = 0;
        for block in &self.blocks {
            if row < block.old_row {
                break;
            }
            if row < block.old_row + block.old_count {
                return (
                    block.new_row as i64 + 1,
                    (block.new_row + block.new_count.max(1)) as i64,
                );
            }
            offset += block.new_count as i64 - block.old_count as i64;
        }
        let line = row as i64 + offset + 1;
        (line, line)
    }

    /// Old row → the new 1-based lines its block sits between.
    fn at(&self, row: usize) -> (i64, i64) {
        let (mut first, mut last) = self.place(row);
        while self.joins(first - 1) {
            first -= 1;
        }
        // A deleted block sits before `last`: the line it sits before may itself join the region.
        if !self.joins(last) {
            return (first, last);
        }
        while self.joins(last + 1) {
            last += 1;
        }
        (first, last)
    }
}

/// What a side's tree gives: its moved-symbol candidates (none read unless some definition could be one), whether some
/// went unseen, and the functions that reach a changed row, for the blocks' extracts and inlines (`moved_blocks`).
#[derive(Default)]
struct SideFound {
    prints: Vec<SymbolPrint>,
    capped: bool,
    scopes: Vec<BlockScope>,
}

fn side_candidates_of(tree: &Tree, side: &SideText, language: SyntaxLanguage) -> SideFound {
    if !side.changed.iter().any(|&c| c != 0) {
        return SideFound::default();
    }
    let definitions = collect_definitions(tree, query(language), language, &side.text);
    let scopes: Vec<BlockScope> = definitions
        .iter()
        .filter(|d| {
            move_group(d.kind) == Some(MoveGroup::Callable)
                && (row_of(d.start)..d.end.max(0) as usize).any(|r| changed_at(&side.changed, r))
        })
        .map(|d| BlockScope {
            name: d.name.clone(),
            label: d.label.clone(),
            start: d.start,
            end: d.end,
            signature_end: d.signature_end,
        })
        .collect();
    // Most files change no whole definition: their tokens are never read.
    let worth = definitions.iter().any(|d| {
        if move_group(d.kind).is_none() || ((d.end - d.start + 1) as usize) < MIN_LINES {
            return false;
        }
        // A candidate's declaration changes too: a class whose header stays is no candidate, however many rows it
        // holds.
        let declared = (row_of(d.start)..d.signature_end.max(0) as usize)
            .any(|r| changed_at(&side.changed, r));
        if !declared {
            return false;
        }
        let touched = (row_of(d.start)..d.end.max(0) as usize)
            .filter(|&r| changed_at(&side.changed, r))
            .count();
        touched >= MIN_LINES
    });
    let (prints, capped) = if worth {
        side_candidates(
            &definitions,
            &tree_tokens(tree, &side.text, language),
            &side.changed,
        )
    } else {
        (Vec::new(), false)
    };
    SideFound {
        prints,
        capped,
        scopes,
    }
}

/// Moved and renamed symbols: the fingerprints of a file's candidates, the definitions most of whose lines its diff
/// removes or adds (the donor worker's `symbols`). An added or deleted file is its one side, parsed once. A modified
/// file comes as its new side and hunks: its old side is the new one with the hunks undone. Errs when the hunks do not
/// match the text or a side does not parse.
pub fn file_prints(language: SyntaxLanguage, input: &SymbolsInput) -> Result<FilePrints, String> {
    let parse = |text: &str| -> Option<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&language.grammar()).ok()?;
        parser.parse(text, None)
    };
    let (text, side) = match input {
        SymbolsInput::Modified { text, hunks } => {
            let texts = comparison_texts(text, hunks).ok_or("The file does not match its diff")?;
            let mut prints = FilePrints::default();
            if !texts.blocks.is_empty() {
                let sides = ModifiedSides::of(texts);
                let (Some(old_tree), Some(new_tree)) =
                    (parse(&sides.before.text), parse(&sides.after.text))
                else {
                    return Err("The file did not parse".into());
                };
                let before = side_candidates_of(&old_tree, &sides.before, language);
                let after = side_candidates_of(&new_tree, &sides.after, language);
                prints.changes = FileChanges {
                    before_scopes: before.scopes,
                    after_scopes: after.scopes,
                    ..change_runs(
                        &sides.before.text,
                        &sides.after.text,
                        &sides.blocks,
                        Some(&|row| sides.at(row)),
                    )
                };
                prints.before = place_before(before.prints, |row| sides.at(row));
                prints.after = after.prints;
                prints.capped = before.capped || after.capped;
            }
            return Ok(prints);
        }
        SymbolsInput::Added { text } => (text, Side::After),
        SymbolsInput::Deleted { text } => (text, Side::Before),
    };
    let whole = SideText {
        text: text.clone(),
        changed: vec![1; text.split('\n').count() + 1],
    };
    let tree = parse(text).ok_or("The file did not parse")?;
    let found = side_candidates_of(&tree, &whole, language);
    let rows = text.lines().count();
    let block = |old_count: usize, new_count: usize| SideBlock {
        old_row: 0,
        old_count,
        new_row: 0,
        new_count,
    };
    Ok(match side {
        Side::After => FilePrints {
            before: Vec::new(),
            after: found.prints,
            capped: found.capped,
            changes: FileChanges {
                after_scopes: found.scopes,
                ..change_runs("", text, &[block(0, rows)], None)
            },
        },
        Side::Before => FilePrints {
            before: found.prints,
            after: Vec::new(),
            capped: found.capped,
            changes: FileChanges {
                before_scopes: found.scopes,
                ..change_runs(text, "", &[block(rows, 0)], None)
            },
        },
    })
}
