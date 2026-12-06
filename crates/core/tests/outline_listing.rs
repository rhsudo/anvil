//! Ported from the `outlineListing` cases of the donor's `tests/section-symbols.test.ts` (lines 66, 74 and 80).
//!
//! Dropped:
//! - The file's other cases test `section-symbols.ts` (an Explanation section's Symbols line), not ported here.
//!
//! Differences in form: the donor builds its hunks with `reviewGapHunks` from a host `DiffHunk`; here the same hunk
//! text is read with `parse_patch`, which gives the same rows.

#[path = "support/move_marks.rs"]
mod move_marks;

use std::collections::HashSet;

use anvil_core::code::outline_listing::*;
use anvil_core::code::syntax_scope::{DefinitionKind, SyntaxDefinition};
use anvil_core::diff::gaps::{GapHunk, Side, parse_patch};
use anvil_core::diff::hunk_scopes::SideDefinitions;

fn def(kind: DefinitionKind, name: &str, start: i64, end: i64) -> SyntaxDefinition {
    SyntaxDefinition {
        kind,
        name: name.into(),
        label: name.into(),
        crumb: name.into(),
        crumb_keyword: None,
        start,
        end,
        signature_end: start,
    }
}

// Old file:                       New file:
// 1 export class Store {          1 export class Store {
// 2   flush() {                   2   flush() {
// 3     return 0;                 3     return 1;
// 4   }                           4   }
// 5 }                             5   added() {
// 6 function legacy() {           6     return 2;
// 7   return 0;                   7   }
// 8 }                             8 }
fn hunks() -> Vec<GapHunk> {
    let hunks = parse_patch(
        &[
            "@@ -1,8 +1,8 @@",
            " export class Store {",
            "   flush() {",
            "-    return 0;",
            "+    return 1;",
            "   }",
            "+  added() {",
            "+    return 2;",
            "+  }",
            " }",
            "-function legacy() {",
            "-  return 0;",
            "-}",
        ]
        .join("\n"),
    );
    assert_eq!(hunks.len(), 1);
    hunks
}
fn before() -> Vec<SyntaxDefinition> {
    use DefinitionKind::*;
    vec![
        def(Class, "Store", 1, 5),
        def(Method, "flush", 2, 4),
        def(Function, "legacy", 6, 8),
    ]
}
fn after() -> Vec<SyntaxDefinition> {
    use DefinitionKind::*;
    vec![
        def(Class, "Store", 1, 8),
        def(Method, "flush", 2, 4),
        def(Method, "added", 5, 7),
    ]
}
fn listed(
    options: OutlineOptions<'_>,
    sides: SideDefinitions<'_>,
) -> Option<Vec<(String, &'static str)>> {
    outline_listing(Some(&hunks()), sides, options).map(|listing| {
        listing
            .symbols
            .into_iter()
            .map(|s| (s.id, s.change.as_str()))
            .collect()
    })
}
fn l(id: &str, change: &'static str) -> (String, &'static str) {
    (id.into(), change)
}
const WAITING: OutlineOptions<'static> = OutlineOptions {
    before_parsing: true,
    quiet_lines: None,
    marks: &[],
};

#[test]
fn the_outline_lists_what_the_hunks_change_with_the_old_side_for_removed_symbols() {
    let (a, b) = (after(), before());
    assert_eq!(
        listed(
            OutlineOptions::default(),
            SideDefinitions {
                after: Some(&a),
                before: Some(&b)
            }
        ),
        Some(vec![
            l("class:Store>method:flush", "modified"),
            l("class:Store>method:added", "added"),
            l("function:legacy", "removed"),
        ])
    );
}

#[test]
fn while_the_old_side_is_being_parsed_the_outline_waits() {
    let (a, b) = (after(), before());
    let only_after = SideDefinitions {
        after: Some(&a),
        before: None,
    };
    let both = SideDefinitions {
        after: Some(&a),
        before: Some(&b),
    };
    assert_eq!(listed(WAITING, only_after), None);
    assert_eq!(listed(WAITING, both), None);
    assert_eq!(
        listed(OutlineOptions::default(), SideDefinitions::default()),
        None
    );
}

#[test]
fn an_old_side_that_never_parses_leaves_the_new_side() {
    let a = after();
    // Without the old tree, deleted lines count towards the new file's symbol around where they were.
    // Here that is the class around legacy's old lines: its own lines are its Body item.
    assert_eq!(
        listed(
            OutlineOptions::default(),
            SideDefinitions {
                after: Some(&a),
                before: None
            }
        ),
        Some(vec![
            l("class:Store>method:flush", "modified"),
            l("class:Store>method:added", "added"),
            l("class:Store>@body", "modified"),
        ])
    );
}

#[test]
fn quiet_lines_and_moves_are_left_out_as_the_outline_leaves_them() {
    let (a, b) = (after(), before());
    let both = || SideDefinitions {
        after: Some(&a),
        before: Some(&b),
    };
    // The reader hides flush's change as noise.
    let quiet: HashSet<String> = ["b3", "a3"].iter().map(|k| k.to_string()).collect();
    assert_eq!(
        listed(
            OutlineOptions {
                quiet_lines: Some(&quiet),
                ..OutlineOptions::default()
            },
            both()
        ),
        Some(vec![
            l("class:Store>method:added", "added"),
            l("function:legacy", "removed"),
        ])
    );
    // legacy moved to another file: its old copy is no item here.
    let moved = anvil_core::code::moved_marks::MoveMark {
        end: 8,
        signature_end: 6,
        ..move_marks::mark(
            Side::Before,
            "legacy",
            6,
            move_marks::end("x", "src/other.ts", Side::After, "legacy", 1),
        )
    };
    assert_eq!(
        listed(
            OutlineOptions {
                marks: std::slice::from_ref(&moved),
                ..OutlineOptions::default()
            },
            both()
        ),
        Some(vec![
            l("class:Store>method:flush", "modified"),
            l("class:Store>method:added", "added"),
        ])
    );
}
