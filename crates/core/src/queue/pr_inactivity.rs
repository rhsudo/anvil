//! Ported from the donor's `lib/pr-inactivity.ts`.

use std::collections::HashSet;

use serde_json::Value;

use crate::workbench::{PrState, ReviewSubject, iso_ms};

pub const DEFAULT_PR_INACTIVITY_DAYS: u32 = 30;
pub const MAX_PR_INACTIVITY_DAYS: u32 = 36500;

/// Days without an update after which an open PR leaves the queue. `0` means never.
pub fn normalize_pr_inactivity_days(value: &Value) -> u32 {
    value
        .as_u64()
        .filter(|d| *d <= MAX_PR_INACTIVITY_DAYS.into())
        .map_or(DEFAULT_PR_INACTIVITY_DAYS, |d| d as u32)
}

pub fn is_pr_recently_updated(updated_at: &str, days: u32, now: i64) -> bool {
    if days == 0 {
        return true;
    }
    // Missing dates must not silently discard work.
    iso_ms(updated_at).is_none_or(|updated| updated >= now - i64::from(days) * 86_400_000)
}

pub fn matches_pr_inactivity(
    subject: &ReviewSubject,
    days: u32,
    now: i64,
    starred_urls: &HashSet<String>,
) -> bool {
    subject.members.iter().any(|m| {
        starred_urls.contains(&m.url)
            || (m.state == PrState::Open
                && !m.merged
                && is_pr_recently_updated(&m.updated_at, days, now))
    })
}
