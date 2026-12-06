//! Ported from the donor's `lib/pr-read-state.ts` and the logic of `src/pr-read-store.ts`: which PRs changed since
//! you last opened them, and why.
//!
//! The store is pure here (`ReadStore`); the server loads and saves it per account. Each reason keeps a version
//! counter that changes bump, and a read counter that opening the PR advances; a reason is unread while its version
//! is ahead.
//!
//! Not ported: the donor's old-host URL check (any `…/pulls/N` URL is accepted), the old host's website committer (a
//! Forgejo web edit is committed by the user), and the donor's file storage and copy-on-write snapshots.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::host_actors::{is_automation, same_login};
use crate::queue::signals::{ActivityKind, ActivityRef, HeadActors, QueueSignals, RecentActivity};
use crate::workbench::{PrState, ReviewMember};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadReason {
    New,
    Commits,
    Comments,
    Reviews,
    State,
    Manual,
}

pub const READ_REASONS: [ReadReason; 6] = [
    ReadReason::New,
    ReadReason::Commits,
    ReadReason::Comments,
    ReadReason::Reviews,
    ReadReason::State,
    ReadReason::Manual,
];

/// One counter per reason, in `READ_REASONS` order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadVersions(pub [u64; 6]);

impl ReadVersions {
    fn get(&self, reason: ReadReason) -> u64 {
        self.0[reason as usize]
    }
    fn set(&mut self, reason: ReadReason, value: u64) {
        self.0[reason as usize] = value;
    }
}

/// What the UI holds for a PR: its versions when shown, handed back as the receipt when it is read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrReadState {
    pub url: String,
    pub head_sha: String,
    pub versions: ReadVersions,
    pub unread: Vec<ReadReason>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkPrReadRequest {
    pub account: String,
    pub read: bool,
    pub receipts: Vec<PrReadState>,
}

pub fn unread_description(reasons: &[ReadReason]) -> String {
    use ReadReason::*;
    if reasons.contains(&Manual) {
        return "Marked as unread".into();
    }
    if reasons.contains(&New) {
        return "New PR".into();
    }
    let labels: Vec<&str> = reasons
        .iter()
        .map(|r| match r {
            Commits => "new commits",
            Comments => "new comments",
            Reviews => "new reviews",
            State => "PR status changes",
            New => "new PR",
            Manual => "unread updates",
        })
        .collect();
    let text = match labels.as_slice() {
        [] => return "No unread updates".into(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let mut chars = text.chars();
    let first = chars
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    format!("{first}{} since your last visit", chars.as_str())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Basis {
    head_sha: String,
    /// `open:false:false` — state, merged, draft.
    state: String,
    comments: Option<u64>,
    inline_comments: Option<u64>,
    latest_comment: Option<String>,
    latest_review: Option<String>,
    /// The review decision once a signal reported readiness; `Some(None)` is "no decision".
    decision: Option<Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadCheck {
    sha: String,
    deferred: bool,
    was_read: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    basis: Basis,
    versions: ReadVersions,
    read: ReadVersions,
    since: i64,
    #[serde(default)]
    signals_at: Option<i64>,
    #[serde(default)]
    metadata_at: Option<String>,
    #[serde(default)]
    metadata_key: Option<String>,
    #[serde(default)]
    own_review_ids: Option<Vec<String>>,
    /// Newest conversation comment and review seen, for finding the events a signal adds.
    #[serde(default)]
    latest_comment_at: Option<String>,
    #[serde(default)]
    latest_review_at: Option<String>,
    /// A head change waiting for its commit's author. On your own PR the bump waits for it. On another PR it is
    /// undone when the new head turns out to be your push and the commits were read before it.
    #[serde(default)]
    head_check: Option<HeadCheck>,
}

/// One account's read progress. Saved whole by the server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadStore {
    pub initialized: bool,
    pub entries: BTreeMap<String, Entry>,
}

/// What of a PR's metadata counts as news: head, state, comment counts.
fn read_metadata(meta: &ReviewMember) -> Basis {
    let state = if meta.state == PrState::Open {
        "open"
    } else {
        "closed"
    };
    Basis {
        head_sha: meta.head_sha.clone(),
        state: format!("{state}:{}:{}", meta.merged, meta.is_draft),
        comments: meta.comment_count,
        inline_comments: meta.review_comment_count,
        ..Default::default()
    }
}

fn metadata_key(b: &Basis) -> String {
    serde_json::json!([b.head_sha, b.state, b.comments, b.inline_comments]).to_string()
}

fn valid_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url
            .rsplit_once("/pulls/")
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn bump(entry: &mut Entry, reason: ReadReason, own: bool) {
    let was_read = entry.read.get(reason) == entry.versions.get(reason);
    entry.versions.set(reason, entry.versions.get(reason) + 1);
    if own && was_read {
        entry.read.set(reason, entry.versions.get(reason));
    }
}

fn event_identity(e: &RecentActivity) -> String {
    match e.kind {
        ActivityKind::Review => format!("{}:{}", e.id, e.state.as_deref().unwrap_or("")),
        ActivityKind::Comment => e.id.clone(),
    }
}

/// Signals that carry only the newest comment and review.
fn legacy_events(activity: Option<&crate::queue::signals::Activity>) -> Vec<RecentActivity> {
    let as_event = |kind, r: &ActivityRef| RecentActivity {
        kind,
        id: r.id.clone(),
        at: r.at.clone(),
        author: r.author.clone(),
        automated: is_automation(Some(&r.author)),
        minimized: None,
        state: r.state.clone(),
    };
    let Some(a) = activity else { return Vec::new() };
    a.comment
        .iter()
        .map(|c| as_event(ActivityKind::Comment, c))
        .chain(a.review.iter().map(|r| as_event(ActivityKind::Review, r)))
        .collect()
}

fn parse_ms(at: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// The events after the last one seen, oldest first. A review whose state changed, such as a dismissal, counts
/// again. Without a known position, events after the newest seen time count. A first observation counts only events
/// after the PR was first tracked.
fn unseen<'a>(
    events: &[&'a RecentActivity],
    seen: Option<&str>,
    seen_at: Option<&str>,
    since: i64,
) -> Vec<&'a RecentActivity> {
    let Some(seen) = seen else {
        return events
            .iter()
            .copied()
            .filter(|e| parse_ms(&e.at).is_some_and(|t| t > since))
            .collect();
    };
    let found = events
        .iter()
        .rposition(|e| seen == event_identity(e) || seen.starts_with(&format!("{}:", e.id)));
    if let Some(i) = found {
        let from = if event_identity(events[i]) == seen {
            i + 1
        } else {
            i
        };
        return events[from..].to_vec();
    }
    if let Some(seen_at) = seen_at {
        return events
            .iter()
            .copied()
            .filter(|e| e.at.as_str() > seen_at)
            .collect();
    }
    // Saved before positions were kept: only the newest event can be judged.
    events
        .last()
        .copied()
        .filter(|e| event_identity(e) != seen)
        .into_iter()
        .collect()
}

fn is_own_event(e: &RecentActivity, entry: &Entry, account: &str) -> bool {
    same_login(Some(&e.author), Some(account))
        || (e.kind == ActivityKind::Review
            && entry
                .own_review_ids
                .as_ref()
                .is_some_and(|ids| ids.contains(&e.id)))
}

/// Your push: you wrote the head commit and committed it yourself.
fn is_own_commit(head: &HeadActors, account: &str) -> bool {
    same_login(head.author.as_deref(), Some(account))
        && (head.committer.is_none() || same_login(head.committer.as_deref(), Some(account)))
}

impl ReadStore {
    fn observe_metadata(&mut self, meta: &ReviewMember, account: &str, own: bool, now: i64) {
        let next = read_metadata(meta);
        let key = metadata_key(&next);
        let own_pr = same_login(Some(&meta.author), Some(account));
        let initialized = self.initialized;
        let Some(entry) = self.entries.get_mut(&meta.url) else {
            let mut entry = Entry {
                basis: next,
                versions: ReadVersions::default(),
                read: ReadVersions::default(),
                since: now,
                signals_at: None,
                metadata_at: Some(meta.updated_at.clone()),
                metadata_key: Some(key),
                own_review_ids: None,
                latest_comment_at: None,
                latest_review_at: None,
                head_check: None,
            };
            // A PR you opened yourself, from a terminal or on Forgejo, is not news to you.
            if initialized && !own && !own_pr {
                bump(&mut entry, ReadReason::New, false);
            }
            self.entries.insert(meta.url.clone(), entry);
            return;
        };
        // A late response must not roll observed state backwards.
        if entry
            .metadata_at
            .as_deref()
            .is_some_and(|at| meta.updated_at.as_str() < at)
        {
            return;
        }
        if entry.metadata_key.as_deref() == Some(&key) {
            return;
        }
        entry.metadata_key = Some(key);
        if next.head_sha != entry.basis.head_sha {
            let was_read =
                entry.read.get(ReadReason::Commits) == entry.versions.get(ReadReason::Commits);
            if own {
                bump(entry, ReadReason::Commits, true);
                entry.head_check = None;
            } else {
                // On your own PR this is usually your push: wait for the head commit's author before calling it new.
                if !own_pr {
                    bump(entry, ReadReason::Commits, false);
                }
                entry.head_check = Some(HeadCheck {
                    sha: next.head_sha.clone(),
                    deferred: own_pr,
                    was_read,
                });
            }
        }
        if next.state != entry.basis.state {
            bump(entry, ReadReason::State, own);
        }
        // Comment counts name no author, so comments become unread from signals, which do.
        entry.basis.comments = next.comments.or(entry.basis.comments);
        entry.basis.inline_comments = next.inline_comments.or(entry.basis.inline_comments);
        entry.basis.head_sha = next.head_sha;
        entry.basis.state = next.state;
        entry.metadata_at = Some(meta.updated_at.clone());
    }

    /// Records the PRs' metadata. With `finish_baseline`, the PRs seen so far become the quiet baseline: only later
    /// discoveries are "New PR". `own` is an action of the account's (its own push). Returns whether anything changed.
    pub fn observe(
        &mut self,
        account: &str,
        members: &[ReviewMember],
        finish_baseline: bool,
        own: bool,
        now: i64,
    ) -> bool {
        let before = self.clone();
        for member in members.iter().filter(|m| valid_url(&m.url)) {
            self.observe_metadata(member, account, own, now);
        }
        if finish_baseline {
            self.initialized = true;
        }
        *self != before
    }

    /// Records the PRs' signals: comments, reviews and head commits by author, and state changes. Returns whether
    /// anything changed.
    pub fn signals(&mut self, account: &str, values: &[QueueSignals]) -> bool {
        let mut changed = false;
        for signal in values {
            let Some(entry) = self.entries.get_mut(&signal.url) else {
                continue;
            };
            if signal.head_sha != entry.basis.head_sha
                || signal.checked_at <= entry.signals_at.unwrap_or(0)
            {
                continue;
            }
            let before = entry.clone();
            entry.signals_at = Some(signal.checked_at);
            entry.basis.comments = Some(signal.comments as u64);
            let activity = signal.activity.as_ref();
            if let (Some(head), Some(check)) = (
                activity.and_then(|a| a.head.as_ref()),
                entry.head_check.clone(),
            ) && check.sha == signal.head_sha
            {
                let mine = is_own_commit(head, account);
                if check.deferred && !mine {
                    bump(entry, ReadReason::Commits, false);
                }
                if !check.deferred && mine && check.was_read {
                    entry
                        .read
                        .set(ReadReason::Commits, entry.versions.get(ReadReason::Commits));
                }
                entry.head_check = None;
            }
            // Your own comments and reviews, from any client, and bot or hidden comments are never news.
            let recent = activity
                .and_then(|a| a.recent.clone())
                .unwrap_or_else(|| legacy_events(activity));
            for kind in [ActivityKind::Comment, ActivityKind::Review] {
                let events: Vec<&RecentActivity> =
                    recent.iter().filter(|e| e.kind == kind).collect();
                let Some(newest) = events.last() else {
                    continue;
                };
                let comment = kind == ActivityKind::Comment;
                let (seen, seen_at) = if comment {
                    (
                        entry.basis.latest_comment.clone(),
                        entry.latest_comment_at.clone(),
                    )
                } else {
                    (
                        entry.basis.latest_review.clone(),
                        entry.latest_review_at.clone(),
                    )
                };
                let added = unseen(&events, seen.as_deref(), seen_at.as_deref(), entry.since);
                for event in &added {
                    if is_own_event(event, entry, account)
                        || event.automated
                        || event.minimized == Some(true)
                    {
                        continue;
                    }
                    // A comment-only review is how inline comments and replies are submitted.
                    let reason = if comment || event.state.as_deref() == Some("COMMENTED") {
                        ReadReason::Comments
                    } else {
                        ReadReason::Reviews
                    };
                    bump(entry, reason, false);
                }
                if !comment && let Some(ids) = entry.own_review_ids.as_mut() {
                    ids.retain(|id| !added.iter().any(|e| &e.id == id));
                }
                let (identity, at) = (Some(event_identity(newest)), Some(newest.at.clone()));
                if comment {
                    (entry.basis.latest_comment, entry.latest_comment_at) = (identity, at);
                } else {
                    (entry.basis.latest_review, entry.latest_review_at) = (identity, at);
                }
            }
            if let Some(ready) = &signal.readiness {
                let metadata_ms = entry.metadata_at.as_deref().and_then(parse_ms);
                if metadata_ms.is_some_and(|ms| signal.checked_at >= ms) {
                    let open = if ready.state == "OPEN" {
                        "open"
                    } else {
                        "closed"
                    };
                    let state = format!("{open}:{}:{}", ready.state == "MERGED", ready.is_draft);
                    if state != entry.basis.state {
                        bump(entry, ReadReason::State, false);
                        entry.basis.state = state;
                    }
                }
            }
            // Latest review identity catches repeated approvals and comment-only reviews.
            let decision = signal.readiness.as_ref().map(|r| r.review_decision.clone());
            let has_review = activity.is_some_and(|a| a.review.is_some());
            if !has_review
                && entry.basis.decision.is_some()
                && decision.is_some()
                && decision != entry.basis.decision
            {
                bump(entry, ReadReason::Reviews, false);
            }
            if decision.is_some() {
                entry.basis.decision = decision;
            }
            changed |= *entry != before;
        }
        changed
    }

    /// A review posted through Anvil. Its author is the account, which already makes it your own; the saved id also
    /// covers a login the host reports differently.
    pub fn own_review(&mut self, url: &str, review_url: &str) -> bool {
        let Some(entry) = self.entries.get_mut(url) else {
            return false;
        };
        let ids = entry.own_review_ids.get_or_insert_with(Vec::new);
        ids.push(review_url.to_string());
        let excess = ids.len().saturating_sub(100);
        ids.drain(..excess);
        true
    }

    pub fn snapshot(&self) -> BTreeMap<String, PrReadState> {
        self.entries
            .iter()
            .map(|(url, entry)| {
                let unread = READ_REASONS
                    .into_iter()
                    .filter(|&r| entry.versions.get(r) > entry.read.get(r))
                    .collect();
                let state = PrReadState {
                    url: url.clone(),
                    head_sha: entry.basis.head_sha.clone(),
                    versions: entry.versions,
                    unread,
                };
                (url.clone(), state)
            })
            .collect()
    }

    /// Marks PRs read up to the versions their receipts saw, or unread. A read for an older head leaves new commits
    /// unread. Returns whether anything changed.
    pub fn mark(&mut self, account: &str, request: &MarkPrReadRequest) -> Result<bool, String> {
        if !request.account.eq_ignore_ascii_case(account)
            || request.receipts.len() > 10_000
            || !request.receipts.iter().all(|r| valid_url(&r.url))
        {
            return Err("Choose valid PRs to mark as read.".into());
        }
        let before = self.clone();
        for receipt in &request.receipts {
            let Some(entry) = self.entries.get_mut(&receipt.url) else {
                continue;
            };
            if !request.read {
                bump(entry, ReadReason::Manual, false);
                continue;
            }
            for reason in READ_REASONS {
                let stale_head = receipt.head_sha != entry.basis.head_sha;
                if stale_head && matches!(reason, ReadReason::Commits | ReadReason::New) {
                    continue;
                }
                let seen = receipt.versions.get(reason).min(entry.versions.get(reason));
                entry.read.set(reason, entry.read.get(reason).max(seen));
            }
        }
        Ok(*self != before)
    }
}
