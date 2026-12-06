//! Ported from the donor's `tests/pr-review-status.test.ts`.
//!
//! Dropped (stacks are not in the port): "stack breakdown orders changes requested first…" (131), "stacks never
//! hide missing, stale, draft or completed members…" (147), "a fully approved stack collapses…" (170).

use anvil_core::pr::review_status::{ReviewStatusKind, Tone, pr_review_status};
use anvil_core::queue::signals::{QUEUE_SIGNALS_TTL, QueueSignals, Readiness, SignalReview};
use anvil_core::workbench::{PrState, ReviewMember};

const NOW: i64 = 1_000_000;

fn member() -> ReviewMember {
    ReviewMember {
        url: "https://forgejo.example/example/repo/pulls/1".into(),
        number: 1,
        head_sha: "head".into(),
        ..Default::default()
    }
}

fn signals(decision: Option<&str>, f: impl FnOnce(&mut Readiness)) -> QueueSignals {
    let mut readiness = Readiness {
        state: "OPEN".into(),
        mergeable: "CONFLICTING".into(),
        merge_state: "DIRTY".into(),
        review_decision: decision.map(Into::into),
        base_branch: "main".into(),
        base_sha: "base".into(),
        behind_by: Some(3),
        ..Default::default()
    };
    f(&mut readiness);
    QueueSignals {
        url: member().url,
        head_sha: member().head_sha,
        checked_at: NOW,
        checks: serde_json::from_value(serde_json::json!({"state":"failure","passed":0,"total":3}))
            .unwrap(),
        readiness: Some(readiness),
        ..Default::default()
    }
}

#[test]
fn review_decision_stays_visible_independently_of_conflicts_checks_and_merge_blockers() {
    for (decision, label, tone) in [
        ("APPROVED", "Approved", Tone::Success),
        ("CHANGES_REQUESTED", "Changes requested", Tone::Danger),
        ("REVIEW_REQUIRED", "Awaiting review", Tone::Warning),
    ] {
        let status = pr_review_status(
            &member(),
            Some(&signals(Some(decision), |_| {})),
            false,
            NOW,
        );
        assert_eq!(status.label, label);
        assert_eq!(status.tone, tone);
    }
}

#[test]
fn null_and_unrecognized_decisions_are_neutral() {
    for (decision, label) in [
        (None, "Not reviewed"),
        (Some("NEW_HOST_VALUE"), "Review status unknown"),
    ] {
        let status = pr_review_status(&member(), Some(&signals(decision, |_| {})), false, NOW);
        assert_eq!(status.label, label);
        assert_eq!(status.tone, Tone::Muted);
    }
}

fn approval(author: &str, at: &str, head: &str, state: &str) -> SignalReview {
    SignalReview {
        url: member().url,
        author: author.into(),
        state: state.into(),
        submitted_at: at.into(),
        head_sha: Some(head.into()),
    }
}

#[test]
fn a_null_review_decision_names_approvals_on_the_current_commit_else_what_the_rules_require() {
    let clean = |r: &mut Readiness| {
        r.mergeable = "MERGEABLE".into();
        r.merge_state = "CLEAN".into();
    };
    let blocked = |r: &mut Readiness| {
        r.mergeable = "MERGEABLE".into();
        r.merge_state = "BLOCKED".into();
    };
    let with = |opinions: Vec<SignalReview>, blocked_: bool| {
        let mut s = if blocked_ {
            signals(None, blocked)
        } else {
            signals(None, clean)
        };
        s.opinions = Some(opinions);
        s
    };
    let one = pr_review_status(
        &member(),
        Some(&with(
            vec![approval(
                "plucked",
                "2026-11-17T10:00:00Z",
                "head",
                "APPROVED",
            )],
            true,
        )),
        false,
        NOW,
    );
    assert_eq!(one.label, "Approved by plucked");
    assert_eq!(one.kind, ReviewStatusKind::Approved);
    assert_eq!(one.tone, Tone::Success);
    let three = pr_review_status(
        &member(),
        Some(&with(
            vec![
                approval("lena", "2026-11-17T09:00:00Z", "head", "APPROVED"),
                approval("plucked", "2026-11-17T10:00:00Z", "head", "APPROVED"),
                approval("ari", "2026-11-17T08:00:00Z", "head", "APPROVED"),
            ],
            false,
        )),
        false,
        NOW,
    );
    assert_eq!(three.label, "Approved by plucked and 2 others");
    let two = with(
        vec![
            approval("plucked", "a", "head", "APPROVED"),
            approval("lena", "b", "head", "APPROVED"),
        ],
        false,
    );
    assert_eq!(
        pr_review_status(&member(), Some(&two), false, NOW).label,
        "Approved by lena and 1 other"
    );
    // An approval of an older commit, or a request for changes, is not an approval of the current commit.
    for opinions in [
        vec![approval("plucked", "a", "old", "APPROVED")],
        vec![approval("plucked", "a", "head", "CHANGES_REQUESTED")],
        vec![],
    ] {
        assert_eq!(
            pr_review_status(&member(), Some(&with(opinions.clone(), false)), false, NOW).label,
            "No review required"
        );
        assert_eq!(
            pr_review_status(&member(), Some(&with(opinions, true)), false, NOW).label,
            "Not reviewed"
        );
    }
    // Older snapshots know only the newest review.
    let mut latest = signals(None, clean);
    latest.latest_review = Some(Some(approval("plucked", "a", "head", "APPROVED")));
    assert_eq!(
        pr_review_status(&member(), Some(&latest), false, NOW).label,
        "Approved by plucked"
    );
}

#[test]
fn new_revisions_and_other_pr_snapshots_cannot_carry_an_old_approval() {
    let approved = signals(Some("APPROVED"), |_| {});
    for changed in [
        ReviewMember {
            head_sha: "new".into(),
            ..member()
        },
        ReviewMember {
            url: "https://forgejo.example/example/repo/pulls/2".into(),
            ..member()
        },
    ] {
        let status = pr_review_status(&changed, Some(&approved), true, NOW);
        assert_eq!(status.label, "Checking review status");
        assert_eq!(status.tone, Tone::Muted);
        assert_eq!(status.checked_at, None);
        assert!(!status.details.to_lowercase().contains("approved"));
        assert_eq!(
            pr_review_status(&changed, Some(&approved), false, NOW).label,
            "Review status unavailable"
        );
    }
    let new_member = ReviewMember {
        head_sha: "new".into(),
        ..member()
    };
    let moved = QueueSignals {
        head_sha: "new".into(),
        ..approved
    };
    assert_eq!(
        pr_review_status(&new_member, Some(&moved), false, NOW).label,
        "Approved"
    );
}

#[test]
fn stale_decisions_retain_their_name_with_explicit_qualification_and_no_positive_styling() {
    let status = pr_review_status(
        &member(),
        Some(&signals(Some("APPROVED"), |_| {})),
        false,
        NOW + QUEUE_SIGNALS_TTL,
    );
    assert_eq!(status.label, "Approved");
    assert!(status.stale);
    assert_eq!(status.tone, Tone::Muted);
    let out = status.details.find("Out of date").unwrap();
    let refresh = status.details.find("Refresh status").unwrap();
    let last = status.details.find("Last checked").unwrap();
    assert!(out < refresh && refresh < last, "{}", status.details);
}

#[test]
fn lifecycle_takes_precedence_and_review_decision_remains_secondary() {
    type Case = (fn(&mut Readiness), &'static str);
    let cases: [Case; 3] = [
        (|r| r.is_draft = true, "Draft"),
        (|r| r.state = "MERGED".into(), "Merged"),
        (|r| r.state = "CLOSED".into(), "Closed"),
    ];
    for (f, label) in cases {
        let status = pr_review_status(&member(), Some(&signals(Some("APPROVED"), f)), false, NOW);
        assert_eq!(status.label, label);
        assert!(
            status.details.contains("Last review decision: Approved"),
            "{}",
            status.details
        );
    }
    let approved = signals(Some("APPROVED"), |_| {});
    assert_eq!(
        pr_review_status(
            &ReviewMember {
                merged: true,
                ..member()
            },
            Some(&approved),
            false,
            NOW
        )
        .label,
        "Merged"
    );
    assert_eq!(
        pr_review_status(
            &ReviewMember {
                state: PrState::Closed,
                ..member()
            },
            None,
            false,
            NOW
        )
        .label,
        "Closed"
    );
    assert_eq!(
        pr_review_status(
            &ReviewMember {
                is_draft: true,
                ..member()
            },
            None,
            true,
            NOW
        )
        .label,
        "Draft"
    );
    // A same-revision live signal can clear an old draft flag from discovery.
    assert_eq!(
        pr_review_status(
            &ReviewMember {
                is_draft: true,
                ..member()
            },
            Some(&approved),
            false,
            NOW
        )
        .label,
        "Approved"
    );
}
