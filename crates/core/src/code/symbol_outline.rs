//! The symbols a file's changes touch (#394), for the outline above its diff: "Changes 2 functions and a class".
//! Ported from the donor's `lib/symbol-outline.ts`.
//!
//! Each changed line belongs to the innermost definition around it, on its own side: added lines to the new file's
//! tree, deleted lines to the old file's. A symbol is matched across the two sides by its path of kinds and names,
//! such as `class:Store>method:flush`, so it is
//! - added when it is only in the new file,
//! - removed when it is only in the old file,
//! - modified when it is in both and a changed line falls inside it.
//!
//! A symbol inside an added (or removed) one folds into it: an added class lists once, not once per method. Lines
//! outside every definition (imports, top-level statements) are no symbol.
//!
//! Without the old file's tree, deleted lines count towards the new file's symbol around where they were, and a
//! symbol is added only when every line of it is added.
//!
//! `reviewItems`' `movedAway` parameter (old copies of moved symbols) is the caller's: `review_items` of the symbols
//! with those left out is the same list (`outline_listing` does so with `tree_symbols::moved_away_ids`).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::code::syntax_scope::SyntaxDefinition;
use crate::diff::gaps::{GapHunk, RowKind, Side};
use crate::diff::hunk_scopes::{SideDefinitions, definition_noun};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolChange {
    Added,
    Modified,
    Removed,
}

impl SymbolChange {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Removed => "removed",
        }
    }
}

/// A line on one side of the diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LinePlace {
    pub side: Side,
    pub line: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedSymbol {
    /// The symbol's path of kinds and names, stable across revisions: what its viewed mark is kept under.
    pub id: String,
    pub change: SymbolChange,
    /// The definition, in its side's line numbers: the old file's for a removed symbol, else the new file's.
    pub definition: SyntaxDefinition,
    pub side: Side,
    /// The definitions around it on its side, outermost first.
    pub parents: Vec<SyntaxDefinition>,
    /// Its first changed line, on that line's side: the old side for a deleted line.
    pub first: LinePlace,
    pub added: i64,
    pub deleted: i64,
}

/// A line's key: `a12` for line 12 of the new file, `b7` for line 7 of the old one.
pub(crate) fn line_key(side: Side, line: i64) -> String {
    format!("{}{line}", if side == Side::After { 'a' } else { 'b' })
}

struct DefinitionId {
    id: String,
    /// Indices of the definitions around it, outermost first.
    parents: Vec<usize>,
}

/// Each definition's id, by its index: its path of `kind:name`, with `#2`, `#3`… for repeats such as overloads.
fn definition_ids(definitions: &[SyntaxDefinition]) -> Vec<DefinitionId> {
    let mut ids: Vec<Option<DefinitionId>> = (0..definitions.len()).map(|_| None).collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut sorted: Vec<usize> = (0..definitions.len()).collect();
    sorted.sort_by(|&a, &b| {
        let (a, b) = (&definitions[a], &definitions[b]);
        a.start.cmp(&b.start).then(b.end.cmp(&a.end))
    });
    for index in sorted {
        let definition = &definitions[index];
        while let Some(&top) = stack.last() {
            let t = &definitions[top];
            if t.start <= definition.start && t.end >= definition.end {
                break;
            }
            stack.pop();
        }
        let own = format!("{}:{}", definition.kind.as_str(), definition.name);
        let base = match stack.last() {
            Some(&parent) => format!(
                "{}>{own}",
                ids[parent].as_ref().map_or("", |entry| entry.id.as_str())
            ),
            None => own,
        };
        let count = seen.get(&base).copied().unwrap_or(0) + 1;
        seen.insert(base.clone(), count);
        let id = if count > 1 {
            format!("{base}#{count}")
        } else {
            base
        };
        ids[index] = Some(DefinitionId {
            id,
            parents: stack.clone(),
        });
        stack.push(index);
    }
    ids.into_iter()
        .map(|entry| entry.expect("every definition"))
        .collect()
}

/// The smallest definition holding `line`, including one that is only that line.
fn innermost(definitions: &[SyntaxDefinition], line: i64) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, definition) in definitions.iter().enumerate() {
        if definition.start <= line
            && definition.end >= line
            && best.is_none_or(|b| {
                definition.end - definition.start < definitions[b].end - definitions[b].start
            })
        {
            best = Some(index);
        }
    }
    best
}

/// Changed lines the outline leaves out, by side and line: formatting or comments the reader hides (#396). A symbol
/// whose every change is left out is not listed; its diff still shows the change, collapsed.
pub type Skip<'a> = Option<&'a dyn Fn(Side, i64) -> bool>;

pub fn changed_symbols(
    hunks: &[GapHunk],
    definitions: SideDefinitions<'_>,
    skip: Skip<'_>,
) -> Option<Vec<ChangedSymbol>> {
    collect_symbols(hunks, definitions, skip)
        .map(|symbols| symbols.into_iter().map(|(symbol, _)| symbol).collect())
}

/// Each changed symbol's own changed lines, by id, as `changed_symbols()` counts them: `a12` for added line 12 of the
/// new file, `b7` for deleted line 7 of the old one. A symbol folded into an added or removed parent gives its lines
/// to the parent. In the symbols' order.
pub fn changed_symbol_lines(
    hunks: &[GapHunk],
    definitions: SideDefinitions<'_>,
    skip: Skip<'_>,
) -> Option<Vec<(String, Vec<String>)>> {
    collect_symbols(hunks, definitions, skip).map(|symbols| {
        symbols
            .into_iter()
            .map(|(symbol, lines)| (symbol.id, lines))
            .collect()
    })
}

/// A changed line that carries no change of its own to read: blank, or only brackets and braces, with an optional `;`
/// or `,` (`}`, `});`, `},`, `{`). A class whose own changed lines are all such, between edited methods, is no review
/// stop of its own (`tree_symbol_review`).
pub fn trivial_line(text: &str) -> bool {
    static TRIVIAL_LINE: OnceLock<Regex> = OnceLock::new();
    TRIVIAL_LINE
        .get_or_init(|| Regex::new(r"^[\s{}()\[\];,]*$").unwrap())
        .is_match(text)
}

/// The symbols whose own changed lines (as `changed_symbols()` attributes them) are all trivial: blank or brackets
/// only, or `quiet` (lines the reader hides as noise). `skip` leaves lines out, as it does for the outline.
pub fn trivial_symbols(
    hunks: &[GapHunk],
    definitions: SideDefinitions<'_>,
    skip: Skip<'_>,
    quiet: Skip<'_>,
) -> HashSet<String> {
    // Each changed line's text, by the key the symbols name their lines with.
    let mut texts: HashMap<String, String> = HashMap::new();
    for hunk in hunks {
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        for row in &hunk.rows {
            if row.kind == RowKind::Add {
                texts.insert(line_key(Side::After, new_line), row.text.clone());
            } else if row.kind == RowKind::Del {
                texts.insert(line_key(Side::Before, old_line), row.text.clone());
            }
            if row.kind != RowKind::Add {
                old_line += 1;
            }
            if row.kind != RowKind::Del {
                new_line += 1;
            }
        }
    }
    let mut out = HashSet::new();
    for (symbol, lines) in collect_symbols(hunks, definitions, skip).unwrap_or_default() {
        let plain = lines.iter().all(|key| {
            let side = if key.starts_with('a') {
                Side::After
            } else {
                Side::Before
            };
            trivial_line(texts.get(key).map_or("", String::as_str))
                || quiet.is_some_and(|quiet| quiet(side, key[1..].parse().unwrap_or(0)))
        });
        if plain {
            out.insert(symbol.id);
        }
    }
    out
}

struct Entry {
    definition: SyntaxDefinition,
    side: Side,
    parents: Vec<SyntaxDefinition>,
    order: usize,
    first: LinePlace,
    added: i64,
    deleted: i64,
    lines: Vec<String>,
}

fn collect_symbols(
    hunks: &[GapHunk],
    definitions: SideDefinitions<'_>,
    skip: Skip<'_>,
) -> Option<Vec<(ChangedSymbol, Vec<String>)>> {
    let after = definitions.after?;
    let before = definitions.before;
    let after_ids = definition_ids(after);
    let before_ids = before.map(definition_ids);
    let before_by_id: HashSet<&str> = before_ids
        .iter()
        .flatten()
        .map(|entry| entry.id.as_str())
        .collect();
    let after_by_id: HashMap<&str, usize> = after_ids
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.id.as_str(), index))
        .collect();
    let mut entries: Vec<(String, Entry)> = Vec::new();
    let mut entry_index: HashMap<String, usize> = HashMap::new();
    let mut added_lines: HashSet<i64> = HashSet::new();
    let mut touch =
        |index: usize, side: Side, order: usize, at: LinePlace, added: i64, deleted: i64| {
            let line = line_key(at.side, at.line);
            let (ids, list) = match side {
                Side::After => (&after_ids, after),
                Side::Before => match (&before_ids, before) {
                    (Some(ids), Some(list)) => (ids, list),
                    _ => return,
                },
            };
            let id = ids[index].id.clone();
            if let Some(&at_entry) = entry_index.get(&id) {
                let entry = &mut entries[at_entry].1;
                entry.added += added;
                entry.deleted += deleted;
                entry.lines.push(line);
                return;
            }
            // A symbol in both files gathers its added and deleted lines under the new file's definition.
            let (definition, side, parents) = match after_by_id.get(id.as_str()) {
                Some(&own) if side == Side::Before => {
                    (&after[own], Side::After, &after_ids[own].parents)
                }
                _ => (&list[index], side, &ids[index].parents),
            };
            let list = if side == Side::After { after } else { list };
            let parents = parents.iter().map(|&p| list[p].clone()).collect();
            let definition = definition.clone();
            entry_index.insert(id.clone(), entries.len());
            entries.push((
                id,
                Entry {
                    definition,
                    side,
                    parents,
                    order,
                    first: at,
                    added,
                    deleted,
                    lines: vec![line],
                },
            ));
        };
    let mut order = 0;
    for hunk in hunks {
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        for row in &hunk.rows {
            order += 1;
            let left_out = row.kind != RowKind::Context
                && skip.is_some_and(|skip| {
                    if row.kind == RowKind::Add {
                        skip(Side::After, new_line)
                    } else {
                        skip(Side::Before, old_line)
                    }
                });
            if left_out {
                // Left out: counted as unchanged.
            } else if row.kind == RowKind::Add {
                added_lines.insert(new_line);
                if let Some(index) = innermost(after, new_line) {
                    let at = LinePlace {
                        side: Side::After,
                        line: new_line,
                    };
                    touch(index, Side::After, order, at, 1, 0);
                }
            } else if row.kind == RowKind::Del {
                let at = LinePlace {
                    side: Side::Before,
                    line: old_line,
                };
                match before {
                    Some(before) => {
                        if let Some(index) = innermost(before, old_line) {
                            touch(index, Side::Before, order, at, 0, 1);
                        }
                    }
                    None => {
                        let index = innermost(after, (new_line - 1).max(1))
                            .or_else(|| innermost(after, new_line));
                        if let Some(index) = index {
                            touch(index, Side::After, order, at, 0, 1);
                        }
                    }
                }
            }
            if row.kind != RowKind::Add {
                old_line += 1;
            }
            if row.kind != RowKind::Del {
                new_line += 1;
            }
        }
    }
    struct Collected {
        symbol: ChangedSymbol,
        order: usize,
        lines: Vec<String>,
    }
    let mut symbols: Vec<Collected> = Vec::new();
    for (id, entry) in entries {
        let change = if entry.side == Side::Before {
            SymbolChange::Removed
        } else if before_ids.is_some() {
            if before_by_id.contains(id.as_str()) {
                SymbolChange::Modified
            } else {
                SymbolChange::Added
            }
        } else {
            let whole = (entry.definition.start..=entry.definition.end)
                .all(|line| added_lines.contains(&line));
            if whole {
                SymbolChange::Added
            } else {
                SymbolChange::Modified
            }
        };
        symbols.push(Collected {
            symbol: ChangedSymbol {
                id,
                change,
                definition: entry.definition,
                side: entry.side,
                parents: entry.parents,
                first: entry.first,
                added: entry.added,
                deleted: entry.deleted,
            },
            order: entry.order,
            lines: entry.lines,
        });
    }
    // A symbol inside an added or removed one is part of it.
    let by_id: HashMap<String, usize> = symbols
        .iter()
        .enumerate()
        .map(|(index, s)| (s.symbol.id.clone(), index))
        .collect();
    let mut keep = vec![true; symbols.len()];
    for index in 0..symbols.len() {
        let change = symbols[index].symbol.change;
        if change == SymbolChange::Modified {
            continue;
        }
        let parts: Vec<&str> = symbols[index].symbol.id.split('>').collect();
        // Into the outermost ancestor of the same change, which folds into nothing itself: a nearer one may already be
        // folded away, and what it took would be lost with it.
        let ancestor = (1..parts.len()).find_map(|depth| {
            by_id
                .get(&parts[..depth].join(">"))
                .copied()
                .filter(|&a| symbols[a].symbol.change == change)
        });
        if let Some(a) = ancestor {
            let (added, deleted, order, first) = {
                let s = &symbols[index];
                (s.symbol.added, s.symbol.deleted, s.order, s.symbol.first)
            };
            let lines = std::mem::take(&mut symbols[index].lines);
            let target = &mut symbols[a];
            target.symbol.added += added;
            target.symbol.deleted += deleted;
            target.lines.extend(lines);
            if order < target.order {
                target.order = order;
                target.symbol.first = first;
            }
            keep[index] = false;
        }
    }
    let mut folded: Vec<Collected> = symbols
        .into_iter()
        .zip(keep)
        .filter_map(|(s, keep)| keep.then_some(s))
        .collect();
    folded.sort_by_key(|s| s.order);
    Some(folded.into_iter().map(|s| (s.symbol, s.lines)).collect())
}

/// The id of a file's top-level changes (imports, statements outside every definition) when they take part in review
/// like a symbol: their Viewed tick is kept under it beside the symbols'. Real ids are `kind:name` paths, so `@` can
/// never start one.
pub const TOP_LEVEL_ID: &str = "@top";
pub fn is_top_level(symbol: &ChangedSymbol) -> bool {
    symbol.id == TOP_LEVEL_ID
}
/// A container's own changed lines, as one review item under it (`containerId>@body`): a class's changed field or
/// decorator, beside its changed methods. A container is never a review item itself; it rolls up from what is under
/// it (`tree_symbol_review`). `@` can never start a real `kind:name` part.
pub const BODY_PART: &str = "@body";
pub fn body_id(container_id: &str) -> String {
    format!("{container_id}>{BODY_PART}")
}
pub fn is_body(symbol: &ChangedSymbol) -> bool {
    is_body_id(&symbol.id)
}
pub(crate) fn is_body_id(id: &str) -> bool {
    id.ends_with(&format!(">{BODY_PART}"))
}
/// The container a body item's id belongs to.
pub fn body_owner(id: &str) -> &str {
    &id[..id.len().saturating_sub(BODY_PART.len() + 1)]
}
/// An entry of the outline that is no definition of its own: the file's top level, or a container's body.
pub fn is_pseudo(symbol: &ChangedSymbol) -> bool {
    is_top_level(symbol) || is_body(symbol)
}

/// A container's own changed lines as its Body item: going to it lands on the first of them.
pub fn body_symbol(container: &ChangedSymbol) -> ChangedSymbol {
    let line = container.first.line;
    let name = "Body".to_string();
    let mut parents = container.parents.clone();
    parents.push(container.definition.clone());
    ChangedSymbol {
        id: body_id(&container.id),
        definition: SyntaxDefinition {
            kind: container.definition.kind,
            name: name.clone(),
            label: name,
            crumb: format!("{} · body", container.definition.name),
            crumb_keyword: None,
            start: line,
            end: line,
            signature_end: line,
        },
        side: container.first.side,
        parents,
        ..container.clone()
    }
}

/// The symbols with a change that shows: from `all` (`changed_symbols()` with every line), those that `shown` (the
/// same with quiet lines left out) lists, or lists something under. Added, modified and removed, and what folds into
/// what, come from `all`: leaving a hidden comment out of an added class must not make it modified and unfold it.
pub fn visible_symbols(all: &[ChangedSymbol], shown: &[ChangedSymbol]) -> HashSet<String> {
    let ids: HashSet<&str> = shown.iter().map(|s| s.id.as_str()).collect();
    all.iter()
        .filter(|symbol| {
            let prefix = format!("{}>", symbol.id);
            ids.contains(symbol.id.as_str()) || shown.iter().any(|o| o.id.starts_with(&prefix))
        })
        .map(|symbol| symbol.id.clone())
        .collect()
}

/// The outline's review items from its changed symbols: a container (a symbol with changed symbols listed under it)
/// is no item; its own lines are its Body item in its place, unless they are trivial (`trivial`, from
/// `trivial_symbols`), when they are nothing to read. Leaves stay as they are.
pub fn review_items(all: &[ChangedSymbol], trivial: &HashSet<String>) -> Vec<ChangedSymbol> {
    all.iter()
        .flat_map(|symbol| {
            let prefix = format!("{}>", symbol.id);
            let container = all.iter().any(|other| other.id.starts_with(&prefix));
            if !container {
                Some(symbol.clone())
            } else if trivial.contains(&symbol.id) {
                None
            } else {
                Some(body_symbol(symbol))
            }
        })
        .collect()
}

fn plural(noun: &str, n: usize) -> String {
    if n == 1 {
        return noun.to_string();
    }
    match noun {
        "class" => "classes".into(),
        "property" => "properties".into(),
        "entry" => "entries".into(),
        _ => format!("{noun}s"),
    }
}

/// What a file's changes touch, in words: "Changes 3 functions", "Changes 2 functions and 1 class", "Adds 1 test".
/// Kinds are counted in the order they first appear.
pub fn outline_summary(all: &[ChangedSymbol]) -> String {
    // The top-level and body entries are no function or class: the summary names the definitions only.
    let symbols: Vec<&ChangedSymbol> = all.iter().filter(|s| !is_pseudo(s)).collect();
    if symbols.is_empty() {
        return "No functions or classes changed".into();
    }
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for symbol in &symbols {
        let noun = definition_noun(symbol.definition.kind);
        match counts.iter_mut().find(|(n, _)| *n == noun) {
            Some((_, count)) => *count += 1,
            None => counts.push((noun, 1)),
        }
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|(noun, n)| format!("{n} {}", plural(noun, *n)))
        .collect();
    let list = match parts.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => parts[0].clone(),
    };
    let changes: HashSet<SymbolChange> = symbols.iter().map(|s| s.change).collect();
    let verb = if changes.len() > 1 {
        "Changes"
    } else if changes.contains(&SymbolChange::Added) {
        "Adds"
    } else if changes.contains(&SymbolChange::Removed) {
        "Removes"
    } else {
        "Changes"
    };
    format!("{verb} {list}")
}

/// A symbol in words, for its button's accessible name: "function merge, added".
pub fn spoken_symbol(symbol: &ChangedSymbol) -> String {
    format!(
        "{} {}, {}",
        definition_noun(symbol.definition.kind),
        symbol.definition.name,
        symbol.change.as_str()
    )
}
