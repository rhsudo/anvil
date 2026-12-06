//! Ported from the donor's `tests/pr-read-state.test.ts` (its store is `src/pr-read-store.ts`; here the store is the
//! pure `ReadStore`, and the server saves it).
//!
//! Moves to `crates/server/tests/pr.rs`:
//! - "read progress persists per account…" (115): progress survives a restart and is kept per account. The donor's
//!   The old host's cache clearing and stack grouping are dropped (no such cache, no stacks).
//! - "a rejected change preserves prior read progress…" (355): the server saves before it swaps the new state in.
//!
//! Dropped:
//! - "observing unchanged metadata does not clone…" (375) and "a no-op signal does not write" (385): they count calls
//!   to the donor's `structuredClone` and `fs.writeFileSync`. The return values they also check are kept below.
//! - From "unread filter combines all member conditions…" (343): the stack row; the filter cases are kept for one PR.
//! - From "your own pushes…" (278): the old host's website committer ("Update branch" on the website).

use anvil_core::pr::read_state::*;
use anvil_core::queue::filters::{
    QueueFilters, ReadStatus, matches_queue_filters, normalize_queue_filters,
};
use anvil_core::queue::signals::{
    Activity, ActivityKind, ActivityRef, Checks, ChecksState, HeadActors, QueueSignals,
    RecentActivity,
};
use anvil_core::workbench::{Attention, QueueItem, ReviewMember, ReviewSubject};
use serde_json::json;

const T0: i64 = 1_793_008_800_000; // 2026-10-26T10:00:00Z

fn url(n: u64) -> String {
    format!("https://forgejo.example/o/r/pulls/{n}")
}
fn member(n: u64) -> ReviewMember {
    ReviewMember {
        url: url(n),
        number: n,
        repo: "o/r".into(),
        title: format!("PR {n}"),
        author: "alice".into(),
        base_branch: "main".into(),
        head_branch: format!("feature-{n}"),
        base_sha: "base".into(),
        head_sha: format!("head-{n}"),
        created_at: "2026-10-25T00:00:00Z".into(),
        updated_at: "2026-10-26T00:00:00Z".into(),
        comment_count: Some(0),
        review_comment_count: Some(0),
        ..Default::default()
    }
}
fn with(n: u64, f: impl FnOnce(&mut ReviewMember)) -> ReviewMember {
    let mut m = member(n);
    f(&mut m);
    m
}

struct H {
    store: ReadStore,
    time: i64,
}
impl H {
    fn new() -> Self {
        Self {
            store: ReadStore::default(),
            time: T0,
        }
    }
    fn observe(&mut self, members: &[ReviewMember], finish: bool) -> bool {
        self.store.observe("me", members, finish, false, self.time)
    }
    fn state(&self, n: u64) -> PrReadState {
        self.store.snapshot().remove(&url(n)).unwrap()
    }
    fn unread(&self, n: u64) -> Vec<ReadReason> {
        self.state(n).unread
    }
    fn mark_with(&mut self, read: bool, receipts: Vec<PrReadState>) {
        let request = MarkPrReadRequest {
            account: "me".into(),
            read,
            receipts,
        };
        self.store.mark("me", &request).unwrap();
    }
    fn mark(&mut self) {
        let receipt = self.state(1);
        self.mark_with(true, vec![receipt]);
    }
    fn signal(&mut self, f: impl FnOnce(&mut QueueSignals)) -> QueueSignals {
        self.time += 1;
        let mut s = QueueSignals {
            url: url(1),
            head_sha: "head-1".into(),
            checked_at: self.time,
            comments: 0,
            checks: Checks {
                state: ChecksState::Success,
                passed: 1,
                total: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        f(&mut s);
        s
    }
    fn signals(&mut self, values: &[QueueSignals]) -> bool {
        self.store.signals("me", values)
    }
}

fn recent(events: Vec<RecentActivity>) -> Option<Activity> {
    Some(Activity {
        recent: Some(events),
        ..Default::default()
    })
}
fn event(kind: ActivityKind, id: &str, author: &str, at: &str) -> RecentActivity {
    RecentActivity {
        kind,
        id: id.into(),
        author: author.into(),
        at: at.into(),
        automated: false,
        minimized: None,
        state: None,
    }
}
fn review(id: &str, author: &str, at: &str, state: &str) -> RecentActivity {
    RecentActivity {
        state: Some(state.into()),
        ..event(ActivityKind::Review, id, author, at)
    }
}
fn comment(id: &str, author: &str, at: &str) -> RecentActivity {
    event(ActivityKind::Comment, id, author, at)
}
use ReadReason::*;

#[test]
fn existing_queue_initializes_quietly_later_discoveries_and_meaningful_metadata_become_unread() {
    let mut h = H::new();
    h.observe(&[member(1)], false);
    h.observe(&[member(2)], true);
    assert_eq!(h.unread(1), vec![]);
    assert_eq!(h.unread(2), vec![]);
    h.observe(&[member(3)], false);
    assert_eq!(h.unread(3), vec![New]);
    h.observe(
        &[with(1, |m| {
            (m.labels, m.updated_at) = (vec!["bug".into()], "2026-10-26T10:01:00Z".into())
        })],
        false,
    );
    assert_eq!(h.unread(1), vec![]);
    h.observe(
        &[with(1, |m| {
            m.head_sha = "new".into();
            m.is_draft = true;
            m.review_comment_count = Some(2);
            m.updated_at = "2026-10-26T10:02:00Z".into();
        })],
        false,
    );
    assert_eq!(
        h.unread(1),
        vec![Commits, State],
        "A comment count names no author, so signals decide"
    );
    h.mark();
    assert_eq!(h.unread(1), vec![]);
}

#[test]
fn acknowledgments_are_pinned_to_observed_versions_including_manual_unread_races_and_old_diffs() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    let opened = h.state(1);
    h.observe(&[with(1, |m| m.head_sha = "new".into())], false);
    h.mark_with(true, vec![opened]);
    assert_eq!(h.unread(1), vec![Commits]);
    let old_head = PrReadState {
        head_sha: "head-1".into(),
        ..h.state(1)
    };
    h.mark_with(true, vec![old_head]);
    assert_eq!(h.unread(1), vec![Commits]);
    let delayed_read = h.state(1);
    let now = h.state(1);
    h.mark_with(false, vec![now]);
    h.mark_with(true, vec![delayed_read]);
    assert_eq!(h.unread(1), vec![Manual]);
    h.mark();
    assert_eq!(h.unread(1), vec![]);
}

#[test]
fn marks_for_another_account_are_refused() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    let request = MarkPrReadRequest {
        account: "alice".into(),
        read: true,
        receipts: vec![h.state(1)],
    };
    assert!(h.store.mark("bob", &request).is_err());
}

#[test]
fn repeated_reviews_trigger_unread_ci_does_not_stale_signals_cannot_roll_state_back() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    let old = h.signal(|s| {
        s.activity = Some(Activity {
            review: Some(ActivityRef {
                id: "old".into(),
                at: "2026-10-25T00:00:00Z".into(),
                author: "alice".into(),
                state: None,
            }),
            ..Default::default()
        })
    });
    h.signals(std::slice::from_ref(&old));
    assert_eq!(h.unread(1), vec![]);
    let ci = h.signal(|s| {
        s.checks = Checks {
            state: ChecksState::Failure,
            passed: 0,
            total: 1,
            ..Default::default()
        }
    });
    h.signals(&[ci]);
    assert_eq!(h.unread(1), vec![]);
    let fresh = h.signal(|s| {
        s.activity = Some(Activity {
            review: Some(ActivityRef {
                id: "new".into(),
                at: "2026-10-26T10:01:00Z".into(),
                author: "alice".into(),
                state: None,
            }),
            ..Default::default()
        })
    });
    h.signals(std::slice::from_ref(&fresh));
    assert_eq!(h.unread(1), vec![Reviews]);
    h.mark();
    h.signals(&[old, fresh]);
    assert_eq!(h.unread(1), vec![]);
    let other = h.signal(|s| (s.head_sha, s.comments) = ("different".into(), 8));
    h.signals(&[other]);
    assert_eq!(h.unread(1), vec![]);
}

#[test]
fn comment_counts_alone_never_mark_unread_each_new_comment_is_judged_by_its_author() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    h.observe(
        &[with(1, |m| {
            (m.comment_count, m.review_comment_count) = (Some(4), Some(6));
            m.updated_at = "2026-10-26T10:01:00Z".into();
        })],
        false,
    );
    assert_eq!(
        h.unread(1),
        vec![],
        "Counts rose, but whose comments they are is unknown"
    );
    // Bob comments, then you reply on Forgejo before the next poll: Bob's comment is still news.
    let s = h.signal(|s| {
        s.comments = 10;
        s.activity = recent(vec![
            comment("c1", "bob", "2026-10-26T10:00:30Z"),
            comment("c2", "me", "2026-10-26T10:00:40Z"),
        ]);
    });
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![Comments]);
    h.mark();
    let s = h.signal(|s| {
        s.comments = 11;
        s.activity = recent(vec![
            comment("c1", "bob", "2026-10-26T10:00:30Z"),
            comment("c2", "me", "2026-10-26T10:00:40Z"),
            comment("c3", "ME", "2026-10-26T10:00:50Z"),
        ]);
    });
    h.signals(&[s]);
    assert_eq!(
        h.unread(1),
        vec![],
        "Your own comment from any client is not news"
    );
}

#[test]
fn bot_comments_and_hidden_comments_do_not_mark_a_pr_unread() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    let ci: Vec<RecentActivity> = (0..7)
        .map(|i| RecentActivity {
            automated: true,
            ..comment(
                &format!("ci-{i}"),
                "forgejo-actions",
                &format!("2026-10-26T10:0{i}:30Z"),
            )
        })
        .collect();
    let s = h.signal(|s| (s.comments, s.activity) = (7, recent(ci.clone())));
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![]);
    let mut more = ci.clone();
    more.push(RecentActivity {
        minimized: Some(true),
        ..comment("hidden", "carol", "2026-10-26T10:08:00Z")
    });
    more.push(RecentActivity {
        automated: true,
        ..review("bot", "review-bot", "2026-10-26T10:09:00Z", "COMMENTED")
    });
    let s = h.signal(|s| (s.comments, s.activity) = (9, recent(more)));
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![]);
    // Signals that carry only the newest event: a `[bot]` login is still a bot.
    let s = h.signal(|s| {
        s.activity = Some(Activity {
            comment: Some(ActivityRef {
                id: "legacy".into(),
                at: "2026-10-26T10:10:00Z".into(),
                author: "renovate[bot]".into(),
                state: None,
            }),
            ..Default::default()
        })
    });
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![]);
    let s = h.signal(|s| {
        s.activity = recent(vec![
            RecentActivity {
                automated: true,
                ..comment("legacy", "renovate[bot]", "2026-10-26T10:10:00Z")
            },
            comment("human", "carol", "2026-10-26T10:11:00Z"),
        ])
    });
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![Comments]);
}

#[test]
fn reviews_inline_replies_read_as_comments_decisions_as_reviews_your_own_never() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    let own = review("r-own", "me", "2026-10-26T10:01:00Z", "COMMENTED");
    let reply = review("r-bob", "bob", "2026-10-26T10:02:00Z", "COMMENTED");
    let s = h.signal(|s| s.activity = recent(vec![own.clone()]));
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![], "Your reply on Forgejo");
    let s = h.signal(|s| s.activity = recent(vec![own.clone(), reply.clone()]));
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![Comments], "Bob's inline reply");
    h.mark();
    let decision = |state: &str| review("r-bob-2", "bob", "2026-10-26T10:03:00Z", state);
    let s = h.signal(|s| {
        s.activity = recent(vec![
            own.clone(),
            reply.clone(),
            decision("CHANGES_REQUESTED"),
        ])
    });
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![Reviews]);
    h.mark();
    // A dismissal changes the state of a review already seen.
    let s = h.signal(|s| s.activity = recent(vec![own, reply, decision("DISMISSED")]));
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![Reviews]);
}

#[test]
fn your_own_pushes_do_not_mark_a_pr_unread_pushes_by_others_do() {
    let mut h = H::new();
    let mine = |f: &dyn Fn(&mut ReviewMember)| {
        let mut m = with(1, |m| m.author = "me".into());
        f(&mut m);
        m
    };
    h.observe(&[mine(&|_| {}), member(2)], true);
    let push = |h: &mut H, n: u64, head: &str, author: &str, committer: &str, at: &str| {
        let m = if n == 1 {
            mine(&|m| (m.head_sha, m.updated_at) = (head.into(), at.into()))
        } else {
            with(2, |m| (m.head_sha, m.updated_at) = (head.into(), at.into()))
        };
        h.observe(&[m], false);
        h.signal(|s| {
            (s.url, s.head_sha) = (url(n), head.into());
            s.activity = Some(Activity {
                head: Some(HeadActors {
                    author: Some(author.into()),
                    committer: Some(committer.into()),
                }),
                ..Default::default()
            });
        })
    };
    // Your PR, pushed from a terminal: nothing shows before or after the author is known.
    let terminal = push(&mut h, 1, "head-mine", "me", "me", "2026-10-26T10:01:00Z");
    assert_eq!(h.unread(1), vec![]);
    h.signals(&[terminal]);
    assert_eq!(h.unread(1), vec![]);
    // A colleague pushes to your PR.
    let bob = push(&mut h, 1, "head-bob", "bob", "bob", "2026-10-26T10:03:00Z");
    h.signals(&[bob]);
    assert_eq!(h.unread(1), vec![Commits]);
    // Someone else's PR: unread at once, and undone when the head turns out to be your push.
    let other = push(&mut h, 2, "head-2-mine", "me", "me", "2026-10-26T10:04:00Z");
    assert_eq!(h.unread(2), vec![Commits]);
    h.signals(&[other]);
    assert_eq!(h.unread(2), vec![]);
    let rebased = push(&mut h, 2, "head-2-bob", "bob", "me", "2026-10-26T10:05:00Z");
    h.signals(&[rebased]);
    assert_eq!(
        h.unread(2),
        vec![Commits],
        "You rebased Bob's commit: still his change"
    );
    // A PR you opened yourself is not "New PR".
    h.observe(&[with(3, |m| m.author = "ME".into()), member(4)], false);
    assert_eq!(h.unread(3), vec![]);
    assert_eq!(h.unread(4), vec![New]);
}

#[test]
fn successful_own_actions_do_not_generate_unread_but_preserve_already_unseen_work() {
    let mut h = H::new();
    h.observe(&[member(1)], true);
    let posted = format!("{}#issuecomment-9", url(1));
    h.store.own_review(&url(1), &posted);
    let s = h.signal(|s| {
        s.activity = recent(vec![
            review("other", "bob", "2026-10-26T10:00:30Z", "APPROVED"),
            // A review posted through Anvil, reported under a login that differs from the account.
            review(&posted, "renamed", "2026-10-26T10:01:00Z", "COMMENTED"),
        ])
    });
    h.signals(&[s]);
    assert_eq!(h.unread(1), vec![Reviews], "Bob's approval remains unread");
    h.mark();
    let own_rebase = with(1, |m| {
        m.head_sha = "own-rebase".into();
        m.updated_at = "2026-10-26T10:03:00Z".into();
        m.review_comment_count = Some(3);
    });
    h.store.observe("me", &[own_rebase], false, true, h.time);
    assert_eq!(h.unread(1), vec![]);
}

#[test]
fn unread_filter_matches_the_pr_and_is_normalized_for_saved_views() {
    let item = QueueItem {
        subject: ReviewSubject::single(member(2)),
        attention: Attention::Other,
        unread_urls: Some(vec![url(2)]),
        ..Default::default()
    };
    let filters = QueueFilters {
        read_status: ReadStatus::Unread,
        ..Default::default()
    };
    let matches = |f: &QueueFilters| matches_queue_filters(&item, f, 0, None, None);
    assert!(matches(&filters));
    assert!(!matches(&QueueFilters {
        author: "bob".into(),
        ..filters.clone()
    }));
    assert!(matches(&QueueFilters {
        author: "alice".into(),
        ..filters.clone()
    }));
    assert_eq!(
        normalize_queue_filters(&json!({ "readStatus": "unread" })).read_status,
        ReadStatus::Unread
    );
    assert_eq!(
        normalize_queue_filters(&json!({ "unreadOnly": true })).read_status,
        ReadStatus::Unread
    );
    assert_eq!(
        normalize_queue_filters(&json!({})).read_status,
        ReadStatus::All
    );
    assert_eq!(
        unread_description(&[Commits, Comments]),
        "New commits and new comments since your last visit"
    );
}

#[test]
fn a_repeated_signal_changes_nothing() {
    let mut h = H::new();
    h.observe(&(1..=3).map(member).collect::<Vec<_>>(), true);
    assert!(!h.observe(&(1..=3).map(member).collect::<Vec<_>>(), true));
    let seen = h.signal(|s| s.comments = 2);
    assert!(h.signals(std::slice::from_ref(&seen)));
    assert!(!h.signals(&[seen]), "A repeated signal changes nothing");
    let other = h.signal(|s| (s.head_sha, s.comments) = ("another-head".into(), 9));
    assert!(!h.signals(&[other]));
    let s = h.signal(|s| {
        (s.comments, s.activity) = (3, recent(vec![comment("c", "bob", "2026-10-26T10:05:00Z")]))
    });
    assert!(h.signals(&[s]));
    assert_eq!(h.unread(1), vec![Comments]);
    assert_eq!(h.unread(2), vec![], "Untouched entries keep their state");
}
