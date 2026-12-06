//! Ported from the donor's `lib/merge-conflicts.ts`. Signature encoding is a renderer memo and is not ported.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::queue::signals::{QueueSignalRequest, QueueSignals, Readiness, queue_signal_key};

/// - `Computing`: Forgejo answered, but has not finished computing mergeability.
/// - `Unchecked`: no saved status for this head SHA yet, or the read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeConflictState {
    Conflicts,
    Clear,
    Computing,
    Unchecked,
}

/// States keyed by `url@headSha`, so a force-push never reuses an older revision's answer.
pub type MergeStates = HashMap<String, MergeConflictState>;

pub fn has_merge_conflicts(r: &Readiness) -> bool {
    r.mergeable == "CONFLICTING" || r.merge_state == "DIRTY"
}

pub fn merge_conflict_state(signals: Option<&QueueSignals>) -> MergeConflictState {
    let Some(readiness) = signals.and_then(|s| s.readiness.as_ref()) else {
        return MergeConflictState::Unchecked;
    };
    if has_merge_conflicts(readiness) {
        MergeConflictState::Conflicts
    } else if readiness.mergeable == "MERGEABLE" {
        MergeConflictState::Clear
    } else {
        MergeConflictState::Computing
    }
}

pub fn member_merge_state(
    member: &QueueSignalRequest,
    states: Option<&MergeStates>,
) -> MergeConflictState {
    states
        .and_then(|s| s.get(&queue_signal_key(&member.url, &member.head_sha)))
        .copied()
        .unwrap_or(MergeConflictState::Unchecked)
}

/// One state per requested revision; values for other revisions are ignored.
pub fn merge_states(requests: &[QueueSignalRequest], values: &[&QueueSignals]) -> MergeStates {
    let by_key: HashMap<String, &QueueSignals> = values
        .iter()
        .map(|v| (queue_signal_key(&v.url, &v.head_sha), *v))
        .collect();
    requests
        .iter()
        .map(|r| {
            let key = queue_signal_key(&r.url, &r.head_sha);
            let state = merge_conflict_state(by_key.get(&key).copied());
            (key, state)
        })
        .collect()
}

/// Pending lookups, for the line that explains PRs the filter cannot place yet.
pub fn count_unsettled(
    requests: &[QueueSignalRequest],
    states: Option<&MergeStates>,
) -> (usize, usize) {
    let (mut computing, mut unchecked) = (0, 0);
    for r in requests {
        match member_merge_state(r, states) {
            MergeConflictState::Computing => computing += 1,
            MergeConflictState::Unchecked => unchecked += 1,
            _ => {}
        }
    }
    (computing, unchecked)
}
