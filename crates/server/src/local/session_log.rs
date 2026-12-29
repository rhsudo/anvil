//! A session's CLI transcript file: the shared lookup for issue conversations (read in full), model-stall detection and
//! whether a paused session was mid-turn (the tail, parsed by `transcript::last_entry`). A purpose session's is in Anvil's
//! own CLI directory; an ordinary one runs the reader's setup, so its file is theirs (their Claude Code folder, or the
//! file pi reported): only its tail is read, never written, logged or shown. Safe: a session id never escapes the folder
//! searched, and a missing or unreadable file is simply `None`.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anvil_core::local::transcript::{self, LastEntry};
use sqlx::SqlitePool;

/// A log's tail read for stall detection: enough for its last entries, never the whole file.
const TAIL_BYTES: u64 = 64 * 1024;

/// Anvil's own CLI directory, beside the database (`<data>/cli`).
fn cli_root(pool: &SqlitePool) -> PathBuf {
    let db = pool.connect_options().get_filename().to_owned();
    db.parent().unwrap_or(Path::new(".")).join("cli")
}

/// Where `kind` keeps its logs under Anvil's CLI directory.
fn logs(pool: &SqlitePool, kind: &str) -> Option<PathBuf> {
    let root = cli_root(pool);
    match kind {
        "claude" => Some(root.join("claude/projects")),
        "pi" => Some(root.join("pi/sessions")),
        _ => None,
    }
}

/// The transcript file of `kind`'s `session` under `dir`, if the CLI wrote one. Claude Code names it
/// `<session>.jsonl`, pi `<timestamp>_<session>.jsonl`; one folder per working directory, searched rather than
/// re-derived. A session id with a path separator or `..` is refused.
fn find_file(dir: &Path, kind: &str, session: &str) -> Option<PathBuf> {
    if session.is_empty()
        || session.contains(['/', '\\'])
        || session.contains("..")
        || session.chars().any(char::is_control)
    {
        return None;
    }
    let name = format!("{session}.jsonl");
    let pi_suffix = format!("_{session}.jsonl");
    for project in std::fs::read_dir(dir).ok()?.flatten() {
        for f in std::fs::read_dir(project.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let file = f.file_name();
            let file = file.to_string_lossy();
            let found = match kind {
                "claude" => file == name,
                "pi" => file == name || file.ends_with(&pi_suffix),
                _ => false,
            };
            if found {
                return Some(f.path());
            }
        }
    }
    None
}

/// A session's whole transcript, for issue conversations. `None` when the CLI wrote none.
pub fn transcript(pool: &SqlitePool, kind: &str, session: &str) -> Option<String> {
    let path = find_file(&logs(pool, kind)?, kind, session)?;
    std::fs::read_to_string(path).ok()
}

/// The last entry of a session's log, reading only its tail. `None` when the log is missing, unreadable, or its last
/// entry has no timestamp (never a stall).
pub fn last_entry(pool: &SqlitePool, kind: &str, session: &str) -> Option<LastEntry> {
    last_entry_at(&find_file(&logs(pool, kind)?, kind, session)?)
}

/// `last_entry` of a Claude Code session that runs the reader's own setup: its log is under their config folder.
pub fn readers_last_entry(config: &Path, session: &str) -> Option<LastEntry> {
    last_entry_at(&find_file(&config.join("projects"), "claude", session)?)
}

/// `last_entry` of the log at `path`.
pub fn last_entry_at(path: &Path) -> Option<LastEntry> {
    transcript::last_entry(&read_tail(path, TAIL_BYTES)?)
}

/// Reads at most `max` bytes from the end of `path`; when it starts mid-file, drops the partial first line.
fn read_tail(path: &Path, max: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(max);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0
        && let Some(i) = text.find('\n')
    {
        text = text[i + 1..].to_owned();
    }
    Some(text)
}
