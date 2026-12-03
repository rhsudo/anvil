//! Changed symbols and Viewed marks through Anvil's API against the mock Forgejo: each file's symbol rows once it is
//! parsed, ticking every review item marks the file, marks survive a restart, and a push keeps the marks of a file it
//! leaves alone while a file it changes starts afresh.
//!
//! The files are the donor's syntax-scope fixture (`crates/core/tests/support/syntax_scope_fixture.rs`), as in
//! `tests/structure.rs`.

#[path = "../../core/tests/support/syntax_scope_fixture.rs"]
mod fixture;
mod support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;

fn file_diff(path: &str, before: &[String], after: &[String]) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n{}\n",
        fixture::patch_of(before, after, true)
    )
}

fn text(lines: &[String]) -> String {
    format!("{}\n", lines.join("\n"))
}

/// The PR at `head`; `scope_after` is `src/scope.ts` at that head.
fn publish(forge: &Shared, base: &str, head: &str, scope_after: &[String]) {
    let mut f = forge.lock().unwrap();
    let mut p = pr(base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", head);
    p["merge_base"] = json!("mb");
    p["changed_files"] = json!(2);
    p.as_object_mut().unwrap().remove("additions");
    p.as_object_mut().unwrap().remove("deletions");
    f.prs = vec![p];
    f.search.insert("review_requested", vec![key("o/r", 1)]);
    let (store_before, store_after) = (fixture::store_before(), fixture::store_after());
    f.diffs.insert(
        key("o/r", 1),
        file_diff("src/scope.ts", &fixture::scope_before(), scope_after)
            + &file_diff("src/store.rs", &store_before, &store_after),
    );
    f.files
        .insert(format!("{head}:src/scope.ts"), text(scope_after));
    f.files
        .insert(format!("{head}:src/store.rs"), text(&store_after));
    f.files
        .insert("mb:src/store.rs".into(), text(&store_before));
}

fn pr_ref() -> Value {
    json!({"owner": "o", "repo": "r", "index": 1})
}

async fn ready(forge_url: &str, db: &std::path::Path) -> Anvil {
    let (now, _) = clock(NOW);
    let a = anvil(db, now).await;
    a.sign_in(forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    a
}

async fn parts(a: &Anvil, path: &str) -> Value {
    a.call(
        "PrService/GetFileParts",
        json!({"pr": pr_ref(), "path": path, "structure": true}),
    )
    .await
}

fn items(r: &Value) -> Vec<String> {
    r["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["item"] == true)
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect()
}

async fn file_viewed(a: &Anvil, path: &str) -> bool {
    let pr = a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    pr["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap()
        .get("viewed")
        .is_some_and(|v| v == true)
}

#[actix_rt::test]
async fn a_files_changed_symbols_come_with_its_structure() {
    let (base, forge) = start().await;
    publish(&forge, &base, "h1", &fixture::scope_after());
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let r = parts(&a, "src/store.rs").await;
    let rows: Vec<(String, String, u64)> = r["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_string(),
                s.get("change")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                s.get("depth").and_then(Value::as_u64).unwrap_or(0),
            )
        })
        .collect();
    assert!(
        rows.iter()
            .any(|(n, c, d)| n.contains("save") && c == "modified" && *d == 1),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|(n, _, d)| n.contains("cleanup") && *d == 0),
        "{rows:?}"
    );
    assert!(
        r["outlineSummary"]
            .as_str()
            .unwrap()
            .starts_with("Changes "),
        "{r}"
    );
    assert_eq!(r["viewed"]["path"], "src/store.rs");
    assert_eq!(r["viewed"]["total"].as_u64(), Some(items(&r).len() as u64));
    // Without structure there are no symbols.
    let plain = a
        .call(
            "PrService/GetFileParts",
            json!({"pr": pr_ref(), "path": "src/store.rs"}),
        )
        .await;
    assert!(plain.get("symbols").is_none());
}

#[actix_rt::test]
async fn ticking_every_item_marks_the_file_and_marks_survive_a_restart() {
    let (base, forge) = start().await;
    publish(&forge, &base, "h1", &fixture::scope_after());
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let a = ready(&base, &db).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let ids = items(&parts(&a, "src/store.rs").await);
    assert!(ids.len() > 2, "{ids:?}");
    let tick = |ids: &[String], viewed: bool| json!({"pr": pr_ref(), "paths": ["src/store.rs"], "ids": ids, "viewed": viewed});
    let r = a.call("PrService/SetViewed", tick(&ids[..1], true)).await;
    assert_eq!(r["files"][0]["done"], 1);
    assert!(
        r["files"][0].get("viewed").is_none(),
        "One of several: the file is not viewed yet"
    );
    let r = a.call("PrService/SetViewed", tick(&ids[1..], true)).await;
    assert_eq!(
        r["files"][0]["viewed"], true,
        "The last tick marks the file"
    );
    assert!(file_viewed(&a, "src/store.rs").await);
    // Unticking one unmarks the file and keeps the others ticked.
    let r = a.call("PrService/SetViewed", tick(&ids[..1], false)).await;
    assert!(r["files"][0].get("viewed").is_none());
    assert_eq!(r["files"][0]["done"].as_u64(), Some(ids.len() as u64 - 1));
    // A whole file, ticked without symbols.
    a.call(
        "PrService/SetViewed",
        json!({"pr": pr_ref(), "paths": ["src/scope.ts"], "viewed": true}),
    )
    .await;
    drop(a);

    let b = ready(&base, &db).await;
    assert!(
        file_viewed(&b, "src/scope.ts").await,
        "Kept across a restart"
    );
    b.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let r = parts(&b, "src/store.rs").await;
    assert_eq!(r["viewed"]["done"].as_u64(), Some(ids.len() as u64 - 1));
}

#[actix_rt::test]
async fn a_push_keeps_the_marks_of_a_file_it_leaves_alone() {
    let (base, forge) = start().await;
    publish(&forge, &base, "h1", &fixture::scope_after());
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    a.call(
        "PrService/SetViewed",
        json!({"pr": pr_ref(), "paths": ["src/scope.ts", "src/store.rs"], "viewed": true}),
    )
    .await;
    assert!(file_viewed(&a, "src/scope.ts").await && file_viewed(&a, "src/store.rs").await);
    // A new head changes scope.ts once more and leaves store.rs as it was.
    let mut scope = fixture::scope_after();
    scope[0] = "// Scope fixture, edited.".into();
    publish(&forge, &base, "h2", &scope);
    assert!(
        !file_viewed(&a, "src/scope.ts").await,
        "A new change starts afresh"
    );
    assert!(
        file_viewed(&a, "src/store.rs").await,
        "The same change keeps its mark"
    );
}

#[actix_rt::test]
async fn a_container_of_a_removed_symbol_goes_to_the_old_side() {
    let (base, forge) = start().await;
    let lines = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
    // A change that only deletes: the old file is parsed (G4a), so the removed method is a symbol of its own.
    let before = lines(
        "export class Store {\n  keep(): number {\n    return 1;\n  } // keep\n  gone(): number {\n    return 2;\n  }\n}",
    );
    let after = lines("export class Store {\n  keep(): number {\n    return 1;\n  } // keep\n}");
    {
        let mut f = forge.lock().unwrap();
        let mut p = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1");
        p["merge_base"] = json!("mb");
        p["changed_files"] = json!(1);
        p.as_object_mut().unwrap().remove("additions");
        p.as_object_mut().unwrap().remove("deletions");
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.diffs
            .insert(key("o/r", 1), file_diff("src/store.ts", &before, &after));
        f.files.insert("h1:src/store.ts".into(), text(&after));
        f.files.insert("mb:src/store.ts".into(), text(&before));
    }
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let r = parts(&a, "src/store.ts").await;
    let rows = r["symbols"].as_array().unwrap();
    let row = |name: &str| {
        rows.iter()
            .find(|s| s["name"].as_str().unwrap_or_default().contains(name))
            .unwrap_or_else(|| panic!("{name}: {r}"))
    };
    let (store, gone) = (row("Store"), row("gone"));
    assert_eq!(gone["change"], "removed", "{r}");
    assert_eq!(gone["side"], "before");
    assert_eq!(
        store["side"], "before",
        "The class row goes where its removed method was: {r}"
    );
    assert_eq!(store["line"], gone["line"]);
    assert_eq!(
        store["end"].as_u64(),
        Some(8),
        "The class ends on old line 8 (new line 5): {r}"
    );
}

#[actix_rt::test]
async fn an_edited_symbol_whose_first_change_is_a_deletion_goes_to_its_new_definition() {
    let (base, forge) = start().await;
    let lines = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
    // A line replaced: the diff shows the old line first, so the symbol's first change is on the old side.
    let before = lines("export class Store {\n  keep(): number {\n    return 1;\n  }\n}");
    let after = lines("export class Store {\n  keep(): number {\n    return 2;\n  }\n}");
    {
        let mut f = forge.lock().unwrap();
        let mut p = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1");
        p["merge_base"] = json!("mb");
        p["changed_files"] = json!(1);
        p.as_object_mut().unwrap().remove("additions");
        p.as_object_mut().unwrap().remove("deletions");
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.diffs
            .insert(key("o/r", 1), file_diff("src/store.ts", &before, &after));
        f.files.insert("h1:src/store.ts".into(), text(&after));
        f.files.insert("mb:src/store.ts".into(), text(&before));
    }
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let r = parts(&a, "src/store.ts").await;
    let keep = r["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"].as_str().unwrap_or_default().contains("keep"))
        .unwrap_or_else(|| panic!("{r}"));
    assert_eq!(keep["change"], "modified", "{r}");
    // The page marks only new lines: the row names the method's new lines, 2 to 4, so its jump marks it.
    assert_eq!(keep["side"], "after", "{r}");
    assert_eq!(keep["line"].as_u64(), Some(2), "{r}");
    assert_eq!(keep["end"].as_u64(), Some(4), "{r}");
}
