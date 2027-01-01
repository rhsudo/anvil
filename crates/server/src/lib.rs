// `briefings::Work` holds the Overview report's owners: the lib test's `Send` proofs nest past the default 128.
#![recursion_limit = "256"]

pub mod access;
pub mod actors;
pub mod ai;
pub mod flags;
pub mod forge;
pub mod forgejo;
pub mod ipc;
pub mod local;
pub mod otp;
pub mod push;
pub mod review;
pub mod rpc;
pub mod search;
pub mod startup;
pub mod state_file;
pub mod stream;
pub mod workbench;

pub mod proto {
    connectrpc::include_generated!();
}

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{Path as UrlPath, Request},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{MethodRouter, get},
};
use rust_embed::RustEmbed;
use sqlx::{
    Connection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqliteSynchronous},
};

use actors::{AuthActor, EventBus, SettingsActor};
use otp::{ChildSpec, Flags, Handle, Root, Strategy, Supervisor};
use proto::anvil::v1::{
    AccessServiceExt, AgentServiceExt, AiReviewServiceExt, AuthServiceExt, FilesServiceExt,
    GoalServiceExt, GuideServiceExt, HealthServiceExt, InboxServiceExt, IssueServiceExt,
    LocalServiceExt, OverviewServiceExt, PairServiceExt, PrServiceExt, PushServiceExt,
    QueueServiceExt, SearchServiceExt, SettingsServiceExt, TerminalServiceExt, WorkServiceExt,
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
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        // WAL: a reader never blocks a writer. In the default rollback journal a read held open by one actor made
        // another's write fail "database is locked" (filed_on_itsaplan on CI, 2026-12-10).
        .journal_mode(SqliteJournalMode::Wal)
        // On every connection these options open, so the whole pool: a commit doesn't wait for the disk with the write
        // lock held, where a slow sync failed every other write (docs/decisions.md, "A commit doesn't wait for the disk").
        .synchronous(SqliteSynchronous::Normal);
    // Migrations run with foreign keys off: a migration that rebuilds a parent table (0065 rebuilds `goals`) drops
    // it, and with them on `DROP TABLE` deletes every row first, cascading to its children
    // (https://www.sqlite.org/lang_droptable.html). sqlx-sqlite runs each migration in a transaction, where
    // `PRAGMA foreign_keys` does nothing, so the connection itself is opened with them off.
    let mut conn = SqliteConnection::connect_with(&options.clone().foreign_keys(false)).await?;
    sqlx::migrate!("./migrations").run(&mut conn).await?;
    // With them off nothing checked the references the migrations left: a broken one fails startup, with its rows.
    let broken: Vec<(String, Option<i64>, String, i64)> =
        sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut conn)
            .await?;
    conn.close().await?;
    if !broken.is_empty() {
        return Err(sqlx::Error::Protocol(format!(
            "the migrations left broken references (table, rowid, parent, key): {broken:?}"
        )));
    }
    SqlitePool::connect_with(options).await
}

pub struct Actors {
    pub pool: SqlitePool,
    /// The supervision tree (`otp`); kept here so it runs as long as Anvil does.
    pub root: Arc<Root>,
    pub settings: Handle<SettingsActor>,
    /// The feature flags, pushed by the settings actor. Clone the value once per request, run or round: a snapshot.
    pub flags: tokio::sync::watch::Receiver<flags::Flags>,
    /// Resolves a repository to its forges.
    pub forges: Handle<forge::Forges>,
    pub auth: Handle<AuthActor>,
    /// Who may use Anvil over HTTP: the one owner of the sign-ins.
    pub access: Handle<access::Access>,
    pub bus: Handle<EventBus>,
    pub queue: Handle<QueueActor>,
    pub pr: Handle<PrActor>,
    /// Built-in web search: the one owner of its cache and engine health.
    pub search: Handle<search::actor::SearchActor>,
    /// Pair programmer: the one owner of its turns, archive and per-repository conversations.
    pub pair: ai::pair::Pair,
    pub agent: ai::agent::Agent,
    pub guides: ai::guide::Guides,
    pub briefings: ai::briefings::Briefings,
    pub ai_reviews: ai::review::AiReviews,
    pub terminals: local::terminals::Terminals,
    pub issues: local::issues::Issues,
    pub goals: local::goals::Goals,
    /// Local checks: the one owner of their runs and jobs.
    pub local_checks: Handle<local::checks::LocalChecks>,
    /// Local PRs: the one owner of their tables.
    pub local_prs: Handle<local::prs::LocalPrs>,
    pub inbox: local::inbox::Inbox,
    pub session_tools: local::session_tools::SessionTools,
    pub notify: local::notify::Notify,
    /// Notifications: the one owner of the browsers that get them and of what was sent.
    pub push: push::Push,
    /// The Overview dashboard's numbers, asked of each owner.
    pub stats: local::stats::Stats,
    /// The added repositories: the one owner of their table.
    pub repos: local::repos::Repos,
    /// The repositories' code indexes, for the agents' code_search.
    pub code_index: local::code_index::CodeIndex,
    pub files: local::files::Files,
    /// The token the workbench's chat reads Anvil with: its one owner.
    pub editor: Handle<workbench::editor::Editor>,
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
    start_actors_with_engines(
        pool,
        tick_every,
        now,
        sync_every,
        Arc::new(search::engines::HttpEngines::new()),
    )
    .await
}

/// As `start_actors_with`, with the search engine set chosen by the caller (tests inject fake engines and never reach
/// the internet).
pub async fn start_actors_with_engines(
    pool: SqlitePool,
    tick_every: Duration,
    now: review::queue::Clock,
    sync_every: Duration,
    engines: Arc<dyn search::engines::EngineSet>,
) -> Result<Actors, String> {
    start_actors_with_search(
        pool,
        tick_every,
        now,
        sync_every,
        engines,
        Arc::new(search::fetch::HttpFetch::new()),
    )
    .await
}

/// As `start_actors_with_engines`, with the guarded fetch transport chosen by the caller (tests inject a fake
/// fetcher and never reach the internet).
pub async fn start_actors_with_search(
    pool: SqlitePool,
    tick_every: Duration,
    now: review::queue::Clock,
    sync_every: Duration,
    engines: Arc<dyn search::engines::EngineSet>,
    fetcher: Arc<dyn search::fetch::Fetcher>,
) -> Result<Actors, String> {
    start_actors_with_push(
        pool,
        tick_every,
        now,
        sync_every,
        engines,
        fetcher,
        push::Setup::default(),
    )
    .await
}

/// As `start_actors_with_search`, with the way to the push services chosen by the caller (tests stand in for them).
pub async fn start_actors_with_push(
    pool: SqlitePool,
    tick_every: Duration,
    now: review::queue::Clock,
    sync_every: Duration,
    engines: Arc<dyn search::engines::EngineSet>,
    fetcher: Arc<dyn search::fetch::Fetcher>,
    pushes: push::Setup,
) -> Result<Actors, String> {
    let (bus, settings, forges, auth, queue, pr) = (
        Handle::<EventBus>::new(),
        Handle::<SettingsActor>::new(),
        Handle::<forge::Forges>::new(),
        Handle::<AuthActor>::new(),
        Handle::<QueueActor>::new(),
        Handle::<PrActor>::new(),
    );
    let search_actor = Handle::<search::actor::SearchActor>::new();
    let access = Handle::<access::Access>::new();
    let editor = Handle::<workbench::editor::Editor>::new();
    // The mode as stored, before any server starts: the supervisor's first tick already sees Quiet mode.
    let mode = actors::mode(&pool).await.map_err(|e| format!("{e:?}"))?;
    let (mode_tx, mode_rx) = tokio::sync::watch::channel(mode);
    let flags = actors::flags(&pool).await.map_err(|e| format!("{e:?}"))?;
    let (flags_tx, flags_rx) = tokio::sync::watch::channel(flags);
    // rest_for_one, in dependency order: everything after the bus publishes on it, and the PR server asks the queue.
    let terminals = local::terminals::Terminals::new(pool.clone())?
        .with_mode(mode_rx.clone())
        .with_clock(now.clone());
    let board = local::proposals::Board::default();
    let session_tools = local::session_tools::SessionTools::default();
    let ledger = local::ledger::Ledger::default();
    let issues = local::issues::Issues::new(board.clone(), ledger.clone());
    let goals = local::goals::Goals::new(board.clone(), ledger.clone());
    let local_prs = Handle::<local::prs::LocalPrs>::new();
    let local_checks = Handle::<local::checks::LocalChecks>::new();
    let notify = local::notify::Notify::default()
        .with_forges(forges.clone())
        .with_local_prs(local_prs.clone());
    let inbox = local::inbox::Inbox::default().with_forges(forges.clone());
    let code_index = local::code_index::CodeIndex::default();
    let repos = local::repos::Repos::default();
    let files = local::files::Files::new(repos.clone());
    let stats = local::stats::Stats::default();
    // Beside the database, as the workbench's data is.
    let data_dir = pool
        .connect_options()
        .get_filename()
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let agent = ai::agent::Agent::new(ai::agent::PiConfig::new(
        &dirs::data_dir().unwrap_or_default().join("anvil"),
    ))
    .with_mode(mode_rx);
    let briefings =
        ai::briefings::Briefings::new(pool.clone(), agent.clone(), pr.clone(), queue.clone())
            .with_local(ai::overview_report::Local {
                stats: stats.clone(),
                issues: issues.clone(),
                goals: goals.clone(),
                inbox: inbox.clone(),
                terminals: terminals.clone(),
            });
    let ai_reviews = ai::review::AiReviews::new(
        pool.clone(),
        repos.clone(),
        agent.clone(),
        pr.clone(),
        queue.clone(),
        forges.clone(),
    );
    let guides = ai::guide::Guides::new(pool.clone(), agent.clone(), pr.clone());
    let pair = ai::pair::Pair::new();
    let push = push::Push::new(
        push::Owners {
            pool: pool.clone(),
            access: access.clone(),
            inbox: inbox.clone(),
            issues: issues.clone(),
            goals: goals.clone(),
            terminals: terminals.clone(),
            now: now.clone(),
        },
        pushes,
    );
    let runs_sup = Handle::<Supervisor>::new();
    let root = Root::start(
        ROOT_FLAGS,
        vec![
            // First, so no other server's crash restarts it: the pane's sign-ins are in memory only.
            ChildSpec::worker(
                "access",
                &access,
                (pool.clone(), now.clone(), Default::default()),
            ),
            // As the sign-ins: a crash elsewhere must not end an open workbench's token.
            ChildSpec::worker("editor", &editor, ()),
            ChildSpec::worker("event_bus", &bus, tick_every),
            ChildSpec::worker(
                "settings",
                &settings,
                (pool.clone(), mode_tx, flags_tx, ledger.clone()),
            ),
            // Local PRs start later: the forges hold their handle, made above.
            ChildSpec::worker(
                "forges",
                &forges,
                (
                    settings.clone(),
                    local_prs.clone(),
                    local_checks.clone(),
                    repos.clone(),
                ),
            ),
            ChildSpec::worker("auth", &auth, settings.clone()),
            // Built-in web search: cache and engine health in one server; engine work runs off its loop.
            ChildSpec::worker("search", &search_actor, (engines, fetcher, now.clone())),
            // Before the PR server and the AI runs, which ask it.
            repos.child_spec(pool.clone()),
            // Before Local PRs, whose merge gate asks it. It posts to the inbox, which starts later, only off the loop.
            ChildSpec::worker(
                "local_checks",
                &local_checks,
                (pool.clone(), inbox.clone(), data_dir.clone()),
            ),
            // Before the queue, whose first sync reads it. It holds the queue's, Goals', Issues' and the PR watcher's
            // handles, made above, and calls them only on a change, a create or a merge, once they run.
            ChildSpec::worker(
                "local_prs",
                &local_prs,
                (
                    pool.clone(),
                    goals.clone(),
                    queue.clone(),
                    local_checks.clone(),
                    issues.clone(),
                    notify.clone(),
                ),
            ),
            agent.child_spec(),
            ChildSpec::worker(
                "queue",
                &queue,
                (
                    pool.clone(),
                    bus.clone(),
                    forges.clone(),
                    now.clone(),
                    sync_every,
                ),
            ),
            ChildSpec::worker(
                "pr",
                &pr,
                (
                    pool.clone(),
                    queue.clone(),
                    forges.clone(),
                    goals.clone(),
                    // It calls the servers that start later only off the loop, for a reader's request.
                    review::fix_check::Fixer::new(
                        pool.clone(),
                        repos.clone(),
                        forges.clone(),
                        goals.clone(),
                        terminals.clone(),
                        inbox.clone(),
                        data_dir.clone(),
                    ),
                ),
            ),
            // Pair reads Settings and calls Search and Agent, all started above; its writes go only through itself.
            pair.child_spec(ai::pair::Args {
                pool: pool.clone(),
                settings: settings.clone(),
                search: search_actor.clone(),
                agent: agent.clone(),
            }),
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
            terminals.child_spec(goals.clone()),
            issues.child_spec(pool.clone(), forges.clone(), goals.clone()),
            goals.child_spec(
                pool.clone(),
                terminals.clone(),
                issues.clone(),
                inbox.clone(),
                forges.clone(),
                queue.clone(),
                now.clone(),
                settings.clone(),
                local_checks.clone(),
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
                inbox.clone(),
                sync_every,
                local::notify::UNSENT_LIMIT,
            ),
            code_index.child_spec(data_dir.join("code-index")),
            files.child_spec(),
            // It asks the owners above.
            push.child_spec(),
            // Last: it asks the owners above.
            stats.child_spec(local::stats::Owners {
                repos: repos.clone(),
                issues: issues.clone(),
                goals: goals.clone(),
                local_prs: local_prs.clone(),
                queue: queue.clone(),
                inbox: inbox.clone(),
                terminals: terminals.clone(),
                bus: bus.clone(),
                now: now.clone(),
            }),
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
        flags: flags_rx,
        forges,
        goals,
        local_prs,
        local_checks,
        inbox,
        terminals,
        issues,
        session_tools,
        notify,
        stats,
        push,
        auth,
        access,
        ai_reviews,
        guides,
        briefings,
        pr,
        search: search_actor,
        pair,
        agent,
        queue,
        bus,
        repos,
        code_index,
        files,
        workbench: workbench::Workbench::new(&data_dir, workbench::default_server())
            .with_editor(editor.clone()),
        editor,
    })
}

impl Actors {
    /// Runs pi through `agent` (the running agent with another config, `Agent::with_config`), for chats and guides
    /// alike.
    pub fn set_agent(&mut self, agent: ai::agent::Agent) {
        self.guides = self.guides.with_agent(agent.clone());
        self.briefings = self.briefings.with_agent(agent.clone());
        self.ai_reviews = self.ai_reviews.with_agent(agent.clone());
        self.pair.set_agent(agent.clone());
        self.agent = agent;
    }
}

/// Every RPC, by service.
fn api(actors: &Actors) -> connectrpc::Router {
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
        terminals: actors.terminals.clone(),
        ai_reviews: actors.ai_reviews.clone(),
        guides: actors.guides.clone(),
        briefings: actors.briefings.clone(),
        pair: actors.pair.clone(),
        switching: Default::default(),
    })
    .register(connect);
    let connect = Arc::new(rpc::AuthSvc {
        actor: actors.auth.clone(),
        queue: actors.queue.clone(),
        terminals: actors.terminals.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::QueueSvc {
        actor: actors.queue.clone(),
        bus: actors.bus.clone(),
        briefings: actors.briefings.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::SearchSvc {
        actor: actors.search.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::PairSvc {
        pair: actors.pair.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::AgentSvc {
        agent: actors.agent.clone(),
        pool: actors.pool.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::LocalSvc {
        pool: actors.pool.clone(),
        repos: actors.repos.clone(),
        issues: actors.issues.clone(),
        goals: actors.goals.clone(),
        forges: actors.forges.clone(),
        local_prs: actors.local_prs.clone(),
        local_checks: actors.local_checks.clone(),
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
        local_checks: actors.local_checks.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::TerminalSvc {
        terminals: actors.terminals.clone(),
        issues: actors.issues.clone(),
        goals: actors.goals.clone(),
        inbox: actors.inbox.clone(),
        flags: actors.flags.clone(),
        pool: actors.pool.clone(),
    })
    .register(connect);
    let held_ups = local::held_up::HeldUps {
        goals: actors.goals.clone(),
        issues: actors.issues.clone(),
        causes: local::causes::Causes::new(actors.forges.clone(), actors.local_prs.clone()),
    };
    let connect = Arc::new(rpc::GoalSvc {
        goals: actors.goals.clone(),
        notify: actors.notify.clone(),
        terminals: actors.terminals.clone(),
        held_ups: held_ups.clone(),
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
    let connect = Arc::new(rpc::FilesSvc {
        files: actors.files.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::OverviewSvc {
        stats: actors.stats.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::IssueSvc {
        issues: actors.issues.clone(),
        terminals: actors.terminals.clone(),
        data: actors
            .pool
            .connect_options()
            .get_filename()
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf(),
        held_ups,
    })
    .register(connect);
    let connect = Arc::new(rpc::PushSvc {
        push: actors.push.clone(),
    })
    .register(connect);
    let connect = Arc::new(rpc::AccessSvc {
        access: actors.access.clone(),
    })
    .register(connect);
    Arc::new(rpc::WorkbenchSvc {
        workbench: actors.workbench.clone(),
        access: actors.access.clone(),
        editor: actors.editor.clone(),
        data: actors
            .pool
            .connect_options()
            .get_filename()
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf(),
    })
    .register(connect)
}

/// The RPCs, under `/api`.
fn rpcs(actors: &Actors) -> Router {
    Router::new().nest_service("/api", api(actors).into_axum_service())
}

/// Every route beside the RPCs and the UI's files. `app` serves this list, and `ways_in` names it.
fn routes(actors: &Actors) -> Vec<(&'static str, MethodRouter)> {
    let sessions = actors.terminals.clone();
    let workbench = actors.workbench.clone();
    let resources = actors.workbench.clone();
    let rpcs = rpcs(actors);
    let (access, signing_in, named) = (
        actors.access.clone(),
        actors.access.clone(),
        actors.access.clone(),
    );
    vec![
        ("/api/health", get(|| async { "ok" })),
        (
            "/terminal/{id}",
            get(
                move |UrlPath(id): UrlPath<String>, headers: HeaderMap, signed_in, ws| {
                    local::terminals::socket(sessions.clone(), id, headers, signed_in, ws)
                },
            ),
        ),
        (
            "/stream/{service}/{method}",
            get(
                move |UrlPath((service, method)): UrlPath<(String, String)>,
                      headers: HeaderMap,
                      signed_in,
                      ws| {
                    stream::socket(
                        rpcs.clone(),
                        format!("{service}/{method}"),
                        headers,
                        signed_in,
                        ws,
                    )
                },
            ),
        ),
        (
            access::http::SIGN_IN,
            get(access::http::sign_in_page)
                .post(move |uri: Uri, form| access::http::sign_in(signing_in.clone(), uri, form)),
        ),
        (
            access::http::WORKBENCH,
            get(move |uri: Uri| access::http::workbench_page(access.clone(), uri)),
        ),
        (
            access::http::MANIFEST,
            get(move || access::http::manifest(named.clone())),
        ),
        (
            "/workbench/resource",
            get(move |uri: Uri, headers: HeaderMap| {
                let resources = resources.clone();
                async move {
                    workbench::resource(resources, uri.query().unwrap_or_default(), headers).await
                }
            }),
        ),
        (
            "/workbench/socket",
            get(move |uri: Uri, headers: HeaderMap, signed_in, ws| {
                workbench::relay(
                    workbench.clone(),
                    uri.query().unwrap_or_default().to_owned(),
                    headers,
                    signed_in,
                    ws,
                )
            }),
        ),
    ]
}

/// Every path Anvil answers on beside the UI's files: each RPC and each route. The access tests try them all.
pub fn ways_in(actors: &Actors) -> Vec<String> {
    let rpcs = api(actors);
    rpcs.methods()
        .map(|m| format!("/api/{}", m.trim_start_matches('/')))
        .chain(routes(actors).iter().map(|(path, _)| path.to_string()))
        .collect()
}

/// Anvil's router, for the app's own window over IPC. Over HTTP it is only ever `served`.
pub fn app(actors: &Actors) -> Router {
    all(actors).layer(middleware::from_fn(loopback_only))
}

fn all(actors: &Actors) -> Router {
    routes(actors)
        .into_iter()
        .fold(Router::new(), |router, (path, route)| {
            router.route(path, route)
        })
        .merge(rpcs(actors))
        .fallback(ui)
}

/// The same as it is served over HTTP: behind the check of who is asking, and at which address.
pub fn served(actors: &Actors) -> Router {
    checked(all(actors), &actors.access)
}

/// Around a whole router, so a route added to it later is closed too.
fn checked(router: Router, access: &Handle<access::Access>) -> Router {
    let access = access.clone();
    router.layer(middleware::from_fn(move |request: Request, next: Next| {
        access::http::check(access.clone(), request, next)
    }))
}

/// The workbench's webview host (docs/decisions.md, "Workbench on loopback HTTP"): the UI build's static assets only,
/// among them VS Code's webview host (`index.html`, `fake.html`, its service worker), on a second loopback port. A
/// webview (Markdown Preview, an extension's page) runs an extension's content, so it gets another origin than Anvil's
/// pages; the same host, so WebKit still renders it. No API, no WebSocket, no data: only files that ship with Anvil.
pub fn webview_host(access: &Handle<access::Access>) -> Router {
    let files = Router::new().route(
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
    );
    checked(files, access)
}

/// Starts `webview_host` on the port it had last, else on any free loopback port, and tells the access server; its
/// origin (`http://127.0.0.1:<port>`). It keeps its port because Tailscale's entry leads there.
pub async fn start_webview_host(access: &Handle<access::Access>) -> std::io::Result<String> {
    let host = webview_host(access);
    let last = access
        .send(access::WebviewPort)
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", last.unwrap_or(0))).await {
        Err(e) if last.is_some() => {
            eprintln!("anvil: the webview host's usual port: {e}");
            tokio::net::TcpListener::bind("127.0.0.1:0").await?
        }
        bound => bound?,
    };
    let at = listener.local_addr()?;
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, host).await {
            eprintln!("anvil: the webview host stopped: {e}");
        }
    });
    match access.send(access::ServesWebviews(at)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("anvil: keeping the webview host's port: {e}"),
        Err(e) => return Err(std::io::Error::other(e.to_string())),
    }
    Ok(format!("http://{at}"))
}

/// `served`, for a listener that is about to serve it: the access server learns where, and the webview host starts.
pub async fn serving(
    actors: &Actors,
    listener: &tokio::net::TcpListener,
) -> std::io::Result<Router> {
    let at = listener.local_addr()?;
    actors
        .access
        .send(access::Serves(at))
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    // Without it only VS Code's previews are missing.
    if let Err(e) = start_webview_host(&actors.access).await {
        eprintln!("anvil: the webview host didn't start: {e}");
    }
    Ok(served(actors))
}

/// Listens on `addr` (`ANVIL_ADDR`), which must be this machine's own: other devices never reach Anvil directly.
pub async fn bind_loopback(addr: &str) -> std::io::Result<tokio::net::TcpListener> {
    let found: Vec<_> = tokio::net::lookup_host(addr).await?.collect();
    if found.is_empty() || !found.iter().all(|a| a.ip().is_loopback()) {
        return Err(std::io::Error::other(format!(
            "ANVIL_ADDR is {addr}, and Anvil only listens on this machine: use 127.0.0.1:<port>"
        )));
    }
    tokio::net::TcpListener::bind(&found[..]).await
}

/// Serves Anvil (`served`) on `addr`, or on any free loopback port when that one is taken; its origin. The app's way to
/// give the workbench an `http` origin. A fixed port when it can: the workbench keeps its open editors per origin.
pub async fn serve_loopback(actors: &Actors, addr: &str) -> std::io::Result<String> {
    let listener = match bind_loopback(addr).await {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            tokio::net::TcpListener::bind("127.0.0.1:0").await?
        }
        bound => bound?,
    };
    let origin = format!("http://{}", listener.local_addr()?);
    let app = serving(actors, &listener).await?;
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
    if is_loopback(host) {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "Anvil only answers on localhost").into_response()
    }
}

/// Whether a `Host` header is one of this machine's own names.
pub(crate) fn is_loopback(host: &str) -> bool {
    // Strip the port; IPv6 hosts arrive bracketed ("[::1]:7878").
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

#[derive(RustEmbed)]
#[folder = "../../packages/web/build"]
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

/// A file of the UI build, embedded (`packages/web/build` at compile time). Every UI file Anvil serves (its pages and the webview
/// host's assets) comes from here, so both serve one build. A path that is empty or climbs out of the build is none.
fn ui_file(path: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    if path.is_empty() || path.split('/').any(|s| s == "..") {
        return None;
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
                    "UI not built: run `npm run build` in packages/web/",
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

    /// Synchronous FULL (2) syncs the disk in every commit, with the write lock held: on a busy disk every other write
    /// failed "database is locked".
    #[tokio::test]
    async fn a_commit_does_not_wait_for_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let pool = super::open_db(&dir.path().join("anvil.db")).await.unwrap();
        // Two at once, so not only the pool's first connection is asked.
        let (mut a, mut b) = (pool.acquire().await.unwrap(), pool.acquire().await.unwrap());
        for conn in [&mut *a, &mut *b] {
            let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
                .fetch_one(conn)
                .await
                .unwrap();
            assert_eq!(synchronous, 1, "NORMAL");
        }
    }
}

// The tests' container guard: the unit tests refuse to run outside CI's container too.
#[cfg(test)]
#[path = "../tests/support/container.rs"]
mod container;
