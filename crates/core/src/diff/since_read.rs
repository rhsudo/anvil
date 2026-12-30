//! What changed in a file since the reader read it, ported from the donor's `lib/since-review.ts`,
//! `lib/since-review-rebase.ts` and `lib/since-viewed.ts` (commits `ca2d84ab`, `d4d30e6c`, `ab2f91a0`).
//!
//! The change as it was read (from its fork point to the text read) is replayed onto today's fork point, and the result
//! is compared with today's text. What only the base changed is on both sides, so it drops out; what the author changed
//! since stays, in today's line numbers.
//!
//! It fails closed: whatever it can't tell is a `CantTell`, never "nothing changed". Not ported: the explanation's
//! sections, stacks and saved state. The donor plans a whole pull request from three patches; Anvil compares one file at
//! a time from its texts.

use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

/// A longer side is not compared.
pub const MAX_BYTES: usize = 250_000;
pub const MAX_LINES: usize = 20_000;
/// More lines added and removed than this in one comparison is too much to read line by line.
pub const MAX_EDITS: usize = 2_000;
/// One line diff stops here. `similar` then answers coarsely, so an answer this late is not used.
const DEADLINE: Duration = Duration::from_secs(2);

/// Why a file can't be compared with what was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CantTell {
    /// The commit that was read, or the one it started from, is no longer there.
    CommitGone,
    /// Where the reviewed commit left its base can't be read.
    NoForkPoint,
    /// The base and the change as read touch the same lines.
    Conflict,
    /// The file has another name than when it was read.
    Renamed,
    Binary,
    TooLarge,
    /// Marked Viewed before Anvil kept what was read.
    MarkedBefore,
    /// An uncommitted file that had changed on disk by the time it was marked.
    NotKept,
    /// A side couldn't be read now; the next try may work.
    Unreadable,
}

impl CantTell {
    const ALL: [Self; 9] = [
        Self::CommitGone,
        Self::NoForkPoint,
        Self::Conflict,
        Self::Renamed,
        Self::Binary,
        Self::TooLarge,
        Self::MarkedBefore,
        Self::NotKept,
        Self::Unreadable,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CommitGone => "commit-gone",
            Self::NoForkPoint => "no-fork-point",
            Self::Conflict => "conflict",
            Self::Renamed => "renamed",
            Self::Binary => "binary",
            Self::TooLarge => "too-large",
            Self::MarkedBefore => "marked-before",
            Self::NotKept => "not-kept",
            Self::Unreadable => "unreadable",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == name)
    }

    /// The reason, for the reader.
    pub fn why(self) -> &'static str {
        match self {
            Self::CommitGone => "The commit you read is gone.",
            Self::NoForkPoint => "Where the commit you reviewed left its base can't be read.",
            Self::Conflict => "The base changed the same lines as the change you read.",
            Self::Renamed => "The file was renamed since you read it.",
            Self::Binary => "The file is not text.",
            Self::TooLarge => "The file, or what changed in it, is too large to compare.",
            Self::MarkedBefore => "You marked files Viewed before Anvil kept what was read.",
            Self::NotKept => "The file had changed on disk when you marked it.",
            Self::Unreadable => "The file couldn't be read.",
        }
    }
}

/// A file as a change has it: its names, and its text where the change starts and ends (None: not there).
#[derive(Clone, Copy, Debug)]
pub struct Version<'a> {
    pub path: &'a str,
    pub previous: Option<&'a str>,
    pub base: Option<&'a str>,
    pub text: Option<&'a str>,
}

/// One run of lines changed since: `count` new lines from `start`, in place of `gone`. With no new lines, `gone` sat
/// right above line `start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: i64,
    pub count: i64,
    /// Without their line ends.
    pub gone: Vec<String>,
}

impl Change {
    /// Whether it falls in the new lines `first..=last`; lines removed right below the last one count.
    pub fn within(&self, first: i64, last: i64) -> bool {
        match self.count {
            0 => self.start >= first && self.start <= last + 1,
            n => self.start <= last && self.start + n > first,
        }
    }
}

/// Lines with their ends, so a line end or a missing last one is a difference of its own.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Refuses a text that can't be compared line by line. A replacement character stands for bytes that weren't UTF-8:
/// two different ones would look the same.
pub fn check(text: &str) -> Result<(), CantTell> {
    if text.contains(['\0', char::REPLACEMENT_CHARACTER]) {
        return Err(CantTell::Binary);
    }
    if text.len() > MAX_BYTES || text.lines().count() > MAX_LINES {
        return Err(CantTell::TooLarge);
    }
    Ok(())
}

/// The changed ranges of `new` against `old`: (old start, old length, new start, new length).
fn edits(old: &[&str], new: &[&str]) -> Result<Vec<(usize, usize, usize, usize)>, CantTell> {
    let deadline = Instant::now() + DEADLINE;
    let ops = capture_diff_slices_deadline(Algorithm::Myers, old, new, Some(deadline));
    let out: Vec<_> = ops
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| {
            let (o, n) = (op.old_range(), op.new_range());
            (o.start, o.len(), n.start, n.len())
        })
        .collect();
    let count: usize = out.iter().map(|e| e.1 + e.3).sum();
    if count > MAX_EDITS || Instant::now() >= deadline {
        return Err(CantTell::TooLarge);
    }
    Ok(out)
}

/// A three-way merge of lines. Where both sides change the same lines, or lines next to each other, they must make the
/// same change: stricter than Git, as a doubt is a conflict.
fn merge<'a>(
    base: &[&'a str],
    ours: &[&'a str],
    theirs: &[&'a str],
) -> Result<Vec<&'a str>, CantTell> {
    struct Region<'l, 'a> {
        start: usize,
        end: usize,
        lines: &'l [&'a str],
        ours: bool,
    }
    let mut all = Vec::new();
    for (side, ours) in [(ours, true), (theirs, false)] {
        for (start, len, new, count) in edits(base, side)? {
            all.push(Region {
                start,
                end: start + len,
                lines: &side[new..new + count],
                ours,
            });
        }
    }
    all.sort_by_key(|r| (r.start, r.end));
    let mut out = Vec::new();
    let (mut at, mut i) = (0, 0);
    while i < all.len() {
        let (first, start, mut end) = (i, all[i].start, all[i].end);
        i += 1;
        while i < all.len() && all[i].start <= end {
            end = end.max(all[i].end);
            i += 1;
        }
        let group = &all[first..i];
        // One side's changes applied to the group's lines; None when it has none here.
        let applied = |ours: bool| {
            let mut from = start;
            let mut lines = Vec::new();
            for r in group.iter().filter(|r| r.ours == ours) {
                lines.extend_from_slice(&base[from..r.start]);
                lines.extend_from_slice(r.lines);
                from = r.end;
            }
            lines.extend_from_slice(&base[from..end]);
            group.iter().any(|r| r.ours == ours).then_some(lines)
        };
        out.extend_from_slice(&base[at..start]);
        match (applied(true), applied(false)) {
            (Some(a), Some(b)) if a != b => return Err(CantTell::Conflict),
            (Some(lines), _) | (None, Some(lines)) => out.extend(lines),
            (None, None) => {}
        }
        at = end;
    }
    out.extend_from_slice(&base[at..]);
    Ok(out)
}

/// What changed from the file as `read` to the file `now`, in today's lines, without what only the base changed. Empty:
/// nothing did.
pub fn since_read(read: Version, now: Version) -> Result<Vec<Change>, CantTell> {
    if (read.path, read.previous) != (now.path, now.previous) {
        return Err(CantTell::Renamed);
    }
    for text in [read.base, read.text, now.base, now.text]
        .into_iter()
        .flatten()
    {
        check(text)?;
    }
    // Deleted when it was read and deleted now: what the base did to it meanwhile is not the author's.
    if read.text.is_none() && now.text.is_none() {
        return Ok(vec![]);
    }
    let merged;
    let expected: Vec<&str> = if read.base == now.base {
        lines(read.text.unwrap_or_default())
    } else if read.base == read.text {
        lines(now.base.unwrap_or_default())
    } else {
        // A file missing on one side alone has no lines in common to replay onto.
        let (Some(base), Some(text), Some(moved)) = (read.base, read.text, now.base) else {
            return Err(CantTell::Conflict);
        };
        merged = (lines(base), lines(text), lines(moved));
        merge(&merged.0, &merged.1, &merged.2)?
    };
    let after = lines(now.text.unwrap_or_default());
    let changes = edits(&expected, &after)?;
    // An empty file that came or went has no lines to show for it.
    let there = match read.base == now.base || read.base != read.text {
        true => read.text.is_some(),
        false => now.base.is_some(),
    };
    if changes.is_empty() && there != now.text.is_some() {
        return Ok(vec![Change {
            start: 1,
            count: 0,
            gone: vec![],
        }]);
    }
    Ok(changes
        .into_iter()
        .map(|(old, len, new, count)| Change {
            start: new as i64 + 1,
            count: count as i64,
            gone: expected[old..old + len]
                .iter()
                .map(|l| l.trim_end_matches(['\n', '\r']).to_owned())
                .collect(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version<'a>(base: &'a str, text: &'a str) -> Version<'a> {
        Version {
            path: "a.txt",
            previous: None,
            base: Some(base),
            text: Some(text),
        }
    }

    fn change(start: i64, count: i64, gone: &[&str]) -> Change {
        Change {
            start,
            count,
            gone: gone.iter().map(|l| l.to_string()).collect(),
        }
    }

    const BASE: &str = "1\n2\n3\n4\n5\n6\n7\n8\n";
    /// The change as read: line 2.
    const READ: &str = "1\ntwo\n3\n4\n5\n6\n7\n8\n";

    #[test]
    fn the_same_change_on_the_same_base_changed_nothing() {
        assert_eq!(
            since_read(version(BASE, READ), version(BASE, READ)),
            Ok(vec![])
        );
    }

    #[test]
    fn what_the_author_changed_since_is_in_todays_lines() {
        let now = "0\n1\ntwo\n3\n4\n5\n6\nseven\n8\n";
        assert_eq!(
            since_read(version(BASE, READ), version(BASE, now)),
            Ok(vec![change(1, 1, &[]), change(8, 1, &["7"])])
        );
    }

    #[test]
    fn what_only_the_base_changed_drops_out() {
        let base = "0\n1\n2\n3\n4\n5\n6\n7\nEIGHT\n";
        let same = "0\n1\ntwo\n3\n4\n5\n6\n7\nEIGHT\n";
        assert_eq!(
            since_read(version(BASE, READ), version(base, same)),
            Ok(vec![])
        );
        let more = "0\n1\ntwo\n3\n4\nfive\n6\n7\nEIGHT\n";
        assert_eq!(
            since_read(version(BASE, READ), version(base, more)),
            Ok(vec![change(6, 1, &["5"])])
        );
    }

    #[test]
    fn a_replay_that_conflicts_cant_be_told() {
        for base in ["1\nTWO\n3\n4\n5\n6\n7\n8\n", "1\n2\nthree\n4\n5\n6\n7\n8\n"] {
            assert_eq!(
                since_read(version(BASE, READ), version(base, READ)),
                Err(CantTell::Conflict),
                "{base}"
            );
        }
        // The base took the very change that was read: nothing is left of it, and nothing is new.
        assert_eq!(
            since_read(version(BASE, READ), version(READ, READ)),
            Ok(vec![])
        );
        // Gone from the base, still in the change.
        let gone = Version {
            base: None,
            ..version(BASE, READ)
        };
        assert_eq!(
            since_read(version(BASE, READ), gone),
            Err(CantTell::Conflict)
        );
    }

    #[test]
    fn a_rename_since_cant_be_told_and_one_read_before_can() {
        let renamed = |text| Version {
            path: "b.txt",
            previous: Some("a.txt"),
            ..version(BASE, text)
        };
        assert_eq!(
            since_read(version(BASE, READ), renamed(READ)),
            Err(CantTell::Renamed)
        );
        assert_eq!(since_read(renamed(READ), renamed(READ)), Ok(vec![]));
    }

    #[test]
    fn a_file_too_large_or_not_text_cant_be_told() {
        let large = "x".repeat(MAX_BYTES + 1);
        let long = "x\n".repeat(MAX_LINES + 1);
        let edited: String = (0..MAX_EDITS).map(|i| format!("{i}!\n")).collect();
        for text in [&large, &long, &edited] {
            assert_eq!(
                since_read(version(BASE, READ), version(BASE, text)),
                Err(CantTell::TooLarge)
            );
        }
        for text in ["a\0b", "a\u{fffd}b"] {
            assert_eq!(
                since_read(version(BASE, text), version(BASE, text)),
                Err(CantTell::Binary)
            );
        }
    }

    #[test]
    fn a_change_taken_back_is_the_lines_as_they_were_read() {
        assert_eq!(
            since_read(version(BASE, READ), version(BASE, BASE)),
            Ok(vec![change(2, 1, &["two"])])
        );
        let added = "1\n2\n3\nadded\n4\n5\n6\n7\n8\n";
        let back = since_read(version(BASE, added), version(BASE, BASE)).unwrap();
        assert_eq!(back, vec![change(4, 0, &["added"])]);
        // Lines removed right below a hunk's last line are in it.
        assert!(back[0].within(1, 3) && back[0].within(4, 6));
        assert!(!back[0].within(5, 8) && !back[0].within(1, 2));
    }

    #[test]
    fn a_file_added_or_deleted_since_is_all_changed() {
        let none = Version {
            text: None,
            ..version(BASE, "")
        };
        let gone = since_read(version(BASE, READ), none).unwrap();
        assert_eq!((gone.len(), gone[0].gone.len()), (1, 8));
        let back = since_read(none, version(BASE, READ)).unwrap();
        assert_eq!((back.len(), back[0].count), (1, 8));
        assert_eq!(since_read(none, version(BASE, "")).unwrap().len(), 1);
    }

    #[test]
    fn a_file_still_deleted_is_unchanged_whatever_the_base_did_to_it() {
        let deleted = |base| Version {
            text: None,
            ..version(base, "")
        };
        assert_eq!(since_read(deleted(BASE), deleted(READ)), Ok(vec![]));
        // Back since, on a base that moved: not told.
        assert_eq!(
            since_read(deleted(BASE), version(READ, READ)),
            Err(CantTell::Conflict)
        );
    }

    #[test]
    fn a_line_end_that_changed_is_a_change() {
        let crlf = READ.replace('\n', "\r\n");
        for text in [crlf.as_str(), READ.trim_end()] {
            assert_ne!(
                since_read(version(BASE, READ), version(BASE, text)),
                Ok(vec![])
            );
        }
    }

    #[test]
    fn every_reason_reads_back_by_its_name() {
        for c in CantTell::ALL {
            assert_eq!(CantTell::parse(c.as_str()), Some(c));
        }
    }
}
