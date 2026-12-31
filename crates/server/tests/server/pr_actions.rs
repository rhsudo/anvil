//! PR actions (G11) through Anvil's API against the mock Forgejo: each write is the one Forgejo takes, pinned to the
//! head the page showed, sent once, refused with Forgejo's words, and answered with the PR as it is after.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;

async fn setup(author: &str) -> (Anvil, Shared, tempfile::TempDir) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, author, "2026-11-16T10:00:00Z", "h1")];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.branches
            .insert("o/r:branch-1".into(), json!({"name": "branch-1"}));
        f.labels.insert(
            "o/r".into(),
            vec![
                json!({"id": 1, "name": "bug", "color": "ee0701"}),
                json!({"id": 2, "name": "docs", "color": "#0075ca"}),
            ],
        );
        f.milestones
            .insert("o/r".into(), vec![json!({"id": 3, "title": "v1"})]);
        f.people = vec!["ana".into(), "bo".into(), LOGIN.into()];
    }
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    (a, forge, dir)
}

fn pr_ref() -> Value {
    json!({"pr": {"owner": "o", "repo": "r", "index": 1}})
}

fn with(extra: Value) -> Value {
    let mut v = pr_ref();
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v
}

async fn act(a: &Anvil, extra: Value) -> Value {
    a.call("PrService/RunPrAction", with(extra)).await
}

/// Lets the sync a write started finish before the test's runtime goes away.
async fn settle(a: &Anvil) {
    a.snapshot(idle).await;
}

fn writes(forge: &Shared) -> Vec<(String, Value)> {
    forge.lock().unwrap().writes.clone()
}

#[tokio::test]
async fn merging_sends_the_style_title_and_head_then_answers_merged() {
    let (a, forge, _d) = setup("ana").await;
    let got = a.call("PrService/GetPrActions", pr_ref()).await["actions"].clone();
    assert_eq!(got["state"], "open");
    assert_eq!(got["methods"][0]["id"], "merge");
    assert!(got["blocked"].get("merge").is_none(), "{got}");
    assert!(
        got["blocked"]["delete-branch"]
            .as_str()
            .unwrap()
            .contains("Merge or close")
    );

    // A schedule that ran leaves its event last; a merged PR no longer has one.
    forge
        .lock()
        .unwrap()
        .timeline
        .insert(key("o/r", 1), vec![json!({"type": "pull_scheduled_merge"})]);
    let after = act(&a, json!({"kind": "merge", "headSha": "h1", "method": "merge", "title": "Change 1 (#1)", "deleteBranch": true})).await;
    assert_eq!(after["actions"]["state"], "merged", "{after}");
    assert!(
        after["actions"].get("autoMergeScheduled").is_none(),
        "{after}"
    );
    let w = writes(&forge);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, "POST /api/v1/repos/o/r/pulls/1/merge");
    assert_eq!(w[0].1["Do"], "merge");
    assert_eq!(w[0].1["MergeTitleField"], "Change 1 (#1)");
    assert_eq!(w[0].1["head_commit_id"], "h1");
    assert_ne!(w[0].1["force_merge"], true, "a plain merge forces nothing");
    assert_eq!(w[0].1["delete_branch_after_merge"], true);
    settle(&a).await;
}

#[tokio::test]
async fn a_moved_head_or_a_disallowed_style_writes_nothing() {
    let (a, forge, _d) = setup("ana").await;
    let moved = a
        .refused(
            "PrService/RunPrAction",
            with(json!({"kind": "merge", "headSha": "old", "method": "merge"})),
        )
        .await;
    assert!(moved.contains("new commits"), "{moved}");
    let squash = a
        .refused(
            "PrService/RunPrAction",
            with(json!({"kind": "merge", "headSha": "h1", "method": "squash"})),
        )
        .await;
    assert!(squash.contains("does not allow"), "{squash}");
    assert!(writes(&forge).is_empty());
}

#[tokio::test]
async fn a_refused_write_returns_forgejos_words_and_is_not_retried() {
    let (a, forge, _d) = setup("ana").await;
    let merge = "POST /api/v1/repos/o/r/pulls/1/merge";
    forge
        .lock()
        .unwrap()
        .refuse
        .insert(merge.into(), (409, "head out of date".into()));
    let body = with(json!({"kind": "merge", "headSha": "h1", "method": "merge"}));
    let r = a.refused("PrService/RunPrAction", body.clone()).await;
    assert_eq!(r, "Forgejo refused it: head out of date");
    assert_eq!(writes(&forge).len(), 1, "sent once");
    // Forgejo's 405 (not allowed to merge now) reaches the client without its message.
    forge
        .lock()
        .unwrap()
        .refuse
        .insert(merge.into(), (405, "Not enough approvals".into()));
    let r = a.refused("PrService/RunPrAction", body).await;
    assert!(r.contains("would not merge"), "{r}");
    settle(&a).await;
}

#[tokio::test]
async fn auto_merge_is_scheduled_while_checks_run_and_cancelled() {
    let (a, forge, _d) = setup("ana").await;
    forge.lock().unwrap().statuses.insert(
        "h1".into(),
        vec![json!({"context": "ci", "status": "pending"})],
    );
    let got = a.call("PrService/GetPrActions", pr_ref()).await["actions"].clone();
    assert!(got["blocked"].get("auto-merge").is_none(), "{got}");
    let on = act(
        &a,
        json!({"kind": "auto-merge", "headSha": "h1", "method": "merge"}),
    )
    .await;
    assert_eq!(on["actions"]["autoMergeScheduled"], true, "{on}");
    assert_eq!(writes(&forge)[0].1["merge_when_checks_succeed"], true);
    let off = act(&a, json!({"kind": "cancel-auto-merge", "headSha": "h1"})).await;
    assert!(off["actions"].get("autoMergeScheduled").is_none(), "{off}");
    assert_eq!(
        writes(&forge)[1].0,
        "DELETE /api/v1/repos/o/r/pulls/1/merge"
    );
    settle(&a).await;
}

#[tokio::test]
async fn update_draft_close_reopen_and_delete_branch() {
    let (a, forge, _d) = setup(LOGIN).await;
    act(&a, json!({"kind": "update-rebase", "headSha": "h1"})).await;
    let draft = act(&a, json!({"kind": "convert-draft", "headSha": "h1"})).await;
    assert_eq!(draft["actions"]["title"], "WIP: Change 1");
    assert_eq!(draft["actions"]["draft"], true);
    let ready = act(&a, json!({"kind": "mark-ready", "headSha": "h1"})).await;
    assert_eq!(ready["actions"]["title"], "Change 1");
    let closed = act(
        &a,
        json!({"kind": "close", "headSha": "h1", "comment": "Superseded by #2"}),
    )
    .await;
    assert_eq!(closed["actions"]["state"], "closed");
    assert!(
        closed["actions"]["blocked"].get("delete-branch").is_none(),
        "{closed}"
    );
    act(&a, json!({"kind": "delete-branch", "headSha": "h1"})).await;
    let gone = a.call("PrService/GetPrActions", pr_ref()).await["actions"].clone();
    assert!(
        gone["blocked"]["reopen"]
            .as_str()
            .unwrap()
            .contains("deleted")
    );
    let calls: Vec<String> = writes(&forge).into_iter().map(|(c, _)| c).collect();
    assert_eq!(
        calls,
        [
            "POST /api/v1/repos/o/r/pulls/1/update",
            "PATCH /api/v1/repos/o/r/pulls/1",
            "PATCH /api/v1/repos/o/r/pulls/1",
            // Ready at a head with no CI result: its label, made first.
            "POST /api/v1/repos/o/r/labels",
            "POST /api/v1/repos/o/r/issues/1/labels",
            "POST /api/v1/repos/o/r/issues/1/comments",
            "PATCH /api/v1/repos/o/r/pulls/1",
            "DELETE /api/v1/repos/o/r/branches/branch-1",
        ]
    );
    assert!(
        forge
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| c.ends_with("/pulls/1/update"))
    );
    settle(&a).await;
}

/// The edit starts no CI, the label after it does: made when the repository lacks it, taken off and added again for a
/// second time out of WIP, and not added at a head that passed.
#[tokio::test]
async fn mark_ready_starts_ci_with_the_label_once_per_head() {
    let (a, forge, _d) = setup(LOGIN).await;
    let status = |state: &str| {
        let mut f = forge.lock().unwrap();
        f.statuses
            .insert("h1".into(), vec![status("h1", "ci", state)]);
        f.writes.clear();
    };
    let calls = || -> Vec<String> {
        let short = |c: String| c.replace("/api/v1/repos/o/r/", "");
        writes(&forge).into_iter().map(|(c, _)| short(c)).collect()
    };
    let redo = async || {
        act(&a, json!({"kind": "convert-draft", "headSha": "h1"})).await;
        act(&a, json!({"kind": "mark-ready", "headSha": "h1"})).await
    };
    // A WIP PR's own run was skipped: that is no pass.
    status("skipped");
    let ready = redo().await;
    assert_eq!(ready["actions"]["title"], "Change 1");
    assert_eq!(ready["actions"]["labels"][0]["name"], "run-ci");
    assert_eq!(
        calls(),
        [
            "PATCH pulls/1",
            "PATCH pulls/1",
            "POST labels",
            "POST issues/1/labels",
        ]
    );

    status("failure");
    redo().await;
    let id = forge.lock().unwrap().labels["o/r"][2]["id"].clone();
    assert_eq!(
        calls(),
        [
            "PATCH pulls/1".to_owned(),
            format!("DELETE issues/1/labels/{id}"),
            "PATCH pulls/1".into(),
            "POST issues/1/labels".into(),
        ]
    );

    status("success");
    redo().await;
    let after = calls();
    assert!(!after.iter().any(|c| c.starts_with("POST")), "{after:?}");

    // The edit landed, the label didn't: the reader hears which label to add.
    status("failure");
    let add = "POST /api/v1/repos/o/r/issues/1/labels".to_owned();
    let refusal = (403, "no".into());
    forge.lock().unwrap().refuse.insert(add, refusal);
    act(&a, json!({"kind": "convert-draft", "headSha": "h1"})).await;
    let ask = with(json!({"kind": "mark-ready", "headSha": "h1"}));
    let said = a.refused("PrService/RunPrAction", ask).await;
    assert!(said.contains("Add the label `run-ci`"), "{said}");
    settle(&a).await;
}

#[tokio::test]
async fn people_labels_and_milestone_edits() {
    let (a, forge, _d) = setup("ana").await;
    let c = a.call("PrService/GetPrCandidates", pr_ref()).await;
    assert_eq!(c["labels"][1]["color"], "0075ca");
    assert_eq!(c["milestones"][0]["title"], "v1");
    let edit = |field: &str, add: Value, remove: Value| {
        with(json!({"field": field, "add": add, "remove": remove}))
    };

    let r = a
        .call(
            "PrService/EditPrPeople",
            edit("reviewers", json!(["bo"]), json!([])),
        )
        .await;
    assert_eq!(
        r["actions"]["reviewers"][0],
        json!({"login": "bo", "verdict": "pending"})
    );
    let refused = a
        .refused(
            "PrService/EditPrPeople",
            edit("reviewers", json!(["ana"]), json!([])),
        )
        .await;
    assert!(refused.contains("does not take"), "the author: {refused}");

    a.call(
        "PrService/EditPrPeople",
        edit("labels", json!(["1", "2"]), json!([])),
    )
    .await;
    let l = a
        .call(
            "PrService/EditPrPeople",
            edit("labels", json!([]), json!(["1"])),
        )
        .await;
    assert_eq!(l["actions"]["labels"][0]["name"], "docs");
    let none = a
        .refused(
            "PrService/EditPrPeople",
            edit("labels", json!(["9"]), json!([])),
        )
        .await;
    assert!(none.contains("no label"), "{none}");

    a.call(
        "PrService/EditPrPeople",
        edit("assignees", json!(["bo"]), json!([])),
    )
    .await;
    let m = a
        .call(
            "PrService/EditPrPeople",
            with(json!({"field": "milestone", "milestoneId": 3})),
        )
        .await;
    assert_eq!(m["actions"]["milestone"]["title"], "v1");
    assert_eq!(m["actions"]["assignees"], json!(["bo"]));
    // Setting the same milestone again sends nothing.
    a.call(
        "PrService/EditPrPeople",
        with(json!({"field": "milestone", "milestoneId": 3})),
    )
    .await;

    let calls: Vec<(String, Value)> = writes(&forge);
    let names: Vec<&str> = calls.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(
        names,
        [
            "POST /api/v1/repos/o/r/pulls/1/requested_reviewers",
            "POST /api/v1/repos/o/r/issues/1/labels",
            "DELETE /api/v1/repos/o/r/issues/1/labels/1",
            "PATCH /api/v1/repos/o/r/pulls/1",
            "PATCH /api/v1/repos/o/r/pulls/1",
        ]
    );
    assert_eq!(calls[1].1["labels"], json!([1, 2]), "added in one request");
    assert_eq!(calls[4].1["milestone"], 3);
    settle(&a).await;
}

#[tokio::test]
async fn a_reader_without_write_access_is_told_why() {
    let (a, forge, _d) = setup("ana").await;
    forge.lock().unwrap().repos.insert(
        "o/r".into(),
        json!({"full_name": "o/r", "permissions": {"push": false}, "allow_merge_commits": true}),
    );
    let got = a.call("PrService/GetPrActions", pr_ref()).await["actions"].clone();
    assert!(
        got["blocked"]["merge"]
            .as_str()
            .unwrap()
            .contains("write permission")
    );
    assert!(
        got["editBlocked"]["labels"]
            .as_str()
            .unwrap()
            .contains("write access to o/r")
    );
}

/// Forgejo can do a write and still answer with an error (a proxy's timeout, a late failure), and its work can land
/// after its answer. A fresh read decides: an update that moved the branch and left it current happened, and so did a
/// merge that merged; a moved head still behind its base is someone's push, not the update.
#[tokio::test]
async fn a_write_that_happened_is_done_whatever_forgejo_answered() {
    let (a, forge, _d) = setup(LOGIN).await;
    let update = "POST /api/v1/repos/o/r/pulls/1/update".to_string();
    let run = |kind: &'static str| {
        a.call(
            "PrService/RunPrAction",
            with(json!({"kind": kind, "headSha": "h1", "method": "merge"})),
        )
    };
    {
        let mut f = forge.lock().unwrap();
        f.refuse
            .insert(update.clone(), (500, "context deadline exceeded".into()));
        f.compares.insert("o/r:h2...main".into(), 3);
        f.compares.insert("o/r:h3...main".into(), 0);
    }
    // Nothing moved: the error stands.
    let refused = a
        .refused(
            "PrService/RunPrAction",
            with(json!({"kind": "update-merge", "headSha": "h1"})),
        )
        .await;
    assert!(refused.contains("(500)"), "{refused}");

    // The head moved but is still behind: a push, not the update.
    forge
        .lock()
        .unwrap()
        .moves_head
        .insert(update.clone(), ("h2".into(), 0));
    let pushed = a
        .refused(
            "PrService/RunPrAction",
            with(json!({"kind": "update-merge", "headSha": "h1"})),
        )
        .await;
    assert!(pushed.contains("(500)"), "{pushed}");

    // The update lands half a second after Forgejo's error answer: the second read sees it.
    {
        let mut f = forge.lock().unwrap();
        f.prs[0]["head"]["sha"] = json!("h1");
        f.moves_head.insert(update, ("h3".into(), 500));
    }
    let done = run("update-merge").await;
    assert_eq!(done["actions"]["headSha"], "h3", "{done}");

    // A merge that merged though its answer was an error.
    {
        let mut f = forge.lock().unwrap();
        f.prs[0]["head"]["sha"] = json!("h1");
        let merge = "POST /api/v1/repos/o/r/pulls/1/merge".to_string();
        f.refuse
            .insert(merge.clone(), (500, "context deadline exceeded".into()));
        f.done_anyway.insert(merge);
    }
    let merged = run("merge").await;
    assert_eq!(merged["actions"]["state"], "merged", "{merged}");
    settle(&a).await;
}

/// Overnight work, "merges PRs": a running queue item whose goal has PR #1 (head `hm`) in a repository whose origin
/// is `o/r`, the point of contact set; each gate is opened in turn, so each refusal is the next gate's.
#[tokio::test]
async fn the_contacts_merge_is_refused_until_every_gate_passes() {
    let (a, forge, dir) = setup("ana").await;
    forge.lock().unwrap().prs[0]["head"]["sha"] = json!("hm");
    let base = forge.lock().unwrap().prs[0]["html_url"]
        .as_str()
        .unwrap()
        .split("/o/r/")
        .next()
        .unwrap()
        .to_owned();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["remote", "add", "origin", &format!("{base}/o/r.git")],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let cwd = repo.to_str().unwrap();
    let pool = &a.actors.pool;
    let sql = |q: &'static str| sqlx::query(q);
    sql("INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
         VALUES ('iss', ?, 's', 'claude', 'T', 'B', 'saved', 0, 0)")
    .bind(cwd)
    .execute(pool)
    .await
    .unwrap();
    sql("INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g', 'iss', 'g', 'G', ?, 'claude', 'ready', 0, 0)")
    .bind(cwd)
    .execute(pool)
    .await
    .unwrap();
    sql("INSERT INTO goal_groups (goal_id, n, title, state, pr_url, pr_number) VALUES ('g', 1, 'One', 'closed', ?, 1)")
        .bind(format!("{base}/o/r/pulls/1"))
        .execute(pool)
        .await
        .unwrap();
    sql(
        "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms, reader_merges) \
         VALUES ('iss', ?, 0, 'running', 'g', 0, 1)",
    )
    .bind(cwd)
    .execute(pool)
    .await
    .unwrap();
    sql("INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) \
         VALUES ('g', 'review', 1, '', '{\"group\":1,\"findings\":\"1. [important] x\",\"report\":\"\"}', 0)")
    .execute(pool)
    .await
    .unwrap();
    forge
        .lock()
        .unwrap()
        .statuses
        .insert("hm".into(), vec![status("hm", "ci", "failure")]);
    forge.lock().unwrap().prs[0]["title"] = json!("WIP: Change 1");

    let check = async || {
        anvil_server::local::merge::check(
            pool,
            &a.actors.forges,
            &a.actors.goals,
            &a.actors.pr,
            &a.actors.local_prs,
            "iss",
        )
        .await
        .map_err(|e| format!("{e:?}").replace("\\\"", "\""))
    };
    let refused = async |want: &str| {
        let got = check().await.unwrap_err();
        assert!(got.contains(want), "{want:?} in {got}");
    };
    let set = async |q: &'static str| sql(q).execute(pool).await.unwrap();

    refused("\"merges PRs\" is off").await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({"settings": {"forgejoBaseUrl": base, "prInactivityDays": 30, "agents": {"contact": "AGENT_KIND_CLAUDE", "contactDecides": true, "contactMerges": true}}}),
    )
    .await;
    refused("I merge this one").await;
    a.call(
        "WorkService/SetWorkMerge",
        json!({"issueId": "iss", "readerMerges": false}),
    )
    .await;
    refused("important review finding").await;
    set("UPDATE goal_stages SET json = json_set(json, '$.report', 'Confirmed: fixed')").await;
    refused("WIP").await;
    forge.lock().unwrap().prs[0]["title"] = json!("Change 1");
    refused("CI is red").await;
    forge
        .lock()
        .unwrap()
        .statuses
        .insert("hm".into(), vec![status("hm", "ci", "pending")]);
    refused("CI hasn't passed").await;
    // Skipped, as a `WIP:` title's run is: nothing passed yet.
    forge
        .lock()
        .unwrap()
        .statuses
        .insert("hm".into(), vec![status("hm", "ci", "skipped")]);
    refused("CI hasn't passed").await;
    forge
        .lock()
        .unwrap()
        .statuses
        .insert("hm".into(), vec![status("hm", "ci", "success")]);
    // The last group finished at another head: a commit came after its review.
    set("UPDATE goal_groups SET finished_head = 'old' WHERE goal_id = 'g'").await;
    refused("isn't the one the goal's last group finished at").await;
    set("UPDATE goal_groups SET finished_head = 'hm' WHERE goal_id = 'g'").await;

    let ready = check().await.unwrap();
    assert_eq!(
        (ready.head.as_str(), ready.method.as_str()),
        ("hm", "merge")
    );
    assert!(writes(&forge).is_empty(), "no gate writes");
    let synced = anvil_server::local::merge::merge(&a.actors.pr, &a.actors.local_prs, &ready)
        .await
        .unwrap();
    assert_eq!(synced, None, "Forgejo: nothing for always sync");
    let w = writes(&forge);
    assert_eq!(w[0].0, "POST /api/v1/repos/o/r/pulls/1/merge");
    assert_eq!(w[0].1["head_commit_id"], "hm");
    settle(&a).await;
}

/// Migration 0050: a goal the verifier approved after its fix round pushed (past the last group's finished head) keeps
/// passing the merge gate, which now reads `finished_head`: the last group takes the latest approved round's head. A
/// goal with no approved round keeps its own.
#[tokio::test]
async fn the_verifiers_approved_head_becomes_the_last_groups_finished_head() {
    let dir = tempfile::tempdir().unwrap();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}?mode=rwc",
        dir.path().join("a.db").display()
    ))
    .await
    .unwrap();
    let migrations = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut files: Vec<_> = std::fs::read_dir(&migrations)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sql"))
        .collect();
    files.sort();
    let (before, end): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|f| f.file_name().unwrap().to_str().unwrap() < "0050_");
    for f in before {
        sqlx::raw_sql(&std::fs::read_to_string(f).unwrap())
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) VALUES \
           ('fixed', 'i1', 'f', 'F', '/r', 'claude', 'ready', 0, 0), ('plain', 'i2', 'p', 'P', '/r', 'claude', 'ready', 0, 0); \
         INSERT INTO goal_groups (goal_id, n, title, state, finished_head) VALUES \
           ('fixed', 1, 'One', 'closed', 'g1'), ('fixed', 2, 'Two', 'closed', 'g2'), ('plain', 1, 'One', 'closed', 'p1'); \
         INSERT INTO verify_rounds (goal_id, n, head, started_ms, ended_ms, conclusion) VALUES \
           ('fixed', 1, 'g2', 0, 0, 'rejected'), ('fixed', 2, 'fix', 0, 0, 'approved'), ('plain', 1, 'p1', 0, 0, 'rejected');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let ours = end
        .iter()
        .find(|f| {
            f.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("0050_")
        })
        .unwrap();
    sqlx::raw_sql(&std::fs::read_to_string(ours).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let heads: Vec<(String, i64, String)> =
        sqlx::query_as("SELECT goal_id, n, finished_head FROM goal_groups ORDER BY goal_id, n")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        heads,
        [
            ("fixed".to_owned(), 1, "g1".to_owned()),
            ("fixed".to_owned(), 2, "fix".to_owned()),
            ("plain".to_owned(), 1, "p1".to_owned()),
        ]
    );
}

/// A repository `LOGIN` administers, whose main asks for passing checks and lets administrators past, and PR 1 with
/// its checks running.
fn required_checks(forge: &Shared) {
    let mut f = forge.lock().unwrap();
    f.repos.insert(
        "o/r".into(),
        json!({"full_name": "o/r", "default_branch": "main", "allow_merge_commits": true,
               "permissions": {"admin": true, "push": true, "pull": true}}),
    );
    f.branches.insert(
        "o/r:main".into(),
        json!({"name": "main", "protected": true, "enable_status_check": true,
               "effective_branch_protection_name": "main"}),
    );
    f.protections.insert(
        "o/r:main".into(),
        json!({"rule_name": "main", "enable_status_check": true, "apply_to_admins": false}),
    );
    f.statuses
        .insert("h1".into(), vec![status("h1", "ci", "pending")]);
}

/// Forgejo's override skips the whole branch rule, so Merge anyway is offered, and taken, only when the checks are the
/// one thing in the way.
#[tokio::test]
async fn merge_anyway_is_offered_only_to_an_admin_held_by_checks_alone() {
    let (a, forge, _d) = setup("ana").await;
    let offered = async || {
        let got = a.call("PrService/GetPrActions", pr_ref()).await["actions"].clone();
        let blocked = got["blocked"]["merge-anyway"].is_string();
        assert_eq!(got["mergeAnyway"].is_object(), !blocked, "{got}");
        got["mergeAnyway"]["skips"].as_str().map(str::to_owned)
    };
    assert_eq!(offered().await, None, "no rule: Merge does it");
    required_checks(&forge);
    let says = Some("Required checks haven’t passed on h1.".to_owned());
    assert_eq!(offered().await, says, "running");
    let ci = |statuses: Vec<Value>| {
        forge.lock().unwrap().statuses.insert("h1".into(), statuses);
    };
    ci(vec![status("h1", "ci", "failure")]);
    assert_eq!(offered().await, says, "failed");
    ci(vec![]);
    assert_eq!(offered().await, says, "none yet, as after an update");
    ci(vec![status("h1", "ci", "success")]);
    assert_eq!(offered().await, None, "passed");
    ci(vec![status("h1", "ci", "pending")]);

    // Each of these holds the merge too, or can't be judged: neither offered nor, asked for all the same, sent.
    let nothing = async |why: &str| {
        assert_eq!(offered().await, None, "{why}");
        a.refused(
            "PrService/RunPrAction",
            with(json!({"kind": "merge-anyway", "headSha": "h1", "method": "merge"})),
        )
        .await;
        assert!(writes(&forge).is_empty(), "{why}");
        required_checks(&forge);
        assert!(offered().await.is_some(), "after {why}");
    };
    let set = |f: fn(&mut Forge)| f(&mut forge.lock().unwrap());
    set(|f| f.repos.get_mut("o/r").unwrap()["permissions"]["admin"] = json!(false));
    nothing("not an administrator").await;
    for (field, value) in [
        ("apply_to_admins", json!(true)),
        ("protected_file_patterns", json!("*.lock")),
        ("block_on_official_review_requests", json!(true)),
        ("block_on_outdated_branch", json!(true)),
    ] {
        forge
            .lock()
            .unwrap()
            .protections
            .get_mut("o/r:main")
            .unwrap()[field] = value;
        nothing(field).await;
    }
    set(|f| f.branches.get_mut("o/r:main").unwrap()["user_can_merge"] = json!(false));
    nothing("not on the merge allowlist").await;
    set(|f| f.prs[0]["draft"] = json!(true));
    assert_eq!(offered().await, None, "a draft");
    set(|f| f.prs[0]["draft"] = json!(false));

    let reviewed = |state: &str, official: bool| {
        forge.lock().unwrap().reviews.insert(
            key("o/r", 1),
            vec![
                json!({"id": 5, "user": {"login": "bo"}, "state": state, "official": official,
                        "submitted_at": "2026-11-14T10:00:00Z", "dismissed": false}),
            ],
        );
    };
    set(|f| f.branches.get_mut("o/r:main").unwrap()["required_approvals"] = json!(1));
    assert_eq!(offered().await, None, "not approved");
    reviewed("APPROVED", false);
    assert_eq!(offered().await, None, "approved, not officially");
    reviewed("APPROVED", true);
    assert_eq!(offered().await, says, "approved");
    reviewed("REQUEST_CHANGES", true);
    assert_eq!(offered().await, None, "changes requested");
    settle(&a).await;
}

#[tokio::test]
async fn merge_anyway_sends_force_merge_and_says_why_forgejo_refused() {
    let (a, forge, _d) = setup("ana").await;
    required_checks(&forge);
    let merge = "POST /api/v1/repos/o/r/pulls/1/merge";
    let refusal = (405, "not allowed".into());
    forge.lock().unwrap().refuse.insert(merge.into(), refusal);
    let ask =
        |head: &str| with(json!({"kind": "merge-anyway", "headSha": head, "method": "merge"}));
    let moved = a.refused("PrService/RunPrAction", ask("old")).await;
    assert!(moved.contains("new commits"), "{moved}");
    assert!(writes(&forge).is_empty());
    let r = a.refused("PrService/RunPrAction", ask("h1")).await;
    assert!(r.contains("nothing was merged"), "{r}");
    assert!(r.contains("applies to administrators too"), "{r}");
    let got = a.call("PrService/GetPrActions", pr_ref()).await["actions"].clone();
    assert_eq!(got["state"], "open");

    forge.lock().unwrap().refuse.clear();
    let done = a.call("PrService/RunPrAction", ask("h1")).await;
    assert_eq!(done["actions"]["state"], "merged", "{done}");
    let w = writes(&forge);
    assert_eq!(w.len(), 2, "each sent once");
    assert_eq!(w[1].1["force_merge"], true);
    assert_eq!(w[1].1["head_commit_id"], "h1");
    settle(&a).await;
}
