//! Ported from the donor's `tests/tree-symbol-review.test.ts`: the tree as a review list (`tree_symbol_review`).
//!
//! Dropped:
//! - "row places: one per line…" (line 175), "a symbol is ticked after every changed line was on screen…" (184),
//!   "flying past never ticks…" (201), "a symbol scrolled off before the dwell…" (223), "scattered top-level lines
//!   must all be seen…" (278) and "scrolled-through ticks stand aside…" (442): they test the donor's
//!   `symbol-auto-view.ts` (scrolled-through ticks), which is not ported.
//! - "Reset viewed clears a view's files and ticks, and Undo puts back exactly those" (398): the Viewed store and its
//!   undo, a later group.
//! - "a row with items changed since the reader viewed them reads \"N changed\" first…" (464): it needs the carried
//!   ticks of `symbol-carry.ts`, a later group. `row_label` and `folder_sums` are ported; their `changed` count is the
//!   caller's.
//! - "the jump settle check for the browser checks…" (487): `tree-symbol-sync.ts`, UI state, not ported here.
//!
//! The donor's quiet nodes carry `quiet: 'Formatting only'`; here a quiet node's `quiet` is any label, as only its
//! presence counts.

use std::cell::RefCell;
use std::collections::HashSet;

use anvil_core::code::symbol_outline::{
    ChangedSymbol, LinePlace, SymbolChange, TOP_LEVEL_ID, body_id,
};
use anvil_core::code::syntax_scope::{DefinitionKind, SyntaxDefinition};
use anvil_core::code::tree_symbol_review::*;
use anvil_core::code::tree_symbols::{TopLevelChanges, TreeChange, TreeSymbolNode, symbol_tree};
use anvil_core::diff::gaps::Side;

fn definition(name: &str) -> SyntaxDefinition {
    SyntaxDefinition {
        kind: DefinitionKind::Function,
        name: name.into(),
        label: name.into(),
        crumb: name.into(),
        crumb_keyword: None,
        start: 1,
        end: 2,
        signature_end: 1,
    }
}
fn first() -> LinePlace {
    LinePlace {
        side: Side::After,
        line: 1,
    }
}
/// A changed symbol's node; `quiet` for one whose every change is hidden, `context` for an unchanged parent.
fn node_with(
    id: &str,
    children: Vec<TreeSymbolNode>,
    quiet: bool,
    context: bool,
) -> TreeSymbolNode {
    let name = id.rsplit('>').next().unwrap_or(id);
    let symbol = (!context).then(|| ChangedSymbol {
        id: id.into(),
        change: SymbolChange::Modified,
        definition: definition(name),
        side: Side::After,
        parents: vec![],
        first: first(),
        added: 1,
        deleted: 0,
    });
    TreeSymbolNode {
        id: id.into(),
        definition: definition(name),
        change: if context {
            TreeChange::Context
        } else {
            TreeChange::Modified
        },
        symbol,
        added: if context { 0 } else { 1 },
        deleted: 0,
        quiet: quiet.then(|| "Formatting only".to_string()),
        moved: None,
        move_away: None,
        move_into: None,
        trivial: false,
        children,
    }
}
fn node(id: &str) -> TreeSymbolNode {
    node_with(id, vec![], false, false)
}
fn quiet(id: &str) -> TreeSymbolNode {
    node_with(id, vec![], true, false)
}
fn context(id: &str, children: Vec<TreeSymbolNode>) -> TreeSymbolNode {
    node_with(id, children, false, true)
}
fn ready(nodes: Vec<TreeSymbolNode>) -> Option<FileSymbols> {
    Some(FileSymbols::Ready { nodes, top: None })
}
fn file(key: &str, viewed: bool, symbols: Option<FileSymbols>) -> ReviewFile {
    ReviewFile {
        key: key.into(),
        viewed,
        symbols,
    }
}
fn place(key: &str, id: Option<&str>) -> ReviewPlace {
    ReviewPlace {
        key: key.into(),
        id: id.map(String::from),
    }
}
fn ids(nodes: &[&TreeSymbolNode]) -> Vec<String> {
    nodes.iter().map(|n| n.id.clone()).collect()
}
fn v(list: &[&str]) -> Vec<String> {
    list.iter().map(|x| x.to_string()).collect()
}
fn progress(viewed: i64, total: i64) -> SymbolProgress {
    SymbolProgress { viewed, total }
}
fn top(quiet: bool) -> TopLevelChanges {
    TopLevelChanges {
        added: 2,
        deleted: 0,
        imports: true,
        lines: v(&["a1", "a40"]),
        first: first(),
        quiet,
    }
}

#[test]
fn progress_counts_changed_symbols_only_as_the_outline_does() {
    let nodes = vec![
        context(
            "class:Store",
            vec![node("class:Store>flush"), node("class:Store>keep")],
        ),
        node("gone"),
        quiet("fmt"),
    ];
    assert_eq!(
        ids(&tree_order(&nodes)),
        v(&[
            "class:Store",
            "class:Store>flush",
            "class:Store>keep",
            "gone",
            "fmt"
        ])
    );
    let viewed: HashSet<&str> = HashSet::from(["class:Store>flush", "fmt"]);
    // The context class and the quiet symbol are not counted, and a quiet symbol's tick does not count either.
    assert_eq!(
        symbol_progress(&nodes, &|id| viewed.contains(id), false, None),
        progress(1, 3)
    );
    // A Viewed file has every symbol viewed.
    assert_eq!(
        symbol_progress(&nodes, &|_| false, true, None),
        progress(3, 3)
    );
    assert_eq!(
        symbol_progress(&[quiet("fmt")], &|_| true, false, None),
        progress(0, 0)
    );
}

#[test]
fn the_row_shows_progress_once_a_symbol_is_viewed_and_a_check_once_all_are() {
    assert_eq!(progress_label(None), ProgressLabel::None);
    assert_eq!(progress_label(Some(progress(0, 5))), ProgressLabel::None);
    assert_eq!(progress_label(Some(progress(0, 0))), ProgressLabel::None);
    assert_eq!(
        progress_label(Some(progress(2, 5))),
        ProgressLabel::Some { text: "2/5".into() }
    );
    assert_eq!(
        progress_label(Some(progress(5, 5))),
        ProgressLabel::All {
            text: "✓ 5/5".into()
        }
    );
}

#[test]
fn folders_sum_the_files_under_them_whose_symbols_are_known() {
    let sums = folder_progress(&[
        ("src/lib/a.ts".into(), progress(2, 5)),
        ("src/lib/b.ts".into(), progress(1, 4)),
        ("src/c.ts".into(), progress(4, 10)),
        ("src/none.ts".into(), progress(0, 0)),
        ("top.ts".into(), progress(1, 1)),
    ]);
    assert_eq!(
        sums.into_iter().collect::<Vec<_>>(),
        vec![
            ("src/".to_string(), progress(7, 19)),
            ("src/lib/".to_string(), progress(3, 9)),
        ]
    );
}

fn step_text(step: ReviewStep) -> String {
    match step {
        ReviewStep::Go { key, id, top, .. } => {
            format!("{key}:{id}{}", if top.is_some() { " (top)" } else { "" })
        }
        ReviewStep::File { key } => format!("{key} (file)"),
        ReviewStep::Load { .. } => "load".into(),
        ReviewStep::End => "end".into(),
    }
}

#[test]
fn n_and_shift_n_walk_unviewed_items_in_tree_order_across_files() {
    let files = vec![
        file("a.ts", false, ready(vec![node("a1"), node("a2")])),
        file("b.json", false, None),
        file("c.ts", true, ready(vec![node("c1")])),
        file(
            "d.ts",
            false,
            ready(vec![context(
                "class:D",
                vec![node("class:D>d1"), quiet("class:D>d2")],
            )]),
        ),
        file(
            "e.ts",
            false,
            Some(FileSymbols::None {
                reason: "Too large to list symbols".into(),
            }),
        ),
        file("f.ts", false, ready(vec![node("f1"), node("f2")])),
        file("g.png", true, None),
    ];
    let viewed: HashSet<&str> = HashSet::from(["a.ts\0a2", "f.ts\0f1"]);
    let is_viewed = |key: &str, id: &str| viewed.contains(format!("{key}\0{id}").as_str());
    let next = |key: &str, id: Option<&str>, direction: i64| {
        step_text(step_unviewed(
            &files,
            &place(key, id),
            direction,
            &is_viewed,
        ))
    };
    // From a file's top, its first unviewed symbol.
    assert_eq!(next("a.ts", None, 1), "a.ts:a1");
    // Past a viewed symbol, to the file without symbols: one stop of its own.
    assert_eq!(next("a.ts", Some("a1"), 1), "b.json (file)");
    // On it, the walk goes on past the Viewed file, to a method under a context class.
    assert_eq!(next("b.json", Some(FILE_STOP), 1), "d.ts:class:D>d1");
    // From the context row itself, its first changed child.
    assert_eq!(next("d.ts", Some("class:D"), 1), "d.ts:class:D>d1");
    // A quiet symbol is passed; a file whose symbols could not be listed is a stop.
    assert_eq!(next("d.ts", Some("class:D>d1"), 1), "e.ts (file)");
    assert_eq!(next("e.ts", Some(FILE_STOP), 1), "f.ts:f2");
    // A Viewed file without symbols is skipped.
    assert_eq!(next("f.ts", Some("f2"), 1), "end");
    // Back the same way.
    assert_eq!(next("f.ts", Some("f2"), -1), "e.ts (file)");
    assert_eq!(next("e.ts", Some(FILE_STOP), -1), "d.ts:class:D>d1");
    assert_eq!(next("d.ts", Some("class:D>d1"), -1), "b.json (file)");
    assert_eq!(next("a.ts", Some("a1"), -1), "end");
    // From a file's top, back goes to the files before it, never into the file.
    assert_eq!(next("d.ts", None, -1), "b.json (file)");
    // A place the file does not list (the reader outside its symbols) is its top.
    assert_eq!(next("f.ts", Some("function:gone"), 1), "f.ts:f2");
    // From a file not in the list: from the start, or the end.
    assert_eq!(next("missing.ts", None, 1), "a.ts:a1");
    assert_eq!(next("missing.ts", None, -1), "f.ts:f2");
    // What is left: a1, b.json, d1, e.ts and f2 (quiet d2 and the Viewed files are not).
    assert_eq!(items_left(&files, &is_viewed), 5);
    assert_eq!(
        items_left(
            &[file("h.ts", false, Some(FileSymbols::Loading))],
            &|_, _| false
        ),
        1,
        "A file still loading has something left"
    );
}

fn item(key: &str, id: &str) -> ReviewItem {
    ReviewItem {
        key: key.into(),
        id: id.into(),
    }
}

#[test]
fn what_v_ticks_the_item_the_reader_was_taken_to_until_they_move_on_their_own() {
    let top = item("a.ts", TOP_LEVEL_ID);
    let neighbour = item("a.ts", "function:g");
    // A jump to the top level lands with the neighbouring function named by the pinned crumb: the target still holds.
    assert_eq!(
        current_item(CurrentItem {
            target: Some(top.clone()),
            reading: Some(neighbour.clone()),
            ..Default::default()
        }),
        Some(top.clone())
    );
    // The reader scrolled on their own: what they read is current.
    assert_eq!(
        current_item(CurrentItem {
            target: Some(top.clone()),
            moved: true,
            reading: Some(neighbour.clone()),
            ..Default::default()
        }),
        Some(neighbour.clone())
    );
    // With no target, a focused review row comes before the reading position.
    assert_eq!(
        current_item(CurrentItem {
            focused: Some(item("b.json", FILE_STOP)),
            reading: Some(neighbour),
            ..Default::default()
        }),
        Some(item("b.json", FILE_STOP))
    );
    // Nothing taken to, and nothing under the reader: V ticks nothing.
    assert_eq!(current_item(CurrentItem::default()), None);
    assert_eq!(
        current_item(CurrentItem {
            target: Some(top),
            moved: true,
            ..Default::default()
        }),
        None
    );
}

/// Changed symbols as `changed_symbols()` lists them, nested by id: `namespace:N>class:C>method:m`.
fn changed(id: &str, change: SymbolChange) -> ChangedSymbol {
    let parts: Vec<&str> = id.split('>').collect();
    ChangedSymbol {
        id: id.into(),
        change,
        definition: definition(parts[parts.len() - 1]),
        side: Side::After,
        parents: parts[..parts.len() - 1]
            .iter()
            .map(|p| definition(p))
            .collect(),
        first: first(),
        added: 1,
        deleted: 0,
    }
}
fn modified(list: &[&str]) -> Vec<ChangedSymbol> {
    list.iter()
        .map(|id| changed(id, SymbolChange::Modified))
        .collect()
}
fn set(list: &[&str]) -> HashSet<String> {
    list.iter().map(|x| x.to_string()).collect()
}

#[test]
fn the_item_under_the_reading_position_a_leaf_a_body_the_top_level() {
    let nodes = symbol_tree(
        &modified(&["class:C", "class:C>m", "function:f", "function:g"]),
        None,
        &[],
        None,
        &set(&[]),
    );
    assert_eq!(
        reading_item(&nodes, None, Some("class:C>m"), false, None).as_deref(),
        Some("class:C>m")
    );
    // In the class's own lines: its Body.
    assert_eq!(
        reading_item(&nodes, None, Some("class:C"), false, None),
        Some(body_id("class:C"))
    );
    assert_eq!(
        reading_item(
            &symbol_tree(
                &modified(&["class:C", "class:C>m"]),
                None,
                &[],
                None,
                &set(&["class:C"])
            ),
            None,
            Some("class:C"),
            false,
            None
        ),
        None,
        "A container with no Body: nothing"
    );
    // Outside every definition: the top level.
    let imports = top(false);
    assert_eq!(
        reading_item(&nodes, Some(&imports), None, true, None).as_deref(),
        Some(TOP_LEVEL_ID)
    );
    assert_eq!(reading_item(&nodes, None, None, true, None), None);
    // A changed top-level line between f and g, with g named by the place: the top level's, not g's.
    assert_eq!(
        reading_item(
            &nodes,
            Some(&imports),
            Some("function:g"),
            false,
            Some("a40")
        )
        .as_deref(),
        Some(TOP_LEVEL_ID)
    );
    assert_eq!(
        reading_item(
            &nodes,
            Some(&imports),
            Some("function:g"),
            false,
            Some("a41")
        )
        .as_deref(),
        Some("function:g"),
        "A line of g is g"
    );
}

#[test]
fn a_tree_rows_v_ticks_exactly_its_item() {
    let nodes = symbol_tree(
        &modified(&["class:C", "class:C>m"]),
        None,
        &[],
        None,
        &set(&[]),
    );
    let (body, m) = (&nodes[0].children[0], &nodes[0].children[1]);
    assert_eq!(row_review_ids(ReviewRow::Top), v(&[TOP_LEVEL_ID]));
    assert_eq!(
        row_review_ids(ReviewRow::Symbol(body)),
        vec![body_id("class:C")]
    );
    assert_eq!(row_review_ids(ReviewRow::Symbol(m)), v(&["class:C>m"]));
    assert_eq!(
        row_review_ids(ReviewRow::Symbol(&nodes[0])),
        vec![body_id("class:C"), "class:C>m".into()]
    );
    assert_eq!(row_review_ids(ReviewRow::Other), Vec::<String>::new());
}

#[test]
fn shift_v_walks_back_through_the_v_presses_newest_first() {
    let tick = |key: &str, id: &str, ids: &[&str], marked_file: bool| ReviewTick {
        key: key.into(),
        id: id.into(),
        ids: v(ids),
        marked_file,
    };
    let mut stack = create_tick_stack();
    assert_eq!(stack.pop(), None, "Nothing to take back");
    stack.push(tick("a.ts", "f", &["f"], false));
    stack.push(tick("b.json", FILE_STOP, &[], true));
    assert_eq!(stack.size(), 2);
    assert_eq!(stack.pop().map(|t| t.key).as_deref(), Some("b.json"));
    assert_eq!(stack.pop().map(|t| t.id).as_deref(), Some("f"));
    assert_eq!(stack.pop(), None);
    stack.push(tick("a.ts", "f", &["f"], false));
    stack.clear();
    assert_eq!(stack.size(), 0, "Reset viewed and leaving Changes clear it");
}

#[test]
fn a_file_whose_symbols_are_not_known_yet_is_read_before_the_walk_passes_it() {
    let files = vec![
        file("a.ts", false, ready(vec![node("a1")])),
        file("b.ts", true, Some(FileSymbols::Loading)),
        file("c.ts", false, Some(FileSymbols::Loading)),
        file("d.ts", false, ready(vec![node("d1")])),
    ];
    let never = |_: &str, _: &str| false;
    let load = ReviewStep::Load { key: "c.ts".into() };
    // A Viewed file is skipped without reading it; an unviewed one is read first.
    assert_eq!(
        step_unviewed(&files, &place("a.ts", Some("a1")), 1, &never),
        load
    );
    assert_eq!(
        step_unviewed(&files, &place("d.ts", Some("d1")), -1, &never),
        load
    );
    // Once read, the walk goes on through it.
    let known: Vec<ReviewFile> = files
        .iter()
        .map(|f| {
            if f.key == "c.ts" {
                file("c.ts", false, ready(vec![]))
            } else {
                f.clone()
            }
        })
        .collect();
    let step = step_unviewed(&known, &place("a.ts", Some("a1")), 1, &never);
    assert!(matches!(step, ReviewStep::Go { ref id, .. } if id == "d1"));
    // The reader's own file, still loading, is read too.
    assert_eq!(step_unviewed(&files, &place("c.ts", None), 1, &never), load);
}

#[test]
fn a_files_top_level_changes_count_as_one_more_symbol_unless_all_quiet() {
    let nodes = vec![node("a1"), node("a2")];
    let t = top(false);
    assert_eq!(
        review_stops(&nodes, Some(&t))
            .into_iter()
            .map(|s| (s.id, s.counted))
            .collect::<Vec<_>>(),
        vec![
            (TOP_LEVEL_ID.to_string(), true),
            ("a1".into(), true),
            ("a2".into(), true)
        ]
    );
    assert_eq!(
        symbol_progress(&nodes, &|_| false, false, Some(&t)),
        progress(0, 3)
    );
    assert_eq!(
        symbol_progress(&nodes, &|id| id == TOP_LEVEL_ID, false, Some(&t)),
        progress(1, 3)
    );
    // Without top-level changes, or with only quiet ones, the count is the symbols'.
    assert_eq!(
        symbol_progress(&nodes, &|_| false, false, None),
        progress(0, 2)
    );
    assert_eq!(
        symbol_progress(&nodes, &|_| true, false, Some(&top(true))),
        progress(2, 2)
    );
    // A file of top-level changes only still has something to review.
    assert_eq!(
        symbol_progress(&[], &|_| false, false, Some(&t)),
        progress(0, 1)
    );
    // The folder sums them in.
    assert_eq!(
        folder_progress(&[(
            "src/a.ts".into(),
            symbol_progress(&nodes, &|_| false, false, Some(&t))
        )])
        .get("src/"),
        Some(&progress(0, 3))
    );
}

#[test]
fn n_stops_at_the_top_level_first_in_each_file_and_shift_n_comes_back_to_it() {
    let with_top = |key: &str, id: &str, quiet: bool| {
        file(
            key,
            false,
            Some(FileSymbols::Ready {
                nodes: vec![node(id)],
                top: Some(top(quiet)),
            }),
        )
    };
    let files = vec![
        with_top("a.ts", "a1", false),
        with_top("b.ts", "b1", false),
        with_top("c.ts", "c1", true),
    ];
    let at = |key: &str, id: Option<&str>, direction: i64, viewed: &[&str]| {
        let viewed: HashSet<String> = set(viewed);
        step_text(step_unviewed(
            &files,
            &place(key, id),
            direction,
            &|file, symbol| viewed.contains(&format!("{file}:{symbol}")),
        ))
    };
    assert_eq!(
        at("a.ts", None, 1, &[]),
        format!("a.ts:{TOP_LEVEL_ID} (top)")
    );
    assert_eq!(at("a.ts", Some(TOP_LEVEL_ID), 1, &[]), "a.ts:a1");
    assert_eq!(
        at("a.ts", Some("a1"), 1, &[]),
        format!("b.ts:{TOP_LEVEL_ID} (top)")
    );
    assert_eq!(
        at("a.ts", Some("a1"), 1, &[&format!("b.ts:{TOP_LEVEL_ID}")]),
        "b.ts:b1"
    );
    // Quiet top-level changes are passed.
    assert_eq!(at("b.ts", Some("b1"), 1, &[]), "c.ts:c1");
    assert_eq!(
        at("b.ts", Some("b1"), -1, &[]),
        format!("b.ts:{TOP_LEVEL_ID} (top)")
    );
    assert_eq!(at("b.ts", Some(TOP_LEVEL_ID), -1, &[]), "a.ts:a1");
}

#[test]
fn the_file_follows_its_ticks_the_last_counted_tick_marks_it_any_untick_unmarks_it() {
    let plan = |counted: Option<&[String]>,
                ids: &[&str],
                viewed: bool,
                file_viewed: bool,
                ticked: &[&str]| {
        let ticked = set(ticked);
        file_after_tick(counted, &v(ids), viewed, file_viewed, &|id| {
            ticked.contains(id)
        })
    };
    let nothing = FileAfterTick {
        file: None,
        others: vec![],
    };
    let counted = v(&[TOP_LEVEL_ID, "a", "b"]);
    let c = Some(&counted[..]);
    // Not the last: nothing happens to the file.
    assert_eq!(plan(c, &["a"], true, false, &[TOP_LEVEL_ID]), nothing);
    // The last one marks it.
    let mark = FileAfterTick {
        file: Some(FileMark::Mark),
        others: vec![],
    };
    assert_eq!(plan(c, &["b"], true, false, &[TOP_LEVEL_ID, "a"]), mark);
    // Several at once (a context row's V), finishing it.
    assert_eq!(plan(c, &["a", "b"], true, false, &[TOP_LEVEL_ID]), mark);
    // An untick of a Viewed file unmarks it, and ticks the rest, which read as viewed with the file.
    assert_eq!(
        plan(c, &["a"], false, true, &["b"]),
        FileAfterTick {
            file: Some(FileMark::Unmark),
            others: v(&[TOP_LEVEL_ID])
        }
    );
    // Ticking in a Viewed file, or unticking in an unviewed one, leaves the file alone.
    assert_eq!(plan(c, &["a"], true, true, &[]), nothing);
    assert_eq!(plan(c, &["a"], false, false, &["a"]), nothing);
    // Unknown or failed symbols: never marked, never unmarked.
    assert_eq!(
        plan(None, &["a"], true, false, &[TOP_LEVEL_ID, "b"]),
        nothing
    );
    assert_eq!(plan(None, &["a"], false, true, &[]), nothing);
    assert_eq!(plan(Some(&[]), &["a"], true, false, &[]), nothing);
}

#[test]
fn what_a_file_counts_for_its_viewed_mark() {
    assert_eq!(
        counted_ids(Some(&FileSymbols::Ready {
            nodes: vec![
                node("a"),
                quiet("q"),
                context("class:C", vec![node("class:C>m")])
            ],
            top: Some(top(false)),
        })),
        Some(v(&[TOP_LEVEL_ID, "a", "class:C>m"]))
    );
    assert_eq!(
        counted_ids(Some(&FileSymbols::Ready {
            nodes: vec![node("a")],
            top: Some(top(true)),
        })),
        Some(v(&["a"]))
    );
    assert_eq!(counted_ids(Some(&FileSymbols::Loading)), None);
    assert_eq!(
        counted_ids(Some(&FileSymbols::None {
            reason: "Couldn’t parse this file".into()
        })),
        None
    );
    assert_eq!(counted_ids(None), None);
    // A quiet symbol's tick does not finish a file whose real symbol is unticked.
    let ids = counted_ids(Some(&FileSymbols::Ready {
        nodes: vec![node("a"), quiet("q")],
        top: None,
    }));
    assert_eq!(
        file_after_tick(ids.as_deref(), &v(&["q"]), true, false, &|_| false),
        FileAfterTick {
            file: None,
            others: vec![]
        }
    );
}

#[test]
fn a_class_changed_only_by_a_brace_between_its_changed_methods_rolls_up_from_them() {
    let nodes = symbol_tree(
        &modified(&["class:C", "class:C>a", "class:C>b"]),
        None,
        &[],
        None,
        &set(&["class:C"]),
    );
    // No Body: the brace is nothing to read.
    assert_eq!(
        ids(&tree_order(&nodes)),
        v(&["class:C", "class:C>a", "class:C>b"])
    );
    assert_eq!(
        counted_ids(Some(&FileSymbols::Ready {
            nodes: nodes.clone(),
            top: None
        })),
        Some(v(&["class:C>a", "class:C>b"]))
    );
    let ticked: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    let on = |id: &str| ticked.borrow().contains(id);
    assert_eq!(rolled_up(&nodes[0], &on, false), Some(false));
    ticked.borrow_mut().insert("class:C>a".into());
    assert_eq!(rolled_up(&nodes[0], &on, false), Some(false));
    ticked.borrow_mut().insert("class:C>b".into());
    assert_eq!(
        rolled_up(&nodes[0], &on, false),
        Some(true),
        "All its methods viewed: the class reads viewed"
    );
    ticked.borrow_mut().remove("class:C>a");
    assert_eq!(
        rolled_up(&nodes[0], &on, false),
        Some(false),
        "One unticked: not any more"
    );
    // n walks the methods, never the class.
    let files = vec![file("c.ts", false, ready(nodes.clone()))];
    let step = step_unviewed(&files, &place("c.ts", None), 1, &|_, _| false);
    assert!(matches!(step, ReviewStep::Go { ref id, .. } if id == "class:C>a"));
    // V on the class ticks what is under it.
    assert_eq!(review_ids(&nodes[0]), v(&["class:C>a", "class:C>b"]));
}

#[test]
fn a_classs_changed_field_is_its_body_first_under_it() {
    let nodes = symbol_tree(
        &modified(&["class:C", "class:C>a", "class:C>b"]),
        None,
        &[],
        None,
        &set(&[]),
    );
    let body = body_id("class:C");
    assert_eq!(
        ids(&tree_order(&nodes)),
        vec![
            "class:C".into(),
            body.clone(),
            "class:C>a".into(),
            "class:C>b".into()
        ]
    );
    assert_eq!(
        nodes[0].children[0]
            .symbol
            .as_ref()
            .map(|s| s.definition.crumb.as_str()),
        Some("class:C · body")
    );
    assert_eq!(
        counted_ids(Some(&FileSymbols::Ready {
            nodes: nodes.clone(),
            top: None
        })),
        Some(vec![body.clone(), "class:C>a".into(), "class:C>b".into()])
    );
    assert_eq!(
        rolled_up(&nodes[0], &|id| id != body, false),
        Some(false),
        "Its methods are not all of it"
    );
    assert_eq!(rolled_up(&nodes[0], &|_| true, false), Some(true));
    // The Body is a stop, walked first under the class.
    let files = vec![file("c.ts", false, ready(nodes))];
    let step = step_unviewed(&files, &place("c.ts", Some("class:C")), 1, &|_, _| false);
    assert!(matches!(step, ReviewStep::Go { ref id, .. } if *id == body));
    // An added class whose methods folded into it is one leaf, with no Body.
    let added = symbol_tree(
        &[changed("class:Q", SymbolChange::Added)],
        None,
        &[],
        None,
        &set(&[]),
    );
    assert_eq!(
        counted_ids(Some(&FileSymbols::Ready {
            nodes: added,
            top: None
        })),
        Some(v(&["class:Q"]))
    );
}

#[test]
fn roll_ups_nest_and_one_untick_clears_them_up_to_the_file() {
    let nodes = symbol_tree(
        &modified(&[
            "namespace:N",
            "namespace:N>class:C",
            "namespace:N>class:C>m",
            "namespace:N>f",
        ]),
        None,
        &[],
        None,
        &set(&["namespace:N"]),
    );
    let body = body_id("namespace:N>class:C");
    let counted = counted_ids(Some(&FileSymbols::Ready {
        nodes: nodes.clone(),
        top: None,
    }))
    .expect("counted");
    assert_eq!(
        counted,
        vec![body, "namespace:N>class:C>m".into(), "namespace:N>f".into()]
    );
    let ticked: RefCell<HashSet<String>> = RefCell::new(counted.iter().cloned().collect());
    let on = |id: &str| ticked.borrow().contains(id);
    let namespace = &nodes[0];
    let inner = namespace
        .children
        .iter()
        .find(|n| n.id == "namespace:N>class:C")
        .expect("inner");
    assert_eq!(rolled_up(namespace, &on, false), Some(true));
    assert_eq!(rolled_up(inner, &on, false), Some(true));
    // The last tick marks the file; one untick clears the class, the namespace and the file.
    assert_eq!(
        file_after_tick(
            Some(&counted),
            &v(&["namespace:N>f"]),
            true,
            false,
            &|id| id != "namespace:N>f" && on(id)
        )
        .file,
        Some(FileMark::Mark)
    );
    ticked.borrow_mut().remove("namespace:N>class:C>m");
    assert_eq!(rolled_up(inner, &on, false), Some(false));
    assert_eq!(rolled_up(namespace, &on, false), Some(false));
    assert_eq!(
        file_after_tick(
            Some(&counted),
            &v(&["namespace:N>class:C>m"]),
            false,
            true,
            &on
        )
        .file,
        Some(FileMark::Unmark)
    );
    // The scrolled-through ticks see the same items: a container is never among them.
    assert!(
        !counted.contains(&"namespace:N".to_string())
            && !counted.contains(&"namespace:N>class:C".to_string())
    );
}

#[test]
fn a_symbol_rows_counts_leave_out_the_zero_half() {
    assert_eq!(item_counts(3, 0).text, "+3");
    assert_eq!(item_counts(0, 2).text, "−2");
    assert_eq!(item_counts(1, 1).text, "+1 −1");
    assert_eq!(item_counts(0, 0).text, "+0");
    assert_eq!(
        item_counts(0, 2).parts,
        vec![CountPart {
            sign: '−',
            count: 2
        }]
    );
}
