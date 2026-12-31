//! The workbench's chat on Anvil's socket: five tools that read, with a token of their own (docs/decisions.md, "The
//! workbench's chat reads Anvil").

use crate::support;

use std::path::Path;
use std::time::Duration;

use anvil_server::workbench::{Workbench, editor};
use serde_json::{Value, json};
use support::call;

const TOOLS: [&str; 5] = [
    "code_search",
    "goal_status",
    "issue_find",
    "issue_history",
    "issue_list",
];

// `hello` blocks its thread.
#[tokio::test(flavor = "multi_thread")]
async fn the_editor_reads_with_five_tools_and_its_own_token_and_is_refused_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("anvil.db"))
        .await
        .unwrap();
    let mut actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    // A stand-in for VS Code's server: only its starts matter here.
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fake-reh");
    actors.workbench = Workbench::new(dir.path(), fake).with_editor(actors.editor.clone());
    let (workbench, owner) = (actors.workbench.clone(), actors.editor.clone());
    let socket = dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &actors).unwrap();
    actors.terminals.cli().write(&socket).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, anvil_server::app(&actors)).await });

    let repo = tempfile::tempdir().unwrap();
    let here = repo.path().to_str().unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q", here])
        .status();
    assert!(init.unwrap().success());
    std::fs::write(repo.path().join("lib.rs"), "fn quux_handler() {}\n").unwrap();
    let other = tempfile::tempdir().unwrap();
    let elsewhere = other.path().to_str().unwrap();
    let mut ids = vec![];
    for (cwd, title) in [(here, "Flaky queue click"), (elsewhere, "Not ours")] {
        let new = json!({ "cwd": cwd, "type": "bug", "title": title, "body": "Hangs." });
        let (status, r) = call(&base, "IssueService/CreateIssue", new).await;
        assert_eq!(status, 200, "{r}");
        ids.push(r["issue"]["id"].as_str().unwrap().to_owned());
    }

    workbench.socket().await.unwrap();
    let token = owner.send(editor::Token).await.unwrap().0;
    let ask = async |token: &str, method: &str, mut params: Value| {
        // One request without a handshake, as `support::goals::mcp` sends it.
        params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                  "io.modelcontextprotocol/clientCapabilities": {} });
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        support::editor_relay(&socket, token, here, &body).await
    };
    // Its text, and whether it is an error.
    let tool = async |name: &str, args: Value| {
        let r = ask(
            &token,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        );
        let r = r.await.unwrap();
        let said = r["result"]["content"][0]["text"].as_str();
        let said = said.unwrap_or_else(|| panic!("{name}: {r}")).to_owned();
        (r["result"]["isError"] == true, said)
    };

    let list = ask(&token, "tools/list", json!({})).await.unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, TOOLS);

    let (failed, found) = tool("issue_find", json!({ "query": "queue click" })).await;
    assert!(!failed && found.contains("Flaky queue click"), "{found}");
    let id = &ids[0];
    let (failed, history) = tool("issue_history", json!({ "id": id })).await;
    assert!(!failed && history.contains("Hangs."), "{history}");
    // "This repository" is the page's folder.
    let (failed, ours) = tool("issue_list", json!({})).await;
    assert!(!failed && ours.contains("Flaky queue click"), "{ours}");
    assert!(!ours.contains("Not ours"), "{ours}");
    let code = tool("code_search", json!({ "query": "quux_handler" })).await;
    assert_eq!(code, (false, "lib.rs:1: fn quux_handler() {}".to_owned()));
    let goals = tool("goal_status", json!({})).await;
    assert_eq!(goals, (false, "No goal is running.\n".to_owned()));

    // Everything else: what creates, changes, approves or merges, and what only reads.
    for name in [
        "issue_create",
        "issue_comment",
        "issue_set_state",
        "propose_issue",
        "propose_plan",
        "commit",
        "merge_main",
        "merge_pr",
        "pr_comment",
        "record_review",
        "queue_add",
        "ticket_decide",
        "inbox_send",
        "inbox_read",
        "work_queue",
        "job_log",
    ] {
        let (failed, said) = tool(name, json!({ "id": id, "title": "Made by a chat" })).await;
        let refused = failed && said.contains(&format!("The editor may not call {name}"));
        assert!(refused, "{name}: {said}");
    }
    assert!(!tool("issue_list", json!({})).await.1.contains("Made by"));

    // The token opens nothing of an agent's, and an agent's opens nothing here.
    let key = std::fs::read_to_string(dir.path().join("cli/mcp-key")).unwrap();
    let agents = anvil_server::local::cli_dirs::session_token(&key, "s");
    for wrong in ["", &key, &agents] {
        let refused = ask(wrong, "tools/list", json!({})).await.unwrap_err();
        assert!(
            refused.contains("wrong or missing editor token"),
            "{refused}"
        );
    }
    for kind in ["mcp", "stop", "inbox", "plan", "conversation", "pair"] {
        let said = hello(&socket, kind, &token);
        assert!(
            said["error"].as_str().is_some_and(|e| e.contains("wrong")),
            "{kind}: {said}"
        );
        assert!(!said.to_string().contains(&token), "{kind}");
    }

    // As the workbench's chat itself: there in Pair mode, gone in Quiet.
    for (mode, refused) in [
        ("MODE_PAIR", false),
        ("MODE_QUIET", true),
        ("MODE_ASSISTANT", false),
    ] {
        let set = call(&base, "SettingsService/SetMode", json!({ "mode": mode })).await;
        assert_eq!(set.0, 200);
        assert_eq!(tool("issue_list", json!({})).await.0, refused, "{mode}");
    }

    // The same server keeps its token; the next one gets another, and the old one opens nothing.
    workbench.socket().await.unwrap();
    assert_eq!(owner.send(editor::Token).await.unwrap().0, token);
    workbench.stop().await;
    workbench.socket().await.unwrap();
    let next = owner.send(editor::Token).await.unwrap().0;
    assert_ne!(next, token);
    assert!(ask(&token, "tools/list", json!({})).await.is_err());
    assert!(ask(&next, "tools/list", json!({})).await.is_ok());
}

/// Anvil's answer to a hello of `kind` with this token.
fn hello(socket: &Path, kind: &str, token: &str) -> Value {
    use std::io::{BufRead, BufReader, Write};
    let mut anvil = std::os::unix::net::UnixStream::connect(socket).unwrap();
    let hello = json!({ "kind": kind, "token": token, "session": "s", "input": {} });
    writeln!(anvil, "{hello}").unwrap();
    let mut line = String::new();
    BufReader::new(anvil).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}
