//! Noise left out of a guide's prompt: the rule half of the donor's `lib/explanation-noise.ts` (`ruleNoise`,
//! `applyNoise`, `changedRange`, `leftOutLabel`). A hunk is cut when every change block in it is noise (whitespace,
//! formatting, comments, imports that widen an existing import), as G3's classifier (`semantic_noise`,
//! `import_noise`) finds it; a mixed hunk stays whole. When every hunk would go, the noise is the change, and nothing
//! is cut. The Changes view still shows cut hunks; the guide lists them as left out.
//!
//! Not ported: the planner's noise list (the "aggressive" level, in `ideas.md`), and `toolReadComment`.
//! shortcut: a comment a tool reads (a doctest, a JSDoc type) is cut as a comment; port `toolReadComment` with G3's
//! remaining comment rules if a guide misses one.

use std::collections::HashMap;

use crate::code::import_noise::hunk_lines;
use crate::code::semantic_noise::{NoiseBlock, NoiseFilter, block_key, hunk_noise, noise_label};
use crate::diff::gaps::{RowKind, parse_patch};

/// Every kind of noise counts, but sorted imports: off until the reader switches them on in a diff, so a guide keeps
/// them.
const ALL: NoiseFilter = NoiseFilter {
    whitespace: true,
    formatting: true,
    comments: true,
    imports: true,
    sorted_imports: false,
};

/// A changed file as the guide reads it: its path, its patch, and its blocks classified by G3's rules (none when the
/// file cannot be classified: its language is unknown, or it is added or deleted).
pub struct NoiseFile<'a> {
    pub path: &'a str,
    pub patch: &'a str,
    pub blocks: &'a [NoiseBlock],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    pub path: String,
    /// The side the lines are on: the new one, or the old one for a deletion.
    pub after: bool,
    pub start_line: i64,
    pub end_line: i64,
    pub reason: String,
}

impl LeftOut {
    /// `path:12-18`, or `path:12` for one line.
    pub fn label(&self) -> String {
        if self.end_line > self.start_line {
            format!("{}:{}-{}", self.path, self.start_line, self.end_line)
        } else {
            format!("{}:{}", self.path, self.start_line)
        }
    }
}

/// A patch's hunks as text: each starts at its `@@` line.
fn hunk_texts(patch: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = patch
        .match_indices("@@ -")
        .map(|(i, _)| i)
        .filter(|i| *i == 0 || patch.as_bytes()[i - 1] == b'\n')
        .collect();
    starts.push(patch.len());
    starts.windows(2).map(|w| &patch[w[0]..w[1]]).collect()
}

/// The changed lines of a hunk: its added lines, or its deleted ones when it only deletes.
pub fn changed_range(hunk: &str) -> (bool, i64, i64) {
    let (header, content) = hunk.split_once('\n').unwrap_or((hunk, ""));
    let rows = hunk_lines(header, content.trim_end_matches('\n'));
    let added: Vec<i64> = rows
        .iter()
        .filter(|r| r.kind == RowKind::Add)
        .filter_map(|r| r.new_line)
        .collect();
    if let (Some(first), Some(last)) = (added.first(), added.last()) {
        return (true, *first, *last);
    }
    let removed: Vec<i64> = rows
        .iter()
        .filter(|r| r.kind == RowKind::Del)
        .filter_map(|r| r.old_line)
        .collect();
    if let (Some(first), Some(last)) = (removed.first(), removed.last()) {
        return (false, *first, *last);
    }
    let line = rows.first().and_then(|r| r.new_line).unwrap_or(1);
    (true, line, line)
}

/// Each file's patch without its noise-only hunks, in order, and what was left out (by path, then line).
pub fn cut_noise(files: &[NoiseFile]) -> (Vec<String>, Vec<LeftOut>) {
    let mut cuts: Vec<Vec<Option<String>>> = vec![];
    let mut total = 0;
    for file in files {
        let kinds: HashMap<String, _> = file
            .blocks
            .iter()
            .map(|b| (block_key(b.old_start, b.new_start), b.kind))
            .collect();
        let parsed = parse_patch(file.patch);
        total += parsed.len();
        cuts.push(
            parsed
                .iter()
                .map(|hunk| {
                    let noise = hunk_noise(hunk, &kinds, &ALL);
                    noise.hidden.then(|| noise_label(noise.kinds))
                })
                .collect(),
        );
    }
    // When everything would go, the noise is the change: explain it.
    let cut = cuts.iter().flatten().filter(|c| c.is_some()).count();
    if total == 0 || cut >= total {
        return (files.iter().map(|f| f.patch.to_string()).collect(), vec![]);
    }
    let mut patches = vec![];
    let mut left_out = vec![];
    for (file, cuts) in files.iter().zip(cuts) {
        let texts = hunk_texts(file.patch);
        if texts.len() != cuts.len() {
            // The text and the parse disagree (a patch this split does not understand): keep the file whole.
            patches.push(file.patch.to_string());
            continue;
        }
        let mut kept = String::new();
        for (text, reason) in texts.iter().zip(cuts) {
            match reason {
                Some(reason) => {
                    let (after, start_line, end_line) = changed_range(text);
                    left_out.push(LeftOut {
                        path: file.path.to_string(),
                        after,
                        start_line,
                        end_line,
                        reason,
                    });
                }
                None => kept.push_str(text),
            }
        }
        patches.push(kept);
    }
    left_out.sort_by(|a, b| a.path.cmp(&b.path).then(a.start_line.cmp(&b.start_line)));
    (patches, left_out)
}
