//! Ported from Chase's crates/chase-index (chunker.rs, fts.rs, sync.rs at 8074ebd; MIT, Pascal Seeber;
//! THIRD_PARTY_NOTICES.md). The pure parts of the code index behind `code_search`: line windows, the FTS5 query, which
//! changed paths to rescan, and the snippet a hit shows. The database and the watcher are the server's
//! (`local/code_index.rs`).

use std::path::{Component, Path, PathBuf};

pub const WINDOW_LINES: usize = 80;
pub const OVERLAP_LINES: usize = 20;
/// More changed paths than this in one batch rescan the whole repository.
const MAX_WATCH_TARGETS: usize = 256;
/// A change to one of these can change what the walk sees anywhere.
const IGNORE_FILE_NAMES: &[&str] = &[".gitignore", ".ignore"];
const EXCLUDED_DIRS: &[&str] = &[".git"];
const SNIPPET_CHARS: usize = 200;

/// Line window of a file; `start_line` and `end_line` are 1-based and inclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChunk {
    pub start_line: u32,
    pub end_line: u32,
    pub text: String,
}

/// Splits into `WINDOW_LINES`-line windows that overlap by `OVERLAP_LINES`.
pub fn chunk_text(content: &str) -> Vec<TextChunk> {
    let lines: Vec<&str> = content.lines().collect();
    let step = WINDOW_LINES.saturating_sub(OVERLAP_LINES).max(1);
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < lines.len() {
        let end = (start + WINDOW_LINES).min(lines.len());
        chunks.push(TextChunk {
            start_line: start as u32 + 1,
            end_line: end as u32,
            text: lines[start..end].join("\n"),
        });
        if end >= lines.len() {
            break;
        }
        start += step;
    }
    chunks
}

/// The FTS5 MATCH expression: each whitespace-separated term quoted (a `"` doubled), so operators and punctuation in
/// the query are searched for, not parsed. Empty when the query has no terms.
pub fn fts_query(query: &str) -> String {
    query
        .split_whitespace()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `path` is inside a directory the index never reads (`.git`).
pub fn is_excluded(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|rel| {
        rel.components().any(|c| {
            matches!(c, Component::Normal(name) if EXCLUDED_DIRS.iter().any(|dir| name == *dir))
        })
    })
}

/// The paths to rescan for a batch of changed ones: those under `root` and outside `.git`, a path inside another
/// dropped, and the whole root when an ignore file changed or there are too many.
pub fn reconcile_targets(root: &Path, changed: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut targets: Vec<PathBuf> = Vec::new();
    for path in changed {
        if !path.starts_with(root) || is_excluded(root, &path) {
            continue;
        }
        let affects_ignore_rules = path
            .file_name()
            .is_some_and(|name| IGNORE_FILE_NAMES.iter().any(|ignore| name == *ignore));
        if path == root || affects_ignore_rules {
            return vec![root.to_path_buf()];
        }
        targets.push(path);
    }
    targets.sort();
    targets.dedup();
    let mut collapsed: Vec<PathBuf> = Vec::with_capacity(targets.len());
    for target in targets {
        if !collapsed
            .last()
            .is_some_and(|kept| target.starts_with(kept))
        {
            collapsed.push(target);
        }
    }
    if collapsed.len() > MAX_WATCH_TARGETS {
        return vec![root.to_path_buf()];
    }
    collapsed
}

/// A hit's line and text: the chunk's first line holding a query term (ignoring case), or its first line. The text is
/// trimmed and cut at `SNIPPET_CHARS` characters.
pub fn snippet(text: &str, start_line: u32, query: &str) -> (u32, String) {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let (at, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| {
            let line = line.to_lowercase();
            terms.iter().any(|t| line.contains(t.as_str()))
        })
        .or_else(|| text.lines().enumerate().next())
        .unwrap_or((0, ""));
    (
        start_line + at as u32,
        line.trim().chars().take(SNIPPET_CHARS).collect(),
    )
}
