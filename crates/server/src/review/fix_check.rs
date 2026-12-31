//! "Ask an agent to fix it" on a failed check (docs/goal-spec-workflow.md, "A failed check, sent to an agent"). The
//! failure goes to the goal's session that made the pull request, else to an agent session running in the worktree of its
//! branch, else to a new one there. `fix_requests` says which session was asked, so the same failure is asked once while
//! that session is open.
//!
//! What a session is told has the pull request's and the job's numbers and the tools that read them, never the check's
//! name or its log: whoever wrote the workflow wrote those.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anvil_core::pr::checks::CheckGroup;
use anvil_core::workbench::{PrState, ReviewMember, Role};
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::actors::{self, AppError};
use crate::ai::review::checkout_for;
use crate::forge::{Forge, Forges, forge_for};
use crate::local::goals::Goals;
use crate::local::inbox::{Inbox, Message, new_id};
use crate::local::ledger::Actor;
use crate::local::repos::Repos;
use crate::local::terminals::{Driver, Purpose, SessionState, StartSession, Terminals};
use crate::local::{self, prs};
use crate::otp::{Ctx, Handle, HandleCall, Reply};
use crate::proto::anvil::v1 as pb;
use crate::review::pr::{GetChecks, PrActor, host_error, now_ms, read_checks};

/// Asks an agent to fix a failed check of the PR's head: the session that was asked.
pub struct AskFix {
    pub repo: String,
    pub number: u64,
    /// `PrCheck.id`
    pub check_id: String,
}

/// A PR's failed check, as `fix_requests` keys it.
struct Failure {
    repo: String,
    number: i64,
    check: String,
    attempt: u32,
}

/// The branch's folder on this machine.
struct Branch {
    main: String,
    /// The remote it is on; none for a Local PR.
    remote: Option<String>,
    name: String,
}

#[derive(Clone)]
pub struct Fixer {
    pool: SqlitePool,
    repos: Repos,
    forges: Handle<Forges>,
    goals: Goals,
    pub(super) terminals: Terminals,
    pub(super) inbox: Inbox,
    data: PathBuf,
    /// One request at a time: a second tap finds the session the first one asked.
    one: Arc<Mutex<()>>,
}

impl Fixer {
    pub fn new(
        pool: SqlitePool,
        repos: Repos,
        forges: Handle<Forges>,
        goals: Goals,
        terminals: Terminals,
        inbox: Inbox,
        data: PathBuf,
    ) -> Self {
        Self {
            pool,
            repos,
            forges,
            goals,
            terminals,
            inbox,
            data,
            one: Arc::default(),
        }
    }

    /// The PR's checks, each failed one with the open session that was asked to fix it.
    pub(super) async fn checks(&self, at: GetChecks) -> Result<pb::GetChecksResponse, AppError> {
        let (repo, number) = (at.repo.clone(), at.number);
        let mut got = read_checks(&self.pool, &self.forges, at).await?;
        if !got.checks.iter().any(|c| c.can_ask_fix) {
            return Ok(got);
        }
        for c in got.checks.iter_mut().filter(|c| c.can_ask_fix) {
            let failure = Failure::of(&repo, number, c);
            if let Some(session) = self.asked(&failure).await? {
                c.fix_note = self.note(&session).await?.into();
                c.fix_session = session;
                c.can_ask_fix = false;
            }
        }
        Ok(got)
    }

    /// The session asked to fix `f`, while it is open.
    async fn asked(&self, f: &Failure) -> Result<Option<String>, AppError> {
        let session: Option<String> = sqlx::query_scalar(
            "SELECT session_id FROM fix_requests WHERE repo = ? AND number = ? AND check_id = ? AND attempt = ?",
        )
        .bind(&f.repo)
        .bind(f.number)
        .bind(&f.check)
        .bind(f.attempt)
        .fetch_optional(&self.pool)
        .await?;
        Ok(match session {
            Some(id) if self.terminals.reachable(&id).await => Some(id),
            _ => None,
        })
    }

    /// Why an asked session doesn't have the failure yet.
    async fn note(&self, session: &str) -> Result<&'static str, AppError> {
        // An ordinary session has no state.
        let state = self.terminals.purpose_state(session).await?;
        Ok(match state.and_then(|(_, s)| SessionState::parse(&s)) {
            Some(SessionState::Paused) => {
                "This session is paused: it gets the failure when you resume it."
            }
            Some(SessionState::Crashing) => {
                "This session keeps exiting: it gets the failure when you resume it."
            }
            _ => "",
        })
    }

    async fn ask(&self, m: AskFix) -> Result<String, AppError> {
        let _one = self.one.lock().await;
        self.terminals.refuse_ai_start()?;
        let checks = self
            .checks(GetChecks {
                repo: m.repo.clone(),
                number: m.number,
                sha: String::new(),
            })
            .await?;
        let check = checks
            .checks
            .iter()
            .find(|c| c.id == m.check_id)
            .ok_or_else(|| {
                AppError::Precondition(
                    "This check is no longer listed: the pull request has newer ones.".into(),
                )
            })?;
        if !check.fix_session.is_empty() {
            return Ok(check.fix_session.clone());
        }
        if !check.can_ask_fix {
            // Needs attention, yet has no failure: the one such check is a cancelled one (`checks::failed`).
            let why = if check.group == CheckGroup::Attention.as_str() {
                "This check was cancelled: there is no failure to fix."
            } else {
                "This check didn't fail."
            };
            return Err(AppError::Precondition(why.into()));
        }
        let forge = forge_for(&self.forges, &m.repo).await?;
        let (pr, _) = forge
            .pull_with_base(&m.repo, m.number, Role::Watched)
            .await
            .map_err(host_error(&m.repo))?;
        if pr.state != PrState::Open {
            return Err(AppError::Precondition(
                "This pull request is closed: there is nothing to fix on it.".into(),
            ));
        }
        let (session, started) = self.send(&m, &pr, check.job_id).await?;
        let f = Failure::of(&m.repo, m.number, check);
        sqlx::query(
            "INSERT OR REPLACE INTO fix_requests (repo, number, check_id, attempt, session_id, started, asked_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&f.repo)
        .bind(f.number)
        .bind(&f.check)
        .bind(f.attempt)
        .bind(&session)
        .bind(started)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(session)
    }

    /// Gives the failure to a session: which, and whether it was started for it.
    async fn send(
        &self,
        m: &AskFix,
        pr: &ReviewMember,
        job: i64,
    ) -> Result<(String, bool), AppError> {
        let n = m.number;
        let read = match job {
            0 => format!("ci_status {n}"),
            job => format!("ci_status {n}, job_log {job}"),
        };
        if let Some((goal, session)) = self.goals.made_by(&pr.url).await? {
            let said = format!("#{n}: the reader asks you to fix a failed check ({read})");
            // As red CI wakes it (`notify`): with one PR per group, on this one's branch, once it has time for it.
            let line = match self.goals.owes_look(&goal, n as i64, &said).await? {
                true => self.goals.next_look(&goal, true).await?,
                false => Some(format!("{said}.")),
            };
            if let Some(line) = line {
                let line = format!("[Anvil] {}", line.replace('\n', " "));
                self.terminals.wake(&session, &line).await?;
            }
            return Ok((session, false));
        }
        let branch = self.branch(&m.repo, pr).await?;
        let push = match branch.remote {
            Some(_) => "commit the fix and push it",
            None => "commit the fix",
        };
        let ask = format!(
            "A check of pull request #{n} failed, on the branch checked out here. Read why with Anvil's tools ({read}), \
             fix the cause, and {push}."
        );
        let there = prs::checked_out(&branch.main, &branch.name)
            .await?
            .filter(|w| Path::new(w).is_dir());
        if let Some(folder) = &there
            && let Some(session) = self.terminals.agent_in(folder).await?
        {
            let message = Message {
                actor: Actor::Reader,
                body: ask,
                tags: vec![session.clone()],
                questions: vec![],
                info: false,
            };
            let subject = format!("#{n}: fix a failed check");
            self.inbox.start_thread(folder, &subject, message).await?;
            return Ok((session, false));
        }
        let (agent, whose) = match self.goals.repo_agent(&branch.main).await? {
            Some(default) => (default, "The repository's default agent"),
            None => {
                let first = actors::agents(&self.pool).await?.into_iter().next();
                let first = first.ok_or_else(|| {
                    AppError::Precondition(
                        "No agent is set up: add one in Settings › Agents, then ask again.".into(),
                    )
                })?;
                (first, "The first agent in Settings › Agents")
            }
        };
        let kind = local::goals::ready_agent(&self.terminals, &agent, whose).await?;
        let asked: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT session_id FROM fix_requests WHERE started = 1")
                .fetch_all(&self.pool)
                .await?;
        // Before a worktree is made for it; counted again as it starts.
        self.terminals.fix_turn(kind, asked.clone()).await?;
        let cwd = match there {
            Some(folder) => folder,
            None => self.worktree(&branch).await?,
        };
        let start = StartSession {
            kind: kind.as_str().into(),
            cwd,
            prompt: ask,
            command: self.terminals.command(kind).await?,
            model: agent.model.clone(),
            size: (0, 0),
            purpose: Purpose::Ordinary,
            driver: Driver::Steered,
            issue_type: String::new(),
            resume: String::new(),
        };
        let session = self.terminals.start_fix(start, asked).await?;
        Ok((session.id, true))
    }

    /// Where the PR's branch lives on this machine.
    async fn branch(&self, repo: &str, pr: &ReviewMember) -> Result<Branch, AppError> {
        let name = pr.head_branch.clone();
        if let Some(r) = local::parse_key(repo) {
            return Ok(Branch {
                main: prs::main_checkout(&r.path).await?,
                remote: None,
                name,
            });
        }
        if pr
            .head_repo
            .as_ref()
            .is_some_and(|h| !h.eq_ignore_ascii_case(repo))
        {
            return Err(AppError::Precondition(
                "This pull request comes from a fork: no agent here can push to its branch.".into(),
            ));
        }
        let (main, remote) = checkout_for(&self.pool, &self.repos, repo)
            .await
            .ok_or_else(|| {
                AppError::Precondition(format!(
                    "{repo} isn't on this machine: add its folder in Anvil, then ask again."
                ))
            })?;
        Ok(Branch {
            main,
            remote: Some(remote),
            name,
        })
    }

    /// A new worktree on the branch, brought up to the remote's when that loses nothing.
    async fn worktree(&self, b: &Branch) -> Result<String, AppError> {
        let folder = Path::new(&b.main)
            .file_name()
            .map_or_else(|| "repo".into(), |n| n.to_os_string());
        let path = self
            .data
            .join("worktrees")
            .join("prs")
            .join(new_id()?)
            .join(folder);
        let path_s = path.to_string_lossy().into_owned();
        if let Some(remote) = &b.remote {
            local::fetch_from(&b.main, remote, &b.name).await?;
        }
        let theirs = b
            .remote
            .as_ref()
            .map(|r| format!("refs/remotes/{r}/{}", b.name));
        local::git(&b.main, &["worktree", "prune"]).await?;
        match (prs::branch_sha(&b.main, &b.name).await, &theirs) {
            (Err(_), Some(theirs)) => {
                local::goals::add_worktree(&b.main, &path, &b.name, theirs).await?;
            }
            (Err(e), None) => return Err(e),
            (Ok(_), theirs) => {
                local::git(&b.main, &["worktree", "add", "--quiet", &path_s, &b.name]).await?;
                if let Some(theirs) = theirs {
                    // Refused when the branch here has commits of its own: the agent goes on from those.
                    let _ = local::git(&path_s, &["merge", "--ff-only", "--quiet", theirs]).await;
                }
            }
        }
        Ok(path_s)
    }
}

impl Failure {
    fn of(repo: &str, number: u64, c: &pb::PrCheck) -> Self {
        Self {
            repo: repo.into(),
            number: number as i64,
            check: c.id.clone(),
            attempt: c.attempt,
        }
    }
}

impl HandleCall<AskFix> for PrActor {
    async fn handle_call(&mut self, msg: AskFix, _: &Ctx<Self>) -> Reply<Self, AskFix> {
        let fixer = self.fixer.clone();
        Reply::off(async move { fixer.ask(msg).await })
    }
}
