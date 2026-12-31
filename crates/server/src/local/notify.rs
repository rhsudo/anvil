//! Anvil tells a goal's session what changed on its pull request: its CI finished (or ran again), its AI review
//! finished, someone commented, it conflicts with its base, it merged or was closed. Each change is one event in the
//! goal's ledger, so the goal page shows it as history and each fires once, across restarts too. A work session is woken
//! (`Terminals::wake`) by what it has to act on: red CI, a review's findings, a comment, a conflict. A repository session
//! with its toggle on gets each as a line typed only while it is idle; a burst becomes one line. Every line is Anvil's own
//! fixed text: nothing from the event (a log, a review, a comment, a check's name) is ever typed.
//! It also looks at what a group's open step waits for (`wait_for`, `goals/wait.rs`), and wakes that session itself.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use anvil_core::local::pr::GateKind;
use anvil_core::local::terminal::TypeOutcome;
use anvil_core::workbench::{PrState, Role};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::actors::AppError;
use crate::forge::{Forge, Forges, forge_for};
use crate::local::goals::{CiEnd, Goals, OPEN_PR_LIMIT, orchestrating};
use crate::local::inbox::{Inbox, Settles};
use crate::local::issues::Issues;
use crate::local::ledger::{self, Actor, Change, Ledger, Subject};
use crate::local::terminals::{Driver, Purpose, Terminals};
use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY, Reply,
    ReplyTo,
};
use crate::proto::anvil::v1::{GetChecksResponse, WorkState};
use crate::review::pr::{GetChecks, PrActor};
use crate::{casts, requests};

pub(crate) mod cards;

/// A session is idle once it has neither printed nor been typed into for this long.
pub(crate) const IDLE: Duration = Duration::from_secs(5);
/// How often a queued line looks again for its session to be idle.
pub(crate) const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// How long a hook waits for the watcher, busy or starting, before it goes on without the line.
pub(crate) const PEEK: Duration = Duration::from_millis(300);
/// How often the point of contact and the orchestrators are looked at: a waiting plan reaches them within this, not
/// within the pull requests' minute.
pub(crate) const CONTACT_EVERY: Duration = Duration::from_secs(5);
/// How long the reader's unsent text may hold a line for the point of contact before the inbox asks about it.
pub const UNSENT_LIMIT: Duration = Duration::from_secs(3 * 60);

#[derive(Clone)]
pub struct Notify {
    server: Handle<NotifyServer>,
    /// Handed to the server at each start; one never started (`default`) resolves no forge.
    forges: Handle<Forges>,
    /// Local PRs, whose gates the merge check reads for a Local goal PR.
    local_prs: Handle<crate::local::prs::LocalPrs>,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            server: Handle::new(),
            forges: Handle::new(),
            local_prs: Handle::new(),
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Anvil's PR watcher is unavailable: {e}"))
}

impl Notify {
    /// Looks at every group's pull request every `every`; unsent text may hold a contact's line for `unsent_limit`.
    #[allow(clippy::too_many_arguments)]
    pub fn child_spec(
        &self,
        pool: SqlitePool,
        ledger: Ledger,
        pr: Handle<PrActor>,
        terminals: Terminals,
        goals: Goals,
        issues: Issues,
        inbox: Inbox,
        every: Duration,
        unsent_limit: Duration,
    ) -> ChildSpec {
        ChildSpec::worker(
            "notify",
            &self.server,
            (
                pool,
                ledger,
                pr,
                terminals,
                goals,
                issues,
                inbox,
                every,
                unsent_limit,
                self.forges.clone(),
                self.local_prs.clone(),
            ),
        )
    }

    /// The forges its server reads PRs, branches and CI jobs through.
    pub fn with_forges(mut self, forges: Handle<Forges>) -> Self {
        self.forges = forges;
        self
    }

    /// Local PRs, for the merge check of a Local goal PR.
    pub fn with_local_prs(mut self, local_prs: Handle<crate::local::prs::LocalPrs>) -> Self {
        self.local_prs = local_prs;
        self
    }

    /// Looks now, as the timer would: the events it recorded.
    pub async fn check(&self) -> Result<usize, AppError> {
        self.server.send(watch::Check).await.map_err(down)?
    }

    /// Has it look now, or once more after the look that runs: a merge Anvil made itself. Waits for nothing.
    pub fn look(&self) {
        self.server.cast(watch::Look).ok();
    }

    /// What waits for `session`, for its hooks (Claude Code's PostToolUse and Stop, pi's inbox extension), so a busy
    /// session hears it at its next tool call, not when its turn ends. Only a look: it stays waiting until `given`.
    /// Empty when nothing waits, the session may not be told, or the watcher is busy: a hook waits `PEEK` at most, and
    /// the line waits for the next hook or the idle flush.
    pub async fn peek(&self, session: &str) -> Vec<String> {
        self.server
            .send_timeout(watch::Peek(session.to_owned()), PEEK)
            .await
            .unwrap_or_default()
    }

    /// A group's next step was ticked by the reader or, `by_contact`, the point of contact: one fixed line for the
    /// group's `session`, typed whatever its toggle says, so a session waiting on the tick goes on. Never the reason.
    pub fn ticked(&self, session: &str, step: &str, by_contact: bool) {
        let who = if by_contact {
            "the point of contact"
        } else {
            "the reader"
        };
        let said = format!(
            "step {step} was ticked by {who}: group_status has its reason; go on with the next step"
        );
        self.server.cast(watch::Tell(session.to_owned(), said)).ok();
    }

    /// The hook handed `said` over: it is no longer typed (unless the flush typed it meanwhile).
    pub fn given(&self, session: &str, said: Vec<String>) {
        self.server
            .cast(watch::Given(session.to_owned(), said))
            .ok();
    }
}

pub mod watch {
    use super::*;

    pub struct Check;
    pub struct Peek(pub String);
    pub struct Given(pub String, pub Vec<String>);
    /// One line for a session, typed whatever its toggle says.
    pub struct Tell(pub String, pub String);
    /// Look now; nobody waits for it.
    pub struct Look;

    requests!(NotifyServer, Call {
        Check => Result<usize, AppError>, timeout = INFINITY;
        Peek => Vec<String>;
    });
    casts!(NotifyServer, Cast { Given, Tell, Look });
}

pub enum Info {
    Watch,
    /// A pass over the pull requests is over (`Err`: it stopped).
    Passed(Result<Box<Passed>, String>),
    Flush,
    /// The point of contact and the orchestrators: what waits on them.
    Contact,
}

pub struct NotifyServer {
    pool: SqlitePool,
    /// Where the PRs, branches and CI jobs it watches are read and rerun.
    forges: Handle<Forges>,
    ledger: Ledger,
    pr: Handle<PrActor>,
    terminals: Terminals,
    goals: Goals,
    /// For a known flake's occurrence, commented on its issue.
    issues: Issues,
    /// Where a red main's fix ticket is announced, for the reader to mark ready and queue.
    inbox: Inbox,
    every: Duration,
    unsent_limit: Duration,
    /// The points of contact whose held lines the inbox asks about, with their folder.
    asked: HashMap<String, String>,
    /// What each session is still to be told, waiting for it to be idle.
    pending: HashMap<String, Vec<String>>,
    /// Points of contact told of a waiting proposal: told whatever their own toggle says.
    contacts: HashSet<String>,
    /// The waiting proposals (`session:kind:n`) a point of contact was told of: each once while it waits.
    told_proposals: HashSet<String>,
    /// What each orchestrating session last saw of its repository's queue: the issues waiting (queued).
    orchestrated: HashMap<String, HashSet<String>>,
    /// What the next pass knows from the last one: its `conflicting` and `unchecked`.
    conflicting: HashMap<String, String>,
    unchecked: HashMap<String, String>,
    /// Who waits for the pass that runs now; `None` while none does.
    passing: Option<Vec<Counts>>,
    /// A look was asked for while it ran: a pass of its own follows, for whoever waits for it.
    next: Option<Vec<Counts>>,
    local_prs: Handle<crate::local::prs::LocalPrs>,
}

/// Who waits for a pass, and the events it recorded.
type Counts = ReplyTo<Result<usize, AppError>>;

/// One look at every group's pull request, its merge gates and the CI cards. It waits on the forge, so it runs off the
/// server's loop, which goes on answering hooks and typing lines; only one runs at a time.
struct Pass {
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    pr: Handle<PrActor>,
    terminals: Terminals,
    goals: Goals,
    issues: Issues,
    inbox: Inbox,
    local_prs: Handle<crate::local::prs::LocalPrs>,
    /// The checks this pass read, by repository and PR number: the cards read no PR twice.
    read: HashMap<(String, u64), GetChecksResponse>,
    /// The head each PR was unmergeable at in the last pass: a conflict is told at the second.
    conflicting: HashMap<String, String>,
    /// The head each PR listed no check at in the last pass: that it has no CI is told at the second.
    unchecked: HashMap<String, String>,
    /// What the sessions are to be told, for the loop.
    said: Vec<Said>,
    /// A hand-off was stored (`notify_handoffs`).
    stored: bool,
}

/// Lines for one session.
struct Said {
    session: String,
    lines: Vec<String>,
    /// It is told as a point of contact, whatever its toggle says.
    contact: bool,
}

/// A pass that ended: the events it recorded, and what it leaves the loop.
pub struct Passed {
    recorded: Result<usize, AppError>,
    said: Vec<Said>,
    stored: bool,
    conflicting: HashMap<String, String>,
    unchecked: HashMap<String, String>,
}

impl GenServer for NotifyServer {
    type Args = (
        SqlitePool,
        Ledger,
        Handle<PrActor>,
        Terminals,
        Goals,
        Issues,
        Inbox,
        Duration,
        Duration,
        Handle<Forges>,
        Handle<crate::local::prs::LocalPrs>,
    );
    type Call = watch::Call;
    type Cast = watch::Cast;
    type Info = Info;

    async fn init(
        (pool, ledger, pr, terminals, goals, issues, inbox, every, unsent_limit, forges, local_prs): Self::Args,
        me: &Ctx<Self>,
    ) -> Result<Self, String> {
        // Once now: what changed while Anvil was stopped.
        me.send_after(Duration::ZERO, Info::Watch);
        me.send_after(Duration::ZERO, Info::Contact);
        // What the last run hadn't handed over.
        me.send_after(Duration::ZERO, Info::Flush);
        // What each orchestrator was last told, so a restart says nothing new when nothing changed.
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT session_id, issues FROM notify_orchestrated")
                .fetch_all(&pool)
                .await
                .map_err(|e| format!("reading what the orchestrators were told: {e}"))?;
        let orchestrated: HashMap<String, HashSet<String>> = rows
            .into_iter()
            .map(|(s, issues)| (s, serde_json::from_str(&issues).unwrap_or_default()))
            .collect();
        Ok(Self {
            pool,
            forges,
            local_prs,
            ledger,
            pr,
            terminals,
            goals,
            issues,
            inbox,
            every,
            unsent_limit,
            asked: HashMap::new(),
            pending: HashMap::new(),
            contacts: HashSet::new(),
            told_proposals: HashSet::new(),
            orchestrated,
            conflicting: HashMap::new(),
            unchecked: HashMap::new(),
            passing: None,
            next: None,
        })
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Watch => {
                // One still under way looks at the same: the timer's next turn comes after it.
                if self.passing.is_none() {
                    self.pass(vec![], me);
                }
                me.send_after(self.every, Info::Watch);
            }
            Info::Passed(passed) => self.passed(passed, me).await,
            Info::Flush => self.flush(me).await,
            Info::Contact => {
                if let Err(e) = self.tell_contact(me).await {
                    eprintln!("anvil: telling the point of contact failed: {e:?}");
                }
                if let Err(e) = self.tell_orchestrators(me).await {
                    eprintln!("anvil: telling the orchestrators failed: {e:?}");
                }
                self.ask_about_unsent().await;
                me.send_after(CONTACT_EVERY, Info::Contact);
            }
        }
        Flow::Continue
    }
}

impl HandleCall<watch::Check> for NotifyServer {
    async fn handle_call(&mut self, _: watch::Check, me: &Ctx<Self>) -> Reply<Self, watch::Check> {
        let running = self.passing.is_some();
        if !running {
            self.pass(vec![], me);
        }
        Reply::hold(move |s: &mut Self, from| match &mut s.passing {
            Some(waiting) if !running => waiting.push(from),
            _ => s.next.get_or_insert_default().push(from),
        })
    }
}

impl HandleCall<watch::Peek> for NotifyServer {
    async fn handle_call(&mut self, m: watch::Peek, _: &Ctx<Self>) -> Reply<Self, watch::Peek> {
        let mut said = self.pending.get(&m.0).cloned().unwrap_or_default();
        // As `flush`: turned off since, told nothing.
        if !said.is_empty() && !self.contacts.contains(&m.0) && !self.told(&m.0).await {
            said.clear();
        }
        match self.hand_over().await {
            Ok(mut handed) => {
                let mine = handed.remove(&m.0).unwrap_or_default();
                said.extend(mine.into_iter().map(|(_, line)| line));
            }
            Err(e) => eprintln!("anvil: reading what waits for a session failed: {e:?}"),
        }
        Reply::now(said)
    }
}

impl HandleCast<watch::Given> for NotifyServer {
    async fn handle_cast(
        &mut self,
        watch::Given(session, said): watch::Given,
        _: &Ctx<Self>,
    ) -> Flow {
        // Only what the hook gave: lines queued since stay, and lines the flush typed meanwhile are gone already.
        if let Some(q) = self.pending.get_mut(&session) {
            let given = q.iter().zip(&said).take_while(|(a, b)| a == b).count();
            q.drain(..given);
            if q.is_empty() {
                self.pending.remove(&session);
            }
        }
        let told = async {
            let mine = self.hand_over().await?.remove(&session).unwrap_or_default();
            let ids: Vec<i64> = mine
                .into_iter()
                .filter(|(_, line)| said.contains(line))
                .map(|(id, _)| id)
                .collect();
            self.handed(&ids).await?;
            Ok::<_, AppError>(())
        };
        if let Err(e) = told.await {
            eprintln!("anvil: forgetting what a session was told failed: {e:?}");
        }
        Flow::Continue
    }
}

impl HandleCast<watch::Tell> for NotifyServer {
    async fn handle_cast(
        &mut self,
        watch::Tell(session, said): watch::Tell,
        me: &Ctx<Self>,
    ) -> Flow {
        self.contacts.insert(session.clone());
        self.pending.entry(session).or_default().push(said);
        me.send_after(Duration::ZERO, Info::Flush);
        Flow::Continue
    }
}

impl HandleCast<watch::Look> for NotifyServer {
    async fn handle_cast(&mut self, _: watch::Look, me: &Ctx<Self>) -> Flow {
        if self.passing.is_some() {
            self.next.get_or_insert_default();
        } else {
            self.pass(vec![], me);
        }
        Flow::Continue
    }
}

/// The one line a burst becomes.
pub(crate) fn line(said: &[String]) -> String {
    format!("[Anvil] {}.", said.join("; "))
}

/// The comment It's a Plan posts, as the reader, on a PR it links to issues: "Linked to an issue in <its name>:", then
/// one `- KEY-1` or `- [KEY-1](url)` per issue. With anything else in it, it is a person's.
fn is_link_comment(body: &str) -> bool {
    let mut lines = body.lines().map(str::trim).filter(|l| !l.is_empty());
    let head = lines.next().is_some_and(|l| {
        l.ends_with(':')
            && (l.starts_with("Linked to an issue in ") || l.starts_with("Linked to issues in "))
    });
    let issue = |l: &str| {
        let Some(item) = l.strip_prefix("- ") else {
            return false;
        };
        let key = match item.strip_prefix('[').and_then(|i| i.split_once("](")) {
            Some((key, url)) if url.ends_with(')') => key,
            _ => item,
        };
        !item.contains(char::is_whitespace)
            && key.rsplit_once('-').is_some_and(|(project, n)| {
                !project.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
            })
    };
    let mut issues = lines.peekable();
    head && issues.peek().is_some() && issues.all(issue)
}

/// What changed on a goal's pull request: a `pr_event`'s kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrChange {
    /// CI finished on a head.
    Ci,
    /// CI finished again on a head that had finished before.
    Rerun,
    /// The AI review finished.
    Review,
    /// A comment that isn't the goal's own session's.
    Comment,
    /// Its base moved so that it no longer merges.
    Conflict,
    Merged,
    Closed,
}

impl PrChange {
    const ALL: [PrChange; 7] = [
        PrChange::Ci,
        PrChange::Rerun,
        PrChange::Review,
        PrChange::Comment,
        PrChange::Conflict,
        PrChange::Merged,
        PrChange::Closed,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PrChange::Ci => "ci",
            PrChange::Rerun => "rerun",
            PrChange::Review => "review",
            PrChange::Comment => "comment",
            PrChange::Conflict => "conflict",
            PrChange::Merged => "merged",
            PrChange::Closed => "closed",
        }
    }

    pub(crate) fn parse(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == kind)
    }
}

/// A group with a pull request that isn't done; or one the goal page saw merge before the watcher did, so its history
/// still gets the merge (a group merged before it had any history isn't looked at again).
#[derive(sqlx::FromRow)]
struct Watched {
    goal_id: String,
    n: i64,
    pr_number: i64,
    pr_url: String,
    session_id: Option<String>,
    /// The goal's own session, which built its groups.
    goal_session: String,
    /// The goal's repository.
    cwd: String,
}

/// What the ledger already says about a group's pull request.
#[derive(Default)]
struct Seen {
    /// The last finished CI's key, and every head that had one.
    ci: Option<String>,
    heads: Vec<String>,
    review_ms: i64,
    ended: bool,
    /// Of the whole pull request, which the goal's groups share: a group that closes later says none of it again.
    pr: SeenPr,
}

#[derive(Default)]
struct SeenPr {
    ci: HashSet<String>,
    review_ms: i64,
    /// The comments at the last one recorded, without the goal's own.
    comments: u64,
    /// How many of those were a tracker's link comments; none for a count recorded before Anvil told them apart.
    links: Option<u64>,
    /// Each conflict's head and base.
    conflicts: HashSet<(String, String)>,
}

/// Hand-offs as a point of contact is told them, each with its id.
type Lines = Vec<(i64, String)>;

/// A stored hand-off: what a goal's work session, or its point of contact, is still to be told.
#[derive(sqlx::FromRow)]
struct HandOff {
    id: i64,
    session_id: String,
    repo: String,
    said: String,
    wakes: String,
}

impl HandOff {
    /// As the point of contact is told it.
    fn line(&self) -> String {
        let (said, session) = (&self.said, &self.session_id);
        let report = "report it in the Orchestration thread";
        if self.wakes.is_empty() {
            return format!("{said}: {report}");
        }
        format!(
            "{said}: {report}, then wake work session {session} with inbox_send (tags: {session})"
        )
    }
}

/// One change, as recorded and as typed.
struct Found {
    kind: PrChange,
    to: Value,
    said: String,
    /// The goal's work session has something to do about it, and no other group of the goal said it before.
    wakes: bool,
    /// CI's end, told to a point of contact that wakes the session in the reader's place, passed or failed.
    reports: bool,
}

impl NotifyServer {
    /// Starts a pass off the loop (`Info::Passed` brings it back), for `waiting`.
    fn pass(&mut self, waiting: Vec<Counts>, me: &Ctx<Self>) {
        let pass = Pass {
            pool: self.pool.clone(),
            forges: self.forges.clone(),
            ledger: self.ledger.clone(),
            pr: self.pr.clone(),
            terminals: self.terminals.clone(),
            goals: self.goals.clone(),
            issues: self.issues.clone(),
            inbox: self.inbox.clone(),
            local_prs: self.local_prs.clone(),
            read: HashMap::new(),
            conflicting: std::mem::take(&mut self.conflicting),
            unchecked: std::mem::take(&mut self.unchecked),
            said: vec![],
            stored: false,
        };
        self.passing = Some(waiting);
        me.monitor(tokio::spawn(pass.run()), |got| {
            Info::Passed(got.map(Box::new).map_err(|e| e.to_string()))
        });
    }

    /// A pass is over: its lines are queued for their sessions, whoever waits is answered, and the next one starts when
    /// someone asked for it meanwhile.
    async fn passed(&mut self, passed: Result<Box<Passed>, String>, me: &Ctx<Self>) {
        let recorded = match passed {
            Ok(p) => {
                (self.conflicting, self.unchecked) = (p.conflicting, p.unchecked);
                for Said {
                    session,
                    lines,
                    contact,
                } in p.said
                {
                    if contact {
                        self.contacts.insert(session.clone());
                    } else if !self.told(&session).await {
                        continue;
                    }
                    self.pending.entry(session).or_default().extend(lines);
                    me.send_after(Duration::ZERO, Info::Flush);
                }
                if p.stored {
                    if let Err(e) = self.hand_over().await {
                        eprintln!(
                            "anvil: handing over what changed on a pull request failed: {e:?}"
                        );
                    }
                    me.send_after(Duration::ZERO, Info::Flush);
                }
                p.recorded
            }
            Err(e) => Err(AppError::Precondition(format!("The look stopped: {e}"))),
        };
        if let Err(e) = self.tell_contact(me).await {
            eprintln!("anvil: telling the point of contact what waits failed: {e:?}");
        }
        if let Err(e) = &recorded {
            eprintln!("anvil: watching the groups' pull requests failed: {e:?}");
        }
        let failed = recorded.as_ref().err().map(|e| format!("{e:?}"));
        for from in self.passing.take().unwrap_or_default() {
            from.reply(match &failed {
                Some(e) => Err(AppError::Precondition(e.clone())),
                None => Ok(recorded.as_ref().copied().unwrap_or_default()),
            });
        }
        if let Some(next) = self.next.take() {
            self.pass(next, me);
        }
    }

    /// The stored hand-offs (`notify_handoffs`), each given its receiver now: a session that ended is told nothing, and one
    /// is woken for what it must act on. An unattended one's repository may have a running point of contact that answers
    /// everything: it is told instead, CI that passed too, and wakes the session itself. Those stay stored until told; they
    /// are the answer, as each contact's lines with their ids.
    async fn hand_over(&self) -> Result<HashMap<String, Lines>, AppError> {
        let rows: Vec<HandOff> = sqlx::query_as(
            "SELECT id, session_id, repo, said, wakes FROM notify_handoffs ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut contacts: HashMap<String, Lines> = HashMap::new();
        for (i, h) in rows.into_iter().enumerate() {
            if i == 0 {
                // Asks the helper what runs now: right after a restart no contact is listed yet.
                self.terminals.activity(&h.session_id).await;
            }
            if self.terminals.purpose_live(&h.session_id).await? {
                if let Some(contact) = self.contact_for(&h).await? {
                    contacts.entry(contact).or_default().push((h.id, h.line()));
                    continue;
                }
                if !h.wakes.is_empty() {
                    match self.terminals.wake(&h.session_id, &h.wakes).await {
                        Ok(()) => {}
                        // Its folder is gone: no later try helps. Any other failure leaves the hand-off stored.
                        Err(e @ AppError::Invalid(_)) => {
                            eprintln!("anvil: waking session {} failed: {e:?}", h.session_id);
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            self.handed(&[h.id]).await?;
        }
        Ok(contacts)
    }

    /// The running point of contact that answers everything, for an unattended session.
    async fn contact_for(&self, h: &HandOff) -> Result<Option<String>, AppError> {
        Ok(match self.terminals.driver(&h.session_id).await? {
            Some(Driver::Unattended) => crate::actors::contact(&self.pool)
                .await?
                .filter(|c| c.decides)
                .and_then(|c| self.terminals.repo_session(&h.repo, c.kind)),
            Some(Driver::Steered) | None => None,
        })
    }

    /// Told: these hand-offs are over.
    async fn handed(&self, ids: &[i64]) -> Result<(), sqlx::Error> {
        for id in ids {
            sqlx::query("DELETE FROM notify_handoffs WHERE id = ?")
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// A proposal waiting on the reader, in a repository whose point of contact answers everything (Settings ›
    /// Terminals): one fixed line to the contact, once, so it decides in the reader's place. No proposal text is typed.
    async fn tell_contact(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        let Some(c) = crate::actors::contact(&self.pool)
            .await?
            .filter(|c| c.decides)
        else {
            return Ok(());
        };
        let proposals = self.issues.watch().borrow().proposals.clone();
        let sessions = self.terminals.watch().borrow().sessions.clone();
        use crate::local::proposals::{ProposalKind, readers_alone};
        // A proposal is one session's stage and number: a goal setup numbers each stage from 1, so its facts follow
        // its interview as n = 1 again. A key is kept only while its proposal waits.
        let key = |p: &crate::proto::anvil::v1::Proposal| {
            let kind = ProposalKind::of(p).map_or("", ProposalKind::as_str);
            format!("{}:{kind}:{}", p.session_id, p.n)
        };
        let waiting: HashSet<String> = proposals.iter().map(key).collect();
        self.told_proposals.retain(|k| waiting.contains(k));
        // What the reader alone decides (a goal's setup, a plan that changes its facts) is not the
        // contact's: `readers_alone` is the one line, shared with the contact's `decide` and the work queue.
        for p in proposals.iter().filter(|p| !readers_alone(p)) {
            let key = key(p);
            let Some(s) = sessions.iter().find(|s| s.id == p.session_id) else {
                continue;
            };
            let Some(contact) = self.terminals.repo_session(&s.repo, c.kind) else {
                continue;
            };
            // Its own proposal waits for the reader, and a key is told once while it waits.
            if contact == p.session_id || !self.told_proposals.insert(key) {
                continue;
            }
            let kind = match ProposalKind::of(p) {
                Some(ProposalKind::Draft) => "a group's plan",
                Some(ProposalKind::Verify) => "a step's verify correction",
                Some(
                    ProposalKind::Issue
                    | ProposalKind::Interview
                    | ProposalKind::Facts
                    | ProposalKind::Plan,
                )
                | None => "an issue proposal",
            };
            self.contacts.insert(contact.clone());
            self.pending.entry(contact).or_default().push(format!(
                "{kind} waits on you in session {0}: read it with inbox_read (proposal {0}) and decide it with decide",
                p.session_id
            ));
            me.send_after(Duration::ZERO, Info::Flush);
        }
        Ok(())
    }

    /// A point of contact whose unsent text has held a line for `unsent_limit`: one notice asks the reader to send or
    /// clear it, closed once no line waits. One that fails is tried again at the next look and holds up no other.
    async fn ask_about_unsent(&mut self) {
        let mut held = self.terminals.watch().borrow().sessions.clone();
        held.retain(|s| s.held_since_ms != 0);
        let over: Vec<(String, String)> = self
            .asked
            .iter()
            .filter(|(id, _)| !held.iter().any(|s| s.id == **id))
            .map(|(id, folder)| (id.clone(), folder.clone()))
            .collect();
        for (id, folder) in over {
            let settles = Settles::Prompt(id.clone());
            let closed = self.inbox.settled(&folder, settles).await;
            if let Err(e) = &closed {
                eprintln!("anvil: closing the notice about unsent text in {folder} failed: {e:?}");
            }
            // Its folder gone, no later try helps: the notice closes at Anvil's next start.
            if closed.is_ok() || !Path::new(&folder).is_dir() {
                self.asked.remove(&id);
            }
        }
        for s in held {
            if self.asked.contains_key(&s.id)
                || s.folder_gone
                || now_ms() - s.held_since_ms < self.unsent_limit.as_millis() as i64
            {
                continue;
            }
            match self.terminals.contact(&s.cwd).await {
                Ok((Some(contact), _)) if contact == s.id => {}
                Ok(_) => continue,
                Err(e) => {
                    eprintln!("anvil: reading the point of contact failed: {e:?}");
                    continue;
                }
            }
            let body = "Anvil's messages to the repository session wait: its prompt holds text you haven't sent. Send \
                        it or clear it (Ctrl-C). It can look empty: text you deleted counts until then.";
            let posted = self
                .inbox
                .notice(
                    &s.cwd,
                    Settles::Prompt(s.id.clone()),
                    true,
                    "Anvil's messages wait",
                    body.to_owned(),
                    vec![],
                )
                .await;
            match posted {
                Ok(_) => {
                    self.asked.insert(s.id, s.cwd);
                }
                Err(e) => eprintln!(
                    "anvil: asking about the unsent text in {} failed: {e:?}",
                    s.cwd
                ),
            }
        }
    }

    /// Each orchestrating session (Orchestrate switch on, its queue started), told one fixed line when its turn comes:
    /// first when the switch goes on or its queue starts again, then whenever an issue leaves its queue. Its own queueing
    /// wakes it for nothing.
    async fn tell_orchestrators(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        let list = self.goals.watch_work().borrow().clone();
        let sessions = self.terminals.watch().borrow().sessions.clone();
        let on: HashSet<&str> = orchestrating(&list)
            .map(|o| o.session_id.as_str())
            .collect();
        let off: Vec<String> = self
            .orchestrated
            .keys()
            .filter(|s| !on.contains(s.as_str()))
            .cloned()
            .collect();
        for s in off {
            self.orchestrated.remove(&s);
            sqlx::query("DELETE FROM notify_orchestrated WHERE session_id = ?")
                .bind(&s)
                .execute(&self.pool)
                .await?;
        }
        for o in orchestrating(&list) {
            let Some(kind) = sessions
                .iter()
                .find(|s| s.id == o.session_id)
                .and_then(|s| anvil_core::local::terminal::Kind::parse(&s.kind))
            else {
                continue;
            };
            let mine = || {
                list.repositories
                    .iter()
                    .filter(|r| crate::local::terminals::same_folder(&r.cwd, &o.cwd))
            };
            // Only waiting items: one that starts leaves the set, so the orchestrator hears of it and tops the queue up.
            let now: HashSet<String> = mine()
                .flat_map(|r| r.items.iter())
                .filter(|i| i.state.as_known().unwrap_or_default() == WorkState::WORK_STATE_QUEUED)
                .map(|i| i.issue_id.clone())
                .collect();
            let open: u32 = mine().map(|r| r.open_prs).sum();
            let before = self.orchestrated.insert(o.session_id.clone(), now.clone());
            if before.as_ref() != Some(&now) {
                let mut issues: Vec<&String> = now.iter().collect();
                issues.sort();
                sqlx::query(
                    "INSERT INTO notify_orchestrated (session_id, issues) VALUES (?, ?) \
                     ON CONFLICT(session_id) DO UPDATE SET issues = excluded.issues",
                )
                .bind(&o.session_id)
                .bind(json!(issues).to_string())
                .execute(&self.pool)
                .await?;
            }
            let said = match before {
                None => format!(
                    "Orchestrate is on: you keep this repository's work queue filled and field its questions, as {} \
                     says. {} waiting, {open} of {OPEN_PR_LIMIT} PRs open",
                    self.terminals
                        .cli()
                        .skill_file(kind, "orchestrator")
                        .display(),
                    now.len()
                ),
                Some(before) => {
                    let gone = before.difference(&now).count();
                    if gone == 0 {
                        continue;
                    }
                    if now.len() < 3 {
                        format!(
                            "{gone} issue(s) started or left the work queue, {} waiting: fill it to 3 (queue_list, \
                             then queue_add)",
                            now.len()
                        )
                    } else {
                        format!(
                            "{gone} issue(s) started or left the work queue, {} waiting",
                            now.len()
                        )
                    }
                }
            };
            self.contacts.insert(o.session_id.clone());
            self.pending
                .entry(o.session_id.clone())
                .or_default()
                .push(said);
            me.send_after(Duration::ZERO, Info::Flush);
        }
        Ok(())
    }

    /// A live repository session with its toggle on.
    async fn told(&self, session: &str) -> bool {
        let on: Option<(String, bool)> =
            sqlx::query_as("SELECT purpose, notify FROM terminals WHERE id = ?")
                .bind(session)
                .fetch_optional(&self.pool)
                .await
                .ok()
                .flatten();
        on.is_some_and(|(purpose, notify)| {
            Purpose::parse(&purpose) == Some(Purpose::Repo) && notify
        }) && self.terminals.running(session).await
    }

    /// Types each waiting session's line once it is idle; a session that ended is told nothing.
    async fn flush(&mut self, me: &Ctx<Self>) {
        let now = now_ms();
        // Each session's own lines, then the hand-offs it is told as a point of contact, which stay stored until typed.
        let mut waiting: HashMap<String, (Vec<String>, Lines)> = std::mem::take(&mut self.pending)
            .into_iter()
            .map(|(session, said)| (session, (said, vec![])))
            .collect();
        // Some hand-offs still wait: the next flush tries again.
        let mut stored = false;
        match self.hand_over().await {
            Ok(handed) => {
                for (contact, lines) in handed {
                    self.contacts.insert(contact.clone());
                    waiting.entry(contact).or_default().1 = lines;
                }
            }
            Err(e) => {
                eprintln!("anvil: handing over what changed on a pull request failed: {e:?}");
                stored = true;
            }
        }
        let mut left = HashMap::new();
        for (session, (said, handed)) in waiting {
            let Some(a) = self.terminals.activity(&session).await else {
                // Ended: the next flush finds the hand-offs another receiver.
                stored |= !handed.is_empty();
                continue;
            };
            // Turned off (or no longer a live repository session) since: told nothing. A point of contact is told what
            // waits whatever its toggle says.
            if !self.contacts.contains(&session) && !self.told(&session).await {
                continue;
            }
            let last = a.last_output.max(a.last_input).unwrap_or_default();
            let idle = now - last >= IDLE.as_millis() as i64;
            let all: Vec<String> = said
                .iter()
                .chain(handed.iter().map(|(_, line)| line))
                .cloned()
                .collect();
            let typed = match idle {
                true => self.terminals.type_line(&session, &line(&all)).await,
                false => TypeOutcome::Waiting,
            };
            match typed {
                TypeOutcome::Typed => {
                    let ids: Vec<i64> = handed.iter().map(|(id, _)| *id).collect();
                    if let Err(e) = self.handed(&ids).await {
                        eprintln!("anvil: forgetting what a session was told failed: {e:?}");
                    }
                }
                TypeOutcome::Gone => stored |= !handed.is_empty(),
                // Busy, or the reader has unsent text in the prompt: the next flush tries again.
                TypeOutcome::Waiting => {
                    stored |= !handed.is_empty();
                    if !said.is_empty() {
                        left.insert(session, said);
                    }
                }
            }
        }
        if stored || !left.is_empty() {
            self.pending = left;
            me.send_after(FLUSH_EVERY, Info::Flush);
        }
    }
}

impl Pass {
    async fn run(mut self) -> Passed {
        #[cfg(test)]
        assert!(!tests::PANICS.take(), "a bug in the look");
        let recorded = self.check().await;
        Passed {
            recorded,
            said: self.said,
            stored: self.stored,
            conflicting: self.conflicting,
            unchecked: self.unchecked,
        }
    }

    async fn check(&mut self) -> Result<usize, AppError> {
        let groups: Vec<Watched> = sqlx::query_as(
            "SELECT gg.goal_id, gg.n, gg.pr_number, gg.pr_url, gg.session_id, \
             COALESCE(g.session_id, '') AS goal_session, g.cwd FROM goal_groups gg \
             JOIN goals g ON g.id = gg.goal_id WHERE gg.pr_number IS NOT NULL AND (gg.state = 'closed' \
             OR gg.state = 'done' AND gg.done_by = 'merge' AND EXISTS (SELECT 1 FROM events e \
               WHERE e.subject = 'goal' AND e.subject_id = gg.goal_id AND e.action = 'pr_event' \
               AND json_extract(e.to_json, '$.group') = gg.n)) \
             ORDER BY gg.goal_id, gg.n DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut recorded = 0;
        // Groups share their goal's PR: its comments and conflicts are the last closed group's to record.
        let mut shared = HashSet::new();
        let mut goals: Vec<(String, String)> = vec![];
        for g in groups {
            if goals.last().is_none_or(|(id, _)| *id != g.goal_id) {
                goals.push((g.goal_id.clone(), g.goal_session.clone()));
            }
            let seen = self.seen(&g).await?;
            if seen.ended {
                continue;
            }
            let last = shared.insert(g.pr_url.clone());
            let found = match self.look(&g, &seen, last).await {
                Ok(f) => f,
                // One unreadable PR (Forgejo down, a renamed repository) doesn't hold up the others.
                Err(e) => {
                    eprintln!("anvil: reading {}'s checks failed: {e:?}", g.pr_url);
                    continue;
                }
            };
            if found.is_empty() {
                continue;
            }
            // A Local PR's events are Anvil's own.
            let by = if crate::forge::local::parse_pr_url(&g.pr_url).is_some() {
                Actor::System("anvil")
            } else {
                Actor::System("forgejo")
            };
            // Only a live work session takes its goal's changes: an ended one leaves them to the group's own session.
            let work = self
                .terminals
                .purpose_session_state(&g.goal_session)
                .await?;
            let work = work.is_some_and(|(p, state)| p == Purpose::Work && state.live());
            let join = |keep: fn(&Found) -> bool| -> Vec<String> {
                found
                    .iter()
                    .filter(|f| keep(f))
                    .map(|f| f.said.clone())
                    .collect()
            };
            // A finished one of a stack is looked at when its session has time for it. Kept before the event is recorded:
            // a crash in between says it twice rather than never.
            let mut wakes = join(|f| f.wakes);
            if work && !wakes.is_empty() {
                let said = wakes.join("; ");
                match self.goals.owes_look(&g.goal_id, g.pr_number, &said).await {
                    Ok(true) => wakes.clear(),
                    Ok(false) => {}
                    Err(e) => {
                        eprintln!("anvil: keeping what {} needs failed: {e:?}", g.pr_url);
                        continue;
                    }
                }
            }
            let mut tx = crate::begin(&self.pool).await?;
            if work && found.iter().any(|f| f.wakes || f.reports) {
                sqlx::query(
                    "INSERT INTO notify_handoffs (session_id, repo, said, wakes) VALUES (?, ?, ?, ?)",
                )
                .bind(&g.goal_session)
                .bind(&g.cwd)
                .bind(join(|f| f.wakes || f.reports).join("; "))
                .bind(if wakes.is_empty() { String::new() } else { line(&wakes) })
                .execute(&mut *tx)
                .await?;
                self.stored = true;
            }
            for f in &found {
                let change = Change {
                    subject: Subject::Goal,
                    id: &g.goal_id,
                    action: "pr_event",
                    from: Value::Null,
                    to: f.to.clone(),
                };
                ledger::record(&mut tx, &by, change).await?;
            }
            self.ledger.commit(tx).await?;
            recorded += found.len();
            if found.iter().any(|f| f.kind == PrChange::Merged) {
                // Marks the group done by its merge, as opening the goal page does.
                if let Err(e) = self.goals.checked(&g.goal_id).await {
                    eprintln!("anvil: marking {}'s merged group failed: {e:?}", g.goal_id);
                }
            }
            if !work && let Some(session) = &g.session_id {
                self.said.push(Said {
                    session: session.clone(),
                    lines: found.into_iter().map(|f| f.said).collect(),
                    contact: false,
                });
            }
        }
        for (goal, session) in goals {
            let woken = match self.goals.next_look(&goal, true).await {
                Ok(Some(said)) => {
                    let said = said.replace('\n', " ");
                    self.terminals
                        .wake(&session, &format!("[Anvil] {said}"))
                        .await
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = woken {
                eprintln!(
                    "anvil: having goal {goal}'s session look at a pull request failed: {e:?}"
                );
            }
        }
        let (forges, pr, issues) = (&self.forges, &self.pr, &self.issues);
        if let Err(e) = self.goals.look_at_waits(forges, pr, issues).await {
            eprintln!("anvil: looking at what the groups' steps wait for failed: {e:?}");
        }
        // A linked PR merged on a forge closes its issue here, without its page open.
        if let Err(e) = self.issues.check_open_links().await {
            eprintln!("anvil: checking the issues' linked PRs failed: {e:?}");
        }
        if let Err(e) = self.tell_mergeable().await {
            eprintln!("anvil: telling the point of contact what it may merge failed: {e:?}");
        }
        // Red CI as inbox cards (not counted: `recorded` is the PRs' history); a failure here leaves that history.
        if let Err(e) = self.cards().await {
            eprintln!("anvil: reading CI for the inbox failed: {e:?}");
        }
        Ok(recorded)
    }

    /// A queued item's PR that passes every merge gate (`merge::check`): one fixed line to the repository's point of
    /// contact, once per head (kept in the ledger, so a restart doesn't repeat it). `merge_candidates` alone says when
    /// the contact merges.
    async fn tell_mergeable(&mut self) -> Result<(), AppError> {
        for issue in self.goals.merge_candidates().await? {
            let ready = match crate::local::merge::check(
                &self.pool,
                &self.forges,
                &self.goals,
                &self.pr,
                &self.local_prs,
                &issue,
            )
            .await
            {
                Ok(r) => r,
                // A gate holds it: nothing to say yet.
                Err(AppError::Precondition(_) | AppError::Invalid(_)) => continue,
                Err(e) => return Err(e),
            };
            let (Some(contact), _) = self.terminals.contact(&ready.target.cwd).await? else {
                continue;
            };
            let said: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM events WHERE subject = 'goal' AND subject_id = ? \
                 AND action = 'merge_ready' AND json_extract(to_json, '$.head') = ?)",
            )
            .bind(&ready.target.goal_id)
            .bind(&ready.head)
            .fetch_one(&self.pool)
            .await?;
            if said {
                continue;
            }
            let mut tx = crate::begin(&self.pool).await?;
            let change = Change {
                subject: Subject::Goal,
                id: &ready.target.goal_id,
                action: "merge_ready",
                from: Value::Null,
                to: json!({ "head": ready.head, "issue": issue, "pr": ready.target.number }),
            };
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            self.ledger.commit(tx).await?;
            let line = format!(
                "#{} passes every merge gate at {}: merge it with merge_pr (issue {issue}) if nothing else holds it",
                ready.target.number,
                &ready.head[..ready.head.len().min(10)]
            );
            self.said.push(Said {
                session: contact,
                lines: vec![line],
                contact: true,
            });
        }
        Ok(())
    }

    async fn seen(&self, g: &Watched) -> Result<Seen, AppError> {
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT to_json FROM events WHERE subject = 'goal' AND subject_id = ? \
             AND action = 'pr_event' AND json_extract(to_json, '$.pr') = ? ORDER BY id",
        )
        .bind(&g.goal_id)
        .bind(g.pr_number)
        .fetch_all(&self.pool)
        .await?;
        let mut seen = Seen::default();
        for e in events {
            let e: Value = serde_json::from_str(&e).unwrap_or_default();
            let mine = e["group"] == g.n;
            let text = |k: &str| e[k].as_str().unwrap_or_default().to_owned();
            match PrChange::parse(e["kind"].as_str().unwrap_or_default()) {
                Some(PrChange::Ci | PrChange::Rerun) => {
                    seen.pr.ci.insert(text("key"));
                    if mine {
                        seen.ci = Some(text("key"));
                        seen.heads.push(text("sha"));
                    }
                }
                Some(PrChange::Review) => {
                    let ms = e["written_ms"].as_i64().unwrap_or_default();
                    seen.pr.review_ms = seen.pr.review_ms.max(ms);
                    if mine {
                        seen.review_ms = ms;
                    }
                }
                Some(PrChange::Comment) => {
                    seen.pr.comments = e["count"].as_u64().unwrap_or_default();
                    seen.pr.links = e["links"].as_u64();
                }
                Some(PrChange::Conflict) => {
                    seen.pr.conflicts.insert((text("sha"), text("base")));
                }
                Some(PrChange::Merged | PrChange::Closed) => seen.ended |= mine,
                None => {}
            }
        }
        Ok(seen)
    }

    /// The goal's own comments on its PR (`pr_comment`, less those its forge refused), which the forge counts too.
    async fn own_comments(&self, g: &Watched) -> Result<u64, AppError> {
        let own: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(CASE action WHEN 'pr_comment' THEN 1 ELSE -1 END), 0) FROM events \
             WHERE subject = 'goal' AND subject_id = ? AND action IN ('pr_comment', 'pr_comment_refused') \
             AND json_extract(to_json, '$.pr') = ?",
        )
        .bind(&g.goal_id)
        .bind(g.pr_number)
        .fetch_one(&self.pool)
        .await?;
        Ok(u64::try_from(own).unwrap_or_default())
    }

    /// What changed since `seen`: the PR's state, its CI, its AI review and, for its goal's `last` closed group, its
    /// comments and conflicts.
    async fn look(&mut self, g: &Watched, seen: &Seen, last: bool) -> Result<Vec<Found>, AppError> {
        let mut found = vec![];
        let n = g.pr_number;
        let base = json!({ "group": g.n, "pr": n });
        let with = |extra: Value| {
            let mut v = base.clone();
            if let (Some(v), Value::Object(extra)) = (v.as_object_mut(), extra) {
                v.extend(extra);
            }
            v
        };
        // A review is Anvil's own record: no network.
        let review: Option<(i64, String)> =
            sqlx::query_as("SELECT written_ms, summary FROM ai_reviews WHERE pr = ?")
                .bind(&g.pr_url)
                .fetch_optional(&self.pool)
                .await?;
        if let Some((ms, summary)) = review.filter(|(ms, _)| *ms > seen.review_ms) {
            let summary: Value = serde_json::from_str(&summary).unwrap_or_default();
            let findings = ["important", "nit", "pre_existing"]
                .iter()
                .any(|k| summary[k].as_u64().is_some_and(|c| c > 0));
            found.push(Found {
                kind: PrChange::Review,
                to: with(json!({ "kind": PrChange::Review.as_str(), "written_ms": ms })),
                said: format!("#{n}: the AI review finished (review_findings {n})"),
                wakes: findings && ms > seen.pr.review_ms,
                reports: findings && ms > seen.pr.review_ms,
            });
        }
        // The PR is read where its url says; a Forgejo one is skipped quietly while signed out.
        let repo = match crate::local::issues::stored_pr(&self.forges, &g.pr_url).await? {
            crate::local::issues::StoredPr::Found(home, _) => home.key(),
            crate::local::issues::StoredPr::SignedOut => return Ok(found),
        };
        let forge = forge_for(&self.forges, &repo).await?;
        let pr = forge
            .pull(&repo, n as u64, Role::Author)
            .await
            .map_err(|e| AppError::Precondition(format!("{e:?}")))?;
        let got = self
            .pr
            .send(GetChecks {
                repo: repo.clone(),
                number: n as u64,
                // The head `pull` just read: GetChecks would read the PR again for an empty sha.
                sha: pr.head_sha.clone(),
            })
            .await
            .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??;
        self.read.insert((repo.clone(), n as u64), got.clone());
        // Checks all skipped (a `WIP:` title's) are no result.
        let decided = got
            .checks
            .iter()
            .any(|c| matches!(c.group.as_str(), "passed" | "attention"));
        if got.running == 0 && decided {
            let mut parts: Vec<String> = got
                .checks
                .iter()
                .map(|c| format!("{}:{}:{}", c.id, c.attempt, c.group))
                .collect();
            parts.sort();
            let key = format!("{}|{}", got.head_sha, parts.join(","));
            if seen.ci.as_deref() != Some(key.as_str()) {
                let rerun = seen.heads.contains(&got.head_sha);
                let failed = got.attention > 0;
                // The failing check's name goes into the history only, never into what is typed.
                let check = got
                    .checks
                    .iter()
                    .find(|c| c.group == "attention")
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                let result = if failed { "failed" } else { "passed" };
                let kind = if rerun { PrChange::Rerun } else { PrChange::Ci };
                found.push(Found {
                    kind,
                    wakes: failed && !seen.pr.ci.contains(&key),
                    reports: !seen.pr.ci.contains(&key),
                    to: with(json!({ "kind": kind.as_str(), "sha": got.head_sha, "key": key, "result": result, "check": check })),
                    said: format!(
                        "#{n}: CI {}{result} (ci_status {n})",
                        if rerun { "ran again and " } else { "" }
                    ),
                });
            }
        }
        if pr.merged {
            found.push(Found {
                kind: PrChange::Merged,
                to: with(json!({ "kind": PrChange::Merged.as_str() })),
                said: format!("#{n} merged"),
                wakes: false,
                reports: false,
            });
            return Ok(found);
        }
        if pr.state == PrState::Closed {
            // Its forge closed it with the merged branch below, and the goal's sync opens it again; or the ones above it
            // wait for its reopening.
            let got = self.goals.checked(&g.goal_id).await?;
            if got
                .groups
                .iter()
                .any(|x| i64::from(x.n) == g.n && (x.pr_open || x.pr_closed))
            {
                return Ok(found);
            }
            found.push(Found {
                kind: PrChange::Closed,
                to: with(json!({ "kind": PrChange::Closed.as_str() })),
                said: format!("#{n} was closed without merging"),
                wakes: false,
                reports: false,
            });
            return Ok(found);
        }
        if !last {
            return Ok(found);
        }
        // Said at every look, so one that failed is said again; the goals actor tells the reader once.
        if !pr.is_draft {
            let told = match self.ci_end(g, &got).await {
                Ok(Some(ci)) => {
                    self.goals
                        .ci_ended(&g.goal_id, g.n, &got.head_sha, ci)
                        .await
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = told {
                eprintln!("anvil: telling that {} is ready failed: {e:?}", g.pr_url);
            }
        }
        let all = pr.comment_count.unwrap_or(0) + pr.review_comment_count.unwrap_or(0);
        // Read after the PR: each own comment is recorded before it is posted, so every one the PR counts is known here.
        let comments = all.saturating_sub(self.own_comments(g).await?);
        if comments > seen.pr.comments {
            let links = forge
                .summary_sources(&repo, n as u64)
                .await
                .map_err(|e| AppError::Precondition(format!("{e:?}")))?
                .timeline
                .iter()
                .filter(|c| c["type"] == "comment")
                .filter(|c| c["body"].as_str().is_some_and(is_link_comment))
                .count() as u64;
            // An old count is taken to have the links in: a comment told twice beats one never told.
            let told = seen
                .pr
                .comments
                .saturating_sub(seen.pr.links.unwrap_or(links));
            if comments.saturating_sub(links) > told {
                found.push(Found {
                    kind: PrChange::Comment,
                    to: with(json!({ "kind": PrChange::Comment.as_str(), "count": comments, "links": links })),
                    said: format!("#{n} has a new comment (pr_comments {n})"),
                    wakes: true,
                    reports: true,
                });
            }
        }
        // Forgejo calls a draft unmergeable, and any PR while it still checks: only a second look at the same head counts.
        if pr.is_draft || pr.mergeable != Some(false) {
            self.conflicting.remove(&g.pr_url);
            return Ok(found);
        }
        let before = self
            .conflicting
            .insert(g.pr_url.clone(), pr.head_sha.clone());
        let at = (pr.head_sha, pr.base_sha);
        if before.as_ref() == Some(&at.0) && !seen.pr.conflicts.contains(&at) {
            found.push(Found {
                kind: PrChange::Conflict,
                to: with(json!({ "kind": PrChange::Conflict.as_str(), "sha": at.0, "base": at.1 })),
                said: format!(
                    "#{n} conflicts with {}: merge it into the branch and resolve",
                    pr.base_branch
                ),
                wakes: true,
                reports: true,
            });
        }
        Ok(found)
    }

    /// Whether the PR's CI passed, or none runs on it. None while it is to come, runs, was skipped (`WIP:`) or is red.
    async fn ci_end(
        &mut self,
        g: &Watched,
        got: &GetChecksResponse,
    ) -> Result<Option<CiEnd>, AppError> {
        let passed = got.checks.iter().any(|c| c.group == "passed");
        // A Local PR's own gate knows what the listed jobs don't say: a job still to start, one with no image here, a
        // run Docker being down holds.
        if let Some((repo, number)) = crate::forge::local::parse_pr_url(&g.pr_url) {
            let gates = crate::local::prs::Gates {
                repo,
                number,
                contact_merges: false,
            };
            let gates = self
                .local_prs
                .send(gates)
                .await
                .map_err(crate::local::prs::down)??;
            let open = gates.iter().any(|g| g.kind == GateKind::Checks && g.passed);
            return Ok(open.then_some(if passed {
                CiEnd::Passed
            } else {
                CiEnd::NoneRan
            }));
        }
        if !got.checks.is_empty() {
            self.unchecked.remove(&g.pr_url);
            let ended = got.running + got.attention + got.cancelled == 0;
            return Ok((ended && passed).then_some(CiEnd::Passed));
        }
        // A run may not be listed yet: only a second look at the same head counts.
        let before = self
            .unchecked
            .insert(g.pr_url.clone(), got.head_sha.clone());
        Ok((before.as_ref() == Some(&got.head_sha)).then_some(CiEnd::NoneRan))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// The next pass panics. A test's tasks all run on its own thread.
        pub(super) static PANICS: Cell<bool> = const { Cell::new(false) };
    }

    /// A watcher alone, its timer an hour away.
    async fn started(pool: &SqlitePool) -> (Notify, crate::otp::Root) {
        let (notify, board) = (Notify::default(), crate::local::proposals::Board::default());
        let hour = Duration::from_secs(3600);
        let spec = notify.child_spec(
            pool.clone(),
            Ledger::default(),
            Handle::new(),
            Terminals::new(pool.clone()).unwrap(),
            Goals::new(board.clone(), Ledger::default()),
            Issues::new(board, Ledger::default()),
            Inbox::default(),
            hour,
            hour,
        );
        let root = crate::otp::Root::start(crate::ROOT_FLAGS, vec![spec])
            .await
            .unwrap();
        (notify, root)
    }

    /// Waits until a pass takes `PANICS`, as each does when it starts.
    async fn pass_started(whose: &str) {
        let taken = async {
            while PANICS.get() {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), taken)
            .await
            .unwrap_or_else(|_| panic!("no pass started for {whose}"));
    }

    /// A pass that panics answers who asked for it, and who asked meanwhile gets the next one.
    #[tokio::test]
    async fn a_pass_that_panics_answers_and_the_next_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let (notify, mut root) = started(&pool).await;
        // The start's own pass is over once this one is.
        assert_eq!(notify.check().await.unwrap(), 0);
        PANICS.set(true);
        let (asked, meanwhile) = tokio::join!(notify.check(), notify.check());
        let why = format!("{:?}", asked.unwrap_err());
        assert!(why.contains("a bug in the look"), "{why}");
        assert_eq!(meanwhile.unwrap(), 0);
        assert_eq!(notify.check().await.unwrap(), 0);
        root.shutdown().await;
    }

    /// A look nobody waits for, asked for while a pass runs: that pass may have read the PR already, so another follows.
    #[tokio::test]
    async fn a_look_asked_for_during_a_pass_gets_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let (notify, mut root) = started(&pool).await;
        assert_eq!(notify.check().await.unwrap(), 0);
        // Each pass takes the flag as it starts: set again once the first has, only the look's own pass is left to take it.
        PANICS.set(true);
        let (asked, ()) = tokio::join!(notify.check(), async {
            notify.look();
            pass_started("the look asked for first").await;
            PANICS.set(true);
        });
        asked.unwrap_err();
        pass_started("the look asked for during it").await;
        root.shutdown().await;
    }
}
