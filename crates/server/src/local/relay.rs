//! The subcommands an Anvil binary (the server's `anvil`, the app's `anvil-app`) runs instead of Anvil, before any
//! runtime or window starts: the terminal helper, and the agent CLIs' way to Anvil's socket (goals/tauri, group 5).
//! `mcp` is an MCP server over stdio for Claude Code and pi; `hook stop` is Claude Code's Stop hook. Both name the
//! session and its MCP token from their environment (`cli_dirs::CliDirs::env`) and never print the token. `hook git`
//! is the git guard: Anvil alone writes the repository's `.git`, so a session's Bash may not. `access` is the reader's
//! own, with `sudo`: browser access from a terminal.

use std::io::{self, BufRead, BufReader, Stdout, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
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
        (Some("mcp"), _) => Some(path(2, "anvil mcp <socket>").and_then(|socket| {
            let hello = match (word(3), word(4)) {
                (Some("editor"), Some(folder)) => hello("editor", json!({ "folder": folder })),
                _ => hello("mcp", Value::Null),
            };
            mcp(socket, &hello)
        })),
        (Some("hook"), Some("stop")) => Some(path(3, "anvil hook stop <socket>").map(stop)),
        (Some("hook"), Some("inbox")) => Some(path(3, "anvil hook inbox <socket>").map(inbox)),
        (Some("hook"), Some("conversation")) => {
            Some(path(3, "anvil hook conversation <socket>").map(conversation))
        }
        (Some("hook"), Some("plan")) => Some(path(3, "anvil hook plan <socket>").map(plan)),
        // The socket is for symmetry with the other hooks: the guard needs nothing from Anvil.
        (Some("hook"), Some("git")) => Some(path(3, "anvil hook git <socket>").map(|_| git())),
        (Some("access"), _) => Some(access(&args[2..])),
        _ => None,
    }
}

const ACCESS_USAGE: &str = "usage: sudo anvil access password|on|off|status [--db <anvil.db>]";

/// `sudo anvil access …`: browser access from a terminal, for a Mac with no screen or a forgotten password.
fn access(args: &[String]) -> io::Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (command, db) = match args[..] {
        [command] => (command, readers_db()?),
        [command, "--db", db] => (command, db.into()),
        _ => return Err(io::Error::other(ACCESS_USAGE)),
    };
    let input = match command {
        "password" => json!({ "do": command, "password": typed_password()? }),
        "on" | "off" | "status" => json!({ "do": command }),
        #[cfg(debug_assertions)]
        "ticket" => json!({ "do": command }),
        _ => return Err(io::Error::other(ACCESS_USAGE)),
    };
    let socket = crate::local::mcp::socket_path(&db);
    let (answer, _) = open(&socket, &hello("access", input))
        .map_err(|e| io::Error::other(format!("no running Anvil at {}: {e}", socket.display())))?;
    match (answer["text"].as_str(), answer["error"].as_str()) {
        (Some(text), _) => {
            println!("{text}");
            Ok(())
        }
        (_, error) => Err(io::Error::other(
            error.unwrap_or("Anvil gave no answer").to_owned(),
        )),
    }
}

/// The database of the user who ran `sudo`, whose home isn't root's.
fn readers_db() -> io::Result<PathBuf> {
    let Ok(user) = std::env::var("SUDO_USER") else {
        return Ok(crate::startup::db_path(None));
    };
    let name = std::ffi::CString::new(user.clone()).map_err(io::Error::other)?;
    // SAFETY: nothing else runs in this process yet, and what `getpwnam` returns is copied before another call.
    let home = unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() {
            return Err(io::Error::other(format!(
                "no user {user}: name the database with --db"
            )));
        }
        std::ffi::CStr::from_ptr((*entry).pw_dir)
            .to_string_lossy()
            .into_owned()
    };
    // `dirs::data_dir`, under that home.
    let data = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".local/share"
    };
    Ok(Path::new(&home).join(data).join("anvil/anvil.db"))
}

/// Typed twice at a terminal, unseen; else one line of stdin. Never an argument: every program can read those.
fn typed_password() -> io::Result<String> {
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() {
        return line();
    }
    let (first, again) = (unseen("New password: ")?, unseen("Again: ")?);
    if first != again {
        return Err(io::Error::other("the two passwords differ"));
    }
    Ok(first)
}

fn line() -> io::Result<String> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

/// A line typed at the terminal without showing it.
fn unseen(prompt: &str) -> io::Result<String> {
    eprint!("{prompt}");
    // SAFETY: `tcgetattr` fills `shown` before it is read, and both calls only touch stdin's settings.
    let shown = unsafe {
        let mut shown = std::mem::zeroed::<libc::termios>();
        if libc::tcgetattr(0, &mut shown) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut hidden = shown;
        hidden.c_lflag &= !libc::ECHO;
        if libc::tcsetattr(0, libc::TCSAFLUSH, &hidden) != 0 {
            return Err(io::Error::last_os_error());
        }
        shown
    };
    let typed = line();
    // SAFETY: as above.
    unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &shown) };
    eprintln!();
    typed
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
            "error": { "code": -32000, "message": "Anvil restarted during this call. Call the same tool again \
             yourself, now, with the same arguments: don't wait to be told. A proposal you made is kept, and calling \
             again returns its decision." } })
    .to_string()
}

/// `mcp <socket>`, or `mcp <socket> editor <folder>` for the workbench's chat: relays the CLI's stdio to Anvil, line by line, until the CLI closes stdin. The CLI keeps this one
/// MCP server for its whole session, so it outlives Anvil: when Anvil goes away, the calls it held get an error, and
/// the relay reconnects (replaying the CLI's handshake) for the next ones. A refused hello exits with Anvil's reason.
fn mcp(socket: &Path, hello: &Hello) -> io::Result<()> {
    let (answer, mut read) = open(socket, hello)?;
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
        match reconnect(socket, hello, &link)? {
            // A restarted Anvil may be a rebuilt one with other tools: the CLI reads its list again.
            Some(again) => {
                read = again;
                say(
                    &out,
                    &json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" })
                        .to_string(),
                );
            }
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
fn reconnect(
    socket: &Path,
    hello: &Hello,
    link: &Mutex<Link>,
) -> io::Result<Option<BufReader<UnixStream>>> {
    let mut wait = Duration::from_millis(100);
    loop {
        if lock(link).closed {
            return Ok(None);
        }
        if let Ok((answer, read)) = open(socket, hello) {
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

/// `hook inbox <socket>`: Claude Code's `PostToolUse` or `Stop` hook. What Anvil's inbox gave this session goes to the
/// agent: as context after a tool, or as the reason to go on instead of stopping. Nothing waiting, or Anvil
/// unreachable: `{}`.
fn inbox(socket: &Path) {
    let input = io::read_to_string(io::stdin())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let answer = open(socket, &hello("inbox", Value::Null))
        .ok()
        .map(|(a, _)| a);
    println!("{}", inbox_hook_output(&input, answer.as_ref()));
}

/// `hook conversation <socket>`: Claude Code's `SessionStart` or `UserPromptSubmit` hook. Tells Anvil the conversation the
/// CLI is in now, so Resume opens that one. Anvil away: the next prompt tells it. Always `{}`: any other text would
/// reach the agent.
fn conversation(socket: &Path) {
    let input = io::read_to_string(io::stdin())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let now = json!({ "id": input["session_id"], "file": input["transcript_path"] });
    open(socket, &hello("conversation", now)).ok();
    println!("{{}}");
}

/// The inbox's text in the words of the Claude Code hook `input` names.
fn inbox_hook_output(input: &Value, answer: Option<&Value>) -> Value {
    let text = answer.and_then(|a| a["text"].as_str()).unwrap_or_default();
    if text.is_empty() {
        return json!({});
    }
    match input["hook_event_name"].as_str() {
        Some("Stop") => json!({ "decision": "block", "reason": text }),
        Some(event) => json!({ "hookSpecificOutput": {
            "hookEventName": event,
            "additionalContext": text,
        } }),
        None => json!({}),
    }
}

/// `hook plan <socket>`: Claude Code's `PreToolUse` hook on `ExitPlanMode`. Anvil holds it until the reader decides on
/// the plan (`mcp::plan`). Anvil unreachable or the call refused: deny, so plan mode holds (fail closed).
fn plan(socket: &Path) {
    let input = io::read_to_string(io::stdin())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let tool_input = input["tool_input"].clone();
    let answer = open(socket, &hello("plan", input)).ok().map(|(a, _)| a);
    println!("{}", plan_hook_output(answer.as_ref(), tool_input));
}

/// Anvil's decision in Claude Code's `PreToolUse` words: allow, deny with the reader's feedback, or `{}` (no gate).
/// An allow carries the tool's own input back as `updatedInput`: `ExitPlanMode` needs user interaction, and Claude
/// Code skips its "Would you like to proceed?" dialog only for an allow with `updatedInput` (hooks reference,
/// PreToolUse decision control); `allow` alone leaves the dialog waiting for the reader.
fn plan_hook_output(answer: Option<&Value>, tool_input: Value) -> Value {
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
        Some("approved") => {
            let mut out = decide(
                "allow",
                "Anvil lets the plan through: the reader approved it, or this session has no gate; group_status has any \
                 feedback."
                    .into(),
            );
            out["hookSpecificOutput"]["updatedInput"] = tool_input;
            out
        }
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

/// `hook git <socket>`: Claude Code's `PreToolUse` hook on `Bash`. Denies a git command that writes the repository's
/// `.git`, naming what to use instead (`git_refused`); `{}` lets anything else run.
fn git() {
    let input = io::read_to_string(io::stdin())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    let command = input["tool_input"]["command"].as_str().unwrap_or_default();
    let answer = match git_refused(command) {
        Some(found) => json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": format!(
                "This session never writes the repository's .git: Anvil does. {found}"
            ),
        } }),
        None => json!({}),
    };
    println!("{answer}");
}

/// A refused git subcommand, as `kit/pi/anvil-git.ts` writes it.
#[derive(serde::Deserialize)]
struct GitRule {
    git: String,
    #[serde(default)]
    named: bool,
    #[serde(default)]
    unless: Vec<String>,
    /// What to do instead.
    #[serde(rename = "use")]
    instead: String,
}

/// The rule list, read from pi's extension so both CLIs refuse the same commands.
static GIT_RULES: LazyLock<Vec<GitRule>> = LazyLock::new(|| {
    let text = include_str!("../../kit/pi/anvil-git.ts");
    let head = "export const RULES: Rule[] = ";
    let start = text.find(head).expect("RULES in anvil-git.ts") + head.len();
    let end = start + text[start..].find("];").expect("RULES ends with ];") + 1;
    serde_json::from_str(&text[start..end]).expect("RULES is JSON")
});

/// Words a command may start with before the program it runs: shell keywords and wrappers (their options skipped;
/// `timeout` also its duration). The same list as `WRAPPERS` in anvil-git.ts.
const GIT_WRAPPERS: [&str; 15] = [
    "!", "{", "if", "then", "else", "elif", "do", "while", "until", "sudo", "env", "command",
    "nohup", "time", "timeout",
];

/// The words of each simple command in `command`: split on `;`, `&`, `|`, parentheses, newlines and command
/// substitutions, quotes and backslashes respected. A here-document's body is text, not commands: it is skipped.
fn shell_segments(command: &str) -> Vec<Vec<String>> {
    let (mut segments, mut words, mut word) = (vec![], vec![], String::new());
    let mut in_word = false;
    let mut quote: Option<char> = None;
    // Here-documents opened on this line, read after it: their end words, and whether leading tabs are stripped.
    let mut heredocs: Vec<(String, bool)> = vec![];
    let mut prev = '\0';
    let mut chars = command.chars().peekable();
    let end_word = |words: &mut Vec<String>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            words.push(std::mem::take(word));
            *in_word = false;
        }
    };
    while let Some(c) = chars.next() {
        let before = std::mem::replace(&mut prev, c);
        let substitution = c == '`' || (c == '$' && chars.peek() == Some(&'('));
        match quote {
            Some('\'') if c == '\'' => quote = None,
            Some('\'') => word.push(c),
            // A substitution inside double quotes runs: read it as a command of its own.
            Some('"') if !substitution => match c {
                '"' => quote = None,
                '\\' => word.extend(chars.next()),
                _ => word.push(c),
            },
            _ => match c {
                '\'' | '"' if quote.is_none() => {
                    quote = Some(c);
                    in_word = true;
                }
                '\\' => {
                    word.extend(chars.next());
                    in_word = true;
                }
                c if c.is_whitespace() && c != '\n' => {
                    end_word(&mut words, &mut word, &mut in_word);
                }
                // `<<END` or `<<-END`, the end word perhaps quoted: its body starts on the next line.
                '<' if before != '<' && chars.peek() == Some(&'<') => {
                    chars.next();
                    if chars.peek() == Some(&'<') {
                        // A here-string (`<<<`): an ordinary word follows.
                        chars.next();
                        prev = '<';
                        continue;
                    }
                    end_word(&mut words, &mut word, &mut in_word);
                    let tabs = chars.next_if_eq(&'-').is_some();
                    while chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
                    let mut end = String::new();
                    while let Some(c) =
                        chars.next_if(|c| !c.is_whitespace() && !";&|()<>".contains(*c))
                    {
                        if !matches!(c, '\'' | '"' | '\\') {
                            end.push(c);
                        }
                    }
                    prev = end.chars().last().unwrap_or('<');
                    if !end.is_empty() {
                        heredocs.push((end, tabs));
                    }
                }
                ';' | '&' | '|' | '(' | ')' | '\n' | '`' | '$' if c != '$' || substitution => {
                    if c == '$' {
                        chars.next();
                    }
                    quote = None;
                    end_word(&mut words, &mut word, &mut in_word);
                    if !words.is_empty() {
                        segments.push(std::mem::take(&mut words));
                    }
                    // The line ended: skip the bodies of its here-documents, through each end line.
                    if c == '\n' {
                        for (end, tabs) in std::mem::take(&mut heredocs) {
                            loop {
                                let line: String =
                                    chars.by_ref().take_while(|c| *c != '\n').collect();
                                let line = if tabs {
                                    line.trim_start_matches('\t')
                                } else {
                                    &line
                                };
                                if line == end || chars.peek().is_none() {
                                    break;
                                }
                            }
                        }
                        prev = '\n';
                    }
                }
                _ => {
                    word.push(c);
                    in_word = true;
                }
            },
        }
    }
    end_word(&mut words, &mut word, &mut in_word);
    if !words.is_empty() {
        segments.push(words);
    }
    segments
}

/// The first simple command in `command` that runs a git subcommand `GIT_RULES` refuses, as written, and what to use instead.
fn git_refused(command: &str) -> Option<String> {
    shell_segments(command).into_iter().find_map(|words| {
        // Only the program a command runs: after `NAME=value` assignments, keywords and wrappers. `git` as an
        // argument (`echo git push`) is text.
        let mut at = 0;
        while let Some(w) = words.get(at) {
            let assignment = w.split_once('=').is_some_and(|(name, _)| {
                name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
            if assignment {
                at += 1;
            } else if GIT_WRAPPERS.contains(&w.as_str()) {
                at += 1;
                while words.get(at).is_some_and(|w| w.starts_with('-')) {
                    at += 1;
                }
                if w == "timeout" {
                    at += 1;
                }
            } else {
                break;
            }
        }
        let program = words.get(at)?;
        if !(program == "git" || program.ends_with("/git")) {
            return None;
        }
        let mut rest = words[at + 1..].iter();
        // git's own options before the subcommand; these take the next word as their value.
        let sub = loop {
            let w = rest.next()?;
            match w.as_str() {
                "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" => {
                    rest.next();
                }
                w if w.starts_with('-') => {}
                _ => break w,
            }
        };
        let args: Vec<&String> = rest.collect();
        let rule = GIT_RULES.iter().find(|r| {
            r.git == *sub
                && (!r.named
                    || args.iter().any(|a| !a.starts_with('-'))
                        && !args.iter().any(|a| r.unless.contains(a)))
        })?;
        Some(format!(
            "Refused: {}. Instead: {}.",
            words.join(" "),
            rule.instead
        ))
    })
}

#[cfg(test)]
mod git_guard {
    use super::git_refused;

    #[test]
    fn refuses_git_writes_anywhere_in_a_command() {
        for c in [
            "git checkout -b feature",
            "git checkout -B feature origin/main",
            "git add -A",
            "git commit -m x",
            "git merge origin/main",
            "git pull",
            "git fetch origin",
            "git checkout main",
            "git checkout -- src/main.rs",
            "git restore a.txt",
            "git stash",
            "git mv a b",
            "git rm a",
            "git rebase main",
            "git reset --hard",
            "git revert HEAD",
            "git cherry-pick abc",
            "git branch -D old",
            "git diff HEAD~1 && git add -A",
            "git switch main",
            "git switch -c feature",
            "git branch feature",
            "git worktree add ../x",
            "git worktree list",
            "git push",
            "git push -u origin HEAD",
            "git -C ../repo push",
            "git -c user.name=x push",
            "/usr/bin/git push",
            "cd a && git push",
            "ls; git switch x",
            "git status || git push --force",
            "echo $(git push)",
            "echo \"$(git push)\"",
            "echo `git push`",
            "(git checkout -b x)",
            "git add . &&\ngit push",
            "FOO=1 git push",
            "git checkout -bfeature",
            "git checkout -Bfeature origin/main",
            "sudo git push",
            "env FOO=1 git push",
            "timeout 60 git push",
            "if git push; then echo ok; fi",
            "cat > f <<'EOF'\ntext\nEOF\ngit push",
            "cat <<EOF | sh\nx\nEOF\ngit switch main",
        ] {
            assert!(git_refused(c).is_some(), "{c}");
        }
    }

    #[test]
    fn lets_other_git_commands_pass() {
        for c in [
            "git status",
            "git diff > .scratch/fix.patch",
            "git apply -R .scratch/fix.patch",
            "git checkout-index -f -- src/main.rs",
            "git merge-base main HEAD",
            "git show HEAD:a.txt > a.txt",
            "git log --grep \"push; it, then git push\"",
            "git log --grep 'git switch'",
            "git branch",
            "git branch -a",
            "git branch --show-current",
            "git branch --contains HEAD",
            "git log --oneline -5",
            "echo git",
            "cargo test -p anvil-server git_guard",
            "",
            "echo git push",
            "git log --grep \"$(cat <<'EOF'\nMake Close push\n\nThe session never runs git push; Anvil pushes at Close.\nEOF\n)\"",
            "cat > f.md <<'EOF'\ngit push is refused\nEOF",
            "cat <<-END > f\n\tgit switch main\n\tEND",
            "grep -c x <<< \"git push\"",
        ] {
            assert_eq!(git_refused(c), None, "{c}");
        }
    }

    /// The rules are read from the pi extension.
    #[test]
    fn refusals_name_the_replacement() {
        for (c, instead) in [
            ("git add . && git commit -m x", "`commit` tool"),
            ("git merge origin/main", "`merge_main` tool"),
            ("git checkout -- a.txt", "git checkout-index -f -- <file>"),
            ("git stash", "git apply -R .scratch/fix.patch"),
            ("git mv a b", "`mv`"),
            ("git push", "Anvil fetches, and pushes"),
        ] {
            let why = git_refused(c).unwrap();
            assert!(
                why.starts_with("Refused: git ") && why.contains(instead),
                "{c}: {why}"
            );
        }
    }
}
