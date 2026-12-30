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
pub(crate) struct Queue {
    pub(crate) a: Anvil,
    forge: Shared,
    pub(crate) repo: std::path::PathBuf,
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

    pub(crate) fn main_run(&self, status: &str, attempt: i64) {
        self.main_at("mq1", 8, status, attempt);
    }

    /// Main's head at `sha`, its one run `run` with job `run * 10` (named `test`) `status` on `attempt`.
    pub(crate) fn main_at(&self, sha: &str, run: i64, status: &str, attempt: i64) {
        let mut f = self.forge.lock().unwrap();
        f.branches.insert(
            "o/r:main".into(),
            json!({ "name": "main", "commit": { "id": sha } }),
        );
        f.runs.insert(
            sha.into(),
            vec![
                json!({"id": run, "index_in_repo": run, "workflow_id": "main.yml", "event": "push",
                        "title": "Merge", "commit_sha": sha}),
            ],
        );
        f.jobs.insert(
            run,
            vec![
                json!({"id": run * 10, "run_id": run, "name": "test", "status": status, "attempt": attempt,
                        "steps": []}),
            ],
        );
    }

    /// A run a schedule started at `sha`, beside whatever else ran there: `run` of browser.yml, its job `run * 10`.
    fn scheduled_at(&self, sha: &str, run: i64, status: &str, attempt: i64) {
        let mut f = self.forge.lock().unwrap();
        let runs = f.runs.entry(sha.into()).or_default();
        runs.retain(|r| r["id"] != run);
        // Forgejo names the push that registered the schedule as its event.
        runs.push(
            json!({"id": run, "index_in_repo": run, "workflow_id": "browser.yml", "event": "push",
                    "trigger_event": "schedule", "title": "Browser", "commit_sha": sha}),
        );
        f.jobs.insert(
            run,
            vec![
                json!({"id": run * 10, "run_id": run, "name": "browser", "status": status, "attempt": attempt,
                        "steps": []}),
            ],
        );
    }

    /// The scheduled workflow's last card.
    async fn scheduled_card(&self) -> Value {
        let all = self.events("ci_card").await;
        let mut cards = all
            .into_iter()
            .filter(|j| j["target"] == "main (browser.yml)");
        cards.next_back().unwrap_or_default()
    }

    /// The queue's status, as the Work queue page shows it.
    async fn status(&self) -> Value {
        let mut work = stream(&self.a.base, "WorkService/WatchWork", json!({})).await;
        work.recv().await.unwrap_or_default()["repositories"][0]["status"].clone()
    }

    /// The queue's status once its text is `text`.
    async fn status_is(&self, text: &str) {
        let mut last = Value::Null;
        for _ in 0..100 {
            last = self.status().await;
            if last["text"] == text {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("want {text:?}, got {last}");
    }

    /// Forgejo refuses to rerun main's jobs (80 at mq1, 90 at mq2), so a red main files at once.
    pub(crate) fn no_reruns(&self) {
        let mut f = self.forge.lock().unwrap();
        for job in [80, 90] {
            f.refuse.insert(
                format!("POST /api/v1/repos/o/r/actions/jobs/{job}/rerun"),
                (404, "not found".into()),
            );
        }
    }

    /// The point of contact's decision on `issue`, as `ticket_decide` records it.
    async fn decide(&self, issue: &str, decision: &str) {
        sqlx::query(
            "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
             VALUES (0, 'session', 'contact', 'issue', ?, 'triage', 'null', ?)",
        )
        .bind(issue)
        .bind(json!({ "decision": decision }).to_string())
        .execute(&self.a.actors.pool)
        .await
        .unwrap();
    }

    /// The issues the watcher's `base_fix` events name, in order.
    pub(crate) async fn fixes(&self) -> Vec<String> {
        self.events("base_fix")
            .await
            .iter()
            .map(|j| j["issue"].as_str().unwrap().to_owned())
            .collect()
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

    pub(crate) async fn check(&self) {
        self.a.actors.notify.check().await.unwrap();
    }

    pub(crate) fn reruns(&self) -> usize {
        self.reruns_of(80)
    }

    fn reruns_of(&self, job: i64) -> usize {
        let call = format!("POST /api/v1/repos/o/r/actions/jobs/{job}/rerun");
        let f = self.forge.lock().unwrap();
        f.writes.iter().filter(|(c, _)| *c == call).count()
    }
}

pub(crate) async fn queue_setup() -> Queue {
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
         VALUES ('waiting', ?, '', 'claude', 'Waiting', 'x', 'saved', 0, 0, 'bug', 'open', 1)",
    )
    .bind(repo.to_str().unwrap())
    .execute(&a.actors.pool)
    .await
    .unwrap();
    a.call(
        "WorkService/AddWork",
        json!({ "issueId": "waiting", "oneShot": true }),
    )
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

/// The Work queue lists a started repository with nothing queued; its main's CI is still not watched.
#[tokio::test]
async fn a_started_repository_with_nothing_queued_has_no_ci_watched() {
    let q = queue_setup().await;
    q.a.call("WorkService/RemoveWork", json!({ "issueId": "waiting" }))
        .await;
    q.status_is("Nothing queued").await;
    q.main_run("failure", 1);
    q.check().await;
    assert_eq!(q.reruns(), 0);
    for action in ["base_ci", "ci_card", "base_fix"] {
        assert!(q.events(action).await.is_empty(), "{action}");
    }
}

/// The watcher reruns a red main before it writes the card: the card names the test of the attempt that failed, not
/// what the new attempt's log holds so far.
/// Before the automatic rerun, Anvil reads each failing job's log and `ci_rerun` records the failing tests' names,
/// or that none could be read; a log that can't be read never stops the rerun.
#[tokio::test]
async fn a_red_mains_rerun_records_the_tests_that_failed_or_that_none_could_be_read() {
    let q = queue_setup().await;
    q.main_run("failure", 1);
    {
        let mut f = q.forge.lock().unwrap();
        f.rerun_starts = true;
        f.job_logs.insert(
            "80:1".into(),
            "---- tests::adds_up stdout ----\n\nthread 'tests::adds_up' panicked at x.rs:1:1:\nit broke\n\n".into(),
        );
    }
    q.check().await;
    assert_eq!(q.reruns(), 1);
    let reruns = q.events("ci_rerun").await;
    let last = reruns
        .last()
        .unwrap_or_else(|| panic!("no ci_rerun: {reruns:?}"));
    assert_eq!(last["tests"], json!(["tests::adds_up"]), "{last}");
    assert!(last["tests_unread"].is_null(), "{last}");
    assert_eq!(last["failed_jobs"], json!([80]), "{last}");

    // An unreadable log is recorded as unreadable and the rerun still runs.
    let q = queue_setup().await;
    q.main_run("failure", 1);
    q.forge.lock().unwrap().rerun_starts = true;
    q.check().await;
    assert_eq!(q.reruns(), 1);
    let reruns = q.events("ci_rerun").await;
    let last = reruns
        .last()
        .unwrap_or_else(|| panic!("no ci_rerun: {reruns:?}"));
    assert_eq!(last["tests_unread"], true, "{last}");
    assert_eq!(last["failed_jobs"], json!([80]), "{last}");
    assert!(last["tests"].is_null(), "{last}");
    assert!(
        last["unreadable_jobs"]
            .as_array()
            .is_some_and(|j| j == &vec![json!(80)]),
        "{last}"
    );
}

/// A red main whose rerun passes still names its failing test: recorded as unreliable at that commit in the
/// Orchestration thread, as an info note that never waits on the reader, once per commit and in the same thread for a
/// later commit.
#[tokio::test]
async fn a_red_mains_rerun_that_passes_records_its_failing_test_as_unreliable() {
    let q = queue_setup().await;
    q.main_run("failure", 1);
    {
        let mut f = q.forge.lock().unwrap();
        f.rerun_starts = true;
        f.job_logs.insert(
            "80:1".into(),
            "---- tests::adds_up stdout ----\n\nthread 'tests::adds_up' panicked at x.rs:1:1:\nit broke\n\n".into(),
        );
    }
    q.check().await;
    assert_eq!(q.reruns(), 1);
    q.main_run("success", 2);
    q.check().await;
    assert_eq!(q.state().await, "passed");

    let unreliable = q.events("ci_unreliable").await;
    assert_eq!(unreliable.len(), 1, "{unreliable:?}");
    assert_eq!(unreliable[0]["sha"], "mq1");
    assert_eq!(
        unreliable[0]["tests"],
        json!(["tests::adds_up"]),
        "{:?}",
        unreliable[0]
    );

    let told = q.threads("Orchestration").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let note = &told[0]["messages"][0];
    assert_eq!(note["info"], json!(true), "{note}");
    let body = note["body"].as_str().unwrap();
    assert!(
        body.contains("tests::adds_up") && body.contains("mq1"),
        "{body}"
    );
    assert!(told[0]["waiting"] != true, "{:?}", told[0]);
    let mut inbox = stream(&q.a.base, "InboxService/WatchInbox", json!({})).await;
    let got = inbox.recv().await.unwrap_or_default();
    assert_eq!(got["waiting"].as_i64().unwrap_or_default(), 0, "{got}");

    // Once per commit.
    q.check().await;
    assert_eq!(q.events("ci_unreliable").await.len(), 1);
    assert_eq!(
        q.threads("Orchestration").await[0]["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // A second red commit's passed rerun joins the same Orchestration thread, still waiting on nothing.
    q.main_at("mq2", 9, "failure", 1);
    q.forge.lock().unwrap().rerun_starts = true;
    q.forge.lock().unwrap().job_logs.insert(
        "90:1".into(),
        "---- tests::other stdout ----\n\nthread 'tests::other' panicked at y.rs:1:1:\nit broke\n\n".into(),
    );
    q.check().await;
    assert_eq!(q.reruns_of(90), 1);
    q.main_at("mq2", 9, "success", 2);
    q.check().await;
    assert_eq!(q.events("ci_unreliable").await.len(), 2);
    let told = q.threads("Orchestration").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let messages = told[0]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(messages.iter().all(|m| m["info"] == true), "{messages:?}");
    assert!(told[0]["waiting"] != true, "{:?}", told[0]);
}

/// A rerun that passes after a log that couldn't be read is recorded too, naming the failed job and saying its tests
/// couldn't be read.
#[tokio::test]
async fn a_passed_rerun_with_an_unreadable_log_is_recorded_too() {
    let q = queue_setup().await;
    q.main_run("failure", 1);
    q.forge.lock().unwrap().rerun_starts = true;
    q.check().await;
    assert_eq!(q.reruns(), 1);
    q.main_run("success", 2);
    q.check().await;

    let unreliable = q.events("ci_unreliable").await;
    assert_eq!(unreliable.len(), 1, "{unreliable:?}");
    assert_eq!(unreliable[0]["sha"], "mq1");
    assert_eq!(unreliable[0]["tests_unread"], true, "{:?}", unreliable[0]);
    assert_eq!(unreliable[0]["jobs"], json!([80]), "{:?}", unreliable[0]);
    let told = q.threads("Orchestration").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains("80") && body.contains("couldn't be read"),
        "{body}"
    );
    assert!(told[0]["waiting"] != true, "{:?}", told[0]);
}

/// A scheduled workflow's red run whose automatic rerun passes is recorded the same way as main's.
/// A readable log that names no failing test (a build error, say) is recorded as such, not as a log that couldn't be
/// read.
#[tokio::test]
async fn a_passed_rerun_with_a_log_without_test_names_is_recorded_as_named_no_test() {
    let q = queue_setup().await;
    q.main_run("failure", 1);
    {
        let mut f = q.forge.lock().unwrap();
        f.rerun_starts = true;
        f.job_logs
            .insert("80:1".into(), "error[E0308]: mismatched types\n".into());
    }
    q.check().await;
    let reruns = q.events("ci_rerun").await;
    let last = reruns
        .last()
        .unwrap_or_else(|| panic!("no ci_rerun: {reruns:?}"));
    assert_eq!(last["no_test_names"], true, "{last}");
    assert!(last["tests_unread"].is_null(), "{last}");
    assert!(last["unreadable_jobs"].is_null(), "{last}");

    q.main_run("success", 2);
    q.check().await;
    let unreliable = q.events("ci_unreliable").await;
    assert_eq!(unreliable.len(), 1, "{unreliable:?}");
    assert_eq!(unreliable[0]["no_test_names"], true, "{:?}", unreliable[0]);
    assert!(
        unreliable[0]["tests_unread"].is_null(),
        "{:?}",
        unreliable[0]
    );
    let told = q.threads("Orchestration").await;
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains("named no failing test") && !body.contains("couldn't be read"),
        "{body}"
    );
}

/// An old-shape `ci_rerun` event (no `failed_jobs` or test metadata) still names its failed job and says its tests
/// weren't recorded, never an empty job list or a false "couldn't be read".
#[tokio::test]
async fn an_old_ci_rerun_event_without_failed_jobs_still_names_its_job() {
    let q = queue_setup().await;
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'anvil', 'ci', 'o/r:main', 'ci_rerun', 'null', ?)",
    )
    .bind(json!({"how": "rerun", "jobs": [80], "sha": "mq1", "key": "k", "auto": true}).to_string())
    .execute(&q.a.actors.pool)
    .await
    .unwrap();
    q.main_run("success", 2);
    q.check().await;
    let unreliable = q.events("ci_unreliable").await;
    assert_eq!(unreliable.len(), 1, "{unreliable:?}");
    assert_eq!(unreliable[0]["jobs"], json!([80]), "{:?}", unreliable[0]);
    assert_eq!(
        unreliable[0]["tests_not_recorded"], true,
        "{:?}",
        unreliable[0]
    );
    let told = q.threads("Orchestration").await;
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains("job 80") && body.contains("weren't recorded") && !body.contains("job ,"),
        "{body}"
    );
}

#[tokio::test]
async fn a_scheduled_runs_passed_rerun_is_recorded_like_mains() {
    let q = queue_setup().await;
    q.main_run("success", 1);
    q.scheduled_at("mq1", 20, "failure", 1);
    {
        let mut f = q.forge.lock().unwrap();
        f.rerun_starts = true;
        f.job_logs.insert(
            "200:1".into(),
            "---- tests::browser stdout ----\n\nthread 'tests::browser' panicked at x.rs:1:1:\nit broke\n\n".into(),
        );
    }
    q.check().await;
    assert_eq!(q.reruns_of(200), 1);
    q.scheduled_at("mq1", 20, "success", 2);
    q.check().await;

    let unreliable = q.events("ci_unreliable").await;
    assert_eq!(unreliable.len(), 1, "{unreliable:?}");
    assert_eq!(unreliable[0]["sha"], "mq1");
    assert_eq!(unreliable[0]["target"], "main (browser.yml)");
    assert_eq!(
        unreliable[0]["tests"],
        json!(["tests::browser"]),
        "{:?}",
        unreliable[0]
    );
    let told = q.threads("Orchestration").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains("scheduled browser.yml")
            && body.contains("tests::browser")
            && body.contains("mq1"),
        "{body}"
    );
}

#[tokio::test]
async fn a_red_mains_card_names_the_test_of_the_attempt_that_failed() {
    let q = queue_setup().await;
    q.main_run("failure", 1);
    {
        let mut f = q.forge.lock().unwrap();
        f.rerun_starts = true;
        f.job_logs.insert(
            "80:1".into(),
            "---- tests::adds_up stdout ----\n\nthread 'tests::adds_up' panicked at x.rs:1:1:\nit broke\n\n".into(),
        );
        f.job_logs.insert("80:2".into(), "Set up job\n".into());
    }
    q.check().await;
    assert_eq!(q.reruns(), 1);
    let cards = q.events("ci_card").await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(
        cards[0]["failures"][0]["test"], "tests::adds_up",
        "{cards:?}"
    );
}

/// The Work queue page's link: the run that holds the queue, followed as it goes on; the commit while none exists.
#[tokio::test]
async fn mains_ci_links_the_run_that_holds_the_queue() {
    let q = queue_setup().await;
    let jobs = |jobs: &[(&str, &str)]| {
        let of = |(i, (name, status)): (usize, &(&str, &str))| {
            json!({"id": 80 + i, "run_id": 8, "name": name, "status": status, "attempt": 1, "steps": [],
                    "html_url": format!("http://forge/o/r/actions/runs/8/jobs/{name}")})
        };
        let jobs = jobs.iter().enumerate().map(of).collect();
        q.forge.lock().unwrap().jobs.insert(8, jobs);
    };
    let link = async || {
        q.check().await;
        let last = q.events("base_ci").await.pop().unwrap();
        let url = last["url"].as_str().unwrap().to_owned();
        (
            last["state"].as_str().unwrap().to_owned(),
            url,
            last["run"] == true,
        )
    };
    let run = |state: &str, name: &str| {
        (
            state.to_owned(),
            format!("http://forge/o/r/actions/runs/8/jobs/{name}"),
            true,
        )
    };
    q.main_run("success", 1);
    q.check().await;

    // A new head with no run yet.
    q.main_at("mq2", 8, "waiting", 1);
    let runs = q.forge.lock().unwrap().runs.remove("mq2").unwrap();
    let (state, url, is_run) = link().await;
    assert_eq!((state.as_str(), is_run), ("pending", false));
    assert!(url.ends_with("/o/r/commit/mq2"), "{url}");

    // Its run, waiting, then going: still pending, each time at its own address.
    q.forge.lock().unwrap().runs.insert("mq2".into(), runs);
    jobs(&[("a", "waiting"), ("b", "waiting")]);
    assert_eq!(link().await, run("pending", "a"));
    jobs(&[("a", "waiting"), ("b", "running")]);
    assert_eq!(link().await, run("pending", "b"), "the one going first");
    let recorded = q.events("base_ci").await.len();
    q.check().await;
    assert_eq!(q.events("base_ci").await.len(), recorded, "nothing changed");
    // One red while another goes on: still pending, at the one going.
    jobs(&[("a", "failure"), ("b", "running")]);
    assert_eq!(link().await, run("pending", "b"));

    // Red: the job that failed, not the cancelled or the passed one.
    jobs(&[("a", "cancelled"), ("b", "success"), ("c", "failure")]);
    assert_eq!(link().await, run("failed", "c"));
}

#[tokio::test]
async fn a_red_main_is_rerun_once_then_a_fix_is_filed_once_for_the_reader_and_green_releases_the_queue()
 {
    let q = queue_setup().await;
    q.main_run("running", 1);
    q.check().await;
    assert_eq!(q.state().await, "pending");
    // A run whose jobs have no address links the commit, and says so.
    let first = q.events("base_ci").await.remove(0);
    let url = first["url"].as_str().unwrap();
    assert!(url.ends_with("/o/r/commit/mq1"), "{first}");
    assert_eq!(first["run"], false, "{first}");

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
    assert_eq!(q.queued().await, [("waiting".to_owned(), true)]);
    let told = q.threads("Fix main's CI").await;
    assert_eq!(told.len(), 1, "{told:?}");
    let body = told[0]["messages"][0]["body"].as_str().unwrap();
    assert!(
        body.contains(&fix)
            && body.contains("Mark it ready for work and queue it to fix main's CI"),
        "{body}"
    );
    // Anvil's own ticket: automated and not groomed, created as Anvil's; the reader's Add refuses it until marked.
    let got =
        q.a.call("IssueService/GetIssue", json!({ "id": fix }))
            .await;
    assert_eq!(
        (
            &got["issue"]["automated"],
            &got["issue"]["ready"],
            &got["issue"]["groomed"]
        ),
        (&json!(true), &Value::Null, &Value::Null),
        "{got}"
    );
    let created = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "created")
        .unwrap();
    assert_eq!(
        (&created["actor"], &created["actorRef"]),
        (&json!("system"), &json!("anvil"))
    );
    let refused =
        q.a.refused(
            "WorkService/AddWork",
            json!({ "issueId": fix, "next": true, "oneShot": true }),
        )
        .await;
    assert!(
        refused.contains("isn't marked ready for work, and only the reader grooms an issue"),
        "{refused}"
    );
    assert_eq!(q.queued().await, [("waiting".to_owned(), true)]);
    // Marked ready and queued by the reader, it joins the queue, its row still marked automated.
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
    let mut work = stream(&q.a.base, "WorkService/WatchWork", json!({})).await;
    let list = work.recv().await.unwrap_or_default();
    let row = list["repositories"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| r["items"].as_array().cloned().unwrap_or_default())
        .find(|i| i["issueId"] == json!(fix))
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(row["automated"], json!(true), "{row}");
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
async fn a_head_no_workflow_runs_on_reads_none_after_a_few_passes() {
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
    assert_eq!(q.state().await, "none", "no run came: none is pending");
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

/// A ticket closed or deferred is never filed again at its red commit; a new red commit after a close files a new one.
#[tokio::test]
async fn a_closed_or_deferred_ticket_is_never_filed_again_at_its_commit() {
    for end in ["closed", "deferred"] {
        let q = queue_setup().await;
        q.no_reruns();
        q.main_run("failure", 1);
        q.check().await;
        let first = q.fixes().await;
        assert_eq!(first.len(), 1, "{end}");
        match end {
            "closed" => {
                sqlx::query("UPDATE issues SET state = 'closed' WHERE id = ?")
                    .bind(&first[0])
                    .execute(&q.a.actors.pool)
                    .await
                    .unwrap();
            }
            _ => q.decide(&first[0], "defer").await,
        }
        q.check().await;
        q.check().await;
        assert_eq!(q.fixes().await, first, "{end}: none filed again at mq1");
        if end == "closed" {
            q.main_at("mq2", 9, "failure", 1);
            q.check().await;
            let now = q.fixes().await;
            assert_eq!(now.len(), 2, "{now:?}");
            assert_ne!(now[1], first[0], "a new ticket at mq2");
        }
    }
}

/// While its ticket is open and not deferred, a new red commit comments on it (naming the commit and its failing
/// jobs) instead of filing a second ticket, and the inbox hears nothing new.
#[tokio::test]
async fn a_new_red_commit_comments_on_the_open_ticket() {
    let q = queue_setup().await;
    q.no_reruns();
    q.main_run("failure", 1);
    q.check().await;
    q.decide(&q.fixes().await[0], "block").await;
    q.main_at("mq2", 9, "failure", 1);
    q.check().await;
    q.check().await;
    let fixes = q.fixes().await;
    assert_eq!(fixes.len(), 2, "{fixes:?}");
    assert_eq!(fixes[0], fixes[1], "the same ticket at mq2");
    assert_eq!(q.events("base_fix").await[1]["sha"], "mq2");
    assert_eq!(q.threads("Fix main's CI").await.len(), 1);
    let got =
        q.a.call("IssueService/GetIssue", json!({ "id": fixes[0] }))
            .await;
    let comments: Vec<&Value> = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "comment")
        .collect();
    assert_eq!(comments.len(), 1, "{got}");
    assert_eq!(
        (&comments[0]["actor"], &comments[0]["actorRef"]),
        (&json!("system"), &json!("anvil"))
    );
    let body = comments[0]["toJson"].as_str().unwrap();
    assert!(body.contains("mq2") && body.contains("- test"), "{body}");
}

/// The comment goes to any open, undeferred ticket of the branch, not only the last one filed: a deferred ticket
/// blocked again takes a new red commit after a later ticket closed.
#[tokio::test]
async fn a_new_red_commit_comments_on_an_earlier_open_ticket() {
    let q = queue_setup().await;
    q.no_reruns();
    q.main_run("failure", 1);
    q.check().await;
    let first = q.fixes().await[0].clone();
    q.decide(&first, "defer").await;
    q.main_at("mq2", 9, "failure", 1);
    q.check().await;
    let second = q.fixes().await[1].clone();
    assert_ne!(second, first);
    sqlx::query("UPDATE issues SET state = 'closed' WHERE id = ?")
        .bind(&second)
        .execute(&q.a.actors.pool)
        .await
        .unwrap();
    q.decide(&first, "block").await;
    q.main_at("mq3", 10, "failure", 1);
    q.forge.lock().unwrap().refuse.insert(
        "POST /api/v1/repos/o/r/actions/jobs/100/rerun".into(),
        (404, "not found".into()),
    );
    q.check().await;
    let fixes = q.fixes().await;
    assert_eq!(fixes.len(), 3, "{fixes:?}");
    assert_eq!(fixes[2], first, "commented on the open one, none filed");
    let got =
        q.a.call("IssueService/GetIssue", json!({ "id": first }))
            .await;
    assert!(got["events"].to_string().contains("mq3"), "{got}");
}

/// After a defer, a new red commit files a new ticket.
#[tokio::test]
async fn after_a_defer_a_new_red_commit_files_a_new_ticket() {
    let q = queue_setup().await;
    q.no_reruns();
    q.main_run("failure", 1);
    q.check().await;
    let first = q.fixes().await;
    q.decide(&first[0], "defer").await;
    q.main_at("mq2", 9, "failure", 1);
    q.check().await;
    let now = q.fixes().await;
    assert_eq!(now.len(), 2, "{now:?}");
    assert_ne!(now[1], first[0]);
}

/// "Fix main's CI" waits while main is red, also over a new red run, and closes once main is green.
#[tokio::test]
async fn settled_when_main_is_green() {
    let q = queue_setup().await;
    q.no_reruns();
    q.main_run("failure", 1);
    q.check().await;
    let told = async || q.threads("Fix main's CI").await;
    assert_eq!(told().await[0]["waiting"], true);
    q.main_run("running", 2);
    q.check().await;
    q.main_run("failure", 2);
    q.check().await;
    // The close follows the event at once: half a second is ample.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(told().await[0]["closed"].is_null());
    q.main_run("success", 3);
    q.check().await;
    let closed = async {
        while told().await[0]["closed"] != true {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), closed)
        .await
        .expect("the notice never closed");
}

/// A run a schedule started holds nothing: main passed is passed while it still runs. A push's run after a red one holds.
#[tokio::test]
async fn a_scheduled_run_pending_holds_nothing() {
    let q = queue_setup().await;
    q.main_run("failure", 1);
    q.check().await;
    q.main_run("running", 2);
    q.scheduled_at("mq1", 20, "running", 1);
    q.check().await;
    assert_eq!(q.state().await, "pending", "main's own run");
    q.status_is("Waiting for main's CI (pending)").await;

    q.main_run("success", 2);
    q.scheduled_at("mq1", 20, "running", 1);
    q.check().await;
    assert_eq!(q.state().await, "passed", "only the scheduled run is left");
    // The head goes on to its next need: an agent (none is set here).
    q.status_is("No free agent: the pool has no agents").await;
}

/// Red, a scheduled run is rerun once, shown and ticketed as main's is, and holds nothing. Its ticket is no red
/// main's: queued it doesn't pass main's hold, and deferred it lifts none.
#[tokio::test]
async fn a_scheduled_run_red_is_ticketed_and_holds_nothing() {
    let q = queue_setup().await;
    q.main_run("success", 1);
    q.scheduled_at("mq1", 20, "failure", 1);
    q.check().await;
    q.check().await;
    assert_eq!(q.reruns_of(200), 1);
    assert!(q.fixes().await.is_empty());
    assert_eq!(q.scheduled_card().await["result"], "failed");

    q.scheduled_at("mq1", 20, "failure", 2);
    q.check().await;
    q.check().await;
    assert_eq!(q.reruns_of(200), 1, "once per commit");
    let fixes = q.fixes().await;
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    assert_eq!(q.state().await, "passed");
    let (title, body): (String, String) =
        sqlx::query_as("SELECT title, body FROM issues WHERE id = ?")
            .bind(&fixes[0])
            .fetch_one(&q.a.actors.pool)
            .await
            .unwrap();
    assert_eq!(title, "Fix main's scheduled browser.yml at mq1");
    assert!(
        body.contains("It doesn't hold the work queue.") && body.contains("- browser"),
        "{body}"
    );

    // Main holds at the same commit, the scheduled ticket queued: it isn't main's fix.
    q.a.call(
        "IssueService/SetIssueReady",
        json!({ "id": fixes[0], "ready": true }),
    )
    .await;
    q.a.call(
        "WorkService/AddWork",
        json!({ "issueId": fixes[0], "next": true, "oneShot": true }),
    )
    .await;
    q.no_reruns();
    q.main_run("failure", 2);
    q.check().await;
    q.status_is("Waiting for main's CI (failed)").await;
    // Deferring the scheduled ticket lifts nothing, also while main's next run goes on.
    q.decide(&fixes[0], "defer").await;
    q.main_run("running", 3);
    q.check().await;
    q.status_is("Waiting for main's CI (pending)").await;
}

/// Main moves on while a scheduled run is pending: the run's red result is still rerun, shown and ticketed, at the
/// commit it ran at.
#[tokio::test]
async fn a_scheduled_run_red_after_main_moved_on_is_reported_at_its_commit() {
    let q = queue_setup().await;
    q.main_run("success", 1);
    q.scheduled_at("mq1", 20, "running", 1);
    q.check().await;
    q.main_at("mq2", 21, "success", 1);
    q.check().await;
    assert_eq!(q.scheduled_card().await, Value::Null, "still running");

    q.scheduled_at("mq1", 20, "failure", 1);
    q.check().await;
    assert_eq!(q.reruns_of(200), 1);
    q.scheduled_at("mq1", 20, "failure", 2);
    q.check().await;
    q.check().await;
    let card = q.scheduled_card().await;
    assert_eq!(
        (&card["result"], &card["sha"]),
        (&json!("failed"), &json!("mq1"))
    );
    let fixes = q.events("base_fix").await;
    assert_eq!(fixes.len(), 1, "{fixes:?}");
    assert_eq!(fixes[0]["sha"], "mq1");
    let title: String = sqlx::query_scalar("SELECT title FROM issues WHERE id = ?")
        .bind(fixes[0]["issue"].as_str())
        .fetch_one(&q.a.actors.pool)
        .await
        .unwrap();
    assert_eq!(title, "Fix main's scheduled browser.yml at mq1");
    assert_eq!(q.state().await, "passed", "main at mq2");
}

/// A red scheduled run's card and notice outlast a passing push, and its run leaving the list; a later scheduled run
/// that passes clears both.
#[tokio::test]
async fn a_red_scheduled_run_stays_until_a_later_scheduled_run_passes() {
    let q = queue_setup().await;
    q.forge.lock().unwrap().refuse.insert(
        "POST /api/v1/repos/o/r/actions/jobs/200/rerun".into(),
        (404, "not found".into()),
    );
    let file = "main:.forgejo/workflows/browser.yml";
    q.forge
        .lock()
        .unwrap()
        .files
        .insert(file.into(), "on: schedule".into());
    q.main_run("success", 1);
    q.scheduled_at("mq1", 20, "failure", 1);
    q.check().await;
    let told = async || q.threads("Fix main's scheduled browser.yml").await;
    assert_eq!(told().await.len(), 1);

    q.main_at("mq2", 21, "running", 1);
    q.check().await;
    q.main_at("mq2", 21, "success", 1);
    q.check().await;
    q.forge.lock().unwrap().runs.remove("mq1");
    q.check().await;
    assert_eq!(q.state().await, "passed");
    // The close follows the event at once: half a second is ample.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(told().await[0]["closed"].is_null());
    assert_eq!(q.scheduled_card().await["result"], "failed");

    q.scheduled_at("mq2", 22, "success", 1);
    q.check().await;
    assert_eq!(q.scheduled_card().await["result"], "passed");
    let closed = async {
        while told().await[0]["closed"] != true {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), closed)
        .await
        .expect("the notice never closed");
}

/// A red scheduled workflow deleted from the branch can't pass any more: its card goes once its runs left the list.
#[tokio::test]
async fn a_deleted_scheduled_workflows_red_card_goes() {
    let q = queue_setup().await;
    q.main_run("success", 1);
    q.scheduled_at("mq1", 20, "failure", 1);
    q.check().await;
    assert_eq!(q.scheduled_card().await["result"], "failed");
    q.main_run("success", 1);
    q.check().await;
    assert_eq!(q.scheduled_card().await["result"], "gone");
}
