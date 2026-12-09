//! Anvil's own CLI directories (goals/new-issue, new: no donor test). Its own test binary: it points HOME at a
//! temporary folder for the whole process, to prove the reader's `~/.claude` and `~/.pi` are never written.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anvil_core::local::terminal::Kind;
use anvil_server::local::cli_dirs::CliDirs;
use serde_json::{Value, json};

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
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the only other test here reads no environment, and this one sets HOME before anything reads it.
    unsafe { std::env::set_var("HOME", home.path()) };
    std::fs::create_dir_all(home.path().join(".pi/agent")).unwrap();
    std::fs::write(home.path().join(".pi/agent/models.json"), "{}").unwrap();
    std::fs::write(home.path().join(".pi/agent/auth.json"), "{}").unwrap();
    let before = files_under(home.path());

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
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
        ("CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH", "1"),
        ("PONYTAIL_DEFAULT_MODE", "ultra"),
    ] {
        assert_eq!(s["env"][key], value, "{key}");
    }
    assert!(s["env"]["CLAUDE_CODE_DISABLE_1M_CONTEXT"].is_null());
    // pi reads the reader's `~/.agents/skills` whatever its directory: excluded by absolute path.
    let pi_settings = || -> Value {
        serde_json::from_str(&std::fs::read_to_string(root.join("pi/settings.json")).unwrap())
            .unwrap()
    };
    let agents_skills = format!("!{}/**", home.path().join(".agents/skills").display());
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
            home.path().join(".pi/agent").join(name),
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
        files_under(home.path()),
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
        "skip_test",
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
