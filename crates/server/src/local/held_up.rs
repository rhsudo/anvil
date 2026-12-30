//! How merged work held up, for the goal's page and the bug's: the bugs traced to it, its reverts, and what its goal
//! recorded. It asks the goals actor, the issues actor and git in turn, in the request's own task: the issues actor asks
//! the goals actor of itself, so neither may wait on the other for this. A part that can't be read is left out with a
//! line in the log, and the page shows the rest.

use anvil_core::local::cause::pr_page;
use anvil_core::local::issue::Type;

use crate::actors::AppError;
use crate::local::causes::Causes;
use crate::local::goals::Goals;
use crate::local::issues::Issues;
use crate::proto::anvil::v1::{BugCause, CauseKind, GetIssueResponse, HeldUp};

#[derive(Clone)]
pub struct HeldUps {
    pub goals: Goals,
    pub issues: Issues,
    pub causes: Causes,
}

fn logged<T>(what: &str, got: Result<Option<T>, AppError>) -> Option<T> {
    got.unwrap_or_else(|e| {
        eprintln!("anvil: reading {what} failed: {e:?}");
        None
    })
}

impl HeldUps {
    /// Goal `id`'s; `None` until a pull request of it merged.
    pub async fn of_goal(&self, id: &str) -> Option<HeldUp> {
        logged("how a goal held up", self.goal(id).await)
    }

    /// Adds to a bug how its fix held up, and what its cause links to.
    pub async fn fill(&self, got: &mut GetIssueResponse) {
        let held_up = logged("how a bug's fix held up", self.issue(got).await);
        got.held_up = held_up.into();
        let Some((id, cwd)) = got.issue.as_option().map(|i| (&i.id, &i.cwd)) else {
            return;
        };
        if let Some(cause) = got.cause.as_option_mut()
            && let Err(e) = self.target(id, cwd, cause).await
        {
            eprintln!("anvil: finding what a bug's cause links to failed: {e:?}");
        }
    }

    async fn goal(&self, id: &str) -> Result<Option<HeldUp>, AppError> {
        let Some(m) = self.goals.merged(id).await? else {
            return Ok(None);
        };
        let mut held_up = self.of_prs(&m.cwd, m.prs).await?;
        held_up.failed_ci_runs = Some(m.failed_ci);
        held_up.findings_accepted = m.accepted;
        held_up.departures = Some(m.departures);
        Ok(Some(held_up))
    }

    /// The bugs and the reverts. Git may be gone (a folder that moved): the bugs still show.
    async fn of_prs(&self, cwd: &str, prs: Vec<String>) -> Result<HeldUp, AppError> {
        let reverts = self.causes.reverts(cwd, &prs).await.map(Some);
        Ok(HeldUp {
            bugs: self.issues.caused_by(prs).await?,
            reverts: logged("the reverts of merged work", reverts).unwrap_or_default(),
            ..Default::default()
        })
    }

    async fn issue(&self, got: &GetIssueResponse) -> Result<Option<HeldUp>, AppError> {
        let issue = got.issue.as_option();
        let Some(issue) = issue.filter(|i| Type::parse(&i.r#type) == Some(Type::Bug)) else {
            return Ok(None);
        };
        let linked: Vec<String> = got.links.iter().map(|l| l.url.clone()).collect();
        if linked.is_empty() {
            return Ok(None);
        }
        if let Some((goal, _)) = self.goals.of_pr(linked.clone()).await? {
            return self.goal(&goal).await;
        }
        // Without a goal, a linked pull request merged when the bug closed with it as evidence.
        let evidence = got.evidence.iter().filter(|e| e.kind == "pr");
        let closed_by: Vec<&str> = evidence.map(|e| pr_page(&e.reference)).collect();
        let merged: Vec<String> = linked
            .into_iter()
            .filter(|url| closed_by.contains(&pr_page(url)))
            .collect();
        if merged.is_empty() {
            return Ok(None);
        }
        self.of_prs(&issue.cwd, merged).await.map(Some)
    }

    /// What bug `id`'s cause links to: the goal that built the pull request, else the bug it fixed, else its own page;
    /// a commit's page on the forge.
    async fn target(&self, id: &str, cwd: &str, cause: &mut BugCause) -> Result<(), AppError> {
        match cause.kind.as_known() {
            Some(CauseKind::CAUSE_KIND_PR) => {
                let url = cause.pr_url.clone();
                if let Some((goal, title)) = self.goals.of_pr(vec![url.clone()]).await? {
                    (cause.goal_id, cause.title) = (goal, title);
                } else if let Some((bug, title)) = self.issues.bug_of_pr(&url, id).await? {
                    (cause.issue_id, cause.title) = (bug, title);
                }
            }
            Some(CauseKind::CAUSE_KIND_COMMIT) => {
                cause.commit_url = self.causes.commit_page(cwd, &cause.sha).await?;
            }
            _ => {}
        }
        Ok(())
    }
}
