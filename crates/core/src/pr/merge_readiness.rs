//! Ported from the donor's `lib/merge-readiness.ts`: whether the host reports a PR mergeable, and why not.
//!
//! Not ported: `subjectReadiness` (stacks), and the token-scope explanations of a BLOCKED answer (`read:org`,
//! `workflow`, fine-grained tokens): the donor host's token scopes have no Forgejo counterpart. The server derives the
//! merge state from `mergeable`, the checks, the base branch's protection and a compare with the base
//! (docs/decisions.md): CLEAN, DIRTY, BEHIND (the protection blocks outdated branches), BLOCKED (required checks
//! running, approvals missing, or no merge rights) and UNSTABLE (checks failing, or running with no rule asking for
//! them) occur; HAS_HOOKS and merge queues never do, and their branches are kept so the wording stays one port.

use serde::{Deserialize, Serialize};

use crate::pr::merge_conflicts::has_merge_conflicts;
use crate::pr::review_status::Tone;
use crate::queue::signals::{ChecksState, QUEUE_SIGNALS_TTL, QueueSignals};
use crate::workbench::{PrState, ReviewMember};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeReadiness {
    pub label: String,
    pub tone: Tone,
    pub ready: bool,
    pub details: Vec<String>,
    pub checked_at: Option<i64>,
    pub stale: bool,
    /// The tone the host's last answer had; `tone` turns muted once that answer is out of date.
    pub reported_tone: Tone,
    /// BLOCKED, yet every requirement Anvil can see is met.
    pub mismatch: bool,
}

pub const BLOCKED_LABEL: &str = "Forgejo reports this as blocked";
pub const BLOCKED_DETAIL: &str = "Every requirement Anvil can see is met. Forgejo works out merge rules for the account and access asking, so check the PR on Forgejo.";
/// The host allows the merge in these states, so the branch rules do not require an up-to-date branch.
const MERGE_ALLOWED: [&str; 3] = ["CLEAN", "UNSTABLE", "HAS_HOOKS"];

/// Readiness as its badge words it: "Ready to merge", or "Ready to merge · Out of date" when stale.
pub fn readiness_label(r: &MergeReadiness, stale_label: Option<&str>) -> String {
    if r.stale && r.label != "Readiness out of date" {
        format!("{} · {}", r.label, stale_label.unwrap_or("Out of date"))
    } else {
        r.label.clone()
    }
}

/// The host evaluates merge policy. Counts of approvals or passing checks cannot replace that decision.
pub fn merge_readiness(
    member: &ReviewMember,
    signals: Option<&QueueSignals>,
    now: i64,
) -> MergeReadiness {
    let snapshot = signals.filter(|s| s.url == member.url && s.head_sha == member.head_sha);
    let status = snapshot.and_then(|s| s.readiness.as_ref());
    let checked_at = status.and(snapshot.map(|s| s.checked_at));
    let stale = checked_at.is_some_and(|at| now - at >= QUEUE_SIGNALS_TTL);
    let result = |label: &str, tone: Tone, details: Vec<String>, ready: bool, mismatch: bool| {
        MergeReadiness {
            label: if stale && ready {
                "Readiness out of date".into()
            } else {
                label.into()
            },
            tone: if stale { Tone::Muted } else { tone },
            reported_tone: tone,
            ready: ready && !stale,
            details: if stale {
                [
                    vec![format!(
                        "Last reported: {label}. Refresh status before relying on it."
                    )],
                    details,
                ]
                .concat()
            } else {
                details
            },
            checked_at,
            stale,
            mismatch,
        }
    };
    // A cached open status must not make a now-completed PR appear mergeable.
    let state = if member.merged {
        "MERGED"
    } else if member.state == PrState::Closed {
        "CLOSED"
    } else {
        status.map_or("OPEN", |s| s.state.as_str())
    };
    if state == "MERGED" {
        return result(
            "Merged",
            Tone::Muted,
            vec!["This PR has already been merged.".into()],
            false,
            false,
        );
    }
    if state == "CLOSED" {
        return result(
            "Closed",
            Tone::Muted,
            vec!["This PR is closed without merging.".into()],
            false,
            false,
        );
    }
    let local = member.is_local();
    let (Some(status), Some(snapshot)) = (status, snapshot) else {
        return result(
            "Readiness unknown",
            Tone::Muted,
            vec![
                if local {
                    "What the merge needs has not been checked for this revision."
                } else {
                    "Forgejo merge requirements have not been checked for this revision."
                }
                .into(),
            ],
            false,
            false,
        );
    };

    let base = if status.base_branch.is_empty() {
        &member.base_branch
    } else {
        &status.base_branch
    };
    let mut details: Vec<String> = vec![];
    let conflicts = has_merge_conflicts(status);
    // A Local PR never has to be up to date: it is squashed onto its base as it is.
    let update_required = status.merge_state == "BEHIND" && !local;
    let decision = status.review_decision.as_deref();
    let checks = snapshot.checks.state;
    if conflicts {
        details.push(format!(
            "Rebase onto {base}, or merge {base} into this PR branch, and resolve the conflicts before merging."
        ));
    }
    if update_required {
        details.push(format!("Forgejo requires this branch to be up to date with {base}. Rebase onto {base}, or merge {base} into this PR branch, then let required checks run again."));
    }
    if status.is_draft {
        details.push("Mark this PR ready for review before merging.".into());
    }
    if decision == Some("CHANGES_REQUESTED") {
        details.push(
            "Changes have been requested. Address the review and obtain the required approval."
                .into(),
        );
    }
    if decision == Some("REVIEW_REQUIRED") {
        details.push(
            "Required approvals are missing or no longer apply to the current changes.".into(),
        );
    }
    if let Some(held) = &status.held {
        details.push(held.clone());
    }
    if checks == ChecksState::Failure && !local {
        details.push(
            "Some checks are failing. Open Forgejo to see which checks are required for merging."
                .into(),
        );
    }
    if checks == ChecksState::Pending && !local {
        details.push("Some checks are still running or waiting to start.".into());
    }
    if let Some(behind) = status
        .behind_by
        .filter(|b| *b > 0 && !conflicts && !update_required)
    {
        let text = format!(
            "Behind {base} by {behind} commit{}",
            if behind == 1 { "" } else { "s" }
        );
        details.push(
            if local || MERGE_ALLOWED.contains(&status.merge_state.as_str()) {
                format!("{text}; updating is optional for merging.")
            } else {
                format!("{text}. Forgejo hasn’t said whether it must be updated.")
            },
        );
    }
    let with = |extra: &str| [details.clone(), vec![extra.to_string()]].concat();
    if conflicts {
        return result("Merge conflicts", Tone::Danger, details, false, false);
    }
    if update_required {
        return result(
            "Update required to merge",
            Tone::Warning,
            details,
            false,
            false,
        );
    }
    if status.is_draft {
        return result("Draft PR", Tone::Muted, details, false, false);
    }
    if decision == Some("CHANGES_REQUESTED") {
        return result("Changes requested", Tone::Danger, details, false, false);
    }
    if decision == Some("REVIEW_REQUIRED") {
        return result("Approval required", Tone::Warning, details, false, false);
    }
    if local {
        return if status.held.is_some() {
            let label = match (status.merge_state.as_str(), checks) {
                ("UNSTABLE", ChecksState::Pending) => "Checks running",
                ("UNSTABLE", _) => "Checks need attention",
                _ => "Merge held",
            };
            result(label, Tone::Warning, details, false, false)
        } else if status.merge_state == "CLEAN" && status.mergeable == "MERGEABLE" {
            let ready = with("Nothing holds the merge of this revision.");
            result("Ready to merge", Tone::Success, ready, true, false)
        } else {
            let unknown = with(
                "Anvil has not finished checking what the merge needs. Refresh status shortly.",
            );
            result("Readiness unknown", Tone::Muted, unknown, false, false)
        };
    }
    if let Some(queue) = &status.queue_state {
        let text = format!(
            "Forgejo is processing this PR in the merge queue ({}).",
            queue.to_lowercase().replace('_', " ")
        );
        return result("In merge queue", Tone::Warning, with(&text), false, false);
    }
    // BLOCKED while required checks run, with no review blocker, is a wait, not a failure.
    if status.merge_state == "BLOCKED" && checks == ChecksState::Pending {
        return result(
            "Checks running",
            Tone::Warning,
            with(
                "Forgejo blocks merging until required checks finish. Recheck when they complete; other requirements may remain.",
            ),
            false,
            false,
        );
    }
    if status.merge_state == "BLOCKED"
        && status.mergeable == "MERGEABLE"
        && matches!(checks, ChecksState::Success | ChecksState::Neutral)
    {
        return result(
            BLOCKED_LABEL,
            Tone::Warning,
            with(BLOCKED_DETAIL),
            false,
            true,
        );
    }
    if status.merge_state == "BLOCKED" {
        return result(
            "Merge blocked",
            Tone::Danger,
            with(
                "Forgejo reports unmet merge requirements. Open Forgejo for the complete list, including branch protection rules.",
            ),
            false,
            false,
        );
    }
    if status.merge_state == "UNSTABLE" && checks == ChecksState::Pending {
        let sha: String = member.head_sha.chars().take(7).collect();
        return result(
            "Checks still running",
            Tone::Warning,
            with(&format!(
                "The branch rule doesn’t require the checks on {sha}, so it can be merged before they finish."
            )),
            false,
            false,
        );
    }
    if status.merge_state == "UNSTABLE" {
        return result(
            "Checks need attention",
            Tone::Warning,
            with(
                "Forgejo reports an unstable check state. Inspect required checks on Forgejo before merging.",
            ),
            false,
            false,
        );
    }
    if status.merge_state == "CLEAN" && status.mergeable == "MERGEABLE" {
        if status.merge_queue {
            return result(
                "Ready for merge queue",
                Tone::Success,
                with(
                    "Forgejo reports merge requirements satisfied. Add this PR to its base branch’s merge queue on Forgejo.",
                ),
                true,
                false,
            );
        }
        return result(
            "Ready to merge",
            Tone::Success,
            with(
                "Forgejo reports merge requirements satisfied for this revision. Your permissions and available merge methods are checked on Forgejo.",
            ),
            true,
            false,
        );
    }
    result(
        "Readiness unknown",
        Tone::Muted,
        with(if status.merge_state == "HAS_HOOKS" {
            "Repository hooks may impose additional requirements. Check merge eligibility on Forgejo."
        } else {
            "Forgejo has not finished evaluating merge requirements. Refresh status shortly."
        }),
        false,
        false,
    )
}

/// The readiness badge's words for one PR.
pub fn member_readiness(member: &ReviewMember, signals: Option<&QueueSignals>, now: i64) -> String {
    merge_readiness(member, signals, now).label
}
