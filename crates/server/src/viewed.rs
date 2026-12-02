//! A file's changed symbols as tree rows, and the reader's Viewed marks: kept in SQLite (`viewed` table), a row per
//! tick, keyed by account, PR and mark (`anvil_core::viewed::{file_mark, symbol_mark}`).

use std::collections::HashSet;

use anvil_core::diff_gaps::GapHunk;
use anvil_core::hunk_scopes::SideDefinitions;
use anvil_core::symbol_outline::{
    TOP_LEVEL_ID, changed_symbols, outline_summary, spoken_symbol, trivial_symbols,
};
use anvil_core::tree_symbol_review::{reviewed, symbol_progress};
use anvil_core::tree_symbols::{
    SymbolRow as Row, TopLevelChanges, TreeSymbolNode, row_destination, row_name, symbol_tree,
    top_level_changes, top_level_name, top_level_symbol, tree_symbol_kind,
};
use anvil_core::viewed::{file_mark, symbol_mark};
use serde::Serialize;
use sqlx::SqlitePool;

use crate::proto::anvil::v1 as pb;

/// A file's changed symbols as the Changes tree nests them (the donor's `useTreeSymbols`).
#[derive(Clone, Debug)]
pub struct FileOutline {
    pub nodes: Vec<TreeSymbolNode>,
    pub top: Option<TopLevelChanges>,
    pub summary: String,
}

/// None until the file's new side is parsed.
pub fn file_outline(hunks: &[GapHunk], definitions: SideDefinitions) -> Option<FileOutline> {
    let all = changed_symbols(hunks, definitions, None)?;
    let trivial = trivial_symbols(hunks, definitions, None, None);
    Some(FileOutline {
        nodes: symbol_tree(&all, None, &trivial),
        top: top_level_changes(hunks, definitions, None),
        summary: outline_summary(&all),
    })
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
                |t| (t.first.line, word(t.first.side), t.definition.end),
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

/// Ticks `add` and unticks `remove`, in one transaction.
pub async fn write(
    pool: &SqlitePool,
    account: &str,
    pr_url: &str,
    add: &[String],
    remove: &[String],
    at: i64,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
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
    tx.commit().await
}
