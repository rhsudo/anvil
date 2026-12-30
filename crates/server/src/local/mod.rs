//! Local reviews (G14): a Git checkout reviewed without Forgejo. A review is one more source behind the PR reads
//! (`pr::Src::Local`): its diff, file texts and commits come from `git` here, run as a subprocess with the donor's
//! safety settings, so a repository's own config never runs a command (fsmonitor, external diff, textconv, hooks).
//!
//! The working tree and the index have no commit sha, so a review's "head" is a token: `worktree@<fingerprint>` or
//! `index@<fingerprint>`, which moves when files change on disk and keeps the PR caches honest.

pub mod causes;
pub mod checks;
pub mod cli_dirs;
pub mod code_index;
pub mod files;
pub mod goals;
pub mod held_up;
pub mod inbox;
pub mod issues;
pub mod ledger;
pub mod mcp;
pub mod merge;
pub mod notify;
pub mod proposals;
pub mod prs;
pub mod pty;
pub mod relay;
pub mod session_log;
pub mod session_tools;
pub mod spans;
pub mod stats;
pub mod terminals;
pub(crate) mod waits;

use std::path::{Component, Path};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::process::Command;

use anvil_core::diff::files::{ChangedFile, FileStatus, files_of_unified_diff};
use anvil_core::local::changes::{
    LOCAL_FILE_LIMIT, MODES, Mode, Rev, diff_args, local_subject, sides, takes_untracked,
    untracked_diff, valid_ref_name, valid_sha,
};
use anvil_core::local::secrets::{Status, privacy_reason, secret_name_reason};
use anvil_core::local::work::{
    BaseCount, LocalWorktree, RECENT_WORKTREES, WorktreeListEntry, last_activity, list_worktrees,
    parse_left_right, parse_status, parse_worktree_list, status_paths, uncommitted_count,
    worktree_folder_label, worktree_summary,
};
use anvil_core::pr::commits::PrCommit;
use anvil_core::workbench::ReviewMember;

use crate::actors::AppError;
use crate::proto::anvil::v1 as pb;
use crate::review::pr::Loaded;

/// Viewed marks and guides of local reviews are kept under this account, signed in to Forgejo or not.
pub(crate) const LOCAL_ACCOUNT: &str = "local";

const KEY_PREFIX: &str = "local:";
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
/// Untracked files larger than this list as binary: their text is not read into the diff.
const UNTRACKED_PATCH_BYTES: u64 = 1_000_000;
/// The commits list holds at most this many.
const COMMIT_LIMIT: usize = 250;

/// A local review: a worktree and what it compares. Validated on the way in (`local_ref`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRef {
    pub path: String,
    pub mode: String,
    pub base: String,
}

impl LocalRef {
    pub(crate) fn mode(&self) -> Mode {
        Mode::parse(&self.mode).unwrap_or(Mode::All)
    }
    /// The key the PR actor caches a review under, in place of `owner/name`.
    pub(crate) fn key(&self) -> String {
        format!(
            "{KEY_PREFIX}{}",
            serde_json::to_string(self).unwrap_or_default()
        )
    }
}

/// A review as the model queue's header names it: `repo#12`, or a local review's folder.
pub(crate) fn label(repo: &str, number: u64) -> String {
    match parse_key(repo) {
        Some(r) => Path::new(&r.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(r.path),
        None => format!("{repo}#{number}"),
    }
}

/// A local review's key; a Local PR's repository key (`forge::local::repo_key`, no mode) is not one.
pub(crate) fn review_key(repo: &str) -> Option<LocalRef> {
    parse_key(repo).filter(|r| !r.mode.is_empty())
}

/// A review key back into its ref; none for a Forgejo repository.
pub(crate) fn parse_key(repo: &str) -> Option<LocalRef> {
    serde_json::from_str(repo.strip_prefix(KEY_PREFIX)?).ok()
}

/// The ref a client sent, checked: an absolute folder, a known mode, a base Git cannot read as an option.
pub(crate) fn local_ref(r: &pb::LocalRef) -> Result<LocalRef, AppError> {
    let path = Path::new(&r.path);
    if r.path.is_empty() || !path.is_absolute() || r.path.contains('\0') || !path.is_dir() {
        return Err(AppError::Invalid(format!("{} is not a folder.", r.path)));
    }
    let mode = Mode::parse(&r.mode)
        .ok_or_else(|| AppError::Invalid(format!("Unknown compare mode {}.", r.mode)))?;
    if !r.base.is_empty() && !valid_ref_name(&r.base) && !valid_sha(&r.base) {
        return Err(AppError::Invalid(format!(
            "{} is not a branch or commit.",
            r.base
        )));
    }
    Ok(LocalRef {
        path: r.path.trim_end_matches('/').to_string(),
        mode: mode.name().into(),
        base: r.base.clone(),
    })
}

pub(crate) fn git_failed(args: &[&str], stderr: &[u8]) -> AppError {
    let line = anvil_core::local::remote::git_reason(&String::from_utf8_lossy(stderr));
    AppError::Precondition(format!(
        "git {} failed: {line}",
        args.iter().find(|a| !a.starts_with('-')).unwrap_or(&"")
    ))
}

/// Runs `git` in `cwd` with settings that keep a repository's config from running anything: no fsmonitor, no
/// hooks, no prompts, no optional locks, pathspecs taken literally, paths unquoted. `status` and `diff` (always the
/// first argument) never look for changes inside a nested repository, whose own config could name a program. An
/// inherited `GIT_DIR` and its kin are dropped so the folder decides the repository.
pub(crate) async fn git(cwd: &str, args: &[&str]) -> Result<Vec<u8>, AppError> {
    let out = git_output(cwd, args).await?;
    if !out.status.success() {
        return Err(git_failed(args, &out.stderr));
    }
    Ok(out.stdout)
}

/// As `git`, with its exit status and stderr for the caller to read.
pub(crate) async fn git_output(cwd: &str, args: &[&str]) -> Result<std::process::Output, AppError> {
    git_output_env(cwd, args, &[]).await
}

/// As `git`, with `GIT_INDEX_FILE` set to `index` (a temporary index, never the repository's own) and these variables
/// set on top: the command's trimmed output.
pub(crate) async fn git_with_index(
    cwd: &str,
    index: &std::path::Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> Result<String, AppError> {
    let index = index
        .to_str()
        .ok_or_else(|| AppError::Precondition("The temporary index's path is not UTF-8.".into()))?;
    let mut all = vec![("GIT_INDEX_FILE", index)];
    all.extend_from_slice(env);
    let out = git_output_env(cwd, args, &all).await?;
    if !out.status.success() {
        return Err(git_failed(args, &out.stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Git's mode for a repository inside another, as `ls-files --stage` and `ls-tree` print it.
pub(crate) const REPOSITORY: &str = "160000 ";

/// `git add --all` in `index`, with these flags, of `paths` (none: everything). For a nested repository the index already
/// has, `add` would run git inside it, with the programs its own config names: here only its current commit is recorded.
pub(crate) async fn add_all(
    cwd: &str,
    index: &std::path::Path,
    flags: &[&str],
    paths: &[&str],
    env: &[(&str, &str)],
) -> Result<(), AppError> {
    let list = [&["ls-files", "--stage", "-z", "--"], paths].concat();
    let staged = git_with_index(cwd, index, &list, env).await?;
    let nested: Vec<&str> = staged
        .split('\0')
        .filter(|e| e.starts_with(REPOSITORY))
        .filter_map(|e| Some(e.split_once('\t')?.1))
        .collect();
    let add = [&["add", "--all"], flags, &["--"]].concat();
    if nested.is_empty() {
        git_with_index(cwd, index, &[&add, paths].concat(), env).await?;
        return Ok(());
    }
    // Git's answer was read as UTF-8: a name that isn't would not be left out below.
    if nested
        .iter()
        .any(|p| p.contains(char::REPLACEMENT_CHARACTER))
    {
        return Err(AppError::Precondition(
            "A nested repository's path is not UTF-8.".into(),
        ));
    }
    let mut specs: Vec<String> = paths.iter().map(|p| format!(":(literal){p}")).collect();
    if paths.is_empty() {
        specs.push(":/".into());
    }
    specs.extend(nested.iter().map(|p| format!(":(top,exclude,literal){p}")));
    let mut args = vec!["--no-literal-pathspecs"];
    args.extend(add);
    args.extend(specs.iter().map(String::as_str));
    git_with_index(cwd, index, &args, env).await?;
    let record = [&["update-index", "--add", "--remove", "--"], &nested[..]].concat();
    git_with_index(cwd, index, &record, env).await?;
    Ok(())
}

async fn git_output_env(
    cwd: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> Result<std::process::Output, AppError> {
    let out = tokio::time::timeout(GIT_TIMEOUT, git_command(cwd, args, env).output())
        .await
        .map_err(|_| AppError::Precondition("Git took too long to answer.".into()))?
        .map_err(|e| AppError::Precondition(format!("Could not run git: {e}")))?;
    Ok(out)
}

/// The command `git` runs, for a caller that reads its output as it comes.
fn git_command(cwd: &str, args: &[&str], env: &[(&str, &str)]) -> Command {
    // A flag, not `-c diff.ignoreSubmodules`, which a session's `.gitmodules` overrides.
    let (sub, rest) = args.split_at(args.len().min(1));
    let ignore: &[&str] = match sub {
        ["status" | "diff"] => &["--ignore-submodules=dirty"],
        _ => &[],
    };
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "submodule.recurse=false",
            "-c",
            "diff.submodule=short",
            "-c",
            "merge.autoStash=false",
            "--no-optional-locks",
            "--literal-pathspecs",
        ])
        .args(sub)
        .args(ignore)
        .args(rest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        // A session can write `refs/replace`, which gives a commit's id another commit's files.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_EXTERNAL_DIFF",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        cmd.env_remove(v);
    }
    cmd.envs(env.iter().copied());
    // A reader's own SSH command wins; otherwise a fetch never waits on a passphrase prompt.
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    cmd
}

pub(crate) async fn git_text(cwd: &str, args: &[&str]) -> Result<String, AppError> {
    Ok(String::from_utf8_lossy(&git(cwd, args).await?)
        .trim_end()
        .to_string())
}

/// The commit a ref names, or none.
pub(crate) async fn commit_of(cwd: &str, rev: &str) -> Option<String> {
    let spec = format!("{rev}^{{commit}}");
    git_text(
        cwd,
        &["rev-parse", "--verify", "-q", "--end-of-options", &spec],
    )
    .await
    .ok()
    .filter(|s| !s.is_empty())
}

/// The tree that merging `theirs` into `ours` gives, or `None` when they conflict. No ref and no worktree is touched.
pub(crate) async fn merge_tree(
    repo: &str,
    ours: &str,
    theirs: &str,
) -> Result<Option<String>, AppError> {
    // A conflict exits 1 with nothing on stderr. Anything git says on stderr is a failure, even with exit 0: a tree it
    // could not read is left out of the result, and committing that would drop files.
    let args = ["merge-tree", "--write-tree", ours, theirs];
    let out = git_output(repo, &args).await?;
    if !out.stderr.is_empty() {
        return Err(git_failed(&args, &out.stderr));
    }
    if !out.status.success() {
        return Ok(None);
    }
    let tree = String::from_utf8_lossy(&out.stdout);
    Ok(Some(tree.lines().next().unwrap_or_default().to_owned()))
}

/// Fetches `branch` from origin into `refs/remotes/origin/<branch>`, which every worktree of the clone shares: no local
/// branch or checkout moves (no tags, no submodules, no gc).
pub(crate) async fn fetch_branch(cwd: &str, branch: &str) -> Result<(), AppError> {
    fetch_from(cwd, "origin", branch).await
}

/// `fetch_branch`, from the remote named `remote`.
pub(crate) async fn fetch_from(cwd: &str, remote: &str, branch: &str) -> Result<(), AppError> {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    git(
        cwd,
        &[
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
            "fetch",
            "--quiet",
            "--no-tags",
            "--recurse-submodules=no",
            remote,
            &refspec,
        ],
    )
    .await?;
    Ok(())
}

/// The repository's empty tree (SHA-1 or SHA-256, as the repository uses).
pub(crate) async fn empty_tree(cwd: &str) -> Result<String, AppError> {
    git_text(cwd, &["hash-object", "-t", "tree", "/dev/null"]).await
}

/// The folder's worktree top level.
pub(crate) async fn top_level(path: &str) -> Result<String, AppError> {
    git_text(path, &["rev-parse", "--show-toplevel"])
        .await
        .map_err(|_| AppError::Invalid(format!("{path} is not inside a Git repository.")))
}

/// What a default branch is called where no remote says.
pub(crate) const DEFAULT_BRANCHES: [&str; 4] = ["main", "master", "trunk", "develop"];

/// The default branch the base menu starts from: the remote's HEAD (`origin/main`), else the first of main, master,
/// trunk or develop that exists, remote-tracking first.
pub(crate) async fn default_branch(cwd: &str) -> Option<String> {
    let remotes = git_text(cwd, &["remote"]).await.unwrap_or_default();
    let mut remotes: Vec<&str> = remotes.lines().collect();
    remotes.sort_by_key(|r| *r != "origin");
    for r in &remotes {
        let head = format!("refs/remotes/{r}/HEAD");
        // In full: `--short` says `remotes/origin/main` once a branch or tag is called `origin/main` too.
        if let Ok(s) = git_text(cwd, &["symbolic-ref", "-q", &head]).await
            && let Some(name) = s.strip_prefix("refs/remotes/")
        {
            return Some(name.to_owned());
        }
    }
    for name in DEFAULT_BRANCHES {
        for candidate in remotes
            .iter()
            .map(|r| format!("{r}/{name}"))
            .chain([name.to_string()])
        {
            if commit_of(cwd, &candidate).await.is_some() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The default branch as a local branch: `origin/main` names `main`. Refused, naming the branch, when it has no
/// local branch here: a Local merge moves only the local one.
pub(crate) async fn local_default_branch(path: &str) -> Result<String, AppError> {
    let found = default_branch(path)
        .await
        .ok_or_else(|| AppError::Precondition("No default branch found here.".into()))?;
    // Never `found` itself: a branch called `origin/main` is not the default branch.
    let local = found.split_once('/').map_or(found.as_str(), |s| s.1);
    if prs::branch_sha(path, local).await.is_ok() {
        return Ok(local.to_owned());
    }
    Err(AppError::Precondition(format!(
        "{found} has no local branch here: create `{local}` from it (git branch {local} {found}) to work on Local."
    )))
}

/// What a review compares, worked out from the repository now.
pub(crate) struct Resolved {
    pub top: String,
    pub mode: Mode,
    /// The branch, or the folder for a detached HEAD.
    pub branch: String,
    /// HEAD is a branch (not detached).
    pub on_branch: bool,
    /// HEAD's commit; the empty tree on an unborn branch.
    pub head: String,
    /// The commit the diff starts from.
    pub from: String,
    /// The base in words, for the title: "origin/main", "a1b2c3d", "HEAD".
    pub base_label: String,
    /// The two sides as tokens `read_text` takes: a commit, `index@…` or `worktree@…`.
    pub before: String,
    pub after: String,
}

/// The merge base with the review's base (the reader's branch or commit, else the default branch): the commit All
/// changes and Committed start from, and the commits list's start.
async fn base_commit(
    top: &str,
    base: &str,
    head: Option<&str>,
) -> Result<(String, String), AppError> {
    let base = match base {
        "" => default_branch(top).await.ok_or_else(|| {
            AppError::Precondition(
                "No default branch found: pick a branch or commit to compare against.".into(),
            )
        })?,
        b => b.to_string(),
    };
    let Some(base_sha) = commit_of(top, &base).await else {
        return Err(AppError::Precondition(format!(
            "{base} is not a branch or commit here."
        )));
    };
    // An exact commit is compared as it is; a branch from where this branch left it.
    if valid_sha(&base) && base_sha.starts_with(&base.to_ascii_lowercase()) {
        return Ok((base_sha, base[..7.min(base.len())].to_string()));
    }
    let Some(head) = head else {
        return Ok((base_sha, base));
    };
    let mb = git_text(top, &["merge-base", &base_sha, head])
        .await
        .map_err(|_| {
            AppError::Precondition(format!("This branch shares no history with {base}."))
        })?;
    Ok((mb, base))
}

pub(crate) async fn resolve(r: &LocalRef) -> Result<Resolved, AppError> {
    let top = top_level(&r.path).await?;
    let mode = r.mode();
    let head_commit = commit_of(&top, "HEAD").await;
    let tree = empty_tree(&top).await?;
    let head = head_commit.clone().unwrap_or_else(|| tree.clone());
    let (branch, on_branch) = match git_text(&top, &["symbolic-ref", "-q", "--short", "HEAD"]).await
    {
        Ok(b) if !b.is_empty() => (b, true),
        _ => (
            Path::new(&top)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            false,
        ),
    };
    let (from, base_label) = match mode {
        Mode::All | Mode::Committed => match &head_commit {
            Some(h) => base_commit(&top, &r.base, Some(h)).await?,
            None => (tree.clone(), "nothing".into()),
        },
        Mode::Uncommitted | Mode::Staged | Mode::Unstaged => (head.clone(), "HEAD".into()),
        Mode::LastCommit => {
            if head_commit.is_none() {
                return Err(AppError::Precondition(
                    "This branch has no commits yet.".into(),
                ));
            }
            let parent = commit_of(&top, "HEAD^1")
                .await
                .unwrap_or_else(|| tree.clone());
            (parent, "HEAD^".into())
        }
    };
    let state = match sides(mode, &from, &head) {
        (_, Rev::Commit(_)) => String::new(),
        _ => fingerprint_of(&top).await?,
    };
    let token = |rev: Rev| match rev {
        Rev::Commit(c) => c,
        Rev::Index => format!("index@{state}"),
        Rev::WorkTree => format!("worktree@{state}"),
    };
    let (before, after) = sides(mode, &from, &head);
    Ok(Resolved {
        top,
        mode,
        branch,
        on_branch,
        head,
        from,
        base_label,
        before: token(before),
        after: token(after),
    })
}

/// The patch options every local diff uses (the donor's), with the prefixes the diff parser expects.
const PATCH_ARGS: [&str; 7] = [
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--inter-hunk-context=1",
    "-M",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

pub(crate) async fn diff(top: &str, rest: &[String]) -> Result<String, AppError> {
    let mut args: Vec<&str> = vec!["diff"];
    args.extend(PATCH_ARGS);
    args.extend(rest.iter().map(String::as_str));
    args.push("--");
    Ok(String::from_utf8_lossy(&git(top, &args).await?).into_owned())
}

/// A path inside the worktree, refused when it could leave it.
fn inside(top: &str, path: &str) -> Result<std::path::PathBuf, AppError> {
    let p = Path::new(path);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(AppError::Invalid(format!(
            "{path} is not a path in this worktree."
        )));
    }
    Ok(Path::new(top).join(p))
}

/// A working-tree path's bytes as Git sees them: a symlink's target, else the file.
async fn disk_bytes(top: &str, path: &str) -> Result<Vec<u8>, AppError> {
    let full = inside(top, path)?;
    let meta = tokio::fs::symlink_metadata(&full).await;
    let read = match meta {
        Ok(m) if m.file_type().is_symlink() => tokio::fs::read_link(&full)
            .await
            .map(|t| t.to_string_lossy().into_owned().into_bytes()),
        _ => tokio::fs::read(&full).await,
    };
    read.map_err(|e| AppError::Precondition(format!("Could not read {path}: {e}")))
}

/// Untracked files that are not ignored, as `git diff` would write them new. Nested repositories are left out.
async fn untracked(top: &str, limit: usize) -> Result<String, AppError> {
    let out = git(top, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
    let mut text = String::new();
    for path in String::from_utf8_lossy(&out)
        .split('\0')
        .filter(|p| !p.is_empty() && !p.ends_with('/'))
        .take(limit)
    {
        let full = inside(top, path)?;
        let big = tokio::fs::symlink_metadata(&full)
            .await
            .is_ok_and(|m| m.is_file() && m.len() > UNTRACKED_PATCH_BYTES);
        let bytes = match big {
            true => vec![0],
            false => disk_bytes(top, path).await.unwrap_or_else(|_| vec![0]),
        };
        text.push_str(&untracked_diff(path, &bytes));
    }
    Ok(text)
}

/// The review as a `Loaded`, as the PR reads take it.
pub(crate) async fn load(r: &LocalRef) -> Result<Loaded, AppError> {
    let res = resolve(r).await?;
    let (before, after) = sides(res.mode, &res.from, &res.head);
    let mut text = diff(&res.top, &diff_args(&before, &after)).await?;
    if takes_untracked(res.mode) {
        text.push_str(&untracked(&res.top, LOCAL_FILE_LIMIT).await?);
    }
    let mut files = files_of_unified_diff(&text);
    files.truncate(LOCAL_FILE_LIMIT);
    Ok(Loaded {
        member: member(r, &res, &files),
        merge_base: res.before.clone(),
        files,
    })
}

fn folder_name(top: &str) -> String {
    Path::new(top)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| top.to_string())
}

/// The review dressed as a PR: one per worktree and branch (`local:<folder>@<branch>`; a detached HEAD, `local:<folder>`),
/// so its AI review, guide, drafts and Viewed marks stay with the branch, and carry across modes.
fn member(r: &LocalRef, res: &Resolved, files: &[ChangedFile]) -> ReviewMember {
    ReviewMember {
        url: if res.on_branch {
            format!("{KEY_PREFIX}{}@{}", res.top, res.branch)
        } else {
            format!("{KEY_PREFIX}{}", res.top)
        },
        repo: folder_name(&res.top),
        title: local_subject(res.mode, &res.branch, &res.base_label),
        head_branch: res.branch.clone(),
        base_branch: res.base_label.clone(),
        head_sha: res.after.clone(),
        base_sha: res.from.clone(),
        changed_file_count: Some(files.len() as u64),
        additions: Some(files.iter().map(|f| f.additions as u64).sum()),
        deletions: Some(files.iter().map(|f| f.deletions as u64).sum()),
        description: format!("{}: {}", r.mode().label(), r.mode().description()),
        ..Default::default()
    }
}

/// A file's text on one side: a commit, the index (`index@…`) or the working tree (`worktree@…`). Never runs a
/// filter: blobs are read raw.
pub(crate) async fn read_text(r: &LocalRef, path: &str, rev: &str) -> Result<String, AppError> {
    let top = top_level(&r.path).await?;
    inside(&top, path)?;
    let bytes = if rev.starts_with("worktree@") {
        disk_bytes(&top, path).await?
    } else {
        let spec = match rev.starts_with("index@") {
            true => format!(":{path}"),
            false => format!("{rev}:{path}"),
        };
        git(&top, &["cat-file", "blob", &spec]).await?
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The branch's commits since its base, newest first, at most 250. Without a base, HEAD's last 250.
pub(crate) async fn commit_list(r: &LocalRef) -> Result<Vec<PrCommit>, AppError> {
    let top = top_level(&r.path).await?;
    let Some(head) = commit_of(&top, "HEAD").await else {
        return Ok(vec![]);
    };
    let range = match base_commit(&top, &r.base, Some(&head)).await {
        Ok((from, _)) => format!("{from}..{head}"),
        Err(_) => head,
    };
    let limit = format!("-n{COMMIT_LIMIT}");
    let out = git_text(
        &top,
        &[
            "log",
            "--topo-order",
            &limit,
            "--format=%H%x00%P%x00%an%x00%aI%x00%cn%x00%cI%x00%B%x1e",
            &range,
            "--",
        ],
    )
    .await?;
    Ok(out
        .split('\x1e')
        .filter_map(|rec| {
            let f: Vec<&str> = rec.trim_start_matches('\n').splitn(7, '\0').collect();
            let [
                sha,
                parents,
                author,
                authored,
                committer,
                committed,
                message,
            ] = f[..]
            else {
                return None;
            };
            let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
            Some(PrCommit {
                sha: sha.into(),
                subject: subject.trim().into(),
                body: body.trim().into(),
                author: author.into(),
                authored_at: authored.into(),
                committer: committer.into(),
                committed_at: committed.into(),
                parents: parents
                    .split(' ')
                    .filter(|p| !p.is_empty())
                    .map(Into::into)
                    .collect(),
                url: String::new(),
                viewed: false,
            })
        })
        .collect())
}

/// One commit's diff against its first parent (the empty tree for a root commit).
pub(crate) async fn commit_diff(
    r: &LocalRef,
    sha: &str,
    parent: Option<&str>,
) -> Result<String, AppError> {
    let top = top_level(&r.path).await?;
    let parent = match parent {
        Some(p) => p.to_string(),
        None => empty_tree(&top).await?,
    };
    diff(&top, &[parent, sha.to_string()]).await
}

/// The worktree's state on disk: HEAD, what `git status` lists, and each listed path's size and modification time,
/// so editing an already-modified file moves it too.
async fn fingerprint_of(top: &str) -> Result<String, AppError> {
    let head = commit_of(top, "HEAD").await.unwrap_or_default();
    let status = git(
        top,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
    )
    .await?;
    let mut h = Sha256::new();
    h.update(head.as_bytes());
    h.update(&status);
    for path in status_paths(&String::from_utf8_lossy(&status), LOCAL_FILE_LIMIT) {
        if let Ok(m) = tokio::fs::symlink_metadata(Path::new(top).join(&path)).await {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            h.update(format!("{path}\0{}\0{:?}\0", m.len(), mtime).as_bytes());
        }
    }
    Ok(h.finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub(crate) async fn fingerprint(r: &LocalRef) -> Result<String, AppError> {
    let top = top_level(&r.path).await?;
    let base = match r.mode().uses_base() {
        true => base_commit(&top, &r.base, commit_of(&top, "HEAD").await.as_deref())
            .await
            .map(|b| b.0)
            .unwrap_or_default(),
        false => String::new(),
    };
    Ok(format!("{}{base}", fingerprint_of(&top).await?))
}

/// The base menu: the default branch, the local and remote branches, and this branch's recent commits.
pub(crate) async fn bases(r: &LocalRef) -> Result<pb::GetBasesResponse, AppError> {
    let res = resolve(r).await;
    let top = top_level(&r.path).await?;
    let default = default_branch(&top).await.unwrap_or_default();
    let refs = git_text(
        &top,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "--sort=-committerdate",
            "--count=200",
            "refs/heads",
            "refs/remotes",
        ],
    )
    .await
    .unwrap_or_default();
    let branches = refs
        .lines()
        .filter(|b| !b.ends_with("/HEAD") && valid_ref_name(b))
        .map(String::from)
        .collect();
    let commits = git_text(
        &top,
        &["log", "-n50", "--format=%H%x00%s%x00%cI", "HEAD", "--"],
    )
    .await
    .unwrap_or_default()
    .lines()
    .filter_map(|l| {
        let mut f = l.split('\0');
        Some(pb::BaseCommit {
            sha: f.next()?.into(),
            subject: f.next()?.into(),
            date: f.next()?.into(),
            ..Default::default()
        })
    })
    .collect();
    let (subject, branch) = match &res {
        Ok(res) => (
            local_subject(res.mode, &res.branch, &res.base_label),
            res.branch.clone(),
        ),
        Err(_) => (String::new(), String::new()),
    };
    Ok(pb::GetBasesResponse {
        default_branch: default,
        branches,
        commits,
        modes: MODES
            .iter()
            .map(|m| pb::CompareMode {
                id: m.name().into(),
                label: m.label().into(),
                description: m.description().into(),
                uses_base: m.uses_base(),
                ..Default::default()
            })
            .collect(),
        subject,
        branch,
        ..Default::default()
    })
}

// --- What pi is sent ------------------------------------------------------------------------------------------------

/// The size past which the context sends the file list only.
pub(crate) const CONTEXT_LIMIT: usize = 60_000;

/// What a client of the review may hand an agent: the comparison and each file's patch, with files that look like
/// secrets left out. The chat formats it into its prompt; a later MCP tool can return it as it is.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ReviewContext {
    pub repo: String,
    pub branch: String,
    pub mode: String,
    pub base: String,
    pub files: Vec<ContextFile>,
    pub left_out: Vec<(String, String)>,
    pub trimmed: bool,
    /// Moves when the review does: mode, base, head or the files on disk.
    pub key: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ContextFile {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub patch: Option<String>,
}

fn privacy_status(s: FileStatus) -> Status {
    match s {
        FileStatus::Added => Status::Added,
        FileStatus::Deleted => Status::Deleted,
        FileStatus::Renamed => Status::Renamed,
        FileStatus::Modified => Status::Modified,
    }
}

/// Why a file must not be sent to pi (it looks like a secret, or could not be checked), or none.
fn secret_reason(f: &ChangedFile) -> Option<String> {
    let empty = f.patch.is_none() && !f.binary && f.additions == 0;
    privacy_reason(
        &f.filename,
        privacy_status(f.status),
        f.patch.as_deref(),
        empty,
    )
    // A rename's patch still holds lines of the file it was.
    .or_else(|| secret_name_reason(f.previous_filename.as_deref()?))
}

/// The files of a review that may be sent to pi, and the ones left out with why.
pub(crate) fn sendable(files: &[ChangedFile]) -> (Vec<&ChangedFile>, Vec<(String, String)>) {
    let mut send = vec![];
    let mut out = vec![];
    for f in files {
        match secret_reason(f) {
            Some(why) => out.push((f.filename.clone(), why)),
            None => send.push(f),
        }
    }
    (send, out)
}

pub(crate) async fn review_context(r: &LocalRef) -> Result<ReviewContext, AppError> {
    let loaded = load(r).await?;
    let (send, left_out) = sendable(&loaded.files);
    let mut files: Vec<ContextFile> = send
        .into_iter()
        .map(|f| ContextFile {
            path: f.filename.clone(),
            status: f.status.as_str().into(),
            additions: f.additions,
            deletions: f.deletions,
            patch: f.patch.clone(),
        })
        .collect();
    let size: usize = files
        .iter()
        .map(|f| f.patch.as_deref().map_or(0, str::len))
        .sum();
    let trimmed = size > CONTEXT_LIMIT;
    if trimmed {
        files.iter_mut().for_each(|f| f.patch = None);
    }
    let m = &loaded.member;
    Ok(ReviewContext {
        repo: m.repo.clone(),
        branch: m.head_branch.clone(),
        mode: r.mode().label().into(),
        base: m.base_branch.clone(),
        key: format!("{}|{}|{}|{}", r.mode, m.base_sha, m.head_sha, files.len()),
        files,
        left_out,
        trimmed,
    })
}

pub(crate) fn context_proto(c: &ReviewContext) -> pb::ReviewContext {
    pb::ReviewContext {
        repo: c.repo.clone(),
        branch: c.branch.clone(),
        mode: c.mode.clone(),
        base: c.base.clone(),
        files: c.files.iter().map(|f| f.path.clone()).collect(),
        left_out: c
            .left_out
            .iter()
            .map(|(path, reason)| pb::LeftOut {
                path: path.clone(),
                reason: reason.clone(),
                ..Default::default()
            })
            .collect(),
        trimmed: c.trimmed,
        key: c.key.clone(),
        ..Default::default()
    }
}

/// The context as text for pi: what is reviewed, then each file's patch.
pub(crate) fn context_text(c: &ReviewContext) -> String {
    let mut s = format!(
        "The reader is reviewing local changes in the repository {} on branch {}: {} (compared with {}).\n",
        c.repo, c.branch, c.mode, c.base
    );
    if !c.left_out.is_empty() {
        s.push_str("Some files are not shown to you because they may hold secrets: ");
        s.push_str(
            &c.left_out
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        s.push_str(".\n");
    }
    if c.trimmed {
        s.push_str("The changes are too large to send whole; only the file list follows.\n");
    }
    for f in &c.files {
        s.push_str(&format!(
            "\n=== {} ({}, +{} -{})\n",
            f.path, f.status, f.additions, f.deletions
        ));
        if let Some(p) = &f.patch {
            s.push_str(p);
            s.push('\n');
        }
    }
    s
}

// --- Repositories ---------------------------------------------------------------------------------------------------

/// `~` and `~/…` as the reader's home folder; any other path as it is.
pub(crate) fn expand_home(path: &str, home: Option<&Path>) -> String {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", home.display())
        }
        _ => path.to_string(),
    }
}

/// The system's folder dialog, run on this machine: AppleScript on macOS, zenity or kdialog elsewhere. Empty when
/// the reader cancels.
pub(crate) async fn pick_folder() -> Result<String, AppError> {
    const PROMPT: &str = "Add a repository to Anvil";
    let tries: Vec<(&str, Vec<String>)> = if cfg!(target_os = "macos") {
        // `activate` brings the dialog in front of the browser.
        let script = format!("activate\nPOSIX path of (choose folder with prompt \"{PROMPT}\")");
        vec![("osascript", vec!["-e".into(), script])]
    } else {
        vec![
            (
                "zenity",
                vec![
                    "--file-selection".into(),
                    "--directory".into(),
                    format!("--title={PROMPT}"),
                ],
            ),
            (
                "kdialog",
                vec![
                    "--getexistingdirectory".into(),
                    "~".into(),
                    "--title".into(),
                    PROMPT.into(),
                ],
            ),
        ]
    };
    for (bin, args) in tries {
        let out = match Command::new(bin)
            .args(&args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
        {
            Ok(out) => out,
            // Not installed: try the next one.
            Err(_) => continue,
        };
        // Cancel exits non-zero (osascript says -128); nothing was chosen.
        if !out.status.success() {
            return Ok(String::new());
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Ok(match path.len() > 1 {
            true => path.trim_end_matches('/').to_string(),
            false => path,
        });
    }
    Err(AppError::Precondition(
        "No folder dialog on this system: type the folder's path.".into(),
    ))
}

/// The repository `path` is in, as its main checkout's folder: the same for the checkout and each of its worktrees.
pub(crate) async fn main_checkout(path: &str) -> Result<String, AppError> {
    let top = top_level(path).await?;
    let common = git_text(
        &top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    Ok(
        match Path::new(&common).file_name().is_some_and(|n| n == ".git") {
            true => Path::new(&common)
                .parent()
                .map_or(top.clone(), |p| p.to_string_lossy().into_owned()),
            false => top,
        },
    )
}

pub(crate) async fn add_repo(pool: &SqlitePool, path: &str) -> Result<String, AppError> {
    let path = &expand_home(path, dirs::home_dir().as_deref());
    if !Path::new(path).is_absolute() || !Path::new(path).is_dir() {
        return Err(AppError::Invalid(format!("{path} is not a folder.")));
    }
    // A linked worktree adds its main checkout: the repository, with every worktree.
    let main = main_checkout(path).await?;
    sqlx::query("INSERT OR IGNORE INTO local_repos (path, added_ms) VALUES (?, ?)")
        .bind(&main)
        .bind(now_ms())
        .execute(pool)
        .await?;
    Ok(main)
}

pub(crate) async fn remove_repo(pool: &SqlitePool, path: &str) -> Result<(), AppError> {
    sqlx::query("DELETE FROM local_repos WHERE path = ?")
        .bind(path)
        .execute(pool)
        .await?;
    Ok(())
}

/// The added repository a folder, an issue, a goal or a Forgejo `owner/name` belongs to; empty when none is added.
pub(crate) async fn resolve_repo(
    pool: &SqlitePool,
    path: &str,
    issue: &str,
    goal: &str,
    repo: &str,
) -> Result<String, AppError> {
    let folder: Option<String> = if !path.is_empty() {
        Some(path.to_owned())
    } else if !issue.is_empty() {
        sqlx::query_scalar("SELECT cwd FROM issues WHERE id = ?")
            .bind(issue)
            .fetch_optional(pool)
            .await?
    } else if !goal.is_empty() {
        sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_optional(pool)
            .await?
    } else if !repo.is_empty() {
        return Ok(crate::ai::review::checkout_for(pool, repo)
            .await
            .map(|(path, _)| path)
            .unwrap_or_default());
    } else {
        None
    };
    // A folder that is gone or not in Git belongs to no repository.
    let main = match folder {
        Some(f) if Path::new(&f).is_dir() => main_checkout(&f).await.ok(),
        _ => None,
    };
    let Some(main) = main else {
        return Ok(String::new());
    };
    Ok(match repo_paths(pool).await?.contains(&main) {
        true => main,
        false => String::new(),
    })
}

pub(crate) async fn repo_paths(pool: &SqlitePool) -> Result<Vec<String>, AppError> {
    Ok(
        sqlx::query_scalar("SELECT path FROM local_repos ORDER BY path")
            .fetch_all(pool)
            .await?,
    )
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

async fn mtime_ms(path: &Path) -> Option<i64> {
    let m = tokio::fs::symlink_metadata(path).await.ok()?;
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(t.as_millis() as i64)
}

/// One worktree's state: status, counts against the default branch, last activity.
async fn read_worktree(mut w: LocalWorktree, default: Option<&str>) -> LocalWorktree {
    let status = match git(
        &w.path,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=normal",
        ],
    )
    .await
    {
        Ok(s) => String::from_utf8_lossy(&s).into_owned(),
        Err(e) => {
            w.error = Some(match e {
                AppError::Precondition(m) | AppError::Invalid(m) => m,
                _ => "Could not read this worktree.".into(),
            });
            return w;
        }
    };
    w.status = Some(parse_status(&status));
    if let Some(base) = default {
        let range = format!("{base}...HEAD");
        if let Ok(out) = git_text(
            &w.path,
            &["rev-list", "--left-right", "--count", &range, "--"],
        )
        .await
            && let Some((behind, ahead)) = parse_left_right(&out)
        {
            w.base = Some(BaseCount {
                base_ref: base.into(),
                ahead,
                behind,
            });
        }
    }
    let commit = git_text(&w.path, &["show", "-s", "--format=%ct", "HEAD", "--"])
        .await
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .map(|s| s * 1000);
    let index = match git_text(
        &w.path,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )
    .await
    {
        Ok(p) => mtime_ms(Path::new(&p)).await,
        Err(_) => None,
    };
    let mut paths = vec![];
    for p in status_paths(&status, 50) {
        paths.push(mtime_ms(&Path::new(&w.path).join(p)).await);
    }
    w.activity = last_activity(commit, index, &paths);
    w
}

fn worktree_proto(w: &LocalWorktree, checkout: &str) -> pb::Worktree {
    pb::Worktree {
        path: w.path.clone(),
        label: worktree_folder_label(&w.path, checkout),
        branch: w.branch.clone().unwrap_or_default(),
        head: w.head.clone().unwrap_or_default(),
        main: w.main,
        detached: w.detached,
        locked: w.locked.is_some(),
        summary: worktree_summary(w),
        ahead: w.base.as_ref().map_or(0, |b| b.ahead),
        behind: w.base.as_ref().map_or(0, |b| b.behind),
        uncommitted: uncommitted_count(w),
        activity_ms: w.activity.unwrap_or(0),
        error: w.error.clone().unwrap_or_default(),
        ..Default::default()
    }
}

/// The repository's checkouts, the main one first.
async fn worktree_entries(path: &str) -> Result<Vec<WorktreeListEntry>, AppError> {
    let listed = match git(path, &["worktree", "list", "--porcelain", "-z"]).await {
        Ok(out) => out,
        // Git before 2.36 has no -z here.
        Err(_) => git(path, &["worktree", "list", "--porcelain"]).await?,
    };
    let mut list = parse_worktree_list(&String::from_utf8_lossy(&listed));
    list.retain(|e| !e.bare);
    Ok(list)
}

async fn read_repo(path: &str) -> pb::LocalRepo {
    let mut repo = pb::LocalRepo {
        path: path.into(),
        name: folder_name(path),
        ..Default::default()
    };
    let listed = match worktree_entries(path).await {
        Ok(list) => list,
        Err(e) => {
            repo.error = match e {
                AppError::Precondition(m) | AppError::Invalid(m) => m,
                _ => "Could not read this repository.".into(),
            };
            return repo;
        }
    };
    let default = default_branch(path).await;
    repo.default_branch = default.clone().unwrap_or_default();
    let remotes = git_text(path, &["remote"]).await.unwrap_or_default();
    for name in remotes.lines().filter(|r| !r.is_empty()) {
        let url = git_text(path, &["remote", "get-url", "--push", name])
            .await
            .unwrap_or_default();
        repo.remotes.push(pb::Remote {
            name: name.into(),
            url: anvil_core::local::remote::shown_url(&url),
            ..Default::default()
        });
    }
    let mut worktrees = vec![];
    for (i, e) in listed.into_iter().enumerate() {
        let w = LocalWorktree {
            path: e.path,
            branch: e.branch,
            head: e.head,
            main: i == 0,
            detached: e.detached,
            locked: e.locked,
            prunable: e.prunable,
            ..Default::default()
        };
        worktrees.push(match w.prunable {
            Some(_) => w,
            None => read_worktree(w, default.as_deref()).await,
        });
    }
    let list = list_worktrees(&worktrees, path, None, false, RECENT_WORKTREES);
    repo.worktrees = list
        .recent
        .iter()
        .map(|w| worktree_proto(w, path))
        .collect();
    repo.more = list.more.iter().map(|w| worktree_proto(w, path)).collect();
    repo
}

pub(crate) async fn get_local(pool: &SqlitePool) -> Result<Vec<pb::LocalRepo>, AppError> {
    let mut repos = vec![];
    for p in repo_paths(pool).await? {
        repos.push(read_repo(&p).await);
    }
    Ok(repos)
}

/// Fetches each repository's remotes (no tags, no submodules, no gc), then reads them again.
pub(crate) async fn refresh(pool: &SqlitePool) -> Result<Vec<pb::LocalRepo>, AppError> {
    let mut repos = vec![];
    for p in repo_paths(pool).await? {
        let fetched = git(
            &p,
            &[
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "fetch",
                "--quiet",
                "--no-tags",
                "--recurse-submodules=no",
                "--all",
            ],
        )
        .await;
        let mut repo = read_repo(&p).await;
        if let Err(AppError::Precondition(m)) = fetched {
            repo.fetch_error = m;
        }
        repos.push(repo);
    }
    Ok(repos)
}

// --- Workspace chats ------------------------------------------------------------------------------------------------

/// The worktree's chat and the context key it was last given.
pub(crate) async fn chat_of(
    pool: &SqlitePool,
    top: &str,
) -> Result<Option<(String, String)>, AppError> {
    Ok(
        sqlx::query_as("SELECT chat_id, context_key FROM local_chats WHERE path = ?")
            .bind(top)
            .fetch_optional(pool)
            .await?,
    )
}

pub(crate) async fn save_chat(
    pool: &SqlitePool,
    top: &str,
    chat_id: &str,
    key: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO local_chats (path, chat_id, context_key) VALUES (?, ?, ?)
         ON CONFLICT(path) DO UPDATE SET chat_id = excluded.chat_id, context_key = excluded.context_key",
    )
    .bind(top)
    .bind(chat_id)
    .bind(key)
    .execute(pool)
    .await?;
    Ok(())
}

/// "Since you left" from `since_ms`: the queue items that ran and the sessions' decisions (from the goals' ledger),
/// and what waits on the reader now, as the Inbox shows it.
pub async fn since_report(
    goals: &goals::Goals,
    issues: &issues::Issues,
    inbox: &inbox::Inbox,
    terminals: &terminals::Terminals,
    since_ms: i64,
) -> Result<pb::GetSinceReportResponse, AppError> {
    let mut report = goals.since_report(since_ms).await?;
    // An issue proposal's decision has no goal: its title is the issue's.
    if report
        .decisions
        .iter()
        .any(|d| d.title.is_empty() && !d.issue_id.is_empty())
    {
        let issues = issues.list(false).await?;
        for d in report.decisions.iter_mut().filter(|d| d.title.is_empty()) {
            if let Some(i) = issues.iter().find(|i| i.id == d.issue_id) {
                d.title.clone_from(&i.title);
            }
        }
    }
    let threads = inbox.watch().borrow().clone();
    let proposals = issues.watch().borrow().proposals.clone();
    let sessions = terminals.watch().borrow().sessions.clone();
    let keys = issues.keys().await?;
    report.waits = waits::inbox_items(&threads, &proposals, &sessions, &keys)
        .into_iter()
        // An open thread the reader wrote last waits on no one.
        .filter(|i| i.waiting)
        .map(|i| pb::SinceWait {
            repo: i.repo,
            kind: i.kind.as_str().into(),
            subject: i.subject,
            what: i.what,
            waits: i.waits,
            at: i.at,
            title: i.title,
            open: i.open,
            ..Default::default()
        })
        .collect();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::expand_home;
    use std::path::Path;

    #[test]
    fn a_leading_tilde_is_the_home_folder() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(expand_home("~", home), "/Users/me");
        assert_eq!(expand_home("~/src/anvil", home), "/Users/me/src/anvil");
        assert_eq!(expand_home("~other/x", home), "~other/x");
        assert_eq!(expand_home("/abs/~/x", home), "/abs/~/x");
        assert_eq!(expand_home("~/x", None), "~/x");
    }
}
