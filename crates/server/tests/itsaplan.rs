//! itsaplan (goal "itsaplan integration", group 1): sign in with an API key, link a repository to a project, read
//! projects, issues and docs, and follow change markers. Against a fake itsaplan whose shapes follow itsaplan's
//! `apps/api/src/modules/*/model.ts`; never a real instance.

mod support;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use support::{call, serve, stream};

/// The key the fake accepts, built at run time so no scanner flags this file.
fn key() -> String {
    ["itsaplan-", "k3y-", &"7".repeat(12)].concat()
}

/// Each scope's change marker; a test moves one to stand for a change in itsaplan.
type Revs = Arc<Mutex<HashMap<String, String>>>;

fn ok(h: &HeaderMap) -> bool {
    h.get("x-api-key").and_then(|v| v.to_str().ok()) == Some(key().as_str())
}

fn refused() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "Invalid API key", "code": "UNAUTHORIZED"})),
    )
        .into_response()
}

/// Answers with `body` when the key is right.
fn guarded(h: HeaderMap, body: Value) -> Response {
    if ok(&h) {
        Json(body).into_response()
    } else {
        refused()
    }
}

fn project() -> Value {
    json!({"id": 3, "teamId": 1, "teamName": "Core", "teamRef": "core", "key": "ANV", "ref": "core.ANV",
           "name": "Anvil", "description": "", "role": "member", "isFavorite": false, "isHidden": false,
           "archivedAt": null, "createdAt": "2026-12-01T10:00:00.000Z"})
}

fn other() -> Value {
    json!({"id": 4, "teamId": 1, "teamName": "Core", "teamRef": "core", "key": "OPS", "ref": "core.OPS",
           "name": "Operations", "description": "", "role": "member", "isFavorite": false, "isHidden": false,
           "archivedAt": null, "createdAt": "2026-12-01T10:00:00.000Z"})
}

/// A fake itsaplan: the URL and the markers.
async fn fake() -> (String, Revs) {
    let revs: Revs = Arc::new(Mutex::new(HashMap::from([
        ("board:3".to_owned(), "1".to_owned()),
        ("issue:12".to_owned(), "1".to_owned()),
    ])));
    let router = Router::new()
        .route(
            "/me",
            get(|h: HeaderMap| async move {
                guarded(h, json!({"authenticated": true, "user": {
                    "id": "u-1", "name": "Rae Holt", "email": "rae@example.test", "emailVerified": true,
                    "timezone": "UTC", "isAgent": false}}))
            }),
        )
        .route(
            "/projects",
            get(|h: HeaderMap| async move { guarded(h, json!([project(), other()])) }),
        )
        .route(
            "/projects/{r}",
            get(|h: HeaderMap, UrlPath(r): UrlPath<String>| async move {
                if r != "core.ANV" {
                    return (StatusCode::NOT_FOUND, Json(json!({"error": "Project not found"}))).into_response();
                }
                guarded(h, json!({"project": project(),
                    "columns": [
                        {"id": 10, "projectId": 3, "name": "Backlog", "stateType": "backlog", "color": "#888", "position": 0},
                        {"id": 11, "projectId": 3, "name": "In progress", "stateType": "started", "color": "#08f", "position": 1},
                        {"id": 12, "projectId": 3, "name": "Done", "stateType": "completed", "color": "#0a0", "position": 2}],
                    "issueTypes": [], "labels": [], "labelGroups": [], "customFields": [], "issueTemplates": [],
                    "assignees": [{"userId": "u-1", "name": "Rae Holt", "email": "rae@example.test", "kind": "member",
                                   "canReadWorkItems": true, "canAssign": true}],
                    "viewer": {"role": "member", "via": "project"}, "permissions": {}, "sharingEnabled": false}))
            }),
        )
        .route(
            "/projects/{r}/issues",
            get(|h: HeaderMap| async move {
                guarded(h, json!([
                    {"id": 12, "sequenceNumber": 12, "identifier": "ANV-12", "title": "Sign in with an API key",
                     "position": 0, "columnId": 11, "column": {"name": "In progress", "stateType": "started", "color": "#08f"},
                     "assigneeUserId": "u-1", "assignee": {"name": "Rae Holt"}, "labelIds": [], "archived": false,
                     "loggedMinutes": 0, "createdAt": "2026-12-02T10:00:00.000Z", "updatedAt": "2026-12-02T10:00:00.000Z",
                     "statusSince": "2026-12-02T10:00:00.000Z"},
                    {"id": 13, "sequenceNumber": 13, "identifier": "ANV-13", "title": "Read the board",
                     "position": 1, "columnId": 10, "column": {"name": "Backlog", "stateType": "backlog", "color": "#888"},
                     "assigneeUserId": null, "assignee": null, "labelIds": [], "archived": false, "loggedMinutes": 0,
                     "createdAt": "2026-12-02T10:00:00.000Z", "updatedAt": "2026-12-02T10:00:00.000Z",
                     "statusSince": "2026-12-02T10:00:00.000Z"}]))
            }),
        )
        .route(
            "/issues/{id}",
            get(|h: HeaderMap| async move {
                guarded(h, json!({"id": 12, "projectId": 3, "sequenceNumber": 12, "identifier": "ANV-12",
                    "title": "Sign in with an API key", "description": "Use **x-api-key**.",
                    "columnId": 11, "parentId": null, "assigneeUserId": "u-1", "labelIds": [], "fieldValues": [],
                    "loggedMinutes": 0, "position": 0, "createdAt": "2026-12-02T10:00:00.000Z",
                    "updatedAt": "2026-12-02T10:00:00.000Z", "statusSince": "2026-12-02T10:00:00.000Z",
                    "shareExtended": false, "fields": [], "links": [], "watchers": [], "ancestors": [], "development": [],
                    "subtasks": [{"id": 14, "sequenceNumber": 14, "identifier": "ANV-14", "title": "Store the key",
                                  "columnId": 12, "assigneeUserId": "u-1", "archived": false}],
                    "checklists": [{"id": 1, "title": "Done when", "position": 0, "items": [
                        {"id": 1, "content": "Key checked with /me", "done": true, "position": 0},
                        {"id": 2, "content": "Key never logged", "done": false, "position": 1}]}]}))
            }),
        )
        .route(
            "/issues/{id}/feed",
            get(|h: HeaderMap| async move {
                guarded(h, json!({"items": [
                    {"id": 2, "issueId": 12, "kind": "comment", "actorName": "Rae Holt", "body": "Looks *right*.",
                     "payload": {}, "createdAt": "2026-12-03T09:00:00.000Z", "reactions": []},
                    {"id": 1, "issueId": 12, "kind": "activity", "actorName": "Rae Holt", "action": "moved to In progress",
                     "payload": {}, "createdAt": "2026-12-02T11:00:00.000Z", "reactions": []}],
                    "nextCursor": null}))
            }),
        )
        .route(
            "/projects/{r}/documents",
            get(|h: HeaderMap| async move {
                guarded(h, json!([{"id": 5, "projectId": 3, "title": "Release notes", "metadata": {}, "fullWidth": false,
                    "isPrivate": false, "visibility": "public", "isLocked": false, "isPinned": false, "isFavorite": false,
                    "position": 0, "version": 4, "createdAt": "2026-12-01T10:00:00.000Z", "updatedAt": "2026-12-01T10:00:00.000Z"}]))
            }),
        )
        .route(
            "/projects/{r}/documents/{id}",
            get(|h: HeaderMap| async move {
                guarded(h, json!({"id": 5, "projectId": 3, "title": "Release notes", "metadata": {}, "fullWidth": false,
                    "isPrivate": false, "visibility": "public", "isLocked": false, "isPinned": false, "isFavorite": false,
                    "position": 0, "version": 4, "createdAt": "2026-12-01T10:00:00.000Z",
                    "updatedAt": "2026-12-01T10:00:00.000Z", "memberIds": [], "content": "# Notes\n\nShipped **sign-in**.",
                    "contentJson": null, "shareIncludeChildren": false, "shareIncludeIssues": false}))
            }),
        )
        .route(
            "/projects/{r}/documents/for-issue/{id}",
            get(|h: HeaderMap| async move {
                guarded(h, json!([{"documentId": 5, "title": "Release notes", "isPrivate": false, "archived": false,
                                   "createdAt": "2026-12-01T10:00:00.000Z"}]))
            }),
        )
        .route(
            "/projects/{r}/initiatives",
            get(|h: HeaderMap| async move {
                guarded(h, json!({"items": [{"id": 7, "projectId": 3, "title": "Workflow into Anvil", "description": "",
                    "status": "active", "position": 0, "createdAt": "2026-12-01T10:00:00.000Z",
                    "updatedAt": "2026-12-01T10:00:00.000Z", "labelIds": [],
                    "progress": {"completed": 1, "canceled": 0, "total": 3}, "favorite": false}],
                    "total": 1, "page": 1, "pageSize": 100}))
            }),
        )
        .route(
            "/projects/{r}/cycles",
            get(|h: HeaderMap| async move {
                guarded(h, json!([{"id": 8, "projectId": 3, "name": "Week 50", "goal": "", "startDate": "2026-12-07",
                    "endDate": "2026-12-13", "status": "active", "createdAt": "2026-12-01T10:00:00.000Z",
                    "updatedAt": "2026-12-01T10:00:00.000Z", "progress": {"completed": 0, "canceled": 0, "total": 2}}]))
            }),
        )
        .route(
            "/projects/{r}/repositories",
            get(|h: HeaderMap, UrlPath(r): UrlPath<String>| async move {
                let repos = if r == "core.ANV" {
                    json!([{"id": 1, "provider": "forgejo", "baseUrl": "https://git.example.test",
                            "fullName": "rh/anvil", "webUrl": "https://git.example.test/rh/anvil"}])
                } else {
                    json!([])
                };
                guarded(h, repos)
            }),
        )
        .route(
            "/sync/rev",
            get(
                |h: HeaderMap, State(revs): State<Revs>, Query(q): Query<HashMap<String, String>>| async move {
                    let revs = revs.lock().unwrap();
                    let out: serde_json::Map<String, Value> = q
                        .get("scopes")
                        .map(|s| s.split(',').collect::<Vec<_>>())
                        .unwrap_or_default()
                        .into_iter()
                        .map(|s| (s.to_owned(), json!(revs.get(s).cloned().unwrap_or("0".into()))))
                        .collect();
                    guarded(h, json!({"revs": out}))
                },
            ),
        )
        .with_state(revs.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, revs)
}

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
    let (url, _) = fake().await;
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
    let (url, _) = fake().await;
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
    let (url, _) = fake().await;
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
    let (url, _) = fake().await;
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
    let (url, revs) = fake().await;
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
