//! Ported from the donor's `tests/show-scope.test.ts`: 7 of its 8 cases.
//!
//! Dropped:
//! - "A definition holding a change the view leaves out is not shown" (line 112): opaque gaps belong to Explanation
//!   topics → G7.

use anvil_core::code::syntax_scope::{DefinitionKind, SyntaxDefinition};
use anvil_core::diff::gaps::*;
use anvil_core::diff::hunk_scopes::SideDefinitions;
use anvil_core::diff::show_scope::*;

/// A 200-line file whose line n reads `line n`; each change rewrites one line, with three lines of context.
fn lines() -> Vec<String> {
    (1..=200).map(|i| format!("line {i}")).collect()
}
fn hunk(changed: &[i64]) -> GapHunk {
    let l = lines();
    let first = (changed[0] - 3).max(1);
    let last = (changed[changed.len() - 1] + 3).min(l.len() as i64);
    let mut rows = Vec::new();
    for n in first..=last {
        if changed.contains(&n) {
            rows.push(DiffRow {
                kind: RowKind::Del,
                text: format!("old {n}"),
            });
            rows.push(DiffRow {
                kind: RowKind::Add,
                text: l[(n - 1) as usize].clone(),
            });
        } else {
            rows.push(DiffRow {
                kind: RowKind::Context,
                text: l[(n - 1) as usize].clone(),
            });
        }
    }
    GapHunk {
        old_start: first,
        new_start: first,
        rows,
        no_eof_old: false,
        no_eof_new: false,
    }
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
fn plan_with(
    hunks: &[GapHunk],
    after: &[SyntaxDefinition],
    before: Option<&[SyntaxDefinition]>,
) -> (Vec<DiffGap>, Vec<ShownScope>) {
    let l = lines();
    let gaps = diff_gaps(hunks, Some(l.len() as i64)).unwrap();
    let parts = revealed_parts(hunks, &gaps, &GapReveals::new(), Some(&l), SMALL_GAP);
    let plan = show_scope_plan(
        &parts,
        Some(&gaps),
        SideDefinitions {
            after: Some(after),
            before,
        },
        SCOPE_CONTEXT_BUDGET,
        SCOPE_JOIN_LINES,
    );
    (gaps, plan)
}
fn plan(hunks: &[GapHunk], after: &[SyntaxDefinition]) -> Vec<ShownScope> {
    plan_with(hunks, after, None).1
}
/// The new lines the diff shows once the plan's spans are revealed.
fn shown_after(hunks: &[GapHunk], after: &[SyntaxDefinition]) -> Vec<(i64, i64)> {
    let l = lines();
    let (gaps, shown) = plan_with(hunks, after, None);
    let mut reveals = GapReveals::new();
    for scope in &shown {
        for &(start, end) in &scope.spans {
            reveals = reveal_span(&reveals, &gaps, start, end);
        }
    }
    revealed_parts(hunks, &gaps, &reveals, Some(&l), SMALL_GAP)
        .iter()
        .filter_map(|p| match p {
            GapPart::Hunk { hunk, .. } => {
                let news = hunk.rows.iter().filter(|r| r.kind != RowKind::Del).count() as i64;
                Some((hunk.new_start, hunk.new_start + news - 1))
            }
            _ => None,
        })
        .collect()
}
use DefinitionKind::*;

#[test]
fn the_budget_is_one_named_constant_10_lines_above_and_10_below_hunks_of_one_definition_join_across_20()
 {
    assert_eq!(SCOPE_CONTEXT_BUDGET, 10);
    assert_eq!(SCOPE_JOIN_LINES, 20);
}

#[test]
fn a_function_whose_rest_is_within_the_budget_above_and_below_shows_whole() {
    // The change at line 50 shows 47–53; save() is 40–62: 7 lines above, 9 below.
    let save = [def(Function, "save", 40, 62)];
    let shown = plan(&[hunk(&[50])], &save);
    assert_eq!(
        shown
            .iter()
            .map(|s| (s.key.as_str(), s.spans.clone()))
            .collect::<Vec<_>>(),
        [("40-62", vec![(40, 46), (54, 62)])]
    );
    assert_eq!(shown_after(&[hunk(&[50])], &save), [(40, 62)]);
}

#[test]
fn exactly_10_lines_above_and_below_still_fits_11_on_either_side_does_not() {
    // The hunk shows 47–53.
    assert_eq!(
        plan(&[hunk(&[50])], &[def(Function, "edge", 37, 63)]).len(),
        1,
        "10 and 10"
    );
    assert_eq!(
        plan(&[hunk(&[50])], &[def(Function, "above", 36, 63)]).len(),
        0,
        "11 above"
    );
    assert_eq!(
        plan(&[hunk(&[50])], &[def(Function, "below", 37, 64)]).len(),
        0,
        "11 below"
    );
    // A long function with its change in the middle keeps plain context and Show whole function.
    assert_eq!(
        shown_after(&[hunk(&[100])], &[def(Function, "long", 60, 140)]),
        [(97, 103)]
    );
}

#[test]
fn two_hunks_of_one_definition_join_when_the_lines_between_them_are_few_and_keep_their_gap_when_not()
 {
    // Hunks at 50 and 66 show 47–53 and 63–69: 9 lines between them.
    let short = [def(Function, "short", 42, 75)];
    assert_eq!(
        plan(&[hunk(&[50]), hunk(&[66])], &short)[0].spans,
        [(42, 46), (54, 62), (70, 75)]
    );
    assert_eq!(
        shown_after(&[hunk(&[50]), hunk(&[66])], &short),
        [(42, 75)],
        "one continuous view of the function"
    );
    // Hunks at 50 and 80 show 47–53 and 77–83: 23 lines between them, past the join; the ends still show.
    let long = [def(Function, "apart", 42, 90)];
    assert_eq!(
        plan(&[hunk(&[50]), hunk(&[80])], &long)[0].spans,
        [(42, 46), (84, 90)]
    );
    assert_eq!(
        shown_after(&[hunk(&[50]), hunk(&[80])], &long),
        [(42, 53), (77, 90)]
    );
}

#[test]
fn the_next_definition_out_shows_too_while_it_still_fits_and_walking_out_stops_at_the_first_that_does_not()
 {
    // A short method in a short class: the whole class shows, and its method is inside it.
    let method = def(Method, "flush", 45, 56);
    let class = def(Class, "Store", 40, 60);
    assert_eq!(
        plan(&[hunk(&[50])], &[class, method.clone()])
            .iter()
            .map(|s| (s.definition.name.as_str(), s.spans.clone()))
            .collect::<Vec<_>>(),
        [("Store", vec![(40, 46), (54, 60)])]
    );
    // The class is too long above: the method alone.
    let tall = def(Class, "Tall", 20, 60);
    assert_eq!(
        plan(&[hunk(&[50])], &[tall, method])
            .iter()
            .map(|s| s.definition.name.as_str())
            .collect::<Vec<_>>(),
        ["flush"]
    );
    // A module around a class that does not fit is never shown, even though the module would be cheap from its end.
    let inner = def(Function, "inner", 30, 70);
    let module = def(Module, "m", 28, 72);
    assert_eq!(
        plan(&[hunk(&[50])], &[module, inner]),
        [],
        "inner costs 17 above, so nothing outside it is tried"
    );
}

#[test]
fn a_definition_already_on_screen_adds_nothing_a_hunk_outside_every_definition_is_left_alone() {
    assert_eq!(plan(&[hunk(&[50])], &[def(Function, "tiny", 48, 52)]), []);
    assert_eq!(
        plan(&[hunk(&[50])], &[def(Function, "elsewhere", 100, 110)]),
        []
    );
}

#[test]
fn a_hunk_that_only_deletes_uses_the_old_files_definition_in_new_line_numbers() {
    // Line 50 is deleted: old 47–53 shows; new lines move up one after it. The old function is 40–60.
    let l = lines();
    let mut rows: Vec<DiffRow> = [47, 48, 49]
        .iter()
        .map(|n: &usize| DiffRow {
            kind: RowKind::Context,
            text: l[n - 1].clone(),
        })
        .collect();
    rows.push(DiffRow {
        kind: RowKind::Del,
        text: "old 50".into(),
    });
    rows.extend([51, 52, 53].iter().map(|n: &usize| DiffRow {
        kind: RowKind::Context,
        text: l[n - 2].clone(),
    }));
    let deleting = GapHunk {
        old_start: 47,
        new_start: 47,
        rows,
        no_eof_old: false,
        no_eof_new: false,
    };
    let (_, shown) = plan_with(
        &[deleting],
        &[def(Function, "other", 150, 160)],
        Some(&[def(Function, "prune", 40, 60)]),
    );
    assert_eq!(
        shown
            .iter()
            .map(|s| (
                s.definition.name.as_str(),
                s.definition.start,
                s.definition.end,
                s.spans.clone()
            ))
            .collect::<Vec<_>>(),
        [("prune", 40, 59, vec![(40, 46), (53, 59)])]
    );
}
