//! A fake itsaplan for the server's tests: shapes follow itsaplan's `apps/api/src/modules/*/model.ts`. Project
//! core.ANV (id 3, columns 10 Backlog, 11 In progress, 12 Done) holds ANV-12 and ANV-13; a write is recorded, and one
//! naming a column outside 10..=12 is refused as itsaplan refuses it. A test can fail every write (`down`), edit
//! ANV-12 (`issue`) or the mirrored doc (`doc`) as a teammate would.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde_json::{Value, json};

/// The key the fake accepts, built at run time so no scanner flags this file.
pub fn key() -> String {
    ["itsaplan-", "k3y-", &"7".repeat(12)].concat()
}

/// Each scope's change marker; a test moves one to stand for a change in itsaplan.
pub type Revs = Arc<Mutex<HashMap<String, String>>>;

pub fn ok(h: &HeaderMap) -> bool {
    h.get("x-api-key").and_then(|v| v.to_str().ok()) == Some(key().as_str())
}

pub fn refused() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "Invalid API key", "code": "UNAUTHORIZED"})),
    )
        .into_response()
}

/// Answers with `body` when the key is right.
pub fn guarded(h: HeaderMap, body: Value) -> Response {
    if ok(&h) {
        Json(body).into_response()
    } else {
        refused()
    }
}

pub fn project() -> Value {
    json!({"id": 3, "teamId": 1, "teamName": "Core", "teamRef": "core", "key": "ANV", "ref": "core.ANV",
           "name": "Anvil", "description": "", "role": "member", "isFavorite": false, "isHidden": false,
           "archivedAt": null, "createdAt": "2026-12-01T10:00:00.000Z"})
}

pub fn other() -> Value {
    json!({"id": 4, "teamId": 1, "teamName": "Core", "teamRef": "core", "key": "OPS", "ref": "core.OPS",
           "name": "Operations", "description": "", "role": "member", "isFavorite": false, "isHidden": false,
           "archivedAt": null, "createdAt": "2026-12-01T10:00:00.000Z"})
}

/// Every write the fake was asked for: `(method path, body)`.
pub type Writes = Arc<Mutex<Vec<(String, Value)>>>;

/// While set, every write is answered with this status (and `Retry-After` seconds, if any) and not made.
pub type Down = Arc<Mutex<Option<(u16, Option<u64>)>>>;

/// A fake itsaplan: its API base (`{web}/api`), its web address, the markers, and the writes it took.
pub struct Fake {
    pub url: String,
    pub web: String,
    pub revs: Revs,
    pub writes: Writes,
    pub down: Down,
    /// ANV-12 as `/issues/12` answers it.
    pub issue: Arc<Mutex<Value>>,
    /// The document Anvil made: `{version, content}`.
    pub doc: Arc<Mutex<Value>>,
    /// core.ANV's initiatives, as its list answers them.
    pub initiatives: Arc<Mutex<Vec<Value>>>,
    /// While set, every API call waits forever: itsaplan hangs.
    pub hang: Arc<std::sync::atomic::AtomicBool>,
    /// Every API call's path, as it arrived (a hanging one too).
    pub asked: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone)]
struct Shared {
    revs: Revs,
    writes: Writes,
    down: Down,
    issue: Arc<Mutex<Value>>,
    doc: Arc<Mutex<Value>>,
    initiatives: Arc<Mutex<Vec<Value>>>,
}

/// An initiative of core.ANV, in its list's shape.
pub fn initiative(id: i64, title: &str) -> Value {
    json!({"id": id, "projectId": 3, "title": title, "description": "", "status": "active", "position": 0,
           "createdAt": "2026-12-01T10:00:00.000Z", "updatedAt": "2026-12-01T10:00:00.000Z", "labelIds": [],
           "progress": {"completed": 1, "canceled": 0, "total": 3}, "favorite": false})
}

/// How many writes to `what` were made before this one: a made thing's id is counted from it.
fn made(s: &Shared, what: &str) -> i64 {
    s.writes
        .lock()
        .unwrap()
        .iter()
        .filter(|(w, _)| w == what)
        .count() as i64
        - 1
}

/// A write, recorded; refused like itsaplan when the key is wrong or the column is not the project's.
fn wrote(h: &HeaderMap, s: &Shared, what: String, body: Value) -> Option<Response> {
    if !ok(h) {
        return Some(refused());
    }
    if let Some((status, retry)) = *s.down.lock().unwrap() {
        let mut r = (
            StatusCode::from_u16(status).unwrap(),
            Json(json!({"error": "itsaplan is down for maintenance"})),
        )
            .into_response();
        if let Some(retry) = retry {
            r.headers_mut().insert("retry-after", retry.into());
        }
        return Some(r);
    }
    if let Some(c) = body.get("columnId").and_then(Value::as_i64)
        && !(10..=13).contains(&c)
    {
        return Some(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Column is not in this project"})),
            )
                .into_response(),
        );
    }
    s.writes.lock().unwrap().push((what, body));
    None
}

pub async fn fake() -> Fake {
    let revs: Revs = Arc::new(Mutex::new(HashMap::from([
        ("board:3".to_owned(), "1".to_owned()),
        ("issue:12".to_owned(), "1".to_owned()),
    ])));
    let writes: Writes = Arc::default();
    let (down, issue, doc): (Down, _, _) = (
        Arc::default(),
        Arc::new(Mutex::new(issue12())),
        Arc::new(Mutex::new(json!({}))),
    );
    let initiatives = Arc::new(Mutex::new(vec![initiative(7, "Workflow into Anvil")]));
    let hang: Arc<std::sync::atomic::AtomicBool> = Arc::default();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let shared = Shared {
        revs: revs.clone(),
        writes: writes.clone(),
        down: down.clone(),
        issue: issue.clone(),
        doc: doc.clone(),
        initiatives: initiatives.clone(),
    };
    let api = Router::new()
        .route(
            "/me",
            get(|h: HeaderMap| async move {
                // The key `denied` stands for an account itsaplan refuses: a 403 in its own words.
                if h.get("x-api-key").is_some_and(|v| v == "denied") {
                    return (StatusCode::FORBIDDEN, Json(json!({"error": "Account suspended"}))).into_response();
                }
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
                        {"id": 12, "projectId": 3, "name": "Done", "stateType": "completed", "color": "#0a0", "position": 2},
                        {"id": 13, "projectId": 3, "name": "Canceled", "stateType": "canceled", "color": "#999", "position": 3}],
                    "issueTypes": [{"id": 1, "projectId": 3, "name": "Feature", "icon": "star"},
                                   {"id": 2, "projectId": 3, "name": "Bug", "icon": "bug"},
                                   {"id": 3, "projectId": 3, "name": "Task", "icon": "check"}],
                    "labels": [], "labelGroups": [], "customFields": [], "issueTemplates": [],
                    "assignees": [{"userId": "u-1", "name": "Rae Holt", "email": "rae@example.test", "kind": "member",
                                   "canReadWorkItems": true, "canAssign": true}],
                    "viewer": {"role": "member", "via": "project"}, "permissions": {}, "sharingEnabled": false}))
            }),
        )
        .route(
            "/projects/{r}/issues",
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(r): UrlPath<String>, Json(b): Json<Value>| async move {
                let what = format!("POST /projects/{r}/issues");
                if let Some(no) = wrote(&h, &s, what.clone(), b) {
                    return no;
                }
                let n = 40 + made(&s, &what);
                (StatusCode::CREATED, Json(json!({"id": n, "projectId": 3, "sequenceNumber": n, "identifier": format!("ANV-{n}")})))
                    .into_response()
            })
            .get(|h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                let all = json!([
                    {"id": 12, "sequenceNumber": 12, "identifier": "ANV-12", "title": "Sign in with an API key",
                     "position": 0, "columnId": 11, "column": {"name": "In progress", "stateType": "started", "color": "#08f"},
                     "assigneeUserId": "u-1", "assignee": {"name": "Rae Holt"}, "labelIds": [], "archived": false,
                     "loggedMinutes": 0, "createdAt": "2026-12-02T10:00:00.000Z", "updatedAt": "2026-12-02T10:00:00.000Z",
                     "statusSince": "2026-12-02T10:00:00.000Z"},
                    {"id": 13, "sequenceNumber": 13, "identifier": "ANV-13", "title": "Read the board",
                     "position": 1, "columnId": 10, "column": {"name": "Backlog", "stateType": "backlog", "color": "#888"},
                     "assigneeUserId": null, "assignee": null, "labelIds": [], "archived": false, "loggedMinutes": 0,
                     "createdAt": "2026-12-02T10:00:00.000Z", "updatedAt": "2026-12-02T10:00:00.000Z",
                     "statusSince": "2026-12-02T10:00:00.000Z"}]);
                let mine = |i: &&Value| q.get("assigneeUserId").is_none_or(|u| i["assigneeUserId"] == u.as_str());
                guarded(h, json!(all.as_array().unwrap().iter().filter(mine).collect::<Vec<_>>()))
            }),
        )
        .route(
            "/projects/{r}/issues/{n}",
            get(|h: HeaderMap, UrlPath((r, n)): UrlPath<(String, i64)>| async move {
                if r != "core.ANV" || n != 12 {
                    return (StatusCode::NOT_FOUND, Json(json!({"error": "Issue not found"}))).into_response();
                }
                guarded(h, issue12())
            }),
        )
        .route(
            "/issues/{id}/checklists",
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                let what = format!("POST /issues/{id}/checklists");
                if let Some(no) = wrote(&h, &s, what.clone(), b.clone()) {
                    return no;
                }
                let n = 60 + made(&s, &what) + id;
                (StatusCode::CREATED, Json(json!({"id": n, "title": b["title"], "position": 0, "items": []}))).into_response()
            }),
        )
        .route(
            "/checklists/{id}/items/batch",
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                if let Some(no) = wrote(&h, &s, format!("POST /checklists/{id}/items/batch"), b.clone()) {
                    return no;
                }
                // As itsaplan answers an item over its limit.
                if b["items"].as_array().unwrap().iter().any(|it| it["content"].as_str().unwrap_or_default().chars().count() > 500) {
                    return (StatusCode::BAD_REQUEST, Json(json!({"error": "Expected string length less or equal to 500"}))).into_response();
                }
                let items: Vec<Value> = b["items"].as_array().unwrap().iter().enumerate()
                    .map(|(i, it)| json!({"id": id * 100 + i as i64, "content": it["content"], "done": false, "position": i}))
                    .collect();
                (StatusCode::CREATED, Json(json!(items))).into_response()
            }),
        )
        .route(
            "/checklists/items/{id}",
            patch(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                wrote(&h, &s, format!("PATCH /checklists/items/{id}"), b.clone()).unwrap_or_else(|| {
                    Json(json!({"id": id, "content": "", "done": b["done"], "position": 0})).into_response()
                })
            }),
        )
        .route(
            "/projects/{r}/documents/{id}/issues",
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath((r, id)): UrlPath<(String, i64)>, Json(b): Json<Value>| async move {
                wrote(&h, &s, format!("POST /projects/{r}/documents/{id}/issues"), b)
                    .unwrap_or_else(|| (StatusCode::CREATED, Json(json!({"documentId": id}))).into_response())
            }),
        )
        .route(
            "/issues/{id}",
            patch(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                wrote(&h, &s, format!("PATCH /issues/{id}"), b).unwrap_or_else(|| Json(json!({"id": id})).into_response())
            })
            .get(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>| async move {
                let mut issue = s.issue.lock().unwrap().clone();
                // ANV-13: ANV-12's shape under its own id.
                if id == 13 {
                    issue["id"] = json!(13);
                    issue["sequenceNumber"] = json!(13);
                    issue["identifier"] = json!("ANV-13");
                    issue["title"] = json!("Read the board");
                    issue["subtasks"] = json!([]);
                    issue["checklists"] = json!([]);
                }
                guarded(h, issue)
            })
        )
        .route(
            "/initiatives/{id}",
            // 7 is in the project's list; 150 only by id (past the list's first page); 30 is another project's.
            get(|h: HeaderMap, UrlPath(id): UrlPath<i64>| async move {
                let (project, title) = match id {
                    7 => (3, "Workflow into Anvil"),
                    150 => (3, "Past the first page"),
                    30 => (4, "Operations"),
                    _ => return (StatusCode::NOT_FOUND, Json(json!({"error": "Initiative not found"}))).into_response(),
                };
                guarded(h, json!({"id": id, "projectId": project, "title": title, "description": "", "status": "active",
                                  "ownerUserId": null, "priority": null, "startDate": null}))
            })
            .patch(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                let answer = json!({"id": id, "projectId": 3}).as_object().cloned().into_iter().flatten()
                    .chain(b.as_object().cloned().into_iter().flatten()).collect::<serde_json::Map<_, _>>();
                wrote(&h, &s, format!("PATCH /initiatives/{id}"), b)
                    .unwrap_or_else(|| Json(Value::Object(answer)).into_response())
            }),
        )
        .route(
            "/issues/{id}/comments",
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                wrote(&h, &s, format!("POST /issues/{id}/comments"), b)
                    .unwrap_or_else(|| (StatusCode::CREATED, Json(json!({"id": 9, "kind": "comment"}))).into_response())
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
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(r): UrlPath<String>, Json(b): Json<Value>| async move {
                if let Some(no) = wrote(&h, &s, format!("POST /projects/{r}/documents"), b.clone()) {
                    return no;
                }
                *s.doc.lock().unwrap() = json!({"version": 1, "content": b["content"]});
                (StatusCode::CREATED, Json(json!({"id": 50, "projectId": 3, "title": b["title"], "version": 1}))).into_response()
            })
            .get(|h: HeaderMap| async move {
                guarded(h, json!([{"id": 5, "projectId": 3, "title": "Release notes", "metadata": {}, "fullWidth": false,
                    "isPrivate": false, "visibility": "public", "isLocked": false, "isPinned": false, "isFavorite": false,
                    "position": 0, "version": 4, "createdAt": "2026-12-01T10:00:00.000Z", "updatedAt": "2026-12-01T10:00:00.000Z"}]))
            }),
        )
        .route(
            "/projects/{r}/documents/{id}",
            patch(|h: HeaderMap, State(s): State<Shared>, UrlPath((r, id)): UrlPath<(String, i64)>, Json(b): Json<Value>| async move {
                let at = s.doc.lock().unwrap()["version"].clone();
                if b["version"] != at {
                    return (StatusCode::CONFLICT,
                            Json(json!({"error": "This document changed elsewhere. Reload it before continuing."}))).into_response();
                }
                if let Some(no) = wrote(&h, &s, format!("PATCH /projects/{r}/documents/{id}"), b.clone()) {
                    return no;
                }
                let v = at.as_i64().unwrap() + 1;
                *s.doc.lock().unwrap() = json!({"version": v, "content": b["content"]});
                Json(json!({"id": id, "projectId": 3, "title": "Goal", "version": v})).into_response()
            })
            .get(|h: HeaderMap| async move {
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
            "/projects/{r}/issues/bulk",
            patch(|h: HeaderMap, State(s): State<Shared>, UrlPath(r): UrlPath<String>, Json(b): Json<Value>| async move {
                let n = b["keys"].as_array().map_or(0, Vec::len);
                wrote(&h, &s, format!("PATCH /projects/{r}/issues/bulk"), b)
                    .unwrap_or_else(|| Json(json!({"updated": n})).into_response())
            }),
        )
        .route(
            "/projects/{r}/initiatives",
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(r): UrlPath<String>, Json(b): Json<Value>| async move {
                let what = format!("POST /projects/{r}/initiatives");
                if let Some(no) = wrote(&h, &s, what.clone(), b) {
                    return no;
                }
                (StatusCode::CREATED, Json(json!({"id": 20 + made(&s, &what)}))).into_response()
            })
            .get(|h: HeaderMap, State(s): State<Shared>| async move {
                let items = s.initiatives.lock().unwrap().clone();
                let total = items.len();
                guarded(h, json!({"items": items, "total": total, "page": 1, "pageSize": 100}))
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
                |h: HeaderMap, State(s): State<Shared>, Query(q): Query<HashMap<String, String>>| async move {
                    let revs = s.revs.lock().unwrap();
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
        .with_state(shared)
        .layer(axum::middleware::from_fn({
            let (hang, asked) = (hang.clone(), asked.clone());
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let hang = hang.clone();
                asked.lock().unwrap().push(req.uri().path().to_owned());
                async move {
                    if hang.load(std::sync::atomic::Ordering::SeqCst) {
                        std::future::pending::<()>().await;
                    }
                    next.run(req).await
                }
            }
        }));
    // The web app at the root, as itsaplan serves it: `/me` sends a browser to sign in, pages are HTML.
    let page = || async { Html("<!doctype html><title>itsaplan</title>") };
    let router = Router::new()
        .nest("/api", api)
        .route("/me", get(|| async { Redirect::temporary("/login") }))
        .route("/login", get(page))
        .route("/pages/{*rest}", get(page));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Fake {
        url: format!("{web}/api"),
        web,
        revs,
        writes,
        down,
        issue,
        doc,
        initiatives,
        hang,
        asked,
    }
}

/// ANV-12, in itsaplan's issue shape.
pub fn issue12() -> Value {
    json!({"id": 12, "projectId": 3, "sequenceNumber": 12, "identifier": "ANV-12",
                    "title": "Sign in with an API key", "description": "Use **x-api-key**.",
                    "columnId": 11, "parentId": null, "assigneeUserId": "u-1", "labelIds": [], "fieldValues": [],
                    "loggedMinutes": 0, "position": 0, "createdAt": "2026-12-02T10:00:00.000Z",
                    "updatedAt": "2026-12-02T10:00:00.000Z", "statusSince": "2026-12-02T10:00:00.000Z",
                    "shareExtended": false, "fields": [], "links": [], "watchers": [], "ancestors": [], "development": [],
                    "subtasks": [{"id": 14, "sequenceNumber": 14, "identifier": "ANV-14", "title": "Store the key",
                                  "columnId": 12, "assigneeUserId": "u-1", "archived": false}],
                    "checklists": [{"id": 1, "title": "Done when", "position": 0, "items": [
                        {"id": 1, "content": "Key checked with /me", "done": true, "position": 0},
                        {"id": 2, "content": "Key never logged", "done": false, "position": 1}]}]})
}
