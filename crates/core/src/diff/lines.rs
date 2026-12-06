//! Which lines of a patch can take a review comment, and their text: `parsePatchValidLines` from the donor's
//! `lib/diff-lines.ts`, keyed by side and line instead of `"12:RIGHT"` strings, with each line's text kept so a
//! comment written on an older head can be checked against the line it now lands on.

use std::collections::BTreeMap;

use crate::diff::gaps::Side;

/// Every line in the patch's hunks, on its side, with its text (no `+`/`-`/` ` prefix). A context line is on both
/// sides. Lines between hunks are not in the patch and cannot take a comment.
pub fn patch_lines(patch: &str) -> BTreeMap<(Side, u32), String> {
    let mut lines = BTreeMap::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for raw in patch.split('\n') {
        if let Some((o, n)) = hunk_starts(raw) {
            (old, new) = (o, n);
            in_hunk = true;
            continue;
        }
        // File headers come before the first hunk only: inside one, `--- x` is a deleted line reading `-- x`.
        if !in_hunk || raw.starts_with('\\') {
            continue;
        }
        let (Some(prefix), text) = (raw.chars().next(), raw.get(1..).unwrap_or_default()) else {
            continue;
        };
        match prefix {
            '+' => {
                lines.insert((Side::After, new), text.to_string());
                new += 1;
            }
            '-' => {
                lines.insert((Side::Before, old), text.to_string());
                old += 1;
            }
            ' ' => {
                lines.insert((Side::After, new), text.to_string());
                lines.insert((Side::Before, old), text.to_string());
                old += 1;
                new += 1;
            }
            _ => {}
        }
    }
    lines
}

/// The old and new start lines of a hunk header (`@@ -12,3 +14,4 @@`).
fn hunk_starts(line: &str) -> Option<(u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let new = rest.split([',', ' ']).next()?;
    Some((old.split(',').next()?.parse().ok()?, new.parse().ok()?))
}
