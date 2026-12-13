//! The inbox (goals/sessions-message-each-other-through-anvi, group 1): threads where the reader and agent sessions
//! write and tag running sessions, the agent-to-agent cap, questions, and the ledger behind it all; group 2: delivery
//! to the tagged sessions.

use crate::support;

use std::time::Duration;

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
            terminals.child_spec(),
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
                    "questions"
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

    // A purpose session's Stop hook is `hook stop`: with no open steps to send it back to, the message goes.
    let issue = support::goals::issue(&a, true).await;
    let (_, setup_session) = support::goals::start_setup(&a, &issue).await;
    tag(setup_session.clone(), "The facts need a badge.").await;
    let input = json!({ "hook_event_name": "Stop", "stop_hook_active": false });
    let out = support::stop_hook(&a.socket(), Some(&a.token()), &setup_session, &input).await;
    assert_eq!(out["decision"], "block", "{out}");
    assert!(
        out["reason"]
            .as_str()
            .unwrap()
            .contains("The facts need a badge."),
        "{out}"
    );
    assert_eq!(
        support::stop_hook(&a.socket(), Some(&a.token()), &setup_session, &input).await,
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

/// Rerun on a card whose known flakes are commit statuses (no Actions job) is refused on a default branch, not
/// reported as done.
#[tokio::test]
async fn rerun_without_a_job_is_refused_on_main() {
    let t = ci_setup().await;
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, created_ms, updated_ms, type, state) \
         VALUES ('flaky1', ?, '', 'claude', 'Flaky lint', '', 'saved', 0, 0, 'bug', 'open')",
    )
    .bind(t.repo.to_str().unwrap())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    t.forge.lock().unwrap().statuses.insert(
        "mainsha".into(),
        vec![support::status("mainsha", "lint", "failure")],
    );
    t.check().await;
    let cards = t
        .cards_until(|c| c.iter().any(|c| c["target"] == "main"))
        .await;
    let main = cards.iter().find(|c| c["target"] == "main").unwrap();
    assert_eq!(main["rerun"], true, "{main}");
    let refused =
        t.a.refused("InboxService/RerunCi", json!({ "id": "o/r:main" }))
            .await;
    assert!(refused.contains("Nothing to rerun"), "{refused}");
}
