//! The ledger's write path (goals/workflow-in-app): every change to an issue, a goal or an inbox thread records one event, in the
//! transaction that makes the change, so a change is never kept without its record nor a record without its change.
//! Events are only ever inserted. After a commit the revision moves, and whoever watches an issue reads it again.

use std::sync::Arc;

use serde_json::Value;
use sqlx::{Sqlite, Transaction};
use tokio::sync::watch;

use crate::actors::AppError;

/// Who made a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    /// The person using Anvil: every RPC from the UI. Anvil has one.
    Reader,
    /// An agent session, through one of Anvil's tools, by its session id.
    Session(String),
    /// Anvil itself on behalf of another system, by name (`forgejo` for a merged pull request).
    System(&'static str),
}

impl Actor {
    fn columns(&self) -> (&'static str, &str) {
        match self {
            Actor::Reader => ("reader", ""),
            Actor::Session(id) => ("session", id),
            Actor::System(name) => ("system", name),
        }
    }
}

/// What a change was made to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Issue,
    Goal,
    /// An inbox thread: its messages, tags, answers and releases.
    Thread,
    /// A CI target (a goal's PR, a repository's default branch): its finished runs, as inbox cards.
    Ci,
    /// A repository's work queue, by its folder: its Start/Stop control.
    Repo,
    /// A repository's lane, by its id: made, renamed, its goal, moved, archived, restored.
    Lane,
    /// A milestone, by its id: made, renamed, its goal, its due day, moved, completed, reopened.
    Milestone,
    /// A project, by its id: made, a repository linked or unlinked.
    Project,
    /// A feature flag, by its id: switched by the reader.
    Flag,
}

impl Subject {
    pub fn as_str(self) -> &'static str {
        match self {
            Subject::Issue => "issue",
            Subject::Goal => "goal",
            Subject::Thread => "thread",
            Subject::Ci => "ci",
            Subject::Repo => "repo",
            Subject::Lane => "lane",
            Subject::Milestone => "milestone",
            Subject::Project => "project",
            Subject::Flag => "flag",
        }
    }
}

/// One change: what it did, from what, to what. `from` and `to` are snapshots (text the reader can read later, with
/// ids where a row stands behind them), `Value::Null` where there was nothing.
pub struct Change<'a> {
    pub subject: Subject,
    pub id: &'a str,
    pub action: &'a str,
    pub from: Value,
    pub to: Value,
}

/// Records `change` by `actor` inside `tx`. The caller commits with [`Ledger::commit`].
pub async fn record(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &Actor,
    change: Change<'_>,
) -> Result<(), AppError> {
    let (actor, actor_ref) = actor.columns();
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(now_ms())
    .bind(actor)
    .bind(actor_ref)
    .bind(change.subject.as_str())
    .bind(change.id)
    .bind(change.action)
    .bind(change.from.to_string())
    .bind(change.to.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The revision every watcher of an issue or a goal follows: it moves after each commit that recorded a change.
#[derive(Clone)]
pub struct Ledger {
    rev: Arc<watch::Sender<u64>>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            rev: Arc::new(watch::Sender::new(0)),
        }
    }
}

impl Ledger {
    /// Commits `tx`, then moves the revision.
    pub async fn commit(&self, tx: Transaction<'_, Sqlite>) -> Result<(), AppError> {
        tx.commit().await?;
        self.rev.send_modify(|r| *r += 1);
        Ok(())
    }

    /// Moves the revision for a change kept without a line in any history (a new lane).
    pub fn bump(&self) {
        self.rev.send_modify(|r| *r += 1);
    }

    pub fn watch(&self) -> watch::Receiver<u64> {
        self.rev.subscribe()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn pool() -> (tempfile::TempDir, sqlx::SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        (dir, pool)
    }

    /// `src` with its `#[cfg(test)]` items blanked out (their lines kept, so line numbers hold): a test module part-way
    /// through a file must not hide the code after it.
    fn without_tests(src: &str) -> String {
        let mut out = String::new();
        let mut rest = src;
        while let Some(at) = rest.find("#[cfg(test)]") {
            out.push_str(&rest[..at]);
            let item = &rest[at..];
            let end = match (item.find('{'), item.find(';')) {
                (Some(b), Some(s)) if s < b => s + 1,
                (Some(b), _) => {
                    let mut depth = 0;
                    let mut end = item.len();
                    for (i, c) in item[b..].char_indices() {
                        match c {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    end = b + i + 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    end
                }
                (None, Some(s)) => s + 1,
                (None, None) => item.len(),
            };
            out.push_str(&"\n".repeat(item[..end].matches('\n').count()));
            rest = &item[end..];
        }
        out.push_str(rest);
        out
    }

    /// Every function that writes an issue or a goal records the change, or takes the transaction of a caller that
    /// does; nothing deletes from them or from the events. A new write without its event fails here.
    #[test]
    fn every_issue_and_goal_write_is_recorded_and_nothing_is_deleted() {
        let tables = regex::Regex::new(
            r"(UPDATE|INSERT INTO|DELETE FROM) (issues|issue_stages|issue_evidence|goals|goal_\w+|review_sessions|events)\b",
        )
        .unwrap();
        let start = regex::Regex::new(r"^\s*(pub(\(\w+\))? )?(async )?fn ").unwrap();
        let mut writes = 0;
        let mut wrong = vec![];
        for (file, source) in [
            ("issues.rs", include_str!("issues.rs")),
            ("issues/projects.rs", include_str!("issues/projects.rs")),
            ("goals.rs", include_str!("goals.rs")),
            ("goals/group.rs", include_str!("goals/group.rs")),
            (
                "goals/group/finish.rs",
                include_str!("goals/group/finish.rs"),
            ),
            ("goals/council.rs", include_str!("goals/council.rs")),
            ("goals/review.rs", include_str!("goals/review.rs")),
            ("goals/gate.rs", include_str!("goals/gate.rs")),
            ("goals/state.rs", include_str!("goals/state.rs")),
            ("goals/wait.rs", include_str!("goals/wait.rs")),
        ] {
            let code = without_tests(source);
            let mut functions: Vec<String> = vec![];
            for line in code.lines() {
                if start.is_match(line) || functions.is_empty() {
                    functions.push(String::new());
                }
                if let Some(f) = functions.last_mut() {
                    *f += line;
                    *f += "\n";
                }
            }
            for f in functions.iter().filter(|f| tables.is_match(f)) {
                writes += 1;
                let name = f.lines().next().unwrap_or_default().trim();
                if f.contains("DELETE FROM") {
                    wrong.push(format!("{file}: {name} deletes"));
                }
                if !f.contains("ledger::record(") && !f.contains("Transaction<") {
                    wrong.push(format!(
                        "{file}: {name} writes without recording the change"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(
            writes > 20,
            "the scan found only {writes} writing functions"
        );
    }

    #[tokio::test]
    async fn a_change_and_its_event_are_kept_together_or_not_at_all() {
        let (_dir, pool) = pool().await;
        let ledger = Ledger::default();
        let seen = ledger.watch();
        sqlx::query(
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms) \
             VALUES ('i', '/w', 's', 'claude', 'T', 'B', 'saved', 0, 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let change = || Change {
            subject: Subject::Issue,
            id: "i",
            action: "title",
            from: json!("T"),
            to: json!("U"),
        };

        let mut tx = crate::begin(&pool).await.unwrap();
        sqlx::query("UPDATE issues SET title = 'U' WHERE id = 'i'")
            .execute(&mut *tx)
            .await
            .unwrap();
        record(&mut tx, &Actor::Session("s1".into()), change())
            .await
            .unwrap();
        ledger.commit(tx).await.unwrap();
        assert!(seen.has_changed().unwrap(), "a commit moves the revision");
        let row: (String, String, String, String, String) = sqlx::query_as(
            "SELECT actor, actor_ref, action, from_json, to_json FROM events WHERE subject_id = 'i'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            row,
            (
                "session".into(),
                "s1".into(),
                "title".into(),
                "\"T\"".into(),
                "\"U\"".into()
            )
        );

        // The event can't be written: the change goes with it.
        sqlx::query(
            "CREATE TRIGGER refuse BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = crate::begin(&pool).await.unwrap();
        sqlx::query("UPDATE issues SET title = 'V' WHERE id = 'i'")
            .execute(&mut *tx)
            .await
            .unwrap();
        assert!(record(&mut tx, &Actor::Reader, change()).await.is_err());
        drop(tx);
        let title: String = sqlx::query_scalar("SELECT title FROM issues WHERE id = 'i'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(title, "U");
    }
}
