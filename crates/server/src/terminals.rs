//! Agent terminals: Claude Code, pi or a shell in a real PTY, run as the reader in a worktree.
//!
//! The sessions themselves live in the `anvil pty` helper (`pty.rs`), so they outlive an Anvil restart. This side
//! starts the helper on the first session, keeps the rows (`terminals`), lists them to pages on a watch channel, and
//! proxies each browser view (the WebSocket, `socket`) to the helper. Every 2 s it asks the helper what runs, saves
//! changed screens, and records sessions that ended. A helper that is gone (crashed, machine rebooted) ends its
//! sessions; Claude Code and pi ones can be resumed by their conversation id.

use crate::cli_dirs::CliDirs;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anvil_core::terminal::{Activity, Kind, argv, attention, resume_argv, uuid_v4};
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
use crate::proto::anvil::v1::{TerminalSession, WatchTerminalsResponse};
use crate::pty::{self, In, Out, Reply, Request};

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

fn helper_bin() -> PathBuf {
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
/// can close.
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
);

/// A New issue session (goals/new-issue): its CLI gets Anvil's own config directory and MCP token.
pub const ISSUE: &str = "issue";
/// A goal setup session (goals/group-sessions): Anvil's CLI directory, the goal-setup skill and its MCP tools.
pub const SETUP: &str = "setup";

/// A purpose session that exits this many times within `CRASH_WINDOW_MS` stops restarting (`crashing`).
const CRASH_EXITS: usize = 3;
const CRASH_WINDOW_MS: i64 = 10_000;

struct Inner {
    pool: SqlitePool,
    token: String,
    socket: PathBuf,
    /// Anvil's CLI directories and MCP token, for New issue sessions.
    cli: CliDirs,
    /// What runs in the helper, as its last list said (and sessions started since).
    live: Mutex<HashMap<String, Activity>>,
    /// The helper is from another Anvil: new sessions wait until the reader restarts it.
    problem: Mutex<Option<String>>,
    list: watch::Sender<WatchTerminalsResponse>,
    /// One conversation with the helper about what runs at a time: a start, a resume or a sync.
    sync: tokio::sync::Mutex<()>,
    /// When each supervised session last exited, for the crash rule.
    exits: Mutex<HashMap<String, Vec<i64>>>,
}

/// The terminal sessions: a cheap handle.
#[derive(Clone)]
pub struct Terminals(Arc<Inner>);

impl Terminals {
    /// Must run inside a Tokio runtime. A helper left running by a previous Anvil is adopted (or, from another
    /// version, reported); rows it no longer has are marked ended.
    pub fn start(pool: SqlitePool) -> Self {
        let db = pool.connect_options().get_filename().to_owned();
        let socket = socket_path(&db);
        let cli = CliDirs::open(db.parent().unwrap_or(Path::new(".")))
            .expect("Anvil's data directory must be writable");
        let t = Self(Arc::new(Inner {
            pool,
            token: random_hex(32),
            socket,
            cli,
            live: Mutex::default(),
            problem: Mutex::default(),
            list: watch::channel(WatchTerminalsResponse::default()).0,
            sync: tokio::sync::Mutex::new(()),
            exits: Mutex::default(),
        }));
        let tick = t.clone();
        tokio::spawn(async move {
            if tick.0.socket.exists() {
                let _ = tick.hello().await;
            }
            let mut every = tokio::time::interval(Duration::from_secs(2));
            loop {
                every.tick().await;
                tick.sync().await;
            }
        });
        t
    }

    /// The WebSocket's secret. Never log it.
    pub fn token(&self) -> &str {
        &self.0.token
    }

    /// Anvil's CLI directories and MCP token.
    pub fn cli(&self) -> &CliDirs {
        &self.0.cli
    }

    /// A running session with this purpose: its kind and folder. Anything else (unknown, ended, another purpose) is
    /// `None`.
    pub async fn purpose_session(&self, id: &str, purpose: &str) -> Option<(Kind, String)> {
        if !self.running(id) {
            // Right after an Anvil restart nothing is listed yet: ask the helper before refusing.
            self.sync().await;
        }
        if !self.running(id) {
            return None;
        }
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT kind, cwd FROM terminals WHERE id = ? AND purpose = ? AND ended_ms IS NULL",
        )
        .bind(id)
        .bind(purpose)
        .fetch_optional(&self.0.pool)
        .await
        .ok()?;
        row.and_then(|(kind, cwd)| Some((Kind::parse(&kind)?, cwd)))
    }

    /// The extra environment a session gets: a purpose session's CLI directory, MCP token and id.
    fn env(&self, kind: Kind, purpose: &str, id: &str) -> Vec<(String, String)> {
        if !purpose.is_empty() && kind != Kind::Shell {
            self.0.cli.env(kind, id)
        } else {
            vec![]
        }
    }

    pub fn watch(&self) -> watch::Receiver<WatchTerminalsResponse> {
        self.0.list.subscribe()
    }

    pub(crate) fn running(&self, id: &str) -> bool {
        self.0.live.lock().unwrap().contains_key(id)
    }

    async fn request(&self, request: &Request) -> std::io::Result<Reply> {
        request_at(&self.0.socket, request).await
    }

    /// Asks the helper its version; a different one blocks new sessions until the reader restarts it.
    async fn hello(&self) -> Result<(), AppError> {
        let reply = self.request(&Request::Hello).await.map_err(|e| {
            AppError::Precondition(format!("The terminal helper did not answer: {e}"))
        })?;
        let theirs = reply.hello.map(|h| h.version).unwrap_or_default();
        let ours = pty::version();
        let problem = (theirs != ours).then(|| {
            format!(
                "The terminal helper is from another Anvil ({theirs}; this is {ours}). Restart it to start sessions: its sessions stop."
            )
        });
        let refused = problem.clone().map(AppError::Precondition);
        *self.0.problem.lock().unwrap() = problem;
        refused.map_or(Ok(()), Err)
    }

    /// A helper that answers, started if none does.
    async fn helper(&self) -> Result<(), AppError> {
        if let Some(p) = self.0.problem.lock().unwrap().clone() {
            return Err(AppError::Precondition(p));
        }
        match self.hello().await {
            Ok(()) => return Ok(()),
            // Another version answered: that is the reader's call, not a reason to start a second helper.
            Err(e) if self.0.problem.lock().unwrap().is_some() => return Err(e),
            Err(_) => {}
        }
        launch(&self.0.socket).map_err(|e| {
            AppError::Precondition(format!("Could not start the terminal helper: {e}"))
        })?;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if UnixStream::connect(&self.0.socket).await.is_ok() {
                return self.hello().await;
            }
        }
        Err(AppError::Precondition(
            "The terminal helper did not start.".into(),
        ))
    }

    /// Asks the helper what runs: saves changed screens, records ended sessions, and ends rows it no longer has.
    async fn sync(&self) {
        let _one = self.0.sync.lock().await;
        let usable = self.0.problem.lock().unwrap().is_none();
        if usable && let Err(e) = self.sync_rows().await {
            eprintln!("anvil: updating terminal sessions failed: {e}");
        }
        if usable && let Err(e) = self.supervise().await {
            eprintln!("anvil: restarting terminal sessions failed: {e}");
        }
        self.publish().await;
    }

    /// Restarts each running purpose session whose CLI is gone (it exited, its helper died, Anvil restarted), in the
    /// same conversation. One that keeps exiting, restarts that fail included, is left `crashing`. Call with the sync
    /// lock held, so a session is never spawned twice.
    async fn supervise(&self) -> Result<(), sqlx::Error> {
        let gone: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM terminals WHERE purpose != '' AND state = 'running' AND ended_ms IS NOT NULL",
        )
        .fetch_all(&self.0.pool)
        .await?;
        for id in gone {
            let now = now_ms();
            let crashing = {
                let mut exits = self.0.exits.lock().unwrap();
                let times = exits.entry(id.clone()).or_default();
                times.retain(|t| now - t < CRASH_WINDOW_MS);
                times.push(now);
                times.len() >= CRASH_EXITS
            };
            if crashing {
                self.set_state(&id, "crashing").await?;
            } else if let Err(e) = self.respawn(&id).await {
                eprintln!("anvil: restarting session {id} failed: {e:?}");
            }
        }
        Ok(())
    }

    /// Sets a purpose session's state (`running`, `paused`, `crashing`, `cancelled`, `closed`).
    pub async fn set_state(&self, id: &str, state: &str) -> Result<(), sqlx::Error> {
        if state == "running" {
            self.0.exits.lock().unwrap().remove(id);
        }
        sqlx::query("UPDATE terminals SET state = ? WHERE id = ? AND purpose != ''")
            .bind(state)
            .bind(id)
            .execute(&self.0.pool)
            .await?;
        Ok(())
    }

    /// Ends a purpose session (`paused`, `cancelled`, `closed`): records the state, then hangs up if it runs. Under
    /// the sync lock, so a restart the supervisor already chose has finished (and is hung up on here), or never starts.
    pub async fn end(&self, id: &str, state: &str) -> Result<(), AppError> {
        let _one = self.0.sync.lock().await;
        self.set_state(id, state).await?;
        if self.running(id) {
            self.kill(id).await?;
        }
        Ok(())
    }

    /// A session's purpose and state: `None` when there is no such session.
    pub async fn purpose_state(&self, id: &str) -> Result<Option<(String, String)>, sqlx::Error> {
        sqlx::query_as("SELECT purpose, COALESCE(state, '') FROM terminals WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.0.pool)
            .await
    }

    async fn sync_rows(&self) -> Result<(), sqlx::Error> {
        let pool = &self.0.pool;
        // Only a helper that is gone (no socket file, or nothing listening on it) ends rows. A slow or garbled answer
        // from a live one skips this round: ending its rows would be wrong, and permanent.
        let listed = if !self.0.socket.exists() {
            Default::default()
        } else {
            match self.request(&Request::List).await {
                Ok(Reply { list: Some(l), .. }) => l,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) =>
                {
                    Default::default()
                }
                Ok(_) | Err(_) => return Ok(()),
            }
        };
        for e in &listed.ended {
            sqlx::query(
                "UPDATE terminals SET ended_ms = ?, exit_code = ?, last_screen = ? WHERE id = ? AND ended_ms IS NULL",
            )
            .bind(now_ms())
            .bind(e.code)
            .bind(&e.screen)
            .bind(&e.id)
            .execute(pool)
            .await?;
        }
        for l in &listed.running {
            if let Some(screen) = &l.screen {
                sqlx::query("UPDATE terminals SET last_screen = ? WHERE id = ?")
                    .bind(screen)
                    .bind(&l.id)
                    .execute(pool)
                    .await?;
            }
        }
        // Rows still open that the helper does not run died with it (a crash, a reboot, an Anvil before the helper).
        let open: Vec<String> =
            sqlx::query_scalar("SELECT id FROM terminals WHERE ended_ms IS NULL")
                .fetch_all(pool)
                .await?;
        for id in open {
            if !listed.running.iter().any(|l| l.id == id) {
                sqlx::query("UPDATE terminals SET ended_ms = ?, exit_code = -1 WHERE id = ?")
                    .bind(now_ms())
                    .bind(&id)
                    .execute(pool)
                    .await?;
            }
        }
        *self.0.live.lock().unwrap() = listed
            .running
            .into_iter()
            .map(|l| (l.id, l.activity))
            .collect();
        Ok(())
    }

    /// Reads every row again and sends the list when it changed.
    async fn publish(&self) {
        let rows: Vec<Row> = match sqlx::query_as(
            "SELECT id, kind, cwd, prompt, agent_session_id, started_ms, ended_ms, exit_code, last_screen, \
             purpose, state, state IN ('running', 'paused', 'crashing') AND (\
               purpose = 'issue' AND EXISTS (\
                 SELECT 1 FROM issues WHERE issues.session_id = terminals.id \
                 AND progress IN ('approved', 'saved', 'filed')) \
               OR purpose = 'setup' AND EXISTS (\
                 SELECT 1 FROM goals g JOIN goal_stages s ON s.goal_id = g.id \
                 WHERE g.session_id = terminals.id AND g.progress = 'setup' AND s.stage = 'plan' \
                 AND s.n = (SELECT MAX(n) FROM goal_stages WHERE goal_id = g.id AND stage = 'plan') \
                 AND json_extract(s.json, '$.decision') IN ('approved', 'approved_with_feedback'))) \
             FROM terminals ORDER BY started_ms DESC",
        )
        .fetch_all(&self.0.pool)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("anvil: reading terminal sessions failed: {e}");
                return;
            }
        };
        let now = now_ms();
        let problem = self.0.problem.lock().unwrap().clone().unwrap_or_default();
        let live = self.0.live.lock().unwrap().clone();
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
                )| {
                    let activity = live.get(&id);
                    // Ended only once recorded: an open row not listed yet (a just-restarted Anvil, a helper from
                    // another version) is still running, not resumable or dismissible.
                    let running = activity.is_some() || ended.is_none();
                    let parsed = Kind::parse(&kind).unwrap_or(Kind::Shell);
                    let folder_gone = !Path::new(&cwd).is_dir();
                    TerminalSession {
                        running,
                        folder_gone,
                        attention: activity.is_some_and(|a| attention(parsed, *a, now)),
                        // A purpose session is resumed by its own buttons (ResumeSession), never as an ended one.
                        resumable: !running
                            && state.is_none()
                            && parsed != Kind::Shell
                            && !agent.is_empty()
                            && !folder_gone,
                        last_screen: if running { String::new() } else { screen },
                        id,
                        kind,
                        cwd,
                        prompt,
                        started_at: iso(started),
                        ended_at: ended.map(iso).unwrap_or_default(),
                        exit_code: exit_code as i32,
                        purpose,
                        state: state.unwrap_or_default(),
                        can_close,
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
        self.0.list.send_if_modified(|old| {
            let changed = *old != next;
            *old = next;
            changed
        });
    }

    /// Starts a session in `cwd`. `command` is the Settings field for an agent CLI; `purpose` is `ISSUE`, `SETUP` or
    /// empty.
    pub async fn start_session(
        &self,
        kind: &str,
        cwd: &str,
        prompt: &str,
        command: &str,
        size: (u16, u16),
        purpose: &str,
    ) -> Result<TerminalSession, AppError> {
        let kind = Kind::parse(kind)
            .ok_or_else(|| AppError::Invalid(format!("Unknown terminal kind: {kind}")))?;
        let purpose = match purpose {
            "" => "",
            ISSUE | SETUP if kind == Kind::Shell => {
                return Err(AppError::Invalid(
                    "A shell cannot run a New issue or goal setup session.".into(),
                ));
            }
            ISSUE => ISSUE,
            SETUP => SETUP,
            other => return Err(AppError::Invalid(format!("Unknown purpose: {other}"))),
        };
        if !Path::new(cwd).is_dir() {
            return Err(AppError::Invalid(format!("Not a folder: {cwd}")));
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
        let first = if purpose == ISSUE {
            format!("Use the new-issue skill. The problem, in my words:\n\n{prompt}")
        } else {
            prompt.to_owned()
        };
        let argv = argv(kind, command, &shell, &id, &first).map_err(AppError::Invalid)?;
        {
            let _one = self.0.sync.lock().await;
            self.spawn(&id, &argv, cwd, size, self.env(kind, purpose, &id))
                .await?;
            let agent_session = if kind == Kind::Shell { "" } else { id.as_str() };
            sqlx::query(
                "INSERT INTO terminals (id, kind, cwd, argv, prompt, agent_session_id, started_ms, purpose, state) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(kind.as_str())
            .bind(cwd)
            .bind(serde_json::to_string(&argv).expect("strings serialize"))
            .bind(prompt)
            .bind(agent_session)
            .bind(now_ms())
            .bind(purpose)
            .bind((!purpose.is_empty()).then_some("running"))
            .execute(&self.0.pool)
            .await?;
        }
        self.publish().await;
        let session = self
            .0
            .list
            .borrow()
            .sessions
            .iter()
            .find(|s| s.id == id)
            .cloned();
        Ok(session.unwrap_or_default())
    }

    /// Runs `argv` in the helper as session `id`. Call with the sync lock held.
    async fn spawn(
        &self,
        id: &str,
        argv: &[String],
        cwd: &str,
        (cols, rows): (u16, u16),
        env: Vec<(String, String)>,
    ) -> Result<(), AppError> {
        self.helper().await?;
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
        self.0.live.lock().unwrap().insert(
            id.to_owned(),
            Activity {
                seen: now_ms(),
                ..Default::default()
            },
        );
        Ok(())
    }

    /// Reopens an ended Claude Code or pi session's conversation in a new process, in the same row.
    pub async fn resume(&self, id: &str) -> Result<(), AppError> {
        {
            let _one = self.0.sync.lock().await;
            self.respawn(id).await?;
        }
        self.publish().await;
        Ok(())
    }

    /// `resume` without the lock or the list: call with the sync lock held.
    async fn respawn(&self, id: &str) -> Result<(), AppError> {
        let row: Option<(String, String, String, Option<i64>, String)> = sqlx::query_as(
            "SELECT kind, cwd, agent_session_id, ended_ms, purpose FROM terminals WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.0.pool)
        .await?;
        let Some((kind, cwd, agent, ended, purpose)) = row else {
            return Err(AppError::Invalid("No such session.".into()));
        };
        if ended.is_none() || self.running(id) {
            return Err(AppError::Precondition("That session is running.".into()));
        }
        if !Path::new(&cwd).is_dir() {
            return Err(AppError::Precondition(format!("Its folder is gone: {cwd}")));
        }
        let kind = Kind::parse(&kind).unwrap_or(Kind::Shell);
        let command = self.command(kind).await?;
        let argv = resume_argv(kind, &command, &agent).map_err(AppError::Precondition)?;
        self.spawn(id, &argv, &cwd, (0, 0), self.env(kind, &purpose, id))
            .await?;
        sqlx::query(
            "UPDATE terminals SET ended_ms = NULL, exit_code = 0, argv = ?, started_ms = ? WHERE id = ?",
        )
        .bind(serde_json::to_string(&argv).expect("strings serialize"))
        .bind(now_ms())
        .bind(id)
        .execute(&self.0.pool)
        .await?;
        Ok(())
    }

    /// The Settings › Terminals command for `kind` (empty: the CLI's default).
    pub async fn command(&self, kind: Kind) -> Result<String, sqlx::Error> {
        let commands = crate::actors::terminals(&self.0.pool).await?;
        Ok(match kind {
            Kind::Claude => commands.claude_command,
            Kind::Pi => commands.pi_command,
            Kind::Shell => String::new(),
        })
    }

    /// Hangs up on an ordinary session. A purpose session has Pause, Cancel and Close instead: Stop would only
    /// restart it.
    pub async fn stop(&self, id: &str) -> Result<(), AppError> {
        if self
            .purpose_state(id)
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
    pub async fn kill(&self, id: &str) -> Result<(), AppError> {
        if !self.running(id) {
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
    pub async fn stop_all(&self) {
        let plain: Vec<String> = sqlx::query_scalar("SELECT id FROM terminals WHERE purpose = ''")
            .fetch_all(&self.0.pool)
            .await
            .unwrap_or_default();
        for id in plain {
            if self.running(&id) {
                let _ = self.kill(&id).await;
            }
        }
    }

    pub async fn dismiss(&self, id: &str) -> Result<(), AppError> {
        if self.running(id) {
            return Err(AppError::Precondition(
                "Stop the session before dismissing it.".into(),
            ));
        }
        // A paused or crashing purpose session still holds its conversation.
        if self
            .purpose_state(id)
            .await?
            .is_some_and(|(_, state)| matches!(state.as_str(), "running" | "paused" | "crashing"))
        {
            return Err(AppError::Precondition(
                "Cancel or Close the session before dismissing it.".into(),
            ));
        }
        sqlx::query("DELETE FROM terminals WHERE id = ? AND ended_ms IS NOT NULL")
            .bind(id)
            .execute(&self.0.pool)
            .await?;
        self.publish().await;
        Ok(())
    }

    pub async fn mark_seen(&self, id: &str) {
        if let Some(a) = self.0.live.lock().unwrap().get_mut(id) {
            a.seen = now_ms();
        }
        if self.running(id) {
            let _ = self.request(&Request::Seen { id: id.to_owned() }).await;
            self.publish().await;
        }
    }

    /// Stops the helper and every session in it, so the next session starts this Anvil's own.
    pub async fn restart_helper(&self) {
        let _one = self.0.sync.lock().await;
        let _ = self.request(&Request::Shutdown).await;
        *self.0.problem.lock().unwrap() = None;
        self.0.live.lock().unwrap().clear();
        if let Err(e) = self.sync_rows().await {
            eprintln!("anvil: updating terminal sessions failed: {e}");
        }
        drop(_one);
        self.publish().await;
    }
}

/// One request on its own connection, answered by one line.
pub async fn request_at(socket: &Path, request: &Request) -> std::io::Result<Reply> {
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

/// `GET /terminal/{id}`: a view of one session. Browsers apply no CORS to WebSockets, so any page could open one:
/// the Origin must be Anvil's own, and the token (from `GetTerminalToken`, which a foreign page cannot read) arrives
/// as the subprotocol, never in the URL.
pub async fn socket(
    terminals: Terminals,
    id: String,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let text = |h| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let host = text(header::HOST);
    if text(header::ORIGIN) != format!("http://{host}") {
        return (StatusCode::FORBIDDEN, "Wrong origin").into_response();
    }
    let token = terminals.token();
    let offered = text(header::SEC_WEBSOCKET_PROTOCOL);
    if !offered.split(',').any(|p| p.trim() == token) {
        return (StatusCode::FORBIDDEN, "Missing or wrong token").into_response();
    }
    // Just after a restart the list may not have asked the helper yet: ask once before refusing.
    if !terminals.running(&id) {
        terminals.sync().await;
    }
    if !terminals.running(&id) {
        return (StatusCode::NOT_FOUND, "That session is not running").into_response();
    }
    let helper = terminals.0.socket.clone();
    // The protocol must be echoed back or the browser drops the socket.
    ws.protocols([token.to_owned()])
        .on_upgrade(move |socket| view(helper, id, socket))
}

/// Control frames a view sends as text; input travels as binary.
#[derive(serde::Deserialize)]
struct Control {
    resize: Option<(u16, u16)>,
}

/// Joins a browser view to the helper's view of the session until either side closes.
async fn view(helper: PathBuf, id: String, mut socket: WebSocket) {
    let Ok(stream) = UnixStream::connect(&helper).await else {
        let _ = socket.send(Message::Close(None)).await;
        return;
    };
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let send = |w: In| {
        let mut line = serde_json::to_vec(&w).expect("serializable");
        line.push(b'\n');
        line
    };
    let mut attach = serde_json::to_vec(&Request::Attach { id }).expect("serializable");
    attach.push(b'\n');
    let accepted = match write.write_all(&attach).await {
        Ok(()) => lines.next_line().await.ok().flatten(),
        Err(_) => None,
    };
    if accepted
        .and_then(|l| serde_json::from_str::<Reply>(&l).ok())
        .is_none_or(|r| r.error.is_some())
    {
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    let Some(bytes) = serde_json::from_str::<Out>(&line).ok().and_then(|o| B64.decode(o.out).ok()) else {
                        continue;
                    };
                    if socket.send(Message::Binary(bytes.into())).await.is_err() {
                        return;
                    }
                }
                // The session ended, or the helper went away.
                _ => {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    let line = send(In { input: Some(B64.encode(&bytes)), ..Default::default() });
                    if write.write_all(&line).await.is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Text(t))) => {
                    if let Ok(Control { resize: Some(size) }) = serde_json::from_str(&t) {
                        let line = send(In { resize: Some(size), ..Default::default() });
                        if write.write_all(&line).await.is_err() {
                            return;
                        }
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[actix_rt::test]
    async fn ending_a_session_waits_for_a_restart_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        // Paused and ended, so the supervisor itself leaves it alone.
        sqlx::query(
            "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms, ended_ms, purpose, state) \
             VALUES ('x', 'claude', ?, '[]', 'x', 1, 2, 'issue', 'paused')",
        )
        .bind(dir.path().to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
        let t = Terminals::start(pool.clone());
        let state = || async {
            sqlx::query_scalar::<_, String>("SELECT state FROM terminals WHERE id = 'x'")
                .fetch_one(&pool)
                .await
                .unwrap()
        };

        // The supervisor holds the lock while it restarts what it found: Cancel waits until it is done.
        let restarting = t.0.sync.lock().await;
        let ending = tokio::spawn({
            let t = t.clone();
            async move { t.end("x", "cancelled").await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!ending.is_finished());
        assert_eq!(state().await, "paused");
        drop(restarting);
        ending.await.unwrap().unwrap();
        assert_eq!(state().await, "cancelled");
    }
}
