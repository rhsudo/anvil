//! G10: review threads, drafts, posting and submitting reviews, and threads resolved in Anvil. Every request reads
//! the PR (its diff is kept per head in `PrActor`) and its code comments again, so the page always shows Forgejo's
//! state after a write. Drafts and local resolutions are the signed-in account's, in SQLite.

use std::collections::HashSet;

use sqlx::SqlitePool;

use anvil_core::diff::gaps::Side;
use anvil_core::diff::lines::patch_lines;
use anvil_core::host_actors::same_login;
use anvil_core::markdown::{Links, render};
use anvil_core::pr::review_threads::{DiffLines, Thread, group_threads};
use anvil_core::pr::review_write::{
    DraftComment, PrNow, ReviewEvent, check_range, plan_comment, plan_review, quoted_reply, ranged,
};
use anvil_core::workbench::PrState;

use crate::actors::{self, AppError};
use crate::forge::{Forge, RepoForge};
use crate::otp::{Ctx, Handle, HandleCall, Reply};
use crate::proto::anvil::v1 as pb;
use crate::review::pr::{Loaded, PrActor, Src, host_error, load, load_forge, source};
use crate::review::queue::{Account, QueueActor};

pub enum Op {
    Get,
    Save(pb::ReviewDraft),
    Delete(String),
    Post {
        path: String,
        side: String,
        /// The first line of a range that ends at `line`; 0 for one line.
        start_line: u32,
        line: u32,
        body: String,
        head_sha: String,
        /// A thread id: post on its line, quoting its last comment.
        reply_to: String,
    },
    Submit {
        event: String,
        body: String,
        head_sha: String,
    },
    Resolve {
        thread: String,
        resolved: bool,
    },
}

#[derive(Default)]
pub struct Written {
    pub threads: pb::ReviewThreads,
    pub folded: u32,
    pub url: String,
}

pub struct Comments {
    pub repo: String,
    pub number: u64,
    pub op: Op,
}

fn side_of(s: &str) -> Result<Side, AppError> {
    match s {
        "before" => Ok(Side::Before),
        "after" => Ok(Side::After),
        _ => Err(AppError::Invalid("A side is before or after.".into())),
    }
}

fn side_name(s: Side) -> &'static str {
    match s {
        Side::Before => "before",
        Side::After => "after",
    }
}

fn now_ms() -> i64 {
    crate::ai::guide::now_ms()
}

/// Whose comments: on a Local PR (a local key), the local reader's, signed in to Forgejo or not.
async fn account(queue: &Handle<QueueActor>, repo: &str) -> Result<String, AppError> {
    if crate::local::parse_key(repo).is_some() {
        return Ok(LOCAL_ACCOUNT.into());
    }
    queue
        .send(Account)
        .await
        .map_err(|_| AppError::Precondition("Sign in to comment.".into()))?
}

type DraftRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
);

/// The account a local review's drafts belong to: no sign-in is needed (G14).
pub(crate) const LOCAL_ACCOUNT: &str = "local";

pub(crate) async fn drafts(
    pool: &SqlitePool,
    account: &str,
    pr: &str,
) -> Result<Vec<pb::ReviewDraft>, AppError> {
    let rows: Vec<DraftRow> = sqlx::query_as(
        "SELECT id, path, side, line, body, head_sha, reply_to, severity, reasoning, ai_run, start_line \
         FROM review_drafts WHERE account = ? AND pr = ? ORDER BY created_ms",
    )
    .bind(account)
    .bind(pr)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                path,
                side,
                line,
                body,
                head_sha,
                reply_to,
                severity,
                reasoning,
                ai_run,
                start,
            )| {
                pb::ReviewDraft {
                    id,
                    path,
                    side,
                    line: line as u32,
                    body,
                    head_sha,
                    reply_to,
                    severity,
                    reasoning,
                    ai: !ai_run.is_empty(),
                    start_line: start as u32,
                    ..Default::default()
                }
            },
        )
        .collect())
}

async fn resolved(pool: &SqlitePool, account: &str, pr: &str) -> Result<HashSet<String>, AppError> {
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT thread FROM resolved_threads WHERE account = ? AND pr = ?")
            .bind(account)
            .bind(pr)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

/// The threads the forge has now, placed on the PR's current diff.
async fn read_threads(
    f: &RepoForge,
    repo: &str,
    number: u64,
    lines: &DiffLines,
) -> Result<Vec<Thread>, AppError> {
    let comments = f
        .review_comments(repo, number)
        .await
        .map_err(host_error(repo))?;
    Ok(group_threads(comments, lines))
}

/// A reply's text for Forgejo: the thread's last comment quoted above it. A thread that is gone leaves it as written.
fn quote(threads: &[Thread], pr_url: &str, thread: &str, body: &str) -> String {
    match threads
        .iter()
        .find(|t| t.id == thread)
        .and_then(|t| t.comments.last())
    {
        Some(c) => quoted_reply(c, &format!("{pr_url}#issuecomment-{}", c.id), body),
        None => body.to_string(),
    }
}

/// The PR's forge, for the writes a local review refuses before getting here.
fn forge(f: &Option<RepoForge>) -> Result<&RepoForge, AppError> {
    f.as_ref()
        .ok_or_else(|| AppError::Precondition("Not available for local reviews.".into()))
}

pub(crate) fn diff_lines(loaded: &Loaded) -> DiffLines {
    loaded
        .files
        .iter()
        .filter_map(|f| Some((f.filename.clone(), patch_lines(f.patch.as_deref()?))))
        .collect()
}

async fn answer(
    pool: &SqlitePool,
    account: &str,
    repo: &str,
    loaded: &Loaded,
    threads: Vec<Thread>,
    lines: &DiffLines,
) -> Result<pb::ReviewThreads, AppError> {
    let m = &loaded.member;
    let local = resolved(pool, account, &m.url).await?;
    let links = Links {
        base: actors::base(pool).await?.unwrap_or_default(),
        repo: repo.into(),
        head: m.head_sha.clone(),
    };
    let mut out = pb::ReviewThreads {
        threads: threads
            .into_iter()
            .map(|t| {
                let hunk = t
                    .comments
                    .first()
                    .map(|c| c.diff_hunk.clone())
                    .unwrap_or_default();
                pb::ReviewThread {
                    local_resolved: local.contains(&t.id),
                    id: t.id,
                    path: t.path,
                    side: side_name(t.side).into(),
                    line: t.line,
                    outdated: t.outdated,
                    forgejo_resolved_by: t.resolved_by.unwrap_or_default(),
                    diff_hunk: hunk,
                    comments: t
                        .comments
                        .into_iter()
                        .map(|c| pb::ThreadComment {
                            id: c.id,
                            body_html: render(&c.body, &links, 4),
                            author: c.author,
                            created_at: c.created_at,
                            url: format!("{}#issuecomment-{}", m.url, c.id),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                }
            })
            .collect(),
        drafts: drafts(pool, account, &m.url).await?,
        head_sha: m.head_sha.clone(),
        open: m.state == PrState::Open && !m.merged,
        is_author: same_login(Some(&m.author), Some(account)),
        ..Default::default()
    };
    for (path, l) in lines {
        let keys = l
            .keys()
            .map(|(side, line)| format!("{}{line}", if *side == Side::Before { 'b' } else { 'a' }))
            .collect();
        out.lines.insert(
            path.clone(),
            pb::CommentLines {
                keys,
                ..Default::default()
            },
        );
    }
    Ok(out)
}

impl HandleCall<Comments> for PrActor {
    async fn handle_call(&mut self, msg: Comments, _: &Ctx<Self>) -> Reply<Self, Comments> {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let (pool, queue, forges) = (self.pool.clone(), self.queue.clone(), self.forges.clone());
        let Comments { repo, number, op } = msg;
        let job = async move {
            // A local review has drafts only: no account, no threads, nothing sent (G14b).
            let src = source(&forges, &repo).await?;
            let (account, f, loaded) = match src {
                Src::Local(_) => {
                    if !matches!(op, Op::Get | Op::Save(_) | Op::Delete(_)) {
                        return Err(AppError::Precondition(
                            "Not available for local reviews.".into(),
                        ));
                    }
                    let loaded = load(&src, &repo, number, None).await?;
                    (LOCAL_ACCOUNT.to_string(), None, loaded)
                }
                Src::Forge(f) => {
                    let account = account(&queue, &repo).await?;
                    let loaded = load_forge(&f, &repo, number, cached).await?;
                    (account, Some(f), loaded)
                }
            };
            let lines = diff_lines(&loaded);
            let m = &loaded.member;
            let pr = PrNow {
                open: m.state == PrState::Open && !m.merged,
                is_author: same_login(Some(&m.author), Some(&account)),
                head_sha: &m.head_sha,
            };
            let mut written = Written::default();
            match op {
                Op::Get => {}
                Op::Save(d) => {
                    let side = side_of(&d.side)?;
                    if d.body.trim().is_empty() {
                        return Err(AppError::Invalid("Write the comment first.".into()));
                    }
                    let id = if d.id.is_empty() {
                        crate::ai::guide::nonce()
                    } else {
                        d.id
                    };
                    // The head it was written on: the page's, or the PR's when the page sent none.
                    let head = if d.head_sha.is_empty() {
                        m.head_sha.clone()
                    } else {
                        d.head_sha
                    };
                    let saved: Option<(i64, i64, String)> = sqlx::query_as(
                        "SELECT start_line, line, head_sha FROM review_drafts WHERE id = ? AND account = ?",
                    )
                    .bind(&id)
                    .bind(&account)
                    .fetch_optional(&pool)
                    .await?;
                    // A reply is on its thread's line. An edit that leaves a draft's lines alone is not refused for them, and
                    // lines of an earlier head can't be looked up: that draft goes in the review's text.
                    let start = if d.reply_to.is_empty() {
                        d.start_line
                    } else {
                        0
                    };
                    let (same, written_on) = match &saved {
                        Some((s, l, h)) => ((*s, *l) == (start as i64, d.line as i64), h),
                        None => (false, &head),
                    };
                    if !same && *written_on == m.head_sha {
                        check_range(&lines, &d.path, side, start, d.line)
                            .map_err(AppError::Precondition)?;
                    }
                    // An edited AI finding becomes the reader's own: the next AI run leaves it.
                    sqlx::query(
                        "INSERT INTO review_drafts (id, account, pr, path, side, line, body, head_sha, reply_to, \
                         created_ms, start_line) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET \
                         body = excluded.body, line = excluded.line, start_line = excluded.start_line, ai_run = '' WHERE review_drafts.account = excluded.account",
                    )
                    .bind(id)
                    .bind(&account)
                    .bind(&m.url)
                    .bind(d.path)
                    .bind(d.side)
                    .bind(d.line as i64)
                    .bind(d.body)
                    .bind(head)
                    .bind(d.reply_to)
                    .bind(now_ms())
                    .bind(start as i64)
                    .execute(&pool)
                    .await?;
                }
                Op::Delete(id) => {
                    sqlx::query("DELETE FROM review_drafts WHERE id = ? AND account = ?")
                        .bind(id)
                        .bind(&account)
                        .execute(&pool)
                        .await?;
                }
                Op::Resolve { thread, resolved } => {
                    let q = if resolved {
                        sqlx::query(
                            "INSERT OR IGNORE INTO resolved_threads (account, pr, thread, resolved_ms) \
                             VALUES (?, ?, ?, ?)",
                        )
                        .bind(&account)
                        .bind(&m.url)
                        .bind(thread)
                        .bind(now_ms())
                    } else {
                        sqlx::query("DELETE FROM resolved_threads WHERE account = ? AND pr = ? AND thread = ?")
                            .bind(&account)
                            .bind(&m.url)
                            .bind(thread)
                    };
                    q.execute(&pool).await?;
                }
                Op::Post {
                    path,
                    side,
                    start_line,
                    line,
                    body,
                    head_sha,
                    reply_to,
                } => {
                    let f = forge(&f)?;
                    let side = side_of(&side)?;
                    let body = if reply_to.is_empty() {
                        body
                    } else {
                        let threads = read_threads(f, &repo, number, &lines).await?;
                        quote(&threads, &m.url, &reply_to, &body)
                    };
                    let mut c = plan_comment(
                        &path,
                        side,
                        line,
                        &body,
                        !reply_to.is_empty(),
                        &head_sha,
                        &pr,
                        &lines,
                    )
                    .map_err(AppError::Precondition)?;
                    if reply_to.is_empty() {
                        check_range(&lines, &path, side, start_line, line)
                            .map_err(AppError::Precondition)?;
                        c.body = ranged(start_line, line, &c.body);
                    }
                    let plan = anvil_core::pr::review_write::ReviewPlan {
                        event: ReviewEvent::Comment.forgejo(),
                        body: String::new(),
                        comments: vec![c],
                        folded: 0,
                    };
                    written.url = f
                        .create_review(&repo, number, &plan, &m.head_sha)
                        .await
                        .map_err(host_error(&repo))?;
                }
                Op::Submit {
                    event,
                    body,
                    head_sha,
                } => {
                    let event = match event.as_str() {
                        "approve" => ReviewEvent::Approve,
                        "request-changes" => ReviewEvent::RequestChanges,
                        "comment" => ReviewEvent::Comment,
                        _ => return Err(AppError::Invalid("Unknown review action.".into())),
                    };
                    let f = forge(&f)?;
                    let stored = drafts(&pool, &account, &m.url).await?;
                    let threads = if stored.iter().any(|d| !d.reply_to.is_empty()) {
                        read_threads(f, &repo, number, &lines).await?
                    } else {
                        vec![]
                    };
                    let mut list = Vec::with_capacity(stored.len());
                    for d in &stored {
                        list.push(DraftComment {
                            path: d.path.clone(),
                            side: side_of(&d.side)?,
                            line: d.line,
                            body: if d.reply_to.is_empty() {
                                ranged(d.start_line, d.line, &d.body)
                            } else {
                                quote(&threads, &m.url, &d.reply_to, &d.body)
                            },
                            head_sha: d.head_sha.clone(),
                        });
                    }
                    let plan = plan_review(event, &body, &list, &head_sha, &pr, &lines)
                        .map_err(AppError::Precondition)?;
                    written.url = f
                        .create_review(&repo, number, &plan, &m.head_sha)
                        .await
                        .map_err(host_error(&repo))?;
                    written.folded = plan.folded as u32;
                    // Only the drafts that were sent: one saved meanwhile waits for the next review.
                    for d in stored {
                        sqlx::query("DELETE FROM review_drafts WHERE id = ?")
                            .bind(d.id)
                            .execute(&pool)
                            .await?;
                    }
                }
            }
            let threads = match &f {
                Some(f) => read_threads(f, &repo, number, &lines).await?,
                None => vec![],
            };
            written.threads = answer(&pool, &account, &repo, &loaded, threads, &lines).await?;
            Ok::<_, AppError>((loaded, written))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (loaded, written) = result?;
                act.diffs.insert(key, loaded);
                Ok(written)
            }
        })
    }
}
