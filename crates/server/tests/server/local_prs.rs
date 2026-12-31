//! Local PRs (issue ea8ea532, "The Local forge"): a head and a base branch recorded in Anvil's database, on real
//! temporary Git repositories, with no Forgejo sign-in.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anvil_core::local::pr::LocalPrState;
use anvil_core::pr::review_write::ReviewEvent;
use anvil_server::local::prs::{
    AddReview, Create, Edit, Get, List, LocalPr, LocalPrs, Reviews, SetState,
};
use anvil_server::otp::Handle;
use serde_json::json;

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "init.defaultBranch=main"])
        .args(args)
        .env_remove("GIT_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A repository with `main` (a.txt) and `feature` (a commit changing a.txt and adding b.txt), on `main`. Its commit
/// identity is repo-local, as a merge's `commit-tree` needs it.
pub fn repo(dir: &Path) -> PathBuf {
    let r = dir.join("repo");
    std::fs::create_dir(&r).unwrap();
    git(&r, &["init", "-q"]);
    git(&r, &["config", "user.name", "T"]);
    git(&r, &["config", "user.email", "t@example.com"]);
    std::fs::write(r.join("a.txt"), "a1\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "base"]);
    git(&r, &["checkout", "-qb", "feature"]);
    std::fs::write(r.join("a.txt"), "a2\n").unwrap();
    std::fs::write(r.join("b.txt"), "b1\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "feature work"]);
    git(&r, &["checkout", "-q", "main"]);
    r
}

pub struct Setup {
    pub dir: tempfile::TempDir,
    pub repo: PathBuf,
    pub actors: anvil_server::Actors,
    /// Anvil's API on these actors.
    pub base: String,
}

impl Setup {
    pub fn path(&self) -> String {
        self.repo.display().to_string()
    }
    pub fn prs(&self) -> &Handle<LocalPrs> {
        &self.actors.local_prs
    }
    pub async fn create(&self, head: &str, base: &str) -> Result<LocalPr, String> {
        self.prs()
            .send(Create {
                repo: self.path(),
                head: head.into(),
                base: base.into(),
                title: "Feature".into(),
                body: "Why it changes.".into(),
            })
            .await
            .unwrap()
            .map_err(|e| format!("{e:?}"))
    }
    pub async fn get(&self, number: u64) -> LocalPr {
        self.prs()
            .send(Get {
                repo: self.path(),
                number,
            })
            .await
            .unwrap()
            .unwrap()
    }
}

/// Anvil's actors on a temporary database, never signed in, and the repository.
pub async fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo(dir.path());
    let (actors, base) = start(dir.path()).await;
    Setup {
        dir,
        repo,
        actors,
        base,
    }
}

/// Anvil's actors on the database in `dir`, and their API's address.
async fn start(dir: &Path) -> (anvil_server::Actors, String) {
    let pool = anvil_server::open_db(&dir.join("a.db")).await.unwrap();
    let actors = anvil_server::start_actors(pool, Duration::from_secs(60))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (actors, base)
}

#[tokio::test]
async fn a_created_pr_reads_back_as_number_one_and_open() {
    let s = setup().await;
    let pr = s.create("feature", "main").await.unwrap();
    assert_eq!(
        (pr.number, pr.state, pr.head.as_str(), pr.base.as_str()),
        (1, LocalPrState::Open, "feature", "main")
    );
    assert_eq!(pr.repo, s.path());
    assert_eq!(
        (pr.title.as_str(), pr.body.as_str()),
        ("Feature", "Why it changes.")
    );
    assert_eq!(s.get(1).await, pr);
    let all = s
        .prs()
        .send(List {
            repo: None,
            open: true,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(all, vec![pr]);
}

#[tokio::test]
async fn a_second_open_pr_on_the_same_head_is_refused() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    let e = s.create("feature", "main").await.unwrap_err();
    assert!(e.contains("already open"), "{e}");
}

#[tokio::test]
async fn an_unknown_head_is_refused() {
    let s = setup().await;
    let e = s.create("nope", "main").await.unwrap_err();
    assert!(e.contains("no branch nope"), "{e}");
    let e = s.create("--upload-pack=x", "main").await.unwrap_err();
    assert!(e.contains("not a branch name"), "{e}");
}

#[tokio::test]
async fn a_pr_from_a_worktree_folder_is_kept_under_the_main_checkout() {
    let s = setup().await;
    let wt = s.dir.path().join("wt");
    git(
        &s.repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "feature"],
    );
    let pr = s
        .prs()
        .send(Create {
            repo: wt.display().to_string(),
            head: "feature".into(),
            base: "main".into(),
            title: "From a worktree".into(),
            body: String::new(),
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pr.repo, s.path());
}

#[tokio::test]
async fn edit_close_and_reopen() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.prs()
        .send(Edit {
            repo: s.path(),
            number: 1,
            title: Some("Renamed".into()),
            body: None,
            base: None,
        })
        .await
        .unwrap()
        .unwrap();
    let pr = s.get(1).await;
    assert_eq!(
        (pr.title.as_str(), pr.body.as_str()),
        ("Renamed", "Why it changes.")
    );
    let set = |state| SetState {
        repo: s.path(),
        number: 1,
        state,
    };
    s.prs()
        .send(set(LocalPrState::Closed))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.get(1).await.state, LocalPrState::Closed);
    // Closed, its head is free for another PR; reopening the first is then refused.
    s.create("feature", "main").await.unwrap();
    assert!(
        s.prs()
            .send(set(LocalPrState::Open))
            .await
            .unwrap()
            .is_err()
    );
    s.prs()
        .send(SetState {
            repo: s.path(),
            number: 2,
            state: LocalPrState::Closed,
        })
        .await
        .unwrap()
        .unwrap();
    s.prs()
        .send(set(LocalPrState::Open))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
    // Merged is the merge's alone.
    assert!(
        s.prs()
            .send(set(LocalPrState::Merged))
            .await
            .unwrap()
            .is_err()
    );
}

#[tokio::test]
async fn a_review_is_stored_and_listed() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    let head = git(&s.repo, &["rev-parse", "feature"]);
    let comments = json!([{"path": "a.txt", "line": 1, "body": "Why?"}]);
    s.prs()
        .send(AddReview {
            repo: s.path(),
            number: 1,
            event: ReviewEvent::Approve,
            body: "Looks right.".into(),
            comments: comments.clone(),
            head_sha: head.clone(),
        })
        .await
        .unwrap()
        .unwrap();
    let reviews = s
        .prs()
        .send(Reviews {
            repo: s.path(),
            number: 1,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reviews.len(), 1);
    let r = &reviews[0];
    assert_eq!(
        (r.event, r.body.as_str(), &r.comments, r.head_sha.as_str()),
        (
            ReviewEvent::Approve,
            "Looks right.",
            &comments,
            head.as_str()
        )
    );
}

impl Setup {
    pub async fn merge(&self, number: u64) -> Result<String, String> {
        self.merged(number).await.map(|m| m.sha)
    }
    pub async fn merged(&self, number: u64) -> Result<anvil_server::local::prs::Merged, String> {
        self.prs()
            .send(anvil_server::local::prs::Merge {
                contact_merges: false,
                skip_checks: None,
                repo: self.path(),
                number,
                head_sha: String::new(),
                title: String::new(),
                message: String::new(),
            })
            .await
            .unwrap()
            .map_err(|e| format!("{e:?}"))
    }
    /// The reader approves PR `number` at its head's current commit.
    pub async fn approve(&self, number: u64) {
        let head = self.get(number).await.head;
        self.prs()
            .send(AddReview {
                repo: self.path(),
                number,
                event: ReviewEvent::Approve,
                body: String::new(),
                comments: json!([]),
                head_sha: self.rev(&head),
            })
            .await
            .unwrap()
            .unwrap();
    }
    pub fn rev(&self, spec: &str) -> String {
        git(&self.repo, &["rev-parse", spec])
    }
}

#[tokio::test]
async fn squash_with_the_base_not_checked_out_moves_the_ref_by_one_commit() {
    let s = setup().await;
    git(&s.repo, &["checkout", "-q", "--detach"]);
    let (old, head) = (s.rev("main"), s.rev("feature"));
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    let sha = s.merge(1).await.unwrap();
    assert_eq!(s.rev("main"), sha);
    assert_eq!(s.rev("main^"), old, "one commit, its parent the old base");
    assert_eq!(
        git(&s.repo, &["log", "-1", "--format=%B", "main"]),
        "Feature\n\nWhy it changes."
    );
    assert_eq!(s.rev("main^{tree}"), s.rev(&format!("{head}^{{tree}}")));
    assert_eq!(s.rev("feature"), head, "the head branch is left alone");
    let pr = s.get(1).await;
    assert_eq!(
        (pr.state, pr.merged_sha.as_str()),
        (LocalPrState::Merged, sha.as_str())
    );
}

#[tokio::test]
async fn squash_with_the_base_checked_out_and_clean_fast_forwards_its_worktree() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    let sha = s.merge(1).await.unwrap();
    assert_eq!(s.rev("HEAD"), sha);
    assert_eq!(
        std::fs::read_to_string(s.repo.join("a.txt")).unwrap(),
        "a2\n"
    );
    assert_eq!(git(&s.repo, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn squash_with_the_base_checked_out_and_dirty_is_refused_and_changes_nothing() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    let old = s.rev("main");
    std::fs::write(s.repo.join("a.txt"), "mine\n").unwrap();
    let e = s.merge(1).await.unwrap_err();
    assert!(e.contains("uncommitted changes"), "{e}");
    assert_eq!(s.rev("main"), old);
    assert_eq!(
        std::fs::read_to_string(s.repo.join("a.txt")).unwrap(),
        "mine\n"
    );
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
}

#[tokio::test]
async fn squash_with_a_conflict_is_refused_and_changes_nothing() {
    let s = setup().await;
    std::fs::write(s.repo.join("a.txt"), "a3\n").unwrap();
    git(&s.repo, &["commit", "-qam", "main moves on"]);
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    let old = s.rev("main");
    let e = s.merge(1).await.unwrap_err();
    assert!(e.contains("does not merge cleanly"), "{e}");
    assert_eq!(s.rev("main"), old);
    assert_eq!(git(&s.repo, &["status", "--porcelain"]), "");
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
}

async fn refused(s: &Setup, number: u64, says: &str) {
    let old = s.rev("main");
    let e = s.merge(number).await.unwrap_err();
    assert!(e.contains(says), "{e}");
    assert_eq!(s.rev("main"), old, "the base did not move");
}

#[tokio::test]
async fn gate_a_closed_pr_is_refused() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    s.prs()
        .send(SetState {
            repo: s.path(),
            number: 1,
            state: LocalPrState::Closed,
        })
        .await
        .unwrap()
        .unwrap();
    refused(&s, 1, "Not merged: the PR is closed.").await;
}

#[tokio::test]
async fn gate_a_wip_pr_is_refused() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    s.prs()
        .send(Edit {
            repo: s.path(),
            number: 1,
            title: Some("WIP: Feature".into()),
            body: None,
            base: None,
        })
        .await
        .unwrap()
        .unwrap();
    refused(&s, 1, "Not merged: the PR is WIP.").await;
}

#[tokio::test]
async fn gate_a_pr_without_approval_is_refused() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    refused(&s, 1, "needs your approval").await;
}

#[tokio::test]
async fn gate_an_approval_of_an_older_head_is_refused() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    git(&s.repo, &["checkout", "-q", "feature"]);
    std::fs::write(s.repo.join("c.txt"), "c\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "more"]);
    git(&s.repo, &["checkout", "-q", "main"]);
    refused(&s, 1, "needs your approval").await;
}

#[tokio::test]
async fn gate_a_head_that_moved_since_it_was_loaded_is_refused() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    let e = s
        .prs()
        .send(anvil_server::local::prs::Merge {
            contact_merges: false,
            skip_checks: None,
            repo: s.path(),
            number: 1,
            head_sha: s.rev("main"),
            title: String::new(),
            message: String::new(),
        })
        .await
        .unwrap()
        .unwrap_err();
    assert!(format!("{e:?}").contains("the head moved"), "{e:?}");
}

/// A goal whose group worked on `feature`, with an important review finding and no verdict.
async fn finding(s: &Setup) {
    let pool = &s.actors.pool;
    for q in [
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
         VALUES ('iss', ?1, 's', 'claude', 'T', 'B', 'saved', 0, 0)",
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g', 'iss', 'g', 'G', ?1, 'claude', 'ready', 0, 0)",
        "INSERT INTO goal_groups (goal_id, n, title, state, branch) VALUES ('g', 1, 'One', 'closed', 'feature')",
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) \
         VALUES ('g', 'review', 1, '', '{\"group\":1,\"findings\":\"1. [important] x\",\"report\":\"\"}', 0)",
    ] {
        sqlx::query(q).bind(s.path()).execute(pool).await.unwrap();
    }
}

/// The finding's verdict.
async fn answered(s: &Setup) {
    sqlx::query(
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) \
         VALUES ('g', 'review', 2, '', '{\"group\":1,\"findings\":\"1. [important] x\",\"report\":\"Confirmed, fixed\"}', 0)",
    )
    .execute(&s.actors.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn gate_an_unanswered_finding_of_a_goal_on_the_head_is_refused_until_answered() {
    let s = setup().await;
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    finding(&s).await;
    refused(&s, 1, "an important review finding has no verdict yet").await;
    answered(&s).await;
    s.merge(1).await.unwrap();
}

impl Setup {
    pub async fn ok(&self, method: &str, body: serde_json::Value) -> serde_json::Value {
        let (status, v) = crate::support::call(&self.base, method, body.clone()).await;
        assert_eq!(status, 200, "{method} {body} → {v}");
        v
    }
    /// The wire's name for Local PR `n`.
    pub fn pr_ref(&self, n: u32) -> serde_json::Value {
        json!({"local": {"path": self.path()}, "index": n})
    }
}

/// Opens Local PR 1 through the API.
async fn api_pr(s: &Setup) {
    let v = s
        .ok(
            "LocalService/CreateLocalPr",
            json!({"path": s.path(), "head": "feature", "base": "main", "title": "Feature",
                   "body": "Why it changes."}),
        )
        .await;
    assert_eq!(
        (v["path"].as_str(), v["number"].as_u64()),
        (Some(s.path().as_str()), Some(1))
    );
}

#[tokio::test]
async fn api_get_pr_and_summary_with_no_sign_in() {
    let s = setup().await;
    api_pr(&s).await;
    let v = s.ok("PrService/GetPr", json!({"pr": s.pr_ref(1)})).await;
    assert_eq!(v["pr"]["title"], "Feature");
    assert_eq!(v["pr"]["headSha"], s.rev("feature"));
    let mut files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["a.txt", "b.txt"]);

    let v = s
        .ok("PrService/GetSummary", json!({"pr": s.pr_ref(1)}))
        .await;
    assert!(
        v["descriptionHtml"]
            .as_str()
            .unwrap()
            .contains("Why it changes."),
        "{v}"
    );
    assert_eq!(v["commits"], 1);
    s.ok(
        "PrService/SubmitReview",
        json!({"pr": s.pr_ref(1), "event": "approve", "body": "Good.", "headSha": s.rev("feature")}),
    )
    .await;
    let v = s
        .ok("PrService/GetSummary", json!({"pr": s.pr_ref(1)}))
        .await;
    let verdicts: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["item"]["verdict"].as_str())
        .collect();
    assert_eq!(verdicts, ["APPROVED"], "{v}");
}

#[tokio::test]
async fn api_actions_offer_squash_only_and_hold_the_merge_until_approved() {
    let s = setup().await;
    api_pr(&s).await;
    let v = s
        .ok("PrService/GetPrActions", json!({"pr": s.pr_ref(1)}))
        .await;
    let a = &v["actions"];
    let methods: Vec<&str> = a["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(methods, ["squash"]);
    assert!(
        a["blocked"]["merge"].as_str().unwrap().contains("approval"),
        "{a}"
    );
    // The merge is refused while held.
    let (status, _) = crate::support::call(
        &s.base,
        "PrService/RunPrAction",
        json!({"pr": s.pr_ref(1), "kind": "merge", "headSha": s.rev("feature"), "method": "squash"}),
    )
    .await;
    assert_ne!(status, 200);

    s.ok(
        "PrService/SubmitReview",
        json!({"pr": s.pr_ref(1), "event": "approve", "body": "Good.", "headSha": s.rev("feature")}),
    )
    .await;
    let v = s
        .ok("PrService/GetPrActions", json!({"pr": s.pr_ref(1)}))
        .await;
    assert!(v["actions"]["blocked"].get("merge").is_none(), "{v}");
    let v = s
        .ok(
            "PrService/RunPrAction",
            json!({"pr": s.pr_ref(1), "kind": "merge", "headSha": s.rev("feature"), "method": "squash"}),
        )
        .await;
    assert_eq!(v["actions"]["state"], "merged", "{v}");
    assert_eq!(
        git(&s.repo, &["log", "-1", "--format=%B", "main"]),
        "Feature\n\nWhy it changes."
    );
}

impl Setup {
    /// What the page shows of PR 1's actions.
    async fn actions(&self) -> serde_json::Value {
        let v = self
            .ok("PrService/GetPrActions", json!({"pr": self.pr_ref(1)}))
            .await;
        v["actions"].clone()
    }
    /// The reader approves PR 1 at its head, through the page.
    async fn api_approve(&self) {
        self.ok(
            "PrService/SubmitReview",
            json!({"pr": self.pr_ref(1), "event": "approve", "body": "Good.",
                   "headSha": self.rev("feature")}),
        )
        .await;
    }
    /// Commits `file` on `feature`.
    fn commit(&self, file: &str, text: &str) {
        git(&self.repo, &["checkout", "-q", "feature"]);
        let at = self.repo.join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
        git(&self.repo, &["add", "."]);
        git(&self.repo, &["commit", "-qm", file]);
        git(&self.repo, &["checkout", "-q", "main"]);
    }
    /// Waits, after a sync asked for now, for PR 1's row in the queue to show the review state `label`.
    async fn queue_says(&self, label: &str) {
        let subscribe = anvil_server::actors::Subscribe;
        let mut events = self.actors.bus.send(subscribe).await.unwrap();
        self.ok("QueueService/Refresh", json!({})).await;
        let url = format!("local:{}#1", self.path());
        let seen = async {
            while let Some(e) = events.recv().await {
                let anvil_server::actors::Event::Queue(s) = e else {
                    continue;
                };
                let v = serde_json::to_value(&*s).unwrap();
                let mut rows = v["rows"].as_array().into_iter().flatten();
                if rows.any(|r| {
                    r["member"]["url"] == url.as_str() && r["reviewStatus"]["label"] == label
                }) {
                    return;
                }
            }
            panic!("the bus closed");
        };
        tokio::time::timeout(Duration::from_secs(10), seen)
            .await
            .unwrap_or_else(|_| panic!("the row never said {label}"));
    }
}

#[tokio::test]
async fn readiness_says_what_holds_the_merge() {
    let s = setup().await;
    s.commit(
        ".github/workflows/ci.yml",
        "on: pull_request\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n",
    );
    api_pr(&s).await;
    // The page and Merge's button say the same.
    let held = async |label: &str, why: &str| {
        let a = s.actions().await;
        assert_eq!(a["readinessLabel"], label, "{a}");
        let merge = a["blocked"]["merge"].as_str().unwrap_or_default();
        assert!(merge.contains(why), "{a}");
        let details = a["readinessDetails"].as_array().unwrap();
        assert!(details.iter().any(|d| d == merge), "{a}");
    };
    held("Approval required", "it needs your approval").await;
    s.api_approve().await;
    finding(&s).await;
    held("Merge held", "finding has no verdict").await;
    answered(&s).await;
    held("Checks need attention", "checks have not run").await;

    let pool = &s.actors.pool;
    let run: i64 = sqlx::query_scalar(
        "INSERT INTO local_check_runs (repo_path, sha, number, head, base, state) \
         VALUES (?, ?, 1, 'feature', 'main', 'running') RETURNING id",
    )
    .bind(s.get(1).await.repo)
    .bind(s.rev("feature"))
    .fetch_one(pool)
    .await
    .unwrap();
    let set = async |run_state: &str, job: &str| {
        for (q, state) in [
            (
                "UPDATE local_check_runs SET state = ? WHERE id = ?",
                run_state,
            ),
            (
                "UPDATE local_check_jobs SET state = ? WHERE run_id = ?",
                job,
            ),
        ] {
            let q = sqlx::query(q).bind(state).bind(run);
            q.execute(pool).await.unwrap();
        }
    };
    sqlx::query("INSERT INTO local_check_jobs (run_id, name, state) VALUES (?, 'ci/t', 'running')")
        .bind(run)
        .execute(pool)
        .await
        .unwrap();
    held("Checks running", "checks are still running").await;
    set("finished", "failure").await;
    held("Checks need attention", "checks failed").await;
    set("stopped", "cancelled").await;
    held("Checks need attention", "checks were stopped").await;

    set("finished", "success").await;
    let a = s.actions().await;
    assert_eq!(a["readinessLabel"], "Ready to merge", "{a}");
    assert!(a["blocked"].get("merge").is_none(), "{a}");
    let v = s
        .ok(
            "PrService/RunPrAction",
            json!({"pr": s.pr_ref(1), "kind": "merge", "headSha": s.rev("feature"), "method": "squash"}),
        )
        .await;
    assert_eq!(v["actions"]["state"], "merged", "{v}");
}

#[tokio::test]
async fn a_new_commit_after_an_approval_waits_for_approval_again() {
    let s = setup().await;
    api_pr(&s).await;
    s.api_approve().await;
    assert_eq!(s.actions().await["readinessLabel"], "Ready to merge");
    s.queue_says("Approved").await;

    s.commit("c.txt", "c\n");
    let a = s.actions().await;
    assert_eq!(a["readinessLabel"], "Approval required", "{a}");
    assert_eq!(a["reviewers"][0]["verdict"], "dismissed", "{a}");
    s.queue_says("Awaiting review").await;
    // The conversation keeps the approval as it was given.
    let v = s
        .ok("PrService/GetSummary", json!({"pr": s.pr_ref(1)}))
        .await;
    assert!(v.to_string().contains("\"APPROVED\""), "{v}");

    s.api_approve().await;
    assert_eq!(s.actions().await["readinessLabel"], "Ready to merge");
    s.queue_says("Approved").await;
}

#[tokio::test]
async fn api_actions_name_what_a_local_pr_cannot_do() {
    let s = setup().await;
    api_pr(&s).await;
    let a = s.actions().await;
    let mut names: Vec<&str> = a["unsupported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "assignees",
            "auto-merge",
            "cancel-auto-merge",
            "closing-comment",
            "delete-branch",
            "labels",
            "milestone",
            "reviewers",
            "update-merge",
            "update-rebase"
        ]
    );
    let refused = async |method: &str, mut body: serde_json::Value, says: &str| {
        body["pr"] = s.pr_ref(1);
        let (status, v) = crate::support::call(&s.base, method, body.clone()).await;
        let message = v["message"].as_str().unwrap_or_default();
        assert_ne!(status, 200, "{body}");
        assert!(message.contains(says), "{body} → {v}");
        assert!(!message.contains("Forgejo"), "{v}");
    };
    for (kind, says) in [
        ("update-merge", "in Git"),
        ("update-rebase", "in Git"),
        ("delete-branch", "in Git"),
        ("auto-merge", "checks succeed"),
        ("cancel-auto-merge", "no auto-merge"),
    ] {
        refused(
            "PrService/RunPrAction",
            json!({"kind": kind, "method": "squash"}),
            says,
        )
        .await;
    }
    for field in ["reviewers", "assignees", "labels", "milestone"] {
        refused(
            "PrService/EditPrPeople",
            json!({"field": field}),
            "Local PRs have no",
        )
        .await;
    }
    // A close whose comment can't be kept doesn't close.
    refused(
        "PrService/RunPrAction",
        json!({"kind": "close", "comment": "Not now."}),
        "no conversation comments",
    )
    .await;
    assert_eq!(s.actions().await["state"], "open");
    let close = json!({"pr": s.pr_ref(1), "kind": "close"});
    let v = s.ok("PrService/RunPrAction", close).await;
    assert_eq!(v["actions"]["state"], "closed", "{v}");
}

#[tokio::test]
async fn api_a_finished_pr_opens_with_its_branch_deleted() {
    let s = setup().await;
    api_pr(&s).await;
    let close = json!({"pr": s.pr_ref(1), "kind": "close"});
    s.ok("PrService/RunPrAction", close).await;
    git(&s.repo, &["branch", "-qD", "feature"]);
    for read in ["GetPr", "GetSummary", "GetCommits", "GetThreads"] {
        s.ok(&format!("PrService/{read}"), json!({"pr": s.pr_ref(1)}))
            .await;
    }
    let a = s.actions().await;
    assert_eq!(
        a["blocked"]["reopen"], "Its branch is deleted. Restore the branch in Git first.",
        "{a}"
    );
}

#[tokio::test]
async fn api_checks_and_job_logs_read_a_local_pr() {
    let s = setup().await;
    api_pr(&s).await;
    // No workflow files at the head: no checks, and no job of its own to read.
    let v = s
        .ok("PrService/GetChecks", json!({"pr": s.pr_ref(1)}))
        .await;
    assert_eq!(v["headSha"], s.rev("feature"));
    assert!(v["checks"].as_array().is_none_or(|c| c.is_empty()), "{v}");
    let (status, v) = crate::support::call(
        &s.base,
        "PrService/GetJobLog",
        json!({"pr": s.pr_ref(1), "jobId": 7}),
    )
    .await;
    assert_ne!(status, 200);
    assert!(
        v["message"]
            .as_str()
            .unwrap_or_default()
            .contains("no local check job 7"),
        "{v}"
    );
}

/// A bare `origin` with main and feature pushed, as a remote of the repository.
fn origin(s: &Setup) -> PathBuf {
    let o = s.dir.path().join("origin.git");
    git(s.dir.path(), &["init", "-q", "--bare", o.to_str().unwrap()]);
    git(&s.repo, &["remote", "add", "origin", o.to_str().unwrap()]);
    git(&s.repo, &["push", "-q", "origin", "main", "feature"]);
    o
}

/// A second branch with its own commit and an open PR (number 2).
async fn other_pr(s: &Setup) {
    git(&s.repo, &["checkout", "-q", "-b", "other", "main"]);
    std::fs::write(s.repo.join("o.txt"), "o\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "other"]);
    git(&s.repo, &["checkout", "-q", "main"]);
    s.create("other", "main").await.unwrap();
}

async fn always(s: &Setup, on: bool) {
    s.prs()
        .send(anvil_server::local::prs::SetAlwaysSync {
            repo: s.path(),
            always: on,
        })
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn sync_on_pushes_the_base_and_every_open_head_to_each_remote() {
    let s = setup().await;
    let o = origin(&s);
    s.create("feature", "main").await.unwrap();
    other_pr(&s).await;
    always(&s, true).await;
    s.approve(1).await;
    let m = s.merged(1).await.unwrap();
    assert_eq!(m.synced, Some(vec![("origin".to_string(), Ok(()))]));
    assert_eq!(git(&o, &["rev-parse", "main"]), m.sha);
    assert_eq!(git(&o, &["rev-parse", "other"]), s.rev("other"));
}

#[tokio::test]
async fn sync_off_pushes_nothing() {
    let s = setup().await;
    let o = origin(&s);
    let before = git(&o, &["rev-parse", "main"]);
    s.create("feature", "main").await.unwrap();
    other_pr(&s).await;
    s.approve(1).await;
    let m = s.merged(1).await.unwrap();
    assert_eq!(m.synced, None);
    assert_eq!(git(&o, &["rev-parse", "main"]), before);
    assert!(git(&o, &["branch", "--list", "other"]).is_empty());
}

#[tokio::test]
async fn sync_failure_is_reported_and_the_merge_stands() {
    let s = setup().await;
    let missing = s.dir.path().join("gone.git");
    git(
        &s.repo,
        &["remote", "add", "origin", missing.to_str().unwrap()],
    );
    s.create("feature", "main").await.unwrap();
    always(&s, true).await;
    s.approve(1).await;
    let m = s.merged(1).await.unwrap();
    let synced = m.synced.unwrap();
    assert_eq!(synced.len(), 1);
    assert!(synced[0].1.is_err(), "{synced:?}");
    assert_eq!(s.rev("main"), m.sha, "the merge stands");
    assert_eq!(s.get(1).await.state, LocalPrState::Merged);
}

#[tokio::test]
async fn sync_a_deleted_head_does_not_stop_the_base_reaching_the_remote() {
    let s = setup().await;
    let o = origin(&s);
    s.create("feature", "main").await.unwrap();
    other_pr(&s).await;
    // PR 2's head is deleted in Git; Anvil still has it open.
    git(&s.repo, &["branch", "-qD", "other"]);
    always(&s, true).await;
    s.approve(1).await;
    let m = s.merged(1).await.unwrap();
    assert_eq!(m.synced, Some(vec![("origin".to_string(), Ok(()))]));
    assert_eq!(git(&o, &["rev-parse", "main"]), m.sha);
}

#[tokio::test]
async fn squash_a_git_failure_is_not_called_a_conflict() {
    let s = setup().await;
    // main moves on without conflict, so the merge must read the head's tree.
    std::fs::write(s.repo.join("c.txt"), "c\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "main moves on"]);
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    // The head's tree is gone: merge-tree says so (and still exits 0), with no conflict to resolve.
    let tree = s.rev("feature^{tree}");
    std::fs::remove_file(
        s.repo
            .join(".git/objects")
            .join(&tree[..2])
            .join(&tree[2..]),
    )
    .unwrap();
    let old = s.rev("main");
    let e = s.merge(1).await.unwrap_err();
    assert!(e.contains("Not merged: git merge-tree failed"), "{e}");
    assert!(!e.contains("does not merge cleanly"), "{e}");
    assert_eq!(s.rev("main"), old);
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
}

#[tokio::test]
async fn api_a_worktree_folder_reads_the_pr_kept_under_its_main_checkout() {
    let s = setup().await;
    api_pr(&s).await;
    let wt = s.dir.path().join("wt");
    git(
        &s.repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "feature"],
    );
    let v = s
        .ok(
            "PrService/GetPr",
            json!({"pr": {"local": {"path": wt.display().to_string()}, "index": 1}}),
        )
        .await;
    assert_eq!(v["pr"]["title"], "Feature");
}

/// An empty bare repository added as remote `name`.
fn bare(s: &Setup, name: &str) -> PathBuf {
    let b = s.dir.path().join(format!("{name}.git"));
    git(s.dir.path(), &["init", "-q", "--bare", b.to_str().unwrap()]);
    git(&s.repo, &["remote", "add", name, b.to_str().unwrap()]);
    b
}

async fn push(s: &Setup, remotes: &[&str]) -> Vec<(String, Result<(), String>)> {
    s.prs()
        .send(anvil_server::local::prs::Push {
            repo: s.path(),
            remotes: remotes.iter().map(|r| r.to_string()).collect(),
        })
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn push_sends_the_default_branch_and_open_heads_to_the_chosen_remote() {
    let s = setup().await;
    let one = bare(&s, "one");
    let two = bare(&s, "two");
    s.create("feature", "main").await.unwrap();
    let pushed = push(&s, &["one"]).await;
    assert_eq!(pushed, vec![("one".to_string(), Ok(()))]);
    assert_eq!(git(&one, &["rev-parse", "main"]), s.rev("main"));
    assert_eq!(git(&one, &["rev-parse", "feature"]), s.rev("feature"));
    assert!(
        git(&two, &["branch", "--list"]).is_empty(),
        "two is untouched"
    );
}

#[tokio::test]
async fn push_to_every_remote_when_none_is_named() {
    let s = setup().await;
    let one = bare(&s, "one");
    let two = bare(&s, "two");
    let pushed = push(&s, &[]).await;
    assert_eq!(
        pushed,
        vec![("one".to_string(), Ok(())), ("two".to_string(), Ok(()))]
    );
    assert_eq!(git(&one, &["rev-parse", "main"]), s.rev("main"));
    assert_eq!(git(&two, &["rev-parse", "main"]), s.rev("main"));
    let unknown = s
        .prs()
        .send(anvil_server::local::prs::Push {
            repo: s.path(),
            remotes: vec!["three".into()],
        })
        .await
        .unwrap();
    assert!(
        format!("{unknown:?}").contains("no remote named three"),
        "{unknown:?}"
    );
}

#[tokio::test]
async fn a_rejected_push_says_why() {
    let s = setup().await;
    let o = origin(&s);
    // The remote's main moves ahead from another clone; this repository's main is now behind.
    let other = s.dir.path().join("other");
    git(
        s.dir.path(),
        &["clone", "-q", o.to_str().unwrap(), other.to_str().unwrap()],
    );
    git(&other, &["config", "user.name", "T"]);
    git(&other, &["config", "user.email", "t@example.com"]);
    std::fs::write(other.join("c.txt"), "c\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-qm", "ahead"]);
    git(&other, &["push", "-q", "origin", "main"]);
    std::fs::write(s.repo.join("d.txt"), "d\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "diverged"]);
    let pushed = push(&s, &["origin"]).await;
    let err = pushed[0].1.clone().unwrap_err();
    assert!(err.contains("rejected"), "{err}");
}

/// Nothing to bring: no empty commit, and the refusal says what to do.
#[tokio::test]
async fn empty_squash_is_refused() {
    let s = setup().await;
    git(&s.repo, &["merge", "-q", "--squash", "feature"]);
    git(&s.repo, &["commit", "-qm", "By hand"]);
    s.create("feature", "main").await.unwrap();
    s.approve(1).await;
    let old = s.rev("main");
    let e = s.merge(1).await.unwrap_err();
    assert!(
        e.contains("Not merged: main already has everything in feature. Close the PR instead."),
        "{e}"
    );
    assert_eq!(s.rev("main"), old);
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
}

impl Setup {
    /// PR 1 from `feature`, squashed into main, its record lost as a power cut loses it: the squash.
    pub async fn lose_merge(&self) -> String {
        self.create("feature", "main").await.unwrap();
        self.approve(1).await;
        let sha = self.merge(1).await.unwrap();
        sqlx::query(
            "UPDATE local_prs SET state = 'open', merged_sha = '', merged_by = '', merged_ms = 0",
        )
        .execute(&self.actors.pool)
        .await
        .unwrap();
        assert_eq!(self.get(1).await.state, LocalPrState::Open);
        sha
    }
    /// Stops Anvil and starts it again on the same database.
    pub async fn restart(&mut self) {
        std::sync::Arc::get_mut(&mut self.actors.root)
            .unwrap()
            .shutdown()
            .await;
        (self.actors, self.base) = start(self.dir.path()).await;
    }
    async fn assert_merged_once(&self, sha: &str) {
        let pr = self.get(1).await;
        assert_eq!(
            (pr.state, pr.merged_sha.as_str()),
            (LocalPrState::Merged, sha)
        );
        assert_eq!(self.rev("main"), sha, "no commit added");
    }
}

#[tokio::test]
async fn lost_merge_again_with_the_base_checked_out_adds_no_commit() {
    let s = setup().await;
    let sha = s.lose_merge().await;
    assert_eq!(s.merge(1).await.unwrap(), sha);
    s.assert_merged_once(&sha).await;
}

#[tokio::test]
async fn lost_merge_again_with_the_base_not_checked_out_adds_no_commit() {
    let s = setup().await;
    git(&s.repo, &["checkout", "-q", "--detach"]);
    let sha = s.lose_merge().await;
    assert_eq!(s.merge(1).await.unwrap(), sha);
    s.assert_merged_once(&sha).await;
}

#[tokio::test]
async fn lost_merge_at_start_is_recorded() {
    let mut s = setup().await;
    let sha = s.lose_merge().await;
    s.restart().await;
    s.assert_merged_once(&sha).await;
    let at = git(&s.repo, &["log", "-1", "--format=%ct", "main"]);
    assert_eq!(s.get(1).await.merged_ms, at.parse::<i64>().unwrap() * 1000);
}

/// A merged group's branch is deleted: the merge is still found.
#[tokio::test]
async fn lost_merge_at_start_is_recorded_with_its_head_gone() {
    let mut s = setup().await;
    let sha = s.lose_merge().await;
    git(&s.repo, &["branch", "-qD", "feature"]);
    s.restart().await;
    s.assert_merged_once(&sha).await;
}

/// The squash doesn't have the head's new commit: the PR stays open, and merging it brings the rest.
#[tokio::test]
async fn lost_merge_at_start_leaves_a_head_with_new_work_open() {
    let mut s = setup().await;
    let sha = s.lose_merge().await;
    git(&s.repo, &["checkout", "-q", "feature"]);
    std::fs::write(s.repo.join("c.txt"), "c\n").unwrap();
    git(&s.repo, &["add", "."]);
    git(&s.repo, &["commit", "-qm", "More"]);
    git(&s.repo, &["checkout", "-q", "main"]);
    s.restart().await;
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
    s.approve(1).await;
    let rest = s.merge(1).await.unwrap();
    assert_eq!(s.rev(&format!("{rest}^")), sha);
    assert_eq!(git(&s.repo, &["diff", "--name-only", &sha, &rest]), "c.txt");
}

/// A power cut can lose the PR itself, and its number goes to a later one: the old squash isn't that one's.
#[tokio::test]
async fn lost_merge_at_start_is_not_a_later_prs_with_its_number() {
    let mut s = setup().await;
    s.lose_merge().await;
    git(&s.repo, &["branch", "-qD", "feature"]);
    sqlx::query("UPDATE local_prs SET created_ms = created_ms + 3600000")
        .execute(&s.actors.pool)
        .await
        .unwrap();
    s.restart().await;
    assert_eq!(s.get(1).await.state, LocalPrState::Open);
}

/// The number matches whole, with and without what a fast-forward adds: #12's squash is never #1's.
#[tokio::test]
async fn lost_merge_of_pr_12_is_not_pr_1s() {
    for says in [
        "anvil: squash local PR #12",
        "anvil: squash local PR #12: Fast-forward",
    ] {
        let mut s = setup().await;
        git(&s.repo, &["checkout", "-q", "--detach"]);
        s.create("feature", "main").await.unwrap();
        // All of #1's work, so only the number tells them apart.
        let args = [
            "commit-tree",
            "feature^{tree}",
            "-p",
            "main",
            "-m",
            "Twelve",
        ];
        let twelve = git(&s.repo, &args);
        git(
            &s.repo,
            &["update-ref", "-m", says, "refs/heads/main", &twelve],
        );
        s.restart().await;
        assert_eq!(s.get(1).await.state, LocalPrState::Open, "{says}");
    }
}

/// Makes a bare remote refuse every push, saying `why`; nothing said, it takes them again.
fn refuse(bare: &Path, why: &str) {
    use std::os::unix::fs::PermissionsExt;
    let hook = bare.join("hooks/pre-receive");
    if why.is_empty() {
        return std::fs::remove_file(hook).unwrap();
    }
    std::fs::create_dir_all(bare.join("hooks")).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\necho '{why}' >&2\nexit 1\n")).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What the actor keeps: each remote and the base that didn't reach it.
async fn failed(s: &Setup) -> Vec<(String, String)> {
    let kept = s
        .prs()
        .send(anvil_server::local::prs::FailedPushes { repo: s.path() })
        .await
        .unwrap()
        .unwrap();
    for f in &kept {
        assert!(f.why.contains("closed for today"), "{f:?}");
    }
    kept.into_iter().map(|f| (f.remote, f.base)).collect()
}

#[tokio::test]
async fn a_failed_sync_is_kept_until_a_push_to_that_remote_works() {
    let mut s = setup().await;
    let one = bare(&s, "one");
    let two = bare(&s, "two");
    let row = |remote: &str, base: &str| (remote.to_string(), base.to_string());
    refuse(&two, "closed for today");
    // `release` isn't the default branch: only a merge into it, or a kept failure, sends it.
    git(&s.repo, &["branch", "release"]);
    s.create("feature", "release").await.unwrap();
    always(&s, true).await;
    s.approve(1).await;
    let m = s.merged(1).await.unwrap();
    assert_eq!(s.get(1).await.state, LocalPrState::Merged);
    assert_eq!(git(&one, &["rev-parse", "release"]), m.sha);
    assert_eq!(failed(&s).await, [row("two", "release")]);
    s.restart().await;
    assert_eq!(failed(&s).await, [row("two", "release")]);

    // The point of contact's merge, into another base.
    other_pr(&s).await;
    s.prs()
        .send(anvil_server::local::prs::Merge {
            contact_merges: true,
            skip_checks: None,
            repo: s.path(),
            number: 2,
            head_sha: String::new(),
            title: String::new(),
            message: String::new(),
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        failed(&s).await,
        [row("two", "main"), row("two", "release")]
    );

    // A push that works to the other remote clears nothing, nor does one refused again.
    assert!(push(&s, &["one"]).await[0].1.is_ok());
    assert!(push(&s, &["two"]).await[0].1.is_err());
    assert_eq!(failed(&s).await.len(), 2);

    // A remote that is gone isn't listed.
    git(&s.repo, &["remote", "rename", "two", "away"]);
    assert!(failed(&s).await.is_empty());
    git(&s.repo, &["remote", "rename", "away", "two"]);

    refuse(&two, "");
    assert_eq!(push(&s, &["two"]).await, [("two".to_string(), Ok(()))]);
    assert_eq!(git(&two, &["rev-parse", "release"]), m.sha);
    assert_eq!(git(&two, &["rev-parse", "main"]), s.rev("main"));
    assert!(failed(&s).await.is_empty());
}

#[tokio::test]
async fn a_base_that_arrived_is_not_kept_when_only_a_head_was_refused() {
    let s = setup().await;
    let o = origin(&s);
    s.create("feature", "main").await.unwrap();
    other_pr(&s).await;
    // The remote's `other` holds a commit this repository's doesn't: that branch alone is refused.
    let theirs = git(&s.repo, &["commit-tree", "-m", "theirs", "main^{tree}"]);
    git(
        &s.repo,
        &[
            "push",
            "-q",
            "origin",
            &format!("{theirs}:refs/heads/other"),
        ],
    );
    always(&s, true).await;
    s.approve(1).await;
    let m = s.merged(1).await.unwrap();
    assert!(m.synced.unwrap()[0].1.is_err());
    assert_eq!(git(&o, &["rev-parse", "main"]), m.sha);
    assert!(failed(&s).await.is_empty());
}

#[tokio::test]
async fn api_a_merged_pr_and_its_repository_name_the_failed_push() {
    let s = setup().await;
    let o = bare(&s, "origin");
    refuse(&o, "closed for today");
    api_pr(&s).await;
    s.ok("LocalService/AddRepo", json!({"path": s.path()}))
        .await;
    always(&s, true).await;
    s.api_approve().await;
    assert!(s.actions().await["failedPushes"].is_null());
    let merge = json!({"pr": s.pr_ref(1), "kind": "merge", "headSha": s.rev("feature"), "method": "squash"});
    let v = s.ok("PrService/RunPrAction", merge).await;
    // The merge's own answer has it, and so does a later read.
    for a in [v["actions"].clone(), s.actions().await] {
        assert_eq!(a["state"], "merged", "{a}");
        let f = &a["failedPushes"];
        assert_eq!(f.as_array().unwrap().len(), 1, "{a}");
        assert_eq!(
            (&f[0]["remote"], &f[0]["base"]),
            (&json!("origin"), &json!("main"))
        );
        assert!(
            f[0]["error"].as_str().unwrap().contains("closed for today"),
            "{f}"
        );
    }
    let repos = s.ok("LocalService/GetLocal", json!({})).await;
    assert_eq!(
        repos["repos"][0]["failedPushes"][0]["base"], "main",
        "{repos}"
    );

    refuse(&o, "");
    let push = json!({"path": s.path(), "remotes": ["origin"]});
    s.ok("LocalService/PushRepo", push).await;
    assert!(s.actions().await["failedPushes"].is_null());
    let repos = s.ok("LocalService/GetLocal", json!({})).await;
    assert!(repos["repos"][0]["failedPushes"].is_null(), "{repos}");
}
