//! Anvil's own CLI directories (goals/new-issue, new: no donor test). Its own test binary: it points HOME at a
//! temporary folder for the whole process, to prove the reader's `~/.claude` and `~/.pi` are never written.

#[path = "support/container.rs"]
mod container;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anvil_core::local::terminal::Kind;
use anvil_server::local::cli_dirs::CliDirs;
use anvil_server::local::terminals::{Driver, Purpose};
use serde_json::{Value, json};

/// The process's HOME: a temporary folder, set once before any test here reads it. Tests run in parallel, so one that
/// set it mid-run changed the home another had already read (a credentials rule for `/root` against one for the temp
/// folder).
fn home() -> &'static Path {
    static HOME: std::sync::LazyLock<tempfile::TempDir> = std::sync::LazyLock::new(|| {
        let home = tempfile::tempdir().unwrap();
        // SAFETY: every test calls `home()` first, so no test reads the environment while it is set.
        unsafe { std::env::set_var("HOME", home.path()) };
        // The reader's own MCP servers, as their CLIs configure them: a research server and one that isn't.
        let config =
            json!({ "mcpServers": { "sift-agent": sift(), "mail": { "command": "/bin/mail" } } });
        std::fs::write(home.path().join(".claude.json"), config.to_string()).unwrap();
        std::fs::create_dir_all(home.path().join(".pi/agent")).unwrap();
        std::fs::write(home.path().join(".pi/agent/mcp.json"), config.to_string()).unwrap();
        // What the reader's own CLIs keep, for a checkout at `repo`: made here, as a test compares the whole home.
        let mine = projects_folder(&home.path().join("repo"));
        for file in [
            "repo/.git/HEAD".to_owned(),
            ".claude/history.jsonl".to_owned(),
            ".claude/memory.db".to_owned(),
            ".claude/paste-cache/1.txt".to_owned(),
            ".claude/local/claude".to_owned(),
            ".claude/projects/-other/memory/MEMORY.md".to_owned(),
            format!(".claude/projects/{mine}/0b1c-2d-3e-4f-5a.jsonl"),
            format!(".claude/projects/{mine}/0b1c-2d-3e-4f-5a/tool-results/1.txt"),
            format!(".claude/projects/{mine}/memory/MEMORY.md"),
            ".claude.json.backup.1".to_owned(),
            ".pi/agent/bin/pi".to_owned(),
        ] {
            let file = home.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
        }
        home
    });
    HOME.path()
}

/// Claude Code's name for a checkout's folder under `~/.claude/projects`.
fn projects_folder(repo: &Path) -> String {
    repo.to_string_lossy()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "-")
}

/// Whether Claude Code's file tools may read `path` under a session's `settings`: its `Read` deny rules are gitignore
/// patterns, `//` an absolute path.
fn file_tools_read(settings: &Value, path: &Path) -> bool {
    let mut rules = ignore::gitignore::GitignoreBuilder::new("/");
    for rule in settings["permissions"]["deny"].as_array().unwrap() {
        if let Some(p) = rule.as_str().unwrap().strip_prefix("Read(/") {
            rules.add_line(None, p.strip_suffix(')').unwrap()).unwrap();
        }
    }
    let rules = rules.build().unwrap();
    !rules.matched_path_or_any_parents(path, false).is_ignore()
}

/// Whether a sandboxed command may read `path`: the closest of `denyRead` and `allowRead` decides. A last `*` is any text.
fn commands_read(sandbox: &Value, path: &Path) -> bool {
    let closest = |key: &str| {
        let paths = sandbox["filesystem"][key].as_array().into_iter().flatten();
        paths
            .map(|p| p.as_str().unwrap())
            .filter(|p| match p.strip_suffix('*') {
                Some(start) => path.to_str().unwrap().starts_with(start),
                None => path.starts_with(p),
            })
            .map(|p| Path::new(p).components().count())
            .max()
    };
    closest("denyRead") <= closest("allowRead")
}

/// The reader's own files, by their path in the home folder: whether each purpose's sessions may read them with Claude
/// Code's file tools, with its sandboxed commands and with pi's (whose file tools are held to its sandbox's `denyRead`).
fn check_reads(files: &[(&str, [bool; 3])]) {
    let home = home();
    let repo = home.join("repo");
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    for purpose in [
        Purpose::Work,
        Purpose::Review,
        Purpose::Council,
        Purpose::Issue,
    ] {
        let args = cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, &repo);
        let settings: Value = serde_json::from_str(&args[1]).unwrap();
        let env = cli.env(Kind::Pi, purpose, Driver::Unattended, &repo, "s1");
        let raw = &env.iter().find(|(k, _)| k == "ANVIL_SANDBOX").unwrap().1;
        let pi: Value = serde_json::from_str(raw).unwrap();
        for (file, [tools, commands, pi_commands]) in files {
            let path = home.join(file);
            assert_eq!(
                file_tools_read(&settings, &path),
                *tools,
                "{purpose:?}: Claude Code's file tools, {file}"
            );
            // Where a purpose session may start at all.
            if cli.purpose_ready(Kind::Claude).is_ok() {
                assert_eq!(
                    commands_read(&settings["sandbox"], &path),
                    *commands,
                    "{purpose:?}: Claude Code's commands, {file}"
                );
            }
            assert_eq!(
                commands_read(&pi, &path),
                *pi_commands,
                "{purpose:?}: pi's commands, {file}"
            );
        }
    }
}

/// The reader's research server in their CLI config (`home`).
fn sift() -> Value {
    json!({ "command": "/bin/sift-agent", "args": ["serve"] })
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
    let root = data.path().join("cli");
    // What an earlier Anvil installed and this one doesn't: the group planner's skill and the `/finish` command.
    let stale = [
        root.join("claude/skills/group-planner/SKILL.md"),
        root.join("pi/skills/group-planner/SKILL.md"),
        root.join("terminal/anvil-repo-plugin/commands/finish.md"),
    ];
    for file in &stale {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "old").unwrap();
    }
    cli.write(Path::new("/data/Application Support/a.sock"))
        .unwrap();
    for file in &stale {
        assert!(!file.exists(), "{}", file.display());
    }
    assert!(!root.join("claude/skills/group-planner").exists());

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
            reviewer.contains("name: reviewer")
                && reviewer.contains("record_review")
                // The brief has the steps' output, never the touched tests'.
                && reviewer.contains("their output is not in the message"),
            "{kind}"
        );
        assert!(!root.join(kind).join("skills/describer").exists(), "{kind}");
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
    let token = cli.session_token("s").0;

    let again = CliDirs::open(data.path()).unwrap();
    again.write(Path::new("/data/b.sock")).unwrap();
    assert_eq!(
        again.session_token("s").0,
        token,
        "the token outlives a restart"
    );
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

    let mode = std::fs::metadata(root.join("mcp-key"))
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
/// tool a repository session has (goal "One session per repository", fact 7); a goal's setup is its work session's.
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
        "goal_status",
        "group_start",
        "goal_end",
        "goal_continue",
    ] {
        assert!(
            tools.iter().any(|t| t == step),
            "{step} is not a tool: {tools:?}"
        );
    }
}

/// ANVIL-451: each text a repository session reads says how to set a goal up without a work session, that only the
/// reader's card decides, that nothing starts, and that nothing the reader asked for is dropped.
#[test]
fn a_repository_session_is_told_how_to_set_a_goal_up() {
    home();
    let text = |all: &[(&str, &'static str)], name: &str| {
        all.iter().find(|(n, _)| *n == name).expect("installed").1
    };
    use anvil_server::local::cli_dirs::{COMMANDS, SKILLS};
    for (name, text) in [
        ("goal", text(&COMMANDS, "goal")),
        ("orchestrator", text(&SKILLS, "orchestrator")),
        ("goal-setup", text(&SKILLS, "goal-setup")),
    ] {
        for says in [
            "`goal_create`",
            "set_up_here",
            "starts or queues",
            "Never drop something the reader asked for",
        ] {
            let bold = says.replace('`', "**");
            assert!(
                text.contains(says) || text.contains(&bold),
                "{name}: {says}"
            );
        }
        assert!(
            [
                "Only that answer decides",
                "only that answer counts",
                "only an answer on a card decides"
            ]
            .iter()
            .any(|w| text.contains(w)),
            "{name}: who decides"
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

/// The same extension tells Anvil which conversation pi is in, at its start and at each turn; a subagent's and an
/// unsaved one are not told, and pi goes on without Anvil.
#[test]
fn pi_extension_reports_its_conversation() {
    home();
    use std::io::{BufRead, BufReader, Write};
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("a.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let served = std::thread::spawn(move || {
        let mut hellos = vec![];
        // `end` closes the list, so one too many shows.
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            if line == "end\n" {
                break;
            }
            hellos.push(serde_json::from_str::<Value>(&line).unwrap());
            writeln!(&stream, "{{}}").unwrap();
        }
        hellos
    });
    let install = |name: &str, socket: &std::path::Path| {
        let extension = dir.path().join(name);
        let kit = include_str!("../kit/pi/anvil-inbox.ts");
        std::fs::write(
            &extension,
            kit.replace("\"__ANVIL_SOCKET__\"", &json!(socket).to_string()),
        )
        .unwrap();
        extension
    };
    let here = install("here.ts", &socket);
    let away = install("away.ts", &dir.path().join("none.sock"));
    let script = r#"
        const ctx = (mode, id, file) => ({ mode, sessionManager: { getSessionId: () => id, getSessionFile: () => file } });
        for (const path of process.argv.slice(1)) {
            const { default: install } = await import(path);
            const on = {};
            install({ on: (event, handler) => (on[event] = handler) });
            on.session_start({ reason: "startup" }, ctx("tui", "c1", "/s/c1.jsonl"));
            on.session_start({ reason: "startup" }, ctx("print", "sub", "/s/sub.jsonl"));
            on.session_start({ reason: "startup" }, ctx("tui", "unsaved", undefined));
            await new Promise((r) => setTimeout(r, 200));
            on.agent_start({}, ctx("tui", "c2", "/s/c2.jsonl"));
        }
    "#;
    let out = std::process::Command::new("node")
        .args(["--input-type=module", "-e", script])
        .args([&here, &away])
        .env("ANVIL_MCP_TOKEN", "t0ken")
        .env("ANVIL_SESSION", "s1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::os::unix::net::UnixStream::connect(&socket)
        .unwrap()
        .write_all(b"end\n")
        .unwrap();
    let want = |id: &str| {
        json!({ "kind": "conversation", "token": "t0ken", "session": "s1",
                "input": { "id": id, "file": format!("/s/{id}.jsonl") } })
    };
    assert_eq!(served.join().unwrap(), [want("c1"), want("c2")]);
}

/// The reviewer skill, as installed for both CLIs, holds the wording the built-in review's prompt has.
#[test]
fn the_installed_reviewer_skill_holds_the_shared_finding_wording() {
    use anvil_core::ai::review::{FINDING_DESCRIPTION, FINDING_REASONING};
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    cli.write(Path::new("/data/a.sock")).unwrap();
    for kind in [Kind::Claude, Kind::Pi] {
        let skill =
            std::fs::read_to_string(cli.dir(kind).join("skills/reviewer/SKILL.md")).unwrap();
        assert!(
            skill.contains(FINDING_DESCRIPTION) && skill.contains(FINDING_REASONING),
            "{skill}"
        );
        assert!(
            !skill.contains("{FINDING_"),
            "a placeholder is left: {skill}"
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
fn a_pi_purpose_session_gets_its_sandbox_with_the_checkout_denied_only_where_it_changes_nothing() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let get = |purpose: Purpose| {
        let env = cli.env(Kind::Pi, purpose, Driver::Unattended, repo.path(), "s1");
        let var = |name: &str| {
            env.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| panic!("{purpose:?}: no {name}"))
        };
        let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX")).unwrap();
        // Searches over the whole disk are refused, as Claude Code's deny rules refuse them.
        let deny: Value = serde_json::from_str(&var("ANVIL_DENY_BASH")).unwrap();
        let spelled = format!("find {} *", home().display());
        for p in ["find /", "find * / *", "ls -R ~", "du * $HOME", &spelled] {
            assert!(
                deny.as_array().unwrap().contains(&json!(p)),
                "{purpose:?}: {deny}"
            );
        }
        (var("ANVIL_PURPOSE"), sandbox)
    };
    let checkout = json!(repo.path());
    for (purpose, setup) in [(Purpose::Work, false), (Purpose::Review, true)] {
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
    let claude = cli.env(
        Kind::Claude,
        Purpose::Work,
        Driver::Unattended,
        repo.path(),
        "s1",
    );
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

    let args = cli.purpose_args(
        Kind::Claude,
        Purpose::Review,
        Driver::Unattended,
        repo.path(),
    );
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

    let env = cli.env(
        Kind::Pi,
        Purpose::Review,
        Driver::Unattended,
        repo.path(),
        "s1",
    );
    let var = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    assert_eq!(var("ANVIL_PURPOSE").as_deref(), Some("review"));
    let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX").unwrap()).unwrap();
    let writable = sandbox["filesystem"]["allowWrite"].as_array().unwrap();
    assert!(!writable.contains(&checkout), "{sandbox}");
    assert!(var("CARGO_TARGET_DIR").is_none() && var("ANVIL_BUILD_OUT").is_none());
}

/// A work session sets its goal up and builds its groups in the goal's worktree: Claude Code keeps its file tools, and
/// its shell commands may write that worktree, never the main checkout or the repository's .git (Anvil commits for it). pi gets the same sandbox through its environment.
#[test]
fn a_work_session_writes_its_worktree_and_not_the_checkout() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (repo, tree) = (dir.path().join("repo"), dir.path().join("tree"));
    std::fs::create_dir(&repo).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(cwd)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);

    let args = cli.purpose_args(Kind::Claude, Purpose::Work, Driver::Unattended, &tree);
    let settings: Value = serde_json::from_str(&args[1]).unwrap();
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    for tool in ["Edit", "Write", "NotebookEdit"] {
        assert!(!deny.contains(&json!(tool)), "{tool}: {settings}");
    }
    let env = cli.env(Kind::Pi, Purpose::Work, Driver::Unattended, &tree, "s1");
    let var = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX").unwrap()).unwrap();
    let writable = sandbox["filesystem"]["allowWrite"].as_array().unwrap();
    assert!(writable.contains(&json!(tree)), "{sandbox}");
    assert!(!writable.contains(&json!(repo.join(".git"))), "{sandbox}");
    assert!(!writable.contains(&json!(repo)), "{sandbox}");
}

/// A session's shell commands keep their caches in a folder of their own, set by a script no session may write; the CLI
/// itself, which starts programs outside the sandbox, doesn't get them. Zig's packages the reader has are linked in, so
/// a first build fetches none of those.
#[test]
fn session_commands_use_their_own_caches() {
    let home = home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    cli.write(Path::new("/tmp/anvil.sock")).unwrap();
    let repo = tempfile::tempdir().unwrap();
    let pi = cli.env(
        Kind::Pi,
        Purpose::Work,
        Driver::Unattended,
        repo.path(),
        "s1",
    );
    let var = |name: &str| pi.iter().find(|(k, _)| k == name).unwrap().1.clone();
    let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX")).unwrap();
    let writable: Vec<&Path> = sandbox["filesystem"]["allowWrite"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| Path::new(w.as_str().unwrap()))
        .collect();
    let may_write = |path: &Path| writable.iter().any(|w| path.starts_with(w));
    // bubblewrap grants only a folder that exists.
    assert!(home.join(".cache/anvil-sessions").is_dir());

    let vars = [
        "CARGO_HOME",
        "npm_config_cache",
        "npm_config_devdir",
        "XDG_CACHE_HOME",
        "GOCACHE",
    ];
    for kind in [Kind::Claude, Kind::Pi] {
        let env = cli.env(kind, Purpose::Work, Driver::Unattended, repo.path(), "s1");
        for name in vars {
            assert!(!env.iter().any(|(k, _)| k == name), "{kind:?} gets {name}");
        }
        let script = &env.iter().find(|(k, _)| k == "CLAUDE_ENV_FILE").unwrap().1;
        assert!(!may_write(Path::new(script)), "{script}");

        // A home of its own: other tests compare the shared one.
        let theirs = tempfile::tempdir().unwrap();
        let package = |cache: &str| theirs.path().join(cache).join("zig/p/pkg-1/build.zig");
        let (from, linked) = (package(".cache"), package(".cache/anvil-sessions"));
        std::fs::create_dir_all(from.parent().unwrap()).unwrap();
        std::fs::write(&from, "zig").unwrap();
        let run = || {
            let print = vars.map(|v| format!("echo \"${v}\"")).join("; ");
            let out = std::process::Command::new("bash")
                .args(["-c", &format!("set -eu; . \"$1\"; {print}"), "bash", script])
                .env("HOME", theirs.path())
                .output()
                .unwrap();
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let out = run();
        assert_eq!(out.lines().count(), vars.len(), "{out}");
        for line in out.lines() {
            let inside = Path::new(line).strip_prefix(theirs.path()).unwrap();
            assert!(may_write(&home.join(inside)), "not writable: {line}");
        }
        assert_eq!(std::fs::read_to_string(&linked).unwrap(), "zig");
        // The reader cleared Zig's cache: a dead link would stop Zig from fetching the package again.
        std::fs::remove_dir_all(theirs.path().join(".cache/zig")).unwrap();
        run();
        assert!(std::fs::symlink_metadata(linked.parent().unwrap()).is_err());
    }
}

/// The key's file is the reader's alone however it was left, and a new key reaches every handle already given out.
#[test]
fn opening_tightens_the_keys_mode_and_rotating_changes_every_clones_tokens() {
    home();
    let data = tempfile::tempdir().unwrap();
    let old = CliDirs::open(data.path()).unwrap().session_token("s").0;
    let file = data.path().join("cli/mcp-key");
    let mode = || std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    let loosen = || std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644));

    loosen().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    assert_eq!(mode(), 0o600);
    assert_eq!(cli.session_token("s").0, old, "the same key");

    let clone = cli.clone();
    loosen().unwrap();
    cli.rotate().unwrap();
    let new = clone.session_token("s").0;
    assert_ne!(new, old);
    assert_eq!(mode(), 0o600);
    let again = CliDirs::open(data.path()).unwrap();
    assert_eq!(again.session_token("s").0, new, "the new key is kept");

    // A key that can't be written is an error, and changes nothing.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(cli.rotate().is_err());
    assert_eq!(cli.session_token("s").0, new);
}

/// A new key whose write fails (a full disk, say) leaves the old one in the file, so running sessions keep their access
/// after an Anvil restart too. The write fails in a child of this test, which may write no file at all.
#[test]
fn a_key_that_cannot_be_written_leaves_the_old_one_in_its_file() {
    const CHILD: &str = "ANVIL_TEST_ROTATE_IN";
    if let Some(data) = std::env::var_os(CHILD) {
        assert!(CliDirs::open(Path::new(&data)).unwrap().rotate().is_err());
        return;
    }
    let data = tempfile::tempdir().unwrap();
    CliDirs::open(data.path()).unwrap();
    let file = data.path().join("cli/mcp-key");
    let key = std::fs::read_to_string(&file).unwrap();
    let child = std::process::Command::new("sh")
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 0; exec \"$0\" --exact \"$1\"",
        ])
        .arg(std::env::current_exe().unwrap())
        .arg("a_key_that_cannot_be_written_leaves_the_old_one_in_its_file")
        .env(CHILD, data.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && said.contains("1 passed"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), key);
}

/// No purpose session reads the key its token is made from: with it, it could make any session's.
#[test]
fn no_purpose_session_reads_the_mcp_key() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    let key = anvil_server::startup::db_path(std::env::var_os("ANVIL_DB"))
        .with_file_name("cli")
        .join("mcp-key")
        .to_string_lossy()
        .into_owned();
    for purpose in [Purpose::Work, Purpose::Review, Purpose::Issue] {
        let args = cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path());
        let settings: Value = serde_json::from_str(&args[1]).unwrap();
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        assert!(
            deny.contains(&json!(format!("Read(/{key})"))),
            "{purpose:?}"
        );
        let env = cli.env(Kind::Pi, purpose, Driver::Unattended, repo.path(), "s1");
        let raw = &env.iter().find(|(k, _)| k == "ANVIL_SANDBOX").unwrap().1;
        let pi: Value = serde_json::from_str(raw).unwrap();
        let unreadable = pi["filesystem"]["denyRead"].as_array().unwrap();
        assert!(unreadable.contains(&json!(key)), "{purpose:?}");
    }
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
    for purpose in [Purpose::Work, Purpose::Review, Purpose::Issue] {
        let settings: Value = serde_json::from_str(
            &cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path())[1],
        )
        .unwrap();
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
            let env = cli.env(Kind::Pi, purpose, Driver::Unattended, repo.path(), "s1");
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

/// No purpose session reads what the reader typed in a shell, a REPL or a database client, nor pi's folder (their
/// conversations, memories and sign-ins). Only pi's own program there stays readable, to commands.
#[test]
fn no_purpose_session_reads_the_readers_shell_history_or_pi_folder() {
    const NONE: [bool; 3] = [false; 3];
    check_reads(&[
        (".zsh_history", NONE),
        (".zsh_sessions/1.history", NONE),
        (".bash_history", NONE),
        (".bash_sessions/1.history", NONE),
        (".local/share/fish/fish_history", NONE),
        (".local/share/atuin/history.db", NONE),
        (".python_history", NONE),
        (".node_repl_history", NONE),
        (".psql_history", NONE),
        (".mysql_history", NONE),
        (".sqlite_history", NONE),
        (".pi/agent/sessions/1.jsonl", NONE),
        (".pi/agent/auth.json", NONE),
        (".pi/agent/bin/pi", [false, true, true]),
        ("repo/src/main.rs", [true; 3]),
    ]);
}

/// No purpose session reads a folder macOS guards with a popup: its command would wait for the reader's answer, all
/// night when they are away. A repository kept in one is still read.
#[test]
fn no_purpose_session_can_raise_a_macos_popup() {
    const NONE: [bool; 3] = [false; 3];
    check_reads(&[
        ("Desktop/a.txt", NONE),
        ("Documents/a.txt", NONE),
        ("Downloads/a.txt", NONE),
        ("Movies/TV/a", NONE),
        ("Music/Music/a", NONE),
        ("Pictures/Photos Library.photoslibrary/a", NONE),
        ("Library/Containers/app/a", NONE),
        ("Library/Mobile Documents/a", NONE),
        ("/Volumes/Disk/a", NONE),
        (".cargo/registry/src/a.rs", [true; 3]),
        ("Library/Caches/a", [true; 3]),
    ]);
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = home().join("Documents/repo");
    let env = cli.env(Kind::Pi, Purpose::Work, Driver::Unattended, &repo, "s1");
    let raw = &env.iter().find(|(k, _)| k == "ANVIL_SANDBOX").unwrap().1;
    let pi: Value = serde_json::from_str(raw).unwrap();
    assert!(commands_read(&pi, &repo.join("a.rs")));
    assert!(!commands_read(&pi, &home().join("Desktop/a.txt")));
}

/// No purpose session reads the reader's Claude Code folder (their conversations, memories, pasted text) or its config
/// beside it, which can hold MCP servers' keys. Claude Code keeps the memory of its own repository (`reader_memory`).
#[test]
fn no_purpose_session_reads_the_readers_claude_folder_except_its_repositorys_memory() {
    const NONE: [bool; 3] = [false; 3];
    let mine = projects_folder(&home().join("repo"));
    let mine = |file: &str| format!(".claude/projects/{mine}/{file}");
    check_reads(&[
        (".claude/history.jsonl", NONE),
        (".claude/memory.db", NONE),
        (".claude/paste-cache/1.txt", NONE),
        (".claude/projects/-other/memory/MEMORY.md", NONE),
        (&mine("0b1c-2d-3e-4f-5a.jsonl"), NONE),
        // Written after the session started: a transcript, and its tool results.
        (&mine("later.jsonl"), NONE),
        (&mine("1b1c-2d-3e-4f-5a/tool-results/1.txt"), NONE),
        (".claude/projects/-new/later.jsonl", NONE),
        (&mine("memory/MEMORY.md"), [true, true, false]),
        (&mine("memory/new.md"), [true, true, false]),
        (".claude/local/claude", [true; 3]),
        (".claude.json", NONE),
        (".claude.json.backup.1", NONE),
        // Made after the session started.
        (".claude.json.backup.later", NONE),
    ]);
    // Anvil itself still reads the reader's config: a steered work session gets their research server.
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let args = cli.purpose_args(
        Kind::Claude,
        Purpose::Work,
        Driver::Steered,
        &home().join("repo"),
    );
    assert!(args.iter().any(|a| a.contains("sift-agent")), "{args:?}");
    // The settings are one argument, whose length the OS limits: no rule of its own for a conversation.
    assert!(!args[1].contains("0b1c-2d"), "{}", args[1]);
}

/// An ordinary or repository session reads what the reader can, conversations of Anvil's own sessions included: no deny
/// rule and no sandbox in its arguments, the files they name or its environment.
#[test]
fn ordinary_and_repository_sessions_are_not_fenced() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    cli.write(Path::new("/data/a.sock")).unwrap();
    for kind in [Kind::Claude, Kind::Pi] {
        let mut given = vec![];
        for arg in [cli.terminal_args(kind), cli.repo_args(kind)].concat() {
            let path = Path::new(&arg);
            if path.is_dir() {
                given.extend(files_under(path).iter().map(|f| read(Path::new(f))));
            } else if path.is_file() {
                given.push(read(path));
            }
            given.push(arg);
        }
        assert!(given.len() > 4, "{kind:?}: its files were read: {given:?}");
        for (name, value) in [cli.terminal_env("s1"), cli.repo_env(kind, "s1")].concat() {
            given.extend([name, value]);
        }
        for text in given {
            for fence in [
                "\"permissions\"",
                "\"deny\"",
                "Read(",
                "sandbox",
                "denyRead",
                "ANVIL_SANDBOX",
                "ANVIL_DENY_BASH",
            ] {
                assert!(!text.contains(fence), "{kind:?}: {fence} in {text}");
            }
        }
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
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
        Purpose::Work,
        Purpose::Review,
        Purpose::Issue,
        Purpose::Repo,
    ] {
        let settings: Value = serde_json::from_str(
            &cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path())[1],
        )
        .unwrap();
        // Without an OS sandbox (Linux without bwrap) no purpose session starts at all.
        if cli.purpose_ready(Kind::Claude).is_ok() {
            assert!(settings["sandbox"].is_object(), "{purpose:?}: no sandbox");
        }
        check(purpose, "claude", &settings["sandbox"]);
        let env = cli.env(Kind::Pi, purpose, Driver::Unattended, repo.path(), "s1");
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
        let settings: Value = serde_json::from_str(
            &cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path())[1],
        )
        .unwrap();
        settings["permissions"]["deny"]
            .as_array()
            .unwrap()
            .contains(&json!("AskUserQuestion"))
    };
    for purpose in [Purpose::Work, Purpose::Review] {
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
    for purpose in [Purpose::Issue, Purpose::Work, Purpose::Review] {
        let args = cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path());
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

/// A git checkout to start sessions in.
fn checkout() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    repo
}

/// The research servers a session's launch gives it: Claude Code's `--mcp-config`, and pi's `ANVIL_RESEARCH_MCP`.
fn research(
    cli: &CliDirs,
    purpose: Purpose,
    driver: Driver,
    cwd: &Path,
) -> (Option<Value>, Option<Value>) {
    let args = cli.purpose_args(Kind::Claude, purpose, driver, cwd);
    let claude = args
        .iter()
        .position(|a| a == "--mcp-config")
        .map(|at| serde_json::from_str(&args[at + 1]).unwrap());
    let env = cli.env(Kind::Pi, purpose, driver, cwd, "s1");
    let pi = env
        .iter()
        .find(|(k, _)| k == "ANVIL_RESEARCH_MCP")
        .map(|(_, v)| serde_json::from_str(v).unwrap());
    (claude, pi)
}

/// ANVIL-365 fact 19: an unattended work session's CLI gets no research servers, nor does any other purpose session.
#[test]
fn an_unattended_work_session_has_no_research_servers() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = checkout();
    assert_eq!(
        research(&cli, Purpose::Work, Driver::Unattended, repo.path()),
        (None, None)
    );
    assert_eq!(
        research(&cli, Purpose::Review, Driver::Steered, repo.path()),
        (None, None)
    );
}

/// ANVIL-365 fact 19: a steered work session gets the reader's research server, and only it; the same session, its
/// launch decided again as unattended (the queue took it over), loses it.
#[test]
fn research_servers_follow_who_drives_the_work_session() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = checkout();
    let steered = research(&cli, Purpose::Work, Driver::Steered, repo.path());
    assert_eq!(
        steered,
        (
            Some(json!({ "mcpServers": { "sift-agent": sift() } })),
            Some(json!({ "sift-agent": sift() }))
        )
    );
    assert_eq!(
        research(&cli, Purpose::Work, Driver::Unattended, repo.path()),
        (None, None)
    );
}

/// ANVIL-365 fact 5: the plan council only reads. On both CLIs its file tools are denied and its sandbox may not write
/// the checkout, it gets no research servers whoever drives the goal, and its skill is installed.
#[test]
fn a_council_session_is_fenced_like_a_review() {
    home();
    assert_eq!(Purpose::parse("council"), Some(Purpose::Council));
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    cli.write(Path::new("/data/a.sock")).unwrap();
    let repo = checkout();
    let tree = json!(repo.path());

    let of = |purpose| -> Value {
        serde_json::from_str(
            &cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path())[1],
        )
        .unwrap()
    };
    let settings = of(Purpose::Council);
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    for tool in ["Edit", "Write", "NotebookEdit", "AskUserQuestion"] {
        assert!(deny.contains(&json!(tool)), "{tool}: {settings}");
    }
    assert_eq!(settings, of(Purpose::Review), "a review's settings");

    let env = cli.env(
        Kind::Pi,
        Purpose::Council,
        Driver::Unattended,
        repo.path(),
        "s1",
    );
    let var = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    assert_eq!(var("ANVIL_PURPOSE").as_deref(), Some("council"));
    let sandbox: Value = serde_json::from_str(&var("ANVIL_SANDBOX").unwrap()).unwrap();
    let fs = &sandbox["filesystem"];
    assert!(
        fs["denyWrite"].as_array().unwrap().contains(&tree),
        "{sandbox}"
    );
    assert!(
        !fs["allowWrite"].as_array().unwrap().contains(&tree),
        "{sandbox}"
    );
    assert_eq!(
        research(&cli, Purpose::Council, Driver::Steered, repo.path()),
        (None, None)
    );
    for kind in ["claude", "pi"] {
        let skill = data
            .path()
            .join("cli")
            .join(kind)
            .join("skills/council/SKILL.md");
        let skill = std::fs::read_to_string(skill).unwrap();
        assert!(
            skill.contains("name: council") && skill.contains("record_council"),
            "{kind}"
        );
    }
}

/// No purpose session reads the file that holds the Forgejo token, the one it is written as first, or the database's
/// backups, which held the token before: for Claude Code's file tools and commands, and for pi. Named here as they are
/// on the disk, so a renamed file must be denied under its new name.
#[test]
fn no_purpose_session_reads_the_private_file() {
    home();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    let db = anvil_server::startup::db_path(std::env::var_os("ANVIL_DB"));
    let files = [
        db.with_file_name("state.dat"),
        db.with_file_name("state.dat.new"),
        PathBuf::from(format!("{}.bak-*", db.display())),
    ];
    for purpose in [
        Purpose::Issue,
        Purpose::Work,
        Purpose::Review,
        Purpose::Council,
    ] {
        let args = cli.purpose_args(Kind::Claude, purpose, Driver::Unattended, repo.path());
        let claude: Value = serde_json::from_str(&args[1]).unwrap();
        let env = cli.env(Kind::Pi, purpose, Driver::Unattended, repo.path(), "s1");
        let raw = &env.iter().find(|(k, _)| k == "ANVIL_SANDBOX").unwrap().1;
        let pi: Value = serde_json::from_str(raw).unwrap();
        let listed = |v: &Value, item: String| v.as_array().unwrap().contains(&json!(item));
        for file in &files {
            let file = file.display().to_string();
            let what = format!("{purpose:?}: {file}");
            assert!(
                listed(&claude["permissions"]["deny"], format!("Read(/{file})")),
                "{what}"
            );
            assert!(
                listed(&pi["filesystem"]["denyRead"], file.clone()),
                "{what}"
            );
            if cli.purpose_ready(Kind::Claude).is_ok() {
                assert!(
                    listed(&claude["sandbox"]["filesystem"]["denyRead"], file),
                    "{what}"
                );
            } else {
                container::macos_only(
                    "Claude Code's sandbox denies reading the Forgejo token's file",
                );
            }
        }
    }
}
