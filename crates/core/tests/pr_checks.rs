//! Ported from the donor's `tests/pr-checks.test.ts`, `tests/superseded-checks.test.ts` and
//! `tests/check-run-details.test.ts`, on Forgejo's data: Actions runs and jobs (with steps) and commit statuses.
//!
//! Ported:
//! - pr-checks 232 "step timing advances only running steps…": `check_duration`.
//! - pr-checks 281 "all terminal attention states rank ahead…": `check_counts`, `ordered_checks`.
//! - pr-checks 294 "job logs use an unauthenticated bounded download and strip terminal escapes": the escape strip
//!   only; Anvil stores the whole log (plan.md G5), so there is no 2 MB cut and no download host.
//! - pr-checks 368 "compact check outcomes…": `check_summary`.
//! - superseded 46 "only the newest run of each workflow counts…": on runs re-triggered for one head.
//! - superseded 72 "re-run attempts: the newest… wins": Forgejo reruns a job in place, so the highest attempt wins.
//! - superseded 101 "same-name jobs in runs of different workflows or events all count".
//! - superseded 325 "superseded detection needs two runs of one workflow and event": `has_superseded_runs`.
//! - check-run-details 766 "waiting, pending and requested statuses show as queued": Forgejo's `waiting` and
//!   `blocked` jobs and steps.
//!
//! Dropped (the other host's API or the donor's services):
//! - pr-checks 133, 164, 177, 431, 445, 483, 512, 527: GraphQL and REST paging, requirement caches, head changes.
//! - pr-checks 192, 200, 554, 586, 605, 620, 673, 698, 707, 738: the detail cache, preloader and its SQLite rows.
//! - pr-checks 247 rerun guards and 377 bulk rerun plan: reruns are not in plan.md (ideas).
//! - pr-checks 273 log host allowlist, 334 in-memory log cache: Anvil reads logs from Forgejo's API and stores them.
//! - pr-checks 765 `sameChecksState`: a React render guard.
//! - superseded 122, 186, 209: the GraphQL snapshot, "outside Actions" wording, and readiness from the rollup
//!   (Anvil's readiness reads Forgejo's combined status, which already keeps only the latest status per context).
//! - check-run-details (all but 766): run queries, push access, preloads, REST fallback.
//! - merge-readiness.test.ts: ported in G2b.

use anvil_core::pr::checks::{
    CheckFilter, PrCheck, check_counts, check_duration, check_summary, check_tally, current_checks,
    from_forgejo_job, from_forgejo_status, has_superseded_runs, latest_scheduled, ordered_checks,
    strip_ansi,
};
use serde_json::{Value, json};

fn run(id: i64, workflow: &str, event: &str) -> Value {
    json!({"id": id, "index_in_repo": id - 200, "workflow_id": workflow, "event": event,
           "title": "a run", "html_url": format!("https://forge/o/r/actions/runs/{}", id - 200)})
}

fn job(id: i64, name: &str, status: &str, attempt: i64) -> Value {
    json!({"id": id, "name": name, "status": status, "attempt": attempt,
           "html_url": format!("https://forge/o/r/actions/runs/1/jobs/0/attempt/{attempt}"), "steps": []})
}

fn check(id: i64, name: &str, status: &str, run_: &Value) -> PrCheck {
    from_forgejo_job(&job(id, name, status, 1), run_)
}

fn ids(checks: &[PrCheck]) -> Vec<String> {
    checks.iter().map(|c| c.id.clone()).collect()
}

#[test]
fn durations_advance_only_while_running_and_stay_fixed_once_done() {
    let start = "2026-10-31T10:00:00Z";
    let now = chrono::DateTime::parse_from_rfc3339(start)
        .unwrap()
        .timestamp_millis()
        + 125_000;
    assert_eq!(
        check_duration("in_progress", Some(start), None, now),
        "2m 5s"
    );
    assert_eq!(
        check_duration("in_progress", Some(start), None, now + 1000),
        "2m 6s"
    );
    assert_eq!(
        check_duration("completed", Some(start), Some("2026-10-31T10:00:03Z"), now),
        "3s"
    );
    assert_eq!(
        check_duration("in_progress", Some(start), None, now + 3_600_000),
        "1h 2m 5s"
    );
    assert_eq!(check_duration("queued", Some(start), None, now), "");
    assert_eq!(check_duration("completed", Some(start), None, now), "");
    assert_eq!(
        check_duration("in_progress", Some("invalid"), None, now),
        ""
    );
    assert_eq!(
        check_duration("in_progress", Some("2026-11-01T00:00:00Z"), None, now),
        ""
    );
}

#[test]
fn attention_ranks_ahead_of_running_passed_and_skipped() {
    let r = run(500, "ci.yml", "pull_request");
    let checks: Vec<PrCheck> = ["success", "skipped", "failure", "cancelled", "running"]
        .iter()
        .enumerate()
        .map(|(i, s)| check(i as i64, &i.to_string(), s, &r))
        .collect();
    let counts = check_counts(&checks);
    assert_eq!(
        (
            counts.attention,
            counts.running,
            counts.passed,
            counts.skipped
        ),
        (2, 1, 1, 1)
    );
    let attention = ordered_checks(&checks, CheckFilter::Attention);
    assert_eq!(
        attention
            .iter()
            .map(|c| c.conclusion.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["failure", "cancelled"]
    );
    assert_eq!(
        ordered_checks(&checks, CheckFilter::All)[2].status,
        "in_progress"
    );
}

#[test]
fn terminal_escapes_are_stripped() {
    assert_eq!(
        strip_ansi("\u{1b}[31merror\u{1b}[0m: \u{1b}[1mboom\u{1b}[22m\r\n"),
        "error: boom\n"
    );
    assert_eq!(strip_ansi("plain"), "plain");
}

#[test]
fn compact_outcomes_never_make_skipped_look_failed() {
    let r = run(500, "ci.yml", "pull_request");
    let of = |states: &[&str]| -> Vec<PrCheck> {
        states
            .iter()
            .enumerate()
            .map(|(i, s)| check(i as i64, s, s, &r))
            .collect()
    };
    assert_eq!(
        check_summary(&of(&["success", "success", "skipped"])),
        "2 passed · 1 skipped"
    );
    assert_eq!(
        check_summary(&of(&["success", "failure"])),
        "1 check needs attention"
    );
    assert_eq!(
        check_summary(&of(&["failure", "cancelled"])),
        "2 checks need attention"
    );
    assert_eq!(
        check_summary(&of(&["running", "success"])),
        "1 running · 1 passed"
    );
    assert_eq!(check_summary(&[]), "No checks reported");
    // The tab's count: passed of the checks that decide, skipped ones left out.
    assert_eq!(check_tally(&of(&["success", "success", "skipped"])), "2/2");
    assert_eq!(check_tally(&of(&["running", "success", "failure"])), "1/3");
    assert_eq!(check_tally(&of(&["skipped"])), "");
    assert_eq!(check_tally(&[]), "");
}

#[test]
fn only_the_newest_run_of_a_workflow_and_event_counts() {
    // The workflow ran twice for the same head (re-triggered); the first round failed and was cancelled.
    let old = run(270, "pr.yml", "pull_request");
    let new = run(272, "pr.yml", "pull_request");
    let raw = vec![
        check(1, "checks", "failure", &old),
        check(2, "lint", "cancelled", &old),
        check(3, "checks", "success", &new),
        check(4, "lint", "success", &new),
    ];
    assert_eq!(check_counts(&raw).attention, 2);
    let (checks, superseded) = current_checks(raw.clone());
    assert_eq!(ids(&checks), ["job:3", "job:4"]);
    assert_eq!(ids(&superseded), ["job:1", "job:2"]);
    assert_eq!(check_counts(&checks).attention, 0);
    let (again, none) = current_checks(checks.clone());
    assert_eq!(again, checks, "a clean list is returned as is");
    assert!(none.is_empty());
}

/// A label that isn't Anvil's lists a run whose jobs are all skipped: what ran before still counts.
#[test]
fn a_skipped_run_hides_no_result() {
    let old = run(270, "pr.yml", "pull_request");
    let new = run(272, "pr.yml", "pull_request");
    for status in ["success", "failure", "running"] {
        let raw = vec![
            check(1, "checks", status, &old),
            check(2, "checks", "skipped", &new),
        ];
        let (checks, superseded) = current_checks(raw);
        assert_eq!(ids(&checks), ["job:1"], "{status}");
        assert_eq!(ids(&superseded), ["job:2"], "{status}");
    }
    // A newer run that ran one of its jobs counts, and one skipped alone is listed.
    let raw = vec![
        check(1, "checks", "failure", &old),
        check(2, "checks", "success", &new),
        check(3, "extra", "skipped", &new),
    ];
    assert_eq!(ids(&current_checks(raw).0), ["job:2", "job:3"]);
    let alone = vec![check(2, "checks", "skipped", &new)];
    assert_eq!(ids(&current_checks(alone).0), ["job:2"]);
}

#[test]
fn the_newest_attempt_of_a_job_wins_whatever_its_outcome() {
    let r = run(500, "ci.yml", "pull_request");
    let raw = vec![
        from_forgejo_job(&job(10, "Unit tests", "success", 1), &r),
        from_forgejo_job(&job(11, "Lint", "success", 1), &r),
        from_forgejo_job(&job(10, "Unit tests", "failure", 2), &r),
    ];
    let (checks, superseded) = current_checks(raw);
    assert_eq!(
        checks
            .iter()
            .map(|c| (c.name.as_str(), c.attempt))
            .collect::<Vec<_>>(),
        [("Lint", 1), ("Unit tests", 2)]
    );
    assert_eq!(superseded.len(), 1);
    assert_eq!(superseded[0].attempt, 1);
    assert_eq!(
        check_counts(&checks).attention,
        1,
        "a failed rerun is not hidden by the earlier pass"
    );
}

#[test]
fn same_name_jobs_of_other_workflows_or_events_all_count() {
    let status = from_forgejo_status(
        &json!({"id": 7, "context": "ci/legacy", "status": "failure",
        "target_url": "https://legacy.example/7", "description": "Broke"}),
        "https://forge",
        "o/r",
    )
    .unwrap();
    let checks = vec![
        check(
            1,
            "build (linux)",
            "failure",
            &run(700, "a.yml", "pull_request"),
        ),
        check(
            2,
            "build (linux)",
            "success",
            &run(701, "b.yml", "pull_request"),
        ),
        check(3, "build (linux)", "success", &run(702, "a.yml", "push")),
        check(
            4,
            "build (macos)",
            "success",
            &run(700, "a.yml", "pull_request"),
        ),
        status,
    ];
    let (current, superseded) = current_checks(checks.clone());
    assert_eq!(current.len(), checks.len(), "nothing is superseded");
    assert!(superseded.is_empty());
    let mut more = checks;
    more.push(check(
        8,
        "build (linux)",
        "success",
        &run(703, "a.yml", "pull_request"),
    ));
    let (_, superseded) = current_checks(more);
    assert_eq!(ids(&superseded), ["job:1", "job:4"]);
}

#[test]
fn superseded_runs_need_two_runs_of_one_workflow_and_event() {
    let runs = |list: &[(i64, &str, &str)]| -> Vec<Value> {
        list.iter().map(|(id, w, e)| run(*id, w, e)).collect()
    };
    assert!(!has_superseded_runs(&runs(&[
        (1, "a", "pull_request"),
        (2, "b", "pull_request"),
        (3, "a", "push")
    ])));
    assert!(!has_superseded_runs(&runs(&[
        (1, "a", "pull_request"),
        (1, "a", "pull_request")
    ])));
    assert!(has_superseded_runs(&runs(&[
        (1, "a", "pull_request"),
        (2, "a", "pull_request")
    ])));
}

#[test]
fn waiting_and_blocked_jobs_and_steps_show_as_queued() {
    let mut j = job(11, "Deploy", "waiting", 1);
    j["steps"] = json!([{"number": 0, "name": "Set up job", "status": "blocked"}]);
    let c = from_forgejo_job(&j, &run(500, "ci.yml", "push"));
    assert_eq!(c.status, "queued");
    assert_eq!(c.steps[0].status, "queued");
    assert_eq!(
        from_forgejo_job(&job(12, "x", "blocked", 1), &run(500, "ci.yml", "push")).status,
        "queued"
    );
}

#[test]
fn a_job_runs_from_its_first_step_to_its_last() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../server/tests/data/forgejo-action-job.json"
    ))
    .unwrap();
    let c = from_forgejo_job(&fixture, &run(274, "main.yml", "push"));
    assert_eq!(c.steps.len(), 6);
    assert_eq!(c.started_at.as_deref(), Some("2026-12-02T11:37:49-05:00"));
    assert_eq!(c.completed_at.as_deref(), Some("2026-12-02T11:40:32-05:00"));
    assert_eq!(
        check_duration(
            &c.status,
            c.started_at.as_deref(),
            c.completed_at.as_deref(),
            0
        ),
        "2m 43s"
    );
    assert_eq!(c.url, fixture["html_url"].as_str().unwrap());
}

#[test]
fn forgejos_run_list_and_step_less_job_list_map_to_a_check() {
    let runs: Value = serde_json::from_str(include_str!(
        "../../server/tests/data/forgejo-action-runs.json"
    ))
    .unwrap();
    let jobs: Value = serde_json::from_str(include_str!(
        "../../server/tests/data/forgejo-run-jobs.json"
    ))
    .unwrap();
    let run = &runs["workflow_runs"][0];
    // The run's job list is a bare array whose jobs carry no steps.
    let c = from_forgejo_job(&jobs[0], run);
    assert_eq!(
        (c.id.as_str(), c.workflow.as_str()),
        ("job:339", "main.yml")
    );
    assert_eq!(c.conclusion.as_deref(), Some("success"));
    assert!(c.steps.is_empty() && c.started_at.is_none());
    let r = c.run.unwrap();
    assert_eq!((r.id, r.event.as_str()), (274, "push"));
}

#[test]
fn actions_statuses_are_left_to_the_jobs_list() {
    let actions = json!({"id": 3, "context": "Checks (light) / checks (pull_request)", "status": "success",
        "target_url": "/o/r/actions/runs/64/jobs/0"});
    assert!(from_forgejo_status(&actions, "https://forge", "o/r").is_none());
    let pending =
        json!({"id": 4, "context": "deploy/preview", "status": "pending", "target_url": ""});
    let c = from_forgejo_status(&pending, "https://forge", "o/r").unwrap();
    assert_eq!(
        (c.status.as_str(), c.kind.as_str()),
        ("in_progress", "status")
    );
    let warning = json!({"id": 5, "context": "lint", "status": "warning", "target_url": ""});
    assert_eq!(
        from_forgejo_status(&warning, "https://forge", "o/r")
            .unwrap()
            .conclusion
            .as_deref(),
        Some("success"),
        "as the queue counts it (host::checks)"
    );
}

/// Forgejo's `event` is `push` on a scheduled run too: only `trigger_event` tells it from the push at its commit.
#[test]
fn a_scheduled_run_is_told_from_the_push_at_its_commit() {
    let at = |id: i64, workflow: &str, trigger: &str, sha: &str| {
        let mut r = run(id, workflow, "push");
        r["trigger_event"] = json!(trigger);
        r["commit_sha"] = json!(sha);
        r
    };
    let push = at(300, "main.yml", "push", "a");
    let cron = at(301, "main.yml", "schedule", "a");
    assert!(!has_superseded_runs(&[push.clone(), cron.clone()]));
    let (current, superseded) = current_checks(vec![
        check(1, "test", "success", &push),
        check(2, "test", "running", &cron),
    ]);
    assert_eq!(ids(&current), ["job:1", "job:2"]);
    assert!(superseded.is_empty());
    let events: Vec<&str> = current
        .iter()
        .map(|c| c.run.as_ref().unwrap().event.as_str())
        .collect();
    assert_eq!(events, ["push", "schedule"]);

    // The newest scheduled run of each workflow, in any order; pushes don't count.
    let runs = [
        push,
        at(303, "browser.yml", "schedule", "c"),
        cron,
        at(302, "browser.yml", "schedule", "b"),
        at(304, "browser.yml", "push", "d"),
    ];
    assert_eq!(
        latest_scheduled(&runs),
        [
            ("browser.yml".to_owned(), "c".to_owned()),
            ("main.yml".to_owned(), "a".to_owned())
        ]
    );
}
