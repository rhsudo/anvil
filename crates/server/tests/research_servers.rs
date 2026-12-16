//! A plan session's research servers, read from the reader's own CLI config. Its own test binary: it writes that
//! config in its HOME, which `cli_dirs.rs` proves Anvil never writes in.

#[path = "support/container.rs"]
mod container;

use std::path::Path;

use anvil_core::local::terminal::Kind;
use anvil_server::local::cli_dirs::CliDirs;
use anvil_server::local::terminals::Purpose;
use serde_json::{Value, json};

/// The process's HOME: a temporary folder, set once before the test reads it.
fn home() -> &'static Path {
    static HOME: std::sync::LazyLock<tempfile::TempDir> = std::sync::LazyLock::new(|| {
        let home = tempfile::tempdir().unwrap();
        // SAFETY: the one test here calls `home()` first, so nothing reads the environment while it is set.
        unsafe { std::env::set_var("HOME", home.path()) };
        home
    });
    HOME.path()
}

/// A plan session researches the web with the reader's own search server, as their CLI configures it (.ai/plan-stage.md):
/// Claude Code through `--mcp-config`, pi through `ANVIL_RESEARCH_MCP` (anvil-research.ts registers it). Only that
/// server, and only for a plan session.
#[test]
fn only_a_plan_session_gets_the_readers_research_server() {
    let home = home();
    let sift = json!({ "command": "/bin/sift-agent", "args": ["serve"] });
    let config =
        json!({ "mcpServers": { "sift-agent": sift, "mail": { "command": "/bin/mail" } } });
    std::fs::write(home.join(".claude.json"), config.to_string()).unwrap();
    std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
    std::fs::write(home.join(".pi/agent/mcp.json"), config.to_string()).unwrap();
    let data = tempfile::tempdir().unwrap();
    let cli = CliDirs::open(data.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();

    let args = cli.purpose_args(Kind::Claude, Purpose::Plan, repo.path());
    let at = args.iter().position(|a| a == "--mcp-config").unwrap();
    let given: Value = serde_json::from_str(&args[at + 1]).unwrap();
    assert_eq!(given, json!({ "mcpServers": { "sift-agent": sift } }));
    let env = cli.env(Kind::Pi, Purpose::Plan, repo.path(), "s1");
    let research = env.iter().find(|(k, _)| k == "ANVIL_RESEARCH_MCP").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&research.1).unwrap(),
        json!({ "sift-agent": sift })
    );

    for purpose in [Purpose::Group, Purpose::Review, Purpose::Setup] {
        let args = cli.purpose_args(Kind::Claude, purpose, repo.path());
        assert!(!args.iter().any(|a| a == "--mcp-config"), "{purpose:?}");
        let env = cli.env(Kind::Pi, purpose, repo.path(), "s1");
        assert!(
            !env.iter().any(|(k, _)| k == "ANVIL_RESEARCH_MCP"),
            "{purpose:?}"
        );
    }
}
