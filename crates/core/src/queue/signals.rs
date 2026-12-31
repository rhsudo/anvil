//! Ported from the donor's `lib/queue-signals.ts`: per-PR status the queue reads. GraphQL request options and the
//! Overview read priority are not ported (no GraphQL; G2b owns the Overview).

use serde::{Deserialize, Serialize};

use crate::workbench::iso_ms;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSignalRequest {
    pub url: String,
    pub head_sha: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalReview {
    pub url: String,
    pub author: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED` or `PENDING`.
    pub state: String,
    pub submitted_at: String,
    pub head_sha: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChecksState {
    Success,
    Failure,
    Pending,
    #[default]
    Neutral,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Checks {
    pub state: ChecksState,
    pub passed: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awaiting_approval: Option<u32>,
    pub total: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRef {
    pub id: String,
    pub at: String,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActivityKind {
    Comment,
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentActivity {
    pub kind: ActivityKind,
    pub id: String,
    pub at: String,
    pub author: String,
    pub automated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimized: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadActors {
    pub author: Option<String>,
    pub committer: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Activity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<ActivityRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ActivityRef>,
    /// The last ten conversation comments and submitted reviews, oldest first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent: Option<Vec<RecentActivity>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<HeadActors>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Threads {
    /// Ids of threads not resolved in Forgejo.
    pub unresolved: Vec<String>,
    pub complete: bool,
    /// Ids of unresolved threads waiting for the reader's reply (`response_needed::thread_signals`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting: Vec<String>,
}

/// Merge state in the donor's vocabulary. Forgejo only reports `mergeable`; the server maps it (docs/decisions.md).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Readiness {
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    pub is_draft: bool,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN`.
    pub mergeable: String,
    pub merge_state: String,
    pub review_decision: Option<String>,
    pub base_branch: String,
    pub base_sha: String,
    pub behind_by: Option<u32>,
    pub merge_queue: bool,
    pub queue_state: Option<String>,
    /// Why a Local PR's gates hold its merge, in their words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
}

impl Readiness {
    /// A Local PR's readiness as its gates decide it: `held` is why they hold the merge, `by_checks` when the checks
    /// alone do.
    pub fn gated(mut self, held: Option<String>, by_checks: bool) -> Self {
        if self.mergeable == "MERGEABLE" {
            self.merge_state = match (&held, by_checks) {
                (None, _) => "CLEAN",
                (Some(_), true) => "UNSTABLE",
                (Some(_), false) => "BLOCKED",
            }
            .into();
        }
        self.held = held;
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QueueSignals {
    pub url: String,
    pub head_sha: String,
    pub checked_at: i64,
    /// Conversation comments and inline review comments.
    pub comments: u32,
    /// `None` for older entries; `Some(None)` means Forgejo returned no submitted review.
    #[serde(skip_serializing_if = "Option::is_none", with = "double_option")]
    pub latest_review: Option<Option<SignalReview>>,
    /// Each reviewer's latest `APPROVED` or `CHANGES_REQUESTED` review that is not dismissed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opinions: Option<Vec<SignalReview>>,
    /// The reader's own latest submitted review.
    #[serde(skip_serializing_if = "Option::is_none", with = "double_option")]
    pub mine: Option<Option<SignalReview>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_committed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<Threads>,
    pub checks: Checks,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_association: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readiness: Option<Readiness>,
}

/// `null` and absent are different in the donor's cache entries; keep them apart.
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        v: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

impl QueueSignals {
    pub fn request(&self) -> QueueSignalRequest {
        QueueSignalRequest {
            url: self.url.clone(),
            head_sha: self.head_sha.clone(),
        }
    }
}

pub const QUEUE_SIGNALS_TTL: i64 = 2 * 60_000;
pub const ACTIVE_SIGNALS_TTL: i64 = 25_000;

pub fn queue_signal_key(url: &str, head_sha: &str) -> String {
    format!("{url}@{head_sha}")
}

fn newest_first(a: &SignalReview, b: &SignalReview) -> std::cmp::Ordering {
    b.submitted_at.cmp(&a.submitted_at)
}

/// Open requests for changes by reviewers other than `login`, newest first. `None` when the entry has no opinions.
pub fn change_requests(signals: &QueueSignals, login: &str) -> Option<Vec<SignalReview>> {
    signals.opinions.as_ref().map(|opinions| {
        let mut list: Vec<_> = opinions
            .iter()
            .filter(|r| r.state == "CHANGES_REQUESTED" && !r.author.eq_ignore_ascii_case(login))
            .cloned()
            .collect();
        list.sort_by(newest_first);
        list
    })
}

/// The review that best explains the PR's review state: the newest open request for changes, else the newest
/// approval, else the newest review of any kind. A later comment never hides an opinion.
pub fn deciding_review(signals: &QueueSignals) -> Option<SignalReview> {
    let mut opinions = signals.opinions.clone().unwrap_or_default();
    opinions.sort_by(newest_first);
    opinions
        .iter()
        .find(|r| r.state == "CHANGES_REQUESTED")
        .or_else(|| opinions.iter().find(|r| r.state == "APPROVED"))
        .cloned()
        .or_else(|| signals.latest_review.clone().flatten())
}

const SUBMITTED: [&str; 3] = ["APPROVED", "CHANGES_REQUESTED", "COMMENTED"];

/// The reader's latest submitted review (approval, request for changes or comment), with its commit: `mine`, else
/// the reader's newest of `opinions` and `latestReview`. Pending and dismissed reviews do not count.
pub fn viewer_review(signals: Option<&QueueSignals>, login: &str) -> Option<SignalReview> {
    let signals = signals?;
    let mut reviews: Vec<&SignalReview> = vec![];
    reviews.extend(signals.mine.iter().flatten());
    reviews.extend(signals.opinions.iter().flatten());
    reviews.extend(signals.latest_review.iter().flatten());
    reviews
        .into_iter()
        .filter_map(|r| {
            let at = iso_ms(&r.submitted_at)?;
            (SUBMITTED.contains(&r.state.as_str()) && r.author.eq_ignore_ascii_case(login))
                .then_some((at, r))
        })
        // Stable max by time keeps the first of equal times, like the donor's sort then `at(0)`.
        .fold(None::<(i64, &SignalReview)>, |best, (at, r)| match best {
            Some((b, _)) if b >= at => best,
            _ => Some((at, r)),
        })
        .map(|(_, r)| r.clone())
}

/// The PR list's comment count: saved signals first, then the metadata's conversation and inline counts.
pub fn pr_comment_total(
    comment_count: Option<u64>,
    review_comment_count: Option<u64>,
    signals: Option<&QueueSignals>,
) -> Option<u64> {
    if let Some(s) = signals {
        return Some(s.comments.into());
    }
    comment_count.map(|c| c + review_comment_count.unwrap_or(0))
}
