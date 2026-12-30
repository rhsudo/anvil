//! Ported from the donor's `lib/diff-files.ts`: a whole `git diff` split into changed files.
//!
//! Approach from quarterdeck's unified-diff parser (used with permission, as the donor notes). Quoted
//! paths are decoded, including the octal escapes git writes for non-ASCII bytes, and `---`/`+++` paths lose git's
//! trailing tab.

use serde::{Deserialize, Serialize};

/// The line that starts each file's section of a `git diff`.
const FILE_HEADER: &str = "diff --git ";
/// The path git writes for the missing side of an added or deleted file.
const NO_FILE: &str = "/dev/null";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Added,
    #[default]
    Modified,
    Deleted,
    Renamed,
}

impl FileStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Added, Self::Modified, Self::Deleted, Self::Renamed]
            .into_iter()
            .find(|s| s.as_str() == name)
    }
}

/// A changed file shaped like the donor's PR files list entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub sha: Option<String>,
    pub filename: String,
    pub status: FileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub previous_filename: Option<String>,
    /// From the first hunk header on; absent for binary files, mode changes and pure renames.
    pub patch: Option<String>,
    /// git wrote `Binary files … differ` for it.
    pub binary: bool,
    /// A rename's or copy's `similarity index N%`: 100 when the content is the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u8>,
}

fn escape(c: char) -> Option<u8> {
    Some(match c {
        'a' => 7,
        'b' => 8,
        't' => 9,
        'n' => 10,
        'v' => 11,
        'f' => 12,
        'r' => 13,
        '"' => 34,
        '\\' => 92,
        _ => return None,
    })
}

/// A path as git writes it. A quoted path has C escapes; `\ooo` octal escapes are bytes, so a run of them spells one
/// UTF-8 character. Returns the decoded path and the text after it.
fn read_path(text: &str) -> Option<(String, &str)> {
    let Some(body) = text.strip_prefix('"') else {
        return Some((text.to_string(), ""));
    };
    let mut bytes = Vec::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((String::from_utf8_lossy(&bytes).into_owned(), &body[i + 1..])),
            '\\' => {
                let rest = &body[i + 1..];
                let octal = rest
                    .get(..3)
                    .filter(|d| d.bytes().all(|b| (b'0'..=b'7').contains(&b)));
                if let Some(digits) = octal {
                    bytes.push(u8::from_str_radix(digits, 8).ok()?);
                    chars.nth(2);
                } else {
                    bytes.push(escape(chars.next()?.1)?);
                }
            }
            _ => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    None
}

/// A whole `rename from`, `---` or similar value: quoted or not, without git's trailing tab.
fn unquote(text: &str) -> String {
    let value = text.strip_suffix('\t').unwrap_or(text);
    if value.starts_with('"')
        && let Some((path, _)) = read_path(value)
    {
        return path;
    }
    value.to_string()
}

/// The path of a `---`/`+++` line without its `a/`/`b/` prefix; `None` for `/dev/null`.
fn side_path(text: &str, prefix: &str) -> Option<String> {
    let path = unquote(text);
    if path == NO_FILE {
        return None;
    }
    Some(
        path.strip_prefix(prefix)
            .map(str::to_string)
            .unwrap_or(path),
    )
}

/// The two paths of `diff --git a/OLD b/NEW`. Unquoted paths with spaces are ambiguous, so when the halves differ
/// the split that gives two equal paths wins (the common unchanged-path case), else the first ` b/`.
fn header_paths(line: &str) -> Option<(String, String)> {
    let paths = &line[FILE_HEADER.len()..];
    if paths.starts_with('"') {
        let (old, rest) = read_path(paths)?;
        let old = old.strip_prefix("a/")?.to_string();
        let next = unquote(rest.trim_start());
        return Some((old, next.strip_prefix("b/")?.to_string()));
    }
    let rest = paths.strip_prefix("a/")?;
    if let Some(quoted) = rest.find(" \"b/") {
        let (next, _) = read_path(&rest[quoted + 1..])?;
        return Some((rest[..quoted].to_string(), next.get(2..)?.to_string()));
    }
    if rest.len() > 3 {
        let half = (rest.len() - 3) / 2;
        if half > 0
            && rest.get(half..half + 3) == Some(" b/")
            && rest.get(..half) == rest.get(half + 3..)
        {
            return Some((rest[..half].to_string(), rest[half + 3..].to_string()));
        }
    }
    let split = rest.find(" b/")?;
    Some((rest[..split].to_string(), rest[split + 3..].to_string()))
}

/// The blob after the change in `index OLD..NEW [mode]`; `None` when it is all zeros (the file was deleted).
fn new_blob(value: &str) -> Option<String> {
    let blob = value.split_whitespace().next()?.split("..").nth(1)?;
    let hex = !blob.is_empty() && blob.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && !blob.bytes().all(|b| b == b'0')).then(|| blob.to_ascii_lowercase())
}

#[derive(PartialEq)]
enum Kind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
}

/// The file one section describes; `None` when no path can be read.
fn file_of(section: &[&str]) -> Option<ChangedFile> {
    let first_hunk = section
        .iter()
        .position(|l| l.starts_with("@@"))
        .unwrap_or(section.len());
    let (mut kind, mut old_path, mut new_path, mut blob, mut binary, mut similarity) =
        (Kind::Modified, None, None, None, false, None);
    // Extended headers say how the file changed; lines not read here (modes) change nothing.
    for line in &section[1..first_hunk] {
        if let Some(v) = line.strip_prefix("similarity index ") {
            similarity = v.strip_suffix('%').and_then(|n| n.parse().ok());
        } else if line.starts_with("new file mode") {
            kind = Kind::Added;
        } else if line.starts_with("deleted file mode") {
            kind = Kind::Deleted;
        } else if let Some(v) = line.strip_prefix("rename from ") {
            (kind, old_path) = (Kind::Renamed, Some(unquote(v)));
        } else if let Some(v) = line.strip_prefix("rename to ") {
            (kind, new_path) = (Kind::Renamed, Some(unquote(v)));
        } else if let Some(v) = line.strip_prefix("copy from ") {
            (kind, old_path) = (Kind::Copied, Some(unquote(v)));
        } else if let Some(v) = line.strip_prefix("copy to ") {
            (kind, new_path) = (Kind::Copied, Some(unquote(v)));
        } else if let Some(v) = line.strip_prefix("--- ") {
            old_path = old_path.or_else(|| side_path(v, "a/"));
        } else if let Some(v) = line.strip_prefix("+++ ") {
            new_path = new_path.or_else(|| side_path(v, "b/"));
        } else if let Some(v) = line.strip_prefix("index ") {
            blob = new_blob(v);
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            binary = true;
        }
    }
    let (header_old, header_new) = header_paths(section[0])?;
    let before = old_path.unwrap_or(header_old);
    let after = new_path.unwrap_or(header_new);
    let hunks = &section[first_hunk..];
    let additions = hunks.iter().filter(|l| l.starts_with('+')).count() as u32;
    let deletions = hunks.iter().filter(|l| l.starts_with('-')).count() as u32;
    let deleted = kind == Kind::Deleted;
    Some(ChangedFile {
        filename: if deleted { before.clone() } else { after },
        // A copy's source still exists, so the copy reads as a new file.
        status: match kind {
            Kind::Modified => FileStatus::Modified,
            Kind::Added | Kind::Copied => FileStatus::Added,
            Kind::Deleted => FileStatus::Deleted,
            Kind::Renamed => FileStatus::Renamed,
        },
        previous_filename: (kind == Kind::Renamed).then_some(before),
        additions,
        deletions,
        patch: (!hunks.is_empty()).then(|| hunks.join("\n")),
        sha: blob.filter(|_| !deleted),
        binary,
        similarity,
    })
}

/// A renamed file whose content did not change: git found it 100% similar, and the diff has no line of it. Ported from
/// the donor's `isUnchangedMove` (`lib/pr-changes.ts`), which compared the two fetched sides (text, image or LFS
/// pointer); git's similarity index says the same from the diff alone, for every kind of file.
pub fn is_unchanged_move(file: &ChangedFile) -> bool {
    file.status == FileStatus::Renamed
        && file.previous_filename.is_some()
        && file.additions == 0
        && file.deletions == 0
        && file.similarity == Some(100)
}

/// Splits a whole `git diff` into changed files shaped like the PR files list: the patch starts at the first hunk
/// header and is absent for binary files, mode changes and pure renames. Additions and deletions are counted from
/// the `+` and `-` lines. Blob SHAs are git's abbreviations.
pub fn files_of_unified_diff(diff: &str) -> Vec<ChangedFile> {
    // Only `\n` ends a line: a CR belongs to the content of CRLF files.
    let mut lines: Vec<&str> = diff.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut files = Vec::new();
    let mut section: Option<Vec<&str>> = None;
    for line in lines {
        if line.starts_with(FILE_HEADER) {
            if let Some(file) = section.take().as_deref().and_then(file_of) {
                files.push(file);
            }
            section = Some(vec![line]);
        } else if let Some(s) = section.as_mut() {
            s.push(line);
        }
    }
    if let Some(file) = section.as_deref().and_then(file_of) {
        files.push(file);
    }
    files
}
