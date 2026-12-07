//! Anvil's own config directory for each agent CLI (goals/new-issue), beside the database: `cli/claude`
//! (`CLAUDE_CONFIG_DIR`) and `cli/pi` (`PI_CODING_AGENT_DIR`). Anvil installs what a New issue session needs there
//! from its binary (the issue skill, its MCP server), the way ida's image installed pi's, so the session runs plain
//! `claude` or `pi`. The reader's `~/.claude` and `~/.pi` are never written.

use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anvil_core::local::terminal::Kind;
use serde_json::{Value, json};

use crate::forgejo::host::Secret;

/// The skills Anvil installs: New issue's, goal setup's and group sessions' (goals/group-sessions).
const SKILLS: [(&str, &str); 3] = [
    ("new-issue", include_str!("../../kit/new-issue.md")),
    ("goal-setup", include_str!("../../kit/goal-setup.md")),
    ("group-session", include_str!("../../kit/group-session.md")),
];

/// pi extensions Anvil installs in its pi directory (pi loads `extensions/*.ts`): plan mode for group sessions.
const PI_EXTENSIONS: [(&str, &str); 2] = [
    ("anvil-plan.ts", include_str!("../../kit/pi/anvil-plan.ts")),
    ("anvil-stop.ts", include_str!("../../kit/pi/anvil-stop.ts")),
];

/// The MCP server's name in each CLI's config; its tools appear as `mcp__anvil__<tool>`.
const SERVER: &str = "anvil";

/// How long a CLI waits on one tool call: the reader may take their time over a proposal. pi: seconds; Claude
/// Code: milliseconds.
const WAIT_S: u64 = 24 * 60 * 60;

#[derive(Clone, Debug)]
pub struct CliDirs {
    root: PathBuf,
    token: Secret,
}

impl CliDirs {
    /// Opens `<data>/cli`, creating the MCP token on first use (mode 0600). The token stays across restarts, so a
    /// session that outlived an Anvil restart in the terminal helper can still reach Anvil's socket.
    pub fn open(data: &Path) -> std::io::Result<Self> {
        let root = data.join("cli");
        std::fs::create_dir_all(&root)?;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        let file = root.join("mcp-token");
        let token = match std::fs::read_to_string(&file) {
            Ok(t) if t.trim().len() == 64 => t.trim().to_owned(),
            _ => {
                let t = crate::local::terminals::random_hex(32);
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&file)?;
                std::io::Write::write_all(&mut f, t.as_bytes())?;
                t
            }
        };
        Ok(Self {
            root,
            token: Secret(token),
        })
    }

    /// The token every connection to Anvil's socket must name. Never log it.
    pub fn token(&self) -> &Secret {
        &self.token
    }

    pub fn dir(&self, kind: Kind) -> PathBuf {
        self.root.join(kind.as_str())
    }

    /// Installs the skills, the MCP entry and the Stop hook for Anvil's `socket` in both directories, and links pi's
    /// models and sign-ins. The MCP entry and the hook run this binary (`relay`). Anything else in them (what the
    /// reader installed) is kept. Every step is tried; the errors of those that failed come back together.
    pub fn write(&self, socket: &Path) -> std::io::Result<()> {
        let mut failed: Vec<String> = vec![];
        let mut step = |r: std::io::Result<()>| {
            if let Err(e) = r {
                failed.push(e.to_string());
            }
        };
        let bin = crate::local::terminals::helper_bin();
        let (bin, socket) = (bin.to_string_lossy(), socket.to_string_lossy());
        // Each CLI expands these from the session's environment when it starts the relay.
        let env = json!({
            "ANVIL_MCP_TOKEN": "${ANVIL_MCP_TOKEN}",
            "ANVIL_SESSION": "${ANVIL_SESSION}",
        });
        let args = json!(["mcp", socket]);
        for kind in [Kind::Claude, Kind::Pi] {
            for (name, text) in SKILLS {
                let skill = self.dir(kind).join("skills").join(name);
                step(
                    std::fs::create_dir_all(&skill)
                        .and_then(|()| std::fs::write(skill.join("SKILL.md"), text)),
                );
            }
        }
        let extensions = self.dir(Kind::Pi).join("extensions");
        for (name, text) in PI_EXTENSIONS {
            step(std::fs::create_dir_all(&extensions).and_then(|()| {
                std::fs::write(
                    extensions.join(name),
                    text.replace("\"__ANVIL_SOCKET__\"", &json!(socket).to_string()),
                )
            }));
        }
        // Claude Code keeps its own state in `.claude.json` too: only `mcpServers.anvil` is ours.
        step(merge(
            &self.dir(Kind::Claude).join(".claude.json"),
            &["mcpServers", SERVER],
            json!({ "type": "stdio", "command": bin, "args": args, "env": env }),
        ));
        step(merge(
            &self.dir(Kind::Pi).join("mcp.json"),
            &["mcpServers", SERVER],
            json!({ "command": bin, "args": args, "env": env, "timeout": WAIT_S,
                    "description": "Anvil: propose issues and goal setups to the reader" }),
        ));
        // Commits and PRs are the reader's: no Co-Authored-By trailer, no "Generated with" line.
        step(merge(
            &self.dir(Kind::Claude).join("settings.json"),
            &["attribution"],
            json!({ "commit": "", "pr": "" }),
        ));
        // A group session with open steps is sent back to work once when it stops (`mcp::stop`). The command runs
        // with the session's environment, so the relay finds the token and session there.
        step(merge(
            &self.dir(Kind::Claude).join("settings.json"),
            &["hooks", "Stop"],
            json!([{ "hooks": [{
                "type": "command",
                "command": format!("{} hook stop {}", quoted(&bin), quoted(&socket)),
            }] }]),
        ));
        // The draft gate: a group session's plan waits for the reader in Anvil before it leaves plan mode
        // (`mcp::plan`); any other session passes. A day's timeout: the reader may take their time.
        step(merge(
            &self.dir(Kind::Claude).join("settings.json"),
            &["hooks", "PreToolUse"],
            json!([{ "matcher": "ExitPlanMode", "hooks": [{
                "type": "command",
                "command": format!("{} hook plan {}", quoted(&bin), quoted(&socket)),
                "timeout": 86400,
            }] }]),
        ));
        // pi's model servers and keys stay the reader's: linked, never copied (as `PiConfig::prepare` does).
        if let Some(theirs) = dirs::home_dir().map(|h| h.join(".pi/agent")) {
            for name in ["models.json", "auth.json"] {
                let (from, link) = (theirs.join(name), self.dir(Kind::Pi).join(name));
                if from.exists() && std::fs::symlink_metadata(&link).is_err() {
                    step(std::os::unix::fs::symlink(&from, &link));
                }
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(std::io::Error::other(failed.join("; ")))
        }
    }

    /// What a New issue session's environment gets: its CLI directory, the MCP token and its own id.
    pub fn env(&self, kind: Kind, session: &str) -> Vec<(String, String)> {
        let mut env = vec![
            ("ANVIL_MCP_TOKEN".to_owned(), self.token.0.clone()),
            ("ANVIL_SESSION".to_owned(), session.to_owned()),
        ];
        let dir = self.dir(kind).to_string_lossy().into_owned();
        match kind {
            Kind::Claude => {
                env.push(("CLAUDE_CONFIG_DIR".to_owned(), dir));
                env.push(("MCP_TOOL_TIMEOUT".to_owned(), (WAIT_S * 1000).to_string()));
            }
            Kind::Pi => env.push(("PI_CODING_AGENT_DIR".to_owned(), dir)),
            Kind::Shell => {}
        }
        env
    }
}

/// `text` as one shell word.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}
/// Sets the key at `keys` (e.g. `mcpServers.anvil`) in the JSON file at `path`, keeping every other key. An
/// unreadable file is left alone (it is the CLI's or the reader's) and reported.
fn merge(path: &Path, keys: &[&str], entry: Value) -> std::io::Result<()> {
    let mut doc = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|e| {
            std::io::Error::other(format!(
                "{} is not JSON ({e}); left as it is",
                path.display()
            ))
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e),
    };
    let Some(obj) = doc.as_object_mut() else {
        return Err(std::io::Error::other(format!(
            "{} is not a JSON object",
            path.display()
        )));
    };
    let (last, parents) = keys.split_last().expect("a key");
    let mut at = obj;
    for k in parents {
        let next = at.entry(*k).or_insert_with(|| json!({}));
        if !next.is_object() {
            *next = json!({});
        }
        at = next.as_object_mut().expect("an object");
    }
    if at.get(*last) == Some(&entry) {
        // Unchanged: leave the file alone, so a running CLI's own writes to it are never raced.
        return Ok(());
    }
    at.insert((*last).to_owned(), entry);
    let tmp = path.with_extension("anvil-tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&doc).expect("JSON serializes"),
    )?;
    std::fs::rename(&tmp, path)
}
