//! The goal flow on Local (issue ea8ea532, "The Local forge", part 4): a goal in a repository with no Forgejo opens a
//! Local PR at finish_group, pushes nothing, waits for Local checks, and merges locally.

use crate::goals::{GROUPS, finish, git, group, group_one_done, start_group, worktree};
use crate::support;

use serde_json::{Value, json};
use support::goals::*;

/// `a.work` as a repository with one commit on main and no remote.
fn bare_repository(a: &Anvil) {
    let work = a.work.path();
    git(work, &["init", "-q", "-b", "main"]);
    git(work, &["config", "user.email", "me@example.com"]);
    git(work, &["config", "user.name", "Me"]);
    std::fs::write(work.join("README"), "hello\n").unwrap();
    git(work, &["add", "README"]);
    git(work, &["commit", "-q", "-m", "First"]);
}

/// A goal with GROUPS, ready, in the repository as it is: its id and slug.
async fn ready_here(a: &Anvil) -> (String, String) {
    let issue = issue(a, true).await;
    let (goal, session) = start_setup(a, &issue).await;
    through_plan_with(a, &session, "DECISION_APPROVE", GROUPS).await;
    session_until(&a.base, &session, |s| s["state"] == "closed").await;
    let slug = get_goal(a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    (goal, slug)
}

/// The Local PRs as kept: (head, base, state, title).
async fn local_prs(a: &Anvil) -> Vec<(String, String, String, String)> {
    sqlx::query_as("SELECT head, base, state, title FROM local_prs ORDER BY number")
        .fetch_all(&a.pool().await)
        .await
        .unwrap()
}

fn pr_url(got: &Value, n: i64) -> String {
    group(got, n)["prUrl"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn finish_group_with_no_remote_opens_a_local_pr_and_pushes_nothing() {
    let a = setup().await;
    bare_repository(&a);
    let (goal, slug) = ready_here(&a).await;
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

/// The reader marks the Local PR of `url` ready, approves its head and squashes it through the PR page's API.
async fn reader_merges(a: &Anvil, url: &str) {
    let (path, n) = url
        .strip_prefix("local:")
        .and_then(|u| u.rsplit_once('#'))
        .unwrap();
    let pr = json!({"local": {"path": path}, "index": n.parse::<u32>().unwrap()});
    let head: String = sqlx::query_scalar("SELECT head FROM local_prs WHERE number = ?")
        .bind(n.parse::<i64>().unwrap())
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    let sha = git(a.work.path(), &["rev-parse", &head]);
    a.ok(
        "PrService/RunPrAction",
        json!({"pr": pr, "kind": "mark-ready", "headSha": sha}),
    )
    .await;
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
    let (goal, _) = ready_here(&a).await;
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

    let (second, _) = ready_here(&a).await;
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
async fn queued_at(a: &Anvil, goal: &str, at: i64) {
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
async fn local_group_one(a: &Anvil) -> (String, String, String) {
    let (goal, slug) = ready_here(a).await;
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
    let (goal, _, _shared) = crate::goals::ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    let url = pr_url(&get_goal(&a, &goal).await, 1);
    assert!(url.starts_with("http://forge.test/"), "{url}");

    a.ok("AuthService/ClearToken", json!({})).await;
    // Sign-out keeps the base url and drops the token: the PR is out of reach, not Local.
    use anvil_server::local::issues::{StoredPr, stored_pr};
    assert_eq!(
        stored_pr(&a.pool().await, &url).await.unwrap(),
        StoredPr::SignedOut
    );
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
    let (goal, slug) = ready_here(&a).await;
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
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true, "contactMerges": merges } } }),
    )
    .await;
}

/// `set_contact`, then the point of contact's repository session.
async fn contact(a: &Anvil, merges: bool) -> String {
    set_contact(a, merges).await;
    start(a, a.work.path(), "repo").await
}

async fn merge_pr(a: &Anvil, session: &str, issue: &str) -> String {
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

async fn issue_of(a: &Anvil, goal: &str) -> String {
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

/// The issue's "Done when": a queued goal runs from setup to merged on a repository with no remote. Setup, plan, each
/// group's plan and steps, finish_group, the describe session's description (out of WIP), then the point of contact's
/// merge_pr squashes the Local PR into main.
#[tokio::test]
async fn a_queued_goal_runs_from_setup_to_merged_with_no_origin() {
    use crate::goals::{TITLE, approve_planned, describe_session, write_description};
    let a = setup().await;
    bare_repository(&a);
    agents(&a, &[("AGENT_KIND_CLAUDE", "")]).await;
    let issue = issue(&a, true).await;
    queue(&a, &issue).await;
    let (_, goal, _) = item_until(&a, &issue, |i| i.0 == "running").await;
    let (setup_session, _) = setup_argv(&a, &goal).await;
    through_plan_with(&a, &setup_session, "DECISION_APPROVE", GROUPS).await;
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

    // The describe session takes it out of WIP; the reader hears it is ready, by its Local number.
    write_description(&a, &describe_session(&a).await).await;
    let prs = local_prs(&a).await;
    assert_eq!((prs.len(), prs[0].3.as_str()), (1, TITLE), "{prs:?}");
    let ready = crate::work_queue::threads(&a, "Ready to merge: Speed up reviews").await;
    assert!(
        format!("{ready:?}").contains("Local PR #1 is ready to merge"),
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

/// `bare_repository` with a workflow file, so its heads have Local checks.
fn repository_with_workflow(a: &Anvil) {
    bare_repository(a);
    let work = a.work.path();
    std::fs::create_dir_all(work.join(".github/workflows")).unwrap();
    std::fs::write(
        work.join(".github/workflows/ci.yml"),
        "on: pull_request\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n",
    )
    .unwrap();
    git(work, &["add", ".github"]);
    git(work, &["commit", "-q", "-m", "CI"]);
}

/// Group 1's work committed in a goal whose repository has a workflow; its Local checks run, as act would leave them,
/// seeded before finish opens the PR, so the watcher finds a run and starts none: the session and the run's id.
async fn group_with_run(
    a: &Anvil,
    run: &str,
    jobs: &[(&str, &str, Option<&str>)],
) -> (String, i64) {
    let (goal, _) = ready_here(a).await;
    let session = start_group(a, &goal, 1).await;
    group_one_done(a, &goal, &session, "a\n").await;
    let head = git(&worktree(a, &goal, 1), &["rev-parse", "HEAD"]);
    // The main checkout as Git names it, as Local PRs key it.
    let list = git(a.work.path(), &["worktree", "list", "--porcelain"]);
    let repo = list
        .lines()
        .next()
        .unwrap()
        .strip_prefix("worktree ")
        .unwrap();
    let pool = a.pool().await;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO local_check_runs (repo_path, sha, number, head, base, state) \
         VALUES (?, ?, 1, 'x', 'main', ?) RETURNING id",
    )
    .bind(repo)
    .bind(&head)
    .bind(run)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (name, state, unsupported) in jobs {
        sqlx::query(
            "INSERT INTO local_check_jobs (run_id, name, state, unsupported) VALUES (?, ?, ?, ?)",
        )
        .bind(id)
        .bind(name)
        .bind(state)
        .bind(unsupported)
        .execute(&pool)
        .await
        .unwrap();
    }
    (session, id)
}

#[tokio::test]
async fn finish_on_local_waits_for_the_running_checks_then_finishes_green() {
    let a = setup().await;
    repository_with_workflow(&a);
    let (session, run) = group_with_run(&a, "running", &[("CI/test", "running", None)]).await;
    let call = a.tool(&session, "finish_group", json!({ "notes": "" }));
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert!(!call.is_finished(), "finish waits while the checks run");
    let pool = a.pool().await;
    sqlx::query("UPDATE local_check_jobs SET state = 'success' WHERE run_id = ?")
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE local_check_runs SET state = 'finished' WHERE id = ?")
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();
    let r = tokio::time::timeout(std::time::Duration::from_secs(30), call)
        .await
        .expect("finish ends once the checks pass")
        .unwrap();
    assert!(r.starts_with("finished") && r.contains("green"), "{r}");
}

#[tokio::test]
async fn finish_on_local_answers_red_with_the_failing_job() {
    let a = setup().await;
    repository_with_workflow(&a);
    let (session, _) = group_with_run(&a, "finished", &[("CI/test", "failure", None)]).await;
    let r = finish(&a, &session, "").await;
    assert!(r.contains("CI is red"), "{r}");
    assert!(r.contains("CI/test") && r.contains("job_log job"), "{r}");
}

#[tokio::test]
async fn finish_on_local_refuses_checks_that_cannot_pass_here_in_words() {
    let a = setup().await;
    repository_with_workflow(&a);
    let (session, _) =
        group_with_run(&a, "finished", &[("CI/gpu", "skipped", Some("gpu-runner"))]).await;
    let r = finish(&a, &session, "").await;
    assert!(
        r.contains("runs-on gpu-runner") && r.contains("the point of contact decides"),
        "{r}"
    );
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
    let (goal, _) = ready_here(&a).await;
    let (status, body) = support::call(
        &a.base,
        "GoalService/StartGroup",
        json!({ "goalId": goal, "n": 1, "kind": "claude" }),
    )
    .await;
    assert_ne!(status, 200, "{body}");
    assert!(body.to_string().contains("create `main`"), "{body}");
    assert_eq!(group(&get_goal(&a, &goal).await, 1)["state"], "not_started");
}

/// `a.work` linked to project ANVIL, then a ready goal on a new issue there (filed on itsaplan as ANV-99 when
/// `itsaplan`): its id, slug and the issue's Anvil key.
async fn keyed(a: &Anvil, itsaplan: bool) -> (String, String, String) {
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
    if itsaplan {
        sqlx::query(
            "INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key) VALUES (?, 99, 'ANV-99')",
        )
        .bind(&issue)
        .execute(&a.pool().await)
        .await
        .unwrap();
    }
    let key = a.ok("IssueService/GetIssue", json!({ "id": issue })).await["issue"]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(key.starts_with("ANVIL-"), "{key}");
    let (goal, session) = start_setup(a, &issue).await;
    through_plan_with(a, &session, "DECISION_APPROVE", GROUPS).await;
    session_until(&a.base, &session, |s| s["state"] == "closed").await;
    let slug = get_goal(a, &goal).await["goal"]["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    (goal, slug, key)
}

/// Group 1 finished on Local: the goal's slug, its issue's key, and its Local PR's head and body.
async fn finished_keyed(a: &Anvil, itsaplan: bool) -> (String, String, String, String) {
    bare_repository(a);
    let (goal, slug, key) = keyed(a, itsaplan).await;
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
    let (slug, key, head, _) = finished_keyed(&a, false).await;
    assert_eq!(head, format!("{key}-{slug}-1"));
}

#[tokio::test]
async fn branch_key_follows_with_the_itsaplan_key() {
    let a = setup().await;
    let (slug, key, head, _) = finished_keyed(&a, true).await;
    // itsaplan links a key right after a `/`.
    assert_eq!(head, format!("{key}/ANV-99-{slug}-1"));
}

#[tokio::test]
async fn pr_key_names_the_anvil_key() {
    let a = setup().await;
    let (_, key, _, body) = finished_keyed(&a, false).await;
    assert!(body.contains(&format!("Anvil issue {key}")), "{body}");
}

#[tokio::test]
async fn pr_key_names_no_itsaplan_key() {
    let a = setup().await;
    let (_, key, _, body) = finished_keyed(&a, true).await;
    assert!(body.contains(&format!("Anvil issue {key}")), "{body}");
    assert!(!body.contains("ANV-99"), "{body}");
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
