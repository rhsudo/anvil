//! Anvil's own CLI directories (goals/new-issue, new: no donor test). Its own test binary: it points HOME at a
//! temporary folder for the whole process, to prove the reader's `~/.claude` and `~/.pi` are never written.

#[path = "support/container.rs"]
mod container;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anvil_core::local::terminal::Kind;
use anvil_server::local::cli_dirs::CliDirs;
use anvil_server::local::terminals::Purpose;
use serde_json::{Value, json};

/// The process's HOME: a temporary folder, set once before any test here reads it. Tests run in parallel, so one that
/// set it mid-run changed the home another had already read (a credentials rule for `/root` against one for the temp
/// folder).
fn home() -> &'static Path {
    static HOME: std::sync::LazyLock<tempfile::TempDir> = std::sync::LazyLock::new(|| {
        let home = tempfile::tempdir().unwrap();
        // SAFETY: every test calls `home()` first, so no test reads the environment while it is set.
        unsafe { std::env::set_var("HOME", home.path()) };
        home
    });
    HOME.path()
}

fn files_under(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files_under(&p));
            } else {
                out.push(p.display().to_string());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn anvil_installs_its_skill_and_mcp_entry_in_its_own_directories_and_keeps_everything_else() {
    let home = home();
    std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
    std::fs::write(home.join(".pi/agent/models.json"), "{}").unwrap();
    std::fs::write(home.join(".pi/agent/auth.json"), "{}").unwrap();
    let before = files_under(home);

    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    // A space and a quote in both paths: the Stop hook is a shell command.
    let bin = "/Apps/Anvil's app/anvil-app";
    anvil_server::local::terminals::use_helper_bin(bin);
    cli.write(Path::new("/data/Application Support/a.sock"))
        .unwrap();
    let root = data.path().join("cli");

    for kind in ["claude", "pi"] {
        let skill =
            std::fs::read_to_string(root.join(kind).join("skills/new-issue/SKILL.md")).unwrap();
        assert!(
            skill.contains("name: new-issue") && skill.contains("propose_issue"),
            "{kind}"
        );
        let setup =
            std::fs::read_to_string(root.join(kind).join("skills/goal-setup/SKILL.md")).unwrap();
        assert!(
            setup.contains("name: goal-setup") && setup.contains("propose_plan"),
            "{kind}"
        );
        let group =
            std::fs::read_to_string(root.join(kind).join("skills/group-session/SKILL.md")).unwrap();
        assert!(
            group.contains("name: group-session") && group.contains("complete_step"),
            "{kind}"
        );
        let reviewer =
            std::fs::read_to_string(root.join(kind).join("skills/reviewer/SKILL.md")).unwrap();
        assert!(
            reviewer.contains("name: reviewer") && reviewer.contains("record_review"),
            "{kind}"
        );
        let describer =
            std::fs::read_to_string(root.join(kind).join("skills/describer/SKILL.md")).unwrap();
        assert!(
            describer.contains("name: describer") && describer.contains("write_pr_description"),
            "{kind}"
        );
        assert!(!root.join(kind).join("skills/verifier").exists(), "{kind}");
    }
    // pi's plan mode for group sessions (`--plan`), which pi has only from an extension.
    let plan = std::fs::read_to_string(root.join("pi/extensions/anvil-plan.ts")).unwrap();
    assert!(plan.contains("registerFlag(\"plan\"") && plan.contains("exit_plan_mode"));
    let claude: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("claude/.claude.json")).unwrap())
            .unwrap();
    // The MCP server is this binary's relay to the socket, with the token and session from the session's environment.
    let relay = json!({ "command": bin, "args": ["mcp", "/data/Application Support/a.sock"],
                        "env": { "ANVIL_MCP_TOKEN": "${ANVIL_MCP_TOKEN}", "ANVIL_SESSION": "${ANVIL_SESSION}" } });
    let entry = |v: &Value| json!({ "command": v["command"], "args": v["args"], "env": v["env"] });
    assert_eq!(entry(&claude["mcpServers"]["anvil"]), relay);
    assert_eq!(claude["mcpServers"]["anvil"]["type"], "stdio");
    let pi: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("pi/mcp.json")).unwrap()).unwrap();
    assert_eq!(entry(&pi["mcpServers"]["anvil"]), relay);
    assert_eq!(pi["mcpServers"]["anvil"]["timeout"], 86400);
    // An ordinary or repository pi session gets the same long timeout through its launch extension; Claude Code's
    // launch file has none (its timeout is MCP_TOOL_TIMEOUT).
    let extension = std::fs::read_to_string(root.join("terminal/anvil-mcp.ts")).unwrap();
    assert!(extension.contains("\"timeout\":86400"), "{extension}");
    let launch = std::fs::read_to_string(root.join("terminal/claude-mcp.json")).unwrap();
    assert!(!launch.contains("timeout"), "{launch}");
    // Attribution off: no Co-Authored-By trailer, no "Generated with" line.
    let settings = || -> Value {
        serde_json::from_str(&std::fs::read_to_string(root.join("claude/settings.json")).unwrap())
            .unwrap()
    };
    assert_eq!(settings()["attribution"], json!({ "commit": "", "pr": "" }));
    // No cloud features, nothing that spends tokens unasked; the 1M window stays (the reader's call).
    let s = settings();
    for key in [
        "remoteControlAtStartup",
        "enableArtifact",
        "enableWorkflows",
        "awaySummaryEnabled",
    ] {
        assert_eq!(s[key], false, "{key}");
    }
    assert_eq!(s["feedbackDrafts"], "off");
    for (key, value) in [
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
        ("CLAUDE_CODE_DISABLE_CRON", "1"),
        ("CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH", "1"),
        ("PONYTAIL_DEFAULT_MODE", "ultra"),
    ] {
        assert_eq!(s["env"][key], value, "{key}");
    }
    assert!(s["env"]["CLAUDE_CODE_DISABLE_1M_CONTEXT"].is_null());
    // Memory is on: a purpose session gets the reader's for its repository (`purpose_args`).
    assert!(s["env"]["CLAUDE_CODE_DISABLE_AUTO_MEMORY"].is_null());
    // pi reads the reader's `~/.agents/skills` whatever its directory: excluded by absolute path.
    let pi_settings = || -> Value {
        serde_json::from_str(&std::fs::read_to_string(root.join("pi/settings.json")).unwrap())
            .unwrap()
    };
    let agents_skills = format!("!{}/**", home.join(".agents/skills").display());
    assert_eq!(pi_settings()["skills"], json!([agents_skills]));
    // i-have-adhd always on, in each CLI's documented way.
    assert!(root.join("claude/.i-have-adhd-always").exists());
    let adhd = || -> Value {
        serde_json::from_str(&std::fs::read_to_string(root.join("pi/i-have-adhd.json")).unwrap())
            .unwrap()
    };
    assert_eq!(adhd()["alwaysOn"], true);
    // The Stop hooks: Claude Code's runs the relay (one shell word per path), pi's extension talks to the socket.
    let stop = &settings()["hooks"]["Stop"][0]["hooks"][0];
    assert_eq!(
        (stop["type"].as_str(), stop["command"].as_str()),
        (
            Some("command"),
            Some(r"'/Apps/Anvil'\''s app/anvil-app' hook stop '/data/Application Support/a.sock'")
        )
    );
    // PreToolUse: the draft gate on ExitPlanMode, and the branch guard on Bash beside it.
    let pre = &settings()["hooks"]["PreToolUse"];
    assert_eq!(pre[0]["matcher"], "ExitPlanMode");
    assert_eq!(
        (
            pre[1]["matcher"].as_str(),
            pre[1]["hooks"][0]["command"].as_str()
        ),
        (
            Some("Bash"),
            Some(r"'/Apps/Anvil'\''s app/anvil-app' hook git '/data/Application Support/a.sock'")
        )
    );
    assert!(root.join("pi/extensions/anvil-git.ts").exists());
    // The inbox's extension: for purpose sessions in Anvil's pi directory, for the others beside their MCP entry.
    for at in ["pi/extensions/anvil-inbox.ts", "terminal/anvil-inbox.ts"] {
        let inbox = std::fs::read_to_string(root.join(at)).unwrap();
        assert!(
            inbox.contains("const SOCKET = \"/data/Application Support/a.sock\";"),
            "{at}: {inbox}"
        );
    }
    let pi_stop = std::fs::read_to_string(root.join("pi/extensions/anvil-stop.ts")).unwrap();
    assert!(
        pi_stop.contains("const SOCKET = \"/data/Application Support/a.sock\";")
            && pi_stop.contains("agent_before_settle"),
        "{pi_stop}"
    );
    for name in ["models.json", "auth.json"] {
        let link = std::fs::read_link(root.join("pi").join(name)).unwrap();
        assert_eq!(
            link,
            home.join(".pi/agent").join(name),
            "linked, not copied"
        );
    }

    // What the reader (or the CLI) put there stays across a restart.
    std::fs::write(
        root.join("pi/settings.json"),
        r#"{"theme":"mine","skills":["!old/**"]}"#,
    )
    .unwrap();
    let mut claude = claude;
    claude["numStartups"] = json!(7);
    claude["mcpServers"]["theirs"] = json!({ "url": "http://example/mcp" });
    std::fs::write(root.join("claude/.claude.json"), claude.to_string()).unwrap();
    std::fs::write(
        root.join("claude/settings.json"),
        r#"{"theme":"dark","attribution":{"commit":"mine"},"env":{"MINE":"1","CLAUDE_CODE_DISABLE_CRON":"0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("pi/i-have-adhd.json"),
        r#"{"alwaysOn":false,"hideStatus":true}"#,
    )
    .unwrap();
    let token = cli.token().0.clone();

    let again = CliDirs::open(data.path()).unwrap();
    again.write(Path::new("/data/b.sock")).unwrap();
    assert_eq!(again.token().0, token, "the token outlives a restart");
    assert_eq!(
        pi_settings(),
        json!({ "theme": "mine", "skills": ["!old/**", agents_skills] }),
        "the reader's keys and skill entries stay"
    );
    let claude: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("claude/.claude.json")).unwrap())
            .unwrap();
    assert_eq!(claude["numStartups"], 7);
    assert_eq!(settings()["theme"], "dark");
    assert_eq!(settings()["attribution"], json!({ "commit": "", "pr": "" }));
    assert_eq!(
        settings()["env"]["MINE"],
        "1",
        "the reader's own env key stays"
    );
    assert_eq!(settings()["env"]["CLAUDE_CODE_DISABLE_CRON"], "1");
    assert_eq!(
        (adhd()["alwaysOn"].clone(), adhd()["hideStatus"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(claude["mcpServers"]["theirs"]["url"], "http://example/mcp");
    assert_eq!(
        claude["mcpServers"]["anvil"]["args"],
        json!(["mcp", "/data/b.sock"])
    );

    let mode = std::fs::metadata(root.join("mcp-token"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(token.len(), 64);
    assert!(again.dir(Kind::Pi).ends_with("cli/pi"));

    assert_eq!(
        files_under(home),
        before,
        "nothing is written in the reader's home"
    );

    // An unchanged entry is not rewritten: a running Claude Code may be writing its file.
    let compact = claude.to_string();
    std::fs::write(root.join("claude/.claude.json"), &compact).unwrap();
    again.write(Path::new("/data/b.sock")).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("claude/.claude.json")).unwrap(),
        compact
    );

    // A file Anvil cannot read is left alone and reported, and the rest is still written.
    std::fs::write(root.join("claude/.claude.json"), "{ half").unwrap();
    std::fs::remove_file(root.join("pi/skills/new-issue/SKILL.md")).unwrap();
    let e = again.write(Path::new("/data/c.sock")).unwrap_err();
    assert!(e.to_string().contains("is not JSON"), "{e}");
    assert_eq!(
        std::fs::read_to_string(root.join("claude/.claude.json")).unwrap(),
        "{ half"
    );
    assert!(root.join("pi/skills/new-issue/SKILL.md").exists());
    let pi: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("pi/mcp.json")).unwrap()).unwrap();
    assert_eq!(
        pi["mcpServers"]["anvil"]["args"],
        json!(["mcp", "/data/c.sock"])
    );
}

/// The commands only name Anvil's tools, and the flow they walk stays complete without them: each of its steps is a
/// tool a repository session has (goal "One session per repository", fact 7).
#[test]
fn commands_name_existing_tools() {
    home();
    let tools = anvil_server::local::mcp::repo_tool_names();
    for (name, text) in anvil_server::local::cli_dirs::COMMANDS {
        let named: Vec<&str> = text
            .split("**")
            .skip(1)
            .step_by(2)
            .filter(|w| w.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .collect();
        assert!(!named.is_empty(), "/{name} names no tool");
        for tool in named {
            assert!(
                tools.iter().any(|t| t == tool),
                "/{name} names {tool}, which a repository session doesn't have"
            );
        }
    }
    for step in [
        "issue_create",
        "goal_create",
        "propose_interview",
        "propose_facts",
        "propose_plan",
        "goal_status",
        "group_start",
        "complete_step",
        "finish_group",
        "record_verdicts",
        "group_close",
        "goal_end",
        "goal_continue",
    ] {
        assert!(
            tools.iter().any(|t| t == step),
            "{step} is not a tool: {tools:?}"
        );
    }
}

/// The inbox's pi extension (`kit/pi/anvil-inbox.ts`), as Anvil installs it, against a stand-in socket: what Anvil
/// hands over reaches the agent after a tool and before pi settles, and its system prompt sends the agent to the inbox.
#[test]
fn pi_extension_delivers_inbox_messages() {
    home();
    use std::io::{BufRead, BufReader, Write};
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("a.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    // Anvil: the first ask gets a message, the rest nothing.
    let served = std::thread::spawn(move || {
        let mut hellos = vec![];
        for (n, stream) in listener.incoming().take(3).enumerate() {
            let stream = stream.unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            hellos.push(serde_json::from_str::<Value>(&line).unwrap());
            let text = if n == 1 { "MESSAGE FOR YOU" } else { "" };
            writeln!(&stream, "{}", json!({ "text": text })).unwrap();
        }
        hellos
    });
    let extension = dir.path().join("anvil-inbox.ts");
    let kit = include_str!("../kit/pi/anvil-inbox.ts");
    std::fs::write(
        &extension,
        kit.replace("\"__ANVIL_SOCKET__\"", &json!(socket).to_string()),
    )
    .unwrap();
    let script = r#"
        const { default: install } = await import(process.argv[1]);
        const on = {};
        install({ on: (event, handler) => (on[event] = handler) });
        const out = {};
        out.start = await on.before_agent_start({ systemPrompt: "BASE" });
        // Nothing waits after the first tool; a message after the second.
        out.empty = (await on.tool_result({ content: [{ type: "text", text: "ls output" }] })) ?? null;
        out.tool = await on.tool_result({ content: [{ type: "text", text: "ls output" }], structuredContent: { n: 1 } });
        out.settle = (await on.agent_before_settle({ entries: [] })) ?? null;
        console.log(JSON.stringify(out));
    "#;
    let out = std::process::Command::new("node")
        .args(["--input-type=module", "-e", script])
        .arg(&extension)
        .env("ANVIL_MCP_TOKEN", "t0ken")
        .env("ANVIL_SESSION", "s1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out: Value = serde_json::from_slice(&out.stdout).unwrap();

    let prompt = out["start"]["systemPrompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("BASE\n\n") && prompt.contains("inbox_send"),
        "{prompt}"
    );
    assert_eq!(out["empty"], Value::Null, "nothing waits: the result stays");
    assert_eq!(
        out["tool"]["content"],
        json!([{ "type": "text", "text": "ls output" }, { "type": "text", "text": "MESSAGE FOR YOU" }])
    );
    assert_eq!(out["tool"]["structuredContent"], json!({ "n": 1 }));
    assert_eq!(
        out["settle"],
        Value::Null,
        "handed over already: pi settles"
    );
    let hellos = served.join().unwrap();
    for h in &hellos {
        assert_eq!(
            (
                h["kind"].as_str(),
                h["token"].as_str(),
                h["session"].as_str()
            ),
            (Some("inbox"), Some("t0ken"), Some("s1"))
        );
    }
}

/// Agents are sent to Anvil's inbox for anything that needs the reader: by the MCP server's instructions every session
/// gets when it connects, and by the group and setup skills.
#[test]
fn prompts_send_the_agent_to_the_inbox() {
    home();
    let told = anvil_server::local::mcp::INSTRUCTIONS;
    assert!(
        told.contains("Anvil's inbox") && told.contains("inbox_send"),
        "{told}"
    );
    for (name, text) in anvil_server::local::cli_dirs::SKILLS {
        if name == "new-issue" {
            continue;
        }
        assert!(
            text.contains("Anvil's inbox with **inbox_send**"),
            "{name}: no inbox line"
        );
        // inbox_read shows the whole inbox, not only threads.
        assert!(
            text.contains("**inbox_read** shows the whole inbox"),
            "{name}: no inbox_read line"
        );
    }
    assert!(told.contains("inbox_read shows the whole inbox"), "{told}");
    // pi's sessions get the same through the inbox extension's system prompt.
    let pi = include_str!("../kit/pi/anvil-inbox.ts");
    assert!(pi.contains("inbox_read shows the whole inbox"), "{pi}");
}

#[test]
fn a_pi_purpose_session_gets_its_sandbox_with_the_checkout_denied_only_in_setup() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let get = |purpose: Purpose| {
        let env = cli.env(Kind::Pi, purpose, repo.path(), "s1");
        let var = |name: &str| {
            env.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| panic!("{purpose:?}: no {name}"))
        };
        let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX")).unwrap();
        // Searches over the whole disk are refused, as Claude Code's deny rules refuse them.
        let deny: Value = serde_json::from_str(&var("ANVIL_DENY_BASH")).unwrap();
        for p in ["find /", "find * / *", "ls -R ~", "du * $HOME"] {
            assert!(
                deny.as_array().unwrap().contains(&json!(p)),
                "{purpose:?}: {deny}"
            );
        }
        (var("ANVIL_PURPOSE"), sandbox)
    };
    let checkout = json!(repo.path());
    for (purpose, setup) in [
        (Purpose::Setup, true),
        (Purpose::Plan, true),
        (Purpose::Review, true),
        (Purpose::Describe, true),
        (Purpose::Group, false),
    ] {
        let (named, sandbox) = get(purpose);
        assert_eq!(named, purpose.as_str());
        let denied = sandbox["filesystem"]["denyWrite"].as_array().unwrap();
        let writable = sandbox["filesystem"]["allowWrite"].as_array().unwrap();
        assert_eq!(denied.contains(&checkout), setup, "{purpose:?}: {sandbox}");
        assert_eq!(
            writable.contains(&checkout),
            !setup,
            "{purpose:?}: {sandbox}"
        );
        assert!(
            sandbox["network"]["allowedDomains"]
                .as_array()
                .unwrap()
                .contains(&json!("registry.npmjs.org")),
            "{sandbox}"
        );
        assert_eq!(sandbox["network"]["allowLocalBinding"], true);
    }
    // Claude Code gets its sandbox in its settings, not its environment.
    let claude = cli.env(Kind::Claude, Purpose::Group, repo.path(), "s1");
    assert!(!claude.iter().any(|(k, _)| k == "ANVIL_SANDBOX"));
}

/// A review session changes no files and builds nothing (.ai/review-session.md): Claude Code's file tools denied and
/// a sandbox that may not write the checkout, pi's the same through its environment, and no build folders for either.
#[test]
fn a_review_session_is_fenced_and_gets_no_build_folders() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let checkout = json!(repo.path());

    let args = cli.purpose_args(Kind::Claude, Purpose::Review, repo.path());
    let settings: Value = serde_json::from_str(&args[1]).unwrap();
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    for tool in ["Edit", "Write", "NotebookEdit", "AskUserQuestion"] {
        assert!(deny.contains(&json!(tool)), "{tool}: {settings}");
    }
    if cfg!(target_os = "macos") {
        let fs = &settings["sandbox"]["filesystem"];
        assert!(
            fs["denyWrite"].as_array().unwrap().contains(&checkout),
            "{fs}"
        );
    } else {
        container::macos_only("a review session's Claude Code sandbox denies writing the checkout");
    }
    assert!(settings["env"].is_null(), "no build folders: {settings}");

    let env = cli.env(Kind::Pi, Purpose::Review, repo.path(), "s1");
    let var = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    assert_eq!(var("ANVIL_PURPOSE").as_deref(), Some("review"));
    let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX").unwrap()).unwrap();
    let writable = sandbox["filesystem"]["allowWrite"].as_array().unwrap();
    assert!(!writable.contains(&checkout), "{sandbox}");
    assert!(var("CARGO_TARGET_DIR").is_none() && var("ANVIL_BUILD_OUT").is_none());
}

/// No purpose session reads the reader's credentials (issue 087b41f0): tea's config, which holds the Forgejo token,
/// and Anvil's database, for Claude Code's file tools (Read deny rules) and its sandboxed commands (denyRead), and for
/// pi's sandbox. Every purpose, setup and group alike.
#[test]
fn no_purpose_session_reads_the_readers_credentials() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    let home = dirs::home_dir().unwrap();
    let tea = home.join(".config/tea").to_string_lossy().into_owned();
    let db = anvil_server::startup::db_path(std::env::var_os("ANVIL_DB"))
        .to_string_lossy()
        .into_owned();
    for purpose in [
        Purpose::Setup,
        Purpose::Plan,
        Purpose::Group,
        Purpose::Review,
        Purpose::Issue,
    ] {
        let settings: Value =
            serde_json::from_str(&cli.purpose_args(Kind::Claude, purpose, repo.path())[1]).unwrap();
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        // Where a purpose session may start at all (`purpose_ready`: an OS sandbox), it has no escape from it.
        if cli.purpose_ready(Kind::Claude).is_ok() {
            assert_eq!(
                settings["sandbox"]["allowUnsandboxedCommands"],
                json!(false),
                "{purpose:?}"
            );
        }
        for rule in [format!("Read(/{tea}/**)"), format!("Read(/{db})")] {
            assert!(deny.contains(&json!(rule)), "{purpose:?}: {rule}");
        }
        if cfg!(target_os = "macos") {
            let unreadable = settings["sandbox"]["filesystem"]["denyRead"]
                .as_array()
                .unwrap();
            assert!(
                unreadable.contains(&json!(tea)) && unreadable.contains(&json!(db)),
                "{purpose:?}"
            );
            let env = cli.env(Kind::Pi, purpose, repo.path(), "s1");
            let raw = &env.iter().find(|(k, _)| k == "ANVIL_SANDBOX").unwrap().1;
            let pi: Value = serde_json::from_str(raw).unwrap();
            assert!(
                pi["filesystem"]["denyRead"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(tea)),
                "{purpose:?}"
            );
        } else {
            container::macos_only(
                "Claude Code's and pi's sandboxes deny reading tea's config and Anvil's database",
            );
        }
    }
}

/// No purpose session reaches Docker (its sandbox would escape into a container with the worktree's binds): Claude
/// Code's and pi's sandboxes list only their temp folders as Unix sockets, and write nowhere under Docker's or Colima's
/// folders. Tests run in the container through Anvil (`run_tests`), never from a session.
#[test]
fn no_purpose_session_reaches_docker() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    let home = dirs::home_dir().unwrap();
    let docker = [".docker", ".colima"].map(|d| home.join(d).to_string_lossy().into_owned());
    let check = |purpose: Purpose, cli_name: &str, sandbox: &Value| {
        for s in sandbox["network"]["allowUnixSockets"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let s = s.as_str().unwrap();
            assert!(
                (s.starts_with("/tmp/claude-") || s.starts_with("/private/tmp/claude-"))
                    && !s.contains("docker.sock")
                    && !s.contains(".colima"),
                "{purpose:?} ({cli_name}) may use the socket {s}"
            );
        }
        for w in sandbox["filesystem"]["allowWrite"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let w = w.as_str().unwrap();
            assert!(
                !docker.iter().any(|d| w.starts_with(d.as_str())),
                "{purpose:?} ({cli_name}) may write {w}"
            );
        }
    };
    for purpose in [
        Purpose::Setup,
        Purpose::Plan,
        Purpose::Group,
        Purpose::Review,
        Purpose::Issue,
        Purpose::Repo,
    ] {
        let settings: Value =
            serde_json::from_str(&cli.purpose_args(Kind::Claude, purpose, repo.path())[1]).unwrap();
        // Without an OS sandbox (Linux without bwrap) no purpose session starts at all.
        if cli.purpose_ready(Kind::Claude).is_ok() {
            assert!(settings["sandbox"].is_object(), "{purpose:?}: no sandbox");
        }
        check(purpose, "claude", &settings["sandbox"]);
        let env = cli.env(Kind::Pi, purpose, repo.path(), "s1");
        if let Some((_, raw)) = env.iter().find(|(k, _)| k == "ANVIL_SANDBOX") {
            check(purpose, "pi", &serde_json::from_str(raw).unwrap());
        }
    }
}

/// An unattended Claude session (setup, group, review) can't open Claude Code's own question dialog: its questions go
/// through Anvil's inbox, where the point of contact or the reader answers. A New issue session, the reader's own
/// conversation, keeps it.
#[test]
fn unattended_sessions_ask_through_the_inbox_not_a_terminal_dialog() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    let denies = |purpose: Purpose| {
        let settings: Value =
            serde_json::from_str(&cli.purpose_args(Kind::Claude, purpose, repo.path())[1]).unwrap();
        settings["permissions"]["deny"]
            .as_array()
            .unwrap()
            .contains(&json!("AskUserQuestion"))
    };
    for purpose in [
        Purpose::Setup,
        Purpose::Plan,
        Purpose::Group,
        Purpose::Review,
    ] {
        assert!(denies(purpose), "{purpose:?}");
    }
    assert!(!denies(Purpose::Issue));
}

/// Every agent purpose starts with nothing that waits in its terminal: no plan mode at launch (`--permission-mode
/// plan`), and the ExitPlanMode hook installed, which Anvil answers with an allow carrying `updatedInput` so Claude
/// Code's own "proceed?" dialog never shows (`mcp::plan`, tested in `goals::`).
#[test]
fn no_purpose_session_starts_in_plan_mode_and_plan_exit_goes_through_anvil() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    cli.write(Path::new("/data/a.sock")).unwrap();
    let repo = tempfile::tempdir().unwrap();
    for purpose in [
        Purpose::Issue,
        Purpose::Setup,
        Purpose::Plan,
        Purpose::Group,
        Purpose::Review,
    ] {
        let args = cli.purpose_args(Kind::Claude, purpose, repo.path());
        assert!(
            !args.iter().any(|a| a == "--permission-mode" || a == "plan"),
            "{purpose:?}: {args:?}"
        );
        let settings: Value = serde_json::from_str(&args[1]).unwrap();
        assert!(settings.get("defaultMode").is_none(), "{purpose:?}");
        assert!(
            settings["permissions"].get("defaultMode").is_none(),
            "{purpose:?}"
        );
    }
    let settings: Value = serde_json::from_str(
        &std::fs::read_to_string(data.path().join("cli/claude/settings.json")).unwrap(),
    )
    .unwrap();
    let pre = &settings["hooks"]["PreToolUse"][0];
    assert_eq!(pre["matcher"], "ExitPlanMode");
    assert!(
        pre["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" hook plan "),
        "{pre}"
    );
}
