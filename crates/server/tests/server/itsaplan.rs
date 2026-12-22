//! itsaplan (goal "itsaplan integration", group 1): sign in with an API key, link a repository to a project, read
//! projects, issues and docs, and follow change markers. Against a fake itsaplan whose shapes follow itsaplan's
//! `apps/api/src/modules/*/model.ts`; never a real instance.

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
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

#[tokio::test]
async fn sign_in_with_the_web_address() {
    let Fake { url, web, .. } = fake().await;
    let (_dir, base) = anvil().await;

    // `/me` at the web address redirects to `/login`: not itsaplan, so `/api` is tried and stored.
    for given in [web.clone(), format!("{web}/"), format!("{url}/")] {
        let (status, r) = call(
            &base,
            "ItsaplanService/SignIn",
            json!({"url": given, "key": key()}),
        )
        .await;
        assert_eq!(status, 200, "{given}: {r}");
        let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
        assert_eq!(r["status"]["signedIn"], true, "{given}: {r}");
        assert_eq!(r["status"]["url"], url, "{given}: {r}");
    }
}

#[tokio::test]
async fn sign_in_fails_where_neither_base_is_itsaplan_and_a_wrong_key_is_still_the_key() {
    let Fake { url, web, .. } = fake().await;
    let (_dir, base) = anvil().await;

    // Pages at both `{given}/me` and `{given}/api/me`: the URL is wrong, and nothing is stored.
    let (status, r) = call(
        &base,
        "ItsaplanService/SignIn",
        json!({"url": format!("{web}/pages/x"), "key": key()}),
    )
    .await;
    assert_ne!(status, 200, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("did not answer as itsaplan does. Check the URL."),
        "{r}"
    );
    let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
    assert_eq!(r["status"].get("signedIn"), None, "{r}");
    assert_eq!(r["status"].get("url"), None, "no URL stored: {r}");

    // A wrong key is reported as the key, at the web address (via the fallback) and at `/api` itself.
    for given in [web.clone(), url] {
        let (status, r) = call(
            &base,
            "ItsaplanService/SignIn",
            json!({"url": given, "key": "nope"}),
        )
        .await;
        assert_eq!(status, 401, "{given}: {r}");
        assert!(
            r["message"]
                .as_str()
                .unwrap()
                .contains("rejected the API key"),
            "{given}: {r}"
        );
    }
    let (_, r) = call(&base, "ItsaplanService/GetStatus", json!({})).await;
    assert_eq!(r["status"].get("url"), None, "{r}");

    // itsaplan refusing at `/api` is its answer, not a wrong URL: the reader gets its words.
    let (status, r) = call(
        &base,
        "ItsaplanService/SignIn",
        json!({"url": web, "key": "denied"}),
    )
    .await;
    assert_ne!(status, 200, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("itsaplan denied access: Account suspended"),
        "{r}"
    );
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
    assert_eq!(columns, ["Backlog", "In progress", "Done", "Canceled"]);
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
    assert_eq!(names, ["Backlog", "In progress", "Done", "Canceled"], "{r}");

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
async fn a_bulk_write_sets_an_initiative_on_several_issues_once_approved() {
    let Fake { url, writes, .. } = fake().await;
    let (dir, base) = anvil().await;
    let (session, _work) = agent_session(&base, &url).await;

    // Checked first: an unknown key, or nothing to set, is the agent's to fix; nothing reaches the reader.
    for (args, says) in [
        (
            json!({ "action": "bulk", "issues": ["ANV-12", "ANV-99"], "initiative": "Batch 1" }),
            "No issue ANV-99",
        ),
        (
            json!({ "action": "bulk", "issues": ["ANV-12", "OPS-1"], "initiative": "Batch 1" }),
            "one project at a time",
        ),
        (
            json!({ "action": "bulk", "issues": ["ANV-12"] }),
            "an initiative or a priority",
        ),
        (
            json!({ "action": "bulk", "issues": ["ANV-12"], "priority": "soon" }),
            "No priority",
        ),
    ] {
        let (said, error) = tool(dir.path(), &session, args).await;
        assert!(error && said.contains(says), "{said}");
    }

    // One request for both issues; the panel lists them and says the initiative is new.
    let (d, s) = (dir.path().to_owned(), session.clone());
    let asked = tokio::spawn(async move {
        tool(
            &d,
            &s,
            json!({ "action": "bulk", "issues": ["ANV-12", "anv-13", "ANV-12"], "initiative": "1 · Sessions in bounds", "priority": "High" }),
        )
        .await
    });
    let p = waiting(&base, &session).await;
    assert_eq!(
        p["title"],
        "Set initiative 1 · Sessions in bounds (new) and priority high on 2 issues in core.ANV",
        "{p}"
    );
    let body = p["body"].as_str().unwrap();
    assert!(
        body.contains("**ANV-12** Sign in with an API key")
            && body.contains("**ANV-13** Read the board"),
        "{body}"
    );
    assert!(
        writes.lock().unwrap().is_empty(),
        "nothing is made before the reader decides"
    );

    let (status, r) = call(
        &base,
        "ItsaplanService/DecideItsaplanProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (said, _) = asked.await.unwrap();
    assert_eq!(
        said,
        "approved: Set initiative 1 · Sessions in bounds and priority high on 2 of 2 issues in core.ANV."
    );
    assert_eq!(
        *writes.lock().unwrap(),
        [
            (
                "POST /projects/core.ANV/initiatives".to_owned(),
                json!({ "title": "1 · Sessions in bounds" })
            ),
            (
                "PATCH /projects/core.ANV/issues/bulk".to_owned(),
                json!({ "keys": ["ANV-12", "ANV-13"], "patch": { "initiativeId": 20, "priority": "high" } })
            ),
        ]
    );

    // An initiative the project has is used, not made again.
    let (d, s) = (dir.path().to_owned(), session.clone());
    let asked = tokio::spawn(async move {
        tool(
            &d,
            &s,
            json!({ "action": "bulk", "issues": ["ANV-13"], "initiative": "workflow into anvil" }),
        )
        .await
    });
    let p = waiting(&base, &session).await;
    assert_eq!(
        p["title"], "Set initiative Workflow into Anvil on 1 issue in core.ANV",
        "{p}"
    );
    call(
        &base,
        "ItsaplanService/DecideItsaplanProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE" }),
    )
    .await;
    asked.await.unwrap();
    assert_eq!(
        writes.lock().unwrap().last().unwrap(),
        &(
            "PATCH /projects/core.ANV/issues/bulk".to_owned(),
            json!({ "keys": ["ANV-13"], "patch": { "initiativeId": 7 } })
        )
    );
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

/// Mirror writes queued for `goal`, as a goal's change queues them.
async fn queue(a: &support::goals::Anvil, goal: &str, writes: &[(&str, serde_json::Value)]) {
    let pool = a.pool().await;
    let mut tx = anvil_server::begin(&pool).await.unwrap();
    for (kind, payload) in writes {
        anvil_server::itsaplan::mirror::enqueue(&mut tx, goal, kind, payload.clone())
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

/// The issue's writes still waiting, and the first one's reason.
async fn issue_waiting(a: &support::goals::Anvil, issue: &str) -> (i64, Option<String>) {
    sqlx::query_as(
        "SELECT COUNT(*), MIN(error) FROM itsaplan_outbox WHERE issue_id = ? AND sent_ms IS NULL",
    )
    .bind(issue)
    .fetch_one(&a.pool().await)
    .await
    .unwrap()
}

/// How long the goal's first waiting write waits before it is tried again, in seconds.
async fn retry_in(a: &support::goals::Anvil, goal: &str) -> i64 {
    let next: i64 = sqlx::query_scalar(
        "SELECT next_ms FROM itsaplan_outbox WHERE goal_id = ? AND sent_ms IS NULL ORDER BY id LIMIT 1",
    )
    .bind(goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    (next - now + 500) / 1000
}

#[tokio::test]
async fn outbox_waits_while_itsaplan_is_down_and_sends_in_order_after() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _, issue) = support::goals::tracked_goal(&a, &itsaplan).await;
    queue(
        &a,
        &goal,
        &[
            ("move_started", json!({})),
            ("doc", json!({ "title": "Goal: sign in", "base": "# Plan" })),
        ],
    )
    .await;
    // A write of no goal's: its issue closed.
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": issue, "state": "closed", "evidenceKind": "note", "evidence": "Fixed." }),
    )
    .await;

    // Down: nothing is made, the goal page says how many wait and why, and the first waits 5 s before a retry.
    *itsaplan.down.lock().unwrap() = Some((503, None));
    assert_eq!(a.outbox.check().await.unwrap(), 0);
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(g["itsaplan"]["waiting"], 2, "{g}");
    assert!(
        g["itsaplan"]["error"]
            .as_str()
            .unwrap()
            .contains("down for maintenance"),
        "{g}"
    );
    assert!((4..=6).contains(&retry_in(&a, &goal).await));
    let (n, why) = issue_waiting(&a, &issue).await;
    assert_eq!(n, 1);
    assert!(why.unwrap().contains("down for maintenance"));
    // Rate-limited: it waits as long as itsaplan asked.
    *itsaplan.down.lock().unwrap() = Some((429, Some(120)));
    a.outbox.check().await.unwrap();
    assert!((118..=121).contains(&retry_in(&a, &goal).await));
    assert!(support::goals::wrote(&itsaplan).is_empty());

    // Back: the writes go in the order they were queued, and none waits.
    *itsaplan.down.lock().unwrap() = None;
    a.outbox.check().await.unwrap();
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [
            r#"PATCH /issues/12 {"columnId":11}"#,
            r##"POST /projects/core.ANV/documents {"content":"# Plan","title":"Goal: sign in"}"##,
            r#"POST /projects/core.ANV/documents/50/issues {"issueId":12}"#,
            r#"PATCH /issues/12 {"columnId":12}"#,
        ]
    );
    assert_eq!(issue_waiting(&a, &issue).await.0, 0);
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        (&g["itsaplan"]["waiting"], &g["itsaplan"]["docId"]),
        (&json!(null), &json!("50")),
        "{g}"
    );
}

/// A goal from ANV-12 set up and closed: its plan approved, its groups stored. The goal and its Anvil issue.
async fn mirrored_goal(a: &support::goals::Anvil, itsaplan: &Fake) -> (String, String) {
    let (goal, session, issue) = support::goals::tracked_goal(a, itsaplan).await;
    support::goals::through_plan(a, &session, "DECISION_APPROVE").await;
    // Approved, the work session stays to build group 1: set aside so the tests' groups start their own.
    support::goals::set_aside(a, &session).await;
    (goal, issue)
}

#[tokio::test]
async fn plan_approved_is_mirrored() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    assert!(
        support::goals::wrote(&itsaplan).is_empty(),
        "queued, not sent, while the plan is approved"
    );

    a.outbox.check().await.unwrap();
    let wrote = support::goals::wrote(&itsaplan);
    let paths: Vec<&str> = wrote
        .iter()
        .map(|w| w.split(" {").next().unwrap())
        .collect();
    assert_eq!(
        paths,
        [
            "POST /projects/core.ANV/documents",
            "POST /projects/core.ANV/documents/50/issues",
            "PATCH /issues/12",
            "POST /projects/core.ANV/issues",
            "POST /issues/40/checklists",
            "POST /checklists/100/items/batch",
            "POST /projects/core.ANV/issues",
            "POST /issues/41/checklists",
            "POST /checklists/101/items/batch",
        ],
        "{wrote:#?}"
    );
    // The doc: the goal's title, the accepted facts as the reader edited them, then the plan.
    let (_, doc) = itsaplan.writes.lock().unwrap()[0].clone();
    assert_eq!(doc["title"], "Goal: Sign in with an API key", "{doc}");
    let text = doc["content"].as_str().unwrap();
    assert!(
        text.starts_with(
            "## Facts\n\n- The Changes tab scrolls smoothly.\n- The reader sees a progress bar.\n\n# Plan: faster reviews"
        ),
        "{text}"
    );
    assert!(wrote[1].ends_with(r#"{"issueId":12}"#));
    assert!(wrote[2].ends_with(r#"{"columnId":11}"#), "to In progress");
    // A subtask of ANV-12 per group, in the backlog, each with its steps as a checklist.
    assert!(
        wrote[3].contains(r#""columnId":10"#)
            && wrote[3].contains(r#""parentId":12"#)
            && wrote[3].contains(r#""title":"1: Virtual list""#),
        "{}",
        wrote[3]
    );
    assert!(wrote[4].ends_with(r#"{"title":"Steps"}"#));
    assert!(
        wrote[5].ends_with(r#"{"items":[{"content":"1.1 Render only visible rows"}]}"#),
        "{}",
        wrote[5]
    );
    assert!(wrote[6].contains(r#""title":"2: Progress""#));
    assert!(wrote[8].ends_with(r#"{"items":[{"content":"2.1 Show a progress bar"}]}"#));

    // Sent once: a second pass makes nothing new.
    a.outbox.check().await.unwrap();
    assert_eq!(support::goals::wrote(&itsaplan).len(), 9);
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        (
            &g["itsaplan"]["key"],
            &g["itsaplan"]["docId"],
            &g["itsaplan"]["projectRef"]
        ),
        (&json!("ANV-12"), &json!("50"), &json!("core.ANV")),
        "{g}"
    );
}

#[tokio::test]
async fn a_correction_keeps_a_teammates_edit() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();

    // A correction updates the published doc, at the version Anvil made.
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "Use a spinner after all.", "replaces": "Show a progress bar" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    let doc = itsaplan.doc.lock().unwrap().clone();
    assert_eq!(doc["version"], 2, "{doc}");
    assert!(
        doc["content"]
            .as_str()
            .unwrap()
            .ends_with("## Corrections\n\n- Use a spinner after all. (was: Show a progress bar)\n"),
        "{doc}"
    );

    // A teammate edits the doc: the next correction leaves their edit as it is, and the goal page says so.
    *itsaplan.doc.lock().unwrap() = json!({ "version": 3, "content": "Edited by Sam." });
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "Keep the spinner small.", "replaces": "" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    assert_eq!(
        *itsaplan.doc.lock().unwrap(),
        json!({ "version": 3, "content": "Edited by Sam." })
    );
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        (&g["itsaplan"]["conflict"], &g["itsaplan"]["waiting"]),
        (&json!(true), &json!(null)),
        "not retried: {g}"
    );
    // Later corrections don't try again either.
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "Round its corners.", "replaces": "" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    assert_eq!(itsaplan.doc.lock().unwrap()["content"], "Edited by Sam.");
}

#[tokio::test]
async fn changed_in_itsaplan() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        g["itsaplan"]["changed"],
        json!(null),
        "Anvil's own writes aren't reported: {g}"
    );

    // A teammate edits the description and moves the issue to Done.
    {
        let mut issue = itsaplan.issue.lock().unwrap();
        issue["description"] = json!("Use **x-api-key**, and nothing else.");
        issue["columnId"] = json!(12);
    }
    itsaplan
        .revs
        .lock()
        .unwrap()
        .insert("issue:12".into(), "2".into());
    a.outbox.check().await.unwrap();
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        g["itsaplan"]["changed"],
        json!(["Description edited", "Closed (Done)"]),
        "{g}"
    );
    // Reported only: the goal and its groups are as they were.
    assert_eq!(g["goal"]["progress"], "ready");
    assert!(
        g["groups"]
            .as_array()
            .unwrap()
            .iter()
            .all(|gr| gr["state"] == "not_started"),
        "{g}"
    );
    // Nothing new: nothing more reported.
    a.outbox.check().await.unwrap();
    let again = support::goals::get_goal(&a, &goal).await;
    assert_eq!(again["itsaplan"]["changed"], g["itsaplan"]["changed"]);
}

#[tokio::test]
async fn a_goal_in_setup_is_not_watched() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    // A correction during setup makes the goal's mirror; the goal isn't running yet.
    let (goal, _, _) = support::goals::tracked_goal(&a, &itsaplan).await;
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "Keep it small.", "replaces": "" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    itsaplan.issue.lock().unwrap()["description"] = json!("Edited.");
    itsaplan
        .revs
        .lock()
        .unwrap()
        .insert("issue:12".into(), "2".into());
    a.outbox.check().await.unwrap();
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(g["goal"]["progress"], "setup");
    assert_eq!(g["itsaplan"]["changed"], json!(null), "{g}");
}

#[tokio::test]
async fn an_archived_correction_leaves_the_doc() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.ok(
        "GoalService/AddCorrection",
        json!({ "id": goal, "text": "Use a spinner after all.", "replaces": "" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    assert!(
        itsaplan.doc.lock().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("Use a spinner after all.")
    );
    let correction: String =
        sqlx::query_scalar("SELECT id FROM issues WHERE type = 'correction' AND goal_id = ?")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    a.ok("IssueService/ArchiveIssue", json!({ "id": correction }))
        .await;
    a.outbox.check().await.unwrap();
    let doc = itsaplan.doc.lock().unwrap().clone();
    assert_eq!(doc["version"], 3, "{doc}");
    assert!(
        !doc["content"].as_str().unwrap().contains("Corrections"),
        "{doc}"
    );
}

#[tokio::test]
async fn a_write_anvil_cannot_make_waits_with_its_reason() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _, _) = support::goals::tracked_goal(&a, &itsaplan).await;
    queue(
        &a,
        &goal,
        &[("doc", json!({ "title": "Goal: sign in", "base": "# Plan" }))],
    )
    .await;
    // The issue moved to a project the reader can't see: Anvil can't name the project to write to.
    itsaplan.issue.lock().unwrap()["projectId"] = json!(99);
    assert_eq!(a.outbox.check().await.unwrap(), 0, "the pass goes on");
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(g["itsaplan"]["waiting"], 1, "{g}");
    assert!(
        g["itsaplan"]["error"]
            .as_str()
            .unwrap()
            .contains("isn't one of yours"),
        "{g}"
    );
    assert!((4..=6).contains(&retry_in(&a, &goal).await));
}

/// The writes after the first `skip`, as `method path body` lines.
fn wrote_after(itsaplan: &Fake, skip: usize) -> Vec<String> {
    support::goals::wrote(itsaplan).split_off(skip)
}

#[tokio::test]
async fn mirror_moves_subtasks_and_the_issue() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let before = support::goals::wrote(&itsaplan).len();
    queue(
        &a,
        &goal,
        &[
            ("subtask_done", json!({ "n": 1 })),
            ("subtask_canceled", json!({ "n": 2 })),
            // A group whose subtask was never made: nothing to move.
            ("subtask_done", json!({ "n": 9 })),
            ("goal_done", json!({})),
        ],
    )
    .await;
    a.outbox.check().await.unwrap();
    assert_eq!(
        wrote_after(&itsaplan, before),
        [
            r#"PATCH /issues/40 {"columnId":12}"#,
            r#"PATCH /issues/41 {"columnId":13}"#,
            r#"PATCH /issues/12 {"columnId":12}"#,
        ]
    );
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        (&g["itsaplan"]["waiting"], &g["itsaplan"]["changed"]),
        (&json!(null), &json!(null)),
        "{g}"
    );
}

/// Sets group `n` of `goal` closed, as Close leaves it, with `pr` (of rh/anvil on Forgejo) if it has one.
async fn closed(a: &support::goals::Anvil, goal: &str, n: i64, pr: Option<i64>) {
    sqlx::query(
        "UPDATE goal_groups SET state = 'closed', pr_number = ?1, \
         pr_url = COALESCE('http://forge.test/rh/anvil/pulls/' || ?1, '') WHERE goal_id = ?2 AND n = ?3",
    )
    .bind(pr)
    .bind(goal)
    .bind(n)
    .execute(&a.pool().await)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_done_group_moves_its_subtask() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let before = support::goals::wrote(&itsaplan).len();

    // Marked done by the reader: its subtask goes to Done.
    closed(&a, &goal, 1, None).await;
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    a.outbox.check().await.unwrap();
    assert_eq!(
        wrote_after(&itsaplan, before),
        [r#"PATCH /issues/40 {"columnId":12}"#]
    );

    // Done by its PR's merge on Forgejo: the same.
    let (forge, shared) = support::start().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    git(
        a.work.path(),
        &["remote", "add", "origin", &format!("{forge}/rh/anvil.git")],
    );
    let mut pr = support::pr(
        &forge,
        "rh/anvil",
        7,
        support::LOGIN,
        "2026-12-01T10:00:00Z",
        "b",
    );
    pr["merged"] = json!(true);
    pr["state"] = json!("closed");
    shared.lock().unwrap().prs.push(pr);
    closed(&a, &goal, 2, Some(7)).await;
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(g["groups"][1]["doneBy"], "merge", "{g}");
    a.outbox.check().await.unwrap();
    let moves: Vec<String> = wrote_after(&itsaplan, before)
        .into_iter()
        .filter(|w| w.starts_with("PATCH /issues/4"))
        .collect();
    assert_eq!(
        moves,
        [
            r#"PATCH /issues/40 {"columnId":12}"#,
            r#"PATCH /issues/41 {"columnId":12}"#
        ]
    );
}

#[tokio::test]
async fn ending_a_goal_moves_its_issue_and_subtasks() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let before = support::goals::wrote(&itsaplan).len();

    // Ended with group 1 done: group 2's subtask is canceled, and the issue is done.
    closed(&a, &goal, 1, None).await;
    a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": 1 }))
        .await;
    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "scope changed" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    assert_eq!(
        wrote_after(&itsaplan, before),
        [
            r#"PATCH /issues/40 {"columnId":12}"#,
            r#"PATCH /issues/41 {"columnId":13}"#,
            r#"PATCH /issues/12 {"columnId":12}"#,
        ]
    );
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(g["itsaplan"]["changed"], json!(null), "{g}");
}

#[tokio::test]
async fn ending_a_goal_moves_its_issue_and_subtasks_when_its_last_group_is_done() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let before = support::goals::wrote(&itsaplan).len();
    for n in [1, 2] {
        closed(&a, &goal, n, None).await;
        a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": n }))
            .await;
    }
    a.outbox.check().await.unwrap();
    assert_eq!(
        wrote_after(&itsaplan, before),
        [
            r#"PATCH /issues/40 {"columnId":12}"#,
            r#"PATCH /issues/41 {"columnId":12}"#,
            r#"PATCH /issues/12 {"columnId":12}"#,
        ]
    );
    let g = support::goals::get_goal(&a, &goal).await;
    assert_eq!(
        (&g["goal"]["progress"], &g["itsaplan"]["changed"]),
        (&json!("done"), &json!(null)),
        "{g}"
    );
}

#[tokio::test]
async fn ending_a_goal_after_an_unseen_merge_moves_that_subtask_to_done() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let (goal, _) = mirrored_goal(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let before = support::goals::wrote(&itsaplan).len();
    let (forge, shared) = support::start().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    git(
        a.work.path(),
        &["remote", "add", "origin", &format!("{forge}/rh/anvil.git")],
    );
    let mut pr = support::pr(
        &forge,
        "rh/anvil",
        7,
        support::LOGIN,
        "2026-12-01T10:00:00Z",
        "b",
    );
    pr["merged"] = json!(true);
    pr["state"] = json!("closed");
    shared.lock().unwrap().prs.push(pr);
    // Group 1's PR merged on Forgejo, and nothing has read the goal since: ending it still counts group 1 done.
    closed(&a, &goal, 1, Some(7)).await;
    a.ok(
        "GoalService/EndGoal",
        json!({ "id": goal, "reason": "scope changed" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    assert_eq!(
        wrote_after(&itsaplan, before),
        [
            r#"PATCH /issues/40 {"columnId":12}"#,
            r#"PATCH /issues/41 {"columnId":13}"#,
            r#"PATCH /issues/12 {"columnId":12}"#,
        ]
    );
}

/// What the issue's history says of itsaplan: the line of each write made there, and who made it.
async fn itsaplan_notes(a: &support::goals::Anvil, issue: &str) -> Vec<(String, String)> {
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    got["events"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .filter(|e| e["action"] == "itsaplan")
        .map(|e| {
            let to: serde_json::Value =
                serde_json::from_str(e["toJson"].as_str().unwrap()).unwrap();
            (
                to["made"].as_str().unwrap_or_default().to_owned(),
                e["actorRef"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

async fn outbox_rows(a: &support::goals::Anvil) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM itsaplan_outbox")
        .fetch_one(&a.pool().await)
        .await
        .unwrap()
}

#[tokio::test]
async fn closing_a_filed_issue_moves_it() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;

    // An issue with no itsaplan issue: its close queues nothing.
    let plain = a
        .ok(
            "IssueService/CreateIssue",
            json!({ "cwd": a.work.path(), "type": "bug", "title": "Not on itsaplan", "body": "Only in Anvil." }),
        )
        .await["issue"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let close = |id: &str| json!({ "id": id, "state": "closed", "evidenceKind": "note", "evidence": "Fixed." });
    a.ok("IssueService/SetIssueState", close(&plain)).await;
    assert_eq!(outbox_rows(&a).await, 0);

    // The reader's close: the move goes through the outbox, and the issue's history says it was made.
    a.ok("IssueService/SetIssueState", close(&issue)).await;
    assert_eq!(outbox_rows(&a).await, 1);
    a.outbox.check().await.unwrap();
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"columnId":12}"#]
    );
    assert_eq!(
        itsaplan_notes(&a, &issue).await,
        [("Moved ANV-12 to Done.".to_owned(), "itsaplan".to_owned())]
    );
}

#[tokio::test]
async fn a_merged_link_moves_the_issue() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (forge, shared) = support::start().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    let mut pr = support::pr(&forge, "rh/anvil", 3, "rh", "2026-12-07T10:00:00Z", "h3");
    pr["merged"] = json!(true);
    shared.lock().unwrap().prs.push(pr);
    a.ok(
        "IssueService/LinkIssuePr",
        json!({ "id": issue, "url": format!("{forge}/rh/anvil/pulls/3") }),
    )
    .await;

    // Opening the issue's page reads the merge: Forgejo closes it, and the close queues the move.
    let mut watch = stream(&a.base, "IssueService/WatchIssue", json!({ "id": issue })).await;
    let closed = async {
        while let Some(m) = watch.recv().await {
            if m["issue"]["issue"]["state"] == "closed" {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), closed)
        .await
        .expect("the merge never closed the issue");
    a.outbox.check().await.unwrap();
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"columnId":12}"#]
    );
}

#[tokio::test]
async fn an_agents_close_asks_first() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (session, _work) = agent_session(&a.base, &itsaplan.url).await;

    // The close stands at once; nothing is queued, and the move waits for the reader.
    let said = a
        .tool(
            &session,
            "issue_set_state",
            json!({ "id": issue, "state": "closed", "evidence": "Fixed in #3." }),
        )
        .await
        .unwrap();
    assert!(
        said.starts_with("closed: ") && said.contains("\"Move ANV-12 to Done\" in itsaplan waits"),
        "{said}"
    );
    assert_eq!(outbox_rows(&a).await, 0);
    let p = waiting(&a.base, &session).await;
    assert_eq!(p["title"], "Move ANV-12 to Done", "{p}");
    assert!(support::goals::wrote(&itsaplan).is_empty());

    // Approved: the move is made, and the issue's history says so.
    a.ok(
        "ItsaplanService/DecideItsaplanProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE" }),
    )
    .await;
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"columnId":12}"#]
    );
    assert_eq!(
        itsaplan_notes(&a, &issue).await[0].0,
        "Moved ANV-12 to Done."
    );
}

#[tokio::test]
async fn a_reopened_issue_is_not_moved_to_done() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;

    // Closed and reopened while itsaplan is down: when it is back, the waiting move is dropped, not made.
    *itsaplan.down.lock().unwrap() = Some((503, None));
    let close =
        json!({ "id": issue, "state": "closed", "evidenceKind": "note", "evidence": "Fixed." });
    a.ok("IssueService/SetIssueState", close).await;
    a.outbox.check().await.unwrap();
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": issue, "state": "open" }),
    )
    .await;
    *itsaplan.down.lock().unwrap() = None;
    a.outbox.check().await.unwrap();
    assert!(support::goals::wrote(&itsaplan).is_empty());
    assert_eq!(
        issue_waiting(&a, &issue).await.0,
        0,
        "the move is done with"
    );
}

#[tokio::test]
async fn a_close_move_replaced_before_the_reader_decides_says_so_on_the_issue() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (session, _work) = agent_session(&a.base, &itsaplan.url).await;
    a.tool(
        &session,
        "issue_set_state",
        json!({ "id": issue, "state": "closed", "evidence": "Fixed in #3." }),
    )
    .await
    .unwrap();
    waiting(&a.base, &session).await;

    // The session's next write takes the one proposal slot: the move is gone, and the issue says it wasn't made.
    let asked = a.tool(
        &session,
        "propose_itsaplan",
        json!({ "action": "comment", "issue": "ANV-12", "body": "Shipped." }),
    );
    let said = async {
        loop {
            let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
            let note = got["events"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["action"] == "comment" && e["actorRef"] == "itsaplan");
            if let Some(e) = note {
                return e["toJson"].as_str().unwrap().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let note = tokio::time::timeout(Duration::from_secs(10), said)
        .await
        .expect("the issue never said its move was dropped");
    assert!(note.contains("Not moved in itsaplan"), "{note}");
    a.ok(
        "ItsaplanService/DecideItsaplanProposal",
        json!({ "sessionId": session, "decision": "DECISION_DENY", "feedback": "No." }),
    )
    .await;
    asked.await.unwrap();
    assert!(support::goals::wrote(&itsaplan).is_empty());
}

#[tokio::test]
async fn main_commits_are_read() {
    use anvil_server::forgejo::host;
    let (forge, shared) = support::start().await;
    shared.lock().unwrap().branch_commits.insert(
        "rh/anvil:main".into(),
        vec![
            support::commit(&forge, "rh/anvil", "c3", "Sign in (ANV-12) (#121)\n\nBody."),
            support::commit(&forge, "rh/anvil", "c2", "Read the board"),
            support::commit(&forge, "rh/anvil", "c1", "First"),
        ],
    );
    let client = host::client(&forge, &host::Secret(support::TOKEN.into())).unwrap();
    assert_eq!(
        host::default_branch(&client, "rh/anvil").await.unwrap(),
        "main"
    );

    // No cursor: the latest page, newest first, each with its title and page.
    let all = host::branch_commits(&client, "rh/anvil", "main", None)
        .await
        .unwrap();
    let shas: Vec<&str> = all.iter().map(|c| c.sha.as_str()).collect();
    assert_eq!(shas, ["c3", "c2", "c1"]);
    assert_eq!(
        all[0],
        host::BranchCommit {
            sha: "c3".into(),
            title: "Sign in (ANV-12) (#121)".into(),
            url: format!("{forge}/rh/anvil/commit/c3"),
        }
    );
    // From a cursor: only what came after it.
    let new = host::branch_commits(&client, "rh/anvil", "main", Some("c2"))
        .await
        .unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].sha, "c3");
}

/// Signed in to a fake Forgejo whose `rh/anvil` is the work folder's origin: its address and state.
async fn forge_origin(a: &support::goals::Anvil) -> (String, support::Shared) {
    let (forge, shared) = support::start().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    git(
        a.work.path(),
        &["remote", "add", "origin", &format!("{forge}/rh/anvil.git")],
    );
    (forge, shared)
}

/// Pushes commits to `rh/anvil`'s main, oldest first.
fn push(forge: &str, shared: &support::Shared, commits: &[(&str, &str)]) {
    let mut f = shared.lock().unwrap();
    let main = f.branch_commits.entry("rh/anvil:main".into()).or_default();
    for (sha, message) in commits {
        main.insert(0, support::commit(forge, "rh/anvil", sha, message));
    }
}

async fn get_issue(a: &support::goals::Anvil, id: &str) -> serde_json::Value {
    a.ok("IssueService/GetIssue", json!({ "id": id })).await
}

#[tokio::test]
async fn a_merged_pr_naming_a_key_closes_it() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (forge, shared) = forge_origin(&a).await;

    // The first read only notes where main is, though its head names the key.
    push(&forge, &shared, &[("c1", "Earlier (ANV-12) (#120)")]);
    a.outbox.check().await.unwrap();
    assert_eq!(get_issue(&a, &issue).await["issue"]["state"], "open");

    // A squash merge naming the key: its PR is linked, and the issue closes with it; the move goes to itsaplan.
    push(
        &forge,
        &shared,
        &[("c2", "Sign in (ANV-12) (#121)\n\nBody.")],
    );
    a.outbox.check().await.unwrap();
    let i = get_issue(&a, &issue).await;
    let pr = format!("{forge}/rh/anvil/pulls/121");
    assert_eq!(i["issue"]["state"], "closed", "{i}");
    assert_eq!(i["links"][0]["url"], pr.as_str(), "{i}");
    assert_eq!(
        (&i["evidence"][0]["kind"], &i["evidence"][0]["reference"]),
        (&json!("pr"), &json!(pr))
    );
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"columnId":12}"#]
    );
}

#[tokio::test]
async fn a_commit_on_main_naming_keys_closes_them() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let twelve = support::goals::tracked_issue(&a, &itsaplan).await;
    let thirteen = a
        .ok("ItsaplanService/TrackItsaplanIssue", json!({ "id": 13 }))
        .await["issue"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (forge, shared) = forge_origin(&a).await;
    let state = |i: serde_json::Value| i["issue"]["state"].clone();

    // First run: the cursor is set, and a commit already there closes nothing.
    push(&forge, &shared, &[("c1", "Both (ANV-12, ANV-13)")]);
    a.outbox.check().await.unwrap();
    assert_eq!(state(get_issue(&a, &twelve).await), "open");
    assert_eq!(state(get_issue(&a, &thirteen).await), "open");

    // Pushed straight to main: both close with the commit as evidence, and both move in itsaplan.
    push(
        &forge,
        &shared,
        &[
            ("c2", "Unrelated ANV-12"),
            ("c3", "Fix both (ANV-12, ANV-13)"),
        ],
    );
    a.outbox.check().await.unwrap();
    let commit = format!("{forge}/rh/anvil/commit/c3");
    for id in [&twelve, &thirteen] {
        let i = get_issue(&a, id).await;
        assert_eq!(i["issue"]["state"], "closed", "{i}");
        assert_eq!(
            (&i["evidence"][0]["kind"], &i["evidence"][0]["reference"]),
            (&json!("commit"), &json!(commit))
        );
        assert_eq!(i["links"].as_array().map_or(0, Vec::len), 0, "{i}");
    }
    let mut wrote = support::goals::wrote(&itsaplan);
    wrote.sort();
    assert_eq!(
        wrote,
        [
            r#"PATCH /issues/12 {"columnId":12}"#,
            r#"PATCH /issues/13 {"columnId":12}"#
        ]
    );

    // Reopened: the commit, seen already, doesn't close it again.
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": twelve, "state": "open" }),
    )
    .await;
    a.outbox.check().await.unwrap();
    assert_eq!(state(get_issue(&a, &twelve).await), "open");
}

#[tokio::test]
async fn a_cursor_gone_from_main_starts_afresh() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (forge, shared) = forge_origin(&a).await;
    push(&forge, &shared, &[("c1", "First")]);
    a.outbox.check().await.unwrap();

    // Main rewritten: c1 is gone. The failed read forgets the cursor; the next read is a first read, closing nothing.
    shared.lock().unwrap().branch_commits.clear();
    push(&forge, &shared, &[("c9", "Rewritten (ANV-12)")]);
    a.outbox.check().await.unwrap();
    a.outbox.check().await.unwrap();
    assert_eq!(get_issue(&a, &issue).await["issue"]["state"], "open");

    // From there, a new commit closes as before.
    push(&forge, &shared, &[("c10", "Fix (ANV-12)")]);
    a.outbox.check().await.unwrap();
    assert_eq!(get_issue(&a, &issue).await["issue"]["state"], "closed");
}

#[tokio::test]
async fn a_commit_without_its_page_still_closes() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (forge, shared) = forge_origin(&a).await;
    push(&forge, &shared, &[("c1", "First")]);
    a.outbox.check().await.unwrap();

    // No html_url: the evidence is the commit's address on Forgejo.
    shared
        .lock()
        .unwrap()
        .branch_commits
        .get_mut("rh/anvil:main")
        .unwrap()
        .insert(
            0,
            json!({"sha": "c2", "commit": {"message": "Fix (ANV-12)"}}),
        );
    a.outbox.check().await.unwrap();
    let i = get_issue(&a, &issue).await;
    assert_eq!(i["issue"]["state"], "closed", "{i}");
    assert_eq!(
        i["evidence"][0]["reference"],
        format!("{forge}/rh/anvil/commit/c2")
    );
}

#[tokio::test]
async fn a_hung_forgejo_does_not_hold_up_itsaplan_writes() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    let (_, shared) = forge_origin(&a).await;
    shared.lock().unwrap().slow_commits_ms = 60_000;

    // The reader's close queues a move; the pass gives up waiting on main and sends it.
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": issue, "state": "closed", "evidenceKind": "note", "evidence": "Fixed." }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(15), a.outbox.check())
        .await
        .expect("the pass waited on Forgejo")
        .unwrap();
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"columnId":12}"#]
    );
}

/// The lanes of the work folder (linked to core.ANV): `(name, id, initiative)`, once `ok` holds of them. A list reads
/// the project's initiatives in the background, so a later list has them.
async fn lanes_until(
    a: &support::goals::Anvil,
    ok: impl Fn(&[(String, String, String)]) -> bool,
) -> Vec<(String, String, String)> {
    for _ in 0..100 {
        let r = a
            .ok("IssueService/ListLanes", json!({ "cwd": a.work.path() }))
            .await;
        let lanes: Vec<(String, String, String)> = r["lanes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| {
                let s = |k: &str| l[k].as_str().unwrap_or_default().to_owned();
                (s("name"), s("id"), s("itsaplanInitiativeId"))
            })
            .collect();
        if ok(&lanes) {
            return lanes;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the lanes never got there");
}

/// A lane `name` of the linked work folder with no initiative: made while it is unlinked, as one made before the link.
async fn anvil_only_lane(a: &support::goals::Anvil, name: &str) -> Value {
    let path = a.ok("ItsaplanService/ListLinks", json!({})).await["links"][0]["path"].clone();
    a.ok("ItsaplanService/UnlinkRepository", json!({ "path": path }))
        .await;
    let lane = a
        .ok(
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": name }),
        )
        .await["lane"]
        .clone();
    assert_eq!(lane.get("itsaplanInitiativeId"), None, "{lane}");
    a.ok(
        "ItsaplanService/LinkRepository",
        json!({ "path": path, "project": "core.ANV" }),
    )
    .await;
    lane["id"].clone()
}

/// The id of the work folder's lane named `name`, waiting for it to be adopted.
async fn lane_id(a: &support::goals::Anvil, name: &str) -> String {
    lanes_until(a, |l| l.iter().any(|l| l.0 == name))
        .await
        .into_iter()
        .find(|l| l.0 == name)
        .unwrap()
        .1
}

fn planning(r: &Value) -> (String, String) {
    let s = |k: &str| r["issue"][k].as_str().unwrap_or_default().to_owned();
    (s("lane"), s("priority"))
}

/// Filing on itsaplan takes the issue's own lane (its initiative) and priority in the same create call, and the Anvil
/// issue keeps both; a lane with no initiative files with none. A priority itsaplan lacks is refused before anything
/// is written.
#[tokio::test]
async fn filing_sets_the_lane_and_priority() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    let new = |title: &'static str| {
        let a = &a;
        async move {
            a.ok(
                "IssueService/CreateIssue",
                json!({ "cwd": a.work.path(), "type": "work", "title": title, "body": "Columns." }),
            )
            .await["issue"]["id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let (id, other) = (new("Read the board").await, new("Polish the board").await);
    let workflow = lane_id(&a, "Workflow into Anvil").await;
    let polish = anvil_only_lane(&a, "Polish").await;
    let refused = a
        .refused(
            "IssueService/SetIssueLane",
            json!({ "id": id, "laneId": workflow, "priority": "soon" }),
        )
        .await;
    assert!(refused.contains("No priority"), "{refused}");
    a.ok(
        "IssueService/SetIssueLane",
        json!({ "id": id, "laneId": workflow, "priority": "High" }),
    )
    .await;
    a.ok(
        "IssueService/SetIssueLane",
        json!({ "id": other, "laneId": polish, "priority": "low" }),
    )
    .await;
    assert!(support::goals::wrote(&itsaplan).is_empty());

    let r = a.ok("IssueService/FileIssue", json!({ "id": id })).await;
    let (_, body) = itsaplan.writes.lock().unwrap()[0].clone();
    assert_eq!(
        (&body["initiativeId"], &body["priority"]),
        (&json!(7), &json!("high")),
        "{body}"
    );
    assert_eq!(r["issue"]["itsaplanKey"], "ANV-40", "{r}");
    assert_eq!(planning(&r), ("Workflow into Anvil".into(), "high".into()));

    let r = a.ok("IssueService/FileIssue", json!({ "id": other })).await;
    let (_, body) = itsaplan.writes.lock().unwrap()[1].clone();
    assert_eq!(
        (&body["initiativeId"], &body["priority"]),
        (&Value::Null, &json!("low")),
        "{body}"
    );
    assert_eq!(planning(&r), ("Polish".into(), "low".into()));
}

/// A filed issue's lane and priority change from Anvil (written to itsaplan, not read back as a teammate's), and a
/// change made on itsaplan shows in Anvil, with a line in the issue's history.
#[tokio::test]
async fn lane_and_priority_follow_both_ways() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    // Anvil's first read takes the lane as itsaplan has it (adopting its initiative as a lane), and notes no change.
    {
        let mut i = itsaplan.issue.lock().unwrap();
        i["initiative"] = json!({ "id": 7, "title": "Workflow into Anvil", "status": "active" });
        i["priority"] = json!("medium");
    }
    a.outbox.check().await.unwrap();
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(
        planning(&got),
        ("Workflow into Anvil".into(), "medium".into())
    );
    assert!(!got.to_string().contains("is in lane"), "{got}");
    let workflow = got["issue"]["laneId"].clone();

    // The reader sets them on the card: written to itsaplan, then kept.
    let r = a
        .ok(
            "IssueService/SetIssueLane",
            json!({ "id": issue, "laneId": workflow, "priority": "urgent" }),
        )
        .await;
    assert_eq!(
        planning(&r),
        ("Workflow into Anvil".into(), "urgent".into())
    );
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"initiativeId":7,"priority":"urgent"}"#]
    );
    // itsaplan has the change now; its marker is where Anvil last read it, so nothing is read back.
    {
        let mut i = itsaplan.issue.lock().unwrap();
        i["priority"] = json!("urgent");
    }
    a.outbox.check().await.unwrap();
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(
        planning(&got),
        ("Workflow into Anvil".into(), "urgent".into())
    );

    // A teammate takes it out of the lane and lowers it on itsaplan: Anvil follows, and says so.
    {
        let mut i = itsaplan.issue.lock().unwrap();
        i["initiative"] = json!(null);
        i["priority"] = json!("low");
    }
    itsaplan
        .revs
        .lock()
        .unwrap()
        .insert("issue:12".into(), "2".into());
    a.outbox.check().await.unwrap();
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(planning(&got), ("".into(), "low".into()));
    assert!(
        got.to_string()
            .contains("ANV-12 is in lane none with priority low (was Workflow into Anvil, urgent)"),
        "{got}"
    );
}

/// An agent sets an issue's lane (by its name) and priority before it's filed: Anvil keeps them, and the filing sets
/// them on the new itsaplan issue. A lane the repository hasn't is refused, naming the ones it has (an initiative not
/// listed yet among them: a name not found reads the project's initiatives once).
#[tokio::test]
async fn a_lane_set_before_filing_is_the_one_it_files_with() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    let session = support::goals::start(&a, a.work.path(), "repo").await;
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move { support::goals::mcp(&socket, &token, &session, name, args).await }
    };
    let r = tool(
        "issue_create",
        json!({ "type": "work", "title": "Read the board", "body": "Columns.", "lane": "nowhere" }),
    )
    .await;
    assert!(
        r.contains("created: issue")
            && r.contains("No lane \"nowhere\"")
            && r.contains("Workflow into Anvil"),
        "{r}"
    );
    let r = tool(
        "issue_create",
        json!({ "type": "work", "title": "Sort the board", "body": "Lanes.", "lane": "workflow into anvil",
                "priority": "high" }),
    )
    .await;
    assert!(
        r.contains("Lane Workflow into Anvil, priority high: kept for its filing."),
        "{r}"
    );
    let id = r
        .strip_prefix("created: issue ")
        .and_then(|r| r.split(' ').next())
        .unwrap_or_else(|| panic!("{r}"))
        .to_owned();
    // The priority alone: the lane stays.
    let r = tool("issue_set_lane", json!({ "id": id, "priority": "medium" })).await;
    assert!(
        r.contains("Lane Workflow into Anvil, priority medium"),
        "{r}"
    );
    assert!(
        support::goals::wrote(&itsaplan).is_empty(),
        "nothing on itsaplan before the filing"
    );

    a.ok("IssueService/FileIssue", json!({ "id": id })).await;
    let (_, body) = itsaplan.writes.lock().unwrap()[0].clone();
    assert_eq!(
        (&body["title"], &body["initiativeId"], &body["priority"]),
        (&json!("Sort the board"), &json!(7), &json!("medium")),
        "{body}"
    );
}

/// The linked project's initiatives become the repository's lanes: one Anvil has by name (with none) is mapped, the
/// rest are added at the end, "No lane" (never a lane's name) as "No lane (2)"; reading them again adds none.
#[tokio::test]
async fn initiatives_become_lanes() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    anvil_only_lane(&a, "polish").await;
    itsaplan.initiatives.lock().unwrap().extend([
        support::itsaplan::initiative(8, "Polish"),
        support::itsaplan::initiative(9, "No lane"),
    ]);
    let lanes = lanes_until(&a, |l| l.len() == 3 && l.iter().all(|l| !l.2.is_empty())).await;
    let named: Vec<(&str, &str)> = lanes
        .iter()
        .map(|(name, _, it)| (name.as_str(), it.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("polish", "8"),
            ("Workflow into Anvil", "7"),
            ("No lane (2)", "9")
        ]
    );
    // Each list reads them again in the background: give that read its time, then look.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let again = lanes_until(&a, |_| true).await;
    assert_eq!(again, lanes);
}

/// A filed issue in a lane itsaplan has no initiative for keeps it when itsaplan is read again (its initiative is none
/// there, and that is no teammate's change of lane); in a lane that maps onto an initiative, itsaplan's none clears it.
#[tokio::test]
async fn an_anvil_only_lane_survives_itsaplan_reads() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    let issue = support::goals::tracked_issue(&a, &itsaplan).await;
    a.outbox.check().await.unwrap();
    let polish = anvil_only_lane(&a, "Polish").await;
    a.ok(
        "IssueService/SetIssueLane",
        json!({ "id": issue, "laneId": polish, "priority": "" }),
    )
    .await;
    assert_eq!(
        support::goals::wrote(&itsaplan),
        [r#"PATCH /issues/12 {"initiativeId":null,"priority":null}"#]
    );
    // A teammate changes its priority only: read again, the lane stays.
    itsaplan.issue.lock().unwrap()["priority"] = json!("low");
    let mut rev = 1;
    let mut bump = || {
        rev += 1;
        itsaplan
            .revs
            .lock()
            .unwrap()
            .insert("issue:12".into(), rev.to_string());
    };
    bump();
    a.outbox.check().await.unwrap();
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(planning(&got), ("Polish".into(), "low".into()));

    // In a mapped lane, itsaplan's none clears it.
    let workflow = lane_id(&a, "Workflow into Anvil").await;
    a.ok(
        "IssueService/SetIssueLane",
        json!({ "id": issue, "laneId": workflow, "priority": "low" }),
    )
    .await;
    itsaplan.issue.lock().unwrap()["initiative"] =
        json!({ "id": 7, "title": "Workflow into Anvil", "status": "active" });
    bump();
    a.outbox.check().await.unwrap();
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(planning(&got), ("Workflow into Anvil".into(), "low".into()));
    itsaplan.issue.lock().unwrap()["initiative"] = json!(null);
    bump();
    a.outbox.check().await.unwrap();
    let got = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(planning(&got), ("".into(), "low".into()));
}

/// With itsaplan hanging, the lanes still answer from what Anvil keeps, and an agent still records an issue.
#[tokio::test]
async fn lanes_answer_while_itsaplan_hangs() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    lane_id(&a, "Workflow into Anvil").await;
    let session = support::goals::start(&a, a.work.path(), "repo").await;
    itsaplan
        .hang
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let within = Duration::from_secs(2);
    let lanes = tokio::time::timeout(
        within,
        a.ok("IssueService/ListLanes", json!({ "cwd": a.work.path() })),
    )
    .await
    .expect("ListLanes answers while itsaplan hangs");
    assert!(lanes.to_string().contains("Workflow into Anvil"), "{lanes}");
    let r = tokio::time::timeout(
        within,
        support::goals::mcp(
            &a.socket(),
            &a.token(),
            &session,
            "issue_create",
            json!({ "type": "idea", "title": "Hang on", "body": "B." }),
        ),
    )
    .await
    .expect("issue_create answers while itsaplan hangs");
    assert!(
        r.contains("created: issue")
            && r.contains("In no lane;")
            && r.contains("Workflow into Anvil"),
        "{r}"
    );
}

/// Lists while itsaplan hangs start one read of the initiatives per repository, not one each.
#[tokio::test]
async fn lists_share_one_initiatives_read() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    itsaplan
        .hang
        .store(true, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..3 {
        a.ok("IssueService/ListLanes", json!({ "cwd": a.work.path() }))
            .await;
    }
    // Give each list's read its time to start, then count.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let reads = itsaplan
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.ends_with("/initiatives"))
        .count();
    assert_eq!(reads, 1);
}

// ---- The reader's lane edits in a linked repository ----

/// The itsaplan writes to initiatives, as `method path body` lines.
fn initiative_writes(itsaplan: &Fake) -> Vec<String> {
    support::goals::wrote(itsaplan)
        .into_iter()
        .filter(|w| w.contains("/initiatives"))
        .collect()
}

/// `(action)` of each lane event the reader made.
async fn lane_actions(a: &support::goals::Anvil) -> Vec<String> {
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        a.dir.path().join("anvil.db").display()
    ))
    .await
    .unwrap();
    sqlx::query_scalar(
        "SELECT action FROM events WHERE subject = 'lane' AND actor = 'reader' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap()
}

/// In a linked repository the reader's new lane makes and maps a new initiative, and a rename, a goal and an archive
/// write it at once; a move and a restore write nothing, and neither does an agent setting an issue's lane.
#[tokio::test]
async fn lane_edit_writes_the_mapped_initiative_first() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    lane_id(&a, "Workflow into Anvil").await;
    let lane = a
        .ok(
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": "Polish" }),
        )
        .await["lane"]
        .clone();
    assert_eq!(lane["itsaplanInitiativeId"], "20", "{lane}");
    let id = lane["id"].clone();
    let edit = |method: &'static str, body: Value| {
        let a = &a;
        async move { a.ok(&format!("IssueService/{method}"), body).await }
    };
    edit("RenameLane", json!({ "id": id, "name": "Shine" })).await;
    edit(
        "SetLaneGoal",
        json!({ "id": id, "goal": "Make it *shine*." }),
    )
    .await;
    edit("MoveLane", json!({ "id": id, "position": 0 })).await;
    edit("ArchiveLane", json!({ "id": id })).await;
    edit("RestoreLane", json!({ "id": id })).await;
    assert_eq!(
        initiative_writes(&itsaplan),
        [
            r#"POST /projects/core.ANV/initiatives {"title":"Polish"}"#,
            r#"PATCH /initiatives/20 {"title":"Shine"}"#,
            r#"PATCH /initiatives/20 {"description":"Make it *shine*."}"#,
            r#"PATCH /initiatives/20 {"status":"completed"}"#,
        ]
    );
    assert_eq!(
        lane_actions(&a).await,
        [
            "created", "renamed", "goal", "moved", "archived", "restored"
        ]
    );

    let session = support::goals::start(&a, a.work.path(), "repo").await;
    let r = support::goals::mcp(
        &a.socket(),
        &a.token(),
        &session,
        "issue_create",
        json!({ "type": "work", "title": "Shine it", "body": "B.", "lane": "Shine" }),
    )
    .await;
    assert!(r.contains("Lane Shine"), "{r}");
    assert_eq!(
        initiative_writes(&itsaplan).len(),
        4,
        "an agent writes no initiative"
    );
}

/// When itsaplan refuses, the reader's create and rename keep nothing: no lane, no new name, no event, and the refusal
/// says itsaplan's words.
#[tokio::test]
async fn lane_edit_refused_by_itsaplan_keeps_nothing() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    let id = a
        .ok(
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": "Polish" }),
        )
        .await["lane"]["id"]
        .clone();
    let before = lanes_until(&a, |l| l.iter().any(|l| l.0 == "Workflow into Anvil")).await;
    *itsaplan.down.lock().unwrap() = Some((503, None));
    let r = a
        .refused(
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": "Later" }),
        )
        .await;
    assert!(r.contains("maintenance"), "{r}");
    let r = a
        .refused(
            "IssueService/RenameLane",
            json!({ "id": id, "name": "Shine" }),
        )
        .await;
    assert!(r.contains("maintenance"), "{r}");
    let r = a
        .refused("IssueService/ArchiveLane", json!({ "id": id }))
        .await;
    assert!(r.contains("maintenance"), "{r}");
    assert_eq!(lanes_until(&a, |_| true).await, before);
    assert_eq!(lane_actions(&a).await, ["created"]);
}

/// Signed in to itsaplan but in a repository not linked to it, every lane edit stays in Anvil: nothing reaches an
/// initiative.
#[tokio::test]
async fn lane_edit_in_an_unlinked_repository_never_reaches_itsaplan() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    a.ok(
        "ItsaplanService/SignIn",
        json!({ "url": itsaplan.url, "key": key() }),
    )
    .await;
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(a.work.path())
        .status()
        .unwrap();
    assert!(git.success());
    let id = a
        .ok(
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": "Polish" }),
        )
        .await["lane"]["id"]
        .clone();
    for (method, body) in [
        ("RenameLane", json!({ "id": id, "name": "Shine" })),
        ("SetLaneGoal", json!({ "id": id, "goal": "Shine." })),
        ("MoveLane", json!({ "id": id, "position": 0 })),
        ("ArchiveLane", json!({ "id": id })),
        ("RestoreLane", json!({ "id": id })),
    ] {
        a.ok(&format!("IssueService/{method}"), body).await;
    }
    let asked = itsaplan.asked.lock().unwrap().clone();
    assert!(
        !asked.iter().any(|p| p.contains("/initiatives")),
        "{asked:?}"
    );
    assert_eq!(lane_actions(&a).await.len(), 6);
}

/// Two creates of the same lane at once (a double click, two tabs) in a linked repository make one initiative: the
/// second is refused before itsaplan is asked, so no initiative is left without a lane.
#[tokio::test]
async fn lane_edit_concurrent_creates_make_one_initiative() {
    let a = support::goals::setup().await;
    let itsaplan = fake().await;
    support::goals::tracked_issue(&a, &itsaplan).await;
    let create = || {
        call(
            &a.base,
            "IssueService/CreateLane",
            json!({ "cwd": a.work.path(), "name": "Polish" }),
        )
    };
    let (one, two) = tokio::join!(create(), create());
    let made = [&one, &two]
        .iter()
        .filter(|(status, _)| *status == 200)
        .count();
    assert_eq!(made, 1, "{one:?} {two:?}");
    assert_eq!(
        initiative_writes(&itsaplan),
        [r#"POST /projects/core.ANV/initiatives {"title":"Polish"}"#]
    );
}
