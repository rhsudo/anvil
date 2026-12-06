//! Ported from the donor's `lib/syntax-contents.ts`: what a changed file's scopes need read, and the side an added or
//! deleted file's patch already holds whole.
//!
//! Not ported here: the browser's read scheduler (view and prefetch tiers, concurrency, the per-PR cap, retries,
//! rate-limit pauses, diagnostics). Anvil's server reads files itself through `PrActor`'s per-commit cache. The
//! donor's worktree rule (read the old side whenever a hunk deletes) → G14, and its saved file classifications
//! (`snapshot.fileKinds`) → with the file filters.

use crate::code::syntax_scope::syntax_language;
use crate::diff::file_kinds::path_file_kinds;
use crate::diff::files::{ChangedFile, FileStatus};
use crate::diff::gaps::Side;

/// Files larger than this are not read for their scopes.
pub const SYNTAX_CONTENTS_MAX_CHARACTERS: usize = 1_000_000;

const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "bmp", "ico",
];

fn is_image(path: &str) -> bool {
    path.rsplit('.')
        .next()
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

/// The whole text of an added file's new side, or of a deleted file's old side, from its patch: every line of that
/// side is in the patch's one hunk, so nothing needs reading. None when the patch is not the whole side.
pub fn whole_file_text(patch: &str, side: Side) -> Option<String> {
    let lines: Vec<&str> = patch.split('\n').collect();
    let header = regex_header().captures(lines.first()?)?;
    let get = |i: usize| header.get(i).map(|m| m.as_str());
    let (start, count, other_count) = match side {
        Side::After => (get(3), get(4), get(2)),
        Side::Before => (get(1), get(2), get(4)),
    };
    if start != Some("1") || other_count != Some("0") {
        return None;
    }
    let sign = if side == Side::After { '+' } else { '-' };
    let mut text: Vec<&str> = Vec::new();
    let mut newline = true;
    for (index, line) in lines[1..].iter().enumerate() {
        if let Some(rest) = line.strip_prefix(sign) {
            text.push(rest);
        } else if line.starts_with('\\') {
            // "\ No newline at end of file"
            newline = false;
        } else if line.is_empty() && index == lines.len() - 2 {
            // A patch that ends in a line break.
            continue;
        } else {
            return None;
        }
    }
    let expected = count.map_or(Some(1), |c| c.parse::<usize>().ok())?;
    if text.len() != expected {
        return None;
    }
    Some(text.join("\n") + if newline { "\n" } else { "" })
}

fn regex_header() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").unwrap())
}

/// The side an added or deleted file's patch holds whole (`whole_file_text`), so nothing about that file needs
/// reading; none for other files and for patches that are not the whole side.
pub fn patch_whole_side(file: &ChangedFile) -> Option<Side> {
    let side = match file.status {
        FileStatus::Added => Side::After,
        FileStatus::Deleted => Side::Before,
        _ => return None,
    };
    let patch = file.patch.as_deref()?;
    whole_file_text(patch, side).map(|_| side)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentsPlan {
    /// Both sides are read: a hunk only deletes lines, and scopes of deleted lines come from the old tree.
    pub both: bool,
    pub characters: usize,
}

/// What a changed file's scopes need read, from its patch: the after side, or both sides when a hunk only deletes
/// lines. An added file needs its new side and a deleted file its old one, which their patch already holds whole:
/// they need a read only when it does not. None for a file whose scopes cannot show or need no read: added or
/// deleted files with their whole patch, files without a patch, no grammar, images, generated files, and files the
/// patch alone shows to be too large. `allowed` says whether a path's language is on in Settings.
pub fn syntax_contents_plan(
    file: &ChangedFile,
    allowed: impl Fn(&str) -> bool,
) -> Option<ContentsPlan> {
    let patch = file.patch.as_deref()?;
    let old = file.previous_filename.as_deref().unwrap_or(&file.filename);
    // A deleted file is named by its old path.
    let path = if file.status == FileStatus::Deleted {
        old
    } else {
        file.filename.as_str()
    };
    if syntax_language(path).is_none() || !allowed(path) || is_image(path) {
        return None;
    }
    if path_file_kinds(&file.filename).generated.value {
        return None;
    }
    if matches!(file.status, FileStatus::Added | FileStatus::Deleted) {
        if patch_whole_side(file).is_some() {
            return None;
        }
        let sign = if file.status == FileStatus::Added {
            '+'
        } else {
            '-'
        };
        let characters: usize = patch
            .split('\n')
            .filter(|l| l.starts_with(sign) || l.starts_with(' '))
            .map(|l| l.encode_utf16().count())
            .sum();
        if characters > SYNTAX_CONTENTS_MAX_CHARACTERS {
            return None;
        }
        return Some(ContentsPlan {
            both: file.status == FileStatus::Deleted,
            characters,
        });
    }
    let mut characters = 0;
    // Per hunk: whether it deletes lines and whether it adds any. A hunk that only deletes needs the old side.
    let mut hunks: Vec<(bool, bool)> = Vec::new();
    for line in patch.split('\n') {
        if line.starts_with("@@") {
            hunks.push((false, false));
        } else if line.starts_with('-') {
            if let Some(h) = hunks.last_mut() {
                h.0 = true;
            }
        } else if line.starts_with('+') {
            if let Some(h) = hunks.last_mut() {
                h.1 = true;
            }
            characters += line.encode_utf16().count();
        } else if line.starts_with(' ') {
            characters += line.encode_utf16().count();
        }
    }
    if characters > SYNTAX_CONTENTS_MAX_CHARACTERS {
        return None;
    }
    let both = hunks.iter().any(|(deletes, adds)| *deletes && !*adds)
        && syntax_language(old).is_some()
        && allowed(old);
    Some(ContentsPlan { both, characters })
}
