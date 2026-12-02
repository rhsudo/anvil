//! Code structure in a PR's diff through Anvil's API against the mock Forgejo: provisional crumbs from the patch's
//! hunk headers, breadcrumbs from the parsed head text, the old side read at the merge base for a hunk that only
//! deletes, show scope and collapsing it, Show function signature as a pin, and a language turned off in Settings.
//!
//! The files are the donor's `src/scope.ts` and `src/store.rs` from its syntax-scope fixture
//! (`crates/core/tests/support/syntax_scope_fixture.rs`); the expected crumbs are the ones its unit test asserts.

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

async fn forge_with_pr() -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        let mut p = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1");
        p["merge_base"] = json!("mb");
        (p["additions"], p["deletions"]) = (json!(8), json!(9));
        p["changed_files"] = json!(2);
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        let (scope_before, scope_after) = (fixture::scope_before(), fixture::scope_after());
        let (store_before, store_after) = (fixture::store_before(), fixture::store_after());
        f.diffs.insert(
            key("o/r", 1),
            file_diff("src/scope.ts", &scope_before, &scope_after)
                + &file_diff("src/store.rs", &store_before, &store_after),
        );
        f.files.insert("h1:src/scope.ts".into(), text(&scope_after));
        f.files.insert("h1:src/store.rs".into(), text(&store_after));
        f.files
            .insert("mb:src/store.rs".into(), text(&store_before));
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

fn reads(forge: &Shared, sha: &str) -> usize {
    let at = format!("{sha}:");
    forge
        .lock()
        .unwrap()
        .reads
        .iter()
        .filter(|r| r.starts_with(&at))
        .count()
}

fn hunks(r: &Value) -> Vec<Value> {
    r["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.get("hunk").cloned())
        .collect()
}

/// Each hunk's crumbs, outermost first.
fn crumbs(r: &Value) -> Vec<Vec<String>> {
    hunks(r)
        .iter()
        .map(|h| {
            h["crumbs"]
                .as_array()
                .map(|c| {
                    c.iter()
                        .map(|c| c["crumb"].as_str().unwrap().to_string())
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

#[actix_rt::test]
async fn without_structure_hunks_name_their_header_and_nothing_is_read() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;
    let r = a
        .call(
            "PrService/GetFileParts",
            json!({"pr": pr_ref(), "path": "src/store.rs"}),
        )
        .await;
    let first = &hunks(&r)[0]["crumbs"][0];
    assert_eq!(first["provisional"], true, "{r}");
    // The header names the nearest definition line above the hunk, as git does.
    assert_eq!(first["crumb"], "pub struct StoreBridge");
    assert!(
        first.get("reveal").is_none(),
        "Nothing reveals from a header"
    );
    assert_eq!(reads(&forge, "h1") + reads(&forge, "mb"), 0);
}

#[actix_rt::test]
async fn breadcrumbs_come_from_the_parsed_file_and_a_deleted_line_from_the_old_side_at_the_merge_base()
 {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;
    let ask = json!({"pr": pr_ref(), "path": "src/store.rs", "structure": true});
    let r = a.call("PrService/GetFileParts", ask.clone()).await;
    assert_eq!(
        crumbs(&r),
        [
            vec!["impl StoreBridge"],
            vec!["impl StoreBridge", "fn save"],
            vec!["trait Bridge"],
            vec!["fn cleanup"],
            vec!["mod tests", "fn saves_items"]
        ]
    );
    let save = &hunks(&r)[1];
    assert_eq!(save["crumbs"][0]["keyword"], "impl");
    assert_eq!(save["crumbs"][1]["jumpLabel"], "Go to function save");
    assert_eq!(
        save["crumbsSpoken"],
        "In store.rs, impl StoreBridge, function save"
    );
    assert_eq!(hunks(&r)[0]["revealLabel"], "Show whole impl block");
    assert_eq!(
        (reads(&forge, "h1"), reads(&forge, "mb")),
        (1, 1),
        "The old side is read at the merge base"
    );
    // Both sides are parsed once per commit.
    a.call("PrService/GetFileParts", ask).await;
    assert_eq!((reads(&forge, "h1"), reads(&forge, "mb")), (1, 1));
}

#[actix_rt::test]
async fn show_scope_shows_a_short_function_whole_until_collapsed_and_a_long_ones_signature_pins_above_its_hunk()
 {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;
    let ask = |extra: Value| {
        let mut body = json!({"pr": pr_ref(), "path": "src/scope.ts", "structure": true});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    let r = a.call("PrService/GetFileParts", ask(json!({}))).await;
    // resolvePaths() is lines 4–12: shown whole.
    let first = &hunks(&r)[0];
    assert_eq!(first["scopeKey"], "4-12");
    assert_eq!(first["collapseLabel"], "Collapse function");
    assert_eq!(first["rangeLabel"], "L4–12");
    assert_eq!(
        reads(&forge, "mb"),
        0,
        "No hunk only deletes: the old side is not read"
    );
    // Collapsed: plain context, and Show whole function again.
    let r = a
        .call(
            "PrService/GetFileParts",
            ask(json!({"collapsed": ["4-12"]})),
        )
        .await;
    let first = &hunks(&r)[0];
    assert!(first.get("scopeKey").is_none());
    assert_eq!(first["revealLabel"], "Show whole function");
    // migrate() is past the cap: its signature pins above its hunk, as a hunk of its own with no crumbs.
    let migrate = hunks(&r)
        .into_iter()
        .find(|h| h["crumbs"][0]["crumb"] == "function migrate()")
        .unwrap();
    assert_eq!(migrate["revealLabel"], "Show function signature");
    let before = hunks(&r).len();
    let shown = a
        .call(
            "PrService/GetFileParts",
            ask(json!({"collapsed": ["4-12"], "shows": [{"reveal": migrate["reveal"], "afterReveals": 0}]})),
        )
        .await;
    assert_eq!(
        hunks(&shown).len(),
        before + 1,
        "The signature is a hunk of its own"
    );
    let labels: Vec<Value> = hunks(&shown)
        .iter()
        .map(|h| h["rangeLabel"].clone())
        .collect();
    let pinned = hunks(&shown)
        .into_iter()
        .find(|h| h["rangeLabel"] == format!("L{}", migrate["reveal"]["start"]))
        .unwrap_or_else(|| panic!("{labels:?}"));
    assert!(pinned.get("crumbs").is_none(), "{pinned}");
    let migrate = hunks(&shown)
        .into_iter()
        .find(|h| h["crumbs"][0]["crumb"] == "function migrate()")
        .unwrap();
    assert!(migrate.get("reveal").is_none(), "Nothing left to show");
}

#[actix_rt::test]
async fn a_language_turned_off_in_settings_has_no_crumbs_and_reads_nothing() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&forge_url, &dir).await;
    let settings = a.call("SettingsService/GetSettings", json!({})).await;
    let mut s = settings["settings"].clone();
    s["codeIntelligence"] =
        json!({"enabled": true, "showScope": true, "disabledLanguages": ["rust"]});
    a.call("SettingsService/UpdateSettings", json!({"settings": s}))
        .await;
    let r = a
        .call(
            "PrService/GetFileParts",
            json!({"pr": pr_ref(), "path": "src/store.rs", "structure": true}),
        )
        .await;
    assert!(crumbs(&r).iter().all(Vec::is_empty), "{r}");
    assert_eq!(reads(&forge, "h1") + reads(&forge, "mb"), 0);
    // TypeScript is still on.
    let r = a
        .call(
            "PrService/GetFileParts",
            json!({"pr": pr_ref(), "path": "src/scope.ts", "structure": true}),
        )
        .await;
    assert_eq!(crumbs(&r)[0], ["function resolvePaths()"]);
}
