//! Ported from the donor's `lib/overview.ts`: the Overview lanes, what you can act on right now across every
//! repository in the queue. Built from the attention model (`attention.rs`) over the queue the server already holds,
//! so it adds no Forgejo reads.
//!
//! - **Merge:** your PRs Forgejo reports mergeable. Ready rows are approved, or need no review, and changed in the last
//!   three days; the rest are Parked, which the counts leave out.
//! - **Answer:** replies to you, and changes requested on your PRs.
//! - **Review:** review requested of you, and updates since your review.
//! - **Fix:** failed checks, conflicts and required updates (not in the donor) on your PRs.
//! - **Waiting on others:** your PRs waiting on someone's review, or on checks that are still running.
//!
//! Waiting time ("since") is the best timestamp the snapshot has for when the PR entered that state:
//!
//! | Reason | Since |
//! | --- | --- |
//! | Review requested | Your latest review of the PR (a re-request follows it), else when the PR was opened |
//! | Updated since your review | The PR's last update |
//! | Changes requested | The newest open change request |
//! | Awaiting your reply | The newest comment by someone else, else the PR's last update |
//! | Checks failed, conflicts, checks running | The PR's last update (a push or new activity) |
//! | Ready to merge | The newest approval, else the PR's last update |
//! | Awaiting review | The newest review by someone else (a re-request follows it), else when the PR was opened |
//!
//! Not ported: stacks (stack rows, `restack`, the "Waits for #12 to merge" note, base-first merge order), row targets
//! (deep links, G15), the explanation marker (G7), visits and "new since your last visit" (unread state, G3), the row
//! signature (a React memo key) and the front-page tiles (the morning page, deferred).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{Datelike, Local, TimeZone, Weekday};
use serde::{Deserialize, Serialize};

use crate::collate::natural_cmp;
use crate::local::attention::{
    AttentionKind, ReviewRequest, fresh_signals, is_own_pr, member_kinds, review_request,
    updated_since_your_review,
};
use crate::pr::review_status::current_approvers;
use crate::queue::signals::{
    ActivityKind, ChecksState, QueueSignalRequest, QueueSignals, change_requests,
};
use crate::workbench::{PrState, QueueItem, ReviewMember, iso_ms};

/// Declared in their fixed order, top to bottom.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewLane {
    #[default]
    Merge,
    Answer,
    Review,
    Fix,
    Waiting,
}

pub const OVERVIEW_LANES: [OverviewLane; 5] = [
    OverviewLane::Merge,
    OverviewLane::Answer,
    OverviewLane::Review,
    OverviewLane::Fix,
    OverviewLane::Waiting,
];
/// The lanes that need you. Waiting on others is not counted as work.
pub const ACTION_LANES: [OverviewLane; 4] = [
    OverviewLane::Merge,
    OverviewLane::Answer,
    OverviewLane::Review,
    OverviewLane::Fix,
];

/// When a row is an outlier worth a label. `working`: Saturdays and Sundays do not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaleAfter {
    pub days: i64,
    pub working: bool,
}

impl OverviewLane {
    pub fn label(self) -> &'static str {
        match self {
            OverviewLane::Merge => "Merge",
            OverviewLane::Answer => "Answer",
            OverviewLane::Review => "Review",
            OverviewLane::Fix => "Fix",
            OverviewLane::Waiting => "Waiting on others",
        }
    }

    /// The count strip names lanes shortly: "Merge 2 · Answer 3 · Review 6 · Fix 1 · Waiting 4".
    pub fn count_label(self) -> &'static str {
        match self {
            OverviewLane::Waiting => "Waiting",
            lane => lane.label(),
        }
    }

    pub fn empty(self) -> &'static str {
        match self {
            OverviewLane::Merge => "Nothing to merge",
            OverviewLane::Answer => "Nothing to answer",
            OverviewLane::Review => "Nothing to review",
            OverviewLane::Fix => "Nothing to fix",
            OverviewLane::Waiting => "Nothing waiting on others",
        }
    }

    /// Review and Answer count working days, because someone is blocked on you and weekends do not count against you.
    pub fn stale_after(self) -> StaleAfter {
        let (days, working) = match self {
            OverviewLane::Merge => (1, false),
            OverviewLane::Answer | OverviewLane::Review => (2, true),
            OverviewLane::Fix => (2, false),
            OverviewLane::Waiting => (3, false),
        };
        StaleAfter { days, working }
    }

    /// The tooltip of the stale label: what the limit is.
    pub fn stale_title(self) -> &'static str {
        match self {
            OverviewLane::Merge => "Ready to merge for over a day",
            OverviewLane::Answer => "Waiting on your reply for over 2 working days",
            OverviewLane::Review => "Waiting on your review for over 2 working days",
            OverviewLane::Fix => "Unchanged for over 2 days",
            OverviewLane::Waiting => "Waiting on others for over 3 days. Consider a reminder.",
        }
    }

    pub fn reasons(self) -> &'static [OverviewReason] {
        use OverviewReason::*;
        match self {
            OverviewLane::Merge => &[ReadyToMerge],
            OverviewLane::Answer => &[ChangesRequested, Replies],
            OverviewLane::Review => &[ReviewRequested, UpdatedSinceReview],
            OverviewLane::Fix => &[ChecksFailed, Conflicts, UpdateRequired, BaseBranchFailing],
            OverviewLane::Waiting => &[ReviewPending, ChecksPending],
        }
    }

    /// The reason the lane's name already says; rows leave it out.
    pub fn implied(self) -> Option<OverviewReason> {
        match self {
            OverviewLane::Merge => Some(OverviewReason::ReadyToMerge),
            OverviewLane::Review => Some(OverviewReason::ReviewRequested),
            _ => None,
        }
    }
}

/// Rows shown per lane; "Show all N" opens the rest in the queue.
pub const OVERVIEW_LANE_LIMIT: usize = 5;
const DAY_MS: i64 = 86_400_000;
/// The lane heading counts rows older than this: "Fix 18 · 15 over a week".
pub const OVERVIEW_LONG_MS: i64 = 7 * DAY_MS;
/// A mergeable PR untouched this long is Parked, not Ready.
pub const OVERVIEW_IDLE_MS: i64 = 3 * DAY_MS;
pub const OVERVIEW_PARKED_LABEL: &str = "Parked";
pub const OVERVIEW_PARKED_HINT: &str = "mergeable, not approved or idle over 3 days";

/// The label on a row past its lane's limit. Waiting on others asks whether to remind someone.
pub fn overview_stale_label(lane: OverviewLane, stale: bool) -> Option<&'static str> {
    stale.then_some(if lane == OverviewLane::Waiting {
        "Nudge?"
    } else {
        "Stale"
    })
}

/// Time from `since` to `now`. With `working`, Saturdays and Sundays (local time) do not count.
pub fn elapsed(since: i64, now: i64, working: bool) -> i64 {
    if now <= since {
        return 0;
    }
    if !working {
        return now - since;
    }
    let mut total = 0;
    let mut cursor = since;
    // A year of days at most; anything older is long past every limit.
    for _ in 0..400 {
        if cursor >= now {
            break;
        }
        let Some(day) = Local.timestamp_millis_opt(cursor).single() else {
            break;
        };
        let midnight = day
            .date_naive()
            .succ_opt()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .and_then(|d| Local.from_local_datetime(&d).earliest())
            .map_or(cursor + DAY_MS, |d| d.timestamp_millis());
        let end = midnight.min(now);
        if !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            total += end - cursor;
        }
        cursor = end;
    }
    total + (now - cursor).max(0)
}

/// Past the lane's limit (`OverviewLane::stale_after`).
pub fn is_stale(lane: OverviewLane, since: i64, now: i64) -> bool {
    let limit = lane.stale_after();
    elapsed(since, now, limit.working) >= limit.days * DAY_MS
}

/// Declared in rank order: the attention kinds, then the Waiting reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewReason {
    ReviewRequested,
    UpdatedSinceReview,
    ChangesRequested,
    ChecksFailed,
    Conflicts,
    UpdateRequired,
    /// CI fails on the branch a PR merged into (`base_ci`).
    BaseBranchFailing,
    Replies,
    ReadyToMerge,
    ReviewPending,
    ChecksPending,
}

impl From<AttentionKind> for OverviewReason {
    fn from(kind: AttentionKind) -> Self {
        match kind {
            AttentionKind::ReviewRequested => OverviewReason::ReviewRequested,
            AttentionKind::UpdatedSinceReview => OverviewReason::UpdatedSinceReview,
            AttentionKind::ChangesRequested => OverviewReason::ChangesRequested,
            AttentionKind::ChecksFailed => OverviewReason::ChecksFailed,
            AttentionKind::Conflicts => OverviewReason::Conflicts,
            AttentionKind::UpdateRequired => OverviewReason::UpdateRequired,
            AttentionKind::Replies => OverviewReason::Replies,
            AttentionKind::ReadyToMerge => OverviewReason::ReadyToMerge,
        }
    }
}

impl OverviewReason {
    pub fn label(self) -> &'static str {
        match self {
            OverviewReason::ReviewRequested => AttentionKind::ReviewRequested.label(),
            OverviewReason::UpdatedSinceReview => AttentionKind::UpdatedSinceReview.label(),
            OverviewReason::ChangesRequested => AttentionKind::ChangesRequested.label(),
            OverviewReason::ChecksFailed => AttentionKind::ChecksFailed.label(),
            OverviewReason::Conflicts => AttentionKind::Conflicts.label(),
            OverviewReason::UpdateRequired => AttentionKind::UpdateRequired.label(),
            OverviewReason::Replies => AttentionKind::Replies.label(),
            OverviewReason::ReadyToMerge => AttentionKind::ReadyToMerge.label(),
            OverviewReason::ReviewPending => "Awaiting review",
            OverviewReason::ChecksPending => "Checks running",
            OverviewReason::BaseBranchFailing => "Base branch failing",
        }
    }
}

/// The lanes whose most common reason moves from the rows to the heading.
const DOMINANT_LANES: [OverviewLane; 3] = [
    OverviewLane::Answer,
    OverviewLane::Fix,
    OverviewLane::Waiting,
];
/// Work for you on your own PR. Any of it comes before merging.
const OWN_WORK: [OverviewReason; 5] = [
    OverviewReason::ChangesRequested,
    OverviewReason::Replies,
    OverviewReason::ChecksFailed,
    OverviewReason::Conflicts,
    OverviewReason::UpdateRequired,
];

/// Which timestamp a waiting time came from, for its tooltip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewSinceSource {
    Opened,
    YourReview,
    Review,
    ChangeRequest,
    Reply,
    Approval,
    /// A base-branch row: since the PR merged.
    Merged,
    #[default]
    Updated,
}

impl OverviewSinceSource {
    pub fn label(self) -> &'static str {
        match self {
            OverviewSinceSource::Opened => "since the PR was opened",
            OverviewSinceSource::YourReview => "since your last review",
            OverviewSinceSource::Review => "since the latest review",
            OverviewSinceSource::ChangeRequest => "since changes were requested",
            OverviewSinceSource::Reply => "since the latest reply",
            OverviewSinceSource::Approval => "since it was approved",
            OverviewSinceSource::Updated => "since the PR was last updated",
            OverviewSinceSource::Merged => "since the PR merged",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewEntry {
    pub member: ReviewMember,
    /// This lane's reasons for the PR, ranked.
    pub reasons: Vec<OverviewReason>,
    pub since: i64,
    pub source: OverviewSinceSource,
}

/// - `Approved`: "Approved by lena", "Approved by lena and 2 others", or "Approved" when no names are known.
/// - `NoReview`: "No review required": no review decision, so the branch rules ask for none.
/// - `Unapproved`: "Mergeable, not approved".
/// - `Behind`: "Behind main by 3 commits": the base moved on; the host does not require an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewMergeNoteKind {
    Approved,
    NoReview,
    Unapproved,
    Behind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewMergeNote {
    pub kind: OverviewMergeNoteKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewMerge {
    /// The PR the Merge button merges.
    pub member: ReviewMember,
    /// The review fact first, then at most how far behind.
    pub notes: Vec<OverviewMergeNote>,
    /// Approved or no review required, and changed within `OVERVIEW_IDLE_MS`. Otherwise Parked.
    pub ready: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewRow {
    /// `{lane}|{subjectId}`: stable while the entry stays in the lane.
    pub id: String,
    pub lane: OverviewLane,
    pub title: String,
    /// The PR the row opens and acts on: the one that has waited longest.
    pub focus: ReviewMember,
    /// The PRs that need this lane's action, oldest first.
    pub entries: Vec<OverviewEntry>,
    pub reasons: Vec<OverviewReason>,
    /// The reasons the row shows: `reasons` without what the lane name or heading already says (`row_reasons`).
    pub shown: Vec<OverviewReason>,
    /// Who the row is about: the author to review, or the reviewer you answer or wait on. Never you.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge: Option<OverviewMerge>,
    pub since: i64,
    pub source: OverviewSinceSource,
    /// "2 d": how long it has waited, at the model's time.
    pub waiting: String,
    pub stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    /// Where the fix starts when it is not the PR itself (a base-branch row's failing job).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dominant {
    pub reason: OverviewReason,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewLaneState {
    pub lane: OverviewLane,
    /// On Merge, only the Ready rows.
    pub rows: Vec<OverviewRow>,
    /// Merge only: mergeable rows that are not approved, or idle over three days. Not counted as work.
    pub parked: Vec<OverviewRow>,
    /// Rows (not Parked) waiting longer than `OVERVIEW_LONG_MS`.
    pub over_week: usize,
    /// Answer, Fix and Waiting: the reason more than half the rows share, when at least two do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dominant: Option<Dominant>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewModel {
    pub lanes: Vec<OverviewLaneState>,
    /// Rows per lane. Merge counts only its Ready rows.
    pub counts: BTreeMap<OverviewLane, usize>,
    /// Parked Merge rows.
    pub parked: usize,
    /// Rows in the four action lanes.
    pub actionable: usize,
    /// Your open PRs whose status is unknown or older than 30 minutes, so status lanes may miss them.
    pub unchecked: usize,
    /// Every PR URL in each lane, for the queue's lane filter.
    pub urls: BTreeMap<OverviewLane, Vec<String>>,
}

pub struct OverviewInput<'a> {
    pub items: &'a [QueueItem],
    pub signals: &'a dyn Fn(&ReviewMember) -> Option<&'a QueueSignals>,
    pub login: &'a str,
    pub now: i64,
    /// Team review requests count as requests of you.
    pub team_requests: bool,
    /// PRs to leave out, such as muted or snoozed ones the items still hold.
    pub excluded: Option<&'a HashSet<String>>,
    /// Base branches after recent merges (`base_ci`): the failing ones are Fix rows.
    pub base_ci: &'a [crate::pr::base_ci::BaseCi],
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

fn is_open(m: &ReviewMember) -> bool {
    m.state == PrState::Open && !m.merged
}

/// Your PR waits on a review: someone is requested, or the host still requires one, and nobody asked for changes.
fn awaiting_review(member: &ReviewMember, fresh: Option<&QueueSignals>) -> bool {
    let decision = fresh
        .and_then(|s| s.readiness.as_ref())
        .and_then(|r| r.review_decision.as_deref());
    if decision == Some("CHANGES_REQUESTED") {
        return false;
    }
    !member.requested_reviewers.is_empty()
        || !member.requested_teams.is_empty()
        || decision == Some("REVIEW_REQUIRED")
}

/// Every reason one open PR has, across lanes.
pub fn member_reasons(
    item: &QueueItem,
    member: &ReviewMember,
    fresh: Option<&QueueSignals>,
    login: &str,
    team_requests: bool,
) -> BTreeSet<OverviewReason> {
    let mut result: BTreeSet<OverviewReason> =
        member_kinds(item, member, fresh, login, team_requests)
            .into_iter()
            .map(Into::into)
            .collect();
    let has_work = |r: &BTreeSet<OverviewReason>| r.iter().any(|x| OWN_WORK.contains(x));
    if has_work(&result) {
        result.remove(&OverviewReason::ReadyToMerge);
    }
    // Waiting on others: nothing for you to do on it now. A draft is not waiting on anyone.
    if is_own_pr(member, login)
        && !member.is_draft
        && !has_work(&result)
        && !result.contains(&OverviewReason::ReadyToMerge)
    {
        if fresh.is_some_and(|s| s.checks.state == ChecksState::Pending) {
            result.insert(OverviewReason::ChecksPending);
        }
        if awaiting_review(member, fresh) {
            result.insert(OverviewReason::ReviewPending);
        }
    }
    result
}

fn newest(values: impl IntoIterator<Item = Option<i64>>) -> Option<i64> {
    values.into_iter().flatten().max()
}

/// When the PR entered the state behind `reason`. See the table at the top of this file.
pub fn reason_since(
    reason: OverviewReason,
    member: &ReviewMember,
    fresh: Option<&QueueSignals>,
    login: &str,
) -> (i64, OverviewSinceSource) {
    use OverviewSinceSource as S;
    let opened = iso_ms(&member.created_at).unwrap_or(0);
    let updated = iso_ms(&member.updated_at).unwrap_or(opened);
    let recent = fresh
        .and_then(|s| s.activity.as_ref())
        .and_then(|a| a.recent.clone())
        .unwrap_or_default();
    let mut reviews = fresh.and_then(|s| s.opinions.clone()).unwrap_or_default();
    reviews.extend(fresh.and_then(|s| s.latest_review.clone().flatten()));
    match reason {
        OverviewReason::ReviewRequested | OverviewReason::ReviewPending => {
            let mine = reason == OverviewReason::ReviewRequested;
            let reviewed = newest(
                reviews
                    .iter()
                    .filter(|r| mine == same(&r.author, login))
                    .map(|r| iso_ms(&r.submitted_at))
                    .chain(
                        recent
                            .iter()
                            .filter(|e| {
                                e.kind == ActivityKind::Review
                                    && mine == same(&e.author, login)
                                    && !e.automated
                            })
                            .map(|e| iso_ms(&e.at)),
                    ),
            );
            match reviewed {
                Some(at) if at > opened => (at, if mine { S::YourReview } else { S::Review }),
                _ => (opened, S::Opened),
            }
        }
        OverviewReason::ChangesRequested => {
            let request = fresh
                .and_then(|s| change_requests(s, login))
                .and_then(|l| l.into_iter().next());
            let fallback = fresh
                .and_then(|s| s.latest_review.clone().flatten())
                .filter(|r| r.state == "CHANGES_REQUESTED" && !same(&r.author, login));
            match request.or(fallback).and_then(|r| iso_ms(&r.submitted_at)) {
                Some(at) => (at, S::ChangeRequest),
                None => (updated, S::Updated),
            }
        }
        OverviewReason::Replies => {
            let at = newest(
                recent
                    .iter()
                    .filter(|e| {
                        e.kind == ActivityKind::Comment
                            && !same(&e.author, login)
                            && !e.automated
                            && e.minimized != Some(true)
                    })
                    .map(|e| iso_ms(&e.at)),
            );
            at.map_or((updated, S::Updated), |at| (at, S::Reply))
        }
        OverviewReason::ReadyToMerge => {
            let at = newest(
                fresh
                    .and_then(|s| s.opinions.as_ref())
                    .into_iter()
                    .flatten()
                    .filter(|r| r.state == "APPROVED")
                    .map(|r| iso_ms(&r.submitted_at)),
            );
            at.map_or((updated, S::Updated), |at| (at, S::Approval))
        }
        _ => (updated, S::Updated),
    }
}

/// Who a row is about, per lane. Never the viewer. Merge notes name the approver.
fn person_for(
    lane: OverviewLane,
    entry: &OverviewEntry,
    fresh: Option<&QueueSignals>,
    login: &str,
) -> Option<String> {
    let member = &entry.member;
    let other = |v: Option<&String>| v.filter(|v| !v.is_empty() && !same(v, login)).cloned();
    match lane {
        OverviewLane::Merge => return None,
        OverviewLane::Answer => {
            if entry.reasons.first() == Some(&OverviewReason::ChangesRequested)
                && let Some(r) = fresh
                    .and_then(|s| change_requests(s, login))
                    .and_then(|l| l.into_iter().next())
            {
                return Some(r.author);
            }
            let recent = fresh
                .and_then(|s| s.activity.as_ref())
                .and_then(|a| a.recent.as_ref());
            if let Some(reply) = recent.into_iter().flatten().rev().find(|e| {
                e.kind == ActivityKind::Comment && !same(&e.author, login) && !e.automated
            }) {
                return Some(reply.author.clone());
            }
        }
        OverviewLane::Waiting => {
            return other(member.requested_reviewers.iter().find(|r| !same(r, login)))
                .or_else(|| other(member.requested_teams.first()))
                .or_else(|| other(Some(&member.author)));
        }
        _ => {}
    }
    other(Some(&member.author))
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Why a Merge row can merge: the review fact, then how far behind. Says only what the host reported.
pub fn merge_notes(
    member: &ReviewMember,
    fresh: Option<&QueueSignals>,
    login: &str,
) -> Vec<OverviewMergeNote> {
    let mut notes = vec![];
    let mut opinions: Vec<_> = fresh
        .and_then(|s| s.opinions.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.state == "APPROVED" && !same(&r.author, login))
        .collect();
    opinions.sort_by(|a, b| b.submitted_at.cmp(&a.submitted_at));
    let mut approvers: Vec<String> = vec![];
    for r in opinions {
        if !approvers.contains(&r.author) {
            approvers.push(r.author);
        }
    }
    // Snapshots saved before opinions were read know only the newest review.
    if let Some(latest) = fresh
        .filter(|s| s.opinions.is_none())
        .and_then(|s| s.latest_review.clone().flatten())
        .filter(|r| r.state == "APPROVED" && !same(&r.author, login))
    {
        approvers.push(latest.author);
    }
    let readiness = fresh.and_then(|s| s.readiness.as_ref());
    let decision = readiness.and_then(|r| r.review_decision.as_deref());
    let no_decision = readiness.is_some() && decision.is_none();
    // With no review decision, only approvals of the current commit count, as in the queue (`pr_review_status`).
    if no_decision {
        approvers = current_approvers(fresh, &member.head_sha, Some(login));
    }
    let note = |kind, text: String| OverviewMergeNote { kind, text };
    notes.push(match approvers.len() {
        0 if decision == Some("APPROVED") => {
            note(OverviewMergeNoteKind::Approved, "Approved".into())
        }
        0 if no_decision => note(OverviewMergeNoteKind::NoReview, "No review required".into()),
        0 => note(
            OverviewMergeNoteKind::Unapproved,
            "Mergeable, not approved".into(),
        ),
        1 => note(
            OverviewMergeNoteKind::Approved,
            format!("Approved by {}", approvers[0]),
        ),
        n => note(
            OverviewMergeNoteKind::Approved,
            format!(
                "Approved by {} and {}",
                approvers[0],
                plural(n - 1, "other", "others")
            ),
        ),
    });
    let behind = readiness.and_then(|r| r.behind_by).unwrap_or(0);
    if behind > 0 {
        let base = readiness
            .map(|r| r.base_branch.as_str())
            .filter(|b| !b.is_empty())
            .unwrap_or(&member.base_branch);
        notes.push(note(
            OverviewMergeNoteKind::Behind,
            format!(
                "Behind {base} by {}",
                plural(behind as usize, "commit", "commits")
            ),
        ));
    }
    notes
}

/// Ready, or Parked: approved or no review required, and changed (pushed, reviewed, commented) within
/// `OVERVIEW_IDLE_MS`.
pub fn merge_ready(
    notes: &[OverviewMergeNote],
    member: &ReviewMember,
    fresh: Option<&QueueSignals>,
    now: i64,
) -> bool {
    if !notes.iter().any(|n| {
        matches!(
            n.kind,
            OverviewMergeNoteKind::Approved | OverviewMergeNoteKind::NoReview
        )
    }) {
        return false;
    }
    let approvals = fresh
        .and_then(|s| s.opinions.as_ref())
        .into_iter()
        .flatten()
        .filter(|r| r.state == "APPROVED")
        .map(|r| iso_ms(&r.submitted_at).unwrap_or(0));
    let touched = approvals.fold(iso_ms(&member.updated_at).unwrap_or(0), i64::max);
    now - touched < OVERVIEW_IDLE_MS
}

fn sum(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    values.fold(None, |total, v| match (total, v) {
        (None, None) => None,
        (t, v) => Some(t.unwrap_or(0) + v.unwrap_or(0)),
    })
}

/// Every PR that can appear in a lane, for status reads: your open PRs first, then review requests (direct, and team
/// ones when they count), then PRs you reviewed that changed or wait on your reply. Excluded, merged and closed PRs
/// are left out. Each PR is listed once.
pub fn overview_status_requests(
    items: &[QueueItem],
    login: &str,
    team_requests: bool,
    excluded: Option<&HashSet<String>>,
) -> Vec<QueueSignalRequest> {
    if login.is_empty() {
        return vec![];
    }
    let (mut own, mut others) = (vec![], vec![]);
    let mut seen = HashSet::new();
    for item in items {
        for m in &item.subject.members {
            if !is_open(m) || excluded.is_some_and(|e| e.contains(&m.url)) || seen.contains(&m.url)
            {
                continue;
            }
            if is_own_pr(m, login) {
                seen.insert(m.url.clone());
                own.push(m);
                continue;
            }
            let request = review_request(m, login);
            let reviewed = updated_since_your_review(item, &m.url)
                || item
                    .responses
                    .as_ref()
                    .and_then(|r| r.get(&m.url))
                    .is_some_and(|r| r.awaiting_reply > 0);
            if request == Some(ReviewRequest::Direct)
                || (request == Some(ReviewRequest::Team) && team_requests)
                || reviewed
            {
                seen.insert(m.url.clone());
                others.push(m);
            }
        }
    }
    own.into_iter()
        .chain(others)
        .map(|m| QueueSignalRequest {
            url: m.url.clone(),
            head_sha: m.head_sha.clone(),
        })
        .collect()
}

/// The lanes, each sorted oldest first. Excluded, merged and closed PRs are left out, as in the queue.
pub fn overview_model(input: &OverviewInput) -> OverviewModel {
    let (login, now) = (input.login, input.now);
    let mut lanes: BTreeMap<OverviewLane, Vec<OverviewRow>> = BTreeMap::new();
    let mut urls: BTreeMap<OverviewLane, Vec<String>> =
        OVERVIEW_LANES.iter().map(|l| (*l, vec![])).collect();
    let mut unchecked = HashSet::new();
    for item in input.items {
        let subject = &item.subject;
        let mut per_lane: BTreeMap<OverviewLane, Vec<(OverviewEntry, Option<&QueueSignals>)>> =
            BTreeMap::new();
        for member in &subject.members {
            if !is_open(member) || input.excluded.is_some_and(|e| e.contains(&member.url)) {
                continue;
            }
            let current = fresh_signals((input.signals)(member), now)
                .filter(|s| s.url == member.url && s.head_sha == member.head_sha);
            if is_own_pr(member, login) && current.is_none() {
                unchecked.insert(member.url.clone());
            }
            let reasons = member_reasons(item, member, current, login, input.team_requests);
            for lane in OVERVIEW_LANES {
                let lane_reasons: Vec<OverviewReason> = lane
                    .reasons()
                    .iter()
                    .copied()
                    .filter(|r| reasons.contains(r))
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if lane_reasons.is_empty() {
                    continue;
                }
                // A PR has waited since the first of its reasons in this lane.
                let (since, source) = lane_reasons
                    .iter()
                    .map(|r| reason_since(*r, member, current, login))
                    .min_by_key(|(at, _)| *at)
                    .unwrap();
                let entry = OverviewEntry {
                    member: member.clone(),
                    reasons: lane_reasons,
                    since: since.min(now),
                    source,
                };
                per_lane.entry(lane).or_default().push((entry, current));
            }
        }
        for (lane, mut list) in per_lane {
            list.sort_by(|a, b| {
                a.0.since
                    .cmp(&b.0.since)
                    .then(a.0.member.number.cmp(&b.0.member.number))
            });
            let (first, fresh) = (&list[0].0, list[0].1);
            let focus = first.member.clone();
            let reasons: Vec<OverviewReason> = list
                .iter()
                .flat_map(|(e, _)| e.reasons.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let merge = (lane == OverviewLane::Merge).then(|| {
                let notes = merge_notes(&focus, fresh, login);
                let ready = merge_ready(&notes, &focus, fresh, now);
                OverviewMerge {
                    member: focus.clone(),
                    notes,
                    ready,
                }
            });
            let person = person_for(lane, first, fresh, login);
            let entries: Vec<OverviewEntry> = list.iter().map(|(e, _)| e.clone()).collect();
            let row = OverviewRow {
                id: format!(
                    "{}|{}",
                    serde_json::to_value(lane).unwrap().as_str().unwrap(),
                    subject.id
                ),
                lane,
                title: focus.title.clone(),
                focus,
                reasons,
                shown: vec![],
                person,
                since: first.since,
                source: first.source,
                waiting: waiting_label(first.since, now),
                // Parked merges are set aside already, so they are never flagged.
                stale: merge.as_ref().is_none_or(|m| m.ready) && is_stale(lane, first.since, now),
                merge,
                additions: sum(entries.iter().map(|e| e.member.additions)),
                deletions: sum(entries.iter().map(|e| e.member.deletions)),
                files: sum(entries.iter().map(|e| e.member.changed_file_count)),
                link: None,
                entries,
            };
            if let Some(list) = urls.get_mut(&lane) {
                for e in &row.entries {
                    if !list.contains(&e.member.url) {
                        list.push(e.member.url.clone());
                    }
                }
            }
            lanes.entry(lane).or_default().push(row);
        }
    }
    for row in crate::pr::base_ci::base_ci_rows(input.base_ci, now) {
        if let Some(list) = urls.get_mut(&row.lane)
            && !list.contains(&row.focus.url)
        {
            list.push(row.focus.url.clone());
        }
        lanes.entry(row.lane).or_default().push(row);
    }
    let states: Vec<OverviewLaneState> = OVERVIEW_LANES
        .iter()
        .map(|&lane| {
            let mut all = lanes.remove(&lane).unwrap_or_default();
            let reasons: Vec<Vec<OverviewReason>> = all.iter().map(|r| r.reasons.clone()).collect();
            let dominant = dominant_reason(lane, &reasons);
            for row in &mut all {
                row.shown = row_reasons(lane, &row.reasons, dominant.map(|d| d.reason));
            }
            all.sort_by(|a, b| {
                a.since
                    .cmp(&b.since)
                    .then_with(|| natural_cmp(&a.title, &b.title))
            });
            let (rows, parked): (Vec<_>, Vec<_>) = all
                .into_iter()
                .partition(|r| r.merge.as_ref().is_none_or(|m| m.ready));
            OverviewLaneState {
                lane,
                over_week: rows
                    .iter()
                    .filter(|r| now - r.since >= OVERVIEW_LONG_MS)
                    .count(),
                rows,
                parked,
                dominant,
            }
        })
        .collect();
    let counts: BTreeMap<OverviewLane, usize> =
        states.iter().map(|s| (s.lane, s.rows.len())).collect();
    OverviewModel {
        parked: states.iter().map(|s| s.parked.len()).sum(),
        actionable: ACTION_LANES.iter().map(|l| counts[l]).sum(),
        unchecked: unchecked.len(),
        counts,
        lanes: states,
        urls,
    }
}

/// What follows a lane heading's count, when it matters: "Fix 18 · 16 checks failed · 15 over a week".
pub fn overview_lane_summary(state: &OverviewLaneState) -> Vec<String> {
    let mut out = vec![];
    if let Some(d) = state.dominant {
        out.push(format!("{} {}", d.count, d.reason.label().to_lowercase()));
    }
    if state.over_week > 0 {
        out.push(format!("{} over a week", state.over_week));
    }
    if !state.parked.is_empty() {
        out.push(format!("{} parked", state.parked.len()));
    }
    out
}

/// "Merge 2 · Answer 3 · Review 6 · Fix 1 · Waiting 4".
pub fn overview_count_line(counts: &BTreeMap<OverviewLane, usize>) -> String {
    OVERVIEW_LANES
        .iter()
        .map(|l| {
            format!(
                "{} {}",
                l.count_label(),
                counts.get(l).copied().unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// "2 d", "5 h", "12 m", "now": how long a row has waited.
pub fn waiting_label(since: i64, now: i64) -> String {
    let minutes = ((now - since) / 60_000).max(0);
    if minutes < 1 {
        return "now".into();
    }
    if minutes < 60 {
        return format!("{minutes} m");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours} h");
    }
    let days = hours / 24;
    if days < 7 * 8 {
        format!("{days} d")
    } else {
        format!("{} w", days / 7)
    }
}

/// When a pull request last changed, for its page's header: "updated 27 m ago", "updated just now".
pub fn updated_label(since: i64, now: i64) -> String {
    match waiting_label(since, now).as_str() {
        "now" => "updated just now".into(),
        word => format!("updated {word} ago"),
    }
}

/// The words on a row, leaving out what the lane or its heading already says.
pub fn row_reasons(
    lane: OverviewLane,
    reasons: &[OverviewReason],
    dominant: Option<OverviewReason>,
) -> Vec<OverviewReason> {
    reasons
        .iter()
        .copied()
        .filter(|r| Some(*r) != lane.implied() && Some(*r) != dominant)
        .collect()
}

/// The reason most rows in a lane share (see `OverviewLaneState::dominant`), from each row's reasons.
pub fn dominant_reason(lane: OverviewLane, rows: &[Vec<OverviewReason>]) -> Option<Dominant> {
    if !DOMINANT_LANES.contains(&lane) {
        return None;
    }
    let mut counts: BTreeMap<OverviewReason, usize> = BTreeMap::new();
    for r in rows.iter().flatten() {
        *counts.entry(*r).or_default() += 1;
    }
    // Most rows first; among equals, the higher-ranked reason (the map iterates in rank order).
    let (reason, count) = counts.into_iter().rev().max_by_key(|(_, c)| *c)?;
    (count >= 2 && count * 2 > rows.len()).then_some(Dominant { reason, count })
}

/// "11 d" read aloud: "11 days".
pub fn spoken_waiting(label: &str) -> String {
    if label == "now" {
        return "just now".into();
    }
    let (count, unit) = label.split_once(' ').unwrap_or((label, ""));
    let word = match unit {
        "m" => "minute",
        "h" => "hour",
        "d" => "day",
        "w" => "week",
        other => other,
    };
    format!("{count} {word}{}", if count == "1" { "" } else { "s" })
}

fn person_words(row: &OverviewRow) -> Option<String> {
    let preposition = match row.lane {
        OverviewLane::Review => "by",
        OverviewLane::Waiting => "on",
        _ => "from",
    };
    row.person.as_ref().map(|p| format!("{preposition} {p}"))
}

fn reason_words(row: &OverviewRow) -> Vec<String> {
    match &row.merge {
        Some(m) => m.notes.iter().map(|n| n.text.clone()).collect(),
        None => row_reasons(row.lane, &row.reasons, None)
            .into_iter()
            .map(|r| r.label().to_string())
            .collect(),
    }
}

/// Everything a row says, as one sentence for assistive technology, in the order it is shown:
/// "Checks failed, web-seed-portal #1959, waiting 11 days, stale". It names the reason even when the heading carries
/// it, because a row is often heard alone.
pub fn overview_row_description(row: &OverviewRow) -> String {
    let r = overview_ref(row);
    let mut words = reason_words(row);
    words.push(format!("{} {}", r.repo, r.number));
    words.extend(person_words(row));
    words.push(format!("waiting {}", spoken_waiting(&row.waiting)));
    if row.stale {
        words.push(
            if row.lane == OverviewLane::Waiting {
                "consider a nudge"
            } else {
                "stale"
            }
            .into(),
        );
    }
    words.join(", ")
}

/// What changed in the lane counts, for a polite announcement: "Fix 3, was 2. Merge 1, was 2." Empty when nothing
/// changed.
pub fn overview_count_change(
    before: &BTreeMap<OverviewLane, usize>,
    after: &BTreeMap<OverviewLane, usize>,
) -> String {
    let at = |m: &BTreeMap<OverviewLane, usize>, l| m.get(&l).copied().unwrap_or(0);
    OVERVIEW_LANES
        .iter()
        .filter(|l| at(before, **l) != at(after, **l))
        .map(|l| {
            format!(
                "{} {}, was {}.",
                l.count_label(),
                at(after, *l),
                at(before, *l)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The short name of a repository: "web-seed-portal" for "klanggames/web-seed-portal".
pub fn repo_name(repo: &str) -> &str {
    match repo.rsplit_once('/') {
        Some((_, name)) if !name.is_empty() => name,
        _ => repo,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewRef {
    pub repo: String,
    pub number: String,
    /// The full form, for truncated names and assistive technology.
    pub title: String,
}

/// A row's repository and PR as one plain token: "web-seed-portal #1994".
pub fn overview_ref(row: &OverviewRow) -> OverviewRef {
    let number = format!("#{}", row.focus.number);
    OverviewRef {
        repo: repo_name(&row.focus.repo).into(),
        title: format!("{} {number}", row.focus.repo),
        number,
    }
}

/// A row's details as one line: "web #311 · Changes requested · from lena · Stale".
pub fn overview_row_detail(row: &OverviewRow) -> String {
    let r = overview_ref(row);
    let mut words = vec![format!("{} {}", r.repo, r.number)];
    words.extend(reason_words(row));
    words.extend(person_words(row));
    words.extend(overview_stale_label(row.lane, row.stale).map(String::from));
    words.join(" · ")
}

/// The Overview's opening line, built from the lanes with no model call. At most two people are named, longest wait
/// first. People blocked on you come first, then your own PRs.
pub fn overview_briefing(model: &OverviewModel) -> String {
    let lane = |name: OverviewLane| -> &[OverviewRow] {
        model
            .lanes
            .iter()
            .find(|s| s.lane == name)
            .map_or(&[], |s| &s.rows)
    };
    let answer = lane(OverviewLane::Answer);
    // Rows are oldest first, so the first people named have waited longest.
    let mut people: Vec<&str> = vec![];
    for p in answer.iter().filter_map(|r| r.person.as_deref()) {
        if !people.contains(&p) {
            people.push(p);
        }
    }
    let mut blocked: Vec<String> = vec![];
    if !answer.is_empty() {
        let on = if answer.len() > people.len().max(1) {
            format!(" on {} PRs", answer.len())
        } else {
            String::new()
        };
        blocked.push(match people.as_slice() {
            [] => format!(
                "{} waiting on your reply",
                plural(answer.len(), "PR is", "PRs are")
            ),
            [a] => format!("{a} is waiting on your reply{on}"),
            [a, b] => format!("{a} and {b} are waiting on your reply{on}"),
            [a, b, rest @ ..] => format!(
                "{a}, {b} and {} are waiting on your reply{on}",
                plural(rest.len(), "other", "others")
            ),
        });
    }
    // PRs, not rows.
    let reviews: usize = lane(OverviewLane::Review)
        .iter()
        .map(|r| r.entries.len().max(1))
        .sum();
    if reviews > 0 {
        blocked.push(format!(
            "{} waiting on you",
            plural(reviews, "review is", "reviews are")
        ));
    }
    let mut own: Vec<String> = vec![];
    // Only approved PRs are "ready": a PR the branch rules let merge without review is named apart.
    let ready = lane(OverviewLane::Merge);
    let unreviewed = ready
        .iter()
        .filter(|r| {
            r.merge
                .as_ref()
                .and_then(|m| m.notes.first())
                .is_some_and(|n| n.kind == OverviewMergeNoteKind::NoReview)
        })
        .count();
    let approved = ready.len() - unreviewed;
    let merges = ready.len();
    if approved > 0 && unreviewed > 0 {
        own.push(format!(
            "{} approved and ready to merge, {unreviewed} more can merge without review",
            plural(approved, "PR is", "PRs are")
        ));
    } else if approved > 0 {
        own.push(format!(
            "{} approved and ready to merge",
            plural(approved, "PR is", "PRs are")
        ));
    } else if unreviewed > 0 {
        own.push(format!(
            "{} can merge without review",
            plural(unreviewed, "PR", "PRs")
        ));
    }
    let fix = lane(OverviewLane::Fix);
    let failed = fix
        .iter()
        .filter(|r| r.reasons.contains(&OverviewReason::ChecksFailed))
        .count();
    if failed > 0 {
        own.push(if merges > 0 {
            format!(
                "{failed} {} failed checks",
                if failed == 1 { "has" } else { "have" }
            )
        } else {
            format!("{} failed checks", plural(failed, "PR has", "PRs have"))
        });
    } else if !fix.is_empty() {
        own.push(if merges > 0 {
            format!(
                "{} {} a fix",
                fix.len(),
                if fix.len() == 1 { "needs" } else { "need" }
            )
        } else {
            format!("{} a fix", plural(fix.len(), "PR needs", "PRs need"))
        });
    }
    // A sentence starts with a capital, except a login: it is a name, spelled as the host spells it.
    let sentence = |clauses: &[String], named: bool| {
        let text = clauses.join(", and ");
        let mut chars = text.chars();
        let text = match (named, chars.next()) {
            (false, Some(c)) => c.to_uppercase().chain(chars).collect(),
            _ => text,
        };
        format!("{text}.")
    };
    let mut parts = vec![];
    if !blocked.is_empty() {
        parts.push(sentence(&blocked, !people.is_empty()));
    }
    if !own.is_empty() {
        parts.push(sentence(&own, false));
    }
    if !parts.is_empty() {
        return parts.join(" ");
    }
    let waiting = model
        .counts
        .get(&OverviewLane::Waiting)
        .copied()
        .unwrap_or(0);
    match waiting {
        0 => "Nothing needs you right now.".into(),
        1 => "Nothing needs you right now. 1 of your PRs is waiting on others.".into(),
        n => format!("Nothing needs you right now. {n} of your PRs are waiting on others."),
    }
}

/// Where each PR sits in the queue's Action grouping: the lanes in the Overview's order, Merge split into Ready
/// (Merge) and Parked, and Other for PRs in no lane. Declared in group order; a PR in two lanes goes to the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewActionGroup {
    Answer,
    Review,
    Merge,
    Fix,
    Waiting,
    Parked,
    Other,
}

pub const OVERVIEW_ACTION_GROUPS: [OverviewActionGroup; 7] = [
    OverviewActionGroup::Answer,
    OverviewActionGroup::Review,
    OverviewActionGroup::Merge,
    OverviewActionGroup::Fix,
    OverviewActionGroup::Waiting,
    OverviewActionGroup::Parked,
    OverviewActionGroup::Other,
];

impl OverviewActionGroup {
    pub fn label(self) -> &'static str {
        match self {
            OverviewActionGroup::Answer => "Answer",
            OverviewActionGroup::Review => "Review",
            OverviewActionGroup::Merge => "Merge",
            OverviewActionGroup::Fix => "Fix",
            OverviewActionGroup::Waiting => "Waiting on others",
            OverviewActionGroup::Parked => "Parked",
            OverviewActionGroup::Other => "Other",
        }
    }

    /// `answer`, `parked`: the serde name, for group keys.
    pub fn id(self) -> &'static str {
        match self {
            OverviewActionGroup::Answer => "answer",
            OverviewActionGroup::Review => "review",
            OverviewActionGroup::Merge => "merge",
            OverviewActionGroup::Fix => "fix",
            OverviewActionGroup::Waiting => "waiting",
            OverviewActionGroup::Parked => "parked",
            OverviewActionGroup::Other => "other",
        }
    }
}

pub type ActionGroups = HashMap<String, OverviewActionGroup>;

fn group_of_lane(lane: OverviewLane) -> OverviewActionGroup {
    match lane {
        OverviewLane::Merge => OverviewActionGroup::Merge,
        OverviewLane::Answer => OverviewActionGroup::Answer,
        OverviewLane::Review => OverviewActionGroup::Review,
        OverviewLane::Fix => OverviewActionGroup::Fix,
        OverviewLane::Waiting => OverviewActionGroup::Waiting,
    }
}

/// Each PR URL's action group, from the lanes. A URL in no lane is absent: it is Other.
pub fn overview_action_groups(model: &OverviewModel) -> ActionGroups {
    let mut groups = ActionGroups::new();
    let mut assign = |rows: &[OverviewRow], group: OverviewActionGroup| {
        for e in rows.iter().flat_map(|r| &r.entries) {
            let current = groups.entry(e.member.url.clone()).or_insert(group);
            *current = (*current).min(group);
        }
    };
    for state in &model.lanes {
        assign(&state.rows, group_of_lane(state.lane));
        assign(&state.parked, OverviewActionGroup::Parked);
    }
    groups
}

/// A queue entry's action group: the first group any of its PRs is in, else Other.
pub fn action_group_of(item: &QueueItem, groups: &ActionGroups) -> OverviewActionGroup {
    item.subject
        .members
        .iter()
        .filter_map(|m| groups.get(&m.url).copied())
        .min()
        .unwrap_or(OverviewActionGroup::Other)
}
