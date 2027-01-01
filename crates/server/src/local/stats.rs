//! The Overview dashboard's numbers (`OverviewService.WatchStats`). `Stats` asks each owner for its rows by message
//! (the added repositories, issues, goals, the review queue, Local PRs) and reads the inbox's, the board's and the
//! terminals' published lists; it reads no other component's table. A pure [`build`] counts them for one repository
//! (or all) with the injected clock, so tests are exact.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anvil_core::local::cause::pr_page;
use anvil_core::local::issue::{Priority, State};
use anvil_core::local::pr::LocalPrState;
use anvil_core::milestones::{self, Forecast};
use anvil_core::workbench::iso_ms;
use chrono::{Days, NaiveDate};
use tokio::sync::watch;

use crate::actors::AppError;
use crate::actors::{Event, EventBus, Subscribe};
use crate::local::goals::Goals;
use crate::local::goals::dashboard::{self as goals_board, MainCi, PrCi};
use crate::local::inbox::Inbox;
use crate::local::issues::Issues;
use crate::local::issues::dashboard as issues_board;
use crate::local::prs::{self, LocalPr, LocalPrs};
use crate::local::repos::Repos;
use crate::local::terminals::Terminals;
use crate::otp::{CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, Reply};
use crate::proto::anvil::v1 as pb;
use crate::requests;
use crate::review::queue::{Clock, OpenPr, OpenPrs, QueueActor};

pub(crate) const DAY: i64 = 24 * 60 * 60 * 1000;
/// Throughput's weeks.
const WEEKS: i64 = 12;
/// Throughput's days, for its daily view.
const THROUGHPUT_DAYS: i64 = 28;
/// How long a merged change's bugs take to show: a week with one of the last days in it is too early to tell.
const EARLY_DAYS: i64 = 14;
/// Pulse's days: 53 weeks, a year as a contribution graph shows it.
const PULSE_DAYS: i64 = 371;
/// Speed's window.
const SPEED_DAYS: i64 = 30;
/// The burnup's days: 12 weeks; the page shows the last 2, 4 or 12.
const BURNUP_DAYS: i64 = 84;
const RECENT_ISSUES: usize = 10;
const ACTIVITY: usize = 20;
const NEXT_ITEMS: usize = 3;
/// A burst of changes within this sends one update.
const COALESCE: std::time::Duration = std::time::Duration::from_millis(250);

/// Everything the owners said, as of one read. `build` counts it.
#[derive(Default)]
pub struct Data {
    /// The added repositories' folders, sorted.
    pub repos: Vec<String>,
    /// An added repository's forge `owner/name`, by folder; absent with none.
    pub forge_of: HashMap<String, String>,
    pub issues: issues_board::Dashboard,
    pub goals: goals_board::Dashboard,
    pub work: pb::WatchWorkResponse,
    pub open_prs: Vec<OpenPr>,
    pub local_prs: Vec<LocalPr>,
    pub inbox: pb::WatchInboxResponse,
    pub proposals: pb::WatchProposalsResponse,
    pub terminals: pb::WatchTerminalsResponse,
}

/// The latest read, shared by the handle (to watch it) and the server (to publish it).
type Latest = Arc<watch::Sender<Arc<Data>>>;

/// The dashboard: a cheap handle to the `stats` server.
#[derive(Clone)]
pub struct Stats {
    server: Handle<StatsServer>,
    latest: Latest,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            server: Handle::new(),
            latest: Arc::new(watch::Sender::new(Arc::default())),
        }
    }
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The Overview's numbers are unavailable: {e}"))
}

/// The owners Stats asks, and the clock.
#[derive(Clone)]
pub struct Owners {
    pub repos: Repos,
    pub issues: Issues,
    pub goals: Goals,
    pub local_prs: Handle<LocalPrs>,
    pub queue: Handle<QueueActor>,
    pub inbox: Inbox,
    pub terminals: Terminals,
    /// Its queue snapshots follow the review queue's and Local PRs' changes.
    pub bus: Handle<EventBus>,
    pub now: Clock,
}

impl Stats {
    pub fn child_spec(&self, owners: Owners) -> ChildSpec {
        ChildSpec::worker("stats", &self.server, (owners, self.latest.clone()))
    }

    /// Reads every owner again now and publishes it: what a page that just opened shows.
    pub async fn fresh(&self) -> Result<Arc<Data>, AppError> {
        self.server.send(Fresh).await.map_err(down)?
    }

    /// Each read after the one a watcher has seen.
    pub fn watch(&self) -> watch::Receiver<Arc<Data>> {
        self.latest.subscribe()
    }

    /// The clock `build` counts with.
    pub async fn now(&self) -> Result<i64, AppError> {
        self.server.send(Now).await.map_err(down)
    }
}

pub struct Fresh;
pub struct Now;

requests!(StatsServer, Call {
    Fresh => Result<Arc<Data>, AppError>, timeout = crate::otp::INFINITY;
    Now => i64;
});
crate::casts!(StatsServer, Cast {});

pub struct StatsServer {
    owners: Owners,
    latest: Latest,
    /// The repositories `forge_of` was read for: git's origin is read again only when they change.
    forge_of: (Vec<String>, HashMap<String, String>),
    /// A Flush is on its way.
    dirty: bool,
}

/// An owner's change signal, waited on by a monitored task and re-armed after each change.
pub enum Signal {
    /// A repository added or removed.
    Repos(watch::Receiver<()>),
    /// The ledger's revision: every issue, goal, thread, CI and lane change.
    Ledger(watch::Receiver<u64>),
    Board(watch::Receiver<pb::WatchProposalsResponse>),
    Work(watch::Receiver<pb::WatchWorkResponse>),
    Inbox(watch::Receiver<pb::WatchInboxResponse>),
    Terminals(watch::Receiver<pb::WatchTerminalsResponse>),
    /// The bus: a queue snapshot (ticks aside).
    Bus(tokio::sync::mpsc::UnboundedReceiver<Event>),
}

impl Signal {
    /// Itself again after its next change; none once its sender is gone.
    async fn next(mut self) -> Option<Self> {
        match &mut self {
            Signal::Repos(rx) => rx.changed().await.ok()?,
            Signal::Ledger(rx) => rx.changed().await.ok()?,
            Signal::Board(rx) => rx.changed().await.ok()?,
            Signal::Work(rx) => rx.changed().await.ok()?,
            Signal::Inbox(rx) => rx.changed().await.ok()?,
            Signal::Terminals(rx) => rx.changed().await.ok()?,
            Signal::Bus(rx) => while !matches!(rx.recv().await?, Event::Queue(_)) {},
        }
        Some(self)
    }

    fn arm(self, me: &Ctx<StatsServer>) {
        me.monitor(tokio::spawn(self.next()), |got| {
            Info::Changed(got.ok().flatten())
        });
    }
}

pub enum Info {
    /// A signal fired (none: its owner's channel closed); a Flush follows within `COALESCE`.
    Changed(Option<Signal>),
    /// Reads every owner again and publishes.
    Flush,
}

impl GenServer for StatsServer {
    type Args = (Owners, Latest);
    type Call = Call;
    type Cast = Cast;
    type Info = Info;

    async fn init((owners, latest): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        let bus = owners
            .bus
            .send(Subscribe)
            .await
            .map_err(|e| format!("subscribing to the bus: {e}"))?;
        for signal in [
            Signal::Repos(owners.repos.changes()),
            Signal::Ledger(owners.issues.changes()),
            Signal::Board(owners.issues.watch()),
            Signal::Work(owners.goals.watch_work()),
            Signal::Inbox(owners.inbox.watch()),
            Signal::Terminals(owners.terminals.watch()),
            Signal::Bus(bus),
        ] {
            signal.arm(me);
        }
        Ok(Self {
            owners,
            latest,
            forge_of: Default::default(),
            dirty: false,
        })
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Changed(signal) => {
                if let Some(signal) = signal {
                    signal.arm(me);
                }
                if !self.dirty {
                    self.dirty = true;
                    me.send_after(COALESCE, Info::Flush);
                }
            }
            Info::Flush => {
                self.dirty = false;
                if let Err(e) = self.read().await {
                    eprintln!("anvil: reading the Overview's numbers failed: {e:?}");
                }
            }
        }
        Flow::Continue
    }
}

impl HandleCall<Fresh> for StatsServer {
    async fn handle_call(&mut self, _: Fresh, _: &Ctx<Self>) -> Reply<Self, Fresh> {
        Reply::now(self.read().await)
    }
}

impl HandleCall<Now> for StatsServer {
    async fn handle_call(&mut self, _: Now, _: &Ctx<Self>) -> Reply<Self, Now> {
        Reply::now((self.owners.now)())
    }
}

impl StatsServer {
    /// Asks every owner, then publishes the result.
    async fn read(&mut self) -> Result<Arc<Data>, AppError> {
        let o = &self.owners;
        let since = (o.now)() - (PULSE_DAYS + 1) * DAY;
        let repos = o.repos.list().await?;
        if self.forge_of.0 != repos {
            let mut forge_of = HashMap::new();
            for path in &repos {
                let name = o.issues.repo(path).await?;
                if !name.is_empty() {
                    forge_of.insert(path.clone(), name);
                }
            }
            self.forge_of = (repos.clone(), forge_of);
        }
        let local_prs = o
            .local_prs
            .send(prs::List {
                repo: None,
                open: false,
            })
            .await
            .map_err(|e| AppError::Precondition(format!("Local PRs are unavailable: {e}")))??;
        let open_prs =
            o.queue.send(OpenPrs).await.map_err(|e| {
                AppError::Precondition(format!("The review queue is unavailable: {e}"))
            })?;
        let data = Arc::new(Data {
            repos,
            forge_of: self.forge_of.1.clone(),
            issues: o.issues.dashboard(since).await?,
            goals: o.goals.dashboard(since).await?,
            work: o.goals.watch_work().borrow().clone(),
            open_prs,
            local_prs,
            inbox: o.inbox.watch().borrow().clone(),
            proposals: o.issues.watch().borrow().clone(),
            terminals: o.terminals.watch().borrow().clone(),
        });
        self.latest.send_replace(data.clone());
        Ok(data)
    }
}

/// The local day number of `ms` at `off` (ms east of UTC).
pub(crate) fn day_of(ms: i64, off: i64) -> i64 {
    (ms + off).div_euclid(DAY)
}

/// The Monday of local day `day` (day 0, 1970-01-01, was a Thursday).
fn monday(day: i64) -> i64 {
    day - (day + 3).rem_euclid(7)
}

fn median(v: &mut [i64]) -> i64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    let m = v.len() / 2;
    match v.len() % 2 {
        0 => (v[m - 1] + v[m]) / 2,
        _ => v[m],
    }
}

/// Over the last `SPEED_DAYS` days: each (finished at, took) whose finish falls in them.
fn speed(done: &[(i64, i64)], today: i64, off: i64) -> pb::DashboardSpeedStat {
    let first = today - SPEED_DAYS + 1;
    let mut all = vec![];
    let mut per_day: Vec<Vec<i64>> = vec![vec![]; SPEED_DAYS as usize];
    for &(at, took) in done {
        let d = day_of(at, off);
        if d >= first && d <= today {
            all.push(took);
            per_day[(d - first) as usize].push(took);
        }
    }
    pb::DashboardSpeedStat {
        median_ms: median(&mut all),
        points: per_day.iter_mut().map(|d| median(d)).collect(),
        count: all.len() as u32,
        ..Default::default()
    }
}

fn issue_state(s: State) -> pb::DashboardIssueState {
    match s {
        State::Open => pb::DashboardIssueState::DASHBOARD_ISSUE_STATE_OPEN,
        State::InProgress => pb::DashboardIssueState::DASHBOARD_ISSUE_STATE_IN_PROGRESS,
        State::Closed => pb::DashboardIssueState::DASHBOARD_ISSUE_STATE_CLOSED,
        State::Parked => pb::DashboardIssueState::DASHBOARD_ISSUE_STATE_PARKED,
    }
}

fn priority(p: Option<Priority>) -> pb::DashboardPriority {
    match p {
        None => pb::DashboardPriority::DASHBOARD_PRIORITY_UNSPECIFIED,
        Some(Priority::Urgent) => pb::DashboardPriority::DASHBOARD_PRIORITY_URGENT,
        Some(Priority::High) => pb::DashboardPriority::DASHBOARD_PRIORITY_HIGH,
        Some(Priority::Medium) => pb::DashboardPriority::DASHBOARD_PRIORITY_MEDIUM,
        Some(Priority::Low) => pb::DashboardPriority::DASHBOARD_PRIORITY_LOW,
    }
}

fn main_ci(c: MainCi) -> pb::MainCiState {
    match c {
        MainCi::None => pb::MainCiState::MAIN_CI_STATE_NONE,
        MainCi::Pending => pb::MainCiState::MAIN_CI_STATE_PENDING,
        MainCi::Passed => pb::MainCiState::MAIN_CI_STATE_PASSED,
        MainCi::Failed => pb::MainCiState::MAIN_CI_STATE_FAILED,
    }
}

fn pr_ci(c: PrCi) -> pb::PrCiState {
    match c {
        PrCi::None => pb::PrCiState::PR_CI_STATE_NONE,
        PrCi::Passed => pb::PrCiState::PR_CI_STATE_PASSED,
        PrCi::Failed => pb::PrCiState::PR_CI_STATE_FAILED,
    }
}

fn issue_of(i: &issues_board::Item) -> pb::DashboardIssue {
    pb::DashboardIssue {
        id: i.id.clone(),
        key: i.key.clone(),
        title: i.title.clone(),
        state: issue_state(i.state).into(),
        priority: priority(i.priority).into(),
        repo: i.repo.clone(),
        created_ms: i.created_ms,
        ..Default::default()
    }
}

pub(crate) fn name_of(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// `issues` not closed, counted by `label`, most first.
fn breakdown<'a>(
    issues: &[&'a issues_board::Item],
    label: impl Fn(&'a issues_board::Item) -> &'a str,
) -> Vec<pb::DashboardSlice> {
    let mut slices: Vec<(&str, u32)> = vec![];
    for i in issues.iter().filter(|i| i.state != State::Closed) {
        let l = label(i);
        match slices.iter_mut().find(|(s, _)| *s == l) {
            Some((_, n)) => *n += 1,
            None => slices.push((l, 1)),
        }
    }
    slices.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    slices
        .into_iter()
        .map(|(label, count)| pb::DashboardSlice {
            label: label.to_owned(),
            count,
            ..Default::default()
        })
        .collect()
}

/// The lane page's burnup over `issues`. `progress` cuts UTC days, so every time moves by the offset before the call and
/// back after: its days are then the reader's.
fn burnup(issues: &[&issues_board::Item], off: i64, now: i64) -> Vec<pb::BurnupDay> {
    let shifted: Vec<Vec<(i64, State)>> = issues
        .iter()
        .map(|i| i.changes.iter().map(|&(at, st)| (at + off, st)).collect())
        .collect();
    let first = (day_of(now, off) - BURNUP_DAYS + 1) * DAY;
    anvil_core::lanes::progress(first, &shifted, &[], now + off)
        .burnup
        .into_iter()
        .map(|d| pb::BurnupDay {
            day_ms: d.day_ms - off,
            scope: d.scope as i32,
            done: d.done as i32,
            ..Default::default()
        })
        .collect()
}

/// Milestone `m` with `issues`, its own; none when it is finished.
fn milestone(
    m: &pb::Milestone,
    issues: &[&issues_board::Item],
    off: i64,
    now: i64,
) -> Option<pb::DashboardMilestone> {
    let count = |s: State| issues.iter().filter(|i| i.state == s).count() as u32;
    let done = count(State::Closed);
    let total = issues.len() as u32 - count(State::Parked);
    if milestones::finished(done, total) {
        return None;
    }
    let today = day_of(now, off);
    let recent = issues
        .iter()
        .filter_map(|i| i.closed_ms)
        .filter(|at| day_of(*at, off) > today - milestones::PACE_DAYS)
        .count() as u32;
    let forecast = milestones::forecast(total - done, recent, day_number(&m.due), today);
    use pb::DashboardForecast as F;
    let (kind, late_days, finish) = match forecast {
        Forecast::NoPace => (F::DASHBOARD_FORECAST_NO_PACE, 0, String::new()),
        Forecast::OnTrack => (F::DASHBOARD_FORECAST_ON_TRACK, 0, String::new()),
        Forecast::Late(days) => (F::DASHBOARD_FORECAST_LATE, days as u32, String::new()),
        Forecast::Finish(day) => (F::DASHBOARD_FORECAST_FINISH, 0, day_text(day)),
    };
    Some(pb::DashboardMilestone {
        id: m.id,
        name: m.name.clone(),
        due: m.due.clone(),
        done,
        total,
        in_progress: count(State::InProgress),
        forecast: kind.into(),
        late_days,
        finish,
        burnup: burnup(issues, off, now),
        ..Default::default()
    })
}

/// A `YYYY-MM-DD` day's number (day 0 is 1970-01-01); none for no day.
fn day_number(day: &str) -> Option<i64> {
    let day: NaiveDate = day.parse().ok()?;
    Some((day - NaiveDate::default()).num_days())
}

/// The day numbered `day`, as `YYYY-MM-DD`.
fn day_text(day: i64) -> String {
    let days = Days::new(day.max(0) as u64);
    let day = NaiveDate::default().checked_add_days(days);
    day.map(|d| d.to_string()).unwrap_or_default()
}

/// Merged work per week from the week of the first cause: each goal in the week of its last merge, and each bug whose
/// linked pull request no goal has.
fn held_up(data: &Data, mine: impl Fn(&str) -> bool, off: i64, now: i64) -> pb::DashboardHeldUp {
    let Some(since) = data.issues.first_cause_ms else {
        return pb::DashboardHeldUp::default();
    };
    let blamed: HashSet<&str> = data.issues.blamed.iter().map(|u| pr_page(u)).collect();
    let of_goals: HashSet<&str> = data.goals.prs.iter().map(|p| pr_page(&p.url)).collect();
    // Each once, by its id: when it merged, and itself.
    let mut work: HashMap<&str, (i64, pb::DashboardMergedWork)> = HashMap::new();
    for p in data.goals.prs.iter().filter(|p| p.merged && mine(&p.cwd)) {
        let Some(at) = p.last_merge_ms else { continue };
        let (_, w) = work.entry(&p.goal_id).or_insert_with(|| {
            let w = pb::DashboardMergedWork {
                subject: pb::DashboardSubject::DASHBOARD_SUBJECT_GOAL.into(),
                subject_id: p.goal_id.clone(),
                title: p.title.clone(),
                ..Default::default()
            };
            (at, w)
        });
        w.needed_fix |= blamed.contains(pr_page(&p.url));
    }
    for b in data.issues.merged_bugs.iter().filter(|b| mine(&b.repo)) {
        let links: Vec<&str> = b.links.iter().map(|u| pr_page(u)).collect();
        let closed_by = pr_page(&b.closed_by);
        if !links.contains(&closed_by) || links.iter().any(|l| of_goals.contains(l)) {
            continue;
        }
        let w = pb::DashboardMergedWork {
            subject: pb::DashboardSubject::DASHBOARD_SUBJECT_ISSUE.into(),
            subject_id: b.id.clone(),
            title: b.title.clone(),
            needed_fix: blamed.contains(closed_by),
            ..Default::default()
        };
        work.insert(&b.id, (b.at_ms, w));
    }
    let mut work: Vec<(i64, pb::DashboardMergedWork)> = work.into_values().collect();
    work.sort_by(|(a, x), (b, y)| {
        (y.needed_fix, b, &x.subject_id).cmp(&(x.needed_fix, a, &y.subject_id))
    });

    let today = day_of(now, off);
    let last = monday(today);
    let first = monday(day_of(since, off)).max(last - (WEEKS - 1) * 7);
    let weeks = (first..=last)
        .step_by(7)
        .map(|start| pb::DashboardHeldUpWeek {
            week_start_ms: start * DAY - off,
            work: work
                .iter()
                .filter(|(at, _)| monday(day_of(*at, off)) == start)
                .map(|(_, w)| w.clone())
                .collect(),
            too_early: start + 6 > today - EARLY_DAYS,
            ..Default::default()
        })
        .collect();
    pb::DashboardHeldUp {
        since_ms: since,
        weeks,
        ..Default::default()
    }
}

/// The dashboard for the repository `repo` (an added repository's folder; empty for all), with day and week edges at
/// `offset_minutes` east of UTC, as of `now`.
pub fn build(data: &Data, repo: &str, offset_minutes: i32, now: i64) -> pb::WatchStatsResponse {
    let off = i64::from(offset_minutes) * 60 * 1000;
    let mine = |r: &str| repo.is_empty() || r == repo;
    let forge = data.forge_of.get(repo);
    // A forge PR's `owner/name` matches its repository's origin; a Local PR's folder matches the folder.
    let pr_mine =
        |p: &OpenPr| repo.is_empty() || p.repo == repo || (!p.local && Some(&p.repo) == forge);
    let today = day_of(now, off);

    let issues: Vec<&issues_board::Item> = data
        .issues
        .issues
        .iter()
        .filter(|i| mine(&i.repo))
        .collect();
    let count = |s: State| issues.iter().filter(|i| i.state == s).count() as u32;
    let work: Vec<&pb::WorkRepository> = data
        .work
        .repositories
        .iter()
        .filter(|w| mine(&w.cwd))
        .collect();
    let queued_state = |i: &pb::WorkItem| {
        i.state.as_known().unwrap_or_default() == pb::WorkState::WORK_STATE_QUEUED
    };
    let in_queue: HashSet<&str> = data
        .work
        .repositories
        .iter()
        .flat_map(|w| &w.items)
        .map(|i| i.issue_id.as_str())
        .collect();

    // Open PRs: the queue's, and Local PRs it doesn't hold (no sync yet).
    let open: Vec<&OpenPr> = data.open_prs.iter().filter(|p| pr_mine(p)).collect();
    let held: HashSet<&str> = data.open_prs.iter().map(|p| p.url.as_str()).collect();
    let local_open = data
        .local_prs
        .iter()
        .filter(|p| p.state == LocalPrState::Open && mine(&p.repo))
        .filter(|p| !held.contains(crate::forge::local::pr_url(&p.repo, p.number).as_str()))
        .count();
    let waiting_threads = data
        .inbox
        .threads
        .iter()
        .filter(|t| t.waiting && !t.closed && mine(&t.repo))
        .count();
    let proposals = data
        .proposals
        .proposals
        .iter()
        .filter(|p| {
            repo.is_empty()
                || data
                    .issues
                    .repo_of
                    .get(&p.issue_id)
                    .is_some_and(|r| r == repo)
        })
        .count();
    let sessions: Vec<&pb::TerminalSession> = data
        .terminals
        .sessions
        .iter()
        .filter(|s| s.running)
        .collect();
    let recorded: HashMap<&str, MainCi> = data
        .goals
        .main_ci
        .iter()
        .map(|(c, s)| (c.as_str(), *s))
        .collect();
    let tiles = pb::DashboardTiles {
        open: count(State::Open),
        in_progress: count(State::InProgress),
        queued: work
            .iter()
            .flat_map(|w| &w.items)
            .filter(|i| queued_state(i))
            .count() as u32,
        parked: count(State::Parked),
        needs_you: (waiting_threads + proposals) as u32,
        prs_open: (open.len() + local_open) as u32,
        prs_review: open.iter().filter(|p| p.review_waits).count() as u32,
        sessions_running: sessions.iter().filter(|s| mine(&s.repo)).count() as u32,
        session_limit: 0,
        main_ci: data
            .repos
            .iter()
            .filter(|r| mine(r))
            .map(|r| pb::DashboardMainCi {
                repo: r.clone(),
                state: main_ci(recorded.get(r.as_str()).copied().unwrap_or(MainCi::None)).into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };

    let one_shot: HashSet<&str> = data
        .work
        .repositories
        .iter()
        .flat_map(|w| &w.items)
        .filter(|i| i.one_shot)
        .map(|i| i.goal_id.as_str())
        .collect();
    let now_cards = data
        .goals
        .running
        .iter()
        .filter(|g| mine(&g.cwd))
        .map(|g| {
            let session = sessions
                .iter()
                .find(|s| !g.session_id.is_empty() && s.id == g.session_id);
            let waits = session.map_or(String::new(), |s| {
                match (s.finishing.as_str(), s.state.as_str()) {
                    ("", "running" | "") => String::new(),
                    ("", state) => state.to_owned(),
                    (finishing, _) => finishing.to_owned(),
                }
            });
            pb::DashboardNow {
                goal_id: g.goal_id.clone(),
                issue_id: g.issue_id.clone(),
                title: g.title.clone(),
                repo: g.cwd.clone(),
                group_n: g.group_n,
                groups: g.groups,
                steps_done: g.steps_done,
                steps_total: g.steps_total,
                session_id: session.map(|s| s.id.clone()).unwrap_or_default(),
                started_ms: session
                    .and_then(|s| iso_ms(&s.started_at))
                    .unwrap_or_default(),
                waits,
                pr_url: g.pr_url.clone(),
                pr_ci: pr_ci(g.pr_ci).into(),
                one_shot: one_shot.contains(g.goal_id.as_str()),
                ..Default::default()
            }
        })
        .collect();

    let next = work
        .iter()
        .map(|w| pb::WorkRepository {
            items: w
                .items
                .iter()
                .filter(|i| queued_state(i))
                .take(NEXT_ITEMS)
                .cloned()
                .collect(),
            ..(*w).clone()
        })
        .collect();

    let rank = |p: Option<Priority>| match p {
        Some(Priority::Urgent) => 0,
        _ => 1,
    };
    let mut priorities: Vec<&&issues_board::Item> = issues
        .iter()
        .filter(|i| {
            i.state == State::Open && matches!(i.priority, Some(Priority::Urgent | Priority::High))
        })
        .filter(|i| !in_queue.contains(i.id.as_str()))
        .collect();
    priorities.sort_by_key(|i| (rank(i.priority), -i.created_ms));

    // Merges, each PR once: goal PRs and Local PRs, by (repository, number).
    let mut merges: HashMap<(String, i64), (Option<i64>, i64)> = HashMap::new();
    for p in data
        .local_prs
        .iter()
        .filter(|p| p.state == LocalPrState::Merged && mine(&p.repo))
    {
        merges.insert(
            (p.repo.clone(), p.number as i64),
            (Some(p.created_ms), p.merged_ms),
        );
    }
    for m in data.goals.merged.iter().filter(|m| mine(&m.cwd)) {
        merges
            .entry((m.cwd.clone(), m.number))
            .or_insert((m.opened_ms, m.at_ms));
    }

    let this_monday = monday(today);
    let first_monday = this_monday - (WEEKS - 1) * 7;
    let mut weeks: Vec<pb::DashboardWeek> = (0..WEEKS)
        .map(|w| pb::DashboardWeek {
            week_start_ms: (first_monday + w * 7) * DAY - off,
            ..Default::default()
        })
        .collect();
    let week_of = |ms: i64| {
        let d = monday(day_of(ms, off));
        (d >= first_monday && d <= this_monday).then(|| ((d - first_monday) / 7) as usize)
    };
    let first_tp_day = today - THROUGHPUT_DAYS + 1;
    let mut daily: Vec<pb::DashboardDay> = (0..THROUGHPUT_DAYS)
        .map(|d| pb::DashboardDay {
            day_start_ms: (first_tp_day + d) * DAY - off,
            ..Default::default()
        })
        .collect();
    let day_in = |ms: i64| {
        let d = day_of(ms, off);
        (d >= first_tp_day && d <= today).then(|| (d - first_tp_day) as usize)
    };
    for i in &issues {
        if let Some(w) = week_of(i.created_ms) {
            weeks[w].created += 1;
        }
        if let Some(d) = day_in(i.created_ms) {
            daily[d].created += 1;
        }
        if let Some(w) = i.closed_ms.and_then(week_of) {
            weeks[w].closed += 1;
        }
        if let Some(d) = i.closed_ms.and_then(day_in) {
            daily[d].closed += 1;
        }
    }
    for (_, at) in merges.values() {
        if let Some(w) = week_of(*at) {
            weeks[w].merged += 1;
        }
        if let Some(d) = day_in(*at) {
            daily[d].merged += 1;
        }
    }

    let breakdown_state = [State::Open, State::InProgress, State::Parked]
        .into_iter()
        .map(|s| pb::DashboardSlice {
            label: s.words().to_owned(),
            count: count(s),
            ..Default::default()
        })
        .collect();
    let breakdown_lane = breakdown(&issues, |i| &i.lane);
    let all_milestones = &data.issues.milestones;
    let names: HashMap<i64, &str> = all_milestones
        .iter()
        .map(|m| (m.id, m.name.as_str()))
        .collect();
    // A completed one holds parked issues at most: they are left out with it, never counted as in none.
    let completed: HashSet<i64> = all_milestones
        .iter()
        .filter(|m| m.completed_ms != 0)
        .map(|m| m.id)
        .collect();
    let working: Vec<_> = issues
        .iter()
        .copied()
        .filter(|i| !completed.contains(&i.milestone))
        .collect();
    let breakdown_milestone = breakdown(&working, |i| {
        names.get(&i.milestone).copied().unwrap_or_default()
    });

    let first_day = today - PULSE_DAYS + 1;
    let mut days = vec![0u32; PULSE_DAYS as usize];
    let events = data.issues.events.iter().chain(&data.goals.events);
    for (at, _) in events.filter(|(_, r)| mine(r)) {
        let d = day_of(*at, off);
        if d >= first_day && d <= today {
            days[(d - first_day) as usize] += 1;
        }
    }
    let pulse = pb::DashboardPulse {
        first_day_ms: first_day * DAY - off,
        total: days.iter().sum(),
        active_days: days.iter().filter(|d| **d > 0).count() as u32,
        days,
        ..Default::default()
    };

    let issue_done: Vec<(i64, i64)> = issues
        .iter()
        .filter_map(|i| i.closed_ms.map(|c| (c, c - i.created_ms)))
        .collect();
    let pr_done: Vec<(i64, i64)> = merges
        .values()
        .filter_map(|(opened, at)| opened.map(|o| (*at, at - o)))
        .collect();
    let goal_done: Vec<(i64, i64)> = data
        .goals
        .to_pr
        .iter()
        .filter(|(cwd, ..)| mine(cwd))
        .map(|(_, setup, pr)| (*pr, pr - setup))
        .collect();
    let speed = pb::DashboardSpeed {
        issue: Some(speed(&issue_done, today, off)).into(),
        pr: Some(speed(&pr_done, today, off)).into(),
        goal: Some(speed(&goal_done, today, off)).into(),
        ..Default::default()
    };

    let keys: HashMap<&str, &str> = data
        .issues
        .issues
        .iter()
        .map(|i| (i.id.as_str(), i.key.as_str()))
        .collect();
    let mut activity: Vec<pb::DashboardActivity> = data
        .issues
        .recent
        .iter()
        .filter(|e| mine(&e.repo))
        .map(|e| pb::DashboardActivity {
            at_ms: e.at_ms,
            who: e.who.clone(),
            what: e.action.clone(),
            subject: pb::DashboardSubject::DASHBOARD_SUBJECT_ISSUE.into(),
            subject_id: e.id.clone(),
            title: e.title.clone(),
            key: keys
                .get(e.id.as_str())
                .map_or_else(|| e.key.clone(), |k| (*k).to_owned()),
            repo: e.repo.clone(),
            ..Default::default()
        })
        .chain(data.goals.recent.iter().filter(|e| mine(&e.cwd)).map(|e| {
            pb::DashboardActivity {
                at_ms: e.at_ms,
                who: e.who.clone(),
                what: e.what.clone(),
                subject: match e.pr {
                    true => pb::DashboardSubject::DASHBOARD_SUBJECT_PR,
                    false => pb::DashboardSubject::DASHBOARD_SUBJECT_GOAL,
                }
                .into(),
                subject_id: e.goal_id.clone(),
                title: e.title.clone(),
                repo: e.cwd.clone(),
                ..Default::default()
            }
        }))
        .collect();
    activity.sort_by_key(|a| -a.at_ms);
    activity.truncate(ACTIVITY);

    let mut unfinished: Vec<pb::DashboardMilestone> = all_milestones
        .iter()
        .filter(|m| m.completed_ms == 0)
        .filter_map(|m| {
            let all: Vec<&issues_board::Item> = issues
                .iter()
                .copied()
                .filter(|i| i.milestone == m.id)
                .collect();
            if all.is_empty() && !repo.is_empty() {
                return None;
            }
            milestone(m, &all, off, now)
        })
        .collect();
    // YYYY-MM-DD sorts as its days do; the sort is stable, so the reader's order stands within a day.
    unfinished.sort_by(|a, b| (a.due.is_empty(), &a.due).cmp(&(b.due.is_empty(), &b.due)));

    pb::WatchStatsResponse {
        repositories: data
            .repos
            .iter()
            .map(|p| pb::DashboardRepository {
                path: p.clone(),
                name: name_of(p),
                forge: data.forge_of.get(p).cloned().unwrap_or_default(),
                ..Default::default()
            })
            .collect(),
        tiles: Some(tiles).into(),
        now: now_cards,
        next,
        priorities: priorities.into_iter().map(|i| issue_of(i)).collect(),
        throughput: weeks,
        throughput_days: daily,
        breakdown_state,
        breakdown_lane,
        breakdown_milestone,
        milestones: unfinished,
        no_milestone: issues
            .iter()
            .filter(|i| i.milestone == 0 && matches!(i.state, State::Open | State::InProgress))
            .count() as u32,
        pulse: Some(pulse).into(),
        speed: Some(speed).into(),
        recent_issues: issues
            .iter()
            .take(RECENT_ISSUES)
            .map(|i| issue_of(i))
            .collect(),
        activity,
        burnup: burnup(&issues, off, now),
        held_up: Some(held_up(data, mine, off, now)).into(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_start_on_monday_and_medians_take_the_middle() {
        // 2026-11-18 (day 20775) was a Wednesday; its Monday is 2026-11-16.
        assert_eq!(monday(20775), 20773);
        assert_eq!(monday(20773), 20773);
        assert_eq!(median(&mut [5, 1, 3]), 3);
        assert_eq!(median(&mut [4, 1, 3, 2]), 2);
        assert_eq!(median(&mut []), 0);
        // An hour east moves 23:30 UTC to the next local day.
        assert_eq!(day_of(DAY - 30 * 60 * 1000, 60 * 60 * 1000), 1);
    }

    #[test]
    fn burnup_days_follow_the_readers_offset() {
        // 11:06 UTC on day 20775; 14 hours east it is 01:06 on local day 20776.
        let now = 1_795_000_000_000;
        let off = 14 * 60 * 60 * 1000;
        // Closed at 23:00 UTC on day 20774: 13:00 on local day 20775.
        let closed = 20775 * DAY - 60 * 60 * 1000;
        let mut data = Data::default();
        data.issues.issues = vec![issues_board::Item {
            id: "i".into(),
            key: String::new(),
            title: "T".into(),
            state: State::Closed,
            priority: None,
            lane: String::new(),
            milestone: 0,
            repo: "/r".into(),
            created_ms: 20770 * DAY,
            closed_ms: Some(closed),
            changes: vec![(20770 * DAY, State::Open), (closed, State::Closed)],
        }];
        let b = build(&data, "", 14 * 60, now).burnup;
        assert_eq!(b.len(), 84);
        let day = |back: usize| {
            let d = &b[b.len() - 1 - back];
            (d.day_ms, d.scope, d.done)
        };
        assert_eq!(day(0), (20776 * DAY - off, 1, 1));
        assert_eq!(day(1), (20775 * DAY - off, 1, 1));
        // In UTC days it closed on day 20774; at the reader's offset, not yet then.
        assert_eq!(day(2), (20774 * DAY - off, 1, 0));
        assert_eq!(day(7), (20769 * DAY - off, 0, 0));
    }

    #[test]
    fn repositories_carry_their_forge_name() {
        let data = Data {
            repos: vec!["/a/app".into(), "/a/local".into()],
            forge_of: [("/a/app".to_owned(), "team/app".to_owned())].into(),
            ..Default::default()
        };
        let got: Vec<_> = build(&data, "", 0, 0)
            .repositories
            .into_iter()
            .map(|r| (r.path, r.name, r.forge))
            .collect();
        let row = |p: &str, n: &str, f: &str| (p.to_owned(), n.to_owned(), f.to_owned());
        assert_eq!(
            got,
            [
                row("/a/app", "app", "team/app"),
                row("/a/local", "local", "")
            ]
        );
    }

    #[test]
    fn now_cards_carry_their_session_its_start_what_it_waits_on_and_one_shot() {
        let running = |goal: &str, session: &str| goals_board::Running {
            goal_id: goal.into(),
            issue_id: "i".into(),
            title: "T".into(),
            cwd: "/r".into(),
            group_n: 2,
            groups: 3,
            steps_done: 1,
            steps_total: 4,
            session_id: session.into(),
            pr_url: "local:/r#1".into(),
            pr_ci: PrCi::Failed,
        };
        let session = |id: &str, running: bool, state: &str, finishing: &str| pb::TerminalSession {
            id: id.into(),
            running,
            state: state.into(),
            finishing: finishing.into(),
            started_at: "2026-11-18T10:00:00Z".into(),
            repo: "/r".into(),
            ..Default::default()
        };
        let mut data = Data::default();
        data.goals.running = vec![
            running("g1", "s1"),
            running("g2", "s2"),
            running("g3", "s3"),
        ];
        data.terminals.sessions = vec![
            session("s1", true, "running", "tests"),
            session("s2", true, "paused", ""),
            // Ended: no session works it now.
            session("s3", false, "running", ""),
        ];
        data.work.repositories = vec![pb::WorkRepository {
            cwd: "/r".into(),
            items: vec![pb::WorkItem {
                goal_id: "g2".into(),
                one_shot: true,
                ..Default::default()
            }],
            ..Default::default()
        }];
        let r = build(&data, "/r", 0, 1_795_000_000_000);
        let started = iso_ms("2026-11-18T10:00:00Z").unwrap();
        let got: Vec<_> = r
            .now
            .iter()
            .map(|c| {
                (
                    c.session_id.as_str(),
                    c.started_ms,
                    c.waits.as_str(),
                    c.one_shot,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("s1", started, "tests", false),
                ("s2", started, "paused", true),
                ("", 0, "", false)
            ]
        );
        let c = &r.now[0];
        assert_eq!(
            (c.group_n, c.groups, c.steps_done, c.steps_total),
            (2, 3, 1, 4)
        );
        assert_eq!(c.pr_ci.as_known(), Some(pb::PrCiState::PR_CI_STATE_FAILED));
        assert!(
            build(&data, "/other", 0, 0).now.is_empty(),
            "the filter applies"
        );
    }

    fn goal_pr(goal: &str, n: u32, at: i64) -> goals_board::GoalPr {
        goals_board::GoalPr {
            goal_id: goal.into(),
            title: goal.into(),
            cwd: "/r".into(),
            url: format!("https://f/a/b/pulls/{n}"),
            merged: true,
            last_merge_ms: Some(at),
        }
    }

    fn merged_bug(id: &str, n: u32, at: i64) -> issues_board::MergedBug {
        let url = format!("https://f/a/b/pulls/{n}");
        issues_board::MergedBug {
            id: id.into(),
            title: id.into(),
            repo: "/r".into(),
            at_ms: at,
            closed_by: url.clone(),
            links: vec![url],
        }
    }

    /// Each week's first day, whether it is too early, and its work in order: `!` before what needed a fix.
    fn weeks(data: &Data, repo: &str, off_minutes: i32, now: i64) -> Vec<(i64, bool, String)> {
        let off = i64::from(off_minutes) * 60 * 1000;
        let held_up = build(data, repo, off_minutes, now).held_up;
        let week = |w: &pb::DashboardHeldUpWeek| {
            let work = w.work.iter().map(|w| match w.needed_fix {
                true => format!("!{}", w.subject_id),
                false => w.subject_id.clone(),
            });
            let start = day_of(w.week_start_ms, off);
            (start, w.too_early, work.collect::<Vec<_>>().join(" "))
        };
        held_up.weeks.iter().map(week).collect()
    }

    #[test]
    fn young_weeks_are_too_early_to_tell_and_weeks_before_the_first_cause_are_left_out() {
        // Day 20773 is a Monday. Now is the Sunday that ends its week, at noon.
        let (monday, now) = (20773, 20779 * DAY + DAY / 2);
        let mut data = Data::default();
        data.goals.prs = (0..14i64)
            .map(|w| goal_pr(&format!("g{w}"), w as u32, (monday - 7 * w) * DAY))
            .collect();
        assert!(weeks(&data, "", 0, now).is_empty(), "nobody named a cause");
        assert_eq!(build(&data, "", 0, now).held_up.since_ms, 0);

        // Named on a Thursday: its whole week shows, and none before it.
        let since = (monday - 7 * 3 + 3) * DAY;
        data.issues.first_cause_ms = Some(since);
        assert_eq!(build(&data, "", 0, now).held_up.since_ms, since);
        let week = |w: i64, early| (monday - 7 * w, early, format!("g{w}"));
        assert_eq!(
            weeks(&data, "", 0, now),
            [week(3, false), week(2, false), week(1, true), week(0, true)]
        );
        // The day before, the last 14 days still reach the last day of the week before.
        assert_eq!(
            weeks(&data, "", 0, now - DAY)[1..],
            [week(2, true), week(1, true), week(0, true)]
        );
        // Never more than 12 weeks.
        data.issues.first_cause_ms = Some((monday - 7 * 30) * DAY);
        let all = weeks(&data, "", 0, now);
        assert_eq!((all.len(), &all[0]), (12, &week(11, false)));
        // The reader's own days: an hour west, a merge at Monday 00:00 UTC is Sunday's.
        assert_eq!(weeks(&data, "", -60, now).last().unwrap().2, "");
    }

    #[test]
    fn a_bug_merged_without_a_goal_is_counted_once() {
        let (at, now) = (20773 * DAY, 20775 * DAY);
        let mut data = Data::default();
        data.issues.first_cause_ms = Some(at);
        // One goal with two pull requests, one not merged yet; another whose only one is open.
        data.goals.prs = vec![
            goal_pr("two", 1, at + 5),
            goal_pr("two", 2, at + 5),
            goals_board::GoalPr {
                merged: false,
                ..goal_pr("two", 3, at + 5)
            },
            goals_board::GoalPr {
                merged: false,
                last_merge_ms: None,
                ..goal_pr("open", 4, at)
            },
        ];
        data.issues.merged_bugs = vec![
            // The goal's own bug.
            merged_bug("goals", 1, at + 9),
            merged_bug("alone", 7, at + 7),
            merged_bug("newer", 8, at + 8),
            // Closed with a pull request it isn't linked to.
            issues_board::MergedBug {
                links: vec![],
                ..merged_bug("unlinked", 9, at)
            },
        ];
        let got = |data: &Data, repo: &str| weeks(data, repo, 0, now).remove(0).2;
        assert_eq!(got(&data, ""), "newer alone two");
        // A cause names a pull request by its page, whatever tab the url ends in. What needed a fix comes first.
        data.issues.blamed = vec![
            "https://f/a/b/pulls/2/files".into(),
            "https://f/a/b/pulls/7".into(),
        ];
        assert_eq!(got(&data, "/r"), "!alone !two newer");
        assert_eq!(got(&data, "/other"), "");
    }
}
