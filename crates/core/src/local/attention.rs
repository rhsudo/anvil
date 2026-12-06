//! Ported from the donor's `lib/attention.ts`: what needs the user's action on one PR, as the Overview lanes read it.
//!
//! Not ported: `attentionItems`, `attentionSummary`, `badgeCount` (the menu bar, dropped), `attentionTarget` (deep
//! links, G15), `explanationFor` and the `explanation-ready` kind (AI explanations, G7), and the `restack` kind
//! (stacks, dropped). The kinds' identity tokens are kept, as notifications would compare them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::pr::merge_conflicts::{MergeConflictState, merge_conflict_state};
use crate::pr::merge_readiness::merge_readiness;
use crate::queue::signals::{ChecksState, QueueSignals, change_requests};
use crate::workbench::{Attention, PrState, QueueItem, ReviewMember, Role};

/// Declared highest rank first: the order picks a row's headline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttentionKind {
    ReviewRequested,
    UpdatedSinceReview,
    ChangesRequested,
    ChecksFailed,
    Conflicts,
    /// Not in the donor: the base branch's rules require an up-to-date branch and the PR is behind (`BEHIND`).
    UpdateRequired,
    Replies,
    ReadyToMerge,
}

pub const ATTENTION_RANK: [AttentionKind; 8] = [
    AttentionKind::ReviewRequested,
    AttentionKind::UpdatedSinceReview,
    AttentionKind::ChangesRequested,
    AttentionKind::ChecksFailed,
    AttentionKind::Conflicts,
    AttentionKind::UpdateRequired,
    AttentionKind::Replies,
    AttentionKind::ReadyToMerge,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttentionGroup {
    Review,
    Fix,
    Ready,
}

impl AttentionKind {
    pub fn group(self) -> AttentionGroup {
        use AttentionKind::*;
        match self {
            ReviewRequested | UpdatedSinceReview => AttentionGroup::Review,
            ChangesRequested | ChecksFailed | Conflicts | UpdateRequired | Replies => {
                AttentionGroup::Fix
            }
            ReadyToMerge => AttentionGroup::Ready,
        }
    }

    pub fn label(self) -> &'static str {
        use AttentionKind::*;
        match self {
            ReviewRequested => "Review requested",
            UpdatedSinceReview => "Updated since your review",
            ChangesRequested => "Changes requested",
            ChecksFailed => "Checks failed",
            Conflicts => "Merge conflicts",
            UpdateRequired => "Update required",
            Replies => "Awaiting your reply",
            ReadyToMerge => "Ready to merge",
        }
    }
}

/// Signals older than this are not used for status kinds: the row says so instead.
pub const ATTENTION_SIGNALS_MAX_AGE: i64 = 30 * 60_000;

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn is_open(m: &ReviewMember) -> bool {
    m.state == PrState::Open && !m.merged
}

pub fn is_own_pr(member: &ReviewMember, login: &str) -> bool {
    same(&member.author, login)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewRequest {
    Direct,
    /// The review-requested search found it without naming the user: a team request.
    Team,
}

pub fn review_request(member: &ReviewMember, login: &str) -> Option<ReviewRequest> {
    if !is_open(member) || member.is_draft || is_own_pr(member, login) {
        return None;
    }
    if member.requested_reviewers.iter().any(|r| same(r, login)) {
        return Some(ReviewRequest::Direct);
    }
    (member.role == Role::ReviewRequested).then_some(ReviewRequest::Team)
}

/// The level kinds of one PR, each with an identity token: a new head SHA for checks and readiness, a new review for
/// changes requested. Only signals for the member's current head are used, and readiness is evaluated as of
/// `checked_at`, because `merge_readiness` treats older signals as not ready.
pub fn member_attention(
    member: &ReviewMember,
    signals: Option<&QueueSignals>,
    login: &str,
    team_requests: bool,
) -> BTreeMap<AttentionKind, String> {
    let mut kinds = BTreeMap::new();
    match review_request(member, login) {
        Some(ReviewRequest::Direct) => {
            kinds.insert(AttentionKind::ReviewRequested, "direct".into());
        }
        Some(ReviewRequest::Team) if team_requests => {
            kinds.insert(AttentionKind::ReviewRequested, "team".into());
        }
        _ => {}
    }
    if !is_open(member) || !is_own_pr(member, login) {
        return kinds;
    }
    let Some(current) = signals.filter(|s| s.url == member.url && s.head_sha == member.head_sha)
    else {
        return kinds;
    };
    // Each reviewer's latest opinion counts; a later comment, including the author's reply, does not clear it.
    // Snapshots saved before opinions were read know only the single newest review.
    let review = current.latest_review.clone().flatten();
    let requested = change_requests(current, login)
        .and_then(|list| list.into_iter().next())
        .or_else(|| {
            review.filter(|r| {
                current.opinions.is_none()
                    && !same(&r.author, login)
                    && r.state == "CHANGES_REQUESTED"
            })
        });
    if let Some(r) = requested {
        kinds.insert(AttentionKind::ChangesRequested, r.url);
    } else if current
        .readiness
        .as_ref()
        .is_some_and(|r| r.review_decision.as_deref() == Some("CHANGES_REQUESTED"))
    {
        kinds.insert(AttentionKind::ChangesRequested, "decision".into());
    }
    if current.checks.state == ChecksState::Failure {
        kinds.insert(AttentionKind::ChecksFailed, member.head_sha.clone());
    }
    if merge_conflict_state(Some(current)) == MergeConflictState::Conflicts {
        let base = current
            .readiness
            .as_ref()
            .map_or(&member.base_sha, |r| &r.base_sha);
        kinds.insert(
            AttentionKind::Conflicts,
            format!("{}:{base}", member.head_sha),
        );
    }
    if let Some(r) = current
        .readiness
        .as_ref()
        .filter(|r| r.merge_state == "BEHIND")
    {
        kinds.insert(
            AttentionKind::UpdateRequired,
            format!("{}:{}", member.head_sha, r.base_sha),
        );
    }
    if merge_readiness(member, Some(current), current.checked_at).ready {
        kinds.insert(AttentionKind::ReadyToMerge, member.head_sha.clone());
    }
    kinds
}

/// Whether this PR of a queue entry changed since your latest review of it: per PR when the queue says which
/// (`since_review`), in older queues every PR of an `updated` entry.
pub fn updated_since_your_review(item: &QueueItem, url: &str) -> bool {
    item.attention == Attention::Updated
        && item
            .since_review
            .as_ref()
            .is_none_or(|s| s.contains_key(url))
}

/// Signals young enough for status kinds (`ATTENTION_SIGNALS_MAX_AGE`).
pub fn fresh_signals(signals: Option<&QueueSignals>, now: i64) -> Option<&QueueSignals> {
    signals.filter(|s| now - s.checked_at <= ATTENTION_SIGNALS_MAX_AGE)
}

/// Every kind one open PR of a queue entry has: the level kinds of `member_attention`, updates since your review and
/// replies to you. `fresh` must already be young enough (`fresh_signals`).
pub fn member_kinds(
    item: &QueueItem,
    member: &ReviewMember,
    fresh: Option<&QueueSignals>,
    login: &str,
    team_requests: bool,
) -> BTreeSet<AttentionKind> {
    let mut kinds: BTreeSet<AttentionKind> = member_attention(member, fresh, login, team_requests)
        .into_keys()
        .collect();
    if updated_since_your_review(item, &member.url) && !is_own_pr(member, login) {
        kinds.insert(AttentionKind::UpdatedSinceReview);
    }
    if item
        .responses
        .as_ref()
        .and_then(|r| r.get(&member.url))
        .is_some_and(|r| r.awaiting_reply > 0)
    {
        kinds.insert(AttentionKind::Replies);
    }
    kinds
}
