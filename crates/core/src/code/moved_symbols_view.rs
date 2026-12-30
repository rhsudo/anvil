//! How a diff shows a file's moved symbols (#398): where each move's note sits, its words, the lines it dims, and how
//! much of it changed. Ported from the donor's `lib/moved-symbols-view.ts`.
//!
//! The donor's `parts` are its diff's gap parts; here they are `diff_gaps::GapPart`s, as `crates/server/src/review/pr.rs`
//! `file_parts` builds them (`revealed_parts` over the patch's hunks and gaps): only the `Hunk` parts are read, with
//! their key, starts and row kinds. `moveNoteLines` returns a map keyed by each mark; here `move_note_lines` returns one
//! entry per mark, in the marks' order, None for a mark without a note.

use std::collections::HashSet;

use serde::Serialize;

use crate::code::moved_blocks::BlockKind;
use crate::code::moved_marks::MoveMark;
use crate::code::symbol_outline::line_key;
use crate::diff::gaps::{GapHunk, GapPart, RowKind, Side};

/// Where a move's note goes: under a line of the diff, or at the top of a hunk, above its first row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum MoveNoteAt {
    Line { side: Side, line: i64 },
    Hunk { hunk: String },
}

/// Where a diff shows a moved symbol's note: right above the symbol, so it reads as its heading. Notes sit under a
/// line, so the note goes under the row the diff shows right before the symbol's first line: in a unified diff, that
/// row on either side (a deleted block right above an added symbol), and in a split diff, the row before it on its own
/// side. With no such row in its hunk, the note heads the hunk. A symbol whose first line is not shown has no note.
pub fn move_note_lines(
    parts: &[GapPart],
    marks: &[MoveMark],
    split: bool,
) -> Vec<Option<MoveNoteAt>> {
    marks
        .iter()
        .map(|mark| {
            parts.iter().find_map(|part| match part {
                GapPart::Hunk { key, hunk } => note_at(key, hunk, mark, split),
                GapPart::Gap { .. } => None,
            })
        })
        .collect()
}

/// Where a mark's note goes in one hunk, if its first line is there.
fn note_at(key: &str, hunk: &GapHunk, mark: &MoveMark, split: bool) -> Option<MoveNoteAt> {
    let after = mark.side == Side::After;
    let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
    // The row before, as the diff shows it: its kind and lines; and whether a row before was on the mark's side.
    let (mut previous, mut previous_old, mut previous_new, mut own_before) =
        (None::<RowKind>, 0, 0, false);
    let heads = || MoveNoteAt::Hunk { hunk: key.into() };
    for row in &hunk.rows {
        let own = if after {
            row.kind != RowKind::Del
        } else {
            row.kind != RowKind::Add
        };
        if own && (if after { new_line } else { old_line }) == mark.start {
            // A side's lines are consecutive in a hunk: a row on the mark's side before it is its line before.
            if split || previous == Some(RowKind::Context) {
                return Some(if own_before {
                    MoveNoteAt::Line {
                        side: mark.side,
                        line: mark.start - 1,
                    }
                } else {
                    heads()
                });
            }
            return Some(match previous {
                None => heads(),
                Some(RowKind::Del) => MoveNoteAt::Line {
                    side: Side::Before,
                    line: previous_old,
                },
                Some(_) => MoveNoteAt::Line {
                    side: Side::After,
                    line: previous_new,
                },
            });
        }
        own_before |= own;
        previous = Some(row.kind);
        previous_old = old_line;
        previous_new = new_line;
        if row.kind != RowKind::Add {
            old_line += 1;
        }
        if row.kind != RowKind::Del {
            new_line += 1;
        }
    }
    None
}

/// Where an old line sits among the new lines: its new line if kept, else the line that took its place.
fn new_slot(parts: &[GapPart], line: i64) -> i64 {
    let mut offset = 0;
    for part in parts {
        let GapPart::Hunk { hunk, .. } = part else {
            continue;
        };
        if line < hunk.old_start {
            return line + hunk.new_start - hunk.old_start;
        }
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        for row in &hunk.rows {
            if row.kind != RowKind::Add {
                if old_line == line {
                    return new_line;
                }
                old_line += 1;
            }
            if row.kind != RowKind::Del {
                new_line += 1;
            }
        }
        offset = new_line - old_line;
    }
    line + offset
}

/// A move's words, for its note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MoveWords {
    pub verb: String,
    pub place: String,
    /// The place for a screen reader.
    pub r#where: String,
}

/// A move's words, for its note: "Moved from src/a.ts:12" for another file's, and within the file, which way it went:
/// "Moved up from line 22", "Moved down to line 40". The way is by order in the new file, the old line placed among
/// the new ones through the diff's hunks, so lines added or removed above either end do not turn it around. A moved block
/// says it is lines, and an extract or inline names the other end's function: "Extracted from flush(), line 7".
pub fn move_words(mark: &MoveMark, parts: &[GapPart]) -> MoveWords {
    let into = mark.side == Side::After;
    let other = &mark.other;
    let pulled = match (mark.block, into) {
        (Some(BlockKind::Extract), true) => Some("Extracted from"),
        (Some(BlockKind::Extract), false) => Some("Extracted to"),
        (Some(BlockKind::Inline), true) => Some("Inlined from"),
        (Some(BlockKind::Inline), false) => Some("Inlined into"),
        (Some(BlockKind::Move) | None, _) => None,
    };
    let old_side = if other.side == Side::Before {
        ", old side"
    } else {
        ""
    };
    if let Some(verb) = pulled {
        let (place, r#where) = if mark.same_file {
            (
                format!("{}, line {}", other.label, other.start),
                format!(
                    "{}, line {} of this file{old_side}",
                    other.label, other.start
                ),
            )
        } else {
            (
                format!("{} in {}:{}", other.label, other.path, other.start),
                format!("{} in {}, line {}", other.label, other.path, other.start),
            )
        };
        return MoveWords {
            verb: verb.into(),
            place,
            r#where,
        };
    }
    let moved = if mark.block.is_some() {
        "Lines moved"
    } else {
        "Moved"
    };
    let direction = if into { "from" } else { "to" };
    if !mark.same_file {
        return MoveWords {
            verb: format!("{moved} {direction}"),
            place: format!("{}:{}", other.path, other.start),
            r#where: format!("{}, line {}", other.path, other.start),
        };
    }
    let at = |side: Side, start: i64| match side {
        Side::After => start,
        Side::Before => new_slot(parts, start),
    };
    let (here, there) = (at(mark.side, mark.start), at(other.side, other.start));
    let (from, to) = if into { (there, here) } else { (here, there) };
    let way = if to < from {
        "up "
    } else if to > from {
        "down "
    } else {
        ""
    };
    MoveWords {
        verb: format!("{moved} {way}{direction}"),
        place: format!("line {}", other.start),
        r#where: format!("line {} of this file{old_side}", other.start),
    }
}

/// The lines a diff dims as carried over by a move, by side and line (`a12`, `b9`): only lines the body diff matched to
/// the other end. A comment or blank line, which the diff of code lines cannot vouch for, keeps its change colour.
pub fn moved_line_keys<'a>(marks: impl IntoIterator<Item = &'a MoveMark>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for mark in marks {
        for &line in mark.edits.iter().flat_map(|e| &e.kept) {
            let key = line_key(mark.side, line);
            if seen.insert(key.clone()) {
                result.push(key);
            }
        }
    }
    result
}

/// `n.toLocaleString()` in English: thousands grouped with commas.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn lines(n: usize) -> String {
    format!("{} {}", grouped(n), if n == 1 { "line" } else { "lines" })
}

/// How much of a moved symbol changed, in words, for its note. An exact match has the same code tokens, the name
/// aside: a rename's differing lines are where the name is ("body unchanged"), other differing lines only break or join
/// lines ("reformatted"). Comments are compared on their own ("comments edited"). Bodies too long to diff line by line
/// are not counted ("too large to compare"); an exact one still says so by its tokens.
pub fn move_edits_label(mark: &MoveMark) -> String {
    if mark.exact {
        if mark.comments_changed {
            return "comments edited".into();
        }
        if mark.renamed {
            return "body unchanged".into();
        }
        return if mark.edits.as_ref().is_some_and(|e| !e.changed.is_empty()) {
            "reformatted".into()
        } else {
            "unchanged".into()
        };
    }
    match &mark.edits {
        None => "too large to compare".into(),
        Some(edits) => format!(
            "{} edited{}",
            lines(edits.changed.len()),
            if mark.comments_changed {
                ", comments too"
            } else {
                ""
            }
        ),
    }
}
