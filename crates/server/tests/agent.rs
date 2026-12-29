//! G6: pi sessions against the fake pi (`tests/fake-pi/fake-pi.mjs`, replaying a recorded pi transcript) and a sample
//! `models.json` (`tests/fake-pi/models.json`).

mod support;

use std::path::PathBuf;
use std::time::Duration;

use anvil_core::ai::pi_events::ChatEvent;
use anvil_server::ai::agent::{Agent, Out, PiConfig, Place, QueueCall, Snapshot};
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/fake-pi.mjs"
);
const MODELS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/models.json"
);

struct Fake {
    agent: Agent,
    /// The agent's tree; dropping it stops the agent.
    _root: anvil_server::otp::Root,
    log: PathBuf,
    config: PiConfig,
    _dir: tempfile::TempDir,
}

fn config(dir: &std::path::Path, env: &[(&str, &str)]) -> PiConfig {
    let mut env: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.push((
        "FAKE_PI_LOG".into(),
        dir.join("argv.jsonl").display().to_string(),
    ));
    let agent_dir = dir.join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env,
        timeout: Duration::from_millis(1500),
    }
}

async fn fake(env: &[(&str, &str)]) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let config = config(dir.path(), env);
    let (agent, root) = Agent::start(config.clone()).await.unwrap();
    Fake {
        agent,
        _root: root,
        log: dir.path().join("argv.jsonl"),
        config,
        _dir: dir,
    }
}

/// Each start of the fake: its pid and arguments.
fn starts(log: &PathBuf) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// A chat's events up to and including the end of the run.
async fn until_settled(rx: &mut Receiver<Out>) -> Vec<Out> {
    let mut out = vec![];
    loop {
        let o = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("no end")
            .unwrap();
        let end = matches!(
            o,
            Out::Event(ChatEvent::Finished { .. } | ChatEvent::Error { .. })
        );
        out.push(o);
        if end {
            return out;
        }
    }
}

async fn next_matching(rx: &mut Receiver<Out>, f: impl Fn(&Out) -> bool) -> Out {
    loop {
        let o = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("never came")
            .unwrap();
        if f(&o) {
            return o;
        }
    }
}

fn users(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Event(ChatEvent::UserMessage(t)) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test]
async fn models_come_from_models_json_without_starting_pi() {
    let f = fake(&[]).await;
    let models = f.agent.models().await.unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["local/fast", "local/plain"]
    );
    assert_eq!(
        models[0].thinking,
        ["off", "minimal", "low", "medium", "high"]
    );
    assert_eq!(models[1].thinking, ["off"]);
    let err = f.agent.open_chat("", "gone/model", "").await.unwrap_err();
    assert!(
        err.contains("pi has no model \"gone/model\"") && err.contains("local/fast"),
        "{err}"
    );
    assert!(
        f.agent
            .open_chat("", "local/plain", "high")
            .await
            .unwrap_err()
            .contains("no thinking level")
    );
    assert!(starts(&f.log).is_empty(), "no pi was started");
    assert!(
        f.agent
            .open_chat("../x", "local/fast", "")
            .await
            .unwrap_err()
            .contains("not a chat id")
    );
}

#[tokio::test]
async fn a_reply_streams_to_the_chat_in_order_and_settles() {
    let f = fake(&[]).await;
    let chat = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let (history, running, _, mut rx) = f.agent.watch(&chat).await.unwrap();
    assert!(history.is_empty() && !running);
    f.agent
        .send(&chat, "What is a pull request?", false)
        .await
        .unwrap();
    let out = until_settled(&mut rx).await;
    assert_eq!(out[0], Out::Event(ChatEvent::Started));
    assert_eq!(
        out[1],
        Out::Event(ChatEvent::UserMessage("What is a pull request?".into()))
    );
    assert!(matches!(out[2], Out::Event(ChatEvent::ThinkingDelta(_))));
    let deltas: String = out
        .iter()
        .filter_map(|o| match o {
            Out::Event(ChatEvent::TextDelta(d)) => Some(d.as_str()),
            _ => None,
        })
        .collect();
    let Some(Out::TextHtml { text, html }) = out.iter().find(|o| matches!(o, Out::TextHtml { .. }))
    else {
        panic!()
    };
    assert_eq!(&deltas, text);
    assert!(html.starts_with("<p>"), "{html}");
    assert_eq!(
        out.last(),
        Some(&Out::Event(ChatEvent::Finished { stopped: false }))
    );
    // The chat's pi runs on the chosen model, isolated, on its own saved session.
    let argv = &starts(&f.log)[0]["argv"];
    for flag in [
        "--mode",
        "rpc",
        "--no-extensions",
        "--no-skills",
        "--no-context-files",
        "--no-tools",
        "--session-id",
        &chat,
        "local/fast",
        "low",
    ] {
        assert!(
            argv.as_array().unwrap().contains(&json!(flag)),
            "{flag} in {argv}"
        );
    }
}

#[tokio::test]
async fn a_message_while_pi_answers_steers_it_or_follows_up() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "20")]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    let (_, _, _, mut rx) = f.agent.watch(&chat).await.unwrap();
    f.agent.send(&chat, "first", false).await.unwrap();
    next_matching(&mut rx, |o| {
        matches!(o, Out::Event(ChatEvent::ThinkingDelta(_)))
    })
    .await;
    f.agent.send(&chat, "steer this way", false).await.unwrap();
    f.agent.send(&chat, "and then this", true).await.unwrap();
    let out = until_settled(&mut rx).await;
    assert!(out.contains(&Out::Event(ChatEvent::Queue {
        steering: vec!["steer this way".into()],
        follow_up: vec![]
    })));
    assert!(out.contains(&Out::Event(ChatEvent::Queue {
        steering: vec!["steer this way".into()],
        follow_up: vec!["and then this".into()]
    })));
    // Both are taken in by the same run, the steered one first; one end for the whole run.
    assert_eq!(users(&out), ["steer this way", "and then this"]);
    assert_eq!(
        out.iter()
            .filter(|o| matches!(o, Out::Event(ChatEvent::Finished { .. })))
            .count(),
        1
    );
}

#[tokio::test]
async fn stop_kills_the_child_and_the_next_message_continues_the_same_session() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "30")]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    let (_, _, _, mut rx) = f.agent.watch(&chat).await.unwrap();
    f.agent.send(&chat, "a long answer", false).await.unwrap();
    next_matching(&mut rx, |o| {
        matches!(o, Out::Event(ChatEvent::ThinkingDelta(_)))
    })
    .await;
    let pid = f.agent.pid(&chat).await.unwrap();
    f.agent.stop(&chat).await.unwrap();
    let end = next_matching(&mut rx, |o| {
        matches!(
            o,
            Out::Event(ChatEvent::Finished { .. } | ChatEvent::Error { .. })
        )
    })
    .await;
    assert_eq!(end, Out::Event(ChatEvent::Finished { stopped: true }));
    assert!(!alive(pid), "pi {pid} still runs after Stop");

    f.agent.send(&chat, "and now?", false).await.unwrap();
    let out = until_settled(&mut rx).await;
    assert_eq!(
        out.last(),
        Some(&Out::Event(ChatEvent::Finished { stopped: false }))
    );
    let chats: Vec<Value> = starts(&f.log)
        .into_iter()
        .filter(|s| s["argv"].to_string().contains(&chat))
        .collect();
    assert_eq!(
        chats.len(),
        2,
        "one start after the Stop, on the same session"
    );
    let (history, _, _, _) = f.agent.watch(&chat).await.unwrap();
    let said: Vec<&str> = history
        .iter()
        .filter(|t| t.turn.user)
        .map(|t| t.turn.text.as_str())
        .collect();
    assert_eq!(said, ["a long answer", "and now?"]);
}

#[tokio::test]
async fn a_crashed_pi_reports_its_stderr_and_the_next_message_starts_it_again() {
    let f = fake(&[]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    let (_, _, _, mut rx) = f.agent.watch(&chat).await.unwrap();
    f.agent.send(&chat, "please exit 1", false).await.unwrap();
    let Some(Out::Event(ChatEvent::Error { message })) = until_settled(&mut rx).await.pop() else {
        panic!()
    };
    assert!(
        message.contains("model endpoint refused the request"),
        "{message}"
    );
    f.agent.send(&chat, "hello again", false).await.unwrap();
    assert_eq!(
        until_settled(&mut rx).await.last(),
        Some(&Out::Event(ChatEvent::Finished { stopped: false }))
    );

    let f = fake(&[("FAKE_PI_START_FAIL", "Error: no such model provider")]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    assert!(
        f.agent
            .watch(&chat)
            .await
            .unwrap_err()
            .contains("Error: no such model provider")
    );
    let f = fake(&[("FAKE_PI_REJECT", "session is locked")]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    assert!(
        f.agent
            .send(&chat, "hi", false)
            .await
            .unwrap_err()
            .contains("session is locked")
    );
}

#[tokio::test]
async fn a_pi_that_never_answers_times_out() {
    let f = fake(&[("FAKE_PI_SILENT", "1")]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    let err = f.agent.watch(&chat).await.unwrap_err();
    assert!(err.contains("did not answer"), "{err}");
}

#[tokio::test]
async fn a_chat_reopened_by_id_after_a_restart_shows_its_history_and_closing_keeps_the_session() {
    let f = fake(&[]).await;
    let chat = f.agent.open_chat("", "local/fast", "").await.unwrap();
    let (_, _, _, mut rx) = f.agent.watch(&chat).await.unwrap();
    f.agent
        .send(&chat, "What is a pull request?", false)
        .await
        .unwrap();
    until_settled(&mut rx).await;
    let pid = f.agent.pid(&chat).await.unwrap();
    f.agent.close(&chat).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!alive(pid));
    assert!(
        f.config.sessions().join(format!("{chat}.jsonl")).exists(),
        "the saved session stays"
    );

    // Another Anvil (a restart): the id reopens the chat.
    let (again, _root) = Agent::start(f.config.clone()).await.unwrap();
    assert_eq!(
        again.open_chat(&chat, "local/fast", "").await.unwrap(),
        chat
    );
    let (history, running, _, _) = again.watch(&chat).await.unwrap();
    assert!(!running);
    assert_eq!(history.len(), 2);
    assert!(history[0].turn.user && history[0].turn.text == "What is a pull request?");
    assert!(
        !history[1].turn.user
            && history[1].html.starts_with("<p>")
            && !history[1].turn.thinking.is_empty()
    );
}

#[tokio::test]
async fn a_one_shot_returns_the_final_text_from_an_isolated_pi() {
    let f = fake(&[]).await;
    let text = f
        .agent
        .quick(
            "What is a pull request?",
            "Answer briefly.",
            "local/fast",
            "low",
            Duration::from_secs(30),
            briefing(),
        )
        .await
        .unwrap();
    assert!(text.to_lowercase().contains("pull request"), "{text}");
    let argv = starts(&f.log).last().unwrap()["argv"].clone();
    for flag in [
        "--no-session",
        "--no-tools",
        "--no-extensions",
        "--agent-dir",
        "--system-prompt",
        "Answer briefly.",
    ] {
        assert!(
            argv.as_array().unwrap().contains(&json!(flag)),
            "{flag} in {argv}"
        );
    }
}

#[tokio::test]
async fn the_api_lists_models_opens_a_chat_and_streams_it() {
    let dir = tempfile::tempdir().unwrap();
    let config = config(dir.path(), &[]);
    // SAFETY: set before the server starts; no other test in this binary reads these.
    unsafe {
        std::env::set_var("ANVIL_PI", FAKE);
        std::env::set_var("ANVIL_PI_DIR", &config.agent_dir);
    }
    let base = support::serve(&dir.path().join("anvil.db")).await;
    let (status, models) = support::call(&base, "AgentService/ListModels", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(models["models"][0]["id"], "local/fast");
    let (_, chat) = support::call(
        &base,
        "AgentService/OpenChat",
        json!({"model": "local/fast", "thinking": "low"}),
    )
    .await;
    let mut rx = support::stream(
        &base,
        "AgentService/WatchChat",
        json!({"chatId": chat["chatId"]}),
    )
    .await;
    let first = rx.recv().await.unwrap();
    assert!(first.get("event").is_none(), "{first}");
    let (status, _) = support::call(
        &base,
        "AgentService/Send",
        json!({"chatId": chat["chatId"], "text": "hi"}),
    )
    .await;
    assert_eq!(status, 200);
    let mut events = vec![];
    while let Some(m) = rx.recv().await {
        let done = m["event"].get("finished").is_some();
        events.push(m["event"].clone());
        if done {
            break;
        }
    }
    assert_eq!(events[0], json!({"started": {}}));
    assert_eq!(events[1], json!({"userMessage": "hi"}));
    assert!(events.iter().any(|e| {
        e["textDone"]["html"]
            .as_str()
            .is_some_and(|h| h.contains("<p>"))
    }));
}

#[tokio::test]
async fn a_page_that_starts_watching_mid_reply_gets_the_reply_so_far_then_the_rest() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "5")]).await;
    let chat = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let (_, _, _, mut first) = f.agent.watch(&chat).await.unwrap();
    f.agent
        .send(&chat, "What is a pull request?", false)
        .await
        .unwrap();
    // Part of the reply is out, in more than one piece.
    for _ in 0..2 {
        next_matching(&mut first, |o| {
            matches!(o, Out::Event(ChatEvent::TextDelta(_)))
        })
        .await;
    }
    let (history, running, mut late, mut rx) = f.agent.watch(&chat).await.unwrap();
    assert!(running);
    assert_eq!(
        history.len(),
        1,
        "the message is saved; the reply is not yet"
    );
    // The reply so far is one piece per kind, not every delta again.
    let count = |f: fn(&Out) -> bool| late.iter().filter(|o| f(o)).count();
    let texts = count(|o| matches!(o, Out::Event(ChatEvent::TextDelta(_))));
    let thinking = count(|o| matches!(o, Out::Event(ChatEvent::ThinkingDelta(_))));
    assert_eq!((thinking, texts), (1, 1), "{late:?}");
    late.extend(until_settled(&mut rx).await);
    // Every piece of the reply once, none missing or doubled; the saved message is not replayed.
    let deltas: String = late
        .iter()
        .filter_map(|o| match o {
            Out::Event(ChatEvent::TextDelta(d)) => Some(d.as_str()),
            _ => None,
        })
        .collect();
    let Some(Out::TextHtml { text, .. }) = late.iter().find(|o| matches!(o, Out::TextHtml { .. }))
    else {
        panic!("{late:?}")
    };
    assert_eq!(&deltas, text);
    assert!(
        !late
            .iter()
            .any(|o| matches!(o, Out::Event(ChatEvent::UserMessage(_))))
    );
    // Once settled, a new watcher gets the saved history and nothing to replay.
    let (history, running, replayed, _) = f.agent.watch(&chat).await.unwrap();
    assert!(!running && replayed.is_empty(), "{replayed:?}");
    assert_eq!(history.len(), 2);
}

// G8: the model queue. One call at a time by default; chats go ahead of background work; waiting is visible.

/// Waits up to 10 s for the model queue to match.
fn briefing() -> QueueCall {
    QueueCall {
        label: "Briefing".into(),
        place: Place::Briefing,
    }
}

async fn queue_until(
    q: &mut tokio::sync::watch::Receiver<Snapshot<QueueCall>>,
    f: impl FnMut(&Snapshot<QueueCall>) -> bool,
) -> Snapshot<QueueCall> {
    tokio::time::timeout(Duration::from_secs(10), q.wait_for(f))
        .await
        .expect("the queue never got there")
        .unwrap()
        .clone()
}

fn started_at(out: &[Out]) -> usize {
    out.iter()
        .position(|o| matches!(o, Out::Event(ChatEvent::Started)))
        .expect("started")
}

#[tokio::test]
async fn with_one_slot_a_second_chat_waits_until_the_first_settles() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "10")]).await;
    let a = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let b = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let (_, _, _, mut ra) = f.agent.watch(&a).await.unwrap();
    let (_, _, _, mut rb) = f.agent.watch(&b).await.unwrap();
    f.agent.send(&a, "first", false).await.unwrap();
    let (agent, chat) = (f.agent.clone(), b.clone());
    let second = tokio::spawn(async move { agent.send(&chat, "second", false).await });
    let waiting = next_matching(&mut rb, |o| {
        matches!(
            o,
            Out::Event(ChatEvent::Waiting { .. } | ChatEvent::Started)
        )
    })
    .await;
    assert_eq!(waiting, Out::Event(ChatEvent::Waiting { ahead: 0 }));
    until_settled(&mut ra).await;
    second.await.unwrap().unwrap();
    let rest = until_settled(&mut rb).await;
    assert!(started_at(&rest) < rest.len());
    let q = f.agent.model_queue().borrow().clone();
    assert!(q.running.is_empty() && q.waiting.is_empty(), "{q:?}");
}

#[tokio::test]
async fn a_chat_whose_message_waits_for_a_slot_still_answers_its_other_calls() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "30")]).await;
    let a = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let b = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let (_, _, _, mut ra) = f.agent.watch(&a).await.unwrap();
    f.agent.send(&a, "slowly", false).await.unwrap();
    let (agent, chat) = (f.agent.clone(), b.clone());
    let waiting = tokio::spawn(async move { agent.send(&chat, "second", false).await });
    queue_until(&mut f.agent.model_queue(), |s| s.waiting.len() == 1).await;
    // Each call in the queue says where its work shows: these chats, by their ids.
    let q = f.agent.model_queue().borrow().clone();
    assert_eq!(q.running[0].place, Place::Chat(a.clone()));
    assert_eq!(q.waiting[0].place, Place::Chat(b.clone()));
    // The wait is off the chat's loop: a page opening the chat, and Stop, are answered meanwhile.
    let answered = tokio::time::timeout(Duration::from_secs(1), async {
        f.agent.watch(&b).await.unwrap();
        f.agent.stop(&b).await.unwrap();
    })
    .await;
    assert!(answered.is_ok(), "the chat waited with its message");
    assert!(!waiting.is_finished());
    until_settled(&mut ra).await;
    waiting.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_message_whose_caller_gives_up_while_it_waits_is_never_sent() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "30")]).await;
    let a = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let b = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let (_, _, _, mut ra) = f.agent.watch(&a).await.unwrap();
    f.agent.send(&a, "slowly", false).await.unwrap();
    let (agent, chat) = (f.agent.clone(), b.clone());
    let gone = tokio::spawn(async move { agent.send(&chat, "never", false).await });
    let mut q = f.agent.model_queue();
    queue_until(&mut q, |s| s.waiting.len() == 1).await;
    gone.abort();
    queue_until(&mut q, |s| s.waiting.is_empty()).await;
    until_settled(&mut ra).await;
    queue_until(&mut q, |s| s.running.is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Only `a`'s pi ever started: `b`'s message went with its caller.
    let started = starts(&f.log);
    assert!(
        started.iter().all(|s| !s.to_string().contains(&b)),
        "{started:?}"
    );
}

#[tokio::test]
async fn closing_a_busy_chat_keeps_the_other_chats_answering() {
    let f = fake(&[("FAKE_PI_SILENT", "1")]).await;
    let busy = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let other = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    // pi never answers, so this Watch keeps `busy` in a request until the timeout.
    let (agent, chat) = (f.agent.clone(), busy.clone());
    let watching = tokio::spawn(async move { agent.watch(&chat).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (agent, chat) = (f.agent.clone(), busy.clone());
    let closing = tokio::spawn(async move { agent.close(&chat).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let asked = std::time::Instant::now();
    assert!(f.agent.is_open(&other).await.unwrap());
    assert!(
        asked.elapsed() < Duration::from_millis(300),
        "the registry waited for the close: {:?}",
        asked.elapsed()
    );
    assert!(!f.agent.is_open(&busy).await.unwrap());
    closing.await.unwrap().unwrap();
    assert!(watching.await.unwrap().is_err());
}

#[tokio::test]
async fn a_chat_waits_ahead_of_a_briefing_and_a_raised_limit_lets_both_run() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "30")]).await;
    let a = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let b = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    f.agent
        .set_call(
            &b,
            QueueCall {
                label: "Chat · b".into(),
                place: Place::Chat(b.clone()),
            },
        )
        .await;
    let (_, _, _, mut ra) = f.agent.watch(&a).await.unwrap();
    f.agent.send(&a, "slowly", false).await.unwrap();
    let agent = f.agent.clone();
    // The briefing's own limit is short: its time in the line must not count.
    let briefing = tokio::spawn(async move {
        agent
            .quick(
                "hi",
                "sys",
                "local/fast",
                "",
                Duration::from_secs(5),
                briefing(),
            )
            .await
    });
    let mut q = f.agent.model_queue();
    queue_until(&mut q, |s| s.waiting.len() == 1).await;
    let (agent, chat) = (f.agent.clone(), b.clone());
    let chat_b = tokio::spawn(async move { agent.send(&chat, "second", false).await });
    let s = queue_until(&mut q, |s| s.waiting.len() == 2).await;
    let waiting: Vec<_> = s
        .waiting
        .iter()
        .map(|c| (c.label.as_str(), &c.place))
        .collect();
    assert_eq!(
        waiting,
        [
            ("Chat · b", &Place::Chat(b.clone())),
            ("Briefing", &Place::Briefing)
        ]
    );
    f.agent.set_model_calls(3);
    let s = queue_until(&mut q, |s| s.waiting.is_empty()).await;
    assert_eq!(s.running.len(), 3, "{s:?}");
    chat_b.await.unwrap().unwrap();
    assert!(briefing.await.unwrap().is_ok());
    until_settled(&mut ra).await;
}

#[tokio::test]
async fn a_waiter_that_gives_up_leaves_the_line() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "10")]).await;
    let a = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let (_, _, _, mut ra) = f.agent.watch(&a).await.unwrap();
    f.agent.send(&a, "first", false).await.unwrap();
    let agent = f.agent.clone();
    let gone = tokio::spawn(async move {
        agent
            .quick(
                "hi",
                "sys",
                "local/fast",
                "",
                Duration::from_secs(5),
                briefing(),
            )
            .await
    });
    let mut q = f.agent.model_queue();
    queue_until(&mut q, |s| s.waiting.len() == 1).await;
    gone.abort();
    queue_until(&mut q, |s| s.waiting.is_empty()).await;
    until_settled(&mut ra).await;
    queue_until(&mut q, |s| s.running.is_empty()).await;
}

#[tokio::test]
async fn each_model_has_its_own_slot() {
    let f = fake(&[("FAKE_PI_DELAY_MS", "30")]).await;
    let a = f.agent.open_chat("", "local/fast", "low").await.unwrap();
    let b = f.agent.open_chat("", "local/plain", "").await.unwrap();
    let (_, _, _, mut ra) = f.agent.watch(&a).await.unwrap();
    let (_, _, _, mut rb) = f.agent.watch(&b).await.unwrap();
    f.agent.send(&a, "slowly", false).await.unwrap();
    // One slot, but another model: the second chat starts without waiting for the first.
    f.agent.send(&b, "at once", false).await.unwrap();
    let mut q = f.agent.model_queue();
    let s = queue_until(&mut q, |s| s.running.len() == 2).await;
    assert!(s.waiting.is_empty(), "{s:?}");
    let rest = until_settled(&mut rb).await;
    assert!(
        !rest
            .iter()
            .any(|o| matches!(o, Out::Event(ChatEvent::Waiting { .. }))),
        "{rest:?}"
    );
    until_settled(&mut ra).await;
}

/// The AI review's pi isn't sandboxed, but loads Anvil's extension with the disk-wide searches it must refuse.
#[tokio::test]
async fn a_review_pi_loads_the_guard_against_disk_wide_searches() {
    let dir = tempfile::tempdir().unwrap();
    let config = config(dir.path(), &[]);
    let checkout = tempfile::tempdir().unwrap();
    let review = anvil_server::ai::agent::Profile::Review {
        cwd: checkout.path().to_path_buf(),
    };
    let pi = anvil_server::ai::agent::Pi::spawn(&config, &review, &[])
        .await
        .unwrap();
    let log = dir.path().join("argv.jsonl");
    let mut start = None;
    for _ in 0..100 {
        start = starts(&log).pop();
        if start.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(pi);
    let start = start.expect("pi started");
    let argv: Vec<String> = serde_json::from_value(start["argv"].clone()).unwrap();
    let at = argv.iter().position(|a| a == "-e").expect("-e in argv");
    let guard = std::fs::read_to_string(&argv[at + 1]).unwrap();
    assert!(guard.contains("ANVIL_DENY_BASH"), "{}", argv[at + 1]);
    let deny: Value = serde_json::from_str(start["deny"].as_str().unwrap()).unwrap();
    assert!(
        deny.as_array().unwrap().contains(&json!("find /")),
        "{deny}"
    );
}
