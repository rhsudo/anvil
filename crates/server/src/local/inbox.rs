//! The inbox (goals/sessions-message-each-other-through-anvi): threads per repository where the reader and Anvil's
//! agent sessions write, tagging running sessions. Information only: a message changes nothing but the inbox. Every
//! change is one ledger event (subject `thread`) in the transaction that makes it.
//!
//! The agent-to-agent cap: after [`CAP`] agent messages in a thread since the reader last wrote, the next agent
//! message is held (shown, its tags not given to anyone) until the reader releases it.

use std::collections::HashMap;
use std::sync::Arc;

use anvil_core::local::terminal::{TypeOutcome, uuid_v4};
use anvil_core::workbench::ms_iso;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Sqlite, SqlitePool, Transaction};
use tokio::sync::watch;

use crate::actors::AppError;
use crate::local::ledger::{self, Actor, Change, Ledger, Subject};
use crate::local::notify::{FLUSH_EVERY, IDLE};
use crate::local::terminals::{Purpose, SessionState, Terminals, session_name};
use crate::otp::{CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1::{
    InboxChoice, InboxCi, InboxFailure, InboxMessage, InboxQuestion, InboxStep, InboxTag,
    InboxThread, WatchInboxResponse,
};
use crate::{casts, requests};

/// Agent messages in a thread since the reader last wrote before the next one waits for the reader.
pub const CAP: i64 = 3;
/// `inbox_messages.held`: past the cap, waiting for the reader's OK.
const HELD: i64 = 1;
/// `inbox_messages.held`: was held, and the reader let it through (Release, or by writing in the thread).
const RELEASED: i64 = 2;

/// A question with choices an agent asks the reader.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Question {
    pub id: String,
    pub prompt: String,
    pub options: Vec<Choice>,
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

/// A message to write: by the reader, a session (`Actor::Session`) or Anvil (`Actor::System`), in a thread or as a new
/// one (Anvil's: `Inbox::notice`).
pub struct Message {
    pub actor: Actor,
    pub body: String,
    /// Session ids.
    pub tags: Vec<String>,
    pub questions: Vec<Question>,
    /// It asks the reader nothing (a report, a pick): it never makes its thread wait, is never held and is never the
    /// reader's OK. Never with questions.
    pub info: bool,
}

/// Who wrote a message: `inbox_messages.author`, and the page's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Author {
    Reader,
    Session,
    /// Anvil itself: a notice.
    Anvil,
}

impl Author {
    pub fn as_str(self) -> &'static str {
        match self {
            Author::Reader => "reader",
            Author::Session => "session",
            Author::Anvil => "anvil",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Author::Reader, Author::Session, Author::Anvil]
            .into_iter()
            .find(|a| a.as_str() == s)
    }
}

/// What settles a notice Anvil posts: its thread closes then, unless the reader wrote in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settles {
    /// The goal is done or ended.
    Goal(String),
    /// The goal's pull request of this number merges. Or the goal is done or ended.
    Merge(String, i64),
    /// The goal's work goes on: a session of it records something, or a group or review starts. Or it is done or ended.
    Work(String),
    /// The issue or lane (its id) is queued again, starts, or changes state.
    Item(String),
    /// The pool's agent, by its place from 0, runs an issue again.
    Agent(i64),
    /// The CI target (`<owner/name>:<branch>`) is green.
    Branch(String),
    /// A verify or run_tests reaches the repository's container.
    Tests,
    /// The repository's local checks reach Docker.
    Checks,
    /// No line waits on the unsent text in the session's prompt (its id).
    Prompt(String),
    /// Anvil can't tell: only the reader closes it.
    Reader,
}

impl Settles {
    /// `inbox_threads.settles`, `settles_on` and `goal_id`.
    fn columns(&self) -> (&'static str, String, String) {
        let none = String::new;
        match self {
            Settles::Goal(goal) => ("goal", none(), goal.clone()),
            Settles::Merge(goal, pr) => ("merge", pr.to_string(), goal.clone()),
            Settles::Work(goal) => ("work", none(), goal.clone()),
            Settles::Item(id) => ("item", id.clone(), none()),
            Settles::Agent(i) => ("agent", i.to_string(), none()),
            Settles::Branch(id) => ("branch", id.clone(), none()),
            Settles::Tests => ("tests", none(), none()),
            Settles::Checks => ("checks", none(), none()),
            Settles::Prompt(id) => ("prompt", id.clone(), none()),
            Settles::Reader => ("reader", none(), none()),
        }
    }

    fn parse(settles: &str, on: String, goal: String) -> Option<Self> {
        Some(match settles {
            "goal" => Settles::Goal(goal),
            "merge" => Settles::Merge(goal, on.parse().ok()?),
            "work" => Settles::Work(goal),
            "item" => Settles::Item(on),
            "agent" => Settles::Agent(on.parse().ok()?),
            "branch" => Settles::Branch(on),
            "tests" => Settles::Tests,
            "checks" => Settles::Checks,
            "prompt" => Settles::Prompt(on),
            "reader" => Settles::Reader,
            _ => return None,
        })
    }

    /// The ledger events that settle it (a condition on `events`, and what it binds); `None` when no event does.
    fn events(&self) -> Option<(&'static str, String)> {
        match self {
            Settles::Merge(goal, pr) => Some((
                "subject = 'goal' AND action = 'group' AND json_extract(to_json, '$.by') = 'merge' \
                 AND subject_id || '#' || json_extract(to_json, '$.pr') = ?",
                format!("{goal}#{pr}"),
            )),
            Settles::Work(goal) => Some((
                "subject = 'goal' AND subject_id = ? AND (actor = 'session' OR action IN ('group', 'review_start'))",
                goal.clone(),
            )),
            Settles::Item(id) => Some((
                "subject IN ('issue', 'lane') AND subject_id = ? AND action IN ('queued', 'state', 'work_started')",
                id.clone(),
            )),
            // The event counts agents from 1.
            Settles::Agent(i) => Some((
                "action = 'work_started' AND json_extract(to_json, '$.agent') = CAST(? AS INTEGER)",
                (i + 1).to_string(),
            )),
            Settles::Branch(id) => Some((
                "subject = 'ci' AND subject_id = ? AND ((action = 'base_ci' AND json_extract(to_json, '$.state') = 'passed') \
                 OR (action = 'ci_card' AND json_extract(to_json, '$.result') = 'passed'))",
                id.clone(),
            )),
            // The goal's end (`close_goal_threads`), a `Settled` message, or the reader.
            Settles::Goal(_)
            | Settles::Tests
            | Settles::Checks
            | Settles::Prompt(_)
            | Settles::Reader => None,
        }
    }
}

/// An open notice's thread the reader never wrote in: one they did is a conversation, and only they close it.
const UNANSWERED: &str = "closed_ms IS NULL AND NOT EXISTS \
     (SELECT 1 FROM inbox_messages m WHERE m.thread_id = inbox_threads.id AND m.author = 'reader')";

/// Where a message went.
#[derive(Debug)]
pub struct Sent {
    pub thread_id: String,
    pub message_id: String,
    /// Past the cap: it waits for the reader's OK.
    pub held: bool,
    /// Held messages the reader's message let through.
    pub released: Vec<String>,
    /// A session wrote, a point of contact is set (Settings), and its repository session isn't running: the reader
    /// answers instead.
    pub contact_missing: bool,
}

/// The inbox: a cheap handle to the `inbox` server.
#[derive(Clone)]
pub struct Inbox {
    server: Handle<InboxServer>,
    /// Outlives the server's restarts, so the page's stream does too.
    list: Arc<watch::Sender<WatchInboxResponse>>,
    /// Handed to the server at each start, for a CI card's rerun; one never started (`default`) resolves no forge.
    forges: Handle<crate::forge::Forges>,
}

impl Default for Inbox {
    fn default() -> Self {
        Self {
            server: Handle::new(),
            list: Arc::new(watch::channel(WatchInboxResponse::default()).0),
            forges: Handle::new(),
        }
    }
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The inbox is unavailable: {e}"))
}

impl Inbox {
    pub fn child_spec(&self, pool: SqlitePool, ledger: Ledger, terminals: Terminals) -> ChildSpec {
        ChildSpec::worker(
            "inbox",
            &self.server,
            (
                pool,
                ledger,
                terminals,
                self.list.clone(),
                self.forges.clone(),
            ),
        )
    }

    /// The forges its server reruns CI jobs through.
    pub fn with_forges(mut self, forges: Handle<crate::forge::Forges>) -> Self {
        self.forges = forges;
        self
    }

    /// Every thread, again after each change.
    pub fn watch(&self) -> watch::Receiver<WatchInboxResponse> {
        self.list.subscribe()
    }

    /// Starts a thread in the repository holding `folder`, by the reader or a session: a session's is about the goal it
    /// works on, and closes when that goal is done or ended.
    pub async fn start_thread(
        &self,
        folder: &str,
        subject: &str,
        message: Message,
    ) -> Result<Sent, AppError> {
        if matches!(message.actor, Actor::System(_)) {
            return Err(AppError::Invalid(
                "Anvil posts a notice, which names what settles it.".into(),
            ));
        }
        let repo = crate::local::main_checkout(folder).await?;
        let m = msg::Start(repo, None, subject.trim().to_owned(), message);
        self.server.send(m).await.map_err(down)?
    }

    /// Posts a notice from Anvil in the repository holding `folder`: a thread that closes once `settles` comes true.
    /// One that `asks` waits for the reader until then; the others only report.
    pub async fn notice(
        &self,
        folder: &str,
        settles: Settles,
        asks: bool,
        subject: &str,
        mut body: String,
        tags: Vec<String>,
    ) -> Result<Sent, AppError> {
        if asks && settles == Settles::Reader {
            body += "\n\nAnvil can't tell when this is settled: only you close this thread.";
        }
        let repo = crate::local::main_checkout(folder).await?;
        let message = Message {
            actor: Actor::System("anvil"),
            body,
            tags,
            questions: vec![],
            info: !asks,
        };
        let m = msg::Start(repo, Some(settles), subject.trim().to_owned(), message);
        self.server.send(m).await.map_err(down)?
    }

    /// `settles` came true in the repository holding `folder`, and no ledger event says so (`Tests`, `Checks`, `Prompt`): its
    /// open notices close.
    pub async fn settled(&self, folder: &str, settles: Settles) -> Result<(), AppError> {
        let repo = crate::local::main_checkout(folder).await?;
        self.server
            .send(msg::Settled(repo, settles))
            .await
            .map_err(down)?
    }

    /// Writes `body` as an info note in the repository's open Orchestration thread, or starts it when there is none.
    /// A failure is logged, never returned: what the note reports is already recorded.
    pub async fn orchestration_note(&self, folder: &str, body: String) {
        const SUBJECT: &str = "Orchestration";
        let message = Message {
            actor: Actor::System("anvil"),
            body,
            tags: vec![],
            questions: vec![],
            info: true,
        };
        let repo = match crate::local::main_checkout(folder).await {
            Ok(repo) => repo,
            Err(e) => {
                eprintln!("anvil: posting to the Orchestration thread failed: {e:?}");
                return;
            }
        };
        let thread = {
            let rx = self.watch();
            let list = rx.borrow();
            list.threads
                .iter()
                .find(|t| {
                    t.subject == SUBJECT
                        && !t.closed
                        && crate::local::terminals::same_folder(&t.repo, &repo)
                })
                .map(|t| t.id.clone())
        };
        let sent = match thread {
            Some(id) => self.send(&id, message).await,
            None => {
                self.notice(&repo, Settles::Reader, false, SUBJECT, message.body, vec![])
                    .await
            }
        };
        if let Err(e) = sent {
            eprintln!("anvil: posting to the Orchestration thread failed: {e:?}");
        }
    }

    /// Writes in a thread.
    pub async fn send(&self, thread_id: &str, message: Message) -> Result<Sent, AppError> {
        let m = msg::Send(thread_id.to_owned(), message);
        self.server.send(m).await.map_err(down)?
    }

    /// The reader answers a message's questions: `(question id, option ids)`.
    pub async fn answer(
        &self,
        message_id: &str,
        answers: Vec<(String, Vec<String>)>,
    ) -> Result<Sent, AppError> {
        let m = msg::Answer(message_id.to_owned(), answers);
        self.server.send(m).await.map_err(down)?
    }

    /// Hands a session what was given to it and not yet delivered, as one text (empty when nothing waits), and marks
    /// it delivered: Claude Code's hooks and pi's extension give it to the agent (`anvil hook inbox`, `anvil-inbox.ts`).
    pub async fn take(&self, session: &str) -> Result<String, AppError> {
        self.server
            .send(msg::Take(session.to_owned()))
            .await
            .map_err(down)?
    }

    /// Whether a session has an undelivered, non-held tag created at or after `since_ms`, without taking or marking
    /// it delivered.
    pub async fn pending_tags(&self, session: &str, since_ms: i64) -> Result<bool, AppError> {
        self.server
            .send(msg::PendingTags(session.to_owned(), since_ms))
            .await
            .map_err(down)?
    }

    /// The reader lets a held message through.
    pub async fn release(&self, message_id: &str) -> Result<(), AppError> {
        let m = msg::Release(message_id.to_owned());
        self.server.send(m).await.map_err(down)?
    }

    /// The reader closes a thread (already closed: nothing changes).
    pub async fn close(&self, thread_id: &str) -> Result<(), AppError> {
        let m = msg::Close(thread_id.to_owned());
        self.server.send(m).await.map_err(down)?
    }

    /// Every finished CI run recorded since `since_ms`, newest first: what the Overview's briefing reports.
    pub async fn ci_since(&self, since_ms: i64) -> Result<Vec<CiRun>, AppError> {
        self.server
            .send(msg::CiSince(since_ms))
            .await
            .map_err(down)?
    }

    /// Rerun on a red CI card of known flakes alone: how it ran again.
    pub async fn rerun_ci(&self, id: &str) -> Result<String, AppError> {
        let m = msg::RerunCi(id.to_owned());
        self.server.send(m).await.map_err(down)?
    }
}

pub mod msg {
    use super::*;

    pub struct Start(pub String, pub Option<Settles>, pub String, pub Message);
    pub struct Settled(pub String, pub Settles);
    pub struct Send(pub String, pub Message);
    pub struct Answer(pub String, pub Vec<(String, Vec<String>)>);
    pub struct Release(pub String);
    pub struct Take(pub String);
    pub struct PendingTags(pub String, pub i64);
    pub struct RerunCi(pub String);
    pub struct Close(pub String);
    pub struct CiSince(pub i64);

    requests!(InboxServer, Call {
        CiSince => Result<Vec<CiRun>, AppError>;
        Close => Result<(), AppError>;
        Start => Result<Sent, AppError>;
        Settled => Result<(), AppError>;
        Send => Result<Sent, AppError>;
        Answer => Result<Sent, AppError>;
        Release => Result<(), AppError>;
        // It marks what it returns delivered: a caller that gave up would lose the messages.
        Take => Result<String, AppError>, timeout = INFINITY;
        PendingTags => Result<bool, AppError>;
        RerunCi => Result<String, AppError>;
    });
    casts!(InboxServer, Cast {});
}

pub struct InboxServer {
    pool: SqlitePool,
    /// For a CI card's rerun.
    forges: Handle<crate::forge::Forges>,
    ledger: Ledger,
    terminals: Terminals,
    list: Arc<watch::Sender<WatchInboxResponse>>,
    /// Tags to wake their session for once it is idle at its prompt: session → (message, thread subject). In memory:
    /// after a restart no one is woken, so a tag wakes its session at most once.
    waking: HashMap<String, Vec<(String, String)>>,
    /// The manual steps waiting for the reader, as last published: a ledger change republishes only when they differ.
    steps: Vec<InboxStep>,
    /// The red CI cards, as last published (the same).
    ci: Vec<InboxCi>,
    /// The closed threads, as last published (`closed_threads`).
    closed: String,
}

/// The inbox's own timer: look again for idle tagged sessions; and the ledger moved on (its watch handed back, to
/// wait again).
pub enum Info {
    Wake,
    Ledger(Option<watch::Receiver<u64>>),
}

/// Waits for the ledger's next commit, then tells the inbox (a monitor: it dies with this run of the server).
fn watch_ledger(mut rx: watch::Receiver<u64>, me: &Ctx<InboxServer>) {
    me.monitor(
        tokio::spawn(async move { rx.changed().await.ok().map(|()| rx) }),
        |got| Info::Ledger(got.ok().flatten()),
    );
}

/// goal, goal title, repo, group n, group title, step, text, asked ms, ask, the group's session.
type StepRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    i64,
    String,
    Option<String>,
);

/// The manual steps group sessions asked the reader to tick, in running groups, oldest first.
async fn asked_steps(pool: &SqlitePool) -> Result<Vec<InboxStep>, AppError> {
    let rows: Vec<StepRow> = sqlx::query_as(
        "SELECT s.goal_id, g.title, g.cwd, gg.n, gg.title, s.id, s.text, s.asked_ms, s.ask, gg.session_id \
         FROM goal_steps s \
         JOIN goal_groups gg ON gg.goal_id = s.goal_id AND gg.n = s.group_n AND gg.state = 'running' \
         JOIN goals g ON g.id = s.goal_id WHERE s.asked_ms IS NOT NULL AND s.done_ms IS NULL AND s.replaced_ms IS NULL \
         ORDER BY s.asked_ms",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(goal_id, goal_title, repo, n, group_title, step_id, text, at, ask, session)| {
                InboxStep {
                    ask_html: anvil_core::markdown::render(&ask, &Default::default(), 3),
                    ask,
                    session_id: session.unwrap_or_default(),
                    goal_id,
                    goal_title,
                    repo,
                    group_n: i32::try_from(n).unwrap_or_default(),
                    group_title,
                    step_id,
                    text,
                    at: ms_iso(at),
                    ..Default::default()
                }
            },
        )
        .collect())
}

/// A finished CI run, as its card recorded it.
#[derive(Clone, Debug, PartialEq)]
pub struct CiRun {
    pub at_ms: i64,
    /// The repository's main checkout.
    pub repo: String,
    /// What ran: `#12` for a PR, or the default branch.
    pub target: String,
    pub url: String,
    pub passed: bool,
}

/// The CI runs recorded since `since_ms`, newest first; a result other than passed or failed is left out.
async fn ci_since(pool: &SqlitePool, since_ms: i64) -> Result<Vec<CiRun>, AppError> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT at_ms, to_json FROM events WHERE subject = 'ci' AND action = 'ci_card' AND at_ms >= ? \
         ORDER BY at_ms DESC, id DESC",
    )
    .bind(since_ms)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(at_ms, j)| {
            let j: Value = serde_json::from_str(&j).ok()?;
            let passed = match j["result"].as_str()? {
                "passed" => true,
                "failed" => false,
                _ => return None,
            };
            let text = |k: &str| j[k].as_str().unwrap_or_default().to_owned();
            Some(CiRun {
                at_ms,
                repo: text("repo"),
                target: text("target"),
                url: text("url"),
                passed,
            })
        })
        .collect())
}

/// Each CI target's last run while it is red (`local::notify::cards`), newest first. A PR's card shows only while a
/// live goal has that PR: once it merges or closes the card goes at once, not at the watcher's next pass (which also
/// can't run signed out).
async fn ci_cards(pool: &SqlitePool) -> Result<Vec<InboxCi>, AppError> {
    let live_prs: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT gg.pr_url FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.pr_url IS NOT NULL AND gg.state IN ('running', 'closed') \
         AND g.progress NOT IN ('done', 'ended', 'setup', 'setup_failed')",
    )
    .fetch_all(pool)
    .await?;
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT subject_id, to_json, at_ms FROM events e WHERE subject = 'ci' AND action = 'ci_card' \
         AND id = (SELECT MAX(id) FROM events WHERE subject = 'ci' AND action = 'ci_card' AND subject_id = e.subject_id) \
         ORDER BY id DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, j, at)| {
            let j: Value = serde_json::from_str(&j).ok()?;
            (j["result"] == "failed").then_some(())?;
            let pr_gone = j["target"].as_str().is_some_and(|t| t.starts_with('#'))
                && !live_prs
                    .iter()
                    .any(|u| j["url"].as_str() == Some(u.as_str()));
            (!pr_gone).then_some(())?;
            let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
            Some(InboxCi {
                id,
                repo: text(&j, "repo"),
                target: text(&j, "target"),
                url: text(&j, "url"),
                sha: text(&j, "sha"),
                at: ms_iso(at),
                rerun: j["rerun"].as_bool().unwrap_or_default(),
                failures: j["failures"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| InboxFailure {
                        check: text(f, "check"),
                        test: text(f, "test"),
                        location: text(f, "location"),
                        error: text(f, "error"),
                        job_id: f["job_id"].as_i64().unwrap_or_default(),
                        mark: text(f, "mark"),
                        issue_id: text(f, "issue_id"),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })
        })
        .collect())
}

impl GenServer for InboxServer {
    type Args = (
        SqlitePool,
        Ledger,
        Terminals,
        Arc<watch::Sender<WatchInboxResponse>>,
        Handle<crate::forge::Forges>,
    );
    type Call = msg::Call;
    type Cast = msg::Cast;
    type Info = Info;

    async fn init(
        (pool, ledger, terminals, list, forges): Self::Args,
        ctx: &Ctx<Self>,
    ) -> Result<Self, String> {
        watch_ledger(ledger.watch(), ctx);
        let steps = asked_steps(&pool).await.map_err(|e| format!("{e:?}"))?;
        let ci = ci_cards(&pool).await.map_err(|e| format!("{e:?}"))?;
        // The tags a stopped Anvil hadn't told their sessions of.
        let untold: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT g.session_id, g.message_id, t.subject FROM inbox_tags g JOIN inbox_messages m ON m.id = g.message_id \
             JOIN inbox_threads t ON t.id = m.thread_id WHERE g.delivered_ms IS NULL AND m.held != ?",
        )
        .bind(HELD)
        .fetch_all(&pool)
        .await
        .map_err(|e| format!("reading the messages not handed over: {e}"))?;
        let mut waking: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (session, message, subject) in untold {
            waking.entry(session).or_default().push((message, subject));
        }
        if !waking.is_empty() {
            ctx.send_after(FLUSH_EVERY, Info::Wake);
        }
        let mut me = Self {
            pool,
            forges,
            ledger,
            terminals,
            list,
            waking,
            steps,
            ci,
            closed: String::new(),
        };
        // What settled while Anvil was stopped.
        me.settle().await.map_err(|e| format!("{e:?}"))?;
        // A wait on unsent text is counted anew after a restart, and asked about again.
        let asked = sqlx::query_scalar(&format!(
            "SELECT id FROM inbox_threads WHERE settles = 'prompt' AND {UNANSWERED}"
        ))
        .fetch_all(&me.pool)
        .await
        .map_err(|e| format!("reading the notices about unsent text: {e}"))?;
        me.close_settled(asked)
            .await
            .map_err(|e| format!("{e:?}"))?;
        me.closed = closed_threads(&me.pool)
            .await
            .map_err(|e| format!("{e:?}"))?;
        me.publish().await.map_err(|e| format!("{e:?}"))?;
        Ok(me)
    }

    async fn handle_info(&mut self, info: Info, me: &Ctx<Self>) -> Flow {
        match info {
            Info::Wake => self.wake(me).await,
            Info::Ledger(rx) => {
                if let Err(e) = self.settle().await {
                    eprintln!("anvil: closing the settled notices failed: {e:?}");
                }
                match tokio::try_join!(
                    asked_steps(&self.pool),
                    ci_cards(&self.pool),
                    closed_threads(&self.pool)
                ) {
                    Ok((steps, ci, closed))
                        if steps != self.steps || ci != self.ci || closed != self.closed =>
                    {
                        (self.steps, self.ci, self.closed) = (steps, ci, closed);
                        if let Err(e) = self.publish().await {
                            eprintln!("anvil: sending the inbox failed: {e:?}");
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("anvil: reading what waits for the reader failed: {e:?}")
                    }
                }
                // A dropped ledger (Anvil stopping) ends the watch.
                if let Some(rx) = rx {
                    watch_ledger(rx, me);
                }
            }
        }
        Flow::Continue
    }
}

/// Closes `thread` inside `tx`, with its ledger event.
async fn close_thread(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &Actor,
    thread: &str,
) -> Result<(), AppError> {
    sqlx::query("UPDATE inbox_threads SET closed_ms = ? WHERE id = ?")
        .bind(now_ms())
        .bind(thread)
        .execute(&mut **tx)
        .await?;
    ledger::record(tx, actor, event(thread, "close", json!({ "closed": true }))).await?;
    Ok(())
}

/// The goal is done or ended: the open threads about it close, inside the goal's transaction. A notice the reader wrote
/// in stays.
pub async fn close_goal_threads(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &Actor,
    goal: &str,
) -> Result<(), AppError> {
    let open: Vec<String> = sqlx::query_scalar(&format!(
        "SELECT id FROM inbox_threads WHERE goal_id = ? AND closed_ms IS NULL AND (settles = '' OR ({UNANSWERED}))"
    ))
    .bind(goal)
    .fetch_all(&mut **tx)
    .await?;
    for thread in open {
        close_thread(tx, actor, &thread).await?;
    }
    Ok(())
}

/// The closed threads' ids, in one string: a ledger commit that changes it (a goal done or ended) republishes the inbox.
async fn closed_threads(pool: &SqlitePool) -> Result<String, AppError> {
    let ids: Option<String> = sqlx::query_scalar(
        "SELECT group_concat(id) FROM (SELECT id FROM inbox_threads WHERE closed_ms IS NOT NULL ORDER BY id)",
    )
    .fetch_one(pool)
    .await?;
    Ok(ids.unwrap_or_default())
}

/// A session's short sender name and the goal it works on, by its purpose: "Work session", "Group 1 session" (the
/// group it runs now), "Group 1 review" (a review session), "New issue session", a repository session's "Repository: anvil"; an ordinary one's
/// `name`.
async fn sender(
    conn: &mut sqlx::SqliteConnection,
    session: &str,
    name: &str,
) -> Result<(String, String), AppError> {
    let purpose: String = sqlx::query_scalar("SELECT purpose FROM terminals WHERE id = ?")
        .bind(session)
        .fetch_optional(&mut *conn)
        .await?
        .unwrap_or_default();
    let goal = |sql: &'static str| sqlx::query_scalar::<_, String>(sql).bind(session);
    use crate::local::terminals::Purpose;
    Ok(
        match Purpose::parse(&purpose).unwrap_or(Purpose::Ordinary) {
            Purpose::Work => {
                let mut id = goal("SELECT id FROM goals WHERE session_id = ? LIMIT 1")
                    .fetch_optional(&mut *conn)
                    .await?;
                // A stored plan or group session, a work session since migration 0079, whose goal names another.
                if id.is_none() {
                    id = goal(
                        "SELECT goal_id FROM goal_groups WHERE session_id = ?1 OR plan_session_id = ?1 \
                         ORDER BY n DESC LIMIT 1",
                    )
                    .fetch_optional(&mut *conn)
                    .await?;
                }
                ("Work session".into(), id.unwrap_or_default())
            }
            Purpose::Review => {
                let row: Option<(String, i64)> =
                    sqlx::query_as("SELECT goal_id, n FROM review_sessions WHERE session_id = ?")
                        .bind(session)
                        .fetch_optional(&mut *conn)
                        .await?;
                match row {
                    Some((id, n)) => (format!("Group {n} review"), id),
                    None => ("Review session".into(), String::new()),
                }
            }
            Purpose::Council => {
                let id = goal(
                    "SELECT goal_id FROM goal_stages WHERE stage = 'council' AND json_extract(json, '$.council') = ?",
                )
                .fetch_optional(&mut *conn)
                .await?;
                ("Plan council".into(), id.unwrap_or_default())
            }
            Purpose::Issue => ("New issue session".into(), String::new()),
            // A work session: the group it runs, else the goal it sets up.
            _ => {
                let mut id = goal(
                    "SELECT goal_id FROM goal_groups WHERE session_id = ? AND state = 'running' \
                 ORDER BY n DESC LIMIT 1",
                )
                .fetch_optional(&mut *conn)
                .await?;
                if id.is_none() {
                    id = goal(
                    "SELECT id FROM goals WHERE session_id = ? AND progress IN ('setup', 'ready') \
                     ORDER BY created_ms DESC LIMIT 1",
                )
                .fetch_optional(&mut *conn)
                .await?;
                }
                (name.to_owned(), id.unwrap_or_default())
            }
        },
    )
}

/// The sessions `body` names as `@<name>`, from `(session, its names)`. At each `@` only the longest name that matches
/// there counts (`@Setup: Fix the login page` is not `Setup: Fix the login`), and a name two sessions share (two goals'
/// "Group 1 session") names neither.
fn mentioned(body: &str, names: &[(String, Vec<String>)]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (i, _) in body.match_indices('@') {
        let rest = &body[i + 1..];
        let mut best: Vec<(&str, usize)> = vec![];
        for (id, n) in names
            .iter()
            .flat_map(|(id, ns)| ns.iter().map(move |n| (id, n)))
        {
            let whole = rest.strip_prefix(n.as_str()).is_some_and(|after| {
                after
                    .chars()
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
            });
            if n.is_empty() || !whole {
                continue;
            }
            match best.first().map(|b| b.1) {
                Some(len) if len > n.len() => {}
                Some(len) if len == n.len() => best.push((id, n.len())),
                _ => best = vec![(id, n.len())],
            }
        }
        best.dedup_by_key(|b| b.0);
        if let [(id, _)] = best[..]
            && !out.iter().any(|o| o == id)
        {
            out.push(id.to_owned());
        }
    }
    out
}

/// The sessions the reader's reply reaches untagged, while they can be reached, from a thread's `author_session`s, oldest
/// first: the one that started it (it asked, and waits for the answer), else each that wrote in it.
fn hears(writers: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for id in writers.iter().filter(|id| !id.is_empty()) {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    if writers.first().is_some_and(|id| !id.is_empty()) {
        out.truncate(1);
    }
    out
}

/// A subject as one short line, safe to type: no control characters.
fn one_line(subject: &str) -> String {
    let line: String = subject
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim().to_owned()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub(crate) fn new_id() -> Result<String, AppError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|e| AppError::Precondition(format!("No random source for an id: {e}")))?;
    Ok(uuid_v4(bytes))
}

fn json_error(e: serde_json::Error) -> AppError {
    AppError::Precondition(format!("The inbox's stored JSON is unreadable: {e}"))
}

fn event<'a>(id: &'a str, action: &'a str, to: Value) -> Change<'a> {
    Change {
        subject: Subject::Thread,
        id,
        action,
        from: Value::Null,
        to,
    }
}

/// A row of `inbox_threads` as the snapshot reads it.
type ThreadRow = (String, String, String, i64, bool, String, String, String);

/// A row of `inbox_messages` as the snapshot reads it.
type MessageRow = (
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    bool,
);

impl InboxServer {
    /// A session's name as the reader sees it: its title, else its CLI and folder; its id when it isn't listed.
    fn name(&self, id: &str) -> String {
        let list = self.terminals.watch();
        let list = list.borrow();
        match list.sessions.iter().find(|s| s.id == id) {
            Some(s) => session_name(s),
            None => id.to_owned(),
        }
    }

    /// The tags as `(session id, name)`, each a running agent session or a work session at rest; refused, naming the first that isn't. An
    /// `@<name>` in `body` of a running agent session tags it too: the reader's two lost messages of 2026-12-13 typed
    /// `@Repository: anvil` and set no tag, so they reached no one.
    async fn tags(
        &self,
        tags: &[String],
        body: &str,
        author: &Actor,
    ) -> Result<Vec<(String, String)>, AppError> {
        let mut out: Vec<(String, String)> = vec![];
        let running: Vec<String> = {
            let list = self.terminals.watch();
            let list = list.borrow();
            list.sessions
                .iter()
                .filter(|s| {
                    s.running || SessionState::parse(&s.state).is_some_and(SessionState::live)
                })
                .map(|s| s.id.clone())
                .collect()
        };
        // Each reachable agent session but the writer's own, by both names the reader sees: its title (the tag
        // button) and its short sender (a message's header).
        let mut names = vec![];
        if body.contains('@') {
            // Checked before taking a connection: the terminals actor may need the pool itself.
            let mut agents = vec![];
            for id in running {
                if !matches!(author, Actor::Session(me) if *me == id)
                    && self.terminals.reachable(&id).await
                {
                    agents.push(id);
                }
            }
            let mut conn = self.pool.acquire().await?;
            for id in agents {
                let title = self.name(&id);
                let (short, _) = sender(&mut conn, &id, &title).await?;
                names.push((id, vec![title, short]));
            }
        }
        let mentioned = mentioned(body, &names);
        for id in tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .chain(mentioned.iter().map(String::as_str))
        {
            if out.iter().any(|(t, _)| t == id) {
                continue;
            }
            let name = self.name(id);
            if !self.terminals.reachable(id).await {
                return Err(AppError::Precondition(format!(
                    "{name} is not running: the inbox reaches only running agent sessions and goals' work sessions, and never starts one."
                )));
            }
            out.push((id.to_owned(), name));
        }
        Ok(out)
    }

    /// The point of contact (Settings › Terminals) for a message `author` writes in `repo`: its running repository
    /// session there, which `tags` gains when another session writes, so the contact answers in the reader's place.
    /// The second value is true when a session wrote and a contact is set but its session isn't running.
    async fn contact(
        &self,
        repo: &str,
        author: &Actor,
        tags: &mut Vec<(String, String)>,
    ) -> Result<(Option<String>, bool), AppError> {
        let (id, missing) = self.terminals.contact(repo).await?;
        let Some(id) = id else {
            return Ok((None, missing && matches!(author, Actor::Session(_))));
        };
        let other = matches!(author, Actor::Session(me) if *me != id);
        if other && !tags.iter().any(|(t, _)| *t == id) {
            tags.push((id.clone(), self.name(&id)));
        }
        Ok((Some(id), false))
    }

    /// Writes `m` in `thread` inside `tx`: the message, its `tags` (resolved by [`Self::tags`] before the transaction
    /// began: checking a session can write to the database, which waits on this transaction) and their events. Held
    /// when an agent is past the cap; a reader's message releases what was held before it.
    async fn write(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        thread: &str,
        m: Message,
        tags: Vec<(String, String)>,
        contact: Option<&str>,
    ) -> Result<Sent, AppError> {
        let body = m.body.trim();
        if body.is_empty() {
            return Err(AppError::Invalid("The message needs some text.".into()));
        }
        for q in &m.questions {
            if q.id.trim().is_empty() || q.prompt.trim().is_empty() || q.options.is_empty() {
                return Err(AppError::Invalid(
                    "Each question needs an id, a prompt and at least one choice.".into(),
                ));
            }
        }
        if m.info && !m.questions.is_empty() {
            return Err(AppError::Invalid(
                "A message with questions waits for the reader: leave out info.".into(),
            ));
        }
        let (author, session, name) = match &m.actor {
            Actor::Session(id) => (Author::Session, id.clone(), self.name(id)),
            Actor::System(_) => (Author::Anvil, String::new(), "Anvil".to_owned()),
            Actor::Reader => (Author::Reader, String::new(), String::new()),
        };
        let (sender, goal) = match author {
            Author::Session => sender(tx, &session, &name).await?,
            Author::Anvil | Author::Reader => (name.clone(), String::new()),
        };
        // The point of contact answers in the reader's place: its messages are never held and reset the count.
        let held = !m.info
            && author == Author::Session
            && contact != Some(session.as_str())
            && {
                let since: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM inbox_messages WHERE thread_id = ? AND author = 'session' AND at_ms > \
                 COALESCE((SELECT MAX(at_ms) FROM inbox_messages WHERE thread_id = ? \
                 AND info = 0 AND (author = 'reader' OR author_session = ?)), -1)",
            )
            .bind(thread)
            .bind(thread)
            .bind(contact.unwrap_or_default())
            .fetch_one(&mut **tx)
            .await?;
                since >= CAP
            };
        let (id, now) = (new_id()?, now_ms());
        let questions = serde_json::to_string(&m.questions).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO inbox_messages (id, thread_id, at_ms, author, author_session, author_name, sender, goal_id, \
             body, questions_json, answers_json, held, info) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, '{}', ?, ?)",
        )
        .bind(&id)
        .bind(thread)
        .bind(now)
        .bind(author.as_str())
        .bind(&session)
        .bind(&name)
        .bind(&sender)
        .bind(&goal)
        .bind(body)
        .bind(&questions)
        .bind(if held { HELD } else { 0 })
        .bind(m.info)
        .execute(&mut **tx)
        .await?;
        sqlx::query("UPDATE inbox_threads SET updated_ms = ? WHERE id = ?")
            .bind(now)
            .bind(thread)
            .execute(&mut **tx)
            .await?;
        // Anyone writing in a closed thread reopens it.
        let reopened = sqlx::query(
            "UPDATE inbox_threads SET closed_ms = NULL WHERE id = ? AND closed_ms IS NOT NULL",
        )
        .bind(thread)
        .execute(&mut **tx)
        .await?;
        if reopened.rows_affected() > 0 {
            let to = json!({ "closed": false });
            ledger::record(tx, &m.actor, event(thread, "reopen", to)).await?;
        }
        let mut released = vec![];
        if !m.info && (author == Author::Reader || contact == Some(session.as_str())) {
            // The reader (or the point of contact, in their place) wrote here: that is their OK for what waited on it.
            let waiting: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM inbox_messages WHERE thread_id = ? AND held = ?",
            )
            .bind(thread)
            .bind(HELD)
            .fetch_all(&mut **tx)
            .await?;
            for w in &waiting {
                sqlx::query("UPDATE inbox_messages SET held = ? WHERE id = ?")
                    .bind(RELEASED)
                    .bind(w)
                    .execute(&mut **tx)
                    .await?;
                let to = json!({ "message": w, "by": "reply" });
                ledger::record(tx, &m.actor, event(thread, "release", to)).await?;
            }
            released = waiting;
        }
        let to = json!({ "message": id, "author": name, "body": body, "questions": m.questions, "held": held,
                       "info": m.info });
        ledger::record(tx, &m.actor, event(thread, "message", to)).await?;
        for (tag, tag_name) in &tags {
            sqlx::query(
                "INSERT INTO inbox_tags (message_id, session_id, session_name, delivered_ms) VALUES (?, ?, ?, NULL)",
            )
            .bind(&id)
            .bind(tag)
            .bind(tag_name)
            .execute(&mut **tx)
            .await?;
            let to = json!({ "message": id, "session": tag, "name": tag_name });
            ledger::record(tx, &m.actor, event(thread, "tag", to)).await?;
        }
        Ok(Sent {
            thread_id: thread.to_owned(),
            message_id: id,
            held,
            released,
            contact_missing: false,
        })
    }

    async fn start(
        &self,
        repo: String,
        settles: Option<Settles>,
        subject: String,
        m: Message,
    ) -> Result<Sent, AppError> {
        let subject = match subject.is_empty() {
            false => subject,
            true => m
                .body
                .trim()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect(),
        };
        if subject.is_empty() {
            return Err(AppError::Invalid("The message needs some text.".into()));
        }
        let mut tags = self.tags(&m.tags, &m.body, &m.actor).await?;
        let (contact, missing) = self.contact(&repo, &m.actor, &mut tags).await?;
        let (thread, now) = (new_id()?, now_ms());
        let mut tx = crate::begin(&self.pool).await?;
        let (settles, on, goal) = match (&settles, &m.actor) {
            (Some(s), _) => s.columns(),
            // A thread a goal's session starts is the goal's too.
            (None, Actor::Session(id)) => ("", String::new(), sender(&mut tx, id, "").await?.1),
            _ => ("", String::new(), String::new()),
        };
        sqlx::query(
            "INSERT INTO inbox_threads (id, repo, subject, created_ms, updated_ms, goal_id, settles, settles_on) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&thread)
        .bind(&repo)
        .bind(&subject)
        .bind(now)
        .bind(now)
        .bind(&goal)
        .bind(settles)
        .bind(&on)
        .execute(&mut *tx)
        .await?;
        let to = json!({ "repo": repo, "subject": subject });
        ledger::record(&mut tx, &m.actor, event(&thread, "start", to)).await?;
        let mut sent = self
            .write(&mut tx, &thread, m, tags, contact.as_deref())
            .await?;
        self.ledger.commit(tx).await?;
        sent.contact_missing = missing;
        Ok(sent)
    }

    async fn send(&self, thread: &str, m: Message) -> Result<Sent, AppError> {
        let mut tags = self.tags(&m.tags, &m.body, &m.actor).await?;
        let repo: Option<String> =
            sqlx::query_scalar("SELECT repo FROM inbox_threads WHERE id = ?")
                .bind(thread)
                .fetch_optional(&self.pool)
                .await?;
        let Some(repo) = repo else {
            return Err(AppError::Invalid(format!("No thread {thread}.")));
        };
        let (contact, missing) = self.contact(&repo, &m.actor, &mut tags).await?;
        let writers: Vec<String> = sqlx::query_scalar(
            "SELECT author_session FROM inbox_messages WHERE thread_id = ? ORDER BY at_ms, rowid",
        )
        .bind(thread)
        .fetch_all(&self.pool)
        .await?;
        for id in hears(&writers) {
            // Only the reader's reply reaches the sessions of a thread no session started: theirs would wake each other.
            let told = match &m.actor {
                Actor::Reader => true,
                Actor::Session(me) => *me != id && writers[0] == id,
                Actor::System(_) => writers[0] == id,
            };
            if told && !tags.iter().any(|(t, _)| *t == id) && self.terminals.reachable(&id).await {
                let name = self.name(&id);
                tags.push((id, name));
            }
        }
        let mut tx = crate::begin(&self.pool).await?;
        let mut sent = self
            .write(&mut tx, thread, m, tags, contact.as_deref())
            .await?;
        self.ledger.commit(tx).await?;
        sent.contact_missing = missing;
        Ok(sent)
    }

    async fn answer(
        &self,
        message: &str,
        answers: Vec<(String, Vec<String>)>,
    ) -> Result<Sent, AppError> {
        // Read and checked before the transaction: one call at a time, so nothing changes them meanwhile.
        let row: Option<(String, String, String, String)> = sqlx::query_as(
            "SELECT thread_id, author_session, questions_json, answers_json FROM inbox_messages WHERE id = ?",
        )
        .bind(message)
        .fetch_optional(&self.pool)
        .await?;
        let Some((thread, asker, questions, given)) = row else {
            return Err(AppError::Invalid(format!("No message {message}.")));
        };
        let questions: Vec<Question> = serde_json::from_str(&questions).map_err(json_error)?;
        let mut given: serde_json::Map<String, Value> =
            serde_json::from_str(&given).map_err(json_error)?;
        let mut lines = vec![];
        for (qid, picks) in answers {
            let Some(q) = questions.iter().find(|q| q.id == qid) else {
                return Err(AppError::Invalid(format!(
                    "The message has no question {qid}."
                )));
            };
            if given.contains_key(&qid) {
                return Err(AppError::Invalid(format!(
                    "\"{}\" is answered already.",
                    q.prompt
                )));
            }
            let labels: Vec<&str> = picks
                .iter()
                .map(|p| {
                    q.options
                        .iter()
                        .find(|o| &o.id == p)
                        .map(|o| o.label.as_str())
                })
                .collect::<Option<_>>()
                .ok_or_else(|| {
                    AppError::Invalid(format!("\"{}\" has no such choice.", q.prompt))
                })?;
            if labels.is_empty() || (!q.multiple && labels.len() > 1) {
                return Err(AppError::Invalid(format!(
                    "\"{}\" takes {} choice.",
                    q.prompt,
                    if q.multiple { "at least one" } else { "one" }
                )));
            }
            lines.push(format!("- {}: {}", q.prompt, labels.join(", ")));
            given.insert(qid, json!(picks));
        }
        if lines.is_empty() {
            return Err(AppError::Invalid("Choose an answer first.".into()));
        }
        // The answers go back to the asking session, running, at rest or paused; ended, it can read them in the thread.
        let tags = if self.terminals.reachable(&asker).await {
            vec![(asker.clone(), self.name(&asker))]
        } else {
            vec![]
        };
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query("UPDATE inbox_messages SET answers_json = ? WHERE id = ?")
            .bind(Value::Object(given.clone()).to_string())
            .bind(message)
            .execute(&mut *tx)
            .await?;
        let to = json!({ "message": message, "answers": given });
        ledger::record(&mut tx, &Actor::Reader, event(&thread, "answer", to)).await?;
        let reply = Message {
            actor: Actor::Reader,
            body: format!("Answers to your questions:\n{}", lines.join("\n")),
            tags: vec![],
            questions: vec![],
            info: false,
        };
        let sent = self.write(&mut tx, &thread, reply, tags, None).await?;
        self.ledger.commit(tx).await?;
        Ok(sent)
    }

    async fn close(&mut self, thread: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let found: Option<Option<i64>> =
            sqlx::query_scalar("SELECT closed_ms FROM inbox_threads WHERE id = ?")
                .bind(thread)
                .fetch_optional(&mut *tx)
                .await?;
        match found {
            None => return Err(AppError::Invalid(format!("No thread {thread}."))),
            Some(Some(_)) => return Ok(()),
            Some(None) => {}
        }
        close_thread(&mut tx, &Actor::Reader, thread).await?;
        self.ledger.commit(tx).await?;
        self.closed = closed_threads(&self.pool).await?;
        Ok(())
    }

    /// Closes each open notice an event recorded after its own start settles.
    async fn settle(&self) -> Result<(), AppError> {
        let open: Vec<(String, String, String, String, i64)> = sqlx::query_as(&format!(
            "SELECT id, settles, settles_on, goal_id, (SELECT MIN(e.id) FROM events e WHERE e.subject = 'thread' \
             AND e.subject_id = inbox_threads.id AND e.action = 'start') FROM inbox_threads \
             WHERE settles != '' AND {UNANSWERED}"
        ))
        .fetch_all(&self.pool)
        .await?;
        let mut settled = vec![];
        for (thread, settles, on, goal, start) in open {
            let Some((events, about)) = Settles::parse(&settles, on, goal).and_then(|s| s.events())
            else {
                continue;
            };
            let found: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS (SELECT 1 FROM events WHERE {events} AND id > ?)"
            ))
            .bind(about)
            .bind(start)
            .fetch_one(&self.pool)
            .await?;
            if found {
                settled.push(thread);
            }
        }
        self.close_settled(settled).await
    }

    async fn close_settled(&self, threads: Vec<String>) -> Result<(), AppError> {
        if threads.is_empty() {
            return Ok(());
        }
        let mut tx = crate::begin(&self.pool).await?;
        for thread in threads {
            close_thread(&mut tx, &Actor::System("anvil"), &thread).await?;
        }
        self.ledger.commit(tx).await
    }

    async fn release(&self, message: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let thread: Option<String> =
            sqlx::query_scalar("SELECT thread_id FROM inbox_messages WHERE id = ? AND held = ?")
                .bind(message)
                .bind(HELD)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(thread) = thread else {
            return Err(AppError::Invalid(
                "That message isn't waiting for your OK.".into(),
            ));
        };
        sqlx::query("UPDATE inbox_messages SET held = ? WHERE id = ?")
            .bind(RELEASED)
            .bind(message)
            .execute(&mut *tx)
            .await?;
        ledger::record(
            &mut tx,
            &Actor::Reader,
            event(&thread, "release", json!({ "message": message })),
        )
        .await?;
        self.ledger.commit(tx).await
    }

    /// Reads every thread and sends it to the watchers.
    /// shortcut: sends every thread on each change; page it when threads run into the hundreds.
    async fn take(&self, session: &str) -> Result<String, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        // Held messages wait for the reader: their tags are given to no one yet.
        let rows: Vec<(String, String, String, String, String, String)> = sqlx::query_as(
            "SELECT m.id, t.id, t.subject, m.author, COALESCE(NULLIF(m.sender, ''), m.author_name), m.body \
             FROM inbox_tags g \
             JOIN inbox_messages m ON m.id = g.message_id JOIN inbox_threads t ON t.id = m.thread_id \
             WHERE g.session_id = ? AND g.delivered_ms IS NULL AND m.held != ? ORDER BY m.at_ms, m.rowid",
        )
        .bind(session)
        .bind(HELD)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(String::new());
        }
        let now = now_ms();
        let actor = Actor::Session(session.to_owned());
        let mut text = String::from(
            "Anvil's inbox: the messages below were given to you. Answer in their thread with inbox_send.\n",
        );
        for (message, thread, subject, author, name, body) in &rows {
            sqlx::query(
                "UPDATE inbox_tags SET delivered_ms = ? WHERE message_id = ? AND session_id = ?",
            )
            .bind(now)
            .bind(message)
            .bind(session)
            .execute(&mut *tx)
            .await?;
            let to = json!({ "message": message, "session": session });
            ledger::record(&mut tx, &actor, event(thread, "deliver", to)).await?;
            let from = if Author::parse(author) == Some(Author::Reader) {
                "The reader"
            } else {
                name
            };
            text += &format!(
                "\n## Thread \"{subject}\" (thread {thread})\n\n{from} wrote:\n\n{}\n",
                body.trim()
            );
        }
        self.ledger.commit(tx).await?;
        Ok(text)
    }

    /// Whether `session` has an undelivered, non-held tag created at or after `since_ms`; never marks one delivered.
    async fn pending_tags(&self, session: &str, since_ms: i64) -> Result<bool, AppError> {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM inbox_tags g JOIN inbox_messages m ON m.id = g.message_id \
             WHERE g.session_id = ? AND g.delivered_ms IS NULL AND m.held != ? AND m.at_ms >= ?)",
        )
        .bind(session)
        .bind(HELD)
        .bind(since_ms)
        .fetch_one(&self.pool)
        .await?;
        Ok(waiting)
    }

    async fn publish(&self) -> Result<(), AppError> {
        let threads: Vec<ThreadRow> = sqlx::query_as(
            "SELECT id, repo, subject, updated_ms, closed_ms IS NOT NULL, goal_id, settles, settles_on \
             FROM inbox_threads ORDER BY updated_ms DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let messages: Vec<MessageRow> = sqlx::query_as(
            "SELECT m.id, m.thread_id, m.at_ms, m.author, m.author_session, m.author_name, m.body, m.questions_json, \
             m.answers_json, m.held, m.sender, m.goal_id, COALESCE(g.title, ''), m.info FROM inbox_messages m \
             LEFT JOIN goals g ON g.id = m.goal_id ORDER BY m.at_ms, m.rowid",
        )
        .fetch_all(&self.pool)
        .await?;
        let tags: Vec<(String, String, String, Option<i64>)> = sqlx::query_as(
            "SELECT message_id, session_id, session_name, delivered_ms FROM inbox_tags ORDER BY rowid",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = WatchInboxResponse {
            steps: self.steps.clone(),
            ci: self.ci.clone(),
            ..Default::default()
        };
        for (id, repo, subject, updated, closed, goal_id, settles, on) in threads {
            let mut thread = InboxThread {
                id: id.clone(),
                repo,
                subject,
                updated_at: ms_iso(updated),
                merge_pr: match Settles::parse(&settles, on, goal_id.clone()) {
                    Some(Settles::Merge(_, pr)) => Some(pr),
                    // Only a goal without a pull request is told this way (`ready_to_merge`).
                    Some(Settles::Goal(_)) => Some(0),
                    _ => None,
                },
                goal_id,
                ..Default::default()
            };
            for (
                mid,
                _,
                at,
                author,
                session,
                name,
                body,
                questions,
                answers,
                held,
                sender,
                goal,
                title,
                info,
            ) in messages.iter().filter(|m| m.1 == id)
            {
                let questions: Vec<Question> = serde_json::from_str(questions).unwrap_or_default();
                let answers: serde_json::Map<String, Value> =
                    serde_json::from_str(answers).unwrap_or_default();
                thread.messages.push(InboxMessage {
                    id: mid.clone(),
                    at: ms_iso(*at),
                    author: author.clone(),
                    session_id: session.clone(),
                    author_name: name.clone(),
                    // Written before senders were kept: its name then.
                    sender: if sender.is_empty() { name } else { sender }.clone(),
                    goal_id: goal.clone(),
                    goal_title: title.clone(),
                    body: body.clone(),
                    body_html: anvil_core::markdown::render(body, &Default::default(), 3),
                    questions: questions
                        .into_iter()
                        .map(|q| InboxQuestion {
                            answer: answers
                                .get(&q.id)
                                .and_then(|a| serde_json::from_value(a.clone()).ok())
                                .unwrap_or_default(),
                            id: q.id,
                            prompt: q.prompt,
                            options: q
                                .options
                                .into_iter()
                                .map(|o| InboxChoice {
                                    id: o.id,
                                    label: o.label,
                                    ..Default::default()
                                })
                                .collect(),
                            multiple: q.multiple,
                            ..Default::default()
                        })
                        .collect(),
                    tags: tags
                        .iter()
                        .filter(|t| &t.0 == mid)
                        .map(|t| InboxTag {
                            session_id: t.1.clone(),
                            session_name: t.2.clone(),
                            delivered: t.3.is_some(),
                            ..Default::default()
                        })
                        .collect(),
                    held: *held == HELD,
                    info: *info,
                    ..Default::default()
                });
            }
            let writers: Vec<String> = thread
                .messages
                .iter()
                .map(|m| m.session_id.clone())
                .collect();
            thread.hears = hears(&writers);
            let ms = &thread.messages;
            // The last message that isn't held or info (it asks nothing): an agent's or Anvil's waits for the reader,
            // unless the reader released it.
            let last = messages.iter().rfind(|m| m.1 == id && m.9 != HELD && !m.13);
            // Closed, it waits for no one until someone writes in it.
            thread.closed = closed;
            thread.waiting = !closed
                && (ms.iter().any(|m| m.held)
                    || ms
                        .iter()
                        .any(|m| m.questions.iter().any(|q| q.answer.is_empty()))
                    || last.is_some_and(|m| {
                        Author::parse(&m.3) != Some(Author::Reader) && m.9 != RELEASED
                    }));
            out.waiting += i32::from(thread.waiting);
            out.threads.push(thread);
        }
        self.list.send_replace(out);
        Ok(())
    }

    /// Answers `r`, then sends the inbox again when it changed something.
    /// Queues the wake line for `message`'s tags not yet handed over (a held message's wait for the reader).
    async fn queue_wake(&mut self, message: &str, me: &Ctx<Self>) {
        let tags: Result<Vec<(String, String)>, sqlx::Error> = sqlx::query_as(
            "SELECT g.session_id, t.subject FROM inbox_tags g JOIN inbox_messages m ON m.id = g.message_id \
             JOIN inbox_threads t ON t.id = m.thread_id WHERE g.message_id = ? AND g.delivered_ms IS NULL AND m.held != ?",
        )
        .bind(message)
        .bind(HELD)
        .fetch_all(&self.pool)
        .await;
        let tags = match tags {
            Ok(tags) => tags,
            Err(e) => return eprintln!("anvil: reading a message's tags failed: {e:?}"),
        };
        if tags.is_empty() {
            return;
        }
        if self.waking.is_empty() {
            me.send_after(FLUSH_EVERY, Info::Wake);
        }
        for (session, subject) in tags {
            self.waking
                .entry(session)
                .or_default()
                .push((message.to_owned(), subject));
        }
    }

    /// Types the fixed wake line into each tagged session idle at its prompt, once per thread, for tags the hooks
    /// haven't handed over meanwhile. A work session at rest is resumed to be typed it, a paused one is typed it at its Resume. Never the message: it reaches the agent only through its hooks.
    async fn wake(&mut self, me: &Ctx<Self>) {
        let now = now_ms();
        let mut left = HashMap::new();
        for (session, tags) in std::mem::take(&mut self.waking) {
            let activity = self.terminals.activity(&session).await;
            let last = activity.and_then(|a| a.last_output.max(a.last_input));
            if activity.is_some() && now - last.unwrap_or_default() < IDLE.as_millis() as i64 {
                left.insert(session, tags);
                continue;
            }
            let mut subjects: Vec<String> = vec![];
            for (message, subject) in &tags {
                let waiting: Result<Option<i64>, sqlx::Error> = sqlx::query_scalar(
                    "SELECT 1 FROM inbox_tags WHERE message_id = ? AND session_id = ? AND delivered_ms IS NULL",
                )
                .bind(message)
                .bind(&session)
                .fetch_optional(&self.pool)
                .await;
                if matches!(waiting, Ok(Some(_))) && !subjects.contains(subject) {
                    subjects.push(subject.clone());
                }
            }
            if subjects.is_empty() {
                continue;
            }
            // One line, one Enter: typed lines in a row would run into each other before their Enters.
            let threads: Vec<String> = subjects
                .iter()
                .map(|s| format!("thread {}", one_line(s)))
                .collect();
            let line = format!(
                "A message waits for you in Anvil's inbox: {}",
                threads.join("; ")
            );
            if activity.is_none() {
                // At rest, paused, or resumed a moment ago; any other session without its CLI ended, and is told nothing.
                let state = self.terminals.purpose_session_state(&session).await;
                if let Ok(Some((Purpose::Work, state))) = state
                    && state.live()
                    && let Err(e) = self.terminals.wake(&session, &line).await
                {
                    eprintln!("anvil: waking session {session} for its message failed: {e:?}");
                }
                continue;
            }
            match self.terminals.type_line(&session, &line).await {
                TypeOutcome::Typed | TypeOutcome::Gone => {}
                // The reader has unsent text in the prompt: keep the tags queued for the next wake.
                TypeOutcome::Waiting => {
                    left.insert(session, tags);
                }
            }
        }
        if !left.is_empty() {
            self.waking = left;
            me.send_after(FLUSH_EVERY, Info::Wake);
        }
    }

    async fn done<T>(&self, r: Result<T, AppError>) -> Result<T, AppError> {
        if r.is_ok()
            && let Err(e) = self.publish().await
        {
            eprintln!("anvil: reading the inbox failed: {e:?}");
        }
        r
    }
}

impl HandleCall<msg::Start> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Start(repo, settles, subject, m): msg::Start,
        me: &Ctx<Self>,
    ) -> Reply<Self, msg::Start> {
        let r = self.start(repo, settles, subject, m).await;
        if let Ok(sent) = &r {
            for message in std::iter::once(&sent.message_id).chain(&sent.released) {
                self.queue_wake(message, me).await;
            }
        }
        Reply::now(self.done(r).await)
    }
}

impl HandleCall<msg::Settled> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Settled(repo, settles): msg::Settled,
        _: &Ctx<Self>,
    ) -> Reply<Self, msg::Settled> {
        let (settles, on, _) = settles.columns();
        let open: Result<Vec<String>, sqlx::Error> = sqlx::query_scalar(&format!(
            "SELECT id FROM inbox_threads WHERE repo = ? AND settles = ? AND settles_on = ? AND {UNANSWERED}"
        ))
        .bind(repo)
        .bind(settles)
        .bind(on)
        .fetch_all(&self.pool)
        .await;
        // The commit wakes the inbox, which publishes what closed.
        Reply::now(match open {
            Ok(open) => self.close_settled(open).await,
            Err(e) => Err(e.into()),
        })
    }
}

impl HandleCall<msg::Send> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Send(thread, m): msg::Send,
        me: &Ctx<Self>,
    ) -> Reply<Self, msg::Send> {
        let r = self.send(&thread, m).await;
        if let Ok(sent) = &r {
            for message in std::iter::once(&sent.message_id).chain(&sent.released) {
                self.queue_wake(message, me).await;
            }
        }
        Reply::now(self.done(r).await)
    }
}

impl HandleCall<msg::Answer> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Answer(message, answers): msg::Answer,
        me: &Ctx<Self>,
    ) -> Reply<Self, msg::Answer> {
        let r = self.answer(&message, answers).await;
        if let Ok(sent) = &r {
            for message in std::iter::once(&sent.message_id).chain(&sent.released) {
                self.queue_wake(message, me).await;
            }
        }
        Reply::now(self.done(r).await)
    }
}

impl HandleCall<msg::CiSince> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::CiSince(since): msg::CiSince,
        _: &Ctx<Self>,
    ) -> Reply<Self, msg::CiSince> {
        let pool = self.pool.clone();
        Reply::off(async move { ci_since(&pool, since).await })
    }
}

impl HandleCall<msg::RerunCi> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::RerunCi(id): msg::RerunCi,
        _: &Ctx<Self>,
    ) -> Reply<Self, msg::RerunCi> {
        // Off the loop: Forgejo, or a push, takes a while.
        let (pool, ledger, forges) = (self.pool.clone(), self.ledger.clone(), self.forges.clone());
        Reply::off(
            async move { crate::local::notify::cards::rerun(&pool, &forges, &ledger, &id).await },
        )
    }
}

impl HandleCall<msg::Release> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Release(message): msg::Release,
        me: &Ctx<Self>,
    ) -> Reply<Self, msg::Release> {
        let r = self.release(&message).await;
        if r.is_ok() {
            self.queue_wake(&message, me).await;
        }
        Reply::now(self.done(r).await)
    }
}

impl HandleCall<msg::Close> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Close(thread): msg::Close,
        _: &Ctx<Self>,
    ) -> Reply<Self, msg::Close> {
        let r = self.close(&thread).await;
        Reply::now(self.done(r).await)
    }
}

impl HandleCall<msg::Take> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::Take(session): msg::Take,
        _: &Ctx<Self>,
    ) -> Reply<Self, msg::Take> {
        let r = self.take(&session).await;
        // Nothing handed over: nothing changed, so nothing to publish (it runs after every tool call).
        if r.as_ref().is_ok_and(String::is_empty) {
            return Reply::now(r);
        }
        Reply::now(self.done(r).await)
    }
}

impl HandleCall<msg::PendingTags> for InboxServer {
    async fn handle_call(
        &mut self,
        msg::PendingTags(session, since_ms): msg::PendingTags,
        _: &Ctx<Self>,
    ) -> Reply<Self, msg::PendingTags> {
        Reply::now(self.pending_tags(&session, since_ms).await)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mentioned_takes_the_longest_unshared_name() {
        let names = |v: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
            v.iter()
                .map(|(id, ns)| (id.to_string(), ns.iter().map(|n| n.to_string()).collect()))
                .collect()
        };
        let repo = names(&[("r", &["Repository: anvil"])]);
        assert_eq!(super::mentioned("@Repository: anvil hi", &repo), ["r"]);
        assert_eq!(super::mentioned("hi @Repository: anvil, see", &repo), ["r"]);
        assert!(super::mentioned("@Repository: anvil-x hi", &repo).is_empty());
        assert!(super::mentioned("Repository: anvil", &repo).is_empty());
        // A name that is the start of another, up to a space: only the longer one.
        let setups = names(&[
            ("a", &["Setup: Fix the login"]),
            ("b", &["Setup: Fix the login page"]),
        ]);
        assert_eq!(
            super::mentioned("@Setup: Fix the login page hi", &setups),
            ["b"]
        );
        assert_eq!(super::mentioned("@Setup: Fix the login hi", &setups), ["a"]);
        // The short sender works when only one session has it; shared, it names no one.
        let groups = names(&[
            ("g1", &["Group 1: Inbox", "Group 1 session"]),
            ("v", &["Review: Inbox · group 1", "Review session"]),
        ]);
        assert_eq!(super::mentioned("@Group 1 session look", &groups), ["g1"]);
        assert_eq!(
            super::mentioned("@Review session and @Group 1: Inbox", &groups),
            ["v", "g1"]
        );
        let two = names(&[
            ("g1", &["Group 1: Inbox", "Group 1 session"]),
            ("g2", &["Group 1: Stats", "Group 1 session"]),
        ]);
        assert!(super::mentioned("@Group 1 session look", &two).is_empty());
    }
}
