//! Goals (goals/group-sessions): a saved issue set up as a goal in a setup session. The agent proposes an interview
//! (optional), the facts and the plan through Anvil's MCP tools; each waits on the shared proposal board for the
//! reader, and every proposal and decision is kept as a stage. Close stores the approved plan's groups and steps.

mod council;
pub mod dashboard;
mod gate;
mod group;
mod held_up;
mod phases;
mod review;
mod sessions;
mod spans;
mod state;
mod timings;
mod wait;
mod work;

pub use council::Resolution;
pub use gate::{final_gate, gate_passed};
pub(crate) use group::add_worktree;
pub use group::finish::{Fixing, finish_group};
pub use group::sync::{Landed, Stop, sync};
pub use group::trusted;
pub use sessions::OfSession;
pub(crate) use wait::ref_head;
pub use wait::{Wait, Waiting};
pub(crate) use work::{OPEN_PR_LIMIT, orchestrating, pool_pick, ready_agent};

use std::collections::{HashMap, HashSet};

use crate::actors::{AppError, SettingsActor};
use crate::forge::{Forge, Forges, forge_for};
use crate::local::inbox::Settles;
use crate::local::issues::Issues;
use crate::local::ledger::{self, Actor, Change, Ledger, Subject};
use crate::local::notify::PrChange;
use crate::local::proposals::{Answer, Board, ProposalKind, readers_alone};
use crate::local::terminals::{Purpose, SessionState, StartSession, Terminals};
use crate::local::terminals::{StallCandidate, StallState};
use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reply, ReplyTo,
    Request,
};
use crate::proto::anvil::v1::{
    Decision, GetGoalResponse, GetIssueResponse, GetLaneGoalResponse, Goal, GoalCorrection,
    GoalDeviation, GoalGroup, GoalHistoryLine, GoalPrs, GoalSetupBy, GoalStage, GoalStep,
    LaneIssueMark, Proposal, StepRun,
};
use crate::review::queue::Clock;
use crate::{casts, requests};
use anvil_core::local::goal::{LaneMark, Owner, Progress, Prs, SetupBy};
use anvil_core::local::issue::{State as IssueState, Type as IssueType};
use anvil_core::local::plan::{self, Departure, Plan};
use anvil_core::local::terminal::{Kind, TypeOutcome, uuid_v4};
pub use held_up::Merged;
use review::ReviewFailure;
use serde_json::{Value, json};
use sqlx::SqlitePool;

/// Interview questions a setup may ask without a reason (each later one names why the code can't answer it).
const INTERVIEW_LIMIT: usize = 3;

/// Why a PR waits for no CI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiEnd {
    Passed,
    NoneRan,
}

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
        Decision::DECISION_TALK => Some("talked_through"),
        _ => None,
    }
}

/// Why a lane's goal is not continued: its next goal starts from the lane page.
const LANE_NEXT: &str =
    "A lane's goal is set up from its lane page (Set up goal), not continued here.";

/// Why a bug's goal setup is refused.
const BUG_GOAL: &str = "A bug never gets a goal of its own: run it as a one-shot.";

/// An issue's type, parsed once.
fn issue_type(got: &crate::proto::anvil::v1::GetIssueResponse) -> Result<IssueType, AppError> {
    let text = got.issue.as_option().map_or("", |i| i.r#type.as_str());
    IssueType::parse(text).ok_or_else(|| AppError::Invalid(format!("No type {text:?}.")))
}

/// A goal's row as Set up, Continue and One-shot make it.
#[derive(Clone, Copy)]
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
    by: &Actor,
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
    ledger::record(tx, by, change).await
}

/// What a review, group or goal-setup session still owes before it may stop: decided from its purpose and the goal's
/// state, with no timer (invariant 9: an enum, never a string).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owed {
    /// A review session's `record_review` for the group it reviews.
    RecordReview,
    /// A plan council's `record_council`.
    RecordCouncil,
    /// A group session's next live open step.
    CompleteStep(String),
    /// A group session whose steps are all done: `finish_group`.
    FinishGroup,
    /// A work session whose goal's last group is closed: `final_gate`, until it passes.
    FinalGate,
    /// A work session whose final gate passed: its PR's title and description.
    WriteDescription,
    /// A setup session's next proposal (interview, facts or plan), once it made its first.
    Proposal,
    /// A work session's group, started but not yet planned: `propose_steps`.
    ProposeSteps,
}

impl Owed {
    /// The owed item's own name, as the hook's reason and the goal's history show it.
    pub fn as_str(&self) -> String {
        match self {
            Owed::RecordReview => "record_review".into(),
            Owed::RecordCouncil => "record_council".into(),
            Owed::CompleteStep(id) => format!("complete_step {id}"),
            Owed::FinishGroup => "finish_group".into(),
            Owed::FinalGate => "final_gate".into(),
            Owed::WriteDescription => "write_pr_description".into(),
            Owed::Proposal => "proposal".into(),
            Owed::ProposeSteps => "propose_steps".into(),
        }
    }

    /// What the session must do to clear what it owes.
    pub fn clear(&self) -> String {
        match self {
            Owed::RecordReview => {
                "Call record_review with the group's findings and verdicts.".into()
            }
            Owed::RecordCouncil => {
                "Call record_council with your challenges to the plan, an empty list if none holds up.".into()
            }
            Owed::CompleteStep(id) => format!(
                "Call complete_step with id {id}. If it waits on a pull request's merge or on CI, call wait_for: Anvil \
                 wakes you when it happens. If it needs an answer, ask with inbox_send: nobody reads a question here."
            ),
            Owed::FinishGroup => "Call finish_group.".into(),
            Owed::FinalGate => {
                "Call final_gate (record_verdicts first, when it left you findings).".into()
            }
            Owed::WriteDescription => {
                "Call write_pr_description with the pull request's title and body.".into()
            }
            Owed::Proposal => {
                "Call propose_interview, propose_facts or propose_plan with your next proposal."
                    .into()
            }
            Owed::ProposeSteps => {
                "Plan the group from its brief, then call propose_steps with its plan.".into()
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

/// How long a reported review or plan council may run on before the goals' tick ends it: longer than the 5 s
/// `end_after_answer` gives it, which normally ends it first.
const REPORTED_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

pub struct GoalsServer {
    pool: SqlitePool,
    /// Resolves a repository to its forges: PRs are opened, read and written there.
    forges: Handle<Forges>,
    /// Every change to a goal (and the issue a setup starts) is recorded here.
    ledger: Ledger,
    board: Board,
    terminals: Terminals,
    issues: Issues,
    /// The review queue: a PR the reader snoozed or muted holds no slot of the work queue's PR limit.
    queue: Handle<crate::review::queue::QueueActor>,
    /// Asked for a repository's default agent.
    settings: Handle<SettingsActor>,
    /// Asked whether a Local PR's head has checks to wait for.
    checks: Handle<crate::local::checks::LocalChecks>,
    /// Goals whose group is being started, closed or verified off the loop: one at a time per goal.
    busy: HashSet<String>,
    /// Each running finish_group's or run_tests' Stop, by goal.
    stops: HashMap<String, tokio::sync::watch::Sender<bool>>,
    /// Each session's two-nudge budget for what it currently owes: the owed item and its nudge count.
    nudges: HashMap<String, (Owed, u8)>,
    /// The reviews and plan councils that run on after their report, since when a tick saw it (`end_reported`).
    reported: HashMap<String, std::time::Instant>,
    /// Each setup session's last propose_plan call, alive while it is open.
    plan_calls: HashMap<String, std::sync::Weak<()>>,
    /// The clock stall detection uses (injected in tests).
    clock: Clock,
    /// Repositories whose container can't run now, with the cause the inbox last heard (Docker down, a full disk): each
    /// cause is told once; a run that reaches the container clears it.
    no_container: HashMap<String, String>,
    /// The work queue, as published to the page.
    work: Work,
    /// Anvil's inbox: the runner posts a skipped agent there.
    inbox: crate::local::inbox::Inbox,
    /// Queued goals whose next group's start is on its way (or failed), so it is sent once.
    starting: HashSet<String>,
    /// What the runner last learned about each agent, by its CLI, command and model (`probe_key`): a pool agent and
    /// an issue's named copy of it share one.
    probes: HashMap<String, work::Probe>,
    /// Agents the reader was told were skipped, until they run again.
    noticed: HashSet<i64>,
    /// Queued issues whose agent, named or their repository's default, the reader was told can't run, with that agent:
    /// told once for each, until they run.
    passed: HashMap<String, work::Pick>,
    /// Sessions of queued goals whose stop the reader was told about.
    told: HashSet<String>,
    /// Why each started repository's head didn't start in the last pass, by its folder.
    holds: HashMap<String, work::Hold>,
    /// Goals whose cleanup runs off the loop (a group's cancel, an end's, a closed issue's merge check), and who waits
    /// for it: one at a time per goal.
    cleanups: HashMap<String, Cleanup>,
    /// Goals whose group start runs off the loop, and who waits for it (`busy` refuses a second).
    starts: HashMap<String, group::Starting>,
    /// Goals whose PR opens off the loop at their plan's approval, and who waits for it (`busy` holds group 1 back).
    openings: HashMap<String, ReplyTo<Result<(), AppError>>>,
    /// Goals whose group Close runs off the loop, and who waits for it (`busy` refuses a second).
    closes: HashMap<String, group::Closing>,
    /// Goals whose step verify runs off the loop, and who waits for it (`busy` refuses a second).
    verifies: HashMap<String, group::Verifying>,
    /// Goals whose merge check runs off the loop, and who waits for it (a second check joins it).
    merges: HashMap<String, group::MergeCheck>,
    /// What each goal's last sync that conflicted started from: the same is not tried again.
    stuck: HashMap<String, String>,
    /// Goals whose group_adopt reads its PR off the loop, and who waits for it (one at a time).
    adopts: HashMap<String, group::Adopting>,
    /// Goals whose write_pr_description edits its PR off the loop, and who waits for it (`busy` refuses a second).
    describes: HashMap<String, gate::Describing>,
    /// Sessions whose `continue` retry task is running off the loop, so a stall tick doesn't start another.
    continuing: HashSet<String>,
}

/// Where a goal ends (`GoalsServer::transition`, the only way it does).
pub(super) enum GoalEnd {
    /// Ready, with every group done.
    Done,
    /// Ended early, for `reason`: by End goal (`carry`: its groups not done are carried forward) or by its issue's
    /// close (nothing carried).
    Ended { reason: String, carry: bool },
    /// Its setup was cancelled.
    SetupCancelled,
    /// Its first session never started.
    SetupFailed { why: String },
}

/// Who waits for a goal's cleanup off the loop, answered once the loop has applied it.
enum Cleanup {
    /// End goal: the ended goal.
    End(ReplyTo<Result<Goal, AppError>>),
    /// Cancel group.
    Group(ReplyTo<Result<(), AppError>>),
    /// A closed issue's end (or its merge check): nobody.
    Closed,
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

/// What a work session works on now, for Close and Cancel: a running group, or its goal's setup.
pub enum Driving {
    Group,
}

/// The running group the work session `session` builds, if any.
pub async fn driving(pool: &SqlitePool, session: &str) -> Result<Option<Driving>, AppError> {
    let group: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE session_id = ? AND state = 'running')",
    )
    .bind(session)
    .fetch_one(pool)
    .await?;
    Ok(group.then_some(Driving::Group))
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

    /// Whether a goal that has groups left to build or merge is for this issue, or covers it.
    pub async fn under_way(&self, issue: &str) -> Result<bool, AppError> {
        self.server
            .send(goal::UnderWay(issue.to_owned()))
            .await
            .map_err(down)?
    }

    /// Something changed on the goal's PR `number` that its session must act on. True: the goal keeps it until the
    /// session can look (`next_look`), so the caller doesn't wake it.
    pub async fn owes_look(&self, goal: &str, number: i64, said: &str) -> Result<bool, AppError> {
        let msg = goal::OwesLook {
            goal: goal.to_owned(),
            number,
            said: said.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The next of the goal's PRs that owes a look, with the worktree on its branch: what its session is told. `wake`: only
    /// for a session at rest.
    pub async fn next_look(&self, goal: &str, wake: bool) -> Result<Option<String>, AppError> {
        let msg = goal::NextLook {
            goal: goal.to_owned(),
            wake,
        };
        let Some(look) = self.server.send(msg).await.map_err(down)?? else {
            return Ok(None);
        };
        let line = look.line.clone();
        // Claimed only now: a stop before this leaves it owed.
        let msg = goal::Looks(look);
        self.server.send(msg).await.map_err(down)??;
        Ok(Some(line))
    }

    /// The goal whose PR is at `url`, and its live work session.
    pub async fn made_by(&self, url: &str) -> Result<Option<(String, String)>, AppError> {
        self.server
            .send(goal::MadeBy(url.to_owned()))
            .await
            .map_err(down)?
    }

    /// What goal `id` recorded of its merged work; `None` until a pull request of it merged.
    pub async fn merged(&self, id: &str) -> Result<Option<Merged>, AppError> {
        let msg = goal::OfMerged(id.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// The goal that built one of these pull requests (by url): its id and title.
    pub async fn of_pr(&self, urls: Vec<String>) -> Result<Option<(String, String)>, AppError> {
        self.server.send(goal::OfPr(urls)).await.map_err(down)?
    }

    /// The goal whose group `session` built, and the url of its newest pull request; none before it has one.
    pub async fn pr_of_session(&self, session: &str) -> Result<Option<(String, String)>, AppError> {
        self.server
            .send(goal::PrOfSession(session.to_owned()))
            .await
            .map_err(down)?
    }

    /// The folder of goal `id`; none for an unknown one.
    pub async fn cwd(&self, id: &str) -> Result<Option<String>, AppError> {
        self.server
            .send(goal::Cwd(id.to_owned()))
            .await
            .map_err(down)?
    }

    /// Every goal's name, and whether it is done.
    pub async fn names(&self) -> Result<Vec<Named>, AppError> {
        self.server.send(goal::Names).await.map_err(down)?
    }

    /// Why the PR at `url` can't merge yet: it is stacked on another group's, was closed, or owes the session a look.
    pub async fn stacked_on(&self, url: &str) -> Result<Option<String>, AppError> {
        self.server
            .send(goal::StackedOn(url.to_owned()))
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

    /// The queue's items the point of contact merges once their gates pass (`GoalsServer::merge_candidates`).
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
    pub async fn cover(
        &self,
        session: &str,
        goal: &str,
        issues: Vec<String>,
    ) -> Result<usize, AppError> {
        let msg = goal::Cover {
            session: session.to_owned(),
            goal: goal.to_owned(),
            issues,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The issues the group `session` works on fixes, and where: whose causes finish_group asks for.
    pub async fn fixing(&self, session: &str) -> Result<Fixing, AppError> {
        let msg = goal::ReadFixing(session.to_owned());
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

    /// The reader marked the issue not ready: a waiting item leaves the queue, a running one goes on.
    pub async fn unready(&self, issue: &str) -> Result<(), AppError> {
        let msg = goal::Unready(issue.to_owned());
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
        queue: Handle<crate::review::queue::QueueActor>,
        clock: Clock,
        settings: Handle<SettingsActor>,
        checks: Handle<crate::local::checks::LocalChecks>,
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
                queue,
                clock,
                settings,
                checks,
            ),
        )
    }

    /// The default agent of the repository `cwd` is in, if it has one.
    pub async fn repo_agent(
        &self,
        cwd: &str,
    ) -> Result<Option<crate::proto::anvil::v1::Agent>, AppError> {
        self.server
            .send(goal::RepoAgent(cwd.to_owned()))
            .await
            .map_err(down)?
    }

    /// Puts up a proposal on the shared board and waits for the reader.
    pub async fn put(&self, proposal: Proposal) -> Answer {
        self.board.put(proposal).await
    }

    /// Set up goal on a saved issue: a setup session with the issue as its prompt, or, set up by a repository session,
    /// the goal and its worktree with no session (its id is empty).
    pub async fn start_setup(
        &self,
        issue_id: &str,
        kind: &str,
        model: &str,
        setup_by: SetupBy,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::StartSetup {
                issue_id: issue_id.to_owned(),
                kind: kind.to_owned(),
                model: model.to_owned(),
                setup_by,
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

    /// One-shot on a saved issue: a ready goal of one group, whose session proposes its plan first (propose_steps); `open_pr` pushes the
    /// branch and opens its PR first.
    pub async fn one_shot(
        &self,
        issue_id: &str,
        kind: &str,
        model: &str,
        open_pr: bool,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::OneShot {
                issue_id: issue_id.to_owned(),
                kind: kind.to_owned(),
                model: model.to_owned(),
                open_pr,
            })
            .await
            .map_err(down)?
    }

    /// `propose_interview`: records the questions; [`Goals::put`] waits for the reader.
    /// `goal`: the one a repository session sets up; empty from a work session, which has its own.
    pub async fn propose_interview(
        &self,
        session: &str,
        goal: &str,
        questions: &Value,
    ) -> Result<Proposal, AppError> {
        self.server
            .send(goal::ProposeInterview {
                session: session.to_owned(),
                goal: goal.to_owned(),
                questions: questions.clone(),
            })
            .await
            .map_err(down)?
    }

    /// `propose_facts`: records the facts; [`Goals::put`] waits for the reader.
    pub async fn propose_facts(
        &self,
        session: &str,
        goal: &str,
        facts: &Value,
    ) -> Result<Proposal, AppError> {
        self.server
            .send(goal::ProposeFacts {
                session: session.to_owned(),
                goal: goal.to_owned(),
                facts: facts.clone(),
            })
            .await
            .map_err(down)?
    }

    /// `propose_plan`: a plan with issues is refused with all of them and never reaches the reader.
    /// A work session's group plan (`propose_steps`): the proposal to put up for a decision, or `None` when `session`
    /// runs no group.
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

    /// `propose_plan`: `None` while the plan council reads it (`council_reads`); proposed again then, its challenges are
    /// the refusal until `resolutions` answers each.
    pub async fn propose_plan(
        &self,
        session: &str,
        goal: &str,
        markdown: &str,
        resolutions: Vec<Resolution>,
        call: std::sync::Weak<()>,
    ) -> Result<Option<Proposal>, AppError> {
        self.server
            .send(goal::ProposePlan {
                session: session.to_owned(),
                goal: goal.to_owned(),
                markdown: markdown.to_owned(),
                resolutions,
                call,
            })
            .await
            .map_err(down)?
    }

    /// Whether the council of the goal `session` sets up is still to report.
    pub async fn council_reads(&self, session: &str, goal: &str) -> Result<bool, AppError> {
        self.server
            .send(goal::CouncilReads {
                session: session.to_owned(),
                goal: goal.to_owned(),
            })
            .await
            .map_err(down)?
    }

    /// `record_council`, from the council session.
    pub async fn record_council(
        &self,
        session: &str,
        challenges: Vec<String>,
    ) -> Result<(), AppError> {
        self.server
            .send(goal::RecordCouncil {
                session: session.to_owned(),
                challenges,
            })
            .await
            .map_err(down)?
    }

    /// The reader's decision on a setup session's waiting proposal (or the point of contact's, in their place: `by`):
    /// recorded with its stage, and sent to the agent.
    pub async fn decide(&self, m: goal::Decide) -> Result<(), AppError> {
        self.server.send(m).await.map_err(down)?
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
    /// The reader's Resume of a paused work session: driven as `driver_for` decides now.
    pub async fn resume_work(&self, session: &str) -> Result<(), AppError> {
        self.server
            .send(goal::ResumeWork {
                session: session.to_owned(),
            })
            .await
            .map_err(down)?
    }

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
    pub async fn continue_from(
        &self,
        id: &str,
        kind: &str,
        model: &str,
    ) -> Result<(Goal, String), AppError> {
        self.server
            .send(goal::ContinueFrom {
                id: id.to_owned(),
                kind: kind.to_owned(),
                model: model.to_owned(),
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

    /// Start group: the next group's worktree, in the goal's work session (told in its terminal, `tell`; started for it
    /// when none is live, on `model` or else the goal's own); refused with the group's locked reason. The session's id.
    pub async fn start_group(
        &self,
        goal_id: &str,
        n: i64,
        kind: &str,
        model: Option<String>,
        tell: bool,
    ) -> Result<String, AppError> {
        let msg = goal::StartGroup {
            goal_id: goal_id.to_owned(),
            n,
            kind: kind.to_owned(),
            model,
            tell,
        };
        self.server.send(msg).await.map_err(down)?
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

    /// The PR that group `n` ends has no CI left to wait for at `head`: "Ready to merge" goes out, once (the PR watcher).
    pub async fn ci_ended(
        &self,
        goal: &str,
        n: i64,
        head: &str,
        ci: CiEnd,
    ) -> Result<(), AppError> {
        let msg = goal::CiEnded {
            goal: goal.to_owned(),
            n,
            head: head.to_owned(),
            ci,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `write_pr_description`, from the goal's work session once its final gate passed: the goal, and the last group on
    /// that pull request.
    pub async fn write_description(
        &self,
        session: &str,
        title: &str,
        body: &str,
    ) -> Result<(String, i64), AppError> {
        let msg = goal::WriteDescription {
            session: session.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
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

    /// `run_tests`: runs `command` in the worktree's container until it ends, the reader stops it or `cancelled`
    /// resolves; passed, and its output.
    pub async fn run_tests(
        &self,
        session: &str,
        command: &str,
        cancelled: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(bool, String), AppError> {
        let msg = goal::RunTests {
            session: session.to_owned(),
            command: command.to_owned(),
            cancelled: Box::pin(cancelled),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `commit`: the worktree's changes (only `paths`, when any are given) as a commit of the session's branch.
    pub async fn commit(
        &self,
        session: &str,
        message: &str,
        paths: Vec<String>,
    ) -> Result<String, AppError> {
        let msg = goal::Commit {
            session: session.to_owned(),
            message: message.to_owned(),
            paths,
        };
        let made = self.server.send(msg).await.map_err(down)??;
        let Some(size) = made.size else {
            return Ok(made.said);
        };
        let large = anvil_core::diff::size::large_pr(size.lines);
        // The commit is made: a count that isn't kept is counted again at the next one.
        if let Err(e) = self.server.send(size).await.map_err(down).flatten() {
            eprintln!("anvil: keeping a pull request's size failed: {e:?}");
        }
        Ok(made.said + &large.map_or_else(String::new, |l| format!("\n\n{l}")))
    }

    /// What to say of the size of the pull request `session` builds; None when it isn't a large one.
    pub async fn large_pr(&self, session: &str) -> Result<Option<String>, AppError> {
        let msg = goal::LargePr {
            session: session.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `merge_main`: the default branch merged into the session's branch, a conflict left in its files.
    pub async fn merge_main(&self, session: &str) -> Result<String, AppError> {
        let msg = goal::MergeMain {
            session: session.to_owned(),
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

    /// Records the comment `session` left on its goal's PR `number`: the forge counts it with the reader's, and it wakes
    /// no one.
    pub async fn pr_commented(
        &self,
        session: &str,
        goal: &str,
        number: u64,
        comment: OwnComment,
    ) -> Result<(), AppError> {
        let msg = goal::PrCommented {
            session: session.to_owned(),
            goal: goal.to_owned(),
            number,
            comment,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader accepts a correction of `goal`: its text replaces the fact its `replaces` names, wherever the goal's facts
    /// are checked. No session does: a changed fact is the reader's alone.
    pub async fn accept_correction(&self, goal: &str, issue: &str) -> Result<(), AppError> {
        let msg = goal::AcceptCorrection {
            goal: goal.to_owned(),
            issue: issue.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader changes how many pull requests a ready goal opens, for its groups not started.
    pub async fn set_prs(&self, goal: &str, prs: Prs) -> Result<Goal, AppError> {
        let msg = goal::SetPrs {
            goal: goal.to_owned(),
            prs,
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
    /// `asked`: the group the reader was asked about; refused when the session builds another now.
    pub async fn cancel_group(&self, session: &str, asked: Option<i64>) -> Result<(), AppError> {
        let msg = goal::CancelGroup {
            session: session.to_owned(),
            asked,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Every goal, newest first.
    pub async fn list(&self) -> Result<Vec<Goal>, AppError> {
        self.server.send(goal::List).await.map_err(down)?
    }

    /// The goal, its stages, groups, corrections, links and export, as Anvil has it: no forge is asked, so a page never
    /// waits for one (`check_merges` runs beside it).
    pub async fn get(&self, id: &str) -> Result<GetGoalResponse, AppError> {
        self.server
            .send(goal::Get { id: id.to_owned() })
            .await
            .map_err(down)?
    }

    /// Reads the goal's waiting PRs on their forges: a closed group whose PR merged is done. Answers once that is over.
    /// A forge that can't be reached leaves the groups as they are.
    pub async fn check_merges(&self, id: &str) -> Result<(), AppError> {
        let check = goal::CheckMerged { id: id.to_owned() };
        if let Err(e) = self.server.send(check).await.map_err(down)? {
            eprintln!("anvil: checking goal {id}'s PRs failed: {e:?}");
        }
        Ok(())
    }

    /// The goal once its merges are checked, for who acts on the answer: it waits for the forge.
    pub async fn checked(&self, id: &str) -> Result<GetGoalResponse, AppError> {
        self.check_merges(id).await?;
        self.get(id).await
    }
}

/// How long a work session with nothing to do is silent before it rests.
const REST_AFTER_MS: i64 = 60_000;

/// A session's own comment on its goal's PR, as recorded: before it is posted, and again when the forge refuses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnComment {
    Posting,
    Refused,
}

impl OwnComment {
    fn action(self) -> &'static str {
        match self {
            OwnComment::Posting => "pr_comment",
            OwnComment::Refused => "pr_comment_refused",
        }
    }
}

impl GoalsServer {
    /// Checks each running goal-owned session's log tail for a stalled model, once every `work::STALL_TICK`: retries
    /// an awaiting model up to 2 times (reopening the session and typing continue), posts an inbox card per retry,
    /// then gives up once with a card (and fails a stalled review, or ends a stalled council, at once). Also enforces the overall review deadline
    /// from the review's start (or its turn) + Settings › AI's review time limit, including reviews left in the background,
    /// and the plan councils' by the same limit.
    async fn stall_tick(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        self.review_timeout_tick().await?;
        self.council_timeout_tick().await?;
        let candidates = self.terminals.stall_candidates().await?;
        self.end_reported(&candidates).await?;
        if candidates.is_empty() {
            return Ok(());
        }
        let limit_ms = i64::from(crate::actors::stall_minutes(self.pool()).await?) * 60_000;
        let now = (self.clock)();
        for c in &candidates {
            if let Err(e) = self.rest_idle(c, now).await {
                eprintln!("anvil: putting session {} to rest failed: {e:?}", c.id);
            }
        }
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

    /// Ends each review and plan council that still runs `REPORTED_GRACE` after its report. The tool that took the
    /// report ends it sooner (`end_after_answer`), but a restart of Anvil forgets that, and it would keep its model's turn.
    async fn end_reported(&mut self, running: &[StallCandidate]) -> Result<(), AppError> {
        let mut reported = HashMap::new();
        for c in running {
            let done = match c.purpose {
                Purpose::Review => sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM review_sessions WHERE session_id = ? AND recorded_ms IS NOT NULL)",
                )
                .bind(&c.id)
                .fetch_one(self.pool())
                .await?,
                Purpose::Council => self.council_reported(&c.id).await?,
                _ => false,
            };
            if !done {
                continue;
            }
            let since = self.reported.get(&c.id).copied();
            let since = since.unwrap_or_else(std::time::Instant::now);
            if since.elapsed() >= REPORTED_GRACE {
                self.terminals
                    .end(&c.id, SessionState::Closed.as_str())
                    .await?;
            } else {
                reported.insert(c.id.clone(), since);
            }
        }
        self.reported = reported;
        Ok(())
    }

    /// Puts a goal's work session at rest once its PR waits on others: the final gate passed at its commit and the PR is
    /// described, nothing runs or waits for it, and its terminal was silent for `REST_AFTER_MS`.
    async fn rest_idle(&self, c: &StallCandidate, now: i64) -> Result<(), AppError> {
        let idle = |at: Option<i64>| at.is_some_and(|at| now - at >= REST_AFTER_MS);
        if c.purpose != Purpose::Work || !idle(c.last_output) {
            return Ok(());
        }
        let Some(at) = self.at_gate(&c.id).await? else {
            return Ok(());
        };
        if self.busy.contains(&at.goal)
            || self.stops.contains_key(&at.goal)
            || self.gate_owed(&c.id).await?.is_some()
            || self.board.get(&c.id).await?.is_some()
            || self.inbox.pending_tags(&c.id, 0).await?
        {
            return Ok(());
        }
        // Asked of the helper now: the reader may have typed since the last list.
        let last = self.terminals.activity(&c.id).await;
        // Text left unsent in its prompt would go with the CLI.
        if last.is_some_and(|a| !a.unsent && idle(a.last_output.max(a.last_input))) {
            self.terminals.rest(&c.id).await?;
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
        if candidate.purpose == Purpose::Council
            && self.council_owed(&candidate.id).await?.is_none()
        {
            return Ok(());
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
            Some(
                LastEntry::ToolRunning { .. }
                | LastEntry::AsksReader { .. }
                | LastEntry::TurnEnded { .. },
            ) => {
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
                    let after = match candidate.purpose {
                        Purpose::Review => {
                            self.fail_stalled_review(&candidate.id, &goal_id, group_n)
                                .await?;
                            "The review failed: call finish_group again to run a new review."
                        }
                        Purpose::Council => {
                            self.end_council(&goal_id).await?;
                            "The plan council ended: the plan goes on without its report."
                        }
                        _ => "The session stays open and stoppable.",
                    };
                    let role = session_role(candidate.purpose, group_n, &title);
                    let body = format!(
                        "Session {} ({role}) has been silent since {}; after 2 retries Anvil stopped retrying. {after}",
                        candidate.id,
                        anvil_core::workbench::ms_iso(since)
                    );
                    self.post_stall_card(
                        &cwd,
                        &goal_id,
                        // The plan goes on without its council.
                        candidate.purpose != Purpose::Council,
                        &format!("Session {} stopped replying: Anvil gave up", candidate.id),
                        body,
                    )
                    .await?;
                    return Ok(());
                }
                let attempt = state.retries + 1;
                if let Err(e) = self.terminals.restart_cli(&candidate.id).await {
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
                        goal: goal_id,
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
        goal: &str,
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
            goal,
            false,
            &format!("Session {session} stalled: retry {attempt} of 2"),
            body,
        )
        .await
    }

    async fn post_stall_card(
        &self,
        cwd: &str,
        goal: &str,
        asks: bool,
        subject: &str,
        body: String,
    ) -> Result<(), AppError> {
        self.inbox
            .notice(
                cwd,
                Settles::Work(goal.to_owned()),
                asks,
                subject,
                body,
                vec![],
            )
            .await?;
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
            "SELECT s.goal_id, 0, g.title, g.cwd FROM goal_stages s JOIN goals g ON g.id = s.goal_id \
             WHERE s.stage = 'council' AND json_extract(s.json, '$.council') = ?",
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

    /// Ends every review past its start (its turn, when it waited) + the review time limit, even one left running after finish_group returned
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
            // A stopped review stays stopped, not failed, and one that waits its turn spends no time.
            let Some(from) = self.terminals.limit_from(&session, started_ms).await? else {
                continue;
            };
            if now.saturating_sub(from) < limit_ms {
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
        Purpose::Council => format!("plan council of \"{title}\""),
        Purpose::Work if group > 0 => format!("work session on group {group} of \"{title}\""),
        _ => format!("goal-setup session for \"{title}\""),
    }
}

/// A goal, as a notification names it.
pub struct Named {
    pub id: String,
    /// Empty for a lane's goal.
    pub issue: String,
    pub title: String,
    pub done: bool,
}

impl HandleCall<goal::Cwd> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::Cwd(id): goal::Cwd,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::Cwd> {
        let cwd = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await;
        Reply::now(cwd.map_err(AppError::from))
    }
}

impl HandleCall<goal::Names> for GoalsServer {
    async fn handle_call(&mut self, _: goal::Names, _: &Ctx<Self>) -> Reply<Self, goal::Names> {
        let rows = sqlx::query_as(
            "SELECT id, COALESCE(issue_id, ''), title, progress = ? FROM goals ORDER BY updated_ms",
        )
        .bind(Progress::Done.as_str())
        .fetch_all(&self.pool)
        .await;
        let named = |(id, issue, title, done)| Named {
            id,
            issue,
            title,
            done,
        };
        let rows: Result<Vec<_>, _> = rows;
        Reply::now(
            rows.map(|r| r.into_iter().map(named).collect())
                .map_err(Into::into),
        )
    }
}

pub mod goal {
    use super::*;
    pub struct StartSetup {
        pub issue_id: String,
        pub kind: String,
        /// The agent's model (Settings › Agents); empty for the CLI's default.
        pub model: String,
        pub setup_by: SetupBy,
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
        pub model: String,
        pub open_pr: bool,
    }
    pub struct ProposeInterview {
        pub session: String,
        pub goal: String,
        pub questions: Value,
    }
    pub struct ProposeFacts {
        pub session: String,
        pub goal: String,
        pub facts: Value,
    }
    pub struct ProposePlan {
        pub session: String,
        pub goal: String,
        pub markdown: String,
        /// The answers to the plan council's challenges.
        pub resolutions: Vec<Resolution>,
        /// Alive while the tool call that sent this is open.
        pub call: std::sync::Weak<()>,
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
        /// The card it was given on (`Proposal::card`).
        pub card: String,
        pub decision: Decision,
        pub feedback: String,
        pub result: String,
        pub conditions: Vec<String>,
        /// An approved plan's choice, if one was made.
        pub prs: Option<Prs>,
        pub by: Actor,
    }
    pub struct SetPrs {
        pub goal: String,
        pub prs: Prs,
    }
    /// A stored proposal's decision, if it has one: `(goal, stage, n)`.
    pub struct StoredAnswer(pub String, pub String, pub i32);
    pub struct CloseSetup {
        pub session: String,
    }
    pub struct CancelSetup {
        pub session: String,
    }
    pub struct ResumeWork {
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
        pub model: String,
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
        /// The model of the session the start makes, kept with `kind` as the goal's; `None`: the goal's own.
        pub model: Option<String>,
        /// Whether the goal's live work session is told of the group in its terminal: not when it started the group
        /// itself (finish_group's next group), whose tool reply says so.
        pub tell: bool,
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
        /// Resolves when the session cancels the call.
        pub cancelled: futures::future::BoxFuture<'static, ()>,
    }
    /// `commit`: a goal's session writes its files, and Anvil its commits.
    pub struct Commit {
        pub session: String,
        pub message: String,
        /// None: every change in the worktree.
        pub paths: Vec<String>,
    }
    pub struct MergeMain {
        pub session: String,
    }
    pub struct PrCommented {
        pub session: String,
        pub goal: String,
        pub number: u64,
        pub comment: OwnComment,
    }
    /// The next step of the session's group waits on this: the step's id.
    pub struct Wait {
        pub session: String,
        pub wait: super::Wait,
    }
    /// The next step of this session's group waits on nothing any more.
    pub struct DropWait(pub String);
    pub struct Waits;
    /// The url of the newest pull request of the session's goal.
    pub struct SessionPr(pub String);
    /// A look found this wait over.
    pub struct WaitOver {
        pub waiting: super::Waiting,
        pub said: String,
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
    pub struct ReadFixing(pub String);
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
        /// A run_tests that ended, with the manual step it was made for.
        pub run: Option<(String, StepRun)>,
    }
    /// The goal whose pull request at its final gate hasn't taken in the merge of the one below.
    pub struct SyncOwed {
        pub session: String,
    }
    pub struct GateBegin {
        pub session: String,
    }
    pub struct GateKeep {
        pub goal: String,
        pub n: i64,
        pub(in crate::local::goals) gate: super::gate::Gate,
        /// The ledger event's.
        pub action: &'static str,
    }
    /// The final review of group `n`'s pull request failed again, and why: the reader is told.
    pub struct GateHeld {
        pub goal: String,
        pub n: i64,
        pub why: String,
    }
    pub struct RecordVerdicts {
        pub session: String,
        pub report: String,
        /// How many findings it judges Confirmed or Partly.
        pub accepted: u32,
    }
    pub struct StopFinish {
        pub goal_id: String,
    }
    pub struct AcceptCorrection {
        pub goal: String,
        pub issue: String,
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
        pub asked: Option<i64>,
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
    /// Whether the plan council of the goal `session` sets up is still to report (`false` with no council).
    pub struct CouncilReads {
        pub session: String,
        pub goal: String,
    }
    /// A council session's `record_council`: what is wrong with the plan, once.
    pub struct RecordCouncil {
        pub session: String,
        pub challenges: Vec<String>,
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
    /// The goal's PR has no CI left to wait for at `head`.
    pub struct CiEnded {
        pub goal: String,
        pub n: i64,
        pub head: String,
        pub ci: super::CiEnd,
    }
    /// `write_pr_description`: the PR's title and description.
    pub struct WriteDescription {
        pub session: String,
        pub title: String,
        pub body: String,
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
    /// Whether a goal with groups left is for this issue, or covers it.
    pub struct UnderWay(pub String);
    /// Why the PR at this url can't merge yet: another group's goes first, it was closed, or the session looks first.
    pub struct StackedOn(pub String);
    /// The goal of the PR at this url, with its live work session.
    pub struct MadeBy(pub String);
    /// What a goal recorded of its merged work.
    pub struct OfMerged(pub String);
    /// The goal that built one of the PRs at these urls.
    pub struct OfPr(pub Vec<String>);
    /// What the goals say of each of these sessions, for the terminals' list.
    pub struct OfSessions(pub Vec<(String, super::Purpose)>);
    /// The goal a session built a group of, with its newest PR's url.
    pub struct PrOfSession(pub String);
    /// The goal's folder.
    pub struct Cwd(pub String);
    /// Every goal's name.
    pub struct Names;
    /// A commit made: what to answer, and its pull request's size when git could say.
    pub struct Committed {
        pub said: String,
        pub size: Option<Counted>,
    }
    pub struct Counted {
        pub goal: String,
        pub branch: String,
        pub lines: u64,
    }
    pub struct LargePr {
        pub session: String,
    }
    /// `said` changed on the goal's PR.
    pub struct OwesLook {
        pub goal: String,
        pub number: i64,
        pub said: String,
    }
    pub struct NextLook {
        pub goal: String,
        pub wake: bool,
    }
    /// The session is told of this look.
    pub struct Looks(pub(in crate::local::goals) super::group::stack::Look);
    /// Group `n`'s final gate passed with nothing left to do: whether that ended a look.
    pub struct Looked {
        pub goal: String,
        pub n: i64,
    }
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
    /// The default agent of the repository the folder is in.
    pub struct RepoAgent(pub String);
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
    /// The issue's ready mark was cleared.
    pub struct Unready(pub String);
    pub struct FollowUp {
        pub goal_id: String,
    }
    pub struct Cover {
        pub session: String,
        pub goal: String,
        pub issues: Vec<String>,
    }

    /// A finished piece of group `n`'s work, timed where it ran.
    pub struct Ran {
        pub span: super::spans::Span,
        pub goal: String,
        pub n: i64,
        /// Its head sha or step id.
        pub reference: String,
        pub started_ms: i64,
        pub ended_ms: i64,
    }

    // Infinity: Set up and Continue start a CLI through the terminals server, and every call may queue behind one.
    requests!(GoalsServer, Call {
        StartSetup => Result<(Goal, String), AppError>, timeout = INFINITY;
        StartLaneSetup => Result<(Goal, String), AppError>, timeout = INFINITY;
        LaneGoal => Result<(Option<String>, Vec<LaneIssueMark>), AppError>;
        OneShot => Result<(Goal, String), AppError>, timeout = INFINITY;
        ProposeInterview => Result<Proposal, AppError>, timeout = INFINITY;
        ProposeFacts => Result<Proposal, AppError>, timeout = INFINITY;
        ProposePlan => Result<Option<Proposal>, AppError>, timeout = INFINITY;
        CouncilReads => Result<bool, AppError>, timeout = INFINITY;
        RecordCouncil => Result<(), AppError>, timeout = INFINITY;
        ProposeDraft => Result<Option<Proposal>, AppError>, timeout = INFINITY;
        ProposeVerify => Result<Proposal, AppError>, timeout = INFINITY;
        Decide => Result<(), AppError>, timeout = INFINITY;
        StoredAnswer => Result<Option<Answer>, AppError>;
        CloseSetup => Result<(), AppError>, timeout = INFINITY;
        CancelSetup => Result<(), AppError>, timeout = INFINITY;
        ResumeWork => Result<(), AppError>, timeout = INFINITY;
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
        Commit => Result<Committed, AppError>, timeout = INFINITY;
        MergeMain => Result<String, AppError>, timeout = INFINITY;
        PrCommented => Result<(), AppError>, timeout = INFINITY;
        RecordDeviation => Result<(), AppError>, timeout = INFINITY;
        Wait => Result<String, AppError>, timeout = INFINITY;
        DropWait => Result<(), AppError>, timeout = INFINITY;
        Waits => Result<Vec<super::Waiting>, AppError>, timeout = INFINITY;
        SessionPr => Result<Option<String>, AppError>, timeout = INFINITY;
        WaitOver => Result<(), AppError>, timeout = INFINITY;
        AddSteps => Result<Vec<String>, AppError>, timeout = INFINITY;
        FinishBegin => Result<super::group::finish::Job, AppError>, timeout = INFINITY;
        FinishStep => Result<(), AppError>, timeout = INFINITY;
        FinishEnd => (), timeout = INFINITY;
        SyncOwed => Result<Option<String>, AppError>;
        GateBegin => Result<super::gate::Job, AppError>, timeout = INFINITY;
        GateKeep => Result<(), AppError>, timeout = INFINITY;
        GateHeld => Result<(), AppError>, timeout = INFINITY;
        RecordVerdicts => Result<Owed, AppError>, timeout = INFINITY;
        StopFinish => Result<(), AppError>, timeout = INFINITY;
        TickStep => Result<Option<String>, AppError>, timeout = INFINITY;
        AcceptCorrection => Result<(), AppError>;
        SetPrs => Result<Goal, AppError>;
        GroupDone => Result<(), AppError>, timeout = INFINITY;
        CloseGroup => Result<(), AppError>, timeout = INFINITY;
        CancelGroup => Result<(), AppError>, timeout = INFINITY;
        StartReview => Result<String, AppError>, timeout = INFINITY;
        RecordReview => Result<(), AppError>, timeout = INFINITY;
        ReviewResult => Result<Option<String>, AppError>, timeout = INFINITY;
        StopReview => Result<(), AppError>, timeout = INFINITY;
        WriteDescription => Result<(String, i64), AppError>, timeout = INFINITY;
        CiEnded => Result<(), AppError>, timeout = INFINITY;
        AddWork => Result<(), AppError>;
        SetWorkMerge => Result<(), AppError>;
        SetWorkControl => Result<(), AppError>;
        SetWorkAgent => Result<(), AppError>;
        RepoAgent => Result<Option<crate::proto::anvil::v1::Agent>, AppError>;
        MergeTarget => Result<crate::local::merge::Target, AppError>;
        MergeCandidates => Result<Vec<String>, AppError>;
        Unanswered => Result<bool, AppError>;
        StackedOn => Result<Option<String>, AppError>;
        MadeBy => Result<Option<(String, String)>, AppError>, timeout = INFINITY;
        OfMerged => Result<Option<super::Merged>, AppError>;
        OfPr => Result<Option<(String, String)>, AppError>;
        OfSessions => Option<HashMap<String, super::OfSession>>, timeout = INFINITY;
        PrOfSession => Result<Option<(String, String)>, AppError>, timeout = INFINITY;
        Names => Result<Vec<Named>, AppError>;
        Counted => Result<(), AppError>;
        LargePr => Result<Option<String>, AppError>;
        OwesLook => Result<bool, AppError>;
        NextLook => Result<Option<super::group::stack::Look>, AppError>, timeout = INFINITY;
        Looks => Result<bool, AppError>;
        Looked => Result<bool, AppError>;
        UnderWay => Result<bool, AppError>;
        Cwd => Result<Option<String>, AppError>, timeout = INFINITY;
        SinceReport => Result<crate::proto::anvil::v1::GetSinceReportResponse, AppError>;
        Timings => Result<Vec<Value>, AppError>;
        Dashboard => Result<super::dashboard::Dashboard, AppError>, timeout = INFINITY;
        EventsSince => Result<Vec<super::dashboard::Event>, AppError>, timeout = INFINITY;
        ContactMerged => Result<(), AppError>;
        MoveWork => Result<(), AppError>;
        RemoveWork => Result<(), AppError>;
        Unready => Result<(), AppError>;
        // Starts a CLI.
        SetOrchestration => Result<String, AppError>, timeout = INFINITY;
        OrchestratorAdd => Result<String, AppError>;
        // Starts a CLI.
        FollowUp => Result<String, AppError>, timeout = INFINITY;
        Cover => Result<usize, AppError>;
        ReadFixing => Result<Fixing, AppError>, timeout = INFINITY;
    });
    casts!(GoalsServer, Cast { Ran });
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
        Handle<crate::review::queue::QueueActor>,
        Clock,
        Handle<SettingsActor>,
        Handle<crate::local::checks::LocalChecks>,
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
            queue,
            clock,
            settings,
            checks,
        ): Self::Args,
        ctx: &Ctx<Self>,
    ) -> Result<Self, String> {
        work::watch_ledger(ledger.watch(), ctx);
        work::watch_board(board.watch(), ctx);
        work::watch_sessions(terminals.watch(), ctx);
        let server = Self {
            pool,
            forges,
            ledger,
            board,
            terminals,
            issues,
            queue,
            settings,
            checks,
            busy: HashSet::new(),
            no_container: HashMap::new(),
            stops: HashMap::new(),
            nudges: HashMap::new(),
            plan_calls: HashMap::new(),
            clock,
            work,
            inbox,
            starting: HashSet::new(),
            probes: HashMap::new(),
            noticed: HashSet::new(),
            passed: HashMap::new(),
            told: HashSet::new(),
            holds: HashMap::new(),
            cleanups: HashMap::new(),
            starts: HashMap::new(),
            openings: HashMap::new(),
            closes: HashMap::new(),
            verifies: HashMap::new(),
            merges: HashMap::new(),
            stuck: HashMap::new(),
            adopts: HashMap::new(),
            describes: HashMap::new(),
            continuing: HashSet::new(),
            reported: HashMap::new(),
        };
        let mut server = server;
        server
            .clear_interrupted()
            .await
            .map_err(|e| format!("{e:?}"))?;
        server.fail_unstarted().await;
        server.follow_titles().await;
        server.run_queue(ctx).await;
        // The terminals started first and could ask nothing yet: a list now has them ask, as soon as this runs.
        server.terminals.relist().ok();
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
                self.follow_titles().await;
            }
            work::Info::Proposals(rx) => {
                if let Some(rx) = rx {
                    work::watch_board(rx, me);
                }
            }
            work::Info::Sessions(rx) => {
                if let Some(rx) = rx {
                    work::watch_sessions(rx, me);
                }
            }
            // A failed start stays in `starting`, so it isn't sent again.
            work::Info::Started { goal, n, result } => match result {
                Ok(_) => {
                    self.starting.remove(&goal);
                    if let Err(e) = self.pause_late_start(&goal).await {
                        eprintln!(
                            "anvil: pausing goal {goal} with its stopped queue failed: {e:?}"
                        );
                    }
                }
                Err(e) => self.start_failed(&goal, n, &e).await,
            },
            work::Info::Probed { key, can } => self.probed(key, can, me),
            work::Info::Recheck => {}
            work::Info::Stalled {
                session,
                goal,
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
                            .stalled_typed(&session, &goal, &cwd, attempt, since, &role)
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
            work::Info::GroupStarted { goal, started } => self.group_started(&goal, started).await,
            work::Info::WorkStarted { goal, started } => self.work_started(&goal, started).await,
            work::Info::GroupClosed { goal, closed } => self.group_closed(&goal, closed).await,
            work::Info::StepVerified { goal, ran } => self.step_verified(&goal, ran).await,
            work::Info::Cleaned { goal, cleaned } => self.cleaned(&goal, cleaned).await,
            work::Info::MergesRead { goal, reads } => self.merges_read(&goal, reads, me).await,
            work::Info::Synced {
                goal,
                done,
                holds,
                removals,
                unread,
            } => {
                self.branches_synced(&goal, done, holds, (removals, unread), me)
                    .await
            }
            work::Info::WorktreesRemoved {
                goal,
                removed,
                unread,
            } => self.worktrees_removed(&goal, removed, unread, me).await,
            work::Info::PrOpened { goal, opened } => self.pr_opened(&goal, opened).await,
            work::Info::Adopted { goal, read } => self.adopted(&goal, read).await,
            work::Info::Described { goal, wrote } => self.described(&goal, wrote).await,
        }
        self.run_queue(me).await;
        Flow::Continue
    }
}

/// A goal's start answered once its work session runs in its worktree (`work_started`), or at once when it was refused.
fn started_work<M>(made: Result<Goal, AppError>) -> Reply<GoalsServer, M>
where
    M: Request<GoalsServer, Out = Result<(Goal, String), AppError>>,
{
    let goal = match made {
        Ok(goal) => goal.id,
        Err(e) => return Reply::now(Err(e)),
    };
    Reply::hold(
        move |s: &mut GoalsServer, from| match s.starts.get_mut(&goal) {
            Some(group::Starting::Work { to, .. }) => *to = Some(from),
            _ => from.reply(Err(AppError::Precondition(
                "The goal's start was lost: try again.".into(),
            ))),
        },
    )
}

impl HandleCall<goal::StartSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartSetup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::StartSetup> {
        started_work(
            self.start_setup(&m.issue_id, &m.kind, &m.model, m.setup_by, me)
                .await,
        )
    }
}

impl HandleCall<goal::StartLaneSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartLaneSetup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::StartLaneSetup> {
        started_work(self.start_lane_setup(m.lane, &m.kind, &m.model, me).await)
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
        let proposed = self
            .propose_interview(&m.session, &m.goal, &m.questions)
            .await;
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
        let proposed = self.propose_facts(&m.session, &m.goal, &m.facts).await;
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
        self.plan_calls.insert(m.session.clone(), m.call);
        let proposed = self
            .propose_plan(&m.session, &m.goal, &m.markdown, &m.resolutions)
            .await;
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
        Reply::now(self.accept_correction(&m.goal, &m.issue).await)
    }
}

impl HandleCall<goal::SetPrs> for GoalsServer {
    async fn handle_call(&mut self, m: goal::SetPrs, _: &Ctx<Self>) -> Reply<Self, goal::SetPrs> {
        Reply::now(self.set_prs(&m.goal, m.prs).await)
    }
}

impl HandleCall<goal::Decide> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Decide, me: &Ctx<Self>) -> Reply<Self, goal::Decide> {
        let decided = self.decide(&m).await;
        if decided.is_ok() {
            self.nudges.remove(&m.session);
        }
        match decided {
            Ok(Some(goal)) => self.opens_pr(goal, me).await,
            Ok(None) => Reply::now(Ok(())),
            Err(e) => Reply::now(Err(e)),
        }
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
        let record: Option<Value> = match json {
            Ok(j) => j.and_then(|j| serde_json::from_str(&j).ok()),
            Err(e) => return Reply::now(Err(e.into())),
        };
        let Some(record) = record else {
            return Reply::now(Ok(None));
        };
        let decision = match record["decision"].as_str() {
            Some("approved") => Decision::DECISION_APPROVE,
            Some("approved_with_feedback") => Decision::DECISION_APPROVE_WITH_FEEDBACK,
            Some("denied") => Decision::DECISION_DENY,
            Some("talked_through") => Decision::DECISION_TALK,
            _ => return Reply::now(Ok(None)),
        };
        // An approved group plan whose group isn't marked planned (Anvil stopped between the two): finished now.
        if stage == ProposalKind::Draft.as_str() && decision != Decision::DECISION_DENY {
            let group = record["proposal"]["group"].as_i64().unwrap_or_default();
            let unplanned: Result<Option<String>, sqlx::Error> = sqlx::query_scalar(
                "SELECT session_id FROM goal_groups WHERE goal_id = ? AND n = ? AND state = 'running' \
                 AND planned_ms IS NULL",
            )
            .bind(&goal)
            .bind(group)
            .fetch_optional(self.pool())
            .await;
            let conditions: Vec<String> =
                serde_json::from_value(record["conditions"].clone()).unwrap_or_default();
            let markdown = record["proposal"]["markdown"].as_str().unwrap_or_default();
            match unplanned {
                Ok(Some(session)) => {
                    if let Err(e) = self
                        .start_act(
                            &session,
                            &goal,
                            group,
                            markdown,
                            &conditions,
                            &Actor::System("anvil"),
                        )
                        .await
                    {
                        return Reply::now(Err(e));
                    }
                }
                Ok(None) => {}
                Err(e) => return Reply::now(Err(e.into())),
            }
        }
        Reply::now(Ok(Some(Answer::Decided {
            decision,
            feedback: record["feedback"].as_str().unwrap_or_default().to_owned(),
            json: record["result"].to_string(),
        })))
    }
}

impl HandleCall<goal::CloseSetup> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::CloseSetup,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::CloseSetup> {
        let closed = async {
            let goal = self.setup_goal(&m.session, "").await?;
            self.close_setup(&goal).await
        };
        match closed.await {
            Ok(goal) => self.opens_pr(goal, me).await,
            Err(e) => Reply::now(Err(e)),
        }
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

impl HandleCall<goal::PrCommented> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::PrCommented,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::PrCommented> {
        let recorded = async {
            let mut tx = crate::begin(self.pool()).await?;
            let change = Change {
                subject: Subject::Goal,
                id: &m.goal,
                action: m.comment.action(),
                from: Value::Null,
                to: json!({ "pr": m.number }),
            };
            ledger::record(&mut tx, &Actor::Session(m.session), change).await?;
            self.ledger.commit(tx).await
        };
        Reply::now(recorded.await)
    }
}

impl HandleCall<goal::ResumeWork> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ResumeWork,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::ResumeWork> {
        let resumed = async {
            let goal: Option<String> =
                sqlx::query_scalar("SELECT id FROM goals WHERE session_id = ? LIMIT 1")
                    .bind(&m.session)
                    .fetch_optional(self.pool())
                    .await?;
            // One that ended comes back only while its goal goes on: the final gate and the PR are this session's.
            if !self.terminals.purpose_live(&m.session).await? {
                let ready: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM goals WHERE session_id = ? AND progress = 'ready')",
                )
                .bind(&m.session)
                .fetch_one(self.pool())
                .await?;
                if !ready {
                    return Err(AppError::Precondition(
                        "That session's goal is over, or goes on in another session.".into(),
                    ));
                }
            }
            // A work session no goal names any more (a restart's took over) resumes as it was.
            match goal {
                Some(goal) => {
                    let driver = self.driver_for(&goal).await?;
                    self.terminals.resume_as(&m.session, driver).await
                }
                None => self.terminals.resume_purpose(&m.session).await,
            }
        };
        Reply::now(resumed.await)
    }
}

impl HandleCall<goal::End> for GoalsServer {
    async fn handle_call(&mut self, m: goal::End, me: &Ctx<Self>) -> Reply<Self, goal::End> {
        let actor = m.session.map_or(Actor::Reader, Actor::Session);
        if self.cleanups.contains_key(&m.id) {
            return Reply::now(Err(AppError::Precondition(
                "This goal is being cancelled or ended already.".into(),
            )));
        }
        // A finish_group or run_tests is stopped by the end; a start, verify or close can't be: it ends first.
        if self.busy_unstoppable(&m.id) {
            return Reply::now(Err(AppError::Precondition(
                "This goal's group is starting, closing or verifying a step: End goal once that is over.".into(),
            )));
        }
        // Read before the end carries them: what the cleanup cancels, and the kept worktree of the groups that closed or
        // merged (nothing removes it later).
        let read = async {
            let running = self.running_groups(&m.id).await?;
            let kept: Vec<(i64, String, String)> = sqlx::query_as(
                "SELECT gg.n, gg.worktree, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                 WHERE gg.goal_id = ? AND gg.state IN ('closed', 'done') AND gg.worktree != ''",
            )
            .bind(&m.id)
            .fetch_all(self.pool())
            .await?;
            Ok::<_, AppError>((running, kept))
        };
        let (running, kept) = match read.await {
            Ok(read) => read,
            Err(e) => return Reply::now(Err(e)),
        };
        // A group merged since the last look is done, not carried: read beside the end, which waits for no forge.
        if !self.merges.contains_key(&m.id)
            && let Err(e) = self.check_merges(&m.id, me).await
        {
            eprintln!(
                "anvil: checking goal {}'s PRs at its end failed: {e:?}",
                m.id
            );
        }
        let to = GoalEnd::Ended {
            reason: m.reason,
            carry: true,
        };
        match self.transition(&m.id, to, &actor).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Reply::now(Err(AppError::Precondition(
                    "Only a goal that is set up and not finished can be ended.".into(),
                )));
            }
            Err(e) => return Reply::now(Err(e)),
        }
        let work = self.end_cleanup(&m.id, running, kept, &actor).await;
        self.clean_up(&m.id, work, me);
        let goal = m.id;
        Reply::hold(move |s: &mut Self, from| {
            s.cleanups.insert(goal, Cleanup::End(from));
        })
    }
}

impl HandleCall<goal::ContinueFrom> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::ContinueFrom,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::ContinueFrom> {
        started_work(self.continue_from(&m.id, &m.kind, &m.model, me).await)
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
    model: String,
    progress: String,
    prs: Prs,
    setup_by: SetupBy,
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
            model: r.try_get("model")?,
            progress: r.try_get("progress")?,
            prs: Prs::parse(r.try_get("prs")?)
                .ok_or_else(|| sqlx::Error::Decode("a goal's prs is not a known choice".into()))?,
            setup_by: SetupBy::parse(r.try_get("setup_by")?).ok_or_else(|| {
                sqlx::Error::Decode("a goal's setup_by is not a known one".into())
            })?,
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
    String,
    bool,
    String,
);

/// A step's run as its row keeps it: no command, no run.
pub(super) fn step_run(command: &str, passed: bool, output: &str) -> Option<StepRun> {
    (!command.is_empty()).then(|| StepRun {
        command: command.to_owned(),
        passed,
        output: output.to_owned(),
        ..Default::default()
    })
}

const COLUMNS: &str = "id, issue_id, lane_id, continues_id, session_id, slug, title, cwd, kind, model, progress, prs, setup_by, \
                       ended_reason, created_ms, updated_ms";

/// A goal's row by id, read through the pool (used off the actor loop too).
async fn row_by_id(pool: &SqlitePool, id: &str) -> Result<Row, AppError> {
    sqlx::query_as(&format!("SELECT {COLUMNS} FROM goals WHERE id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::Invalid("No such goal.".into()))
}

/// A goal's proto from its row: its issue's title, the goal that continues it and where it is.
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
    let state = match Progress::parse(&r.progress) {
        Some(p) => gate::state_of(pool, &r.id, p).await?.as_str(),
        None => "",
    };
    Ok(Goal {
        state: state.into(),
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
        model: r.model,
        progress: r.progress,
        prs: match r.prs {
            Prs::PerGroup => GoalPrs::GOAL_PRS_PER_GROUP,
            Prs::WholeGoal => GoalPrs::GOAL_PRS_WHOLE_GOAL,
        }
        .into(),
        setup_by: match r.setup_by {
            SetupBy::WorkSession => GoalSetupBy::GOAL_SETUP_BY_WORK_SESSION,
            SetupBy::Repository => GoalSetupBy::GOAL_SETUP_BY_REPOSITORY,
        }
        .into(),
        ended_reason: r.ended_reason,
        created_ms: r.created_ms,
        updated_ms: r.updated_ms,
        ..Default::default()
    })
}

/// A goal's latest stage of a kind: its number and JSON.
async fn latest(
    pool: &SqlitePool,
    goal: &str,
    stage: &str,
) -> Result<Option<(i64, Value)>, AppError> {
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT n, json FROM goal_stages WHERE goal_id = ? AND stage = ? ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .bind(stage)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(n, j)| (n, serde_json::from_str(&j).unwrap_or_default())))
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

    /// Creates the goal and starts it: its worktree and branch, then its work session there, off the loop
    /// (`work_started` records it and answers whoever waits). An open issue moves to in progress with it. A start that
    /// fails leaves the goal `setup_failed` (kept, never deleted, and out of every list and check), its worktree gone
    /// and the issue as it was.
    /// `new.slug` is the name to make a free slug from; `new.progress` is `Setup`. No `prompt`: no work session starts,
    /// a repository session sets the goal up.
    async fn create(
        &mut self,
        new: NewGoal<'_>,
        prompt: Option<String>,
        me: &Ctx<Self>,
    ) -> Result<Goal, AppError> {
        let (cwd, kind, model) = (new.cwd, new.kind, new.model);
        let parsed = Kind::parse(kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| AppError::Invalid(format!("Set up with claude or pi, not {kind:?}.")))?;
        // Everything that can fail before the start runs before the row exists.
        let command = self.terminals.command(parsed).await?;
        let slug = self.free_slug(cwd, &slugify(new.slug)).await?;
        let mut tx = crate::begin(self.pool()).await?;
        let id = self
            .insert_goal(&mut tx, NewGoal { slug: &slug, ..new })
            .await?;
        self.ledger.commit(tx).await?;
        let made = async {
            let goal = self.goal(&id).await?;
            let keys = self.goal_issue(&goal).await?;
            let driver = self.driver_for(&id).await?;
            Ok::<_, AppError>((goal, keys, driver))
        }
        .await;
        let (goal, keys, driver) = match made {
            Ok(m) => m,
            Err(e) => {
                let why = format!("{e:?}");
                self.transition(&id, GoalEnd::SetupFailed { why }, &Actor::Reader)
                    .await?;
                return Err(e);
            }
        };
        let prefix = crate::local::issues::branch_prefix(&keys.key);
        let job = group::WorkJob {
            goal: id.clone(),
            cwd: cwd.to_owned(),
            path: group::worktree_path(&self.data_dir(), &id, 1, cwd),
            branch: format!("{prefix}{}-1", goal.slug),
            kind: parsed,
            command,
            model: model.to_owned(),
            prompt,
            data: self.data_dir(),
            driver,
        };
        // Busy in the loop: End and a closed issue wait for the start, which `link_session` then refuses.
        self.busy.insert(id.clone());
        let task = tokio::spawn(job.run(
            me.handle(),
            self.pool.clone(),
            self.forges.clone(),
            self.terminals.clone(),
        ));
        let waited = id.clone();
        me.monitor(task, move |got| work::Info::WorkStarted {
            goal: waited,
            started: got.map_err(|e| e.to_string()),
        });
        self.starts.insert(
            id,
            group::Starting::Work {
                to: None,
                goal: Box::new(goal.clone()),
            },
        );
        Ok(goal)
    }

    /// A goal's start, back from off the loop (`Err`: its task stopped): its work session linked to the goal, only
    /// while the goal is still in setup, and whoever waits answered. A start that can't be recorded ends its session
    /// and fails the goal, and its worktree goes.
    pub(super) async fn work_started(
        &mut self,
        goal: &str,
        started: Result<Result<Option<String>, AppError>, String>,
    ) {
        self.busy.remove(goal);
        let made = match self.starts.remove(goal) {
            Some(group::Starting::Work { to, goal: made }) => (to, made),
            Some(other) => {
                self.starts.insert(goal.to_owned(), other);
                eprintln!("anvil: goal {goal}'s start came back while a group start waits");
                return;
            }
            None => {
                eprintln!("anvil: goal {goal}'s start came back with nobody waiting for it");
                return;
            }
        };
        let (to, made) = made;
        let recorded = match started {
            Err(e) => Err(AppError::Precondition(format!("The start stopped: {e}"))),
            Ok(Err(e)) => Err(e),
            Ok(Ok(None)) => self
                .set_up_by_repository(goal)
                .await
                .map(|()| String::new()),
            Ok(Ok(Some(session))) => match self.link_session(goal, &session).await {
                Ok(()) => Ok(session),
                Err(e) => {
                    if let Err(u) = self.terminals.end(&session, "cancelled").await {
                        eprintln!("anvil: ending an unlinked work session failed: {u:?}");
                    }
                    Err(e)
                }
            },
        };
        if let Err(e) = &recorded {
            let why = format!("{e:?}");
            match self
                .transition(goal, GoalEnd::SetupFailed { why }, &Actor::Reader)
                .await
            {
                Ok(Some(_)) => {}
                // Not in setup any more: transition removed nothing, so the start's worktree goes here.
                Ok(None) => self.drop_setup_worktree(goal, &made.cwd).await,
                Err(u) => eprintln!("anvil: marking goal {goal} whose start failed: {u:?}"),
            }
        }
        let reply = match recorded {
            Ok(session) => match self.goal(goal).await {
                Ok(g) => Ok((g, session)),
                Err(_) => Ok((*made, session)),
            },
            Err(e) => Err(e),
        };
        match to {
            Some(to) => to.reply(reply),
            None => {
                if let Err(e) = reply {
                    eprintln!("anvil: starting goal {goal} failed: {e:?}");
                }
            }
        }
    }

    /// Goals a restart caught while they started (in setup with no work session linked): failed, and their worktrees
    /// gone, so their issues can be set up again. One its repository session sets up has none, and stays: it is marked
    /// so only once its worktree is there.
    async fn fail_unstarted(&self) {
        let stuck: Result<Vec<String>, sqlx::Error> = sqlx::query_scalar(
            "SELECT id FROM goals WHERE progress = ? AND COALESCE(session_id, '') = '' AND setup_by = ?",
        )
        .bind(Progress::Setup.as_str())
        .bind(SetupBy::WorkSession.as_str())
        .fetch_all(self.pool())
        .await;
        let stuck = match stuck {
            Ok(ids) => ids,
            Err(e) => {
                eprintln!("anvil: reading goals left starting failed: {e:?}");
                return;
            }
        };
        for goal in stuck {
            let why = "Anvil stopped while the goal started.".to_owned();
            if let Err(e) = self
                .transition(&goal, GoalEnd::SetupFailed { why }, &Actor::Reader)
                .await
            {
                eprintln!("anvil: failing goal {goal} left starting failed: {e:?}");
            }
        }
    }

    /// The worktree made at `goal`'s start, when no group owns it: removed off the loop (`remove_setup_worktree`).
    pub(super) async fn drop_setup_worktree(&self, goal: &str, cwd: &str) {
        let unused = self.unstarted_pr(goal).await.unwrap_or_else(|e| {
            eprintln!("anvil: reading goal {goal}'s PR failed: {e:?}");
            None
        });
        self.drop_unowned_worktree(goal, cwd, unused.map(|(_, url)| url))
            .await;
    }

    /// The worktree made at the goal's start, removed when no group owns it, after its `unused` PR is withdrawn.
    pub(super) async fn drop_unowned_worktree(
        &self,
        goal: &str,
        cwd: &str,
        unused: Option<String>,
    ) {
        let path = group::worktree_path(&self.data_dir(), goal, 1, cwd);
        let owned: Result<bool, sqlx::Error> = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND worktree = ?)",
        )
        .bind(goal)
        .bind(path.to_string_lossy().as_ref())
        .fetch_one(self.pool())
        .await;
        match owned {
            Ok(false) if path.is_dir() => {
                let (pool, forges, data) =
                    (self.pool.clone(), self.forges.clone(), self.data_dir());
                let (goal, cwd) = (goal.to_owned(), cwd.to_owned());
                tokio::spawn(async move {
                    // The PR first: its branch is read from the worktree.
                    if let Some(url) = unused {
                        group::withdraw_pr(pool, forges, cwd.clone(), path.clone(), url).await;
                    }
                    group::remove_setup_worktree(goal, cwd, path, data).await;
                });
            }
            Ok(_) => {}
            Err(e) => eprintln!("anvil: reading goal {goal}'s groups failed: {e:?}"),
        }
    }

    /// The goal's PR while group 1 never started on it: the goal's folder and the PR's url.
    pub(super) async fn unstarted_pr(
        &self,
        goal: &str,
    ) -> Result<Option<(String, String)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT g.cwd, gg.pr_url FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ? AND gg.n = 1 AND gg.state IN ('not_started', 'carried') AND gg.worktree = '' \
             AND gg.pr_url != ''",
        )
        .bind(goal)
        .fetch_optional(self.pool())
        .await
    }

    /// Set up goal on a saved issue (Start goal, goal_create): its work session gets the issue as its prompt. Refused
    /// for a bug, which runs as a one-shot.
    pub(super) async fn start_setup(
        &mut self,
        issue_id: &str,
        kind: &str,
        model: &str,
        setup_by: SetupBy,
        me: &Ctx<Self>,
    ) -> Result<Goal, AppError> {
        let got = self.startable(issue_id).await?;
        if issue_type(&got)? == IssueType::Bug {
            return Err(AppError::Precondition(BUG_GOAL.into()));
        }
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
        let prompt = format!(
            "Use the goal-setup skill. Set up a goal for this issue ({issue_id}; issue_history reads its whole \
             record).\n\n# {}\n\n{}{feedback}{}",
            issue.title,
            issue.body.trim(),
            crate::local::issues::comments(&got.events)
        );
        let owner = Owner::Issue(issue_id.to_owned());
        let new = NewGoal {
            owner: &owner,
            continues: None,
            slug: &issue.title,
            title: &issue.title,
            cwd: &issue.cwd,
            kind,
            model,
            progress: Progress::Setup,
        };
        self.create(
            new,
            (setup_by == SetupBy::WorkSession).then_some(prompt),
            me,
        )
        .await
    }

    /// Set up goal on a lane: a setup session whose prompt is the lane's name, goal statement and issues in the lane's
    /// order. A lane issue with a live goal of its own is listed as running separately, and its goal left alone.
    async fn start_lane_setup(
        &mut self,
        lane_id: i64,
        kind: &str,
        model: &str,
        me: &Ctx<Self>,
    ) -> Result<Goal, AppError> {
        let page = self.issues.lane(lane_id).await?;
        let lane = page.lane.as_option().cloned().unwrap_or_default();
        if lane.archived {
            return Err(AppError::Precondition(format!(
                "Lane {} is archived: unarchive it to set up its goal.",
                lane.name
            )));
        }
        let live: Option<String> = sqlx::query_scalar(
            "SELECT slug FROM goals WHERE lane_id = ? AND progress IN (?, ?) LIMIT 1",
        )
        .bind(lane_id)
        .bind(Progress::Setup.as_str())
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
        let owner = Owner::Lane(lane_id);
        let new = NewGoal {
            owner: &owner,
            continues: None,
            slug: &lane.name,
            title: &lane.name,
            cwd: &page.path,
            kind,
            model,
            progress: Progress::Setup,
        };
        self.create(new, Some(prompt), me).await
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
                "SELECT slug FROM goals WHERE issue_id = ? AND progress IN (?, ?) LIMIT 1",
            )
            .bind(id)
            .bind(Progress::Setup.as_str())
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
        self.refuse_live(issue_id).await?;
        Ok(got)
    }

    /// One live goal per issue: refused while one is set up or worked on.
    async fn refuse_live(&self, issue_id: &str) -> Result<(), AppError> {
        let live: Option<String> = sqlx::query_scalar(
            "SELECT id FROM goals WHERE issue_id = ? AND progress IN (?, ?) LIMIT 1",
        )
        .bind(issue_id)
        .bind(Progress::Setup.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_optional(self.pool())
        .await?;
        if live.is_some() {
            return Err(AppError::Precondition(
                "This issue already has a goal being set up or worked on.".into(),
            ));
        }
        Ok(())
    }

    /// An issue that can be worked on: saved, and open or in progress.
    async fn workable(
        &self,
        issue_id: &str,
    ) -> Result<crate::proto::anvil::v1::GetIssueResponse, AppError> {
        let got = self.issues.get(issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        if issue.progress != "saved" {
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
    /// the Settings command is wrong. Its id.
    async fn one_shot_goal(
        &self,
        issue_id: &str,
        kind: &str,
        model: &str,
        open_pr: bool,
    ) -> Result<String, AppError> {
        let parsed = Kind::parse(kind)
            .filter(|k| *k != Kind::Shell)
            .ok_or_else(|| {
                AppError::Invalid(format!("One-shot with claude or pi, not {kind:?}."))
            })?;
        self.terminals.command(parsed).await?;
        let got = self.startable(issue_id).await?;
        let issue = got.issue.as_option().cloned().unwrap_or_default();
        // Kept in Anvil, it needs no Forgejo.
        let open_there = open_pr && !crate::forge::keeps_prs(&self.forges, &issue.cwd).await?;
        if open_there
            && crate::local::issues::repo_of(self.pool(), &issue.cwd)
                .await
                .is_empty()
        {
            return Err(AppError::Precondition(
                "Open PR at start needs the repository's origin on the Forgejo Anvil is signed in to.".into(),
            ));
        }
        // The PR opens after the push: refuse a missing sign-in now, before a goal, a session or a branch exists.
        if open_there {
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
        let id = self
            .insert_goal(
                &mut tx,
                NewGoal {
                    owner: &Owner::Issue(issue_id.to_owned()),
                    continues: None,
                    slug: &slug,
                    title: &issue.title,
                    cwd: &issue.cwd,
                    kind,
                    model,
                    progress: Progress::Ready,
                },
            )
            .await?;
        self.insert_one_group(&mut tx, &id, &issue.title, &plan)
            .await?;
        self.ledger.commit(tx).await?;
        Ok(id)
    }

    /// The goal `session` sets up: a work session's own, or the one a repository session names (`named`), which that
    /// repository's sessions set up and no work session does.
    pub(super) async fn setup_goal(&self, session: &str, named: &str) -> Result<String, AppError> {
        let refuse = |why: String| Err(AppError::Precondition(why));
        let own: Option<String> =
            sqlx::query_scalar("SELECT id FROM goals WHERE session_id = ? AND progress = 'setup'")
                .bind(session)
                .fetch_optional(self.pool())
                .await?;
        if let Some(own) = own {
            if named.is_empty() || named == own {
                return Ok(own);
            }
            return refuse("A work session proposes only for its own goal.".into());
        }
        let Some((_, repo)) = self.terminals.purpose_session(session, Purpose::Repo).await else {
            return refuse("This session sets up no goal.".into());
        };
        if named.is_empty() {
            return refuse("Name the goal this repository session sets up, in `goal`.".into());
        }
        let row = self.row(named).await?;
        if crate::local::main_checkout(&row.cwd).await.ok().as_deref() != Some(repo.as_str()) {
            return refuse(format!(
                "That belongs to {}, not to this session's repository {repo}.",
                row.cwd
            ));
        }
        match (Progress::parse(&row.progress), row.setup_by) {
            (Some(Progress::Setup), SetupBy::Repository) => Ok(row.id),
            (Some(Progress::Setup), SetupBy::WorkSession) => refuse(format!(
                "Goal {} is set up by its own work session.",
                row.slug
            )),
            (progress, _) => refuse(format!(
                "Goal {} is no longer in setup ({}).",
                row.slug,
                progress.map_or(row.progress.as_str(), |p| p.words())
            )),
        }
    }

    /// One card per goal: refused while another session's proposal for `goal` waits for the reader.
    fn one_card(&self, session: &str, goal: &str) -> Result<(), AppError> {
        let list = self.board.watch();
        let waits = list
            .borrow()
            .proposals
            .iter()
            .any(|p| p.goal_id == goal && p.session_id != session);
        if waits {
            return Err(AppError::Precondition(
                "Another session's proposal for this goal waits for the reader already.".into(),
            ));
        }
        Ok(())
    }

    /// A setup session owes its next proposal while it sets up a goal and nothing waits on the reader, from its first
    /// proposal on: before it, the session grills the reader in its terminal, ending its turn with each question. An
    /// open propose_plan call is that proposal: the plan council may still be reading it. While the reader talks it
    /// through with the session, it owes nothing either.
    async fn setup_owed(&self, session: &str) -> Result<Option<OwedItem>, AppError> {
        let call = self.plan_calls.get(session);
        if call.is_some_and(|call| call.strong_count() > 0) {
            return Ok(None);
        }
        let goal: Option<String> = sqlx::query_scalar(
            "SELECT id FROM goals WHERE session_id = ? AND progress = 'setup' \
             AND EXISTS (SELECT 1 FROM goal_stages WHERE goal_id = goals.id)",
        )
        .bind(session)
        .fetch_optional(self.pool())
        .await?;
        let Some(goal) = goal else {
            return Ok(None);
        };
        if gate::talking(self.pool(), &goal).await? {
            return Ok(None);
        }
        Ok(Some(OwedItem {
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
            Purpose::Council => self.council_owed(session).await,
            // A work session owes its group's steps while it builds one, else its setup's next proposal.
            Purpose::Work => match self.group_owed(session).await? {
                Some(owed) => Ok(Some(owed)),
                None => self.setup_owed(session).await,
            },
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
        if item.owed == Owed::RecordCouncil {
            self.end_council(&item.goal).await?;
        }
        let role = match &item.owed {
            Owed::RecordReview => {
                format!("review session for group {} of \"{title}\"", item.group)
            }
            Owed::RecordCouncil => format!("plan council of \"{title}\""),
            Owed::CompleteStep(_) | Owed::FinishGroup | Owed::ProposeSteps => {
                format!("work session for group {} of \"{title}\"", item.group)
            }
            Owed::FinalGate | Owed::WriteDescription => format!("work session of \"{title}\""),
            Owed::Proposal => format!("goal-setup session for \"{title}\""),
        };
        let subject = format!("A session stopped while it owed {owed}");
        let body = format!(
            "Session {session} ({role}) owed {owed} and was nudged twice; Anvil has stopped nudging it.{}",
            if review_failed {
                " The review failed: call finish_group again to run a new review."
            } else if item.owed == Owed::RecordCouncil {
                " The plan goes to you without its report."
            } else {
                " Call it, or check its session, to carry on."
            }
        );
        self.inbox
            .notice(
                &cwd,
                Settles::Work(item.goal.clone()),
                // The plan goes on without its council.
                item.owed != Owed::RecordCouncil,
                &subject,
                body,
                vec![],
            )
            .await?;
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
        // or talked-through one made again unchanged is a new proposal: the reader looks again. So is one from another
        // session, or from a run that was cancelled (a group started again plans anew).
        let last: Option<(i64, String, String, String)> = sqlx::query_as(
            "SELECT n, markdown, COALESCE(json_extract(json, '$.decision'), ''), \
             COALESCE(json_extract(json, '$.session'), '') FROM goal_stages \
             WHERE goal_id = ? AND stage = ? AND json_extract(json, '$.cancelled') IS NULL ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .bind(stage)
        .fetch_optional(self.pool())
        .await?;
        if let Some((n, ..)) = last.filter(|(_, md, decision, by)| {
            md == markdown
                && !matches!(decision.as_str(), "denied" | "talked_through")
                && by == session
        }) {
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
        latest(self.pool(), goal, stage).await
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

    async fn accept_correction(&self, goal: &str, issue: &str) -> Result<(), AppError> {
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
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await
    }

    /// Whether `goal` began as a one-shot, as its `created` event says.
    async fn was_one_shot(&self, goal: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'created' \
             AND json_extract(to_json, '$.oneShot'))",
        )
        .bind(goal)
        .fetch_one(self.pool())
        .await
    }

    /// Whether the reader ever accepted `goal`'s facts, an empty list too: false for a one-shot, which has no setup.
    async fn facts_accepted(&self, goal: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goal_stages WHERE goal_id = ? AND stage = 'facts' \
             AND json_extract(json, '$.decision') IN ('approved', 'approved_with_feedback'))",
        )
        .bind(goal)
        .fetch_one(self.pool())
        .await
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
                json!({ "id": f["id"], "text": text, "automated": f["automated"] == true, "test": f["test"] })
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
        named: &str,
        questions: &Value,
    ) -> Result<Proposal, AppError> {
        let goal = self.setup_goal(session, named).await?;
        self.one_card(session, &goal)?;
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
    async fn propose_facts(
        &self,
        session: &str,
        named: &str,
        facts: &Value,
    ) -> Result<Proposal, AppError> {
        let goal = self.setup_goal(session, named).await?;
        self.one_card(session, &goal)?;
        let list = facts.as_array().filter(|f| !f.is_empty()).ok_or_else(|| {
            AppError::Invalid("Send at least one fact: [{id, text, automated, test}].".into())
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
                    "Each fact needs its own id and a text: [{id, text, automated, test}].".into(),
                ));
            }
            let test = f["test"].as_str().unwrap_or_default().trim();
            if !fact_test_named(test) {
                return Err(AppError::Invalid(format!(
                    "fact {id} names no test: give its `test` as `<file> › <test name>`, or `{BY_HAND}`."
                )));
            }
            md += &format!(
                "{id}. {text}{} — test: {test}\n",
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
    /// Then the plan council reads it (`councilled`): `None` until it is over.
    async fn propose_plan(
        &self,
        session: &str,
        named: &str,
        markdown: &str,
        resolutions: &[Resolution],
    ) -> Result<Option<Proposal>, AppError> {
        let goal = self.setup_goal(session, named).await?;
        self.one_card(session, &goal)?;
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
        // The paths as the goal's worktree has them, where its work session reads the code.
        let root = group::worktree_path(&self.data_dir(), &goal, 1, &cwd);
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
        let Some(council) = self
            .councilled(session, &goal, &root, &facts, markdown, resolutions)
            .await?
        else {
            return Ok(None);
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
        let mut json = serde_json::to_value(&parsed).expect("serializes");
        json["council"] = council.card();
        Ok(Some(self.put_up(
            session,
            &goal,
            ProposalKind::Plan,
            n,
            Proposal {
                title: "Plan".into(),
                body: markdown.to_owned(),
                body_html: anvil_core::markdown::render(markdown, &Default::default(), 1),
                json: json.to_string(),
                ..Default::default()
            },
        )))
    }

    /// The reader's decision on a setup session's waiting proposal: recorded with its stage, and sent to the agent.
    async fn decide(&self, m: &goal::Decide) -> Result<Option<String>, AppError> {
        let goal::Decide {
            session,
            card,
            feedback,
            result,
            conditions,
            by,
            ..
        } = m;
        let (decision, prs) = (m.decision, m.prs);
        let w = word(decision).ok_or_else(|| AppError::Invalid("Choose a decision.".into()))?;
        let Some(p) = self
            .board
            .answered(session, card)
            .await?
            .filter(|p| !matches!(ProposalKind::of(p), None | Some(ProposalKind::Issue)))
        else {
            return Err(AppError::Precondition(
                "No goal proposal is waiting in that session.".into(),
            ));
        };
        let kind = ProposalKind::of(&p);
        let approved = w.starts_with("approved");
        if decision == Decision::DECISION_TALK
            && !matches!(
                kind,
                Some(ProposalKind::Interview | ProposalKind::Facts | ProposalKind::Plan)
            )
        {
            return Err(AppError::Precondition(
                "Only a goal setup's interview, facts or plan can be talked through.".into(),
            ));
        }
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
        if prs.is_some() {
            let groups = serde_json::from_str::<Value>(&p.json)
                .ok()
                .and_then(|j| j["groups"].as_array().map(Vec::len))
                .unwrap_or_default();
            if kind != Some(ProposalKind::Plan) || !approved || groups < 2 {
                return Err(AppError::Precondition(
                    "How many pull requests the goal opens is chosen only with an approved plan of two or more groups."
                        .into(),
                ));
            }
        }
        let result: Value = if kind == Some(ProposalKind::Plan) {
            prs.map_or(Value::Null, |p| json!({ "prs": p.as_str() }))
        } else if result.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(result)
                .map_err(|e| AppError::Invalid(format!("The answer is not JSON: {e}")))?
        };
        // A group plan that changes its facts changes what the goal makes true: the reader's alone.
        if kind == Some(ProposalKind::Draft) && matches!(by, Actor::Session(_)) && readers_alone(&p)
        {
            return Err(AppError::Precondition(
                "A group plan that changes its facts is the reader's to decide, on the goal page: Anvil leaves it \
                 waiting for them."
                    .into(),
            ));
        }
        let result = self
            .record_decision(&p, decision, feedback, result, &conditions, by)
            .await?;
        let answer = Answer::Decided {
            decision,
            feedback: feedback.trim().to_owned(),
            json: result.to_string(),
        };
        if !self.board.answer(session, card, answer).await? {
            return Err(AppError::Precondition(
                "No goal proposal is waiting in that session.".into(),
            ));
        }
        // The reader decides the plan and the pull request, nothing in between: a setup is done once its plan is
        // approved, with no Close. Its work session stays: it builds the groups once each one's plan is approved.
        if ProposalKind::of(&p) == Some(ProposalKind::Plan)
            && w.starts_with("approved")
            && let Some((Purpose::Work | Purpose::Repo, _)) =
                self.terminals.purpose_state(session).await?
        {
            return self.close_setup(&p.goal_id).await.map(Some);
        }
        Ok(None)
    }

    /// The recording half of a decision on proposal `p`: the stage's decision and its ledger event, an approved group
    /// plan's steps, written plan and planned mark, an approved verify's command. What the waiting call is answered
    /// with: the decision's result.
    pub(super) async fn record_decision(
        &self,
        p: &Proposal,
        decision: Decision,
        feedback: &str,
        result: Value,
        conditions: &[String],
        by: &Actor,
    ) -> Result<Value, AppError> {
        let kind = ProposalKind::of(p);
        let session = p.session_id.as_str();
        let w = word(decision).ok_or_else(|| AppError::Invalid("Choose a decision.".into()))?;
        let approved = w.starts_with("approved");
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
        let mut result = result;
        if kind == Some(ProposalKind::Facts) {
            carry_tests(&mut result, &record["proposal"]);
        }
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
                    plan::with_conditions(raw, n as u32, after, conditions)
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
            approve_steps(&mut tx, &p.goal_id, &record["proposal"], conditions, by).await?;
        }
        if kind == Some(ProposalKind::Verify) && approved {
            approve_verify(&mut tx, &p.goal_id, &record["proposal"], by).await?;
        }
        self.ledger.commit(tx).await?;
        // A group's approved plan is written for its session, and the group marked planned, before the session hears.
        if kind == Some(ProposalKind::Draft) && approved {
            let group = record["proposal"]["group"].as_i64().unwrap_or_default();
            let markdown = record["proposal"]["markdown"].as_str().unwrap_or_default();
            self.start_act(session, &p.goal_id, group, markdown, conditions, by)
                .await?;
        }
        Ok(record["result"].clone())
    }

    /// Close on a setup session: the approved plan's groups and steps are stored and the goal is ready.
    /// The approved plan's groups and steps stored, the goal ready: its id, for its PR to open (`opens_pr`).
    /// The choice made with the approval is read from its record, whichever call closes; none keeps the goal's own.
    async fn close_setup(&self, goal: &str) -> Result<String, AppError> {
        let goal = goal.to_owned();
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
        self.plan_ready(&mut tx, &goal, &parsed).await?;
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
        let change = Change {
            subject: Subject::Goal,
            id: &goal,
            action: "progress",
            from: json!({ "progress": "setup" }),
            to: json!({ "progress": "ready", "groups": parsed.groups.len() }),
        };
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        let chosen = record["result"]["prs"].as_str().and_then(Prs::parse);
        let default = (parsed.groups.len() > 1).then_some(Prs::PerGroup);
        if let Some(prs) = chosen.or(default) {
            self.store_prs(&mut tx, &goal, prs).await?;
        }
        self.ledger.commit(tx).await?;
        Ok(goal)
    }

    /// Changes how many pull requests a ready goal opens, for its groups not started.
    async fn set_prs(&self, goal: &str, prs: Prs) -> Result<Goal, AppError> {
        let row = self.row(goal).await?;
        let (groups, left): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*), COUNT(CASE WHEN state = 'not_started' THEN 1 END) FROM goal_groups WHERE goal_id = ?",
        )
        .bind(goal)
        .fetch_one(self.pool())
        .await?;
        let refused = if Progress::parse(&row.progress) != Some(Progress::Ready) {
            Some("Only a goal being worked on can change how many pull requests it opens.")
        } else if groups < 2 {
            Some("A goal of one group opens one pull request.")
        } else if left == 0 {
            Some("Every group of this goal has started: the change would reach none.")
        } else {
            None
        };
        if let Some(why) = refused {
            return Err(AppError::Precondition(why.into()));
        }
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state = 'running')",
        )
        .bind(goal)
        .fetch_one(self.pool())
        .await?;
        // A start under way has read the choice already, and joins the pull request this would end.
        if self.busy.contains(goal) && !running {
            return Err(AppError::Precondition(
                "This goal is busy (a group is starting): try again in a moment.".into(),
            ));
        }
        let mut tx = crate::begin(self.pool()).await?;
        self.store_prs(&mut tx, goal, prs).await?;
        let ended = prs == Prs::PerGroup && !running && self.end_shared_pr(&mut tx, goal).await?;
        self.ledger.commit(tx).await?;
        if ended {
            self.gate_comes_first(goal).await?;
        }
        self.goal(goal).await
    }

    /// The closed groups' shared pull request ended (`set_prs`): its gate comes before the next group, so the work session
    /// is told, or the reader when it has ended.
    async fn gate_comes_first(&self, goal: &str) -> Result<(), AppError> {
        match self.live_work_session(goal).await? {
            Some((session, _)) => group::tell(
                self.terminals.clone(),
                session,
                "[Anvil] Each group left opens its own pull request now, so the closed groups' one ends here: call \
                 final_gate, then write_pr_description, whose answer starts the next group."
                    .into(),
            ),
            None => gate::waits(self.pool(), &self.terminals, &self.inbox, goal).await?,
        }
        Ok(())
    }

    /// Cancel on a setup session: the goal stays, "setup cancelled"; its issue can be set up again. An issue this setup
    /// moved to in progress is open again, as after a failed setup (`setup_failed`).
    async fn cancel_setup(&self, session: &str) -> Result<(), AppError> {
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM goals WHERE session_id = ? AND progress = ?")
                .bind(session)
                .bind(Progress::Setup.as_str())
                .fetch_all(self.pool())
                .await?;
        for id in ids {
            self.transition(&id, GoalEnd::SetupCancelled, &Actor::Reader)
                .await?;
        }
        self.board.withdraw(session).await;
        Ok(())
    }

    /// Ends every unfinished goal whose issue was closed: a goal never outlives its issue's close. Nothing is carried
    /// forward. A goal waiting only
    /// on its closed groups' merges has them checked off the loop first: merged, it is done, not ended.
    async fn end_closed_issue_goals(&mut self, me: &Ctx<Self>) -> Result<(), AppError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, issue_id FROM goals WHERE issue_id IS NOT NULL AND progress IN (?, ?, ?, ?)",
        )
        .bind(Progress::Setup.as_str())
        .bind(Progress::SetupFailed.as_str())
        .bind(Progress::SetupCancelled.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_all(self.pool())
        .await?;
        for (id, issue_id) in rows {
            // A merge check under way ends the goal after its check, unless a start, verify, close or cleanup is
            // under way by then; those are waited out here too, and the next pass ends the goal.
            if let Some(check) = self.merges.get_mut(&id) {
                check.end = true;
                continue;
            }
            if self.cleanups.contains_key(&id) || self.busy_unstoppable(&id) {
                continue;
            }
            // An issue that can't be read is tried again on the next pass.
            if !self.issue_closed(&issue_id).await.unwrap_or(false) {
                continue;
            }
            let only_merges_pending: bool = sqlx::query_scalar(
                "SELECT NOT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state NOT IN ('done', 'closed')) \
                 AND EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state = 'closed')",
            )
            .bind(&id)
            .bind(&id)
            .fetch_one(self.pool())
            .await?;
            if !only_merges_pending {
                self.end_closed(&id, me).await?;
                continue;
            }
            if self.check_merges(&id, me).await? {
                if let Some(check) = self.merges.get_mut(&id) {
                    check.end = true;
                }
            } else {
                self.end_closed(&id, me).await?;
            }
        }
        Ok(())
    }

    /// The issue `id` is closed.
    async fn issue_closed(&self, id: &str) -> Result<bool, AppError> {
        let got = self.issues.get(id).await?;
        Ok(got
            .issue
            .as_option()
            .map(|i| i.state.as_str())
            .and_then(IssueState::parse)
            == Some(IssueState::Closed))
    }

    /// Ends `goal` because its issue is closed (read again here: it may have been reopened): its running groups are
    /// not started again, cancelled off the loop. A goal that finished meanwhile (its last merge made it done) stays.
    async fn end_closed(&mut self, goal: &str, me: &Ctx<Self>) -> Result<(), AppError> {
        let row = self.row(goal).await?;
        let Owner::Issue(issue_id) = &row.owner else {
            return Ok(());
        };
        let got = self.issues.get(issue_id).await?;
        if got
            .issue
            .as_option()
            .map(|i| i.state.as_str())
            .and_then(IssueState::parse)
            != Some(IssueState::Closed)
        {
            return Ok(());
        }
        let running = self.running_groups(goal).await?;
        // The worktree of groups that merged, unless one still waits for its merge, which removes it.
        let kept: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT gg.n, gg.worktree, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.goal_id = ?1 AND gg.state = 'done' AND gg.worktree != '' AND NOT EXISTS \
             (SELECT 1 FROM goal_groups WHERE goal_id = ?1 AND state = 'closed')",
        )
        .bind(goal)
        .fetch_all(self.pool())
        .await?;
        let to = GoalEnd::Ended {
            reason: closed_issue_reason(&got),
            carry: false,
        };
        if self
            .transition(goal, to, &Actor::System("anvil"))
            .await?
            .is_none()
        {
            return Ok(());
        }
        let work = self
            .end_cleanup(goal, running, kept, &Actor::System("anvil"))
            .await;
        self.clean_up(goal, work, me);
        self.cleanups.insert(goal.to_owned(), Cleanup::Closed);
        Ok(())
    }

    /// Runs a goal's cleanup (`work`, its groups' cancels and its worktree removals) off the loop; `Info::Cleaned`
    /// brings what it did back.
    fn clean_up(
        &self,
        goal: &str,
        work: impl std::future::Future<Output = group::CleanedUp> + Send + 'static,
        me: &Ctx<Self>,
    ) {
        let goal = goal.to_owned();
        me.monitor(tokio::spawn(work), move |got| work::Info::Cleaned {
            goal,
            cleaned: got.map_err(|e| e.to_string()),
        });
    }

    /// A goal's cleanup is over: each cancel and worktree removal is recorded, and whoever waits is answered (End goal
    /// with the goal, Cancel group with any problem).
    async fn cleaned(&mut self, goal: &str, cleaned: Result<group::CleanedUp, String>) {
        let mut problems = vec![];
        match cleaned {
            Ok(group::CleanedUp { cancels, removed }) => {
                self.forget_worktrees(Ok(removed)).await;
                for c in cancels {
                    let applied = match c {
                        Ok(c) => self.apply_cancel(c).await,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = applied {
                        problems.push(e);
                    }
                }
            }
            Err(e) => problems.push(AppError::Precondition(format!("The cleanup stopped: {e}"))),
        }
        match self.cleanups.remove(goal) {
            Some(Cleanup::Group(from)) => {
                from.reply(problems.into_iter().next().map_or(Ok(()), Err));
            }
            waiter => {
                // Ending a goal never fails on its groups' cancels.
                for e in problems {
                    eprintln!("anvil: cancelling a group of ended goal {goal} failed: {e:?}");
                }
                if let Some(Cleanup::End(from)) = waiter {
                    from.reply(goal_by_id(self.pool(), goal).await);
                }
            }
        }
    }

    /// `goal` is busy with work its ending can't stop: a start, a verify or a close (only finish_group and run_tests
    /// have a Stop).
    fn busy_unstoppable(&self, goal: &str) -> bool {
        self.busy.contains(goal) && !self.stops.contains_key(goal)
    }

    /// A finished goal takes no new work: what started now would outlive its end (a running group, a PR).
    async fn refuse_finished(&self, goal: &str) -> Result<(), AppError> {
        let progress: Option<String> =
            sqlx::query_scalar("SELECT progress FROM goals WHERE id = ?")
                .bind(goal)
                .fetch_optional(self.pool())
                .await?;
        match progress.as_deref().and_then(Progress::parse) {
            Some(p) if p.finished() => Err(AppError::Precondition(format!(
                "This goal is {}: it takes no new work.",
                p.words()
            ))),
            _ => Ok(()),
        }
    }

    /// Continue as new goal: setup seeded with the issue, what the old goal finished and carried, its deviations,
    /// corrections and reason, and its facts with their ids.
    /// The new goal; its work session starts off the loop.
    async fn continue_from(
        &mut self,
        id: &str,
        kind: &str,
        model: &str,
        me: &Ctx<Self>,
    ) -> Result<Goal, AppError> {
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
        // One live goal per issue, as for Set up goal: a second Continue while the first sets up is refused.
        self.refuse_live(issue_id).await?;
        let got = self.issues.get(issue_id).await?;
        // A goal a bug already has goes on; its one-shot never becomes one.
        if issue_type(&got)? == IssueType::Bug && self.was_one_shot(id).await? {
            return Err(AppError::Precondition(BUG_GOAL.into()));
        }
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
        let new = NewGoal {
            owner: &owner,
            continues: Some(id),
            slug: &g.slug,
            title: &g.title,
            cwd: &g.cwd,
            kind,
            model,
            progress: Progress::Setup,
        };
        self.create(new, Some(prompt), me).await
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
        let now = now_ms();
        let whose = self.whose_turns().await?;
        for r in rows {
            let mut goal = self.goal_of(r).await?;
            if matches!(
                Progress::parse(&goal.progress),
                Some(Progress::Setup | Progress::Ready)
            ) {
                // One goal stored wrongly must not fail every goal's list.
                match self.phases(&goal, &whose).await {
                    Ok(phases) => goal.phases = phases,
                    Err(e) => eprintln!("anvil: goal {}'s phases can't be read: {e:?}", goal.id),
                }
            }
            let stats = self.goal_stats(&goal.id, goal.created_ms, now).await?;
            goal.stats = Some(crate::local::issues::stats_proto(stats)).into();
            out.push(goal);
        }
        Ok(out)
    }

    /// The goal, its stages (rendered), groups with steps, corrections, deviations, and the export.
    async fn get(&self, id: &str) -> Result<GetGoalResponse, AppError> {
        let mut goal = self.goal(id).await?;
        goal.starts_session = self.live_work_session(id).await?.is_none();
        let whose = self.whose_turns().await?;
        goal.phases = self.phases(&goal, &whose).await?;
        let waits_on_thread = self.asked_in(&goal, &whose).await?.map(|t| t.id);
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
        if goal.stall_since_ms == 0
            && let Some(council) = self.council(id).await?
            && council.challenges.is_none()
        {
            goal.stall_since_ms = stall_by_session.get(&council.council).copied().unwrap_or(0);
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
            bool,
            bool,
            String,
        );
        let groups: Vec<GroupRow> = sqlx::query_as(
            "SELECT n, title, summary, state, pr_url, session_id, branch, patch_path, notes, done_by, \
             finishing, finished_head, verifying, pr_number IS NOT NULL AND NOT pr_closed, pr_closed, \
             CASE state WHEN 'closed' THEN COALESCE(NULLIF(looking, ''), look) ELSE '' END FROM goal_groups \
             WHERE goal_id = ? ORDER BY n",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        // Groups on one branch are one pull request; a merged one is past reviewing.
        let sizes: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT gg.n, MAX(o.lines) FROM goal_groups gg JOIN goal_groups o ON o.goal_id = gg.goal_id \
             AND o.branch = gg.branch WHERE gg.goal_id = ? AND gg.state IN ('running', 'closed') GROUP BY gg.n",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let sizes: HashMap<i64, i64> = sizes.into_iter().collect();
        let steps: Vec<StepRow> = sqlx::query_as(
            "SELECT group_n, id, text, verify, done_ms, output, ticked_reason, ticked_by, ticked_command, \
             run_command, run_passed, run_output FROM goal_steps WHERE goal_id = ? \
             AND replaced_ms IS NULL ORDER BY group_n, CAST(substr(id, instr(id, '.') + 1) AS INTEGER)",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let states: Vec<(i64, String)> = groups.iter().map(|g| (g.0, g.3.clone())).collect();
        let held = gate::holds(self.pool(), id).await?;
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
                    verifying,
                    pr_open,
                    pr_closed,
                    look,
                )| {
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
                        pr_closed: pr_closed && state == "closed",
                        look,
                        large_pr: sizes
                            .get(&n)
                            .and_then(|lines| anvil_core::diff::size::large_pr(*lines as u64))
                            .unwrap_or_default(),
                        stall_since_ms,
                        stall_review,
                        review_active: active_review_by_group.contains_key(&(id.to_owned(), n)),
                        finishing: group::finish::shown(&finishing),
                        finished: !head.is_empty(),
                        locked: group::locked(
                            Progress::parse(&goal.progress),
                            &states,
                            held.as_ref(),
                            n,
                        ),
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
                                run: step_run(&s.9, s.10, &s.11).into(),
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
             AND action IN ('pr_event', 'nudge', 'wait', 'wait_over') ORDER BY id",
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
                    text: match action.as_str() {
                        "nudge" => nudge_line(&e),
                        "wait" | "wait_over" => wait::history_line(&action, &e),
                        _ => history_line(&e),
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
            waiting_prs: group::stack::waiting(self.pool(), id).await?,
            waits_on_thread: waits_on_thread.unwrap_or_default(),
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
        let now = now_ms();
        let stats = self.goal_stats(id, created, now).await?;
        got.stats = Some(crate::local::issues::stats_proto(stats)).into();
        // The stage bars: an open stage counts up to now only while its setup or group is still under way.
        let derived = self.derive(id, created).await?;
        let in_setup = got
            .goal
            .as_option()
            .is_some_and(|g| matches!(Progress::parse(&g.progress), Some(Progress::Setup)));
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
    match PrChange::parse(&text("kind")) {
        Some(PrChange::Ci) => ci("CI"),
        Some(PrChange::Rerun) => ci("CI rerun"),
        Some(PrChange::Review) => format!("AI review of #{pr} finished"),
        Some(PrChange::Comment) => format!("New comment on #{pr}"),
        Some(PrChange::Conflict) => format!("#{pr} conflicts with its base"),
        Some(PrChange::Merged) => format!("#{pr} merged"),
        Some(PrChange::Closed) => format!("#{pr} closed without merging"),
        None => format!("#{pr}: {}", text("kind")),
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
        // The council is a report, never decided.
        let decision = match (j["decision"].as_str(), s.stage.as_str()) {
            (Some(d), _) => format!(": {}", d.replace('_', " ")),
            (None, "council") => String::new(),
            (None, _) => ": not decided".into(),
        };
        out += &format!(
            "\n## {} {}{decision}\n\n{}\n",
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
/// A fact proved by no test: the reader checks it, and the final gate doesn't run anything for it.
pub(crate) const BY_HAND: &str = "checked by hand";

/// `test` names the test that proves a fact (`<file> › <test name>`), or says it is checked by hand.
fn fact_test_named(test: &str) -> bool {
    test == BY_HAND
        || test
            .split_once(" › ")
            .is_some_and(|(file, name)| !file.trim().is_empty() && !name.trim().is_empty())
}

/// The decided facts keep each proposed fact's test: the reader edits a fact's words, never the test named for it.
fn carry_tests(result: &mut Value, proposal: &Value) {
    let proposed = proposal["facts"].as_array().cloned().unwrap_or_default();
    for f in result["facts"].as_array_mut().into_iter().flatten() {
        if f["test"].as_str().is_some_and(|t| !t.trim().is_empty()) {
            continue;
        }
        if let Some(test) = proposed
            .iter()
            .find(|p| p["id"] == f["id"])
            .map(|p| p["test"].clone())
        {
            f["test"] = test;
        }
    }
}

/// `by`: whose proposal it answers, a repository session building nothing.
pub fn reply(kind: ProposalKind, answer: &Answer, by: SetupBy) -> String {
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
        (_, Decision::DECISION_TALK) => with_feedback(format!(
            "talk: the reader wants to talk this through before deciding. Propose nothing {}. Answer them here in the \
             terminal, ask one question at a time, and end your turn to wait for each answer: Anvil won't send you \
             back. Propose again{} only once the reader says to go on.\n{}",
            match by {
                SetupBy::WorkSession => "now",
                SetupBy::Repository => "for this goal now",
            },
            match by {
                SetupBy::WorkSession => "",
                SetupBy::Repository => ", from this repository session and with the same `goal`,",
            },
            drafts(&result)
        )),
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
                        "- {}: {}{} — test: {}\n",
                        f["id"].as_str().unwrap_or_default(),
                        f["text"].as_str().unwrap_or_default(),
                        if f["automated"] == true { " (automated check)" } else { " (manual check)" },
                        f["test"].as_str().unwrap_or_default()
                    );
                }
            }
            if !feedback.is_empty() {
                out += "\nThe reader's remarks on them are below: follow them in the plan, and never change an \
                        accepted fact's wording because of one.";
            }
            with_feedback(out)
        }
        (ProposalKind::Facts, _) => with_feedback(
            "revise: the reader commented on the facts. Revise them with the feedback and call propose_facts \
             again."
                .into(),
        ),
        (ProposalKind::Draft, Decision::DECISION_APPROVE | Decision::DECISION_APPROVE_WITH_FEEDBACK) => with_feedback(
            "approved: your plan's steps are the group's steps now, written to group-plan.md beside the brief with \
             any conditions. Build it in this session: complete_step each step in order, then finish_group."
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
        (ProposalKind::Plan, Decision::DECISION_APPROVE | Decision::DECISION_APPROVE_WITH_FEEDBACK)
            if by == SetupBy::Repository =>
        {
            with_feedback(
                "approved: the goal is ready, and nothing has started. The reader starts or queues it; its work \
                 session then builds it from the issue, the answers, the facts and this plan, with any feedback. Do \
                 not propose again: this session builds nothing."
                    .into(),
            )
        }
        (ProposalKind::Plan, Decision::DECISION_APPROVE) => {
            "approved: the reader approved the plan, and the goal is ready. Wait here: when group 1 starts, Anvil \
             types it into this session; you plan it, propose its plan (propose_steps), then build it."
                .into()
        }
        (ProposalKind::Plan, Decision::DECISION_APPROVE_WITH_FEEDBACK) => with_feedback(
            "approved with feedback: the reader approved the plan; their feedback is kept with it. Do not propose \
             again: wait here for group 1, which Anvil types into this session when it starts; you plan it, propose \
             its plan (propose_steps), then build it."
                .into(),
        ),
        _ => with_feedback(
            "denied: the reader denied this plan. Revise it with their feedback, then call propose_plan again."
                .into(),
        ),
    }
}

/// What a talked-through card already held, for the agent: none of it is decided.
fn drafts(result: &Value) -> String {
    let mut out = interview_answers(result);
    for f in result["facts"].as_array().into_iter().flatten() {
        let mark = match (f["removed"] == true, f["accepted"] == true) {
            (true, _) => " (removed)",
            (_, true) => " (accepted)",
            _ => "",
        };
        out += &format!(
            "\n- {}: {}{mark}",
            f["id"].as_str().unwrap_or_default(),
            f["text"].as_str().unwrap_or_default()
        );
        if let Some(c) = f["comment"].as_str().filter(|c| !c.trim().is_empty()) {
            out += &format!(" — comment: {}", c.trim());
        }
    }
    if out.is_empty() {
        return out;
    }
    format!("\n# Drafts, none of them final\n{out}")
}

/// What the decision on a stage settled, below its proposal on the goal page: an interview's answers and the
/// decider's feedback. Empty while it waits.
fn decided(json: &str) -> String {
    let record: Value = serde_json::from_str(json).unwrap_or_default();
    let mut out = String::new();
    let answers = interview_answers(&record["result"]);
    if !answers.is_empty() {
        let head = if record["decision"].as_str() == word(Decision::DECISION_TALK) {
            "Draft answers, not final"
        } else {
            "The answers"
        };
        out += &format!("\n\n---\n\n# {head}\n{answers}");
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

/// Ends a goal's live work session as `to` (never a repository's own session): its goal is over.
async fn end_live_work_session(
    terminals: &Terminals,
    session: &str,
    to: SessionState,
) -> Result<(), AppError> {
    if session.is_empty() {
        return Ok(());
    }
    if let Some((purpose, state)) = terminals.purpose_session_state(session).await?
        && purpose == Purpose::Work
        && state.live()
    {
        terminals.end(session, to.as_str()).await?;
    }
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
            queue: Handle::new(),
            settings: Handle::new(),
            checks: Handle::new(),
            board,
            busy: HashSet::new(),
            no_container: HashMap::new(),
            stops: HashMap::new(),
            nudges: HashMap::new(),
            plan_calls: HashMap::new(),
            clock: crate::review::queue::system_clock(),
            work: Work::new(tokio::sync::watch::channel(Default::default()).0),
            inbox: crate::local::inbox::Inbox::default(),
            starting: HashSet::new(),
            probes: HashMap::new(),
            noticed: HashSet::new(),
            passed: HashMap::new(),
            told: HashSet::new(),
            holds: HashMap::new(),
            cleanups: HashMap::new(),
            starts: HashMap::new(),
            openings: HashMap::new(),
            closes: HashMap::new(),
            verifies: HashMap::new(),
            merges: HashMap::new(),
            stuck: HashMap::new(),
            adopts: HashMap::new(),
            describes: HashMap::new(),
            continuing: HashSet::new(),
            reported: HashMap::new(),
        }
    }

    /// The goals server alone, running on `pool`.
    async fn running(pool: &SqlitePool) -> (Goals, crate::otp::Root) {
        let board = stopped_board().await;
        let goals = Goals::new(board.clone(), Ledger::default());
        let spec = goals.child_spec(
            pool.clone(),
            Terminals::new(pool.clone()).unwrap(),
            Issues::new(board, Ledger::default()),
            crate::local::inbox::Inbox::default(),
            Handle::new(),
            Handle::new(),
            crate::review::queue::system_clock(),
            Handle::new(),
            Handle::new(),
        );
        let root = crate::otp::Root::start(crate::ROOT_FLAGS, vec![spec])
            .await
            .unwrap();
        (goals, root)
    }

    /// The task that writes a description panicked: its goal takes work again, and the session hears why.
    #[tokio::test]
    async fn a_description_whose_task_panicked_frees_its_goal() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let mut server = server(&pool).await;
        let (to, answer) = crate::otp::ReplyTo::channel();
        server.busy.insert("g".into());
        let waiting = gate::Describing::waiting(to);
        server.describes.insert("g".into(), waiting);
        server
            .described("g", Err("a bug in the write".into()))
            .await;
        assert!(server.busy.is_empty() && server.describes.is_empty());
        let why = format!("{:?}", answer.await.unwrap().unwrap_err());
        assert!(why.contains("a bug in the write"), "{why}");
    }

    /// A rename the goals server never heard of (Anvil stopped before it could follow) reaches the goal as the server
    /// starts, alone here: in the whole of Anvil another server's commit at the start may wake it too.
    #[tokio::test]
    async fn a_goal_takes_its_issues_new_title_at_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'New', 'B', 'saved', 'in_progress', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 'old', 'Old', '/w', 'claude', 'ready', 0, 0)",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let _running = running(&pool).await;
        assert_eq!(goal_by_id(&pool, "g").await.unwrap().title, "New");
    }

    /// A span no goal owns can't be written: the server goes on, and the next one cast is there when asked.
    #[tokio::test]
    async fn a_span_that_cannot_be_written_stops_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'ready', 0, 0)",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let (goals, _root) = running(&pool).await;
        let verify = spans::Span::Verify { passed: true };
        spans::ran(&goals.server, verify, "gone", 1, "1.1", 5);
        spans::ran(&goals.server, verify, "g", 1, "1.2", 5);
        let timings = goals.timings("i").await.unwrap();
        let spans = timings[0]["spans"].as_array().unwrap();
        assert_eq!(spans.len(), 1, "{spans:?}");
        assert_eq!(spans[0]["ref"], "1.2");
        assert_eq!(spans[0]["started_ms"], 5);
        let stray: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM spans WHERE goal_id = 'gone'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stray, 0, "its write failed");
    }

    #[tokio::test]
    async fn ending_a_cancelled_setup() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            // cancel_setup reopened the issue.
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'open', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'setup_cancelled', 0, 0)",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let server = server(&pool).await;
        let end = |reason: &str| GoalEnd::Ended {
            reason: reason.into(),
            carry: true,
        };
        let refused = server.transition("g", end("  "), &Actor::Reader).await;
        assert!(matches!(refused, Err(AppError::Invalid(_))), "{refused:?}");
        let from = server
            .transition("g", end("Not needed"), &Actor::Reader)
            .await
            .unwrap();
        assert_eq!(from, Some(Progress::SetupCancelled));
        let goal = goal_by_id(&pool, "g").await.unwrap();
        assert_eq!(goal.progress, "ended");
        assert_eq!(goal.ended_reason, "Not needed");
        let again = server
            .transition("g", end("Twice"), &Actor::Reader)
            .await
            .unwrap();
        assert_eq!(again, None, "an ended goal ends once");
        let state: String = sqlx::query_scalar("SELECT state FROM issues WHERE id = 'i'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "open", "the issue stays as cancel_setup left it");
        let from: String = sqlx::query_scalar(
            "SELECT from_json FROM events WHERE subject = 'goal' AND subject_id = 'g'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(from, r#"{"progress":"setup_cancelled"}"#);
    }

    /// A goal its repository session sets up has no work session, and a restart leaves it in setup. One cut off before
    /// its worktree was there isn't marked so yet: it fails, whoever was to set it up, and its issue is free again.
    #[tokio::test]
    async fn a_restart_keeps_a_session_free_setup() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for id in ["kept", "cut"] {
            sqlx::query(
                "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
                 VALUES (?, '/w', 'n', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0)",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
                 VALUES (?1, ?1, '', ?1, 'T', '/w', 'claude', 'setup', 0, 0)",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        let server = server(&pool).await;
        server.set_up_by_repository("kept").await.unwrap();
        server.fail_unstarted().await;
        let kept = goal_by_id(&pool, "kept").await.unwrap();
        assert_eq!(kept.progress, "setup");
        let recorded: String = sqlx::query_scalar(
            "SELECT to_json FROM events WHERE subject_id = 'kept' AND action = 'setup_by'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(recorded, r#"{"setup_by":"repository"}"#);
        let cut = goal_by_id(&pool, "cut").await.unwrap();
        assert_eq!(cut.progress, "setup_failed");
        let ended = server.set_up_by_repository("cut").await;
        assert!(
            matches!(&ended, Err(AppError::Precondition(m)) if m.contains("ended while it started")),
            "{ended:?}"
        );
    }

    /// An ended goal takes no new work, and an end waits out a start, verify or close (they have no Stop): what began
    /// during the end would outlive it.
    #[tokio::test]
    async fn an_ended_goal_takes_no_new_work() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'ended', 0, 0)",
            "INSERT INTO goal_groups (goal_id, n, title) VALUES ('g', 1, 'One')",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let mut server = server(&pool).await;
        let done = server.group_done("g", 1).await;
        assert!(
            matches!(&done, Err(AppError::Precondition(m)) if m.contains("is ended")),
            "{done:?}"
        );
        let state: String =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = 'g' AND n = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state, "not_started");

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

    /// "The goal is starting." is a start's alone: a goal busy with its pull request, its plan just approved, isn't
    /// started, and one the queue starts still says it is queued.
    #[tokio::test]
    async fn only_a_goal_being_started_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'open', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', '', 't', 'T', '/w', 'claude', 'ready', 0, 0)",
            "INSERT INTO goal_groups (goal_id, n, title) VALUES ('g', 1, 'One')",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let mut server = server(&pool).await;
        async fn says(server: &GoalsServer) -> String {
            let goal = server.goal("g").await.unwrap();
            let whose = server.whose_turns().await.unwrap();
            let row = server.phases(&goal, &whose).await.unwrap();
            row.into_iter().find(|p| p.current).unwrap().line
        }
        server.busy.insert("g".into());
        assert!(says(&server).await.contains("it isn't queued"));
        let (to, _answer) = crate::otp::ReplyTo::channel();
        server.starts.insert("g".into(), group::Starting::Group(to));
        assert_eq!(says(&server).await, "The goal is starting.");
        sqlx::query(
            "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms, reader_merges) \
             VALUES ('i', '/w', 0, 'running', 'g', 0, 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(says(&server).await.starts_with("Queued:"));
    }

    /// A start recorded after its goal ended (its issue closed while the start ran) is refused: no group runs on an
    /// ended goal.
    #[tokio::test]
    async fn a_start_after_its_goal_ended_is_not_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'closed', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'ended', 0, 0)",
            "INSERT INTO goal_groups (goal_id, n, title) VALUES ('g', 1, 'One')",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let server = server(&pool).await;
        let started = group::Started {
            n: 1,
            session: "b".into(),
            tell: false,
            fresh: true,
            agent: None,
            branch: "t-1".into(),
            worktree: "/w/t".into(),
            base: "abc".into(),
            pr: None,
            opened: None,
        };
        let r = server.start_running("g", &started).await;
        assert!(matches!(&r, Err(AppError::Precondition(_))), "{r:?}");
        let state: String =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = 'g' AND n = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state, "not_started");
    }

    /// The last group's done and its goal's done commit together: a goal whose done can't be written leaves the
    /// group as it was, so nothing is left ready with every group done.
    #[tokio::test]
    async fn the_last_groups_done_and_its_goals_done_commit_together() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        for q in [
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
             VALUES ('i', '/w', 'n', 'claude', 'T', 'B', 'saved', 'in_progress', 0, 0)",
            "INSERT INTO goals (id, issue_id, session_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
             VALUES ('g', 'i', 's', 't', 'T', '/w', 'claude', 'ready', 0, 0)",
            "INSERT INTO goal_groups (goal_id, n, title, state) VALUES ('g', 1, 'One', 'closed')",
            "CREATE TRIGGER no_done BEFORE UPDATE OF progress ON goals WHEN NEW.progress = 'done' \
             BEGIN SELECT RAISE(ABORT, 'goal done refused'); END",
        ] {
            sqlx::query(q).execute(&pool).await.unwrap();
        }
        let server = server(&pool).await;
        let r = server.mark_group_done("g", 1).await;
        assert!(r.is_err(), "{r:?}");
        let state: String =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = 'g' AND n = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            state, "closed",
            "the group's done rolled back with the goal's"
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
