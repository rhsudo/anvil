//! What changed in each file since the reader read it: the versions read (`file_reads`, written with the Viewed marks),
//! the reader's last submitted review, and the comparison of both with now (`anvil_core::diff::since_read`).
//!
//! A file counts from its last Viewed mark or the reader's last submitted review, whichever is later. A review has no
//! row: it is read from the forge, so one submitted on Forgejo's own page counts too.

use std::collections::HashMap;
use std::sync::Arc;

use futures::StreamExt;
use sqlx::SqlitePool;

use anvil_core::diff::files::{ChangedFile, FileStatus};
use anvil_core::diff::gaps::{GapHunk, RowKind, after_lines, matches_after, parse_patch};
use anvil_core::diff::since_read::{self, CantTell, Change, Version};
use anvil_core::diff::viewed::content_key;
use anvil_core::host_access::HostFailure;
use anvil_core::pr::review_write::ReviewEvent;
use anvil_core::workbench::iso_ms;

use crate::actors::AppError;
use crate::forge::Forge;
use crate::local::{self, LocalRef};
use crate::otp::{Ctx, HandleCall, Reply};
use crate::proto::anvil::v1 as pb;
use crate::review::moves::READS_AT_ONCE;
use crate::review::pr::{Loaded, PrActor, Src, host_error, load, marks_of, read_text, source};

/// A file as the reader marked it Viewed.
#[derive(Clone, Debug)]
pub(crate) struct FileRead {
    pub path: String,
    pub previous: Option<String>,
    pub key: String,
    pub at: i64,
    pub status: FileStatus,
    pub base_sha: String,
    pub head_sha: String,
    /// The text of an uncommitted side; a commit's is read from the commit.
    pub base_text: Option<String>,
    pub text: Option<String>,
    pub lost: Option<CantTell>,
}

/// Files marked Viewed, and every file the PR had then.
#[derive(Default)]
pub(crate) struct Reading {
    pub reads: Vec<FileRead>,
    pub paths: Vec<String>,
}

/// The reader's last submitted review: when, its commit, and where that commit left the base.
#[derive(Clone, Debug)]
pub(crate) struct Reviewed {
    at: i64,
    sha: String,
    fork: Result<String, CantTell>,
}

/// A PR's last review, kept while the PR's update time and head stay: a review moves the first.
pub(crate) type ReviewAt = (String, String, Option<Reviewed>);

/// How one file stands against what was read of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Since {
    NeverRead,
    /// Never read, and not in the PR when the reader first read any of it.
    New,
    Unchanged,
    Changed(Arc<Vec<Change>>),
    NotKnown(CantTell),
}

/// A comparison, kept while the head, the base and what was read stay.
#[derive(Clone)]
pub(crate) struct Compared {
    head: String,
    base: String,
    /// The mark or the review it counts from.
    read: String,
    since: Since,
}

/// The PR's comparisons by path.
pub(crate) type ComparedFiles = HashMap<String, Compared>;

/// What was read of a PR.
pub(crate) struct ReadState {
    rows: Vec<FileRead>,
    /// The files it had when the reader first read any of it by a mark.
    paths: Option<Vec<String>>,
    review: Option<Reviewed>,
}

fn is_uncommitted(sha: &str) -> bool {
    sha.starts_with("worktree@") || sha.starts_with("index@")
}

/// Writes the rows of files marked and removes those of files unmarked, in the marks' own transaction.
pub(super) async fn write(
    tx: &mut sqlx::SqliteConnection,
    account: &str,
    pr_url: &str,
    reading: &Reading,
    unmarked: &[&str],
) -> Result<(), sqlx::Error> {
    // A key marked again replaces its row, one from before paths were kept included.
    for key in reading
        .reads
        .iter()
        .map(|r| r.key.as_str())
        .chain(unmarked.iter().copied())
    {
        sqlx::query("DELETE FROM file_reads WHERE account = ? AND pr_url = ? AND key = ?")
            .bind(account)
            .bind(pr_url)
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    for r in &reading.reads {
        sqlx::query(
            "INSERT INTO file_reads (account, pr_url, path, key, read_at, previous_path, status, base_sha, head_sha, \
             base_text, text, lost) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(account)
        .bind(pr_url)
        .bind(&r.path)
        .bind(&r.key)
        .bind(r.at)
        .bind(&r.previous)
        .bind(r.status.as_str())
        .bind(&r.base_sha)
        .bind(&r.head_sha)
        .bind(&r.base_text)
        .bind(&r.text)
        .bind(r.lost.map(CantTell::as_str))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM file_reads WHERE account = ?1 AND pr_url = ?2 AND path = ?3 AND rowid NOT IN \
             (SELECT rowid FROM file_reads WHERE account = ?1 AND pr_url = ?2 AND path = ?3 \
              ORDER BY read_at DESC, rowid DESC LIMIT 2)",
        )
        .bind(account)
        .bind(pr_url)
        .bind(&r.path)
        .execute(&mut *tx)
        .await?;
    }
    if !reading.reads.is_empty() {
        // The first mark's list stays: a file added since is new until it is read, whatever else is marked meanwhile.
        sqlx::query(
            "INSERT OR IGNORE INTO pr_files_read (account, pr_url, paths) VALUES (?, ?, ?)",
        )
        .bind(account)
        .bind(pr_url)
        .bind(serde_json::json!(reading.paths).to_string())
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "DELETE FROM pr_files_read WHERE account = ?1 AND pr_url = ?2 AND NOT EXISTS \
         (SELECT 1 FROM file_reads WHERE account = ?1 AND pr_url = ?2 AND path <> '')",
    )
    .bind(account)
    .bind(pr_url)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

type Row = (
    String,
    Option<String>,
    String,
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The rows of a PR's files, newest first, and the files it had at the first of them.
async fn reads(
    pool: &SqlitePool,
    account: &str,
    pr_url: &str,
) -> Result<(Vec<FileRead>, Option<Vec<String>>), sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT path, previous_path, key, read_at, status, base_sha, head_sha, base_text, text, lost \
         FROM file_reads WHERE account = ? AND pr_url = ? ORDER BY read_at DESC, rowid DESC",
    )
    .bind(account)
    .bind(pr_url)
    .fetch_all(pool)
    .await?;
    let paths: Option<String> =
        sqlx::query_scalar("SELECT paths FROM pr_files_read WHERE account = ? AND pr_url = ?")
            .bind(account)
            .bind(pr_url)
            .fetch_optional(pool)
            .await?;
    let rows = rows
        .into_iter()
        .map(|r| FileRead {
            path: r.0,
            previous: r.1,
            key: r.2,
            at: r.3,
            status: FileStatus::parse(&r.4).unwrap_or_default(),
            base_sha: r.5,
            head_sha: r.6,
            base_text: r.7,
            text: r.8,
            // A reason this version doesn't know is still a reason.
            lost: r
                .9
                .map(|l| CantTell::parse(&l).unwrap_or(CantTell::Unreadable)),
        })
        .collect();
    Ok((rows, paths.and_then(|p| serde_json::from_str(&p).ok())))
}

/// The files marked Viewed, as `loaded` shows them. An uncommitted side's text is read now, and kept only when the
/// file's change is still the one that was shown: the reader never saw a later edit.
pub(crate) async fn reading(
    f: &Src,
    repo: &str,
    loaded: &Loaded,
    marked: &[&ChangedFile],
    at: i64,
) -> Reading {
    let (base_sha, head_sha) = (&loaded.merge_base, &loaded.member.head_sha);
    let mut reads = Vec::new();
    for file in marked {
        let mut read = FileRead {
            path: file.filename.clone(),
            previous: file.previous_filename.clone(),
            key: content_key(file),
            at,
            status: file.status,
            base_sha: base_sha.clone(),
            head_sha: head_sha.clone(),
            base_text: None,
            text: None,
            lost: None,
        };
        let sides = [
            (base_sha, base_path(file), FileStatus::Added),
            (head_sha, file.filename.as_str(), FileStatus::Deleted),
        ];
        let mut texts = [None, None];
        for (i, (sha, path, missing)) in sides.into_iter().enumerate() {
            if !is_uncommitted(sha) || file.status == missing {
                continue;
            }
            match read_text(f, repo, path, sha).await {
                Ok(text) => match since_read::check(&text) {
                    Ok(()) => texts[i] = Some(text),
                    Err(why) => read.lost = Some(why),
                },
                Err(_) => read.lost = Some(CantTell::NotKept),
            }
        }
        if read.lost.is_none() {
            [read.base_text, read.text] = texts;
        }
        reads.push(read);
    }
    if (is_uncommitted(base_sha) || is_uncommitted(head_sha))
        && let Src::Local(r) = f
    {
        keep_what_was_shown(r, &mut reads).await;
    }
    Reading {
        reads,
        paths: loaded.files.iter().map(|f| f.filename.clone()).collect(),
    }
}

/// Drops the texts of files whose change is no longer the one marked.
async fn keep_what_was_shown(r: &LocalRef, reads: &mut [FileRead]) {
    let now = local::load(r).await.ok();
    for read in reads.iter_mut().filter(|r| r.lost.is_none()) {
        let same = now.as_ref().is_some_and(|l| {
            l.files
                .iter()
                .any(|f| f.filename == read.path && content_key(f) == read.key)
        });
        if !same {
            (read.base_text, read.text) = (None, None);
            read.lost = Some(CantTell::NotKept);
        }
    }
}

/// The reader's last submitted review, from the forge.
async fn last_review(
    f: &Src,
    repo: &str,
    number: u64,
    account: &str,
    loaded: &Loaded,
) -> Result<Option<Reviewed>, AppError> {
    let Src::Forge(f) = f else { return Ok(None) };
    let sources = f
        .summary_sources(repo, number)
        .await
        .map_err(host_error(repo))?;
    let last = sources
        .reviews
        .iter()
        .filter(|r| {
            // Not a pending review, nor one that was dismissed (as `viewer_review`).
            r["state"]
                .as_str()
                .and_then(ReviewEvent::from_forgejo)
                .is_some()
                && r["dismissed"] != true
                && r["user"]["login"]
                    .as_str()
                    .is_some_and(|l| l.eq_ignore_ascii_case(account))
        })
        .filter_map(|r| Some((iso_ms(r["submitted_at"].as_str()?)?, r)))
        .max_by_key(|(at, _)| *at);
    let Some((at, review)) = last else {
        return Ok(None);
    };
    let sha = review["commit_id"].as_str().unwrap_or_default().to_owned();
    let fork = if sha.is_empty() {
        Err(CantTell::NoForkPoint)
    } else if sha == loaded.member.head_sha {
        Ok(loaded.merge_base.clone())
    } else {
        match f.fork_point(repo, &loaded.member.base_branch, &sha).await {
            Ok(Some(fork)) => Ok(fork),
            Ok(None) => Err(CantTell::NoForkPoint),
            Err(_) => Err(CantTell::Unreadable),
        }
    };
    Ok(Some(Reviewed { at, sha, fork }))
}

/// What was read of the PR, and its last review to keep.
pub(super) async fn read_state(
    act: &Sources,
    f: &Src,
    repo: &str,
    number: u64,
    loaded: &Loaded,
) -> Result<(ReadState, Option<ReviewAt>), AppError> {
    let url = &loaded.member.url;
    let (account, _) = marks_of(&act.queue, &act.pool, url).await?;
    if account.is_empty() {
        let none = ReadState {
            rows: vec![],
            paths: None,
            review: None,
        };
        return Ok((none, None));
    }
    let (rows, paths) = reads(&act.pool, &account, url).await?;
    let (updated, head) = (&loaded.member.updated_at, &loaded.member.head_sha);
    let kept = act
        .review
        .as_ref()
        .filter(|(u, h, _)| u == updated && h == head);
    let (review, keep) = match kept {
        Some((_, _, review)) => (review.clone(), None),
        None => {
            let review = last_review(f, repo, number, &account, loaded).await?;
            // A read that failed is tried again.
            let failed = matches!(&review, Some(r) if r.fork == Err(CantTell::Unreadable));
            let keep = (!failed).then(|| (updated.clone(), head.clone(), review.clone()));
            (review, keep)
        }
    };
    let state = ReadState {
        rows,
        paths,
        review,
    };
    Ok((state, keep))
}

/// The path a file has at the fork point.
fn base_path(file: &ChangedFile) -> &str {
    file.previous_filename.as_deref().unwrap_or(&file.filename)
}

/// Why a read of a side failed: a commit or its file that is gone, or a failure that may pass.
fn gone(e: &AppError) -> bool {
    matches!(
        e,
        AppError::Host(_, HostFailure::NotFound) | AppError::Precondition(_) | AppError::Invalid(_)
    )
}

/// The file's change now: its texts at the fork point and the head.
async fn now_texts(
    f: &Src,
    repo: &str,
    loaded: &Loaded,
    file: &ChangedFile,
) -> Result<(Option<String>, Option<String>), CantTell> {
    let base = match file.status {
        FileStatus::Added => None,
        _ => Some(
            read_text(f, repo, base_path(file), &loaded.merge_base)
                .await
                .map_err(|_| CantTell::Unreadable)?,
        ),
    };
    let text = match file.status {
        FileStatus::Deleted => None,
        _ => Some(
            read_text(f, repo, &file.filename, &loaded.member.head_sha)
                .await
                .map_err(|_| CantTell::Unreadable)?,
        ),
    };
    // The hunks and the text must be of one version: a file on disk may have changed since its diff was read.
    if let (Some(text), Some(patch)) = (&text, &file.patch)
        && !matches_after(&parse_patch(patch), &after_lines(text))
    {
        return Err(match since_read::check(text) {
            Err(why) => why,
            Ok(()) => CantTell::Unreadable,
        });
    }
    Ok((base, text))
}

/// The two texts of a file as it was marked.
async fn marked_texts(
    f: &Src,
    repo: &str,
    read: &FileRead,
) -> Result<(Option<String>, Option<String>), CantTell> {
    if let Some(why) = read.lost {
        return Err(why);
    }
    let side = async |sha: &str, path: &str, kept: &Option<String>, missing: FileStatus| {
        if read.status == missing {
            return Ok(None);
        }
        if is_uncommitted(sha) {
            return kept.clone().map(Some).ok_or(CantTell::NotKept);
        }
        match read_text(f, repo, path, sha).await {
            Ok(text) => Ok(Some(text)),
            Err(e) if gone(&e) => Err(CantTell::CommitGone),
            Err(_) => Err(CantTell::Unreadable),
        }
    };
    let old = read.previous.as_deref().unwrap_or(&read.path);
    Ok((
        side(&read.base_sha, old, &read.base_text, FileStatus::Added).await?,
        side(&read.head_sha, &read.path, &read.text, FileStatus::Deleted).await?,
    ))
}

/// The two texts of a file as it was at a reviewed commit. The fork point was read through that commit, so both exist:
/// a file that isn't found wasn't there.
async fn reviewed_texts(
    f: &Src,
    repo: &str,
    review: &Reviewed,
    file: &ChangedFile,
) -> Result<(Option<String>, Option<String>), CantTell> {
    let fork = review.fork.as_ref().map_err(|e| *e)?;
    let side = async |sha: &str, path: &str| match read_text(f, repo, path, sha).await {
        Ok(text) => Ok(Some(text)),
        Err(e) if gone(&e) => Ok(None),
        Err(_) => Err(CantTell::Unreadable),
    };
    let text = side(&review.sha, &file.filename).await?;
    if text.is_none()
        && let Some(old) = &file.previous_filename
        && side(&review.sha, old).await?.is_some()
    {
        return Err(CantTell::Renamed);
    }
    Ok((side(fork, base_path(file)).await?, text))
}

/// Compares on a blocking thread: a diff may take a while.
async fn compare(
    read: (String, Option<String>, (Option<String>, Option<String>)),
    file: &ChangedFile,
    now: (Option<String>, Option<String>),
) -> Since {
    let (path, previous) = (file.filename.clone(), file.previous_filename.clone());
    let done = tokio::task::spawn_blocking(move || {
        since_read::since_read(
            Version {
                path: &read.0,
                previous: read.1.as_deref(),
                base: read.2.0.as_deref(),
                text: read.2.1.as_deref(),
            },
            Version {
                path: &path,
                previous: previous.as_deref(),
                base: now.0.as_deref(),
                text: now.1.as_deref(),
            },
        )
    })
    .await;
    match done {
        Ok(Ok(changes)) if changes.is_empty() => Since::Unchanged,
        Ok(Ok(changes)) => Since::Changed(Arc::new(changes)),
        Ok(Err(why)) => Since::NotKnown(why),
        Err(_) => Since::NotKnown(CantTell::Unreadable),
    }
}

/// How `file` stands against what was read, and the comparison to keep when one was made.
pub(super) async fn since_of(
    f: &Src,
    repo: &str,
    loaded: &Loaded,
    file: &ChangedFile,
    state: &ReadState,
    kept: Option<&Compared>,
) -> (Since, Option<Compared>) {
    let key = content_key(file);
    let mark = state
        .rows
        .iter()
        .find(|r| r.path == file.filename || Some(&r.path) == file.previous_filename.as_ref());
    // The later of the two; a review of the same moment wins, as it read every file.
    let review = state
        .review
        .as_ref()
        .filter(|r| mark.is_none_or(|m| r.at >= m.at));
    let read = match (review, mark) {
        (Some(r), _) => format!("review:{}@{}", r.sha, r.at),
        (None, Some(m)) if m.key == key => return (Since::Unchanged, None),
        (None, Some(m)) => format!("mark:{}@{}", m.key, m.at),
        (None, None) => {
            let since = if state.rows.iter().any(|r| r.key == key) {
                Since::Unchanged
            } else if let Some(paths) = &state.paths
                && !paths.contains(&file.filename)
            {
                Since::New
            } else if state.rows.iter().any(|r| r.path.is_empty()) {
                Since::NotKnown(CantTell::MarkedBefore)
            } else {
                Since::NeverRead
            };
            return (since, None);
        }
    };
    let (head, base) = (&loaded.member.head_sha, &loaded.merge_base);
    if let Some(k) = kept.filter(|k| k.head == *head && k.base == *base && k.read == read) {
        return (k.since.clone(), None);
    }
    let since = async {
        if file.binary {
            return Err(CantTell::Binary);
        }
        let read = match (review, mark) {
            (Some(r), _) => {
                let texts = reviewed_texts(f, repo, r, file).await?;
                // The PR didn't change it at the review, so the reader hasn't seen it.
                if texts.0 == texts.1 && mark.is_none() {
                    return Ok(Since::New);
                }
                (file.filename.clone(), file.previous_filename.clone(), texts)
            }
            (None, Some(m)) => (
                m.path.clone(),
                m.previous.clone(),
                marked_texts(f, repo, m).await?,
            ),
            (None, None) => return Ok(Since::NeverRead),
        };
        let now = now_texts(f, repo, loaded, file).await?;
        Ok(compare(read, file, now).await)
    }
    .await
    .unwrap_or_else(Since::NotKnown);
    let keep = (since != Since::NotKnown(CantTell::Unreadable)).then(|| Compared {
        head: head.clone(),
        base: base.clone(),
        read,
        since: since.clone(),
    });
    (since, keep)
}

/// The new lines each hunk of the file's patch covers, first and last.
fn hunk_ranges(file: &ChangedFile) -> Vec<(i64, i64)> {
    parse_patch(file.patch.as_deref().unwrap_or_default())
        .iter()
        .map(|h| {
            let new = h.rows.iter().filter(|r| r.kind != RowKind::Del).count() as i64;
            (h.new_start, h.new_start + new - 1)
        })
        .collect()
}

/// Splits the changes into those the diff's hunks hold and those no hunk shows: changes taken back to the base.
pub(super) fn split(file: &ChangedFile, since: &Since) -> (Vec<Change>, Vec<Change>) {
    let Since::Changed(changes) = since else {
        return (vec![], vec![]);
    };
    let ranges = hunk_ranges(file);
    changes
        .iter()
        .cloned()
        .partition(|c| ranges.iter().any(|&(first, last)| c.within(first, last)))
}

/// Whether nothing in a hunk changed since it was read, and the lines read there that it no longer shows. `changes`: the
/// file's changes its hunks hold.
pub(super) fn hunk_since(
    since: Option<&Since>,
    changes: &[Change],
    hunk: &GapHunk,
) -> (bool, Vec<pb::TakenBack>) {
    match since {
        Some(Since::Unchanged) => return (true, vec![]),
        Some(Since::Changed(_)) => {}
        _ => return (false, vec![]),
    }
    let new = hunk.rows.iter().filter(|r| r.kind != RowKind::Del).count() as i64;
    let here: Vec<&Change> = changes
        .iter()
        .filter(|c| c.within(hunk.new_start, hunk.new_start + new - 1))
        .collect();
    let taken_back = here
        .iter()
        // Lines with new ones in their place changed; those the hunk shows deleted were the base's.
        .filter(|c| c.count == 0)
        .filter(|c| {
            c.gone.iter().any(|l| {
                !hunk
                    .rows
                    .iter()
                    .any(|r| r.kind == RowKind::Del && r.text.trim_end_matches('\r') == l)
            })
        })
        .map(|c| taken_back_proto(c))
        .collect();
    (here.is_empty(), taken_back)
}

fn line(n: i64) -> u32 {
    u32::try_from(n).unwrap_or(0)
}

pub(super) fn taken_back_proto(c: &Change) -> pb::TakenBack {
    pb::TakenBack {
        line: line(c.start),
        restored: line(c.count),
        lines: c.gone.clone(),
        ..Default::default()
    }
}

/// The file's answer, without the lines taken back outside its hunks (`GetFileParts` adds them).
pub(super) fn since_proto(path: &str, since: &Since) -> pb::SinceRead {
    let (added, deleted) = match since {
        Since::Changed(c) => (
            c.iter().map(|c| c.count).sum(),
            c.iter().map(|c| c.gone.len() as i64).sum(),
        ),
        _ => (0, 0),
    };
    pb::SinceRead {
        path: path.into(),
        status: match since {
            Since::NeverRead => "never-read",
            Since::New => "new",
            Since::Unchanged => "unchanged",
            Since::Changed(_) => "changed",
            Since::NotKnown(_) => "not-known",
        }
        .into(),
        why: match since {
            Since::NotKnown(why) => why.why().into(),
            _ => String::new(),
        },
        added: line(added),
        deleted: line(deleted),
        ..Default::default()
    }
}

/// What the reads off the actor need of it.
pub(crate) struct Sources {
    pool: SqlitePool,
    queue: crate::otp::Handle<crate::review::queue::QueueActor>,
    review: Option<ReviewAt>,
}

impl PrActor {
    pub(super) fn since_sources(&self, key: &str) -> Sources {
        Sources {
            pool: self.pool.clone(),
            queue: self.queue.clone(),
            review: self.reviewed.get(key).cloned(),
        }
    }

    pub(super) fn keep_since(
        &mut self,
        key: &str,
        review: Option<ReviewAt>,
        compared: impl IntoIterator<Item = (String, Compared)>,
    ) {
        if let Some(review) = review {
            self.reviewed.insert(key.to_owned(), review);
        }
        self.since
            .entry(key.to_owned())
            .or_default()
            .extend(compared);
    }
}

/// Each of the PR's files against what the reader last read of it.
pub struct GetSinceRead {
    pub repo: String,
    pub number: u64,
}

impl HandleCall<GetSinceRead> for PrActor {
    async fn handle_call(&mut self, msg: GetSinceRead, _: &Ctx<Self>) -> Reply<Self, GetSinceRead> {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let kept: ComparedFiles = self.since.get(&key).cloned().unwrap_or_default();
        let sources = self.since_sources(&key);
        let forges = self.forges.clone();
        let job = async move {
            let GetSinceRead { repo, number } = msg;
            let f = source(&forges, &repo).await?;
            let loaded = load(&f, &repo, number, cached).await?;
            // As `GetFileParts`: a read that failed is each file's reason, and is tried again on the next call.
            let Ok((state, review)) = read_state(&sources, &f, &repo, number, &loaded).await else {
                let unknown = Since::NotKnown(CantTell::Unreadable);
                let all = loaded.files.iter();
                let answers = all
                    .map(|file| (file.filename.clone(), unknown.clone(), None))
                    .collect();
                return Ok((loaded.clone(), None, answers));
            };
            let (f, repo, state, at, kept) = (&f, &repo, &state, &loaded, &kept);
            let each: Vec<_> = at
                .files
                .iter()
                .map(async |file| {
                    let known = kept.get(&file.filename);
                    let (since, keep) = since_of(f, repo, at, file, state, known).await;
                    (file.filename.clone(), since, keep)
                })
                .collect();
            let answers: Vec<_> = futures::stream::iter(each)
                .buffered(READS_AT_ONCE)
                .collect()
                .await;
            Ok::<_, AppError>((loaded.clone(), review, answers))
        };
        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (loaded, review, answers) = result?;
                act.diffs.insert(key.clone(), loaded);
                let files = answers
                    .iter()
                    .map(|(path, since, _)| since_proto(path, since))
                    .collect();
                let compared = answers
                    .into_iter()
                    .filter_map(|(path, _, keep)| Some((path, keep?)));
                act.keep_since(&key, review, compared);
                Ok(pb::GetSinceReadResponse {
                    files,
                    ..Default::default()
                })
            }
        })
    }
}
