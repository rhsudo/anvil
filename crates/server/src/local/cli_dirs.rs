//! Anvil's own config directory for each agent CLI (goals/new-issue), beside the database: `cli/claude`
//! (`CLAUDE_CONFIG_DIR`) and `cli/pi` (`PI_CODING_AGENT_DIR`). Anvil installs what a New issue session needs there
//! from its binary (the issue skill, its MCP server), the way ida's image installed pi's, so the session runs plain
//! `claude` or `pi`. The reader's `~/.claude` and `~/.pi` are never written.

use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anvil_core::ai::review::{FINDING_DESCRIPTION, FINDING_REASONING};
use anvil_core::local::terminal::Kind;

use crate::local::terminals::{Driver, Purpose};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::forge::Secret;

/// The skills Anvil installs: New issue's, goal setup's, group sessions' (goals/group-sessions), the review session's
/// (.ai/review-session.md), the plan council's and the orchestrator's (Orchestrate, issue b8edd650).
pub const SKILLS: [(&str, &str); 6] = [
    ("new-issue", include_str!("../../kit/new-issue.md")),
    ("goal-setup", include_str!("../../kit/goal-setup.md")),
    ("group-session", include_str!("../../kit/group-session.md")),
    ("reviewer", include_str!("../../kit/reviewer.md")),
    ("council", include_str!("../../kit/council.md")),
    ("orchestrator", include_str!("../../kit/orchestrator.md")),
];

/// A repository session's commands for the reader (`/issue`, `/goal`, `/group`): each names Anvil's tools in
/// order and where the reader decides; the tools work without them. Claude Code reads them from a plugin directory, pi
/// from a launch extension, both under `cli/terminal/` and passed for that launch only.
pub const COMMANDS: [(&str, &str); 3] = [
    ("issue", include_str!("../../kit/commands/issue.md")),
    ("goal", include_str!("../../kit/commands/goal.md")),
    ("group", include_str!("../../kit/commands/group.md")),
];

/// A command file's description (its frontmatter) and body.
fn command_parts(text: &str) -> (&str, &str) {
    let rest = text.strip_prefix("---\n").unwrap_or(text);
    match rest.split_once("\n---\n") {
        Some((front, body)) => (
            front.strip_prefix("description: ").unwrap_or(front).trim(),
            body.trim(),
        ),
        None => ("", text.trim()),
    }
}

/// The inbox's pi extension: in Anvil's pi directory, and loaded (`-e`) by ordinary and repository pi sessions.
const PI_INBOX: &str = include_str!("../../kit/pi/anvil-inbox.ts");

/// pi extensions Anvil installs in its pi directory (pi loads `extensions/*.ts`): plan mode for group sessions, the
/// Stop gate, the branch guard, the inbox, and the OS sandbox for purpose sessions (it resolves sandbox-runtime from
/// the directory's `node_modules`, `session_tools::SANDBOX_RUNTIME`).
const PI_EXTENSIONS: [(&str, &str); 6] = [
    ("anvil-plan.ts", include_str!("../../kit/pi/anvil-plan.ts")),
    (
        "anvil-sandbox.ts",
        include_str!("../../kit/pi/anvil-sandbox.ts"),
    ),
    ("anvil-git.ts", include_str!("../../kit/pi/anvil-git.ts")),
    ("anvil-stop.ts", include_str!("../../kit/pi/anvil-stop.ts")),
    ("anvil-inbox.ts", PI_INBOX),
    (
        "anvil-research.ts",
        include_str!("../../kit/pi/anvil-research.ts"),
    ),
];

/// Claude Code with no cloud features and nothing that spends tokens unasked (docs/decisions.md, "Agent sessions:
/// Anvil's CLI directories with the reader's essentials"): settings keys where Claude Code has them, its `env` block
/// otherwise. Each is set on its own, so Claude's and the reader's other keys stay.
fn claude_settings() -> [(&'static str, Value); 7] {
    [
        ("remoteControlAtStartup", json!(false)),
        ("enableArtifact", json!(false)),
        ("enableWorkflows", json!(false)),
        ("awaySummaryEnabled", json!(false)),
        ("promptSuggestionEnabled", json!(false)),
        ("spinnerTipsEnabled", json!(false)),
        ("feedbackDrafts", json!("off")),
    ]
}
const CLAUDE_ENV: [(&str, &str); 13] = [
    // Network and cloud: auto-updates, telemetry, error reporting, feedback and surveys in one.
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
    ("CLAUDE_CODE_DISABLE_AGENT_VIEW", "1"),
    ("CLAUDE_CODE_DISABLE_SHIP", "1"),
    ("CLAUDE_CODE_DISABLE_ARTIFACT", "1"),
    ("CLAUDE_CODE_DISABLE_WORKFLOWS", "1"),
    // `/loop` and scheduled tasks: hidden background model work (invariant 6).
    ("CLAUDE_CODE_DISABLE_CRON", "1"),
    // Tokens.
    ("CLAUDE_CODE_DISABLE_FAST_MODE", "1"),
    ("CLAUDE_CODE_DISABLE_ULTRATHINK", "1"),
    ("CLAUDE_CODE_FORK_SUBAGENT", "0"),
    ("CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH", "1"),
    ("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1"),
    // ponytail's documented level setting, in the config too (sessions also get it in their environment).
    ("PONYTAIL_DEFAULT_MODE", PONYTAIL_MODE),
];

/// ponytail's level in Anvil's sessions.
const PONYTAIL_MODE: &str = "ultra";

/// The build tools' caches of every sandboxed session, in the home folder: the only one a session may write.
/// `SESSION_ENV` points the tools at it.
const SESSION_CACHE: &str = ".cache/anvil-sessions";

/// What each sandboxed session's shell commands run first (`CliDirs::session_env`).
const SESSION_ENV: &str = include_str!("../../kit/session-env.sh");

/// The MCP server's name in each CLI's config; its tools appear as `mcp__anvil__<tool>`.
const SERVER: &str = "anvil";

/// How long a CLI waits on one tool call: the reader may take their time over a proposal. pi: seconds; Claude
/// Code: milliseconds.
const WAIT_S: u64 = 24 * 60 * 60;

#[derive(Clone, Debug)]
pub struct CliDirs {
    root: PathBuf,
    /// What each session's MCP token is made from (`session_token`); it never leaves Anvil. Shared by every clone, so
    /// they all follow `rotate`.
    key: Arc<watch::Sender<Secret>>,
    /// Whether this machine can sandbox (`sandbox_available`); a test swaps it.
    can_sandbox: fn() -> Result<(), String>,
}

impl CliDirs {
    /// Opens `<data>/cli`, creating the MCP key on first use (mode 0600). The key stays across restarts, so a
    /// session that outlived an Anvil restart in the terminal helper can still reach Anvil's socket.
    pub fn open(data: &Path) -> std::io::Result<Self> {
        let root = data.join("cli");
        std::fs::create_dir_all(&root)?;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        // The one token every session once shared: sessions still know it, so it opens nothing and makes no key.
        match std::fs::remove_file(root.join("mcp-token")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let file = root.join("mcp-key");
        // The mode it was left with isn't trusted.
        match std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let key = match std::fs::read_to_string(&file) {
            Ok(t) if t.trim().len() == 64 => Secret(t.trim().to_owned()),
            _ => new_key(&file)?,
        };
        Ok(Self {
            root,
            key: Arc::new(watch::channel(key).0),
            can_sandbox: sandbox_available,
        })
    }

    /// Makes a new key: every session's token stops working until its CLI is started again. An error leaves the old
    /// key in use. Only the terminals actor calls it (`Terminals::revoke_access`).
    pub fn rotate(&self) -> std::io::Result<()> {
        self.key.send_replace(new_key(&self.root.join("mcp-key"))?);
        Ok(())
    }

    /// The token a connection to Anvil's socket must name to speak for `session`. Never log it.
    pub fn session_token(&self, session: &str) -> Secret {
        Secret(session_token(&self.key.borrow().0, session))
    }

    /// `text` (what `session`'s terminal showed) with its MCP token masked, to be stored.
    pub fn redact(&self, session: &str, text: &str) -> String {
        mask(&self.session_token(session).0, text)
    }

    pub fn dir(&self, kind: Kind) -> PathBuf {
        self.root.join(kind.as_str())
    }

    /// Where an ordinary terminal session's Anvil server is described: the reader's own CLI setup, plus this, added
    /// for the one launch (Claude Code's `--mcp-config` file, pi's `-e` extension), so their directories stay untouched.
    fn terminal(&self) -> PathBuf {
        self.root.join("terminal")
    }

    /// What an ordinary Claude Code or pi session started by Anvil adds to its command: Anvil's MCP server for this
    /// launch, and the inbox (Claude Code's hooks with Plannotator off, pi's extension). A shell gets nothing.
    pub fn terminal_args(&self, kind: Kind) -> Vec<String> {
        let file = |name: &str| self.terminal().join(name).to_string_lossy().into_owned();
        match kind {
            // Its settings turn Plannotator off and add the inbox's hooks (`write`).
            Kind::Claude => vec![
                "--mcp-config".to_owned(),
                file("claude-mcp.json"),
                "--settings".to_owned(),
                file("claude-repo-settings.json"),
            ],
            Kind::Pi => vec![
                "-e".to_owned(),
                file("anvil-mcp.ts"),
                "-e".to_owned(),
                file("anvil-inbox.ts"),
            ],
            Kind::Shell => vec![],
        }
    }

    /// `SESSION_ENV` as installed, where no session may write.
    fn session_env(&self) -> PathBuf {
        self.root.join("session-env.sh")
    }

    /// An ordinary terminal session's environment: its own MCP token and its id, as a purpose session gets them, without
    /// Anvil's CLI directory (the reader's own setup runs).
    pub fn terminal_env(&self, session: &str) -> Vec<(String, String)> {
        vec![
            ("ANVIL_MCP_TOKEN".to_owned(), self.session_token(session).0),
            ("ANVIL_SESSION".to_owned(), session.to_owned()),
        ]
    }

    /// A repository session runs the reader's own setup, like an ordinary one (their memories, conversations and
    /// plugins), plus what an ordinary one gets (`terminal_args`: its settings carry the draft gate on leaving plan
    /// mode) and the reader's commands. No group Stop gate and no branch guard: it orchestrates itself.
    pub fn repo_args(&self, kind: Kind) -> Vec<String> {
        let mut args = self.terminal_args(kind);
        let file = |name: &str| self.terminal().join(name).to_string_lossy().into_owned();
        match kind {
            Kind::Claude => args.extend(["--plugin-dir".to_owned(), file("anvil-repo-plugin")]),
            Kind::Pi => args.extend(["-e".to_owned(), file("anvil-repo.ts")]),
            Kind::Shell => {}
        }
        args
    }

    /// An Anvil skill's file, for a repository session to read: it runs the reader's own setup, which doesn't load
    /// Anvil's skills.
    pub fn skill_file(&self, kind: Kind, name: &str) -> PathBuf {
        self.dir(kind).join("skills").join(name).join("SKILL.md")
    }

    /// A repository session's environment: an ordinary one's, with the long tool timeout a proposal waiting for the
    /// reader needs.
    pub fn repo_env(&self, kind: Kind, session: &str) -> Vec<(String, String)> {
        let mut env = self.terminal_env(session);
        if kind == Kind::Claude {
            env.push(("MCP_TOOL_TIMEOUT".to_owned(), (WAIT_S * 1000).to_string()));
        }
        env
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
        // Ordinary terminal sessions: the same entry for one launch (`terminal_args`), rewritten at every start.
        let entry = json!({ "command": bin, "args": args, "env": env });
        let mut claude_entry = entry.clone();
        claude_entry["type"] = json!("stdio");
        step(std::fs::create_dir_all(self.terminal()).and_then(|()| {
            std::fs::write(
                self.terminal().join("claude-mcp.json"),
                json!({ "mcpServers": { SERVER: claude_entry } }).to_string(),
            )?;
            // A repository or ordinary session's extra Claude Code settings, layered on the reader's own (`--settings`).
            // Plannotator also hooks ExitPlanMode and would take the plan first, and its inbox would compete with
            // Anvil's: off in this session. The inbox hook hands the session what was given to it (`relay::inbox`).
            let inbox_hook = json!([{ "hooks": [{
                "type": "command",
                "command": format!("{} hook inbox {}", quoted(&bin), quoted(&socket)),
            }] }]);
            std::fs::write(
                self.terminal().join("claude-repo-settings.json"),
                json!({
                    "hooks": {
                        "PreToolUse": [{ "matcher": "ExitPlanMode", "hooks": [{
                            "type": "command",
                            "command": format!("{} hook plan {}", quoted(&bin), quoted(&socket)),
                            "timeout": 86400,
                        }] }],
                        "PostToolUse": inbox_hook,
                        "Stop": inbox_hook,
                    },
                    "enabledPlugins": { "plannotator@plannotator": false },
                })
                .to_string(),
            )?;
            // The reader's commands: a Claude Code plugin directory and a pi extension.
            let plugin = self.terminal().join("anvil-repo-plugin");
            std::fs::create_dir_all(plugin.join(".claude-plugin"))?;
            std::fs::create_dir_all(plugin.join("commands"))?;
            // `/finish` went with the group tools (ANVIL-365 group 4): the goal's work session finishes its groups.
            match std::fs::remove_file(plugin.join("commands/finish.md")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            std::fs::write(
                plugin.join(".claude-plugin/plugin.json"),
                json!({ "name": "anvil", "description": "Anvil's commands for a repository session" }).to_string(),
            )?;
            let mut pi_commands = serde_json::Map::new();
            for (name, text) in COMMANDS {
                std::fs::write(plugin.join("commands").join(format!("{name}.md")), text)?;
                let (description, body) = command_parts(text);
                pi_commands.insert(
                    name.to_owned(),
                    json!({ "description": description, "body": body }),
                );
            }
            std::fs::write(
                self.terminal().join("anvil-repo.ts"),
                format!(
                    "// Written by Anvil at start: the reader's commands in a repository session it started.\n\
                     type Pi = {{ registerCommand(name: string, o: {{ description: string; handler: (args: string) => Promise<void> }}): void; \
                     sendUserMessage(text: string): void }};\n\
                     const commands: Record<string, {{ description: string; body: string }}> = {};\n\
                     export default function (pi: Pi) {{\n\
                     \tfor (const [name, c] of Object.entries(commands)) {{\n\
                     \t\tpi.registerCommand(name, {{ description: c.description, handler: async (args) => pi.sendUserMessage(c.body.replaceAll('$ARGUMENTS', args.trim())) }});\n\
                     \t}}\n}}\n",
                    Value::Object(pi_commands)
                ),
            )?;
            std::fs::write(
                self.terminal().join("anvil-mcp.ts"),
                format!(
                    "// Written by Anvil at start: its MCP server for an ordinary pi session it started (pi's own setup \
                     otherwise).\nexport default function (pi: {{ registerMcpServer(name: string, config: object): void }}) \
                     {{\n\tpi.registerMcpServer({}, {});\n}}\n",
                    json!(SERVER),
                    // pi's own default is 60s: a proposal waits for the reader, a step for its verify.
                    {
                        let mut pi_entry = entry.clone();
                        pi_entry["timeout"] = json!(WAIT_S);
                        pi_entry
                    }
                ),
            )
        }));
        step(std::fs::write(self.session_env(), SESSION_ENV));
        // bubblewrap grants only a folder that exists.
        if let Some(home) = dirs::home_dir() {
            step(std::fs::create_dir_all(home.join(SESSION_CACHE)));
        }
        let with_socket =
            |text: &str| text.replace("\"__ANVIL_SOCKET__\"", &json!(socket).to_string());
        step(std::fs::create_dir_all(self.terminal()).and_then(|()| {
            std::fs::write(
                self.terminal().join("anvil-inbox.ts"),
                with_socket(PI_INBOX),
            )
        }));
        for kind in [Kind::Claude, Kind::Pi] {
            // The group planner folded into the group session (ANVIL-365 group 4): its installed copy goes.
            match std::fs::remove_dir_all(self.dir(kind).join("skills/group-planner")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => step(Err(e)),
                _ => {}
            }
            for (name, text) in SKILLS {
                // The reviewer's wording for a finding, shared with the built-in review and record_review's schema.
                let text = text
                    .replace("{FINDING_DESCRIPTION}", FINDING_DESCRIPTION)
                    .replace("{FINDING_REASONING}", FINDING_REASONING);
                let skill = self.dir(kind).join("skills").join(name);
                step(
                    std::fs::create_dir_all(&skill)
                        .and_then(|()| std::fs::write(skill.join("SKILL.md"), text)),
                );
            }
        }
        let extensions = self.dir(Kind::Pi).join("extensions");
        for (name, text) in PI_EXTENSIONS {
            step(
                std::fs::create_dir_all(&extensions)
                    .and_then(|()| std::fs::write(extensions.join(name), with_socket(text))),
            );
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
        // Leaving plan mode asks Anvil (`mcp::plan`): an unattended session passes at once (a work session's gate is
        // propose_steps), the reader's own keep Claude Code's dialog. A day's timeout: the reader may take their time. Beside it the branch
        // guard: Anvil makes branches and worktrees and pushes, so a session's Bash may not (`relay::git`).
        step(merge(
            &self.dir(Kind::Claude).join("settings.json"),
            &["hooks", "PreToolUse"],
            json!([{ "matcher": "ExitPlanMode", "hooks": [{
                "type": "command",
                "command": format!("{} hook plan {}", quoted(&bin), quoted(&socket)),
                "timeout": 86400,
            }] }, { "matcher": "Bash", "hooks": [{
                "type": "command",
                "command": format!("{} hook git {}", quoted(&bin), quoted(&socket)),
            }] }]),
        ));
        // What the inbox gave the session, after each tool (`relay::inbox`). Its Stop is `hook stop` above, which hands
        // it over too once the group lets the session stop.
        step(merge(
            &self.dir(Kind::Claude).join("settings.json"),
            &["hooks", "PostToolUse"],
            json!([{ "hooks": [{
                "type": "command",
                "command": format!("{} hook inbox {}", quoted(&bin), quoted(&socket)),
            }] }]),
        ));
        let settings = self.dir(Kind::Claude).join("settings.json");
        for (key, value) in claude_settings() {
            step(merge(&settings, &[key], value));
        }
        for (key, value) in CLAUDE_ENV {
            step(merge(&settings, &["env", key], json!(value)));
        }
        // i-have-adhd always on: its documented flag file in Claude's directory, its `alwaysOn` in pi's.
        step(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir(Kind::Claude).join(".i-have-adhd-always"))
                .map(drop),
        );
        step(merge(
            &self.dir(Kind::Pi).join("i-have-adhd.json"),
            &["alwaysOn"],
            json!(true),
        ));
        // pi loads `~/.agents/skills` whatever its directory: excluded by absolute path (a relative pattern would match
        // Anvil's own `skills/` too), keeping any entry the reader added.
        if let Some(home) = dirs::home_dir() {
            let pi = self.dir(Kind::Pi).join("settings.json");
            let theirs = json!(format!("!{}/**", home.join(".agents/skills").display()));
            let mut skills = std::fs::read_to_string(&pi)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|doc| doc.get("skills")?.as_array().cloned())
                .unwrap_or_default();
            if !skills.contains(&theirs) {
                skills.push(theirs);
            }
            step(merge(&pi, &["skills"], Value::Array(skills)));
        }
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

    /// What a purpose session (setup, group, New issue, review) adds to its command: Claude Code's memory is the
    /// reader's own for the repository (`autoMemoryDirectory`), so what the reader's sessions learned reaches it and
    /// what it learns is kept; and the OS sandbox for its shell commands (`sandbox`). pi gets nothing here: its sandbox
    /// comes through its environment (`env`, `anvil-sandbox.ts`). A setup session changes no files: its file tools are
    /// denied and its sandbox may not write the checkout.
    pub fn purpose_args(
        &self,
        kind: Kind,
        purpose: Purpose,
        driver: Driver,
        cwd: &Path,
    ) -> Vec<String> {
        if kind != Kind::Claude {
            return vec![];
        }
        let setup = read_only(purpose);
        let mut settings = serde_json::Map::new();
        if let Some(dir) = reader_memory(cwd) {
            settings.insert("autoMemoryDirectory".into(), json!(dir));
        }
        let sandboxed = sandbox_available().is_ok();
        if sandboxed {
            settings.insert("sandbox".into(), Sandbox::new(cwd, setup).claude());
        }
        let mut deny = denied(cwd, setup, sandboxed);
        // An unattended session asks through Anvil's inbox (inbox_send), where the point of contact or the reader
        // answers: Claude Code's own question dialog waits in a terminal no one may be watching. New issue is the
        // reader's own conversation, so it keeps it.
        if purpose != Purpose::Issue {
            deny.push("AskUserQuestion".to_owned());
        }
        settings.insert("permissions".into(), json!({ "deny": deny }));
        let mut args = vec!["--settings".to_owned(), Value::Object(settings).to_string()];
        // A work session the reader steers reads the web too; unattended, no one watches what a page tells it.
        if researches(purpose, driver)
            && let Some(servers) = research_servers(kind)
        {
            args.extend([
                "--mcp-config".to_owned(),
                json!({ "mcpServers": servers }).to_string(),
            ]);
        }
        args
    }

    /// No sandbox, no purpose session: its commands run only in an OS sandbox (pi's under sandbox-runtime, Claude
    /// Code's under its `sandbox` setting, which `purpose_args` can't give without one), so where the machine can't
    /// sandbox it doesn't start, and the error says why. Otherwise its shell would run unconfined and read the reader's
    /// credentials.
    pub fn purpose_ready(&self, _kind: Kind) -> Result<(), String> {
        (self.can_sandbox)().map_err(|why| {
            format!("A session for Anvil runs its commands in an OS sandbox, and this machine has none: {why}.")
        })
    }

    /// What a purpose session's environment gets: its CLI directory, its own MCP token and its id. pi's also gets its
    /// sandbox (`ANVIL_SANDBOX`, sandbox-runtime's config) and purpose (`ANVIL_PURPOSE`) for `anvil-sandbox.ts`, and
    /// the temp folder its commands use (`CLAUDE_CODE_TMPDIR`, which sandbox-runtime reads).
    pub fn env(
        &self,
        kind: Kind,
        purpose: Purpose,
        driver: Driver,
        cwd: &Path,
        session: &str,
    ) -> Vec<(String, String)> {
        let mut env = vec![
            ("ANVIL_MCP_TOKEN".to_owned(), self.session_token(session).0),
            ("ANVIL_SESSION".to_owned(), session.to_owned()),
        ];
        let dir = self.dir(kind).to_string_lossy().into_owned();
        if kind != Kind::Shell {
            env.push(("PONYTAIL_DEFAULT_MODE".to_owned(), PONYTAIL_MODE.to_owned()));
            // Claude Code runs it before each shell command, and `anvil-sandbox.ts` before pi's. Never its variables
            // here: what the CLI itself starts (MCP servers, package installs) runs outside the sandbox.
            env.push((
                "CLAUDE_ENV_FILE".to_owned(),
                self.session_env().to_string_lossy().into_owned(),
            ));
        }
        match kind {
            Kind::Claude => {
                env.push(("CLAUDE_CONFIG_DIR".to_owned(), dir));
                env.push(("MCP_TOOL_TIMEOUT".to_owned(), (WAIT_S * 1000).to_string()));
            }
            Kind::Pi => {
                env.push(("PI_CODING_AGENT_DIR".to_owned(), dir));
                let sandbox = Sandbox::new(cwd, read_only(purpose));
                env.push(("ANVIL_SANDBOX".to_owned(), sandbox.runtime().to_string()));
                env.push(("ANVIL_PURPOSE".to_owned(), purpose.as_str().to_owned()));
                // anvil-research.ts registers them for a steered work session, which reads the web too.
                if researches(purpose, driver)
                    && let Some(servers) = research_servers(kind)
                {
                    env.push(("ANVIL_RESEARCH_MCP".to_owned(), servers.to_string()));
                }
                env.push((
                    "ANVIL_DENY_BASH".to_owned(),
                    serde_json::Value::from(disk_wide_search_patterns()).to_string(),
                ));
                if let Some(temp) = sandbox.temp() {
                    env.push(("CLAUDE_CODE_TMPDIR".to_owned(), temp.to_owned()));
                }
            }
            Kind::Shell => {}
        }
        env
    }
}

/// Writes a new random key to `file`, mode 0600. Over the old one, never emptied first: a write that fails leaves it
/// whole. No temporary file: sessions are denied the key by its path (`private_paths`).
fn new_key(file: &Path) -> std::io::Result<Secret> {
    let key = crate::local::terminals::random_hex(32);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(file)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    std::io::Write::write_all(&mut f, key.as_bytes())?;
    f.set_len(key.len() as u64)?;
    Ok(Secret(key))
}

/// HMAC-SHA256 (RFC 2104) of `session`, in hex. `key` is 64 characters, SHA-256's block, so it needs no padding.
pub fn session_token(key: &str, session: &str) -> String {
    let pad = |x: u8| key.bytes().map(|b| b ^ x).collect::<Vec<u8>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(session)
        .finalize();
    let outer = Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

/// `text` with `*` over every letter and digit that is part of a run of 8 or more from `token`. What stands between them
/// is skipped: a CLI breaks a long word over lines, with its own indents and borders.
fn mask(token: &str, text: &str) -> String {
    const RUN: usize = 8;
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let at: Vec<usize> = (0..bytes.len())
        .filter(|&i| bytes[i].is_ascii_alphanumeric())
        .collect();
    for run in at.windows(RUN) {
        if token
            .as_bytes()
            .windows(RUN)
            .any(|piece| run.iter().zip(piece).all(|(&i, c)| bytes[i] == *c))
        {
            run.iter().for_each(|&i| out[i] = b'*');
        }
    }
    String::from_utf8(out).expect("only ASCII was replaced, with ASCII")
}

/// Only a work session the reader steers gets the reader's research servers.
fn researches(purpose: Purpose, driver: Driver) -> bool {
    purpose == Purpose::Work && driver == Driver::Steered
}

/// A review, plan council or PR description session changes no files: its file tools are denied and its sandbox may not write the
/// checkout. A work session writes its own worktree.
fn read_only(purpose: Purpose) -> bool {
    matches!(purpose, Purpose::Review | Purpose::Council)
}

/// The reader's MCP servers a steered work session researches the web with, by name.
// shortcut: a fixed list of the reader's own search server, when another reader's servers matter: a setting.
const RESEARCH: [&str; 1] = ["sift-agent"];

/// The reader's research servers (`RESEARCH`) as their own CLI configures them, for a steered work session of `kind`: Claude
/// Code's in `~/.claude.json`, pi's in `~/.pi/agent/mcp.json`. `None` when the reader has none of them.
fn research_servers(kind: Kind) -> Option<Value> {
    let home = dirs::home_dir()?;
    let file = match kind {
        Kind::Claude => home.join(".claude.json"),
        Kind::Pi => home.join(".pi").join("agent").join("mcp.json"),
        Kind::Shell => return None,
    };
    let config: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let servers: serde_json::Map<String, Value> = RESEARCH
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), config["mcpServers"].get(*name)?.clone())))
        .collect();
    (!servers.is_empty()).then_some(Value::Object(servers))
}

/// A purpose session's denied tools: disk-wide searches always; a setup session's file tools too, and, with no OS
/// sandbox to keep its shell commands out of the checkout, the shell itself (it reads with Read, Grep and Glob).
fn denied(cwd: &Path, setup: bool, sandboxed: bool) -> Vec<String> {
    let mut deny = disk_wide_searches();
    // The file tools too: the sandbox holds only shell commands. `//` is an absolute path in a rule.
    let unread = private_paths().into_iter().chain(guarded_folders(cwd));
    for p in unread.chain(beside_memory(cwd)) {
        let p = p.to_string_lossy();
        deny.extend([format!("Read(/{p})"), format!("Read(/{p}/**)")]);
    }
    if setup {
        deny.extend(["Edit", "Write", "NotebookEdit"].map(str::to_owned));
        if !sandboxed {
            deny.push("Bash".to_owned());
        }
    } else {
        for p in start_paths(cwd, cfg!(target_os = "macos")) {
            let p = p.to_string_lossy();
            deny.extend([format!("Edit(/{p})"), format!("Edit(/{p}/**)")]);
        }
    }
    deny
}

/// What in the repository holding `cwd` picks the commit the next goal starts from, and where its git reads settings and
/// programs. Anvil runs that commit's prepare script and that git outside any sandbox, so no session writes these
/// (ANVIL-414): the default branch (Local starts from it), `packed-refs`, which may hold it, each remote's HEAD, the
/// config and hooks. And what would move them all to another folder: a `commondir`, the shared one or a worktree's, and
/// the `.git` file of a worktree the session runs in.
///
/// On macOS a path that doesn't exist yet is refused too, and each path also in any letter case: its disks take `MAIN`
/// for `main`. Elsewhere only the ones there: bubblewrap holds an absent path's place with an empty file, which would
/// break the repository.
// shortcut: on Linux a session can create an absent one (a loose ref over a packed main), until bubblewrap can refuse
// a path without making it.
// shortcut: a worktree made after the session started has its files refused by name (macOS), but its whole folder in
// `.git/worktrees` can be swapped for a prepared one, until a session can write its own folder there only.
fn start_paths(cwd: &Path, macos: bool) -> Vec<PathBuf> {
    let root = repo_root(cwd);
    let git = root.join(".git");
    let own = cwd.join(".git");
    let own = own.is_file().then_some(own);
    if !git.is_dir() {
        return own.into_iter().collect();
    }
    let mut names: Vec<String> = [
        "config",
        "config.worktree",
        "hooks",
        "commondir",
        "packed-refs",
    ]
    .map(str::to_owned)
    .into();
    // `*`: each worktree made later.
    let later = macos.then(|| "*".to_owned());
    let worktrees = entries(&git.join("worktrees"))
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
    for id in worktrees.chain(later) {
        names.extend(["commondir", "config.worktree"].map(|f| format!("worktrees/{id}/{f}")));
    }
    let mut branches = crate::local::DEFAULT_BRANCHES.map(str::to_owned).to_vec();
    let remotes = std::process::Command::new("git")
        .arg("remote")
        .current_dir(&root)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    for remote in remotes.lines() {
        let head = format!("refs/remotes/{remote}/HEAD");
        // A symbolic ref is always a file of its own, never packed.
        let named = std::fs::read_to_string(git.join(&head)).unwrap_or_default();
        let of = format!("ref: refs/remotes/{remote}/");
        branches.extend(named.trim().strip_prefix(&of).map(str::to_owned));
        names.push(head);
    }
    branches.sort();
    branches.dedup();
    names.extend(branches.iter().map(|b| format!("refs/heads/{b}")));
    if !macos {
        let mut there: Vec<PathBuf> = names.iter().map(|n| git.join(n)).collect();
        there.retain(|p| p.exists());
        there.extend(own);
        return there;
    }
    names
        .iter()
        .flat_map(|n| [git.join(n), git.join(any_case(n))])
        .chain(own)
        .collect()
}

/// `name` as a pattern that matches it in any letter case: `[mM][aA][iI][nN]`.
fn any_case(name: &str) -> String {
    name.chars()
        .map(|c| match c.is_ascii_alphabetic() {
            true => format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()),
            false => c.to_string(),
        })
        .collect()
}

/// What no purpose session may read (issue 087b41f0): the reader's Forgejo token where tea and git keep it, gh's, and
/// Anvil's database, which holds the Forgejo token. And the key every session's MCP
/// token is made from: with it, a session could speak for any other. Anvil writes to Forgejo for its sessions. Nor what
/// the reader typed in shells, REPLs and database clients, pi's folder (their conversations, memories and sign-ins) and
/// Claude Code's config, which can hold MCP servers' keys. Claude Code's folder has exceptions: `beside_memory` for
/// file tools, `Sandbox` for commands.
pub(crate) fn private_paths() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let db = crate::startup::db_path(std::env::var_os("ANVIL_DB"));
    let mut paths: Vec<PathBuf> = [
        ".config/tea",
        ".config/gh",
        ".netrc",
        ".git-credentials",
        ".config/git/credentials",
        ".pi",
        ".claude.json",
        // Its backups. A last `*` is any text, for both CLIs' rules and sandboxes and for `anvil-sandbox.ts`.
        ".claude.json.*",
        ".zsh_history",
        ".zsh_sessions",
        ".bash_history",
        ".bash_sessions",
        ".local/share/fish",
        ".local/share/atuin",
        ".python_history",
        ".node_repl_history",
        ".psql_history",
        ".mysql_history",
        ".sqlite_history",
    ]
    .map(|p| home.join(p))
    .into();
    for suffix in ["", "-wal", "-shm"] {
        let mut name = db.clone().into_os_string();
        name.push(suffix);
        paths.push(name.into());
    }
    paths.push(db.with_file_name("cli").join("mcp-key"));
    paths
}

/// The folders macOS guards with a popup: a command that reads one stops until the reader answers, hours when they are
/// away (2026-12-24, a review's `find`). Refused by the sandbox, the command fails at once and macOS never asks. The
/// one holding `cwd` or its repository stays readable.
fn guarded_folders(cwd: &Path) -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let root = repo_root(cwd);
    [
        "Desktop",
        "Documents",
        "Downloads",
        "Movies",
        "Music",
        "Pictures",
        ".Trash",
        "Library/Application Support/AddressBook",
        "Library/Calendars",
        "Library/CloudStorage",
        "Library/Containers",
        "Library/Group Containers",
        "Library/Mobile Documents",
        "Library/Reminders",
    ]
    .map(|p| home.join(p))
    .into_iter()
    .chain([PathBuf::from("/Volumes")])
    .filter(|p| !cwd.starts_with(p) && !root.starts_with(p))
    .collect()
}

/// A folder's entries; none when it can't be read.
fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}

/// The reader's Claude Code folder for Claude Code's file tools: everything in it but the memory of `cwd`'s repository
/// (`reader_memory`) and Claude Code's own program. A deny rule takes no exception, so each entry beside the way to the
/// memory gets one. Transcripts and session folders get a pattern instead: it covers those written later, and the
/// settings are one argument, whose length the OS limits.
// shortcut: another repository's memory folder made while a session runs is readable by its file tools (never by its
// commands), until Claude Code's deny rules take exceptions.
fn beside_memory(cwd: &Path) -> Vec<PathBuf> {
    let (Some(config), Some(memory)) = (reader_config(), reader_memory(cwd)) else {
        return vec![];
    };
    let projects = config.join("projects");
    let mut paths = vec![
        config.join("history.jsonl"),
        projects.join("*/*.jsonl"),
        projects.join("*/*-*-*-*-*"),
    ];
    let local = config.join("local");
    for dir in memory.ancestors().skip(1).take(3) {
        paths.extend(entries(dir).filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let covered = p.parent() == memory.parent()
                && (name.ends_with(".jsonl") || name.matches('-').count() >= 4);
            !covered && !memory.starts_with(p) && *p != local
        }));
    }
    paths
}

/// Bash deny rules for searches over the whole disk or home folder, for Claude Code's settings.
fn disk_wide_searches() -> Vec<String> {
    disk_wide_search_patterns()
        .into_iter()
        .map(|p| format!("Bash({p})"))
        .collect()
}

/// The command patterns (`*` any text) of searches over the whole disk or home folder (find, ls -R, du, fd over / or
/// ~, the home folder's own path too), wherever the root sits among the arguments: Claude Code's deny rules, and pi's
/// `anvil-sandbox.ts` refusals (`ANVIL_DENY_BASH`). In a sandbox, what gets past
/// them still raises no popup (`guarded_folders`).
pub(crate) fn disk_wide_search_patterns() -> Vec<String> {
    let home = dirs::home_dir().unwrap_or_default();
    let home = home.to_string_lossy();
    let slashed = format!("{home}/");
    let mut patterns = vec![];
    for cmd in ["find", "ls -R", "du", "fd"] {
        for root in ["/", "~", "~/", "$HOME", &home, &slashed] {
            for at in ["{c} {r}", "{c} {r} *", "{c} * {r}", "{c} * {r} *"] {
                patterns.push(at.replace("{c}", cmd).replace("{r}", root));
            }
        }
    }
    patterns
}

/// The reader's Claude Code memory for the repository holding `cwd`: `<their config>/projects/<repo>/memory`, where
/// `<repo>` is the main checkout's path with every other character than a letter or digit as `-` (as Claude Code names
/// it; a worktree's sessions share it).
fn reader_memory(cwd: &Path) -> Option<PathBuf> {
    let repo = repo_root(cwd);
    let name: String = repo
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some(reader_config()?.join("projects").join(name).join("memory"))
}

/// The reader's own Claude Code folder.
fn reader_config() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) if !dir.is_empty() => Some(dir.into()),
        _ => Some(dirs::home_dir()?.join(".claude")),
    }
}

/// The main checkout of the repository holding `cwd`: a worktree's `.git` file names `<main>/.git/worktrees/<name>`;
/// a checkout's `.git` is a folder. Outside a repository, `cwd` itself.
fn repo_root(cwd: &Path) -> PathBuf {
    for dir in cwd.ancestors() {
        let git = dir.join(".git");
        if git.is_dir() {
            return dir.to_owned();
        }
        if let Ok(text) = std::fs::read_to_string(&git)
            && let Some(at) = text.trim().strip_prefix("gitdir: ")
            && let Some((main, _)) = at.split_once("/.git/worktrees/")
        {
            return PathBuf::from(main);
        }
    }
    cwd.to_owned()
}

/// A purpose session's sandbox, as Factree's lanes run (MIT, factree-dev/factree at e00aed9, `runtime/claude.ts`):
/// shell commands run unasked because the OS holds them to the session's folder, plus the repository's git directory
/// (a worktree commits there; `start_paths` in it stay read-only) and the sessions' own build caches (`SESSION_CACHE`), never the reader's: those hold
/// programs, shell lines and sources their Mac runs unconfined. Local ports stay open for tests; the package registries and
/// the forge are reachable. Never unconfined by accident: without a sandbox the session doesn't start. A setup session
/// (`read_only`) writes neither the checkout nor .git: only the temp folder and the caches. One value, rendered for
/// Claude Code's `--settings` (`claude`) and for sandbox-runtime, which runs pi's commands (`runtime`).
#[derive(Debug)]
pub struct Sandbox {
    /// The session's folder, writable outside setup: Claude Code adds it itself, sandbox-runtime is told.
    folder: Option<PathBuf>,
    /// The temp folder sandboxed commands get (`/tmp/claude-<uid>`, both spellings on macOS): writable, and its
    /// sockets the only ones allowed. Claude Code makes it; pi's commands get it as `CLAUDE_CODE_TMPDIR`.
    temp: Vec<String>,
    writable: Vec<PathBuf>,
    denied: Vec<PathBuf>,
    /// Never read by commands, nor by pi's file tools: `private_paths`, `guarded_folders` and the reader's Claude Code
    /// folder.
    unreadable: Vec<PathBuf>,
    /// Readable inside those: where each CLI may keep its own program.
    programs: Vec<PathBuf>,
    /// Claude Code's commands also read the memory it is given (`reader_memory`).
    memory: Option<PathBuf>,
    domains: Vec<String>,
}

impl Sandbox {
    pub fn new(cwd: &Path, read_only: bool) -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let root = repo_root(cwd);
        let mut writable = if read_only {
            vec![]
        } else {
            vec![root.join(".git")]
        };
        writable.push(home.join(SESSION_CACHE));
        let denied = if read_only {
            vec![cwd.to_owned(), root]
        } else {
            start_paths(cwd, cfg!(target_os = "macos"))
        };
        let mut domains: Vec<String> = [
            "crates.io",
            "index.crates.io",
            "static.crates.io",
            "registry.npmjs.org",
            "ziglang.org",
        ]
        .map(str::to_owned)
        .into();
        domains.extend(forge_host(cwd));
        // Test runners talk to themselves over a socket in the temp folder: only there, as Factree's lanes do. Not
        // every socket: the ssh-agent's or Docker's would let a command out.
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let temp = vec![
            format!("/tmp/claude-{uid}"),
            format!("/private/tmp/claude-{uid}"),
        ];
        let mut unreadable = private_paths();
        unreadable.extend(guarded_folders(cwd));
        let mut programs = vec![home.join(".pi/agent/bin")];
        if let Some(config) = reader_config() {
            programs.push(config.join("local"));
            unreadable.push(config);
        }
        Self {
            folder: (!read_only).then(|| cwd.to_owned()),
            temp,
            writable,
            denied,
            unreadable,
            programs,
            memory: reader_memory(cwd),
            domains,
        }
    }

    /// Claude Code's `sandbox` setting: it adds the session's folder and its temp folder to the writable paths itself.
    fn claude(&self) -> Value {
        let readable: Vec<_> = self.programs.iter().chain(&self.memory).collect();
        json!({
            "enabled": true,
            "failIfUnavailable": true,
            "autoAllowBashIfSandboxed": true,
            // No escape: a command that may leave the sandbox could read the credentials denyRead hides.
            "allowUnsandboxedCommands": false,
            "network": { "allowLocalBinding": true, "allowedDomains": self.domains, "allowUnixSockets": self.temp },
            "filesystem": {
                "allowWrite": self.writable,
                "denyWrite": self.denied,
                "denyRead": self.unreadable,
                "allowRead": readable,
            },
        })
    }

    /// sandbox-runtime's config (`SandboxManager.initialize`), which pi's `anvil-sandbox.ts` reads from `ANVIL_SANDBOX`:
    /// the same rules, with the session's folder and the temp folder written out.
    pub fn runtime(&self) -> Value {
        let mut writable: Vec<String> = self
            .folder
            .iter()
            .map(|f| f.to_string_lossy().into_owned())
            .collect();
        writable.extend(self.temp.iter().cloned());
        writable.extend(
            self.writable
                .iter()
                .map(|p| p.to_string_lossy().into_owned()),
        );
        json!({
            // A terminal's tests open PTYs; what runs on one stays in the sandbox. Claude Code's settings have no such key.
            "allowPty": true,
            "network": {
                "allowedDomains": self.domains,
                "deniedDomains": [],
                "allowUnixSockets": self.temp,
                "allowLocalBinding": true,
            },
            "filesystem": {
                "denyRead": self.unreadable,
                "allowRead": self.programs,
                "allowWrite": writable,
                "denyWrite": self.denied,
            },
        })
    }

    /// The temp folder pi's sandboxed commands get.
    pub fn temp(&self) -> Option<&str> {
        self.temp.first().map(String::as_str)
    }
}

/// Whether this machine can confine shell commands: built in on macOS, bubblewrap on Linux. If not, why.
fn sandbox_available() -> Result<(), String> {
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    if !cfg!(target_os = "linux") {
        return Err("only macOS and Linux have one".into());
    }
    let bwrap = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("bwrap").is_file()));
    if bwrap {
        Ok(())
    } else {
        Err("bubblewrap (bwrap) is not installed".into())
    }
}

/// The host of the repository's `origin` (`git@host:o/r.git`, `ssh://git@host/…`, `https://host/…`).
fn forge_host(cwd: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["config", "--get", "remote.origin.url"])
        .current_dir(cwd)
        .output()
        .ok()?;
    let url = String::from_utf8(out.stdout).ok()?;
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, r)| r);
    let host = rest.split(['/', ':']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    (!host.is_empty()).then(|| host.to_owned())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sessions_token_is_the_hmac_of_its_id() {
        // printf %s s | openssl dgst -sha256 -hmac <64 times "a">
        assert_eq!(
            session_token(&"a".repeat(64), "s"),
            "2c466770f93f9e650f6a308f7816353c3af9b87baf940c16875d1d6ff7241422"
        );
    }

    #[test]
    fn a_token_on_a_screen_is_masked_however_it_is_wrapped() {
        let token = session_token(&"a".repeat(64), "s");
        let stars = "*".repeat(64);
        assert_eq!(
            mask(&token, &format!("ANVIL_MCP_TOKEN={token}\nPATH=/bin")),
            format!("ANVIL_MCP_TOKEN={stars}\nPATH=/bin")
        );
        // Broken by the CLI itself, the last piece shorter than a run.
        let boxed = |t: &str| format!("│ {} │\n│   {} │\n│   {} │", &t[..30], &t[30..60], &t[60..]);
        assert_eq!(mask(&token, &boxed(&token)), boxed(&stars));
        // Cut short, at either end.
        assert_eq!(
            mask(&token, &format!("{}… {}", &token[..12], &token[50..])),
            format!("{}… {}", &stars[..12], &stars[50..])
        );
        let other = format!("é ✓ {}", session_token(&"a".repeat(64), "t"));
        assert_eq!(mask(&token, &other), other);
    }

    #[test]
    fn the_goal_setup_skill_grills_in_the_terminal_before_any_proposal() {
        let (_, text) = SKILLS.iter().find(|(n, _)| *n == "goal-setup").unwrap();
        let (_, rest) = text.split_once("## 1. Restate, then grill").unwrap();
        let (grill, _) = rest.split_once("## 2. Interview").unwrap();
        assert!(grill.contains("end your turn and wait for the answer"));
        assert!(!text.contains("no one is watching"));
        assert!(!text.contains("one group is one pull request"));
    }

    #[test]
    fn the_group_session_skill_says_no_report_reaches_the_pr_and_wip_stays() {
        let (_, text) = SKILLS.iter().find(|(n, _)| *n == "group-session").unwrap();
        for stale in [
            "posts each group's report",
            "updates the PR with the findings",
            "close takes `WIP:` off",
        ] {
            assert!(!text.contains(stale), "{stale}");
        }
        assert!(text.contains("stays on the goal page, never on the PR"));
    }

    #[test]
    fn the_group_session_skill_ends_with_the_final_gate_and_the_pr_description() {
        let (_, text) = SKILLS.iter().find(|(n, _)| *n == "group-session").unwrap();
        let (_, gate) = text.split_once("## 6. Final gate").unwrap();
        for said in [
            "Call **final_gate**",
            "call **record_verdicts**",
            "call **write_pr_description**",
            "**What changed and why**",
            "**How it was tested**",
            "**Known limits**",
            "Never write finding numbers",
            "one imperative line",
            "72 at most",
        ] {
            assert!(gate.contains(said), "{said}");
        }
        assert!(!text.contains("PR description session"));
    }

    /// Both places the skill handles findings: a group's review and the final gate.
    #[test]
    fn the_group_session_skill_fixes_the_whole_kind_of_bug() {
        let (_, text) = SKILLS.iter().find(|(n, _)| *n == "group-session").unwrap();
        let (_, rest) = text.split_once("## 5. Finish").unwrap();
        let (finish, gate) = rest.split_once("## 6. Final gate").unwrap();
        for (section, text) in [("finish_group", finish), ("final gate", gate)] {
            for said in [
                "`Fix:` is a suggestion",
                "every other place in the goal's change with the same cause",
                "covers the kind of bug",
                "the same bug in code the goal didn't touch",
                "else **issue_create**",
            ] {
                assert!(text.contains(said), "{section}: {said}");
            }
        }
    }

    #[test]
    fn the_group_session_skill_plans_with_verifies_that_run_and_no_pr_step() {
        let (_, text) = SKILLS.iter().find(|(n, _)| *n == "group-session").unwrap();
        assert!(text.contains("Run each verify command once before proposing"));
        assert!(text.contains("-- a b`"));
        assert!(text.contains("No step may need the PR or its CI"));
    }

    #[test]
    fn a_setup_session_without_a_sandbox_has_no_shell() {
        let has = |setup, sandboxed| {
            denied(Path::new("/"), setup, sandboxed).contains(&"Bash".to_owned())
        };
        assert!(
            has(true, false),
            "no sandbox: setup can't write through the shell"
        );
        assert!(
            !has(true, true) && !has(false, false),
            "sandboxed, or not setup: the shell stays"
        );
    }

    #[test]
    fn a_purpose_session_needs_a_sandbox() {
        let data = tempfile::tempdir().unwrap();
        let mut cli = CliDirs::open(data.path()).unwrap();
        cli.can_sandbox = || Err("bubblewrap (bwrap) is not installed".into());
        for kind in [Kind::Pi, Kind::Claude] {
            let refused = cli.purpose_ready(kind).unwrap_err();
            assert!(refused.contains("bwrap"), "{refused}");
        }
        cli.can_sandbox = || Ok(());
        assert_eq!(cli.purpose_ready(Kind::Pi), Ok(()));
        assert_eq!(cli.purpose_ready(Kind::Claude), Ok(()));
    }

    #[test]
    fn claude_code_and_sandbox_runtime_get_the_same_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        for setup in [true, false] {
            let s = Sandbox::new(dir.path(), setup);
            let (claude, runtime) = (s.claude(), s.runtime());
            for key in ["allowedDomains", "allowUnixSockets", "allowLocalBinding"] {
                assert_eq!(claude["network"][key], runtime["network"][key], "{key}");
            }
            assert_eq!(
                claude["filesystem"]["denyWrite"],
                runtime["filesystem"]["denyWrite"]
            );
            assert_eq!(runtime["allowPty"], json!(true));
            // Claude Code's settings schema (schemastore claude-code-settings.json) allows no other `sandbox` key.
            let documented = [
                "allowAppleEvents",
                "allowUnsandboxedCommands",
                "autoAllowBashIfSandboxed",
                "bwrapPath",
                "credentials",
                "enableWeakerNestedSandbox",
                "enableWeakerNetworkIsolation",
                "enabled",
                "enabledPlatforms",
                "excludedCommands",
                "failIfUnavailable",
                "filesystem",
                "ignoreViolations",
                "network",
                "ripgrep",
                "socatPath",
            ];
            for key in claude.as_object().unwrap().keys() {
                assert!(
                    documented.contains(&key.as_str()),
                    "undocumented sandbox key {key}"
                );
            }
            assert!(claude["network"]["allowUnixSockets"][0].is_string());
            // sandbox-runtime adds nothing by itself: the folder (outside setup) and the temp folder are written out.
            let mut expected: Vec<Value> = if setup { vec![] } else { vec![json!(cwd)] };
            expected.extend(
                claude["network"]["allowUnixSockets"]
                    .as_array()
                    .unwrap()
                    .clone(),
            );
            expected.extend(
                claude["filesystem"]["allowWrite"]
                    .as_array()
                    .unwrap()
                    .clone(),
            );
            assert_eq!(runtime["filesystem"]["allowWrite"], json!(expected));
            let denied = claude["filesystem"]["denyWrite"].as_array().unwrap();
            let git = json!(dir.path().join(".git"));
            assert_eq!(denied.contains(&json!(cwd)), setup, "setup={setup}");
            let writes = claude["filesystem"]["allowWrite"].as_array().unwrap();
            assert_eq!(writes.contains(&git), !setup, "setup={setup}");
        }
    }

    /// ANVIL-414: neither CLI's commands or file tools may move the default branch, or change where `origin` points or
    /// what git runs, from the checkout or a linked worktree. The session still writes its own branch.
    #[test]
    fn a_session_cannot_write_what_picks_the_default_branch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        git(&["init", "-q", "-b", "stable"]);
        git(&["commit", "-q", "--allow-empty", "-m", "First"]);
        git(&["remote", "add", "origin", "https://forge.test/rh/a.git"]);
        git(&["remote", "add", "other", "https://forge.test/rh/b.git"]);
        git(&["update-ref", "refs/remotes/origin/stable", "HEAD"]);
        git(&["remote", "set-head", "origin", "stable"]);
        git(&["branch", "main"]);
        let hooks = root.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for file in ["config.worktree", "packed-refs"] {
            std::fs::write(root.join(".git").join(file), "").unwrap();
        }
        git(&["worktree", "add", "-q", "-b", "work", "../tree"]);

        let there = [
            "config",
            "config.worktree",
            "hooks",
            "packed-refs",
            "refs/heads/main",
            "refs/heads/stable",
            "refs/remotes/origin/HEAD",
            "worktrees/tree/commondir",
        ];
        let absent = [
            "commondir",
            "refs/heads/master",
            "refs/remotes/other/HEAD",
            "worktrees/tree/config.worktree",
            "worktrees/*/commondir",
        ];
        let named = |paths: &[PathBuf], name: &str| paths.contains(&root.join(".git").join(name));
        let (mac, linux) = (start_paths(&root, true), start_paths(&root, false));
        for name in there {
            assert!(named(&mac, name) && named(&linux, name), "{name}");
        }
        for name in absent {
            assert!(named(&mac, name), "{name}");
            assert!(!named(&linux, name), "{name}: bubblewrap would create it");
        }
        assert!(named(&mac, "[cC][oO][mM][mM][oO][nN][dD][iI][rR]"));

        for cwd in [root.clone(), root.with_file_name("tree")] {
            let s = Sandbox::new(&cwd, false);
            let rules = denied(&cwd, false, true);
            for name in there {
                let path = root.join(".git").join(name);
                for sandbox in [s.claude(), s.runtime()] {
                    let denied = sandbox["filesystem"]["denyWrite"].as_array().unwrap();
                    assert!(denied.contains(&json!(path)), "{name} from {cwd:?}");
                }
                let rule = format!("Edit(/{})", path.display());
                assert!(rules.contains(&rule), "{rule}");
            }
            for own in [
                "refs/heads/work",
                "worktrees/tree/HEAD",
                "worktrees/tree/index",
            ] {
                let own = root.join(".git").join(own);
                assert!(!s.denied.iter().any(|d| own.starts_with(d)), "{own:?}");
            }
            // A worktree's `.git` file names the folder git reads; a checkout's is that folder.
            let pointer = cwd.join(".git");
            let rule = format!("Edit(/{})", pointer.display());
            assert_eq!(s.denied.contains(&pointer), pointer.is_file(), "{cwd:?}");
            assert_eq!(rules.contains(&rule), pointer.is_file(), "{cwd:?}");
        }
    }

    /// The reader's caches hold programs, shell lines and sources their Mac runs outside the sandbox.
    #[test]
    fn sessions_write_no_cache_the_reader_uses() {
        let dir = tempfile::tempdir().unwrap();
        let home = dirs::home_dir().unwrap();
        for setup in [true, false] {
            let s = Sandbox::new(dir.path(), setup);
            for sandbox in [s.claude(), s.runtime()] {
                let writes = sandbox["filesystem"]["allowWrite"].as_array().unwrap();
                for theirs in [
                    ".cargo/bin",
                    ".cargo/env",
                    ".cargo/config.toml",
                    ".cargo/registry",
                    ".npm",
                    ".cache/anvil",
                    ".cache/zig",
                    "Library/Caches",
                ] {
                    let path = home.join(theirs);
                    assert!(
                        !writes.iter().any(|w| path.starts_with(w.as_str().unwrap())),
                        "setup={setup}: a session may write {theirs}: {writes:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_forge_host_is_read_from_any_origin_form() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        for url in [
            "git@git.example.org:rh/anvil.git",
            "ssh://git@git.example.org:2222/rh/anvil.git",
            "https://git.example.org/rh/anvil.git",
        ] {
            git(&["remote", "remove", "origin"]);
            git(&["remote", "add", "origin", url]);
            assert_eq!(
                forge_host(dir.path()).as_deref(),
                Some("git.example.org"),
                "{url}"
            );
        }
    }
}
