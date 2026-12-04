//! PR actions (G11) through Anvil's API against the mock Forgejo: each write is the one Forgejo takes, pinned to the
//! head the page showed, sent once, refused with Forgejo's words, and answered with the PR as it is after.

mod support;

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

#[actix_rt::test]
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
    assert_eq!(w[0].1["delete_branch_after_merge"], true);
    settle(&a).await;
}

#[actix_rt::test]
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

#[actix_rt::test]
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

#[actix_rt::test]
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

#[actix_rt::test]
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

#[actix_rt::test]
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

#[actix_rt::test]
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
#[actix_rt::test]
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
