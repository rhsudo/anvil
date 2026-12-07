//! The subcommands an Anvil binary (the server's `anvil`, the app's `anvil-app`) runs instead of Anvil, before any
//! runtime or window starts: the terminal helper, and the agent CLIs' way to Anvil's socket (goals/tauri, group 5).
//! `mcp` is an MCP server over stdio for Claude Code and pi; `hook stop` is Claude Code's Stop hook. Both name the
//! MCP token and the session from their environment (`cli_dirs::CliDirs::env`) and never print the token.

use std::io::{self, BufRead, BufReader, Stdout, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::local::mcp::Hello;

/// Runs the subcommand `args` names (`args[0]` is the binary), or `None` when they name none: then the caller starts
/// Anvil.
pub fn subcommand(args: &[String]) -> Option<io::Result<()>> {
    let word = |i: usize| args.get(i).map(String::as_str);
    let path = |i: usize, usage: &str| {
        word(i)
            .map(Path::new)
            .ok_or_else(|| io::Error::other(format!("usage: {usage}")))
    };
    match (word(1), word(2)) {
        (Some("pty"), _) => Some(
            path(2, "anvil pty <socket>").and_then(|s| crate::local::pty::run(s.to_path_buf())),
        ),
        (Some("mcp"), _) => Some(path(2, "anvil mcp <socket>").and_then(mcp)),
        (Some("hook"), Some("stop")) => Some(path(3, "anvil hook stop <socket>").map(stop)),
        (Some("hook"), Some("plan")) => Some(path(3, "anvil hook plan <socket>").map(plan)),
        _ => None,
    }
}

fn hello(kind: &str, input: Value) -> Hello {
    Hello {
        kind: kind.to_owned(),
        token: std::env::var("ANVIL_MCP_TOKEN").unwrap_or_default(),
        session: std::env::var("ANVIL_SESSION").unwrap_or_default(),
        input,
    }
}

/// Connects, says hello, and returns Anvil's one-line answer with the rest of the connection.
fn open(socket: &Path, hello: &Hello) -> io::Result<(Value, BufReader<UnixStream>)> {
    let mut stream = UnixStream::connect(socket)?;
    let mut line = serde_json::to_vec(hello).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    let mut read = BufReader::new(stream);
    let mut answer = String::new();
    read.read_line(&mut answer)?;
    let answer = serde_json::from_str(&answer)
        .map_err(|_| io::Error::other("Anvil closed the connection"))?;
    Ok((answer, read))
}

/// The id the relay gives the `initialize` it replays to a restarted Anvil, so it can drop the answer.
const REPLAY: &str = "anvil-relay-replay";

/// What `mcp` keeps across Anvil restarts.
struct Link {
    /// The connection to Anvil; `None` while reconnecting.
    anvil: Option<UnixStream>,
    /// The CLI's `initialize` and `notifications/initialized`, replayed to a restarted Anvil.
    handshake: Vec<Value>,
    /// The ids of requests sent to Anvil and not answered yet.
    pending: Vec<Value>,
    /// The CLI closed stdin: the session is over.
    closed: bool,
}

fn lock(link: &Mutex<Link>) -> MutexGuard<'_, Link> {
    link.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes one line to the CLI. Stdout closing means the CLI is gone, and stdin ends the relay then.
fn say(out: &Mutex<Stdout>, line: &str) {
    let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .unwrap_or_default();
}

/// The answer to a request Anvil can't answer any more: it restarted (or stopped) mid-call.
fn restarted(id: &Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id,
            "error": { "code": -32000, "message": "Anvil restarted during this call: call again" } })
    .to_string()
}

/// `mcp <socket>`: relays the CLI's stdio to Anvil, line by line, until the CLI closes stdin. The CLI keeps this one
/// MCP server for its whole session, so it outlives Anvil: when Anvil goes away, the calls it held get an error, and
/// the relay reconnects (replaying the CLI's handshake) for the next ones. A refused hello exits with Anvil's reason.
fn mcp(socket: &Path) -> io::Result<()> {
    let (answer, mut read) = open(socket, &hello("mcp", Value::Null))?;
    refused(&answer)?;
    let link = Arc::new(Mutex::new(Link {
        anvil: Some(read.get_ref().try_clone()?),
        handshake: vec![],
        pending: vec![],
        closed: false,
    }));
    let out = Arc::new(Mutex::new(io::stdout()));
    std::thread::spawn({
        let (link, out) = (link.clone(), out.clone());
        move || from_cli(&link, &out)
    });
    loop {
        to_cli(&mut read, &link, &out);
        let mut gone = lock(&link);
        gone.anvil = None;
        for id in gone.pending.drain(..) {
            say(&out, &restarted(&id));
        }
        if gone.closed {
            return Ok(());
        }
        drop(gone);
        match reconnect(socket, &link)? {
            Some(again) => read = again,
            None => return Ok(()),
        }
    }
}

fn refused(answer: &Value) -> io::Result<()> {
    match answer["error"].as_str() {
        Some(reason) => Err(io::Error::other(reason.to_owned())),
        None => Ok(()),
    }
}

/// The CLI's lines to Anvil. A request that can't reach Anvil is answered at once, so the CLI never waits on it.
fn from_cli(link: &Mutex<Link>, out: &Mutex<Stdout>) {
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let mut link = lock(link);
        match msg["method"].as_str() {
            Some("initialize") => link.handshake = vec![msg.clone()],
            Some("notifications/initialized") => link.handshake.push(msg.clone()),
            _ => {}
        }
        let sent = link
            .anvil
            .as_mut()
            .is_some_and(|anvil| writeln!(anvil, "{line}").is_ok());
        if msg.get("method").is_some() && msg.get("id").is_some() {
            if sent {
                link.pending.push(msg["id"].clone());
            } else {
                say(out, &restarted(&msg["id"]));
            }
        }
    }
    let mut link = lock(link);
    link.closed = true;
    // Anvil sees the end of the session; `mcp` then sees Anvil close and returns.
    if let Some(anvil) = &link.anvil {
        anvil.shutdown(Shutdown::Write).unwrap_or_default();
    }
}

/// Anvil's lines to the CLI, until Anvil closes the connection.
fn to_cli(read: &mut BufReader<UnixStream>, link: &Mutex<Link>, out: &Mutex<Stdout>) {
    for line in BufRead::lines(read) {
        let Ok(line) = line else { return };
        let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if msg["id"] == REPLAY {
            continue;
        }
        if msg.get("method").is_none() {
            lock(link).pending.retain(|id| *id != msg["id"]);
        }
        say(out, &line);
    }
}

/// Connects again once Anvil is back, replaying the CLI's handshake; `None` when the CLI closed stdin meanwhile.
fn reconnect(socket: &Path, link: &Mutex<Link>) -> io::Result<Option<BufReader<UnixStream>>> {
    let mut wait = Duration::from_millis(100);
    loop {
        if lock(link).closed {
            return Ok(None);
        }
        if let Ok((answer, read)) = open(socket, &hello("mcp", Value::Null)) {
            refused(&answer)?;
            let mut link = lock(link);
            let replayed = read.get_ref().try_clone().and_then(|mut anvil| {
                for msg in &link.handshake {
                    let mut msg = msg.clone();
                    if msg.get("id").is_some() {
                        msg["id"] = json!(REPLAY);
                    }
                    writeln!(anvil, "{msg}")?;
                }
                Ok(anvil)
            });
            // Anvil gone again before the handshake: keep trying.
            if let Ok(anvil) = replayed {
                link.anvil = Some(anvil);
                return Ok(Some(read));
            }
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_secs(2));
    }
}

/// `hook stop <socket>`: Claude Code's hook input on stdin, Anvil's decision on stdout. Anvil unreachable or the call
/// refused: `{}`, so the session may stop.
fn stop(socket: &Path) {
    let input = io::read_to_string(io::stdin())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let answer = open(socket, &hello("stop", input))
        .ok()
        .map(|(answer, _)| answer)
        .filter(|answer| answer.get("error").is_none())
        .unwrap_or_else(|| json!({}));
    println!("{answer}");
}

/// `hook plan <socket>`: Claude Code's `PreToolUse` hook on `ExitPlanMode`. Anvil holds it until the reader decides on
/// the plan (`mcp::plan`). Anvil unreachable or the call refused: deny, so plan mode holds (fail closed).
fn plan(socket: &Path) {
    let input = io::read_to_string(io::stdin())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let answer = open(socket, &hello("plan", input)).ok().map(|(a, _)| a);
    println!("{}", plan_hook_output(answer.as_ref()));
}

/// Anvil's decision in Claude Code's `PreToolUse` words: allow, deny with the reader's feedback, or `{}` (no gate).
fn plan_hook_output(answer: Option<&Value>) -> Value {
    let decide = |decision: &str, reason: String| {
        json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        } })
    };
    let Some(answer) = answer.filter(|a| a.get("error").is_none()) else {
        return decide(
            "deny",
            "Anvil could not be reached, so the plan cannot be approved: stay in plan mode and try again when \
             Anvil runs."
                .into(),
        );
    };
    let feedback = answer["feedback"].as_str().unwrap_or_default().trim();
    match answer["decision"].as_str() {
        Some("approved") => decide(
            "allow",
            "The reader approved the plan in Anvil; group_status has their feedback.".into(),
        ),
        Some(_) => decide(
            "deny",
            format!(
                "The reader did not approve the plan in Anvil. Revise it with their feedback, then leave plan mode \
                 again.\n\n# Feedback\n\n{feedback}"
            ),
        ),
        None => json!({}),
    }
}
