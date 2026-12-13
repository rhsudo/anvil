//! The Commits tab through Anvil's API against the mock Forgejo: the PR's commits newest first, one commit's files
//! and parts read at that commit, its Viewed marks kept apart from the PR's (even for the very same change), the
//! commit marked when all its files are, the initial commit, and a sha that is not one of the PR's refused.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;

fn sha(n: u32) -> String {
    format!("{n:040x}")
}

const A_PATCH: &str = "@@ -1,2 +1,2 @@\n const a = 1;\n-const b = 2;\n+const b = 3;";

fn file_diff(path: &str, index: &str, patch: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex {index} 100644\n--- a/{path}\n+++ b/{path}\n{patch}\n"
    )
}

fn commit(n: u32, parents: &[u32], message: &str) -> Value {
    json!({
        "sha": sha(n),
        "html_url": format!("https://forge/o/r/commit/{}", sha(n)),
        "author": {"login": "ana"},
        "parents": parents.iter().map(|p| json!({"sha": sha(*p)})).collect::<Vec<_>>(),
        "commit": {"message": message, "author": {"name": "Ana", "date": format!("2026-11-0{n}T10:00:00Z")},
                   "committer": {"name": "Ana", "date": format!("2026-11-0{n}T10:00:00Z")}},
    })
}

/// Three commits: 1 starts the file, 2 changes `src/a.ts` exactly as the whole PR does, 3 adds a doc.
fn publish(forge: &Shared, base: &str) {
    let mut f = forge.lock().unwrap();
    f.prs = vec![pr(base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", &sha(3))];
    f.diffs.insert(
        key("o/r", 1),
        file_diff("src/a.ts", "1111111..2222222", A_PATCH),
    );
    f.commits.insert(
        key("o/r", 1),
        vec![
            // Newest first, as Forgejo lists them.
            commit(3, &[2], "Docs\n"),
            commit(2, &[1], "Bump b\n\nThree is right.\n"),
            commit(1, &[], "Start\n"),
        ],
    );
    f.commit_diffs.insert(
        sha(1),
        "diff --git a/src/a.ts b/src/a.ts\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/src/a.ts\n@@ -0,0 +1,2 @@\n+const a = 1;\n+const b = 2;\n".into(),
    );
    f.commit_diffs
        .insert(sha(2), file_diff("src/a.ts", "1111111..2222222", A_PATCH));
    f.commit_diffs.insert(
        sha(3),
        "diff --git a/docs/x.md b/docs/x.md\nnew file mode 100644\nindex 0000000..3333333\n--- /dev/null\n+++ b/docs/x.md\n@@ -0,0 +1 @@\n+# X\n".into(),
    );
    f.files.insert(
        format!("{}:src/a.ts", sha(2)),
        "const a = 1;\nconst b = 3;\n".into(),
    );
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

fn listed(r: &Value) -> Vec<(String, bool)> {
    r["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["subject"].as_str().unwrap().to_string(),
                c.get("viewed") == Some(&json!(true)),
            )
        })
        .collect()
}

async fn tick(a: &Anvil, commit: Option<String>, viewed: bool) -> Value {
    let mut body = json!({"pr": pr_ref(), "paths": ["src/a.ts"], "viewed": viewed});
    if let Some(c) = commit {
        body["commit"] = json!(c);
    }
    a.call("PrService/SetViewed", body).await
}

fn pr_file_viewed(r: &Value) -> bool {
    r["files"][0].get("viewed") == Some(&json!(true))
}

#[tokio::test]
async fn commits_list_newest_first_and_a_commit_reads_at_its_sha() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;

    let list = a
        .call("PrService/GetCommits", json!({"pr": pr_ref()}))
        .await;
    assert_eq!(
        listed(&list),
        [
            ("Docs".to_string(), false),
            ("Bump b".to_string(), false),
            ("Start".to_string(), false)
        ]
    );
    assert_eq!(list["commits"][1]["body"], "Three is right.");
    assert!(
        list.get("stats").is_none(),
        "a PR's stats are its Summary's"
    );
    assert_eq!(list["commits"][1]["parents"], json!([sha(1)]));

    let c = a
        .call(
            "PrService/GetCommit",
            json!({"pr": pr_ref(), "sha": sha(2)}),
        )
        .await;
    assert_eq!(c["parent"], sha(1));
    assert_eq!(c["commit"]["subject"], "Bump b");
    assert_eq!(c["files"][0]["path"], "src/a.ts");

    let parts = a
        .call(
            "PrService/GetFileParts",
            json!({"pr": pr_ref(), "path": "src/a.ts", "commit": sha(2), "structure": true}),
        )
        .await;
    assert!(!parts["parts"].as_array().unwrap().is_empty(), "{parts}");
    let reads = forge.lock().unwrap().reads.clone();
    assert!(
        reads.contains(&format!("{}:src/a.ts", sha(2))),
        "read at the commit: {reads:?}"
    );

    // The initial commit has no parent.
    let first = a
        .call(
            "PrService/GetCommit",
            json!({"pr": pr_ref(), "sha": sha(1)}),
        )
        .await;
    assert_eq!(
        first
            .get("parent")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        ""
    );
    assert_eq!(first["files"][0]["status"], "added");
}

#[tokio::test]
async fn a_commits_viewed_marks_never_mark_the_pr() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call("PrService/GetPr", json!({"pr": pr_ref()})).await;

    // Commit 2 changes src/a.ts exactly as the PR does: same content key, still separate marks.
    let r = tick(&a, Some(sha(2)), true).await;
    assert_eq!(r["files"][0]["viewed"], true);
    assert!(!pr_file_viewed(
        &a.call("PrService/GetPr", json!({"pr": pr_ref()})).await
    ));
    let c = a
        .call(
            "PrService/GetCommit",
            json!({"pr": pr_ref(), "sha": sha(2)}),
        )
        .await;
    assert_eq!(c["files"][0]["viewed"], true);
    assert_eq!(c["commit"]["viewed"], true, "its only file is viewed");
    let list = a
        .call("PrService/GetCommits", json!({"pr": pr_ref()}))
        .await;
    assert_eq!(listed(&list)[1], ("Bump b".to_string(), true));

    // The PR's own tick leaves the commit alone, and unticking the commit's file unmarks the commit.
    tick(&a, None, true).await;
    tick(&a, Some(sha(2)), false).await;
    assert!(pr_file_viewed(
        &a.call("PrService/GetPr", json!({"pr": pr_ref()})).await
    ));
    let list = a
        .call("PrService/GetCommits", json!({"pr": pr_ref()}))
        .await;
    assert_eq!(listed(&list)[1], ("Bump b".to_string(), false));
}

#[tokio::test]
async fn a_sha_that_is_not_one_of_the_prs_commits_is_refused() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    for sha in [sha(99), "abc".to_string()] {
        let (status, body) = call(
            &a.base,
            "PrService/GetCommit",
            json!({"pr": pr_ref(), "sha": sha}),
        )
        .await;
        assert_ne!(status, 200, "{body}");
    }
    // Refused before reading any diff.
    let calls = forge.lock().unwrap().calls.clone();
    assert!(!calls.iter().any(|c| c.contains(&sha(99))), "{calls:?}");
}

/// Two PRs of one repo: PR 2 holds commit 2 too (a branch off PR 1's), but not commit 3. What PR 1 read and cached
/// never answers for PR 2, and PR 2's ticks are PR 2's.
#[tokio::test]
async fn a_commit_cached_for_one_pr_never_answers_for_another() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    {
        let mut f = forge.lock().unwrap();
        f.prs
            .push(pr(&base, "o/r", 2, "ana", "2026-11-16T11:00:00Z", &sha(2)));
        f.diffs.insert(
            key("o/r", 2),
            file_diff("src/a.ts", "1111111..2222222", A_PATCH),
        );
        f.commits
            .insert(key("o/r", 2), vec![commit(2, &[1], "Bump b\n")]);
    }
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let two = json!({"owner": "o", "repo": "r", "index": 2});

    // PR 1 caches commit 3; PR 2 does not have it.
    a.call(
        "PrService/GetCommit",
        json!({"pr": pr_ref(), "sha": sha(3)}),
    )
    .await;
    let (status, body) = call(
        &a.base,
        "PrService/GetCommit",
        json!({"pr": two, "sha": sha(3)}),
    )
    .await;
    assert_ne!(status, 200, "{body}");

    // Both have commit 2: a tick through PR 2 leaves PR 1's commit unviewed.
    a.call(
        "PrService/GetCommit",
        json!({"pr": pr_ref(), "sha": sha(2)}),
    )
    .await;
    a.call(
        "PrService/SetViewed",
        json!({"pr": two, "paths": ["src/a.ts"], "viewed": true, "commit": sha(2)}),
    )
    .await;
    let one = a
        .call(
            "PrService/GetCommit",
            json!({"pr": pr_ref(), "sha": sha(2)}),
        )
        .await;
    assert!(one["files"][0].get("viewed").is_none(), "{one}");
    let other = a
        .call("PrService/GetCommit", json!({"pr": two, "sha": sha(2)}))
        .await;
    assert_eq!(other["files"][0]["viewed"], true);

    // Symbols of a commit's file are not ticked one by one.
    let (status, _) = call(
        &a.base,
        "PrService/SetViewed",
        json!({"pr": two, "paths": ["src/a.ts"], "ids": ["x"], "viewed": true, "commit": sha(2)}),
    )
    .await;
    assert_ne!(status, 200);
}
