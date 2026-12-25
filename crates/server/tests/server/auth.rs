//! Token entry against a mock Forgejo: probe before storing, map failures, never echo the token.

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anvil_server::{app, open_db, start_actors};
use axum::{Router, http::HeaderMap, http::StatusCode, routing::get};
use serde_json::{Value, json};

const GOOD: &str = "good-token-5f2a";
/// As GOOD, with no word in it that would say what it is.
const PLAIN: &str = "5f2a77c1";
const NO_SCOPE: &str = "narrow-token-77c1";

/// A Forgejo that knows its tokens: GOOD and PLAIN (full access until `revoked` is set) and NO_SCOPE (lacks read:user).
async fn mock_forgejo() -> (String, Arc<AtomicBool>) {
    let revoked = Arc::new(AtomicBool::new(false));
    let flag = revoked.clone();
    let user = move |h: HeaderMap| async move {
        match h.get("authorization").and_then(|v| v.to_str().ok()) {
            Some(a)
                if [GOOD, PLAIN].iter().any(|t| a == format!("token {t}"))
                    && !flag.load(Ordering::SeqCst) =>
            {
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

/// Whether `value`'s bytes are anywhere in the database's own files, live or left over.
fn in_database(db: &Path, value: &str) -> bool {
    ["", "-wal", "-journal"].iter().any(|suffix| {
        let mut file = db.as_os_str().to_owned();
        file.push(suffix);
        std::fs::read(file)
            .unwrap_or_default()
            .windows(value.len())
            .any(|w| w == value.as_bytes())
    })
}

fn mode(file: &Path) -> u32 {
    std::fs::metadata(file).unwrap().permissions().mode() & 0o777
}

/// Signed in to a mock Forgejo on the database at `db`.
async fn signed_in(db: &Path) -> String {
    let (forgejo, _) = mock_forgejo().await;
    let base = serve(db).await;
    set_base(&base, &forgejo).await;
    let (status, _, _) = call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(status, 200);
    base
}

#[tokio::test]
async fn the_token_is_only_in_a_private_file() {
    let dir = tempfile::tempdir().unwrap();
    let (db, file) = (dir.path().join("a.db"), dir.path().join("state.dat"));
    signed_in(&db).await;
    assert!(!in_database(&db, GOOD), "the database holds the token");
    assert!(std::fs::read_to_string(&file).unwrap() == GOOD);
    assert_eq!(mode(&file), 0o600);

    // Left looser, it is tightened at the next start.
    std::fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    let base = serve(&db).await;
    assert_eq!(mode(&file), 0o600);
    // And a new token never takes the old file's mode.
    std::fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(mode(&file), 0o600);
}

/// The reader's rule (2026-12-23): neither the file's name nor its content points at it.
#[tokio::test]
async fn the_private_file_does_not_say_what_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let before = |name: &str| ["a.db", "a.db-wal", "a.db-shm", "cli"].contains(&name);
    // A value with none of the words itself, so that a word found is the file's.
    let value = PLAIN;
    let (forgejo, _) = mock_forgejo().await;
    let base = serve(&db).await;
    set_base(&base, &forgejo).await;
    let (status, _, _) = call(&base, "AuthService/SetToken", json!({"token": value})).await;
    assert_eq!(status, 200);
    let mut held = vec![];
    for e in std::fs::read_dir(dir.path()).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().into_string().unwrap();
        if before(&name) || !e.file_type().unwrap().is_file() {
            continue;
        }
        let text = String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).to_lowercase();
        if text.contains(value) {
            held.push(name.clone());
            let host = forgejo.trim_start_matches("http://");
            for word in [
                "token",
                "key",
                "secret",
                "credential",
                "auth",
                "forgejo",
                "itsaplan",
                "http",
                host,
            ] {
                assert!(!name.contains(word) && !text.contains(word), "{word}");
            }
        }
    }
    assert_eq!(held, ["state.dat"]);
}

#[tokio::test]
async fn signing_out_leaves_no_token() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let (file, unfinished) = (
        dir.path().join("state.dat"),
        dir.path().join("state.dat.new"),
    );
    let gone = || !file.exists() && !unfinished.exists() && !in_database(&db, GOOD);
    let base = signed_in(&db).await;
    // An interrupted write left a token behind: it is cleared with the other.
    std::fs::write(&unfinished, "left-over-1b9d").unwrap();
    call(&base, "AuthService/ClearToken", json!({})).await;
    assert!(gone(), "after a sign-out");

    let base = signed_in(&db).await;
    std::fs::write(&unfinished, "left-over-1b9d").unwrap();
    set_base(&base, "http://other.test").await;
    assert!(gone(), "after a host change");
}

/// What an interrupted write left neither stops the next sign-in nor outlives a start.
#[tokio::test]
async fn an_unfinished_write_is_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let unfinished = dir.path().join("state.dat.new");
    let base = signed_in(&db).await;
    std::fs::write(&unfinished, "left-over-1b9d").unwrap();
    let (status, _, _) = call(&base, "AuthService/SetToken", json!({"token": GOOD})).await;
    assert_eq!(status, 200);
    assert!(!unfinished.exists());

    std::fs::write(&unfinished, "left-over-1b9d").unwrap();
    let base = serve(&db).await;
    assert!(!unfinished.exists());
    let (_, _, got) = call(&base, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["login"], "reviewer");
}

/// Closes `pool` with all it wrote in the database file itself: closing alone may still be moving it from the `-wal`.
async fn settle(pool: sqlx::SqlitePool) {
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

async fn settings_row(pool: &sqlx::SqlitePool, key: &str, value: &str) {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(key)
        .bind(value)
        .execute(pool)
        .await
        .unwrap();
}

/// Signed in with GOOD, which is in its file and nowhere in the database.
async fn assert_moved(dir: &Path, base: &str, what: &str) {
    let (_, _, got) = call(base, "AuthService/GetAuth", json!({})).await;
    assert_eq!(got["status"]["login"], "reviewer", "{what}");
    assert!(!in_database(&dir.join("a.db"), GOOD), "{what}: not wiped");
    let file = dir.join("state.dat");
    assert!(std::fs::read_to_string(&file).unwrap() == GOOD, "{what}");
    assert_eq!(mode(&file), 0o600, "{what}");
    assert!(!dir.join("state.dat.new").exists(), "{what}");
}

#[tokio::test]
async fn an_old_databases_values_are_moved_and_wiped() {
    const ROTATED: &str = "rotated-token-made-up-for-this-test-9e41";
    const PLAN_KEY: &str = "plan-key-made-up-for-this-test-c07d";
    let dir = tempfile::tempdir().unwrap();
    let (forgejo, _) = mock_forgejo().await;
    let (db, pool) = crate::issues::migrated_before(dir.path(), "0087").await;
    settings_row(&pool, "forgejo_base_url", &forgejo).await;
    // Long, so that the token after it doesn't overwrite all of it.
    let long = format!("{ROTATED}{}", "x".repeat(200));
    settings_row(&pool, "forgejo_token", &long).await;
    settings_row(&pool, "itsaplan_key", PLAN_KEY).await;
    sqlx::query("DELETE FROM settings WHERE key = 'forgejo_token'")
        .execute(&pool)
        .await
        .unwrap();
    settings_row(&pool, "forgejo_token", GOOD).await;
    settle(pool).await;
    // The migrations delete the key's row, not its bytes.
    settle(open_db(&db).await.unwrap()).await;
    for (what, value) in [("token", GOOD), ("rotated", ROTATED), ("key", PLAN_KEY)] {
        assert!(in_database(&db, value), "{what} should be there to wipe");
    }

    let base = serve(&db).await;
    assert_moved(dir.path(), &base, "moved").await;
    for (what, value) in [("rotated", ROTATED), ("key", PLAN_KEY)] {
        assert!(!in_database(&db, value), "{what} is still there");
    }
}

/// Each state a stop can leave the move in, and an older Anvil's sign-in after it: the next start finishes it.
#[tokio::test]
async fn an_interrupted_move_keeps_the_token() {
    for what in [
        "before the file",
        "before the delete",
        "before the wipe",
        "older Anvil",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (db, file) = (dir.path().join("a.db"), dir.path().join("state.dat"));
        let (forgejo, _) = mock_forgejo().await;
        if what == "older Anvil" {
            serve(&db).await;
            std::fs::write(&file, "an-earlier-token").unwrap();
        }
        let pool = open_db(&db).await.unwrap();
        settings_row(&pool, "forgejo_base_url", &forgejo).await;
        settings_row(&pool, "forgejo_token", GOOD).await;
        match what {
            "before the file" => std::fs::write(dir.path().join("state.dat.new"), "goo").unwrap(),
            "before the delete" => std::fs::write(&file, GOOD).unwrap(),
            "before the wipe" => {
                std::fs::write(&file, GOOD).unwrap();
                sqlx::query("DELETE FROM settings WHERE key = 'forgejo_token'")
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            _ => {}
        }
        settle(pool).await;
        assert!(in_database(&db, GOOD), "{what}: nothing to wipe");
        assert_moved(dir.path(), &serve(&db).await, what).await;
    }
}

/// VACUUM may renumber rows, and Pair's archive finds a turn by its row's number.
#[tokio::test]
async fn the_wipe_keeps_pairs_archive_searchable() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let pool = open_db(&db).await.unwrap();
    for (id, text) in [
        ("t1", "aardvark"),
        ("t2", "buffalo"),
        ("t3", "capybara"),
        ("t4", "dormouse"),
    ] {
        sqlx::query(
            "INSERT INTO pair_turns (id, repo, role, text, state, created_ms, updated_ms) \
             VALUES (?, '/r', 'reader', ?, 'done', 0, 0)",
        )
        .bind(id)
        .bind(text)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("DELETE FROM pair_turns WHERE id = 't2'")
        .execute(&pool)
        .await
        .unwrap();
    let base = serve(&db).await;
    let wiped: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settings WHERE key = 'old_copies_wiped'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(wiped, 1);
    for (id, text) in [("t1", "aardvark"), ("t3", "capybara"), ("t4", "dormouse")] {
        let (_, _, r) = call(&base, "PairService/SearchArchive", json!({"query": text})).await;
        let hits = r["hits"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            (hits.len(), hits[0]["turnId"].as_str()),
            (1, Some(id)),
            "{r}"
        );
    }
}
