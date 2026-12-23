//! The socket the agent CLIs reach Anvil on (goals/tauri, group 5): the reader's alone, and the only way in.

use crate::support;

use std::os::unix::fs::PermissionsExt;

use serde_json::json;

#[tokio::test]
async fn the_socket_is_the_readers_alone_and_http_no_longer_reaches_mcp_or_the_stop_hook() {
    let dir = tempfile::tempdir().unwrap();
    let base = support::serve(&dir.path().join("anvil.db")).await;
    let mode = std::fs::metadata(dir.path().join("anvil.sock"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let token = std::fs::read_to_string(dir.path().join("cli/mcp-key")).unwrap();
    for path in ["/mcp", "/hook/stop"] {
        let res = reqwest::Client::new()
            .post(format!("{base}{path}"))
            .bearer_auth(&token)
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
            .send()
            .await
            .unwrap();
        // Like any path the server doesn't know: the UI's page, never an answer.
        let kind = res.headers()["content-type"].to_str().unwrap().to_owned();
        assert!(!kind.contains("json"), "{path}: {kind}");
    }
}

#[tokio::test]
async fn the_stop_hook_lets_the_session_stop_when_anvil_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let input = json!({ "hook_event_name": "Stop", "stop_hook_active": false });
    let gone = dir.path().join("anvil.sock");
    assert_eq!(
        support::stop_hook(&gone, Some("t"), "s", &input).await,
        json!({})
    );
}

#[tokio::test]
async fn a_hello_too_long_is_refused_instead_of_read_forever() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir().unwrap();
    support::serve(&dir.path().join("anvil.db")).await;
    let anvil = tokio::net::UnixStream::connect(dir.path().join("anvil.sock"))
        .await
        .unwrap();
    let (read, mut write) = anvil.into_split();
    // No newline and no end, ever: Anvil stops reading at its limit, answers and closes, so the rest of the write may
    // fail. The task hands the write half back, so it stays open (an end would finish the line) until the test ends.
    let writing = tokio::spawn(async move {
        let wrote = write.write_all(&vec![b'x'; 128 * 1024]).await;
        (wrote, write)
    });
    let mut answer = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::io::BufReader::new(read).read_line(&mut answer),
    )
    .await
    .expect("Anvil answers")
    .unwrap();
    assert!(answer.contains("not a hello"), "{answer}");
    drop(writing);
}

/// The server binary on `db`, as `just run` starts it; it serves the socket beside `db`. Killed when dropped, so a
/// failing test leaves no Anvil running.
fn anvil_process(db: &std::path::Path) -> tokio::process::Child {
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .env("ANVIL_DB", db)
        .env("ANVIL_ADDR", "127.0.0.1:0")
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let socket = db.with_file_name("anvil.sock");
    for _ in 0..200 {
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            return child;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("Anvil never served its socket");
}

#[tokio::test]
async fn the_mcp_relay_outlives_an_anvil_restart() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    let mut anvil = anvil_process(&db);
    let token = std::fs::read_to_string(dir.path().join("cli/mcp-key")).unwrap();
    // As Claude Code: one relay for the whole session, with the full handshake.
    let mut relay = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["mcp", &dir.path().join("anvil.sock").to_string_lossy()])
        .env(
            "ANVIL_MCP_TOKEN",
            anvil_server::local::cli_dirs::session_token(&token, "s"),
        )
        .env("ANVIL_SESSION", "s")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = relay.stdin.take().unwrap();
    let mut lines = tokio::io::BufReader::new(relay.stdout.take().unwrap()).lines();
    // Notifications from Anvil or the relay, in order; `ask` returns the next answer.
    let mut notes: Vec<String> = vec![];
    let mut ask = async |msg: serde_json::Value| -> Option<serde_json::Value> {
        stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .unwrap();
        msg.get("id")?;
        loop {
            let line = tokio::time::timeout(std::time::Duration::from_secs(10), lines.next_line())
                .await
                .expect("an answer")
                .unwrap()
                .expect("the relay is still there");
            let got: serde_json::Value = serde_json::from_str(&line).unwrap();
            match got["method"].as_str() {
                Some(method) if got.get("id").is_none() => notes.push(method.to_owned()),
                _ => return Some(got),
            }
        }
    };
    let list = |id: u64| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list" });
    let init = ask(
        json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": { "name": "test", "version": "1" } } }),
    )
    .await
    .unwrap();
    assert!(init["result"].is_object(), "{init}");
    assert_eq!(
        init["result"]["capabilities"]["tools"]["listChanged"],
        json!(true),
        "{init}"
    );
    ask(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
    assert!(ask(list(1)).await.unwrap()["result"]["tools"].is_array());

    // Anvil stops: a call meanwhile gets an error at once instead of waiting.
    anvil.kill().await.unwrap();
    let down = ask(list(2)).await.unwrap();
    assert_eq!(down["id"], 2);
    assert!(
        down["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Anvil restarted"),
        "{down}"
    );

    // Anvil is back: the same relay reaches it, with no stray answer to its replayed handshake.
    let mut again = anvil_process(&db);
    let mut id = 3;
    let r = loop {
        let r = ask(list(id)).await.unwrap();
        assert_eq!(r["id"], id, "{r}");
        if r["result"].is_object() {
            break r;
        }
        assert!(id < 50, "the relay never reconnected: {r}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        id += 1;
    };
    assert!(r["result"]["tools"].is_array(), "{r}");
    again.kill().await.unwrap();
    // The CLI was told to read the list again, once: a rebuilt Anvil's new tools reach a running session.
    assert_eq!(notes, ["notifications/tools/list_changed"]);
}

#[tokio::test]
async fn a_call_anvil_held_when_it_went_gets_an_error_at_once() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    // A stand-in Anvil that takes the call, then goes away without answering it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("anvil.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let mut relay = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["mcp", &path.to_string_lossy()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (anvil, _) = listener.accept().await.unwrap();
    let mut anvil = tokio::io::BufReader::new(anvil);
    let mut line = String::new();
    anvil.read_line(&mut line).await.unwrap();
    anvil.get_mut().write_all(b"{}\n").await.unwrap();

    let mut stdin = relay.stdin.take().unwrap();
    let call = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
    stdin
        .write_all(format!("{call}\n").as_bytes())
        .await
        .unwrap();
    line.clear();
    anvil.read_line(&mut line).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap(),
        call
    );
    drop((anvil, listener));

    let mut out = tokio::io::BufReader::new(relay.stdout.take().unwrap()).lines();
    let answer = tokio::time::timeout(std::time::Duration::from_secs(5), out.next_line())
        .await
        .expect("an answer at once")
        .unwrap()
        .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["id"], 7);
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Anvil restarted"),
        "{answer}"
    );
    drop(stdin);
}

/// Anvil's one-line answer to a hello of `kind` naming `session` with `token`.
pub async fn answer(socket: &std::path::Path, kind: &str, session: &str, token: &str) -> String {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut anvil = tokio::net::UnixStream::connect(socket).await.unwrap();
    let hello = json!({ "kind": kind, "token": token, "session": session });
    anvil
        .write_all(format!("{hello}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    tokio::io::BufReader::new(anvil)
        .read_line(&mut line)
        .await
        .unwrap();
    line
}

/// A session's token is its own: with it, an agent can't name another session, and the key it is made from opens none.
#[tokio::test]
async fn a_sessions_token_opens_only_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    support::serve(&dir.path().join("anvil.db")).await;
    let socket = dir.path().join("anvil.sock");
    let cli = anvil_server::local::cli_dirs::CliDirs::open(dir.path()).unwrap();
    let env = cli.terminal_env("a");
    let (_, own) = env.iter().find(|(k, _)| k == "ANVIL_MCP_TOKEN").unwrap();
    let key = std::fs::read_to_string(dir.path().join("cli/mcp-key")).unwrap();
    for kind in ["mcp", "stop", "inbox", "plan"] {
        // Past the token check: only a hook then needs the session to run, and this one has no row.
        let ok = answer(&socket, kind, "a", own).await;
        assert!(!ok.is_empty() && !ok.contains("token"), "{kind}: {ok}");
        for (session, token, what) in [("b", own, "another session"), ("a", &key, "the key")] {
            let no = answer(&socket, kind, session, token).await;
            assert!(
                no.contains("wrong or missing MCP token"),
                "{kind}, {what}: {no}"
            );
            assert!(!no.contains(token.as_str()), "{kind}, {what}: shows it");
        }
    }
}
