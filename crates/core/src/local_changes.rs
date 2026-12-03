//! What a local review compares (G14), from the donor's `lib/local-work-base.ts` and the pure parts of
//! `src/local-work-changes.ts`. The donor had two scopes (Branch, Uncommitted); Anvil has six modes, the user's choice
//! from Plannotator's list. Not ported: the PR base kind and `openPrForBranch` (no Forgejo link in G14).

/// A compare mode, as the reader picks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Everything since the branch left its base: committed, uncommitted and untracked.
    All,
    /// The branch's commits only (the PR view).
    Committed,
    /// Everything since the last commit, untracked included.
    Uncommitted,
    Staged,
    /// Not yet staged, untracked included.
    Unstaged,
    LastCommit,
}

pub const MODES: [Mode; 6] = [
    Mode::All,
    Mode::Committed,
    Mode::Uncommitted,
    Mode::Staged,
    Mode::Unstaged,
    Mode::LastCommit,
];

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::All => "all",
            Mode::Committed => "committed",
            Mode::Uncommitted => "uncommitted",
            Mode::Staged => "staged",
            Mode::Unstaged => "unstaged",
            Mode::LastCommit => "last-commit",
        }
    }
    /// Empty is the default, All changes.
    pub fn parse(s: &str) -> Option<Mode> {
        if s.is_empty() {
            return Some(Mode::All);
        }
        MODES.into_iter().find(|m| m.name() == s)
    }
    pub fn label(self) -> &'static str {
        match self {
            Mode::All => "All changes",
            Mode::Committed => "Committed",
            Mode::Uncommitted => "Uncommitted",
            Mode::Staged => "Staged",
            Mode::Unstaged => "Unstaged",
            Mode::LastCommit => "Last commit",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Mode::All => {
                "Everything since your branch split from its base: committed, uncommitted and untracked"
            }
            Mode::Committed => "Everything you've committed on this branch (the PR view)",
            Mode::Uncommitted => "Everything you've changed since your last commit",
            Mode::Staged => "Only changes you've staged for commit",
            Mode::Unstaged => "Only changes you haven't staged yet",
            Mode::LastCommit => "Your last commit against its parent",
        }
    }
    /// Whether the mode starts from the branch's base (the base menu applies).
    pub fn uses_base(self) -> bool {
        matches!(self, Mode::All | Mode::Committed)
    }
}

/// Where one side of a local diff is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rev {
    Commit(String),
    Index,
    WorkTree,
}

/// The two sides a mode compares. `from` is the commit it starts from: the merge base for All and Committed, HEAD
/// for Uncommitted and Staged, HEAD's parent for Last commit (the empty tree when there is none). `head` is HEAD's
/// commit (the empty tree on an unborn branch).
pub fn sides(mode: Mode, from: &str, head: &str) -> (Rev, Rev) {
    let c = |s: &str| Rev::Commit(s.to_string());
    match mode {
        Mode::All | Mode::Uncommitted => (c(from), Rev::WorkTree),
        Mode::Committed | Mode::LastCommit => (c(from), c(head)),
        Mode::Staged => (c(from), Rev::Index),
        Mode::Unstaged => (Rev::Index, Rev::WorkTree),
    }
}

/// Whether untracked files belong to the comparison (its new side is the working tree).
pub fn takes_untracked(mode: Mode) -> bool {
    matches!(mode, Mode::All | Mode::Uncommitted | Mode::Unstaged)
}

/// `git diff` arguments (after `diff` and the patch options) for two sides.
pub fn diff_args(before: &Rev, after: &Rev) -> Vec<String> {
    match (before, after) {
        (Rev::Commit(a), Rev::WorkTree) => vec![a.clone()],
        (Rev::Commit(a), Rev::Commit(b)) => vec![a.clone(), b.clone()],
        (Rev::Commit(a), Rev::Index) => vec!["--cached".into(), a.clone()],
        _ => vec![],
    }
}

/// The same file-count limit as a PR's file list.
pub const LOCAL_FILE_LIMIT: usize = 3000;

/// A branch or remote-tracking name Git accepts (`git check-ref-format`) and no Git command can read as an option or
/// a range.
pub fn valid_ref_name(text: &str) -> bool {
    if text.is_empty() || text.len() > 255 || text == "@" {
        return false;
    }
    if text.starts_with('-') || text.starts_with('/') || text.ends_with('/') || text.ends_with('.')
    {
        return false;
    }
    if text.contains("..") || text.contains("@{") || text.contains("//") {
        return false;
    }
    if text
        .chars()
        .any(|c| (c as u32) <= 0x20 || c == '\x7f' || "~^:?*[\\".contains(c))
    {
        return false;
    }
    text.split('/')
        .all(|p| !p.starts_with('.') && !p.ends_with(".lock"))
}

/// A commit name the base menu takes: 7 to 64 hex digits (SHA-1 or SHA-256).
pub fn valid_sha(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// The review's title: what is compared, in words ("feature-x vs main", "Uncommitted on main").
pub fn local_subject(mode: Mode, branch: &str, base: &str) -> String {
    match mode {
        Mode::All => format!("{branch} vs {base}"),
        Mode::Committed => format!("{branch} vs {base} (committed)"),
        _ => format!("{} on {branch}", mode.label()),
    }
}

/// The hunk Git writes for a new text file: every line added. None for an empty, binary or non-UTF-8 file.
pub fn new_file_patch(bytes: &[u8]) -> (Option<String>, u32) {
    if bytes.is_empty() || bytes.contains(&0) {
        return (None, 0);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return (None, 0);
    };
    let ends = text.ends_with('\n');
    let body = if ends { &text[..text.len() - 1] } else { text };
    let lines: Vec<&str> = body.split('\n').collect();
    let range = if lines.len() == 1 {
        String::new()
    } else {
        format!(",{}", lines.len())
    };
    let added: Vec<String> = lines.iter().map(|l| format!("+{l}")).collect();
    let tail = if ends {
        ""
    } else {
        "\n\\ No newline at end of file"
    };
    (
        Some(format!("@@ -0,0 +1{range} @@\n{}{tail}", added.join("\n"))),
        lines.len() as u32,
    )
}

/// An untracked file as `git diff` would write it, so it parses with the rest of the diff. A binary file says so.
pub fn untracked_diff(path: &str, bytes: &[u8]) -> String {
    let head = format!("diff --git a/{path} b/{path}\nnew file mode 100644\n");
    match new_file_patch(bytes) {
        (Some(hunk), _) => format!("{head}--- /dev/null\n+++ b/{path}\n{hunk}\n"),
        (None, _) if bytes.is_empty() => head,
        (None, _) => format!("{head}Binary files /dev/null and b/{path} differ\n"),
    }
}
