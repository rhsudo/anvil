//! Agent terminals (new: no donor test). Real PTYs running `sh` as a stand-in agent CLI (set through Settings, as a
//! reader would), in the real `anvil pty` helper (one per test: its socket sits beside the test's database), viewed
//! over the WebSocket the page uses.

use crate::support;

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{call, serve, stream};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

/// An agent CLI stand-in: prints the arguments it got and a marker, then prints back each line it is sent (with
/// the PTY's echo off, which would show an escape as `^[`), so colours, the bell and the alternate screen reach the
/// screen when the test types them. The line `exit` makes it exit with 0, as `/exit` does.
const FAKE: &str = r#"sh -c 'stty -echo; printf "argv:"; printf "%s|" "$@"; printf "\nready\n"; while IFS= read -r l; do [ "$l" = exit ] && exit 0; printf "%s\n" "$l"; done' fake"#;

pub(crate) type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Whether this process may open a PTY. A Claude Code session's sandbox denies `openpty` (EPERM) and has no setting
/// to allow it, so there the terminal tests skip, saying so; CI and the reader's terminal run them, and pi's sandbox
/// allows PTYs (`allowPty`). Any other failure, or EPERM in CI, fails the test: a skip there would hide a broken PTY.
pub(crate) fn may_open_pty() -> bool {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty writes two descriptors into the given ints; the null name, termios and winsize are allowed.
    let r = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if r == 0 {
        // SAFETY: both descriptors were just opened and are closed once.
        unsafe {
            libc::close(master);
            libc::close(slave);
        }
        return true;
    }
    let err = std::io::Error::last_os_error();
    assert!(
        err.raw_os_error() == Some(libc::EPERM) && std::env::var_os("CI").is_none(),
        "openpty failed: {err}"
    );
    eprintln!(
        "skipped: this sandbox denies openpty (a Claude Code session's has no setting to allow it); CI runs the terminal tests"
    );
    false
}

/// Returns from a test that opens terminals where no PTY may be opened (`may_open_pty`).
macro_rules! pty_or_skip {
    () => {
        if !may_open_pty() {
            return;
        }
    };
}

async fn setup() -> (tempfile::TempDir, String) {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    assert_eq!(status, 200);
    (dir, base)
}

async fn token(base: &str) -> String {
    let (_, r) = call(base, "TerminalService/GetTerminalToken", json!({})).await;
    r["token"].as_str().unwrap().to_owned()
}

async fn start(base: &str, cwd: &std::path::Path, prompt: &str) -> String {
    let (status, r) = call(
        base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": cwd, "prompt": prompt, "cols": 100, "rows": 30 }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    r["session"]["id"].as_str().unwrap().to_owned()
}

/// Opens a view with this Origin and offered protocol; the handshake's error when refused.
async fn open(
    base: &str,
    id: &str,
    origin: Option<&str>,
    protocol: Option<&str>,
) -> Result<Socket, tungstenite::Error> {
    let mut req = format!("{}/terminal/{id}", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    if let Some(p) = protocol {
        req.headers_mut()
            .insert("sec-websocket-protocol", p.parse().unwrap());
    }
    tokio_tungstenite::connect_async(req).await.map(|(s, _)| s)
}

pub(crate) async fn view(base: &str, id: &str) -> Socket {
    open(base, id, Some(base), Some(&token(base).await))
        .await
        .unwrap()
}

/// Reads output until it holds `want`, and returns all of it.
async fn read_until(s: &mut Socket, want: &str) -> String {
    let mut seen = String::new();
    let read = async {
        while let Some(Ok(m)) = s.next().await {
            if let Message::Binary(b) = m {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.contains(want) {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .is_err()
    {
        panic!("never saw {want:?} in {seen:?}");
    }
    seen
}

pub(crate) async fn type_in(s: &mut Socket, text: &str) {
    s.send(Message::Binary(text.as_bytes().to_vec().into()))
        .await
        .unwrap();
}

/// Waits for the session list to satisfy `ok`.
pub(crate) async fn list_until(base: &str, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let mut rx = stream(base, "TerminalService/WatchTerminals", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            let sessions = m["sessions"].as_array().cloned().unwrap_or_default();
            if ok(&sessions) {
                return sessions;
            }
        }
        panic!("the list stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the list never got there")
}

fn refused(r: Result<Socket, tungstenite::Error>) -> u16 {
    match r {
        Err(tungstenite::Error::Http(res)) => res.status().as_u16(),
        Err(e) => panic!("expected an HTTP refusal, got {e}"),
        Ok(_) => panic!("the socket opened"),
    }
}

#[tokio::test]
async fn the_socket_refuses_a_foreign_origin_and_a_missing_or_wrong_token() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let token = token(&base).await;
    assert_eq!(token.len(), 64);
    assert_eq!(
        refused(open(&base, &id, Some("http://evil.example"), Some(&token)).await),
        403
    );
    assert_eq!(refused(open(&base, &id, None, Some(&token)).await), 403);
    assert_eq!(refused(open(&base, &id, Some(&base), None).await), 403);
    assert_eq!(
        refused(open(&base, &id, Some(&base), Some("wrong")).await),
        403
    );
    // Anvil's own page, with the token, gets in.
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
}

#[tokio::test]
async fn an_agent_cli_gets_its_session_id_and_prompt_and_echoes_what_is_typed() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "fix the bug").await;
    let mut s = view(&base, &id).await;
    let out = read_until(&mut s, "ready").await;
    assert!(
        // Anvil's server for this launch, then the CLI's own arguments (terminal agents get Anvil's tools). The screen
        // wraps at 80 columns, wherever the (temporary) path puts it.
        out.replace("\r\n", "").contains(&format!(
            "argv:--mcp-config|{}|--settings|{}|--session-id|{id}|--|fix the bug|",
            dir.path().join("cli/terminal/claude-mcp.json").display(),
            dir.path()
                .join("cli/terminal/claude-repo-settings.json")
                .display()
        )),
        "{out:?}"
    );
    type_in(&mut s, "hello there\r").await;
    read_until(&mut s, "hello there").await;
}

#[tokio::test]
async fn a_new_view_redraws_the_screen_and_two_views_both_see_output() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let mut first = view(&base, &id).await;
    read_until(&mut first, "ready").await;
    type_in(&mut first, "\x1b[31mcoloured line\x1b[0m\r").await;
    read_until(&mut first, "coloured line").await;

    // A second view (a reopened tab) starts from the screen as it is, colours included.
    let mut second = view(&base, &id).await;
    let redraw = read_until(&mut second, "coloured line").await;
    assert!(redraw.contains("ready"), "{redraw:?}");
    assert!(redraw.contains("\x1b[38;5;1m"), "red survives: {redraw:?}");

    type_in(&mut second, "from two\r").await;
    read_until(&mut first, "from two").await;
    read_until(&mut second, "from two").await;

    // The alternate screen (a full-screen CLI) is redrawn as one.
    type_in(&mut first, "\x1b[?1049hFULL SCREEN\r").await;
    read_until(&mut first, "FULL SCREEN").await;
    let mut third = view(&base, &id).await;
    let redraw = read_until(&mut third, "FULL SCREEN").await;
    assert!(redraw.contains("\x1b[?1049h"), "{redraw:?}");
}

#[tokio::test]
async fn a_bell_wants_the_reader_until_they_look() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    type_in(&mut s, "ding\x07\r").await;
    read_until(&mut s, "ding").await;
    list_until(&base, |l| l[0]["attention"] == true).await;
    call(
        &base,
        "TerminalService/MarkTerminalSeen",
        json!({ "id": id }),
    )
    .await;
    list_until(&base, |l| l[0].get("attention").is_none_or(|a| a == false)).await;
}

#[tokio::test]
async fn a_removed_folder_is_marked_and_the_session_keeps_running() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let folder = dir.path().join("worktree");
    std::fs::create_dir(&folder).unwrap();
    let id = start(&base, &folder, "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    std::fs::remove_dir(&folder).unwrap();
    let l = list_until(&base, |l| l[0]["folderGone"] == true).await;
    assert_eq!(l[0]["running"], true);
    type_in(&mut s, "still here\r").await;
    read_until(&mut s, "still here").await;
}

#[tokio::test]
async fn several_sessions_run_side_by_side_and_stop_all_ends_them() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let a = start(&base, dir.path(), "").await;
    let b = start(&base, dir.path(), "").await;
    list_until(&base, |l| {
        l.len() == 2 && l.iter().all(|s| s["running"] == true)
    })
    .await;

    // Running sessions cannot be dismissed.
    let (status, _) = call(&base, "TerminalService/DismissTerminal", json!({ "id": a })).await;
    assert_ne!(status, 200);

    call(&base, "TerminalService/StopAllTerminals", json!({})).await;
    let l = list_until(&base, |l| {
        l.len() == 2
            && l.iter()
                .all(|s| s.get("running").is_none() && s["endedAt"].is_string())
    })
    .await;
    assert!(l.iter().any(|s| s["id"] == b));

    let (status, _) = call(&base, "TerminalService/DismissTerminal", json!({ "id": a })).await;
    assert_eq!(status, 200);
    list_until(&base, |l| l.len() == 1 && l[0]["id"] == b).await;
}

#[tokio::test]
async fn stop_ends_a_cli_that_ignores_the_hang_up() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let deaf = r#"sh -c 'trap "" HUP; printf "ready\n"; while :; do sleep 1; done' deaf"#;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": deaf } } }),
    )
    .await;
    assert_eq!(status, 200);
    let id = start(&base, dir.path(), "").await;
    list_until(&base, |l| l.len() == 1 && l[0]["running"] == true).await;

    let (status, r) = call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    list_until(&base, |l| l.len() == 1 && l[0]["endedAt"].is_string()).await;
}

#[tokio::test]
async fn a_pi_session_starts_on_the_picked_model_and_resume_keeps_it() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status();
    assert!(git.unwrap().success());
    let (status, r) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "shell", "cwd": dir.path(), "model": "local/fast" }),
    )
    .await;
    assert_eq!(status, 400, "a shell runs no model: {r}");
    let mut ordinary = String::new();
    for purpose in ["repo", "issue", ""] {
        let (status, r) = call(
            &base,
            "TerminalService/StartTerminal",
            json!({ "kind": "pi", "cwd": dir.path(), "purpose": purpose, "model": "local/fast", "cols": 400, "rows": 30 }),
        )
        .await;
        assert_eq!(status, 200, "{r}");
        ordinary = r["session"]["id"].as_str().unwrap().to_owned();
        let out = read_until(&mut view(&base, &ordinary).await, "ready").await;
        assert!(out.contains("--model|local/fast|"), "{purpose:?}: {out:?}");
    }
    let l = list_until(&base, |l| l.len() >= 3).await;
    assert_eq!(l.len(), 3, "the refused shell made no session");

    call(
        &base,
        "TerminalService/StopTerminal",
        json!({ "id": ordinary }),
    )
    .await;
    session_until(&base, &ordinary, |s| s["endedAt"].is_string()).await;
    let (status, r) = call(
        &base,
        "TerminalService/ResumeTerminal",
        json!({ "id": ordinary }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    session_until(&base, &ordinary, |s| s["running"] == true).await;
    let out = read_until(&mut view(&base, &ordinary).await, "ready").await;
    assert!(
        out.replace("\r\n", "").contains("--model|local/fast|"),
        "Resume keeps it: {out:?}"
    );
}

#[tokio::test]
async fn a_bad_start_is_refused() {
    let (dir, base) = setup().await;
    let (status, _) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": dir.path().join("missing") }),
    )
    .await;
    assert_eq!(status, 400);
    let (status, _) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "emacs", "cwd": dir.path() }),
    )
    .await;
    assert_eq!(status, 400);
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": "claude 'unclosed" } } }),
    )
    .await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn an_ended_session_keeps_only_its_visible_screen() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    // 100 lines on a 30-row screen: 70 scroll away.
    let lines: String = (1..=100).map(|n| format!("line {n}\r")).collect();
    type_in(&mut s, &lines).await;
    read_until(&mut s, "line 100").await;
    call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    list_until(&base, |l| l[0]["endedAt"].is_string()).await;

    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path().join("anvil.db").display()
    ))
    .await
    .unwrap();
    let screen: String = sqlx::query_scalar("SELECT last_screen FROM terminals WHERE id = ?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(screen.contains("line 100"), "{screen:?}");
    assert!(
        !screen.contains("line 50\n"),
        "the scrollback is not kept: {screen:?}"
    );
    assert!(
        screen.lines().count() <= 30,
        "{} lines",
        screen.lines().count()
    );
}

/// The stored screen is read by anything that reads the database: it never holds the session's MCP token.
#[tokio::test]
async fn a_session_that_prints_its_environment_leaves_no_token_in_its_row() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let prints = r#"sh -c 'env | grep ^ANVIL_; printf %s "$ANVIL_MCP_TOKEN" | fold -w 20; printf "\nready\n"; exec cat' fake"#;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": prints } } }),
    )
    .await;
    assert_eq!(status, 200);
    let id = start(&base, dir.path(), "").await;
    let key = std::fs::read_to_string(dir.path().join("cli/mcp-key")).unwrap();
    let token = anvil_server::local::cli_dirs::session_token(&key, &id);
    let clean = |screen: &str| {
        assert!(
            screen.contains(&format!("ANVIL_SESSION={id}")) && screen.contains("ANVIL_MCP_TOKEN="),
            "the environment was printed: {screen:?}"
        );
        for piece in [&token[..20], &token[20..40], &token[40..60]] {
            assert!(!screen.contains(piece), "the token was kept");
        }
    };
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path().join("anvil.db").display()
    ))
    .await
    .unwrap();
    let row = async || -> String {
        sqlx::query_scalar("SELECT last_screen FROM terminals WHERE id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    // While it runs, a list saves its screen (every 2 s).
    let mut running = String::new();
    for _ in 0..100 {
        running = row().await;
        if running.contains("ready") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    clean(&running);

    call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    let l = list_until(&base, |l| l[0]["endedAt"].is_string()).await;
    clean(l[0]["lastScreen"].as_str().unwrap());
    clean(&row().await);
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

async fn helper_pid(dir: &std::path::Path) -> u32 {
    let r = anvil_server::local::terminals::request_at(
        &dir.join("pty.sock"),
        &anvil_server::local::pty::Request::Hello,
    )
    .await
    .unwrap();
    r.hello.unwrap().pid
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..100 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn a_session_outlives_an_anvil_restart_and_redraws_in_the_new_one() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    type_in(&mut s, "before the restart\r").await;
    read_until(&mut s, "before the restart").await;

    // The helper's socket is the reader's alone.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(dir.path().join("pty.sock"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    // A new Anvil on the same database finds the session running in the helper and redraws it.
    let again = serve(&dir.path().join("anvil.db")).await;
    let l = list_until(&again, |l| l.len() == 1 && l[0]["running"] == true).await;
    assert_eq!(l[0]["id"], id.as_str());
    let mut s2 = view(&again, &id).await;
    read_until(&mut s2, "before the restart").await;
    type_in(&mut s2, "after the restart\r").await;
    read_until(&mut s2, "after the restart").await;
}

/// A row that ended while its helper session runs on (migration 0050 ends a verifier's row at the upgrade, and the
/// helper outlives Anvil) has no Stop left: the next Anvil stops the session, so nothing runs that shows as ended.
#[tokio::test]
async fn a_session_whose_row_ended_is_stopped_by_the_next_anvil() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    let pool =
        sqlx::SqlitePool::connect(&format!("sqlite:{}", dir.path().join("anvil.db").display()))
            .await
            .unwrap();
    sqlx::query("UPDATE terminals SET state = 'cancelled', ended_ms = 1 WHERE id = ?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();

    let again = serve(&dir.path().join("anvil.db")).await;
    let l = list_until(&again, |l| l.len() == 1 && l[0]["running"] != true).await;
    assert_eq!(l[0]["id"], id.as_str());
    for _ in 0..50 {
        let listed = anvil_server::local::terminals::request_at(
            &dir.path().join("pty.sock"),
            &anvil_server::local::pty::Request::List,
        )
        .await;
        let gone = match listed {
            Ok(r) => !r.list.is_some_and(|l| l.running.iter().any(|r| r.id == id)),
            Err(_) => true,
        };
        if gone {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the helper still runs {id}");
}

#[tokio::test]
async fn the_helper_leaves_when_no_session_is_left() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let pid = helper_pid(dir.path()).await;
    assert!(alive(pid));
    call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    list_until(&base, |l| l[0]["endedAt"].is_string()).await;
    until("the helper exits", || !alive(pid)).await;
    assert!(!dir.path().join("pty.sock").exists());

    // The next session starts a new one.
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    assert_ne!(helper_pid(dir.path()).await, pid);
}

/// ANVIL-476: a helper that dies under a running Anvil. Its agents reopen, one cut off mid-turn goes on; a shell has no
/// conversation; an agent that had only just started ends, so one that kills the helper isn't started again and again.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_helper_reopens_its_agents_while_anvil_runs() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let agent = start(&base, dir.path(), "first").await;
    let fresh = start(&base, dir.path(), "second").await;
    let issue = start_issue(&base, dir.path()).await;
    for id in [&agent, &fresh, &issue] {
        read_until(&mut view(&base, id).await, "ready").await;
    }
    let (_, r) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "shell", "cwd": dir.path() }),
    )
    .await;
    let shell = r["session"]["id"].as_str().unwrap().to_owned();
    let mut s = view(&base, &shell).await;
    type_in(&mut s, "echo died-$((40 + 2))\r").await;
    read_until(&mut s, "died-42").await;
    log_turn(&dir.path().join(ANVILS_LOGS), &issue, true);
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let ahead = chrono::Utc::now().timestamp_millis() + 60_000;
    for (id, started) in [(&agent, 1), (&issue, 1), (&fresh, ahead)] {
        sqlx::query("UPDATE terminals SET started_ms = ? WHERE id = ?")
            .bind(started)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    // The screen is saved on the next list (every 2 s) before the crash.
    tokio::time::sleep(Duration::from_millis(2500)).await;

    let pid = helper_pid(dir.path()).await;
    // SAFETY: kills the test's own helper.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    for id in [&agent, &issue] {
        until_resumed(&base, id).await;
    }
    rounds().await;
    assert!(!screen(&base, &agent).await.contains("continue"));
    assert!(screen(&base, &issue).await.contains("continue"));
    let s = session_until(&base, &fresh, |_| true).await;
    assert!(s["endedAt"].is_string() && s["resumable"] == true, "{s}");
    let s = session_until(&base, &shell, |_| true).await;
    assert!(
        s["endedAt"].is_string() && s.get("resumable").is_none(),
        "{s}"
    );
    assert!(s["lastScreen"].as_str().unwrap().contains("died-42"), "{s}");
    let (status, _) = call(
        &base,
        "TerminalService/ResumeTerminal",
        json!({ "id": shell }),
    )
    .await;
    assert_ne!(status, 200, "a shell has no conversation");
}

#[tokio::test]
async fn a_helper_from_another_version_waits_for_the_reader_to_restart_it() {
    pty_or_skip!();
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("pty.sock");
    let mut old = std::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .arg("pty")
        .arg(&socket)
        .env("ANVIL_PTY_VERSION", "0.0.0+old")
        .spawn()
        .unwrap();
    until("the old helper listens", || socket.exists()).await;
    // An old helper that matters still runs a session (an idle one leaves on its own after 5 s).
    let r = anvil_server::local::terminals::request_at(
        &socket,
        &anvil_server::local::pty::Request::Spawn {
            id: "old".into(),
            argv: vec!["sleep".into(), "60".into()],
            cwd: dir.path().to_str().unwrap().into(),
            cols: 80,
            rows: 24,
            env: vec![],
        },
    )
    .await
    .unwrap();
    assert!(r.error.is_none(), "{r:?}");

    let base = serve(&dir.path().join("anvil.db")).await;
    let mut rx = stream(&base, "TerminalService/WatchTerminals", json!({})).await;
    let problem = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let m = rx.recv().await.unwrap();
            if let Some(p) = m["helperProblem"].as_str() {
                return p.to_owned();
            }
        }
    })
    .await
    .unwrap();
    assert!(problem.contains("0.0.0+old"), "{problem}");
    call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE } } }),
    )
    .await;
    let (status, _) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": dir.path() }),
    )
    .await;
    assert_ne!(status, 200, "nothing starts in another version's helper");

    let (status, _) = call(&base, "TerminalService/RestartTerminalHelper", json!({})).await;
    assert_eq!(status, 200);
    assert!(old.wait().unwrap().success(), "the old helper leaves");
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
}

/// Restart helper ends the old helper's CLIs, even one that ignores the hang-up, so a resumed session never runs
/// beside its orphan (two reviewers on one worktree).
#[tokio::test]
async fn a_helper_restart_ends_a_cli_that_ignores_the_hang_up() {
    pty_or_skip!();
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("pty.sock");
    let mut old = std::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .arg("pty")
        .arg(&socket)
        .env("ANVIL_PTY_VERSION", "0.0.0+old")
        .spawn()
        .unwrap();
    until("the old helper listens", || socket.exists()).await;
    let pid_file = dir.path().join("deaf.pid");
    let r = anvil_server::local::terminals::request_at(
        &socket,
        &anvil_server::local::pty::Request::Spawn {
            id: "deaf".into(),
            argv: vec![
                "sh".into(),
                "-c".into(),
                format!(
                    "trap '' HUP; echo $$ > '{}'; while :; do sleep 1; done",
                    pid_file.display()
                ),
            ],
            cwd: dir.path().to_str().unwrap().into(),
            cols: 80,
            rows: 24,
            env: vec![],
        },
    )
    .await
    .unwrap();
    assert!(r.error.is_none(), "{r:?}");
    let read_pid = || {
        std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
    };
    until("the deaf CLI runs", || read_pid().is_some_and(alive)).await;
    let pid = read_pid().unwrap();

    let base = serve(&dir.path().join("anvil.db")).await;
    let mut rx = stream(&base, "TerminalService/WatchTerminals", json!({})).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while rx.recv().await.unwrap()["helperProblem"].as_str().is_none() {}
    })
    .await
    .unwrap();
    let (status, _) = call(&base, "TerminalService/RestartTerminalHelper", json!({})).await;
    assert_eq!(status, 200);
    assert!(old.wait().unwrap().success(), "the old helper leaves");
    // Past the hang-up's 3 s grace, inside until's 10 s.
    until("the deaf CLI is gone", || !alive(pid)).await;
}

#[tokio::test]
async fn a_garbled_answer_from_the_helper_ends_nothing_and_an_unlisted_open_row_stays_running() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("pty.sock");
    // A "helper" that answers every request with something that is not a reply.
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let garbled = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"garbage\n").await;
            });
        }
    });
    let base = serve(&dir.path().join("anvil.db")).await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path().join("anvil.db").display()
    ))
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms) VALUES ('x', 'claude', ?, '[]', 'x', 1)",
    )
    .bind(dir.path().to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    // A supervised session open too: an unanswered list says nothing about its CLI, so it is adopted, not restarted.
    sqlx::query(
        "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms, purpose, state) \
         VALUES ('i', 'claude', ?, '[]', 'i', 1, 'issue', 'running')",
    )
    .bind(dir.path().to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();

    // More than three rounds of garbled answers (the supervisor's limit): the rows are open, so they show running,
    // neither resumable nor ended.
    tokio::time::sleep(Duration::from_millis(7500)).await;
    let l = list_until(&base, |l| l.len() == 2).await;
    for s in &l {
        assert_eq!(s["running"], true, "{l:?}");
        assert!(
            s.get("endedAt").is_none() && s.get("resumable").is_none(),
            "{l:?}"
        );
    }
    let issue = session_until(&base, "i", |_| true).await;
    assert_eq!(issue["state"], "running", "not crashing: {issue}");

    // The helper is really gone (nothing listens): now the row ends, and the conversation can be resumed.
    garbled.abort();
    let _ = std::fs::remove_file(&socket);
    let x = session_until(&base, "x", |s| s["endedAt"].is_string()).await;
    assert_eq!(x["exitCode"], -1);
    assert_eq!(x["resumable"], true);
}

// ---- Supervised sessions (goals/group-sessions PR 1) ----

async fn start_issue(base: &str, cwd: &std::path::Path) -> String {
    let (status, r) = call(
        base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": cwd, "prompt": "a problem", "purpose": "issue" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["session"]["state"], "running", "{r}");
    r["session"]["id"].as_str().unwrap().to_owned()
}

/// Waits for session `id` in the list to satisfy `ok`.
async fn session_until(base: &str, id: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let l = list_until(base, |l| l.iter().any(|s| s["id"] == id && ok(s))).await;
    l.into_iter().find(|s| s["id"] == id).unwrap()
}

/// Waits until a view of `id` shows its CLI reopened with the resume flag; returns that view.
async fn until_resumed(base: &str, id: &str) -> Socket {
    // After what Anvil adds for the launch (a purpose session's memory settings).
    let want = format!("|--resume|{id}|");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        // Until the list notices the exit, a view may open on the gone process and close at once.
        if let Ok(mut s) = open(base, id, Some(base), Some(&token(base).await)).await
            && read_until_or_closed(&mut s, "ready")
                .await
                .replace("\r\n", "")
                .contains(&want)
        {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("{id} was never resumed");
}

/// Like `read_until`, but a view that closes first returns what it saw.
async fn read_until_or_closed(s: &mut Socket, want: &str) -> String {
    let mut seen = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(m)) = s.next().await {
            if let Message::Binary(b) = m {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.contains(want) {
                    return;
                }
            }
        }
    })
    .await;
    seen
}

/// Types `exit` and waits for the view to close.
async fn exit(s: &mut Socket) {
    type_in(s, "exit\r").await;
    read_until_or_closed(s, "never printed").await;
}

#[tokio::test]
async fn an_issue_session_that_exits_is_restarted_in_the_same_conversation() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start_issue(&base, dir.path()).await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    exit(&mut s).await;
    let mut s = until_resumed(&base, &id).await;
    type_in(&mut s, "back again\r").await;
    read_until(&mut s, "back again").await;
    let l = session_until(&base, &id, |s| s["running"] == true).await;
    assert_eq!(l["state"], "running");
}

#[tokio::test]
async fn an_ordinary_session_that_exits_is_not_restarted() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    exit(&mut s).await;
    session_until(&base, &id, |s| s["endedAt"].is_string()).await;
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let l = session_until(&base, &id, |_| true).await;
    assert!(
        l.get("running").is_none() && l.get("state").is_none(),
        "{l}"
    );
}

#[tokio::test]
async fn three_quick_exits_leave_the_session_crashing() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start_issue(&base, dir.path()).await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    exit(&mut s).await;
    let mut s = until_resumed(&base, &id).await;
    exit(&mut s).await;
    let mut s = until_resumed(&base, &id).await;
    exit(&mut s).await;
    session_until(&base, &id, |s| s["state"] == "crashing").await;
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let l = session_until(&base, &id, |_| true).await;
    assert!(l.get("running").is_none(), "not restarted: {l}");
    assert_eq!(l["state"], "crashing");

    // Cancel still ends it.
    let (status, r) = call(&base, "TerminalService/CancelSession", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    session_until(&base, &id, |s| s["state"] == "cancelled").await;
}

#[tokio::test]
async fn cancelling_while_a_restart_is_in_flight_leaves_the_session_ended() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start_issue(&base, dir.path()).await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    exit(&mut s).await;
    // The list has seen the exit: its supervisor is restarting the CLI.
    session_until(&base, &id, |s| s["endedAt"].is_string()).await;
    let (status, r) = call(&base, "TerminalService/CancelSession", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    // Long enough for a restart and two lists.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let l = session_until(&base, &id, |_| true).await;
    assert!(l.get("running").is_none(), "not restarted: {l}");
    assert_eq!(l["state"], "cancelled");
}

#[tokio::test]
async fn a_paused_session_stays_stopped_until_resumed() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start_issue(&base, dir.path()).await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    let (status, r) = call(&base, "TerminalService/PauseSession", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    session_until(&base, &id, |s| {
        s["state"] == "paused" && s["endedAt"].is_string()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let l = session_until(&base, &id, |_| true).await;
    assert!(l.get("running").is_none(), "not restarted: {l}");
    assert!(
        l.get("resumable").is_none(),
        "its own Resume, not the ended one's: {l}"
    );

    // It still holds the conversation: not dismissed, nor resumed as an ended session.
    let (status, _) = call(
        &base,
        "TerminalService/DismissTerminal",
        json!({ "id": id }),
    )
    .await;
    assert_ne!(status, 200);
    let (status, _) = call(&base, "TerminalService/ResumeTerminal", json!({ "id": id })).await;
    assert_ne!(status, 200);

    let (status, r) = call(&base, "TerminalService/ResumeSession", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    until_resumed(&base, &id).await;
    session_until(&base, &id, |s| s["state"] == "running").await;
}

#[tokio::test]
async fn stop_stop_all_and_an_early_close_leave_an_issue_session_running() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start_issue(&base, dir.path()).await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    let (status, _) = call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    assert_ne!(status, 200);
    let (status, r) = call(&base, "TerminalService/CloseSession", json!({ "id": id })).await;
    assert_ne!(status, 200);
    assert!(r.to_string().contains("Approve the issue"), "{r}");
    // Stop all leaves it be (stopped, it would only restart, with a new start time).
    let started = session_until(&base, &id, |_| true).await["startedAt"].clone();
    let (status, _) = call(&base, "TerminalService/StopAllTerminals", json!({})).await;
    assert_eq!(status, 200);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let l = session_until(&base, &id, |_| true).await;
    assert_eq!(l["running"], true, "{l}");
    assert_eq!(l["state"], "running");
    assert_eq!(l["startedAt"], started, "not restarted");
    assert!(l.get("canClose").is_none(), "{l}");
    type_in(&mut s, "still here\r").await;
    read_until(&mut s, "still here").await;
}

#[tokio::test]
async fn a_new_anvil_resumes_a_running_issue_session_and_leaves_a_paused_one() {
    pty_or_skip!();
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    // What the last Anvil left: the reader's commands, a running session and a paused one, and no helper.
    let pool = anvil_server::open_db(&db).await.unwrap();
    sqlx::query("INSERT INTO settings (key, value) VALUES ('terminals', ?)")
        .bind(json!({ "claude": FAKE, "pi": FAKE }).to_string())
        .execute(&pool)
        .await
        .unwrap();
    for (id, state) in [("run", "running"), ("rest", "paused")] {
        sqlx::query(
            "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms, purpose, state) \
             VALUES (?, 'claude', ?, '[]', ?, 1, 'issue', ?)",
        )
        .bind(id)
        .bind(dir.path().to_str().unwrap())
        .bind(id)
        .bind(state)
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;

    let base = serve(&db).await;
    until_resumed(&base, "run").await;
    let rest = session_until(&base, "rest", |s| s["endedAt"].is_string()).await;
    assert_eq!(rest["state"], "paused");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let rest = session_until(&base, "rest", |_| true).await;
    assert!(rest.get("running").is_none(), "{rest}");
}

#[tokio::test]
async fn a_session_is_named_by_what_it_is_for() {
    pty_or_skip!();
    let (_dir, base) = setup().await;
    let work = tempfile::tempdir().unwrap();
    // An ordinary session: its first prompt's first line, cut short.
    let long = format!("\n  Fix the flaky queue test {}\nthen more", "x".repeat(80));
    let plain = start(&base, work.path(), &long).await;
    let s = session_until(&base, &plain, |s| s["title"].is_string()).await;
    let title = s["title"].as_str().unwrap();
    assert!(
        title.starts_with("Fix the flaky queue test x")
            && title.ends_with('…')
            && title.chars().count() == 61,
        "{title}"
    );
    // A New issue session before it proposes anything: its type (work by default).
    let issue = start_issue(&base, work.path()).await;
    session_until(&base, &issue, |s| s["title"] == "New work").await;
    // No prompt and no purpose: no title, so the UI names it by its CLI and folder.
    let bare = start(&base, work.path(), "").await;
    let s = session_until(&base, &bare, |s| s["running"] == true).await;
    assert!(s.get("title").is_none(), "{s}");
}

#[tokio::test]
async fn a_repository_session_runs_the_readers_own_setup_with_anvils_tools_and_may_reopen_a_conversation()
 {
    pty_or_skip!();
    let (dir, base) = setup().await;
    // Prints which config directory and tool timeout it got, then its arguments.
    let fake = r#"sh -c 'stty -echo; printf "cfg:%s|timeout:%s|argv:" "${CLAUDE_CONFIG_DIR:-mine}" "${MCP_TOOL_TIMEOUT:-none}"; printf "%s|" "$@"; printf "\nready\n"; while IFS= read -r l; do printf "%s\n" "$l"; done' fake"#;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": fake, "piCommand": FAKE } } }),
    )
    .await;
    assert_eq!(status, 200);
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    let (status, r) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": repo, "purpose": "repo", "resume": "conv-1", "cols": 200, "rows": 30 }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let id = r["session"]["id"].as_str().unwrap().to_owned();
    let mut s = view(&base, &id).await;
    let out = read_until(&mut s, "ready").await.replace("\r\n", "");
    let terminal = dir.path().join("cli/terminal");
    assert!(
        out.contains(&format!(
            "cfg:mine|timeout:86400000|argv:--mcp-config|{}|--settings|{}|--plugin-dir|{}|--resume|conv-1|",
            terminal.join("claude-mcp.json").display(),
            terminal.join("claude-repo-settings.json").display(),
            terminal.join("anvil-repo-plugin").display()
        )),
        "{out:?}"
    );
    // The draft gate and the inbox are added: no group Stop gate and no branch guard, it orchestrates itself.
    let settings = std::fs::read_to_string(terminal.join("claude-repo-settings.json")).unwrap();
    let parsed: Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(
        parsed["enabledPlugins"]["plannotator@plannotator"], false,
        "one plan gate: {settings}"
    );
    assert!(
        settings.contains("hook plan")
            && settings.contains("hook inbox")
            && !settings.contains("hook stop")
            && !settings.contains("hook git"),
        "{settings}"
    );
    // A purpose session Anvil drives still can't reopen a conversation.
    let (status, r) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": repo, "purpose": "setup", "resume": "conv-1" }),
    )
    .await;
    assert_ne!(status, 200, "{r}");
}

#[tokio::test]
async fn a_repository_session_gets_the_commands() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    // Prints its arguments.
    let fake = r#"sh -c 'stty -echo; printf "argv:"; printf "%s|" "$@"; printf "\nready\n"; while IFS= read -r l; do printf "%s\n" "$l"; done' fake"#;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": fake, "piCommand": fake } } }),
    )
    .await;
    assert_eq!(status, 200);
    let terminal = dir.path().join("cli/terminal");
    let plugin = terminal.join("anvil-repo-plugin");
    let extension = terminal.join("anvil-repo.ts");
    // A repository has one repository session: each start gets its own repository.
    let argv = |kind: &'static str, purpose: &'static str| {
        let repo = dir.path().join(format!("{kind}-{purpose}"));
        std::fs::create_dir_all(&repo).unwrap();
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(git.success());
        let base = base.clone();
        async move {
            let (status, r) = call(
                &base,
                "TerminalService/StartTerminal",
                json!({ "kind": kind, "cwd": repo, "purpose": purpose, "cols": 400, "rows": 30 }),
            )
            .await;
            assert_eq!(status, 200, "{r}");
            let id = r["session"]["id"].as_str().unwrap().to_owned();
            let mut s = view(&base, &id).await;
            let out = read_until(&mut s, "ready").await.replace("\r\n", "");
            call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
            out
        }
    };
    let claude = argv("claude", "repo").await;
    assert!(
        claude.contains(&format!("|--plugin-dir|{}|", plugin.display())),
        "{claude:?}"
    );
    let pi = argv("pi", "repo").await;
    assert!(
        pi.contains(&format!("|-e|{}|", extension.display())),
        "{pi:?}"
    );
    // Only for that launch: an ordinary session gets neither, and nothing is written outside Anvil's directory.
    let plain = argv("claude", "").await;
    assert!(!plain.contains("--plugin-dir"), "{plain:?}");
    let plain = argv("pi", "").await;
    assert!(!plain.contains("anvil-repo.ts"), "{plain:?}");
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(plugin.join(".claude-plugin/plugin.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["name"], "anvil");
    let ts = std::fs::read_to_string(&extension).unwrap();
    for name in ["issue", "goal", "group"] {
        let text = std::fs::read_to_string(plugin.join(format!("commands/{name}.md"))).unwrap();
        assert!(text.starts_with("---\ndescription: "), "{name}: {text}");
        assert!(
            ts.contains(&format!("\"{name}\":{{")),
            "pi has /{name}: {ts}"
        );
    }
}

/// Plannotator's plugin is off in the Claude sessions the reader starts for a repository or as ordinary ones: its plan
/// hooks would take the plan first and its inbox would compete with Anvil's. Purpose sessions run Anvil's own CLI
/// directory, unchanged. A pi session's prompt asks the reader to turn Plannotator's inbox tool off.
#[tokio::test]
async fn plannotator_is_off_in_free_and_repository_sessions() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let fake = r#"sh -c 'stty -echo; printf "argv:"; printf "%s|" "$@"; printf "\nready\n"; while IFS= read -r l; do printf "%s\n" "$l"; done' fake"#;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": fake, "piCommand": fake } } }),
    )
    .await;
    assert_eq!(status, 200);
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let terminal = dir.path().join("cli/terminal");
    let argv = |kind: &'static str, purpose: &'static str| {
        let (base, repo) = (base.clone(), repo.clone());
        async move {
            let (status, r) = call(
                &base,
                "TerminalService/StartTerminal",
                json!({ "kind": kind, "cwd": repo, "purpose": purpose, "cols": 400, "rows": 30 }),
            )
            .await;
            assert_eq!(status, 200, "{r}");
            let mut s = view(&base, r["session"]["id"].as_str().unwrap()).await;
            read_until(&mut s, "ready").await.replace("\r\n", "")
        }
    };
    let off = format!(
        "--settings|{}|",
        terminal.join("claude-repo-settings.json").display()
    );
    for purpose in ["", "repo"] {
        let out = argv("claude", purpose).await;
        assert!(out.contains(&off), "{purpose:?}: {out:?}");
    }
    let settings: Value = serde_json::from_str(
        &std::fs::read_to_string(terminal.join("claude-repo-settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        settings["enabledPlugins"]["plannotator@plannotator"], false,
        "{settings}"
    );
    // A purpose session runs Anvil's own directory: no settings of the reader's are layered on.
    let claude_dir: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("cli/claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert!(claude_dir.get("enabledPlugins").is_none(), "{claude_dir}");

    // pi: the inbox extension is loaded, and its prompt asks to turn Plannotator's inbox tool off.
    let out = argv("pi", "").await;
    let inbox = terminal.join("anvil-inbox.ts");
    assert!(out.contains(&format!("-e|{}|", inbox.display())), "{out:?}");
    let extension = std::fs::read_to_string(&inbox).unwrap();
    assert!(extension.contains("Plannotator inbox tool"), "{extension}");
}

/// A purpose session started in a worktree gets the reader's Claude Code memory for the repository (named by its main
/// checkout, as the reader's own sessions there have it), so what they learned reaches it.
#[tokio::test]
async fn a_purpose_session_gets_the_readers_memory_and_the_os_sandbox() {
    pty_or_skip!();
    let (_dir, repo, _tree, settings) = purpose_settings("issue").await;
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
        _ => dirs::home_dir().unwrap().join(".claude"),
    };
    let name: String = repo
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let memory = config.join("projects").join(name).join("memory");
    assert_eq!(
        settings["autoMemoryDirectory"],
        memory.to_string_lossy().as_ref(),
        "{settings}"
    );
    // Its shell commands run unasked in the OS sandbox: the worktree, never the repository's .git. Where the
    // OS has none (Linux without bubblewrap, as CI), no sandbox is asked for: Claude Code would refuse to start.
    let sandbox = &settings["sandbox"];
    let available = cfg!(target_os = "macos")
        || std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("bwrap").is_file()));
    if !available {
        assert!(sandbox.is_null(), "{settings}");
        crate::support::container::macos_only("a group session's Claude Code OS sandbox");
        return;
    }
    assert_eq!(
        (
            &sandbox["enabled"],
            &sandbox["autoAllowBashIfSandboxed"],
            &sandbox["failIfUnavailable"]
        ),
        (&json!(true), &json!(true), &json!(true)),
        "{settings}"
    );
    // Test sockets in the sandbox's temp folder only.
    let sockets = sandbox["network"]["allowUnixSockets"].as_array().unwrap();
    assert!(
        !sockets.is_empty()
            && sockets
                .iter()
                .all(|s| s.as_str().unwrap().contains("/tmp/claude-")),
        "{settings}"
    );
    assert!(
        sandbox["filesystem"]["denyWrite"]
            .as_array()
            .unwrap()
            .contains(&json!(repo.join(".git"))),
        "{settings}"
    );
}

/// A review session reads and writes nothing: Claude Code's file tools are denied, and its shell commands may write the
/// temp folders and the caches but not the checkout or its .git. Other purpose sessions keep their file tools. (A work
/// session writes its worktree: cli_dirs.rs, `a_work_session_writes_its_worktree_and_not_the_checkout`.)
#[tokio::test]
async fn a_review_session_can_change_no_files() {
    pty_or_skip!();
    let (_dir, repo, tree, settings) = purpose_settings("review").await;
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    for tool in ["Edit", "Write", "NotebookEdit"] {
        assert!(deny.contains(&json!(tool)), "{settings}");
    }
    let (_d, _r, _t, issue) = purpose_settings("issue").await;
    assert!(
        !issue["permissions"]["deny"]
            .as_array()
            .is_some_and(|d| d.contains(&json!("Edit"))),
        "{issue}"
    );
    let sandbox = &settings["sandbox"];
    if sandbox.is_null() {
        return; // no OS sandbox here (Linux without bubblewrap): the shell asks the reader instead.
    }
    let fs = &sandbox["filesystem"];
    assert!(
        !fs["allowWrite"]
            .as_array()
            .unwrap()
            .contains(&json!(repo.join(".git"))),
        "{settings}"
    );
    let denied = fs["denyWrite"].as_array().unwrap();
    assert!(
        denied.contains(&json!(tree)) && denied.contains(&json!(repo)),
        "{settings}"
    );
}

/// Every purpose session Claude Code runs is refused searches over the whole disk or home folder.
#[tokio::test]
async fn a_purpose_session_is_refused_disk_wide_searches() {
    pty_or_skip!();
    // A group session takes the same path (`with_anvil`), but starts only from its goal's page.
    for purpose in ["review", "issue"] {
        let (_dir, _repo, _tree, settings) = purpose_settings(purpose).await;
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        for rule in [
            "Bash(find / *)",
            "Bash(find ~ *)",
            "Bash(ls -R /)",
            "Bash(du * ~)",
            "Bash(fd * /)",
        ] {
            assert!(
                deny.contains(&json!(rule)),
                "{purpose}: {rule} in {settings}"
            );
        }
    }
}

/// A Claude Code session of `purpose` started in a worktree of a fresh repository (its folder's name has a space and a
/// dot), its command a fake that prints its arguments: the folder, the repository, the worktree and the `--settings` it got.
async fn purpose_settings(
    purpose: &str,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    Value,
) {
    let (dir, base) = setup().await;
    let fake = r#"sh -c 'stty -echo; printf "argv:"; printf "%s|" "$@"; printf "\nready\n"; while IFS= read -r l; do printf "%s\n" "$l"; done' fake"#;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": fake } } }),
    )
    .await;
    assert_eq!(status, 200);
    let repo = dir.path().canonicalize().unwrap().join("my repo.x");
    let tree = dir.path().join("trees/one");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |cwd: &std::path::Path, args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .status()
                .unwrap()
                .success(),
            "git {args:?}"
        );
    };
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "one",
        ],
    );
    git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
    let (status, r) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": tree, "purpose": purpose, "cols": 400, "rows": 30 }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let mut s = view(&base, r["session"]["id"].as_str().unwrap()).await;
    let out = read_until(&mut s, "ready").await.replace("\r\n", "");
    let settings: Value = out
        .split('|')
        .skip_while(|a| !a.ends_with("--settings"))
        .nth(1)
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_else(|| panic!("no --settings in {out:?}"));
    (dir, repo, tree, settings)
}

/// The session list says what each running AI session is, its goal and when it started: a goal's work session, a group and a
/// group's review session, for the status bar on every page.
#[tokio::test]
async fn each_running_ai_session_carries_its_purpose_goal_and_start() {
    use support::goals::{issue, session_until, setup, start_setup};
    let a = setup().await;
    crate::goals::repository(&a);
    let issue = issue(&a, true).await;
    let (setup_goal, setup_session) = start_setup(&a, &issue).await;
    let s = session_until(&a.base, &setup_session, |s| {
        s["purpose"] == "work" && s["goalId"] == setup_goal.as_str()
    })
    .await;
    assert_eq!(
        (
            s["goalId"].as_str(),
            s["startedAt"].as_str().is_some_and(|t| !t.is_empty())
        ),
        (Some(setup_goal.as_str()), true),
        "{s}"
    );

    let b = setup().await;
    b.review_reply(support::goals::SILENT);
    let (goal, _) = crate::goals::ready_groups(&b).await;
    let session = crate::goals::start_group(&b, &goal, 1).await;
    crate::goals::group_one_done(&b, &goal, &session, "a\n").await;
    // finish_group waits on its review session, which the stand-in leaves running.
    let (socket, token, s) = (b.socket(), b.token(), session.clone());
    let finishing = tokio::spawn(async move {
        support::goals::mcp(&socket, &token, &s, "finish_group", json!({ "notes": "" })).await
    });
    let is_review = |s: &Value| {
        s["purpose"] == "review" && s["running"] == true && s["goalId"] == goal.as_str()
    };
    let list = list_until(&b.base, |l| l.iter().any(is_review)).await;
    let review = list.iter().find(|s| is_review(s)).unwrap();
    assert_eq!(
        review["title"], "Review: Speed up reviews · group 1",
        "{review}"
    );
    assert!(
        review["startedAt"].as_str().is_some_and(|t| !t.is_empty()),
        "{review}"
    );
    let group = list.iter().find(|s| s["id"] == session).unwrap();
    assert_eq!(group["purpose"], "work", "{group}");
    assert_eq!(group["goalId"], goal.as_str(), "{group}");
    finishing.abort();
}

#[tokio::test]
async fn quiet_mode_refuses_a_claude_terminal() {
    pty_or_skip!();
    let (_dir, base) = setup().await;
    let work = tempfile::tempdir().unwrap();
    let mode = |m: &'static str| {
        let base = base.clone();
        async move {
            let (status, r) = call(&base, "SettingsService/SetMode", json!({ "mode": m })).await;
            assert_eq!(status, 200, "{r}");
        }
    };
    let open = |kind: &'static str| {
        call(
            &base,
            "TerminalService/StartTerminal",
            json!({ "kind": kind, "cwd": work.path(), "prompt": "", "cols": 100, "rows": 30 }),
        )
    };
    mode("MODE_QUIET").await;
    let (status, r) = open("claude").await;
    assert_ne!(status, 200, "{r}");
    assert!(r.to_string().contains("Quiet mode"), "{r}");
    let (status, r) = open("shell").await;
    assert_eq!(status, 200, "a shell still starts: {r}");

    mode("MODE_ASSISTANT").await;
    let (status, r) = open("claude").await;
    assert_eq!(status, 200, "{r}");
}

#[tokio::test]
async fn quiet_mode_supervisor_leaves_sessions_down_after_a_restart() {
    pty_or_skip!();
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    // What the last Anvil left: Quiet mode, and a running issue session.
    let pool = anvil_server::open_db(&db).await.unwrap();
    for (key, value) in [
        (
            "terminals",
            json!({ "claude": FAKE, "pi": FAKE }).to_string(),
        ),
        ("mode", "quiet".to_owned()),
    ] {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms, purpose, state) \
         VALUES ('run', 'claude', ?, '[]', 'run', 1, 'issue', 'running')",
    )
    .bind(dir.path().to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let base = serve(&db).await;
    // Past the supervisor's passes and the crash count's three tries.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let s = session_until(&base, "run", |_| true).await;
    assert!(s.get("running").is_none(), "left down: {s}");
    assert_ne!(s["state"], "crashing", "{s}");

    let (status, r) = call(
        &base,
        "SettingsService/SetMode",
        json!({ "mode": "MODE_ASSISTANT" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    until_resumed(&base, "run").await;
}

#[tokio::test]
async fn quiet_mode_switch_relaunches_only_what_it_paused() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let (quieted, rested) = (
        start_issue(&base, dir.path()).await,
        start_issue(&base, dir.path()).await,
    );
    for id in [&quieted, &rested] {
        read_until(&mut view(&base, id).await, "ready").await;
    }
    let (status, r) = call(
        &base,
        "TerminalService/PauseSession",
        json!({ "id": rested }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let mode = |m: &'static str| {
        let base = base.clone();
        async move {
            let (status, r) = call(&base, "SettingsService/SetMode", json!({ "mode": m })).await;
            assert_eq!(status, 200, "{r}");
        }
    };

    mode("MODE_QUIET").await;
    for id in [&quieted, &rested] {
        session_until(&base, id, |s| {
            s["state"] == "paused" && s["endedAt"].is_string()
        })
        .await;
    }

    mode("MODE_ASSISTANT").await;
    until_resumed(&base, &quieted).await;
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let r = session_until(&base, &rested, |_| true).await;
    assert_eq!(r["state"], "paused", "the reader's pause stays: {r}");
    assert!(r.get("running").is_none(), "{r}");
}

/// A Claude Code work session of `terminals`, as the queue drives one: its id.
pub(crate) async fn start_work(
    terminals: &anvil_server::local::terminals::Terminals,
    cwd: &std::path::Path,
) -> String {
    start_work_on(terminals, cwd, "claude").await
}

/// `start_work`, on `kind`'s CLI.
pub(crate) async fn start_work_on(
    terminals: &anvil_server::local::terminals::Terminals,
    cwd: &std::path::Path,
    kind: &str,
) -> String {
    use anvil_server::local::terminals::{Driver, Purpose, StartSession};
    terminals
        .start_session(StartSession {
            kind: kind.into(),
            cwd: cwd.display().to_string(),
            prompt: "build it".into(),
            command: FAKE.into(),
            model: String::new(),
            size: (100, 30),
            purpose: Purpose::Work,
            driver: Driver::Unattended,
            issue_type: String::new(),
            resume: String::new(),
        })
        .await
        .unwrap()
        .id
}

/// ANVIL-365 fact 16: a work session at rest keeps its conversation with its CLI stopped. Quiet mode and back leaves it
/// so; a wake resumes the same row and conversation and types its line once. One the reader paused keeps the wake for
/// its Resume, a closed one takes none, and only a work session rests.
#[tokio::test(flavor = "multi_thread")]
async fn a_resting_session_wakes_in_its_conversation_and_quiet_mode_leaves_it() {
    pty_or_skip!();
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let (base, _, terminals, _) = support::serve_with(&dir.path().join("anvil.db"), None).await;
    let commands = json!({ "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } });
    let ok = async |method: &str, body: Value| {
        let (status, r) = call(&base, method, body).await;
        assert_eq!(status, 200, "{r}");
    };
    ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": commands }),
    )
    .await;
    let id = start_work(&terminals, dir.path()).await;
    read_until(&mut view(&base, &id).await, "ready").await;
    assert!(terminals.rest(&id).await.unwrap());
    let at_rest = |s: &Value| s["state"] == "awaiting" && s["endedAt"].is_string();
    session_until(&base, &id, at_rest).await;
    assert!(!terminals.rest(&id).await.unwrap(), "at rest already");

    for mode in ["MODE_QUIET", "MODE_ASSISTANT"] {
        ok("SettingsService/SetMode", json!({ "mode": mode })).await;
    }
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let s = session_until(&base, &id, |_| true).await;
    assert!(at_rest(&s) && s.get("running").is_none(), "{s}");

    for _ in 0..2 {
        terminals.wake(&id, "[Anvil] look at it.").await.unwrap();
    }
    assert!(!terminals.rest(&id).await.unwrap(), "its wake waits");
    let mut s = until_resumed(&base, &id).await;
    read_until(&mut s, "[Anvil] look at it.").await;
    type_in(&mut s, "after\r").await;
    let rest = read_until(&mut s, "after").await;
    assert!(!rest.contains("look at it"), "typed once: {rest}");
    session_until(&base, &id, |s| s["state"] == "running").await;

    // The reader's pause wins over a wake.
    ok("TerminalService/PauseSession", json!({ "id": id })).await;
    terminals.wake(&id, "[Anvil] again.").await.unwrap();
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let s = session_until(&base, &id, |_| true).await;
    assert!(s["state"] == "paused" && s.get("running").is_none(), "{s}");
    ok("TerminalService/ResumeSession", json!({ "id": id })).await;
    read_until(&mut until_resumed(&base, &id).await, "[Anvil] again.").await;

    terminals.end(&id, "closed").await.unwrap();
    assert!(terminals.wake(&id, "[Anvil] late.").await.is_err());
    let other = start_issue(&base, dir.path()).await;
    assert!(!terminals.rest(&other).await.unwrap(), "only work rests");
    assert!(terminals.wake(&other, "[Anvil] no.").await.is_err());
}

/// A wake is kept in the database: an Anvil that starts with one resumes the session and types it.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_survives_an_anvil_restart() {
    pty_or_skip!();
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let pool = anvil_server::open_db(&db).await.unwrap();
    sqlx::query("INSERT INTO settings (key, value) VALUES ('terminals', ?)")
        .bind(json!({ "claude": FAKE, "pi": FAKE }).to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO terminals (id, kind, cwd, argv, prompt, agent_session_id, started_ms, ended_ms, purpose, state, wake) \
         VALUES ('w1', 'claude', ?, '[]', 'p', 'w1', 1, 2, 'work', 'awaiting', '[Anvil] kept.')",
    )
    .bind(dir.path().display().to_string())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let base = serve(&db).await;
    read_until(&mut until_resumed(&base, "w1").await, "[Anvil] kept.").await;
}

/// Quiet then Assistant at once: the ordinary session Quiet mode killed is still dying when Assistant mode comes back,
/// and is relaunched once its exit is in, not lost.
#[tokio::test(flavor = "multi_thread")]
async fn quiet_mode_quick_toggle_relaunches_an_ordinary_session() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "hello").await;
    read_until(&mut view(&base, &id).await, "ready").await;
    for m in ["MODE_QUIET", "MODE_ASSISTANT"] {
        let (status, r) = call(&base, "SettingsService/SetMode", json!({ "mode": m })).await;
        assert_eq!(status, 200, "{r}");
    }
    until_resumed(&base, &id).await;
}

/// Switches sent together take effect one at a time: whatever order they land in, the session Quiet mode paused runs
/// again when the last word is Assistant mode.
#[tokio::test(flavor = "multi_thread")]
async fn quiet_mode_overlapping_switches_end_in_the_last_mode() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let id = start_issue(&base, dir.path()).await;
    read_until(&mut view(&base, &id).await, "ready").await;
    for _ in 0..3 {
        let set = |m: &'static str| {
            let base = base.clone();
            async move { call(&base, "SettingsService/SetMode", json!({ "mode": m })).await }
        };
        let (a, b) = tokio::join!(set("MODE_QUIET"), set("MODE_ASSISTANT"));
        assert_eq!((a.0, b.0), (200, 200), "{} {}", a.1, b.1);
    }
    let (status, r) = call(
        &base,
        "SettingsService/SetMode",
        json!({ "mode": "MODE_ASSISTANT" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let r = session_until(&base, &id, |s| s["state"] == "running").await;
    assert_eq!(r["state"], "running", "{r}");
}

/// ANVIL-365 group 4: a database whose plan and group sessions were stored before migration 0079 lists them as work
/// sessions, each named by its goal through the group it planned or built.
#[tokio::test]
async fn stored_plan_and_group_sessions_are_work_sessions_after_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("migrations");
    std::fs::create_dir(&old).unwrap();
    let all = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for e in std::fs::read_dir(&all).unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".sql") && name.as_str() < "0079" {
            std::fs::copy(all.join(&name), old.join(&name)).unwrap();
        }
    }
    let db = dir.path().join("anvil.db");
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::migrate::Migrator::new(old.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
         VALUES ('i', '/r', '', 'claude', 'Stats', 'x', 'saved', 0, 0)",
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms, session_id) \
         VALUES ('g', 'i', 'stats', 'Stats', '/r', 'claude', 'ready', 1, 2, 'w')",
        "INSERT INTO goal_groups (goal_id, n, title, plan_session_id) VALUES ('g', 1, 'One', 'p')",
        "INSERT INTO goal_groups (goal_id, n, title, session_id) VALUES ('g', 2, 'Two', 'q')",
        "INSERT INTO terminals (id, kind, cwd, argv, prompt, agent_session_id, started_ms, ended_ms, purpose, state) \
         VALUES ('p', 'claude', '/r', '[]', '', 'p', 1, 2, 'plan', 'closed'), \
         ('q', 'claude', '/r', '[]', '', 'q', 3, 4, 'group', 'cancelled')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let base = serve(&db).await;
    for id in ["p", "q"] {
        session_until(&base, id, |s| {
            s["purpose"] == "work" && s["title"] == "Work: Stats"
        })
        .await;
    }
}

/// What Anvil's pi extension sends when pi is in another conversation (`/new`, `/resume`), and Anvil's answer.
async fn report(dir: &std::path::Path, session: &str, id: &str, file: &std::path::Path) -> Value {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let key = std::fs::read_to_string(dir.join("cli/mcp-key")).unwrap();
    let token = anvil_server::local::cli_dirs::session_token(&key, session);
    let mut s = tokio::net::UnixStream::connect(dir.join("anvil.sock"))
        .await
        .unwrap();
    let hello = json!({ "kind": "conversation", "token": token, "session": session,
                        "input": { "id": id, "file": file } });
    s.write_all(format!("{hello}\n").as_bytes()).await.unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

/// Pauses and resumes a session; the arguments its CLI was started again with.
async fn relaunched(base: &str, pool: &sqlx::SqlitePool, id: &str) -> Vec<String> {
    let (status, r) = call(base, "TerminalService/PauseSession", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    session_until(base, id, |s| s["endedAt"].is_string()).await;
    let (status, r) = call(base, "TerminalService/ResumeSession", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    argv_of(pool, id).await
}

async fn argv_of(pool: &sqlx::SqlitePool, id: &str) -> Vec<String> {
    let argv: String = sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    serde_json::from_str(&argv).unwrap()
}

/// pi's `--session-id` finds only a session of the same folder and directory, and `/new` or `/resume` leaves the one
/// Anvil started: Resume opens the file pi reported, as a chat's does.
#[tokio::test]
async fn a_pi_session_resumes_the_conversation_it_was_last_in() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status();
    assert!(git.unwrap().success());
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let begin = |kind: &'static str, purpose: &'static str| {
        let (base, cwd) = (base.clone(), dir.path().to_owned());
        async move {
            let (status, r) = call(
                &base,
                "TerminalService/StartTerminal",
                json!({ "kind": kind, "cwd": cwd, "purpose": purpose, "prompt": "x" }),
            )
            .await;
            assert_eq!(status, 200, "{r}");
            r["session"]["id"].as_str().unwrap().to_owned()
        }
    };
    let file = dir.path().join("elsewhere_conv-2.jsonl");
    let path = file.to_str().unwrap();
    let header = "{\"type\":\"session\",\"version\":3,\"id\":\"conv-2\"}\n";
    let pi = begin("pi", "repo").await;

    // Refused: not an id, not an absolute path.
    for (id, file) in [("-x y", file.as_path()), ("conv-2", "a.jsonl".as_ref())] {
        let r = report(dir.path(), &pi, id, file).await;
        assert!(r["error"].is_string(), "{r}");
    }
    let argv = relaunched(&base, &pool, &pi).await;
    assert!(
        argv.ends_with(&["--session-id".into(), pi.clone()]),
        "{argv:?}"
    );

    // Reported, and not written yet (pi writes it at the first message): by its id.
    assert_eq!(report(dir.path(), &pi, "conv-2", &file).await, json!({}));
    let argv = relaunched(&base, &pool, &pi).await;
    assert!(
        argv.ends_with(&["--session-id".into(), "conv-2".into()]),
        "{argv:?}"
    );

    // Something else is there when it is used: by its id too.
    let other = dir.path().join("conv-2.txt");
    std::fs::write(&other, header).unwrap();
    let link = dir.path().join("link_conv-2.jsonl");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let folder = dir.path().join("folder_conv-2.jsonl");
    std::fs::create_dir(&folder).unwrap();
    // pi exits on a file without its header: another program's, or one cut mid-write.
    let foreign = dir.path().join("foreign_conv-2.jsonl");
    std::fs::write(&foreign, format!("{{\"type\":\"message\"}}\n{header}")).unwrap();
    let cut = dir.path().join("cut_conv-2.jsonl");
    std::fs::write(&cut, &header[..20]).unwrap();
    for bad in [&other, &link, &folder, &foreign, &cut] {
        assert_eq!(report(dir.path(), &pi, "conv-2", bad).await, json!({}));
        let argv = relaunched(&base, &pool, &pi).await;
        assert!(
            argv.ends_with(&["--session-id".into(), "conv-2".into()]),
            "{bad:?}: {argv:?}"
        );
    }
    assert_eq!(report(dir.path(), &pi, "conv-2", &file).await, json!({}));

    // Written: by its file, after what Anvil adds for the launch.
    std::fs::write(&file, header).unwrap();
    let argv = relaunched(&base, &pool, &pi).await;
    assert!(
        argv.ends_with(&["--session".into(), path.to_owned()]),
        "{argv:?}"
    );
    assert!(argv.iter().any(|a| a == "-e"), "{argv:?}");
    assert!(!argv.contains(&"--session-id".to_owned()), "{argv:?}");
    // The reader's Restart too.
    sqlx::query("UPDATE terminals SET argv = '[]' WHERE id = ?")
        .bind(&pi)
        .execute(&pool)
        .await
        .unwrap();
    let (status, r) = call(&base, "TerminalService/RestartSession", json!({ "id": pi })).await;
    assert_eq!(status, 200, "{r}");
    let argv = argv_of(&pool, &pi).await;
    assert!(
        argv.ends_with(&["--session".into(), path.to_owned()]),
        "{argv:?}"
    );

    // Ended, then started: a new session is a new conversation.
    let (status, r) = call(&base, "TerminalService/CancelSession", json!({ "id": pi })).await;
    assert_eq!(status, 200, "{r}");
    let next = begin("pi", "repo").await;
    assert_ne!(next, pi);
    let argv = argv_of(&pool, &next).await;
    assert!(argv.contains(&"--session-id".to_owned()), "{argv:?}");
    assert!(!argv.contains(&path.to_owned()), "{argv:?}");

    // An ordinary session's Resume too.
    let id = begin("pi", "").await;
    assert_eq!(report(dir.path(), &id, "conv-2", &file).await, json!({}));
    let (status, r) = call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    session_until(&base, &id, |s| s["endedAt"].is_string()).await;
    let (status, r) = call(&base, "TerminalService/ResumeTerminal", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    let argv = argv_of(&pool, &id).await;
    assert!(
        argv.ends_with(&["--session".into(), path.to_owned()]),
        "{argv:?}"
    );

    // A sandboxed session can't name a file for its next launch.
    let id = begin("pi", "issue").await;
    report(dir.path(), &id, "conv-2", &file).await;
    let argv = relaunched(&base, &pool, &id).await;
    assert_eq!(argv.last(), Some(&id), "{argv:?}");

    // The next Anvil, its helper gone (a restarted app or machine), reopens it too.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let pool = anvil_server::open_db(&db).await.unwrap();
    sqlx::query("INSERT INTO settings (key, value) VALUES ('terminals', ?)")
        .bind(json!({ "claude": FAKE, "pi": FAKE }).to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, agent_session_file, started_ms, purpose, state) \
         VALUES ('run', 'pi', ?, '[]', 'conv-2', ?, 1, 'repo', 'running')",
    )
    .bind(dir.path().to_str().unwrap())
    .bind(path)
    .execute(&pool)
    .await
    .unwrap();
    let base = serve(&db).await;
    list_until(&base, |l| {
        l.iter()
            .any(|s| s["startedAt"] != "1970-01-01T00:00:00.001Z" && s["running"] == true)
    })
    .await;
    let argv = argv_of(&pool, "run").await;
    assert!(
        argv.ends_with(&["--session".into(), path.to_owned()]),
        "{argv:?}"
    );
}

/// `/clear`, `/resume`, `/branch` and a move to the background leave the conversation Anvil started: Claude Code's hooks
/// report the one it is in, and Resume opens that.
#[tokio::test]
async fn a_claude_session_resumes_the_conversation_it_was_last_in() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status();
    assert!(git.unwrap().success());
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let begin = |purpose: &'static str| {
        let (base, cwd) = (base.clone(), dir.path().to_owned());
        async move {
            let (status, r) = call(
                &base,
                "TerminalService/StartTerminal",
                json!({ "kind": "claude", "cwd": cwd, "purpose": purpose, "prompt": "x" }),
            )
            .await;
            assert_eq!(status, 200, "{r}");
            r["session"]["id"].as_str().unwrap().to_owned()
        }
    };
    let key = std::fs::read_to_string(dir.path().join("cli/mcp-key")).unwrap();
    let socket = dir.path().join("anvil.sock");
    let hook = |session: String, id: &'static str, file: std::path::PathBuf| {
        let (key, socket) = (key.clone(), socket.clone());
        async move {
            let input = json!({ "hook_event_name": "SessionStart", "source": "clear",
                                "session_id": id, "transcript_path": file });
            let out = support::hook("conversation", &socket, Some(&key), &session, &input).await;
            // Claude Code would give the agent any other text.
            assert_eq!(out, json!({}));
        }
    };
    #[track_caller]
    fn ends(argv: &[String], flag: &str, id: &str) {
        assert!(argv.ends_with(&[flag.into(), id.into()]), "{argv:?}");
    }
    let file = dir.path().join("conv-2.jsonl");
    let repo = begin("repo").await;

    // Nothing reported: the conversation Anvil started. An id that reads as a flag is refused.
    ends(&relaunched(&base, &pool, &repo).await, "--resume", &repo);
    hook(repo.clone(), "--dangerously-skip-permissions", file.clone()).await;
    ends(&relaunched(&base, &pool, &repo).await, "--resume", &repo);

    // Anvil away: the hook still succeeds, and says nothing (`support::hook` checks its exit).
    let away = dir.path().join("away.sock");
    let input = json!({ "session_id": "conv-2", "transcript_path": file });
    let out = support::hook("conversation", &away, Some(&key), &repo, &input).await;
    assert_eq!(out, json!({}));

    // Cleared, and no message yet: nothing is saved to `--resume`, so it starts under its id.
    hook(repo.clone(), "conv-2", file.clone()).await;
    ends(
        &relaunched(&base, &pool, &repo).await,
        "--session-id",
        "conv-2",
    );

    // Saved: Resume and the reader's Restart open it.
    std::fs::write(&file, "{}\n").unwrap();
    ends(&relaunched(&base, &pool, &repo).await, "--resume", "conv-2");
    sqlx::query("UPDATE terminals SET argv = '[]' WHERE id = ?")
        .bind(&repo)
        .execute(&pool)
        .await
        .unwrap();
    let (status, r) = call(
        &base,
        "TerminalService/RestartSession",
        json!({ "id": repo }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    ends(&argv_of(&pool, &repo).await, "--resume", "conv-2");

    // An ordinary session's Resume too.
    let id = begin("").await;
    hook(id.clone(), "conv-2", file.clone()).await;
    let (status, r) = call(&base, "TerminalService/StopTerminal", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    session_until(&base, &id, |s| s["endedAt"].is_string()).await;
    let (status, r) = call(&base, "TerminalService/ResumeTerminal", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    ends(&argv_of(&pool, &id).await, "--resume", "conv-2");

    // A purpose session keeps its own: a `claude` its agent runs inherits its settings, and would report another.
    let id = begin("issue").await;
    hook(id.clone(), "conv-2", file.clone()).await;
    ends(&relaunched(&base, &pool, &id).await, "--resume", &id);

    // Claude Code runs the hook at each start of a conversation and each prompt, without waiting for it.
    let settings: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("cli/terminal/claude-repo-settings.json"))
            .unwrap(),
    )
    .unwrap();
    for event in ["SessionStart", "UserPromptSubmit"] {
        let hook = &settings["hooks"][event][0]["hooks"][0];
        assert!(
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains(" hook conversation "))
                && hook["async"] == true,
            "{event}: {settings}"
        );
    }
}

/// An Anvil whose sessions run `FAKE`.
async fn paused_setup() -> support::goals::Anvil {
    let a = support::goals::setup().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    a
}

async fn set_mode(a: &support::goals::Anvil, mode: &str) {
    a.ok("SettingsService/SetMode", json!({ "mode": mode }))
        .await;
}

async fn paused(a: &support::goals::Anvil, id: &str) {
    session_until(&a.base, id, |s| {
        s["state"] == "paused" && s["endedAt"].is_string()
    })
    .await;
}

/// Longer than two rounds of the terminals actor and a wake's quiet: what would reopen or be typed has been by now.
async fn rounds() {
    tokio::time::sleep(Duration::from_millis(6500)).await;
}

/// A Resume right after a Pause never takes the CLI that is still stopping for the session's own: it would show
/// `running` and then be refused its tools once that CLI is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_resumed_while_its_cli_stops_keeps_its_access() {
    use anvil_server::local::terminals::{Driver, Purpose, StartSession};
    pty_or_skip!();
    let a = paused_setup().await;
    let pid_file = a.dir.path().join("deaf.pid");
    let deaf = format!(
        r#"sh -c 'trap "" HUP; echo $$ > "{}"; while :; do sleep 1; done' deaf"#,
        pid_file.display()
    );
    let id = a
        .terminals
        .start_session(StartSession {
            kind: "claude".into(),
            cwd: a.work.path().display().to_string(),
            prompt: "build it".into(),
            command: deaf,
            model: String::new(),
            size: (100, 30),
            purpose: Purpose::Work,
            driver: Driver::Unattended,
            issue_type: String::new(),
            resume: String::new(),
        })
        .await
        .unwrap()
        .id;
    let read_pid = || {
        std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
    };
    until("the deaf CLI runs", || read_pid().is_some_and(alive)).await;
    let old = read_pid().unwrap();

    for what in ["PauseSession", "ResumeSession"] {
        a.ok(&format!("TerminalService/{what}"), json!({ "id": id }))
            .await;
    }
    assert!(!alive(old), "resumed on the CLI that was stopping");
    let resumed = session_until(&a.base, &id, |s| s["state"] == "running").await;
    let end = tokio::time::Instant::now() + Duration::from_millis(6500);
    while tokio::time::Instant::now() < end {
        assert!(a.terminals.may_speak(&id).await, "refused while it runs");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let after = session_until(&a.base, &id, |_| true).await;
    assert_eq!(after["startedAt"], resumed["startedAt"], "reopened once");
}

/// Everything session `id` was typed since it started, `rounds` later.
async fn typed(a: &support::goals::Anvil, id: &str) -> String {
    rounds().await;
    screen(&a.base, id).await
}

/// Everything on session `id`'s screen now.
async fn screen(base: &str, id: &str) -> String {
    let mut s = view(base, id).await;
    type_in(&mut s, "the-end\r").await;
    read_until(&mut s, "the-end").await
}

/// Where a purpose session's Claude Code keeps its logs, beside the database.
const ANVILS_LOGS: &str = "cli/claude/projects/test";

/// A folder of its own among the reader's Claude Code logs, where an ordinary session writes: it runs their setup.
/// Removed when dropped.
fn readers_logs() -> tempfile::TempDir {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) if !dir.is_empty() => dir.into(),
        _ => dirs::home_dir().unwrap().join(".claude"),
    };
    let projects = config.join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    tempfile::Builder::new()
        .prefix("anvil-test-")
        .tempdir_in(projects)
        .unwrap()
}

/// Claude Code's log of session `id` in `folder`: cut off in a tool call when `mid_turn`, else its turn over.
fn log_turn(folder: &std::path::Path, id: &str, mid_turn: bool) {
    let (stop, part) = match mid_turn {
        true => (
            "tool_use",
            json!({ "type": "tool_use", "name": "Read", "input": {} }),
        ),
        false => ("end_turn", json!({ "type": "text", "text": "Done." })),
    };
    let entry = json!({ "type": "assistant", "timestamp": "2026-12-29T10:00:00.000Z",
        "message": { "role": "assistant", "stop_reason": stop, "content": [part] } });
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join(format!("{id}.jsonl")), format!("{entry}\n")).unwrap();
}

/// What the last Anvil left as the Mac went down: its database, in `mode`, and the socket file of a helper that is gone.
async fn after_a_restart(mode: &str) -> (tempfile::TempDir, sqlx::SqlitePool) {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    // Dropped, a listener leaves its file, and connecting to it is refused.
    drop(std::os::unix::net::UnixListener::bind(dir.path().join("pty.sock")).unwrap());
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let commands = json!({ "claude": FAKE, "pi": FAKE }).to_string();
    for (key, value) in [("terminals", commands.as_str()), ("mode", mode)] {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
    }
    (dir, pool)
}

/// A session's row, still open: nothing recorded its end.
async fn left_open(
    pool: &sqlx::SqlitePool,
    cwd: &std::path::Path,
    id: &str,
    kind: &str,
    purpose: &str,
    state: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms, purpose, state) \
         VALUES (?, ?, ?, '[]', ?, 1, ?, ?)",
    )
    .bind(id)
    .bind(kind)
    .bind(cwd.to_str().unwrap())
    .bind(if kind == "shell" { "" } else { id })
    .bind(purpose)
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
}

/// ANVIL-476: the Mac restarted. What ran reopens, and only what was mid-turn is told to continue, never the repository
/// session. A shell, and what the reader had stopped or paused, stay down.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_helper_reopens_what_ran_when_anvil_starts() {
    pty_or_skip!();
    let (dir, pool) = after_a_restart("assistant").await;
    let (anvils, readers) = (dir.path().join(ANVILS_LOGS), readers_logs());
    let running = Some("running");
    for (id, kind, purpose, state) in [
        ("work-busy", "claude", "work", running),
        ("work-idle", "claude", "work", running),
        ("repo-busy", "claude", "repo", running),
        ("own-busy", "claude", "", None),
        ("own-idle", "claude", "", None),
        ("pi-busy", "pi", "", None),
        ("shell", "shell", "", None),
        ("stopped", "claude", "", None),
        ("paused", "claude", "work", Some("paused")),
    ] {
        left_open(&pool, dir.path(), id, kind, purpose, state).await;
    }
    for (folder, id, mid_turn) in [
        (anvils.as_path(), "work-busy", true),
        (&anvils, "work-idle", false),
        (&anvils, "paused", true),
        (readers.path(), "repo-busy", true),
        (readers.path(), "own-busy", true),
        (readers.path(), "own-idle", false),
        (readers.path(), "stopped", true),
    ] {
        log_turn(folder, id, mid_turn);
    }
    // pi told Anvil where its conversation is.
    let pi = dir.path().join("elsewhere_pi-busy.jsonl");
    let header = json!({ "type": "session", "version": 3, "id": "pi-busy" });
    let user = json!({ "type": "message", "timestamp": "2026-12-29T10:00:00.000Z",
        "message": { "role": "user", "content": [{ "type": "text", "text": "Go on." }] } });
    std::fs::write(&pi, format!("{header}\n{user}\n")).unwrap();
    sqlx::query("UPDATE terminals SET agent_session_file = ? WHERE id = 'pi-busy'")
        .bind(pi.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    // Still to be typed as the Mac went down, for a turn that has ended since.
    sqlx::query("UPDATE terminals SET wake = 'continue' WHERE id = 'own-idle'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE terminals SET ended_ms = 2 WHERE id = 'stopped'")
        .execute(&pool)
        .await
        .unwrap();

    let base = serve(&dir.path().join("anvil.db")).await;
    let ran = [
        ("work-busy", true),
        ("work-idle", false),
        ("repo-busy", false),
        ("own-busy", true),
        ("own-idle", false),
        ("pi-busy", true),
    ];
    for (id, _) in ran {
        // Not the open row as it was left, which shows running until the first round.
        session_until(&base, id, |s| {
            s["running"] == true && s["startedAt"] != "1970-01-01T00:00:00.001Z"
        })
        .await;
    }
    rounds().await;
    for (id, told) in ran {
        let got = screen(&base, id).await;
        assert_eq!(got.contains("continue"), told, "{id}: {got}");
    }
    for id in ["shell", "stopped", "paused"] {
        let s = session_until(&base, id, |_| true).await;
        assert!(
            s["endedAt"].is_string() && s.get("running").is_none(),
            "{s}"
        );
    }
    let s = session_until(&base, "paused", |_| true).await;
    assert_eq!(s["state"], "paused");
}

/// ANVIL-476: the Mac restarted in Quiet mode, with another session paused by the queue's Stop: each stays down until
/// what holds it lets go, then goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_helper_reopens_nothing_until_quiet_mode_and_the_queue_let_go() {
    pty_or_skip!();
    let (dir, pool) = after_a_restart("quiet").await;
    let (anvils, readers) = (dir.path().join(ANVILS_LOGS), readers_logs());
    for (id, purpose, state) in [
        ("quiet-work", "work", Some("running")),
        ("quiet-own", "", None),
        ("held", "work", Some("paused")),
    ] {
        left_open(&pool, dir.path(), id, "claude", purpose, state).await;
    }
    log_turn(&anvils, "quiet-work", true);
    log_turn(readers.path(), "quiet-own", true);
    // Stop's marks; the Mac went down before its exit was recorded.
    sqlx::query(
        "UPDATE terminals SET reopen = 1, queue_held = 1, was_working = 1 WHERE id = 'held'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let (base, _, terminals, _) = support::serve_with(&dir.path().join("anvil.db"), None).await;
    let down = async |id: &str| {
        let s = session_until(&base, id, |_| true).await;
        assert!(
            s["endedAt"].is_string() && s.get("running").is_none(),
            "{s}"
        );
    };
    rounds().await;
    for id in ["quiet-work", "quiet-own", "held"] {
        down(id).await;
    }
    let (status, r) = call(
        &base,
        "SettingsService/SetMode",
        json!({ "mode": "MODE_ASSISTANT" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    for id in ["quiet-work", "quiet-own"] {
        until_resumed(&base, id).await;
    }
    rounds().await;
    for id in ["quiet-work", "quiet-own"] {
        let got = screen(&base, id).await;
        assert!(got.contains("continue"), "{id}: {got}");
    }
    down("held").await;
    terminals.queue_resume(vec!["held".into()]).await.unwrap();
    until_resumed(&base, "held").await;
    rounds().await;
    assert!(screen(&base, "held").await.contains("continue"));
}

/// ANVIL-318: back from Quiet mode, only a session that was mid-turn is told to continue, purpose or ordinary, and never
/// the reader's repository session. A line that waited for a session already is still typed, with `continue` or without.
#[tokio::test(flavor = "multi_thread")]
async fn anvil_pause_types_continue_only_into_a_session_that_was_working() {
    use crate::stalled_model::claude_tool_running;
    pty_or_skip!();
    let a = paused_setup().await;
    let cwd = a.work.path();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(cwd)
        .status();
    assert!(git.unwrap().success());
    let (working, idle) = (
        start_work(&a.terminals, cwd).await,
        start_work(&a.terminals, cwd).await,
    );
    let ordinary = start(&a.base, cwd, "hello").await;
    let repo = support::goals::start(&a, cwd, "repo").await;
    let all = [&working, &idle, &ordinary, &repo];
    for id in all {
        read_until(&mut view(&a.base, id).await, "ready").await;
    }
    let now = chrono::Utc::now().timestamp_millis();
    claude_tool_running(&a, &working, now);
    let readers = readers_logs();
    log_turn(readers.path(), &ordinary, true);
    log_turn(readers.path(), &repo, true);

    // Unsent text holds the line back, so it is still waiting when the pause comes.
    for id in [&working, &idle] {
        let mut s = view(&a.base, id).await;
        type_in(&mut s, "half").await;
        // Nothing echoes it: time for the text to reach the session.
        tokio::time::sleep(Duration::from_millis(500)).await;
        a.terminals.wake(id, "[Anvil] kept.").await.unwrap();
    }
    set_mode(&a, "MODE_QUIET").await;
    for id in [&working, &idle] {
        paused(&a, id).await;
    }
    set_mode(&a, "MODE_ASSISTANT").await;
    for id in all {
        until_resumed(&a.base, id).await;
    }
    let got = typed(&a, &working).await;
    assert!(got.contains("continue [Anvil] kept."), "{got}");
    let got = typed(&a, &idle).await;
    assert!(
        got.contains("[Anvil] kept.") && !got.contains("continue"),
        "{got}"
    );
    assert!(typed(&a, &ordinary).await.contains("continue"));
    assert!(!typed(&a, &repo).await.contains("continue"));
}

/// ANVIL-318: a session the queue's Stop and Quiet mode both hold reopens when the second lets go, whichever that is.
#[tokio::test(flavor = "multi_thread")]
async fn anvil_pause_needs_both_the_queue_and_quiet_mode_to_let_go() {
    pty_or_skip!();
    let a = paused_setup().await;
    let id = start_work(&a.terminals, a.work.path()).await;
    let ids = || vec![id.clone()];
    let stays = async || {
        rounds().await;
        let s = session_until(&a.base, &id, |_| true).await;
        assert!(s["state"] == "paused" && s.get("running").is_none(), "{s}");
    };
    // Quiet mode lets go first.
    a.terminals.queue_pause(ids()).await.unwrap();
    paused(&a, &id).await;
    set_mode(&a, "MODE_QUIET").await;
    set_mode(&a, "MODE_ASSISTANT").await;
    stays().await;
    a.terminals.queue_resume(ids()).await.unwrap();
    until_resumed(&a.base, &id).await;
    // The queue lets go first.
    set_mode(&a, "MODE_QUIET").await;
    paused(&a, &id).await;
    a.terminals.queue_pause(ids()).await.unwrap();
    a.terminals.queue_resume(ids()).await.unwrap();
    stays().await;
    set_mode(&a, "MODE_ASSISTANT").await;
    until_resumed(&a.base, &id).await;
}

/// ANVIL-318: a line for a session at rest waits while the queue's Stop holds it, and wakes it after Start.
#[tokio::test(flavor = "multi_thread")]
async fn a_resting_session_is_not_woken_while_the_queue_is_stopped() {
    pty_or_skip!();
    let a = paused_setup().await;
    let id = start_work(&a.terminals, a.work.path()).await;
    read_until(&mut view(&a.base, &id).await, "ready").await;
    assert!(a.terminals.rest(&id).await.unwrap());
    a.terminals.queue_pause(vec![id.clone()]).await.unwrap();
    a.terminals.wake(&id, "[Anvil] CI failed.").await.unwrap();
    rounds().await;
    let s = session_until(&a.base, &id, |_| true).await;
    assert!(
        s["state"] == "awaiting" && s.get("running").is_none(),
        "{s}"
    );
    a.terminals.queue_resume(vec![id.clone()]).await.unwrap();
    let got = typed(&a, &id).await;
    assert!(
        got.contains("[Anvil] CI failed.") && !got.contains("continue"),
        "{got}"
    );
}

/// ANVIL-318: neither Start nor Assistant mode reopens what the reader paused, before Anvil's pause or after a Resume.
#[tokio::test(flavor = "multi_thread")]
async fn anvil_pause_leaves_what_the_reader_paused() {
    pty_or_skip!();
    let a = paused_setup().await;
    let (before, after) = (
        start_work(&a.terminals, a.work.path()).await,
        start_work(&a.terminals, a.work.path()).await,
    );
    let ids = || vec![before.clone(), after.clone()];
    let press = async |what: &str, id: &str| {
        a.ok(&format!("TerminalService/{what}"), json!({ "id": id }))
            .await;
    };
    press("PauseSession", &before).await;
    a.terminals.queue_pause(ids()).await.unwrap();
    for id in [&before, &after] {
        paused(&a, id).await;
    }
    press("ResumeSession", &after).await;
    until_resumed(&a.base, &after).await;
    press("PauseSession", &after).await;
    paused(&a, &after).await;

    set_mode(&a, "MODE_QUIET").await;
    set_mode(&a, "MODE_ASSISTANT").await;
    a.terminals.queue_resume(ids()).await.unwrap();
    rounds().await;
    for id in [&before, &after] {
        let s = session_until(&a.base, id, |_| true).await;
        assert!(s["state"] == "paused" && s.get("running").is_none(), "{s}");
    }
}

/// ANVIL-318: a review the queue's Stop holds doesn't get its turn when it comes, only once Start lets go.
#[tokio::test(flavor = "multi_thread")]
async fn anvil_pause_keeps_a_waiting_review_from_its_turn() {
    use anvil_server::local::terminals::{Driver, Purpose, StartSession};
    pty_or_skip!();
    let a = paused_setup().await;
    let review = async || {
        a.terminals
            .start_session(StartSession {
                kind: "claude".into(),
                cwd: a.work.path().display().to_string(),
                prompt: "review it".into(),
                command: FAKE.into(),
                model: String::new(),
                size: (100, 30),
                purpose: Purpose::Review,
                driver: Driver::Unattended,
                issue_type: String::new(),
                resume: String::new(),
            })
            .await
            .unwrap()
            .id
    };
    let (first, second) = (review().await, review().await);
    let waits = |s: &Value| s["state"] == "waiting";
    session_until(&a.base, &second, waits).await;
    a.terminals.queue_pause(vec![second.clone()]).await.unwrap();
    a.terminals.end(&first, "closed").await.unwrap();
    rounds().await;
    let s = session_until(&a.base, &second, |_| true).await;
    assert!(waits(&s), "{s}");
    a.terminals
        .queue_resume(vec![second.clone()])
        .await
        .unwrap();
    session_until(&a.base, &second, |s| s["state"] == "running").await;
}

/// An agent CLI stand-in that prints `size:<cols>x<rows>` whenever its terminal is resized.
const SIZED: &str = concat!(
    "node \"",
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-cli/fake-cli.mjs\""
);

/// A session of `SIZED` started at 100×30, in a fresh Anvil.
async fn sized() -> (tempfile::TempDir, String, String) {
    let (dir, base) = setup().await;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": SIZED } } }),
    )
    .await;
    assert_eq!(status, 200);
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "ready").await;
    (dir, base, id)
}

/// Says something of a view, as its page does.
async fn say(s: &mut Socket, what: Value) {
    s.send(Message::Text(what.to_string().into()))
        .await
        .unwrap();
}

/// Reads until the view is told this size and gets the screen drawn anew at it; returns all output on the way.
async fn drawn_at(s: &mut Socket, size: (u16, u16), in_charge: bool) -> String {
    let want = (json!([size.0, size.1]), json!(in_charge));
    let mut seen = String::new();
    let mut told = false;
    let read = async {
        while let Some(Ok(m)) = s.next().await {
            match m {
                Message::Text(t) => {
                    let mut t: Value = serde_json::from_str(&t).unwrap();
                    told = (t["size"].take(), t["inCharge"].take()) == want;
                }
                Message::Binary(b) => {
                    seen.push_str(&String::from_utf8_lossy(&b));
                    if told && b.starts_with(b"\x1bc") {
                        return;
                    }
                }
                _ => {}
            }
        }
        panic!("the view closed");
    };
    if tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .is_err()
    {
        panic!("never drawn at {want:?}; saw {seen:?}");
    }
    seen
}

/// `drawn_at`, for a view in charge, and the CLI has said that its terminal has this size: in the screen, or after it.
async fn resized_to(s: &mut Socket, cols: u16, rows: u16) {
    let seen = drawn_at(s, (cols, rows), true).await;
    let said = format!("size:{cols}x{rows}");
    if !seen.contains(&said) {
        read_until(s, &said).await;
    }
}

/// What the view is told, and what its session prints, in the next second.
async fn within_a_second(s: &mut Socket) -> (Vec<Value>, String) {
    let (mut told, mut seen) = (vec![], String::new());
    let until = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Ok(Some(Ok(m))) = tokio::time::timeout_at(until, s.next()).await {
        match m {
            Message::Text(t) => told.push(serde_json::from_str(&t).unwrap()),
            Message::Binary(b) => seen.push_str(&String::from_utf8_lossy(&b)),
            _ => {}
        }
    }
    (told, seen)
}

#[tokio::test]
async fn the_view_used_last_sets_the_sessions_size() {
    pty_or_skip!();
    let (_dir, base, id) = sized().await;
    let mut mac = view(&base, &id).await;
    say(&mut mac, json!({ "resize": [200, 50], "used": true })).await;
    resized_to(&mut mac, 200, 50).await;

    // Opened on the phone: both get its size.
    let mut phone = view(&base, &id).await;
    say(&mut phone, json!({ "resize": [53, 20], "used": true })).await;
    resized_to(&mut phone, 53, 20).await;
    drawn_at(&mut mac, (53, 20), false).await;
    within_a_second(&mut mac).await;

    // The Mac's window changes, and its terminal answers a program by itself: neither is the reader's act.
    say(&mut mac, json!({ "resize": [180, 40] })).await;
    mac.send(Message::Binary(b"\x1b[0n".to_vec().into()))
        .await
        .unwrap();
    let (told, seen) = within_a_second(&mut phone).await;
    assert!(
        told.is_empty() && !seen.contains("size:"),
        "{told:?} {seen:?}"
    );

    // A click there: the session gets the size its window has now.
    say(&mut mac, json!({ "used": true })).await;
    resized_to(&mut mac, 180, 40).await;
    drawn_at(&mut phone, (180, 40), false).await;

    // Its window changes while it is in charge: the session follows.
    say(&mut mac, json!({ "resize": [170, 40] })).await;
    drawn_at(&mut phone, (170, 40), false).await;

    // A size no terminal has changes nothing.
    say(&mut mac, json!({ "resize": [0, 0] })).await;
    let (told, _) = within_a_second(&mut phone).await;
    assert!(told.is_empty(), "{told:?}");
}

#[tokio::test]
async fn a_view_is_told_how_much_of_its_input_was_passed_on() {
    pty_or_skip!();
    let (_dir, base, id) = sized().await;
    let mut s = view(&base, &id).await;
    say(&mut s, json!({ "resize": [100, 30], "used": true })).await;
    let (told, _) = within_a_second(&mut s).await;
    assert_eq!(told.last().unwrap()["received"], 0, "{told:?}");

    type_in(&mut s, "a").await;
    say(&mut s, json!({ "used": true })).await;
    type_in(&mut s, "bc").await;
    let (told, _) = within_a_second(&mut s).await;
    let received: Vec<_> = told.iter().map(|t| t["received"].clone()).collect();
    assert_eq!(received, [1, 2], "inputs, not bytes or sizes: {told:?}");

    // It goes on counting where the view is drawn anew.
    say(&mut s, json!({ "resize": [90, 25] })).await;
    drawn_at(&mut s, (90, 25), true).await;
    type_in(&mut s, "d").await;
    let (told, _) = within_a_second(&mut s).await;
    let want = json!({ "size": [90, 25], "inCharge": true, "received": 3 });
    assert_eq!(told, [want]);

    // Each view hears of its own.
    let mut other = view(&base, &id).await;
    say(&mut other, json!({ "resize": [90, 25] })).await;
    let (told, _) = within_a_second(&mut other).await;
    assert_eq!(told.last().unwrap()["received"], 0, "{told:?}");
}

#[tokio::test]
async fn a_view_that_leaves_gives_the_size_back_to_the_one_used_before() {
    pty_or_skip!();
    let (_dir, base, id) = sized().await;
    let mut mac = view(&base, &id).await;
    say(&mut mac, json!({ "resize": [200, 50], "used": true })).await;
    drawn_at(&mut mac, (200, 50), true).await;
    let mut tab = view(&base, &id).await;
    say(&mut tab, json!({ "resize": [90, 25] })).await;
    drawn_at(&mut tab, (200, 50), false).await;

    let phone = async || {
        let mut phone = view(&base, &id).await;
        say(&mut phone, json!({ "resize": [53, 20], "used": true })).await;
        drawn_at(&mut phone, (53, 20), true).await;
        phone
    };
    // Closed as its page closes it.
    let mut closed = phone().await;
    drawn_at(&mut mac, (53, 20), false).await;
    closed.close(None).await.unwrap();
    drawn_at(&mut mac, (200, 50), true).await;

    // Its connection drops with no goodbye.
    let dropped = phone().await;
    drawn_at(&mut mac, (53, 20), false).await;
    drop(dropped);
    drawn_at(&mut mac, (200, 50), true).await;

    // A locked phone: its connection stays, and nothing answers on it.
    let locked = phone().await;
    drawn_at(&mut mac, (53, 20), false).await;
    drawn_at(&mut mac, (200, 50), true).await;
    drop(locked);

    // One that isn't in charge leaves: nothing changes. The last one leaves: the session keeps its size.
    drop(tab);
    let (told, _) = within_a_second(&mut mac).await;
    assert!(told.is_empty(), "{told:?}");
    drop(mac);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut late = view(&base, &id).await;
    say(&mut late, json!({ "resize": [90, 25] })).await;
    drawn_at(&mut late, (200, 50), false).await;
}

#[tokio::test]
async fn after_a_restart_a_view_not_in_charge_is_told_the_sessions_size() {
    pty_or_skip!();
    let (dir, base, id) = sized().await;
    let mut phone = view(&base, &id).await;
    say(&mut phone, json!({ "resize": [53, 20], "used": true })).await;
    resized_to(&mut phone, 53, 20).await;
    drop(phone);

    // The Mac's page, not in charge before, connects first.
    let again = serve(&dir.path().join("anvil.db")).await;
    list_until(&again, |l| l.len() == 1 && l[0]["running"] == true).await;
    let mut mac = view(&again, &id).await;
    say(&mut mac, json!({ "resize": [200, 50] })).await;
    drawn_at(&mut mac, (53, 20), false).await;
    let (told, seen) = within_a_second(&mut mac).await;
    assert!(
        told.is_empty() && !seen.contains("size:"),
        "{told:?} {seen:?}"
    );

    // The phone comes back, in charge as it was; then it leaves, and the Mac gets its size.
    let mut phone = view(&again, &id).await;
    say(&mut phone, json!({ "resize": [53, 20], "used": true })).await;
    drawn_at(&mut phone, (53, 20), true).await;
    drop(phone);
    drawn_at(&mut mac, (200, 50), true).await;
}

/// A session whose row has no size (from before sizes were stored) takes the first view's, used or not.
#[tokio::test]
async fn a_session_with_no_stored_size_takes_the_first_views() {
    pty_or_skip!();
    let (dir, base, id) = sized().await;
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    sqlx::query("UPDATE terminals SET cols = NULL, rows = NULL WHERE id = ?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut first = view(&base, &id).await;
    say(&mut first, json!({ "resize": [120, 40] })).await;
    resized_to(&mut first, 120, 40).await;
}

/// Keys that come in a burst (a paste, dictation) while the session changes size all arrive, in order. The CLI prints all
/// the time: a helper's view that is left while it writes drops the keys it hasn't read, so the server must see them taken before it takes a new view.
#[tokio::test]
async fn keys_typed_across_a_resize_arrive_in_order() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand":
            "sh -c 'stty raw -echo; while printf \"busy\\n\"; do :; done & head -c 20000 > typed; exec cat' busy" } } }),
    )
    .await;
    assert_eq!(status, 200);
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "busy").await;
    let (mut keys, mut output) = s.split();
    tokio::spawn(async move { while let Some(Ok(_)) = output.next().await {} });
    let typed: String = (10000..14000).map(|i| i.to_string()).collect();
    for (i, key) in typed.chars().enumerate() {
        if i % 500 == 0 {
            let resize = json!({ "resize": [80 + i / 500, 24], "used": true });
            keys.send(Message::Text(resize.to_string().into()))
                .await
                .unwrap();
        }
        keys.send(Message::Binary(key.to_string().into_bytes().into()))
            .await
            .unwrap();
    }
    let file = dir.path().join("typed");
    until("every key", || {
        std::fs::read_to_string(&file).is_ok_and(|l| l.len() == typed.len())
    })
    .await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), typed);
}

/// A paste bigger than a socket holds, into a CLI that prints all the time: Anvil reads what is printed while it hands
/// the paste over, or it and the helper would each wait for the other to read, for good.
#[tokio::test]
async fn a_big_paste_into_a_busy_session_arrives() {
    pty_or_skip!();
    let (dir, base) = setup().await;
    let typed = "0123456789".repeat(100_000);
    let cli = format!(
        "sh -c 'stty raw -echo; while printf \"busy\\n\"; do :; done & head -c {} > typed; exec cat' busy",
        typed.len()
    );
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": cli } } }),
    )
    .await;
    assert_eq!(status, 200);
    let id = start(&base, dir.path(), "").await;
    let mut s = view(&base, &id).await;
    read_until(&mut s, "busy").await;
    let (mut keys, mut output) = s.split();
    tokio::spawn(async move { while let Some(Ok(_)) = output.next().await {} });
    keys.send(Message::Binary(typed.clone().into_bytes().into()))
        .await
        .unwrap();
    let file = dir.path().join("typed");
    until("the whole paste", || {
        std::fs::read_to_string(&file).is_ok_and(|l| l == typed)
    })
    .await;
}

/// Anvil refuses a helper of another version until the reader restarts it, which stops every session: so an update
/// that changes these lines stops what runs. A change here must be worth that, and raises `PROTOCOL`.
#[test]
fn the_session_helpers_protocol_is_unchanged() {
    use anvil_server::local::pty::{In, Out, PROTOCOL, Request};
    assert_eq!(PROTOCOL, 3);
    fn line(v: &impl serde::Serialize) -> String {
        serde_json::to_string(v).unwrap()
    }
    let id = || "s".to_owned();
    for (sent, want) in [
        (line(&Request::Hello), r#"{"op":"hello"}"#),
        (line(&Request::List), r#"{"op":"list"}"#),
        (
            line(&Request::Spawn {
                id: id(),
                argv: vec!["sh".into()],
                cwd: "/".into(),
                cols: 80,
                rows: 24,
                env: vec![("A".into(), "b".into())],
            }),
            r#"{"op":"spawn","id":"s","argv":["sh"],"cwd":"/","cols":80,"rows":24,"env":[["A","b"]]}"#,
        ),
        (
            line(&Request::Kill { id: id() }),
            r#"{"op":"kill","id":"s"}"#,
        ),
        (line(&Request::KillAll), r#"{"op":"killAll"}"#),
        (
            line(&Request::Seen { id: id() }),
            r#"{"op":"seen","id":"s"}"#,
        ),
        (
            line(&Request::TypeLine {
                id: id(),
                line: "hi".into(),
            }),
            r#"{"op":"typeLine","id":"s","line":"hi"}"#,
        ),
        (
            line(&Request::Attach {
                id: id(),
                size: Some((53, 20)),
            }),
            r#"{"op":"attach","id":"s","size":[53,20]}"#,
        ),
        (line(&Request::Shutdown), r#"{"op":"shutdown"}"#),
        (line(&Out { out: "eA==".into() }), r#"{"out":"eA=="}"#),
        (
            line(&In {
                input: Some("eA==".into()),
                resize: None,
            }),
            r#"{"input":"eA=="}"#,
        ),
        (
            line(&In {
                input: None,
                resize: Some((53, 20)),
            }),
            r#"{"resize":[53,20]}"#,
        ),
    ] {
        assert_eq!(sent, want);
    }
}

/// The list never waits for the goals server. Until that has answered, a goal's session can't be closed and an ended
/// one isn't said to be over; what it answered stays while it is down; and an answer that says nothing new sends nothing.
#[tokio::test]
async fn sessions_are_listed_while_the_goals_server_is_down() {
    use anvil_server::local::{goals, inbox, issues, ledger, proposals, terminals};
    use anvil_server::otp::{Handle, Root};
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let cwd = dir.path().to_str().unwrap();
    let session = async |id: &str, purpose: &str, state: &str| {
        sqlx::query(
            "INSERT INTO terminals (id, kind, cwd, argv, agent_session_id, started_ms, ended_ms, purpose, state) \
             VALUES (?, 'claude', ?, '[]', ?, 1, 2, ?, ?)",
        )
        .bind(id)
        .bind(cwd)
        .bind(id)
        .bind(purpose)
        .bind(state)
        .execute(&pool)
        .await
        .unwrap();
    };
    session("finished", "work", "paused").await;
    session("goes-on", "work", "closed").await;
    session("over", "work", "closed").await;
    session("issue-open", "issue", "paused").await;
    session("issue-ended", "issue", "closed").await;
    for q in [
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
         VALUES ('i', '/repo', 'issue-open', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0), \
         ('j', '/repo', 'issue-ended', 'claude', 'T', 'B', 'saved', 'open', 0, 0)",
        "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) VALUES \
         ('g', 'i', 'goes-on', 't', 'T', '/repo', 'claude', 'ready', 0, 0), \
         ('d', 'i', 'over', 'd', 'T', '/repo', 'claude', 'done', 0, 0)",
        "INSERT INTO goal_groups (goal_id, n, title, state, session_id, finished_head) \
         VALUES ('g', 1, 'One', 'running', 'finished', 'h')",
        "INSERT INTO goal_steps (goal_id, group_n, id, text, done_ms) VALUES ('g', 1, '1.1', 'Do', 1)",
    ] {
        sqlx::query(q).execute(&pool).await.unwrap();
    }
    let (board, ledger) = (proposals::Board::default(), ledger::Ledger::default());
    let of_goals = goals::Goals::new(board.clone(), ledger.clone());
    let list = terminals::Terminals::new(pool.clone()).unwrap();
    let mut seen = list.watch();
    let _terminals = Root::start(
        anvil_server::ROOT_FLAGS,
        vec![list.child_spec(of_goals.clone())],
    )
    .await
    .unwrap();
    let of = |l: &anvil_server::proto::anvil::v1::WatchTerminalsResponse, id: &str| {
        l.sessions.iter().find(|s| s.id == id).unwrap().clone()
    };
    let wait = Duration::from_secs(10);

    let now = tokio::time::timeout(wait, seen.wait_for(|l| l.sessions.len() == 5))
        .await
        .expect("listed without the goals")
        .unwrap()
        .clone();
    assert!(!of(&now, "finished").can_close, "nothing says it may close");
    assert!(of(&now, "issue-open").can_close, "its issue is saved");
    assert!(!of(&now, "issue-ended").can_close, "it has ended already");
    for id in ["goes-on", "over"] {
        assert!(of(&now, id).resumable, "nothing says {id} is over");
    }

    let mut goals_root = Root::start(
        anvil_server::ROOT_FLAGS,
        vec![of_goals.child_spec(
            pool.clone(),
            list.clone(),
            issues::Issues::new(board, ledger),
            inbox::Inbox::default(),
            Handle::new(),
            Handle::new(),
            anvil_server::review::queue::system_clock(),
            Handle::new(),
            Handle::new(),
        )],
    )
    .await
    .unwrap();
    let told = tokio::time::timeout(
        wait,
        seen.wait_for(|l| !of(l, "finished").goal_id.is_empty()),
    )
    .await
    .expect("the goals are asked once they run")
    .unwrap()
    .clone();
    let finished = of(&told, "finished");
    assert!(finished.can_close);
    assert_eq!(
        (
            finished.title.as_str(),
            finished.goal_id.as_str(),
            finished.repo.as_str()
        ),
        ("Work: T", "g", "/repo")
    );
    assert_eq!((finished.group, finished.steps.len()), (1, 1));
    assert!(of(&told, "goes-on").resumable);
    assert!(!of(&told, "over").resumable, "its goal is done");

    // Two rounds of the list and its question, with nothing new.
    seen.borrow_and_update();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!seen.has_changed().unwrap(), "an idle list is sent again");

    goals_root.shutdown().await;
    session("new", "work", "closed").await;
    let down = tokio::time::timeout(wait, seen.wait_for(|l| l.sessions.len() == 6))
        .await
        .expect("listed while the goals are down")
        .unwrap()
        .clone();
    for id in ["finished", "goes-on", "over"] {
        assert_eq!(of(&down, id), of(&told, id), "what the goals said stays");
    }
    assert!(of(&down, "new").resumable, "nothing says it is over");
}
