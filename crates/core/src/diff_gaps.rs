//! Ported from the donor's `lib/diff-gaps.ts`: context gaps between the hunks of a patch, revealed from the after
//! side only.
//!
//! The donor ported the gap model, with permission, from quarterdeck (`crates/diff/src/hunk_context.rs`,
//! `context_gap.rs`, `revealed_lines.rs`, `source_lines.rs`, `crates/app/src/diff_view/gap_part.rs`).
//!
//! Unchanged lines are the same on both sides, so a gap needs only the after text: its old line numbers are its new
//! ones plus a fixed offset. The patch already says where each gap starts and ends on both sides; the after text only
//! fills it in, and must agree with every line the patch shows on the new side.
//!
//! Not ported here: explanation topics (`partial`, opaque gaps, `markHidden`, `sealedGaps`, `markElsewhere`) → G7;
//! breadcrumb jumps and pins (`placeOfLine`, `newLineAt`, `hiddenBetween`, `revealSpan`, `pinLines`, `withPins`) →
//! G4; the renderer's slice cache keys (`hunkFingerprint`, `sliceCacheId`, `patchDigest`) are not needed. The donor
//! read hunks from its renderer's parsed diff (`hunksFromDiff`); `parse_patch` reads the patch text directly.

use std::collections::BTreeMap;

use crate::diff_files::FileStatus;

/// One click reveals this many lines, or the rest of the gap.
pub const GAP_STEP: i64 = 20;
/// Gaps between two hunks this short show their lines once the after text is known: a bar would be taller.
pub const SMALL_GAP: i64 = 3;
/// From the donor's `lib/review-diff.ts`: a hunk longer than this renders as slices of `HUNK_SLICE_SIZE` rows, so
/// slices outside the viewport skip style and layout.
pub const HUNK_SLICE_LIMIT: usize = 300;
pub const HUNK_SLICE_SIZE: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Context,
    Add,
    Del,
}

impl RowKind {
    fn sign(self) -> char {
        match self {
            Self::Context => ' ',
            Self::Add => '+',
            Self::Del => '-',
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffRow {
    pub kind: RowKind,
    /// The line without its line feed. A carriage return stays.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GapHunk {
    /// First old line number, as if the old side had a line here.
    pub old_start: i64,
    /// First new line number, as if the new side had a line here.
    pub new_start: i64,
    pub rows: Vec<DiffRow>,
    /// The side's last line has no line feed (`\ No newline at end of file`).
    pub no_eof_old: bool,
    pub no_eof_new: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffGap {
    /// The gap lies before hunk `index`; `index == hunks.len()` is the gap after the last hunk.
    pub index: usize,
    /// First hidden new line.
    pub new_start: i64,
    /// Last hidden new line, inclusive. Unknown below the last hunk until the after text arrives.
    pub new_end: Option<i64>,
    /// Old line = new line + old_offset, anywhere in the gap.
    pub old_offset: i64,
}

/// Lines revealed in one gap: `down` continues the hunk above, `up` the hunk below. `i64::MAX` reveals all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GapReveal {
    pub down: i64,
    pub up: i64,
}
pub type GapReveals = BTreeMap<usize, GapReveal>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapDirection {
    Up,
    Down,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

fn old_count(rows: &[DiffRow]) -> i64 {
    rows.iter().filter(|r| r.kind != RowKind::Add).count() as i64
}
fn new_count(rows: &[DiffRow]) -> i64 {
    rows.iter().filter(|r| r.kind != RowKind::Del).count() as i64
}
fn old_end(h: &GapHunk) -> i64 {
    h.old_start + old_count(&h.rows) - 1
}
fn new_end(h: &GapHunk) -> i64 {
    h.new_start + new_count(&h.rows) - 1
}

/// `@@ -a[,b] +c[,d] @@…` → (a, b, c, d).
fn hunk_header(line: &str) -> Option<(i64, i64, i64, i64)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let side = |s: &str| -> Option<(i64, i64)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let ((a, b), (c, d)) = (side(old)?, side(new)?);
    Some((a, b, c, d))
}

/// The hunks of one file's patch (from its first `@@`) as rows. Rows are read until the header's counts are met, so
/// a trailing empty line is not a row; a `\ No newline at end of file` marker applies to the row before it.
pub fn parse_patch(patch: &str) -> Vec<GapHunk> {
    let mut hunks: Vec<GapHunk> = Vec::new();
    let (mut olds_left, mut news_left, mut last) = (0, 0, None::<RowKind>);
    for line in patch.split('\n') {
        if let Some((a, b, c, d)) = line.starts_with("@@").then(|| hunk_header(line)).flatten() {
            // A side with no lines in the hunk names the line before it, as in `@@ -5,0 +6,2 @@`.
            hunks.push(GapHunk {
                old_start: if b == 0 { a + 1 } else { a },
                new_start: if d == 0 { c + 1 } else { c },
                rows: Vec::new(),
                no_eof_old: false,
                no_eof_new: false,
            });
            (olds_left, news_left, last) = (b, d, None);
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        if line.starts_with('\\') {
            match last {
                Some(RowKind::Del) => hunk.no_eof_old = true,
                Some(RowKind::Add) => hunk.no_eof_new = true,
                Some(RowKind::Context) => (hunk.no_eof_old, hunk.no_eof_new) = (true, true),
                None => {}
            }
            continue;
        }
        if olds_left <= 0 && news_left <= 0 {
            continue;
        }
        let (kind, text) = match line.chars().next() {
            Some('+') => (RowKind::Add, &line[1..]),
            Some('-') => (RowKind::Del, &line[1..]),
            Some(' ') => (RowKind::Context, &line[1..]),
            // An empty context line whose space was stripped.
            _ => (RowKind::Context, line),
        };
        if kind != RowKind::Add {
            olds_left -= 1;
        }
        if kind != RowKind::Del {
            news_left -= 1;
        }
        hunk.rows.push(DiffRow {
            kind,
            text: text.to_string(),
        });
        last = Some(kind);
    }
    hunks
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HunkRange {
    /// As the hunk header shows it: `L120–148`, or `old L9–11` for a hunk that only deletes.
    pub label: String,
    /// In words, for the tooltip and screen readers: "Lines 120 to 148", "Old lines 9 to 11", and the old lines too
    /// where they differ: "Lines 12 to 14 (old lines 9 to 11)".
    pub spoken: String,
}

fn side_range(start: i64, count: i64, prefix: &str, words: &str) -> HunkRange {
    let end = start + count.max(1) - 1;
    if end <= start {
        return HunkRange {
            label: format!("{prefix}L{start}"),
            spoken: format!("{words} {start}"),
        };
    }
    HunkRange {
        label: format!("{prefix}L{start}–{end}"),
        spoken: format!("{words}s {start} to {end}"),
    }
}

/// Where a hunk is, by its new lines, or by its old lines when it only deletes. Every hunk header shows it. Where the
/// old lines differ, they are in the words alone: the header shows one range.
pub fn hunk_range(old_start: i64, new_start: i64, rows: &[DiffRow]) -> HunkRange {
    let adds = rows.iter().any(|r| r.kind == RowKind::Add);
    let deletes = rows.iter().any(|r| r.kind == RowKind::Del);
    if !adds && deletes {
        return side_range(old_start, old_count(rows), "old ", "Old line");
    }
    let after = side_range(new_start, new_count(rows), "", "Line");
    if !deletes {
        return after;
    }
    let before = side_range(old_start, old_count(rows), "old ", "Old line");
    if before.label == format!("old {}", after.label) {
        return after;
    }
    HunkRange {
        spoken: format!("{} ({})", after.spoken, before.spoken.to_lowercase()),
        label: after.label,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HunkCounts {
    pub added: u32,
    pub deleted: u32,
}

pub fn hunk_counts(rows: &[DiffRow]) -> HunkCounts {
    HunkCounts {
        added: rows.iter().filter(|r| r.kind == RowKind::Add).count() as u32,
        deleted: rows.iter().filter(|r| r.kind == RowKind::Del).count() as u32,
    }
}

/// The after text as lines, without line feeds. A final line feed ends the last line; it does not start another.
pub fn after_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The gaps before, between and after the hunks. Each gap must hide as many old lines as new ones; a patch that says
/// otherwise has no gaps to reveal, and this returns `None`.
pub fn diff_gaps(hunks: &[GapHunk], after_line_count: Option<i64>) -> Option<Vec<DiffGap>> {
    let last = hunks.last()?;
    let mut gaps = Vec::new();
    let (mut previous_old, mut previous_new) = (0, 0);
    for (index, hunk) in hunks.iter().enumerate() {
        let old_size = hunk.old_start - 1 - previous_old;
        let new_size = hunk.new_start - 1 - previous_new;
        if new_size < 0 || old_size < 0 || old_size != new_size {
            return None;
        }
        gaps.push(DiffGap {
            index,
            new_start: previous_new + 1,
            new_end: Some(hunk.new_start - 1),
            old_offset: previous_old - previous_new,
        });
        previous_old = old_end(hunk);
        previous_new = new_end(hunk);
    }
    let end = after_line_count.or(last.no_eof_new.then_some(previous_new));
    if end.is_some_and(|e| e < previous_new) {
        return None;
    }
    gaps.push(DiffGap {
        index: hunks.len(),
        new_start: previous_new + 1,
        new_end: end,
        old_offset: previous_old - previous_new,
    });
    Some(gaps)
}

pub fn gap_size(gap: &DiffGap) -> Option<i64> {
    gap.new_end.map(|end| end - gap.new_start + 1)
}

/// Whether `lines` can be the after side of `hunks`: every line the patch shows on the new side is that line.
pub fn matches_after(hunks: &[GapHunk], lines: &[String]) -> bool {
    first_mismatch(hunks, lines).is_none()
}

const BOM: char = '\u{feff}';

/// A line as the comparison sees it: without a carriage return at its end, and line 1 without a byte order mark. A
/// decoder can drop a leading BOM that the patch keeps, and another source can lose the carriage returns of a CRLF
/// file. Neither is a change.
fn same_line(file: Option<&String>, patch: &str, line: i64) -> bool {
    let Some(file) = file else { return false };
    if file == patch {
        return true;
    }
    let strip = |text: &str| -> String {
        let text = if line == 1 {
            text.strip_prefix(BOM).unwrap_or(text)
        } else {
            text
        };
        text.strip_suffix('\r').unwrap_or(text).to_string()
    };
    strip(file) == strip(patch)
}

/// The first new line where `lines` disagrees with `hunks`, or `None` when they agree. A patch that ends without a
/// final line feed and a file with more lines below disagree at the line after the patch's last.
pub fn first_mismatch(hunks: &[GapHunk], lines: &[String]) -> Option<i64> {
    for hunk in hunks {
        let mut line = hunk.new_start;
        for row in hunk.rows.iter().filter(|r| r.kind != RowKind::Del) {
            if !same_line(lines.get((line - 1) as usize), &row.text, line) {
                return Some(line);
            }
            line += 1;
        }
    }
    let last = hunks.last()?;
    if !last.no_eof_new || new_end(last) == lines.len() as i64 {
        return None;
    }
    Some(new_end(last) + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endings {
    Lf,
    /// Every line feed follows a carriage return.
    Crlf,
    /// Some do.
    Mixed,
    None,
}

/// How a text ends its lines, for the diagnostics of a file that does not match its patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineEndings {
    pub endings: Endings,
    pub final_newline: bool,
    pub bom: bool,
}

fn endings_of(total: usize, returns: usize) -> Endings {
    match (total, returns) {
        (0, _) => Endings::None,
        (t, r) if t == r => Endings::Crlf,
        (_, 0) => Endings::Lf,
        _ => Endings::Mixed,
    }
}

pub fn line_endings(text: &str) -> LineEndings {
    LineEndings {
        endings: endings_of(text.matches('\n').count(), text.matches("\r\n").count()),
        final_newline: text.ends_with('\n'),
        bom: text.starts_with(BOM),
    }
}

/// The same, for a patch's new side: its rows end in a carriage return where the file's lines do.
pub fn patch_line_endings(hunks: &[GapHunk]) -> LineEndings {
    let rows: Vec<&DiffRow> = hunks
        .iter()
        .flat_map(|h| h.rows.iter().filter(|r| r.kind != RowKind::Del))
        .collect();
    let returns = rows.iter().filter(|r| r.text.ends_with('\r')).count();
    let first = hunks
        .first()
        .filter(|h| h.new_start == 1)
        .and_then(|h| h.rows.iter().find(|r| r.kind != RowKind::Del));
    LineEndings {
        endings: endings_of(rows.len(), returns),
        final_newline: !hunks.last().is_some_and(|h| h.no_eof_new),
        bom: first.is_some_and(|r| r.text.starts_with(BOM)),
    }
}

/// Reveal `step` lines on one side of a gap, or all of it. The edges of the file reveal towards their hunk.
pub fn reveal_gap(
    reveals: &GapReveals,
    gap: &DiffGap,
    hunk_count: usize,
    direction: GapDirection,
    step: i64,
) -> GapReveals {
    let current = reveals.get(&gap.index).copied().unwrap_or_default();
    let towards = match direction {
        GapDirection::All => GapDirection::All,
        _ if gap.index == 0 => GapDirection::Up,
        _ if gap.index == hunk_count => GapDirection::Down,
        d => d,
    };
    let next = match towards {
        GapDirection::All => GapReveal {
            down: i64::MAX,
            up: i64::MAX,
        },
        GapDirection::Down => GapReveal {
            down: current.down.saturating_add(step),
            ..current
        },
        GapDirection::Up => GapReveal {
            up: current.up.saturating_add(step),
            ..current
        },
    };
    let mut out = reveals.clone();
    out.insert(gap.index, next);
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum GapPart {
    Gap {
        gap: DiffGap,
        /// First and last hidden new lines; `end` is unknown below the last hunk until the after text arrives.
        start: i64,
        end: Option<i64>,
        /// Lines still hidden, if known.
        hidden: Option<i64>,
        /// A hunk lies above or below, so the gap can grow towards it.
        above: bool,
        below: bool,
        /// Lines the view has, next to the hunk above or below, are still hidden.
        more_down: bool,
        more_up: bool,
    },
    Hunk {
        key: String,
        hunk: GapHunk,
    },
}

/// How many lines `lines` has in a row from `start`, going `step`, at most `count`.
fn defined_run(lines: &[String], start: i64, count: i64, step: i64) -> i64 {
    let mut run = 0;
    while run < count {
        let index = start - 1 + run * step;
        if index < 0 || index >= lines.len() as i64 {
            break;
        }
        run += 1;
    }
    run
}

/// The hunks and remaining gaps after revealing lines from the after text. Without the after text, reveals wait and
/// every gap shows as it is in the patch. A gap that is revealed in full joins the hunks on either side of it, and so
/// does a gap between hunks of at most `join_up_to` lines.
pub fn revealed_parts(
    hunks: &[GapHunk],
    gaps: &[DiffGap],
    reveals: &GapReveals,
    lines: Option<&[String]>,
    join_up_to: i64,
) -> Vec<GapPart> {
    let context = |from: i64, count: i64| -> Vec<DiffRow> {
        (0..count)
            .map(|i| DiffRow {
                kind: RowKind::Context,
                text: lines
                    .and_then(|l| l.get((from - 1 + i) as usize))
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect()
    };
    let mut parts = Vec::new();
    let mut current: Option<(String, GapHunk)> = None;
    for gap in gaps {
        let above = gap.index > 0;
        let below = gap.index < hunks.len();
        let size = gap_size(gap);
        let has =
            |from, step| lines.map_or(0, |l| defined_run(l, from, size.unwrap_or(i64::MAX), step));
        let down_to = has(gap.new_start, 1);
        let up_to = size.map_or(0, |s| has(gap.new_start + s - 1, -1));
        let small = above && below && size.is_some_and(|s| s <= join_up_to && down_to == s);
        let reveal = if small {
            GapReveal {
                down: size.unwrap_or(0),
                up: 0,
            }
        } else {
            reveals.get(&gap.index).copied().unwrap_or_default()
        };
        let down = if above {
            reveal.down.min(size.unwrap_or(i64::MAX)).min(down_to)
        } else {
            0
        };
        let up = match size {
            Some(s) if below => reveal.up.min(s - down).min(up_to),
            _ => 0,
        };
        if let Some((_, hunk)) = current.as_mut()
            && down > 0
        {
            hunk.rows.extend(context(gap.new_start, down));
        }
        let hidden = size.map(|s| s - down - up);
        let next = hunks.get(gap.index).filter(|_| below);
        let up_rows = match (next, size) {
            (Some(_), Some(s)) if up > 0 => context(gap.new_start + s - up, up),
            _ => Vec::new(),
        };
        let shifted = |next: &GapHunk, up_rows: Vec<DiffRow>| GapHunk {
            old_start: next.old_start - up,
            new_start: next.new_start - up,
            rows: up_rows
                .into_iter()
                .chain(next.rows.iter().cloned())
                .collect(),
            ..next.clone()
        };
        if hidden == Some(0) {
            if let Some(next) = next {
                match current.as_mut() {
                    Some((_, hunk)) => {
                        hunk.rows.extend(up_rows);
                        hunk.rows.extend(next.rows.iter().cloned());
                        (hunk.no_eof_old, hunk.no_eof_new) = (next.no_eof_old, next.no_eof_new);
                    }
                    None => current = Some((format!("h{}", gap.index), shifted(next, up_rows))),
                }
            }
            continue;
        }
        if let Some((key, hunk)) = current.take() {
            parts.push(GapPart::Hunk { key, hunk });
        }
        parts.push(GapPart::Gap {
            gap: gap.clone(),
            start: gap.new_start + down,
            end: gap.new_end.map(|e| e - up),
            hidden,
            above,
            below,
            more_down: above && down_to > down,
            more_up: below && up_to > up,
        });
        current = next.map(|n| (format!("h{}", gap.index), shifted(n, up_rows)));
    }
    if let Some((key, hunk)) = current {
        parts.push(GapPart::Hunk { key, hunk });
    }
    parts
}

/// The gap that hides a line, if any. Before-side lines map through the gap's offset.
pub fn gap_containing(gaps: &[DiffGap], side: Side, line: i64) -> Option<&DiffGap> {
    gaps.iter().find(|gap| {
        let n = if side == Side::After {
            line
        } else {
            line - gap.old_offset
        };
        n >= gap.new_start && gap.new_end.is_none_or(|end| n <= end)
    })
}

/// A hunk, or a window of a long one, as a patch for the renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffSlice {
    pub key: String,
    /// A one-file patch with a `diff --git a/source b/source` header; the UI names the file.
    pub patch: String,
    /// Rendered rows in each layout, for a height estimate before the slice is laid out.
    pub unified_rows: u32,
    pub split_rows: u32,
    pub old_lines: (i64, i64),
    pub new_lines: (i64, i64),
}

/// Rows a split layout draws: a context row is one, a run of changes is as long as its longer side.
fn split_rows(rows: &[DiffRow]) -> u32 {
    let (mut total, mut dels, mut adds) = (0, 0, 0);
    for row in rows {
        match row.kind {
            RowKind::Del => dels += 1,
            RowKind::Add => adds += 1,
            RowKind::Context => {
                total += 1 + u32::max(dels, adds);
                (dels, adds) = (0, 0);
            }
        }
    }
    total + u32::max(dels, adds)
}

/// A hunk as one or more patches for the renderer. A hunk longer than `limit` rows renders as slices of `size` rows,
/// so slices outside the viewport skip style and layout. Source numbers are kept, so line numbers still address the
/// original lines.
pub fn hunk_slices(
    key: &str,
    hunk: &GapHunk,
    status: FileStatus,
    limit: usize,
    size: usize,
) -> Vec<DiffSlice> {
    let rows = &hunk.rows;
    let windows: Vec<(usize, usize)> = if rows.len() <= limit {
        vec![(0, rows.len())]
    } else {
        (0..rows.len())
            .step_by(size)
            .map(|from| (from, rows.len().min(from + size)))
            .collect()
    };
    let last_old = rows.iter().rposition(|r| r.kind != RowKind::Add);
    let last_new = rows.iter().rposition(|r| r.kind != RowKind::Del);
    let (added, deleted) = (status == FileStatus::Added, status == FileStatus::Deleted);
    let prefix = format!(
        "diff --git a/source b/source\n{}--- {}\n+++ {}\n",
        if added {
            "new file mode 100644\n"
        } else if deleted {
            "deleted file mode 100644\n"
        } else {
            ""
        },
        if added { "/dev/null" } else { "a/source" },
        if deleted { "/dev/null" } else { "b/source" },
    );
    let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
    let many = windows.len() > 1;
    windows
        .into_iter()
        .enumerate()
        .map(|(index, (from, to))| {
            let window = &rows[from..to];
            let (olds, news) = (old_count(window), new_count(window));
            let mut body = String::new();
            for (i, row) in window.iter().enumerate() {
                body.push(row.kind.sign());
                body.push_str(&row.text);
                body.push('\n');
                let at = Some(from + i);
                if (hunk.no_eof_old && at == last_old) || (hunk.no_eof_new && at == last_new) {
                    body.push_str("\\ No newline at end of file\n");
                }
            }
            let header = format!(
                "@@ -{},{olds} +{},{news} @@",
                if olds > 0 { old_line } else { old_line - 1 },
                if news > 0 { new_line } else { new_line - 1 },
            );
            let slice = DiffSlice {
                key: if many {
                    format!("{key}:{index}")
                } else {
                    key.to_string()
                },
                patch: format!("{prefix}{header}\n{body}"),
                unified_rows: window.len() as u32,
                split_rows: split_rows(window),
                old_lines: (old_line, old_line + olds - 1),
                new_lines: (new_line, new_line + news - 1),
            };
            old_line += olds;
            new_line += news;
            slice
        })
        .collect()
}

/// The text of the shown lines on each side, for the selection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShownLines {
    pub before: BTreeMap<i64, String>,
    pub after: BTreeMap<i64, String>,
}

pub fn shown_lines(parts: &[GapPart]) -> ShownLines {
    let mut shown = ShownLines::default();
    for part in parts {
        let GapPart::Hunk { hunk, .. } = part else {
            continue;
        };
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        for row in &hunk.rows {
            if row.kind != RowKind::Add {
                shown.before.insert(old_line, row.text.clone());
                old_line += 1;
            }
            if row.kind != RowKind::Del {
                shown.after.insert(new_line, row.text.clone());
                new_line += 1;
            }
        }
    }
    shown
}

/// Selected lines as text. When some of them are hidden, each shown line is prefixed by its number, unless
/// `numbered` is false.
pub fn shown_selection(
    lines: &BTreeMap<i64, String>,
    start: i64,
    end: i64,
    numbered: bool,
) -> String {
    let (from, to) = (start.min(end), start.max(end));
    let selected: Vec<(i64, &str)> = (from..=to)
        .filter_map(|line| {
            lines
                .get(&line)
                .map(|t| (line, t.strip_suffix('\r').unwrap_or(t)))
        })
        .collect();
    let complete = selected.len() as i64 == to - from + 1;
    selected
        .iter()
        .map(|(line, text)| {
            if complete || !numbered {
                text.to_string()
            } else {
                format!("{line}: {text}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
