//! Ported from Chase's crates/chase-index (scanner.rs, db.rs, sync.rs, fts.rs, watcher.rs at 8074ebd; MIT, Pascal
//! Seeber; THIRD_PARTY_NOTICES.md), cut to FTS5 and BM25: no embeddings, no symbol or file-name search. The index
//! behind the agents' `code_search`: one SQLite file per repository beside Anvil's database, built on the
//! repository's first search. Chunk ids stay stable across re-index (an unchanged chunk keeps its row), so later
//! embeddings can be keyed by them.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anvil_core::code::index::{
    TextChunk, chunk_text, fts_query, is_excluded, reconcile_targets, snippet,
};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::actors::AppError;
use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY, Reply,
    ReplyTo,
};
use crate::{casts, requests};

type Result<T> = std::result::Result<T, sqlx::Error>;

/// Larger files are recorded but not searchable.
const MAX_FILE_BYTES: u64 = 1_048_576;
const BINARY_PROBE_BYTES: u64 = 8192;
const WRITE_BATCH_FILES: usize = 200;

/// `IF NOT EXISTS`, never dropped and rebuilt: a schema change must migrate, or chunk ids would change.
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  mtime_ms INTEGER NOT NULL,
  size INTEGER NOT NULL,
  kind TEXT NOT NULL,
  hash TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chunks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  start_line INTEGER NOT NULL,
  end_line INTEGER NOT NULL,
  text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_chunks_file ON chunks(file_id);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(
  text,
  content='chunks',
  content_rowid='id',
  tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS chunks_ai AFTER INSERT ON chunks BEGIN
  INSERT INTO chunks_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER IF NOT EXISTS chunks_ad AFTER DELETE ON chunks BEGIN
  INSERT INTO chunks_fts(chunks_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER IF NOT EXISTS chunks_au AFTER UPDATE OF text ON chunks BEGIN
  INSERT INTO chunks_fts(chunks_fts, rowid, text) VALUES ('delete', old.id, old.text);
  INSERT INTO chunks_fts(rowid, text) VALUES (new.id, new.text);
END;
"#;

/// One search hit: the file (relative to the repository, `/`-separated), the line and its text, and the chunk it came
/// from.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub snippet: String,
    pub chunk_id: i64,
}

/// The repositories' indexes: a `gen_server` (docs/decisions.md, OTP actors) that owns every open index and its
/// watcher. A search is answered from a worker; a repository's first search opens (and builds) its index off the loop
/// while later searches for it wait; the watcher's changes come in as casts and are rescanned in batches, one at a
/// time per repository. A crash drops every open index and watcher; the next search opens it again.
#[derive(Clone, Default)]
pub struct CodeIndex {
    server: Handle<IndexServer>,
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Anvil's code index is unavailable: {e}"))
}

impl CodeIndex {
    /// The index files go in `dir` (`<db dir>/code-index`).
    pub fn child_spec(&self, dir: PathBuf) -> ChildSpec {
        ChildSpec::worker("code_index", &self.server, dir)
    }

    /// The best `limit` hits for `query` in the repository at `root`, by BM25; one per line.
    pub async fn search(
        &self,
        root: &Path,
        query: &str,
        limit: u32,
    ) -> std::result::Result<Vec<Hit>, AppError> {
        // Canonical, so the watcher's paths (macOS reports /private/var for /var) are under it.
        let root = tokio::fs::canonicalize(root)
            .await
            .map_err(|e| AppError::Invalid(format!("{}: {e}", root.display())))?;
        let msg = index::Search {
            root,
            query: query.to_owned(),
            limit,
        };
        self.server.send(msg).await.map_err(down)?
    }
}

pub mod index {
    use super::*;

    pub struct Search {
        pub root: PathBuf,
        pub query: String,
        pub limit: u32,
    }
    /// The watcher saw `path` change under the repository at `root`.
    pub struct Changed {
        pub root: PathBuf,
        pub path: PathBuf,
    }

    requests!(IndexServer, Call {
        Search => std::result::Result<Vec<Hit>, AppError>, timeout = INFINITY;
    });
    casts!(IndexServer, Cast { Changed });
}

pub enum Info {
    /// A repository's index opened (and was built), or failed to.
    Opened(
        PathBuf,
        std::result::Result<(Arc<Store>, notify::RecommendedWatcher), String>,
    ),
    /// Time to rescan what changed in this repository.
    Flush(PathBuf),
    /// A rescan ended.
    Reconciled(PathBuf, std::result::Result<(), String>),
}

type Waiter = (
    index::Search,
    ReplyTo<std::result::Result<Vec<Hit>, AppError>>,
);

enum Repo {
    /// Being built: searches wait, changes are kept for after.
    Opening {
        waiting: Vec<Waiter>,
        changed: Vec<PathBuf>,
    },
    Open(Open),
}

struct Open {
    store: Arc<Store>,
    /// Dropping it ends the watch.
    _watcher: notify::RecommendedWatcher,
    /// Paths changed since the last rescan started.
    changed: Vec<PathBuf>,
    /// A rescan is running (or a flush is due): one at a time.
    busy: bool,
    flush_due: bool,
}

pub struct IndexServer {
    dir: PathBuf,
    /// shortcut: a repository's index and watcher stay open from its first search until Anvil quits (or this server
    /// restarts); close idle ones if many repositories get searched.
    repos: HashMap<PathBuf, Repo>,
}

impl GenServer for IndexServer {
    type Args = PathBuf;
    type Call = index::Call;
    type Cast = index::Cast;
    type Info = Info;

    async fn init(dir: PathBuf, _me: &Ctx<Self>) -> std::result::Result<Self, String> {
        prune(&dir).await;
        Ok(Self {
            dir,
            repos: HashMap::new(),
        })
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Opened(root, opened) => {
                let Some(Repo::Opening { waiting, changed }) = self.repos.remove(&root) else {
                    return Flow::Continue;
                };
                match opened {
                    Ok((store, watcher)) => {
                        for (search, port) in waiting {
                            let store = store.clone();
                            tokio::spawn(async move {
                                port.reply(
                                    store
                                        .search(&search.query, search.limit)
                                        .await
                                        .map_err(AppError::from),
                                );
                            });
                        }
                        let mut open = Open {
                            store,
                            _watcher: watcher,
                            changed,
                            busy: false,
                            flush_due: false,
                        };
                        schedule(&root, &mut open, me);
                        self.repos.insert(root, Repo::Open(open));
                    }
                    // The next search tries again.
                    Err(e) => {
                        for (_, port) in waiting {
                            port.reply(Err(AppError::Precondition(format!(
                                "The code index of {} could not be built: {e}",
                                root.display()
                            ))));
                        }
                    }
                }
            }
            Info::Flush(root) => {
                if let Some(Repo::Open(open)) = self.repos.get_mut(&root) {
                    open.flush_due = false;
                    let targets = reconcile_targets(&root, std::mem::take(&mut open.changed));
                    let store = open.store.clone();
                    open.busy = true;
                    let r = root.clone();
                    me.monitor(
                        tokio::spawn(async move { store.reconcile(targets).await }),
                        move |done| {
                            Info::Reconciled(
                                r,
                                match done {
                                    Ok(Ok(())) => Ok(()),
                                    Ok(Err(e)) => Err(e.to_string()),
                                    Err(reason) => Err(reason.to_string()),
                                },
                            )
                        },
                    );
                }
            }
            Info::Reconciled(root, done) => {
                if let Err(e) = done {
                    eprintln!("anvil: updating {}'s code index: {e}", root.display());
                }
                if let Some(Repo::Open(open)) = self.repos.get_mut(&root) {
                    open.busy = false;
                    schedule(&root, open, me);
                }
            }
        }
        Flow::Continue
    }
}

/// Changes settle for this long before a rescan.
const WATCH_QUIET_PERIOD: Duration = Duration::from_millis(300);

/// A rescan of what changed, after the quiet period, unless one is running or already due.
fn schedule(root: &Path, open: &mut Open, me: &Ctx<IndexServer>) {
    if !open.changed.is_empty() && !open.busy && !open.flush_due {
        open.flush_due = true;
        me.send_after(WATCH_QUIET_PERIOD, Info::Flush(root.to_path_buf()));
    }
}

impl HandleCall<index::Search> for IndexServer {
    async fn handle_call(
        &mut self,
        msg: index::Search,
        me: &Ctx<Self>,
    ) -> Reply<Self, index::Search> {
        match self.repos.get_mut(&msg.root) {
            Some(Repo::Open(open)) => {
                let store = open.store.clone();
                Reply::off(async move { Ok(store.search(&msg.query, msg.limit).await?) })
            }
            Some(Repo::Opening { .. }) => Reply::hold(move |s: &mut Self, port| {
                if let Some(Repo::Opening { waiting, .. }) = s.repos.get_mut(&msg.root) {
                    waiting.push((msg, port));
                }
            }),
            None => {
                let (dir, root, handle) = (self.dir.clone(), msg.root.clone(), me.handle());
                self.repos.insert(
                    root.clone(),
                    Repo::Opening {
                        waiting: vec![],
                        changed: vec![],
                    },
                );
                let r = root.clone();
                me.monitor(tokio::spawn(open(dir, root, handle)), move |done| {
                    Info::Opened(
                        r,
                        match done {
                            Ok(Ok(opened)) => Ok(opened),
                            Ok(Err(e)) => Err(e.to_string()),
                            Err(reason) => Err(reason.to_string()),
                        },
                    )
                });
                Reply::hold(move |s: &mut Self, port| {
                    if let Some(Repo::Opening { waiting, .. }) = s.repos.get_mut(&msg.root) {
                        waiting.push((msg, port));
                    }
                })
            }
        }
    }
}

impl HandleCast<index::Changed> for IndexServer {
    async fn handle_cast(&mut self, msg: index::Changed, me: &Ctx<Self>) -> Flow {
        match self.repos.get_mut(&msg.root) {
            Some(Repo::Opening { changed, .. }) => changed.push(msg.path),
            Some(Repo::Open(open)) => {
                open.changed.push(msg.path);
                schedule(&msg.root, open, me);
            }
            None => {}
        }
        Flow::Continue
    }
}

/// The index file of the repository at `root`.
fn index_file(dir: &Path, root: &Path) -> PathBuf {
    let digest = Sha256::digest(root.to_string_lossy().as_bytes());
    let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{name}.db"))
}

/// Opens (creating and building) the index of the repository at `root`, watching it first: a change during the
/// build is caught by the build or by the watch.
async fn open(
    dir: PathBuf,
    root: PathBuf,
    server: Handle<IndexServer>,
) -> Result<(Arc<Store>, notify::RecommendedWatcher)> {
    tokio::fs::create_dir_all(&dir).await?;
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(index_file(&dir, &root))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await?;
    sqlx::raw_sql(SCHEMA).execute(&pool).await?;
    // Which folder it indexes, so an index whose folder is gone can be removed (prune).
    sqlx::query("INSERT OR REPLACE INTO meta(key, value) VALUES ('root', ?)")
        .bind(root.to_string_lossy())
        .execute(&pool)
        .await?;
    let store = Arc::new(Store {
        root: root.clone(),
        pool,
    });
    let watcher = watch(&root, server)?;
    store.reconcile(vec![root]).await?;
    Ok((store, watcher))
}

/// Removes the index of every repository whose folder no longer exists (a removed worktree): each index holds a copy
/// of its repository's text. An index without its folder recorded is left alone.
async fn prune(dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "db") {
            continue;
        }
        let Ok(pool) =
            SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path).read_only(true))
                .await
        else {
            continue;
        };
        let root: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key = 'root'")
            .fetch_optional(&pool)
            .await
            .ok()
            .flatten();
        pool.close().await;
        if let Some(root) = root
            && !tokio::fs::try_exists(&root).await.unwrap_or(true)
        {
            for suffix in ["", "-wal", "-shm"] {
                let mut file = path.clone().into_os_string();
                file.push(suffix);
                if let Err(e) = tokio::fs::remove_file(&file).await
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    eprintln!("anvil: removing the code index of {root}: {e}");
                }
            }
        }
    }
}

/// Watches the repository; each change is cast to the server, which batches them.
fn watch(root: &Path, server: Handle<IndexServer>) -> Result<notify::RecommendedWatcher> {
    let event_root = root.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let event = match res {
            Ok(event) => event,
            Err(e) => {
                eprintln!(
                    "anvil: watching {} for code_search: {e}",
                    event_root.display()
                );
                return;
            }
        };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        let paths = if event.need_rescan() {
            vec![event_root.clone()]
        } else {
            event.paths
        };
        for path in paths {
            let msg = index::Changed {
                root: event_root.clone(),
                path,
            };
            // The server is down: its restart drops this watcher, and the next search watches anew.
            if server.cast(msg).is_err() {
                return;
            }
        }
    })
    .map_err(std::io::Error::other)?;
    notify::Watcher::watch(&mut watcher, root, notify::RecursiveMode::Recursive)
        .map_err(std::io::Error::other)?;
    Ok(watcher)
}

pub struct Store {
    root: PathBuf,
    pool: SqlitePool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    mtime_ms: i64,
    size: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Text,
    Binary,
    TooLarge,
}

impl FileKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Binary => "binary",
            Self::TooLarge => "too_large",
        }
    }
}

struct ScannedFile {
    rel_path: String,
    stamp: Stamp,
    kind: FileKind,
    hash: String,
    chunks: Vec<TextChunk>,
}

impl Store {
    async fn search(&self, query: &str, limit: u32) -> Result<Vec<Hit>> {
        let fts = fts_query(query);
        if fts.is_empty() {
            return Ok(vec![]);
        }
        // Twice the limit: overlapping windows can give the same line twice.
        let rows: Vec<(i64, String, u32, String)> = sqlx::query_as(
            "SELECT c.id, c.path, c.start_line, c.text FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid \
             WHERE chunks_fts MATCH ? ORDER BY bm25(chunks_fts) LIMIT ?",
        )
        .bind(fts)
        .bind(limit.saturating_mul(2))
        .fetch_all(&self.pool)
        .await?;
        let mut hits: Vec<Hit> = Vec::new();
        for (chunk_id, path, start_line, text) in rows {
            let (line, snippet) = snippet(&text, start_line, query);
            if !hits.iter().any(|h| h.path == path && h.line == line) {
                hits.push(Hit {
                    path,
                    line,
                    snippet,
                    chunk_id,
                });
            }
        }
        hits.truncate(limit as usize);
        Ok(hits)
    }

    /// Brings the files at and under `targets` up to date: vanished ones removed, changed ones rescanned.
    async fn reconcile(&self, targets: Vec<PathBuf>) -> Result<()> {
        if targets.is_empty() {
            return Ok(());
        }
        // One at a time per repository: the server starts the next only when this one ends.
        let (root, walk) = (self.root.clone(), targets.clone());
        let on_disk = tokio::task::spawn_blocking(move || stamps_within(&root, &walk))
            .await
            .map_err(std::io::Error::other)??;
        let known = self.known_stamps(&targets).await?;
        let vanished: Vec<&String> = known
            .keys()
            .filter(|rel| !on_disk.contains_key(*rel))
            .collect();
        let mut stale: Vec<PathBuf> = on_disk
            .iter()
            .filter(|(rel, (_, stamp))| known.get(*rel) != Some(stamp))
            .map(|(_, (path, _))| path.clone())
            .collect();
        stale.sort();

        for batch in vanished.chunks(WRITE_BATCH_FILES) {
            let mut tx = crate::begin(&self.pool).await?;
            for rel in batch {
                delete_file(&mut tx, rel).await?;
            }
            tx.commit().await?;
        }
        for batch in stale.chunks(WRITE_BATCH_FILES) {
            let (root, batch) = (self.root.clone(), batch.to_vec());
            let scanned = tokio::task::spawn_blocking(move || {
                batch
                    .iter()
                    // An unreadable file is left out, as if gone: one bad file never fails the rest.
                    .map(|path| {
                        Ok((
                            rel_path(&root, path)?,
                            scan_file(&root, path).ok().flatten(),
                        ))
                    })
                    .collect::<std::io::Result<Vec<_>>>()
            })
            .await
            .map_err(std::io::Error::other)??;
            let mut tx = crate::begin(&self.pool).await?;
            for (rel, file) in &scanned {
                match file {
                    Some(file) => write_file(&mut tx, file).await?,
                    // Gone between the walk and the read.
                    None => delete_file(&mut tx, rel).await?,
                }
            }
            tx.commit().await?;
        }
        Ok(())
    }

    async fn known_stamps(&self, targets: &[PathBuf]) -> Result<HashMap<String, Stamp>> {
        let mut known = HashMap::new();
        for target in targets {
            let rows: Vec<(String, i64, i64)> = if *target == self.root {
                sqlx::query_as("SELECT path, mtime_ms, size FROM files")
                    .fetch_all(&self.pool)
                    .await?
            } else {
                // The target itself, or a file under it: `dir/` ≤ path < `dir0` (`0` follows `/`).
                sqlx::query_as(
                    "SELECT path, mtime_ms, size FROM files \
                     WHERE path = ?1 OR (path > ?1 || '/' AND path < ?1 || '0')",
                )
                .bind(rel_path(&self.root, target)?)
                .fetch_all(&self.pool)
                .await?
            };
            for (path, mtime_ms, size) in rows {
                known.insert(path, Stamp { mtime_ms, size });
            }
        }
        Ok(known)
    }
}

/// Every file at or under `targets` the walk sees (gitignore rules applied, `.git` skipped), with its stamp.
fn stamps_within(root: &Path, targets: &[PathBuf]) -> Result<HashMap<String, (PathBuf, Stamp)>> {
    let filter_root = root.to_path_buf();
    let filter_targets = targets.to_vec();
    let mut found = HashMap::new();
    for entry in ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(move |entry| {
            let path = entry.path();
            !is_excluded(&filter_root, path)
                && filter_targets
                    .iter()
                    .any(|t| t.starts_with(path) || path.starts_with(t))
        })
        .build()
    {
        // An unreadable folder or file is skipped: one bad path never fails the rest of the repository.
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.into_path();
        if let Ok(Some(stamp)) = stat_file(&path) {
            found.insert(rel_path(root, &path)?, (path, stamp));
        }
    }
    Ok(found)
}

fn rel_path(root: &Path, path: &Path) -> std::io::Result<String> {
    let outside =
        || std::io::Error::other(format!("{} is outside {}", path.display(), root.display()));
    let rel = path.strip_prefix(root).map_err(|_| outside())?;
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(outside());
    }
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

fn not_found_as_none<T>(result: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn stamp_of(meta: &std::fs::Metadata) -> std::io::Result<Stamp> {
    Ok(Stamp {
        mtime_ms: meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64),
        size: meta.len() as i64,
    })
}

fn stat_file(path: &Path) -> std::io::Result<Option<Stamp>> {
    match not_found_as_none(std::fs::metadata(path))? {
        Some(meta) if meta.is_file() => Ok(Some(stamp_of(&meta)?)),
        _ => Ok(None),
    }
}

/// The file as it is now; `None` when it is gone. Binary (a NUL in the first 8 KiB) and too-large files are recorded
/// without chunks.
fn scan_file(root: &Path, path: &Path) -> std::io::Result<Option<ScannedFile>> {
    let Some(meta) = not_found_as_none(std::fs::metadata(path))? else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    let rel_path = rel_path(root, path)?;
    let stamp = stamp_of(&meta)?;
    let unindexed = |kind| ScannedFile {
        rel_path: rel_path.clone(),
        stamp,
        kind,
        hash: String::new(),
        chunks: vec![],
    };
    if meta.len() > MAX_FILE_BYTES {
        return Ok(Some(unindexed(FileKind::TooLarge)));
    }
    let Some(mut reader) = not_found_as_none(std::fs::File::open(path))? else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&mut reader)
        .take(BINARY_PROBE_BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok(Some(unindexed(FileKind::Binary)));
    }
    reader.read_to_end(&mut bytes)?;
    let hash = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(Some(ScannedFile {
        rel_path,
        stamp,
        kind: FileKind::Text,
        hash,
        chunks: chunk_text(&String::from_utf8_lossy(&bytes)),
    }))
}

async fn delete_file(tx: &mut Transaction<'_, Sqlite>, rel: &str) -> Result<()> {
    sqlx::query("DELETE FROM files WHERE path = ?")
        .bind(rel)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn write_file(tx: &mut Transaction<'_, Sqlite>, file: &ScannedFile) -> Result<()> {
    let kind = file.kind.as_str();
    let existing: Option<(String, String)> =
        sqlx::query_as("SELECT kind, hash FROM files WHERE path = ?")
            .bind(&file.rel_path)
            .fetch_optional(&mut **tx)
            .await?;
    // Touched but the same: only its stamp changes.
    if existing
        .as_ref()
        .is_some_and(|(k, h)| k == kind && *h == file.hash)
    {
        sqlx::query("UPDATE files SET mtime_ms = ?, size = ? WHERE path = ?")
            .bind(file.stamp.mtime_ms)
            .bind(file.stamp.size)
            .bind(&file.rel_path)
            .execute(&mut **tx)
            .await?;
        return Ok(());
    }
    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files(path, mtime_ms, size, kind, hash) VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT(path) DO UPDATE SET mtime_ms = excluded.mtime_ms, size = excluded.size, \
         kind = excluded.kind, hash = excluded.hash RETURNING id",
    )
    .bind(&file.rel_path)
    .bind(file.stamp.mtime_ms)
    .bind(file.stamp.size)
    .bind(kind)
    .bind(&file.hash)
    .fetch_one(&mut **tx)
    .await?;
    replace_chunks(tx, file_id, &file.rel_path, &file.chunks).await
}

/// The file's chunks become `chunks`. A chunk whose text is already stored keeps its row and id (only its lines move);
/// the rest are inserted, and stored chunks no longer there are deleted.
async fn replace_chunks(
    tx: &mut Transaction<'_, Sqlite>,
    file_id: i64,
    rel: &str,
    chunks: &[TextChunk],
) -> Result<()> {
    let rows: Vec<(i64, u32, u32, String)> = sqlx::query_as(
        "SELECT id, start_line, end_line, text FROM chunks WHERE file_id = ? ORDER BY id DESC",
    )
    .bind(file_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing: HashMap<String, Vec<(i64, u32, u32)>> = HashMap::new();
    for (id, start, end, text) in rows {
        existing.entry(text).or_default().push((id, start, end));
    }
    for chunk in chunks {
        match existing.get_mut(&chunk.text).and_then(Vec::pop) {
            Some((id, start, end)) => {
                if (start, end) != (chunk.start_line, chunk.end_line) {
                    sqlx::query("UPDATE chunks SET start_line = ?, end_line = ? WHERE id = ?")
                        .bind(chunk.start_line)
                        .bind(chunk.end_line)
                        .bind(id)
                        .execute(&mut **tx)
                        .await?;
                }
            }
            None => {
                sqlx::query(
                    "INSERT INTO chunks(file_id, path, start_line, end_line, text) VALUES (?, ?, ?, ?, ?)",
                )
                .bind(file_id)
                .bind(rel)
                .bind(chunk.start_line)
                .bind(chunk.end_line)
                .bind(&chunk.text)
                .execute(&mut **tx)
                .await?;
            }
        }
    }
    for (id, _, _) in existing.into_values().flatten() {
        sqlx::query("DELETE FROM chunks WHERE id = ?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
