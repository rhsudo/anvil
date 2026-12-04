//! Agent terminals (new: no donor test). Real PTYs running `sh` as a stand-in agent CLI (set through Settings, as a
//! reader would), viewed over the WebSocket the page uses.

mod support;

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{call, serve, stream};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

/// An agent CLI stand-in: prints the arguments it got and a marker, then prints back each line it is sent (`cat`,
/// with the PTY's echo off, which would show an escape as `^[`). So colours, the bell and the alternate screen
/// reach the screen when the test types them.
const FAKE: &str =
    r#"sh -c 'stty -echo; printf "argv:"; printf "%s|" "$@"; printf "\nready\n"; exec cat' fake"#;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn setup() -> (tempfile::TempDir, String) {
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

async fn view(base: &str, id: &str) -> Socket {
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

async fn type_in(s: &mut Socket, text: &str) {
    s.send(Message::Binary(text.as_bytes().to_vec().into()))
        .await
        .unwrap();
}

/// Waits for the session list to satisfy `ok`.
async fn list_until(base: &str, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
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

#[actix::test]
async fn the_socket_refuses_a_foreign_origin_and_a_missing_or_wrong_token() {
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

#[actix::test]
async fn an_agent_cli_gets_its_session_id_and_prompt_and_echoes_what_is_typed() {
    let (dir, base) = setup().await;
    let id = start(&base, dir.path(), "fix the bug").await;
    let mut s = view(&base, &id).await;
    let out = read_until(&mut s, "ready").await;
    assert!(
        out.contains(&format!("argv:--session-id|{id}|--|fix the bug|")),
        "{out:?}"
    );
    type_in(&mut s, "hello there\r").await;
    read_until(&mut s, "hello there").await;
}

#[actix::test]
async fn a_new_view_redraws_the_screen_and_two_views_both_see_output() {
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

#[actix::test]
async fn a_bell_wants_the_reader_until_they_look() {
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

#[actix::test]
async fn a_removed_folder_is_marked_and_the_session_keeps_running() {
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

#[actix::test]
async fn several_sessions_run_side_by_side_and_stop_all_ends_them() {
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

#[actix::test]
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

#[actix::test]
async fn an_ended_session_keeps_only_its_visible_screen() {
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
