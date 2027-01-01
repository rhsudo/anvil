use std::time::Duration;

use anvil_core::search::{Engine, RawResult};
use anvil_server::actors::{AppError, GetSettings, UpdateSettings};
use anvil_server::ai::agent::PiConfig;
use anvil_server::proto::anvil::v1::{Ai, PairSettings, Settings};
use anvil_server::search::engines::{EngineSet, Outcome};
use anvil_server::search::fetch::{FetchError, FetchedHtml, Fetcher};
use anvil_server::{open_db, start_actors};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::support::{Anvil, anvil_pair, clock, stream};

#[tokio::test]
async fn pair_settings_defaults_save_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let first = start_actors(open_db(&path).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();

    let initial = first.settings.send(GetSettings).await.unwrap().unwrap();
    let p = initial.pair.as_option().cloned().unwrap_or_default();
    assert_eq!(p.model, "");
    assert_eq!(p.thinking, "");
    assert_eq!(p.max_searches, 3);
    assert_eq!(p.max_fetches, 3);

    // Set Settings › AI first, so changing Pair can be proven to leave it alone.
    first
        .settings
        .send(UpdateSettings(Box::new(Settings {
            ai: Ai {
                model: "ai-model".into(),
                thinking: "high".into(),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })))
        .await
        .unwrap()
        .unwrap();

    let saved = first
        .settings
        .send(UpdateSettings(Box::new(Settings {
            pair: PairSettings {
                model: "  pair-model  ".into(),
                thinking: "  low  ".into(),
                max_searches: 5,
                max_fetches: 0,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })))
        .await
        .unwrap()
        .unwrap();
    let got = saved.pair.as_option().cloned().unwrap();
    assert_eq!(got.model, "pair-model", "model is trimmed");
    assert_eq!(got.thinking, "low", "thinking is trimmed");
    assert_eq!(got.max_searches, 5);
    assert_eq!(got.max_fetches, 0, "0 means no fetch calls and is valid");
    let ai = saved.ai.as_option().cloned().unwrap();
    assert_eq!(ai.model, "ai-model", "Pair settings do not change ai");
    assert_eq!(ai.thinking, "high");

    // An update with no pair leaves it unchanged.
    let kept = first
        .settings
        .send(UpdateSettings(Box::new(Settings {
            forgejo_base_url: "https://forge.example".into(),
            ..Default::default()
        })))
        .await
        .unwrap()
        .unwrap();
    let got = kept.pair.as_option().cloned().unwrap();
    assert_eq!(got.model, "pair-model");
    assert_eq!(got.max_searches, 5);
    assert_eq!(got.max_fetches, 0);

    // Invalid bounds are refused.
    let too_many_searches = first
        .settings
        .send(UpdateSettings(Box::new(Settings {
            pair: PairSettings {
                max_searches: 21,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })))
        .await
        .unwrap()
        .unwrap_err();
    assert!(
        matches!(too_many_searches, AppError::Invalid(_)),
        "{too_many_searches:?}"
    );
    let too_many_fetches = first
        .settings
        .send(UpdateSettings(Box::new(Settings {
            pair: PairSettings {
                max_fetches: 21,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })))
        .await
        .unwrap()
        .unwrap_err();
    assert!(
        matches!(too_many_fetches, AppError::Invalid(_)),
        "{too_many_fetches:?}"
    );
    // The refused updates left the saved pair settings alone.
    let got = first.settings.send(GetSettings).await.unwrap().unwrap();
    let got = got.pair.as_option().cloned().unwrap();
    assert_eq!(got.max_searches, 5);
    assert_eq!(got.max_fetches, 0);

    // A restart on the same database reloads the same Pair settings and AI settings.
    drop(first);
    let second = start_actors(open_db(&path).await.unwrap(), Duration::from_secs(60))
        .await
        .unwrap();
    let after = second.settings.send(GetSettings).await.unwrap().unwrap();
    let got = after.pair.as_option().cloned().unwrap();
    assert_eq!(got.model, "pair-model");
    assert_eq!(got.thinking, "low");
    assert_eq!(got.max_searches, 5);
    assert_eq!(got.max_fetches, 0);
    let ai = after.ai.as_option().cloned().unwrap();
    assert_eq!(ai.model, "ai-model");
    assert_eq!(ai.thinking, "high");
}

fn git_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    dir
}

#[tokio::test]
async fn pair_watch_starts_empty_and_unknown_repository_errors_cleanly() {
    let db = tempfile::tempdir().unwrap();
    let repo = git_repo();
    let path = repo.path().canonicalize().unwrap().display().to_string();
    let a = crate::support::anvil(&db.path().join("a.db"), crate::support::clock(0).0).await;

    let mut rx =
        crate::support::stream(&a.base, "PairService/WatchPair", json!({"path": path})).await;
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the watch stream answered")
        .expect("a snapshot");
    assert!(
        first.get("turns").is_none() || first["turns"] == json!([]),
        "{first}"
    );
    assert!(!first["running"].as_bool().unwrap_or(false), "{first}");
    assert!(
        first.get("error").is_none() || first["error"] == json!(""),
        "{first}"
    );

    // A folder outside Git is not a repository: refused with a clear message.
    let missing = db.path().join("not-a-repo");
    std::fs::create_dir_all(&missing).unwrap();
    let (status, v) = crate::support::call(
        &a.base,
        "PairService/StopPair",
        json!({"path": missing.display().to_string()}),
    )
    .await;
    assert_ne!(status, 200, "{v}");
    let message = v["message"].as_str().unwrap_or_default();
    assert!(message.contains("not inside a Git repository"), "{message}");
}

const NOW: i64 = 1_795_000_000_000;
const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/fake-pi.mjs"
);
const MODELS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/models.json"
);

struct FakeEngine {
    calls: Arc<Mutex<Vec<(Engine, String)>>>,
}

impl EngineSet for FakeEngine {
    fn search(
        &self,
        engine: Engine,
        query: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        self.calls.lock().unwrap().push((engine, query.clone()));
        let outcome = Outcome::Answered(vec![RawResult {
            title: format!("Result for {query}"),
            url: "https://example.com/page".into(),
            snippet: "Search snippet".into(),
        }]);
        Box::pin(async move { outcome })
    }
}

struct FakeFetcher {
    pages: Arc<Mutex<HashMap<String, String>>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Fetcher for FakeFetcher {
    fn fetch_html(
        &self,
        url: String,
    ) -> Pin<Box<dyn Future<Output = Result<FetchedHtml, FetchError>> + Send>> {
        self.calls.lock().unwrap().push(url.clone());
        let refused = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(anvil_core::search::is_refused_host))
            .unwrap_or(true);
        if refused {
            return Box::pin(async { Err(FetchError::RefusedHost) });
        }
        let page = self.pages.lock().unwrap().get(&url).cloned();
        Box::pin(async move {
            match page {
                Some(html) => Ok(FetchedHtml {
                    url,
                    html,
                    kind: anvil_core::search::ContentKind::Html,
                }),
                None => Err(FetchError::HttpStatus(404)),
            }
        })
    }
}

struct PairEnv {
    a: Anvil,
    repo: String,
    dir: tempfile::TempDir,
    prompts: PathBuf,
    argv: PathBuf,
    pair_log: PathBuf,
    engine_calls: Arc<Mutex<Vec<(Engine, String)>>>,
    fetch_calls: Arc<Mutex<Vec<String>>>,
}

fn read_jsonl(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn pair_setup(
    files: &[(&str, &str)],
    pages: &[(&str, String)],
    replies: &[String],
    calls: &[Vec<Value>],
    max_searches: u32,
    max_fetches: u32,
    extra_env: &[(&str, &str)],
) -> PairEnv {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo_dir)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    for (rel, text) in files {
        let path = repo_dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let repo = repo_dir.canonicalize().unwrap().display().to_string();

    let replies_file = dir.path().join("replies.txt");
    std::fs::write(&replies_file, replies.join("\n=====\n")).unwrap();
    let calls_file = dir.path().join("calls.txt");
    if !calls.is_empty() {
        let body = calls
            .iter()
            .map(|c| serde_json::to_string(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n=====\n");
        std::fs::write(&calls_file, body).unwrap();
    }
    let agent_dir = dir.path().join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    let path = |p: &Path| p.display().to_string();
    let mut vars = vec![
        ("FAKE_PI_REPLIES".to_string(), path(&replies_file)),
        (
            "FAKE_PI_REPLIES_N".to_string(),
            path(&dir.path().join("replies.n")),
        ),
        (
            "FAKE_PI_PROMPTS".to_string(),
            path(&dir.path().join("prompts.jsonl")),
        ),
        (
            "FAKE_PI_LOG".to_string(),
            path(&dir.path().join("argv.jsonl")),
        ),
        (
            "FAKE_PI_PAIR_LOG".to_string(),
            path(&dir.path().join("pair.jsonl")),
        ),
    ];
    if !calls.is_empty() {
        vars.push(("FAKE_PI_PAIR_CALLS".to_string(), path(&calls_file)));
    }
    vars.extend(
        extra_env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string())),
    );
    let config = PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vars,
        timeout: Duration::from_secs(5),
    };
    let (now, _) = clock(NOW);
    let engine_calls = Arc::new(Mutex::new(Vec::new()));
    let engines = Arc::new(FakeEngine {
        calls: engine_calls.clone(),
    });
    let fetch_calls = Arc::new(Mutex::new(Vec::new()));
    let pages = pages
        .iter()
        .map(|(url, html)| (url.to_string(), html.clone()))
        .collect();
    let fetcher = Arc::new(FakeFetcher {
        pages: Arc::new(Mutex::new(pages)),
        calls: fetch_calls.clone(),
    });
    let a = anvil_pair(
        &dir.path().join("pair.db"),
        now,
        engines,
        fetcher,
        Some(config),
    )
    .await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({"settings": {"pair": {
            "model": "local/fast",
            "thinking": "low",
            "maxSearches": max_searches,
            "maxFetches": max_fetches,
        }}}),
    )
    .await;
    let (prompts, argv, pair_log) = (
        dir.path().join("prompts.jsonl"),
        dir.path().join("argv.jsonl"),
        dir.path().join("pair.jsonl"),
    );
    PairEnv {
        a,
        repo,
        dir,
        prompts,
        argv,
        pair_log,
        engine_calls,
        fetch_calls,
    }
}

async fn anvil_again(dir: &Path) -> Anvil {
    let agent_dir = dir.join("pi");
    let path = |p: &Path| p.display().to_string();
    let mut vars = vec![
        (
            "FAKE_PI_REPLIES".to_string(),
            path(&dir.join("replies.txt")),
        ),
        (
            "FAKE_PI_REPLIES_N".to_string(),
            path(&dir.join("replies.n")),
        ),
        (
            "FAKE_PI_PROMPTS".to_string(),
            path(&dir.join("prompts.jsonl")),
        ),
        ("FAKE_PI_LOG".to_string(), path(&dir.join("argv.jsonl"))),
        (
            "FAKE_PI_PAIR_LOG".to_string(),
            path(&dir.join("pair.jsonl")),
        ),
    ];
    if dir.join("calls.txt").exists() {
        vars.push((
            "FAKE_PI_PAIR_CALLS".to_string(),
            path(&dir.join("calls.txt")),
        ));
    }
    let config = PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vars,
        timeout: Duration::from_secs(5),
    };
    let (now, _) = clock(NOW);
    let engines = Arc::new(FakeEngine {
        calls: Arc::new(Mutex::new(Vec::new())),
    });
    let fetcher = Arc::new(FakeFetcher {
        pages: Arc::new(Mutex::new(HashMap::new())),
        calls: Arc::new(Mutex::new(Vec::new())),
    });
    anvil_pair(&dir.join("pair.db"), now, engines, fetcher, Some(config)).await
}

impl PairEnv {
    async fn restart(self) -> Self {
        let Self {
            a,
            repo,
            dir,
            prompts,
            argv,
            pair_log,
            engine_calls,
            fetch_calls,
        } = self;
        drop(a);
        let a = anvil_again(dir.path()).await;
        Self {
            a,
            repo,
            dir,
            prompts,
            argv,
            pair_log,
            engine_calls,
            fetch_calls,
        }
    }
}

async fn snapshot_once(a: &Anvil, repo: &str) -> Value {
    let mut rx = stream(&a.base, "PairService/WatchPair", json!({"path": repo})).await;
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("watch answered")
        .expect("a snapshot")
}

async fn ask_pair(a: &Anvil, repo: &str, text: &str) -> Value {
    a.call(
        "PairService/Ask",
        json!({"path": repo, "text": text, "attachments": []}),
    )
    .await
}

async fn wait_settled(a: &Anvil, repo: &str) -> Value {
    let mut rx = stream(&a.base, "PairService/WatchPair", json!({"path": repo})).await;
    let wait = async {
        loop {
            let msg = rx.recv().await.expect("the watch stream ended");
            if msg.get("running").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            if msg.get("turns").is_some() {
                return msg;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .expect("Pair settled")
}

fn turns(msg: &Value) -> Vec<Value> {
    msg.get("turns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn pair_exposes_only_two_tools_enforces_budget_and_uses_its_own_token() {
    let env = pair_setup(
        &[],
        &[(
            "https://example.com/page",
            "<html><head><title>Page</title></head><body><main><p>Page body text from the fetched page.</p></main></body></html>".to_string(),
        )],
        &["Pair's answer.".to_string()],
        &[vec![
            json!({"tool": "web_search", "args": {"query": "first"}}),
            json!({"tool": "web_search", "args": {"query": "extra"}}),
            json!({"tool": "web_fetch", "args": {"url": "https://example.com/page"}}),
            json!({"tool": "web_fetch", "args": {"url": "https://example.com/other"}}),
            json!({"tool": "read_file", "args": {"path": "src/main.rs"}}),
        ]],
        1,
        1,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "How do I search?").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    assert_eq!(ts.len(), 2, "{snap}");
    assert_eq!(ts[1]["role"], "PAIR_ROLE_PAIR");
    assert_eq!(ts[1]["state"], "PAIR_TURN_STATE_DONE");
    assert_eq!(ts[1]["text"], "Pair's answer.");

    let log = read_jsonl(&env.pair_log);
    assert_eq!(log.len(), 5, "{log:?}");
    assert!(
        log[0]["result"]
            .as_str()
            .unwrap_or_default()
            .contains("Result for first"),
        "{}",
        log[0]
    );
    let refused_search = log[1]["result"].as_str().unwrap_or_default();
    assert!(refused_search.starts_with("Refused:"), "{refused_search}");
    assert!(
        refused_search.contains("1 of 1 searches used"),
        "{refused_search}"
    );
    assert!(
        log[2]["result"]
            .as_str()
            .unwrap_or_default()
            .contains("Page body text"),
        "{}",
        log[2]
    );
    let refused_fetch = log[3]["result"].as_str().unwrap_or_default();
    assert!(refused_fetch.starts_with("Refused:"), "{refused_fetch}");
    assert!(
        refused_fetch.contains("1 of 1 fetches used"),
        "{refused_fetch}"
    );
    let unknown = log[4]["result"].as_str().unwrap_or_default();
    assert!(
        unknown.contains("only has web_search and web_fetch"),
        "{unknown}"
    );

    // Budget refusals stopped further calls reaching the engine and fetcher.
    let engine_calls = env.engine_calls.lock().unwrap().clone();
    assert_eq!(engine_calls.len(), 3, "{engine_calls:?}");
    assert!(
        engine_calls.iter().all(|(_, q)| q == "first"),
        "{engine_calls:?}"
    );
    assert_eq!(
        env.fetch_calls.lock().unwrap().clone(),
        vec!["https://example.com/page".to_string()]
    );

    // Pair's child runs with its own token (never the MCP token) and only Pair's extension flags.
    let argv = read_jsonl(&env.argv);
    let pair_child = argv
        .iter()
        .find(|r| r["pair"].as_bool() == Some(true))
        .expect("a Pair pi child started");
    assert_eq!(pair_child["mcp"].as_bool(), Some(false), "{pair_child}");
    assert!(
        pair_child["session"]
            .as_str()
            .unwrap_or_default()
            .starts_with("pair-"),
        "{pair_child}"
    );
    let args: Vec<String> = pair_child["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect();
    for flag in [
        "--no-builtin-tools",
        "--no-extensions",
        "--no-skills",
        "--no-context-files",
        "--no-prompt-templates",
        "--no-themes",
        "--no-mcp",
        "-e",
    ] {
        assert!(args.iter().any(|a| a == flag), "missing {flag}: {args:?}");
    }
    assert!(!args.iter().any(|a| a == "--no-tools"), "{args:?}");
    let extension = env.dir.path().join("pi/anvil-pair.ts");
    let source = std::fs::read_to_string(&extension).unwrap();
    assert!(!source.contains("__ANVIL_SOCKET__"), "socket was filled in");
    assert!(source.contains("web_search") && source.contains("web_fetch"));
    let raw = serde_json::to_string(&env.argv).unwrap();
    assert!(!raw.contains("ANVIL_PAIR_TOKEN"));
}

#[tokio::test]
async fn pair_guarded_fetch_refusal_is_a_plain_line_and_counts_against_budget() {
    let env = pair_setup(
        &[],
        &[],
        &["Answer with no link.".to_string()],
        &[vec![
            json!({"tool": "web_fetch", "args": {"url": "http://printer.local/a"}}),
            json!({"tool": "web_fetch", "args": {"url": "https://example.com/page"}}),
        ]],
        3,
        1,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "Fetch it.").await;
    wait_settled(&env.a, &env.repo).await;
    let log = read_jsonl(&env.pair_log);
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0]["result"], "this host is refused", "{}", log[0]);
    let refused = log[1]["result"].as_str().unwrap_or_default();
    assert!(refused.contains("Pair fetch budget spent"), "{refused}");
    assert!(refused.contains("1 of 1 fetches used"), "{refused}");
    // The refused fetch (by the guard) counted; the second call never reached the fetcher.
    assert_eq!(
        env.fetch_calls.lock().unwrap().clone(),
        vec!["http://printer.local/a".to_string()]
    );
}

#[tokio::test]
async fn pair_caps_a_large_fetched_page_and_notes_the_truncation() {
    let large = format!(
        "<html><head><title>Large page</title></head><body><main><article><h1>Large</h1><p>{}</p></article></main></body></html>",
        "a".repeat(50_000)
    );
    let env = pair_setup(
        &[],
        &[("https://example.com/large", large)],
        &["See https://example.com/large for details.".to_string()],
        &[vec![
            json!({"tool": "web_fetch", "args": {"url": "https://example.com/large"}}),
        ]],
        3,
        3,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "What is on the page?").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let log = read_jsonl(&env.pair_log);
    let result = log[0]["result"].as_str().unwrap_or_default();
    assert!(
        result.contains("[truncated: page exceeded 40000 characters]"),
        "{result}"
    );
    assert!(
        result.chars().count() > 39_000,
        "{}",
        result.chars().count()
    );
    assert!(
        result.chars().count() < 40_100,
        "{}",
        result.chars().count()
    );
    let ts = turns(&snap);
    assert_eq!(ts[1]["state"], "PAIR_TURN_STATE_DONE");
    assert!(
        !ts[1]
            .get("unsourced")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );
    let sources = ts[1]["sources"].as_array().cloned().unwrap_or_default();
    assert_eq!(sources.len(), 1, "{snap}");
    assert_eq!(sources[0]["url"], "https://example.com/large");
    assert_eq!(sources[0]["title"], "Large page");
}

#[tokio::test]
async fn pair_prompt_has_only_attachments_manifests_and_conversation() {
    let env = pair_setup(
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"anvil-core\"\nversion = \"0.4.2\"\nrust-version = \"1.85\"\n",
            ),
            (
                "package.json",
                "{\"name\": \"web\", \"version\": \"2.1.0\", \"engines\": {\"node\": \">=22\"}}",
            ),
            (
                "pyproject.toml",
                "[project]\nname = \"worker\"\nversion = \"0.3.1\"\nrequires-python = \">=3.11\"\n",
            ),
            ("go.mod", "module example.com/app\n\ngo 1.22\n"),
            ("rust-toolchain.toml", "[toolchain]\nchannel = \"1.85.0\"\n"),
            (
                "src/secret.rs",
                "CANARY_REPOSITORY_SOURCE_TEXT\npub fn secret() {}\n",
            ),
        ],
        &[],
        &["First answer.".to_string(), "Second answer.".to_string()],
        &[vec![], vec![]],
        3,
        3,
        &[],
    )
    .await;
    env.a
        .call(
            "PairService/Ask",
            json!({"path": env.repo, "text": "First question", "attachments": [
                {"path": "src/attached.rs", "startLine": 10, "endLine": 20, "text": "ATTACHED_CANARY_TEXT"}
            ]}),
        )
        .await;
    let snap1 = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap1);
    let attachment = &ts[0]["attachments"][0];
    assert_eq!(attachment["path"], "src/attached.rs");
    assert_eq!(attachment["startLine"], 10);
    assert_eq!(attachment["endLine"], 20);
    assert_eq!(attachment["text"], "ATTACHED_CANARY_TEXT");

    ask_pair(&env.a, &env.repo, "Second question").await;
    wait_settled(&env.a, &env.repo).await;

    let prompts: Vec<String> = read_jsonl(&env.prompts)
        .iter()
        .map(|p| p["prompt"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    let first = &prompts[0];
    for expected in [
        "src/attached.rs (lines 10-20)",
        "ATTACHED_CANARY_TEXT",
        "First question",
        "Cargo.toml: anvil-core 0.4.2",
        "Cargo.toml: rust 1.85",
        "package.json: web 2.1.0",
        "package.json: node >=22",
        "pyproject.toml: worker 0.3.1",
        "pyproject.toml: python >=3.11",
        "go.mod: go 1.22",
        "rust-toolchain.toml: rust 1.85.0",
    ] {
        assert!(
            first.contains(expected),
            "first prompt lacks {expected:?}: {first}"
        );
    }
    assert!(prompts[1].contains("Second question"), "{}", prompts[1]);
    for prompt in &prompts {
        assert!(
            !prompt.contains("CANARY_REPOSITORY_SOURCE_TEXT"),
            "{prompt}"
        );
    }

    let argv = read_jsonl(&env.argv);
    let pair_child = argv
        .iter()
        .find(|r| r["pair"].as_bool() == Some(true))
        .expect("Pair pi started");
    let argv_text = serde_json::to_string(&pair_child["argv"]).unwrap();
    for expected in [
        "Code-example rule",
        "Never read repository source",
        "made-up names",
        "paste-ready fix",
        "short, general code example",
        "at most 3 web_search",
        "3 web_fetch",
    ] {
        assert!(
            argv_text.contains(expected),
            "system prompt lacks {expected}: {argv_text}"
        );
    }
    assert!(!argv_text.contains("CANARY_REPOSITORY_SOURCE_TEXT"));

    // The saved pi session holds the conversation, so the second turn continues it.
    let chat_id = pair_child["session"].as_str().unwrap().to_string();
    let session = env
        .dir
        .path()
        .join("pi/sessions")
        .join(format!("{chat_id}.jsonl"));
    let talk = std::fs::read_to_string(&session).unwrap();
    for expected in [
        "First question",
        "First answer.",
        "Second question",
        "Second answer.",
    ] {
        assert!(talk.contains(expected), "session lacks {expected}: {talk}");
    }
    assert!(!talk.contains("CANARY_REPOSITORY_SOURCE_TEXT"));
}

#[tokio::test]
async fn pair_links_sources_unsourced_and_code_block_urls() {
    let answer = "See [Fetched](https://example.com/fetched) and https://example.com/unfetched.\n\n```\nhttps://example.com/in-code\n```\n\nInline `https://example.com/inline`.";
    let env = pair_setup(
        &[],
        &[(
            "https://example.com/fetched",
            "<html><head><title>Fetched Page</title></head><body><main><p>Content of fetched page.</p></main></body></html>".to_string(),
        )],
        &[answer.to_string(), "No links here.".to_string()],
        &[
            vec![json!({"tool": "web_fetch", "args": {"url": "https://example.com/fetched"}})],
            vec![],
        ],
        3,
        3,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "Fetch and cite.").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    let pair_turn = &ts[1];
    assert_eq!(
        pair_turn["text"], answer,
        "stored answer text has no strike-through markup"
    );
    assert!(!answer.contains("~~"));
    assert!(
        !pair_turn
            .get("unsourced")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );
    let sources = pair_turn["sources"].as_array().cloned().unwrap_or_default();
    assert_eq!(sources.len(), 1, "{snap}");
    assert_eq!(sources[0]["url"], "https://example.com/fetched");
    assert_eq!(sources[0]["title"], "Fetched Page");
    let links = pair_turn["links"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        links.len(),
        2,
        "code block and inline links ignored: {links:?}"
    );
    assert_eq!(links[0]["url"], "https://example.com/fetched");
    assert_eq!(links[0]["fetched"].as_bool(), Some(true));
    assert_eq!(links[0]["sourceIndex"].as_i64().unwrap_or(0), 0);
    assert_eq!(links[1]["url"], "https://example.com/unfetched");
    assert!(!links[1]["fetched"].as_bool().unwrap_or(false));
    assert_eq!(links[1]["sourceIndex"], -1);

    // Re-watching returns the same turns, sources, unsourced flag and states.
    let again = snapshot_once(&env.a, &env.repo).await;
    assert_eq!(turns(&again), ts);

    // An answer with no fetched citation is unsourced (and its code-block URL is not a link).
    ask_pair(&env.a, &env.repo, "Answer without links.").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    assert_eq!(ts.len(), 4, "{snap}");
    let last = &ts[3];
    assert_eq!(last["text"], "No links here.");
    assert_eq!(last.get("unsourced").and_then(Value::as_bool), Some(true));
    assert!(last.get("sources").is_none() || last["sources"] == json!([]));
}

#[tokio::test]
async fn pair_conversation_survives_restart_and_continues_same_chat() {
    let env = pair_setup(
        &[],
        &[],
        &["First answer.".to_string(), "Second answer.".to_string()],
        &[vec![], vec![]],
        3,
        3,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "First question").await;
    wait_settled(&env.a, &env.repo).await;
    let first_argv = read_jsonl(&env.argv);
    let chat_id = first_argv
        .iter()
        .find(|r| r["pair"].as_bool() == Some(true))
        .and_then(|r| r["session"].as_str())
        .expect("first chat id")
        .to_string();

    let env = env.restart().await;
    let restored = snapshot_once(&env.a, &env.repo).await;
    let ts = turns(&restored);
    assert_eq!(ts.len(), 2, "{restored}");
    assert_eq!(ts[0]["role"], "PAIR_ROLE_READER");
    assert_eq!(ts[0]["text"], "First question");
    assert_eq!(ts[1]["role"], "PAIR_ROLE_PAIR");
    assert_eq!(ts[1]["text"], "First answer.");
    assert_eq!(ts[1]["state"], "PAIR_TURN_STATE_DONE");

    ask_pair(&env.a, &env.repo, "Second question").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    assert_eq!(ts.len(), 4, "{snap}");
    assert_eq!(ts[2]["text"], "Second question");
    assert_eq!(ts[3]["text"], "Second answer.");

    let argv = read_jsonl(&env.argv);
    let pair_children: Vec<&Value> = argv
        .iter()
        .filter(|r| r["pair"].as_bool() == Some(true))
        .collect();
    assert_eq!(pair_children.len(), 2, "{argv:?}");
    assert_eq!(
        pair_children[1]["session"], chat_id,
        "same per-repo chat id"
    );
    let args: Vec<String> = pair_children[1]["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        args.iter().any(|a| a == "--session"),
        "the reopened chat loads its saved session: {args:?}"
    );
    let session = env
        .dir
        .path()
        .join("pi/sessions")
        .join(format!("{chat_id}.jsonl"));
    let talk = std::fs::read_to_string(&session).unwrap();
    for expected in [
        "First question",
        "First answer.",
        "Second question",
        "Second answer.",
    ] {
        assert!(
            talk.contains(expected),
            "continued session lacks {expected}: {talk}"
        );
    }
}

#[tokio::test]
async fn pair_archive_search_finds_turns_across_repositories() {
    let env = pair_setup(
        &[],
        &[],
        &["Answer.".to_string()],
        &[vec![], vec![]],
        3,
        3,
        &[],
    )
    .await;
    let other_dir = env.dir.path().join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&other_dir)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let other = other_dir.canonicalize().unwrap().display().to_string();

    ask_pair(&env.a, &env.repo, "zanzibar first question").await;
    let snap1 = wait_settled(&env.a, &env.repo).await;
    let first_turn_id = turns(&snap1)[0]["id"].as_str().unwrap().to_string();
    ask_pair(&env.a, &other, "zanzibar second question").await;
    let snap2 = wait_settled(&env.a, &other).await;
    let second_turn_id = turns(&snap2)[0]["id"].as_str().unwrap().to_string();

    let r = env
        .a
        .call("PairService/SearchArchive", json!({"query": "zanzibar"}))
        .await;
    let hits = r["hits"].as_array().cloned().unwrap_or_default();
    assert_eq!(hits.len(), 2, "{r}");
    let mut seen: Vec<(String, String)> = hits
        .iter()
        .map(|h| {
            (
                h["path"].as_str().unwrap_or_default().to_string(),
                h["turnId"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    seen.sort();
    let mut expected = vec![
        (env.repo.clone(), first_turn_id),
        (other.clone(), second_turn_id),
    ];
    expected.sort();
    assert_eq!(seen, expected);
    assert!(hits.iter().all(|h| {
        h["snippet"]
            .as_str()
            .unwrap_or_default()
            .contains("zanzibar")
    }));
    assert!(hits.iter().all(|h| h.get("createdMs").is_some()));
}

#[tokio::test]
async fn pair_stop_marks_answer_stopped_and_keeps_conversation() {
    let env = pair_setup(
        &[],
        &[],
        &["Late answer.".to_string()],
        &[vec![]],
        3,
        3,
        &[("FAKE_PI_DELAY_MS", "1200")],
    )
    .await;
    ask_pair(&env.a, &env.repo, "Explain slowly").await;
    let mut rx = stream(
        &env.a.base,
        "PairService/WatchPair",
        json!({"path": env.repo}),
    )
    .await;
    let running = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let m = rx.recv().await.unwrap();
            if m.get("running").and_then(Value::as_bool) == Some(true) {
                return m;
            }
        }
    })
    .await
    .expect("the answer is running");
    assert_eq!(turns(&running)[1]["state"], "PAIR_TURN_STATE_RUNNING");

    // A second Ask while the answer runs is refused and leaves the conversation alone.
    let (status, refused) = crate::support::call(
        &env.a.base,
        "PairService/Ask",
        json!({"path": env.repo, "text": "Second while running"}),
    )
    .await;
    assert_ne!(status, 200, "{refused}");
    let message = refused["message"].as_str().unwrap_or_default();
    assert!(message.contains("already answering"), "{refused}");

    env.a
        .call("PairService/StopPair", json!({"path": env.repo}))
        .await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    assert_eq!(ts.len(), 2, "{snap}");
    assert_eq!(ts[0]["text"], "Explain slowly");
    assert_eq!(ts[0]["state"], "PAIR_TURN_STATE_DONE");
    assert_eq!(ts[1]["state"], "PAIR_TURN_STATE_STOPPED");
    assert!(
        !snap
            .get("running")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );

    let again = snapshot_once(&env.a, &env.repo).await;
    assert_eq!(turns(&again), ts);
}

#[tokio::test]
async fn pair_pi_error_shows_inline_and_reloads_the_same_states() {
    let env = pair_setup(&[], &[], &["Unused.".to_string()], &[vec![]], 3, 3, &[]).await;
    ask_pair(&env.a, &env.repo, "please exit 1").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    assert_eq!(ts.len(), 2, "{snap}");
    assert_eq!(ts[1]["state"], "PAIR_TURN_STATE_ERROR");
    let text = ts[1]["text"].as_str().unwrap_or_default();
    assert!(
        text.contains("model endpoint refused the request") || text.contains("pi exited"),
        "{text}"
    );
    let snapshot_error = snap["error"].as_str().unwrap_or_default();
    assert_eq!(
        snapshot_error, text,
        "snapshot error names the answer failure"
    );

    let again = snapshot_once(&env.a, &env.repo).await;
    assert_eq!(turns(&again), ts);

    let env = env.restart().await;
    let reloaded = snapshot_once(&env.a, &env.repo).await;
    assert_eq!(turns(&reloaded), ts);
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_reopens_the_chat_with_a_new_token_and_refuses_the_old_one() {
    let env = pair_setup(
        &[],
        &[],
        &["First answer.".to_string(), "Second answer.".to_string()],
        &[vec![], vec![]],
        3,
        3,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "First question").await;
    wait_settled(&env.a, &env.repo).await;
    let chat_id = read_jsonl(&env.argv)
        .iter()
        .find(|r| r["pair"].as_bool() == Some(true))
        .and_then(|r| r["session"].as_str())
        .expect("chat id")
        .to_string();
    let old_token = env
        .a
        .actors
        .pair
        .test_chat_token(&env.repo)
        .await
        .unwrap()
        .expect("a token");

    // A different thinking level reopens the chat with a new token (same chat id/session).
    env.a
        .call(
            "SettingsService/UpdateSettings",
            json!({"settings": {"pair": {
                "model": "local/fast", "thinking": "medium", "maxSearches": 3, "maxFetches": 3
            }}}),
        )
        .await;
    ask_pair(&env.a, &env.repo, "Second question").await;
    wait_settled(&env.a, &env.repo).await;
    let new_token = env
        .a
        .actors
        .pair
        .test_chat_token(&env.repo)
        .await
        .unwrap()
        .expect("a token");
    assert_ne!(
        old_token, new_token,
        "the reopen rotates the per-chat token"
    );

    // Old token is refused over the pair socket; the new one is accepted.
    let socket = env.dir.path().join("anvil.sock");
    let ask_socket = |token: &str| {
        use std::io::{BufRead, BufReader, Write};
        let stream = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = stream.try_clone().unwrap();
        let hello = json!({
            "kind": "pair",
            "token": token,
            "session": chat_id,
            "input": {"tool": "web_search", "args": {"query": "x"}},
        });
        writeln!(writer, "{hello}").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let refused = ask_socket(&old_token);
    let error = refused["error"].as_str().unwrap_or_default();
    assert!(error.contains("wrong or missing Pair token"), "{refused}");
    assert!(!refused.to_string().contains(&old_token));
    let accepted = ask_socket(&new_token);
    assert!(accepted.get("error").is_none(), "{accepted}");
    assert!(
        accepted["text"]
            .as_str()
            .unwrap_or_default()
            .contains("no Pair answer is running"),
        "{accepted}"
    );
}

#[tokio::test]
async fn pair_zero_budget_refuses_the_first_search_and_fetch() {
    let env = pair_setup(
        &[],
        &[(
            "https://example.com/page",
            "<html><body><p>Should not be fetched.</p></body></html>".to_string(),
        )],
        &["Answer.".to_string()],
        &[vec![
            json!({"tool": "web_search", "args": {"query": "first"}}),
            json!({"tool": "web_fetch", "args": {"url": "https://example.com/page"}}),
        ]],
        0,
        0,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "Search and fetch.").await;
    wait_settled(&env.a, &env.repo).await;
    let log = read_jsonl(&env.pair_log);
    assert_eq!(log.len(), 2, "{log:?}");
    let search = log[0]["result"].as_str().unwrap_or_default();
    assert!(search.starts_with("Refused:"), "{search}");
    assert!(search.contains("0 of 0 searches used"), "{search}");
    let fetch = log[1]["result"].as_str().unwrap_or_default();
    assert!(fetch.starts_with("Refused:"), "{fetch}");
    assert!(fetch.contains("0 of 0 fetches used"), "{fetch}");
    assert!(
        env.engine_calls.lock().unwrap().is_empty(),
        "no engine was called"
    );
    assert!(
        env.fetch_calls.lock().unwrap().is_empty(),
        "no fetch was attempted"
    );
}

#[tokio::test]
async fn pair_parenthesized_url_citation_is_fetched() {
    let url = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    let env = pair_setup(
        &[],
        &[(
            url,
            "<html><head><title>Rust (programming language)</title></head><body><main><p>A language.</p></main></body></html>".to_string(),
        )],
        &[format!("See [Rust]({url}).")],
        &[vec![json!({"tool": "web_fetch", "args": {"url": url}})]],
        3,
        3,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "Tell me about Rust.").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    let pair_turn = &ts[1];
    assert!(
        !pair_turn
            .get("unsourced")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );
    let sources = pair_turn["sources"].as_array().cloned().unwrap_or_default();
    assert_eq!(sources.len(), 1, "{snap}");
    assert_eq!(sources[0]["url"], url);
    let links = pair_turn["links"].as_array().cloned().unwrap_or_default();
    assert_eq!(links.len(), 1, "{links:?}");
    assert_eq!(links[0]["url"], url);
    assert_eq!(links[0]["fetched"].as_bool(), Some(true));
    assert_eq!(links[0]["sourceIndex"].as_i64().unwrap_or(0), 0);
}

async fn wait_running(a: &Anvil, repo: &str) {
    let mut rx = stream(&a.base, "PairService/WatchPair", json!({"path": repo})).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let m = rx.recv().await.expect("the watch stream ended");
            if m.get("running").and_then(Value::as_bool) == Some(true) {
                return;
            }
        }
    })
    .await
    .expect("the answer is running");
}

fn pair_children(argv: &Path) -> Vec<Vec<String>> {
    read_jsonl(argv)
        .iter()
        .filter(|r| r["pair"].as_bool() == Some(true))
        .map(|r| {
            r["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_open_picks_a_model_reopens_on_a_change_and_ask_uses_it() {
    let env = pair_setup(
        &[],
        &[],
        &["Plain answer.".to_string()],
        &[vec![]],
        3,
        3,
        &[],
    )
    .await;
    let token = || async { env.a.actors.pair.test_chat_token(&env.repo).await.unwrap() };

    // No model asked for: Settings › Pair model.
    let opened = env
        .a
        .call("PairService/OpenPair", json!({"path": env.repo}))
        .await;
    assert_eq!(opened["model"], "local/fast", "{opened}");
    let chat_id = opened["chatId"].as_str().unwrap_or_default().to_string();
    assert!(chat_id.starts_with("pair-"), "{opened}");
    let fast = token().await.expect("a token");

    // The same model again keeps the chat and its token.
    let again = env
        .a
        .call(
            "PairService/OpenPair",
            json!({"path": env.repo, "model": "local/fast"}),
        )
        .await;
    assert_eq!(again["chatId"], chat_id.as_str());
    assert_eq!(token().await.as_deref(), Some(fast.as_str()));

    // Another model reopens the same chat with a new token.
    let plain = env
        .a
        .call(
            "PairService/OpenPair",
            json!({"path": env.repo, "model": "local/plain"}),
        )
        .await;
    assert_eq!(plain["model"], "local/plain", "{plain}");
    assert_eq!(plain["chatId"], chat_id.as_str());
    let plain_token = token().await.expect("a token");
    assert_ne!(plain_token, fast, "a model change rotates the token");

    // Ask with the picked model runs it without reopening the chat.
    env.a
        .call(
            "PairService/Ask",
            json!({"path": env.repo, "text": "Which model?", "model": "local/plain"}),
        )
        .await;
    let snap = wait_settled(&env.a, &env.repo).await;
    assert_eq!(turns(&snap)[1]["text"], "Plain answer.", "{snap}");
    assert_eq!(token().await.as_deref(), Some(plain_token.as_str()));
    let children = pair_children(&env.argv);
    assert_eq!(
        children.len(),
        1,
        "one pi, started by the answer: {children:?}"
    );
    let args = &children[0];
    let at = args.iter().position(|a| a == "--model").expect("--model");
    assert_eq!(args[at + 1], "local/plain", "{args:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_clear_empties_the_turns_and_moves_the_saved_session_aside() {
    let env = pair_setup(
        &[],
        &[],
        &["First answer.".to_string(), "Fresh answer.".to_string()],
        &[vec![], vec![]],
        3,
        3,
        &[],
    )
    .await;
    ask_pair(&env.a, &env.repo, "First question").await;
    wait_settled(&env.a, &env.repo).await;
    let chat_id = read_jsonl(&env.argv)
        .iter()
        .find(|r| r["pair"].as_bool() == Some(true))
        .and_then(|r| r["session"].as_str())
        .expect("chat id")
        .to_string();
    let sessions = env.dir.path().join("pi/sessions");
    let saved = sessions.join(format!("{chat_id}.jsonl"));
    assert!(saved.exists(), "pi saved the conversation");

    env.a
        .call("PairService/ClearPair", json!({"path": env.repo}))
        .await;
    let cleared = snapshot_once(&env.a, &env.repo).await;
    assert!(turns(&cleared).is_empty(), "{cleared}");
    assert!(!saved.exists(), "the saved session is moved aside");
    let aside: Vec<PathBuf> = std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&format!("{chat_id}.jsonl.cleared-")))
        })
        .collect();
    assert_eq!(aside.len(), 1, "renamed, not deleted: {aside:?}");
    let old = std::fs::read_to_string(&aside[0]).unwrap();
    assert!(old.contains("First question"), "{old}");

    // The next answer starts a fresh pi session.
    ask_pair(&env.a, &env.repo, "Second question").await;
    let snap = wait_settled(&env.a, &env.repo).await;
    let ts = turns(&snap);
    assert_eq!(ts.len(), 2, "{snap}");
    assert_eq!(ts[1]["text"], "Fresh answer.");
    let last = pair_children(&env.argv).pop().expect("a pi");
    assert!(last.iter().any(|a| a == "--session-id"), "{last:?}");
    let fresh = std::fs::read_to_string(&saved).unwrap();
    assert!(!fresh.contains("First question"), "{fresh}");

    // The cleared turns stay gone after a restart.
    let env = env.restart().await;
    let reloaded = snapshot_once(&env.a, &env.repo).await;
    assert_eq!(turns(&reloaded), ts);
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_clear_and_a_model_change_are_refused_while_answering() {
    let env = pair_setup(
        &[],
        &[],
        &["Late answer.".to_string()],
        &[vec![]],
        3,
        3,
        &[("FAKE_PI_DELAY_MS", "1200")],
    )
    .await;
    ask_pair(&env.a, &env.repo, "Explain slowly").await;
    wait_running(&env.a, &env.repo).await;
    let clear = env
        .a
        .refused("PairService/ClearPair", json!({"path": env.repo}))
        .await;
    assert!(clear.contains("stop it first"), "{clear}");
    let open = env
        .a
        .refused(
            "PairService/OpenPair",
            json!({"path": env.repo, "model": "local/plain"}),
        )
        .await;
    assert!(open.contains("once it finishes"), "{open}");

    env.a
        .call("PairService/StopPair", json!({"path": env.repo}))
        .await;
    let snap = wait_settled(&env.a, &env.repo).await;
    assert_eq!(turns(&snap).len(), 2, "the conversation is kept: {snap}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_open_with_no_model_joins_the_open_chat_even_mid_answer() {
    let env = pair_setup(
        &[],
        &[],
        &["Late answer.".to_string()],
        &[vec![]],
        3,
        3,
        &[("FAKE_PI_DELAY_MS", "1200")],
    )
    .await;
    // The reader picked local/plain (Settings › Pair model is local/fast) and asked.
    env.a
        .call(
            "PairService/OpenPair",
            json!({"path": env.repo, "model": "local/plain"}),
        )
        .await;
    env.a
        .call(
            "PairService/Ask",
            json!({"path": env.repo, "text": "Explain slowly", "model": "local/plain"}),
        )
        .await;
    wait_running(&env.a, &env.repo).await;

    // A pane opened now (a reload, a second window) asks for no model: it joins the running chat, not refused.
    let joined = env
        .a
        .call("PairService/OpenPair", json!({"path": env.repo}))
        .await;
    assert_eq!(joined["model"], "local/plain", "{joined}");
    assert!(
        joined["chatId"]
            .as_str()
            .is_some_and(|c| c.starts_with("pair-")),
        "{joined}"
    );

    let snap = wait_settled(&env.a, &env.repo).await;
    assert_eq!(turns(&snap)[1]["text"], "Late answer.", "{snap}");
    // Idle, an empty pick still keeps the reader's model.
    let idle = env
        .a
        .call("PairService/OpenPair", json!({"path": env.repo}))
        .await;
    assert_eq!(idle["model"], "local/plain", "{idle}");
}
