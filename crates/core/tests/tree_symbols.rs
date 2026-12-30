//! Ported from the donor's `tests/tree-symbols.test.ts`: the Changes tree's symbol rows (`tree_symbols`) from the
//! outline's `changed_symbols()`, with real tree-sitter.
//!
//! Dropped:
//! - Nothing from "changes outside every definition make the first row…" (line 112): its quiet lines are
//!   `top_level_changes`' `skip`, which is ported, so the case is whole.
//! - "paths: files keep the diff order…" (line 204), "paths: repeated names stay apart…" (line 246) and "a row's
//!   ancestors…" (line 310): they test `tree-symbol-paths.ts`, the donor tree widget's fake-path encoding, which Anvil
//!   does not port.
//!
//! Differences in form: patches built with jsdiff's `structuredPatch` are built with `similar`
//! (`support/syntax_scope_fixture.rs`), with ambiguous runs slid to jsdiff's cut (`support/slid_hunks.rs`).

#[path = "support/syntax_scope_fixture.rs"]
mod fixture;
#[path = "support/move_marks.rs"]
mod move_marks;
#[path = "support/slid_hunks.rs"]
mod slid_hunks;

use std::collections::HashSet;

use anvil_core::code::moved_blocks::BlockKind;
use anvil_core::code::symbol_outline::*;
use anvil_core::code::syntax_scope::{
    DefinitionKind, SyntaxDefinition, SyntaxLanguage, definitions,
};
use anvil_core::code::tree_symbols::*;
use anvil_core::diff::gaps::{GapHunk, RowKind, Side};
use anvil_core::diff::hunk_scopes::SideDefinitions;

fn hunks_of(before: &[String], after: &[String]) -> Vec<GapHunk> {
    slid_hunks::slid(fixture::hunks_of(before, after))
}
fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}
fn parse(lines: &[String]) -> Vec<SyntaxDefinition> {
    definitions(
        SyntaxLanguage::Typescript,
        &format!("{}\n", lines.join("\n")),
    )
    .expect("parses")
    .definitions
}
fn none() -> HashSet<String> {
    HashSet::new()
}

fn before_lines() -> Vec<String> {
    let mut v = s(&[
        "import { a } from 'a';",
        "",
        "export class Store {",
        "  items = 1;",
        "  flush() {",
        "    return 1;",
        "  }",
        "  keep() {",
        "    return 2;",
        "  }",
        "}",
        "",
    ]);
    v.extend((0..8).map(|i| format!("export const pad{i} = {i};")));
    v.extend(s(&["", "export function gone() {", "  return 0;", "}"]));
    v
}
fn after_lines() -> Vec<String> {
    let mut v = s(&[
        "import { a } from 'a';",
        "import {",
        "  b,",
        "} from 'b';",
        "",
        "export class Store {",
        "  items = 1;",
        "  flush() {",
        "    return 2;",
        "  }",
        "  keep() {",
        "    return 2;",
        "  }",
        "}",
        "",
    ]);
    v.extend((0..8).map(|i| format!("export const pad{i} = {i};")));
    v.extend(s(&[
        "",
        "export function added() {",
        "  if (Math.random()) return 3;",
        "  return 4;",
        "}",
    ]));
    v
}

struct File {
    hunks: Vec<GapHunk>,
    after: Vec<SyntaxDefinition>,
    before: Vec<SyntaxDefinition>,
    all: Vec<ChangedSymbol>,
}
impl File {
    fn defs(&self) -> SideDefinitions<'_> {
        SideDefinitions {
            after: Some(&self.after),
            before: Some(&self.before),
        }
    }
}
fn file() -> File {
    let hunks = hunks_of(&before_lines(), &after_lines());
    let (after, before) = (parse(&after_lines()), parse(&before_lines()));
    let all = changed_symbols(
        &hunks,
        SideDefinitions {
            after: Some(&after),
            before: Some(&before),
        },
        None,
    )
    .expect("symbols");
    File {
        hunks,
        after,
        before,
        all,
    }
}

#[derive(Debug, PartialEq)]
struct Brief(String, TreeChange, i64, i64, Vec<Brief>);
fn brief(nodes: &[TreeSymbolNode]) -> Vec<Brief> {
    nodes
        .iter()
        .map(|n| {
            Brief(
                n.definition.name.clone(),
                n.change,
                n.added,
                n.deleted,
                brief(&n.children),
            )
        })
        .collect()
}
fn leaf(name: &str, change: TreeChange, added: i64, deleted: i64) -> Brief {
    Brief(name.into(), change, added, deleted, vec![])
}

#[test]
fn a_method_changed_in_an_unchanged_class_nests_under_a_context_row() {
    let f = file();
    assert_eq!(f.hunks.len(), 2);
    let nodes = symbol_tree(&f.all, None, &[], None, &none());
    assert_eq!(
        brief(&nodes),
        vec![
            Brief(
                "Store".into(),
                TreeChange::Context,
                0,
                0,
                vec![leaf("flush", TreeChange::Modified, 1, 1)]
            ),
            // The diff pairs the two functions' closing braces: those lines are unchanged.
            leaf("gone", TreeChange::Removed, 0, 2),
            leaf("added", TreeChange::Added, 3, 0),
        ]
    );
    // The context row carries the class's definition, and Viewed on it marks the symbols under it.
    assert_eq!(nodes[0].definition.kind, DefinitionKind::Class);
    assert_eq!(nodes[0].symbol, None);
    assert_eq!(
        changed_ids(&nodes[0]),
        vec![nodes[0].children[0].id.clone()]
    );
    assert_eq!(
        Some(&nodes[0].children[0].id),
        f.all
            .iter()
            .find(|s| s.definition.name == "flush")
            .map(|s| &s.id)
    );
}

#[test]
fn changes_outside_every_definition_make_the_first_row_and_rows_add_up() {
    let f = file();
    let top = top_level_changes(&f.hunks, f.defs(), None).expect("top");
    // A multi-line import reads as imports.
    assert_eq!((top.added, top.deleted, top.imports), (3, 0, true));
    assert_eq!(
        top.lines.len(),
        3,
        "Each changed top-level line is named, for the scrolled-through ticks"
    );
    assert_eq!(
        top.first,
        LinePlace {
            side: Side::After,
            line: top.lines[0][1..].parse().unwrap()
        }
    );
    fn sum(nodes: &[TreeSymbolNode]) -> (i64, i64) {
        nodes.iter().fold((0, 0), |total, node| {
            let (a, d) = sum(&node.children);
            (total.0 + node.added + a, total.1 + node.deleted + d)
        })
    }
    let (added, deleted) = sum(&symbol_tree(&f.all, None, &[], None, &none()));
    let changed: Vec<_> = f.hunks.iter().flat_map(|h| h.rows.iter()).collect();
    assert_eq!(
        added + top.added,
        changed.iter().filter(|r| r.kind == RowKind::Add).count() as i64
    );
    assert_eq!(
        deleted + top.deleted,
        changed.iter().filter(|r| r.kind == RowKind::Del).count() as i64
    );
    // Top-level code that is not an import is "Top level".
    let empty = SideDefinitions {
        after: Some(&[]),
        before: Some(&[]),
    };
    let one = || hunks_of(&s(&["const a = 1;"]), &s(&["const a = 2;"]));
    let code = top_level_changes(&one(), empty, None).expect("code");
    assert_eq!(
        code,
        TopLevelChanges {
            added: 1,
            deleted: 1,
            imports: false,
            lines: s(&["b1", "a1"]),
            first: LinePlace {
                side: Side::Before,
                line: 1
            },
            quiet: false,
        }
    );
    assert_eq!(
        top_level_changes(
            &hunks_of(&s(&["x"]), &s(&["x"])),
            SideDefinitions {
                after: Some(&[]),
                before: None
            },
            None
        ),
        None
    );
    // Quiet lines are left out as the outline leaves them out; all quiet is none.
    let quiet = |side: Side, _line: i64| side == Side::Before;
    assert_eq!(
        top_level_changes(&one(), empty, Some(&quiet)),
        Some(TopLevelChanges {
            added: 1,
            deleted: 0,
            imports: false,
            lines: s(&["a1"]),
            first: LinePlace {
                side: Side::After,
                line: 1
            },
            quiet: false,
        })
    );
    let all_quiet = |_: Side, _: i64| true;
    assert_eq!(top_level_changes(&one(), empty, Some(&all_quiet)), None);
    // As an outline entry: ticked under its own id, going to its first changed line, and named by no summary.
    let entry = top_level_symbol(&code);
    assert_eq!(
        (
            entry.id.as_str(),
            entry.change,
            entry.side,
            entry.definition.name.as_str(),
            entry.definition.start
        ),
        (
            TOP_LEVEL_ID,
            SymbolChange::Modified,
            Side::Before,
            "Top level",
            1
        )
    );
    assert_eq!(
        outline_summary(std::slice::from_ref(&entry)),
        "No functions or classes changed"
    );
    assert_eq!(
        top_level_symbol(&TopLevelChanges {
            deleted: 0,
            ..code.clone()
        })
        .change,
        SymbolChange::Added
    );
    // Its tree row goes where its outline entry goes, through the rows' one destination.
    assert_eq!(row_destination(SymbolRow::Top(&code)), Some(entry));
    // A reader at a top-level line has no definition around it: no symbol row, the caller's top-level row instead.
    assert_eq!(
        reading_symbol(&symbol_tree(&[], None, &[], None, &none()), Some(&[])),
        None
    );
}

#[test]
fn an_added_class_folds_its_methods_quiet_and_moved_symbols_say_so() {
    let before = s(&["export const a = 1;"]);
    let after = s(&[
        "export const a = 1;",
        "",
        "export class Fresh {",
        "  one() {",
        "    return 1;",
        "  }",
        "}",
    ]);
    let hunks = hunks_of(&before, &after);
    let (a, b) = (parse(&after), parse(&before));
    let all = changed_symbols(
        &hunks,
        SideDefinitions {
            after: Some(&a),
            before: Some(&b),
        },
        None,
    )
    .unwrap_or_default();
    let fresh = &all[0].definition;
    let moved = anvil_core::code::moved_marks::MoveMark {
        label: "Fresh".into(),
        end: fresh.end,
        ..move_marks::mark(
            Side::After,
            "Fresh",
            fresh.start,
            move_marks::end("x", "lib/old.ts", Side::Before, "Fresh", 12),
        )
    };
    let nodes = symbol_tree(
        &all,
        Some(&[]),
        &[moved],
        Some(&|_: &ChangedSymbol| "Formatting only".to_string()),
        &none(),
    );
    // Its blank line above is top-level.
    assert_eq!(brief(&nodes), vec![leaf("Fresh", TreeChange::Added, 5, 0)]);
    assert_eq!(nodes[0].quiet.as_deref(), Some("Formatting only"));
    assert_eq!(
        nodes[0].moved.as_deref(),
        Some("Moved from lib/old.ts, line 12")
    );
    let renamed = anvil_core::code::moved_marks::MoveMark {
        same_file: true,
        renamed: true,
        ..move_marks::mark(
            Side::After,
            "new",
            1,
            move_marks::end("a.ts", "a.ts", Side::Before, "old", 4),
        )
    };
    assert_eq!(
        move_words(&renamed),
        "Renamed from old, line 4 of this file"
    );
}

#[test]
fn a_moved_block_marks_no_symbol() {
    let f = file();
    for symbol in &f.all {
        let (name, start) = (&symbol.definition.name, symbol.definition.start);
        let other = move_marks::end("x", "lib/old.ts", Side::Before, name, 12);
        let symbol_mark = move_marks::mark(symbol.side, name, start, other);
        let block = anvil_core::code::moved_marks::MoveMark {
            block: Some(BlockKind::Move),
            ..symbol_mark.clone()
        };
        let listed = |marks: &[_]| symbol_tree(&f.all, None, marks, None, &none());
        // The same mark on a symbol shows, so the block's is left out for being a block.
        assert_ne!(listed(std::slice::from_ref(&symbol_mark)), listed(&[]));
        assert_eq!(listed(std::slice::from_ref(&block)), listed(&[]));
        let away = |mark| moved_away_ids(&f.all, &[mark]).len();
        assert_eq!(away(symbol_mark), usize::from(symbol.side == Side::Before));
        assert_eq!(away(block), 0);
    }
    assert!(f.all.iter().any(|s| s.side == Side::Before));
}

#[test]
fn the_readers_place_lights_the_innermost_row_it_is_in() {
    let f = file();
    let nodes = symbol_tree(&f.all, None, &[], None, &none());
    let flush = nodes[0].children[0].id.clone();
    let path = |p: &[&str]| s(p);
    assert_eq!(
        reading_symbol(&nodes, Some(&path(&["class:Store", "method:flush"]))),
        Some(flush)
    );
    // Elsewhere in the class: its context row.
    assert_eq!(
        reading_symbol(&nodes, Some(&path(&["class:Store", "method:keep"]))),
        Some(nodes[0].id.clone())
    );
    assert_eq!(
        reading_symbol(&nodes, Some(&path(&["function:elsewhere"]))),
        None
    );
    assert_eq!(reading_symbol(&nodes, None), None);
}

#[test]
fn search_keeps_the_matching_symbols_and_the_rows_around_them() {
    let f = file();
    let nodes = symbol_tree(&f.all, None, &[], None, &none());
    let hits = matching_symbols(&nodes, "FLU").expect("hits");
    assert_eq!(
        brief(&prune_symbols(&nodes, &hits)),
        vec![Brief(
            "Store".into(),
            TreeChange::Context,
            0,
            0,
            vec![leaf("flush", TreeChange::Modified, 1, 1)]
        )]
    );
    assert_eq!(matching_symbols(&nodes, "  "), None);
}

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
fn symbol(
    id: &str,
    change: SymbolChange,
    side: Side,
    definition: SyntaxDefinition,
    parents: Vec<SyntaxDefinition>,
) -> ChangedSymbol {
    ChangedSymbol {
        id: id.into(),
        change,
        side,
        first: LinePlace {
            side,
            line: definition.start + 1,
        },
        definition,
        parents,
        added: if change == SymbolChange::Removed {
            0
        } else {
            1
        },
        deleted: if change == SymbolChange::Added { 0 } else { 1 },
    }
}

#[test]
fn a_context_row_goes_to_its_definition_on_the_side_of_the_change_it_reveals() {
    // The class starts at line 10 in the new file and at line 40 in the old one.
    let after = def(DefinitionKind::Class, "Store", 10, 30);
    let before = def(DefinitionKind::Class, "Store", 40, 60);
    let nodes = symbol_tree(
        &[
            symbol(
                "class:Store>method:flush",
                SymbolChange::Modified,
                Side::After,
                def(DefinitionKind::Method, "flush", 12, 14),
                vec![after],
            ),
            symbol(
                "class:Store>method:gone",
                SymbolChange::Removed,
                Side::Before,
                def(DefinitionKind::Method, "gone", 50, 52),
                vec![before],
            ),
        ],
        None,
        &[],
        None,
        &none(),
    );
    let to = row_destination(SymbolRow::Node(&nodes[0])).unwrap();
    assert_eq!((to.side, to.definition.start), (Side::After, 10));
    // A search for "gone" keeps only the removed method: the class row goes to its old-side start.
    let pruned = prune_symbols(
        &nodes,
        &matching_symbols(&nodes, "gone").unwrap_or_default(),
    );
    let target = row_destination(SymbolRow::Node(&pruned[0])).unwrap();
    assert_eq!(
        (target.side, target.definition.start, target.first.line),
        (Side::Before, 40, 51)
    );
    assert_eq!(
        row_destination(SymbolRow::Node(&nodes[0].children[0])),
        nodes[0].children[0].symbol
    );
}

#[test]
fn overloads_are_told_apart_by_where_the_reader_is() {
    let nodes = symbol_tree(
        &[
            symbol(
                "function:parse",
                SymbolChange::Modified,
                Side::After,
                def(DefinitionKind::Function, "parse", 1, 3),
                vec![],
            ),
            symbol(
                "function:parse#2",
                SymbolChange::Modified,
                Side::After,
                def(DefinitionKind::Function, "parse", 5, 9),
                vec![],
            ),
        ],
        None,
        &[],
        None,
        &none(),
    );
    let at = |p: &str| reading_symbol(&nodes, Some(&[p.to_string()]));
    assert_eq!(at("function:parse@5").as_deref(), Some("function:parse#2"));
    assert_eq!(at("function:parse@1").as_deref(), Some("function:parse"));
    // Without a start, or at one no row has, the first.
    assert_eq!(at("function:parse").as_deref(), Some("function:parse"));
    assert_eq!(at("function:parse@99").as_deref(), Some("function:parse"));
}
