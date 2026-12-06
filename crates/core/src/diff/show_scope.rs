//! Ported from the donor's `lib/show-scope.ts`: context that follows the code's structure. A hunk normally shows a
//! fixed number of context lines; when the definition around it (function, method, class, impl, test…) is short
//! enough, it shows whole instead.
//!
//! The rule, for each changed hunk:
//! - Take the innermost definition around it (the hunk's breadcrumb, `hunk_scopes`).
//! - Reveal the whole definition when that costs at most `SCOPE_CONTEXT_BUDGET` lines above the hunks of it that
//!   show, and at most as many below them. Otherwise the hunk keeps its context and "Show whole function".
//! - Two hunks of one definition that both fit join into one view of it when the lines between them are
//!   `SCOPE_JOIN_LINES` or fewer; a longer stretch between them keeps its gap bar.
//! - Then the next definition out, and the next, while each still fits. Walking out stops at the first definition
//!   that does not fit, so a scope is never shown around a level that was not.
//!
//! Costs are measured from what the diff shows before anything is revealed, so the plan does not change as the
//! reader reveals lines.
//!
//! Not ported here: opaque gaps (an Explanation topic's left-out changes) → G7; `scopePlanSignature` and
//! `nextScopePlan`, which only re-plan focused sections → G7. Changes adopts its first plan, as the donor's does.

use serde::Serialize;

use crate::code::syntax_scope::SyntaxDefinition;
use crate::diff::gaps::{DiffGap, GapPart, RowKind, hidden_between, shown_lines};
use crate::diff::hunk_scopes::{SideDefinitions, hunk_scopes};

pub const SCOPE_CONTEXT_BUDGET: i64 = 10;
pub const SCOPE_JOIN_LINES: i64 = 2 * SCOPE_CONTEXT_BUDGET;

/// A definition shown whole by the rule, in new line numbers, with the hidden spans that show it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShownScope {
    /// `start-end`, the same in every plan of one file revision.
    pub key: String,
    pub definition: SyntaxDefinition,
    /// New lines to reveal, each with some still hidden.
    pub spans: Vec<(i64, i64)>,
}

#[derive(Clone, Copy)]
struct Span {
    top: i64,
    bottom: i64,
}

/// First and last new lines a hunk shows; `bottom < top` for a hunk without new lines.
fn span_of(hunk: &crate::diff::gaps::GapHunk) -> Span {
    let shown = hunk.rows.iter().filter(|r| r.kind != RowKind::Del).count() as i64;
    Span {
        top: hunk.new_start,
        bottom: hunk.new_start + shown - 1,
    }
}

/// The definitions to show whole in a file's diff. `parts` are its hunks and gaps before any reveal, `definitions`
/// both sides' (the old side's for hunks that only delete), as `hunk_scopes` reads them.
pub fn show_scope_plan(
    parts: &[GapPart],
    gaps: Option<&[DiffGap]>,
    definitions: SideDefinitions,
    budget: i64,
    join: i64,
) -> Vec<ShownScope> {
    let Some(gaps) = gaps.filter(|_| definitions.after.is_some()) else {
        return Vec::new();
    };
    let scopes = hunk_scopes(parts, Some(gaps), definitions, &shown_lines(parts).after);
    let chains: Vec<Vec<SyntaxDefinition>> = scopes
        .iter()
        .map(|(_, s)| {
            s.chain
                .iter()
                .filter(|c| !c.provisional)
                .map(|c| c.definition.clone())
                .collect()
        })
        .collect();
    // Every changed hunk, including those outside every definition, bounds what a definition's hunks are.
    let changed: Vec<Span> = parts
        .iter()
        .filter_map(|p| match p {
            GapPart::Hunk { hunk, .. } if hunk.rows.iter().any(|r| r.kind != RowKind::Context) => {
                Some(span_of(hunk))
            }
            _ => None,
        })
        .collect();
    let fits = |d: &SyntaxDefinition| -> Option<Vec<Span>> {
        let mut inside: Vec<Span> = changed
            .iter()
            .copied()
            .filter(|h| h.top <= d.end && h.top.max(h.bottom) >= d.start)
            .collect();
        if inside.is_empty() {
            return None;
        }
        let top = inside.iter().map(|h| h.top).min()?;
        let bottom = inside.iter().map(|h| h.bottom).max()?;
        if top - d.start > budget || d.end - bottom > budget {
            return None;
        }
        inside.sort_by_key(|h| h.top);
        Some(inside)
    };
    // By key, first chosen first, as the donor's Map keeps them.
    let mut chosen: Vec<(String, SyntaxDefinition, Vec<Span>)> = Vec::new();
    for chain in &chains {
        let mut best = None;
        for d in chain.iter().rev() {
            let Some(inside) = fits(d) else { break };
            best = Some((d.clone(), inside));
        }
        if let Some((d, inside)) = best {
            let key = format!("{}-{}", d.start, d.end);
            match chosen.iter_mut().find(|(k, _, _)| *k == key) {
                Some(entry) => *entry = (key, d, inside),
                None => chosen.push((key, d, inside)),
            }
        }
    }
    // A definition inside another shown one adds nothing.
    let mut outer: Vec<&(String, SyntaxDefinition, Vec<Span>)> = chosen
        .iter()
        .filter(|(k, d, _)| {
            !chosen.iter().any(|(ok, o, _)| {
                ok != k
                    && o.start <= d.start
                    && o.end >= d.end
                    && (o.start < d.start || o.end > d.end)
            })
        })
        .collect();
    outer.sort_by_key(|(_, d, _)| d.start);
    let mut plan = Vec::new();
    for (key, d, inside) in outer {
        let mut spans = Vec::new();
        let mut add = |start: i64, end: i64| {
            if start <= end && hidden_between(parts, start, end) {
                spans.push((start, end));
            }
        };
        add(d.start, inside[0].top - 1);
        for pair in inside.windows(2) {
            let start = pair[0].bottom.max(pair[0].top - 1) + 1;
            let end = pair[1].top - 1;
            if end - start < join {
                add(start, end);
            }
        }
        add(
            inside.iter().map(|h| h.bottom).max().unwrap_or(0) + 1,
            d.end,
        );
        if !spans.is_empty() {
            plan.push(ShownScope {
                key: key.clone(),
                definition: d.clone(),
                spans,
            });
        }
    }
    plan
}

/// A shown definition as its gutter rail: its lines and its signature's, in new numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeRail {
    pub start: i64,
    pub end: i64,
    pub signature_end: i64,
}
