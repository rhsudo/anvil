//! Ported from the donor's `lib/queue-filters.ts`.
//!
//! Not ported: briefing prioritization (Anvil briefs only when asked, in the queue's order), the notification-digest `urls` filter
//! (notifications are dropped), and the retired dependency migration (stacks are
//! dropped, so `kind: "stack"` normalizes to `all`). The explanation filter is kept as data: no item carries an
//! explanation, so it matches only `all` / `none`. The briefing filter adds `stale` and `none` to the donor's states.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ai::overview::OverviewLane;
use crate::pr::lifecycle::is_open_pr;
use crate::pr::merge_conflicts::{MergeConflictState, MergeStates, member_merge_state};
use crate::queue::groups::GroupBy;
use crate::queue::pr_label_filter::{
    PrLabelFilter, describe_label_filter, label_filter_active, matches_label_filter,
    normalize_label_filter,
};
use crate::queue::pr_list_sort::{PrListSort, normalize_pr_list_sort};
use crate::queue::response_needed::needs_response;
use crate::queue::signals::QueueSignalRequest;
use crate::workbench::{
    Attention, Briefing, BriefingStatus, QueueItem, ReviewMember, ReviewRunStatus, Role,
    fingerprint, iso_ms,
};

macro_rules! choice {
    ($(#[$m:meta])* $name:ident { $($variant:ident),+ }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name {
            #[default]
            $($variant),+
        }
    };
}

choice!(ReadStatus { All, Unread, Read });
choice!(Involvement {
    All,
    Mine,
    Review,
    Authored,
    Response
});
choice!(PrStatusFilter { All, Ready, Draft });
choice!(
    /// Stacks are not in the port, so every subject is a PR.
    KindFilter { All, Pr }
);
choice!(ExplanationFilter {
    All,
    None,
    Ready,
    Outdated,
    Generating,
    Failed
});
choice!(AttentionFilter {
    All,
    Updated,
    Requested,
    Other
});
choice!(BriefingFilter {
    All,
    Generating,
    Queued,
    Ready,
    Paused,
    Failed,
    Stale,
    None
});
choice!(BriefingScope { Matches, All });
choice!(MergeFilter { All, Conflicts });

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueFilters {
    pub sort: PrListSort,
    /// Not a filter: like `sort`, it only arranges the list.
    pub group_by: GroupBy,
    pub starred_only: bool,
    pub read_status: ReadStatus,
    pub involvement: Involvement,
    pub query: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repos: Option<Vec<String>>,
    pub author: String,
    pub target_branch: String,
    pub status: PrStatusFilter,
    pub created_within: u32,
    pub updated_within: u32,
    pub labels: PrLabelFilter,
    pub kind: KindFilter,
    pub explanation: ExplanationFilter,
    pub attention: AttentionFilter,
    /// Narrows the list only; it never decides which briefings run.
    pub briefing: BriefingFilter,
    pub briefing_scope: BriefingScope,
    /// Merge conflicts reported by Forgejo. Needs status for every candidate PR.
    pub merge: MergeFilter,
    /// Only PRs in this Overview lane: "Show all" and the lane counts open the queue this way. Absent in filters saved
    /// before the Overview existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<OverviewLane>,
    /// The lane's PRs, resolved by the server before matching (`with_lane_urls`). Never saved; without it, `lane`
    /// matches every PR.
    #[serde(skip)]
    pub lane_urls: Option<Vec<String>>,
}

impl Default for QueueFilters {
    fn default() -> Self {
        QueueFilters {
            sort: PrListSort::default(),
            group_by: GroupBy::None,
            starred_only: false,
            read_status: ReadStatus::All,
            involvement: Involvement::All,
            query: String::new(),
            repo: "all".into(),
            repos: None,
            author: "all".into(),
            target_branch: String::new(),
            status: PrStatusFilter::All,
            created_within: 0,
            updated_within: 0,
            labels: PrLabelFilter::default(),
            kind: KindFilter::All,
            explanation: ExplanationFilter::All,
            attention: AttentionFilter::All,
            briefing: BriefingFilter::All,
            briefing_scope: BriefingScope::Matches,
            merge: MergeFilter::All,
            lane: None,
            lane_urls: None,
        }
    }
}

pub const RECENCY_DAYS: [u32; 7] = [0, 7, 14, 30, 90, 180, 365];

fn is_repo_name(r: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    };
    matches!(r.split_once('/'), Some((owner, name)) if ok(owner) && ok(name))
}

/// Accept anything a saved view or an older version stored; unknown values fall back to defaults.
pub fn normalize_queue_filters(value: &Value) -> QueueFilters {
    let raw = |k: &str| value.get(k).cloned().unwrap_or(Value::Null);
    fn choice<T: DeserializeOwned + Default>(v: Value) -> T {
        serde_json::from_value(v).unwrap_or_default()
    }
    let text = |k: &str, fallback: &str| match value.get(k) {
        Some(Value::String(s)) => s.chars().take(300).collect(),
        _ => fallback.to_string(),
    };
    let days = |k: &str| {
        value
            .get(k)
            .and_then(Value::as_f64)
            .and_then(|d| RECENCY_DAYS.iter().copied().find(|r| f64::from(*r) == d))
            .unwrap_or(0)
    };
    let repos = value
        .get("repos")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .map(|a| {
            let mut out: Vec<String> = vec![];
            for r in a
                .iter()
                .filter_map(Value::as_str)
                .filter(|r| is_repo_name(r))
            {
                let r = r.to_lowercase();
                if !out.contains(&r) {
                    out.push(r);
                }
            }
            out.truncate(100);
            out
        });
    let unread_only = value.get("unreadOnly") == Some(&Value::Bool(true));
    QueueFilters {
        sort: normalize_pr_list_sort(&raw("sort"), false),
        group_by: choice(raw("groupBy")),
        starred_only: value.get("starredOnly") == Some(&Value::Bool(true)),
        read_status: serde_json::from_value(raw("readStatus")).unwrap_or(if unread_only {
            ReadStatus::Unread
        } else {
            ReadStatus::All
        }),
        involvement: choice(raw("involvement")),
        query: text("query", ""),
        repo: text("repo", "all"),
        repos,
        author: text("author", "all"),
        target_branch: text("targetBranch", "").trim().to_string(),
        status: choice(raw("status")),
        created_within: days("createdWithin"),
        updated_within: days("updatedWithin"),
        labels: normalize_label_filter(
            value
                .get("labels")
                .or(value.get("label"))
                .unwrap_or(&Value::Null),
        ),
        kind: choice(raw("kind")),
        explanation: choice(raw("explanation")),
        attention: choice(raw("attention")),
        briefing: choice(raw("briefing")),
        briefing_scope: choice(raw("briefingScope")),
        merge: choice(raw("merge")),
        lane: serde_json::from_value(raw("lane")).ok(),
        lane_urls: None,
    }
}

/// The filters with their Overview lane resolved to its PRs, for matching.
pub fn with_lane_urls(
    filters: &QueueFilters,
    urls: Option<&std::collections::BTreeMap<OverviewLane, Vec<String>>>,
) -> QueueFilters {
    let lane_urls = filters
        .lane
        .map(|lane| urls.and_then(|u| u.get(&lane).cloned()).unwrap_or_default());
    QueueFilters {
        lane_urls,
        ..filters.clone()
    }
}

/// Case-sensitive, whole-branch glob. `*` includes slashes; `?` matches one character. No regular expressions, so
/// branch punctuation stays literal and patterns cannot backtrack catastrophically.
pub fn matches_target_branch(branch: &str, pattern: &str) -> bool {
    let pattern: Vec<char> = pattern.trim().chars().collect();
    if pattern.is_empty() {
        return true;
    }
    let branch: Vec<char> = branch.chars().collect();
    let (mut b, mut p, mut star, mut retry) = (0, 0, None, 0);
    while b < branch.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some(p);
            p += 1;
            retry = b;
        } else if pattern.get(p).is_some_and(|c| *c == '?' || *c == branch[b]) {
            b += 1;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            retry += 1;
            b = retry;
        } else {
            return false;
        }
    }
    while pattern.get(p) == Some(&'*') {
        p += 1;
    }
    p == pattern.len()
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn is_my_pr(member: &ReviewMember, login: Option<&str>) -> bool {
    let Some(me) = login.filter(|l| !l.is_empty()) else {
        return false;
    };
    same(&member.author, me)
        || member.assignees.iter().flatten().any(|n| same(n, me))
        || member.requested_reviewers.iter().any(|n| same(n, me))
        || matches!(member.role, Role::Assigned | Role::ReviewRequested)
}

pub fn matches_involvement(
    member: &ReviewMember,
    involvement: Involvement,
    login: Option<&str>,
) -> bool {
    if involvement == Involvement::All {
        return true;
    }
    let Some(me) = login.filter(|l| !l.is_empty()) else {
        return false;
    };
    match involvement {
        Involvement::Mine => is_my_pr(member, login),
        Involvement::Authored | Involvement::Response => same(&member.author, me),
        _ => {
            member.assignees.iter().flatten().any(|n| same(n, me))
                || member.requested_reviewers.iter().any(|n| same(n, me))
                || matches!(member.role, Role::Assigned | Role::ReviewRequested)
        }
    }
}

pub fn matches_repositories(repo: &str, filters: &QueueFilters) -> bool {
    (filters.repo == "all" || same(repo, &filters.repo))
        && filters
            .repos
            .as_ref()
            .is_none_or(|list| list.is_empty() || list.iter().any(|r| same(r, repo)))
}

/// A briefing's filter state. Cancelled and missing briefings are `None`; a ready one written before the PR's latest
/// change is `Stale`.
fn briefing_state(briefing: Option<&Briefing>) -> BriefingFilter {
    match briefing.map(|b| (b.status, b.stale)) {
        Some((BriefingStatus::Generating, _)) => BriefingFilter::Generating,
        Some((BriefingStatus::Queued, _)) => BriefingFilter::Queued,
        Some((BriefingStatus::Ready, false)) => BriefingFilter::Ready,
        Some((BriefingStatus::Ready, true)) => BriefingFilter::Stale,
        Some((BriefingStatus::Paused, _)) => BriefingFilter::Paused,
        Some((BriefingStatus::Failed, _)) => BriefingFilter::Failed,
        Some((BriefingStatus::Cancelled, _)) | None => BriefingFilter::None,
    }
}

fn briefing_matches(briefing: Option<&Briefing>, filter: BriefingFilter) -> bool {
    briefing_state(briefing) == filter
}

/// Counts for the briefing chips.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BriefingCounts {
    pub all: usize,
    pub generating: usize,
    pub queued: usize,
    pub ready: usize,
    pub stale: usize,
    pub failed: usize,
    pub none: usize,
}

/// The donor's `tallyBriefings`, with Anvil's states (no pauses; out-of-date and unbriefed counted).
pub fn tally_briefings(items: &[QueueItem]) -> BriefingCounts {
    let mut c = BriefingCounts::default();
    for item in items {
        c.all += 1;
        match briefing_state(item.briefing.as_ref()) {
            BriefingFilter::Generating => c.generating += 1,
            BriefingFilter::Queued => c.queued += 1,
            BriefingFilter::Ready => c.ready += 1,
            BriefingFilter::Stale => c.stale += 1,
            BriefingFilter::Failed => c.failed += 1,
            _ => c.none += 1,
        }
    }
    c
}

/// The donor's `countBriefings`: every other filter applies, so a chip's count is what clicking it shows.
pub fn count_briefings(
    items: &[QueueItem],
    filters: &QueueFilters,
    now: i64,
    login: Option<&str>,
    merge: Option<&MergeStates>,
) -> BriefingCounts {
    let scope = QueueFilters {
        briefing: BriefingFilter::All,
        ..filters.clone()
    };
    let shown: Vec<QueueItem> = items
        .iter()
        .filter(|i| matches_queue_filters(i, &scope, now, login, merge))
        .cloned()
        .collect();
    tally_briefings(&shown)
}

/// Every PR-specific condition must match the same open PR. `merge` is required for the merge filter: a PR without
/// a known state does not match.
pub fn matches_queue_filters(
    item: &QueueItem,
    filters: &QueueFilters,
    now: i64,
    login: Option<&str>,
    merge: Option<&MergeStates>,
) -> bool {
    let subject = &item.subject;
    let attention = match item.attention {
        Attention::Updated => AttentionFilter::Updated,
        Attention::Requested => AttentionFilter::Requested,
        Attention::Other => AttentionFilter::Other,
    };
    if filters.attention != AttentionFilter::All && attention != filters.attention {
        return false;
    }
    if filters.briefing != BriefingFilter::All
        && !briefing_matches(item.briefing.as_ref(), filters.briefing)
    {
        return false;
    }
    if filters.explanation != ExplanationFilter::All {
        let state = match &item.review {
            None => ExplanationFilter::None,
            Some(r) if r.status == Some(ReviewRunStatus::Generating) => {
                ExplanationFilter::Generating
            }
            Some(r) if r.status == Some(ReviewRunStatus::Failed) => ExplanationFilter::Failed,
            Some(r)
                if r.snapshot
                    .as_ref()
                    .is_some_and(|s| s.fingerprint == fingerprint(subject)) =>
            {
                ExplanationFilter::Ready
            }
            Some(_) => ExplanationFilter::Outdated,
        };
        if filters.explanation != state {
            return false;
        }
    }
    let recent = |date: &str, days: u32| {
        days == 0 || iso_ms(date).is_some_and(|d| d >= now - i64::from(days) * 86_400_000)
    };
    let has = |list: &Option<Vec<String>>, url: &str| {
        list.as_ref().is_some_and(|l| l.iter().any(|u| u == url))
    };
    let query = filters.query.trim().to_lowercase();
    subject.members.iter().any(|m| {
        let open = is_open_pr(m);
        (filters.starred_only || open)
            && (!filters.starred_only || has(&item.starred_urls, &m.url))
            && (filters.lane.is_none()
                || filters.lane_urls.is_none()
                || has(&filters.lane_urls, &m.url))
            && (filters.read_status == ReadStatus::All
                || (filters.read_status == ReadStatus::Unread) == has(&item.unread_urls, &m.url))
            && matches_involvement(m, filters.involvement, login)
            && (filters.involvement != Involvement::Response
                || (open && needs_response(item.responses.as_ref().and_then(|r| r.get(&m.url)))))
            && matches_repositories(&m.repo, filters)
            && (filters.author == "all" || same(&m.author, &filters.author))
            && matches_target_branch(&m.base_branch, &filters.target_branch)
            && match filters.status {
                PrStatusFilter::All => true,
                PrStatusFilter::Draft => open && m.is_draft,
                PrStatusFilter::Ready => open && !m.is_draft,
            }
            && matches_label_filter(&m.labels, &filters.labels)
            && (filters.merge == MergeFilter::All
                || (open
                    && member_merge_state(
                        &QueueSignalRequest {
                            url: m.url.clone(),
                            head_sha: m.head_sha.clone(),
                        },
                        merge,
                    ) == MergeConflictState::Conflicts))
            && recent(&m.created_at, filters.created_within)
            && recent(&m.updated_at, filters.updated_within)
            && format!(
                "{} {} {} #{} {}",
                subject.title, m.title, m.repo, m.number, m.author
            )
            .to_lowercase()
            .contains(&query)
    })
}

/// How many filters differ from the defaults. Sort, grouping and briefing scope are not filters.
pub fn active_queue_filter_count(filters: &QueueFilters) -> usize {
    let d = QueueFilters::default();
    [
        filters.starred_only != d.starred_only,
        filters.read_status != d.read_status,
        filters.involvement != d.involvement,
        filters.query != d.query,
        filters.repo != d.repo,
        filters.author != d.author,
        filters.target_branch != d.target_branch,
        filters.status != d.status,
        filters.created_within != d.created_within,
        filters.updated_within != d.updated_within,
        label_filter_active(&filters.labels),
        filters.kind != d.kind,
        filters.explanation != d.explanation,
        filters.attention != d.attention,
        filters.briefing != d.briefing,
        filters.merge != d.merge,
        filters.repos.as_ref().is_some_and(|r| !r.is_empty()),
        filters.lane.is_some(),
    ]
    .into_iter()
    .filter(|x| *x)
    .count()
}

/// The filters with one chip's field (`FilterChip::key`) back at its default, or every chip's when `key` is empty. Sort,
/// grouping and briefing scope are not filters and stay. An unknown key changes nothing.
pub fn clear_queue_filter(f: &QueueFilters, key: &str) -> QueueFilters {
    if key.is_empty() {
        return describe_queue_filters(f)
            .iter()
            .fold(f.clone(), |f, chip| clear_queue_filter(&f, chip.key));
    }
    let d = QueueFilters::default();
    let mut f = f.clone();
    match key {
        "starredOnly" => f.starred_only = d.starred_only,
        "readStatus" => f.read_status = d.read_status,
        "involvement" => f.involvement = d.involvement,
        "repos" => f.repos = d.repos,
        "lane" => {
            f.lane = d.lane;
            f.lane_urls = d.lane_urls;
        }
        "query" => f.query = d.query,
        "repo" => f.repo = d.repo,
        "author" => f.author = d.author,
        "targetBranch" => f.target_branch = d.target_branch,
        "status" => f.status = d.status,
        "createdWithin" => f.created_within = d.created_within,
        "updatedWithin" => f.updated_within = d.updated_within,
        "labels" => f.labels = d.labels,
        "kind" => f.kind = d.kind,
        "explanation" => f.explanation = d.explanation,
        "merge" => f.merge = d.merge,
        "briefing" => f.briefing = d.briefing,
        "attention" => f.attention = d.attention,
        _ => {}
    }
    f
}

/// One removable chip per active filter: the `QueueFilters` field it clears (camelCase) and its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FilterChip {
    pub key: &'static str,
    pub label: String,
}

pub fn describe_queue_filters(f: &QueueFilters) -> Vec<FilterChip> {
    let d = QueueFilters::default();
    let chip = |active: bool, key: &'static str, label: String| {
        active.then_some(FilterChip { key, label })
    };
    [
        chip(f.starred_only, "starredOnly", "Starred PRs".into()),
        chip(
            f.read_status != d.read_status,
            "readStatus",
            if f.read_status == ReadStatus::Unread {
                "Unread PRs"
            } else {
                "Read PRs"
            }
            .into(),
        ),
        chip(
            f.involvement != d.involvement,
            "involvement",
            match f.involvement {
                Involvement::All => "All PRs",
                Involvement::Mine => "Involving me",
                Involvement::Review => "Needs my review",
                Involvement::Authored => "Authored by me",
                Involvement::Response => "Needs my response",
            }
            .into(),
        ),
        chip(
            f.repos.as_ref().is_some_and(|r| !r.is_empty()),
            "repos",
            format!(
                "Repositories: {}",
                f.repos.as_deref().unwrap_or_default().join(", ")
            ),
        ),
        chip(
            f.lane.is_some(),
            "lane",
            format!("Overview: {}", f.lane.map_or("", OverviewLane::label)),
        ),
        chip(f.query != d.query, "query", format!("Search: {}", f.query)),
        chip(f.repo != d.repo, "repo", f.repo.clone()),
        chip(
            f.author != d.author,
            "author",
            format!("Author: {}", f.author),
        ),
        chip(
            f.target_branch != d.target_branch,
            "targetBranch",
            format!("Target branch: {}", f.target_branch),
        ),
        chip(
            f.status != d.status,
            "status",
            if f.status == PrStatusFilter::Draft {
                "Draft PRs"
            } else {
                "Open, not draft"
            }
            .into(),
        ),
        chip(
            f.created_within != 0,
            "createdWithin",
            format!("Created: last {} days", f.created_within),
        ),
        chip(
            f.updated_within != 0,
            "updatedWithin",
            format!("Updated: last {} days", f.updated_within),
        ),
        chip(
            label_filter_active(&f.labels),
            "labels",
            describe_label_filter(&f.labels),
        ),
        chip(f.kind != d.kind, "kind", "Standalone PRs".into()),
        chip(
            f.explanation != d.explanation,
            "explanation",
            format!(
                "AI explanation: {}",
                match f.explanation {
                    ExplanationFilter::All => "any state",
                    ExplanationFilter::None => "not generated",
                    ExplanationFilter::Ready => "up to date",
                    ExplanationFilter::Outdated => "needs regeneration",
                    ExplanationFilter::Generating => "generating",
                    ExplanationFilter::Failed => "generation failed",
                }
            ),
        ),
        chip(f.merge != d.merge, "merge", "Merge conflicts".into()),
        chip(
            f.briefing != d.briefing,
            "briefing",
            format!(
                "Briefing: {}",
                match f.briefing {
                    BriefingFilter::All => "any state",
                    BriefingFilter::Generating => "generating",
                    BriefingFilter::Queued => "queued",
                    BriefingFilter::Ready => "ready",
                    BriefingFilter::Paused => "paused",
                    BriefingFilter::Failed => "failed",
                    BriefingFilter::Stale => "out of date",
                    BriefingFilter::None => "none",
                }
            ),
        ),
        chip(
            f.attention != d.attention,
            "attention",
            match f.attention {
                AttentionFilter::All => "All changes",
                AttentionFilter::Requested => "Review requested",
                AttentionFilter::Updated => "Changed since AI explanation",
                AttentionFilter::Other => "Other changes",
            }
            .into(),
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn is_sha(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// PR revisions the merge filter must know about: open PRs that match every other filter. Empty while the filter is
/// off, so turning it off stops all merge-state reads.
pub fn merge_filter_candidates(
    items: &[QueueItem],
    filters: &QueueFilters,
    now: i64,
    login: Option<&str>,
) -> Vec<QueueSignalRequest> {
    if filters.merge == MergeFilter::All {
        return vec![];
    }
    let others = QueueFilters {
        merge: MergeFilter::All,
        ..filters.clone()
    };
    let mut out: Vec<QueueSignalRequest> = vec![];
    for item in items
        .iter()
        .filter(|i| matches_queue_filters(i, &others, now, login, None))
    {
        for m in item
            .subject
            .members
            .iter()
            .filter(|m| is_open_pr(m) && is_sha(&m.head_sha))
        {
            let alone = QueueItem {
                subject: crate::workbench::ReviewSubject {
                    members: vec![m.clone()],
                    ..item.subject.clone()
                },
                ..item.clone()
            };
            let request = QueueSignalRequest {
                url: m.url.clone(),
                head_sha: m.head_sha.clone(),
            };
            if matches_queue_filters(&alone, &others, now, login, None) && !out.contains(&request) {
                out.push(request);
            }
        }
    }
    out
}
