//! Move marks for tests of what shows a move (`moved_marks::MoveMark`), as the donor's tests spell them inline.
#![allow(dead_code)]

use anvil_core::code::moved_marks::{MarkEdits, MoveMark};
use anvil_core::code::moved_symbols::MoveEnd;
use anvil_core::code::syntax_scope::DefinitionKind;
use anvil_core::diff::gaps::Side;

/// One end of a move: a function `name` at `start` (ten lines) in `file`, shown under `path`.
pub fn end(file: &str, path: &str, side: Side, name: &str, start: i64) -> MoveEnd {
    MoveEnd {
        file: file.into(),
        path: path.into(),
        diff_path: path.into(),
        side,
        kind: DefinitionKind::Function,
        name: name.into(),
        label: format!("{name}()"),
        start,
        end: start + 9,
        signature_end: start,
    }
}

/// An exact, unrenamed move's mark for a function `name` at `start` (ten lines) on `side`, its other end `other`.
pub fn mark(side: Side, name: &str, start: i64, other: MoveEnd) -> MoveMark {
    MoveMark {
        side,
        kind: DefinitionKind::Function,
        name: name.into(),
        label: format!("{name}()"),
        start,
        end: start + 9,
        signature_end: start,
        other,
        same_file: false,
        exact: true,
        renamed: false,
        similarity: 1.0,
        comments_changed: false,
        edits: Some(MarkEdits {
            changed: vec![],
            kept: vec![],
        }),
    }
}
