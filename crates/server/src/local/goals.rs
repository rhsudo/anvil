//! Goals (goals/group-sessions): a saved issue set up as a goal in a setup session. The agent proposes an interview
//! (optional), the facts and the plan through Anvil's MCP tools; each waits on the shared proposal board for the
//! reader, and every proposal and decision is kept as a stage. Close stores the approved plan's groups and steps.

pub mod dashboard;
mod describe;
mod group;
mod review;
mod timings;
mod work;

pub(crate) use group::add_worktree;
pub use group::finish::finish_group;
pub(crate) use work::OPEN_PR_LIMIT;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::actors::AppError;
use crate::forge::{Forge, Forges, forge_for};
use crate::local::issues::Issues;
use crate::local::ledger::{self, Actor, Change, Ledger, Subject};
use crate::local::proposals::{Answer, Board, ProposalKind};
use crate::local::terminals::{Purpose, StartSession, Terminals};
use crate::local::terminals::{StallCandidate, StallState};
use crate::otp::{CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1::{
    Decision, GetGoalResponse, GetIssueResponse, GetLaneGoalResponse, Goal, GoalCorrection,
    GoalDeviation, GoalGroup, GoalHistoryLine, GoalStage, GoalStep, LaneIssueMark, Proposal,
};
use crate::review::queue::Clock;
use crate::{casts, requests};
use anvil_core::local::goal::{LaneMark, Owner, Progress};
use anvil_core::local::issue::State as IssueState;
use anvil_core::local::plan::{self, Plan};
use anvil_core::local::terminal::{Kind, TypeOutcome, uuid_v4};
use review::ReviewFailure;
use serde_json::{Value, json};
use sqlx::SqlitePool;

/// Interview questions a setup may ask without a reason (each later one names why the code can't answer it).
const INTERVIEW_LIMIT: usize = 3;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Setup-cancel cleanup: an issue the setup moved to in progress is open again (unless it has moved on, as a closed
/// issue has). The caller holds the transaction.
async fn reopen_setup_issue(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    goal: &str,
    issue_id: &str,
) -> Result<(), AppError> {
    let started: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM events WHERE subject = 'issue' AND subject_id = ? AND action = 'state' \
         AND json_extract(to_json, '$.state') = 'in_progress' AND json_extract(to_json, '$.goal') = ?)",
    )
    .bind(issue_id)
    .bind(goal)
    .fetch_one(&mut **tx)
    .await?;
    if started
        && sqlx::query(
            "UPDATE issues SET state = 'open', updated_ms = ? WHERE id = ? AND state = 'in_progress'",
        )
        .bind(now_ms())
        .bind(issue_id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
            > 0
    {
        ledger::record(
            tx,
            &Actor::Reader,
            issue_state(issue_id, "in_progress", "open", goal),
        )
        .await?;
    }
    Ok(())
}

/// Why a closed issue ended its goal: "Its issue was closed", plus its close reason or evidence when it has one.
fn closed_issue_reason(got: &GetIssueResponse) -> String {
    let detail = got
        .events
        .iter()
        .rev()
        .filter(|e| e.action == "state")
        .filter_map(|e| serde_json::from_str::<Value>(&e.to_json).ok())
        .find(|to| to["state"].as_str() == Some("closed"))
        .and_then(|to| {
            to["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    to["evidence"]["text"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .map(str::to_owned)
        });
    match detail {
        Some(d) => format!("Its issue was closed: {d}"),
        None => "Its issue was closed".into(),
    }
}

/// An issue's state change made with its goal: the event, naming the goal.
fn issue_state<'a>(issue: &'a str, from: &str, to: &str, goal: &str) -> Change<'a> {
    Change {
        subject: Subject::Issue,
        id: issue,
        action: "state",
        from: json!({ "state": from }),
        to: json!({ "state": to, "goal": goal }),
    }
}

fn new_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random source");
    uuid_v4(bytes)
}

/// `Fix the slow Changes tab!` → `fix-the-slow-changes-tab`, at most 40 characters.
pub fn slugify(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "goal".into()
    } else {
        out.into()
    }
}

fn word(decision: Decision) -> Option<&'static str> {
    match decision {
        Decision::DECISION_APPROVE => Some("approved"),
        Decision::DECISION_APPROVE_WITH_FEEDBACK => Some("approved_with_feedback"),
        Decision::DECISION_DENY => Some("denied"),
        _ => None,
    }
}

/// Why a lane's goal is not continued nor set up ahead in the queue: its next goal starts from the lane page.
const LANE_NEXT: &str =
    "A lane's goal is set up from its lane page (Set up goal), not continued or set up ahead here.";

/// A goal's row as Set up, Continue and One-shot make it.
struct NewGoal<'a> {
    owner: &'a Owner,
    continues: Option<&'a str>,
    slug: &'a str,
    title: &'a str,
    cwd: &'a str,
    kind: &'a str,
    /// The agent's model its sessions start with; empty for the CLI's default.
    model: &'a str,
    /// `Setup`; `Ready` for a one-shot, which has no setup.
    progress: Progress,
}

/// The model the goal's sessions start with when they run `kind`, the goal's own CLI; empty for another CLI, which
/// runs its default.
pub(crate) async fn goal_model(
    pool: &sqlx::SqlitePool,
    goal: &str,
    kind: Kind,
) -> Result<String, sqlx::Error> {
    Ok(
        sqlx::query_scalar("SELECT model FROM goals WHERE id = ? AND kind = ?")
            .bind(goal)
            .bind(kind.as_str())
            .fetch_optional(pool)
            .await?
            .unwrap_or_default(),
    )
}

/// Inserts the goal, with its `created` event; an open issue moves to in progress with it. Its id, and whether the
/// issue moved.
/// A one-shot's single group and its groups stage, in the transaction whose goal "created" event (`oneShot`, one
/// group) records them.
async fn insert_one_group(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    id: &str,
    title: &str,
    plan: &Plan,
) -> Result<(), AppError> {
    let summary = plan.groups.first().map_or("", |g| g.summary.as_str());
    sqlx::query("INSERT INTO goal_groups (goal_id, n, title, summary) VALUES (?, 1, ?, ?)")
        .bind(id)
        .bind(title)
        .bind(summary)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES (?, 'groups', 1, ?, ?, ?)",
    )
    .bind(id)
    .bind(format!("# Groups\n\n1. {title} (one-shot)\n"))
    .bind(serde_json::to_string(plan).expect("serializes"))
    .bind(now_ms())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn insert_goal(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    g: NewGoal<'_>,
) -> Result<(String, bool), AppError> {
    let id = new_id();
    let now = now_ms();
    sqlx::query(
        "INSERT INTO goals (id, issue_id, lane_id, continues_id, slug, title, cwd, kind, model, progress, \
         created_ms, updated_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(g.owner.issue())
    .bind(g.owner.lane())
    .bind(g.continues)
    .bind(g.slug)
    .bind(g.title)
    .bind(g.cwd)
    .bind(g.kind)
    .bind(g.model.trim())
    .bind(g.progress.as_str())
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let mut to = json!({ "title": g.title, "slug": g.slug, "issue": g.owner.issue(), "continues": g.continues,
                         "kind": g.kind });
    if let Some(lane) = g.owner.lane() {
        to["lane"] = json!(lane);
    }
    if g.progress == Progress::Ready {
        to["oneShot"] = json!(true);
        to["groups"] = json!(1);
    }
    let created = Change {
        subject: Subject::Goal,
        id: &id,
        action: "created",
        from: Value::Null,
        to,
    };
    ledger::record(tx, &Actor::Reader, created).await?;
    // A lane's goal moves no issue: its groups close theirs.
    let Owner::Issue(issue_id) = g.owner else {
        return Ok((id, false));
    };
    let started = sqlx::query(
        "UPDATE issues SET state = 'in_progress', updated_ms = ? WHERE id = ? AND state = 'open'",
    )
    .bind(now)
    .bind(issue_id)
    .execute(&mut **tx)
    .await?
    .rows_affected()
        > 0;
    if started {
        ledger::record(
            tx,
            &Actor::Reader,
            issue_state(issue_id, "open", "in_progress", &id),
        )
        .await?;
    }
    Ok((id, started))
}

/// The goal's first session never started (or couldn't be linked): the goal is kept as `setup_failed` (out of every
/// list and check), and an issue it had moved to in progress is open again.
pub(crate) async fn setup_failed(
    pool: &SqlitePool,
    ledger: &Ledger,
    id: &str,
    owner: &Owner,
    started: bool,
    why: &str,
) -> Result<(), AppError> {
    let mut tx = crate::begin(pool).await?;
    let from: String = sqlx::query_scalar("SELECT progress FROM goals WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("UPDATE goals SET progress = 'setup_failed', updated_ms = ? WHERE id = ?")
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let change = Change {
        subject: Subject::Goal,
        id,
        action: "progress",
        from: json!({ "progress": from }),
        to: json!({ "progress": "setup_failed", "why": why }),
    };
    ledger::record(&mut tx, &Actor::Reader, change).await?;
    if let (true, Owner::Issue(issue_id)) = (started, owner) {
        sqlx::query("UPDATE issues SET state = 'open', updated_ms = ? WHERE id = ? AND state = 'in_progress'")
            .bind(now_ms())
            .bind(issue_id)
            .execute(&mut *tx)
            .await?;
        ledger::record(
            &mut tx,
            &Actor::Reader,
            issue_state(issue_id, "in_progress", "open", id),
        )
        .await?;
    }
    ledger.commit(tx).await
}

/// An approved one-shot draft: its step lines become its group's steps, unless the group has steps already.
/// An approved `correct_verify`: the step's verify becomes the corrected command, while the step is still open.
async fn approve_verify(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    goal: &str,
    proposal: &Value,
    by: &Actor,
) -> Result<(), AppError> {
    let (step, verify) = (
        proposal["step"].as_str().unwrap_or_default(),
        proposal["verify"].as_str().unwrap_or_default(),
    );
    sqlx::query(
        "UPDATE goal_steps SET verify = ? WHERE goal_id = ? AND id = ? AND done_ms IS NULL AND replaced_ms IS NULL",
    )
    .bind(verify)
    .bind(goal)
    .bind(step)
    .execute(&mut **tx)
    .await?;
    let change = Change {
        subject: Subject::Goal,
        id: goal,
        action: "verify",
        from: json!({ "step": step, "verify": proposal["old"] }),
        to: json!({ "step": step, "verify": verify, "reason": proposal["reason"] }),
    };
    ledger::record(tx, by, change).await
}

async fn approve_steps(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    goal: &str,
    draft: &Value,
    conditions: &[String],
) -> Result<(), AppError> {
    let Ok(steps) = serde_json::from_value::<Vec<plan::Step>>(draft["steps"].clone()) else {
        return Ok(());
    };
    let n = draft["group"].as_i64().unwrap_or_default();
    if steps.is_empty() {
        return Ok(());
    }
    // The plan session's steps replace the group's (the outline the goal's setup wrote, or a restarted group's earlier
    // plan): they are planned against the code as it is, a correction's steps included. The replaced ones are kept.
    let outline: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM goal_steps WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL ORDER BY rowid",
    )
    .bind(goal)
    .bind(n)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE goal_steps SET replaced_ms = ? WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL",
    )
    .bind(now_ms())
    .bind(goal)
    .bind(n)
    .execute(&mut **tx)
    .await?;
    let conditioned = plan::condition_steps(n as u32, steps.len() as u32, conditions);
    for (s, condition) in steps
        .iter()
        .map(|s| (s, false))
        .chain(conditioned.iter().map(|s| (s, true)))
    {
        sqlx::query(
            "INSERT INTO goal_steps (goal_id, group_n, id, text, verify, condition) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(goal)
        .bind(n)
        .bind(&s.id)
        .bind(&s.text)
        .bind(&s.verify)
        .bind(i64::from(condition))
        .execute(&mut **tx)
        .await?;
    }
    let ids: Vec<&String> = steps
        .iter()
        .chain(conditioned.iter())
        .map(|s| &s.id)
        .collect();
    let change = Change {
        subject: Subject::Goal,
        id: goal,
        action: "steps",
        from: json!({ "group": n, "steps": outline }),
        to: json!({ "group": n, "steps": ids }),
    };
    ledger::record(tx, &Actor::Reader, change).await
}

/// What a review, group or goal-setup session still owes before it may stop: decided from its purpose and the goal's
/// state, with no timer (invariant 9: an enum, never a string).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owed {
    /// A review session's `record_review` for the group it reviews.
    RecordReview,
    /// A group session's next live open step.
    CompleteStep(String),
    /// A group session whose steps are all done: `finish_group`.
    FinishGroup,
    /// A setup session's next proposal (interview, facts or plan).
    Proposal,
}

impl Owed {
    /// The owed item's own name, as the hook's reason and the goal's history show it.
    pub fn as_str(&self) -> String {
        match self {
            Owed::RecordReview => "record_review".into(),
            Owed::CompleteStep(id) => format!("complete_step {id}"),
            Owed::FinishGroup => "finish_group".into(),
            Owed::Proposal => "proposal".into(),
        }
    }

    /// What the session must do to clear what it owes.
    pub fn clear(&self) -> String {
        match self {
            Owed::RecordReview => {
                "Call record_review with the group's findings and verdicts.".into()
            }
            Owed::CompleteStep(id) => format!("Call complete_step with id {id}."),
            Owed::FinishGroup => "Call finish_group.".into(),
            Owed::Proposal => {
                "Call propose_interview, propose_facts or propose_plan with your next proposal."
                    .into()
            }
        }
    }
}

/// A session's owed item, with the goal and group it concerns (for the nudge history and the give-up card).
#[derive(Clone, Debug)]
pub struct OwedItem {
    pub owed: Owed,
    pub goal: String,
    pub group: i64,
}

/// The Stop hook's answer for a session.
#[derive(Clone, Debug)]
pub enum StopOutcome {
    /// The session may stop: nothing owed, waiting on the reader, or a spent budget already gave up.
    Allow,
    /// Send the session back to work with what it owes and this nudge's number (1 of 2, 2 of 2).
    Nudge { owed: Owed, count: u8 },
    /// Two nudges went by: Anvil posted an inbox card (and failed a review); let the session stop.
    GiveUp { owed: Owed },
}

pub struct GoalsServer {
    pool: SqlitePool,
    /// Resolves a repository to its forges: PRs are opened, read and written there.
    forges: Handle<Forges>,
    /// Every change to a goal (and the issue a setup starts) is recorded here.
    ledger: Ledger,
    board: Board,
    terminals: Terminals,
    issues: Issues,
    /// The goal's PR, for finish_group's Stop: its CI state is read once without blocking.
    pr: Handle<crate::review::pr::PrActor>,
    /// Local checks, for finish_group's Stop: its CI state is read once without blocking.
    local_checks: Handle<crate::local::checks::LocalChecks>,
    /// The review queue: a PR the reader snoozed or muted holds no slot of the work queue's PR limit.
    queue: Handle<crate::review::queue::QueueActor>,
    /// Goals whose group is being started, closed or verified off the loop: one at a time per goal.
    busy: HashSet<String>,
    /// Each running finish_group's or run_tests' Stop, by goal.
    stops: HashMap<String, tokio::sync::watch::Sender<bool>>,
    /// Each session's two-nudge budget for what it currently owes: the owed item and its nudge count.
    nudges: HashMap<String, (Owed, u8)>,
    /// The clock stall detection uses (injected in tests).
    clock: Clock,
    /// Repositories whose container can't run now (Docker down): the inbox heard of it once; a run that reaches the
    /// container clears it.
    no_container: HashSet<String>,
    /// The work queue, as published to the page.
    work: Work,
    /// Anvil's inbox: the runner posts a skipped agent there.
    inbox: crate::local::inbox::Inbox,
    /// Queued goals whose group 1 start is on its way (or failed), so it is sent once.
    starting: HashSet<String>,
    /// What the runner last learned about each agent, by its CLI, command and model (`probe_key`): a pool agent and
    /// an issue's named copy of it share one.
    probes: HashMap<String, work::Probe>,
    /// Agents the reader was told were skipped, until they run again.
    noticed: HashSet<i64>,
    /// Queued issues whose named agent the reader was told was passed over, until they run.
    passed: HashSet<String>,
    /// Sessions of queued goals whose stop the reader was told about.
    told: HashSet<String>,
    /// Why each started repository's head didn't start in the last pass, by its folder.
    holds: HashMap<String, work::Hold>,
    /// Goals being ended off the loop (End goal, or their issue closed): each is ended once, and none takes new work
    /// (a start, a verify, a finish, a close) until its ending is over.
    ending: HashSet<String>,
    /// Sessions whose `continue` retry task is running off the loop, so a stall tick doesn't start another.
    continuing: HashSet<String>,
}

/// The work queue's live list, shared by the handle (to watch it) and the server (to publish it).
type Work = std::sync::Arc<tokio::sync::watch::Sender<crate::proto::anvil::v1::WatchWorkResponse>>;

/// The goals and their setup proposals: a cheap handle to the `goals` server. Its handlers run in its loop, one at a
/// time, so two calls never both pass a check before either writes (two Set ups of one issue, say).
#[derive(Clone)]
pub struct Goals {
    server: Handle<GoalsServer>,
    board: Board,
    ledger: Ledger,
    work: Work,
}

/// The server is restarting (or gone): the call is refused, not lost.
fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The goals are unavailable: {e}"))
}

/// What a repository session works on now, for Close and Cancel.
pub enum Driving {
    Setup,
    Group,
}

/// The goal setup or running group `session` drives, if any (a repository session drives at most one of each; a
/// setup comes first).
pub async fn driving(pool: &SqlitePool, session: &str) -> Result<Option<Driving>, AppError> {
    let setup: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goals WHERE session_id = ? AND progress = 'setup')",
    )
    .bind(session)
    .fetch_one(pool)
    .await?;
    if setup {
        return Ok(Some(Driving::Setup));
    }
    // Its own, or one whose plan session plans it for this session to build.
    let group: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE (session_id = ?1 OR driver = ?1) AND state = 'running')",
    )
    .bind(session)
    .fetch_one(pool)
    .await?;
    Ok(group.then_some(Driving::Group))
}

/// Who sets up a new goal: a setup session started for it, or the repository session that asked for it.
#[derive(Clone, Copy)]
enum Setup<'a> {
    /// `model`: the agent's (Settings › Agents), empty for the CLI's default.
    Start {
        kind: &'a str,
        model: &'a str,
        prompt: &'a str,
    },
    Driver {
        kind: &'a str,
        session: &'a str,
    },
}

impl Setup<'_> {
    fn kind(&self) -> &str {
        match self {
            Setup::Start { kind, .. } | Setup::Driver { kind, .. } => kind,
        }
    }

    fn model(&self) -> &str {
        match self {
            Setup::Start { model, .. } => model,
            Setup::Driver { .. } => "",
        }
    }
}

impl Goals {
    /// The handle; nothing runs until `child_spec` is started under the root, after the board, terminals and issues.
    pub fn new(board: Board, ledger: Ledger) -> Self {
        Self {
            server: Handle::new(),
            board,
            ledger,
            work: Work::new(tokio::sync::watch::channel(Default::default()).0),
        }
    }

    /// The work queue: every repository's, now and on each change.
    pub fn watch_work(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::proto::anvil::v1::WatchWorkResponse> {
        self.work.subscribe()
    }

    /// Queues a saved, open issue in its repository: at the end, or `next`; as a goal, or a `one_shot`.
    pub async fn add_work(
        &self,
        item: &Owner,
        next: bool,
        one_shot: bool,
        reader_merges: bool,
        agent: Option<crate::proto::anvil::v1::Agent>,
        actor: Actor,
    ) -> Result<(), AppError> {
        let msg = goal::AddWork {
            item: item.clone(),
            next,
            one_shot,
            reader_merges,
            agent,
            actor,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// A queued item's PR and what Anvil's records say of merging it: its mark, unanswered findings, approved heads.
    pub async fn merge_target(
        &self,
        issue_id: &str,
    ) -> Result<crate::local::merge::Target, AppError> {
        self.server
            .send(goal::MergeTarget(issue_id.to_owned()))
            .await
            .map_err(down)?
    }

    /// Whether a goal in `cwd` whose group worked on `branch` has an important review finding with no verdict.
    pub async fn unanswered(&self, cwd: &str, branch: &str) -> Result<bool, AppError> {
        self.server
            .send(goal::Unanswered {
                cwd: cwd.to_owned(),
                branch: branch.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// The queue's items the point of contact might merge: a goal with a closed group's PR, not marked by the reader.
    pub async fn merge_candidates(&self) -> Result<Vec<String>, AppError> {
        self.server
            .send(goal::MergeCandidates)
            .await
            .map_err(down)?
    }

    /// "Since you left": the queue items that started or ended since `since_ms`, and the decisions sessions made in the
    /// reader's place, from the ledger.
    pub async fn since_report(
        &self,
        since_ms: i64,
    ) -> Result<crate::proto::anvil::v1::GetSinceReportResponse, AppError> {
        self.server
            .send(goal::SinceReport(since_ms))
            .await
            .map_err(down)?
    }

    /// `timings` for each goal of `issue_id`, oldest first: its stats and spans, its setup stages, proposals, each
    /// group's stages and counts, and its sessions.
    pub async fn timings(&self, issue_id: &str) -> Result<Vec<Value>, AppError> {
        self.server
            .send(goal::Timings(issue_id.to_owned()))
            .await
            .map_err(down)?
    }

    /// The Overview dashboard's goal rows; its events since `since_ms`.
    pub async fn dashboard(&self, since_ms: i64) -> Result<dashboard::Dashboard, AppError> {
        self.server
            .send(goal::Dashboard(since_ms))
            .await
            .map_err(down)?
    }

    /// Every goal event since `since_ms`, newest first: what the Overview's briefing reports.
    pub async fn events_since(&self, since_ms: i64) -> Result<Vec<dashboard::Event>, AppError> {
        self.server
            .send(goal::EventsSince(since_ms))
            .await
            .map_err(down)?
    }

    /// The point of contact merged a goal's PR: recorded as its decision, with its reason.
    pub async fn contact_merged(
        &self,
        goal: &str,
        session: &str,
        number: u64,
        head: &str,
        reason: &str,
        waived_approval: bool,
    ) -> Result<(), AppError> {
        let msg = goal::ContactMerged {
            goal: goal.to_owned(),
            session: session.to_owned(),
            number,
            head: head.to_owned(),
            reason: reason.to_owned(),
            waived_approval,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Marks a queued or running issue "I merge this one", or clears the mark.
    pub async fn set_work_merge(
        &self,
        issue_id: &str,
        reader_merges: bool,
        actor: Actor,
    ) -> Result<(), AppError> {
        let msg = goal::SetWorkMerge {
            issue_id: issue_id.to_owned(),
            reader_merges,
            actor,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Names a queued issue's agent (one in the pool now), or clears it with `None`.
    pub async fn set_work_agent(
        &self,
        issue_id: &str,
        agent: Option<crate::proto::anvil::v1::Agent>,
    ) -> Result<(), AppError> {
        let msg = goal::SetWorkAgent {
            issue_id: issue_id.to_owned(),
            agent,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Starts or stops a repository's queue (`cwd` as the list names it), or stops it after its running item.
    pub async fn set_work_control(
        &self,
        cwd: &str,
        control: crate::proto::anvil::v1::WorkControl,
    ) -> Result<(), AppError> {
        let msg = goal::SetWorkControl {
            cwd: cwd.to_owned(),
            control,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Moves a queued issue to index `to` among its repository's queued issues.
    pub async fn move_work(&self, item: &Owner, to: usize, actor: Actor) -> Result<(), AppError> {
        let msg = goal::MoveWork {
            item: item.clone(),
            to,
            actor,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Orchestration on or off for the repository at `cwd`: on, the orchestrating session's id.
    pub async fn set_orchestration(&self, cwd: &str, on: bool) -> Result<String, AppError> {
        let msg = goal::SetOrchestration {
            cwd: cwd.to_owned(),
            on,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The orchestrator `session` queues an issue of its repository; the reply says it was queued.
    pub async fn orchestrator_add(
        &self,
        session: &str,
        issue_id: &str,
        one_shot: bool,
    ) -> Result<String, AppError> {
        let msg = goal::OrchestratorAdd {
            session: session.to_owned(),
            issue_id: issue_id.to_owned(),
            one_shot,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Starts a New issue session for the goal's repository; its saved issue joins the head of that queue.
    pub async fn follow_up(&self, goal_id: &str) -> Result<String, AppError> {
        let msg = goal::FollowUp {
            goal_id: goal_id.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Records the issues the goal `session` drives covers besides its own: they close with it on merge.
    pub async fn cover(&self, session: &str, issues: Vec<String>) -> Result<usize, AppError> {
        let msg = goal::Cover {
            session: session.to_owned(),
            issues,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Takes a queued issue out of the queue.
    pub async fn remove_work(&self, item: &Owner, actor: Actor) -> Result<(), AppError> {
        let msg = goal::RemoveWork {
            item: item.clone(),
            actor,
        };
        self.server.send(msg).await.map_err(down)?
    }

    #[allow(clippy::too_many_arguments)]
    pub fn child_spec(
        &self,
        pool: SqlitePool,
        terminals: Terminals,
        issues: Issues,
        inbox: crate::local::inbox::Inbox,
        forges: Handle<Forges>,
        pr: Handle<crate::review::pr::PrActor>,
        local_checks: Handle<crate::local::checks::LocalChecks>,
        queue: Handle<crate::review::queue::QueueActor>,
        clock: Clock,
    ) -> ChildSpec {
        ChildSpec::worker(
            "goals",
            &self.server,
            (
                pool,
                forges,
                self.ledger.clone(),
                self.board.clone(),
                terminals,
                issues,
                self.work.clone(),
                inbox,
                pr,
                local_checks,
                queue,
                clock,
            ),
        )
    }

    /// Puts up a proposal on the shared board and waits for the reader.
    pub async fn put(&self, proposal: Proposal) -> Answer {
        self.board.put(proposal).await
    }

    /// Set up goal on a saved issue: a setup session with the issue as its prompt.
    pub async fn start_setup(
        &self,
        issue_id: &str,
        kind: &str,
        model: &str,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::StartSetup {
                issue_id: issue_id.to_owned(),
                kind: kind.to_owned(),
                model: model.to_owned(),
                driver: None,
            })
            .await
            .map_err(down)?
    }

    /// Set up goal on lane `lane`: a setup session with the lane, its goal statement and its issues as its prompt.
    pub async fn start_lane_setup(
        &self,
        lane: i64,
        kind: &str,
        model: &str,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::StartLaneSetup {
                lane,
                kind: kind.to_owned(),
                model: model.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// The lane page's goal: the lane's newest goal not cancelled or failed in setup, as the goal page has it (merged
    /// groups done first), and each lane issue's mark.
    pub async fn lane_goal(&self, lane: i64) -> Result<GetLaneGoalResponse, AppError> {
        let (id, marks) = self
            .server
            .send(goal::LaneGoal(lane))
            .await
            .map_err(down)??;
        // From the handle: `get` calls this server twice.
        let goal = match id {
            Some(id) => Some(self.get(&id).await?),
            None => None,
        };
        Ok(GetLaneGoalResponse {
            goal: goal.into(),
            marks,
            ..Default::default()
        })
    }

    /// goal_create: a goal on a saved issue, set up by the repository session `session` (running `kind`) itself.
    pub async fn create_goal(
        &self,
        issue_id: &str,
        kind: &str,
        session: &str,
    ) -> Result<Goal, AppError> {
        self.server
            .send(goal::StartSetup {
                issue_id: issue_id.to_owned(),
                kind: kind.to_owned(),
                model: String::new(),
                driver: Some(session.to_owned()),
            })
            .await
            .map_err(down)?
            .map(|(goal, _)| goal)
    }

    /// One-shot on a saved issue: a ready goal of one group, whose session proposes its plan first (propose_steps); `open_pr` pushes the
    /// branch and opens its PR first.
    pub async fn one_shot(
        &self,
        issue_id: &str,
        kind: &str,
        open_pr: bool,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::OneShot {
                issue_id: issue_id.to_owned(),
                kind: kind.to_owned(),
                open_pr,
            })
            .await
            .map_err(down)?
    }

    /// `propose_interview`: records the questions; [`Goals::put`] waits for the reader.
    pub async fn propose_interview(
        &self,
        session: &str,
        questions: &Value,
    ) -> Result<Proposal, AppError> {
        self.server
            .send(goal::ProposeInterview {
                session: session.to_owned(),
                questions: questions.clone(),
            })
            .await
            .map_err(down)?
    }

    /// `propose_facts`: records the facts; [`Goals::put`] waits for the reader.
    pub async fn propose_facts(&self, session: &str, facts: &Value) -> Result<Proposal, AppError> {
        self.server
            .send(goal::ProposeFacts {
                session: session.to_owned(),
                facts: facts.clone(),
            })
            .await
            .map_err(down)?
    }

    /// `propose_plan`: a plan with issues is refused with all of them and never reaches the reader.
    /// A group session's plan-mode plan (the draft gate, goals/workflow-in-app): the proposal to put up for the
    /// reader, or `None` when `session` runs no group (no gate there).
    pub async fn propose_draft(
        &self,
        session: &str,
        markdown: &str,
    ) -> Result<Option<Proposal>, AppError> {
        self.server
            .send(goal::ProposeDraft {
                session: session.to_owned(),
                markdown: markdown.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// `correct_verify`: a corrected verify command for the running group's next step, put up for a decision.
    pub async fn propose_verify(
        &self,
        session: &str,
        step: &str,
        verify: &str,
        reason: &str,
    ) -> Result<Proposal, AppError> {
        self.server
            .send(goal::ProposeVerify {
                session: session.to_owned(),
                step: step.to_owned(),
                verify: verify.to_owned(),
                reason: reason.to_owned(),
            })
            .await
            .map_err(down)?
    }

    pub async fn propose_plan(&self, session: &str, markdown: &str) -> Result<Proposal, AppError> {
        self.server
            .send(goal::ProposePlan {
                session: session.to_owned(),
                markdown: markdown.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// The reader's decision on a setup session's waiting proposal (or the point of contact's, in their place: `by`):
    /// recorded with its stage, and sent to the agent.
    pub async fn decide(
        &self,
        session: &str,
        decision: Decision,
        feedback: &str,
        result: &str,
        conditions: &[String],
        by: Actor,
    ) -> Result<(), AppError> {
        self.server
            .send(goal::Decide {
                session: session.to_owned(),
                decision,
                feedback: feedback.to_owned(),
                result: result.to_owned(),
                conditions: conditions.to_vec(),
                by,
            })
            .await
            .map_err(down)?
    }

    /// The decision already stored on proposal `p` (a call open across a restart, made again): `None` while it waits.
    pub async fn stored_answer(&self, p: &Proposal) -> Result<Option<Answer>, AppError> {
        self.server
            .send(goal::StoredAnswer(p.goal_id.clone(), p.kind.clone(), p.n))
            .await
            .map_err(down)?
    }

    /// Close on a setup session: the approved plan's groups and steps are stored and the goal is ready.
    pub async fn close_setup(&self, session: &str) -> Result<(), AppError> {
        self.server
            .send(goal::CloseSetup {
                session: session.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Cancel on a setup session: the goal stays, "setup cancelled".
    pub async fn cancel_setup(&self, session: &str) -> Result<(), AppError> {
        self.server
            .send(goal::CancelSetup {
                session: session.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// End goal here: between groups only. The groups not done are carried forward.
    pub async fn end(
        &self,
        id: &str,
        reason: &str,
        session: Option<&str>,
    ) -> Result<Goal, AppError> {
        // A group merged since the page last looked is done, not carried (its subtask moves to Done, not Canceled).
        let check = goal::CheckMerged { id: id.to_owned() };
        if let Err(e) = self.server.send(check).await.map_err(down)? {
            eprintln!("anvil: checking goal {id}'s PRs failed: {e:?}");
        }
        self.server
            .send(goal::End {
                id: id.to_owned(),
                reason: reason.to_owned(),
                session: session.map(str::to_owned),
            })
            .await
            .map_err(down)?
    }

    /// Continue as new goal, from an ended or done one.
    pub async fn continue_from(&self, id: &str, kind: &str) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::ContinueFrom {
                id: id.to_owned(),
                kind: kind.to_owned(),
                driver: None,
            })
            .await
            .map_err(down)?
    }

    /// Continue as new goal, set up by the repository session `session` itself: the new goal and what its setup
    /// starts from (the old goal's groups, deviations, corrections and facts).
    pub async fn continue_here(
        &self,
        id: &str,
        kind: &str,
        session: &str,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::ContinueFrom {
                id: id.to_owned(),
                kind: kind.to_owned(),
                driver: Some(session.to_owned()),
            })
            .await
            .map_err(down)?
    }

    /// Adds a correction to the goal's facts.
    pub async fn add_correction(
        &self,
        id: &str,
        text: &str,
        replaces: &str,
    ) -> Result<(), AppError> {
        self.server
            .send(goal::AddCorrection {
                id: id.to_owned(),
                text: text.to_owned(),
                replaces: replaces.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// Start group: the next group's worktree and session; refused with the group's locked reason.
    pub async fn start_group(&self, goal_id: &str, n: i64, kind: &str) -> Result<String, AppError> {
        let msg = goal::StartGroup {
            goal_id: goal_id.to_owned(),
            n,
            kind: kind.to_owned(),
            driver: None,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// group_start: the group's worktree, branch and records, worked on by the repository session `session` (running
    /// `kind`): no new session. Returns its group_status (the worktree to work in, the steps).
    pub async fn start_group_here(
        &self,
        goal_id: &str,
        n: i64,
        kind: &str,
        session: &str,
    ) -> Result<Value, AppError> {
        let msg = goal::StartGroup {
            goal_id: goal_id.to_owned(),
            n,
            kind: kind.to_owned(),
            driver: Some(session.to_owned()),
        };
        // The group's plan session holds it until its plan is approved: the status is the group's, read through it.
        let plan = self.server.send(msg).await.map_err(down)??;
        self.group_status(&plan).await
    }

    /// finish_group's review: a review session for group `n` at `head` (.ai/review-session.md). Its id.
    pub async fn start_review(
        &self,
        goal: &str,
        n: i64,
        worktree: &str,
        base: &str,
        head: &str,
    ) -> Result<String, AppError> {
        let msg = goal::StartReview {
            goal: goal.to_owned(),
            n,
            worktree: worktree.to_owned(),
            base: base.to_owned(),
            head: head.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `record_review`, from the review session.
    pub async fn record_review(
        &self,
        session: &str,
        output: Value,
        facts: Value,
    ) -> Result<(), AppError> {
        let msg = goal::RecordReview {
            session: session.to_owned(),
            output,
            facts,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// A review session's findings once recorded, `None` while it runs.
    pub async fn review_result(&self, session: &str) -> Result<Option<String>, AppError> {
        let msg = goal::ReviewResult {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader's Stop on a review session (its console tab): ends it and its goal's finish_group wait together,
    /// and tells the group session when no wait is active.
    pub async fn stop_review(&self, session: &str) -> Result<(), AppError> {
        let msg = goal::StopReview {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The goal's PR description session (its last group closed): its id.
    pub async fn start_describe(&self, goal: &str) -> Result<String, AppError> {
        let msg = goal::StartDescribe {
            goal: goal.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `write_pr_description`, from the describe session.
    pub async fn write_description(
        &self,
        session: &str,
        title: &str,
        body: &str,
    ) -> Result<(), AppError> {
        let msg = goal::WriteDescription {
            session: session.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// A describe session the reader cancelled or closed.
    pub async fn describe_ended(&self, session: &str) -> Result<(), AppError> {
        let msg = goal::DescribeEnded {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// group_adopt: a group done outside the recorded flow, with its merged PR.
    pub async fn adopt_group(
        &self,
        session: &str,
        goal_id: &str,
        n: i64,
        pr_url: &str,
    ) -> Result<(), AppError> {
        let msg = goal::AdoptGroup {
            session: session.to_owned(),
            goal_id: goal_id.to_owned(),
            n,
            pr_url: pr_url.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The Stop hook's decision for `session`: what it owes (if anything) and whether this is a nudge.
    pub async fn stop_decision(&self, session: &str) -> Result<StopOutcome, AppError> {
        let msg = goal::StopDecision {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `group_status`, as JSON for the agent.
    pub async fn group_status(&self, session: &str) -> Result<Value, AppError> {
        let msg = goal::GroupStatus {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `complete_step`: runs the next step's verify; passed, and its output.
    pub async fn complete_step(
        &self,
        session: &str,
        id: &str,
        evidence: &str,
        ask: &str,
    ) -> Result<(bool, String), AppError> {
        let msg = goal::CompleteStep {
            session: session.to_owned(),
            id: id.to_owned(),
            evidence: evidence.to_owned(),
            ask: ask.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `run_tests`: runs `command` in the worktree's container until it ends or the reader stops it; passed, and its
    /// output.
    pub async fn run_tests(
        &self,
        session: &str,
        command: &str,
    ) -> Result<(bool, String), AppError> {
        let msg = goal::RunTests {
            session: session.to_owned(),
            command: command.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// A correction's steps, added to group `n` after its own: `finish_group` refuses until they pass. The new ids.
    pub async fn add_steps(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        issue: &str,
        steps: Vec<(String, Option<String>)>,
    ) -> Result<Vec<String>, AppError> {
        let msg = goal::AddSteps {
            session: session.to_owned(),
            goal: goal.to_owned(),
            n,
            issue: issue.to_owned(),
            steps,
        };
        self.server.send(msg).await.map_err(down)?
    }

    pub async fn record_deviation(
        &self,
        session: &str,
        text: &str,
        condition: Option<&str>,
    ) -> Result<(), AppError> {
        let msg = goal::RecordDeviation {
            session: session.to_owned(),
            text: text.to_owned(),
            condition: condition.map(str::to_owned),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Accepts a correction of `goal` (the reader's, or the point of contact's in their place: `by`): its text
    /// replaces the fact its `replaces` names, for the review sessions.
    pub async fn accept_correction(
        &self,
        goal: &str,
        issue: &str,
        by: Actor,
    ) -> Result<(), AppError> {
        let msg = goal::AcceptCorrection {
            goal: goal.to_owned(),
            issue: issue.to_owned(),
            by,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader ticks the next step: a manual one, or one whose verify can't pass, with a reason.
    pub async fn tick_step(
        &self,
        goal_id: &str,
        step_id: &str,
        reason: &str,
    ) -> Result<Option<String>, AppError> {
        let msg = goal::TickStep {
            goal_id: goal_id.to_owned(),
            step_id: step_id.to_owned(),
            reason: reason.to_owned(),
            contact: None,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The point of contact that answers everything ticks the next verify step in the reader's place, once it ran
    /// `command` (the corrected verify) itself: its decision, with the command and its reason.
    pub async fn contact_tick(
        &self,
        goal_id: &str,
        step_id: &str,
        session: &str,
        command: &str,
        reason: &str,
    ) -> Result<Option<String>, AppError> {
        let msg = goal::TickStep {
            goal_id: goal_id.to_owned(),
            step_id: step_id.to_owned(),
            reason: reason.to_owned(),
            contact: Some((session.to_owned(), command.to_owned())),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Group done: a closed group counts as done without a merge.
    pub async fn group_done(&self, goal_id: &str, n: i64) -> Result<(), AppError> {
        let msg = goal::GroupDone {
            goal_id: goal_id.to_owned(),
            n,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Close on a group session: every step passed, a clean tree and the reader's own commits; the worktree stays.
    /// Closes `session`'s group (every close path: finish_group's, group_close, the reader's Close). Every close keeps
    /// `WIP:` on the goal's PR and posts nothing on it.
    pub async fn close_group(&self, session: &str) -> Result<(), AppError> {
        let msg = goal::CloseGroup {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Cancel on a group session: its work is saved as a patch and the group is not started again.
    pub async fn cancel_group(&self, session: &str) -> Result<(), AppError> {
        let msg = goal::CancelGroup {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The kinds of the goal's proposals waiting for the reader (interview, plan, draft…).
    pub fn waiting(&self, id: &str) -> Vec<String> {
        let board = self.board.watch();
        let got = board.borrow();
        got.proposals
            .iter()
            .filter(|p| p.goal_id == id)
            .map(|p| p.kind.clone())
            .collect()
    }

    /// Every goal, newest first.
    pub async fn list(&self) -> Result<Vec<Goal>, AppError> {
        self.server.send(goal::List).await.map_err(down)?
    }

    /// The goal, its stages, groups, corrections, links and export. A closed group whose PR merged is done first.
    pub async fn get(&self, id: &str) -> Result<GetGoalResponse, AppError> {
        let check = goal::CheckMerged { id: id.to_owned() };
        // Forgejo unreachable leaves the groups as they are: the page still shows.
        if let Err(e) = self.server.send(check).await.map_err(down)? {
            eprintln!("anvil: checking goal {id}'s PRs failed: {e:?}");
        }
        self.server
            .send(goal::Get { id: id.to_owned() })
            .await
            .map_err(down)?
    }
}

impl GoalsServer {
    /// Checks each running goal-owned session's log tail for a stalled model, once every `work::STALL_TICK`: retries
    /// an awaiting model up to 2 times (reopening the session and typing continue), posts an inbox card per retry,
    /// then gives up once with a card (and fails a stalled review at once). Also enforces the overall review deadline
    /// from `review_sessions.started_ms` + Settings › AI's review time limit, including reviews left in the background.
    async fn stall_tick(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        self.review_timeout_tick().await?;
        let candidates = self.terminals.stall_candidates().await?;
        if candidates.is_empty() {
            return Ok(());
        }
        let limit_ms = i64::from(crate::actors::stall_minutes(self.pool()).await?) * 60_000;
        let now = (self.clock)();
        for candidate in candidates {
            if self.continuing.contains(&candidate.id) {
                continue;
            }
            if let Err(e) = self.stall_check(&candidate, now, limit_ms, me).await {
                eprintln!(
                    "anvil: checking session {} for a model stall failed: {e:?}",
                    candidate.id
                );
            }
        }
        Ok(())
    }

    async fn stall_check(
        &mut self,
        candidate: &StallCandidate,
        now: i64,
        limit_ms: i64,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        use anvil_core::local::transcript::LastEntry;
        if candidate.purpose == Purpose::Review {
            let done: Option<bool> = sqlx::query_scalar(
                "SELECT recorded_ms IS NOT NULL OR failed_ms IS NOT NULL OR failure IS NOT NULL \
                 FROM review_sessions WHERE session_id = ?",
            )
            .bind(&candidate.id)
            .fetch_optional(self.pool())
            .await?;
            if done != Some(false) {
                return Ok(());
            }
        }
        let entry = crate::local::session_log::last_entry(
            self.pool(),
            candidate.kind.as_str(),
            &candidate.agent_session,
        );
        let state = &candidate.state;
        match entry {
            // A missing or unparseable log is not a stall.
            None => Ok(()),
            // A running tool call or a finished turn is never a stall; new output ends the episode.
            Some(LastEntry::ToolRunning { .. }) | Some(LastEntry::TurnEnded { .. }) => {
                if state.since_ms.is_some()
                    || state.retries != 0
                    || state.gave_up
                    || state.retry_ms.is_some()
                {
                    self.terminals
                        .set_stall(&candidate.id, StallState::default())
                        .await?;
                }
                Ok(())
            }
            Some(LastEntry::AwaitingModel { at_ms }) => {
                if state.gave_up || now.saturating_sub(at_ms) < limit_ms {
                    return Ok(());
                }
                // Streaming output reaches the terminal before its transcript entry ends: recent output after the
                // awaiting entry means the model is still alive.
                if candidate
                    .last_output
                    .is_some_and(|out| out > at_ms && now.saturating_sub(out) < limit_ms)
                {
                    return Ok(());
                }
                // A new stale awaiting entry, or the same one once the stall limit has passed since the last retry
                // (a lost `continue` must still run out the budget).
                let new_miss = state.since_ms.is_none_or(|since| at_ms > since)
                    || state
                        .retry_ms
                        .is_some_and(|retried| now.saturating_sub(retried) >= limit_ms);
                if !new_miss {
                    return Ok(());
                }
                let Some((goal_id, group_n, title, cwd)) =
                    self.goal_of_session(&candidate.id).await?
                else {
                    return Ok(());
                };
                let since = state.since_ms.unwrap_or(at_ms);
                if state.retries >= 2 {
                    let next = StallState {
                        since_ms: Some(since),
                        retries: state.retries,
                        gave_up: true,
                        retry_ms: state.retry_ms,
                    };
                    self.terminals.set_stall(&candidate.id, next).await?;
                    let is_review = candidate.purpose == Purpose::Review;
                    if is_review {
                        self.fail_stalled_review(&candidate.id, &goal_id, group_n)
                            .await?;
                    }
                    let role = session_role(candidate.purpose, group_n, &title);
                    let body = format!(
                        "Session {} ({role}) has been silent since {}; after 2 retries Anvil stopped retrying.{}",
                        candidate.id,
                        anvil_core::workbench::ms_iso(since),
                        if is_review {
                            " The review failed: call finish_group again to run a new review."
                        } else {
                            " The session stays open and stoppable."
                        }
                    );
                    self.post_stall_card(
                        &cwd,
                        &format!("Session {} stopped replying: Anvil gave up", candidate.id),
                        body,
                    )
                    .await?;
                    return Ok(());
                }
                let attempt = state.retries + 1;
                if let Err(e) = self.terminals.restart_stalled(&candidate.id).await {
                    eprintln!(
                        "anvil: restarting stalled session {} failed: {e:?}",
                        candidate.id
                    );
                    return Ok(());
                }
                // Give the resumed TUI a moment to read its input before typing; wait off the loop while the reader's
                // prompt has unsent text, and count and announce only once the typing succeeds.
                let role = session_role(candidate.purpose, group_n, &title);
                self.continuing.insert(candidate.id.clone());
                let terminals = self.terminals.clone();
                let (id, cwd_c, role_c) = (candidate.id.clone(), cwd.clone(), role.clone());
                let task = tokio::spawn(async move {
                    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
                    loop {
                        match terminals.type_line(&id, "continue").await {
                            TypeOutcome::Typed => return TypeOutcome::Typed,
                            TypeOutcome::Gone => return TypeOutcome::Gone,
                            TypeOutcome::Waiting => {
                                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                            }
                        }
                    }
                });
                let session = candidate.id.clone();
                me.monitor(task, move |got| {
                    let outcome = match got {
                        Ok(o) => o,
                        Err(e) => {
                            eprintln!("anvil: typing continue into stalled session {session} failed: {e:?}");
                            TypeOutcome::Gone
                        }
                    };
                    work::Info::Stalled {
                        session,
                        outcome,
                        cwd: cwd_c,
                        attempt,
                        since,
                        role: role_c,
                    }
                });
                Ok(())
            }
        }
    }

    /// Records a stall retry after its `continue` line was typed, and posts the retry card.
    async fn stalled_typed(
        &self,
        session: &str,
        cwd: &str,
        attempt: i64,
        since: i64,
        role: &str,
    ) -> Result<(), AppError> {
        // Stamped now, when `continue` was typed: the wait for an empty prompt may have outlasted the stall limit, and
        // the tick's time would read as a retry long past.
        let next = StallState {
            since_ms: Some(since),
            retries: attempt,
            gave_up: false,
            retry_ms: Some((self.clock)()),
        };
        self.terminals.set_stall(session, next).await?;
        let body = format!(
            "Session {session} ({role}) has been silent since {}; Anvil reopened its conversation and typed \
             continue (retry {attempt} of 2).",
            anvil_core::workbench::ms_iso(since)
        );
        self.post_stall_card(
            cwd,
            &format!("Session {session} stalled: retry {attempt} of 2"),
            body,
        )
        .await
    }

    async fn post_stall_card(
        &self,
        cwd: &str,
        subject: &str,
        body: String,
    ) -> Result<(), AppError> {
        let message = crate::local::inbox::Message {
            actor: Actor::System("anvil"),
            body,
            tags: vec![],
            questions: vec![],
            info: false,
        };
        self.inbox.start_thread(cwd, subject, message).await?;
        Ok(())
    }

    /// The goal, group, title and folder a goal-owned session belongs to, from the tables this actor owns.
    async fn goal_of_session(
        &self,
        session: &str,
    ) -> Result<Option<(String, i64, String, String)>, AppError> {
        if let Some(row) = sqlx::query_as::<_, (String, i64, String, String)>(
            "SELECT rs.goal_id, rs.n, g.title, g.cwd FROM review_sessions rs \
             JOIN goals g ON g.id = rs.goal_id WHERE rs.session_id = ?",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?
        {
            return Ok(Some(row));
        }
        for sql in [
            "SELECT gg.goal_id, gg.n, g.title, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.session_id = ? ORDER BY gg.n DESC LIMIT 1",
            "SELECT gg.goal_id, gg.n, g.title, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.plan_session_id = ? ORDER BY gg.n DESC LIMIT 1",
        ] {
            if let Some(row) = sqlx::query_as::<_, (String, i64, String, String)>(sql)
                .bind(session)
                .fetch_optional(self.pool())
                .await?
            {
                return Ok(Some(row));
            }
        }
        if let Some(row) = sqlx::query_as::<_, (String, i64, String, String)>(
            "SELECT ds.goal_id, 0, g.title, g.cwd FROM describe_sessions ds \
             JOIN goals g ON g.id = ds.goal_id WHERE ds.session_id = ?",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?
        {
            return Ok(Some(row));
        }
        Ok(sqlx::query_as::<_, (String, i64, String, String)>(
            "SELECT g.id, 0, g.title, g.cwd FROM goals g WHERE g.session_id = ? LIMIT 1",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Ends every review past `started_ms` + the review time limit, even one left running after finish_group returned
    /// early: marks it failed with [`ReviewFailure::Timeout`] (so a later finish_group starts fresh) and stops its
    /// terminal once through the Terminals handle.
    async fn review_timeout_tick(&mut self) -> Result<(), AppError> {
        let now = (self.clock)();
        let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
            "SELECT session_id, goal_id, n, started_ms FROM review_sessions \
             WHERE recorded_ms IS NULL AND failed_ms IS NULL AND failure IS NULL",
        )
        .fetch_all(self.pool())
        .await?;
        if rows.is_empty() {
            return Ok(());
        }
        let limit_ms = i64::from(crate::actors::review_minutes(self.pool()).await?) * 60_000;
        for (session, goal, n, started_ms) in rows {
            if now.saturating_sub(started_ms) < limit_ms {
                continue;
            }
            // A stopped review stays stopped, not failed: only a live review hits its deadline.
            if !self.terminals.purpose_live(&session).await? {
                continue;
            }
            if self
                .fail_review(&session, &goal, n, ReviewFailure::Timeout, json!({}))
                .await?
                && let Err(e) = self.terminals.end(&session, "cancelled").await
            {
                eprintln!("anvil: ending timed-out review session {session} failed: {e:?}");
            }
        }
        Ok(())
    }

    /// Marks an unrecorded, unfailed review failed with one typed failure and records the goal's `review_failed`
    /// event in the same transaction. Returns false when the row was already recorded or failed.
    async fn fail_review(
        &self,
        session: &str,
        goal: &str,
        n: i64,
        failure: ReviewFailure,
        details: Value,
    ) -> Result<bool, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let updated = sqlx::query(
            "UPDATE review_sessions SET failed_ms = ?, failure = ? \
             WHERE session_id = ? AND recorded_ms IS NULL AND failed_ms IS NULL AND failure IS NULL",
        )
        .bind(now_ms())
        .bind(failure.as_str())
        .bind(session)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Ok(false);
        }
        let mut to = json!({
            "group": n,
            "session": session,
            "failure": failure.as_str(),
            "owed": "record_review",
        });
        if let (Some(to), Some(details)) = (to.as_object_mut(), details.as_object()) {
            for (key, value) in details {
                to.insert(key.clone(), value.clone());
            }
        }
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action: "review_failed",
            from: Value::Null,
            to,
        };
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await?;
        Ok(true)
    }

    /// Fails a stalled review at once: finish_group's `ReviewResult` poll returns the failure without waiting for
    /// the overall review time limit.
    async fn fail_stalled_review(
        &mut self,
        session: &str,
        goal: &str,
        n: i64,
    ) -> Result<(), AppError> {
        self.fail_review(
            session,
            goal,
            n,
            ReviewFailure::Stalled,
            json!({ "retries": 2 }),
        )
        .await?;
        Ok(())
    }
}

/// What a stalled session is, for its inbox card.
fn session_role(purpose: Purpose, group: i64, title: &str) -> String {
    match purpose {
        Purpose::Review => format!("review session for group {group} of \"{title}\""),
        Purpose::Plan => format!("plan session for group {group} of \"{title}\""),
        Purpose::Group => format!("group session for group {group} of \"{title}\""),
        Purpose::Describe => format!("PR description session for \"{title}\""),
        _ => format!("goal-setup session for \"{title}\""),
    }
}

pub mod goal {
    use super::*;
    pub struct StartSetup {
        pub issue_id: String,
        pub kind: String,
        /// The agent's model (Settings › Agents); empty for the CLI's default.
        pub model: String,
        /// goal_create: the repository session that sets the goal up itself; `None` starts a setup session.
        pub driver: Option<String>,
    }
    pub struct StartLaneSetup {
        pub lane: i64,
        pub kind: String,
        pub model: String,
    }
    pub struct LaneGoal(pub i64);
    pub struct OneShot {
        pub issue_id: String,
        pub kind: String,
        pub open_pr: bool,
    }
    pub struct ProposeInterview {
        pub session: String,
        pub questions: Value,
    }
    pub struct ProposeFacts {
        pub session: String,
        pub facts: Value,
    }
    pub struct ProposePlan {
        pub session: String,
        pub markdown: String,
    }
    pub struct ProposeDraft {
        pub session: String,
        pub markdown: String,
    }
    pub struct ProposeVerify {
        pub session: String,
        pub step: String,
        pub verify: String,
        pub reason: String,
    }
    pub struct Decide {
        pub session: String,
        pub decision: Decision,
        pub feedback: String,
        pub result: String,
        pub conditions: Vec<String>,
        pub by: Actor,
    }
    /// A stored proposal's decision, if it has one: `(goal, stage, n)`.
    pub struct StoredAnswer(pub String, pub String, pub i32);
    pub struct CloseSetup {
        pub session: String,
    }
    pub struct CancelSetup {
        pub session: String,
    }
    pub struct End {
        pub id: String,
        pub reason: String,
        /// The repository session that ends it; none: the reader.
        pub session: Option<String>,
    }
    pub struct ContinueFrom {
        pub id: String,
        pub kind: String,
        /// A repository session that sets the new goal up itself; none starts a setup session.
        pub driver: Option<String>,
    }
    pub struct AddCorrection {
        pub id: String,
        pub text: String,
        pub replaces: String,
    }
    pub struct List;
    pub struct Get {
        pub id: String,
    }
    pub struct CheckMerged {
        pub id: String,
    }
    pub struct StartGroup {
        pub goal_id: String,
        pub n: i64,
        pub kind: String,
        /// group_start: the repository session that works on the group itself; `None` starts a group session.
        pub driver: Option<String>,
    }
    pub struct AdoptGroup {
        pub session: String,
        pub goal_id: String,
        pub n: i64,
        pub pr_url: String,
    }
    pub struct GroupStatus {
        pub session: String,
    }
    /// The Stop hook asking what `session` owes and whether it is nudged now.
    pub struct StopDecision {
        pub session: String,
    }
    pub struct CompleteStep {
        pub session: String,
        pub id: String,
        /// A manual step's evidence, from a repository session: what it checked and saw.
        pub evidence: String,
        /// A manual step, from a group session: what the reader should check and how (their inbox card).
        pub ask: String,
    }
    /// `run_tests`: a test command in the worktree's container (`scripts/in-container.sh`).
    pub struct RunTests {
        pub session: String,
        pub command: String,
    }
    pub struct RecordDeviation {
        pub session: String,
        pub text: String,
        /// A live open approval condition step id to resolve with this deviation.
        pub condition: Option<String>,
    }
    pub struct AddSteps {
        pub session: String,
        pub goal: String,
        pub n: i64,
        pub issue: String,
        /// Text and verify command (None: evidence).
        pub steps: Vec<(String, Option<String>)>,
    }
    pub struct FinishBegin {
        pub session: String,
        pub notes: String,
    }
    pub struct FinishStep {
        pub session: String,
        pub goal: String,
        pub n: i64,
        pub step: super::group::finish::Step,
    }
    pub struct FinishEnd {
        pub session: String,
        pub goal: String,
        pub n: i64,
    }
    pub struct RecordVerdicts {
        pub session: String,
        pub report: String,
    }
    pub struct StopFinish {
        pub goal_id: String,
    }
    pub struct SkipTest {
        pub goal_id: String,
        pub n: i64,
        pub command: String,
        pub reason: String,
        /// The repository session that skips it; none: the reader.
        pub session: Option<String>,
    }
    pub struct AcceptCorrection {
        pub goal: String,
        pub issue: String,
        pub by: Actor,
    }
    pub struct TickStep {
        pub goal_id: String,
        pub step_id: String,
        /// Required when the step has a verify command.
        pub reason: String,
        /// The point of contact's tick: its session and the command it ran. `None`: the reader's.
        pub contact: Option<(String, String)>,
    }
    pub struct GroupDone {
        pub goal_id: String,
        pub n: i64,
    }
    pub struct CloseGroup {
        pub session: String,
    }
    pub struct CancelGroup {
        pub session: String,
    }
    /// A review session for group `n` at `head`, in its worktree: the session's id (one recorded or running at that
    /// head is reused).
    pub struct StartReview {
        pub goal: String,
        pub n: i64,
        pub worktree: String,
        pub base: String,
        pub head: String,
    }
    /// A review session's `record_review`: its review and its verdicts on the group's facts.
    pub struct RecordReview {
        pub session: String,
        pub output: serde_json::Value,
        pub facts: serde_json::Value,
    }
    /// A review session's findings once recorded (`''`: none), `None` while it runs, refused once it ended without.
    pub struct ReviewResult {
        pub session: String,
    }
    /// The reader's Stop on a review session (its console tab): ends the review and its goal's finish_group wait
    /// together, posting to the group session's inbox when no wait is active.
    pub struct StopReview {
        pub session: String,
    }
    /// The goal's PR description session, once its last group closed: the session's id (one running or written is
    /// reused).
    pub struct StartDescribe {
        pub goal: String,
    }
    /// A describe session's `write_pr_description`: the PR's title and description, written once.
    pub struct WriteDescription {
        pub session: String,
        pub title: String,
        pub body: String,
    }
    /// A describe session ended in the dock (Cancel or Close): the reader hears once if it wrote nothing.
    pub struct DescribeEnded {
        pub session: String,
    }
    pub struct AddWork {
        pub item: Owner,
        pub next: bool,
        pub one_shot: bool,
        pub reader_merges: bool,
        pub agent: Option<crate::proto::anvil::v1::Agent>,
        /// Who queues it: recorded on its `queued` event.
        pub actor: Actor,
    }
    /// A queued item's PR and what Anvil's own records say of merging it (`merge::check`).
    pub struct MergeTarget(pub String);
    pub struct MergeCandidates;
    /// A goal in `cwd` whose group worked on `branch` has an important finding with no verdict (a Local PR's merge).
    pub struct Unanswered {
        pub cwd: String,
        pub branch: String,
    }
    pub struct SinceReport(pub i64);
    /// An issue's goals' timings (`timings`).
    pub struct Timings(pub String);
    /// The Overview dashboard's rows, with the events since `.0`.
    pub struct Dashboard(pub i64);
    pub struct EventsSince(pub i64);
    pub struct ContactMerged {
        pub goal: String,
        pub session: String,
        pub number: u64,
        pub head: String,
        pub reason: String,
        /// A Local PR: "merges PRs" stood in for the reader's approval.
        pub waived_approval: bool,
    }
    pub struct SetWorkMerge {
        pub issue_id: String,
        pub reader_merges: bool,
        pub actor: Actor,
    }
    pub struct SetWorkAgent {
        pub issue_id: String,
        pub agent: Option<crate::proto::anvil::v1::Agent>,
    }
    pub struct SetWorkControl {
        pub cwd: String,
        pub control: crate::proto::anvil::v1::WorkControl,
    }
    pub struct MoveWork {
        pub item: Owner,
        pub to: usize,
        pub actor: Actor,
    }
    pub struct SetOrchestration {
        pub cwd: String,
        pub on: bool,
    }
    /// The orchestrator `session` queues an issue of its repository.
    pub struct OrchestratorAdd {
        pub session: String,
        pub issue_id: String,
        pub one_shot: bool,
    }
    pub struct RemoveWork {
        pub item: Owner,
        pub actor: Actor,
    }
    pub struct FollowUp {
        pub goal_id: String,
    }
    pub struct Cover {
        pub session: String,
        pub issues: Vec<String>,
    }

    // Infinity: Set up and Continue start a CLI through the terminals server, and every call may queue behind one.
    requests!(GoalsServer, Call {
        StartSetup => Result<(Goal, String), AppError>, timeout = INFINITY;
        StartLaneSetup => Result<(Goal, String), AppError>, timeout = INFINITY;
        LaneGoal => Result<(Option<String>, Vec<LaneIssueMark>), AppError>;
        OneShot => Result<(Goal, String), AppError>, timeout = INFINITY;
        ProposeInterview => Result<Proposal, AppError>, timeout = INFINITY;
        ProposeFacts => Result<Proposal, AppError>, timeout = INFINITY;
        ProposePlan => Result<Proposal, AppError>, timeout = INFINITY;
        ProposeDraft => Result<Option<Proposal>, AppError>, timeout = INFINITY;
        ProposeVerify => Result<Proposal, AppError>, timeout = INFINITY;
        Decide => Result<(), AppError>, timeout = INFINITY;
        StoredAnswer => Result<Option<Answer>, AppError>;
        CloseSetup => Result<(), AppError>, timeout = INFINITY;
        CancelSetup => Result<(), AppError>, timeout = INFINITY;
        End => Result<Goal, AppError>, timeout = INFINITY;
        ContinueFrom => Result<(Goal, String), AppError>, timeout = INFINITY;
        AddCorrection => Result<(), AppError>, timeout = INFINITY;
        List => Result<Vec<Goal>, AppError>, timeout = INFINITY;
        Get => Result<GetGoalResponse, AppError>, timeout = INFINITY;
        CheckMerged => Result<(), AppError>, timeout = INFINITY;
        // A verify runs up to an hour; Start fetches and starts a CLI.
        StartGroup => Result<String, AppError>, timeout = INFINITY;
        AdoptGroup => Result<(), AppError>;
        GroupStatus => Result<Value, AppError>, timeout = INFINITY;
        StopDecision => Result<crate::local::goals::StopOutcome, AppError>;
        CompleteStep => Result<(bool, String), AppError>, timeout = INFINITY;
        RunTests => Result<(bool, String), AppError>, timeout = INFINITY;
        RecordDeviation => Result<(), AppError>, timeout = INFINITY;
        AddSteps => Result<Vec<String>, AppError>, timeout = INFINITY;
        FinishBegin => Result<super::group::finish::Job, AppError>, timeout = INFINITY;
        FinishStep => Result<(), AppError>, timeout = INFINITY;
        FinishEnd => (), timeout = INFINITY;
        RecordVerdicts => Result<(), AppError>, timeout = INFINITY;
        StopFinish => Result<(), AppError>, timeout = INFINITY;
        SkipTest => Result<(), AppError>, timeout = INFINITY;
        TickStep => Result<Option<String>, AppError>, timeout = INFINITY;
        AcceptCorrection => Result<(), AppError>;
        GroupDone => Result<(), AppError>, timeout = INFINITY;
        CloseGroup => Result<(), AppError>, timeout = INFINITY;
        CancelGroup => Result<(), AppError>, timeout = INFINITY;
        StartReview => Result<String, AppError>, timeout = INFINITY;
        RecordReview => Result<(), AppError>, timeout = INFINITY;
        ReviewResult => Result<Option<String>, AppError>, timeout = INFINITY;
        StopReview => Result<(), AppError>, timeout = INFINITY;
        StartDescribe => Result<String, AppError>, timeout = INFINITY;
        WriteDescription => Result<(), AppError>, timeout = INFINITY;
        DescribeEnded => Result<(), AppError>, timeout = INFINITY;
        AddWork => Result<(), AppError>;
        SetWorkMerge => Result<(), AppError>;
        SetWorkControl => Result<(), AppError>;
        SetWorkAgent => Result<(), AppError>;
        MergeTarget => Result<crate::local::merge::Target, AppError>;
        MergeCandidates => Result<Vec<String>, AppError>;
        Unanswered => Result<bool, AppError>;
        SinceReport => Result<crate::proto::anvil::v1::GetSinceReportResponse, AppError>;
        Timings => Result<Vec<Value>, AppError>;
        Dashboard => Result<super::dashboard::Dashboard, AppError>, timeout = INFINITY;
        EventsSince => Result<Vec<super::dashboard::Event>, AppError>, timeout = INFINITY;
        ContactMerged => Result<(), AppError>;
        MoveWork => Result<(), AppError>;
        RemoveWork => Result<(), AppError>;
        // Starts a CLI.
        SetOrchestration => Result<String, AppError>, timeout = INFINITY;
        OrchestratorAdd => Result<String, AppError>;
        // Starts a CLI.
        FollowUp => Result<String, AppError>, timeout = INFINITY;
        Cover => Result<usize, AppError>;
    });
    casts!(GoalsServer, Cast {});
}

impl GenServer for GoalsServer {
    type Args = (
        SqlitePool,
        Handle<Forges>,
        Ledger,
        Board,
        Terminals,
        Issues,
        Work,
        crate::local::inbox::Inbox,
        Handle<crate::review::pr::PrActor>,
        Handle<crate::local::checks::LocalChecks>,
        Handle<crate::review::queue::QueueActor>,
        Clock,
    );
    type Call = goal::Call;
    type Cast = goal::Cast;
    type Info = work::Info;

    async fn init(
        (
            pool,
            forges,
            ledger,
            board,
            terminals,
            issues,
            work,
            inbox,
            pr,
            local_checks,
            queue,
            clock,
        ): Self::Args,
        ctx: &Ctx<Self>,
    ) -> Result<Self, String> {
        work::watch_ledger(ledger.watch(), ctx);
        work::watch_sessions(terminals.watch(), ctx);
        // A finish_group that was running when this server stopped ended with it.
        let ended = async {
            let mut tx = crate::begin(&pool).await?;
            let rows: Vec<(String, i64)> =
                sqlx::query_as("SELECT goal_id, n FROM goal_groups WHERE finishing != ''")
                    .fetch_all(&mut *tx)
                    .await?;
            for (goal, n) in &rows {
                sqlx::query("UPDATE goal_groups SET finishing = '' WHERE goal_id = ? AND n = ?")
                    .bind(goal)
                    .bind(n)
                    .execute(&mut *tx)
                    .await?;
                let change = Change {
                    subject: Subject::Goal,
                    id: goal,
                    action: "finishing",
                    from: Value::Null,
                    to: json!({ "phase": "", "group": n, "why": "Anvil restarted" }),
                };
                ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            }
            ledger.commit(tx).await
        };
        ended.await.map_err(|e| format!("{e:?}"))?;
        // A verify that was running when this server stopped ended with it.
        sqlx::query("UPDATE goal_groups SET verifying = '' WHERE verifying != ''")
            .execute(&pool)
            .await
            .map_err(|e| format!("{e:?}"))?;

        let server = Self {
            pool,
            forges,
            ledger,
            board,
            terminals,
            issues,
            pr,
            local_checks,
            queue,
            busy: HashSet::new(),
            no_container: HashSet::new(),
            stops: HashMap::new(),
            nudges: HashMap::new(),
            clock,
            work,
            inbox,
            starting: HashSet::new(),
            probes: HashMap::new(),
            noticed: HashSet::new(),
            passed: HashSet::new(),
            told: HashSet::new(),
            holds: HashMap::new(),
            ending: HashSet::new(),
            continuing: HashSet::new(),
        };
        let mut server = server;
        server.run_queue(ctx).await;
        ctx.send_after(work::STALL_TICK, work::Info::StallTick);
        Ok(server)
    }

    async fn handle_info(&mut self, info: Self::Info, me: &Ctx<Self>) -> Flow {
        // A dropped ledger or list (Anvil stopping) ends its watch.
        match info {
            work::Info::Ledger(rx) => {
                if let Some(rx) = rx {
                    work::watch_ledger(rx, me);
                }
            }
            work::Info::Sessions(rx) => {
                if let Some(rx) = rx {
                    work::watch_sessions(rx, me);
                }
            }
            // A failed start stays in `starting`, so it isn't sent again.
            work::Info::Started { goal, result } => match result {
                Ok(_) => {
                    self.starting.remove(&goal);
                }
                Err(e) => self.group_one_failed(&goal, &e).await,
            },
            work::Info::Probed { key, can } => self.probed(key, can, me),
            work::Info::Recheck => {}
            work::Info::Stalled {
                session,
                outcome,
                cwd,
                attempt,
                since,
                role,
            } => {
                self.continuing.remove(&session);
                match outcome {
                    TypeOutcome::Typed => {
                        if let Err(e) = self
                            .stalled_typed(&session, &cwd, attempt, since, &role)
                            .await
                        {
                            eprintln!(
                                "anvil: recording stalled session {session} retry failed: {e:?}"
                            );
                        }
                    }
                    TypeOutcome::Waiting | TypeOutcome::Gone => {
                        eprintln!(
                            "anvil: typing continue into stalled session {session} failed: the session is gone"
                        );
                    }
                }
            }
            work::Info::StallTick => {
                if let Err(e) = self.stall_tick(me).await {
                    eprintln!("anvil: checking sessions for a model stall failed: {e:?}");
                }
                me.send_after(work::STALL_TICK, work::Info::StallTick);
            }
            work::Info::ClosedGoal { goal, error } => {
                self.ending.remove(&goal);
                if !error.is_empty() {
                    eprintln!("anvil: ending goal {goal} whose issue closed failed: {error}");
                }
            }
        }
        self.run_queue(me).await;
        Flow::Continue
    }
}

impl HandleCall<goal::StartSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartSetup,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartSetup> {
        Reply::now(
            self.start_setup(&m.issue_id, &m.kind, &m.model, m.driver.as_deref(), false)
                .await,
        )
    }
}

impl HandleCall<goal::StartLaneSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartLaneSetup,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartLaneSetup> {
        Reply::now(self.start_lane_setup(m.lane, &m.kind, &m.model).await)
    }
}

impl HandleCall<goal::LaneGoal> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::LaneGoal,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::LaneGoal> {
        Reply::now(self.lane_goal(m.0).await)
    }
}

impl HandleCall<goal::ProposeInterview> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ProposeInterview,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ProposeInterview> {
        let proposed = self.propose_interview(&m.session, &m.questions).await;
        if proposed.is_ok() {
            self.nudges.remove(&m.session);
        }
        Reply::now(proposed)
    }
}

impl HandleCall<goal::ProposeFacts> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ProposeFacts,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ProposeFacts> {
        let proposed = self.propose_facts(&m.session, &m.facts).await;
        if proposed.is_ok() {
            self.nudges.remove(&m.session);
        }
        Reply::now(proposed)
    }
}

impl HandleCall<goal::ProposeDraft> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ProposeDraft,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ProposeDraft> {
        Reply::now(self.propose_draft(&m.session, &m.markdown).await)
    }
}

impl HandleCall<goal::ProposeVerify> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ProposeVerify,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ProposeVerify> {
        Reply::now(
            self.propose_verify(&m.session, &m.step, &m.verify, &m.reason)
                .await,
        )
    }
}

impl HandleCall<goal::ProposePlan> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ProposePlan,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ProposePlan> {
        let proposed = self.propose_plan(&m.session, &m.markdown).await;
        if proposed.is_ok() {
            self.nudges.remove(&m.session);
        }
        Reply::now(proposed)
    }
}

impl HandleCall<goal::AcceptCorrection> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::AcceptCorrection,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::AcceptCorrection> {
        Reply::now(self.accept_correction(&m.goal, &m.issue, &m.by).await)
    }
}

impl HandleCall<goal::Decide> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Decide, _: &Ctx<Self>) -> Reply<Self, goal::Decide> {
        let decided = self
            .decide(
                &m.session,
                m.decision,
                &m.feedback,
                &m.result,
                &m.conditions,
                &m.by,
            )
            .await;
        if decided.is_ok() {
            self.nudges.remove(&m.session);
        }
        Reply::now(decided)
    }
}

impl HandleCall<goal::StoredAnswer> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::StoredAnswer(goal, stage, n): goal::StoredAnswer,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StoredAnswer> {
        let json: Result<Option<String>, sqlx::Error> = sqlx::query_scalar(
            "SELECT json FROM goal_stages WHERE goal_id = ? AND stage = ? AND n = ?",
        )
        .bind(&goal)
        .bind(&stage)
        .bind(n)
        .fetch_optional(self.pool())
        .await;
        Reply::now(json.map_err(AppError::from).map(|j| {
            let record: Value = serde_json::from_str(&j?).ok()?;
            let decision = match record["decision"].as_str()? {
                "approved" => Decision::DECISION_APPROVE,
                "approved_with_feedback" => Decision::DECISION_APPROVE_WITH_FEEDBACK,
                "denied" => Decision::DECISION_DENY,
                _ => return None,
            };
            Some(Answer::Decided {
                decision,
                feedback: record["feedback"].as_str().unwrap_or_default().to_owned(),
                json: record["result"].to_string(),
            })
        }))
    }
}

impl HandleCall<goal::CloseSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CloseSetup,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::CloseSetup> {
        Reply::now(self.close_setup(&m.session).await)
    }
}

impl HandleCall<goal::CancelSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CancelSetup,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::CancelSetup> {
        Reply::now(self.cancel_setup(&m.session).await)
    }
}

impl HandleCall<goal::End> for GoalsServer {
    async fn handle_call(&mut self, m: goal::End, _: &Ctx<Self>) -> Reply<Self, goal::End> {
        let actor = m.session.map_or(Actor::Reader, Actor::Session);
        if self.ending.contains(&m.id) {
            return Reply::now(Err(AppError::Precondition(
                "This goal is being ended already.".into(),
            )));
        }
        // A finish_group or run_tests is stopped by the end; a start, verify or close can't be: it ends first.
        if self.busy_unstoppable(&m.id) {
            return Reply::now(Err(AppError::Precondition(
                "This goal's group is starting, closing or verifying a step: End goal once that is over.".into(),
            )));
        }
        self.ending.insert(m.id.clone());
        let job = run_end_job(self.end_job(&m.id, &m.reason, &actor));
        let id = m.id;
        Reply::then(async move {
            let ended = job.await;
            move |s: &mut GoalsServer| {
                s.ending.remove(&id);
                ended
            }
        })
    }
}

impl HandleCall<goal::ContinueFrom> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ContinueFrom,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ContinueFrom> {
        Reply::now(
            self.continue_from(&m.id, &m.kind, m.driver.as_deref())
                .await,
        )
    }
}

impl HandleCall<goal::AddCorrection> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::AddCorrection,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::AddCorrection> {
        Reply::now(self.add_correction(&m.id, &m.text, &m.replaces).await)
    }
}

impl HandleCall<goal::StopDecision> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StopDecision,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StopDecision> {
        Reply::now(self.stop_decision(&m.session).await)
    }
}

impl HandleCall<goal::List> for GoalsServer {
    async fn handle_call(&mut self, _: goal::List, _: &Ctx<Self>) -> Reply<Self, goal::List> {
        Reply::now(self.list().await)
    }
}

impl HandleCall<goal::Get> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Get, _: &Ctx<Self>) -> Reply<Self, goal::Get> {
        Reply::now(self.get(&m.id).await)
    }
}

/// A goal's row, its owner parsed once from `issue_id` and `lane_id`.
struct Row {
    id: String,
    owner: Owner,
    continues_id: Option<String>,
    session_id: String,
    slug: String,
    title: String,
    cwd: String,
    kind: String,
    progress: String,
    ended_reason: String,
    created_ms: i64,
    updated_ms: i64,
}

impl sqlx::FromRow<'_, sqlx::sqlite::SqliteRow> for Row {
    fn from_row(r: &sqlx::sqlite::SqliteRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        let owner = Owner::of(r.try_get("issue_id")?, r.try_get("lane_id")?).ok_or_else(|| {
            sqlx::Error::Decode("a goal is owned by exactly one of an issue and a lane".into())
        })?;
        Ok(Row {
            id: r.try_get("id")?,
            owner,
            continues_id: r.try_get("continues_id")?,
            session_id: r.try_get("session_id")?,
            slug: r.try_get("slug")?,
            title: r.try_get("title")?,
            cwd: r.try_get("cwd")?,
            kind: r.try_get("kind")?,
            progress: r.try_get("progress")?,
            ended_reason: r.try_get("ended_reason")?,
            created_ms: r.try_get("created_ms")?,
            updated_ms: r.try_get("updated_ms")?,
        })
    }
}
/// A step: group, id, text, verify, done, output, ticked reason, ticked by, ticked command.
type StepRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<i64>,
    String,
    String,
    String,
    String,
);

const COLUMNS: &str = "id, issue_id, lane_id, continues_id, session_id, slug, title, cwd, kind, progress, ended_reason, \
                       created_ms, updated_ms";

/// A goal's row by id, read through the pool (used off the actor loop too).
async fn row_by_id(pool: &SqlitePool, id: &str) -> Result<Row, AppError> {
    sqlx::query_as(&format!("SELECT {COLUMNS} FROM goals WHERE id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::Invalid("No such goal.".into()))
}

/// A goal's proto from its row: its issue's title and the goal that continues it.
async fn goal_of_row(pool: &SqlitePool, r: Row) -> Result<Goal, AppError> {
    let issue_title: Option<String> = sqlx::query_scalar("SELECT title FROM issues WHERE id = ?")
        .bind(r.owner.issue())
        .fetch_optional(pool)
        .await?;
    let continued_by: Option<String> = sqlx::query_scalar(
        "SELECT id FROM goals WHERE continues_id = ? AND progress != 'setup_failed' \
         ORDER BY created_ms DESC LIMIT 1",
    )
    .bind(&r.id)
    .fetch_optional(pool)
    .await?;
    Ok(Goal {
        id: r.id,
        issue_id: r.owner.issue().unwrap_or_default().to_owned(),
        lane_id: r.owner.lane().unwrap_or_default(),
        issue_title: issue_title.unwrap_or_default(),
        continues_id: r.continues_id.unwrap_or_default(),
        continued_by_id: continued_by.unwrap_or_default(),
        session_id: r.session_id,
        slug: r.slug,
        title: r.title,
        cwd: r.cwd,
        kind: r.kind,
        progress: r.progress,
        ended_reason: r.ended_reason,
        created_ms: r.created_ms,
        updated_ms: r.updated_ms,
        ..Default::default()
    })
}

async fn goal_by_id(pool: &SqlitePool, id: &str) -> Result<Goal, AppError> {
    let r = row_by_id(pool, id).await?;
    goal_of_row(pool, r).await
}

impl GoalsServer {
    fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn row(&self, id: &str) -> Result<Row, AppError> {
        row_by_id(self.pool(), id).await
    }

    async fn goal_of(&self, r: Row) -> Result<Goal, AppError> {
        goal_of_row(self.pool(), r).await
    }

    async fn goal(&self, id: &str) -> Result<Goal, AppError> {
        goal_by_id(self.pool(), id).await
    }

    /// A slug no other goal in `cwd` has: `base`, then `base-2`, `base-3`…
    async fn free_slug(&self, cwd: &str, base: &str) -> Result<String, AppError> {
        let taken: Vec<String> = sqlx::query_scalar(
            "SELECT slug FROM goals WHERE cwd = ? AND progress != 'setup_failed'",
        )
        .bind(cwd)
        .fetch_all(self.pool())
        .await?;
        let mut slug = base.to_owned();
        let mut n = 2;
        while taken.contains(&slug) {
            slug = format!("{base}-{n}");
            n += 1;
        }
        Ok(slug)
    }

    /// Creates the goal and starts its setup session, or links the repository session that drives it; an open issue
    /// moves to in progress with it. A failed start leaves the goal `setup_failed` (kept, never deleted, and out of
    /// every list and check) and the issue as it was.
    async fn create(
        &self,
        owner: &Owner,
        continues: Option<&str>,
        slug: &str,
        title: &str,
        cwd: &str,
        setup: Setup<'_>,
    ) -> Result<(Goal, String), AppError> {
        // A repository session sets up one goal at a time.
        if let Setup::Driver { session, .. } = setup {
            let driving: Option<String> = sqlx::query_scalar(
                "SELECT slug FROM goals WHERE session_id = ? AND progress = 'setup' LIMIT 1",
            )
            .bind(session)
            .fetch_optional(self.pool())
            .await?;
            if let Some(slug) = driving {
                return Err(AppError::Precondition(format!(
                    "This session is setting up {slug} already: finish its plan (approved, it is ready), or Cancel it, \
                     first."
                )));
            }
        }
        let (kind, model) = (setup.kind(), setup.model());
        let parsed = Kind::parse(kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| AppError::Invalid(format!("Set up with claude or pi, not {kind:?}.")))?;
        // Everything that can fail before the session starts runs before the row exists.
        let command = match setup {
            Setup::Start { .. } => self.terminals.command(parsed).await?,
            Setup::Driver { .. } => String::new(),
        };
        let slug = self.free_slug(cwd, &slugify(slug)).await?;
        let mut tx = crate::begin(self.pool()).await?;
        let (id, started) = insert_goal(
            &mut tx,
            NewGoal {
                owner,
                continues,
                slug: &slug,
                title,
                cwd,
                kind,
                model,
                progress: Progress::Setup,
            },
        )
        .await?;
        self.ledger.commit(tx).await?;
        let session = match setup {
            Setup::Driver { session, .. } => session.to_owned(),
            Setup::Start { prompt, .. } => match self
                .terminals
                .start_session(StartSession {
                    kind: kind.to_owned(),
                    cwd: cwd.to_owned(),
                    prompt: prompt.to_owned(),
                    command,
                    model: model.to_owned(),
                    size: (0, 0),
                    purpose: Purpose::Setup,
                    issue_type: String::new(),
                    resume: String::new(),
                })
                .await
            {
                Ok(s) => s.id,
                Err(e) => {
                    self.setup_failed(&id, owner, started, &format!("{e:?}"))
                        .await?;
                    return Err(e);
                }
            },
        };
        let linked = self.link_session(&id, &session).await;
        if let Err(e) = linked {
            // A goal without its session could never be cancelled or closed: undo both (a repository session
            // driving it goes on). The link's error is the one returned; an undo that fails too is only reported.
            if matches!(setup, Setup::Start { .. })
                && let Err(u) = self.terminals.end(&session, "cancelled").await
            {
                eprintln!("anvil: ending an unlinked setup session failed: {u:?}");
            }
            if let Err(u) = self
                .setup_failed(&id, owner, started, &format!("{e:?}"))
                .await
            {
                eprintln!("anvil: marking an unlinked goal failed: {u:?}");
            }
            return Err(e);
        }
        Ok((self.goal(&id).await?, session))
    }

    async fn link_session(&self, id: &str, session: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query("UPDATE goals SET session_id = ? WHERE id = ?")
            .bind(session)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let change = Change {
            subject: Subject::Goal,
            id,
            action: "setup_session",
            from: Value::Null,
            to: json!({ "session": session }),
        };
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await
    }

    async fn setup_failed(
        &self,
        id: &str,
        owner: &Owner,
        started: bool,
        why: &str,
    ) -> Result<(), AppError> {
        setup_failed(&self.pool, &self.ledger, id, owner, started, why).await
    }

    /// An ahead goal's turn in the work queue: a fresh setup session writes its plan from the accepted facts and the
    /// interview's answers, on the turn's agent (the goal takes its kind and model). The new session's id.
    async fn start_turn(&self, goal: &str, kind: &str, model: &str) -> Result<String, AppError> {
        let parsed = Kind::parse(kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| AppError::Invalid(format!("Set up with claude or pi, not {kind:?}.")))?;
        let command = self.terminals.command(parsed).await?;
        let (issue_id, cwd): (Option<String>, String) =
            sqlx::query_as("SELECT issue_id, cwd FROM goals WHERE id = ?")
                .bind(goal)
                .fetch_one(self.pool())
                .await?;
        let Some(issue_id) = issue_id else {
            return Err(AppError::Precondition(LANE_NEXT.into()));
        };
        let got = self.issues.get(&issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        let facts: String = self
            .accepted_facts(goal)
            .await?
            .iter()
            .map(|f| {
                format!(
                    "- {}: {}\n",
                    f["id"].as_str().unwrap_or_default(),
                    f["text"].as_str().unwrap_or_default()
                )
            })
            .collect();
        let answers = match self.latest(goal, "interview").await? {
            Some((_, record)) => format!(
                "\n# The interview's answers\n{}",
                interview_answers(&record["result"])
            ),
            None => String::new(),
        };
        let prompt = format!(
            "Use the goal-setup skill. Write the plan of this goal ({goal}), whose facts were set up early: in the \
             work queue, the turn of its issue ({issue_id}; issue_history reads its whole record) has come. Nothing is \
             re-asked: its facts are accepted and its interview answered, below. Write the plan against the code as \
             it is now. If a fact no longer fits, call propose_facts again with every fact, old ids kept, and \
             propose the plan once they are decided.\n\n# {}\n\n{}\n\n# The accepted facts\n\n{facts}{answers}",
            issue.title,
            issue.body.trim(),
        );
        let session = self
            .terminals
            .start_session(StartSession {
                kind: kind.to_owned(),
                cwd: cwd.clone(),
                prompt,
                command,
                model: model.to_owned(),
                size: (0, 0),
                purpose: Purpose::Setup,
                issue_type: String::new(),
                resume: String::new(),
            })
            .await?
            .id;
        if let Err(e) = self.link_turn(goal, &session, kind, model).await {
            if let Err(u) = self.terminals.end(&session, "cancelled").await {
                eprintln!("anvil: ending an unlinked turn session failed: {u:?}");
            }
            return Err(e);
        }
        Ok(session)
    }

    /// The turn's session, CLI and model become the goal's, and it is set up again from its accepted facts.
    async fn link_turn(
        &self,
        goal: &str,
        session: &str,
        kind: &str,
        model: &str,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let moved = sqlx::query(
            "UPDATE goals SET session_id = ?, kind = ?, model = ?, progress = ?, updated_ms = ? \
             WHERE id = ? AND progress = ?",
        )
        .bind(session)
        .bind(kind)
        .bind(model.trim())
        .bind(Progress::Setup.as_str())
        .bind(now_ms())
        .bind(goal)
        .bind(Progress::FactsAccepted.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if moved == 0 {
            return Err(AppError::Precondition(
                "The goal no longer waits with its facts accepted.".into(),
            ));
        }
        for change in [
            Change {
                subject: Subject::Goal,
                id: goal,
                action: "setup_session",
                from: Value::Null,
                to: json!({ "session": session }),
            },
            Change {
                subject: Subject::Goal,
                id: goal,
                action: "progress",
                from: json!({ "progress": Progress::FactsAccepted.as_str() }),
                to: json!({ "progress": Progress::Setup.as_str(), "turn": true }),
            },
        ] {
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// Set up goal on a saved issue: a setup session with the issue as its prompt, or (`driver`) the repository
    /// session that called goal_create, which reads the issue itself.
    async fn start_setup(
        &self,
        issue_id: &str,
        kind: &str,
        model: &str,
        driver: Option<&str>,
        ahead: bool,
    ) -> Result<(Goal, String), AppError> {
        let got = self.startable(issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        let feedback = got
            .stages
            .iter()
            .find(|s| s.stage == "issue")
            .and_then(|s| serde_json::from_str::<Value>(&s.json).ok())
            .and_then(|j| j["feedback"].as_str().map(str::to_owned))
            .filter(|f| !f.trim().is_empty())
            .map(|f| {
                format!(
                    "\n\nThe reader's feedback when they approved it:\n\n{}",
                    f.trim()
                )
            })
            .unwrap_or_default();
        // An ahead setup (the work queue's, before the issue's turn) stops at the facts.
        let ahead = match ahead {
            true => {
                " It is set up ahead of its turn in the work queue: propose the interview only if you have real \
                 questions, then the facts, and no plan. Anvil ends this session once the facts are accepted; the \
                 plan is written at the issue's turn, against the code as it is then."
            }
            false => "",
        };
        let prompt = format!(
            "Use the goal-setup skill. Set up a goal for this issue ({issue_id}; issue_history reads its whole \
             record).{ahead}\n\n# {}\n\n{}{feedback}{}",
            issue.title,
            issue.body.trim(),
            crate::local::issues::comments(&got.events)
        );
        let setup = match driver {
            Some(session) => Setup::Driver { kind, session },
            None => Setup::Start {
                kind,
                model,
                prompt: &prompt,
            },
        };
        self.create(
            &Owner::Issue(issue_id.to_owned()),
            None,
            &issue.title,
            &issue.title,
            &issue.cwd,
            setup,
        )
        .await
    }

    /// Set up goal on a lane: a setup session whose prompt is the lane's name, goal statement and issues in the lane's
    /// order. A lane issue with a live goal of its own is listed as running separately, and its goal left alone.
    async fn start_lane_setup(
        &self,
        lane_id: i64,
        kind: &str,
        model: &str,
    ) -> Result<(Goal, String), AppError> {
        let page = self.issues.lane(lane_id).await?;
        let lane = page.lane.as_option().cloned().unwrap_or_default();
        if lane.archived {
            return Err(AppError::Precondition(format!(
                "Lane {} is archived: unarchive it to set up its goal.",
                lane.name
            )));
        }
        let live: Option<String> = sqlx::query_scalar(
            "SELECT slug FROM goals WHERE lane_id = ? AND progress IN (?, ?, ?) LIMIT 1",
        )
        .bind(lane_id)
        .bind(Progress::Setup.as_str())
        .bind(Progress::FactsAccepted.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_optional(self.pool())
        .await?;
        if let Some(slug) = live {
            return Err(AppError::Precondition(format!(
                "Lane {} already has a goal being set up or worked on ({slug}).",
                lane.name
            )));
        }
        let issues: Vec<_> = page
            .issues
            .iter()
            .filter_map(|i| i.issue.as_option())
            .collect();
        let ids: Vec<String> = issues.iter().map(|i| i.id.clone()).collect();
        let separate = self.running_separately(&ids).await?;
        let mut prompt = format!(
            "Use the goal-setup skill. Set up a goal for the lane below (lane {lane_id}): one goal for the whole lane, \
             whose groups finish its issues. Each group names the issues it finishes in an `Issues:` line; an issue \
             running separately has a goal of its own and goes in no group.\n\n# Lane: {}\n\n## Its goal\n\n{}\n\n\
             ## Its issues\n",
            lane.name,
            match lane.goal.trim() {
                "" => "(no goal statement yet: the interview asks for it)",
                g => g,
            },
        );
        for i in &issues {
            let name = if i.key.is_empty() { &i.id } else { &i.key };
            prompt += &format!("\n### {name}: {} (id {}, {})\n\n", i.title, i.id, i.state);
            if let Some(slug) = separate.get(&i.id) {
                prompt += &format!(
                    "Running separately (goal {slug}): never name it in an `Issues:` line.\n\n"
                );
            }
            prompt += i.body.trim();
            prompt += "\n";
        }
        if issues.is_empty() {
            prompt += "\nThe lane has no issues yet.\n";
        }
        self.create(
            &Owner::Lane(lane_id),
            None,
            &lane.name,
            &lane.name,
            &page.path,
            Setup::Start {
                kind,
                model,
                prompt: &prompt,
            },
        )
        .await
    }

    /// A plan's `Issues:` lines against the goal's owner: for a lane's goal, each group's issues by id, once each, none
    /// outside the lane or running separately; an issue's goal has none.
    async fn lane_issues(
        &self,
        goal: &str,
        parsed: &Plan,
    ) -> Result<Result<Vec<(u32, String)>, Vec<plan::Issue>>, AppError> {
        let Owner::Lane(lane) = self.row(goal).await?.owner else {
            let named: Vec<plan::Issue> = parsed
                .groups
                .iter()
                .filter(|g| !g.issues.is_empty())
                .map(|g| plan::Issue {
                    line: 0,
                    path: format!("Group {}", g.n),
                    message: "An Issues line belongs to a lane's goal, and this goal is an issue's: remove it.".into(),
                })
                .collect();
            return Ok(if named.is_empty() {
                Ok(vec![])
            } else {
                Err(named)
            });
        };
        let page = self.issues.lane(lane).await?;
        let issues: Vec<(String, String)> = page
            .issues
            .iter()
            .filter_map(|i| i.issue.as_option())
            .map(|i| (i.id.clone(), i.key.clone()))
            .collect();
        let ids: Vec<String> = issues.iter().map(|(id, _)| id.clone()).collect();
        let separate: Vec<String> = self.running_separately(&ids).await?.into_keys().collect();
        Ok(plan::lane_issues(parsed, &issues, &separate))
    }

    /// The lane's newest goal not cancelled or failed in setup, and its issues' marks.
    async fn lane_goal(&self, lane: i64) -> Result<(Option<String>, Vec<LaneIssueMark>), AppError> {
        let page = self.issues.lane(lane).await?;
        let id: Option<String> = sqlx::query_scalar(
            "SELECT id FROM goals WHERE lane_id = ? AND progress NOT IN (?, ?) ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(lane)
        .bind(Progress::SetupCancelled.as_str())
        .bind(Progress::SetupFailed.as_str())
        .fetch_optional(self.pool())
        .await?;
        let ids: Vec<String> = page
            .issues
            .iter()
            .filter_map(|i| i.issue.as_option())
            .map(|i| i.id.clone())
            .collect();
        let separate = self.running_separately(&ids).await?;
        let (covered, planned): (HashMap<String, i64>, bool) = match &id {
            Some(goal) => (
                sqlx::query_as("SELECT issue_id, group_n FROM goal_group_issues WHERE goal_id = ?")
                    .bind(goal)
                    .fetch_all(self.pool())
                    .await?
                    .into_iter()
                    .collect(),
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ?)")
                    .bind(goal)
                    .fetch_one(self.pool())
                    .await?,
            ),
            None => (HashMap::new(), false),
        };
        let marks = ids
            .into_iter()
            .filter_map(|issue_id| {
                let (mark, group, goal_slug) = if let Some(n) = covered.get(&issue_id) {
                    (LaneMark::Covered, *n as i32, String::new())
                } else if let Some(slug) = separate.get(&issue_id) {
                    (LaneMark::RunningSeparately, 0, slug.clone())
                } else if planned {
                    (LaneMark::AddedAfter, 0, String::new())
                } else {
                    return None;
                };
                Some(LaneIssueMark {
                    issue_id,
                    mark: mark.as_str().into(),
                    group,
                    goal_slug,
                    ..Default::default()
                })
            })
            .collect();
        Ok((id, marks))
    }

    /// Of `ids`, the issues with a live goal of their own (set up or running), each with that goal's slug.
    async fn running_separately(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, String>, AppError> {
        let mut out = HashMap::new();
        for id in ids {
            let slug: Option<String> = sqlx::query_scalar(
                "SELECT slug FROM goals WHERE issue_id = ? AND progress IN (?, ?, ?) LIMIT 1",
            )
            .bind(id)
            .bind(Progress::Setup.as_str())
            .bind(Progress::FactsAccepted.as_str())
            .bind(Progress::Ready.as_str())
            .fetch_optional(self.pool())
            .await?;
            if let Some(slug) = slug {
                out.insert(id.clone(), slug);
            }
        }
        Ok(out)
    }

    /// An issue a goal can start on (Set up goal, One-shot): [`GoalsServer::workable`], with no goal in setup or
    /// ready.
    async fn startable(
        &self,
        issue_id: &str,
    ) -> Result<crate::proto::anvil::v1::GetIssueResponse, AppError> {
        let got = self.workable(issue_id).await?;
        let live: Option<String> = sqlx::query_scalar(
            "SELECT id FROM goals WHERE issue_id = ? AND progress IN (?, ?, ?) LIMIT 1",
        )
        .bind(issue_id)
        .bind(Progress::Setup.as_str())
        .bind(Progress::FactsAccepted.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_optional(self.pool())
        .await?;
        if live.is_some() {
            return Err(AppError::Precondition(
                "This issue already has a goal being set up or worked on.".into(),
            ));
        }
        Ok(got)
    }

    /// An issue that can be worked on: saved, and open or in progress.
    async fn workable(
        &self,
        issue_id: &str,
    ) -> Result<crate::proto::anvil::v1::GetIssueResponse, AppError> {
        let got = self.issues.get(issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        if !matches!(issue.progress.as_str(), "saved" | "filed") {
            return Err(AppError::Precondition(
                "Save the issue before setting up a goal.".into(),
            ));
        }
        // A goal works an open issue (to in progress, then closed by its last merge), or one whose last goal ended
        // (still in progress). A parked or closed one is reopened first, so the change is the reader's, in its history.
        if !matches!(issue.state.as_str(), "open" | "in_progress") {
            return Err(AppError::Precondition(format!(
                "The issue is {}: reopen it before setting up a goal.",
                issue.state.replace('_', " ")
            )));
        }
        Ok(got)
    }

    /// One-shot's goal: ready, with one group (the issue's title, its body as the summary, no steps until the
    /// session's plan is approved) and that one-group plan as its groups stage. Nothing is written when the kind or
    /// the Settings command is wrong. Its id, and whether the issue moved to in progress.
    async fn one_shot_goal(
        &self,
        issue_id: &str,
        kind: &str,
        open_pr: bool,
    ) -> Result<(String, bool), AppError> {
        let parsed = Kind::parse(kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| {
                AppError::Invalid(format!("One-shot with claude or pi, not {kind:?}."))
            })?;
        self.terminals.command(parsed).await?;
        let got = self.startable(issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        if open_pr
            && crate::local::issues::repo_of(self.pool(), &issue.cwd)
                .await
                .is_empty()
        {
            return Err(AppError::Precondition(
                "Open PR at start needs the repository's origin on the Forgejo Anvil is signed in to.".into(),
            ));
        }
        // The PR opens after the push: refuse a missing sign-in now, before a goal, a session or a branch exists.
        if open_pr {
            let repo = crate::local::issues::repo_of(self.pool(), &issue.cwd).await;
            forge_for(&self.forges, &repo).await?;
        }
        let slug = self.free_slug(&issue.cwd, &slugify(&issue.title)).await?;
        let plan = Plan {
            groups: vec![plan::Group {
                n: 1,
                title: issue.title.clone(),
                summary: issue.body.trim().to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut tx = crate::begin(self.pool()).await?;
        let (id, started) = insert_goal(
            &mut tx,
            NewGoal {
                owner: &Owner::Issue(issue_id.to_owned()),
                continues: None,
                slug: &slug,
                title: &issue.title,
                cwd: &issue.cwd,
                kind,
                model: "",
                progress: Progress::Ready,
            },
        )
        .await?;
        insert_one_group(&mut tx, &id, &issue.title, &plan).await?;
        self.ledger.commit(tx).await?;
        Ok((id, started))
    }

    /// The goal a running setup session sets up.
    async fn setup_goal(&self, session: &str) -> Result<String, AppError> {
        sqlx::query_scalar("SELECT id FROM goals WHERE session_id = ? AND progress = 'setup'")
            .bind(session)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| AppError::Precondition("This session sets up no goal.".into()))
    }

    /// A setup session owes its next proposal while it sets up a goal and nothing waits on the reader.
    async fn setup_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let goal: Option<String> =
            sqlx::query_scalar("SELECT id FROM goals WHERE session_id = ? AND progress = 'setup'")
                .bind(session)
                .fetch_optional(self.pool())
                .await?;
        Ok(goal.map(|goal| OwedItem {
            owed: Owed::Proposal,
            goal,
            group: 0,
        }))
    }

    /// Whether `session` waits on the reader: a pending proposal, or an inbox thread waiting on a message or question
    /// from it.
    async fn waiting_on_reader(&self, session: &str) -> Result<bool, AppError> {
        if self.board.get(session).await?.is_some() {
            return Ok(true);
        }
        let inbox = self.inbox.watch().borrow().clone();
        Ok(inbox.threads.iter().any(|t| {
            t.waiting
                && (t
                    .messages
                    .iter()
                    .rev()
                    .find(|m| !m.session_id.is_empty())
                    .is_some_and(|m| m.session_id == session)
                    || t.messages.iter().any(|m| {
                        m.session_id == session && m.questions.iter().any(|q| q.answer.is_empty())
                    }))
        }))
    }

    /// What `session` owes before it may stop: decided from its purpose and the goal's state, with no timer.
    pub(super) async fn owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let Some((purpose, state)) = self.terminals.purpose_state(session).await? else {
            return Ok(None);
        };
        if !matches!(state.as_str(), "running" | "paused") {
            return Ok(None);
        }
        if self.waiting_on_reader(session).await? {
            return Ok(None);
        }
        match purpose {
            Purpose::Review => self.review_owed(session).await,
            Purpose::Group => self.group_owed(session).await,
            Purpose::Setup => self.setup_owed(session).await,
            _ => Ok(None),
        }
    }

    /// The Stop hook's decision for `session`: uses and counts the two-nudge budget of what it owes.
    pub(super) async fn stop_decision(&mut self, session: &str) -> Result<StopOutcome, AppError> {
        let Some(item) = self.owed(session).await? else {
            self.nudges.remove(session);
            return Ok(StopOutcome::Allow);
        };
        let count = match self.nudges.get(session) {
            Some((prev, n)) if *prev == item.owed => n.saturating_add(1),
            _ => 1,
        };
        if count > 2 {
            if count == 3 {
                self.give_up(session, &item).await?;
            }
            self.nudges
                .insert(session.to_owned(), (item.owed.clone(), count));
            return Ok(if count == 3 {
                StopOutcome::GiveUp { owed: item.owed }
            } else {
                StopOutcome::Allow
            });
        }
        self.nudges
            .insert(session.to_owned(), (item.owed.clone(), count));
        self.record_nudge(session, &item, count).await?;
        Ok(StopOutcome::Nudge {
            owed: item.owed,
            count,
        })
    }

    /// After the two nudges are spent: post an inbox card naming the session and what it owes, and fail a review at
    /// once so finish_group sees it without waiting for the review time limit.
    async fn give_up(&mut self, session: &str, item: &OwedItem) -> Result<(), AppError> {
        let (title, cwd): (String, String) =
            sqlx::query_as("SELECT title, cwd FROM goals WHERE id = ?")
                .bind(&item.goal)
                .fetch_optional(self.pool())
                .await?
                .ok_or_else(|| AppError::Precondition(format!("No goal {}.", item.goal)))?;
        let owed = item.owed.as_str();
        let mut review_failed = false;
        let mut tx = crate::begin(self.pool()).await?;
        if matches!(&item.owed, Owed::RecordReview) {
            let failure = ReviewFailure::Nudges;
            let updated = sqlx::query(
                "UPDATE review_sessions SET failed_ms = ?, failure = ? \
                 WHERE session_id = ? AND recorded_ms IS NULL",
            )
            .bind(now_ms())
            .bind(failure.as_str())
            .bind(session)
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() > 0 {
                review_failed = true;
                let change = Change {
                    subject: Subject::Goal,
                    id: &item.goal,
                    action: "review_failed",
                    from: Value::Null,
                    to: json!({
                        "group": item.group,
                        "session": session,
                        "failure": failure.as_str(),
                        "owed": owed,
                        "nudges": 2,
                    }),
                };
                ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            }
        }
        self.ledger.commit(tx).await?;
        let role = match &item.owed {
            Owed::RecordReview => {
                format!("review session for group {} of \"{title}\"", item.group)
            }
            Owed::CompleteStep(_) | Owed::FinishGroup => {
                format!("group session for group {} of \"{title}\"", item.group)
            }
            Owed::Proposal => format!("goal-setup session for \"{title}\""),
        };
        let subject = format!("A session stopped while it owed {owed}");
        let body = format!(
            "Session {session} ({role}) owed {owed} and was nudged twice; Anvil has stopped nudging it.{}",
            if review_failed {
                " The review failed: call finish_group again to run a new review."
            } else {
                " Call it, or check its session, to carry on."
            }
        );
        let message = crate::local::inbox::Message {
            actor: Actor::System("anvil"),
            body,
            tags: vec![],
            questions: vec![],
            info: false,
        };
        self.inbox.start_thread(&cwd, &subject, message).await?;
        Ok(())
    }

    /// Records the nudge in the goal's ledger (the page's history shows it: the CLI tab may not).
    async fn record_nudge(
        &self,
        session: &str,
        item: &OwedItem,
        count: u8,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let change = Change {
            subject: Subject::Goal,
            id: &item.goal,
            action: "nudge",
            from: Value::Null,
            to: json!({
                "group": item.group,
                "session": session,
                "owed": item.owed.as_str(),
                "count": count,
                "of": 2,
            }),
        };
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await
    }

    /// Whether a goal is set up ahead: its issue is still queued (the work queue's row names it before its turn).
    async fn ahead(&self, goal: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM work_queue WHERE goal_id = ? AND state = ?)",
        )
        .bind(goal)
        .bind(work::Stage::Queued.as_str())
        .fetch_one(self.pool())
        .await
    }

    /// An ahead goal's approved facts end its setup: the goal waits as facts accepted, and its session ends.
    async fn accept_ahead(&self, session: &str, goal: &str, by: &Actor) -> Result<(), AppError> {
        if !self.ahead(goal).await? || self.accepted_facts(goal).await?.is_empty() {
            return Ok(());
        }
        let mut tx = crate::begin(self.pool()).await?;
        let moved = sqlx::query(
            "UPDATE goals SET progress = ?, updated_ms = ? WHERE id = ? AND progress = ?",
        )
        .bind(Progress::FactsAccepted.as_str())
        .bind(now_ms())
        .bind(goal)
        .bind(Progress::Setup.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if moved == 0 {
            return Ok(());
        }
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action: "progress",
            from: json!({ "progress": Progress::Setup.as_str() }),
            to: json!({ "progress": Progress::FactsAccepted.as_str() }),
        };
        ledger::record(&mut tx, by, change).await?;
        self.ledger.commit(tx).await?;
        self.board.withdraw(session).await;
        self.terminals.end(session, "closed").await?;
        Ok(())
    }

    /// A setup session's proposal, kept as the next stage of its kind.
    async fn put_stage(
        &self,
        session: &str,
        goal: &str,
        stage: &str,
        markdown: &str,
        json: &Value,
    ) -> Result<i64, AppError> {
        // The same content from the same session as the latest of its kind is that proposal again (a call open across a
        // restart, made again): it is reattached to, not made twice, and its decision, if any, is the answer. A denied
        // one made again unchanged is a new proposal: the reader looks again. So is one from another session (a group
        // started again plans anew).
        let last: Option<(i64, String, String, String)> = sqlx::query_as(
            "SELECT n, markdown, COALESCE(json_extract(json, '$.decision'), ''), \
             COALESCE(json_extract(json, '$.session'), '') FROM goal_stages \
             WHERE goal_id = ? AND stage = ? ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .bind(stage)
        .fetch_optional(self.pool())
        .await?;
        if let Some((n, ..)) = last
            .filter(|(_, md, decision, by)| md == markdown && decision != "denied" && by == session)
        {
            return Ok(n);
        }
        let mut json = json.clone();
        json["session"] = json!(session);
        let mut tx = crate::begin(self.pool()).await?;
        let n: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(n), 0) + 1 FROM goal_stages WHERE goal_id = ? AND stage = ?",
        )
        .bind(goal)
        .bind(stage)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(goal)
        .bind(stage)
        .bind(n)
        .bind(markdown)
        .bind(json.to_string())
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action: "proposed",
            from: Value::Null,
            to: json!({ "stage": stage, "n": n }),
        };
        ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        self.ledger.commit(tx).await?;
        Ok(n)
    }

    /// The latest stage of a kind: its number and JSON.
    async fn latest(&self, goal: &str, stage: &str) -> Result<Option<(i64, Value)>, AppError> {
        let row: Option<(i64, String)> = sqlx::query_as(
            "SELECT n, json FROM goal_stages WHERE goal_id = ? AND stage = ? ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .bind(stage)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(n, j)| (n, serde_json::from_str(&j).unwrap_or_default())))
    }

    /// The goal's corrections: its correction issues (each revised by its comments, the reader's later words), and
    /// the rows kept before corrections became issues.
    async fn corrections(&self, goal: &str) -> Result<Vec<GoalCorrection>, AppError> {
        let rows: Vec<(i64, String, String, String, bool)> = sqlx::query_as(
            "SELECT created_ms, replaces, text, '', 0 FROM goal_corrections WHERE goal_id = ? \
             UNION ALL SELECT i.created_ms, i.replaces, i.body, i.id, EXISTS (SELECT 1 FROM events e \
               WHERE e.subject = 'issue' AND e.subject_id = i.id AND e.action = 'accepted') FROM issues i \
             WHERE i.goal_id = ? AND i.type = 'correction' AND i.archived_ms IS NULL ORDER BY 1",
        )
        .bind(goal)
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        let mut corrections = vec![];
        for (created_ms, replaces, mut text, issue, accepted) in rows {
            let comments: Vec<(i64, String)> = sqlx::query_as(
                "SELECT at_ms, COALESCE(json_extract(to_json, '$.body'), '') FROM events \
                 WHERE subject = 'issue' AND subject_id = ? AND action = 'comment' ORDER BY at_ms, id",
            )
            .bind(&issue)
            .fetch_all(self.pool())
            .await?;
            for (at, body) in comments {
                text += &format!(
                    "\n\n**Comment, {}:**\n\n{}",
                    anvil_core::workbench::ms_iso(at),
                    body.trim()
                );
            }
            corrections.push(GoalCorrection {
                created_ms,
                replaces,
                html: anvil_core::markdown::render(&text, &Default::default(), 3),
                text,
                issue_id: issue,
                accepted,
                ..Default::default()
            });
        }
        Ok(corrections)
    }

    async fn accept_correction(&self, goal: &str, issue: &str, by: &Actor) -> Result<(), AppError> {
        let found = self
            .corrections(goal)
            .await?
            .into_iter()
            .find(|c| !issue.is_empty() && c.issue_id == issue);
        let Some(c) = found else {
            return Err(AppError::Invalid(format!(
                "No correction {issue} of this goal."
            )));
        };
        if c.accepted {
            return Ok(());
        }
        let mut tx = crate::begin(self.pool()).await?;
        let change = Change {
            subject: Subject::Issue,
            id: issue,
            action: "accepted",
            from: Value::Null,
            to: json!({ "goal": goal, "replaces": c.replaces }),
        };
        ledger::record(&mut tx, by, change).await?;
        self.ledger.commit(tx).await
    }

    /// The facts the reader last accepted for `goal`: `[{id, text, automated}]`, each worded as its accepted
    /// correction says when one replaces its text.
    async fn accepted_facts(&self, goal: &str) -> Result<Vec<Value>, AppError> {
        let corrected: Vec<GoalCorrection> = self
            .corrections(goal)
            .await?
            .into_iter()
            .filter(|c| c.accepted && !c.replaces.trim().is_empty())
            .collect();
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT json FROM goal_stages WHERE goal_id = ? AND stage = 'facts' \
             AND json_extract(json, '$.decision') IN ('approved', 'approved_with_feedback') ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        let Some(j) = rows
            .first()
            .and_then(|j| serde_json::from_str::<Value>(j).ok())
        else {
            return Ok(vec![]);
        };
        Ok(j["result"]["facts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["accepted"] == true && f["removed"] != true)
            .map(|f| {
                let text = f["text"].as_str().unwrap_or_default();
                let text = corrected
                    .iter()
                    .rfind(|c| c.replaces.trim() == text.trim())
                    .map_or(text, |c| c.text.as_str());
                json!({ "id": f["id"], "text": text, "automated": f["automated"] == true })
            })
            .collect())
    }

    fn put_up(
        &self,
        session: &str,
        goal: &str,
        kind: ProposalKind,
        n: i64,
        p: Proposal,
    ) -> Proposal {
        Proposal {
            session_id: session.to_owned(),
            goal_id: goal.to_owned(),
            kind: kind.as_str().to_owned(),
            n: n as i32,
            ..p
        }
    }

    /// `propose_interview`: questions `[{id, prompt, description?, options: [{id, label}], recommended: [id],
    /// multiple?}]`.
    async fn propose_interview(
        &self,
        session: &str,
        questions: &Value,
    ) -> Result<Proposal, AppError> {
        let goal = self.setup_goal(session).await?;
        let list = questions
            .as_array()
            .filter(|q| !q.is_empty())
            .ok_or_else(|| {
                AppError::Invalid(
                    "Send at least one question: [{id, prompt, options, recommended}].".into(),
                )
            })?;
        let mut md = String::from("# Interview\n");
        let mut ids = std::collections::HashSet::new();
        for (i, q) in list.iter().enumerate() {
            let prompt = q["prompt"].as_str().unwrap_or_default();
            let id = q["id"].as_str().unwrap_or_default();
            if id.is_empty() || prompt.is_empty() {
                return Err(AppError::Invalid(
                    "Each question needs an id and a prompt.".into(),
                ));
            }
            // The reader's panel keys questions and their options by id.
            if !ids.insert(id) {
                return Err(AppError::Invalid(format!(
                    "Question id {id:?} is used twice. Give each question its own id."
                )));
            }
            let mut options = std::collections::HashSet::new();
            for o in q["options"].as_array().into_iter().flatten() {
                let o = o["id"].as_str().unwrap_or_default();
                if o.is_empty() || !options.insert(o) {
                    return Err(AppError::Invalid(format!(
                        "Question {id:?}: each option needs its own id; {o:?} is missing or used twice."
                    )));
                }
            }
            // The reader can accept every question as is; past three, the agent says why the code can't answer it.
            let recommended: Vec<&str> = q["recommended"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if recommended.is_empty() || !recommended.iter().all(|r| options.contains(r)) {
                return Err(AppError::Invalid(format!(
                    "Question {id:?} needs a recommended answer: put the ids of the options you recommend in \
                     `recommended`."
                )));
            }
            let reason = q["reason"].as_str().unwrap_or_default().trim();
            if i >= INTERVIEW_LIMIT && reason.is_empty() {
                return Err(AppError::Invalid(format!(
                    "Question {id:?} is past the {INTERVIEW_LIMIT}-question limit: give it a `reason` saying why the \
                     code can't answer it, or drop it."
                )));
            }
            md += &format!("\n## {prompt}\n");
            if !reason.is_empty() {
                md += &format!("\n_Why ask: {reason}_\n");
            }
            if let Some(d) = q["description"].as_str() {
                md += &format!("\n{d}\n");
            }
            for o in q["options"].as_array().into_iter().flatten() {
                md += &format!("- {}\n", o["label"].as_str().unwrap_or_default());
            }
        }
        let proposal = json!({ "questions": list });
        let n = self
            .put_stage(
                session,
                &goal,
                "interview",
                &md,
                &json!({ "proposal": proposal }),
            )
            .await?;
        Ok(self.put_up(
            session,
            &goal,
            ProposalKind::Interview,
            n,
            Proposal {
                title: "Interview".into(),
                json: proposal.to_string(),
                ..Default::default()
            },
        ))
    }

    /// `propose_facts`: `[{id, text, automated}]`. A goal that continues another shows that one's facts beside them.
    async fn propose_facts(&self, session: &str, facts: &Value) -> Result<Proposal, AppError> {
        let goal = self.setup_goal(session).await?;
        let list = facts.as_array().filter(|f| !f.is_empty()).ok_or_else(|| {
            AppError::Invalid("Send at least one fact: [{id, text, automated}].".into())
        })?;
        let mut ids = std::collections::HashSet::new();
        let mut md = String::from("# Facts\n\n");
        for f in list {
            let (id, text) = (
                f["id"].as_str().unwrap_or_default().trim(),
                f["text"].as_str().unwrap_or_default().trim(),
            );
            if id.is_empty() || text.is_empty() || !ids.insert(id.to_owned()) {
                return Err(AppError::Invalid(
                    "Each fact needs its own id and a text: [{id, text, automated}].".into(),
                ));
            }
            md += &format!(
                "{id}. {text}{}\n",
                if f["automated"] == true {
                    ""
                } else {
                    " (manual)"
                }
            );
        }
        let continues: Option<String> =
            sqlx::query_scalar("SELECT continues_id FROM goals WHERE id = ?")
                .bind(&goal)
                .fetch_one(self.pool())
                .await?;
        let previous = match continues {
            Some(old) => self.accepted_facts(&old).await?,
            None => vec![],
        };
        let proposal = json!({ "facts": list, "previous": previous });
        let n = self
            .put_stage(
                session,
                &goal,
                "facts",
                &md,
                &json!({ "proposal": proposal }),
            )
            .await?;
        Ok(self.put_up(
            session,
            &goal,
            ProposalKind::Facts,
            n,
            Proposal {
                title: "Facts".into(),
                json: proposal.to_string(),
                ..Default::default()
            },
        ))
    }

    /// `propose_plan`: checked against the accepted facts first. A plan with issues is refused with all of them
    /// (`AppError::Invalid`) and never reaches the reader.
    async fn propose_plan(&self, session: &str, markdown: &str) -> Result<Proposal, AppError> {
        let goal = self.setup_goal(session).await?;
        if self.ahead(&goal).await? {
            return Err(AppError::Precondition(
                "This goal is set up ahead of its turn in the work queue: propose the interview and the facts only. \
                 Its plan is written at the issue's turn, in a new session."
                    .into(),
            ));
        }
        let facts = self.accepted_facts(&goal).await?;
        if facts.is_empty() {
            return Err(AppError::Invalid(
                "No facts are accepted yet: call propose_facts first, and propose the plan once the reader \
                 accepts them."
                    .into(),
            ));
        }
        if self
            .latest(&goal, "facts")
            .await?
            .is_some_and(|(_, j)| j.get("decision").is_none())
        {
            return Err(AppError::Precondition(
                "Your facts proposed again wait for a decision: propose the plan once they are decided.".into(),
            ));
        }
        let ids: Vec<String> = facts
            .iter()
            .filter_map(|f| f["id"].as_str().map(str::to_owned))
            .collect();
        let cwd: String = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
            .bind(&goal)
            .fetch_one(self.pool())
            .await?;
        let root = std::path::Path::new(&cwd);
        let mut missing = plan::missing_paths(markdown, |p| root.join(p).exists());
        let parsed = plan::parse(markdown, &ids);
        if let Ok(p) = &parsed
            && let Err(found) = self.lane_issues(&goal, p).await?
        {
            missing.extend(found);
        }
        let parsed = match (parsed, missing.is_empty()) {
            (Ok(parsed), true) => parsed,
            (parsed, _) => {
                let mut issues = parsed.err().unwrap_or_default();
                issues.extend(missing);
                issues.sort_by_key(|i| i.line);
                return Err(AppError::Invalid(format!(
                    "refused: the plan has {} issue(s). Fix every one and call propose_plan again.\n\n{}",
                    issues.len(),
                    plan::issues_text(&issues)
                )));
            }
        };
        let n = self
            .put_stage(
                session,
                &goal,
                "plan",
                markdown,
                &json!({ "proposal": { "markdown": markdown, "plan": parsed } }),
            )
            .await?;
        Ok(self.put_up(
            session,
            &goal,
            ProposalKind::Plan,
            n,
            Proposal {
                title: "Plan".into(),
                body: markdown.to_owned(),
                body_html: anvil_core::markdown::render(markdown, &Default::default(), 1),
                json: serde_json::to_string(&parsed).expect("serializes"),
                ..Default::default()
            },
        ))
    }

    /// The reader's decision on a setup session's waiting proposal: recorded with its stage, and sent to the agent.
    async fn decide(
        &self,
        session: &str,
        decision: Decision,
        feedback: &str,
        result: &str,
        conditions: &[String],
        by: &Actor,
    ) -> Result<(), AppError> {
        let w = word(decision).ok_or_else(|| AppError::Invalid("Choose a decision.".into()))?;
        let Some(p) = self.board.get(session).await?.filter(|p| {
            !matches!(
                ProposalKind::of(p),
                None | Some(ProposalKind::Issue | ProposalKind::Itsaplan)
            )
        }) else {
            return Err(AppError::Precondition(
                "No goal proposal is waiting in that session.".into(),
            ));
        };
        let kind = ProposalKind::of(&p);
        let approved = w.starts_with("approved");
        let conditions: Vec<String> = conditions.iter().map(|c| c.trim().to_owned()).collect();
        if conditions.iter().any(|c| c.is_empty()) {
            return Err(AppError::Invalid(
                "A condition is blank: write what the builder must meet, or leave it out.".into(),
            ));
        }
        if !conditions.is_empty() && (kind != Some(ProposalKind::Draft) || !approved) {
            return Err(AppError::Precondition(
                "Conditions apply only to an approved group plan (draft); reasons and comments stay in \
                 `feedback`."
                    .into(),
            ));
        }
        let result: Value = if result.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(result)
                .map_err(|e| AppError::Invalid(format!("The answer is not JSON: {e}")))?
        };
        let mut tx = crate::begin(self.pool()).await?;
        let old: Option<String> = sqlx::query_scalar(
            "SELECT json FROM goal_stages WHERE goal_id = ? AND stage = ? AND n = ?",
        )
        .bind(&p.goal_id)
        .bind(&p.kind)
        .bind(p.n)
        .fetch_optional(&mut *tx)
        .await?;
        let mut record: Value = old
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_else(|| json!({}));
        record["decision"] = json!(w);
        record["feedback"] = json!(feedback.trim());
        record["result"] = result;
        let mut draft_markdown = None;
        if kind == Some(ProposalKind::Draft) {
            record["conditions"] = json!(conditions);
            if approved {
                let n = record["proposal"]["group"].as_i64().unwrap_or_default();
                let raw = record["proposal"]["markdown"].as_str().unwrap_or_default();
                let after = record["proposal"]["steps"]
                    .as_array()
                    .map_or(0, |a| a.len()) as u32;
                draft_markdown = Some(format!(
                    "# Draft: group {n}\n\n{}",
                    plan::with_conditions(raw, n as u32, after, &conditions)
                ));
            }
        }
        match &draft_markdown {
            Some(md) => {
                sqlx::query(
                    "UPDATE goal_stages SET json = ?, markdown = ? WHERE goal_id = ? AND stage = ? AND n = ?",
                )
                .bind(record.to_string())
                .bind(md)
                .bind(&p.goal_id)
                .bind(&p.kind)
                .bind(p.n)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query(
                    "UPDATE goal_stages SET json = ? WHERE goal_id = ? AND stage = ? AND n = ?",
                )
                .bind(record.to_string())
                .bind(&p.goal_id)
                .bind(&p.kind)
                .bind(p.n)
                .execute(&mut *tx)
                .await?;
            }
        }
        let change = Change {
            subject: Subject::Goal,
            id: &p.goal_id,
            action: "decided",
            from: json!({ "stage": p.kind, "n": p.n }),
            to: json!({ "decision": w, "feedback": feedback.trim(), "conditions": conditions }),
        };
        ledger::record(&mut tx, by, change).await?;
        if kind == Some(ProposalKind::Draft) && approved {
            approve_steps(&mut tx, &p.goal_id, &record["proposal"], &conditions).await?;
        }
        if ProposalKind::of(&p) == Some(ProposalKind::Verify) && w.starts_with("approved") {
            approve_verify(&mut tx, &p.goal_id, &record["proposal"], by).await?;
        }
        self.ledger.commit(tx).await?;
        let answer = Answer::Decided {
            decision,
            feedback: feedback.trim().to_owned(),
            json: record["result"].to_string(),
        };
        if !self.board.answer(session, p.n, answer).await? {
            return Err(AppError::Precondition(
                "No goal proposal is waiting in that session.".into(),
            ));
        }
        if ProposalKind::of(&p) == Some(ProposalKind::Facts) && w.starts_with("approved") {
            self.accept_ahead(session, &p.goal_id, by).await?;
        }
        // A group's approved plan goes to the session that builds it.
        if kind == Some(ProposalKind::Draft) && approved {
            let group = record["proposal"]["group"].as_i64().unwrap_or_default();
            let markdown = record["proposal"]["markdown"].as_str().unwrap_or_default();
            self.start_act(session, &p.goal_id, group, markdown, &conditions)
                .await?;
        }
        // The reader decides the plan and the pull request, nothing in between: a setup is done once its plan is
        // approved, with no Close. A repository session goes on; a setup session has nothing left to do, so it ends.
        if ProposalKind::of(&p) == Some(ProposalKind::Plan) && w.starts_with("approved") {
            let purpose = self.terminals.purpose_state(session).await?;
            match purpose.map(|(p, _)| p) {
                Some(Purpose::Repo) => self.close_setup(session).await?,
                Some(Purpose::Setup) => {
                    self.close_setup(session).await?;
                    self.terminals.end(session, "closed").await?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Close on a setup session: the approved plan's groups and steps are stored and the goal is ready.
    async fn close_setup(&self, session: &str) -> Result<(), AppError> {
        let goal = self.setup_goal(session).await?;
        let approved = self.latest(&goal, "plan").await?.filter(|(_, j)| {
            matches!(
                j["decision"].as_str(),
                Some("approved" | "approved_with_feedback")
            )
        });
        let Some((_, record)) = approved else {
            return Err(AppError::Precondition(
                "Approve the plan before closing.".into(),
            ));
        };
        let parsed: Plan =
            serde_json::from_value(record["proposal"]["plan"].clone()).map_err(|e| {
                AppError::Precondition(format!("The approved plan could not be read: {e}"))
            })?;
        // Checked again: the lane, or another issue's goal, may have changed since the plan was proposed.
        let lane_issues = self.lane_issues(&goal, &parsed).await?.map_err(|found| {
            AppError::Precondition(format!(
                "The plan's Issues lines no longer fit the lane: propose the plan again.\n\n{}",
                plan::issues_text(&found)
            ))
        })?;
        let mut tx = crate::begin(self.pool()).await?;
        for (n, issue) in &lane_issues {
            sqlx::query(
                "INSERT INTO goal_group_issues (goal_id, group_n, issue_id) VALUES (?, ?, ?)",
            )
            .bind(&goal)
            .bind(n)
            .bind(issue)
            .execute(&mut *tx)
            .await?;
        }
        for g in &parsed.groups {
            sqlx::query("INSERT INTO goal_groups (goal_id, n, title, summary) VALUES (?, ?, ?, ?)")
                .bind(&goal)
                .bind(g.n)
                .bind(&g.title)
                .bind(&g.summary)
                .execute(&mut *tx)
                .await?;
            for s in &g.steps {
                sqlx::query(
                    "INSERT INTO goal_steps (goal_id, group_n, id, text, verify) VALUES (?, ?, ?, ?, ?)",
                )
                .bind(&goal)
                .bind(g.n)
                .bind(&s.id)
                .bind(&s.text)
                .bind(&s.verify)
                .execute(&mut *tx)
                .await?;
            }
        }
        let md: String = parsed
            .groups
            .iter()
            .map(|g| format!("{}. {} ({} steps)\n", g.n, g.title, g.steps.len()))
            .collect();
        sqlx::query(
            "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES (?, 'groups', 1, ?, ?, ?)",
        )
        .bind(&goal)
        .bind(format!("# Groups\n\n{md}"))
        .bind(serde_json::to_string(&parsed).expect("serializes"))
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE goals SET progress = 'ready', updated_ms = ? WHERE id = ?")
            .bind(now_ms())
            .bind(&goal)
            .execute(&mut *tx)
            .await?;
        self.mirror_plan(&mut tx, &goal, &record, &parsed).await?;
        let change = Change {
            subject: Subject::Goal,
            id: &goal,
            action: "progress",
            from: json!({ "progress": "setup" }),
            to: json!({ "progress": "ready", "groups": parsed.groups.len() }),
        };
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await
    }

    /// A goal on an itsaplan issue publishes its approved plan there: the facts and plan as one doc linked to the
    /// issue, the issue moved to the project's first started column, and a subtask per group with its steps as a
    /// checklist. Queued only; the outbox sends them.
    async fn mirror_plan(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        record: &Value,
        plan: &Plan,
    ) -> Result<(), AppError> {
        let title: String = sqlx::query_scalar("SELECT title FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(&mut **tx)
            .await?;
        let facts: String = self
            .accepted_facts(goal)
            .await?
            .iter()
            .map(|f| format!("- {}\n", f["text"].as_str().unwrap_or_default()))
            .collect();
        let base = format!(
            "## Facts\n\n{facts}\n{}",
            record["proposal"]["markdown"].as_str().unwrap_or_default()
        );
        let mirror = crate::itsaplan::mirror::enqueue;
        mirror(
            tx,
            goal,
            "doc",
            json!({ "title": format!("Goal: {title}"), "base": base }),
        )
        .await?;
        mirror(tx, goal, "move_started", json!({})).await?;
        for g in &plan.groups {
            let steps: Vec<Value> = g
                .steps
                .iter()
                .map(|s| json!({ "id": s.id, "text": s.text }))
                .collect();
            let group =
                json!({ "n": g.n, "title": format!("{}: {}", g.n, g.title), "summary": g.summary });
            mirror(tx, goal, "subtask", group).await?;
            mirror(tx, goal, "checklist", json!({ "n": g.n, "steps": steps })).await?;
        }
        Ok(())
    }

    /// Cancel on a setup session: the goal stays, "setup cancelled"; its issue can be set up again. An issue this setup
    /// moved to in progress is open again, as after a failed setup (`setup_failed`).
    async fn cancel_setup(&self, session: &str) -> Result<(), AppError> {
        // The row first: the session has ended, so a Cancel that failed after it could not be tried again.
        let mut tx = crate::begin(self.pool()).await?;
        // An ahead goal waiting with its facts accepted is cancelled too, when its issue leaves the queue.
        let ids: Vec<(String, Option<String>, String)> = sqlx::query_as(
            "SELECT id, issue_id, progress FROM goals WHERE session_id = ? AND progress IN (?, ?)",
        )
        .bind(session)
        .bind(Progress::Setup.as_str())
        .bind(Progress::FactsAccepted.as_str())
        .fetch_all(&mut *tx)
        .await?;
        for (id, issue_id, from) in &ids {
            // A lane's goal moved no issue.
            if let Some(issue_id) = issue_id {
                reopen_setup_issue(&mut tx, id, issue_id).await?;
            }
            sqlx::query(
                "UPDATE goals SET progress = 'setup_cancelled', updated_ms = ? WHERE id = ?",
            )
            .bind(now_ms())
            .bind(id)
            .execute(&mut *tx)
            .await?;
            let change = Change {
                subject: Subject::Goal,
                id,
                action: "progress",
                from: json!({ "progress": from }),
                to: json!({ "progress": "setup_cancelled" }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        self.ledger.commit(tx).await?;
        self.board.withdraw(session).await;
        Ok(())
    }

    /// Ends every unfinished goal whose issue was closed: a goal never outlives its issue's close. Nothing is carried
    /// forward and no goal itsaplan writes are queued (the close already owns the itsaplan move). The ending task runs
    /// off the actor loop (a cancelled group's finish wait must not hold it) and reports back once done.
    async fn end_closed_issue_goals(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT id, issue_id, COALESCE(session_id, ''), progress FROM goals \
             WHERE issue_id IS NOT NULL AND progress IN (?, ?, ?, ?, ?)",
        )
        .bind(Progress::Setup.as_str())
        .bind(Progress::SetupFailed.as_str())
        .bind(Progress::SetupCancelled.as_str())
        .bind(Progress::FactsAccepted.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_all(self.pool())
        .await?;
        for (id, issue_id, session, from) in rows {
            // An issue that can't be read is tried again on the next pass.
            let Ok(got) = self.issues.get(&issue_id).await else {
                continue;
            };
            if got
                .issue
                .as_option()
                .map(|i| i.state.as_str())
                .and_then(IssueState::parse)
                != Some(IssueState::Closed)
            {
                continue;
            }
            let Some(from) = Progress::parse(&from) else {
                continue;
            };
            // A start, verify or close under way is waited out: the next pass ends the goal.
            if self.ending.contains(&id) || self.busy_unstoppable(&id) {
                continue;
            }
            self.ending.insert(id.clone());
            let reason = closed_issue_reason(&got);
            let stop = self.stops.get(&id).cloned();
            let job = ClosedEndJob {
                id: id.clone(),
                issue_id,
                session,
                from,
                reason,
                pool: self.pool.clone(),
                forges: self.forges.clone(),
                ledger: self.ledger.clone(),
                board: self.board.clone(),
                terminals: self.terminals.clone(),
                issues: self.issues.clone(),
                inbox: self.inbox.clone(),
                pr: self.pr.clone(),
                local_checks: self.local_checks.clone(),
                data: self.data_dir(),
                wait_active: stop.is_some(),
                stop,
            };
            let task = tokio::spawn(run_closed_issue_goal_job(job));
            let goal = id.clone();
            me.monitor(task, move |got| {
                let error = match got {
                    Ok(Ok(())) => String::new(),
                    Ok(Err(e)) => format!("{e:?}"),
                    Err(e) => format!("{e}"),
                };
                work::Info::ClosedGoal {
                    goal: goal.clone(),
                    error,
                }
            });
        }
        Ok(())
    }

    /// `goal` is busy with work its ending can't stop: a start, a verify or a close (only finish_group and run_tests
    /// have a Stop).
    fn busy_unstoppable(&self, goal: &str) -> bool {
        self.busy.contains(goal) && !self.stops.contains_key(goal)
    }

    /// A goal being ended takes no new work: what started now would outlive the end (a running group, a PR).
    fn refuse_ending(&self, goal: &str) -> Result<(), AppError> {
        if self.ending.contains(goal) {
            return Err(AppError::Precondition("This goal is being ended.".into()));
        }
        Ok(())
    }

    /// The job that ends `id` (any unfinished goal), gathered here so its slow cancellation runs off the actor loop.
    fn end_job(&self, id: &str, reason: &str, actor: &Actor) -> EndJob {
        let stop = self.stops.get(id).cloned();
        EndJob {
            id: id.to_owned(),
            reason: reason.to_owned(),
            actor: actor.clone(),
            pool: self.pool.clone(),
            forges: self.forges.clone(),
            ledger: self.ledger.clone(),
            board: self.board.clone(),
            terminals: self.terminals.clone(),
            inbox: self.inbox.clone(),
            pr: self.pr.clone(),
            local_checks: self.local_checks.clone(),
            data: self.data_dir(),
            wait_active: stop.is_some(),
            stop,
        }
    }

    /// Continue as new goal: setup seeded with the issue, what the old goal finished and carried, its deviations,
    /// corrections and reason, and its facts with their ids.
    /// The new goal and its session's id, or with a `driver`, the new goal and its setup's brief.
    async fn continue_from(
        &self,
        id: &str,
        kind: &str,
        driver: Option<&str>,
    ) -> Result<(Goal, String), AppError> {
        let old = self.get(id).await?;
        let g = old.goal.as_option().cloned().unwrap_or_default();
        if !matches!(
            Progress::parse(&g.progress),
            Some(Progress::Ended | Progress::Done)
        ) {
            return Err(AppError::Precondition(
                "Only an ended or done goal can be continued.".into(),
            ));
        }
        let owner = self.row(id).await?.owner;
        let Owner::Issue(issue_id) = &owner else {
            return Err(AppError::Precondition(LANE_NEXT.into()));
        };
        let got = self.issues.get(issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        let mut prompt = format!(
            "Use the goal-setup skill. Set up a goal that continues the goal \"{}\" ({}{}).\n\n# The issue: {} ({}; \
             issue_history reads its whole record)\n\n{}{}\n",
            g.title,
            g.progress,
            if g.ended_reason.is_empty() {
                String::new()
            } else {
                format!(": {}", g.ended_reason)
            },
            issue.title,
            g.issue_id,
            issue.body.trim(),
            crate::local::issues::comments(&got.events)
        );
        let list = |state: &str| -> String {
            old.groups
                .iter()
                .filter(|x| x.state == state)
                .map(|x| {
                    let pr = if x.pr_url.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", x.pr_url)
                    };
                    format!("- Group {}: {}{pr}\n", x.n, x.title)
                })
                .collect()
        };
        let (done, carried) = (list("done"), list("carried"));
        if !done.is_empty() {
            prompt += &format!("\n## Finished groups\n\n{done}");
        }
        if !carried.is_empty() {
            prompt += &format!("\n## Groups carried forward\n\n{carried}");
        }
        if !old.deviations.is_empty() {
            prompt += "\n## Deviations\n\n";
            for d in &old.deviations {
                prompt += &format!("- Group {}: {}\n", d.group_n, d.text);
            }
        }
        if !old.corrections.is_empty() {
            prompt += "\n## Corrections\n\n";
            for c in &old.corrections {
                prompt += &format!("- {}\n", c.text);
            }
        }
        let facts = self.accepted_facts(id).await?;
        if !facts.is_empty() {
            prompt += "\n## The old goal's facts\n\nKeep the id of a fact you keep or change; give new facts new ids.\n\n";
            for f in &facts {
                prompt += &format!(
                    "- {}: {}\n",
                    f["id"].as_str().unwrap_or_default(),
                    f["text"].as_str().unwrap_or_default()
                );
            }
        }
        let setup = match driver {
            Some(session) => Setup::Driver { kind, session },
            None => Setup::Start {
                kind,
                model: "",
                prompt: &prompt,
            },
        };
        let (goal, session) = self
            .create(&owner, Some(id), &g.slug, &g.title, &g.cwd, setup)
            .await?;
        Ok(match driver {
            Some(_) => (goal, prompt),
            None => (goal, session),
        })
    }

    /// The reader's correction, kept as a correction issue of the goal (goals/workflow-in-app): the plan's text is
    /// never edited.
    async fn add_correction(&self, id: &str, text: &str, replaces: &str) -> Result<(), AppError> {
        let goal = self.row(id).await?;
        let text = text.trim();
        if text.is_empty() {
            return Err(AppError::Invalid("Write the correction.".into()));
        }
        let title: String = text
            .lines()
            .next()
            .unwrap_or(text)
            .chars()
            .take(80)
            .collect();
        let new = crate::local::issues::NewIssue {
            actor: Actor::Reader,
            session: String::new(),
            kind: String::new(),
            cwd: goal.cwd,
            r#type: "correction".into(),
            title,
            body: text.to_owned(),
            goal: id.to_owned(),
            replaces: replaces.to_owned(),
        };
        self.issues.create(new).await.map(|_| ())
    }

    /// Every goal, newest first.
    async fn list(&self) -> Result<Vec<Goal>, AppError> {
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM goals WHERE progress != 'setup_failed' ORDER BY created_ms DESC"
        ))
        .fetch_all(self.pool())
        .await?;
        let mut out = vec![];
        let now = crate::local::spans::now_ms();
        for r in rows {
            let mut goal = self.goal_of(r).await?;
            let stats =
                crate::local::spans::goal_stats(self.pool(), &goal.id, goal.created_ms, now)
                    .await?;
            goal.stats = Some(crate::local::issues::stats_proto(stats)).into();
            out.push(goal);
        }
        Ok(out)
    }

    /// The goal, its stages (rendered), groups with steps, corrections, deviations, and the export.
    async fn get(&self, id: &str) -> Result<GetGoalResponse, AppError> {
        let mut goal = self.goal(id).await?;
        // The single stall state lives on each terminal session; this actor asks its handle's snapshot (never the
        // terminals table) and pairs a group's active review session with its stall.
        let blocks = self.terminals.watch().borrow().clone();
        let stall_by_session: HashMap<String, i64> = blocks
            .sessions
            .iter()
            .filter(|s| s.stall_since_ms > 0)
            .map(|s| (s.id.clone(), s.stall_since_ms))
            .collect();
        goal.stall_since_ms = stall_by_session.get(&goal.session_id).copied().unwrap_or(0);
        if goal.stall_since_ms == 0 {
            let describe: Option<String> = sqlx::query_scalar(
                "SELECT session_id FROM describe_sessions WHERE goal_id = ? AND written_ms IS NULL \
                 AND ended_ms IS NULL ORDER BY started_ms DESC LIMIT 1",
            )
            .bind(id)
            .fetch_optional(self.pool())
            .await?;
            goal.stall_since_ms = describe
                .and_then(|s| stall_by_session.get(&s).copied())
                .unwrap_or(0);
        }
        let plan_session_by_group: HashMap<(String, i64), String> = sqlx::query_as::<
            _,
            (String, i64, String),
        >(
            "SELECT goal_id, n, plan_session_id FROM goal_groups WHERE goal_id = ? AND plan_session_id != ''",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(|(g, n, session)| ((g, n), session))
        .collect();
        let review_session_by_group: HashMap<(String, i64), String> = {
            let rows: Vec<(String, i64, String)> = sqlx::query_as(
                "SELECT goal_id, n, session_id FROM review_sessions \
                 WHERE goal_id = ? AND recorded_ms IS NULL ORDER BY started_ms DESC",
            )
            .bind(id)
            .fetch_all(self.pool())
            .await?;
            let mut map = HashMap::new();
            for (g, n, s) in rows {
                map.entry((g, n)).or_insert(s);
            }
            map
        };
        let active_review_by_group: HashMap<(String, i64), String> = {
            let rows: Vec<(String, i64, String)> = sqlx::query_as(
                "SELECT goal_id, n, session_id FROM review_sessions \
                 WHERE goal_id = ? AND recorded_ms IS NULL AND failed_ms IS NULL AND failure IS NULL \
                 ORDER BY started_ms DESC",
            )
            .bind(id)
            .fetch_all(self.pool())
            .await?;
            let mut map = HashMap::new();
            for (g, n, s) in rows {
                if self.terminals.purpose_live(&s).await? {
                    map.entry((g, n)).or_insert(s);
                }
            }
            map
        };
        let stages: Vec<(String, i64, String, String, i64)> = sqlx::query_as(
            "SELECT stage, n, markdown, json, created_ms FROM goal_stages WHERE goal_id = ? ORDER BY created_ms, n",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let stages: Vec<GoalStage> = stages
            .into_iter()
            .map(|(stage, n, markdown, json, created_ms)| {
                let markdown = markdown + &decided(&json);
                (stage, n, markdown, json, created_ms)
            })
            .map(|(stage, n, markdown, json, created_ms)| GoalStage {
                html: anvil_core::markdown::render(&markdown, &Default::default(), 2),
                stage,
                n: n as i32,
                markdown,
                json,
                created_ms,
                ..Default::default()
            })
            .collect();
        type GroupRow = (
            i64,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            bool,
        );
        let groups: Vec<GroupRow> = sqlx::query_as(
            "SELECT n, title, summary, state, pr_url, session_id, branch, patch_path, notes, done_by, \
             finishing, finished_head, base_fails, skips, verifying, pr_number IS NOT NULL FROM goal_groups \
             WHERE goal_id = ? ORDER BY n",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let steps: Vec<StepRow> = sqlx::query_as(
            "SELECT group_n, id, text, verify, done_ms, output, ticked_reason, ticked_by, ticked_command FROM goal_steps WHERE goal_id = ? \
             AND replaced_ms IS NULL ORDER BY group_n, CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let states: Vec<(i64, String)> = groups.iter().map(|g| (g.0, g.3.clone())).collect();
        let groups = groups
            .into_iter()
            .map(
                |(
                    n,
                    title,
                    summary,
                    state,
                    pr_url,
                    session,
                    branch,
                    patch,
                    notes,
                    done_by,
                    finishing,
                    head,
                    fails,
                    skips,
                    verifying,
                    pr_open,
                )| {
                    let (finishing, finished, skippable, skips) =
                        group::finish::shown((finishing, head, fails, skips));
                    let group_session = session.as_deref().unwrap_or_default().to_owned();
                    let review_stall = review_session_by_group
                        .get(&(id.to_owned(), n))
                        .and_then(|s| stall_by_session.get(s))
                        .copied()
                        .unwrap_or(0);
                    let (stall_since_ms, stall_review) = if review_stall > 0 {
                        (review_stall, true)
                    } else {
                        let group_stall =
                            stall_by_session.get(&group_session).copied().unwrap_or(0);
                        let plan_stall = plan_session_by_group
                            .get(&(id.to_owned(), n))
                            .and_then(|s| stall_by_session.get(s))
                            .copied()
                            .unwrap_or(0);
                        (group_stall.max(plan_stall), false)
                    };
                    GoalGroup {
                        verifying,
                        pr_open,
                        stall_since_ms,
                        stall_review,
                        review_active: active_review_by_group.contains_key(&(id.to_owned(), n)),
                        finishing,
                        finished,
                        skippable,
                        skips,
                        locked: group::locked(Progress::parse(&goal.progress), &states, n),
                        n: n as i32,
                        title,
                        summary,
                        state,
                        pr_url,
                        session_id: session.unwrap_or_default(),
                        branch,
                        patch_path: patch,
                        notes,
                        done_by,
                        steps: steps
                            .iter()
                            .filter(|s| s.0 == n)
                            .map(|s| GoalStep {
                                id: s.1.clone(),
                                text: s.2.clone(),
                                manual: s.3.is_none(),
                                verify: s.3.clone().unwrap_or_default(),
                                done_ms: s.4.unwrap_or_default(),
                                output: s.5.clone(),
                                ticked_reason: s.6.clone(),
                                ticked_by: s.7.clone(),
                                ticked_command: s.8.clone(),
                                ..Default::default()
                            })
                            .collect(),
                        ..Default::default()
                    }
                },
            )
            .collect();
        let corrections = self.corrections(id).await?;
        let deviations: Vec<(i64, String, i64)> = sqlx::query_as(
            "SELECT group_n, text, created_ms FROM goal_deviations WHERE goal_id = ? ORDER BY created_ms",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let deviations = deviations
            .into_iter()
            .map(|(group_n, text, created_ms)| GoalDeviation {
                group_n: group_n as i32,
                text,
                created_ms,
                ..Default::default()
            })
            .collect();
        // The watcher's events (local/notify.rs), one sentence each.
        let events: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT at_ms, action, to_json FROM events WHERE subject = 'goal' AND subject_id = ? \
             AND action IN ('pr_event', 'nudge') ORDER BY id",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let history = events
            .into_iter()
            .filter_map(|(at_ms, action, to)| {
                let e: Value = serde_json::from_str(&to).ok()?;
                Some(GoalHistoryLine {
                    at_ms,
                    group_n: e["group"].as_i64().unwrap_or_default() as i32,
                    text: if action == "nudge" {
                        nudge_line(&e)
                    } else {
                        history_line(&e)
                    },
                    ..Default::default()
                })
            })
            .collect();
        let mut got = GetGoalResponse {
            goal: Some(goal).into(),
            stages,
            groups,
            corrections,
            deviations,
            history,
            itsaplan: crate::itsaplan::mirror::state(self.pool(), id)
                .await?
                .into(),
            covers: sqlx::query_as::<_, (String, String, Option<String>)>(
                "SELECT i.id, i.title, i.state FROM goal_covers c JOIN issues i ON i.id = c.issue_id \
                 WHERE c.goal_id = ? ORDER BY i.title",
            )
            .bind(id)
            .fetch_all(self.pool())
            .await?
            .into_iter()
            .map(|(id, title, state)| crate::proto::anvil::v1::CoveredIssue {
                id,
                title,
                state: state.unwrap_or_default(),
                ..Default::default()
            })
            .collect(),
            ..Default::default()
        };
        let created = got.goal.as_option().map_or(0, |g| g.created_ms);
        let now = crate::local::spans::now_ms();
        let stats = crate::local::spans::goal_stats(self.pool(), id, created, now).await?;
        got.stats = Some(crate::local::issues::stats_proto(stats)).into();
        // The stage bars: an open stage counts up to now only while its setup or group is still under way.
        let derived = self.derive(id, created).await?;
        let in_setup = got.goal.as_option().is_some_and(|g| {
            matches!(
                Progress::parse(&g.progress),
                Some(Progress::Setup | Progress::FactsAccepted)
            )
        });
        got.setup_stats = Some(timings::setup_stats(
            &derived.setup,
            in_setup.then_some(now),
        ))
        .into();
        got.proposals = derived
            .proposals
            .iter()
            .map(timings::proposal_proto)
            .collect();
        for g in &mut got.groups {
            let Some(t) = derived.groups.iter().find(|t| t.n == i64::from(g.n)) else {
                continue;
            };
            let live = !matches!(g.state.as_str(), "done" | "carried");
            g.stats = Some(t.stats(live.then_some(now))).into();
            g.counts = Some(t.counts()).into();
        }
        got.markdown = export(&got);
        Ok(got)
    }
}

/// A nudge event as the goal page's history says it.
fn nudge_line(e: &Value) -> String {
    format!(
        "nudged: owes {} ({} of {})",
        e["owed"].as_str().unwrap_or_default(),
        e["count"].as_u64().unwrap_or_default(),
        e["of"].as_u64().unwrap_or(2)
    )
}

/// A watcher event as the goal page's history says it.
fn history_line(e: &Value) -> String {
    let pr = e["pr"].as_i64().unwrap_or_default();
    let text = |k: &str| e[k].as_str().unwrap_or_default().to_owned();
    let ci = |what: &str| match (text("result").as_str(), text("check")) {
        ("failed", check) if !check.is_empty() => format!("{what} failed on #{pr}: {check}"),
        (result, _) => format!("{what} {result} on #{pr}"),
    };
    match text("kind").as_str() {
        "ci" => ci("CI"),
        "rerun" => ci("CI rerun"),
        "review" => format!("AI review of #{pr} finished"),
        "merged" => format!("#{pr} merged"),
        "closed" => format!("#{pr} closed without merging"),
        other => format!("#{pr}: {other}"),
    }
}

/// The goal as one markdown document: its state, groups and steps, corrections, deviations, then each stage.
pub fn export(got: &GetGoalResponse) -> String {
    let g = got.goal.as_option().cloned().unwrap_or_default();
    let mut out = format!(
        "# Goal: {}\n\nProgress: {}\n",
        g.title,
        g.progress.replace('_', " ")
    );
    if !g.ended_reason.is_empty() {
        out += &format!("Ended: {}\n", g.ended_reason);
    }
    if !got.groups.is_empty() {
        out += "\n## Groups\n";
        for x in &got.groups {
            out += &format!(
                "\n### Group {}: {} ({})\n\n",
                x.n,
                x.title,
                x.state.replace('_', " ")
            );
            if !x.summary.is_empty() {
                out += &format!("{}\n\n", x.summary);
            }
            if !x.pr_url.is_empty() {
                out += &format!("PR: {}\n\n", x.pr_url);
            }
            for s in &x.steps {
                let check = if s.manual {
                    "manual".to_owned()
                } else {
                    format!("`{}`", s.verify)
                };
                out += &format!(
                    "- [{}] {} — verify: {check}\n",
                    if s.done_ms > 0 { "x" } else { " " },
                    s.text
                );
            }
            if !x.notes.is_empty() {
                out += &format!("\nNotes: {}\n", x.notes);
            }
        }
    }
    if !got.corrections.is_empty() {
        out += "\n## Corrections\n\n";
        for c in &got.corrections {
            let date = chrono::DateTime::from_timestamp_millis(c.created_ms)
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            out += &format!("- {date}: {}", c.text);
            if !c.replaces.is_empty() {
                out += &format!(" (replaces: \"{}\")", c.replaces);
            }
            out += "\n";
        }
    }
    if !got.deviations.is_empty() {
        out += "\n## Deviations\n\n";
        for d in &got.deviations {
            out += &format!("- Group {}: {}\n", d.group_n, d.text);
        }
    }
    for s in &got.stages {
        let j: Value = serde_json::from_str(&s.json).unwrap_or_default();
        let decision = j["decision"]
            .as_str()
            .unwrap_or("not decided")
            .replace('_', " ");
        out += &format!(
            "\n## {} {}: {decision}\n\n{}\n",
            s.stage,
            s.n,
            s.markdown.trim()
        );
        if let Some(f) = j["feedback"].as_str().filter(|f| !f.trim().is_empty()) {
            out += &format!("\n### Feedback\n\n{}\n", f.trim());
        }
    }
    out
}

/// The tool's answer to the agent for a goal proposal of `kind`, in the words the skill expects.
pub fn reply(kind: ProposalKind, answer: &Answer) -> String {
    let Answer::Decided {
        decision,
        feedback,
        json,
    } = answer
    else {
        return "cancelled: the proposal was withdrawn without a decision. Stop here.".into();
    };
    let result: Value = serde_json::from_str(json).unwrap_or_default();
    let with_feedback = |head: String| {
        if feedback.is_empty() {
            head
        } else {
            format!("{head}\n\n# Feedback\n\n{feedback}")
        }
    };
    match (kind, *decision) {
        (ProposalKind::Interview, _) => with_feedback(format!(
            "answered: the reader's answers. Act on every one, notes included.\n{}",
            interview_answers(&result)
        )),
        (ProposalKind::Facts, Decision::DECISION_APPROVE | Decision::DECISION_APPROVE_WITH_FEEDBACK) => {
            let mut out = String::from(
                "accepted: the reader accepted these facts (edits included). Name them by id in the plan's \
                 Facts lines; every fact must be in a group.\n\n",
            );
            for f in result["facts"].as_array().into_iter().flatten() {
                if f["accepted"] == true && f["removed"] != true {
                    out += &format!(
                        "- {}: {}{}\n",
                        f["id"].as_str().unwrap_or_default(),
                        f["text"].as_str().unwrap_or_default(),
                        if f["automated"] == true { " (automated check)" } else { " (manual check)" }
                    );
                }
            }
            with_feedback(out)
        }
        (ProposalKind::Facts, _) => with_feedback(
            "revise: the reader commented on the facts. Revise them with the feedback and call propose_facts \
             again."
                .into(),
        ),
        (ProposalKind::Draft, Decision::DECISION_APPROVE | Decision::DECISION_APPROVE_WITH_FEEDBACK) => with_feedback(
            "approved: your plan's steps are the group's steps now, and Anvil hands the plan to the session that \
             builds it. Your work is done: this session ends."
                .into(),
        ),
        (ProposalKind::Draft, _) => with_feedback(
            "denied: revise the plan with the reader's feedback and call propose_steps again. Change nothing until \
             it's approved."
                .into(),
        ),
        (ProposalKind::Verify, Decision::DECISION_APPROVE | Decision::DECISION_APPROVE_WITH_FEEDBACK) => with_feedback(
            "approved: the step's verify is the corrected command now. Call complete_step for it: Anvil runs the \
             new command."
                .into(),
        ),
        (ProposalKind::Verify, _) => with_feedback(
            "denied: the step keeps its approved verify. Make that one pass, or propose a correction again with the \
             feedback."
                .into(),
        ),
        (ProposalKind::Plan, Decision::DECISION_APPROVE) => {
            "approved: the reader approved the plan. In a repository session the goal is ready now: go on with \
             group_start. In a setup session Anvil started, you're done: Anvil stored the plan and ends this session."
                .into()
        }
        (ProposalKind::Plan, Decision::DECISION_APPROVE_WITH_FEEDBACK) => with_feedback(
            "approved with feedback: the reader approved the plan; their feedback is kept with it. Stop here; do \
             not propose again."
                .into(),
        ),
        _ => with_feedback(
            "denied: the reader denied this plan. Revise it with their feedback, then call propose_plan again."
                .into(),
        ),
    }
}

/// What the decision on a stage settled, below its proposal on the goal page: an interview's answers and the
/// decider's feedback. Empty while it waits.
fn decided(json: &str) -> String {
    let record: Value = serde_json::from_str(json).unwrap_or_default();
    let mut out = String::new();
    let answers = interview_answers(&record["result"]);
    if !answers.is_empty() {
        out += &format!("\n\n---\n\n# The answers\n{answers}");
    }
    if let Some(f) = record["feedback"].as_str().filter(|f| !f.trim().is_empty()) {
        out += &format!("\n\n---\n\n# Feedback\n\n{}\n", f.trim());
    }
    out
}

/// An interview's answers as the agent reads them: each question, its answer (or "(skipped)") and its note.
fn interview_answers(result: &Value) -> String {
    let mut out = String::new();
    for a in result["answers"].as_array().into_iter().flatten() {
        out += &format!(
            "\n## {}\n\n{}\n",
            a["prompt"].as_str().unwrap_or_default(),
            a["answer"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("(skipped)")
        );
        if let Some(n) = a["note"].as_str().filter(|n| !n.trim().is_empty()) {
            out += &format!("\nNote: {}\n", n.trim());
        }
    }
    out
}

/// The handles ending a goal uses: gathered off the GoalsServer so the slow cancellation (which may wait for a
/// stopped finish_group to let go) runs off its loop.
struct EndJob {
    id: String,
    reason: String,
    actor: Actor,
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    board: Board,
    terminals: Terminals,
    inbox: crate::local::inbox::Inbox,
    pr: Handle<crate::review::pr::PrActor>,
    local_checks: Handle<crate::local::checks::LocalChecks>,
    data: PathBuf,
    wait_active: bool,
    stop: Option<tokio::sync::watch::Sender<bool>>,
}

/// A goal whose issue closed, to end off the actor loop.
struct ClosedEndJob {
    id: String,
    issue_id: String,
    session: String,
    from: Progress,
    reason: String,
    pool: SqlitePool,
    forges: Handle<Forges>,
    ledger: Ledger,
    board: Board,
    terminals: Terminals,
    issues: Issues,
    inbox: crate::local::inbox::Inbox,
    pr: Handle<crate::review::pr::PrActor>,
    local_checks: Handle<crate::local::checks::LocalChecks>,
    data: PathBuf,
    wait_active: bool,
    stop: Option<tokio::sync::watch::Sender<bool>>,
}

/// Ends a live setup session (never a repository's own session): its goal is over.
async fn end_live_setup_session(terminals: &Terminals, session: &str) -> Result<(), AppError> {
    if session.is_empty() {
        return Ok(());
    }
    if let Some((purpose, state)) = terminals.purpose_session_state(session).await?
        && purpose == Purpose::Setup
        && state.live()
    {
        terminals.end(session, "cancelled").await?;
    }
    Ok(())
}

/// Ends any unfinished goal off the actor loop: a live setup is stopped and cleaned up as Cancel setup; running
/// groups are cancelled (their problems logged, never failing the end); a ready goal's groups not done are carried
/// forward and its itsaplan subtasks are cancelled; a closed group's kept worktree goes.
async fn run_end_job(j: EndJob) -> Result<Goal, AppError> {
    let r = row_by_id(&j.pool, &j.id).await?;
    let Some(progress) = Progress::parse(&r.progress).filter(|p| p.unfinished()) else {
        return Err(AppError::Precondition(
            "Only a goal that is set up and not finished can be ended.".into(),
        ));
    };
    let reason = j.reason.trim();
    if reason.is_empty() {
        return Err(AppError::Invalid("Say why the goal ends here.".into()));
    }
    if let Some(tx) = &j.stop {
        tx.send_replace(true);
    }
    // A setup still live ends, and its waiting proposal goes: its issue can be set up again.
    if matches!(progress, Progress::Setup | Progress::FactsAccepted) {
        end_live_setup_session(&j.terminals, &r.session_id).await?;
        if !r.session_id.is_empty() {
            j.board.withdraw(&r.session_id).await;
        }
    }
    group::cancel_goal_groups(
        &j.pool,
        &j.terminals,
        &j.inbox,
        &j.pr,
        &j.local_checks,
        &j.forges,
        &j.ledger,
        j.data.clone(),
        &j.id,
        j.wait_active,
    )
    .await;
    // Read before they are carried: nothing removes a carried group's worktree later.
    let kept: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT gg.n, gg.worktree, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.goal_id = ? AND gg.state = 'closed' AND gg.worktree != ''",
    )
    .bind(&j.id)
    .fetch_all(&j.pool)
    .await?;
    let mut tx = crate::begin(&j.pool).await?;
    if matches!(progress, Progress::Setup | Progress::FactsAccepted)
        && let Owner::Issue(issue_id) = &r.owner
    {
        reopen_setup_issue(&mut tx, &j.id, issue_id).await?;
    }
    // A cancelled setup reopened its issue and mirrored nothing: completing its itsaplan issue would be wrong.
    if progress == Progress::Ready {
        let open: Vec<i64> =
            sqlx::query_scalar("SELECT n FROM goal_groups WHERE goal_id = ? AND state != 'done'")
                .bind(&j.id)
                .fetch_all(&mut *tx)
                .await?;
        for n in open {
            crate::itsaplan::mirror::enqueue(&mut tx, &j.id, "subtask_canceled", json!({ "n": n }))
                .await?;
        }
        crate::itsaplan::mirror::enqueue(&mut tx, &j.id, "goal_done", json!({})).await?;
    }
    sqlx::query("UPDATE goal_groups SET state = 'carried' WHERE goal_id = ? AND state != 'done'")
        .bind(&j.id)
        .execute(&mut *tx)
        .await?;
    // Only from the progress read above: a merge may have made the goal done during the cancel.
    let ended = sqlx::query(
        "UPDATE goals SET progress = 'ended', ended_reason = ?, updated_ms = ? WHERE id = ? AND progress = ?",
    )
    .bind(reason)
    .bind(now_ms())
    .bind(&j.id)
    .bind(progress.as_str())
    .execute(&mut *tx)
    .await?;
    if ended.rows_affected() == 0 {
        return Err(AppError::Precondition(
            "The goal finished while it was being ended.".into(),
        ));
    }
    let change = Change {
        subject: Subject::Goal,
        id: &j.id,
        action: "progress",
        from: json!({ "progress": r.progress }),
        to: json!({ "progress": "ended", "reason": reason }),
    };
    ledger::record(&mut tx, &j.actor, change).await?;
    j.ledger.commit(tx).await?;
    for (n, worktree, cwd) in kept {
        let place = (cwd.as_str(), worktree.as_str(), j.data.clone());
        group::remove_worktree(&j.pool, &j.ledger, &j.actor, (&j.id, n), place).await;
    }
    goal_by_id(&j.pool, &j.id).await
}

/// Ends one goal whose issue closed off the actor loop: a goal whose last group's PR merged is done, not ended.
/// Setup cleanup runs for a setup, running groups are cancelled (their problems logged), the issue is reopened if
/// its setup started it, and nothing is carried forward or mirrored to itsaplan.
async fn run_closed_issue_goal_job(j: ClosedEndJob) -> Result<(), AppError> {
    // A goal waiting only on its closed groups' PR merges becomes done when they have merged, not ended. A goal with
    // other groups still remaining is unfinished and ends below, leaving its groups as they are (the PR watcher still
    // records its closed groups' merges).
    let only_merges_pending: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state NOT IN ('done', 'closed')) \
         AND EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state = 'closed')",
    )
    .bind(&j.id)
    .bind(&j.id)
    .fetch_one(&j.pool)
    .await?;
    if only_merges_pending {
        let unread = group::check_goal_merged(
            j.pool.clone(),
            j.forges.clone(),
            j.ledger.clone(),
            j.id.clone(),
            j.data.clone(),
        )
        .await?;
        // A PR that couldn't be read may have merged: ended now, the goal could never be done. The next pass checks
        // again.
        if unread > 0 {
            return Ok(());
        }
        let now: String = sqlx::query_scalar("SELECT progress FROM goals WHERE id = ?")
            .bind(&j.id)
            .fetch_one(&j.pool)
            .await?;
        if Progress::parse(&now).is_none_or(|p| p.finished()) {
            return Ok(());
        }
    }
    // The issue may have been reopened since the pass read it.
    let got = j.issues.get(&j.issue_id).await?;
    if got
        .issue
        .as_option()
        .map(|i| i.state.as_str())
        .and_then(IssueState::parse)
        != Some(IssueState::Closed)
    {
        return Ok(());
    }
    if let Some(tx) = &j.stop {
        tx.send_replace(true);
    }
    if matches!(j.from, Progress::Setup | Progress::FactsAccepted) {
        end_live_setup_session(&j.terminals, &j.session).await?;
        if !j.session.is_empty() {
            j.board.withdraw(&j.session).await;
        }
    }
    group::cancel_goal_groups(
        &j.pool,
        &j.terminals,
        &j.inbox,
        &j.pr,
        &j.local_checks,
        &j.forges,
        &j.ledger,
        j.data.clone(),
        &j.id,
        j.wait_active,
    )
    .await;
    let mut tx = crate::begin(&j.pool).await?;
    if matches!(j.from, Progress::Setup | Progress::FactsAccepted) {
        reopen_setup_issue(&mut tx, &j.id, &j.issue_id).await?;
    }
    // Only from the progress the pass read: a merge may have made the goal done since (its done closes the issue).
    let ended = sqlx::query(
        "UPDATE goals SET progress = 'ended', ended_reason = ?, updated_ms = ? WHERE id = ? AND progress = ?",
    )
    .bind(&j.reason)
    .bind(now_ms())
    .bind(&j.id)
    .bind(j.from.as_str())
    .execute(&mut *tx)
    .await?;
    if ended.rows_affected() == 0 {
        return Ok(());
    }
    let change = Change {
        subject: Subject::Goal,
        id: &j.id,
        action: "progress",
        from: json!({ "progress": j.from.as_str() }),
        to: json!({ "progress": "ended", "reason": j.reason }),
    };
    ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
    j.ledger.commit(tx).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A board that ran and stopped: every call to it fails.
    async fn stopped_board() -> crate::local::proposals::Board {
        let board = crate::local::proposals::Board::default();
        let mut root = crate::otp::Root::start(crate::ROOT_FLAGS, vec![board.child_spec()])
            .await
            .unwrap();
        root.shutdown().await;
        board
    }

    async fn server(pool: &SqlitePool) -> GoalsServer {
        let board = stopped_board().await;
        GoalsServer {
            pool: pool.clone(),
            forges: Handle::new(),
            ledger: Ledger::default(),
            terminals: Terminals::new(pool.clone()).unwrap(),
            issues: Issues::new(board.clone(), Ledger::default()),
            pr: Handle::new(),
            local_checks: Handle::new(),
            queue: Handle::new(),
            board,
            busy: HashSet::new(),
            no_container: HashSet::new(),
            stops: HashMap::new(),
            nudges: HashMap::new(),
            clock: crate::review::queue::system_clock(),
            work: Work::new(tokio::sync::watch::channel(Default::default()).0),
            inbox: crate::local::inbox::Inbox::default(),
            starting: HashSet::new(),
            probes: HashMap::new(),
            noticed: HashSet::new(),
            passed: HashSet::new(),
            told: HashSet::new(),
            holds: HashMap::new(),
            ending: HashSet::new(),
            continuing: HashSet::new(),
        }
    }

    #[tokio::test]
    async fn ending_a_cancelled_setup() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            // cancel_setup reopened the issue; it is filed on itsaplan.
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'open', 0, 0)",
            "INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key) VALUES ('i', 7, 'P-7')",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'setup_cancelled', 0, 0)",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let server = server(&pool).await;
        let refused = run_end_job(server.end_job("g", "  ", &Actor::Reader)).await;
        assert!(matches!(refused, Err(AppError::Invalid(_))), "{refused:?}");
        let goal = run_end_job(server.end_job("g", "Not needed", &Actor::Reader))
            .await
            .unwrap();
        assert_eq!(goal.progress, "ended");
        assert_eq!(goal.ended_reason, "Not needed");
        let state: String = sqlx::query_scalar("SELECT state FROM issues WHERE id = 'i'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "open", "the issue stays as cancel_setup left it");
        let outbox: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM itsaplan_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(outbox, 0, "nothing completes the itsaplan issue");
        let from: String = sqlx::query_scalar(
            "SELECT from_json FROM events WHERE subject = 'goal' AND subject_id = 'g'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(from, r#"{"progress":"setup_cancelled"}"#);
    }

    /// A goal being ended takes no new work, and its ending waits out a start, verify or close (they have no Stop):
    /// what began during the end would outlive it.
    #[tokio::test]
    async fn an_ending_goal_takes_no_new_work() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'ready', 0, 0)",
            "INSERT INTO goal_groups (goal_id, n, title) VALUES ('g', 1, 'One')",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let mut server = server(&pool).await;
        server.ending.insert("g".into());
        let done = server.group_done("g", 1).await;
        assert!(
            matches!(&done, Err(AppError::Precondition(m)) if m.contains("being ended")),
            "{done:?}"
        );
        let state: String =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = 'g' AND n = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state, "not_started");

        server.ending.clear();
        server.busy.insert("g".into());
        assert!(
            server.busy_unstoppable("g"),
            "a start has no Stop: the end waits"
        );
        server
            .stops
            .insert("g".into(), tokio::sync::watch::channel(false).0);
        assert!(
            !server.busy_unstoppable("g"),
            "a finish_group is stopped by the end"
        );
    }

    #[tokio::test]
    async fn cancel_leaves_the_goal_setup_cancelled_while_the_board_is_down() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'setup', 0, 0)",
            // The setup moved the issue to in progress.
            "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
             VALUES (0, 'reader', '', 'issue', 'i', 'state', '{\"state\":\"open\"}', '{\"state\":\"in_progress\",\"goal\":\"g\"}')",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let server = server(&pool).await;
        let done =
            tokio::time::timeout(std::time::Duration::from_secs(5), server.cancel_setup("s")).await;
        assert!(matches!(done, Ok(Ok(()))), "{done:?}");
        let progress: String = sqlx::query_scalar("SELECT progress FROM goals WHERE id = 'g'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(progress, "setup_cancelled");
        let state: String = sqlx::query_scalar("SELECT state FROM issues WHERE id = 'i'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "open", "the issue the setup started is open again");
        let event: (String, String, String) =
            sqlx::query_as("SELECT actor, subject_id, to_json FROM events WHERE subject = 'goal'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            event,
            (
                "reader".into(),
                "g".into(),
                r#"{"progress":"setup_cancelled"}"#.into()
            )
        );
    }

    #[test]
    fn slugs() {
        assert_eq!(
            slugify("Fix the slow Changes tab!"),
            "fix-the-slow-changes-tab"
        );
        assert_eq!(slugify("  ...  "), "goal");
        assert!(slugify(&"long ".repeat(30)).len() <= 40);
    }
}
