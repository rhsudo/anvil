//! The Checks tab through Anvil's API against the mock Forgejo: the head's Actions jobs (with steps) and other
//! statuses, superseded runs, and job logs stored in SQLite (plan.md G5): fetched once, kept per attempt across a
//! rerun, never stored while running, refused over the configured cap, pruned to the limits (30 days and 500 MB until the reader sets others).

use crate::support;

use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const HEAD: &str = "headchecks";

fn run(id: i64, workflow: &str) -> Value {
    json!({"id": id, "index_in_repo": id - 100, "workflow_id": workflow, "event": "pull_request",
           "title": "Fix it", "commit_sha": HEAD, "html_url": format!("https://forge/o/r/actions/runs/{}", id - 100)})
}

fn job(id: i64, run: i64, name: &str, status: &str, attempt: i64) -> Value {
    json!({"id": id, "run_id": run, "name": name, "status": status, "attempt": attempt,
    "html_url": format!("https://forge/o/r/actions/runs/{}/jobs/0/attempt/{attempt}", run - 100),
    "steps": [
        {"number": 0, "name": "Set up job", "status": "success",
         "started": "2026-11-16T10:00:00Z", "stopped": "2026-11-16T10:00:02Z"},
        {"number": 1, "name": "cargo test", "status": status,
         "started": "2026-11-16T10:00:02Z", "stopped": "2026-11-16T10:01:02Z"},
    ]})
}

/// Run 201 (pr.yml) was re-triggered as 202; 202's `test` failed and `lint` passed. An external status and the
/// Actions statuses Forgejo writes for each job.
fn publish(forge: &Shared, base: &str) {
    let mut f = forge.lock().unwrap();
    f.prs = vec![pr(base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", HEAD)];
    f.runs
        .insert(HEAD.into(), vec![run(202, "pr.yml"), run(201, "pr.yml")]);
    f.jobs.insert(201, vec![job(11, 201, "test", "failure", 1)]);
    f.jobs.insert(
        202,
        vec![
            job(21, 202, "test", "failure", 1),
            job(22, 202, "lint", "success", 1),
        ],
    );
    f.statuses.insert(
        HEAD.into(),
        vec![
            json!({"id": 3, "context": "deploy/preview", "status": "success", "target_url": "https://preview.example/1",
                   "description": "Deployed", "created_at": "2026-11-16T10:02:00Z"}),
            json!({"id": 2, "context": "pr / test (pull_request)", "status": "failure",
                   "target_url": "/o/r/actions/runs/102/jobs/0", "description": "Failing after 1m"}),
            json!({"id": 1, "context": "deploy/preview", "status": "pending", "target_url": "https://preview.example/1"}),
        ],
    );
    // Job 21's log by step; job 11's whole (an older run's).
    f.job_logs.insert("21:1:0".into(), "set up\n".into());
    f.job_logs.insert(
        "21:1:1".into(),
        "\u{1b}[31merror\u{1b}[0m: test failed\n".into(),
    );
    f.job_logs
        .insert("11:1".into(), "an older failure\n".into());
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

fn names(list: &Value) -> Vec<String> {
    list.as_array()
        .map(|l| {
            l.iter()
                .map(|c| c["id"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

async fn log(a: &Anvil, job: i64, attempt: u32) -> Value {
    a.call(
        "PrService/GetJobLog",
        json!({"pr": pr_ref(), "jobId": job, "attempt": attempt}),
    )
    .await
}

fn log_reads(forge: &Shared) -> usize {
    forge
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.ends_with("/logs"))
        .count()
}

#[tokio::test]
async fn the_heads_checks_list_attention_first_with_superseded_runs_apart() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;

    let c = a.call("PrService/GetChecks", json!({"pr": pr_ref()})).await;
    // Attention first, then by name within a group (the donor's orderedChecks).
    assert_eq!(names(&c["checks"]), ["job:21", "status:3", "job:22"], "{c}");
    assert_eq!(names(&c["superseded"]), ["job:11"]);
    assert_eq!(c["summary"], "1 check needs attention");
    assert_eq!(c["attention"], 1);
    // The tab's count: two of the three deciding checks passed.
    assert_eq!(c["tally"], "2/3", "{c}");
    let failed = &c["checks"][0];
    assert_eq!(failed["group"], "attention");
    assert_eq!(failed["label"], "Failed");
    assert_eq!(failed["duration"], "1m 2s");
    assert_eq!(failed["steps"][1]["name"], "cargo test");
    assert_eq!(failed["steps"][1]["group"], "attention");
    assert_eq!(
        failed["url"],
        "https://forge/o/r/actions/runs/102/jobs/0/attempt/1"
    );
    // The external status at its latest state; Forgejo's own job statuses are not listed twice.
    assert_eq!(c["checks"][1]["label"], "Passed");
    assert_eq!(c["checks"][1]["description"], "Deployed");
}

/// A check's word on running again: `Ok`, or why not.
fn again(list: &Value, id: &str) -> Result<(), String> {
    let c = list
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap();
    match c["canRerun"] == true {
        true => {
            assert!(c.get("noRerun").is_none(), "{c}");
            Ok(())
        }
        false => Err(c["noRerun"].as_str().unwrap().to_owned()),
    }
}

async fn checks(a: &Anvil) -> Value {
    a.call("PrService/GetChecks", json!({"pr": pr_ref()})).await
}

fn list_reads(forge: &Shared) -> usize {
    let f = forge.lock().unwrap();
    let reads = |of: &str| f.calls.iter().filter(|c| *c == of).count();
    assert_eq!(reads("/swagger.v1.json with the token"), 0);
    reads("/swagger.v1.json")
}

/// The list of API calls of a Forgejo that can run a job again, or can't.
fn serves(rerun: bool) -> Option<Value> {
    let mut paths = json!({"/repos/{owner}/{repo}/actions/jobs/{job_id}": {"get": {}}});
    if rerun {
        paths["/repos/{owner}/{repo}/actions/jobs/{job_id}/rerun"] = json!({"post": {}});
    }
    Some(json!({"swagger": "2.0", "paths": paths}))
}

const RERUN: &str = "POST /api/v1/repos/o/r/actions/jobs/21/rerun";

fn reruns(forge: &Shared) -> usize {
    let f = forge.lock().unwrap();
    f.writes.iter().filter(|(c, _)| c == RERUN).count()
}

fn job_ref(job: i64) -> Value {
    json!({"pr": pr_ref(), "jobId": job})
}

#[tokio::test]
async fn each_check_says_whether_it_can_run_again_and_why_not() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    forge.lock().unwrap().api_list = serves(true);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;

    let c = checks(&a).await;
    assert_eq!(again(&c["checks"], "job:21"), Ok(()));
    let why = |list: &str, id: &str| again(&c[list], id).unwrap_err();
    assert_eq!(
        why("checks", "job:22"),
        "Only a failed check can run again."
    );
    assert!(why("checks", "status:3").starts_with("Another service reported"));
    assert_eq!(
        why("superseded", "job:11"),
        "A newer run replaced this one."
    );

    // The list of API calls is read once, for all of them.
    checks(&a).await;
    assert_eq!(list_reads(&forge), 1);
    assert_eq!(reruns(&forge), 0, "nothing was tried");
}

#[tokio::test]
async fn a_forgejo_without_the_call_offers_no_rerun_until_the_next_sign_in() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    forge.lock().unwrap().api_list = serves(false);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;

    let no = "This Forgejo's API can't run a job again.";
    let c = checks(&a).await;
    assert_eq!(again(&c["checks"], "job:21"), Err(no.into()));
    let said = a.refused("PrService/RerunCheck", job_ref(21)).await;
    assert_eq!(said, no);
    assert_eq!(reruns(&forge), 0, "refused without trying");

    // It was upgraded: a new sign-in reads the list again.
    forge.lock().unwrap().api_list = serves(true);
    a.call("AuthService/ClearToken", json!({})).await;
    a.refused("PrService/GetChecks", json!({"pr": pr_ref()}))
        .await;
    a.sign_in(&base).await;
    let c = checks(&a).await;
    assert_eq!(again(&c["checks"], "job:21"), Ok(()));
}

#[tokio::test]
async fn an_unreadable_list_leaves_the_button_until_the_rerun_is_refused() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let refuse = |status: u16| {
        let mut f = forge.lock().unwrap();
        f.refuse.insert(RERUN.into(), (status, "no".into()));
    };

    // A page instead of the list (a sign-in form, say) is no list either.
    forge.lock().unwrap().api_list = Some(json!("Sign in"));
    assert_eq!(again(&checks(&a).await["checks"], "job:21"), Ok(()));

    // A server's error says nothing about the job: it can be tried again.
    refuse(502);
    a.refused("PrService/RerunCheck", job_ref(21)).await;
    assert_eq!(again(&checks(&a).await["checks"], "job:21"), Ok(()));

    refuse(404);
    let said = a.refused("PrService/RerunCheck", job_ref(21)).await;
    assert!(
        said.starts_with("This Forgejo can't run this job again"),
        "{said}"
    );
    assert_eq!(
        again(&checks(&a).await["checks"], "job:21"),
        Err(said.clone())
    );
    assert_eq!(a.refused("PrService/RerunCheck", job_ref(21)).await, said);
    assert_eq!(reruns(&forge), 2, "not asked again");

    // Its next attempt failed too (run again on Forgejo's page): that one can be tried.
    forge.lock().unwrap().jobs.get_mut(&202).unwrap()[0]["attempt"] = json!(2);
    assert_eq!(again(&checks(&a).await["checks"], "job:21"), Ok(()));
    refuse(403);
    let said = a.refused("PrService/RerunCheck", job_ref(21)).await;
    assert!(said.contains("write access to o/r"), "{said}");
}

#[tokio::test]
async fn a_failed_job_runs_again_once_and_no_other_does() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    {
        let mut f = forge.lock().unwrap();
        f.rerun_starts = true;
        f.jobs
            .insert(999, vec![job(99, 999, "other", "failure", 1)]);
    }
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;

    // Passed, of an older run, of another pull request, and no job at all (a status has none).
    let refused = |job: i64| a.refused("PrService/RerunCheck", job_ref(job));
    assert_eq!(refused(22).await, "Only a failed check can run again.");
    assert_eq!(refused(11).await, "A newer run replaced this one.");
    for job in [99, 0] {
        let said = refused(job).await;
        assert_eq!(said, "This job is not one of this pull request's checks.");
    }

    a.call("PrService/RerunCheck", job_ref(21)).await;
    let c = checks(&a).await;
    assert_eq!(c["checks"][0]["id"], "job:21");
    assert_eq!(c["checks"][0]["group"], "running");
    assert_eq!(c["checks"][0]["attempt"], 2);
    // A second tap finds it running.
    assert_eq!(refused(21).await, "Only a failed check can run again.");
    let f = forge.lock().unwrap();
    let asked = f.writes.iter().filter(|(c, _)| c.ends_with("/rerun"));
    assert_eq!(asked.count(), 1);
}

#[tokio::test]
async fn a_completed_jobs_log_is_fetched_once_then_read_from_sqlite() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;

    let first = log(&a, 21, 1).await;
    assert_eq!(first["steps"][0]["text"], "set up\n");
    assert_eq!(
        first["steps"][1]["text"], "error: test failed\n",
        "ANSI codes stripped"
    );
    assert!(first.get("stored").is_none(), "read from Forgejo: {first}");
    assert_eq!(log_reads(&forge), 2, "one read per step");

    // Stored as one log, split back into its steps.
    let second = log(&a, 21, 1).await;
    assert_eq!(second["stored"], true);
    assert_eq!(second["steps"], first["steps"]);
    assert_eq!(log_reads(&forge), 2, "not fetched again");

    // It survives a restart: the store is SQLite.
    drop(a);
    let a = ready(&base, &dir.path().join("a.db")).await;
    assert_eq!(log(&a, 21, 1).await["stored"], true);
    assert_eq!(log_reads(&forge), 2);
}

#[tokio::test]
async fn a_rerun_keeps_the_earlier_attempts_log() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    log(&a, 21, 1).await;

    // Forgejo reruns job 21 in place: attempt 2 is running.
    {
        let mut f = forge.lock().unwrap();
        f.jobs.insert(
            202,
            vec![
                job(21, 202, "test", "running", 2),
                job(22, 202, "lint", "success", 1),
            ],
        );
        f.job_logs.insert("21:2:0".into(), "set up\n".into());
        f.job_logs.insert("21:2:1".into(), "rerunning…\n".into());
    }
    let live = log(&a, 21, 2).await;
    assert_eq!(live["live"], true);
    assert_eq!(live["steps"][1]["text"], "rerunning…\n");
    let again = log(&a, 21, 2).await;
    assert!(
        again.get("stored").is_none(),
        "a running job's log is never stored"
    );

    let earlier = log(&a, 21, 1).await;
    assert_eq!(earlier["stored"], true);
    assert_eq!(earlier["steps"][1]["text"], "error: test failed\n");
}

#[tokio::test]
async fn a_log_over_the_cap_is_refused_and_not_stored() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    forge
        .lock()
        .unwrap()
        .job_logs
        .insert("21:1:1".into(), "x".repeat(1024 * 1024 + 1));
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({"settings": {"forgejoBaseUrl": base, "prInactivityDays": 30, "jobLogs": {"maxTotalMb": 1}}}),
    )
    .await;

    let r = log(&a, 21, 1).await;
    assert_eq!(
        r["refused"],
        "This log is 2 MB, over the 1 MB kept for job logs. Open it in Forgejo."
    );
    assert!(r.get("text").is_none() && r.get("steps").is_none());
    log(&a, 21, 1).await;
    assert_eq!(
        log_reads(&forge),
        4,
        "nothing was stored, so it is fetched again"
    );
}

#[tokio::test]
async fn a_job_outside_the_prs_runs_is_refused() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    forge
        .lock()
        .unwrap()
        .jobs
        .insert(999, vec![job(99, 999, "other", "success", 1)]);
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let (status, body) = call(
        &a.base,
        "PrService/GetJobLog",
        json!({"pr": pr_ref(), "jobId": 99, "attempt": 1}),
    )
    .await;
    assert_ne!(status, 200, "{body}");
    assert_eq!(log_reads(&forge), 0);

    // Stored already (say, under another account): still refused, the store is no way around the check.
    let pool = anvil_server::open_db(&dir.path().join("a.db"))
        .await
        .unwrap();
    let log = anvil_server::forgejo::job_logs::Log {
        text: b"secret\n".to_vec(),
        steps: vec![],
    };
    anvil_server::forgejo::job_logs::store(&pool, "o/r", 99, 1, &log, Default::default(), NOW)
        .await
        .unwrap();
    let (status, body) = call(
        &a.base,
        "PrService/GetJobLog",
        json!({"pr": pr_ref(), "jobId": 99, "attempt": 1}),
    )
    .await;
    assert_ne!(status, 200, "{body}");
    assert!(!body.to_string().contains("secret"));
}

#[tokio::test]
async fn a_queued_job_has_no_log_yet_and_is_not_an_error() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    // No runner has picked job 23 up: Forgejo omits its steps and has no log (404).
    {
        let mut f = forge.lock().unwrap();
        let mut queued = job(23, 202, "build", "waiting", 1);
        queued.as_object_mut().unwrap().remove("steps");
        f.jobs.get_mut(&202).unwrap().push(queued);
    }
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let (status, body) = call(
        &a.base,
        "PrService/GetJobLog",
        json!({"pr": pr_ref(), "jobId": 23, "attempt": 1}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["live"], true);
    assert!(body.get("text").is_none() && body.get("steps").is_none());
    assert_eq!(log_reads(&forge), 0, "Forgejo has no log to read");
}

#[tokio::test]
async fn a_running_jobs_log_streams_by_step_until_it_completes_and_is_stored() {
    let (base, forge) = start().await;
    publish(&forge, &base);
    // Job 21 is running: step 0 is done, step 1 is writing.
    {
        let mut f = forge.lock().unwrap();
        let mut running = job(21, 202, "test", "running", 1);
        running["steps"][0]["status"] = json!("success");
        f.jobs
            .insert(202, vec![running, job(22, 202, "lint", "success", 1)]);
        f.job_logs.insert("21:1:1".into(), "compiling\n".into());
    }
    let dir = tempfile::tempdir().unwrap();
    let a = ready(&base, &dir.path().join("a.db")).await;
    let mut rx = stream(
        &a.base,
        "PrService/WatchJobLog",
        json!({"pr": pr_ref(), "jobId": 21, "attempt": 1}),
    )
    .await;

    let first = rx.recv().await.unwrap();
    let steps = &first["log"]["steps"];
    assert_eq!(first["log"]["live"], true, "{first}");
    assert_eq!(steps[0]["text"], "set up\n");
    assert_eq!(steps[0]["done"], true);
    assert_eq!(steps[1]["text"], "compiling\n");

    // The running step grows: only it is sent, and the finished step is not read again.
    let reads = log_reads(&forge);
    forge
        .lock()
        .unwrap()
        .job_logs
        .insert("21:1:1".into(), "compiling\nrunning tests\n".into());
    let grown = rx.recv().await.unwrap();
    let steps = grown["log"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1, "{grown}");
    assert_eq!(steps[0]["text"], "compiling\nrunning tests\n");
    assert!(
        log_reads(&forge) - reads <= 2,
        "only step 1 is read on each pass"
    );

    // It completes: the whole log is stored, sent once more, and the stream ends.
    {
        let mut f = forge.lock().unwrap();
        f.jobs.insert(
            202,
            vec![
                job(21, 202, "test", "failure", 1),
                job(22, 202, "lint", "success", 1),
            ],
        );
        f.job_logs
            .insert("21:1:1".into(), "compiling\nrunning tests\nfailed\n".into());
    }
    let last = rx.recv().await.unwrap();
    assert!(last["log"].get("live").is_none(), "{last}");
    assert_eq!(
        last["log"]["steps"][1]["text"],
        "compiling\nrunning tests\nfailed\n"
    );
    assert!(rx.recv().await.is_none(), "the stream ends");
    assert_eq!(log(&a, 21, 1).await["stored"], true);
}

/// Never saved, the limits are 30 days and 500 MB; an explicit 0/0 keeps everything. Migration 0088 clears only a 0/0
/// saved before there was a default.
#[tokio::test]
async fn job_logs_have_a_default_limit_and_an_explicit_zero_keeps_all() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let (now, _) = clock(NOW);
    let a = anvil(&db, now).await;
    let limits = || async {
        let s = a.call("SettingsService/GetSettings", json!({})).await;
        s["settings"]["jobLogs"].clone()
    };
    let default = json!({"maxAgeDays": 30, "maxTotalMb": 500});
    assert_eq!(limits().await, default);

    let save = |days: u32| {
        a.call(
            "SettingsService/UpdateSettings",
            json!({"settings": {"prInactivityDays": 30, "jobLogs": {"maxAgeDays": days, "maxTotalMb": 0}}}),
        )
    };
    let pool = anvil_server::open_db(&db).await.unwrap();
    let migrate = || async {
        sqlx::raw_sql(include_str!("../../migrations/0088_job_log_limits.sql"))
            .execute(&pool)
            .await
            .unwrap();
    };
    save(0).await;
    assert_eq!(limits().await, json!({}), "0/0 keeps every log");
    migrate().await;
    assert_eq!(limits().await, default);

    save(7).await;
    migrate().await;
    assert_eq!(limits().await, json!({"maxAgeDays": 7}));
}

mod pruning {
    use anvil_server::forgejo::job_logs::{Limits, Log, Stored, prune, read, store};

    fn log(text: &[u8]) -> Log {
        Log {
            text: text.to_vec(),
            steps: vec![],
        }
    }

    const DAY: i64 = 24 * 60 * 60 * 1000;
    const MB: usize = 1024 * 1024;

    async fn pool(dir: &std::path::Path) -> sqlx::SqlitePool {
        anvil_server::open_db(&dir.join("p.db")).await.unwrap()
    }

    #[tokio::test]
    async fn without_limits_every_log_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = pool(dir.path()).await;
        let none = Limits::default();
        store(&p, "o/r", 1, 1, &log(b"old"), none, 0).await.unwrap();
        store(&p, "o/r", 2, 1, &log(&vec![b'x'; 3 * MB]), none, 400 * DAY)
            .await
            .unwrap();
        prune(&p, none, 1000 * DAY).await.unwrap();
        assert_eq!(
            read(&p, "o/r", 1, 1).await.unwrap().map(|l| l.text),
            Some(b"old".to_vec())
        );
        assert!(read(&p, "o/r", 2, 1).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn age_and_size_limits_drop_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let p = pool(dir.path()).await;
        let age = Limits {
            max_age_days: 7,
            max_total_mb: 0,
        };
        store(&p, "o/r", 1, 1, &log(b"a"), age, 0).await.unwrap();
        store(&p, "o/r", 2, 1, &log(b"b"), age, 10 * DAY)
            .await
            .unwrap();
        assert!(
            read(&p, "o/r", 1, 1).await.unwrap().is_none(),
            "older than 7 days"
        );
        assert!(read(&p, "o/r", 2, 1).await.unwrap().is_some());

        let size = Limits {
            max_age_days: 0,
            max_total_mb: 2,
        };
        let half = vec![b'y'; MB];
        for (job, at) in [(3, 11), (4, 12), (5, 13)] {
            assert_eq!(
                store(&p, "o/r", job, 1, &log(&half), size, at * DAY)
                    .await
                    .unwrap(),
                Stored::Kept
            );
        }
        assert!(
            read(&p, "o/r", 3, 1).await.unwrap().is_none(),
            "the oldest goes first"
        );
        assert!(read(&p, "o/r", 4, 1).await.unwrap().is_some());
        assert!(read(&p, "o/r", 5, 1).await.unwrap().is_some());
    }
}
