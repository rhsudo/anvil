//! The files of an added repository or one of its worktrees, for the Files page: browsed, searched, read and saved. It
//! keeps nothing: the disk and Git are asked each time. Every path is resolved through its links before it is used, and
//! must lie inside the root.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use anvil_core::local::line_ends::{plain, restore};
use anvil_core::markdown::{Links, render};

use super::{GIT_TIMEOUT, git, git_command, git_failed, resolve_repo, worktree_entries};
use crate::actors::AppError;
use crate::otp::{CallError, ChildSpec, Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1 as pb;
use crate::requests;
use pb::{FileGitState as State, FileKind as Kind, SaveEnd};

type Result<T> = std::result::Result<T, AppError>;

/// The largest text that is read or saved.
const TEXT_BYTES: usize = 1_000_000;
const ENTRIES: usize = 5_000;
const NAMES: usize = 50;
const LINES: usize = 200;
/// What a search reads of Git's answer: a few lines of a minified file can be larger than all the rest.
const SEARCH_BYTES: u64 = 16_000_000;
/// A found line's length on the page, and how much of it comes before the words.
const LINE_CHARS: usize = 200;
const LEAD_CHARS: usize = 40;

fn refused(message: impl Into<String>) -> AppError {
    AppError::Invalid(message.into())
}

fn failed(path: &str, e: std::io::Error) -> AppError {
    AppError::Precondition(match e.kind() {
        ErrorKind::NotFound => format!("{path} isn't there any more."),
        _ => format!("Could not use {path}: {e}"),
    })
}

/// A path's words alone: relative, with no `..`, and never Git's own folder (whatever its case: a Mac's disk ignores it).
fn worded(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(n) if !n.eq_ignore_ascii_case(".git")))
}

/// Where `path` leads, through its links; none when nothing is there.
/// shortcut: a program writing in this folder could swap a link in after this check; open by handle (openat2,
/// O_NOFOLLOW_ANY) if a root is ever one the reader doesn't trust.
async fn resolve(root: &Path, path: &str) -> Result<Option<PathBuf>> {
    if !worded(Path::new(path)) {
        return Err(refused(format!("{path} is not a path in this folder.")));
    }
    match tokio::fs::canonicalize(root.join(path)).await {
        Ok(full) if full.strip_prefix(root).is_ok_and(worded) => Ok(Some(full)),
        Ok(_) => Err(refused(format!("{path} leads outside this folder."))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(path, e)),
    }
}

async fn existing(root: &Path, path: &str) -> Result<PathBuf> {
    resolve(root, path)
        .await?
        .ok_or_else(|| failed(path, ErrorKind::NotFound.into()))
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| refused("This folder's path is not UTF-8."))
}

fn is_picture(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        [
            "png", "jpg", "jpeg", "gif", "webp", "avif", "heic", "ico", "icns", "bmp", "tif",
            "tiff",
        ]
        .iter()
        .any(|p| e.eq_ignore_ascii_case(p))
    })
}

/// A Markdown file's text as HTML; empty for any other.
fn formatted(path: &str, text: &str) -> String {
    let is =
        |e: &std::ffi::OsStr| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown");
    match Path::new(path).extension() {
        Some(e) if is(e) => render(text, &Links::default(), 2),
        _ => String::new(),
    }
}

/// The file at `full`, and its text as it is on disk when it is one.
async fn read(full: &Path, path: &str) -> Result<(pb::FileContents, Option<String>)> {
    let meta = tokio::fs::metadata(full)
        .await
        .map_err(|e| failed(path, e))?;
    // Never a pipe or a device, whose reading could wait for ever.
    if !meta.is_file() {
        return Err(refused(format!("{path} is not a file.")));
    }
    let mut bytes = vec![];
    if meta.len() <= TEXT_BYTES as u64 {
        // One more than allowed, for a file that grew since.
        let file = tokio::fs::File::open(full)
            .await
            .map_err(|e| failed(path, e))?;
        file.take(TEXT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| failed(path, e))?;
    }
    let whole = meta.len() <= TEXT_BYTES as u64 && bytes.len() <= TEXT_BYTES;
    let size = i64::try_from(meta.len().max(bytes.len() as u64)).unwrap_or(i64::MAX);
    let raw = Some(bytes)
        .filter(|b| whole && !b.contains(&0))
        .and_then(|b| String::from_utf8(b).ok());
    let kind = match raw {
        Some(_) => Kind::Text,
        None if is_picture(full) => Kind::Picture,
        None if whole => Kind::Binary,
        None => Kind::TooLarge,
    };
    let text = raw.as_deref().map(plain).unwrap_or_default();
    let file = pb::FileContents {
        kind: kind.into(),
        size,
        html: formatted(path, &text),
        text,
        hash: raw.as_deref().map(hash).unwrap_or_default(),
        ..Default::default()
    };
    Ok((file, raw))
}

fn hash(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What `git status --porcelain -z --no-renames` says of the entries of `dir` (empty: the root): of each it names or
/// names something in, and of all of them when `dir` itself is new or ignored.
fn states<'a>(status: &'a str, dir: &str) -> (HashMap<&'a str, State>, State) {
    let mut whole = State::Clean;
    let (mut own, mut within) = (HashMap::new(), HashMap::new());
    for (code, path) in status.split('\0').filter_map(|l| l.split_at_checked(3)) {
        let path = path.trim_end_matches('/');
        let state = match code.trim_end() {
            "!!" => State::Ignored,
            "??" | "A" | "AM" => State::New,
            _ => State::Changed,
        };
        let below = match dir {
            "" => Some(path),
            _ => path.strip_prefix(dir).and_then(|r| r.strip_prefix('/')),
        };
        match below.map(|b| {
            b.split_once('/')
                .map_or((b, false), |(name, _)| (name, true))
        }) {
            Some((name, false)) => drop(own.insert(name, state)),
            Some((name, true)) if state != State::Ignored => {
                within.insert(name, State::Changed);
            }
            Some(_) => {}
            None if Path::new(dir).starts_with(path) => whole = state,
            None => {}
        }
    }
    within.extend(own);
    (within, whole)
}

/// The line around the words, when it is long.
fn cut(line: &str, words: &str) -> String {
    // Git ignores the case of ASCII letters only (`LC_ALL=C`), and so does this: the places stay the same.
    let at = line
        .to_ascii_lowercase()
        .find(&words.to_ascii_lowercase())
        .unwrap_or(0);
    let before = line[..at].chars().count();
    let from = match line.chars().count() > LINE_CHARS {
        true => before.saturating_sub(LEAD_CHARS),
        false => 0,
    };
    let shown: String = line.chars().skip(from).take(LINE_CHARS).collect();
    format!("{}{}", if from > 0 { "…" } else { "" }, shown.trim_end())
}

/// One line of `git grep -z -n`: the name, the line's number and its text. What follows the number is `:` or a NUL, by
/// Git's version.
fn found(line: &str) -> Option<(&str, u32, &str)> {
    let (path, rest) = line.split_once('\0')?;
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    Some((path, rest[..digits].parse().ok()?, rest.get(digits + 1..)?))
}

/// The files of the added repositories. Reading asks the disk at once; saving goes through one server, a file at a time.
#[derive(Clone)]
pub struct Files {
    pool: SqlitePool,
    server: Handle<FilesServer>,
}

impl Files {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            server: Handle::new(),
        }
    }

    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::worker("files", &self.server, ())
    }

    /// `root` through its links: an added repository or one of its worktrees, and no other folder.
    async fn root(&self, root: &str) -> Result<PathBuf> {
        let unknown = || refused(format!("{root} is not a repository or worktree Anvil has."));
        let main = resolve_repo(&self.pool, root, "", "", "").await?;
        if main.is_empty() {
            return Err(unknown());
        }
        let full = tokio::fs::canonicalize(root).await.map_err(|_| unknown())?;
        let trees = worktree_entries(&main).await?;
        for known in [main].into_iter().chain(trees.into_iter().map(|t| t.path)) {
            if tokio::fs::canonicalize(known)
                .await
                .is_ok_and(|k| k == full)
            {
                return Ok(full);
            }
        }
        Err(unknown())
    }

    pub async fn list(&self, root: &str, path: &str) -> Result<pb::ListFolderResponse> {
        let root = self.root(root).await?;
        let full = existing(&root, path).await?;
        let mut read = tokio::fs::read_dir(&full)
            .await
            .map_err(|e| failed(path, e))?;
        let mut entries = vec![];
        let mut more = false;
        while let Some(e) = read.next_entry().await.map_err(|e| failed(path, e))? {
            // A name that isn't UTF-8 couldn't be asked for: it isn't shown.
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.eq_ignore_ascii_case(".git") {
                continue;
            }
            // shortcut: a larger folder shows its first ones, in the disk's order; add pages if one is ever browsed.
            if entries.len() == ENTRIES {
                more = true;
                break;
            }
            let kind = e.file_type().await.map_err(|e| failed(path, e))?;
            let folder = match kind.is_symlink() {
                true => tokio::fs::canonicalize(e.path())
                    .await
                    .is_ok_and(|to| to.strip_prefix(&root).is_ok_and(worded) && to.is_dir()),
                false => kind.is_dir(),
            };
            entries.push((!folder, name.to_lowercase(), name));
        }
        entries.sort();

        let dir = full.strip_prefix(&root).unwrap_or(Path::new(""));
        let dir = utf8(dir)?;
        let mut args = vec![
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--ignored=matching",
            "--untracked-files=normal",
        ];
        if !dir.is_empty() {
            args.extend(["--", dir]);
        }
        let status = git(utf8(&root)?, &args).await?;
        let status = String::from_utf8_lossy(&status);
        let (states, whole) = states(&status, dir);
        Ok(pb::ListFolderResponse {
            entries: entries
                .into_iter()
                .map(|(file, _, name)| pb::FolderEntry {
                    folder: !file,
                    state: states.get(name.as_str()).copied().unwrap_or(whole).into(),
                    name,
                    ..Default::default()
                })
                .collect(),
            more,
            ..Default::default()
        })
    }

    pub async fn read(&self, root: &str, path: &str) -> Result<pb::FileContents> {
        let root = self.root(root).await?;
        Ok(read(&existing(&root, path).await?, path).await?.0)
    }

    pub async fn search(&self, root: &str, words: &str) -> Result<pb::SearchFilesResponse> {
        if words.contains(['\n', '\0']) {
            return Err(refused("Search for words on one line."));
        }
        if words.trim().is_empty() {
            return Ok(Default::default());
        }
        let root = self.root(root).await?;
        let cwd = utf8(&root)?;
        let ((names, more_names), (lines, more_lines)) =
            tokio::try_join!(names(&root, cwd, words), lines(cwd, words))?;
        Ok(pb::SearchFilesResponse {
            names,
            more_names,
            lines,
            more_lines,
            ..Default::default()
        })
    }

    pub async fn save(
        &self,
        root: &str,
        path: String,
        hash: String,
        text: String,
    ) -> Result<(SaveEnd, Option<pb::FileContents>)> {
        let root = self.root(root).await?;
        let msg = Save {
            root,
            path,
            hash,
            text,
        };
        self.server.send(msg).await.map_err(down)?
    }
}

/// Tracked and new files whose path has the words: first those whose own name has them.
async fn names(root: &Path, cwd: &str, words: &str) -> Result<(Vec<String>, bool)> {
    let args = [
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    let out = git(cwd, &args).await?;
    let out = String::from_utf8_lossy(&out);
    let words = words.to_lowercase();
    let mut hits: Vec<(bool, &str)> = out
        .split('\0')
        .filter(|p| p.to_lowercase().contains(&words))
        .map(|p| {
            let name = p.rsplit('/').next().unwrap_or(p).to_lowercase();
            (!name.contains(&words), p)
        })
        .collect();
    hits.sort();
    // A file in a conflict is listed once for each side.
    hits.dedup();
    let mut names = vec![];
    for (_, path) in hits {
        // Not one deleted since, a nested repository, or a link that leads outside.
        if !matches!(resolve(root, path).await, Ok(Some(full)) if full.is_file()) {
            continue;
        }
        if names.len() == NAMES {
            return Ok((names, true));
        }
        names.push(path.to_owned());
    }
    Ok((names, false))
}

/// The lines of tracked and new text files that have the words.
async fn lines(cwd: &str, words: &str) -> Result<(Vec<pb::FoundLine>, bool)> {
    let args = [
        "grep",
        "-n",
        "-I",
        "-i",
        "-F",
        "-z",
        "--untracked",
        "--no-color",
        "--full-name",
        "--no-column",
        "-e",
        words,
    ];
    let mut git = git_command(cwd, &args, &[])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Precondition(format!("Could not run git: {e}")))?;
    let out = git.stdout.take().expect("piped");
    let mut out = BufReader::new(out.take(SEARCH_BYTES));
    let all = async {
        let (mut lines, mut bytes) = (vec![], vec![]);
        while out.read_until(b'\n', &mut bytes).await? > 0 {
            // Dropping git, when this returns, ends it.
            if lines.len() == LINES {
                return Ok((lines, true));
            }
            let line = String::from_utf8_lossy(&bytes);
            if let Some((path, number, text)) = found(line.trim_end_matches(['\n', '\r'])) {
                lines.push(pb::FoundLine {
                    path: path.into(),
                    line: number,
                    text: cut(text, words),
                    ..Default::default()
                });
            }
            bytes.clear();
        }
        if out.get_ref().limit() == 0 {
            return Ok((lines, true));
        }
        // 1: nothing was found.
        match git.wait().await?.code() {
            Some(0 | 1) => Ok((lines, false)),
            _ => Err(std::io::Error::other("git grep failed")),
        }
    };
    tokio::time::timeout(GIT_TIMEOUT, all)
        .await
        .map_err(|_| AppError::Precondition("Git took too long to answer.".into()))?
        .map_err(|e| git_failed(&args, e.to_string().as_bytes()))
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Anvil can't save files right now: {e}"))
}

/// Writes `text` when the file still has this hash (empty: when there is none).
pub struct Save {
    /// Resolved, and one Anvil has.
    root: PathBuf,
    path: String,
    hash: String,
    text: String,
}

requests!(FilesServer, Call {
    Save => Result<(SaveEnd, Option<pb::FileContents>)>, timeout = INFINITY;
});
crate::casts!(FilesServer, Cast {});

/// Saves one file at a time, so of two saves of one version the second sees what the first wrote.
pub struct FilesServer;

impl GenServer for FilesServer {
    type Args = ();
    type Call = Call;
    type Cast = Cast;
    type Info = ();

    async fn init(_: (), _: &Ctx<Self>) -> std::result::Result<Self, String> {
        Ok(Self)
    }
}

impl HandleCall<Save> for FilesServer {
    async fn handle_call(&mut self, msg: Save, _: &Ctx<Self>) -> Reply<Self, Save> {
        Reply::now(save(msg).await)
    }
}

async fn save(s: Save) -> Result<(SaveEnd, Option<pb::FileContents>)> {
    let Some(full) = resolve(&s.root, &s.path).await? else {
        if !s.hash.is_empty() {
            return Ok((SaveEnd::Deleted, None));
        }
        let (folder, name) = match s.path.rsplit_once('/') {
            Some(parts) => parts,
            None => ("", s.path.as_str()),
        };
        let full = existing(&s.root, folder).await?.join(name);
        if tokio::fs::symlink_metadata(&full).await.is_ok() {
            return Err(refused(format!("{} is a link to nothing.", s.path)));
        }
        return write(&full, &s.path, None, s.text).await;
    };
    let (file, raw) = read(&full, &s.path).await?;
    match raw {
        Some(raw) if file.hash == s.hash => {
            let text = restore(&raw, &s.text);
            match text == raw {
                true => Ok((SaveEnd::Saved, Some(file))),
                false => write(&full, &s.path, Some(raw), text).await,
            }
        }
        _ => Ok((SaveEnd::Changed, Some(file))),
    }
}

/// Puts `text` at `full` in one step, a new file renamed over `old`, with its permissions: a reader sees the old text or
/// the new, never half. A hard link to the old file keeps the old text.
async fn write(
    full: &Path,
    path: &str,
    old: Option<String>,
    text: String,
) -> Result<(SaveEnd, Option<pb::FileContents>)> {
    if text.len() > TEXT_BYTES {
        return Err(refused(format!(
            "{path} would be over 1 MB. Edit it on the Mac."
        )));
    }
    let failed = |e| failed(path, e);
    let mode = match old {
        Some(_) => {
            // A rename would replace a file that can't be written: ask first.
            tokio::fs::OpenOptions::new()
                .write(true)
                .open(full)
                .await
                .map_err(failed)?;
            let meta = tokio::fs::metadata(full).await.map_err(failed)?;
            Some(meta.permissions())
        }
        None => None,
    };
    let beside = full.with_file_name(format!(".anvil-{:016x}", getrandom::u64().unwrap_or(0)));
    let done: Result<_> = async {
        let mut new = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&beside)
            .await
            .map_err(failed)?;
        new.write_all(text.as_bytes()).await.map_err(failed)?;
        if let Some(mode) = mode {
            new.set_permissions(mode).await.map_err(failed)?;
        }
        new.sync_all().await.map_err(failed)?;
        // Once more, right before: a program on the Mac doesn't wait for this server.
        let now = match tokio::fs::symlink_metadata(full).await {
            Ok(_) => Some(read(full, path).await?),
            Err(_) => None,
        };
        match (now, &old) {
            (None, Some(_)) => return Ok(Some((SaveEnd::Deleted, None))),
            // One that isn't text is never the version the edit started from.
            (Some((file, raw)), _) if raw.is_none() || raw != old => {
                return Ok(Some((SaveEnd::Changed, Some(file))));
            }
            _ => {}
        }
        tokio::fs::rename(&beside, full).await.map_err(failed)?;
        Ok(None)
    }
    .await;
    if !matches!(done, Ok(None)) {
        let _ = tokio::fs::remove_file(&beside).await;
    }
    Ok(match done? {
        Some(end) => end,
        None => {
            let shown = plain(&text);
            let file = pb::FileContents {
                kind: Kind::Text.into(),
                size: i64::try_from(text.len()).unwrap_or(i64::MAX),
                hash: hash(&text),
                html: formatted(path, &shown),
                text: shown,
                ..Default::default()
            };
            (SaveEnd::Saved, Some(file))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_that_appeared_meanwhile_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let full = dir.path().join("a");
        for theirs in [b"text".to_vec(), b"\0".to_vec(), vec![b'a'; TEXT_BYTES + 1]] {
            std::fs::write(&full, &theirs).unwrap();
            let (end, _) = write(&full, "a", None, "mine".into()).await.unwrap();
            assert_eq!(end, SaveEnd::Changed);
            assert!(std::fs::read(&full).unwrap() == theirs);
        }
    }

    #[test]
    fn a_status_marks_the_entries_of_a_folder() {
        let status = " M src/a.rs\0A  src/new.rs\0D  src/old/gone.rs\0?? src/fresh/\0!! src/deep/x.log\0!! src/out/\0";
        let (of, whole) = states(status, "src");
        assert_eq!(whole, State::Clean);
        let mut of: Vec<_> = of.into_iter().collect();
        of.sort_by_key(|(n, _)| *n);
        assert_eq!(
            of,
            [
                ("a.rs", State::Changed),
                ("fresh", State::New),
                ("new.rs", State::New),
                ("old", State::Changed),
                ("out", State::Ignored),
            ]
        );
        assert_eq!(states(status, "").0["src"], State::Changed);
        // Inside one that is new or ignored as a whole, but for what is said of an entry itself.
        assert_eq!(states("?? src/fresh/\0", "src/fresh/sub").1, State::New);
        let (of, whole) = states("?? new/\0!! new/x.log\0", "new");
        assert_eq!((of["x.log"], whole), (State::Ignored, State::New));
        assert_eq!(states("?? src/fresh/\0", "src/fresher").1, State::Clean);
    }

    #[test]
    fn a_long_line_is_cut_around_the_words() {
        let line = format!("{}Needle{}", "é".repeat(300), "x".repeat(300));
        let shown = cut(&line, "needle");
        assert!(shown.starts_with(&format!("…{}Needle", "é".repeat(LEAD_CHARS))));
        assert_eq!(shown.chars().count(), LINE_CHARS + 1);
        assert_eq!(cut("  a needle", "NEEDLE"), "  a needle");
        assert_eq!(
            found("a:1.rs\x0012:let x\0y"),
            Some(("a:1.rs", 12, "let x\0y"))
        );
        assert_eq!(found("a.rs\x0012\0let x"), Some(("a.rs", 12, "let x")));
    }
}
