//! CI on the base branch after a merge (plan.md G5 "Adds") through Anvil's API against the mock Forgejo: a PR the
//! user merged into `main`, then `main`'s head status. Failing: a Fix row on the Overview, linking to the failing job,
//! and a status line on the merged PR's page. Pending: no row until a later sync reads it failing. Passing: nothing.

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;

fn iso(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ms / 1000)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// `o/r#5`, by the user, merged by the user at `merged_at` as commit `m5`, into `main` (the default branch).
fn merged(base: &str, merged_at: i64) -> Value {
    let mut p = pr(base, "o/r", 5, LOGIN, &iso(merged_at), "head5");
    p["state"] = json!("closed");
    p["merged"] = json!(true);
    p["merged_at"] = json!(iso(merged_at));
    p["merged_by"] = json!({"login": LOGIN});
    p["merge_commit_sha"] = json!("m5");
    p["base"]["ref"] = json!("main");
    p["base"]["repo"]["default_branch"] = json!("main");
    p
}

fn publish(forge: &Shared, base: &str, merged_at: i64, state: &str) {
    let mut f = forge.lock().unwrap();
    f.prs = vec![merged(base, merged_at)];
    f.search.insert("created", vec![key("o/r", 5)]);
    f.branches.insert(
        "o/r:main".into(),
        json!({"name": "main", "commit": {"id": "m5"}}),
    );
    f.diffs.insert(key("o/r", 5), String::new());
    set_status(&mut f, state);
}

fn set_status(f: &mut Forge, state: &str) {
    f.statuses.insert(
        "m5".into(),
        vec![
            json!({"id": 1, "context": "ci / test (push)", "status": state,
                    "target_url": "/o/r/actions/runs/9/jobs/0"}),
        ],
    );
}

fn fix_rows(s: &Value) -> Vec<Value> {
    s["overview"]["lanes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["id"] == "fix")
        .flat_map(|l| l["rows"].as_array().cloned().unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn a_failing_base_branch_after_your_merge_is_a_fix_row() {
    let (base, forge) = start().await;
    publish(&forge, &base, NOW - 2 * HOUR, "failure");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    let s = a.snapshot(|s| idle(s) && !fix_rows(s).is_empty()).await;
    let row = &fix_rows(&s)[0];
    assert_eq!(row["title"], "main is failing after #5 merged", "{row}");
    assert_eq!(row["link"], format!("{base}/o/r/actions/runs/9/jobs/0"));
    assert_eq!(row["member"]["url"], format!("{base}/o/r/pulls/5"));
}

#[tokio::test]
async fn pending_is_read_again_and_passing_shows_nothing() {
    let (base, forge) = start().await;
    publish(&forge, &base, NOW - 2 * HOUR, "pending");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    let s = a
        .snapshot(|s| idle(s) && s["sync"]["checkedAt"].as_str().is_some())
        .await;
    assert!(fix_rows(&s).is_empty(), "pending: no row yet");

    set_status(&mut forge.lock().unwrap(), "failure");
    a.call("QueueService/Refresh", json!({})).await;
    let s = a.snapshot(|s| idle(s) && !fix_rows(s).is_empty()).await;
    assert_eq!(fix_rows(&s).len(), 1);

    set_status(&mut forge.lock().unwrap(), "success");
    a.call("QueueService/Refresh", json!({})).await;
    a.snapshot(|s| idle(s) && fix_rows(s).is_empty()).await;
}

#[tokio::test]
async fn a_merge_older_than_a_week_is_left_alone() {
    let (base, forge) = start().await;
    publish(&forge, &base, NOW - 8 * 24 * HOUR, "failure");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    let s = a
        .snapshot(|s| idle(s) && s["sync"]["checkedAt"].as_str().is_some())
        .await;
    assert!(fix_rows(&s).is_empty());
}

#[tokio::test]
async fn the_merged_prs_page_carries_the_base_branch_status() {
    let (base, forge) = start().await;
    // The page reads the real clock: merged an hour ago.
    let real_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    publish(&forge, &base, real_now - HOUR, "failure");
    let dir = tempfile::tempdir().unwrap();
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
    // Let the sign-in's sync finish: a sync still running when the test ends drops a database connection after the
    // runtime is gone, which aborts the test binary.
    a.snapshot(idle).await;
    let r = a
        .call(
            "PrService/GetPr",
            json!({"pr": {"owner": "o", "repo": "r", "index": 5}}),
        )
        .await;
    assert_eq!(r["baseCi"]["state"], "failure", "{r}");
    assert_eq!(r["baseCi"]["branch"], "main");
    assert_eq!(r["baseCi"]["headIsMerge"], true);
    assert_eq!(
        r["baseCi"]["failingUrl"],
        format!("{base}/o/r/actions/runs/9/jobs/0")
    );

    set_status(&mut forge.lock().unwrap(), "success");
    let r = a
        .call(
            "PrService/GetPr",
            json!({"pr": {"owner": "o", "repo": "r", "index": 5}}),
        )
        .await;
    assert!(r.get("baseCi").is_none(), "passing: no line");
}

/// Overnight work (group 5): a repository with a work queue, its `main` at `mq1` whose one Actions job (80, run 8)
/// is `status` on `attempt`; the watcher run by hand. No agents are set, so the queue starts nothing on its own.
struct Queue {
    a: Anvil,
    forge: Shared,
    repo: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Queue {
    /// The repository's queued items, in order: (issue, one-shot).
    async fn queued(&self) -> Vec<(String, bool)> {
        sqlx::query_as(
            "SELECT issue_id, one_shot FROM work_queue WHERE cwd = ? AND state = 'queued' ORDER BY position",
        )
        .bind(self.repo.to_str().unwrap())
        .fetch_all(&self.a.actors.pool)
        .await
        .unwrap()
    }

    /// The inbox's threads with this subject.
    async fn threads(&self, subject: &str) -> Vec<Value> {
        let mut inbox = stream(&self.a.base, "InboxService/WatchInbox", json!({})).await;
        let got = inbox.recv().await.unwrap_or_default();
        got["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["subject"] == subject)
            .cloned()
            .collect()
    }

    fn main_run(&self, status: &str, attempt: i64) {
        let mut f = self.forge.lock().unwrap();
        f.runs.insert(
            "mq1".into(),
            vec![
                json!({"id": 8, "index_in_repo": 8, "workflow_id": "main.yml", "event": "push",
                        "title": "Merge", "commit_sha": "mq1"}),
            ],
        );
        f.jobs.insert(
            8,
            vec![
                json!({"id": 80, "run_id": 8, "name": "test", "status": status, "attempt": attempt,
                        "steps": []}),
            ],
        );
    }

    async fn events(&self, action: &str) -> Vec<Value> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT to_json FROM events WHERE subject = 'ci' AND action = ? ORDER BY id",
        )
        .bind(action)
        .fetch_all(&self.a.actors.pool)
        .await
        .unwrap();
        rows.iter()
            .map(|j| serde_json::from_str(j).unwrap())
            .collect()
    }

    async fn state(&self) -> String {
        let all = self.events("base_ci").await;
        all.last().map_or(String::new(), |j| {
            j["state"].as_str().unwrap_or_default().to_owned()
        })
    }

    async fn check(&self) {
        self.a.actors.notify.check().await.unwrap();
    }

    fn reruns(&self) -> usize {
        self.forge
            .lock()
            .unwrap()
            .writes
            .iter()
            .filter(|(c, _)| c == "POST /api/v1/repos/o/r/actions/jobs/80/rerun")
            .count()
    }
}

async fn queue_setup() -> Queue {
    let dir = tempfile::tempdir().unwrap();
    let (base, forge) = start().await;
    forge.lock().unwrap().branches.insert(
        "o/r:main".into(),
        json!({ "name": "main", "commit": { "id": "mq1" } }),
    );
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&base).await;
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
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state, ready) \
         VALUES ('waiting', ?, '', 'claude', 'Waiting', 'x', 'saved', 0, 0, 'work', 'open', 1)",
    )
    .bind(repo.to_str().unwrap())
    .execute(&a.actors.pool)
    .await
    .unwrap();
    a.call("WorkService/AddWork", json!({ "issueId": "waiting" }))
        .await;
    a.call(
        "WorkService/SetWorkControl",
        json!({ "cwd": repo.to_str().unwrap(), "control": "WORK_CONTROL_STARTED" }),
    )
    .await;
    Queue {
        a,
        forge,
        repo,
        _dir: dir,
    }
}

#[tokio::test]
async fn a_red_main_is_rerun_once_then_a_fix_is_filed_once_for_the_reader_and_green_releases_the_queue()
 {
    let q = queue_setup().await;
    q.main_run("running", 1);
    q.check().await;
    assert_eq!(q.state().await, "pending");

    // Red: rerun once, nothing queued yet; the same red run again reruns nothing.
    q.main_run("failure", 1);
    q.check().await;
    assert_eq!(q.state().await, "failed");
    assert_eq!(q.reruns(), 1);
    q.check().await;
    assert_eq!(q.reruns(), 1, "once per commit");
    assert!(q.events("base_fix").await.is_empty());

    // Red again after the rerun: a fix filed once, and the inbox asks the reader to mark it ready; nothing queued.
    q.main_run("failure", 2);
    q.check().await;
    q.check().await;
    q.check().await;
    assert_eq!(q.reruns(), 1);
    let fixes = q.events("base_fix").await;
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    let fix = fixes[0]["issue"].as_str().unwrap().to_owned();
    assert_eq!(q.queued().await, [("waiting".to_owned(), false)]);
    let told = q.threads("Fix main's CI").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains(&fix)
            && body.contains("Mark it ready for work and queue it to fix main's CI"),
        "{body}"
    );
    // Marked ready and queued by the reader, it joins the queue.
    q.a.call(
        "IssueService/SetIssueReady",
        json!({ "id": fix, "ready": true }),
    )
    .await;
    q.a.call(
        "WorkService/AddWork",
        json!({ "issueId": fix, "next": true, "oneShot": true }),
    )
    .await;
    let queued: Vec<String> = sqlx::query_scalar("SELECT issue_id FROM work_queue WHERE cwd = ?")
        .bind(q.repo.to_str().unwrap())
        .fetch_all(&q.a.actors.pool)
        .await
        .unwrap();
    assert!(queued.contains(&fix), "{queued:?}");
    let title: String = sqlx::query_scalar("SELECT title FROM issues WHERE id = ?")
        .bind(&fix)
        .fetch_one(&q.a.actors.pool)
        .await
        .unwrap();
    assert_eq!(title, "Fix main's CI at mq1");
    // The inbox's red card for main is the existing CI card.
    assert_eq!(
        q.events("ci_card").await.last().unwrap()["result"],
        "failed"
    );

    q.main_run("success", 2);
    q.check().await;
    assert_eq!(q.state().await, "passed");
}

#[tokio::test]
async fn a_head_no_workflow_runs_on_stops_holding_the_queue_after_a_few_passes() {
    let q = queue_setup().await;
    q.main_run("success", 1);
    q.check().await;
    assert_eq!(q.state().await, "passed");
    // A new head (a commit a path filter skips): no run at all.
    q.forge.lock().unwrap().branches.insert(
        "o/r:main".into(),
        json!({ "name": "main", "commit": { "id": "mq2" } }),
    );
    q.check().await;
    assert_eq!(q.state().await, "pending", "its run may be on its way");
    for _ in 0..5 {
        q.check().await;
    }
    assert_eq!(
        q.state().await,
        "none",
        "no run came: nothing holds the queue"
    );
    q.check().await;
    assert_eq!(q.state().await, "none");
}

#[tokio::test]
async fn a_rerun_forgejo_refuses_still_files_the_fix_and_is_not_tried_again() {
    let q = queue_setup().await;
    q.forge.lock().unwrap().refuse.insert(
        "POST /api/v1/repos/o/r/actions/jobs/80/rerun".into(),
        (404, "not found".into()),
    );
    q.main_run("failure", 1);
    q.check().await;
    assert_eq!(
        q.events("base_fix").await.len(),
        1,
        "the fix is filed at once"
    );
    q.check().await;
    assert_eq!(q.reruns(), 1, "tried once");
    assert_eq!(q.events("base_fix").await.len(), 1);
}

#[tokio::test]
async fn a_fix_that_ends_with_no_pr_open_gets_another_while_main_stays_red() {
    let q = queue_setup().await;
    q.forge.lock().unwrap().refuse.insert(
        "POST /api/v1/repos/o/r/actions/jobs/80/rerun".into(),
        (404, "not found".into()),
    );
    q.main_run("failure", 1);
    q.check().await;
    let fixes = q.events("base_fix").await;
    assert_eq!(fixes.len(), 1);
    q.check().await;
    assert_eq!(
        q.events("base_fix").await.len(),
        1,
        "not queued yet: no second fix"
    );
    let fix = fixes[0]["issue"].as_str().unwrap();
    q.a.call(
        "IssueService/SetIssueReady",
        json!({ "id": fix, "ready": true }),
    )
    .await;
    q.a.call(
        "WorkService/AddWork",
        json!({ "issueId": fix, "next": true, "oneShot": true }),
    )
    .await;
    q.check().await;
    assert_eq!(q.events("base_fix").await.len(), 1, "queued: no second fix");
    // Its one-shot ends with no PR (the reader cancelled it, or it opened none): main is still red at the same commit.
    sqlx::query("UPDATE work_queue SET state = 'done' WHERE issue_id = ?")
        .bind(fixes[0]["issue"].as_str().unwrap())
        .execute(&q.a.actors.pool)
        .await
        .unwrap();
    q.check().await;
    let again = q.events("base_fix").await;
    assert_eq!(again.len(), 2, "{again:?}");
    assert_ne!(again[1]["issue"], fixes[0]["issue"]);
    q.check().await;
    assert_eq!(q.events("base_fix").await.len(), 2);
}
