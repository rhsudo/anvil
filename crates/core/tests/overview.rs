//! Ported from the donor's `tests/overview.test.ts` and `tests/overview-frontpage.test.ts`.
//!
//! Ported from overview.test.ts: 61 (minus the restack and explanation PRs), 104, 121, 180 (the snoozed PR via
//! `excluded`: Anvil's queue already leaves snoozed PRs out of the items), 194, 217, 276, 314, 396 (minus the
//! base-open note), 458, 496 (minus the visit keys), 531, 558, 589, 623 (minus the restack row and the signature),
//! 651 (minus the stack), 662 (minus the stack), 687, 693, 714. 322 (the lane filter) is in tests/queue_filters.rs.
//! Ported from overview-frontpage.test.ts: 52, 68, 87, 95, 191 (also in tests/queue_groups.rs), 273 (minus the
//! stack and snoozed PRs).
//!
//! Dropped from overview.test.ts:
//! - 146 "a stack is one row per lane…", 172 "a PR whose stack parent merged needs a restack", 438 "a stack member
//!   whose base is still open…": stacks.
//! - 239 "\"new\" compares with the last visit…", 268 "visits are saved per account…": unread state (G3).
//! - 285 "rows open where the notification for their reason opens": deep links (G15) and AI explanations (G7).
//! - 304 "a row signature changes only with what the row shows": a React memo key; Svelte keys rows by id.
//! - 340 deep links (G15); 352 the home tab, 371 the tab title, 720 one Overview tab: the donor's tab strip (G15).
//!
//! Dropped from overview-frontpage.test.ts: 119 tiles (the morning page, deferred); 150 and 162 (in
//! tests/queue_groups.rs); 178 deep links (G15); 233 a stack's group (stacks); 242 and 260 (in tests/queue_groups.rs).

mod overview_support;

use std::collections::{BTreeMap, HashSet};

use anvil_core::ai::overview::*;
use anvil_core::queue::groups::{GroupBy, group_queue_items_with};
use anvil_core::queue::signals::{
    Activity, ActivityKind, ChecksState, QueueSignals, RecentActivity,
};
use anvil_core::workbench::{PrState, QueueItem, ReviewMember, Role, iso_ms};
use overview_support::*;

fn model_at(
    items: &[QueueItem],
    s: &Status,
    now: i64,
    excluded: Option<&HashSet<String>>,
    team: bool,
) -> OverviewModel {
    let lookup = |m: &ReviewMember| s.get(&m.url);
    overview_model(&OverviewInput {
        items,
        signals: &lookup,
        login: LOGIN,
        now,
        team_requests: team,
        excluded,
        base_ci: &[],
    })
}

fn model(items: &[QueueItem], s: &Status) -> OverviewModel {
    model_at(items, s, t0(), None, false)
}

fn lane(m: &OverviewModel, l: OverviewLane) -> &OverviewLaneState {
    m.lanes.iter().find(|s| s.lane == l).unwrap()
}

fn numbers(m: &OverviewModel, l: OverviewLane) -> Vec<u64> {
    lane(m, l).rows.iter().map(|r| r.focus.number).collect()
}

fn sorted(mut v: Vec<u64>) -> Vec<u64> {
    v.sort();
    v
}

fn row(m: &OverviewModel, l: OverviewLane, n: u64) -> &OverviewRow {
    let s = lane(m, l);
    s.rows
        .iter()
        .chain(&s.parked)
        .find(|r| r.focus.number == n)
        .unwrap()
}

fn items(prs: &[ReviewMember]) -> Vec<QueueItem> {
    prs.iter().cloned().map(item).collect()
}

fn counts(
    merge: usize,
    answer: usize,
    review: usize,
    fix: usize,
    waiting: usize,
) -> BTreeMap<OverviewLane, usize> {
    use OverviewLane::*;
    BTreeMap::from([
        (Merge, merge),
        (Answer, answer),
        (Review, review),
        (Fix, fix),
        (Waiting, waiting),
    ])
}

fn with_decision(
    pr: &ReviewMember,
    checks: ChecksState,
    decision: Option<&str>,
    merge_state: &str,
) -> QueueSignals {
    signals(
        pr,
        Opts {
            checks,
            decision: Some(decision),
            merge_state,
            ..Default::default()
        },
    )
}

use OverviewLane::*;

#[test]
fn every_attention_kind_lands_in_its_lane_and_lanes_come_in_a_fixed_order() {
    let req = requested(1, &[LOGIN]);
    let updated = member(2);
    let changes = mine(3);
    let f = mine(4);
    let conflicted = mine(5);
    let replies = mine(6);
    let ready = mine(7);
    let list = vec![
        item(req),
        QueueItem {
            attention: anvil_core::workbench::Attention::Updated,
            ..item(updated)
        },
        item(changes.clone()),
        item(f.clone()),
        item(conflicted.clone()),
        awaiting_reply(replies.clone()),
        item(ready.clone()),
    ];
    let s = status([
        signals(
            &changes,
            Opts {
                checks: ChecksState::Success,
                review: Some(("1", "maya", "CHANGES_REQUESTED")),
                ..Default::default()
            },
        ),
        failing(&f),
        signals(
            &conflicted,
            Opts {
                checks: ChecksState::Success,
                mergeable: "CONFLICTING",
                merge_state: "DIRTY",
                ..Default::default()
            },
        ),
        passing(&replies),
        ready_signals(&ready),
    ]);
    let result = model(&list, &s);
    assert_eq!(
        result.lanes.iter().map(|l| l.lane).collect::<Vec<_>>(),
        OVERVIEW_LANES.to_vec()
    );
    assert_eq!(numbers(&result, Merge), vec![7]);
    assert_eq!(sorted(numbers(&result, Answer)), vec![3, 6]);
    assert_eq!(sorted(numbers(&result, Review)), vec![1, 2]);
    assert_eq!(sorted(numbers(&result, Fix)), vec![4, 5]);
    assert_eq!(
        row(&result, Review, 2).reasons,
        vec![OverviewReason::UpdatedSinceReview]
    );
    assert_eq!(result.counts, counts(1, 2, 2, 2, 0));
    assert_eq!(result.actionable, 7);
    assert_eq!(
        overview_count_line(&result.counts),
        "Merge 1 · Answer 2 · Review 2 · Fix 2 · Waiting 0"
    );
}

#[test]
fn status_lanes_are_for_your_own_prs_others_only_reach_review() {
    let theirs_failing = member(1);
    let theirs_ready = member(2);
    let theirs_requested = requested(3, &[LOGIN]);
    let s = status([
        failing(&theirs_failing),
        ready_signals(&theirs_ready),
        failing(&theirs_requested),
    ]);
    let result = model(
        &items(&[theirs_failing, theirs_ready, theirs_requested]),
        &s,
    );
    assert!(numbers(&result, Fix).is_empty());
    assert!(numbers(&result, Merge).is_empty());
    assert!(numbers(&result, Waiting).is_empty());
    assert_eq!(numbers(&result, Review), vec![3]);
    // A team request counts only with the team setting.
    let team = ReviewMember {
        role: Role::ReviewRequested,
        ..member(4)
    };
    assert!(numbers(&model(&[item(team.clone())], &Status::new()), Review).is_empty());
    assert_eq!(
        numbers(
            &model_at(&[item(team)], &Status::new(), t0(), None, true),
            Review
        ),
        vec![4]
    );
}

#[test]
fn a_fix_comes_before_merging_and_waiting_holds_only_prs_with_nothing_for_you_to_do() {
    let failing_but_approved = mine(1);
    let pending = mine(2);
    let awaiting = ReviewMember {
        requested_reviewers: vec!["lena".into()],
        ..mine(3)
    };
    let draft = ReviewMember {
        is_draft: true,
        requested_reviewers: vec!["lena".into()],
        ..mine(4)
    };
    let approved_running = mine(5);
    let s = status([
        with_decision(
            &failing_but_approved,
            ChecksState::Failure,
            Some("APPROVED"),
            "CLEAN",
        ),
        with_decision(&pending, ChecksState::Pending, Some("APPROVED"), "BLOCKED"),
        passing(&awaiting),
        signals(&draft, Opts::default()),
        with_decision(
            &approved_running,
            ChecksState::Pending,
            Some("APPROVED"),
            "BLOCKED",
        ),
    ]);
    let result = model(
        &items(&[
            failing_but_approved,
            pending,
            awaiting,
            draft,
            approved_running,
        ]),
        &s,
    );
    assert_eq!(numbers(&result, Fix), vec![1]);
    assert!(numbers(&result, Merge).is_empty());
    assert_eq!(sorted(numbers(&result, Waiting)), vec![2, 3, 5]);
    assert_eq!(
        row(&result, Waiting, 2).reasons,
        vec![OverviewReason::ChecksPending]
    );
    assert_eq!(
        row(&result, Waiting, 3).reasons,
        vec![OverviewReason::ReviewPending]
    );
    assert_eq!(row(&result, Waiting, 3).person.as_deref(), Some("lena"));
    assert_eq!(result.actionable, 1, "Waiting is not work");
}

#[test]
fn snoozed_muted_merged_and_closed_prs_are_left_out() {
    let snoozed = mine(1);
    let muted = mine(2);
    let merged = ReviewMember {
        merged: true,
        ..mine(3)
    };
    let closed = ReviewMember {
        state: PrState::Closed,
        ..mine(4)
    };
    let kept = mine(5);
    let all = [snoozed.clone(), muted.clone(), merged, closed, kept];
    let s = status(all.iter().map(failing));
    let excluded = HashSet::from([snoozed.url.clone(), muted.url.clone()]);
    let result = model_at(&items(&all), &s, t0(), Some(&excluded), false);
    let fix: Vec<u64> = lane(&result, Fix)
        .rows
        .iter()
        .flat_map(|r| r.entries.iter().map(|e| e.member.number))
        .collect();
    assert_eq!(fix, vec![5]);
}

#[test]
fn each_lane_sorts_oldest_first_from_when_the_item_entered_its_state() {
    let older = mine(1);
    let newer = mine(2);
    let req = ReviewMember {
        created_at: "2026-11-10T00:00:00Z".into(),
        ..requested(3, &[LOGIN])
    };
    let rerequested = ReviewMember {
        created_at: "2026-11-01T00:00:00Z".into(),
        ..requested(4, &[LOGIN])
    };
    let opinion = |pr: &ReviewMember, id, author, state, at| {
        signals(
            pr,
            Opts {
                checks: ChecksState::Success,
                decision: Some(Some("CHANGES_REQUESTED")),
                opinions: Some(vec![(id, author, state, Some(at))]),
                ..Default::default()
            },
        )
    };
    let s = status([
        opinion(
            &older,
            "1",
            "maya",
            "CHANGES_REQUESTED",
            "2026-11-05T00:00:00Z",
        ),
        opinion(
            &newer,
            "2",
            "sam",
            "CHANGES_REQUESTED",
            "2026-11-13T00:00:00Z",
        ),
        // You reviewed #4 on the 12th; the request that brought it back came after.
        signals(
            &rerequested,
            Opts {
                opinions: Some(vec![("3", LOGIN, "APPROVED", Some("2026-11-12T00:00:00Z"))]),
                ..Default::default()
            },
        ),
    ]);
    let result = model(&items(&[newer, older, rerequested, req]), &s);
    assert_eq!(numbers(&result, Answer), vec![1, 2]);
    let answer = &lane(&result, Answer).rows[0];
    assert_eq!(answer.since, iso_ms("2026-11-05T00:00:00Z").unwrap());
    assert_eq!(answer.source, OverviewSinceSource::ChangeRequest);
    assert_eq!(answer.person.as_deref(), Some("maya"));
    assert_eq!(numbers(&result, Review), vec![3, 4]);
    assert_eq!(
        lane(&result, Review).rows[1].source,
        OverviewSinceSource::YourReview
    );
    assert_eq!(
        lane(&result, Review).rows[0].source,
        OverviewSinceSource::Opened
    );
}

#[test]
fn ready_to_merge_waits_since_the_approval_and_a_ready_merge_is_flagged_after_a_day() {
    let ready = mine(1);
    let fresh = mine(2);
    let approved_at = anvil_core::workbench::ms_iso(t0() - 3 * 86_400_000 - 60_000);
    let hour_ago = anvil_core::workbench::ms_iso(t0() - 3_600_000);
    let with_opinion = |pr: &ReviewMember, author: &str, at: &str| {
        let mut s = ready_signals(pr);
        s.opinions = Some(vec![anvil_core::queue::signals::SignalReview {
            url: "x".into(),
            author: author.into(),
            state: "APPROVED".into(),
            submitted_at: at.into(),
            head_sha: Some(pr.head_sha.clone()),
        }]);
        s
    };
    let s = status([
        with_opinion(&ready, "lena", &approved_at),
        with_opinion(&fresh, "sam", &hour_ago),
    ]);
    let result = model(&items(&[ready, fresh]), &s);
    let rows = &lane(&result, Merge).rows;
    assert_eq!(
        rows.iter().map(|r| r.focus.number).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(rows[0].source, OverviewSinceSource::Approval);
    assert_eq!(rows[0].person, None, "the note names the approver");
    let notes: Vec<_> = rows[0]
        .merge
        .as_ref()
        .unwrap()
        .notes
        .iter()
        .map(|n| n.text.as_str())
        .collect();
    assert_eq!(notes, vec!["Approved by lena"]);
    assert!(rows[0].stale);
    assert_eq!(rows[0].waiting, "3 d");
    assert!(!rows[1].stale);
    assert_eq!(rows[1].waiting, "1 h");
}

#[test]
fn old_status_leaves_your_prs_out_of_status_lanes_and_is_counted_as_unchecked() {
    let f = mine(1);
    let s = status([signals(
        &f,
        Opts {
            checks: ChecksState::Failure,
            checked_at: Some(t0() - 31 * 60_000),
            ..Default::default()
        },
    )]);
    let result = model(&[item(f)], &s);
    assert!(numbers(&result, Fix).is_empty());
    assert_eq!(result.unchecked, 1);
    // A request from someone else's metadata is known without status.
    let w = ReviewMember {
        requested_reviewers: vec!["lena".into()],
        ..mine(2)
    };
    assert_eq!(
        numbers(&model(&[item(w)], &Status::new()), Waiting),
        vec![2]
    );
}

#[test]
fn waiting_labels() {
    let t = t0();
    assert_eq!(waiting_label(t, t), "now");
    assert_eq!(waiting_label(t - 12 * 60_000, t), "12 m");
    assert_eq!(waiting_label(t - 5 * 3_600_000, t), "5 h");
    assert_eq!(waiting_label(t - 2 * 86_400_000, t), "2 d");
    assert_eq!(waiting_label(t - 70 * 86_400_000, t), "10 w");
    assert_eq!(updated_label(t, t), "updated just now");
    assert_eq!(updated_label(t - 27 * 60_000, t), "updated 27 m ago");
}

fn notes(m: &OverviewModel, n: u64) -> Vec<String> {
    row(m, Merge, n)
        .merge
        .as_ref()
        .unwrap()
        .notes
        .iter()
        .map(|n| n.text.clone())
        .collect()
}

#[test]
fn each_merge_row_says_why_it_can_merge_from_what_forgejo_reported() {
    let prs: Vec<_> = (1..=7).map(mine).collect();
    let mut behind = clean(&prs[6], None, None);
    behind.readiness.as_mut().unwrap().behind_by = Some(3);
    let s = status([
        clean(
            &prs[0],
            Some("APPROVED"),
            Some(vec![("1", "lena", "APPROVED", None)]),
        ),
        // Newest approver first; your own review does not count.
        clean(
            &prs[1],
            Some("APPROVED"),
            Some(vec![
                ("1", "sam", "APPROVED", Some("2026-11-13T00:00:00Z")),
                ("2", "maya", "APPROVED", Some("2026-11-14T08:00:00Z")),
                ("3", "owen", "APPROVED", Some("2026-11-12T00:00:00Z")),
                ("4", LOGIN, "APPROVED", None),
            ]),
        ),
        // Approved, but nobody named: say only that.
        ready_signals(&prs[2]),
        // A snapshot from before opinions were read names the newest review.
        signals(
            &prs[3],
            Opts {
                checks: ChecksState::Success,
                merge_state: "CLEAN",
                decision: Some(Some("APPROVED")),
                review: Some(("9", "ivar", "APPROVED")),
                ..Default::default()
            },
        ),
        clean(&prs[4], None, None),
        // A review decision nobody has described: say what is known, no more.
        clean(&prs[5], Some("PENDING_SOMETHING"), None),
        behind,
    ]);
    let result = model(&items(&prs), &s);
    assert_eq!(notes(&result, 1), vec!["Approved by lena"]);
    assert_eq!(notes(&result, 2), vec!["Approved by maya and 2 others"]);
    assert_eq!(notes(&result, 3), vec!["Approved"]);
    assert_eq!(notes(&result, 4), vec!["Approved by ivar"]);
    assert_eq!(notes(&result, 5), vec!["No review required"]);
    assert_eq!(notes(&result, 6), vec!["Mergeable, not approved"]);
    assert_eq!(
        notes(&result, 7),
        vec!["No review required", "Behind main by 3 commits"]
    );
    let kinds: Vec<_> = row(&result, Merge, 7)
        .merge
        .as_ref()
        .unwrap()
        .notes
        .iter()
        .map(|n| n.kind)
        .collect();
    assert_eq!(
        kinds,
        vec![
            OverviewMergeNoteKind::NoReview,
            OverviewMergeNoteKind::Behind
        ]
    );
}

#[test]
fn the_viewer_is_never_the_person_on_a_row() {
    let ready = mine(1);
    let replied = mine(2);
    let f = mine(3);
    let awaiting = mine(4);
    let self_requested = ReviewMember {
        requested_reviewers: vec![LOGIN.into(), "sam".into()],
        ..mine(5)
    };
    let req = requested(6, &[LOGIN]);
    let list = vec![
        item(ready.clone()),
        awaiting_reply(replied.clone()),
        item(f.clone()),
        item(awaiting.clone()),
        item(self_requested.clone()),
        item(req),
    ];
    let s = status([
        clean(&ready, None, None),
        passing(&replied),
        failing(&f),
        passing(&awaiting),
        passing(&self_requested),
    ]);
    let result = model(&list, &s);
    let rows: Vec<_> = result
        .lanes
        .iter()
        .flat_map(|l| l.rows.iter().chain(&l.parked))
        .collect();
    assert_eq!(rows.len(), 6);
    assert!(
        rows.iter()
            .all(|r| r.person.as_deref().map(str::to_lowercase) != Some(LOGIN.into()))
    );
    assert_eq!(row(&result, Merge, 1).person, None);
    assert_eq!(
        row(&result, Answer, 2).person,
        None,
        "no reply by anyone else: no person"
    );
    assert_eq!(
        row(&result, Fix, 3).person,
        None,
        "your own PR: no author chip"
    );
    assert_eq!(
        row(&result, Waiting, 4).person,
        None,
        "a review is required and nobody is requested"
    );
    assert_eq!(row(&result, Waiting, 5).person.as_deref(), Some("sam"));
    assert_eq!(row(&result, Review, 6).person.as_deref(), Some("alice"));
}

#[test]
fn merge_splits_into_ready_and_parked_and_only_ready_counts_as_work() {
    let approved = mine(1);
    let free = mine(2);
    let idle_free = ReviewMember {
        updated_at: ago(5.0),
        ..mine(3)
    };
    let idle_approved = ReviewMember {
        updated_at: ago(6.0),
        ..mine(4)
    };
    let unapproved = mine(5);
    let reapproved = ReviewMember {
        updated_at: ago(6.0),
        ..mine(6)
    };
    let (a6, a1) = (ago(6.0), ago(1.0));
    let s = status([
        clean(
            &approved,
            Some("APPROVED"),
            Some(vec![("1", "lena", "APPROVED", None)]),
        ),
        clean(&free, None, None),
        clean(&idle_free, None, None),
        clean(
            &idle_approved,
            Some("APPROVED"),
            Some(vec![("1", "lena", "APPROVED", Some(&a6))]),
        ),
        clean(&unapproved, Some("PENDING_SOMETHING"), None),
        // An approval yesterday on a PR untouched for a week is recent activity.
        clean(
            &reapproved,
            Some("APPROVED"),
            Some(vec![("1", "sam", "APPROVED", Some(&a1))]),
        ),
    ]);
    let result = model(
        &items(&[
            approved,
            free,
            idle_free.clone(),
            idle_approved,
            unapproved,
            reapproved,
        ]),
        &s,
    );
    let merge = lane(&result, Merge);
    assert_eq!(
        sorted(merge.rows.iter().map(|r| r.focus.number).collect()),
        vec![1, 2, 6]
    );
    assert_eq!(
        sorted(merge.parked.iter().map(|r| r.focus.number).collect()),
        vec![3, 4, 5]
    );
    assert!(merge.rows.iter().all(|r| r.merge.as_ref().unwrap().ready));
    assert!(
        merge
            .parked
            .iter()
            .all(|r| !r.merge.as_ref().unwrap().ready)
    );
    assert_eq!(result.counts[&Merge], 3);
    assert_eq!(result.parked, 3);
    assert_eq!(result.actionable, 3);
    assert_eq!(
        overview_count_line(&result.counts),
        "Merge 3 · Answer 0 · Review 0 · Fix 0 · Waiting 0"
    );
    assert_eq!(
        result.urls[&Merge].len(),
        6,
        "the lane filter keeps every mergeable PR"
    );
    let parked_only = model(
        &[item(idle_free.clone())],
        &status([clean(&idle_free, None, None)]),
    );
    assert_eq!(
        (
            parked_only.counts[&Merge],
            parked_only.parked,
            parked_only.actionable
        ),
        (0, 1, 0)
    );
    assert_eq!(OVERVIEW_IDLE_MS, 3 * 86_400_000);
}

#[test]
fn each_lane_has_its_own_limit_and_review_and_answer_count_working_days() {
    let limits: Vec<_> = OVERVIEW_LANES.iter().map(|l| l.stale_after()).collect();
    assert_eq!(
        limits,
        vec![
            StaleAfter {
                days: 1,
                working: false
            },
            StaleAfter {
                days: 2,
                working: true
            },
            StaleAfter {
                days: 2,
                working: true
            },
            StaleAfter {
                days: 2,
                working: false
            },
            StaleAfter {
                days: 3,
                working: false
            },
        ]
    );
    let hours = |n: i64| n * 3_600_000;
    // Saturday 10:00 UTC. A request on Thursday morning has waited under two working days (in any time zone), though
    // over two calendar days.
    let thursday = iso_ms("2026-11-12T09:00:00Z").unwrap();
    let t = t0();
    assert!(elapsed(thursday, t, true) < hours(48));
    assert_eq!(elapsed(thursday, t, false), hours(49));
    assert!(!is_stale(Review, thursday, t));
    assert!(!is_stale(Answer, thursday, t));
    assert!(is_stale(Fix, thursday, t));
    assert!(is_stale(Review, iso_ms("2026-11-10T10:00:00Z").unwrap(), t));
    assert!(!is_stale(Merge, t - hours(23), t));
    assert!(is_stale(Merge, t - hours(25), t));
    assert!(!is_stale(Waiting, t - hours(71), t));
    assert!(is_stale(Waiting, t - hours(73), t));
    assert_eq!(elapsed(t, t - 1, true), 0, "a future time has not waited");
}

#[test]
fn rows_are_flagged_by_their_lane_limit_parked_merges_never_and_headings_count_rows_over_a_week() {
    let review = ReviewMember {
        created_at: ago(1.5),
        ..requested(1, &[LOGIN])
    };
    let f = ReviewMember {
        updated_at: ago(2.5),
        ..mine(2)
    };
    let old_failing = ReviewMember {
        updated_at: ago(9.0),
        ..mine(3)
    };
    let parked = ReviewMember {
        updated_at: ago(8.0),
        ..mine(4)
    };
    let waiting = ReviewMember {
        requested_reviewers: vec!["lena".into()],
        created_at: ago(2.0),
        ..mine(5)
    };
    let s = status([
        failing(&f),
        failing(&old_failing),
        clean(&parked, None, None),
        passing(&waiting),
    ]);
    let result = model(&items(&[review, f, old_failing, parked, waiting]), &s);
    assert!(
        !row(&result, Review, 1).stale,
        "a day and a half is not an outlier"
    );
    assert!(row(&result, Fix, 2).stale);
    assert!(row(&result, Fix, 3).stale);
    assert!(
        !row(&result, Merge, 4).stale,
        "parked rows are already set aside"
    );
    assert!(!row(&result, Waiting, 5).stale);
    assert_eq!(lane(&result, Fix).over_week, 1);
    assert_eq!(
        overview_lane_summary(lane(&result, Fix)),
        vec!["2 checks failed", "1 over a week"]
    );
    assert_eq!(
        overview_lane_summary(lane(&result, Merge)),
        vec!["1 parked"]
    );
    assert!(overview_lane_summary(lane(&result, Review)).is_empty());
}

#[test]
fn at_real_volume_the_flag_is_rare() {
    let mut prs = vec![];
    let mut s = Status::new();
    let mut add = |pr: ReviewMember, v: QueueSignals| {
        s.insert(pr.url.clone(), v);
        prs.push(pr);
    };
    for i in 0..16u64 {
        let pr = ReviewMember {
            updated_at: ago(5.0 + (i % 4) as f64),
            ..mine(100 + i)
        };
        let v = clean(&pr, None, None);
        add(pr, v);
    }
    for i in 0..18u64 {
        let pr = ReviewMember {
            updated_at: ago(if i < 3 { 0.2 } else { 10.0 + (i % 3) as f64 }),
            ..mine(200 + i)
        };
        let v = failing(&pr);
        add(pr, v);
    }
    for i in 0..5u64 {
        let pr = ReviewMember {
            requested_reviewers: vec!["lena".into()],
            created_at: ago(if i == 0 { 10.0 } else { 0.1 }),
            ..mine(300 + i)
        };
        let v = passing(&pr);
        add(pr, v);
    }
    prs.push(ReviewMember {
        created_at: ago(14.0),
        ..requested(400, &[LOGIN])
    });
    prs.push(ReviewMember {
        created_at: ago(0.5),
        ..requested(401, &[LOGIN])
    });
    let result = model(&items(&prs), &s);
    let rows: Vec<_> = result
        .lanes
        .iter()
        .flat_map(|l| l.rows.iter().chain(&l.parked))
        .collect();
    assert_eq!(rows.len(), 41);
    assert_eq!(
        rows.iter()
            .filter(|r| t0() - r.since >= 3 * 86_400_000)
            .count(),
        33
    );
    assert_eq!(rows.iter().filter(|r| r.stale).count(), 17);
    assert_eq!(
        lane(&result, Merge).rows.iter().filter(|r| r.stale).count(),
        0
    );
    assert_eq!(
        overview_lane_summary(lane(&result, Fix)),
        vec!["18 checks failed", "15 over a week"]
    );
    assert_eq!(
        overview_lane_summary(lane(&result, Merge)),
        vec!["16 parked"]
    );
}

#[test]
fn a_reason_most_rows_share_moves_to_the_heading() {
    use OverviewReason::*;
    let failing_prs: Vec<_> = (1..=3).map(mine).collect();
    let conflicted = mine(4);
    let mut s = status(failing_prs.iter().map(failing));
    s.insert(
        conflicted.url.clone(),
        signals(
            &conflicted,
            Opts {
                checks: ChecksState::Success,
                mergeable: "CONFLICTING",
                merge_state: "DIRTY",
                ..Default::default()
            },
        ),
    );
    let mut list = failing_prs.clone();
    list.push(conflicted);
    let result = model(&items(&list), &s);
    let fix = lane(&result, Fix);
    assert_eq!(
        fix.dominant,
        Some(Dominant {
            reason: ChecksFailed,
            count: 3
        })
    );
    assert_eq!(overview_lane_summary(fix), vec!["3 checks failed"]);
    let shown: BTreeMap<u64, Vec<OverviewReason>> = fix
        .rows
        .iter()
        .map(|r| (r.focus.number, r.shown.clone()))
        .collect();
    assert_eq!(
        shown,
        BTreeMap::from([(1, vec![]), (2, vec![]), (3, vec![]), (4, vec![Conflicts])])
    );
    // The lane name still implies its own reason, and a lane without a majority keeps every reason.
    assert_eq!(
        row_reasons(Review, &[ReviewRequested, UpdatedSinceReview], None),
        vec![UpdatedSinceReview]
    );
    assert_eq!(
        dominant_reason(Fix, &[vec![ChecksFailed], vec![Conflicts]]),
        None
    );
    assert_eq!(
        dominant_reason(Fix, &[vec![ChecksFailed]]),
        None,
        "one row is not a pattern"
    );
    assert_eq!(
        dominant_reason(
            Review,
            &[vec![UpdatedSinceReview], vec![UpdatedSinceReview]]
        ),
        None,
        "Review keeps its own words"
    );
    let alone = model(
        &[item(failing_prs[0].clone())],
        &status([failing(&failing_prs[0])]),
    );
    assert_eq!(lane(&alone, Fix).rows[0].shown, vec![ChecksFailed]);
}

#[test]
fn repository_and_pr_are_one_short_token() {
    assert_eq!(repo_name("klanggames/web-seed-portal"), "web-seed-portal");
    assert_eq!(repo_name("solo"), "solo");
    let pr = ReviewMember {
        repo: "klanggames/web-seed-portal".into(),
        ..mine(1994)
    };
    let result = model(&[item(pr.clone())], &status([failing(&pr)]));
    assert_eq!(
        overview_ref(&lane(&result, Fix).rows[0]),
        OverviewRef {
            repo: "web-seed-portal".into(),
            number: "#1994".into(),
            title: "klanggames/web-seed-portal #1994".into()
        }
    );
}

#[test]
fn a_row_describes_itself_in_one_sentence() {
    let failing_prs: Vec<_> = (1..=3)
        .map(|n| ReviewMember {
            repo: "klanggames/web-seed-portal".into(),
            updated_at: ago(11.0),
            ..mine(n)
        })
        .collect();
    let waiting = ReviewMember {
        requested_reviewers: vec!["lena".into()],
        created_at: ago(4.0),
        ..mine(4)
    };
    let req = ReviewMember {
        created_at: ago(0.25),
        author: "maya".into(),
        ..requested(5, &[LOGIN])
    };
    let ready = mine(6);
    let mut s = status(failing_prs.iter().map(failing));
    s.insert(waiting.url.clone(), passing(&waiting));
    s.insert(
        ready.url.clone(),
        clean(
            &ready,
            Some("APPROVED"),
            Some(vec![("1", "lena", "APPROVED", None)]),
        ),
    );
    let mut list = failing_prs;
    list.extend([waiting, req, ready]);
    let result = model(&items(&list), &s);
    let fix = &lane(&result, Fix).rows[0];
    assert!(
        fix.shown.is_empty(),
        "the heading carries \"checks failed\""
    );
    assert_eq!(
        overview_row_description(fix),
        "Checks failed, web-seed-portal #1, waiting 11 days, stale"
    );
    assert_eq!(
        overview_row_description(&lane(&result, Waiting).rows[0]),
        "Awaiting review, r #4, on lena, waiting 4 days, consider a nudge"
    );
    assert_eq!(
        overview_row_description(&lane(&result, Review).rows[0]),
        "r #5, by maya, waiting 6 hours"
    );
    assert_eq!(
        overview_row_description(&lane(&result, Merge).rows[0]),
        "Approved by lena, r #6, waiting 1 hour"
    );
    assert_eq!(
        overview_row_detail(&lane(&result, Waiting).rows[0]),
        "r #4 · Awaiting review · on lena · Nudge?"
    );
    assert_eq!(
        ["now", "1 m", "5 h", "1 d", "3 w"].map(spoken_waiting),
        ["just now", "1 minute", "5 hours", "1 day", "3 weeks"]
    );
}

#[test]
fn lane_count_changes_are_announced_briefly() {
    let before = counts(2, 0, 3, 1, 4);
    assert_eq!(overview_count_change(&before, &before), "");
    assert_eq!(
        overview_count_change(&before, &counts(1, 0, 3, 2, 4)),
        "Merge 1, was 2. Fix 2, was 1."
    );
}

#[test]
fn edge_cases_no_author_a_long_repository_name_and_a_thousand_prs() {
    let ghost = ReviewMember {
        author: String::new(),
        ..requested(1, &[LOGIN])
    };
    assert_eq!(
        lane(&model(&[item(ghost)], &Status::new()), Review).rows[0].person,
        None
    );
    let long = ReviewMember {
        repo: "an-organisation-with-a-long-name/a-repository-name-that-goes-on-for-a-while".into(),
        ..mine(2)
    };
    let result = model(&[item(long.clone())], &status([failing(&long)]));
    let r = overview_ref(&lane(&result, Fix).rows[0]);
    assert_eq!(r.repo, "a-repository-name-that-goes-on-for-a-while");
    assert_eq!(
        r.title,
        "an-organisation-with-a-long-name/a-repository-name-that-goes-on-for-a-while #2"
    );
    let many: Vec<_> = (0..1000u64)
        .map(|i| ReviewMember {
            updated_at: ago((i % 20) as f64),
            ..mine(1000 + i)
        })
        .collect();
    let s = status(many.iter().enumerate().map(|(i, pr)| {
        if i % 2 == 1 {
            failing(pr)
        } else {
            clean(pr, None, None)
        }
    }));
    let started = std::time::Instant::now();
    let big = model(&items(&many), &s);
    assert!(
        started.elapsed().as_millis() < 1500,
        "a thousand PRs build quickly"
    );
    assert_eq!(big.counts[&Fix] + big.counts[&Merge] + big.parked, 1000);
    let none = model(&[], &Status::new());
    assert_eq!((none.actionable, none.parked), (0, 0));
}

#[test]
fn the_stale_label_is_a_word_and_waiting_on_others_asks_whether_to_nudge() {
    assert_eq!(overview_stale_label(Waiting, true), Some("Nudge?"));
    for l in [Merge, Answer, Review, Fix] {
        assert_eq!(overview_stale_label(l, true), Some("Stale"));
    }
    assert_eq!(overview_stale_label(Waiting, false), None);
}

// ── overview-frontpage.test.ts ──

/// A lane model with just what the briefing reads: rows with a person and reasons.
type Rows<'a> = Vec<(Option<&'a str>, Vec<OverviewReason>)>;

fn lanes(spec: &[(OverviewLane, Rows)], parked: usize) -> OverviewModel {
    let states: Vec<OverviewLaneState> = OVERVIEW_LANES
        .iter()
        .map(|&l| OverviewLaneState {
            lane: l,
            rows: spec
                .iter()
                .filter(|(x, _)| *x == l)
                .flat_map(|(_, rows)| rows.iter())
                .map(|(person, reasons)| OverviewRow {
                    lane: l,
                    person: person.map(Into::into),
                    reasons: reasons.clone(),
                    ..Default::default()
                })
                .collect(),
            parked: if l == Merge {
                (0..parked).map(|_| OverviewRow::default()).collect()
            } else {
                vec![]
            },
            over_week: 0,
            dominant: None,
        })
        .collect();
    OverviewModel {
        counts: states.iter().map(|s| (s.lane, s.rows.len())).collect(),
        lanes: states,
        parked,
        ..Default::default()
    }
}

fn people(names: &[Option<&'static str>]) -> Vec<(Option<&'static str>, Vec<OverviewReason>)> {
    names.iter().map(|n| (*n, vec![])).collect()
}

fn blank(n: usize) -> Vec<(Option<&'static str>, Vec<OverviewReason>)> {
    people(&vec![None; n])
}

#[test]
fn the_briefing_names_who_waits_counts_reviews_and_merges_and_mentions_failed_checks_only_when_there_are_any()
 {
    use OverviewReason::*;
    assert_eq!(
        overview_briefing(&lanes(
            &[
                (Answer, people(&[Some("lena")])),
                (Review, blank(2)),
                (Merge, blank(4))
            ],
            0
        )),
        "lena is waiting on your reply, and 2 reviews are waiting on you. 4 PRs are approved and ready to merge."
    );
    assert_eq!(
        overview_briefing(&lanes(
            &[
                (Merge, blank(1)),
                (
                    Fix,
                    vec![
                        (None, vec![ChecksFailed]),
                        (None, vec![Conflicts]),
                        (None, vec![ChecksFailed, Conflicts])
                    ]
                )
            ],
            0
        )),
        "1 PR is approved and ready to merge, and 2 have failed checks."
    );
    assert_eq!(
        overview_briefing(&lanes(&[(Fix, vec![(None, vec![ChecksFailed])])], 0)),
        "1 PR has failed checks."
    );
    assert_eq!(
        overview_briefing(&lanes(
            &[(Fix, vec![(None, vec![Conflicts]), (None, vec![Conflicts])])],
            0
        )),
        "2 PRs need a fix."
    );
    assert_eq!(
        overview_briefing(&lanes(
            &[(Merge, blank(2)), (Fix, vec![(None, vec![Conflicts])])],
            0
        )),
        "2 PRs are approved and ready to merge, and 1 needs a fix."
    );
    assert_eq!(
        overview_briefing(&lanes(&[(Review, blank(1))], 0)),
        "1 review is waiting on you."
    );
}

#[test]
fn the_briefing_names_at_most_two_people() {
    let b =
        |names: &[Option<&'static str>]| overview_briefing(&lanes(&[(Answer, people(names))], 0));
    assert_eq!(
        b(&[Some("lena"), Some("sam")]),
        "lena and sam are waiting on your reply."
    );
    assert_eq!(
        b(&[Some("lena"), Some("lena")]),
        "lena is waiting on your reply on 2 PRs."
    );
    assert_eq!(
        b(&[Some("lena"), Some("sam"), Some("lena")]),
        "lena and sam are waiting on your reply on 3 PRs."
    );
    assert_eq!(
        b(&[Some("lena"), Some("sam"), Some("maya")]),
        "lena, sam and 1 other are waiting on your reply."
    );
    assert_eq!(
        b(&[Some("lena"), Some("sam"), Some("maya"), Some("ivar"), None]),
        "lena, sam and 2 others are waiting on your reply on 5 PRs."
    );
    assert_eq!(b(&[None]), "1 PR is waiting on your reply.");
    assert_eq!(
        overview_briefing(&lanes(&[(Answer, blank(2)), (Review, blank(1))], 0)),
        "2 PRs are waiting on your reply, and 1 review is waiting on you."
    );
    // A login keeps the host's spelling, even at the start of a sentence.
    assert!(b(&[Some("zsolt-klang")]).starts_with("zsolt-klang is waiting"));
}

#[test]
fn with_nothing_actionable_the_briefing_says_so() {
    assert_eq!(
        overview_briefing(&lanes(&[], 0)),
        "Nothing needs you right now."
    );
    assert_eq!(
        overview_briefing(&lanes(&[(Waiting, blank(1))], 0)),
        "Nothing needs you right now. 1 of your PRs is waiting on others."
    );
    assert_eq!(
        overview_briefing(&lanes(&[(Waiting, blank(3))], 12)),
        "Nothing needs you right now. 3 of your PRs are waiting on others."
    );
    assert_eq!(
        overview_briefing(&lanes(&[], 4)),
        "Nothing needs you right now.",
        "parked merges are not work"
    );
}

#[test]
fn the_briefing_reads_the_real_lanes() {
    let replied = mine(1);
    let req = requested(2, &[LOGIN]);
    let ready = mine(3);
    let f = mine(4);
    let mut with_reply = signals(
        &replied,
        Opts {
            checks: ChecksState::Success,
            ..Default::default()
        },
    );
    with_reply.activity = Some(Activity {
        recent: Some(vec![RecentActivity {
            kind: ActivityKind::Comment,
            id: "c1".into(),
            at: "2026-11-13T10:00:00Z".into(),
            author: "lena".into(),
            automated: false,
            minimized: None,
            state: None,
        }]),
        ..Default::default()
    });
    let s = status([with_reply, ready_signals(&ready), failing(&f)]);
    let result = model(
        &[awaiting_reply(replied), item(req), item(ready), item(f)],
        &s,
    );
    assert_eq!(
        overview_briefing(&result),
        "lena is waiting on your reply, and 1 review is waiting on you. 1 PR is approved and ready to merge, and 1 has failed checks."
    );
}

pub fn action_fixture() -> (Vec<QueueItem>, OverviewModel) {
    let replied = mine(1);
    let req = requested(2, &[LOGIN]);
    let ready = mine(3);
    let f = mine(4);
    let waiting = ReviewMember {
        requested_reviewers: vec!["sam".into()],
        ..mine(5)
    };
    let idle = ReviewMember {
        updated_at: ago(6.0),
        ..mine(6)
    };
    let unrelated = member(7);
    // Changes requested and failing checks: Answer comes first.
    let both = mine(8);
    let list = vec![
        awaiting_reply(replied.clone()),
        item(req),
        item(ready.clone()),
        item(f.clone()),
        item(waiting.clone()),
        item(idle.clone()),
        item(unrelated),
        item(both.clone()),
    ];
    let s = status([
        passing(&replied),
        ready_signals(&ready),
        failing(&f),
        passing(&waiting),
        clean(&idle, None, None),
        signals(
            &both,
            Opts {
                checks: ChecksState::Failure,
                review: Some(("1", "maya", "CHANGES_REQUESTED")),
                ..Default::default()
            },
        ),
    ]);
    let m = model(&list, &s);
    (list, m)
}

#[test]
fn action_groups_follow_the_overview_lanes_with_parked_and_other() {
    use OverviewActionGroup as G;
    let (list, m) = action_fixture();
    let groups = overview_action_groups(&m);
    assert_eq!(
        list.iter()
            .map(|i| action_group_of(i, &groups))
            .collect::<Vec<_>>(),
        vec![
            G::Answer,
            G::Review,
            G::Merge,
            G::Fix,
            G::Waiting,
            G::Parked,
            G::Other,
            G::Answer
        ]
    );
    assert_eq!(G::Waiting.label(), "Waiting on others");
    // Sorted entries keep their order inside each group; groups follow the Overview.
    let reversed: Vec<QueueItem> = list.iter().rev().cloned().collect();
    let grouping = group_queue_items_with(&reversed, GroupBy::Action, Some(&groups)).unwrap();
    assert_eq!(
        grouping
            .groups
            .iter()
            .map(|g| (g.label.as_str(), g.count))
            .collect::<Vec<_>>(),
        vec![
            ("Answer", 2),
            ("Review", 1),
            ("Merge", 1),
            ("Fix", 1),
            ("Waiting on others", 1),
            ("Parked", 1),
            ("Other", 1)
        ]
    );
    let first_two: Vec<u64> = grouping.items[..2]
        .iter()
        .map(|i| i.subject.members[0].number)
        .collect();
    assert_eq!(first_two, vec![8, 1], "the sort holds within a group");
    // Empty groups are hidden.
    let two = group_queue_items_with(
        &[list[1].clone(), list[6].clone()],
        GroupBy::Action,
        Some(&groups),
    )
    .unwrap();
    assert_eq!(
        two.groups
            .iter()
            .map(|g| g.key.as_str())
            .collect::<Vec<_>>(),
        vec!["action:review", "action:other"]
    );
    assert_eq!(grouping.group_of[&list[0].subject.id], "action:answer");
    assert!(group_queue_items_with(&list, GroupBy::None, Some(&groups)).is_none());
}

#[test]
fn the_overview_requests_status_for_every_pr_that_can_appear_in_a_lane_your_own_first() {
    let replied = awaiting_reply(member(1));
    let req = requested(2, &[LOGIN]);
    let team = ReviewMember {
        role: Role::ReviewRequested,
        ..member(3)
    };
    let reviewed = QueueItem {
        attention: anvil_core::workbench::Attention::Updated,
        ..item(member(4))
    };
    let own: Vec<_> = (5..=9).map(mine).collect();
    let unrelated = member(10);
    let muted = mine(12);
    let closed = ReviewMember {
        state: PrState::Closed,
        ..mine(13)
    };
    let mut list = vec![replied, item(req), item(team.clone()), reviewed];
    list.extend(own.iter().cloned().map(item));
    list.extend([
        item(unrelated.clone()),
        item(muted.clone()),
        item(closed.clone()),
    ]);
    let excluded = HashSet::from([muted.url.clone()]);
    let requests = overview_status_requests(&list, LOGIN, true, Some(&excluded));
    let numbers: Vec<u64> = requests
        .iter()
        .map(|r| r.url.rsplit('/').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(numbers, vec![5, 6, 7, 8, 9, 1, 2, 3, 4]);
    assert_eq!(requests[0].head_sha, own[0].head_sha);
    // Every row in every lane, with status unknown, is requested.
    let m = model_at(&list, &Status::new(), t0(), Some(&excluded), true);
    let urls: HashSet<_> = requests.iter().map(|r| r.url.clone()).collect();
    for lane_urls in m.urls.values() {
        for u in lane_urls {
            assert!(urls.contains(u), "{u} is requested");
        }
    }
    for pr in [&unrelated, &muted, &closed] {
        assert!(!urls.contains(&pr.url), "{} is not requested", pr.number);
    }
    assert!(
        !overview_status_requests(&list, LOGIN, false, Some(&excluded))
            .iter()
            .any(|r| r.url == team.url)
    );
    assert!(overview_status_requests(&list, "", true, None).is_empty());
}
