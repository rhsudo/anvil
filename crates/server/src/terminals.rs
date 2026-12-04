//! Agent terminals: Claude Code, pi or a shell in a real PTY, run as the reader in a worktree.
//!
//! Each running session is a `Pane`: the PTY child, and a screen thread that owns a libghostty-vt terminal fed with
//! every byte the child prints. A browser view attaches over the WebSocket (`socket`), gets the screen redrawn as VT
//! sequences, then the live bytes. Sessions are rows in `terminals`; the list goes to pages on a watch channel.
//! shortcut: panes live inside Anvil, so a restart ends them; the `anvil pty` helper (PR B) keeps them alive.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::Duration;

use anvil_core::terminal::{Activity, Kind, argv, attention, uuid_v4};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use sqlx::SqlitePool;
use tokio::sync::{broadcast, oneshot, watch};

use crate::actors::AppError;
use crate::proto::anvil::v1::TerminalSession;

/// Lines of scrollback each screen keeps.
const SCROLLBACK: usize = 10_000;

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

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the system's random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A view's start: the screen redrawn as VT sequences, and the bytes printed after it.
type Attached = (Vec<u8>, broadcast::Receiver<Arc<[u8]>>);

/// A session row: id, kind, cwd, prompt, started, ended, exit code.
type Row = (String, String, String, String, i64, Option<i64>, i64);

enum ScreenMsg {
    Output(Vec<u8>),
    Resize(u16, u16),
    Attach(oneshot::Sender<Attached>),
    /// The visible screen as plain text (its last `rows` lines, not the scrollback).
    Plain(oneshot::Sender<String>),
    /// The session ended: views see their output close.
    Close,
}

struct Pane {
    kind: Kind,
    input: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    screen: std_mpsc::Sender<ScreenMsg>,
    activity: Arc<Mutex<Activity>>,
}

impl Pane {
    async fn attach(&self) -> Option<Attached> {
        let (tx, rx) = oneshot::channel();
        self.screen.send(ScreenMsg::Attach(tx)).ok()?;
        rx.await.ok()
    }

    fn write(&self, bytes: &[u8]) {
        self.activity.lock().unwrap().last_input = Some(now_ms());
        let mut input = self.input.lock().unwrap();
        // A failed write means the child is gone; its exit is reported by the waiter.
        let _ = input.write_all(bytes).and_then(|()| input.flush());
    }

    fn resize(&self, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        let size = PtySize {
            rows,
            cols,
            ..Default::default()
        };
        let _ = self.master.lock().unwrap().resize(size);
        let _ = self.screen.send(ScreenMsg::Resize(cols, rows));
    }
}

/// The thread that owns a session's screen (a libghostty-vt terminal is not `Send`). Every byte the child prints is
/// written to the screen, then broadcast, in one place, so an attach sees each byte exactly once: in its redraw or
/// after it.
fn screen_thread(
    cols: u16,
    rows: u16,
    msgs: std_mpsc::Receiver<ScreenMsg>,
    activity: Arc<Mutex<Activity>>,
) {
    use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
    use libghostty_vt::terminal::{Options, Terminal};

    let rang = Arc::new(AtomicBool::new(false));
    let mut term = match Terminal::new(Options {
        cols,
        rows,
        max_scrollback: SCROLLBACK,
    }) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("anvil: a terminal screen could not start: {e:?}");
            return;
        }
    };
    let bell = rang.clone();
    // shortcut: queries an app sends (device attributes, cursor position) are answered by the attached xterm.js,
    // not here, so an app that waits for an answer with no view open waits until one opens.
    let _ = term.on_bell(move |_| bell.store(true, Ordering::Relaxed));
    let (out, _) = broadcast::channel::<Arc<[u8]>>(1024);
    let format = |term: &Terminal, f: Format| -> Vec<u8> {
        let opts = FormatterOptions::new()
            .with_format(f)
            .with_trim(f == Format::Plain)
            .with_unwrap(f == Format::Plain)
            .with_modes(f == Format::Vt)
            .with_cursor(f == Format::Vt)
            .with_style(f == Format::Vt);
        Formatter::new(term, opts)
            .and_then(|mut fm| fm.format_alloc(None).map(|b| b.to_vec()))
            .unwrap_or_default()
    };
    for msg in msgs {
        match msg {
            ScreenMsg::Output(bytes) => {
                term.vt_write(&bytes);
                let now = now_ms();
                let mut a = activity.lock().unwrap();
                a.last_output = Some(now);
                if rang.swap(false, Ordering::Relaxed) {
                    a.last_bell = Some(now);
                }
                drop(a);
                let _ = out.send(bytes.into());
            }
            ScreenMsg::Resize(cols, rows) => {
                let _ = term.resize(cols, rows, 0, 0);
            }
            ScreenMsg::Attach(reply) => {
                let _ = reply.send((format(&term, Format::Vt), out.subscribe()));
            }
            ScreenMsg::Plain(reply) => {
                let text = String::from_utf8_lossy(&format(&term, Format::Plain)).into_owned();
                // The formatter writes the whole history; an ended session keeps only what was on screen.
                let rows = term.rows().map_or(24, usize::from);
                let lines: Vec<&str> = text.lines().collect();
                let _ = reply.send(lines[lines.len().saturating_sub(rows)..].join("\n"));
            }
            ScreenMsg::Close => return,
        }
    }
}

struct Inner {
    pool: SqlitePool,
    token: String,
    panes: Mutex<HashMap<String, Arc<Pane>>>,
    list: watch::Sender<Vec<TerminalSession>>,
}

/// The terminal sessions: a cheap handle.
#[derive(Clone)]
pub struct Terminals(Arc<Inner>);

impl Terminals {
    /// Rows a stopped Anvil left running are marked ended (their processes died with it), and a list ticker starts:
    /// attention after a quiet spell and a removed folder change without any event.
    /// Must run inside a Tokio runtime.
    pub fn start(pool: SqlitePool) -> Self {
        let t = Self(Arc::new(Inner {
            pool,
            token: random_hex(32),
            panes: Mutex::default(),
            list: watch::channel(vec![]).0,
        }));
        let tick = t.clone();
        tokio::spawn(async move {
            let ended = sqlx::query(
                "UPDATE terminals SET ended_ms = ?, exit_code = -1 WHERE ended_ms IS NULL",
            )
            .bind(now_ms())
            .execute(&tick.0.pool)
            .await;
            if let Err(e) = ended {
                eprintln!("anvil: closing terminal sessions a stopped Anvil left failed: {e}");
            }
            let mut every = tokio::time::interval(Duration::from_secs(2));
            loop {
                every.tick().await;
                tick.publish().await;
            }
        });
        t
    }

    /// The WebSocket's secret. Never log it.
    pub fn token(&self) -> &str {
        &self.0.token
    }

    pub fn watch(&self) -> watch::Receiver<Vec<TerminalSession>> {
        self.0.list.subscribe()
    }

    fn pane(&self, id: &str) -> Option<Arc<Pane>> {
        self.0.panes.lock().unwrap().get(id).cloned()
    }

    /// Reads every row again and sends the list when it changed.
    async fn publish(&self) {
        let rows: Vec<Row> = match sqlx::query_as(
            "SELECT id, kind, cwd, prompt, started_ms, ended_ms, exit_code FROM terminals ORDER BY started_ms DESC",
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
        let list: Vec<TerminalSession> = rows
            .into_iter()
            .map(|(id, kind, cwd, prompt, started, ended, exit_code)| {
                let pane = self.pane(&id);
                let wants = pane
                    .as_ref()
                    .is_some_and(|p| attention(p.kind, *p.activity.lock().unwrap(), now));
                TerminalSession {
                    running: pane.is_some(),
                    folder_gone: pane.is_some() && !Path::new(&cwd).is_dir(),
                    attention: wants,
                    id,
                    kind,
                    cwd,
                    prompt,
                    started_at: iso(started),
                    ended_at: ended.map(iso).unwrap_or_default(),
                    exit_code: exit_code as i32,
                    ..Default::default()
                }
            })
            .collect();
        self.0.list.send_if_modified(|old| {
            let changed = *old != list;
            *old = list;
            changed
        });
    }

    /// Starts a session in `cwd`. `command` is the Settings field for an agent CLI.
    pub async fn start_session(
        &self,
        kind: &str,
        cwd: &str,
        prompt: &str,
        command: &str,
        size: (u16, u16),
    ) -> Result<TerminalSession, AppError> {
        let kind = Kind::parse(kind)
            .ok_or_else(|| AppError::Invalid(format!("Unknown terminal kind: {kind}")))?;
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
        let argv = argv(kind, command, &shell, &id, prompt).map_err(AppError::Invalid)?;
        let (cols, rows) = match size {
            (0, _) | (_, 0) => (80, 24),
            s => s,
        };

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                ..Default::default()
            })
            .map_err(|e| AppError::Precondition(format!("Could not open a terminal: {e}")))?;
        let mut cmd = CommandBuilder::from_argv(argv.iter().map(Into::into).collect());
        cmd.cwd(cwd);
        // The reader's own environment (Anvil's), so their PATH, HOME, skills and MCP servers load as in their
        // terminal. shortcut: Anvil started outside a login shell (launchd) gives the CLI a thin PATH; run it
        // through `$SHELL -l -c` then.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| AppError::Precondition(format!("Could not start {}: {e}", argv[0])))?;
        drop(pair.slave);
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| AppError::Precondition(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| AppError::Precondition(e.to_string()))?;

        let started = now_ms();
        let agent_session = if kind == Kind::Shell { "" } else { id.as_str() };
        sqlx::query(
            "INSERT INTO terminals (id, kind, cwd, argv, prompt, agent_session_id, started_ms) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(kind.as_str())
        .bind(cwd)
        .bind(serde_json::to_string(&argv).expect("strings serialize"))
        .bind(prompt)
        .bind(agent_session)
        .bind(started)
        .execute(&self.0.pool)
        .await?;

        let activity = Arc::new(Mutex::new(Activity {
            seen: started,
            ..Default::default()
        }));
        let (screen, msgs) = std_mpsc::channel();
        let a = activity.clone();
        std::thread::spawn(move || screen_thread(cols, rows, msgs, a));
        let to_screen = screen.clone();
        std::thread::spawn(move || pump(reader, to_screen));
        let pane = Arc::new(Pane {
            kind,
            input: Mutex::new(writer),
            master: Mutex::new(pair.master),
            killer: Mutex::new(child.clone_killer()),
            screen,
            activity,
        });
        self.0
            .panes
            .lock()
            .unwrap()
            .insert(id.clone(), pane.clone());

        let (this, rt, waited) = (self.clone(), tokio::runtime::Handle::current(), id.clone());
        std::thread::spawn(move || {
            let code = child.wait().map(|s| s.exit_code() as i64).unwrap_or(-1);
            rt.block_on(this.ended(&waited, code));
        });
        self.publish().await;
        let session = self.0.list.borrow().iter().find(|s| s.id == id).cloned();
        Ok(session.unwrap_or_default())
    }

    /// The child exited: keep its last screen, forget the pane.
    async fn ended(&self, id: &str, code: i64) {
        let Some(pane) = self.0.panes.lock().unwrap().remove(id) else {
            return;
        };
        let (tx, rx) = oneshot::channel();
        let screen = match pane.screen.send(ScreenMsg::Plain(tx)) {
            Ok(()) => rx.await.unwrap_or_default(),
            Err(_) => String::new(),
        };
        let _ = pane.screen.send(ScreenMsg::Close);
        let saved = sqlx::query(
            "UPDATE terminals SET ended_ms = ?, exit_code = ?, last_screen = ? WHERE id = ?",
        )
        .bind(now_ms())
        .bind(code)
        .bind(screen)
        .bind(id)
        .execute(&self.0.pool)
        .await;
        if let Err(e) = saved {
            eprintln!("anvil: saving an ended terminal session failed: {e}");
        }
        self.publish().await;
    }

    /// Hangs up on a session (SIGHUP, as closing a terminal window does); its exit is recorded when it goes.
    pub fn stop(&self, id: &str) -> Result<(), AppError> {
        let pane = self
            .pane(id)
            .ok_or_else(|| AppError::Precondition("That session is not running.".into()))?;
        let _ = pane.killer.lock().unwrap().kill();
        Ok(())
    }

    pub fn stop_all(&self) {
        let panes: Vec<_> = self.0.panes.lock().unwrap().values().cloned().collect();
        for p in panes {
            let _ = p.killer.lock().unwrap().kill();
        }
    }

    pub async fn dismiss(&self, id: &str) -> Result<(), AppError> {
        if self.pane(id).is_some() {
            return Err(AppError::Precondition(
                "Stop the session before dismissing it.".into(),
            ));
        }
        sqlx::query("DELETE FROM terminals WHERE id = ?")
            .bind(id)
            .execute(&self.0.pool)
            .await?;
        self.publish().await;
        Ok(())
    }

    pub async fn mark_seen(&self, id: &str) {
        if let Some(p) = self.pane(id) {
            p.activity.lock().unwrap().seen = now_ms();
            self.publish().await;
        }
    }
}

/// Copies the child's output to its screen until the PTY closes.
fn pump(mut reader: Box<dyn Read + Send>, screen: std_mpsc::Sender<ScreenMsg>) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if screen.send(ScreenMsg::Output(buf[..n].to_vec())).is_err() {
                    return;
                }
            }
        }
    }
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
    let Some(pane) = terminals.pane(&id) else {
        return (StatusCode::NOT_FOUND, "That session is not running").into_response();
    };
    // The protocol must be echoed back or the browser drops the socket.
    ws.protocols([token.to_owned()])
        .on_upgrade(move |socket| view(pane, socket))
}

/// Control frames a view sends as text; input travels as binary.
#[derive(serde::Deserialize)]
struct Control {
    resize: Option<(u16, u16)>,
}

async fn view(pane: Arc<Pane>, mut socket: WebSocket) {
    let Some((redraw, mut output)) = pane.attach().await else {
        return;
    };
    if socket.send(Message::Binary(redraw.into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            out = output.recv() => match out {
                Ok(bytes) => {
                    if socket.send(Message::Binary(bytes.to_vec().into())).await.is_err() {
                        return;
                    }
                }
                // Too slow to keep up: start over from a fresh redraw (reset first, so nothing doubles).
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let Some((redraw, rx)) = pane.attach().await else { return };
                    output = rx;
                    let mut frame = b"\x1bc".to_vec();
                    frame.extend(redraw);
                    if socket.send(Message::Binary(frame.into())).await.is_err() {
                        return;
                    }
                }
                // The session ended.
                Err(broadcast::error::RecvError::Closed) => {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => pane.write(&bytes),
                Some(Ok(Message::Text(t))) => {
                    if let Ok(Control { resize: Some((cols, rows)) }) = serde_json::from_str(&t) {
                        pane.resize(cols, rows);
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return,
            },
        }
    }
}
