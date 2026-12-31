//! The added repositories (`local_repos`): their one owner. It keeps nothing but the table: each is asked of Git when
//! it is read.

use std::path::Path;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::watch;

use super::{expand_home, main_checkout, now_ms};
use crate::actors::AppError;
use crate::otp::{CallError, ChildSpec, Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};

/// A cheap handle to the `repos` server.
#[derive(Clone)]
pub struct Repos {
    server: Handle<ReposServer>,
    /// Outlives the server's restarts, so its watchers do too.
    changed: Arc<watch::Sender<()>>,
}

impl Default for Repos {
    fn default() -> Self {
        Self {
            server: Handle::new(),
            changed: Arc::new(watch::Sender::new(())),
        }
    }
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The repositories are unavailable: {e}"))
}

impl Repos {
    pub fn child_spec(&self, pool: SqlitePool) -> ChildSpec {
        ChildSpec::worker("repos", &self.server, (pool, self.changed.clone()))
    }

    /// Moves after a repository is added or removed: a watcher asks for the list again.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Adds the repository `path` is in: its main checkout, returned.
    pub(crate) async fn add(&self, path: &str) -> Result<String, AppError> {
        let path = &expand_home(path, dirs::home_dir().as_deref());
        if !Path::new(path).is_absolute() || !Path::new(path).is_dir() {
            return Err(AppError::Invalid(format!("{path} is not a folder.")));
        }
        // A linked worktree adds its main checkout: the repository, with every worktree.
        let main = main_checkout(path).await?;
        self.server.send(Add(main.clone())).await.map_err(down)??;
        Ok(main)
    }

    pub(crate) async fn remove(&self, path: &str) -> Result<(), AppError> {
        self.server
            .send(Remove(path.to_owned()))
            .await
            .map_err(down)?
    }

    /// The added repositories' folders, sorted.
    pub(crate) async fn list(&self) -> Result<Vec<String>, AppError> {
        self.server.send(List).await.map_err(down)?
    }

    /// The added repository `folder` is in; empty when none is, or it is gone or not in Git.
    pub(crate) async fn of_folder(&self, folder: &str) -> Result<String, AppError> {
        if !Path::new(folder).is_dir() {
            return Ok(String::new());
        }
        let Ok(main) = main_checkout(folder).await else {
            return Ok(String::new());
        };
        Ok(match self.list().await?.contains(&main) {
            true => main,
            false => String::new(),
        })
    }
}

/// A main checkout's folder.
pub struct Add(String);
pub struct Remove(String);
pub struct List;

crate::requests!(ReposServer, Call {
    // Infinity: SQLite's wait for its lock bounds each, and a call may queue behind others that wait for it.
    Add => Result<(), AppError>, timeout = INFINITY;
    Remove => Result<(), AppError>, timeout = INFINITY;
    List => Result<Vec<String>, AppError>, timeout = INFINITY;
});
crate::casts!(ReposServer, Cast {});

pub struct ReposServer {
    pool: SqlitePool,
    changed: Arc<watch::Sender<()>>,
}

impl GenServer for ReposServer {
    type Args = (SqlitePool, Arc<watch::Sender<()>>);
    type Call = Call;
    type Cast = Cast;
    type Info = ();

    async fn init((pool, changed): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self { pool, changed })
    }
}

impl ReposServer {
    /// Tells the watchers when a write changed a row.
    fn wrote(
        &self,
        done: Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error>,
    ) -> Result<(), AppError> {
        if done?.rows_affected() > 0 {
            self.changed.send_replace(());
        }
        Ok(())
    }
}

impl HandleCall<Add> for ReposServer {
    async fn handle_call(&mut self, Add(path): Add, _: &Ctx<Self>) -> Reply<Self, Add> {
        let done = sqlx::query("INSERT OR IGNORE INTO local_repos (path, added_ms) VALUES (?, ?)")
            .bind(path)
            .bind(now_ms())
            .execute(&self.pool)
            .await;
        Reply::now(self.wrote(done))
    }
}

impl HandleCall<Remove> for ReposServer {
    async fn handle_call(&mut self, Remove(path): Remove, _: &Ctx<Self>) -> Reply<Self, Remove> {
        let done = sqlx::query("DELETE FROM local_repos WHERE path = ?")
            .bind(path)
            .execute(&self.pool)
            .await;
        Reply::now(self.wrote(done))
    }
}

impl HandleCall<List> for ReposServer {
    async fn handle_call(&mut self, _: List, _: &Ctx<Self>) -> Reply<Self, List> {
        Reply::now(
            sqlx::query_scalar("SELECT path FROM local_repos ORDER BY path")
                .fetch_all(&self.pool)
                .await
                .map_err(AppError::from),
        )
    }
}
