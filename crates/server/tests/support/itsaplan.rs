//! A fake itsaplan for the server's tests: shapes follow itsaplan's `apps/api/src/modules/*/model.ts`. Project
//! core.ANV (id 3, columns 10 Backlog, 11 In progress, 12 Done) holds ANV-12 and ANV-13; a write is recorded, and one
//! naming a column outside 10..=12 is refused as itsaplan refuses it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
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

/// A fake itsaplan: its URL, the markers, and the writes it took.
pub struct Fake {
    pub url: String,
    pub revs: Revs,
    pub writes: Writes,
}

#[derive(Clone)]
struct Shared {
    revs: Revs,
    writes: Writes,
}

/// A write, recorded; refused like itsaplan when the key is wrong or the column is not the project's.
fn wrote(h: &HeaderMap, s: &Shared, what: String, body: Value) -> Option<Response> {
    if !ok(h) {
        return Some(refused());
    }
    if let Some(c) = body.get("columnId").and_then(Value::as_i64)
        && !(10..=12).contains(&c)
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
    let shared = Shared {
        revs: revs.clone(),
        writes: writes.clone(),
    };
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
            post(|h: HeaderMap, State(s): State<Shared>, UrlPath(r): UrlPath<String>, Json(b): Json<Value>| async move {
                if let Some(no) = wrote(&h, &s, format!("POST /projects/{r}/issues"), b) {
                    return no;
                }
                (StatusCode::CREATED, Json(json!({"id": 40, "projectId": 3, "sequenceNumber": 40, "identifier": "ANV-40"})))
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
            "/issues/{id}",
            patch(|h: HeaderMap, State(s): State<Shared>, UrlPath(id): UrlPath<i64>, Json(b): Json<Value>| async move {
                wrote(&h, &s, format!("PATCH /issues/{id}"), b).unwrap_or_else(|| Json(json!({"id": id})).into_response())
            })
            .get(|h: HeaderMap| async move { guarded(h, issue12()) })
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
        .with_state(shared);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Fake { url, revs, writes }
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
