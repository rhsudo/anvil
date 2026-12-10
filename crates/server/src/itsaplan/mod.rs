//! itsaplan: the reader's project tracker and docs, read through its REST API (`host`). Owns the API key: stored only
//! after itsaplan accepts it, never handed out (`docs/decisions.md`, itsaplan). A repository on Local can be linked to
//! one itsaplan project (`itsaplan_links`).

pub mod host;

use std::collections::HashMap;
use std::time::Duration;

use futures::Stream;
use sqlx::SqlitePool;

use crate::actors::{AppError, get};
use crate::forgejo::host::{Secret, base_url};
use crate::proto::anvil::v1::{
    GetItsaplanIssueResponse, GetProjectResponse, ItsaplanChecklist, ItsaplanChecklistItem,
    ItsaplanColumn, ItsaplanCycle, ItsaplanDocumentSummary, ItsaplanFeedEntry, ItsaplanInitiative,
    ItsaplanIssueSummary, ItsaplanLink, ItsaplanProject, ItsaplanStatus,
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
        AppError::Host(f.message, f.kind)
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
        let user = Client::new(&url, key.clone()).me().await?;
        let mut tx = self.pool.begin().await?;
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
            columns: detail
                .columns
                .into_iter()
                .map(|c| ItsaplanColumn {
                    id: c.id,
                    name: c.name,
                    state_type: c.state_type,
                    ..Default::default()
                })
                .collect(),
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
        Ok(GetItsaplanIssueResponse {
            project: project(p).into(),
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
