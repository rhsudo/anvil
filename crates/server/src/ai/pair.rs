//! Pair programmer's server side: one conversation per repository, its turns and FTS5 archive, the active answer's
//! budget and fetched-page ledger, manifest-only stack context and the per-repository pi chat. Pair never reads
//! repository source: only the reader's attachments, fixed manifest files at the repository root, and the
//! conversation reach the model. Writes to Pair's tables happen only through this actor's messages.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anvil_core::ai::pair::{
    self as core_pair, Attachment, Link, Role, Source, StackVersion, TurnState,
    cap_fetched_markdown, citations, stack_versions, user_message,
};
use anvil_core::ai::pi_events::ChatEvent;
use anvil_core::search::SearchResponse as CoreSearchResponse;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::watch;

use crate::actors::{AppError, DEFAULT_PAIR_BUDGET, GetSettings, SettingsActor};
use crate::ai::agent::{Agent, Out, Place, Profile, QueueCall};
use crate::forge::Secret;
use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY, Reason,
    Reply,
};
use crate::proto::anvil::v1::PairSettings;
use crate::search::actor::{Fetch, FetchedUrl, Search as SearchCall, SearchActor};
use crate::{casts, requests};

/// How much of one manifest file is read. Bigger files are skipped (no source walk: only fixed paths at the repo root).
const MANIFEST_MAX_BYTES: u64 = 256 * 1024;
/// How many turns one archive search returns.
const ARCHIVE_LIMIT: i64 = 50;

/// Turn columns read back on load, oldest first.
type Row = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    i64,
    i64,
);

/// One stored turn of a repository's conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    /// The repository's main checkout path (the conversation key).
    pub repo: String,
    pub role: Role,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub sources: Vec<Source>,
    pub links: Vec<Link>,
    pub unsourced: bool,
    pub state: TurnState,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// What WatchPair streams: the conversation oldest first, and whether an answer runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub turns: Vec<Turn>,
    pub running: bool,
    /// The last failure starting or running an answer; empty when none.
    pub error: String,
}

/// One hit from the archive search across every repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveHit {
    pub path: String,
    pub turn_id: String,
    pub snippet: String,
    pub created_ms: i64,
}

/// The running answer of one repository: its reader turn, budget counters and the pages fetched for it.
struct ActiveAnswer {
    turn_id: String,
    generation: u64,
    max_searches: u32,
    max_fetches: u32,
    searches_used: u32,
    fetches_used: u32,
    /// Successful fetched pages, in fetch order: the only pages this answer may cite.
    fetched: Vec<Source>,
    /// The answer's pi session id (same as the repository's chat id).
    chat_id: String,
    /// The task driving the pi chat, aborted by StopPair.
    abort: Option<tokio::task::AbortHandle>,
}

/// A repository's pi chat and its per-chat tool token (separate from the MCP token, invariant 7).
struct RepoChat {
    chat_id: String,
    token: Secret,
    model: String,
    thinking: String,
    max_searches: u32,
    max_fetches: u32,
}

struct RepoState {
    turns: Vec<Turn>,
    active: Option<ActiveAnswer>,
    error: String,
    chat: Option<RepoChat>,
    /// Replaced on every turn change; watchers read the latest snapshot.
    snapshot: watch::Sender<Snapshot>,
    generation: u64,
}

impl RepoState {
    fn new(turns: Vec<Turn>) -> Self {
        let snap = Snapshot {
            turns: turns.clone(),
            running: false,
            error: String::new(),
        };
        let (snapshot, _) = watch::channel(snap);
        Self {
            turns,
            active: None,
            error: String::new(),
            chat: None,
            snapshot,
            generation: 0,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            turns: self.turns.clone(),
            running: self.active.is_some(),
            error: self.error.clone(),
        }
    }

    fn publish(&self) {
        let _ = self.snapshot.send_replace(self.snapshot());
    }
}

pub struct WatchPair {
    pub path: String,
}

pub struct Ask {
    pub path: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
    /// Empty: Settings › Pair model, else the AI model.
    pub model: String,
}

/// Opens the repository's pi chat with a model, so the pane can watch it. Sends nothing to the model.
pub struct OpenPair {
    pub path: String,
    /// Empty: Settings › Pair model, else the AI model.
    pub model: String,
}

/// Starts the repository's conversation afresh (pi's `/new`): its turns go, its saved session is moved aside.
pub struct ClearPair {
    pub path: String,
}

pub struct StopPair {
    pub path: String,
}

/// Stops every repository's running Pair answer (Quiet mode). Idle repositories are left alone.
pub struct StopAll;

pub struct SearchArchive {
    pub query: String,
}

/// One tool call from Pair's extension, over the socket's `kind: "pair"` hello.
pub struct PairTool {
    pub token: String,
    pub session: String,
    pub input: serde_json::Value,
}

/// The same running agent with another config (tests use the fake pi).
pub struct SetAgent(pub Agent);

/// Tests only: the repository chat's current per-chat tool token, so a test can prove a reopened chat refuses the
/// old one.
pub struct TestChatToken {
    pub path: String,
}

/// What a finished answer task brings back to the actor.
pub enum Info {
    AnswerDone {
        repo: String,
        generation: u64,
        outcome: Result<Result<String, String>, Reason>,
    },
}

pub mod messages {
    use super::*;
    requests!(PairActor, Call {
        WatchPair => Result<(Snapshot, watch::Receiver<Snapshot>), AppError>;
        Ask => Result<String, AppError>;
        // Both wait for a chat to start or end its pi.
        OpenPair => Result<(String, String), AppError>, timeout = INFINITY;
        ClearPair => Result<(), AppError>, timeout = INFINITY;
        StopPair => Result<(), AppError>;
        StopAll => Result<(), AppError>, timeout = INFINITY;
        SearchArchive => Result<Vec<ArchiveHit>, AppError>;
        PairTool => Result<String, AppError>, timeout = INFINITY;
        TestChatToken => Result<Option<String>, AppError>;
    });
    casts!(PairActor, Cast { SetAgent });
}

/// A handle to Pair's one server (`PairActor`); started under the root.
#[derive(Clone)]
pub struct Pair {
    server: Handle<PairActor>,
}

impl Pair {
    pub fn new() -> Self {
        Self {
            server: Handle::new(),
        }
    }

    pub fn child_spec(&self, args: Args) -> ChildSpec {
        ChildSpec::worker("pair", &self.server, args)
    }

    pub async fn watch(
        &self,
        path: &str,
    ) -> Result<(Snapshot, watch::Receiver<Snapshot>), AppError> {
        self.server
            .send(WatchPair {
                path: path.to_owned(),
            })
            .await
            .map_err(down)?
    }

    pub async fn ask(
        &self,
        path: &str,
        text: &str,
        attachments: Vec<Attachment>,
        model: &str,
    ) -> Result<String, AppError> {
        self.server
            .send(Ask {
                path: path.to_owned(),
                text: text.to_owned(),
                attachments,
                model: model.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Opens the repository's chat with `model` (empty: the settings' model); returns its chat id and model.
    pub async fn open(&self, path: &str, model: &str) -> Result<(String, String), AppError> {
        self.server
            .send(OpenPair {
                path: path.to_owned(),
                model: model.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Clears the repository's conversation: its chat closes, its saved session is moved aside, its turns go.
    pub async fn clear(&self, path: &str) -> Result<(), AppError> {
        self.server
            .send(ClearPair {
                path: path.to_owned(),
            })
            .await
            .map_err(down)?
    }

    pub async fn stop(&self, path: &str) -> Result<(), AppError> {
        self.server
            .send(StopPair {
                path: path.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Stops every repository's running answer (Quiet mode): each answer's turn is marked Stopped and saved, and each
    /// chat stopped.
    pub async fn stop_all(&self) -> Result<(), AppError> {
        self.server.send(StopAll).await.map_err(down)?
    }

    pub async fn search_archive(&self, query: &str) -> Result<Vec<ArchiveHit>, AppError> {
        self.server
            .send(SearchArchive {
                query: query.to_owned(),
            })
            .await
            .map_err(down)?
    }

    pub async fn tool(
        &self,
        token: &str,
        session: &str,
        input: &serde_json::Value,
    ) -> Result<String, AppError> {
        self.server
            .send(PairTool {
                token: token.to_owned(),
                session: session.to_owned(),
                input: input.clone(),
            })
            .await
            .map_err(down)?
    }

    pub fn set_agent(&self, agent: Agent) {
        let _ = self.server.cast(SetAgent(agent));
    }

    /// Tests only (debug builds): the repository chat's current per-chat tool token, to prove a reopened chat
    /// refuses the old one.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub async fn test_chat_token(&self, path: &str) -> Result<Option<String>, AppError> {
        self.server
            .send(TestChatToken {
                path: path.to_owned(),
            })
            .await
            .map_err(down)?
    }
}

impl Default for Pair {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn message(e: AppError) -> String {
    match e {
        AppError::Invalid(m) | AppError::Precondition(m) | AppError::Host(m, _) => m,
        AppError::Db(e) => e.to_string(),
    }
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Pair is unavailable: {e}"))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn new_turn_id() -> String {
    format!("pair-{:x}-{}", now_ms(), crate::ai::guide::nonce())
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A repository's stable pi chat id: letters, digits and dashes only, shared by its worktrees.
fn repo_chat_id(repo: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(repo.as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("pair-{hex}")
}

/// `PairActor`'s startup args: the database, Settings, Search and Agent handles.
#[derive(Clone)]
pub struct Args {
    pub pool: SqlitePool,
    pub settings: Handle<SettingsActor>,
    pub search: Handle<SearchActor>,
    pub agent: Agent,
}

/// The one owner of Pair's turns, archive, active answers and per-repository chats.
pub struct PairActor {
    pool: SqlitePool,
    settings: Handle<SettingsActor>,
    search: Handle<SearchActor>,
    agent: Agent,
    repos: HashMap<String, RepoState>,
    /// Anvil's Unix socket (agents' Kind pair tool calls arrive through it).
    socket: PathBuf,
}

impl GenServer for PairActor {
    type Args = Args;
    type Call = messages::Call;
    type Cast = messages::Cast;
    type Info = Info;

    async fn init(args: Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, repo, role, text, attachments, sources, links, unsourced, state, created_ms, updated_ms \
             FROM pair_turns ORDER BY created_ms ASC, rowid ASC",
        )
        .fetch_all(&args.pool)
        .await
        .map_err(|e| format!("loading Pair turns failed: {e}"))?;
        let mut by_repo: HashMap<String, Vec<Turn>> = HashMap::new();
        let mut interrupted = false;
        let stopped_at = now_ms();
        for (
            id,
            repo,
            role,
            text,
            attachments,
            sources,
            links,
            unsourced,
            state,
            created_ms,
            updated_ms,
        ) in rows
        {
            let role = Role::parse(&role)
                .ok_or_else(|| format!("stored Pair turn {id} has an unknown role {role:?}"))?;
            let mut state = TurnState::parse(&state)
                .ok_or_else(|| format!("stored Pair turn {id} has an unknown state {state:?}"))?;
            let mut updated_ms = updated_ms;
            if state == TurnState::Running {
                state = TurnState::Stopped;
                updated_ms = stopped_at;
                interrupted = true;
            }
            let attachments: Vec<Attachment> = serde_json::from_str(&attachments)
                .map_err(|e| format!("stored Pair turn {id} has bad attachments: {e}"))?;
            let sources: Vec<Source> = serde_json::from_str(&sources)
                .map_err(|e| format!("stored Pair turn {id} has bad sources: {e}"))?;
            let links: Vec<Link> = serde_json::from_str(&links)
                .map_err(|e| format!("stored Pair turn {id} has bad links: {e}"))?;
            by_repo.entry(repo.clone()).or_default().push(Turn {
                id,
                repo,
                role,
                text,
                attachments,
                sources,
                links,
                unsourced: unsourced != 0,
                state,
                created_ms,
                updated_ms,
            });
        }
        if interrupted {
            sqlx::query("UPDATE pair_turns SET state = ?, updated_ms = ? WHERE state = ?")
                .bind(TurnState::Stopped.as_str())
                .bind(stopped_at)
                .bind(TurnState::Running.as_str())
                .execute(&args.pool)
                .await
                .map_err(|e| format!("stopping interrupted Pair turns failed: {e}"))?;
        }
        let db = args.pool.connect_options().get_filename().to_path_buf();
        let socket = crate::local::mcp::socket_path(&db);
        let repos = by_repo
            .into_iter()
            .map(|(repo, turns)| (repo, RepoState::new(turns)))
            .collect();
        Ok(Self {
            pool: args.pool,
            settings: args.settings,
            search: args.search,
            agent: args.agent,
            repos,
            socket,
        })
    }

    async fn handle_info(&mut self, msg: Self::Info, _: &Ctx<Self>) -> Flow {
        match msg {
            Info::AnswerDone {
                repo,
                generation,
                outcome,
            } => self.finish_answer(repo, generation, outcome).await,
        }
        Flow::Continue
    }
}

impl PairActor {
    fn repo(&mut self, repo: &str) -> &mut RepoState {
        self.repos
            .entry(repo.to_owned())
            .or_insert_with(|| RepoState::new(Vec::new()))
    }

    /// Persists one turn (insert or replace) inside a PairActor handler.
    async fn save_turn(&self, turn: &Turn) -> Result<(), AppError> {
        let attachments = serde_json::to_string(&turn.attachments).expect("attachments serialize");
        let sources = serde_json::to_string(&turn.sources).expect("sources serialize");
        let links = serde_json::to_string(&turn.links).expect("links serialize");
        sqlx::query(
            "INSERT INTO pair_turns \
             (id, repo, role, text, attachments, sources, links, unsourced, state, created_ms, updated_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET text = excluded.text, attachments = excluded.attachments, \
             sources = excluded.sources, links = excluded.links, unsourced = excluded.unsourced, \
             state = excluded.state, updated_ms = excluded.updated_ms",
        )
        .bind(&turn.id)
        .bind(&turn.repo)
        .bind(turn.role.as_str())
        .bind(&turn.text)
        .bind(&attachments)
        .bind(&sources)
        .bind(&links)
        .bind(i64::from(turn.unsourced))
        .bind(turn.state.as_str())
        .bind(turn.created_ms)
        .bind(turn.updated_ms)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Reads Settings › Pair through SettingsActor (never directly from the table). A non-empty `pick` is the model;
    /// otherwise Settings › Pair model, else the AI model. No model at all is refused.
    async fn pair_settings(&self, pick: &str) -> Result<(PairSettings, String, String), AppError> {
        let settings = self
            .settings
            .send(GetSettings)
            .await
            .map_err(down)?
            .map_err(AppError::Db)?;
        let pair = settings.pair.as_option().cloned().unwrap_or(PairSettings {
            max_searches: DEFAULT_PAIR_BUDGET,
            max_fetches: DEFAULT_PAIR_BUDGET,
            ..Default::default()
        });
        let ai = settings.ai.as_option().cloned().unwrap_or_default();
        let model = [pick, &pair.model, &ai.model]
            .into_iter()
            .map(str::trim)
            .find(|m| !m.is_empty())
            .ok_or_else(|| AppError::Invalid("Choose a model for Pair.".into()))?
            .to_owned();
        let thinking = if pair.thinking.trim().is_empty() {
            ai.thinking.trim().to_owned()
        } else {
            pair.thinking.trim().to_owned()
        };
        // A model picked in the pane may not take the settings' thinking level: it then runs at its lowest.
        let accepted = match self.agent.models().await {
            Ok(models) => models
                .iter()
                .find(|m| m.id == model)
                .is_none_or(|m| m.thinking.contains(&thinking)),
            Err(_) => true,
        };
        let thinking = if accepted { thinking } else { String::new() };
        Ok((pair, model, thinking))
    }

    /// Resolves a folder to its repository's main checkout (worktrees share the conversation); a non-git folder is
    /// refused as not a repository.
    async fn resolve_repo(&self, path: &str) -> Result<String, AppError> {
        if path.trim().is_empty() {
            return Err(AppError::Invalid("A repository folder is required.".into()));
        }
        let main = crate::local::main_checkout(path).await?;
        if !Path::new(&main).is_dir() {
            return Err(AppError::Invalid(format!("{path} is not a repository.")));
        }
        Ok(main)
    }

    /// Prepares the repository's pi chat state with its own per-chat tool token. A fresh actor (after a restart) or a
    /// changed model/thinking rotates the token and returns `reopen = true`, so the answer task closes any old chat
    /// and reopens it with the new token (pi's saved session keeps the conversation).
    fn prepare_chat(
        &mut self,
        repo: &str,
        model: &str,
        thinking: &str,
        max_searches: u32,
        max_fetches: u32,
    ) -> (String, Secret, bool) {
        let chat_id = repo_chat_id(repo);
        let (token, reopen) =
            match self.current_chat(repo, model, thinking, max_searches, max_fetches) {
                Some(token) => (token, false),
                None => (Secret(crate::local::terminals::random_hex(32)), true),
            };
        if reopen {
            let state = self.repo(repo);
            state.chat = Some(RepoChat {
                chat_id: chat_id.clone(),
                token: token.clone(),
                model: model.to_owned(),
                thinking: thinking.to_owned(),
                max_searches,
                max_fetches,
            });
        }
        (chat_id, token, reopen)
    }

    /// Closes the chat if it is open, then renames its saved session aside, so the id starts afresh.
    async fn close_and_set_aside(&self, chat_id: &str) -> Result<(), String> {
        if self.agent.is_open(chat_id).await? {
            self.agent.close(chat_id).await?;
        }
        self.agent.set_aside_session(chat_id)
    }

    /// The repository chat's token when it already runs this model, thinking level and budgets (no reopen needed).
    fn current_chat(
        &self,
        repo: &str,
        model: &str,
        thinking: &str,
        max_searches: u32,
        max_fetches: u32,
    ) -> Option<Secret> {
        self.repos
            .get(repo)
            .and_then(|s| s.chat.as_ref())
            .filter(|c| {
                c.model == model
                    && c.thinking == thinking
                    && c.max_searches == max_searches
                    && c.max_fetches == max_fetches
            })
            .map(|c| c.token.clone())
    }

    fn record_fetched(&mut self, repo: &str, generation: u64, source: Source) {
        if let Some(state) = self.repos.get_mut(repo)
            && let Some(active) = state.active.as_mut()
            && active.generation == generation
        {
            active.fetched.push(source);
        }
    }

    fn apply_tool(
        &mut self,
        repo: &str,
        generation: u64,
        outcome: ToolOutcome,
    ) -> Result<String, AppError> {
        if let Some(state) = self.repos.get(repo) {
            let stale = state.active.as_ref().map(|a| a.generation) != Some(generation);
            if stale {
                return Ok("Refused: the Pair answer has stopped; this call was discarded.".into());
            }
        } else {
            return Ok("Refused: no Pair answer is running; this call was discarded.".into());
        }
        match outcome {
            ToolOutcome::Search(Ok(response)) => Ok(format_search(&response)),
            ToolOutcome::Search(Err(e)) => Ok(format!("Search failed: {}", message(e))),
            ToolOutcome::Fetch { url, fetched } => match fetched {
                Ok(list) => match list.into_iter().next().map(|f| f.result) {
                    Some(Ok(page)) => {
                        let capped = cap_fetched_markdown(&page.markdown);
                        let source = Source {
                            url: anvil_core::search::normalize_url(&url).unwrap_or(url),
                            title: page.title,
                        };
                        self.record_fetched(repo, generation, source);
                        Ok(capped)
                    }
                    Some(Err(error)) => Ok(error.to_string()),
                    None => Ok("Fetch failed: no page returned.".into()),
                },
                Err(e) => Err(down(e)),
            },
        }
    }

    async fn finish_answer(
        &mut self,
        repo: String,
        generation: u64,
        outcome: Result<Result<String, String>, Reason>,
    ) {
        let updated = {
            let Some(state) = self.repos.get_mut(&repo) else {
                return;
            };
            if state.active.as_ref().map(|a| a.generation) != Some(generation) {
                return;
            }
            let active = state.active.take().expect("checked above");
            let now = now_ms();
            let (text, turn_state, sources, links, unsourced, error) = match outcome {
                Ok(Ok(answer)) => {
                    let checks = citations(&answer, &active.fetched);
                    (
                        answer,
                        TurnState::Done,
                        checks.sources,
                        checks.links,
                        checks.unsourced,
                        String::new(),
                    )
                }
                Ok(Err(message)) => (
                    message.clone(),
                    TurnState::Error,
                    vec![],
                    vec![],
                    false,
                    message,
                ),
                Err(reason) => {
                    let message = format!("Pair failed: {reason}");
                    (
                        message.clone(),
                        TurnState::Error,
                        vec![],
                        vec![],
                        false,
                        message,
                    )
                }
            };
            state.error = error;
            let mut turn = None;
            if let Some(t) = state.turns.iter_mut().find(|t| t.id == active.turn_id) {
                t.text = text;
                t.sources = sources;
                t.links = links;
                t.unsourced = unsourced;
                t.state = turn_state;
                t.updated_ms = now;
                turn = Some(t.clone());
            }
            state.publish();
            turn
        };
        if let Some(turn) = updated
            && let Err(e) = self.save_turn(&turn).await
        {
            eprintln!("anvil: saving Pair's answer turn failed: {}", message(e));
        }
    }
}

enum ToolCall {
    Search { query: String },
    Fetch { url: String },
}

enum ToolOutcome {
    Search(Result<CoreSearchResponse, AppError>),
    Fetch {
        url: String,
        fetched: Result<Vec<FetchedUrl>, CallError>,
    },
}

fn format_search(response: &CoreSearchResponse) -> String {
    if response.results.is_empty() {
        return "No search results.".into();
    }
    response
        .results
        .iter()
        .map(|r| format!("- {} — {}\n  {}", r.title, r.url, r.snippet))
        .collect::<Vec<_>>()
        .join("\n")
}

impl HandleCall<WatchPair> for PairActor {
    async fn handle_call(
        &mut self,
        WatchPair { path }: WatchPair,
        _: &Ctx<Self>,
    ) -> Reply<Self, WatchPair> {
        let repo = match self.resolve_repo(&path).await {
            Ok(repo) => repo,
            Err(e) => return Reply::now(Err(e)),
        };
        // Create its channel even with no turns yet, so the first answer's changes reach the watcher.
        let state = self.repo(&repo);
        Reply::now(Ok((state.snapshot(), state.snapshot.subscribe())))
    }
}

impl HandleCall<Ask> for PairActor {
    async fn handle_call(
        &mut self,
        Ask {
            path,
            text,
            attachments,
            model,
        }: Ask,
        me: &Ctx<Self>,
    ) -> Reply<Self, Ask> {
        let repo = match self.resolve_repo(&path).await {
            Ok(repo) => repo,
            Err(e) => return Reply::now(Err(e)),
        };
        if text.trim().is_empty() && attachments.is_empty() {
            return Reply::now(Err(AppError::Invalid(
                "Ask Pair a question or attach something.".into(),
            )));
        }
        if let Err(e) = self.agent.refuse_pair_start() {
            return Reply::now(Err(AppError::Precondition(e)));
        }
        let (pair_settings, model, thinking) = match self.pair_settings(&model).await {
            Ok(v) => v,
            Err(e) => return Reply::now(Err(e)),
        };
        if self.repos.get(&repo).is_some_and(|s| s.active.is_some()) {
            return Reply::now(Err(AppError::Precondition(
                "Pair is already answering in this repository; stop it first.".into(),
            )));
        }
        let now = now_ms();
        let reader = Turn {
            id: new_turn_id(),
            repo: repo.clone(),
            role: Role::Reader,
            text: text.trim().to_owned(),
            attachments: attachments.clone(),
            sources: vec![],
            links: vec![],
            unsourced: false,
            state: TurnState::Done,
            created_ms: now,
            updated_ms: now,
        };
        let answer_id = new_turn_id();
        let answer = Turn {
            id: answer_id.clone(),
            repo: repo.clone(),
            role: Role::Pair,
            text: String::new(),
            attachments: vec![],
            sources: vec![],
            links: vec![],
            unsourced: false,
            state: TurnState::Running,
            created_ms: now,
            updated_ms: now,
        };
        if let Err(e) = self.save_turn(&reader).await {
            return Reply::now(Err(e));
        }
        if let Err(e) = self.save_turn(&answer).await {
            return Reply::now(Err(e));
        }
        let (chat_id, token, reopen) = self.prepare_chat(
            &repo,
            &model,
            &thinking,
            pair_settings.max_searches,
            pair_settings.max_fetches,
        );
        let generation = {
            let state = self.repo(&repo);
            state.generation += 1;
            let generation = state.generation;
            state.turns.push(reader);
            state.turns.push(answer);
            state.error.clear();
            state.active = Some(ActiveAnswer {
                turn_id: answer_id.clone(),
                generation,
                max_searches: pair_settings.max_searches,
                max_fetches: pair_settings.max_fetches,
                searches_used: 0,
                fetches_used: 0,
                fetched: vec![],
                chat_id: chat_id.clone(),
                abort: None,
            });
            state.publish();
            generation
        };
        let task = {
            let run = RunAnswer {
                chat: PairChat {
                    agent: self.agent.clone(),
                    socket: self.socket.clone(),
                    chat_id: chat_id.clone(),
                    token,
                    reopen,
                    model,
                    thinking,
                    max_searches: pair_settings.max_searches,
                    max_fetches: pair_settings.max_fetches,
                },
                repo: repo.clone(),
                text,
                attachments,
            };
            tokio::spawn(async move { run_answer(run).await })
        };
        let abort = task.abort_handle();
        if let Some(state) = self.repos.get_mut(&repo)
            && let Some(active) = state.active.as_mut()
            && active.generation == generation
        {
            active.abort = Some(abort);
        }
        let info_repo = repo.clone();
        me.monitor(task, move |outcome| Info::AnswerDone {
            repo: info_repo,
            generation,
            outcome,
        });
        Reply::now(Ok(answer_id))
    }
}

impl HandleCall<OpenPair> for PairActor {
    async fn handle_call(
        &mut self,
        OpenPair { path, model }: OpenPair,
        _: &Ctx<Self>,
    ) -> Reply<Self, OpenPair> {
        let repo = match self.resolve_repo(&path).await {
            Ok(repo) => repo,
            Err(e) => return Reply::now(Err(e)),
        };
        if let Err(e) = self.agent.refuse_pair_start() {
            return Reply::now(Err(AppError::Precondition(e)));
        }
        // No model asked for: the chat's own, when one is open (a reload keeps the reader's pick, and a pane opened
        // mid-answer joins the running chat), else the settings'.
        let model = match (
            model.trim().is_empty(),
            self.repos.get(&repo).and_then(|s| s.chat.as_ref()),
        ) {
            (true, Some(chat)) => chat.model.clone(),
            _ => model,
        };
        let (pair_settings, model, thinking) = match self.pair_settings(&model).await {
            Ok(v) => v,
            Err(e) => return Reply::now(Err(e)),
        };
        let (max_searches, max_fetches) = (pair_settings.max_searches, pair_settings.max_fetches);
        let answering = self.repos.get(&repo).is_some_and(|s| s.active.is_some());
        if answering
            && self
                .current_chat(&repo, &model, &thinking, max_searches, max_fetches)
                .is_none()
        {
            return Reply::now(Err(AppError::Precondition(
                "Pair is answering in this repository; change the model once it finishes.".into(),
            )));
        }
        let (chat_id, token, reopen) =
            self.prepare_chat(&repo, &model, &thinking, max_searches, max_fetches);
        let chat = PairChat {
            agent: self.agent.clone(),
            socket: self.socket.clone(),
            chat_id: chat_id.clone(),
            token,
            reopen,
            model: model.clone(),
            thinking,
            max_searches,
            max_fetches,
        };
        // Opened before the reply, in the actor's turn: no Ask can slip in while the chat's state and its pi disagree.
        // Opening only registers the chat (pi starts on its first watch or message), so the wait is short.
        Reply::now(match chat.open().await {
            Ok(()) => Ok((chat_id, model)),
            Err(e) => Err(AppError::Precondition(e)),
        })
    }
}

impl HandleCall<ClearPair> for PairActor {
    async fn handle_call(
        &mut self,
        ClearPair { path }: ClearPair,
        _: &Ctx<Self>,
    ) -> Reply<Self, ClearPair> {
        let repo = match self.resolve_repo(&path).await {
            Ok(repo) => repo,
            Err(e) => return Reply::now(Err(e)),
        };
        if self.repos.get(&repo).is_some_and(|s| s.active.is_some()) {
            return Reply::now(Err(AppError::Precondition(
                "Pair is answering in this repository; stop it first.".into(),
            )));
        }
        // The chat closes and its saved session moves aside first, in the actor's turn, so no Ask reaches the old pi
        // or reopens the old session in between; then the turns go.
        if let Err(e) = self.close_and_set_aside(&repo_chat_id(&repo)).await {
            return Reply::now(Err(AppError::Precondition(e)));
        }
        if let Err(e) = sqlx::query("DELETE FROM pair_turns WHERE repo = ?")
            .bind(&repo)
            .execute(&self.pool)
            .await
        {
            return Reply::now(Err(AppError::Db(e)));
        }
        let state = self.repo(&repo);
        state.turns.clear();
        state.error.clear();
        // The next open rotates the token and starts pi on a fresh session.
        state.chat = None;
        state.generation += 1;
        state.publish();
        Reply::now(Ok(()))
    }
}

impl HandleCall<StopPair> for PairActor {
    async fn handle_call(
        &mut self,
        StopPair { path }: StopPair,
        _: &Ctx<Self>,
    ) -> Reply<Self, StopPair> {
        let repo = match self.resolve_repo(&path).await {
            Ok(repo) => repo,
            Err(e) => return Reply::now(Err(e)),
        };
        let (turn, chat_id) = {
            let Some(state) = self.repos.get_mut(&repo) else {
                return Reply::now(Ok(()));
            };
            let Some(active) = state.active.take() else {
                return Reply::now(Ok(()));
            };
            if let Some(abort) = active.abort {
                abort.abort();
            }
            state.generation += 1;
            let mut turn = None;
            if let Some(t) = state.turns.iter_mut().find(|t| t.id == active.turn_id) {
                t.state = TurnState::Stopped;
                t.updated_ms = now_ms();
                turn = Some(t.clone());
            }
            state.publish();
            (turn, active.chat_id)
        };
        if let Some(turn) = turn
            && let Err(e) = self.save_turn(&turn).await
        {
            return Reply::now(Err(e));
        }
        let agent = self.agent.clone();
        tokio::spawn(async move {
            let _ = agent.stop(&chat_id).await;
        });
        Reply::now(Ok(()))
    }
}

impl HandleCall<StopAll> for PairActor {
    async fn handle_call(&mut self, _: StopAll, _: &Ctx<Self>) -> Reply<Self, StopAll> {
        let mut turns = Vec::new();
        let mut chats = Vec::new();
        for state in self.repos.values_mut() {
            let Some(active) = state.active.take() else {
                continue;
            };
            // Abort the answer task and move its generation first, so a finishing task cannot overwrite Stopped with
            // Error, and stop its chat only after every state change below.
            if let Some(abort) = active.abort {
                abort.abort();
            }
            state.generation += 1;
            if let Some(t) = state.turns.iter_mut().find(|t| t.id == active.turn_id) {
                t.state = TurnState::Stopped;
                t.updated_ms = now_ms();
                turns.push(t.clone());
            }
            state.publish();
            chats.push(active.chat_id);
        }
        let mut failed = None;
        for turn in &turns {
            if let Err(e) = self.save_turn(turn).await
                && failed.is_none()
            {
                failed = Some(e);
            }
        }
        if !chats.is_empty() {
            let agent = self.agent.clone();
            tokio::spawn(async move {
                for chat in chats {
                    let _ = agent.stop(&chat).await;
                }
            });
        }
        Reply::now(match failed {
            Some(e) => Err(e),
            None => Ok(()),
        })
    }
}

impl HandleCall<SearchArchive> for PairActor {
    async fn handle_call(
        &mut self,
        SearchArchive { query }: SearchArchive,
        _: &Ctx<Self>,
    ) -> Reply<Self, SearchArchive> {
        let fts = anvil_core::code::index::fts_query(query.trim());
        if fts.is_empty() {
            return Reply::now(Ok(Vec::new()));
        }
        let rows: Result<Vec<(String, String, String, i64)>, sqlx::Error> = sqlx::query_as(
            "SELECT t.repo, t.id, snippet(pair_turns_fts, 0, '[', ']', '…', 12), t.created_ms \
             FROM pair_turns_fts JOIN pair_turns t ON t.rowid = pair_turns_fts.rowid \
             WHERE pair_turns_fts MATCH ? ORDER BY rank LIMIT ?",
        )
        .bind(fts)
        .bind(ARCHIVE_LIMIT)
        .fetch_all(&self.pool)
        .await;
        Reply::now(rows.map_err(AppError::Db).map(|rows| {
            rows.into_iter()
                .map(|(path, turn_id, snippet, created_ms)| ArchiveHit {
                    path,
                    turn_id,
                    snippet,
                    created_ms,
                })
                .collect()
        }))
    }
}

impl HandleCall<PairTool> for PairActor {
    async fn handle_call(
        &mut self,
        PairTool {
            token,
            session,
            input,
        }: PairTool,
        _: &Ctx<Self>,
    ) -> Reply<Self, PairTool> {
        let matched = self.repos.iter().find_map(|(repo, state)| {
            state
                .chat
                .as_ref()
                .filter(|c| c.chat_id == session)
                .map(|c| (repo.clone(), same(&c.token.0, &token)))
        });
        let Some((repo, ok)) = matched else {
            return Reply::now(Err(AppError::Precondition(
                "Anvil refused the call: wrong or missing Pair token".into(),
            )));
        };
        if !ok {
            return Reply::now(Err(AppError::Precondition(
                "Anvil refused the call: wrong or missing Pair token".into(),
            )));
        }
        let tool_name = input
            .get("tool")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let args = input
            .get("args")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let plan = {
            let Some(state) = self.repos.get_mut(&repo) else {
                return Reply::now(Ok("Refused: no Pair answer is running.".into()));
            };
            let Some(active) = state.active.as_mut() else {
                return Reply::now(Ok("Refused: no Pair answer is running.".into()));
            };
            let generation = active.generation;
            let call = match tool_name {
                "web_search" => {
                    let query = args
                        .get("query")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned();
                    if query.is_empty() {
                        return Reply::now(Ok(
                            "Refused: web_search needs a non-empty query.".into()
                        ));
                    }
                    if active.searches_used >= active.max_searches {
                        let left = 0;
                        return Reply::now(Ok(format!(
                            "Refused: Pair search budget spent ({} of {} searches used, {left} left).",
                            active.searches_used, active.max_searches
                        )));
                    }
                    active.searches_used += 1;
                    ToolCall::Search { query }
                }
                "web_fetch" => {
                    let url = args
                        .get("url")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned();
                    if url.is_empty() {
                        return Reply::now(Ok("Refused: web_fetch needs a URL.".into()));
                    }
                    if active.fetches_used >= active.max_fetches {
                        let left = 0;
                        return Reply::now(Ok(format!(
                            "Refused: Pair fetch budget spent ({} of {} fetches used, {left} left).",
                            active.fetches_used, active.max_fetches
                        )));
                    }
                    active.fetches_used += 1;
                    ToolCall::Fetch { url }
                }
                other => {
                    return Reply::now(Ok(format!(
                        "Refused: Pair only has web_search and web_fetch, not {other:?}."
                    )));
                }
            };
            (generation, call)
        };
        let (generation, call) = plan;
        let search = self.search.clone();
        Reply::then(async move {
            let outcome = match call {
                ToolCall::Search { query } => match search.send(SearchCall { query }).await {
                    Ok(response) => ToolOutcome::Search(response),
                    Err(e) => ToolOutcome::Search(Err(down(e))),
                },
                ToolCall::Fetch { url } => {
                    let fetched = search
                        .send(Fetch {
                            urls: vec![url.clone()],
                        })
                        .await;
                    ToolOutcome::Fetch { url, fetched }
                }
            };
            move |s: &mut Self| s.apply_tool(&repo, generation, outcome)
        })
    }
}

impl HandleCall<TestChatToken> for PairActor {
    async fn handle_call(
        &mut self,
        TestChatToken { path }: TestChatToken,
        _: &Ctx<Self>,
    ) -> Reply<Self, TestChatToken> {
        let repo = match self.resolve_repo(&path).await {
            Ok(repo) => repo,
            Err(e) => return Reply::now(Err(e)),
        };
        Reply::now(Ok(self
            .repos
            .get(&repo)
            .and_then(|s| s.chat.as_ref())
            .map(|c| c.token.0.clone())))
    }
}

impl HandleCast<SetAgent> for PairActor {
    async fn handle_cast(&mut self, SetAgent(agent): SetAgent, _: &Ctx<Self>) -> Flow {
        self.agent = agent;
        Flow::Continue
    }
}

/// The repository's pi chat as `prepare_chat` decided it, opened off the actor's loop by OpenPair and by each answer.
struct PairChat {
    agent: Agent,
    socket: PathBuf,
    chat_id: String,
    token: Secret,
    reopen: bool,
    model: String,
    thinking: String,
    max_searches: u32,
    max_fetches: u32,
}

impl PairChat {
    /// Opens the chat under the Pair profile; on `reopen`, closes an old process first (a stale token must not answer
    /// any more; its saved session stays on disk). A chat already open keeps running.
    async fn open(&self) -> Result<(), String> {
        let agent = &self.agent;
        if self.reopen && agent.is_open(&self.chat_id).await? {
            agent.close(&self.chat_id).await?;
        }
        agent
            .open_chat_in(
                &self.chat_id,
                &self.model,
                &self.thinking,
                Some(core_pair::system_prompt(
                    self.max_searches,
                    self.max_fetches,
                )),
                Profile::Pair {
                    socket: self.socket.clone(),
                    token: self.token.clone(),
                },
            )
            .await?;
        Ok(())
    }
}

/// One answer's work, run off the actor's loop as a monitored task.
struct RunAnswer {
    chat: PairChat,
    repo: String,
    text: String,
    attachments: Vec<Attachment>,
}

/// Drives one Pair answer on the repository's pi chat: opens/reopens the chat, builds the prompt from attachments,
/// manifest versions and conversation, and streams until pi settles, errors or the reader stops it. No overall
/// answer timeout.
async fn run_answer(run: RunAnswer) -> Result<String, String> {
    let RunAnswer {
        chat,
        repo,
        text,
        attachments,
    } = run;
    chat.open().await?;
    let (agent, chat_id) = (chat.agent, chat.chat_id);
    let label = format!(
        "Pair · {}",
        Path::new(&repo)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&repo)
    );
    agent
        .set_call(
            &chat_id,
            QueueCall {
                label,
                place: Place::Pair { repo: repo.clone() },
            },
        )
        .await;
    let stack = manifest_stack(&repo).await;
    let prompt = user_message(text.trim(), &attachments, &stack);
    let (_history, _running, _replay, mut out) = agent.watch(&chat_id).await?;
    agent.send(&chat_id, &prompt, false).await?;
    let mut answer = String::new();
    loop {
        match out.recv().await {
            Ok(Out::TextHtml { text, .. }) => answer.push_str(&text),
            Ok(Out::Event(ChatEvent::Error { message })) => return Err(message),
            Ok(Out::Event(ChatEvent::Finished { .. })) => return Ok(answer.trim().to_owned()),
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                return Err("pi exited".into());
            }
        }
    }
}

/// Reads the fixed manifest files at the repository root (no source walk, each capped) and parses their stack
/// versions. This is the only repository context besides the reader's attachments.
pub async fn manifest_stack(root: &str) -> Vec<StackVersion> {
    let mut manifests: Vec<(String, String)> = Vec::new();
    for rel in core_pair::MANIFEST_PATHS {
        let path = Path::new(root).join(rel);
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            continue;
        };
        if meta.len() > MANIFEST_MAX_BYTES {
            continue;
        }
        if let Ok(text) = tokio::fs::read_to_string(&path).await {
            manifests.push((rel.to_owned(), text));
        }
    }
    stack_versions(&manifests)
}
