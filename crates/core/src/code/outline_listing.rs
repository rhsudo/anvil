//! What a file's outline lists, and each entry's changed lines. Ported from the donor's `lib/outline-listing.ts`.

use std::collections::HashSet;

use serde::Serialize;

use crate::code::moved_marks::MoveMark;
use crate::code::symbol_outline::{
    ChangedSymbol, body_owner, changed_symbol_lines, changed_symbols, is_body, line_key,
    review_items, trivial_symbols, visible_symbols,
};
use crate::code::tree_symbols::{
    TopLevelChanges, moved_away_ids, top_level_changes, top_level_symbol,
};
use crate::diff::gaps::{GapHunk, Side};
use crate::diff::hunk_scopes::SideDefinitions;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineListing {
    /// The changed symbols with a change that shows.
    pub own: Vec<ChangedSymbol>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<TopLevelChanges>,
    /// The outline's entries: the top level first, if any, then the review items.
    pub symbols: Vec<ChangedSymbol>,
    /// Each entry's changed lines (`a12`, `b7`), the quiet ones left out, by id in the symbols' order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<(String, Vec<String>)>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OutlineOptions<'a> {
    /// The old side is still being parsed: the outline waits for it.
    pub before_parsing: bool,
    /// Changed lines the reader hides as noise (#396), as `a12` and `b7`.
    pub quiet_lines: Option<&'a HashSet<String>>,
    /// The file's moves (#398).
    pub marks: &'a [MoveMark],
}

/// The symbols a file's hunks change (#394), as its outline lists them, once the file is parsed. While the old side is
/// being parsed (`before_parsing`) the outline waits for it, so its removed symbols are not first listed as modified
/// ones; an old side that never parses (a failed read, a language that is off) leaves only the new side's tree. The
/// file's top-level changes (imports, statements outside every definition) lead the list as one more entry, under
/// TOP_LEVEL_ID, so they are ticked, counted and gone to like a symbol, here and in the Changes tree alike.
pub fn outline_listing(
    hunks: Option<&[GapHunk]>,
    definitions: SideDefinitions<'_>,
    options: OutlineOptions<'_>,
) -> Option<OutlineListing> {
    let hunks = hunks?;
    if definitions.after.is_none() || options.before_parsing {
        return None;
    }
    let quiet_lines = options.quiet_lines;
    let skip_fn =
        |side: Side, line: i64| quiet_lines.is_some_and(|q| q.contains(&line_key(side, line)));
    let skip: Option<&dyn Fn(Side, i64) -> bool> = quiet_lines.map(|_| &skip_fn as _);
    let top = top_level_changes(hunks, definitions, skip);
    // The same symbols as the Changes tree lists: their kinds and folding from every line, the quiet lines only
    // deciding which show; else a hidden comment could unfold an added class here alone.
    let all = changed_symbols(hunks, definitions, None).unwrap_or_default();
    let visible = match skip {
        Some(_) => visible_symbols(
            &all,
            &changed_symbols(hunks, definitions, skip).unwrap_or_default(),
        ),
        None => visible_symbols(&all, &all),
    };
    let own: Vec<ChangedSymbol> = all
        .into_iter()
        .filter(|symbol| visible.contains(&symbol.id))
        .collect();
    // The review items, as the Changes tree has them: a container is none; its own lines, unless trivial (a brace or a
    // blank line between its changed methods, or quiet), are its Body item.
    // A moved symbol is one item, its new copy: the old copy here is none (`tree_symbols::moved_away_ids`). The donor
    // passed them to `reviewItems` as `movedAway`; leaving them out of its symbols first is the same.
    let moved_away = moved_away_ids(&own, options.marks);
    let unmoved: Vec<ChangedSymbol> = own
        .iter()
        .filter(|symbol| !moved_away.contains(&symbol.id))
        .cloned()
        .collect();
    let items = review_items(&unmoved, &trivial_symbols(hunks, definitions, None, skip));
    let mut lines = changed_symbol_lines(hunks, definitions, None);
    if let Some(lines) = &mut lines {
        // The lines a scroll must show: the quiet ones are hidden.
        if let Some(quiet) = quiet_lines {
            for (_, keys) in lines.iter_mut() {
                keys.retain(|key| !quiet.contains(key));
            }
        }
        // A body's lines are its container's own.
        for item in items.iter().filter(|item| is_body(item)) {
            let owner = body_owner(&item.id);
            let owned = lines
                .iter()
                .find(|(id, _)| id == owner)
                .map(|(_, keys)| keys.clone())
                .unwrap_or_default();
            match lines.iter_mut().find(|(id, _)| *id == item.id) {
                Some((_, keys)) => *keys = owned,
                None => lines.push((item.id.clone(), owned)),
            }
        }
    }
    let symbols = match &top {
        Some(top) => std::iter::once(top_level_symbol(top))
            .chain(items)
            .collect(),
        None => items,
    };
    Some(OutlineListing {
        own,
        top,
        symbols,
        lines,
    })
}
