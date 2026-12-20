//! One `pi --mode rpc` child: JSONL commands on stdin, responses and session events on stdout. Commands carry an
//! id and are answered by a `response` with the same id; everything else is an event for the subscriber.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::forge::Secret;

/// How long pi may take to answer a command, start-up included.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
/// The tail of stderr kept for an error message.
const STDERR_TAIL: usize = 8 * 1024;
/// Every spawn ignores the user's own pi resources, and has no tools: a PR's text reaches pi, and even a read tool
/// would let it put a local file into a reply the browser renders (an image URL sends it out).
const ISOLATED: [&str; 7] = [
    "--no-extensions",
    "--no-skills",
    "--no-context-files",
    "--no-prompt-templates",
    "--no-themes",
    "--no-mcp",
    "--no-tools",
];
/// How much of the machine a pi run may use. The one place isolation is decided (G14b; the G6 isolation-profile idea).
#[derive(Clone, Debug, Default)]
pub enum Profile {
    /// Anvil's own pi config, no tools, none of the user's pi resources.
    #[default]
    Isolated,
    /// An AI code review, as Plannotator runs pi: in a checkout, with the user's own pi setup and every tool but
    /// edit and write (Bash included). The user chose this (G14b); its risk is in `docs/adding-a-group.md`.
    Review { cwd: PathBuf },
    /// Pair programmer: no built-in tools, extensions, skills or MCP, plus Pair's one extension exposing only its
    /// `web_search` and `web_fetch`, with its own per-chat token (never the MCP token).
    Pair { socket: PathBuf, token: Secret },
}

impl PartialEq for Profile {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Profile::Isolated, Profile::Isolated) => true,
            (Profile::Review { cwd: a }, Profile::Review { cwd: b }) => a == b,
            (
                Profile::Pair {
                    socket: a,
                    token: ta,
                },
                Profile::Pair {
                    socket: b,
                    token: tb,
                },
            ) => a == b && ta.0 == tb.0,
            _ => false,
        }
    }
}

/// The only variables the child inherits: pi's launcher needs PATH (node) and HOME; nothing of Anvil's leaks.
const KEPT_ENV: [&str; 7] = ["PATH", "HOME", "USER", "LANG", "LC_ALL", "TMPDIR", "SHELL"];

#[derive(Clone, Debug)]
pub struct PiConfig {
    pub bin: PathBuf,
    /// Anvil's own pi config directory (`--agent-dir`), with a link to the user's `models.json`.
    pub agent_dir: PathBuf,
    /// Extra environment for the child (tests drive the fake pi with it).
    pub env: Vec<(String, String)>,
    /// How long pi may take to answer a command, start-up included.
    pub timeout: Duration,
}

impl PiConfig {
    /// `$ANVIL_PI` or `pi` from PATH; the agent dir `$ANVIL_PI_DIR`, or `pi/` in Anvil's data directory.
    pub fn new(data_dir: &std::path::Path) -> Self {
        Self {
            bin: std::env::var_os("ANVIL_PI").map_or_else(|| "pi".into(), PathBuf::from),
            agent_dir: std::env::var_os("ANVIL_PI_DIR")
                .map_or_else(|| data_dir.join("pi"), PathBuf::from),
            env: vec![],
            timeout: START_TIMEOUT,
        }
    }

    pub fn sessions(&self) -> PathBuf {
        self.agent_dir.join("sessions")
    }

    /// Creates the agent dir and points its `models.json` at the user's, so both see the same models. Without
    /// the user's file pi lists no models, and `Agent::models` says so.
    pub fn prepare(&self) -> Result<(), String> {
        std::fs::create_dir_all(self.sessions()).map_err(|e| e.to_string())?;
        let link = self.agent_dir.join("models.json");
        let theirs = dirs::home_dir().map(|h| h.join(".pi/agent/models.json"));
        if let Some(theirs) = theirs.filter(|t| t.exists())
            && std::fs::symlink_metadata(&link).is_err()
        {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&theirs, &link).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

pub struct Pi {
    child: Child,
    stdin: Mutex<ChildStdin>,
    pending: Pending,
    events: Arc<Mutex<Option<mpsc::UnboundedSender<Value>>>>,
    next_id: AtomicU64,
}

impl Pi {
    /// Starts pi in RPC mode under `profile`, with `args`.
    pub async fn spawn(
        config: &PiConfig,
        profile: &Profile,
        args: &[String],
    ) -> Result<Pi, String> {
        Self::spawn_for(config, profile, args, None).await
    }

    /// As `spawn`, with the chat id the child's `ANVIL_SESSION` names (Pair's extension uses it).
    pub async fn spawn_for(
        config: &PiConfig,
        profile: &Profile,
        args: &[String],
        session: Option<&str>,
    ) -> Result<Pi, String> {
        let mut command = Command::new(&config.bin);
        command.args(["--mode", "rpc", "--offline"]);
        let mut guard = None;
        let mut pair_env: Vec<(&str, String)> = Vec::new();
        match profile {
            Profile::Isolated => {
                command
                    .arg("--agent-dir")
                    .arg(&config.agent_dir)
                    .args(ISOLATED)
                    .current_dir(&config.agent_dir);
            }
            Profile::Review { cwd } => {
                // `--no-approve` is Plannotator's security requirement: without it pi trusts the checkout, and a
                // reviewed repo's own `.pi/` settings, extensions and skills would load.
                // Not sandboxed (docs/decisions.md), but never a search over the whole disk: Anvil's pi extension
                // refuses those, as Claude Code's deny rules do. Written afresh, so the run uses this build's rules.
                let path = config.agent_dir.join("anvil-sandbox.ts");
                std::fs::write(&path, include_str!("../../../kit/pi/anvil-sandbox.ts")).map_err(
                    |e| {
                        format!(
                            "pi's review guard could not be written ({}): {e}",
                            path.display()
                        )
                    },
                )?;
                command
                    .args(["--no-approve", "--exclude-tools", "edit,write", "-e"])
                    .arg(&path)
                    .current_dir(cwd);
                guard = Some(
                    serde_json::Value::from(crate::local::cli_dirs::disk_wide_search_patterns())
                        .to_string(),
                );
            }
            Profile::Pair { socket, token } => {
                let path = config.agent_dir.join("anvil-pair.ts");
                let socket_json = serde_json::to_string(&socket.display().to_string())
                    .map_err(|e| format!("Pair's socket path could not be encoded: {e}"))?;
                let source = include_str!("../../../kit/pi/anvil-pair.ts")
                    .replace("\"__ANVIL_SOCKET__\"", &socket_json);
                std::fs::write(&path, source).map_err(|e| {
                    format!(
                        "Pair's extension could not be written ({}): {e}",
                        path.display()
                    )
                })?;
                command
                    .arg("--agent-dir")
                    .arg(&config.agent_dir)
                    .args([
                        "--no-extensions",
                        "--no-skills",
                        "--no-context-files",
                        "--no-prompt-templates",
                        "--no-themes",
                        "--no-mcp",
                        "--no-builtin-tools",
                        "-e",
                    ])
                    .arg(&path)
                    .current_dir(&config.agent_dir);
                pair_env.push(("ANVIL_PAIR_TOKEN", token.0.clone()));
                pair_env.push(("ANVIL_PAIR_SOCKET", socket.display().to_string()));
                if let Some(session) = session {
                    pair_env.push(("ANVIL_SESSION", session.to_owned()));
                }
            }
        }
        command
            .args(args)
            .env_clear()
            .envs(
                KEPT_ENV
                    .iter()
                    .filter_map(|k| std::env::var_os(k).map(|v| (k, v))),
            )
            .envs(config.env.iter().cloned())
            .envs(guard.map(|g| ("ANVIL_DENY_BASH", g)))
            .envs(pair_env);
        // Pair never gets Anvil's MCP token; its extension has only the two Pair tools.
        if matches!(profile, Profile::Pair { .. }) {
            command.env_remove("ANVIL_MCP_TOKEN");
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Read continuously below: an undrained stderr pipe blocks the child once it fills.
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|e| format!("pi could not start ({}): {e}", config.bin.display()))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");

        let tail = Arc::new(Mutex::new(VecDeque::<u8>::new()));
        let err_task = {
            let tail = tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock().await;
                    t.extend(&buf[..n]);
                    let over = t.len().saturating_sub(STDERR_TAIL);
                    t.drain(..over);
                }
            })
        };

        let pending: Pending = Arc::default();
        let events: Arc<Mutex<Option<mpsc::UnboundedSender<Value>>>> = Arc::default();
        {
            let (pending, events) = (pending.clone(), events.clone());
            tokio::spawn(async move {
                // pi frames records on LF only; a line reader on bytes keeps U+2028 inside strings intact.
                let mut lines = BufReader::new(stdout).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let line = line.strip_suffix(b"\r").unwrap_or(&line);
                    let Ok(record) = serde_json::from_slice::<Value>(line) else {
                        continue;
                    };
                    if record["type"] == "response"
                        && let Some(id) = record["id"].as_str()
                        && let Some(reply) = pending.lock().await.remove(id)
                    {
                        let result = if record["success"] == false {
                            Err(record["error"]
                                .as_str()
                                .unwrap_or("pi refused the command")
                                .to_string())
                        } else {
                            Ok(record["data"].clone())
                        };
                        let _ = reply.send(result);
                        continue;
                    }
                    if let Some(tx) = events.lock().await.as_ref() {
                        let _ = tx.send(record);
                    }
                }
                // stdout closed: the child is exiting. Report its stderr with everything still waiting.
                let _ = err_task.await;
                let stderr =
                    String::from_utf8_lossy(&tail.lock().await.iter().copied().collect::<Vec<_>>())
                        .trim()
                        .to_string();
                let message = if stderr.is_empty() {
                    "pi exited".to_string()
                } else {
                    format!("pi exited: {stderr}")
                };
                for (_, reply) in pending.lock().await.drain() {
                    let _ = reply.send(Err(message.clone()));
                }
                if let Some(tx) = events.lock().await.take() {
                    let _ = tx.send(json!({"type": "process_exited", "message": message}));
                }
            });
        }

        Ok(Pi {
            child,
            stdin: Mutex::new(stdin),
            pending,
            events,
            next_id: AtomicU64::new(0),
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// Sends a command and waits for its response's `data`.
    pub async fn request(&self, mut command: Value, timeout: Duration) -> Result<Value, String> {
        let id = format!("req_{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        command["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);
        let mut line = serde_json::to_vec(&command).expect("json");
        line.push(b'\n');
        // A child that already closed stdin fails here, not with a panic: report it as pi's failure.
        let written = {
            let mut stdin = self.stdin.lock().await;
            match stdin.write_all(&line).await {
                Ok(()) => stdin.flush().await,
                Err(e) => Err(e),
            }
        };
        if let Err(e) = written {
            self.pending.lock().await.remove(&id);
            return Err(format!("pi is not running: {e}"));
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("pi exited".into()),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!("pi did not answer within {} s", timeout.as_secs()))
            }
        }
    }

    /// Session events from now on (one subscriber; a new one replaces the old). Ends after `process_exited`.
    pub async fn subscribe(&self) -> mpsc::UnboundedReceiver<Value> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.events.lock().await = Some(tx);
        rx
    }

    /// Ends the child now (cancelling a run terminates the pi subprocess).
    pub async fn kill(&mut self) {
        let _ = self.child.kill().await;
    }
}
