//! Briefings (G7b): pi reads one PR at a time and writes a short briefing (prompt and parsing in
//! `anvil_core::ai::briefing`); after Brief all, a daily briefing across the view's briefed PRs. Nothing runs unless the
//! user asks. The queue shows them: `BriefState` lives in the `QueueActor`, and the runner updates it with
//! `UpdateBriefs`, so every change goes out in the next snapshot. The latest briefing per PR is kept in SQLite.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::task::AbortHandle;

use anvil_core::ai::briefing::{
    self, Brief, DAILY_SYSTEM, DailyInput, SYSTEM, daily_prompt, evidence, parse, parse_daily,
};
use anvil_core::ai::provider_limits::briefing_model_timeout_ms;
use anvil_core::queue::filters::BriefingCounts;
use anvil_core::workbench::{Briefing, BriefingStatus, ReviewMember};

use crate::actors::{self, AppError};
use crate::ai::agent::{Agent, Place, QueueCall};
use crate::ai::guide::{message, nonce, now_ms};
use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reason, Reply,
};
use crate::proto::anvil::v1 as pb;
use crate::review::pr::{GetGuideSource, PrActor};
use crate::review::queue::QueueActor;
use crate::{casts, requests};

/// The settings key of the latest daily briefing.
const DAILY: &str = "daily_briefing";

/// A PR's latest briefing as stored.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stored {
    /// `briefing::key` of the PR it was written from.
    pub key: String,
    /// ready | failed
    pub status: String,
    pub brief: Brief,
    pub error: String,
    pub model: String,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailyStored {
    pub summary: String,
    /// (owner/repo#n, URL, line)
    pub items: Vec<(String, String, String)>,
    pub written_ms: i64,
    pub prs: u32,
    pub model: String,
}

/// A run in progress: the PR being briefed and those still to come.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub done: u32,
    pub total: u32,
    pub current: String,
    pub queued: Vec<String>,
}

/// What the queue knows of briefings.
#[derive(Default)]
pub struct BriefState {
    pub stored: HashMap<String, Stored>,
    pub run: Option<Progress>,
    /// Why the last run's daily briefing was not written.
    pub error: String,
    pub daily: Option<DailyStored>,
}

fn pr_ref(m: &ReviewMember) -> String {
    format!("{}#{}", m.repo, m.number)
}

impl BriefState {
    /// queued | generating while a run holds the PR, else the stored status.
    fn status(&self, url: &str) -> Option<&str> {
        match &self.run {
            Some(p) if p.current == url => Some("generating"),
            Some(p) if p.queued.iter().any(|u| u == url) => Some("queued"),
            _ => self.stored.get(url).map(|s| s.status.as_str()),
        }
    }

    fn stale(&self, m: &ReviewMember) -> bool {
        self.stored
            .get(&m.url)
            .is_some_and(|s| s.key != briefing::key(m))
    }

    /// Brief all would brief it: never briefed, failed, or out of date.
    pub fn needs(&self, m: &ReviewMember) -> bool {
        self.stored
            .get(&m.url)
            .is_none_or(|s| s.status != "ready" || s.key != briefing::key(m))
    }

    /// The briefing as the queue filters read it.
    pub fn item(&self, m: &ReviewMember) -> Option<Briefing> {
        let status = match self.status(&m.url)? {
            "generating" => BriefingStatus::Generating,
            "queued" => BriefingStatus::Queued,
            "ready" => BriefingStatus::Ready,
            _ => BriefingStatus::Failed,
        };
        Some(Briefing {
            key: self
                .stored
                .get(&m.url)
                .map(|s| s.key.clone())
                .unwrap_or_default(),
            status,
            pause_reason: None,
            pause_detail: None,
            manual: None,
            updated_at: String::new(),
            stale: self.stale(m),
        })
    }

    pub fn row(&self, m: &ReviewMember) -> Option<pb::QueueBriefing> {
        let status = self.status(&m.url)?;
        let s = self.stored.get(&m.url).cloned().unwrap_or_default();
        Some(pb::QueueBriefing {
            status: status.into(),
            summary: s.brief.summary,
            systems: s.brief.systems,
            priorities: s.brief.priorities,
            error: s.error,
            model: s.model,
            stale: self.stale(m),
            updated_ms: s.updated_ms,
            ..Default::default()
        })
    }

    pub fn status_proto(&self, c: &BriefingCounts, to_brief: usize) -> pb::BriefingStatus {
        let run = self.run.clone().unwrap_or_default();
        pb::BriefingStatus {
            running: self.run.is_some(),
            done: run.done,
            total: run.total,
            current: run.current,
            error: self.error.clone(),
            ready: c.ready as u32,
            stale: c.stale as u32,
            failed: c.failed as u32,
            none: c.none as u32,
            to_brief: to_brief as u32,
            ..Default::default()
        }
    }

    pub fn daily_proto(&self) -> Option<pb::DailyBriefing> {
        let d = self.daily.as_ref()?;
        Some(pb::DailyBriefing {
            summary: d.summary.clone(),
            items: d
                .items
                .iter()
                .map(|(pr, url, line)| pb::DailyItem {
                    pr: pr.clone(),
                    url: url.clone(),
                    line: line.clone(),
                    ..Default::default()
                })
                .collect(),
            written_ms: d.written_ms,
            prs: d.prs,
            model: d.model.clone(),
            ..Default::default()
        })
    }
}

/// Changes the queue's briefing state, then publishes a snapshot. A change to state, carried to its owner.
pub struct UpdateBriefs(pub Box<dyn FnOnce(&mut BriefState) + Send>);

/// The PRs in the current view, in order: all of them, or only those Brief all would brief.
pub struct ViewMembers {
    pub needing: bool,
}

/// A PR the queue knows, by URL.
pub struct MemberOf(pub String);

/// The view's briefed PRs, for the daily briefing.
pub struct Briefed;

/// The queue's handlers for these (`queue::Call`).
impl QueueActor {
    fn update_briefs(&mut self, UpdateBriefs(change): UpdateBriefs) {
        change(&mut self.briefs);
        self.publish();
    }

    fn view_members(&mut self, msg: ViewMembers) -> Vec<ReviewMember> {
        self.shown_members()
            .into_iter()
            .filter(|m| !msg.needing || self.briefs.needs(m))
            .collect()
    }

    fn member_of(&mut self, MemberOf(url): MemberOf) -> Option<ReviewMember> {
        self.known(&url)
    }

    fn briefed(&mut self, _: Briefed) -> Vec<(ReviewMember, Brief)> {
        self.shown_members()
            .into_iter()
            .filter_map(|m| {
                let s = self.briefs.stored.get(&m.url)?;
                (s.status == "ready").then(|| (m.clone(), s.brief.clone()))
            })
            .collect()
    }
}

/// The stored briefings and the latest daily briefing, as the queue holds them.
pub(crate) async fn stored(
    pool: &SqlitePool,
) -> Result<(HashMap<String, Stored>, Option<DailyStored>), AppError> {
    let rows: Vec<(String, String, String, String, String, String, i64)> =
        sqlx::query_as("SELECT url, key, status, body, error, model, updated_ms FROM briefings")
            .fetch_all(pool)
            .await?;
    let stored = rows
        .into_iter()
        .map(|(url, key, status, body, error, model, updated_ms)| {
            let brief = serde_json::from_str(&body).unwrap_or_default();
            let s = Stored {
                key,
                status,
                brief,
                error,
                model,
                updated_ms,
            };
            (url, s)
        })
        .collect();
    let daily = actors::get(pool, DAILY)
        .await?
        .and_then(|d| serde_json::from_str::<DailyStored>(&d).ok());
    Ok((stored, daily))
}

/// The briefings: a cheap handle to the `briefings` server, which owns the one run writing them (a monitored task).
#[derive(Clone)]
pub struct Briefings {
    work: Work,
    server: Handle<BriefingsServer>,
}

impl Briefings {
    /// The handle; nothing runs until `child_spec` is started under `runs_sup`.
    pub fn new(
        pool: SqlitePool,
        agent: Agent,
        pr: Handle<PrActor>,
        queue: Handle<QueueActor>,
    ) -> Self {
        Self {
            work: Work {
                pool,
                agent,
                pr,
                queue,
            },
            server: Handle::new(),
        }
    }

    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::worker("briefings", &self.server, ())
    }

    /// The same briefings, written through another agent.
    pub fn with_agent(&self, agent: Agent) -> Self {
        let mut me = self.clone();
        me.work.agent = agent;
        me
    }

    /// Hands the stored briefings and the daily briefing to the queue (its `init` reads them too).
    pub async fn load(&self) -> Result<(), AppError> {
        self.work.load().await
    }

    /// Briefs the view's PRs that need it, then writes the daily briefing.
    pub async fn brief_all(&self) -> Result<(), AppError> {
        self.work
            .agent
            .refuse_quiet()
            .map_err(AppError::Precondition)?;
        let members = self
            .work
            .queue
            .send(ViewMembers { needing: true })
            .await
            .map_err(mailbox)?;
        self.start(members, true).await
    }

    pub async fn brief(&self, url: &str) -> Result<(), AppError> {
        self.work
            .agent
            .refuse_quiet()
            .map_err(AppError::Precondition)?;
        let m = self
            .work
            .queue
            .send(MemberOf(url.into()))
            .await
            .map_err(mailbox)?
            .ok_or_else(|| AppError::Invalid(format!("The queue has no PR {url}.")))?;
        self.start(vec![m], false).await
    }

    /// Stops the run; what is written stays.
    pub async fn cancel(&self) -> Result<(), AppError> {
        self.server
            .send(run::Cancel(self.work.clone()))
            .await
            .map_err(mailbox)?
    }

    async fn start(&self, members: Vec<ReviewMember>, daily: bool) -> Result<(), AppError> {
        let msg = run::Start {
            members,
            daily,
            work: self.work.clone(),
        };
        self.server.send(msg).await.map_err(mailbox)?
    }
}

/// The `briefings` server: the run writing briefings, numbered so a cancelled one's end changes nothing.
pub struct BriefingsServer {
    task: Option<(u64, AbortHandle, Work)>,
    started: u64,
}

pub mod run {
    use super::*;

    pub struct Start {
        pub members: Vec<ReviewMember>,
        pub daily: bool,
        pub(super) work: Work,
    }
    pub struct Cancel(pub(super) Work);

    // The queue answers both (it shows the run): it may be busy syncing.
    requests!(BriefingsServer, Call {
        Start => Result<(), AppError>, timeout = INFINITY;
        Cancel => Result<(), AppError>, timeout = INFINITY;
    });
    casts!(BriefingsServer, Cast {});
}

impl GenServer for BriefingsServer {
    type Args = ();
    type Call = run::Call;
    type Cast = run::Cast;
    /// A run ended: its number, and why when it crashed.
    type Info = (u64, Result<(), Reason>);

    async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self {
            task: None,
            started: 0,
        })
    }

    async fn handle_info(&mut self, (n, ended): (u64, Result<(), Reason>), _: &Ctx<Self>) -> Flow {
        let work = match self.task.take() {
            Some((m, _, work)) if m == n => work,
            // Cancelled, and perhaps followed by a newer run: that one owns the task now.
            other => {
                self.task = other;
                return Flow::Continue;
            }
        };
        if let Err(reason) = ended {
            // A crashed run shows why, as a finished one shows its daily briefing's error.
            let error = format!("Briefing stopped: {reason}");
            work.show(move |s| {
                s.run = None;
                s.error = error;
            })
            .await;
        }
        Flow::Continue
    }
}

impl HandleCall<run::Start> for BriefingsServer {
    async fn handle_call(&mut self, m: run::Start, me: &Ctx<Self>) -> Reply<Self, run::Start> {
        if self.task.is_some() {
            return Reply::now(Err(AppError::Precondition(
                "Briefing is already running.".into(),
            )));
        }
        let queued: Vec<String> = m.members.iter().map(|m| m.url.clone()).collect();
        let total = queued.len() as u32;
        let shown = m
            .work
            .update(move |s| {
                s.run = Some(Progress {
                    total,
                    queued,
                    ..Default::default()
                });
                s.error.clear();
            })
            .await;
        if let Err(e) = shown {
            return Reply::now(Err(e));
        }
        self.started += 1;
        let (n, work, members, daily) = (self.started, m.work.clone(), m.members, m.daily);
        let task = tokio::spawn(async move { work.run(members, daily).await });
        self.task = Some((n, task.abort_handle(), m.work));
        me.monitor(task, move |ended| (n, ended));
        Reply::now(Ok(()))
    }
}

impl HandleCall<run::Cancel> for BriefingsServer {
    async fn handle_call(&mut self, m: run::Cancel, _: &Ctx<Self>) -> Reply<Self, run::Cancel> {
        if let Some((_, task, _)) = self.task.take() {
            task.abort();
        }
        // Always: the queue may show a run this server no longer holds (one left by a restart).
        Reply::now(m.0.update(|s| s.run = None).await)
    }
}

/// What a briefing run reads and calls: no state of its own, so a handle and the running task each hold a copy.
#[derive(Clone)]
struct Work {
    pool: SqlitePool,
    agent: Agent,
    pr: Handle<PrActor>,
    queue: Handle<QueueActor>,
}

impl Work {
    /// Changes the briefings the queue shows. Fails while the queue is restarting (its `init` reads what is stored).
    async fn update(
        &self,
        change: impl FnOnce(&mut BriefState) + Send + 'static,
    ) -> Result<(), AppError> {
        self.queue
            .send(UpdateBriefs(Box::new(change)))
            .await
            .map_err(mailbox)
    }

    /// As `update`, during a run: a lost change is reported, and the run goes on (what it writes is stored).
    async fn show(&self, change: impl FnOnce(&mut BriefState) + Send + 'static) {
        if let Err(e) = self.update(change).await {
            eprintln!("anvil: showing briefing progress failed: {e:?}");
        }
    }

    /// Hands the stored briefings and the daily briefing to the queue (its `init` reads them too).
    async fn load(&self) -> Result<(), AppError> {
        let (stored, daily) = stored(&self.pool).await?;
        self.update(move |s| {
            s.stored = stored;
            s.daily = daily;
        })
        .await
    }

    async fn run(&self, members: Vec<ReviewMember>, daily: bool) {
        for (i, m) in members.into_iter().enumerate() {
            let url = m.url.clone();
            let current = url.clone();
            self.show(move |s| {
                if let Some(p) = &mut s.run {
                    p.queued.retain(|u| *u != current);
                    p.current = current;
                }
            })
            .await;
            let stored = self.brief_one(&m).await;
            if stored.error == crate::actors::QUIET_REFUSAL {
                // Going Quiet ends the run as a cancel does: this PR's briefing stays as it was, and no daily one.
                self.show(|s| s.run = None).await;
                return;
            }
            if let Err(e) = self.save(&url, &stored).await {
                eprintln!("anvil: saving a briefing failed: {e}");
            }
            self.show(move |s| {
                s.stored.insert(url, stored);
                if let Some(p) = &mut s.run {
                    p.done = i as u32 + 1;
                    p.current.clear();
                }
            })
            .await;
        }
        let error = if daily {
            self.daily().await.err().unwrap_or_default()
        } else {
            String::new()
        };
        self.show(move |s| {
            s.run = None;
            s.error = error;
        })
        .await;
    }

    /// One PR's briefing, or why it failed.
    async fn brief_one(&self, m: &ReviewMember) -> Stored {
        let ai = self.model().await;
        let mut stored = Stored {
            key: briefing::key(m),
            model: ai.model.clone(),
            updated_ms: now_ms(),
            ..Default::default()
        };
        let source = self
            .pr
            .send(GetGuideSource {
                repo: m.repo.clone(),
                number: m.number,
                noise: false,
            })
            .await;
        let source = match source {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return failed(stored, message(e)),
            Err(e) => return failed(stored, e.to_string()),
        };
        // Keyed by what pi read, which may be newer than the queue's copy.
        stored.key = briefing::key(&ReviewMember {
            head_sha: source.head_sha.clone(),
            title: source.title.clone(),
            description: source.description.clone(),
            ..m.clone()
        });
        let nonce = nonce();
        let evidence = evidence(&m.url, &source.title, &source.description, &source.files);
        let answer = self
            .agent
            .quick(
                &briefing::prompt(&evidence, &nonce),
                SYSTEM,
                &ai.model,
                &ai.thinking,
                limit(&ai.thinking),
                QueueCall {
                    label: "Briefing".into(),
                    place: Place::Briefing,
                },
            )
            .await;
        match answer.and_then(|a| parse(&a, &nonce)) {
            Ok(brief) => Stored {
                status: "ready".into(),
                brief,
                ..stored
            },
            Err(e) => failed(stored, e),
        }
    }

    /// The briefing model; with none saved anywhere, pi's first model at its lowest thinking level, as chat does.
    async fn model(&self) -> pb::Ai {
        let ai = actors::briefing_ai(&self.pool).await.unwrap_or_default();
        if !ai.model.is_empty() {
            return ai;
        }
        let first = self
            .agent
            .models()
            .await
            .ok()
            .and_then(|m| m.into_iter().next());
        pb::Ai {
            model: first.map(|m| m.id).unwrap_or_default(),
            ..Default::default()
        }
    }

    async fn save(&self, url: &str, s: &Stored) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO briefings (url, key, status, body, error, model, updated_ms) VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(url) DO UPDATE SET key = excluded.key, status = excluded.status, body = excluded.body, \
             error = excluded.error, model = excluded.model, updated_ms = excluded.updated_ms",
        )
        .bind(url)
        .bind(&s.key)
        .bind(&s.status)
        .bind(serde_json::to_string(&s.brief).unwrap_or_default())
        .bind(&s.error)
        .bind(&s.model)
        .bind(s.updated_ms)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The daily briefing from the view's briefed PRs.
    async fn daily(&self) -> Result<(), String> {
        let briefed = self.queue.send(Briefed).await.map_err(|e| e.to_string())?;
        if briefed.is_empty() {
            return Err("No PR in this view has a briefing to write a daily briefing from.".into());
        }
        let inputs: Vec<DailyInput> = briefed
            .iter()
            .map(|(m, b)| DailyInput {
                pr: pr_ref(m),
                title: m.title.clone(),
                author: m.author.clone(),
                summary: b.summary.clone(),
                priorities: b.priorities.clone(),
            })
            .collect();
        let known: Vec<String> = inputs.iter().map(|i| i.pr.clone()).collect();
        let ai = self.model().await;
        let nonce = nonce();
        let answer = self
            .agent
            .quick(
                &daily_prompt(&inputs, &nonce),
                DAILY_SYSTEM,
                &ai.model,
                &ai.thinking,
                limit(&ai.thinking),
                QueueCall {
                    label: "Briefing".into(),
                    place: Place::Briefing,
                },
            )
            .await?;
        let d = parse_daily(&answer, &nonce, &known)?;
        let url_of = |pr: &str| {
            briefed
                .iter()
                .find(|(m, _)| pr_ref(m) == pr)
                .map(|(m, _)| m.url.clone())
                .unwrap_or_default()
        };
        let daily = DailyStored {
            items: d
                .items
                .into_iter()
                .map(|(pr, line)| {
                    let url = url_of(&pr);
                    (pr, url, line)
                })
                .collect(),
            summary: d.summary,
            written_ms: now_ms(),
            prs: briefed.len() as u32,
            model: ai.model,
        };
        actors::put(
            &self.pool,
            DAILY,
            &serde_json::to_string(&daily).unwrap_or_default(),
        )
        .await
        .map_err(|e| e.to_string())?;
        self.update(move |s| s.daily = Some(daily))
            .await
            .map_err(|e| format!("The daily briefing was written but not shown: {e:?}"))?;
        Ok(())
    }
}

fn failed(stored: Stored, error: String) -> Stored {
    Stored {
        status: "failed".into(),
        error,
        ..stored
    }
}

fn mailbox(e: CallError) -> AppError {
    AppError::Precondition(e.to_string())
}

fn limit(thinking: &str) -> Duration {
    Duration::from_millis(briefing_model_timeout_ms(thinking).max(0) as u64)
}

impl HandleCall<UpdateBriefs> for QueueActor {
    async fn handle_call(&mut self, m: UpdateBriefs, _: &Ctx<Self>) -> Reply<Self, UpdateBriefs> {
        self.update_briefs(m);
        Reply::now(())
    }
}

impl HandleCall<ViewMembers> for QueueActor {
    async fn handle_call(&mut self, m: ViewMembers, _: &Ctx<Self>) -> Reply<Self, ViewMembers> {
        Reply::now(self.view_members(m))
    }
}

impl HandleCall<MemberOf> for QueueActor {
    async fn handle_call(&mut self, m: MemberOf, _: &Ctx<Self>) -> Reply<Self, MemberOf> {
        Reply::now(self.member_of(m))
    }
}

impl HandleCall<Briefed> for QueueActor {
    async fn handle_call(&mut self, m: Briefed, _: &Ctx<Self>) -> Reply<Self, Briefed> {
        Reply::now(self.briefed(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_run_the_queue_cannot_show_is_refused_not_started() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        // The queue never started: every call to it fails at once.
        let briefings = Briefings::new(
            pool,
            Agent::new(crate::ai::agent::PiConfig::new(dir.path())),
            Handle::new(),
            Handle::new(),
        );
        let mut root = crate::otp::Root::start(crate::ROOT_FLAGS, vec![briefings.child_spec()])
            .await
            .unwrap();
        assert!(briefings.start(vec![], false).await.is_err());
        // Cancel clears the queue's run even with no task here, so it reaches the (stopped) queue.
        assert!(briefings.cancel().await.is_err());
        root.shutdown().await;
    }
}
