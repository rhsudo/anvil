//! jsdiff's cut of an ambiguous run, for tests ported from donor cases whose patches jsdiff's `structuredPatch` built.
//! Where an added (or deleted) run could sit one line higher or lower, because the line after it equals its first
//! line, `similar` puts the run first and jsdiff puts the unchanged copy first: `similar` cuts `+  }`, `+  size() {`,
//! `+    return 0;`, `   }` where jsdiff cuts `   }`, `+  size() {`, `+    return 0;`, `+  }`. `slid` moves each such
//! run (or the part of it from the equal line) down as far as it goes, which is jsdiff's cut in the cases ported. Nothing else about the hunks changes.
#![allow(dead_code)]

use anvil_core::diff::gaps::{GapHunk, RowKind};

pub fn slid(mut hunks: Vec<GapHunk>) -> Vec<GapHunk> {
    for hunk in &mut hunks {
        let rows = &mut hunk.rows;
        // A context line after a run of one kind, equal to a line of the run: the run's part from that line on moves
        // down past it. Each move goes down, so this ends.
        let mut moved = true;
        while moved {
            moved = false;
            for j in 1..rows.len() {
                let kind = rows[j - 1].kind;
                if rows[j].kind != RowKind::Context || kind == RowKind::Context {
                    continue;
                }
                let mut i = j - 1;
                while i > 0 && rows[i - 1].kind == kind {
                    i -= 1;
                }
                if let Some(k) = (i..j).find(|&k| rows[k].text == rows[j].text) {
                    rows[k].kind = RowKind::Context;
                    rows[j].kind = kind;
                    moved = true;
                }
            }
        }
    }
    hunks
}
