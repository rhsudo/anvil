fn main() {
    // A refusal (another Anvil on this database, the address in use) reads as a sentence, not as a debug dump.
    if let Err(e) = run() {
        eprintln!("anvil: {e}");
        std::process::exit(1);
    }
}

fn run() -> std::io::Result<()> {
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
        let db = anvil_server::startup::db_path(std::env::var_os("ANVIL_DB"));
        let addr = std::env::var("ANVIL_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
        let started =
            anvil_server::startup::start(&db, &addr, &format!("the server at {addr}")).await?;
        println!("Anvil: http://{addr}  (db: {})", db.display());
        // `started` holds the database lock for as long as this serves.
        axum::serve(started.listener, anvil_server::app(&started.actors)).await
    })
}
