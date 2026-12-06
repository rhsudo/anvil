//! Ported from the donor's `tests/symbol-outline.test.ts`: the changed-symbols outline (#394) with the real
//! tree-sitter runtime: added, modified and removed symbols.
//!
//! Dropped:
//! - "Per-symbol Viewed: kept by file revision and symbol, following the file through a head that leaves it alone"
//!   (line 167): it tests the Viewed store and `pr-changes` revision keys, not this module; they are a later group.
//!
//! Differences in form: patches built with jsdiff's `structuredPatch` are built with `similar`
//! (`support/syntax_scope_fixture.rs`), with an ambiguous run slid down to jsdiff's cut (`support/slid_hunks.rs`);
//! cases assert the hunk count where the cut could differ.

#[path = "support/syntax_scope_fixture.rs"]
mod fixture;
#[path = "support/slid_hunks.rs"]
mod slid_hunks;

use std::collections::HashSet;

use anvil_core::code::symbol_outline::*;
use anvil_core::code::syntax_scope::{SyntaxDefinition, SyntaxLanguage, definitions};
use anvil_core::diff::gaps::{GapHunk, Side};
use anvil_core::diff::hunk_scopes::SideDefinitions;

/// The hunks between two versions, cut as jsdiff cuts them (`support/slid_hunks.rs`).
fn hunks_of(before: &[String], after: &[String]) -> Vec<GapHunk> {
    slid_hunks::slid(fixture::hunks_of(before, after))
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}
fn parse(language: SyntaxLanguage, lines: &[String]) -> Vec<SyntaxDefinition> {
    definitions(language, &format!("{}\n", lines.join("\n")))
        .expect("parses")
        .definitions
}
fn sides<'a>(
    after: &'a [SyntaxDefinition],
    before: Option<&'a [SyntaxDefinition]>,
) -> SideDefinitions<'a> {
    SideDefinitions {
        after: Some(after),
        before,
    }
}
fn outline(
    language: SyntaxLanguage,
    before: &[String],
    after: &[String],
    old: bool,
) -> Vec<ChangedSymbol> {
    let (a, b) = (parse(language, after), parse(language, before));
    changed_symbols(
        &hunks_of(before, after),
        sides(&a, old.then_some(&b[..])),
        None,
    )
    .expect("symbols")
}
fn brief(symbols: &[ChangedSymbol]) -> Vec<(String, &'static str, i64, i64)> {
    symbols
        .iter()
        .map(|s| (s.id.clone(), s.change.as_str(), s.added, s.deleted))
        .collect()
}
fn b(id: &str, change: &'static str, added: i64, deleted: i64) -> (String, &'static str, i64, i64) {
    (id.to_string(), change, added, deleted)
}
fn index_of(lines: &[String], text: &str) -> i64 {
    lines
        .iter()
        .position(|l| l == text)
        .map_or(-1, |i| i as i64)
}

fn before_lines() -> Vec<String> {
    let mut v = s(&[
        "import { join } from 'node:path';",
        "",
        "export function merge(a: number[], b: number[]): number[] {",
        "  const out = [...a];",
        "  out.push(...b);",
        "  return out;",
        "}",
        "",
    ]);
    v.extend((0..10).map(|i| format!("export const pad{i} = {i};")));
    v.extend(s(&[
        "",
        "export function rebase(list: number[]): number[] {",
        "  return list.slice(1);",
        "}",
        "",
    ]));
    v.extend((0..10).map(|i| format!("export const gap{i} = {i};")));
    v.extend(s(&[
        "",
        "export class Store {",
        "  private items: number[] = [];",
        "  flush(): number {",
        "    return this.items.length;",
        "  }",
        "  clear(): void {",
        "    this.items = [];",
        "  }",
        "}",
    ]));
    v
}
fn replace(lines: &[String], from: &str, to: &str) -> Vec<String> {
    lines
        .iter()
        .map(|l| if l == from { to.to_string() } else { l.clone() })
        .collect()
}
fn with(lines: &[String], extra: &[&str]) -> Vec<String> {
    let mut v = lines.to_vec();
    v.extend(s(extra));
    v
}

#[test]
fn added_modified_and_removed_symbols_matched_across_both_sides() {
    let before = before_lines();
    let after = replace(
        &before,
        "  out.push(...b);",
        "  out.push(...b.filter(Boolean));",
    );
    let rebase = index_of(&after, "export function rebase(list: number[]): number[] {");
    let after: Vec<String> = after
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !(*i as i64 >= rebase && *i as i64 <= rebase + 2))
        .map(|(_, l)| l)
        .collect();
    let after = replace(
        &after,
        "    return this.items.length;",
        "    return this.items.length * 1;",
    );
    let after: Vec<String> = after
        .into_iter()
        .flat_map(|l| {
            if l == "  clear(): void {" {
                s(&["  size(): number {", "    return 0;", "  }"])
                    .into_iter()
                    .chain([l])
                    .collect()
            } else {
                vec![l]
            }
        })
        .collect();
    let symbols = outline(SyntaxLanguage::Typescript, &before, &after, true);
    assert_eq!(
        brief(&symbols),
        vec![
            b("function:merge", "modified", 1, 1),
            b("function:rebase", "removed", 0, 3),
            b("class:Store>method:flush", "modified", 1, 1),
            b("class:Store>method:size", "added", 3, 0),
        ]
    );
    let removed = &symbols[1];
    assert_eq!(
        removed.side,
        Side::Before,
        "A removed symbol is in the old file"
    );
    assert_eq!(
        removed.first,
        LinePlace {
            side: Side::Before,
            line: index_of(
                &before,
                "export function rebase(list: number[]): number[] {"
            ) + 1
        }
    );
    assert_eq!(
        symbols[2]
            .parents
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        ["Store"],
        "A method keeps its class as its parent"
    );
    assert_eq!(outline_summary(&symbols), "Changes 4 functions");
    assert_eq!(spoken_symbol(&symbols[1]), "function rebase, removed");
}

#[test]
fn each_symbols_changed_lines_by_side_a_folded_symbols_go_to_its_parent() {
    let before = before_lines();
    let after = with(
        &replace(
            &before,
            "  out.push(...b);",
            "  out.push(...b.filter(Boolean));",
        ),
        &[
            "",
            "export class Queue {",
            "  push(n: number) {",
            "    return n;",
            "  }",
            "}",
        ],
    );
    let hunks = hunks_of(&before, &after);
    assert_eq!(hunks.len(), 2);
    let (a, bd) = (
        parse(SyntaxLanguage::Typescript, &after),
        parse(SyntaxLanguage::Typescript, &before),
    );
    let defs = sides(&a, Some(&bd));
    let lines = changed_symbol_lines(&hunks, defs, None).expect("lines");
    let push = index_of(&before, "  out.push(...b);") + 1;
    let queue = index_of(&after, "export class Queue {") + 1;
    // Which lines, in any order.
    let sorted: Vec<(String, Vec<String>)> = lines
        .iter()
        .map(|(id, list)| {
            let mut list = list.clone();
            list.sort();
            (id.clone(), list)
        })
        .collect();
    let mut queue_lines: Vec<String> = (queue..queue + 5).map(|l| format!("a{l}")).collect();
    queue_lines.sort();
    assert_eq!(
        sorted,
        vec![
            (
                "function:merge".to_string(),
                vec![format!("a{push}"), format!("b{push}")]
            ),
            // The added method folds into the added class, with its lines.
            ("class:Queue".to_string(), queue_lines),
        ]
    );
    // The same symbols as the outline lists, in the same order.
    assert_eq!(
        lines.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        changed_symbols(&hunks, defs, None)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>()
    );
    // Lines the outline leaves out are left out here too.
    let skip = |side: Side, _line: i64| side == Side::Before;
    let skipped = changed_symbol_lines(&hunks, defs, Some(&skip)).unwrap();
    assert_eq!(
        skipped
            .iter()
            .find(|(id, _)| id == "function:merge")
            .map(|(_, l)| l.clone()),
        Some(vec![format!("a{push}")])
    );
}

#[test]
fn a_symbol_inside_an_added_one_folds_into_it() {
    let before = before_lines();
    let after = with(
        &before,
        &[
            "",
            "export class Queue {",
            "  push(n: number) {",
            "    return n;",
            "  }",
            "  pop() {",
            "    return 1;",
            "  }",
            "}",
        ],
    );
    let symbols = outline(SyntaxLanguage::Typescript, &before, &after, true);
    assert_eq!(brief(&symbols), vec![b("class:Queue", "added", 8, 0)]);
    assert_eq!(outline_summary(&symbols), "Adds 1 class");
}

#[test]
fn lines_outside_every_definition_are_no_symbol_summary_names_kinds_in_order() {
    let before = before_lines();
    let after = replace(
        &before,
        "import { join } from 'node:path';",
        "import { join, resolve } from 'node:path';",
    );
    let after = replace(
        &after,
        "  private items: number[] = [];",
        "  private items: number[] = [0];",
    );
    let after = replace(&after, "  return list.slice(1);", "  return list.slice(2);");
    let symbols = outline(SyntaxLanguage::Typescript, &before, &after, true);
    assert_eq!(
        brief(&symbols),
        vec![
            b("function:rebase", "modified", 1, 1),
            b("class:Store", "modified", 1, 1),
        ]
    );
    assert_eq!(outline_summary(&symbols), "Changes 1 function and 1 class");
    assert_eq!(outline_summary(&[]), "No functions or classes changed");
}

#[test]
fn without_the_old_file_deleted_lines_count_towards_the_new_symbol() {
    let before = before_lines();
    let after: Vec<String> = before
        .iter()
        .filter(|l| *l != "    this.items = [];")
        .cloned()
        .collect();
    let with_new = with(
        &after,
        &["", "export function fresh(): number {", "  return 1;", "}"],
    );
    let symbols = outline(SyntaxLanguage::Typescript, &before, &with_new, false);
    assert_eq!(
        brief(&symbols),
        vec![
            b("class:Store>method:clear", "modified", 0, 1),
            b("function:fresh", "added", 3, 0),
        ]
    );
    assert_eq!(symbols[0].side, Side::After);
}

#[test]
fn rust_impl_blocks_and_their_methods_overloads_in_csharp_keep_apart() {
    let rust_before = s(&[
        "struct Bridge;",
        "",
        "impl Bridge {",
        "    fn send(&self) -> u32 {",
        "        1",
        "    }",
        "    fn recv(&self) -> u32 {",
        "        2",
        "    }",
        "}",
    ]);
    let rust_after = replace(&rust_before, "        2", "        3");
    assert_eq!(
        brief(&outline(
            SyntaxLanguage::Rust,
            &rust_before,
            &rust_after,
            true
        )),
        vec![b("impl:Bridge>method:recv", "modified", 1, 1)]
    );
    let cs = |body: &str| {
        vec![
            "namespace Seed".to_string(),
            "{".into(),
            "    public class Navmesh".into(),
            "    {".into(),
            "        public int Cost(int a) { return a; }".into(),
            format!("        public int Cost(int a, int b) {{ return {body}; }}"),
            "    }".into(),
            "}".into(),
        ]
    };
    assert_eq!(
        brief(&outline(
            SyntaxLanguage::Csharp,
            &cs("a + b"),
            &cs("a * b"),
            true
        )),
        vec![b(
            "module:Seed>class:Navmesh>method:Cost#2",
            "modified",
            1,
            1
        )]
    );
}

#[test]
fn an_added_file_lists_its_symbols_as_added_and_a_deleted_file_as_removed() {
    let lines = s(&[
        "#[derive(Debug, Clone, Serialize)]",
        "pub struct BuildingObjectPositionResponse {",
        "    pub x: f32,",
        "    pub y: f32,",
        "}",
        "",
        "impl BuildingObjectPositionResponse {",
        "    pub fn new(x: f32, y: f32) -> Self {",
        "        Self { x, y }",
        "    }",
        "}",
    ]);
    let defs = parse(SyntaxLanguage::Rust, &lines);
    // The whole file is one hunk; an added file has no old side, so its old definitions are none.
    let added_hunks = hunks_of(&[], &lines);
    assert_eq!(added_hunks.len(), 1);
    let added = changed_symbols(&added_hunks, sides(&defs, Some(&[])), None).unwrap();
    assert!(
        added.iter().all(|s| s.change == SymbolChange::Added),
        "{:?}",
        brief(&added)
    );
    assert_eq!(
        added.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        [
            "struct:BuildingObjectPositionResponse",
            "impl:BuildingObjectPositionResponse"
        ],
        "The method folds into its impl"
    );
    assert_eq!(outline_summary(&added), "Adds 1 struct and 1 impl block");
    let removed = changed_symbols(&hunks_of(&lines, &[]), sides(&[], Some(&defs)), None).unwrap();
    assert!(
        removed
            .iter()
            .all(|s| s.change == SymbolChange::Removed && s.side == Side::Before)
    );
    assert_eq!(
        outline_summary(&removed),
        "Removes 1 struct and 1 impl block"
    );
}

fn parsed(
    before: &[String],
    after: &[String],
) -> (Vec<GapHunk>, Vec<SyntaxDefinition>, Vec<SyntaxDefinition>) {
    (
        hunks_of(before, after),
        parse(SyntaxLanguage::Typescript, after),
        parse(SyntaxLanguage::Typescript, before),
    )
}

#[test]
fn a_class_changed_by_a_blank_line_or_brace_rolls_up_a_changed_field_makes_a_body_item() {
    for line in ["", "  ", "}", "});", "},", "{", ")", "]"] {
        assert!(trivial_line(line), "{line:?}");
    }
    for line in ["  private items = 1;", "@Injectable()", "} else {", "x"] {
        assert!(!trivial_line(line), "{line}");
    }
    let before = before_lines();
    let methods = |lines: &[String]| {
        let v = replace(
            lines,
            "    return this.items.length;",
            "    return this.items.length * 2;",
        );
        replace(&v, "    this.items = [];", "    this.items = [0];")
    };
    // Both methods change, and a blank line comes in between them: the class's own change is that blank line.
    let blank: Vec<String> = methods(&before)
        .into_iter()
        .flat_map(|l| {
            if l == "  clear(): void {" {
                vec![String::new(), l]
            } else {
                vec![l]
            }
        })
        .collect();
    let (hunks, a, bd) = parsed(&before, &blank);
    assert_eq!(hunks.len(), 1);
    let defs = sides(&a, Some(&bd));
    let all = changed_symbols(&hunks, defs, None).unwrap_or_default();
    assert!(
        all.iter().any(|s| s.id == "class:Store"),
        "The blank line makes the class a changed symbol"
    );
    let trivial = trivial_symbols(&hunks, defs, None, None);
    assert!(trivial.contains("class:Store"));
    assert_eq!(
        review_items(&all, &trivial)
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        ["class:Store>method:flush", "class:Store>method:clear"]
    );
    // A changed field: the class's own lines are its Body, an item beside the methods.
    let field = replace(
        &methods(&before),
        "  private items: number[] = [];",
        "  private items: number[] = [1];",
    );
    let (field_hunks, fa, fb) = parsed(&before, &field);
    assert_eq!(field_hunks.len(), 1);
    let field_defs = sides(&fa, Some(&fb));
    let field_all = changed_symbols(&field_hunks, field_defs, None).unwrap_or_default();
    assert!(!trivial_symbols(&field_hunks, field_defs, None, None).contains("class:Store"));
    let items = review_items(
        &field_all,
        &trivial_symbols(&field_hunks, field_defs, None, None),
    );
    assert_eq!(
        items.iter().map(|s| s.id.clone()).collect::<HashSet<_>>(),
        HashSet::from([
            body_id("class:Store"),
            "class:Store>method:flush".to_string(),
            "class:Store>method:clear".to_string()
        ])
    );
    let body = items
        .iter()
        .find(|s| s.id == body_id("class:Store"))
        .expect("body");
    assert_eq!(body.definition.crumb, "Store · body");
    let field_line = index_of(&field, "  private items: number[] = [1];") + 1;
    assert_eq!(
        body.first.line, field_line,
        "The Body goes to the first of its own lines"
    );
    // Lines the reader hides as quiet count as trivial too.
    let quiet = |_side: Side, line: i64| line == field_line;
    let quiet_field = trivial_symbols(&field_hunks, field_defs, None, Some(&quiet));
    assert!(quiet_field.contains("class:Store"));
    // An added class folds its methods: one item, as before.
    let added = with(
        &before,
        &[
            "",
            "export class Queue {",
            "  push(n: number) {",
            "    return n;",
            "  }",
            "}",
        ],
    );
    let (added_hunks, aa, ab) = parsed(&before, &added);
    let added_defs = sides(&aa, Some(&ab));
    assert_eq!(
        review_items(
            &changed_symbols(&added_hunks, added_defs, None).unwrap_or_default(),
            &trivial_symbols(&added_hunks, added_defs, None, None)
        )
        .into_iter()
        .map(|s| s.id)
        .collect::<Vec<_>>(),
        ["class:Queue"]
    );
}

#[test]
fn a_trivial_line_check_is_linear() {
    assert!(!trivial_line(&format!("{} as const", "}".repeat(200))));
    assert!(trivial_line(&format!("{};", "})".repeat(200))));
}

#[test]
fn a_nested_function_in_a_method_of_an_added_class_folds_into_the_class() {
    let before = before_lines();
    let after = with(
        &before,
        &[
            "",
            "export class Queue {",
            "  push(n: number) {",
            "    function inner() {",
            "      return n;",
            "    }",
            "    return inner();",
            "  }",
            "}",
        ],
    );
    let (hunks, a, bd) = parsed(&before, &after);
    let defs = sides(&a, Some(&bd));
    let symbols = changed_symbols(&hunks, defs, None).unwrap_or_default();
    assert_eq!(
        brief(&symbols),
        vec![b("class:Queue", "added", 8, 0)],
        "The class counts its method and the function in it"
    );
    let lines = changed_symbol_lines(&hunks, defs, None).unwrap();
    assert_eq!(
        lines
            .iter()
            .find(|(id, _)| id == "class:Queue")
            .map(|(_, l)| l.len()),
        Some(8),
        "and has all their lines"
    );
}

#[test]
fn the_tree_and_the_outline_list_the_same_items_when_a_hidden_comment_sits_in_an_added_class() {
    use anvil_core::code::tree_symbol_review::{FileSymbols, counted_ids};
    use anvil_core::code::tree_symbols::symbol_tree;
    let before = before_lines();
    let after = with(
        &before,
        &[
            "",
            "export class Queue {",
            "  // a note the reader hides",
            "  push(n: number) {",
            "    return n;",
            "  }",
            "}",
        ],
    );
    let hunks = hunks_of(&before, &after);
    // Without the old side, "added" needs every line of the class added: leaving the comment out must not unfold it.
    let a = parse(SyntaxLanguage::Typescript, &after);
    let defs = sides(&a, None);
    let comment = index_of(&after, "  // a note the reader hides") + 1;
    let skip = |side: Side, line: i64| side == Side::After && line == comment;
    let all = changed_symbols(&hunks, defs, None).unwrap_or_default();
    let shown = changed_symbols(&hunks, defs, Some(&skip)).unwrap_or_default();
    assert_ne!(
        brief(&all),
        brief(&shown),
        "The case: leaving the comment out changes the folding"
    );
    let trivial = trivial_symbols(&hunks, defs, None, Some(&skip));
    let nodes = symbol_tree(&all, Some(&shown), &[], None, &trivial);
    let tree = counted_ids(Some(&FileSymbols::Ready { nodes, top: None })).expect("ready");
    let visible = visible_symbols(&all, &shown);
    let listed: Vec<ChangedSymbol> = all
        .iter()
        .filter(|s| visible.contains(&s.id))
        .cloned()
        .collect();
    let outline: Vec<String> = review_items(&listed, &trivial)
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(outline, tree);
    assert_eq!(outline, vec!["class:Queue".to_string()]);
}
