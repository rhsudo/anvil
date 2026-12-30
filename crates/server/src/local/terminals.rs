//! Agent terminals: Claude Code, pi or a shell in a real PTY, run as the reader in a worktree.
//!
//! The sessions themselves live in the `anvil pty` helper (`pty.rs`), so they outlive an Anvil restart. This side
//! starts the helper on the first session, keeps the rows (`terminals`), lists them to pages on a watch channel, and
//! proxies each browser view (the WebSocket, `socket`) to the helper. Every 2 s it asks the helper what runs, saves
//! changed screens, and records sessions that ended. A lost helper (crashed, machine rebooted) takes its sessions with
//! it: the Claude Code and pi ones reopen by their conversation id, as after Anvil's own pause (`reopen_due`).

use crate::local::cli_dirs::CliDirs;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anvil_core::local::terminal::{
    Activity, Kind, TypeOutcome, argv, attention, resume_argv, uuid_v4,
};
use axum::Extension;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use sqlx::SqlitePool;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::watch;

use crate::actors::AppError;
use crate::local::pty::{self, In, Out, Request};
use crate::otp::{
    CallError, ChildSpec, Ctx, Flags, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY,
    Reason, Reply, Restart, Strategy, Supervisor,
};
use crate::proto::anvil::v1::{GoalStep, TerminalSession, WatchTerminalsResponse};
use crate::{casts, requests};

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default()
}

pub(crate) fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the system's random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

static HELPER_BIN: OnceLock<PathBuf> = OnceLock::new();

/// The binary started as the helper: this one (`anvil pty`), unless a test names the built `anvil`.
pub fn use_helper_bin(path: impl Into<PathBuf>) {
    let _ = HELPER_BIN.set(path.into());
}

pub fn helper_bin() -> PathBuf {
    HELPER_BIN
        .get()
        .cloned()
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| "anvil".into())
}

/// The helper's socket: beside the database, so a test or demo database gets its own helper.
pub fn socket_path(db: &Path) -> PathBuf {
    db.parent().unwrap_or(Path::new(".")).join("pty.sock")
}

/// A session row: id, kind, cwd, prompt, agent session id, started, ended, exit code, last screen, purpose, state,
/// can close, title, notify, repository, and a review session's goal ('' for any other session).
type Row = (
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    i64,
    String,
    String,
    Option<String>,
    bool,
    String,
    bool,
    String,
    String,
);

/// A stall candidate row: id, kind, purpose, agent session id, stall_since_ms, stall_retries, stall_gave_up.
type StallCandidateRow = (
    String,
    String,
    String,
    String,
    Option<i64>,
    i64,
    i64,
    Option<i64>,
);

/// An ordinary session's name: its first prompt's first line, cut short.
fn prompt_title(prompt: &str) -> String {
    let line = prompt
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim();
    match line.char_indices().nth(60) {
        Some((cut, _)) => format!("{}…", line[..cut].trim_end()),
        None => line.to_owned(),
    }
}

/// What a session is for, kept as its `terminals.purpose` text: parsed once where a row or the wire gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// An ordinary session the reader started: the reader's own CLI setup.
    Ordinary,
    /// A New issue session (goals/new-issue): its CLI gets Anvil's own config directory and MCP token.
    Issue,
    /// A goal's work session (docs/goal-spec-workflow.md): started with the goal in its own worktree, it sets the goal
    /// up (interview, facts, plan, all the reader's) and then plans and builds each group there, with the
    /// group-session skill and tools. Stored `plan` and `group` sessions became work sessions (migration 0079).
    Work,
    /// A group's review session (.ai/review-session.md): started by finish_group in the group's worktree, fenced like
    /// setup (it changes no files and builds nothing), reviewing the group's own commits and facts.
    Review,
    /// A goal's plan council (goals/council.rs): started by propose_plan in the goal's worktree, fenced like review. It
    /// tries to break the goal plan before the reader sees it, and reports once, through record_council.
    Council,
    /// A repository's session: one per CLI per repository, started by the reader; it starts goals and groups, which
    /// their work sessions build.
    Repo,
}

/// Who drives a session, kept as its `terminals.driver` text: the reader steering it, or no one watching (the queue's
/// goal). Only a steered work session reads the web (the reader's research servers). Decided at a goal's start, a
/// group's start and a Resume; a crash, a stall restart and Quiet mode keep the stored one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    Steered,
    Unattended,
}

impl Driver {
    pub const ALL: [Driver; 2] = [Driver::Steered, Driver::Unattended];

    pub fn as_str(self) -> &'static str {
        match self {
            Driver::Steered => "steered",
            Driver::Unattended => "unattended",
        }
    }

    pub fn parse(s: &str) -> Option<Driver> {
        Driver::ALL.into_iter().find(|d| d.as_str() == s)
    }
}

/// A session's process ended: when, its exit code and its last screen. One Anvil paused or put to rest keeps the screen
/// it had while it ran: Claude Code clears its own as it exits.
const ENDED_ROW: &str = "UPDATE terminals SET ended_ms = ?, exit_code = ?, \
     last_screen = CASE WHEN state IN ('paused', 'awaiting') AND last_screen != '' THEN last_screen ELSE ? END \
     WHERE id = ? AND ended_ms IS NULL";

/// A purpose session's state, kept as its `terminals.state` text: parsed once where a row gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Running,
    /// Stopped by the reader (only a Resume starts it again), or by Anvil for the queue's Stop or Pair and Quiet mode
    /// (`reopen`), which starts it again once neither holds it.
    Paused,
    /// A work session at rest: nothing to do until its pull request needs it, or a message. A wake starts it again.
    Awaiting,
    /// A review or plan council whose turn on its model hasn't come (`start_due`): no CLI has started.
    Waiting,
    Crashing,
    Cancelled,
    Closed,
}

impl SessionState {
    pub const ALL: [SessionState; 7] = [
        SessionState::Running,
        SessionState::Paused,
        SessionState::Awaiting,
        SessionState::Waiting,
        SessionState::Crashing,
        SessionState::Cancelled,
        SessionState::Closed,
    ];

    /// The states of a session that still holds its work.
    pub const LIVE: [SessionState; 5] = [
        SessionState::Running,
        SessionState::Paused,
        SessionState::Awaiting,
        SessionState::Waiting,
        SessionState::Crashing,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Running => "running",
            SessionState::Paused => "paused",
            SessionState::Awaiting => "awaiting",
            SessionState::Waiting => "waiting",
            SessionState::Crashing => "crashing",
            SessionState::Cancelled => "cancelled",
            SessionState::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<SessionState> {
        SessionState::ALL
            .into_iter()
            .find(|state| state.as_str() == s)
    }

    /// The session is still live (its CLI may be running or restarting, or still to start).
    pub fn live(self) -> bool {
        SessionState::LIVE.contains(&self)
    }
}

impl Purpose {
    pub const ALL: [Purpose; 6] = [
        Purpose::Ordinary,
        Purpose::Issue,
        Purpose::Work,
        Purpose::Review,
        Purpose::Council,
        Purpose::Repo,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Ordinary => "",
            Purpose::Issue => "issue",
            Purpose::Work => "work",
            Purpose::Review => "review",
            Purpose::Council => "council",
            Purpose::Repo => "repo",
        }
    }

    pub fn parse(s: &str) -> Option<Purpose> {
        Purpose::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// A session's row as a respawn reads it: kind, cwd, agent session, ended, purpose, model, driver, its saved file.
type RespawnRow = (
    String,
    String,
    String,
    Option<i64>,
    String,
    String,
    String,
    String,
);
/// A session's row as a stall restart reads it: kind, cwd, agent session, purpose, model, state, driver, its saved file.
type RestartRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
);

/// Whether an agent CLI's conversation id is safe as an argument.
fn is_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The reported conversation file if it is one now: a regular file (no link) with pi's `.jsonl` ending and header. Else
/// empty: pi writes it at the first message, and what is there may have changed since the report.
fn saved(file: &str) -> &str {
    let path = Path::new(file);
    let regular = path.symlink_metadata().is_ok_and(|m| m.is_file());
    if regular && path.extension().is_some_and(|e| e == "jsonl") && has_pi_header(path) {
        file
    } else {
        ""
    }
}

/// pi's own test: the first line that parses is its session header. pi exits on any other file, at every Resume.
fn has_pi_header(path: &Path) -> bool {
    use std::io::{BufRead, BufReader, Read};
    // shortcut: pi has no limit on the header's size, raise this one if a real header passes it
    const HEADER_MAX: u64 = 64 * 1024;
    std::fs::File::open(path).is_ok_and(|f| {
        BufReader::new(f.take(HEADER_MAX))
            .split(b'\n')
            .map_while(Result::ok)
            .find_map(|line| serde_json::from_slice::<serde_json::Value>(&line).ok())
            .is_some_and(|entry| entry["type"] == "session" && entry["id"].is_string())
    })
}

/// A review or plan council waiting its turn, as its start reads it.
#[derive(sqlx::FromRow)]
struct WaitingRow {
    id: String,
    kind: String,
    model: String,
    cwd: String,
    argv: String,
    purpose: String,
    driver: String,
}

/// A group session's step, for its aside: session, goal, id, text, verify, done, output, and what its group's
/// finish_group runs now.
type GroupStepRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    String,
    String,
    String,
    String,
    String,
    bool,
    String,
);

/// A purpose session's supervisor gives up on its third exit within `CRASH_PERIOD` (two restarts are allowed), and
/// the session is left `crashing`. This is that supervisor's restart intensity.
const CRASH_RESTARTS: usize = 2;
const CRASH_PERIOD: Duration = Duration::from_secs(10);
/// How often the server asks the helper what runs.
const LIST_EVERY: Duration = Duration::from_secs(2);
/// How many sessions of one CLI work at once: the queue starts no more, and a wake waits for one of them to rest or end.
pub(crate) const CLI_RUNS: usize = 2;
/// What a session paused mid-turn is told once it is reopened.
const CONTINUE: &str = "continue";
/// How long a CLI has printed nothing before a wake's lines are typed into it.
const WAKE_QUIET: Duration = Duration::from_secs(2);
/// A line held by a session's unsent text is tried every second. Not tried for this long, it waits no more: a hook
/// handed it over, or the session is busy or gone.
const HELD_FOR: Duration = Duration::from_secs(30);

/// What the terminals server and its handles share: fixed at start, or a channel.
pub struct Shared {
    pool: SqlitePool,
    token: String,
    socket: PathBuf,
    /// Anvil's CLI directories and MCP token, for purpose sessions.
    cli: CliDirs,
    list: watch::Sender<WatchTerminalsResponse>,
    /// Pair and Quiet modes pause agent sessions and refuse agent starts (Settings' pushed copy; never written here).
    mode: watch::Receiver<crate::actors::Mode>,
    /// The goals' clock, whose time limits count from `turn_ms`.
    clock: crate::review::queue::Clock,
}

impl Shared {
    fn mode(&self) -> crate::actors::Mode {
        *self.mode.borrow()
    }

    fn pauses_ai(&self) -> bool {
        self.mode().pauses_ai()
    }

    fn refuse_ai_start(&self) -> Result<(), AppError> {
        match self.mode().ai_start_refusal() {
            Some(refusal) => Err(AppError::Precondition(refusal.into())),
            None => Ok(()),
        }
    }
}

/// The terminal sessions: a cheap handle to the `terminals` server and what never changes.
///
/// The tree (`child_spec`), one_for_all so a restart never leaves the server's registry and the sessions supervisor
/// disagreeing:
/// ```text
/// terminals_sup
/// ├── sessions       dynamic: one `session:<id>` supervisor per running purpose session (temporary)
/// │   └── cli        SessionCli: stops with a crash when its CLI exits, so its supervisor restarts it
/// └── terminals      TerminalsServer: the helper, the rows, the list, ordinary sessions
/// ```
#[derive(Clone)]
pub struct Terminals {
    shared: Arc<Shared>,
    server: Handle<TerminalsServer>,
    sessions: Handle<Supervisor>,
    sup: Handle<Supervisor>,
}

/// The server is restarting (or gone): the call is refused, not lost.
fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The terminal sessions are unavailable: {e}"))
}

impl Terminals {
    /// The handle; nothing runs until `child_spec` is started under the root.
    pub fn new(pool: SqlitePool) -> Result<Self, String> {
        let db = pool.connect_options().get_filename().to_owned();
        let socket = socket_path(&db);
        let cli = CliDirs::open(db.parent().unwrap_or(Path::new(".")))
            .map_err(|e| format!("Anvil's data directory must be writable: {e}"))?;
        Ok(Self {
            shared: Arc::new(Shared {
                pool,
                token: random_hex(32),
                socket,
                cli,
                list: watch::channel(WatchTerminalsResponse::default()).0,
                mode: watch::channel(crate::actors::Mode::Assistant).1,
                clock: crate::review::queue::system_clock(),
            }),
            server: Handle::new(),
            sessions: Handle::new(),
            sup: Handle::new(),
        })
    }

    /// The same handle, following the mode Settings pushes. Called once, right after `new`, before any clone.
    pub fn with_mode(mut self, mode: watch::Receiver<crate::actors::Mode>) -> Self {
        Arc::get_mut(&mut self.shared)
            .expect("with_mode before the handle is cloned")
            .mode = mode;
        self
    }

    /// The same handle, telling the time by `clock`. Called as `with_mode` is.
    pub fn with_clock(mut self, clock: crate::review::queue::Clock) -> Self {
        Arc::get_mut(&mut self.shared)
            .expect("with_clock before the handle is cloned")
            .clock = clock;
        self
    }

    /// The mode Settings pushes, for a stream that carries it.
    pub fn mode(&self) -> watch::Receiver<crate::actors::Mode> {
        self.shared.mode.clone()
    }

    /// Whether Pair or Quiet mode pauses AI now.
    pub fn pauses_ai(&self) -> bool {
        self.shared.pauses_ai()
    }

    /// Refused in Pair or Quiet mode, saying so: no agent starts.
    pub fn refuse_ai_start(&self) -> Result<(), AppError> {
        self.shared.refuse_ai_start()
    }

    /// The current mode, for callers that word a paused state.
    pub fn current_mode(&self) -> crate::actors::Mode {
        self.shared.mode()
    }

    /// `terminals_sup`: the sessions supervisor first, since the server starts its children.
    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::supervisor(
            "terminals_sup",
            &self.sup,
            Flags {
                strategy: Strategy::OneForAll,
                intensity: 3,
                period: Duration::from_secs(60),
            },
            vec![
                ChildSpec::supervisor("sessions", &self.sessions, Flags::default(), vec![]),
                ChildSpec::worker(
                    "terminals",
                    &self.server,
                    (self.shared.clone(), self.sessions.clone()),
                ),
            ],
        )
    }

    /// The WebSocket's secret. Never log it.
    pub fn token(&self) -> &str {
        &self.shared.token
    }

    /// Anvil's CLI directories and MCP token.
    pub fn cli(&self) -> &CliDirs {
        &self.shared.cli
    }

    pub fn watch(&self) -> watch::Receiver<WatchTerminalsResponse> {
        self.shared.list.subscribe()
    }

    /// The running repository session of `kind` in `repo` (its main checkout), as the last list said.
    pub fn repo_session(&self, repo: &str, kind: Kind) -> Option<String> {
        let list = self.shared.list.borrow();
        list.sessions
            .iter()
            .find(|s| {
                s.running
                    && s.purpose == Purpose::Repo.as_str()
                    && s.kind == kind.as_str()
                    && same_folder(&s.cwd, repo)
            })
            .map(|s| s.id.clone())
    }

    /// The point of contact's running repository session in `repo` (Settings › Terminals), if any, and whether a
    /// contact is set whose session isn't running.
    pub async fn contact(&self, repo: &str) -> Result<(Option<String>, bool), sqlx::Error> {
        Ok(match crate::actors::contact(&self.shared.pool).await? {
            None => (None, false),
            Some(c) => match self.repo_session(repo, c.kind) {
                Some(id) => (Some(id), false),
                None => (None, true),
            },
        })
    }

    /// Runs in the helper, as its last list said (and sessions started since). A server that is down knows nothing
    /// runs.
    pub async fn running(&self, id: &str) -> bool {
        self.server
            .send(Running(id.to_owned()))
            .await
            .unwrap_or(false)
    }

    /// Whether a session's MCP token opens Anvil now: only while it runs. From its row, not the helper's last list:
    /// just after an Anvil restart that list is empty, and every session would be refused. A server that is down
    /// refuses.
    pub async fn may_speak(&self, id: &str) -> bool {
        self.server
            .send(MaySpeak(id.to_owned()))
            .await
            .unwrap_or(false)
    }

    /// Ends every session's access to Anvil: their MCP tokens stop working until their CLIs are started again. The CLIs
    /// keep running.
    pub async fn revoke_access(&self) -> Result<(), AppError> {
        self.server.send(RevokeAccess).await.map_err(down)?
    }

    /// A running session's last input and output, from a list asked of the helper now; `None` when it isn't running.
    /// Never the last regular list: it may be 2 s old, and a line typed into a session judged idle from it lands in
    /// what the reader typed since (ANVI-204).
    pub async fn activity(&self, id: &str) -> Option<Activity> {
        self.sync().await;
        self.server
            .send(ActivityOf(id.to_owned()))
            .await
            .ok()
            .flatten()
    }

    /// Turns the session's typed lines on or off.
    pub async fn set_notify(&self, id: &str, on: bool) -> Result<(), AppError> {
        let done = sqlx::query("UPDATE terminals SET notify = ? WHERE id = ?")
            .bind(on)
            .bind(id)
            .execute(&self.shared.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(AppError::Invalid("No such session.".into()));
        }
        self.sync().await;
        Ok(())
    }

    /// Types `line` into a running session and presses Enter a moment later, unless the reader's prompt holds
    /// unsent text: the helper checks that atomically under its input lock and answers `Typed`, `Waiting` or `Gone`.
    pub async fn type_line(&self, id: &str, line: &str) -> TypeOutcome {
        let request = Request::TypeLine {
            id: id.to_owned(),
            line: line.to_owned(),
        };
        let typed = match request_at(&self.shared.socket, &request).await {
            Ok(reply) => reply.typed.unwrap_or(TypeOutcome::Gone),
            Err(_) => TypeOutcome::Gone,
        };
        self.server.cast(Tried(id.to_owned(), typed)).ok();
        typed
    }

    /// Asks the helper now instead of at the next list.
    async fn sync(&self) {
        // A server that is down cannot ask; the caller's next check then refuses.
        self.server.send(SyncNow).await.ok();
    }

    /// Whether the list says what runs now: right after a start it says nothing until the helper answered.
    pub async fn known(&self) -> bool {
        self.server.send(SyncNow).await.unwrap_or(false)
    }

    /// A running session with this purpose: its kind and folder. Anything else (unknown, ended, another purpose) is
    /// `None`.
    pub async fn purpose_session(&self, id: &str, purpose: Purpose) -> Option<(Kind, String)> {
        if !self.running(id).await {
            // Right after an Anvil restart nothing is listed yet: ask the helper before refusing.
            self.sync().await;
        }
        if !self.running(id).await {
            return None;
        }
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT kind, cwd FROM terminals WHERE id = ? AND purpose = ? AND ended_ms IS NULL",
        )
        .bind(id)
        .bind(purpose.as_str())
        .fetch_optional(&self.shared.pool)
        .await
        .ok()?;
        row.and_then(|(kind, cwd)| Some((Kind::parse(&kind)?, cwd)))
    }

    /// A running session Anvil started for an agent (any purpose but a shell): its purpose, CLI and folder.
    pub async fn agent_session(&self, id: &str) -> Option<(Purpose, Kind, String)> {
        if !self.running(id).await {
            self.sync().await;
        }
        if !self.running(id).await {
            return None;
        }
        let row: Option<(String, String, String)> = sqlx::query_as(
            "SELECT purpose, kind, cwd FROM terminals WHERE id = ? AND kind != 'shell' AND ended_ms IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.shared.pool)
        .await
        .ok()?;
        row.and_then(|(purpose, kind, cwd)| {
            Some((Purpose::parse(&purpose)?, Kind::parse(&kind)?, cwd))
        })
    }

    /// Whether a message reaches this session: a running agent session, or a goal's work session that isn't over. One at rest
    /// is woken by it; one the reader paused, or that keeps exiting, is told at its Resume.
    pub async fn reachable(&self, id: &str) -> bool {
        self.agent_session(id).await.is_some()
            || matches!(
                self.purpose_session_state(id).await,
                Ok(Some((Purpose::Work, state))) if state.live()
            )
    }

    /// A session's purpose and parsed state: `None` when there is no such session.
    pub async fn purpose_session_state(
        &self,
        id: &str,
    ) -> Result<Option<(Purpose, SessionState)>, AppError> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT purpose, COALESCE(state, '') FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.shared.pool)
                .await?;
        row.map(|(purpose, state)| {
            let purpose = Purpose::parse(&purpose)
                .ok_or_else(|| AppError::Invalid(format!("Unknown purpose: {purpose}")))?;
            let state = SessionState::parse(&state)
                .ok_or_else(|| AppError::Invalid(format!("Unknown session state: {state}")))?;
            Ok((purpose, state))
        })
        .transpose()
    }

    /// Whether a purpose session exists and is still live (running, paused, at rest, waiting its turn or crashing).
    pub async fn purpose_live(&self, id: &str) -> Result<bool, AppError> {
        Ok(self
            .purpose_session_state(id)
            .await?
            .is_some_and(|(_, state)| state.live()))
    }

    /// What the goal's review or plan council waits for, while it waits its turn (`waits_for`).
    pub fn goal_waits_for(&self, goal: &str) -> Option<String> {
        let list = self.shared.list.borrow();
        let waits = |s: &&TerminalSession| s.goal_id == goal && !s.waits_for.is_empty();
        list.sessions
            .iter()
            .find(waits)
            .map(|s| s.waits_for.clone())
    }

    /// When the time limit of a review or plan council asked for at `asked_ms` starts: then, or at its turn when it
    /// waited for one, or at its Resume. `None` when no limit runs: it still waits, is paused, or is over.
    pub async fn limit_from(&self, id: &str, asked_ms: i64) -> Result<Option<i64>, AppError> {
        match self.purpose_session_state(id).await? {
            Some((_, SessionState::Waiting | SessionState::Paused)) => return Ok(None),
            Some((_, state)) if state.live() => {}
            _ => return Ok(None),
        }
        let turn: Option<i64> = sqlx::query_scalar("SELECT turn_ms FROM terminals WHERE id = ?")
            .bind(id)
            .fetch_one(&self.shared.pool)
            .await?;
        Ok(Some(turn.map_or(asked_ms, |t| t.max(asked_ms))))
    }

    /// Waits until `id` has shown output and then stayed quiet for `quiet` (or `limit` passed); false when it ended
    /// before becoming ready.
    pub async fn wait_ready(&self, id: &str, quiet: Duration, limit: Duration) -> bool {
        let began = std::time::Instant::now();
        let mut last = None;
        let mut changed = std::time::Instant::now();
        loop {
            let Some(activity) = self.activity(id).await else {
                return false;
            };
            if activity.last_output != last {
                last = activity.last_output;
                changed = std::time::Instant::now();
            }
            if (last.is_some() && changed.elapsed() >= quiet) || began.elapsed() >= limit {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// A session's purpose and state: `None` when there is no such session.
    pub async fn purpose_state(&self, id: &str) -> Result<Option<(Purpose, String)>, AppError> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT purpose, COALESCE(state, '') FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.shared.pool)
                .await?;
        row.map(|(purpose, state)| {
            Purpose::parse(&purpose)
                .map(|p| (p, state))
                .ok_or_else(|| AppError::Invalid(format!("Unknown purpose: {purpose}")))
        })
        .transpose()
    }

    /// The Settings › Terminals command for `kind` (empty: the CLI's default).
    pub async fn command(&self, kind: Kind) -> Result<String, sqlx::Error> {
        command(&self.shared.pool, kind).await
    }

    /// Starts a session as `start` says: in its `cwd`, with `command` the Settings field for an agent CLI and its
    /// `purpose` (any but `Ordinary` is supervised from here on). `issue_type` is a New
    /// issue's bug, work or idea (empty is work), and is refused for any other purpose.
    pub async fn start_session(
        &self,
        mut start: StartSession,
    ) -> Result<TerminalSession, AppError> {
        if start.purpose == Purpose::Repo {
            // One per CLI per repository, whichever of its worktrees it's started from.
            start.cwd = crate::local::main_checkout(&start.cwd).await?;
        }
        self.server.send(start).await.map_err(down)?
    }

    /// `start_session` for a session that fixes a pull request's failed check: refused while `CLI_RUNS` of its CLI's
    /// sessions work, the running work sessions and those of `asked` (started so before) that are open.
    pub async fn start_fix(
        &self,
        start: StartSession,
        asked: Vec<String>,
    ) -> Result<TerminalSession, AppError> {
        self.server
            .send(StartFix { start, asked })
            .await
            .map_err(down)?
    }

    /// Refused, with why, when `start_fix` would be.
    pub async fn fix_turn(&self, kind: Kind, asked: Vec<String>) -> Result<(), AppError> {
        self.server
            .send(FixTurn { kind, asked })
            .await
            .map_err(down)?
    }

    /// The newest agent session running in `folder` that may change its code: an ordinary, repository or work session.
    pub async fn agent_in(&self, folder: &str) -> Result<Option<String>, AppError> {
        self.sync().await;
        self.server
            .send(AgentIn(folder.to_owned()))
            .await
            .map_err(down)?
    }

    /// The session a message about `folder`'s code goes to: the agent running there, else a goal's work session at rest
    /// there (the message wakes it) or a repository session whose group's worktree it is.
    pub async fn works_in(&self, folder: &str) -> Result<Option<String>, AppError> {
        if let Some(id) = self.agent_in(folder).await? {
            return Ok(Some(id));
        }
        let there: Vec<String> = (self.shared.list.borrow().sessions.iter())
            .filter(|s| {
                matches!(
                    Purpose::parse(&s.purpose),
                    Some(Purpose::Repo | Purpose::Work)
                ) && (same_folder(&s.cwd, folder)
                    || (!s.worktree.is_empty() && same_folder(&s.worktree, folder)))
            })
            .map(|s| s.id.clone())
            .collect();
        for id in there {
            if self.reachable(&id).await {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// The CLI conversation id a session's row holds (`agent_session_id`), empty when none.
    pub async fn conversation(&self, id: &str) -> Result<String, AppError> {
        self.server
            .send(Conversation(id.to_owned()))
            .await
            .map_err(down)?
    }

    /// Reopens an ended Claude Code or pi session's conversation in a new process, in the same row.
    pub async fn resume(&self, id: &str) -> Result<(), AppError> {
        self.server
            .send(Resume(id.to_owned()))
            .await
            .map_err(down)?
    }

    /// Resumes a paused purpose session: `running` again, supervised, and its CLI started.
    pub async fn resume_purpose(&self, id: &str) -> Result<(), AppError> {
        self.server
            .send(ResumePurpose(id.to_owned(), None))
            .await
            .map_err(down)?
    }

    /// Resumes a paused purpose session driven by `driver` from now on: its launch gives what that driver gets.
    pub async fn resume_as(&self, id: &str, driver: Driver) -> Result<(), AppError> {
        self.server
            .send(ResumePurpose(id.to_owned(), Some(driver)))
            .await
            .map_err(down)?
    }

    /// Who drives a session, as its row says.
    pub async fn driver(&self, id: &str) -> Result<Option<Driver>, AppError> {
        let driver: Option<String> =
            sqlx::query_scalar("SELECT driver FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.shared.pool)
                .await?;
        driver
            .map(|d| {
                Driver::parse(&d).ok_or_else(|| AppError::Invalid(format!("Unknown driver: {d}")))
            })
            .transpose()
    }

    /// Ends a purpose session (`paused`, `cancelled`, `closed`): records the state, stops its supervisor, then hangs
    /// up if it runs. One message to the server, so a restart is either finished and hung up on, or never starts.
    pub async fn end(&self, id: &str, state: &str) -> Result<(), AppError> {
        self.server
            .send(End {
                id: id.to_owned(),
                state: state.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Puts a running work session with nothing to do at rest: its CLI stops and its conversation waits for a wake.
    /// False when it was left as it is (not a work session, not running, or a wake already waits for it).
    pub async fn rest(&self, id: &str) -> Result<bool, AppError> {
        self.server.send(Rest(id.to_owned())).await.map_err(down)?
    }

    /// Has `line` typed into a work session or a review once it is idle: one at rest is resumed first, and a review
    /// that waits its turn gets it after its start. A line already
    /// waiting isn't added twice. One the reader paused, or Quiet mode, keeps it for its Resume.
    pub async fn wake(&self, id: &str, line: &str) -> Result<(), AppError> {
        self.server
            .send(Wake {
                id: id.to_owned(),
                line: line.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Hangs up on an ordinary session. A purpose session has Pause, Cancel and Close instead: Stop would only
    /// restart it.
    pub async fn stop(&self, id: &str) -> Result<(), AppError> {
        self.server.send(Stop(id.to_owned())).await.map_err(down)?
    }

    /// Stops every ordinary session. Purpose sessions are left alone: stopped, they would only restart.
    pub async fn stop_all(&self) -> Result<(), AppError> {
        self.server.send(StopAll).await.map_err(down)
    }

    pub async fn dismiss(&self, id: &str) -> Result<(), AppError> {
        self.server
            .send(Dismiss(id.to_owned()))
            .await
            .map_err(down)?
    }

    /// Sends the session list again, read now: a goal just linked a session to itself.
    pub fn relist(&self) -> Result<(), AppError> {
        self.server.cast(Relist).map_err(down)
    }

    pub fn mark_seen(&self, id: &str) -> Result<(), AppError> {
        self.server.cast(MarkSeen(id.to_owned())).map_err(down)
    }

    /// Stops the helper and every session in it, so the next session starts this Anvil's own.
    pub async fn restart_helper(&self) -> Result<(), AppError> {
        self.server.send(RestartHelper).await.map_err(down)
    }

    /// The queue's Stop: pauses these sessions of its running item, held until `queue_resume`. One Quiet mode paused is
    /// held too, and a review that waits its turn doesn't get it; one the reader paused, and a repository session, is
    /// left as it is.
    pub async fn queue_pause(&self, ids: Vec<String>) -> Result<(), AppError> {
        self.server.send(QueuePause(ids)).await.map_err(down)?
    }

    /// The queue goes on: lets go of these sessions. What Anvil paused reopens, unless Pair or Quiet mode is on.
    pub async fn queue_resume(&self, ids: Vec<String>) -> Result<(), AppError> {
        self.server.send(QueueResume(ids)).await.map_err(down)?
    }

    /// Going to Pair or Quiet: pauses every running agent session, marked so `quiet_resume` relaunches it in Assistant.
    /// Shells keep running.
    pub async fn quiet_pause(&self) -> Result<(), AppError> {
        self.server.send(QuietPause).await.map_err(down)?
    }

    /// Back in Assistant mode: reopens what `quiet_pause` paused, but for what the queue's Stop holds.
    pub async fn quiet_resume(&self) -> Result<(), AppError> {
        self.server.send(QuietResume).await.map_err(down)?
    }

    /// Running purpose sessions whose model can be checked for a stall (goal setup, plan, group, review, describe).
    pub async fn stall_candidates(&self) -> Result<Vec<StallCandidate>, AppError> {
        self.server.send(StallCandidates).await.map_err(down)?
    }

    /// Saves a session's stall episode (`stall_since_ms`, `stall_retries`, `stall_gave_up`).
    pub async fn set_stall(&self, id: &str, state: StallState) -> Result<(), AppError> {
        self.server
            .send(SetStall {
                id: id.to_owned(),
                state,
            })
            .await
            .map_err(down)?
    }

    /// Keeps the conversation a pi session says it is in (`/new`, `/resume` and `/fork` change it), so Resume opens that
    /// one. Only for a session that runs the reader's own setup: a sandboxed one could name a file its sandbox hides.
    pub async fn set_conversation(
        &self,
        id: &str,
        conversation: &str,
        file: &str,
    ) -> Result<(), AppError> {
        self.server
            .send(SetConversation {
                id: id.to_owned(),
                conversation: conversation.to_owned(),
                file: file.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Stops a running purpose session's CLI (the reader's Restart, or a stalled model's) and reopens its conversation
    /// in the same row and id (resume flag), keeping it running and supervised.
    pub async fn restart_cli(&self, id: &str) -> Result<(), AppError> {
        self.server
            .send(RestartCli(id.to_owned()))
            .await
            .map_err(down)?
    }
}

async fn command(pool: &SqlitePool, kind: Kind) -> Result<String, sqlx::Error> {
    let commands = crate::actors::terminals(pool).await?;
    Ok(match kind {
        Kind::Claude => commands.claude_command,
        Kind::Pi => commands.pi_command,
        Kind::Shell => String::new(),
    })
}

/// A running goal-owned session whose model can be checked for a stall.
#[derive(Clone, Debug)]
pub struct StallCandidate {
    pub id: String,
    pub kind: Kind,
    pub purpose: Purpose,
    /// The CLI conversation id whose transcript file is read.
    pub agent_session: String,
    pub state: StallState,
    /// The session's most recent PTY output, epoch ms; recent output means the model may still be streaming.
    pub last_output: Option<i64>,
}

/// The stall episode kept on a session's row: when it started, retries and whether Anvil gave up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StallState {
    pub since_ms: Option<i64>,
    pub retries: i64,
    pub gave_up: bool,
    /// When Anvil last reopened the session and typed continue, epoch ms.
    pub retry_ms: Option<i64>,
}

pub struct StallCandidates;
pub struct SetStall {
    pub id: String,
    pub state: StallState,
}
pub struct RestartCli(pub String);

pub struct StartSession {
    pub kind: String,
    pub cwd: String,
    pub prompt: String,
    pub command: String,
    /// The agent's model (`--model`); empty for the CLI's default.
    pub model: String,
    pub size: (u16, u16),
    pub purpose: Purpose,
    /// Who drives it: what its launch gives it (`Driver`).
    pub driver: Driver,
    pub issue_type: String,
    /// An agent session (ordinary, repository or review) that reopens this conversation of the CLI's, instead of
    /// starting one.
    pub resume: String,
}
pub struct StartFix {
    pub start: StartSession,
    pub asked: Vec<String>,
}
pub struct FixTurn {
    pub kind: Kind,
    pub asked: Vec<String>,
}
pub struct AgentIn(pub String);
/// The CLI conversation id a session's row holds (`agent_session_id`), empty when none.
pub struct Conversation(pub String);
pub struct Resume(pub String);
/// A paused purpose session resumed: driven as before (`None`), or as decided again.
pub struct ResumePurpose(pub String, pub Option<Driver>);
pub struct End {
    pub id: String,
    pub state: String,
}
pub struct Rest(pub String);
pub struct Wake {
    pub id: String,
    pub line: String,
}
/// The conversation a pi session is in now: its id and the file it is saved in.
pub struct SetConversation {
    pub id: String,
    pub conversation: String,
    pub file: String,
}
pub struct Stop(pub String);
pub struct StopAll;
pub struct Dismiss(pub String);
pub struct Running(pub String);
pub struct MaySpeak(pub String);
pub struct RevokeAccess;
/// A running session's activity, as the helper's last list said.
pub struct ActivityOf(pub String);
/// Asks the helper what runs; whether that is known now (`Terminals::known`).
pub struct SyncNow;
pub struct RestartHelper;
pub struct QueuePause(pub Vec<String>);
pub struct QueueResume(pub Vec<String>);
pub struct QuietPause;
pub struct QuietResume;
/// A view opened session `.0`; `.1` is the first thing it said of itself. Answers its number and what it is told.
pub struct ViewOpened(pub String, pub Control);

// Every call may wait on the helper, whose requests have their own timeouts (`request_at`), or on a call queued behind
// one that does.
requests!(TerminalsServer, Call {
    StartSession => Result<TerminalSession, AppError>, timeout = INFINITY;
    StartFix => Result<TerminalSession, AppError>, timeout = INFINITY;
    FixTurn => Result<(), AppError>, timeout = INFINITY;
    AgentIn => Result<Option<String>, AppError>, timeout = INFINITY;
    Conversation => Result<String, AppError>, timeout = INFINITY;
    SetConversation => Result<(), AppError>, timeout = INFINITY;
    Resume => Result<(), AppError>, timeout = INFINITY;
    ResumePurpose => Result<(), AppError>, timeout = INFINITY;
    End => Result<(), AppError>, timeout = INFINITY;
    Rest => Result<bool, AppError>, timeout = INFINITY;
    Wake => Result<(), AppError>, timeout = INFINITY;
    Stop => Result<(), AppError>, timeout = INFINITY;
    StopAll => (), timeout = INFINITY;
    Dismiss => Result<(), AppError>, timeout = INFINITY;
    Running => bool, timeout = INFINITY;
    MaySpeak => bool, timeout = INFINITY;
    RevokeAccess => Result<(), AppError>, timeout = INFINITY;
    ActivityOf => Option<Activity>, timeout = INFINITY;
    SyncNow => bool, timeout = INFINITY;
    RestartHelper => (), timeout = INFINITY;
    QueuePause => Result<(), AppError>, timeout = INFINITY;
    QueueResume => Result<(), AppError>, timeout = INFINITY;
    QuietPause => Result<(), AppError>, timeout = INFINITY;
    QuietResume => Result<(), AppError>, timeout = INFINITY;
    StallCandidates => Result<Vec<StallCandidate>, AppError>, timeout = INFINITY;
    SetStall => Result<(), AppError>, timeout = INFINITY;
    RestartCli => Result<(), AppError>, timeout = INFINITY;
    ViewOpened => (u64, watch::Receiver<Told>), timeout = INFINITY;
});

/// A supervised session's worker asks for its CLI: adopted if it runs, else its conversation is resumed.
pub struct Ensure(pub String);
pub struct MarkSeen(pub String);
/// A goal linked a session: its listed repository and title are read again now, not at the next list.
pub struct Relist;
/// What became of a line typed into a session.
pub struct Tried(pub String, pub TypeOutcome);
/// View `.1` of session `.0` was used, or wants another size.
pub struct ViewSaid(pub String, pub u64, pub Control);
/// View `.1` of session `.0` is gone.
pub struct ViewLeft(pub String, pub u64);

casts!(
    TerminalsServer,
    Cast {
        Ensure,
        MarkSeen,
        Relist,
        Tried,
        ViewSaid,
        ViewLeft
    }
);

pub enum Info {
    /// Ask the helper what runs.
    Tick,
    /// A session's supervisor ended: gave up (a crash reason) or was stopped. The number tells which supervisor.
    Down(String, u64, Reason),
}

/// A running purpose session, as the server supervises it.
struct Supervised {
    cli: Handle<SessionCli>,
    /// Which supervisor of this session: a `Down` from an older one is stale.
    n: u64,
    /// Its CLI was started or adopted, and has not been reported gone since.
    spawned: bool,
}

/// What a view is told of its session.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Told {
    /// `None` until a view has set it (a session from before sizes were stored).
    size: Option<(u16, u16)>,
    in_charge: bool,
    /// Counts the size's changes: a view that missed one still has to draw anew.
    change: u64,
}

struct OpenView {
    n: u64,
    /// The size its window has room for.
    wants: Option<(u16, u16)>,
    used: bool,
    told: watch::Sender<Told>,
}

/// A session's open views. The session has the size of the one in charge: the one used last.
#[derive(Default)]
struct Views {
    /// Those never used first (the newest last), then the others in the order they were used.
    open: Vec<OpenView>,
    /// Whether the last of `open` is in charge. Not so after a restart, until a view is used: the size stays.
    taken: bool,
    size: Option<(u16, u16)>,
    change: u64,
}

impl Views {
    fn add(&mut self, view: OpenView) {
        let at = self.open.iter().position(|v| v.used);
        self.open.insert(at.unwrap_or(self.open.len()), view);
    }

    fn said(&mut self, n: u64, said: Control) {
        let Some(at) = self.open.iter().position(|v| v.n == n) else {
            return;
        };
        let wants = said.resize.filter(|&(cols, rows)| cols > 0 && rows > 0);
        if wants.is_some() {
            self.open[at].wants = wants;
        }
        // A session with no size yet takes the first view's.
        if said.used || (self.size.is_none() && wants.is_some()) {
            let mut view = self.open.remove(at);
            view.used = true;
            self.open.push(view);
            self.taken = true;
        }
    }

    /// The one used before a view in charge takes over from it.
    fn left(&mut self, n: u64) {
        self.open.retain(|v| v.n != n);
        if let Some(view) = self.open.last_mut().filter(|_| self.taken) {
            view.used = true;
        }
    }

    /// The size the session should get, when it hasn't.
    fn wanted(&self) -> Option<(u16, u16)> {
        let view = self.open.last().filter(|_| self.taken)?;
        view.wants.filter(|&w| Some(w) != self.size)
    }

    fn tell(&self) {
        for (i, view) in self.open.iter().enumerate() {
            let now = Told {
                size: self.size,
                in_charge: self.taken && i + 1 == self.open.len(),
                change: self.change,
            };
            view.told
                .send_if_modified(|t| std::mem::replace(t, now) != now);
        }
    }
}

/// The `terminals` server: the one conversation with the helper about what runs, so a session is never spawned twice.
pub struct TerminalsServer {
    shared: Arc<Shared>,
    sessions: Handle<Supervisor>,
    /// What runs in the helper, as its last list said (and sessions started since).
    live: HashMap<String, Activity>,
    /// The sessions whose unsent text holds a line: since when, and when it was last tried (epoch ms).
    held: HashMap<String, (i64, i64)>,
    /// The helper is from another Anvil: new sessions wait until the reader restarts it.
    problem: Option<String>,
    supervised: HashMap<String, Supervised>,
    /// The last supervisor's number.
    started: u64,
    views: HashMap<String, Views>,
    /// The last view's number.
    opened: u64,
}

impl GenServer for TerminalsServer {
    type Args = (Arc<Shared>, Handle<Supervisor>);
    type Call = Call;
    type Cast = Cast;
    type Info = Info;

    /// A helper left running by a previous Anvil is adopted (or, from another version, reported). The first list
    /// runs at once: it ends rows the helper no longer has and supervises running purpose sessions again.
    async fn init((shared, sessions): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        let mut s = Self {
            shared,
            sessions,
            live: HashMap::new(),
            held: HashMap::new(),
            problem: None,
            supervised: HashMap::new(),
            started: 0,
            views: HashMap::new(),
            opened: 0,
        };
        // Another version is recorded as the problem; a helper that does not answer is started on the first session.
        if s.shared.socket.exists() {
            s.hello().await.ok();
        }
        me.info(Info::Tick);
        Ok(s)
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Tick => {
                self.sync(me).await;
                me.send_after(LIST_EVERY, Info::Tick);
            }
            Info::Down(id, n, reason) => self.down(id, n, reason).await,
        }
        Flow::Continue
    }
}

impl HandleCall<StartSession> for TerminalsServer {
    async fn handle_call(&mut self, m: StartSession, me: &Ctx<Self>) -> Reply<Self, StartSession> {
        Reply::now(self.start_session(m, me).await)
    }
}

/// Counted and started in one message, so two requests can't both take the last place.
impl HandleCall<StartFix> for TerminalsServer {
    async fn handle_call(
        &mut self,
        StartFix { start, asked }: StartFix,
        me: &Ctx<Self>,
    ) -> Reply<Self, StartFix> {
        Reply::now(match self.fix_turn(&start.kind, &asked).await {
            Ok(()) => self.start_session(start, me).await,
            Err(e) => Err(e),
        })
    }
}

impl HandleCall<FixTurn> for TerminalsServer {
    async fn handle_call(
        &mut self,
        FixTurn { kind, asked }: FixTurn,
        _: &Ctx<Self>,
    ) -> Reply<Self, FixTurn> {
        Reply::now(self.fix_turn(kind.as_str(), &asked).await)
    }
}

impl HandleCall<AgentIn> for TerminalsServer {
    async fn handle_call(
        &mut self,
        AgentIn(folder): AgentIn,
        _: &Ctx<Self>,
    ) -> Reply<Self, AgentIn> {
        Reply::now(self.agent_in(&folder).await)
    }
}

impl HandleCall<Conversation> for TerminalsServer {
    async fn handle_call(
        &mut self,
        Conversation(id): Conversation,
        _: &Ctx<Self>,
    ) -> Reply<Self, Conversation> {
        let got: Result<Option<String>, sqlx::Error> =
            sqlx::query_scalar("SELECT agent_session_id FROM terminals WHERE id = ?")
                .bind(&id)
                .fetch_optional(&self.shared.pool)
                .await;
        Reply::now(got.map(|id| id.unwrap_or_default()).map_err(Into::into))
    }
}

impl HandleCall<SetConversation> for TerminalsServer {
    async fn handle_call(
        &mut self,
        m: SetConversation,
        _: &Ctx<Self>,
    ) -> Reply<Self, SetConversation> {
        if !is_conversation_id(&m.conversation) || !Path::new(&m.file).is_absolute() {
            return Reply::now(Err(AppError::Invalid(
                "A conversation is reported by its id and its file's absolute path.".into(),
            )));
        }
        let set = sqlx::query(
            "UPDATE terminals SET agent_session_id = ?, agent_session_file = ? \
             WHERE id = ? AND kind = ? AND purpose IN (?, ?)",
        )
        .bind(&m.conversation)
        .bind(&m.file)
        .bind(&m.id)
        .bind(Kind::Pi.as_str())
        .bind(Purpose::Ordinary.as_str())
        .bind(Purpose::Repo.as_str())
        .execute(&self.shared.pool)
        .await;
        Reply::now(set.map(drop).map_err(Into::into))
    }
}

impl HandleCall<Resume> for TerminalsServer {
    async fn handle_call(&mut self, Resume(id): Resume, _: &Ctx<Self>) -> Reply<Self, Resume> {
        // A `continue` its last CLI ended before is not the reader's Resume's to type.
        let r = match self.drop_continue(&id).await {
            Ok(()) => self.respawn(&id).await,
            Err(e) => Err(e.into()),
        };
        self.publish().await;
        Reply::now(r)
    }
}

impl HandleCall<ResumePurpose> for TerminalsServer {
    async fn handle_call(
        &mut self,
        ResumePurpose(id, driver): ResumePurpose,
        me: &Ctx<Self>,
    ) -> Reply<Self, ResumePurpose> {
        Reply::now(self.resume_purpose(&id, driver, me).await)
    }
}

impl HandleCall<End> for TerminalsServer {
    async fn handle_call(&mut self, End { id, state }: End, _: &Ctx<Self>) -> Reply<Self, End> {
        Reply::now(self.end(&id, &state).await)
    }
}

impl HandleCall<Rest> for TerminalsServer {
    async fn handle_call(&mut self, Rest(id): Rest, _: &Ctx<Self>) -> Reply<Self, Rest> {
        let r = self.rest(&id).await;
        self.publish().await;
        Reply::now(r)
    }
}

impl HandleCall<Wake> for TerminalsServer {
    async fn handle_call(&mut self, Wake { id, line }: Wake, me: &Ctx<Self>) -> Reply<Self, Wake> {
        let r = self.wake(&id, &line).await;
        if r.is_ok() {
            self.sync(me).await;
        }
        Reply::now(r)
    }
}

impl HandleCall<Stop> for TerminalsServer {
    async fn handle_call(&mut self, Stop(id): Stop, _: &Ctx<Self>) -> Reply<Self, Stop> {
        Reply::now(self.stop(&id).await)
    }
}

impl HandleCall<StopAll> for TerminalsServer {
    async fn handle_call(&mut self, _: StopAll, _: &Ctx<Self>) -> Reply<Self, StopAll> {
        self.stop_all().await;
        Reply::now(())
    }
}

impl HandleCall<QueuePause> for TerminalsServer {
    async fn handle_call(
        &mut self,
        QueuePause(ids): QueuePause,
        _: &Ctx<Self>,
    ) -> Reply<Self, QueuePause> {
        let r = self.queue_pause(&ids).await;
        self.publish().await;
        Reply::now(r)
    }
}

impl HandleCall<QueueResume> for TerminalsServer {
    async fn handle_call(
        &mut self,
        QueueResume(ids): QueueResume,
        me: &Ctx<Self>,
    ) -> Reply<Self, QueueResume> {
        let r = self.queue_resume(&ids).await;
        self.sync(me).await;
        Reply::now(r)
    }
}

impl HandleCall<QuietPause> for TerminalsServer {
    async fn handle_call(&mut self, _: QuietPause, _: &Ctx<Self>) -> Reply<Self, QuietPause> {
        let r = self.quiet_pause().await;
        self.publish().await;
        Reply::now(r)
    }
}

impl HandleCall<QuietResume> for TerminalsServer {
    async fn handle_call(&mut self, _: QuietResume, me: &Ctx<Self>) -> Reply<Self, QuietResume> {
        // Its round records what has ended since the pause, then reopens it.
        self.sync(me).await;
        Reply::now(Ok(()))
    }
}

impl HandleCall<Dismiss> for TerminalsServer {
    async fn handle_call(&mut self, Dismiss(id): Dismiss, _: &Ctx<Self>) -> Reply<Self, Dismiss> {
        Reply::now(self.dismiss(&id).await)
    }
}

impl HandleCall<Running> for TerminalsServer {
    async fn handle_call(&mut self, Running(id): Running, _: &Ctx<Self>) -> Reply<Self, Running> {
        Reply::now(self.live.contains_key(&id))
    }
}

impl HandleCall<MaySpeak> for TerminalsServer {
    async fn handle_call(
        &mut self,
        MaySpeak(id): MaySpeak,
        _: &Ctx<Self>,
    ) -> Reply<Self, MaySpeak> {
        // Paused, at rest or closed counts at once, before its CLI is gone. An ordinary session has no state.
        let open = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM terminals WHERE id = ? AND ended_ms IS NULL \
             AND (purpose = ? OR state = ?))",
        )
        .bind(&id)
        .bind(Purpose::Ordinary.as_str())
        .bind(SessionState::Running.as_str())
        .fetch_one(&self.shared.pool)
        .await;
        Reply::now(open.unwrap_or_else(|e| {
            eprintln!("anvil: reading whether session {id} runs failed: {e}");
            false
        }))
    }
}

impl HandleCall<RevokeAccess> for TerminalsServer {
    async fn handle_call(&mut self, _: RevokeAccess, _: &Ctx<Self>) -> Reply<Self, RevokeAccess> {
        Reply::now(self.shared.cli.rotate().map_err(|e| {
            AppError::Precondition(format!(
                "Agents still have their access: Anvil could not write a new key: {e}"
            ))
        }))
    }
}

impl HandleCall<StallCandidates> for TerminalsServer {
    async fn handle_call(
        &mut self,
        _: StallCandidates,
        _: &Ctx<Self>,
    ) -> Reply<Self, StallCandidates> {
        Reply::now(self.stall_candidates().await)
    }
}

impl HandleCall<SetStall> for TerminalsServer {
    async fn handle_call(
        &mut self,
        SetStall { id, state }: SetStall,
        _: &Ctx<Self>,
    ) -> Reply<Self, SetStall> {
        let r = self.set_stall(&id, &state).await;
        self.publish().await;
        Reply::now(r)
    }
}

impl HandleCall<RestartCli> for TerminalsServer {
    async fn handle_call(
        &mut self,
        RestartCli(id): RestartCli,
        _: &Ctx<Self>,
    ) -> Reply<Self, RestartCli> {
        let r = self.restart_cli(&id).await;
        self.publish().await;
        Reply::now(r)
    }
}

impl HandleCall<ActivityOf> for TerminalsServer {
    async fn handle_call(
        &mut self,
        ActivityOf(id): ActivityOf,
        _: &Ctx<Self>,
    ) -> Reply<Self, ActivityOf> {
        Reply::now(self.live.get(&id).copied())
    }
}

impl HandleCall<SyncNow> for TerminalsServer {
    async fn handle_call(&mut self, _: SyncNow, me: &Ctx<Self>) -> Reply<Self, SyncNow> {
        Reply::now(self.sync(me).await)
    }
}

impl HandleCall<RestartHelper> for TerminalsServer {
    async fn handle_call(
        &mut self,
        _: RestartHelper,
        me: &Ctx<Self>,
    ) -> Reply<Self, RestartHelper> {
        self.restart_helper(me).await;
        Reply::now(())
    }
}

impl HandleCast<Ensure> for TerminalsServer {
    async fn handle_cast(&mut self, Ensure(id): Ensure, _: &Ctx<Self>) -> Flow {
        self.ensure_or_exit(&id).await;
        self.publish().await;
        Flow::Continue
    }
}

impl HandleCast<Relist> for TerminalsServer {
    async fn handle_cast(&mut self, _: Relist, _: &Ctx<Self>) -> Flow {
        self.publish().await;
        Flow::Continue
    }
}

impl HandleCast<Tried> for TerminalsServer {
    async fn handle_cast(&mut self, Tried(id, typed): Tried, _: &Ctx<Self>) -> Flow {
        if self.tried(&id, typed) {
            self.publish().await;
        }
        Flow::Continue
    }
}

impl HandleCast<MarkSeen> for TerminalsServer {
    async fn handle_cast(&mut self, MarkSeen(id): MarkSeen, _: &Ctx<Self>) -> Flow {
        self.mark_seen(&id).await;
        Flow::Continue
    }
}

impl HandleCall<ViewOpened> for TerminalsServer {
    async fn handle_call(
        &mut self,
        ViewOpened(id, said): ViewOpened,
        _: &Ctx<Self>,
    ) -> Reply<Self, ViewOpened> {
        if !self.views.contains_key(&id) {
            let size = self.stored_size(&id).await;
            self.views.insert(
                id.clone(),
                Views {
                    size,
                    ..Default::default()
                },
            );
        }
        self.opened += 1;
        let n = self.opened;
        let (told, hears) = watch::channel(Told::default());
        let views = self.views.get_mut(&id).expect("inserted above");
        views.add(OpenView {
            n,
            wants: None,
            used: false,
            told,
        });
        views.said(n, said);
        self.settle(&id).await;
        Reply::now((n, hears))
    }
}

impl HandleCast<ViewSaid> for TerminalsServer {
    async fn handle_cast(&mut self, ViewSaid(id, n, said): ViewSaid, _: &Ctx<Self>) -> Flow {
        if let Some(views) = self.views.get_mut(&id) {
            views.said(n, said);
            self.settle(&id).await;
        }
        Flow::Continue
    }
}

impl HandleCast<ViewLeft> for TerminalsServer {
    async fn handle_cast(&mut self, ViewLeft(id, n): ViewLeft, _: &Ctx<Self>) -> Flow {
        if let Some(views) = self.views.get_mut(&id) {
            views.left(n);
            if views.open.is_empty() {
                self.views.remove(&id);
            } else {
                self.settle(&id).await;
            }
        }
        Flow::Continue
    }
}

impl TerminalsServer {
    /// The size its row has, for a session some view has sized.
    async fn stored_size(&self, id: &str) -> Option<(u16, u16)> {
        let row: Result<Option<(Option<u16>, Option<u16>)>, _> =
            sqlx::query_as("SELECT cols, rows FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.shared.pool)
                .await;
        match row {
            Ok(row) => row.and_then(|(cols, rows)| cols.zip(rows)),
            Err(e) => {
                eprintln!("anvil: reading session {id}'s size failed: {e}");
                None
            }
        }
    }

    /// Gives session `id` the size of the view in charge when it has another, then tells every view. Only here is a
    /// session resized while it runs: were views to do it, a slow one could put an old size back.
    async fn settle(&mut self, id: &str) {
        let Some(size) = self.views.get(id).map(Views::wanted) else {
            return;
        };
        if let Some((cols, rows)) = size {
            // The helper resizes as it attaches; this view then closes, unread.
            let attach = Request::Attach {
                id: id.to_owned(),
                size,
            };
            match self.request(&attach).await {
                Ok(pty::Reply { error: None, .. }) => {
                    if let Some(views) = self.views.get_mut(id) {
                        views.size = size;
                        views.change += 1;
                    }
                    let stored =
                        sqlx::query("UPDATE terminals SET cols = ?, rows = ? WHERE id = ?")
                            .bind(cols)
                            .bind(rows)
                            .bind(id)
                            .execute(&self.shared.pool)
                            .await;
                    if let Err(e) = stored {
                        eprintln!("anvil: storing session {id}'s size failed: {e}");
                    }
                }
                // It just ended: its views end too.
                Ok(_) => {}
                Err(e) => eprintln!("anvil: resizing session {id} failed: {e}"),
            }
        }
        if let Some(views) = self.views.get(id) {
            views.tell();
        }
    }

    async fn request(&self, request: &Request) -> std::io::Result<pty::Reply> {
        request_at(&self.shared.socket, request).await
    }

    /// Asks the helper its version; a different one blocks new sessions until the reader restarts it.
    async fn hello(&mut self) -> Result<(), AppError> {
        let reply = self.request(&Request::Hello).await.map_err(|e| {
            AppError::Precondition(format!("The terminal helper did not answer: {e}"))
        })?;
        let theirs = reply.hello.map(|h| h.version).unwrap_or_default();
        let ours = pty::version();
        self.problem = (theirs != ours).then(|| {
            format!(
                "The terminal helper is from another Anvil ({theirs}; this is {ours}). Restart it to start sessions: its sessions stop."
            )
        });
        self.problem
            .clone()
            .map_or(Ok(()), |p| Err(AppError::Precondition(p)))
    }

    /// A helper that answers, started if none does.
    async fn helper(&mut self) -> Result<(), AppError> {
        if let Some(p) = &self.problem {
            return Err(AppError::Precondition(p.clone()));
        }
        match self.hello().await {
            Ok(()) => return Ok(()),
            // Another version answered: that is the reader's call, not a reason to start a second helper.
            Err(e) if self.problem.is_some() => return Err(e),
            Err(_) => {}
        }
        launch(&self.shared.socket).map_err(|e| {
            AppError::Precondition(format!("Could not start the terminal helper: {e}"))
        })?;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if UnixStream::connect(&self.shared.socket).await.is_ok() {
                return self.hello().await;
            }
        }
        Err(AppError::Precondition(
            "The terminal helper did not start.".into(),
        ))
    }

    /// Asks the helper what runs: saves changed screens, records ended sessions, tells supervised sessions whose CLI
    /// is gone, and supervises running purpose sessions that are not yet.
    /// False when it didn't answer. A helper from another version is never asked: what it runs stays unknown, and
    /// nobody waits for it.
    async fn sync(&mut self, me: &Ctx<Self>) -> bool {
        let mut known = true;
        if self.problem.is_none() {
            match self.sync_rows().await {
                // Only a round the helper answered says what runs: an unanswered one leaves `live` as it was.
                Ok(true) => {
                    self.report_exits();
                    if let Err(e) = self.supervise(me).await {
                        eprintln!("anvil: supervising terminal sessions failed: {e}");
                    }
                    // What a quick Quiet → Assistant switch or Stop → Start found still dying is reopened once its
                    // exit is in.
                    if let Err(e) = self.reopen_due(me).await {
                        eprintln!("anvil: reopening the sessions Anvil paused failed: {e:?}");
                    }
                    if let Err(e) = self.wake_due(me).await {
                        eprintln!("anvil: waking the sessions at rest failed: {e:?}");
                    }
                    if let Err(e) = self.start_due(me).await {
                        eprintln!("anvil: starting the sessions waiting their turn failed: {e:?}");
                    }
                }
                Ok(false) => known = false,
                Err(e) => {
                    known = false;
                    eprintln!("anvil: updating terminal sessions failed: {e}");
                }
            }
        }
        let now = now_ms();
        self.held
            .retain(|_, (_, tried)| now - *tried < HELD_FOR.as_millis() as i64);
        self.publish().await;
        known
    }

    /// Each supervised session whose CLI the helper no longer runs (it exited, the helper died) gets `Exited`: its
    /// worker stops with a crash and its supervisor restarts it, or gives up.
    fn report_exits(&mut self) {
        for (id, s) in &mut self.supervised {
            if s.spawned && !self.live.contains_key(id) {
                s.spawned = false;
                // A worker that is down is being restarted: its `init` asks again.
                s.cli.cast(Exited("its CLI exited".into())).ok();
            }
        }
    }

    /// Supervises every running purpose session that is not yet (after an Anvil restart, or one that gave up
    /// meanwhile). Its worker then asks for its CLI (`Ensure`).
    async fn supervise(&mut self, me: &Ctx<Self>) -> Result<(), sqlx::Error> {
        // Pair and Quiet: nothing relaunches; Assistant mode's next tick picks them up.
        if self.shared.pauses_ai() {
            return Ok(());
        }
        let running: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM terminals WHERE purpose != '' AND state = 'running'",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        for id in running {
            if !self.supervised.contains_key(&id) {
                self.supervise_one(id, me).await;
            }
        }
        Ok(())
    }

    /// Starts `session:<id>` under `sessions` and monitors it. Its worker's `init` asks for the CLI.
    async fn supervise_one(&mut self, id: String, me: &Ctx<Self>) {
        let (sup, cli) = (Handle::<Supervisor>::new(), Handle::<SessionCli>::new());
        let spec = ChildSpec::supervisor(
            format!("session:{id}"),
            &sup,
            Flags {
                strategy: Strategy::OneForOne,
                intensity: CRASH_RESTARTS,
                period: CRASH_PERIOD,
            },
            vec![ChildSpec::worker("cli", &cli, (id.clone(), me.handle()))],
        )
        .restart(Restart::Temporary);
        match self.sessions.start_child(spec).await {
            Ok(()) => {
                self.started += 1;
                let (n, down) = (self.started, id.clone());
                me.monitor_server(&sup, move |reason| Info::Down(down, n, reason));
                self.supervised.insert(
                    id,
                    Supervised {
                        cli,
                        n,
                        spawned: false,
                    },
                );
            }
            Err(e) => eprintln!("anvil: supervising session {id} failed: {e}"),
        }
    }

    /// `ensure`, and a failure goes to the session's worker as `Exited`: its supervisor counts it.
    async fn ensure_or_exit(&mut self, id: &str) {
        if let Err(e) = self.ensure(id).await
            && let Some(s) = self.supervised.get(id)
        {
            // A worker that is down is being restarted: its `init` asks again.
            s.cli
                .cast(Exited(format!("its CLI did not start: {e:?}")))
                .ok();
        }
    }

    /// The supervised session's CLI: adopted when it runs, else its conversation resumed.
    async fn ensure(&mut self, id: &str) -> Result<(), AppError> {
        if !self.supervised.contains_key(id) || self.problem.is_some() {
            // Ended meanwhile, or waiting for the reader to restart the helper.
            return Ok(());
        }
        // Pair and Quiet: left down, never counted as a crash.
        if self.shared.pauses_ai() && !self.live.contains_key(id) {
            return Ok(());
        }
        let result = if self.live.contains_key(id) {
            Ok(())
        } else {
            self.respawn(id).await
        };
        if result.is_ok()
            && let Some(s) = self.supervised.get_mut(id)
        {
            s.spawned = true;
        }
        result
    }

    /// A session's supervisor ended. Given up (a crash): the session is left `crashing`. Stopped by `end`, it is no
    /// longer supervised and nothing is left to do.
    async fn down(&mut self, id: String, n: u64, reason: Reason) {
        if self.supervised.get(&id).is_none_or(|s| s.n != n) {
            // Ended by `end`, or an older supervisor of a session resumed since.
            return;
        }
        self.supervised.remove(&id);
        if reason.is_crash() {
            eprintln!("anvil: session {id} keeps exiting ({reason}): left crashing");
            if let Err(e) = self.set_state(&id, "crashing").await {
                eprintln!("anvil: marking session {id} crashing failed: {e}");
            }
        }
        self.publish().await;
    }

    /// Sets a purpose session's state (a `SessionState`'s text). Leaving running
    /// clears its stall episode.
    async fn set_state(&self, id: &str, state: &str) -> Result<(), sqlx::Error> {
        if state == "running" {
            sqlx::query("UPDATE terminals SET state = ? WHERE id = ? AND purpose != ''")
                .bind(state)
                .bind(id)
                .execute(&self.shared.pool)
                .await?;
        } else {
            sqlx::query(
                // One that waited its turn had no process to end: it ends now, not when it was asked for.
                "UPDATE terminals SET ended_ms = CASE state WHEN 'waiting' THEN ? ELSE ended_ms END, state = ?, \
                 stall_since_ms = NULL, stall_retries = 0, stall_gave_up = 0, stall_retry_ms = NULL \
                 WHERE id = ? AND purpose != ''",
            )
            .bind(now_ms())
            .bind(state)
            .bind(id)
            .execute(&self.shared.pool)
            .await?;
        }
        Ok(())
    }

    async fn end(&mut self, id: &str, state: &str) -> Result<(), AppError> {
        self.set_state(id, state).await?;
        self.drop_continue(id).await?;
        if self.supervised.remove(id).is_some()
            && let Err(e) = self
                .sessions
                .terminate_child(&format!("session:{id}"))
                .await
        {
            eprintln!("anvil: stopping session {id}'s supervisor failed: {e}");
        }
        if self.live.contains_key(id) {
            self.kill(id).await?;
        }
        Ok(())
    }

    async fn rest(&mut self, id: &str) -> Result<bool, AppError> {
        let row: Option<(String, String, String)> =
            sqlx::query_as("SELECT purpose, COALESCE(state, ''), wake FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.shared.pool)
                .await?;
        let idle = row.is_some_and(|(purpose, state, wake)| {
            Purpose::parse(&purpose) == Some(Purpose::Work)
                && SessionState::parse(&state) == Some(SessionState::Running)
                && wake.is_empty()
        });
        if idle {
            self.end(id, SessionState::Awaiting.as_str()).await?;
        }
        Ok(idle)
    }

    async fn wake(&self, id: &str, line: &str) -> Result<(), AppError> {
        let row: Option<(String, String, String, String)> = sqlx::query_as(
            "SELECT purpose, COALESCE(state, ''), cwd, wake FROM terminals WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.shared.pool)
        .await?;
        let Some((purpose, state, cwd, wake)) = row else {
            return Err(AppError::Invalid("No such session.".into()));
        };
        if !matches!(
            Purpose::parse(&purpose),
            Some(Purpose::Work | Purpose::Review)
        ) {
            return Err(AppError::Invalid(
                "Only a goal's work session or review is woken.".into(),
            ));
        }
        if !SessionState::parse(&state).is_some_and(SessionState::live) {
            return Err(AppError::Precondition("That session is over.".into()));
        }
        if !Path::new(&cwd).is_dir() {
            return Err(AppError::Invalid(format!("Its folder is gone: {cwd}")));
        }
        if wake.lines().any(|l| l == line) {
            return Ok(());
        }
        let wake = if wake.is_empty() {
            line.to_owned()
        } else {
            format!("{wake}\n{line}")
        };
        self.set_wake(id, &wake).await?;
        Ok(())
    }

    async fn set_wake(&self, id: &str, wake: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE terminals SET wake = ? WHERE id = ?")
            .bind(wake)
            .bind(id)
            .execute(&self.shared.pool)
            .await?;
        Ok(())
    }

    /// Forgets a `continue` still to be typed: it was for the CLI that ends now. The lines beside it stay.
    async fn drop_continue(&self, id: &str) -> Result<(), sqlx::Error> {
        let wake: Option<String> = sqlx::query_scalar("SELECT wake FROM terminals WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.shared.pool)
            .await?;
        let wake = wake.unwrap_or_default();
        let kept: Vec<&str> = wake.lines().filter(|l| *l != CONTINUE).collect();
        if kept.len() < wake.lines().count() {
            self.set_wake(id, &kept.join("\n")).await?;
        }
        Ok(())
    }

    /// Notes what became of a line typed into `id`: whether its unsent text holds it now. True when that changed.
    fn tried(&mut self, id: &str, typed: TypeOutcome) -> bool {
        let now = now_ms();
        match typed {
            TypeOutcome::Waiting => {
                let held = self.held.entry(id.to_owned()).or_insert((now, 0));
                std::mem::replace(&mut held.1, now) == 0
            }
            TypeOutcome::Typed | TypeOutcome::Gone => self.held.remove(id).is_some(),
        }
    }

    /// Each waiting wake: a session at rest is resumed, driven as before; a running one is typed its lines once its CLI
    /// has printed and gone quiet, and only then are they forgotten. While `CLI_RUNS` work sessions of its CLI run, one at
    /// rest waits. Nothing in Pair or Quiet mode.
    async fn wake_due(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        if self.shared.pauses_ai() {
            return Ok(());
        }
        // The longest at rest first.
        let rows: Vec<(String, String, String, String, Option<i64>, String)> = sqlx::query_as(
            "SELECT id, kind, COALESCE(state, ''), cwd, ended_ms, wake FROM terminals WHERE wake != '' \
             AND queue_held = 0 ORDER BY ended_ms",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut runs: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM terminals WHERE purpose = 'work' AND state = 'running'",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        for (id, kind, state, cwd, ended, wake) in rows {
            match SessionState::parse(&state) {
                // Its CLI may still be going, from the rest a moment ago.
                Some(SessionState::Awaiting) if ended.is_none() || self.live.contains_key(&id) => {}
                Some(SessionState::Awaiting) if !Path::new(&cwd).is_dir() => {
                    eprintln!("anvil: session {id} can't be woken, its folder is gone: {cwd}");
                    self.set_wake(&id, "").await?;
                }
                Some(SessionState::Awaiting)
                    if runs.iter().filter(|k| **k == kind).count() >= CLI_RUNS => {}
                Some(SessionState::Awaiting) => match self.resume_purpose(&id, None, me).await {
                    Ok(()) => runs.push(kind),
                    Err(e) => eprintln!("anvil: waking session {id} failed: {e:?}"),
                },
                // An ordinary session has no state: it is typed its line while it runs.
                Some(SessionState::Running) | None => {
                    let quiet = self.live.get(&id).is_some_and(|a| {
                        a.last_output.is_some()
                            && now_ms() - a.last_output.max(a.last_input).unwrap_or_default()
                                >= WAKE_QUIET.as_millis() as i64
                    });
                    if !quiet {
                        continue;
                    }
                    let request = Request::TypeLine {
                        id: id.clone(),
                        line: wake.replace('\n', " "),
                    };
                    // `Waiting` (the reader's unsent text) and a helper that didn't answer: the next round tries again.
                    if let Ok(reply) = self.request(&request).await
                        && let Some(typed) = reply.typed
                    {
                        self.tried(&id, typed);
                        if typed == TypeOutcome::Typed {
                            self.set_wake(&id, "").await?;
                        }
                    }
                }
                Some(
                    SessionState::Paused
                    | SessionState::Waiting
                    | SessionState::Crashing
                    | SessionState::Cancelled
                    | SessionState::Closed,
                ) => {}
            }
        }
        Ok(())
    }

    /// Refuses a session of `kind` that fixes a check while `CLI_RUNS` of that CLI work, naming them.
    async fn fix_turn(&self, kind: &str, asked: &[String]) -> Result<(), AppError> {
        let open: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, purpose FROM terminals WHERE kind = ? AND ((purpose = 'work' AND state = 'running') \
             OR (purpose = '' AND ended_ms IS NULL)) ORDER BY started_ms",
        )
        .bind(kind)
        .fetch_all(&self.shared.pool)
        .await?;
        let work: Vec<String> = open
            .into_iter()
            .filter(|(id, purpose)| !purpose.is_empty() || asked.contains(id))
            .map(|(id, _)| id)
            .collect();
        if work.len() < CLI_RUNS {
            return Ok(());
        }
        let list = self.shared.list.borrow();
        let names: Vec<String> = work
            .iter()
            .map(|id| match list.sessions.iter().find(|s| s.id == *id) {
                Some(s) => format!("\u{201c}{}\u{201d}", session_name(s)),
                None => id.clone(),
            })
            .collect();
        Err(AppError::Precondition(format!(
            "No agent started: {CLI_RUNS} sessions of a CLI work at once, and these do now: {}. Stop one, or ask again \
             once one is done.",
            names.join(", ")
        )))
    }

    async fn agent_in(&self, folder: &str) -> Result<Option<String>, AppError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, cwd FROM terminals WHERE kind != 'shell' AND ended_ms IS NULL \
             AND purpose IN ('', 'repo', 'work') ORDER BY started_ms DESC",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        Ok(rows
            .into_iter()
            .find(|(id, cwd)| self.live.contains_key(id) && same_folder(cwd, folder))
            .map(|(id, _)| id))
    }

    /// Whether a review or plan council on `kind` and `model` may start: fewer of them run on it than Settings › Calls
    /// at once per model. Counted from the rows, so however one ends its turn is free.
    async fn turn_free(&self, kind: Kind, model: &str) -> Result<bool, sqlx::Error> {
        let run: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM terminals WHERE purpose IN ('review', 'council') AND state = 'running' \
             AND kind = ? AND model = ?",
        )
        .bind(kind.as_str())
        .bind(model)
        .fetch_one(&self.shared.pool)
        .await?;
        Ok(run < i64::from(crate::actors::model_calls(&self.shared.pool).await?))
    }

    /// Starts each waiting review and plan council whose turn has come, in the order they were asked for. One that
    /// can't start is left `crashing`. Not one the queue's Stop holds, and nothing in Pair or Quiet mode.
    async fn start_due(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        if self.shared.pauses_ai() {
            return Ok(());
        }
        let rows: Vec<WaitingRow> = sqlx::query_as(
            "SELECT id, kind, model, cwd, argv, purpose, driver FROM terminals WHERE state = 'waiting' \
             AND queue_held = 0 ORDER BY started_ms, rowid",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        for row in rows {
            let id = row.id.clone();
            let kind = Kind::parse(&row.kind)
                .ok_or_else(|| AppError::Invalid(format!("Unknown terminal kind: {}", row.kind)))?;
            if !self.turn_free(kind, &row.model).await? {
                continue;
            }
            if let Err(e) = self.start_waiting(kind, row, me).await {
                eprintln!("anvil: session {id} could not start at its turn: {e:?}");
                self.set_state(&id, SessionState::Crashing.as_str()).await?;
            }
        }
        Ok(())
    }

    /// Starts a waiting session's CLI with the command it was asked for with.
    async fn start_waiting(
        &mut self,
        kind: Kind,
        row: WaitingRow,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        let cwd = Path::new(&row.cwd);
        if !cwd.is_dir() {
            return Err(AppError::Precondition(format!(
                "Its folder is gone: {}",
                row.cwd
            )));
        }
        let argv: Vec<String> = serde_json::from_str(&row.argv)
            .map_err(|e| AppError::Invalid(format!("Its command is stored wrongly: {e}")))?;
        let purpose = Purpose::parse(&row.purpose)
            .ok_or_else(|| AppError::Invalid(format!("Unknown purpose: {}", row.purpose)))?;
        let driver = Driver::parse(&row.driver)
            .ok_or_else(|| AppError::Invalid(format!("Unknown driver: {}", row.driver)))?;
        let env = self.env(kind, purpose, driver, cwd, &row.id)?;
        let size = self.stored_size(&row.id).await.unwrap_or_default();
        self.spawn(&row.id, &argv, &row.cwd, size, env).await?;
        sqlx::query(
            "UPDATE terminals SET state = 'running', ended_ms = NULL, started_ms = ?, turn_ms = ?, \
             agent_session_id = COALESCE(NULLIF(agent_session_id, ''), id) WHERE id = ?",
        )
        .bind(now_ms())
        .bind((self.shared.clock)())
        .bind(&row.id)
        .execute(&self.shared.pool)
        .await?;
        self.supervise_one(row.id, me).await;
        Ok(())
    }

    /// Going to Pair or Quiet: every running purpose session is paused, every running ordinary agent session hung up
    /// on, each marked so Assistant mode relaunches it. Shells keep running.
    async fn quiet_pause(&mut self) -> Result<(), AppError> {
        let purpose: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM terminals WHERE purpose != '' AND state = 'running'",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        let mut ordinary = vec![];
        for id in self.live.keys() {
            let row: Option<(String, String)> =
                sqlx::query_as("SELECT kind, purpose FROM terminals WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&self.shared.pool)
                    .await?;
            if let Some((kind, p)) = row
                && p.is_empty()
                && Kind::parse(&kind).is_some_and(|k| k != Kind::Shell)
            {
                ordinary.push(id.clone());
            }
        }
        for id in purpose.iter().chain(&ordinary) {
            self.mark_paused(id, false).await?;
        }
        for id in &purpose {
            if let Err(e) = self.end(id, SessionState::Paused.as_str()).await {
                eprintln!("anvil: pausing session {id} for Quiet mode failed: {e:?}");
            }
        }
        for id in &ordinary {
            self.drop_continue(id).await?;
            if let Err(e) = self.kill(id).await {
                eprintln!("anvil: stopping session {id} for Quiet mode failed: {e:?}");
            }
        }
        Ok(())
    }

    /// Marks a running session Anvil is about to pause: reopened later, held by the queue's Stop when `queue`, and told
    /// to continue then if it is mid-turn now. The reader's own repository session is never told.
    async fn mark_paused(&self, id: &str, queue: bool) -> Result<(), sqlx::Error> {
        use crate::local::session_log;
        use anvil_core::local::transcript::LastEntry;
        let pool = &self.shared.pool;
        let (kind, purpose, conversation, file): (String, String, String, String) = sqlx::query_as(
            "SELECT kind, purpose, agent_session_id, agent_session_file FROM terminals WHERE id = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        let last = match (Purpose::parse(&purpose), Kind::parse(&kind)) {
            (Some(Purpose::Repo), _) => None,
            // It runs the reader's own setup, so its log is theirs too; pi says where.
            (Some(Purpose::Ordinary), Some(Kind::Claude)) => {
                crate::local::cli_dirs::reader_config()
                    .and_then(|config| session_log::readers_last_entry(&config, &conversation))
            }
            (Some(Purpose::Ordinary), _) => session_log::last_entry_at(Path::new(saved(&file))),
            _ => session_log::last_entry(pool, &kind, &conversation),
        };
        let working = matches!(
            last,
            Some(LastEntry::ToolRunning { .. } | LastEntry::AwaitingModel { .. })
        );
        sqlx::query(
            "UPDATE terminals SET reopen = 1, queue_held = ?, was_working = ? WHERE id = ?",
        )
        .bind(queue)
        .bind(working)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn queue_pause(&mut self, ids: &[String]) -> Result<(), AppError> {
        for id in ids {
            let row: Option<(String, String, bool)> = sqlx::query_as(
                "SELECT purpose, COALESCE(state, ''), reopen FROM terminals WHERE id = ?",
            )
            .bind(id)
            .fetch_optional(&self.shared.pool)
            .await?;
            let Some((purpose, state, reopen)) = row else {
                continue;
            };
            if !matches!(
                Purpose::parse(&purpose),
                Some(Purpose::Work | Purpose::Review | Purpose::Council)
            ) {
                continue;
            }
            match SessionState::parse(&state) {
                Some(SessionState::Running) => {
                    self.mark_paused(id, true).await?;
                    if let Err(e) = self.end(id, SessionState::Paused.as_str()).await {
                        eprintln!("anvil: pausing session {id} with its queue failed: {e:?}");
                    }
                }
                Some(SessionState::Paused) if !reopen => {}
                // One at rest stays so: a line for it waits for Start.
                Some(SessionState::Paused | SessionState::Waiting | SessionState::Awaiting) => {
                    sqlx::query("UPDATE terminals SET queue_held = 1 WHERE id = ?")
                        .bind(id)
                        .execute(&self.shared.pool)
                        .await?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Lets go of the queue's hold; the caller's `sync` reopens them.
    async fn queue_resume(&self, ids: &[String]) -> Result<(), AppError> {
        for id in ids {
            sqlx::query("UPDATE terminals SET queue_held = 0 WHERE id = ?")
                .bind(id)
                .execute(&self.shared.pool)
                .await?;
        }
        Ok(())
    }

    /// Reopens each session Anvil paused that nothing holds any more: Assistant mode is on, and the queue's Stop let go.
    /// One paused mid-turn is told to continue, before the lines that wait for it already. One still dying (its exit
    /// not yet recorded by a sync round) keeps its marks: the next round's pass reopens it. One the reader cancelled or
    /// closed meanwhile stays as it is.
    async fn reopen_due(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        if self.shared.mode() != crate::actors::Mode::Assistant {
            return Ok(());
        }
        let rows: Vec<(String, String, String, Option<i64>, bool, String)> = sqlx::query_as(
            "SELECT id, purpose, COALESCE(state, ''), ended_ms, was_working, wake FROM terminals \
             WHERE reopen = 1 AND queue_held = 0",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        for (id, purpose, state, ended, working, wake) in rows {
            let ordinary = purpose.is_empty();
            let paused = SessionState::parse(&state) == Some(SessionState::Paused);
            if (ordinary || paused) && (ended.is_none() || self.live.contains_key(&id)) {
                continue;
            }
            self.clear_marks(&id).await?;
            if !ordinary && !paused {
                continue;
            }
            if working {
                self.set_wake(&id, format!("{CONTINUE}\n{wake}").trim_end())
                    .await?;
            }
            let r = match ordinary {
                true => self.respawn(&id).await,
                false => self.resume_purpose(&id, None, me).await,
            };
            if let Err(e) = r {
                eprintln!("anvil: reopening session {id} failed: {e:?}");
            }
        }
        Ok(())
    }

    /// Anvil's pause of `id` is over, so a later one of the reader's is theirs.
    async fn clear_marks(&self, id: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE terminals SET reopen = 0, queue_held = 0, was_working = 0 WHERE id = ?",
        )
        .bind(id)
        .execute(&self.shared.pool)
        .await?;
        Ok(())
    }

    /// Resumes a paused session: supervised again, and its CLI started here so a failure reaches the reader (the
    /// worker's own `Ensure` then finds it running).
    async fn resume_purpose(
        &mut self,
        id: &str,
        driver: Option<Driver>,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        // Before `running` is set: a refused resume leaves the row as it was. Purpose sessions are all agents.
        self.shared.refuse_ai_start()?;
        // Read by the launch `ensure` makes.
        if let Some(driver) = driver {
            sqlx::query("UPDATE terminals SET driver = ? WHERE id = ?")
                .bind(driver.as_str())
                .bind(id)
                .execute(&self.shared.pool)
                .await?;
        }
        self.clear_marks(id).await?;
        // The pause spent none of a review's or council's time: its limit starts again.
        sqlx::query(
            "UPDATE terminals SET turn_ms = ? WHERE id = ? AND purpose IN ('review', 'council')",
        )
        .bind((self.shared.clock)())
        .bind(id)
        .execute(&self.shared.pool)
        .await?;
        self.set_state(id, "running").await?;
        if !self.supervised.contains_key(id) {
            self.supervise_one(id.to_owned(), me).await;
        }
        let r = self.ensure(id).await;
        self.publish().await;
        r
    }

    /// Saves what a list reports once: the sessions that ended (but `restarting`, whose row runs on) and the screens
    /// that changed. The only writer of `last_screen`: a CLI may have printed its environment, so each session's MCP
    /// token is masked.
    async fn save_screens(
        &self,
        listed: &pty::Listed,
        restarting: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let Shared { pool, cli, .. } = &*self.shared;
        for e in &listed.ended {
            if restarting == Some(e.id.as_str()) {
                continue;
            }
            sqlx::query(ENDED_ROW)
                .bind(now_ms())
                .bind(e.code)
                .bind(cli.redact(&e.id, &e.screen))
                .bind(&e.id)
                .execute(pool)
                .await?;
        }
        for l in &listed.running {
            if let Some(screen) = &l.screen {
                sqlx::query("UPDATE terminals SET last_screen = ? WHERE id = ?")
                    .bind(cli.redact(&l.id, screen))
                    .bind(&l.id)
                    .execute(pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Whether the helper was listed: `false` when a live helper's answer was slow or garbled.
    async fn sync_rows(&mut self) -> Result<bool, sqlx::Error> {
        let shared = self.shared.clone();
        let pool = &shared.pool;
        // Nothing listens on the socket file: the helper was killed (a crash, a reboot). One that left on its own, its
        // sessions over, or for the reader's Restart helper, took the file with it.
        let mut lost = false;
        // Only a helper that is gone (no socket file, or nothing listening on it) ends rows. A slow or garbled answer
        // from a live one skips this round: ending its rows would be wrong, and permanent.
        let listed = if !self.shared.socket.exists() {
            Default::default()
        } else {
            match self.request(&Request::List).await {
                Ok(pty::Reply { list: Some(l), .. }) => l,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) =>
                {
                    lost = e.kind() == std::io::ErrorKind::ConnectionRefused;
                    Default::default()
                }
                Ok(_) => return Ok(false),
                Err(e) => {
                    // Sessions keep their last state meanwhile: a Stop isn't seen until a round answers.
                    eprintln!(
                        "anvil: the terminal helper's list failed, sessions keep their last state: {e}"
                    );
                    return Ok(false);
                }
            }
        };
        self.save_screens(&listed, None).await?;
        // Rows still open that the helper does not run died with it (a crash, a reboot, an Anvil before the helper).
        let open: Vec<(String, String, String, String, i64, bool)> = sqlx::query_as(
            "SELECT id, kind, purpose, COALESCE(state, ''), started_ms, reopen FROM terminals \
             WHERE ended_ms IS NULL",
        )
        .fetch_all(pool)
        .await?;
        for (id, kind, purpose, state, started, reopen) in open {
            if !listed.running.iter().any(|l| l.id == id) {
                let ran = matches!(Kind::parse(&kind), Some(Kind::Claude | Kind::Pi))
                    && (purpose.is_empty()
                        || SessionState::parse(&state) == Some(SessionState::Running));
                // One that had only just started may be what kills the helper: its supervisor counts that as a crash.
                let settled = now_ms() - started >= CRASH_PERIOD.as_millis() as i64;
                // Marked before it is ended, so an Anvil that stops here still reopens it.
                if lost && ran && settled && !reopen {
                    self.mark_paused(&id, false).await?;
                    self.drop_continue(&id).await?;
                    self.live.remove(&id);
                    if !purpose.is_empty()
                        && let Err(e) = self.end(&id, SessionState::Paused.as_str()).await
                    {
                        eprintln!(
                            "anvil: pausing session {id}, lost with the helper, failed: {e:?}"
                        );
                    }
                }
                sqlx::query("UPDATE terminals SET ended_ms = ?, exit_code = -1 WHERE id = ?")
                    .bind(now_ms())
                    .bind(&id)
                    .execute(pool)
                    .await?;
            }
        }
        // A row that ended while its helper session runs on (ended by a migration, or a helper that answered late)
        // has no Stop left in Anvil: the session goes too, so nothing runs that the reader can't see stopped.
        let ended: Vec<String> =
            sqlx::query_scalar("SELECT id FROM terminals WHERE ended_ms IS NOT NULL")
                .fetch_all(pool)
                .await?;
        let mut running = Vec::with_capacity(listed.running.len());
        for l in listed.running {
            if ended.contains(&l.id) {
                match self.request(&Request::Kill { id: l.id.clone() }).await {
                    Ok(_) => continue,
                    // Still running: it stays listed as running, so it shows.
                    Err(e) => eprintln!("anvil: stopping ended session {} failed: {e}", l.id),
                }
            }
            running.push(l);
        }
        self.live = running.into_iter().map(|l| (l.id, l.activity)).collect();
        Ok(true)
    }

    /// Reads every row again and sends the list when it changed.
    async fn publish(&self) {
        let rows: Vec<Row> = match sqlx::query_as(
            "SELECT id, kind, cwd, prompt, agent_session_id, started_ms, ended_ms, exit_code, last_screen, \
             purpose, state, state IN ('running', 'paused', 'awaiting', 'crashing') AND (\
               purpose = 'issue' AND EXISTS (\
                 SELECT 1 FROM issues WHERE issues.session_id = terminals.id \
                 AND progress IN ('approved', 'saved', 'filed')) \
               OR purpose = 'work' AND EXISTS (\
                 SELECT 1 FROM goals g JOIN goal_stages s ON s.goal_id = g.id \
                 WHERE g.session_id = terminals.id AND g.progress = 'setup' AND s.stage = 'plan' \
                 AND s.n = (SELECT MAX(n) FROM goal_stages WHERE goal_id = g.id AND stage = 'plan') \
                 AND json_extract(s.json, '$.decision') IN ('approved', 'approved_with_feedback')) \
               OR purpose = 'work' AND EXISTS (\
                 SELECT 1 FROM goal_groups gg WHERE gg.session_id = terminals.id AND gg.state = 'running' \
                 AND gg.finished_head != '' AND gg.finishing = '' \
                 AND EXISTS (SELECT 1 FROM goal_steps st WHERE st.goal_id = gg.goal_id AND st.group_n = gg.n \
                   AND st.replaced_ms IS NULL) \
                 AND NOT EXISTS (SELECT 1 FROM goal_steps st WHERE st.goal_id = gg.goal_id \
                   AND st.group_n = gg.n AND st.done_ms IS NULL AND st.replaced_ms IS NULL))), \
             COALESCE(CASE purpose \
               WHEN 'issue' THEN (SELECT upper(substr(i.type, 1, 1)) || substr(i.type, 2) || ': ' || i.title \
                 FROM issues i WHERE i.session_id = terminals.id AND i.title <> '' \
                 ORDER BY i.created_ms DESC LIMIT 1) \
               WHEN 'work' THEN COALESCE((SELECT 'Work: ' || COALESCE(NULLIF(g.title, ''), i.title) \
                 FROM goals g LEFT JOIN issues i ON i.id = g.issue_id WHERE g.session_id = terminals.id LIMIT 1), \
                 (SELECT 'Work: ' || g.title FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                 WHERE gg.session_id = terminals.id OR gg.plan_session_id = terminals.id LIMIT 1)) \
                 WHEN 'review' THEN (SELECT 'Review: ' || g.title || ' · group ' || rs.n \
                 FROM review_sessions rs JOIN goals g ON g.id = rs.goal_id WHERE rs.session_id = terminals.id LIMIT 1) \
                 WHEN 'council' THEN (SELECT 'Plan council: ' || COALESCE(NULLIF(g.title, ''), i.title) \
                 FROM goal_stages s JOIN goals g ON g.id = s.goal_id LEFT JOIN issues i ON i.id = g.issue_id \
                 WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = terminals.id LIMIT 1) \
             END, CASE purpose WHEN 'issue' THEN 'New ' || COALESCE(NULLIF(issue_type, ''), 'issue') \
               WHEN 'work' THEN 'Goal work' WHEN 'review' THEN 'Review session' \
               WHEN 'council' THEN 'Plan council' \
               WHEN 'repo' THEN 'Repository: ' || replace(cwd, rtrim(cwd, replace(cwd, '/', '')), '') ELSE '' END) \
             , notify, \
             COALESCE((SELECT g.cwd FROM goals g WHERE g.session_id = terminals.id), \
               (SELECT g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                WHERE gg.session_id = terminals.id LIMIT 1), \
               (SELECT g.cwd FROM review_sessions rs JOIN goals g ON g.id = rs.goal_id \
                WHERE rs.session_id = terminals.id LIMIT 1), \
               (SELECT g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                WHERE gg.plan_session_id = terminals.id LIMIT 1), \
               CASE purpose WHEN 'council' THEN (SELECT g.cwd FROM goal_stages s JOIN goals g ON g.id = s.goal_id \
                WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = terminals.id LIMIT 1) END, cwd), \
             COALESCE((SELECT rs.goal_id FROM review_sessions rs WHERE rs.session_id = terminals.id LIMIT 1), \
               (SELECT gg.goal_id FROM goal_groups gg WHERE gg.session_id = terminals.id \
                ORDER BY gg.state = 'running' DESC, gg.n DESC LIMIT 1), \
               (SELECT gg.goal_id FROM goal_groups gg WHERE gg.plan_session_id = terminals.id LIMIT 1), \
               (SELECT g.id FROM goals g WHERE g.session_id = terminals.id AND terminals.purpose = 'work' LIMIT 1), \
               CASE purpose WHEN 'council' THEN (SELECT s.goal_id FROM goal_stages s \
                WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = terminals.id LIMIT 1) END, \
               '') \
             FROM terminals ORDER BY started_ms DESC",
        )
        .fetch_all(&self.shared.pool)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("anvil: reading terminal sessions failed: {e}");
                return;
            }
        };
        // Stall timestamps, waiting wakes and the group a work session builds, read beside Row (which is at sqlx's
        // 16-column tuple limit).
        // And whether a purpose session can be resumed though it isn't paused: it keeps exiting, or ended while its goal goes on.
        let beside: HashMap<String, (i64, bool, bool, i64, String)> = match sqlx::query_as::<_, (String, Option<i64>, bool, bool, i64, String)>(
            "SELECT id, stall_since_ms, COALESCE(state = 'awaiting', 0) AND wake != '', \
             COALESCE(state = 'crashing' OR purpose = 'work' AND state IN ('cancelled', 'closed') AND EXISTS (\
               SELECT 1 FROM goals g WHERE g.session_id = terminals.id AND g.progress = 'ready'), 0), \
             CASE purpose WHEN 'work' THEN COALESCE((SELECT gg.n FROM goal_groups gg \
               WHERE gg.session_id = terminals.id AND gg.state = 'running' LIMIT 1), 0) ELSE 0 END, model FROM terminals",
        )
        .fetch_all(&self.shared.pool)
        .await
        {
            Ok(r) => r
                .into_iter()
                .map(|(id, since, waking, back, group, model)| (id, (since.unwrap_or(0), waking, back, group, model)))
                .collect(),
            Err(e) => {
                eprintln!("anvil: reading terminal stalls and wakes failed: {e}");
                return;
            }
        };
        // Each group session's goal and steps, for the aside beside its terminal: its latest group's only, since one
        // session runs every group of a goal.
        let steps: Vec<GroupStepRow> = match sqlx::query_as(
                "SELECT gg.session_id, gg.goal_id, st.id, st.text, st.verify, st.done_ms, st.output, gg.finishing, \
                 COALESCE(gg.worktree, ''), gg.verifying, st.run_command, st.run_passed, st.run_output \
                 FROM goal_groups gg JOIN goal_steps st ON st.goal_id = gg.goal_id AND st.group_n = gg.n \
                 AND st.replaced_ms IS NULL \
                 WHERE gg.session_id IS NOT NULL AND (gg.state = 'running' OR NOT EXISTS (\
                   SELECT 1 FROM terminals t WHERE t.id = gg.session_id AND t.purpose = 'repo')) \
                 AND gg.n = (SELECT MAX(g2.n) FROM goal_groups g2 \
                   WHERE g2.goal_id = gg.goal_id AND g2.session_id = gg.session_id) \
                 ORDER BY CAST(substr(st.id, instr(st.id, '.') + 1) AS INTEGER)",
            )
            .fetch_all(&self.shared.pool)
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("anvil: reading group steps failed: {e}");
                    return;
                }
            };
        let now = now_ms();
        let problem = self.problem.clone().unwrap_or_default();
        let live = self.live.clone();
        // What each waiting review or plan council waits for: those that run on its CLI and model.
        let model = |id: &str| beside.get(id).map_or("", |b| b.4.as_str());
        let state = |r: &Row| r.10.as_deref().and_then(SessionState::parse);
        let waits_for: HashMap<String, String> = rows
            .iter()
            .filter(|w| state(w) == Some(SessionState::Waiting))
            .map(|w| {
                let on: Vec<String> = rows
                    .iter()
                    .filter(|r| state(r) == Some(SessionState::Running))
                    .filter(|r| r.1 == w.1 && model(&r.0) == model(&w.0))
                    .filter_map(|r| {
                        let what = match Purpose::parse(&r.9)? {
                            Purpose::Review => "a review",
                            Purpose::Council => "a plan council",
                            _ => return None,
                        };
                        let repo = Path::new(&r.14).file_name()?.to_string_lossy();
                        Some(format!("{what} in {repo}"))
                    })
                    .collect();
                let text = match on.len() {
                    0 => "its turn".to_owned(),
                    1 => format!("{} uses this model", on[0]),
                    _ => format!("{} use this model", on.join(" and ")),
                };
                (w.0.clone(), text)
            })
            .collect();
        let sessions = rows
            .into_iter()
            .map(
                |(
                    id,
                    kind,
                    cwd,
                    prompt,
                    agent,
                    started,
                    ended,
                    exit_code,
                    screen,
                    purpose,
                    state,
                    can_close,
                    title,
                    notify,
                    repo,
                    reviewed,
                )| {
                    let activity = live.get(&id);
                    let held_since_ms = self.held.get(&id).map_or(0, |h| h.0);
                    let (stall_since_ms, waking, back, group, _) =
                        beside.get(&id).cloned().unwrap_or_default();
                    let waits_for = waits_for.get(&id).cloned().unwrap_or_default();
                    // One that waits its turn has no process, so its row has an end; it hasn't ended.
                    let ended_at = ended.filter(|_| waits_for.is_empty());
                    // Ended only once recorded: an open row not listed yet (a just-restarted Anvil, a helper from
                    // another version) is still running, not resumable or dismissible.
                    let running = activity.is_some() || ended.is_none();
                    let parsed = Kind::parse(&kind).unwrap_or(Kind::Shell);
                    let folder_gone = !Path::new(&cwd).is_dir();
                    let mine = || steps.iter().filter(|st| st.0 == id);
                    let goal_id = mine().next().map(|st| st.1.clone()).unwrap_or(reviewed);
                    let finishing = mine().next().map(|st| st.7.clone()).unwrap_or_default();
                    let verifying = mine().next().map(|st| st.9.clone()).unwrap_or_default();
                    // A repository session works in its group's worktree, not in its own folder.
                    let worktree = mine()
                        .next()
                        .map(|st| st.8.clone())
                        .filter(|w| *w != cwd)
                        .unwrap_or_default();
                    let group_steps = mine()
                        .map(|st| GoalStep {
                            id: st.2.clone(),
                            text: st.3.clone(),
                            manual: st.4.is_none(),
                            verify: st.4.clone().unwrap_or_default(),
                            done_ms: st.5.unwrap_or_default(),
                            output: st.6.clone(),
                            run: super::goals::step_run(&st.10, st.11, &st.12).into(),
                            ..Default::default()
                        })
                        .collect();
                    let title = if title.is_empty() {
                        prompt_title(&prompt)
                    } else {
                        title
                    };
                    TerminalSession {
                        title,
                        stall_since_ms,
                        held_since_ms,
                        waking,
                        group: group as i32,
                        goal_id,
                        finishing,
                        verifying,
                        worktree,
                        steps: group_steps,
                        running,
                        folder_gone,
                        attention: activity.is_some_and(|a| attention(parsed, *a, now)),
                        // A purpose session is resumed with ResumeSession, never as an ordinary ended one.
                        resumable: !running
                            && (back
                                || state.is_none() && parsed != Kind::Shell && !agent.is_empty())
                            && !folder_gone,
                        last_screen: if running { String::new() } else { screen },
                        id,
                        kind,
                        cwd,
                        prompt,
                        started_at: iso(started),
                        ended_at: ended_at.map(iso).unwrap_or_default(),
                        waits_for,
                        exit_code: exit_code as i32,
                        purpose,
                        state: state.unwrap_or_default(),
                        can_close,
                        notify,
                        repo,
                        ..Default::default()
                    }
                },
            )
            .collect();
        let next = WatchTerminalsResponse {
            sessions,
            helper_problem: problem,
            ..Default::default()
        };
        self.shared.list.send_if_modified(|old| {
            let changed = *old != next;
            *old = next;
            changed
        });
    }

    /// Starts a session; a purpose session is supervised from here on. A review or plan council over the limit of its
    /// model is kept `waiting` instead, and `start_due` starts it.
    async fn start_session(
        &mut self,
        StartSession {
            kind,
            cwd,
            prompt,
            command,
            model,
            size,
            purpose,
            driver,
            issue_type,
            resume,
        }: StartSession,
        me: &Ctx<Self>,
    ) -> Result<TerminalSession, AppError> {
        let (kind, cwd, prompt, command) = (
            kind.as_str(),
            cwd.as_str(),
            prompt.as_str(),
            command.as_str(),
        );
        let kind = Kind::parse(kind)
            .ok_or_else(|| AppError::Invalid(format!("Unknown terminal kind: {kind}")))?;
        if kind != Kind::Shell {
            self.shared.refuse_ai_start()?;
        }
        if purpose != Purpose::Ordinary && kind == Kind::Shell {
            return Err(AppError::Invalid(
                "A shell cannot run a New issue, goal setup, plan, group, review or repository session.".into(),
            ));
        }
        if kind == Kind::Shell && !model.trim().is_empty() {
            return Err(AppError::Invalid("A shell runs no model.".into()));
        }
        // New issue's type sets how much its session asks; a correction comes from its goal's page, not here.
        let issue_type = match (purpose, issue_type.as_str()) {
            (Purpose::Issue, "" | "work") => "work",
            (Purpose::Issue, "bug") => "bug",
            (Purpose::Issue, "idea") => "idea",
            (Purpose::Issue, other) => {
                return Err(AppError::Invalid(format!(
                    "A New issue is a bug, work or idea, not {other:?}."
                )));
            }
            (_, "") => "",
            _ => {
                return Err(AppError::Invalid(
                    "Only a New issue session has a type.".into(),
                ));
            }
        };
        if !Path::new(cwd).is_dir() {
            return Err(AppError::Invalid(format!("Not a folder: {cwd}")));
        }
        if purpose == Purpose::Repo {
            let running: Option<String> = sqlx::query_scalar(
                // Paused counts: Pause ends its CLI (and so `ended_ms`), but Resume brings it back.
                // One per CLI: each keeps its own conversations, so a Claude Code and a pi session run side by side.
                "SELECT id FROM terminals WHERE purpose = 'repo' AND cwd = ? AND kind = ? \
                 AND state IN ('running', 'paused', 'awaiting', 'crashing')",
            )
            .bind(cwd)
            .bind(kind.as_str())
            .fetch_optional(&self.shared.pool)
            .await?;
            if let Some(id) = running {
                // This CLI's session of the repository is already running: it's the one, not a second.
                let listed = self
                    .shared
                    .list
                    .borrow()
                    .sessions
                    .iter()
                    .find(|s| s.id == id)
                    .cloned();
                return Ok(listed.unwrap_or(TerminalSession {
                    id,
                    ..Default::default()
                }));
            }
        }
        let mut id_bytes = [0u8; 16];
        getrandom::fill(&mut id_bytes).expect("the system's random source");
        let id = uuid_v4(id_bytes);
        let shell = std::env::var("SHELL").unwrap_or_default();
        let prompt = if kind == Kind::Shell {
            ""
        } else {
            prompt.trim()
        };
        // A New issue session opens on the skill, with the reader's problem as their first words. The row keeps
        // what the reader wrote.
        let first = if purpose == Purpose::Issue {
            format!(
                "Use the new-issue skill. Type: {issue_type}. The problem, in my words:\n\n{prompt}"
            )
        } else {
            prompt.to_owned()
        };
        // A conversation reopened: the CLI's own id, the session's from now on (its Resume reopens it again).
        let resume = resume.trim();
        if !resume.is_empty()
            && (!matches!(purpose, Purpose::Ordinary | Purpose::Repo | Purpose::Review)
                || !is_conversation_id(resume))
        {
            return Err(AppError::Invalid(
                "Only an ordinary, repository or review Claude Code or pi session reopens a conversation, named by \
                 its id."
                    .into(),
            ));
        }
        let built = if resume.is_empty() {
            argv(kind, command, &model, &shell, &id, &first).map_err(AppError::Invalid)?
        } else {
            resume_argv(kind, command, &model, resume, "").map_err(AppError::Invalid)?
        };
        let argv = self.with_anvil(kind, purpose, driver, Path::new(cwd), built);
        // A review or plan council takes its turn on its CLI and model, behind those that already wait for it.
        let waits = matches!(purpose, Purpose::Review | Purpose::Council)
            && (!self.turn_free(kind, model.trim()).await?
                || sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM terminals WHERE state = 'waiting' AND kind = ? AND model = ?)",
                )
                .bind(kind.as_str())
                .bind(model.trim())
                .fetch_one(&self.shared.pool)
                .await?);
        let state = match waits {
            true => SessionState::Waiting,
            false => SessionState::Running,
        };
        {
            let env = self.env(kind, purpose, driver, Path::new(cwd), &id)?;
            if !waits {
                self.spawn(&id, &argv, cwd, size, env).await?;
            }
            let sized = Some(size).filter(|&(cols, rows)| cols > 0 && rows > 0);
            let agent_session = match (kind, resume) {
                (Kind::Shell, _) => "",
                // No conversation until its CLI starts: stopped before, there is none to resume.
                (_, "") if waits => "",
                (_, "") => id.as_str(),
                (_, r) => r,
            };
            sqlx::query(
                "INSERT INTO terminals (id, kind, cwd, argv, prompt, agent_session_id, started_ms, purpose, state, \
                 issue_type, model, driver, ended_ms, cols, rows) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(kind.as_str())
            .bind(cwd)
            .bind(serde_json::to_string(&argv).expect("strings serialize"))
            .bind(prompt)
            .bind(agent_session)
            .bind(now_ms())
            .bind(purpose.as_str())
            .bind((purpose != Purpose::Ordinary).then_some(state.as_str()))
            .bind(issue_type)
            .bind(model.trim())
            .bind(driver.as_str())
            // No process yet: `sync_rows` would end an open row the helper doesn't run.
            .bind(waits.then(now_ms))
            .bind(sized.map(|(cols, _)| cols))
            .bind(sized.map(|(_, rows)| rows))
            .execute(&self.shared.pool)
            .await?;
        }
        if purpose != Purpose::Ordinary && !waits {
            self.supervise_one(id.clone(), me).await;
        }
        self.publish().await;
        let session = self
            .shared
            .list
            .borrow()
            .sessions
            .iter()
            .find(|s| s.id == id)
            .cloned();
        Ok(session.unwrap_or_default())
    }

    /// Runs `argv` in the helper as session `id`.
    async fn spawn(
        &mut self,
        id: &str,
        argv: &[String],
        cwd: &str,
        (cols, rows): (u16, u16),
        mut env: Vec<(String, String)>,
    ) -> Result<(), AppError> {
        self.helper().await?;
        // This Anvil's PATH, not the helper's: the helper outlives the Anvil that started it, and keeps that one's.
        if let Ok(path) = std::env::var("PATH") {
            env.insert(0, ("PATH".into(), path));
        }
        let reply = self
            .request(&Request::Spawn {
                id: id.to_owned(),
                argv: argv.to_vec(),
                cwd: cwd.to_owned(),
                cols,
                rows,
                env,
            })
            .await
            .map_err(|e| AppError::Precondition(format!("The terminal helper failed: {e}")))?;
        if let Some(e) = reply.error {
            return Err(AppError::Precondition(e));
        }
        self.live.insert(
            id.to_owned(),
            Activity {
                seen: now_ms(),
                ..Default::default()
            },
        );
        Ok(())
    }

    /// Reopens an ended Claude Code or pi session's conversation in a new process, in the same row.
    async fn respawn(&mut self, id: &str) -> Result<(), AppError> {
        let row: Option<RespawnRow> = sqlx::query_as(
            "SELECT kind, cwd, agent_session_id, ended_ms, purpose, model, driver, agent_session_file FROM terminals WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.shared.pool)
        .await?;
        let Some((kind, cwd, agent, ended, purpose, model, driver, file)) = row else {
            return Err(AppError::Invalid("No such session.".into()));
        };
        if ended.is_none() || self.live.contains_key(id) {
            return Err(AppError::Precondition("That session is running.".into()));
        }
        if !Path::new(&cwd).is_dir() {
            return Err(AppError::Precondition(format!("Its folder is gone: {cwd}")));
        }
        let kind = Kind::parse(&kind).unwrap_or(Kind::Shell);
        if kind != Kind::Shell {
            self.shared.refuse_ai_start()?;
        }
        let purpose = Purpose::parse(&purpose)
            .ok_or_else(|| AppError::Invalid(format!("Unknown purpose: {purpose}")))?;
        let driver = Driver::parse(&driver)
            .ok_or_else(|| AppError::Invalid(format!("Unknown driver: {driver}")))?;
        let command = command(&self.shared.pool, kind).await?;
        let argv = self.with_anvil(
            kind,
            purpose,
            driver,
            Path::new(&cwd),
            resume_argv(kind, &command, &model, &agent, saved(&file))
                .map_err(AppError::Precondition)?,
        );
        let env = self.env(kind, purpose, driver, Path::new(&cwd), id)?;
        let size = self.stored_size(id).await.unwrap_or_default();
        self.spawn(id, &argv, &cwd, size, env).await?;
        sqlx::query(
            "UPDATE terminals SET ended_ms = NULL, exit_code = 0, argv = ?, started_ms = ? WHERE id = ?",
        )
        .bind(serde_json::to_string(&argv).expect("strings serialize"))
        .bind(now_ms())
        .bind(id)
        .execute(&self.shared.pool)
        .await?;
        Ok(())
    }

    /// Hangs up on an ordinary session. A purpose session has Pause, Cancel and Close instead: Stop would only
    /// restart it.
    async fn stop(&mut self, id: &str) -> Result<(), AppError> {
        if purpose_state(&self.shared.pool, id)
            .await?
            .is_some_and(|(purpose, _)| !purpose.is_empty())
        {
            return Err(AppError::Precondition(
                "Use Pause, Cancel or Close for this session.".into(),
            ));
        }
        self.kill(id).await
    }

    /// Hangs up on a session (SIGHUP, as closing a terminal window does); its end is recorded when it goes.
    async fn kill(&mut self, id: &str) -> Result<(), AppError> {
        if !self.live.contains_key(id) {
            return Err(AppError::Precondition(
                "That session is not running.".into(),
            ));
        }
        self.request(&Request::Kill { id: id.to_owned() })
            .await
            .map_err(|e| AppError::Precondition(format!("The terminal helper failed: {e}")))?;
        Ok(())
    }

    /// Stops every ordinary session. Purpose sessions are left alone: stopped, they would only restart.
    async fn stop_all(&mut self) {
        let plain: Vec<String> = sqlx::query_scalar("SELECT id FROM terminals WHERE purpose = ''")
            .fetch_all(&self.shared.pool)
            .await
            .unwrap_or_default();
        for id in plain {
            if self.live.contains_key(&id)
                && let Err(e) = self.kill(&id).await
            {
                eprintln!("anvil: stopping session {id} failed: {e:?}");
            }
        }
    }

    /// Running goal-owned sessions whose last log entry the goal actor checks for a stall; ordinary, New issue and
    /// repository sessions are never checked, nor is one with a line still to be typed: its log is from before.
    async fn stall_candidates(&self) -> Result<Vec<StallCandidate>, AppError> {
        let rows: Vec<StallCandidateRow> = sqlx::query_as(
            "SELECT id, kind, purpose, agent_session_id, stall_since_ms, stall_retries, stall_gave_up, \
             stall_retry_ms FROM terminals WHERE state = 'running' AND ended_ms IS NULL \
             AND wake = '' AND purpose IN ('work', 'review', 'council') ORDER BY started_ms",
        )
        .fetch_all(&self.shared.pool)
        .await?;
        let mut out = vec![];
        for (id, kind, purpose, agent_session, since_ms, retries, gave_up, retry_ms) in rows {
            let (Some(kind), Some(purpose)) = (Kind::parse(&kind), Purpose::parse(&purpose)) else {
                continue;
            };
            let last_output = self.live.get(&id).and_then(|a| a.last_output);
            out.push(StallCandidate {
                id,
                kind,
                purpose,
                agent_session,
                state: StallState {
                    since_ms,
                    retries,
                    gave_up: gave_up != 0,
                    retry_ms,
                },
                last_output,
            });
        }
        Ok(out)
    }

    async fn set_stall(&self, id: &str, state: &StallState) -> Result<(), AppError> {
        let done = sqlx::query(
            "UPDATE terminals SET stall_since_ms = ?, stall_retries = ?, stall_gave_up = ?, \
             stall_retry_ms = ? WHERE id = ?",
        )
        .bind(state.since_ms)
        .bind(state.retries)
        .bind(i64::from(state.gave_up))
        .bind(state.retry_ms)
        .bind(id)
        .execute(&self.shared.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(AppError::Invalid("No such session.".into()));
        }
        Ok(())
    }

    /// Stops a running purpose session's helper pane, waits until the helper reports it ended (consuming that event so
    /// the next sync does not mark the reopened row ended), then reopens the same row/id with the CLI's resume flag.
    /// The row stays `running`, and the session stays supervised under the same id.
    async fn restart_cli(&mut self, id: &str) -> Result<(), AppError> {
        let row: Option<RestartRow> = sqlx::query_as(
            "SELECT kind, cwd, agent_session_id, purpose, model, state, driver, agent_session_file FROM terminals WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.shared.pool)
        .await?;
        let Some((kind, cwd, agent_session, purpose, model, state, driver, file)) = row else {
            return Err(AppError::Invalid("No such session.".into()));
        };
        if state.as_deref() != Some("running") {
            return Err(AppError::Precondition(
                "That session is not running.".into(),
            ));
        }
        if !Path::new(&cwd).is_dir() {
            return Err(AppError::Precondition(format!("Its folder is gone: {cwd}")));
        }
        let kind =
            Kind::parse(&kind).ok_or_else(|| AppError::Invalid("Unknown terminal kind.".into()))?;
        if kind == Kind::Shell {
            return Err(AppError::Invalid(
                "A shell session has no conversation to restart.".into(),
            ));
        }
        let purpose = Purpose::parse(&purpose)
            .ok_or_else(|| AppError::Invalid(format!("Unknown purpose: {purpose}")))?;
        self.shared.refuse_ai_start()?;
        if !self.live.contains_key(id) {
            return Err(AppError::Precondition(
                "That session is not running.".into(),
            ));
        }
        let killed = self
            .request(&Request::Kill { id: id.to_owned() })
            .await
            .map_err(|e| AppError::Precondition(format!("The terminal helper failed: {e}")))?;
        if let Some(e) = killed.error {
            return Err(AppError::Precondition(e));
        }
        // Wait until the helper has reported the old pane ended; keep any other ended events this list carries.
        let mut stopped = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            if let Ok(pty::Reply {
                list: Some(listed), ..
            }) = self.request(&Request::List).await
            {
                stopped = listed.ended.iter().any(|e| e.id == id);
                self.save_screens(&listed, Some(id)).await?;
                if stopped {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if !stopped {
            return Err(AppError::Precondition(
                "The session did not stop in time.".into(),
            ));
        }
        self.live.remove(id);
        let driver = Driver::parse(&driver)
            .ok_or_else(|| AppError::Invalid(format!("Unknown driver: {driver}")))?;
        let command = command(&self.shared.pool, kind).await?;
        let argv = self.with_anvil(
            kind,
            purpose,
            driver,
            Path::new(&cwd),
            resume_argv(kind, &command, &model, &agent_session, saved(&file))
                .map_err(AppError::Precondition)?,
        );
        let env = self.env(kind, purpose, driver, Path::new(&cwd), id)?;
        let size = self.stored_size(id).await.unwrap_or_default();
        self.spawn(id, &argv, &cwd, size, env).await?;
        sqlx::query(
            "UPDATE terminals SET argv = ?, started_ms = ?, ended_ms = NULL, exit_code = 0 WHERE id = ?",
        )
        .bind(serde_json::to_string(&argv).expect("strings serialize"))
        .bind(now_ms())
        .bind(id)
        .execute(&self.shared.pool)
        .await?;
        if let Some(s) = self.supervised.get_mut(id) {
            s.spawned = true;
        }
        Ok(())
    }

    async fn dismiss(&mut self, id: &str) -> Result<(), AppError> {
        if self.live.contains_key(id) {
            return Err(AppError::Precondition(
                "Stop the session before dismissing it.".into(),
            ));
        }
        // A live purpose session (paused, at rest) still holds its conversation.
        if purpose_state(&self.shared.pool, id)
            .await?
            .is_some_and(|(_, state)| SessionState::parse(&state).is_some_and(SessionState::live))
        {
            return Err(AppError::Precondition(
                "Cancel or Close the session before dismissing it.".into(),
            ));
        }
        sqlx::query("DELETE FROM terminals WHERE id = ? AND ended_ms IS NOT NULL")
            .bind(id)
            .execute(&self.shared.pool)
            .await?;
        self.publish().await;
        Ok(())
    }

    async fn mark_seen(&mut self, id: &str) {
        if let Some(a) = self.live.get_mut(id) {
            a.seen = now_ms();
            // Best effort: the helper only uses it to time attention, and the next list corrects it.
            self.request(&Request::Seen { id: id.to_owned() })
                .await
                .ok();
            self.publish().await;
        }
    }

    /// Stops the helper and every session in it, so the next session starts this Anvil's own. Supervised sessions
    /// see their CLI gone and are restarted in the new helper.
    async fn restart_helper(&mut self, me: &Ctx<Self>) {
        // A helper that is already gone is what this asks for.
        self.request(&Request::Shutdown).await.ok();
        self.problem = None;
        self.live.clear();
        self.sync(me).await;
        // Sessions supervised while the old helper blocked them never started: start them now.
        let waiting: Vec<String> = self
            .supervised
            .iter()
            .filter(|(_, s)| !s.spawned)
            .map(|(id, _)| id.clone())
            .collect();
        for id in waiting {
            self.ensure_or_exit(&id).await;
        }
        self.publish().await;
    }

    /// The extra environment a session gets: a purpose session's CLI directory, MCP token and id. A purpose session
    /// where the machine can't sandbox is refused (`purpose_ready`).
    fn env(
        &self,
        kind: Kind,
        purpose: Purpose,
        driver: Driver,
        cwd: &Path,
        id: &str,
    ) -> Result<Vec<(String, String)>, AppError> {
        Ok(match (kind, purpose) {
            (Kind::Shell, _) => vec![],
            (_, Purpose::Ordinary) => self.shared.cli.terminal_env(id),
            (_, Purpose::Repo) => self.shared.cli.repo_env(kind, id),
            _ => {
                self.shared
                    .cli
                    .purpose_ready(kind)
                    .map_err(AppError::Precondition)?;
                self.shared.cli.env(kind, purpose, driver, cwd, id)
            }
        })
    }

    /// A session's command gets Anvil's additions for this launch, before its own arguments: an ordinary or repository
    /// session's MCP server and settings; a purpose session (the rest is in Anvil's CLI directory) the reader's memory.
    fn with_anvil(
        &self,
        kind: Kind,
        purpose: Purpose,
        driver: Driver,
        cwd: &Path,
        mut argv: Vec<String>,
    ) -> Vec<String> {
        let added = match purpose {
            Purpose::Ordinary => self.shared.cli.terminal_args(kind),
            Purpose::Repo => self.shared.cli.repo_args(kind),
            _ => self.shared.cli.purpose_args(kind, purpose, driver, cwd),
        };
        if !argv.is_empty() {
            let at = argv
                .iter()
                .position(|a| matches!(a.as_str(), "--session-id" | "--session" | "--resume"))
                .unwrap_or(argv.len());
            argv.splice(at..at, added);
        }
        argv
    }
}

async fn purpose_state(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<(String, String)>, sqlx::Error> {
    sqlx::query_as("SELECT purpose, COALESCE(state, '') FROM terminals WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// The CLI is gone, or did not start: the session worker stops with a crash, so its supervisor restarts it.
pub struct Exited(pub String);

requests!(SessionCli, SessionCall {});
casts!(SessionCli, SessionCast { Exited });

/// A purpose session's worker under `session:<id>`. The CLI lives in the helper, so it outlives this worker: a
/// restart adopts it, and Anvil's shutdown leaves it running (it is resumed on the next start).
pub struct SessionCli {
    id: String,
}

impl GenServer for SessionCli {
    type Args = (String, Handle<TerminalsServer>);
    type Call = SessionCall;
    type Cast = SessionCast;
    type Info = ();

    async fn init((id, server): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        server
            .cast(Ensure(id.clone()))
            .map_err(|e| format!("session {id}: the terminals server is gone: {e}"))?;
        Ok(Self { id })
    }
}

impl HandleCast<Exited> for SessionCli {
    async fn handle_cast(&mut self, Exited(why): Exited, _: &Ctx<Self>) -> Flow {
        Flow::Stop(Reason::Error(format!("session {}: {why}", self.id)))
    }
}

/// One request on its own connection, answered by one line.
pub async fn request_at(socket: &Path, request: &Request) -> std::io::Result<pty::Reply> {
    let stream = tokio::time::timeout(Duration::from_secs(5), UnixStream::connect(socket))
        .await
        .map_err(std::io::Error::other)??;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_vec(request).expect("serializable");
    line.push(b'\n');
    write.write_all(&line).await?;
    let answer = tokio::time::timeout(
        Duration::from_secs(10),
        BufReader::new(read).lines().next_line(),
    )
    .await
    .map_err(std::io::Error::other)??
    .ok_or_else(|| std::io::Error::other("the helper closed the connection"))?;
    serde_json::from_str(&answer).map_err(std::io::Error::other)
}

/// Starts `anvil pty <socket>` in its own session (`setsid`), so it outlives this process and its terminal.
fn launch(socket: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(socket.with_file_name("pty.log"))?;
    let mut cmd = std::process::Command::new(helper_bin());
    cmd.arg("pty")
        .arg(socket)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log);
    // SAFETY: setsid is async-signal-safe and touches no memory of this process.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    // Reaped when it exits, so it never lingers as a zombie of this process.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// A session's name as the page shows it (`sessionName`, packages/web/src/lib/terminals.svelte.ts): its title, else its
/// CLI and folder.
pub fn session_name(s: &TerminalSession) -> String {
    if !s.title.is_empty() {
        return s.title.clone();
    }
    let cli = Kind::parse(&s.kind).map_or(s.kind.as_str(), |k| k.label());
    let folder = s.cwd.trim_end_matches('/').rsplit('/').next();
    format!("{cli} · {}", folder.unwrap_or(&s.cwd))
}

/// `GET /terminal/{id}`: a view of one session. Browsers apply no CORS to WebSockets, so any page could open one:
/// the Origin must be Anvil's own, and the token (from `GetTerminalToken`, which a foreign page cannot read) arrives
/// as the subprotocol, never in the URL.
pub async fn socket(
    terminals: Terminals,
    id: String,
    headers: HeaderMap,
    signed_in: Option<Extension<crate::access::SignedIn>>,
    ws: WebSocketUpgrade,
) -> Response {
    let text = |h| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    if crate::access::http::own_origin(&headers) != Some(true) {
        return (StatusCode::FORBIDDEN, "Wrong origin").into_response();
    }
    let token = terminals.token();
    let offered = text(header::SEC_WEBSOCKET_PROTOCOL);
    if !offered.split(',').any(|p| p.trim() == token) {
        return (StatusCode::FORBIDDEN, "Missing or wrong token").into_response();
    }
    let (input, typed) = tokio::sync::mpsc::unbounded_channel();
    let Some(output) = terminals.attach(&id, typed).await else {
        return (StatusCode::NOT_FOUND, "That session is not running").into_response();
    };
    let view = View { output, input };
    // The protocol must be echoed back or the browser drops the socket.
    ws.protocols([token.to_owned()]).on_upgrade(move |socket| {
        crate::access::http::while_signed_in(signed_in, over_socket(view, socket))
    })
}

/// What a view sends a session: keys and paste, or what it says of itself.
pub enum Input {
    Bytes(Vec<u8>),
    Control(Control),
}

/// What a view says of itself: the size it has room for, and that the reader used it (opened, tapped, clicked or typed
/// in it). Its keys don't say so: a terminal also answers programs by itself.
#[derive(serde::Deserialize, Default, Clone, Copy)]
#[serde(default)]
pub struct Control {
    pub resize: Option<(u16, u16)>,
    pub used: bool,
}

/// A view's control message, sent as text (`{"resize":[cols,rows],"used":true}`, either alone too); anything else is
/// ignored.
pub fn control(text: &str) -> Option<Input> {
    serde_json::from_str(text).ok().map(Input::Control)
}

/// What a view gets of its session, in order: a `Size`, then the screen drawn at it, then output.
#[derive(Debug)]
pub enum Output {
    Bytes(Vec<u8>),
    Size(ViewSize),
}

/// The session's size, which a view draws at whatever its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewSize {
    pub cols: u16,
    pub rows: u16,
    /// This view was used last, so the size is its own.
    pub in_charge: bool,
    /// How many of this view's inputs (`Input::Bytes`) the session's helper has taken.
    pub received: u64,
}

impl ViewSize {
    /// As the page reads it, over the WebSocket and the app's IPC alike.
    pub fn json(&self) -> String {
        serde_json::json!({
            "size": [self.cols, self.rows],
            "inCharge": self.in_charge,
            "received": self.received,
        })
        .to_string()
    }
}

/// The WebSocket's view of a session: its output, and the way to type.
struct View {
    output: tokio::sync::mpsc::Receiver<Output>,
    input: tokio::sync::mpsc::UnboundedSender<Input>,
}

impl Terminals {
    /// A view of a running session, for the browser's WebSocket or the app's IPC alike: its output as it comes (the
    /// screen first), with `typed` as its keys and size; `None` when it isn't running. The view ends when the session
    /// does (the output closes), when `typed`'s sender is dropped, or when nobody reads the output; the session goes on.
    pub async fn attach(
        &self,
        id: &str,
        typed: tokio::sync::mpsc::UnboundedReceiver<Input>,
    ) -> Option<tokio::sync::mpsc::Receiver<Output>> {
        // Just after a restart the list may not have asked the helper yet: ask once before refusing.
        if !self.running(id).await {
            self.sync().await;
        }
        if !self.running(id).await {
            return None;
        }
        let (out, output) = tokio::sync::mpsc::channel(64);
        tokio::spawn(view(
            self.shared.socket.clone(),
            self.server.clone(),
            id.to_owned(),
            out,
            typed,
        ));
        Some(output)
    }
}

/// How often a browser's view is asked for a sign of life, and how long it may give none: a phone that is locked or out
/// of reach closes nothing, and would keep the session at its size.
pub(crate) const PING_EVERY: Duration = Duration::from_secs(5);
pub(crate) const SILENT_FOR: Duration = Duration::from_secs(15);

/// The browser's side of a view: output as binary frames, keys as binary, sizes as text.
async fn over_socket(mut view: View, mut socket: WebSocket) {
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = tokio::time::Instant::now();
    loop {
        let message = tokio::select! {
            output = view.output.recv() => match output {
                Some(Output::Bytes(bytes)) => Message::Binary(bytes.into()),
                Some(Output::Size(size)) => Message::Text(size.json().into()),
                // The session ended, or the helper went away.
                // The page learns it ended from the close; a socket already gone has nobody to tell.
                None => return socket.send(Message::Close(None)).await.unwrap_or_default(),
            },
            _ = ping.tick() => {
                if heard.elapsed() > SILENT_FOR {
                    return;
                }
                Message::Ping(Default::default())
            }
            msg = socket.recv() => {
                heard = tokio::time::Instant::now();
                let input = match msg {
                    Some(Ok(Message::Binary(bytes))) => Some(Input::Bytes(bytes.to_vec())),
                    Some(Ok(Message::Text(t))) => control(&t),
                    Some(Ok(_)) => None,
                    Some(Err(_)) | None => return,
                };
                if let Some(input) = input
                    && view.input.send(input).is_err()
                {
                    return;
                }
                continue;
            }
        };
        // A browser that is gone stops taking output, which would hold this loop before its next ping.
        match tokio::time::timeout(SILENT_FOR, socket.send(message)).await {
            Ok(Ok(())) => {}
            _ => return,
        }
    }
}

/// One line of the helper's protocol.
fn line(w: &impl serde::Serialize) -> Option<Vec<u8>> {
    let mut line = serde_json::to_vec(w).ok()?;
    line.push(b'\n');
    Some(line)
}

/// Tells the server that a view is gone, however its task ends (the app aborts it).
struct Leaving {
    server: Handle<TerminalsServer>,
    id: String,
    n: u64,
}

impl Drop for Leaving {
    fn drop(&mut self) {
        // A server that is down has forgotten its views already.
        self.server
            .cast(ViewLeft(std::mem::take(&mut self.id), self.n))
            .ok();
    }
}

type HelperView = (
    tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    tokio::net::unix::OwnedWriteHalf,
);

/// The helper's own view of a session: the screen drawn at the session's size, then output.
async fn helper_view(helper: &Path, id: &str) -> Option<HelperView> {
    let (read, mut write) = UnixStream::connect(helper).await.ok()?.into_split();
    let mut lines = BufReader::new(read).lines();
    // No size: only the server resizes a session (`settle`).
    let attach = Request::Attach {
        id: id.to_owned(),
        size: None,
    };
    write.write_all(&line(&attach)?).await.ok()?;
    let accepted = lines.next_line().await.ok()??;
    let reply: pty::Reply = serde_json::from_str(&accepted).ok()?;
    reply.error.is_none().then_some((lines, write))
}

/// Ends a helper's view once it has taken every key sent to it, so none is lost or passed by a later one. What it
/// still prints is in the next view's screen.
async fn finish((mut lines, mut write): HelperView) {
    if write.shutdown().await.is_ok() {
        let rest = async { while let Ok(Some(_)) = lines.next_line().await {} };
        tokio::time::timeout(Duration::from_secs(5), rest)
            .await
            .ok();
    }
}

/// Joins a view to the helper's view of the session until either side ends. At each change of the session's size it
/// takes a new view from the helper, so its page gets the size and then the whole screen at it, never one at the
/// size of the other.
async fn view(
    helper: PathBuf,
    server: Handle<TerminalsServer>,
    id: String,
    out: tokio::sync::mpsc::Sender<Output>,
    mut typed: tokio::sync::mpsc::UnboundedReceiver<Input>,
) {
    // A page says its size first, and whether the reader opened it: the session has it before the screen is drawn.
    let first = tokio::time::timeout(Duration::from_millis(500), typed.recv())
        .await
        .ok()
        .flatten();
    let (said, mut pending) = match first {
        Some(Input::Control(said)) => (said, None),
        Some(Input::Bytes(bytes)) => (Control::default(), Some(bytes)),
        None => (Control::default(), None),
    };
    let Ok((n, mut told)) = server.send(ViewOpened(id.clone(), said)).await else {
        return;
    };
    let _leaving = Leaving {
        server: server.clone(),
        id: id.clone(),
        n,
    };
    let mut received = 0;
    let tell = async |now: Told, received: u64| match now.size {
        Some((cols, rows)) => {
            let size = ViewSize {
                cols,
                rows,
                in_charge: now.in_charge,
                received,
            };
            out.send(Output::Size(size)).await.is_ok()
        }
        None => true,
    };
    loop {
        let mut drawn = *told.borrow_and_update();
        if !tell(drawn, received).await {
            return;
        }
        let Some((mut lines, mut write)) = helper_view(&helper, &id).await else {
            return;
        };
        // Reset first, so the screen replaces what the page has.
        let mut start = b"\x1bc".to_vec();
        // What the helper has yet to take. Output is read meanwhile: the helper doesn't read while it writes, so with
        // both sockets full each would wait for the other. Nothing else is taken until it is gone, so `finish` loses none.
        let mut unsent = Vec::new();
        loop {
            let bytes = if let Some(bytes) = pending.take() {
                bytes
            } else {
                tokio::select! {
                    n = write.write(&unsent), if !unsent.is_empty() => {
                        let Ok(n) = n else { return };
                        unsent.drain(..n);
                        if unsent.is_empty() {
                            received += 1;
                            // With the size last told: a newer one comes only with the screen drawn at it.
                            if !tell(drawn, received).await {
                                return;
                            }
                        }
                        continue;
                    }
                    changed = told.changed(), if unsent.is_empty() => {
                        // The server restarted without its views: the page connects again.
                        if changed.is_err() {
                            return;
                        }
                        let now = *told.borrow();
                        if now.change != drawn.change {
                            break;
                        }
                        drawn = now;
                        if !tell(drawn, received).await {
                            return;
                        }
                        continue;
                    }
                    l = lines.next_line() => match l {
                        Ok(Some(l)) => {
                            let Some(bytes) = serde_json::from_str::<Out>(&l).ok().and_then(|o| B64.decode(o.out).ok()) else {
                                continue;
                            };
                            start.extend(bytes);
                            if out.send(Output::Bytes(std::mem::take(&mut start))).await.is_err() {
                                return;
                            }
                            continue;
                        }
                        // The session ended, or the helper went away.
                        _ => return,
                    },
                    input = typed.recv(), if unsent.is_empty() => match input {
                        Some(Input::Bytes(bytes)) => bytes,
                        Some(Input::Control(said)) => {
                            server.cast(ViewSaid(id.clone(), n, said)).ok();
                            continue;
                        }
                        None => return,
                    }
                }
            };
            let typed = In {
                input: Some(B64.encode(&bytes)),
                ..Default::default()
            };
            let Some(l) = line(&typed) else { return };
            unsent = l;
        }
        finish((lines, write)).await;
    }
}

/// Whether two paths name one folder: `/var/…` and `/private/var/…` on macOS, a trailing slash.
pub(crate) fn same_folder(a: &str, b: &str) -> bool {
    let real =
        |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| p.trim_end_matches('/').into());
    real(a) == real(b)
}
