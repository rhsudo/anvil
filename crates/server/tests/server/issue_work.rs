//! An issue worked by hand (goal "AI off", group 1): Start work makes a branch, a worktree and a shell; a Local PR from
//! that branch links itself to the issue; a linked PR's merge closes the issue and takes it off the work queue. No
//! Forgejo sign-in and no model.

use serde_json::{Value, json};

use crate::local_prs::{Setup, git, setup};
use crate::support::call;
use crate::terminals::{list_until, may_open_pty};

/// A saved bug about the setup's repository: its id.
async fn issue(s: &Setup, title: &str) -> String {
    let (status, r) = call(
        &s.base,
        "IssueService/CreateIssue",
        json!({ "cwd": s.path(), "type": "bug", "title": title, "body": "By hand." }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    r["issue"]["id"].as_str().unwrap().to_owned()
}

async fn start_work(s: &Setup, id: &str) -> (u16, Value) {
    call(&s.base, "IssueService/StartWork", json!({ "id": id })).await
}

async fn get_issue(s: &Setup, id: &str) -> Value {
    let (status, r) = call(&s.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    r
}

#[tokio::test]
async fn start_work_makes_a_branch_a_worktree_and_a_shell() {
    if !may_open_pty() {
        return;
    }
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let s = setup().await;
    let id = issue(&s, "Fix the slow queue").await;
    let (status, r) = start_work(&s, &id).await;
    assert_eq!(status, 200, "{r}");
    let branch = r["branch"].as_str().unwrap().to_owned();
    let worktree = r["worktree"].as_str().unwrap().to_owned();
    assert_eq!(branch, format!("issue-{}-fix-the-slow-queue", &id[..8]));
    assert!(
        worktree.ends_with(&format!("worktrees/issues/{id}/repo")),
        "{worktree}"
    );
    assert_eq!(r["issue"]["state"], "in_progress", "{r}");
    // The branch, the worktree on it, and a running shell there.
    git(
        &s.repo,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    );
    let worktrees = git(&s.repo, &["worktree", "list", "--porcelain"]);
    assert!(worktrees.contains(&worktree), "{worktrees}");
    assert_eq!(
        git(
            std::path::Path::new(&worktree),
            &["branch", "--show-current"]
        ),
        branch
    );
    let session = r["sessionId"].as_str().unwrap().to_owned();
    let (wt, sid) = (worktree.clone(), session.clone());
    list_until(&s.base, move |l| {
        l.iter().any(|t| {
            t["id"] == sid.as_str()
                && t["kind"] == "shell"
                && t["cwd"] == wt.as_str()
                && t["running"] == true
        })
    })
    .await;
    assert_eq!(get_issue(&s, &id).await["issue"]["state"], "in_progress");

    // Again: the same branch and worktree, a new shell.
    let (status, again) = start_work(&s, &id).await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(
        (&again["branch"], &again["worktree"]),
        (&r["branch"], &r["worktree"])
    );
    assert_ne!(again["sessionId"], r["sessionId"]);

    // A closed issue is refused.
    let (status, c) = call(
        &s.base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "closed", "evidenceKind": "note", "evidence": "Done by hand." }),
    )
    .await;
    assert_eq!(status, 200, "{c}");
    let (status, refused) = start_work(&s, &id).await;
    assert_ne!(status, 200, "{refused}");

    // A branch that exists unrecorded is refused, naming it.
    let other = issue(&s, "Taken name").await;
    let taken = format!("issue-{}-taken-name", &other[..8]);
    git(&s.repo, &["branch", &taken]);
    let (status, refused) = start_work(&s, &other).await;
    assert_ne!(status, 200, "{refused}");
    assert!(refused.to_string().contains(&taken), "{refused}");

    // A start that made the worktree but never recorded it: the next one takes up that worktree, not refused.
    let left = issue(&s, "Left behind").await;
    let branch = format!("issue-{}-left-behind", &left[..8]);
    let path = s
        .dir
        .path()
        .join("worktrees/issues")
        .join(&left)
        .join("repo");
    git(
        &s.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &branch,
            path.to_str().unwrap(),
            "main",
        ],
    );
    let (status, r) = start_work(&s, &left).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(
        (r["branch"].as_str(), r["issue"]["state"].as_str()),
        (Some(branch.as_str()), Some("in_progress"))
    );
    assert_eq!(r["worktree"].as_str(), path.to_str());
}

/// The repository's main checkout as git names it (the key a Local PR's link carries is made from it).
fn main_checkout(s: &Setup) -> String {
    git(&s.repo, &["rev-parse", "--show-toplevel"])
}

#[tokio::test]
async fn local_pr_link_by_url_links_a_local_pr() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    let id = issue(&s, "Link a Local PR").await;
    let main = main_checkout(&s);
    let url = format!("local:{main}#1");
    let (status, r) = call(
        &s.base,
        "IssueService/LinkIssuePr",
        json!({ "id": id, "url": url }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let links = get_issue(&s, &id).await["links"].clone();
    assert_eq!(links.as_array().map(Vec::len), Some(1), "{links}");
    assert_eq!(
        links[0]["repo"],
        anvil_server::forge::local::repo_key(&main).as_str()
    );
    assert_eq!(
        (&links[0]["number"], &links[0]["url"]),
        (&json!("1"), &json!(url))
    );
}

#[tokio::test]
async fn local_pr_link_by_url_refuses_a_missing_local_pr() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    let id = issue(&s, "Link a missing PR").await;
    let url = format!("local:{}#9", main_checkout(&s));
    let (status, r) = call(
        &s.base,
        "IssueService/LinkIssuePr",
        json!({ "id": id, "url": url }),
    )
    .await;
    assert_ne!(status, 200, "{r}");
    let links = get_issue(&s, &id).await["links"].clone();
    assert!(links.as_array().is_none_or(Vec::is_empty), "{links}");
}

#[tokio::test]
async fn local_pr_link_list_lists_open_local_prs() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    // A merged PR isn't listed.
    git(&s.repo, &["checkout", "-qb", "other"]);
    std::fs::write(s.repo.join("c.txt"), "c\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "other work"]);
    git(&s.repo, &["checkout", "-q", "main"]);
    s.create("other", "main").await.unwrap();
    s.approve(2).await;
    s.merge(2).await.unwrap();
    let (status, r) = call(
        &s.base,
        "LocalService/ListLocalPrs",
        json!({ "path": s.path() }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let main = main_checkout(&s);
    assert_eq!(
        r["prs"],
        json!([{ "number": 1, "title": "Feature", "head": "feature", "url": format!("local:{main}#1") }])
    );
}

#[tokio::test]
async fn local_pr_link_from_a_start_work_branch() {
    if !may_open_pty() {
        return;
    }
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let s = setup().await;
    let id = issue(&s, "Worked by hand").await;
    let (status, r) = start_work(&s, &id).await;
    assert_eq!(status, 200, "{r}");
    let (branch, worktree) = (
        r["branch"].as_str().unwrap(),
        r["worktree"].as_str().unwrap(),
    );
    let wt = std::path::Path::new(worktree);
    std::fs::write(wt.join("c.txt"), "c\n").unwrap();
    git(wt, &["add", "."]);
    git(wt, &["commit", "-qm", "by hand"]);
    let open = |head: &str| {
        call(
            &s.base,
            "LocalService/CreateLocalPr",
            json!({ "path": s.path(), "head": head, "base": "main", "title": "By hand", "body": "" }),
        )
    };
    let (status, pr) = open(branch).await;
    assert_eq!(status, 200, "{pr}");
    let links = get_issue(&s, &id).await["links"].clone();
    let main = main_checkout(&s);
    assert_eq!(links.as_array().map(Vec::len), Some(1), "{links}");
    assert_eq!(links[0]["url"], format!("local:{main}#{}", pr["number"]));

    // A PR from any other branch links nothing.
    let (status, other) = open("feature").await;
    assert_eq!(status, 200, "{other}");
    let links = get_issue(&s, &id).await["links"].clone();
    assert_eq!(links.as_array().map(Vec::len), Some(1), "{links}");
}

/// Whether issue `id` is on the work queue, as the live list shows it.
fn on_queue(list: &Value, id: &str) -> bool {
    list["repositories"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|r| {
            r["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|i| i["issueId"] == id)
        })
}

/// Waits for the live queue to have issue `id` on it (`want`) or not.
async fn queue_until(s: &Setup, id: &str, want: bool) {
    let mut rx = crate::support::stream(&s.base, "WorkService/WatchWork", json!({})).await;
    let mut last = Value::Null;
    let wait = async {
        while let Some(v) = rx.recv().await {
            if on_queue(&v, id) == want {
                return;
            }
            last = v;
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
        .await
        .is_err()
    {
        panic!(
            "issue {id} never {} the queue: {last}",
            if want { "joined" } else { "left" }
        );
    }
}

/// Marks issue `id` ready and queues it.
async fn queue(s: &Setup, id: &str) {
    let (status, r) = call(
        &s.base,
        "IssueService/SetIssueReady",
        json!({ "id": id, "ready": true }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (status, r) = call(
        &s.base,
        "WorkService/AddWork",
        json!({ "issueId": id, "oneShot": true }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    queue_until(s, id, true).await;
}

async fn state_of(s: &Setup, id: &str) -> Value {
    get_issue(s, id).await["issue"]["state"].clone()
}

#[tokio::test]
async fn done_on_merge_of_a_local_pr() {
    let s = setup().await;
    let id = issue(&s, "Merge closes it").await;
    queue(&s, &id).await;
    s.create("feature", "main").await.unwrap();
    let url = format!("local:{}#1", main_checkout(&s));
    let (status, r) = call(
        &s.base,
        "IssueService/LinkIssuePr",
        json!({ "id": id, "url": url }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(state_of(&s, &id).await, "open");

    s.approve(1).await;
    s.merge(1).await.unwrap();
    // No page opened: the merge itself closed it.
    let got = get_issue(&s, &id).await;
    assert_eq!(got["issue"]["state"], "closed", "{got}");
    assert_eq!(
        (
            &got["evidence"][0]["kind"],
            &got["evidence"][0]["reference"]
        ),
        (&json!("pr"), &json!(url))
    );
    let by_anvil = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["action"] == "state" && e["actor"] == "system" && e["actorRef"] == "anvil");
    assert!(by_anvil, "{got}");
    queue_until(&s, &id, false).await;
}

#[tokio::test]
async fn lost_merge_at_start_closes_its_linked_issue() {
    let mut s = setup().await;
    let id = issue(&s, "Closes after the restart").await;
    s.lose_merge().await;
    let url = format!("local:{}#1", main_checkout(&s));
    let link = json!({ "id": id, "url": url });
    let (status, r) = call(&s.base, "IssueService/LinkIssuePr", link).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(state_of(&s, &id).await, "open");
    s.restart().await;
    // The PR watcher's first look closes it.
    let closed = async {
        while state_of(&s, &id).await != "closed" {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), closed)
        .await
        .expect("the issue closes");
}

#[tokio::test]
async fn done_on_merge_of_a_forge_pr() {
    let s = setup().await;
    let (forge, shared) = crate::support::start().await;
    for (method, body) in [
        (
            "SettingsService/UpdateSettings",
            json!({ "settings": { "forgejoBaseUrl": forge } }),
        ),
        (
            "AuthService/SetToken",
            json!({ "token": crate::support::TOKEN }),
        ),
    ] {
        let (status, r) = call(&s.base, method, body).await;
        assert_eq!(status, 200, "{r}");
    }
    let id = issue(&s, "Forge merge closes it").await;
    queue(&s, &id).await;
    shared.lock().unwrap().prs.push(crate::support::pr(
        &forge,
        "rh/anvil",
        3,
        "rh",
        "2026-12-07T10:00:00Z",
        "h3",
    ));
    let url = format!("{forge}/rh/anvil/pulls/3");
    let (status, r) = call(
        &s.base,
        "IssueService/LinkIssuePr",
        json!({ "id": id, "url": url }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    s.actors.notify.check().await.unwrap();
    assert_eq!(state_of(&s, &id).await, "open", "unmerged");

    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    s.actors.notify.check().await.unwrap();
    let got = get_issue(&s, &id).await;
    assert_eq!(got["issue"]["state"], "closed", "{got}");
    assert_eq!(got["evidence"][0]["reference"], url.as_str());
    queue_until(&s, &id, false).await;
}

#[tokio::test]
async fn done_on_merge_by_hand_close() {
    let s = setup().await;
    let id = issue(&s, "Closed by hand").await;
    queue(&s, &id).await;
    let (status, r) = call(
        &s.base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "closed", "evidenceKind": "note", "evidence": "Done by hand." }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    queue_until(&s, &id, false).await;
}
