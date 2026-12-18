//! Projects are Anvil's own: a name and a key prefix (fixed once made), and the local repositories linked to it, each
//! in at most one. An issue in a linked repository gets its key (PREFIX-N) at creation, from the project's counter,
//! which only goes up; the issue keeps it for life. In `projects`, `project_repos` and `issues.project_id`/`key_n`,
//! read and written only by the issues actor. No forge, itsaplan or model is involved.

use sqlx::{Sqlite, Transaction};

use super::*;
use crate::proto::anvil::v1::Project;

/// What an issue's name names (`Issues::resolve`).
pub enum Resolved {
    One(String),
    /// Several issues: each named, so the caller can say which.
    Ambiguous(Vec<Issue>),
}

/// A prefix as the reader types it: 1 to 10 upper-case ASCII letters.
fn check_prefix(prefix: &str) -> Result<&str, AppError> {
    let p = prefix.trim();
    if p.is_empty() || p.len() > 10 || !p.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(AppError::Invalid(format!(
            "The key prefix {p:?} must be 1 to 10 upper-case letters, like ANVI."
        )));
    }
    Ok(p)
}

/// Gives issue `id` the next key of the project `repo` is linked to, in the caller's transaction (the caller
/// records the change); none when the repository has no project, or the issue has a key already.
pub(super) async fn assign_key(
    tx: &mut Transaction<'_, Sqlite>,
    id: &str,
    repo: &str,
) -> Result<Option<String>, AppError> {
    let found: Option<(i64, String)> = sqlx::query_as(
        "SELECT p.id, p.prefix FROM project_repos r JOIN projects p ON p.id = r.project_id WHERE r.path = ?",
    )
    .bind(repo)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((project, prefix)) = found else {
        return Ok(None);
    };
    key_issue(tx, id, project, &prefix).await
}

/// Issue `id`'s key from `project`'s counter, bumped in the same transaction; none when it has one already.
async fn key_issue(
    tx: &mut Transaction<'_, Sqlite>,
    id: &str,
    project: i64,
    prefix: &str,
) -> Result<Option<String>, AppError> {
    let n: i64 = sqlx::query_scalar(
        "UPDATE projects SET next_n = next_n + 1 WHERE id = ? RETURNING next_n - 1",
    )
    .bind(project)
    .fetch_one(&mut **tx)
    .await?;
    let set =
        sqlx::query("UPDATE issues SET project_id = ?, key_n = ? WHERE id = ? AND key_n IS NULL")
            .bind(project)
            .bind(n)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    if set.rows_affected() == 0 {
        return Err(AppError::Precondition(format!(
            "Issue {id} has a key already."
        )));
    }
    Ok(Some(format!("{prefix}-{n}")))
}

impl Db {
    pub(super) async fn projects(&self) -> Result<Vec<Project>, AppError> {
        let rows: Vec<(i64, String, String)> =
            sqlx::query_as("SELECT id, name, prefix FROM projects ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        let repos: Vec<(i64, String)> =
            sqlx::query_as("SELECT project_id, path FROM project_repos ORDER BY path")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id, name, prefix)| Project {
                id,
                name,
                prefix,
                repos: repos
                    .iter()
                    .filter(|(p, _)| *p == id)
                    .map(|(_, path)| path.clone())
                    .collect(),
                ..Default::default()
            })
            .collect())
    }

    async fn project(&self, id: i64) -> Result<Project, AppError> {
        self.projects()
            .await?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| AppError::Invalid(format!("No project {id}.")))
    }

    /// A new project by `actor`: a name, and a prefix no other project has.
    pub(super) async fn create_project(
        &self,
        actor: &Actor,
        name: &str,
        prefix: &str,
    ) -> Result<Project, AppError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::Invalid("Name the project first.".into()));
        }
        let prefix = check_prefix(prefix)?;
        let mut tx = crate::begin(&self.pool).await?;
        let taken: Option<String> =
            sqlx::query_scalar("SELECT name FROM projects WHERE prefix = ?")
                .bind(prefix)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(other) = taken {
            return Err(AppError::Invalid(format!(
                "The key prefix {prefix} is the project {other:?}'s already."
            )));
        }
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO projects (name, prefix, created_ms) VALUES (?, ?, ?) RETURNING id",
        )
        .bind(name)
        .bind(prefix)
        .bind(now_ms())
        .fetch_one(&mut *tx)
        .await?;
        let change = Change {
            subject: Subject::Project,
            id: &id.to_string(),
            action: "created",
            from: Value::Null,
            to: json!({ "name": name, "prefix": prefix }),
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await?;
        self.project(id).await
    }

    /// Links the repository `path` (its main checkout, resolved off the loop) to `project`, then gives its keyless
    /// issues keys, oldest first, in the same transaction: an issue committed before it has its `repo` and is keyed
    /// here; one committed after it sees the link and is keyed at creation. `cwds` are the folders of keyless issues
    /// from before `issues.repo` that are in this repository. A repository in another project is refused, naming it;
    /// in this one already, only its keyless issues are keyed.
    pub(super) async fn link_repo(
        &self,
        actor: &Actor,
        project: i64,
        path: &str,
        cwds: &[String],
    ) -> Result<Project, AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let prefix: Option<String> = sqlx::query_scalar("SELECT prefix FROM projects WHERE id = ?")
            .bind(project)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(prefix) = prefix else {
            return Err(AppError::Invalid(format!("No project {project}.")));
        };
        let linked: Option<(i64, String)> = sqlx::query_as(
            "SELECT p.id, p.name FROM project_repos r JOIN projects p ON p.id = r.project_id WHERE r.path = ?",
        )
        .bind(path)
        .fetch_optional(&mut *tx)
        .await?;
        match linked {
            // Linked already: only its keyless issues are keyed (an issue made while it was being linked).
            Some((id, _)) if id == project => {}
            Some((_, other)) => {
                return Err(AppError::Invalid(format!(
                    "{path} is in the project {other:?} already: unlink it there first."
                )));
            }
            None => {
                sqlx::query("INSERT INTO project_repos (path, project_id) VALUES (?, ?)")
                    .bind(path)
                    .bind(project)
                    .execute(&mut *tx)
                    .await?;
                let change = Change {
                    subject: Subject::Project,
                    id: &project.to_string(),
                    action: "linked",
                    from: Value::Null,
                    to: json!({ "path": path }),
                };
                ledger::record(&mut tx, actor, change).await?;
            }
        }
        // Oldest first across every folder of the repository, archived ones included.
        let sql = format!(
            "SELECT id FROM issues WHERE key_n IS NULL AND (repo = ? OR (repo IS NULL AND cwd IN ({}))) \
             ORDER BY created_ms, id",
            vec!["?"; cwds.len()].join(", ")
        );
        let mut q = sqlx::query_scalar(&sql).bind(path);
        for cwd in cwds {
            q = q.bind(cwd);
        }
        let keyless: Vec<String> = q.fetch_all(&mut *tx).await?;
        for id in &keyless {
            let key = key_issue(&mut tx, id, project, &prefix).await?;
            let change = Change {
                subject: Subject::Issue,
                id,
                action: "keyed",
                from: Value::Null,
                to: json!({ "key": key }),
            };
            ledger::record(&mut tx, actor, change).await?;
        }
        self.ledger.commit(tx).await?;
        self.project(project).await
    }

    /// Unlinks the repository `path` from its project; its issues keep their keys.
    pub(super) async fn unlink_repo(&self, actor: &Actor, path: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(&self.pool).await?;
        let project: Option<i64> =
            sqlx::query_scalar("DELETE FROM project_repos WHERE path = ? RETURNING project_id")
                .bind(path)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(project) = project else {
            return Err(AppError::Invalid(format!("{path} is in no project.")));
        };
        let change = Change {
            subject: Subject::Project,
            id: &project.to_string(),
            action: "unlinked",
            from: json!({ "path": path }),
            to: Value::Null,
        };
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    /// The issue `named` names: its Anvil key (any case) or itsaplan key, archived ones included; its id; or a prefix
    /// of the id among the listed issues. A key that is Anvil's for one issue and itsaplan's for another, or a prefix
    /// of several, is `Ambiguous`. None found: the name as given (the caller's read refuses it).
    pub(super) async fn resolve(&self, named: &str) -> Result<Resolved, AppError> {
        let q = named.trim();
        let anvil: Option<String> = match q.rsplit_once('-') {
            Some((prefix, n)) if n.parse::<i64>().is_ok() => {
                sqlx::query_scalar(
                    "SELECT i.id FROM issues i JOIN projects p ON p.id = i.project_id \
                 WHERE p.prefix = ? AND i.key_n = ?",
                )
                .bind(prefix.to_ascii_uppercase())
                .bind(n.parse::<i64>().unwrap_or_default())
                .fetch_optional(&self.pool)
                .await?
            }
            _ => None,
        };
        let itsaplan: Option<String> = sqlx::query_scalar(
            "SELECT issue_id FROM itsaplan_issues WHERE itsaplan_key = ? COLLATE NOCASE",
        )
        .bind(q)
        .fetch_optional(&self.pool)
        .await?;
        match (anvil, itsaplan) {
            (Some(a), Some(b)) if a != b => {
                return Ok(Resolved::Ambiguous(vec![
                    self.issue(&a).await?,
                    self.issue(&b).await?,
                ]));
            }
            (Some(id), _) | (None, Some(id)) => return Ok(Resolved::One(id)),
            (None, None) => {}
        }
        let exact: Option<String> = sqlx::query_scalar("SELECT id FROM issues WHERE id = ?")
            .bind(q)
            .fetch_optional(&self.pool)
            .await?;
        if let Some(id) = exact {
            return Ok(Resolved::One(id));
        }
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM issues WHERE substr(id, 1, length(?1)) = ?1 AND progress != 'drafted' \
             AND archived_ms IS NULL ORDER BY created_ms DESC",
        )
        .bind(q)
        .fetch_all(&self.pool)
        .await?;
        match ids.as_slice() {
            [] => Ok(Resolved::One(q.to_owned())),
            [one] => Ok(Resolved::One(one.clone())),
            many => {
                let mut issues = vec![];
                for id in many {
                    issues.push(self.issue(id).await?);
                }
                Ok(Resolved::Ambiguous(issues))
            }
        }
    }

    /// Every keyed issue's key, by its id.
    pub(super) async fn keys(&self) -> Result<HashMap<String, String>, AppError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT i.id, p.prefix || '-' || i.key_n FROM issues i JOIN projects p ON p.id = i.project_id \
             WHERE i.key_n IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// The folders of keyless issues from before `issues.repo` that are in the repository `path`, read through git:
    /// off the loop, before a link. No issue is made without its `repo`, so none joins these during the read.
    pub(super) async fn keyless_cwds(&self, path: &str) -> Result<Vec<String>, AppError> {
        let all: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT cwd FROM issues WHERE key_n IS NULL AND repo IS NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut here = vec![];
        for cwd in all {
            if repo_key(&cwd).await == path {
                here.push(cwd);
            }
        }
        Ok(here)
    }
}

#[cfg(test)]
mod tests {
    use super::check_prefix;

    #[test]
    fn prefixes_are_upper_case_letters() {
        assert_eq!(check_prefix(" ANVI ").unwrap(), "ANVI");
        for bad in ["", "anvi", "AN-1", "AN1", "ABCDEFGHIJK", "ÄB"] {
            assert!(check_prefix(bad).is_err(), "{bad}");
        }
    }
}
