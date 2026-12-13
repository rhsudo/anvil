//! The reader's essentials in Anvil's own CLI directories (docs/decisions.md, "Agent sessions: Anvil's CLI directories
//! with the reader's essentials"): i-have-adhd and ponytail in Claude Code's and pi's, pi-subagents in pi's. Detected
//! with each CLI's own list, installed or updated with each project's documented commands, run as the reader's agent
//! command through their login shell with the CLI's directory set to Anvil's. One run at a time, off the server's
//! loop; a session never waits for one, and a failed tool never stops a session.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anvil_core::local::terminal::Kind;
use sqlx::SqlitePool;
use tokio::sync::watch;

use crate::actors::AppError;
use crate::local::cli_dirs::CliDirs;
use crate::otp::{CallError, ChildSpec, Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1::{SessionTool, WatchSessionToolsResponse};
use crate::{casts, requests};

/// One tool in one CLI: the text its CLI's list shows once it is installed, and its project's documented commands.
struct Tool {
    name: &'static str,
    kind: Kind,
    listed: &'static str,
    install: &'static [&'static [&'static str]],
    update: &'static [&'static [&'static str]],
}

/// The fixed set, with each project's documented commands (their INSTALL.md and README).
const TOOLS: [Tool; 5] = [
    Tool {
        name: "i-have-adhd",
        kind: Kind::Claude,
        listed: "i-have-adhd@i-have-adhd",
        install: &[
            &["plugin", "marketplace", "add", "ayghri/i-have-adhd"],
            &["plugin", "install", "i-have-adhd@i-have-adhd"],
        ],
        update: &[
            &["plugin", "marketplace", "update", "i-have-adhd"],
            &["plugin", "update", "i-have-adhd@i-have-adhd"],
        ],
    },
    Tool {
        name: "ponytail",
        kind: Kind::Claude,
        listed: "ponytail@ponytail",
        install: &[
            &["plugin", "marketplace", "add", "DietrichGebert/ponytail"],
            &["plugin", "install", "ponytail@ponytail"],
        ],
        update: &[
            &["plugin", "marketplace", "update", "ponytail"],
            &["plugin", "update", "ponytail@ponytail"],
        ],
    },
    Tool {
        name: "i-have-adhd",
        kind: Kind::Pi,
        listed: "ayghri/i-have-adhd",
        install: &[&["install", "https://github.com/ayghri/i-have-adhd"]],
        update: &[&["update", "https://github.com/ayghri/i-have-adhd"]],
    },
    Tool {
        name: "ponytail",
        kind: Kind::Pi,
        listed: "DietrichGebert/ponytail",
        install: &[&["install", "git:github.com/DietrichGebert/ponytail"]],
        update: &[&["update", "git:github.com/DietrichGebert/ponytail"]],
    },
    Tool {
        name: "pi-subagents",
        kind: Kind::Pi,
        listed: "@tintinweb/pi-subagents",
        install: &[&["install", "npm:@tintinweb/pi-subagents"]],
        update: &[&["update", "npm:@tintinweb/pi-subagents"]],
    },
];

/// sandbox-runtime, which Anvil's pi extension `anvil-sandbox.ts` runs a pi purpose session's commands under. npm
/// installs it into Anvil's pi directory, whose `node_modules` the extensions in its `extensions/` resolve, at this pinned
/// version (the root `package.json` pins the same one for the kit's tests; docs/decisions.md).
pub const SANDBOX_RUNTIME: (&str, &str) = ("@anthropic-ai/sandbox-runtime", "0.0.83");

/// The version of sandbox-runtime installed in the pi directory `dir`, if any.
fn sandbox_runtime_version(dir: &Path) -> Option<String> {
    let manifest = dir
        .join("node_modules")
        .join(SANDBOX_RUNTIME.0)
        .join("package.json");
    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    Some(doc["version"].as_str()?.to_owned())
}

/// npm's command installing the pinned sandbox-runtime into the pi directory `dir`.
fn sandbox_runtime_install(dir: &Path) -> Vec<String> {
    let (name, version) = SANDBOX_RUNTIME;
    vec![
        "npm".into(),
        "install".into(),
        "--prefix".into(),
        dir.to_string_lossy().into_owned(),
        "--save-exact".into(),
        "--no-audit".into(),
        "--no-fund".into(),
        format!("{name}@{version}"),
    ]
}

/// Each CLI's documented list of what it has installed.
fn list(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Claude => &["plugin", "list"],
        _ => &["list"],
    }
}

/// How long one command may run: an install fetches from the network.
const LIMIT: Duration = Duration::from_secs(5 * 60);

/// A cheap handle to the `session_tools` server; the state outlives its restarts, so the page's stream does too.
#[derive(Clone)]
pub struct SessionTools {
    server: Handle<SessionToolsServer>,
    state: Arc<watch::Sender<WatchSessionToolsResponse>>,
}

impl Default for SessionTools {
    fn default() -> Self {
        let tools = TOOLS
            .iter()
            .map(|t| (t.name, t.kind))
            .chain([("sandbox-runtime", Kind::Pi)])
            .map(|(name, kind)| SessionTool {
                tool: name.to_owned(),
                cli: kind.as_str().to_owned(),
                state: "unknown".to_owned(),
                ..Default::default()
            })
            .collect();
        Self {
            server: Handle::new(),
            state: Arc::new(
                watch::channel(WatchSessionToolsResponse {
                    tools,
                    ..Default::default()
                })
                .0,
            ),
        }
    }
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Session tools are unavailable: {e}"))
}

impl SessionTools {
    pub fn child_spec(&self, pool: SqlitePool, cli: CliDirs) -> ChildSpec {
        ChildSpec::worker(
            "session_tools",
            &self.server,
            (self.state.clone(), pool, cli),
        )
    }

    pub fn watch(&self) -> watch::Receiver<WatchSessionToolsResponse> {
        self.state.subscribe()
    }

    /// Installs what is missing, or with `update` updates everything; answers when the run is done.
    pub async fn run(&self, update: bool) -> Result<(), AppError> {
        self.server
            .send(tools::Run { update })
            .await
            .map_err(down)?
    }
}

pub mod tools {
    use super::*;

    pub struct Run {
        pub update: bool,
    }

    requests!(SessionToolsServer, Call {
        Run => Result<(), AppError>, timeout = INFINITY;
    });
    casts!(SessionToolsServer, Cast {});
}

pub struct SessionToolsServer {
    state: Arc<watch::Sender<WatchSessionToolsResponse>>,
    pool: SqlitePool,
    cli: CliDirs,
    running: bool,
}

impl GenServer for SessionToolsServer {
    type Args = (
        Arc<watch::Sender<WatchSessionToolsResponse>>,
        SqlitePool,
        CliDirs,
    );
    type Call = tools::Call;
    type Cast = tools::Cast;
    type Info = ();

    async fn init((state, pool, cli): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        // A restart dropped any run it had going: what it was doing is no longer known.
        state.send_modify(|s| {
            s.running = false;
            for t in &mut s.tools {
                if matches!(t.state.as_str(), "installing" | "updating") {
                    t.state = "unknown".into();
                }
            }
        });
        Ok(Self {
            state,
            pool,
            cli,
            running: false,
        })
    }
}

impl HandleCall<tools::Run> for SessionToolsServer {
    async fn handle_call(
        &mut self,
        tools::Run { update }: tools::Run,
        _: &Ctx<Self>,
    ) -> Reply<Self, tools::Run> {
        if self.running {
            return Reply::now(Err(AppError::Precondition(
                "Session tools are being installed or updated already: wait for that run.".into(),
            )));
        }
        self.running = true;
        self.state.send_modify(|s| s.running = true);
        let (state, pool, cli) = (self.state.clone(), self.pool.clone(), self.cli.clone());
        Reply::then(async move {
            let done = run(&state, &pool, &cli, update).await;
            move |s: &mut SessionToolsServer| {
                s.running = false;
                s.state.send_modify(|x| x.running = false);
                done
            }
        })
    }
}

/// One run: for each CLI, its list, then each of its tools installed (missing) or updated (`update`), and listed
/// again to see where it stands. A failing command is kept with its output; the next tool still runs.
async fn run(
    state: &watch::Sender<WatchSessionToolsResponse>,
    pool: &SqlitePool,
    cli: &CliDirs,
    update: bool,
) -> Result<(), AppError> {
    let commands = crate::actors::terminals(pool).await?;
    let set = |i: usize, to: &str, output: String| {
        state.send_modify(|s| {
            s.tools[i].state = to.to_owned();
            s.tools[i].output = output;
        });
    };
    for kind in [Kind::Claude, Kind::Pi] {
        let command = match kind {
            Kind::Claude => &commands.claude_command,
            _ => &commands.pi_command,
        };
        let dir = cli.dir(kind);
        let mine = TOOLS.iter().enumerate().filter(|(_, t)| t.kind == kind);
        let (ok, listed) = exec(kind, command, list(kind), &dir).await;
        if !ok {
            for (i, _) in mine {
                set(i, "failed", listed.clone());
            }
            continue;
        }
        for (i, tool) in mine {
            let present = listed.contains(tool.listed);
            if present && !update {
                set(i, "installed", String::new());
                continue;
            }
            set(
                i,
                if present { "updating" } else { "installing" },
                String::new(),
            );
            let mut log = String::new();
            let mut failed = false;
            for args in if present { tool.update } else { tool.install } {
                let (ok, out) = exec(kind, command, args, &dir).await;
                failed |= !ok;
                log += &format!("$ {} {}\n{out}\n", kind.as_str(), args.join(" "));
            }
            let (ok, now) = exec(kind, command, list(kind), &dir).await;
            let installed = ok && now.contains(tool.listed);
            if !ok {
                log += &format!("$ {} {}\n{now}\n", kind.as_str(), list(kind).join(" "));
            }
            // A step that failed (a marketplace already added, say) matters only if the tool still isn't there; an
            // update that failed keeps the tool, and shows why.
            let output = if failed || !installed {
                log
            } else {
                String::new()
            };
            set(i, if installed { "installed" } else { "failed" }, output);
        }
    }
    // sandbox-runtime, last in the list: pinned, so an update installs only a missing or other version.
    let (i, dir) = (TOOLS.len(), cli.dir(Kind::Pi));
    if sandbox_runtime_version(&dir).as_deref() == Some(SANDBOX_RUNTIME.1) {
        set(i, "installed", String::new());
    } else {
        set(i, "installing", String::new());
        let argv = sandbox_runtime_install(&dir);
        let (_, out) = login(&argv, &[]).await;
        let installed = sandbox_runtime_version(&dir).as_deref() == Some(SANDBOX_RUNTIME.1);
        let output = if installed {
            String::new()
        } else {
            format!("$ {}\n{out}\n", argv.join(" "))
        };
        set(i, if installed { "installed" } else { "failed" }, output);
    }
    Ok(())
}

/// The reader's agent command (Settings → Terminals; empty runs `claude` or `pi`) with `args`, through their login
/// shell so an Anvil started outside one finds it on PATH, with the CLI's directory set to Anvil's. Exit status, and
/// the last lines of stdout and stderr together.
async fn exec(kind: Kind, command: &str, args: &[&str], dir: &Path) -> (bool, String) {
    let command = match command.trim() {
        "" => kind.default_command(),
        c => c,
    };
    // shortcut: a command with its own flags gets the subcommand after them; split such a command in Settings if
    // a CLI refuses that.
    let Some(argv) = shlex::split(command).filter(|a| !a.is_empty()) else {
        return (false, format!("Cannot read the command: {command}"));
    };
    let var = match kind {
        Kind::Claude => "CLAUDE_CONFIG_DIR",
        _ => "PI_CODING_AGENT_DIR",
    };
    let argv: Vec<String> = argv
        .into_iter()
        .chain(args.iter().map(|a| (*a).to_owned()))
        .collect();
    login(&argv, &[(var, dir)]).await
}

/// `argv` through the reader's login shell, with `env` added. Exit status, and the last lines of stdout and stderr
/// together.
async fn login(argv: &[String], env: &[(&str, &Path)]) -> (bool, String) {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = tokio::process::Command::new(shell);
    cmd.args(["-l", "-c", "exec 2>&1\nexec \"$@\"", "anvil"])
        .args(argv)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(LIMIT, cmd.output()).await {
        Err(_) => (
            false,
            "It ran longer than 5 minutes and was stopped.".into(),
        ),
        Ok(Err(e)) => (false, format!("Could not run {}: {e}", argv[0])),
        Ok(Ok(out)) => (
            out.status.success(),
            tail(&String::from_utf8_lossy(&out.stdout)),
        ),
    }
}

/// The last 40 lines.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tools_find_sandbox_runtime_where_the_pi_extensions_resolve_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(sandbox_runtime_version(dir.path()), None);
        let at = dir.path().join("node_modules").join(SANDBOX_RUNTIME.0);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("package.json"), r#"{"version":"0.0.1"}"#).unwrap();
        assert_eq!(
            sandbox_runtime_version(dir.path()).as_deref(),
            Some("0.0.1")
        );
        let argv = sandbox_runtime_install(dir.path());
        assert_eq!(
            &argv[..4],
            ["npm", "install", "--prefix", &dir.path().to_string_lossy()]
        );
        assert_eq!(argv.last().unwrap(), "@anthropic-ai/sandbox-runtime@0.0.83");
        // The kit's tests run the same version.
        let root: serde_json::Value =
            serde_json::from_str(include_str!("../../../../package.json")).unwrap();
        assert_eq!(
            root["devDependencies"][SANDBOX_RUNTIME.0],
            SANDBOX_RUNTIME.1
        );
    }
}
