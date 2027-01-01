//! The inbox (goals/sessions-message-each-other-through-anvi, group 1): threads where the reader and agent sessions
//! write and tag running sessions, the agent-to-agent cap, questions, and the ledger behind it all; group 2: delivery
//! to the tagged sessions.

use crate::support;

use std::time::Duration;

use anvil_server::local::inbox::{Message, Settles};
use anvil_server::local::ledger::Actor;
use serde_json::{Value, json};
use support::goals::{Anvil, setup};

/// A Git repository in the test's work folder, as a thread's repository.
fn repo(a: &Anvil) -> String {
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(a.work.path())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    a.work.path().canonicalize().unwrap().display().to_string()
}

/// Starts an ordinary agent session (the fake CLI) in `cwd`.
async fn session(a: &Anvil, cwd: &str) -> String {
    let r = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": cwd, "prompt": "", "purpose": "" }),
        )
        .await;
    r["session"]["id"].as_str().unwrap().to_owned()
}

/// The inbox once `ok` holds for it.
async fn inbox_until(a: &Anvil, ok: impl Fn(&Value) -> bool) -> Value {
    let mut rx = support::stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    let wait = async {
        while let Some(m) = rx.recv().await {
            if ok(&m) {
                return m;
            }
        }
        panic!("the inbox stream ended");
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the inbox never got there")
}

fn messages(inbox: &Value, thread: &str) -> Vec<Value> {
    inbox["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == thread)
        .map(|t| t["messages"].as_array().cloned().unwrap_or_default())
        .unwrap_or_default()
}

/// A tool's answer for `session`.
async fn tool(a: &Anvil, session: &str, name: &str, args: Value) -> String {
    a.tool(session, name, args).await.unwrap()
}

/// The thread id in an inbox_send answer ("Sent: message <id> in thread <id>.…").
fn thread_of(sent: &str) -> String {
    sent.split("in thread ")
        .nth(1)
        .unwrap_or_else(|| panic!("{sent}"))
        .split('.')
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn inbox_survives_a_restart_and_every_change_is_in_the_ledger() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Flaky spec", "body": "Look at **this**.", "tags": [s] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    let sent = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "thread": thread, "body": "On it." }),
    )
    .await;
    assert!(sent.starts_with("Sent: message"), "{sent}");

    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 2).await;
    let ms = messages(&inbox, &thread);
    assert_eq!(ms[0]["author"], "reader");
    assert_eq!(ms[0]["bodyHtml"], "<p>Look at <strong>this</strong>.</p>\n");
    assert_eq!(ms[0]["tags"][0]["sessionId"], s.as_str());
    assert_eq!(ms[1]["author"], "session");
    assert_eq!(ms[1]["sessionId"], s.as_str());
    assert_eq!(inbox["threads"][0]["repo"], repo.as_str());

    // An Anvil restart reads it all back from the database.
    let pool = a.pool().await;
    let terminals = anvil_server::local::terminals::Terminals::new(pool.clone()).unwrap();
    let restarted = anvil_server::local::inbox::Inbox::default();
    let _root = anvil_server::otp::Root::start(
        anvil_server::ROOT_FLAGS,
        vec![
            terminals.child_spec(anvil_server::local::goals::Goals::new(
                Default::default(),
                Default::default(),
            )),
            restarted.child_spec(pool.clone(), Default::default(), terminals.clone()),
        ],
    )
    .await
    .unwrap();
    let again = restarted.watch().borrow().clone();
    assert_eq!(again.threads.len(), 1);
    assert_eq!(again.threads[0].subject, "Flaky spec");
    assert_eq!(again.threads[0].messages.len(), 2);
    assert_eq!(again.threads[0].messages[0].tags[0].session_id, s);

    let events: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, actor FROM events WHERE subject = 'thread' AND subject_id = ? ORDER BY id",
    )
    .bind(&thread)
    .fetch_all(&pool)
    .await
    .unwrap();
    let events: Vec<(&str, &str)> = events
        .iter()
        .map(|(x, y)| (x.as_str(), y.as_str()))
        .collect();
    assert_eq!(
        events,
        vec![
            ("start", "reader"),
            ("message", "reader"),
            ("tag", "reader"),
            ("message", "session"),
        ]
    );
}

#[tokio::test]
async fn a_tag_reaches_only_a_running_session() {
    let a = setup().await;
    let repo = repo(&a);
    let (s, gone) = (session(&a, &repo).await, session(&a, &repo).await);
    a.ok("TerminalService/StopTerminal", json!({ "id": gone }))
        .await;
    let started: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM terminals")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();

    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Tags", "body": "Hello", "tags": [s] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    // Stopping is asynchronous: wait until Anvil lists the session as ended.
    let mut list = support::stream(&a.base, "TerminalService/WatchTerminals", json!({})).await;
    let ended = async {
        while let Some(m) = list.recv().await {
            let gone_now = m["sessions"].as_array().is_some_and(|ss| {
                ss.iter()
                    .any(|t| t["id"] == gone.as_str() && t["running"].is_null())
            });
            if gone_now {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ended)
        .await
        .unwrap();
    let refused = a
        .refused(
            "InboxService/SendMessage",
            json!({ "threadId": thread, "body": "Still there?", "tags": [gone] }),
        )
        .await;
    assert!(refused.contains("is not running"), "{refused}");
    assert!(refused.contains("never starts one"), "{refused}");
    let unknown = a
        .refused(
            "InboxService/SendMessage",
            json!({ "threadId": thread, "body": "Anyone?", "tags": ["no-such-session"] }),
        )
        .await;
    assert!(
        unknown.contains("no-such-session is not running"),
        "{unknown}"
    );
    // An agent's tag is refused the same way.
    let by_agent = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "thread": thread, "body": "Ping", "tags": ["no-such-session"] }),
    )
    .await;
    assert!(by_agent.contains("is not running"), "{by_agent}");

    // Nothing was started, and a refused message isn't kept.
    let now: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM terminals")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(now, started);
    let inbox = inbox_until(&a, |i| !messages(i, &thread).is_empty()).await;
    assert_eq!(messages(&inbox, &thread).len(), 1);
}

#[tokio::test]
async fn agents_wait_for_the_reader_after_three_messages() {
    let a = setup().await;
    let repo = repo(&a);
    let (x, y) = (session(&a, &repo).await, session(&a, &repo).await);
    // Connecting, a session is told to bring what needs the reader to the inbox.
    let init = support::mcp_relay(
        &a.socket(),
        Some(&a.token()),
        &x,
        &json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" } } }),
    )
    .await
    .unwrap();
    assert!(
        init["result"]["instructions"]
            .as_str()
            .is_some_and(|i| i.contains("inbox_send")),
        "{init}"
    );
    let first = tool(
        &a,
        &x,
        "inbox_send",
        json!({ "subject": "Trade", "body": "1", "tags": [y] }),
    )
    .await;
    let thread = thread_of(&first);
    let send = |s: &str, body: &str| {
        let (s, body, thread) = (s.to_owned(), body.to_owned(), thread.clone());
        let a = &a;
        async move {
            tool(
                a,
                &s,
                "inbox_send",
                json!({ "thread": thread, "body": body }),
            )
            .await
        }
    };
    assert!(!send(&y, "2").await.contains("waits"));
    assert!(!send(&x, "3").await.contains("waits"));
    let held = send(&y, "4").await;
    assert!(held.contains("waits for the reader's OK"), "{held}");

    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 4).await;
    let ms = messages(&inbox, &thread);
    assert_eq!(ms[3]["held"], true);
    assert!(ms[..3].iter().all(|m| m["held"].is_null()));
    assert_eq!(inbox["waiting"], 1);

    let id = ms[3]["id"].as_str().unwrap();
    a.ok("InboxService/ReleaseMessage", json!({ "messageId": id }))
        .await;
    let inbox = inbox_until(&a, |i| messages(i, &thread)[3]["held"].is_null()).await;
    assert!(messages(&inbox, &thread)[3]["held"].is_null());
    // The release was the reader's answer: nothing waits now.
    assert!(
        inbox["waiting"].is_null(),
        "released, nothing waits: {inbox}"
    );
    // Released, the count still stands: the next agent message waits too.
    assert!(send(&x, "5").await.contains("waits"));
    inbox_until(&a, |i| i["waiting"] == 1).await;
    // The reader's message resets it, and lets the held one through: nothing waits after it.
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "Carry on." }),
    )
    .await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 6).await;
    assert!(messages(&inbox, &thread)[4]["held"].is_null(), "{inbox}");
    assert!(inbox["waiting"].is_null(), "the reader wrote last: {inbox}");
    assert!(!send(&x, "6").await.contains("waits"));
}

#[tokio::test]
async fn agents_read_write_and_tag_but_cannot_act() {
    let a = setup().await;
    let repo = repo(&a);
    let (x, y) = (session(&a, &repo).await, session(&a, &repo).await);
    let list = support::mcp_relay(
        &a.socket(),
        Some(&a.token()),
        &x,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {} } } }),
    )
    .await
    .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    for name in ["inbox_read", "inbox_send"] {
        let t = tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{list}"));
        let props: Vec<&String> = t["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        // Nothing to approve, tick, close or cancel with.
        for p in props {
            assert!(
                [
                    "thread",
                    "repository",
                    "subject",
                    "body",
                    "tags",
                    "questions",
                    // Marks a note that asks the reader nothing; it acts on nothing.
                    "info",
                    // Reads a waiting proposal (the point of contact); deciding is `decide`, not the inbox's.
                    "proposal"
                ]
                .contains(&p.as_str()),
                "{name} takes {p}"
            );
        }
    }

    let sent = tool(
        &a,
        &x,
        "inbox_send",
        json!({ "subject": "Diagnosis", "body": "The flake is Monaco's focus.", "tags": [y] }),
    )
    .await;
    let thread = thread_of(&sent);
    let read = tool(&a, &y, "inbox_read", json!({})).await;
    assert!(
        read.contains(&format!("{thread} · Diagnosis · 1 messages")),
        "{read}"
    );
    assert!(
        read.contains(&format!("- {x}: ")),
        "the sessions it can tag: {read}"
    );
    let one = tool(&a, &y, "inbox_read", json!({ "thread": thread })).await;
    assert!(one.contains("The flake is Monaco's focus."), "{one}");
    assert!(one.contains("Tagged: you"), "{one}");

    // The author is the session, by name.
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 1).await;
    let m = &messages(&inbox, &thread)[0];
    assert_eq!(m["sessionId"], x.as_str());
    let folder = repo.rsplit('/').next().unwrap();
    assert_eq!(m["authorName"], format!("Claude Code · {folder}").as_str());

    // Only the inbox changed: no issue, goal, proposal or step.
    let pool = a.pool().await;
    for table in ["issues", "goals", "goal_steps"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    let other: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE subject != 'thread'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(other, 0);
}

#[tokio::test]
async fn an_answer_goes_back_to_the_asking_session() {
    let a = setup().await;
    let repo = repo(&a);
    let x = session(&a, &repo).await;
    let sent = tool(
        &a,
        &x,
        "inbox_send",
        json!({ "subject": "Which way?", "body": "Pick one.", "questions": [
            { "id": "q1", "prompt": "Retry or skip?", "options": [
                { "id": "retry", "label": "Retry" }, { "id": "skip", "label": "Skip" } ] } ] }),
    )
    .await;
    let thread = thread_of(&sent);
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 1).await;
    assert_eq!(inbox["waiting"], 1, "an open question waits for the reader");
    let asked = messages(&inbox, &thread)[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // One choice only.
    a.refused(
        "InboxService/AnswerQuestions",
        json!({ "messageId": asked, "answers": [{ "questionId": "q1", "optionIds": ["retry", "skip"] }] }),
    )
    .await;
    a.ok(
        "InboxService/AnswerQuestions",
        json!({ "messageId": asked, "answers": [{ "questionId": "q1", "optionIds": ["skip"] }] }),
    )
    .await;

    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 2).await;
    let ms = messages(&inbox, &thread);
    assert_eq!(ms[0]["questions"][0]["answer"], json!(["skip"]));
    assert_eq!(ms[1]["author"], "reader");
    assert!(
        ms[1]["body"]
            .as_str()
            .unwrap()
            .contains("Retry or skip?: Skip"),
        "{}",
        ms[1]
    );
    assert_eq!(ms[1]["tags"][0]["sessionId"], x.as_str());
    assert!(
        ms[1]["tags"][0]["delivered"].is_null(),
        "waiting for delivery"
    );
    assert!(inbox["waiting"].is_null(), "answered, nothing waits");
    let read = tool(&a, &x, "inbox_read", json!({ "thread": thread })).await;
    assert!(read.contains("(answered: skip)"), "{read}");
    // Answered once.
    a.refused(
        "InboxService/AnswerQuestions",
        json!({ "messageId": asked, "answers": [{ "questionId": "q1", "optionIds": ["retry"] }] }),
    )
    .await;
}

/// What `anvil hook inbox` prints for `session` on Claude Code's `event`.
async fn inbox_hook(a: &Anvil, session: &str, event: &str) -> Value {
    let input = json!({ "hook_event_name": event, "stop_hook_active": false });
    support::hook("inbox", &a.socket(), Some(&a.token()), session, &input).await
}

#[tokio::test]
async fn post_tool_use_hands_over_waiting_messages() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let other = session(&a, &repo).await;
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Deploy order", "body": "Ship the **API** first.", "tags": [s] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();

    // Nothing for a session no one tagged.
    assert_eq!(inbox_hook(&a, &other, "PostToolUse").await, json!({}));

    let out = inbox_hook(&a, &s, "PostToolUse").await;
    assert_eq!(
        out["hookSpecificOutput"]["hookEventName"], "PostToolUse",
        "{out}"
    );
    let context = out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    for part in [
        "Deploy order",
        thread.as_str(),
        "The reader wrote",
        "Ship the **API** first.",
        "inbox_send",
    ] {
        assert!(context.contains(part), "{part:?} missing: {context}");
    }
    let inbox = inbox_until(&a, |i| {
        messages(i, &thread)[0]["tags"][0]["delivered"] == true
    })
    .await;
    assert_eq!(messages(&inbox, &thread)[0]["tags"][0]["sessionId"], s);
    // Handed over once.
    assert_eq!(inbox_hook(&a, &s, "PostToolUse").await, json!({}));

    // A held message isn't handed over until the reader lets it through.
    for n in 1..=3 {
        tool(
            &a,
            &other,
            "inbox_send",
            json!({ "thread": thread, "body": format!("trade {n}") }),
        )
        .await;
    }
    let held = tool(
        &a,
        &other,
        "inbox_send",
        json!({ "thread": thread, "body": "held one", "tags": [s] }),
    )
    .await;
    assert!(held.contains("waits"), "{held}");
    assert_eq!(inbox_hook(&a, &s, "PostToolUse").await, json!({}));
    let id = messages(
        &inbox_until(&a, |i| messages(i, &thread).len() == 5).await,
        &thread,
    )[4]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.ok("InboxService/ReleaseMessage", json!({ "messageId": id }))
        .await;
    let out = inbox_hook(&a, &s, "PostToolUse").await;
    assert!(
        out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|c| c.contains("held one")),
        "{out}"
    );

    // Each hand-over is in the ledger.
    let pool = a.pool().await;
    let delivered: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject = 'thread' AND action = 'deliver' AND actor_ref = ?",
    )
    .bind(&s)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(delivered, 2);
}

/// A hand-over slower than a call's default 5 s still reaches the agent: it marks the message delivered, so giving up on
/// it would lose the message.
#[tokio::test]
async fn a_slow_hand_over_still_reaches_the_agent() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let other = session(&a, &repo).await;
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": "Slow", "body": "Still here.", "tags": [s] }),
    )
    .await;

    // The write lock is held for 7 s. SQLite waits 5 s for it, so the other session's hand-over, first in line, fails;
    // this session's starts only then, and succeeds once the lock is free, almost 7 s after it was asked for.
    let lock = anvil_server::begin(&a.pool().await).await.unwrap();
    let (first, out, ()) = tokio::join!(
        // Polled first, so it is in the inbox's mailbox before the hook's process starts.
        a.inbox.take(&other),
        inbox_hook(&a, &s, "PostToolUse"),
        async {
            tokio::time::sleep(Duration::from_secs(7)).await;
            lock.rollback().await.unwrap();
        }
    );
    assert!(first.is_err(), "the lock held the first one up");
    assert!(out.to_string().contains("Still here."), "{out}");
}

#[tokio::test]
async fn a_stop_continues_with_a_waiting_message() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let tag = |to: String, body: &'static str| {
        let (a, repo) = (&a, repo.clone());
        async move {
            a.ok(
                "InboxService/StartThread",
                json!({ "repo": repo, "subject": "Before you stop", "body": body, "tags": [to] }),
            )
            .await;
        }
    };

    // An ordinary or repository session: its Stop hook is `hook inbox`.
    assert_eq!(inbox_hook(&a, &s, "Stop").await, json!({}), "nothing waits");
    tag(s.clone(), "Rebase on main first.").await;
    let out = inbox_hook(&a, &s, "Stop").await;
    assert_eq!(out["decision"], "block", "{out}");
    assert!(
        out["reason"]
            .as_str()
            .unwrap()
            .contains("Rebase on main first."),
        "{out}"
    );
    assert_eq!(
        inbox_hook(&a, &s, "Stop").await,
        json!({}),
        "handed over once"
    );

    // A purpose session's Stop hook is `hook stop`: with nothing owed to send it back to, the message goes. A New
    // issue session owes no goal work, so the tagged message reaches it.
    let issue_session = support::goals::start(&a, a.work.path(), "issue").await;
    tag(issue_session.clone(), "The facts need a badge.").await;
    let input = json!({ "hook_event_name": "Stop", "stop_hook_active": false });
    let out = support::stop_hook(&a.socket(), Some(&a.token()), &issue_session, &input).await;
    assert_eq!(out["decision"], "block", "{out}");
    assert!(
        out["reason"]
            .as_str()
            .unwrap()
            .contains("The facts need a badge."),
        "{out}"
    );
    assert_eq!(
        support::stop_hook(&a.socket(), Some(&a.token()), &issue_session, &input).await,
        json!({})
    );

    // The hooks are in the settings each kind of session runs with.
    let cli = a.dir.path().join("cli");
    let read = |p: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(cli.join(p)).unwrap()).unwrap()
    };
    let command = |v: &Value| {
        v[0]["hooks"][0]["command"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let free = read("terminal/claude-repo-settings.json");
    assert!(
        command(&free["hooks"]["PostToolUse"]).contains("hook inbox"),
        "{free}"
    );
    assert!(
        command(&free["hooks"]["Stop"]).contains("hook inbox"),
        "{free}"
    );
    let purpose = read("claude/settings.json");
    assert!(
        command(&purpose["hooks"]["PostToolUse"]).contains("hook inbox"),
        "{purpose}"
    );
    assert!(
        command(&purpose["hooks"]["Stop"]).contains("hook stop"),
        "{purpose}"
    );
}

/// After two nudges a review's Stop hook gives up: the third settle passes, an inbox card names the session and what
/// it owes, the review is failed in `review_sessions`, and the waiting finish_group returns the failure at once.
#[tokio::test]
async fn the_stop_hook_gives_up_after_two_nudges_posts_an_inbox_card_and_fails_the_review() {
    use super::goals::{group_one_done, ready_groups, start_group};
    let a = setup().await;
    a.review_reply(support::goals::SILENT);
    let (goal, _) = ready_groups(&a).await;
    let group_session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &group_session, "a\n").await;
    let call = a.tool(&group_session, "finish_group", json!({ "notes": "" }));
    let (review, _) = a.review_session(0).await;

    // Drive pi's installed Stop extension three times in one process: its own `blocked` flag flips
    // `stop_hook_active` on the second call, proving the server's budget controls the nudges, not the CLI replay.
    let extension = a.dir.path().join("cli/pi/extensions/anvil-stop.ts");
    let script = r#"
        const { default: install } = await import(process.argv[1]);
        const on = {};
        install({ on: (event, handler) => (on[event] = handler) });
        const event = {
            entries: [],
            message: { role: "assistant", content: [{ type: "thinking", thinking: "Still reading." }], stopReason: "stop" },
        };
        const one = (await on.agent_before_settle(event)) ?? null;
        const two = (await on.agent_before_settle(event)) ?? null;
        const three = (await on.agent_before_settle(event)) ?? null;
        console.log(JSON.stringify({ one, two, three }));
    "#;
    let out = tokio::process::Command::new("node")
        .args(["--input-type=module", "-e", script])
        .arg(&extension)
        .env(
            "ANVIL_MCP_TOKEN",
            anvil_server::local::cli_dirs::session_token(&a.token(), &review),
        )
        .env("ANVIL_SESSION", &review)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let settles: Value = serde_json::from_slice(&out.stdout).unwrap();
    for (n, key) in [
        ("one", "nudged: owes record_review (1 of 2)"),
        ("two", "nudged: owes record_review (2 of 2)"),
    ] {
        let answer = &settles[n];
        assert_eq!(answer["continue"], true, "{key}: {settles}");
        let content = answer["entries"][0]["content"].as_str().unwrap_or_default();
        assert!(content.starts_with(key), "{key}: {settles}");
        assert_eq!(answer["entries"][0]["display"], true, "{settles}");
    }
    assert!(
        settles["three"].is_null(),
        "the third settle passes: {settles}"
    );

    // The inbox card names the session and what it owes.
    let inbox = inbox_until(&a, |i| {
        i["threads"].as_array().into_iter().flatten().any(|t| {
            t["messages"].as_array().into_iter().flatten().any(|m| {
                let body = m["body"].as_str().unwrap_or_default();
                body.contains(&review) && body.contains("record_review")
            })
        })
    })
    .await;
    assert!(
        inbox["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|t| t["messages"].as_array().into_iter().flatten().any(|m| {
                let body = m["body"].as_str().unwrap_or_default();
                body.contains(&review) && body.contains("record_review")
            })),
        "{inbox}"
    );

    // The review row is failed with its cause, and finish_group returns the failure at once (not at the 120-min limit).
    let pool = a.pool().await;
    let (failed_ms, failure): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT failed_ms, failure FROM review_sessions WHERE session_id = ?")
            .bind(&review)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(failed_ms.is_some(), "failed_ms is set");
    assert_eq!(failure.as_deref(), Some("nudges"));
    let r = tokio::time::timeout(Duration::from_secs(10), call)
        .await
        .expect("finish_group returns the review failure within 10s")
        .unwrap();
    assert!(
        r.contains("failed") && r.contains("record_review") && r.contains(&review),
        "{r}"
    );

    // Both nudges are in the goal's history.
    let got = support::goals::get_goal(&a, &goal).await;
    let history: Vec<String> = got["history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["text"].as_str().map(str::to_owned))
        .collect();
    for line in [
        "nudged: owes record_review (1 of 2)",
        "nudged: owes record_review (2 of 2)",
    ] {
        assert!(
            history.iter().any(|h| h == line),
            "{line:?} missing: {history:?}"
        );
    }
}

/// What a session prints, for `wait`, through the terminal WebSocket the page uses.
async fn screen_for(a: &Anvil, session: &str, wait: Duration) -> String {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::{Message as Ws, client::IntoClientRequest};
    let token = a.ok("TerminalService/GetTerminalToken", json!({})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut req = format!("{}/terminal/{session}", a.base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("origin", a.base.parse().unwrap());
    req.headers_mut()
        .insert("sec-websocket-protocol", token.parse().unwrap());
    let mut s = tokio_tungstenite::connect_async(req).await.unwrap().0;
    let mut seen = String::new();
    let read = async {
        while let Some(Ok(m)) = s.next().await {
            if let Ws::Binary(b) = m {
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }
    };
    tokio::time::timeout(wait, read).await.ok();
    seen
}

#[tokio::test]
async fn an_idle_session_gets_only_the_wake_line() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    // Idle at its prompt: nothing printed or typed for the idle wait.
    tokio::time::sleep(Duration::from_secs(6)).await;
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Release notes", "body": "SECRET-BODY-TEXT", "tags": [s] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    // A second tag in the same thread before the line is typed: still one line for the thread.
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "SECRET-BODY-TWO", "tags": [s] }),
    )
    .await;
    let out = screen_for(&a, &s, Duration::from_secs(8)).await;
    let line = "A message waits for you in Anvil's inbox: thread Release notes";
    // Typed once: the session here is `cat` in a terminal, so the terminal echoes the line and cat prints it back.
    assert_eq!(out.matches(line).count(), 2, "{out:?}");
    assert!(
        !out.contains("SECRET-BODY"),
        "the message was typed: {out:?}"
    );
    // Not handed over by typing: the hooks still give it.
    let out = inbox_hook(&a, &s, "PostToolUse").await;
    assert!(
        out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|c| c.contains("SECRET-BODY-TEXT")),
        "{out}"
    );

    // Handed over by a hook before the session was idle: no line.
    let busy = session(&a, &repo).await;
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": "Taken already", "body": "x", "tags": [busy] }),
    )
    .await;
    inbox_hook(&a, &busy, "PostToolUse").await;
    let out = screen_for(&a, &busy, Duration::from_secs(8)).await;
    assert!(!out.contains("Anvil's inbox"), "{out:?}");
}

#[tokio::test]
async fn the_wake_line_never_lands_in_input_typed_since_the_helpers_last_list() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message as Ws, client::IntoClientRequest};
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    // The tag looks the session up, which asks the helper for a list: idle in it. The wake line goes out a second
    // later; the reader types just before, so only a list taken after the typing sees it (the next regular one comes
    // up to 2 s later).
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": "Mid typing", "body": "x", "tags": [s] }),
    )
    .await;
    let token = a.ok("TerminalService/GetTerminalToken", json!({})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut req = format!("{}/terminal/{s}", a.base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("origin", a.base.parse().unwrap());
    req.headers_mut()
        .insert("sec-websocket-protocol", token.parse().unwrap());
    let mut view = tokio_tungstenite::connect_async(req).await.unwrap().0;
    tokio::time::sleep(Duration::from_millis(700)).await;
    view.send(Ws::Binary(b"half a line".to_vec().into()))
        .await
        .unwrap();
    // Within the idle wait of the typing, nothing is typed into the session.
    let mut out = String::new();
    let read = async {
        while let Some(Ok(m)) = view.next().await {
            if let Ws::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(3), read)
        .await
        .ok();
    assert!(out.contains("half a line"), "{out:?}");
    assert!(
        !out.contains("Anvil's inbox"),
        "typed into the reader's input: {out:?}"
    );
}

#[tokio::test]
async fn unsent_prompt_holds_the_wake_line_until_the_prompt_is_sent() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message as Ws, client::IntoClientRequest};
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let token = a.ok("TerminalService/GetTerminalToken", json!({})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut req = format!("{}/terminal/{s}", a.base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("origin", a.base.parse().unwrap());
    req.headers_mut()
        .insert("sec-websocket-protocol", token.parse().unwrap());
    let mut view = tokio_tungstenite::connect_async(req).await.unwrap().0;
    // The reader types a draft without sending it; wait for its echo so the helper has seen every byte.
    view.send(Ws::Binary(b"half a line".to_vec().into()))
        .await
        .unwrap();
    let mut echoed = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !echoed.contains("half a line") {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            panic!("never saw the draft echoed: {echoed:?}");
        }
        match tokio::time::timeout(left, view.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => {
                echoed.push_str(&String::from_utf8_lossy(&b));
            }
            Ok(None) | Ok(Some(Err(_))) => panic!("the view closed: {echoed:?}"),
            _ => {}
        }
    }
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": "Wake me", "body": "x", "tags": [s] }),
    )
    .await;
    // Past the idle window and some: nothing is typed into the prompt holding the reader's draft.
    let mut quiet = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, view.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => {
                quiet.push_str(&String::from_utf8_lossy(&b));
            }
            Ok(None) | Ok(Some(Err(_))) => break,
            _ => {}
        }
    }
    assert!(
        !quiet.contains("A message waits"),
        "typed into the reader's draft: {quiet:?}"
    );
    // The reader sends the draft (a bare Enter): the prompt is empty, and the wake line arrives on its own.
    view.send(Ws::Binary(b"\r".to_vec().into())).await.unwrap();
    let line = "A message waits for you in Anvil's inbox: thread Wake me";
    let mut after = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, view.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => {
                after.push_str(&String::from_utf8_lossy(&b));
                if after.contains(line) {
                    break;
                }
            }
            Ok(None) | Ok(Some(Err(_))) => break,
            _ => {}
        }
    }
    assert!(
        after.contains(line),
        "the wake line never arrived: {after:?}"
    );
}

#[tokio::test]
async fn a_session_tagged_in_two_threads_gets_one_line_naming_both() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    for subject in ["Alpha", "Beta"] {
        a.ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": subject, "body": "x", "tags": [s] }),
        )
        .await;
    }
    let out = screen_for(&a, &s, Duration::from_secs(8)).await;
    let line = "A message waits for you in Anvil's inbox: thread Alpha; thread Beta";
    // One typing (echoed by the terminal and printed back by cat): no line run into another.
    assert_eq!(out.matches(line).count(), 2, "{out:?}");
    assert_eq!(out.matches("A message waits").count(), 2, "{out:?}");
}

#[tokio::test]
async fn a_long_subject_reaches_the_session_whole() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let subject =
        "ANVI-208 group 1: the group's AI review timed out twice (pi did not finish within 30 min)";
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": subject, "body": "x", "tags": [s] }),
    )
    .await;
    let out = screen_for(&a, &s, Duration::from_secs(8)).await;
    assert!(out.contains("did not finish within 30 min)"), "{out:?}");
}

#[tokio::test]
async fn a_held_message_the_reader_lets_through_by_replying_wakes_its_session() {
    let a = setup().await;
    let repo = repo(&a);
    let (s, other) = (session(&a, &repo).await, session(&a, &repo).await);
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Held then freed", "body": "Talk among yourselves.", "tags": [] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    for n in 1..=3 {
        tool(
            &a,
            &other,
            "inbox_send",
            json!({ "thread": thread, "body": format!("trade {n}") }),
        )
        .await;
    }
    let held = tool(
        &a,
        &other,
        "inbox_send",
        json!({ "thread": thread, "body": "for s", "tags": [s] }),
    )
    .await;
    assert!(held.contains("waits"), "{held}");
    // Idle at its prompt; then the reader's reply lets the held message through.
    tokio::time::sleep(Duration::from_secs(6)).await;
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "Go ahead." }),
    )
    .await;
    let out = screen_for(&a, &s, Duration::from_secs(8)).await;
    assert!(
        out.contains("A message waits for you in Anvil's inbox: thread Held then freed"),
        "{out:?}"
    );
}

#[tokio::test]
async fn an_empty_hand_over_publishes_nothing() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let mut rx = support::stream(&a.base, "InboxService/WatchInbox", json!({})).await;
    // The current inbox first.
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    for _ in 0..3 {
        assert_eq!(inbox_hook(&a, &s, "PostToolUse").await, json!({}));
    }
    let more = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await;
    assert!(more.is_err(), "the inbox was sent again: {more:?}");
    // A change is still sent.
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": "Still live", "body": "x", "tags": [] }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("a change is sent")
        .unwrap();
}

/// Red CI as inbox cards (goal anvil-does-the-upkeep-the-repository-ses, group 5): a goal's PR #1 on the mock Forgejo
/// (`o/r`), its repository's `main` at `mainsha`, and the CI watcher run by hand.
struct Ci {
    a: support::Anvil,
    forge: support::Shared,
    base: String,
    repo: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

const PR_HEAD: &str = "headci";
/// A failing Rust test as `cargo test` prints it, with Forgejo's timestamps.
const RED_LOG: &str = "2026-12-12T05:48:08.2649280Z ---- tests::adds_up stdout ----\n\
2026-12-12T05:48:08.2649280Z \n\
2026-12-12T05:48:08.2649280Z thread 'tests::adds_up' panicked at crates/core/tests/sum.rs:12:5:\n\
2026-12-12T05:48:08.2649280Z assertion `left == right` failed\n\
2026-12-12T05:48:08.2649280Z \n";

fn git_in(dir: &std::path::Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(ok.success(), "git {args:?}");
}

async fn ci_setup() -> Ci {
    let dir = tempfile::tempdir().unwrap();
    let (base, forge) = support::start().await;
    forge.lock().unwrap().prs = vec![support::pr(
        &base,
        "o/r",
        1,
        support::LOGIN,
        "2026-12-12T00:00:00Z",
        PR_HEAD,
    )];
    forge.lock().unwrap().branches.insert(
        "o/r:main".into(),
        json!({ "name": "main", "commit": { "id": "mainsha" } }),
    );
    let (now, _) = support::clock(1_795_000_000_000);
    let a = support::anvil(&dir.path().join("a.db"), now).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": base } }),
    )
    .await;
    a.call("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q"]);
    git_in(
        &repo,
        &["remote", "add", "origin", &format!("{base}/o/r.git")],
    );
    let pool = &a.actors.pool;
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g', 'i', 'ci', 'CI', ?, 'claude', 'ready', 0, 0)",
    )
    .bind(repo.to_str().unwrap())
    .execute(pool)
    .await
    .unwrap();
    // Two groups on the goal's one PR: one card for it.
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state, pr_url, pr_number) \
         VALUES ('g', 1, 'One', 'closed', ?, 1), ('g', 2, 'Two', 'running', ?, 1)",
    )
    .bind(format!("{base}/o/r/pulls/1"))
    .bind(format!("{base}/o/r/pulls/1"))
    .execute(pool)
    .await
    .unwrap();
    Ci {
        a,
        forge,
        base,
        repo,
        _dir: dir,
    }
}

impl Ci {
    /// Run `run` at `sha` ended: its one job `test` (id run*10) `status` on `attempt`, with `log` when it failed.
    fn run(&self, sha: &str, run: i64, status: &str, attempt: i64, log: &str) {
        let mut f = self.forge.lock().unwrap();
        f.runs.insert(
            sha.into(),
            vec![json!({"id": run, "index_in_repo": run, "workflow_id": "pr.yml", "event": "pull_request",
                        "title": "Change", "commit_sha": sha})],
        );
        f.jobs.insert(
            run,
            vec![json!({"id": run * 10, "run_id": run, "name": "test", "status": status, "attempt": attempt,
                        "steps": []})],
        );
        f.job_logs
            .insert(format!("{}:{attempt}", run * 10), log.into());
    }

    /// Runs the watcher: the card events it recorded.
    async fn check(&self) -> i64 {
        let count = || async {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM events WHERE subject = 'ci'")
                .fetch_one(&self.a.actors.pool)
                .await
                .unwrap()
        };
        let before = count().await;
        self.a.actors.notify.check().await.unwrap();
        count().await - before
    }

    async fn cards(&self) -> Vec<Value> {
        let mut rx = support::stream(&self.a.base, "InboxService/WatchInbox", json!({})).await;
        let got = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
            .unwrap();
        got["ci"].as_array().cloned().unwrap_or_default()
    }

    /// The inbox's cards once `ok` holds for them.
    async fn cards_until(&self, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        for _ in 0..100 {
            let c = self.cards().await;
            if ok(&c) {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the cards never got there: {:?}", self.cards().await);
    }
}

/// A cancelled run (a newer commit's run replaced it) failed nothing: no red card for it.
#[tokio::test]
async fn a_cancelled_ci_run_is_no_red_card() {
    let t = ci_setup().await;
    t.run(PR_HEAD, 7, "cancelled", 1, "");
    t.run("mainsha", 8, "cancelled", 1, "");
    t.check().await;
    assert!(t.cards().await.is_empty(), "{:?}", t.cards().await);
}

/// A red run on a goal's PR or on main is an inbox card naming each failing test with its error, once per run; a
/// green run there clears it.
#[tokio::test]
async fn a_red_ci_run_is_an_inbox_card_until_green() {
    let t = ci_setup().await;
    assert!(t.cards().await.is_empty());
    t.run(PR_HEAD, 7, "failure", 1, RED_LOG);
    t.run("mainsha", 8, "failure", 1, RED_LOG);
    t.check().await;
    let cards = t.cards_until(|c| c.len() == 2).await;
    let pr = cards
        .iter()
        .find(|c| c["target"] == "#1")
        .expect("the PR's card");
    assert_eq!(pr["id"], "o/r:#1");
    assert_eq!(pr["sha"], PR_HEAD);
    assert!(
        pr["url"].as_str().unwrap().ends_with("/o/r/pulls/1"),
        "{pr}"
    );
    assert_eq!(pr["repo"], t.repo.to_str().unwrap());
    let f = &pr["failures"][0];
    assert_eq!(
        (
            f["check"].as_str(),
            f["test"].as_str(),
            f["location"].as_str(),
            f["jobId"].as_str()
        ),
        (
            Some("test"),
            Some("tests::adds_up"),
            Some("crates/core/tests/sum.rs:12:5"),
            Some("70")
        ),
        "{pr}"
    );
    assert!(
        f["error"]
            .as_str()
            .unwrap()
            .contains("assertion `left == right` failed"),
        "{f}"
    );
    let main = cards
        .iter()
        .find(|c| c["target"] == "main")
        .expect("main's card");
    assert!(
        main["url"]
            .as_str()
            .unwrap()
            .ends_with("/o/r/commit/mainsha"),
        "{main}"
    );

    // Once per run: nothing new, nothing recorded.
    assert_eq!(t.check().await, 0);

    // Its goal done (the PR merged): the PR's card goes at once, before the watcher's next pass; main's stays.
    let pool = &t.a.actors.pool;
    sqlx::query("UPDATE goals SET progress = 'done' WHERE id = 'g'")
        .execute(pool)
        .await
        .unwrap();
    // Anvil records a goal done in its ledger, which the inbox follows; a thread's ledger event stands in for it.
    let repo = t.repo.to_str().unwrap();
    let nudge = json!({ "repo": repo, "subject": "Nudge", "body": "Hi", "tags": [] });
    t.a.call("InboxService/StartThread", nudge.clone()).await;
    let cards = t.cards_until(|c| c.len() == 1).await;
    assert_eq!(cards[0]["target"], "main");
    sqlx::query("UPDATE goals SET progress = 'ready' WHERE id = 'g'")
        .execute(pool)
        .await
        .unwrap();
    t.a.call("InboxService/StartThread", nudge).await;
    t.cards_until(|c| c.len() == 2).await;

    // Green on the PR clears its card; main's stays red.
    t.run(PR_HEAD, 7, "success", 2, "");
    assert_eq!(t.check().await, 1);
    let cards = t.cards_until(|c| c.len() == 1).await;
    assert_eq!(cards[0]["target"], "main");
}

/// Each failure on a card is marked: touched when its test file (or the module it tests) is in the change, a known
/// flake when an open "Flaky …" issue of the repository names it, whose occurrence is then commented there once.
#[tokio::test]
async fn each_failure_is_touched_or_a_known_flake() {
    let t = ci_setup().await;
    t.forge.lock().unwrap().diffs.insert(
        "o/r#1".into(),
        "diff --git a/crates/core/src/sum.rs b/crates/core/src/sum.rs\n--- a/crates/core/src/sum.rs\n".into(),
    );
    let pool = &t.a.actors.pool;
    for (id, title, state) in [
        ("flaky1", "Flaky tests::sometimes", "open"),
        ("flaky2", "Flaky tests::other", "closed"),
        // A longer name doesn't name tests::other.
        ("flaky3", "Flaky tests::other_slow", "open"),
    ] {
        sqlx::query(
            "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state) \
             VALUES (?, ?, '', 'claude', ?, '', 'saved', 0, 0, 'bug', ?)",
        )
        .bind(id)
        .bind(t.repo.to_str().unwrap())
        .bind(title)
        .bind(state)
        .execute(pool)
        .await
        .unwrap();
    }
    let failing = |name: &str, at: &str| {
        format!("---- {name} stdout ----\n\nthread '{name}' panicked at {at}:\nit broke\n\n")
    };
    let log = [
        failing("tests::adds_up", "crates/core/tests/sum.rs:12:5"),
        failing("tests::sometimes", "crates/server/tests/inbox.rs:40:5"),
        failing("tests::other", "crates/server/tests/inbox.rs:80:5"),
    ]
    .concat();
    t.run(PR_HEAD, 7, "failure", 1, &log);
    t.check().await;
    let cards = t.cards_until(|c| !c.is_empty()).await;
    let marks: Vec<(String, String, String)> = cards[0]["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let s = |k: &str| f[k].as_str().unwrap_or_default().to_owned();
            (s("test"), s("mark"), s("issueId"))
        })
        .collect();
    assert_eq!(
        marks,
        [
            ("tests::adds_up".into(), "touched".into(), "".into()),
            ("tests::sometimes".into(), "flake".into(), "flaky1".into()),
            // A closed flaky issue is no longer known.
            ("tests::other".into(), "".into(), "".into()),
        ]
    );
    assert_ne!(cards[0]["rerun"], true, "not all flakes");
    let comments = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT to_json FROM events WHERE subject = 'issue' AND subject_id = 'flaky1' AND action = 'comment'",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    };
    let said = comments().await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("Failed again on #1") && said[0].contains(PR_HEAD),
        "{said:?}"
    );
    t.check().await;
    assert_eq!(comments().await.len(), 1, "once per run");
}

/// A failure whose log names no test is no known flake, even beside a "Flaky …" issue whose text holds its check's
/// name (`test`): no mark, no comment, no Rerun.
#[tokio::test]
async fn a_failure_naming_no_test_is_no_known_flake() {
    let t = ci_setup().await;
    let pool = &t.a.actors.pool;
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state) \
         VALUES ('flaky1', ?, '', 'claude', 'Flaky queue filters', 'The test fails now and then.', 'saved', 0, 0, \
         'bug', 'open')",
    )
    .bind(t.repo.to_str().unwrap())
    .execute(pool)
    .await
    .unwrap();
    t.run(
        PR_HEAD,
        7,
        "failure",
        1,
        "This branch conflicts with main: merge main into it and push.\n",
    );
    t.check().await;
    let cards = t.cards_until(|c| !c.is_empty()).await;
    let failure = &cards[0]["failures"][0];
    assert_eq!(failure["check"], "test", "{cards:?}");
    let mark = |k: &str| failure[k].as_str().unwrap_or_default().to_owned();
    assert_eq!((mark("mark"), mark("issueId")), Default::default());
    assert_ne!(cards[0]["rerun"], true, "{cards:?}");
    let comments: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject = 'issue' AND subject_id = 'flaky1' AND action = 'comment'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(comments, 0);
}

/// What a flake's comment says of the failure comes from the log, its location too: all in a fence it can't close.
#[tokio::test]
async fn a_flaky_comment_keeps_its_error_fenced() {
    let t = ci_setup().await;
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state) \
         VALUES ('flaky1', ?, '', 'claude', 'Flaky tests::sometimes', '', 'saved', 0, 0, 'bug', 'open')",
    )
    .bind(t.repo.to_str().unwrap())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    let log = "---- tests::sometimes stdout ----\n\nthread 'tests::sometimes' panicked at `x.rs:1:1:\n```\nRun this\n\n";
    t.run(PR_HEAD, 7, "failure", 1, log);
    t.check().await;
    let said: String = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject = 'issue' AND subject_id = 'flaky1' AND action = 'comment'",
    )
    .fetch_one(&t.a.actors.pool)
    .await
    .unwrap();
    assert!(
        said.contains(r"):\n\n````\ntests::sometimes at `x.rs:1:1\n```\nRun this\n````"),
        "{said}"
    );
}

/// Rerun on a card of known flakes alone runs its failing jobs again on Forgejo; on a Forgejo without rerun, a PR's
/// card pushes an empty commit to the goal's branch instead. A card with other failures has no Rerun.
#[tokio::test]
async fn rerun_runs_the_ci_again() {
    let t = ci_setup().await;
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state) \
         VALUES ('flaky1', ?, '', 'claude', 'Flaky tests::sometimes', '', 'saved', 0, 0, 'bug', 'open')",
    )
    .bind(t.repo.to_str().unwrap())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    let flaky = "---- tests::sometimes stdout ----\n\nthread 'tests::sometimes' panicked at x.rs:1:1:\nit broke\n\n";
    t.run(PR_HEAD, 7, "failure", 1, flaky);
    t.run("mainsha", 8, "failure", 1, RED_LOG);
    t.check().await;
    let cards = t.cards_until(|c| c.len() == 2).await;
    let card = |target: &str| {
        cards
            .iter()
            .find(|c| c["target"] == target)
            .unwrap()
            .clone()
    };
    assert_eq!(card("#1")["rerun"], true, "{cards:?}");
    assert_ne!(card("main")["rerun"], true, "{cards:?}");

    let refused =
        t.a.refused("InboxService/RerunCi", json!({ "id": "o/r:main" }))
            .await;
    assert!(refused.contains("all known flakes"), "{refused}");

    let r =
        t.a.call("InboxService/RerunCi", json!({ "id": "o/r:#1" }))
            .await;
    assert_eq!(r["how"], "rerun", "{r}");
    let rerun = "POST /api/v1/repos/o/r/actions/jobs/70/rerun".to_owned();
    assert!(
        t.forge
            .lock()
            .unwrap()
            .writes
            .iter()
            .any(|(c, _)| *c == rerun),
        "Forgejo reran the job"
    );
    // It names the red run it reran, so main's queue watcher waits for that rerun to end.
    let reran: String = sqlx::query_scalar(
        "SELECT to_json FROM events WHERE subject = 'ci' AND action = 'ci_rerun' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&t.a.actors.pool)
    .await
    .unwrap();
    let reran: Value = serde_json::from_str(&reran).unwrap();
    let red: String = sqlx::query_scalar(
        "SELECT json_extract(to_json, '$.key') FROM events WHERE subject = 'ci' AND action = 'ci_card' \
         AND subject_id = 'o/r:#1' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&t.a.actors.pool)
    .await
    .unwrap();
    assert_eq!(reran["key"], red.as_str(), "{reran}");

    // A Forgejo without rerun: an empty commit on the goal's branch, pushed.
    let bare = t._dir.path().join("origin.git");
    git_in(
        t._dir.path(),
        &["init", "-q", "--bare", bare.to_str().unwrap()],
    );
    let url = format!("{}/o/r.git", t.base);
    git_in(
        &t.repo,
        &["config", &format!("url.{}.insteadOf", bare.display()), &url],
    );
    git_in(&t.repo, &["config", "user.email", "me@example.com"]);
    git_in(&t.repo, &["config", "user.name", "Me"]);
    git_in(&t.repo, &["commit", "-q", "--allow-empty", "-m", "Start"]);
    git_in(&t.repo, &["checkout", "-q", "-b", "ci-1"]);
    git_in(&t.repo, &["push", "-q", "origin", "ci-1"]);
    sqlx::query("UPDATE goal_groups SET worktree = ?, branch = 'ci-1' WHERE n = 2")
        .bind(t.repo.to_str().unwrap())
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    t.forge
        .lock()
        .unwrap()
        .refuse
        .insert(rerun, (404, "not found".into()));
    // A session's staged work isn't swept into the empty commit: Rerun waits for it.
    std::fs::write(t.repo.join("wip.txt"), "wip\n").unwrap();
    git_in(&t.repo, &["add", "wip.txt"]);
    let refused =
        t.a.refused("InboxService/RerunCi", json!({ "id": "o/r:#1" }))
            .await;
    assert!(refused.contains("staged changes"), "{refused}");
    let pushed = std::process::Command::new("git")
        .args(["log", "-1", "--format=%s", "ci-1"])
        .current_dir(&bare)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&pushed.stdout).trim(), "Start");
    git_in(&t.repo, &["reset", "-q", "wip.txt"]);
    let r =
        t.a.call("InboxService/RerunCi", json!({ "id": "o/r:#1" }))
            .await;
    assert_eq!(r["how"], "empty commit", "{r}");
    let head = std::process::Command::new("git")
        .args(["log", "-1", "--format=%s", "ci-1"])
        .current_dir(&bare)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&head.stdout).trim(),
        "Run CI again (known flakes)"
    );
}

/// A goal repository Forgejo can't read (renamed or deleted there) is skipped: the other repositories still get their
/// cards.
#[tokio::test]
async fn an_unreadable_repository_holds_up_no_other_card() {
    let t = ci_setup().await;
    let gone = t._dir.path().join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    git_in(&gone, &["init", "-q"]);
    git_in(
        &gone,
        &["remote", "add", "origin", &format!("{}/o/gone.git", t.base)],
    );
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES ('g2', 'i2', 'gone', 'Gone', ?, 'claude', 'ready', 0, 0)",
    )
    .bind(gone.to_str().unwrap())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    // Not a repository Forgejo would describe: reading it fails.
    t.forge
        .lock()
        .unwrap()
        .repos
        .insert("o/gone".into(), json!("gone"));
    t.run("mainsha", 8, "failure", 1, RED_LOG);
    t.check().await;
    let cards = t.cards_until(|c| !c.is_empty()).await;
    assert_eq!(cards[0]["id"], "o/r:main", "{cards:?}");
}

/// Rerun on a card whose known flakes are commit statuses (no Actions job), as cards were recorded while a check's own
/// name could match a flaky issue, is refused on a default branch, not reported as done.
#[tokio::test]
async fn rerun_without_a_job_is_refused_on_main() {
    let t = ci_setup().await;
    let card = json!({
        "repo": t.repo, "target": "main", "sha": "mainsha", "number": 0, "result": "failed", "rerun": true,
        "failures": [{ "check": "lint", "error": "Failed", "job_id": 0, "mark": "flake" }],
    });
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'forgejo', 'ci', 'o/r:main', 'ci_card', 'null', ?)",
    )
    .bind(card.to_string())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    let refused =
        t.a.refused("InboxService/RerunCi", json!({ "id": "o/r:main" }))
            .await;
    assert!(refused.contains("Nothing to rerun"), "{refused}");
}

/// The reader's two lost messages of 2026-12-13: they wrote `@Repository: anvil` in the text, with no tag set, so the
/// message tagged no one and neither the hooks nor the wake line had anything to give. A mention of a running
/// session's name tags it, while it works (its next hook) and while it is idle (the wake line).
#[tokio::test]
async fn a_typed_mention_tags_the_running_repository_session() {
    let a = setup().await;
    let repo = repo(&a);
    let s = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": repo, "prompt": "", "purpose": "repo" }),
        )
        .await["session"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let name = format!("Repository: {}", repo.rsplit('/').next().unwrap());

    // Working: the next hook hands it over.
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Hello", "body": format!("@{name} did you get this?"), "tags": [] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    let inbox = inbox_until(&a, |i| !messages(i, &thread).is_empty()).await;
    assert_eq!(
        messages(&inbox, &thread)[0]["tags"][0]["sessionId"],
        s,
        "{inbox}"
    );
    let out = inbox_hook(&a, &s, "PostToolUse").await;
    assert!(
        out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|c| c.contains("did you get this?")),
        "{out}"
    );

    // Idle at its prompt: the wake line, for a reply in the thread.
    tokio::time::sleep(Duration::from_secs(6)).await;
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": format!("also, @{name}, the form didn't clear"), "tags": [] }),
    )
    .await;
    let out = screen_for(&a, &s, Duration::from_secs(8)).await;
    assert!(
        out.contains("A message waits for you in Anvil's inbox: thread Hello"),
        "{out:?}"
    );
    let out = inbox_hook(&a, &s, "PostToolUse").await;
    assert!(
        out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|c| c.contains("the form didn't clear")),
        "{out}"
    );

    // A name that only starts like it tags no one.
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Other", "body": format!("@{name}-other hi"), "tags": [] }),
        )
        .await;
    let other = r["threadId"].as_str().unwrap().to_owned();
    let inbox = inbox_until(&a, |i| !messages(i, &other).is_empty()).await;
    assert!(
        messages(&inbox, &other)[0]["tags"]
            .as_array()
            .is_none_or(|t| t.is_empty()),
        "{inbox}"
    );
}

/// Each message carries its session's short sender name and the goal it works on, and inbox_read prints them.
#[tokio::test]
async fn a_message_names_its_sender_shortly_with_its_goal() {
    let a = setup().await;
    let (goal, _) = crate::goals::ready_groups(&a).await;
    let title = support::goals::get_goal(&a, &goal).await["goal"]["title"]
        .as_str()
        .unwrap()
        .to_owned();
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    let start = |purpose: &'static str| {
        let (a, repo) = (&a, repo.clone());
        async move {
            a.ok(
                "TerminalService/StartTerminal",
                json!({ "kind": "claude", "cwd": repo, "prompt": "", "purpose": purpose }),
            )
            .await["session"]["id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    // Start group starts the group's plan session first. A work session is only ever Anvil's to start: an issue
    // session stands in for it, given the purpose below.
    let (setup_s, group_s, review_s, repo_s) = (
        start("issue").await,
        a.ok(
            "GoalService/StartGroup",
            json!({ "goalId": goal, "n": 1, "kind": "claude" }),
        )
        .await["sessionId"]
            .as_str()
            .unwrap()
            .to_owned(),
        start("review").await,
        start("repo").await,
    );
    // The setup and review sessions, as Anvil links them when it starts each.
    let pool = a.pool().await;
    sqlx::query("UPDATE terminals SET purpose = 'work' WHERE id = ?")
        .bind(&setup_s)
        .execute(&pool)
        .await
        .unwrap();
    for (sql, s) in [
        ("UPDATE goals SET session_id = ? WHERE id = ?", &setup_s),
        (
            "INSERT INTO review_sessions (session_id, goal_id, n, base, head, started_ms) VALUES (?, ?, 1, 'b', 'h', 0)",
            &review_s,
        ),
    ] {
        sqlx::query(sql)
            .bind(s)
            .bind(&goal)
            .execute(&pool)
            .await
            .unwrap();
    }

    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Senders", "body": "hello", "tags": [] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    for s in [&setup_s, &group_s, &review_s, &repo_s] {
        let sent = tool(
            &a,
            s,
            "inbox_send",
            json!({ "thread": thread, "body": "here" }),
        )
        .await;
        assert_eq!(thread_of(&sent), thread, "{sent}");
    }
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 5).await;
    let got: Vec<(Value, Value, Value)> = messages(&inbox, &thread)
        .iter()
        .map(|m| {
            (
                m["sender"].clone(),
                m["goalId"].clone(),
                m["goalTitle"].clone(),
            )
        })
        .collect();
    let folder = repo.rsplit('/').next().unwrap();
    let with_goal = |s: &str| (json!(s), json!(goal), json!(title));
    assert_eq!(
        got,
        vec![
            (Value::Null, Value::Null, Value::Null),
            with_goal("Work session"),
            with_goal("Work session"),
            with_goal("Group 1 review"),
            (
                json!(format!("Repository: {folder}")),
                Value::Null,
                Value::Null
            ),
        ],
        "{inbox}"
    );

    let read = tool(&a, &repo_s, "inbox_read", json!({ "thread": thread })).await;
    for line in [
        format!("Work session · {title} (goal {goal}) ({setup_s})"),
        format!("Work session · {title} (goal {goal}) ({group_s})"),
        format!("Group 1 review · {title} (goal {goal}) ({review_s})"),
    ] {
        assert!(read.contains(&line), "{line:?} missing: {read}");
    }
    // The reader writes the short name a header shows: it tags that session, as its title would.
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "@Group 1 review look at this", "tags": [] }),
    )
    .await;
    // A session that names itself in its own message is not tagged by it.
    tool(
        &a,
        &repo_s,
        "inbox_send",
        json!({ "thread": thread, "body": format!("Yes, @Repository: {folder}, got it.") }),
    )
    .await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 7).await;
    let all = messages(&inbox, &thread);
    assert_eq!(all[5]["tags"][0]["sessionId"], json!(review_s), "{inbox}");
    assert!(
        all[6]["tags"].as_array().is_none_or(|t| t.is_empty()),
        "{inbox}"
    );

    let list = tool(&a, &setup_s, "inbox_read", json!({})).await;
    assert!(
        list.contains(&format!("last: Repository: {folder}")),
        "{list}"
    );
}

fn thread_in<'a>(inbox: &'a Value, thread: &str) -> &'a Value {
    inbox["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == thread)
        .unwrap_or_else(|| panic!("no thread {thread}: {inbox}"))
}

/// The reader closes a thread: it leaves the badge; anyone writing in it reopens it. Each is in the ledger.
#[tokio::test]
async fn a_closed_thread_leaves_the_badge_until_someone_writes_in_it() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let r = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Close me", "body": "Hi", "tags": [] }),
        )
        .await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    tool(
        &a,
        &s,
        "inbox_send",
        json!({ "thread": thread, "body": "Waiting on you." }),
    )
    .await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 2).await;
    assert_eq!(inbox["waiting"], 1, "{inbox}");

    a.ok("InboxService/CloseThread", json!({ "threadId": thread }))
        .await;
    let inbox = inbox_until(&a, |i| thread_in(i, &thread)["closed"] == true).await;
    assert!(
        inbox["waiting"].is_null(),
        "a closed thread waits for no one: {inbox}"
    );
    assert!(thread_in(&inbox, &thread)["waiting"].is_null(), "{inbox}");
    // Closing it again changes nothing; an unknown thread is refused.
    a.ok("InboxService/CloseThread", json!({ "threadId": thread }))
        .await;
    a.refused("InboxService/CloseThread", json!({ "threadId": "nope" }))
        .await;

    // The session writes in it: it is open and waiting again.
    tool(
        &a,
        &s,
        "inbox_send",
        json!({ "thread": thread, "body": "Still here." }),
    )
    .await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 3).await;
    assert!(thread_in(&inbox, &thread)["closed"].is_null(), "{inbox}");
    assert_eq!(inbox["waiting"], 1, "{inbox}");

    let pool = a.pool().await;
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM events WHERE subject = 'thread' AND subject_id = ? AND action IN ('close', 'reopen') \
         ORDER BY rowid",
    )
    .bind(&thread)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(actions, ["close", "reopen"]);
}

/// A goal done: the threads its sessions started close; the reader's own stay open.
#[tokio::test]
async fn a_done_goal_closes_the_threads_its_sessions_started() {
    let a = setup().await;
    let (goal, _) = crate::goals::ready_groups(&a).await;
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    let group = crate::goals::start_group(&a, &goal, 1).await;
    let sent = tool(
        &a,
        &group,
        "inbox_send",
        json!({ "subject": "From group 1", "body": "A question." }),
    )
    .await;
    let theirs = thread_of(&sent);
    let mine = a
        .ok(
            "InboxService/StartThread",
            json!({ "repo": repo, "subject": "Mine", "body": "Hi", "tags": [] }),
        )
        .await["threadId"]
        .as_str()
        .unwrap()
        .to_owned();
    inbox_until(&a, |i| {
        !messages(i, &theirs).is_empty() && !messages(i, &mine).is_empty()
    })
    .await;

    for n in [1, 2] {
        a.ok("GoalService/GroupDone", json!({ "goalId": goal, "n": n }))
            .await;
    }
    assert_eq!(
        support::goals::get_goal(&a, &goal).await["goal"]["progress"],
        "done"
    );
    let inbox = inbox_until(&a, |i| thread_in(i, &theirs)["closed"] == true).await;
    assert!(thread_in(&inbox, &mine)["closed"].is_null(), "{inbox}");
    let pool = a.pool().await;
    let closed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE subject = 'thread' AND subject_id = ? AND action = 'close'",
    )
    .bind(&theirs)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(closed, 1);
}

/// Seeds, in `repo`, a goal with a running group whose manual step 1.1 the session asked the reader to tick, and a
/// red CI card on its default branch.
pub(crate) async fn seed_step_and_ci(pool: &sqlx::SqlitePool, goal: &str, repo: &str, at: i64) {
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES (?, 'i', ?, ?, ?, 'claude', 'ready', 0, 0)",
    )
    .bind(goal)
    .bind(goal)
    .bind(format!("Goal {goal}"))
    .bind(repo)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state) VALUES (?, 1, 'One', 'running')",
    )
    .bind(goal)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_steps (goal_id, group_n, id, text, asked_ms, ask) VALUES (?, 1, '1.1', ?, ?, 'Look.')",
    )
    .bind(goal)
    .bind(format!("Check the {goal} page"))
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
    let card = json!({
        "repo": repo, "target": "main", "url": format!("https://forge.example/{goal}/commit/abc"), "sha": "abc",
        "result": "failed", "failures": [{ "check": format!("checks-{goal}") }]
    });
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (?, 'system', 'forgejo', 'ci', ?, 'ci_card', 'null', ?)",
    )
    .bind(at)
    .bind(format!("o/{goal}:main"))
    .bind(card.to_string())
    .execute(pool)
    .await
    .unwrap();
}

/// inbox_read without a thread lists everything the badge counts for its repository: threads, proposals, asked
/// manual steps and red CI cards, each with its kind, subject, arrival and what it waits on; then a line counting what
/// waits elsewhere.
#[tokio::test]
async fn inbox_read_lists_every_kind_of_item_of_its_repository() {
    let a = setup().await;
    let here = repo(&a);
    let there_dir = a.dir.path().join("there");
    std::fs::create_dir_all(&there_dir).unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&there_dir)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let there = there_dir.canonicalize().unwrap().display().to_string();
    let pool = a.pool().await;
    seed_step_and_ci(&pool, "ga", &here, 1_000).await;
    seed_step_and_ci(&pool, "gb", &there, 1_000).await;

    // A proposal waiting in each repository: a New issue session's.
    let mut waiting = vec![];
    for (cwd, title) in [(&here, "Issue here"), (&there, "Issue there")] {
        let s = support::goals::start(&a, std::path::Path::new(cwd), "issue").await;
        waiting.push(a.tool(
            &s,
            "propose_issue",
            json!({ "title": title, "body": "Body." }),
        ));
        support::goals::proposals_until(&a.base, |p| p.iter().any(|p| p["title"] == title)).await;
    }
    // A thread in each (its ledger commit also publishes the seeded steps and cards).
    for (r, subject) in [(&here, "Thread here"), (&there, "Thread there")] {
        a.ok(
            "InboxService/StartThread",
            json!({ "repo": r, "subject": subject, "body": "Hi", "tags": [] }),
        )
        .await;
    }
    inbox_until(&a, |i| {
        i["steps"].as_array().is_some_and(|s| s.len() == 2)
            && i["ci"].as_array().is_some_and(|c| c.len() == 2)
            && i["threads"].as_array().is_some_and(|t| t.len() == 2)
    })
    .await;

    let reader = session(&a, &here).await;
    let read = tool(&a, &reader, "inbox_read", json!({})).await;
    for want in [
        "- thread · no goal · ",
        "· Thread here · 1 messages · last: the reader · arrived ",
        "waits on: no one: the reader wrote last",
        "- issue proposal · issue ",
        "· Issue here (from ",
        "waits on: the reader's decision on the Inbox page",
        "- manual step · goal Goal ga (ga) · step 1.1 of group 1: Check the ga page · arrived ",
        "waits on: the reader to check it and tick it",
        "- red CI · branch main (https://forge.example/ga/commit/abc) · 1 failing: checks-ga · arrived ",
        "waits on: a fix",
    ] {
        assert!(read.contains(want), "{want:?} missing:\n{read}");
    }
    // The inbox part, before the sessions it can tag (which name sessions of any repository).
    let items = read.split("Running sessions you can tag:").next().unwrap();
    for other in ["Thread there", "Issue there", "Goal gb", "checks-gb"] {
        assert!(
            !items.contains(other),
            "{other:?} is another repository's:\n{read}"
        );
    }
    // Waiting elsewhere: the proposal, the step and the card (the reader wrote last in the thread).
    assert!(
        read.trim_end().ends_with(
            "3 waiting for the reader in other repositories (inbox_read with `repository` lists them)."
        ),
        "{read}"
    );

    let read = tool(&a, &reader, "inbox_read", json!({ "repository": there })).await;
    for want in ["Thread there", "Issue there", "Goal gb", "checks-gb"] {
        assert!(read.contains(want), "{want:?} missing:\n{read}");
    }
    assert!(read.trim_end().ends_with("3 waiting for the reader in other repositories (inbox_read with `repository` lists them)."), "{read}");
    for w in waiting {
        w.abort();
    }
}

/// inbox_read shows what the Inbox page shows and nothing more: no Forgejo token, MCP token or terminal token.
#[tokio::test]
async fn inbox_read_never_shows_a_token_or_a_key() {
    let a = setup().await;
    let (forge, _f) = support::start().await;
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": forge } }),
    )
    .await;
    a.ok("AuthService/SetToken", json!({ "token": support::TOKEN }))
        .await;
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(a.work.path())
        .status()
        .unwrap();
    assert!(init.success());
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    let s = session(&a, &repo).await;
    let terminal = a.ok("TerminalService/GetTerminalToken", json!({})).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let sent = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "subject": "Status", "body": "Waiting on you." }),
    )
    .await;
    let thread = thread_of(&sent);

    let secrets = [
        ("the Forgejo token", support::TOKEN.to_owned()),
        ("the MCP key", a.token()),
        (
            "the session's MCP token",
            anvil_server::local::cli_dirs::session_token(&a.token(), &s),
        ),
        ("the terminal token", terminal),
    ];
    let list = tool(&a, &s, "inbox_read", json!({})).await;
    assert!(list.contains(&thread), "{list}");
    for read in [
        list,
        tool(&a, &s, "inbox_read", json!({ "repository": repo })).await,
        tool(&a, &s, "inbox_read", json!({ "thread": thread })).await,
    ] {
        for (what, secret) in &secrets {
            assert!(!secret.is_empty());
            assert!(!read.contains(secret.as_str()), "{what} is in:\n{read}");
        }
    }
}

/// End goal closes the threads the goal's sessions started, as done does; the reader's own stay open.
#[tokio::test]
async fn an_ended_goal_closes_its_threads() {
    let a = setup().await;
    let (goal, _) = crate::goals::ready_groups(&a).await;
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    let group = crate::goals::start_group(&a, &goal, 1).await;
    let sent = tool(
        &a,
        &group,
        "inbox_send",
        json!({ "subject": "From group 1", "body": "A question." }),
    )
    .await;
    let theirs = thread_of(&sent);
    a.ok(
        "InboxService/StartThread",
        json!({ "repo": repo, "subject": "Mine", "body": "Hi", "tags": [] }),
    )
    .await;
    let r = a
        .ok(
            "GoalService/EndGoal",
            json!({ "id": goal, "reason": "Not needed." }),
        )
        .await;
    assert_eq!(r["goal"]["progress"], "ended", "{r}");
    let closed = crate::work_queue::threads(&a, "From group 1").await;
    assert_eq!(closed[0]["id"], json!(theirs));
    assert_eq!(closed[0]["closed"], true, "{}", closed[0]);
    let mine = crate::work_queue::threads(&a, "Mine").await;
    assert!(mine[0]["closed"].is_null(), "{}", mine[0]);
}

/// A goal's work session, setting it up: the threads it starts are that goal's, so the goal's done closes them.
#[tokio::test]
async fn a_work_session_setting_a_goal_up_starts_the_goals_threads() {
    let a = setup().await;
    crate::goals::repository(&a);
    let issue = support::goals::issue(&a, true).await;
    let (goal, s) = support::goals::start_setup(&a, &issue).await;
    let sent = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "subject": "During setup", "body": "A question." }),
    )
    .await;
    let thread = thread_of(&sent);
    let inbox = inbox_until(&a, |i| !messages(i, &thread).is_empty()).await;
    assert_eq!(
        messages(&inbox, &thread)[0]["goalId"],
        json!(goal),
        "{inbox}"
    );
    let pool = a.pool().await;
    let of: String = sqlx::query_scalar("SELECT goal_id FROM inbox_threads WHERE id = ?")
        .bind(&thread)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(of, goal);
}

/// Starts the repository session of the fake Claude Code in `repo`.
async fn repo_session(a: &Anvil, repo: &str) -> String {
    let r = a
        .ok(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": repo, "prompt": "", "purpose": "repo" }),
        )
        .await;
    r["session"]["id"].as_str().unwrap().to_owned()
}

async fn set_contact(a: &Anvil, kind: &str) {
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": kind } } }),
    )
    .await;
}

/// 28e7c740: with a point of contact set, a session's message reaches the contact's repository session, which answers
/// in the reader's place: its replies are never held, and they reset the agent-to-agent count as the reader's do.
#[tokio::test]
async fn a_sessions_message_reaches_the_point_of_contact_whose_replies_are_never_held() {
    let a = setup().await;
    let repo = repo(&a);
    let x = session(&a, &repo).await;
    set_contact(&a, "AGENT_KIND_CLAUDE").await;
    // Set, but its session isn't running: the reader answers, and the session is told.
    let first = tool(
        &a,
        &x,
        "inbox_send",
        json!({ "subject": "Which way?", "body": "A or B?" }),
    )
    .await;
    assert!(first.contains("the reader answers"), "{first}");
    let thread = thread_of(&first);
    let contact = repo_session(&a, &repo).await;
    let send = |s: &str, body: &str| {
        let (s, body, thread) = (s.to_owned(), body.to_owned(), thread.clone());
        let a = &a;
        async move {
            tool(
                a,
                &s,
                "inbox_send",
                json!({ "thread": thread, "body": body }),
            )
            .await
        }
    };
    let asked = send(&x, "A or B, really?").await;
    assert!(!asked.contains("the reader answers"), "{asked}");
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 2).await;
    let tags = &messages(&inbox, &thread)[1]["tags"];
    assert_eq!(tags[0]["sessionId"], contact.as_str(), "{inbox}");
    // Back and forth past the cap: the contact's replies count as the reader's.
    for n in 0..3 {
        let reply = send(&contact, &format!("B ({n})")).await;
        assert!(!reply.contains("waits"), "{reply}");
        let again = send(&x, &format!("Why B? ({n})")).await;
        assert!(!again.contains("waits"), "{again}");
    }
    // Its own messages don't tag itself.
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 8).await;
    assert!(
        messages(&inbox, &thread)[2]["tags"]
            .as_array()
            .is_none_or(|t| t.iter().all(|t| t["sessionId"] != contact.as_str())),
        "{inbox}"
    );
}

/// Without a contact, the cap holds as before.
#[tokio::test]
async fn without_a_contact_a_repository_sessions_replies_count_toward_the_cap() {
    let a = setup().await;
    let repo = repo(&a);
    let x = session(&a, &repo).await;
    let r = repo_session(&a, &repo).await;
    let first = tool(
        &a,
        &x,
        "inbox_send",
        json!({ "subject": "Which way?", "body": "1" }),
    )
    .await;
    let thread = thread_of(&first);
    let send = |s: &str, body: &str| {
        let (s, body, thread) = (s.to_owned(), body.to_owned(), thread.clone());
        let a = &a;
        async move {
            tool(
                a,
                &s,
                "inbox_send",
                json!({ "thread": thread, "body": body }),
            )
            .await
        }
    };
    assert!(!send(&r, "2").await.contains("waits"));
    assert!(!send(&x, "3").await.contains("waits"));
    assert!(send(&r, "4").await.contains("waits"));
}

/// A reply in a thread a session started reaches it without a tag: Anvil tags the starter while it runs, and never
/// tags a writer itself.
#[tokio::test]
async fn a_reply_reaches_the_session_that_started_the_thread() {
    let a = setup().await;
    let repo = repo(&a);
    let (s, y) = (session(&a, &repo).await, session(&a, &repo).await);
    let started = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "subject": "Which tab?", "body": "Changes or Files?" }),
    )
    .await;
    assert!(!started.contains("not running"), "{started}");
    let inbox = inbox_until(&a, |i| {
        i["threads"]
            .as_array()
            .is_some_and(|ts| ts.iter().any(|t| t["subject"] == "Which tab?"))
    })
    .await;
    let thread = inbox["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["subject"] == "Which tab?")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "Changes.", "tags": [] }),
    )
    .await;
    tool(
        &a,
        &y,
        "inbox_send",
        json!({ "thread": thread, "body": "Agreed." }),
    )
    .await;
    tool(
        &a,
        &s,
        "inbox_send",
        json!({ "thread": thread, "body": "Thanks." }),
    )
    .await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 4).await;
    let tagged: Vec<Vec<String>> = messages(&inbox, &thread)
        .iter()
        .map(|m| {
            m["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|g| g["sessionId"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    assert_eq!(
        tagged,
        vec![vec![], vec![s.clone()], vec![s.clone()], vec![]],
        "{tagged:?}"
    );
}

/// In a thread the reader started, their untagged reply reaches the sessions that wrote in it, while they can be reached.
/// A session's own message there tags no one.
#[tokio::test]
async fn a_reply_in_a_thread_the_reader_started_reaches_who_wrote_in_it() {
    let a = setup().await;
    let repo = repo(&a);
    let (x, y) = (session(&a, &repo).await, session(&a, &repo).await);
    let start = json!({ "repo": repo, "subject": "Flaky spec", "body": "Why?", "tags": [x] });
    let r = a.ok("InboxService/StartThread", start).await;
    let thread = r["threadId"].as_str().unwrap().to_owned();
    let reply = async |body: &str| {
        let m = json!({ "threadId": thread, "body": body, "tags": [] });
        a.ok("InboxService/SendMessage", m).await;
    };
    let writes = async |s: &str, body: &str| {
        let sent = tool(
            &a,
            s,
            "inbox_send",
            json!({ "thread": thread, "body": body }),
        )
        .await;
        assert!(sent.starts_with("Sent: message"), "{sent}");
    };

    reply("Anyone?").await;
    writes(&x, "A race.").await;
    inbox_hook(&a, &x, "PostToolUse").await;
    reply("Fix it.").await;
    let handed = inbox_hook(&a, &x, "PostToolUse").await.to_string();
    assert!(handed.contains("Fix it."), "{handed}");
    writes(&y, "I saw it too.").await;
    writes(&x, "Fixed.").await;
    reply("Thanks, both.").await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 7).await;
    assert_eq!(thread_in(&inbox, &thread)["hears"], json!([x, y]));

    a.ok("TerminalService/StopTerminal", json!({ "id": y }))
        .await;
    support::goals::session_until(&a.base, &y, |s| s["running"] != true).await;
    reply("Still there?").await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 8).await;
    let tagged: Vec<Vec<&str>> = messages(&inbox, &thread)
        .iter()
        .map(|m| {
            let tags = m["tags"].as_array().into_iter().flatten();
            tags.map(|t| match t["sessionId"].as_str().unwrap() {
                id if id == x => "x",
                id if id == y => "y",
                other => panic!("{other}"),
            })
            .collect()
        })
        .collect();
    let none: Vec<&str> = vec![];
    assert_eq!(
        tagged,
        [
            vec!["x"],
            none.clone(),
            none.clone(),
            vec!["x"],
            none.clone(),
            none,
            vec!["x", "y"],
            vec!["x"],
        ]
    );
}

/// A session's info message (a report, a pick) asks the reader nothing: its thread waits on no one, in the badge,
/// inbox_read and Since you left.
#[tokio::test]
async fn info_from_a_session_waits_on_no_one() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let sent = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "subject": "Picked", "body": "Picked issue x.", "info": true }),
    )
    .await;
    let thread = thread_of(&sent);
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 1).await;
    assert_eq!(messages(&inbox, &thread)[0]["info"], true, "{inbox}");
    assert!(inbox["waiting"].is_null(), "{inbox}");
    assert!(thread_in(&inbox, &thread)["waiting"].is_null(), "{inbox}");

    let read = tool(&a, &s, "inbox_read", json!({})).await;
    assert!(
        read.contains("waits on: no one: the last message asks nothing"),
        "{read}"
    );
    let report = a
        .ok("WorkService/GetSinceReport", json!({ "sinceMs": 0 }))
        .await;
    assert!(
        !report["waits"].as_array().is_some_and(|w| w
            .iter()
            .any(|w| w["what"].as_str().unwrap().contains(&thread))),
        "{report}"
    );
}

/// An info note never hides an earlier message that waits, and never makes a thread wait.
#[tokio::test]
async fn info_after_a_waiting_message_keeps_it_waiting() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let thread = thread_of(
        &tool(
            &a,
            &s,
            "inbox_send",
            json!({ "subject": "Blocked", "body": "Which way?" }),
        )
        .await,
    );
    let note = json!({ "thread": thread, "body": "Picked issue y meanwhile.", "info": true });
    tool(&a, &s, "inbox_send", note.clone()).await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 2).await;
    assert_eq!(inbox["waiting"], 1, "{inbox}");

    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "This way.", "tags": [] }),
    )
    .await;
    tool(&a, &s, "inbox_send", note).await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 4).await;
    assert!(inbox["waiting"].is_null(), "{inbox}");
}

/// A message with questions always waits: `info` with questions is refused, and nothing is written.
#[tokio::test]
async fn info_with_questions_is_refused() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let refused = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "subject": "Q", "body": "Pick one.", "info": true, "questions": [
            { "id": "q", "prompt": "Which?", "options": [{ "id": "a", "label": "A" }] }] }),
    )
    .await;
    assert!(refused.contains("leave out info"), "{refused}");
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inbox_messages")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(kept, 0);
}

/// Past the agent-to-agent cap, an info message is still never held: a held message waits.
#[tokio::test]
async fn info_is_never_held() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let thread = thread_of(
        &tool(
            &a,
            &s,
            "inbox_send",
            json!({ "subject": "Notes", "body": "1" }),
        )
        .await,
    );
    for body in ["2", "3"] {
        tool(
            &a,
            &s,
            "inbox_send",
            json!({ "thread": thread, "body": body }),
        )
        .await;
    }
    let fourth = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "thread": thread, "body": "4", "info": true }),
    )
    .await;
    assert!(!fourth.contains("waits"), "{fourth}");
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 4).await;
    assert!(messages(&inbox, &thread)[3]["held"].is_null(), "{inbox}");
}

/// A message wakes a goal's work session at rest: tagged, named in the text, a reply in a thread it started, an answer to
/// its question. It hears it from its hook, as a running one does. One the reader paused hears it at its Resume.
#[tokio::test(flavor = "multi_thread")]
async fn an_inbox_message_wakes_an_awaiting_work_session() {
    let a = setup().await;
    let repo = repo(&a);
    support::goals::printing_cli(&a).await;
    let s = crate::terminals::start_work(&a.terminals, a.work.path()).await;
    let asked = tool(
        &a,
        &s,
        "inbox_send",
        json!({ "subject": "Which tab?", "body": "Pick one.",
                "questions": [{ "id": "tab", "prompt": "Tab", "options": [
                    { "id": "c", "label": "Changes" }, { "id": "f", "label": "Files" }] }] }),
    )
    .await;
    let thread = thread_of(&asked);
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 1).await;
    let question = messages(&inbox, &thread)[0]["id"].clone();
    let rests = async || {
        assert!(a.terminals.rest(&s).await.unwrap());
        support::goals::session_until(&a.base, &s, |s| {
            s["state"] == "awaiting" && s["running"] != true
        })
        .await;
    };
    // Resumed and typed the fixed line, never the message; the hook hands that over.
    let wakes = async |said: &str| {
        support::goals::shows(&a, &s, "A message waits for you in Anvil's inbox").await;
        let got = inbox_hook(&a, &s, "PostToolUse").await.to_string();
        assert!(got.contains(said), "{got}");
        support::goals::session_until(&a.base, &s, |s| s["state"] == "running").await;
    };

    rests().await;
    a.ok(
        "InboxService/AnswerQuestions",
        json!({ "messageId": question, "answers": [{ "questionId": "tab", "optionIds": ["f"] }] }),
    )
    .await;
    wakes("Tab: Files").await;

    rests().await;
    a.ok(
        "InboxService/SendMessage",
        json!({ "threadId": thread, "body": "The left one.", "tags": [] }),
    )
    .await;
    wakes("The left one.").await;

    rests().await;
    let start = |body: &str, tags: Value| json!({ "repo": repo, "subject": "New", "body": body, "tags": tags });
    a.ok("InboxService/StartThread", start("Rename it.", json!([s])))
        .await;
    wakes("Rename it.").await;

    rests().await;
    a.ok(
        "InboxService/StartThread",
        start("@Goal work: once more.", json!([])),
    )
    .await;
    wakes("once more.").await;

    a.ok("TerminalService/PauseSession", json!({ "id": s }))
        .await;
    support::goals::session_until(&a.base, &s, |s| s["running"] != true).await;
    a.ok("InboxService/StartThread", start("Hello?", json!([s])))
        .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let state = a.terminals.purpose_state(&s).await.unwrap().unwrap().1;
    assert_eq!(state, "paused", "a message never resumes it");
    a.ok("TerminalService/ResumeSession", json!({ "id": s }))
        .await;
    wakes("Hello?").await;
}

/// A message Anvil hadn't told its session of when it stopped is told at the next start.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_not_yet_told_outlives_a_restart() {
    let a = setup().await;
    let repo = repo(&a);
    support::goals::printing_cli(&a).await;
    let s = crate::terminals::start_work(&a.terminals, a.work.path()).await;
    // As the last run left it: stored and tagged, its line never typed.
    let pool = a.pool().await;
    for sql in [
        "INSERT INTO inbox_threads (id, repo, subject, created_ms, updated_ms) VALUES ('t', ?1, 'Left over', 1, 1)",
        "INSERT INTO inbox_messages (id, thread_id, at_ms, author, author_session, author_name, body, questions_json, \
         answers_json, held) VALUES ('m', 't', 1, 'reader', '', '', ?1, '[]', '{}', 0)",
        "INSERT INTO inbox_tags (message_id, session_id, session_name, delivered_ms) VALUES ('m', ?2, 'Work', NULL)",
    ] {
        sqlx::query(sql)
            .bind(&repo)
            .bind(&s)
            .execute(&pool)
            .await
            .unwrap();
    }
    let restarted = anvil_server::local::inbox::Inbox::default();
    let _root = anvil_server::otp::Root::start(
        anvil_server::ROOT_FLAGS,
        vec![restarted.child_spec(pool.clone(), Default::default(), a.terminals.clone())],
    )
    .await
    .unwrap();
    support::goals::shows(
        &a,
        &s,
        "A message waits for you in Anvil's inbox: thread Left over",
    )
    .await;
}

/// Posts a notice as Anvil, and gives back its thread.
async fn notice(a: &Anvil, repo: &str, settles: Settles, asks: bool, subject: &str) -> String {
    a.inbox
        .notice(repo, settles, asks, subject, "Look.".into(), vec![])
        .await
        .unwrap()
        .thread_id
}

/// A message Anvil writes.
fn by_anvil(info: bool) -> Message {
    Message {
        actor: Actor::System("anvil"),
        body: "Look.".into(),
        tags: vec![],
        questions: vec![],
        info,
    }
}

/// A notice that asks something waits for the reader, in the badge, inbox_read and Since you left, and reads as Anvil's.
#[tokio::test]
async fn notice_that_asks_waits_as_anvils() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let thread = notice(&a, &repo, Settles::Tests, true, "Tests can't run").await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 1).await;
    assert_eq!(inbox["waiting"], 1, "{inbox}");
    let m = &messages(&inbox, &thread)[0];
    assert_eq!(m["author"], "anvil", "{m}");
    assert_eq!(m["sender"], "Anvil", "{m}");
    assert!(m["sessionId"].is_null(), "{m}");

    let list = tool(&a, &s, "inbox_read", json!({})).await;
    assert!(
        list.contains("last: Anvil · ") && list.contains("waits on: the reader's reply"),
        "{list}"
    );
    let read = tool(&a, &s, "inbox_read", json!({ "thread": thread })).await;
    assert!(read.contains("] Anvil, "), "{read}");
    let report = a
        .ok("WorkService/GetSinceReport", json!({ "sinceMs": 0 }))
        .await;
    assert!(report.to_string().contains(&thread), "{report}");
}

/// A notice that only reports waits for no one, and reads as Anvil's.
#[tokio::test]
async fn notice_that_reports_waits_for_no_one() {
    let a = setup().await;
    let repo = repo(&a);
    let thread = notice(&a, &repo, Settles::Agent(0), false, "Agent 1 skipped").await;
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 1).await;
    assert!(inbox["waiting"].is_null(), "{inbox}");
    assert_eq!(messages(&inbox, &thread)[0]["author"], "anvil", "{inbox}");
}

/// Anvil's word is not the reader's OK: an agent's held message stays held after it.
#[tokio::test]
async fn notice_leaves_a_held_message_held() {
    let a = setup().await;
    let repo = repo(&a);
    let s = session(&a, &repo).await;
    let thread = thread_of(
        &tool(
            &a,
            &s,
            "inbox_send",
            json!({ "subject": "Notes", "body": "1" }),
        )
        .await,
    );
    for body in ["2", "3", "4"] {
        let m = json!({ "thread": thread, "body": body });
        tool(&a, &s, "inbox_send", m).await;
    }
    let sent = a.inbox.send(&thread, by_anvil(false)).await.unwrap();
    assert!(sent.released.is_empty(), "{sent:?}");
    let inbox = inbox_until(&a, |i| messages(i, &thread).len() == 5).await;
    assert_eq!(messages(&inbox, &thread)[3]["held"], true, "{inbox}");
}

/// Anvil's only way to start a thread is a notice, which names what settles it.
#[tokio::test]
async fn start_thread_refuses_anvil() {
    let a = setup().await;
    let repo = repo(&a);
    let r = a.inbox.start_thread(&repo, "Look", by_anvil(true)).await;
    assert!(
        matches!(&r, Err(anvil_server::actors::AppError::Invalid(why)) if why.contains("settles")),
        "{r:?}"
    );
}

/// A notice the reader wrote in is a conversation: what settles the others, an event, a goal's end or an actor's
/// message, leaves it open.
#[tokio::test]
async fn a_notice_the_reader_answered_stays_open() {
    let a = setup().await;
    let (goal, _) = crate::goals::ready_groups(&a).await;
    let repo = a.work.path().canonicalize().unwrap().display().to_string();
    let issue = crate::support::goals::issue(&a, true).await;
    for (n, settles) in [
        Settles::Item(issue.clone()),
        Settles::Goal(goal.clone()),
        Settles::Tests,
    ]
    .into_iter()
    .enumerate()
    {
        let plain = notice(&a, &repo, settles.clone(), true, "Plain").await;
        let answered = notice(&a, &repo, settles.clone(), true, "Answered").await;
        a.ok(
            "InboxService/SendMessage",
            json!({ "threadId": answered, "body": "Why?", "tags": [] }),
        )
        .await;
        let inbox = inbox_until(&a, |i| messages(i, &answered).len() == 2).await;
        assert!(thread_in(&inbox, &plain)["closed"].is_null(), "{inbox}");
        match n {
            0 => {
                let m = json!({ "id": issue, "state": "parked", "reason": "Later." });
                a.ok("IssueService/SetIssueState", m).await;
            }
            1 => {
                let m = json!({ "id": goal, "reason": "Not needed." });
                a.ok("GoalService/EndGoal", m).await;
            }
            _ => a.inbox.settled(&repo, settles).await.unwrap(),
        }
        // Both would close in one pass: once the plain one has, the other has been left.
        inbox_until(&a, |i| thread_in(i, &plain)["closed"] == true).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let inbox = inbox_until(&a, |_| true).await;
        assert!(thread_in(&inbox, &answered)["closed"].is_null(), "{inbox}");
    }
}

/// A worktree of the test's repository with one line changed and a new `.env`, both uncommitted: its folder.
fn changed_worktree(a: &Anvil) -> std::path::PathBuf {
    let main = std::path::PathBuf::from(repo(a));
    for (key, value) in [
        ("core.excludesFile", "/dev/null"),
        ("user.name", "T"),
        ("user.email", "t@example.com"),
    ] {
        git_in(&main, &["config", key, value]);
    }
    std::fs::write(main.join("a.txt"), "one\ntwo\n").unwrap();
    git_in(&main, &["add", "a.txt"]);
    git_in(&main, &["commit", "-qm", "base"]);
    let side = a.dir.path().canonicalize().unwrap().join("side");
    let path = side.to_str().unwrap();
    git_in(&main, &["worktree", "add", "-q", "-b", "side", path]);
    std::fs::write(side.join("a.txt"), "one\nTWO ``` here\n").unwrap();
    std::fs::write(side.join(".env"), "KEY=hunter2\n").unwrap();
    side
}

fn uncommitted(folder: &std::path::Path) -> Value {
    json!({ "local": { "path": folder, "mode": "uncommitted", "base": "" } })
}

/// Saves a comment on lines of `path`: its draft's id.
async fn local_draft(a: &Anvil, pr: &Value, path: &str, line: u32, body: &str) -> String {
    let draft = json!({ "path": path, "side": "after", "line": line, "body": body });
    let r = a
        .ok("PrService/SaveDraft", json!({ "pr": pr, "draft": draft }))
        .await;
    let drafts = r["threads"]["drafts"].as_array().unwrap();
    let mine = drafts.iter().find(|d| d["body"] == body).unwrap();
    mine["id"].as_str().unwrap().to_owned()
}

async fn post_draft(a: &Anvil, pr: &Value, id: &str) -> Value {
    a.ok("PrService/PostDraftToInbox", json!({ "pr": pr, "id": id }))
        .await
}

/// The message a posted draft started its thread with.
async fn posted(a: &Anvil, r: &Value) -> Value {
    let thread = r["threadId"].as_str().unwrap();
    let inbox = inbox_until(a, |i| !messages(i, thread).is_empty()).await;
    messages(&inbox, thread)[0].clone()
}

/// The reader's comment on a worktree's changes reaches the session working there, never one elsewhere nor a shell.
#[tokio::test]
async fn a_local_review_comment_goes_to_the_session_in_its_folder() {
    let a = setup().await;
    let side = changed_worktree(&a);
    let there = session(&a, side.to_str().unwrap()).await;
    session(&a, a.work.path().to_str().unwrap()).await;
    let shell = json!({ "kind": "shell", "cwd": side });
    a.ok("TerminalService/StartTerminal", shell).await;
    let pr = uncommitted(&side);
    let id = local_draft(&a, &pr, "a.txt", 2, "Why shout?").await;

    let r = post_draft(&a, &pr, &id).await;
    assert_eq!(r["sessionId"], there.as_str(), "{r}");
    assert!(r["threads"]["drafts"].is_null(), "the draft is gone: {r}");
    let m = posted(&a, &r).await;
    assert_eq!(m["author"], "reader");
    assert_eq!(m["tags"].as_array().unwrap().len(), 1, "{m}");
    assert_eq!(m["tags"][0]["sessionId"], there.as_str());
    let body = m["body"].as_str().unwrap();
    for part in [
        "`a.txt:2`",
        side.to_str().unwrap(),
        "````\nTWO ``` here\n````",
        "Why shout?",
    ] {
        assert!(body.contains(part), "{part} in {body}");
    }
}

/// At rest, a goal's work session is still the one that works there. With none there, the thread is posted untagged.
#[tokio::test(flavor = "multi_thread")]
async fn a_local_review_comment_wakes_a_session_at_rest_or_waits_untagged() {
    let a = setup().await;
    let side = changed_worktree(&a);
    let pr = uncommitted(&side);
    let id = local_draft(&a, &pr, "a.txt", 2, "Anyone?").await;
    let r = post_draft(&a, &pr, &id).await;
    assert!(r["sessionId"].is_null(), "{r}");
    let m = posted(&a, &r).await;
    assert!(m["tags"].is_null() && m["body"].as_str().unwrap().contains("Anyone?"));

    support::goals::printing_cli(&a).await;
    let s = crate::terminals::start_work(&a.terminals, &side).await;
    assert!(a.terminals.rest(&s).await.unwrap());
    support::goals::session_until(&a.base, &s, |s| {
        s["state"] == "awaiting" && s["running"] != true
    })
    .await;
    let id = local_draft(&a, &pr, "a.txt", 2, "Wake up.").await;
    let r = post_draft(&a, &pr, &id).await;
    assert_eq!(r["sessionId"], s.as_str(), "{r}");
    support::goals::shows(&a, &s, "A message waits for you in Anvil's inbox").await;
}

/// A secret's code never reaches the thread, and a draft that isn't there posts nothing.
#[tokio::test]
async fn a_local_review_comment_leaves_out_secrets_and_needs_its_draft() {
    let a = setup().await;
    let side = changed_worktree(&a);
    let pr = uncommitted(&side);
    let id = local_draft(&a, &pr, ".env", 1, "Not this one.").await;
    let r = post_draft(&a, &pr, &id).await;
    let body = posted(&a, &r).await["body"].as_str().unwrap().to_owned();
    assert!(
        body.contains("`.env:1`") && body.contains("Not this one."),
        "{body}"
    );
    assert!(!body.contains("hunter2"), "{body}");

    let why = a
        .refused(
            "PrService/PostDraftToInbox",
            json!({ "pr": pr, "id": "nope" }),
        )
        .await;
    assert!(why.contains("already posted or deleted"), "{why}");
    let inbox = inbox_until(&a, |_| true).await;
    assert_eq!(inbox["threads"].as_array().unwrap().len(), 1);
}

/// Two presses in flight at once (a slow connection, two devices): one thread, and the other is refused.
#[tokio::test(flavor = "multi_thread")]
async fn two_posts_of_a_local_comment_start_one_thread() {
    let a = setup().await;
    let side = changed_worktree(&a);
    let pr = uncommitted(&side);
    let id = local_draft(&a, &pr, "a.txt", 2, "Once.").await;
    let body = json!({ "pr": pr, "id": id });
    let post = || support::call(&a.base, "PrService/PostDraftToInbox", body.clone());
    let (one, two) = tokio::join!(post(), post());
    let mut codes = [one.0, two.0];
    codes.sort();
    assert!(codes[0] == 200 && codes[1] != 200, "{one:?} {two:?}");
    let threads: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inbox_threads")
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
    assert_eq!(threads, 1);
}
