//! A PR's detail and diff through Anvil's API against the mock Forgejo, and the queue's unread state.
//!
//! Translates the donor's store cases from `pr-read-state.test.ts`: read progress survives a restart (115) and is
//! saved before it is shown (355). The diff cases follow the donor's data flow: the patch alone until the first
//! reveal, the file's text read once per commit, and one reload when the text disagrees with the diff.

#[path = "../../../core/tests/support/diff_gaps_fixture.rs"]
mod fixture;
use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;

fn whole_diff() -> String {
    format!(
        "diff --git a/src/gaps.ts b/src/gaps.ts\nindex 1111111..2222222 100644\n--- a/src/gaps.ts\n+++ b/src/gaps.ts\n{}\n\
         diff --git a/logo.png b/logo.png\nindex 3333333..4444444 100644\nBinary files a/logo.png and b/logo.png differ\n\
         diff --git a/old.txt b/old.txt\ndeleted file mode 100644\nindex 5555555..0000000\n--- a/old.txt\n+++ /dev/null\n@@ -1,3 +0,0 @@\n-a\n-b\n-c\n\
         diff --git a/new.txt b/new.txt\nnew file mode 100644\nindex 0000000..6666666\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,3 @@\n+x\n+y\n+z\n",
        fixture::gaps_patch()
    )
}

async fn forge_with_pr() -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        let mut p = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1");
        (p["additions"], p["deletions"]) = (json!(6), json!(5));
        p["changed_files"] = json!(4);
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.diffs.insert(key("o/r", 1), whole_diff());
        f.files
            .insert("h1:src/gaps.ts".into(), fixture::diff_gaps_after());
    }
    (base, forge)
}

fn pr_ref() -> Value {
    json!({"owner": "o", "repo": "r", "index": 1})
}

fn raw_calls(forge: &Shared) -> usize {
    forge
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.contains("/raw/"))
        .count()
}

/// The parts as `hunk L47–74 +2 −1` and `gap 75-147 (73)` lines.
fn shape(parts: &Value) -> Vec<String> {
    let n = |v: &Value| v.as_u64().map_or("?".into(), |n| n.to_string());
    parts
        .as_array()
        .unwrap()
        .iter()
        .map(|p| match (p.get("hunk"), p.get("gap")) {
            (Some(h), _) => format!(
                "hunk {} +{} −{}",
                h["rangeLabel"].as_str().unwrap(),
                n(&h["added"]),
                n(&h["deleted"])
            ),
            (_, Some(g)) => format!(
                "gap {}-{} ({})",
                n(&g["start"]),
                n(&g["end"]),
                n(&g["hidden"])
            ),
            _ => panic!("{p}"),
        })
        .collect()
}

/// Waits for the first sync, so no request of it is still running when the test ends.
async fn settle(a: &Anvil) {
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
}

fn unread_of(s: &Value) -> String {
    s["rows"][0]["unread"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_pr_lists_the_files_of_its_diff() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    settle(&a).await;
    let pr = a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    assert_eq!(pr["pr"]["url"], format!("{forge_url}/o/r/pulls/1"));
    assert_eq!(pr["pr"]["title"], "Change 1");
    assert_eq!(pr["description"], "Intent");
    // The header's age is a word from the server.
    assert!(
        pr["updated"]
            .as_str()
            .is_some_and(|u| u.starts_with("updated ")),
        "{pr}"
    );
    assert_eq!(
        pr["files"][0],
        json!({"path": "src/gaps.ts", "status": "modified", "additions": 3, "deletions": 2, "hasPatch": true})
    );
    assert_eq!(
        pr["files"][1],
        json!({"path": "logo.png", "status": "modified", "binary": true})
    );
    assert!(
        pr.get("diffWarning").is_none(),
        "The diff agrees with the PR's counts: {pr}"
    );
    // Forgejo counts with numstat; its .diff may line a moved line up differently: one more each way is not a loss.
    let counts = |adds: u64, dels: u64| {
        let p = &mut forge.lock().unwrap().prs[0];
        (p["additions"], p["deletions"]) = (json!(adds), json!(dels));
    };
    let files = |n: u64| forge.lock().unwrap().prs[0]["changed_files"] = json!(n);
    counts(5, 4);
    let pr = a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    assert!(pr.get("diffWarning").is_none(), "{pr}");
    // A diff cut short changes the net count.
    counts(9, 5);
    let pr = a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    assert_eq!(
        pr["diffWarning"],
        "Forgejo reports +9 −5 for this PR, but its diff shows +6 −5. Some changes may be missing."
    );
    // A whole file left out, even one with as many lines added as deleted.
    counts(6, 5);
    files(5);
    let pr = a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    assert_eq!(
        pr["diffWarning"],
        "Forgejo reports 5 changed files for this PR, but its diff shows 4. Some changes may be missing."
    );

    let (status, body) = call(
        &a.base,
        "PrService/GetPr",
        json!({"pr": {"owner": "o", "repo": "r"}}),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    let (status, _) = call(
        &a.base,
        "PrService/GetPr",
        json!({"pr": {"owner": "o", "repo": "r", "index": 9}}),
    )
    .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn gaps_reveal_from_the_files_text_read_once_on_the_first_reveal() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    settle(&a).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;

    let parts = |reveals: Value| json!({"pr": pr_ref(), "path": "src/gaps.ts", "reveals": reveals});
    let first = a.call("PrService/GetFileParts", parts(json!([]))).await;
    assert_eq!(
        shape(&first["parts"]),
        vec![
            "gap 1-46 (46)",
            "hunk L47–54 +2 −1",
            "gap 55-147 (93)",
            "hunk L148–154 +1 −1",
            "gap 155-? (?)"
        ]
    );
    assert_eq!(
        raw_calls(&forge),
        0,
        "The patch alone until the first reveal"
    );
    let slice = &first["parts"][1]["hunk"]["slices"][0];
    assert!(
        slice["patch"]
            .as_str()
            .unwrap()
            .contains("@@ -47,7 +47,8 @@"),
        "{slice}"
    );

    let down = a
        .call(
            "PrService/GetFileParts",
            parts(json!([{"gap": 1, "direction": "down"}])),
        )
        .await;
    assert_eq!(
        shape(&down["parts"]),
        vec![
            "gap 1-46 (46)",
            "hunk L47–74 +2 −1",
            "gap 75-147 (73)",
            "hunk L148–154 +1 −1",
            "gap 155-201 (47)"
        ]
    );
    let all = a
        .call(
            "PrService/GetFileParts",
            parts(json!([{"gap": 1, "direction": "down"}, {"gap": 1, "direction": "all"}])),
        )
        .await;
    assert_eq!(
        shape(&all["parts"]),
        vec!["gap 1-46 (46)", "hunk L47–154 +3 −2", "gap 155-201 (47)"]
    );
    assert_eq!(
        raw_calls(&forge),
        1,
        "The file's text is read once per commit"
    );
    assert!(down.get("gapStatus").is_none());

    let (status, _) = call(
        &a.base,
        "PrService/GetFileParts",
        json!({"pr": pr_ref(), "path": "nope.ts"}),
    )
    .await;
    assert_eq!(status, 400);
    let binary = a
        .call(
            "PrService/GetFileParts",
            json!({"pr": pr_ref(), "path": "logo.png", "reveals": [{"gap": 0}]}),
        )
        .await;
    assert!(
        binary.get("parts").is_none(),
        "A binary file has no hunks: {binary}"
    );
}

#[tokio::test]
async fn a_file_that_disagrees_with_the_diff_reloads_once_then_shows_the_patch_as_it_is() {
    let (forge_url, forge) = forge_with_pr().await;
    forge
        .lock()
        .unwrap()
        .files
        .insert("h1:src/gaps.ts".into(), fixture::diff_gaps_before());
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    settle(&a).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
    let r = a
        .call("PrService/GetFileParts", json!({"pr": pr_ref(), "path": "src/gaps.ts", "reveals": [{"gap": 1, "direction": "down"}]}))
        .await;
    assert_eq!(r["gapStatus"], "mismatch");
    assert_eq!(
        shape(&r["parts"])[1],
        "hunk L47–54 +2 −1",
        "Nothing revealed"
    );
    assert_eq!(
        raw_calls(&forge),
        2,
        "Read again once after reloading the PR"
    );
}

#[tokio::test]
async fn opening_a_pr_marks_it_read_and_new_commits_make_it_unread_again_across_a_restart() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let url = format!("{forge_url}/o/r/pulls/1");
    let push = |head: &str, at: &str| {
        let mut f = forge.lock().unwrap();
        (f.prs[0]["head"]["sha"], f.prs[0]["updated_at"]) = (json!(head), json!(at));
    };
    {
        let (now, _) = clock(NOW);
        let a = anvil(&db, now).await;
        a.sign_in(&forge_url).await;
        let s = a
            .snapshot(|s| idle(s) && rows(s) == vec![url.clone()])
            .await;
        assert_eq!(unread_of(&s), "", "The first sync is the baseline");

        push("h2", "2026-11-16T11:00:00Z");
        a.call("QueueService/Refresh", json!({})).await;
        let s = a.snapshot(|s| idle(s) && !unread_of(s).is_empty()).await;
        assert_eq!(unread_of(&s), "New commits since your last visit");
        let filtered = a
            .call(
                "QueueService/EditViewFilters",
                json!({"filters": {"readStatus": "unread"}}),
            )
            .await;
        assert_eq!(filtered, json!({}));
        a.snapshot(|s| rows(s) == vec![url.clone()]).await;

        a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;
        // Read now, so the Unread filter shows nothing.
        a.snapshot(|s| rows(s).is_empty()).await;
    }
    let (now, _) = clock(NOW);
    let a = anvil(&db, now).await;
    // The saved Unread filter still applies; the PR is read, so nothing shows until the filter is lifted.
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    a.call(
        "QueueService/EditViewFilters",
        json!({"filters": {"readStatus": "all"}}),
    )
    .await;
    let s = a
        .snapshot(|s| idle(s) && rows(s) == vec![url.clone()])
        .await;
    assert_eq!(unread_of(&s), "", "Read progress survives a restart");
}

#[tokio::test]
async fn a_deleted_file_shows_its_hunk_with_no_gap_bars_and_reads_no_text() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    settle(&a).await;
    let parts = |reveals: Value| json!({"pr": pr_ref(), "path": "old.txt", "reveals": reveals});
    for reveals in [json!([]), json!([{"gap": 1, "direction": "all"}])] {
        let r = a.call("PrService/GetFileParts", parts(reveals)).await;
        assert_eq!(shape(&r["parts"]), vec!["hunk old L1–3 +? −3"], "{r}");
    }
    assert_eq!(
        raw_calls(&forge),
        0,
        "A deleted file has no text at the head"
    );
}

#[tokio::test]
async fn an_added_file_shows_its_hunk_with_no_gap_bars_and_reads_no_text() {
    let (forge_url, forge) = forge_with_pr().await;
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    settle(&a).await;
    let parts = |reveals: Value| json!({"pr": pr_ref(), "path": "new.txt", "reveals": reveals});
    for reveals in [json!([]), json!([{"gap": 1, "direction": "all"}])] {
        let r = a.call("PrService/GetFileParts", parts(reveals)).await;
        assert_eq!(shape(&r["parts"]), vec!["hunk L1–3 +3 −?"], "{r}");
    }
    assert_eq!(
        raw_calls(&forge),
        0,
        "An added file's patch is its whole text"
    );
}
