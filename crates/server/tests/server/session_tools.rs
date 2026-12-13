//! The reader's essentials in Anvil's CLI directories (docs/decisions.md, "Agent sessions: Anvil's CLI directories with
//! the reader's essentials"): detected with each CLI's list, installed or updated with each project's documented
//! commands, in Anvil's directories only, against a fake `claude` and `pi` that log every call.

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::{call, serve, stream};

struct Anvil {
    dir: tempfile::TempDir,
    base: String,
}

impl Anvil {
    /// Every call the fake CLIs got: `<cli>|<its config directory>|<args>`.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn cli(&self, kind: &str) -> PathBuf {
        self.dir.path().join("cli").join(kind)
    }

    /// `<cli>|<its directory>|<args>` as the log writes it.
    fn call(&self, kind: &str, args: &str) -> String {
        format!("{kind}|{}|{args}", self.cli(kind).display())
    }

    /// What the fake `kind` lists as installed.
    fn installed(&self, kind: &str, line: &str) {
        let file = self.dir.path().join(format!("state-{kind}"));
        let had = std::fs::read_to_string(&file).unwrap_or_default();
        std::fs::write(file, format!("{had}{line}\n")).unwrap();
    }

    /// Makes the fake fail the call with these args.
    fn fails(&self, args: &str) {
        std::fs::write(self.dir.path().join("fail"), format!("{args}\n")).unwrap();
    }

    async fn run(&self, update: bool) -> (u16, Value) {
        call(
            &self.base,
            "SettingsService/RunSessionTools",
            json!({ "update": update }),
        )
        .await
    }
}

/// A fake agent CLI: logs `<cli>|<config dir>|<args>`; `plugin list` / `list` print its state file; `plugin install
/// <x>` and `install <x>` add `<x>` to it; the args named in `fail` fail; a `slow` file makes a list take a second;
/// with a `broken-list` file a list fails once anything is installed.
fn fake(dir: &Path) -> String {
    let script = dir.join("fake-cli");
    let d = dir.display();
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
who=$1; shift
echo "$who|$CLAUDE_CONFIG_DIR$PI_CODING_AGENT_DIR|$*" >> "{d}/calls.log"
state="{d}/state-$who"
case "$*" in
  "plugin list"|list) [ -f "{d}/slow" ] && sleep 1
    if [ -f "{d}/broken-list" ] && [ -s "$state" ]; then echo "list broken: $*"; exit 1; fi
    cat "$state" 2>/dev/null; exit 0 ;;
esac
if grep -qxF "$*" "{d}/fail" 2>/dev/null; then echo "refused: $*"; exit 1; fi
case "$1 $2" in
  "plugin install") echo "$3" >> "$state" ;;
  "install "*) echo "$2" >> "$state" ;;
esac
echo "done: $*"
"#
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    script.display().to_string()
}

async fn setup() -> Anvil {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    let bin = fake(dir.path());
    let (status, r) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": {
            "claudeCommand": format!("'{bin}' claude"),
            "piCommand": format!("'{bin}' pi"),
        } } }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    // sandbox-runtime installed at its pinned version, so no test runs npm (its install command: the unit test).
    let (name, version) = anvil_server::local::session_tools::SANDBOX_RUNTIME;
    let srt = dir.path().join("cli/pi/node_modules").join(name);
    std::fs::create_dir_all(&srt).unwrap();
    std::fs::write(
        srt.join("package.json"),
        json!({ "version": version }).to_string(),
    )
    .unwrap();
    Anvil { dir, base }
}

fn row<'a>(state: &'a Value, tool: &str, cli: &str) -> &'a Value {
    state["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["tool"] == tool && t["cli"] == cli)
        .unwrap()
}

#[tokio::test]
async fn missing_tools_are_installed_with_their_documented_commands_in_anvils_directories() {
    let a = setup().await;
    a.installed("pi", "npm:@tintinweb/pi-subagents");
    a.fails("plugin install ponytail@ponytail");
    let mut watch = stream(&a.base, "SettingsService/WatchSessionTools", json!({})).await;
    let first = watch.recv().await.unwrap();
    assert_eq!(row(&first, "ponytail", "claude")["state"], "unknown");

    let (status, r) = a.run(false).await;
    assert_eq!(status, 200, "{r}");
    let claude = |args: &str| a.call("claude", args);
    let pi = |args: &str| a.call("pi", args);
    assert_eq!(
        a.calls(),
        [
            claude("plugin list"),
            claude("plugin marketplace add ayghri/i-have-adhd"),
            claude("plugin install i-have-adhd@i-have-adhd"),
            claude("plugin list"),
            claude("plugin marketplace add DietrichGebert/ponytail"),
            claude("plugin install ponytail@ponytail"),
            claude("plugin list"),
            pi("list"),
            pi("install https://github.com/ayghri/i-have-adhd"),
            pi("list"),
            pi("install git:github.com/DietrichGebert/ponytail"),
            pi("list"),
        ],
        "pi-subagents was there already: nothing runs for it"
    );

    // Every change reached the watcher; the failed one keeps its output, the others still installed.
    let mut seen = vec![first];
    while let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(500), watch.recv()).await {
        seen.push(m);
    }
    assert!(
        seen.iter()
            .any(|s| row(s, "i-have-adhd", "pi")["state"] == "installing")
    );
    let last = seen.last().unwrap();
    assert!(!last["running"].as_bool().unwrap_or_default());
    for (tool, cli) in [
        ("i-have-adhd", "claude"),
        ("i-have-adhd", "pi"),
        ("ponytail", "pi"),
        ("pi-subagents", "pi"),
        ("sandbox-runtime", "pi"),
    ] {
        assert_eq!(row(last, tool, cli)["state"], "installed", "{tool} {cli}");
    }
    let failed = row(last, "ponytail", "claude");
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["output"]
            .as_str()
            .unwrap()
            .contains("refused: plugin install ponytail@ponytail"),
        "{failed}"
    );

    // Update: each installed tool's documented update commands; the missing one is installed again.
    std::fs::remove_file(a.dir.path().join("calls.log")).unwrap();
    a.fails("nothing");
    let (status, r) = a.run(true).await;
    assert_eq!(status, 200, "{r}");
    let calls = a.calls();
    for expected in [
        claude("plugin marketplace update i-have-adhd"),
        claude("plugin update i-have-adhd@i-have-adhd"),
        claude("plugin install ponytail@ponytail"),
        pi("update https://github.com/ayghri/i-have-adhd"),
        pi("update git:github.com/DietrichGebert/ponytail"),
        pi("update npm:@tintinweb/pi-subagents"),
    ] {
        assert!(calls.contains(&expected), "{expected} in {calls:#?}");
    }
    let mut watch = stream(&a.base, "SettingsService/WatchSessionTools", json!({})).await;
    let now = watch.recv().await.unwrap();
    assert_eq!(row(&now, "ponytail", "claude")["state"], "installed");
}

#[tokio::test]
async fn one_run_at_a_time_and_a_missing_cli_fails_only_its_own_tools() {
    let a = setup().await;
    std::fs::write(a.dir.path().join("slow"), "").unwrap();
    let base = a.base.clone();
    let first = tokio::spawn(async move {
        call(
            &base,
            "SettingsService/RunSessionTools",
            json!({ "update": false }),
        )
        .await
    });
    let mut watch = stream(&a.base, "SettingsService/WatchSessionTools", json!({})).await;
    while !watch.recv().await.unwrap()["running"]
        .as_bool()
        .unwrap_or_default()
    {}
    let (status, r) = a.run(false).await;
    assert_ne!(status, 200, "a second run while one goes: {r}");
    assert!(r.to_string().contains("already"), "{r}");
    assert_eq!(first.await.unwrap().0, 200);

    // pi not found: its tools fail with why; Claude's stand.
    let (status, r) = call(
        &a.base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": {
            "claudeCommand": format!("'{}' claude", a.dir.path().join("fake-cli").display()),
            "piCommand": "/nonexistent/pi",
        } } }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (status, r) = a.run(false).await;
    assert_eq!(status, 200, "{r}");
    let mut watch = stream(&a.base, "SettingsService/WatchSessionTools", json!({})).await;
    let now = watch.recv().await.unwrap();
    assert_eq!(row(&now, "ponytail", "claude")["state"], "installed");
    let pi = row(&now, "pi-subagents", "pi");
    assert_eq!(pi["state"], "failed", "{now}");
    assert!(
        pi["output"].as_str().unwrap().contains("/nonexistent/pi"),
        "{pi}"
    );
}

#[tokio::test]
async fn a_list_that_fails_after_an_install_says_why() {
    let a = setup().await;
    std::fs::write(a.dir.path().join("broken-list"), "").unwrap();
    let (status, r) = a.run(false).await;
    assert_eq!(status, 200, "{r}");
    let mut watch = stream(&a.base, "SettingsService/WatchSessionTools", json!({})).await;
    let now = watch.recv().await.unwrap();
    let adhd = row(&now, "i-have-adhd", "claude");
    assert_eq!(adhd["state"], "failed", "{now}");
    assert!(
        adhd["output"]
            .as_str()
            .unwrap()
            .contains("list broken: plugin list"),
        "{adhd}"
    );
}
