//! The inbox (goals/sessions-message-each-other-through-anvi, group 1): threads where the reader and agent sessions
//! write and tag running sessions, the agent-to-agent cap, questions, and the ledger behind it all.

mod support;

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
