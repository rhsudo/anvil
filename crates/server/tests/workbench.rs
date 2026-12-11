//! The workbench's server (`anvil_server::workbench`), run for real: the build fetched by
//! `scripts/fetch-workbench-server.sh`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anvil_server::workbench::{Workbench, pinned_version, server_beside};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

/// One test at a time: `no_token_reaches_the_server` changes the environment, which no other thread may read or
/// spawn from meanwhile.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

async fn gone(pid: u32) -> bool {
    for _ in 0..100 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn alive(pid: u32) -> bool {
    // A zombie still answers kill(0) until reaped; `ps` shows it as such.
    Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|o| {
            let stat = String::from_utf8_lossy(&o.stdout);
            !stat.trim().is_empty() && !stat.contains('Z')
        })
}

/// The server and every process it started (its process group).
fn group(pid: u32) -> Vec<String> {
    let out = Command::new("pgrep")
        .args(["-g", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// The server the fetch script unpacked into this checkout's `target/`: test code may know the checkout.
fn server() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/workbench-server")
        .join(pinned_version())
}

/// The app finds the server it carries, beside its own binary; a cargo build finds the one in `target/`. Neither
/// depends on where the source was.
#[test]
fn the_server_is_found_beside_the_running_program() {
    let dir = tempfile::tempdir().unwrap();
    let contents = dir.path().join("Anvil.app/Contents");
    let bundled = contents.join("Resources/workbench-server/1.145.2");
    std::fs::create_dir_all(&bundled).unwrap();
    std::fs::write(bundled.join("product.json"), "{}").unwrap();
    assert_eq!(
        server_beside(&contents.join("MacOS/anvil-app"), "1.145.2"),
        bundled
    );

    let target = dir.path().join("target");
    assert_eq!(
        server_beside(&target.join("debug/anvil"), "1.145.2"),
        target.join("workbench-server/1.145.2")
    );
}

#[tokio::test]
async fn server_listens_on_a_private_socket() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let workbench = Workbench::new(dir.path(), server());
    let socket = workbench.socket().await.unwrap();
    assert_eq!(socket, dir.path().join("workbench.sock"));
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let pid = workbench.pid().await.unwrap();

    // It speaks HTTP on the socket.
    let mut stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 "), "{answer}");

    // No TCP port, in the server or anything it started.
    for p in group(pid) {
        let out = Command::new("lsof")
            .args(["-a", "-p", &p, "-iTCP", "-sTCP:LISTEN", "-nP"])
            .output()
            .expect("lsof (CI installs it)");
        let listening = String::from_utf8_lossy(&out.stdout);
        assert!(listening.trim().is_empty(), "pid {p} listens: {listening}");
    }

    // Once: a second ask reuses it.
    assert_eq!(workbench.socket().await.unwrap(), socket);
    assert_eq!(workbench.pid().await, Some(pid));

    // Stopped with the last handle, as with Anvil.
    drop(workbench);
    assert!(gone(pid).await, "the server outlived its handle");
}

#[tokio::test]
async fn a_server_left_by_a_dead_anvil_is_stopped() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let first = Workbench::new(dir.path(), server());
    first.socket().await.unwrap();
    let left = first.pid().await.unwrap();
    // An Anvil killed by a signal runs no destructors.
    std::mem::forget(first);

    let next = Workbench::new(dir.path(), server());
    next.socket().await.unwrap();
    let stopped = gone(left).await;
    if !stopped {
        let _ = Command::new("kill")
            .args(["-9", &format!("-{left}")])
            .status();
    }
    assert!(stopped, "the first Anvil's server still runs");
    assert_ne!(next.pid().await, Some(left));
}

#[tokio::test]
async fn no_child_outlives_a_failed_start() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    // A server that starts a child in its group, then exits without listening.
    let server = dir.path().join("server");
    std::fs::create_dir_all(server.join("bin")).unwrap();
    std::fs::write(
        server.join("product.json"),
        r#"{"serverApplicationName": "fake"}"#,
    )
    .unwrap();
    let bin = server.join("bin/fake");
    std::fs::write(
        &bin,
        "#!/bin/sh\nsleep 300 &\necho $! > child.pid\nexit 3\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let workbench = Workbench::new(dir.path(), server);
    let err = workbench.socket().await.unwrap_err();
    assert!(err.contains("exited (3) before listening"), "{err}");
    let child: u32 = std::fs::read_to_string(workbench.data_dir().join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let stopped = gone(child).await;
    if !stopped {
        let _ = Command::new("kill")
            .args(["-9", &child.to_string()])
            .status();
    }
    assert!(stopped, "the failed server's child still runs");
}

fn files_containing(dir: &Path, needle: &str, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_containing(&path, needle, found);
        } else if std::fs::read(&path)
            .is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(path.display().to_string());
        }
    }
}

#[tokio::test]
async fn no_token_reaches_the_server() {
    let _one = ONE_AT_A_TIME.lock().await;
    // Anvil's MCP token (what its sessions get), a Forgejo token and an itsaplan key, as Anvil's environment might
    // hold them.
    let tokens = [
        ("ANVIL_MCP_TOKEN", "mcp-3f9c1e7a0b"),
        ("FORGEJO_TOKEN", "forgejo-8d2b6c4e1f"),
        ("ITSAPLAN_KEY", "itsaplan-5a7e9d3c2b"),
    ];
    for (k, v) in tokens {
        // SAFETY: ONE_AT_A_TIME keeps every other test in this binary from running meanwhile.
        unsafe { std::env::set_var(k, v) };
    }
    let dir = tempfile::tempdir().unwrap();
    let workbench = Workbench::new(dir.path(), server());
    workbench.socket().await.unwrap();
    let pid = workbench.pid().await.unwrap();
    // Let it settle, so a child started after listening is seen too.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let pids = group(pid);
    assert!(!pids.is_empty());
    let out = Command::new("ps")
        .args(["eww", "-o", "command=", "-p", &pids.join(",")])
        .output()
        .unwrap();
    let seen = String::from_utf8_lossy(&out.stdout);
    // `ps` shows environments here, so a missing token means something.
    assert!(seen.contains("PATH="), "ps shows no environment: {seen}");
    for (k, v) in tokens {
        assert!(!seen.contains(v), "{k} reached the server: {seen}");
        let mut found = Vec::new();
        files_containing(workbench.data_dir(), v, &mut found);
        assert!(found.is_empty(), "{k} is in {found:?}");
    }
}

/// The stand-in server (`tests/data/fake-reh`): answers the upgrade, says what it was asked, then echoes.
fn fake_server() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fake-reh")
}

/// Anvil's HTTP on loopback, its workbench run from `server`: the base URL, and the database's directory.
async fn serve(server: std::path::PathBuf) -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let mut actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    actors.workbench = Workbench::new(dir.path(), server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        axum::serve(listener, anvil_server::app(&actors))
            .await
            .unwrap()
    });
    (base, dir)
}

async fn open(
    host: &str,
    origin: &str,
    token: Option<&str>,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    u16,
> {
    use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};
    let mut req = format!("ws://{host}/workbench/socket?reconnectionToken=r1&reconnection=false&skipWebSocketFrames=false&evil=1")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("Origin", origin.parse().unwrap());
    if let Some(t) = token {
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", t.parse().unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

#[tokio::test]
async fn relay_refuses_foreign_origin_and_bad_token() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let _one = ONE_AT_A_TIME.lock().await;
    let (host, _dir) = serve(fake_server()).await;
    let ours = format!("http://{host}");

    // The token comes from the RPC, which starts the server.
    let res: serde_json::Value = reqwest::Client::new()
        .post(format!(
            "{ours}/api/anvil.v1.WorkbenchService/StartWorkbench"
        ))
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = res["token"]
        .as_str()
        .unwrap_or_else(|| panic!("{res}"))
        .to_owned();
    assert_eq!(token.len(), 64);

    assert_eq!(
        open(&host, "http://evil.example", Some(&token)).await.err(),
        Some(403)
    );
    assert_eq!(open(&host, &ours, None).await.err(), Some(403));
    assert_eq!(open(&host, &ours, Some("wrong")).await.err(), Some(403));

    let mut ws = open(&host, &ours, Some(&token)).await.unwrap();
    // Only VS Code's reconnection parameters reach the server, and its stream comes without WebSocket frames.
    let mut got = Vec::new();
    while !got.contains(&b'\n') {
        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => got.extend_from_slice(&b),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        String::from_utf8_lossy(&got),
        "GET /?reconnectionToken=r1&reconnection=false&skipWebSocketFrames=true HTTP/1.1\n"
    );
    ws.send(Message::Binary(b"hello".to_vec().into()))
        .await
        .unwrap();
    let mut echo = Vec::new();
    while echo.len() < 5 {
        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => echo.extend_from_slice(&b),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(echo, b"hello");
}

#[tokio::test]
async fn no_other_site_frames_the_workbench_page() {
    // A framed /workbench is Anvil's own origin: it would pass the relay's Origin check.
    let (base, _dir) = serve(fake_server()).await;
    let response = reqwest::get(format!("http://{base}/workbench?path=/tmp"))
        .await
        .unwrap();
    assert_eq!(
        response.headers()["content-security-policy"],
        "frame-ancestors 'self'"
    );
}

#[tokio::test]
async fn the_server_skips_signature_checks_until_the_reader_says_otherwise() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let workbench = Workbench::new(dir.path(), server());
    workbench.socket().await.unwrap();
    let settings = workbench.data_dir().join("data/Machine/settings.json");
    let seeded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(seeded["extensions.verifySignature"], false);
    drop(workbench);

    // The reader's own settings stay as they are.
    std::fs::write(&settings, r#"{"extensions.verifySignature": true}"#).unwrap();
    let again = Workbench::new(dir.path(), server());
    again.socket().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        r#"{"extensions.verifySignature": true}"#
    );
}
