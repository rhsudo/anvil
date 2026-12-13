//! Token entry against a mock Forgejo: probe before storing, map failures, never echo the token.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anvil_server::{app, open_db, start_actors};
use axum::{Router, http::HeaderMap, http::StatusCode, routing::get};
use serde_json::{Value, json};

const GOOD: &str = "good-token-5f2a";
const NO_SCOPE: &str = "narrow-token-77c1";

/// A Forgejo that knows two tokens: GOOD (full access until `revoked` is set) and NO_SCOPE (lacks read:user).
async fn mock_forgejo() -> (String, Arc<AtomicBool>) {
    let revoked = Arc::new(AtomicBool::new(false));
    let flag = revoked.clone();
    let user = move |h: HeaderMap| async move {
        match h.get("authorization").and_then(|v| v.to_str().ok()) {
            Some(a) if a == format!("token {GOOD}") && !flag.load(Ordering::SeqCst) => {
                (StatusCode::OK, include_str!("../data/user.json").to_owned())
            }
            Some(a) if a == format!("token {NO_SCOPE}") => (
                StatusCode::FORBIDDEN,
                json!({"message": "token does not have at least one of required scope(s): [read:user]"})
                    .to_string(),
            ),
            _ => (
                StatusCode::UNAUTHORIZED,
                json!({"message": "user does not exist"}).to_string(),
            ),
        }
    };
    let router = Router::new().route("/api/v1/user", get(user)).route(
        "/api/v1/version",
        get(|| async { include_str!("../data/version.json") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, revoked)
}

/// A web server with no Forgejo API: every path is 404.
async fn not_forgejo() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, Router::new()).await.unwrap() });
    base
}

async fn serve(db: &std::path::Path) -> String {
    let actors = start_actors(open_db(db).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app(&actors)).await.unwrap() });
    base
}

/// Raw body text (to search for the token) and parsed JSON.
async fn call(base: &str, method: &str, body: Value) -> (u16, String, Value) {
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.{method}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let text = res.text().await.unwrap();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, text, json)
}

async fn set_base(base: &str, forgejo: &str) {
    let (status, _, _) = call(
        base,
        "SettingsService/UpdateSettings",
        json!({"settings": {"forgejoBaseUrl": forgejo}}),
    )
    .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn a_good_token_is_stored_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let (forgejo, _) = mock_forgejo().await;
    let base = serve(&db).await;
    set_base(&base, &format!("{forgejo}/")).await;

    let (status, text, set) = call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(set["status"]["login"], "reviewer");
    assert_eq!(set["status"]["forgejoVersion"], "11.0.1+gitea-1.22.0");
    assert!(!text.contains(GOOD));

    let again = serve(&db).await;
    let (_, text, got) = call(&again, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["hasToken"], true);
    assert_eq!(got["status"]["login"], "reviewer");
    assert!(!text.contains(GOOD));
    let (_, text, _) = call(&again, "SettingsService/GetSettings", json!({})).await;
    assert!(!text.contains(GOOD));

    let (_, _, cleared) = call(&again, "AuthService/ClearToken", json!({})).await;
    assert_eq!(
        cleared["status"]["hasToken"],
        Value::Null,
        "proto3 JSON omits false"
    );
    let (_, _, got) = call(&again, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["hasToken"], Value::Null);
}

#[tokio::test]
async fn refused_tokens_are_explained_and_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (forgejo, _) = mock_forgejo().await;
    let base = serve(&dir.path().join("a.db")).await;
    set_base(&base, &forgejo).await;

    let (status, text, err) = call(&base, "AuthService/SetToken", json!({"token": "wrong"})).await;
    assert_eq!(
        (status, err["code"].as_str()),
        (401, Some("unauthenticated")),
        "{text}"
    );
    assert!(err["message"].as_str().unwrap().contains("invalid"));

    let (status, _, err) = call(&base, "AuthService/SetToken", json!({"token": NO_SCOPE})).await;
    assert_eq!(err["code"], "permission_denied", "{status}");
    assert!(err["message"].as_str().unwrap().contains("scope all"));

    let (_, _, err) = call(&base, "AuthService/SetToken", json!({"token": "  "})).await;
    assert_eq!(err["code"], "invalid_argument");

    let (_, _, got) = call(&base, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["hasToken"], Value::Null, "nothing stored");
}

#[tokio::test]
async fn an_unreachable_forgejo_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("a.db")).await;
    // Bind then drop: the port is free, so the connection is refused.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    set_base(&base, &format!("http://127.0.0.1:{port}")).await;
    let (_, _, err) = call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(err["code"], "unavailable");
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("Could not reach Forgejo")
    );
}

#[tokio::test]
async fn a_token_needs_a_base_url_and_the_base_url_must_be_http() {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("a.db")).await;
    let (_, _, err) = call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(err["code"], "failed_precondition");

    for bad in ["ftp://x", "not a url"] {
        let (_, _, err) = call(
            &base,
            "SettingsService/UpdateSettings",
            json!({"settings": {"forgejoBaseUrl": bad}}),
        )
        .await;
        assert_eq!(err["code"], "invalid_argument", "{bad}");
    }
}

#[tokio::test]
async fn a_revoked_token_is_reported_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let (forgejo, revoked) = mock_forgejo().await;
    let base = serve(&dir.path().join("a.db")).await;
    set_base(&base, &forgejo).await;
    call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;

    revoked.store(true, Ordering::SeqCst);
    let (_, _, got) = call(&base, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["hasToken"], true);
    assert!(
        got["status"]["problem"]
            .as_str()
            .unwrap()
            .contains("rejected the token")
    );
}

#[tokio::test]
async fn changing_the_base_url_forgets_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let (forgejo, _) = mock_forgejo().await;
    let (other, _) = mock_forgejo().await;
    let base = serve(&dir.path().join("a.db")).await;
    set_base(&base, &forgejo).await;
    call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;

    // The same URL, written differently, is not a change.
    set_base(&base, &format!("{forgejo}/")).await;
    let (_, _, got) = call(&base, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["login"], "reviewer");

    // A token issued by one host must never be sent to another.
    set_base(&base, &other).await;
    let (_, _, got) = call(&base, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["hasToken"], Value::Null);
}

#[tokio::test]
async fn a_server_without_the_forgejo_api_is_a_base_url_problem() {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("a.db")).await;
    set_base(&base, &not_forgejo().await).await;
    let (_, _, err) = call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(err["code"], "not_found");
    let m = err["message"].as_str().unwrap();
    assert!(m.contains("base URL") && !m.contains("PR"), "{m}");
}
