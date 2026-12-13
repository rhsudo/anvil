//! The agents' code_search: a BM25 index per repository, kept current by a watcher, behind an MCP tool.

use crate::support;

use std::path::Path;

use serde_json::{Value, json};

use anvil_server::local::code_index::{CodeIndex, Hit};
use anvil_server::otp::{Flags, Root, Strategy};

/// The code index server alone under its own supervisor, its files in `data`/code-index. Keep the `Root`: dropping it
/// stops the server.
async fn start(data: &Path) -> (CodeIndex, Root) {
    let index = CodeIndex::default();
    let flags = Flags {
        strategy: Strategy::OneForOne,
        intensity: 3,
        period: std::time::Duration::from_secs(60),
    };
    let root = Root::start(flags, vec![index.child_spec(data.join("code-index"))])
        .await
        .unwrap();
    (index, root)
}

fn git_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    dir
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[tokio::test]
async fn ranks_by_bm25() {
    let repo = git_repo();
    let root = repo.path();
    write(root, ".gitignore", "ignored.rs\n");
    write(
        root,
        "src/many.rs",
        "fn a() {}\nlet frobnicate = 1;\nfrobnicate(frobnicate);\n",
    );
    write(
        root,
        "src/once.rs",
        &format!(
            "{}\nfrobnicate once among many other words here\n",
            "// filler line\n".repeat(30)
        ),
    );
    write(
        root,
        "ignored.rs",
        "frobnicate frobnicate frobnicate frobnicate\n",
    );
    write(root, "img.bin", "frobnicate\0binary");
    let data = tempfile::tempdir().unwrap();
    let (index, _root) = start(data.path()).await;

    let hits = index.search(root, "frobnicate", 10).await.unwrap();
    let paths: Vec<_> = hits.iter().map(|h| (h.path.as_str(), h.line)).collect();
    assert_eq!(
        paths,
        vec![("src/many.rs", 2), ("src/once.rs", 32)],
        "{hits:?}"
    );
    assert_eq!(
        hits[1].snippet,
        "frobnicate once among many other words here"
    );
    assert_eq!(index.search(root, "  ", 10).await.unwrap(), vec![]);
    // Porter stemming ("word" finds "words"), and FTS5 syntax in a query is searched for, not parsed.
    assert_eq!(
        index.search(root, "word", 10).await.unwrap()[0].path,
        "src/once.rs"
    );
    assert!(
        index
            .search(root, "frob* OR \"", 10)
            .await
            .unwrap()
            .is_empty()
    );
    // The index is a file per repository in the given folder.
    assert_eq!(
        std::fs::read_dir(data.path().join("code-index"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "db")
            })
            .count(),
        1
    );
}

/// Searches until `ok` holds for the hits (the watcher batches for 300 ms; FSEvents adds its own latency).
async fn until(
    index: &CodeIndex,
    root: &Path,
    query: &str,
    ok: impl Fn(&[Hit]) -> bool,
) -> Vec<Hit> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let hits = index.search(root, query, 10).await.unwrap();
        if ok(&hits) {
            return hits;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{query}: still {hits:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn follows_edits() {
    let repo = git_repo();
    let root = repo.path();
    // Two windows: lines 1–80 and 61–100. An edit in the second keeps the first's chunk and its id.
    let mut lines: Vec<String> = (1..=100).map(|n| format!("filler {n}")).collect();
    lines[0] = "steady".into();
    lines[89] = "before".into();
    write(root, "a.rs", &lines.join("\n"));
    let data = tempfile::tempdir().unwrap();
    let (index, _root) = start(data.path()).await;
    let steady = index.search(root, "steady", 10).await.unwrap();
    assert_eq!(steady.len(), 1);

    // Edited.
    lines[89] = "after".into();
    write(root, "a.rs", &lines.join("\n"));
    until(&index, root, "after", |h| h.len() == 1 && h[0].line == 90).await;
    assert!(index.search(root, "before", 10).await.unwrap().is_empty());
    assert_eq!(index.search(root, "steady", 10).await.unwrap(), steady);

    // Added, in a new folder.
    write(root, "src/deep/b.rs", "fn added() {}\n");
    until(&index, root, "added", |h| {
        h.len() == 1 && h[0].path == "src/deep/b.rs"
    })
    .await;

    // Deleted.
    std::fs::remove_file(root.join("a.rs")).unwrap();
    until(&index, root, "steady", <[Hit]>::is_empty).await;
}

/// One JSON-RPC request through `anvil mcp`, as Claude Code or pi sends it.
async fn mcp(socket: &Path, token: &str, session: &str, mut body: Value) -> Value {
    body["params"]["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                       "io.modelcontextprotocol/clientCapabilities": {} });
    support::mcp_relay(socket, Some(token), session, &body)
        .await
        .unwrap()
}

#[tokio::test]
async fn mcp_tool() {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let base = support::serve(&dir.path().join("anvil.db")).await;
    // Stands in for both CLIs: a session that just waits.
    let (status, _) = support::call(
        &base,
        "SettingsService/UpdateSettings",
        // sh takes the `--session-id <id>` Anvil appends as its arguments and stays running; a bare `cat` would exit.
        json!({ "settings": { "terminals": { "claudeCommand": "sh -c 'exec cat' fake", "piCommand": "sh -c 'exec cat' fake" } } }),
    )
    .await;
    assert_eq!(status, 200);
    let repo = git_repo();
    write(repo.path(), "src/lib.rs", "// one\nfn quux_handler() {}\n");
    let socket = dir.path().join("anvil.sock");
    let token = std::fs::read_to_string(dir.path().join("cli/mcp-token")).unwrap();

    for kind in ["claude", "pi"] {
        let (status, r) = support::call(
            &base,
            "TerminalService/StartTerminal",
            json!({ "kind": kind, "cwd": repo.path(), "prompt": "", "purpose": "" }),
        )
        .await;
        assert_eq!(status, 200, "{r}");
        let session = r["session"]["id"].as_str().unwrap().to_owned();

        let list = mcp(
            &socket,
            &token,
            &session,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .await;
        let tool = list["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("{kind}: {list}"))
            .iter()
            .find(|t| t["name"] == "code_search")
            .unwrap_or_else(|| panic!("{kind}: {list}"))
            .clone();
        assert_eq!(tool["inputSchema"]["required"], json!(["query"]));

        let call = |args: Value| {
            let (socket, token, session) = (socket.clone(), token.clone(), session.clone());
            async move {
                let r = mcp(
                    &socket,
                    &token,
                    &session,
                    json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                            "params": { "name": "code_search", "arguments": args } }),
                )
                .await;
                (
                    r["result"]["isError"] == true,
                    r["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap_or_else(|| panic!("{r}"))
                        .to_owned(),
                )
            }
        };
        // The session's folder by default; a folder inside the repository searches the whole repository.
        assert_eq!(
            call(json!({ "query": "quux_handler" })).await,
            (false, "src/lib.rs:2: fn quux_handler() {}".into())
        );
        assert_eq!(
            call(json!({ "query": "quux_handler", "repository": "src", "limit": 1 })).await,
            (false, "src/lib.rs:2: fn quux_handler() {}".into())
        );
        assert!(
            call(json!({ "query": "absent" }))
                .await
                .1
                .starts_with("none: nothing in ")
        );
        // Never a folder outside a Git repository.
        let outside = tempfile::tempdir().unwrap();
        let (error, text) = call(json!({ "query": "x", "repository": outside.path() })).await;
        assert!(
            error && text.contains("is not inside a Git repository"),
            "{text}"
        );
        assert!(call(json!({ "query": " " })).await.0);
        // The stand-in must outlive the calls: one that exits (a bare `cat` given `--session-id`) makes them race.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let listed = support::stream(&base, "TerminalService/WatchTerminals", json!({}))
            .await
            .recv()
            .await
            .unwrap();
        let this = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == session.as_str())
            .unwrap_or_else(|| panic!("{listed}"))
            .clone();
        assert_eq!(this["running"], true, "the stand-in CLI exited: {this}");
    }
}

#[tokio::test]
async fn an_unreadable_path_is_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let repo = git_repo();
    let root = repo.path();
    write(root, "ok.rs", "fn reachable() {}\n");
    write(root, "locked/inside.rs", "fn reachable_too() {}\n");
    write(root, "secret.rs", "fn reachable() {}\n");
    let mode = |p: &str, m| {
        std::fs::set_permissions(root.join(p), std::fs::Permissions::from_mode(m)).unwrap()
    };
    mode("locked", 0o000);
    mode("secret.rs", 0o000);
    // Root (CI's container) reads a 0o000 file all the same: nothing is unreadable, so there is nothing to test.
    if std::fs::read(root.join("secret.rs")).is_ok() {
        mode("locked", 0o755);
        mode("secret.rs", 0o644);
        eprintln!("skipped: this user reads a 0o000 file (root)");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let (index, _root) = start(data.path()).await;
    let hits = index.search(root, "reachable", 10).await;
    // Readable again, so the temp folder can be removed.
    mode("locked", 0o755);
    mode("secret.rs", 0o644);
    let paths: Vec<_> = hits.unwrap().into_iter().map(|h| h.path).collect();
    assert_eq!(paths, vec!["ok.rs"]);
}

/// An index whose repository is gone (a removed worktree) is removed when Anvil next starts; one whose repository is
/// still there stays.
#[tokio::test]
async fn the_index_of_a_removed_folder_is_deleted_on_the_next_start() {
    let (kept, gone) = (git_repo(), git_repo());
    write(kept.path(), "a.rs", "fn kept() {}\n");
    write(gone.path(), "a.rs", "fn gone() {}\n");
    let data = tempfile::tempdir().unwrap();
    let files = || {
        let mut names: Vec<String> = std::fs::read_dir(data.path().join("code-index"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".db"))
            .collect();
        names.sort();
        names
    };
    {
        let (index, mut root) = start(data.path()).await;
        assert_eq!(
            index.search(kept.path(), "kept", 10).await.unwrap().len(),
            1
        );
        assert_eq!(
            index.search(gone.path(), "gone", 10).await.unwrap().len(),
            1
        );
        root.shutdown().await;
    }
    let before = files();
    assert_eq!(before.len(), 2);
    drop(gone);

    let (index, _root) = start(data.path()).await;
    let after = files();
    assert_eq!(
        after.len(),
        1,
        "the removed folder's index is gone: {after:?}"
    );
    assert!(before.contains(&after[0]));
    assert_eq!(
        index.search(kept.path(), "kept", 10).await.unwrap().len(),
        1,
        "the kept one still answers"
    );
}
