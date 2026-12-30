//! Every bug fix names its cause: the record, the candidates git gives, the `bug_cause` tool, and the two places that
//! ask for it (finish_group, and an agent's close of a bug).

use crate::goals::{
    GROUPS, approve_planned, finish, git, group_one_done, on_forgejo, one_shot, plan_of,
    ready_here, repository, start_group, worktree,
};
use crate::local_goal_flow::{bare_repository, local_group_one, reader_merges};
use crate::support;

use anvil_core::local::cause::Cause;
use anvil_core::local::issue::Evidence;
use anvil_server::local::causes::{Causes, Fix, listed};
use anvil_server::local::issues::NewIssue;
use anvil_server::local::ledger::Actor;
use serde_json::{Value, json};
use support::goals::{Anvil, decide, issue, issue_of, setup, start, waiting};

/// A saved issue of `kind`, by the reader.
fn new_issue(cwd: &str, kind: &str) -> NewIssue {
    NewIssue {
        actor: Actor::Reader,
        session: String::new(),
        kind: String::new(),
        cwd: cwd.into(),
        r#type: kind.into(),
        title: format!("A {kind}"),
        body: "It breaks.".into(),
        goal: String::new(),
        replaces: String::new(),
    }
}

/// The last cause wins, each answer is an event with the one before it, and only a bug has one.
#[tokio::test]
async fn the_last_cause_wins_and_each_is_in_the_history() {
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = support::clock(1_795_000_000_000);
    let a = support::anvil(&dir.path().join("a.db"), now).await;
    let issues = &a.actors.issues;
    let cwd = dir.path().to_str().unwrap();
    let bug = issues.create(new_issue(cwd, "bug")).await.unwrap().id;
    let work = issues.create(new_issue(cwd, "work")).await.unwrap().id;
    let repo: String = sqlx::query_scalar("SELECT repo FROM issues WHERE id = ?")
        .bind(&bug)
        .fetch_one(&a.actors.pool)
        .await
        .unwrap();

    let open = issues
        .uncaused(vec![work.clone(), bug.clone()])
        .await
        .unwrap();
    assert_eq!(
        open.iter().map(|u| &u.id).collect::<Vec<_>>(),
        [&bug],
        "only a bug needs one"
    );
    assert!(issues.causes(&repo).await.unwrap().is_empty());

    let session = || Actor::Session("s1".into());
    let answers = [
        Cause::None("flaky".into()),
        Cause::Commit("abc123".into()),
        Cause::Pr("local:/r#5".into()),
    ];
    for cause in &answers {
        issues
            .set_cause(session(), &bug, cause.clone())
            .await
            .unwrap();
        let got = issues.causes(&repo).await.unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((&got[0].issue, &got[0].cause), (&bug, cause));
    }
    assert!(issues.uncaused(vec![bug.clone()]).await.unwrap().is_empty());
    assert!(issues.causes("/elsewhere").await.unwrap().is_empty());

    let events: Vec<(Value, Value)> = issues
        .get(&bug)
        .await
        .unwrap()
        .events
        .iter()
        .filter(|e| e.action == "cause")
        .map(|e| {
            assert_eq!((e.actor.as_str(), e.actor_ref.as_str()), ("session", "s1"));
            let json = |s: &str| serde_json::from_str(s).unwrap();
            (json(&e.from_json), json(&e.to_json))
        })
        .collect();
    let [none, commit, pr] = [
        json!({ "kind": "none", "text": "flaky" }),
        json!({ "kind": "commit", "text": "abc123" }),
        json!({ "kind": "pr", "text": "local:/r#5" }),
    ];
    assert_eq!(
        events,
        [
            (Value::Null, none.clone()),
            (none, commit.clone()),
            (commit, pr)
        ]
    );

    let refused = issues
        .set_cause(session(), &work, Cause::None("x".into()))
        .await;
    assert!(
        format!("{refused:?}").contains("Only a bug has a cause"),
        "{refused:?}"
    );
}

/// Local PR `n` of the repository at `repo` as merged by squash commit `sha` ('' for one still open): its url.
async fn local_pr(pool: &sqlx::SqlitePool, repo: &str, n: i64, sha: &str) -> String {
    sqlx::query(
        "INSERT INTO local_prs (repo_path, number, head, base, title, state, merged_sha, created_ms, updated_ms) \
         VALUES (?, ?, 'b', 'main', 'T', ?, ?, 0, 0)",
    )
    .bind(repo)
    .bind(n)
    .bind(if sha.is_empty() { "open" } else { "merged" })
    .bind(sha)
    .execute(pool)
    .await
    .unwrap();
    format!("local:{repo}#{n}")
}

/// A repository whose `origin` is `o/r` on the mock Forgejo Anvil is signed in to, with nothing fetched from it.
struct Repo {
    a: support::Anvil,
    base: String,
    dir: tempfile::TempDir,
}

impl Repo {
    async fn new() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let (base, _forge) = support::start().await;
        let (now, _) = support::clock(1_795_000_000_000);
        let a = support::anvil(&dir.path().join("a.db"), now).await;
        a.sign_in(&base).await;
        let r = Repo { a, base, dir };
        std::fs::create_dir_all(r.path()).unwrap();
        r.git(&["init", "-q", "-b", "main"]);
        r.git(&["config", "user.email", "me@example.com"]);
        r.git(&["config", "user.name", "Me"]);
        r.git(&["remote", "add", "origin", &format!("{}/o/r.git", r.base)]);
        r
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("repo")
    }

    fn cwd(&self) -> String {
        let p = std::fs::canonicalize(self.path()).unwrap();
        p.to_str().unwrap().to_owned()
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.path(), args)
    }

    /// Commits `files` as they are now: the commit.
    fn commit(&self, message: &str, files: &[(&str, &str)]) -> String {
        for (path, text) in files {
            let path = self.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    async fn local_pr(&self, n: i64, sha: &str) -> String {
        local_pr(&self.a.actors.pool, &self.cwd(), n, sha).await
    }

    fn causes(&self) -> Causes {
        Causes::new(
            self.a.actors.forges.clone(),
            self.a.actors.local_prs.clone(),
        )
    }
}

/// The candidates are the merged changes that last touched the lines a fix changes: a Local PR by its squash commit, a
/// forge's by its subject, a commit with neither as itself; the lines beside what the fix only adds; the most lines
/// first. Not tests, docs, the fix's own earlier commits, nor what a merge of main brought into the group.
#[tokio::test]
async fn the_candidates_are_the_changes_that_last_touched_the_fixed_lines() {
    let r = Repo::new().await;
    let lines = |v: &[&str]| v.iter().map(|l| format!("{l}\n")).collect::<String>();
    let straight = r.commit(
        "Start a",
        &[(
            "src/a.rs",
            &lines(&["1", "2", "3", "4", "5", "6", "7", "8"]),
        )],
    );
    let squash = r.commit(
        "Read three lines",
        &[(
            "src/a.rs",
            &lines(&["1", "2 local", "3 local", "4 local", "5", "6", "7", "8"]),
        )],
    );
    let local = r.local_pr(1, &squash).await;
    r.commit(
        "Write b (#7)",
        &[("src/b.rs", &lines(&["b1", "b2", "b3", "b4"]))],
    );
    let forge = format!("{}/o/r/pulls/7", r.base);
    r.commit(
        "Test and tell (#8)",
        &[("tests/a.rs", "t\n"), ("docs/a.md", "d\n")],
    );

    r.git(&["switch", "-q", "-c", "fix"]);
    let base = r.git(&["rev-parse", "HEAD"]);
    r.commit(
        "Fix it",
        &[
            // Three lines changed, one removed, and one only added between b2 and b3.
            (
                "src/a.rs",
                &lines(&["1", "2 x", "3 x", "4 x", "5", "6", "7"]),
            ),
            ("src/b.rs", &lines(&["b1", "b2", "new", "b3", "b4"])),
            ("tests/a.rs", "t fixed\n"),
            ("docs/a.md", "d fixed\n"),
            ("src/new.rs", "n\n"),
        ],
    );
    // Main moves on and is merged into the fix; then the fix changes its own line again.
    r.git(&["switch", "-q", "main"]);
    r.commit(
        "Rewrite b4 (#9)",
        &[("src/b.rs", &lines(&["b1", "b2", "b3", "b4 main"]))],
    );
    r.git(&["switch", "-q", "fix"]);
    r.git(&["merge", "-q", "--no-edit", "main"]);
    r.commit(
        "Fix it again",
        &[(
            "src/a.rs",
            &lines(&["1", "2 y", "3 x", "4 x", "5", "6", "7"]),
        )],
    );

    let got = r
        .causes()
        .candidates(&r.cwd(), &Fix::Since(base.clone()))
        .await
        .unwrap();
    let brief: Vec<_> = got
        .iter()
        .map(|c| (c.cause.clone(), c.title.as_str(), c.lines))
        .collect();
    assert_eq!(
        brief,
        [
            (Cause::Pr(local.clone()), "Read three lines", 3),
            (Cause::Pr(forge), "Write b (#7)", 2),
            (Cause::Commit(straight), "Start a", 1),
        ]
    );
    assert!(got.iter().all(|c| c.date.len() == 10), "{got:?}");
    assert!(listed(&got).contains(&local), "{}", listed(&got));

    // One commit named outright, already on main: what it changed, before it.
    let one = r.commit("Unused", &[("src/c.rs", "c\n")]);
    r.git(&["switch", "-q", "main"]);
    let pushed = r.commit(
        "Fix two",
        &[(
            "src/a.rs",
            &lines(&["1", "2 pushed", "3 local", "4 local", "5", "6", "7", "8"]),
        )],
    );
    let of = async |sha: &str| {
        let fix = Fix::Commit(sha.to_owned());
        r.causes().candidates(&r.cwd(), &fix).await.unwrap()
    };
    let got = of(&pushed).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((&got[0].cause, got[0].lines), (&Cause::Pr(local), 1));
    // Only a new file: nothing to blame, and the words say so.
    let none = of(&one).await;
    assert!(none.is_empty() && listed(&none).contains("no candidate"));
}

/// `name` called from `session`.
async fn tool(a: &Anvil, session: &str, name: &str, args: Value) -> String {
    a.tool(session, name, args).await.unwrap()
}

/// `a.work` as git and the Local PRs name it.
fn main_folder(a: &Anvil) -> String {
    git(a.work.path(), &["rev-parse", "--show-toplevel"])
}

/// Commits `text` in `file` straight to main in `a.work`: the commit.
fn on_main(a: &Anvil, message: &str, file: &str, text: &str) -> String {
    let work = a.work.path();
    std::fs::write(work.join(file), text).unwrap();
    git(work, &["add", file]);
    git(work, &["commit", "-q", "-m", message]);
    git(work, &["rev-parse", "HEAD"])
}

/// What bug `id`'s cause is, by kind and text, as its history last says.
async fn cause_of(a: &Anvil, id: &str) -> (String, String) {
    let got = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
    let last = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|e| e["action"] == "cause");
    let j: Value = last.map_or(Value::Null, |e| {
        serde_json::from_str(e["toJson"].as_str().unwrap()).unwrap()
    });
    let text = |k: &str| j[k].as_str().unwrap_or_default().to_owned();
    (text("kind"), text("text"))
}

/// Pull request `n` on the mock Forgejo's `rh/anvil`, merged into `into` or still open: its url.
fn forge_pr(shared: &support::Shared, n: u64, into: Option<&str>) -> String {
    let mut pr = support::pr(
        "http://forge.test",
        "rh/anvil",
        n,
        "me",
        "2026-11-02T09:00:00Z",
        "head",
    );
    if let Some(into) = into {
        pr["merged"] = json!(true);
        pr["state"] = json!("closed");
        pr["base"]["ref"] = json!(into);
    }
    shared.lock().unwrap().prs.push(pr);
    format!("http://forge.test/rh/anvil/pulls/{n}")
}

/// The answer is one merged pull request, one commit on main, or none with a reason, listed as a candidate or not;
/// anything else is refused and records nothing. A squash commit is its pull request.
#[tokio::test]
async fn a_cause_is_a_pull_request_a_commit_or_none_with_a_reason() {
    let a = setup().await;
    repository(&a);
    let shared = on_forgejo(&a).await;
    let bug = issue_of(&a, "bug").await;
    let work = issue(&a, true).await;
    let session = start(&a, a.work.path(), "repo").await;
    let name = async |mut args: Value| {
        args["id"] = json!(bug);
        tool(&a, &session, "bug_cause", args).await
    };

    let squash = on_main(&a, "Add x", "x.rs", "x\n");
    let straight = on_main(&a, "Add y", "y.rs", "y\n");
    let fix = on_main(&a, "Fix x", "x.rs", "x fixed\n");
    git(a.work.path(), &["switch", "-q", "-c", "aside"]);
    let aside = on_main(&a, "Aside", "z.rs", "z\n");
    git(a.work.path(), &["switch", "-q", "main"]);
    let (pool, folder) = (a.pool().await, main_folder(&a));
    let local = local_pr(&pool, &folder, 1, &squash).await;
    let open = local_pr(&pool, &folder, 2, "").await;
    let stray = local_pr(&pool, &folder, 3, &aside).await;
    let forge = forge_pr(&shared, 20, Some("main"));
    let forge_open = forge_pr(&shared, 21, None);
    let stacked = forge_pr(&shared, 22, Some("another-branch"));

    for (args, why) in [
        (json!({ "none": "" }), "needs its reason"),
        (json!({ "none": true }), "needs its reason"),
        (json!({ "pr": 1, "commit": straight }), "Name one cause"),
        (json!({ "pr": 1, "none": "flaky" }), "Name one cause"),
        (json!({ "pr": 2 }), "has not merged into main"),
        (json!({ "pr": open }), "has not merged into main"),
        (json!({ "pr": stray }), "has not merged into main"),
        (json!({ "pr": 21 }), "has not merged into main"),
        (json!({ "pr": forge_open }), "has not merged into main"),
        (json!({ "pr": stacked }), "has not merged into main"),
        (json!({ "pr": 99 }), "no pull request #99"),
        (
            json!({ "pr": format!("local:{folder}#99") }),
            "not a pull request of this repository",
        ),
        (
            json!({ "pr": "local:/elsewhere#1" }),
            "not a pull request of this repository",
        ),
        (
            json!({ "pr": "http://forge.test/o/other/pulls/20" }),
            "not a pull request of this repository",
        ),
        (json!({ "pr": "nonsense" }), "not a pull request"),
        (json!({ "commit": aside }), "is not on main"),
        (json!({ "commit": "0123456789" }), "no commit"),
        (json!({}), "Name the cause"),
    ] {
        let r = name(args.clone()).await;
        assert!(r.contains(why), "{args}: {r}");
    }
    assert_eq!(cause_of(&a, &bug).await, (String::new(), String::new()));
    let r = tool(
        &a,
        &session,
        "bug_cause",
        json!({ "id": work, "none": "x" }),
    )
    .await;
    assert!(r.contains("Only a bug has a cause"), "{r}");
    let drafts = start(&a, a.work.path(), "issue").await;
    let r = tool(&a, &drafts, "bug_cause", json!({ "id": bug, "none": "x" })).await;
    assert!(r.contains("works only in"), "{r}");

    // The fix's one candidate; the answers below are not on that list, and count all the same.
    let r = name(json!({ "fix": fix })).await;
    assert!(r.contains(&local) && !r.contains(&straight), "{r}");
    assert_eq!(cause_of(&a, &bug).await.0, "", "a list records nothing");
    let short = &straight[..10];
    for (args, kind, text) in [
        (json!({ "commit": short }), "commit", &straight),
        (json!({ "pr": 20 }), "pr", &forge),
        (json!({ "pr": forge }), "pr", &forge),
        (json!({ "pr": 1 }), "pr", &local),
        (json!({ "commit": squash }), "pr", &local),
        (json!({ "pr": local }), "pr", &local),
        (
            json!({ "none": "It never worked." }),
            "none",
            &"It never worked.".to_owned(),
        ),
    ] {
        let r = name(args.clone()).await;
        assert!(r.starts_with("recorded"), "{args}: {r}");
        assert_eq!(cause_of(&a, &bug).await, (kind.to_owned(), text.clone()));
    }
}

/// A Local and a forge pull request of one number: the number alone is refused, naming both urls, and each url works.
#[tokio::test]
async fn a_number_that_two_pull_requests_share_is_refused() {
    let a = setup().await;
    repository(&a);
    let shared = on_forgejo(&a).await;
    let bug = issue_of(&a, "bug").await;
    let session = start(&a, a.work.path(), "repo").await;
    let squash = on_main(&a, "Add x", "x.rs", "x\n");
    let local = local_pr(&a.pool().await, &main_folder(&a), 5, &squash).await;
    let forge = forge_pr(&shared, 5, Some("main"));

    let r = tool(&a, &session, "bug_cause", json!({ "id": bug, "pr": 5 })).await;
    assert!(r.contains(&local) && r.contains(&forge), "{r}");
    assert_eq!(cause_of(&a, &bug).await.0, "");
    for url in [local, forge] {
        let r = tool(&a, &session, "bug_cause", json!({ "id": bug, "pr": url })).await;
        assert!(r.starts_with("recorded"), "{r}");
        assert_eq!(cause_of(&a, &bug).await, ("pr".to_owned(), url));
    }
}

/// finish_group refuses, before its tests and review, while a bug the group fixes has no cause: the goal's own, a lane
/// issue of the group, and at the goal's last group a covered one. The refusal names each and lists the candidates.
#[tokio::test]
async fn a_bugs_fix_does_not_finish_until_its_cause_is_named() {
    let a = setup().await;
    bare_repository(&a);
    let squash = on_main(&a, "Write a", "a.txt", "wrong\n");
    let local = local_pr(&a.pool().await, &main_folder(&a), 41, &squash).await;
    let (goal, _) = ready_here(&a, GROUPS).await;
    let own = crate::local_goal_flow::issue_of(&a, &goal).await;
    a.ok(
        "IssueService/SetIssueType",
        json!({ "id": own, "type": "bug" }),
    )
    .await;
    let (covered, lane) = (issue_of(&a, "bug").await, issue_of(&a, "bug").await);
    let work = issue(&a, true).await;
    let pool = a.pool().await;
    for id in [&covered, &work] {
        sqlx::query("INSERT INTO goal_covers (goal_id, issue_id) VALUES (?, ?)")
            .bind(&goal)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO goal_group_issues (goal_id, group_n, issue_id) VALUES (?, 1, ?)")
        .bind(&goal)
        .bind(&lane)
        .execute(&pool)
        .await
        .unwrap();
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "right\n").await;

    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("refused") && r.contains("bug_cause"), "{r}");
    assert!(r.contains(&own) && r.contains(&lane), "{r}");
    assert!(!r.contains(&covered) && !r.contains(&work), "{r}");
    assert!(r.contains(&local) && r.contains("Write a"), "{r}");
    assert_eq!(a.reviews(), "", "no review before the cause");

    // The same list from the tool; two bugs wait, so the answer names which.
    let r = tool(&a, &session, "bug_cause", json!({})).await;
    assert!(r.contains(&local), "{r}");
    let r = tool(&a, &session, "bug_cause", json!({ "pr": 41 })).await;
    assert!(r.contains("Name the bug"), "{r}");
    let r = tool(&a, &session, "bug_cause", json!({ "id": own, "pr": 41 })).await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = finish(&a, &session, "").await;
    assert!(
        r.starts_with("refused") && !r.contains(&own) && r.contains(&lane),
        "{r}"
    );
    // One is left: the session's own.
    let r = tool(&a, &session, "bug_cause", json!({ "none": "flaky" })).await;
    assert!(r.starts_with("recorded") && r.contains(&lane), "{r}");
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");

    // The goal's last group answers for what the goal covers; its Work issue has no cause to name.
    approve_planned(&a, &goal, 2).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = tool(&a, &session, "complete_step", json!({ "id": "2.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("refused") && r.contains(&covered), "{r}");
    assert!(!r.contains(&own) && !r.contains(&work), "{r}");
    assert!(r.contains("no candidate"), "only a new file: {r}");
    let r = tool(
        &a,
        &session,
        "bug_cause",
        json!({ "none": "It never worked." }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = finish(&a, &session, "").await;
    assert!(r.contains("group 2 is closed"), "{r}");
}

/// An agent's close of a bug waits for its cause; the reader's close, a merge's, and a close of anything else don't.
#[tokio::test]
async fn an_agent_closes_a_bug_only_with_its_cause_and_the_reader_without() {
    let a = setup().await;
    bare_repository(&a);
    let session = start(&a, a.work.path(), "repo").await;
    let state = async |id: &str| {
        let got = a.ok("IssueService/GetIssue", json!({ "id": id })).await;
        got["issue"]["state"].as_str().unwrap().to_owned()
    };
    let close = async |id: &str| {
        let args = json!({ "id": id, "state": "closed", "evidence": "Fixed on main." });
        tool(&a, &session, "issue_set_state", args).await
    };
    let bug = issue_of(&a, "bug").await;
    let r = close(&bug).await;
    assert!(r.contains("bug_cause"), "{r}");
    assert_eq!(state(&bug).await, "open");
    let r = tool(
        &a,
        &session,
        "issue_set_state",
        json!({ "id": bug, "state": "parked", "reason": "Later." }),
    )
    .await;
    assert!(r.starts_with("parked"), "only a close asks: {r}");
    let r = tool(
        &a,
        &session,
        "issue_set_state",
        json!({ "id": bug, "state": "open" }),
    )
    .await;
    assert!(r.starts_with("open"), "{r}");
    let r = tool(
        &a,
        &session,
        "bug_cause",
        json!({ "id": bug, "none": "It never worked." }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = close(&bug).await;
    assert!(r.starts_with("closed"), "{r}");

    // An ordinary session may fix a bug on main too: it is asked, and can answer.
    let other = issue_of(&a, "bug").await;
    let ordinary = start(&a, a.work.path(), "").await;
    let args = json!({ "id": other, "state": "closed", "evidence": "Fixed on main." });
    let r = tool(&a, &ordinary, "issue_set_state", args.clone()).await;
    assert!(r.contains("bug_cause"), "{r}");
    let r = tool(
        &a,
        &ordinary,
        "bug_cause",
        json!({ "id": other, "none": "flaky" }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    let r = tool(&a, &ordinary, "issue_set_state", args).await;
    assert!(r.starts_with("closed"), "{r}");

    // A session that fixes no bugs has no bug_cause: the refusal says what it can do instead, and it can.
    let found = issue_of(&a, "bug").await;
    let drafts = start(&a, a.work.path(), "issue").await;
    let args = json!({ "id": found, "state": "closed", "evidence": "Fixed on main." });
    let r = tool(&a, &drafts, "issue_set_state", args).await;
    assert!(
        r.contains("without that tool") && r.contains("issue_comment"),
        "{r}"
    );
    let args = json!({ "id": found, "body": "Fixed on main." });
    let r = tool(&a, &drafts, "issue_comment", args).await;
    assert_eq!(r, "commented.");
    assert_eq!(state(&found).await, "open");

    let work = issue(&a, true).await;
    let r = close(&work).await;
    assert!(r.starts_with("closed"), "{r}");

    let readers = issue_of(&a, "bug").await;
    a.ok(
        "IssueService/SetIssueState",
        json!({ "id": readers, "state": "closed", "evidenceKind": "note", "evidence": "Seen fixed." }),
    )
    .await;
    assert_eq!(state(&readers).await, "closed");

    let merged = issue_of(&a, "bug").await;
    let squash = on_main(&a, "Fix it", "x.rs", "x\n");
    let url = local_pr(&a.pool().await, &main_folder(&a), 9, &squash).await;
    let r = tool(
        &a,
        &session,
        "issue_link_pr",
        json!({ "id": merged, "url": url }),
    )
    .await;
    assert!(!r.contains("No Local PR"), "{r}");
    a.notify.check().await.unwrap();
    assert_eq!(state(&merged).await, "closed", "{r}");
}

/// The ticket Anvil files once main's rerun failed too is a bug like any other: the point of contact closes it only
/// with a cause, and "flaky" blames nobody. A run that passed on its rerun files nothing and names nothing.
#[tokio::test]
async fn a_red_mains_ticket_names_its_cause_and_a_flaky_one_blames_nobody() {
    let q = crate::base_ci::queue_setup().await;
    let issues = &q.a.actors.issues;
    let repo = git(&q.repo, &["rev-parse", "--show-toplevel"]);
    q.main_run("failure", 1);
    q.check().await;
    assert_eq!(q.reruns(), 1);
    q.main_run("success", 2);
    q.check().await;
    assert!(q.fixes().await.is_empty(), "passed on its rerun: no ticket");
    assert!(issues.causes(&repo).await.unwrap().is_empty());

    q.no_reruns();
    q.main_at("mq2", 9, "failure", 1);
    q.check().await;
    let fixes = q.fixes().await;
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    let contact = || Actor::Session("contact".into());
    let close = async || {
        let why = Some(Evidence::Note("Passed since.".into()));
        issues
            .set_state(contact(), &fixes[0], "closed", "", why)
            .await
    };
    let refused = format!("{:?}", close().await.unwrap_err());
    assert!(refused.contains("bug_cause"), "{refused}");
    let flaky = Cause::None("flaky".into());
    issues
        .set_cause(contact(), &fixes[0], flaky.clone())
        .await
        .unwrap();
    assert_eq!(close().await.unwrap().state, "closed");
    let all = issues.causes(&repo).await.unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!((&all[0].issue, &all[0].cause), (&fixes[0], &flaky));
}

/// With no forge at all: a bug's one-shot is refused, gets the Local PR that merged before it as a candidate, names it
/// and finishes.
#[tokio::test]
async fn a_local_pull_request_can_be_the_cause() {
    let a = setup().await;
    bare_repository(&a);
    let (_, _, url) = local_group_one(&a).await;
    reader_merges(&a, &url).await;

    let bug = issue_of(&a, "bug").await;
    let (goal, session) = one_shot(&a, &bug, false).await;
    support::goals::session_until(&a.base, &session, |s| s["purpose"] == "work").await;
    let plan = plan_of("- [ ] Fix a.txt — verify: `grep -q fixed a.txt`");
    let call = a.tool(&session, "propose_steps", json!({ "markdown": plan }));
    waiting(&a, &session, "draft").await;
    decide(&a, &session, "DECISION_APPROVE", "", Value::Null).await;
    let r = call.await.unwrap();
    assert!(r.starts_with("approved"), "{r}");
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "fixed\n").unwrap();
    git(&wt, &["commit", "-q", "-am", "Fix a"]);
    let r = tool(&a, &session, "complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");

    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("refused") && r.contains(&url), "{r}");
    let r = tool(&a, &session, "bug_cause", json!({ "pr": url })).await;
    assert!(r.starts_with("recorded") && r.contains(&bug), "{r}");
    assert_eq!(cause_of(&a, &bug).await, ("pr".to_owned(), url));
    let r = finish(&a, &session, "").await;
    assert!(r.starts_with("finished"), "{r}");
    assert_eq!(git(a.work.path(), &["remote"]), "", "no forge involved");
}
