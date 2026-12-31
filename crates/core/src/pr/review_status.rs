//! Ported from the donor's `lib/pr-review-status.ts`. `subjectReviewStatuses` groups stack members and is not ported.

use serde::{Deserialize, Serialize};

use crate::queue::signals::{QUEUE_SIGNALS_TTL, QueueSignals};
use crate::workbench::{PrState, ReviewMember};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewStatusKind {
    ChangesRequested,
    AwaitingReview,
    Approved,
    Draft,
    Merged,
    Closed,
    Unknown,
    Checking,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Danger,
    Warning,
    Success,
    Info,
    Muted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrReviewStatus {
    pub kind: ReviewStatusKind,
    pub label: String,
    pub tone: Tone,
    pub stale: bool,
    pub checked_at: Option<i64>,
    pub details: String,
}

fn decision(value: Option<&str>) -> Option<(ReviewStatusKind, &'static str, Tone)> {
    match value? {
        "CHANGES_REQUESTED" => Some((
            ReviewStatusKind::ChangesRequested,
            "Changes requested",
            Tone::Danger,
        )),
        // Forgejo never reports it (required approvals live in branch protection); kept so a value maps faithfully.
        "REVIEW_REQUIRED" => Some((
            ReviewStatusKind::AwaitingReview,
            "Awaiting review",
            Tone::Warning,
        )),
        "APPROVED" => Some((ReviewStatusKind::Approved, "Approved", Tone::Success)),
        _ => None,
    }
}

/// `Date.prototype.toLocaleString()` in en-US, in the server's time zone.
pub fn local_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .with_timezone(&chrono::Local)
        .format("%-m/%-d/%Y, %-I:%M:%S %p")
        .to_string()
}

/// Forgejo allows the merge in these states.
const MERGE_ALLOWED: [&str; 3] = ["CLEAN", "UNSTABLE", "HAS_HOOKS"];

/// Review policy and merge eligibility are independent. Never infer approval from review counts or checks.
pub fn pr_review_status(
    member: &ReviewMember,
    signals: Option<&QueueSignals>,
    checking: bool,
    now: i64,
) -> PrReviewStatus {
    let snapshot = signals.filter(|s| s.url == member.url && s.head_sha == member.head_sha);
    let status = snapshot.and_then(|s| s.readiness.as_ref());
    let checked_at = status.and(snapshot.map(|s| s.checked_at));
    let stale = checked_at.is_some_and(|c| now - c >= QUEUE_SIGNALS_TTL);
    let decided = status.and_then(|s| decision(s.review_decision.as_deref()));
    let result = |kind, label: String, tone, details: String| PrReviewStatus {
        kind,
        label,
        tone: if stale { Tone::Muted } else { tone },
        stale,
        checked_at,
        details: [
            details,
            if stale {
                "Out of date. Refresh status before relying on this decision.".into()
            } else {
                String::new()
            },
            match checked_at {
                Some(c) => format!("Last checked {}.", local_time(c)),
                None => "Review status has not been checked for this revision.".into(),
            },
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" "),
    };
    let previous = decided
        .map(|(_, label, _)| format!("Last review decision: {label}."))
        .unwrap_or_default();
    let state = status.map(|s| s.state.as_str());
    use ReviewStatusKind as K;
    let local = member.is_local();
    if member.merged || state == Some("MERGED") {
        return result(
            K::Merged,
            "Merged".into(),
            Tone::Info,
            format!("This PR has been merged. {previous}"),
        );
    }
    if member.state == PrState::Closed || state == Some("CLOSED") {
        return result(
            K::Closed,
            "Closed".into(),
            Tone::Muted,
            format!("This PR is closed without merging. {previous}"),
        );
    }
    if status.map_or(member.is_draft, |s| s.is_draft) {
        return result(
            K::Draft,
            "Draft".into(),
            Tone::Muted,
            format!("This PR is not ready for review. {previous}"),
        );
    }
    let Some(status) = status else {
        return if checking {
            result(
                K::Checking,
                "Checking review status".into(),
                Tone::Muted,
                if local {
                    "Reading your review of the current revision."
                } else {
                    "Waiting for Forgejo’s review decision for the current revision."
                }
                .into(),
            )
        } else {
            result(
                K::Unavailable,
                "Review status unavailable".into(),
                Tone::Muted,
                "Could not get a review decision for this revision. Use Refresh status to try again.".into(),
            )
        };
    };
    if let Some((kind, label, tone)) = decided {
        let details = match kind {
            K::Approved if local => {
                "You approved this revision. What else holds the merge is on its page."
            }
            K::ChangesRequested if local => "You requested changes on this PR.",
            _ if local => "This revision needs your approval.",
            K::Approved => {
                "Forgejo reports this PR approved. Checks and merge requirements are evaluated separately."
            }
            K::ChangesRequested => "Forgejo reports changes requested on this PR.",
            _ => "Forgejo reports required approvals are missing or no longer apply.",
        };
        return result(kind, label.into(), tone, details.into());
    }
    if let Some(other) = &status.review_decision {
        return result(
            K::Unknown,
            "Review status unknown".into(),
            Tone::Muted,
            if local {
                format!("Anvil does not recognize this review decision ({other}).")
            } else {
                format!(
                    "Forgejo reported a review decision Anvil does not recognize ({other}). Check the PR on Forgejo."
                )
            },
        );
    }
    // A Local PR's readiness always has a decision; without one, nothing is known of its reviews.
    if local {
        return result(
            K::Unknown,
            "Not reviewed".into(),
            Tone::Muted,
            "No review decision on the current revision.".into(),
        );
    }
    // No review decision: say who approved the current commit, else what the rules ask for when Forgejo allows the merge.
    let approvers = current_approvers(snapshot, &member.head_sha, None);
    if !approvers.is_empty() {
        return result(
            K::Approved,
            approved_by(&approvers),
            Tone::Success,
            "Approved on the current commit. Forgejo reports no review decision, so its rules may not require a review.".into(),
        );
    }
    if MERGE_ALLOWED.contains(&status.merge_state.as_str()) {
        return result(
            K::Unknown,
            "No review required".into(),
            Tone::Muted,
            "Forgejo reports no review decision and allows the merge, so its rules require no review.".into(),
        );
    }
    result(
        K::Unknown,
        "Not reviewed".into(),
        Tone::Muted,
        "No approvals on the current commit. Forgejo reports no review decision, so it does not say whether a review is required.".into(),
    )
}

/// Reviewers whose latest opinion approves the current commit, newest first. `exclude` leaves out a login.
pub fn current_approvers(
    signals: Option<&QueueSignals>,
    head_sha: &str,
    exclude: Option<&str>,
) -> Vec<String> {
    let reviews: Vec<_> = match signals {
        Some(s) => match &s.opinions {
            Some(o) => o.clone(),
            None => s.latest_review.clone().flatten().into_iter().collect(),
        },
        None => vec![],
    };
    let mut approving: Vec<_> = reviews
        .into_iter()
        .filter(|r| {
            r.state == "APPROVED"
                && r.head_sha.as_deref() == Some(head_sha)
                && !exclude.is_some_and(|e| r.author.eq_ignore_ascii_case(e))
        })
        .collect();
    approving.sort_by(|a, b| b.submitted_at.cmp(&a.submitted_at));
    let mut out: Vec<String> = vec![];
    for r in approving {
        if !out.contains(&r.author) {
            out.push(r.author);
        }
    }
    out
}

/// "Approved by plucked", or "Approved by plucked and 2 others".
pub fn approved_by(approvers: &[String]) -> String {
    match approvers.len() {
        1 => format!("Approved by {}", approvers[0]),
        n => format!(
            "Approved by {} and {} {}",
            approvers[0],
            n - 1,
            if n == 2 { "other" } else { "others" }
        ),
    }
}
