//! `ResponseNeeded`, `responseNeeded` and `needsResponse` from the donor's `lib/response-needed.ts`, filled from
//! Forgejo's review threads. the donor's live thread signals have no Forgejo source, so a reading is complete when the
//! threads were read at the PR's head.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::host_actors::{is_automation, same_login};
use crate::pr::review_threads::Thread;
use crate::queue::signals::{SignalReview, Threads};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseNeeded {
    pub changes_requested: bool,
    /// Unresolved conversations, outdated ones included.
    pub unresolved_threads: u32,
    /// Unresolved threads whose last visible human comment is from someone else.
    pub awaiting_reply: u32,
    /// False means absence of feedback has not yet been confirmed.
    pub complete: bool,
}

pub fn needs_response(r: Option<&ResponseNeeded>) -> bool {
    r.is_some_and(|r| r.changes_requested || r.awaiting_reply > 0)
}

/// Unresolved in Forgejo, with at least one comment.
fn unresolved(t: &Thread) -> bool {
    t.resolved_by.is_none() && !t.comments.is_empty()
}

/// The thread waits for the reader: unresolved, they are involved (they wrote the PR or the thread), and its last
/// comment by a person is someone else's.
fn awaits(t: &Thread, account: &str, author: &str) -> bool {
    if !unresolved(t) {
        return false;
    }
    let human: Vec<&str> = t
        .comments
        .iter()
        .map(|c| c.author.as_str())
        .filter(|a| !is_automation(Some(a)))
        .collect();
    let Some(last) = human.last() else {
        return false;
    };
    !same_login(Some(last), Some(account))
        && (same_login(Some(author), Some(account))
            || human.iter().any(|a| same_login(Some(a), Some(account))))
}

/// What sync keeps of a PR's threads: which are unresolved, and which wait for the reader.
pub fn thread_signals(threads: &[Thread], account: &str, author: &str) -> Threads {
    Threads {
        unresolved: threads
            .iter()
            .filter(|t| unresolved(t))
            .map(|t| t.id.clone())
            .collect(),
        awaiting: threads
            .iter()
            .filter(|t| awaits(t, account, author))
            .map(|t| t.id.clone())
            .collect(),
        complete: true,
    }
}

/// What the reader's own open PR asks of them. `threads` is sync's reading (`thread_signals`); `resolved` are the
/// threads the reader resolved in Anvil; `opinions` each reviewer's latest approval or request for changes.
pub fn response_needed(
    open: bool,
    author: &str,
    account: &str,
    threads: Option<&Threads>,
    resolved: &HashSet<String>,
    opinions: &[SignalReview],
) -> ResponseNeeded {
    if !open || !same_login(Some(author), Some(account)) {
        return ResponseNeeded {
            complete: true,
            ..Default::default()
        };
    }
    let open_ids = |ids: &[String]| ids.iter().filter(|id| !resolved.contains(*id)).count() as u32;
    ResponseNeeded {
        changes_requested: opinions
            .iter()
            .any(|o| o.state == "CHANGES_REQUESTED" && !same_login(Some(&o.author), Some(account))),
        unresolved_threads: threads.map_or(0, |t| open_ids(&t.unresolved)),
        awaiting_reply: threads.map_or(0, |t| open_ids(&t.awaiting)),
        complete: threads.is_some_and(|t| t.complete),
    }
}
