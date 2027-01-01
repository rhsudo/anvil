//! The goal flow on Local (issue ea8ea532, "The Local forge", part 4): a goal in a repository with no Forgejo opens a
//! Local PR at its plan's approval, pushes nothing, and merges locally.

use crate::goals::{
    GROUPS, finish, git, group, group_one_done, ready_groups_on_forgejo, ready_here, start_group,
    worktree,
};
use crate::support;

use serde_json::{Value, json};
use support::goals::*;

/// `a.work` as a repository with one commit on main and no remote.
pub(crate) fn bare_repository(a: &Anvil) {
    let work = a.work.path();
    git(work, &["init", "-q", "-b", "main"]);
    git(work, &["config", "user.email", "me@example.com"]);
    git(work, &["config", "user.name", "Me"]);
    std::fs::write(work.join("README"), "hello\n").unwrap();
    git(work, &["add", "README"]);
    git(work, &["commit", "-q", "-m", "First"]);
}

/// The Local PRs as kept: (head, base, state, title).
pub(crate) async fn local_prs(a: &Anvil) -> Vec<(String, String, String, String)> {
    sqlx::query_as("SELECT head, base, state, title FROM local_prs ORDER BY number")
        .fetch_all(&a.pool().await)
        .await
        .unwrap()
}

pub(crate) fn pr_url(got: &Value, n: i64) -> String {
    group(got, n)["prUrl"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// ANVIL-365 fact 7, on both homes: the goal plan's approval opens the goal's PR, `WIP:` with the plan as its
/// description, before any group starts; group 1 then starts on it with main merged, and no second PR opens.
#[tokio::test]
async fn the_goal_pr_opens_as_wip_at_plan_approval() {
    let main_moves = |a: &Anvil| {
        let work = a.work.path();
        std::fs::write(work.join("moved.txt"), "moved\n").unwrap();
        git(work, &["add", "moved.txt"]);
        git(work, &["commit", "-q", "-m", "Main moved"]);
    };
    let has_plan = |body: &str| {
        assert!(
            body.starts_with("**Speed up reviews**\n\n# Plan: two files\n")
                && body.contains(GROUPS.trim()),
            "{body}"
        );
    };

    // Local.
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "not_started", "{got}");
    let url = pr_url(&got, 1);
    assert!(url.starts_with("local:"), "{got}");
    let branch = format!("{slug}-1");
    let kept = (
        branch.clone(),
        "main".to_owned(),
        "open".to_owned(),
        "WIP: Speed up reviews".to_owned(),
    );
    assert_eq!(local_prs(&a).await, std::slice::from_ref(&kept));
    let body: String = sqlx::query_scalar("SELECT body FROM local_prs")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    has_plan(&body);
    main_moves(&a);
    let session = start_group(&a, &goal, 1).await;
    assert!(worktree(&a, &goal, 1).join("moved.txt").is_file());
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    assert_eq!(local_prs(&a).await, [kept], "no second PR");
    assert_eq!(pr_url(&get_goal(&a, &goal).await, 1), url);

    // Forgejo.
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let opened = || -> Vec<Value> {
        let f = shared.lock().unwrap();
        let posts = f.writes.iter().filter(|(c, _)| c.ends_with("/pulls"));
        posts.map(|(_, b)| b.clone()).collect()
    };
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "not_started", "{got}");
    let url = "http://forge.test/rh/anvil/pulls/1";
    assert_eq!(pr_url(&got, 1), url);
    let prs = opened();
    assert_eq!(prs.len(), 1, "{prs:?}");
    let branch = format!("{slug}-1");
    assert_eq!(
        (&prs[0]["title"], &prs[0]["head"], &prs[0]["base"]),
        (
            &json!("WIP: Speed up reviews"),
            &json!(branch),
            &json!("main")
        )
    );
    has_plan(prs[0]["body"].as_str().unwrap());
    main_moves(&a);
    git(a.work.path(), &["push", "-q", "origin", "main"]);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    assert!(wt.join("moved.txt").is_file());
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    assert_eq!(opened().len(), 1, "no second PR");
    assert_eq!(pr_url(&get_goal(&a, &goal).await, 1), url);
    assert_eq!(
        git(&a.dir.path().join("origin.git"), &["rev-parse", &branch]),
        git(&wt, &["rev-parse", "HEAD"])
    );
}

/// A goal ended before group 1 started leaves nothing behind: the PR its approval opened is closed, and its branch and
/// worktree go, on both homes.
#[tokio::test]
async fn a_goal_ended_before_group_1_closes_its_pr() {
    let ended = async |a: &Anvil, goal: &str, branch: &str| {
        assert!(worktree(a, goal, 1).is_dir());
        a.ok(
            "GoalService/EndGoal",
            json!({ "id": goal, "reason": "Not now." }),
        )
        .await;
        for _ in 0..200 {
            if git(a.work.path(), &["branch", "--list", branch]).is_empty() {
                assert!(!worktree(a, goal, 1).exists());
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("branch {branch} is still there");
    };

    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    assert_eq!(local_prs(&a).await[0].2, "open");
    ended(&a, &goal, &format!("{slug}-1")).await;
    assert_eq!(local_prs(&a).await[0].2, "closed");

    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let bare = a.dir.path().join("origin.git");
    let branch = format!("{slug}-1");
    assert_ne!(git(&bare, &["branch", "--list", &branch]), "", "pushed");
    ended(&a, &goal, &branch).await;
    assert_eq!(git(&bare, &["branch", "--list", &branch]), "");
    let closed = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .any(|(c, b)| c == "PATCH /api/v1/repos/rh/anvil/pulls/1" && b["state"] == "closed");
    assert!(closed, "PR #1 closed on Forgejo");
}

/// Whether Forgejo was told to close PR #1.
fn closed_on_forgejo(shared: &support::Shared) -> bool {
    shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .any(|(c, b)| c == "PATCH /api/v1/repos/rh/anvil/pulls/1" && b["state"] == "closed")
}

/// Waits for what a goal's cleanup does off the loop.
pub(crate) async fn until(what: &str, done: impl AsyncFn() -> bool) {
    for _ in 0..200 {
        if done().await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

/// Group done on group 1 before it starts: no group builds on the PR its goal's approval opened, so it closes, and
/// group 2's Close leaves the goal with one open PR.
#[tokio::test]
async fn group_done_on_an_unstarted_group_1_closes_its_pr() {
    let done = async |a: &Anvil, goal: &str, n: i64| {
        a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": n }))
            .await
    };

    let a = setup().await;
    let (goal, _) = ready_here_bare(&a).await;
    done(&a, &goal, 1).await;
    until("the Local PR closes", async || {
        local_prs(&a).await[0].2 == "closed"
    })
    .await;
    let session = start_group(&a, &goal, 2).await;
    let wt = crate::goals::group_worktree(&a, &goal, 2).await;
    assert_eq!(
        wt,
        worktree(&a, &goal, 1),
        "the folder the goal's session works in"
    );
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(r.starts_with("finished"), "{r}");
    let states: Vec<String> = local_prs(&a).await.into_iter().map(|p| p.2).collect();
    assert_eq!(states, ["closed", "open"]);

    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let bare = a.dir.path().join("origin.git");
    let branch = format!("{slug}-1");
    assert_ne!(git(&bare, &["branch", "--list", &branch]), "", "pushed");
    done(&a, &goal, 1).await;
    until("its branch goes from origin", async || {
        git(&bare, &["branch", "--list", &branch]).is_empty()
    })
    .await;
    assert!(closed_on_forgejo(&shared), "PR #1 closed on Forgejo");
}

/// Every group done before any started: the goal is done, with its PR closed and its worktree gone.
#[tokio::test]
async fn a_goal_done_before_any_group_starts_leaves_no_pr_and_no_worktree() {
    let a = setup().await;
    let (goal, _) = ready_here_bare(&a).await;
    assert!(worktree(&a, &goal, 1).is_dir());
    for n in [2, 1] {
        a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": n }))
            .await;
    }
    until("the worktree goes", async || {
        !worktree(&a, &goal, 1).exists()
    })
    .await;
    assert_eq!(local_prs(&a).await[0].2, "closed");
}

/// Cancel closes group 1's PR; starting the group again opens the goal's next one at once, not at its Close.
#[tokio::test]
async fn group_1_started_again_after_a_cancel_opens_its_pr() {
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    assert!(closed_on_forgejo(&shared), "PR #1 closed on Forgejo");
    assert_eq!(pr_url(&get_goal(&a, &goal).await, 1), "");
    start_group(&a, &goal, 1).await;
    let url = pr_url(&get_goal(&a, &goal).await, 1);
    assert!(
        url.starts_with("http://forge.test/rh/anvil/pulls/"),
        "{url}"
    );
    let bare = a.dir.path().join("origin.git");
    assert_ne!(
        git(&bare, &["branch", "--list", &format!("{slug}-1")]),
        "",
        "pushed again"
    );
}

#[tokio::test]
async fn finish_group_with_no_remote_opens_a_local_pr_and_pushes_nothing() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;

    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.starts_with("finished"), "{r}");

    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed", "{got}");
    let url = pr_url(&got, 1);
    assert!(url.starts_with("local:"), "{url}");
    let prs = local_prs(&a).await;
    assert_eq!(prs.len(), 1, "{prs:?}");
    let (head, base, state, title) = &prs[0];
    assert_eq!(
        (head.as_str(), base.as_str(), state.as_str()),
        (format!("{slug}-1").as_str(), "main", "open")
    );
    assert!(title.starts_with("WIP: "), "{title}");
    assert_eq!(git(a.work.path(), &["remote"]), "", "no remote added");
    // The branch is still only local, at the group's head.
    assert_eq!(
        git(a.work.path(), &["rev-parse", &format!("{slug}-1")]),
        git(&worktree(&a, &goal, 1), &["rev-parse", "HEAD"])
    );
}

/// The reader marks the Local PR of `url` ready if it is WIP, approves its head and squashes it through the PR page's
/// API.
pub(crate) async fn reader_merges(a: &Anvil, url: &str) {
    let (path, n) = url
        .strip_prefix("local:")
        .and_then(|u| u.rsplit_once('#'))
        .unwrap();
    let pr = json!({"local": {"path": path}, "index": n.parse::<u32>().unwrap()});
    let (head, wip): (String, bool) =
        sqlx::query_as("SELECT head, title LIKE 'WIP:%' FROM local_prs WHERE number = ?")
            .bind(n.parse::<i64>().unwrap())
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    let sha = git(a.work.path(), &["rev-parse", &head]);
    if wip {
        a.ok(
            "PrService/RunPrAction",
            json!({"pr": pr, "kind": "mark-ready", "headSha": sha}),
        )
        .await;
    }
    a.ok(
        "PrService/SubmitReview",
        json!({"pr": pr, "event": "approve", "body": "Good.", "headSha": sha}),
    )
    .await;
    let v = a
        .ok(
            "PrService/RunPrAction",
            json!({"pr": pr, "kind": "merge", "headSha": sha, "method": "squash"}),
        )
        .await;
    assert_eq!(v["actions"]["state"], "merged", "{v}");
}

/// A repository with a plain origin (no Forgejo, no "always sync"): goal 1's Local PR, merged by the reader, moves
/// only the local main, and goal 2 starts from it.
#[tokio::test]
async fn a_second_local_goal_starts_with_the_first_ones_squash() {
    let a = setup().await;
    crate::goals::repository(&a);
    let origin_main = git(a.work.path(), &["rev-parse", "origin/main"]);
    let (goal, _) = ready_here(&a, GROUPS).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "goal one\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    let url = pr_url(&get_goal(&a, &goal).await, 1);
    assert!(url.starts_with("local:"), "{url}");
    reader_merges(&a, &url).await;
    assert_eq!(
        git(a.work.path(), &["show", "main:a.txt"]),
        "goal one",
        "the squash is on the local main"
    );

    let (second, _) = ready_here(&a, GROUPS).await;
    start_group(&a, &second, 1).await;
    let wt = worktree(&a, &second, 1);
    assert_eq!(
        std::fs::read_to_string(wt.join("a.txt")).unwrap(),
        "goal one\n",
        "goal 2 starts with goal 1's squash"
    );
    assert_eq!(
        git(a.work.path(), &["rev-parse", "origin/main"]),
        origin_main,
        "nothing pushed"
    );
}

/// The goal's issue as a queue item that started at `at`: "Since you left" lists it with its goal's PR.
pub(crate) async fn queued_at(a: &Anvil, goal: &str, at: i64) {
    let pool = a.pool().await;
    let (issue, cwd): (String, String) =
        sqlx::query_as("SELECT issue_id, cwd FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms) VALUES (?, ?, 0, 'done', ?, 0)",
    )
    .bind(&issue)
    .bind(&cwd)
    .bind(goal)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, 'system', 'anvil', 'issue', ?, 'work_started', 'null', ?)",
    )
    .bind(at)
    .bind(&issue)
    .bind(json!({ "goal": goal }).to_string())
    .execute(&pool)
    .await
    .unwrap();
}

/// Group 1 of a GROUPS goal finished on Local: the goal, its slug and its Local PR's url.
pub(crate) async fn local_group_one(a: &Anvil) -> (String, String, String) {
    let (goal, slug) = ready_here(a, GROUPS).await;
    let session = start_group(a, &goal, 1).await;
    group_one_done(a, &goal, &session, "a\n").await;
    let r = finish(a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    let url = pr_url(&get_goal(a, &goal).await, 1);
    assert!(url.starts_with("local:"), "{url}");
    (goal, slug, url)
}

#[tokio::test]
async fn the_readers_merge_of_a_local_goal_pr_finishes_the_group() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug, url) = local_group_one(&a).await;
    queued_at(&a, &goal, 1).await;
    reader_merges(&a, &url).await;

    // The watcher sees the merge first, as it would on its own; it records it and marks the group done.
    a.notify.check().await.unwrap();
    let got = get_goal(&a, &goal).await;
    let g1 = group(&got, 1);
    assert_eq!(
        (g1["state"].as_str(), g1["doneBy"].as_str()),
        (Some("done"), Some("merge")),
        "{g1}"
    );
    let by: String = sqlx::query_scalar(
        "SELECT actor || ':' || actor_ref FROM events WHERE action = 'pr_event' \
         AND json_extract(to_json, '$.kind') = 'merged'",
    )
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(by, "system:anvil", "a Local PR's merge is Anvil's own");
    let report = a
        .ok("WorkService/GetSinceReport", json!({ "sinceMs": 0 }))
        .await;
    let item = &report["items"][0];
    assert_eq!(item["prUrl"], url.as_str(), "{report}");
    assert_eq!(item["prState"], "SINCE_PR_STATE_MERGED", "{report}");
    // Group 2 still works on the goal's branch, so its worktree and branch stay; group 1's own PR is done.
    assert!(
        git(a.work.path(), &["branch", "--list", &format!("{slug}-1")]).contains(&slug),
        "the goal's branch stays while group 2 runs"
    );
}

/// A Local merge is Anvil's own: "Since you left" shows it at once, not at the watcher's next minute.
#[tokio::test]
async fn a_local_merge_reaches_since_you_left_at_once() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    queued_at(&a, &goal, 1).await;
    // The start's own look is over: only the merge can bring the next one.
    a.notify.check().await.unwrap();
    reader_merges(&a, &url).await;
    let merged = async {
        loop {
            let report = a
                .ok("WorkService/GetSinceReport", json!({ "sinceMs": 0 }))
                .await;
            if report["items"][0]["prState"] == "SINCE_PR_STATE_MERGED" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), merged)
        .await
        .expect("the report still shows the merged PR as open");
}

/// ANVIL-296 on Local: a step waits on a Local PR's merge, and is refused CI at a branch no local check runs for.
#[tokio::test]
async fn wait_for_works_on_a_local_pull_request() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    let session = crate::goals::approve_planned(&a, &goal, 2).await;
    let n: u64 = url.rsplit_once('#').unwrap().1.parse().unwrap();
    let r = call_tool(&a, &session, "wait_for", json!({ "pr": n, "ref": "main" })).await;
    assert!(r.contains("No checks run at main here"), "{r}");
    let r = call_tool(&a, &session, "wait_for", json!({ "pr": n })).await;
    assert!(r.starts_with("waiting: step 2.1 waits for"), "{r}");
    reader_merges(&a, &url).await;
    a.notify.check().await.unwrap();
    // Recorded only once the session's wake is stored.
    let got = get_goal(&a, &goal).await;
    assert!(
        got["history"]
            .to_string()
            .contains(&format!("step 2.1's wait is over: #{n} merged")),
        "{got}"
    );
}

#[tokio::test]
async fn a_sign_in_never_turns_a_local_goal_pr_into_a_forgejo_one() {
    let a = setup().await;
    crate::goals::repository(&a);
    let (goal, _, _) = local_group_one(&a).await;

    // Now signed in, origin on that Forgejo, which has a merged PR #1 of the same repository.
    let (forge, shared) = support::start().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    git(
        a.work.path(),
        &[
            "remote",
            "set-url",
            "origin",
            &format!("{forge}/rh/anvil.git"),
        ],
    );
    let mut merged = support::pr(&forge, "rh/anvil", 1, "me", "2026-12-08T00:00:00Z", "abc");
    merged["merged"] = json!(true);
    merged["state"] = json!("closed");
    shared.lock().unwrap().prs.push(merged);

    get_goal(&a, &goal).await;
    a.notify.check().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "closed", "{got}");
    assert!(pr_url(&got, 1).starts_with("local:"), "{got}");
    let prs = local_prs(&a).await;
    assert_eq!(prs[0].2, "open", "{prs:?}");
}

#[tokio::test]
async fn a_signed_out_forgejo_pr_is_skipped_quietly() {
    let a = setup().await;
    let (goal, _, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    let url = pr_url(&get_goal(&a, &goal).await, 1);
    assert!(url.starts_with("http://forge.test/"), "{url}");

    a.ok("AuthService/ClearToken", json!({})).await;
    // Sign-out keeps the base url and drops the token: the PR is out of reach, not Local.
    let r = mcp(&a.socket(), &a.token(), &session, "pr_comments", json!({})).await;
    assert!(r.contains(&format!("{url} is on Forgejo: sign in")), "{r}");
    let got = get_goal(&a, &goal).await;
    a.notify.check().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let got2 = get_goal(&a, &goal).await;
    for g in [&got, &got2] {
        assert_eq!(group(g, 1)["state"], "closed", "{g}");
        assert_eq!(pr_url(g, 1), url, "the link is kept");
    }
}

/// On Local with origin ahead of the local main: the group starts from the local main, which Anvil leaves alone, and
/// its brief says so.
#[tokio::test]
async fn a_local_group_behind_origin_starts_from_the_local_main_and_says_so() {
    let a = setup().await;
    crate::goals::repository(&a);
    let other = a.dir.path().join("other");
    git(
        a.dir.path(),
        &[
            "clone",
            "-q",
            a.dir.path().join("origin.git").to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(
        &other,
        &[
            "-c",
            "user.email=me@example.com",
            "-c",
            "user.name=Me",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Later",
        ],
    );
    git(&other, &["push", "-q", "origin", "main"]);
    let main = git(a.work.path(), &["rev-parse", "main"]);
    let (goal, slug) = ready_here(&a, GROUPS).await;
    start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    assert_eq!(
        git(&wt, &["rev-parse", "HEAD"]),
        main,
        "from the local main"
    );
    assert_eq!(
        git(a.work.path(), &["rev-parse", "main"]),
        main,
        "main left alone"
    );
    let brief = std::fs::read_to_string(wt.join(format!(".anvil-goals/{slug}/brief.md"))).unwrap();
    assert!(brief.contains("main is behind origin/main"), "{brief}");
}

/// The point of contact answers everything, with "merges PRs" as `merges`.
async fn set_contact(a: &Anvil, merges: bool) {
    let mut settings = a.ok("SettingsService/GetSettings", json!({})).await["settings"].take();
    settings["agents"]["contact"] = json!("AGENT_KIND_CLAUDE");
    settings["agents"]["contactDecides"] = json!(true);
    settings["agents"]["contactMerges"] = json!(merges);
    let changed = json!({ "settings": settings });
    a.ok("SettingsService/UpdateSettings", changed).await;
}

/// `set_contact`, then the point of contact's repository session.
pub(crate) async fn contact(a: &Anvil, merges: bool) -> String {
    set_contact(a, merges).await;
    start(a, a.work.path(), "repo").await
}

pub(crate) async fn merge_pr(a: &Anvil, session: &str, issue: &str) -> String {
    mcp(
        &a.socket(),
        &a.token(),
        session,
        "merge_pr",
        json!({ "issue": issue, "reason": "Green and reviewed." }),
    )
    .await
}

/// The Local PR of `url` out of WIP, as the reader's Mark ready does.
async fn mark_ready(a: &Anvil, url: &str) {
    let (path, n) = url
        .strip_prefix("local:")
        .and_then(|u| u.rsplit_once('#'))
        .unwrap();
    let pr = json!({"local": {"path": path}, "index": n.parse::<u32>().unwrap()});
    a.ok(
        "PrService/RunPrAction",
        json!({"pr": pr, "kind": "mark-ready"}),
    )
    .await;
}

pub(crate) async fn issue_of(a: &Anvil, goal: &str) -> String {
    get_goal(a, goal).await["goal"]["issueId"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn merge_pr_merges_a_local_goal_pr_without_the_readers_approval() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    queued_at(&a, &goal, 1).await;
    mark_ready(&a, &url).await;
    let session = contact(&a, true).await;

    let r = merge_pr(&a, &session, &issue_of(&a, &goal).await).await;
    assert!(r.starts_with("merged:"), "{r}");
    assert!(r.contains("Nothing pushed"), "{r}");
    assert_eq!(git(a.work.path(), &["show", "main:a.txt"]), "a");
    let (state, by): (String, String) =
        sqlx::query_as("SELECT state, merged_by FROM local_prs WHERE number = 1")
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!((state.as_str(), by.as_str()), ("merged", "contact"));
    let event: String = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE action = 'contact_merge' AND subject_id = ?",
    )
    .bind(&goal)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    let event: Value = serde_json::from_str(&event).unwrap();
    assert_eq!(event["approval"], "merges PRs", "{event}");
    assert_eq!(git(a.work.path(), &["remote"]), "");
}

#[tokio::test]
async fn merge_pr_on_local_is_refused_while_wip_or_merges_prs_is_off() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    queued_at(&a, &goal, 1).await;
    let issue = issue_of(&a, &goal).await;
    let session = contact(&a, true).await;

    let r = merge_pr(&a, &session, &issue).await;
    assert!(r.contains("Not merged: the PR is WIP."), "{r}");
    mark_ready(&a, &url).await;
    set_contact(&a, false).await;
    let r = merge_pr(&a, &session, &issue).await;
    assert!(r.contains("\"merges PRs\" is off"), "{r}");
    let prs = local_prs(&a).await;
    assert_eq!(prs[0].2, "open", "{prs:?}");
    assert_eq!(git(a.work.path(), &["show", "main:README"]), "hello");
    assert!(
        std::process::Command::new("git")
            .args(["cat-file", "-e", "main:a.txt"])
            .current_dir(a.work.path())
            .status()
            .map(|s| !s.success())
            .unwrap(),
        "nothing merged"
    );
}

/// A Local PR's own checks gate says when "Ready to merge" is posted, not the listed jobs: a passed job beside one that
/// has no image here, or in a run that still goes, is no pass.
#[tokio::test]
async fn ready_to_merge_waits_for_a_local_prs_checks_gate() {
    use crate::goals::{approve_planned, pass_gate, write_description};
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    let session = approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::create_dir_all(wt.join(".forgejo/workflows")).unwrap();
    commit_files(
        &wt,
        &[
            ("b.txt", "b\n"),
            (".forgejo/workflows/ci.yml", "on: pull_request\n"),
        ],
        "Add b and CI",
    );
    steps_and_finish(&a, &session, &["2.1"]).await;
    pass_gate(&a, &session).await;

    let pool = a.pool().await;
    let (repo, _) = url
        .strip_prefix("local:")
        .and_then(|u| u.rsplit_once('#'))
        .unwrap();
    let run: i64 = sqlx::query_scalar(
        "INSERT INTO local_check_runs (repo_path, sha, number, head, base, state) \
         VALUES (?, ?, 1, 'h', 'main', 'finished') RETURNING id",
    )
    .bind(repo)
    .bind(git(&wt, &["rev-parse", "HEAD"]))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO local_check_jobs (run_id, name, state, unsupported) \
         VALUES (?1, 'ci/test', 'success', NULL), (?1, 'ci/mac', 'skipped', 'macos')",
    )
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    write_description(&a, &session).await;
    let ready = || crate::work_queue::threads(&a, "Ready to merge: Speed up reviews");
    let sql = async |q: &str| {
        sqlx::query(q).bind(run).execute(&pool).await.unwrap();
    };
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert!(posted.is_empty(), "an unsupported job: {posted:?}");

    // The second job isn't listed until it starts.
    sql("DELETE FROM local_check_jobs WHERE run_id = ? AND name = 'ci/mac'").await;
    sql("UPDATE local_check_runs SET state = 'running' WHERE id = ?").await;
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert!(posted.is_empty(), "a run still going: {posted:?}");

    sql("UPDATE local_check_runs SET state = 'finished' WHERE id = ?").await;
    a.notify.check().await.unwrap();
    a.notify.check().await.unwrap();
    let posted = ready().await;
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(
        posted[0]
            .to_string()
            .contains("Local PR #1 is ready to merge: its CI passed"),
        "{posted:?}"
    );
}

/// With no workflow files, the repository's saved commands are what a goal's Local PR waits for.
#[tokio::test]
async fn a_goal_on_local_waits_for_saved_commands() {
    use crate::goals::{approve_planned, pass_gate, write_description};
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, _) = local_group_one(&a).await;
    let session = approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    // Saved for the repository, whose goal works in a worktree of its own.
    let commands = json!([{ "name": "Tests", "command": "make test" }]);
    let save = json!({ "path": a.work.path(), "commands": commands });
    a.ok("LocalService/SaveCheckCommands", save).await;
    steps_and_finish(&a, &session, &["2.1"]).await;
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    let ready = || crate::work_queue::threads(&a, "Ready to merge: Speed up reviews");
    let posted = ready().await;
    assert!(posted.is_empty(), "before its checks ran: {posted:?}");

    let commands = json!([{ "name": "Tests", "command": "make test" }]);
    let clear = json!({ "path": a.work.path(), "was": commands });
    a.ok("LocalService/SaveCheckCommands", clear).await;
    a.notify.check().await.unwrap();
    a.notify.check().await.unwrap();
    assert_eq!(ready().await.len(), 1, "nothing left to wait for");
}

/// The issue's "Done when": a goal set up, approved and queued runs to merged on a repository with no remote. Setup, plan, each
/// group's plan and steps, finish_group, the final gate, the PR's description (out of WIP), then the point of contact's
/// merge_pr squashes the Local PR into main.
#[tokio::test]
async fn a_queued_goal_runs_from_setup_to_merged_with_no_origin() {
    use crate::goals::{TITLE, approve_planned, pass_gate, write_description};
    let a = setup().await;
    bare_repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let issue = issue(&a, true).await;
    // Set up and approved first: the queue takes no other goal.
    let (goal, setup_session) = start_setup(&a, &issue).await;
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;
    queue(&a, &issue).await;
    let (_, adopted, _) = item_until(&a, &issue, |i| i.0 == "running").await;
    assert_eq!(adopted, goal);
    for _ in 0..300 {
        if group(&get_goal(&a, &goal).await, 1)["state"] == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    // Group 1, then group 2 in the same session, each finished on the goal's Local PR.
    let session = approve_planned(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "Adds a.txt.").await;
    assert!(r.starts_with("finished"), "{r}");
    approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(r.contains("group 2 is closed"), "{r}");
    let url = pr_url(&get_goal(&a, &goal).await, 2);
    assert!(url.starts_with("local:"), "{url}");
    assert_eq!(item_until(&a, &issue, |i| i.0 == "done").await.0, "done");

    // The final gate, then the description takes it out of WIP; the reader hears it is ready, by its Local number.
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    let prs = local_prs(&a).await;
    assert_eq!((prs.len(), prs[0].3.as_str()), (1, TITLE), "{prs:?}");
    let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert!(
        format!("{ready:?}").contains("Local PR #1 is ready to merge: no CI ran on it"),
        "{ready:?}"
    );

    // The point of contact merges it, with "merges PRs" on.
    let contact = contact(&a, true).await;
    let r = merge_pr(&a, &contact, &issue).await;
    assert!(r.starts_with("merged:"), "{r}");
    assert_eq!(git(a.work.path(), &["show", "main:a.txt"]), "a");
    assert_eq!(git(a.work.path(), &["show", "main:b.txt"]), "b");

    let got = get_goal(&a, &goal).await;
    assert_eq!(got["goal"]["progress"], "done", "{got}");
    let i = a.ok("IssueService/GetIssue", json!({ "id": issue })).await;
    assert_eq!(i["issue"]["state"], "closed", "{i}");
    let status = mcp(
        &a.socket(),
        &a.token(),
        &contact,
        "goal_status",
        json!({ "goal": goal }),
    )
    .await;
    assert!(status.contains(&url), "{status}");
    assert_eq!(git(a.work.path(), &["remote"]), "", "no remote added");
}

/// Commits a scripts/test-changed.sh that runs `body` in the group's worktree.
fn touched_tests(wt: &std::path::Path, body: &str) {
    let script = wt.join("scripts/test-changed.sh");
    std::fs::create_dir_all(wt.join("scripts")).unwrap();
    std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(wt, &["add", "scripts"]);
    git(wt, &["commit", "-q", "-m", "Touched tests"]);
}

/// ANVIL-365 fact 10: finish_group runs the tests the group's commits touch first. Failing ones come back, with no
/// review and nothing pushed; once they pass the review starts, and only its clean end closes the group and pushes it.
/// A second call at the reviewed head runs no test again.
#[tokio::test]
async fn finish_group_runs_touched_tests_then_the_review() {
    let a = setup().await;
    let (goal, slug, _shared) = ready_groups_on_forgejo(&a).await;
    a.review_reply(SILENT);
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let base = git(&wt, &["rev-parse", "origin/main"]);
    let ran = a.dir.path().join("ran");
    let log = format!("echo \"$1\" >> '{}'", ran.display());
    touched_tests(&wt, &format!("{log}\necho 'a test broke'; exit 1"));
    group_one_done(&a, &goal, &session, "a\n").await;
    let origin = || {
        let bare = a.dir.path().join("origin.git");
        git(&bare, &["rev-parse", &format!("{slug}-1")])
    };
    let before = origin();

    let r = finish(&a, &session, "").await;
    assert!(
        r.starts_with("failed: the touched tests fail") && r.contains("a test broke"),
        "{r}"
    );
    assert_eq!(a.reviews(), "", "no review on failing tests");
    assert_eq!(origin(), before, "nothing pushed");
    let runs = || std::fs::read_to_string(&ran).unwrap();
    assert_eq!(runs(), format!("{base}\n"), "given the group's base commit");

    touched_tests(&wt, &log);
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;
    session_until(&a.base, &session, |s| s["finishing"] == "review").await;
    assert_eq!(origin(), before, "nothing pushed while the review runs");
    // Stopped, then called again on the same head: the review goes on, the tests don't run again.
    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    let r = call.await.unwrap();
    assert!(r.contains("review stopped by the reader"), "{r}");
    session_until(&a.base, &review, |s| s["state"] == "cancelled").await;
    a.review_reply(CLEAN);
    let r = finish(&a, &session, "").await;
    assert!(
        r.starts_with("finished: the touched tests passed and the review found nothing")
            && r.contains("group 1 is closed"),
        "{r}"
    );
    assert_eq!(runs(), format!("{base}\n{base}\n"), "once per head");
    assert_eq!(origin(), git(&wt, &["rev-parse", "HEAD"]));
}

/// Group 6's approval condition: a commit made while the touched tests run means they tested something else, so
/// finish_group refuses, starts no review and counts nothing as tested: the next call runs them again.
#[tokio::test]
async fn finish_group_refuses_tests_that_ran_on_changing_code() {
    let a = setup().await;
    let (goal, _) = ready_here_bare(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let ran = a.dir.path().join("ran");
    let once = format!(
        "echo run >> '{0}'\n[ \"$(wc -l < '{0}')\" -gt 1 ] || {{ echo late > late.txt; git add late.txt; \
         git commit -q -m Late; }}",
        ran.display()
    );
    touched_tests(&wt, &once);
    group_one_done(&a, &goal, &session, "a\n").await;

    let r = finish(&a, &session, "").await;
    assert!(r.contains("The tests ran on changing code"), "{r}");
    assert_eq!(a.reviews(), "", "no review");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "running");

    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished: the touched tests passed"), "{r}");
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "run\nrun\n");
}

/// Stop while the touched tests run ends them and the call at once: no review, and the goal is free again.
#[tokio::test]
async fn stop_ends_finish_groups_touched_tests() {
    let a = setup().await;
    let (goal, _) = ready_here_bare(&a).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let (started, ended) = (a.dir.path().join("started"), a.dir.path().join("ended"));
    let held = format!(
        "touch '{}'; sleep 5; touch '{}'",
        started.display(),
        ended.display()
    );
    touched_tests(&wt, &held);
    group_one_done(&a, &goal, &session, "a\n").await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    session_until(&a.base, &session, |s| {
        s["finishing"] == "touched" && started.exists()
    })
    .await;
    a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
        .await;
    let r = tokio::time::timeout(std::time::Duration::from_secs(4), call)
        .await
        .expect("Stop ends the call")
        .unwrap();
    assert!(r.contains("Stopped by the reader"), "{r}");
    session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
    // As long as the script would have taken.
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    assert!(!ended.exists(), "the tests were killed");
    assert_eq!(a.reviews(), "", "no review");
}

/// ANVIL-365 fact 10: CI is not finish_group's business. With checks pending for ever at the head it still finishes,
/// having read none of them.
#[tokio::test]
async fn finish_group_never_waits_on_ci() {
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let head = git(&worktree(&a, &goal, 1), &["rev-parse", "HEAD"]);
    shared.lock().unwrap().statuses.insert(
        head.clone(),
        vec![support::status(&head, "checks", "pending")],
    );
    let r = tokio::time::timeout(std::time::Duration::from_secs(30), finish(&a, &session, ""))
        .await
        .expect("finish_group waited on CI");
    assert!(
        r.starts_with("finished") && r.contains("group 1 is closed"),
        "{r}"
    );
    let calls = shared.lock().unwrap().calls.clone();
    let read: Vec<_> = calls
        .iter()
        .filter(|c| c.contains(&head) && c.contains("status"))
        .collect();
    assert!(read.is_empty(), "{read:?}");
}

/// `a.work` with no remote and a goal ready to run.
async fn ready_here_bare(a: &Anvil) -> (String, String) {
    bare_repository(a);
    ready_here(a, GROUPS).await
}

/// On Local with only `origin/main` (no local main): the start refuses and names the branch to create, never
/// starting from `origin/main`.
#[tokio::test]
async fn a_local_start_with_no_local_default_branch_refuses_naming_it() {
    let a = setup().await;
    crate::goals::repository(&a);
    let work = a.work.path();
    git(work, &["checkout", "-q", "--detach"]);
    git(work, &["branch", "-q", "-D", "main"]);
    // The goal's worktree is made at its start, so the start refuses, naming the branch to create.
    let issue = issue(&a, true).await;
    let refused = a
        .refused(
            "GoalService/StartSetup",
            json!({ "issueId": issue, "kind": "claude" }),
        )
        .await;
    assert!(refused.contains("create `main`"), "{refused}");
}

/// `a.work` linked to project ANVIL, then a ready goal on a new issue there: its id, slug and the issue's key.
async fn keyed(a: &Anvil) -> (String, String, String) {
    let p = a
        .ok(
            "IssueService/CreateProject",
            json!({ "name": "Anvil", "prefix": "ANVIL" }),
        )
        .await;
    a.ok(
        "IssueService/LinkProjectRepo",
        json!({ "projectId": p["project"]["id"], "path": a.work.path() }),
    )
    .await;
    let issue = issue(a, true).await;
    let key = a.ok("IssueService/GetIssue", json!({ "id": issue })).await["issue"]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(key.starts_with("ANVIL-"), "{key}");
    let (goal, session) = start_setup(a, &issue).await;
    through_plan_with(a, &session, "DECISION_APPROVE", GROUPS).await;
    set_aside(a, &session).await;
    let slug = get_goal(a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    (goal, slug, key)
}

/// Group 1 finished on Local: the goal's slug, its issue's key, and its Local PR's head and body.
async fn finished_keyed(a: &Anvil) -> (String, String, String, String) {
    bare_repository(a);
    let (goal, slug, key) = keyed(a).await;
    let session = start_group(a, &goal, 1).await;
    group_one_done(a, &goal, &session, "a\n").await;
    let r = finish(a, &session, "Adds a.txt.").await;
    assert!(r.starts_with("finished"), "{r}");
    let (head, body): (String, String) =
        sqlx::query_as("SELECT head, body FROM local_prs ORDER BY number LIMIT 1")
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    let got = get_goal(a, &goal).await;
    assert_eq!(group(&got, 1)["branch"], head.as_str(), "{got}");
    (slug, key, head, body)
}

#[tokio::test]
async fn branch_key_starts_a_keyed_goals_branch() {
    let a = setup().await;
    let (slug, key, head, _) = finished_keyed(&a).await;
    assert_eq!(head, format!("{key}-{slug}-1"));
}

#[tokio::test]
async fn pr_key_names_the_anvil_key() {
    let a = setup().await;
    let (_, key, _, body) = finished_keyed(&a).await;
    assert!(body.contains(&format!("Anvil issue {key}")), "{body}");
}

/// A lane goal's group merged on Local closes the lane issues it names, with its Local PR as evidence; the next
/// group's issue stays open.
#[tokio::test]
async fn lane_goal_group_merge_closes_its_issues_on_local() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, _, url) = local_group_one(&a).await;
    // That goal made a lane's: group 1 finishes the first lane issue, group 2 the second.
    let ids = crate::goals::three_issues(&a).await;
    let lane = crate::goals::lane_with(&a, "Now", &[&ids[0], &ids[1]]).await;
    let pool = a.pool().await;
    sqlx::query("UPDATE goals SET issue_id = NULL, lane_id = ? WHERE id = ?")
        .bind(lane.parse::<i64>().unwrap())
        .bind(&goal)
        .execute(&pool)
        .await
        .unwrap();
    for (n, id) in [(1, &ids[0]), (2, &ids[1])] {
        sqlx::query("INSERT INTO goal_group_issues (goal_id, group_n, issue_id) VALUES (?, ?, ?)")
            .bind(&goal)
            .bind(n)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    reader_merges(&a, &url).await;
    a.notify.check().await.unwrap();
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "done", "{got}");
    assert_eq!(
        crate::goals::closed_by(&a, &ids[0]).await,
        ("closed".into(), vec![url], 1)
    );
    assert_eq!(
        crate::goals::closed_by(&a, &ids[1]).await,
        ("open".into(), vec![], 0)
    );
}

/// The folder of the cargo running these tests, for a verify's login shell (it may reset `PATH`).
pub(crate) fn with_cargo(command: &str) -> String {
    let bin = std::path::Path::new(env!("CARGO")).parent().unwrap();
    format!("PATH={}:$PATH {command}", bin.display())
}

/// `a.work` as a small cargo crate whose `value()` is 1, with a test that passes there.
pub(crate) fn crate_repository(a: &Anvil) {
    bare_repository(a);
    let work = a.work.path();
    std::fs::create_dir_all(work.join("src")).unwrap();
    std::fs::create_dir_all(work.join("tests")).unwrap();
    for (file, text) in [
        (
            "Cargo.toml",
            "[package]\nname = \"proof\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (".gitignore", "/target\n/Cargo.lock\n"),
        ("src/lib.rs", "pub fn value() -> i32 {\n    1\n}\n"),
        (
            "tests/both.rs",
            "#[test]\nfn value_is_positive() {\n    assert!(proof::value() > 0);\n}\n",
        ),
    ] {
        std::fs::write(work.join(file), text).unwrap();
    }
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "-m", "A crate"]);
}

/// A goal on `a.work` with `facts` (`(id, test)`) and `plan`, its plan approved: its id.
pub(crate) async fn ready_with(a: &Anvil, facts: &[(&str, &str)], plan: &str) -> String {
    let issue = issue(a, true).await;
    let (goal, session) = start_setup(a, &issue).await;
    let list: Vec<Value> = facts
        .iter()
        .map(|(id, test)| {
            json!({ "id": id, "text": format!("Fact {id} holds."), "automated": true, "accepted": true, "test": test })
        })
        .collect();
    let f = a.tool(&session, "propose_facts", json!({ "facts": list }));
    waiting(a, &session, "facts").await;
    decide(
        a,
        &session,
        "DECISION_APPROVE",
        "",
        json!({ "facts": list }),
    )
    .await;
    let r = f.await.unwrap();
    assert!(r.starts_with("accepted"), "{r}");
    let p = a.tool(&session, "propose_plan", json!({ "markdown": plan }));
    waiting(a, &session, "plan").await;
    decide(a, &session, "DECISION_APPROVE", "", Value::Null).await;
    p.await.unwrap();
    set_aside(a, &session).await;
    goal
}

/// Calls a tool from `session` and waits for its answer.
pub(crate) async fn call_tool(a: &Anvil, session: &str, name: &str, args: Value) -> String {
    mcp(&a.socket(), &a.token(), session, name, args).await
}

/// Writes `files` in the goal's worktree and commits them.
pub(crate) fn commit_files(wt: &std::path::Path, files: &[(&str, &str)], subject: &str) {
    for (file, text) in files {
        std::fs::write(wt.join(file), text).unwrap();
    }
    git(wt, &["add", "-A"]);
    git(wt, &["commit", "-q", "-m", subject]);
}

/// Passes `steps` in order and finishes the group with a clean review.
pub(crate) async fn steps_and_finish(a: &Anvil, session: &str, steps: &[&str]) -> String {
    for id in steps {
        let r = call_tool(a, session, "complete_step", json!({ "id": id })).await;
        assert!(r.starts_with("passed"), "{r}");
    }
    let r = finish(a, session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    r
}

/// The goal's `final` stage, as stored.
async fn gate_of(a: &Anvil, goal: &str) -> Value {
    get_goal(a, goal).await["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "final")
        .map(|s| serde_json::from_str(s["json"].as_str().unwrap()).unwrap())
        .unwrap_or_default()
}

/// ANVIL-365 fact 13: the final gate runs each fact's named test at the goal's head and, with the head's test files,
/// at its base. One that fails at the base proves the change, one that passes there is a finding, one that needs code
/// the base lacks is marked, and one that fails at the head is a finding. The base's worktree goes with the call, and
/// a second call on the same head runs nothing again.
#[tokio::test]
async fn the_verify_runs_each_facts_test_against_the_base() {
    let a = setup().await;
    crate_repository(&a);
    let ran = a.dir.path().join("ran");
    let run = |file: &str, name: &str| {
        let cargo = with_cargo(&format!("cargo test --offline --test {file} {name}"));
        format!("pwd >> {} && {cargo}", ran.display())
    };
    let plan = format!(
        "# Plan: a value\n\n## Group 1: The value\n\nFacts: 1, 2, 3, 4\nLeaves main working: unused. Nothing reads it yet.\n\n\
         - [ ] Two — verify: `{}`\n- [ ] Positive — verify: `{}`\n- [ ] Twice — verify: `{}`\n\
         - [ ] Alone — verify: `{}`\n\n## Group 2: The rest\n\nFacts: 5\nLeaves main working: complete. It is the last part.\n\n\
         - [ ] Write b.txt — verify: `test -f b.txt`\n",
        // Its pipe drops the test's own line, and its last part fails at the base: the test before it still runs there.
        run("new", "value_is_two") + " 2>&1 | grep 'test result' && grep -q twice src/lib.rs",
        run("both", "value_is_positive"),
        run("missing", "twice_is_four"),
        // Names the test's file, not the test.
        run("alone", ""),
    );
    let goal = ready_with(
        &a,
        &[
            ("1", "tests/new.rs › value_is_two"),
            ("2", "tests/both.rs › value_is_positive"),
            ("3", "tests/missing.rs › twice_is_four"),
            ("4", "tests/alone.rs › b_is_absent"),
            ("5", "checked by hand"),
        ],
        &plan,
    )
    .await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    commit_files(
        &wt,
        &[
            (
                "src/lib.rs",
                "pub fn value() -> i32 {\n    2\n}\n\npub fn twice() -> i32 {\n    2 * value()\n}\n",
            ),
            (
                "tests/new.rs",
                "#[test]\nfn value_is_two() {\n    assert_eq!(proof::value(), 2);\n}\n",
            ),
            (
                "tests/missing.rs",
                "#[test]\nfn twice_is_four() {\n    assert_eq!(proof::twice(), 4);\n}\n",
            ),
            (
                "tests/alone.rs",
                "#[test]\nfn b_is_absent() {\n    assert!(!std::path::Path::new(\"b.txt\").exists());\n}\n",
            ),
        ],
        "The value is 2",
    );
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("Group 1 is still open"), "{r}");
    steps_and_finish(&a, &session, &["1.1", "1.2", "1.3", "1.4"]).await;
    let session = crate::goals::approve_planned(&a, &goal, 2).await;
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    steps_and_finish(&a, &session, &["2.1"]).await;

    std::fs::write(wt.join("late.txt"), "x").unwrap();
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("late.txt"), "refused on a dirty tree: {r}");
    std::fs::remove_file(wt.join("late.txt")).unwrap();

    // What a removal that failed partway leaves: a folder git no longer knows, where the base's worktree goes.
    let left = a.dir.path().join("worktrees").join(&goal).join("base");
    let left = left.join(a.work.path().file_name().unwrap());
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("left.txt"), "x").unwrap();
    std::fs::remove_file(&ran).unwrap();
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    let gate = gate_of(&a, &goal).await;
    let results: Vec<(&str, &str, &str)> = gate["facts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let of = |k: &str| f[k].as_str().unwrap_or("-");
            (of("id"), of("at_head"), of("at_base"))
        })
        .collect();
    assert_eq!(
        results,
        [
            ("1", "passed", "fails"),
            ("2", "passed", "passes"),
            ("3", "passed", "does_not_compile"),
            ("4", "failed", "passes"),
            ("5", "-", "-"),
        ],
        "{gate}"
    );
    assert_eq!(gate["head"], json!(git(&wt, &["rev-parse", "HEAD"])));
    assert_eq!(
        gate["base"],
        json!(git(a.work.path(), &["rev-parse", "main"]))
    );
    assert_eq!(gate["open"], json!([]), "every step done, every fact kept");
    assert!(
        r.contains("Fact 2") && r.contains("proves nothing") && r.contains("Fact 4"),
        "{r}"
    );
    let trees = git(a.work.path(), &["worktree", "list"]);
    assert!(!trees.contains("/base/"), "{trees}");

    let runs = || std::fs::read_to_string(&ran).unwrap();
    let before = runs();
    assert!(before.contains("/base/"), "{before}");
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("Fact 2"), "{r}");
    assert_eq!(runs(), before, "nothing runs again at the same head");
}

/// A goal of `groups` groups (1 or 2) on a crate, built and closed: group 1 adds `twice()` with fact 1's test, which
/// can't compile at the base, and records a deviation; group 2 adds b.txt. The goal and its work session.
async fn built_goal(a: &Anvil, groups: usize) -> (String, String) {
    built_goal_with(a, groups, "").await
}

/// `built_goal`, with `first` before the command that runs fact 1's test.
async fn built_goal_with(a: &Anvil, groups: usize, first: &str) -> (String, String) {
    crate_repository(a);
    let verify =
        first.to_owned() + &with_cargo("cargo test --offline --test missing twice_is_four");
    let mut plan = format!(
        "# Plan: a value\n\nKeep `value()` as it is.\n\n## Group 1: Twice\n\nFacts: 1\nLeaves main working: unused. Nothing reads it yet.\n\n- [ ] Twice — verify: `{verify}`\n"
    );
    let mut facts = vec![("1", "tests/missing.rs › twice_is_four")];
    if groups == 2 {
        plan += "\n## Group 2: The rest\n\nFacts: 2\nLeaves main working: complete. It is the last part.\n\n- [ ] Write b.txt — verify: `test -f b.txt`\n";
        facts.push(("2", "checked by hand"));
    }
    let goal = ready_with(a, &facts, &plan).await;
    let mut session = start_group(a, &goal, 1).await;
    let wt = worktree(a, &goal, 1);
    commit_files(
        &wt,
        &[
            (
                "src/lib.rs",
                "pub fn value() -> i32 {\n    1\n}\n\npub fn twice() -> i32 {\n    4\n}\n",
            ),
            (
                "tests/missing.rs",
                "#[test]\nfn twice_is_four() {\n    assert_eq!(proof::twice(), 4);\n}\n",
            ),
        ],
        "Add twice",
    );
    let r = call_tool(
        a,
        &session,
        "record_deviation",
        json!({ "text": "twice() is a constant." }),
    )
    .await;
    assert_eq!(r, "recorded.");
    steps_and_finish(a, &session, &["1.1"]).await;
    if groups == 2 {
        session = crate::goals::approve_planned(a, &goal, 2).await;
        commit_files(&wt, &[("b.txt", "b\n")], "Add b");
        steps_and_finish(a, &session, &["2.1"]).await;
    }
    (goal, session)
}

/// A model the fake pi lists.
pub(crate) const MODEL: &str = "local/fast";

/// Chooses pi's model, for the AI review.
pub(crate) async fn choose_model(a: &Anvil, model: &str) {
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "ai": { "model": model } } }),
    )
    .await;
}

/// ANVIL-365 fact 12: a goal of two groups gets one AI review of its whole diff, given the goal plan, the deviations
/// and the tests that don't compile against the base; its findings are the tool's answer and kept. A goal of one group
/// had that review already: pi is sent nothing.
#[tokio::test]
async fn the_final_review_gets_the_goal_plan() {
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let (goal, session) = built_goal(&a, 2).await;
    assert_eq!(a.pi_prompts(), "", "no gate runs by itself");
    a.review_reply(FINDING);
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    let sent: Vec<Value> = a
        .pi_prompts()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(sent.len(), 1, "one review: {sent:?}");
    let prompt = sent[0]["prompt"].as_str().unwrap();
    for part in [
        "PR-style diff against base",
        "<goal_plan>",
        "Keep `value()` as it is.",
        "Deviation: twice() is a constant.",
        "`tests/missing.rs › twice_is_four` passes at the head, does not compile against the base",
        "Fact 2 (Fact 2 holds.): checked by hand",
    ] {
        assert!(prompt.contains(part), "{part:?} in {prompt}");
    }
    assert!(r.contains("a.txt loses its first value."), "{r}");
    let review = gate_of(&a, &goal).await["review"].clone();
    assert_eq!(review["state"], "findings", "{review}");
    assert!(
        review["text"]
            .as_str()
            .unwrap()
            .contains("a.txt loses its first value."),
        "{review}"
    );

    let a = setup().await;
    choose_model(&a, MODEL).await;
    let (goal, session) = built_goal(&a, 1).await;
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.starts_with("passed"), "{r}");
    assert_eq!(gate_of(&a, &goal).await["review"]["state"], "not_needed");
    assert_eq!(a.pi_prompts(), "", "the group's review read the same diff");
}

/// Has the fake pi take its time over the final review: what a deviation says goes into the prompt.
async fn slow_review(a: &Anvil, session: &str) {
    let slow = json!({ "text": "slow-reply:1500" });
    let r = call_tool(a, session, "record_deviation", slow).await;
    assert_eq!(r, "recorded.");
}

/// Stop ends final_gate at once, while a test runs at the base and while the AI review runs: nothing is left running or
/// checked out, and the next call goes on.
#[tokio::test]
async fn stop_ends_the_final_gate_in_both_phases() {
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let started = a.dir.path().join("started");
    let held = format!(
        "case \"$PWD\" in */base/*) touch '{}'; sleep 5;; esac; ",
        started.display()
    );
    let (goal, session) = built_goal_with(&a, 2, &held).await;
    slow_review(&a, &session).await;
    let stopped = async |phase: &str, begun: &dyn Fn() -> bool| {
        let call = a.tool(&session, "final_gate", json!({}));
        session_until(&a.base, &session, |s| s["finishing"] == phase && begun()).await;
        a.ok("GoalService/StopFinish", json!({ "goalId": goal }))
            .await;
        let r = tokio::time::timeout(std::time::Duration::from_secs(4), call)
            .await
            .expect("Stop ends the call")
            .unwrap();
        assert!(r.contains("Stopped by the reader"), "{r}");
        session_until(&a.base, &session, |s| s["finishing"].is_null()).await;
        let trees = git(a.work.path(), &["worktree", "list"]);
        assert!(!trees.contains("/base/"), "{trees}");
    };
    stopped("goal_verify", &|| started.exists()).await;
    assert_eq!(a.pi_prompts(), "", "no review yet");
    stopped("final_review", &|| !a.pi_prompts().is_empty()).await;
    let sent: Value = serde_json::from_str(a.pi_prompts().lines().next().unwrap()).unwrap();
    let pid = sent["pid"].to_string();
    until("pi ended", async || {
        !std::process::Command::new("kill")
            .args(["-0", &pid])
            .status()
            .unwrap()
            .success()
    })
    .await;
    assert_eq!(gate_of(&a, &goal).await["review"], Value::Null);
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("The review found nothing."), "{r}");
    assert_eq!(gate_of(&a, &goal).await["review"]["state"], "findings");
}

/// Quiet mode ends a running final review and refuses the call, as it refuses a start: the gate keeps no "did not run",
/// and the next call back in Assistant mode reviews.
#[tokio::test]
async fn quiet_mode_during_the_final_review_leaves_it_to_run_again() {
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let (goal, session) = built_goal(&a, 2).await;
    slow_review(&a, &session).await;
    let mode = async |mode: &str| {
        a.ok("SettingsService/SetMode", json!({ "mode": mode }))
            .await
    };
    let call = a.tool(&session, "final_gate", json!({}));
    until("the review runs", async || !a.pi_prompts().is_empty()).await;
    mode("MODE_QUIET").await;
    let r = call.await.unwrap();
    assert!(r.contains("Quiet mode"), "{r}");
    assert_eq!(gate_of(&a, &goal).await["review"], Value::Null);
    mode("MODE_ASSISTANT").await;
    session_until(&a.base, &session, |s| s["state"] == "running").await;
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("The review found nothing."), "{r}");
}

/// ANVIL-440: a final review whose answer can't be read is not a finished one: the gate doesn't pass, and the next call
/// reviews again.
#[tokio::test]
async fn a_failed_final_review_runs_again() {
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let (goal, session) = built_goal(&a, 2).await;
    a.review_reply("No block here.");
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(
        r.contains("unparseable") && r.contains("Call final_gate again"),
        "{r}"
    );
    let gate = gate_of(&a, &goal).await;
    assert_eq!(
        (&gate["review"], &gate["passed"]),
        (&Value::Null, &Value::Null),
        "{gate}"
    );
    a.review_reply(FINDING);
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(r.contains("a.txt loses its first value."), "{r}");
    assert_eq!(a.pi_prompts().lines().count(), 2, "it ran again");
    let gate = gate_of(&a, &goal).await;
    assert_eq!(gate["review"]["state"], "findings", "{gate}");
}

/// ANVIL-440: a second failure in a row, on another head too, holds the pull request: the reader is told why, and the
/// session is not nudged into one long review after another. A review that can be read ends the hold.
#[tokio::test]
async fn a_final_review_that_fails_twice_holds_the_pull_request() {
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let (goal, session) = built_goal(&a, 2).await;
    let gate = || call_tool(&a, &session, "final_gate", json!({}));
    let told = async || {
        let subject = "The final review keeps failing: Speed up reviews";
        let mut threads = crate::work_queue::threads(&a, subject).await;
        threads.retain(|t| t["closed"] != true);
        threads
    };
    a.review_reply("No block here.");
    gate().await;
    assert_eq!(told().await, Vec::<Value>::new(), "the session tries again");
    let owed = stops(&a, &session).await;
    assert!(owed.contains("final_gate"), "{owed}");

    let wt = worktree(&a, &goal, 1);
    commit_files(&wt, &[("c.txt", "c\n")], "Add c");
    for round in ["second", "third"] {
        let r = gate().await;
        assert!(
            r.contains("unparseable") && r.contains("the reader is told"),
            "{round}: {r}"
        );
        let threads = told().await;
        assert_eq!(threads.len(), 1, "{round}: {threads:?}");
        assert!(
            threads[0].to_string().contains("unparseable"),
            "{round}: {threads:?}"
        );
        assert_eq!(threads[0]["waiting"], true, "{round}: {threads:?}");
    }
    let owed = stops(&a, &session).await;
    assert!(!owed.contains("final_gate"), "{owed}");
    let description = json!({ "title": "Add twice", "body": "Text." });
    let r = call_tool(&a, &session, "write_pr_description", description).await;
    assert!(r.contains("call final_gate first"), "{r}");

    a.review_reply(CLEAN);
    let r = gate().await;
    assert!(r.starts_with("passed"), "{r}");
    assert_eq!(told().await, Vec::<Value>::new(), "settled");
}

/// Anvil needs no AI: with no model for the final review the gate goes on, and says it did not run.
#[tokio::test]
async fn the_final_gate_goes_on_without_a_model() {
    let a = setup().await;
    let (goal, session) = built_goal(&a, 2).await;
    let r = call_tool(&a, &session, "final_gate", json!({})).await;
    assert!(
        r.starts_with("passed") && r.contains("It did not run: no AI model is chosen"),
        "{r}"
    );
    assert_eq!(gate_of(&a, &goal).await["review"]["state"], "not_run");
    assert_eq!(a.pi_prompts(), "");
}

/// `crate_repository` on Forgejo, with `main` pushed.
async fn crate_on_forgejo(a: &Anvil) -> support::Shared {
    crate_repository(a);
    let work = a.work.path();
    let origin = a.dir.path().join("origin.git");
    let origin = origin.to_str().unwrap();
    git(
        a.dir.path(),
        &["init", "-q", "--bare", "-b", "main", origin],
    );
    git(work, &["remote", "add", "origin", origin]);
    git(work, &["push", "-q", "-u", "origin", "main"]);
    git(work, &["remote", "set-head", "origin", "main"]);
    crate::goals::on_forgejo(a).await
}

/// The Stop hook's answer to `session`.
async fn stops(a: &Anvil, session: &str) -> String {
    support::stop_hook(&a.socket(), Some(&a.token()), session, &json!({}))
        .await
        .to_string()
}

/// ANVIL-365 fact 12: the last close starts no gate by itself; the work session owes it. What the gate found is
/// answered with verdicts, then one round of fixes: their touched tests and every fact's test run, no second review.
/// A fix that rewrites a fact's test into one that passes at the base too is a finding again (condition 7.11). Once
/// nothing is left the fixes are pushed and the last group's finished head is the commit the gate passed at.
#[tokio::test]
async fn the_final_gate_runs_once_after_the_last_group() {
    let a = setup().await;
    choose_model(&a, MODEL).await;
    let _shared = crate_on_forgejo(&a).await;
    let verify = with_cargo("cargo test --offline --test new value_is_two");
    let plan = format!(
        "# Plan: a value\n\n## Group 1: The value\n\nFacts: 1\nLeaves main working: unused. Nothing reads it yet.\n\n- [ ] Two — verify: `{verify}`\n\n\
         ## Group 2: The rest\n\nFacts: 2\nLeaves main working: complete. It is the last part.\n\n- [ ] Write b.txt — verify: `test -f b.txt`\n"
    );
    let facts = [
        ("1", "tests/new.rs › value_is_two"),
        ("2", "checked by hand"),
    ];
    let goal = ready_with(&a, &facts, &plan).await;
    let session = start_group(&a, &goal, 1).await;
    let wt = worktree(&a, &goal, 1);
    let ran = a.dir.path().join("ran");
    touched_tests(&wt, &format!("echo \"$1\" >> '{}'", ran.display()));
    let lib = |n: i32| format!("pub fn value() -> i32 {{\n    {n}\n}}\n");
    let test = |check: &str| {
        format!("#[test]\nfn value_is_two() {{\n    assert!(proof::value() {check});\n}}\n")
    };
    commit_files(
        &wt,
        &[("src/lib.rs", &lib(2)), ("tests/new.rs", &test("== 2"))],
        "The value is 2",
    );
    steps_and_finish(&a, &session, &["1.1"]).await;
    let session = crate::goals::approve_planned(&a, &goal, 2).await;
    commit_files(&wt, &[("b.txt", "b\n")], "Add b");
    let r = steps_and_finish(&a, &session, &["2.1"]).await;
    assert!(r.contains("Now call final_gate"), "{r}");
    assert!(gate_of(&a, &goal).await.is_null(), "no gate by itself");
    assert_eq!(a.pi_prompts(), "");
    let owed = stops(&a, &session).await;
    assert!(owed.contains("final_gate"), "{owed}");
    let status = || call_tool(&a, &session, "goal_status", json!({ "goal": goal }));
    let s = status().await;
    assert!(s.contains("next: final_gate, in the work session"), "{s}");

    // The first call: everything found comes back together, and nothing goes on without verdicts.
    let gate = || call_tool(&a, &session, "final_gate", json!({}));
    let head = || git(&wt, &["rev-parse", "HEAD"]);
    let first = head();
    a.review_reply(FINDING);
    let r = gate().await;
    assert!(
        r.contains("a.txt loses its first value.") && r.contains("record_verdicts"),
        "{r}"
    );
    let r = gate().await;
    assert!(r.contains("call record_verdicts first"), "{r}");
    let verdicts = |report: &'static str| {
        call_tool(
            &a,
            &session,
            "record_verdicts",
            json!({ "report": report, "accepted": 1 }),
        )
    };
    let r = verdicts("1. Confirmed: a.txt.").await;
    assert!(
        r.starts_with("recorded") && r.contains("call final_gate again"),
        "{r}"
    );
    // The tools a fix needs work on the last closed group.
    let r = call_tool(&a, &session, "run_tests", json!({ "command": "true" })).await;
    assert!(r.contains("has no scripts/in-container.sh"), "{r}");
    let deviation = json!({ "text": "Fixed at the gate." });
    let r = call_tool(&a, &session, "record_deviation", deviation).await;
    assert_eq!(r, "recorded.");

    // A fix that breaks fact 1: only a fix clears it, with no verdict asked.
    std::fs::remove_file(&ran).unwrap();
    commit_files(&wt, &[("src/lib.rs", &lib(3))], "Break the value");
    let r = gate().await;
    assert!(
        r.contains("its test fails at the goal's head") && !r.contains("Call record_verdicts"),
        "{r}"
    );
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap().trim(),
        first,
        "the fixes' touched tests, from the first call's head"
    );

    // Condition 7.11: the test rewritten into one the base passes too.
    commit_files(
        &wt,
        &[("src/lib.rs", &lib(2)), ("tests/new.rs", &test("> 0"))],
        "Loosen the test",
    );
    let r = gate().await;
    assert!(
        r.contains("proves nothing") && r.contains("Call record_verdicts"),
        "{r}"
    );
    let stored = gate_of(&a, &goal).await;
    assert_eq!(stored["facts"][0]["at_base"], "passes", "{stored}");
    let r = gate().await;
    assert!(r.contains("call record_verdicts first"), "{r}");
    let r = verdicts("1. Confirmed: the test proves nothing.").await;
    assert!(r.starts_with("recorded"), "{r}");

    commit_files(&wt, &[("tests/new.rs", &test("== 2"))], "Tighten the test");
    let r = gate().await;
    assert!(r.starts_with("passed"), "{r}");
    assert_eq!(a.pi_prompts().lines().count(), 1, "no second review");
    let bare = a.dir.path().join("origin.git");
    let branch = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]);
    assert_eq!(git(&bare, &["rev-parse", &branch]), head(), "pushed");
    let finished: String =
        sqlx::query_scalar("SELECT finished_head FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(&goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
    assert_eq!(finished, head(), "the head merge_pr takes");
    let stored = gate_of(&a, &goal).await;
    assert_eq!(stored["passed"], json!(head()), "{stored}");
    assert_eq!(stored["accepted"], 2, "both rounds': {stored}");
    assert_eq!(
        stored["fixed"],
        json!(["Break the value", "Loosen the test", "Tighten the test"])
    );
    let r = gate().await;
    assert!(r.contains("has passed at this commit already"), "{r}");
    let owed = stops(&a, &session).await;
    assert!(!owed.contains("final_gate"), "{owed}");
    let s = status().await;
    assert!(!s.contains("final gate"), "{s}");
}

/// A goal whose work session is gone at its last close has nobody to call final_gate: the inbox says that it waits.
#[tokio::test]
async fn the_inbox_says_the_final_gate_waits_for_a_goal_with_no_work_session() {
    let a = setup().await;
    bare_repository(&a);
    let verify = "test -f a.txt";
    let plan = format!("# Plan: a\n\n## Group 1: A\n\n- [ ] Write a.txt — verify: `{verify}`\n");
    let goal = ready_with(
        &a,
        &[("1", "checked by hand")],
        &plan.replace("## Group 1: A\n", "## Group 1: A\n\nFacts: 1\n"),
    )
    .await;
    let session = start_group(&a, &goal, 1).await;
    commit_files(&worktree(&a, &goal, 1), &[("a.txt", "a\n")], "Add a");
    // As a goal set up before one session built it all: its own session is an ended one.
    sqlx::query("UPDATE goals SET session_id = '' WHERE id = ?")
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    steps_and_finish(&a, &session, &["1.1"]).await;
    let waits = crate::work_queue::threads(&a, "The final gate waits: Speed up reviews").await;
    assert_eq!(waits.len(), 1, "{waits:?}");
}

/// ANVIL-365 fact 9: a goal of two groups, set up and built to its described pull request, opens four terminals: one
/// work session, the plan's council and a review for each group. The work session writes the description itself.
#[tokio::test]
async fn a_two_group_goal_opens_four_terminals() {
    use crate::goals::{TITLE, approve_planned, pass_gate, write_description};
    let a = setup().await;
    bare_repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let issue = issue(&a, true).await;
    let (goal, setup_session) = start_setup(&a, &issue).await;
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;
    queue(&a, &issue).await;
    item_until(&a, &issue, |i| i.0 == "running").await;
    until("group 1 runs", async || {
        group(&get_goal(&a, &goal).await, 1)["state"] == "running"
    })
    .await;
    let session = approve_planned(&a, &goal, 1).await;
    assert_eq!(
        session, setup_session,
        "the session that set it up builds it"
    );
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    approve_planned(&a, &goal, 2).await;
    commit_files(&worktree(&a, &goal, 1), &[("b.txt", "b\n")], "Add b");
    steps_and_finish(&a, &session, &["2.1"]).await;
    pass_gate(&a, &session).await;
    write_description(&a, &session).await;
    let prs = local_prs(&a).await;
    assert_eq!((prs.len(), prs[0].3.as_str()), (1, TITLE), "{prs:?}");
    let purposes: Vec<String> = sqlx::query_scalar(
        "SELECT purpose FROM terminals WHERE purpose != 'issue' ORDER BY purpose",
    )
    .fetch_all(&a.pool().await)
    .await
    .unwrap();
    assert_eq!(purposes, ["council", "review", "review", "work"]);
}

/// ANVIL-365 fact 15: the merge that finishes a goal closes its work session, running or at rest, and only then does
/// its worktree go.
#[tokio::test]
async fn a_done_goal_closes_its_work_session_before_its_worktree_goes() {
    for at_rest in [false, true] {
        let a = setup().await;
        let (goal, session) = built_goal(&a, 1).await;
        let wt = worktree(&a, &goal, 1);
        if at_rest {
            assert!(a.terminals.rest(&session).await.unwrap());
        }
        session_until(&a.base, &session, |s| {
            s["state"] == if at_rest { "awaiting" } else { "running" }
        })
        .await;
        reader_merges(&a, &pr_url(&get_goal(&a, &goal).await, 1)).await;
        assert_eq!(get_goal(&a, &goal).await["goal"]["progress"], "done");
        for _ in 0..300 {
            if !wt.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(!wt.exists(), "the merged goal's worktree goes");
        let state = a
            .terminals
            .purpose_state(&session)
            .await
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(state, "closed", "at rest: {at_rest}");
    }
}

/// A fact the reader changed in a group's plan is the one the final gate proves: its words and the test it names.
#[tokio::test]
async fn the_final_gate_proves_the_facts_a_group_plan_changed() {
    let a = setup().await;
    bare_repository(&a);
    let plan =
        "# Plan: a\n\n## Group 1: A\n\nFacts: 1\n\n- [ ] Write a.txt — verify: `test -f a.txt`\n";
    let goal = ready_with(&a, &[("1", "tests/old.rs › old (case)")], plan).await;
    let session = crate::goals::start_group_planning(&a, &goal, 1).await;
    let markdown = crate::goals::outline_plan(&a, &goal, 1).await;
    let changed = markdown.replace(
        "Fact 1 holds. (test: tests/old.rs › old (case))",
        "Another fact holds. (test: tests/new.rs › new (case))",
    );
    assert_ne!(changed, markdown, "{markdown}");
    let call = a.tool(&session, "propose_steps", json!({ "markdown": changed }));
    waiting(&a, &session, "draft").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    assert!(call.await.unwrap().starts_with("approved"));
    commit_files(&worktree(&a, &goal, 1), &[("a.txt", "a\n")], "Add a");
    steps_and_finish(&a, &session, &["1.1"]).await;
    call_tool(&a, &session, "final_gate", json!({})).await;
    let facts = gate_of(&a, &goal).await["facts"].clone();
    assert_eq!(facts[0]["text"], "Another fact holds.", "{facts}");
    assert_eq!(facts[0]["test"], "tests/new.rs › new (case)", "{facts}");
    assert_eq!(facts.as_array().unwrap().len(), 1, "{facts}");
}

/// A GROUPS goal built, gated and described on Local, its PR approved at a head whose checks ended with `jobs`
/// (`(run_id, name, state, unsupported)` rows, `?1` the run): the goal, its PR's url and that head.
async fn built_with_checks(a: &Anvil, jobs: &str) -> (String, String, String) {
    use crate::goals::{approve_planned, pass_gate, write_description};
    bare_repository(a);
    let (goal, _, url) = local_group_one(a).await;
    let session = approve_planned(a, &goal, 2).await;
    let wt = worktree(a, &goal, 1);
    std::fs::create_dir_all(wt.join(".forgejo/workflows")).unwrap();
    let ci = (".forgejo/workflows/ci.yml", "on: pull_request\n");
    commit_files(&wt, &[("b.txt", "b\n"), ci], "Add b and CI");
    steps_and_finish(a, &session, &["2.1"]).await;
    pass_gate(a, &session).await;
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let (repo, _) = url
        .strip_prefix("local:")
        .and_then(|u| u.rsplit_once('#'))
        .unwrap();
    let pool = a.pool().await;
    let run: i64 = sqlx::query_scalar(
        "INSERT INTO local_check_runs (repo_path, sha, number, head, base, state) \
         VALUES (?, ?, 1, 'h', 'main', 'finished') RETURNING id",
    )
    .bind(repo)
    .bind(&head)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(&format!(
        "INSERT INTO local_check_jobs (run_id, name, state, unsupported) VALUES {jobs}"
    ))
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    write_description(a, &session).await;
    (goal, url, head)
}

fn wire(url: &str) -> Value {
    let (path, n) = url
        .strip_prefix("local:")
        .and_then(|u| u.rsplit_once('#'))
        .unwrap();
    json!({"local": {"path": path}, "index": n.parse::<u32>().unwrap()})
}

async fn approve(a: &Anvil, pr: &Value, head: &str) {
    a.ok(
        "PrService/SubmitReview",
        json!({"pr": pr, "event": "approve", "body": "", "headSha": head}),
    )
    .await;
}

/// ANVIL-287: checks that can't pass here (a job with no image, a run where no job passed) no longer strand a goal. The
/// reader merges past them, the reason is on the PR, and the goal ends as after any merge.
#[tokio::test]
async fn merge_anyway_passes_checks_that_cannot_run_here_and_finishes_the_goal() {
    for (jobs, says) in [
        (
            "(?1, 'ci/test', 'success', NULL), (?1, 'ci/mac', 'skipped', 'macos-14')",
            "a job needs runs-on macos-14, which has no image here",
        ),
        (
            "(?1, 'ci/test', 'skipped', NULL)",
            "the checks at the head ran no job",
        ),
    ] {
        let a = setup().await;
        let (goal, url, head) = built_with_checks(&a, jobs).await;
        let pr = wire(&url);
        approve(&a, &pr, &head).await;
        let got = a.ok("PrService/GetPrActions", json!({ "pr": pr })).await["actions"].take();
        assert!(got["blocked"]["merge"].is_string(), "{got}");
        let offer = &got["mergeAnyway"];
        assert_eq!(offer["asksWhy"], true, "{got}");
        assert!(offer["skips"].as_str().unwrap().contains(says), "{got}");

        let run = json!({"pr": pr, "kind": "merge-anyway", "headSha": head, "method": "squash",
                         "comment": "Tried on my own Mac."});
        let v = a.ok("PrService/RunPrAction", run).await;
        assert_eq!(v["actions"]["state"], "merged", "{v}");
        assert_eq!(git(a.work.path(), &["show", "main:b.txt"]), "b");
        let summary = a.ok("PrService/GetSummary", json!({ "pr": pr })).await;
        let kept = summary["entries"].to_string();
        assert!(
            kept.contains(says) && kept.contains("Tried on my own Mac."),
            "{kept}"
        );
        a.notify.check().await.unwrap();
        let got = get_goal(&a, &goal).await;
        assert_eq!(got["goal"]["progress"], "done", "{got}");
    }
}

/// Merge anyway is the reader's, and skips the checks gate alone: the point of contact is still held by it, and the
/// reader by every other gate, by an empty reason and by a head that moved.
#[tokio::test]
async fn merge_anyway_is_never_merge_prs() {
    let a = setup().await;
    let jobs = "(?1, 'ci/mac', 'skipped', 'macos-14')";
    let (goal, url, head) = built_with_checks(&a, jobs).await;
    let pr = wire(&url);
    queued_at(&a, &goal, 1).await;
    let session = contact(&a, true).await;
    let r = merge_pr(&a, &session, &issue_of(&a, &goal).await).await;
    assert!(r.contains("a job needs runs-on macos-14"), "{r}");

    let refused = async |head: &str, why: &str, says: &str| {
        let ask = json!({"pr": pr, "kind": "merge-anyway", "headSha": head, "method": "squash", "comment": why});
        let v = a.refused("PrService/RunPrAction", ask).await;
        assert!(v.contains(says), "{says:?} in {v}");
        assert_eq!(local_prs(&a).await[0].2, "open");
    };
    refused(&head, "Fine.", "needs your approval").await;
    approve(&a, &pr, &head).await;
    refused(&head, "  ", "say why").await;
    refused("0000000", "Fine.", "new commits").await;
    let title = json!({"pr": pr, "kind": "convert-draft", "headSha": head});
    a.ok("PrService/RunPrAction", title).await;
    refused(&head, "Fine.", "ready for review").await;
}

/// "Keep pull requests in Anvil" for `a.work`, added first.
async fn keep_prs(a: &Anvil, keep: bool) {
    let path = a.work.path();
    a.ok("LocalService/AddRepo", json!({ "path": path })).await;
    a.ok(
        "LocalService/SetKeepPrs",
        json!({ "path": path, "keep": keep }),
    )
    .await;
}

/// Every branch of the bare origin, with its commit.
fn origin_refs(a: &Anvil) -> String {
    git(&a.dir.path().join("origin.git"), &["for-each-ref"])
}

/// Someone else's work on origin, in a branch that happens to be named `branch`.
fn plant(a: &Anvil, branch: &str) {
    let work = a.work.path();
    let theirs = git(
        work,
        &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Theirs"],
    );
    let to = format!("{theirs}:refs/heads/{branch}");
    git(work, &["push", "-q", "origin", &to]);
}

/// A commit on the local main that origin doesn't have.
fn unpushed(a: &Anvil) -> String {
    let work = a.work.path();
    git(work, &["commit", "-q", "--allow-empty", "-m", "Not pushed"]);
    git(work, &["rev-parse", "HEAD"])
}

fn has(a: &Anvil, commit: &str, branch: &str) -> bool {
    let with = git(
        a.work.path(),
        &["branch", "--contains", commit, "--list", branch],
    );
    !with.is_empty()
}

/// The pull requests Anvil wrote on the mock Forgejo.
fn forge_writes(shared: &support::Shared) -> Vec<String> {
    let f = shared.lock().unwrap();
    let pulls = f.writes.iter().filter(|(c, _)| c.contains("/pulls"));
    pulls.map(|(c, _)| c.clone()).collect()
}

async fn gone(path: &std::path::Path) {
    for _ in 0..200 {
        if !path.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{} is still there", path.display());
}

#[tokio::test]
async fn old_forgejo_prs_are_still_found_with_the_switch_on() {
    let a = setup().await;
    crate::goals::repository(&a);
    let shared = crate::goals::on_forgejo(&a).await;
    keep_prs(&a, true).await;
    let old = crate::causes::forge_pr(&shared, 20, Some("main"));
    let repos = a.ok("LocalService/GetLocal", json!({})).await;
    assert_eq!(
        (
            &repos["repos"][0]["forgejoRepo"],
            &repos["repos"][0]["keepPrs"]
        ),
        (&json!("rh/anvil"), &json!(true)),
        "{repos}"
    );
    let session = start(&a, a.work.path(), "repo").await;
    // By its url, and by its number, which no Local PR has.
    for named in [json!(old), json!(20)] {
        let bug = support::goals::issue_of(&a, "bug").await;
        let r = call_tool(&a, &session, "bug_cause", json!({ "id": bug, "pr": named })).await;
        let cause = crate::causes::cause_of(&a, &bug).await;
        assert_eq!(cause, ("pr".to_owned(), old.clone()), "{named}: {r}");
    }

    // A commit's page, and the page of the pull request it came through.
    let r = crate::causes::Repo::new().await;
    let (cwd, on) = (
        r.cwd(),
        |keep: bool| json!({ "path": r.cwd(), "keep": keep }),
    );
    r.a.call("LocalService/AddRepo", json!({ "path": cwd }))
        .await;
    r.a.call("LocalService/SetKeepPrs", on(true)).await;
    r.commit("Write b (#7)", &[("src/b.rs", "b\n")]);
    let fix = r.commit("Fix b", &[("src/b.rs", "b fixed\n")]);
    let page = r.causes().commit_page(&cwd, &fix).await.unwrap();
    assert_eq!(page, format!("{}/o/r/commit/{fix}", r.base));
    let fix = anvil_server::local::causes::Fix::Commit(fix);
    let found = r.causes().candidates(&cwd, &fix).await.unwrap();
    let seven = anvil_core::local::cause::Cause::Pr(format!("{}/o/r/pulls/7", r.base));
    assert_eq!(found[0].cause, seven);
}

#[tokio::test]
async fn a_repository_on_forgejo_set_to_local_opens_a_local_pr_and_pushes_nothing() {
    let a = setup().await;
    crate::goals::repository(&a);
    let shared = crate::goals::on_forgejo(&a).await;
    keep_prs(&a, true).await;
    let ahead = unpushed(&a);

    // A goal: its PR at the plan's approval, from the local main.
    let (goal, slug) = ready_here(&a, GROUPS).await;
    let branch = format!("{slug}-1");
    plant(&a, &branch);
    let before = origin_refs(&a);
    let url = pr_url(&get_goal(&a, &goal).await, 1);
    assert!(url.starts_with("local:"), "{url}");
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    assert!(has(&a, &ahead, &branch), "from the local main");
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    assert_eq!(local_prs(&a).await[0].1, "main");
    reader_merges(&a, &url).await;
    a.notify.check().await.unwrap();
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["doneBy"], "merge", "{got}");
    assert_eq!(git(a.work.path(), &["show", "main:a.txt"]), "a");
    // Group 2 cancelled and started again after the merge: its branch goes back to main, here alone.
    let second = group(&got, 2)["sessionId"].as_str().unwrap().to_owned();
    a.ok("TerminalService/CancelSession", json!({ "id": second }))
        .await;
    start_group(&a, &goal, 2).await;
    assert_eq!(origin_refs(&a), before, "a goal pushed or deleted");

    // A goal given up before its first group: its PR is closed, in Anvil alone.
    let (unused, slug) = ready_here(&a, GROUPS).await;
    let made = worktree(&a, &unused, 1);
    assert!(made.is_dir());
    plant(&a, &format!("{slug}-1"));
    let before = origin_refs(&a);
    a.ok(
        "GoalService/EndGoal",
        json!({ "id": unused, "reason": "Not needed." }),
    )
    .await;
    gone(&made).await;
    assert_eq!(origin_refs(&a), before, "a withdrawn goal wrote to origin");

    // One-shots with their PR at the start, signed in and signed out, then cancelled.
    for signed_in in [true, false] {
        if !signed_in {
            a.ok("AuthService/ClearToken", json!({})).await;
        }
        let issue = issue(&a, true).await;
        let (goal, session) = crate::goals::one_shot(&a, &issue, true).await;
        let got = get_goal(&a, &goal).await;
        let url = pr_url(&got, 1);
        assert!(url.starts_with("local:"), "signed in {signed_in}: {url}");
        let branch = group(&got, 1)["branch"].as_str().unwrap().to_owned();
        plant(&a, &branch);
        let before = origin_refs(&a);
        a.ok("TerminalService/CancelSession", json!({ "id": session }))
            .await;
        gone(&worktree(&a, &goal, 1)).await;
        assert_eq!(origin_refs(&a), before, "signed in {signed_in}");
    }
    assert_eq!(forge_writes(&shared), Vec::<String>::new());
}

/// A one-shot's start that fails, at its PR or when it is recorded: on Local origin keeps a branch of the same name; on
/// Forgejo the branch the start pushed goes, and one it couldn't push over stays.
#[tokio::test]
async fn a_failed_local_start_leaves_origin_alone() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Fails {
        Pr,
        Record,
        Push,
    }
    for (keep, fails) in [
        (true, Fails::Pr),
        (true, Fails::Record),
        (false, Fails::Pr),
        (false, Fails::Record),
        (false, Fails::Push),
    ] {
        let case = format!("kept in Anvil {keep}, fails at {fails:?}");
        let a = setup().await;
        crate::goals::repository(&a);
        let shared = crate::goals::on_forgejo(&a).await;
        keep_prs(&a, keep).await;
        let (issue, pool) = (issue(&a, true).await, a.pool().await);
        let branch = "speed-up-reviews-1";
        if keep || fails == Fails::Push {
            plant(&a, branch);
        }
        match fails {
            Fails::Record => {
                sqlx::query(
                    "CREATE TRIGGER no_start BEFORE UPDATE ON goal_groups WHEN NEW.state = 'running' \
                     BEGIN SELECT RAISE(ABORT, 'not recorded'); END",
                )
                .execute(&pool)
                .await
                .unwrap();
            }
            // The branch has an open PR into another base.
            Fails::Pr if keep => {
                let repo = git(a.work.path(), &["rev-parse", "--show-toplevel"]);
                sqlx::query(
                    "INSERT INTO local_prs (repo_path, number, head, base, title, state, merged_sha, created_ms, updated_ms) \
                     VALUES (?, 1, ?, 'other', 'T', 'open', '', 0, 0)",
                )
                .bind(repo)
                .bind(branch)
                .execute(&pool)
                .await
                .unwrap();
            }
            Fails::Pr => {
                let call = "POST /api/v1/repos/rh/anvil/pulls".to_owned();
                let mut f = shared.lock().unwrap();
                f.refuse.insert(call, (422, "no".into()));
            }
            Fails::Push => {}
        }
        let before = origin_refs(&a);
        a.refused(
            "GoalService/OneShot",
            json!({ "issueId": issue, "kind": "claude", "openPr": true }),
        )
        .await;
        let goal: String = sqlx::query_scalar("SELECT id FROM goals")
            .fetch_one(&pool)
            .await
            .unwrap();
        gone(&worktree(&a, &goal, 1)).await;
        // The branch here goes last.
        for _ in 0..200 {
            if git(a.work.path(), &["branch", "--list", branch]).is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(
            git(a.work.path(), &["branch", "--list", branch]),
            "",
            "{case}: undone here"
        );
        assert_eq!(origin_refs(&a), before, "{case}");
    }
}

/// Group 2's file written and its step done, then finished: its PR's url.
async fn second_finished(a: &Anvil, goal: &str) -> String {
    let session = crate::goals::approve_planned(a, goal, 2).await;
    let wt = worktree(a, goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = call_tool(a, &session, "complete_step", json!({ "id": "2.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    pr_url(&get_goal(a, goal).await, 2)
}

#[tokio::test]
async fn a_goal_finishes_where_its_first_pr_opened() {
    // Started on Forgejo, the switch on before group 1's finish starts group 2.
    let a = setup().await;
    let (goal, slug, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    keep_prs(&a, true).await;
    let ahead = unpushed(&a);
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    let got = get_goal(&a, &goal).await;
    assert_eq!(group(&got, 1)["state"], "done", "{got}");
    let url = second_finished(&a, &goal).await;
    assert_eq!(url, "http://forge.test/rh/anvil/pulls/2");
    assert_eq!(local_prs(&a).await, vec![]);
    let branch = format!("{slug}-1");
    assert!(!has(&a, &ahead, &branch), "from origin's main");

    // Started on Local, by the switch or signed out; then off, or signed in.
    for switch in [true, false] {
        let a = setup().await;
        crate::goals::repository(&a);
        if switch {
            crate::goals::on_forgejo(&a).await;
            keep_prs(&a, true).await;
        }
        let (goal, slug) = ready_here(&a, GROUPS).await;
        let before = origin_refs(&a);
        let session = start_group(&a, &goal, 1).await;
        group_one_done(&a, &goal, &session, "a\n").await;
        match switch {
            true => keep_prs(&a, false).await,
            false => drop(crate::goals::on_forgejo(&a).await),
        }
        let ahead = unpushed(&a);
        let r = finish(&a, &session, "").await;
        assert!(r.starts_with("finished"), "{r}");
        let first = pr_url(&get_goal(&a, &goal).await, 1);
        reader_merges(&a, &first).await;
        a.notify.check().await.unwrap();
        let url = second_finished(&a, &goal).await;
        assert!(
            url.starts_with("local:") && url != first,
            "by the switch {switch}: {url} after {first}"
        );
        let branch = format!("{slug}-1");
        assert!(has(&a, &ahead, &branch), "from the local main");
        assert_eq!(origin_refs(&a), before, "by the switch {switch}");
    }
}

/// A pull request `n` on the mock Forgejo whose head is `sha`.
fn forge_head(shared: &support::Shared, n: u64, sha: &str) {
    let at = "2026-12-08T00:00:00Z";
    let pr = support::pr("http://forge.test", "rh/anvil", n, "me", at, sha);
    shared.lock().unwrap().prs.push(pr);
}

#[tokio::test]
async fn the_agents_tools_follow_the_goals_pull_request() {
    let a = setup().await;
    crate::goals::repository(&a);
    let shared = crate::goals::on_forgejo(&a).await;
    keep_prs(&a, true).await;
    let (goal, slug, url) = local_group_one(&a).await;
    let session = crate::goals::approve_planned(&a, &goal, 2).await;
    let n: u64 = url.rsplit_once('#').unwrap().1.parse().unwrap();
    let theirs = "f".repeat(40);
    forge_head(&shared, n, &theirs);
    let head = git(a.work.path(), &["rev-parse", &format!("{slug}-1")]);
    let here = start(&a, a.work.path(), "repo").await;

    // A session of no goal follows the switch; the goal's follows its PR, whatever the switch says now.
    for (keep, session, want) in [
        (true, &here, &head),
        (true, &session, &head),
        (false, &here, &theirs),
        (false, &session, &head),
    ] {
        keep_prs(&a, keep).await;
        let r = call_tool(&a, session, "ci_status", json!({ "pr": n })).await;
        assert!(r.starts_with(&format!("head {want}")), "{keep}: {r}");
        let r = call_tool(&a, session, "pr_comments", json!({ "pr": n })).await;
        assert_eq!(r.trim(), format!("No comments on #{n}."), "{keep}");
        let r = call_tool(&a, session, "review_status", json!({ "pr": n })).await;
        let local = want == &head;
        assert_eq!(
            r.starts_with("none: no AI review yet"),
            local,
            "{keep}: {r}"
        );
        let r = call_tool(&a, session, "job_log", json!({ "pr": n, "job": 1 })).await;
        assert_eq!(r.contains("no local check job 1"), local, "{keep}: {r}");
    }

    // With the switch off, its wait is read on Local too: what it says, and the look that ends it.
    let r = call_tool(&a, &session, "wait_for", json!({ "pr": n, "ref": "main" })).await;
    assert!(r.contains("No checks run at main here"), "{r}");
    let r = call_tool(&a, &session, "wait_for", json!({ "pr": n })).await;
    assert!(r.starts_with("waiting: step 2.1 waits for"), "{r}");
    reader_merges(&a, &url).await;
    a.notify.check().await.unwrap();
    let got = get_goal(&a, &goal).await;
    let over = format!("step 2.1's wait is over: #{n} merged");
    assert!(got["history"].to_string().contains(&over), "{got}");

    // A goal on Forgejo reads Forgejo with the switch on.
    let a = setup().await;
    let (goal, _, shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    keep_prs(&a, true).await;
    forge_head(&shared, 30, &theirs);
    let r = call_tool(&a, &session, "ci_status", json!({ "pr": 30 })).await;
    assert!(r.starts_with(&format!("head {theirs}")), "{r}");
}
