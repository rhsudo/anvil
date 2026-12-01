//! Domain state lives in actors. Handlers only send messages.

use std::time::Duration;

use actix::prelude::*;
use sqlx::SqlitePool;
use tokio::sync::mpsc;

use anvil_core::host_access::{HostFailure, access_message};

use crate::host::{self, Secret};
use crate::proto::anvil::v1::{AuthStatus, Settings};

const FORGEJO_BASE_URL: &str = "forgejo_base_url";
const FORGEJO_TOKEN: &str = "forgejo_token";

/// Why an actor refused a request. Controllers map each kind to a ConnectRPC code.
#[derive(Debug)]
pub enum AppError {
    Invalid(String),
    Precondition(String),
    /// The message for this context, and the failure behind it.
    Host(String, HostFailure),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

async fn get(pool: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
}

async fn put(pool: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await
    .map(drop)
}

/// Owns settings persistence.
pub struct SettingsActor {
    pub pool: SqlitePool,
}

impl Actor for SettingsActor {
    type Context = Context<Self>;
}

#[derive(Message)]
#[rtype(result = "Result<Settings, sqlx::Error>")]
pub struct GetSettings;

#[derive(Message)]
#[rtype(result = "Result<Settings, AppError>")]
pub struct UpdateSettings(pub Settings);

/// Reads only the settings the UI may see; the token row is never loaded here.
async fn load(pool: &SqlitePool) -> Result<Settings, sqlx::Error> {
    let url = get(pool, FORGEJO_BASE_URL).await?;
    Ok(Settings {
        forgejo_base_url: url.unwrap_or_default(),
        ..Default::default()
    })
}

impl Handler<GetSettings> for SettingsActor {
    type Result = ResponseFuture<Result<Settings, sqlx::Error>>;

    fn handle(&mut self, _: GetSettings, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move { load(&pool).await })
    }
}

impl Handler<UpdateSettings> for SettingsActor {
    type Result = ResponseFuture<Result<Settings, AppError>>;

    fn handle(&mut self, UpdateSettings(s): UpdateSettings, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move {
            // Empty clears the setting; anything else must be an http(s) URL.
            let url = match s.forgejo_base_url.trim() {
                "" => String::new(),
                raw => host::base_url(raw).map_err(AppError::Invalid)?,
            };
            let mut tx = pool.begin().await?;
            let old: Option<String> =
                sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
                    .bind(FORGEJO_BASE_URL)
                    .fetch_optional(&mut *tx)
                    .await?;
            sqlx::query(
                "INSERT INTO settings (key, value) VALUES (?, ?) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(FORGEJO_BASE_URL)
            .bind(&url)
            .execute(&mut *tx)
            .await?;
            // A token belongs to the host that issued it: never send it to a different one.
            if old.as_deref().unwrap_or_default() != url {
                sqlx::query("DELETE FROM settings WHERE key = ?")
                    .bind(FORGEJO_TOKEN)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(load(&pool).await?)
        })
    }
}

/// Owns the Forgejo token: stores it only after Forgejo accepts it, and never hands it out.
pub struct AuthActor {
    pub pool: SqlitePool,
}

impl Actor for AuthActor {
    type Context = Context<Self>;
}

#[derive(Message)]
#[rtype(result = "Result<AuthStatus, AppError>")]
pub struct GetAuth;

#[derive(Message)]
#[rtype(result = "Result<AuthStatus, AppError>")]
pub struct SetToken(pub Secret);

#[derive(Message)]
#[rtype(result = "Result<AuthStatus, AppError>")]
pub struct ClearToken;

async fn base(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    Ok(get(pool, FORGEJO_BASE_URL).await?.filter(|u| !u.is_empty()))
}

/// Sign-in calls only `/user` and `/version`: a 404 there means the base URL is wrong, not that a PR is missing.
fn auth_message(f: &HostFailure) -> String {
    match f {
        HostFailure::NotFound => "No Forgejo API at this base URL. Check the URL; Anvil cannot reach an instance served under a sub-path.".into(),
        f => access_message(f, None),
    }
}

async fn probe(base: &str, token: &Secret) -> Result<AuthStatus, HostFailure> {
    let who = host::whoami(&host::client(base, token)?).await?;
    Ok(AuthStatus {
        has_token: true,
        login: who.login,
        forgejo_version: who.version,
        ..Default::default()
    })
}

impl Handler<GetAuth> for AuthActor {
    type Result = ResponseFuture<Result<AuthStatus, AppError>>;

    fn handle(&mut self, _: GetAuth, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move {
            let Some(token) = get(&pool, FORGEJO_TOKEN).await?.map(Secret) else {
                return Ok(AuthStatus::default());
            };
            let problem = match base(&pool).await? {
                None => "Set the Forgejo base URL to use the stored token.".to_owned(),
                Some(url) => match probe(&url, &token).await {
                    Ok(status) => return Ok(status),
                    Err(f) => auth_message(&f),
                },
            };
            Ok(AuthStatus {
                has_token: true,
                problem,
                ..Default::default()
            })
        })
    }
}

impl Handler<SetToken> for AuthActor {
    type Result = ResponseFuture<Result<AuthStatus, AppError>>;

    fn handle(&mut self, SetToken(token): SetToken, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move {
            let token = Secret(token.0.trim().to_owned());
            if token.0.is_empty() {
                return Err(AppError::Invalid("Enter an access token.".into()));
            }
            let Some(url) = base(&pool).await? else {
                return Err(AppError::Precondition(
                    "Set the Forgejo base URL before entering a token.".into(),
                ));
            };
            let status = probe(&url, &token)
                .await
                .map_err(|f| AppError::Host(auth_message(&f), f))?;
            put(&pool, FORGEJO_TOKEN, &token.0).await?;
            Ok(status)
        })
    }
}

impl Handler<ClearToken> for AuthActor {
    type Result = ResponseFuture<Result<AuthStatus, AppError>>;

    fn handle(&mut self, _: ClearToken, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move {
            sqlx::query("DELETE FROM settings WHERE key = ?")
                .bind(FORGEJO_TOKEN)
                .execute(&pool)
                .await?;
            Ok(AuthStatus::default())
        })
    }
}

/// Events pushed to the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Tick(u64),
}

/// Fans domain events out to every open stream.
pub struct EventBus {
    tick_every: Duration,
    tick: u64,
    subscribers: Vec<mpsc::UnboundedSender<Event>>,
}

impl EventBus {
    pub fn new(tick_every: Duration) -> Self {
        Self {
            tick_every,
            tick: 0,
            subscribers: Vec::new(),
        }
    }

    fn broadcast(&mut self, event: Event) {
        // A send fails only when the stream was dropped: forget that subscriber.
        self.subscribers.retain(|s| s.send(event.clone()).is_ok());
    }
}

impl Actor for EventBus {
    type Context = Context<Self>;

    fn started(&mut self, ctx: &mut Context<Self>) {
        ctx.run_interval(self.tick_every, |bus, _| {
            bus.tick += 1;
            bus.broadcast(Event::Tick(bus.tick));
        });
    }
}

#[derive(Message)]
#[rtype(result = "mpsc::UnboundedReceiver<Event>")]
pub struct Subscribe;

impl Handler<Subscribe> for EventBus {
    type Result = MessageResult<Subscribe>;

    fn handle(&mut self, _: Subscribe, _: &mut Context<Self>) -> Self::Result {
        let (tx, rx) = mpsc::unbounded_channel();
        self.subscribers.push(tx);
        MessageResult(rx)
    }
}
