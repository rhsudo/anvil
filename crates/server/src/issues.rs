//! The issue work record (goals/new-issue): issues an agent proposed in a New issue session, each stage stored as
//! markdown with its JSON beside it, and the proposals waiting for the reader's decision.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anvil_core::terminal::uuid_v4;
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::{oneshot, watch};

use crate::actors::AppError;
use crate::proto::anvil::v1::{Decision, Proposal, WatchProposalsResponse};

/// What the agent learns from the reader.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Decided {
        decision: Decision,
        feedback: String,
    },
    /// The session ended, the agent gave up waiting, or a newer proposal replaced this one.
    Cancelled,
}

struct Waiting {
    proposal: Proposal,
    reply: oneshot::Sender<Answer>,
}

struct Inner {
    pool: SqlitePool,
    /// One waiting proposal per session.
    pending: Mutex<HashMap<String, Waiting>>,
    /// Issues being filed now: a second File while one runs sends nothing.
    filing: Mutex<std::collections::HashSet<String>>,
    list: watch::Sender<WatchProposalsResponse>,
}

/// The issue record and its waiting proposals: a cheap handle.
#[derive(Clone)]
pub struct Issues(Arc<Inner>);

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Issues {
    pub fn new(pool: SqlitePool) -> Self {
        Self(Arc::new(Inner {
            pool,
            pending: Mutex::default(),
            filing: Mutex::default(),
            list: watch::channel(WatchProposalsResponse::default()).0,
        }))
    }

    pub fn watch(&self) -> watch::Receiver<WatchProposalsResponse> {
        self.0.list.subscribe()
    }

    fn publish(&self) {
        let mut proposals: Vec<Proposal> = self
            .0
            .pending
            .lock()
            .unwrap()
            .values()
            .map(|w| w.proposal.clone())
            .collect();
        proposals.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        self.0.list.send_if_modified(|old| {
            let changed = old.proposals != proposals;
            old.proposals = proposals;
            changed
        });
    }

    /// Records a proposal from `session` (creating its issue at the first one) and waits for the reader through the
    /// returned receiver. A proposal still waiting from the same session is cancelled.
    pub async fn propose(
        &self,
        session: &str,
        kind: &str,
        cwd: &str,
        title: &str,
        body: &str,
    ) -> Result<oneshot::Receiver<Answer>, AppError> {
        let (title, body) = (title.trim(), body.trim());
        if title.is_empty() {
            return Err(AppError::Invalid("The issue needs a title.".into()));
        }
        let now = now_ms();
        let existing: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM issues WHERE session_id = ? ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(&self.0.pool)
        .await?;
        let id = match existing {
            Some((id,)) => {
                sqlx::query(
                    "UPDATE issues SET title = ?, body = ?, progress = 'drafted', updated_ms = ? WHERE id = ?",
                )
                .bind(title)
                .bind(body)
                .bind(now)
                .bind(&id)
                .execute(&self.0.pool)
                .await?;
                id
            }
            None => {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).expect("the system's random source");
                let id = uuid_v4(bytes);
                sqlx::query(
                    "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
                     VALUES (?, ?, ?, ?, ?, ?, 'drafted', ?, ?)",
                )
                .bind(&id)
                .bind(cwd)
                .bind(session)
                .bind(kind)
                .bind(title)
                .bind(body)
                .bind(now)
                .bind(now)
                .execute(&self.0.pool)
                .await?;
                id
            }
        };
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(n), 0) + 1 FROM issue_stages WHERE issue_id = ? AND stage = 'proposal'",
        )
        .bind(&id)
        .fetch_one(&self.0.pool)
        .await?;
        sqlx::query(
            "INSERT INTO issue_stages (issue_id, stage, n, markdown, json, created_ms) VALUES (?, 'proposal', ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(n)
        .bind(format!("# {title}\n\n{body}\n"))
        .bind(json!({ "title": title, "body": body }).to_string())
        .bind(now)
        .execute(&self.0.pool)
        .await?;
        let (tx, rx) = oneshot::channel();
        let proposal = Proposal {
            session_id: session.to_owned(),
            issue_id: id,
            n: n as i32,
            title: title.to_owned(),
            body: body.to_owned(),
            body_html: anvil_core::markdown::render(body, &Default::default(), 2),
            ..Default::default()
        };
        let old = self.0.pending.lock().unwrap().insert(
            session.to_owned(),
            Waiting {
                proposal,
                reply: tx,
            },
        );
        if let Some(old) = old {
            let _ = old.reply.send(Answer::Cancelled);
        }
        self.publish();
        Ok(rx)
    }

    /// The reader's decision on `session`'s waiting proposal: recorded with the proposal, and sent to the agent.
    pub async fn decide(
        &self,
        session: &str,
        decision: Decision,
        feedback: &str,
    ) -> Result<(), AppError> {
        let word = match decision {
            Decision::DECISION_APPROVE => "approved",
            Decision::DECISION_APPROVE_WITH_FEEDBACK => "approved_with_feedback",
            Decision::DECISION_DENY => "denied",
            _ => return Err(AppError::Invalid("Choose a decision.".into())),
        };
        // Read, not taken: a failed write below must leave the proposal waiting for another try.
        let Some(p) = self
            .0
            .pending
            .lock()
            .unwrap()
            .get(session)
            .map(|w| w.proposal.clone())
        else {
            return Err(AppError::Precondition(
                "No proposal is waiting in that session.".into(),
            ));
        };
        let p = &p;
        let record =
            json!({ "title": p.title, "body": p.body, "decision": word, "feedback": feedback });
        sqlx::query(
            "UPDATE issue_stages SET json = ? WHERE issue_id = ? AND stage = 'proposal' AND n = ?",
        )
        .bind(record.to_string())
        .bind(&p.issue_id)
        .bind(p.n)
        .execute(&self.0.pool)
        .await?;
        if decision != Decision::DECISION_DENY {
            sqlx::query("UPDATE issues SET progress = 'approved', updated_ms = ? WHERE id = ?")
                .bind(now_ms())
                .bind(&p.issue_id)
                .execute(&self.0.pool)
                .await?;
        }
        let waiting = {
            let mut pending = self.0.pending.lock().unwrap();
            // Only if it is still the proposal just recorded (not withdrawn or replaced meanwhile).
            match pending.get(session) {
                Some(w) if w.proposal.n == p.n => pending.remove(session),
                _ => None,
            }
        };
        let Some(waiting) = waiting else {
            return Err(AppError::Precondition(
                "No proposal is waiting in that session.".into(),
            ));
        };
        let _ = waiting.reply.send(Answer::Decided {
            decision,
            feedback: feedback.trim().to_owned(),
        });
        self.publish();
        Ok(())
    }

    /// The latest issue `session` proposed, and its progress.
    pub async fn of_session(&self, session: &str) -> Result<Option<(String, String)>, AppError> {
        Ok(sqlx::query_as(
            "SELECT id, progress FROM issues WHERE session_id = ? ORDER BY created_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(&self.0.pool)
        .await?)
    }

    /// Cancel on a New issue session: its waiting proposal is withdrawn and its unsaved issues are deleted (a saved
    /// or filed one stays).
    pub async fn discard(&self, session: &str) -> Result<(), AppError> {
        self.cancel(session);
        sqlx::query(
            "DELETE FROM issues WHERE session_id = ? AND progress IN ('drafted', 'approved')",
        )
        .bind(session)
        .execute(&self.0.pool)
        .await?;
        Ok(())
    }

    /// Withdraws `session`'s waiting proposal (the session ended, or the agent stopped waiting).
    pub fn cancel(&self, session: &str) {
        let gone = self.0.pending.lock().unwrap().remove(session);
        if let Some(w) = gone {
            let _ = w.reply.send(Answer::Cancelled);
            self.publish();
        }
    }
}

// ---- Saving, filing and reading the record (PR C) ----

use crate::proto::anvil::v1::{GetIssueResponse, Issue, IssueStage};
use anvil_core::transcript;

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
);
const COLUMNS: &str =
    "id, cwd, session_id, kind, title, body, progress, forgejo_url, created_ms, updated_ms";

fn issue_of(r: Row, forgejo_repo: String) -> Issue {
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
        forgejo_repo,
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

impl Issues {
    fn cli_root(&self) -> std::path::PathBuf {
        let db = self.0.pool.connect_options().get_filename().to_owned();
        db.parent().unwrap_or(std::path::Path::new(".")).join("cli")
    }

    async fn repo_of(&self, cwd: &str) -> String {
        let Ok(Some(base)) = crate::actors::base(&self.0.pool).await else {
            return String::new();
        };
        let origin = crate::local::git(cwd, &["remote", "get-url", "origin"])
            .await
            .unwrap_or_default();
        forgejo_repo(&String::from_utf8_lossy(&origin), &base).unwrap_or_default()
    }

    async fn row(&self, id: &str) -> Result<Row, AppError> {
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM issues WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.0.pool)
            .await?
            .ok_or_else(|| AppError::Invalid("No such issue.".into()))
    }

    async fn issue(&self, id: &str) -> Result<Issue, AppError> {
        let r = self.row(id).await?;
        let repo = self.repo_of(&r.1).await;
        Ok(issue_of(r, repo))
    }

    /// Issues past a proposal, newest first.
    pub async fn list(&self) -> Result<Vec<Issue>, AppError> {
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM issues WHERE progress != 'drafted' ORDER BY created_ms DESC"
        ))
        .fetch_all(&self.0.pool)
        .await?;
        let mut repos: HashMap<String, String> = HashMap::new();
        let mut out = vec![];
        for r in rows {
            if !repos.contains_key(&r.1) {
                let repo = self.repo_of(&r.1).await;
                repos.insert(r.1.clone(), repo);
            }
            let repo = repos[&r.1].clone();
            out.push(issue_of(r, repo));
        }
        Ok(out)
    }

    async fn stages(&self, id: &str) -> Result<Vec<IssueStage>, AppError> {
        let rows: Vec<(String, i64, String, String, i64)> = sqlx::query_as(
            "SELECT stage, n, markdown, json, created_ms FROM issue_stages WHERE issue_id = ? ORDER BY created_ms, n",
        )
        .bind(id)
        .fetch_all(&self.0.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(stage, n, markdown, json, created_ms)| IssueStage {
                stage,
                n: n as i32,
                markdown,
                json,
                created_ms,
                ..Default::default()
            })
            .collect())
    }

    /// The issue, its stages, and the whole record as one markdown document.
    pub async fn get(&self, id: &str) -> Result<GetIssueResponse, AppError> {
        let issue = self.issue(id).await?;
        let stages = self.stages(id).await?;
        let markdown = export(&issue, &stages);
        Ok(GetIssueResponse {
            issue: Some(issue).into(),
            stages,
            markdown,
            ..Default::default()
        })
    }

    /// The session's transcript file in Anvil's CLI directory, if the CLI wrote one.
    fn transcript(&self, kind: &str, session: &str) -> Option<String> {
        let root = self.cli_root();
        // Claude Code names the file `<session>.jsonl`, pi `<timestamp>_<session>.jsonl`.
        let dir = match kind {
            "claude" => root.join("claude/projects"),
            "pi" => root.join("pi/sessions"),
            _ => return None,
        };
        let name = format!("{session}.jsonl");
        // One folder per working directory, named after it: search them all rather than re-derive the name.
        for project in std::fs::read_dir(dir).ok()?.flatten() {
            for f in std::fs::read_dir(project.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                if f.file_name().to_string_lossy().ends_with(&name) {
                    return std::fs::read_to_string(f.path()).ok();
                }
            }
        }
        None
    }

    async fn put_stage(
        &self,
        id: &str,
        stage: &str,
        markdown: &str,
        json: &serde_json::Value,
    ) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO issue_stages (issue_id, stage, n, markdown, json, created_ms) VALUES (?, ?, 1, ?, ?, ?) \
             ON CONFLICT (issue_id, stage, n) DO UPDATE SET markdown = excluded.markdown, json = excluded.json",
        )
        .bind(id)
        .bind(stage)
        .bind(markdown)
        .bind(json.to_string())
        .bind(now_ms())
        .execute(&self.0.pool)
        .await?;
        Ok(())
    }

    /// Keeps an approved issue: the conversation (read again, so later turns are in), the final issue with the
    /// reader's feedback, and progress `saved` (a filed issue stays filed).
    pub async fn save(&self, id: &str) -> Result<Issue, AppError> {
        let r = self.row(id).await?;
        let (title, body, progress) = (r.4.clone(), r.5.clone(), r.6.clone());
        if !matches!(progress.as_str(), "approved" | "saved" | "filed") {
            return Err(AppError::Precondition(
                "Approve the issue before saving it.".into(),
            ));
        }
        // A transcript with no readable turns (rewritten, or a shape this reader doesn't know) never replaces the
        // conversation already kept.
        if let Some(turns) = self
            .transcript(&r.3, &r.2)
            .map(|t| transcript::turns(&t))
            .filter(|t| !t.is_empty())
        {
            let agent = if r.3 == "pi" { "pi" } else { "Claude Code" };
            self.put_stage(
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
        .fetch_optional(&self.0.pool)
        .await?;
        let feedback = feedback
            .and_then(|(j,)| serde_json::from_str::<serde_json::Value>(&j).ok())
            .and_then(|j| j["feedback"].as_str().map(str::to_owned))
            .unwrap_or_default();
        self.put_stage(
            id,
            "issue",
            &format!("# {title}\n\n{body}"),
            &json!({ "title": title, "body": body, "feedback": feedback }),
        )
        .await?;
        sqlx::query("UPDATE issues SET progress = 'saved', updated_ms = ? WHERE id = ? AND progress = 'approved'")
            .bind(now_ms())
            .bind(id)
            .execute(&self.0.pool)
            .await?;
        self.issue(id).await
    }

    /// Saves the issue, then creates it on Forgejo once. A refusal is Forgejo's words, and the issue stays saved.
    pub async fn file(&self, id: &str) -> Result<Issue, AppError> {
        if !self.0.filing.lock().unwrap().insert(id.to_owned()) {
            return Err(AppError::Precondition(
                "This issue is already being filed.".into(),
            ));
        }
        let result = self.file_once(id).await;
        self.0.filing.lock().unwrap().remove(id);
        result
    }

    async fn file_once(&self, id: &str) -> Result<Issue, AppError> {
        let saved = self.save(id).await?;
        if saved.progress == "filed" {
            return Ok(saved);
        }
        if saved.forgejo_repo.is_empty() {
            return Err(AppError::Precondition(
                "This repository's origin is not on the configured Forgejo, so it can only be saved.".into(),
            ));
        }
        let forgejo = crate::pr::client(&self.0.pool).await?;
        let url =
            crate::host::create_issue(&forgejo, &saved.forgejo_repo, &saved.title, &saved.body)
                .await
                .map_err(AppError::Precondition)?;
        sqlx::query(
            "UPDATE issues SET progress = 'filed', forgejo_url = ?, updated_ms = ? WHERE id = ?",
        )
        .bind(&url)
        .bind(now_ms())
        .bind(id)
        .execute(&self.0.pool)
        .await?;
        self.issue(id).await
    }
}

/// The record as one markdown document: the issue, its progress, each proposal with the reader's decision and
/// feedback, and the conversation.
pub fn export(issue: &Issue, stages: &[IssueStage]) -> String {
    let mut out = format!("# {}\n\n{}\n\n---\n\n", issue.title, issue.body.trim());
    out += &match issue.progress.as_str() {
        "filed" => format!("Filed: {}\n", issue.forgejo_url),
        p => format!("Progress: {p}\n"),
    };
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
    out
}

#[cfg(test)]
mod tests {
    use super::forgejo_repo;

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
