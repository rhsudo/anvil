//! CI on the base branch after a merge (plan.md G5 "Adds", a user request; not in the donor). When a PR the user
//! merged, or any PR into a watched repository's default branch, has landed in the last 7 days and the branch's head
//! then fails, the Overview's Fix lane shows it, focused on the merged PR and linking to the failing job.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::ai::overview::{
    OverviewEntry, OverviewLane, OverviewReason, OverviewRow, OverviewSinceSource, is_stale,
    waiting_label,
};
use crate::workbench::ReviewMember;

pub const BASE_CI_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// A merged PR, from Forgejo's PR JSON.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Merge {
    pub member: ReviewMember,
    pub merged_at: i64,
    pub merged_by: String,
    pub merge_sha: String,
    /// The base repository's default branch.
    pub default_branch: String,
}

/// The base branch's head after the latest counted merge into it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaseCi {
    pub repo: String,
    pub branch: String,
    pub head_sha: String,
    /// success | failure | pending (Forgejo's combined state; error counts as failure)
    pub state: String,
    pub failing_url: String,
    pub merged: ReviewMember,
    pub merged_at: i64,
    /// The head is the merge itself; otherwise commits landed after it.
    pub head_is_merge: bool,
}

/// The merges that count, the latest per (repo, branch): merged by `login`, or into a watched repository's default
/// branch; within `BASE_CI_WINDOW_MS` of `now`.
pub fn latest_merges(merges: Vec<Merge>, login: &str, watched: &[String], now: i64) -> Vec<Merge> {
    let same = |a: &str, b: &str| !a.is_empty() && a.eq_ignore_ascii_case(b);
    let mut latest: HashMap<(String, String), Merge> = HashMap::new();
    for m in merges {
        let counts = m.member.merged
            && now - m.merged_at <= BASE_CI_WINDOW_MS
            && (same(&m.merged_by, login)
                || (watched.iter().any(|w| same(w, &m.member.repo))
                    && m.member.base_branch == m.default_branch));
        if !counts {
            continue;
        }
        let key = (m.member.repo.to_lowercase(), m.member.base_branch.clone());
        if latest.get(&key).is_none_or(|l| m.merged_at > l.merged_at) {
            latest.insert(key, m);
        }
    }
    let mut out: Vec<Merge> = latest.into_values().collect();
    out.sort_by(|a, b| b.merged_at.cmp(&a.merged_at));
    out
}

/// Fix-lane rows for the failing branches.
pub fn base_ci_rows(list: &[BaseCi], now: i64) -> Vec<OverviewRow> {
    list.iter()
        .filter(|c| c.state == "failure")
        .map(|c| {
            let title = if c.head_is_merge {
                format!("{} is failing after #{} merged", c.branch, c.merged.number)
            } else {
                format!("{} is failing (last merge #{})", c.branch, c.merged.number)
            };
            let entry = OverviewEntry {
                member: c.merged.clone(),
                reasons: vec![OverviewReason::BaseBranchFailing],
                since: c.merged_at.min(now),
                source: OverviewSinceSource::Merged,
            };
            OverviewRow {
                id: format!("fix|base:{}:{}", c.repo, c.branch),
                lane: OverviewLane::Fix,
                title,
                focus: c.merged.clone(),
                reasons: vec![OverviewReason::BaseBranchFailing],
                shown: vec![],
                person: None,
                merge: None,
                since: entry.since,
                source: entry.source,
                waiting: waiting_label(entry.since, now),
                stale: is_stale(OverviewLane::Fix, entry.since, now),
                additions: None,
                deletions: None,
                files: None,
                link: Some(c.failing_url.clone()).filter(|u| !u.is_empty()),
                entries: vec![entry],
            }
        })
        .collect()
}

/// The branch's state from its head's combined status (Forgejo's JSON): failure when any status failed or errored,
/// pending while any runs, else success (no statuses: nothing to show). The failing link is the first failed status's
/// target, made absolute on `base`.
pub fn base_ci_of(
    merge: &Merge,
    head_sha: &str,
    combined: &serde_json::Value,
    base: &str,
) -> BaseCi {
    let statuses = combined
        .get("statuses")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let state_of = |s: &serde_json::Value| {
        s.get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let failed = statuses
        .iter()
        .find(|s| matches!(state_of(s).as_str(), "failure" | "error"));
    let state = if failed.is_some() {
        "failure"
    } else if statuses.iter().any(|s| state_of(s) == "pending") {
        "pending"
    } else {
        "success"
    };
    let failing_url = failed
        .and_then(|s| s.get("target_url").and_then(serde_json::Value::as_str))
        .map(|t| {
            if t.starts_with('/') {
                format!("{}{t}", base.trim_end_matches('/'))
            } else {
                t.to_string()
            }
        })
        .unwrap_or_default();
    BaseCi {
        repo: merge.member.repo.clone(),
        branch: merge.member.base_branch.clone(),
        head_sha: head_sha.to_string(),
        state: state.into(),
        failing_url,
        merged: merge.member.clone(),
        merged_at: merge.merged_at,
        head_is_merge: !merge.merge_sha.is_empty() && head_sha == merge.merge_sha,
    }
}
