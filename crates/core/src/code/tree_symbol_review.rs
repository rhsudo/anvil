//! The Changes tree as a review list: how many of each file's changed symbols are Viewed, the same for a folder, and
//! which unviewed symbol `n` and Shift+N go to. Ported from the donor's `lib/tree-symbol-review.ts`, with the
//! `FileSymbols` type of its `lib/tree-symbol-paths.ts`.
//!
//! A symbol counts as the outline counts it: a changed symbol with a change that shows. Context rows (an unchanged
//! class around a changed method) and symbols whose every change is quiet are not counted, so the tree's `2/5` and the
//! outline's "2/5 viewed" agree, and "every symbol viewed" means the same in both. A file's top-level changes (its
//! Imports or Top level row) count as one more symbol, under TOP_LEVEL_ID, first in the file, unless every one of them
//! is quiet.
//!
//! The old copy of a moved symbol (`move_away`) is no review item: the move is reviewed at its new copy.
//!
//! Dropped from the donor: `moveMirrors`, which ticked a move's old copy (`tree_symbols::moved_mirror_id`, in the other
//! file) with its new one, so a deleted file whose symbols all moved became Viewed. It is cross-file Viewed-store work
//! (the server's `viewed` marks), left for the group that wires moves into Viewed. `FileSymbols`' `prints` and `calls` (later groups' review prints and peeks) are not ported, nor the rest of
//! `tree-symbol-paths.ts` (the tree widget's fake-path encoding).

use std::collections::BTreeMap;

use serde::Serialize;

use crate::code::symbol_outline::TOP_LEVEL_ID;
use crate::code::tree_symbols::{TopLevelChanges, TreeSymbolNode};

/// What is known of a file's symbols.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum FileSymbols {
    Loading,
    None {
        reason: String,
    },
    Ready {
        nodes: Vec<TreeSymbolNode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        top: Option<TopLevelChanges>,
    },
}

/// A changed symbol with a change that shows, and not the old copy of a move.
fn changed_node(node: &TreeSymbolNode) -> bool {
    node.symbol.is_some() && node.quiet.is_none() && node.move_away.is_none()
}
fn changed_below(node: &TreeSymbolNode) -> bool {
    node.children
        .iter()
        .any(|child| changed_node(child) || changed_below(child))
}
/// A review item: a changed leaf with a change that shows, the file's top level, or a container's Body (its own
/// changed lines, `tree_symbols`). A container (a class, a namespace, with changed symbols under it) is never one: it
/// reads as viewed once everything under it is (`rolled_up`), as a file does.
pub fn reviewed(node: &TreeSymbolNode) -> bool {
    changed_node(node) && !changed_below(node)
}

/// The review items in a row's subtree, itself included: what V on the row ticks, and what its ✓ rolls up from.
pub fn review_ids(node: &TreeSymbolNode) -> Vec<String> {
    tree_order(std::slice::from_ref(node))
        .into_iter()
        .filter(|item| reviewed(item))
        .map(|item| item.id.clone())
        .collect()
}

/// Whether a row reads as viewed: every review item under it, itself included, is ticked (or the file is Viewed).
/// Derived, never stored, for a container, so it cannot disagree with what is under it, its Body included. None for a
/// row with no review items (a quiet symbol).
pub fn rolled_up(
    node: &TreeSymbolNode,
    is_viewed: &dyn Fn(&str) -> bool,
    file_viewed: bool,
) -> Option<bool> {
    let ids = review_ids(node);
    if ids.is_empty() {
        return None;
    }
    Some(file_viewed || ids.iter().all(|id| is_viewed(id)))
}

/// A file's symbols in the tree's order, context rows included: depth first, as the rows show.
pub fn tree_order(nodes: &[TreeSymbolNode]) -> Vec<&TreeSymbolNode> {
    fn walk<'a>(node: &'a TreeSymbolNode, out: &mut Vec<&'a TreeSymbolNode>) {
        out.push(node);
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    for node in nodes {
        walk(node, &mut out);
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SymbolProgress {
    pub viewed: i64,
    pub total: i64,
}

/// One stop of the review in a file: its top-level changes, or a symbol row.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewStop<'a> {
    pub id: String,
    /// Counted and walked to; a context row or a quiet symbol only marks a place.
    pub counted: bool,
    pub node: Option<&'a TreeSymbolNode>,
    pub top: Option<&'a TopLevelChanges>,
}
/// A file's stops in the tree's order: its top-level changes first, then its symbols.
pub fn review_stops<'a>(
    nodes: &'a [TreeSymbolNode],
    top: Option<&'a TopLevelChanges>,
) -> Vec<ReviewStop<'a>> {
    let mut stops: Vec<ReviewStop<'a>> = top
        .map(|top| ReviewStop {
            id: TOP_LEVEL_ID.into(),
            counted: !top.quiet,
            node: None,
            top: Some(top),
        })
        .into_iter()
        .collect();
    stops.extend(tree_order(nodes).into_iter().map(|node| ReviewStop {
        id: node.id.clone(),
        counted: reviewed(node),
        node: Some(node),
        top: None,
    }));
    stops
}

/// How many of a file's counted symbols are Viewed. A Viewed file has every one viewed, as its outline shows.
pub fn symbol_progress(
    nodes: &[TreeSymbolNode],
    is_viewed: &dyn Fn(&str) -> bool,
    file_viewed: bool,
    top: Option<&TopLevelChanges>,
) -> SymbolProgress {
    let mut progress = SymbolProgress::default();
    for stop in review_stops(nodes, top) {
        if !stop.counted {
            continue;
        }
        progress.total += 1;
        if file_viewed || is_viewed(&stop.id) {
            progress.viewed += 1;
        }
    }
    progress
}

/// The folders of a file key, each with a trailing slash: `src/`, `src/lib/`.
fn folders_of(key: &str) -> impl Iterator<Item = &str> {
    key.match_indices('/').map(move |(at, _)| &key[..=at])
}

/// Each folder's sum of its files' progress, by folder path with a trailing slash (`src/`, `src/lib/`): only files
/// whose symbols are known are in `files`, so a folder sums what is known so far.
pub fn folder_progress(files: &[(String, SymbolProgress)]) -> BTreeMap<String, SymbolProgress> {
    let mut out: BTreeMap<String, SymbolProgress> = BTreeMap::new();
    for (key, progress) in files {
        if progress.total == 0 {
            continue;
        }
        for folder in folders_of(key) {
            let sum = out.entry(folder.to_string()).or_default();
            sum.viewed += progress.viewed;
            sum.total += progress.total;
        }
    }
    out
}

/// What a row's decoration shows of its progress. The tree is narrow, so a row keeps one short reading:
/// - nothing viewed yet: no progress, and the row keeps its `+N −M` (or its quiet word);
/// - some viewed: `2/5` in place of the counts, which stay in the tooltip;
/// - every symbol viewed but not the file: a muted check, `✓ 5/5`, which offers marking the file Viewed, and never
///   does it by itself.
///
/// A Viewed file reads "Viewed" as it always did; that is the caller's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProgressLabel {
    None,
    Some { text: String },
    All { text: String },
}
pub fn progress_label(progress: Option<SymbolProgress>) -> ProgressLabel {
    let Some(progress) = progress.filter(|p| p.total > 0 && p.viewed > 0) else {
        return ProgressLabel::None;
    };
    let text = format!("{}/{}", progress.viewed, progress.total);
    if progress.viewed >= progress.total {
        ProgressLabel::All {
            text: format!("✓ {text}"),
        }
    } else {
        ProgressLabel::Some { text }
    }
}

/// A file or folder row's reading, with items that changed since the reader viewed them first: "2 changed" until none
/// are left, then its progress as `progress_label` reads it (or its counts, `none`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RowLabel {
    None,
    Some { text: String },
    All { text: String },
    Changed { text: String },
}
pub fn row_label(progress: Option<SymbolProgress>, changed: i64) -> RowLabel {
    if changed > 0 {
        return RowLabel::Changed {
            text: format!("{changed} changed"),
        };
    }
    match progress_label(progress) {
        ProgressLabel::None => RowLabel::None,
        ProgressLabel::Some { text } => RowLabel::Some { text },
        ProgressLabel::All { text } => RowLabel::All { text },
    }
}
/// Each folder's sum of a count of its files (changed items, say), by folder path with a trailing slash.
pub fn folder_sums(files: &[(String, i64)]) -> BTreeMap<String, i64> {
    let mut out: BTreeMap<String, i64> = BTreeMap::new();
    for (key, count) in files {
        if *count == 0 {
            continue;
        }
        for folder in folders_of(key) {
            *out.entry(folder.to_string()).or_default() += count;
        }
    }
    out
}

/// A file of the review list, in the tree's order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReviewFile {
    pub key: String,
    pub viewed: bool,
    /// What is known of its symbols; none for a file that lists none (a language without tags, an image).
    pub symbols: Option<FileSymbols>,
}
/// Where the reader is: a file, and the symbol row they are at in it (none: the file's top).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewPlace {
    pub key: String,
    pub id: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ReviewStep {
    /// The next unviewed symbol: a symbol row's `node`, or the file's `top`-level changes.
    Go {
        key: String,
        id: String,
        node: Option<Box<TreeSymbolNode>>,
        top: Option<TopLevelChanges>,
    },
    /// A file without symbols (JSON, an image, a language without tags, a file too large or unreadable): one stop.
    File { key: String },
    /// A file on the way whose symbols are not known yet: read and parse it, then ask again.
    Load { key: String },
    /// No unviewed symbol that way.
    End,
}

/// The next (`1`) or previous (`-1`) unviewed symbol from `from`, in the tree's order: the files in their order, each
/// file's symbols as its rows show them. Viewed files are skipped whole, and a file without symbols is one stop of
/// its own (`File`), which the walk passes once the reader is on it. A file on the way whose symbols are still unknown
/// stops the walk (`Load`): the next symbol may be in it, so it is read rather than guessed past. Nothing wraps
/// around: the end says so.
pub fn step_unviewed(
    files: &[ReviewFile],
    from: &ReviewPlace,
    direction: i64,
    is_viewed: &dyn Fn(&str, &str) -> bool,
) -> ReviewStep {
    debug_assert!(direction == 1 || direction == -1);
    let start = files.iter().position(|file| file.key == from.key);
    let pick = |file: &ReviewFile, after: Option<i64>| -> Option<ReviewStep> {
        if file.viewed {
            return None;
        }
        let (nodes, top) = match &file.symbols {
            // A file without symbols: a stop when the walk comes to it from another file, passed from the file itself.
            None | Some(FileSymbols::None { .. }) => {
                return after.is_none().then(|| ReviewStep::File {
                    key: file.key.clone(),
                });
            }
            Some(FileSymbols::Loading) => {
                return Some(ReviewStep::Load {
                    key: file.key.clone(),
                });
            }
            Some(FileSymbols::Ready { nodes, top }) => (nodes, top.as_ref()),
        };
        let order = review_stops(nodes, top);
        let len = order.len() as i64;
        // From a row in this file: the rows past it. From the file's top: every row forward, none back.
        let first = match after {
            None if direction == 1 => 0,
            None => len - 1,
            Some(after) => after + direction,
        };
        let mut i = first;
        while i >= 0 && i < len {
            let stop = &order[i as usize];
            if stop.counted && !is_viewed(&file.key, &stop.id) {
                return Some(ReviewStep::Go {
                    key: file.key.clone(),
                    id: stop.id.clone(),
                    node: stop.node.cloned().map(Box::new),
                    top: stop.top.cloned(),
                });
            }
            i += direction;
        }
        None
    };
    if let Some(start) = start {
        let file = &files[start];
        let mut at: Option<i64> = None;
        if let (Some(id), Some(FileSymbols::Ready { nodes, top })) = (&from.id, &file.symbols) {
            at = review_stops(nodes, top.as_ref())
                .iter()
                .position(|stop| &stop.id == id)
                .map(|index| index as i64);
        }
        // At the file's top, nothing in it comes before the reader.
        let here = if at.is_none() && direction == -1 {
            None
        } else {
            pick(file, Some(at.unwrap_or(-1)))
        };
        if let Some(here) = here {
            return here;
        }
    }
    let len = files.len() as i64;
    let mut i = match start {
        Some(start) => start as i64 + direction,
        None if direction == 1 => 0,
        None => len - 1,
    };
    while i >= 0 && i < len {
        if let Some(step) = pick(&files[i as usize], None) {
            return step;
        }
        i += direction;
    }
    ReviewStep::End
}

/// The ids a file's review counts, as its progress counts them: the changed symbols and `@top`, quiet-only ones left
/// out. None while they are not known (loading, or failed to load): a file is then never marked by its ticks.
pub fn counted_ids(symbols: Option<&FileSymbols>) -> Option<Vec<String>> {
    let Some(FileSymbols::Ready { nodes, top }) = symbols else {
        return None;
    };
    Some(
        review_stops(nodes, top.as_ref())
            .into_iter()
            .filter(|stop| stop.counted)
            .map(|stop| stop.id)
            .collect(),
    )
}

/// What a tick does to its file's Viewed mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileMark {
    Mark,
    Unmark,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileAfterTick {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<FileMark>,
    pub others: Vec<String>,
}

/// What a tick or untick does to its file, in symbol mode: ticking the last counted item marks the file Viewed, and
/// unticking any of a Viewed file's symbols makes it unviewed again. `ids` are the ids set to `viewed`; `others` are
/// the counted ids to tick first, so that unticking one symbol of a file marked Viewed as a whole keeps the rest
/// ticked, as the file showed them. Nothing happens to the file without its counted ids (`counted` none).
pub fn file_after_tick(
    counted: Option<&[String]>,
    ids: &[String],
    viewed: bool,
    file_viewed: bool,
    is_viewed: &dyn Fn(&str) -> bool,
) -> FileAfterTick {
    let nothing = FileAfterTick {
        file: None,
        others: Vec::new(),
    };
    let Some(counted) = counted.filter(|c| !c.is_empty()) else {
        return nothing;
    };
    if !viewed {
        if !file_viewed {
            return nothing;
        }
        return FileAfterTick {
            file: Some(FileMark::Unmark),
            others: counted
                .iter()
                .filter(|id| !ids.contains(id) && !is_viewed(id))
                .cloned()
                .collect(),
        };
    }
    if file_viewed {
        return nothing;
    }
    let done = counted.iter().all(|id| ids.contains(id) || is_viewed(id));
    FileAfterTick {
        file: done.then_some(FileMark::Mark),
        others: Vec::new(),
    }
}

/// The id a file without symbols is known by as a stop of the walk: `@` never starts a real `kind:name` part.
pub const FILE_STOP: &str = "@file";

/// How many stops of the walk are left: in each unviewed file, its counted items not ticked, or one for a file
/// without symbols. A file whose symbols are still loading counts as one: something is left in it, how much is not
/// known yet.
pub fn items_left(files: &[ReviewFile], is_viewed: &dyn Fn(&str, &str) -> bool) -> usize {
    files
        .iter()
        .filter(|file| !file.viewed)
        .map(|file| match counted_ids(file.symbols.as_ref()) {
            Some(ids) => ids.iter().filter(|id| !is_viewed(&file.key, id)).count(),
            None => 1,
        })
        .sum()
}

/// A review item the reader is on: a symbol, Body or top level by its id, or a file without symbols (FILE_STOP).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewItem {
    pub key: String,
    pub id: String,
}

/// A long item V was paging through: after the reader's own scroll, it stays current while some of its changed lines
/// are on screen and not all have been seen, over a neighbour that merely peeks in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paging {
    pub item: ReviewItem,
    pub on_screen: bool,
    pub done: bool,
}

/// What `current_item` decides from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CurrentItem {
    pub target: Option<ReviewItem>,
    pub moved: bool,
    pub focused: Option<ReviewItem>,
    pub reading: Option<ReviewItem>,
    pub paging: Option<Paging>,
}

/// The item `V` ticks: the one the reader was taken to (by V, n, Shift+V or a tree row), until they move on their own
/// (`moved`: a wheel, a touch, the pointer or a scroll key in the diff); else the focused tree row, when it is a
/// review item or a file; else the review item under the reading position. Else none: `V` then ticks nothing, and
/// only goes to the next unviewed item.
pub fn current_item(input: CurrentItem) -> Option<ReviewItem> {
    if let Some(target) = input.target.filter(|_| !input.moved) {
        return Some(target);
    }
    if let Some(paging) = input.paging.filter(|p| p.on_screen && !p.done) {
        return Some(paging.item);
    }
    input.focused.or(input.reading)
}

/// The review item under the reading position, from the symbol row the place names (`reading_symbol`): a leaf is
/// itself; a container is its Body when it has one (the reader is in its own lines), else none; the file's own lines
/// are its top level when it has one. `line` is the line at the reading position (`a12`, `b7`): a changed top-level
/// line is the top level's, whatever is named.
pub fn reading_item(
    nodes: &[TreeSymbolNode],
    top: Option<&TopLevelChanges>,
    id: Option<&str>,
    outside: bool,
    line: Option<&str>,
) -> Option<String> {
    if let (Some(top), Some(line)) = (top, line)
        && top.lines.iter().any(|l| l == line)
    {
        return Some(TOP_LEVEL_ID.into());
    }
    if outside {
        return top.map(|_| TOP_LEVEL_ID.into());
    }
    let id = id?;
    let node = tree_order(nodes).into_iter().find(|item| item.id == id)?;
    if reviewed(node) {
        return Some(node.id.clone());
    }
    let body_id = format!("{}>@body", node.id);
    node.children
        .iter()
        .find(|child| child.id == body_id)
        .filter(|body| reviewed(body))
        .map(|body| body.id.clone())
}

/// What one `V` did, for `Shift+V` to take back: the item it ticked, and whether that marked its file Viewed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewTick {
    pub key: String,
    pub id: String,
    /// The tick marked the file Viewed (its last item, or a file without symbols).
    pub marked_file: bool,
    /// The ids it ticked: one item, or everything under a container `v` ticked from the tree.
    pub ids: Vec<String>,
}
/// The session's `V`s, newest last. `Shift+V` takes the newest back; Reset viewed and leaving Changes clear it.
#[derive(Clone, Debug, Default)]
pub struct TickStack {
    ticks: Vec<ReviewTick>,
}
impl TickStack {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&mut self, tick: ReviewTick) {
        self.ticks.push(tick);
    }
    pub fn pop(&mut self) -> Option<ReviewTick> {
        self.ticks.pop()
    }
    pub fn clear(&mut self) {
        self.ticks.clear();
    }
    pub fn size(&self) -> usize {
        self.ticks.len()
    }
}
/// The donor's `createTickStack()`.
pub fn create_tick_stack() -> TickStack {
    TickStack::new()
}

/// A tree row, for `row_review_ids`.
#[derive(Clone, Copy, Debug)]
pub enum ReviewRow<'a> {
    Symbol(&'a TreeSymbolNode),
    /// The file's Imports or Top level row.
    Top,
    /// Any other row (a file, a folder).
    Other,
}

/// What V and the Viewed menu tick for a tree row: a symbol row's review items (a leaf or Body itself, everything
/// under a container), or exactly the file's top level for its Imports or Top level row.
pub fn row_review_ids(row: ReviewRow<'_>) -> Vec<String> {
    match row {
        ReviewRow::Top => vec![TOP_LEVEL_ID.into()],
        ReviewRow::Symbol(node) => review_ids(node),
        ReviewRow::Other => Vec::new(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CountPart {
    /// `+` or `−`.
    pub sign: char,
    pub count: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ItemCounts {
    pub text: String,
    pub parts: Vec<CountPart>,
}

/// A symbol, Body or top-level row's counts: only the halves that are not zero (`+3`, `−2`, `+1 −1`), as the tree is
/// narrow. A file row shows both; the tooltips keep the full numbers.
pub fn item_counts(added: i64, deleted: i64) -> ItemCounts {
    let mut parts = Vec::new();
    if added != 0 || deleted == 0 {
        parts.push(CountPart {
            sign: '+',
            count: added,
        });
    }
    if deleted != 0 {
        parts.push(CountPart {
            sign: '−',
            count: deleted,
        });
    }
    let text = parts
        .iter()
        .map(|p| format!("{}{}", p.sign, p.count))
        .collect::<Vec<_>>()
        .join(" ");
    ItemCounts { text, parts }
}
