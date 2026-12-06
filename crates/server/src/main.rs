use std::{path::PathBuf, time::Duration};

fn main() -> std::io::Result<()> {
    // `anvil pty <socket>`: the terminal helper Anvil starts (crates/server/src/local/pty.rs).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("pty") {
        let socket = args
            .get(2)
            .ok_or_else(|| std::io::Error::other("usage: anvil pty <socket>"))?;
        return anvil_server::local::pty::run(socket.into());
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(async {
        let db = std::env::var_os("ANVIL_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::data_dir()
                    .expect("no data directory")
                    .join("anvil")
                    .join("anvil.db")
            });
        let addr = std::env::var("ANVIL_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());

        let pool = anvil_server::open_db(&db)
            .await
            .map_err(std::io::Error::other)?;
        let mut actors = anvil_server::start_actors(pool, Duration::from_secs(1))
            .await
            .map_err(|e| std::io::Error::other(format!("starting Anvil's servers failed: {e}")))?;
        // pi's config directory sits beside the database, so a copy of the database gets its own.
        if let Some(dir) = db.parent() {
            actors.set_agent(
                actors
                    .agent
                    .with_config(anvil_server::ai::agent::PiConfig::new(dir)),
            );
        }
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        // Anvil's CLI directories point their MCP entry at this address. Best effort: a file there that Anvil does not
        // own (Claude Code's `.claude.json`, say) must never stop Anvil from serving.
        if let Err(e) = actors.terminals.cli().write(&addr) {
            eprintln!("anvil: setting up the CLI directories failed: {e}");
        }
        println!("Anvil: http://{addr}  (db: {})", db.display());
        axum::serve(listener, anvil_server::app(&actors)).await
    })
}
