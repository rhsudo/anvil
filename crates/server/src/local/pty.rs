//! `anvil pty`: the helper process that owns terminal sessions, so they outlive an Anvil restart.
//!
//! Anvil starts it detached on the first session. It listens on a Unix socket beside the database (mode 0600) and
//! speaks newline-delimited JSON: one request per connection (`Request`), answered by one `Reply` line, except
//! `attach`, which turns the connection into a view (`Out` lines to Anvil, `In` lines back). Each session is a `Pane`:
//! the PTY child and a screen thread that owns a libghostty-vt terminal fed with every byte the child prints. The helper
//! exits when no session is left (once Anvil has collected how they ended), on `shutdown`, or when its socket file is
//! removed (its data folder is gone). `hello` and `shutdown` must keep their shape across versions: they are how a new
//! Anvil recognises an old helper and replaces it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::{Duration, Instant};

use anvil_core::local::terminal::{Activity, Draft, TypeOutcome};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::terminal::{Options, Terminal};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, oneshot};

/// Bumped when a request or reply changes shape; part of the version a helper reports.
pub const PROTOCOL: u32 = 3;

/// What this build calls its helper version. A helper reporting another is from another Anvil.
pub fn version() -> String {
    std::env::var("ANVIL_PTY_VERSION")
        .unwrap_or_else(|_| format!("{}+p{PROTOCOL}", env!("CARGO_PKG_VERSION")))
}

/// Lines of scrollback each screen keeps.
const SCROLLBACK: usize = 10_000;

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Request {
    Hello,
    List,
    Spawn {
        id: String,
        argv: Vec<String>,
        cwd: String,
        cols: u16,
        rows: u16,
        /// Variables added to the inherited environment (a New issue session's CLI directory and MCP token). Since
        /// protocol 2; never logged.
        #[serde(default)]
        env: Vec<(String, String)>,
    },
    Kill {
        id: String,
    },
    KillAll,
    Seen {
        id: String,
    },
    /// Type a fixed notice line and press Enter; refused while the reader's prompt has unsent text.
    TypeLine {
        id: String,
        line: String,
    },
    Attach {
        id: String,
        /// The view's size: the screen takes it before the redraw, so wrapped lines and the cursor land where the view
        /// draws them (a redraw at another width puts the cursor on the wrong row).
        #[serde(default)]
        size: Option<(u16, u16)>,
    },
    Shutdown,
}

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hello: Option<Hello>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Listed>,
    /// What happened to a `typeLine` request: typed, waiting for the reader's prompt to empty, or gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<TypeOutcome>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Hello {
    pub version: String,
    pub pid: u32,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Listed {
    pub running: Vec<Live>,
    /// Sessions that ended since the last `list`; each is reported once.
    pub ended: Vec<Ended>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    pub id: String,
    pub activity: Activity,
    /// The visible screen, when it changed since the last `list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Ended {
    pub id: String,
    pub code: i64,
    pub screen: String,
}

/// A line the helper sends a view: the screen redrawn (first), then output, base64.
#[derive(Serialize, Deserialize)]
pub struct Out {
    pub out: String,
}

/// A line a view sends: keystrokes (base64) or a resize.
#[derive(Serialize, Deserialize, Default)]
pub struct In {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resize: Option<(u16, u16)>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// A view's start: the screen redrawn as VT sequences, and the bytes printed after it.
type Attached = (Vec<u8>, broadcast::Receiver<Arc<[u8]>>);

enum ScreenMsg {
    Output(Vec<u8>),
    Resize(u16, u16),
    Attach(oneshot::Sender<Attached>),
    /// The visible screen as plain text (its last `rows` lines, not the scrollback).
    Plain(oneshot::Sender<String>),
    /// The session ended: views see their output close.
    Close,
}

struct InputState {
    writer: Box<dyn Write + Send>,
    /// The reader's prompt draft, fed only by reader input from views (`In`), never by Anvil's notices.
    draft: Draft,
}

struct Pane {
    input: Arc<Mutex<InputState>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
    screen: std_mpsc::Sender<ScreenMsg>,
    activity: Arc<Mutex<Activity>>,
    /// Output arrived since the screen was last sent to Anvil.
    dirty: Arc<AtomicBool>,
}

impl Pane {
    async fn ask<T>(&self, msg: impl FnOnce(oneshot::Sender<T>) -> ScreenMsg) -> Option<T> {
        let (tx, rx) = oneshot::channel();
        self.screen.send(msg(tx)).ok()?;
        rx.await.ok()
    }

    fn write(&self, bytes: &[u8]) {
        let mut input = self.input.lock().unwrap();
        input.draft.feed(bytes);
        {
            // Noted here, before the write: a child that stops reading blocks it with `input` locked, and `list`
            // must not wait on that.
            let mut activity = self.activity.lock().unwrap();
            activity.last_input = Some(now_ms());
            activity.unsent = input.draft.unsent();
        }
        // A failed write means the child is gone; its exit is reported by the waiter.
        let _ = input
            .writer
            .write_all(bytes)
            .and_then(|()| input.writer.flush());
    }

    /// Types Anvil's notice line into the session unless the reader's prompt holds unsent text: atomically checked
    /// under the same lock as the write. The delayed Enter is written without feeding the draft either.
    fn type_line(self: &Arc<Self>, line: &str) -> TypeOutcome {
        write_notice(&self.input, &self.activity, line)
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

    fn kill(&self) {
        // SIGHUP, as closing a terminal window does.
        let _ = self.killer.lock().unwrap().kill();
    }
}

/// Writes a notice line into a session and schedules its Enter 300 ms later, unless the reader's prompt holds unsent
/// text (checked atomically under the same input lock as the write). The notice's own Enter submits the prompt, so it
/// clears the draft, while neither the line nor the Enter feeds the draft.
fn write_notice(
    input: &Arc<Mutex<InputState>>,
    activity: &Arc<Mutex<Activity>>,
    line: &str,
) -> TypeOutcome {
    {
        let mut state = input.lock().unwrap();
        if state.draft.unsent() {
            return TypeOutcome::Waiting;
        }
        activity.lock().unwrap().last_input = Some(now_ms());
        if state
            .writer
            .write_all(line.as_bytes())
            .and_then(|()| state.writer.flush())
            .is_err()
        {
            return TypeOutcome::Gone;
        }
    }
    let (input, activity) = (input.clone(), activity.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut state = input.lock().unwrap();
        activity.lock().unwrap().last_input = Some(now_ms());
        let _ = state
            .writer
            .write_all(b"\r")
            .and_then(|()| state.writer.flush());
        // The Enter submits the line, whatever the reader typed in the 300 ms window: the prompt is empty again.
        state.draft.clear();
        activity.lock().unwrap().unsent = false;
    });
    TypeOutcome::Typed
}

fn formatted(term: &Terminal, opts: FormatterOptions) -> Vec<u8> {
    Formatter::new(term, opts)
        .and_then(|mut fm| fm.format_alloc(None).map(|b| b.to_vec()))
        .unwrap_or_default()
}

/// The screen and its history as VT sequences, for a new view of the same size.
fn redraw(term: &Terminal) -> Vec<u8> {
    let vt = |cursor| {
        let opts = FormatterOptions::new()
            .with_format(Format::Vt)
            .with_modes(true)
            .with_cursor(cursor)
            .with_style(cursor);
        formatted(term, opts)
    };
    let mut out = vt(false);
    // The formatter leaves out the blank rows at the end but counts them in the cursor's row. With history above, the
    // view would then hold every line a row or more too low, and the next output would overwrite the last ones.
    let drawn = 1 + out.windows(2).filter(|w| w == b"\r\n").count();
    let blank = term.total_rows().unwrap_or(drawn).saturating_sub(drawn);
    let end = vt(true).split_off(out.len());
    out.extend(b"\x1b[0m");
    out.extend(b"\r\n".repeat(blank));
    out.extend(end);
    out
}

/// The thread that owns a session's screen (a libghostty-vt terminal is not `Send`). Every byte the child prints is
/// written to the screen, then broadcast, in one place, so an attach sees each byte exactly once: in its redraw or
/// after it.
fn screen_thread(
    cols: u16,
    rows: u16,
    msgs: std_mpsc::Receiver<ScreenMsg>,
    activity: Arc<Mutex<Activity>>,
    dirty: Arc<AtomicBool>,
) {
    let rang = Arc::new(AtomicBool::new(false));
    let mut term = match Terminal::new(Options {
        cols,
        rows,
        max_scrollback: SCROLLBACK,
    }) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("anvil pty: a terminal screen could not start: {e:?}");
            return;
        }
    };
    let bell = rang.clone();
    // shortcut: queries an app sends (device attributes, cursor position) are answered by the attached xterm.js,
    // not here, so an app that waits for an answer with no view open waits until one opens.
    let _ = term.on_bell(move |_| bell.store(true, Ordering::Relaxed));
    let (out, _) = broadcast::channel::<Arc<[u8]>>(1024);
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
                dirty.store(true, Ordering::Relaxed);
                let _ = out.send(bytes.into());
            }
            ScreenMsg::Resize(cols, rows) => {
                let _ = term.resize(cols, rows, 0, 0);
            }
            ScreenMsg::Attach(reply) => {
                let _ = reply.send((redraw(&term), out.subscribe()));
            }
            ScreenMsg::Plain(reply) => {
                let text = String::from_utf8_lossy(&formatted(
                    &term,
                    FormatterOptions::new()
                        .with_format(Format::Plain)
                        .with_trim(true)
                        .with_unwrap(true),
                ))
                .into_owned();
                // The formatter writes the whole history; Anvil keeps only what was on screen.
                let rows = term.rows().map_or(24, usize::from);
                let lines: Vec<&str> = text.lines().collect();
                let _ = reply.send(lines[lines.len().saturating_sub(rows)..].join("\n"));
            }
            ScreenMsg::Close => return,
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

#[derive(Default)]
struct State {
    panes: HashMap<String, Arc<Pane>>,
    ended: Vec<Ended>,
    /// When the last session ended, so the helper can leave once it has nothing left.
    idle_since: Option<Instant>,
    /// `Shutdown` is stopping the panes: the helper leaves when it says so, not when it sees its socket gone.
    shutting_down: bool,
}

type Shared = Arc<Mutex<State>>;

fn spawn(
    state: &Shared,
    id: String,
    argv: Vec<String>,
    cwd: &str,
    (cols, rows): (u16, u16),
    env: Vec<(String, String)>,
) -> Result<(), String> {
    if argv.is_empty() {
        return Err("Nothing to run.".into());
    }
    if state.lock().unwrap().panes.contains_key(&id) {
        return Err("That session is already running.".into());
    }
    let (cols, rows) = if cols == 0 || rows == 0 {
        (80, 24)
    } else {
        (cols, rows)
    };
    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            ..Default::default()
        })
        .map_err(|e| format!("Could not open a terminal: {e}"))?;
    let mut cmd = CommandBuilder::from_argv(argv.iter().map(Into::into).collect());
    cmd.cwd(cwd);
    // The reader's own environment (inherited from the Anvil that started this helper), so their PATH, HOME, skills and
    // MCP servers load as in their terminal. shortcut: an Anvil started outside a login shell (launchd) passes a thin
    // PATH; run the CLI through `$SHELL -l -c` then.
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("Could not start {}: {e}", argv[0]))?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;

    let activity = Arc::new(Mutex::new(Activity {
        seen: now_ms(),
        ..Default::default()
    }));
    let dirty = Arc::new(AtomicBool::new(false));
    let (screen, msgs) = std_mpsc::channel();
    let (a, d) = (activity.clone(), dirty.clone());
    std::thread::spawn(move || screen_thread(cols, rows, msgs, a, d));
    let to_screen = screen.clone();
    std::thread::spawn(move || pump(reader, to_screen));
    let pane = Arc::new(Pane {
        input: Arc::new(Mutex::new(InputState {
            writer,
            draft: Draft::default(),
        })),
        master: Mutex::new(pair.master),
        killer: Mutex::new(child.clone_killer()),
        pid: child.process_id(),
        screen,
        activity,
        dirty,
    });
    state.lock().unwrap().panes.insert(id.clone(), pane);

    let (state, rt) = (state.clone(), tokio::runtime::Handle::current());
    std::thread::spawn(move || {
        let code = child.wait().map(|s| s.exit_code() as i64).unwrap_or(-1);
        rt.block_on(ended(&state, id, code));
    });
    Ok(())
}

/// How long a hung-up CLI has to leave before it is killed.
const HANG_UP_GRACE: Duration = Duration::from_secs(3);

/// A CLI that ignores the hang-up (SIGHUP) is killed: Stop always ends it. Only while its pane is still listed, so
/// the waiter has not reaped it and the pid is still its own.
async fn kill_if_deaf(state: Shared, id: String, pane: Arc<Pane>) {
    tokio::time::sleep(HANG_UP_GRACE).await;
    let s = state.lock().unwrap();
    if let (Some(pid), Some(listed)) = (pane.pid, s.panes.get(&id))
        && Arc::ptr_eq(listed, &pane)
    {
        // SAFETY: kill(2) on our own unreaped child's pid.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
}

/// Hangs up every pane and waits out the grace, then kills each CLI still listed (one that ignores SIGHUP), so none
/// outlives the helper: a resumed session would otherwise run beside its orphan.
async fn stop_panes(state: &Shared) {
    let panes: Vec<_> = state.lock().unwrap().panes.values().cloned().collect();
    panes.iter().for_each(|p| p.kill());
    let deadline = Instant::now() + HANG_UP_GRACE;
    while Instant::now() < deadline && !state.lock().unwrap().panes.is_empty() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Read under the lock: a listed pane is not reaped yet, so its pid is still its own.
    for p in state.lock().unwrap().panes.values() {
        if let Some(pid) = p.pid {
            // SAFETY: kill(2) on our own unreaped child's pid.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
    }
}

/// The child exited: keep its last screen and code for Anvil, close its views, forget the pane.
async fn ended(state: &Shared, id: String, code: i64) {
    let Some(pane) = state.lock().unwrap().panes.remove(&id) else {
        return;
    };
    let screen = pane.ask(ScreenMsg::Plain).await.unwrap_or_default();
    let _ = pane.screen.send(ScreenMsg::Close);
    let mut s = state.lock().unwrap();
    s.ended.push(Ended { id, code, screen });
    if s.panes.is_empty() {
        s.idle_since = Some(Instant::now());
    }
}

async fn list(state: &Shared) -> Listed {
    let (panes, ended): (Vec<_>, Vec<_>) = {
        let mut s = state.lock().unwrap();
        let panes = s
            .panes
            .iter()
            .map(|(id, p)| (id.clone(), p.clone()))
            .collect();
        (panes, std::mem::take(&mut s.ended))
    };
    let mut running = vec![];
    for (id, pane) in panes {
        let screen = if pane.dirty.swap(false, Ordering::Relaxed) {
            pane.ask(ScreenMsg::Plain).await
        } else {
            None
        };
        let activity = *pane.activity.lock().unwrap();
        running.push(Live {
            id,
            activity,
            screen,
        });
    }
    Listed { running, ended }
}

async fn write_line(w: &mut (impl AsyncWriteExt + Unpin), value: &impl Serialize) -> bool {
    let mut line = serde_json::to_vec(value).expect("serializable");
    line.push(b'\n');
    w.write_all(&line).await.is_ok()
}

async fn serve(
    state: Shared,
    stream: UnixStream,
    socket: Arc<PathBuf>,
    exit: tokio::sync::mpsc::Sender<()>,
) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let Ok(Some(line)) = lines.next_line().await else {
        return;
    };
    let request: Request = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => {
            let reply = Reply {
                error: Some(format!("Unknown request: {e}")),
                ..Default::default()
            };
            write_line(&mut write, &reply).await;
            return;
        }
    };
    let pane = |id: &str| state.lock().unwrap().panes.get(id).cloned();
    let fail = |m: &str| Reply {
        error: Some(m.to_owned()),
        ..Default::default()
    };
    let reply = match request {
        Request::Hello => Reply {
            hello: Some(Hello {
                version: version(),
                pid: std::process::id(),
            }),
            ..Default::default()
        },
        Request::List => Reply {
            list: Some(list(&state).await),
            ..Default::default()
        },
        Request::Spawn {
            id,
            argv,
            cwd,
            cols,
            rows,
            env,
        } => match spawn(&state, id, argv, &cwd, (cols, rows), env) {
            Ok(()) => Reply::default(),
            Err(e) => fail(&e),
        },
        Request::Kill { id } => match pane(&id) {
            Some(p) => {
                p.kill();
                tokio::spawn(kill_if_deaf(state.clone(), id, p));
                Reply::default()
            }
            None => fail("That session is not running."),
        },
        Request::KillAll => {
            let panes: Vec<_> = state.lock().unwrap().panes.values().cloned().collect();
            panes.iter().for_each(|p| p.kill());
            Reply::default()
        }
        Request::Seen { id } => {
            if let Some(p) = pane(&id) {
                p.activity.lock().unwrap().seen = now_ms();
            }
            Reply::default()
        }
        Request::TypeLine { id, line } => match pane(&id) {
            Some(p) => Reply {
                typed: Some(p.type_line(&line)),
                ..Default::default()
            },
            None => Reply {
                typed: Some(TypeOutcome::Gone),
                ..Default::default()
            },
        },
        Request::Shutdown => {
            state.lock().unwrap().shutting_down = true;
            // Gone before the reply, so the helper Anvil starts next binds a fresh socket.
            let _ = std::fs::remove_file(&*socket);
            stop_panes(&state).await;
            write_line(&mut write, &Reply::default()).await;
            let _ = exit.send(()).await;
            return;
        }
        Request::Attach { id, size } => {
            let Some(p) = pane(&id) else {
                write_line(&mut write, &fail("That session is not running.")).await;
                return;
            };
            if let Some((cols, rows)) = size {
                p.resize(cols, rows);
            }
            if write_line(&mut write, &Reply::default()).await {
                view(p, lines, write).await;
            }
            return;
        }
    };
    write_line(&mut write, &reply).await;
}

/// One view of a session: its redraw, then output; keystrokes and resizes come back.
async fn view(
    pane: Arc<Pane>,
    mut lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    mut write: tokio::net::unix::OwnedWriteHalf,
) {
    let Some((redraw, mut output)) = pane.ask(ScreenMsg::Attach).await else {
        return;
    };
    let send = |bytes: &[u8]| Out {
        out: B64.encode(bytes),
    };
    if !write_line(&mut write, &send(&redraw)).await {
        return;
    }
    loop {
        tokio::select! {
            out = output.recv() => match out {
                Ok(bytes) => {
                    if !write_line(&mut write, &send(&bytes)).await {
                        return;
                    }
                }
                // Too slow to keep up: start over from a fresh redraw (reset first, so nothing doubles).
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let Some((redraw, rx)) = pane.ask(ScreenMsg::Attach).await else { return };
                    output = rx;
                    let mut frame = b"\x1bc".to_vec();
                    frame.extend(redraw);
                    if !write_line(&mut write, &send(&frame)).await {
                        return;
                    }
                }
                // The session ended.
                Err(broadcast::error::RecvError::Closed) => return,
            },
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    let Ok(msg) = serde_json::from_str::<In>(&line) else { continue };
                    if let Some(bytes) = msg.input.and_then(|b| B64.decode(b).ok()) {
                        pane.write(&bytes);
                    }
                    if let Some((cols, rows)) = msg.resize {
                        pane.resize(cols, rows);
                    }
                }
                _ => return,
            },
        }
    }
}

/// Binds the socket, unless a live helper already holds it (then this one leaves at once). A stale file is replaced.
async fn bind(socket: &Path) -> std::io::Result<Option<UnixListener>> {
    if UnixStream::connect(socket).await.is_ok() {
        return Ok(None);
    }
    let _ = std::fs::remove_file(socket);
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let listener = UnixListener::bind(socket)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(Some(listener))
}

/// `anvil pty <socket>`: runs until no session is left, `shutdown`, or the socket file disappears.
pub fn run(socket: PathBuf) -> std::io::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let Some(listener) = bind(&socket).await? else {
            return Ok(());
        };
        let state: Shared = Arc::new(Mutex::new(State {
            idle_since: Some(Instant::now()),
            ..Default::default()
        }));
        let (exit, mut exiting) = tokio::sync::mpsc::channel::<()>(1);
        let path = Arc::new(socket.clone());
        // Only an idle exit removes the socket: after `shutdown` or its removal, the path may be a newer helper's.
        let mut idle = false;
        let mut every = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                conn = listener.accept() => {
                    if let Ok((stream, _)) = conn {
                        tokio::spawn(serve(state.clone(), stream, path.clone(), exit.clone()));
                    }
                }
                _ = exiting.recv() => break,
                _ = every.tick() => {
                    let s = state.lock().unwrap();
                    if !socket.exists() && !s.shutting_down {
                        break;
                    }
                    // Nothing runs: leave once Anvil has collected how sessions ended, or after a minute regardless.
                    if let Some(since) = s.idle_since.filter(|_| s.panes.is_empty()) {
                        let waited = since.elapsed();
                        if (s.ended.is_empty() && waited >= Duration::from_secs(5))
                            || waited >= Duration::from_secs(60)
                        {
                            idle = true;
                            break;
                        }
                    }
                }
            }
        }
        // After `Shutdown`, its own pass has stopped them: a second would signal panes it just killed.
        if !state.lock().unwrap().shutting_down {
            stop_panes(&state).await;
        }
        if idle {
            let _ = std::fs::remove_file(&socket);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A session reopened with more than a screen of output and a blank last row: what comes next goes on that row.
    #[test]
    fn a_redraw_keeps_the_blank_rows_at_the_end() {
        let screen = || {
            Terminal::new(Options {
                cols: 20,
                rows: 5,
                max_scrollback: SCROLLBACK,
            })
            .unwrap()
        };
        let plain = |t: &Terminal| {
            let opts = FormatterOptions::new().with_format(Format::Plain);
            String::from_utf8(formatted(t, opts)).unwrap()
        };
        let long: String = (1..=9).map(|n| format!("line {n}\r\n")).collect();
        for (end, output) in [
            ("one blank row", long.clone()),
            ("three, and a colour", format!("{long}\r\n\r\n\x1b[41m")),
            ("no blank row", format!("{long}prompt")),
            ("less than a screen", "line 1\r\n".to_owned()),
            ("nothing yet", String::new()),
        ] {
            let (mut session, mut view) = (screen(), screen());
            session.vt_write(output.as_bytes());
            view.vt_write(&redraw(&session));
            for t in [&mut session, &mut view] {
                t.vt_write(b"next");
            }
            assert_eq!(plain(&view), plain(&session), "{end}");
            assert_eq!(
                view.cursor_y().unwrap(),
                session.cursor_y().unwrap(),
                "{end}"
            );
        }
    }

    type NoticeInput = (
        Arc<Mutex<InputState>>,
        Arc<Mutex<Activity>>,
        Arc<Mutex<Vec<u8>>>,
    );

    fn notice_input() -> NoticeInput {
        let written = Arc::new(Mutex::new(Vec::new()));
        let input = Arc::new(Mutex::new(InputState {
            writer: Box::new(SharedWriter(written.clone())),
            draft: Draft::default(),
        }));
        (input, Arc::new(Mutex::new(Activity::default())), written)
    }

    #[tokio::test]
    async fn a_notice_waits_while_the_draft_is_unsent() {
        let (input, activity, written) = notice_input();
        input.lock().unwrap().draft.feed(b"reader");
        assert_eq!(
            write_notice(&input, &activity, "notice"),
            TypeOutcome::Waiting
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(written.lock().unwrap().is_empty(), "nothing was written");
    }

    #[tokio::test]
    async fn a_notice_waits_on_text_a_key_recalled() {
        let (input, activity, written) = notice_input();
        // Up: the CLI puts the last message back in its prompt.
        input.lock().unwrap().draft.feed(b"\x1b[A");
        assert_eq!(
            write_notice(&input, &activity, "notice"),
            TypeOutcome::Waiting
        );
        assert!(written.lock().unwrap().is_empty(), "nothing was written");
    }

    #[tokio::test]
    async fn a_notices_enter_clears_the_draft_after_reader_input_during_the_delay() {
        let (input, activity, written) = notice_input();
        assert_eq!(
            write_notice(&input, &activity, "notice"),
            TypeOutcome::Typed
        );
        // The reader types during the 300 ms before the notice's Enter.
        {
            let mut state = input.lock().unwrap();
            state.draft.feed(b"x");
            state.writer.write_all(b"x").unwrap();
        }
        assert!(input.lock().unwrap().draft.unsent());
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(&*written.lock().unwrap(), b"noticex\r");
        assert!(
            !input.lock().unwrap().draft.unsent(),
            "the notice's Enter submits the line, so the prompt is empty again"
        );
    }
}
