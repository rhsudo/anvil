//! Tauri group 2: `anvil_server::ipc`, the app's in-memory way to the API, without Tauri.

use crate::support;

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anvil_server::ipc::{Frame, Ipc, Request, TerminalViews};
use anvil_server::local::terminals::{Control, Input};
use axum::body::{Body, Bytes};
use serde_json::{Value, json};
use support::*;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

fn fetch(
    ipc: &Ipc,
    id: u64,
    path: &str,
    content_type: &str,
    body: Vec<u8>,
) -> UnboundedReceiver<Frame> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    ipc.fetch(
        id,
        Request {
            method: "POST".into(),
            path: path.into(),
            headers: vec![("content-type".into(), content_type.into())],
            body,
        },
        move |frame| tx.send(frame).is_ok(),
    );
    rx
}

fn unary(ipc: &Ipc, id: u64, method: &str, body: Value) -> UnboundedReceiver<Frame> {
    let path = format!("/api/anvil.v1.{method}");
    fetch(
        ipc,
        id,
        &path,
        "application/json",
        body.to_string().into_bytes(),
    )
}

/// A server stream: the request in a Connect envelope.
fn stream(ipc: &Ipc, id: u64, method: &str, body: Value) -> UnboundedReceiver<Frame> {
    let json = body.to_string().into_bytes();
    let mut envelope = vec![0u8];
    envelope.extend((json.len() as u32).to_be_bytes());
    envelope.extend(json);
    let path = format!("/api/anvil.v1.{method}");
    fetch(ipc, id, &path, "application/connect+json", envelope)
}

async fn next(rx: &mut UnboundedReceiver<Frame>) -> Frame {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("a frame in time")
        .expect("the call still runs")
}

async fn head(rx: &mut UnboundedReceiver<Frame>) -> u16 {
    match next(rx).await {
        Frame::Head { status, .. } => status,
        other => panic!("expected the head, got {other:?}"),
    }
}

async fn chunk(rx: &mut UnboundedReceiver<Frame>) -> Bytes {
    match next(rx).await {
        Frame::Chunk(bytes) => bytes,
        other => panic!("expected a chunk, got {other:?}"),
    }
}

async fn anvil_at(dir: &tempfile::TempDir) -> (Anvil, Ipc) {
    let (now, _) = clock(1_795_000_000_000);
    let a = anvil(&dir.path().join("a.db"), now).await;
    let ipc = Ipc::new(anvil_server::app(&a.actors));
    (a, ipc)
}

#[tokio::test]
async fn unary_answers_as_http_does_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let (a, ipc) = anvil_at(&dir).await;
    let mut rx = unary(&ipc, 1, "SettingsService/GetSettings", json!({}));
    let status = head(&mut rx).await;
    let mut body = vec![];
    loop {
        match next(&mut rx).await {
            Frame::Chunk(bytes) => body.extend_from_slice(&bytes),
            Frame::End => break,
            other => panic!("expected a chunk or the end, got {other:?}"),
        }
    }
    let http = reqwest::Client::new()
        .post(format!(
            "{}/api/anvil.v1.SettingsService/GetSettings",
            a.base
        ))
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(status, http.status().as_u16());
    assert_eq!(body, http.bytes().await.unwrap().to_vec());
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn stream_frames_arrive_as_the_server_pushes() {
    let dir = tempfile::tempdir().unwrap();
    let (a, ipc) = anvil_at(&dir).await;
    let (forge, _) = start().await;
    let mut rx = stream(&ipc, 1, "QueueService/Watch", json!({}));
    assert_eq!(head(&mut rx).await, 200);
    chunk(&mut rx).await;
    // A change on the server reaches the open stream.
    a.sign_in(&forge).await;
    let pushed = chunk(&mut rx).await;
    assert!(!pushed.is_empty());
}

/// Counts response bodies dropped, as when a connection closes.
struct Dropped(Arc<AtomicUsize>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A router whose `/api/x` sends one chunk, then nothing until its body is dropped; and the count of dropped bodies.
fn endless() -> (Ipc, Arc<AtomicUsize>) {
    let dropped = Arc::new(AtomicUsize::new(0));
    let count = dropped.clone();
    let router = axum::Router::new().route(
        "/api/x",
        axum::routing::post(move || {
            let guard = Dropped(count.clone());
            let body = futures::stream::unfold((guard, false), |(guard, sent)| async move {
                if sent {
                    futures::future::pending::<()>().await;
                }
                Some((Ok::<_, Infallible>(Bytes::from_static(b"x")), (guard, true)))
            });
            async move { Body::from_stream(body) }
        }),
    );
    (Ipc::new(router), dropped)
}

async fn open(ipc: &Ipc, id: u64) -> UnboundedReceiver<Frame> {
    let mut rx = fetch(ipc, id, "/api/x", "application/json", vec![]);
    assert_eq!(head(&mut rx).await, 200);
    chunk(&mut rx).await;
    rx
}

async fn dropped_reaches(dropped: &AtomicUsize, n: usize) {
    timeout(Duration::from_secs(1), async {
        while dropped.load(Ordering::SeqCst) < n {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{n} bodies dropped within 1 s"));
}

#[tokio::test]
async fn cancel_drops_the_body_and_sends_nothing_more() {
    let (ipc, dropped) = endless();
    let mut rx = open(&ipc, 7).await;
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    ipc.cancel(7);
    dropped_reaches(&dropped, 1).await;
    assert!(
        timeout(Duration::from_secs(1), rx.recv())
            .await
            .unwrap()
            .is_none(),
        "no frame after cancel"
    );
}

#[tokio::test]
async fn cancel_a_reused_id_stops_the_call_it_replaces() {
    let (ipc, dropped) = endless();
    let mut old = open(&ipc, 7).await;
    // A reloaded page starts again from the same id.
    let mut new = open(&ipc, 7).await;
    dropped_reaches(&dropped, 1).await;
    assert!(
        timeout(Duration::from_secs(1), old.recv())
            .await
            .unwrap()
            .is_none(),
        "the old call ended"
    );
    // The new call is the one `cancel` reaches.
    ipc.cancel(7);
    dropped_reaches(&dropped, 2).await;
    assert!(new.recv().await.is_none());
}

#[tokio::test]
async fn many_streams_open_at_once_and_a_call_still_answers() {
    let dir = tempfile::tempdir().unwrap();
    let (_a, ipc) = anvil_at(&dir).await;
    let mut streams = vec![];
    for id in 0..8 {
        let mut rx = stream(&ipc, id, "QueueService/Watch", json!({}));
        assert_eq!(head(&mut rx).await, 200);
        chunk(&mut rx).await;
        streams.push(rx);
    }
    let mut rx = unary(&ipc, 100, "SettingsService/GetSettings", json!({}));
    let status = timeout(Duration::from_secs(1), head(&mut rx))
        .await
        .expect("answered within 1 s with eight streams open");
    assert_eq!(status, 200);
}

#[tokio::test]
async fn refuses_everything_but_the_api_and_logs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (_a, ipc) = anvil_at(&dir).await;
    for (id, path) in ["/mcp", "/hook/stop", "/terminal/x", "/api/../mcp", "/"]
        .into_iter()
        .enumerate()
    {
        let mut rx = fetch(&ipc, id as u64, path, "application/json", b"{}".to_vec());
        match next(&mut rx).await {
            Frame::Error(_) => {}
            other => panic!("{path}: expected a refusal, got {other:?}"),
        }
        assert!(
            rx.recv().await.is_none(),
            "{path}: nothing after the refusal"
        );
    }
    // No request or response, tokens included, is ever written out by the dispatch.
    let source = include_str!("../../src/ipc.rs");
    for writer in ["println!", "eprintln!", "log::", "tracing::", "dbg!"] {
        assert!(!source.contains(writer), "ipc.rs uses {writer}");
    }
}

/// An agent CLI stand-in that answers what is typed and reports each resize (tests/fake-cli).
// Quoted: the server splits the command like a shell, and the checkout's path may hold a space.
const FAKE_CLI: &str = concat!(
    "node \"",
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-cli/fake-cli.mjs\""
);

fn view(views: &TerminalViews, view: u64, session: &str) -> UnboundedReceiver<Frame> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    views.open(view, session.into(), move |frame| tx.send(frame).is_ok());
    rx
}

/// Reads output until it holds `want`, and returns all of it.
async fn screen_until(rx: &mut UnboundedReceiver<Frame>, want: &str) -> String {
    let mut seen = String::new();
    let read = async {
        while let Some(frame) = rx.recv().await {
            if let Frame::Chunk(bytes) = frame {
                seen.push_str(&String::from_utf8_lossy(&bytes));
                if seen.contains(want) {
                    return;
                }
            }
        }
    };
    if timeout(Duration::from_secs(10), read).await.is_err() {
        panic!("never saw {want:?} in {seen:?}");
    }
    seen
}

#[tokio::test]
async fn terminal_views_type_resize_close_and_redraw_without_a_token() {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = anvil_at(&dir).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE_CLI, "piCommand": FAKE_CLI } } }),
    )
    .await;
    let r = a
        .call(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": dir.path(), "prompt": "", "cols": 100, "rows": 30 }),
        )
        .await;
    let session = r["session"]["id"].as_str().unwrap().to_owned();
    let views = TerminalViews::new(a.actors.terminals.clone());

    let mut first = view(&views, 1, &session);
    assert_eq!(head(&mut first).await, 200);
    screen_until(&mut first, "ready").await;
    assert!(views.send(1, Input::Bytes(b"typed over ipc".to_vec())));
    screen_until(&mut first, "typed over ipc").await;
    assert!(views.send(
        1,
        Input::Control(Control {
            resize: Some((120, 40)),
            used: true
        })
    ));
    screen_until(&mut first, "size:120x40").await;

    // Closing the view ends it, and only it: the session runs on, and a new view redraws the screen.
    views.close(1);
    closes(&mut first).await;
    assert!(
        !views.send(1, Input::Bytes(b"x".to_vec())),
        "nothing reaches a closed view"
    );
    assert!(a.actors.terminals.running(&session).await);
    let mut second = view(&views, 2, &session);
    assert_eq!(head(&mut second).await, 200);
    screen_until(&mut second, "typed over ipc").await;

    // A reloaded page opens its view under the same id: the one it replaces ends.
    let mut third = view(&views, 2, &session);
    assert_eq!(head(&mut third).await, 200);
    closes(&mut second).await;
    assert!(views.send(2, Input::Bytes(b"to the new view".to_vec())));
    screen_until(&mut third, "to the new view").await;

    // The session ends: its view gets End.
    assert!(views.send(2, Input::Bytes(b"\rexit\r".to_vec())));
    ends(&mut third).await;
}

/// The helper outlives the Anvil that started it: one started with a bare PATH still finds the reader's programs.
#[tokio::test]
async fn terminal_a_session_gets_this_anvils_path_not_its_helpers() {
    let bin = env!("CARGO_BIN_EXE_anvil");
    anvil_server::local::terminals::use_helper_bin(bin);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("pty.sock");
    let mut helper = std::process::Command::new(bin)
        .arg("pty")
        .arg(&socket)
        .env("PATH", "/nowhere")
        .spawn()
        .unwrap();
    for _ in 0..500 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(socket.exists(), "the helper never listened");
    let (a, _) = anvil_at(&dir).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": "sh -c 'echo found; cat' sh" } } }),
    )
    .await;
    let r = a
        .call(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": dir.path(), "prompt": "", "cols": 100, "rows": 30 }),
        )
        .await;
    let session = r["session"]["id"].as_str().unwrap().to_owned();
    let views = TerminalViews::new(a.actors.terminals.clone());
    let mut rx = view(&views, 1, &session);
    assert_eq!(head(&mut rx).await, 200);
    screen_until(&mut rx, "found").await;
    assert!(
        helper.try_wait().unwrap().is_none(),
        "the session ran in the bare helper"
    );
    helper.kill().unwrap();
    helper.wait().unwrap();
}

/// Waits for the view's frames to stop: closed by the app, with no `End`.
async fn closes(rx: &mut UnboundedReceiver<Frame>) {
    let closed = timeout(Duration::from_secs(5), async {
        while let Some(frame) = rx.recv().await {
            if let Frame::End = frame {
                return false;
            }
        }
        true
    })
    .await;
    assert_eq!(closed.ok(), Some(true), "the view is closed, without End");
}

#[tokio::test]
async fn terminal_a_view_closed_while_still_attaching_never_opens() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = anvil_at(&dir).await;
    let views = TerminalViews::new(a.actors.terminals.clone());
    // Attaching asks the server whether the session runs; the page leaves before it answers.
    let mut rx = view(&views, 1, "no-such-session");
    views.close(1);
    let frames = timeout(Duration::from_secs(5), async {
        let mut frames = vec![];
        while let Some(frame) = rx.recv().await {
            frames.push(format!("{frame:?}"));
        }
        frames
    })
    .await
    .expect("the closed view's frames stop");
    assert!(frames.is_empty(), "{frames:?}");
}

/// Waits for the view's `End`: the page's "the view closed".
async fn ends(rx: &mut UnboundedReceiver<Frame>) {
    let ended = timeout(Duration::from_secs(5), async {
        while let Some(frame) = rx.recv().await {
            if let Frame::End = frame {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(ended.ok(), Some(true), "the view ends with End");
}

#[tokio::test]
async fn terminal_a_session_that_is_not_running_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = anvil_at(&dir).await;
    let views = TerminalViews::new(a.actors.terminals.clone());
    let mut rx = view(&views, 1, "no-such-session");
    match next(&mut rx).await {
        Frame::Error(message) => assert!(message.contains("not running"), "{message}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(rx.recv().await.is_none());
}

/// The app sends what Connect does; anything else a page names stops here (docs/decisions.md, "The app reaches the API
/// over IPC").
#[tokio::test]
async fn only_connects_own_headers_reach_the_router() {
    let echo = axum::Router::new().route(
        "/api/x",
        axum::routing::post(|headers: axum::http::HeaderMap| async move {
            let mut names: Vec<_> = headers.keys().map(|k| k.to_string()).collect();
            names.sort();
            names.join(" ")
        }),
    );
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let named = [
        "Content-Type",
        "Connect-Protocol-Version",
        "connect-timeout-ms",
        "cookie",
        "origin",
        "x-forwarded-proto",
        "host",
    ];
    Ipc::new(echo).fetch(
        1,
        Request {
            method: "POST".into(),
            path: "/api/x".into(),
            headers: named.map(|n| (n.into(), "1".into())).into(),
            body: vec![],
        },
        move |frame| tx.send(frame).is_ok(),
    );
    assert_eq!(head(&mut rx).await, 200);
    assert_eq!(
        chunk(&mut rx).await,
        "connect-protocol-version connect-timeout-ms content-type host"
    );
}
