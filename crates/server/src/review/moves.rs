//! The PR's moved symbols (#398), then the moved blocks of lines they left, matched across all its files at once, as
//! the donor's moves store
//! (`lib/moved-symbols-core.ts`): each file that can hold a move is fingerprinted, then each language family is matched.
//! A family with a file that could not be read gives no moves: that file could hold a rival, and a wrong "moved from" is
//! worse than none. Not ported: the store's queue, holds and LRU (the actor caches one result per PR revision).

use std::collections::HashMap;

use anvil_core::code::moved_blocks::match_blocks;
use anvil_core::code::moved_marks::{MoveMark, move_input};
use anvil_core::code::moved_symbols::{
    MoveFile, MoveLimits, SymbolMove, file_prints, language_family, match_moves,
};
use anvil_core::code::moved_symbols_plan::{MovesFilePlan, moves_file_plan};
use anvil_core::code::moved_symbols_view::{
    MoveNoteAt, move_edits_label, move_note_lines, move_words,
};
use anvil_core::diff::files::{ChangedFile, FileStatus};
use anvil_core::diff::gaps::{GapPart, Side};

use crate::proto::anvil::v1 as pb;

/// A PR with more files that can hold a move is not matched at all (the donor's `MOVES_MAX_FILES`).
pub const MOVES_MAX_FILES: usize = 300;
/// New sides read at once.
pub const READS_AT_ONCE: usize = 4;

/// The PR's moves, once matched.
#[derive(Clone, Debug, Default)]
pub struct PrMoves {
    pub moves: Vec<SymbolMove>,
    /// `done`, `off` (no file can hold a move), `too-many`, or `incomplete` (a family was left out).
    pub status: &'static str,
}

/// The files that can hold a move, with their plans.
pub fn planned<'a>(
    files: &'a [ChangedFile],
    allowed: &dyn Fn(&str) -> bool,
) -> Vec<(&'a ChangedFile, MovesFilePlan)> {
    files
        .iter()
        .filter_map(|f| moves_file_plan(f, allowed).map(|p| (f, p)))
        .collect()
}

/// A planned file whose new side must be read: a modified or renamed file (an added or deleted one is its patch).
pub fn needs_read(file: &ChangedFile, plan: &MovesFilePlan) -> bool {
    plan.readable && matches!(file.status, FileStatus::Modified | FileStatus::Renamed)
}

/// Fingerprints each planned file (its new side from `afters`, by path) and matches each family whose files were all
/// read. CPU-bound: run off the actor.
pub fn match_pr(
    planned: &[(&ChangedFile, MovesFilePlan)],
    afters: &HashMap<String, String>,
) -> PrMoves {
    if planned.is_empty() {
        return PrMoves {
            moves: Vec::new(),
            status: "off",
        };
    }
    if planned.len() > MOVES_MAX_FILES {
        return PrMoves {
            moves: Vec::new(),
            status: "too-many",
        };
    }
    let mut families: HashMap<&'static str, Option<Vec<MoveFile>>> = HashMap::new();
    for (file, plan) in planned {
        let family = language_family(plan.language);
        let prints = plan
            .readable
            .then(|| move_input(file, afters.get(&file.filename).map(String::as_str), None))
            .flatten()
            .and_then(|input| file_prints(plan.language, &input).ok())
            .filter(|p| !p.capped);
        let entry = families.entry(family).or_insert_with(|| Some(Vec::new()));
        match (prints, entry.as_mut()) {
            (Some(prints), Some(list)) => list.push(MoveFile {
                file: file.filename.clone(),
                path: file.filename.clone(),
                previous_path: file.previous_filename.clone(),
                family: family.into(),
                prints,
            }),
            _ => *entry = None,
        }
    }
    let mut moves = Vec::new();
    let mut incomplete = false;
    for files in families.into_values() {
        let matched = files.map(|f| (match_moves(&f, MoveLimits::default()), f));
        match matched {
            Some((result, files)) if !result.capped => {
                let (blocks, capped) = match_blocks(&files, &result.moves);
                incomplete |= capped;
                moves.extend(result.moves);
                moves.extend(blocks);
            }
            _ => incomplete = true,
        }
    }
    PrMoves {
        moves,
        status: if incomplete { "incomplete" } else { "done" },
    }
}

fn side_word(side: Side) -> String {
    match side {
        Side::Before => "before".into(),
        Side::After => "after".into(),
    }
}

/// Each mark's note, where the diff shows it (`line` 0: at the top of hunk `key`), keyed by hunk.
// shortcut: notes are placed as a unified diff places them; a split diff puts some a row off. Send the layout when
// that matters.
pub fn hunk_notes(parts: &[GapPart], marks: &[MoveMark]) -> HashMap<String, Vec<pb::MoveNote>> {
    let mut notes: HashMap<String, Vec<pb::MoveNote>> = HashMap::new();
    for (mark, at) in marks.iter().zip(move_note_lines(parts, marks, false)) {
        let Some(at) = at else { continue };
        let words = move_words(mark, parts);
        let into = mark.side == Side::After;
        let rename = if mark.renamed {
            format!(
                ", renamed {} {}",
                if into { "from" } else { "to" },
                mark.other.name
            )
        } else {
            String::new()
        };
        let by = if mark.block.is_some() {
            "their text"
        } else {
            "structure"
        };
        let how = if mark.exact {
            "the same code".to_owned()
        } else {
            format!("{}% similar", (mark.similarity * 100.0).round())
        };
        let (key, side, line) = match at {
            MoveNoteAt::Hunk { hunk } => (hunk, mark.side, 0),
            MoveNoteAt::Line { side, line } => {
                let key = hunk_of(parts, side, line).unwrap_or_default();
                (key, side, u32::try_from(line).unwrap_or(0))
            }
        };
        notes.entry(key).or_default().push(pb::MoveNote {
            side: side_word(side),
            line,
            text: format!(
                "{} {}{rename} · {}",
                words.verb,
                words.place,
                move_edits_label(mark)
            ),
            title: format!(
                "{} {}{rename}. Matched by {by}: {how}.",
                words.verb, words.r#where
            ),
            other_path: mark.other.diff_path.clone(),
            other_side: side_word(mark.other.side),
            other_line: u32::try_from(mark.other.start).unwrap_or(0),
            ..Default::default()
        });
    }
    notes
}

/// The hunk that shows `line` on `side`.
fn hunk_of(parts: &[GapPart], side: Side, line: i64) -> Option<String> {
    parts.iter().find_map(|part| match part {
        GapPart::Hunk { key, hunk } => {
            let (start, count) = match side {
                Side::Before => (
                    hunk.old_start,
                    hunk.rows
                        .iter()
                        .filter(|r| r.kind != anvil_core::diff::gaps::RowKind::Add)
                        .count(),
                ),
                Side::After => (
                    hunk.new_start,
                    hunk.rows
                        .iter()
                        .filter(|r| r.kind != anvil_core::diff::gaps::RowKind::Del)
                        .count(),
                ),
            };
            (line >= start && line < start + count as i64).then(|| key.clone())
        }
        GapPart::Gap { .. } => None,
    })
}
