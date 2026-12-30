//! What caused each bug (`issue_causes`), read and written only by the issues actor. The candidates a session picks
//! from are git's (`local/causes.rs`).

use anvil_core::local::cause::Cause;
use sqlx::SqliteConnection;

use super::*;

/// A bug's cause as recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caused {
    pub issue: String,
    pub cause: Cause,
    pub at_ms: i64,
}

/// A bug with no cause yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uncaused {
    pub id: String,
    pub key: String,
    pub title: String,
}

type CauseRow = (String, String, String, String, String, i64);
const CAUSE: &str = "c.issue_id, c.kind, c.pr_url, c.sha, c.reason, c.at_ms";

fn caused((issue, kind, url, sha, reason, at_ms): CauseRow) -> Option<Caused> {
    let text = [url, sha, reason].concat();
    let cause = Cause::parse(&kind, text)?;
    Some(Caused {
        issue,
        cause,
        at_ms,
    })
}

/// A cause as the history keeps it.
fn snapshot(c: &Cause) -> Value {
    json!({ "kind": c.kind(), "text": c.text() })
}

/// Whether `id` is a bug whose cause nobody named.
pub(super) async fn is_uncaused(db: &mut SqliteConnection, id: &str) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM issues i WHERE i.id = ? AND i.type = ? \
         AND NOT EXISTS (SELECT 1 FROM issue_causes c WHERE c.issue_id = i.id))",
    )
    .bind(id)
    .bind(Type::Bug.as_str())
    .fetch_one(db)
    .await?)
}

impl Db {
    /// Records `cause` for bug `id`: the last answer wins, and each is an event.
    pub(super) async fn set_cause(
        &self,
        actor: &Actor,
        id: &str,
        cause: &Cause,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let ty: Option<String> = sqlx::query_scalar("SELECT type FROM issues WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        match ty.as_deref().map(Type::parse) {
            None => return Err(AppError::Invalid("No such issue.".into())),
            Some(Some(Type::Bug)) => {}
            Some(_) => {
                return Err(AppError::Invalid(
                    "Only a bug has a cause: this issue is no bug.".into(),
                ));
            }
        }
        let was: Option<CauseRow> = sqlx::query_as(&format!(
            "SELECT {CAUSE} FROM issue_causes c WHERE c.issue_id = ?"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let of = |kind: &str| match cause.kind() == kind {
            true => cause.text(),
            false => "",
        };
        sqlx::query(
            "INSERT OR REPLACE INTO issue_causes (issue_id, kind, pr_url, sha, reason, at_ms) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(cause.kind())
        .bind(of("pr"))
        .bind(of("commit"))
        .bind(of("none"))
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Issue,
            id,
            action: "cause",
            from: was
                .and_then(caused)
                .map_or(Value::Null, |c| snapshot(&c.cause)),
            to: snapshot(cause),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    /// The causes of the bugs of `repo` (its main checkout), oldest first.
    pub(super) async fn causes(&self, repo: &str) -> Result<Vec<Caused>, AppError> {
        let rows: Vec<CauseRow> = sqlx::query_as(&format!(
            "SELECT {CAUSE} FROM issue_causes c JOIN issues i ON i.id = c.issue_id WHERE i.repo = ? \
             ORDER BY c.at_ms, c.issue_id"
        ))
        .bind(repo)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().filter_map(caused).collect())
    }

    /// Which of `ids` are bugs with no cause, in their order.
    pub(super) async fn uncaused(&self, ids: &[String]) -> Result<Vec<Uncaused>, AppError> {
        let mut named = vec![];
        for id in ids {
            let uncaused = is_uncaused(&mut *self.pool.acquire().await?, id).await?;
            if !uncaused {
                continue;
            }
            let i = self.issue(id).await?;
            named.push(Uncaused {
                id: i.id,
                key: i.key,
                title: i.title,
            });
        }
        Ok(named)
    }
}
