//! Feature flags (`flags.rs`): the reader's switches, their ledger entries, the snapshot and the push.

use std::path::Path;
use std::time::Duration;

use anvil_server::flags::{Flag, Flags};
use serde_json::{Value, json};

use crate::support::{Anvil, anvil, call, clock, serve, stream};

async fn start(db: &Path) -> Anvil {
    anvil(db, clock(0).0).await
}

/// Every flag, as a window gets it.
async fn flags(base: &str) -> Value {
    let mut rx = stream(base, "TerminalService/WatchTerminals", json!({})).await;
    next(&mut rx).await["flags"].clone()
}

async fn next(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("a message")
        .expect("the stream stays open")
}

async fn switch(base: &str, flag: &str, on: bool) -> (u16, Value) {
    call(
        base,
        "SettingsService/SetFlag",
        json!({ "flag": flag, "on": on }),
    )
    .await
}

/// `github`'s value and whether the reader switched it (proto3 JSON leaves `false` out).
fn github(flags: &Value) -> (bool, bool) {
    let f = &flags[0];
    assert_eq!(f["id"], "github", "{flags}");
    (f["on"] == true, f["switched"] == true)
}

#[tokio::test]
async fn github_is_the_only_flag_and_is_off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    assert_eq!(Flag::ALL, [Flag::Github]);
    assert_eq!(
        flags(&base).await,
        json!([{ "flag": "FLAG_GITHUB", "id": "github", "about": Flag::Github.about() }]),
        "off, off by default, never switched"
    );
    assert!(!Flag::Github.about().contains('\n'));
    let (status, r) = switch(&base, "FLAG_UNSPECIFIED", true).await;
    assert_eq!(status, 400, "{r}");
}

#[tokio::test]
async fn a_switched_flag_survives_a_restart_and_a_settings_save() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let base = serve(&db).await;
    let (status, r) = switch(&base, "FLAG_GITHUB", true).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(github(&r["flags"]), (true, true));
    let (status, r) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "watchedRepos": ["rh/anvil"] } }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(github(&flags(&base).await), (true, true));

    let again = serve(&db).await;
    assert_eq!(github(&flags(&again).await), (true, true));
}

#[tokio::test]
async fn never_switched_is_not_the_same_as_off() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let base = serve(&db).await;
    assert_eq!(github(&flags(&base).await), (false, false));
    let (status, r) = switch(&base, "FLAG_GITHUB", false).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(github(&r["flags"]), (false, true));
    let again = serve(&db).await;
    assert_eq!(github(&flags(&again).await), (false, true));
}

#[tokio::test]
async fn an_unknown_stored_flag_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let pool = anvil_server::open_db(&db).await.unwrap();
    sqlx::query("INSERT INTO settings (key, value) VALUES ('flags', ?)")
        .bind(r#"{"retired":true,"github":true}"#)
        .execute(&pool)
        .await
        .unwrap();
    let base = serve(&db).await;
    let all = flags(&base).await;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    assert_eq!(github(&all), (true, true));
    let (status, r) = call(&base, "SettingsService/GetSettings", json!({})).await;
    assert_eq!(status, 200, "{r}");
}

#[tokio::test]
async fn a_switch_and_its_ledger_entry_are_kept_together() {
    let dir = tempfile::tempdir().unwrap();
    let a = start(&dir.path().join("anvil.db")).await;
    // The second `true` changes nothing, so it records nothing.
    for on in [true, true, false] {
        assert_eq!(switch(&a.base, "FLAG_GITHUB", on).await.0, 200);
    }
    let events: Vec<(String, String, String, String, bool)> = sqlx::query_as(
        "SELECT actor, subject_id, from_json, to_json, at_ms > 0 FROM events WHERE subject = 'flag' ORDER BY id",
    )
    .fetch_all(&a.actors.pool)
    .await
    .unwrap();
    let event = |from: &str, to: &str| {
        (
            "reader".into(),
            "github".into(),
            json!(from).to_string(),
            json!(to).to_string(),
            true,
        )
    };
    assert_eq!(events, [event("default", "on"), event("on", "off")]);

    sqlx::query(
        "CREATE TRIGGER refuse BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(&a.actors.pool)
    .await
    .unwrap();
    let (status, r) = switch(&a.base, "FLAG_GITHUB", true).await;
    assert_eq!(status, 500, "{r}");
    assert_eq!(github(&flags(&a.base).await), (false, true), "not pushed");
    let stored: String = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'flags'")
        .fetch_one(&a.actors.pool)
        .await
        .unwrap();
    assert_eq!(stored, r#"{"github":false}"#, "not stored");
}

#[tokio::test]
async fn a_snapshot_keeps_its_answer_after_a_switch() {
    let dir = tempfile::tempdir().unwrap();
    let a = start(&dir.path().join("anvil.db")).await;
    let read = || -> Flags { a.actors.flags.borrow().clone() };
    let snapshot = read();
    assert_eq!(switch(&a.base, "FLAG_GITHUB", true).await.0, 200);
    assert!(!snapshot.on(Flag::Github), "taken before the switch");
    assert!(read().on(Flag::Github), "the next one has it");
}

#[tokio::test]
async fn a_switch_is_pushed_to_open_windows() {
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    let mut rx = stream(&base, "TerminalService/WatchTerminals", json!({})).await;
    assert_eq!(github(&next(&mut rx).await["flags"]), (false, false));
    assert_eq!(switch(&base, "FLAG_GITHUB", true).await.0, 200);
    // Another list may move first: the switch must arrive within the wait.
    let pushed = async { while github(&next(&mut rx).await["flags"]) != (true, true) {} };
    tokio::time::timeout(Duration::from_secs(5), pushed)
        .await
        .expect("the switch arrives");
}

/// Where the server may name a flag: the enum's own file, and each doorway (a server call, an agent tool, a background
/// job) that checks one. Add a file here only for a doorway, never for logic behind it (docs/adding-a-group.md).
const DOORWAYS: [&str; 1] = ["flags.rs"];

#[test]
fn flags_are_read_only_at_doorways() {
    // A flag by name (`Flag::Github`), or an import that would hide the enum's name (`flags::Flag::*`, `flags::Flag as F`).
    let named = regex::Regex::new(r"\bFlag::([A-Z]|\*|\{)|\bflags::[^;]*\bFlag as\b").unwrap();
    for names_one in [
        "Flag::Github",
        "Flag::AIReview",
        "use crate::flags::Flag::*;",
        "use crate::flags::Flag::{Github};",
        "use crate::flags::{Flag as F, Flags};",
    ] {
        assert!(named.is_match(names_one), "{names_one}");
    }
    // The last is the ledger's own.
    for names_none in ["Flag::from_wire", "Flags::default()", "Subject::Flag"] {
        assert!(!named.is_match(names_none), "{names_none}");
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut dirs = vec![src.clone()];
    let mut found = vec![];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "rs")
                && named.is_match(&std::fs::read_to_string(&path).unwrap())
            {
                let file = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                found.push(file);
            }
        }
    }
    found.sort();
    assert_eq!(
        found, DOORWAYS,
        "read a flag at a doorway, and list its file"
    );
}
