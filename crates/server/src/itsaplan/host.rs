//! The only module that talks to itsaplan's REST API. Shapes follow its `apps/api/src/modules/*/model.ts`; only the
//! fields Anvil uses are read, so a new field there changes nothing here.

use std::collections::HashMap;
use std::time::Duration;

use anvil_core::host_access::HostFailure;
use reqwest::{Method, StatusCode, header};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::forge::Secret;

/// A failed call: what to tell the reader (itsaplan's own words when it gave any), and its kind.
#[derive(Debug)]
pub struct Failure {
    pub message: String,
    pub kind: HostFailure,
    /// Seconds itsaplan asked to wait before trying again (`Retry-After`).
    pub retry_after: Option<u64>,
}

pub type Result<T> = std::result::Result<T, Failure>;

/// The base URL and the reader's API key. The key goes only into the `x-api-key` header.
#[derive(Clone)]
pub struct Client {
    base: String,
    key: Secret,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

impl Client {
    pub fn new(base: &str, key: Secret) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("anvil/", env!("CARGO_PKG_VERSION")))
            // A redirect means a web page (itsaplan's `/me` sends a browser to `/login`), never the API.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            base: base.trim_end_matches('/').to_owned(),
            key,
            http,
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        self.send(Method::GET, path, query, None).await
    }

    /// A call that changes something in itsaplan, with its JSON body.
    async fn write<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<T> {
        self.send(method, path, &[], Some(body)).await
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<T> {
        let network = |_| Failure {
            message: format!(
                "Could not reach itsaplan at {}. Check the URL and your connection, then try again.",
                self.base
            ),
            kind: HostFailure::Network,
            retry_after: None,
        };
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("x-api-key", &self.key.0)
            .query(query);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.map_err(network)?;
        let status = res.status();
        if status.is_success() {
            return res.json().await.map_err(|_| self.not_itsaplan());
        }
        if status.is_redirection() {
            return Err(self.not_itsaplan());
        }
        let retry = res
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let said = res
            .json::<ErrorBody>()
            .await
            .map(|b| b.error)
            .unwrap_or_default();
        Err(failure(status, &said, retry.as_deref()))
    }

    /// The base answered, but not as itsaplan's API: a redirect or a page.
    fn not_itsaplan(&self) -> Failure {
        Failure {
            message: format!(
                "{} did not answer as itsaplan does. Check the URL.",
                self.base
            ),
            kind: HostFailure::Other(0),
            retry_after: None,
        }
    }

    /// Who the key belongs to.
    pub async fn me(&self) -> Result<User> {
        match self.get::<Me>("/me", &[]).await? {
            Me {
                user: Some(user), ..
            } => Ok(user),
            Me { .. } => Err(failure(StatusCode::UNAUTHORIZED, "", None)),
        }
    }

    pub async fn projects(&self) -> Result<Vec<Project>> {
        self.get("/projects", &[]).await
    }

    pub async fn project(&self, r#ref: &str) -> Result<ProjectDetail> {
        self.get(&format!("/projects/{}", seg(r#ref)), &[]).await
    }

    /// A project's issues: 500 at most, as many as itsaplan answers in one call.
    pub async fn issues(&self, r#ref: &str) -> Result<Vec<IssueHit>> {
        self.get(
            &format!("/projects/{}/issues", seg(r#ref)),
            &[("limit", "500".into())],
        )
        .await
    }

    /// A project's issues assigned to one user.
    pub async fn assigned(&self, r#ref: &str, user: &str) -> Result<Vec<IssueHit>> {
        self.get(
            &format!("/projects/{}/issues", seg(r#ref)),
            &[("limit", "500".into()), ("assigneeUserId", user.to_owned())],
        )
        .await
    }

    pub async fn issue(&self, id: i64) -> Result<Issue> {
        self.get(&format!("/issues/{id}"), &[]).await
    }

    /// An issue by its key (`ANV-12`: number 12 of a project keyed ANV). itsaplan's routes take a project's ref; a bare
    /// key works only while one team has it, so each project with that key is asked, by its ref.
    pub async fn issue_by_key(&self, key: &str) -> Result<Issue> {
        let Some((project, n)) = key
            .rsplit_once('-')
            .filter(|(p, n)| !p.is_empty() && n.parse::<u32>().is_ok())
        else {
            return Err(Failure {
                message: format!("{key} is not an itsaplan issue key (like ANV-12)."),
                kind: HostFailure::Other(400),
                retry_after: None,
            });
        };
        let refs = self
            .projects()
            .await?
            .into_iter()
            .filter(|p| p.key.eq_ignore_ascii_case(project))
            .map(|p| p.r#ref);
        for r in refs {
            match self
                .get(&format!("/projects/{}/issues/{n}", seg(&r)), &[])
                .await
            {
                Err(f) if f.kind == HostFailure::NotFound => continue,
                found => return found,
            }
        }
        Err(failure(
            StatusCode::NOT_FOUND,
            &format!("no issue {key}"),
            None,
        ))
    }

    /// The newest page of an issue's comments and changes.
    pub async fn feed(&self, id: i64) -> Result<Vec<FeedItem>> {
        Ok(self
            .get::<Feed>(&format!("/issues/{id}/feed"), &[("limit", "50".into())])
            .await?
            .items)
    }

    pub async fn documents(&self, r#ref: &str) -> Result<Vec<DocumentSummary>> {
        self.get(&format!("/projects/{}/documents", seg(r#ref)), &[])
            .await
    }

    pub async fn document(&self, r#ref: &str, id: i64) -> Result<Document> {
        self.get(&format!("/projects/{}/documents/{id}", seg(r#ref)), &[])
            .await
    }

    pub async fn issue_documents(&self, r#ref: &str, issue: i64) -> Result<Vec<IssueDocument>> {
        self.get(
            &format!("/projects/{}/documents/for-issue/{issue}", seg(r#ref)),
            &[],
        )
        .await
    }

    /// Every page of the project's initiatives: a lane found by name may be past the first.
    pub async fn initiatives(&self, r#ref: &str) -> Result<Vec<Initiative>> {
        let mut all = vec![];
        for page in 1.. {
            let got = self
                .get::<Page<Initiative>>(
                    &format!("/projects/{}/initiatives", seg(r#ref)),
                    &[("pageSize", "100".into()), ("page", page.to_string())],
                )
                .await?;
            let last = got.items.len() < 100
                || got.total.is_some_and(|t| all.len() + got.items.len() >= t);
            all.extend(got.items);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// One initiative by id, from any project the key can read.
    pub async fn initiative(&self, id: i64) -> Result<InitiativeDetail> {
        self.get(&format!("/initiatives/{id}"), &[]).await
    }

    pub async fn cycles(&self, r#ref: &str) -> Result<Vec<Cycle>> {
        self.get(&format!("/projects/{}/cycles", seg(r#ref)), &[])
            .await
    }

    pub async fn repositories(&self, r#ref: &str) -> Result<Vec<Repository>> {
        self.get(&format!("/projects/{}/repositories", seg(r#ref)), &[])
            .await
    }

    /// A new issue in a project's column, of one of its types if given, in a lane (initiative) and with a priority if
    /// given; itsaplan answers its id and key.
    pub async fn create_issue(
        &self,
        r#ref: &str,
        title: &str,
        description: &str,
        column: i64,
        type_id: Option<i64>,
        lane: &Lane,
    ) -> Result<Created> {
        let mut body = json!({ "title": title, "description": description, "columnId": column, "typeId": type_id });
        if lane.id > 0 {
            body["initiativeId"] = json!(lane.id);
        }
        if !lane.priority.is_empty() {
            body["priority"] = json!(lane.priority);
        }
        self.write(
            Method::POST,
            &format!("/projects/{}/issues", seg(r#ref)),
            body,
        )
        .await
    }

    /// A new initiative in a project: its id.
    pub async fn create_initiative(&self, r#ref: &str, title: &str) -> Result<i64> {
        let made: Id = self
            .write(
                Method::POST,
                &format!("/projects/{}/initiatives", seg(r#ref)),
                json!({ "title": title }),
            )
            .await?;
        Ok(made.id)
    }

    /// Changes an initiative: `patch` is a part of its create body (`title`, `description`, `status`).
    pub async fn update_initiative(&self, id: i64, patch: Value) -> Result<()> {
        self.write::<Value>(Method::PATCH, &format!("/initiatives/{id}"), patch)
            .await
            .map(drop)
    }

    /// One change applied to several issues of a project, named by key: how many itsaplan updated.
    pub async fn bulk_update(&self, r#ref: &str, keys: &[String], patch: Value) -> Result<i64> {
        let done: Updated = self
            .write(
                Method::PATCH,
                &format!("/projects/{}/issues/bulk", seg(r#ref)),
                json!({ "keys": keys, "patch": patch }),
            )
            .await?;
        Ok(done.updated)
    }

    /// A comment by the key's owner.
    pub async fn comment(&self, issue: i64, body: &str) -> Result<()> {
        self.write::<Value>(
            Method::POST,
            &format!("/issues/{issue}/comments"),
            json!({ "body": body }),
        )
        .await
        .map(drop)
    }

    /// The issue's lane (initiative, or none) and priority (or none).
    pub async fn set_lane(&self, issue: i64, lane: &Lane) -> Result<()> {
        let patch = json!({
            "initiativeId": (lane.id > 0).then_some(lane.id),
            "priority": (!lane.priority.is_empty()).then_some(&lane.priority),
        });
        self.write::<Value>(Method::PATCH, &format!("/issues/{issue}"), patch)
            .await
            .map(drop)
    }

    /// The issue moved to another column of its project.
    pub async fn move_issue(&self, issue: i64, column: i64) -> Result<()> {
        self.write::<Value>(
            Method::PATCH,
            &format!("/issues/{issue}"),
            json!({ "columnId": column }),
        )
        .await
        .map(drop)
    }

    /// A subtask of `parent`, in the same project and column.
    pub async fn create_subtask(
        &self,
        r#ref: &str,
        parent: i64,
        title: &str,
        description: &str,
        column: i64,
    ) -> Result<Created> {
        let body = json!({ "title": title, "description": description, "columnId": column, "parentId": parent });
        self.write(
            Method::POST,
            &format!("/projects/{}/issues", seg(r#ref)),
            body,
        )
        .await
    }

    /// A new document in a project: its id and version.
    pub async fn create_document(
        &self,
        r#ref: &str,
        title: &str,
        content: &str,
    ) -> Result<Versioned> {
        self.write(
            Method::POST,
            &format!("/projects/{}/documents", seg(r#ref)),
            json!({ "title": title, "content": content }),
        )
        .await
    }

    /// The document listed on the issue's page.
    pub async fn link_document(&self, r#ref: &str, document: i64, issue: i64) -> Result<()> {
        self.write::<Value>(
            Method::POST,
            &format!("/projects/{}/documents/{document}/issues", seg(r#ref)),
            json!({ "issueId": issue }),
        )
        .await
        .map(drop)
    }

    /// The document's content replaced, only if it is still at `version`: itsaplan answers 409 when someone else
    /// changed it since.
    pub async fn update_document(
        &self,
        r#ref: &str,
        document: i64,
        version: i64,
        content: &str,
    ) -> Result<Versioned> {
        self.write(
            Method::PATCH,
            &format!("/projects/{}/documents/{document}", seg(r#ref)),
            json!({ "version": version, "content": content }),
        )
        .await
    }

    /// An empty checklist on an issue: its id.
    pub async fn create_checklist(&self, issue: i64, title: &str) -> Result<i64> {
        Ok(self
            .write::<Id>(
                Method::POST,
                &format!("/issues/{issue}/checklists"),
                json!({ "title": title }),
            )
            .await?
            .id)
    }

    /// Items appended to a checklist, all or none: their ids, in order.
    pub async fn add_items(&self, checklist: i64, items: &[String]) -> Result<Vec<i64>> {
        let items: Vec<Value> = items
            .iter()
            .map(|c| json!({ "content": clip(c, ITEM_MAX) }))
            .collect();
        Ok(self
            .write::<Vec<Id>>(
                Method::POST,
                &format!("/checklists/{checklist}/items/batch"),
                json!({ "items": items }),
            )
            .await?
            .into_iter()
            .map(|i| i.id)
            .collect())
    }

    /// A checklist item ticked.
    pub async fn tick(&self, item: i64) -> Result<()> {
        self.write::<Value>(
            Method::PATCH,
            &format!("/checklists/items/{item}"),
            json!({ "done": true }),
        )
        .await
        .map(drop)
    }

    /// Each scope's change marker: opaque, compared for equality only.
    pub async fn revs(&self, scopes: &[String]) -> Result<HashMap<String, String>> {
        Ok(self
            .get::<Revs>("/sync/rev", &[("scopes", scopes.join(","))])
            .await?
            .revs)
    }
}

/// A path segment: refs are `<team>.<KEY>`, safe as they are, but a stray `/` must not change the route.
fn seg(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn failure(status: StatusCode, said: &str, retry: Option<&str>) -> Failure {
    let kind = HostFailure::from_status(status.as_u16(), said);
    let message = match status.as_u16() {
        401 => "itsaplan rejected the API key: it is invalid, expired or revoked. Create a new one in itsaplan (Account → API keys) and sign in again.".to_owned(),
        403 => format!("itsaplan denied access{}", tail(said)),
        404 => format!("itsaplan could not find it{}", tail(said)),
        429 => format!(
            "itsaplan's rate limit was reached{}",
            retry.map(|r| format!("; try again in {r} s.")).unwrap_or_else(|| ".".into())
        ),
        s => format!("itsaplan answered with an error ({s}){}", tail(said)),
    };
    Failure {
        message,
        kind,
        retry_after: retry.and_then(|r| r.trim().parse().ok()),
    }
}

fn tail(said: &str) -> String {
    if said.is_empty() {
        ".".into()
    } else {
        format!(": {said}")
    }
}

#[derive(Deserialize)]
struct Me {
    user: Option<User>,
}

#[derive(Deserialize)]
pub struct User {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
pub struct Project {
    pub id: i64,
    pub key: String,
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub name: String,
}

#[derive(Deserialize)]
pub struct ProjectDetail {
    pub project: Project,
    pub columns: Vec<Column>,
    pub assignees: Vec<Assignee>,
    #[serde(rename = "issueTypes", default)]
    pub issue_types: Vec<IssueType>,
}

/// One of a project's issue types (Bug, Feature, Task…).
#[derive(Deserialize)]
pub struct IssueType {
    pub id: i64,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assignee {
    pub user_id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub id: i64,
    pub name: String,
    pub state_type: String,
}

#[derive(Deserialize)]
pub struct Named {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueHit {
    pub id: i64,
    pub identifier: String,
    pub title: String,
    pub column_id: i64,
    pub assignee: Option<Named>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub id: i64,
    pub project_id: i64,
    pub identifier: String,
    pub title: String,
    pub description: String,
    pub column_id: i64,
    pub assignee_user_id: Option<String>,
    pub subtasks: Vec<IssueRef>,
    pub checklists: Vec<Checklist>,
    #[serde(default)]
    pub initiative: Option<IssueInitiative>,
    #[serde(default)]
    pub priority: Option<String>,
}

/// An issue's initiative, as itsaplan gives it with the issue.
#[derive(Deserialize)]
pub struct IssueInitiative {
    pub id: i64,
    pub title: String,
}

/// An issue's lane (its initiative's id and title; 0 and empty for none) and priority (empty for none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lane {
    pub id: i64,
    pub title: String,
    pub priority: String,
}

impl Issue {
    pub fn lane(&self) -> Lane {
        let (id, title) = self
            .initiative
            .as_ref()
            .map_or((0, String::new()), |i| (i.id, i.title.clone()));
        Lane {
            id,
            title,
            priority: self.priority.clone().unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRef {
    pub id: i64,
    pub identifier: String,
    pub title: String,
    pub column_id: i64,
    pub assignee_user_id: Option<String>,
}

#[derive(Deserialize)]
struct Feed {
    items: Vec<FeedItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedItem {
    /// comment | activity
    pub kind: String,
    pub actor_name: Option<String>,
    pub body: Option<String>,
    pub action: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct Checklist {
    pub title: String,
    pub items: Vec<ChecklistItem>,
}

#[derive(Deserialize)]
pub struct ChecklistItem {
    pub content: String,
    pub done: bool,
}

#[derive(Deserialize)]
pub struct Created {
    pub id: i64,
    pub identifier: String,
}

#[derive(Deserialize)]
struct Id {
    id: i64,
}

#[derive(Deserialize)]
struct Updated {
    updated: i64,
}

#[derive(Deserialize)]
pub struct Versioned {
    pub id: i64,
    pub version: i64,
}

#[derive(Deserialize)]
pub struct DocumentSummary {
    pub id: i64,
    pub title: String,
}

#[derive(Deserialize)]
pub struct Document {
    pub title: String,
    pub content: String,
    pub version: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueDocument {
    pub document_id: i64,
    pub title: String,
}

#[derive(Deserialize)]
struct Page<T> {
    items: Vec<T>,
    total: Option<usize>,
}

/// An initiative as `/initiatives/{id}` answers it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitiativeDetail {
    pub project_id: i64,
    pub title: String,
}

#[derive(Deserialize)]
pub struct Initiative {
    pub id: i64,
    pub title: String,
    pub status: String,
}

#[derive(Deserialize)]
pub struct Cycle {
    pub id: i64,
    pub name: String,
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub base_url: String,
    pub full_name: String,
}

#[derive(Deserialize)]
struct Revs {
    revs: HashMap<String, String>,
}

/// The longest checklist item itsaplan takes: a longer one is refused (400, "Expected string length less or equal to
/// 500"), and the whole write waits.
const ITEM_MAX: usize = 500;

/// `text` cut to at most `max` characters, ending with `…` when cut: a step's full text stays on the goal page.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod clip_tests {
    use super::{ITEM_MAX, clip};

    #[test]
    fn a_long_step_is_cut_to_itsaplans_limit_and_a_short_one_kept() {
        let long = "é".repeat(ITEM_MAX + 20);
        let cut = clip(&long, ITEM_MAX);
        assert_eq!(cut.chars().count(), ITEM_MAX);
        assert!(cut.ends_with('…'));
        assert_eq!(clip("1.1 Short", ITEM_MAX), "1.1 Short");
        assert_eq!(clip(&"a".repeat(ITEM_MAX), ITEM_MAX).len(), ITEM_MAX);
    }
}
