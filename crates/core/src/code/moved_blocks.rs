//! Moved blocks: runs of changed lines that left one place and arrived at another, matched over the changed lines that
//! moved symbols (`moved_symbols`) left, within a file and across a language family: statements moved inside or between
//! functions, a function's body pulled out into a new one, or put back into its caller. Ported from the donor's
//! `lib/moved-blocks.ts`.
//!
//! A line compares by its text without indentation; blank lines are skipped. A line with a hidden character never
//! compares, and a security-sensitive file (`diff::safety`) is left out whole. Two passes (`match_blocks`):
//! 1. Exact runs. Three consecutive lines of one change block that each side holds exactly once are a seed; it grows
//!    both ways while the lines stay equal and keep their indentation relative to each other. Longest runs are kept
//!    first, and a run edited in place (re-indented, say) is no move. Runs between the same change blocks, indented by
//!    the same amount and at most `JOIN_GAP` lines apart on both sides, join, the lines between being edits. A block then grows over such a gap to
//!    equal lines too few to be a run (`grow`), which the donor leaves as new.
//! 2. Moved and edited. A change block side that (almost) only removes or adds lines, and each of its paragraphs, is a
//!    unit, compared by the similarity of its token 4-grams. A pair matches at `SIMILAR`, only when it beats every
//!    rival by `MARGIN` and the line diff keeps `MIN_KEPT` of each: near-duplicates, and the same lines in another
//!    order, match nothing.
//!
//! Past a limit the pass is dropped whole: a cut-off never leaves a match whose rival went unseen.
//!
//! A block is a `SymbolMove` with a `BlockKind`, its ends without a name, so its line diff, marks and notes are a moved
//! symbol's. Not ported: `pairMarks` (word marks on the edited lines) and rename sites.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use crate::code::moved_symbols::{
    MoveEnd, MoveFile, MoveLines, SKETCH, SymbolMove, fnv, mix, sketch_similarity,
};
use crate::code::semantic_noise::SideBlock;
use crate::diff::gaps::Side;
use crate::diff::safety::{has_hidden_characters, sensitive_path};

const MIN_LINES: usize = 3;
/// Lines with a word in them that a seed needs, and a run. The donor asks two of a run too: the end of a call in a test
/// (`)`, `.await;`, one assert) then matched any other.
const SEED_SUBSTANTIVE: usize = 2;
const MIN_SUBSTANTIVE: usize = 3;
/// Characters that are not spaces.
const MIN_CHARS: usize = 30;
/// Lines between two exact runs that still join them.
const JOIN_GAP: usize = 2;
const SIMILAR: f64 = 0.85;
const MARGIN: f64 = 0.1;
const SIZE_RATIO: f64 = 1.5;
/// A moved and edited unit's least lines, substantive lines and tokens, and its most lines: a larger one is read by its
/// paragraphs only.
const MIN_SIMILAR_LINES: usize = 4;
const MIN_SIMILAR_SUBSTANTIVE: usize = 3;
const MIN_SIMILAR_TOKENS: usize = 40;
const MAX_UNIT_LINES: usize = 400;
/// Share of each side's lines the line diff of a moved and edited pair must keep.
const MIN_KEPT: f64 = 0.5;
/// Lines on the other side of a change block that still leave it a unit: the call an extract leaves.
const UNIT_OTHER_LINES: usize = 3;
const FLOOR: f64 = 0.4;
const RIVAL_RATIO: f64 = 2.0;
/// Changed lines a file sends at most, and a side of the PR; similarity comparisons per PR.
const MAX_FILE_LINES: usize = 20_000;
const MAX_SIDE_LINES: usize = 100_000;
const MAX_PAIRS: usize = 20_000;
/// Lines longer than this never compare.
const MAX_LINE: usize = 2000;

/// What a moved block is: lines that moved, lines of a function that stays now in a new one that it calls, or lines of
/// a function that went now in its caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Move,
    Extract,
    Inline,
}

/// One change block of a file: its removed and its added lines, each with the line it starts at (from 1).
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeRun {
    pub old_start: i64,
    pub old_lines: Vec<String>,
    pub new_start: i64,
    pub new_lines: Vec<String>,
    /// A modified file's removed lines: the new lines they sit between.
    pub at: Option<(i64, i64)>,
}

impl ChangeRun {
    fn side(&self, side: Side) -> (i64, &[String]) {
        match side {
            Side::Before => (self.old_start, &self.old_lines),
            Side::After => (self.new_start, &self.new_lines),
        }
    }
}

/// A function or method that reaches a changed line, for extracts and inlines.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockScope {
    pub name: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
    pub signature_end: i64,
}

/// A changed file as the block pass reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileChanges {
    pub runs: Vec<ChangeRun>,
    pub before_scopes: Vec<BlockScope>,
    pub after_scopes: Vec<BlockScope>,
    /// More than `MAX_FILE_LINES` changed lines: none are here, and no block of the file's family matches.
    pub capped: bool,
}

/// A file's change blocks, from its two texts (`comparison_texts`); an added or deleted file is one block with an empty
/// side. `at` gives a removed row's place among the new lines, in a modified file.
pub fn change_runs(
    before: &str,
    after: &str,
    blocks: &[SideBlock],
    at: Option<&dyn Fn(usize) -> (i64, i64)>,
) -> FileChanges {
    if blocks
        .iter()
        .map(|b| b.old_count.max(b.new_count))
        .sum::<usize>()
        > MAX_FILE_LINES
    {
        return FileChanges {
            capped: true,
            ..FileChanges::default()
        };
    }
    let (before, after): (Vec<&str>, Vec<&str>) =
        (before.split('\n').collect(), after.split('\n').collect());
    let rows = |lines: &[&str], row: usize, count: usize| -> Vec<String> {
        let lines = lines.iter().skip(row).take(count);
        lines.map(|l| l.to_string()).collect()
    };
    let runs = blocks
        .iter()
        .map(|b| ChangeRun {
            old_start: b.old_row as i64 + 1,
            old_lines: rows(&before, b.old_row, b.old_count),
            new_start: b.new_row as i64 + 1,
            new_lines: rows(&after, b.new_row, b.new_count),
            at: at.filter(|_| b.old_count > 0).map(|at| {
                let (first, last) = (at(b.old_row), at(b.old_row + b.old_count - 1));
                (first.0.min(last.0), first.1.max(last.1))
            }),
        })
        .collect();
    FileChanges {
        runs,
        ..FileChanges::default()
    }
}

/// A changed line that is not blank.
struct Line<'a> {
    file: usize,
    run: usize,
    /// Its change block's side, across the PR: a segment's lines are consecutive.
    seg: usize,
    line: i64,
    /// Its text without indentation, hashed; 0 for a line that never compares.
    key: u32,
    indent: usize,
    substantive: bool,
    chars: usize,
    text: &'a str,
}

struct Segment {
    file: usize,
    run: usize,
    first: usize,
    count: usize,
}

/// One side of the PR: its changed lines, and which a match has taken.
struct Lines<'a> {
    lines: Vec<Line<'a>>,
    taken: Vec<bool>,
    segs: Vec<Segment>,
    /// What a line that never compares hashes to in the line diff: another value on each side, so it is an edit.
    never: u32,
}

fn word() -> &'static Regex {
    static WORD: OnceLock<Regex> = OnceLock::new();
    WORD.get_or_init(|| Regex::new(r"[\p{L}\p{N}_$]").expect("a valid pattern"))
}

impl<'a> Lines<'a> {
    fn read(files: &'a [MoveFile], side: Side) -> Self {
        let (mut lines, mut segs) = (Vec::new(), Vec::new());
        for (f, file) in files.iter().enumerate() {
            let path = match side {
                Side::Before => file.previous_path.as_ref().unwrap_or(&file.path),
                Side::After => &file.path,
            };
            if sensitive_path(path) {
                continue;
            }
            for (r, run) in file.prints.changes.runs.iter().enumerate() {
                let (start, texts) = run.side(side);
                let first = lines.len();
                for (k, text) in texts.iter().enumerate() {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    // Characters, not bytes: a limit is the same in every script.
                    let length = trimmed.chars().count();
                    let compares = length <= MAX_LINE && !has_hidden_characters(text);
                    lines.push(Line {
                        file: f,
                        run: r,
                        seg: segs.len(),
                        line: start + k as i64,
                        key: if compares { fnv(trimmed) | 1 } else { 0 },
                        indent: text.len() - text.trim_start().len(),
                        substantive: length >= 4 && word().is_match(trimmed),
                        chars: trimmed.chars().filter(|c| !c.is_whitespace()).count(),
                        text,
                    });
                }
                segs.push(Segment {
                    file: f,
                    run: r,
                    first,
                    count: lines.len() - first,
                });
            }
        }
        Self {
            taken: vec![false; lines.len()],
            lines,
            segs,
            never: match side {
                Side::Before => 1,
                Side::After => 3,
            },
        }
    }

    fn free(&self, first: usize, count: usize) -> bool {
        !self.taken[first..first + count].contains(&true)
    }

    fn take(&mut self, first: usize, count: usize) {
        self.taken[first..first + count].fill(true);
    }

    /// Takes a file's lines from `start` to `end`: a moved symbol holds them.
    fn take_lines(&mut self, file: usize, start: i64, end: i64) {
        for seg in self.segs.iter().filter(|s| s.file == file) {
            for i in seg.first..seg.first + seg.count {
                self.taken[i] |= (start..=end).contains(&self.lines[i].line);
            }
        }
    }

    fn substantive(&self, first: usize, count: usize) -> usize {
        let lines = &self.lines[first..first + count];
        lines.iter().filter(|l| l.substantive).count()
    }

    fn chars(&self, first: usize, count: usize) -> usize {
        self.lines[first..first + count]
            .iter()
            .map(|l| l.chars)
            .sum()
    }

    /// Each line's hash for the line diff: its text, and its indentation relative to the range's first line.
    fn keys(&self, first: usize, count: usize) -> Vec<u32> {
        let base = self.lines[first].indent;
        self.lines[first..first + count]
            .iter()
            .map(|l| match l.key {
                0 => self.never,
                key => {
                    let indent = (l.indent as u32).wrapping_sub(base as u32);
                    mix(key ^ indent.wrapping_add(4096).wrapping_mul(0x27d4eb2d)) | 1
                }
            })
            .collect()
    }
}

/// A pair of ranges, by index in each side's lines.
#[derive(Clone, Copy)]
struct Range {
    b: usize,
    a: usize,
    b_len: usize,
    a_len: usize,
    exact: bool,
    similarity: f64,
}

/// Whether a removed range and an added one of the same file are one edit in place.
fn in_place(files: &[MoveFile], before: &Lines, after: &Lines, range: &Range) -> bool {
    let (from, to) = (&before.lines[range.b], &after.lines[range.a]);
    if from.file != to.file {
        return false;
    }
    let last = &after.lines[range.a + range.a_len - 1];
    from.run == to.run
        || files[from.file].prints.changes.runs[from.run]
            .at
            .is_some_and(|(first, end)| to.line <= end + 1 && last.line >= first - 1)
}

/// The windows of three lines a side holds exactly once, by their hash.
fn windows(side: &Lines) -> HashMap<u32, usize> {
    let mut found: HashMap<u32, Option<usize>> = HashMap::new();
    for (i, w) in side.lines.windows(3).enumerate() {
        if w[0].seg != w[2].seg
            || w.iter().any(|l| l.key == 0)
            || !side.free(i, 3)
            || side.substantive(i, 3) < SEED_SUBSTANTIVE
        {
            continue;
        }
        let two = mix(w[0].key.wrapping_mul(0x9e3779b1) ^ w[1].key);
        let key = mix(two.wrapping_mul(0x85ebca6b) ^ w[2].key);
        found
            .entry(key)
            .and_modify(|at| *at = None)
            .or_insert(Some(i));
    }
    found
        .into_iter()
        .filter_map(|(key, at)| Some((key, at?)))
        .collect()
}

/// The exact runs: seeds grown both ways, the longest kept first, then joined over small gaps.
fn exact_runs(files: &[MoveFile], before: &mut Lines, after: &mut Lines) -> Vec<Range> {
    let (olds, news) = (windows(before), windows(after));
    let mut runs: HashSet<(usize, usize, usize)> = HashSet::new();
    for (key, &i) in &olds {
        let Some(&j) = news.get(key) else { continue };
        let (b, a) = (&before.lines, &after.lines);
        let same = |x: usize, y: usize| {
            b[x].seg == b[i].seg
                && a[y].seg == a[j].seg
                && b[x].key != 0
                && b[x].key == a[y].key
                && b[x].indent + a[j].indent == b[i].indent + a[y].indent
                && !before.taken[x]
                && !after.taken[y]
        };
        if !(0..3).all(|k| same(i + k, j + k)) {
            continue;
        }
        let mut up = 0;
        while up < i.min(j) && same(i - up - 1, j - up - 1) {
            up += 1;
        }
        let mut down = 3;
        while i + down < b.len() && j + down < a.len() && same(i + down, j + down) {
            down += 1;
        }
        runs.insert((i - up, j - up, up + down));
    }
    let mut runs: Vec<Range> = runs
        .into_iter()
        .map(|(b, a, len)| Range {
            b,
            a,
            b_len: len,
            a_len: len,
            exact: true,
            similarity: 1.0,
        })
        .collect();
    let rank = |r: &Range| (r.b_len, before.chars(r.b, r.b_len));
    runs.sort_by(|x, y| rank(y).cmp(&rank(x)).then((x.b, x.a).cmp(&(y.b, y.a))));
    let mut kept: Vec<Range> = Vec::new();
    for run in runs {
        if run.b_len < MIN_LINES
            || !before.free(run.b, run.b_len)
            || !after.free(run.a, run.a_len)
            || before.substantive(run.b, run.b_len) < MIN_SUBSTANTIVE
            || before.chars(run.b, run.b_len) < MIN_CHARS
            || in_place(files, before, after, &run)
        {
            continue;
        }
        before.take(run.b, run.b_len);
        after.take(run.a, run.a_len);
        kept.push(run);
    }
    kept.sort_by_key(|r| (before.lines[r.b].seg, after.lines[r.a].seg, r.b));
    // Runs indented by another amount are other blocks: in one, the line diff would call one of them edited.
    let shift = |lines: (&Lines, &Lines), r: &Range| {
        lines.0.lines[r.b].indent as i64 - lines.1.lines[r.a].indent as i64
    };
    let mut joined: Vec<Range> = Vec::new();
    for run in kept {
        if let Some(last) = joined.last_mut()
            && before.lines[last.b].seg == before.lines[run.b].seg
            && after.lines[last.a].seg == after.lines[run.a].seg
            && shift((before, after), last) == shift((before, after), &run)
        {
            let (b_end, a_end) = (last.b + last.b_len, last.a + last.a_len);
            if let (Some(b_gap), Some(a_gap)) = (run.b.checked_sub(b_end), run.a.checked_sub(a_end))
                && b_gap <= JOIN_GAP
                && a_gap <= JOIN_GAP
                && before.free(b_end, b_gap)
                && after.free(a_end, a_gap)
            {
                before.take(b_end, b_gap);
                after.take(a_end, a_gap);
                last.b_len = run.b + run.b_len - last.b;
                last.a_len = run.a + run.a_len - last.a;
                last.exact = false;
                continue;
            }
        }
        joined.push(run);
    }
    for block in &mut joined {
        grow(before, after, block);
    }
    for block in joined.iter_mut().filter(|r| !r.exact) {
        block.similarity = kept_share(before, after, block);
    }
    joined
}

/// Grows a block past each of its ends: over an edit of at most `JOIN_GAP` lines on each side, to lines that are equal
/// and as deep, at least as many as the edit has, in the same change blocks. What says they moved is the block they sit beside.
fn grow(before: &mut Lines, after: &mut Lines, block: &mut Range) {
    let deeper = |line: &Line, first: &Line| line.indent as i64 - first.indent as i64;
    for down in [true, false] {
        loop {
            // The lines past the end, nearest first: equal ones after the smallest edit, up to the next difference.
            let step = |lines: &Lines, first: usize, count: usize, n: usize| {
                let i = match down {
                    true => first + count + n,
                    false => first.checked_sub(n + 1)?,
                };
                let line = lines.lines.get(i)?;
                (line.seg == lines.lines[first].seg && !lines.taken[i]).then_some(i)
            };
            let same = |b_gap: usize, a_gap: usize| {
                let old = step(before, block.b, block.b_len, b_gap)?;
                let new = step(after, block.a, block.a_len, a_gap)?;
                let (x, y) = (&before.lines[old], &after.lines[new]);
                let depth = deeper(x, &before.lines[block.b]) == deeper(y, &after.lines[block.a]);
                (x.key != 0 && x.key == y.key && depth).then_some(x.substantive)
            };
            let mut gaps: Vec<(usize, usize)> = (0..=JOIN_GAP)
                .flat_map(|b| (0..=JOIN_GAP).map(move |a| (b, a)))
                .collect();
            gaps.sort_by_key(|(b, a)| b + a);
            let found = gaps.into_iter().find_map(|(b_gap, a_gap)| {
                let equal: Vec<bool> = (0..).map_while(|n| same(b_gap + n, a_gap + n)).collect();
                // A closing bracket alone says nothing, nor do fewer lines than the edit has.
                (equal.contains(&true) && equal.len() >= b_gap.max(a_gap))
                    .then_some((b_gap + equal.len(), a_gap + equal.len()))
            });
            // Every line up to them is free too: a gap over another block's lines is no edit.
            let Some((old, new)) = found.filter(|&(old, new)| {
                (0..old).all(|n| step(before, block.b, block.b_len, n).is_some())
                    && (0..new).all(|n| step(after, block.a, block.a_len, n).is_some())
            }) else {
                break;
            };
            if !down {
                block.b -= old;
                block.a -= new;
            }
            block.b_len += old;
            block.a_len += new;
            block.exact = false;
            before.take(block.b, block.b_len);
            after.take(block.a, block.a_len);
        }
    }
}

/// A unit of the similarity pass: a change block's side, or one of its paragraphs.
struct Unit {
    first: usize,
    count: usize,
    tokens: usize,
    sketch: Vec<u32>,
}

fn unit(side: &Lines, first: usize, count: usize) -> Option<Unit> {
    static TOKENS: OnceLock<Regex> = OnceLock::new();
    let tokens = TOKENS.get_or_init(|| Regex::new(r"[\p{L}\p{N}_$]+|\S").expect("a valid pattern"));
    let lines = &side.lines[first..first + count];
    if !(MIN_SIMILAR_LINES..=MAX_UNIT_LINES).contains(&count)
        || !side.free(first, count)
        || side.substantive(first, count) < MIN_SIMILAR_SUBSTANTIVE
        || lines.iter().any(|l| l.key == 0)
    {
        return None;
    }
    let stream: Vec<u32> = lines
        .iter()
        .flat_map(|l| tokens.find_iter(l.text).map(|t| fnv(t.as_str())))
        .collect();
    if stream.len() < MIN_SIMILAR_TOKENS {
        return None;
    }
    let mut sketch: Vec<u32> = stream
        .windows(4)
        .map(|w| {
            let h = (w[0] ^ w[1]).wrapping_mul(0x9e3779b1);
            let h = (h ^ w[2]).wrapping_mul(0x85ebca6b);
            mix((h ^ w[3]).wrapping_mul(0xc2b2ae35))
        })
        .collect();
    sketch.sort_unstable();
    sketch.dedup();
    sketch.truncate(SKETCH);
    Some(Unit {
        first,
        count,
        tokens: stream.len(),
        sketch,
    })
}

fn units(files: &[MoveFile], lines: &Lines, side: Side) -> Vec<Unit> {
    let mut result = Vec::new();
    for seg in lines.segs.iter().filter(|s| s.count > 0) {
        let run = &files[seg.file].prints.changes.runs[seg.run];
        let (_, other) = run.side(match side {
            Side::Before => Side::After,
            Side::After => Side::Before,
        });
        if other.iter().filter(|l| !l.trim().is_empty()).count() > UNIT_OTHER_LINES {
            continue;
        }
        result.extend(unit(lines, seg.first, seg.count));
        // Its paragraphs: lines parted by a blank line.
        let own = &lines.lines[seg.first..seg.first + seg.count];
        let paragraphs: Vec<usize> = own
            .chunk_by(|x, y| y.line == x.line + 1)
            .map(<[Line]>::len)
            .collect();
        if paragraphs.len() > 1 {
            let mut first = seg.first;
            for count in paragraphs {
                result.extend(unit(lines, first, count));
                first += count;
            }
        }
    }
    result
}

/// The least share of either range's lines that their line diff keeps.
fn kept_share(before: &Lines, after: &Lines, range: &Range) -> f64 {
    let kept: usize = similar::capture_diff_slices(
        similar::Algorithm::Myers,
        &before.keys(range.b, range.b_len),
        &after.keys(range.a, range.a_len),
    )
    .iter()
    .filter(|op| op.tag() == similar::DiffTag::Equal)
    .map(|op| op.old_range().len())
    .sum();
    kept as f64 / range.b_len.max(range.a_len) as f64
}

struct Pair {
    from: usize,
    to: usize,
    similarity: f64,
    matchable: bool,
}

/// The moved and edited blocks; none past `max_pairs` comparisons.
fn similar_ranges(
    files: &[MoveFile],
    before: &mut Lines,
    after: &mut Lines,
    max_pairs: usize,
) -> Option<Vec<Range>> {
    let removed = units(files, before, Side::Before);
    let mut added = units(files, after, Side::After);
    added.sort_by_key(|u| u.tokens);
    let mut pairs: Vec<Pair> = Vec::new();
    let mut of_removed: Vec<Vec<usize>> = vec![Vec::new(); removed.len()];
    let mut of_added: Vec<Vec<usize>> = vec![Vec::new(); added.len()];
    let mut compared = 0;
    for (f, from) in removed.iter().enumerate() {
        let size = from.tokens as f64;
        let start = added.partition_point(|u| (u.tokens as f64) < size / RIVAL_RATIO);
        for (t, to) in added.iter().enumerate().skip(start) {
            let other = to.tokens as f64;
            if other > size * RIVAL_RATIO {
                break;
            }
            compared += 1;
            if compared > max_pairs {
                return None;
            }
            let similarity = sketch_similarity(&from.sketch, &to.sketch);
            if similarity < FLOOR {
                continue;
            }
            of_removed[f].push(pairs.len());
            of_added[t].push(pairs.len());
            pairs.push(Pair {
                from: f,
                to: t,
                similarity,
                matchable: size.max(other) / size.min(other) <= SIZE_RATIO,
            });
        }
    }
    let mut order: Vec<usize> = (0..pairs.len()).collect();
    order.sort_by(|&x, &y| {
        let (x, y) = (&pairs[x], &pairs[y]);
        y.similarity
            .total_cmp(&x.similarity)
            .then(added[y.to].tokens.cmp(&added[x.to].tokens))
    });
    let mut ranges = Vec::new();
    for p in order {
        let free = |pair: &Pair| {
            let (from, to) = (&removed[pair.from], &added[pair.to]);
            before.free(from.first, from.count) && after.free(to.first, to.count)
        };
        let pair = &pairs[p];
        if !pair.matchable || pair.similarity < SIMILAR || !free(pair) {
            continue;
        }
        let rival = of_removed[pair.from]
            .iter()
            .chain(&of_added[pair.to])
            .filter(|&&other| other != p && free(&pairs[other]))
            .map(|&other| pairs[other].similarity)
            .fold(0.0, f64::max);
        if pair.similarity - rival < MARGIN {
            continue;
        }
        let (from, to) = (&removed[pair.from], &added[pair.to]);
        let range = Range {
            b: from.first,
            a: to.first,
            b_len: from.count,
            a_len: to.count,
            exact: false,
            similarity: pair.similarity,
        };
        if in_place(files, before, after, &range) || kept_share(before, after, &range) < MIN_KEPT {
            continue;
        }
        before.take(range.b, range.b_len);
        after.take(range.a, range.a_len);
        ranges.push(range);
    }
    Some(ranges)
}

/// The innermost function around the lines, by where it starts and ends.
fn innermost(scopes: &[BlockScope], first: i64, last: i64) -> Option<&BlockScope> {
    scopes
        .iter()
        .filter(|s| s.start <= first && s.end >= last)
        .min_by_key(|s| s.end - s.start)
}

/// Whether every line of a function's signature changed on its side: the function is new, or went.
fn signature_changed(changes: &FileChanges, side: Side, scope: &BlockScope) -> bool {
    (scope.start..=scope.signature_end).all(|line| {
        changes.runs.iter().any(|run| {
            let (start, lines) = run.side(side);
            (start..start + lines.len() as i64).contains(&line)
        })
    })
}

/// Whether the lines call the function: its name, then its arguments, a generic's types between them allowed.
fn calls(lines: &[String], name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let name = regex::escape(name);
    Regex::new(&format!(
        r"(?:^|[^\p{{L}}\p{{N}}_$]){name}\s*(?:(?:::)?<[^>()]*>)?\("
    ))
    .is_ok_and(|call| lines.iter().any(|l| call.is_match(l)))
}

fn block_move(files: &[MoveFile], before: &Lines, after: &Lines, range: Range) -> SymbolMove {
    let end = |lines: &Lines, side: Side, first: usize, count: usize| {
        let (head, tail) = (&lines.lines[first], &lines.lines[first + count - 1]);
        let file = &files[head.file];
        let mut hashes = vec![0; (tail.line - head.line + 1) as usize];
        for (line, key) in lines.lines[first..].iter().zip(lines.keys(first, count)) {
            hashes[(line.line - head.line) as usize] = key;
        }
        let end = MoveEnd {
            file: file.file.clone(),
            path: match side {
                Side::Before => file.previous_path.as_ref().unwrap_or(&file.path).clone(),
                Side::After => file.path.clone(),
            },
            diff_path: file.path.clone(),
            side,
            name: String::new(),
            label: String::new(),
            start: head.line,
            end: tail.line,
            signature_end: head.line,
        };
        (end, hashes, &file.prints.changes, head.run)
    };
    let (mut from, old_hashes, old, old_run) = end(before, Side::Before, range.b, range.b_len);
    let (mut to, new_hashes, new, new_run) = end(after, Side::After, range.a, range.a_len);
    // Lines between a function that stays and one that is new, or went, where the call to it came, or went.
    let mut kind = BlockKind::Move;
    if let (Some(here), Some(there)) = (
        innermost(&old.before_scopes, from.start, from.end),
        innermost(&new.after_scopes, to.start, to.end),
    ) && here.name != there.name
    {
        let went = signature_changed(old, Side::Before, here);
        let came = signature_changed(new, Side::After, there);
        if came
            && !went
            && to.start > there.signature_end
            && calls(&old.runs[old_run].new_lines, &there.name)
        {
            kind = BlockKind::Extract;
        } else if went
            && !came
            && from.start > here.signature_end
            && calls(&new.runs[new_run].old_lines, &here.name)
        {
            kind = BlockKind::Inline;
        }
        if kind != BlockKind::Move {
            from.label = here.label.clone();
            to.label = there.label.clone();
        }
    }
    SymbolMove {
        from,
        to,
        exact: range.exact,
        renamed: false,
        similarity: range.similarity,
        comments_changed: false,
        lines: MoveLines {
            before: old_hashes,
            after: new_hashes,
        },
        block: Some(kind),
    }
}

/// The PR's moved blocks, from its files' changes, over the lines its moved symbols left. Files of one language family
/// must all be read (the caller's job, as for `match_moves`). The flag says a limit was reached: some or all of the
/// pass was dropped.
pub fn match_blocks(files: &[MoveFile], symbols: &[SymbolMove]) -> (Vec<SymbolMove>, bool) {
    // A file whose lines are not here may hide a rival.
    if files.iter().any(|f| f.prints.changes.capped) {
        return (Vec::new(), true);
    }
    let mut before = Lines::read(files, Side::Before);
    let mut after = Lines::read(files, Side::After);
    if before.lines.len().max(after.lines.len()) > MAX_SIDE_LINES {
        return (Vec::new(), true);
    }
    let index: HashMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.file.as_str(), i))
        .collect();
    for m in symbols {
        for (side, end) in [(&mut before, &m.from), (&mut after, &m.to)] {
            if let Some(&file) = index.get(end.file.as_str()) {
                side.take_lines(file, end.start, end.end);
            }
        }
    }
    let mut ranges = exact_runs(files, &mut before, &mut after);
    let similar = similar_ranges(files, &mut before, &mut after, MAX_PAIRS);
    let capped = similar.is_none();
    ranges.extend(similar.unwrap_or_default());
    let mut blocks: Vec<SymbolMove> = ranges
        .into_iter()
        .map(|range| block_move(files, &before, &after, range))
        .collect();
    blocks.sort_by(|x, y| x.to.file.cmp(&y.to.file).then(x.to.start.cmp(&y.to.start)));
    (blocks, capped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::moved_symbols::{
        MoveLimits, SymbolsInput, file_prints, language_family, match_moves, move_edits,
    };
    use crate::code::syntax_scope::syntax_language;
    use crate::diff::gaps::parse_patch;

    type Texts<'a> = (&'a str, Vec<String>, Vec<String>);

    fn move_file((path, before, after): &Texts) -> MoveFile {
        let language = syntax_language(path).unwrap();
        let text = |lines: &[String]| lines.iter().map(|l| format!("{l}\n")).collect::<String>();
        let (old, new) = (text(before), text(after));
        let input = if before.is_empty() {
            SymbolsInput::Added { text: new }
        } else if after.is_empty() {
            SymbolsInput::Deleted { text: old }
        } else {
            let patch = similar::TextDiff::from_lines(&old, &new)
                .unified_diff()
                .to_string();
            SymbolsInput::Modified {
                hunks: parse_patch(&patch),
                text: new,
            }
        };
        MoveFile {
            file: path.to_string(),
            path: path.to_string(),
            previous_path: None,
            family: language_family(language).into(),
            prints: file_prints(language, &input).unwrap(),
        }
    }
    /// The PR's moved symbols, then its moved blocks.
    fn pr(files: &[Texts]) -> (Vec<SymbolMove>, Vec<SymbolMove>) {
        let files: Vec<MoveFile> = files.iter().map(move_file).collect();
        let symbols = match_moves(&files, MoveLimits::default()).moves;
        let (blocks, capped) = match_blocks(&files, &symbols);
        assert!(!capped);
        (symbols, blocks)
    }
    fn blocks(files: &[Texts]) -> Vec<SymbolMove> {
        pr(files).1
    }
    /// Each block in words: `a.ts:3-8 -> b.ts:5-10 Move`.
    fn spoken(blocks: &[SymbolMove]) -> Vec<String> {
        blocks
            .iter()
            .map(|m| {
                let end = |e: &MoveEnd| format!("{}:{}-{}", e.path, e.start, e.end);
                format!("{} -> {} {:?}", end(&m.from), end(&m.to), m.block.unwrap())
            })
            .collect()
    }
    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|t| t.to_string()).collect()
    }
    fn filler(prefix: &str, count: usize) -> Vec<String> {
        (0..count)
            .map(|i| format!("export const {prefix}{i} = {i};"))
            .collect()
    }
    /// Statements that differ by `seed`, long enough to compare.
    fn statements(seed: &str, count: usize, indent: &str) -> Vec<String> {
        (0..count)
            .map(|i| format!("{indent}totals.{seed}{i} = readings[{i}].value * scale{seed} - offsets.get(\"{seed}{i}\") ?? fallback({i}, \"{seed}\");"))
            .collect()
    }
    /// A function that stays, with `body` inside.
    fn host(name: &str, body: &[String]) -> Vec<String> {
        [
            lines(&[
                &format!("export function {name}(readings: Reading[], totals: Totals): void {{"),
                "  const scale = 2;",
            ]),
            body.to_vec(),
            lines(&["  report(totals);", "}"]),
        ]
        .concat()
    }
    /// The parts, a blank line between each.
    fn parted(parts: &[Vec<String>]) -> Vec<String> {
        parts.join(&String::new())
    }

    #[test]
    fn statements_moved_into_another_files_function_are_one_unchanged_block() {
        let moved = statements("m", 6, "  ");
        let (kept, own) = (statements("k", 2, "  "), statements("j", 2, "  "));
        let found = blocks(&[
            (
                "src/a.ts",
                parted(&[
                    filler("a", 4),
                    host("first", &[kept.clone(), moved.clone()].concat()),
                ]),
                parted(&[filler("a", 4), host("first", &kept)]),
            ),
            (
                "src/b.ts",
                parted(&[filler("b", 4), host("second", &own)]),
                parted(&[
                    filler("b", 4),
                    host("second", &[own.clone(), moved].concat()),
                ]),
            ),
        ]);
        assert_eq!(spoken(&found), ["src/a.ts:10-15 -> src/b.ts:10-15 Move"]);
        assert!(found[0].exact);
        let edits = move_edits(&found[0]).unwrap();
        assert!(edits.before.is_empty() && edits.after.is_empty());
        assert_eq!(edits.kept.before, [10, 11, 12, 13, 14, 15]);
        assert_eq!(edits.kept.after, [10, 11, 12, 13, 14, 15]);
    }

    #[test]
    fn a_block_moved_and_edited_keeps_only_its_edits_out() {
        let moved = statements("m", 8, "  ");
        let mut edited = moved.clone();
        edited[4] = edited[4].replace("scalem", "scaleNext");
        let found = blocks(&[
            (
                "src/a.ts",
                parted(&[filler("a", 3), host("first", &moved)]),
                parted(&[filler("a", 3), host("first", &[])]),
            ),
            (
                "src/b.ts",
                parted(&[filler("b", 3), host("second", &[])]),
                parted(&[filler("b", 3), host("second", &edited)]),
            ),
        ]);
        assert_eq!(found.len(), 1, "{:?}", spoken(&found));
        assert!(!found[0].exact);
        let edits = move_edits(&found[0]).unwrap();
        assert_eq!((edits.before, edits.after), (vec![11], vec![11]));
        assert_eq!(edits.kept.after.len(), 7);
    }

    #[test]
    fn a_block_edited_on_every_third_line_matches_by_similarity() {
        let moved = statements("s", 10, "  ");
        let edited: Vec<String> = moved
            .iter()
            .enumerate()
            .map(|(i, l)| match i % 3 {
                2 => l.replace("fallback(", "fallbackOf("),
                _ => l.clone(),
            })
            .collect();
        let found = blocks(&[
            (
                "src/a.ts",
                parted(&[filler("a", 3), moved, filler("c", 3)]),
                parted(&[filler("a", 3), filler("c", 3)]),
            ),
            (
                "src/b.ts",
                filler("b", 3),
                parted(&[filler("b", 3), edited]),
            ),
        ]);
        assert_eq!(found.len(), 1, "{:?}", spoken(&found));
        assert!(!found[0].exact && found[0].similarity >= SIMILAR);
        assert_eq!(move_edits(&found[0]).unwrap().after, [7, 10, 13]);
    }

    #[test]
    fn a_block_grows_over_an_edit_to_the_lines_beside_it() {
        // Two lines above the first edit and two below the second: too few to be runs of their own.
        let moved = statements("g", 9, "");
        let mut edited = moved.clone();
        edited[2] = "changed.first = one;".into();
        edited[6] = "changed.second = two;".into();
        edited.insert(6, "added.line = three;".into());
        let found = across(&moved, &edited);
        assert_eq!(spoken(&found), ["src/a.ts:5-13 -> src/b.ts:5-14 Move"]);
        assert!(!found[0].exact && found[0].similarity < 1.0);
        let edits = move_edits(&found[0]).unwrap();
        assert_eq!((edits.before, edits.after), (vec![7, 11], vec![7, 11, 12]));
        // Not over a longer edit, nor to fewer lines than the edit has.
        for (edit, by, to) in [(2..3, 3, "10-15"), (1..2, 2, "8-14")] {
            let from = edit.start + 6;
            let mut far = moved.clone();
            far.splice(edit, (0..by).map(|i| format!("rewritten.{i} = {i};")));
            assert_eq!(
                spoken(&across(&moved, &far)),
                [format!("src/a.ts:{from}-13 -> src/b.ts:{to} Move")]
            );
        }
    }

    #[test]
    fn runs_indented_by_different_amounts_are_two_blocks() {
        let (one, two) = (statements("h", 4, ""), statements("i", 4, ""));
        let deeper: Vec<String> = two.iter().map(|l| format!("  {l}")).collect();
        let found = across(
            &[one.clone(), two].concat(),
            &[one, vec!["if (more) {".into()], deeper].concat(),
        );
        assert_eq!(
            spoken(&found),
            [
                "src/a.ts:5-8 -> src/b.ts:5-8 Move",
                "src/a.ts:9-12 -> src/b.ts:10-13 Move"
            ]
        );
        assert!(found.iter().all(|m| m.exact));
    }

    #[test]
    fn the_end_of_a_call_is_no_block() {
        let end = lines(&[
            "  )",
            "  .await;",
            "  assert_eq!(status, 200, \"{r}\", more);",
        ]);
        assert!(across(&end, &end).is_empty());
    }

    #[test]
    fn a_block_moves_within_its_file() {
        let moved = statements("w", 5, "");
        let found = blocks(&[(
            "src/order.ts",
            parted(&[moved.clone(), filler("m", 12)]),
            parted(&[filler("m", 12), moved]),
        )]);
        assert_eq!(
            spoken(&found),
            ["src/order.ts:1-5 -> src/order.ts:14-18 Move"]
        );
    }

    #[test]
    fn a_moved_symbol_is_not_a_block_too() {
        let function = [
            lines(&[
                "export function accumulate(input: number[], limit: number): number {",
                "  let total = 0;",
            ]),
            statements("f", 6, "  "),
            lines(&["  return total;", "}"]),
        ]
        .concat();
        let (symbols, found) = pr(&[
            (
                "src/a.ts",
                parted(&[filler("a", 3), function.clone()]),
                filler("a", 3),
            ),
            (
                "src/b.ts",
                filler("b", 3),
                parted(&[filler("b", 3), function]),
            ),
        ]);
        assert_eq!(symbols.len(), 1);
        assert!(found.is_empty(), "{:?}", spoken(&found));
    }

    /// `removed` leaves one file and `added` arrives in another.
    fn across(removed: &[String], added: &[String]) -> Vec<SymbolMove> {
        blocks(&[
            (
                "src/a.ts",
                parted(&[filler("a", 3), removed.to_vec()]),
                filler("a", 3),
            ),
            (
                "src/b.ts",
                filler("b", 3),
                parted(&[filler("b", 3), added.to_vec()]),
            ),
        ])
    }

    #[test]
    fn two_equally_good_matches_match_nothing() {
        // The same lines twice on one side.
        let moved = statements("t", 6, "");
        assert_eq!(across(&moved, &moved).len(), 1);
        let twice = parted(&[moved.clone(), filler("c", 3), moved.clone()]);
        assert!(across(&moved, &twice).is_empty());
        assert!(across(&twice, &moved).is_empty());
        // Siblings that differ in one line: either could be the move.
        let sibling = |word: &str| {
            let tail = format!("  totals.tail = finish(readings, \"{word}\");");
            [statements("d", 7, ""), vec![tail]].concat()
        };
        let both = parted(&[sibling("first"), filler("c", 3), sibling("second")]);
        assert!(across(&sibling("removed"), &both).is_empty());
        assert_eq!(across(&sibling("removed"), &sibling("first")).len(), 1);
        // Closing brackets, over and over.
        let braces = vec!["  },".to_string(); 200];
        assert!(across(&braces, &braces).is_empty());
    }

    #[test]
    fn the_same_lines_in_another_order_do_not_match() {
        let l = statements("n", 8, "");
        let shuffled: Vec<String> = [7, 3, 5, 1, 6, 0, 4, 2].map(|i| l[i].clone()).to_vec();
        assert!(across(&l, &shuffled).is_empty());
    }

    #[test]
    fn code_indented_in_place_did_not_move() {
        let body = statements("i", 5, "  ");
        let run = "export function run(readings: Reading[], totals: Totals): void {";
        let deeper: Vec<String> = body.iter().map(|l| format!("  {l}")).collect();
        let found = blocks(&[(
            "src/a.ts",
            [lines(&[run]), body, lines(&["}"])].concat(),
            [
                lines(&[run, "  if (readings.length) {"]),
                deeper,
                lines(&["  }", "}"]),
            ]
            .concat(),
        )]);
        assert!(found.is_empty(), "{:?}", spoken(&found));
    }

    #[test]
    fn a_line_moved_out_of_its_block_is_an_edit() {
        // In Python the last line now runs once, not for each item.
        let body = |last: &str| {
            lines(&[
                "for item in items:",
                "    total = compute_total(item, weights)",
                "    record_value(item.name, total)",
                "    notify_listeners(item, total, \"done\")",
                &format!("{last}archive_item(item, total, \"archived\")"),
            ])
        };
        let found = blocks(&[
            (
                "src/a.py",
                parted(&[lines(&["import os"]), body("    ")]),
                lines(&["import os"]),
            ),
            (
                "src/b.py",
                lines(&["import sys"]),
                parted(&[lines(&["import sys"]), body("")]),
            ),
        ]);
        assert_eq!(found.len(), 1, "{:?}", spoken(&found));
        let kept = move_edits(&found[0]).unwrap().kept.after;
        assert_eq!(kept, [3, 4, 5, 6]);
    }

    #[test]
    fn a_lines_length_is_counted_in_characters() {
        let run = |last: &str| {
            let moved = [statements("m", 2, "  "), lines(&[last])].concat();
            across(&moved, &moved).len()
        };
        // Too short to count as the run's third line, in any script.
        assert_eq!((run("  ab;"), run("  品番")), (0, 0));
        assert_eq!((run("  abcd;"), run("  品番価格;")), (1, 1));
        // 2,700 bytes, but 900 characters.
        assert_eq!(run(&format!("  note(\"{}\");", "価".repeat(900))), 1);
    }

    #[test]
    fn sensitive_files_and_hidden_characters_never_compare() {
        let moved = statements("z", 6, "");
        for (from, to) in [
            ("src/auth/session.ts", "src/b.ts"),
            ("src/b.ts", "src/auth/session.ts"),
        ] {
            let found = blocks(&[
                (
                    from,
                    parted(&[filler("a", 3), moved.clone()]),
                    filler("a", 3),
                ),
                (to, filler("b", 3), parted(&[filler("b", 3), moved.clone()])),
            ]);
            assert!(found.is_empty(), "{:?}", spoken(&found));
        }
        let mut hidden = moved.clone();
        hidden[4] = hidden[4].replace("scale", "sc\u{202E}ale");
        let found = across(&hidden, &hidden);
        assert_eq!(spoken(&found), ["src/a.ts:5-10 -> src/b.ts:5-10 Move"]);
        assert!(!found[0].exact);
        let edits = move_edits(&found[0]).unwrap();
        assert_eq!((edits.before, edits.after), (vec![9], vec![9]));
    }

    #[test]
    fn a_file_past_the_limit_stops_its_family() {
        let moved = statements("c", 6, "");
        let mut files = [
            move_file(&(
                "src/a.ts",
                parted(&[filler("a", 3), moved.clone()]),
                filler("a", 3),
            )),
            move_file(&("src/b.ts", filler("b", 3), parted(&[filler("b", 3), moved]))),
            move_file(&("src/big.ts", vec![], filler("x", MAX_FILE_LINES + 1))),
        ];
        assert_eq!(match_blocks(&files, &[]), (vec![], true));
        files[2] = move_file(&("src/big.ts", vec![], filler("x", MAX_FILE_LINES)));
        let (found, capped) = match_blocks(&files, &[]);
        assert_eq!((found.len(), capped), (1, false));
        // Past the comparisons allowed, nothing: a rival could go unseen.
        let mut before = Lines::read(&files, Side::Before);
        let mut after = Lines::read(&files, Side::After);
        let mut ranges = |max| similar_ranges(&files, &mut before, &mut after, max);
        assert!(ranges(0).is_none());
        assert_eq!(ranges(MAX_PAIRS).unwrap().len(), 1);
    }

    /// `flush` with its loop's body in place, and with a call to `applyBatch`, which holds it.
    fn flush() -> (Vec<String>, Vec<String>, Vec<String>) {
        let body = statements("e", 6, "    ");
        let around = |inside: &[String]| {
            [
                lines(&[
                    "export function flush(readings: Reading[], totals: Totals): void {",
                    "  for (const batch of batches(readings)) {",
                ]),
                inside.to_vec(),
                lines(&["  }", "  report(totals);", "}"]),
            ]
            .concat()
        };
        let helper = [
            lines(&["function applyBatch(batch: Reading[], totals: Totals): void {"]),
            body.iter().map(|l| l[2..].to_string()).collect(),
            lines(&["}"]),
        ]
        .concat();
        (
            around(&body),
            around(&lines(&["    applyBatch(batch, totals);"])),
            helper,
        )
    }

    #[test]
    fn a_function_pulled_out_or_put_back_names_both_functions() {
        let (whole, call, helper) = flush();
        let (one, two) = (
            parted(&[filler("f", 3), whole.clone()]),
            parted(&[filler("f", 3), call.clone(), helper.clone()]),
        );
        let labels = |m: &SymbolMove| (m.from.label.clone(), m.to.label.clone());
        let found = blocks(&[("src/flush.ts", one.clone(), two.clone())]);
        assert_eq!(
            spoken(&found),
            ["src/flush.ts:7-12 -> src/flush.ts:13-18 Extract"]
        );
        assert_eq!(labels(&found[0]), ("flush()".into(), "applyBatch()".into()));
        assert!(found[0].exact);

        let found = blocks(&[("src/flush.ts", two, one.clone())]);
        assert_eq!(
            spoken(&found),
            ["src/flush.ts:13-18 -> src/flush.ts:7-12 Inline"]
        );
        assert_eq!(labels(&found[0]), ("applyBatch()".into(), "flush()".into()));

        // Into another file too.
        let found = blocks(&[
            ("src/flush.ts", one, parted(&[filler("f", 3), call])),
            (
                "src/batch.ts",
                filler("g", 2),
                parted(&[filler("g", 2), helper]),
            ),
        ]);
        assert_eq!(
            spoken(&found),
            ["src/flush.ts:7-12 -> src/batch.ts:5-10 Extract"]
        );
    }

    #[test]
    fn without_a_call_or_a_new_function_it_only_moved() {
        let (whole, call, helper) = flush();
        // The new function holds the lines, but nothing calls it from where they were.
        let skips: Vec<String> = call
            .iter()
            .map(|l| l.replace("applyBatch(batch, totals)", "skip(batch)"))
            .collect();
        let found = blocks(&[(
            "src/flush.ts",
            whole.clone(),
            parted(&[skips.clone(), helper.clone()]),
        )]);
        assert_eq!(
            found[0].block,
            Some(BlockKind::Move),
            "{:?}",
            spoken(&found)
        );
        assert!(found[0].from.label.is_empty());
        // Both functions were there before.
        let other = |body: &[String]| {
            [
                lines(&["function applyBatch(batch: Reading[], totals: Totals): void {"]),
                body.to_vec(),
                lines(&["  report(totals);", "}"]),
            ]
            .concat()
        };
        let found = blocks(&[(
            "src/flush.ts",
            parted(&[whole, other(&[])]),
            parted(&[call, other(&helper[1..helper.len() - 1])]),
        )]);
        assert_eq!(
            found[0].block,
            Some(BlockKind::Move),
            "{:?}",
            spoken(&found)
        );
    }

    #[test]
    fn a_call_is_a_name_and_its_arguments() {
        let is = |line: &str| calls(&lines(&[line]), "apply");
        for call in [
            "apply(x)",
            "  self.apply (x)",
            "apply<T>(x)",
            "apply::<T>(x)",
        ] {
            assert!(is(call), "{call}");
        }
        for other in ["reapply(x)", "apply_all(x)", "apply;", "$apply(x)"] {
            assert!(!is(other), "{other}");
        }
        assert!(!calls(&lines(&["f(x)"]), ""));
    }
}
