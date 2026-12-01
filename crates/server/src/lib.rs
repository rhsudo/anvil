pub mod actors;
pub mod services;

pub mod proto {
    connectrpc::include_generated!();
}

use std::{path::Path, sync::Arc, time::Duration};

use actix::{Actor, Addr};
use axum::{
    Router,
    http::{StatusCode, Uri, header},
    response::IntoResponse,
    routing::get,
};
use rust_embed::RustEmbed;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};

use actors::{EventBus, SettingsActor};
use proto::anvil::v1::{HealthServiceExt, SettingsServiceExt};

/// Opens (creating if needed) the SQLite file and applies migrations.
pub async fn open_db(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

pub struct Actors {
    pub settings: Addr<SettingsActor>,
    pub bus: Addr<EventBus>,
}

/// Starts the domain actors. Must run inside an actix `System`.
pub fn start_actors(pool: SqlitePool, tick_every: Duration) -> Actors {
    Actors {
        settings: SettingsActor { pool }.start(),
        bus: EventBus::new(tick_every).start(),
    }
}

pub fn app(actors: &Actors) -> Router {
    let connect = connectrpc::Router::new();
    let connect = Arc::new(services::Health {
        bus: actors.bus.clone(),
    })
    .register(connect);
    let connect = Arc::new(services::SettingsSvc {
        actor: actors.settings.clone(),
    })
    .register(connect);
    Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .nest_service("/api", connect.into_axum_service())
        .fallback(ui)
}

#[derive(RustEmbed)]
#[folder = "../../ui/build"]
#[allow_missing = true]
struct Ui;

/// Serves the Svelte build; unknown paths get index.html so every screen has a URL.
async fn ui(uri: Uri) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');
    let (path, file) = match Ui::get(path) {
        Some(f) => (path, f),
        None => match Ui::get("index.html") {
            Some(f) => ("index.html", f),
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    "UI not built: run `npm run build` in ui/",
                )
                    .into_response();
            }
        },
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    (
        [(header::CONTENT_TYPE, mime.as_ref().to_owned())],
        file.data,
    )
        .into_response()
}
