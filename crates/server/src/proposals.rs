//! Proposals waiting for the reader (goals/new-issue, goals/group-sessions): one per session, whatever its kind (an
//! issue, a goal's interview, facts or plan). Issues and goals share one board, so the page gets every waiting
//! proposal on the terminals stream.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::{oneshot, watch};

use crate::proto::anvil::v1::{Decision, Proposal, WatchProposalsResponse};

/// What the agent learns from the reader.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Decided {
        decision: Decision,
        feedback: String,
        /// The reader's answers or edited facts, as JSON; empty for an issue or a plan.
        json: String,
    },
    /// The session ended, the agent gave up waiting, or a newer proposal replaced this one.
    Cancelled,
}

struct Waiting {
    proposal: Proposal,
    reply: oneshot::Sender<Answer>,
}

struct Inner {
    pending: Mutex<HashMap<String, Waiting>>,
    list: watch::Sender<WatchProposalsResponse>,
}

/// The waiting proposals: a cheap handle.
#[derive(Clone)]
pub struct Board(Arc<Inner>);

impl Default for Board {
    fn default() -> Self {
        Self(Arc::new(Inner {
            pending: Mutex::default(),
            list: watch::channel(WatchProposalsResponse::default()).0,
        }))
    }
}

impl Board {
    pub fn watch(&self) -> watch::Receiver<WatchProposalsResponse> {
        self.0.list.subscribe()
    }

    fn publish(&self) {
        let mut proposals: Vec<Proposal> = self
            .0
            .pending
            .lock()
            .unwrap()
            .values()
            .map(|w| w.proposal.clone())
            .collect();
        proposals.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        self.0.list.send_if_modified(|old| {
            let changed = old.proposals != proposals;
            old.proposals = proposals;
            changed
        });
    }

    /// Puts up `proposal` (its session's earlier one is cancelled) and returns where the answer arrives.
    pub fn put(&self, proposal: Proposal) -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        let old = self.0.pending.lock().unwrap().insert(
            proposal.session_id.clone(),
            Waiting {
                proposal,
                reply: tx,
            },
        );
        if let Some(old) = old {
            let _ = old.reply.send(Answer::Cancelled);
        }
        self.publish();
        rx
    }

    /// The proposal waiting in `session`, if any.
    pub fn get(&self, session: &str) -> Option<Proposal> {
        self.0
            .pending
            .lock()
            .unwrap()
            .get(session)
            .map(|w| w.proposal.clone())
    }

    /// Answers `session`'s proposal number `n`, if it still waits (not withdrawn or replaced meanwhile).
    pub fn answer(&self, session: &str, n: i32, answer: Answer) -> bool {
        let waiting = {
            let mut pending = self.0.pending.lock().unwrap();
            match pending.get(session) {
                Some(w) if w.proposal.n == n => pending.remove(session),
                _ => None,
            }
        };
        let Some(waiting) = waiting else {
            return false;
        };
        let _ = waiting.reply.send(answer);
        self.publish();
        true
    }

    /// Withdraws `session`'s waiting proposal (the session ended, or the agent stopped waiting).
    pub fn cancel(&self, session: &str) {
        let gone = self.0.pending.lock().unwrap().remove(session);
        if let Some(w) = gone {
            let _ = w.reply.send(Answer::Cancelled);
            self.publish();
        }
    }
}
