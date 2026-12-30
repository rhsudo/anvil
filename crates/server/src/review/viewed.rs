//! A file's changed symbols as tree rows, and the reader's Viewed marks: kept in SQLite (`viewed` table), a row per
//! tick, keyed by account, PR and mark (`anvil_core::diff::viewed::{file_mark, symbol_mark}`).

use std::collections::HashSet;

use anvil_core::code::moved_marks::MoveMark;
use anvil_core::code::outline_listing::{OutlineOptions, outline_listing};
use anvil_core::code::semantic_noise::{NoiseBlock, NoiseKind, noise_label};
use anvil_core::code::symbol_outline::{
    ChangedSymbol, TOP_LEVEL_ID, changed_symbols, is_pseudo, outline_summary, spoken_symbol,
    trivial_symbols,
};
use anvil_core::code::tree_symbol_review::{reviewed, symbol_progress};
use anvil_core::code::tree_symbols::{
    SymbolRow as Row, TopLevelChanges, TreeSymbolNode, row_destination, row_name, symbol_tree,
    top_level_changes, top_level_name, top_level_symbol, tree_symbol_kind,
};
use anvil_core::diff::gaps::{GapHunk, Side};
use anvil_core::diff::hunk_scopes::SideDefinitions;
use anvil_core::diff::viewed::{file_mark, symbol_mark};
use serde::Serialize;
use sqlx::SqlitePool;

use crate::proto::anvil::v1 as pb;
use crate::review::since::{self, Reading};

/// A file's changed symbols as the Changes tree nests them (the donor's `useTreeSymbols`).
#[derive(Clone, Debug)]
pub struct FileOutline {
    pub nodes: Vec<TreeSymbolNode>,
    pub top: Option<TopLevelChanges>,
    pub summary: String,
}

/// None until the file's new side is parsed.
/// `marks`: the file's moves, once the PR's are matched. `hidden`: its quiet blocks the reader hides; a symbol whose
/// every change is one reads as quiet (the donor's `useTreeSymbols`).
pub fn file_outline(
    hunks: &[GapHunk],
    definitions: SideDefinitions,
    marks: &[MoveMark],
    hidden: &[NoiseBlock],
) -> Option<FileOutline> {
    // Keyed by (new side?, line): `Side` is not hashable.
    let quiet: HashSet<(bool, i64)> = hidden
        .iter()
        .flat_map(|b| {
            let old = (0..b.old_count).map(move |i| (false, b.old_start + i));
            old.chain((0..b.new_count).map(move |i| (true, b.new_start + i)))
        })
        .collect();
    let is_quiet = |side: Side, line: i64| quiet.contains(&(side == Side::After, line));
    let skip: Option<&dyn Fn(Side, i64) -> bool> = (!quiet.is_empty()).then_some(&is_quiet);
    let all = changed_symbols(hunks, definitions, None)?;
    let shown = skip.and_then(|_| changed_symbols(hunks, definitions, skip));
    // What the quiet blocks inside a symbol are, on its side: "Formatting only", "Comments only".
    let label = |symbol: &ChangedSymbol| {
        let (start, end) = (symbol.definition.start, symbol.definition.end);
        let kinds: Vec<NoiseKind> = hidden
            .iter()
            .filter(|b| {
                let (from, count) = match symbol.side {
                    Side::After => (b.new_start, b.new_count),
                    Side::Before => (b.old_start, b.old_count),
                };
                from <= end && from + count.max(1) > start
            })
            .map(|b| b.kind)
            .collect();
        noise_label(kinds)
    };
    let trivial = trivial_symbols(hunks, definitions, None, skip);
    Some(FileOutline {
        nodes: symbol_tree(&all, shown.as_deref(), marks, Some(&label), &trivial),
        top: top_level_changes(hunks, definitions, skip),
        summary: summary(hunks, definitions, marks, &quiet, all.len()),
    })
}

/// The outline's summary, of the entries it lists (the donor's `DiffOutline`): symbols whose every change is hidden as
/// quiet are left out and counted.
fn summary(
    hunks: &[GapHunk],
    definitions: SideDefinitions,
    marks: &[MoveMark],
    quiet: &HashSet<(bool, i64)>,
    changed: usize,
) -> String {
    let keys: HashSet<String> = quiet
        .iter()
        .map(|&(after, line)| format!("{}{line}", if after { 'a' } else { 'b' }))
        .collect();
    let options = OutlineOptions {
        quiet_lines: (!keys.is_empty()).then_some(&keys),
        marks,
        ..Default::default()
    };
    let Some(listed) = outline_listing(Some(hunks), definitions, options) else {
        return String::new();
    };
    let hidden = changed.saturating_sub(listed.own.len());
    if hidden == 0 {
        return outline_summary(&listed.symbols);
    }
    let note = format!(
        "{hidden} {} with quiet changes only",
        if hidden == 1 { "symbol" } else { "symbols" }
    );
    if listed.symbols.iter().all(is_pseudo) {
        return format!("No functions or classes changed beyond quiet changes · {note}");
    }
    format!("{} · {note}", outline_summary(&listed.symbols))
}

/// A serde enum's wire word (`added`, `method`, `after`…).
fn word(value: impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The outline's rows, depth first, the top-level changes first.
pub fn symbol_rows(outline: &FileOutline) -> Vec<pb::SymbolRow> {
    let line = |n: i64| u32::try_from(n).unwrap_or(0);
    let mut rows = Vec::new();
    if let Some(top) = &outline.top {
        let symbol = top_level_symbol(top);
        rows.push(pb::SymbolRow {
            id: TOP_LEVEL_ID.into(),
            name: top_level_name(top).into(),
            kind: "top".into(),
            change: word(symbol.change),
            line: line(top.first.line),
            side: word(top.first.side),
            end: line(top.first.line),
            item: !top.quiet,
            added: top.added as i32,
            deleted: top.deleted as i32,
            spoken: top_level_name(top).into(),
            ..Default::default()
        });
    }
    fn walk(nodes: &[TreeSymbolNode], depth: u32, rows: &mut Vec<pb::SymbolRow>) {
        let line = |n: i64| u32::try_from(n).unwrap_or(0);
        for node in nodes {
            // Where the row goes: its first change, and a context row's definition on that change's side (an old-side
            // container around a removed symbol has old line numbers).
            let target = row_destination(Row::Node(node));
            let (at, side, end) = target.as_ref().map_or(
                (
                    node.definition.start,
                    "after".to_owned(),
                    node.definition.end,
                ),
                |t| {
                    // A symbol still in the new file whose first change is a deleted line: its new definition, as the
                    // page marks only new lines.
                    if t.first.side == Side::Before && t.side == Side::After {
                        (t.definition.start, "after".to_owned(), t.definition.end)
                    } else {
                        (t.first.line, word(t.first.side), t.definition.end)
                    }
                },
            );
            let body = node.id.ends_with(">@body");
            rows.push(pb::SymbolRow {
                id: node.id.clone(),
                name: row_name(node, nodes),
                kind: if body {
                    "body".into()
                } else {
                    word(tree_symbol_kind(node.definition.kind))
                },
                change: word(node.change),
                depth,
                line: line(at),
                side,
                end: line(end),
                item: reviewed(node),
                added: node.added as i32,
                deleted: node.deleted as i32,
                spoken: node
                    .symbol
                    .as_ref()
                    .map_or_else(|| row_name(node, nodes), spoken_symbol),
                quiet: node.quiet.clone().unwrap_or_default(),
                moved: node.moved.clone().unwrap_or_default(),
                move_away: node.move_away.is_some(),
                move_into: node.move_into.is_some(),
                // The old copy jumps to the new one.
                move_path: node
                    .move_away
                    .as_ref()
                    .map(|m| m.other.diff_path.clone())
                    .unwrap_or_default(),
                move_side: node
                    .move_away
                    .as_ref()
                    .map(|m| word(m.other.side))
                    .unwrap_or_default(),
                move_line: node.move_away.as_ref().map_or(0, |m| line(m.other.start)),
                ..Default::default()
            });
            walk(&node.children, depth + 1, rows);
        }
    }
    walk(&outline.nodes, 0, &mut rows);
    rows
}

/// The symbols of a file ticked under its content key.
pub fn symbol_ids(marks: &HashSet<String>, key: &str) -> Vec<String> {
    marks
        .iter()
        .filter_map(|m| m.strip_prefix("symbol:"))
        .filter_map(|m| serde_json::from_str::<(String, String)>(m).ok())
        .filter(|(k, _)| k == key)
        .map(|(_, id)| id)
        .collect()
}

/// What the reader has marked in one file, and how far its review items are.
pub fn viewed_state(
    path: &str,
    key: &str,
    outline: Option<&FileOutline>,
    marks: &HashSet<String>,
) -> pb::ViewedState {
    let viewed = marks.contains(&file_mark(key));
    let ids = symbol_ids(marks, key);
    let progress = outline.map(|o| {
        symbol_progress(
            &o.nodes,
            &|id| marks.contains(&symbol_mark(key, id)),
            viewed,
            o.top.as_ref(),
        )
    });
    pb::ViewedState {
        path: path.into(),
        viewed,
        ids,
        done: progress.map_or(0, |p| p.viewed as u32),
        total: progress.map_or(0, |p| p.total as u32),
        ..Default::default()
    }
}

/// The PR's marks for the account.
pub async fn marks(
    pool: &SqlitePool,
    account: &str,
    pr_url: &str,
) -> Result<HashSet<String>, sqlx::Error> {
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT key FROM viewed WHERE account = ? AND pr_url = ?")
            .bind(account)
            .bind(pr_url)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Ticks `add` and unticks `remove`, and keeps what was read of the files ticked whole, in one transaction.
pub(crate) async fn write(
    pool: &SqlitePool,
    account: &str,
    pr_url: &str,
    add: &[String],
    remove: &[String],
    reading: &Reading,
    at: i64,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::begin(pool).await?;
    for key in add {
        sqlx::query(
            "INSERT OR IGNORE INTO viewed (account, pr_url, key, viewed_at) VALUES (?, ?, ?, ?)",
        )
        .bind(account)
        .bind(pr_url)
        .bind(key)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    for key in remove {
        sqlx::query("DELETE FROM viewed WHERE account = ? AND pr_url = ? AND key = ?")
            .bind(account)
            .bind(pr_url)
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    let unmarked: Vec<&str> = remove
        .iter()
        .filter_map(|m| m.strip_prefix("file:"))
        .collect();
    since::write(&mut tx, account, pr_url, reading, &unmarked).await?;
    tx.commit().await
}
