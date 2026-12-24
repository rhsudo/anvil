use std::time::Duration;

use anvil_server::otp::{ChildSpec, Ctx, Flags, Flow, GenServer, Handle, Root};
use anvil_server::{
    actors::{GetSettings, UpdateSettings},
    app, open_db,
    proto::anvil::v1::{
        Agent, AgentKind, Agents, CodeIntelligence, ModelCalls, ReviewLimit, Settings, StallLimit,
    },
    start_actors,
};
use futures::StreamExt;
use serde_json::{Value, json};

async fn serve() -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let actors = start_actors(
        open_db(&dir.path().join("a.db")).await.unwrap(),
        Duration::from_millis(20),
    )
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app(&actors)).await.unwrap() });
    (base, dir)
}

async fn call(base: &str, method: &str, body: Value) -> Value {
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.{method}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{method}: {}", res.status());
    res.json().await.unwrap()
}

#[tokio::test]
async fn settings_survive_reopening_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let wanted = Settings {
        forgejo_base_url: "https://forge.example".into(),
        // One language off, so the saved switches are not just the defaults.
        code_intelligence: CodeIntelligence {
            enabled: true,
            show_scope: false,
            disabled_languages: vec!["rust".into()],
            ..Default::default()
        }
        .into(),
        model_calls: ModelCalls {
            at_once: 3,
            ..Default::default()
        }
        .into(),
        review_limit: ReviewLimit {
            minutes: 90,
            ..Default::default()
        }
        .into(),
        stall_limit: StallLimit {
            minutes: 12,
            ..Default::default()
        }
        .into(),
        // Review sessions run Claude Code with a model of the reader's choosing (pi by default, below).
        review_session: Agent {
            kind: AgentKind::AGENT_KIND_CLAUDE.into(),
            model: "opus".into(),
            ..Default::default()
        }
        .into(),
        // Assistant mode unless SetMode says otherwise.
        mode: anvil_server::proto::anvil::v1::Mode::MODE_ASSISTANT.into(),
        ..Default::default()
    };

    let first = start_actors(open_db(&path).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();
    let saved = first
        .settings
        .send(UpdateSettings(Box::new(wanted.clone())))
        .await
        .unwrap()
        .unwrap();
    // The non-default settings the update sent were stored; GetSettings fills in the unset ones with their defaults.
    assert_eq!(saved.forgejo_base_url, "https://forge.example");
    assert_eq!(
        saved
            .code_intelligence
            .as_option()
            .map(|c| c.disabled_languages.clone()),
        Some(vec!["rust".into()])
    );
    assert_eq!(saved.model_calls.as_option().map(|m| m.at_once), Some(3));
    assert_eq!(saved.review_limit.as_option().map(|r| r.minutes), Some(90));
    assert_eq!(saved.stall_limit.as_option().map(|s| s.minutes), Some(12));
    assert_eq!(
        saved.review_session.as_option().map(|r| r.model.clone()),
        Some("opus".into())
    );
    assert_eq!(
        saved.mode.as_known(),
        Some(anvil_server::proto::anvil::v1::Mode::MODE_ASSISTANT)
    );

    let refused = first
        .settings
        .send(UpdateSettings(Box::new(Settings {
            stall_limit: StallLimit {
                minutes: 1441,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })))
        .await
        .unwrap();
    assert!(
        refused.is_err(),
        "a stall limit over 1440 minutes is refused"
    );
    let second = start_actors(open_db(&path).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(
        second.settings.send(GetSettings).await.unwrap().unwrap(),
        saved
    );
}

#[tokio::test]
async fn settings_keep_the_agents_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let agent = |kind: AgentKind, model: &str| Agent {
        kind: kind.into(),
        model: model.into(),
        ..Default::default()
    };
    let list = vec![
        agent(AgentKind::AGENT_KIND_CLAUDE, "opus"),
        agent(AgentKind::AGENT_KIND_PI, "rhcr/deepseek"),
        agent(AgentKind::AGENT_KIND_CLAUDE, ""),
        agent(AgentKind::AGENT_KIND_PI, "rhcr/qwen"),
    ];
    let with = |agents: Vec<Agent>| Settings {
        agents: Agents {
            agents,
            ..Default::default()
        }
        .into(),
        ..Default::default()
    };
    let first = start_actors(open_db(&path).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();
    let update = |s: Settings| first.settings.send(UpdateSettings(Box::new(s)));
    update(with(list.clone())).await.unwrap().unwrap();
    // A form that leaves the agents out keeps them.
    update(Settings::default()).await.unwrap().unwrap();
    let refused = update(with(vec![agent(AgentKind::AGENT_KIND_UNSPECIFIED, "x")]))
        .await
        .unwrap();
    assert!(refused.is_err(), "an agent with no CLI is refused");

    let second = start_actors(open_db(&path).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();
    let got = second.settings.send(GetSettings).await.unwrap().unwrap();
    assert_eq!(got.agents.as_option().map(|a| a.agents.clone()), Some(list));
}

#[tokio::test]
async fn settings_keep_the_point_of_contact_and_decide_only_with_one() {
    let dir = tempfile::tempdir().unwrap();
    let actors = start_actors(
        open_db(&dir.path().join("a.db")).await.unwrap(),
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    let save = |contact: AgentKind, decides: bool| {
        actors.settings.send(UpdateSettings(Box::new(Settings {
            agents: Agents {
                contact: contact.into(),
                contact_decides: decides,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })))
    };
    let got = |s: Settings| {
        let a = s.agents.as_option().cloned().unwrap_or_default();
        (a.contact.as_known(), a.contact_decides)
    };
    let pi = save(AgentKind::AGENT_KIND_PI, true).await.unwrap().unwrap();
    assert_eq!(got(pi), (Some(AgentKind::AGENT_KIND_PI), true));
    // No contact: nothing answers everything either.
    let none = save(AgentKind::AGENT_KIND_UNSPECIFIED, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got(none), (Some(AgentKind::AGENT_KIND_UNSPECIFIED), false));
}

#[tokio::test]
async fn health_and_settings_over_http() {
    let (base, _dir) = serve().await;
    assert_eq!(
        reqwest::get(format!("{base}/api/health"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(
        call(&base, "HealthService/Check", json!({})).await["status"],
        "ok"
    );

    // Code intelligence was not sent, so it stays as it was: on.
    let set = json!({"settings": {"forgejoBaseUrl": "https://forge.example"}});
    let got = json!({"settings": {
        "forgejoBaseUrl": "https://forge.example",
        "codeIntelligence": {"enabled": true, "showScope": true},
        "jobLogs": {"maxAgeDays": 30, "maxTotalMb": 500},
        "ai": {},
        "briefings": {},
        "modelCalls": {"atOnce": 1},
        "reviewLimit": {"minutes": 120},
        "stallLimit": {"minutes": 5},
        "reviewSession": {"kind": "AGENT_KIND_PI"},
        "terminals": {},
        "agents": {},
        "mode": "MODE_ASSISTANT",
        "pair": {"maxSearches": 3, "maxFetches": 3}
    }});
    assert_eq!(
        call(&base, "SettingsService/UpdateSettings", set).await,
        got
    );
    assert_eq!(
        call(&base, "SettingsService/GetSettings", json!({})).await,
        got
    );
}

#[tokio::test]
async fn watch_streams_ordered_ticks() {
    let (base, _dir) = serve().await;
    // Connect streaming: each message is a 5-byte envelope (flags, big-endian length) then JSON.
    let mut request = vec![0, 0, 0, 0, 2];
    request.extend_from_slice(b"{}");
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.HealthService/Watch"))
        .header("content-type", "application/connect+json")
        .body(request)
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success());

    let mut buf = Vec::new();
    let mut ticks = Vec::new();
    let mut body = res.bytes_stream();
    while ticks.len() < 3 {
        buf.extend_from_slice(&body.next().await.unwrap().unwrap());
        while buf.len() >= 5 {
            let len = u32::from_be_bytes(buf[1..5].try_into().unwrap()) as usize;
            if buf.len() < 5 + len {
                break;
            }
            let msg: Value = serde_json::from_slice(&buf[5..5 + len]).unwrap();
            ticks.push(msg["tick"].as_str().unwrap().parse::<u64>().unwrap());
            buf.drain(..5 + len);
        }
    }
    assert!(
        ticks.windows(2).all(|w| w[1] == w[0] + 1),
        "ticks out of order: {ticks:?}"
    );
}

/// DNS rebinding: a page on evil.example resolving to 127.0.0.1 sends `Host: evil.example`. Only loopback names pass.
#[tokio::test]
async fn requests_for_other_host_names_are_refused() {
    let (base, _dir) = serve().await;
    let client = reqwest::Client::new();
    for (host, allowed) in [
        ("evil.example", false),
        ("evil.example:7878", false),
        ("localhost.evil.example", false),
        ("localhost:7878", true),
        ("127.0.0.1:7878", true),
        ("[::1]:7878", true),
    ] {
        let res = client
            .post(format!("{base}/api/anvil.v1.SettingsService/GetSettings"))
            .header("host", host)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            res.status().is_success(),
            allowed,
            "{host}: {}",
            res.status()
        );
    }
}

/// A server that crashes as soon as it starts. It takes no calls.
struct Crash;

anvil_server::requests!(Crash, CrashCall {});
anvil_server::casts!(Crash, CrashCast {});

impl GenServer for Crash {
    type Args = ();
    type Call = CrashCall;
    type Cast = CrashCast;
    type Info = ();

    async fn init(_: (), me: &Ctx<Self>) -> Result<Self, String> {
        me.info(());
        Ok(Crash)
    }

    async fn handle_info(&mut self, _: (), _: &Ctx<Self>) -> Flow {
        panic!("crashed on purpose")
    }
}

/// The root's one deviation from OTP: when it gives up, the process keeps serving, health says failed and why,
/// and calls to the stopped servers are Unavailable.
#[tokio::test]
async fn a_root_that_gives_up_turns_health_failed_and_calls_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let mut actors = start_actors(
        open_db(&dir.path().join("a.db")).await.unwrap(),
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    // Anvil's tree stops (its servers are gone); a tree that crashes past its intensity stands in as the root.
    std::sync::Arc::get_mut(&mut actors.root)
        .unwrap()
        .shutdown()
        .await;
    let flags = Flags {
        intensity: 0,
        ..Flags::default()
    };
    let crash = Handle::<Crash>::new();
    actors.root = std::sync::Arc::new(
        Root::start(flags, vec![ChildSpec::worker("crash", &crash, ())])
            .await
            .unwrap(),
    );
    actors
        .root
        .failed()
        .wait_for(Option::is_some)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app(&actors)).await.unwrap() });

    let check = call(&base, "HealthService/Check", json!({})).await;
    assert_eq!(check["status"], "failed");
    // The banner polls Check, so it must say why too.
    assert!(
        check["failed"]
            .as_str()
            .unwrap_or_default()
            .contains("crash"),
        "{check}"
    );

    let mut request = vec![0, 0, 0, 0, 2];
    request.extend_from_slice(b"{}");
    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.HealthService/Watch"))
        .header("content-type", "application/connect+json")
        .body(request)
        .send()
        .await
        .unwrap();
    let mut buf = Vec::new();
    let mut body = res.bytes_stream();
    while buf.len() < 5
        || buf.len() < 5 + u32::from_be_bytes(buf[1..5].try_into().unwrap()) as usize
    {
        buf.extend_from_slice(&body.next().await.unwrap().unwrap());
    }
    let len = u32::from_be_bytes(buf[1..5].try_into().unwrap()) as usize;
    let first: Value = serde_json::from_slice(&buf[5..5 + len]).unwrap();
    let failed = first["failed"].as_str().unwrap_or_default();
    assert!(failed.contains("crash"), "{first}");

    let res = reqwest::Client::new()
        .post(format!("{base}/api/anvil.v1.SettingsService/GetSettings"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
}
