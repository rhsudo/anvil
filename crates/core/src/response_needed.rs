//! The `ResponseNeeded` shape and `needsResponse` from the donor's `lib/response-needed.ts`. Review threads, which
//! fill it, arrive in G10; until then no queue item carries one.

use serde::{Deserialize, Serialize};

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
