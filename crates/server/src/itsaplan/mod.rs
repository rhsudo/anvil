//! itsaplan: the reader's project tracker and docs, read through its REST API (`host`). Owns the API key: stored only
//! after itsaplan accepts it, never handed out (`docs/decisions.md`, itsaplan). A repository on Local can be linked to
//! one itsaplan project (`itsaplan_links`).

pub mod host;
pub mod mirror;

use std::collections::HashMap;
use std::time::Duration;

use anvil_core::host_access::HostFailure;
use futures::Stream;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::actors::{AppError, get};
use crate::forgejo::host::{Secret, base_url};
use crate::proto::anvil::v1::{
    GetItsaplanIssueResponse, GetProjectResponse, ItsaplanAssigned, ItsaplanChecklist,
    ItsaplanChecklistItem, ItsaplanColumn, ItsaplanCycle, ItsaplanDocumentSummary,
    ItsaplanFeedEntry, ItsaplanInitiative, ItsaplanIssueSummary, ItsaplanLink, ItsaplanProject,
    ItsaplanStatus,
};
use host::{Client, Failure};

const URL: &str = "itsaplan_url";
const KEY: &str = "itsaplan_key";

/// How often a watch asks itsaplan whether its scopes changed.
const WATCH_EVERY: Duration = Duration::from_secs(3);
/// itsaplan answers at most this many scopes per call.
pub const MAX_SCOPES: usize = 20;

impl From<Failure> for AppError {
    fn from(f: Failure) -> Self {
        match f.kind {
            // itsaplan refused what was asked (a column of another project, a title too long): the request's fault.
            HostFailure::Other(400 | 422) => AppError::Invalid(f.message),
            kind => AppError::Host(f.message, kind),
        }
    }
}

#[derive(Clone)]
pub struct Itsaplan {
    pool: SqlitePool,
}

fn markdown(md: &str) -> String {
    anvil_core::markdown::render(md, &Default::default(), 2)
}

fn project(p: host::Project) -> ItsaplanProject {
    ItsaplanProject {
        id: p.id,
        key: p.key,
        name: p.name,
        r#ref: p.r#ref,
        ..Default::default()
    }
}

fn column_of(c: host::Column) -> ItsaplanColumn {
    ItsaplanColumn {
        id: c.id,
        name: c.name,
        state_type: c.state_type,
        ..Default::default()
    }
}

impl Itsaplan {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    async fn stored(&self) -> Result<Option<(String, Secret)>, AppError> {
        let url = get(&self.pool, URL).await?.unwrap_or_default();
        Ok(get(&self.pool, KEY)
            .await?
            .map(|k| (url, Secret(k)))
            .filter(|(u, _)| !u.is_empty()))
    }

    /// A client for the stored URL and key; refused when signed out.
    async fn client(&self) -> Result<Client, AppError> {
        let (url, key) = self.stored().await?.ok_or_else(|| {
            AppError::Precondition("Sign in to itsaplan in Settings first.".into())
        })?;
        Ok(Client::new(&url, key))
    }

    /// Refused when signed out: what a call that needs itsaplan answers before it starts.
    pub async fn ready(&self) -> Result<(), AppError> {
        self.client().await.map(drop)
    }

    /// Signed in or not, and as whom (itsaplan asked again). Signed out, the URL kept from before, to sign in again.
    pub async fn status(&self) -> Result<ItsaplanStatus, AppError> {
        let Some((url, key)) = self.stored().await? else {
            return Ok(ItsaplanStatus {
                url: get(&self.pool, URL).await?.unwrap_or_default(),
                ..Default::default()
            });
        };
        let (user_name, problem) = match Client::new(&url, key).me().await {
            Ok(u) => (u.name, String::new()),
            Err(f) => (String::new(), f.message),
        };
        Ok(ItsaplanStatus {
            signed_in: true,
            url,
            user_name,
            problem,
            ..Default::default()
        })
    }

    /// Stores the URL and key only once itsaplan accepts the key.
    pub async fn sign_in(&self, url: &str, key: Secret) -> Result<ItsaplanStatus, AppError> {
        let url = base_url(url).map_err(|_| {
            AppError::Invalid(
                "The itsaplan URL must start with http:// or https:// and name a host.".into(),
            )
        })?;
        let key = Secret(key.0.trim().to_owned());
        if key.0.is_empty() {
            return Err(AppError::Invalid("Enter an itsaplan API key.".into()));
        }
        // The web address (https://plan.example) is not the API: itsaplan serves that under `/api`.
        let (url, user) = match Client::new(&url, key.clone()).me().await {
            Err(f) if f.kind == HostFailure::Other(0) => {
                let api = format!("{url}/api");
                match Client::new(&api, key.clone()).me().await {
                    Ok(user) => (api, user),
                    // Not the API at `/api` either: the URL they gave was wrong. Anything else is itsaplan's answer.
                    Err(g) if matches!(g.kind, HostFailure::Other(0) | HostFailure::NotFound) => {
                        return Err(f.into());
                    }
                    Err(g) => return Err(g.into()),
                }
            }
            r => (url, r?),
        };
        let mut tx = crate::begin(&self.pool).await?;
        for (k, v) in [(URL, url.as_str()), (KEY, key.0.as_str())] {
            sqlx::query(
                "INSERT INTO settings (key, value) VALUES (?, ?) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(k)
            .bind(v)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(ItsaplanStatus {
            signed_in: true,
            url,
            user_name: user.name,
            ..Default::default()
        })
    }

    /// Forgets the key; the URL stays, to sign in again.
    pub async fn sign_out(&self) -> Result<ItsaplanStatus, AppError> {
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(KEY)
            .execute(&self.pool)
            .await?;
        Ok(ItsaplanStatus::default())
    }

    pub async fn projects(&self) -> Result<Vec<ItsaplanProject>, AppError> {
        Ok(self
            .client()
            .await?
            .projects()
            .await?
            .into_iter()
            .map(project)
            .collect())
    }

    pub async fn project(&self, r#ref: &str) -> Result<GetProjectResponse, AppError> {
        let c = self.client().await?;
        let (detail, issues, initiatives, cycles, docs) = tokio::try_join!(
            c.project(r#ref),
            c.issues(r#ref),
            c.initiatives(r#ref),
            c.cycles(r#ref),
            c.documents(r#ref),
        )?;
        Ok(GetProjectResponse {
            project: project(detail.project).into(),
            columns: detail.columns.into_iter().map(column_of).collect(),
            issues: issues
                .into_iter()
                .map(|i| ItsaplanIssueSummary {
                    id: i.id,
                    identifier: i.identifier,
                    title: i.title,
                    column_id: i.column_id,
                    assignee: i.assignee.map(|a| a.name).unwrap_or_default(),
                    ..Default::default()
                })
                .collect(),
            initiatives: initiatives
                .into_iter()
                .map(|i| ItsaplanInitiative {
                    id: i.id,
                    name: i.title,
                    status: i.status,
                    ..Default::default()
                })
                .collect(),
            cycles: cycles
                .into_iter()
                .map(|c| ItsaplanCycle {
                    id: c.id,
                    name: c.name,
                    status: c.status,
                    ..Default::default()
                })
                .collect(),
            documents: docs
                .into_iter()
                .map(|d| ItsaplanDocumentSummary {
                    id: d.id,
                    title: d.title,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }

    pub async fn issue(&self, id: i64) -> Result<GetItsaplanIssueResponse, AppError> {
        let c = self.client().await?;
        let (issue, feed, projects) = tokio::try_join!(c.issue(id), c.feed(id), c.projects())?;
        let p = projects
            .into_iter()
            .find(|p| p.id == issue.project_id)
            .ok_or_else(|| {
                AppError::Precondition(
                    "itsaplan did not list this issue's project for this key.".into(),
                )
            })?;
        let (detail, docs) =
            tokio::try_join!(c.project(&p.r#ref), c.issue_documents(&p.r#ref, id))?;
        let names: HashMap<String, String> = detail
            .assignees
            .into_iter()
            .map(|a| (a.user_id, a.name))
            .collect();
        let name = |id: &Option<String>| {
            id.as_ref()
                .and_then(|i| names.get(i).cloned())
                .unwrap_or_default()
        };
        let column = detail
            .columns
            .iter()
            .find(|c| c.id == issue.column_id)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let columns = detail.columns.into_iter().map(column_of).collect();
        Ok(GetItsaplanIssueResponse {
            project: project(p).into(),
            columns,
            issue: ItsaplanIssueSummary {
                id: issue.id,
                identifier: issue.identifier,
                title: issue.title,
                column_id: issue.column_id,
                assignee: name(&issue.assignee_user_id),
                ..Default::default()
            }
            .into(),
            description_html: markdown(&issue.description),
            column,
            subtasks: issue
                .subtasks
                .into_iter()
                .map(|s| ItsaplanIssueSummary {
                    id: s.id,
                    identifier: s.identifier,
                    title: s.title,
                    column_id: s.column_id,
                    assignee: name(&s.assignee_user_id),
                    ..Default::default()
                })
                .collect(),
            checklists: issue
                .checklists
                .into_iter()
                .map(|l| ItsaplanChecklist {
                    title: l.title,
                    items: l
                        .items
                        .into_iter()
                        .map(|i| ItsaplanChecklistItem {
                            content: i.content,
                            done: i.done,
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                })
                .collect(),
            documents: docs
                .into_iter()
                .map(|d| ItsaplanDocumentSummary {
                    id: d.document_id,
                    title: d.title,
                    ..Default::default()
                })
                .collect(),
            feed: feed
                .into_iter()
                .map(|f| {
                    let comment = f.kind == "comment";
                    ItsaplanFeedEntry {
                        kind: if comment { "comment" } else { "change" }.into(),
                        author: f.actor_name.unwrap_or_default(),
                        html: if comment {
                            markdown(f.body.as_deref().unwrap_or_default())
                        } else {
                            String::new()
                        },
                        text: if comment {
                            String::new()
                        } else {
                            f.action.unwrap_or_default()
                        },
                        at_ms: anvil_core::workbench::iso_ms(&f.created_at).unwrap_or_default(),
                        ..Default::default()
                    }
                })
                .collect(),
            ..Default::default()
        })
    }

    /// A new issue in the project's first backlog column (else its first unstarted one, else its first): its id and key.
    /// `kind` names an issue type (Bug, Task…); one the project lacks leaves the issue without a type. `lane` is set
    /// in the same call (see `lane`).
    pub async fn create(
        &self,
        r#ref: &str,
        title: &str,
        body: &str,
        kind: &str,
        lane: &host::Lane,
    ) -> Result<(i64, String), AppError> {
        let c = self.client().await?;
        let project = c.project(r#ref).await?;
        let type_id = project
            .issue_types
            .iter()
            .find(|t| !kind.is_empty() && t.name.eq_ignore_ascii_case(kind))
            .map(|t| t.id);
        let columns = project.columns;
        let column = ["backlog", "unstarted"]
            .iter()
            .find_map(|t| columns.iter().find(|c| c.state_type == *t))
            .or(columns.first())
            .ok_or_else(|| {
                AppError::Precondition(format!("itsaplan project {ref} has no columns."))
            })?;
        let made = c
            .create_issue(r#ref, title, body, column.id, type_id, lane)
            .await?;
        Ok((made.id, made.identifier))
    }

    /// An itsaplan issue as Anvil works on it: in the repository linked to its project (the first, by path).
    pub async fn tracked(&self, id: i64) -> Result<crate::local::issues::Tracked, AppError> {
        let issue = self.client().await?.issue(id).await?;
        let cwd: Option<String> = sqlx::query_scalar(
            "SELECT path FROM itsaplan_links WHERE project_id = ? ORDER BY path LIMIT 1",
        )
        .bind(issue.project_id)
        .fetch_optional(&self.pool)
        .await?;
        let cwd = cwd.ok_or_else(|| {
            AppError::Precondition(format!(
                "No repository on Local is linked to {}'s project: link one with Link itsaplan first.",
                issue.identifier
            ))
        })?;
        Ok(crate::local::issues::Tracked {
            cwd,
            itsaplan_id: issue.id,
            key: issue.identifier,
            title: issue.title,
            body: issue.description,
        })
    }

    /// What an agent asks to write, checked against itsaplan first (the issue, project and column exist), so the
    /// reader decides on exactly what will be written.
    pub async fn ask(&self, a: Ask) -> Result<Write, AppError> {
        let c = self.client().await?;
        let need = |v: &str, what: &str| {
            if v.trim().is_empty() {
                Err(AppError::Invalid(format!("{} needs {what}.", a.action)))
            } else {
                Ok(v.trim().to_owned())
            }
        };
        match a.action.as_str() {
            "create" => {
                // A ref names one project; a bare key only while one team has it.
                let named = need(&a.project, "project")?;
                let projects = c.projects().await?;
                let exact = projects.iter().find(|p| p.r#ref == named);
                let keyed: Vec<&host::Project> = projects
                    .iter()
                    .filter(|p| p.key.eq_ignore_ascii_case(&named))
                    .collect();
                let project = match (exact, keyed.as_slice()) {
                    (Some(p), _) | (None, &[p]) => p.r#ref.clone(),
                    (None, []) => {
                        return Err(AppError::Invalid(format!("No itsaplan project {named}.")));
                    }
                    (None, several) => {
                        let refs: Vec<&str> = several.iter().map(|p| p.r#ref.as_str()).collect();
                        return Err(AppError::Invalid(format!(
                            "Several projects have the key {named}: name one by its ref ({}).",
                            refs.join(", ")
                        )));
                    }
                };
                Ok(Write::Create {
                    project,
                    title: need(&a.title, "title")?,
                    body: a.body.trim().to_owned(),
                })
            }
            "comment" => {
                let issue = c.issue_by_key(&need(&a.issue, "issue")?).await?;
                Ok(Write::Comment {
                    issue: issue.id,
                    key: issue.identifier,
                    body: need(&a.body, "body")?,
                })
            }
            "move" => {
                let issue = c.issue_by_key(&need(&a.issue, "issue")?).await?;
                let want = need(&a.column, "column")?;
                let p = c
                    .projects()
                    .await?
                    .into_iter()
                    .find(|p| p.id == issue.project_id);
                let columns = match p {
                    Some(p) => c.project(&p.r#ref).await?.columns,
                    None => vec![],
                };
                let column = columns
                    .into_iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&want))
                    .ok_or_else(|| {
                        AppError::Invalid(format!("{} has no column {want:?}.", issue.identifier))
                    })?;
                Ok(Write::Move {
                    issue: issue.id,
                    key: issue.identifier,
                    column_id: column.id,
                    column: column.name,
                })
            }
            "bulk" => {
                let initiative = a.initiative.trim().to_owned();
                let priority = a.priority.trim().to_lowercase();
                if initiative.is_empty() && priority.is_empty() {
                    return Err(AppError::Invalid(
                        "bulk needs an initiative or a priority to set.".into(),
                    ));
                }
                if !priority.is_empty() && !PRIORITIES.contains(&priority.as_str()) {
                    return Err(AppError::Invalid(format!(
                        "No priority {priority:?}: urgent, high, medium or low."
                    )));
                }
                let keys: Vec<String> = a
                    .issues
                    .iter()
                    .map(|k| k.trim().to_uppercase())
                    .filter(|k| !k.is_empty())
                    .collect();
                let Some(first) = keys.first() else {
                    return Err(AppError::Invalid(
                        "bulk needs issues: their keys, like ANV-12.".into(),
                    ));
                };
                let prefix = first
                    .rsplit_once('-')
                    .map(|(p, _)| p)
                    .unwrap_or_default()
                    .to_owned();
                if let Some(other) = keys
                    .iter()
                    .find(|k| k.rsplit_once('-').map(|(p, _)| p) != Some(prefix.as_str()))
                {
                    return Err(AppError::Invalid(format!(
                        "bulk works on one project at a time: {other} isn't in {prefix}."
                    )));
                }
                let projects = c.projects().await?;
                let project = match projects
                    .iter()
                    .filter(|p| p.key.eq_ignore_ascii_case(&prefix))
                    .collect::<Vec<_>>()
                    .as_slice()
                {
                    [p] => p.r#ref.clone(),
                    [] => return Err(AppError::Invalid(format!("No itsaplan project {prefix}."))),
                    _ => {
                        return Err(AppError::Invalid(format!(
                            "Several projects have the key {prefix}; bulk can't tell them apart."
                        )));
                    }
                };
                let known = c.issues(&project).await?;
                let mut issues: Vec<(i64, String, String)> = Vec::new();
                for k in &keys {
                    match known.iter().find(|i| i.identifier.eq_ignore_ascii_case(k)) {
                        Some(i) if !issues.iter().any(|(id, ..)| *id == i.id) => {
                            issues.push((i.id, i.identifier.clone(), i.title.clone()));
                        }
                        Some(_) => {}
                        None => {
                            return Err(AppError::Invalid(format!("No issue {k} in {project}.")));
                        }
                    }
                }
                let initiative = if initiative.is_empty() {
                    None
                } else {
                    let found = c
                        .initiatives(&project)
                        .await?
                        .into_iter()
                        .find(|i| i.title.eq_ignore_ascii_case(&initiative));
                    Some(match found {
                        Some(i) => (Some(i.id), i.title),
                        None => (None, initiative),
                    })
                };
                Ok(Write::Bulk {
                    project,
                    issues,
                    initiative,
                    priority,
                })
            }
            other => Err(AppError::Invalid(format!(
                "No action {other:?}: create, comment, move or bulk."
            ))),
        }
    }

    /// Makes an approved write: the issues it touched (id and key) and what to tell the agent.
    pub async fn apply(&self, w: &Write) -> Result<(Vec<(i64, String)>, String), AppError> {
        Ok(match w {
            Write::Create {
                project,
                title,
                body,
            } => {
                let (id, key) = self
                    .create(project, title, body, "", &host::Lane::default())
                    .await?;
                let made = format!("Created {key} in {project}.");
                (vec![(id, key)], made)
            }
            Write::Comment { issue, key, body } => {
                self.comment(*issue, body).await?;
                (vec![(*issue, key.clone())], format!("Commented on {key}."))
            }
            Write::Move {
                issue,
                key,
                column_id,
                column,
            } => {
                self.move_issue(*issue, *column_id).await?;
                mirror::forget_seen(&self.pool, *issue).await?;
                (
                    vec![(*issue, key.clone())],
                    format!("Moved {key} to {column}."),
                )
            }
            Write::Bulk {
                project,
                issues,
                initiative,
                priority,
            } => {
                let c = self.client().await?;
                let mut patch = serde_json::Map::new();
                let mut said = Vec::new();
                if let Some((id, title)) = initiative {
                    // Made at approval, not when asked: a denied request leaves no initiative behind.
                    let id = match id {
                        Some(id) => *id,
                        None => c.create_initiative(project, title).await?,
                    };
                    patch.insert("initiativeId".into(), id.into());
                    said.push(format!("initiative {title}"));
                }
                if !priority.is_empty() {
                    patch.insert("priority".into(), priority.as_str().into());
                    said.push(format!("priority {priority}"));
                }
                let keys: Vec<String> = issues.iter().map(|(_, k, _)| k.clone()).collect();
                let updated = c.bulk_update(project, &keys, patch.into()).await?;
                let touched = issues.iter().map(|(id, k, _)| (*id, k.clone())).collect();
                (
                    touched,
                    format!(
                        "Set {} on {updated} of {} issues in {project}.",
                        said.join(" and "),
                        keys.len()
                    ),
                )
            }
        })
    }

    /// The signed-in user's issues in each linked project (signed out: none), with their column.
    pub async fn assigned(&self) -> Result<Vec<ItsaplanAssigned>, AppError> {
        let Some((url, key)) = self.stored().await? else {
            return Ok(vec![]);
        };
        let c = Client::new(&url, key);
        let me = c.me().await?;
        let links: Vec<(String, String)> =
            sqlx::query_as("SELECT project_key, MIN(path) FROM itsaplan_links GROUP BY project_key ORDER BY project_key")
                .fetch_all(&self.pool)
                .await?;
        let found = futures::future::try_join_all(
            links
                .iter()
                .map(|(r, _)| async { tokio::try_join!(c.project(r), c.assigned(r, &me.id)) }),
        )
        .await?;
        let mut out = vec![];
        for ((r, path), (detail, hits)) in links.into_iter().zip(found) {
            for i in hits {
                let column = detail.columns.iter().find(|c| c.id == i.column_id);
                out.push(ItsaplanAssigned {
                    project: r.clone(),
                    path: path.clone(),
                    column: column.map(|c| c.name.clone()).unwrap_or_default(),
                    state_type: column.map(|c| c.state_type.clone()).unwrap_or_default(),
                    issue: ItsaplanIssueSummary {
                        id: i.id,
                        identifier: i.identifier,
                        title: i.title,
                        column_id: i.column_id,
                        assignee: me.name.clone(),
                        ..Default::default()
                    }
                    .into(),
                    ..Default::default()
                });
            }
        }
        Ok(out)
    }

    /// A comment on an issue, as the key's owner.
    pub async fn comment(&self, id: i64, body: &str) -> Result<(), AppError> {
        if body.trim().is_empty() {
            return Err(AppError::Invalid("Write a comment first.".into()));
        }
        Ok(self.client().await?.comment(id, body).await?)
    }

    /// A lane for project `ref`: initiative `id` (0: none) with its title, checked to be the project's, and `priority`
    /// (empty: none), checked to be one of itsaplan's.
    pub async fn lane(&self, r#ref: &str, id: i64, priority: &str) -> Result<host::Lane, AppError> {
        let priority = priority.trim().to_lowercase();
        if !priority.is_empty() && !PRIORITIES.contains(&priority.as_str()) {
            return Err(AppError::Invalid(format!(
                "No priority {priority:?}: urgent, high, medium or low."
            )));
        }
        let title = if id == 0 {
            String::new()
        } else {
            // By id, not from the project's list, which itsaplan pages.
            let c = self.client().await?;
            let (found, project) = tokio::join!(c.initiative(id), c.project(r#ref));
            let project = project?.project.id;
            match found {
                Ok(i) if i.project_id == project => i.title,
                Err(f) if f.kind != HostFailure::NotFound => return Err(f.into()),
                _ => return Err(AppError::Invalid(format!("No initiative {id} in {ref}."))),
            }
        };
        Ok(host::Lane {
            id,
            title,
            priority,
        })
    }

    /// The project's initiative (lane) named `name`, case aside: its id. An unknown name lists the project's lanes.
    pub async fn initiative_named(&self, r#ref: &str, name: &str) -> Result<i64, AppError> {
        let all = self.client().await?.initiatives(r#ref).await?;
        let name = name.trim();
        all.iter()
            .find(|i| i.title.trim().eq_ignore_ascii_case(name))
            .map(|i| i.id)
            .ok_or_else(|| {
                let names: Vec<&str> = all.iter().map(|i| i.title.as_str()).collect();
                AppError::Invalid(format!(
                    "No lane {name:?} in {ref}: one of {}.",
                    // A lane's name may hold commas ("Inbox, Phone, Jira").
                    names.join("; ")
                ))
            })
    }

    /// Sets an issue's lane and priority on itsaplan: its marker after the write, so the mirror doesn't read Anvil's
    /// own change back as a teammate's.
    pub async fn set_lane(
        &self,
        issue: i64,
        lane: &host::Lane,
    ) -> Result<Option<String>, AppError> {
        let c = self.client().await?;
        c.set_lane(issue, lane).await?;
        let scope = format!("issue:{issue}");
        Ok(c.revs(std::slice::from_ref(&scope))
            .await
            .ok()
            .and_then(|mut r| r.remove(&scope)))
    }

    /// Moves an issue to another column of its project.
    /// The name of the first completed column of itsaplan issue `id`'s project.
    pub async fn completed_column(&self, id: i64) -> Result<String, AppError> {
        let (issue, done) = mirror::completed_column(&self.client().await?, id).await?;
        done.map(|c| c.name).ok_or_else(|| {
            AppError::Precondition(format!(
                "{}'s project has no completed column.",
                issue.identifier
            ))
        })
    }

    pub async fn move_issue(&self, id: i64, column: i64) -> Result<(), AppError> {
        Ok(self.client().await?.move_issue(id, column).await?)
    }

    /// A doc's title, its markdown as HTML, and its version.
    pub async fn document(&self, r#ref: &str, id: i64) -> Result<(String, String, i64), AppError> {
        let d = self.client().await?.document(r#ref, id).await?;
        Ok((d.title, markdown(&d.content), d.version))
    }

    /// The projects `path` could be linked to; the first, when `true`, is the one whose connected repository is the
    /// repository's origin.
    pub async fn suggest(&self, path: &str) -> Result<(Vec<ItsaplanProject>, bool), AppError> {
        let c = self.client().await?;
        let origin = crate::local::git(path, &["config", "--get", "remote.origin.url"])
            .await
            .unwrap_or_default();
        let origin = String::from_utf8_lossy(&origin).into_owned();
        let mut projects = c.projects().await?;
        let repos =
            futures::future::try_join_all(projects.iter().map(|p| c.repositories(&p.r#ref)))
                .await?;
        let hit = repos.iter().position(|rs| {
            rs.iter().any(|r| {
                crate::local::issues::forgejo_repo(&origin, &r.base_url)
                    .is_some_and(|n| n.eq_ignore_ascii_case(&r.full_name))
            })
        });
        if let Some(i) = hit {
            let p = projects.remove(i);
            projects.insert(0, p);
        }
        Ok((projects.into_iter().map(project).collect(), hit.is_some()))
    }

    pub async fn link(&self, path: &str, r#ref: &str) -> Result<ItsaplanLink, AppError> {
        let p = self
            .client()
            .await?
            .projects()
            .await?
            .into_iter()
            .find(|p| p.r#ref == r#ref)
            .ok_or_else(|| AppError::Invalid(format!("No itsaplan project {ref} for this key.")))?;
        let added: Option<String> =
            sqlx::query_scalar("SELECT path FROM local_repos WHERE path = ?")
                .bind(path)
                .fetch_optional(&self.pool)
                .await?;
        if added.is_none() {
            return Err(AppError::Invalid(format!(
                "{path} is not a repository on Local."
            )));
        }
        sqlx::query(
            "INSERT INTO itsaplan_links (path, project_id, project_key, project_name, linked_ms) \
             VALUES (?, ?, ?, ?, ?) ON CONFLICT(path) DO UPDATE SET project_id = excluded.project_id, \
             project_key = excluded.project_key, project_name = excluded.project_name, linked_ms = excluded.linked_ms",
        )
        .bind(path)
        .bind(p.id)
        .bind(&p.r#ref)
        .bind(&p.name)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(ItsaplanLink {
            path: path.to_owned(),
            project: project(p).into(),
            ..Default::default()
        })
    }

    pub async fn unlink(&self, path: &str) -> Result<(), AppError> {
        sqlx::query("DELETE FROM itsaplan_links WHERE path = ?")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn links(&self) -> Result<Vec<ItsaplanLink>, AppError> {
        let rows: Vec<(String, i64, String, String)> = sqlx::query_as(
            "SELECT path, project_id, project_key, project_name FROM itsaplan_links ORDER BY path",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(path, id, r#ref, name)| ItsaplanLink {
                path,
                project: ItsaplanProject {
                    id,
                    key: r#ref.rsplit('.').next().unwrap_or_default().to_owned(),
                    name,
                    r#ref,
                    ..Default::default()
                }
                .into(),
                ..Default::default()
            })
            .collect())
    }

    /// The scopes whose change marker moved, each time some did. The first poll only records where they stand; a
    /// failed poll is skipped (itsaplan down for a moment is not a change).
    pub fn watch(&self, scopes: Vec<String>) -> impl Stream<Item = Vec<String>> + use<> {
        let this = self.clone();
        futures::stream::unfold(
            (this, scopes, None::<HashMap<String, String>>),
            |(this, scopes, mut last)| async move {
                loop {
                    if last.is_some() {
                        tokio::time::sleep(WATCH_EVERY).await;
                    }
                    let Ok(c) = this.client().await else {
                        return None;
                    };
                    let Ok(now) = c.revs(&scopes).await else {
                        if last.is_none() {
                            tokio::time::sleep(WATCH_EVERY).await;
                        }
                        continue;
                    };
                    let Some(before) = last.replace(now.clone()) else {
                        continue;
                    };
                    let changed: Vec<String> = scopes
                        .iter()
                        .filter(|s| before.get(*s) != now.get(*s))
                        .cloned()
                        .collect();
                    if !changed.is_empty() {
                        return Some((changed, (this, scopes, last)));
                    }
                }
            },
        )
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// The itsaplan project (its ref) `cwd`'s repository is linked to (a worktree counts as its main checkout); empty
/// when none.
pub async fn linked_project(pool: &SqlitePool, cwd: &str) -> String {
    let Ok(main) = crate::local::main_checkout(cwd).await else {
        return String::new();
    };
    sqlx::query_scalar("SELECT project_key FROM itsaplan_links WHERE path = ?")
        .bind(main)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// The itsaplan issue an Anvil issue was filed as or made from: its id and key.
pub async fn reference(pool: &SqlitePool, issue: &str) -> Result<Option<(i64, String)>, AppError> {
    Ok(
        sqlx::query_as("SELECT itsaplan_id, itsaplan_key FROM itsaplan_issues WHERE issue_id = ?")
            .bind(issue)
            .fetch_optional(pool)
            .await?,
    )
}

/// itsaplan's priorities, most pressing first.
pub const PRIORITIES: [&str; 4] = ["urgent", "high", "medium", "low"];

/// An agent's request to write to itsaplan, as `propose_itsaplan` takes it.
#[derive(Default)]
pub struct Ask {
    /// create | comment | move | bulk
    pub action: String,
    /// The issue's key (comment, move).
    pub issue: String,
    /// The project's key or ref (create).
    pub project: String,
    pub title: String,
    pub body: String,
    /// The column's name (move).
    pub column: String,
    /// The issues' keys (bulk).
    pub issues: Vec<String>,
    /// An initiative's name, made if the project lacks it (bulk).
    pub initiative: String,
    /// urgent, high, medium or low (bulk).
    pub priority: String,
}

/// A write the reader approves or denies, checked already; kept as the proposal's JSON.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Write {
    Create {
        project: String,
        title: String,
        body: String,
    },
    Comment {
        issue: i64,
        key: String,
        body: String,
    },
    Move {
        issue: i64,
        key: String,
        column_id: i64,
        column: String,
    },
    /// One change to several issues of a project: each as (id, key, title).
    Bulk {
        project: String,
        issues: Vec<(i64, String, String)>,
        /// The initiative's id when it exists, else None (made on approval), and its name.
        initiative: Option<(Option<i64>, String)>,
        /// Empty: unchanged.
        priority: String,
    },
}

impl Write {
    /// A one-line title and the markdown the reader decides on.
    pub fn shown(&self) -> (String, String) {
        match self {
            Write::Create {
                project,
                title,
                body,
            } => (
                format!("Create an issue in {project}"),
                format!("## {title}\n\n{body}"),
            ),
            Write::Comment { key, body, .. } => (format!("Comment on {key}"), body.clone()),
            Write::Move { key, column, .. } => (
                format!("Move {key} to {column}"),
                format!("Move **{key}** to the **{column}** column."),
            ),
            Write::Bulk {
                project,
                issues,
                initiative,
                priority,
            } => {
                let mut set = Vec::new();
                if let Some((id, name)) = initiative {
                    let new = if id.is_none() { " (new)" } else { "" };
                    set.push(format!("initiative **{name}**{new}"));
                }
                if !priority.is_empty() {
                    set.push(format!("priority **{priority}**"));
                }
                let list: String = issues
                    .iter()
                    .map(|(_, key, title)| format!("- **{key}** {title}\n"))
                    .collect();
                let n = match issues.len() {
                    1 => "1 issue".to_owned(),
                    n => format!("{n} issues"),
                };
                (
                    format!(
                        "Set {} on {n} in {project}",
                        set.join(" and ").replace("**", "")
                    ),
                    format!("Set {} on {n}:\n\n{list}", set.join(" and ")),
                )
            }
        }
    }

    /// The proposal the reader sees, in `session`.
    pub fn proposal(&self, session: &str) -> crate::proto::anvil::v1::Proposal {
        static N: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
        let (title, body) = self.shown();
        crate::proto::anvil::v1::Proposal {
            session_id: session.to_owned(),
            n: N.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            body_html: markdown(&body),
            title,
            body,
            kind: "itsaplan".into(),
            json: serde_json::to_string(self).unwrap_or_default(),
            ..Default::default()
        }
    }
}
