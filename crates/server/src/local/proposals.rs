//! Proposals waiting for the reader (goals/new-issue, goals/group-sessions): one per session, whatever its kind (an
//! issue, a goal's interview, facts or plan). Issues and goals share one board, so the page gets every waiting
//! proposal on the terminals stream.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::watch;

use crate::actors::AppError;
use crate::otp::{CallError, Ctx, GenServer, Handle, HandleCall, INFINITY, Reply, ReplyTo};
use crate::proto::anvil::v1::{Decision, Proposal, WatchProposalsResponse};
use crate::{casts, requests};

/// What a proposal asks the reader to decide, kept as its `kind` text on the wire and as its goal stage's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProposalKind {
    /// A New issue session's issue.
    Issue,
    /// A goal setup's interview, facts and plan.
    Interview,
    Facts,
    Plan,
    /// A group's plan, from the goal's work session (`propose_steps`).
    Draft,
    /// A corrected verify command for a group's next step (`correct_verify`).
    Verify,
}

impl ProposalKind {
    pub const ALL: [ProposalKind; 6] = [
        ProposalKind::Issue,
        ProposalKind::Interview,
        ProposalKind::Facts,
        ProposalKind::Plan,
        ProposalKind::Draft,
        ProposalKind::Verify,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProposalKind::Issue => "issue",
            ProposalKind::Interview => "interview",
            ProposalKind::Facts => "facts",
            ProposalKind::Plan => "plan",
            ProposalKind::Draft => "draft",
            ProposalKind::Verify => "verify",
        }
    }

    pub fn parse(s: &str) -> Option<ProposalKind> {
        ProposalKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// A proposal's kind, read from its wire text once.
    pub fn of(p: &Proposal) -> Option<ProposalKind> {
        ProposalKind::parse(&p.kind)
    }
}

/// How a waiting group plan (`p`, a draft) departs from its group in the goal plan, as `propose_draft` stored it.
pub(crate) fn departure(p: &Proposal) -> Option<anvil_core::local::plan::Departure> {
    let json: serde_json::Value = serde_json::from_str(&p.json).ok()?;
    anvil_core::local::plan::Departure::parse(json["departure"].as_str()?)
}

/// The proposals the reader alone decides: a goal's setup (its interview, facts and plan), and a
/// group plan that changes its facts. Everything else the point of contact may decide in the reader's place when it
/// answers everything (Settings › Agents): `tell_contact`, the contact's `decide` and the work queue's rule for
/// moving past a waiting goal all read this one line.
pub(crate) fn readers_alone(p: &Proposal) -> bool {
    use ProposalKind::*;
    use anvil_core::local::plan::Departure;
    match ProposalKind::of(p) {
        Some(Issue | Verify) => false,
        Some(Draft) => departure(p) == Some(Departure::Facts),
        Some(Interview | Facts | Plan) | None => true,
    }
}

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

/// The waiting proposals: a cheap handle to the `board` server. Each waiting agent's call is held (OTP's `noreply`)
/// until the reader answers; a board restart drops the held calls, so every agent hears `Cancelled`.
#[derive(Clone)]
pub struct Board {
    server: Handle<BoardServer>,
    /// Outlives the server's restarts, so the page's stream does too.
    list: Arc<watch::Sender<WatchProposalsResponse>>,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            server: Handle::new(),
            list: Arc::new(watch::channel(WatchProposalsResponse::default()).0),
        }
    }
}

/// The server is restarting (or gone): the call is refused, not lost.
fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The proposal board is unavailable: {e}"))
}

impl Board {
    pub fn child_spec(&self) -> crate::otp::ChildSpec {
        crate::otp::ChildSpec::worker("board", &self.server, self.list.clone())
    }

    pub fn watch(&self) -> watch::Receiver<WatchProposalsResponse> {
        self.list.subscribe()
    }

    /// Puts up `proposal` (its session's earlier one is cancelled) and waits for the answer.
    pub async fn put(&self, proposal: Proposal) -> Answer {
        self.server
            .send(board::Put(proposal))
            .await
            .unwrap_or(Answer::Cancelled)
    }

    /// The proposal waiting in `session`, if any.
    pub async fn get(&self, session: &str) -> Result<Option<Proposal>, AppError> {
        self.server
            .send(board::Get(session.to_owned()))
            .await
            .map_err(down)
    }

    /// The proposal waiting in `session`, for an answer given on `card`: refused when another card waits, one the
    /// decider may never have seen (a second tap, a request that arrives late).
    pub async fn answered(&self, session: &str, card: &str) -> Result<Option<Proposal>, AppError> {
        match self.get(session).await? {
            Some(p) if p.card != card => Err(AppError::Precondition(
                "The card has changed: this answer is not for the one that waits now, and decided nothing. Read that \
                 one, then answer it."
                    .into(),
            )),
            p => Ok(p),
        }
    }

    /// Answers `session`'s proposal `card`, if it still waits (not withdrawn or replaced meanwhile).
    pub async fn answer(
        &self,
        session: &str,
        card: &str,
        answer: Answer,
    ) -> Result<bool, AppError> {
        self.server
            .send(board::Give(session.to_owned(), card.to_owned(), answer))
            .await
            .map_err(down)
    }

    /// Withdraws `session`'s waiting proposal (the session ended, or the agent stopped waiting). Never fails the caller:
    /// a board that is down holds no proposals (a restart empties it, and its agents hear `Cancelled`), so a failure is
    /// only reported.
    pub async fn withdraw(&self, session: &str) {
        if let Err(e) = self.server.send(board::Withdraw(session.to_owned())).await {
            eprintln!("anvil: withdrawing a proposal failed: {e}");
        }
    }
}

pub mod board {
    use super::*;

    pub struct Put(pub Proposal);
    pub struct Get(pub String);
    pub struct Give(pub String, pub String, pub Answer);
    pub struct Withdraw(pub String);

    requests!(BoardServer, Call {
        Put => Answer, timeout = INFINITY;
        Get => Option<Proposal>;
        Give => bool;
        Withdraw => ();
    });
    casts!(BoardServer, Cast {});
}

pub struct BoardServer {
    pending: HashMap<String, (Proposal, ReplyTo<Answer>)>,
    list: Arc<watch::Sender<WatchProposalsResponse>>,
}

impl GenServer for BoardServer {
    type Args = Arc<watch::Sender<WatchProposalsResponse>>;
    type Call = board::Call;
    type Cast = board::Cast;
    type Info = ();

    async fn init(list: Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        let me = Self {
            pending: HashMap::new(),
            list,
        };
        // A restarted board holds nothing: what the last run showed is gone.
        me.publish();
        Ok(me)
    }
}

impl BoardServer {
    fn publish(&self) {
        let mut proposals: Vec<Proposal> = self.pending.values().map(|w| w.0.clone()).collect();
        proposals.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        self.list.send_if_modified(|old| {
            let changed = old.proposals != proposals;
            old.proposals = proposals;
            changed
        });
    }
}

impl HandleCall<board::Put> for BoardServer {
    async fn handle_call(
        &mut self,
        board::Put(mut p): board::Put,
        _: &Ctx<Self>,
    ) -> Reply<Self, board::Put> {
        p.at = anvil_core::workbench::ms_iso(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        );
        // A number counts one kind of one goal, or one issue: alone, it names no card.
        let of = if p.goal_id.is_empty() {
            &p.issue_id
        } else {
            &p.goal_id
        };
        p.card = format!("{}-{}-{of}", p.kind, p.n);
        Reply::hold(move |s: &mut BoardServer, from| {
            if let Some((_, old)) = s.pending.insert(p.session_id.clone(), (p, from)) {
                old.reply(Answer::Cancelled);
            }
            s.publish();
        })
    }
}

impl HandleCall<board::Get> for BoardServer {
    async fn handle_call(
        &mut self,
        board::Get(session): board::Get,
        _: &Ctx<Self>,
    ) -> Reply<Self, board::Get> {
        Reply::now(self.pending.get(&session).map(|w| w.0.clone()))
    }
}

impl HandleCall<board::Give> for BoardServer {
    async fn handle_call(
        &mut self,
        board::Give(session, card, answer): board::Give,
        _: &Ctx<Self>,
    ) -> Reply<Self, board::Give> {
        if self.pending.get(&session).is_none_or(|w| w.0.card != card) {
            return Reply::now(false);
        }
        if let Some((_, from)) = self.pending.remove(&session) {
            from.reply(answer);
        }
        self.publish();
        Reply::now(true)
    }
}

impl HandleCall<board::Withdraw> for BoardServer {
    async fn handle_call(
        &mut self,
        board::Withdraw(session): board::Withdraw,
        _: &Ctx<Self>,
    ) -> Reply<Self, board::Withdraw> {
        if let Some((_, from)) = self.pending.remove(&session) {
            from.reply(Answer::Cancelled);
            self.publish();
        }
        Reply::now(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(session: &str, goal: &str) -> Proposal {
        Proposal {
            session_id: session.into(),
            goal_id: goal.into(),
            kind: "facts".into(),
            n: 1,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn an_answer_reaches_the_waiting_proposal_of_its_card_only() {
        let board = Board::default();
        let _root = crate::otp::Root::start(crate::ROOT_FLAGS, vec![board.child_spec()])
            .await
            .unwrap();
        let first = tokio::spawn({
            let b = board.clone();
            async move { b.put(proposal("s", "a")).await }
        });
        let mut list = board.watch();
        list.wait_for(|l| l.proposals.len() == 1).await.unwrap();
        // A newer proposal replaces it, another goal's of the same kind and number: its agent hears Cancelled.
        let second = tokio::spawn({
            let b = board.clone();
            async move { b.put(proposal("s", "b")).await }
        });
        assert_eq!(first.await.unwrap(), Answer::Cancelled);
        let decided = Answer::Decided {
            decision: Decision::DECISION_APPROVE,
            feedback: String::new(),
            json: String::new(),
        };
        assert!(
            !board
                .answer("s", "facts-1-a", decided.clone())
                .await
                .unwrap(),
            "the first card is gone"
        );
        assert!(board.answered("s", "facts-1-a").await.is_err());
        let now = board.answered("s", "facts-1-b").await.unwrap();
        assert_eq!(now.map(|p| p.goal_id), Some("b".into()));
        assert!(
            board
                .answer("s", "facts-1-b", decided.clone())
                .await
                .unwrap()
        );
        assert_eq!(second.await.unwrap(), decided);
        assert!(board.watch().borrow().proposals.is_empty());
    }
}
