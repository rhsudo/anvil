//! The donor's `tests/notification-fixtures.ts`: one viewer, one clock, PRs and status snapshots for the attention
//! and Overview tests. URLs are Forgejo-shaped.
#![allow(dead_code)]

use std::collections::HashMap;

use anvil_core::queue::response_needed::ResponseNeeded;
use anvil_core::queue::signals::{Checks, ChecksState, QueueSignals, Readiness, SignalReview};
use anvil_core::workbench::{QueueItem, ReviewMember, ReviewSubject, Role, iso_ms, ms_iso};

pub const LOGIN: &str = "oddur";

/// Saturday 14 November 2026, 10:00 UTC.
pub fn t0() -> i64 {
    iso_ms("2026-11-14T10:00:00Z").unwrap()
}

pub fn ago(days: f64) -> String {
    ms_iso(t0() - (days * 86_400_000.0) as i64)
}

pub fn member(n: u64) -> ReviewMember {
    ReviewMember {
        url: format!("https://forgejo.example/o/r/pulls/{n}"),
        number: n,
        repo: "o/r".into(),
        base_repo: Some("o/r".into()),
        head_repo: Some("o/r".into()),
        role: Role::Watched,
        title: format!("PR {n}"),
        author: "alice".into(),
        base_branch: "main".into(),
        head_branch: format!("feature-{n}"),
        base_sha: "base".into(),
        head_sha: format!("head-{n}"),
        created_at: "2026-11-01T00:00:00Z".into(),
        updated_at: "2026-11-14T09:00:00Z".into(),
        ..Default::default()
    }
}

pub fn mine(n: u64) -> ReviewMember {
    ReviewMember {
        author: LOGIN.into(),
        role: Role::Author,
        ..member(n)
    }
}

pub fn requested(n: u64, reviewers: &[&str]) -> ReviewMember {
    ReviewMember {
        requested_reviewers: reviewers.iter().map(|r| r.to_string()).collect(),
        ..member(n)
    }
}

pub fn item(m: ReviewMember) -> QueueItem {
    QueueItem {
        subject: ReviewSubject::single(m),
        ..Default::default()
    }
}

pub fn awaiting_reply(m: ReviewMember) -> QueueItem {
    let url = m.url.clone();
    QueueItem {
        responses: Some(
            [(
                url,
                ResponseNeeded {
                    changes_requested: false,
                    unresolved_threads: 1,
                    awaiting_reply: 1,
                    complete: true,
                },
            )]
            .into(),
        ),
        ..item(m)
    }
}

/// One reviewer's latest opinion: id, author, state, submitted at (default 2026-11-14T09:00:00Z).
pub type Opinion<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

pub struct Opts<'a> {
    pub checks: ChecksState,
    /// The newest review: id, author, state.
    pub review: Option<(&'a str, &'a str, &'a str)>,
    /// `None`: `REVIEW_REQUIRED`. `Some(None)`: no review decision.
    pub decision: Option<Option<&'a str>>,
    pub merge_state: &'a str,
    pub mergeable: &'a str,
    pub checked_at: Option<i64>,
    pub opinions: Option<Vec<Opinion<'a>>>,
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Opts {
            checks: ChecksState::Pending,
            review: None,
            decision: None,
            merge_state: "BLOCKED",
            mergeable: "MERGEABLE",
            checked_at: None,
            opinions: None,
        }
    }
}

pub fn signals(pr: &ReviewMember, o: Opts) -> QueueSignals {
    QueueSignals {
        opinions: o.opinions.map(|list| {
            list.into_iter()
                .map(|(id, author, state, at)| SignalReview {
                    url: format!("{}#pullrequestreview-{id}", pr.url),
                    author: author.into(),
                    state: state.into(),
                    submitted_at: at.unwrap_or("2026-11-14T09:00:00Z").into(),
                    head_sha: Some(pr.head_sha.clone()),
                })
                .collect()
        }),
        url: pr.url.clone(),
        head_sha: pr.head_sha.clone(),
        checked_at: o.checked_at.unwrap_or_else(t0),
        comments: 0,
        latest_review: Some(o.review.map(|(id, author, state)| SignalReview {
            url: format!("{}#pullrequestreview-{id}", pr.url),
            author: author.into(),
            state: state.into(),
            submitted_at: "2026-11-14T09:59:00Z".into(),
            head_sha: Some(pr.head_sha.clone()),
        })),
        activity: Some(Default::default()),
        checks: Checks {
            state: o.checks,
            passed: 0,
            total: 1,
            ..Default::default()
        },
        readiness: Some(Readiness {
            state: "OPEN".into(),
            is_draft: false,
            mergeable: o.mergeable.into(),
            merge_state: o.merge_state.into(),
            review_decision: match o.decision {
                None => Some("REVIEW_REQUIRED".into()),
                Some(d) => d.map(Into::into),
            },
            base_branch: pr.base_branch.clone(),
            base_sha: pr.base_sha.clone(),
            behind_by: Some(0),
            merge_queue: false,
            queue_state: None,
            held: None,
        }),
        ..Default::default()
    }
}

/// Signals for a PR Forgejo reports as ready to merge.
pub fn ready_signals(pr: &ReviewMember) -> QueueSignals {
    signals(
        pr,
        Opts {
            checks: ChecksState::Success,
            decision: Some(Some("APPROVED")),
            merge_state: "CLEAN",
            ..Default::default()
        },
    )
}

pub fn failing(pr: &ReviewMember) -> QueueSignals {
    signals(
        pr,
        Opts {
            checks: ChecksState::Failure,
            ..Default::default()
        },
    )
}

/// Checks passed, review still required.
pub fn passing(pr: &ReviewMember) -> QueueSignals {
    signals(
        pr,
        Opts {
            checks: ChecksState::Success,
            ..Default::default()
        },
    )
}

/// Checks passed and Forgejo reports CLEAN; the decision is the caller's.
pub fn clean<'a>(
    pr: &ReviewMember,
    decision: Option<&'a str>,
    opinions: Option<Vec<Opinion<'a>>>,
) -> QueueSignals {
    signals(
        pr,
        Opts {
            checks: ChecksState::Success,
            merge_state: "CLEAN",
            decision: Some(decision),
            opinions,
            ..Default::default()
        },
    )
}

pub type Status = HashMap<String, QueueSignals>;

pub fn status(entries: impl IntoIterator<Item = QueueSignals>) -> Status {
    entries.into_iter().map(|s| (s.url.clone(), s)).collect()
}
