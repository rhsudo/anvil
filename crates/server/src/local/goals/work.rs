//! The work queue: issues the reader queued, per repository, in order (`work_queue`). Only the goals server touches
//! it: the runner that starts its goals lives here too. Every change renumbers the repository's items and publishes the
//! whole list.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{GoalsServer, goal, now_ms};
use crate::actors::AppError;
use crate::local::inbox::Settles;
use crate::local::ledger::{self, Actor, Change, Subject};
use crate::local::proposals::readers_alone;
use crate::local::terminals::Terminals;
use crate::otp::{Ctx, HandleCall, Reply};
use crate::proto::anvil::v1 as pb;
use crate::proto::anvil::v1::{
    Agent, AgentKind, AgentSource, Orchestration, WatchTerminalsResponse, WatchWorkResponse,
    WorkControl, WorkItem, WorkRepository, WorkState,
};
use anvil_core::local::goal::{Owner, Progress, SetupBy};
use anvil_core::local::issue::{State as IssueState, Type as IssueType};
use anvil_core::local::terminal::Kind;
use tokio::sync::watch;

/// A queue item's ledger subject and id: its issue's, or its lane's.
fn subject_of(item: &Owner) -> (Subject, String) {
    match item {
        Owner::Issue(id) => (Subject::Issue, id.clone()),
        Owner::Lane(id) => (Subject::Lane, id.to_string()),
    }
}

/// A queue row's owner, parsed once: exactly one of `issue_id` and `lane_id` (the table's CHECK).
fn item_of(issue_id: Option<String>, lane_id: Option<i64>) -> Result<Owner, sqlx::Error> {
    Owner::of(issue_id, lane_id).ok_or_else(|| {
        sqlx::Error::Decode("a work_queue row has exactly one of issue_id and lane_id".into())
    })
}

/// Where a query picks one queue item: bind its `issue()` then its `lane()`. SQLite's `IS` matches NULL to NULL.
const ITEM: &str = "issue_id IS ? AND lane_id IS ?";

/// What the reader reads an item as in a message.
fn named_item(item: &Owner) -> String {
    match item {
        Owner::Issue(id) => format!("Issue {id}"),
        Owner::Lane(id) => format!("Lane {id}"),
    }
}

/// The queue runs a Work or Idea issue only as the goal the reader set up, never as a one-shot.
fn refuse_one_shot(got: &pb::GetIssueResponse) -> Result<(), AppError> {
    if super::issue_type(got)?.one_shots() {
        return Ok(());
    }
    Err(AppError::Precondition(
        "The work queue runs a Work or Idea issue only as its goal, never as a one-shot: the reader sets the goal up \
         first (its interview, facts and plan)."
            .into(),
    ))
}

/// Waits for the ledger's next revision, then hands its receiver to the server (`handle_info`).
pub(super) fn watch_ledger(mut rx: watch::Receiver<u64>, me: &Ctx<GoalsServer>) {
    me.monitor(
        tokio::spawn(async move { rx.changed().await.ok().map(|()| rx) }),
        |got| Info::Ledger(got.ok().flatten()),
    );
}

/// Waits for the board's proposals to change, then hands its receiver to the server (`handle_info`): what a goal
/// waits on changes with every proposal put and decided, and a proposal is put after the ledger commit that woke
/// the last pass, so the queue needs this watch to move past a waiting goal at once.
pub(super) fn watch_board(
    mut rx: watch::Receiver<pb::WatchProposalsResponse>,
    me: &Ctx<GoalsServer>,
) {
    me.monitor(
        tokio::spawn(async move { rx.changed().await.ok().map(|()| rx) }),
        |got| Info::Proposals(got.ok().flatten()),
    );
}

/// Caps a repository's open PRs from queued work, a running item included: the runner starts its next item only
/// below it.
pub(crate) const OPEN_PR_LIMIT: i64 = 3;

/// The orchestrations that act now: a stopped (or stopping) queue keeps its switch on for its next Start, and its
/// orchestrator does nothing until then.
pub(crate) fn orchestrating(list: &WatchWorkResponse) -> impl Iterator<Item = &Orchestration> {
    list.orchestrations.iter().filter(|o| {
        list.repositories.iter().any(|r| {
            r.control.as_known() == Some(WorkControl::WORK_CONTROL_STARTED)
                && crate::local::terminals::same_folder(&r.cwd, &o.cwd)
        })
    })
}

/// An item's state, as `work_queue.state` stores it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stage {
    Queued,
    /// Its goal runs.
    Running,
    /// It left the queue: its goal is done or stopped, or it couldn't start.
    Done,
}

impl Stage {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
        }
    }

    fn parse(s: &str) -> Result<Self, sqlx::Error> {
        match s {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            _ => Err(sqlx::Error::Decode(
                format!("work_queue.state is {s:?}").into(),
            )),
        }
    }

    fn wire(self) -> WorkState {
        match self {
            Self::Queued => WorkState::WORK_STATE_QUEUED,
            Self::Running => WorkState::WORK_STATE_RUNNING,
            Self::Done => WorkState::WORK_STATE_DONE,
        }
    }
}

/// A repository's queue control, as `work_control.state` stores it. No row is `Stopped`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Control {
    Started,
    Stopped,
    /// Stopped once its running item leaves the queue.
    Stopping,
}

impl Control {
    fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Stopped => "stopped",
            Self::Stopping => "stopping",
        }
    }

    fn parse(s: &str) -> Result<Self, sqlx::Error> {
        match s {
            "started" => Ok(Self::Started),
            "stopped" => Ok(Self::Stopped),
            "stopping" => Ok(Self::Stopping),
            _ => Err(sqlx::Error::Decode(
                format!("work_control.state is {s:?}").into(),
            )),
        }
    }

    fn wire(self) -> WorkControl {
        match self {
            Self::Started => WorkControl::WORK_CONTROL_STARTED,
            Self::Stopped => WorkControl::WORK_CONTROL_STOPPED,
            Self::Stopping => WorkControl::WORK_CONTROL_STOPPING,
        }
    }

    fn from_wire(w: WorkControl) -> Option<Self> {
        match w {
            WorkControl::WORK_CONTROL_STARTED => Some(Self::Started),
            WorkControl::WORK_CONTROL_STOPPED => Some(Self::Stopped),
            WorkControl::WORK_CONTROL_STOPPING => Some(Self::Stopping),
            _ => None,
        }
    }
}

/// Why a started queue's head didn't start this pass: the runner's first reason for it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Hold {
    /// main's last finished CI run failed (`failed` is false while a run after it goes on); its fix issue when one is
    /// queued.
    MainCi {
        failed: bool,
        /// The run's address, or main's commit while it has none (`url_is_run` false).
        url: String,
        url_is_run: bool,
        fix: Option<String>,
    },
    /// The open-PR limit is reached: the open PRs' urls.
    PrLimit { open: i64, prs: Vec<String> },
    /// Another goal runs in the repository.
    AnotherGoal { goal: String, title: String },
    /// No agent could take the head: what holds each.
    NoAgent(Vec<String>),
}

/// What a repository's queue is doing, or why its head isn't starting.
#[derive(Clone, Debug, PartialEq)]
enum Status {
    Running {
        title: String,
        /// "setting up" or "group N of M"; empty when neither.
        phase: String,
        goal: String,
        session: String,
        /// What its goal waits on the reader (or the point of contact) for, and who answers.
        waits: Option<(String, bool)>,
    },
    /// Stopped with this many items queued.
    Stopped(usize),
    Idle,
    /// Started and nothing holds the head: it starts on the next pass.
    Between,
    /// Pair or Quiet mode pauses the runner.
    Paused(crate::actors::Mode),
    Held(Hold),
}

impl Status {
    fn wire(&self) -> pb::WorkStatus {
        use pb::WorkStatusKind as K;
        let mut out = pb::WorkStatus::default();
        let (kind, text) = match self {
            Self::Running {
                title,
                phase,
                goal,
                session,
                waits,
            } => {
                out.goal_id = goal.clone();
                out.session_id = session.clone();
                let mut text = format!("Running: {title}");
                if !phase.is_empty() {
                    text += &format!(" ({phase})");
                }
                if let Some((what, contact)) = waits {
                    let who = if *contact {
                        "the point of contact"
                    } else {
                        "you"
                    };
                    text += &format!(", waits on {who}: {what}");
                }
                (K::WORK_STATUS_KIND_RUNNING, text)
            }
            Self::Stopped(n) => (
                K::WORK_STATUS_KIND_STOPPED,
                format!("Queue stopped: {n} waiting. Start to run them"),
            ),
            Self::Idle => (K::WORK_STATUS_KIND_IDLE, "Nothing queued".into()),
            Self::Between => (K::WORK_STATUS_KIND_BETWEEN, "Starting the next item".into()),
            Self::Paused(mode) => (
                K::WORK_STATUS_KIND_NO_AGENT,
                format!(
                    "Queue paused ({} mode)",
                    match mode {
                        crate::actors::Mode::Pair => "Pair",
                        crate::actors::Mode::Quiet => "Quiet",
                        crate::actors::Mode::Assistant => "Assistant",
                    }
                ),
            ),
            Self::Held(Hold::MainCi {
                failed,
                url,
                url_is_run,
                fix,
            }) => {
                out.url = url.clone();
                out.url_is_run = *url_is_run;
                out.issue_id = fix.clone().unwrap_or_default();
                let state = if *failed { "failed" } else { "pending" };
                let mut text = format!("Waiting for main's CI ({state})");
                if fix.is_some() {
                    text += ": its fix is queued";
                }
                let kind = match failed {
                    true => K::WORK_STATUS_KIND_MAIN_CI_FAILED,
                    false => K::WORK_STATUS_KIND_MAIN_CI_PENDING,
                };
                (kind, text)
            }
            Self::Held(Hold::PrLimit { open, prs }) => {
                out.pr_urls = prs.clone();
                (
                    K::WORK_STATUS_KIND_PR_LIMIT,
                    format!(
                        "{open} of {OPEN_PR_LIMIT} PRs open: waiting for one to merge or close"
                    ),
                )
            }
            Self::Held(Hold::AnotherGoal { goal, title }) => {
                out.goal_id = goal.clone();
                (
                    K::WORK_STATUS_KIND_ANOTHER_GOAL,
                    format!("Another goal runs in this repository: {title}"),
                )
            }
            Self::Held(Hold::NoAgent(notes)) => {
                let mut text = "No free agent".to_owned();
                if !notes.is_empty() {
                    text += &format!(": {}", notes.join("; "));
                }
                (K::WORK_STATUS_KIND_NO_AGENT, text)
            }
        };
        out.kind = kind.into();
        out.text = text;
        out
    }
}

/// How the reader reads a pool agent: "agent N (kind, model)".
fn agent_label(i: i64, agent: &Agent) -> String {
    let model = match agent.model.trim() {
        "" => "its default model",
        m => m,
    };
    format!("agent {} ({}, {model})", i + 1, kind_of(agent).as_str())
}

/// A named agent as the reader reads it: "(kind, model)".
fn pick_words((kind, model): &Pick) -> String {
    let model = match model.as_str() {
        "" => "its default model",
        m => m,
    };
    format!("({}, {model})", kind.as_str())
}

impl GoalsServer {
    /// A repository's queue control: `Stopped` when the reader never set one.
    async fn control(&self, cwd: &str) -> Result<Control, sqlx::Error> {
        let s: Option<String> = sqlx::query_scalar("SELECT state FROM work_control WHERE cwd = ?")
            .bind(cwd)
            .fetch_optional(&self.pool)
            .await?;
        s.map_or(Ok(Control::Stopped), |s| Control::parse(&s))
    }

    /// Sets a repository's queue control, recorded in the ledger by `actor`.
    async fn set_control(&self, cwd: &str, to: Control, actor: &Actor) -> Result<(), AppError> {
        if cwd.is_empty() {
            return Err(AppError::Invalid("Name the repository's folder.".into()));
        }
        let from = self.control(cwd).await?;
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(
            "INSERT INTO work_control (cwd, state) VALUES (?, ?) \
             ON CONFLICT (cwd) DO UPDATE SET state = excluded.state",
        )
        .bind(cwd)
        .bind(to.as_str())
        .execute(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Repo,
            id: cwd,
            action: "work_control",
            from: json!({ "state": from.as_str() }),
            to: json!({ "state": to.as_str() }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        if to != Control::Stopped {
            // Every goal of the repository's: an item may have left the queue while it was stopped.
            let goals: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM goals WHERE cwd = ?1 \
                 OR id IN (SELECT goal_id FROM work_queue WHERE cwd = ?1)",
            )
            .bind(cwd)
            .fetch_all(&self.pool)
            .await?;
            let sessions = self.sessions_of(&goals).await?;
            return self.terminals.queue_resume(sessions).await;
        }
        let goals: Vec<String> =
            sqlx::query_scalar("SELECT goal_id FROM work_queue WHERE cwd = ? AND state = ?")
                .bind(cwd)
                .bind(Stage::Running.as_str())
                .fetch_all(&self.pool)
                .await?;
        self.pause_goals(&goals).await
    }

    /// The queue's Stop on its running goals: their sessions are paused until Start, and an open finish_group or
    /// run_tests ends (the session calls it again, and joins the review it left).
    async fn pause_goals(&self, goals: &[String]) -> Result<(), AppError> {
        for goal in goals {
            if let Some(stop) = self.stops.get(goal) {
                stop.send_replace(true);
            }
        }
        let sessions = self.sessions_of(goals).await?;
        self.terminals.queue_pause(sessions).await
    }

    /// The sessions that work on these goals: their work sessions, their groups' and the groups' reviews.
    async fn sessions_of(&self, goals: &[String]) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "WITH ids AS (SELECT value AS id FROM json_each(?)), \
             all_of AS (SELECT session_id AS s FROM goals WHERE id IN ids \
               UNION SELECT session_id FROM goal_groups WHERE goal_id IN ids \
               UNION SELECT plan_session_id FROM goal_groups WHERE goal_id IN ids \
               UNION SELECT session_id FROM review_sessions WHERE goal_id IN ids) \
             SELECT s FROM all_of WHERE COALESCE(s, '') != ''",
        )
        .bind(json!(goals).to_string())
        .fetch_all(&self.pool)
        .await
    }

    /// Whether the goal is the running item of a queue that is stopped.
    async fn stopped_item(&self, goal: &str) -> Result<bool, sqlx::Error> {
        let cwd: Option<String> =
            sqlx::query_scalar("SELECT cwd FROM work_queue WHERE goal_id = ? AND state = ?")
                .bind(goal)
                .bind(Stage::Running.as_str())
                .fetch_optional(&self.pool)
                .await?;
        Ok(match cwd {
            Some(cwd) => self.control(&cwd).await? == Control::Stopped,
            None => false,
        })
    }

    /// The queue sent this goal's group start, and was stopped before it was over: paused as the others were.
    pub(super) async fn pause_late_start(&self, goal: &str) -> Result<(), AppError> {
        if self.stopped_item(goal).await? {
            self.pause_goals(&[goal.to_owned()]).await?;
        }
        Ok(())
    }

    /// Refuses finish_group's start of the goal's next group while it has to wait. For the running item of a queue that
    /// is stopped, or while AI is off, the queue starts it once it runs again (`held`). A goal outside the queue is held
    /// by neither, but no start reopens a work session that is paused.
    pub(super) async fn next_group_waits(&self, goal: &str) -> Result<(), AppError> {
        if self.terminals.pauses_ai() || self.stopped_item(goal).await? {
            let held =
                sqlx::query("UPDATE work_queue SET held = 1 WHERE goal_id = ? AND state = ?")
                    .bind(goal)
                    .bind(Stage::Running.as_str())
                    .execute(&self.pool)
                    .await?;
            if held.rows_affected() > 0 {
                return Err(AppError::Precondition(
                    "the work queue is stopped or paused, and starts it once it runs again".into(),
                ));
            }
        }
        match self.live_work_session(goal).await? {
            Some((_, crate::local::terminals::SessionState::Paused)) => Err(
                AppError::Precondition("the goal's work session is paused".into()),
            ),
            _ => Ok(()),
        }
    }

    /// A group of the goal started: none is held for the queue any more.
    pub(super) async fn clear_held(&self, goal: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE work_queue SET held = 0 WHERE goal_id = ?")
            .bind(goal)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Every ready goal's group that can start now, by the rule StartGroup refuses with ([`super::group::locked`]).
    async fn goal_starts(&self) -> Result<Vec<pb::GoalStart>, AppError> {
        type StartRow = (
            String,
            String,
            Option<String>,
            Option<i64>,
            bool,
            i64,
            String,
        );
        let rows: Vec<StartRow> = sqlx::query_as(
            "SELECT g.id, COALESCE(g.session_id, ''), g.issue_id, g.lane_id, \
             EXISTS (SELECT 1 FROM work_queue w WHERE w.state != ? \
               AND (w.issue_id = g.issue_id OR w.lane_id = g.lane_id)), gg.n, gg.state \
             FROM goals g JOIN goal_groups gg ON gg.goal_id = g.id WHERE g.progress = ? ORDER BY g.id, gg.n",
        )
        .bind(Stage::Done.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_all(&self.pool)
        .await?;
        let mut out = vec![];
        for goal in rows.chunk_by(|a, b| a.0 == b.0) {
            let groups: Vec<(i64, String)> = goal.iter().map(|r| (r.5, r.6.clone())).collect();
            let held = super::gate::holds(&self.pool, &goal[0].0).await?;
            let Some((id, session, issue, lane, queued, n, _)) = goal.iter().find(|r| {
                super::group::locked(Some(Progress::Ready), &groups, held.as_ref(), r.5).is_empty()
            }) else {
                continue;
            };
            let state = super::gate::state_of(&self.pool, id, Progress::Ready).await?;
            out.push(pb::GoalStart {
                goal_id: id.clone(),
                session_id: session.clone(),
                issue_id: issue.clone().unwrap_or_default(),
                lane_id: lane.unwrap_or_default(),
                n: *n as i32,
                state: state.as_str().into(),
                queued: *queued,
                ..Default::default()
            });
        }
        Ok(out)
    }

    /// The queue as the page shows it: each repository's running item, then its queued ones, in order.
    pub(super) async fn work_list(&self) -> Result<WatchWorkResponse, AppError> {
        let rows: Vec<ListRow> = sqlx::query_as(
            "SELECT w.cwd, w.issue_id, w.lane_id, \
             COALESCE(i.title, (SELECT l.title FROM goals l WHERE l.lane_id = w.lane_id \
               ORDER BY l.created_ms DESC LIMIT 1), '') AS title, \
             w.state, w.goal_id, w.one_shot, w.reader_merges, \
             w.agent_kind, w.agent_model, \
             COALESCE(i.automated, 0) AS automated FROM work_queue w \
             LEFT JOIN issues i ON i.id = w.issue_id \
             WHERE w.state != ? AND (w.lane_id IS NOT NULL OR i.id IS NOT NULL) ORDER BY w.cwd, w.position",
        )
        .bind(Stage::Done.as_str())
        .fetch_all(&self.pool)
        .await?;
        let mut out = WatchWorkResponse {
            starts: self.goal_starts().await?,
            ..Default::default()
        };
        // The current repository's, read once for its items.
        let mut default = None;
        for ListRow {
            cwd,
            issue_id,
            lane_id,
            title,
            state: s,
            goal_id,
            one_shot,
            reader_merges,
            agent_kind,
            agent_model,
            automated,
        } in rows
        {
            if out.repositories.last().is_none_or(|r| r.cwd != cwd) {
                out.repositories.push(WorkRepository {
                    name: Path::new(&cwd)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| cwd.clone()),
                    cwd: cwd.clone(),
                    ..Default::default()
                });
                default = self.repo_default(&cwd).await?;
            }
            let item = item_of(issue_id, lane_id)?;
            let state = Stage::parse(&s)?;
            let pick = named(&agent_kind, agent_model)?;
            let (source, runs_on) = self
                .runs_on(
                    &item,
                    state,
                    one_shot,
                    &goal_id,
                    pick.as_ref(),
                    default.as_ref(),
                )
                .await?;
            if let Some(r) = out.repositories.last_mut() {
                r.items.push(WorkItem {
                    issue_id: item.issue().unwrap_or_default().to_owned(),
                    lane_id: item.lane().unwrap_or_default(),
                    title,
                    state: state.wire().into(),
                    goal_id,
                    one_shot,
                    reader_merges,
                    agent: pick.map(wire_agent).into(),
                    automated,
                    runs_on: runs_on.map(wire_agent).into(),
                    agent_source: source.into(),
                    ..Default::default()
                });
            }
        }
        // A repository with nothing queued still shows while its queue isn't stopped or its PRs hold the limit.
        let all: Vec<(String,)> =
            sqlx::query_as("SELECT cwd FROM work_queue UNION SELECT cwd FROM work_control")
                .fetch_all(&self.pool)
                .await?;
        for (cwd,) in all {
            if out.repositories.iter().all(|r| r.cwd != cwd)
                && (self.control(&cwd).await? != Control::Stopped || self.open_prs(&cwd).await? > 0)
            {
                out.repositories.push(WorkRepository {
                    name: Path::new(&cwd)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| cwd.clone()),
                    cwd,
                    ..Default::default()
                });
            }
        }
        out.repositories.sort_by(|a, b| a.cwd.cmp(&b.cwd));
        let on: Vec<(String, String)> =
            sqlx::query_as("SELECT cwd, session_id FROM orchestration ORDER BY cwd")
                .fetch_all(&self.pool)
                .await?;
        // What waits on the reader, as the issues' and the inbox's servers publish it.
        let proposals = self.issues.watch().borrow().proposals.clone();
        let steps = self.inbox.watch().borrow().steps.clone();
        for r in &mut out.repositories {
            let control = self.control(&r.cwd).await?;
            r.control = control.wire().into();
            r.open_prs = u32::try_from(self.open_prs(&r.cwd).await?).unwrap_or_default();
            r.pr_limit = OPEN_PR_LIMIT as u32;
            let contact = control == Control::Started
                && on
                    .iter()
                    .any(|(cwd, _)| crate::local::terminals::same_folder(cwd, &r.cwd));
            let status = self.status(r, control, contact, &proposals, &steps).await?;
            r.status = Some(status.wire()).into();
        }
        out.idle = Some(Status::Idle.wire()).into();
        out.orchestrations = on
            .into_iter()
            .map(|(cwd, session_id)| Orchestration {
                cwd,
                session_id,
                ..Default::default()
            })
            .collect();
        Ok(out)
    }

    /// The agent a listed item will run on, and where that comes from: a goal's own (a running item is its goal's), else
    /// its pick, its repository's default, or the pool's turn, which names none before its start.
    async fn runs_on(
        &self,
        item: &Owner,
        state: Stage,
        one_shot: bool,
        goal_id: &str,
        pick: Option<&Pick>,
        default: Option<&Pick>,
    ) -> Result<(AgentSource, Option<Pick>), AppError> {
        let goal = match (state, one_shot) {
            (Stage::Running, _) => Some(goal_id.to_owned()),
            (_, false) => self.live_goal(item).await?,
            (_, true) => None,
        };
        if goal.is_some() || !one_shot {
            let row: Option<(String, String)> =
                sqlx::query_as("SELECT kind, model FROM goals WHERE id = ?")
                    .bind(goal)
                    .fetch_optional(&self.pool)
                    .await?;
            let own = row.map_or(Ok(None), |(k, m)| named(&k, m))?;
            return Ok((AgentSource::AGENT_SOURCE_GOAL, own));
        }
        if let Some(pick) = pick {
            return Ok((AgentSource::AGENT_SOURCE_PICK, Some(pick.clone())));
        }
        Ok(match default {
            Some(agent) => (AgentSource::AGENT_SOURCE_DEFAULT, Some(agent.clone())),
            None => (AgentSource::AGENT_SOURCE_POOL, None),
        })
    }

    /// The default agent of the repository `cwd` is in.
    async fn repo_default(&self, cwd: &str) -> Result<Option<Pick>, AppError> {
        let agent = crate::actors::repo_agent(&self.settings, cwd).await?;
        Ok(agent.as_ref().map(pool_pick))
    }

    /// A listed repository's status, in order: an item runs; nothing is queued; the queue is stopped; Quiet mode; the
    /// last pass's hold; else its head starts on the next pass.
    async fn status(
        &self,
        r: &WorkRepository,
        control: Control,
        contact: bool,
        proposals: &[pb::Proposal],
        steps: &[pb::InboxStep],
    ) -> Result<Status, AppError> {
        let running = WorkState::WORK_STATE_RUNNING;
        if let Some(i) = r.items.iter().find(|i| i.state.as_known() == Some(running)) {
            let goal = i.goal_id.clone();
            let row: Option<(String, String)> =
                sqlx::query_as("SELECT progress, COALESCE(session_id, '') FROM goals WHERE id = ?")
                    .bind(&goal)
                    .fetch_optional(&self.pool)
                    .await?;
            let (mut phase, mut session) = (String::new(), String::new());
            match row {
                Some((p, s)) if Progress::parse(&p) == Some(Progress::Setup) => {
                    (phase, session) = ("setting up".into(), s);
                }
                Some(_) => {
                    let group: Option<(i64, String, i64)> = sqlx::query_as(
                        "SELECT n, COALESCE(session_id, plan_session_id, ''), \
                         (SELECT COUNT(*) FROM goal_groups x WHERE x.goal_id = g.goal_id) \
                         FROM goal_groups g WHERE goal_id = ? AND state = 'running' ORDER BY n LIMIT 1",
                    )
                    .bind(&goal)
                    .fetch_optional(&self.pool)
                    .await?;
                    if let Some((n, s, m)) = group {
                        (phase, session) = (format!("group {n} of {m}"), s);
                    }
                }
                None => {}
            }
            use crate::local::proposals::ProposalKind;
            let mut what: Vec<String> = proposals
                .iter()
                .filter(|p| !goal.is_empty() && p.goal_id == goal)
                .filter_map(|p| match ProposalKind::of(p)? {
                    ProposalKind::Interview => Some("its interview".to_owned()),
                    ProposalKind::Facts => Some("its facts".to_owned()),
                    ProposalKind::Plan | ProposalKind::Draft => Some("its plan".to_owned()),
                    ProposalKind::Verify => Some("a corrected verify".to_owned()),
                    ProposalKind::Issue => None,
                })
                .collect();
            what.extend(
                steps
                    .iter()
                    .filter(|st| !goal.is_empty() && st.goal_id == goal)
                    .map(|st| format!("step {}", st.step_id)),
            );
            what.dedup();
            // The reader's alone, whoever answers the rest.
            let stands: Vec<String> = self
                .standing()
                .await?
                .into_iter()
                .filter(|(g, ..)| *g == goal)
                .map(|(_, why, _)| why)
                .collect();
            let contact = contact && stands.is_empty();
            what.extend(stands);
            return Ok(Status::Running {
                title: i.title.clone(),
                phase,
                goal,
                session,
                waits: (!what.is_empty()).then(|| (what.join(", "), contact)),
            });
        }
        let queued = r
            .items
            .iter()
            .filter(|i| i.state.as_known() == Some(WorkState::WORK_STATE_QUEUED))
            .count();
        Ok(if queued == 0 {
            Status::Idle
        } else if control != Control::Started {
            Status::Stopped(queued)
        } else if self.terminals.pauses_ai() {
            Status::Paused(self.terminals.current_mode())
        } else if let Some(h) = self.holds.get(&r.cwd) {
            Status::Held(h.clone())
        } else {
            Status::Between
        })
    }

    /// Orchestration on (its point of contact's repository session, reused or started, keeps the queue filled) or off.
    /// Off also sets a Started queue to "Stop after the current goal"; on starts it (issue 2759b5fe).
    async fn set_orchestration(&self, cwd: &str, on: bool) -> Result<String, AppError> {
        if on {
            self.terminals.refuse_ai_start()?;
        }
        if !on {
            self.orchestration_off(cwd).await?;
            if self.control(cwd).await? == Control::Started {
                self.set_control(cwd, Control::Stopping, &Actor::Reader)
                    .await?;
            }
            return Ok(String::new());
        }
        let repo = crate::local::main_checkout(cwd).await?;
        let Some(c) = crate::actors::contact(&self.pool)
            .await?
            .filter(|c| c.decides)
        else {
            return Err(AppError::Precondition(
                "Orchestration needs a point of contact that answers everything: set one in Settings › Terminals."
                    .into(),
            ));
        };
        let session = match self.terminals.repo_session(&repo, c.kind) {
            Some(s) => s,
            None => {
                let skill = self.terminals.cli().skill_file(c.kind, "orchestrator");
                self.terminals
                    .start_session(crate::local::terminals::StartSession {
                        kind: c.kind.as_str().to_owned(),
                        cwd: repo.clone(),
                        prompt: format!(
                            "You orchestrate this repository's work queue (Anvil's Orchestrate switch). Read {} and \
                             follow it.",
                            skill.display()
                        ),
                        command: self.terminals.command(c.kind).await?,
                        model: String::new(),
                        size: (0, 0),
                        purpose: crate::local::terminals::Purpose::Repo,
                        driver: crate::local::terminals::Driver::Unattended,
                        issue_type: String::new(),
                        resume: String::new(),
                    })
                    .await?
                    .id
            }
        };
        sqlx::query(
            "INSERT INTO orchestration (cwd, session_id, on_ms) VALUES (?, ?, ?) \
             ON CONFLICT (cwd) DO UPDATE SET session_id = excluded.session_id, on_ms = excluded.on_ms",
        )
        .bind(&repo)
        .bind(&session)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        if self.control(cwd).await? != Control::Started {
            self.set_control(cwd, Control::Started, &Actor::Reader)
                .await?;
        }
        Ok(session)
    }

    /// Orchestration off, and nothing else: the queue's control is the caller's.
    async fn orchestration_off(&self, cwd: &str) -> Result<(), AppError> {
        // A queue's folder need not be a git checkout (the restart test's isn't): fall back to it as is.
        let repo = crate::local::main_checkout(cwd)
            .await
            .unwrap_or_else(|_| cwd.to_owned());
        sqlx::query("DELETE FROM orchestration WHERE cwd = ?")
            .bind(&repo)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The orchestrator `session` queues an issue of its own repository.
    async fn orchestrator_add(
        &self,
        session: &str,
        issue_id: &str,
        one_shot: bool,
    ) -> Result<String, AppError> {
        let repo = orchestrating(&self.work.borrow())
            .find(|o| o.session_id == session)
            .map(|o| o.cwd.clone());
        let Some(repo) = repo else {
            return Err(AppError::Precondition(
                "Only the orchestrating session queues work, while its repository's Orchestrate switch is on and its \
                 work queue is started."
                    .into(),
            ));
        };
        let got = self.workable(issue_id).await?;
        let theirs = got
            .issue
            .as_option()
            .map(|i| i.cwd.clone())
            .unwrap_or_default();
        let theirs = crate::local::main_checkout(&theirs).await.unwrap_or(theirs);
        if !crate::local::terminals::same_folder(&theirs, &repo) {
            return Err(AppError::Invalid(
                "That issue is another repository's: queue only your own repository's.".into(),
            ));
        }
        self.add_work(
            &Owner::Issue(issue_id.to_owned()),
            false,
            one_shot,
            false,
            None,
            &Actor::Session(session.to_owned()),
        )
        .await?;
        let list = self.work_list().await?;
        let item = list
            .repositories
            .iter()
            .flat_map(|r| &r.items)
            .find(|i| i.issue_id == issue_id);
        let on = item.and_then(|i| {
            let agent = i.runs_on.as_option().map(|a| pick_words(&pool_pick(a)));
            let agent = agent.unwrap_or_default();
            Some(match i.agent_source.as_known()? {
                AgentSource::AGENT_SOURCE_DEFAULT => {
                    format!(" It runs on the repository's default agent {agent}.")
                }
                AgentSource::AGENT_SOURCE_GOAL => format!(" It runs on its goal's agent {agent}."),
                AgentSource::AGENT_SOURCE_POOL => {
                    " It runs on the next agent of Settings › Agents in turn: the repository has no default agent."
                        .into()
                }
                AgentSource::AGENT_SOURCE_PICK | AgentSource::AGENT_SOURCE_UNSPECIFIED => {
                    return None;
                }
            })
        });
        Ok(format!("queued.{}", on.unwrap_or_default()))
    }

    pub(super) async fn publish_work(&self) {
        match self.work_list().await {
            Ok(list) => {
                // Every 2 s pass comes here: an unchanged list wakes nobody.
                self.work.send_if_modified(|old| {
                    let changed = *old != list;
                    *old = list;
                    changed
                });
            }
            Err(e) => eprintln!("anvil: reading the work queue failed: {e:?}"),
        }
    }

    /// The repository's queued items, in order (the running one is not among them).
    async fn queued(&self, cwd: &str) -> Result<Vec<Owner>, sqlx::Error> {
        let rows: Vec<(Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT issue_id, lane_id FROM work_queue WHERE cwd = ? AND state = ? ORDER BY position",
        )
        .bind(cwd)
        .bind(Stage::Queued.as_str())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(|(i, l)| item_of(i, l)).collect()
    }

    /// Writes `order` as the repository's queued items, after its running one.
    async fn reorder(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        order: &[Owner],
    ) -> Result<(), sqlx::Error> {
        for (i, item) in order.iter().enumerate() {
            sqlx::query(&format!("UPDATE work_queue SET position = ? WHERE {ITEM}"))
                .bind(i as i64 + 1)
                .bind(item.issue())
                .bind(item.lane())
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }

    async fn add_work(
        &self,
        item: &Owner,
        next: bool,
        one_shot: bool,
        reader_merges: bool,
        agent: Option<Agent>,
        actor: &Actor,
    ) -> Result<(), AppError> {
        let agent = self.in_pool(agent).await?;
        // A red main's fix always runs as a one-shot: it has no goal to wait for.
        let one_shot = one_shot
            || match item {
                Owner::Issue(id) => self.is_fix(id).await?,
                Owner::Lane(_) => false,
            };
        let cwd = match item {
            Owner::Issue(issue_id) => {
                let got = self.workable(issue_id).await?;
                // Here and not in `workable`: a running item goes on when its mark is cleared (`goal::Unready`).
                if !got.issue.as_option().is_some_and(|i| i.ready) {
                    return Err(AppError::Precondition(
                        "This issue isn't marked ready for work, and only the reader grooms an issue: by creating \
                         it, approving its proposal, setting its lane and priority, or marking it ready on its page."
                            .into(),
                    ));
                }
                if one_shot {
                    refuse_one_shot(&got)?;
                }
                // Only a goal the reader approved runs from the queue (adopted at its turn).
                if !one_shot && self.live_goal(item).await?.is_none() {
                    return Err(AppError::Precondition(
                        if super::issue_type(&got)? == IssueType::Bug {
                            "A bug never gets a goal of its own: queue it as a one-shot."
                        } else {
                            "This issue has no goal with an approved plan: the reader sets up its goal and approves \
                             its plan first."
                        }
                        .into(),
                    ));
                }
                if !one_shot && agent.is_some() {
                    return Err(AppError::Invalid(
                        "A goal runs in its own work session: only a one-shot takes a named agent."
                            .into(),
                    ));
                }
                got.issue
                    .as_option()
                    .map(|i| i.cwd.clone())
                    .unwrap_or_default()
            }
            Owner::Lane(lane) => {
                self.queueable_lane(*lane, one_shot, agent.is_some())
                    .await?
            }
        };
        let current: Option<String> =
            sqlx::query_scalar(&format!("SELECT state FROM work_queue WHERE {ITEM}"))
                .bind(item.issue())
                .bind(item.lane())
                .fetch_optional(&self.pool)
                .await?;
        if current
            .map(|s| Stage::parse(&s))
            .transpose()?
            .is_some_and(|s| s != Stage::Done)
        {
            return Err(AppError::Precondition(match item {
                Owner::Issue(_) => "This issue is in the queue already.".into(),
                Owner::Lane(_) => "This lane is in the queue already.".into(),
            }));
        }
        let mut order = self.queued(&cwd).await?;
        match next {
            true => order.insert(0, item.clone()),
            false => order.push(item.clone()),
        }
        let target = match item {
            Owner::Issue(_) => "issue_id",
            Owner::Lane(_) => "lane_id",
        };
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(&format!(
            "INSERT INTO work_queue (issue_id, lane_id, cwd, position, state, added_ms, one_shot, reader_merges, \
             agent_kind, agent_model) VALUES (?, ?, ?, 0, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT ({target}) DO UPDATE SET cwd = excluded.cwd, state = excluded.state, goal_id = '', \
             added_ms = excluded.added_ms, held = 0, one_shot = excluded.one_shot, reader_merges = excluded.reader_merges, \
             agent_kind = excluded.agent_kind, agent_model = excluded.agent_model"
        ))
        .bind(item.issue())
        .bind(item.lane())
        .bind(&cwd)
        .bind(Stage::Queued.as_str())
        .bind(now_ms())
        .bind(one_shot)
        .bind(reader_merges)
        .bind(agent.as_ref().map_or("", |p| p.0.as_str()))
        .bind(agent.as_ref().map_or("", |p| p.1.as_str()))
        .execute(&mut *tx)
        .await?;
        Self::reorder(&mut tx, &order).await?;
        let (subject, id) = subject_of(item);
        let change = Change {
            subject,
            id: &id,
            action: "queued",
            from: serde_json::Value::Null,
            to: json!({
                "next": next, "oneShot": one_shot, "readerMerges": reader_merges,
                "agent": agent.as_ref().map(|(k, m)| json!({ "kind": k.as_str(), "model": m })),
            }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    /// A lane queues as its newest live goal, once that goal's plan is approved (ready): the goal's repository. It
    /// runs as it was set up, so no one-shot and no named agent.
    async fn queueable_lane(
        &self,
        lane: i64,
        one_shot: bool,
        agent: bool,
    ) -> Result<String, AppError> {
        if one_shot || agent {
            return Err(AppError::Invalid(
                "A lane's goal runs as it was set up: no one-shot or named agent.".into(),
            ));
        }
        let page = self.issues.lane(lane).await?;
        if page.lane.as_option().is_some_and(|l| l.archived) {
            return Err(AppError::Precondition(format!(
                "Lane {lane} is archived: unarchive it to queue its goal."
            )));
        }
        let goal: Option<(String, String)> = sqlx::query_as(
            "SELECT progress, cwd FROM goals WHERE lane_id = ? AND progress IN (?, ?) \
             ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(lane)
        .bind(Progress::Setup.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_optional(&self.pool)
        .await?;
        let Some((progress, cwd)) = goal else {
            return Err(AppError::Precondition(format!(
                "Lane {lane} has no goal: set one up on its page first."
            )));
        };
        match Progress::parse(&progress) {
            Some(Progress::Ready) => Ok(cwd),
            p => {
                let words = p.map_or(progress.clone(), |p| p.words().to_owned());
                Err(AppError::Precondition(format!(
                    "Its goal's plan isn't approved yet ({words}): queue it once it is."
                )))
            }
        }
    }

    /// "Since you left", from the ledger: each queue item that started or ended since `since`, newest first, with its
    /// goal's PR and that PR's state; each decision a session made in the reader's place (a contact's decide, tick,
    /// accepted correction or merge), oldest first. The inbox's waits are the RPC's.
    async fn since_report(&self, since: i64) -> Result<pb::GetSinceReportResponse, AppError> {
        // An item's events are its issue's, or its lane's (`subject_of`).
        let rows: Vec<SinceRow> = sqlx::query_as(
            "SELECT w.issue_id, w.lane_id, COALESCE(i.title, g.title, ''), w.cwd, w.goal_id, w.state, \
               (SELECT MAX(e.at_ms) FROM events e WHERE e.subject = CASE WHEN w.lane_id IS NULL THEN 'issue' \
                ELSE 'lane' END AND e.subject_id = COALESCE(w.issue_id, CAST(w.lane_id AS TEXT)) \
                AND e.action IN ('work_started', 'work_done')) AS at \
             FROM work_queue w LEFT JOIN issues i ON i.id = w.issue_id LEFT JOIN goals g ON g.id = w.goal_id \
             WHERE at >= ? OR w.state = ? ORDER BY at DESC",
        )
        .bind(since)
        .bind(Stage::Running.as_str())
        .fetch_all(&self.pool)
        .await?;
        let mut items = vec![];
        for (issue_id, lane_id, title, cwd, goal_id, state, at_ms) in rows {
            let item = item_of(issue_id, lane_id)?;
            let (subject, subject_id) = subject_of(&item);
            let pr: Option<(i64, String)> = sqlx::query_as(
                "SELECT pr_number, pr_url FROM goal_groups WHERE goal_id = ? AND pr_number IS NOT NULL \
                 ORDER BY n DESC LIMIT 1",
            )
            .bind(&goal_id)
            .fetch_optional(&self.pool)
            .await?;
            let ended: Option<String> = sqlx::query_scalar(
                "SELECT pr FROM (SELECT json_extract(to_json, '$.kind') AS pr FROM events WHERE subject = 'goal' \
                 AND subject_id = ? AND action = 'pr_event' AND json_extract(to_json, '$.pr') = ? \
                 AND json_extract(to_json, '$.kind') IN ('merged', 'closed') ORDER BY id DESC LIMIT 1)",
            )
            .bind(&goal_id)
            .bind(pr.as_ref().map(|p| p.0))
            .fetch_optional(&self.pool)
            .await?;
            let pr_state = match (&pr, ended.as_deref()) {
                (None, _) => pb::SincePrState::SINCE_PR_STATE_NONE,
                (Some(_), Some("merged")) => pb::SincePrState::SINCE_PR_STATE_MERGED,
                (Some(_), Some(_)) => pb::SincePrState::SINCE_PR_STATE_CLOSED,
                (Some(_), None) => pb::SincePrState::SINCE_PR_STATE_OPEN,
            };
            let stage = Stage::parse(&state)?;
            let why: Option<String> = match stage {
                Stage::Done => sqlx::query_scalar(
                    "SELECT COALESCE(json_extract(to_json, '$.why'), '') FROM events WHERE subject = ? \
                     AND subject_id = ? AND action = 'work_done' ORDER BY id DESC LIMIT 1",
                )
                .bind(subject.as_str())
                .bind(&subject_id)
                .fetch_optional(&self.pool)
                .await?,
                _ => None,
            };
            let (pr_number, pr_url) = pr.unwrap_or_default();
            items.push(pb::SinceItem {
                issue_id: item.issue().unwrap_or_default().to_owned(),
                title,
                cwd,
                goal_id,
                state: stage.wire().into(),
                pr_url,
                pr_number: u64::try_from(pr_number).unwrap_or_default(),
                pr_state: pr_state.into(),
                ended: why.unwrap_or_default(),
                at_ms,
                ..Default::default()
            });
        }
        // A session's decision in the reader's place: a proposal decided, a step ticked with its command, a
        // correction accepted, a PR merged.
        let rows: Vec<(i64, String, String, String, String, String, String)> = sqlx::query_as(
            "SELECT at_ms, actor_ref, subject, subject_id, action, from_json, to_json FROM events \
             WHERE actor = 'session' AND at_ms >= ? AND ( \
               (subject IN ('goal', 'issue') AND action = 'decided') \
               OR (subject = 'goal' AND action IN ('contact_merge')) \
               OR (subject = 'issue' AND action = 'accepted') \
               OR (subject = 'goal' AND action = 'step' AND json_extract(to_json, '$.command') IS NOT NULL)) \
             ORDER BY id",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        let mut decisions = vec![];
        for (at_ms, session_id, subject, id, action, from, to) in rows {
            let from: serde_json::Value = serde_json::from_str(&from).unwrap_or_default();
            let to: serde_json::Value = serde_json::from_str(&to).unwrap_or_default();
            let s = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
            // The stored decision, in the reader's words.
            let decided = |v: &serde_json::Value, what: &str| match v.as_str().unwrap_or_default() {
                "approved_with_feedback" => format!("approved {what} with a note"),
                other => format!("{other} {what}"),
            };
            let (what, reason, goal_id, issue_id) = match action.as_str() {
                "decided" if subject == "goal" => (
                    decided(
                        &to["decision"],
                        &format!("the {} proposal", s(&from["stage"])),
                    ),
                    s(&to["feedback"]),
                    id,
                    String::new(),
                ),
                "decided" => (
                    decided(&to["decision"], "the issue proposal"),
                    s(&to["feedback"]),
                    String::new(),
                    id,
                ),
                "accepted" => (
                    format!("accepted correction {}", s(&to["replaces"])),
                    String::new(),
                    s(&to["goal"]),
                    id,
                ),
                "contact_merge" => (
                    format!(
                        "merged #{} at {}",
                        to["pr"],
                        s(&to["head"]).get(..10).unwrap_or(&s(&to["head"]))
                    ),
                    s(&to["reason"]),
                    id,
                    String::new(),
                ),
                _ => (
                    format!(
                        "ticked step {} after running `{}`",
                        s(&to["step"]),
                        s(&to["command"])
                    ),
                    s(&to["reason"]),
                    id,
                    String::new(),
                ),
            };
            let title: String = match goal_id.is_empty() {
                true => String::new(),
                false => sqlx::query_scalar("SELECT title FROM goals WHERE id = ?")
                    .bind(&goal_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .unwrap_or_default(),
            };
            decisions.push(pb::SinceDecision {
                at_ms,
                title,
                session_id,
                what,
                reason,
                goal_id,
                issue_id,
                ..Default::default()
            });
        }
        Ok(pb::GetSinceReportResponse {
            items,
            decisions,
            ..Default::default()
        })
    }

    /// The repositories with Orchestrate's switch on, their queue started or not.
    pub(super) async fn orchestrated(&self) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar("SELECT cwd FROM orchestration")
            .fetch_all(&self.pool)
            .await
    }

    /// The issues and lanes the queue still has to finish.
    pub(super) async fn queued_owners(
        &self,
    ) -> Result<HashSet<(Option<String>, Option<i64>)>, sqlx::Error> {
        let rows = sqlx::query_as("SELECT issue_id, lane_id FROM work_queue WHERE state != ?")
            .bind(Stage::Done.as_str())
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().collect())
    }

    /// The queued items whose PR is the point of contact's to merge, as (issue, goal): "merges PRs" and Orchestrate are
    /// on, the queue is started, its session runs, the reader didn't mark the item, and a closed group's PR isn't
    /// merged yet. The one rule for waking the contact and for whether "Ready to merge" asks the reader.
    pub(super) async fn merge_candidates(&self) -> Result<Vec<(String, String)>, AppError> {
        let Some(contact) = crate::actors::contact(&self.pool)
            .await?
            .filter(|c| c.merges)
        else {
            return Ok(vec![]);
        };
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT w.issue_id, w.goal_id, w.cwd FROM work_queue w WHERE w.issue_id IS NOT NULL AND w.goal_id != '' \
             AND NOT w.reader_merges AND w.cwd IN (SELECT cwd FROM work_control WHERE state = ?) AND EXISTS \
             (SELECT 1 FROM goal_groups gg WHERE gg.goal_id = w.goal_id AND gg.state = 'closed' AND gg.pr_number IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM events e WHERE e.subject = 'goal' AND e.subject_id = w.goal_id \
               AND e.action = 'pr_event' AND json_extract(e.to_json, '$.pr') = gg.pr_number \
               AND json_extract(e.to_json, '$.kind') = 'merged'))",
        )
        .bind(Control::Started.as_str())
        .fetch_all(&self.pool)
        .await?;
        let on = self.orchestrated().await?;
        Ok(rows
            .into_iter()
            .filter(|(_, _, cwd)| {
                on.iter()
                    .any(|o| crate::local::terminals::same_folder(o, cwd))
                    && self.terminals.repo_session(cwd, contact.kind).is_some()
            })
            .map(|(issue, goal, _)| (issue, goal))
            .collect())
    }

    /// A queued item's goal PR and what this actor's records say of merging it.
    async fn merge_target(&self, issue_id: &str) -> Result<crate::local::merge::Target, AppError> {
        // Any state: the runner marks an item done once its goal's last group closed, which is when it merges.
        let row: Option<(String, String, bool)> =
            sqlx::query_as("SELECT cwd, goal_id, reader_merges FROM work_queue WHERE issue_id = ?")
                .bind(issue_id)
                .fetch_optional(&self.pool)
                .await?;
        let Some((cwd, goal_id, reader_merges)) = row.filter(|r| !r.1.is_empty()) else {
            return Err(AppError::Invalid(
                "That issue has no goal from the work queue: only a queued item's PR is merged here.".into(),
            ));
        };
        if let Some(first) = self.oldest(&goal_id).await? {
            return Ok(crate::local::merge::Target {
                cwd,
                goal_id,
                number: u64::try_from(first.number).unwrap_or_default(),
                pr_url: first.url,
                reader_merges,
                unanswered: first.unanswered,
                reviewed: first.finished,
                stacked: first.held,
                above: first.above,
            });
        }
        let pr: Option<(i64, String)> = sqlx::query_as(
            "SELECT pr_number, pr_url FROM goal_groups WHERE goal_id = ? AND pr_number IS NOT NULL \
             ORDER BY n DESC LIMIT 1",
        )
        .bind(&goal_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((number, pr_url)) = pr else {
            return Err(AppError::Precondition(
                "Its goal has no pull request yet.".into(),
            ));
        };
        let unanswered = self.unanswered(&goal_id, None).await?;
        let reviewed: Option<String> = sqlx::query_scalar(
            "SELECT finished_head FROM goal_groups WHERE goal_id = ? AND state IN ('closed', 'done') \
             ORDER BY n DESC LIMIT 1",
        )
        .bind(&goal_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(crate::local::merge::Target {
            reviewed: reviewed.unwrap_or_default(),
            cwd,
            goal_id,
            number: u64::try_from(number).unwrap_or_default(),
            pr_url,
            reader_merges,
            unanswered,
            ..Default::default()
        })
    }

    /// A goal's group review has an important finding and no verdict report; `on`: only of the groups on that branch.
    pub(super) async fn unanswered(
        &self,
        goal_id: &str,
        on: Option<&str>,
    ) -> Result<bool, AppError> {
        // The latest review of each group.
        let reviews: Vec<String> = sqlx::query_scalar(
            "SELECT s.json FROM goal_stages s WHERE s.goal_id = ?1 AND s.stage = 'review' AND s.n = \
             (SELECT MAX(s2.n) FROM goal_stages s2 WHERE s2.goal_id = s.goal_id AND s2.stage = 'review' \
              AND json_extract(s2.json, '$.group') = json_extract(s.json, '$.group')) \
             AND (?2 IS NULL OR json_extract(s.json, '$.group') IN \
              (SELECT n FROM goal_groups WHERE goal_id = ?1 AND branch = ?2))",
        )
        .bind(goal_id)
        .bind(on)
        .fetch_all(&self.pool)
        .await?;
        Ok(reviews.iter().any(|j| {
            let j: serde_json::Value = serde_json::from_str(j).unwrap_or_default();
            j["findings"]
                .as_str()
                .unwrap_or_default()
                .contains("[important]")
                && j["report"].as_str().unwrap_or_default().trim().is_empty()
        }))
    }

    /// Whether a goal in `cwd` whose group worked on `branch` has an unanswered important finding (a Local PR's merge).
    async fn unanswered_on(&self, cwd: &str, branch: &str) -> Result<bool, AppError> {
        let goals: Vec<(String, bool)> = sqlx::query_as(
            "SELECT DISTINCT g.id, EXISTS (SELECT 1 FROM goal_groups e WHERE e.goal_id = g.id AND e.ends_pr = 1) FROM goals g JOIN goal_groups gg ON gg.goal_id = g.id \
             WHERE g.cwd = ? AND gg.branch = ?",
        )
        .bind(cwd)
        .bind(branch)
        .fetch_all(&self.pool)
        .await?;
        for (g, per_group) in goals {
            if self.unanswered(&g, per_group.then_some(branch)).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A wire agent as a pick: `None` stays none; one must be in the pool now (its CLI and trimmed model).
    async fn in_pool(&self, agent: Option<Agent>) -> Result<Option<Pick>, AppError> {
        let Some(agent) = agent else { return Ok(None) };
        let model = agent.model.trim().to_owned();
        let kind = match agent.kind.as_known() {
            Some(AgentKind::AGENT_KIND_CLAUDE | AgentKind::AGENT_KIND_PI) => kind_of(&agent),
            _ => return Err(AppError::Invalid("Name the agent's CLI.".into())),
        };
        let pool = crate::actors::agents(&self.pool).await?;
        if !pool
            .iter()
            .any(|a| kind_of(a) == kind && a.model.trim() == model)
        {
            return Err(AppError::Invalid(
                "That agent isn't in Settings › Agents.".into(),
            ));
        }
        Ok(Some((kind, model)))
    }

    /// Names a queued item's agent, or clears it: recorded as the reader's.
    async fn set_work_agent(&self, issue_id: &str, agent: Option<Agent>) -> Result<(), AppError> {
        let pick = self.in_pool(agent).await?;
        let mut tx = crate::begin(&self.pool).await?;
        let changed = sqlx::query(
            "UPDATE work_queue SET agent_kind = ?, agent_model = ? WHERE issue_id = ? AND state = ?",
        )
        .bind(pick.as_ref().map_or("", |p| p.0.as_str()))
        .bind(pick.as_ref().map_or("", |p| p.1.as_str()))
        .bind(issue_id)
        .bind(Stage::Queued.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(AppError::Invalid(
                "That issue is not waiting in the queue.".into(),
            ));
        }
        let change = Change {
            subject: Subject::Issue,
            id: issue_id,
            action: "work_agent",
            from: serde_json::Value::Null,
            to: json!({ "agent": pick.as_ref().map(|(k, m)| json!({ "kind": k.as_str(), "model": m })) }),
        };
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    /// "I merge this one" on a queued or running item, or off: recorded as the reader's.
    async fn set_work_merge(
        &self,
        issue_id: &str,
        reader_merges: bool,
        actor: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let changed = sqlx::query(
            "UPDATE work_queue SET reader_merges = ? WHERE issue_id = ? AND state != ?",
        )
        .bind(reader_merges)
        .bind(issue_id)
        .bind(Stage::Done.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(AppError::Invalid("That issue is not in the queue.".into()));
        }
        let change = Change {
            subject: Subject::Issue,
            id: issue_id,
            action: "merge_mark",
            from: serde_json::Value::Null,
            to: json!({ "readerMerges": reader_merges }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    async fn move_work(&self, item: &Owner, to: usize, actor: &Actor) -> Result<(), AppError> {
        let cwd = self.queued_cwd(item).await?;
        let mut order = self.queued(&cwd).await?;
        order.retain(|i| i != item);
        order.insert(to.min(order.len()), item.clone());
        let mut tx = crate::begin(&self.pool).await?;
        Self::reorder(&mut tx, &order).await?;
        let (subject, id) = subject_of(item);
        let change = Change {
            subject,
            id: &id,
            action: "requeued",
            from: serde_json::Value::Null,
            to: json!({ "to": to }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    /// `reason`: why, when it isn't the queue's own Remove.
    async fn remove_work(
        &self,
        item: &Owner,
        actor: &Actor,
        reason: Option<&str>,
    ) -> Result<(), AppError> {
        self.queued_cwd(item).await?;
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(&format!("DELETE FROM work_queue WHERE {ITEM}"))
            .bind(item.issue())
            .bind(item.lane())
            .execute(&mut *tx)
            .await?;
        let (subject, id) = subject_of(item);
        let change = Change {
            subject,
            id: &id,
            action: "unqueued",
            from: serde_json::Value::Null,
            to: reason.map_or(serde_json::Value::Null, |r| json!({ "reason": r })),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    /// The reader cleared the item's ready mark: it leaves the queue if it waits there; a running one goes on.
    async fn unready(&self, item: Owner) -> Result<(), AppError> {
        let state: Option<String> =
            sqlx::query_scalar(&format!("SELECT state FROM work_queue WHERE {ITEM}"))
                .bind(item.issue())
                .bind(item.lane())
                .fetch_optional(&self.pool)
                .await?;
        match state.map(|s| Stage::parse(&s)).transpose()? {
            Some(Stage::Queued) => {
                self.remove_work(&item, &Actor::Reader, Some("marked not ready"))
                    .await
            }
            Some(Stage::Running | Stage::Done) | None => Ok(()),
        }
    }

    /// `goal_covers`: the goal this session sets up (or works on a group of) covers these issues too. Each must be
    /// an issue in its repository; the goal's own is left out. How many are recorded.
    async fn cover(
        &self,
        session: &str,
        named: &str,
        issues: &[String],
    ) -> Result<usize, AppError> {
        use crate::local::terminals::Purpose;
        // A repository session names the goal it sets up; a work session has its own.
        let repo = self.terminals.purpose_session(session, Purpose::Repo).await;
        let set_up = match repo {
            Some(_) => self.setup_goal(session, named).await?,
            None => String::new(),
        };
        let goal: Option<(String, Option<String>, String)> = sqlx::query_as(
            "SELECT id, issue_id, cwd FROM goals WHERE (session_id = ?1 OR id = ?2) AND progress = 'setup' UNION ALL \
             SELECT g.id, g.issue_id, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.session_id = ?1 AND gg.state = 'running' LIMIT 1",
        )
        .bind(session)
        .bind(set_up)
        .fetch_optional(&self.pool)
        .await?;
        let (goal, own, cwd) = goal.ok_or_else(|| {
            AppError::Precondition("This session sets up no goal and works on no group.".into())
        })?;
        if own.is_none() {
            return Err(AppError::Precondition(
                "goal_covers is not for a lane's goal: its plan's Issues lines say what each group finishes.".into(),
            ));
        }
        let mut tx = crate::begin(&self.pool).await?;
        let mut recorded = 0;
        for issue in issues.iter().filter(|i| own.as_deref() != Some(i.as_str())) {
            let there: Option<(String, Option<String>, bool)> = sqlx::query_as(
                "SELECT cwd, state, EXISTS (SELECT 1 FROM goals g WHERE g.issue_id = issues.id \
                 AND g.progress IN (?, ?)) FROM issues WHERE id = ?",
            )
            .bind(Progress::Setup.as_str())
            .bind(Progress::Ready.as_str())
            .bind(issue)
            .fetch_optional(&mut *tx)
            .await?;
            match there {
                None => return Err(AppError::Invalid(format!("No issue {issue}."))),
                Some((c, ..)) if c != cwd => {
                    return Err(AppError::Invalid(format!(
                        "Issue {issue} is in another repository ({c})."
                    )));
                }
                Some((_, state, _))
                    if !matches!(state.as_deref(), Some("open" | "in_progress")) =>
                {
                    return Err(AppError::Invalid(format!(
                        "Issue {issue} isn't open ({}): only an open issue can be covered.",
                        state.as_deref().unwrap_or("not saved")
                    )));
                }
                Some((_, _, true)) => {
                    return Err(AppError::Invalid(format!(
                        "Issue {issue} has a goal of its own, set up or running: it closes with that one."
                    )));
                }
                Some(_) => {}
            }
            let added =
                sqlx::query("INSERT OR IGNORE INTO goal_covers (goal_id, issue_id) VALUES (?, ?)")
                    .bind(&goal)
                    .bind(issue)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
            if added > 0 {
                recorded += 1;
                let change = Change {
                    subject: Subject::Goal,
                    id: &goal,
                    action: "covers",
                    from: serde_json::Value::Null,
                    to: json!({ "issue": issue }),
                };
                ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
            }
        }
        self.ledger.commit(tx).await?;
        Ok(recorded)
    }

    /// A goal's Follow-up: a New issue session in its repository, on the repository's default agent, else with the
    /// goal's CLI, kept so the inbox says what to do with its saved issue (`tell_follow_ups`).
    async fn follow_up(&self, goal_id: &str) -> Result<String, AppError> {
        let row: Option<(String, String, String)> =
            sqlx::query_as("SELECT cwd, title, kind FROM goals WHERE id = ?")
                .bind(goal_id)
                .fetch_optional(&self.pool)
                .await?;
        let (cwd, title, kind) = row.ok_or_else(|| AppError::Invalid("No such goal.".into()))?;
        let (kind, model) = match self.repo_default(&cwd).await? {
            Some((kind, model)) => (kind.as_str().to_owned(), model),
            None => (kind, String::new()),
        };
        let parsed = Kind::parse(&kind)
            .ok_or_else(|| AppError::Invalid(format!("The goal's CLI is {kind:?}.")))?;
        let command = self.terminals.command(parsed).await?;
        let prompt = format!(
            "A follow-up to goal \"{title}\" ({goal_id}), whose pull request is in review: ask the reader what \
             should follow, then propose_issue. Once the reader saves it, it is its own issue: from its page the reader \
             sets up the goal of a Work or Idea issue, or queues a bug as a one-shot. The work queue takes no goal \
             the reader hasn't approved."
        );
        let session = self
            .terminals
            .start_session(crate::local::terminals::StartSession {
                kind,
                cwd,
                prompt,
                command,
                model,
                size: (0, 0),
                purpose: crate::local::terminals::Purpose::Issue,
                driver: crate::local::terminals::Driver::Unattended,
                issue_type: String::new(),
                resume: String::new(),
            })
            .await?;
        sqlx::query("INSERT INTO work_follow_ups (session_id, goal_id) VALUES (?, ?)")
            .bind(&session.id)
            .bind(goal_id)
            .execute(&self.pool)
            .await?;
        Ok(session.id)
    }

    /// A follow-up session's saved issue: the inbox says to set up its goal, or queue a bug as a one-shot. The work
    /// queue takes no goal the reader hasn't approved, so it doesn't join the queue on its own.
    async fn tell_follow_ups(&self) -> Result<(), AppError> {
        let saved: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT f.session_id, i.id, i.cwd, i.title FROM work_follow_ups f \
             JOIN issues i ON i.session_id = f.session_id WHERE i.progress IN ('saved', 'filed')",
        )
        .fetch_all(&self.pool)
        .await?;
        for (session, issue, cwd, title) in saved {
            let body = format!(
                "Follow-up issue {issue} (\"{title}\") is saved. Set up its goal from its page if it is a Work or \
                 Idea issue, or queue it as a one-shot if it is a bug: the work queue takes no goal the reader hasn't \
                 approved."
            );
            self.post(
                &cwd,
                Settles::Item(issue.clone()),
                true,
                "A follow-up is saved",
                body,
            )
            .await;
            sqlx::query("DELETE FROM work_follow_ups WHERE session_id = ?")
                .bind(&session)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// A queued (not running) item's repository; refused for one that runs or isn't in the queue.
    async fn queued_cwd(&self, item: &Owner) -> Result<String, AppError> {
        let row: Option<(String, String)> =
            sqlx::query_as(&format!("SELECT cwd, state FROM work_queue WHERE {ITEM}"))
                .bind(item.issue())
                .bind(item.lane())
                .fetch_optional(&self.pool)
                .await?;
        match row
            .map(|(cwd, s)| Stage::parse(&s).map(|s| (cwd, s)))
            .transpose()?
        {
            Some((cwd, Stage::Queued)) => Ok(cwd),
            Some((_, Stage::Running)) => Err(AppError::Precondition(
                "Its goal is running: end the goal to take it out of the queue.".into(),
            )),
            Some((_, Stage::Done)) | None => Err(AppError::Invalid(format!(
                "{} is not in the queue.",
                named_item(item)
            ))),
        }
    }
}

impl HandleCall<goal::AddWork> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::AddWork,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::AddWork> {
        let r = self
            .add_work(
                &m.item,
                m.next,
                m.one_shot,
                m.reader_merges,
                m.agent,
                &m.actor,
            )
            .await;
        // Queued anew: a pick that still can't run is told again.
        if r.is_ok()
            && let Owner::Issue(id) = &m.item
        {
            self.passed.remove(id);
        }
        self.run_queue(me).await;
        Reply::now(r)
    }
}

impl HandleCall<goal::Unanswered> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::Unanswered { cwd, branch }: goal::Unanswered,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::Unanswered> {
        Reply::now(self.unanswered_on(&cwd, &branch).await)
    }
}

impl HandleCall<goal::UnderWay> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::UnderWay(issue): goal::UnderWay,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::UnderWay> {
        let found = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goals g WHERE g.progress = ?1 AND (g.issue_id = ?2 \
             OR EXISTS (SELECT 1 FROM goal_covers c WHERE c.goal_id = g.id AND c.issue_id = ?2)))",
        )
        .bind(Progress::Ready.as_str())
        .bind(&issue)
        .fetch_one(&self.pool)
        .await;
        Reply::now(found.map_err(AppError::from))
    }
}

impl HandleCall<goal::StackedOn> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::StackedOn(url): goal::StackedOn,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StackedOn> {
        Reply::now(self.stacked_on(&url).await)
    }
}

impl HandleCall<goal::MergeTarget> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::MergeTarget(issue_id): goal::MergeTarget,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::MergeTarget> {
        Reply::now(self.merge_target(&issue_id).await)
    }
}

impl HandleCall<goal::SinceReport> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::SinceReport(since): goal::SinceReport,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::SinceReport> {
        Reply::now(self.since_report(since).await)
    }
}

impl HandleCall<goal::ContactMerged> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ContactMerged,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ContactMerged> {
        let r = async {
            let mut tx = crate::begin(&self.pool).await?;
            let change = Change {
                subject: Subject::Goal,
                id: &m.goal,
                action: "contact_merge",
                from: serde_json::Value::Null,
                to: match m.waived_approval {
                    true => {
                        json!({ "pr": m.number, "head": m.head, "reason": m.reason, "approval": "merges PRs" })
                    }
                    false => json!({ "pr": m.number, "head": m.head, "reason": m.reason }),
                },
            };
            ledger::record(&mut tx, &Actor::Session(m.session.clone()), change).await?;
            self.ledger.commit(tx).await
        };
        Reply::now(r.await)
    }
}

impl HandleCall<goal::MergeCandidates> for GoalsServer {
    async fn handle_call(
        &mut self,
        _: goal::MergeCandidates,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::MergeCandidates> {
        let all = self.merge_candidates().await;
        Reply::now(all.map(|all| all.into_iter().map(|(issue, _)| issue).collect()))
    }
}

impl HandleCall<goal::SetWorkMerge> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::SetWorkMerge,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::SetWorkMerge> {
        let r = self
            .set_work_merge(&m.issue_id, m.reader_merges, &m.actor)
            .await;
        self.publish_work().await;
        Reply::now(r)
    }
}

impl HandleCall<goal::SetWorkAgent> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::SetWorkAgent,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::SetWorkAgent> {
        let r = self.set_work_agent(&m.issue_id, m.agent).await;
        self.run_queue(me).await;
        Reply::now(r)
    }
}

impl HandleCall<goal::RepoAgent> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RepoAgent,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RepoAgent> {
        Reply::now(crate::actors::repo_agent(&self.settings, &m.0).await)
    }
}

impl HandleCall<goal::SetWorkControl> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::SetWorkControl,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::SetWorkControl> {
        let r = match Control::from_wire(m.control) {
            Some(Control::Started) if self.terminals.pauses_ai() => {
                self.terminals.refuse_ai_start()
            }
            Some(to) => self.set_control(&m.cwd, to, &Actor::Reader).await,
            None => Err(AppError::Invalid("Name the queue's state.".into())),
        };
        self.run_queue(me).await;
        Reply::now(r)
    }
}

impl HandleCall<goal::SetOrchestration> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::SetOrchestration,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::SetOrchestration> {
        let r = self.set_orchestration(&m.cwd, m.on).await;
        self.run_queue(me).await;
        Reply::now(r)
    }
}

impl HandleCall<goal::OrchestratorAdd> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::OrchestratorAdd,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::OrchestratorAdd> {
        let r = self
            .orchestrator_add(&m.session, &m.issue_id, m.one_shot)
            .await;
        self.run_queue(me).await;
        Reply::now(r)
    }
}

impl HandleCall<goal::MoveWork> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::MoveWork,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::MoveWork> {
        let r = self.move_work(&m.item, m.to, &m.actor).await;
        self.publish_work().await;
        Reply::now(r)
    }
}

impl HandleCall<goal::Cover> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Cover, _: &Ctx<Self>) -> Reply<Self, goal::Cover> {
        Reply::now(self.cover(&m.session, &m.goal, &m.issues).await)
    }
}

impl HandleCall<goal::FollowUp> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::FollowUp,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::FollowUp> {
        Reply::now(self.follow_up(&m.goal_id).await)
    }
}

impl HandleCall<goal::RemoveWork> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::RemoveWork,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::RemoveWork> {
        let r = self.remove_work(&m.item, &m.actor, None).await;
        self.publish_work().await;
        Reply::now(r)
    }
}

impl HandleCall<goal::Unready> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::Unready(issue): goal::Unready,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::Unready> {
        let r = self.unready(Owner::Issue(issue)).await;
        self.publish_work().await;
        Reply::now(r)
    }
}

/// What wakes the runner, besides the queue's own calls.
pub enum Info {
    /// A ledger revision: a goal or an issue changed.
    Ledger(Option<watch::Receiver<u64>>),
    /// The board changed: a proposal started or stopped waiting, so what a goal waits on did.
    Proposals(Option<watch::Receiver<pb::WatchProposalsResponse>>),
    /// The terminals' list changed: a setup session may have given up (`crashing`).
    Sessions(Option<watch::Receiver<WatchTerminalsResponse>>),
    /// The start of a queued goal's group `n`, sent to this server from a task, answered.
    Started {
        goal: String,
        n: i64,
        result: Result<String, AppError>,
    },
    /// An agent's probe answered.
    Probed {
        key: String,
        can: Result<(), String>,
    },
    /// An agent that couldn't run is due a recheck.
    Recheck,
    /// Check running goal-owned sessions for a stalled model and retry or give up.
    StallTick,
    /// A goal's start off the loop is over: its work session, to link (`Err`: the start stopped).
    WorkStarted {
        goal: String,
        /// Its work session; `None` when its repository session sets it up.
        started: Result<Result<Option<String>, AppError>, String>,
    },
    /// A group's start off the loop is over: what it made, to record (`Err`: the start stopped).
    GroupStarted {
        goal: String,
        started: Result<Result<super::group::Started, AppError>, String>,
    },
    /// A goal's PR, opened off the loop at its plan's approval: its repository, number and url, to record.
    PrOpened {
        goal: String,
        opened: Result<Result<(String, i64, String), AppError>, String>,
    },
    /// A group's Close off the loop is over: what it did, to record (`Err`: the close stopped).
    GroupClosed {
        goal: String,
        closed: Result<Result<super::group::Closed, AppError>, String>,
    },
    /// A step's verify off the loop is over: how it ran and its output (`Err`: the verify stopped).
    StepVerified {
        goal: String,
        ran: Result<(super::group::Ran, String), String>,
    },
    /// A goal's cleanup off the loop is over: its groups' cancels and its worktree removals, to record (`Err`: the
    /// cleanup stopped).
    Cleaned {
        goal: String,
        cleaned: Result<super::group::CleanedUp, String>,
    },
    /// A goal's merge check read its waiting groups' PRs off the loop: the reads, to apply (`Err`: the read stopped).
    MergesRead {
        goal: String,
        reads: Result<Vec<super::group::MergeRead>, String>,
    },
    /// A merge check brought the branches above a merge up to date off the loop: what it did, to record; then `removals`
    /// go. `holds`: the goal was marked busy for it.
    Synced {
        goal: String,
        done: Result<super::group::stack::Synced, AppError>,
        holds: bool,
        removals: Vec<super::group::Removal>,
        unread: usize,
    },
    /// The worktrees a merge check freed are removed off the loop: to record; `unread`: the PRs it couldn't read.
    WorktreesRemoved {
        goal: String,
        removed: Result<Vec<super::group::Removed>, String>,
        unread: usize,
    },
    /// A group_adopt's PR is read off the loop: its repository and number, to record (`Err`: the read stopped).
    Adopted {
        goal: String,
        read: Result<Result<(String, i64), AppError>, String>,
    },
    /// A write_pr_description's edit is on its PR: whether its commit has a CI workflow (`Err`: the edit stopped).
    Described {
        goal: String,
        wrote: Result<Result<bool, AppError>, String>,
    },
    /// A stalled session's retry `continue` line was typed (or the session went away while waiting for its prompt).
    Stalled {
        session: String,
        goal: String,
        outcome: anvil_core::local::terminal::TypeOutcome,
        cwd: String,
        attempt: i64,
        since: i64,
        role: String,
    },
}

/// How often the goal actor checks running goal-owned sessions' logs for a stall.
pub(super) const STALL_TICK: Duration = Duration::from_secs(2);

pub(super) fn watch_sessions(
    mut rx: watch::Receiver<WatchTerminalsResponse>,
    me: &Ctx<GoalsServer>,
) {
    me.monitor(
        tokio::spawn(async move { rx.changed().await.ok().map(|()| rx) }),
        |got| Info::Sessions(got.ok().flatten()),
    );
}

/// A goal `g` the queue is finished with, though it may not be merged: every group closed (its PR waits on the reader;
/// each group's review session checked that group's facts), or the reader cancelled its group since its item was queued
/// and none runs (its group went back to `not_started`: the queue doesn't start it again; the reader does, queues it
/// again, or ends the goal).
const FINISHED: &str = "((EXISTS (SELECT 1 FROM goal_groups x WHERE x.goal_id = g.id) \
         AND NOT EXISTS (SELECT 1 FROM goal_groups x WHERE x.goal_id = g.id AND x.state IN ('not_started', 'running'))) \
     OR (NOT EXISTS (SELECT 1 FROM goal_groups x WHERE x.goal_id = g.id AND x.state = 'running') \
         AND COALESCE((SELECT json_extract(e.to_json, '$.cancelled') AND e.at_ms > \
             COALESCE((SELECT MAX(w.added_ms) FROM work_queue w WHERE w.goal_id = g.id), 0) \
           FROM events e WHERE e.subject = 'goal' AND e.subject_id = g.id AND e.action = 'group' \
           ORDER BY e.at_ms DESC, e.id DESC LIMIT 1), 0) = 1))";

/// One row of the queue as the page shows it.
#[derive(sqlx::FromRow)]
struct ListRow {
    cwd: String,
    issue_id: Option<String>,
    lane_id: Option<i64>,
    title: String,
    state: String,
    goal_id: String,
    one_shot: bool,
    reader_merges: bool,
    agent_kind: String,
    agent_model: String,
    automated: bool,
}

/// An issue's named agent: its CLI and model, as picked.
pub(crate) type Pick = (Kind, String);

/// `work_queue.agent_kind` and `agent_model` as a pick, parsed once: empty is none.
fn named(kind: &str, model: String) -> Result<Option<Pick>, sqlx::Error> {
    match (kind, Kind::parse(kind)) {
        ("", _) => Ok(None),
        (_, Some(k @ (Kind::Claude | Kind::Pi))) => Ok(Some((k, model))),
        _ => Err(sqlx::Error::Decode(
            format!("work_queue.agent_kind is {kind:?}").into(),
        )),
    }
}

fn wire_agent((kind, model): Pick) -> Agent {
    Agent {
        kind: match kind {
            Kind::Pi => AgentKind::AGENT_KIND_PI,
            _ => AgentKind::AGENT_KIND_CLAUDE,
        }
        .into(),
        model,
        ..Default::default()
    }
}

/// A "since you left" row: its issue or lane, title, repository, goal, state and when it last started or ended.
type SinceRow = (
    Option<String>,
    Option<i64>,
    String,
    String,
    String,
    String,
    i64,
);

/// A running row: its issue or lane, repository, goal, pool agent and named agent's CLI and model.
type RunningRow = (
    Option<String>,
    Option<i64>,
    String,
    String,
    Option<i64>,
    String,
    String,
);

/// A running item and what its goal says now.
struct Running {
    item: Owner,
    cwd: String,
    goal_id: String,
    /// Its pool agent's index; -1 when it runs with no pool agent (adopted, or its named or default agent).
    agent: i64,
    /// Its named or default agent, kept while that runs it.
    pick: Option<Pick>,
}

/// A pool agent's CLI and model, as a pick compares them.
pub(crate) fn pool_pick(agent: &Agent) -> Pick {
    (kind_of(agent), agent.model.trim().to_owned())
}

/// What a queued one-shot starts on.
enum RunsOn<'a> {
    /// Pool agent `agent`, which clears its pick and moves the turn to `next`.
    Pool { agent: i64, next: i64 },
    /// Its named agent or its repository's default: the turn is left alone.
    Named(&'a Pick),
}

/// A queued head's start: it left the queue (the issue can't start), or its goal runs, or its session didn't start.
enum HeadStart {
    Left,
    Started(String),
    Failed(AppError),
}

impl GoalsServer {
    /// Runs the queue: settles running items, starts the next group of a queued goal whose plan is approved, and
    /// starts each free repository's head issue with the next free agent in turn.
    pub(super) async fn run_queue(&mut self, me: &Ctx<Self>) {
        if let Err(e) = self.run_queue_once(me).await {
            eprintln!("anvil: running the work queue failed: {e:?}");
        }
        self.publish_work().await;
    }

    async fn run_queue_once(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        self.holds.clear();
        self.end_closed_issue_goals(me).await?;
        self.drop_closed().await?;
        self.tell_follow_ups().await?;
        // Pair and Quiet: nothing starts and nothing is finished as "couldn't start"; Assistant's next run goes on.
        if self.terminals.pauses_ai() {
            return Ok(());
        }
        if let Err(e) = self.tell_main().await {
            eprintln!("anvil: telling the queue's sessions of main's CI failed: {e:?}");
        }
        let agents = crate::actors::agents(&self.pool).await?;
        let rows: Vec<RunningRow> = sqlx::query_as(
            "SELECT issue_id, lane_id, cwd, goal_id, agent, agent_kind, agent_model FROM work_queue WHERE state = ?",
        )
        .bind(Stage::Running.as_str())
        .fetch_all(&self.pool)
        .await?;
        let mut busy_agents = HashSet::new();
        // What each busy pool agent runs, as the reader reads it.
        let mut holding: HashMap<i64, String> = HashMap::new();
        // The CLI and model of each running item: a named agent waits while its own runs, or while
        // its CLI runs 2 items.
        let mut using: Vec<Pick> = vec![];
        let mut named_runs: Vec<(Pick, String)> = vec![];
        // The agent a head's start skipped gets the next turn.
        let mut skipped: Option<i64> = None;
        for (issue_id, lane_id, cwd, goal_id, agent, kind, model) in rows {
            let r = Running {
                item: item_of(issue_id, lane_id)?,
                cwd,
                goal_id,
                agent: agent.unwrap_or(-1),
                pick: named(&kind, model)?.filter(|_| agent.is_none()),
            };
            match self.settle(&r, me).await? {
                Settled::Runs => {
                    busy_agents.insert(r.agent);
                    holding.insert(r.agent, named_item(&r.item));
                    match usize::try_from(r.agent).ok().and_then(|i| agents.get(i)) {
                        Some(a) => using.push(pool_pick(a)),
                        None => named_runs.extend(r.pick.map(|p| (p, named_item(&r.item)))),
                    }
                }
                Settled::Done => {}
            }
        }
        // A queue stopping after its current goal stops once no item of it runs.
        let stopping: Vec<String> = sqlx::query_scalar(
            "SELECT cwd FROM work_control c WHERE state = ? AND NOT EXISTS \
             (SELECT 1 FROM work_queue w WHERE w.cwd = c.cwd AND w.state = ?)",
        )
        .bind(Control::Stopping.as_str())
        .bind(Stage::Running.as_str())
        .fetch_all(&self.pool)
        .await?;
        for cwd in stopping {
            self.set_control(&cwd, Control::Stopped, &Actor::System("anvil"))
                .await?;
        }
        // The pool leaves alone an agent a named run already uses.
        let shares = |busy: &mut HashSet<i64>,
                      holding: &mut HashMap<i64, String>,
                      pick: &Pick,
                      what: &str| {
            for (i, a) in agents.iter().enumerate() {
                if pool_pick(a) == *pick {
                    busy.insert(i as i64);
                    holding.entry(i as i64).or_insert_with(|| what.to_owned());
                }
            }
        };
        for (p, what) in &named_runs {
            shares(&mut busy_agents, &mut holding, p, what);
        }
        using.extend(named_runs.into_iter().map(|(p, _)| p));
        // Every pool agent was busy at an earlier head: what holds them, for every later head.
        let mut full: Option<Vec<String>> = None;
        // Goals waiting on an answer only the reader can give: they hold no head this pass.
        let waiting = self.waiting_goals().await?;
        let heads: Vec<(String, Option<String>, Option<i64>, bool)> = sqlx::query_as(
            "SELECT cwd, issue_id, lane_id, one_shot FROM work_queue w WHERE state = ?1 AND position = \
             (SELECT MIN(position) FROM work_queue x WHERE x.cwd = w.cwd AND x.state = ?1) ORDER BY cwd",
        )
        .bind(Stage::Queued.as_str())
        .fetch_all(&self.pool)
        .await?;
        for (cwd, issue_id, lane_id, mut one_shot) in heads {
            let mut item = item_of(issue_id, lane_id)?;
            // Only a started queue starts an item: neither a red main's fix nor an adopted goal runs in a stopped one.
            if self.control(&cwd).await? != Control::Started
                || self.runs_item(&cwd, &waiting).await?
            {
                continue;
            }
            // Main's CI holds the queue: only its fix one-shot runs, wherever it is in the queue.
            let held = self
                .base_held(&cwd, item.issue().unwrap_or_default())
                .await?;
            if held {
                let fix = self.queued_fix(&cwd).await?;
                let (failed, url, url_is_run) = self.base_ci(&cwd).await?;
                self.hold(
                    &cwd,
                    Hold::MainCi {
                        failed,
                        url,
                        url_is_run,
                        fix: fix.clone(),
                    },
                );
                match fix {
                    Some(fix) => (item, one_shot) = (Owner::Issue(fix), true),
                    None => continue,
                }
            }
            // Open PRs cap the queue; a red main's fix (swapped in, or at the head already while main is still red)
            // runs past the limit, so a red main never blocks it for good.
            let fix = held
                || (self.finished_ci(&cwd).await?.0
                    && self.queued_fix(&cwd).await?.as_deref() == item.issue());
            let open = self.open_prs(&cwd).await?;
            if !fix && open >= OPEN_PR_LIMIT {
                let prs = self.open_pr_urls(&cwd).await?;
                self.hold(&cwd, Hold::PrLimit { open, prs });
                continue;
            }
            // A lane, or an issue that isn't a one-shot, runs its goal the reader set up and approved: adopted, with no
            // agent of its own. With none ready (ended or set up again since it was queued) it leaves the queue.
            let issue_id = match item {
                Owner::Issue(id) if one_shot => id,
                _ => {
                    match self.live_goal(&item).await? {
                        Some(goal) => self.adopt(&item, &goal).await?,
                        None => {
                            let body = format!(
                                "{} left the work queue: its goal isn't ready (ended or set up again).",
                                named_item(&item)
                            );
                            self.post(
                                &cwd,
                                Settles::Item(subject_of(&item).1),
                                true,
                                "A queued item couldn't start",
                                body,
                            )
                            .await;
                            self.finish_item(&item, "unstartable").await?;
                        }
                    }
                    continue;
                }
            };
            if let Some((goal, title)) = self.busy_goal(&cwd, &waiting).await? {
                self.hold(&cwd, Hold::AnotherGoal { goal, title });
                continue;
            }
            let mut notes = vec![];
            let default = self.repo_default(&cwd).await?;
            // Its named agent runs it, else its repository's default. Busy, the item waits; one that can't run is waited
            // for too in a repository with a default, and passed over for the pool's turn in one without.
            let own = self.pick_of(&issue_id).await?;
            let whose = match own {
                Some(_) => "picked agent",
                None => "repository's default agent",
            };
            if let Some(pick) = own.or_else(|| default.clone()) {
                let busy = using.contains(&pick)
                    || using.iter().filter(|(k, _)| *k == pick.0).count()
                        >= crate::local::terminals::CLI_RUNS;
                let agent = wire_agent(pick.clone());
                let words = pick_words(&pick);
                let picked = format!("the {whose} {words}");
                let mut wait = format!("{picked} is busy");
                let why = match busy {
                    true => None,
                    false => match self.readiness(&agent, me).await? {
                        Ready::Pending => {
                            wait = format!("{picked} is being checked");
                            None
                        }
                        Ready::No(why) => Some(why),
                        Ready::Yes => match self.start_head(&issue_id, &agent, &cwd).await? {
                            HeadStart::Left => continue,
                            HeadStart::Started(goal) => {
                                self.mark_running(&issue_id, &goal, RunsOn::Named(&pick))
                                    .await?;
                                self.passed.remove(&issue_id);
                                let what = named_item(&Owner::Issue(issue_id.clone()));
                                shares(&mut busy_agents, &mut holding, &pick, &what);
                                using.push(pick);
                                continue;
                            }
                            HeadStart::Failed(e) => {
                                let why = format!("its session didn't start: {}", reason(&e));
                                let key = self.probe_key(&agent).await?;
                                self.remember(key, Err(why.clone()), me);
                                Some(why)
                            }
                        },
                    },
                };
                let Some(why) = why else {
                    self.hold(&cwd, Hold::NoAgent(vec![wait]));
                    continue;
                };
                let waits = default.is_some();
                if self.passed.get(&issue_id) != Some(&pick) {
                    self.passed.insert(issue_id.clone(), pick);
                    let (subject, body) = match waits {
                        true => (
                            "A queued issue waits for its agent",
                            format!(
                                "Issue {issue_id} waits, and its repository's queue with it: the {whose} {words} can't \
                                 run: {why}. Anvil checks it again every minute. To go on without it, change the \
                                 repository's default agent on the Work queue page, or name another agent on the \
                                 issue's page."
                            ),
                        ),
                        false => (
                            "A picked agent was passed over",
                            format!(
                                "Issue {issue_id}'s picked agent {words} was passed over: {why}. The pool's next agent \
                                 takes it."
                            ),
                        ),
                    };
                    self.post(&cwd, Settles::Item(issue_id.clone()), waits, subject, body)
                        .await;
                }
                if waits {
                    self.hold(
                        &cwd,
                        Hold::NoAgent(vec![format!("{picked} can't run: {why}")]),
                    );
                    continue;
                }
                notes.push(format!("{picked} was passed over: {why}"));
            }
            if let Some(notes) = &full {
                self.hold(&cwd, Hold::NoAgent(notes.clone()));
                continue;
            }
            if agents.is_empty() {
                notes.push("the pool has no agents".into());
                self.hold(&cwd, Hold::NoAgent(notes));
                continue;
            }
            let turn: i64 = sqlx::query_scalar("SELECT next FROM work_turn WHERE id = 1")
                .fetch_optional(&self.pool)
                .await?
                .unwrap_or(0);
            let n = agents.len() as i64;
            let mut started = false;
            let mut pool = vec![];
            for k in 0..n {
                let i = (turn + k).rem_euclid(n);
                let agent = &agents[i as usize];
                let label = agent_label(i, agent);
                if busy_agents.contains(&i) {
                    let what = holding.get(&i).map_or("an item", String::as_str);
                    pool.push(format!("{label} runs {what}"));
                    continue;
                }
                if skipped == Some(i) {
                    pool.push(format!("{label} sits out this turn"));
                    continue;
                }
                match self.readiness(agent, me).await? {
                    // Its probe is on its way: wait for it, so the turn stays in order.
                    Ready::Pending => {
                        pool.push(format!("{label} is being checked"));
                        break;
                    }
                    Ready::No(why) => {
                        pool.push(format!("{label} can't run: {why}"));
                        self.notice(&cwd, i, agent, &why).await;
                        skipped.get_or_insert(i);
                        continue;
                    }
                    Ready::Yes => {}
                }
                match self.start_head(&issue_id, agent, &cwd).await? {
                    HeadStart::Left => {
                        started = true;
                        break;
                    }
                    HeadStart::Started(goal) => {
                        let next = skipped.unwrap_or((i + 1) % n);
                        self.mark_running(&issue_id, &goal, RunsOn::Pool { agent: i, next })
                            .await?;
                        self.noticed.remove(&i);
                        self.passed.remove(&issue_id);
                        busy_agents.insert(i);
                        holding.insert(i, named_item(&Owner::Issue(issue_id.clone())));
                        using.push(pool_pick(agent));
                        skipped = None;
                        started = true;
                        break;
                    }
                    // Its session didn't start: the agent waits out a recheck, and the next one tries.
                    HeadStart::Failed(e) => {
                        let why = format!("its session didn't start: {}", reason(&e));
                        pool.push(format!("{label} can't run: {why}"));
                        self.unable(i, agent, &why, &cwd, me).await?;
                        skipped.get_or_insert(i);
                    }
                }
            }
            if !started {
                if busy_agents.len() as i64 >= n {
                    full = Some(pool.clone());
                }
                notes.extend(pool);
                self.hold(&cwd, Hold::NoAgent(notes));
            }
        }
        Ok(())
    }

    /// A queued one-shot head's issue, checked and started on `agent`. An issue that can't start (closed, or a goal of
    /// its own already) leaves the queue.
    async fn start_head(
        &mut self,
        issue_id: &str,
        agent: &Agent,
        cwd: &str,
    ) -> Result<HeadStart, AppError> {
        // Its type again: it may have changed since it was queued.
        match self
            .startable(issue_id)
            .await
            .and_then(|got| refuse_one_shot(&got))
        {
            Ok(()) => {}
            Err(AppError::Invalid(why) | AppError::Precondition(why)) => {
                let body = format!("Issue {issue_id} left the work queue: {why}");
                self.post(
                    cwd,
                    Settles::Item(issue_id.to_owned()),
                    true,
                    "A queued issue couldn't start",
                    body,
                )
                .await;
                self.finish_item(&Owner::Issue(issue_id.to_owned()), "unstartable")
                    .await?;
                return Ok(HeadStart::Left);
            }
            Err(e) => return Err(e),
        }
        // A one-shot is a ready goal of one group: `settle` starts that group, as a goal's group 1.
        let goal = self
            .one_shot_goal(issue_id, kind_of(agent).as_str(), &agent.model, false)
            .await;
        Ok(match goal {
            Ok(goal) => HeadStart::Started(goal),
            Err(e) => HeadStart::Failed(e),
        })
    }

    /// A queued issue's named agent.
    async fn pick_of(&self, issue_id: &str) -> Result<Option<Pick>, sqlx::Error> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT agent_kind, agent_model FROM work_queue WHERE issue_id = ?")
                .bind(issue_id)
                .fetch_optional(&self.pool)
                .await?;
        row.map_or(Ok(None), |(k, m)| named(&k, m))
    }

    /// The first goal a repository runs outside its queue: any goal its work session sets up (one its repository session
    /// sets up runs nothing), or ready with a group started and not
    /// [`FINISHED`] for the queue, its id and title. An approved goal with no group started runs nothing yet, queued or
    /// not. A running queued item is `runs_item`'s. A goal in [`Self::waiting_goals`] holds nothing: the queue moves
    /// past it and it goes on when answered.
    async fn busy_goal(
        &self,
        cwd: &str,
        waiting: &HashSet<String>,
    ) -> Result<Option<(String, String)>, sqlx::Error> {
        let sql = format!(
            "SELECT g.id, g.title FROM goals g WHERE g.cwd = ?1 AND ((g.progress = ?3 AND g.setup_by = ?5) OR (g.progress = ?4 AND EXISTS \
               (SELECT 1 FROM goal_groups x WHERE x.goal_id = g.id AND x.state != 'not_started'))) AND NOT {FINISHED} \
             AND NOT EXISTS (SELECT 1 FROM work_queue x WHERE x.goal_id = g.id AND x.state = ?2) \
             AND NOT EXISTS (SELECT 1 FROM work_queue x WHERE x.issue_id = g.issue_id AND x.state = ?2) \
             AND NOT EXISTS (SELECT 1 FROM work_queue x WHERE x.lane_id = g.lane_id AND x.state = ?2) \
             ORDER BY g.created_ms"
        );
        let rows: Vec<(String, String)> = sqlx::query_as(&sql)
            .bind(cwd)
            .bind(Stage::Queued.as_str())
            .bind(Progress::Setup.as_str())
            .bind(Progress::Ready.as_str())
            .bind(SetupBy::WorkSession.as_str())
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().find(|(id, _)| !waiting.contains(id)))
    }

    /// The goals waiting on an answer only the reader can give (plan 28e7c740 item 8: the queue moves on past a
    /// blocked goal, it goes on when answered). With the point of contact answering everything (Settings › Agents),
    /// its `decide` covers all but what [`readers_alone`](crate::local::proposals::readers_alone) keeps for the
    /// reader, so only that blocks: a waiting proposal of that line. With the setting off, any waiting proposal of
    /// the goal, or an asked step of its running group, waits on the reader. Inbox threads are never the signal: a
    /// session may have written the contact and asked the reader nothing (ANVIL-369), and an asked step goes to the
    /// contact to tick when it answers everything. A goal that waits holds neither `busy_goal` nor `runs_item`, and
    /// answers arrive to its own live session: each running item settles on its own row, so the goal goes on beside
    /// the item that started past it.
    async fn waiting_goals(&self) -> Result<HashSet<String>, AppError> {
        let decides = crate::actors::contact(&self.pool)
            .await?
            .is_some_and(|c| c.decides);
        let mut set: HashSet<String> = self
            .board
            .watch()
            .borrow()
            .proposals
            .iter()
            .filter(|p| !p.goal_id.is_empty() && (!decides || readers_alone(p)))
            .map(|p| p.goal_id.clone())
            .collect();
        if !decides {
            let asked: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT s.goal_id FROM goal_steps s JOIN goal_groups gg \
                 ON gg.goal_id = s.goal_id AND gg.n = s.group_n AND gg.state = 'running' \
                 WHERE s.asked_ms IS NOT NULL AND s.done_ms IS NULL AND s.replaced_ms IS NULL",
            )
            .fetch_all(&self.pool)
            .await?;
            set.extend(asked);
        }
        set.extend(self.standing().await?.into_iter().map(|(goal, ..)| goal));
        Ok(set)
    }

    /// The goals with one PR per group that go on only once the reader acts, on what, and its url when it is a pull
    /// request: one closed without a merge, or a work session that ended before what its next group waits for.
    pub(super) async fn standing(&self) -> Result<Vec<(String, String, Option<String>)>, AppError> {
        let closed: Vec<(String, i64, Option<String>)> = sqlx::query_as(
            "SELECT DISTINCT gg.goal_id, gg.pr_number, gg.pr_url FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.pr_closed AND gg.state = 'closed' AND gg.pr_number IS NOT NULL AND g.progress = 'ready'",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut stand: Vec<(String, String, Option<String>)> = closed
            .into_iter()
            .map(|(goal, pr, url)| (goal, format!("#{pr}, closed without a merge"), url))
            .collect();
        let between: Vec<(String, String)> = sqlx::query_as(
            "SELECT g.id, COALESCE(g.session_id, '') FROM goals g WHERE g.progress = 'ready' AND EXISTS \
             (SELECT 1 FROM goal_groups WHERE goal_id = g.id AND state = 'closed' AND ends_pr = 1) AND NOT EXISTS \
             (SELECT 1 FROM goal_groups WHERE goal_id = g.id AND state = 'running')",
        )
        .fetch_all(&self.pool)
        .await?;
        for (goal, session) in between {
            use super::gate::Held;
            let before = match super::gate::holds(&self.pool, &goal).await? {
                Some(Held::Gate(n)) => format!("group {n}'s final gate"),
                Some(Held::Look { pr, .. }) => format!("it looked at {pr}"),
                Some(Held::Closed { .. }) | None => continue,
            };
            // One left crashing isn't started again either.
            let state = self.terminals.purpose_session_state(&session).await?;
            if state.is_some_and(|(_, s)| {
                s.live() && s != crate::local::terminals::SessionState::Crashing
            }) {
                continue;
            }
            let why =
                format!("its work session, which ended before {before} (Resume brings it back)");
            stand.push((goal, why, None));
        }
        Ok(stand)
    }

    /// A head's first hold this pass; a later one doesn't replace it.
    fn hold(&mut self, cwd: &str, hold: Hold) {
        self.holds.entry(cwd.to_owned()).or_insert(hold);
    }

    /// What the status of a queue main holds says: whether it waits on red itself, not on a run still going after it,
    /// and the address of the run that holds it, or of main's commit while none exists (`false`; empty in an event older
    /// than the url). Past a commit with no run (`none`), that is the last finished run.
    async fn base_ci(&self, cwd: &str) -> Result<(bool, String, bool), sqlx::Error> {
        let row: Option<(bool, String, bool)> = sqlx::query_as(
            "WITH ci AS (SELECT id, to_json AS j, json_extract(to_json, '$.state') AS state FROM events \
               WHERE subject = 'ci' AND action = 'base_ci' AND json_extract(to_json, '$.cwd') = ?) \
             SELECT state != 'pending', COALESCE(json_extract(j, '$.url'), ''), COALESCE(json_extract(j, '$.run'), 0) \
             FROM ci WHERE state IN ('passed', 'failed') OR (state = 'pending' AND id = (SELECT MAX(id) FROM ci)) \
             ORDER BY id DESC LIMIT 1",
        )
        .bind(cwd)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.unwrap_or_default())
    }

    /// The urls of the repository's open PRs from queued work, `open_prs`' done items, in queue order. A PR the
    /// reader snoozed or muted is left out: it holds no slot.
    async fn open_pr_urls(&self, cwd: &str) -> Result<Vec<String>, sqlx::Error> {
        let urls: Vec<String> = sqlx::query_scalar(
            "SELECT gg.pr_url FROM work_queue w JOIN goal_groups gg ON gg.goal_id = w.goal_id \
             WHERE w.cwd = ? AND gg.pr_number IS NOT NULL AND NOT gg.pr_closed AND COALESCE(gg.pr_url, '') != '' \
             AND NOT EXISTS (SELECT 1 FROM events e WHERE e.subject = 'goal' AND e.subject_id = w.goal_id \
               AND e.action = 'pr_event' AND json_extract(e.to_json, '$.pr') = gg.pr_number \
               AND json_extract(e.to_json, '$.kind') IN ('merged', 'closed')) \
             GROUP BY gg.pr_url ORDER BY MIN(w.position), gg.pr_url",
        )
        .bind(cwd)
        .fetch_all(&self.pool)
        .await?;
        let aside = self.set_aside().await;
        Ok(urls.into_iter().filter(|u| !aside.contains(u)).collect())
    }

    /// The PRs the reader snoozed or muted in the review queue. With the queue down, none: every PR then counts.
    /// shortcut: a snooze or mute alone doesn't run the queue; its next pass (any goal or issue change) sees it. Make
    /// the review queue's changes run it if that wait shows.
    async fn set_aside(&self) -> HashSet<String> {
        match self.queue.send(crate::review::queue::SetAside).await {
            Ok(urls) => urls,
            Err(e) => {
                eprintln!("anvil: the review queue is unavailable, so snoozed PRs count: {e}");
                HashSet::new()
            }
        }
    }

    /// Whether a red main holds a repository's queue: its last finished `base_ci` (the watcher's, at the default
    /// branch's head) failed. A run still going, or a commit with none, changes nothing. A red main's fix (the watcher's
    /// `base_fix` ticket, once the reader queues it) runs anyway; a scheduled workflow's ticket (`scheduled`) is neither
    /// a fix nor a defer here.
    async fn base_held(&self, cwd: &str, issue_id: &str) -> Result<bool, sqlx::Error> {
        // Held from a red run until one passes, unless the item is a fix, or the point of contact's latest decision on
        // a ticket filed (or commented) at that red commit is a defer.
        sqlx::query_scalar(
            "WITH last AS (SELECT json_extract(to_json, '$.state') AS state, json_extract(to_json, '$.sha') AS sha \
               FROM events WHERE subject = 'ci' AND action = 'base_ci' AND json_extract(to_json, '$.cwd') = ?1 \
               AND json_extract(to_json, '$.state') IN ('passed', 'failed') ORDER BY id DESC LIMIT 1) \
             SELECT COALESCE((SELECT state = 'failed' FROM last), 0) \
             AND NOT EXISTS (SELECT 1 FROM events WHERE subject = 'ci' AND action = 'base_fix' \
               AND json_extract(to_json, '$.scheduled') IS NOT 1 \
               AND json_extract(to_json, '$.issue') = ?2) \
             AND NOT EXISTS (SELECT 1 FROM events f JOIN last ON json_extract(f.to_json, '$.sha') = last.sha \
               WHERE f.subject = 'ci' AND f.action = 'base_fix' AND json_extract(f.to_json, '$.cwd') = ?1 \
               AND json_extract(f.to_json, '$.scheduled') IS NOT 1 \
               AND (SELECT json_extract(t.to_json, '$.decision') FROM events t WHERE t.subject = 'issue' \
                 AND t.subject_id = json_extract(f.to_json, '$.issue') AND t.action = 'triage' \
                 ORDER BY t.id DESC LIMIT 1) = ?3)",
        )
        .bind(cwd)
        .bind(issue_id)
        .bind(anvil_core::local::issue::TicketDecision::Defer.as_str())
        .fetch_one(&self.pool)
        .await
    }

    /// main's last finished CI run, as the watcher recorded it: whether it failed, and its commit. Not red with none.
    async fn finished_ci(&self, cwd: &str) -> Result<(bool, String), sqlx::Error> {
        let row: Option<(bool, String)> = sqlx::query_as(
            "SELECT json_extract(to_json, '$.state') = 'failed', COALESCE(json_extract(to_json, '$.sha'), '') \
             FROM events WHERE subject = 'ci' AND action = 'base_ci' AND json_extract(to_json, '$.cwd') = ? \
             AND json_extract(to_json, '$.state') IN ('passed', 'failed') ORDER BY id DESC LIMIT 1",
        )
        .bind(cwd)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.unwrap_or_default())
    }

    /// Tells each running item's work session once that main is red, so it doesn't chase a failure that isn't its own,
    /// and once that it is green again, also when its item has left the queue for its final gate by then. A red main's
    /// fix is told neither. The ledger keeps what a session was told (`main_ci`).
    async fn tell_main(&self) -> Result<(), AppError> {
        let rows: Vec<(String, String, String, bool, bool)> = sqlx::query_as(
            "SELECT w.cwd, g.id, g.session_id, w.state = ?, \
               COALESCE((SELECT json_extract(e.to_json, '$.red') FROM events e WHERE e.subject = 'goal' \
                 AND e.subject_id = g.id AND e.action = 'main_ci' \
                 AND json_extract(e.to_json, '$.session') = g.session_id ORDER BY e.id DESC LIMIT 1), 0) \
             FROM work_queue w JOIN goals g ON g.id = w.goal_id WHERE COALESCE(g.session_id, '') != '' \
             AND NOT EXISTS (SELECT 1 FROM events f WHERE f.subject = 'ci' AND f.action = 'base_fix' \
               AND json_extract(f.to_json, '$.scheduled') IS NOT 1 \
               AND json_extract(f.to_json, '$.issue') = w.issue_id)",
        )
        .bind(Stage::Running.as_str())
        .fetch_all(&self.pool)
        .await?;
        for (cwd, goal, session, running, told) in rows {
            if !running && !told {
                continue;
            }
            let (red, sha) = self.finished_ci(&cwd).await?;
            // Told already, or red only once its item left the queue.
            if red == told || (red && !running) {
                continue;
            }
            // Paused, it is told on a later pass, if that is still so; at rest, its pull request is out already.
            if self.terminals.purpose_session_state(&session).await?
                != Some((
                    crate::local::terminals::Purpose::Work,
                    crate::local::terminals::SessionState::Running,
                ))
            {
                continue;
            }
            let at = &sha[..sha.len().min(10)];
            let line = match red {
                true => format!(
                    "[Anvil] main's CI failed at {at}: a failure you share with main isn't yours to fix. Go on with your \
                     work; Anvil tells you when main is green."
                ),
                false => format!(
                    "[Anvil] main is green again at {at}: take it in (merge_main) before your pull request is ready, \
                     then go on."
                ),
            };
            // Kept before it is recorded: a crash in between says it twice rather than never.
            if let Err(e) = self.terminals.wake(&session, &line).await {
                eprintln!("anvil: telling session {session} of main's CI failed: {e:?}");
                continue;
            }
            let mut tx = crate::begin(&self.pool).await?;
            let change = Change {
                subject: Subject::Goal,
                id: &goal,
                action: "main_ci",
                from: serde_json::Value::Null,
                to: json!({ "red": red, "sha": sha, "session": session }),
            };
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            self.ledger.commit(tx).await?;
        }
        Ok(())
    }

    /// The repository's items holding a slot of `OPEN_PR_LIMIT`: running, or with a PR not yet merged or closed that
    /// the reader hasn't snoozed or muted.
    async fn open_prs(&self, cwd: &str) -> Result<i64, sqlx::Error> {
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT w.rowid, w.state, COALESCE(gg.pr_url, '') FROM work_queue w LEFT JOIN goal_groups gg \
               ON gg.goal_id = w.goal_id AND gg.pr_number IS NOT NULL AND NOT gg.pr_closed \
             WHERE w.cwd = ? AND (w.state = ? OR (gg.pr_number IS NOT NULL AND NOT EXISTS (SELECT 1 FROM events e \
               WHERE e.subject = 'goal' AND e.subject_id = w.goal_id AND e.action = 'pr_event' \
               AND json_extract(e.to_json, '$.pr') = gg.pr_number AND json_extract(e.to_json, '$.kind') IN ('merged', 'closed'))))",
        )
        .bind(cwd)
        .bind(Stage::Running.as_str())
        .fetch_all(&self.pool)
        .await?;
        let aside = self.set_aside().await;
        let running = Stage::Running.as_str();
        let holding: HashSet<i64> = rows
            .into_iter()
            .filter(|(_, state, url)| state == running || !aside.contains(url))
            .map(|(row, _, _)| row)
            .collect();
        Ok(i64::try_from(holding.len()).unwrap_or(i64::MAX))
    }

    /// Whether `issue` is a red main's fix (the watcher's `base_fix` ticket).
    async fn is_fix(&self, issue: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE subject = 'ci' AND action = 'base_fix' \
             AND json_extract(to_json, '$.issue') = ?)",
        )
        .bind(issue)
        .fetch_one(&self.pool)
        .await
    }

    /// The repository's first queued fix for a red main (the watcher's `base_fix`, never a scheduled workflow's).
    async fn queued_fix(&self, cwd: &str) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT w.issue_id FROM work_queue w WHERE w.cwd = ? AND w.state = ? AND EXISTS (SELECT 1 FROM events e \
             WHERE e.subject = 'ci' AND e.action = 'base_fix' AND json_extract(e.to_json, '$.scheduled') IS NOT 1 \
             AND json_extract(e.to_json, '$.issue') = w.issue_id) \
             ORDER BY w.position LIMIT 1",
        )
        .bind(cwd)
        .bind(Stage::Queued.as_str())
        .fetch_optional(&self.pool)
        .await
    }

    /// Whether a repository's queue runs an item. A running item whose goal waits on the reader alone (in
    /// [`Self::waiting_goals`]) holds no head: the queue moves past it, and it goes on when answered. Once it stops
    /// waiting nothing new starts past it, so the repository is one running item again.
    async fn runs_item(&self, cwd: &str, waiting: &HashSet<String>) -> Result<bool, sqlx::Error> {
        let goals: Vec<String> =
            sqlx::query_scalar("SELECT goal_id FROM work_queue WHERE cwd = ? AND state = ?")
                .bind(cwd)
                .bind(Stage::Running.as_str())
                .fetch_all(&self.pool)
                .await?;
        Ok(goals.iter().any(|g| !waiting.contains(g)))
    }

    /// The item's goal the reader set up and approved (ready): an issue's or a lane's.
    async fn live_goal(&self, item: &Owner) -> Result<Option<String>, sqlx::Error> {
        let sql = match item {
            Owner::Issue(_) => {
                "SELECT id FROM goals WHERE issue_id = ? AND progress = 'ready' ORDER BY created_ms DESC LIMIT 1"
            }
            Owner::Lane(_) => {
                "SELECT id FROM goals WHERE lane_id = ? AND progress = 'ready' ORDER BY created_ms DESC LIMIT 1"
            }
        };
        let q = sqlx::query_scalar(sql);
        match item {
            Owner::Issue(id) => q.bind(id.clone()),
            Owner::Lane(id) => q.bind(*id),
        }
        .fetch_optional(&self.pool)
        .await
    }

    /// A queued issue whose goal the reader set up runs with that goal; no agent is taken.
    async fn adopt(&self, item: &Owner, goal_id: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(&format!(
            "UPDATE work_queue SET state = ?, goal_id = ?, agent = NULL, position = 0 WHERE {ITEM}"
        ))
        .bind(Stage::Running.as_str())
        .bind(goal_id)
        .bind(item.issue())
        .bind(item.lane())
        .execute(&mut *tx)
        .await?;
        let (subject, id) = subject_of(item);
        let change = Change {
            subject,
            id: &id,
            action: "work_started",
            from: serde_json::Value::Null,
            to: json!({ "goal": goal_id, "adopted": true }),
        };
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await
    }

    /// One running item: done once its goal's last group closed, or the goal stopped, and its next group started while
    /// it waits (an adopted goal's plan is approved; a one-shot's is its issue). After group 1 that is only a goal whose
    /// groups haven't changed since it was queued: `finish_group` starts the group after one that closes meanwhile, or
    /// leaves it `held` for the queue. A stopped queue starts nothing and takes nothing over.
    async fn settle(&mut self, r: &Running, me: &Ctx<Self>) -> Result<Settled, AppError> {
        let sql = format!(
            "SELECT g.progress, g.kind, {FINISHED}, \
             (SELECT MIN(x.n) FROM goal_groups x WHERE x.goal_id = g.id AND x.state = 'not_started' \
               AND NOT EXISTS (SELECT 1 FROM goal_groups y WHERE y.goal_id = g.id AND y.state = 'running') \
               AND (x.n = 1 OR EXISTS (SELECT 1 FROM work_queue w WHERE w.goal_id = g.id AND w.held = 1) \
                 OR COALESCE((SELECT MAX(e.at_ms) FROM events e WHERE e.subject = 'goal' \
                 AND e.subject_id = g.id AND e.action = 'group'), 0) <= \
                 (SELECT MAX(w.added_ms) FROM work_queue w WHERE w.goal_id = g.id))) \
             FROM goals g WHERE g.id = ?"
        );
        let row: Option<(String, String, bool, Option<i64>)> = sqlx::query_as(&sql)
            .bind(&r.goal_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some((progress, kind, finished, next)) = row else {
            self.finish_item(&r.item, "no goal").await?;
            return Ok(Settled::Done);
        };
        let progress_text = progress;
        let progress = Progress::parse(&progress_text);
        if finished
            || matches!(
                progress,
                Some(Progress::Done | Progress::Ended | Progress::SetupCancelled)
            )
        {
            self.finish_item(&r.item, &progress_text).await?;
            // Queued again, the goal's start is sent again, even one that failed.
            self.starting.remove(&r.goal_id);
            return Ok(Settled::Done);
        }
        let stopped = self.control(&r.cwd).await? == Control::Stopped;
        if progress == Some(Progress::Ready)
            && !stopped
            && let Some(n) = next
            // A closed group's pull request is at its final gate: finish_group's session goes on from there.
            && super::gate::holds(&self.pool, &r.goal_id).await?.is_none()
            // Its PR is still opening: the queue looks again once that is over.
            && !self.busy.contains(&r.goal_id)
            && self.starting.insert(r.goal_id.clone())
        {
            self.send_start(&r.goal_id, n, kind, me);
        }
        // A group already under way in a session the reader steered: the queue takes it over once no verify or
        // finish_group runs in it.
        if progress == Some(Progress::Ready)
            && !stopped
            && !self.busy.contains(&r.goal_id)
            && !self.stops.contains_key(&r.goal_id)
        {
            self.take_over(&r.goal_id).await?;
        }
        self.tell_stops(r).await?;
        Ok(Settled::Runs)
    }

    /// Starts the goal's group `n`, sent to this server from a task: `Info::Started` brings the answer.
    pub(super) fn send_start(&self, goal: &str, n: i64, kind: String, me: &Ctx<Self>) {
        let (handle, goal) = (me.handle(), goal.to_owned());
        let failed = goal.clone();
        let start = tokio::spawn(async move {
            let msg = goal::StartGroup {
                goal_id: goal.clone(),
                n,
                kind,
                model: None,
                tell: true,
            };
            let result = match handle.send(msg).await {
                Ok(r) => r,
                Err(e) => Err(super::down(e)),
            };
            (goal, result)
        });
        me.monitor(start, move |got| match got {
            Ok((goal, result)) => Info::Started { goal, n, result },
            Err(e) => Info::Started {
                goal: failed,
                n,
                result: Err(AppError::Precondition(format!("The start stopped: {e}"))),
            },
        });
    }

    /// The queue's goal's running group, built by its work session the reader steered: relaunched unattended (no
    /// research servers), and told to go on.
    async fn take_over(&self, goal: &str) -> Result<(), AppError> {
        let running: Option<(i64, String)> = sqlx::query_as(
            "SELECT gg.n, gg.session_id FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ? AND gg.state = 'running' AND gg.session_id = g.session_id",
        )
        .bind(goal)
        .fetch_optional(&self.pool)
        .await?;
        let Some((n, session)) = running else {
            return Ok(());
        };
        // A paused one (the reader's Pause, Quiet mode) stays paused: its Resume decides again.
        let Some((
            crate::local::terminals::Purpose::Work,
            state @ crate::local::terminals::SessionState::Running,
        )) = self.terminals.purpose_session_state(&session).await?
        else {
            return Ok(());
        };
        if self
            .drive_as(&session, state, crate::local::terminals::Driver::Unattended)
            .await?
        {
            super::group::tell(
                self.terminals.clone(),
                session,
                format!(
                    "[Anvil] The work queue runs this goal now, with no one watching: go on with group {n} where you \
                     left off (group_status)."
                ),
            );
        }
        Ok(())
    }

    /// A queued goal's running group whose session crashed or ended before it finished: the inbox says what stopped and
    /// what the reader can do, once per session.
    async fn tell_stops(&mut self, r: &Running) -> Result<(), AppError> {
        let groups: Vec<(i64, String)> = sqlx::query_as(
            "SELECT n, session_id FROM goal_groups WHERE goal_id = ? AND state = 'running' AND session_id != ''",
        )
        .bind(&r.goal_id)
        .fetch_all(&self.pool)
        .await?;
        let stopped: Vec<(String, &'static str, i64)> = {
            let list = self.terminals.watch();
            let list = list.borrow();
            let why = |id: &str| {
                list.sessions
                    .iter()
                    .find(|s| s.id == id)
                    // A purpose session whose CLI exits is restarted; it ends `closed` or `cancelled` only when
                    // someone Closes or Cancels it, so giving up (`crashing`) is the one stop nobody chose.
                    .and_then(|s| (s.state == "crashing").then_some("its session kept exiting"))
            };
            groups
                .iter()
                .filter_map(|(n, id)| why(id).map(|w| (id.clone(), w, *n)))
                .collect()
        };
        for (session, why, n) in stopped {
            if !self.told.insert(session) {
                continue;
            }
            let title: String = sqlx::query_scalar("SELECT title FROM goals WHERE id = ?")
                .bind(&r.goal_id)
                .fetch_one(&self.pool)
                .await?;
            let what = format!("Group {n}");
            let todo = "Resume its session from the dock, Start the group again from the goal page, or End the goal.";
            let body = format!("{what} of queued goal \"{title}\" stopped: {why}. {todo}");
            self.post(
                &r.cwd,
                Settles::Work(r.goal_id.clone()),
                true,
                &format!("{what} of a queued goal stopped"),
                body,
            )
            .await;
        }
        Ok(())
    }

    /// Whether an agent can run, from its last probe while that is fresh and its settings unchanged; otherwise a
    /// probe starts off the loop (a host that doesn't answer takes up to `HOST_WAIT`) and its answer runs the queue.
    async fn readiness(&mut self, agent: &Agent, me: &Ctx<Self>) -> Result<Ready, AppError> {
        let key = self.probe_key(agent).await?;
        if let Some(p) = self.probes.get(&key) {
            match &p.can {
                None => return Ok(Ready::Pending),
                Some(can) if p.at.elapsed() < RECHECK => {
                    return Ok(match can {
                        Ok(()) => Ready::Yes,
                        Err(why) => Ready::No(why.clone()),
                    });
                }
                Some(_) => {}
            }
        }
        let (program, host) = match needs(&self.terminals, agent).await? {
            Ok(needs) => needs,
            Err(why) => {
                self.remember(key, Err(why.clone()), me);
                return Ok(Ready::No(why));
            }
        };
        self.probes.insert(
            key.clone(),
            Probe {
                at: Instant::now(),
                can: None,
            },
        );
        let probe = tokio::spawn(async move { can_run(&program, host).await });
        me.monitor(probe, move |got| Info::Probed {
            key,
            can: got.unwrap_or_else(|e| Err(format!("its check stopped: {e}"))),
        });
        Ok(Ready::Pending)
    }

    /// What a probe is for: the agent's CLI, command and model, so a settings change probes again.
    async fn probe_key(&self, agent: &Agent) -> Result<String, AppError> {
        let kind = kind_of(agent);
        let command = self.terminals.command(kind).await?;
        Ok(format!(
            "{}\n{command}\n{}",
            kind.as_str(),
            agent.model.trim()
        ))
    }

    /// Keeps what was learned about an agent; one that can't run is looked at again after `RECHECK`.
    fn remember(&mut self, key: String, can: Result<(), String>, me: &Ctx<Self>) {
        if can.is_err() {
            me.send_after(RECHECK, Info::Recheck);
        }
        self.probes.insert(
            key,
            Probe {
                at: Instant::now(),
                can: Some(can),
            },
        );
    }

    /// A probe answered.
    pub(super) fn probed(&mut self, key: String, can: Result<(), String>, me: &Ctx<Self>) {
        self.remember(key, can, me);
    }

    /// An agent turned out unable to run (its session didn't start, or kept exiting): it waits out a recheck, and
    /// the reader is told once.
    async fn unable(
        &mut self,
        i: i64,
        agent: &Agent,
        why: &str,
        cwd: &str,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        let key = self.probe_key(agent).await?;
        self.remember(key, Err(why.to_owned()), me);
        self.notice(cwd, i, agent, why).await;
        Ok(())
    }

    /// Tells the reader an agent was skipped, once until it runs again.
    async fn notice(&mut self, cwd: &str, i: i64, agent: &Agent, why: &str) {
        if self.noticed.insert(i) {
            self.post_skip(cwd, i, agent, why).await;
        }
    }

    /// Group `n` of a queued goal didn't start: it isn't sent again (the reader starts it from the goal page), and
    /// the inbox says why.
    pub(super) async fn start_failed(&self, goal: &str, n: i64, e: &AppError) {
        let cwd: Result<Option<String>, sqlx::Error> =
            sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
                .bind(goal)
                .fetch_optional(&self.pool)
                .await;
        match cwd {
            Ok(Some(cwd)) => {
                let body = format!(
                    "Group {n} of queued goal {goal} didn't start: {}. Start it from the goal page.",
                    reason(e)
                );
                self.post(
                    &cwd,
                    Settles::Work(goal.to_owned()),
                    true,
                    &format!("A queued goal's group {n} didn't start"),
                    body,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => eprintln!("anvil: reading goal {goal} failed: {e}"),
        }
    }

    async fn post_skip(&self, cwd: &str, i: i64, agent: &Agent, why: &str) {
        let model = match agent.model.trim() {
            "" => "its default model".to_owned(),
            m => m.to_owned(),
        };
        let name = kind_of(agent).as_str();
        self.post(
            cwd,
            Settles::Agent(i),
            false,
            &format!("Agent {} skipped", i + 1),
            format!(
                "Agent {} ({name}, {model}) was skipped: {why}. The next agent took its queued issue; it gets the \
                 next turn.",
                i + 1
            ),
        )
        .await;
    }

    /// A notice from Anvil in the repository's inbox.
    async fn post(&self, cwd: &str, settles: Settles, asks: bool, subject: &str, body: String) {
        let sent = self
            .inbox
            .notice(cwd, settles, asks, subject, body, vec![])
            .await;
        if let Err(e) = sent {
            eprintln!("anvil: posting \"{subject}\" to the inbox failed: {e:?}");
        }
    }

    /// The item runs. The agent it runs on is kept with it: the next passes read there what is busy.
    async fn mark_running(
        &self,
        issue_id: &str,
        goal_id: &str,
        on: RunsOn<'_>,
    ) -> Result<(), AppError> {
        let (agent, next, (kind, model)) = match on {
            RunsOn::Pool { agent, next } => (Some(agent), Some(next), ("", "")),
            RunsOn::Named((kind, model)) => (None, None, (kind.as_str(), model.as_str())),
        };
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(
            "UPDATE work_queue SET state = ?, goal_id = ?, agent = ?, position = 0, agent_kind = ?, agent_model = ? \
             WHERE issue_id = ?",
        )
        .bind(Stage::Running.as_str())
        .bind(goal_id)
        .bind(agent)
        .bind(kind)
        .bind(model)
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
        if let Some(next) = next {
            sqlx::query("INSERT INTO work_turn (id, next) VALUES (1, ?) ON CONFLICT (id) DO UPDATE SET next = excluded.next")
                .bind(next)
                .execute(&mut *tx)
                .await?;
        }
        let change = Change {
            subject: Subject::Issue,
            id: issue_id,
            action: "work_started",
            from: serde_json::Value::Null,
            to: json!({ "goal": goal_id, "agent": agent.map(|a| a + 1) }),
        };
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await
    }

    /// A queued issue closed meanwhile (its linked PR merged, or closed by hand) leaves the queue. A running one ends
    /// through `settle`, so its session isn't hidden.
    async fn drop_closed(&self) -> Result<(), AppError> {
        let queued: Vec<String> = sqlx::query_scalar(
            "SELECT issue_id FROM work_queue WHERE state = ? AND issue_id IS NOT NULL AND goal_id = ''",
        )
        .bind(Stage::Queued.as_str())
        .fetch_all(&self.pool)
        .await?;
        for id in queued {
            // An issue that can't be read stays queued: the next run reads it again.
            let Ok(got) = self.issues.get(&id).await else {
                continue;
            };
            let state = got.issue.as_option().map(|i| i.state.as_str());
            if state.and_then(IssueState::parse) == Some(IssueState::Closed) {
                self.finish_item(&Owner::Issue(id), "closed").await?;
            }
        }
        Ok(())
    }

    /// The item leaves the queue: its goal is done (or stopped), or it couldn't start.
    async fn finish_item(&self, item: &Owner, why: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query(&format!("UPDATE work_queue SET state = ? WHERE {ITEM}"))
            .bind(Stage::Done.as_str())
            .bind(item.issue())
            .bind(item.lane())
            .execute(&mut *tx)
            .await?;
        let (subject, id) = subject_of(item);
        let change = Change {
            subject,
            id: &id,
            action: "work_done",
            from: serde_json::Value::Null,
            to: json!({ "why": why }),
        };
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await
    }
}

/// What the runner last learned about an agent.
pub struct Probe {
    at: Instant,
    /// `None` while the probe is on its way.
    can: Option<Result<(), String>>,
}

enum Ready {
    Yes,
    No(String),
    Pending,
}

/// How long an agent's probe holds; one that can't run is looked at again after it.
const RECHECK: Duration = Duration::from_secs(60);

/// A pi provider's host and port, from the models.json Anvil's pi sessions read; `None` for a built-in one.
fn model_host(terminals: &Terminals, provider: &str) -> Option<(String, u16)> {
    let file = terminals.cli().dir(Kind::Pi).join("models.json");
    let models: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let url = url::Url::parse(models["providers"][provider]["baseUrl"].as_str()?).ok()?;
    Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
}

/// What an agent needs to run: its program, and its model's host when it names one.
type Needs = (String, Option<(String, u16)>);

/// What `agent` needs, or why its command can't be read.
async fn needs(terminals: &Terminals, agent: &Agent) -> Result<Result<Needs, String>, AppError> {
    let kind = kind_of(agent);
    let command = terminals.command(kind).await?;
    let host = match agent.model.trim().split_once('/') {
        Some((provider, _)) if kind == Kind::Pi => model_host(terminals, provider),
        _ => None,
    };
    Ok(
        anvil_core::local::terminal::argv(kind, &command, "", "", "x", "")
            .map(|argv| (argv.first().cloned().unwrap_or_default(), host)),
    )
}

/// `agent`'s CLI, once it is seen able to run; refused with why it can't, naming it `whose`.
pub(crate) async fn ready_agent(
    terminals: &Terminals,
    agent: &Agent,
    whose: &str,
) -> Result<Kind, AppError> {
    let can = match needs(terminals, agent).await? {
        Ok((program, host)) => can_run(&program, host).await,
        Err(why) => Err(why),
    };
    can.map_err(|why| AppError::Precondition(format!("{whose} can't run: {why}.")))?;
    Ok(kind_of(agent))
}

/// Whether an agent's CLI can run: its program is found, and a pi model's host (when there is one) accepts a
/// connection within `HOST_WAIT`.
async fn can_run(program: &str, host: Option<(String, u16)>) -> Result<(), String> {
    if !found(program) {
        return Err(format!("its CLI `{program}` isn't found"));
    }
    if let Some((host, port)) = host {
        let connect = tokio::net::TcpStream::connect((host.as_str(), port));
        if !matches!(tokio::time::timeout(HOST_WAIT, connect).await, Ok(Ok(_))) {
            return Err(format!("its model's host {host}:{port} doesn't answer"));
        }
    }
    Ok(())
}

/// An error as the reader reads it.
pub(super) fn reason(e: &AppError) -> String {
    match e {
        AppError::Invalid(s) | AppError::Precondition(s) | AppError::Host(s, _) => s.clone(),
        AppError::Db(e) => e.to_string(),
    }
}

enum Settled {
    Runs,
    Done,
}

/// How long a pi model's host gets to accept a connection.
const HOST_WAIT: Duration = Duration::from_secs(3);

fn kind_of(agent: &Agent) -> Kind {
    match agent.kind.as_known() {
        Some(AgentKind::AGENT_KIND_PI) => Kind::Pi,
        _ => Kind::Claude,
    }
}

/// Whether a program runs: a path to a file, or a name on PATH.
fn found(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}
