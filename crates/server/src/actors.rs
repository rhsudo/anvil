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

use crate::forge::Secret;
use crate::otp::{Ctx, Flow, GenServer, HandleCall, HandleCast, INFINITY, Reply};
use crate::proto::anvil::v1::{
    Agent, AgentKind, Agents, Ai, AuthStatus, CodeIntelligence, JobLogs, ModelCalls, PairSettings,
    QueueSnapshot, ReviewLimit, Settings, StallLimit, Terminals,
};
use crate::{casts, requests};

const FORGEJO_BASE_URL: &str = "forgejo_base_url";
const FORGEJO_TOKEN: &str = "forgejo_token";
const WATCHED_REPOS: &str = "watched_repos";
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
const CONTACT: &str = "contact";
const MODE: &str = "mode";
const PAIR: &str = "pair";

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

pub(crate) async fn put(pool: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await
    .map(drop)
}

/// Owns settings persistence: one writer, so updates never interleave.
pub struct SettingsActor {
    pub pool: SqlitePool,
    /// The mode's pushed copy, for the agent and the terminals; only `SetMode` sends on it, after the row is written.
    mode: tokio::sync::watch::Sender<Mode>,
}

/// The new mode: the settings after it, and the mode before.
pub struct SetMode(pub Mode);

pub struct GetSettings;

/// Forgejo's base URL and token, when both are set. Answered only to `forge::Forges`.
pub struct ForgejoAccess;

/// Boxed: `Settings` is large, and a message is as large as its server's largest.
pub struct UpdateSettings(pub Box<Settings>);

/// Settings › Agents' point of contact and its switches, read now (`contact_status`).
pub struct GetContact;

pub mod settings {
    use super::*;
    requests!(SettingsActor, Call {
        GetSettings => Result<Settings, sqlx::Error>;
        ForgejoAccess => Result<Option<(String, Secret)>, sqlx::Error>;
        UpdateSettings => Result<Settings, AppError>;
        SetMode => Result<(Settings, Mode), AppError>;
        GetContact => Result<Option<Contact>, sqlx::Error>;
    });
    casts!(SettingsActor, Cast {});
}

impl GenServer for SettingsActor {
    type Args = (SqlitePool, tokio::sync::watch::Sender<Mode>);
    type Call = settings::Call;
    type Cast = settings::Cast;
    type Info = ();

    async fn init((pool, mode): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self { pool, mode })
    }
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

impl HandleCall<ForgejoAccess> for SettingsActor {
    async fn handle_call(&mut self, _: ForgejoAccess, _: &Ctx<Self>) -> Reply<Self, ForgejoAccess> {
        let read = async {
            Ok(
                match (
                    base(&self.pool).await?,
                    get(&self.pool, FORGEJO_TOKEN).await?,
                ) {
                    (Some(base), Some(token)) => Some((base, Secret(token))),
                    _ => None,
                },
            )
        };
        Reply::now(read.await)
    }
}

impl HandleCall<UpdateSettings> for SettingsActor {
    async fn handle_call(
        &mut self,
        UpdateSettings(s): UpdateSettings,
        _: &Ctx<Self>,
    ) -> Reply<Self, UpdateSettings> {
        Reply::now(update(&self.pool, *s).await)
    }
}

/// Reads only the settings the UI may see; the token row is never loaded here.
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
        ..Default::default()
    })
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
    Ok(saved
        .iter()
        .filter_map(|a| {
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
        })
        .collect())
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

async fn update(pool: &SqlitePool, s: Settings) -> Result<Settings, AppError> {
    // Empty clears the setting; anything else must be an http(s) URL.
    let url = match s.forgejo_base_url.trim() {
        "" => String::new(),
        raw => crate::forge::base_url(raw).map_err(AppError::Invalid)?,
    };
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
            let kind = match agent.kind.as_known() {
                Some(AgentKind::AGENT_KIND_CLAUDE) => "claude",
                Some(AgentKind::AGENT_KIND_PI) => "pi",
                _ => {
                    return Err(AppError::Invalid(
                        "Each agent needs a CLI: Claude Code or pi.".into(),
                    ));
                }
            };
            saved.push(serde_json::json!({ "kind": kind, "model": agent.model.trim() }));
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
    // A token belongs to the host that issued it: never send it to a different one.
    if old.as_deref().unwrap_or_default() != url {
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(FORGEJO_TOKEN)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(load(pool).await?)
}

/// Owns the Forgejo token: stores it only after Forgejo accepts it, and never hands it out.
pub struct AuthActor {
    pub pool: SqlitePool,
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
    type Args = SqlitePool;
    type Call = auth::Call;
    type Cast = auth::Cast;
    type Info = ();

    async fn init(pool: SqlitePool, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self { pool })
    }
}

// Nothing here is state: a worker asks Forgejo and answers, so a slow Forgejo never holds the mailbox.
impl HandleCall<GetAuth> for AuthActor {
    async fn handle_call(&mut self, _: GetAuth, _: &Ctx<Self>) -> Reply<Self, GetAuth> {
        let pool = self.pool.clone();
        Reply::off(async move { get_auth(&pool).await })
    }
}

impl HandleCall<SetToken> for AuthActor {
    async fn handle_call(
        &mut self,
        SetToken(token): SetToken,
        _: &Ctx<Self>,
    ) -> Reply<Self, SetToken> {
        let pool = self.pool.clone();
        Reply::off(async move { set_token(&pool, token).await })
    }
}

impl HandleCall<ClearToken> for AuthActor {
    async fn handle_call(&mut self, _: ClearToken, _: &Ctx<Self>) -> Reply<Self, ClearToken> {
        Reply::now(clear_token(&self.pool).await)
    }
}

pub(crate) async fn base(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    Ok(get(pool, FORGEJO_BASE_URL).await?.filter(|u| !u.is_empty()))
}

/// The Forgejo base url while signed in (a base and a token kept); sign-out clears only the token.
pub(crate) async fn signed_in_base(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    let token = get(pool, FORGEJO_TOKEN)
        .await?
        .is_some_and(|t| !t.is_empty());
    Ok(base(pool).await?.filter(|_| token))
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

async fn get_auth(pool: &SqlitePool) -> Result<AuthStatus, AppError> {
    let Some(token) = get(pool, FORGEJO_TOKEN).await?.map(Secret) else {
        return Ok(AuthStatus::default());
    };
    let problem = match base(pool).await? {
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

async fn set_token(pool: &SqlitePool, token: Secret) -> Result<AuthStatus, AppError> {
    let token = Secret(token.0.trim().to_owned());
    if token.0.is_empty() {
        return Err(AppError::Invalid("Enter an access token.".into()));
    }
    let Some(url) = base(pool).await? else {
        return Err(AppError::Precondition(
            "Set the Forgejo base URL before entering a token.".into(),
        ));
    };
    let status = probe(&url, &token)
        .await
        .map_err(|f| AppError::Host(auth_message(&f), f))?;
    put(pool, FORGEJO_TOKEN, &token.0).await?;
    Ok(status)
}

async fn clear_token(pool: &SqlitePool) -> Result<AuthStatus, AppError> {
    sqlx::query("DELETE FROM settings WHERE key = ?")
        .bind(FORGEJO_TOKEN)
        .execute(pool)
        .await?;
    Ok(AuthStatus::default())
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
