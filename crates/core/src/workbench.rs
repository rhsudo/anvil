//! Queue data model. Ported from the donor's `lib/workbench.ts` and the `PrMetadata` / `ReviewHistoryEntry` subset of
//! `lib/types.ts`. Stacks are not in the port: a subject has one member and no edges.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::queue::response_needed::ResponseNeeded;
use crate::queue::snooze::SnoozeBack;

/// Milliseconds since the epoch of an ISO-8601 timestamp, like `Date.parse`. `None` when it does not parse.
pub fn iso_ms(value: &str) -> Option<i64> {
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(value) {
        return Some(t.timestamp_millis());
    }
    // `Date.parse` also accepts a bare date, as UTC midnight.
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis())
}

/// An epoch-millisecond time as `Date.prototype.toISOString` writes it.
pub fn ms_iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Author,
    Assigned,
    ReviewRequested,
    #[default]
    Watched,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    #[default]
    Open,
    Closed,
}

/// One PR as the queue holds it: the donor's `ReviewMember extends PrMetadata`, flattened.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewMember {
    pub url: String,
    pub number: u64,
    /// `owner/name` of the base repository.
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_repo: Option<String>,
    pub role: Role,
    pub title: String,
    pub description: String,
    pub author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
    pub base_branch: String,
    pub head_branch: String,
    pub base_sha: String,
    pub head_sha: String,
    pub merged: bool,
    pub state: PrState,
    pub created_at: String,
    pub updated_at: String,
    pub labels: Vec<String>,
    pub mergeable: Option<bool>,
    pub is_draft: bool,
    pub requested_reviewers: Vec<String>,
    pub requested_teams: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_comment_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_file_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
}

impl ReviewMember {
    /// Whether the PR is a Local one: its url is `local:<main checkout>#<number>`.
    pub fn is_local(&self) -> bool {
        self.url.starts_with("local:")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubjectKind {
    #[default]
    Pr,
    Local,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewSubject {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub kind: SubjectKind,
    pub title: String,
    pub members: Vec<ReviewMember>,
    pub warnings: Vec<String>,
}

impl ReviewSubject {
    /// The subject of one PR, as the donor's `groupSubjects` builds it for a PR outside any stack.
    pub fn single(member: ReviewMember) -> Self {
        ReviewSubject {
            id: member.url.clone(),
            name: None,
            kind: SubjectKind::Pr,
            title: member.title.clone(),
            members: vec![member],
            warnings: vec![],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewSnapshot {
    pub subject: ReviewSubject,
    pub fingerprint: String,
    pub captured_at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewRunStatus {
    Generating,
    Completed,
    Failed,
}

/// A saved explanation (G7). Only the fields the queue reads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewHistoryEntry {
    pub id: String,
    pub pr_title: String,
    pub pr_url: String,
    pub author: String,
    pub status: Option<ReviewRunStatus>,
    pub saved_at: String,
    pub unread: Option<bool>,
    pub snapshot: Option<ReviewSnapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BriefingStatus {
    Queued,
    Generating,
    Ready,
    Failed,
    Paused,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PauseReason {
    Filter,
    Limit,
    Manual,
}

/// An AI briefing of one PR, as the queue filters read it (written in `anvil_server::briefings`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Briefing {
    pub key: String,
    pub status: BriefingStatus,
    #[serde(default)]
    pub pause_reason: Option<PauseReason>,
    #[serde(default)]
    pub pause_detail: Option<String>,
    #[serde(default)]
    pub manual: Option<bool>,
    pub updated_at: String,
    /// Written before the PR's latest commit, title or description.
    #[serde(default)]
    pub stale: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Attention {
    Updated,
    Requested,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Since {
    pub from: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QueueItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub responses: Option<BTreeMap<String, ResponseNeeded>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_urls: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starred_urls: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub back: Option<BTreeMap<String, SnoozeBack>>,
    pub subject: ReviewSubject,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub briefing: Option<Briefing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewHistoryEntry>,
    pub attention: Attention,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_review: Option<BTreeMap<String, Since>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_outdated: Option<bool>,
}

/// The member fields a saved review's fingerprint covers.
fn fingerprint_fields(m: &ReviewMember) -> serde_json::Value {
    serde_json::json!([
        m.url,
        m.base_repo,
        m.base_branch,
        m.base_sha,
        m.head_repo,
        m.head_branch,
        m.head_sha,
        m.title,
        m.description,
        m.state,
        m.merged
    ])
}

/// Stable content identity; timestamps and CI do not invalidate generated text.
pub fn fingerprint(subject: &ReviewSubject) -> String {
    let members: Vec<_> = subject.members.iter().map(fingerprint_fields).collect();
    serde_json::json!({ "members": members }).to_string()
}

pub fn snapshot(subject: &ReviewSubject, captured_at: &str) -> ReviewSnapshot {
    ReviewSnapshot {
        subject: subject.clone(),
        fingerprint: fingerprint(subject),
        captured_at: captured_at.to_string(),
    }
}

/// Looks up your latest host review of a PR.
pub type OwnReviewOf = dyn Fn(&ReviewMember) -> Option<OwnReview>;

/// Your latest review of one PR on Forgejo: when you submitted it and the commit it was on (`None` when unknown).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnReview {
    pub submitted_at: String,
    pub head_sha: Option<String>,
    /// When the PR's current head was committed, if known. Decides a review whose commit is unknown.
    pub head_committed_at: Option<String>,
}

/// The PRs of a subject that changed since your latest review of them, each with the commit that review was on.
/// Your latest review is the newer of the saved Anvil review (its snapshot) and your latest review on Forgejo
/// (`host`). A newer host review means the PR changed only when its head moved past the reviewed commit; otherwise
/// the saved review's fingerprint decides.
pub fn updated_since_review(
    subject: &ReviewSubject,
    review: Option<&ReviewSnapshot>,
    host: Option<&OwnReviewOf>,
) -> BTreeMap<String, Since> {
    let captured_at = review.and_then(|s| iso_ms(&s.captured_at));
    let before: BTreeMap<&str, &ReviewMember> = review
        .map(|s| {
            s.subject
                .members
                .iter()
                .map(|m| (m.url.as_str(), m))
                .collect()
        })
        .unwrap_or_default();
    let mut result = BTreeMap::new();
    let mut from_snapshot = vec![];
    let mut changed = false;
    for member in &subject.members {
        let mine = host.and_then(|f| f(member));
        let at = mine.as_ref().and_then(|m| iso_ms(&m.submitted_at));
        if let (Some(mine), Some(at)) = (&mine, at)
            && captured_at.is_none_or(|c| at > c)
        {
            let current = match &mine.head_sha {
                Some(sha) => *sha == member.head_sha,
                None => mine
                    .head_committed_at
                    .as_deref()
                    .and_then(iso_ms)
                    .is_some_and(|c| at >= c),
            };
            if !current {
                result.insert(
                    member.url.clone(),
                    Since {
                        from: mine.head_sha.clone(),
                    },
                );
            }
            continue;
        }
        let Some(_) = review else { continue };
        from_snapshot.push(member);
        match before.get(member.url.as_str()) {
            Some(old) if fingerprint_fields(old) == fingerprint_fields(member) => {}
            _ => changed = true,
        }
    }
    let Some(snapshot) = review else {
        return result;
    };
    if from_snapshot.is_empty() {
        return result;
    }
    let reshaped = snapshot
        .subject
        .members
        .iter()
        .map(|m| &m.url)
        .ne(subject.members.iter().map(|m| &m.url));
    // Only the saved review decides: exactly its fingerprint.
    let outdated = if from_snapshot.len() == subject.members.len() {
        snapshot.fingerprint != fingerprint(subject)
    } else {
        changed || reshaped
    };
    if outdated {
        for member in from_snapshot {
            result.insert(
                member.url.clone(),
                Since {
                    from: before.get(member.url.as_str()).map(|m| m.head_sha.clone()),
                },
            );
        }
    }
    result
}

/// `Updated` when a PR changed since your latest review, else `Requested` when your review is requested on an
/// open PR, else `Other`.
pub fn attention_for(subject: &ReviewSubject, updated: &BTreeMap<String, Since>) -> Attention {
    if !updated.is_empty() {
        return Attention::Updated;
    }
    if subject
        .members
        .iter()
        .any(|m| m.role == Role::ReviewRequested && !m.merged && m.state == PrState::Open)
    {
        return Attention::Requested;
    }
    Attention::Other
}
