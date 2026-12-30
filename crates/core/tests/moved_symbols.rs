//! Ported from the donor's `tests/moved-symbols.test.ts`: moved and renamed symbols (#398), with real tree-sitter.
//! Each case is a synthetic PR: files with their old and new text. A wrong "moved from" is worse than none, so every
//! negative case expects no move at all.
//!
//! Dropped:
//! - "?moved-symbols: six moves, two renames…" (line 614) and "?moved-symbols-large: every move is found…" (629):
//!   they read the donor's browser fixtures (`tests/fixtures/moved-symbols.ts`, built by TypeScript, with the
//!   wall-clock budget of `perf-budget.ts`) through its noise comparison; the matcher they drive is covered above.
//! - "a failure reading the trees for symbols leaves the noise classification as it is" (666): it tests the donor's
//!   `classifyNoise` reading symbols from the noise comparison's trees; Anvil reads a file's moves on their own
//!   (`moved_symbols::file_prints`), so there is no shared parse to fail.
//!
//! Differences in form: the C# fixtures' namespace is renamed (the donor's app name); it is no token a match reads
//! differently. Patches built with jsdiff's `structuredPatch` are built with `similar`
//! (`support/syntax_scope_fixture.rs`). Prints' hashes are compared only by the matches they make: the hash function
//! is the donor's, but no case asserts a value.

#[path = "support/syntax_scope_fixture.rs"]
mod fixture;

use anvil_core::code::moved_symbols::*;
use anvil_core::code::syntax_scope::syntax_language;

fn text(lines: &[String]) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

#[derive(Default)]
struct FixtureFile {
    path: &'static str,
    previous_path: Option<&'static str>,
    before: Option<Vec<String>>,
    after: Option<Vec<String>>,
}

/// A file's candidates, as the server reads them.
fn move_file(file: FixtureFile) -> MoveFile {
    let language = syntax_language(file.path).unwrap();
    let before = file.before.unwrap_or_default();
    let after = file.after.unwrap_or_default();
    let input = if before.is_empty() {
        SymbolsInput::Added { text: text(&after) }
    } else if after.is_empty() {
        SymbolsInput::Deleted {
            text: text(&before),
        }
    } else {
        SymbolsInput::Modified {
            text: text(&after),
            hunks: fixture::hunks_of(&before, &after),
        }
    };
    MoveFile {
        file: file.path.into(),
        path: file.path.into(),
        previous_path: file.previous_path.map(String::from),
        family: language_family(language).into(),
        prints: file_prints(language, &input).unwrap(),
    }
}
fn moves(files: Vec<FixtureFile>) -> MovesResult {
    let files: Vec<MoveFile> = files.into_iter().map(move_file).collect();
    match_moves(&files, MoveLimits::default())
}
/// A move's changed lines on each side (`move_edits`).
fn edits(m: &SymbolMove) -> Option<(Vec<i64>, Vec<i64>)> {
    move_edits(m).map(|e| (e.before, e.after))
}
/// A move in words: `a.ts:3 save -> b.ts:7 save`.
fn spoken(m: &SymbolMove) -> String {
    format!(
        "{}:{} {} -> {}:{} {}",
        m.from.path, m.from.start, m.from.name, m.to.path, m.to.start, m.to.name
    )
}
fn spoken_all(result: &MovesResult) -> Vec<String> {
    result.moves.iter().map(spoken).collect()
}
fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}
fn file(path: &'static str, before: Vec<String>, after: Vec<String>) -> FixtureFile {
    FixtureFile {
        path,
        before: Some(before),
        after: Some(after),
        ..Default::default()
    }
}
fn cat(parts: &[&[String]]) -> Vec<String> {
    parts.concat()
}
fn blank() -> Vec<String> {
    vec![String::new()]
}
fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

// ── Fixtures ────────────────────────────────────────────────────────────────

/// A TypeScript function of `steps + 3` lines whose statements depend on `seed`, so different seeds differ.
fn ts_function(name: &str, seed: &str, steps: usize, indent: &str) -> Vec<String> {
    let mut v = vec![
        format!("{indent}export function {name}(input: number[], limit: number): number {{"),
        format!("{indent}  let total = 0;"),
    ];
    v.extend((0..steps).map(|i| {
        format!("{indent}  total += input[{i}] * {seed}{i} - Math.min(limit, input.length + {i});")
    }));
    v.push(format!("{indent}  return total;"));
    v.push(format!("{indent}}}"));
    v
}
fn ts_fn(name: &str, seed: &str) -> Vec<String> {
    ts_function(name, seed, 8, "")
}
fn filler(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|i| format!("export const {prefix}{i} = {i};"))
        .collect()
}
fn cs_method(name: &str, ty: &str, steps: usize, extra: &str) -> Vec<String> {
    let mut v = vec![
        format!("        public int {name}({ty} value, int limit)"),
        "        {".into(),
        "            var total = 0;".into(),
    ];
    v.extend(
        (0..steps)
            .map(|i| format!("            total += Compute(value, {i}) * (limit - {i});{extra}")),
    );
    v.push("            return total;".into());
    v.push("        }".into());
    v
}
fn cs_class(name: &str, body: &[String]) -> Vec<String> {
    let mut v = s(&["namespace Anvil.Moves", "{"]);
    v.push(format!("    public class {name}"));
    v.push("    {".into());
    v.extend(body.iter().cloned());
    v.extend(s(&["    }", "}"]));
    v
}
fn method_of(lines: Vec<String>) -> Vec<String> {
    lines
        .into_iter()
        .map(|l| l.replacen("export function ", "", 1))
        .collect()
}

// ── True moves ──────────────────────────────────────────────────────────────

#[test]
fn a_function_moved_to_another_file_is_moved_from_there_unchanged() {
    let result = moves(vec![
        file(
            "src/a.ts",
            cat(&[
                &filler("a", 4),
                &blank(),
                &ts_fn("accumulate", "x"),
                &blank(),
                &filler("b", 4),
            ]),
            cat(&[&filler("a", 4), &blank(), &filler("b", 4)]),
        ),
        file(
            "src/b.ts",
            filler("c", 6),
            cat(&[&filler("c", 6), &blank(), &ts_fn("accumulate", "x")]),
        ),
    ]);
    assert_eq!(
        spoken_all(&result),
        ["src/a.ts:6 accumulate -> src/b.ts:8 accumulate"]
    );
    let m = &result.moves[0];
    assert!(m.exact);
    assert!(!m.renamed);
    assert_eq!(edits(m), Some((vec![], vec![])));
}

#[test]
fn a_function_moved_within_its_file_is_moved_from_its_old_line() {
    let one = ts_fn("first", "p");
    let two = ts_fn("second", "q");
    let result = moves(vec![file(
        "src/order.ts",
        cat(&[&one, &blank(), &filler("m", 10), &blank(), &two]),
        cat(&[&filler("m", 10), &blank(), &two, &blank(), &one]),
    )]);
    assert_eq!(
        spoken_all(&result),
        ["src/order.ts:1 first -> src/order.ts:25 first"]
    );
}

#[test]
fn a_renamed_function_with_the_same_body_is_renamed_from_its_old_name_recursive_calls_included() {
    let body = |name: &str| {
        vec![
            format!("export function {name}(node: Tree | undefined, depth: number): number {{"),
            "  if (!node) return depth;".into(),
            format!("  const left = {name}(node.left, depth + 1);"),
            format!("  const right = {name}(node.right, depth + 1);"),
            "  return Math.max(left, right, node.weight * depth);".into(),
            "}".into(),
        ]
    };
    let result = moves(vec![
        file(
            "src/tree.ts",
            cat(&[&filler("t", 3), &blank(), &body("depthOf")]),
            filler("t", 3),
        ),
        file(
            "src/walk.ts",
            filler("w", 3),
            cat(&[&filler("w", 3), &blank(), &body("treeDepth")]),
        ),
    ]);
    assert_eq!(
        spoken_all(&result),
        ["src/tree.ts:5 depthOf -> src/walk.ts:5 treeDepth"]
    );
    assert!(result.moves[0].renamed);
    assert!(result.moves[0].exact);
    // The rename is a real edit of its signature line; the recursive calls are too, and nothing else.
    assert_eq!(
        edits(&result.moves[0]),
        Some((vec![5, 7, 8], vec![5, 7, 8]))
    );
}

#[test]
fn a_move_with_a_small_edit_is_moved_and_only_the_edited_line_is_an_edit() {
    let before = ts_function("accumulate", "x", 12, "");
    let mut after = before.clone();
    after[6] = after[6].replace("input[4] * x4", "input[4] * x4 * 2");
    let result = moves(vec![
        file("src/a.ts", cat(&[&filler("a", 3), &before]), filler("a", 3)),
        file("src/b.ts", filler("b", 3), cat(&[&filler("b", 3), &after])),
    ]);
    assert_eq!(result.moves.len(), 1, "{:?}", spoken_all(&result));
    let m = &result.moves[0];
    assert!(!m.exact);
    assert!(m.similarity >= SAME_NAME, "similarity {}", m.similarity);
    assert_eq!(edits(m), Some((vec![10], vec![10])));
}

#[test]
fn a_moved_class_is_one_move_not_one_per_method() {
    let klass = |name: &str| {
        cat(&[
            &[format!("export class {name} {{")],
            &method_of(ts_function("save", "s", 6, "  ")),
            &blank(),
            &method_of(ts_function("load", "l", 6, "  ")),
            &s(&["}"]),
        ])
    };
    let result = moves(vec![
        file(
            "src/store.ts",
            cat(&[&filler("s", 3), &blank(), &klass("Store")]),
            filler("s", 3),
        ),
        FixtureFile {
            path: "src/store/index.ts",
            after: Some(klass("Store")),
            ..Default::default()
        },
    ]);
    assert_eq!(
        spoken_all(&result),
        ["src/store.ts:5 Store -> src/store/index.ts:1 Store"]
    );
}

#[test]
fn a_function_moved_into_a_class_becomes_a_method_there() {
    let f = ts_fn("flush", "f");
    let method = method_of(ts_function("flush", "f", 8, "  "));
    let result = moves(vec![
        file("src/flush.ts", cat(&[&filler("f", 2), &f]), filler("f", 2)),
        file(
            "src/queue.ts",
            s(&["export class Queue {", "  size = 0;", "}"]),
            cat(&[
                &s(&["export class Queue {", "  size = 0;"]),
                &method,
                &s(&["}"]),
            ]),
        ),
    ]);
    // `export function` is gone from the method: not exact, but the same name and body.
    assert_eq!(
        spoken_all(&result),
        ["src/flush.ts:3 flush -> src/queue.ts:3 flush"]
    );
    assert!(!result.moves[0].exact);
}

#[test]
fn a_renamed_file_names_the_symbol_at_its_old_path() {
    let result = moves(vec![
        FixtureFile {
            path: "src/new-name.ts",
            previous_path: Some("src/old-name.ts"),
            before: Some(cat(&[&filler("o", 4), &ts_fn("parse", "p")])),
            after: Some(filler("o", 4)),
        },
        FixtureFile {
            path: "src/parse.ts",
            after: Some(ts_fn("parse", "p")),
            ..Default::default()
        },
    ]);
    assert_eq!(result.moves.len(), 1);
    assert_eq!(result.moves[0].from.path, "src/old-name.ts");
    assert_eq!(result.moves[0].from.diff_path, "src/new-name.ts");
}

#[test]
fn cs_a_method_moved_to_another_class_and_one_renamed_match() {
    let result = moves(vec![
        file(
            "Runtime/Bridge.cs",
            cs_class(
                "Bridge",
                &cat(&[
                    &cs_method("Flush", "int", 6, ""),
                    &blank(),
                    &cs_method("Drain", "string", 7, ""),
                ]),
            ),
            cs_class("Bridge", &s(&["        public int Size;"])),
        ),
        file(
            "Runtime/Queue.cs",
            cs_class("Queue", &s(&["        public int Count;"])),
            cs_class(
                "Queue",
                &cat(&[
                    &s(&["        public int Count;", ""]),
                    &cs_method("Flush", "int", 6, ""),
                    &blank(),
                    &cs_method("DrainAll", "string", 7, ""),
                ]),
            ),
        ),
    ]);
    assert_eq!(
        sorted(spoken_all(&result)),
        [
            "Runtime/Bridge.cs:17 Drain -> Runtime/Queue.cs:19 DrainAll",
            "Runtime/Bridge.cs:5 Flush -> Runtime/Queue.cs:7 Flush",
        ]
    );
}

#[test]
fn python_a_function_moved_between_modules_matches() {
    let def = |name: &str| {
        let mut v = vec![format!("def {name}(rows, limit):"), "    total = 0".into()];
        v.extend((0..6).map(|i| format!("    total += rows[{i}] * (limit - {i}) + len(rows)")));
        v.push("    return total".into());
        v
    };
    let result = moves(vec![
        file(
            "pkg/a.py",
            cat(&[&s(&["import os", ""]), &def("score"), &s(&["", "X = 1"])]),
            s(&["import os", "", "X = 1"]),
        ),
        file(
            "pkg/b.py",
            s(&["import sys"]),
            cat(&[&s(&["import sys", ""]), &def("score")]),
        ),
    ]);
    assert_eq!(
        spoken_all(&result),
        ["pkg/a.py:3 score -> pkg/b.py:3 score"]
    );
}

// ── Negatives ───────────────────────────────────────────────────────────────

#[test]
fn similar_but_different_functions_do_not_match() {
    // The same shape, other operands and names in every line: a new function, not the deleted one.
    let result = moves(vec![
        file(
            "src/a.ts",
            cat(&[&filler("a", 2), &ts_fn("sumPrices", "price")]),
            filler("a", 2),
        ),
        file(
            "src/b.ts",
            filler("b", 2),
            cat(&[&filler("b", 2), &ts_fn("sumWeights", "weight")]),
        ),
    ]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn a_rewritten_function_under_the_same_name_in_place_is_not_a_move() {
    let before = ts_fn("accumulate", "x");
    let re = regex::Regex::new(r"input\[(\d)\]").unwrap();
    let after: Vec<String> = before
        .iter()
        .map(|l| re.replacen(l, 1, "values.at($1) ?? 0").into_owned())
        .collect();
    let result = moves(vec![file(
        "src/a.ts",
        cat(&[&filler("a", 4), &before, &filler("b", 4)]),
        cat(&[&filler("a", 4), &after, &filler("b", 4)]),
    )]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn a_function_reindented_in_place_wrapped_in_a_block_is_not_a_move() {
    let f = ts_fn("accumulate", "x");
    let indented: Vec<String> = f.iter().map(|l| format!("  {l}")).collect();
    let result = moves(vec![file(
        "src/a.ts",
        cat(&[&filler("a", 4), &f, &filler("b", 4)]),
        cat(&[
            &filler("a", 4),
            &s(&["export namespace Totals {"]),
            &indented,
            &s(&["}"]),
            &filler("b", 4),
        ]),
    )]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn duplicated_boilerplate_is_a_tie_two_removed_copies_one_added_match_nothing() {
    let dispose = |owner: &str| {
        cat(&[
            &[format!("export class {owner} {{")],
            &s(&[
                "  dispose(): void {",
                "    for (const listener of this.listeners) listener.close();",
                "    this.listeners.length = 0;",
                "    this.timers.forEach((timer) => clearTimeout(timer));",
                "    this.timers.clear();",
                "    this.closed = true;",
                "  }",
                "}",
            ]),
        ])
    };
    let x = dispose("X");
    let method = x[1..x.len() - 1].to_vec();
    let result = moves(vec![
        file(
            "src/a.ts",
            cat(&[&dispose("A"), &filler("a", 4)]),
            cat(&[&s(&["export class A {", "}"]), &filler("a", 4)]),
        ),
        file(
            "src/b.ts",
            cat(&[&dispose("B"), &filler("b", 4)]),
            cat(&[&s(&["export class B {", "}"]), &filler("b", 4)]),
        ),
        file(
            "src/base.ts",
            s(&["export class Base {", "}"]),
            cat(&[&s(&["export class Base {"]), &method, &s(&["}"])]),
        ),
    ]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn a_copy_that_keeps_its_original_is_not_a_move() {
    let f = ts_fn("accumulate", "x");
    let result = moves(vec![
        file(
            "src/a.ts",
            cat(&[&filler("a", 2), &f]),
            cat(&[&filler("a", 2), &f, &s(&["// kept"])]),
        ),
        file("src/b.ts", filler("b", 2), cat(&[&filler("b", 2), &f])),
    ]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn overloads_two_near_equal_rivals_for_one_edited_copy_match_nothing() {
    // Save(int) and Save(long) differ only in a parameter type; the new copy, edited, is as near to both.
    let result = moves(vec![
        file(
            "Runtime/Store.cs",
            cs_class(
                "Store",
                &cat(&[
                    &cs_method("Save", "int", 8, ""),
                    &blank(),
                    &cs_method("Save", "long", 8, ""),
                ]),
            ),
            cs_class("Store", &s(&["        public int Size;"])),
        ),
        file(
            "Runtime/Writer.cs",
            cs_class("Writer", &s(&["        public int Count;"])),
            cs_class(
                "Writer",
                &cat(&[
                    &s(&["        public int Count;", ""]),
                    &cs_method("Save", "short", 8, " Log(total);"),
                ]),
            ),
        ),
    ]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn overloads_that_move_together_each_match_their_own_copy() {
    let result = moves(vec![
        file(
            "Runtime/Store.cs",
            cs_class(
                "Store",
                &cat(&[
                    &cs_method("Save", "int", 8, ""),
                    &blank(),
                    &cs_method("Save", "long", 8, ""),
                ]),
            ),
            cs_class("Store", &s(&["        public int Size;"])),
        ),
        file(
            "Runtime/Writer.cs",
            cs_class("Writer", &s(&["        public int Count;"])),
            cs_class(
                "Writer",
                &cat(&[
                    &s(&["        public int Count;", ""]),
                    &cs_method("Save", "long", 8, ""),
                    &blank(),
                    &cs_method("Save", "int", 8, ""),
                ]),
            ),
        ),
    ]);
    assert_eq!(
        sorted(spoken_all(&result)),
        [
            "Runtime/Store.cs:19 Save -> Runtime/Writer.cs:7 Save",
            "Runtime/Store.cs:5 Save -> Runtime/Writer.cs:21 Save",
        ]
    );
}

#[test]
fn tiny_functions_and_getters_never_match_even_when_identical() {
    let tiny = s(&[
        "export function id(value: number): number {",
        "  return value;",
        "}",
    ]);
    let getter = s(&[
        "export class Box {",
        "  get size(): number { return this.items.length; }",
        "}",
    ]);
    let result = moves(vec![
        file(
            "src/a.ts",
            cat(&[&filler("a", 2), &tiny, &getter]),
            filler("a", 2),
        ),
        file(
            "src/b.ts",
            filler("b", 2),
            cat(&[&filler("b", 2), &tiny, &getter]),
        ),
    ]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn a_renamed_function_with_edits_needs_the_stricter_threshold() {
    let before = ts_function("accumulate", "x", 10, "");
    let mut after = ts_function("sumAll", "x", 10, "");
    // Two of ten statements rewritten (similarity about 0.75): close enough under the same name, not under a new one.
    for i in [3, 6] {
        after[i] = format!("  total -= limit / ({i} + input.length);");
    }
    let renamed = moves(vec![
        file("src/a.ts", cat(&[&filler("a", 2), &before]), filler("a", 2)),
        file("src/b.ts", filler("b", 2), cat(&[&filler("b", 2), &after])),
    ]);
    let same: Vec<String> = after
        .iter()
        .map(|l| l.replacen("sumAll", "accumulate", 1))
        .collect();
    let same_name = moves(vec![
        file("src/a.ts", cat(&[&filler("a", 2), &before]), filler("a", 2)),
        file("src/b.ts", filler("b", 2), cat(&[&filler("b", 2), &same])),
    ]);
    assert!(spoken_all(&renamed).is_empty());
    assert_eq!(
        spoken_all(&same_name),
        ["src/a.ts:3 accumulate -> src/b.ts:3 accumulate"]
    );
}

#[test]
fn another_language_is_never_a_match() {
    let mut py = vec!["def score(rows, limit):".to_string()];
    py.extend((0..6).map(|i| format!("    total = rows[{i}] * (limit - {i})")));
    py.push("    return total".into());
    let result = moves(vec![
        FixtureFile {
            path: "pkg/a.py",
            before: Some(py),
            after: Some(vec![]),
            ..Default::default()
        },
        FixtureFile {
            path: "src/b.ts",
            after: Some(ts_fn("score", "x")),
            ..Default::default()
        },
    ]);
    assert!(spoken_all(&result).is_empty());
}

// ── Review regressions ──────────────────────────────────────────────────────

fn rewrite(lines: &[String], index: usize) -> Vec<String> {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i == index {
                format!("  total -= limit / ({index} + input.length);")
            } else {
                l.clone()
            }
        })
        .collect()
}

#[test]
fn a_ties_copies_still_count_as_rivals_an_edited_copy_as_near_to_them_as_to_its_original_matches_nothing()
 {
    let original = ts_function("accumulate", "x", 10, "");
    let edited = rewrite(&original, 3);
    // A near copy of the original, removed twice: a tie, which never matches, but a rival all the same.
    let near = rewrite(&original, 6);
    let control = moves(vec![
        file(
            "src/a.ts",
            cat(&[&filler("a", 2), &original]),
            filler("a", 2),
        ),
        file("src/b.ts", filler("b", 2), cat(&[&filler("b", 2), &edited])),
    ]);
    assert_eq!(control.moves.len(), 1, "Without the rivals it is a move");
    let result = moves(vec![
        file(
            "src/a.ts",
            cat(&[&filler("a", 2), &original]),
            filler("a", 2),
        ),
        file("src/b.ts", filler("b", 2), cat(&[&filler("b", 2), &edited])),
        file("src/c.ts", cat(&[&filler("c", 2), &near]), filler("c", 2)),
        file("src/d.ts", cat(&[&filler("d", 2), &near]), filler("d", 2)),
    ]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn small_bodies_count_as_rivals_too() {
    // A rival under the similarity size floor still blocks: the floor only decides what may match.
    let original = ts_function("accumulate", "x", 10, "");
    let mut files = vec![
        move_file(file(
            "src/a.ts",
            cat(&[&filler("a", 2), &original]),
            filler("a", 2),
        )),
        move_file(file(
            "src/b.ts",
            filler("b", 2),
            cat(&[&filler("b", 2), &rewrite(&original, 3)]),
        )),
        move_file(file(
            "src/c.ts",
            cat(&[&filler("c", 2), &rewrite(&original, 6)]),
            filler("c", 2),
        )),
    ];
    assert_eq!(
        match_moves(&files, MoveLimits::default()).moves.len(),
        0,
        "Two near rivals: no match"
    );
    // Token counts as if the bodies were small: the pair just over the floor, the rival just under it.
    files[0].prints.before[0].tokens = 70;
    files[1].prints.after[0].tokens = 70;
    files[2].prints.before[0].tokens = 59;
    assert_eq!(
        match_moves(&files, MoveLimits::default()).moves.len(),
        0,
        "A rival below the size floor still blocks the match"
    );
}

#[test]
fn an_edit_in_place_parted_from_its_removed_block_by_blank_lines_is_not_a_move() {
    // The old function is removed, two blank lines stay as context, and the edited, re-indented copy follows them.
    let f = |indent: &str, op: &str| -> Vec<String> {
        ts_function("foo", "x", 10, "")
            .into_iter()
            .enumerate()
            .map(|(i, l)| {
                if i == 6 {
                    l.replacen("- Math", &format!("{op} Math"), 1)
                } else {
                    l
                }
            })
            .map(|l| format!("{indent}{l}"))
            .collect()
    };
    let result = moves(vec![file(
        "src/a.ts",
        cat(&[&filler("a", 7), &f("", "-"), &s(&["", ""]), &filler("b", 3)]),
        cat(&[
            &filler("a", 7),
            &s(&["", ""]),
            &f("    ", "+"),
            &filler("b", 3),
        ]),
    )]);
    assert!(spoken_all(&result).is_empty());
}

#[test]
fn a_side_with_more_candidates_than_it_keeps_is_reported_and_refuses_the_match() {
    let many: Vec<String> = (0..401)
        .flat_map(|i| ts_function(&format!("f{i}"), &format!("s{i}x"), 2, ""))
        .collect();
    let many = move_file(FixtureFile {
        path: "src/many.ts",
        after: Some(many),
        ..Default::default()
    });
    assert!(many.prints.capped);
    let source = move_file(file(
        "src/a.ts",
        cat(&[&filler("a", 2), &ts_function("f0", "s0x", 2, "")]),
        filler("a", 2),
    ));
    let files = [source, many];
    assert_eq!(match_moves(&files, MoveLimits::default()).moves.len(), 0);
    assert!(match_moves(&files, MoveLimits::default()).capped);
}

// ── Limits ──────────────────────────────────────────────────────────────────

#[test]
fn past_the_pair_limit_the_similarity_pass_is_dropped_whole_exact_matches_stay() {
    let edited: Vec<String> = ts_function("edited", "e", 10, "")
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            if i == 4 {
                l.replacen("Math.min", "Math.max", 1)
            } else {
                l
            }
        })
        .collect();
    let files = vec![
        move_file(FixtureFile {
            path: "src/a.ts",
            before: Some(cat(&[
                &ts_fn("keep", "k"),
                &ts_function("edited", "e", 10, ""),
            ])),
            after: Some(vec![]),
            ..Default::default()
        }),
        move_file(FixtureFile {
            path: "src/b.ts",
            after: Some(cat(&[&ts_fn("keep", "k"), &edited])),
            ..Default::default()
        }),
    ];
    assert_eq!(match_moves(&files, MoveLimits::default()).moves.len(), 2);
    let capped = match_moves(
        &files,
        MoveLimits {
            pairs: 0,
            ..MoveLimits::default()
        },
    );
    assert!(capped.capped);
    assert_eq!(spoken_all(&capped), ["src/a.ts:1 keep -> src/b.ts:1 keep"]);
}

#[test]
fn sketch_similarity_is_exact_for_small_sets_and_symmetric() {
    let a = [1, 2, 3, 4];
    let b = [2, 3, 4, 5];
    assert_eq!(sketch_similarity(&a, &b), 3.0 / 5.0);
    assert_eq!(sketch_similarity(&b, &a), 3.0 / 5.0);
}

#[test]
fn python_a_line_that_left_its_loop_is_an_edit() {
    // `pad` is how far a level is indented, `last` how deep the last line is.
    let score = |pad: usize, last: usize| -> Vec<String> {
        [
            (0, "def score(items, weights):"),
            (1, "for item in items:"),
            (2, "total = compute_total(item, weights, scale=2)"),
            (2, "record_value(item.name, total, weights[item.kind])"),
            (2, "notify_listeners(item, total, \"done\", retries=3)"),
            (last, "archive_item(item, total, \"archived\", keep=True)"),
        ]
        .iter()
        .map(|(depth, line)| format!("{}{line}", " ".repeat(pad * depth)))
        .collect()
    };
    let moved = |after: Vec<String>| {
        let mut found = moves(vec![
            FixtureFile {
                path: "a.py",
                before: Some(score(4, 2)),
                ..Default::default()
            },
            FixtureFile {
                path: "b.py",
                after: Some(after),
                ..Default::default()
            },
        ])
        .moves;
        assert_eq!(found.len(), 1);
        let m = found.remove(0);
        (m.exact, edits(&m).unwrap().1)
    };
    assert_eq!(moved(score(4, 1)), (false, vec![6]));
    // The same code at another width, or in a class, is the same code.
    assert_eq!(moved(score(2, 2)), (true, vec![]));
    let mut method = vec!["class Scorer:".to_string()];
    method.extend(score(4, 2).iter().map(|l| format!("    {l}")));
    assert_eq!(moved(method), (true, vec![]));
}
