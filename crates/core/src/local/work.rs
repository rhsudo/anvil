//! Local work (G14), from the donor's `lib/local-work.ts`: the worktrees of each local repository and their state, as
//! Git reports them. Pure: the server runs Git and hands these parsers its output. Not ported: hiding a worktree
//! (`worktreeKey`, `hidden`) and `reposWithoutClone` (repositories are added by folder).

use serde::{Deserialize, Serialize};

/// One record of `git worktree list --porcelain [-z]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeListEntry {
    pub path: String,
    /// The checked-out commit; absent for a bare repository or an unreadable HEAD.
    pub head: Option<String>,
    /// Short branch name; absent when detached.
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    /// The reason when locked ("" when none was given).
    pub locked: Option<String>,
    /// The reason when Git would prune it (its folder is gone).
    pub prunable: Option<String>,
}

/// What `git status --porcelain=v2 --branch [-z]` says about one worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeStatus {
    pub oid: Option<String>,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    /// Tracked paths with staged or unstaged changes, conflicts included.
    pub changed: u32,
    /// Untracked entries; an untracked folder counts once.
    pub untracked: u32,
    pub conflicted: u32,
}

/// HEAD against the repository's base: commits only on HEAD, and only on the base.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseCount {
    pub base_ref: String,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalWorktree {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// The repository's own checkout (the first record of `git worktree list`).
    pub main: bool,
    pub detached: bool,
    pub locked: Option<String>,
    pub prunable: Option<String>,
    pub status: Option<WorktreeStatus>,
    pub base: Option<BaseCount>,
    /// Why the status could not be read.
    pub error: Option<String>,
    /// Last activity, ms since the epoch (`last_activity`).
    pub activity: Option<i64>,
    /// Inside the main checkout and ignored by its `.gitignore` (`.worktrees/…`).
    pub ignored: bool,
}

fn fields_of(output: &str) -> Vec<&str> {
    if output.contains('\0') {
        output.split('\0').collect()
    } else {
        output.split('\n').collect()
    }
}

/// Parses `git worktree list --porcelain`, with or without `-z`. Records are separated by an empty field.
pub fn parse_worktree_list(output: &str) -> Vec<WorktreeListEntry> {
    let mut entries: Vec<WorktreeListEntry> = vec![];
    let mut open = false;
    for field in fields_of(output) {
        if field.is_empty() {
            open = false;
            continue;
        }
        let (key, value) = field.split_once(' ').unwrap_or((field, ""));
        if key == "worktree" {
            entries.push(WorktreeListEntry {
                path: value.into(),
                ..Default::default()
            });
            open = true;
            continue;
        }
        let Some(current) = entries.last_mut().filter(|_| open) else {
            continue;
        };
        match key {
            "HEAD" => current.head = Some(value.into()),
            "branch" => current.branch = Some(value.trim_start_matches("refs/heads/").into()),
            "bare" => current.bare = true,
            "detached" => current.detached = true,
            "locked" => current.locked = Some(value.into()),
            "prunable" => current.prunable = Some(value.into()),
            _ => {}
        }
    }
    entries
}

/// Parses `git status --porcelain=v2 --branch`, with or without `-z`.
pub fn parse_status(output: &str) -> WorktreeStatus {
    let mut s = WorktreeStatus::default();
    let z = output.contains('\0');
    let fields = fields_of(output);
    let mut i = 0;
    while i < fields.len() {
        let field = fields[i];
        i += 1;
        if field.is_empty() {
            continue;
        }
        if let Some(header) = field.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" if value != "(initial)" => s.oid = Some(value.into()),
                "branch.head" if value != "(detached)" => s.branch = Some(value.into()),
                "branch.upstream" => s.upstream = Some(value.into()),
                "branch.ab" => {
                    let mut parts = value.split(' ');
                    let ahead = parts.next().and_then(|a| a.strip_prefix('+')?.parse().ok());
                    let behind = parts.next().and_then(|b| b.strip_prefix('-')?.parse().ok());
                    if let (Some(a), Some(b)) = (ahead, behind) {
                        s.ahead = Some(a);
                        s.behind = Some(b);
                    }
                }
                _ => {}
            }
            continue;
        }
        match field.as_bytes()[0] {
            b'1' => s.changed += 1,
            b'2' => {
                s.changed += 1;
                // With -z, a rename's original path is the next field.
                if z {
                    i += 1;
                }
            }
            b'u' => {
                s.changed += 1;
                s.conflicted += 1;
            }
            b'?' => s.untracked += 1,
            _ => {}
        }
    }
    s
}

/// Parses `git rev-list --left-right --count <base>...HEAD`: (behind, ahead).
pub fn parse_left_right(output: &str) -> Option<(u32, u32)> {
    let mut parts = output.split_whitespace();
    let behind = parts.next()?.parse().ok()?;
    let ahead = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((behind, ahead))
}

/// Commits not pushed anywhere: ahead of the upstream when there is one with a count, else ahead of the base.
pub fn unpushed_count(w: &LocalWorktree) -> Option<u32> {
    if let Some(s) = &w.status
        && s.upstream.is_some()
        && s.ahead.is_some()
    {
        return s.ahead;
    }
    w.base.as_ref().map(|b| b.ahead)
}

pub fn uncommitted_count(w: &LocalWorktree) -> u32 {
    w.status.as_ref().map_or(0, |s| s.changed + s.untracked)
}

/// Work in progress: uncommitted changes, unpushed commits, or a status that could not be read.
pub fn is_active(w: &LocalWorktree) -> bool {
    w.error.is_some() || uncommitted_count(w) > 0 || unpushed_count(w).unwrap_or(0) > 0
}

/// The name a worktree goes by: its branch, else its folder.
pub fn worktree_label(w: &LocalWorktree) -> String {
    if let Some(b) = w
        .branch
        .as_ref()
        .or(w.status.as_ref().and_then(|s| s.branch.as_ref()))
    {
        return b.clone();
    }
    w.path
        .split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or(&w.path)
        .to_string()
}

/// "3 unpushed · 2 uncommitted", or "" for a clean worktree.
pub fn worktree_summary(w: &LocalWorktree) -> String {
    let mut parts = vec![];
    let unpushed = unpushed_count(w).unwrap_or(0);
    let uncommitted = uncommitted_count(w);
    if unpushed > 0 {
        parts.push(format!("{unpushed} unpushed"));
    }
    if uncommitted > 0 {
        parts.push(format!("{uncommitted} uncommitted"));
    }
    if let Some(c) = w.status.as_ref().map(|s| s.conflicted).filter(|c| *c > 0) {
        parts.push(format!("{c} conflicted"));
    }
    parts.join(" · ")
}

/// States worth a word beside the name.
pub fn worktree_states(w: &LocalWorktree) -> Vec<&'static str> {
    let mut out = vec![];
    if w.error.is_some() {
        out.push("unavailable");
    }
    if w.detached {
        out.push("detached");
    }
    if w.locked.is_some() {
        out.push("locked");
    }
    out
}

/// The latest known of the HEAD commit's time, the index's modification time and the changed paths' times.
pub fn last_activity(
    commit: Option<i64>,
    index: Option<i64>,
    paths: &[Option<i64>],
) -> Option<i64> {
    [commit, index]
        .into_iter()
        .chain(paths.iter().copied())
        .flatten()
        .filter(|t| *t > 0)
        .max()
}

/// The paths `git status --porcelain=v2 -z` lists as changed, conflicted or untracked, at most `cap`, in its order. A
/// rename lists its new path.
pub fn status_paths(output: &str, cap: usize) -> Vec<String> {
    let fields: Vec<&str> = output.split('\0').collect();
    let mut paths = vec![];
    let mut i = 0;
    let rest = |f: &str, skip: usize| f.splitn(skip + 1, ' ').nth(skip).unwrap_or("").to_string();
    while i < fields.len() && paths.len() < cap {
        let f = fields[i];
        i += 1;
        if f.is_empty() || f.starts_with("# ") {
            continue;
        }
        match f.as_bytes()[0] {
            b'1' => paths.push(rest(f, 8)),
            b'2' => {
                paths.push(rest(f, 9));
                i += 1;
            }
            b'u' => paths.push(rest(f, 10)),
            b'?' => paths.push(f[2..].to_string()),
            _ => {}
        }
    }
    paths.retain(|p| !p.is_empty());
    paths
}

fn segments(v: &str) -> Vec<&str> {
    v.split(['/', '\\']).filter(|s| !s.is_empty()).collect()
}

/// A worktree row's name: its folder relative to the folder holding the main checkout, else the full path. An AI
/// review's checkout (`<temp>/anvil-review-<name>-<random>/checkout`) says whose it is.
pub fn worktree_folder_label(worktree: &str, checkout: &str) -> String {
    let clone = segments(checkout);
    let folder = segments(worktree);
    if let [.., review, "checkout"] = folder.as_slice()
        && let Some((name, _random)) = review
            .strip_prefix("anvil-review-")
            .and_then(|r| r.rsplit_once('-'))
    {
        return format!("AI review of {name} (removed when the review ends)");
    }
    let parent = &clone[..clone.len().saturating_sub(1)];
    if folder.len() > parent.len() && folder.starts_with(parent) {
        folder[parent.len()..].join("/")
    } else {
        worktree.to_string()
    }
}

/// How many worktrees a repository lists before "N more".
pub const RECENT_WORKTREES: usize = 5;

#[derive(Debug, Default)]
pub struct WorktreeList {
    pub recent: Vec<LocalWorktree>,
    pub more: Vec<LocalWorktree>,
    /// Left out because Git ignores their folder in the checkout.
    pub ignored: usize,
}

/// One repository's list: newest activity first; on a tie work in progress, then the main checkout, then by name.
/// The `limit` most recent show and the rest fold; detached worktrees always fold. The open worktree always shows.
/// Prunable ones (folder gone) are left out.
pub fn list_worktrees(
    worktrees: &[LocalWorktree],
    checkout: &str,
    open: Option<&str>,
    show_ignored: bool,
    limit: usize,
) -> WorktreeList {
    let mut list = WorktreeList::default();
    let mut listed: Vec<&LocalWorktree> = vec![];
    for w in worktrees {
        if w.prunable.is_some() {
            continue;
        }
        let is_open = Some(w.path.as_str()) == open;
        if !is_open && w.ignored && !show_ignored {
            list.ignored += 1;
            continue;
        }
        listed.push(w);
    }
    let name = |w: &LocalWorktree| worktree_folder_label(&w.path, checkout);
    listed.sort_by(|a, b| {
        b.activity
            .unwrap_or(0)
            .cmp(&a.activity.unwrap_or(0))
            .then(is_active(b).cmp(&is_active(a)))
            .then(b.main.cmp(&a.main))
            .then(name(a).cmp(&name(b)))
            .then(a.path.cmp(&b.path))
    });
    for w in listed {
        let is_open = Some(w.path.as_str()) == open;
        if is_open || (!w.detached && list.recent.len() < limit) {
            list.recent.push(w.clone());
        } else {
            list.more.push(w.clone());
        }
    }
    list
}

/// The host and repository path a remote URL points at (`git@host:o/r.git`, `ssh://git@host:22/o/r`,
/// `https://host/o/r`), without a port, user or `.git`; `None` for a local path (G14b: a PR's checkout).
pub fn remote_repo(url: &str) -> Option<(String, String)> {
    let url = url.trim().trim_end_matches('/');
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        // scp-like `user@host:path`: a colon before any slash.
        None => {
            let (host, path) = url.split_once(':')?;
            if host.contains('/') {
                return None;
            }
            (host, path)
        }
    };
    let host = host
        .rsplit('@')
        .next()?
        .split(':')
        .next()?
        .to_ascii_lowercase();
    let path = path
        .trim_matches('/')
        .trim_end_matches(".git")
        .trim_matches('/');
    (!host.is_empty() && !path.is_empty()).then(|| (host, path.to_string()))
}
