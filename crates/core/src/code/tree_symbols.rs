//! The changed symbols of a file as rows of the Changes file tree: folder › file › class › method. Ported from the
//! donor's `lib/tree-symbols.ts`. The rows come from the outline's own `changed_symbols()` (`symbol_outline`), so the
//! tree and the outline above the diff name the same symbols under the same ids, and a Viewed tick in one shows in
//! the other.
//!
//! The outline is a flat list; the tree nests it. A parent that holds changed symbols but is not changed itself is a
//! context row, so the reader can drill down to the method that changed. Changed lines outside every definition
//! (imports, top-level statements) make a first row, so a file's rows add up to its changes.
//!
//! A moved symbol (#398, `moved_marks`) is one review item, its new copy: its row says where it moved from or to
//! (`moved`), and its old copy (`move_away`) is no item. `symbolTree`'s optional parameters are `symbol_tree`'s
//! `Option`s and slices: no moves, and the default quiet label, "Quiet changes".

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::code::moved_marks::MoveMark;
use crate::code::symbol_outline::{
    ChangedSymbol, LinePlace, Skip, SymbolChange, TOP_LEVEL_ID, body_symbol, is_body_id, line_key,
    visible_symbols,
};
use crate::code::syntax_scope::{DefinitionKind, SyntaxDefinition, SyntaxLanguage};
use crate::diff::gaps::{GapHunk, RowKind, Side};
use crate::diff::hunk_scopes::SideDefinitions;

/// The languages whose tags queries name definitions: JSON and YAML have none.
pub fn tree_symbol_language(language: Option<SyntaxLanguage>) -> bool {
    use SyntaxLanguage::*;
    matches!(
        language,
        Some(Typescript | Tsx | Javascript | Python | Go | Rust | Java | Csharp)
    )
}

/// What a symbol row's icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TreeSymbolKind {
    Function,
    Method,
    Class,
    Interface,
    Type,
    Enum,
    Variable,
    Module,
}

pub fn tree_symbol_kind(kind: DefinitionKind) -> TreeSymbolKind {
    use DefinitionKind as D;
    match kind {
        D::Function | D::Test | D::Macro => TreeSymbolKind::Function,
        D::Method => TreeSymbolKind::Method,
        D::Class | D::Struct | D::Impl => TreeSymbolKind::Class,
        D::Interface | D::Trait => TreeSymbolKind::Interface,
        D::Type => TreeSymbolKind::Type,
        D::Enum => TreeSymbolKind::Enum,
        D::Property | D::Key => TreeSymbolKind::Variable,
        D::Module => TreeSymbolKind::Module,
    }
}

/// A row's change: the symbol's, or `context` for a parent around changed symbols that is not changed itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TreeChange {
    Added,
    Modified,
    Removed,
    Context,
}

impl From<SymbolChange> for TreeChange {
    fn from(change: SymbolChange) -> Self {
        match change {
            SymbolChange::Added => Self::Added,
            SymbolChange::Modified => Self::Modified,
            SymbolChange::Removed => Self::Removed,
        }
    }
}

/// What a quiet symbol's `quiet` says (the donor's default `quietLabel`).
pub const QUIET_LABEL: &str = "Quiet changes";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeSymbolNode {
    /// The symbol's id (`class:Store>method:flush`): what its Viewed tick is kept under.
    pub id: String,
    pub definition: SyntaxDefinition,
    pub change: TreeChange,
    /// The outline's symbol; none for a context row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<ChangedSymbol>,
    /// Changed lines that are this symbol's own, not a nested changed symbol's: 0 for a context row.
    pub added: i64,
    pub deleted: i64,
    /// Every change of the symbol is quiet, formatting or comments the reader hides (#396). None for a symbol with a
    /// change that shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quiet: Option<String>,
    /// Where the symbol moved from or to (#398), in words for its tooltip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<String>,
    /// The old copy of a symbol that moved (or was renamed) and is reviewed at its new copy (`move_into` there): no
    /// item of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_away: Option<MoveMark>,
    /// The new copy of a moved or renamed symbol: one item for the move.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_into: Option<MoveMark>,
    /// Its own changed lines are all trivial (blank, brackets, quiet; `trivial_symbols`): with a changed symbol under
    /// it, it is a context row for review (`tree_symbol_review`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trivial: bool,
    pub children: Vec<TreeSymbolNode>,
}

/// The outline's symbols as a tree. `all` is `changed_symbols()` without the quiet lines left out, so every changed
/// symbol has a row; `shown` (default `all`) is the outline's own list, with them left out: a symbol in `all` but not
/// in `shown` has only quiet changes. `moves` are the file's move marks; `quiet_label` says what a quiet symbol's
/// changes are, in the words of a quiet file's label (default `QUIET_LABEL`). `trivial` are the symbols whose own
/// changed lines are all trivial (`trivial_symbols`). Siblings keep the outline's order, which is the diff's.
pub fn symbol_tree(
    all: &[ChangedSymbol],
    shown: Option<&[ChangedSymbol]>,
    moves: &[MoveMark],
    quiet_label: Option<&dyn Fn(&ChangedSymbol) -> String>,
    trivial: &HashSet<String>,
) -> Vec<TreeSymbolNode> {
    // Quiet: no change of it shows, in it or under it (`visible_symbols`), as the outline counts it.
    let shown_ids = visible_symbols(all, shown.unwrap_or(all));
    // An arena: each node's children by index, then built into the tree.
    let mut arena: Vec<(TreeSymbolNode, Vec<usize>)> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut nodes: HashMap<String, usize> = HashMap::new();
    for symbol in all {
        // An id is one `kind:name` part per definition around it. A name with `>` in it (an operator) splits wrongly:
        // the symbol then lists at the top, rather than under parents that would be guessed.
        let parts: Vec<&str> = symbol.id.split('>').collect();
        let nested = parts.len() == symbol.parents.len() + 1;
        let mut parent: Option<usize> = None;
        if nested {
            for depth in 0..symbol.parents.len() {
                let id = parts[..=depth].join(">");
                let node = match nodes.get(&id) {
                    Some(&node) => node,
                    None => {
                        let node = arena.len();
                        arena.push((
                            TreeSymbolNode {
                                id: id.clone(),
                                definition: symbol.parents[depth].clone(),
                                change: TreeChange::Context,
                                symbol: None,
                                added: 0,
                                deleted: 0,
                                quiet: None,
                                moved: None,
                                move_away: None,
                                move_into: None,
                                trivial: false,
                                children: Vec::new(),
                            },
                            Vec::new(),
                        ));
                        nodes.insert(id, node);
                        match parent {
                            Some(p) => arena[p].1.push(node),
                            None => roots.push(node),
                        }
                        node
                    }
                };
                parent = Some(node);
            }
        }
        let mark = moves.iter().find(|mark| {
            mark.block.is_none()
                && mark.side == symbol.side
                && mark.start == symbol.definition.start
                && mark.name == symbol.definition.name
        });
        let own = TreeSymbolNode {
            id: symbol.id.clone(),
            definition: symbol.definition.clone(),
            change: symbol.change.into(),
            symbol: Some(symbol.clone()),
            added: symbol.added,
            deleted: symbol.deleted,
            quiet: (!shown_ids.contains(&symbol.id)).then(|| match quiet_label {
                Some(label) => label(symbol),
                None => QUIET_LABEL.to_string(),
            }),
            moved: mark.map(move_words),
            move_away: mark.filter(|m| m.side == Side::Before).cloned(),
            move_into: mark.filter(|m| m.side == Side::After).cloned(),
            trivial: trivial.contains(&symbol.id),
            children: Vec::new(),
        };
        match nodes.get(&symbol.id) {
            // A parent listed as context for a child that changed first, and changed further down itself.
            Some(&known) => arena[known].0 = own,
            None => {
                let node = arena.len();
                arena.push((own, Vec::new()));
                nodes.insert(symbol.id.clone(), node);
                match parent.filter(|_| nested) {
                    Some(p) => arena[p].1.push(node),
                    None => roots.push(node),
                }
            }
        }
    }
    fn build(arena: &[(TreeSymbolNode, Vec<usize>)], index: usize) -> TreeSymbolNode {
        let (node, children) = &arena[index];
        TreeSymbolNode {
            children: children.iter().map(|&c| build(arena, c)).collect(),
            ..node.clone()
        }
    }
    let mut roots: Vec<TreeSymbolNode> = roots.iter().map(|&r| build(&arena, r)).collect();
    // A container (a symbol with a changed symbol under it) is no review item of its own: its own changed lines,
    // unless trivial, are a Body row first under it, as the file's top level is first under the file
    // (`tree_symbol_review`).
    fn changed_under(node: &TreeSymbolNode) -> bool {
        node.children.iter().any(|child| {
            (child.symbol.is_some() && child.quiet.is_none() && child.move_away.is_none())
                || changed_under(child)
        })
    }
    fn add_bodies(nodes: &mut [TreeSymbolNode]) {
        for node in nodes {
            add_bodies(&mut node.children);
            let Some(symbol) = &node.symbol else { continue };
            if node.trivial || node.quiet.is_some() || !changed_under(node) {
                continue;
            }
            let body = body_symbol(symbol);
            node.children.insert(
                0,
                TreeSymbolNode {
                    id: body.id.clone(),
                    definition: body.definition.clone(),
                    change: node.change,
                    symbol: Some(body),
                    added: node.added,
                    deleted: node.deleted,
                    quiet: None,
                    moved: None,
                    move_away: None,
                    move_into: None,
                    trivial: false,
                    children: Vec::new(),
                },
            );
        }
    }
    add_bodies(&mut roots);
    roots
}

/// A moved symbol is one review item, its new copy (the matcher reports only confident moves: an ambiguous one, such
/// as one source with several destinations, is no move, and both copies stay items). Ticking the new copy ticks the old
/// one too, under this id in the old file: its line there, as the move names it from both ends (the donor's
/// `moveMirrors`, not ported yet: `tree_symbol_review`).
pub const MOVED_PREFIX: &str = "@moved:";
pub fn moved_mirror_id(start: i64) -> String {
    format!("{MOVED_PREFIX}{start}")
}

/// The symbols that are old copies of moves, by id: `changed_symbols()`'s removed symbols the marks say moved away.
pub fn moved_away_ids(symbols: &[ChangedSymbol], marks: &[MoveMark]) -> HashSet<String> {
    symbols
        .iter()
        .filter(|symbol| {
            marks.iter().any(|mark| {
                mark.block.is_none()
                    && mark.side == Side::Before
                    && symbol.side == Side::Before
                    && mark.start == symbol.definition.start
                    && mark.name == symbol.definition.name
            })
        })
        .map(|symbol| symbol.id.clone())
        .collect()
}

/// A move in words, for a symbol row's tooltip: "Moved from lib/store.ts, line 12", "Renamed from flushAll".
pub fn move_words(mark: &MoveMark) -> String {
    let into = mark.side == Side::After;
    let other = &mark.other;
    let place = if mark.same_file {
        format!("line {} of this file", other.start)
    } else {
        format!("{}, line {}", other.path, other.start)
    };
    if mark.renamed && mark.same_file {
        let verb = if into { "Renamed from" } else { "Renamed to" };
        return format!("{verb} {}, {place}", other.name);
    }
    let verb = if into { "Moved from" } else { "Moved to" };
    let renamed = if mark.renamed {
        format!(", as {}", other.name)
    } else {
        String::new()
    };
    format!("{verb} {place}{renamed}")
}

/// Changed lines outside every definition: what the file's first row counts.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopLevelChanges {
    pub added: i64,
    pub deleted: i64,
    /// Every one of them is an import (or a blank line among imports): the row reads "Imports".
    pub imports: bool,
    /// Each changed line, `a12` (new line 12) or `b7` (old line 7), wherever in the file: what a scroll must show.
    pub lines: Vec<String>,
    /// The first of them in the diff's order, on its side: where going to them lands.
    pub first: LinePlace,
    /// Every one of them is quiet (formatting or comments the reader hides): not counted, as a quiet symbol is not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// What the top-level row and its outline entry are called.
pub fn top_level_name(top: &TopLevelChanges) -> &'static str {
    if top.imports { "Imports" } else { "Top level" }
}

/// A file's top-level changes as one more symbol of its outline, under TOP_LEVEL_ID: ticked, counted and gone to like
/// the others. Going to it lands on its first changed line.
pub fn top_level_symbol(top: &TopLevelChanges) -> ChangedSymbol {
    let name = top_level_name(top).to_string();
    let line = top.first.line;
    ChangedSymbol {
        id: TOP_LEVEL_ID.into(),
        // Marked as the outline marks a symbol: only added lines, only deleted ones, or both.
        change: if top.deleted == 0 {
            SymbolChange::Added
        } else if top.added == 0 {
            SymbolChange::Removed
        } else {
            SymbolChange::Modified
        },
        definition: SyntaxDefinition {
            kind: DefinitionKind::Module,
            name: name.clone(),
            label: name.clone(),
            crumb: name,
            crumb_keyword: None,
            start: line,
            end: line,
            signature_end: line,
        },
        side: top.first.side,
        parents: Vec::new(),
        first: top.first,
        added: top.added,
        deleted: top.deleted,
    }
}

fn inside(definitions: &[SyntaxDefinition], line: i64) -> bool {
    definitions.iter().any(|d| d.start <= line && d.end >= line)
}

/// The changed lines outside every definition, attributed as `changed_symbols()` attributes lines: an added line by
/// the new file's tree, a deleted line by the old file's, or without it by the new file's lines around where it was.
/// `skip` leaves lines out, as `changed_symbols()` does. None when there are none.
pub fn top_level_changes(
    hunks: &[GapHunk],
    definitions: SideDefinitions<'_>,
    skip: Skip<'_>,
) -> Option<TopLevelChanges> {
    let after = definitions.after.unwrap_or(&[]);
    let before = definitions.before;
    let (mut added, mut deleted) = (0, 0);
    let mut texts: Vec<&str> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut first: Option<LinePlace> = None;
    for hunk in hunks {
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        for row in &hunk.rows {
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
            } else if row.kind == RowKind::Add && !inside(after, new_line) {
                added += 1;
                texts.push(&row.text);
                lines.push(line_key(Side::After, new_line));
                first.get_or_insert(LinePlace {
                    side: Side::After,
                    line: new_line,
                });
            } else if row.kind == RowKind::Del
                && !match before {
                    Some(before) => inside(before, old_line),
                    None => inside(after, (new_line - 1).max(1)) || inside(after, new_line),
                }
            {
                deleted += 1;
                texts.push(&row.text);
                lines.push(line_key(Side::Before, old_line));
                first.get_or_insert(LinePlace {
                    side: Side::Before,
                    line: old_line,
                });
            }
            if row.kind != RowKind::Add {
                old_line += 1;
            }
            if row.kind != RowKind::Del {
                new_line += 1;
            }
        }
    }
    let first = first?;
    Some(TopLevelChanges {
        added,
        deleted,
        imports: import_lines(&texts),
        lines,
        first,
        quiet: false,
    })
}

// An import in any of the tree's languages: `import`, `from x import`, `use`, `using`, `extern crate`, `require(…)`,
// and re-exports. Go's and multi-line TypeScript imports spread over lines that name only a path or a binding: those
// count among imports when an import line is there too.
fn import_lines(texts: &[&str]) -> bool {
    static IMPORT: OnceLock<Regex> = OnceLock::new();
    static IMPORT_PART: OnceLock<Regex> = OnceLock::new();
    let import = IMPORT.get_or_init(|| {
        Regex::new(r#"^(import\b|export\s+(type\s+)?(\*|\{[^}]*\})\s*(as\s+\w+\s*)?from\b|from\s+\S+\s+import\b|use\s|pub\s+use\s|using\s|extern\s+crate\s|package\s|(const|let|var)\s+[\w${},\s]+=\s*require\()"#).unwrap()
    });
    let part = IMPORT_PART.get_or_init(|| {
        Regex::new(r#"^(["'`][^"'`]+["'`];?|[\w.]+\s+["'`][^"'`]+["'`]|(type\s+)?[\w$]+(\s+as\s+[\w$]+)?,?|\}\s*(from\s+["'`][^"'`]+["'`])?;?|\)|\{|\(|\*\s+as\s+\w+)$"#).unwrap()
    });
    let mut any = false;
    for text in texts {
        let line = text.trim();
        if line.is_empty() {
            continue;
        }
        if import.is_match(line) {
            any = true;
        } else if !part.is_match(line) {
            return false;
        }
    }
    any
}

/// Symbol rows whose name has `query` in it, with the rows around them; none for no query.
pub fn matching_symbols(nodes: &[TreeSymbolNode], query: &str) -> Option<HashSet<String>> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return None;
    }
    fn walk(node: &TreeSymbolNode, needle: &str, found: &mut HashSet<String>) -> bool {
        let mut hit = node.definition.name.to_lowercase().contains(needle);
        for child in &node.children {
            if walk(child, needle, found) {
                hit = true;
            }
        }
        if hit {
            found.insert(node.id.clone());
        }
        hit
    }
    let mut found = HashSet::new();
    for node in nodes {
        walk(node, &needle, &mut found);
    }
    Some(found)
}

/// The row of the symbol the reader is in, from the pinned breadcrumb's definitions around the line at the top of the
/// view (outermost first, `kind:name@start` each, the start optional): the innermost one with a row, so reading a
/// changed method inside an unchanged class lights the method, and reading elsewhere in the class lights the class's
/// context row. Repeats such as overloads share a kind and name, and are told apart by where they start.
pub fn reading_symbol(nodes: &[TreeSymbolNode], path: Option<&[String]>) -> Option<String> {
    let path = path.filter(|p| !p.is_empty())?;
    static REPEAT: OnceLock<Regex> = OnceLock::new();
    let repeat = REPEAT.get_or_init(|| Regex::new(r"#\d+(>|$)").unwrap());
    let mut by_path: HashMap<String, Vec<&TreeSymbolNode>> = HashMap::new();
    fn walk<'a>(
        node: &'a TreeSymbolNode,
        repeat: &Regex,
        by_path: &mut HashMap<String, Vec<&'a TreeSymbolNode>>,
    ) {
        // Repeats have `#2` on their part: the reader's place names the kind and name only.
        let plain = repeat.replace_all(&node.id, "$1").into_owned();
        by_path.entry(plain).or_default().push(node);
        for child in &node.children {
            walk(child, repeat, by_path);
        }
    }
    for node in nodes {
        walk(node, repeat, &mut by_path);
    }
    let parts: Vec<(&str, Option<i64>)> = path
        .iter()
        .map(|part| match part.rfind('@') {
            Some(at)
                if at > 0
                    && !part[at + 1..].is_empty()
                    && part[at + 1..].bytes().all(|b| b.is_ascii_digit()) =>
            {
                (&part[..at], part[at + 1..].parse().ok())
            }
            _ => (part.as_str(), None),
        })
        .collect();
    for depth in (1..=parts.len()).rev() {
        let key = parts[..depth]
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(">");
        let Some(found) = by_path.get(&key) else {
            continue;
        };
        let start = parts[depth - 1].1;
        let node = found
            .iter()
            .find(|node| Some(node.definition.start) == start)
            .unwrap_or(&found[0]);
        return Some(node.id.clone());
    }
    None
}

/// The ids of a node's changed symbols, itself included: what a context row's Viewed marks.
pub fn changed_ids(node: &TreeSymbolNode) -> Vec<String> {
    let mut ids = if node.symbol.is_some() {
        vec![node.id.clone()]
    } else {
        Vec::new()
    };
    for child in &node.children {
        ids.extend(changed_ids(child));
    }
    ids
}

/// The rows in `keep`, nested as before: a search's matches in a file the reader has not opened.
pub fn prune_symbols(nodes: &[TreeSymbolNode], keep: &HashSet<String>) -> Vec<TreeSymbolNode> {
    nodes
        .iter()
        .filter(|node| keep.contains(&node.id))
        .map(|node| TreeSymbolNode {
            children: prune_symbols(&node.children, keep),
            ..node.clone()
        })
        .collect()
}

/// A row `row_destination` takes the reader from: a symbol row, or the file's top-level row.
#[derive(Clone, Copy, Debug)]
pub enum SymbolRow<'a> {
    Node(&'a TreeSymbolNode),
    Top(&'a TopLevelChanges),
}

/// Where a row takes the reader: its symbol, or for a context row, its definition, revealing down to the first change
/// under it. The definition is the one on that change's side, from the change's own parents: a context row's own was
/// read on the side of the child that made it, which a search can leave out, and a removed child's old-side lines
/// would then land on the new file's line numbers. The file's top-level row (Imports, Top level) goes to its first
/// changed line, as its outline entry does (`top_level_symbol`).
pub fn row_destination(row: SymbolRow<'_>) -> Option<ChangedSymbol> {
    let node = match row {
        SymbolRow::Top(top) => return Some(top_level_symbol(top)),
        SymbolRow::Node(node) => node,
    };
    if let Some(symbol) = &node.symbol {
        return Some(symbol.clone());
    }
    fn find(nodes: &[TreeSymbolNode]) -> Option<&ChangedSymbol> {
        nodes
            .iter()
            .find_map(|child| child.symbol.as_ref().or_else(|| find(&child.children)))
    }
    let first = find(&node.children)?;
    let depth = node.id.split('>').count() - 1;
    let definition = if first.id.starts_with(&format!("{}>", node.id)) {
        first.parents.get(depth).unwrap_or(&node.definition).clone()
    } else {
        node.definition.clone()
    };
    Some(ChangedSymbol {
        id: node.id.clone(),
        change: SymbolChange::Modified,
        definition,
        parents: first.parents[..depth.min(first.parents.len())].to_vec(),
        ..first.clone()
    })
}

/// A symbol row's name. An impl block reads as the outline names it, its keyword first (`impl FieldCommand`,
/// `impl Display for Field`), so it reads apart from `struct FieldCommand` beside it; any other symbol whose name a
/// sibling's shows the same takes its keyword too (`fn`, `class`), and the rest read as their names.
pub fn row_name(node: &TreeSymbolNode, siblings: &[TreeSymbolNode]) -> String {
    if is_body_id(&node.id) {
        return node.definition.name.clone();
    }
    let shown = |one: &TreeSymbolNode| -> String {
        if one.definition.kind == DefinitionKind::Impl {
            if one.definition.crumb.is_empty() {
                format!("impl {}", one.definition.name)
            } else {
                one.definition.crumb.clone()
            }
        } else {
            one.definition.name.clone()
        }
    };
    let own = shown(node);
    if node.definition.kind != DefinitionKind::Impl
        && let Some(keyword) = node
            .definition
            .crumb_keyword
            .as_deref()
            .filter(|k| !k.is_empty())
        && siblings
            .iter()
            .any(|other| !std::ptr::eq(other, node) && shown(other) == own)
    {
        return format!("{keyword} {own}");
    }
    own
}
