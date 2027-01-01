//! The issue work record (goals/new-issue): issues an agent proposed in a New issue session, each stage stored as
//! markdown with its JSON beside it, and the proposals waiting for the reader's decision.

use std::collections::HashMap;

use anvil_core::local::terminal::uuid_v4;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use tokio::sync::watch;

use crate::actors::AppError;
use crate::forge::{Forge, Forges, forge_for};
use crate::local::goals::Goals;
use crate::local::ledger::{self, Actor, Change, Ledger, Subject};
pub use crate::local::proposals::Answer;
use crate::local::proposals::{Board, ProposalKind};
use crate::otp::{CallError, ChildSpec, Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1::{
    Decision, IssueGrooming, Proposal, TicketDecision as WireDecision, WatchProposalsResponse,
};
use crate::{casts, requests};

mod causes;
pub mod dashboard;
mod lanes;
mod milestones;
mod projects;
pub mod start;
use crate::proto::anvil::v1::{HeldUpBug, Lane, Milestone};
use anvil_core::local::cause::Cause;
use anvil_core::local::issue::{Grooming, Priority, TicketDecision};
pub use causes::{Caused, Uncaused};
pub use lanes::{LaneEdit, NO_LANE, priority, repo_key};
pub use milestones::{MilestoneEdit, NO_MILESTONE, due_day, same_name};
pub use projects::Resolved;

/// The issue record and its waiting proposals: a cheap handle to the `issues` server.
#[derive(Clone)]
pub struct Issues {
    server: Handle<IssuesServer>,
    /// The waiting proposals, shared with goals.
    board: Board,
    /// Every recorded change moves its revision.
    ledger: Ledger,
}

/// The server is restarting (or gone): the call is refused, not lost.
fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The issue record is unavailable: {e}"))
}

impl Issues {
    /// The handle; nothing runs until `child_spec` is started under the root, after the board.
    pub fn new(board: Board, ledger: Ledger) -> Self {
        Self {
            server: Handle::new(),
            board,
            ledger,
        }
    }

    /// `goals` starts later: it is only called when the reader clears a ready mark.
    pub fn child_spec(&self, pool: SqlitePool, forges: Handle<Forges>, goals: Goals) -> ChildSpec {
        ChildSpec::worker(
            "issues",
            &self.server,
            (pool, self.board.clone(), self.ledger.clone(), forges, goals),
        )
    }

    /// Moves after every recorded change to an issue or a goal: a watcher reads what it shows again.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.ledger.watch()
    }

    /// Every waiting proposal, goals' included.
    pub fn watch(&self) -> watch::Receiver<WatchProposalsResponse> {
        self.board.watch()
    }

    /// Records a proposal from `session` (creating its issue at the first one); [`Issues::put`] waits for the reader.
    pub async fn propose(
        &self,
        session: &str,
        kind: &str,
        cwd: &str,
        title: &str,
        body: &str,
    ) -> Result<Proposal, AppError> {
        let msg = issue::Propose {
            session: session.to_owned(),
            kind: kind.to_owned(),
            cwd: cwd.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Puts up a proposal on the shared board and waits for the reader. A proposal still waiting from the same
    /// session is cancelled.
    pub async fn put(&self, proposal: Proposal) -> Answer {
        self.board.put(proposal).await
    }

    /// The reader's decision on `session`'s waiting proposal, `card` (or the point of contact's, in their place: `by`):
    /// recorded with the proposal, and sent to the agent.
    pub async fn decide(
        &self,
        session: &str,
        card: &str,
        decision: Decision,
        feedback: &str,
        by: Actor,
    ) -> Result<(), AppError> {
        let msg = issue::Decide(
            session.to_owned(),
            card.to_owned(),
            decision,
            feedback.to_owned(),
            by,
        );
        self.server.send(msg).await.map_err(down)?
    }

    /// The latest issue `session` proposed, and its progress.
    pub async fn of_session(&self, session: &str) -> Result<Option<(String, String)>, AppError> {
        let msg = issue::OfSession(session.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Cancel on a New issue session: its waiting proposal is withdrawn and its unsaved issues are archived.
    pub async fn discard(&self, session: &str) -> Result<(), AppError> {
        let msg = issue::Discard(session.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// The shared proposal board.
    pub fn board(&self) -> &Board {
        &self.board
    }

    /// Withdraws `session`'s waiting proposal (the session ended, or the agent stopped waiting).
    pub async fn withdraw(&self, session: &str) {
        self.board.withdraw(session).await
    }

    /// Issues past a proposal, newest first; the archived ones too when `archived`.
    pub async fn list(&self, archived: bool) -> Result<Vec<Issue>, AppError> {
        self.server
            .send(issue::List(archived))
            .await
            .map_err(down)?
    }

    /// The issue, its stages, and the whole record as one markdown document.
    pub async fn get(&self, id: &str) -> Result<GetIssueResponse, AppError> {
        let msg = issue::Get(id.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Keeps an approved issue (see `Db::save`).
    pub async fn save(&self, id: &str) -> Result<Issue, AppError> {
        let msg = issue::Save(id.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// An issue's lane (one of its repository's; 0 for none) and priority, by `actor`.
    pub async fn set_lane(
        &self,
        actor: Actor,
        id: &str,
        lane: i64,
        priority: Option<Priority>,
    ) -> Result<Issue, AppError> {
        let msg = issue::SetLane(actor, id.to_owned(), lane, priority);
        self.server.send(msg).await.map_err(down)?
    }

    /// The lanes of `cwd`'s repository, in order, as kept; the archived ones too, after, when `archived`. Their
    /// progress (done, total, lead time) only when `progress`: it reads every issue's history.
    pub async fn lanes(
        &self,
        cwd: &str,
        archived: bool,
        progress: bool,
    ) -> Result<Vec<Lane>, AppError> {
        let msg = issue::ListLanes(cwd.to_owned(), archived, progress);
        self.server.send(msg).await.map_err(down)?
    }

    /// A new lane at the end of `cwd`'s repository's, by `actor`.
    pub async fn create_lane(&self, actor: Actor, cwd: &str, name: &str) -> Result<Lane, AppError> {
        let msg = issue::CreateLane(actor, cwd.to_owned(), name.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Lane `id`'s page (`GetLane`).
    pub async fn lane(
        &self,
        id: i64,
    ) -> Result<crate::proto::anvil::v1::GetLaneResponse, AppError> {
        self.server.send(issue::GetLane(id)).await.map_err(down)?
    }

    /// `actor`'s change to lane `id`; its repository's lanes after, archived ones last.
    pub async fn edit_lane(
        &self,
        actor: Actor,
        id: i64,
        edit: LaneEdit,
    ) -> Result<Vec<Lane>, AppError> {
        let msg = issue::EditLane(actor, id, edit);
        self.server.send(msg).await.map_err(down)?
    }

    /// Every milestone, in order, the completed ones last, with its done of total.
    pub async fn milestones(&self) -> Result<Vec<Milestone>, AppError> {
        self.server
            .send(issue::ListMilestones)
            .await
            .map_err(down)?
    }

    /// A new milestone at the end, by `actor`.
    pub async fn create_milestone(&self, actor: Actor, name: &str) -> Result<Milestone, AppError> {
        let msg = issue::CreateMilestone(actor, name.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// `actor`'s change to milestone `id`; every milestone after it.
    pub async fn edit_milestone(
        &self,
        actor: Actor,
        id: i64,
        edit: MilestoneEdit,
    ) -> Result<Vec<Milestone>, AppError> {
        let msg = issue::EditMilestone(actor, id, edit);
        self.server.send(msg).await.map_err(down)?
    }

    /// An issue's milestone (0 for none), by `actor`; it never marks the issue ready.
    pub async fn set_milestone(
        &self,
        actor: Actor,
        id: &str,
        milestone: i64,
    ) -> Result<Issue, AppError> {
        let msg = issue::SetMilestone(actor, id.to_owned(), milestone);
        self.server.send(msg).await.map_err(down)?
    }

    /// Moves a saved issue to `to`: a close needs `evidence`, a park a `reason` (`anvil_core::local::issue`).
    pub async fn set_state(
        &self,
        actor: Actor,
        id: &str,
        to: &str,
        reason: &str,
        evidence: Option<Evidence>,
    ) -> Result<Issue, AppError> {
        let msg = issue::SetState {
            actor,
            id: id.to_owned(),
            to: to.to_owned(),
            reason: reason.to_owned(),
            evidence,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// A comment on the issue, kept in its history.
    pub async fn comment(&self, actor: Actor, id: &str, body: &str) -> Result<(), AppError> {
        let msg = issue::Comment {
            actor,
            id: id.to_owned(),
            body: body.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// What the issue is about: bug, idea, correction or work.
    pub async fn set_type(&self, id: &str, to: &str) -> Result<Issue, AppError> {
        let msg = issue::SetType(id.to_owned(), to.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Changes a saved issue's title and text, by `actor`; `None` leaves that one as it is.
    pub async fn edit(
        &self,
        actor: Actor,
        id: &str,
        title: Option<String>,
        body: Option<String>,
    ) -> Result<Issue, AppError> {
        let msg = issue::Edit {
            actor,
            id: id.to_owned(),
            title,
            body,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// `actor` decides automated ticket `id` of the repository at `cwd`: block, defer or fix. Recorded on its history.
    pub async fn triage(
        &self,
        actor: Actor,
        cwd: &str,
        id: &str,
        decision: TicketDecision,
    ) -> Result<Issue, AppError> {
        let msg = issue::Triage {
            actor,
            cwd: cwd.to_owned(),
            id: id.to_owned(),
            decision,
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// The reader's mark that the issue is ready for work; only a ready issue can be queued.
    pub async fn set_ready(&self, id: &str, ready: bool) -> Result<Issue, AppError> {
        let msg = issue::SetReady(id.to_owned(), ready);
        self.server.send(msg).await.map_err(down)?
    }

    /// Hides the issue from the lists (it is kept, with its history), or shows it there again.
    pub async fn set_archived(&self, id: &str, archived: bool) -> Result<Issue, AppError> {
        let msg = issue::SetArchived(id.to_owned(), archived);
        self.server.send(msg).await.map_err(down)?
    }

    pub async fn create(&self, new: NewIssue) -> Result<Issue, AppError> {
        self.server.send(issue::Create(new)).await.map_err(down)?
    }

    /// The issue a tool's `id` names (`Db::resolve`).
    pub async fn resolve(&self, named: &str) -> Result<Resolved, AppError> {
        let msg = issue::Resolve(named.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Every keyed issue's Anvil key, by its id.
    pub async fn keys(&self) -> Result<HashMap<String, String>, AppError> {
        self.server.send(issue::Keys).await.map_err(down)?
    }

    /// The Overview dashboard's issue rows; its events since `since_ms`.
    pub async fn dashboard(&self, since_ms: i64) -> Result<dashboard::Dashboard, AppError> {
        self.server
            .send(issue::Dashboard(since_ms))
            .await
            .map_err(down)?
    }

    /// Every issue event since `since_ms`, newest first: what the Overview's briefing reports.
    pub async fn events_since(&self, since_ms: i64) -> Result<Vec<dashboard::Event>, AppError> {
        self.server
            .send(issue::EventsSince(since_ms))
            .await
            .map_err(down)?
    }

    /// Every lane and project event since `since_ms`, newest first: what the Overview's briefing reports.
    pub async fn plan_events_since(
        &self,
        since_ms: i64,
    ) -> Result<Vec<dashboard::PlanEvent>, AppError> {
        self.server
            .send(issue::PlanEventsSince(since_ms))
            .await
            .map_err(down)?
    }

    /// Every project, with its repositories.
    pub async fn projects(&self) -> Result<Vec<Project>, AppError> {
        self.server.send(issue::ListProjects).await.map_err(down)?
    }

    /// A new project by `actor`: a name and a key prefix (upper-case letters) no other project has.
    pub async fn create_project(
        &self,
        actor: Actor,
        name: &str,
        prefix: &str,
    ) -> Result<Project, AppError> {
        let msg = issue::CreateProject(actor, name.to_owned(), prefix.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Links the repository `path` is in to `project`, numbering its keyless issues oldest first.
    pub async fn link_repo(
        &self,
        actor: Actor,
        project: i64,
        path: &str,
    ) -> Result<Project, AppError> {
        let msg = issue::LinkRepo(actor, project, path.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Unlinks the repository `path` is in from its project; its issues keep their keys.
    pub async fn unlink_repo(&self, actor: Actor, path: &str) -> Result<(), AppError> {
        let msg = issue::UnlinkRepo(actor, path.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Links a pull request to the issue; its merge closes it.
    pub async fn link(
        &self,
        actor: Actor,
        id: &str,
        repo: &str,
        number: i64,
        url: &str,
    ) -> Result<(), AppError> {
        let msg = issue::Link {
            actor,
            id: id.to_owned(),
            repo: repo.to_owned(),
            number,
            url: url.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Records what caused bug `id` (the `bug_cause` tool, once its pull request or commit was found): the last answer
    /// wins, each one an event in its history.
    pub async fn set_cause(&self, actor: Actor, id: &str, cause: Cause) -> Result<(), AppError> {
        let msg = issue::SetCause(actor, id.to_owned(), cause);
        self.server.send(msg).await.map_err(down)?
    }

    /// The causes named for the bugs of the repository at `repo` (its main checkout), oldest first.
    pub async fn causes(&self, repo: &str) -> Result<Vec<Caused>, AppError> {
        let msg = issue::Causes(repo.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// The bugs whose cause is one of these pull requests (by url).
    pub async fn caused_by(&self, prs: Vec<String>) -> Result<Vec<HeldUpBug>, AppError> {
        self.server.send(issue::CausedBy(prs)).await.map_err(down)?
    }

    /// The bug the pull request at `url` is linked to, other than `except`: its id and title.
    pub async fn bug_of_pr(
        &self,
        url: &str,
        except: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        let msg = issue::BugOfPr {
            url: url.to_owned(),
            except: except.to_owned(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Which of these issues are bugs whose cause nobody named.
    pub async fn uncaused(&self, ids: Vec<String>) -> Result<Vec<Uncaused>, AppError> {
        self.server
            .send(issue::ListUncaused(ids))
            .await
            .map_err(down)?
    }

    /// The folder of issue `id`; none for an unknown one.
    pub async fn cwd(&self, id: &str) -> Result<Option<String>, AppError> {
        self.server
            .send(issue::Cwd(id.to_owned()))
            .await
            .map_err(down)?
    }

    /// `owner/name` of `cwd`'s origin on the configured Forgejo; empty when it isn't there.
    pub async fn repo(&self, cwd: &str) -> Result<String, AppError> {
        self.server
            .send(issue::Repo(cwd.to_owned()))
            .await
            .map_err(down)
    }

    /// Links the PR at `url` (its page on the configured Forgejo), for the reader or an agent's `issue_link_pr`.
    pub async fn link_url(&self, actor: Actor, id: &str, url: &str) -> Result<(), AppError> {
        let msg = issue::LinkUrl(actor, id.to_owned(), url.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// Records the branch and worktree Start work made for issue `id`, and moves it in progress (by the reader).
    pub async fn started(&self, m: issue::Started) -> Result<Issue, AppError> {
        self.server.send(m).await.map_err(down)?
    }

    /// The branch Start work made for issue `id`, if any: (main checkout, branch, worktree).
    pub async fn started_branch(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, String)>, AppError> {
        let msg = issue::StartedBranch(id.to_owned());
        self.server.send(msg).await.map_err(down)?
    }

    /// A Local PR opened from `branch` of the repository at `repo` (its main checkout): linked to the issue Start work
    /// made that branch for, by Anvil. Another branch: nothing.
    pub async fn branch_pr(&self, repo: &str, branch: &str, number: u64) -> Result<(), AppError> {
        let msg = issue::BranchPr(repo.to_owned(), branch.to_owned(), number);
        self.server.send(msg).await.map_err(down)?
    }

    /// PR `number` of `repo` (its forge's repository key) merged: each open issue linked to it closes when all its
    /// linked PRs have merged.
    pub async fn pr_merged(&self, repo: &str, number: i64) -> Result<(), AppError> {
        let msg = issue::PrMerged(repo.to_owned(), number);
        self.server.send(msg).await.map_err(down)?
    }

    /// Reads every open issue's linked PRs (the PR watcher's tick): an issue whose linked PRs have all merged closes.
    pub async fn check_open_links(&self) -> Result<(), AppError> {
        self.server
            .send(issue::CheckOpenLinks)
            .await
            .map_err(down)?
    }

    /// Reads the issue's linked PRs on Forgejo: when every one has merged, the issue closes with the last as
    /// evidence, by Forgejo. Not signed in, or Forgejo unreachable: nothing changes.
    pub async fn check_links(&self, id: &str) -> Result<(), AppError> {
        let msg = issue::CheckLinks(id.to_owned());
        self.server.send(msg).await.map_err(down)?
    }
}

pub struct NewIssue {
    pub actor: Actor,
    /// The session that records it (its goal and group come from it); empty for the reader.
    pub session: String,
    /// claude | pi; empty for the reader.
    pub kind: String,
    pub cwd: String,
    pub r#type: String,
    pub title: String,
    pub body: String,
    /// A goal named outright (a correction outside the goal's own sessions); empty: the session's.
    pub goal: String,
    /// A correction's old wording.
    pub replaces: String,
}

pub mod issue {
    use super::*;

    pub struct Propose {
        pub session: String,
        pub kind: String,
        pub cwd: String,
        pub title: String,
        pub body: String,
    }
    pub struct Decide(pub String, pub String, pub Decision, pub String, pub Actor);
    pub struct OfSession(pub String);
    pub struct Discard(pub String);
    pub struct List(pub bool);
    pub struct Get(pub String);
    pub struct Save(pub String);
    pub struct SetLane(pub Actor, pub String, pub i64, pub Option<Priority>);
    pub struct ListLanes(pub String, pub bool, pub bool);
    pub struct CreateLane(pub Actor, pub String, pub String);
    pub struct EditLane(pub Actor, pub i64, pub LaneEdit);
    pub struct GetLane(pub i64);
    pub struct EditLaneAt(pub Actor, pub i64, pub LaneEdit);
    /// By the actor, in the repository, named.
    pub struct CreateLaneAt(pub Actor, pub String, pub String);
    pub struct ListMilestones;
    pub struct CreateMilestone(pub Actor, pub String);
    pub struct EditMilestone(pub Actor, pub i64, pub MilestoneEdit);
    pub struct SetMilestone(pub Actor, pub String, pub i64);
    pub struct SetState {
        pub actor: Actor,
        pub id: String,
        pub to: String,
        pub reason: String,
        pub evidence: Option<Evidence>,
    }
    pub struct Comment {
        pub actor: Actor,
        pub id: String,
        pub body: String,
    }
    pub struct SetType(pub String, pub String);
    pub struct Edit {
        pub actor: Actor,
        pub id: String,
        pub title: Option<String>,
        pub body: Option<String>,
    }
    /// The point of contact's decision on an automated ticket of the repository at `cwd`.
    pub struct Triage {
        pub actor: Actor,
        pub cwd: String,
        pub id: String,
        pub decision: TicketDecision,
    }
    /// The reader's ready-for-work mark; recorded as the reader's, so no session can pass itself.
    pub struct SetReady(pub String, pub bool);
    pub struct SetArchived(pub String, pub bool);
    pub struct Create(pub NewIssue);
    pub struct Link {
        pub actor: Actor,
        pub id: String,
        pub repo: String,
        pub number: i64,
        pub url: String,
    }
    pub struct SetCause(pub Actor, pub String, pub Cause);
    pub struct Causes(pub String);
    pub struct ListUncaused(pub Vec<String>);
    pub struct CausedBy(pub Vec<String>);
    pub struct BugOfPr {
        pub url: String,
        pub except: String,
    }
    pub struct CheckLinks(pub String);
    pub struct LinkUrl(pub Actor, pub String, pub String);
    pub struct Cwd(pub String);
    pub struct Repo(pub String);
    pub struct ListProjects;
    pub struct Resolve(pub String);
    pub struct Keys;
    pub struct Dashboard(pub i64);
    pub struct EventsSince(pub i64);
    pub struct PlanEventsSince(pub i64);
    /// By the actor: name, prefix.
    pub struct CreateProject(pub Actor, pub String, pub String);
    /// By the actor: project, a folder of the repository.
    pub struct LinkRepo(pub Actor, pub i64, pub String);
    pub struct UnlinkRepo(pub Actor, pub String);
    /// Start work made this branch and worktree for the issue (by the reader).
    pub struct Started {
        pub id: String,
        pub repo_path: String,
        pub branch: String,
        pub worktree: String,
    }
    pub struct StartedBranch(pub String);
    /// A PR merged: (its forge's repository key, number).
    pub struct PrMerged(pub String, pub i64);
    pub struct CheckOpenLinks;
    /// A Local PR opened: (main checkout, head branch, number).
    pub struct BranchPr(pub String, pub String, pub u64);

    requests!(IssuesServer, Call {
        // Infinity: git and Forgejo bound them, and a call may queue behind a Save reading origins with git.
        Propose => Result<Proposal, AppError>, timeout = INFINITY;
        Decide => Result<(), AppError>, timeout = INFINITY;
        OfSession => Result<Option<(String, String)>, AppError>, timeout = INFINITY;
        Discard => Result<(), AppError>, timeout = INFINITY;
        List => Result<Vec<Issue>, AppError>, timeout = INFINITY;
        Get => Result<GetIssueResponse, AppError>, timeout = INFINITY;
        Save => Result<Issue, AppError>, timeout = INFINITY;
        SetLane => Result<Issue, AppError>, timeout = INFINITY;
        ListLanes => Result<Vec<Lane>, AppError>, timeout = INFINITY;
        CreateLane => Result<Lane, AppError>, timeout = INFINITY;
        EditLane => Result<Vec<Lane>, AppError>, timeout = INFINITY;
        GetLane => Result<crate::proto::anvil::v1::GetLaneResponse, AppError>, timeout = INFINITY;
        EditLaneAt => Result<String, AppError>, timeout = INFINITY;
        CreateLaneAt => Result<Lane, AppError>, timeout = INFINITY;
        ListMilestones => Result<Vec<Milestone>, AppError>, timeout = INFINITY;
        CreateMilestone => Result<Milestone, AppError>, timeout = INFINITY;
        EditMilestone => Result<Vec<Milestone>, AppError>, timeout = INFINITY;
        SetMilestone => Result<Issue, AppError>, timeout = INFINITY;
        SetState => Result<Issue, AppError>, timeout = INFINITY;
        Comment => Result<(), AppError>, timeout = INFINITY;
        SetType => Result<Issue, AppError>, timeout = INFINITY;
        Edit => Result<Issue, AppError>, timeout = INFINITY;
        Triage => Result<Issue, AppError>, timeout = INFINITY;
        SetReady => Result<Issue, AppError>, timeout = INFINITY;
        SetArchived => Result<Issue, AppError>, timeout = INFINITY;
        Create => Result<Issue, AppError>, timeout = INFINITY;
        Link => Result<(), AppError>, timeout = INFINITY;
        SetCause => Result<(), AppError>, timeout = INFINITY;
        Causes => Result<Vec<Caused>, AppError>, timeout = INFINITY;
        ListUncaused => Result<Vec<Uncaused>, AppError>, timeout = INFINITY;
        CausedBy => Result<Vec<crate::proto::anvil::v1::HeldUpBug>, AppError>, timeout = INFINITY;
        BugOfPr => Result<Option<(String, String)>, AppError>, timeout = INFINITY;
        CheckLinks => Result<(), AppError>, timeout = INFINITY;
        LinkUrl => Result<(), AppError>, timeout = INFINITY;
        Cwd => Result<Option<String>, AppError>, timeout = INFINITY;
        Repo => String, timeout = INFINITY;
        ListProjects => Result<Vec<Project>, AppError>, timeout = INFINITY;
        Resolve => Result<Resolved, AppError>, timeout = INFINITY;
        Keys => Result<HashMap<String, String>, AppError>, timeout = INFINITY;
        Dashboard => Result<super::dashboard::Dashboard, AppError>, timeout = INFINITY;
        EventsSince => Result<Vec<super::dashboard::Event>, AppError>, timeout = INFINITY;
        PlanEventsSince => Result<Vec<super::dashboard::PlanEvent>, AppError>, timeout = INFINITY;
        CreateProject => Result<Project, AppError>, timeout = INFINITY;
        LinkRepo => Result<Project, AppError>, timeout = INFINITY;
        UnlinkRepo => Result<(), AppError>, timeout = INFINITY;
        Started => Result<Issue, AppError>, timeout = INFINITY;
        StartedBranch => Result<Option<(String, String, String)>, AppError>, timeout = INFINITY;
        BranchPr => Result<(), AppError>, timeout = INFINITY;
        PrMerged => Result<(), AppError>, timeout = INFINITY;
        CheckOpenLinks => Result<(), AppError>, timeout = INFINITY;
    });
    casts!(IssuesServer, Cast {});
}

impl GenServer for IssuesServer {
    type Args = (SqlitePool, Board, Ledger, Handle<Forges>, Goals);
    type Call = issue::Call;
    type Cast = issue::Cast;
    type Info = ();

    async fn init(
        (pool, board, ledger, forges, goals): Self::Args,
        _: &Ctx<Self>,
    ) -> Result<Self, String> {
        let db = Db {
            pool,
            ledger,
            forges,
            goals,
        };
        Ok(Self { db, board })
    }
}

impl HandleCall<issue::Propose> for IssuesServer {
    async fn handle_call(
        &mut self,
        m: issue::Propose,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Propose> {
        Reply::now(
            self.db
                .propose(&m.session, &m.kind, &m.cwd, &m.title, &m.body)
                .await,
        )
    }
}

impl HandleCall<issue::Decide> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Decide(session, card, decision, feedback, by): issue::Decide,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Decide> {
        Reply::now(self.decide(&session, &card, decision, &feedback, &by).await)
    }
}

impl HandleCall<issue::OfSession> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::OfSession(session): issue::OfSession,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::OfSession> {
        Reply::now(self.db.of_session(&session).await)
    }
}

impl HandleCall<issue::Discard> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Discard(session): issue::Discard,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Discard> {
        Reply::now(self.discard(&session).await)
    }
}

impl HandleCall<issue::List> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::List(archived): issue::List,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::List> {
        let db = self.db.clone();
        Reply::off(async move { db.list(archived).await })
    }
}

impl HandleCall<issue::Get> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Get(id): issue::Get,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Get> {
        let db = self.db.clone();
        Reply::off(async move { db.get(&id).await })
    }
}

impl HandleCall<issue::Save> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Save(id): issue::Save,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Save> {
        Reply::now(self.db.save(&id).await)
    }
}

impl HandleCall<issue::SetLane> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::SetLane(actor, id, lane, priority): issue::SetLane,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetLane> {
        let db = self.db.clone();
        Reply::off(async move { db.set_lane(&actor, &id, lane, priority).await })
    }
}

impl HandleCall<issue::ListLanes> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::ListLanes(cwd, archived, progress): issue::ListLanes,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::ListLanes> {
        let db = self.db.clone();
        Reply::off(async move {
            let path = repo_key(&cwd).await;
            db.lanes(&path, archived, progress).await
        })
    }
}

impl HandleCall<issue::CreateLaneAt> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::CreateLaneAt(actor, path, name): issue::CreateLaneAt,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::CreateLaneAt> {
        // On the loop, with no git: two at once never make the same name twice.
        Reply::now(self.db.create_lane(&actor, &path, &name).await)
    }
}

impl HandleCall<issue::CreateLane> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::CreateLane(actor, cwd, name): issue::CreateLane,
        ctx: &Ctx<Self>,
    ) -> Reply<Self, issue::CreateLane> {
        // The repository through git, off the loop; then the lane made on it.
        let me = ctx.handle();
        Reply::off(async move {
            let path = repo_key(&cwd).await;
            me.send(issue::CreateLaneAt(actor, path, name))
                .await
                .map_err(down)?
        })
    }
}

impl HandleCall<issue::EditLane> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::EditLane(actor, id, edit): issue::EditLane,
        ctx: &Ctx<Self>,
    ) -> Reply<Self, issue::EditLane> {
        // The edit on the loop; then the repository's lanes, read off it.
        let (db, me) = (self.db.clone(), ctx.handle());
        Reply::off(async move {
            let path = me
                .send(issue::EditLaneAt(actor, id, edit))
                .await
                .map_err(down)??;
            db.lanes(&path, true, true).await
        })
    }
}

impl HandleCall<issue::GetLane> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::GetLane(id): issue::GetLane,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::GetLane> {
        // Off the loop: the repository's folders are read through git.
        let db = self.db.clone();
        Reply::off(async move { db.lane_page(id).await })
    }
}

impl HandleCall<issue::EditLaneAt> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::EditLaneAt(actor, id, edit): issue::EditLaneAt,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::EditLaneAt> {
        Reply::now(self.db.edit_lane(&actor, id, &edit).await)
    }
}

impl HandleCall<issue::ListMilestones> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::ListMilestones: issue::ListMilestones,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::ListMilestones> {
        Reply::now(self.db.milestones().await)
    }
}

impl HandleCall<issue::CreateMilestone> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::CreateMilestone(actor, name): issue::CreateMilestone,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::CreateMilestone> {
        Reply::now(self.db.create_milestone(&actor, &name).await)
    }
}

impl HandleCall<issue::EditMilestone> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::EditMilestone(actor, id, edit): issue::EditMilestone,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::EditMilestone> {
        Reply::now(self.db.edit_milestone(&actor, id, &edit).await)
    }
}

impl HandleCall<issue::SetMilestone> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::SetMilestone(actor, id, milestone): issue::SetMilestone,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetMilestone> {
        Reply::now(self.db.set_milestone(&actor, &id, milestone).await)
    }
}

impl HandleCall<issue::SetState> for IssuesServer {
    async fn handle_call(
        &mut self,
        m: issue::SetState,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetState> {
        let db = self.db.clone();
        Reply::off(async move {
            db.set_state(&m.actor, &m.id, &m.to, &m.reason, m.evidence.as_ref())
                .await
        })
    }
}

impl HandleCall<issue::Comment> for IssuesServer {
    async fn handle_call(
        &mut self,
        m: issue::Comment,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Comment> {
        Reply::now(self.db.comment(&m.actor, &m.id, &m.body).await)
    }
}

impl HandleCall<issue::SetType> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::SetType(id, to): issue::SetType,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetType> {
        let db = self.db.clone();
        Reply::off(async move { db.set_type(&id, &to).await })
    }
}

impl HandleCall<issue::Edit> for IssuesServer {
    async fn handle_call(&mut self, m: issue::Edit, _: &Ctx<Self>) -> Reply<Self, issue::Edit> {
        Reply::now(self.db.edit(&m).await)
    }
}

impl HandleCall<issue::Triage> for IssuesServer {
    async fn handle_call(&mut self, m: issue::Triage, _: &Ctx<Self>) -> Reply<Self, issue::Triage> {
        let db = self.db.clone();
        // Off the loop: placing the issue's folder reads git.
        Reply::off(async move { db.triage(&m.actor, &m.cwd, &m.id, m.decision).await })
    }
}

impl HandleCall<issue::SetReady> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::SetReady(id, ready): issue::SetReady,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetReady> {
        let db = self.db.clone();
        Reply::off(async move { db.set_ready(&id, ready).await })
    }
}

impl HandleCall<issue::SetArchived> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::SetArchived(id, archived): issue::SetArchived,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetArchived> {
        let db = self.db.clone();
        Reply::off(async move { db.set_archived(&id, archived).await })
    }
}

impl HandleCall<issue::Create> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Create(new): issue::Create,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Create> {
        let db = self.db.clone();
        Reply::off(async move { db.create(&new).await })
    }
}

impl HandleCall<issue::Link> for IssuesServer {
    async fn handle_call(&mut self, m: issue::Link, _: &Ctx<Self>) -> Reply<Self, issue::Link> {
        Reply::now(
            self.db
                .link(&m.actor, &m.id, &m.repo, m.number, &m.url)
                .await,
        )
    }
}

impl HandleCall<issue::SetCause> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::SetCause(actor, id, cause): issue::SetCause,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::SetCause> {
        Reply::now(self.db.set_cause(&actor, &id, &cause).await)
    }
}

impl HandleCall<issue::Causes> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Causes(repo): issue::Causes,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Causes> {
        Reply::now(self.db.causes(&repo).await)
    }
}

impl HandleCall<issue::ListUncaused> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::ListUncaused(ids): issue::ListUncaused,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::ListUncaused> {
        Reply::now(self.db.uncaused(&ids).await)
    }
}

impl HandleCall<issue::Repo> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Repo(cwd): issue::Repo,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Repo> {
        // git off the loop.
        let pool = self.db.pool.clone();
        Reply::off(async move { repo_of(&pool, &cwd).await })
    }
}

impl HandleCall<issue::LinkUrl> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::LinkUrl(actor, id, url): issue::LinkUrl,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::LinkUrl> {
        if let Some((path, number)) = crate::forge::local::parse_pr_url(url.trim()) {
            // A Local PR: git and the Local forge, off the loop. No Forgejo needed.
            let db = self.db.clone();
            return Reply::off(async move { db.link_local(&actor, &id, &path, number).await });
        }
        let base = match crate::actors::base(&self.db.pool).await {
            Ok(Some(b)) => b,
            Ok(None) => {
                return Reply::now(Err(AppError::Precondition(
                    "Set Forgejo's address in Settings first.".into(),
                )));
            }
            Err(e) => return Reply::now(Err(e.into())),
        };
        let Some((repo, number)) = pr_of_url(&base, &url) else {
            return Reply::now(Err(AppError::Invalid(format!(
                "Not a pull request on {base}: paste its page, {base}/owner/name/pulls/1."
            ))));
        };
        let url = format!("{}/{repo}/pulls/{number}", base.trim_end_matches('/'));
        Reply::now(self.db.link(&actor, &id, &repo, number, &url).await)
    }
}

impl HandleCall<issue::ListProjects> for IssuesServer {
    async fn handle_call(
        &mut self,
        _: issue::ListProjects,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::ListProjects> {
        let db = self.db.clone();
        Reply::off(async move { db.projects().await })
    }
}

impl HandleCall<issue::Resolve> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Resolve(named): issue::Resolve,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Resolve> {
        let db = self.db.clone();
        Reply::off(async move { db.resolve(&named).await })
    }
}

impl HandleCall<issue::Cwd> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Cwd(id): issue::Cwd,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Cwd> {
        let cwd = sqlx::query_scalar("SELECT cwd FROM issues WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db.pool)
            .await;
        Reply::now(cwd.map_err(AppError::from))
    }
}

impl HandleCall<issue::Keys> for IssuesServer {
    async fn handle_call(&mut self, _: issue::Keys, _: &Ctx<Self>) -> Reply<Self, issue::Keys> {
        let db = self.db.clone();
        Reply::off(async move { db.keys().await })
    }
}

impl HandleCall<issue::Dashboard> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::Dashboard(since): issue::Dashboard,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Dashboard> {
        let db = self.db.clone();
        Reply::off(async move { db.dashboard(since).await })
    }
}

impl HandleCall<issue::EventsSince> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::EventsSince(since): issue::EventsSince,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::EventsSince> {
        let db = self.db.clone();
        Reply::off(async move { db.events_since(since, -1).await })
    }
}

impl HandleCall<issue::PlanEventsSince> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::PlanEventsSince(since): issue::PlanEventsSince,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::PlanEventsSince> {
        let db = self.db.clone();
        Reply::off(async move { db.plan_events_since(since).await })
    }
}

impl HandleCall<issue::CreateProject> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::CreateProject(actor, name, prefix): issue::CreateProject,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::CreateProject> {
        let db = self.db.clone();
        Reply::off(async move { db.create_project(&actor, &name, &prefix).await })
    }
}

impl HandleCall<issue::LinkRepo> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::LinkRepo(actor, project, folder): issue::LinkRepo,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::LinkRepo> {
        // git off the loop; the link and the numbering in one transaction.
        let db = self.db.clone();
        Reply::off(async move {
            let path = crate::local::main_checkout(&folder)
                .await
                .map_err(|_| AppError::Invalid(format!("{folder} is not a git repository.")))?;
            // Only issues from before `issues.repo` need git; every newer one is found by its repository.
            let cwds = db.keyless_cwds(&path).await?;
            db.link_repo(&actor, project, &path, &cwds).await
        })
    }
}

impl HandleCall<issue::UnlinkRepo> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::UnlinkRepo(actor, folder): issue::UnlinkRepo,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::UnlinkRepo> {
        let db = self.db.clone();
        Reply::off(async move {
            let path = repo_key(&folder).await;
            db.unlink_repo(&actor, &path).await
        })
    }
}

impl HandleCall<issue::Started> for IssuesServer {
    async fn handle_call(
        &mut self,
        m: issue::Started,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::Started> {
        let db = self.db.clone();
        Reply::off(async move { db.started(&m).await })
    }
}

impl HandleCall<issue::StartedBranch> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::StartedBranch(id): issue::StartedBranch,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::StartedBranch> {
        let db = self.db.clone();
        Reply::off(async move { db.started_branch(&id).await })
    }
}

impl HandleCall<issue::BranchPr> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::BranchPr(repo, branch, number): issue::BranchPr,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::BranchPr> {
        // Off the loop: LocalPrs waits on it from its own.
        let db = self.db.clone();
        Reply::off(async move { db.branch_pr(&repo, &branch, number).await })
    }
}

impl HandleCall<issue::PrMerged> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::PrMerged(repo, number): issue::PrMerged,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::PrMerged> {
        // The forges off the loop: LocalPrs waits on it from a merge.
        let db = self.db.clone();
        Reply::off(async move { db.check_linked(Some((&repo, number))).await })
    }
}

impl HandleCall<issue::CheckOpenLinks> for IssuesServer {
    async fn handle_call(
        &mut self,
        _: issue::CheckOpenLinks,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::CheckOpenLinks> {
        let db = self.db.clone();
        Reply::off(async move { db.check_linked(None).await })
    }
}

/// `owner/name` and the number of a PR page on the Forgejo at `base`.
pub fn pr_of_url(base: &str, url: &str) -> Option<(String, i64)> {
    let rest = url
        .trim()
        .strip_prefix(base.trim_end_matches('/'))?
        .strip_prefix('/')?;
    let parts: Vec<&str> = rest.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        [owner, name, "pulls", n, ..] if !owner.is_empty() && !name.is_empty() => Some((
            format!("{owner}/{name}"),
            n.parse().ok().filter(|n| *n > 0)?,
        )),
        _ => None,
    }
}

impl HandleCall<issue::CheckLinks> for IssuesServer {
    async fn handle_call(
        &mut self,
        issue::CheckLinks(id): issue::CheckLinks,
        _: &Ctx<Self>,
    ) -> Reply<Self, issue::CheckLinks> {
        // Forgejo off the loop.
        let db = self.db.clone();
        Reply::off(async move { db.check_links(&id).await })
    }
}

/// What every handler reads and writes: the database, and the ledger every change is recorded in. Cloned into the
/// work a call runs off the loop.
#[derive(Clone)]
struct Db {
    pool: SqlitePool,
    ledger: Ledger,
    forges: Handle<Forges>,
    /// The work queue's owner.
    goals: Goals,
}

pub struct IssuesServer {
    db: Db,
    board: Board,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Db {
    /// Records a proposal from `session` (creating its issue at the first one): the proposal to put up.
    async fn propose(
        &self,
        session: &str,
        kind: &str,
        cwd: &str,
        title: &str,
        body: &str,
    ) -> Result<Proposal, AppError> {
        let (title, body) = (title.trim(), body.trim());
        if title.is_empty() {
            return Err(AppError::Invalid("The issue needs a title.".into()));
        }
        let now = now_ms();
        // git before the transaction.
        let repo = repo_key(cwd).await;
        let mut tx = crate::begin(&self.pool).await?;
        let existing: Option<(String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, title, progress, state FROM issues WHERE session_id = ? AND archived_ms IS NULL \
             ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(&mut *tx)
        .await?;
        let before = existing.as_ref().map_or(
            serde_json::Value::Null,
            |(_, t, p, s)| json!({ "title": t, "progress": p, "state": s }),
        );
        let mut key = None;
        let id = match existing {
            // A proposal again: it has no state until it is saved again (the old one is in the event).
            Some((id, _, _, _)) => {
                sqlx::query(
                    "UPDATE issues SET title = ?, body = ?, progress = 'drafted', state = NULL, updated_ms = ? \
                     WHERE id = ?",
                )
                .bind(title)
                .bind(body)
                .bind(now)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
                id
            }
            None => {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).expect("the system's random source");
                let id = uuid_v4(bytes);
                // The type chosen on the New issue form (the session's row); 'work' for a session without one.
                sqlx::query(
                    "INSERT INTO issues (id, cwd, repo, session_id, kind, title, body, progress, created_ms, \
                     updated_ms, type) VALUES (?, ?, ?, ?, ?, ?, ?, 'drafted', ?, ?, \
                     COALESCE(NULLIF((SELECT issue_type FROM terminals WHERE id = ?), ''), 'work'))",
                )
                .bind(&id)
                .bind(cwd)
                .bind(&repo)
                .bind(session)
                .bind(kind)
                .bind(title)
                .bind(body)
                .bind(now)
                .bind(now)
                .bind(session)
                .execute(&mut *tx)
                .await?;
                // A draft takes its key now: a cancelled session leaves a gap in the numbers.
                key = projects::assign_key(&mut tx, &id, &repo).await?;
                id
            }
        };
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(n), 0) + 1 FROM issue_stages WHERE issue_id = ? AND stage = 'proposal'",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO issue_stages (issue_id, stage, n, markdown, json, created_ms) VALUES (?, 'proposal', ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(n)
        .bind(format!("# {title}\n\n{body}\n"))
        .bind(json!({ "title": title, "body": body }).to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Issue,
            id: &id,
            action: "proposed",
            from: before,
            to: json!({ "title": title, "progress": "drafted", "proposal": n, "key": key }),
        };
        ledger::record(&mut tx, &Actor::Session(session.to_owned()), change).await?;
        self.ledger.commit(tx).await?;
        Ok(Proposal {
            session_id: session.to_owned(),
            issue_id: id,
            n: n as i32,
            title: title.to_owned(),
            body: body.to_owned(),
            body_html: anvil_core::markdown::render(body, &Default::default(), 2),
            kind: ProposalKind::Issue.as_str().into(),
            ..Default::default()
        })
    }

    /// The latest issue `session` proposed, and its progress.
    async fn of_session(&self, session: &str) -> Result<Option<(String, String)>, AppError> {
        Ok(sqlx::query_as(
            "SELECT id, progress FROM issues WHERE session_id = ? AND archived_ms IS NULL \
             ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(&self.pool)
        .await?)
    }
}

impl IssuesServer {
    /// The reader's decision on `session`'s waiting proposal: recorded with the proposal, and sent to the agent.
    async fn decide(
        &self,
        session: &str,
        card: &str,
        decision: Decision,
        feedback: &str,
        by: &Actor,
    ) -> Result<(), AppError> {
        let word = match decision {
            Decision::DECISION_APPROVE => "approved",
            Decision::DECISION_APPROVE_WITH_FEEDBACK => "approved_with_feedback",
            Decision::DECISION_DENY => "denied",
            _ => return Err(AppError::Invalid("Choose a decision.".into())),
        };
        // Read, not taken: a failed write below must leave the proposal waiting for another try.
        let Some(p) = self
            .board
            .answered(session, card)
            .await?
            .filter(|p| ProposalKind::of(p) == Some(ProposalKind::Issue))
        else {
            return Err(AppError::Precondition(
                "No proposal is waiting in that session.".into(),
            ));
        };
        let p = &p;
        let record =
            json!({ "title": p.title, "body": p.body, "decision": word, "feedback": feedback });
        let mut tx = crate::begin(&self.db.pool).await?;
        sqlx::query(
            "UPDATE issue_stages SET json = ? WHERE issue_id = ? AND stage = 'proposal' AND n = ?",
        )
        .bind(record.to_string())
        .bind(&p.issue_id)
        .bind(p.n)
        .execute(&mut *tx)
        .await?;
        if decision != Decision::DECISION_DENY {
            sqlx::query("UPDATE issues SET progress = 'approved', updated_ms = ? WHERE id = ?")
                .bind(now_ms())
                .bind(&p.issue_id)
                .execute(&mut *tx)
                .await?;
        }
        let change = Change {
            subject: Subject::Issue,
            id: &p.issue_id,
            action: "decided",
            from: json!({ "proposal": p.n }),
            to: json!({ "decision": word, "feedback": feedback.trim() }),
        };
        ledger::record(&mut tx, by, change).await?;
        // Only the reader grooms: the point of contact approving in their place does not.
        if decision != Decision::DECISION_DENY && *by == Actor::Reader {
            groom(&mut tx, &p.issue_id, Grooming::Approved).await?;
        }
        self.db.ledger.commit(tx).await?;
        let answer = Answer::Decided {
            decision,
            feedback: feedback.trim().to_owned(),
            json: String::new(),
        };
        if !self.board.answer(session, card, answer).await? {
            return Err(AppError::Precondition(
                "No proposal is waiting in that session.".into(),
            ));
        }
        Ok(())
    }

    /// Cancel on a New issue session: its waiting proposal is withdrawn and its unsaved issues are archived (a
    /// saved or filed one stays as it is). Nothing is deleted.
    async fn discard(&self, session: &str) -> Result<(), AppError> {
        // The rows first: the session has ended, so a Cancel that failed after them could not be tried again.
        let mut tx = crate::begin(&self.db.pool).await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM issues WHERE session_id = ? AND progress IN ('drafted', 'approved') \
             AND archived_ms IS NULL",
        )
        .bind(session)
        .fetch_all(&mut *tx)
        .await?;
        for id in &ids {
            sqlx::query("UPDATE issues SET archived_ms = ?, updated_ms = ? WHERE id = ?")
                .bind(now_ms())
                .bind(now_ms())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Issue,
                id,
                action: "archived",
                from: serde_json::Value::Null,
                to: json!({ "why": "the New issue session was cancelled" }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        self.db.ledger.commit(tx).await?;
        self.board.withdraw(session).await;
        Ok(())
    }
}

// ---- Saving, filing and reading the record (PR C) ----

use crate::proto::anvil::v1::{
    GetIssueResponse, Issue, IssueEvent, IssueEvidence, IssueLink, IssueStage, Project,
};
use anvil_core::local::issue::{Evidence, State, Type};
use anvil_core::local::transcript;

type Row = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    String,
);
const COLUMNS: &str = "id, cwd, session_id, kind, title, body, progress, forgejo_url, created_ms, updated_ms, \
                       type, state, archived_ms, goal_id, group_n, replaces";

fn issue_of(r: Row) -> Issue {
    Issue {
        id: r.0,
        cwd: r.1,
        session_id: r.2,
        kind: r.3,
        title: r.4,
        body: r.5,
        progress: r.6,
        forgejo_url: r.7,
        created_ms: r.8,
        updated_ms: r.9,
        r#type: r.10,
        state: r.11.unwrap_or_default(),
        archived_ms: r.12.unwrap_or_default(),
        goal_id: r.13.unwrap_or_default(),
        group_n: r.14.unwrap_or_default() as i32,
        replaces: r.15,
        ..Default::default()
    }
}

/// `owner/name` when `origin` (https, ssh:// or scp-style `git@host:owner/name`) is on the Forgejo at `base`.
pub fn forgejo_repo(origin: &str, base: &str) -> Option<String> {
    let host_of = |u: &str| {
        url::Url::parse(u)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    };
    let base_host = host_of(base)?;
    let origin = origin.trim();
    let (host, path) = if origin.contains("://") {
        let u = url::Url::parse(origin).ok()?;
        (u.host_str()?.to_ascii_lowercase(), u.path().to_owned())
    } else {
        // scp-style: [user@]host:owner/name
        let (left, path) = origin.split_once(':')?;
        (
            left.rsplit('@').next()?.to_ascii_lowercase(),
            path.to_owned(),
        )
    };
    let path = path.trim_matches('/');
    // One clone suffix only: a repository may itself be named `tool.git`.
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    (host == base_host && !owner.is_empty() && !name.is_empty() && !name.contains('/'))
        .then(|| format!("{owner}/{name}"))
}

/// The `owner/name` on the configured Forgejo that `cwd`'s origin names; empty when none. The URL as configured,
/// before `url.<x>.insteadOf` rewrites (a mirror or a local copy for fetching still names its Forgejo repository).
pub async fn repo_of(pool: &SqlitePool, cwd: &str) -> String {
    let Ok(Some(base)) = crate::actors::base(pool).await else {
        return String::new();
    };
    let origin = crate::local::git(cwd, &["config", "--get", "remote.origin.url"])
        .await
        .unwrap_or_default();
    forgejo_repo(&String::from_utf8_lossy(&origin), &base).unwrap_or_default()
}

/// Where a goal's PR lives: a repository on the signed-in Forgejo (`owner/name`), or Local (the main checkout).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrHome {
    Forgejo(String),
    Local(String),
}

impl PrHome {
    /// The repository key the forge's calls take.
    pub fn key(&self) -> String {
        match self {
            PrHome::Forgejo(repo) => repo.clone(),
            PrHome::Local(path) => crate::forge::local::repo_key(path),
        }
    }
}

/// A goal's stored PR url, read: its home and number, or a Forgejo PR Anvil can't reach signed out (or signed in to
/// another Forgejo).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredPr {
    Found(PrHome, u64),
    SignedOut,
}

/// The refusal for a Forgejo PR asked for while signed out.
pub fn sign_in_for(url: &str) -> AppError {
    AppError::Precondition(format!(
        "{url} is on Forgejo: sign in to Forgejo (Settings) to reach it."
    ))
}

/// The repository on the signed-in Forgejo that `cwd`'s origin is, whatever "Keep pull requests in Anvil" says: for
/// links, commits and pull requests already there.
pub async fn origin_repo(forges: &Handle<Forges>, cwd: &str) -> Result<Option<String>, AppError> {
    let has_origin = crate::local::git_text(cwd, &["remote"])
        .await?
        .lines()
        .any(|r| r == "origin");
    if has_origin && let Some(base) = crate::forge::forgejo_signed_in(forges).await? {
        let origin = crate::local::git_text(cwd, &["config", "--get", "remote.origin.url"]).await?;
        return Ok(forgejo_repo(&origin, &base));
    }
    Ok(None)
}

/// Where a goal's new PR opens: Local when the repository keeps its pull requests in Anvil, else Forgejo when `cwd`'s
/// origin is on the signed-in Forgejo, else Local. Only for a PR still to open: an existing PR's home is its stored
/// url's (`stored_pr`), and a goal that has one opens its next there (`goals::group::next_home`).
pub async fn pr_home(forges: &Handle<Forges>, cwd: &str) -> Result<PrHome, AppError> {
    if !crate::forge::keeps_prs(forges, cwd).await?
        && let Some(repo) = origin_repo(forges, cwd).await?
    {
        return Ok(PrHome::Forgejo(repo));
    }
    Ok(PrHome::Local(crate::local::prs::main_checkout(cwd).await?))
}

/// A goal's stored PR url read: a `local:` url is Local whatever the sign-in; a Forgejo url is Forgejo while signed
/// in, `SignedOut` otherwise. Never turns one into the other. Its host isn't matched against the configured base:
/// Forgejo writes its page urls from its own ROOT_URL, which may name the server otherwise than the base does.
pub async fn stored_pr(forges: &Handle<Forges>, url: &str) -> Result<StoredPr, AppError> {
    if let Some((path, n)) = crate::forge::local::parse_pr_url(url) {
        return Ok(StoredPr::Found(PrHome::Local(path), n));
    }
    // A PR page on a Forgejo: its own scheme and host as the base.
    let host_end = url
        .find("://")
        .and_then(|i| url[i + 3..].find('/').map(|j| i + 3 + j));
    let Some((repo, n)) = host_end.and_then(|end| pr_of_url(&url[..end], url)) else {
        return Err(AppError::Invalid(format!(
            "{url} is not a pull request's page."
        )));
    };
    Ok(match crate::forge::forgejo_signed_in(forges).await? {
        Some(_) => StoredPr::Found(PrHome::Forgejo(repo), n as u64),
        None => StoredPr::SignedOut,
    })
}

/// What a branch made for an issue starts with: its key and a dash, or nothing.
pub(crate) fn branch_prefix(key: &str) -> String {
    match key {
        "" => String::new(),
        key => format!("{key}-"),
    }
}

impl Db {
    async fn row(&self, id: &str) -> Result<Row, AppError> {
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM issues WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| AppError::Invalid("No such issue.".into()))
    }

    async fn issue(&self, id: &str) -> Result<Issue, AppError> {
        let r = self.row(id).await?;
        self.with_beside(issue_of(r)).await
    }

    /// The rest of the issue, kept beside its row: its key, readiness, grooming, ticket decision, lane, priority
    /// and milestone.
    async fn with_beside(&self, mut issue: Issue) -> Result<Issue, AppError> {
        // Read beside Row: it is at sqlx's 16-column tuple limit.
        let beside: Option<(bool, Option<String>, String, bool)> = sqlx::query_as(
            "SELECT i.ready, p.prefix || '-' || i.key_n, i.groomed, i.automated FROM issues i \
             LEFT JOIN projects p ON p.id = i.project_id WHERE i.id = ?",
        )
        .bind(&issue.id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some((ready, key, groomed, automated)) = beside {
            (issue.ready, issue.key, issue.automated) = (ready, key.unwrap_or_default(), automated);
            issue.groomed = grooming_wire(Grooming::parse(&groomed)).into();
        }
        if issue.automated {
            let mut conn = self.pool.acquire().await?;
            issue.ticket_decision = decision_wire(last_triage(&mut conn, &issue.id).await?).into();
        }
        self.with_planning(&mut issue).await?;
        Ok(issue)
    }

    /// Issues past a proposal, newest first; the archived ones too when `archived`.
    async fn list(&self, archived: bool) -> Result<Vec<Issue>, AppError> {
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM issues WHERE progress != 'drafted' AND (? OR archived_ms IS NULL) \
             ORDER BY created_ms DESC"
        ))
        .bind(archived)
        .fetch_all(&self.pool)
        .await?;
        // Every issue's state changes in one read, for each one's stats.
        let changes: Vec<(String, i64, String)> = sqlx::query_as(
            "SELECT subject_id, at_ms, to_json FROM events WHERE subject = 'issue' AND to_json LIKE '%\"state\"%' \
             ORDER BY at_ms, id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut states: HashMap<String, Vec<(i64, State)>> = HashMap::new();
        for (id, at, to) in changes {
            if let Some(state) = state_of(&to) {
                states.entry(id).or_default().push((at, state));
            }
        }
        let now = now_ms();
        let mut out = vec![];
        for r in rows {
            let mut issue = self.with_beside(issue_of(r)).await?;
            let mine = states.get(&issue.id).map(Vec::as_slice).unwrap_or_default();
            issue.stats = Some(stats_of(mine, now)).into();
            out.push(issue);
        }
        Ok(out)
    }

    async fn stages(&self, id: &str) -> Result<Vec<IssueStage>, AppError> {
        let rows: Vec<(String, i64, String, String, i64)> = sqlx::query_as(
            "SELECT stage, n, markdown, json, created_ms FROM issue_stages WHERE issue_id = ? ORDER BY created_ms, n",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(stage, n, markdown, json, created_ms)| IssueStage {
                stage,
                n: n as i32,
                html: anvil_core::markdown::render(&markdown, &Default::default(), 3),
                markdown,
                json,
                created_ms,
                ..Default::default()
            })
            .collect())
    }

    /// The issue's history, oldest first.
    async fn events(&self, id: &str) -> Result<Vec<IssueEvent>, AppError> {
        let rows: Vec<(i64, String, String, String, String, String)> = sqlx::query_as(
            "SELECT at_ms, actor, actor_ref, action, from_json, to_json FROM events \
             WHERE subject = 'issue' AND subject_id = ? ORDER BY at_ms, id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(at_ms, actor, actor_ref, action, from_json, to_json)| {
                // A comment reads as markdown, as the issue's body does.
                let body_html = if action == "comment" {
                    serde_json::from_str::<serde_json::Value>(&to_json)
                        .ok()
                        .and_then(|v| {
                            v["body"]
                                .as_str()
                                .map(|b| anvil_core::markdown::render(b, &Default::default(), 3))
                        })
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                IssueEvent {
                    at_ms,
                    actor,
                    actor_ref,
                    action,
                    from_json,
                    to_json,
                    body_html,
                    ..Default::default()
                }
            })
            .collect())
    }

    async fn evidence(&self, id: &str) -> Result<Vec<IssueEvidence>, AppError> {
        let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
            "SELECT kind, ref, text, at_ms FROM issue_evidence WHERE issue_id = ? ORDER BY at_ms",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(kind, reference, text, at_ms)| IssueEvidence {
                kind,
                reference,
                text,
                at_ms,
                ..Default::default()
            })
            .collect())
    }

    /// The issue, its stages, its history and evidence, and the whole record as one markdown document.
    async fn get(&self, id: &str) -> Result<GetIssueResponse, AppError> {
        let issue = self.issue(id).await?;
        let stages = self.stages(id).await?;
        let events = self.events(id).await?;
        let evidence = self.evidence(id).await?;
        let links = self.links(id).await?;
        let markdown = export(&issue, &stages, &evidence, &events);
        let stats = issue_stats(&events, now_ms());
        Ok(GetIssueResponse {
            stats: Some(stats).into(),
            body_html: anvil_core::markdown::render(&issue.body, &Default::default(), 3),
            issue: Some(issue).into(),
            stages,
            markdown,
            events,
            evidence,
            links,
            cause: self.cause(id).await?.into(),
            ..Default::default()
        })
    }

    async fn links(&self, id: &str) -> Result<Vec<IssueLink>, AppError> {
        let rows: Vec<(String, i64, String, i64)> = sqlx::query_as(
            "SELECT repo, number, url, added_ms FROM issue_links WHERE issue_id = ? ORDER BY added_ms",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(repo, number, url, added_ms)| IssueLink {
                repo,
                number,
                url,
                added_ms,
                ..Default::default()
            })
            .collect())
    }

    async fn create(&self, n: &NewIssue) -> Result<Issue, AppError> {
        let ty = Type::parse(&n.r#type).ok_or_else(|| {
            AppError::Invalid(format!(
                "No type {:?}: bug, idea, correction or work.",
                n.r#type
            ))
        })?;
        let (title, body, replaces) = (n.title.trim(), n.body.trim(), n.replaces.trim());
        if title.is_empty() {
            return Err(AppError::Invalid("The issue needs a title.".into()));
        }
        // git before the transaction. A group's worktree is in its goal's repository.
        let repo = repo_key(&n.cwd).await;
        let mut tx = crate::begin(&self.pool).await?;
        // The session's goal: the group it runs, or the goal it sets up.
        // A group session runs in a worktree that Close removes: its issues keep the goal's folder instead.
        // No session (the reader's own issue): nothing to look up, and a goal still starting has `session_id = ''`.
        let (mut group, mut setup): (Option<(String, i64, String)>, Option<String>) = (None, None);
        if !n.session.is_empty() {
            group = sqlx::query_as(
                "SELECT gg.goal_id, gg.n, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
                 WHERE gg.session_id = ? AND gg.state = 'running'",
            )
            .bind(&n.session)
            .fetch_optional(&mut *tx)
            .await?;
            setup = sqlx::query_scalar(
                "SELECT id FROM goals WHERE session_id = ? AND progress = 'setup'",
            )
            .bind(&n.session)
            .fetch_optional(&mut *tx)
            .await?;
        }
        // Any other session in a worktree (a plan, review or ordinary one) files it under the worktree's repository.
        let (mut goal, mut group_n, cwd) = match (group, setup) {
            (Some((g, n, cwd)), _) => (Some(g), Some(n), cwd),
            (None, Some(g)) => (Some(g), None, repo.clone()),
            (None, None) => (None, None, repo.clone()),
        };
        let named = n.goal.trim();
        if !named.is_empty() && goal.as_deref() != Some(named) {
            let found: Option<String> = sqlx::query_scalar("SELECT id FROM goals WHERE id = ?")
                .bind(named)
                .fetch_optional(&mut *tx)
                .await?;
            if found.is_none() {
                return Err(AppError::Invalid(format!("No goal {named}.")));
            }
            (goal, group_n) = (Some(named.to_owned()), None);
        }
        // An agent's correction names the wording it replaces; the reader's may leave it out (the goal page's form).
        let agent = matches!(n.actor, Actor::Session(_));
        if ty == Type::Correction && ((agent && replaces.is_empty()) || goal.is_none()) {
            return Err(AppError::Invalid(
                "A correction needs the wording it replaces (replaces) and its goal: the session's own, or goal."
                    .into(),
            ));
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("the system's random source");
        let id = uuid_v4(bytes);
        let now = now_ms();
        sqlx::query(
            "INSERT INTO issues (id, cwd, repo, session_id, kind, title, body, progress, state, type, goal_id, \
             group_n, replaces, created_ms, updated_ms) VALUES (?, ?, ?, ?, ?, ?, ?, 'saved', 'open', ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&cwd)
        .bind(&repo)
        .bind(&n.session)
        .bind(&n.kind)
        .bind(title)
        .bind(body)
        .bind(ty.as_str())
        .bind(&goal)
        .bind(group_n)
        .bind(replaces)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let key = projects::assign_key(&mut tx, &id, &repo).await?;
        let change = Change {
            subject: Subject::Issue,
            id: &id,
            action: "created",
            from: serde_json::Value::Null,
            to: json!({ "type": ty.as_str(), "title": title, "state": "open", "goal": goal, "group": group_n,
                        "replaces": replaces, "key": key }),
        };
        ledger::record(&mut tx, &n.actor, change).await?;
        if matches!(n.actor, Actor::System(_)) {
            sqlx::query("UPDATE issues SET automated = 1 WHERE id = ?")
                .bind(&id)
                .execute(&mut *tx)
                .await?;
        }
        // A correction is a goal's note, not work to queue.
        if n.actor == Actor::Reader && ty != Type::Correction {
            groom(&mut tx, &id, Grooming::Created).await?;
        }
        self.ledger.commit(tx).await?;
        self.issue(&id).await
    }

    async fn link(
        &self,
        actor: &Actor,
        id: &str,
        repo: &str,
        number: i64,
        url: &str,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let found: Option<String> = sqlx::query_scalar("SELECT id FROM issues WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        if found.is_none() {
            return Err(AppError::Invalid("No such issue.".into()));
        }
        let added = sqlx::query(
            "INSERT OR IGNORE INTO issue_links (issue_id, repo, number, url, added_ms) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(repo)
        .bind(number)
        .bind(url)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if added {
            let change = Change {
                subject: Subject::Issue,
                id,
                action: "linked",
                from: serde_json::Value::Null,
                to: json!({ "repo": repo, "pr": number, "url": url }),
            };
            ledger::record(&mut tx, actor, change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// Links Local PR `number` of `repo` (a main checkout) to the issue Start work made `branch` for, if any.
    async fn branch_pr(&self, repo: &str, branch: &str, number: u64) -> Result<(), AppError> {
        let issue: Option<String> = sqlx::query_scalar(
            "SELECT issue_id FROM issue_branches WHERE repo_path = ? AND branch = ?",
        )
        .bind(repo)
        .bind(branch)
        .fetch_optional(&self.pool)
        .await?;
        let Some(id) = issue else {
            return Ok(());
        };
        let key = crate::forge::local::repo_key(repo);
        let url = crate::forge::local::pr_url(repo, number);
        self.link(&Actor::System("anvil"), &id, &key, number as i64, &url)
            .await
    }

    /// Links Local PR `number` of the repository `path` is in, once it is found there.
    async fn link_local(
        &self,
        actor: &Actor,
        id: &str,
        path: &str,
        number: u64,
    ) -> Result<(), AppError> {
        let main = crate::local::prs::main_checkout(path).await?;
        let key = crate::forge::local::repo_key(&main);
        let forge = forge_for(&self.forges, &key).await?;
        if let Err(e) = forge
            .pull(&key, number, anvil_core::workbench::Role::Author)
            .await
        {
            return Err(AppError::Invalid(format!(
                "No Local PR #{number} in {main}: {e:?}"
            )));
        }
        let url = crate::forge::local::pr_url(&main, number);
        self.link(actor, id, &key, number as i64, &url).await
    }

    async fn check_links(&self, id: &str) -> Result<(), AppError> {
        let state: Option<Option<String>> =
            sqlx::query_scalar("SELECT state FROM issues WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        if !matches!(state.flatten().as_deref(), Some("open" | "in_progress")) {
            return Ok(());
        }
        // A goal's issue closes with its goal (`goal_done`): a merge of one of its groups' PRs leaves it open.
        let by_goal: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM issue_links WHERE issue_id = ? AND by_goal = 1)",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        // One a goal under way covers too: a session may have linked one group's PR to it.
        if by_goal || self.goals.under_way(id).await? {
            return Ok(());
        }
        let links = self.links(id).await?;
        let Some(last) = links.last() else {
            return Ok(());
        };
        for l in &links {
            // Each through its own forge: a Local PR needs no sign-in. Not signed in: nothing to read a Forgejo PR with.
            let Ok(forge) = forge_for(&self.forges, &l.repo).await else {
                return Ok(());
            };
            let pr = forge
                .pull(
                    &l.repo,
                    l.number as u64,
                    anvil_core::workbench::Role::Author,
                )
                .await;
            match pr {
                Ok(pr) if pr.merged => {}
                Ok(_) => return Ok(()),
                Err(e) => {
                    eprintln!("anvil: reading {}#{} failed: {e:?}", l.repo, l.number);
                    return Ok(());
                }
            }
        }
        // A Local PR's merge is Anvil's own.
        let by = match crate::forge::local::parse_pr_url(&last.url) {
            Some(_) => Actor::System("anvil"),
            None => Actor::System("forgejo"),
        };
        let evidence = Evidence::Pr(last.url.clone());
        match self.set_state(&by, id, "closed", "", Some(&evidence)).await {
            // Closed meanwhile (by the reader, or a second check): nothing to do.
            Err(AppError::Precondition(_)) => Ok(()),
            done => done.map(|_| ()),
        }
    }

    /// The open or in-progress issues linked to PR `number` of `repo` (a forge's repository key), or to any PR.
    async fn linked_open(&self, pr: Option<(&str, i64)>) -> Result<Vec<String>, AppError> {
        let (repo, number) = pr.unzip();
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT l.issue_id FROM issue_links l JOIN issues i ON i.id = l.issue_id \
             WHERE i.state IN (?, ?) AND (?3 IS NULL OR (l.repo = ?3 AND l.number = ?4)) ORDER BY l.issue_id",
        )
        .bind(State::Open.as_str())
        .bind(State::InProgress.as_str())
        .bind(repo)
        .bind(number)
        .fetch_all(&self.pool)
        .await?)
    }

    /// `check_links` for each issue `linked_open` finds; one failure doesn't hold up the others.
    async fn check_linked(&self, pr: Option<(&str, i64)>) -> Result<(), AppError> {
        for id in self.linked_open(pr).await? {
            if let Err(e) = self.check_links(&id).await {
                eprintln!("anvil: checking {id}'s linked PRs failed: {e:?}");
            }
        }
        Ok(())
    }

    /// Writes the stage; whether it changed (an identical one is left as it is).
    async fn put_stage(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        stage: &str,
        markdown: &str,
        json: &serde_json::Value,
    ) -> Result<bool, AppError> {
        let done = sqlx::query(
            "INSERT INTO issue_stages (issue_id, stage, n, markdown, json, created_ms) VALUES (?, ?, 1, ?, ?, ?) \
             ON CONFLICT (issue_id, stage, n) DO UPDATE SET markdown = excluded.markdown, json = excluded.json \
             WHERE markdown != excluded.markdown OR json != excluded.json",
        )
        .bind(id)
        .bind(stage)
        .bind(markdown)
        .bind(json.to_string())
        .bind(now_ms())
        .execute(&mut **tx)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Keeps an approved issue: the conversation (read again, so later turns are in), the final issue with the
    /// reader's feedback, and progress `saved`.
    async fn save(&self, id: &str) -> Result<Issue, AppError> {
        let r = self.row(id).await?;
        let (title, body, progress) = (r.4.clone(), r.5.clone(), r.6.clone());
        if !matches!(progress.as_str(), "approved" | "saved") {
            return Err(AppError::Precondition(
                "Approve the issue before saving it.".into(),
            ));
        }
        // A transcript with no readable turns (rewritten, or a shape this reader doesn't know) never replaces the
        // conversation already kept.
        let turns = crate::local::session_log::transcript(&self.pool, &r.3, &r.2)
            .map(|t| transcript::turns(&t))
            .filter(|t| !t.is_empty());
        let mut tx = crate::begin(&self.pool).await?;
        let mut conversation = false;
        if let Some(turns) = turns {
            let agent = if r.3 == "pi" { "pi" } else { "Claude Code" };
            conversation = Self::put_stage(
                &mut tx,
                id,
                "interview",
                &transcript::markdown(&turns, agent),
                &json!(turns),
            )
            .await?;
        }
        // The feedback the reader approved it with, kept with the issue.
        let feedback: Option<(String,)> = sqlx::query_as(
            "SELECT json FROM issue_stages WHERE issue_id = ? AND stage = 'proposal' ORDER BY n DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let feedback = feedback
            .and_then(|(j,)| serde_json::from_str::<serde_json::Value>(&j).ok())
            .and_then(|j| j["feedback"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let kept = Self::put_stage(
            &mut tx,
            id,
            "issue",
            &format!("# {title}\n\n{body}"),
            &json!({ "title": title, "body": body, "feedback": feedback }),
        )
        .await?;
        let saved = sqlx::query(
            "UPDATE issues SET progress = 'saved', state = 'open', updated_ms = ? WHERE id = ? AND progress = 'approved'",
        )
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        let change = if saved {
            Some(Change {
                subject: Subject::Issue,
                id,
                action: "saved",
                from: json!({ "progress": "approved" }),
                to: json!({ "progress": "saved", "state": "open" }),
            })
        } else if conversation || (kept && !r.2.is_empty()) {
            // Saved again: the conversation or the kept issue read anew.
            Some(Change {
                subject: Subject::Issue,
                id,
                action: "conversation",
                from: serde_json::Value::Null,
                to: json!({ "read_again": true }),
            })
        } else {
            None
        };
        if let Some(change) = change {
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        milestones::reopen_of(&mut tx, &Actor::Reader, id).await?;
        self.ledger.commit(tx).await?;
        self.issue(id).await
    }

    /// A saved issue's state, checked by the ledger's rules; a close keeps its evidence.
    async fn set_state(
        &self,
        actor: &Actor,
        id: &str,
        to: &str,
        reason: &str,
        evidence: Option<&Evidence>,
    ) -> Result<Issue, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        set_state_in(&mut tx, actor, id, to, reason, evidence).await?;
        self.ledger.commit(tx).await?;
        self.issue(id).await
    }

    /// The branch and worktree Start work made for issue `id`: (main checkout, branch, worktree).
    async fn started_branch(&self, id: &str) -> Result<Option<(String, String, String)>, AppError> {
        Ok(sqlx::query_as(
            "SELECT repo_path, branch, worktree FROM issue_branches WHERE issue_id = ? ORDER BY started_ms DESC",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Start work by the reader: the branch and worktree recorded, and the issue moved Open → InProgress, at once.
    async fn started(&self, s: &issue::Started) -> Result<Issue, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let added = sqlx::query(
            "INSERT OR IGNORE INTO issue_branches (issue_id, repo_path, branch, worktree, started_ms) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&s.id)
        .bind(&s.repo_path)
        .bind(&s.branch)
        .bind(&s.worktree)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if added {
            let change = Change {
                subject: Subject::Issue,
                id: &s.id,
                action: "started_work",
                from: serde_json::Value::Null,
                to: json!({ "branch": s.branch, "worktree": s.worktree }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM issues WHERE id = ?")
            .bind(&s.id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
        if state.as_deref().and_then(State::parse) == Some(State::Open) {
            let to = State::InProgress.as_str();
            set_state_in(&mut tx, &Actor::Reader, &s.id, to, "", None).await?;
        }
        self.ledger.commit(tx).await?;
        self.issue(&s.id).await
    }
}

/// An issue's state change inside `tx`, recorded by `actor`; the caller commits.
async fn set_state_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    actor: &Actor,
    id: &str,
    to: &str,
    reason: &str,
    evidence: Option<&Evidence>,
) -> Result<(), AppError> {
    let to = State::parse(to).ok_or_else(|| AppError::Invalid(format!("No state {to}.")))?;
    let from: Option<Option<String>> = sqlx::query_scalar("SELECT state FROM issues WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    let Some(from) = from else {
        return Err(AppError::Invalid("No such issue.".into()));
    };
    let Some(from) = from.as_deref().and_then(State::parse) else {
        return Err(AppError::Precondition(
            "Save the issue before changing its state.".into(),
        ));
    };
    anvil_core::local::issue::transition(from, to, reason, evidence)
        .map_err(AppError::Precondition)?;
    // Only an agent is asked: the reader closes as they like, and a merge's bug had it asked by finish_group.
    if to == State::Closed
        && matches!(actor, Actor::Session(_))
        && causes::is_uncaused(tx, id).await?
    {
        return Err(AppError::Precondition(
            "Name what caused this bug first: call bug_cause with its `id` and one of `pr`, `commit`, or `none` with \
             the reason (\"flaky\" for a flaky test); with `fix`, the commit that fixed it, it lists the candidates. \
             Then close it. A session without that tool leaves the bug open and says in an issue_comment what fixed it."
                .into(),
        ));
    }
    let now = now_ms();
    sqlx::query("UPDATE issues SET state = ?, updated_ms = ? WHERE id = ?")
        .bind(to.as_str())
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    if let (State::Closed, Some(e)) = (to, evidence) {
        let (reference, text) = match e {
            Evidence::Note(t) => ("", t.trim()),
            Evidence::Pr(u) | Evidence::Verify(u) | Evidence::Commit(u) => (u.trim(), ""),
        };
        sqlx::query(
            "INSERT INTO issue_evidence (issue_id, kind, ref, text, at_ms) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(e.kind())
        .bind(reference)
        .bind(text)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    let mut after = json!({ "state": to.as_str() });
    if !reason.trim().is_empty() {
        after["reason"] = json!(reason.trim());
    }
    if let (State::Closed, Some(e)) = (to, evidence) {
        after["evidence"] = json!({ "kind": e.kind(), "text": e.text().trim() });
    }
    let change = Change {
        subject: Subject::Issue,
        id,
        action: "state",
        from: json!({ "state": from.as_str() }),
        to: after,
    };
    ledger::record(tx, actor, change).await?;
    milestones::reopen_of(tx, actor, id).await
}

impl Db {
    async fn comment(&self, actor: &Actor, id: &str, body: &str) -> Result<(), AppError> {
        let body = body.trim();
        if body.is_empty() {
            return Err(AppError::Invalid("Write the comment first.".into()));
        }
        let mut tx = crate::begin(&self.pool).await?;
        let found: Option<String> = sqlx::query_scalar("SELECT id FROM issues WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        if found.is_none() {
            return Err(AppError::Invalid("No such issue.".into()));
        }
        let change = Change {
            subject: Subject::Issue,
            id,
            action: "comment",
            from: serde_json::Value::Null,
            to: json!({ "body": body }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    async fn set_type(&self, id: &str, to: &str) -> Result<Issue, AppError> {
        let to = Type::parse(to).ok_or_else(|| AppError::Invalid(format!("No type {to}.")))?;
        let mut tx = crate::begin(&self.pool).await?;
        let from: Option<String> = sqlx::query_scalar("SELECT type FROM issues WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(from) = from else {
            return Err(AppError::Invalid("No such issue.".into()));
        };
        if from != to.as_str() {
            sqlx::query("UPDATE issues SET type = ?, updated_ms = ? WHERE id = ?")
                .bind(to.as_str())
                .bind(now_ms())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Issue,
                id,
                action: "type",
                from: json!(from),
                to: json!(to.as_str()),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        self.ledger.commit(tx).await?;
        self.issue(id).await
    }

    async fn edit(&self, m: &issue::Edit) -> Result<Issue, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let found: Option<(String, String, Option<String>)> =
            sqlx::query_as("SELECT title, body, state FROM issues WHERE id = ?")
                .bind(&m.id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((title, body, state)) = found else {
            return Err(AppError::Invalid("No such issue.".into()));
        };
        // A proposal (no state yet) is reworded by its session.
        if state.as_deref().and_then(State::parse).is_none() {
            return Err(AppError::Precondition(
                "Save the issue before editing it.".into(),
            ));
        }
        let to_title = m.title.as_deref().map_or(title.as_str(), str::trim);
        let to_body = m.body.as_deref().map_or(body.as_str(), str::trim);
        if to_title.is_empty() {
            return Err(AppError::Invalid("The issue needs a title.".into()));
        }
        let (mut from, mut to) = (json!({}), json!({}));
        for (field, was, now) in [("title", &*title, to_title), ("body", &*body, to_body)] {
            if was != now {
                from[field] = json!(was);
                to[field] = json!(now);
            }
        }
        if from != json!({}) {
            sqlx::query("UPDATE issues SET title = ?, body = ?, updated_ms = ? WHERE id = ?")
                .bind(to_title)
                .bind(to_body)
                .bind(now_ms())
                .bind(&m.id)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Issue,
                id: &m.id,
                action: "edited",
                from,
                to,
            };
            ledger::record(&mut tx, &m.actor, change).await?;
            self.ledger.commit(tx).await?;
        }
        self.issue(&m.id).await
    }

    async fn triage(
        &self,
        actor: &Actor,
        cwd: &str,
        id: &str,
        decision: TicketDecision,
    ) -> Result<Issue, AppError> {
        let found: Option<(String, bool)> =
            sqlx::query_as("SELECT cwd, automated FROM issues WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        let Some((theirs, automated)) = found else {
            return Err(AppError::Invalid("No such issue.".into()));
        };
        if !automated {
            return Err(AppError::Invalid(
                "Only an automated ticket (one Anvil made) is decided this way.".into(),
            ));
        }
        let theirs = crate::local::main_checkout(&theirs).await.unwrap_or(theirs);
        if !crate::local::terminals::same_folder(&theirs, cwd) {
            return Err(AppError::Invalid(
                "That ticket is another repository's: decide only this repository's.".into(),
            ));
        }
        let mut tx = crate::begin(&self.pool).await?;
        let from = last_triage(&mut tx, id).await?;
        let change = Change {
            subject: Subject::Issue,
            id,
            action: "triage",
            from: from.map_or(Value::Null, |d| json!({ "decision": d.as_str() })),
            to: json!({ "decision": decision.as_str() }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        self.issue(id).await
    }

    async fn set_ready(&self, id: &str, to: bool) -> Result<Issue, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let from: Option<bool> = sqlx::query_scalar("SELECT ready FROM issues WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(from) = from else {
            return Err(AppError::Invalid("No such issue.".into()));
        };
        if to {
            groom(&mut tx, id, Grooming::Marked).await?;
        } else if from {
            sqlx::query("UPDATE issues SET ready = 0, groomed = '', updated_ms = ? WHERE id = ?")
                .bind(now_ms())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Issue,
                id,
                action: "ready",
                from: json!(true),
                to: json!({ "ready": false }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        self.ledger.commit(tx).await?;
        // After the commit: an add from now on is refused as not ready, so none slips in behind the removal.
        if !to {
            self.goals.unready(id).await?;
        }
        self.issue(id).await
    }

    async fn set_archived(&self, id: &str, archived: bool) -> Result<Issue, AppError> {
        let action = if archived { "archived" } else { "unarchived" };
        let mut tx = crate::begin(&self.pool).await?;
        let done = sqlx::query(
            "UPDATE issues SET archived_ms = ?, updated_ms = ? WHERE id = ? AND (archived_ms IS NULL) = ?",
        )
        .bind(archived.then(now_ms))
        .bind(now_ms())
        .bind(id)
        .bind(archived)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() > 0 {
            let change = Change {
                subject: Subject::Issue,
                id,
                action,
                from: serde_json::Value::Null,
                to: json!({ "why": format!("{action} by the reader") }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
            milestones::reopen_of(&mut tx, &Actor::Reader, id).await?;
        }
        self.ledger.commit(tx).await?;
        self.issue(id).await
    }
}

/// The record as one markdown document: the issue, its type, state and progress, its evidence, each proposal with
/// the reader's decision and feedback, the conversation, and its history.
pub fn export(
    issue: &Issue,
    stages: &[IssueStage],
    evidence: &[IssueEvidence],
    events: &[IssueEvent],
) -> String {
    let mut out = format!("# {}\n\n{}\n\n---\n\n", issue.title, issue.body.trim());
    out += &format!("Type: {}\n", issue.r#type);
    if let Some(state) = State::parse(&issue.state) {
        out += &format!("State: {}\n", state.words());
    }
    out += &format!("Progress: {}\n", issue.progress);
    if !issue.milestone.is_empty() {
        out += &format!("Milestone: {}\n", issue.milestone);
    }
    if !issue.forgejo_url.is_empty() {
        out += &format!("Filed: {}\n", issue.forgejo_url);
    }
    for e in evidence {
        let what = if e.reference.is_empty() {
            &e.text
        } else {
            &e.reference
        };
        out += &format!("Closed with ({}): {what}\n", e.kind);
    }
    let proposals: Vec<_> = stages.iter().filter(|s| s.stage == "proposal").collect();
    if !proposals.is_empty() {
        out += "\n## Proposals\n";
        for s in proposals {
            let j: serde_json::Value = serde_json::from_str(&s.json).unwrap_or_default();
            let decision = j["decision"]
                .as_str()
                .unwrap_or("not decided")
                .replace('_', " ");
            out += &format!(
                "\n### Proposal {}: {decision}\n\n{}\n",
                s.n,
                s.markdown.trim()
            );
            if let Some(f) = j["feedback"].as_str().filter(|f| !f.trim().is_empty()) {
                out += &format!("\n#### Feedback\n\n{}\n", f.trim());
            }
        }
    }
    if let Some(s) = stages.iter().find(|s| s.stage == "interview") {
        out += &format!("\n## Conversation\n\n{}", s.markdown.trim_end());
        out += "\n";
    }
    if !events.is_empty() {
        out += "\n## History\n\n";
        for e in events {
            // The old wording is nowhere else.
            let was = match e.action.as_str() {
                "edited" => format!("{} → ", e.from_json),
                _ => String::new(),
            };
            out += &format!(
                "- {} · {} · {}: {was}{}\n",
                iso(e.at_ms),
                who(e),
                e.action,
                e.to_json
            );
        }
    }
    out
}

fn who(e: &IssueEvent) -> String {
    match e.actor.as_str() {
        "reader" => "the reader".to_owned(),
        "session" => format!("session {}", e.actor_ref),
        _ => e.actor_ref.clone(),
    }
}

/// The issue's comments, oldest first (as `events` are), each with its date and author: a setup prompt's "## Comments"
/// section, empty when there are none.
pub fn comments(events: &[IssueEvent]) -> String {
    let list: String = events
        .iter()
        .filter(|e| e.action == "comment")
        .map(|e| {
            let body = serde_json::from_str::<serde_json::Value>(&e.to_json)
                .ok()
                .and_then(|j| j["body"].as_str().map(str::to_owned))
                .unwrap_or_default();
            format!("### {}, {}\n\n{}\n\n", iso(e.at_ms), who(e), body.trim())
        })
        .collect();
    if list.is_empty() {
        String::new()
    } else {
        format!("\n\n## Comments, oldest first\n\n{}", list.trim_end())
    }
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M").to_string())
}

/// An issue's time in each state, from the `state` its history's changes set (created and saved set `open`).
pub(crate) fn issue_stats(events: &[IssueEvent], now_ms: i64) -> crate::proto::anvil::v1::Stats {
    let changes: Vec<(i64, State)> = events
        .iter()
        .filter_map(|e| Some((e.at_ms, state_of(&e.to_json)?)))
        .collect();
    stats_of(&changes, now_ms)
}

/// The `state` a ledger change's `to_json` sets, if any.
fn state_of(to_json: &str) -> Option<State> {
    let to: Value = serde_json::from_str(to_json).ok()?;
    State::parse(to.get("state")?.as_str()?)
}

/// An issue's stats from its `(at_ms, state)` changes, oldest first.
fn stats_of(changes: &[(i64, State)], now_ms: i64) -> crate::proto::anvil::v1::Stats {
    stats_proto(anvil_core::stats::stats(changes, now_ms))
}

/// Stats as `timings` answers them: each stretch, each state's total, lead and cycle time (0 while open).
pub(crate) fn stats_json(s: &crate::proto::anvil::v1::Stats) -> serde_json::Value {
    serde_json::json!({
        "timeline": s.timeline.iter().map(|t| serde_json::json!({ "state": t.state, "started_ms": t.started_ms, "ended_ms": t.ended_ms })).collect::<Vec<_>>(),
        "totals": s.totals.iter().map(|t| serde_json::json!({ "state": t.state, "ms": t.ms })).collect::<Vec<_>>(),
        "lead_ms": s.lead_ms,
        "cycle_ms": s.cycle_ms,
    })
}

/// The proto form of [`anvil_core::stats::Stats`]: each state by its name; a missing time is 0.
pub(crate) fn stats_proto<S: anvil_core::stats::Phase>(
    s: anvil_core::stats::Stats<S>,
) -> crate::proto::anvil::v1::Stats {
    use crate::proto::anvil::v1::{StatsStretch, StatsTotal};
    crate::proto::anvil::v1::Stats {
        timeline: s
            .timeline
            .into_iter()
            .map(|t| StatsStretch {
                state: t.state.name(),
                started_ms: t.started_ms,
                ended_ms: t.ended_ms.unwrap_or(0),
                ..Default::default()
            })
            .collect(),
        totals: s
            .totals
            .into_iter()
            .map(|(state, ms)| StatsTotal {
                state: state.name(),
                ms,
                ..Default::default()
            })
            .collect(),
        lead_ms: s.lead_ms.unwrap_or(0),
        cycle_ms: s.cycle_ms.unwrap_or(0),
        ..Default::default()
    }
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

    #[tokio::test]
    async fn cancel_archives_the_unsaved_issues_while_the_board_is_down() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        sqlx::query(
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
             VALUES ('i', '/w', 's', 'claude', 'T', 'B', 'approved', 0, 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let server = IssuesServer {
            db: Db {
                pool: pool.clone(),
                ledger: Ledger::default(),
                forges: Handle::new(),
                goals: Goals::new(Board::default(), Ledger::default()),
            },
            board: stopped_board().await,
        };
        let done =
            tokio::time::timeout(std::time::Duration::from_secs(5), server.discard("s")).await;
        assert!(matches!(done, Ok(Ok(()))), "{done:?}");
        // Kept, archived, with its event: nothing is deleted.
        let archived: Option<i64> =
            sqlx::query_scalar("SELECT archived_ms FROM issues WHERE id = 'i'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(archived.is_some());
        let actions: Vec<String> =
            sqlx::query_scalar("SELECT action FROM events WHERE subject_id = 'i'")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(actions, ["archived"]);
        let listed = server.db.list(false).await.unwrap();
        assert!(listed.is_empty(), "an archived issue is listed: {listed:?}");
    }

    #[test]
    fn an_origin_on_the_configured_forgejo() {
        let base = "https://git.example.net";
        for origin in [
            "https://git.example.net/rh/anvil.git",
            "https://git.example.net/rh/anvil",
            "ssh://git@git.example.net:2222/rh/anvil.git",
            "git@git.example.net:rh/anvil.git",
            "GIT.example.net:rh/anvil",
        ] {
            assert_eq!(
                forgejo_repo(origin, base).as_deref(),
                Some("rh/anvil"),
                "{origin}"
            );
        }
        assert_eq!(
            forgejo_repo("https://git.example.net/rh/tool.git.git", base).as_deref(),
            Some("rh/tool.git")
        );
        for origin in [
            "https://github.com/rh/anvil.git",
            "git@github.com:rh/anvil.git",
            "/srv/anvil.git",
            "https://git.example.net/rh",
        ] {
            assert_eq!(forgejo_repo(origin, base), None, "{origin}");
        }
    }
}

#[cfg(test)]
mod pr_of_url_tests {
    use super::pr_of_url;

    #[test]
    fn reads_a_pr_page_on_the_configured_forgejo_only() {
        let base = "https://git.example/";
        let pr = |u: &str| pr_of_url(base, u);
        assert_eq!(
            pr("https://git.example/rh/anvil/pulls/12"),
            Some(("rh/anvil".into(), 12))
        );
        assert_eq!(
            pr("https://git.example/rh/anvil/pulls/12/files"),
            Some(("rh/anvil".into(), 12))
        );
        assert_eq!(pr("https://other.example/rh/anvil/pulls/12"), None);
        assert_eq!(pr("https://git.example/rh/anvil/issues/12"), None);
        assert_eq!(pr("https://git.examplex/rh/anvil/pulls/12"), None);
        assert_eq!(pr("https://git.example/rh/anvil/pulls/0"), None);
        assert_eq!(pr("https://git.example/rh/anvil/pulls/x"), None);
    }
}

/// The reader grooms issue `id` (marks it ready for work) `how`, in `tx`: a no-op on an issue ready already. Only the
/// reader grooms, so the `ready` event is always the reader's.
async fn groom(
    tx: &mut sqlx::Transaction<'static, sqlx::Sqlite>,
    id: &str,
    how: Grooming,
) -> Result<(), AppError> {
    let done = sqlx::query(
        "UPDATE issues SET ready = 1, groomed = ?, updated_ms = ? WHERE id = ? AND ready = 0",
    )
    .bind(how.as_str())
    .bind(now_ms())
    .bind(id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if done > 0 {
        let change = Change {
            subject: Subject::Issue,
            id,
            action: "ready",
            from: json!(false),
            to: json!({ "ready": true, "how": how.as_str() }),
        };
        ledger::record(tx, &Actor::Reader, change).await?;
    }
    Ok(())
}

/// The wire's grooming for the database's; `None` (not groomed) is UNSPECIFIED.
fn grooming_wire(g: Option<Grooming>) -> IssueGrooming {
    match g {
        None => IssueGrooming::ISSUE_GROOMING_UNSPECIFIED,
        Some(Grooming::Created) => IssueGrooming::ISSUE_GROOMING_CREATED,
        Some(Grooming::Approved) => IssueGrooming::ISSUE_GROOMING_APPROVED,
        Some(Grooming::LanePriority) => IssueGrooming::ISSUE_GROOMING_LANE_PRIORITY,
        Some(Grooming::Marked) => IssueGrooming::ISSUE_GROOMING_MARKED,
    }
}

/// The point of contact's last decision on ticket `id`, from its `triage` events; `None` before any.
async fn last_triage(
    conn: &mut sqlx::SqliteConnection,
    id: &str,
) -> Result<Option<TicketDecision>, AppError> {
    let last: Option<String> = sqlx::query_scalar(
        "SELECT json_extract(to_json, '$.decision') FROM events WHERE subject = 'issue' AND subject_id = ? \
         AND action = 'triage' ORDER BY id DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(last.as_deref().and_then(TicketDecision::parse))
}

/// The wire's decision; `None` (not decided) is UNSPECIFIED.
fn decision_wire(d: Option<TicketDecision>) -> WireDecision {
    match d {
        None => WireDecision::TICKET_DECISION_UNSPECIFIED,
        Some(TicketDecision::Block) => WireDecision::TICKET_DECISION_BLOCK,
        Some(TicketDecision::Defer) => WireDecision::TICKET_DECISION_DEFER,
        Some(TicketDecision::Fix) => WireDecision::TICKET_DECISION_FIX,
    }
}
