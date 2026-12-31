//! Ported from the donor's `tests/merge-readiness.test.ts`, with Forgejo in place of the donor host in the wording.
//!
//! Ported: 39 (clean policy state required), 47 (BLOCKED while checks run; the blocked-with-everything-met answer),
//! 64 (base update, conflicts, optional updates), 75 (all blockers visible), 85 (stale, missing, other revision),
//! 93 (merge queue, terminal PRs), 312 (behind the base).
//!
//! Dropped:
//! - 103, 125, 135, 156, 171, 186, 200, 219, 247: stacks (`subjectReadiness`, stack merge status, plan, overview).
//! - 266 "BLOCKED with every visible requirement met explains the mismatch, with and without read:org" (except the
//!   blocker assertions at its end, kept in 47 below) and 296 "BLOCKED for a PR that changes workflow files…":
//!   the donor host's token scopes (`read:org`, `workflow`). Forgejo tokens have no such scopes and Forgejo reports no BLOCKED.

use anvil_core::pr::merge_readiness::*;
use anvil_core::pr::review_status::Tone;
use anvil_core::queue::signals::{Checks, ChecksState, QUEUE_SIGNALS_TTL, QueueSignals, Readiness};
use anvil_core::workbench::{PrState, ReviewMember};

const NOW: i64 = 1_000_000;

fn member() -> ReviewMember {
    ReviewMember {
        url: "https://forgejo.example/example/repo/pulls/1".into(),
        number: 1,
        head_sha: "head".into(),
        base_branch: "feature/base".into(),
        ..Default::default()
    }
}

fn readiness() -> Readiness {
    Readiness {
        state: "OPEN".into(),
        is_draft: false,
        mergeable: "MERGEABLE".into(),
        merge_state: "CLEAN".into(),
        review_decision: Some("APPROVED".into()),
        base_branch: member().base_branch,
        base_sha: "base".into(),
        behind_by: Some(0),
        merge_queue: false,
        queue_state: None,
    }
}

fn signals(r: Readiness) -> QueueSignals {
    QueueSignals {
        url: member().url,
        head_sha: member().head_sha,
        checked_at: NOW,
        checks: Checks {
            state: ChecksState::Success,
            total: 5,
            passed: 5,
            ..Default::default()
        },
        readiness: Some(r),
        ..Default::default()
    }
}

fn with(f: impl FnOnce(&mut Readiness)) -> QueueSignals {
    let mut r = readiness();
    f(&mut r);
    signals(r)
}

fn at(s: &QueueSignals) -> MergeReadiness {
    merge_readiness(&member(), Some(s), NOW)
}

#[test]
fn clean_conflict_free_policy_state_is_required_for_readiness() {
    assert!(at(&signals(readiness())).ready);
    for state in ["BLOCKED", "UNKNOWN", "HAS_HOOKS", "UNSTABLE", "NEW_STATE"] {
        assert!(
            !at(&with(|r| r.merge_state = state.into())).ready,
            "{state}"
        );
    }
    let none = QueueSignals {
        readiness: None,
        ..signals(readiness())
    };
    assert_eq!(at(&none).label, "Readiness unknown");
    assert!(!at(&with(|r| r.mergeable = "UNKNOWN".into())).ready);
}

#[test]
fn checks_the_rule_does_not_require_only_warn() {
    let mut running = with(|r| r.merge_state = "UNSTABLE".into());
    running.checks.state = ChecksState::Pending;
    let r = at(&running);
    assert_eq!(r.label, "Checks still running");
    assert_eq!(r.tone, Tone::Warning);
    assert!(!r.ready, "not announced as ready while they run");
    assert!(
        r.details.iter().any(|d| d.contains("the checks on head,")),
        "{:?}",
        r.details
    );
    assert!(!r.details.iter().any(|d| d.contains("blocks")));
    running.checks.state = ChecksState::Failure;
    assert_eq!(at(&running).label, "Checks need attention");
}

#[test]
fn blocked_while_required_checks_run_says_checks_are_running() {
    let mut running = with(|r| {
        r.merge_state = "BLOCKED".into();
        r.review_decision = None;
    });
    running.checks = Checks {
        state: ChecksState::Pending,
        total: 5,
        passed: 2,
        running: Some(3),
        ..Default::default()
    };
    let r = at(&running);
    assert_eq!(r.label, "Checks running");
    assert_eq!(r.tone, Tone::Warning);
    assert!(!r.ready);
    assert!(
        r.details
            .iter()
            .any(|d| d.contains("required checks finish"))
    );
    // Finished checks, with everything else met, leave the answer unexplained: say so instead of "Merge blocked".
    assert_eq!(
        at(&with(|r| {
            r.merge_state = "BLOCKED".into();
            r.review_decision = None;
        }))
        .label,
        "Forgejo reports this as blocked"
    );
    let mut failed = running.clone();
    failed.checks = Checks {
        state: ChecksState::Failure,
        total: 5,
        passed: 4,
        failed: Some(1),
        ..Default::default()
    };
    assert_eq!(at(&failed).tone, Tone::Danger);
    assert_eq!(at(&failed).label, "Merge blocked");
    // A review blocker still outranks running checks.
    for (decision, label) in [
        ("CHANGES_REQUESTED", "Changes requested"),
        ("REVIEW_REQUIRED", "Approval required"),
    ] {
        let mut blocked = running.clone();
        blocked.readiness = with(|r| {
            r.merge_state = "BLOCKED".into();
            r.review_decision = Some(decision.into());
        })
        .readiness;
        assert_eq!(at(&blocked).label, label);
    }
    // Blockers Anvil can see keep their own answer (from the donor's 266).
    assert_eq!(
        at(&with(|r| {
            r.merge_state = "BLOCKED".into();
            r.mergeable = "UNKNOWN".into();
        }))
        .label,
        "Merge blocked"
    );
    assert_eq!(
        at(&with(|r| {
            r.merge_state = "BLOCKED".into();
            r.is_draft = true;
        }))
        .label,
        "Draft PR"
    );
    assert_eq!(
        at(&with(|r| {
            r.merge_state = "BLOCKED".into();
            r.queue_state = Some("QUEUED".into());
        }))
        .label,
        "In merge queue"
    );
}

#[test]
fn base_update_conflicts_and_optional_updates_are_distinct() {
    let required = at(&with(|r| {
        r.merge_state = "BEHIND".into();
        r.behind_by = Some(4);
    }));
    assert_eq!(required.label, "Update required to merge");
    assert!(
        required
            .details
            .join(" ")
            .contains("Rebase onto feature/base, or merge feature/base")
    );
    assert_eq!(
        at(&with(|r| r.mergeable = "CONFLICTING".into())).label,
        "Merge conflicts"
    );
    let optional = at(&with(|r| r.behind_by = Some(4)));
    assert!(optional.ready);
    assert!(optional.details.join(" ").contains("updating is optional"));
    let blocked = at(&with(|r| {
        r.behind_by = Some(4);
        r.merge_state = "BLOCKED".into();
    }));
    assert!(!blocked.details.join(" ").contains("optional"));
}

#[test]
fn all_known_blockers_remain_visible() {
    let mut value = with(|r| {
        r.merge_state = "BEHIND".into();
        r.is_draft = true;
        r.review_decision = Some("REVIEW_REQUIRED".into());
    });
    value.checks.state = ChecksState::Failure;
    let r = at(&value);
    assert!(!r.ready);
    let all = r.details.join(" ");
    assert!(all.contains("ready for review"));
    assert!(all.contains("Required approvals"));
    assert!(all.contains("checks are failing"));
    assert!(
        !at(&with(
            |r| r.review_decision = Some("CHANGES_REQUESTED".into())
        ))
        .ready
    );
}

#[test]
fn stale_missing_and_other_revision_snapshots_are_never_ready() {
    let stale = merge_readiness(
        &member(),
        Some(&signals(readiness())),
        NOW + QUEUE_SIGNALS_TTL,
    );
    assert!(!stale.ready);
    assert_eq!(stale.tone, Tone::Muted);
    assert_eq!(stale.label, "Readiness out of date");
    assert_eq!(readiness_label(&stale, None), "Readiness out of date");
    let newer = ReviewMember {
        head_sha: "new".into(),
        ..member()
    };
    assert_eq!(
        merge_readiness(&newer, Some(&signals(readiness())), NOW).label,
        "Readiness unknown"
    );
    assert!(!merge_readiness(&member(), None, NOW).ready);
}

#[test]
fn merge_queues_are_distinct_and_terminal_prs_are_never_ready() {
    let merged = ReviewMember {
        merged: true,
        ..member()
    };
    assert_eq!(
        merge_readiness(&merged, Some(&signals(readiness())), NOW).label,
        "Merged"
    );
    assert_eq!(
        member_readiness(&merged, Some(&signals(readiness())), NOW),
        "Merged"
    );
    let closed = ReviewMember {
        state: PrState::Closed,
        ..member()
    };
    assert!(!merge_readiness(&closed, Some(&signals(readiness())), NOW).ready);
    assert_eq!(
        at(&with(|r| r.merge_queue = true)).label,
        "Ready for merge queue"
    );
    assert_eq!(
        at(&with(|r| {
            r.merge_queue = true;
            r.queue_state = Some("QUEUED".into());
        }))
        .label,
        "In merge queue"
    );
    for state in ["MERGED", "CLOSED"] {
        assert!(!at(&with(|r| r.state = state.into())).ready);
    }
}

#[test]
fn behind_the_base_is_optional_when_forgejo_allows_the_merge() {
    for state in ["CLEAN", "UNSTABLE", "HAS_HOOKS"] {
        assert!(
            at(&with(|r| {
                r.merge_state = state.into();
                r.behind_by = Some(77);
            }))
            .details
            .contains(
                &"Behind feature/base by 77 commits; updating is optional for merging.".to_string()
            )
        );
    }
    assert!(
        at(&with(|r| {
            r.merge_state = "BLOCKED".into();
            r.behind_by = Some(1);
        }))
        .details
        .contains(
            &"Behind feature/base by 1 commit. Forgejo hasn’t said whether it must be updated."
                .to_string()
        )
    );
}
