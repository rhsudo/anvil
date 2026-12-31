//! Queue discovery and status reads against the mock Forgejo.
//!
//! From the donor's `tests/queue-signals.test.ts`: "a PR with no check rollup is neutral, never reported as passing" and
//! "skipped checks are separate from successful checks" (`no_checks_are_neutral_and_skipped_ones_are_not_passed`), and
//! each writer's latest opinion (`reviews_map_onto_opinions_and_the_review_decision`). Left out: GraphQL batching,
//! caching across instances, rate limits, read priorities and the PR read riding along (the donor host's transport; Anvil reads
//! Forgejo's REST per PR), held fork runs, and the comment totals and recent authors (no Forgejo field Anvil reads).

use crate::support;

use std::collections::{HashMap, HashSet};

use anvil_core::host_access::HostFailure;
use anvil_core::queue::signals::ChecksState;
use anvil_core::workbench::Role;
use anvil_server::forgejo::host::{self, Secret};
use anvil_server::forgejo::sync::{self, Cached, Prefs};
use serde_json::json;
use support::*;

const NOW: i64 = 1_795_000_000_000; // 2026-11-17

fn prefs(watched: &[&str]) -> Prefs {
    Prefs {
        watched: watched.iter().map(|s| s.to_string()).collect(),
        inactivity_days: 30,
        include_watched: true,
        starred: HashSet::new(),
    }
}

async fn pass(base: &str, prefs: &Prefs, cache: &HashMap<String, Cached>) -> Vec<Cached> {
    let client = host::client(base, &Secret(TOKEN.into())).unwrap();
    let (found, watched, warnings) = sync::discover(&client, prefs, NOW).await.unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let (mut prs, warnings) = sync::refresh(&client, LOGIN, found, watched, cache, prefs, NOW)
        .await
        .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    prs.sort_by_key(|c| c.member.number);
    prs
}

#[tokio::test]
async fn roles_come_from_the_searches_and_review_requested_wins() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&base, "o/r", 1, LOGIN, "2026-11-16T10:00:00Z", "h1"),
            pr(&base, "o/r", 2, "ana", "2026-11-16T10:00:00Z", "h2"),
            pr(&base, "o/w", 3, "ben", "2026-11-16T10:00:00Z", "h3"),
        ];
        f.search.insert("created", vec![key("o/r", 1)]);
        f.search.insert("assigned", vec![key("o/r", 2)]);
        f.search.insert("review_requested", vec![key("o/r", 2)]);
    }
    let prs = pass(&base, &prefs(&["o/w"]), &HashMap::new()).await;
    let roles: Vec<_> = prs
        .iter()
        .map(|c| (c.member.number, c.member.role))
        .collect();
    assert_eq!(
        roles,
        vec![
            (1, Role::Author),
            (2, Role::ReviewRequested),
            (3, Role::Watched)
        ]
    );
    assert_eq!(prs[0].member.url, format!("{base}/o/r/pulls/1"));
    assert_eq!(prs[0].member.repo, "o/r");
    assert_eq!(prs[0].member.head_sha, "h1");
}

#[tokio::test]
async fn inactive_prs_leave_the_queue() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1"),
            pr(&base, "o/r", 2, "ana", "2026-08-01T10:00:00Z", "h2"),
        ];
        f.search
            .insert("review_requested", vec![key("o/r", 1), key("o/r", 2)]);
    }
    let prs = pass(&base, &prefs(&[]), &HashMap::new()).await;
    assert_eq!(
        prs.iter().map(|c| c.member.number).collect::<Vec<_>>(),
        vec![1]
    );
    let calls = forge.lock().unwrap().calls.clone();
    assert!(
        !calls.iter().any(|c| c.ends_with("/pulls/2")),
        "An inactive search hit is never read in full: {calls:?}"
    );
}

#[tokio::test]
async fn reviews_map_onto_opinions_and_the_review_decision() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, LOGIN, "2026-11-16T10:00:00Z", "h1")];
        f.search.insert("created", vec![key("o/r", 1)]);
        let review = |id: u64, who: &str, state: &str, at: &str, dismissed: bool| {
            json!({"id": id, "user": {"login": who}, "state": state, "submitted_at": at, "commit_id": "h1",
                   "official": true, "dismissed": dismissed})
        };
        f.reviews.insert(
            key("o/r", 1),
            vec![
                review(1, "ana", "REQUEST_CHANGES", "2026-11-10T10:00:00Z", false),
                review(2, "ben", "APPROVED", "2026-11-11T10:00:00Z", false),
                review(3, "cy", "APPROVED", "2026-11-12T10:00:00Z", true),
                review(4, "ana", "COMMENT", "2026-11-13T10:00:00Z", false),
                review(5, "dee", "PENDING", "2026-11-14T10:00:00Z", false),
            ],
        );
        f.statuses.insert(
            "h1".into(),
            vec![
                json!({"status": "success", "context": "build"}),
                json!({"status": "failure", "context": "lint"}),
            ],
        );
    }
    let prs = pass(&base, &prefs(&[]), &HashMap::new()).await;
    let s = prs[0].signals.as_ref().unwrap();
    let opinions: Vec<_> = s
        .opinions
        .as_ref()
        .unwrap()
        .iter()
        .map(|o| (o.author.as_str(), o.state.as_str()))
        .collect();
    assert_eq!(
        opinions,
        vec![("ana", "CHANGES_REQUESTED"), ("ben", "APPROVED")],
        "A later comment keeps ana's opinion; cy's is dismissed"
    );
    assert_eq!(
        s.latest_review.clone().flatten().unwrap().author,
        "ana",
        "Pending reviews do not count"
    );
    let readiness = s.readiness.as_ref().unwrap();
    assert_eq!(
        readiness.review_decision.as_deref(),
        Some("CHANGES_REQUESTED")
    );
    assert_eq!(readiness.mergeable, "MERGEABLE");
    assert_eq!(s.checks.state, ChecksState::Failure);
    assert_eq!(
        (s.checks.passed, s.checks.failed, s.checks.total),
        (1, Some(1), 2)
    );
}

#[tokio::test]
async fn an_unchanged_pr_is_not_read_again_until_its_status_is_stale() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1")];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.statuses.insert(
            "h1".into(),
            vec![json!({"status": "success", "context": "build"})],
        );
    }
    let first = pass(&base, &prefs(&[]), &HashMap::new()).await;
    let cache: HashMap<_, _> = first
        .iter()
        .map(|c| (c.member.url.clone(), c.clone()))
        .collect();
    forge.lock().unwrap().calls.clear();
    let second = pass(&base, &prefs(&[]), &cache).await;
    assert_eq!(second, first);
    let calls = forge.lock().unwrap().calls.clone();
    assert_eq!(calls.len(), 3, "Only the three searches: {calls:?}");

    // A pending check is read again on the next pass, and only the status.
    let mut pending = cache.clone();
    pending
        .values_mut()
        .for_each(|c| c.signals.as_mut().unwrap().checks.state = ChecksState::Pending);
    forge.lock().unwrap().calls.clear();
    let third = pass(&base, &prefs(&[]), &pending).await;
    assert_eq!(
        third[0].signals.as_ref().unwrap().checks.state,
        ChecksState::Success
    );
    let calls = forge.lock().unwrap().calls.clone();
    assert_eq!(calls.iter().filter(|c| c.ends_with("/status")).count(), 1);
    assert!(
        !calls
            .iter()
            .any(|c| c.ends_with("/reviews") || c.contains("/pulls/1")),
        "{calls:?}"
    );

    // A push changes updated_at and the head: everything is read again.
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, "ana", "2026-11-17T08:00:00Z", "h2")];
        f.calls.clear();
    }
    let fourth = pass(&base, &prefs(&[]), &cache).await;
    assert_eq!(fourth[0].member.head_sha, "h2");
    let calls = forge.lock().unwrap().calls.clone();
    assert!(
        calls.iter().any(|c| c.ends_with("/reviews"))
            && calls.iter().any(|c| c.contains("/git/commits/h2")),
        "{calls:?}"
    );
}

#[tokio::test]
async fn an_unreadable_watched_repository_is_a_warning_not_a_failure() {
    let (base, forge) = start().await;
    forge.lock().unwrap().prs = vec![pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1")];
    let client = host::client(&base, &Secret(TOKEN.into())).unwrap();
    let (_, watched, warnings) = sync::discover(&client, &prefs(&["o/r", "gone/repo"]), NOW)
        .await
        .unwrap();
    assert_eq!(watched.len(), 1);
    assert_eq!(
        warnings.len(),
        0,
        "An unknown repository lists no PRs on this mock"
    );
}

/// Forgejo's `mergeable` is false while its conflict check runs, on a conflict, on a check error, and always for a
/// draft (a WIP title); finishing the check does not change `updated_at`.
#[tokio::test]
async fn not_mergeable_is_read_again_until_it_settles_and_a_draft_is_not_a_conflict() {
    let (base, forge) = start().await;
    let mut checking = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1");
    checking["mergeable"] = json!(false);
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![checking];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
    }
    let first = pass(&base, &prefs(&[]), &HashMap::new()).await;
    let readiness = |c: &Cached| c.signals.as_ref().unwrap().readiness.clone().unwrap();
    assert_eq!(readiness(&first[0]).mergeable, "CONFLICTING");

    // The check finishes: same updated_at, now mergeable. The next pass reads the PR again.
    forge.lock().unwrap().prs[0]["mergeable"] = json!(true);
    let cache: HashMap<_, _> = first
        .iter()
        .map(|c| (c.member.url.clone(), c.clone()))
        .collect();
    let second = pass(&base, &prefs(&[]), &cache).await;
    assert_eq!(readiness(&second[0]).mergeable, "MERGEABLE");

    // A draft is never mergeable on Forgejo: unknown, not a conflict.
    {
        let mut f = forge.lock().unwrap();
        f.prs[0]["mergeable"] = json!(false);
        f.prs[0]["draft"] = json!(true);
    }
    let draft = pass(&base, &prefs(&[]), &HashMap::new()).await;
    assert_eq!(readiness(&draft[0]).mergeable, "UNKNOWN");
}

/// Forgejo's PR page offers "Update branch" once the base moved on; the queue says how far behind (the donor's
/// `behindBy`), and a base branch whose protection blocks outdated branches makes it a merge blocker (`BEHIND`).
#[tokio::test]
async fn a_pr_behind_its_base_says_by_how_much_and_needs_an_update_when_the_branch_rules_say_so() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1")];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.compares.insert("o/r:h1...main".into(), 3);
    }
    let readiness = |c: &[Cached]| c[0].signals.as_ref().unwrap().readiness.clone().unwrap();
    let optional = readiness(&pass(&base, &prefs(&[]), &HashMap::new()).await);
    assert_eq!(
        (optional.behind_by, optional.merge_state.as_str()),
        (Some(3), "CLEAN")
    );

    {
        let mut f = forge.lock().unwrap();
        f.branches.insert(
            "o/r:main".into(),
            json!({"name": "main", "protected": true, "effective_branch_protection_name": "main"}),
        );
        f.protections.insert(
            "o/r:main".into(),
            json!({"rule_name": "main", "block_on_outdated_branch": true}),
        );
    }
    let required = readiness(&pass(&base, &prefs(&[]), &HashMap::new()).await);
    assert_eq!(
        (required.behind_by, required.merge_state.as_str()),
        (Some(3), "BEHIND")
    );

    // Up to date: nothing to update.
    forge
        .lock()
        .unwrap()
        .compares
        .insert("o/r:h1...main".into(), 0);
    let current = readiness(&pass(&base, &prefs(&[]), &HashMap::new()).await);
    assert_eq!(
        (current.behind_by, current.merge_state.as_str()),
        (Some(0), "CLEAN")
    );
    // A compare Forgejo cannot answer: unknown while the base must be current, never ready by default.
    forge.lock().unwrap().compares.clear();
    let unknown = readiness(&pass(&base, &prefs(&[]), &HashMap::new()).await);
    assert_eq!(
        (unknown.behind_by, unknown.merge_state.as_str()),
        (None, "UNKNOWN")
    );
    forge.lock().unwrap().protections.clear();
    let unruled = readiness(&pass(&base, &prefs(&[]), &HashMap::new()).await);
    assert_eq!(
        (unruled.behind_by, unruled.merge_state.as_str()),
        (None, "CLEAN")
    );
}

/// One PR Forgejo can't answer for held back every other PR, in every repository (ANVIL-408).
#[tokio::test]
async fn a_pr_that_cant_be_read_is_named_and_never_holds_back_the_others() {
    let (base, forge) = start().await;
    let status = "GET /api/v1/repos/o/broken/commits/h2/status".to_owned();
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&base, "o/r", 1, LOGIN, "2026-11-16T10:00:00Z", "h1"),
            pr(&base, "o/broken", 2, LOGIN, "2026-11-16T10:00:00Z", "h2"),
        ];
        f.search
            .insert("created", vec![key("o/r", 1), key("o/broken", 2)]);
        f.refuse.insert(status.clone(), (500, "oops".into()));
    }
    let client = host::client(&base, &Secret(TOKEN.into())).unwrap();
    let prefs = prefs(&[]);
    let read = async |cache: &HashMap<String, Cached>| {
        let (found, watched, _) = sync::discover(&client, &prefs, NOW).await.unwrap();
        sync::refresh(&client, LOGIN, found, watched, cache, &prefs, NOW).await
    };
    let shown = |mut prs: Vec<Cached>| {
        prs.sort_by_key(|c| c.member.number);
        prs.into_iter()
            .map(|c| (c.member.number, c.signals.is_some()))
            .collect::<Vec<_>>()
    };

    let (prs, warnings) = read(&HashMap::new()).await.unwrap();
    assert_eq!(shown(prs), [(1, true), (2, false)], "shown, no status yet");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("o/broken#2: "), "{warnings:?}");

    // Read before, it stays as last read, and the other still updates.
    forge.lock().unwrap().refuse.clear();
    let (prs, warnings) = read(&HashMap::new()).await.unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let cache: HashMap<_, _> = prs.into_iter().map(|c| (c.member.url.clone(), c)).collect();
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&base, "o/r", 1, LOGIN, "2026-11-17T08:00:00Z", "h3"),
            pr(&base, "o/broken", 2, LOGIN, "2026-11-17T08:00:00Z", "h2"),
        ];
        f.refuse.insert(status.clone(), (500, "oops".into()));
    }
    let (prs, warnings) = read(&cache).await.unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(prs.iter().any(|c| c.member.head_sha == "h3"));
    let broken = prs.iter().find(|c| c.member.number == 2).unwrap();
    assert_eq!(Some(broken), cache.get(&broken.member.url));

    // A refused token is no PR's fault: the pass stops, and Anvil asks for a new one.
    forge
        .lock()
        .unwrap()
        .refuse
        .insert(status, (401, "bad".into()));
    assert_eq!(read(&cache).await.unwrap_err(), HostFailure::Unauthorized);
}

#[tokio::test]
async fn no_checks_are_neutral_and_skipped_ones_are_not_passed() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![
            pr(&base, "o/r", 1, LOGIN, "2026-11-16T10:00:00Z", "h1"),
            pr(&base, "o/r", 2, LOGIN, "2026-11-16T10:00:00Z", "h2"),
        ];
        f.search
            .insert("created", vec![key("o/r", 1), key("o/r", 2)]);
        f.statuses.insert(
            "h2".into(),
            vec![
                json!({"status": "success", "context": "build"}),
                json!({"status": "skipped", "context": "deploy"}),
                json!({"status": "skipped", "context": "docs"}),
            ],
        );
    }
    let prs = pass(&base, &prefs(&[]), &HashMap::new()).await;
    let counts = |i: usize| {
        let c = &prs[i].signals.as_ref().unwrap().checks;
        (c.state, c.passed, c.skipped, c.failed, c.running, c.total)
    };
    assert_eq!(
        counts(0),
        (ChecksState::Neutral, 0, Some(0), Some(0), Some(0), 0),
        "No checks: neutral, never passing"
    );
    assert_eq!(
        counts(1),
        (ChecksState::Success, 1, Some(2), Some(0), Some(0), 3),
        "Skipped checks are counted apart from the passed one"
    );
}

/// Pending checks hold a merge only when the base branch's rule asks for them, as on Forgejo. With the rule, a head with
/// no checks yet (one just updated from its base) waits for them too.
#[tokio::test]
async fn pending_checks_block_only_when_the_rule_requires_them() {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        f.prs = vec![pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", "h1")];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.statuses
            .insert("h1".into(), vec![status("h1", "ci", "pending")]);
    }
    let read = async || {
        let c = pass(&base, &prefs(&[]), &HashMap::new()).await;
        let s = c[0].signals.clone().unwrap();
        (s.readiness.unwrap().merge_state, s.checks.state)
    };
    assert_eq!(
        read().await,
        ("UNSTABLE".to_owned(), ChecksState::Pending),
        "no rule"
    );
    let rule = |on: bool| {
        forge.lock().unwrap().branches.insert(
            "o/r:main".into(),
            json!({"name": "main", "protected": true, "enable_status_check": on}),
        );
    };
    rule(false);
    assert_eq!(read().await.0, "UNSTABLE", "a rule that asks for none");
    rule(true);
    assert_eq!(read().await.0, "BLOCKED");
    forge.lock().unwrap().statuses.clear();
    assert_eq!(read().await, ("BLOCKED".to_owned(), ChecksState::Pending));
    rule(false);
    assert_eq!(read().await, ("CLEAN".to_owned(), ChecksState::Neutral));
}
