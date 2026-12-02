//! Quiet changes and moved code through Anvil's API against the mock Forgejo: a respaced file is one bar under the
//! default filter and plain code without it; a comment-only hunk is a bar only when comments are hidden; a function
//! moved between two files gets a note at each end and its old copy jumps to the new; a rename with unchanged contents
//! is flagged from the diff and shows whole on request.

#[path = "../../core/tests/support/syntax_scope_fixture.rs"]
mod fixture;
mod support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;

fn lines(text: &str) -> Vec<String> {
    text.lines().map(String::from).collect()
}

fn file_diff(path: &str, before: &str, after: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n{}\n",
        fixture::patch_of(&lines(before), &lines(after), true)
    )
}

const FORMATTED_BEFORE: &str = "export function sum(a: number, b: number) {\n  return a+b;\n}\n\nexport const zero = sum(0,0);\n";
const FORMATTED_AFTER: &str = "export function sum(a: number, b: number) {\n  return a + b;\n}\n\nexport const zero = sum(0, 0);\n";

const COMMENT_BEFORE: &str =
    "// Adds two numbers.\nexport function add(a: number, b: number) {\n  return a + b;\n}\n";
const COMMENT_AFTER: &str = "// Adds two numbers together.\nexport function add(a: number, b: number) {\n  return a + b;\n}\n";

/// Long enough to be a move candidate (at least 3 lines and 40 tokens).
const MOVED: &str = "export function totalPrice(items: { price: number; count: number }[], tax: number) {\n  let total = 0;\n  for (const item of items) {\n    total += item.price * item.count;\n  }\n  return Math.round(total * (1 + tax) * 100) / 100;\n}\n";
const KEEP_A: &str = "export const a = 1;\n";
const KEEP_B: &str = "export const b = 2;\n";

async fn forge_with_pr() -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        let mut p = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1");
        p["merge_base"] = json!("mb");
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        let from_before = format!("{KEEP_A}\n{MOVED}");
        let to_after = format!("{KEEP_B}\n{MOVED}");
        f.diffs.insert(
            key("o/r", 1),
            file_diff("src/fmt.ts", FORMATTED_BEFORE, FORMATTED_AFTER)
                + &file_diff("src/comment.ts", COMMENT_BEFORE, COMMENT_AFTER)
                + &file_diff("src/from.ts", &from_before, KEEP_A)
                + &file_diff("src/to.ts", KEEP_B, &to_after)
                + "diff --git a/src/old.ts b/src/new.ts\nsimilarity index 100%\nrename from src/old.ts\nrename to src/new.ts\n",
        );
        for (path, text) in [
            ("src/fmt.ts", FORMATTED_AFTER.to_owned()),
            ("src/comment.ts", COMMENT_AFTER.to_owned()),
            ("src/from.ts", KEEP_A.to_owned()),
            ("src/to.ts", to_after),
            ("src/new.ts", KEEP_A.to_owned()),
        ] {
            f.files.insert(format!("h1:{path}"), text);
        }
        // The old sides at the merge base, for the removed symbols' rows.
        f.files.insert("mb:src/from.ts".into(), from_before.clone());
        f.files.insert("mb:src/to.ts".into(), KEEP_B.to_owned());
    }
    (base, forge)
}

async fn ready(forge_url: &str, dir: &tempfile::TempDir) -> Anvil {
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    a
}

fn pr_ref() -> Value {
    json!({"owner": "o", "repo": "r", "index": 1})
}

fn hunks(r: &Value) -> Vec<Value> {
    r["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.get("hunk").cloned())
        .collect()
}

async fn parts(a: &Anvil, path: &str, extra: Value) -> Value {
    let mut body = json!({"pr": pr_ref(), "path": path, "structure": true});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    a.call("PrService/GetFileParts", body).await
}

const DEFAULTS: fn() -> Value = || json!({"whitespace": true, "formatting": true});

#[actix_rt::test]
async fn a_respaced_file_is_one_quiet_bar_under_the_default_filter_and_code_without_it() {
    let (forge_url, _forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;

    let r = parts(&a, "src/fmt.ts", json!({"quiet": DEFAULTS()})).await;
    assert_eq!(r["noise"]["allHidden"], true, "{r}");
    assert_eq!(r["noise"]["word"], "Spaces", "{r}");
    assert!(
        hunks(&r)
            .iter()
            .all(|h| h["noiseLabel"] == "Whitespace only"),
        "{r}"
    );
    // Nothing in the outline is real code.
    let symbols = r["symbols"].as_array().cloned().unwrap_or_default();
    assert!(
        symbols
            .iter()
            .all(|s| s["item"] != true || s["quiet"].is_string()),
        "{r}"
    );

    // The outline counts only what shows; the respaced function is counted apart.
    assert_eq!(
        r["outlineSummary"],
        "No functions or classes changed beyond quiet changes · 1 symbol with quiet changes only",
        "{r}"
    );

    // Opened, the hunks show with their quiet lines dimmed.
    let r = parts(
        &a,
        "src/fmt.ts",
        json!({"quiet": DEFAULTS(), "shownNoise": ["file"]}),
    )
    .await;
    assert!(
        hunks(&r).iter().all(|h| h.get("noiseLabel").is_none()),
        "{r}"
    );
    assert!(
        hunks(&r)
            .iter()
            .any(|h| h["quietLines"].as_array().is_some_and(|l| !l.is_empty())),
        "{r}"
    );

    // With nothing hidden, it is plain code.
    let r = parts(&a, "src/fmt.ts", json!({})).await;
    assert!(r.get("noise").is_none(), "{r}");
    assert!(
        hunks(&r).iter().all(|h| h.get("noiseLabel").is_none()),
        "{r}"
    );
}

#[actix_rt::test]
async fn a_comment_only_hunk_is_a_bar_only_when_comments_are_hidden() {
    let (forge_url, _forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;

    let r = parts(&a, "src/comment.ts", json!({"quiet": DEFAULTS()})).await;
    assert!(r.get("noise").is_none(), "{r}");
    assert!(
        hunks(&r).iter().all(|h| h.get("noiseLabel").is_none()),
        "{r}"
    );

    let r = parts(
        &a,
        "src/comment.ts",
        json!({"quiet": {"whitespace": true, "formatting": true, "comments": true}}),
    )
    .await;
    assert_eq!(r["noise"]["label"], "Comments only", "{r}");
    assert_eq!(hunks(&r)[0]["noiseLabel"], "Comments only", "{r}");
    // The bar opens the whole hunk: its two changed rows and three of context.
    assert_eq!(hunks(&r)[0]["noiseLines"], 5, "{r}");
}

#[actix_rt::test]
async fn a_function_moved_to_another_file_has_a_note_at_each_end() {
    let (forge_url, _forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;

    let m = a.call("PrService/GetMoves", json!({"pr": pr_ref()})).await;
    assert_eq!(m["status"], "done", "{m}");
    assert_eq!(m["paths"], json!(["src/from.ts", "src/to.ts"]), "{m}");

    let to = parts(&a, "src/to.ts", json!({"moves": true})).await;
    let notes: Vec<Value> = hunks(&to)
        .iter()
        .flat_map(|h| h["moveNotes"].as_array().cloned().unwrap_or_default())
        .collect();
    assert_eq!(notes.len(), 1, "{to}");
    assert!(
        notes[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Moved from src/from.ts:3"),
        "{to}"
    );
    assert_eq!(notes[0]["otherPath"], "src/from.ts");
    assert_eq!(notes[0]["otherSide"], "before");
    let into = to["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "totalPrice")
        .cloned();
    assert_eq!(
        into.as_ref().map(|s| &s["moveInto"]),
        Some(&json!(true)),
        "{to}"
    );

    let from = parts(&a, "src/from.ts", json!({"moves": true})).await;
    let notes: Vec<Value> = hunks(&from)
        .iter()
        .flat_map(|h| h["moveNotes"].as_array().cloned().unwrap_or_default())
        .collect();
    assert_eq!(notes.len(), 1, "{from}");
    assert_eq!(notes[0]["otherPath"], "src/to.ts");
    // The old copy is not an item of its own: it jumps to the new one.
    let away = from["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "totalPrice")
        .cloned()
        .unwrap();
    assert_eq!(away["moveAway"], true, "{from}");
    assert_ne!(away["item"], true, "{from}");
    assert_eq!(away["movePath"], "src/to.ts");
    assert_eq!(away["moveLine"], 3);

    // Without `moves`, nothing is marked.
    let plain = parts(&a, "src/to.ts", json!({})).await;
    assert!(
        hunks(&plain).iter().all(|h| h.get("moveNotes").is_none()),
        "{plain}"
    );
}

#[actix_rt::test]
async fn a_rename_with_unchanged_contents_is_flagged_and_shows_whole_on_request() {
    let (forge_url, _forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    let r = a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let renamed = r["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "src/new.ts")
        .cloned()
        .unwrap();
    assert_eq!(renamed["unchangedMove"], true, "{r}");
    let other = r["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "src/fmt.ts")
        .cloned()
        .unwrap();
    assert!(other.get("unchangedMove").is_none(), "{r}");

    let whole = parts(&a, "src/new.ts", json!({"whole": true, "structure": false})).await;
    assert_eq!(hunks(&whole).len(), 1, "{whole}");
    // All context: nothing added or deleted.
    assert!(hunks(&whole)[0].get("added").is_none(), "{whole}");
}
