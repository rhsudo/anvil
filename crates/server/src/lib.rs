pub mod actors;
pub mod ai;
pub mod forgejo;
pub mod ipc;
pub mod itsaplan;
pub mod local;
pub mod otp;
pub mod review;
pub mod rpc;
pub mod startup;
pub mod workbench;

pub mod proto {
    connectrpc::include_generated!();
}

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{Path as UrlPath, Request, ws::WebSocketUpgrade},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use rust_embed::RustEmbed;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};

use actors::{AuthActor, EventBus, SettingsActor};
use otp::{ChildSpec, Flags, Handle, Root, Strategy, Supervisor};
use proto::anvil::v1::{
    AgentServiceExt, AiReviewServiceExt, AuthServiceExt, GoalServiceExt, GuideServiceExt,
    HealthServiceExt, InboxServiceExt, IssueServiceExt, ItsaplanServiceExt, LocalServiceExt,
    PrServiceExt, QueueServiceExt, SettingsServiceExt, TerminalServiceExt, WorkServiceExt,
    WorkbenchServiceExt,
};
use review::pr::PrActor;
use review::queue::QueueActor;

/// A write transaction. `BEGIN IMMEDIATE` takes the write lock up front: a deferred transaction that reads first, then
/// writes, fails at once ("database is locked", SQLITE_BUSY_SNAPSHOT) when another connection committed in between, and
/// the busy timeout doesn't retry it. Waiting for the lock instead is what the timeout does. `Pool::begin` is refused
/// by clippy (`clippy.toml`).
pub async fn begin(
    pool: &SqlitePool,
) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// Opens (creating if needed) the SQLite file and applies migrations.
pub async fn open_db(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            // WAL: a reader never blocks a writer. In the default rollback journal a read held open by one actor made
            // another's write fail "database is locked" (filed_on_itsaplan on CI, 2026-12-10).
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

pub struct Actors {
    pub pool: SqlitePool,
    /// The supervision tree (`otp`); kept here so it runs as long as Anvil does.
    pub root: Arc<Root>,
    pub settings: Handle<SettingsActor>,
    pub auth: Handle<AuthActor>,
    pub bus: Handle<EventBus>,
    pub queue: Handle<QueueActor>,
    pub pr: Handle<PrActor>,
    pub agent: ai::agent::Agent,
    pub guides: ai::guide::Guides,
    pub briefings: ai::briefings::Briefings,
    pub ai_reviews: ai::review::AiReviews,
    pub terminals: local::terminals::Terminals,
    pub issues: local::issues::Issues,
    pub goals: local::goals::Goals,
    pub inbox: local::inbox::Inbox,
    pub session_tools: local::session_tools::SessionTools,
    pub notify: local::notify::Notify,
    pub outbox: itsaplan::mirror::Outbox,
    /// The repositories' code indexes, for the agents' code_search.
    pub code_index: local::code_index::CodeIndex,
    /// The workbench's server, beside the database; started on first use and stopped with Anvil.
    pub workbench: workbench::Workbench,
}

/// Starts the domain actors under the supervision tree. Fails with the reason when a server cannot start.
pub async fn start_actors(pool: SqlitePool, tick_every: Duration) -> Result<Actors, String> {
    start_actors_with(
        pool,
        tick_every,
        review::queue::system_clock(),
        Duration::from_secs(60),
    )
    .await
}

/// The root's restart intensity: Anvil runs for days, so a slow crash loop ends in "failed", not in restarting
/// forever.
pub const ROOT_FLAGS: Flags = Flags {
    strategy: Strategy::RestForOne,
    intensity: 3,
    period: Duration::from_secs(60),
};

/// As `start_actors`, with the queue's clock and sync interval chosen by the caller (tests).
pub async fn start_actors_with(
    pool: SqlitePool,
    tick_every: Duration,
    now: review::queue::Clock,
    sync_every: Duration,
) -> Result<Actors, String> {
    let (bus, settings, auth, queue, pr) = (
        Handle::<EventBus>::new(),
        Handle::<SettingsActor>::new(),
        Handle::<AuthActor>::new(),
        Handle::<QueueActor>::new(),
        Handle::<PrActor>::new(),
    );
    // rest_for_one, in dependency order: everything after the bus publishes on it, and the PR server asks the queue.
    let terminals = local::terminals::Terminals::new(pool.clone())?;
    let board = local::proposals::Board::default();
    let session_tools = local::session_tools::SessionTools::default();
    let ledger = local::ledger::Ledger::default();
    let issues = local::issues::Issues::new(board.clone(), ledger.clone());
    let goals = local::goals::Goals::new(board.clone(), ledger.clone());
    let notify = local::notify::Notify::default();
    let inbox = local::inbox::Inbox::default();
    let outbox = itsaplan::mirror::Outbox::default();
    let code_index = local::code_index::CodeIndex::default();
    // Beside the database, as the workbench's data is.
    let data_dir = pool
        .connect_options()
        .get_filename()
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let agent = ai::agent::Agent::new(ai::agent::PiConfig::new(
        &dirs::data_dir().unwrap_or_default().join("anvil"),
    ));
    let briefings =
        ai::briefings::Briefings::new(pool.clone(), agent.clone(), pr.clone(), queue.clone());
    let ai_reviews =
        ai::review::AiReviews::new(pool.clone(), agent.clone(), pr.clone(), queue.clone());
    let guides = ai::guide::Guides::new(pool.clone(), agent.clone(), pr.clone());
    let runs_sup = Handle::<Supervisor>::new();
    let root = Root::start(
        ROOT_FLAGS,
        vec![
            ChildSpec::worker("event_bus", &bus, tick_every),
            ChildSpec::worker("settings", &settings, pool.clone()),
            ChildSpec::worker("auth", &auth, pool.clone()),
            agent.child_spec(),
            ChildSpec::worker(
                "queue",
                &queue,
                (pool.clone(), bus.clone(), now, sync_every),
            ),
            ChildSpec::worker("pr", &pr, (pool.clone(), queue.clone())),
            // Each run a monitored task of its server; one server's crash leaves the others' runs alone.
            ChildSpec::supervisor(
                "runs_sup",
                &runs_sup,
                Flags {
                    strategy: Strategy::OneForOne,
                    intensity: 3,
                    period: Duration::from_secs(60),
                },
                vec![
                    guides.child_spec(),
                    ai_reviews.child_spec(),
                    briefings.child_spec(),
                ],
            ),
            board.child_spec(),
            terminals.child_spec(),
            issues.child_spec(pool.clone()),
            goals.child_spec(
                pool.clone(),
                terminals.clone(),
                issues.clone(),
                inbox.clone(),
            ),
            session_tools.child_spec(pool.clone(), terminals.cli().clone()),
            inbox.child_spec(pool.clone(), ledger.clone(), terminals.clone()),
            notify.child_spec(
                pool.clone(),
                ledger,
                pr.clone(),
                terminals.clone(),
                goals.clone(),
                issues.clone(),
                sync_every,
            ),
            // Every 5 s in the app (a twelfth of the sync interval), so a waiting write goes soon after itsaplan is back.
            outbox.child_spec(
                itsaplan::Itsaplan::new(pool.clone()),
                issues.clone(),
                sync_every / 12,
            ),
            code_index.child_spec(data_dir.join("code-index")),
        ],
    )
    .await?;
    // The model queue's limit, as Settings left it.
    let (limit, read) = (agent.clone(), pool.clone());
    tokio::spawn(async move {
        match actors::model_calls(&read).await {
            Ok(n) => limit.set_model_calls(n),
            Err(e) => eprintln!("anvil: reading the model-call limit failed: {e:?}"),
        }
    });
    // Review folders a stopped Anvil left behind, with their worktrees (never a running review's).
    std::thread::spawn(|| ai::review::sweep(&std::env::temp_dir()));
    Ok(Actors {
        pool: pool.clone(),
        root: Arc::new(root),
        settings,
        goals,
        inbox,
        terminals,
        issues,
        session_tools,
        notify,
        outbox,
        auth,
        ai_reviews,
        guides,
        briefings,
        pr,
        agent,
        queue,
        bus,
        code_index,
        workbench: workbench::Workbench::new(&data_dir, workbench::default_server()),
    })
}

impl Actors {
    /// Runs pi through `agent` (the running agent with another config, `Agent::with_config`), for chats and guides
    /// alike.
    pub fn set_agent(&mut self, agent: ai::agent::Agent) {
        self.guides = self.guides.with_agent(agent.clone());
        self.briefings = self.briefings.with_agent(agent.clone());
        self.ai_reviews = self.ai_reviews.with_agent(agent.clone());
        self.agent = agent;
    }
}

pub fn app(actors: &Actors) -> Router {
    let connect = connectrpc::Router::new();
    let connect = Arc::new(rpc::Health {
        bus: actors.bus.clone(),
        failed: actors.root.failed(),
    })
    .register(connect);
    let connect = Arc::new(rpc::SettingsSvc {
        actor: actors.settings.clone(),
        queue: actors.queue.clone(),
        agent: actors.agent.clone(),
        session_tools: actors.session_tools.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::AuthSvc {
        actor: actors.auth.clone(),
        queue: actors.queue.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::QueueSvc {
        actor: actors.queue.clone(),
        bus: actors.bus.clone(),
        briefings: actors.briefings.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::AgentSvc {
        agent: actors.agent.clone(),
        pool: actors.pool.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::LocalSvc {
        pool: actors.pool.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::GuideSvc {
        guides: actors.guides.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::AiReviewSvc {
        reviews: actors.ai_reviews.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::PrSvc {
        actor: actors.pr.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::TerminalSvc {
        terminals: actors.terminals.clone(),
        issues: actors.issues.clone(),
        goals: actors.goals.clone(),
        inbox: actors.inbox.clone(),
        pool: actors.pool.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::GoalSvc {
        goals: actors.goals.clone(),
        inbox: actors.inbox.clone(),
        notify: actors.notify.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::ItsaplanSvc {
        itsaplan: itsaplan::Itsaplan::new(actors.pool.clone()),
        issues: actors.issues.clone(),
        deciding: Default::default(),
    })
    .register(connect);
    let connect = Arc::new(rpc::InboxSvc {
        inbox: actors.inbox.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::WorkSvc {
        goals: actors.goals.clone(),
        inbox: actors.inbox.clone(),
        issues: actors.issues.clone(),
        terminals: actors.terminals.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::IssueSvc {
        issues: actors.issues.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::WorkbenchSvc {
        workbench: actors.workbench.clone(),
    })
    .register(connect);
    let sessions = actors.terminals.clone();
    let workbench = actors.workbench.clone();
    let resources = actors.workbench.clone();
    Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .nest_service("/api", connect.into_axum_service())
        .route(
            "/terminal/{id}",
            get(
                move |UrlPath(id): UrlPath<String>, headers: HeaderMap, ws: WebSocketUpgrade| {
                    local::terminals::socket(sessions.clone(), id, headers, ws)
                },
            ),
        )
        .route(
            "/workbench/resource",
            get(move |uri: Uri, headers: HeaderMap| {
                let resources = resources.clone();
                async move {
                    workbench::resource(resources, uri.query().unwrap_or_default(), headers).await
                }
            }),
        )
        .route(
            "/workbench/socket",
            get(move |uri: Uri, headers: HeaderMap, ws: WebSocketUpgrade| {
                workbench::relay(
                    workbench.clone(),
                    uri.query().unwrap_or_default().to_owned(),
                    headers,
                    ws,
                )
            }),
        )
        .fallback(ui)
        .layer(middleware::from_fn(loopback_only))
}

/// The workbench's webview host (docs/decisions.md, "Workbench on loopback HTTP"): the UI build's static assets only,
/// among them VS Code's webview host (`index.html`, `fake.html`, its service worker), on a second loopback port. A
/// webview (Markdown Preview, an extension's page) runs an extension's content, so it gets another origin than Anvil's
/// pages; the same host, so WebKit still renders it. No API, no WebSocket, no data: only files that ship with Anvil.
pub fn webview_host() -> Router {
    Router::new()
        .route(
            "/_app/immutable/assets/{file}",
            get(|UrlPath(file): UrlPath<String>| async move {
                let path = format!("_app/immutable/assets/{file}");
                match ui_file(&path) {
                    Some(data) => {
                        let mime = mime_guess::from_path(&path).first_or_octet_stream();
                        ([(header::CONTENT_TYPE, mime.as_ref().to_owned())], data).into_response()
                    }
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }),
        )
        .layer(middleware::from_fn(loopback_only))
}

/// The webview host, started the first time a workbench asks for it.
#[derive(Default)]
pub struct WebviewHost(tokio::sync::OnceCell<String>);

impl WebviewHost {
    /// Its origin, starting it if it is not running.
    pub async fn origin(&self) -> std::io::Result<String> {
        self.0.get_or_try_init(start_webview_host).await.cloned()
    }
}

/// Starts `webview_host` on a free loopback port; its origin (`http://127.0.0.1:<port>`).
pub async fn start_webview_host() -> std::io::Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, webview_host()).await {
            eprintln!("anvil: the webview host stopped: {e}");
        }
    });
    Ok(origin)
}

/// Serves Anvil (`app`) on `addr`, or on any free loopback port when that one is taken; its origin. The app's way to
/// give the workbench an `http` origin. A fixed port when it can: the workbench keeps its open editors per origin.
pub async fn serve_loopback(actors: &Actors, addr: &str) -> std::io::Result<String> {
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            tokio::net::TcpListener::bind("127.0.0.1:0").await?
        }
        bound => bound?,
    };
    let origin = format!("http://{}", listener.local_addr()?);
    let app = app(actors);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            eprintln!("anvil: the loopback server stopped: {e}");
        }
    });
    Ok(origin)
}

/// Refuses requests whose `Host` is not a loopback name, so a DNS-rebinding page cannot reach the API.
async fn loopback_only(request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    // Strip the port; IPv6 hosts arrive bracketed ("[::1]:7878").
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    if matches!(name, "localhost" | "127.0.0.1" | "::1") {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "Anvil only answers on localhost").into_response()
    }
}

#[derive(RustEmbed)]
#[folder = "../../ui/build"]
#[allow_missing = true]
struct Ui;

/// Serves the Svelte build; unknown paths get index.html so every screen has a URL. No other site may frame a page:
/// a framed page is Anvil's own origin, so it would pass the Origin checks (the workbench would open any folder). The
/// app's window (`tauri://localhost`, or the dev server in a debug build) frames the workbench from here.
async fn ui(uri: Uri) -> impl IntoResponse {
    const FRAMED_BY: &str = if cfg!(debug_assertions) {
        "frame-ancestors 'self' tauri://localhost http://localhost:5173"
    } else {
        "frame-ancestors 'self' tauri://localhost"
    };
    ([(header::CONTENT_SECURITY_POLICY, FRAMED_BY)], page(uri))
}

/// A file of the UI build: the embedded one (`ui/build` at compile time), or, in a debug build with ANVIL_BUILD_OUT
/// set, the one built there: a verifier's Playwright run may not write ui/build and builds into its temp folder
/// (cli_dirs.rs). Every UI file Anvil serves (its pages and the webview host's assets) comes from here, so both serve
/// one build. A path that is empty or climbs out of the build is none.
fn ui_file(path: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    if path.is_empty() || path.split('/').any(|s| s == "..") {
        return None;
    }
    if cfg!(debug_assertions)
        && let Some(out) = std::env::var_os("ANVIL_BUILD_OUT")
    {
        return std::fs::read(std::path::Path::new(&out).join("ui").join(path))
            .ok()
            .map(std::borrow::Cow::Owned);
    }
    Ui::get(path).map(|f| f.data)
}

fn page(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (path, data) = match ui_file(path) {
        Some(d) => (path, d),
        None => match ui_file("index.html") {
            Some(d) => ("index.html", d),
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
    ([(header::CONTENT_TYPE, mime.as_ref().to_owned())], data).into_response()
}

#[cfg(test)]
mod tests {
    /// A verifier's UI comes from its ANVIL_BUILD_OUT, never from a path that climbs out of it: Anvil's pages and the
    /// webview host's assets alike, so both serve one build.
    #[tokio::test]
    async fn a_verifier_build_is_served_from_its_temp_folder() {
        use axum::body::to_bytes;
        let out = tempfile::tempdir().unwrap();
        std::fs::create_dir(out.path().join("ui")).unwrap();
        std::fs::write(out.path().join("ui/index.html"), "index").unwrap();
        std::fs::write(out.path().join("ui/app.js"), "app").unwrap();
        std::fs::create_dir_all(out.path().join("ui/_app/immutable/assets")).unwrap();
        std::fs::write(out.path().join("ui/_app/immutable/assets/index.css"), "css").unwrap();
        std::fs::write(out.path().join("secret"), "secret").unwrap();
        // SAFETY: no other test reads ANVIL_BUILD_OUT.
        unsafe { std::env::set_var("ANVIL_BUILD_OUT", out.path()) };
        let body = |uri: &'static str| async move {
            let r = super::page(axum::http::Uri::from_static(uri));
            String::from_utf8(to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap()
        };
        assert_eq!(body("/app.js").await, "app");
        assert_eq!(body("/goals").await, "index");
        assert_eq!(body("/../secret").await, "index");
        let webview = |uri: &'static str| async move {
            use tower::ServiceExt;
            let request = axum::http::Request::get(uri)
                .header(axum::http::header::HOST, "127.0.0.1")
                .body(axum::body::Body::empty())
                .unwrap();
            let r = super::webview_host().oneshot(request).await.unwrap();
            let status = r.status();
            (
                status,
                String::from_utf8(to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec())
                    .unwrap(),
            )
        };
        assert_eq!(webview("/_app/immutable/assets/index.css").await.1, "css");
        assert_eq!(
            webview("/_app/immutable/assets/missing.css").await.0,
            axum::http::StatusCode::NOT_FOUND
        );
        unsafe { std::env::remove_var("ANVIL_BUILD_OUT") };
    }

    /// A transaction that read, then writes after another connection wrote meanwhile: `begin` makes the other wait
    /// for it, where a deferred one failed "database is locked" (EndGoal on CI, 2026-12-12).
    #[tokio::test]
    async fn a_write_transaction_that_read_first_still_writes_when_another_writes_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let pool = super::open_db(&dir.path().join("anvil.db")).await.unwrap();
        sqlx::query("CREATE TABLE t (x INTEGER)")
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = super::begin(&pool).await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM t")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let other = tokio::spawn({
            let pool = pool.clone();
            async move { sqlx::query("INSERT INTO t VALUES (2)").execute(&pool).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&mut *tx)
            .await
            .expect("the transaction that read first can still write");
        tx.commit().await.unwrap();
        other
            .await
            .unwrap()
            .expect("the other write waited, then went in");
        let after: i64 = sqlx::query_scalar("SELECT count(*) FROM t")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((n, after), (0, 2));
    }

    #[tokio::test]
    async fn the_database_is_in_wal_mode() {
        let dir = tempfile::tempdir().unwrap();
        let pool = super::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mode, "wal");
    }
}
