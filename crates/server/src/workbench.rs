//! The workbench's extension-host server: Code - OSS's remote server (reh), pinned in `packages/workbench/server.json`,
//! fetched by `scripts/fetch-workbench-server.sh` before a build and carried inside the app (docs/decisions.md,
//! Workbench server). Started once, on demand, listening only on a Unix socket beside `anvil.sock` (mode 0600, no TCP port, no connection token: Anvil's relay does
//! the checks), with a cleared environment so none of Anvil's tokens reach it or the extensions it runs. Stopped when
//! the last handle drops, which is when Anvil stops.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::access::{SignedIn, http};
use crate::otp::Handle;

/// The only variables the server gets from Anvil's environment; it sets its own (`VSCODE_*`) itself.
const KEPT_ENV: [&str; 3] = ["PATH", "HOME", "LANG"];
const START_WAIT: Duration = Duration::from_secs(30);
/// The server's first settings: see `start`.
const MACHINE_SETTINGS: &str = "{\n\t\"extensions.verifySignature\": false\n}\n";

#[derive(Clone)]
pub struct Workbench {
    inner: Arc<Inner>,
    /// The token its chat reads Anvil with, made anew at each start of the server. Never given to the server.
    editor: Handle<editor::Editor>,
}

struct Inner {
    server: PathBuf,
    socket: PathBuf,
    data: PathBuf,
    /// The secret the browser's relay requires (`StartWorkbench` hands it to the page), new each time Anvil starts.
    token: String,
    child: Mutex<Option<Child>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(pid) = self.child.get_mut().as_ref().and_then(Child::id) {
            kill_group(pid);
        }
    }
}

/// The server's own children (extension host, file watcher, pty host) share its process group: stop them all.
/// `kill_on_drop` reaches only the server itself.
fn kill_group(pgid: u32) {
    unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
}

/// Stops what is left of process group `pgid` if it is still this server's: a group left by an Anvil that was killed
/// (no destructors run on a signal) or by a server that exited. Checked by command, so a reused pid is left alone.
fn stop_leftover(pgid: u32, server: &Path) {
    let Ok(out) = std::process::Command::new("pgrep")
        .args(["-g", &pgid.to_string()])
        .output()
    else {
        return;
    };
    let server = server.to_string_lossy();
    let ours = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .any(|pid| {
            std::process::Command::new("ps")
                .args(["-o", "command=", "-p", pid])
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&*server))
        });
    if ours {
        kill_group(pgid);
    }
}

/// The VS Code version the server is pinned at (`packages/workbench/server.json`).
pub fn pinned_version() -> String {
    let pin: serde_json::Value =
        serde_json::from_str(include_str!("../../../packages/workbench/server.json"))
            .expect("server.json is JSON");
    pin["vscode"]["version"]
        .as_str()
        .expect("a pinned version")
        .to_owned()
}

/// The pinned server: `ANVIL_WORKBENCH_SERVER` when set, else beside the running program ([`server_beside`]). Never
/// a path from the build: the app carries its own copy.
pub fn default_server() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANVIL_WORKBENCH_SERVER") {
        return dir.into();
    }
    server_beside(
        &std::env::current_exe().unwrap_or_default(),
        &pinned_version(),
    )
}

/// The server beside `exe`: the app bundle's `Contents/Resources/workbench-server/<version>` (the app's binary is
/// `Contents/MacOS/…`), else a cargo build's `target/workbench-server/<version>` (the binary is `target/<profile>/…`),
/// where `scripts/fetch-workbench-server.sh` unpacks it.
pub fn server_beside(exe: &Path, version: &str) -> PathBuf {
    let up = exe
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new("."));
    let bundled = up.join("Resources/workbench-server").join(version);
    if bundled.join("product.json").is_file() {
        return bundled;
    }
    up.join("workbench-server").join(version)
}

impl Workbench {
    /// A server for the Anvil whose database is in `dir`: socket `dir/workbench.sock`, data `dir/workbench/`.
    pub fn new(dir: &Path, server: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                server,
                socket: dir.join("workbench.sock"),
                data: dir.join("workbench"),
                token: crate::local::terminals::random_hex(32),
                child: Mutex::new(None),
            }),
            editor: Handle::new(),
        }
    }

    pub fn with_editor(self, editor: Handle<editor::Editor>) -> Self {
        Self { editor, ..self }
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data
    }

    /// An extension's file for the page to load by URL (an icon, a theme, a grammar): what VS Code's server would
    /// serve at `/vscode-remote-resource`, which serves any file the reader can read. Only files inside the server's
    /// extension folders (its built-in ones and the installed ones) are given, after symlinks are followed; they are
    /// read straight from disk, as the server would. The file's bytes and its type.
    pub async fn resource(&self, path: &str) -> Result<(Vec<u8>, String), StatusCode> {
        let roots = [
            self.inner.server.join("extensions"),
            self.inner.data.join("extensions"),
        ];
        let file = tokio::fs::canonicalize(path)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let mut allowed = false;
        for root in roots {
            if tokio::fs::canonicalize(&root)
                .await
                .is_ok_and(|root| file.starts_with(root))
            {
                allowed = true;
            }
        }
        if !allowed {
            return Err(StatusCode::FORBIDDEN);
        }
        let bytes = tokio::fs::read(&file)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let mime = mime_guess::from_path(&file).first_or_octet_stream();
        Ok((bytes, mime.to_string()))
    }

    /// Where the workbench's user data lives (`user_data`).
    pub fn user_data_dir(&self) -> PathBuf {
        self.inner.data.join("user")
    }

    pub fn token(&self) -> &str {
        &self.inner.token
    }

    /// Stops the server and everything it started, as Anvil exits: a signal ends the process without destructors,
    /// and the server's own process group would outlive it.
    pub async fn stop(&self) {
        if let Some(mut child) = self.inner.child.lock().await.take() {
            if let Some(pid) = child.id() {
                kill_group(pid);
            }
            if let Err(e) = child.wait().await {
                eprintln!("anvil: waiting for the workbench server to stop failed: {e}");
            }
        }
    }

    /// The server's pid, while it runs.
    pub async fn pid(&self) -> Option<u32> {
        self.inner.child.lock().await.as_ref().and_then(Child::id)
    }

    /// The server's socket, starting the server first if it is not running (never started, or exited).
    pub async fn socket(&self) -> Result<PathBuf, String> {
        let mut child = self.inner.child.lock().await;
        if let Some(c) = child.as_mut() {
            let pid = c.id();
            if matches!(c.try_wait(), Ok(None)) {
                return Ok(self.inner.socket.clone());
            }
            if let Some(pid) = pid {
                stop_leftover(pid, &self.inner.server);
            }
        }
        *child = None;
        *child = Some(self.start().await?);
        // Its owner is down only when it lost the old token too.
        if let Err(e) = self.editor.send(editor::Renew).await {
            eprintln!("anvil: making the editor's token failed: {e:?}");
        }
        Ok(self.inner.socket.clone())
    }

    async fn start(&self) -> Result<Child, String> {
        let Inner {
            server,
            socket,
            data,
            ..
        } = &*self.inner;
        let fail = |what: &str, e: std::io::Error| format!("the workbench server: {what}: {e}");
        std::fs::create_dir_all(data).map_err(|e| fail("its data directory", e))?;
        std::fs::set_permissions(data, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| fail("its data directory", e))?;
        // The server's own settings (the workbench's "Remote" tab), seeded once and then the reader's. Code - OSS has no
        // signature verifier (Microsoft's vsce-sign is not open source), so the check could only fail every install
        // with "Install Anyway"; VSCodium turns it off too. The publisher-trust dialog still comes first.
        let machine = data.join("data/Machine");
        let settings = machine.join("settings.json");
        if !settings.exists() {
            std::fs::create_dir_all(&machine)
                .and_then(|()| std::fs::write(&settings, MACHINE_SETTINGS))
                .map_err(|e| fail("its settings", e))?;
        }
        match std::fs::remove_file(socket) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(fail("an old socket", e));
            }
            _ => {}
        }
        let product: serde_json::Value = std::fs::read(server.join("product.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| {
                format!(
                    "the workbench server is not at {}: the app carries it, so this build was made without it \
                     (scripts/fetch-workbench-server.sh fetches it before a build; ANVIL_WORKBENCH_SERVER points elsewhere)",
                    server.display()
                )
            })?;
        let bin = server.join("bin").join(
            product["serverApplicationName"]
                .as_str()
                .unwrap_or("code-server-oss"),
        );
        let pid_file = data.join("server.pid");
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|p| p.trim().parse().ok())
        {
            stop_leftover(pid, server);
        }
        let log = std::fs::File::create(data.join("server.log")).map_err(|e| fail("its log", e))?;
        let mut child = Command::new(&bin)
            .arg("--socket-path")
            .arg(socket)
            .arg("--server-data-dir")
            .arg(data)
            .args([
                "--without-connection-token",
                "--accept-server-license-terms",
                "--disable-telemetry",
            ])
            .env_clear()
            .envs(
                KEPT_ENV
                    .iter()
                    .filter_map(|k| std::env::var_os(k).map(|v| (k, v))),
            )
            .current_dir(data)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| fail("its log", e))?)
            .stderr(log)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| fail(&format!("starting {}", bin.display()), e))?;
        let pid = child.id().expect("just spawned");
        let started = match std::fs::write(&pid_file, pid.to_string()) {
            Ok(()) => listening(&mut child, socket, data).await,
            Err(e) => Err(fail("its pid file", e)),
        };
        if started.is_err() {
            kill_group(pid);
        }
        started.map(|()| child)
    }
}

impl Workbench {
    /// A new connection to the server, for one of the page's sockets. `query` is the page's (VS Code's
    /// `reconnectionToken` and `reconnection`; nothing else passes). The upgrade asks for `skipWebSocketFrames`, so what
    /// follows is VS Code's own byte stream, which frames its messages itself: a relay copies bytes and need not keep the
    /// page's message boundaries.
    pub async fn connect(&self, query: &str) -> Result<UnixStream, String> {
        let fail = |e: std::io::Error| format!("the workbench server: {e}");
        // Built before any await: the serializer is not `Send`.
        let forwarded = {
            let mut q = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
                if k == "reconnectionToken" || k == "reconnection" {
                    q.append_pair(&k, &v);
                }
            }
            q.append_pair("skipWebSocketFrames", "true");
            q.finish()
        };
        let mut stream = UnixStream::connect(self.socket().await?)
            .await
            .map_err(fail)?;
        let key = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            crate::local::terminals::random_hex(8),
        );
        stream
            .write_all(
                format!(
                    "GET /?{} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                     Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n",
                    forwarded
                )
                .as_bytes(),
            )
            .await
            .map_err(fail)?;
        // Byte by byte, so nothing after the head is read here: it belongs to the relay.
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 16 * 1024 {
                return Err("the workbench server: an answer too long".into());
            }
            head.push(stream.read_u8().await.map_err(fail)?);
        }
        let head = String::from_utf8_lossy(&head);
        if !head.starts_with("HTTP/1.1 101 ") {
            return Err(format!(
                "the workbench server refused the connection: {}",
                head.lines().next().unwrap_or_default()
            ));
        }
        Ok(stream)
    }
}

/// `GET /workbench/resource?path=…`: an extension's file (`Workbench::resource`), for the workbench page. An `<img>` can carry no token, and what it gets is no secret: the
/// extension folders' files, which any program of the reader's can read. So the only guard is that no other site's
/// page asks (`Sec-Fetch-Site`, which browsers send and pages cannot set).
pub async fn resource(workbench: Workbench, query: &str, headers: HeaderMap) -> Response {
    if !http::own_page(&headers) {
        return (StatusCode::FORBIDDEN, "Not from Anvil's page").into_response();
    }
    let Some(path) = resource_path(query) else {
        return (StatusCode::BAD_REQUEST, "No path").into_response();
    };
    match workbench.resource(&path).await {
        Ok((bytes, mime)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(status) => status.into_response(),
    }
}

/// The `path` a resource URL's query names (`?path=…`).
fn resource_path(query: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == "path")
        .map(|(_, v)| v.into_owned())
}

/// `GET /workbench/socket`: the page's connection to the server, relayed. Whoever reaches it can run code as the
/// reader (the server runs extensions and a terminal), so it gets the terminal WebSocket's guards
/// (`local::terminals::socket`): the Origin must be Anvil's own, and the token (from `StartWorkbench`, which a foreign
/// page cannot read) arrives as the subprotocol, never in the URL.
pub async fn relay(
    workbench: Workbench,
    query: String,
    headers: HeaderMap,
    signed_in: Option<Extension<SignedIn>>,
    ws: WebSocketUpgrade,
) -> Response {
    let text = |h| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    if http::own_origin(&headers) != Some(true) {
        return (StatusCode::FORBIDDEN, "Wrong origin").into_response();
    }
    let token = workbench.token().to_owned();
    if !text(header::SEC_WEBSOCKET_PROTOCOL)
        .split(',')
        .any(|p| p.trim() == token)
    {
        return (StatusCode::FORBIDDEN, "Missing or wrong token").into_response();
    }
    let stream = match workbench.connect(&query).await {
        Ok(s) => s,
        Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
    };
    // The protocol must be echoed back or the browser drops the socket.
    ws.protocols([token])
        .on_upgrade(move |socket| http::while_signed_in(signed_in, over_socket(stream, socket)))
}

/// Copies the page's binary messages to the server and the server's bytes back, until either side closes.
async fn over_socket(stream: UnixStream, mut socket: WebSocket) {
    let (mut from, mut to) = stream.into_split();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            n = from.read(&mut buf) => match n {
                Ok(0) | Err(_) => return socket.send(Message::Close(None)).await.unwrap_or_default(),
                Ok(n) => {
                    if socket.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        return;
                    }
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    if to.write_all(&bytes).await.is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

/// Waits until the server listens on `socket`, then makes the socket the reader's alone.
async fn listening(child: &mut Child, socket: &Path, data: &Path) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + START_WAIT;
    loop {
        if tokio::net::UnixStream::connect(socket).await.is_ok() {
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            let log = std::fs::read_to_string(data.join("server.log")).unwrap_or_default();
            return Err(format!(
                "the workbench server exited ({}) before listening: {}",
                status.code().map_or_else(
                    || format!("signal {:?}", status.signal()),
                    |c| c.to_string()
                ),
                log.trim()
            ));
        }
        if tokio::time::Instant::now() > deadline {
            return Err("the workbench server did not listen within 30 s".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Only the reader's own processes may connect. Until now the umask's mode applied, without write for others.
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("the workbench server: its socket: {e}"))
}

pub mod editor;
pub mod vscode_models;

/// The workbench's user data (`vscode-userdata:`: settings, keybindings, snippets, profiles) on disk, in
/// `<data>/workbench/user/` (ported in spirit from Chase's `HostDirectoryFileSystemProvider`, which kept it in the
/// app's data folder). Each path is relative to that folder; one that would leave it is refused.
pub mod user_data {
    use std::io::{Error, ErrorKind, Result};
    use std::path::{Component, Path, PathBuf};
    use tokio::io::AsyncWriteExt;

    /// Holds the keys of the reader's models, one file each (packages/workbench/src/platform/secrets.ts).
    pub const SECRETS: &str = "secrets";

    /// A settings file is small; this only stops a runaway write.
    const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;

    pub struct Stat {
        pub folder: bool,
        pub size: u64,
        pub modified_ms: i64,
    }

    /// `rel` under `root`: `/`-separated, with no `..`, no root and no prefix. Empty (or `/`) is `root` itself.
    pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf> {
        let rel = Path::new(rel.trim_start_matches('/'));
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("{} is outside the workbench's user data", rel.display()),
            ));
        }
        Ok(root.join(rel))
    }

    async fn ensure_root(root: &Path) -> Result<()> {
        tokio::fs::create_dir_all(root).await
    }

    pub async fn stat(root: &Path, rel: &str) -> Result<Stat> {
        ensure_root(root).await?;
        let meta = tokio::fs::metadata(resolve(root, rel)?).await?;
        let modified_ms = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        Ok(Stat {
            folder: meta.is_dir(),
            size: meta.len(),
            modified_ms,
        })
    }

    pub async fn list(root: &Path, rel: &str) -> Result<Vec<(String, bool)>> {
        ensure_root(root).await?;
        let mut entries = tokio::fs::read_dir(resolve(root, rel)?).await?;
        let mut out = Vec::new();
        while let Some(e) = entries.next_entry().await? {
            out.push((
                e.file_name().to_string_lossy().into_owned(),
                e.file_type().await?.is_dir(),
            ));
        }
        out.sort();
        Ok(out)
    }

    pub async fn read(root: &Path, rel: &str) -> Result<Vec<u8>> {
        let path = resolve(root, rel)?;
        if tokio::fs::metadata(&path).await?.is_dir() {
            return Err(Error::new(ErrorKind::IsADirectory, "a folder, not a file"));
        }
        tokio::fs::read(path).await
    }

    /// Written to a temporary file beside it, then renamed over it: a crash never leaves half a settings file. A secret
    /// is its owner's alone from the temporary file's first byte.
    pub async fn write(root: &Path, rel: &str, content: &[u8]) -> Result<()> {
        if content.len() > MAX_FILE_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "too large for user data",
            ));
        }
        ensure_root(root).await?;
        let path = resolve(root, rel)?;
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(Error::new(ErrorKind::InvalidInput, "not a file's path"));
        };
        if !tokio::fs::metadata(dir).await?.is_dir() {
            return Err(Error::new(ErrorKind::NotADirectory, "its folder is a file"));
        }
        let tmp = dir.join(format!(
            ".{}.{}.tmp",
            name.to_string_lossy(),
            crate::local::terminals::random_hex(6)
        ));
        let mut open = tokio::fs::OpenOptions::new();
        open.write(true).create_new(true);
        if path.starts_with(root.join(SECRETS)) {
            open.mode(0o600);
        }
        let mut file = open.open(&tmp).await?;
        let written = async {
            file.write_all(content).await?;
            file.flush().await?;
            tokio::fs::rename(&tmp, &path).await
        };
        if let Err(e) = written.await {
            // The write failed: the temporary copy is all that's left of this write.
            if let Err(cleanup) = tokio::fs::remove_file(&tmp).await {
                eprintln!("anvil: removing {}: {cleanup}", tmp.display());
            }
            return Err(e);
        }
        Ok(())
    }

    pub async fn make_folder(root: &Path, rel: &str) -> Result<()> {
        ensure_root(root).await?;
        tokio::fs::create_dir(resolve(root, rel)?).await
    }

    pub async fn delete(root: &Path, rel: &str, recursive: bool) -> Result<()> {
        let path = resolve(root, rel)?;
        if path == root {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the user data folder itself",
            ));
        }
        match (tokio::fs::metadata(&path).await?.is_dir(), recursive) {
            (true, true) => tokio::fs::remove_dir_all(path).await,
            (true, false) => tokio::fs::remove_dir(path).await,
            (false, _) => tokio::fs::remove_file(path).await,
        }
    }

    pub async fn rename(root: &Path, from: &str, to: &str, overwrite: bool) -> Result<()> {
        let (from, to) = (resolve(root, from)?, resolve(root, to)?);
        if from == root || to == root {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the user data folder itself",
            ));
        }
        if !overwrite && tokio::fs::try_exists(&to).await? {
            return Err(Error::new(ErrorKind::AlreadyExists, "already there"));
        }
        tokio::fs::rename(from, to).await
    }
}
