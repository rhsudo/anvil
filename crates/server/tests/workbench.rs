//! The workbench's server (`anvil_server::workbench`), run for real: the build fetched by
//! `scripts/fetch-workbench-server.sh`.

#[path = "support/container.rs"]
mod container;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anvil_server::access::{PaneTicket, TradeTicket};
use anvil_server::workbench::editor::Token;
use anvil_server::workbench::{Workbench, pinned_version, server_beside};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

/// One test at a time: `no_token_reaches_the_server` changes the environment, which no other thread may read or
/// spawn from meanwhile.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

/// A `Set-Cookie`'s cookie, as a browser sends it back.
fn pair(set: &str) -> String {
    set.split(';').next().unwrap().to_owned()
}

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

/// The app ships this server whole, and the licence of `@vscode/copilot-api` forbids that (docs/decisions.md, Workbench
/// server).
#[test]
fn the_server_carries_no_copilot_packages() {
    // Anywhere in it: a package can sit in another's own node_modules.
    let out = Command::new("find")
        .arg(server())
        .args(["-path", "*/@vscode/copilot-api", "-prune", "-print", "-o"])
        .args(["-path", "*/@github/copilot*", "-prune", "-print"])
        .output()
        .unwrap();
    assert!(out.status.success(), "no server in target/: {out:?}");
    let found = String::from_utf8_lossy(&out.stdout);
    assert!(found.is_empty(), "Copilot packages:\n{found}");
}

/// Copilot itself is there, as Anvil's build of its MIT source (scripts/build-copilot.sh), with its licences.
#[test]
fn the_server_carries_the_copilot_extension_anvil_built() {
    let dir = server().join("extensions/copilot");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap()).unwrap();
    assert_eq!(manifest["publisher"], "anvil");
    assert_eq!(manifest["name"], "copilot-chat");
    let main = manifest["main"].as_str().unwrap();
    assert!(dir.join(format!("{main}.js")).is_file() || dir.join(main).is_file());
    for licence in ["LICENSE.txt", "ThirdPartyNotices.txt"] {
        assert!(dir.join(licence).is_file(), "{licence}");
    }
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
    // Anvil's MCP token (what its sessions get) and a Forgejo token, as Anvil's environment might hold them.
    let tokens = [
        ("ANVIL_MCP_TOKEN", "mcp-3f9c1e7a0b"),
        ("FORGEJO_TOKEN", "forgejo-8d2b6c4e1f"),
    ];
    for (k, v) in tokens {
        // SAFETY: ONE_AT_A_TIME keeps every other test in this binary from running meanwhile.
        unsafe { std::env::set_var(k, v) };
    }
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    let workbench = Workbench::new(dir.path(), server()).with_editor(actors.editor.clone());
    workbench.socket().await.unwrap();
    // The editor's token goes to the page alone; the server's programs get it only from there.
    let editor = actors.editor.send(Token).await.unwrap().0;
    let tokens = tokens
        .into_iter()
        .chain([("the editor's token", editor.as_str())]);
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
        files_containing(dir.path(), v, &mut found);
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
    actors.workbench = Workbench::new(dir.path(), server).with_editor(actors.editor.clone());
    anvil_server::start_webview_host(&actors.access)
        .await
        .unwrap();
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
    // Webviews get another origin than Anvil's pages, on the same host.
    let webviews = res["webviewOrigin"].as_str().unwrap_or_default();
    assert!(webviews.starts_with("http://127.0.0.1:"), "{res}");
    assert_ne!(webviews, ours);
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

/// A goal's sessions write its worktree, and VS Code runs programs a trusted folder's files name: only the reader's own
/// folders open trusted.
#[tokio::test]
async fn a_goals_worktree_is_not_trusted() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (host, dir) = serve(fake_server()).await;
    let own = tempfile::tempdir().unwrap();
    let at = |rel: &str| {
        let path = dir.path().join("worktrees").join(rel);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let goal = at("5f0c/1/repo");
    let link = |to: &Path, from: std::path::PathBuf| {
        std::os::unix::fs::symlink(to, &from).unwrap();
        from
    };
    let http = reqwest::Client::new();
    for (what, folder, trusted) in [
        ("a goal's worktree", goal.clone(), false),
        // VS Code's Git extension looks for repositories in the folder's subfolders.
        ("every goal's worktrees", at(""), false),
        ("a goal's worktrees", at("5f0c"), false),
        ("a group's folder", at("5f0c/1"), false),
        ("a folder in it", at("5f0c/1/repo/src"), false),
        ("a link to it", link(&goal, own.path().join("in")), false),
        ("a link in it", link(own.path(), goal.join("out")), false),
        ("the final gate's base", at("5f0c/base/repo"), false),
        ("a missing folder", own.path().join("none"), false),
        ("no folder", "".into(), false),
        ("an issue's worktree", at("issues/9a1b/repo"), true),
        ("the reader's folder", own.path().into(), true),
    ] {
        let res: serde_json::Value = http
            .post(format!(
                "http://{host}/api/anvil.v1.WorkbenchService/StartWorkbench"
            ))
            .json(&serde_json::json!({ "folder": folder }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(res["token"].is_string(), "{what}: {res}");
        // The JSON leaves a false out.
        assert_eq!(res["trusted"] == true, trusted, "{what}: {res}");
    }
}

#[tokio::test]
async fn no_other_site_frames_the_workbench_page() {
    // A framed /workbench is Anvil's own origin: it would pass the relay's Origin check. Only Anvil and the app's window.
    let (base, _dir) = serve(fake_server()).await;
    let response = reqwest::get(format!("http://{base}/workbench?path=/tmp"))
        .await
        .unwrap();
    let policy = response.headers()["content-security-policy"]
        .to_str()
        .unwrap();
    // A debug build also lets the dev server (`tauri dev`) frame it.
    let allowed = [
        "frame-ancestors 'self' tauri://localhost",
        "frame-ancestors 'self' tauri://localhost http://localhost:5173",
    ];
    assert!(allowed.contains(&policy), "{policy}");
}

#[tokio::test]
async fn the_app_serves_on_another_port_when_its_own_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap().to_string();
    let origin = anvil_server::serve_loopback(&actors, &addr).await.unwrap();
    assert!(origin.starts_with("http://127.0.0.1:"), "{origin}");
    assert_ne!(origin, format!("http://{addr}"));
    // Anvil's own refusal: browser access is off.
    let health = reqwest::get(format!("{origin}/api/health")).await.unwrap();
    assert!(health.headers().contains_key("x-anvil-sign-in"));
    // Free, it is the one used. Another socket of the parallel run (a test's client) can take a freed port before the
    // bind, so a few fresh ports are tried: each miss is that race, never the fallback taking a free port.
    drop(taken);
    let mut origins = vec![];
    for _ in 0..5 {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = free.local_addr().unwrap().to_string();
        drop(free);
        let origin = anvil_server::serve_loopback(&actors, &addr).await.unwrap();
        if origin == format!("http://{addr}") {
            return;
        }
        origins.push((addr, origin));
    }
    panic!("a free port was never the one used: {origins:?}");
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

/// The keys of the reader's models: their files are the owner's alone, a name can't leave their folder, and no answer
/// says what a key is.
#[tokio::test]
async fn user_data_secrets_are_the_owners_alone() {
    use anvil_server::workbench::user_data;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("user");
    let key = b"sk-very-secret";
    user_data::make_folder(&root, "/User").await.unwrap();
    user_data::make_folder(&root, "/secrets").await.unwrap();
    let mode = |rel: &str| {
        let file = std::fs::metadata(root.join(rel)).unwrap();
        file.permissions().mode() & 0o777
    };
    // Written again over a file others could read: private too.
    std::fs::write(root.join("secrets/k.secret"), "old").unwrap();
    std::fs::set_permissions(
        root.join("secrets/k.secret"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    user_data::write(&root, "/secrets/k.secret", key)
        .await
        .unwrap();
    assert_eq!(mode("secrets/k.secret"), 0o600);
    assert_eq!(
        user_data::read(&root, "/secrets/k.secret").await.unwrap(),
        key
    );
    // Only the secrets: a settings file keeps the usual mode.
    user_data::write(&root, "/User/settings.json", b"{}")
        .await
        .unwrap();
    assert_ne!(mode("User/settings.json"), 0o600);

    // Out of the folder, onto a folder, under a file: refused, and the failure doesn't say the key.
    std::fs::create_dir(root.join("secrets/folder")).unwrap();
    for path in [
        "/secrets/../../k.secret",
        "/secrets/folder",
        "/secrets/k.secret/k",
    ] {
        let failed = user_data::write(&root, path, key).await.unwrap_err();
        assert!(!format!("{failed:?}").contains("sk-very-secret"), "{path}");
    }
    assert!(!dir.path().join("k.secret").exists());
    // Nothing left behind, the failed write's temporary copy included.
    let mut left: Vec<_> = std::fs::read_dir(root.join("secrets"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["folder", "k.secret"]);
}

/// The workbench's settings live on disk, in `<data>/workbench/user/`, so a reload keeps them: written, read, listed
/// and renamed through the API; a missing file is NOT_FOUND (VS Code then seeds its defaults); a path that leaves the
/// folder is refused, and nothing outside it is touched.
#[tokio::test]
async fn user_data_is_kept_on_disk_and_confined_to_its_folder() {
    let (base, dir) = serve(fake_server()).await;
    let call = |method: &'static str, body: serde_json::Value| {
        let base = base.clone();
        async move {
            let res = reqwest::Client::new()
                .post(format!(
                    "http://{base}/api/anvil.v1.WorkbenchService/{method}"
                ))
                .json(&body)
                .send()
                .await
                .unwrap();
            let status = res.status().as_u16();
            (
                status,
                res.json::<serde_json::Value>().await.unwrap_or_default(),
            )
        }
    };
    // "{}" as base64, then a setting.
    let (missing, body) = call(
        "ReadUserData",
        serde_json::json!({ "path": "/User/settings.json" }),
    )
    .await;
    assert_eq!(
        (missing, body["code"].as_str()),
        (404, Some("not_found")),
        "{body}"
    );
    assert_eq!(
        call("MakeUserDataFolder", serde_json::json!({ "path": "/User" }))
            .await
            .0,
        200
    );
    let settings = r#"{"editor.fontSize": 17}"#;
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(settings);
    let (ok, body) = call(
        "WriteUserData",
        serde_json::json!({ "path": "/User/settings.json", "content": b64 }),
    )
    .await;
    assert_eq!(ok, 200, "{body}");
    let on_disk = dir.path().join("workbench/user/User/settings.json");
    assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), settings);
    let (_, read) = call(
        "ReadUserData",
        serde_json::json!({ "path": "/User/settings.json" }),
    )
    .await;
    assert_eq!(read["content"], b64);
    let (_, stat) = call("StatUserData", serde_json::json!({ "path": "/User" })).await;
    assert_eq!(stat["folder"], true, "{stat}");
    let (_, list) = call("ListUserData", serde_json::json!({ "path": "/User" })).await;
    assert_eq!(
        list["entries"],
        serde_json::json!([{ "name": "settings.json" }]),
        "no leftover temporary file"
    );

    let (taken, _) = call(
        "RenameUserData",
        serde_json::json!({ "from": "/User/settings.json", "to": "/User" }),
    )
    .await;
    assert_eq!(taken, 409, "renaming onto what exists needs overwrite");

    std::fs::write(dir.path().join("outside.json"), "keep").unwrap();
    for (method, body) in [
        (
            "ReadUserData",
            serde_json::json!({ "path": "../../outside.json" }),
        ),
        (
            "WriteUserData",
            serde_json::json!({ "path": "/../../outside.json", "content": b64 }),
        ),
        (
            "DeleteUserData",
            serde_json::json!({ "path": "/", "recursive": true }),
        ),
        (
            "RenameUserData",
            serde_json::json!({ "from": "/User/settings.json", "to": "../x.json" }),
        ),
    ] {
        let (status, err) = call(method, body).await;
        assert_eq!(status, 400, "{method} must refuse: {err}");
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("outside.json")).unwrap(),
        "keep"
    );
    assert!(
        on_disk.exists(),
        "the refused delete left the user data alone"
    );
}

/// An extension's files (an icon, a theme) are served for the page to load by URL, from the server's built-in and
/// installed extension folders only: a file elsewhere, a `..` or a symlink out of them, and another site's page are
/// refused.
#[tokio::test]
async fn extension_files_are_served_and_nothing_else() {
    let server = tempfile::tempdir().unwrap();
    let builtin = server.path().join("extensions/theme-x");
    std::fs::create_dir_all(&builtin).unwrap();
    std::fs::write(builtin.join("icon.svg"), "<svg/>").unwrap();
    std::fs::write(server.path().join("secret.txt"), "no").unwrap();
    std::os::unix::fs::symlink(server.path().join("secret.txt"), builtin.join("link.txt")).unwrap();
    let (base, dir) = serve(server.path().to_owned()).await;
    let installed = dir
        .path()
        .join("workbench/extensions/me.theme-1.0.0/themes");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(installed.join("dark.json"), r#"{"colors":{}}"#).unwrap();

    let get = |path: std::path::PathBuf, site: &'static str| {
        let base = base.clone();
        async move {
            let res = reqwest::Client::new()
                .get(format!("http://{base}/workbench/resource"))
                .query(&[("path", path.to_str().unwrap())])
                .header("sec-fetch-site", site)
                .send()
                .await
                .unwrap();
            let status = res.status().as_u16();
            let kind = res
                .headers()
                .get("content-type")
                .map(|v| v.to_str().unwrap().to_owned());
            (status, kind, res.text().await.unwrap())
        }
    };
    assert_eq!(
        get(builtin.join("icon.svg"), "same-origin").await,
        (200, Some("image/svg+xml".into()), "<svg/>".into())
    );
    assert_eq!(get(installed.join("dark.json"), "same-origin").await.0, 200);
    for outside in [
        server.path().join("secret.txt"),
        builtin.join("../../secret.txt"),
        builtin.join("link.txt"),
        dir.path().join("anvil.db"),
    ] {
        let (status, _, body) = get(outside.clone(), "same-origin").await;
        assert_eq!(status, 403, "{} must be refused: {body}", outside.display());
    }
    assert_eq!(get(builtin.join("icon.svg"), "cross-site").await.0, 403);
}

/// The app's webview host serves the UI build's assets (VS Code's webview host among them) and nothing else: no API,
/// no page, and not to a non-loopback `Host`.
#[tokio::test]
async fn the_webview_host_serves_only_the_built_assets() {
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    let origin = anvil_server::start_webview_host(&actors.access)
        .await
        .unwrap();
    assert!(origin.starts_with("http://127.0.0.1:"), "{origin}");
    // Asked as the desktop's pane asks, with its cookie.
    let ticket = actors.access.send(PaneTicket).await.unwrap();
    let cookie = actors.access.send(TradeTicket(ticket)).await.unwrap();
    let cookie = pair(&cookie.unwrap().header());
    let ask = |url: String| reqwest::Client::new().get(url).header("cookie", &cookie);
    let get = |path: &str, host: Option<&str>| {
        let mut req = ask(format!("{origin}{path}"));
        if let Some(h) = host {
            req = req.header("host", h);
        }
        async move { req.send().await.unwrap().status().as_u16() }
    };
    let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/web/build/_app/immutable/assets");
    if let Some(asset) = std::fs::read_dir(&assets).ok().and_then(|mut d| d.next()) {
        let name = asset.unwrap().file_name().into_string().unwrap();
        assert_eq!(
            get(&format!("/_app/immutable/assets/{name}"), None).await,
            200
        );
        assert_eq!(
            get(
                &format!("/_app/immutable/assets/{name}"),
                Some("evil.example")
            )
            .await,
            403
        );
    }
    // VS Code's host page and worker carry Anvil's workaround for WebKit under `tauri://`, and its files are served.
    let text = |path: String| {
        let req = ask(format!("{origin}{path}"));
        async move { req.send().await.unwrap().text().await.unwrap() }
    };
    let named = |prefix: &str, suffix: &str| {
        std::fs::read_dir(&assets).ok().and_then(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .find(|n| n.starts_with(prefix) && n.ends_with(suffix))
        })
    };
    if let (Some(page), Some(worker)) = (named("index.", ".html"), named("service-worker.", ".js"))
    {
        let page = text(format!("/_app/immutable/assets/{page}")).await;
        assert!(
            page.contains("<script src=\"anvil-webview-host.js\"></script>"),
            "{page}"
        );
        let worker = text(format!("/_app/immutable/assets/{worker}")).await;
        assert!(worker.starts_with("// Anvil's addition"), "{worker}");
        assert!(worker.contains("anvil-host") && worker.contains("sw.addEventListener('fetch'"));
        let host = text("/_app/immutable/assets/anvil-webview-host.js".into()).await;
        assert!(host.contains("anvil-webview-relay.html"));
        assert_eq!(
            get("/_app/immutable/assets/anvil-webview-relay.html", None).await,
            200
        );
        assert_eq!(get("/_app/immutable/assets/fake.html", None).await, 200);
    }
    for path in [
        "/",
        "/index.html",
        "/api/health",
        "/api/anvil.v1.WorkbenchService/StartWorkbench",
        "/workbench/socket",
        "/_app/immutable/assets/../../index.html",
    ] {
        assert_eq!(get(path, None).await, 404, "{path}");
    }
}

#[tokio::test]
async fn a_signal_stops_anvil_and_its_workbench_server_with_a_page_open() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let addr = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().to_string()
    };
    let mut anvil = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .env("ANVIL_DB", dir.path().join("anvil.db"))
        .env("ANVIL_ADDR", &addr)
        .env("ANVIL_SESSION_TOOLS", "off")
        .env("ANVIL_WORKBENCH_SERVER", server())
        .env_remove("ANVIL_SESSION")
        .env_remove("ANVIL_MCP_TOKEN")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let base = format!("http://{addr}");
    let mut answers = false;
    for _ in 0..600 {
        answers = reqwest::get(format!("{base}/api/health")).await.is_ok();
        if answers {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(answers, "Anvil never answered");
    // As the desktop's window: a ticket, and the cookie it is traded for.
    let ticket = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["access", "ticket", "--db"])
        .arg(dir.path().join("anvil.db"))
        .output()
        .unwrap();
    assert!(ticket.status.success(), "{ticket:?}");
    let ticket = String::from_utf8(ticket.stdout).unwrap();
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let traded = http
        .get(format!("{base}/workbench?ticket={}", ticket.trim()))
        .send()
        .await
        .unwrap();
    let cookie = pair(traded.headers()["set-cookie"].to_str().unwrap());
    let started = http
        .post(format!(
            "{base}/api/anvil.v1.WorkbenchService/StartWorkbench"
        ))
        .header("cookie", &cookie)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(started.status().as_u16(), 200);
    let pid: u32 = std::fs::read_to_string(dir.path().join("workbench/server.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(pid));
    // An open page's stream never ends by itself (plain HTTP: the server waits for it as it stops).
    let mut page = http
        .post(format!("{base}/api/anvil.v1.HealthService/Watch"))
        .header("cookie", &cookie)
        .header("content-type", "application/connect+json")
        .header("connect-protocol-version", "1")
        .body(&b"\0\0\0\0\x02{}"[..])
        .send()
        .await
        .unwrap();
    assert_eq!(page.status().as_u16(), 200);
    assert!(page.chunk().await.unwrap().is_some());

    let term = Command::new("kill")
        .args(["-TERM", &anvil.id().unwrap().to_string()])
        .status()
        .unwrap();
    assert!(term.success());
    let exit = tokio::time::timeout(Duration::from_secs(10), anvil.wait())
        .await
        .expect("Anvil exits on SIGTERM")
        .unwrap();
    assert!(exit.success(), "{exit:?}");
    drop(page);
    let stopped = gone(pid).await;
    if !stopped {
        // Leave nothing behind for the next test, then fail.
        Command::new("kill")
            .args(["-9", &format!("-{pid}")])
            .status()
            .unwrap();
    }
    assert!(stopped, "the workbench server outlived Anvil");
}
