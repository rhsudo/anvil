//! A stateful mock Forgejo for queue tests: PRs, reviews, comments and statuses held in memory, every request
//! recorded so tests can count reads. Only the endpoints `host.rs` calls exist.
#![allow(dead_code)]

pub mod container;
pub mod goals;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::Method;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

pub const TOKEN: &str = "queue-token-1";
pub const LOGIN: &str = "me";

#[derive(Default)]
pub struct Forge {
    /// Forgejo `PullRequest` JSON, keyed by `owner/name#n`.
    pub prs: Vec<Value>,
    pub reviews: HashMap<String, Vec<Value>>,
    pub comments: HashMap<String, Vec<Value>>,
    /// Issue timelines (`/issues/{n}/timeline`) and PR commits (`/pulls/{n}/commits`) by `owner/name#n`.
    pub timeline: HashMap<String, Vec<Value>>,
    pub commits: HashMap<String, Vec<Value>>,
    /// Commit diffs (`/git/commits/{sha}.diff`) by sha.
    pub commit_diffs: HashMap<String, String>,
    /// Commit statuses by head SHA.
    pub statuses: HashMap<String, Vec<Value>>,
    /// A commit with no statuses has one passing check (a goal's PR whose CI is green).
    pub green: bool,
    /// Actions runs (`ActionRun` JSON) by head SHA; their jobs (`ActionRunJob` JSON, with `steps`) by run id.
    pub runs: HashMap<String, Vec<Value>>,
    pub jobs: HashMap<i64, Vec<Value>>,
    /// Job logs by `job:attempt`.
    pub job_logs: HashMap<String, String>,
    /// A job's rerun starts its next attempt at once, as Forgejo does; else the call is only recorded.
    pub rerun_starts: bool,
    /// Which PRs each search returns, by search flag (`created`, `assigned`, `review_requested`).
    pub search: HashMap<&'static str, Vec<String>>,
    /// Branch JSON by `owner/name:branch`; a missing branch answers 404, which Anvil reads as unprotected.
    pub branches: HashMap<String, Value>,
    /// Branch protection JSON by `owner/name:rule`; a missing rule answers 404.
    pub protections: HashMap<String, Value>,
    /// How many commits each `/compare/{basehead}` holds, by `owner/name:basehead`; a missing one answers 404.
    pub compares: HashMap<String, i64>,
    /// The commits themselves (`Commit` JSON, with `parents`), by the same key; answered before `compares`.
    pub compare_commits: HashMap<String, Vec<Value>>,
    /// Whole diffs (`/pulls/{n}.diff`) by `owner/name#n`.
    pub diffs: HashMap<String, String>,
    /// File texts (`/raw/{path}?ref=`) by `sha:path`.
    pub files: HashMap<String, String>,
    /// Each raw read as `sha:path`, in order.
    pub reads: Vec<String>,
    /// Paths requested, in order.
    pub calls: Vec<String>,
    /// Code comments (`PullReviewComment` JSON) by review id.
    pub review_comments: HashMap<i64, Vec<Value>>,
    /// Each write: its path and JSON body, in order. A posted review is also added to `reviews` and
    /// `review_comments`, as Forgejo would.
    pub posts: Vec<(String, Value)>,
    /// Repository JSON by `owner/name` (G11); absent answers a writable repository allowing merge commits.
    pub repos: HashMap<String, Value>,
    /// Labels and open milestones by `owner/name`; reviewer and assignee candidates for every repository.
    pub labels: HashMap<String, Vec<Value>>,
    pub milestones: HashMap<String, Vec<Value>>,
    pub people: Vec<String>,
    /// PR writes (G11) as `METHOD path` with the JSON body (`null` when none), in order; applied to `prs` as Forgejo
    /// would.
    pub writes: Vec<(String, Value)>,
    /// `/swagger.v1.json`, the list of API calls it serves; none: 404.
    pub api_list: Option<Value>,
    /// `METHOD path` Forgejo refuses, with its status and message.
    pub refuse: HashMap<String, (u16, String)>,
    /// `METHOD path` that moves the PR's head to this SHA, also when refused (a write Forgejo did though its answer
    /// said otherwise), after this many milliseconds: 0 before answering, more for work that lands after the answer.
    pub moves_head: HashMap<String, (String, u64)>,
    /// `METHOD path` in `refuse` that is still carried out, as Forgejo would, before the refusal is answered.
    pub done_anyway: std::collections::HashSet<String>,
    /// How long a PR's read (`/pulls/{n}`) takes to answer, in milliseconds (a Forgejo that hangs).
    pub slow_pull_ms: u64,
    /// The same for a write to a PR (its edit, its merge).
    pub slow_write_ms: u64,
}

pub type Shared = Arc<Mutex<Forge>>;

impl Forge {
    /// The statuses at `sha`: with `green` and none set, one passing check.
    pub fn statuses_at(&self, sha: &str) -> Vec<Value> {
        match self.statuses.get(sha) {
            Some(s) => s.clone(),
            None if self.green => vec![status(sha, "ci", "success")],
            None => vec![],
        }
    }
}

/// A commit status as Forgejo lists it.
pub fn status(sha: &str, context: &str, state: &str) -> Value {
    json!({"id": 1, "context": context, "status": state, "state": state, "sha": sha,
           "description": "", "target_url": "", "created_at": "2026-12-12T00:00:00Z",
           "updated_at": "2026-12-12T00:00:00Z"})
}

pub fn key(repo: &str, n: u64) -> String {
    format!("{repo}#{n}")
}

/// A commit on a branch as Forgejo's commit list returns it.
pub fn commit(base: &str, repo: &str, sha: &str, message: &str) -> Value {
    json!({"sha": sha, "html_url": format!("{base}/{repo}/commit/{sha}"), "commit": {"message": message}})
}

/// A Forgejo PR as the API returns it.
pub fn pr(base: &str, repo: &str, n: u64, author: &str, updated_at: &str, head: &str) -> Value {
    let (owner, name) = repo.split_once('/').unwrap();
    let repository =
        json!({"full_name": repo, "name": name, "owner": {"login": owner}, "archived": false});
    json!({
        "number": n,
        "html_url": format!("{base}/{repo}/pulls/{n}"),
        "title": format!("Change {n}"),
        "body": "Intent",
        "user": {"login": author},
        "state": "open",
        "merged": false,
        "draft": false,
        "mergeable": true,
        "created_at": "2026-11-01T09:00:00Z",
        "updated_at": updated_at,
        "labels": [],
        "requested_reviewers": [],
        "assignees": [],
        "comments": 0,
        "review_comments": 0,
        "additions": 3,
        "deletions": 1,
        "changed_files": 1,
        "base": {"ref": "main", "sha": "base-sha", "repo": repository},
        "head": {"ref": format!("branch-{n}"), "sha": head, "repo": repository},
    })
}

fn find(f: &Forge, repo: &str, n: u64) -> Option<Value> {
    f.prs
        .iter()
        .find(|p| p["number"] == n && p["base"]["repo"]["full_name"] == repo)
        .cloned()
}

fn list(items: Vec<Value>) -> Response {
    let count = items.len().to_string();
    ([("x-total-count", count)], Json(Value::Array(items))).into_response()
}

fn authorized(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("token {TOKEN}"))
}

async fn record(State(forge): State<Shared>, h: HeaderMap, uri: Uri) -> Option<Response> {
    forge.lock().unwrap().calls.push(uri.path().to_string());
    // The list of API calls is public.
    (!authorized(&h) && uri.path() != "/swagger.v1.json").then(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"message": "bad token"})),
        )
            .into_response()
    })
}

/// A PR write (G11), recorded in `writes` and applied as Forgejo would.
async fn write(
    State(forge): State<Shared>,
    method: Method,
    uri: Uri,
    body: axum::body::Bytes,
) -> Response {
    let path = uri.path().to_string();
    let call = format!("{method} {path}");
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let slow = forge.lock().unwrap().slow_write_ms;
    tokio::time::sleep(std::time::Duration::from_millis(slow)).await;
    let mut f = forge.lock().unwrap();
    f.writes.push((call.clone(), body.clone()));
    if let Some((sha, after_ms)) = f.moves_head.get(&call).cloned() {
        let segs: Vec<&str> = path
            .trim_start_matches("/api/v1/repos/")
            .split('/')
            .collect();
        let (repo, n) = (
            format!("{}/{}", segs[0], segs[1]),
            segs[3].parse::<u64>().unwrap_or(0),
        );
        let shared = forge.clone();
        let mv = move |f: &mut Forge| {
            if let Some(p) = f
                .prs
                .iter_mut()
                .find(|p| p["number"] == n && p["base"]["repo"]["full_name"] == repo.as_str())
            {
                p["head"]["sha"] = json!(sha);
            }
        };
        if after_ms == 0 {
            mv(&mut f);
        } else {
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(after_ms)).await;
                mv(&mut shared.lock().unwrap());
            });
        }
    }
    let refusal = f.refuse.get(&call).cloned();
    if let Some((status, message)) = refusal.clone().filter(|_| !f.done_anyway.contains(&call)) {
        return (
            StatusCode::from_u16(status).unwrap(),
            Json(json!({"message": message})),
        )
            .into_response();
    }
    let segs: Vec<&str> = path
        .trim_start_matches("/api/v1/repos/")
        .split('/')
        .collect();
    let repo = format!("{}/{}", segs[0], segs[1]);
    if segs[2] == "branches" {
        f.branches
            .remove(&format!("{repo}:{}", segs[3..].join("/")));
        return StatusCode::NO_CONTENT.into_response();
    }
    let n: u64 = segs[3].parse().unwrap_or(0);
    let k = key(&repo, n);
    let labels = f.labels.get(&repo).cloned().unwrap_or_default();
    let milestones = f.milestones.get(&repo).cloned().unwrap_or_default();
    let mut scheduled = None;
    let mut comment = None;
    let Some(p) = f
        .prs
        .iter_mut()
        .find(|p| p["number"] == n && p["base"]["repo"]["full_name"] == repo.as_str())
    else {
        return (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response();
    };
    match (method.as_str(), segs.get(4).copied(), segs.get(5).copied()) {
        ("POST", Some("merge"), _) if body["merge_when_checks_succeed"] == true => {
            scheduled = Some("pull_scheduled_merge")
        }
        ("POST", Some("merge"), _) => {
            p["merged"] = json!(true);
            p["state"] = json!("closed");
        }
        ("DELETE", Some("merge"), _) => scheduled = Some("pull_cancel_scheduled_merge"),
        // As Forgejo's ChangeTargetBranch: only an open PR takes a new base.
        ("PATCH", None, _)
            if body["base"].is_string()
                && body["state"].as_str().or(p["state"].as_str()) != Some("open") =>
        {
            return (
                StatusCode::PRECONDITION_FAILED,
                Json(json!({"message": "Issue is closed"})),
            )
                .into_response();
        }
        ("PATCH", None, _) => {
            if body["base"].is_string() {
                p["base"]["ref"] = body["base"].clone();
            }
            for field in ["title", "body", "state", "assignees"] {
                if !body[field].is_null() {
                    p[field] = if field == "assignees" {
                        Value::Array(
                            body[field]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|l| json!({"login": l}))
                                .collect(),
                        )
                    } else {
                        body[field].clone()
                    };
                }
            }
            if let Some(t) = body["title"].as_str() {
                let t = t.to_ascii_uppercase();
                p["draft"] = json!(t.starts_with("WIP:") || t.starts_with("[WIP]"));
            }
            if let Some(id) = body["milestone"].as_i64() {
                p["milestone"] = milestones
                    .iter()
                    .find(|m| m["id"] == id)
                    .cloned()
                    .unwrap_or(Value::Null);
            }
        }
        ("POST", Some("requested_reviewers"), _) => {
            let list = p["requested_reviewers"].as_array_mut().unwrap();
            list.extend(
                body["reviewers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| json!({"login": l})),
            );
        }
        ("DELETE", Some("requested_reviewers"), _) => {
            let gone = body["reviewers"].as_array().unwrap().clone();
            p["requested_reviewers"]
                .as_array_mut()
                .unwrap()
                .retain(|u| !gone.contains(&u["login"]));
        }
        ("POST", Some("labels"), _) => {
            let ids = body["labels"].as_array().unwrap().clone();
            let list = p["labels"].as_array_mut().unwrap();
            list.extend(labels.iter().filter(|l| ids.contains(&l["id"])).cloned());
        }
        ("DELETE", Some("labels"), Some(id)) => {
            let id: i64 = id.parse().unwrap();
            p["labels"]
                .as_array_mut()
                .unwrap()
                .retain(|l| l["id"] != id);
        }
        ("POST", Some("comments"), _) => {
            comment = Some(json!({"id": 900, "body": body["body"], "user": {"login": LOGIN}}))
        }
        _ => {}
    }
    // The statuses Forgejo answers each write with; the client refuses any other.
    let mut out = match (method.as_str(), segs.get(4).copied()) {
        ("PATCH", _) => (StatusCode::CREATED, Json(p.clone())).into_response(),
        // A merge scheduled for when checks succeed is 201.
        ("POST", Some("merge")) if scheduled.is_some() => StatusCode::CREATED.into_response(),
        ("POST", Some("merge" | "update")) => StatusCode::OK.into_response(),
        ("POST", Some("requested_reviewers")) => {
            (StatusCode::CREATED, Json(json!([]))).into_response()
        }
        ("POST", Some("labels")) => Json(p["labels"].clone()).into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    };
    if let Some(t) = scheduled {
        f.timeline
            .entry(k.clone())
            .or_default()
            .push(json!({"type": t}));
    }
    if let Some(c) = comment {
        f.comments.entry(k).or_default().push(c.clone());
        out = (StatusCode::CREATED, Json(c)).into_response();
    }
    if let Some((status, message)) = refusal {
        out = (
            StatusCode::from_u16(status).unwrap(),
            Json(json!({"message": message})),
        )
            .into_response();
    }
    out
}

pub async fn start() -> (String, Shared) {
    let forge: Shared = Arc::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route(
            "/swagger.v1.json",
            get(|State(forge): State<Shared>, headers: axum::http::HeaderMap| async move {
                let mut f = forge.lock().unwrap();
                if headers.contains_key("authorization") {
                    f.calls.push("/swagger.v1.json with the token".into());
                }
                match f.api_list.clone() {
                    Some(list) => Json(list).into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }),
        )
        .route("/api/v1/user", get(|| async { Json(json!({"login": LOGIN})) }))
        .route("/api/v1/version", get(|| async { Json(json!({"version": "15.0.11+gitea-1.22.0"})) }))
        .route(
            "/api/v1/repos/issues/search",
            get(|State(forge): State<Shared>, Query(q): Query<HashMap<String, String>>| async move {
                let f = forge.lock().unwrap();
                let flag = ["created", "assigned", "review_requested", "reviewed"]
                    .into_iter()
                    .find(|k| q.get(*k).map(String::as_str) == Some("true"));
                let keys = flag.and_then(|k| f.search.get(k)).cloned().unwrap_or_default();
                // Open by default, as Anvil's searches ask; a closed search finds closed PRs.
                let state = q.get("state").cloned().unwrap_or_else(|| "open".into());
                let issues = keys
                    .iter()
                    .filter_map(|k| {
                        let (repo, n) = k.split_once('#')?;
                        let p = find(&f, repo, n.parse().ok()?)?;
                        (p["state"] == state.as_str()).then(|| json!({
                            "number": p["number"],
                            "updated_at": p["updated_at"],
                            "repository": {"full_name": repo},
                            "pull_request": {"draft": false, "merged": p["merged"]},
                        }))
                    })
                    .collect();
                list(issues)
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/pulls",
            get(|State(forge): State<Shared>, Path((o, n)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>| async move {
                let f = forge.lock().unwrap();
                let repo = format!("{o}/{n}");
                let state = q.get("state").cloned().unwrap_or_else(|| "open".into());
                list(f.prs.iter().filter(|p| p["base"]["repo"]["full_name"] == repo.as_str() && p["state"] == state.as_str()).cloned().collect())
            })
            // Group sessions' Close: recorded in `writes`, added to `prs` as Forgejo would.
            .post(|State(forge): State<Shared>, Path((o, n)): Path<(String, String)>, Json(body): Json<Value>| async move {
                let mut f = forge.lock().unwrap();
                let repo = format!("{o}/{n}");
                let call = format!("POST /api/v1/repos/{repo}/pulls");
                f.writes.push((call.clone(), body.clone()));
                if let Some((status, message)) = f.refuse.get(&call).cloned() {
                    return (StatusCode::from_u16(status).unwrap(), Json(json!({"message": message})));
                }
                let number = f.prs.len() as u64 + 1;
                let mut p = pr("http://forge.test", &repo, number, LOGIN, "2026-12-05T09:00:00Z", "head-sha");
                p["title"] = body["title"].clone();
                p["body"] = body["body"].clone();
                p["head"]["ref"] = body["head"].clone();
                p["base"]["ref"] = body["base"].clone();
                f.prs.push(p.clone());
                (StatusCode::CREATED, Json(p))
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/pulls/{n}",
            // `{n}` and `{n}.diff` share the route: the router cannot split a segment.
            get(|State(forge): State<Shared>, Path((o, r, n)): Path<(String, String, String)>| async move {
                let slow = forge.lock().unwrap().slow_pull_ms;
                tokio::time::sleep(std::time::Duration::from_millis(slow)).await;
                let f = forge.lock().unwrap();
                let repo = format!("{o}/{r}");
                let not_found = || (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response();
                if let Some(n) = n.strip_suffix(".diff") {
                    return match n.parse().ok().and_then(|n| f.diffs.get(&key(&repo, n))) {
                        Some(d) => d.clone().into_response(),
                        None => not_found(),
                    };
                }
                match n.parse().ok().and_then(|n| find(&f, &repo, n)) {
                    Some(p) => Json(p).into_response(),
                    None => not_found(),
                }
            })
            .patch(write),
        )
        .route(
            "/api/v1/repos/{owner}/{name}",
            get(|State(forge): State<Shared>, Path((o, r)): Path<(String, String)>| async move {
                let repo = format!("{o}/{r}");
                let found = forge.lock().unwrap().repos.get(&repo).cloned();
                Json(found.unwrap_or_else(|| json!({"full_name": repo, "name": r, "owner": {"login": o}, "archived": false,
                    "default_branch": "main", "permissions": {"admin": false, "push": true, "pull": true},
                    "allow_merge_commits": true, "default_merge_style": "merge"})))
            }),
        )
        .route("/api/v1/repos/{owner}/{name}/pulls/{n}/merge", post(write).delete(write))
        .route("/api/v1/repos/{owner}/{name}/pulls/{n}/update", post(write))
        .route("/api/v1/repos/{owner}/{name}/pulls/{n}/requested_reviewers", post(write).delete(write))
        .route("/api/v1/repos/{owner}/{name}/issues", post(write))
        .route("/api/v1/repos/{owner}/{name}/issues/{n}/labels", post(write))
        .route("/api/v1/repos/{owner}/{name}/issues/{n}/labels/{id}", delete(write))
        .route(
            "/api/v1/repos/{owner}/{name}/labels",
            get(|State(forge): State<Shared>, Path((o, r)): Path<(String, String)>| async move {
                list(forge.lock().unwrap().labels.get(&format!("{o}/{r}")).cloned().unwrap_or_default())
            })
            .post(|State(forge): State<Shared>, Path((o, r)): Path<(String, String)>, Json(mut body): Json<Value>| async move {
                let mut f = forge.lock().unwrap();
                f.writes.push((format!("POST /api/v1/repos/{o}/{r}/labels"), body.clone()));
                let labels = f.labels.entry(format!("{o}/{r}")).or_default();
                body["id"] = json!(100 + labels.len());
                labels.push(body.clone());
                (StatusCode::CREATED, Json(body))
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/milestones",
            get(|State(forge): State<Shared>, Path((o, r)): Path<(String, String)>| async move {
                list(forge.lock().unwrap().milestones.get(&format!("{o}/{r}")).cloned().unwrap_or_default())
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/reviewers",
            get(|State(forge): State<Shared>| async move {
                // Not paged: Forgejo sends no X-Total-Count here.
                Json(Value::Array(forge.lock().unwrap().people.iter().map(|l| json!({"login": l})).collect()))
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/assignees",
            get(|State(forge): State<Shared>| async move {
                // Not paged: Forgejo sends no X-Total-Count here.
                Json(Value::Array(forge.lock().unwrap().people.iter().map(|l| json!({"login": l})).collect()))
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/pulls/{n}/reviews",
            get(|State(forge): State<Shared>, Path((o, r, n)): Path<(String, String, u64)>| async move {
                list(forge.lock().unwrap().reviews.get(&key(&format!("{o}/{r}"), n)).cloned().unwrap_or_default())
            })
            .post(
                |State(forge): State<Shared>, Path((o, r, n)): Path<(String, String, u64)>, uri: Uri, Json(body): Json<Value>| async move {
                    let mut f = forge.lock().unwrap();
                    f.posts.push((uri.path().to_string(), body.clone()));
                    let id = 5000 + f.posts.len() as i64;
                    let event = body["event"].as_str().unwrap_or_default();
                    let state = if event == "REQUEST_CHANGES" { "REQUEST_CHANGES" } else { event };
                    let comments: Vec<Value> = body["comments"].as_array().cloned().unwrap_or_default().iter().enumerate().map(|(i, c)| json!({
                        "id": id * 10 + i as i64, "pull_request_review_id": id, "body": c["body"], "path": c["path"],
                        "position": c["new_position"], "original_position": c["old_position"], "diff_hunk": "",
                        "user": {"login": LOGIN}, "created_at": format!("2026-12-02T00:00:{:02}Z", f.posts.len()),
                    })).collect();
                    let review = json!({"id": id, "state": state, "body": body["body"], "user": {"login": LOGIN},
                        "comments_count": comments.len(), "commit_id": body["commit_id"],
                        "html_url": format!("http://forge/{o}/{r}/pulls/{n}#issuecomment-{id}"),
                        "submitted_at": "2026-12-02T00:00:00Z", "dismissed": false, "official": true});
                    f.review_comments.insert(id, comments);
                    f.reviews.entry(key(&format!("{o}/{r}"), n)).or_default().push(review.clone());
                    Json(review).into_response()
                },
            ),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/pulls/{n}/reviews/{id}/comments",
            get(|State(forge): State<Shared>, Path((_, _, _, id)): Path<(String, String, u64, i64)>| async move {
                Json(Value::Array(forge.lock().unwrap().review_comments.get(&id).cloned().unwrap_or_default())).into_response()
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/issues/{n}/timeline",
            get(|State(forge): State<Shared>, Path((o, r, n)): Path<(String, String, u64)>| async move {
                list(forge.lock().unwrap().timeline.get(&key(&format!("{o}/{r}"), n)).cloned().unwrap_or_default())
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/pulls/{n}/commits",
            get(|State(forge): State<Shared>, Path((o, r, n)): Path<(String, String, u64)>| async move {
                list(forge.lock().unwrap().commits.get(&key(&format!("{o}/{r}"), n)).cloned().unwrap_or_default())
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/issues/{n}/comments",
            get(|State(forge): State<Shared>, Path((o, r, n)): Path<(String, String, u64)>| async move {
                list(forge.lock().unwrap().comments.get(&key(&format!("{o}/{r}"), n)).cloned().unwrap_or_default())
            })
            .post(write),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/statuses/{sha}",
            get(|State(forge): State<Shared>, Path((_, _, sha)): Path<(String, String, String)>| async move {
                list(forge.lock().unwrap().statuses_at(&sha))
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/actions/runs",
            get(|State(forge): State<Shared>, Query(q): Query<HashMap<String, String>>| async move {
                let runs: Vec<Value> = match q.get("head_sha") {
                    Some(sha) => forge.lock().unwrap().runs.get(sha).cloned().unwrap_or_default(),
                    // A branch's runs, at any commit.
                    None => forge.lock().unwrap().runs.values().flatten().cloned().collect(),
                };
                Json(json!({"total_count": runs.len(), "workflow_runs": runs}))
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/actions/runs/{run}/jobs",
            get(|State(forge): State<Shared>, Path((_, _, run)): Path<(String, String, i64)>| async move {
                // Listed without steps, as Forgejo lists them.
                let jobs = forge.lock().unwrap().jobs.get(&run).cloned().unwrap_or_default();
                Json(jobs.into_iter().map(|mut j| { j["steps"] = Value::Null; j }).collect::<Vec<_>>())
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/actions/jobs/{job}",
            get(|State(forge): State<Shared>, Path((_, _, job)): Path<(String, String, i64)>| async move {
                let found = forge.lock().unwrap().jobs.values().flatten().find(|j| j["id"] == job).cloned();
                match found {
                    Some(j) => Json(j).into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response(),
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/actions/jobs/{job}/rerun",
            post(|State(forge): State<Shared>, Path((_, _, job)): Path<(String, String, i64)>, uri: Uri| async move {
                let call = format!("POST {}", uri.path());
                let mut f = forge.lock().unwrap();
                f.writes.push((call.clone(), Value::Null));
                match f.refuse.get(&call).cloned() {
                    Some((status, message)) => {
                        (StatusCode::from_u16(status).unwrap(), Json(json!({"message": message}))).into_response()
                    }
                    None => {
                        if f.rerun_starts
                            && let Some(j) = f.jobs.values_mut().flatten().find(|j| j["id"] == job)
                        {
                            j["attempt"] = json!(j["attempt"].as_i64().unwrap_or(1) + 1);
                            j["status"] = json!("running");
                        }
                        StatusCode::NO_CONTENT.into_response()
                    }
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/actions/jobs/{job}/logs",
            get(|State(forge): State<Shared>, Path((_, _, job)): Path<(String, String, i64)>, Query(q): Query<HashMap<String, String>>| async move {
                let forge = forge.lock().unwrap();
                let latest = forge.jobs.values().flatten().find(|j| j["id"] == job).and_then(|j| j["attempt"].as_i64()).unwrap_or(1);
                let attempt = q.get("attempt").cloned().unwrap_or_else(|| latest.to_string());
                // `job:attempt:step` holds a step's log; the whole log is its steps' in order, or `job:attempt`.
                let key = format!("{job}:{attempt}");
                let text = match q.get("step") {
                    Some(step) => forge.job_logs.get(&format!("{key}:{step}")).cloned(),
                    None => forge.job_logs.get(&key).cloned().or_else(|| {
                        let parts: Vec<String> = (0..).map_while(|n| forge.job_logs.get(&format!("{key}:{n}")).cloned()).collect();
                        (!parts.is_empty()).then(|| parts.concat())
                    }),
                };
                match text {
                    Some(text) => text.into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response(),
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/commits/{sha}/status",
            get(|State(forge): State<Shared>, uri: Uri, Path((_, _, sha)): Path<(String, String, String)>| async move {
                let refused = forge.lock().unwrap().refuse.get(&format!("GET {}", uri.path())).cloned();
                if let Some((status, message)) = refused {
                    return (StatusCode::from_u16(status).unwrap(), Json(json!({"message": message}))).into_response();
                }
                let statuses = forge.lock().unwrap().statuses_at(&sha);
                let count = statuses.len().to_string();
                // Word for word what Forgejo 17 answers for a commit with no statuses (a repository without CI).
                let body = match statuses.is_empty() {
                    true => json!({"state": "", "sha": "", "total_count": 0, "statuses": null, "repository": null, "commit_url": "", "url": ""}),
                    false => json!({"sha": sha, "statuses": statuses}),
                };
                ([("x-total-count", count)], Json(body)).into_response()
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/raw/{*path}",
            get(|State(forge): State<Shared>, Path((_, _, path)): Path<(String, String, String)>, Query(q): Query<HashMap<String, String>>| async move {
                let sha = q.get("ref").cloned().unwrap_or_default();
                let mut forge = forge.lock().unwrap();
                // Which commit each read was at; `calls` keeps only paths.
                forge.reads.push(format!("{sha}:{path}"));
                match forge.files.get(&format!("{sha}:{path}")) {
                    Some(text) => text.clone().into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({"message": "file not found"}))).into_response(),
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/branches/{branch}",
            get(|State(forge): State<Shared>, Path((o, r, b)): Path<(String, String, String)>| async move {
                match forge.lock().unwrap().branches.get(&format!("{o}/{r}:{b}")) {
                    Some(branch) => Json(branch.clone()).into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({"message": "branch not found"}))).into_response(),
                }
            })
            .delete(write),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/branch_protections/{rule}",
            get(|State(forge): State<Shared>, Path((o, r, b)): Path<(String, String, String)>| async move {
                match forge.lock().unwrap().protections.get(&format!("{o}/{r}:{b}")) {
                    Some(rule) => Json(rule.clone()).into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response(),
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/compare/{*basehead}",
            get(|State(forge): State<Shared>, Path((o, r, b)): Path<(String, String, String)>| async move {
                let f = forge.lock().unwrap();
                if let Some(c) = f.compare_commits.get(&format!("{o}/{r}:{b}")) {
                    return Json(json!({"total_commits": c.len(), "commits": c})).into_response();
                }
                match f.compares.get(&format!("{o}/{r}:{b}")) {
                    Some(n) => Json(json!({"total_commits": n, "commits": []})).into_response(),
                    None => (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response(),
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{name}/git/commits/{sha}",
            // `{sha}` and `{sha}.diff` share the route, as `/pulls/{n}` does.
            get(|State(forge): State<Shared>, Path((_, _, sha)): Path<(String, String, String)>| async move {
                if let Some(sha) = sha.strip_suffix(".diff") {
                    return match forge.lock().unwrap().commit_diffs.get(sha) {
                        Some(d) => d.clone().into_response(),
                        None => (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response(),
                    };
                }
                Json(json!({
                    "sha": sha,
                    "author": {"login": "someone"},
                    "committer": {"login": "someone"},
                    "commit": {"committer": {"date": "2026-11-01T09:00:00Z"}},
                }))
                .into_response()
            }),
        )
        .layer(axum::middleware::from_fn_with_state(forge.clone(), |s, h, uri, req: axum::extract::Request, next: axum::middleware::Next| async move {
            match record(s, h, uri).await {
                Some(denied) => denied,
                None => next.run(req).await,
            }
        }))
        .with_state(forge.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, forge)
}

/// Starts Anvil on `db` with the given clock, returning its base URL.
pub async fn serve(db: &std::path::Path) -> String {
    serve_with(db, None).await.0
}

/// `serve`, with pi run from `config` (the fake pi in tests that need an AI review).
pub async fn serve_with(
    db: &std::path::Path,
    config: Option<anvil_server::ai::agent::PiConfig>,
) -> (
    String,
    anvil_server::local::notify::Notify,
    anvil_server::local::terminals::Terminals,
    anvil_server::local::inbox::Inbox,
) {
    serve_with_clock(db, config, anvil_server::review::queue::system_clock()).await
}

/// As `serve_with`, with the injected clock the queue and goal stall checks read.
pub async fn serve_with_clock(
    db: &std::path::Path,
    config: Option<anvil_server::ai::agent::PiConfig>,
    now: anvil_server::review::queue::Clock,
) -> (
    String,
    anvil_server::local::notify::Notify,
    anvil_server::local::terminals::Terminals,
    anvil_server::local::inbox::Inbox,
) {
    // As `startup::start` does: a test run from Anvil (a verify) starts at its parent's limit.
    anvil_server::startup::raise_open_files();
    let mut actors = anvil_server::start_actors_with(
        anvil_server::open_db(db).await.unwrap(),
        Duration::from_secs(60),
        now,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    if let Some(config) = config {
        actors.set_agent(actors.agent.with_config(config));
    }
    // The agent CLIs' socket, as `startup::start` serves it.
    let socket = anvil_server::local::mcp::socket_path(db);
    anvil_server::local::mcp::serve(&socket, &actors).unwrap();
    actors.terminals.cli().write(&socket).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (notify, terminals, inbox) = (
        actors.notify.clone(),
        actors.terminals.clone(),
        actors.inbox.clone(),
    );
    tokio::spawn(async move {
        axum::serve(listener, anvil_server::app(&actors))
            .await
            .unwrap()
    });
    (base, notify, terminals, inbox)
}

pub async fn call(base: &str, method: &str, body: Value) -> (u16, Value) {
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.{method}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

/// A server stream over the Connect protocol (JSON): each message as it arrives; an error ends it as `{"error": …}`.
pub async fn stream(
    base: &str,
    method: &str,
    body: Value,
) -> tokio::sync::mpsc::UnboundedReceiver<Value> {
    use futures::StreamExt;
    let json = serde_json::to_vec(&body).unwrap();
    let mut envelope = vec![0u8];
    envelope.extend((json.len() as u32).to_be_bytes());
    envelope.extend(json);
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.{method}"))
        .header("content-type", "application/connect+json")
        .body(envelope)
        .send()
        .await
        .unwrap();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut body = res.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        while let Some(Ok(chunk)) = body.next().await {
            buf.extend_from_slice(&chunk);
            while buf.len() >= 5 {
                let len = u32::from_be_bytes(buf[1..5].try_into().unwrap()) as usize;
                if buf.len() < 5 + len {
                    break;
                }
                let (flags, msg): (u8, Value) = (
                    buf[0],
                    serde_json::from_slice(&buf[5..5 + len]).unwrap_or(Value::Null),
                );
                buf.drain(..5 + len);
                // Flag 2 ends the stream; it carries an error, if any.
                if flags & 2 == 0 || msg.get("error").is_some() {
                    let _ = tx.send(msg);
                }
            }
        }
    });
    rx
}

pub struct Anvil {
    pub base: String,
    pub actors: anvil_server::Actors,
}

/// A clock tests can move.
pub fn clock(
    start: i64,
) -> (
    anvil_server::review::queue::Clock,
    Arc<std::sync::atomic::AtomicI64>,
) {
    let at = Arc::new(std::sync::atomic::AtomicI64::new(start));
    let read = at.clone();
    (
        Arc::new(move || read.load(std::sync::atomic::Ordering::SeqCst)),
        at,
    )
}

/// Anvil on `db`, with a long sync interval so only the start, settings changes and Refresh sync.
pub async fn anvil(db: &std::path::Path, now: anvil_server::review::queue::Clock) -> Anvil {
    anvil_with(db, now, None).await
}

/// A fetcher that always fails, so search-only tests never reach the network.
pub struct OfflineFetcher;

impl anvil_server::search::fetch::Fetcher for OfflineFetcher {
    fn fetch_html(
        &self,
        _url: String,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        anvil_server::search::fetch::FetchedHtml,
                        anvil_server::search::fetch::FetchError,
                    >,
                > + Send,
        >,
    > {
        Box::pin(async { Err(anvil_server::search::fetch::FetchError::Transport) })
    }
}

/// Anvil on `db` with injected search engines and clock, and an offline fetcher (search tests never reach the
/// internet).
pub async fn anvil_search(
    db: &std::path::Path,
    now: anvil_server::review::queue::Clock,
    engines: Arc<dyn anvil_server::search::engines::EngineSet>,
) -> Anvil {
    anvil_search_fetch(db, now, engines, Arc::new(OfflineFetcher)).await
}

/// As `anvil_search`, with the guarded fetch transport chosen by the test.
pub async fn anvil_search_fetch(
    db: &std::path::Path,
    now: anvil_server::review::queue::Clock,
    engines: Arc<dyn anvil_server::search::engines::EngineSet>,
    fetcher: Arc<dyn anvil_server::search::fetch::Fetcher>,
) -> Anvil {
    anvil_server::startup::raise_open_files();
    let pool = anvil_server::open_db(db).await.unwrap();
    let actors = anvil_server::start_actors_with_search(
        pool,
        Duration::from_secs(60),
        now,
        Duration::from_secs(3600),
        engines,
        fetcher,
    )
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Anvil { base, actors }
}

/// As `anvil_search_fetch`, with the agents' socket served and (when given) `config` the fake pi for Pair's per-chat
/// tools; Pair tests never reach the network or real pi.
pub async fn anvil_pair(
    db: &std::path::Path,
    now: anvil_server::review::queue::Clock,
    engines: Arc<dyn anvil_server::search::engines::EngineSet>,
    fetcher: Arc<dyn anvil_server::search::fetch::Fetcher>,
    config: Option<anvil_server::ai::agent::PiConfig>,
) -> Anvil {
    anvil_server::startup::raise_open_files();
    let pool = anvil_server::open_db(db).await.unwrap();
    let mut actors = anvil_server::start_actors_with_search(
        pool,
        Duration::from_secs(60),
        now,
        Duration::from_secs(3600),
        engines,
        fetcher,
    )
    .await
    .unwrap();
    if let Some(config) = config {
        actors.set_agent(actors.agent.with_config(config));
    }
    let socket = anvil_server::local::mcp::socket_path(db);
    anvil_server::local::mcp::serve(&socket, &actors).unwrap();
    actors.terminals.cli().write(&socket).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Anvil { base, actors }
}

/// As `anvil`, running pi with `config` (the fake) when given.
#[allow(dead_code)]
pub async fn anvil_with(
    db: &std::path::Path,
    now: anvil_server::review::queue::Clock,
    config: Option<anvil_server::ai::agent::PiConfig>,
) -> Anvil {
    anvil_server::startup::raise_open_files();
    let pool = anvil_server::open_db(db).await.unwrap();
    let mut actors = anvil_server::start_actors_with(
        pool,
        Duration::from_secs(60),
        now,
        Duration::from_secs(3600),
    )
    .await
    .unwrap();
    if let Some(config) = config {
        actors.set_agent(actors.agent.with_config(config));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Anvil { base, actors }
}

impl Anvil {
    /// Waits for a queue snapshot that satisfies `ok`, as the UI would receive it.
    pub async fn snapshot(&self, ok: impl Fn(&Value) -> bool) -> Value {
        let mut rx = self
            .actors
            .bus
            .send(anvil_server::actors::Subscribe)
            .await
            .unwrap();
        let mut last = Value::Null;
        let wait = async {
            while let Some(event) = rx.recv().await {
                if let anvil_server::actors::Event::Queue(s) = event {
                    let v = serde_json::to_value(&*s).unwrap();
                    if ok(&v) {
                        return v;
                    }
                    last = v;
                }
            }
            Value::Null
        };
        match tokio::time::timeout(Duration::from_secs(5), wait).await {
            Ok(v) => v,
            Err(_) => panic!("no matching snapshot; last: {last:#}"),
        }
    }

    pub async fn call(&self, method: &str, body: Value) -> Value {
        let (status, v) = call(&self.base, method, body.clone()).await;
        assert_eq!(status, 200, "{method} {body} → {v}");
        v
    }

    /// A call Anvil refuses: its message.
    pub async fn refused(&self, method: &str, body: Value) -> String {
        let (status, v) = call(&self.base, method, body.clone()).await;
        assert_ne!(status, 200, "{method} {body} → {v}");
        v["message"].as_str().unwrap_or_default().to_string()
    }

    pub async fn sign_in(&self, forge: &str) {
        self.call(
            "SettingsService/UpdateSettings",
            json!({"settings": {"forgejoBaseUrl": forge, "prInactivityDays": 30}}),
        )
        .await;
        self.call("AuthService/SetToken", json!({"token": TOKEN}))
            .await;
    }
}

/// URLs of the snapshot's rows, in order.
pub fn rows(s: &Value) -> Vec<String> {
    s["rows"]
        .as_array()
        .map(|r| {
            r.iter()
                .map(|r| r["member"]["url"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

pub fn idle(s: &Value) -> bool {
    s["sync"]["status"] == "idle"
}

/// A relay sent `body`, and the lines it answers with, for a test that reads more than the reply. Dropping its stdin
/// ends the relay's session.
pub async fn mcp_relay_open(
    socket: &std::path::Path,
    token: &str,
    session: &str,
    body: &Value,
) -> (
    tokio::process::Child,
    tokio::process::ChildStdin,
    tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut child = relay(&["mcp", &socket.to_string_lossy()], Some(token), session);
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(format!("{body}\n").as_bytes())
        .await
        .unwrap();
    let lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    (child, stdin, lines)
}

/// Starts `anvil <args>` as an agent CLI does: the session and its own token, made from `key` (Anvil's `cli/mcp-key`;
/// none without it), in its environment.
fn relay(args: &[&str], key: Option<&str>, session: &str) -> tokio::process::Child {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"));
    cmd.args(args)
        .env_remove("ANVIL_MCP_TOKEN")
        .env("ANVIL_SESSION", session)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(key) = key {
        let token = anvil_server::local::cli_dirs::session_token(key, session);
        cmd.env("ANVIL_MCP_TOKEN", token);
    }
    cmd.spawn().unwrap()
}

/// One JSON-RPC request through `anvil mcp <socket>`, as Claude Code or pi sends it: its response, or what the relay
/// wrote to stderr when it ended without one. Stdin stays open until the response, as a CLI's does.
pub async fn mcp_relay(
    socket: &std::path::Path,
    token: Option<&str>,
    session: &str,
    body: &Value,
) -> Result<Value, String> {
    let child = relay(&["mcp", &socket.to_string_lossy()], token, session);
    relayed(child, body).await
}

/// As `mcp_relay`, for the workbench's chat: `anvil mcp <socket> editor <folder>` with the editor's token.
pub async fn editor_relay(
    socket: &std::path::Path,
    token: &str,
    folder: &str,
    body: &Value,
) -> Result<Value, String> {
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["mcp", &socket.to_string_lossy(), "editor", folder])
        .env("ANVIL_MCP_TOKEN", token)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    relayed(child, body).await
}

async fn relayed(mut child: tokio::process::Child, body: &Value) -> Result<Value, String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(format!("{body}\n").as_bytes())
        .await
        .unwrap();
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    // Longer than any call a test holds open for the reader's decision; a stuck relay fails with what it said.
    let answer = tokio::time::timeout(Duration::from_secs(60), async {
        while let Ok(Some(line)) = lines.next_line().await {
            let r: Value = serde_json::from_str(&line).unwrap();
            if r["id"] == body["id"] {
                return Some(r);
            }
        }
        None
    })
    .await;
    match answer {
        Ok(Some(r)) => return Ok(r),
        Ok(None) => {}
        Err(_) => {
            child.start_kill().unwrap();
            let mut stderr = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut stderr)
                .await
                .unwrap();
            panic!("no answer from the relay in 60s to {body}; its stderr: {stderr}");
        }
    }
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .await
        .unwrap();
    assert!(!child.wait().await.unwrap().success(), "{stderr}");
    Err(stderr)
}

/// Claude Code's Stop hook: `anvil hook stop <socket>` with `input` on stdin; what it prints.
pub async fn stop_hook(
    socket: &std::path::Path,
    token: Option<&str>,
    session: &str,
    input: &Value,
) -> Value {
    hook("stop", socket, token, session, input).await
}

/// One of Claude Code's hooks: `anvil hook <event> <socket>` with `input` on stdin; what it prints.
pub async fn hook(
    event: &str,
    socket: &std::path::Path,
    token: Option<&str>,
    session: &str,
    input: &Value,
) -> Value {
    use tokio::io::AsyncWriteExt;
    let mut child = relay(&["hook", event, &socket.to_string_lossy()], token, session);
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).await.unwrap();
    drop(stdin);
    let out = child.wait_with_output().await.unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}
