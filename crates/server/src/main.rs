fn main() {
    // A refusal (another Anvil on this database, the address in use) reads as a sentence, not as a debug dump.
    if let Err(e) = run() {
        eprintln!("anvil: {e}");
        std::process::exit(1);
    }
}

fn run() -> std::io::Result<()> {
    // `anvil pty|mcp|hook stop …`: the terminal helper and the agent CLIs' way in (`local::relay`).
    let args: Vec<String> = std::env::args().collect();
    if let Some(done) = anvil_server::local::relay::subcommand(&args) {
        return done;
    }
    // SAFETY: no thread runs yet; the runtime starts below.
    unsafe { anvil_server::startup::adopt_login_path() };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(async {
        let db = anvil_server::startup::db_path(std::env::var_os("ANVIL_DB"));
        let addr = std::env::var("ANVIL_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
        let started = anvil_server::startup::start(&db, &format!("the server at {addr}")).await?;
        let listener = anvil_server::bind_loopback(&addr).await?;
        let served = format!("http://{}", listener.local_addr()?);
        let address = started.actors.address.get_or_init(|| served);
        println!("Anvil: {address}  (db: {})", db.display());
        // `started` holds the database lock for as long as this serves.
        axum::serve(listener, anvil_server::served(&started.actors))
            .with_graceful_shutdown(stopped())
            .await?;
        // The workbench server runs in its own process group: stop it, or it outlives Anvil. Terminal sessions are
        // meant to outlive it (the helper keeps them), so they stay.
        started.actors.workbench.stop().await;
        Ok(())
    })
}

/// Resolves on SIGTERM (`kill`, Playwright's teardown) or SIGINT (Ctrl-C).
async fn stopped() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = term.recv() => {}
                r = tokio::signal::ctrl_c() => if let Err(e) = r { eprintln!("anvil: Ctrl-C can't be caught: {e}") },
            }
        }
        Err(e) => {
            eprintln!("anvil: SIGTERM can't be caught: {e}");
            if let Err(e) = tokio::signal::ctrl_c().await {
                eprintln!("anvil: Ctrl-C can't be caught: {e}");
                std::future::pending::<()>().await;
            }
        }
    }
}
