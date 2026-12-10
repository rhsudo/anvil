//! itsaplan (goal "itsaplan integration", group 1): sign in with an API key, link a repository to a project, read
//! projects, issues and docs, and follow change markers. Against a fake itsaplan whose shapes follow itsaplan's
//! `apps/api/src/modules/*/model.ts`; never a real instance.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use support::itsaplan::{Fake, fake, key};
use support::{call, serve, stream};

async fn anvil() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    (dir, base)
}

async fn sign_in_as(base: &str, url: &str) {
    let (status, r) = call(
        base,
        "ItsaplanService/SignIn",
        json!({"url": url, "key": key()}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
}

#[tokio::test]
async fn sign_in_checks_the_key_first_and_sign_out_forgets_it() {
    let Fake { url, .. } = fake().await;
    let (_dir, base) = anvil().await;

    let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
    assert_eq!(
        r["status"].get("signedIn"),
        None,
        "signed out at first: {r}"
    );

    // A wrong key is refused with itsaplan's reason, and nothing is stored.
    let (status, r) = call(
        &base,
        "ItsaplanService/SignIn",
        json!({"url": url, "key": "nope"}),
    )
    .await;
    assert_eq!(status, 401, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("rejected the API key"),
        "{r}"
    );
    let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
    assert_eq!(r["status"].get("signedIn"), None, "{r}");

    // A URL with no itsaplan behind it is refused too.
    let (status, r) = call(
        &base,
        "ItsaplanService/SignIn",
        json!({"url": "http://127.0.0.1:9", "key": key()}),
    )
    .await;
    assert_eq!(status, 503, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("Could not reach itsaplan"),
        "{r}"
    );

    // The right key: stored, and the status names who it belongs to.
    let (status, r) = call(
        &base,
        "ItsaplanService/SignIn",
        json!({"url": format!("{url}/"), "key": key()}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["status"]["userName"], "Rae Holt");
    let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
    assert_eq!(r["status"]["signedIn"], true);
    assert_eq!(r["status"]["userName"], "Rae Holt");
    assert_eq!(r["status"]["url"], url, "stored without the trailing slash");

    // Sign out forgets the key: reads are refused again.
    let (status, _) = call(&base, "ItsaplanService/SignOut", json!({})).await;
    assert_eq!(status, 200);
    let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
    assert_eq!(r["status"].get("signedIn"), None, "{r}");
    assert_eq!(
        r["status"]["url"], url,
        "the URL is kept to sign in again: {r}"
    );
    let (status, _) = call(&base, "ItsaplanService/ListProjects", json!({})).await;
    assert_eq!(status, 400);
    // A watch is refused, not left to end quietly: the page stops asking.
    let mut rx = stream(
        &base,
        "ItsaplanService/WatchItsaplan",
        json!({"scopes": ["board:3"]}),
    )
    .await;
    let m = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m["error"]["code"], "failed_precondition", "{m}");
}

/// Every itsaplan RPC's answer, as JSON text, with the reader signed in and a repository linked.
async fn every_answer(base: &str, repo: &str) -> Vec<String> {
    let mut out = vec![];
    for (method, body) in [
        ("GetStatus", json!({})),
        ("ListProjects", json!({})),
        ("GetProject", json!({"key": "core.ANV"})),
        ("GetItsaplanIssue", json!({"id": 12})),
        ("GetDocument", json!({"project": "core.ANV", "id": 5})),
        ("SuggestLink", json!({"path": repo})),
        (
            "LinkRepository",
            json!({"path": repo, "project": "core.ANV"}),
        ),
        ("ListLinks", json!({})),
        ("UnlinkRepository", json!({"path": repo})),
        ("SignIn", json!({"url": "http://127.0.0.1:9", "key": key()})),
    ] {
        let (_, r) = call(base, &format!("ItsaplanService/{method}"), body).await;
        out.push(format!("{method}: {r}"));
    }
    out
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository whose origin is `origin`, added on Local: its path as Anvil keeps it.
async fn added_repo(base: &str, dir: &Path, name: &str, origin: &str) -> String {
    let r: PathBuf = dir.join(name);
    std::fs::create_dir(&r).unwrap();
    git(&r, &["init", "-q"]);
    git(&r, &["remote", "add", "origin", origin]);
    std::fs::write(r.join("a.txt"), "a\n").unwrap();
    git(&r, &["add", "."]);
    git(
        &r,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "commit",
            "-qm",
            "base",
        ],
    );
    let (status, v) = call(
        base,
        "LocalService/AddRepo",
        json!({"path": r.display().to_string()}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    v["path"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_key_never_leaves() {
    let Fake { url, .. } = fake().await;
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    // The real binary, so its output can be read: everything it prints goes to these pipes.
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .env("ANVIL_DB", dir.path().join("anvil.db"))
        .env("ANVIL_ADDR", &addr)
        .env("ANVIL_SESSION_TOOLS", "off")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let base = format!("http://{addr}");
    for _ in 0..200 {
        if reqwest::get(format!("{base}/api/health")).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // A session's agent dumps its whole environment.
    let (status, r) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({"settings": {"terminals": {"claudeCommand": "sh -c 'env > env.txt; exec cat' fake"}}}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    sign_in_as(&base, &url).await;
    let repo = added_repo(
        &base,
        dir.path(),
        "repo",
        "https://git.example.test/rh/anvil.git",
    )
    .await;
    let answers = every_answer(&base, &repo).await;
    let (status, r) = call(
        &base,
        "TerminalService/StartTerminal",
        json!({"kind": "claude", "cwd": repo, "prompt": "hello", "purpose": "repo"}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let env_file = Path::new(&repo).join("env.txt");
    let mut env = String::new();
    for _ in 0..200 {
        env = std::fs::read_to_string(&env_file).unwrap_or_default();
        if env.contains("ANVIL_SESSION=") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(env.contains("ANVIL_SESSION="), "the session started: {env}");

    child.start_kill().unwrap();
    let out = child.wait_with_output().await.unwrap();
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let k = key();
    for a in &answers {
        assert!(!a.contains(&k), "an answer holds the key: {a}");
    }
    assert!(!printed.contains(&k), "the output holds the key: {printed}");
    assert!(!env.contains(&k), "the session's environment holds the key");
}

#[tokio::test]
async fn link_suggests_the_project_whose_repository_is_the_origin() {
    let Fake { url, .. } = fake().await;
    let (dir, base) = anvil().await;
    sign_in_as(&base, &url).await;
    let anvil = added_repo(
        &base,
        dir.path(),
        "anvil",
        "git@git.example.test:rh/anvil.git",
    )
    .await;
    let other = added_repo(
        &base,
        dir.path(),
        "other",
        "https://git.example.test/rh/other.git",
    )
    .await;

    // The origin matches ANV's connected repository: it comes first, marked matched.
    let (_, r) = call(&base, "ItsaplanService/SuggestLink", json!({"path": anvil})).await;
    assert_eq!(r["matched"], true, "{r}");
    assert_eq!(r["projects"][0]["key"], "ANV");
    assert_eq!(r["projects"].as_array().unwrap().len(), 2);
    // No match: every project, none marked.
    let (_, r) = call(&base, "ItsaplanService/SuggestLink", json!({"path": other})).await;
    assert_eq!(r.get("matched"), None, "{r}");
    assert_eq!(r["projects"].as_array().unwrap().len(), 2);

    let before = call(&base, "IssueService/ListIssues", json!({})).await;
    let (status, r) = call(
        &base,
        "ItsaplanService/LinkRepository",
        json!({"path": anvil, "project": "core.ANV"}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["link"]["project"]["name"], "Anvil");
    let (_, r) = call(&base, "ItsaplanService/ListLinks", json!({})).await;
    assert_eq!(r["links"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["links"][0]["path"], anvil);
    assert_eq!(r["links"][0]["project"]["key"], "ANV");
    assert_eq!(r["links"][0]["project"]["ref"], "core.ANV");
    // The unlinked repository and the issues are as they were.
    assert_eq!(
        call(&base, "IssueService/ListIssues", json!({})).await,
        before
    );
    // A folder that isn't on Local, and a project the key can't see, are refused.
    let (status, _) = call(
        &base,
        "ItsaplanService/LinkRepository",
        json!({"path": "/nowhere", "project": "core.ANV"}),
    )
    .await;
    assert_eq!(status, 400);
    let (status, _) = call(
        &base,
        "ItsaplanService/LinkRepository",
        json!({"path": other, "project": "core.NOPE"}),
    )
    .await;
    assert_eq!(status, 400);

    let (status, _) = call(
        &base,
        "ItsaplanService/UnlinkRepository",
        json!({"path": anvil}),
    )
    .await;
    assert_eq!(status, 200);
    let (_, r) = call(&base, "ItsaplanService/ListLinks", json!({})).await;
    assert_eq!(r.get("links"), None, "{r}");

    // Removing a repository removes its link.
    call(
        &base,
        "ItsaplanService/LinkRepository",
        json!({"path": anvil, "project": "core.ANV"}),
    )
    .await;
    call(&base, "LocalService/RemoveRepo", json!({"path": anvil})).await;
    let (_, r) = call(&base, "ItsaplanService/ListLinks", json!({})).await;
    assert_eq!(r.get("links"), None, "{r}");
}

#[tokio::test]
async fn read_projects_issues_and_docs() {
    let Fake { url, .. } = fake().await;
    let (_dir, base) = anvil().await;
    sign_in_as(&base, &url).await;

    let (_, r) = call(&base, "ItsaplanService/ListProjects", json!({})).await;
    assert_eq!(r["projects"][0]["key"], "ANV");
    assert_eq!(r["projects"][1]["name"], "Operations");

    let (status, p) = call(
        &base,
        "ItsaplanService/GetProject",
        json!({"key": "core.ANV"}),
    )
    .await;
    assert_eq!(status, 200, "{p}");
    let columns: Vec<&str> = p["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(columns, ["Backlog", "In progress", "Done"]);
    assert_eq!(p["columns"][1]["stateType"], "started");
    assert_eq!(p["issues"][0]["identifier"], "ANV-12");
    assert_eq!(p["issues"][0]["columnId"], "11");
    assert_eq!(p["issues"][0]["assignee"], "Rae Holt");
    assert_eq!(p["issues"][1].get("assignee"), None, "nobody assigned");
    assert_eq!(p["initiatives"][0]["name"], "Workflow into Anvil");
    assert_eq!(p["cycles"][0]["name"], "Week 50");
    assert_eq!(p["documents"][0]["title"], "Release notes");

    let (status, i) = call(&base, "ItsaplanService/GetItsaplanIssue", json!({"id": 12})).await;
    assert_eq!(status, 200, "{i}");
    assert_eq!(i["issue"]["identifier"], "ANV-12");
    assert_eq!(i["issue"]["title"], "Sign in with an API key");
    assert!(
        i["descriptionHtml"]
            .as_str()
            .unwrap()
            .contains("<strong>x-api-key</strong>"),
        "{i}"
    );
    assert_eq!(i["column"], "In progress");
    assert_eq!(i["issue"]["assignee"], "Rae Holt");
    assert_eq!(i["project"]["ref"], "core.ANV");
    assert_eq!(i["subtasks"][0]["identifier"], "ANV-14");
    assert_eq!(i["checklists"][0]["title"], "Done when");
    assert_eq!(i["checklists"][0]["items"][0]["done"], true);
    assert_eq!(
        i["checklists"][0]["items"][1]["content"],
        "Key never logged"
    );
    assert_eq!(i["documents"][0]["title"], "Release notes");
    assert_eq!(i["feed"][0]["kind"], "comment");
    assert!(
        i["feed"][0]["html"]
            .as_str()
            .unwrap()
            .contains("<em>right</em>"),
        "{i}"
    );
    assert_eq!(i["feed"][1]["kind"], "change");
    assert_eq!(i["feed"][1]["text"], "moved to In progress");
    assert_eq!(i["feed"][1]["author"], "Rae Holt");

    let (status, d) = call(
        &base,
        "ItsaplanService/GetDocument",
        json!({"project": "core.ANV", "id": 5}),
    )
    .await;
    assert_eq!(status, 200, "{d}");
    assert_eq!(d["title"], "Release notes");
    assert!(
        d["html"]
            .as_str()
            .unwrap()
            .contains("<strong>sign-in</strong>"),
        "{d}"
    );
    assert_eq!(d["version"], "4");

    // A project itsaplan doesn't know: its own words come back.
    let (status, r) = call(
        &base,
        "ItsaplanService/GetProject",
        json!({"key": "core.NOPE"}),
    )
    .await;
    assert_eq!(status, 404);
    assert!(
        r["message"].as_str().unwrap().contains("Project not found"),
        "{r}"
    );
}

#[tokio::test]
async fn markers_say_which_scope_changed() {
    let Fake { url, revs, .. } = fake().await;
    let (_dir, base) = anvil().await;
    sign_in_as(&base, &url).await;
    let mut rx = stream(
        &base,
        "ItsaplanService/WatchItsaplan",
        json!({"scopes": ["board:3", "issue:12"]}),
    )
    .await;
    // The first poll records where the markers stand; then the board moves.
    tokio::time::sleep(Duration::from_millis(500)).await;
    revs.lock().unwrap().insert("board:3".into(), "2".into());
    let m = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("a change within a few polls")
        .unwrap();
    assert_eq!(m["changed"], json!(["board:3"]), "{m}");

    // Too many scopes are refused.
    let scopes: Vec<String> = (0..21).map(|i| format!("issue:{i}")).collect();
    let mut rx = stream(
        &base,
        "ItsaplanService/WatchItsaplan",
        json!({"scopes": scopes}),
    )
    .await;
    let m = rx.recv().await.unwrap();
    assert!(m.get("error").is_some(), "{m}");
}

#[tokio::test]
async fn comment_and_move() {
    let Fake { url, writes, .. } = fake().await;
    let (_dir, base) = anvil().await;
    sign_in_as(&base, &url).await;

    // The issue says where it can move: its project's columns, in board order.
    let (_, r) = call(&base, "ItsaplanService/GetItsaplanIssue", json!({"id": 12})).await;
    let names: Vec<&str> = r["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Backlog", "In progress", "Done"], "{r}");

    // A comment and a move are made in itsaplan.
    let (status, r) = call(
        &base,
        "ItsaplanService/CommentItsaplanIssue",
        json!({"id": 12, "body": "Shipped in **#112**."}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (status, r) = call(
        &base,
        "ItsaplanService/MoveItsaplanIssue",
        json!({"id": 12, "columnId": 12}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(
        *writes.lock().unwrap(),
        [
            (
                "POST /issues/12/comments".to_owned(),
                json!({"body": "Shipped in **#112**."})
            ),
            ("PATCH /issues/12".to_owned(), json!({"columnId": 12})),
        ]
    );

    // itsaplan's refusal comes back in its words, and an empty comment never leaves.
    let (status, r) = call(
        &base,
        "ItsaplanService/MoveItsaplanIssue",
        json!({"id": 12, "columnId": 99}),
    )
    .await;
    assert_eq!(status, 400, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("Column is not in this project"),
        "{r}"
    );
    let (status, _) = call(
        &base,
        "ItsaplanService/CommentItsaplanIssue",
        json!({"id": 12, "body": "  "}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(writes.lock().unwrap().len(), 2, "nothing more was written");
}

/// One `tools/call` through the relay an agent CLI runs: the tool's text and whether it is an error.
async fn tool(dir: &Path, session: &str, args: serde_json::Value) -> (String, bool) {
    let token = std::fs::read_to_string(dir.join("cli/mcp-token")).unwrap();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "propose_itsaplan", "arguments": args,
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } });
    let r = support::mcp_relay(&dir.join("anvil.sock"), Some(&token), session, &body)
        .await
        .unwrap();
    let text = r["result"]["content"][0]["text"]
        .as_str()
        .or(r["error"]["message"].as_str())
        .unwrap_or_default()
        .to_owned();
    (text, r["result"]["isError"] == true)
}

/// Signed in, and an ordinary Claude Code session (a fake CLI that writes its environment to env.txt) in a new
/// folder: the session's id and the folder.
async fn agent_session(base: &str, url: &str) -> (String, tempfile::TempDir) {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    sign_in_as(base, url).await;
    let (status, _) = call(
        base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": "sh -c 'env > env.txt; exec cat' fake" } } }),
    )
    .await;
    assert_eq!(status, 200);
    let work = tempfile::tempdir().unwrap();
    let (status, r) = call(
        base,
        "TerminalService/StartTerminal",
        json!({ "kind": "claude", "cwd": work.path(), "purpose": "" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    (r["session"]["id"].as_str().unwrap().to_owned(), work)
}

/// The itsaplan write waiting in `session`, once it is there.
async fn waiting(base: &str, session: &str) -> serde_json::Value {
    let mut rx = stream(base, "IssueService/WatchProposals", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            let hit = m["proposals"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["sessionId"] == session);
            if let Some(p) = hit {
                return p.clone();
            }
        }
        panic!("the proposals stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("no proposal came")
}

#[tokio::test]
async fn an_agent_asks_first() {
    let Fake { url, writes, .. } = fake().await;
    let (dir, base) = anvil().await;
    let (session, work) = agent_session(&base, &url).await;

    // A write itsaplan would refuse is the agent's to fix: nothing reaches the reader.
    let (said, error) = tool(
        dir.path(),
        &session,
        json!({ "action": "move", "issue": "ANV-12", "column": "Shipped" }),
    )
    .await;
    assert!(error && said.contains("no column \"Shipped\""), "{said}");

    // A project named by its bare key is the one project with that key, written down by its ref.
    let (d, s) = (dir.path().to_owned(), session.clone());
    let asked = tokio::spawn(async move {
        tool(
            &d,
            &s,
            json!({ "action": "create", "project": "ANV", "title": "Cards flicker" }),
        )
        .await
    });
    let p = waiting(&base, &session).await;
    assert_eq!(p["title"], "Create an issue in core.ANV", "{p}");
    call(
        &base,
        "ItsaplanService/DecideItsaplanProposal",
        json!({ "sessionId": session, "decision": "DECISION_DENY", "feedback": "Not now." }),
    )
    .await;
    asked.await.unwrap();

    // Denied: nothing is written, and the agent hears the reader's feedback.
    let (d, s) = (dir.path().to_owned(), session.clone());
    let asked = tokio::spawn(async move {
        tool(
            &d,
            &s,
            json!({ "action": "comment", "issue": "ANV-12", "body": "Shipped in #112." }),
        )
        .await
    });
    let p = waiting(&base, &session).await;
    assert_eq!(
        (&p["kind"], &p["title"]),
        (&json!("itsaplan"), &json!("Comment on ANV-12")),
        "{p}"
    );
    let (status, r) = call(
        &base,
        "ItsaplanService/DecideItsaplanProposal",
        json!({ "sessionId": session, "decision": "DECISION_DENY", "feedback": "Wait for the release." }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (said, _) = asked.await.unwrap();
    assert!(
        said.starts_with("denied") && said.contains("Wait for the release."),
        "{said}"
    );
    assert!(
        writes.lock().unwrap().is_empty(),
        "a denied write is never made"
    );

    // Approved: Anvil makes it once, and the agent hears what was made.
    let (d, s) = (dir.path().to_owned(), session.clone());
    let asked = tokio::spawn(async move {
        tool(
            &d,
            &s,
            json!({ "action": "move", "issue": "ANV-12", "column": "done" }),
        )
        .await
    });
    let p = waiting(&base, &session).await;
    assert_eq!(p["title"], "Move ANV-12 to Done", "{p}");
    let decide = json!({ "sessionId": session, "decision": "DECISION_APPROVE" });
    let (status, r) = call(
        &base,
        "ItsaplanService/DecideItsaplanProposal",
        decide.clone(),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (said, _) = asked.await.unwrap();
    assert_eq!(said, "approved: Moved ANV-12 to Done.");
    let (status, _) = call(&base, "ItsaplanService/DecideItsaplanProposal", decide).await;
    assert_ne!(status, 200, "nothing waits any more");
    assert_eq!(
        *writes.lock().unwrap(),
        [("PATCH /issues/12".to_owned(), json!({ "columnId": 12 }))]
    );

    // The agent's session never had the key.
    let env = std::fs::read_to_string(work.path().join("env.txt")).unwrap();
    assert!(!env.contains(&key()), "the key reached the session");
}

#[tokio::test]
async fn assigned_issues_in_linked_projects() {
    let Fake { url, .. } = fake().await;
    let (dir, base) = anvil().await;
    // Signed out: none, not a refusal (the board asks whatever the sign-in).
    let (status, r) = call(&base, "ItsaplanService/ListAssigned", json!({})).await;
    assert_eq!((status, r.get("issues")), (200, None), "{r}");
    sign_in_as(&base, &url).await;
    let (_, r) = call(&base, "ItsaplanService/ListAssigned", json!({})).await;
    assert_eq!(r.get("issues"), None, "no linked project, no cards: {r}");

    let path = added_repo(
        &base,
        dir.path(),
        "anvil",
        "https://git.example.test/rh/anvil.git",
    )
    .await;
    let (status, r) = call(
        &base,
        "ItsaplanService/LinkRepository",
        json!({"path": path, "project": "core.ANV"}),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (_, r) = call(&base, "ItsaplanService/ListAssigned", json!({})).await;
    assert_eq!(
        r["issues"],
        json!([{"issue": {"id": "12", "identifier": "ANV-12", "title": "Sign in with an API key", "columnId": "11",
                          "assignee": "Rae Holt"},
                "project": "core.ANV", "column": "In progress", "stateType": "started", "path": path}]),
        "only the reader's own: {r}"
    );
}

#[tokio::test]
async fn an_approved_write_is_made_once_even_if_its_note_fails() {
    let Fake { url, writes, .. } = fake().await;
    let (dir, base) = anvil().await;
    let (session, _work) = agent_session(&base, &url).await;
    // The history note can't be written (its table is gone); the write itself must still be made only once.
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path().join("anvil.db").display()
    ))
    .await
    .unwrap();
    sqlx::query("ALTER TABLE itsaplan_issues RENAME TO gone")
        .execute(&pool)
        .await
        .unwrap();

    let (d, s) = (dir.path().to_owned(), session.clone());
    let asked = tokio::spawn(async move {
        tool(
            &d,
            &s,
            json!({ "action": "comment", "issue": "ANV-12", "body": "Once." }),
        )
        .await
    });
    waiting(&base, &session).await;
    let decide = json!({ "sessionId": session, "decision": "DECISION_APPROVE" });
    let (status, r) = call(
        &base,
        "ItsaplanService/DecideItsaplanProposal",
        decide.clone(),
    )
    .await;
    assert_eq!(status, 200, "the write was made: {r}");
    assert_eq!(asked.await.unwrap().0, "approved: Commented on ANV-12.");
    let (status, _) = call(&base, "ItsaplanService/DecideItsaplanProposal", decide).await;
    assert_ne!(status, 200, "nothing waits any more");
    assert_eq!(writes.lock().unwrap().len(), 1, "written once");
}
