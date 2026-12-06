//! Ported from the donor's `tests/snooze.test.ts` (pure library cases).
//!
//! Changed: the donor host's web-interface committer (`web-flow`) has no Forgejo counterpart; the own-push case
//! uses the reader as committer. The bot login is `forgejo-actions`. Presets run in `America/New_York` instead of
//! the process time zone, plus a new daylight-saving case.
//!
//! Dropped:
//! - "a stack snoozes as a group…" (185): only its group-wake half is kept (with a two-PR group built by hand);
//!   the partly snoozed stack row and merged stack member need stacks.
//! - "notifications for a snoozed PR are held…" (300): notifications
//!   are not in the port.
//! - "the menu bar leaves snoozed stack members out…" (322): no menubar.
//!
//! Moves to crates/server/tests/queue.rs (they go through the store or the workbench service):
//! - "an unreadable snooze store resets to empty, and rows are account scoped" (223): bad saved rows read as no
//!   snoozes; rows saved for `Me` read back for `ME` after a restart, and not for `bob`.
//! - "snoozed PRs leave the queue and counts, keep being watched, and Undo restores them" (247): snoozing #1 drops
//!   it from items and lists it as snoozed (not muted); Undo restores both; a reused undo token fails ("no longer be
//!   undone"); a past `until` fails ("future"); a new head on #1 brings it back with a `commits` Back reason.
//! - "a snooze that ended while the app was closed comes back on launch, silently" (279): a timed group snooze
//!   past its time is back on restart with reason `time`; a comment read after the snooze wakes it with `comment`.

use std::collections::{BTreeMap, HashSet};

use anvil_core::queue::muted_prs::summary_of;
use anvil_core::queue::signals::{
    Activity, ActivityKind, HeadActors, QueueSignals, RecentActivity,
};
use anvil_core::queue::snooze::*;
use anvil_core::workbench::{Attention, QueueItem, ReviewMember, ReviewSubject, ms_iso};
use chrono::{Datelike, TimeZone, Timelike};
use chrono_tz::America::New_York;

const ME: &str = "me";
const HOUR: i64 = 3_600_000;
fn t0() -> i64 {
    anvil_core::workbench::iso_ms("2026-11-10T12:00:00Z").unwrap()
}

fn member(number: u64) -> ReviewMember {
    ReviewMember {
        number,
        repo: "owner/repo".into(),
        url: format!("https://forgejo.example/owner/repo/pulls/{number}"),
        title: format!("PR {number}"),
        author: "lena".into(),
        head_sha: format!("head-{number}"),
        created_at: ms_iso(t0() - 2 * HOUR),
        updated_at: ms_iso(t0() - HOUR),
        ..Default::default()
    }
}

fn signals(m: &ReviewMember, f: impl FnOnce(&mut QueueSignals)) -> QueueSignals {
    let mut s = QueueSignals {
        url: m.url.clone(),
        head_sha: m.head_sha.clone(),
        checked_at: t0() + HOUR,
        latest_review: Some(None),
        activity: Some(Activity {
            recent: Some(vec![]),
            ..Default::default()
        }),
        checks: serde_json::from_value(serde_json::json!({"state":"success","passed":1,"total":1}))
            .unwrap(),
        ..Default::default()
    };
    f(&mut s);
    s
}

fn recent(events: Vec<RecentActivity>) -> impl FnOnce(&mut QueueSignals) {
    move |s| {
        s.activity = Some(Activity {
            recent: Some(events),
            ..Default::default()
        })
    }
}

fn checks(json: serde_json::Value) -> anvil_core::queue::signals::Checks {
    serde_json::from_value(json).unwrap()
}

fn entry(m: &ReviewMember) -> SnoozeEntry {
    SnoozeEntry {
        member: summary_of(m),
        group: m.url.clone(),
        snoozed_at: t0(),
        until: None,
        on: vec![SnoozeOn::Activity],
        own: m.author == ME,
        basis: snooze_basis(m, None, ME),
    }
}

fn event(review: bool, author: &str, minutes: i64) -> RecentActivity {
    RecentActivity {
        kind: if review {
            ActivityKind::Review
        } else {
            ActivityKind::Comment
        },
        id: format!("{review}-{author}-{minutes}"),
        at: ms_iso(t0() + minutes * 60_000),
        author: author.into(),
        automated: false,
        minimized: None,
        state: None,
    }
}

fn wake(e: &SnoozeEntry, m: &ReviewMember, s: Option<&QueueSignals>) -> Option<WakeReason> {
    observe_snooze(e, m, s, ME, false).wake
}

#[test]
fn each_wake_signal_ends_a_snooze_that_waits_for_it() {
    let pr = member(1);
    let review = signals(
        &pr,
        recent(vec![RecentActivity {
            state: Some("APPROVED".into()),
            ..event(true, "maria", 5)
        }]),
    );
    assert_eq!(
        wake(&entry(&pr), &pr, Some(&review)),
        Some(WakeReason::Review {
            actor: "maria".into()
        })
    );
    let comment = signals(&pr, recent(vec![event(false, "maria", 5)]));
    assert_eq!(
        wake(&entry(&pr), &pr, Some(&comment)),
        Some(WakeReason::Comment {
            actor: Some("maria".into())
        })
    );
    // New commits on a PR the reader did not author.
    let pushed = ReviewMember {
        head_sha: "next".into(),
        ..pr.clone()
    };
    assert_eq!(
        wake(&entry(&pr), &pushed, None),
        Some(WakeReason::Commits { actor: None })
    );
    // The reader's review requested again.
    let requested = ReviewMember {
        requested_reviewers: vec![ME.into()],
        ..pr.clone()
    };
    assert_eq!(
        wake(&entry(&pr), &requested, None),
        Some(WakeReason::Requested)
    );
    // A draft marked ready.
    let draft = ReviewMember {
        is_draft: true,
        ..member(2)
    };
    assert_eq!(
        wake(
            &entry(&draft),
            &ReviewMember {
                is_draft: false,
                ..draft.clone()
            },
            None
        ),
        Some(WakeReason::Ready)
    );
    // Status saved before recent activity was read: the comment total rose.
    let legacy = SnoozeEntry {
        basis: snooze_basis(&pr, Some(&signals(&pr, |s| s.comments = 2)), ME),
        ..entry(&pr)
    };
    let three = signals(&pr, |s| {
        s.comments = 3;
        s.activity = None;
    });
    assert_eq!(
        wake(&legacy, &pr, Some(&three)),
        Some(WakeReason::Comment { actor: None })
    );
    // Nothing new: no wake.
    assert_eq!(
        observe_snooze(&entry(&pr), &pr, Some(&signals(&pr, |_| {})), ME, false),
        ObserveResult::default()
    );
}

#[test]
fn checks_finish_wakes_your_own_pr_failure_at_once_a_pass_only_when_seen_twice() {
    let own = ReviewMember {
        author: ME.into(),
        ..member(3)
    };
    let running = signals(&own, |s| {
        s.checked_at = t0() - 60_000;
        s.checks = checks(serde_json::json!({"state":"pending","passed":0,"running":1,"total":1}));
    });
    let mut snooze = SnoozeEntry {
        on: vec![SnoozeOn::Checks],
        basis: snooze_basis(&own, Some(&running), ME),
        ..entry(&own)
    };
    assert!(snooze.basis.checks.as_ref().unwrap().armed);
    let failed = signals(&own, |s| {
        s.checks = checks(serde_json::json!({"state":"failure","passed":0,"failed":1,"total":1}))
    });
    assert_eq!(
        wake(&snooze, &own, Some(&failed)),
        Some(WakeReason::Checks {
            state: ChecksOutcome::Failed
        })
    );
    // A pass is kept, then confirmed by a later read.
    let first = observe_snooze(
        &snooze,
        &own,
        Some(&signals(&own, |s| s.checked_at = t0() + HOUR)),
        ME,
        false,
    );
    assert_eq!(first.wake, None);
    snooze = first.entry.expect("pass recorded");
    // A pending run between two workflows resets the pass.
    let between = signals(&own, |s| {
        s.checked_at = t0() + HOUR + 1;
        s.checks = checks(serde_json::json!({"state":"pending","passed":1,"running":1,"total":2}));
    });
    let between = observe_snooze(&snooze, &own, Some(&between), ME, false);
    assert_eq!(between.wake, None);
    assert_eq!(between.entry.unwrap().basis.checks.unwrap().success, None);
    let again = signals(&own, |s| s.checked_at = t0() + 2 * HOUR);
    assert_eq!(
        wake(&snooze, &own, Some(&again)),
        Some(WakeReason::Checks {
            state: ChecksOutcome::Passed
        })
    );
    // Checks that had already finished at snooze time do not wake it.
    let settled_basis = snooze_basis(
        &own,
        Some(&signals(&own, |s| s.checked_at = t0() - 60_000)),
        ME,
    );
    let settled = SnoozeEntry {
        on: vec![SnoozeOn::Checks],
        basis: settled_basis,
        ..entry(&own)
    };
    assert_eq!(
        wake(
            &settled,
            &own,
            Some(&signals(&own, |s| s.checked_at = t0() + HOUR))
        ),
        None
    );
    // Status of an older head never counts.
    let old = signals(&own, |s| {
        s.checked_at = t0() + 3 * HOUR;
        s.head_sha = "old".into();
    });
    assert_eq!(wake(&snooze, &own, Some(&old)), None);
    // Checks are for your own PRs only.
    let theirs = member(4);
    let failing = signals(&theirs, |s| {
        s.checks = checks(serde_json::json!({"state":"failure","passed":0,"total":1}))
    });
    assert_eq!(
        wake(
            &SnoozeEntry {
                on: vec![SnoozeOn::Checks],
                ..entry(&theirs)
            },
            &theirs,
            Some(&failing)
        ),
        None
    );
}

#[test]
fn your_own_actions_bots_and_status_from_before_the_snooze_never_wake_a_pr() {
    let pr = member(5);
    let quiet = |events: Vec<RecentActivity>, f: &dyn Fn(&mut QueueSignals)| {
        let s = signals(&pr, |s| {
            s.activity = Some(Activity {
                recent: Some(events),
                ..Default::default()
            });
            f(s);
        });
        wake(&entry(&pr), &pr, Some(&s))
    };
    assert_eq!(
        quiet(vec![event(false, ME, 5), event(true, "ME", 6)], &|_| {}),
        None
    );
    let bot = |author: &str, m| RecentActivity {
        automated: true,
        ..event(false, author, m)
    };
    assert_eq!(
        quiet(
            vec![bot("renovate[bot]", 5), bot("forgejo-actions", 6)],
            &|_| {}
        ),
        None
    );
    assert_eq!(
        quiet(
            vec![RecentActivity {
                minimized: Some(true),
                ..event(false, "maria", 5)
            }],
            &|_| {}
        ),
        None
    );
    // A comment made before the snooze.
    assert_eq!(quiet(vec![event(false, "maria", -5)], &|_| {}), None);
    // Status read before the snooze.
    assert_eq!(
        quiet(vec![event(false, "maria", 5)], &|s| s.checked_at = t0() - 1),
        None
    );
    // The reader's own push, and a bot's.
    let next = ReviewMember {
        head_sha: "next".into(),
        ..pr.clone()
    };
    let pushed_by = |author: &str, committer: Option<&str>| {
        signals(&next, |s| {
            s.activity = Some(Activity {
                head: Some(HeadActors {
                    author: Some(author.into()),
                    committer: committer.map(Into::into),
                }),
                ..Default::default()
            })
        })
    };
    assert_eq!(
        wake(&entry(&pr), &next, Some(&pushed_by(ME, Some(ME)))),
        None
    );
    assert_eq!(
        wake(
            &entry(&pr),
            &next,
            Some(&pushed_by("dependabot[bot]", None))
        ),
        None
    );
    // A write the reader made in Anvil moves the basis instead.
    let draft = ReviewMember {
        is_draft: true,
        author: ME.into(),
        ..member(6)
    };
    let own = observe_snooze(
        &entry(&draft),
        &ReviewMember {
            is_draft: false,
            ..draft.clone()
        },
        None,
        ME,
        true,
    );
    assert_eq!(own.wake, None);
    assert!(!own.entry.unwrap().basis.is_draft);
    // A timed snooze ends on a review or request, not on comments or commits.
    let timed = SnoozeEntry {
        on: vec![],
        until: Some(t0() + 24 * HOUR),
        ..entry(&pr)
    };
    assert_eq!(wake(&timed, &next, None), None);
    assert_eq!(
        wake(
            &timed,
            &pr,
            Some(&signals(&pr, recent(vec![event(false, "maria", 5)])))
        ),
        None
    );
    assert!(matches!(
        wake(
            &timed,
            &pr,
            Some(&signals(&pr, recent(vec![event(true, "maria", 5)])))
        ),
        Some(WakeReason::Review { .. })
    ));
    // Merged or closed: the snooze ends silently.
    let merged = ReviewMember {
        merged: true,
        ..pr.clone()
    };
    assert_eq!(
        observe_snooze(&entry(&pr), &merged, None, ME, false),
        ObserveResult {
            end: true,
            ..Default::default()
        }
    );
}

#[test]
fn times_and_ceilings_a_signal_only_snooze_returns_after_14_days() {
    let pr = member(7);
    let timed: SnoozeEntries = [(
        pr.url.clone(),
        SnoozeEntry {
            on: vec![],
            until: Some(t0() + HOUR),
            ..entry(&pr)
        },
    )]
    .into();
    assert!(due_wakes(&timed, t0() + HOUR - 1).is_empty());
    assert_eq!(due_wakes(&timed, t0() + HOUR)[0].reason, WakeReason::Time);
    let open: SnoozeEntries = [(pr.url.clone(), entry(&pr))].into();
    assert!(due_wakes(&open, t0() + SNOOZE_CEILING_MS - 1).is_empty());
    let wake = due_wakes(&open, t0() + SNOOZE_CEILING_MS).remove(0);
    assert_eq!(wake.reason, WakeReason::Ceiling);
    let back = SnoozeBack {
        reason: wake.reason,
        at: t0() + SNOOZE_CEILING_MS,
        snoozed_at: t0(),
        via: None,
    };
    assert_eq!(
        back_line(&back),
        "Back: no activity for 14 days · snoozed 14 days"
    );
    let row = |on: Vec<SnoozeOn>, until| SnoozedPr {
        on,
        until,
        snoozed_at: t0(),
        ..Default::default()
    };
    assert!(
        wakes_line(&row(vec![SnoozeOn::Activity], None), t0(), &New_York)
            .starts_with("Wakes on new activity, or ")
    );
    assert!(
        wakes_line(&row(vec![], Some(t0() + HOUR)), t0(), &New_York)
            .ends_with(", or on a new review or review request")
    );
}

#[test]
fn a_group_snoozes_together_a_signal_on_any_member_wakes_all() {
    let (a, b, c) = (member(10), member(11), member(12));
    let mut entries: SnoozeEntries = [&a, &b]
        .into_iter()
        .map(|m| {
            (
                m.url.clone(),
                SnoozeEntry {
                    group: "group".into(),
                    ..entry(m)
                },
            )
        })
        .collect();
    entries.insert(c.url.clone(), entry(&c));
    let requested = ReviewMember {
        requested_reviewers: vec![ME.into()],
        ..b.clone()
    };
    let changes = observe_snoozes(&entries, &[(&requested, None)], ME, false);
    assert_eq!(changes.wakes.len(), 1);
    let mut urls = changes.wakes[0].urls.clone();
    urls.sort();
    assert_eq!(urls, vec![a.url.clone(), b.url.clone()]);
    assert_eq!(changes.wakes[0].trigger, b.url);
    // Every open PR snoozed: hidden. Its Back reason rides along once it is awake.
    let item = QueueItem {
        subject: ReviewSubject::single(a.clone()),
        attention: Attention::Other,
        unread_urls: Some(vec![a.url.clone()]),
        ..Default::default()
    };
    assert_eq!(
        apply_snoozes(&item, &HashSet::from([a.url.clone()]), None),
        None
    );
    let back = SnoozeBack {
        reason: WakeReason::Ready,
        at: t0(),
        snoozed_at: t0() - HOUR,
        via: None,
    };
    let backs = BTreeMap::from([(a.url.clone(), back.clone())]);
    assert_eq!(
        apply_snoozes(&item, &HashSet::new(), Some(&backs))
            .unwrap()
            .back,
        Some(backs)
    );
    assert_eq!(apply_snoozes(&item, &HashSet::new(), None), Some(item));
}

#[test]
fn presets_are_on_the_local_calendar() {
    let at = |d, h, m| {
        New_York
            .with_ymd_and_hms(2026, 11, d, h, m, 0)
            .unwrap()
            .timestamp_millis()
    };
    let local = |ms| New_York.timestamp_millis_opt(ms).unwrap();
    let now = at(14, 15, 10); // Saturday 15:10
    let presets = snooze_presets(now, &New_York);
    assert_eq!(
        presets.iter().map(|p| p.id).collect::<Vec<_>>(),
        [PresetId::Later, PresetId::Tomorrow, PresetId::Week]
    );
    assert_eq!(
        (
            local(presets[0].until).hour(),
            local(presets[0].until).minute()
        ),
        (18, 30)
    );
    assert_eq!(local(presets[1].until).day(), 15);
    assert_eq!(local(presets[2].until).weekday(), chrono::Weekday::Mon);
    assert_eq!(local(presets[2].until).hour(), 9);
    let late = snooze_presets(at(14, 20, 0), &New_York);
    assert_eq!(
        late.iter().map(|p| p.id).collect::<Vec<_>>(),
        [PresetId::Tomorrow, PresetId::Week]
    );
    // On Sunday, next week is not tomorrow.
    let sunday = snooze_presets(at(15, 22, 0), &New_York);
    assert_eq!(local(sunday[0].until).day(), 16);
    assert_eq!(local(sunday[1].until).day(), 23);
}

#[test]
fn daylight_saving_does_not_move_nine_oclock() {
    // New in the port: US clocks fall back on Sunday 2026-11-01 at 2:00.
    let now = New_York
        .with_ymd_and_hms(2026, 10, 31, 15, 10, 0)
        .unwrap()
        .timestamp_millis();
    let presets = snooze_presets(now, &New_York);
    let tomorrow = New_York.timestamp_millis_opt(presets[1].until).unwrap();
    assert_eq!(
        (tomorrow.day(), tomorrow.hour(), tomorrow.minute()),
        (1, 9, 0)
    );
    assert_eq!(
        presets[1].until - now,
        (17 * 60 + 50) * 60_000 + HOUR,
        "the night is an hour longer"
    );
    assert_eq!(
        snooze_time(presets[1].until, now, &New_York),
        "tomorrow 9:00 AM"
    );
}
