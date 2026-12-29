//! Domain state lives in OTP-style servers (`crate::otp`). Handlers only send messages.

use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;
use tokio::sync::mpsc;

use anvil_core::code::intelligence::{CodeIntelligenceSettings, code_intelligence_settings};
use anvil_core::code::syntax_scope::SyntaxLanguage;
use anvil_core::host_access::{HostFailure, access_message};
use anvil_core::local::terminal::Kind;
use anvil_core::queue::pr_inactivity;

use crate::flags::{Flag, Flags};
use crate::forge::Secret;
use crate::local::ledger::{self, Actor, Change, Ledger, Subject};
use crate::otp::{Ctx, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY, Reply};
use crate::proto::anvil::v1::__buffa::oneof::change_setting_request::Change as SettingChange;
use crate::proto::anvil::v1::{
    Agent, AgentKind, Agents, Ai, AuthStatus, CodeIntelligence, JobLogs, ModelCalls, PairSettings,
    QueueSnapshot, RepoAgent, ReviewLimit, Settings, StallLimit, Terminals,
};
use crate::state_file::StateFile;
use crate::{casts, requests};

const FORGEJO_BASE_URL: &str = "forgejo_base_url";
const WATCHED_REPOS: &str = "watched_repos";
const STARRED_REPOS: &str = "starred_repos";
const PR_INACTIVITY_DAYS: &str = "pr_inactivity_days";
const CODE_INTELLIGENCE: &str = "code_intelligence";
const JOB_LOGS: &str = "job_logs";
const AI: &str = "ai";
const BRIEFINGS: &str = "briefings";
const MODEL_CALLS: &str = "model_calls";
const REVIEW_LIMIT: &str = "review_limit";
const STALL_LIMIT: &str = "stall_limit";
const REVIEW_SESSION: &str = "review_session";
const TERMINALS: &str = "terminals";
const AGENTS: &str = "agents";
const REPO_AGENTS: &str = "repo_agents";
const CONTACT: &str = "contact";
const MODE: &str = "mode";
const FLAGS: &str = "flags";
const PAIR: &str = "pair";
/// Where the Forgejo token was kept until it moved to its own file (`StateFile`).
const OLD_TOKEN: &str = "forgejo_token";
/// Set once no old copy of a token is left in the database's files (`wipe`).
const WIPED: &str = "old_copies_wiped";

/// Assistant keeps every AI surface; Pair shows only Pair and hides the rest; Quiet starts no AI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Assistant,
    Pair,
    Quiet,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Assistant, Mode::Pair, Mode::Quiet];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Assistant => "assistant",
            Mode::Pair => "pair",
            Mode::Quiet => "quiet",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.as_str() == s)
    }

    /// The refusal of a non-Pair AI start (chat, review, guide, briefing, agent session, goal, queue): Assistant allows
    /// it, Pair and Quiet refuse it.
    pub fn ai_start_refusal(self) -> Option<&'static str> {
        match self {
            Mode::Assistant => None,
            Mode::Pair => Some(PAIR_REFUSAL),
            Mode::Quiet => Some(QUIET_REFUSAL),
        }
    }

    /// The refusal of Pair's own start: allowed in Assistant and Pair, refused in Quiet.
    pub fn pair_start_refusal(self) -> Option<&'static str> {
        match self {
            Mode::Quiet => Some(QUIET_REFUSAL),
            _ => None,
        }
    }

    /// Whether the mode pauses AI (Pair and Quiet pause terminals and stop non-Pair runs).
    pub fn pauses_ai(self) -> bool {
        matches!(self, Mode::Pair | Mode::Quiet)
    }

    pub(crate) fn wire(self) -> crate::proto::anvil::v1::Mode {
        match self {
            Mode::Assistant => crate::proto::anvil::v1::Mode::MODE_ASSISTANT,
            Mode::Pair => crate::proto::anvil::v1::Mode::MODE_PAIR,
            Mode::Quiet => crate::proto::anvil::v1::Mode::MODE_QUIET,
        }
    }
}

/// Every refusal of a model or agent start in Quiet mode.
pub const QUIET_REFUSAL: &str = "Anvil is in Quiet mode: switch to Assistant mode to start AI.";
/// Every refusal of a non-Pair AI start in Pair mode.
pub const PAIR_REFUSAL: &str = "Anvil is in Pair mode: switch to Assistant mode to start other AI.";

/// The stored mode; Assistant when unset.
pub(crate) async fn mode(pool: &SqlitePool) -> Result<Mode, sqlx::Error> {
    Ok(get(pool, MODE)
        .await?
        .as_deref()
        .and_then(Mode::parse)
        .unwrap_or_default())
}

/// The reader's flag switches, as stored.
pub(crate) async fn flags(pool: &SqlitePool) -> Result<Flags, sqlx::Error> {
    Ok(get(pool, FLAGS)
        .await?
        .map(|s| Flags::parse(&s))
        .unwrap_or_default())
}

/// Why an actor refused a request. Controllers map each kind to a ConnectRPC code.
#[derive(Debug)]
pub enum AppError {
    Invalid(String),
    Precondition(String),
    /// The message for this context, and the failure behind it.
    Host(String, HostFailure),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

pub(crate) async fn get(pool: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
}

pub(crate) async fn put(
    db: impl sqlx::SqliteExecutor<'_>,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(db)
    .await
    .map(drop)
}

/// Owns settings persistence, and the Forgejo token's file: one writer, so updates never interleave, and a token never
/// outlives the base URL that accepted it.
pub struct SettingsActor {
    pool: SqlitePool,
    token: StateFile,
    /// The mode's pushed copy, for the agent and the terminals; only `SetMode` sends on it, after the row is written.
    mode: tokio::sync::watch::Sender<Mode>,
    /// The flags' pushed copy; only `SetFlag` sends on it, after the switch and its ledger entry are committed.
    flags: tokio::sync::watch::Sender<Flags>,
    ledger: Ledger,
}

/// The new mode: the settings after it, and the mode before.
pub struct SetMode(pub Mode);

/// Switches a feature flag. Answers with every flag after it.
pub struct SetFlag(pub Flag, pub bool);

pub struct GetSettings;

/// Forgejo's base URL and token, when both are set. Answered only to `forge::Forges`.
pub struct ForgejoAccess;

/// Forgejo's base URL and token, each when set. Answered only to `AuthActor`.
pub struct SignIn;

/// Keeps a token that the Forgejo at `base` accepted. Refused when the base URL changed meanwhile.
pub struct KeepToken {
    pub base: String,
    pub token: Secret,
}

pub struct DropToken;

/// Boxed: `Settings` is large, and a message is as large as its server's largest.
pub struct UpdateSettings(pub Box<Settings>);

/// Changes one setting, or one set that belongs together; every other stays as stored.
pub struct ChangeSetting(pub SettingChange);

/// What became of a `ChangeSetting` that wasn't refused.
pub enum Changed {
    /// Every setting, after it.
    Saved(Box<Settings>),
    /// Nothing was saved: other agents were stored meanwhile, these.
    AgentsElsewhere(Agents),
}

/// Every repository's default agent, by its main checkout's folder. `repo_agent` finds a folder's.
pub struct GetRepoAgents;

/// Settings › Agents' point of contact and its switches, read now (`contact_status`).
pub struct GetContact;

pub mod settings {
    use super::*;
    requests!(SettingsActor, Call {
        GetSettings => Result<Settings, sqlx::Error>;
        ForgejoAccess => Result<Option<(String, Secret)>, sqlx::Error>;
        SignIn => Result<(Option<String>, Option<Secret>), sqlx::Error>;
        KeepToken => Result<(), AppError>;
        DropToken => Result<(), AppError>;
        UpdateSettings => Result<Settings, AppError>;
        ChangeSetting => Result<Changed, AppError>;
        SetMode => Result<(Settings, Mode), AppError>;
        SetFlag => Result<Flags, AppError>;
        GetContact => Result<Option<Contact>, sqlx::Error>;
        GetRepoAgents => Result<Vec<RepoAgent>, sqlx::Error>;
    });
    casts!(SettingsActor, Cast {});
}

impl GenServer for SettingsActor {
    type Args = (
        SqlitePool,
        tokio::sync::watch::Sender<Mode>,
        tokio::sync::watch::Sender<Flags>,
        Ledger,
    );
    type Call = settings::Call;
    type Cast = settings::Cast;
    type Info = ();

    async fn init((pool, mode, flags, ledger): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        let token = StateFile::open(pool.connect_options().get_filename())
            .map_err(|e| format!("the sign-in file beside the database: {e}"))?;
        move_token(&pool, &token)
            .await
            .map_err(|e| format!("moving the sign-in out of the database: {e}"))?;
        // Not worth stopping Anvil for: the token is in its file, and the next start tries again.
        if let Err(e) = wipe(&pool).await {
            eprintln!(
                "anvil: wiping old sign-ins from the database failed, next start retries: {e}"
            );
        }
        Ok(Self {
            pool,
            token,
            mode,
            flags,
            ledger,
        })
    }
}

/// Moves the token an older Anvil kept in `settings` to its file: on the disk there before its row goes, so a crash at
/// any point keeps it. The row wins over the file: it is the same token, or an older Anvil ran since and saved a newer.
async fn move_token(pool: &SqlitePool, file: &StateFile) -> Result<(), sqlx::Error> {
    let Some(token) = get(pool, OLD_TOKEN).await? else {
        return Ok(());
    };
    file.write(&Secret(token))?;
    // Both in one statement: a database that held a token again needs wiping again.
    sqlx::query("DELETE FROM settings WHERE key IN (?, ?)")
        .bind(OLD_TOKEN)
        .bind(WIPED)
        .execute(pool)
        .await
        .map(drop)
}

/// Once: rewrites the database without its free pages, where SQLite leaves deleted values (the Forgejo tokens, and the
/// itsaplan key 0087 deleted), and empties the `-wal`, which holds the pages as they were.
async fn wipe(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    if get(pool, WIPED).await?.is_some() {
        return Ok(());
    }
    sqlx::query("VACUUM").execute(pool).await?;
    // Held up by a reader, it answers 1 in its first column and is no error.
    let (busy, _, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(pool)
        .await?;
    if busy != 0 {
        return Err(sqlx::Error::Protocol("the database is in use".into()));
    }
    put(pool, WIPED, "1").await
}

impl HandleCall<SetMode> for SettingsActor {
    async fn handle_call(&mut self, SetMode(to): SetMode, _: &Ctx<Self>) -> Reply<Self, SetMode> {
        let set = async {
            put(&self.pool, MODE, to.as_str()).await?;
            let before = self.mode.send_replace(to);
            Ok((load(&self.pool).await?, before))
        };
        Reply::now(set.await)
    }
}

impl HandleCall<SetFlag> for SettingsActor {
    async fn handle_call(
        &mut self,
        SetFlag(flag, on): SetFlag,
        _: &Ctx<Self>,
    ) -> Reply<Self, SetFlag> {
        let set = async {
            let before = self.flags.borrow().clone();
            if before.switched(flag) == Some(on) {
                return Ok(before);
            }
            let after = before.clone().with(flag, on);
            let name = |f: &Flags| match f.switched(flag) {
                None => "default",
                Some(true) => "on",
                Some(false) => "off",
            };
            let mut tx = crate::begin(&self.pool).await?;
            put(&mut *tx, FLAGS, &after.stored()).await?;
            let change = Change {
                subject: Subject::Flag,
                id: flag.as_str(),
                action: "switched",
                from: name(&before).into(),
                to: name(&after).into(),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
            self.ledger.commit(tx).await?;
            self.flags.send_replace(after.clone());
            Ok(after)
        };
        Reply::now(set.await)
    }
}

impl HandleCall<GetSettings> for SettingsActor {
    async fn handle_call(&mut self, _: GetSettings, _: &Ctx<Self>) -> Reply<Self, GetSettings> {
        Reply::now(load(&self.pool).await)
    }
}

impl HandleCall<GetContact> for SettingsActor {
    async fn handle_call(&mut self, _: GetContact, _: &Ctx<Self>) -> Reply<Self, GetContact> {
        Reply::now(contact(&self.pool).await)
    }
}

impl HandleCall<GetRepoAgents> for SettingsActor {
    async fn handle_call(&mut self, _: GetRepoAgents, _: &Ctx<Self>) -> Reply<Self, GetRepoAgents> {
        Reply::now(repo_agents(&self.pool).await)
    }
}

impl HandleCall<ForgejoAccess> for SettingsActor {
    async fn handle_call(&mut self, _: ForgejoAccess, _: &Ctx<Self>) -> Reply<Self, ForgejoAccess> {
        let read = async {
            let base = base(&self.pool).await?;
            Ok(base.zip(self.token.read()?))
        };
        Reply::now(read.await)
    }
}

impl HandleCall<SignIn> for SettingsActor {
    async fn handle_call(&mut self, _: SignIn, _: &Ctx<Self>) -> Reply<Self, SignIn> {
        let read = async { Ok((base(&self.pool).await?, self.token.read()?)) };
        Reply::now(read.await)
    }
}

impl HandleCall<KeepToken> for SettingsActor {
    async fn handle_call(&mut self, m: KeepToken, _: &Ctx<Self>) -> Reply<Self, KeepToken> {
        let keep = async {
            if base(&self.pool).await?.as_deref() != Some(m.base.as_str()) {
                return Err(AppError::Precondition(
                    "The Forgejo base URL changed meanwhile: sign in again.".into(),
                ));
            }
            Ok(self.token.write(&m.token).map_err(sqlx::Error::from)?)
        };
        Reply::now(keep.await)
    }
}

impl HandleCall<DropToken> for SettingsActor {
    async fn handle_call(&mut self, _: DropToken, _: &Ctx<Self>) -> Reply<Self, DropToken> {
        Reply::now(self.token.clear().map_err(|e| sqlx::Error::from(e).into()))
    }
}

impl HandleCall<UpdateSettings> for SettingsActor {
    async fn handle_call(
        &mut self,
        UpdateSettings(s): UpdateSettings,
        _: &Ctx<Self>,
    ) -> Reply<Self, UpdateSettings> {
        Reply::now(update(&self.pool, &self.token, *s).await)
    }
}

impl HandleCall<ChangeSetting> for SettingsActor {
    async fn handle_call(
        &mut self,
        ChangeSetting(c): ChangeSetting,
        _: &Ctx<Self>,
    ) -> Reply<Self, ChangeSetting> {
        Reply::now(change(&self.pool, &self.token, &self.ledger, c).await)
    }
}

/// Reads only the settings the UI may see; the token is never loaded here.
pub(crate) async fn load(pool: &SqlitePool) -> Result<Settings, sqlx::Error> {
    let url = get(pool, FORGEJO_BASE_URL).await?;
    let watched = get(pool, WATCHED_REPOS).await?;
    let days = get(pool, PR_INACTIVITY_DAYS).await?;
    Ok(Settings {
        forgejo_base_url: url.unwrap_or_default(),
        watched_repos: watched
            .and_then(|w| serde_json::from_str(&w).ok())
            .unwrap_or_default(),
        pr_inactivity_days: days
            .and_then(|d| d.parse().ok())
            .unwrap_or(pr_inactivity::DEFAULT_PR_INACTIVITY_DAYS),
        code_intelligence: code_intelligence_proto(&code_intelligence(pool).await?).into(),
        job_logs: job_logs(pool).await?.into(),
        ai: ai(pool).await?.into(),
        briefings: saved_ai(pool, BRIEFINGS).await?.into(),
        model_calls: ModelCalls {
            at_once: model_calls(pool).await?,
            ..Default::default()
        }
        .into(),
        review_limit: ReviewLimit {
            minutes: review_minutes(pool).await?,
            ..Default::default()
        }
        .into(),
        stall_limit: StallLimit {
            minutes: stall_minutes(pool).await?,
            ..Default::default()
        }
        .into(),
        terminals: terminals(pool).await?.into(),
        review_session: {
            let (kind, model) = review_session(pool).await?;
            Agent {
                kind: agent_kind(kind).into(),
                model,
                ..Default::default()
            }
            .into()
        },
        agents: {
            let c = contact(pool).await?;
            Agents {
                agents: agents(pool).await?,
                contact: c
                    .map_or(AgentKind::AGENT_KIND_UNSPECIFIED, |c| agent_kind(c.kind))
                    .into(),
                contact_decides: c.is_some_and(|c| c.decides),
                contact_merges: c.is_some_and(|c| c.merges),
                ..Default::default()
            }
            .into()
        },
        mode: mode(pool).await?.wire().into(),
        pair: pair_settings(pool).await?.into(),
        starred_repos: starred_repos(pool).await?,
        repo_agents: repo_agents(pool).await?,
        ..Default::default()
    })
}

/// The repositories starred on Local (`["<path>"]`).
async fn starred_repos(pool: &SqlitePool) -> Result<Vec<String>, sqlx::Error> {
    Ok(get(pool, STARRED_REPOS)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

/// Settings › Agents › Point of contact: the repository session of `kind` answers sessions' questions in the reader's
/// place; with `decides`, it also decides what waits on the reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    pub kind: Kind,
    pub decides: bool,
    /// "merges PRs": it may merge a queued item's PR once Anvil's gates pass. Only with `decides`.
    pub merges: bool,
}

/// The point of contact (`{"kind", "decides"}`), or none: the reader answers.
pub(crate) async fn contact(pool: &SqlitePool) -> Result<Option<Contact>, sqlx::Error> {
    let saved: serde_json::Value = get(pool, CONTACT)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let kind = saved["kind"]
        .as_str()
        .and_then(Kind::parse)
        .filter(|k| *k != Kind::Shell);
    Ok(kind.map(|kind| Contact {
        kind,
        decides: saved["decides"].as_bool().unwrap_or(false),
        merges: saved["decides"].as_bool().unwrap_or(false)
            && saved["merges"].as_bool().unwrap_or(false),
    }))
}

fn agent_kind(kind: Kind) -> AgentKind {
    match kind {
        Kind::Pi => AgentKind::AGENT_KIND_PI,
        Kind::Claude | Kind::Shell => AgentKind::AGENT_KIND_CLAUDE,
    }
}

/// Settings › Agents (`[{"kind", "model"}]`): the agents that take queued work, in order.
pub(crate) async fn agents(pool: &SqlitePool) -> Result<Vec<Agent>, sqlx::Error> {
    let saved: Vec<serde_json::Value> = get(pool, AGENTS)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(saved.iter().filter_map(stored_agent).collect())
}

/// An agent as `agent_json` stored it.
fn stored_agent(a: &serde_json::Value) -> Option<Agent> {
    let kind = match a.get("kind")?.as_str()? {
        "claude" => AgentKind::AGENT_KIND_CLAUDE,
        "pi" => AgentKind::AGENT_KIND_PI,
        _ => return None,
    };
    Some(Agent {
        kind: kind.into(),
        model: a.get("model")?.as_str()?.to_owned(),
        ..Default::default()
    })
}

/// `{"kind", "model"}`; refused with no CLI.
fn agent_json(agent: &Agent) -> Result<serde_json::Value, AppError> {
    let kind = match agent.kind.as_known() {
        Some(AgentKind::AGENT_KIND_CLAUDE) => Kind::Claude,
        Some(AgentKind::AGENT_KIND_PI) => Kind::Pi,
        _ => {
            return Err(AppError::Invalid(
                "Each agent needs a CLI: Claude Code or pi.".into(),
            ));
        }
    };
    Ok(serde_json::json!({ "kind": kind.as_str(), "model": agent.model.trim() }))
}

/// The repositories' default agents (`{"<main checkout>": {"kind", "model"}}`).
async fn repo_agents(pool: &SqlitePool) -> Result<Vec<RepoAgent>, sqlx::Error> {
    let saved: std::collections::BTreeMap<String, serde_json::Value> = get(pool, REPO_AGENTS)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(saved
        .into_iter()
        .filter_map(|(cwd, a)| {
            Some(RepoAgent {
                cwd,
                agent: stored_agent(&a)?.into(),
                ..Default::default()
            })
        })
        .collect())
}

/// Sets a repository's default agent, or clears it. Recorded in the ledger, whose revision runs the work queue again:
/// an item may wait for the old one.
async fn set_repo_agent(pool: &SqlitePool, ledger: &Ledger, r: RepoAgent) -> Result<(), AppError> {
    if r.cwd.is_empty() {
        return Err(AppError::Invalid("Name the repository's folder.".into()));
    }
    let to = r.agent.as_option().map(agent_json).transpose()?;
    let mut all = serde_json::Map::new();
    for known in repo_agents(pool).await? {
        if let Some(a) = known.agent.as_option() {
            all.insert(known.cwd.clone(), agent_json(a)?);
        }
    }
    let from = match &to {
        Some(a) => all.insert(r.cwd.clone(), a.clone()),
        None => all.remove(&r.cwd),
    };
    if from == to {
        return Ok(());
    }
    let mut tx = crate::begin(pool).await?;
    put(
        &mut *tx,
        REPO_AGENTS,
        &serde_json::Value::Object(all).to_string(),
    )
    .await?;
    let change = Change {
        subject: Subject::Repo,
        id: &r.cwd,
        action: "default_agent",
        from: serde_json::json!({ "agent": from }),
        to: serde_json::json!({ "agent": to }),
    };
    ledger::record(&mut tx, &Actor::Reader, change).await?;
    ledger.commit(tx).await?;
    Ok(())
}

/// The default agent of the repository `cwd` is in, if it has one.
pub(crate) async fn repo_agent(
    settings: &Handle<SettingsActor>,
    cwd: &str,
) -> Result<Option<Agent>, AppError> {
    let all = settings
        .send(GetRepoAgents)
        .await
        .map_err(|_| settings_down())??;
    // Most have none set: no git then.
    if all.is_empty() {
        return Ok(None);
    }
    let main = main_folder(cwd).await;
    Ok(all
        .into_iter()
        .find(|r| r.cwd == main)
        .and_then(|r| r.agent.into_option()))
}

/// The folder a repository's default agent is kept by: its main checkout's, or `cwd` itself outside git.
pub(crate) async fn main_folder(cwd: &str) -> String {
    let main = crate::local::main_checkout(cwd).await;
    let main = main.unwrap_or_else(|_| cwd.trim_end_matches('/').to_owned());
    std::fs::canonicalize(&main).map_or(main, |p| p.to_string_lossy().into_owned())
}

/// Settings › Terminals (`{"claude", "pi"}`): the commands agent terminals start; empty runs the default.
pub(crate) async fn terminals(pool: &SqlitePool) -> Result<Terminals, sqlx::Error> {
    let saved: serde_json::Value = get(pool, TERMINALS)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let s = |k: &str| {
        saved
            .get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(Terminals {
        claude_command: s("claude"),
        pi_command: s("pi"),
        ..Default::default()
    })
}

/// How many model calls run at once (G8): Settings › Calls at once per model, 1 when unset.
pub(crate) async fn model_calls(pool: &SqlitePool) -> Result<u32, sqlx::Error> {
    Ok(get(pool, MODEL_CALLS)
        .await?
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_MODEL_CALLS))
}

/// The most model calls Settings allows at once.
pub const MAX_MODEL_CALLS: u32 = 8;

/// How long one AI review may run (Settings › AI › Review time limit), in minutes: 120 when unset.
pub(crate) async fn review_minutes(pool: &SqlitePool) -> Result<u32, sqlx::Error> {
    Ok(get(pool, REVIEW_LIMIT)
        .await?
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|m| *m > 0)
        .unwrap_or(DEFAULT_REVIEW_MINUTES))
}

/// Settings › AI › Review sessions (`{"kind", "model"}`): the CLI and model a group's review session runs; pi with
/// Settings › AI's model when unset.
pub(crate) async fn review_session(pool: &SqlitePool) -> Result<(Kind, String), sqlx::Error> {
    let saved: serde_json::Value = get(pool, REVIEW_SESSION)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let kind = match saved["kind"].as_str() {
        Some("claude") => Kind::Claude,
        _ => Kind::Pi,
    };
    Ok((kind, saved["model"].as_str().unwrap_or_default().to_owned()))
}

/// A review's time limit when Settings sets none: 2 hours.
pub const DEFAULT_REVIEW_MINUTES: u32 = 120;
/// The longest review time limit Settings allows: a day.
pub const MAX_REVIEW_MINUTES: u32 = 24 * 60;

/// How long a model call may go silent before Anvil retries the session (Settings › AI › Stall limit), in minutes:
/// 5 when unset.
pub(crate) async fn stall_minutes(pool: &SqlitePool) -> Result<u32, sqlx::Error> {
    Ok(get(pool, STALL_LIMIT)
        .await?
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|m| *m > 0)
        .unwrap_or(DEFAULT_STALL_MINUTES)
        .min(MAX_STALL_MINUTES))
}

/// A model call's silence limit when Settings sets none: 5 minutes.
pub const DEFAULT_STALL_MINUTES: u32 = 5;
/// The longest stall limit Settings allows: a day.
pub const MAX_STALL_MINUTES: u32 = 24 * 60;

/// Settings › AI (`{"model", "thinking"}`): defaults for a new chat.
pub(crate) async fn ai(pool: &SqlitePool) -> Result<Ai, sqlx::Error> {
    saved_ai(pool, AI).await
}

/// The model briefings use: Settings › Briefings, else the chat default with thinking off.
pub(crate) async fn briefing_ai(pool: &SqlitePool) -> Result<Ai, sqlx::Error> {
    let b = saved_ai(pool, BRIEFINGS).await?;
    if !b.model.is_empty() {
        return Ok(b);
    }
    Ok(Ai {
        thinking: "off".into(),
        ..ai(pool).await?
    })
}

async fn saved_ai(pool: &SqlitePool, key: &str) -> Result<Ai, sqlx::Error> {
    let saved: serde_json::Value = get(pool, key)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let s = |k: &str| {
        saved
            .get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(Ai {
        model: s("model"),
        thinking: s("thinking"),
        ..Default::default()
    })
}

/// Settings › Pair's default per-answer budget for searches and fetches.
pub const DEFAULT_PAIR_BUDGET: u32 = 3;
/// The largest per-answer search or fetch budget Settings › Pair accepts.
pub const MAX_PAIR_BUDGET: u32 = 20;

/// Settings › Pair (`{"model", "thinking", "maxSearches", "maxFetches"}`). Unset or invalid budgets load as the
/// default 3; 0 is valid and means no tool calls.
async fn pair_settings(pool: &SqlitePool) -> Result<PairSettings, sqlx::Error> {
    let saved: serde_json::Value = get(pool, PAIR)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let budget = |k: &str| {
        saved
            .get(k)
            .and_then(serde_json::Value::as_u64)
            .filter(|n| *n <= u64::from(MAX_PAIR_BUDGET))
            .map(|n| n as u32)
            .unwrap_or(DEFAULT_PAIR_BUDGET)
    };
    Ok(PairSettings {
        model: saved
            .get("model")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        thinking: saved
            .get("thinking")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        max_searches: budget("maxSearches"),
        max_fetches: budget("maxFetches"),
        ..Default::default()
    })
}

/// Job logs kept when Settings › Job logs was never saved.
const JOB_LOG_DAYS: u32 = 30;
const JOB_LOG_MB: u32 = 500;

/// Settings › Job logs (`{"maxAgeDays", "maxTotalMb"}`); 0 keeps everything, unset is the default limit.
pub(crate) async fn job_logs(pool: &SqlitePool) -> Result<JobLogs, sqlx::Error> {
    let saved: serde_json::Value = get(pool, JOB_LOGS)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let n = |k: &str, default: u32| {
        saved
            .get(k)
            .and_then(serde_json::Value::as_u64)
            .map_or(default, |n| n as u32)
    };
    Ok(JobLogs {
        max_age_days: n("maxAgeDays", JOB_LOG_DAYS),
        max_total_mb: n("maxTotalMb", JOB_LOG_MB),
        ..Default::default()
    })
}

/// Settings › Code intelligence, as saved (`{"enabled", "showScope", "disabled"}`), normalized.
pub(crate) async fn code_intelligence(
    pool: &SqlitePool,
) -> Result<CodeIntelligenceSettings, sqlx::Error> {
    let saved = get(pool, CODE_INTELLIGENCE).await?;
    let value = saved
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::Value::Null);
    Ok(code_intelligence_settings(&value))
}

fn code_intelligence_proto(c: &CodeIntelligenceSettings) -> CodeIntelligence {
    CodeIntelligence {
        enabled: c.enabled,
        show_scope: c.show_scope,
        disabled_languages: c.disabled.iter().map(|l| l.as_str().to_owned()).collect(),
        ..Default::default()
    }
}

/// The saved form of an update; unknown languages are dropped, as on load.
fn code_intelligence_json(c: &CodeIntelligence) -> String {
    let disabled: Vec<SyntaxLanguage> = c
        .disabled_languages
        .iter()
        .filter_map(|l| SyntaxLanguage::parse(l))
        .collect();
    let value = serde_json::json!({ "enabled": c.enabled, "showScope": c.show_scope, "disabled": disabled });
    value.to_string()
}

/// `owner/name`, trimmed, deduplicated case-insensitively, in the order typed.
fn watched_repos(raw: &[String]) -> Result<Vec<String>, AppError> {
    let mut out: Vec<String> = vec![];
    for repo in raw.iter().map(|r| r.trim()).filter(|r| !r.is_empty()) {
        let valid = repo.split('/').count() == 2
            && repo.split('/').all(|p| !p.is_empty())
            && !repo.contains(char::is_whitespace);
        if !valid {
            return Err(AppError::Invalid(format!(
                "Watched repositories are written owner/name, one per line: {repo}"
            )));
        }
        if !out.iter().any(|r| r.eq_ignore_ascii_case(repo)) {
            out.push(repo.to_owned());
        }
    }
    Ok(out)
}

/// Empty clears the setting; anything else must be an http(s) URL.
fn forgejo_url(raw: &str) -> Result<String, AppError> {
    match raw.trim() {
        "" => Ok(String::new()),
        raw => crate::forge::base_url(raw).map_err(AppError::Invalid),
    }
}

/// One change, through `update`'s checks and write: the stored settings it always writes, and the changed part alone.
async fn change(
    pool: &SqlitePool,
    token: &StateFile,
    ledger: &Ledger,
    change: SettingChange,
) -> Result<Changed, AppError> {
    let stored = load(pool).await?;
    let mut code = stored.code_intelligence.into_option().unwrap_or_default();
    let mut logs = stored.job_logs.into_option().unwrap_or_default();
    let mut pair = stored.pair.into_option().unwrap_or_default();
    let mut commands = stored.terminals.into_option().unwrap_or_default();
    let mut s = Settings {
        forgejo_base_url: stored.forgejo_base_url,
        watched_repos: stored.watched_repos,
        pr_inactivity_days: stored.pr_inactivity_days,
        ..Default::default()
    };
    match change {
        SettingChange::ForgejoAddress(a) => {
            let signs_out = forgejo_url(&a.url)? != s.forgejo_base_url
                && token.read().map_err(sqlx::Error::from)?.is_some();
            if signs_out && !a.sign_out {
                return Err(AppError::Precondition(
                    "A different address signs you out of Forgejo: agree to that first.".into(),
                ));
            }
            s.forgejo_base_url = a.url;
        }
        SettingChange::WatchedRepos(w) => s.watched_repos = w.repos,
        SettingChange::PrInactivityDays(days) => s.pr_inactivity_days = days,
        SettingChange::JobLogDays(days) => {
            logs.max_age_days = days;
            s.job_logs = logs.into();
        }
        SettingChange::JobLogMb(mb) => {
            logs.max_total_mb = mb;
            s.job_logs = logs.into();
        }
        SettingChange::Ai(a) => s.ai = (*a).into(),
        SettingChange::Briefings(a) => s.briefings = (*a).into(),
        SettingChange::Pair(a) => {
            pair.model = a.model;
            pair.thinking = a.thinking;
            s.pair = pair.into();
        }
        SettingChange::PairSearches(n) => {
            pair.max_searches = n;
            s.pair = pair.into();
        }
        SettingChange::PairFetches(n) => {
            pair.max_fetches = n;
            s.pair = pair.into();
        }
        SettingChange::ModelCalls(at_once) => {
            s.model_calls = ModelCalls {
                at_once,
                ..Default::default()
            }
            .into();
        }
        SettingChange::ReviewMinutes(minutes) => {
            s.review_limit = ReviewLimit {
                minutes,
                ..Default::default()
            }
            .into();
        }
        SettingChange::StallMinutes(minutes) => {
            s.stall_limit = StallLimit {
                minutes,
                ..Default::default()
            }
            .into();
        }
        SettingChange::ReviewSession(a) => s.review_session = (*a).into(),
        SettingChange::ClaudeCommand(c) => {
            commands.claude_command = c;
            s.terminals = commands.into();
        }
        SettingChange::PiCommand(c) => {
            commands.pi_command = c;
            s.terminals = commands.into();
        }
        SettingChange::Agents(c) => {
            let now = stored.agents.into_option().unwrap_or_default();
            if c.was.into_option().unwrap_or_default() != now {
                return Ok(Changed::AgentsElsewhere(now));
            }
            s.agents = c.agents;
        }
        SettingChange::CodeStructure(on) => {
            code.enabled = on;
            s.code_intelligence = code.into();
        }
        SettingChange::WholeFunction(on) => {
            code.show_scope = on;
            s.code_intelligence = code.into();
        }
        SettingChange::Language(l) => {
            let Some(language) = SyntaxLanguage::parse(&l.language) else {
                return Err(AppError::Invalid(format!(
                    "Anvil doesn't know the language {}.",
                    l.language
                )));
            };
            code.disabled_languages.retain(|d| d != language.as_str());
            if !l.on {
                code.disabled_languages.push(language.as_str().to_owned());
            }
            s.code_intelligence = code.into();
        }
        SettingChange::Star(c) => {
            let mut starred = stored.starred_repos;
            for path in c.paths {
                match starred.iter().position(|p| *p == path) {
                    None if c.on => starred.push(path),
                    Some(at) if !c.on => drop(starred.remove(at)),
                    _ => {}
                }
            }
            put(pool, STARRED_REPOS, &serde_json::json!(starred).to_string()).await?;
            return Ok(Changed::Saved(Box::new(load(pool).await?)));
        }
        SettingChange::RepoAgent(r) => {
            set_repo_agent(pool, ledger, *r).await?;
            return Ok(Changed::Saved(Box::new(load(pool).await?)));
        }
    }
    Ok(Changed::Saved(Box::new(update(pool, token, s).await?)))
}

async fn update(pool: &SqlitePool, token: &StateFile, s: Settings) -> Result<Settings, AppError> {
    let url = forgejo_url(&s.forgejo_base_url)?;
    let watched =
        serde_json::to_string(&watched_repos(&s.watched_repos)?).expect("strings serialize");
    if s.pr_inactivity_days > pr_inactivity::MAX_PR_INACTIVITY_DAYS {
        return Err(AppError::Invalid(format!(
            "Inactivity days must be at most {}.",
            pr_inactivity::MAX_PR_INACTIVITY_DAYS
        )));
    }
    let mut tx = crate::begin(pool).await?;
    let mut rows = vec![
        (WATCHED_REPOS, watched),
        (PR_INACTIVITY_DAYS, s.pr_inactivity_days.to_string()),
    ];
    // Unset: left as it is, so a form without these switches cannot reset them.
    if let Some(c) = s.code_intelligence.as_option() {
        rows.push((CODE_INTELLIGENCE, code_intelligence_json(c)));
    }
    if let Some(j) = s.job_logs.as_option() {
        let value =
            serde_json::json!({ "maxAgeDays": j.max_age_days, "maxTotalMb": j.max_total_mb });
        rows.push((JOB_LOGS, value.to_string()));
    }
    if let Some(m) = s.model_calls.as_option() {
        if m.at_once > MAX_MODEL_CALLS {
            return Err(AppError::Invalid(format!(
                "Calls at once per model must be at most {MAX_MODEL_CALLS}."
            )));
        }
        rows.push((MODEL_CALLS, m.at_once.max(1).to_string()));
    }
    if let Some(r) = s.review_limit.as_option() {
        if r.minutes > MAX_REVIEW_MINUTES {
            return Err(AppError::Invalid(format!(
                "A review's time limit must be at most {MAX_REVIEW_MINUTES} minutes."
            )));
        }
        let minutes = if r.minutes == 0 {
            DEFAULT_REVIEW_MINUTES
        } else {
            r.minutes
        };
        rows.push((REVIEW_LIMIT, minutes.to_string()));
    }
    if let Some(l) = s.stall_limit.as_option() {
        if l.minutes > MAX_STALL_MINUTES {
            return Err(AppError::Invalid(format!(
                "The stall limit must be at most {MAX_STALL_MINUTES} minutes."
            )));
        }
        let minutes = if l.minutes == 0 {
            DEFAULT_STALL_MINUTES
        } else {
            l.minutes
        };
        rows.push((STALL_LIMIT, minutes.to_string()));
    }
    if let Some(t) = s.terminals.as_option() {
        for c in [&t.claude_command, &t.pi_command] {
            if shlex::split(c).is_none() {
                return Err(AppError::Invalid(format!("Cannot read the command: {c}")));
            }
        }
        let value =
            serde_json::json!({ "claude": t.claude_command.trim(), "pi": t.pi_command.trim() });
        rows.push((TERMINALS, value.to_string()));
    }
    if let Some(r) = s.review_session.as_option() {
        let kind = match r.kind.as_known() {
            Some(AgentKind::AGENT_KIND_CLAUDE) => Kind::Claude,
            _ => Kind::Pi,
        };
        let value = serde_json::json!({ "kind": kind.as_str(), "model": r.model.trim() });
        rows.push((REVIEW_SESSION, value.to_string()));
    }
    if let Some(a) = s.agents.as_option() {
        let mut saved = Vec::new();
        for agent in &a.agents {
            saved.push(agent_json(agent)?);
        }
        rows.push((AGENTS, serde_json::Value::Array(saved).to_string()));
        let kind = match a.contact.as_known() {
            Some(AgentKind::AGENT_KIND_CLAUDE) => Some(Kind::Claude),
            Some(AgentKind::AGENT_KIND_PI) => Some(Kind::Pi),
            _ => None,
        };
        // No contact: nothing to decide either.
        let value = serde_json::json!({
            "kind": kind.map(Kind::as_str),
            "decides": kind.is_some() && a.contact_decides,
            "merges": kind.is_some() && a.contact_decides && a.contact_merges,
        });
        rows.push((CONTACT, value.to_string()));
    }
    if let Some(p) = s.pair.as_option() {
        if p.max_searches > MAX_PAIR_BUDGET {
            return Err(AppError::Invalid(format!(
                "Pair searches per answer must be at most {MAX_PAIR_BUDGET}."
            )));
        }
        if p.max_fetches > MAX_PAIR_BUDGET {
            return Err(AppError::Invalid(format!(
                "Pair fetches per answer must be at most {MAX_PAIR_BUDGET}."
            )));
        }
        let value = serde_json::json!({
            "model": p.model.trim(),
            "thinking": p.thinking.trim(),
            "maxSearches": p.max_searches,
            "maxFetches": p.max_fetches,
        });
        rows.push((PAIR, value.to_string()));
    }
    for (key, a) in [(AI, s.ai.as_option()), (BRIEFINGS, s.briefings.as_option())] {
        if let Some(a) = a {
            rows.push((
                key,
                serde_json::json!({ "model": a.model, "thinking": a.thinking }).to_string(),
            ));
        }
    }
    for (key, value) in rows {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&mut *tx)
        .await?;
    }
    let old: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(FORGEJO_BASE_URL)
        .fetch_optional(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(FORGEJO_BASE_URL)
    .bind(&url)
    .execute(&mut *tx)
    .await?;
    // A token belongs to the host that issued it: never send it to a different one. Gone before the new URL is saved, so
    // a failure in between signs the reader out.
    if old.as_deref().unwrap_or_default() != url {
        token.clear().map_err(sqlx::Error::from)?;
    }
    tx.commit().await?;
    Ok(load(pool).await?)
}

/// Signs in to Forgejo: has a token kept (by `SettingsActor`) only after Forgejo accepts it, and never hands it out.
pub struct AuthActor {
    settings: Handle<SettingsActor>,
}

pub struct GetAuth;

pub struct SetToken(pub Secret);

pub struct ClearToken;

pub mod auth {
    use super::*;
    // Each asks Forgejo, whose client bounds the wait.
    requests!(AuthActor, Call {
        GetAuth => Result<AuthStatus, AppError>, timeout = INFINITY;
        SetToken => Result<AuthStatus, AppError>, timeout = INFINITY;
        ClearToken => Result<AuthStatus, AppError>;
    });
    casts!(AuthActor, Cast {});
}

impl GenServer for AuthActor {
    type Args = Handle<SettingsActor>;
    type Call = auth::Call;
    type Cast = auth::Cast;
    type Info = ();

    async fn init(settings: Handle<SettingsActor>, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self { settings })
    }
}

// Nothing here is state: a worker asks Forgejo and answers, so a slow Forgejo never holds the mailbox.
impl HandleCall<GetAuth> for AuthActor {
    async fn handle_call(&mut self, _: GetAuth, _: &Ctx<Self>) -> Reply<Self, GetAuth> {
        let settings = self.settings.clone();
        Reply::off(async move { get_auth(&settings).await })
    }
}

impl HandleCall<SetToken> for AuthActor {
    async fn handle_call(
        &mut self,
        SetToken(token): SetToken,
        _: &Ctx<Self>,
    ) -> Reply<Self, SetToken> {
        let settings = self.settings.clone();
        Reply::off(async move { set_token(&settings, token).await })
    }
}

impl HandleCall<ClearToken> for AuthActor {
    async fn handle_call(&mut self, _: ClearToken, _: &Ctx<Self>) -> Reply<Self, ClearToken> {
        let cleared = self
            .settings
            .send(DropToken)
            .await
            .unwrap_or_else(|_| Err(settings_down()));
        Reply::now(cleared.map(|()| AuthStatus::default()))
    }
}

pub(crate) async fn base(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    Ok(get(pool, FORGEJO_BASE_URL).await?.filter(|u| !u.is_empty()))
}

/// Sign-in calls only `/user` and `/version`: a 404 there means the base URL is wrong, not that a PR is missing.
fn auth_message(f: &HostFailure) -> String {
    match f {
        HostFailure::NotFound => "No Forgejo API at this base URL. Check the URL; Anvil cannot reach an instance served under a sub-path.".into(),
        f => access_message(f, None),
    }
}

async fn probe(base: &str, token: &Secret) -> Result<AuthStatus, HostFailure> {
    let who = crate::forge::identify(base, token).await?;
    Ok(AuthStatus {
        has_token: true,
        login: who.login,
        forgejo_version: who.version,
        ..Default::default()
    })
}

fn settings_down() -> AppError {
    AppError::Precondition("Anvil's settings are not running.".into())
}

async fn get_auth(settings: &Handle<SettingsActor>) -> Result<AuthStatus, AppError> {
    let (base, token) = settings.send(SignIn).await.map_err(|_| settings_down())??;
    let Some(token) = token else {
        return Ok(AuthStatus::default());
    };
    let problem = match base {
        None => "Set the Forgejo base URL to use the stored token.".to_owned(),
        Some(url) => match probe(&url, &token).await {
            Ok(status) => return Ok(status),
            Err(f) => auth_message(&f),
        },
    };
    Ok(AuthStatus {
        has_token: true,
        problem,
        ..Default::default()
    })
}

async fn set_token(
    settings: &Handle<SettingsActor>,
    token: Secret,
) -> Result<AuthStatus, AppError> {
    let token = Secret(token.0.trim().to_owned());
    if token.0.is_empty() {
        return Err(AppError::Invalid("Enter an access token.".into()));
    }
    let (base, _) = settings.send(SignIn).await.map_err(|_| settings_down())??;
    let Some(base) = base else {
        return Err(AppError::Precondition(
            "Set the Forgejo base URL before entering a token.".into(),
        ));
    };
    let status = probe(&base, &token)
        .await
        .map_err(|f| AppError::Host(auth_message(&f), f))?;
    settings
        .send(KeepToken { base, token })
        .await
        .map_err(|_| settings_down())??;
    Ok(status)
}

/// Events pushed to the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Tick(u64),
    Queue(Arc<QueueSnapshot>),
}

/// Fans domain events out to every open stream.
pub struct EventBus {
    tick_every: Duration,
    tick: u64,
    subscribers: Vec<mpsc::UnboundedSender<Event>>,
    /// The latest queue snapshot, replayed to each new subscriber so a fresh page has the queue at once.
    queue: Option<Arc<QueueSnapshot>>,
}

impl EventBus {
    pub fn new(tick_every: Duration) -> Self {
        Self {
            tick_every,
            tick: 0,
            subscribers: Vec::new(),
            queue: None,
        }
    }

    fn broadcast(&mut self, event: Event) {
        // A send fails only when the stream was dropped: forget that subscriber.
        self.subscribers.retain(|s| s.send(event.clone()).is_ok());
    }
}

pub struct Subscribe;

/// Sends a domain event to every open stream.
pub struct Publish(pub Event);

pub mod bus {
    use super::*;
    requests!(EventBus, Call {
        Subscribe => mpsc::UnboundedReceiver<Event>;
    });
    casts!(EventBus, Cast { Publish });

    pub struct Tick;
}

/// A restart drops the subscribers: their streams end and the pages reconnect, getting the latest queue again.
impl GenServer for EventBus {
    type Args = Duration;
    type Call = bus::Call;
    type Cast = bus::Cast;
    type Info = bus::Tick;

    async fn init(tick_every: Duration, me: &Ctx<Self>) -> Result<Self, String> {
        me.send_after(tick_every, bus::Tick);
        Ok(Self::new(tick_every))
    }

    async fn handle_info(&mut self, _: bus::Tick, me: &Ctx<Self>) -> Flow {
        self.tick += 1;
        self.broadcast(Event::Tick(self.tick));
        me.send_after(self.tick_every, bus::Tick);
        Flow::Continue
    }
}

impl HandleCall<Subscribe> for EventBus {
    async fn handle_call(&mut self, _: Subscribe, _: &Ctx<Self>) -> Reply<Self, Subscribe> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Some(q) = &self.queue {
            // Cannot fail: the receiver is `rx`, still here.
            let _ = tx.send(Event::Queue(q.clone()));
        }
        self.subscribers.push(tx);
        Reply::now(rx)
    }
}

impl HandleCast<Publish> for EventBus {
    async fn handle_cast(&mut self, Publish(event): Publish, _: &Ctx<Self>) -> Flow {
        if let Event::Queue(q) = &event {
            self.queue = Some(q.clone());
        }
        self.broadcast(event);
        Flow::Continue
    }
}
