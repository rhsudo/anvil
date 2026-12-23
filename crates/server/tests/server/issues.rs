//! New issue (goals/new-issue, new: no donor test): a New issue terminal session gets Anvil's CLI directory and MCP
//! token in its environment, and its agent proposes the issue through `propose_issue`, which waits for the reader's
//! decision. JSON-RPC through `anvil mcp` to Anvil's socket, as a CLI sends it.

use crate::support;

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use support::{call, serve, stream};

/// Stands in for an agent CLI: writes what reached its environment (never the token itself, only its
/// hash), then waits.
const FAKE: &str = r#"sh -c 'printf "dir=%s\nsession=%s\ntimeout=%s\nponytail=%s\nsum=%s\n" "$CLAUDE_CONFIG_DIR$PI_CODING_AGENT_DIR" "$ANVIL_SESSION" "$MCP_TOOL_TIMEOUT" "$PONYTAIL_DEFAULT_MODE" "$(printf %s "$ANVIL_MCP_TOKEN" | shasum -a 256 | cut -c1-64)" > env.txt; exec cat' fake"#;

struct Anvil {
    dir: tempfile::TempDir,
    base: String,
}

impl Anvil {
    fn cli(&self) -> std::path::PathBuf {
        self.dir.path().join("cli")
    }

    fn socket(&self) -> std::path::PathBuf {
        self.dir.path().join("anvil.sock")
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.cli().join("mcp-key")).unwrap()
    }

    /// The token `session` gets.
    fn own(&self, session: &str) -> String {
        anvil_server::local::cli_dirs::session_token(&self.token(), session)
    }

    /// Its hash, as `FAKE` writes it.
    fn sum(&self, session: &str) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(self.own(session).as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    async fn pool(&self) -> sqlx::SqlitePool {
        sqlx::SqlitePool::connect(&format!(
            "sqlite://{}",
            self.dir.path().join("anvil.db").display()
        ))
        .await
        .unwrap()
    }
}

async fn setup() -> Anvil {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let base = serve(&dir.path().join("anvil.db")).await;
    let (status, _) = call(
        &base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    assert_eq!(status, 200);
    Anvil { dir, base }
}

async fn start(base: &str, kind: &str, cwd: &Path, purpose: &str) -> String {
    let (status, r) = call(
        base,
        "TerminalService/StartTerminal",
        json!({ "kind": kind, "cwd": cwd, "prompt": "Reviews of big PRs are slow", "purpose": purpose }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    r["session"]["id"].as_str().unwrap().to_owned()
}

/// One JSON-RPC request through the relay a CLI runs (`anvil mcp`): its response. A refusal fails the test.
async fn mcp(socket: &Path, token: Option<&str>, session: &str, body: Value) -> Value {
    support::mcp_relay(socket, token, session, &body)
        .await
        .unwrap()
}

fn propose(title: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "propose_issue", "arguments": { "title": title, "body": "Big PRs take long to review." },
                        "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                   "io.modelcontextprotocol/clientCapabilities": {} } } })
}

/// A call of a tool every session has.
fn issue_list() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "issue_list", "arguments": {},
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } })
}

/// The tool's text answer, or the JSON-RPC error message.
fn answer(r: &Value) -> String {
    r["result"]["content"][0]["text"]
        .as_str()
        .or(r["error"]["message"].as_str())
        .unwrap_or_default()
        .to_owned()
}

async fn proposals_until(base: &str, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let mut rx = stream(base, "IssueService/WatchProposals", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            let p = m["proposals"].as_array().cloned().unwrap_or_default();
            if ok(&p) {
                return p;
            }
        }
        panic!("the proposals stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the proposals never got there")
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..100 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn mcp_refuses_calls_without_the_token_or_from_another_session() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let issue = start(&a.base, "claude", work.path(), "issue").await;
    let ordinary = start(&a.base, "claude", work.path(), "").await;
    let token = a.token();

    // No token, or the wrong one: the relay exits with Anvil's reason, and never prints a token.
    for wrong in [None, Some("not-the-token")] {
        let refused = support::mcp_relay(&a.socket(), wrong, &issue, &propose("x"))
            .await
            .unwrap_err();
        assert!(refused.contains("wrong or missing MCP token"), "{refused}");
        assert!(!refused.contains(&token) && !refused.contains("not-the-token"));
    }

    for (session, why) in [
        ("no-such-session", "this session isn't running"),
        (ordinary.as_str(), "only in a running New issue session"),
    ] {
        let r = mcp(&a.socket(), Some(&token), session, propose("x")).await;
        assert!(answer(&r).contains(why), "{session}: {r}");
    }
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM issues")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(n, 0, "a refused call records nothing");
}

#[tokio::test]
async fn the_type_chosen_on_new_issue_reaches_the_session_and_its_issue() {
    let a = setup().await;
    let pool = a.pool().await;
    for (chosen, ty) in [("bug", "bug"), ("idea", "idea"), ("", "work")] {
        let work = tempfile::tempdir().unwrap();
        let (status, r) = call(
            &a.base,
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": work.path(), "prompt": "It breaks", "purpose": "issue",
                    "issueType": chosen }),
        )
        .await;
        assert_eq!(status, 200, "{r}");
        let session = r["session"]["id"].as_str().unwrap().to_owned();
        let (argv,): (String,) = sqlx::query_as("SELECT argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(
            argv.contains(&format!("Use the new-issue skill. Type: {ty}.")),
            "{argv}"
        );
        // The proposal creates the issue with that type; the tool then waits for the reader (not needed here).
        let (socket, t, s) = (a.socket(), a.token(), session.clone());
        let waiting = tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("x")).await });
        let mut got = None;
        for _ in 0..100 {
            got = sqlx::query_scalar::<_, String>("SELECT type FROM issues WHERE session_id = ?")
                .bind(&session)
                .fetch_optional(&pool)
                .await
                .unwrap();
            if got.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(got.as_deref(), Some(ty), "{chosen:?}");
        waiting.abort();
    }
    // A correction needs its goal (its page's form); a type means nothing to an ordinary session.
    let work = tempfile::tempdir().unwrap();
    for (purpose, chosen) in [("issue", "correction"), ("", "bug")] {
        let (status, r) = call(
            &a.base,
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": work.path(), "prompt": "x", "purpose": purpose,
                    "issueType": chosen }),
        )
        .await;
        assert_ne!(status, 200, "{purpose:?} {chosen:?}: {r}");
    }
}

#[tokio::test]
async fn save_as_written_keeps_the_readers_own_issue_with_no_session() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    // A goal whose setup session is still starting has no session yet: the reader's issue is not its.
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g-starting', 'i-other', 'other', 'Other', ?, 'claude', 'setup', 1, 1)",
    )
    .bind(&cwd)
    .execute(&a.pool().await)
    .await
    .unwrap();
    let (status, r) = call(
        &a.base,
        "IssueService/CreateIssue",
        json!({ "cwd": cwd, "type": "bug", "title": "Flaky Queue click", "body": "Hangs after a huge file." }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let issue = &r["issue"];
    let id = issue["id"].as_str().unwrap();
    assert_eq!(
        (
            &issue["type"],
            &issue["state"],
            &issue["title"],
            &issue["body"],
            &issue["cwd"]
        ),
        (
            &json!("bug"),
            &json!("open"),
            &json!("Flaky Queue click"),
            &json!("Hangs after a huge file."),
            &json!(cwd)
        )
    );
    let (status, list) = call(&a.base, "IssueService/ListIssues", json!({})).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["issues"][0]["id"], id, "listed under its repository");
    let (status, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{got}");
    let created = &got["events"][0];
    assert_eq!(
        (&created["action"], &created["actor"]),
        (&json!("created"), &json!("reader"))
    );
    assert_eq!(
        issue["goalId"].as_str().unwrap_or_default(),
        "",
        "no goal of its own"
    );
    // Saved again (as File does first): no conversation to read, so no event for one.
    let (status, r) = call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    let actions: Vec<&str> = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["created", "ready"], "{got}");
    let sessions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM terminals")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(sessions, 0, "no session, no model");

    // A correction comes from its goal's page; a title, a body and a real folder are needed.
    for (ty, title, body, folder) in [
        ("correction", "x", "y", cwd.as_str()),
        ("bug", "", "y", cwd.as_str()),
        ("bug", "x", " ", cwd.as_str()),
        ("bug", "x", "y", "/nonexistent/anvil"),
    ] {
        let (status, r) = call(
            &a.base,
            "IssueService/CreateIssue",
            json!({ "cwd": folder, "type": ty, "title": title, "body": body }),
        )
        .await;
        assert_ne!(status, 200, "{ty} {title:?} {body:?} {folder}: {r}");
    }
}

#[tokio::test]
async fn an_ordinary_terminal_agent_gets_anvils_shared_tools_for_its_launch_only() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let pool = a.pool().await;
    let argv_of = |id: String| {
        let pool = pool.clone();
        async move {
            let (argv,): (String,) = sqlx::query_as("SELECT argv FROM terminals WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            serde_json::from_str::<Vec<String>>(&argv).unwrap()
        }
    };
    let terminal = a.cli().join("terminal");
    let claude = start(&a.base, "claude", work.path(), "").await;
    let pi = start(&a.base, "pi", work.path(), "").await;
    // The server for this launch, before the CLI's own arguments; no secret in argv.
    let config = terminal.join("claude-mcp.json").display().to_string();
    let extension = terminal.join("anvil-mcp.ts").display().to_string();
    for (id, flag, file) in [(&claude, "--mcp-config", &config), (&pi, "-e", &extension)] {
        let argv = argv_of(id.clone()).await;
        let at = argv
            .iter()
            .position(|x| x == flag)
            .unwrap_or_else(|| panic!("{argv:?}"));
        assert_eq!(&argv[at + 1], file);
        assert!(
            at < argv.iter().position(|x| x == "--session-id").unwrap(),
            "{argv:?}"
        );
        assert!(!argv.join(" ").contains(&a.own(id)));
    }
    let entry: Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(
        entry["mcpServers"]["anvil"]["env"]["ANVIL_MCP_TOKEN"],
        "${ANVIL_MCP_TOKEN}"
    );
    let ts = std::fs::read_to_string(&extension).unwrap();
    assert!(
        ts.contains("pi.registerMcpServer(\"anvil\"") && ts.contains("${ANVIL_SESSION}"),
        "{ts}"
    );

    // The shared tools only, and they act as the session.
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                       "io.modelcontextprotocol/clientCapabilities": {} });
    // A session Anvil cannot confirm (not running, or a helper it cannot ask) lists no purpose tools either.
    for session in [claude.as_str(), "no-such-session"] {
        let list = mcp(
            &a.socket(),
            Some(&a.token()),
            session,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta } }),
        )
        .await;
        let names: Vec<String> = list["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("{list}"))
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert!(
            [
                "issue_create",
                "ci_status",
                "review_status",
                "review_findings"
            ]
            .iter()
            .all(|t| names.iter().any(|n| n == t)),
            "{session}: {names:?}"
        );
        assert!(
            !names
                .iter()
                // propose_itsaplan is every session's: the reader decides each write (goal "itsaplan integration").
                .any(|n| (n.starts_with("propose_") && n != "propose_itsaplan")
                    || n == "complete_step"),
            "{session}: {names:?}"
        );
    }
    let created = mcp(
        &a.socket(),
        Some(&a.token()),
        &claude,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "issue_create", "_meta": meta,
                            "arguments": { "type": "bug", "title": "From a terminal", "body": "It works." } } }),
    )
    .await;
    assert!(created["result"]["isError"] != json!(true), "{created}");
    let (actor,): (String,) =
        sqlx::query_as("SELECT session_id FROM issues WHERE title = 'From a terminal'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(actor, claude);
}

#[tokio::test]
async fn new_session_resumes_a_conversation_with_anvils_server() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let pool = a.pool().await;
    let start_with = |kind: &str, purpose: &str, resume: &str| {
        let (base, cwd) = (a.base.clone(), work.path().to_owned());
        let (kind, purpose, resume) = (kind.to_owned(), purpose.to_owned(), resume.to_owned());
        async move {
            call(
                &base,
                "TerminalService/StartTerminal",
                json!({ "kind": kind, "cwd": cwd, "prompt": "ignored", "purpose": purpose, "resume": resume }),
            )
            .await
        }
    };
    for (kind, flag) in [("claude", "--resume"), ("pi", "--session-id")] {
        let (status, r) = start_with(kind, "", "conv-1234_ab.c").await;
        assert_eq!(status, 200, "{r}");
        let id = r["session"]["id"].as_str().unwrap().to_owned();
        let (argv, agent): (String, String) =
            sqlx::query_as("SELECT argv, agent_session_id FROM terminals WHERE id = ?")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let argv: Vec<String> = serde_json::from_str(&argv).unwrap();
        let at = argv.iter().position(|x| x == flag).unwrap();
        assert_eq!(argv[at + 1], "conv-1234_ab.c", "{argv:?}");
        assert!(
            !argv.contains(&"ignored".to_owned()),
            "the prompt is not sent: {argv:?}"
        );
        assert!(
            argv.iter().any(|x| x == "--mcp-config" || x == "-e"),
            "{argv:?}"
        );
        assert_eq!(
            agent, "conv-1234_ab.c",
            "its Resume reopens the same conversation"
        );
    }
    // Only an ordinary agent session, and only an id.
    for (kind, purpose, resume) in [
        ("shell", "", "conv-1"),
        ("claude", "issue", "conv-1"),
        ("claude", "", "conv 1; rm"),
    ] {
        let (status, r) = start_with(kind, purpose, resume).await;
        assert_ne!(status, 200, "{kind} {purpose:?} {resume:?}: {r}");
    }
}

#[tokio::test]
async fn a_proposal_waits_for_the_readers_decision_and_the_agent_gets_it() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let token = a.token();
    let pool = a.pool().await;
    let count = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            let (n,): (i64,) = sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
            n
        }
    };
    assert_eq!(
        count("SELECT COUNT(*) FROM issues").await,
        0,
        "no issue before a proposal"
    );

    // Deny with feedback: the agent hears it and proposes again.
    let (socket, t, s) = (a.socket(), token.clone(), session.clone());
    let first =
        tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("Speed up reviews")).await });
    let p = proposals_until(&a.base, |p| p.len() == 1).await;
    assert_eq!(p[0]["title"], "Speed up reviews");
    assert!(
        p[0]["bodyHtml"]
            .as_str()
            .unwrap()
            .contains("<p>Big PRs take long to review.</p>"),
        "{p:?}"
    );
    assert_eq!(p[0]["n"], 1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!first.is_finished(), "the tool waits for the reader");
    let (status, _) = call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_DENY", "feedback": "Only the Changes tab." }),
    )
    .await;
    assert_eq!(status, 200);
    let text = answer(&first.await.unwrap());
    assert!(
        text.starts_with("denied") && text.contains("Only the Changes tab."),
        "{text}"
    );
    proposals_until(&a.base, <[Value]>::is_empty).await;
    let (progress,): (String,) = sqlx::query_as("SELECT progress FROM issues WHERE session_id = ?")
        .bind(&session)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(progress, "drafted", "a denied proposal is not approved");

    // Approve with feedback.
    let (socket, t, s) = (a.socket(), token.clone(), session.clone());
    let second = tokio::spawn(async move {
        mcp(&socket, Some(&t), &s, propose("Speed up the Changes tab")).await
    });
    let p = proposals_until(&a.base, |p| p.len() == 1).await;
    assert_eq!(p[0]["n"], 2);
    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE_WITH_FEEDBACK", "feedback": "Mention big diffs." }),
    )
    .await;
    let text = answer(&second.await.unwrap());
    assert!(
        text.starts_with("approved with feedback") && text.contains("Mention big diffs."),
        "{text}"
    );

    let (title, progress): (String, String) =
        sqlx::query_as("SELECT title, progress FROM issues WHERE session_id = ?")
            .bind(&session)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (title.as_str(), progress.as_str()),
        ("Speed up the Changes tab", "approved")
    );
    let stages: Vec<(i64, String)> =
        sqlx::query_as("SELECT n, json FROM issue_stages WHERE stage = 'proposal' ORDER BY n")
            .fetch_all(&pool)
            .await
            .unwrap();
    let decisions: Vec<Value> = stages
        .iter()
        .map(|(_, j)| serde_json::from_str(j).unwrap())
        .collect();
    assert_eq!(decisions[0]["decision"], "denied");
    assert_eq!(decisions[1]["decision"], "approved_with_feedback");
    assert_eq!(decisions[1]["feedback"], "Mention big diffs.");

    // A plain approve, from pi.
    let pi = start(&a.base, "pi", work.path(), "issue").await;
    let (socket, t, s) = (a.socket(), token.clone(), pi.clone());
    let third = tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("Another")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": pi, "decision": "DECISION_APPROVE" }),
    )
    .await;
    assert!(answer(&third.await.unwrap()).starts_with("approved:"));
}

#[tokio::test]
async fn a_decision_that_fails_to_save_leaves_the_proposal_waiting() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting = tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("x")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    let pool = a.pool().await;
    sqlx::query("CREATE TRIGGER broken BEFORE UPDATE ON issue_stages BEGIN SELECT RAISE(ABORT, 'disk'); END")
        .execute(&pool)
        .await
        .unwrap();
    let decide = json!({ "sessionId": session, "decision": "DECISION_APPROVE" });
    let (status, _) = call(&a.base, "IssueService/DecideProposal", decide.clone()).await;
    assert_ne!(status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished(), "the agent still waits");
    proposals_until(&a.base, |p| p.len() == 1).await;

    sqlx::query("DROP TRIGGER broken")
        .execute(&pool)
        .await
        .unwrap();
    let (status, _) = call(&a.base, "IssueService/DecideProposal", decide).await;
    assert_eq!(status, 200);
    assert!(answer(&waiting.await.unwrap()).starts_with("approved:"));
}

#[tokio::test]
async fn after_an_anvil_restart_a_running_issue_session_can_propose_at_once() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    // A second Anvil on the same database and helper, asked before its first list of what runs.
    let restarted = anvil_server::local::terminals::Terminals::new(a.pool().await).unwrap();
    let _root = anvil_server::otp::Root::start(Default::default(), vec![restarted.child_spec()])
        .await
        .unwrap();
    assert!(
        restarted
            .purpose_session(&session, anvil_server::local::terminals::Purpose::Issue)
            .await
            .is_some()
    );
}

#[tokio::test]
async fn a_cli_that_goes_away_withdraws_its_waiting_proposal() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting = tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("x")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    // The CLI quits mid-call: its relay dies and the socket closes.
    waiting.abort();
    proposals_until(&a.base, <[Value]>::is_empty).await;
}

#[tokio::test]
async fn pausing_the_session_withdraws_its_waiting_proposal() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting = tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("x")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    let (status, _) = call(
        &a.base,
        "TerminalService/PauseSession",
        json!({ "id": session }),
    )
    .await;
    assert_eq!(status, 200);
    let text = answer(
        &tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .unwrap()
            .unwrap(),
    );
    assert!(text.starts_with("cancelled"), "{text}");
    proposals_until(&a.base, <[Value]>::is_empty).await;
}

/// A session whose token no longer opens Anvil (one started before each had its own) is told how to recover, and
/// resuming it does.
#[tokio::test]
async fn a_session_refused_for_its_token_is_told_to_resume_and_resuming_works() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let env = work.path().join("env.txt");
    until("the fake CLI wrote its environment", || env.exists()).await;

    let refused = support::mcp_relay(&a.socket(), Some("an-old-key"), &session, &propose("x"))
        .await
        .unwrap_err();
    assert!(
        refused.contains("end its CLI and resume it from Anvil"),
        "{refused}"
    );

    for method in ["PauseSession", "ResumeSession"] {
        if method == "ResumeSession" {
            std::fs::remove_file(&env).unwrap();
        }
        let (status, r) = call(
            &a.base,
            &format!("TerminalService/{method}"),
            json!({ "id": session }),
        )
        .await;
        assert_eq!(status, 200, "{method}: {r}");
    }
    let sum = format!("sum={}", a.sum(&session));
    until("the resumed CLI got its own token", || {
        std::fs::read_to_string(&env).is_ok_and(|got| got.contains(&sum))
    })
    .await;
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {
        "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                   "io.modelcontextprotocol/clientCapabilities": {} } } });
    let r = mcp(&a.socket(), Some(&a.token()), &session, list).await;
    assert!(r["result"]["tools"].is_array(), "{r}");
}

/// A session's token opens Anvil only while the session runs: paused or stopped, whoever kept it gets nothing, on a
/// connection already open too. Resumed, the session has its access back.
#[tokio::test]
async fn a_sessions_token_opens_nothing_while_it_is_not_running() {
    use tokio::io::AsyncWriteExt;
    const REFUSED: &str = "this session isn't running";
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let list = issue_list();
    let set = async |method: &str, session: &str| {
        let method = format!("TerminalService/{method}");
        let (status, r) = call(&a.base, &method, json!({ "id": session })).await;
        assert_eq!(status, 200, "{method}: {r}");
    };
    // What a tool call on a new connection hears.
    let calls = async |session: &str| {
        answer(&mcp(&a.socket(), Some(&a.token()), session, list.clone()).await)
    };
    // Whether it comes to be refused (or not): an ordinary session's end, and a resumed CLI, take a moment.
    let becomes = async |session: &str, refused: bool| {
        for _ in 0..100 {
            if calls(session).await.contains(REFUSED) == refused {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{session}: refused never became {refused}");
    };

    let issue = start(&a.base, "claude", work.path(), "issue").await;
    let (_relay, mut stdin, mut lines) =
        support::mcp_relay_open(&a.socket(), &a.token(), &issue, &list).await;
    let open = lines.next_line().await.unwrap().unwrap();
    assert!(!open.contains(REFUSED), "running: {open}");
    for kind in ["stop", "inbox", "plan"] {
        let r = crate::socket::answer(&a.socket(), kind, &issue, &a.own(&issue)).await;
        assert!(!r.is_empty() && !r.contains("error"), "{kind}: {r}");
    }

    set("PauseSession", &issue).await;
    stdin
        .write_all(format!("{list}\n").as_bytes())
        .await
        .unwrap();
    let open = lines.next_line().await.unwrap().unwrap();
    assert!(open.contains(REFUSED), "the open connection: {open}");
    let fresh = calls(&issue).await;
    assert!(fresh.contains(REFUSED), "a new connection: {fresh}");
    for kind in ["stop", "inbox", "plan"] {
        let r = crate::socket::answer(&a.socket(), kind, &issue, &a.own(&issue)).await;
        assert!(r.contains(REFUSED), "{kind}: {r}");
    }

    set("ResumeSession", &issue).await;
    becomes(&issue, false).await;

    let ordinary = start(&a.base, "claude", work.path(), "").await;
    let r = calls(&ordinary).await;
    assert!(!r.contains(REFUSED), "ordinary, running: {r}");
    set("StopTerminal", &ordinary).await;
    becomes(&ordinary, true).await;
}

/// Once agents' access is revoked, a running session's token opens nothing, on a connection already open too, and
/// Restart gives the session a new one.
#[tokio::test]
async fn revoking_agent_access_refuses_a_running_sessions_next_call() {
    use tokio::io::AsyncWriteExt;
    const REFUSED: &str = "end its CLI and resume it from Anvil";
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let issue = start(&a.base, "claude", work.path(), "issue").await;
    let env = work.path().join("env.txt");
    until("the fake CLI wrote its environment", || env.exists()).await;
    let list = issue_list();
    let (old_key, old) = (a.token(), a.own(&issue));
    let (_relay, mut stdin, mut lines) =
        support::mcp_relay_open(&a.socket(), &old_key, &issue, &list).await;
    let open = lines.next_line().await.unwrap().unwrap();
    assert!(!open.contains("refused"), "before: {open}");

    let (status, r) = call(&a.base, "TerminalService/RevokeAgentAccess", json!({})).await;
    assert_eq!((status, &r), (200, &json!({})), "no token in the answer");

    stdin
        .write_all(format!("{list}\n").as_bytes())
        .await
        .unwrap();
    let open = lines.next_line().await.unwrap().unwrap();
    assert!(open.contains(REFUSED), "the open connection: {open}");
    for kind in ["mcp", "stop", "inbox", "plan"] {
        let r = crate::socket::answer(&a.socket(), kind, &issue, &old).await;
        assert!(r.contains(REFUSED), "{kind}: {r}");
        assert!(!r.contains(&old), "{kind}: shows it");
    }

    std::fs::remove_file(&env).unwrap();
    let (status, r) = call(
        &a.base,
        "TerminalService/RestartSession",
        json!({ "id": issue }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let sum = format!("sum={}", a.sum(&issue));
    until("the restarted CLI got its new token", || {
        std::fs::read_to_string(&env).is_ok_and(|got| got.contains(&sum))
    })
    .await;
    let r = answer(&mcp(&a.socket(), Some(&a.token()), &issue, list).await);
    assert!(!r.contains("refused"), "restarted: {r}");
}

/// Signing out of Forgejo ends agents' access too.
#[tokio::test]
async fn signing_out_of_forgejo_revokes_agent_access() {
    let (a, _, _) = signed_in().await;
    let work = tempfile::tempdir().unwrap();
    let issue = start(&a.base, "claude", work.path(), "issue").await;
    let key = a.token();
    let r = answer(&mcp(&a.socket(), Some(&key), &issue, issue_list()).await);
    assert!(!r.contains("refused"), "signed in: {r}");

    let (status, r) = call(&a.base, "AuthService/ClearToken", json!({})).await;
    assert_eq!(status, 200, "{r}");
    let refused = support::mcp_relay(&a.socket(), Some(&key), &issue, &issue_list())
        .await
        .unwrap_err();
    assert!(refused.contains("wrong or missing MCP token"), "{refused}");

    // A key that can't be written: the answer says both that the reader is signed out and that agents aren't.
    let file = a.cli().join("mcp-key");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let (status, r) = call(&a.base, "AuthService/ClearToken", json!({})).await;
    assert_ne!(status, 200, "{r}");
    let why = r["message"].as_str().unwrap();
    assert!(
        why.contains("You are signed out. Agents still have their access"),
        "{why}"
    );
}

#[tokio::test]
async fn a_new_issue_session_gets_anvils_cli_directory_and_token_but_its_row_and_log_do_not() {
    let a = setup().await;
    for kind in ["claude", "pi"] {
        let work = tempfile::tempdir().unwrap();
        let session = start(&a.base, kind, work.path(), "issue").await;
        let env = work.path().join("env.txt");
        until("the fake CLI wrote its environment", || env.exists()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let got = std::fs::read_to_string(&env).unwrap();
        assert!(
            got.contains(&format!("dir={}", a.cli().join(kind).display())),
            "{got}"
        );
        assert!(
            got.contains(&format!("sum={}", a.sum(&session))),
            "its own token: {got}"
        );
        assert!(got.contains(&format!("session={session}")), "{got}");
        let timeout = if kind == "claude" {
            "timeout=86400000"
        } else {
            "timeout=\n"
        };
        assert!(got.contains(timeout), "{got}");
        assert!(got.contains("ponytail=ultra\n"), "{got}");

        let (argv,): (String,) = sqlx::query_as("SELECT argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        assert!(
            !argv.contains(&a.own(&session)),
            "the token is not stored with the session"
        );
        assert!(argv.contains("Use the new-issue skill"), "{argv}");
    }
    // An ordinary session keeps the reader's own setup, with Anvil's token and its id (terminal agents get Anvil's
    // tools); a shell gets neither.
    for kind in ["claude", "pi", "shell"] {
        let work = tempfile::tempdir().unwrap();
        let session = start(&a.base, kind, work.path(), "").await;
        if kind == "shell" {
            let (argv,): (String,) = sqlx::query_as("SELECT argv FROM terminals WHERE id = ?")
                .bind(&session)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
            assert!(!argv.contains("mcp"), "{argv}");
            continue;
        }
        let env = work.path().join("env.txt");
        until("the fake CLI wrote its environment", || env.exists()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let got = std::fs::read_to_string(&env).unwrap();
        assert!(
            got.contains("dir=\n"),
            "{kind}: the reader's own setup: {got}"
        );
        assert!(
            got.contains(&format!("sum={}", a.sum(&session))),
            "{kind}: its own token: {got}"
        );
        assert!(got.contains(&format!("session={session}")), "{kind}: {got}");
    }

    let log = std::fs::read_to_string(a.dir.path().join("pty.log")).unwrap_or_default();
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM terminals")
        .fetch_all(&a.pool().await)
        .await
        .unwrap();
    assert!(
        !log.contains(&a.token()) && ids.iter().all(|id| !log.contains(&a.own(id))),
        "the helper's log never holds the key or a token"
    );
}

// ---- Save, File and the record (PR C) ----

/// A checkout whose origin is `origin` (none when empty), for the session to run in.
fn checkout(origin: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    if !origin.is_empty() {
        git(&["remote", "add", "origin", origin]);
    }
    dir
}

/// A signed-in Anvil (against the Forgejo mock) with the fake CLI as both agent commands.
async fn signed_in() -> (Anvil, String, support::Shared) {
    let a = setup().await;
    let (forge, shared) = support::start().await;
    let (status, r) = call(
        &a.base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let (status, r) = call(
        &a.base,
        "AuthService/SetToken",
        json!({ "token": support::TOKEN }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    (a, forge, shared)
}

/// Runs a session in `cwd` to an approved proposal (with feedback); the issue's id.
async fn approved(a: &Anvil, kind: &str, cwd: &Path) -> (String, String) {
    let session = start(&a.base, kind, cwd, "issue").await;
    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting =
        tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("Speed up reviews")).await });
    let p = proposals_until(&a.base, |p| {
        p.iter().any(|p| p["sessionId"] == session.as_str())
    })
    .await;
    let issue = p
        .iter()
        .find(|p| p["sessionId"] == session.as_str())
        .unwrap()["issueId"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE_WITH_FEEDBACK", "feedback": "Mention big diffs." }),
    )
    .await;
    waiting.await.unwrap();
    (session, issue)
}

#[tokio::test]
async fn save_keeps_the_conversation_from_the_transcript_and_the_readers_feedback() {
    let (a, forge, _) = signed_in().await;
    let work = checkout(&format!("{forge}/rh/anvil.git"));
    let session = start(&a.base, "claude", work.path(), "issue").await;
    // Only an approved issue can be saved: a waiting one has no issue to save yet in the list.
    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting =
        tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("Speed up reviews")).await });
    let p = proposals_until(&a.base, |p| p.len() == 1).await;
    let id = p[0]["issueId"].as_str().unwrap().to_owned();
    let (status, r) = call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    assert_ne!(status, 200, "{r}");
    assert!(
        r["message"].as_str().unwrap().contains("Approve the issue"),
        "{r}"
    );
    let (_, list) = call(&a.base, "IssueService/ListIssues", json!({})).await;
    assert_eq!(list["issues"], json!(null), "a drafted issue is not listed");
    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE_WITH_FEEDBACK", "feedback": "Mention big diffs." }),
    )
    .await;
    waiting.await.unwrap();

    // The CLI's transcript, where Claude Code writes it in Anvil's directory.
    let project = a.cli().join("claude/projects/-some-cwd");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(format!("{session}.jsonl")),
        [
            r#"{"type":"user","message":{"role":"user","content":"Use the new-issue skill. Reviews are slow"}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Which tab?"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"The Changes tab"}]}}"#,
        ]
        .join("\n"),
    )
    .unwrap();

    let (status, r) = call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["issue"]["progress"], "saved");
    assert_eq!(r["issue"]["forgejoRepo"], "rh/anvil");
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    let stage = |name: &str| {
        got["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["stage"] == name)
            .cloned()
            .unwrap()
    };
    assert!(
        stage("interview")["markdown"]
            .as_str()
            .unwrap()
            .contains("**Claude Code:**\n\nWhich tab?"),
        "{got}"
    );
    let final_issue: Value =
        serde_json::from_str(stage("issue")["json"].as_str().unwrap()).unwrap();
    assert_eq!(final_issue["feedback"], "Mention big diffs.");
    let md = got["markdown"].as_str().unwrap();
    for part in [
        "# Speed up reviews",
        "Progress: saved",
        "### Proposal 1: approved with feedback",
        "#### Feedback\n\nMention big diffs.",
        "## Conversation",
        "**You:**\n\nThe Changes tab",
    ] {
        assert!(md.contains(part), "{part} in {md}");
    }
    let (_, list) = call(&a.base, "IssueService/ListIssues", json!({})).await;
    assert_eq!(list["issues"][0]["id"], id.as_str());
}

#[tokio::test]
async fn file_creates_the_issue_once_and_a_refusal_leaves_it_saved_to_retry() {
    let (a, forge, shared) = signed_in().await;
    let work = checkout(&format!("{forge}/rh/anvil.git"));
    let (_, id) = approved(&a, "pi", work.path()).await;
    let create = "POST /api/v1/repos/rh/anvil/issues".to_owned();
    shared.lock().unwrap().refuse.insert(
        create.clone(),
        (403, "You may not create issues here".into()),
    );

    let (status, r) = call(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_ne!(status, 200);
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("You may not create issues here"),
        "{r}"
    );
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(
        got["issue"]["progress"], "saved",
        "a refusal leaves it saved"
    );

    shared.lock().unwrap().refuse.clear();
    let (status, r) = call(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["issue"]["progress"], "filed");
    assert_eq!(
        r["issue"]["forgejoUrl"],
        "http://forge.test/rh/anvil/issues/2"
    );
    let sent: Vec<Value> = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| *c == create)
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(sent.len(), 2, "one refused, one created");
    assert_eq!(sent[1]["title"], "Speed up reviews");
    assert_eq!(sent[1]["body"], "Big PRs take long to review.");
    // Filing again changes nothing.
    call(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .writes
            .iter()
            .filter(|(c, _)| *c == create)
            .count(),
        2
    );
}

#[tokio::test]
async fn an_origin_elsewhere_can_only_be_saved() {
    let (a, _, shared) = signed_in().await;
    let work = checkout("https://github.com/rh/anvil.git");
    let (_, id) = approved(&a, "claude", work.path()).await;
    let (status, r) = call(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_ne!(status, 200);
    assert!(
        r["message"].as_str().unwrap().contains("can only be saved"),
        "{r}"
    );
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(got["issue"]["progress"], "saved");
    assert_eq!(got["issue"]["forgejoRepo"], json!(null));
    assert!(
        shared.lock().unwrap().writes.is_empty(),
        "nothing sent to Forgejo"
    );
}

#[tokio::test]
async fn two_files_at_once_create_one_issue() {
    let (a, forge, shared) = signed_in().await;
    let work = checkout(&format!("{forge}/rh/anvil.git"));
    let (_, id) = approved(&a, "claude", work.path()).await;
    shared.lock().unwrap().slow_issue_ms = 500;
    let file = || {
        let (base, id) = (a.base.clone(), id.clone());
        tokio::spawn(
            async move { call(&base, "IssueService/FileIssue", json!({ "id": id })).await },
        )
    };
    let (one, two) = (file(), file());
    let (one, two) = (one.await.unwrap(), two.await.unwrap());
    let mut statuses = [one.0, two.0];
    statuses.sort();
    assert_eq!(statuses[0], 200, "{one:?} {two:?}");
    assert_ne!(statuses[1], 200, "{one:?} {two:?}");
    let refused = if one.0 == 200 { two.1 } else { one.1 };
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("already being filed"),
        "{refused}"
    );
    let creates = shared
        .lock()
        .unwrap()
        .writes
        .iter()
        .filter(|(c, _)| c == "POST /api/v1/repos/rh/anvil/issues")
        .count();
    assert_eq!(creates, 1);
}

#[tokio::test]
async fn an_unreadable_transcript_keeps_the_conversation_already_saved() {
    let (a, _, _) = signed_in().await;
    let work = checkout("");
    let (session, id) = approved(&a, "claude", work.path()).await;
    let project = a.cli().join("claude/projects/-cwd");
    std::fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("{session}.jsonl"));
    std::fs::write(
        &file,
        r#"{"type":"user","message":{"role":"user","content":"Reviews are slow"}}"#,
    )
    .unwrap();
    call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    std::fs::write(&file, "{\"type\":\"something-new\"}\ngarbage").unwrap();
    let (status, r) = call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert!(
        got["markdown"]
            .as_str()
            .unwrap()
            .contains("Reviews are slow"),
        "{got}"
    );
}

/// The ledger (goals/workflow-in-app, group 1): a saved issue's state, type, comments and history, live.
#[tokio::test]
async fn a_saved_issue_keeps_its_history_and_its_watchers_see_each_change() {
    let (a, _, _) = signed_in().await;
    let work = checkout("");
    let (session, id) = approved(&a, "claude", work.path()).await;
    let state = |to: &str, extra: Value| {
        let mut body = json!({ "id": id, "state": to });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        call(&a.base, "IssueService/SetIssueState", body)
    };
    let (status, r) = state("parked", json!({ "reason": "later" })).await;
    assert_ne!(status, 200, "a proposal has no state yet: {r}");
    call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;

    let mut watch = stream(&a.base, "IssueService/WatchIssue", json!({ "id": id })).await;
    let first = watch.recv().await.unwrap();
    assert_eq!(first["issue"]["issue"]["state"], "open", "{first}");
    assert_eq!(first["issue"]["issue"]["type"], "work");
    call(
        &a.base,
        "IssueService/AddIssueComment",
        json!({ "id": id, "body": "Seen on the **Changes** tab." }),
    )
    .await;
    let next = tokio::time::timeout(Duration::from_secs(5), watch.recv())
        .await
        .expect("the comment reaches the watcher")
        .unwrap();
    let last = next["issue"]["events"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["action"], "comment", "{next}");
    assert!(
        last["toJson"]
            .as_str()
            .unwrap()
            .contains("Seen on the **Changes** tab.")
    );
    // The page shows a comment as markdown, rendered by the server.
    assert!(
        last["bodyHtml"]
            .as_str()
            .unwrap_or_default()
            .contains("<strong>Changes</strong>"),
        "{last}"
    );

    for (to, extra, refusal) in [
        ("closed", json!({}), "evidence"),
        (
            "closed",
            json!({ "evidenceKind": "note", "evidence": " " }),
            "evidence",
        ),
        ("parked", json!({ "reason": "  " }), "reason"),
        ("open", json!({}), "already open"),
    ] {
        let (status, r) = state(to, extra).await;
        assert_ne!(status, 200, "{to}: {r}");
        assert!(
            r["message"].as_str().unwrap().contains(refusal),
            "{to}: {r}"
        );
    }
    for (to, extra) in [
        ("parked", json!({ "reason": "after the redesign" })),
        ("open", json!({})),
        ("in_progress", json!({})),
        (
            "closed",
            json!({ "evidenceKind": "note", "evidence": "Fixed by hand." }),
        ),
    ] {
        let (status, r) = state(to, extra).await;
        assert_eq!(status, 200, "{to}: {r}");
        assert_eq!(r["issue"]["state"], to);
    }
    let (status, r) = call(
        &a.base,
        "IssueService/SetIssueType",
        json!({ "id": id, "type": "bug" }),
    )
    .await;
    assert_eq!((status, &r["issue"]["type"]), (200, &json!("bug")), "{r}");

    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    let events: Vec<(String, String, String)> = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let s = |k: &str| e[k].as_str().unwrap_or_default().to_owned();
            (s("action"), s("actor"), s("actorRef"))
        })
        .collect();
    let reader = |a: &str| (a.to_owned(), "reader".to_owned(), String::new());
    assert_eq!(
        events,
        [
            ("proposed".to_owned(), "session".to_owned(), session.clone()),
            reader("decided"),
            reader("ready"),
            reader("saved"),
            reader("comment"),
            reader("state"),
            reader("state"),
            reader("state"),
            reader("state"),
            reader("type"),
        ]
    );
    assert_eq!(got["evidence"][0]["kind"], "note");
    assert_eq!(got["evidence"][0]["text"], "Fixed by hand.");
    let md = got["markdown"].as_str().unwrap();
    for part in [
        "Type: bug",
        "State: closed",
        "Closed with (note): Fixed by hand.",
        "## History",
    ] {
        assert!(md.contains(part), "{part} in {md}");
    }

    call(&a.base, "IssueService/ArchiveIssue", json!({ "id": id })).await;
    let (_, list) = call(&a.base, "IssueService/ListIssues", json!({})).await;
    assert_eq!(
        list["issues"],
        json!(null),
        "an archived issue is not listed"
    );
    let (status, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "an archived issue is kept: {got}");
    assert_ne!(got["issue"]["archivedMs"], json!(null));
}

/// Proposing again in a session whose issue is saved makes it a proposal again: no state until it is saved again, and
/// the state it had is kept in the event.
#[tokio::test]
async fn a_saved_issue_proposed_again_has_no_state_until_saved_again() {
    let (a, _, _) = signed_in().await;
    let work = checkout("");
    let (session, id) = approved(&a, "claude", work.path()).await;
    call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    let (status, r) = call(
        &a.base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "parked", "reason": "later" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting =
        tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("Speed up diffs")).await });
    proposals_until(&a.base, |p| {
        p.iter().any(|p| p["sessionId"] == session.as_str())
    })
    .await;
    let (_, got) = call(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_eq!(got["issue"]["progress"], "drafted");
    assert_eq!(
        got["issue"]["state"],
        json!(null),
        "a proposal has no state: {got}"
    );
    let (status, r) = call(
        &a.base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "open" }),
    )
    .await;
    assert_ne!(status, 200, "{r}");
    let proposed = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|e| e["action"] == "proposed")
        .unwrap();
    let from: Value = serde_json::from_str(proposed["fromJson"].as_str().unwrap()).unwrap();
    assert_eq!(from["state"], "parked", "{proposed}");

    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE" }),
    )
    .await;
    waiting.await.unwrap();
    let (_, r) = call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    assert_eq!(r["issue"]["state"], "open", "{r}");
}

/// A PR linked by hand (goals/workflow-in-app, group 2): its merge, noticed when the issue's page opens, closes the
/// issue as Forgejo with the PR as evidence, once.
#[tokio::test]
async fn a_linked_pr_merging_closes_the_issue_once_as_forgejo() {
    let (a, forge, shared) = signed_in().await;
    let work = checkout("");
    let (_, id) = approved(&a, "claude", work.path()).await;
    call(&a.base, "IssueService/SaveIssue", json!({ "id": id })).await;
    shared.lock().unwrap().prs.push(support::pr(
        &forge,
        "rh/anvil",
        3,
        "rh",
        "2026-12-07T10:00:00Z",
        "h3",
    ));
    let url = format!("{forge}/rh/anvil/pulls/3");
    let (status, r) = call(
        &a.base,
        "IssueService/LinkIssuePr",
        json!({ "id": id, "url": "https://elsewhere.test/rh/anvil/pulls/3" }),
    )
    .await;
    assert_ne!(status, 200, "a PR on another host: {r}");
    let (status, r) = call(
        &a.base,
        "IssueService/LinkIssuePr",
        json!({ "id": id, "url": url }),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    let open = |what: &'static str| {
        let (base, id) = (a.base.clone(), id.clone());
        async move {
            let mut watch = stream(&base, "IssueService/WatchIssue", json!({ "id": id })).await;
            let first = watch.recv().await.unwrap();
            // The check runs after the first read: give it the time a read of the mock takes.
            tokio::time::timeout(Duration::from_secs(2), watch.recv())
                .await
                .map_or(first, |next| next.expect(what))
        }
    };
    let got = open("an open PR").await;
    assert_eq!(got["issue"]["links"][0]["number"], "3", "{got}");
    assert_eq!(got["issue"]["issue"]["state"], "open", "unmerged: {got}");

    shared.lock().unwrap().prs[0]["merged"] = json!(true);
    let got = open("the merge").await;
    let i = &got["issue"];
    assert_eq!(i["issue"]["state"], "closed", "{got}");
    assert_eq!(
        (&i["evidence"][0]["kind"], &i["evidence"][0]["reference"]),
        (&json!("pr"), &json!(url))
    );
    let closes = |i: &Value| {
        i["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| {
                e["action"] == "state" && e["actor"] == "system" && e["actorRef"] == "forgejo"
            })
            .count()
    };
    assert_eq!(closes(i), 1);
    let again = open("nothing more").await;
    assert_eq!(closes(&again["issue"]), 1, "closed once: {again}");
}

#[tokio::test]
async fn a_new_issue_session_is_named_by_the_issue_it_proposed() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let (socket, t, s) = (a.socket(), a.token(), session.clone());
    let waiting =
        tokio::spawn(async move { mcp(&socket, Some(&t), &s, propose("Faster reviews")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    let mut rx = stream(&a.base, "TerminalService/WatchTerminals", json!({})).await;
    let named = async {
        while let Some(m) = rx.recv().await {
            let me = m["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|x| x["id"] == session.as_str());
            if let Some(title) = me.and_then(|x| x["title"].as_str())
                && title.ends_with(": Faster reviews")
            {
                return title.to_owned();
            }
        }
        panic!("the terminals stream ended");
    };
    let title = tokio::time::timeout(Duration::from_secs(10), named)
        .await
        .expect("the session was never named by its issue");
    assert!(
        title.chars().next().is_some_and(char::is_uppercase),
        "{title}"
    );
    waiting.abort();
}

#[tokio::test]
async fn filed_on_itsaplan() {
    let (a, forge, _) = signed_in().await;
    let itsaplan = support::itsaplan::fake().await;
    let (status, r) = call(
        &a.base,
        "ItsaplanService/SignIn",
        json!({ "url": itsaplan.url, "key": support::itsaplan::key() }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let linked = checkout(&format!("{forge}/rh/anvil.git"));
    let path = linked.path().to_string_lossy().into_owned();
    let (status, r) = call(&a.base, "LocalService/AddRepo", json!({ "path": path })).await;
    assert_eq!(status, 200, "{r}");
    let path = r["path"].as_str().unwrap().to_owned();
    let (status, r) = call(
        &a.base,
        "ItsaplanService/LinkRepository",
        json!({ "path": path, "project": "core.ANV" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    // A linked repository's issue files in its itsaplan project, not on Forgejo.
    let (_, r) = call(
        &a.base,
        "IssueService/CreateIssue",
        json!({ "cwd": path, "type": "work", "title": "Read the board", "body": "Columns **and** cards." }),
    )
    .await;
    let id = r["issue"]["id"].as_str().unwrap().to_owned();
    assert_eq!(r["issue"]["itsaplanProject"], "core.ANV", "{r}");
    // Its comments, made before it is filed, follow it there oldest first.
    for body in ["First thought.", "Decided: **columns** first."] {
        let (status, r) = call(
            &a.base,
            "IssueService/AddIssueComment",
            json!({ "id": id, "body": body }),
        )
        .await;
        assert_eq!(status, 200, "{r}");
    }
    assert_eq!(
        r["issue"].get("forgejoRepo"),
        None,
        "Forgejo is not offered: {r}"
    );
    let (status, r) = call(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["issue"]["progress"], "filed", "{r}");
    assert_eq!(
        (&r["issue"]["itsaplanKey"], &r["issue"]["itsaplanId"]),
        (&json!("ANV-40"), &json!("40")),
        "{r}"
    );
    assert_eq!(r["issue"].get("forgejoUrl"), None, "{r}");
    assert_eq!(
        itsaplan.writes.lock().unwrap()[0],
        (
            "POST /projects/core.ANV/issues".to_owned(),
            json!({ "title": "Read the board", "description": "Columns **and** cards.", "columnId": 10, "typeId": 3 })
        ),
        "made once, in the first backlog column, as a Task (Anvil's work)"
    );
    let comments: Vec<(String, String)> = itsaplan.writes.lock().unwrap()[1..]
        .iter()
        .map(|(what, b)| {
            (
                what.clone(),
                b["body"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(comments.len(), 2, "{comments:?}");
    for ((what, body), want) in comments
        .iter()
        .zip(["First thought.", "Decided: **columns** first."])
    {
        assert_eq!(what, "POST /issues/40/comments");
        assert!(
            body.starts_with("*From Anvil, ") && body.ends_with(want),
            "{body}"
        );
    }
    // Filed is filed: a second click writes nothing more, and the history says where it went.
    call(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_eq!(itsaplan.writes.lock().unwrap().len(), 3);
    let mut rx = stream(&a.base, "IssueService/WatchIssue", json!({ "id": id })).await;
    let h = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(h.to_string().contains("ANV-40"), "{h}");

    // A repository that is not linked still files on Forgejo.
    let other = checkout(&format!("{forge}/rh/anvil.git"));
    let (_, r) = call(
        &a.base,
        "IssueService/CreateIssue",
        json!({ "cwd": other.path(), "type": "bug", "title": "Elsewhere", "body": "x" }),
    )
    .await;
    assert_eq!(r["issue"]["forgejoRepo"], "rh/anvil", "{r}");
    assert_eq!(r["issue"].get("itsaplanProject"), None, "{r}");
}

/// issue_list lists this repository's issues from Anvil's records, filtered by lane name, state, type, filed and goal:
/// each with its id, key, title, type, state, lane and priority. Another folder's issues are never listed.
#[tokio::test]
async fn issue_list_filters_by_lane_state_type_filed_and_goal() {
    let a = setup().await;
    let (work, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let session = start(&a.base, "claude", work.path(), "").await;
    let mut ids = vec![];
    for (cwd, kind, title) in [
        (work.path(), "bug", "Board columns flicker"),
        (work.path(), "work", "Read the board"),
        (work.path(), "idea", "Board themes"),
        (other.path(), "bug", "Elsewhere"),
    ] {
        let (status, r) = call(
            &a.base,
            "IssueService/CreateIssue",
            json!({ "cwd": cwd, "type": kind, "title": title, "body": "B." }),
        )
        .await;
        assert_eq!(status, 200, "{r}");
        ids.push(r["issue"]["id"].as_str().unwrap().to_owned());
    }
    set_lane(&a.base, work.path(), &ids[1], "Workflow into Anvil", "high").await;
    ok(
        &a.base,
        "IssueService/SetIssueReady",
        json!({ "id": ids[1], "ready": true }),
    )
    .await;
    let pool = a.pool().await;
    sqlx::query(
        "INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key) VALUES (?, 12, 'ANV-12')",
    )
    .bind(&ids[1])
    .execute(&pool)
    .await
    .unwrap();
    for (sql, id) in [
        ("UPDATE issues SET progress = 'filed' WHERE id = ?", &ids[1]),
        ("UPDATE issues SET state = 'parked' WHERE id = ?", &ids[2]),
        (
            "UPDATE issues SET goal_id = 'goal-abc123' WHERE id = ?",
            &ids[0],
        ),
        (
            "UPDATE issues SET automated = 1, ready = 0, groomed = '' WHERE id = ?",
            &ids[0],
        ),
    ] {
        sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
    }
    let list = |args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "issue_list", "arguments": args,
                            "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                       "io.modelcontextprotocol/clientCapabilities": {} } } });
            answer(&mcp(&socket, Some(&token), &session, body).await)
        }
    };
    let ids_of = |text: String| -> Vec<String> {
        ids.iter()
            .filter(|id| text.contains(id.as_str()))
            .cloned()
            .collect()
    };
    let all = list(json!({})).await;
    assert_eq!(ids_of(all.clone()), ids[..3], "this repository only: {all}");
    assert!(
        all.contains(&format!(
            "- {} \"Read the board\": work, open, ready for work (the reader created it); lane Workflow into Anvil, \
             priority high, itsaplan ANV-12",
            ids[1]
        )),
        "{all}"
    );
    assert!(
        all.contains(&format!(
            "- {} \"Board columns flicker\": bug, open, automated, not ready;",
            ids[0]
        )),
        "{all}"
    );
    let by = |args: Value| async { ids_of(list(args).await) };
    assert_eq!(
        by(json!({ "lane": "workflow into anvil" })).await,
        [ids[1].clone()]
    );
    assert_eq!(
        by(json!({ "lane": "no lane" })).await,
        [ids[0].clone(), ids[2].clone()]
    );
    assert_eq!(by(json!({ "state": "parked" })).await, [ids[2].clone()]);
    assert_eq!(by(json!({ "type": "bug" })).await, [ids[0].clone()]);
    assert_eq!(by(json!({ "filed": true })).await, [ids[1].clone()]);
    assert_eq!(
        by(json!({ "filed": false })).await,
        [ids[0].clone(), ids[2].clone()]
    );
    assert_eq!(by(json!({ "goal": "goal-abc" })).await, [ids[0].clone()]);
    assert!(
        list(json!({ "type": "bug", "state": "parked" }))
            .await
            .contains("\nNo issue in this repository matches."),
    );
    // A wrong state or type is refused, naming the right ones, never answered with "no issue".
    let got = list(json!({ "state": "Open" })).await;
    assert!(got.starts_with("No state Open: open, in_progress"), "{got}");
    let got = list(json!({ "type": "Bug" })).await;
    assert!(got.starts_with("No type Bug: bug, "), "{got}");
}

/// A session finds issues by id prefix, itsaplan key or title words, each with its id, title, type, state, key, lane
/// and priority; issue_history takes a prefix or a key, and refuses a prefix that names several issues.
#[tokio::test]
async fn issue_find_by_prefix_title_or_key() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "").await;
    let mut ids = vec![];
    for (kind, title) in [("bug", "Board columns flicker"), ("work", "Read the board")] {
        let (status, r) = call(
            &a.base,
            "IssueService/CreateIssue",
            json!({ "cwd": work.path(), "type": kind, "title": title, "body": "B." }),
        )
        .await;
        assert_eq!(status, 200, "{r}");
        ids.push(r["issue"]["id"].as_str().unwrap().to_owned());
    }
    set_lane(&a.base, work.path(), &ids[1], "Workflow into Anvil", "high").await;
    sqlx::query(
        "INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key) VALUES (?, 12, 'ANV-12')",
    )
    .bind(&ids[1])
    .execute(&a.pool().await)
    .await
    .unwrap();
    let tool = |name: &'static str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args,
                            "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                       "io.modelcontextprotocol/clientCapabilities": {} } } });
            answer(&mcp(&socket, Some(&token), &session, body).await)
        }
    };
    let read = format!(
        "- {} \"Read the board\": work, open, ready for work (the reader created it); lane Workflow into Anvil, \
         priority high, itsaplan ANV-12",
        ids[1]
    );
    // By key (any case), by an id prefix, and by title words in any order.
    assert_eq!(tool("issue_find", json!({ "query": "anv-12" })).await, read);
    assert_eq!(
        tool("issue_find", json!({ "query": &ids[1][..8] })).await,
        read
    );
    assert_eq!(
        tool("issue_find", json!({ "query": "board read" })).await,
        read
    );
    let both = tool("issue_find", json!({ "query": "Board" })).await;
    assert_eq!(both.lines().count(), 2, "{both}");
    assert!(
        both.contains(&format!(
            "- {} \"Board columns flicker\": bug, open, ready for work (the reader created it); no lane",
            ids[0]
        )),
        "{both}"
    );
    assert!(
        tool("issue_find", json!({ "query": "nothing like it" }))
            .await
            .starts_with("No issue")
    );

    // issue_history: a key or a prefix is enough.
    for named in ["ANV-12", &ids[1][..8]] {
        let md = tool("issue_history", json!({ "id": named })).await;
        assert!(md.contains("Read the board"), "{named}: {md}");
    }
    // So for the tools that change an issue: issue_comment by key, then by prefix.
    for (named, body) in [("anv-12", "By its key."), (&ids[1][..8], "By a prefix.")] {
        let r = tool("issue_comment", json!({ "id": named, "body": body })).await;
        assert_eq!(r, "commented.", "{named}");
    }
    let md = tool("issue_history", json!({ "id": &ids[1] })).await;
    assert!(
        md.contains("By its key.") && md.contains("By a prefix."),
        "{md}"
    );
    // A prefix that fits several (here the empty one) is refused, each named.
    let many = tool("issue_history", json!({ "id": "" })).await;
    assert!(
        many.contains("names 2 issues") && many.contains("Read the board"),
        "{many}"
    );
    // An archived issue is still found by its key.
    let (status, r) = call(
        &a.base,
        "IssueService/ArchiveIssue",
        json!({ "id": &ids[1] }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let md = tool("issue_history", json!({ "id": "anv-12" })).await;
    assert!(md.contains("Read the board"), "{md}");
}

/// An issue's stats come from its history: each stretch in a state, each state's total, and lead and cycle time once
/// closed; GetIssue carries them and the `timings` tool answers them as JSON.
#[tokio::test]
async fn an_issue_has_its_time_in_each_state_and_its_lead_and_cycle_time() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "").await;
    let (_, r) = call(
        &a.base,
        "IssueService/CreateIssue",
        json!({ "cwd": work.path(), "type": "work", "title": "Time it", "body": "B." }),
    )
    .await;
    let id = r["issue"]["id"].as_str().unwrap().to_owned();
    let set = |state: &'static str| {
        let (base, id) = (a.base.clone(), id.clone());
        async move {
            let (status, r) = call(
                &base,
                "IssueService/SetIssueState",
                json!({ "id": id, "state": state, "evidenceKind": "note", "evidence": "Done." }),
            )
            .await;
            assert_eq!(status, 200, "{r}");
        }
    };
    let stats = || {
        let (base, id) = (a.base.clone(), id.clone());
        async move {
            call(&base, "IssueService/GetIssue", json!({ "id": id }))
                .await
                .1["stats"]
                .clone()
        }
    };
    let open = stats().await;
    assert_eq!(open["timeline"][0]["state"], "open", "{open}");
    assert!(
        open.get("leadMs").is_none(),
        "not closed: no lead time: {open}"
    );

    set("in_progress").await;
    set("closed").await;
    let s = stats().await;
    let states: Vec<&str> = s["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["open", "in_progress", "closed"], "{s}");
    let at = |i: usize, k: &str| {
        s["timeline"][i][k]
            .as_str()
            .map_or(0, |v| v.parse::<i64>().unwrap())
    };
    assert_eq!(at(0, "endedMs"), at(1, "startedMs"), "{s}");
    assert_eq!(
        at(2, "endedMs"),
        at(2, "startedMs"),
        "the final state is a point: {s}"
    );
    let ms = |k: &str| s[k].as_str().map_or(0, |v| v.parse::<i64>().unwrap());
    assert_eq!(
        ms("cycleMs"),
        at(2, "startedMs") - at(1, "startedMs"),
        "{s}"
    );
    assert_eq!(s["totals"].as_array().unwrap().len(), 3, "{s}");
    // Lists carry the same, for their compact line.
    let (_, list) = call(&a.base, "IssueService/ListIssues", json!({})).await;
    let listed = list["issues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id.as_str())
        .unwrap();
    assert_eq!(listed["stats"]["timeline"], s["timeline"], "{listed}");
    assert_eq!(listed["stats"]["leadMs"], s["leadMs"], "{listed}");

    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "timings", "arguments": { "id": &id[..8] },
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } });
    let got: Value = serde_json::from_str(&answer(
        &mcp(&a.socket(), Some(&a.token()), &session, body).await,
    ))
    .unwrap();
    assert_eq!(got["issue"], id.as_str());
    assert_eq!(got["timeline"][1]["state"], "in_progress", "{got}");
    assert_eq!(
        got["lead_ms"].as_i64().unwrap(),
        at(2, "startedMs") - at(0, "startedMs"),
        "{got}"
    );
}

/// A closed issue's final state is a point in time: its `timings` totals are the same at two reads, and its last
/// stretch ends where it starts.
#[tokio::test]
async fn a_closed_issues_final_state_stops_counting() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "").await;
    let (_, r) = call(
        &a.base,
        "IssueService/CreateIssue",
        json!({ "cwd": work.path(), "type": "work", "title": "Stop it", "body": "B." }),
    )
    .await;
    let id = r["issue"]["id"].as_str().unwrap().to_owned();
    let (status, r) = call(
        &a.base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "closed", "evidenceKind": "note", "evidence": "Done." }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let timings = || async {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "timings", "arguments": { "id": &id },
                        "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                   "io.modelcontextprotocol/clientCapabilities": {} } } });
        serde_json::from_str::<Value>(&answer(
            &mcp(&a.socket(), Some(&a.token()), &session, body).await,
        ))
        .unwrap()
    };
    let first = timings().await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let second = timings().await;
    assert_eq!(first["totals"], second["totals"], "{first} {second}");
    let last = first["timeline"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["state"], "closed", "{first}");
    assert_eq!(last["ended_ms"], last["started_ms"], "{first}");
}

// ---- Lanes and priorities are Anvil's own ----

async fn ok(base: &str, method: &str, body: Value) -> Value {
    let (status, r) = call(base, method, body.clone()).await;
    assert_eq!(status, 200, "{method} {body}: {r}");
    r
}

async fn refused(base: &str, method: &str, body: Value) -> String {
    let (status, r) = call(base, method, body.clone()).await;
    assert_ne!(status, 200, "{method} {body} should be refused: {r}");
    r.to_string()
}

/// `(name, position)` of each of `cwd`'s lanes, in order.
async fn lanes(base: &str, cwd: &Path) -> Vec<(String, i64)> {
    let r = ok(base, "IssueService/ListLanes", json!({ "cwd": cwd })).await;
    r["lanes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| {
            (
                l["name"].as_str().unwrap().to_owned(),
                l["position"].as_i64().unwrap_or_default(),
            )
        })
        .collect()
}

/// `(lane, priority)` of an issue.
async fn planning(base: &str, id: &str) -> (String, String) {
    let r = ok(base, "IssueService/GetIssue", json!({ "id": id })).await;
    let s = |k: &str| r["issue"][k].as_str().unwrap_or_default().to_owned();
    (s("lane"), s("priority"))
}

async fn new_issue(base: &str, cwd: &Path, title: &str) -> String {
    let r = ok(
        base,
        "IssueService/CreateIssue",
        json!({ "cwd": cwd, "type": "work", "title": title, "body": "B." }),
    )
    .await;
    r["issue"]["id"].as_str().unwrap().to_owned()
}

/// With no itsaplan at all, a repository has its own lanes, in the order made; a name it has (in any case) and "No lane"
/// are refused. An issue takes one of its repository's lanes and a priority, and both clear; another repository's
/// lane and a priority that isn't one are refused.
#[tokio::test]
async fn lanes_and_priorities_are_anvils_own() {
    let a = setup().await;
    let (work, other) = (checkout(""), checkout(""));
    let lane = |cwd: &Path, name: &str| {
        let (base, cwd, name) = (a.base.clone(), cwd.to_owned(), name.to_owned());
        async move {
            ok(
                &base,
                "IssueService/CreateLane",
                json!({ "cwd": cwd, "name": name }),
            )
            .await["lane"]["id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let now = lane(work.path(), "Now").await;
    let later = lane(work.path(), "Later").await;
    let elsewhere = lane(other.path(), "Elsewhere").await;
    assert_eq!(
        lanes(&a.base, work.path()).await,
        [("Now".into(), 0), ("Later".into(), 1)]
    );
    for name in ["now", " LATER ", "no lane", ""] {
        refused(
            &a.base,
            "IssueService/CreateLane",
            json!({ "cwd": work.path(), "name": name }),
        )
        .await;
    }
    assert_eq!(lanes(&a.base, work.path()).await.len(), 2);

    let id = new_issue(&a.base, work.path(), "Sort the board").await;
    assert_eq!(planning(&a.base, &id).await, ("".into(), "".into()));
    let set =
        |lane: &str, priority: &str| json!({ "id": id, "laneId": lane, "priority": priority });
    ok(&a.base, "IssueService/SetIssueLane", set(&later, "High")).await;
    assert_eq!(
        planning(&a.base, &id).await,
        ("Later".into(), "high".into())
    );
    ok(&a.base, "IssueService/SetIssueLane", set(&now, "")).await;
    assert_eq!(planning(&a.base, &id).await, ("Now".into(), "".into()));
    ok(&a.base, "IssueService/SetIssueLane", set("0", "low")).await;
    assert_eq!(planning(&a.base, &id).await, ("".into(), "low".into()));

    let r = refused(&a.base, "IssueService/SetIssueLane", set(&elsewhere, "low")).await;
    assert!(r.contains("another repository's"), "{r}");
    let r = refused(&a.base, "IssueService/SetIssueLane", set(&now, "soon")).await;
    assert!(r.contains("No priority"), "{r}");
    assert_eq!(planning(&a.base, &id).await, ("".into(), "low".into()));
}

/// The lanes kept before Anvil had its own (an itsaplan issue's, one set for its filing) become lanes and issues'
/// lanes at start, even for an issue whose folder is gone (in the repository its itsaplan project is linked to). A
/// lane changed or cleared since is kept as it is at the next start.
#[tokio::test]
async fn the_backfill_survives_a_gone_folder_and_later_edits() {
    let a = setup().await;
    let work = checkout("");
    let gone = checkout("");
    let main = String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(work.path())
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    let (planned, filed, polish) = (
        new_issue(&a.base, work.path(), "Planned").await,
        new_issue(&a.base, gone.path(), "Filed from a worktree").await,
        new_issue(&a.base, work.path(), "Polish").await,
    );
    drop(gone);
    let pool = a.pool().await;
    for (sql, binds) in [
        (
            "INSERT INTO itsaplan_links (path, project_id, project_key, project_name, linked_ms) \
             VALUES (?, 3, 'core.ANV', 'Anvil', 1)",
            vec![main.as_str()],
        ),
        (
            "INSERT INTO issue_lanes (issue_id, lane_id, lane, priority) VALUES (?, 7, 'Workflow', 'high')",
            vec![&planned],
        ),
        (
            "INSERT INTO issue_lanes (issue_id, lane_id, lane, priority) VALUES (?, 9, 'Polish', 'low')",
            vec![&polish],
        ),
        (
            "INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key, lane_id, lane, priority) \
             VALUES (?, 12, 'ANV-12', 7, 'Workflow', 'medium')",
            vec![&filed],
        ),
    ] {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind(b);
        }
        q.execute(&pool).await.unwrap();
    }
    let db = a.dir.path().join("anvil.db");
    let base = serve(&db).await;
    let mut names: Vec<String> = lanes(&base, work.path())
        .await
        .into_iter()
        .map(|l| l.0)
        .collect();
    names.sort();
    assert_eq!(names, ["Polish", "Workflow"]);
    let id_of = |name: &'static str| {
        let base = base.clone();
        let cwd = work.path().to_owned();
        async move {
            ok(&base, "IssueService/ListLanes", json!({ "cwd": cwd })).await["lanes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["name"] == name)
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    // The gone folder's issue is in the linked repository's lane, not one of its own.
    let filed_lane =
        ok(&base, "IssueService/GetIssue", json!({ "id": filed })).await["issue"]["laneId"].clone();
    assert_eq!(filed_lane, json!(id_of("Workflow").await));
    assert_eq!(
        planning(&base, &planned).await,
        ("Workflow".into(), "high".into())
    );
    assert_eq!(
        planning(&base, &filed).await,
        ("Workflow".into(), "medium".into())
    );
    assert_eq!(
        planning(&base, &polish).await,
        ("Polish".into(), "low".into())
    );

    // Edited since: moved to another lane, and cleared.
    let polish_lane = id_of("Polish").await;
    ok(
        &base,
        "IssueService/SetIssueLane",
        json!({ "id": planned, "laneId": polish_lane, "priority": "low" }),
    )
    .await;
    ok(
        &base,
        "IssueService/SetIssueLane",
        json!({ "id": polish, "laneId": "0", "priority": "low" }),
    )
    .await;

    let base = serve(&db).await;
    assert_eq!(
        planning(&base, &planned).await,
        ("Polish".into(), "low".into())
    );
    assert_eq!(planning(&base, &polish).await, ("".into(), "low".into()));
    assert_eq!(lanes(&base, work.path()).await.len(), 2);
}

/// The copied lanes are in their names' order, whichever issue came first, and migration 0060 puts back the order an
/// earlier copy scrambled.
#[tokio::test]
async fn copied_lanes_are_in_their_names_order() {
    const ORDER: [&str; 7] = [
        "0 · Zero",
        "1 · One",
        "2 · Two",
        "10 · Ten",
        "Any time",
        "Ideas",
        "Later",
    ];
    let a = setup().await;
    let work = checkout("");
    let pool = a.pool().await;
    for (n, lane) in ORDER.iter().enumerate().rev() {
        let id = new_issue(&a.base, work.path(), lane).await;
        sqlx::query(
            "INSERT INTO issue_lanes (issue_id, lane_id, lane, priority) VALUES (?, ?, ?, 'low')",
        )
        .bind(id)
        .bind(n as i64 + 1)
        .bind(lane)
        .execute(&pool)
        .await
        .unwrap();
    }
    let base = serve(&a.dir.path().join("anvil.db")).await;
    let names = async || -> Vec<String> {
        let all = lanes(&base, work.path()).await;
        all.into_iter().map(|l| l.0).collect()
    };
    assert_eq!(names().await, ORDER);

    sqlx::query("UPDATE lanes SET position = 100 - position")
        .execute(&pool)
        .await
        .unwrap();
    assert_ne!(names().await, ORDER);
    sqlx::raw_sql(include_str!("../../migrations/0060_lane_order.sql"))
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(names().await, ORDER);
}

/// A new lane `name` in `cwd`'s repository, and issue `id` in it with `priority`.
async fn set_lane(base: &str, cwd: &Path, id: &str, name: &str, priority: &str) {
    let lane = ok(
        base,
        "IssueService/CreateLane",
        json!({ "cwd": cwd, "name": name }),
    )
    .await["lane"]["id"]
        .clone();
    ok(
        base,
        "IssueService/SetIssueLane",
        json!({ "id": id, "laneId": lane, "priority": priority }),
    )
    .await;
}

/// Without itsaplan, an agent puts an issue in one of the repository's lanes by name (any case); an unknown name is
/// refused, naming the lanes there are; an issue given no lane is in none, and the answer names the lanes.
#[tokio::test]
async fn issue_create_puts_an_issue_in_a_lane_by_name_without_itsaplan() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    for name in ["Now", "Later"] {
        ok(
            &a.base,
            "IssueService/CreateLane",
            json!({ "cwd": work.path(), "name": name }),
        )
        .await;
    }
    let create = |args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "issue_create", "arguments": args,
                            "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                       "io.modelcontextprotocol/clientCapabilities": {} } } });
            answer(&mcp(&socket, Some(&token), &session, body).await)
        }
    };
    let r = create(json!({ "type": "work", "title": "Sort", "body": "B.", "lane": "later", "priority": "high" }))
        .await;
    assert!(r.contains("Lane Later, priority high."), "{r}");
    let id = r
        .strip_prefix("created: issue ")
        .and_then(|r| r.split(' ').next())
        .unwrap_or_else(|| panic!("{r}"))
        .to_owned();
    assert_eq!(
        planning(&a.base, &id).await,
        ("Later".into(), "high".into())
    );

    let r =
        create(json!({ "type": "work", "title": "Lost", "body": "B.", "lane": "Someday" })).await;
    assert!(
        r.contains("created: issue")
            && r.contains("No lane \"Someday\" in this repository: Now; Later."),
        "{r}"
    );

    let r = create(json!({ "type": "idea", "title": "Loose", "body": "B." })).await;
    assert!(
        r.contains("In no lane; this repository's lanes: Now; Later."),
        "{r}"
    );
}

/// `propose_itsaplan` is listed only to a session whose repository is linked to itsaplan, with itsaplan signed in.
#[tokio::test]
async fn propose_itsaplan_is_listed_only_when_linked() {
    let a = setup().await;
    let itsaplan = support::itsaplan::fake().await;
    let work = checkout("");
    let names = |session: String| {
        let (socket, token) = (a.socket(), a.token());
        async move {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {
                "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                           "io.modelcontextprotocol/clientCapabilities": {} } } });
            mcp(&socket, Some(&token), &session, body).await["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    let listed = |names: &[String]| names.iter().any(|n| n == "propose_itsaplan");
    let unlinked = start(&a.base, "claude", work.path(), "repo").await;
    let got = names(unlinked).await;
    assert!(got.iter().any(|n| n == "issue_create"), "{got:?}");
    assert!(!listed(&got), "not linked, not signed in: {got:?}");

    ok(
        &a.base,
        "ItsaplanService/SignIn",
        json!({ "url": itsaplan.url, "key": support::itsaplan::key() }),
    )
    .await;
    let signed_in = start(&a.base, "claude", work.path(), "repo").await;
    assert!(!listed(&names(signed_in).await), "signed in, not linked");

    let added = ok(
        &a.base,
        "LocalService/AddRepo",
        json!({ "path": work.path() }),
    )
    .await;
    ok(
        &a.base,
        "ItsaplanService/LinkRepository",
        json!({ "path": added["path"], "project": "core.ANV" }),
    )
    .await;
    let linked = start(&a.base, "claude", work.path(), "repo").await;
    assert!(listed(&names(linked).await), "linked and signed in");
}

/// The reader's own issue starts ready (groomed as created); the reader clears and sets the mark through
/// SetIssueReady, each recorded as theirs with how.
#[tokio::test]
async fn the_reader_marks_an_issue_ready_for_work_and_clears_it() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let id = new_issue(&a.base, work.path(), "Ready me").await;
    // Ready and how, from GetIssue and ListIssues alike.
    let ready = |id: String| {
        let base = a.base.clone();
        async move {
            let got = ok(&base, "IssueService/GetIssue", json!({ "id": id })).await;
            let list = ok(&base, "IssueService/ListIssues", json!({})).await;
            let listed = list["issues"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["id"] == json!(id))
                .unwrap_or_else(|| panic!("{list}"))
                .clone();
            let of = |i: &Value| (i["ready"] == json!(true), i["groomed"].clone());
            assert_eq!(of(&got["issue"]), of(&listed), "{got} {list}");
            of(&listed)
        }
    };
    let last_ready = |id: String| {
        let base = a.base.clone();
        async move {
            let got = ok(&base, "IssueService/GetIssue", json!({ "id": id })).await;
            let e = got["events"]
                .as_array()
                .unwrap()
                .iter()
                .rfind(|e| e["action"] == "ready")
                .unwrap_or_else(|| panic!("{got}"))
                .clone();
            let to: Value = serde_json::from_str(e["toJson"].as_str().unwrap()).unwrap();
            (e["actor"].clone(), to)
        }
    };
    assert_eq!(
        ready(id.clone()).await,
        (true, json!("ISSUE_GROOMING_CREATED"))
    );
    ok(
        &a.base,
        "IssueService/SetIssueReady",
        json!({ "id": id, "ready": false }),
    )
    .await;
    assert_eq!(ready(id.clone()).await, (false, Value::Null));
    assert_eq!(
        last_ready(id.clone()).await,
        (json!("reader"), json!({ "ready": false }))
    );
    let r = ok(
        &a.base,
        "IssueService/SetIssueReady",
        json!({ "id": id, "ready": true }),
    )
    .await;
    assert_eq!(r["issue"]["ready"], true, "{r}");
    assert_eq!(
        ready(id.clone()).await,
        (true, json!("ISSUE_GROOMING_MARKED"))
    );
    assert_eq!(
        last_ready(id.clone()).await,
        (json!("reader"), json!({ "ready": true, "how": "marked" }))
    );
    refused(
        &a.base,
        "IssueService/SetIssueReady",
        json!({ "id": "no-such-issue", "ready": true }),
    )
    .await;
}

/// Only the reader grooms: their CreateIssue, their approval of a proposal and their lane with a priority each make it
/// ready with how, under a reader `ready` event. An agent's issue_create and issue_set_lane leave it not ready; Anvil's
/// own issue is marked automated in GetIssue and ListIssues.
#[tokio::test]
async fn only_the_reader_grooms_an_issue_and_each_says_how() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    let get = |id: String| {
        let base = a.base.clone();
        async move { ok(&base, "IssueService/GetIssue", json!({ "id": id })).await }
    };
    let groomed = |got: &Value| {
        let e = got["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == "ready")
            .map(|e| {
                let to: Value = serde_json::from_str(e["toJson"].as_str().unwrap()).unwrap();
                (e["actor"].clone(), to)
            })
            .collect::<Vec<_>>();
        (
            got["issue"]["ready"].clone(),
            got["issue"]["groomed"].clone(),
            e,
        )
    };
    let by_reader = |how: &str| vec![(json!("reader"), json!({ "ready": true, "how": how }))];

    let created = new_issue(&a.base, work.path(), "Mine").await;
    assert_eq!(
        groomed(&get(created).await),
        (
            json!(true),
            json!("ISSUE_GROOMING_CREATED"),
            by_reader("created")
        )
    );

    let (_, proposed) = approved(&a, "claude", work.path()).await;
    assert_eq!(
        groomed(&get(proposed).await),
        (
            json!(true),
            json!("ISSUE_GROOMING_APPROVED"),
            by_reader("approved")
        )
    );

    let lane = ok(
        &a.base,
        "IssueService/CreateLane",
        json!({ "cwd": work.path(), "name": "Now" }),
    )
    .await["lane"]["id"]
        .clone();
    let r = tool(
        &a,
        &session,
        "issue_create",
        json!({ "type": "work", "title": "An agent's", "body": "B." }),
    )
    .await;
    let agents = r["created: issue ".len()..][..36].to_owned();
    let r = tool(
        &a,
        &session,
        "issue_set_lane",
        json!({ "id": agents, "lane": "Now", "priority": "high" }),
    )
    .await;
    assert!(!r.contains("No lane"), "{r}");
    assert_eq!(
        planning(&a.base, &agents).await,
        ("Now".into(), "high".into())
    );
    assert_eq!(
        groomed(&get(agents.clone()).await),
        (Value::Null, Value::Null, vec![])
    );
    // The reader's lane alone doesn't groom it; with a priority it does.
    ok(
        &a.base,
        "IssueService/SetIssueLane",
        json!({ "id": agents, "laneId": lane }),
    )
    .await;
    assert_eq!(groomed(&get(agents.clone()).await).0, Value::Null);
    ok(
        &a.base,
        "IssueService/SetIssueLane",
        json!({ "id": agents, "laneId": lane, "priority": "low" }),
    )
    .await;
    assert_eq!(
        groomed(&get(agents.clone()).await),
        (
            json!(true),
            json!("ISSUE_GROOMING_LANE_PRIORITY"),
            by_reader("lane_priority")
        )
    );

    // Anvil's own: the migration's column, set at create for Actor::System (proved end to end in base_ci).
    sqlx::query("UPDATE issues SET automated = 1 WHERE id = ?")
        .bind(&agents)
        .execute(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(get(agents.clone()).await["issue"]["automated"], json!(true));
    let list = ok(&a.base, "IssueService/ListIssues", json!({})).await;
    let automated: Vec<&Value> = list["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["automated"] == json!(true))
        .map(|i| &i["id"])
        .collect();
    assert_eq!(automated, [&json!(agents)], "{list}");
}

/// No MCP tool sets the ready mark: none is listed, a call by name is refused, and the issue stays not ready.
#[tokio::test]
async fn no_mcp_tool_marks_an_issue_ready() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "").await;
    let id = new_issue(&a.base, work.path(), "Not by an agent").await;
    ok(
        &a.base,
        "IssueService/SetIssueReady",
        json!({ "id": id, "ready": false }),
    )
    .await;
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                       "io.modelcontextprotocol/clientCapabilities": {} });
    let list = mcp(
        &a.socket(),
        Some(&a.token()),
        &session,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta } }),
    )
    .await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"issue_create"), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("ready")), "{names:?}");
    let called = mcp(
        &a.socket(),
        Some(&a.token()),
        &session,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "issue_set_ready", "_meta": meta,
                            "arguments": { "id": id, "ready": true } } }),
    )
    .await;
    assert!(called.to_string().contains("No tool named"), "{called}");
    let got = ok(&a.base, "IssueService/GetIssue", json!({ "id": id })).await;
    assert_ne!(got["issue"]["ready"], json!(true), "{got}");
}

// ---- The reader manages lanes ----

/// A new lane `name` in `cwd`'s repository: its id.
async fn new_lane(base: &str, cwd: &Path, name: &str) -> Value {
    ok(
        base,
        "IssueService/CreateLane",
        json!({ "cwd": cwd, "name": name }),
    )
    .await["lane"]["id"]
        .clone()
}

/// `cwd`'s lanes as listed, archived ones too when `archived`.
async fn lane_list(base: &str, cwd: &Path, archived: bool) -> Vec<Value> {
    ok(
        base,
        "IssueService/ListLanes",
        json!({ "cwd": cwd, "archived": archived }),
    )
    .await["lanes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn names_of(lanes: &[Value]) -> Vec<String> {
    lanes
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_owned())
        .collect()
}

/// `(action, from, to)` of each lane event, oldest first.
async fn lane_events(pool: &sqlx::SqlitePool) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT action, from_json, to_json FROM events WHERE subject = 'lane' AND actor = 'reader' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn close(base: &str, id: &str) {
    ok(
        base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "closed", "evidenceKind": "note", "evidence": "Done." }),
    )
    .await;
}

/// The reader makes, renames, writes the goal of and moves lanes: a new lane goes at the end, a taken name (any case)
/// and "No lane" are refused with the reason, a change of case is allowed, a move renumbers from 0 with no gaps, and
/// each change is one event in the ledger.
#[tokio::test]
async fn lane_manage_edits_are_checked_and_recorded() {
    let a = setup().await;
    let work = checkout("");
    let (alpha, beta, gamma) = (
        new_lane(&a.base, work.path(), "Alpha").await,
        new_lane(&a.base, work.path(), "Beta").await,
        new_lane(&a.base, work.path(), "Gamma").await,
    );
    assert_eq!(
        lanes(&a.base, work.path()).await,
        [("Alpha".into(), 0), ("Beta".into(), 1), ("Gamma".into(), 2)]
    );
    let r = refused(
        &a.base,
        "IssueService/RenameLane",
        json!({ "id": beta, "name": "alpha" }),
    )
    .await;
    assert!(r.contains("has a lane \\\"alpha\\\" already"), "{r}");
    let r = refused(
        &a.base,
        "IssueService/RenameLane",
        json!({ "id": beta, "name": "No lane" }),
    )
    .await;
    assert!(r.contains("outside every lane"), "{r}");
    let r = ok(
        &a.base,
        "IssueService/RenameLane",
        json!({ "id": beta, "name": " Second " }),
    )
    .await;
    assert_eq!(r["lane"]["name"], "Second", "{r}");
    ok(
        &a.base,
        "IssueService/RenameLane",
        json!({ "id": beta, "name": "SECOND" }),
    )
    .await;
    let r = ok(
        &a.base,
        "IssueService/SetLaneGoal",
        json!({ "id": alpha, "goal": "# Ship lanes\n\nMore." }),
    )
    .await;
    assert_eq!(r["lane"]["goal"], "# Ship lanes\n\nMore.", "{r}");
    let r = ok(
        &a.base,
        "IssueService/MoveLane",
        json!({ "id": gamma, "position": 0 }),
    )
    .await;
    assert_eq!(
        names_of(r["lanes"].as_array().unwrap()),
        ["Gamma", "Alpha", "SECOND"]
    );
    ok(
        &a.base,
        "IssueService/MoveLane",
        json!({ "id": gamma, "position": 99 }),
    )
    .await;
    assert_eq!(
        lanes(&a.base, work.path()).await,
        [
            ("Alpha".into(), 0),
            ("SECOND".into(), 1),
            ("Gamma".into(), 2)
        ]
    );
    new_lane(&a.base, work.path(), "Delta").await;
    assert_eq!(lanes(&a.base, work.path()).await[3], ("Delta".into(), 3));

    let events = lane_events(&a.pool().await).await;
    let actions: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(
        actions,
        [
            "created", "created", "created", "renamed", "renamed", "goal", "moved", "moved",
            "created"
        ]
    );
    assert_eq!(events[3].1, "\"Beta\"");
    assert_eq!(events[3].2, "\"Second\"");
}

/// A lane with open issues can't be archived: the refusal counts them. Once they are closed or parked it archives,
/// leaves the list and goes after the others; a restore brings it back at the end.
#[tokio::test]
async fn lane_manage_archive_waits_for_open_issues_then_restores() {
    let a = setup().await;
    let work = checkout("");
    let now = new_lane(&a.base, work.path(), "Now").await;
    new_lane(&a.base, work.path(), "Later").await;
    let (one, two) = (
        new_issue(&a.base, work.path(), "One").await,
        new_issue(&a.base, work.path(), "Two").await,
    );
    for id in [&one, &two] {
        ok(
            &a.base,
            "IssueService/SetIssueLane",
            json!({ "id": id, "laneId": now }),
        )
        .await;
    }
    let r = refused(&a.base, "IssueService/ArchiveLane", json!({ "id": now })).await;
    assert!(r.contains("2 open issues"), "{r}");
    close(&a.base, &one).await;
    let r = refused(&a.base, "IssueService/ArchiveLane", json!({ "id": now })).await;
    assert!(r.contains("1 open issue:"), "{r}");
    ok(
        &a.base,
        "IssueService/SetIssueState",
        json!({ "id": two, "state": "parked", "reason": "Later." }),
    )
    .await;
    let r = ok(&a.base, "IssueService/ArchiveLane", json!({ "id": now })).await;
    assert_eq!(r["lane"]["archived"], true, "{r}");
    assert_eq!(lanes(&a.base, work.path()).await, [("Later".into(), 0)]);
    ok(&a.base, "IssueService/RestoreLane", json!({ "id": now })).await;
    assert_eq!(
        lanes(&a.base, work.path()).await,
        [("Later".into(), 0), ("Now".into(), 1)]
    );
    let actions: Vec<String> = lane_events(&a.pool().await)
        .await
        .into_iter()
        .map(|e| e.0)
        .collect();
    assert_eq!(actions[2..], ["archived", "restored"]);
}

/// A lane's progress is done of total (closed of its saved issues not parked), its age since it was made, and its
/// lead time only once every issue is done.
#[tokio::test]
async fn lane_progress_counts_done_and_lead_time() {
    let a = setup().await;
    let work = checkout("");
    let lane = new_lane(&a.base, work.path(), "Now").await;
    let ids = [
        new_issue(&a.base, work.path(), "One").await,
        new_issue(&a.base, work.path(), "Two").await,
        new_issue(&a.base, work.path(), "Parked").await,
    ];
    for id in &ids {
        ok(
            &a.base,
            "IssueService/SetIssueLane",
            json!({ "id": id, "laneId": lane }),
        )
        .await;
    }
    ok(
        &a.base,
        "IssueService/SetIssueState",
        json!({ "id": ids[2], "state": "parked", "reason": "Later." }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    close(&a.base, &ids[0]).await;
    let l = &lane_list(&a.base, work.path(), false).await[0];
    assert_eq!(
        (l["done"].as_i64(), l["total"].as_i64()),
        (Some(1), Some(2)),
        "{l}"
    );
    assert_eq!(l.get("leadMs"), None, "not all done: {l}");
    assert!(
        l["ageMs"].as_str().unwrap().parse::<i64>().unwrap() > 0,
        "{l}"
    );
    close(&a.base, &ids[1]).await;
    let l = &lane_list(&a.base, work.path(), false).await[0];
    assert_eq!(
        (l["done"].as_i64(), l["total"].as_i64()),
        (Some(2), Some(2)),
        "{l}"
    );
    assert!(
        l["leadMs"].as_str().unwrap().parse::<i64>().unwrap() >= 20,
        "{l}"
    );
}

/// An archived lane leaves the list and every agent's lane by name (issue_set_lane, issue_create), and is listed after
/// the others, marked, when archived lanes are asked for. Its issues keep it, its events stay, and the order the
/// reader set survives a restart.
#[tokio::test]
async fn lane_archived_leaves_the_pickers_and_the_order_survives_a_restart() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    let done = new_lane(&a.base, work.path(), "Done lane").await;
    let later = new_lane(&a.base, work.path(), "Later").await;
    new_lane(&a.base, work.path(), "Now").await;
    let id = new_issue(&a.base, work.path(), "Finished").await;
    ok(
        &a.base,
        "IssueService/SetIssueLane",
        json!({ "id": id, "laneId": done }),
    )
    .await;
    close(&a.base, &id).await;
    ok(&a.base, "IssueService/ArchiveLane", json!({ "id": done })).await;
    ok(
        &a.base,
        "IssueService/MoveLane",
        json!({ "id": later, "position": 1 }),
    )
    .await;

    assert_eq!(
        names_of(&lane_list(&a.base, work.path(), false).await),
        ["Now", "Later"]
    );
    let all = lane_list(&a.base, work.path(), true).await;
    assert_eq!(names_of(&all), ["Now", "Later", "Done lane"]);
    assert_eq!(all[2]["archived"], true, "{all:?}");
    assert_eq!(all[0].get("archived"), None, "{all:?}");

    let tool = |name: &str, args: Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        let name = name.to_owned();
        async move {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args,
                            "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                       "io.modelcontextprotocol/clientCapabilities": {} } } });
            answer(&mcp(&socket, Some(&token), &session, body).await)
        }
    };
    let other = new_issue(&a.base, work.path(), "Other").await;
    let r = tool(
        "issue_set_lane",
        json!({ "id": other, "lane": "done lane" }),
    )
    .await;
    assert!(r.contains("No lane \"done lane\""), "{r}");
    let r = tool(
        "issue_create",
        json!({ "type": "work", "title": "New", "body": "B.", "lane": "Done lane" }),
    )
    .await;
    assert!(r.contains("Its lane wasn't set"), "{r}");
    assert_eq!(planning(&a.base, &other).await.0, "");

    assert_eq!(planning(&a.base, &id).await.0, "Done lane");
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject = 'issue' AND subject_id = ?",
    )
    .bind(&id)
    .fetch_one(&a.pool().await)
    .await
    .unwrap();
    assert!(events >= 3, "{events}");

    let base = serve(&a.dir.path().join("anvil.db")).await;
    assert_eq!(
        lanes(&base, work.path()).await,
        [("Now".into(), 0), ("Later".into(), 1)]
    );
    assert_eq!(
        names_of(&lane_list(&base, work.path(), true).await)[2],
        "Done lane"
    );
}

/// issue_list starts with the repository's lanes in the reader's order, archived ones left out: the number in a name
/// orders nothing.
#[tokio::test]
async fn lane_order_in_issue_list() {
    let a = setup().await;
    let work = checkout("");
    let session = start(&a.base, "claude", work.path(), "").await;
    new_lane(&a.base, work.path(), "10 · Later").await;
    let now = new_lane(&a.base, work.path(), "2 · Now").await;
    let gone = new_lane(&a.base, work.path(), "Gone").await;
    ok(&a.base, "IssueService/ArchiveLane", json!({ "id": gone })).await;
    let list = || async {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "issue_list", "arguments": {},
                        "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                   "io.modelcontextprotocol/clientCapabilities": {} } } });
        answer(&mcp(&a.socket(), Some(&a.token()), &session, body).await)
    };
    let r = list().await;
    assert!(
        r.starts_with("Lanes, in order: 10 · Later; 2 · Now.\n"),
        "{r}"
    );
    ok(
        &a.base,
        "IssueService/MoveLane",
        json!({ "id": now, "position": 0 }),
    )
    .await;
    let r = list().await;
    assert!(
        r.starts_with("Lanes, in order: 2 · Now; 10 · Later.\n"),
        "{r}"
    );
}

// ---- A lane's page ----

async fn lane_page(base: &str, id: &Value) -> Value {
    ok(base, "IssueService/GetLane", json!({ "id": id })).await
}

fn issue_ids(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            i.get("issue").unwrap_or(i)["id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

async fn put_in(base: &str, id: &str, lane: &Value) {
    ok(
        base,
        "IssueService/SetIssueLane",
        json!({ "id": id, "laneId": lane }),
    )
    .await;
}

/// A lane's page lists its issues (oldest first) with their PRs and its progress; what can be added is the
/// repository's open issues in no lane, never another lane's or another repository's.
#[tokio::test]
async fn lane_page_shows_its_issues_with_their_links_and_progress() {
    let a = setup().await;
    let (work, other) = (checkout(""), checkout(""));
    let (alpha, beta) = (
        new_lane(&a.base, work.path(), "Alpha").await,
        new_lane(&a.base, work.path(), "Beta").await,
    );
    let one = new_issue(&a.base, work.path(), "One").await;
    let two = new_issue(&a.base, work.path(), "Two").await;
    let elsewhere = new_issue(&a.base, work.path(), "In Beta").await;
    let loose = new_issue(&a.base, work.path(), "Loose").await;
    let closed = new_issue(&a.base, work.path(), "Closed loose").await;
    new_issue(&a.base, other.path(), "Other repository").await;
    put_in(&a.base, &one, &alpha).await;
    put_in(&a.base, &two, &alpha).await;
    put_in(&a.base, &elsewhere, &beta).await;
    close(&a.base, &closed).await;
    close(&a.base, &two).await;
    ok(
        &a.base,
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": "https://forge.test" } }),
    )
    .await;
    ok(
        &a.base,
        "IssueService/LinkIssuePr",
        json!({ "id": one, "url": "https://forge.test/rh/anvil/pulls/7" }),
    )
    .await;

    let r = lane_page(&a.base, &alpha).await;
    assert_eq!(r["lane"]["name"], "Alpha", "{r}");
    assert_eq!(issue_ids(&r["issues"]), [one.clone(), two.clone()]);
    let links = &r["issues"][0]["links"];
    assert_eq!(links[0]["repo"], "rh/anvil", "{r}");
    assert_eq!(links[0]["number"], "7", "{r}");
    assert_eq!(
        (r["lane"]["done"].as_i64(), r["lane"]["total"].as_i64()),
        (Some(1), Some(2)),
        "{r}"
    );
    assert_eq!(issue_ids(&r["unlaned"]), [loose]);
}

/// A lane's state follows its issues: planned, active (with its start) once one works, done once all are closed,
/// archived once the reader archives it.
#[tokio::test]
async fn lane_page_state_follows_its_issues() {
    let a = setup().await;
    let work = checkout("");
    let lane = new_lane(&a.base, work.path(), "Alpha").await;
    let state = || async { lane_page(&a.base, &lane).await };
    let r = state().await;
    assert_eq!(
        (r["state"].as_str(), r.get("startedMs")),
        (Some("planned"), None),
        "{r}"
    );
    let id = new_issue(&a.base, work.path(), "One").await;
    put_in(&a.base, &id, &lane).await;
    assert_eq!(state().await["state"], "planned");
    ok(
        &a.base,
        "IssueService/SetIssueState",
        json!({ "id": id, "state": "in_progress" }),
    )
    .await;
    let r = state().await;
    assert_eq!(r["state"], "active", "{r}");
    assert!(
        r["startedMs"].as_str().unwrap().parse::<i64>().unwrap() > 0,
        "{r}"
    );
    close(&a.base, &id).await;
    assert_eq!(state().await["state"], "done");
    ok(&a.base, "IssueService/ArchiveLane", json!({ "id": lane })).await;
    assert_eq!(state().await["state"], "archived");
}

/// The page's activity is the lane's own changes and its issues', newest first; an issue moved out takes its history
/// with it.
#[tokio::test]
async fn lane_page_activity_is_newest_first() {
    let a = setup().await;
    let work = checkout("");
    let (alpha, beta) = (
        new_lane(&a.base, work.path(), "Alpha").await,
        new_lane(&a.base, work.path(), "Beta").await,
    );
    let (one, two) = (
        new_issue(&a.base, work.path(), "One").await,
        new_issue(&a.base, work.path(), "Two").await,
    );
    ok(
        &a.base,
        "IssueService/SetLaneGoal",
        json!({ "id": alpha, "goal": "Ship." }),
    )
    .await;
    put_in(&a.base, &one, &alpha).await;
    put_in(&a.base, &two, &alpha).await;
    put_in(&a.base, &two, &beta).await;
    let r = lane_page(&a.base, &alpha).await;
    let events = r["events"].as_array().unwrap();
    let first = &events[0];
    assert_eq!(
        (
            first["issueId"].as_str(),
            first["issueTitle"].as_str(),
            first["event"]["action"].as_str()
        ),
        (Some(one.as_str()), Some("One"), Some("lane")),
        "{r}"
    );
    let mine = |e: &&Value| e.get("issueId").is_none();
    let own: Vec<&str> = events
        .iter()
        .filter(mine)
        .map(|e| e["event"]["action"].as_str().unwrap())
        .collect();
    assert_eq!(own, ["goal", "created"], "{r}");
    assert!(
        events.iter().all(|e| e["issueId"] != json!(two)),
        "an issue moved out takes its history: {r}"
    );
    let at: Vec<i64> = events
        .iter()
        .map(|e| e["event"]["atMs"].as_str().unwrap().parse().unwrap())
        .collect();
    assert!(at.windows(2).all(|w| w[0] >= w[1]), "{at:?}");
}

#[tokio::test]
async fn lane_page_refuses_an_unknown_lane() {
    let a = setup().await;
    let r = refused(&a.base, "IssueService/GetLane", json!({ "id": "999" })).await;
    assert!(r.contains("No lane 999"), "{r}");
}

/// A lane made today with two issues, one closed by the reader: one burnup day (scope 2, done 1), a pace and a finish
/// ahead, its states counted, time per state, and the reader as the one who closed it.
#[tokio::test]
async fn lane_page_progress_counts_today_and_the_reader() {
    let a = setup().await;
    let work = checkout("");
    let lane = new_lane(&a.base, work.path(), "Alpha").await;
    let (one, two) = (
        new_issue(&a.base, work.path(), "One").await,
        new_issue(&a.base, work.path(), "Two").await,
    );
    put_in(&a.base, &one, &lane).await;
    put_in(&a.base, &two, &lane).await;
    close(&a.base, &one).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let p = lane_page(&a.base, &lane).await["progress"].clone();
    let days = p["burnup"].as_array().unwrap();
    assert_eq!(days.len(), 1, "{p}");
    assert_eq!(
        (days[0]["scope"].as_i64(), days[0]["done"].as_i64()),
        (Some(2), Some(1)),
        "{p}"
    );
    assert!(p["perWeek"].as_f64().unwrap() > 0.0, "{p}");
    assert!(
        p["finishMs"].as_str().unwrap().parse::<i64>().unwrap() > now,
        "{p}"
    );
    assert_eq!(
        p["states"],
        json!([{ "state": "open", "count": 1 }, { "state": "closed", "count": 1 }]),
        "{p}"
    );
    let totals: Vec<&str> = p["time"]["totals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap())
        .collect();
    assert!(totals.contains(&"open"), "{p}");
    assert_eq!(
        p["people"],
        json!([{ "actor": "reader", "count": 1, "share": 1.0 }]),
        "{p}"
    );
}

/// Nothing done yet: no pace, no finish, nobody who closed or decided.
#[tokio::test]
async fn lane_page_progress_without_done_has_no_pace() {
    let a = setup().await;
    let work = checkout("");
    let lane = new_lane(&a.base, work.path(), "Alpha").await;
    let id = new_issue(&a.base, work.path(), "One").await;
    put_in(&a.base, &id, &lane).await;
    let p = lane_page(&a.base, &lane).await["progress"].clone();
    assert_eq!(
        (p.get("perWeek"), p.get("finishMs"), p.get("people")),
        (None, None, None),
        "{p}"
    );
    assert_eq!(p["burnup"][0]["scope"], 1, "{p}");
}

// ---- Projects and keys are Anvil's own ----

async fn new_project(base: &str, name: &str, prefix: &str) -> String {
    let r = ok(
        base,
        "IssueService/CreateProject",
        json!({ "name": name, "prefix": prefix }),
    )
    .await;
    r["project"]["id"].as_str().unwrap().to_owned()
}

async fn link_repo(base: &str, project: &str, path: &Path) -> Value {
    ok(
        base,
        "IssueService/LinkProjectRepo",
        json!({ "projectId": project, "path": path }),
    )
    .await
}

async fn key_of(base: &str, id: &str) -> String {
    let r = ok(base, "IssueService/GetIssue", json!({ "id": id })).await;
    r["issue"]["key"].as_str().unwrap_or_default().to_owned()
}

/// A checkout with one commit and a worktree of it (in its own folder): `(checkout, worktree's parent, worktree)`.
fn with_worktree() -> (tempfile::TempDir, tempfile::TempDir, std::path::PathBuf) {
    let repo = checkout("");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let parent = tempfile::tempdir().unwrap();
    let wt = parent.path().join("wt");
    git(&["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()]);
    (repo, parent, wt)
}

fn real(p: &Path) -> String {
    std::fs::canonicalize(p)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// With nothing set up, a project is made with a name and a prefix of upper-case letters no other project has.
#[tokio::test]
async fn projects_are_made_with_a_unique_upper_case_prefix() {
    let a = setup().await;
    let id = new_project(&a.base, "Anvil", "ANVI").await;
    let r = ok(&a.base, "IssueService/ListAnvilProjects", json!({})).await;
    assert_eq!(
        r["projects"],
        json!([{ "id": id, "name": "Anvil", "prefix": "ANVI" }]),
        "{r}"
    );
    for (name, prefix) in [
        ("Lower", "anvi"),
        ("Dash", "AN-1"),
        ("Empty", ""),
        ("Again", "ANVI"),
        ("", "NEW"),
    ] {
        refused(
            &a.base,
            "IssueService/CreateProject",
            json!({ "name": name, "prefix": prefix }),
        )
        .await;
    }
    let r = refused(
        &a.base,
        "IssueService/CreateProject",
        json!({ "name": "Again", "prefix": "ANVI" }),
    )
    .await;
    assert!(r.contains("Anvil"), "names the project that has it: {r}");
    let r = ok(&a.base, "IssueService/ListAnvilProjects", json!({})).await;
    assert_eq!(r["projects"].as_array().unwrap().len(), 1, "{r}");
}

/// A project holds several repositories, a repository is in at most one (a worktree is its repository), and after an
/// unlink it can join another.
#[tokio::test]
async fn projects_hold_repositories_one_project_each() {
    let a = setup().await;
    let (one, _parent, wt) = with_worktree();
    let two = checkout("");
    let pa = new_project(&a.base, "Alpha", "ALPHA").await;
    let pb = new_project(&a.base, "Beta", "BETA").await;
    link_repo(&a.base, &pa, one.path()).await;
    let r = link_repo(&a.base, &pa, two.path()).await;
    let mut want = vec![real(one.path()), real(two.path())];
    want.sort();
    assert_eq!(r["project"]["repos"], json!(want), "{r}");
    // Again to its own project: nothing changes.
    link_repo(&a.base, &pa, &wt).await;

    for path in [one.path(), wt.as_path()] {
        let r = refused(
            &a.base,
            "IssueService/LinkProjectRepo",
            json!({ "projectId": pb, "path": path }),
        )
        .await;
        assert!(r.contains("Alpha"), "names the project it is in: {r}");
    }
    let not_git = tempfile::tempdir().unwrap();
    refused(
        &a.base,
        "IssueService/LinkProjectRepo",
        json!({ "projectId": pb, "path": not_git.path() }),
    )
    .await;

    ok(
        &a.base,
        "IssueService/UnlinkProjectRepo",
        json!({ "path": wt }),
    )
    .await;
    let r = link_repo(&a.base, &pb, one.path()).await;
    assert_eq!(r["project"]["repos"], json!([real(one.path())]), "{r}");
    let r = ok(&a.base, "IssueService/ListAnvilProjects", json!({})).await;
    assert_eq!(r["projects"][0]["repos"], json!([real(two.path())]), "{r}");
}

/// Keys count up per project from its counter, never reused after an archive; a worktree's issue is keyed by its
/// repository's project; a repository in no project gives no key.
#[tokio::test]
async fn keys_count_up_per_project_and_are_never_reused() {
    let a = setup().await;
    let (repo, _parent, wt) = with_worktree();
    let plain = checkout("");
    let p = new_project(&a.base, "Anvil", "ANVI").await;
    link_repo(&a.base, &p, repo.path()).await;

    let first = new_issue(&a.base, repo.path(), "One").await;
    let second = new_issue(&a.base, repo.path(), "Two").await;
    assert_eq!(key_of(&a.base, &first).await, "ANVI-1");
    assert_eq!(key_of(&a.base, &second).await, "ANVI-2");
    ok(
        &a.base,
        "IssueService/ArchiveIssue",
        json!({ "id": second }),
    )
    .await;
    let third = new_issue(&a.base, repo.path(), "Three").await;
    assert_eq!(key_of(&a.base, &third).await, "ANVI-3");
    assert_eq!(
        key_of(&a.base, &second).await,
        "ANVI-2",
        "kept when archived"
    );
    let in_wt = new_issue(&a.base, &wt, "From a worktree").await;
    assert_eq!(key_of(&a.base, &in_wt).await, "ANVI-4");

    let none = new_issue(&a.base, plain.path(), "Elsewhere").await;
    let r = ok(&a.base, "IssueService/GetIssue", json!({ "id": none })).await;
    assert_eq!(r["issue"].get("key"), None, "{r}");
}

/// Linking a repository keys its keyless issues oldest first, archived ones and a worktree's included; a new one
/// follows; unlinking and linking again renumbers nothing.
#[tokio::test]
async fn keys_number_a_linked_repositorys_issues_oldest_first() {
    let a = setup().await;
    let (repo, _parent, wt) = with_worktree();
    let old = new_issue(&a.base, repo.path(), "Oldest").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let mid = new_issue(&a.base, &wt, "Middle").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let gone = new_issue(&a.base, repo.path(), "Archived").await;
    ok(&a.base, "IssueService/ArchiveIssue", json!({ "id": gone })).await;
    assert_eq!(key_of(&a.base, &old).await, "");

    let p = new_project(&a.base, "Anvil", "ANVI").await;
    link_repo(&a.base, &p, repo.path()).await;
    assert_eq!(key_of(&a.base, &old).await, "ANVI-1");
    assert_eq!(key_of(&a.base, &mid).await, "ANVI-2");
    assert_eq!(key_of(&a.base, &gone).await, "ANVI-3");
    let new = new_issue(&a.base, repo.path(), "New").await;
    assert_eq!(key_of(&a.base, &new).await, "ANVI-4");

    ok(
        &a.base,
        "IssueService/UnlinkProjectRepo",
        json!({ "path": repo.path() }),
    )
    .await;
    let between = new_issue(&a.base, repo.path(), "Unlinked").await;
    assert_eq!(key_of(&a.base, &between).await, "");
    assert_eq!(key_of(&a.base, &old).await, "ANVI-1", "kept after unlink");
    link_repo(&a.base, &p, repo.path()).await;
    assert_eq!(key_of(&a.base, &old).await, "ANVI-1");
    assert_eq!(key_of(&a.base, &new).await, "ANVI-4");
    assert_eq!(key_of(&a.base, &between).await, "ANVI-5");
}

/// Filing on itsaplan gives the issue its itsaplan key beside Anvil's, which stays.
#[tokio::test]
async fn keys_stay_when_filed_on_itsaplan() {
    let (a, forge, _) = signed_in().await;
    let itsaplan = support::itsaplan::fake().await;
    ok(
        &a.base,
        "ItsaplanService/SignIn",
        json!({ "url": itsaplan.url, "key": support::itsaplan::key() }),
    )
    .await;
    let linked = checkout(&format!("{forge}/rh/anvil.git"));
    let r = ok(
        &a.base,
        "LocalService/AddRepo",
        json!({ "path": linked.path() }),
    )
    .await;
    let path = r["path"].as_str().unwrap().to_owned();
    ok(
        &a.base,
        "ItsaplanService/LinkRepository",
        json!({ "path": path, "project": "core.ANV" }),
    )
    .await;
    let p = new_project(&a.base, "Anvil", "ANVI").await;
    link_repo(&a.base, &p, linked.path()).await;
    let id = new_issue(&a.base, linked.path(), "Read the board").await;
    assert_eq!(key_of(&a.base, &id).await, "ANVI-1");
    let r = ok(&a.base, "IssueService/FileIssue", json!({ "id": id })).await;
    assert_eq!(
        (&r["issue"]["key"], &r["issue"]["itsaplanKey"]),
        (&json!("ANVI-1"), &json!("ANV-40")),
        "{r}"
    );
}

/// A tool's text answer, called by `session` through the relay.
async fn tool(a: &Anvil, session: &str, name: &str, args: Value) -> String {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": args,
                    "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {} } } });
    answer(&mcp(&a.socket(), Some(&a.token()), session, body).await)
}

/// A repository linked to project ANVI, with a session in it.
async fn keyed_repo(a: &Anvil) -> (tempfile::TempDir, String) {
    let work = checkout("");
    let p = new_project(&a.base, "Anvil", "ANVI").await;
    link_repo(&a.base, &p, work.path()).await;
    let session = start(&a.base, "claude", work.path(), "").await;
    (work, session)
}

async fn mark_itsaplan(a: &Anvil, id: &str, n: i64, key: &str) {
    sqlx::query(
        "INSERT INTO itsaplan_issues (issue_id, itsaplan_id, itsaplan_key) VALUES (?, ?, ?)",
    )
    .bind(id)
    .bind(n)
    .bind(key)
    .execute(&a.pool().await)
    .await
    .unwrap();
}

/// Every issue tool's `id` takes the Anvil key in any case, the id, a prefix of it, or the itsaplan key; an archived
/// issue is still found by its keys.
#[tokio::test]
async fn resolve_by_anvil_key_any_case_uuid_prefix_or_itsaplan_key() {
    let a = setup().await;
    let (work, session) = keyed_repo(&a).await;
    let id = new_issue(&a.base, work.path(), "Read the board").await;
    new_issue(&a.base, work.path(), "Another").await;
    mark_itsaplan(&a, &id, 40, "ANV-40").await;
    for named in ["anvi-1", "ANVI-1", " Anvi-1 ", &id, &id[..8], "anv-40"] {
        let md = tool(&a, &session, "issue_history", json!({ "id": named })).await;
        assert!(md.contains("Read the board"), "{named}: {md}");
    }
    ok(&a.base, "IssueService/ArchiveIssue", json!({ "id": id })).await;
    for named in ["anvi-1", "ANV-40"] {
        let md = tool(&a, &session, "issue_history", json!({ "id": named })).await;
        assert!(md.contains("Read the board"), "archived, {named}: {md}");
    }
    let r = tool(
        &a,
        &session,
        "issue_comment",
        json!({ "id": "anvi-2", "body": "By key." }),
    )
    .await;
    assert_eq!(r, "commented.");
}

/// A name that is one issue's Anvil key and another's itsaplan key is refused, naming both; both keys on one issue
/// name it.
#[tokio::test]
async fn resolve_refuses_a_name_two_issues_share() {
    let a = setup().await;
    let (work, session) = keyed_repo(&a).await;
    let x = new_issue(&a.base, work.path(), "Anvil's twelve").await;
    let y = new_issue(&a.base, work.path(), "Itsaplan's twelve").await;
    mark_itsaplan(&a, &y, 12, "ANVI-1").await;
    let r = tool(&a, &session, "issue_history", json!({ "id": "anvi-1" })).await;
    assert!(r.contains("names 2 issues"), "{r}");
    for (id, title) in [(&x, "Anvil's twelve"), (&y, "Itsaplan's twelve")] {
        assert!(r.contains(id.as_str()) && r.contains(title), "{r}");
    }
    let r = tool(
        &a,
        &session,
        "issue_comment",
        json!({ "id": "ANVI-1", "body": "x" }),
    )
    .await;
    assert!(r.contains("names 2 issues"), "{r}");

    let z = new_issue(&a.base, work.path(), "Both keys").await;
    mark_itsaplan(&a, &z, 13, "ANVI-3").await;
    let md = tool(&a, &session, "issue_history", json!({ "id": "anvi-3" })).await;
    assert!(md.contains("Both keys"), "{md}");
}

/// Every tool output that names an issue leads with its Anvil key; a repository without a project keeps today's text.
#[tokio::test]
async fn tool_output_key_leads_every_issue_line() {
    let a = setup().await;
    let (_work, session) = keyed_repo(&a).await;
    let created = tool(
        &a,
        &session,
        "issue_create",
        json!({ "type": "work", "title": "Read the board", "body": "B." }),
    )
    .await;
    assert!(created.starts_with("created: issue ANVI-1 ("), "{created}");
    let id = created["created: issue ANVI-1 (".len()..][..36].to_owned();
    assert!(
        created.starts_with(&format!("created: issue ANVI-1 ({id}) (work, open).")),
        "{created}"
    );

    let r = tool(
        &a,
        &session,
        "issue_set_state",
        json!({ "id": "anvi-1", "state": "in_progress" }),
    )
    .await;
    assert_eq!(r, format!("in_progress: issue ANVI-1 ({id})."));
    let line = format!("- ANVI-1 ({id}) \"Read the board\": work, in_progress, not ready; no lane");
    let list = tool(&a, &session, "issue_list", json!({})).await;
    assert_eq!(list.lines().last(), Some(line.as_str()), "{list}");
    assert_eq!(
        tool(&a, &session, "issue_find", json!({ "query": "anvi-1" })).await,
        line
    );
    let t: Value =
        serde_json::from_str(&tool(&a, &session, "timings", json!({ "id": "ANVI-1" })).await)
            .unwrap();
    assert_eq!(
        (&t["key"], &t["issue"]),
        (&json!("ANVI-1"), &json!(id)),
        "{t}"
    );

    let plain = checkout("");
    let other = start(&a.base, "claude", plain.path(), "").await;
    let created = tool(
        &a,
        &other,
        "issue_create",
        json!({ "type": "bug", "title": "Elsewhere", "body": "B." }),
    )
    .await;
    let id = created["created: issue ".len()..][..36].to_owned();
    assert!(
        created.starts_with(&format!("created: issue {id} (bug, open).")),
        "{created}"
    );
    let line = format!("- {id} \"Elsewhere\": bug, open, not ready; no lane");
    assert_eq!(
        tool(&a, &other, "issue_find", json!({ "query": "elsewhere" })).await,
        line
    );
}

/// A link keys an issue made before it by the repository the issue was made in, with no git read: one made while
/// a link's git read ran is keyed too. Its folder is one git can't place, so only `issues.repo` names the repository.
#[tokio::test]
async fn link_keys_an_issue_by_the_repository_it_was_made_in() {
    let a = setup().await;
    let repo = checkout("");
    let p = new_project(&a.base, "Anvil", "ANVI").await;
    let id = new_issue(&a.base, repo.path(), "Made before the link").await;
    sqlx::query("UPDATE issues SET cwd = '/nowhere' WHERE id = ?")
        .bind(&id)
        .execute(&a.pool().await)
        .await
        .unwrap();
    link_repo(&a.base, &p, repo.path()).await;
    assert_eq!(key_of(&a.base, &id).await, "ANVI-1");
}

/// An issue left keyless in a linked repository (made while the link ran) is keyed by the next link to the same
/// project; keyed issues keep theirs.
#[tokio::test]
async fn keys_given_to_a_straggler_by_linking_again() {
    let a = setup().await;
    let repo = checkout("");
    let p = new_project(&a.base, "Anvil", "ANVI").await;
    link_repo(&a.base, &p, repo.path()).await;
    let first = new_issue(&a.base, repo.path(), "Keyed").await;
    let late = new_issue(&a.base, repo.path(), "Straggler").await;
    sqlx::query("UPDATE issues SET project_id = NULL, key_n = NULL WHERE id = ?")
        .bind(&late)
        .execute(&a.pool().await)
        .await
        .unwrap();
    link_repo(&a.base, &p, repo.path()).await;
    assert_eq!(key_of(&a.base, &first).await, "ANVI-1");
    assert_eq!(key_of(&a.base, &late).await, "ANVI-3");
}

/// A database migrated up to 0066 keeps its marks through 0067: a ready issue was marked by the reader, an issue the
/// system created is automated, and the rest are neither.
#[tokio::test]
async fn grooming_backfill_marks_ready_issues_and_anvils_own() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("migrations");
    std::fs::create_dir(&old).unwrap();
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for e in std::fs::read_dir(&all).unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".sql") && name.as_str() < "0067" {
            std::fs::copy(all.join(&name), old.join(&name)).unwrap();
        }
    }
    let db = dir.path().join("a.db");
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::migrate::Migrator::new(old.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, ready) VALUES \
         ('ready', '/r', '', 'claude', 'Ready', 'x', 'saved', 0, 0, 1), \
         ('fix', '/r', '', 'claude', 'Fix', 'x', 'saved', 0, 0, 0), \
         ('plain', '/r', '', 'claude', 'Plain', 'x', 'saved', 0, 0, 0)",
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES \
         (0, 'system', 'anvil', 'issue', 'fix', 'created', 'null', '{}'), \
         (0, 'reader', '', 'issue', 'plain', 'created', 'null', '{}'), \
         (0, 'system', 'forgejo', 'issue', 'plain', 'state', 'null', '{}')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let pool = anvil_server::open_db(&db).await.unwrap();
    let rows: Vec<(String, bool, String, bool)> =
        sqlx::query_as("SELECT id, ready, groomed, automated FROM issues ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            ("fix".into(), false, String::new(), true),
            ("plain".into(), false, String::new(), false),
            ("ready".into(), true, "marked".into(), false),
        ]
    );
}
