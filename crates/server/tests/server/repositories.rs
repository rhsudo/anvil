//! ResolveRepository: the added repository a page is about, for its repository session (goal "One session per
//! repository", group 2).

use crate::support;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};
use support::call;

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

async fn resolve(base: &str, body: Value) -> String {
    let (status, r) = call(base, "LocalService/ResolveRepository", body.clone()).await;
    assert_eq!(status, 200, "{body} → {r}");
    r["path"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn resolve_maps_a_worktree_an_issue_a_goal_and_owner_name_to_the_added_repository() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("anvil");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "base"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://forge.example/rh/anvil.git",
        ],
    );
    let wt = dir.path().join("wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            wt.to_str().unwrap(),
        ],
    );
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);

    let db = dir.path().join("a.db");
    let pool = anvil_server::open_db(&db).await.unwrap();
    let actors = anvil_server::start_actors(pool.clone(), Duration::from_secs(60))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::mem::forget(actors);
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({"settings": {"forgejoBaseUrl": "https://forge.example"}}),
    )
    .await;
    assert_eq!(status, 200);

    // Nothing is added yet: nothing resolves.
    assert_eq!(resolve(&base, json!({"path": repo})).await, "");
    let (status, _) = call(&base, "LocalService/AddRepo", json!({"path": repo})).await;
    assert_eq!(status, 200);
    let main = repo.canonicalize().unwrap().display().to_string();

    // A worktree resolves to its repository; the repository to itself.
    assert_eq!(resolve(&base, json!({"path": wt})).await, main);
    assert_eq!(resolve(&base, json!({"path": repo})).await, main);
    // An issue and a goal through their folder (a worktree's, here).
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
         VALUES ('i-1', ?, '', 'claude', 'T', '', 'saved', 1, 1)",
    )
    .bind(wt.display().to_string())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g-1', 'i-1', 'g', 'G', ?, 'claude', 'ready', 1, 1)",
    )
    .bind(repo.display().to_string())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(resolve(&base, json!({"issueId": "i-1"})).await, main);
    assert_eq!(resolve(&base, json!({"goalId": "g-1"})).await, main);
    // A Forgejo repository through the remotes of the added repositories.
    assert_eq!(resolve(&base, json!({"repo": "rh/anvil"})).await, main);

    // What isn't added, isn't known, or is gone resolves to nothing.
    assert_eq!(resolve(&base, json!({"path": other})).await, "");
    assert_eq!(resolve(&base, json!({"repo": "rh/elsewhere"})).await, "");
    assert_eq!(resolve(&base, json!({"issueId": "nope"})).await, "");
    assert_eq!(
        resolve(&base, json!({"path": dir.path().join("gone")})).await,
        ""
    );
    assert_eq!(resolve(&base, json!({})).await, "");
}

#[tokio::test]
async fn the_repositories_are_listed_after_writes_that_waited_for_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let pool = anvil_server::open_db(&dir.path().join("a.db"))
        .await
        .unwrap();
    let actors = anvil_server::start_actors(pool.clone(), Duration::from_secs(60))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Another writer holds the lock past SQLite's 5 s wait: the first removal gives up, the second gets its turn.
    let held = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    for _ in 0..2 {
        let base = base.clone();
        tokio::spawn(async move {
            call(&base, "LocalService/RemoveRepo", json!({"path": "/gone"})).await
        });
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let list = tokio::spawn(async move { call(&base, "LocalService/GetLocal", json!({})).await });
    tokio::time::sleep(Duration::from_secs(6)).await;
    held.rollback().await.unwrap();
    let (status, v) = list.await.unwrap();
    assert_eq!(status, 200, "{v}");
}

/// Anvil on `db`, without its clean-up: dropping the actors stops it.
async fn anvil_on(db: &Path) -> (String, anvil_server::Actors) {
    let pool = anvil_server::open_db(db).await.unwrap();
    let actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, actors)
}

/// The repositories that keep their pull requests in Anvil, as the Local page reads them.
async fn kept(base: &str) -> Vec<String> {
    let (status, v) = call(base, "LocalService/GetLocal", json!({})).await;
    assert_eq!(status, 200, "{v}");
    v["repos"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["keepPrs"] == true)
        .map(|r| r["path"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn keeping_prs_in_anvil_is_stored_per_repository() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let (base, actors) = anvil_on(&db).await;
    let repo = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        git(&path, &["init", "-q"]);
        path.canonicalize().unwrap().display().to_string()
    };
    let (one, two, other) = (repo("one"), repo("two"), repo("other"));
    for path in [&one, &two] {
        let (status, _) = call(&base, "LocalService/AddRepo", json!({ "path": path })).await;
        assert_eq!(status, 200);
    }
    assert_eq!(kept(&base).await, Vec::<String>::new(), "off by default");

    let mut changes = actors.repos.changes();
    let set = |path: &str, keep: bool| {
        let (base, body) = (base.clone(), json!({ "path": path, "keep": keep }));
        async move { call(&base, "LocalService/SetKeepPrs", body).await }
    };
    assert_eq!(set(&one, true).await.0, 200);
    assert!(changes.has_changed().unwrap(), "the watchers are told");
    changes.mark_unchanged();
    assert_eq!(kept(&base).await, [one.as_str()]);

    // One that isn't added is refused in words, and nobody is told.
    let (status, v) = set(&other, true).await;
    assert_ne!(status, 200);
    let why = v["message"].as_str().unwrap_or_default();
    assert!(why.contains("is not one of Anvil's repositories"), "{v}");
    assert!(!changes.has_changed().unwrap());

    // It stays over a restart, and can be turned off.
    drop(actors);
    let (base, _actors) = anvil_on(&db).await;
    assert_eq!(kept(&base).await, [one.as_str()]);
    let off = json!({ "path": one, "keep": false });
    let (status, _) = call(&base, "LocalService/SetKeepPrs", off).await;
    assert_eq!(status, 200);
    assert_eq!(kept(&base).await, Vec::<String>::new());
}
