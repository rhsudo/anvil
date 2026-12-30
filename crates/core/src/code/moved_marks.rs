//! A file's moved symbols as the views show them (#398): one `MoveMark` per end of a move in the file. Ported from the
//! pure parts of the donor's `lib/moved-symbols-core.ts`: `MoveMark`, `movesInput`, and the marks its store makes from
//! a family's matched moves (`marksOf`) as `move_marks`.
//!
//! Not ported: the store itself (`createMovesStore`, `movesApi`, `MOVES_MAX_FILES`, `MOVES_PR_ENTRIES`): its PR
//! revisions held per view, least-recently-used eviction, the read queue, recoverable failures and the subscription.
//! That is the donor browser's bookkeeping; Anvil's server reads a PR head's files itself and caches per head.
//!
//! `move_input` reads text only: the donor's `null` (a side that is not text: the family cannot match) and
//! `undefined` (not read yet) are both None here, the caller knowing which it is.

use serde::Serialize;

use crate::code::moved_blocks::BlockKind;
use crate::code::moved_symbols::{MoveEnd, SymbolMove, SymbolsInput, move_edits};
use crate::code::syntax_contents::whole_file_text;
use crate::diff::files::{ChangedFile, FileStatus};
use crate::diff::gaps::{Side, parse_patch};

/// A move's line diff as one end shows it: lines on this side that differ from the other end's body (the move's
/// real edits), and lines the diff matched to the other end's (carried over unchanged).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MarkEdits {
    pub changed: Vec<i64>,
    pub kept: Vec<i64>,
}

/// One end of a move, seen from the file that shows it: where the symbol is here, and where it went or came from.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveMark {
    /// The side of this file the symbol is on: `after` for a symbol that came here, `before` for one that left.
    pub side: Side,
    /// Empty for a moved block, which is no symbol.
    pub name: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
    pub signature_end: i64,
    /// The other end: where it came from (an old side) or went to (a new side).
    pub other: MoveEnd,
    /// Both ends are in this file.
    pub same_file: bool,
    pub exact: bool,
    pub renamed: bool,
    pub similarity: f64,
    /// The two bodies' comments differ.
    pub comments_changed: bool,
    /// None when the bodies are too long to diff: nothing dims or counts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edits: Option<MarkEdits>,
    /// A moved block of lines (`moved_blocks`), not a symbol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockKind>,
}

/// A file's marks from its PR's matched moves (`match_moves`): each end of a move in `file` (a `MoveFile::file` key),
/// by where it starts. The line diff of each body runs here.
pub fn move_marks(moves: &[SymbolMove], file: &str) -> Vec<MoveMark> {
    let mut marks: Vec<MoveMark> = Vec::new();
    for m in moves
        .iter()
        .filter(|m| m.from.file == file || m.to.file == file)
    {
        let edits = move_edits(m);
        for (here, other, side) in [
            (&m.to, &m.from, Side::After),
            (&m.from, &m.to, Side::Before),
        ] {
            if here.file != file {
                continue;
            }
            marks.push(MoveMark {
                side,
                name: here.name.clone(),
                label: here.label.clone(),
                start: here.start,
                end: here.end,
                signature_end: here.signature_end,
                other: other.clone(),
                same_file: m.from.file == m.to.file,
                exact: m.exact,
                renamed: m.renamed,
                similarity: m.similarity,
                comments_changed: m.comments_changed,
                edits: edits.as_ref().map(|e| match side {
                    Side::After => MarkEdits {
                        changed: e.after.clone(),
                        kept: e.kept.after.clone(),
                    },
                    Side::Before => MarkEdits {
                        changed: e.before.clone(),
                        kept: e.kept.before.clone(),
                    },
                }),
                block: m.block,
            });
        }
    }
    marks.sort_by_key(|m| m.start);
    marks
}

/// A file's input for its fingerprints, from its patch or the sides read so far (`after`, `before` as text); None when
/// it cannot be read yet or at all. An added or deleted file's patch holds its whole side; a modified file needs its new
/// side, and is read with the PR's whole patch, whatever hunks a view shows.
pub fn move_input(
    file: &ChangedFile,
    after: Option<&str>,
    before: Option<&str>,
) -> Option<SymbolsInput> {
    let patch = file.patch.as_deref().unwrap_or("");
    match file.status {
        FileStatus::Added => Some(SymbolsInput::Added {
            text: whole_file_text(patch, Side::After).or_else(|| after.map(String::from))?,
        }),
        FileStatus::Deleted => Some(SymbolsInput::Deleted {
            text: whole_file_text(patch, Side::Before).or_else(|| before.map(String::from))?,
        }),
        _ => {
            let text = after?.to_string();
            let hunks = parse_patch(patch);
            (!hunks.is_empty()).then_some(SymbolsInput::Modified { text, hunks })
        }
    }
}
