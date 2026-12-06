//! Ported from the donor's `tests/attention.test.ts`. The donor tests the kinds through `attentionItems`, the menu
//! bar's row list; Anvil ports only what the Overview needs, so each case reads the same kinds per PR through
//! `member_kinds`, with the two rules `attentionItems` adds: merged and closed PRs need nobody, and ready-to-merge
//! drops beside a fix kind (`kinds` below).
//!
//! Ported: "each kind comes from its source fields, one row per PR" (34, without the explanation-ready PR and the
//! group assertion); "in a stack, only the PRs that changed since your review…" (98, single-PR parts: the per-PR
//! list, older queues, never your own PR); "ready to merge is dropped beside a fix kind" (143); "readiness is
//! evaluated at the time of the check…" (153, without the row's `checkedAt`); "drafts, merged and closed PRs and
//! your own PRs never ask for your review" (166); "merged and closed PRs leave the needs-you list…" (178, without
//! the explanation and stack parts).
//!
//! Dropped:
//! - "the target for every kind" (79), "the headline is the top-ranked kind…" (91, target half): deep links (G15).
//! - "an unread explanation folds into a review request…" (106), "a stack explanation belongs to the member…" (135):
//!   AI explanations (G7).
//! - The stack halves of 98 and 178, and `restack` everywhere: stacks are dropped.
//! - "the enabled callback removes kinds…" (196): notification switches; notifications are dropped.
//! - "the summary line…" (204), "badge counts…" (219), "the menu bar…" (230): menu bar, dropped.
//! - "every kind has an icon…" (239): React icons, UI only.

mod overview_support;

use std::collections::BTreeSet;

use anvil_core::local::attention::*;
use anvil_core::queue::signals::{ChecksState, QueueSignals};
use anvil_core::workbench::{Attention, PrState, QueueItem, ReviewMember, Since};
use overview_support::*;

/// The kinds of one open PR, as a menu bar row would carry them.
fn kinds(item: &QueueItem, s: Option<&QueueSignals>, now: i64) -> Vec<AttentionKind> {
    let m = &item.subject.members[0];
    if m.state != PrState::Open || m.merged {
        return vec![];
    }
    let mut set = member_kinds(item, m, fresh_signals(s, now), LOGIN, false);
    if set.iter().any(|k| k.group() == AttentionGroup::Fix) {
        set.remove(&AttentionKind::ReadyToMerge);
    }
    set.into_iter().collect()
}

fn of(m: ReviewMember, s: Option<QueueSignals>) -> Vec<AttentionKind> {
    kinds(&item(m), s.as_ref(), t0())
}

#[test]
fn each_kind_comes_from_its_source_fields() {
    use AttentionKind::*;
    assert_eq!(of(requested(1, &[LOGIN]), None), vec![ReviewRequested]);
    let updated = QueueItem {
        attention: Attention::Updated,
        ..item(member(2))
    };
    assert_eq!(kinds(&updated, None, t0()), vec![UpdatedSinceReview]);
    let changes = mine(3);
    let s = signals(
        &changes,
        Opts {
            review: Some(("1", "maya", "CHANGES_REQUESTED")),
            ..Default::default()
        },
    );
    assert_eq!(of(changes, Some(s)), vec![ChangesRequested]);
    let f = mine(4);
    assert_eq!(of(f.clone(), Some(failing(&f))), vec![ChecksFailed]);
    let c = mine(5);
    let s = signals(
        &c,
        Opts {
            mergeable: "CONFLICTING",
            merge_state: "DIRTY",
            ..Default::default()
        },
    );
    assert_eq!(of(c, Some(s)), vec![Conflicts]);
    assert_eq!(kinds(&awaiting_reply(mine(6)), None, t0()), vec![Replies]);
    let r = mine(7);
    assert_eq!(of(r.clone(), Some(ready_signals(&r))), vec![ReadyToMerge]);
    assert_eq!(
        [
            ReviewRequested,
            UpdatedSinceReview,
            ChangesRequested,
            ChecksFailed,
            Conflicts,
            Replies,
            ReadyToMerge
        ]
        .map(AttentionKind::group),
        [
            AttentionGroup::Review,
            AttentionGroup::Review,
            AttentionGroup::Fix,
            AttentionGroup::Fix,
            AttentionGroup::Fix,
            AttentionGroup::Fix,
            AttentionGroup::Ready
        ]
    );
    assert_eq!(ReviewRequested.label(), "Review requested");
    assert_eq!(ATTENTION_RANK[0], ReviewRequested);
}

#[test]
fn the_headline_is_the_top_ranked_kind() {
    let pr = mine(1);
    let s = signals(
        &pr,
        Opts {
            checks: ChecksState::Failure,
            review: Some(("1", "maya", "CHANGES_REQUESTED")),
            ..Default::default()
        },
    );
    assert_eq!(
        of(pr, Some(s)),
        vec![AttentionKind::ChangesRequested, AttentionKind::ChecksFailed]
    );
}

#[test]
fn only_prs_that_changed_since_your_review_are_updated_since_your_review() {
    let moved = member(2);
    let with = |since: Option<Vec<(&str, Since)>>| QueueItem {
        attention: Attention::Updated,
        since_review: since.map(|s| s.into_iter().map(|(u, v)| (u.to_string(), v)).collect()),
        ..item(moved.clone())
    };
    let listed = with(Some(vec![(
        &moved.url,
        Since {
            from: Some("sha-old".into()),
        },
    )]));
    assert_eq!(
        kinds(&listed, None, t0()),
        vec![AttentionKind::UpdatedSinceReview]
    );
    assert!(updated_since_your_review(&listed, &moved.url));
    // The per-PR list leaves out a PR it does not name.
    assert!(!updated_since_your_review(&with(Some(vec![])), &moved.url));
    // Older queues without the per-PR list: every PR of the entry, as before.
    assert!(updated_since_your_review(&with(None), &moved.url));
    // Your own PR is never "updated since your review".
    let own = mine(3);
    let own_item = QueueItem {
        attention: Attention::Updated,
        since_review: Some([(own.url.clone(), Since { from: None })].into()),
        ..item(own)
    };
    assert_eq!(kinds(&own_item, None, t0()), vec![]);
}

#[test]
fn ready_to_merge_is_dropped_beside_a_fix_kind() {
    let pr = mine(1);
    let mut value = ready_signals(&pr);
    value.checks.state = ChecksState::Failure;
    assert_eq!(
        of(pr.clone(), Some(value)),
        vec![AttentionKind::ChecksFailed]
    );
    assert_eq!(
        kinds(&awaiting_reply(pr.clone()), Some(&ready_signals(&pr)), t0()),
        vec![AttentionKind::Replies]
    );
}

#[test]
fn readiness_is_evaluated_at_the_time_of_the_check_and_old_status_is_dropped() {
    let pr = mine(1);
    let value = ready_signals(&pr);
    assert_eq!(
        kinds(&item(pr.clone()), Some(&value), t0() + 10 * 60_000),
        vec![AttentionKind::ReadyToMerge],
        "ten minutes later it is still ready as of its check"
    );
    assert_eq!(
        kinds(&item(pr.clone()), Some(&value), t0() + 31 * 60_000),
        vec![]
    );
    let f = failing(&pr);
    assert_eq!(
        kinds(&item(pr.clone()), Some(&f), t0() + 31 * 60_000),
        vec![]
    );
    let other_head = QueueSignals {
        head_sha: "old-head".into(),
        ..f
    };
    assert_eq!(
        kinds(&item(pr), Some(&other_head), t0()),
        vec![],
        "status for an older head is ignored"
    );
    assert_eq!(ATTENTION_SIGNALS_MAX_AGE, 30 * 60_000);
}

#[test]
fn drafts_merged_and_closed_prs_and_your_own_prs_never_ask_for_your_review() {
    for pr in [
        ReviewMember {
            is_draft: true,
            ..requested(1, &[LOGIN])
        },
        ReviewMember {
            merged: true,
            ..requested(2, &[LOGIN])
        },
        ReviewMember {
            state: PrState::Closed,
            ..requested(3, &[LOGIN])
        },
        ReviewMember {
            requested_reviewers: vec![LOGIN.into()],
            ..mine(4)
        },
    ] {
        let n = pr.number;
        assert_eq!(of(pr, None), vec![], "PR {n}");
    }
    let merged = ReviewMember {
        merged: true,
        ..mine(5)
    };
    assert_eq!(of(merged.clone(), Some(failing(&merged))), vec![]);
    // A team request: the search role without your name; it counts only with the team setting.
    let team = ReviewMember {
        role: anvil_core::workbench::Role::ReviewRequested,
        ..member(6)
    };
    assert_eq!(review_request(&team, LOGIN), Some(ReviewRequest::Team));
    assert_eq!(
        review_request(&requested(7, &["ODDUR"]), LOGIN),
        Some(ReviewRequest::Direct)
    );
    assert!(member_kinds(&item(team.clone()), &team, None, LOGIN, false).is_empty());
    assert_eq!(
        member_kinds(&item(team.clone()), &team, None, LOGIN, true),
        BTreeSet::from([AttentionKind::ReviewRequested])
    );
}

#[test]
fn merged_and_closed_prs_leave_the_needs_you_list_even_with_replies() {
    let replied = ReviewMember {
        merged: true,
        state: PrState::Closed,
        ..mine(1)
    };
    assert_eq!(kinds(&awaiting_reply(replied), None, t0()), vec![]);
    let updated = QueueItem {
        attention: Attention::Updated,
        ..item(ReviewMember {
            merged: true,
            state: PrState::Closed,
            ..member(3)
        })
    };
    assert_eq!(kinds(&updated, None, t0()), vec![]);
    assert!(is_own_pr(&mine(1), "ODDUR"));
}

/// Not in the donor: Forgejo's branch rules can require an up-to-date branch (`BEHIND`, from `block_on_outdated_branch`);
/// your PR then needs an update before it can merge. Behind a base that does not require it asks for nothing.
#[test]
fn a_pr_the_branch_rules_require_updating_needs_an_update() {
    let pr = mine(1);
    let s = signals(
        &pr,
        Opts {
            merge_state: "BEHIND",
            ..Default::default()
        },
    );
    assert_eq!(of(pr.clone(), Some(s)), vec![AttentionKind::UpdateRequired]);
    assert_eq!(AttentionKind::UpdateRequired.group(), AttentionGroup::Fix);
    assert_eq!(AttentionKind::UpdateRequired.label(), "Update required");
    let mut optional = ready_signals(&pr);
    optional.readiness.as_mut().unwrap().behind_by = Some(3);
    assert_eq!(of(pr, Some(optional)), vec![AttentionKind::ReadyToMerge]);
}
