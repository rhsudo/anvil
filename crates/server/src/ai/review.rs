//! AI code review (G14b): pi reviews a PR or a local review the way Plannotator runs it (prompt, contract, parsing and
//! placement in `anvil_core::ai::review`), in a checkout with every tool but edit and write (`Profile::Review`). Its
//! findings become the reader's drafts (`review_drafts`, marked by run until edited); the run's verdict is kept in
//! `ai_reviews`. One run per review at a time; its state is a watch channel, as the Guide's.
//!
//! Where pi runs: a local review's worktree; for a Forgejo PR, a disposable worktree at the PR head made in an added
//! local repository whose remote points at the PR's repository (removed after the run, also on Cancel); else an empty
//! folder, with the diff in the prompt.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reason, Reply,
};
use crate::{casts, requests};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use anvil_core::ai::guide::{prompt_limit, prompt_tokens};
use anvil_core::ai::review::{
    self as ai_review, Header, Note, Placement, Prompt, inline_message, local_message, placement,
    pr_message,
};
use anvil_core::diff::gaps::Side;
use anvil_core::local::work::remote_repo;

use crate::actors::{self, AppError};
use crate::ai::agent::{Agent, Place, Profile, QueueCall};
use crate::ai::guide::{ask, message, nonce, now_ms};
use crate::local::repos::Repos;
use crate::local::{self, parse_key};
use crate::proto::anvil::v1 as pb;
use crate::review::comments::{LOCAL_ACCOUNT, diff_lines, drafts};
use crate::review::pr::{GetGuideSource, GuideSource, PrActor, load, source};
use crate::review::queue::{Account, QueueActor};

/// The settings key for the options last used.
const OPTIONS: &str = "ai_review";
const DIFF_ONLY: &str =
    "pi sees only the diff: add this repository on Local to let it read the code.";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Options {
    pub model: String,
    pub thinking: String,
    pub prompt: String,
}

#[derive(Serialize, Deserialize)]
struct Summary {
    correctness: String,
    explanation: String,
    confidence: f64,
    important: u32,
    nit: u32,
    pre_existing: u32,
}

/// What the reviews' work reads and calls: no state of its own, so a handle and a running review each hold a copy.
#[derive(Clone)]
struct Work {
    pool: SqlitePool,
    repos: Repos,
    agent: Agent,
    pr: Handle<PrActor>,
    queue: Handle<QueueActor>,
    forges: Handle<crate::forge::Forges>,
}

/// The folder pi runs in, removed when the run ends, is cancelled or fails: a temporary folder, holding a worktree of
/// `repo` when there is one.
struct Checkout {
    dir: PathBuf,
    cwd: PathBuf,
    repo: Option<String>,
    /// Held while the run lives (the OS frees it when the process dies), so `sweep` never takes a running review's
    /// folder, also another Anvil's.
    _lock: std::fs::File,
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let (dir, cwd, repo) = (self.dir.clone(), self.cwd.clone(), self.repo.take());
        // A cancelled run drops this inside an aborted task: clean up on a thread of its own.
        std::thread::spawn(move || remove(&dir, &cwd, repo.as_deref()));
    }
}

/// Removes a review folder and, when it holds a worktree of `repo`, the worktree's registration there.
fn remove(dir: &Path, cwd: &Path, repo: Option<&str>) {
    if let Some(repo) = repo {
        let _ = std::process::Command::new("git")
            .current_dir(repo)
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(["worktree", "remove", "--force"])
            .arg(cwd)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output();
        let _ = std::process::Command::new("git")
            .current_dir(repo)
            .args(["worktree", "prune"])
            .env_remove("GIT_DIR")
            .output();
    }
    let _ = std::fs::remove_dir_all(dir);
}

const PREFIX: &str = "anvil-review-";

/// A new review folder, locked: `anvil-review-<name>-<random>` in the temp folder ("anvil-review-anvil-32-1a2b3c").
fn temp_dir(name: &str) -> Result<(PathBuf, std::fs::File), String> {
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let dir = std::env::temp_dir().join(format!("{PREFIX}{name}-{}", &nonce()[..6]));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let made = (|| {
        // Locked before it is named `.lock`, so `sweep` never finds an unlocked lock of a starting review. Where the
        // filesystem has no locks the review still runs; `sweep` cannot lock its folder either and leaves it.
        let staged = dir.join(".lock.new");
        let lock = std::fs::File::create(&staged)?;
        let _ = lock.try_lock();
        std::fs::rename(&staged, dir.join(".lock"))?;
        // pi reports paths under the real folder (macOS's temp folder is behind a link).
        Ok((dir.canonicalize()?, lock))
    })();
    made.map_err(|e: std::io::Error| {
        remove(&dir, &dir.join("checkout"), None);
        e.to_string()
    })
}

/// The review folder's name for a PR: the repository's name and the PR's number ("anvil-32").
fn folder_name(repo: &str, number: u64) -> String {
    format!("{}-{number}", repo.rsplit('/').next().unwrap_or(repo))
}

/// Removes review folders a run left behind (Anvil stopped mid-review: no `Drop`), with their worktrees. Only folders
/// whose lock is free: a running review, in this Anvil or another, keeps its own. Folders without a lock are not
/// Anvil's (or predate it) and are left alone. Returns how many were removed.
pub fn sweep(temp: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(temp) else {
        return 0;
    };
    let mut removed = 0;
    for dir in entries.flatten().map(|e| e.path()) {
        let ours = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(PREFIX));
        let Some(lock) = ours
            .then(|| std::fs::File::open(dir.join(".lock")).ok())
            .flatten()
        else {
            continue;
        };
        // A held lock is a running review (`.lock` is only ever named once locked).
        if lock.try_lock().is_err() {
            continue;
        }
        let cwd = dir.join("checkout");
        // The repository the worktree belongs to: the folder holding its common `.git`.
        let repo = std::process::Command::new("git")
            .current_dir(&cwd)
            .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .env_remove("GIT_DIR")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                let common = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
                Some(common.parent()?.to_string_lossy().into_owned())
            });
        remove(&dir, &cwd, repo.as_deref());
        removed += 1;
    }
    removed
}

fn failed(
    message: impl Into<String>,
    chat_id: &str,
    answer: String,
    model: &str,
) -> pb::watch_ai_review_response::State {
    pb::watch_ai_review_response::State::Failed(Box::new(pb::watch_ai_review_response::Failed {
        message: message.into(),
        chat_id: chat_id.into(),
        answer,
        model: model.into(),
        ..Default::default()
    }))
}

/// The host of Forgejo's base URL, as a remote names it.
fn host_of(base: &str) -> Option<String> {
    remote_repo(&format!("{}/x", base.trim_end_matches('/'))).map(|(h, _)| h)
}

/// An added local repository with a remote pointing at `repo` on Forgejo, and that remote's name.
pub(crate) async fn checkout_for(
    pool: &SqlitePool,
    repos: &Repos,
    repo: &str,
) -> Option<(String, String)> {
    let host = host_of(&actors::base(pool).await.ok()??)?;
    for path in repos.list().await.ok()? {
        let Ok(out) = local::git(&path, &["config", "--get-regexp", r"^remote\..*\.url$"]).await
        else {
            continue;
        };
        for line in String::from_utf8_lossy(&out).lines() {
            let Some((key, url)) = line.split_once(' ') else {
                continue;
            };
            let Some(name) = key
                .strip_prefix("remote.")
                .and_then(|k| k.strip_suffix(".url"))
            else {
                continue;
            };
            if let Some((h, p)) = remote_repo(url)
                && h == host
                && (p == repo || p.ends_with(&format!("/{repo}")))
            {
                return Some((path, name.to_string()));
            }
        }
    }
    None
}

/// A worktree of `repo` at the PR's head, with its base fetched: `git diff <remote>/<base>...HEAD` is the PR.
async fn pr_checkout(
    repo: &str,
    remote: &str,
    number: u64,
    head: &str,
    base: &str,
    name: &str,
) -> Result<(Checkout, String), AppError> {
    let fetch = |refspec: String| {
        let (repo, remote) = (repo.to_string(), remote.to_string());
        async move {
            local::git(
                &repo,
                &[
                    "-c",
                    "gc.auto=0",
                    "-c",
                    "maintenance.auto=false",
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--recurse-submodules=no",
                    &remote,
                    &refspec,
                ],
            )
            .await
        }
    };
    fetch(base.to_string()).await?;
    fetch(format!("refs/pull/{number}/head")).await?;
    let (dir, lock) = temp_dir(name).map_err(AppError::Precondition)?;
    let cwd = dir.join("checkout");
    let checkout = Checkout {
        dir,
        cwd: cwd.clone(),
        repo: Some(repo.to_string()),
        _lock: lock,
    };
    let path = cwd.to_string_lossy().into_owned();
    local::git(
        repo,
        &["worktree", "add", "--quiet", "--detach", &path, head],
    )
    .await?;
    Ok((checkout, format!("{remote}/{base}")))
}

/// The PR's diff as one unified diff, for a review with no checkout.
fn diff_text(s: &GuideSource) -> String {
    s.files
        .iter()
        .map(|f| {
            let p = &f.filename;
            format!(
                "diff --git a/{p} b/{p}\n--- a/{p}\n+++ b/{p}\n{}\n",
                f.patch
                    .as_deref()
                    .unwrap_or("(binary or too large: no patch)")
            )
        })
        .collect()
}

/// The files a review with no checkout was not shown, with why; empty when it was shown them all.
fn not_shown(s: &GuideSource) -> String {
    if s.withheld.is_empty() {
        return String::new();
    }
    let files: Vec<String> = s
        .withheld
        .iter()
        .map(|(path, why)| format!("{path} ({why})"))
        .collect();
    format!("\n\nNot shown to the reviewer: {}.", files.join(", "))
}

fn result_proto(
    head: &str,
    model: &str,
    prompt: &str,
    written: i64,
    s: &Summary,
    current: &str,
) -> pb::AiReviewResult {
    pb::AiReviewResult {
        head_sha: head.into(),
        model: model.into(),
        written_ms: written,
        correctness: s.correctness.clone(),
        explanation: s.explanation.clone(),
        confidence: s.confidence,
        important: s.important,
        nit: s.nit,
        pre_existing: s.pre_existing,
        stale: head != current,
        prompt: prompt.into(),
        ..Default::default()
    }
}

impl Work {
    async fn source(&self, repo: &str, number: u64) -> Result<GuideSource, AppError> {
        self.pr
            .send(GetGuideSource {
                repo: repo.into(),
                number,
                noise: false,
            })
            .await
            .map_err(|e| AppError::Precondition(e.to_string()))?
    }

    /// Whose drafts: a local review's need no sign-in.
    async fn account(&self, repo: &str) -> Result<String, AppError> {
        if parse_key(repo).is_some() {
            return Ok(LOCAL_ACCOUNT.into());
        }
        self.queue
            .send(Account)
            .await
            .map_err(|_| AppError::Precondition("Sign in to review.".into()))?
    }

    async fn stored(
        &self,
        url: &str,
        current: &str,
    ) -> Result<Option<pb::AiReviewResult>, AppError> {
        let row: Option<(String, String, String, i64, String)> = sqlx::query_as(
            "SELECT head_sha, model, prompt, written_ms, summary FROM ai_reviews WHERE pr = ?",
        )
        .bind(url)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|(head, model, prompt, written, summary)| {
            let s: Summary = serde_json::from_str(&summary).ok()?;
            Some(result_proto(&head, &model, &prompt, written, &s, current))
        }))
    }

    async fn options(&self) -> Result<Options, AppError> {
        let mut o: Options = actors::get(&self.pool, OPTIONS)
            .await?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if o.model.is_empty() {
            let ai = actors::ai(&self.pool).await?;
            (o.model, o.thinking) = (ai.model, ai.thinking);
        }
        o.prompt = Prompt::parse(&o.prompt).name().into();
        Ok(o)
    }

    async fn setup(&self, repo: &str) -> Result<pb::GetAiReviewSetupResponse, AppError> {
        let o = self.options().await?;
        let options = pb::AiReviewOptions {
            model: o.model,
            thinking: o.thinking,
            prompt: o.prompt,
            ..Default::default()
        };
        let diff_only = if parse_key(repo).is_none()
            && checkout_for(&self.pool, &self.repos, repo).await.is_none()
        {
            DIFF_ONLY.to_string()
        } else {
            String::new()
        };
        Ok(match self.agent.models().await {
            Ok(models) => pb::GetAiReviewSetupResponse {
                options: Some(options).into(),
                models: models.iter().map(crate::rpc::model_proto).collect(),
                diff_only,
                ..Default::default()
            },
            Err(unavailable) => pb::GetAiReviewSetupResponse {
                options: Some(options).into(),
                unavailable,
                diff_only,
                ..Default::default()
            },
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn review(
        &self,
        repo: &str,
        number: u64,
        account: &str,
        options: &Options,
        context: &str,
        model: &crate::ai::agent::Model,
        chat: &str,
        state: &watch::Sender<pb::WatchAiReviewResponse>,
        // pi's answer, kept for the failure view when it cannot be read.
        answer: &mut String,
    ) -> Result<pb::AiReviewResult, String> {
        let source = self.source(repo, number).await.map_err(message)?;
        // `_checkout` lives until the run ends: dropping it removes the folder.
        let (_checkout, cwd, msg) = match parse_key(repo) {
            // A Local PR: a worktree of its repository at the head, as a Forgejo PR's checkout.
            Some(r) if r.mode.is_empty() => {
                let (dir, lock) = temp_dir(&format!("{}-{number}", local::label(repo, number)))?;
                let cwd = dir.join("checkout");
                let c = Checkout {
                    dir,
                    cwd: cwd.clone(),
                    repo: Some(r.path.clone()),
                    _lock: lock,
                };
                let path = cwd.to_string_lossy().into_owned();
                local::git(
                    &r.path,
                    &[
                        "worktree",
                        "add",
                        "--quiet",
                        "--detach",
                        &path,
                        &source.head_sha,
                    ],
                )
                .await
                .map_err(message)?;
                (Some(c), cwd, pr_message(&source.url, &source.base_branch))
            }
            Some(r) => {
                let res = local::resolve(&r).await.map_err(message)?;
                let msg = local_message(res.mode, &res.base_label);
                (None, PathBuf::from(res.top), msg)
            }
            None => match checkout_for(&self.pool, &self.repos, repo).await {
                Some((path, remote)) => {
                    let (c, remote_base) = pr_checkout(
                        &path,
                        &remote,
                        number,
                        &source.head_sha,
                        &source.base_branch,
                        &folder_name(repo, number),
                    )
                    .await
                    .map_err(message)?;
                    let cwd = c.cwd.clone();
                    (Some(c), cwd, pr_message(&source.url, &remote_base))
                }
                None => {
                    let (dir, lock) = temp_dir(&folder_name(repo, number))?;
                    let c = Checkout {
                        dir: dir.clone(),
                        cwd: dir.clone(),
                        repo: None,
                        _lock: lock,
                    };
                    (
                        Some(c),
                        dir,
                        inline_message(&source.url, &diff_text(&source)) + &not_shown(&source),
                    )
                }
            },
        };
        let nonce = format!("pn{}", nonce());
        let kind = Prompt::parse(&options.prompt);
        let prompt = ai_review::prompt(kind, &nonce, &format!("{msg}{context}"));
        // Only the inline diff can outgrow the model: with a checkout the prompt is the method and a short message.
        let inline = _checkout.as_ref().is_some_and(|c| c.repo.is_none());
        let tokens = prompt_tokens(&prompt);
        if let Some(limit) = prompt_limit(model.context_window, model.max_tokens)
            && inline
            && tokens > limit
        {
            return Err(format!(
                "This review's prompt is about {tokens} tokens; {} takes {limit}. {DIFF_ONLY}",
                model.id
            ));
        }
        self.agent
            .open_chat_in(
                chat,
                &model.id,
                &options.thinking,
                None,
                Profile::Review { cwd: cwd.clone() },
            )
            .await?;
        state.send_modify(|s| {
            if let Some(pb::watch_ai_review_response::State::Running(r)) = &mut s.state {
                r.chat_id = chat.into();
            }
        });
        self.agent
            .set_call(
                chat,
                QueueCall {
                    label: format!("Review · {}", local::label(repo, number)),
                    place: Place::Review {
                        repo: repo.to_string(),
                        number,
                    },
                },
            )
            .await;
        // How long it may take: Settings › AI › Review time limit; Cancel ends it sooner.
        let minutes = actors::review_minutes(&self.pool)
            .await
            .map_err(|e| format!("Could not read the review's time limit: {e}"))?;
        let limit = Duration::from_secs(60 * u64::from(minutes));
        *answer = ask(&self.agent, chat, &prompt, limit, || {
            // The clock starts when the model is free, not while the review waits its turn.
            state.send_if_modified(|s| match &mut s.state {
                Some(pb::watch_ai_review_response::State::Running(r)) if r.waiting => {
                    r.waiting = false;
                    r.started_ms = now_ms();
                    true
                }
                _ => false,
            });
        })
        .await?;
        let mut out = ai_review::parse(answer, &nonce)?;
        if inline {
            out.summary.explanation += &not_shown(&source);
        }
        let mut result = self
            .save(
                &source,
                account,
                &model.id,
                kind,
                &out,
                &cwd.to_string_lossy(),
            )
            .await
            .map_err(message)?;
        // The head may have moved during the run: the result is stale against the head now.
        if let Ok(now) = self.source(repo, number).await {
            result.stale = result.head_sha != now.head_sha;
        }
        Ok(result)
    }

    /// The run's findings as drafts, replacing the last run's untouched ones, and its verdict.
    async fn save(
        &self,
        source: &GuideSource,
        account: &str,
        model: &str,
        kind: Prompt,
        out: &ai_review::Output,
        root: &str,
    ) -> Result<pb::AiReviewResult, AppError> {
        let run = nonce();
        let written = now_ms();
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query("DELETE FROM review_drafts WHERE account = ? AND pr = ? AND ai_run != ''")
            .bind(account)
            .bind(&source.url)
            .execute(&mut *tx)
            .await?;
        for (i, f) in out.findings.iter().enumerate() {
            let (path, line, start) = match placement(f, root) {
                Placement::Line { path, start, end } => {
                    (path, end, if start < end { start } else { 0 })
                }
                Placement::File { path } => (path, 0, 0),
                Placement::General => (String::new(), 0, 0),
            };
            sqlx::query(
                "INSERT INTO review_drafts (id, account, pr, path, side, line, body, head_sha, reply_to, created_ms, \
                 severity, reasoning, ai_run, start_line) VALUES (?, ?, ?, ?, 'after', ?, ?, ?, '', ?, ?, ?, ?, ?)",
            )
            .bind(nonce())
            .bind(account)
            .bind(&source.url)
            .bind(path)
            .bind(line as i64)
            .bind(&f.description)
            .bind(&source.head_sha)
            .bind(written + i as i64)
            .bind(&f.severity)
            .bind(&f.reasoning)
            .bind(&run)
            .bind(start as i64)
            .execute(&mut *tx)
            .await?;
        }
        let (correctness, confidence) = ai_review::verdict(&out.findings);
        let count = |s: &str| out.findings.iter().filter(|f| f.severity == s).count() as u32;
        let summary = Summary {
            correctness,
            explanation: out.summary.explanation.clone(),
            confidence,
            important: count("important"),
            nit: count("nit"),
            pre_existing: count("pre_existing"),
        };
        sqlx::query(
            "INSERT INTO ai_reviews (pr, run_id, head_sha, model, prompt, written_ms, summary) \
             VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(pr) DO UPDATE SET run_id = excluded.run_id, \
             head_sha = excluded.head_sha, model = excluded.model, prompt = excluded.prompt, \
             written_ms = excluded.written_ms, summary = excluded.summary",
        )
        .bind(&source.url)
        .bind(&run)
        .bind(&source.head_sha)
        .bind(model)
        .bind(kind.name())
        .bind(written)
        .bind(serde_json::to_string(&summary).unwrap_or_default())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result_proto(
            &source.head_sha,
            model,
            kind.name(),
            written,
            &summary,
            &source.head_sha,
        ))
    }

    /// The review's drafts as notes, with the header of their export: every one, or only the AI's own.
    async fn notes(
        &self,
        repo: &str,
        number: u64,
        ai_only: bool,
    ) -> Result<(Header, Vec<Note>), AppError> {
        let account = self.account(repo).await?;
        let src = source(&self.forges, repo).await?;
        let loaded = load(&src, repo, number, None).await?;
        let m = &loaded.member;
        let lines = diff_lines(&loaded);
        let local = local::review_key(repo);
        let notes: Vec<Note> = drafts(&self.pool, &account, &m.url)
            .await?
            .into_iter()
            .filter(|d| !ai_only || d.ai)
            .map(|d| {
                let side = if d.side == "before" {
                    Side::Before
                } else {
                    Side::After
                };
                let on_diff = lines
                    .get(&d.path)
                    .is_some_and(|l| l.contains_key(&(side, d.line)));
                Note {
                    outside_diff: d.line > 0 && !on_diff,
                    // A local review's head token moves with every edit: there, outdated is "off the diff".
                    outdated: local.is_none() && d.line > 0 && d.head_sha != m.head_sha,
                    path: d.path,
                    side: d.side,
                    start: d.start_line,
                    line: d.line,
                    body: d.body,
                    severity: d.severity,
                    reasoning: d.reasoning,
                }
            })
            .collect();
        let header = match &local {
            Some(r) => Header::Local {
                mode: r.mode(),
                base: m.base_branch.clone(),
            },
            None => Header::Pr {
                repo: repo.into(),
                number,
                title: m.title.clone(),
                head: m.head_branch.clone(),
                base: m.base_branch.clone(),
                url: m.url.clone(),
            },
        };
        Ok((header, notes))
    }
}

/// The AI reviews: a cheap handle to the `ai_reviews` server, which owns each review's run (its state channel and the
/// task running it). Reads that change no run (the PR, the stored result, the setup, the export) run in the caller.
#[derive(Clone)]
pub struct AiReviews {
    work: Work,
    server: Handle<AiReviewsServer>,
}

/// The server is restarting (or gone): the call is refused, not lost.
fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The AI reviews are unavailable: {e}"))
}

/// Ends a review's chat (its saved session stays on disk), off the caller's way; a failure is reported.
fn close_chat(agent: &Agent, chat: String) {
    let agent = agent.clone();
    tokio::spawn(async move {
        if let Err(e) = agent.close(&chat).await {
            eprintln!("anvil: closing chat {chat} failed: {e}");
        }
    });
}

impl AiReviews {
    /// The handle; nothing runs until `child_spec` is started under `runs_sup`.
    pub fn new(
        pool: SqlitePool,
        repos: Repos,
        agent: Agent,
        pr: Handle<PrActor>,
        queue: Handle<QueueActor>,
        forges: Handle<crate::forge::Forges>,
    ) -> Self {
        Self {
            work: Work {
                pool,
                repos,
                agent,
                pr,
                queue,
                forges,
            },
            server: Handle::new(),
        }
    }

    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::worker("ai_reviews", &self.server, ())
    }

    pub fn with_agent(&self, agent: Agent) -> Self {
        let mut me = self.clone();
        me.work.agent = agent;
        me
    }

    /// The review's AI review state now, then each change. Keyed by the review's url: a local worktree has one,
    /// whatever its mode.
    pub async fn watch(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<(String, watch::Receiver<pb::WatchAiReviewResponse>), AppError> {
        let attach = self.attach(repo, number).await?;
        let key = attach.key.clone();
        Ok((key, self.server.send(attach).await.map_err(down)?))
    }

    async fn attach(&self, repo: &str, number: u64) -> Result<ai_reviews::Attach, AppError> {
        let source = self.work.source(repo, number).await?;
        let result = self.work.stored(&source.url, &source.head_sha).await?;
        Ok(ai_reviews::Attach {
            key: source.url,
            head_sha: source.head_sha,
            result,
        })
    }

    pub async fn setup(&self, repo: &str) -> Result<pb::GetAiReviewSetupResponse, AppError> {
        self.work.setup(repo).await
    }

    /// Why no review can start in the mode Anvil is in (Quiet, Pair).
    pub fn refuse_start(&self) -> Result<(), AppError> {
        self.work
            .agent
            .refuse_ai_start()
            .map_err(AppError::Precondition)
    }

    /// Starts a review; refused while one runs for the same review. `context` goes to the model after the review's
    /// message ("": none, as from the panel); one running with the same context is joined.
    pub async fn start(
        &self,
        repo: &str,
        number: u64,
        options: Options,
        context: &str,
    ) -> Result<(), AppError> {
        self.refuse_start()?;
        let models = self
            .work
            .agent
            .models()
            .await
            .map_err(AppError::Precondition)?;
        let Some(model) = models.into_iter().find(|m| m.id == options.model) else {
            return Err(AppError::Invalid(format!(
                "pi has no model {:?}",
                options.model
            )));
        };
        let account = self.work.account(repo).await?;
        let msg = ai_reviews::Begin {
            attach: self.attach(repo, number).await?,
            repo: repo.to_owned(),
            number,
            account,
            model,
            options,
            context: context.to_owned(),
            work: self.work.clone(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Ends the running review and its pi; the last result stays.
    pub async fn cancel(&self, repo: &str, number: u64) -> Result<(), AppError> {
        let source = self.work.source(repo, number).await?;
        let msg = ai_reviews::Cancel(source.url, self.work.agent.clone());
        self.server.send(msg).await.map_err(down)
    }

    /// Cancels every running review (Quiet mode), as `cancel` does one.
    pub async fn cancel_all(&self) -> Result<(), AppError> {
        let msg = ai_reviews::CancelAll(self.work.agent.clone());
        self.server.send(msg).await.map_err(down)
    }

    /// Every draft of the review (the reader's and the AI's) as Plannotator's Markdown export.
    pub async fn markdown(&self, repo: &str, number: u64) -> Result<String, AppError> {
        let (header, notes) = self.work.notes(repo, number, false).await?;
        Ok(ai_review::handoff(&header, &notes))
    }

    /// The AI's own findings as the same export, without the reader's drafts; empty when it found nothing.
    pub async fn findings(&self, repo: &str, number: u64) -> Result<String, AppError> {
        let (header, notes) = self.work.notes(repo, number, true).await?;
        Ok(if notes.is_empty() {
            String::new()
        } else {
            ai_review::handoff(&header, &notes)
        })
    }
}

struct Run {
    state: watch::Sender<pb::WatchAiReviewResponse>,
    /// The review running, a monitored task; numbered so a cancelled one's end changes nothing.
    task: Option<(u64, AbortHandle)>,
    /// What the running review was given beside its message.
    context: String,
}

/// The `ai_reviews` server: each review's run, by its url.
pub struct AiReviewsServer {
    runs: HashMap<String, Run>,
    started: u64,
}

/// What a finished (or crashed) review brings back to the server.
pub struct Ran {
    key: String,
    n: u64,
    /// The result or why it failed, with pi's answer for the failure view.
    outcome: Result<(Result<pb::AiReviewResult, String>, String), Reason>,
    chat: String,
    model: String,
    agent: Agent,
}

pub mod ai_reviews {
    use super::*;

    /// The review's run, made from its stored result when it has none yet.
    pub struct Attach {
        pub key: String,
        pub head_sha: String,
        pub result: Option<pb::AiReviewResult>,
    }
    pub struct Begin {
        pub attach: Attach,
        pub repo: String,
        pub number: u64,
        pub account: String,
        pub model: crate::ai::agent::Model,
        pub options: Options,
        pub context: String,
        pub(super) work: Work,
    }
    pub struct Cancel(pub String, pub Agent);
    pub struct CancelAll(pub Agent);

    requests!(AiReviewsServer, Call {
        Attach => watch::Receiver<pb::WatchAiReviewResponse>;
        Begin => Result<(), AppError>, timeout = INFINITY;
        Cancel => ();
        CancelAll => ();
    });
    casts!(AiReviewsServer, Cast {});
}

impl GenServer for AiReviewsServer {
    type Args = ();
    type Call = ai_reviews::Call;
    type Cast = ai_reviews::Cast;
    type Info = Box<Ran>;

    async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self {
            runs: HashMap::new(),
            started: 0,
        })
    }

    async fn handle_info(&mut self, r: Box<Ran>, _: &Ctx<Self>) -> Flow {
        let Ran {
            key,
            n,
            outcome,
            chat,
            model,
            agent,
        } = *r;
        let Some(run) = self.runs.get_mut(&key) else {
            return Flow::Continue;
        };
        // Cancelled, or replaced by a newer review: that one owns the run now.
        if run.task.as_ref().is_none_or(|(m, _)| *m != n) {
            return Flow::Continue;
        }
        run.task = None;
        close_chat(&agent, chat.clone());
        run.state.send_modify(|s| match outcome {
            Ok((Ok(result), _)) => {
                s.result = Some(result).into();
                s.state = None;
            }
            Ok((Err(e), answer)) => s.state = Some(failed(e, &chat, answer, &model)),
            Err(reason) => {
                s.state = Some(failed(
                    format!("The review stopped: {reason}"),
                    &chat,
                    String::new(),
                    &model,
                ))
            }
        });
        Flow::Continue
    }
}

impl AiReviewsServer {
    /// The review's run, made from its stored result when it has none; its stale mark follows the head.
    fn attach(&mut self, a: &ai_reviews::Attach) -> &mut Run {
        let run = self.runs.entry(a.key.clone()).or_insert_with(|| Run {
            state: watch::Sender::new(pb::WatchAiReviewResponse {
                result: a.result.clone().into(),
                ..Default::default()
            }),
            task: None,
            context: String::new(),
        });
        run.state
            .send_if_modified(|s| match s.result.as_option_mut() {
                Some(r) if r.stale != (r.head_sha != a.head_sha) => {
                    r.stale = !r.stale;
                    true
                }
                _ => false,
            });
        run
    }
}

impl HandleCall<ai_reviews::Attach> for AiReviewsServer {
    async fn handle_call(
        &mut self,
        a: ai_reviews::Attach,
        _: &Ctx<Self>,
    ) -> Reply<Self, ai_reviews::Attach> {
        Reply::now(self.attach(&a).state.subscribe())
    }
}

impl HandleCall<ai_reviews::Begin> for AiReviewsServer {
    async fn handle_call(
        &mut self,
        b: ai_reviews::Begin,
        me: &Ctx<Self>,
    ) -> Reply<Self, ai_reviews::Begin> {
        let ai_reviews::Begin {
            attach,
            repo,
            number,
            account,
            model,
            options,
            context,
            work,
        } = b;
        let run = self.attach(&attach);
        if matches!(
            run.state.borrow().state,
            Some(pb::watch_ai_review_response::State::Running(_))
        ) {
            if !context.is_empty() && run.context == context {
                return Reply::now(Ok(()));
            }
            return Reply::now(Err(AppError::Precondition(
                "A review is already running here.".into(),
            )));
        }
        let saved = actors::put(
            &work.pool,
            OPTIONS,
            &serde_json::to_string(&options).unwrap_or_default(),
        )
        .await;
        if let Err(e) = saved {
            return Reply::now(Err(e.into()));
        }
        self.started += 1;
        let n = self.started;
        // Borrowed again after the await; nothing else ran meanwhile (one message at a time).
        let run = self.attach(&attach);
        run.context.clone_from(&context);
        run.state.send_modify(|s| {
            s.state = Some(pb::watch_ai_review_response::State::Running(Box::new(
                pb::watch_ai_review_response::Running {
                    model: model.id.clone(),
                    started_ms: now_ms(),
                    waiting: true,
                    ..Default::default()
                },
            )));
        });
        let (state, chat) = (
            run.state.clone(),
            format!("review-{:x}-{}", now_ms(), nonce()),
        );
        let (key, model_id, agent) = (attach.key, model.id.clone(), work.agent.clone());
        let task = {
            let chat = chat.clone();
            tokio::spawn(async move {
                let mut answer = String::new();
                let outcome = work
                    .review(
                        &repo,
                        number,
                        &account,
                        &options,
                        &context,
                        &model,
                        &chat,
                        &state,
                        &mut answer,
                    )
                    .await;
                (outcome, answer)
            })
        };
        run.task = Some((n, task.abort_handle()));
        me.monitor(task, move |outcome| {
            Box::new(Ran {
                key,
                n,
                outcome,
                chat,
                model: model_id,
                agent,
            })
        });
        Reply::now(Ok(()))
    }
}

impl HandleCall<ai_reviews::Cancel> for AiReviewsServer {
    async fn handle_call(
        &mut self,
        ai_reviews::Cancel(key, agent): ai_reviews::Cancel,
        _: &Ctx<Self>,
    ) -> Reply<Self, ai_reviews::Cancel> {
        if let Some(run) = self.runs.get_mut(&key) {
            cancel_run(run, &agent);
        }
        Reply::now(())
    }
}

impl HandleCall<ai_reviews::CancelAll> for AiReviewsServer {
    async fn handle_call(
        &mut self,
        ai_reviews::CancelAll(agent): ai_reviews::CancelAll,
        _: &Ctx<Self>,
    ) -> Reply<Self, ai_reviews::CancelAll> {
        for run in self.runs.values_mut().filter(|r| r.task.is_some()) {
            cancel_run(run, &agent);
        }
        Reply::now(())
    }
}

/// Ends a run: its task aborted (nothing is saved until the end, so no partial result is kept) and its chat closed.
fn cancel_run(run: &mut Run, agent: &Agent) {
    if let Some((_, task)) = run.task.take() {
        task.abort();
    }
    run.state.send_modify(|s| {
        if let Some(pb::watch_ai_review_response::State::Running(r)) = &s.state {
            close_chat(agent, r.chat_id.clone());
        }
        s.state = None;
    });
}
