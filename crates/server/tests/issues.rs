//! New issue (goals/new-issue, new: no donor test): a New issue terminal session gets Anvil's CLI directory and MCP
//! token in its environment, and its agent proposes the issue through `propose_issue` at `/mcp`, which waits for the
//! reader's decision. Raw JSON-RPC over HTTP, as a CLI sends it.

mod support;

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use support::{call, serve, stream};

/// Stands in for an agent CLI: writes what reached its environment (never the token itself, only whether it
/// matches Anvil's token file), then waits.
const FAKE: &str = r#"sh -c 'd="$CLAUDE_CONFIG_DIR$PI_CODING_AGENT_DIR"; tok=$(cat "$(dirname "${d:-/nonexistent/x}")/mcp-token" 2>/dev/null); if [ -n "$ANVIL_MCP_TOKEN" ] && [ "$ANVIL_MCP_TOKEN" = "$tok" ]; then m=match; else m=no; fi; printf "dir=%s\ntoken=%s\nsession=%s\ntimeout=%s\n" "$CLAUDE_CONFIG_DIR$PI_CODING_AGENT_DIR" "$m" "$ANVIL_SESSION" "$MCP_TOOL_TIMEOUT" > env.txt; exec cat' fake"#;

struct Anvil {
    dir: tempfile::TempDir,
    base: String,
}

impl Anvil {
    fn cli(&self) -> std::path::PathBuf {
        self.dir.path().join("cli")
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.cli().join("mcp-token")).unwrap()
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
    anvil_server::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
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

/// One JSON-RPC request to `/mcp`: the HTTP status and the body.
async fn mcp(
    base: &str,
    token: Option<&str>,
    session: &str,
    origin: Option<&str>,
    body: Value,
) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("{base}/mcp"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", body["method"].as_str().unwrap_or_default())
        .header(
            "Mcp-Name",
            body["params"]["name"].as_str().unwrap_or_default(),
        )
        .header("X-Anvil-Session", session)
        .timeout(Duration::from_secs(60))
        .json(&body);
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    if let Some(o) = origin {
        req = req.header("Origin", o);
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    let text = res.text().await.unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn propose(title: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "propose_issue", "arguments": { "title": title, "body": "Big PRs take long to review." },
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

#[actix::test]
async fn mcp_refuses_calls_without_the_token_from_a_web_page_or_from_another_session() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let issue = start(&a.base, "claude", work.path(), "issue").await;
    let ordinary = start(&a.base, "claude", work.path(), "").await;
    let token = a.token();

    let (status, _) = mcp(&a.base, None, &issue, None, propose("x")).await;
    assert_eq!(status, 401);
    let (status, _) = mcp(&a.base, Some("not-the-token"), &issue, None, propose("x")).await;
    assert_eq!(status, 401);
    let (status, _) = mcp(
        &a.base,
        Some(&token),
        &issue,
        Some("http://evil.example"),
        propose("x"),
    )
    .await;
    assert_eq!(status, 403);

    for session in ["no-such-session", ordinary.as_str()] {
        let (_, r) = mcp(&a.base, Some(&token), session, None, propose("x")).await;
        assert!(
            answer(&r).contains("only in a running New issue session"),
            "{session}: {r}"
        );
    }
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM issues")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(n, 0, "a refused call records nothing");
}

#[actix::test]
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
    let (base, t, s) = (a.base.clone(), token.clone(), session.clone());
    let first =
        tokio::spawn(
            async move { mcp(&base, Some(&t), &s, None, propose("Speed up reviews")).await },
        );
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
    let text = answer(&first.await.unwrap().1);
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
    let (base, t, s) = (a.base.clone(), token.clone(), session.clone());
    let second = tokio::spawn(async move {
        mcp(
            &base,
            Some(&t),
            &s,
            None,
            propose("Speed up the Changes tab"),
        )
        .await
    });
    let p = proposals_until(&a.base, |p| p.len() == 1).await;
    assert_eq!(p[0]["n"], 2);
    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": session, "decision": "DECISION_APPROVE_WITH_FEEDBACK", "feedback": "Mention big diffs." }),
    )
    .await;
    let text = answer(&second.await.unwrap().1);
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
    let (base, t, s) = (a.base.clone(), token.clone(), pi.clone());
    let third =
        tokio::spawn(async move { mcp(&base, Some(&t), &s, None, propose("Another")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    call(
        &a.base,
        "IssueService/DecideProposal",
        json!({ "sessionId": pi, "decision": "DECISION_APPROVE" }),
    )
    .await;
    assert!(answer(&third.await.unwrap().1).starts_with("approved:"));
}

#[actix::test]
async fn a_decision_that_fails_to_save_leaves_the_proposal_waiting() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let (base, t, s) = (a.base.clone(), a.token(), session.clone());
    let waiting = tokio::spawn(async move { mcp(&base, Some(&t), &s, None, propose("x")).await });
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
    assert!(answer(&waiting.await.unwrap().1).starts_with("approved:"));
}

#[actix::test]
async fn after_an_anvil_restart_a_running_issue_session_can_propose_at_once() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    // A second Anvil on the same database and helper, asked before its first list of what runs.
    let restarted = anvil_server::terminals::Terminals::start(a.pool().await);
    assert!(restarted.issue_session(&session).await.is_some());
}

#[actix::test]
async fn stopping_the_session_withdraws_its_waiting_proposal() {
    let a = setup().await;
    let work = tempfile::tempdir().unwrap();
    let session = start(&a.base, "claude", work.path(), "issue").await;
    let (base, t, s) = (a.base.clone(), a.token(), session.clone());
    let waiting = tokio::spawn(async move { mcp(&base, Some(&t), &s, None, propose("x")).await });
    proposals_until(&a.base, |p| p.len() == 1).await;
    let (status, _) = call(
        &a.base,
        "TerminalService/StopTerminal",
        json!({ "id": session }),
    )
    .await;
    assert_eq!(status, 200);
    let text = answer(
        &tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .unwrap()
            .unwrap()
            .1,
    );
    assert!(text.starts_with("cancelled"), "{text}");
    proposals_until(&a.base, <[Value]>::is_empty).await;
}

#[actix::test]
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
        assert!(got.contains("token=match"), "{got}");
        assert!(got.contains(&format!("session={session}")), "{got}");
        let timeout = if kind == "claude" {
            "timeout=86400000"
        } else {
            "timeout=\n"
        };
        assert!(got.contains(timeout), "{got}");

        let (argv,): (String,) = sqlx::query_as("SELECT argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        assert!(
            !argv.contains(&a.token()),
            "the token is not stored with the session"
        );
        assert!(argv.contains("Use the new-issue skill"), "{argv}");
    }
    // An ordinary session keeps the reader's own setup.
    let work = tempfile::tempdir().unwrap();
    start(&a.base, "claude", work.path(), "").await;
    let env = work.path().join("env.txt");
    until("the fake CLI wrote its environment", || env.exists()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let got = std::fs::read_to_string(&env).unwrap();
    assert!(got.contains("dir=\n") && got.contains("token=no"), "{got}");

    let log = std::fs::read_to_string(a.dir.path().join("pty.log")).unwrap_or_default();
    assert!(
        !log.contains(&a.token()),
        "the helper's log never holds the token"
    );
}
