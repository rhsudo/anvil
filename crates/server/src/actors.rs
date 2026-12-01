//! Domain state lives in actors. Handlers only send messages.

use std::time::Duration;

use actix::prelude::*;
use sqlx::SqlitePool;
use tokio::sync::mpsc;

use crate::proto::anvil::v1::Settings;

const FORGEJO_BASE_URL: &str = "forgejo_base_url";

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
#[rtype(result = "Result<Settings, sqlx::Error>")]
pub struct UpdateSettings(pub Settings);

async fn load(pool: &SqlitePool) -> Result<Settings, sqlx::Error> {
    let url: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(FORGEJO_BASE_URL)
        .fetch_optional(pool)
        .await?;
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
    type Result = ResponseFuture<Result<Settings, sqlx::Error>>;

    fn handle(&mut self, UpdateSettings(s): UpdateSettings, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move {
            sqlx::query(
                "INSERT INTO settings (key, value) VALUES (?, ?) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(FORGEJO_BASE_URL)
            .bind(&s.forgejo_base_url)
            .execute(&pool)
            .await?;
            load(&pool).await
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
