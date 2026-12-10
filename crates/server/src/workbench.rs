//! The workbench's extension-host server: Code - OSS's remote server (reh), pinned in `packages/workbench/server.json`
//! and fetched by `scripts/fetch-workbench-server.sh` (docs/decisions.md, Workbench server). Started once, on demand,
//! listening only on a Unix socket beside `anvil.sock` (mode 0600, no TCP port, no connection token: Anvil's relay does
//! the checks), with a cleared environment so none of Anvil's tokens reach it or the extensions it runs. Stopped when
//! the last handle drops, which is when Anvil stops.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::Mutex;

/// The only variables the server gets from Anvil's environment; it sets its own (`VSCODE_*`) itself.
const KEPT_ENV: [&str; 3] = ["PATH", "HOME", "LANG"];
const START_WAIT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Workbench {
    inner: Arc<Inner>,
}

struct Inner {
    server: PathBuf,
    socket: PathBuf,
    data: PathBuf,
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

/// The pinned server's directory as the fetch script unpacks it: `ANVIL_WORKBENCH_SERVER` when set.
// shortcut: the build tree's `target/`, not yet a bundled resource; the release bundle sets it (publish goal).
pub fn default_server() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANVIL_WORKBENCH_SERVER") {
        return dir.into();
    }
    let pin: serde_json::Value =
        serde_json::from_str(include_str!("../../../packages/workbench/server.json"))
            .expect("server.json is JSON");
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/workbench-server")
        .join(pin["vscode"]["version"].as_str().expect("a pinned version"))
}

impl Workbench {
    /// A server for the Anvil whose database is in `dir`: socket `dir/workbench.sock`, data `dir/workbench/`.
    pub fn new(dir: &Path, server: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                server,
                socket: dir.join("workbench.sock"),
                data: dir.join("workbench"),
                child: Mutex::new(None),
            }),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data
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
                    "the workbench server is not at {} (run scripts/fetch-workbench-server.sh)",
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
