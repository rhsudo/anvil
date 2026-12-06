//! Review threads from Forgejo's review comments. The donor's `lib/review-threads.ts` reads its old host's threads; Forgejo
//! has none in its API, but groups code comments into one conversation by file and line, so this does too. A thread
//! is outdated (`threadPlacementReason`) when its line is no longer in the diff, or the line there now reads
//! differently from the one it was written on (the last line of its `diff_hunk`).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::diff::gaps::Side;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: i64,
    pub review_id: i64,
    pub author: String,
    pub body: String,
    pub created_at: String,
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub diff_hunk: String,
    /// Who resolved the conversation in Forgejo.
    pub resolver: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    /// The first comment's id: it stays the same as replies arrive.
    pub id: String,
    pub path: String,
    pub side: Side,
    pub line: u32,
    /// Oldest first.
    pub comments: Vec<ReviewComment>,
    pub resolved_by: Option<String>,
    pub outdated: bool,
}

/// Lines of each file's current patch (`diff_lines::patch_lines`), by path.
pub type DiffLines = HashMap<String, BTreeMap<(Side, u32), String>>;

/// The commented line's text, from the end of the hunk Forgejo stored with the comment.
fn commented_text(hunk: &str) -> Option<&str> {
    hunk.lines().rfind(|l| !l.starts_with("@@"))?.get(1..)
}

/// Comments grouped by (path, side, line), ordered by path and line.
pub fn group_threads(mut comments: Vec<ReviewComment>, lines: &DiffLines) -> Vec<Thread> {
    comments.sort_by(|a, b| (&a.created_at, a.id).cmp(&(&b.created_at, b.id)));
    let mut threads: BTreeMap<(String, u32, Side), Thread> = BTreeMap::new();
    for c in comments {
        let key = (c.path.clone(), c.line, c.side);
        let t = threads.entry(key).or_insert_with(|| Thread {
            id: c.id.to_string(),
            path: c.path.clone(),
            side: c.side,
            line: c.line,
            comments: vec![],
            resolved_by: None,
            outdated: false,
        });
        if t.resolved_by.is_none() {
            t.resolved_by = c.resolver.clone();
        }
        t.comments.push(c);
    }
    threads
        .into_values()
        .map(|mut t| {
            let now = lines.get(&t.path).and_then(|l| l.get(&(t.side, t.line)));
            let then = t
                .comments
                .iter()
                .rev()
                .find_map(|c| commented_text(&c.diff_hunk));
            t.outdated = match (now, then) {
                (None, _) => true,
                (Some(now), Some(then)) => now != then,
                (Some(_), None) => false,
            };
            t
        })
        .collect()
}
