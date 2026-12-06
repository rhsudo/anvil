//! Ported from the donor's `tests/review-moves.test.ts`: a move or rename is one review item, its new copy
//! (`tree_symbols::moved_away_ids`).
//!
//! Dropped:
//! - From "an exact move is one item, the new copy; the old copy is none, and mirrors it" (line 56): its
//!   `moveMirrors` checks (the old copy's `away` id, the new copy's `into` tick). `moveMirrors` is not ported
//!   (`tree_symbol_review`'s header). The rest of the case is kept.
//! - "ticking the new copy ticks the old one, and a deleted file whose content all moved becomes Viewed" (line 83): the
//!   donor's Viewed store (`file-view-progress.ts`, `symbol-file-sync.ts`) mirroring ticks across files; not ported.
//!
//! The donor's `reviewItems(all, trivial, movedAway)` is `review_items` of the symbols without the moved-away ones
//! (`symbol_outline`'s header).

#[path = "support/move_marks.rs"]
mod move_marks;

use std::collections::HashSet;

use anvil_core::code::moved_marks::MoveMark;
use anvil_core::code::symbol_outline::{ChangedSymbol, LinePlace, SymbolChange, review_items};
use anvil_core::code::syntax_scope::{DefinitionKind, SyntaxDefinition};
use anvil_core::code::tree_symbol_review::{FileSymbols, counted_ids};
use anvil_core::code::tree_symbols::{TreeSymbolNode, moved_away_ids, symbol_tree};
use anvil_core::diff::gaps::Side;

const OLD: &str = "src/old.ts";
const NEW: &str = "src/new.ts";

fn definition(name: &str, start: i64) -> SyntaxDefinition {
    SyntaxDefinition {
        kind: DefinitionKind::Function,
        name: name.into(),
        label: format!("{name}()"),
        crumb: format!("{name}()"),
        crumb_keyword: None,
        start,
        end: start + 9,
        signature_end: start,
    }
}
fn symbol(name: &str, start: i64, change: SymbolChange) -> ChangedSymbol {
    let side = if change == SymbolChange::Removed {
        Side::Before
    } else {
        Side::After
    };
    ChangedSymbol {
        id: format!("function:{name}"),
        change,
        definition: definition(name, start),
        side,
        parents: vec![],
        first: LinePlace { side, line: start },
        added: if side == Side::Before { 0 } else { 10 },
        deleted: if side == Side::Before { 10 } else { 0 },
    }
}
/// A move's mark as the file on `side` shows it, its other end in `other_file` at `other_start`.
#[allow(clippy::too_many_arguments)]
fn mark(
    side: Side,
    name: &str,
    start: i64,
    other_file: &str,
    other_start: i64,
    exact: bool,
    renamed: bool,
    other_name: &str,
) -> MoveMark {
    let other_side = if side == Side::Before {
        Side::After
    } else {
        Side::Before
    };
    let here = if side == Side::Before { OLD } else { NEW };
    MoveMark {
        same_file: other_file == here,
        exact,
        renamed,
        similarity: if exact { 1.0 } else { 0.8 },
        ..move_marks::mark(
            side,
            name,
            start,
            move_marks::end(other_file, other_file, other_side, other_name, other_start),
        )
    }
}
fn counted(nodes: Vec<TreeSymbolNode>) -> Vec<String> {
    counted_ids(Some(&FileSymbols::Ready { nodes, top: None })).unwrap_or_default()
}
fn tree(all: &[ChangedSymbol], marks: &[MoveMark]) -> Vec<TreeSymbolNode> {
    symbol_tree(all, Some(all), marks, None, &HashSet::new())
}
fn items(all: &[ChangedSymbol], marks: &[MoveMark]) -> Vec<String> {
    let away = moved_away_ids(all, marks);
    let unmoved: Vec<ChangedSymbol> = all
        .iter()
        .filter(|s| !away.contains(&s.id))
        .cloned()
        .collect();
    review_items(&unmoved, &HashSet::new())
        .into_iter()
        .map(|s| s.id)
        .collect()
}

#[test]
fn an_exact_move_is_one_item_the_new_copy_the_old_copy_is_none() {
    let old_all = [
        symbol("parse", 10, SymbolChange::Removed),
        symbol("keep", 30, SymbolChange::Modified),
    ];
    let old_marks = [mark(
        Side::Before,
        "parse",
        10,
        NEW,
        3,
        true,
        false,
        "parse",
    )];
    assert_eq!(
        counted(tree(&old_all, &old_marks)),
        ["function:keep"],
        "The old copy is no item"
    );
    let new_all = [symbol("parse", 3, SymbolChange::Added)];
    let new_nodes = tree(
        &new_all,
        &[mark(Side::After, "parse", 3, OLD, 10, true, false, "parse")],
    );
    assert_eq!(counted(new_nodes), ["function:parse"]);
    // The outline lists the same items.
    assert_eq!(items(&old_all, &old_marks), ["function:keep"]);
}

#[test]
fn a_move_with_edits_and_a_rename_are_one_item_too_an_ambiguous_match_no_mark_leaves_both() {
    let edited = [symbol("parse", 10, SymbolChange::Removed)];
    assert!(
        counted(tree(
            &edited,
            &[mark(
                Side::Before,
                "parse",
                10,
                NEW,
                3,
                false,
                false,
                "parse"
            )]
        ))
        .is_empty()
    );
    // Renamed in the same file: the old name is no item, the new one is.
    let renamed = [
        symbol("load", 10, SymbolChange::Removed),
        symbol("read", 12, SymbolChange::Added),
    ];
    let marks = [
        mark(Side::Before, "load", 10, OLD, 12, true, true, "read"),
        mark(Side::After, "read", 12, OLD, 10, true, true, "load"),
    ];
    assert_eq!(counted(tree(&renamed, &marks)), ["function:read"]);
    assert_eq!(items(&renamed, &marks), ["function:read"]);
    // The matcher reports no move for one source with several destinations: both copies stay items.
    assert_eq!(
        counted(tree(&renamed, &[])),
        ["function:load", "function:read"]
    );
}

#[test]
fn carry_over_a_pair_that_breaks_after_a_push_is_two_items_again() {
    // In the next revision the matcher finds no move: the old copy is an item of its own.
    let old_all = [symbol("parse", 10, SymbolChange::Removed)];
    assert_eq!(counted(tree(&old_all, &[])), ["function:parse"]);
}
