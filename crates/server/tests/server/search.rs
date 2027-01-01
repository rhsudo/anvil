//! Built-in web search: replay tests over captured engine pages and classification tests. No test reaches the
//! internet.

use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anvil_core::search::{BenchReason, ContentKind, Engine, RawResult, SearchResult};
use anvil_server::search::actor::Fetch;
use anvil_server::search::engines::{
    self, ACCEPT_ENCODING_VALUE, ACCEPT_LANGUAGE_VALUE, ACCEPT_VALUE, ENGINE_GAP_MS, EngineSet,
    HttpEngines, Outcome, REQUEST_TIMEOUT, Reply, USER_AGENT_VALUE, bing, classify, duckduckgo,
    postsearch, rightdao,
};
use anvil_server::search::fetch::{
    FETCH_MAX_BYTES, FetchClient, FetchError, FetchedHtml, Fetcher, ReqwestTransport, Resolver,
    Transport, TransportResponse,
};
use serde_json::{Value, json};
use url::Url;

use crate::support::{Anvil, anvil_search, anvil_search_fetch, call, clock};

#[test]
fn bing_replays_a_captured_page() {
    let results = bing::parse(include_str!("../data/search/bing.html"));
    assert!(!results.is_empty());
    let first = &results[0];
    assert_eq!(first.title, "Vec in std::vec - Rust");
    assert_eq!(
        first.url,
        "https://doc.rust-lang.org/std/vec/struct.Vec.html"
    );
    assert!(first.snippet.contains("It is guaranteed"));
    assert_eq!(
        engines::parse(Engine::Bing, include_str!("../data/search/bing.html")),
        results
    );
}

#[test]
fn rightdao_replays_a_captured_page() {
    let results = rightdao::parse(include_str!("../data/search/rightdao.html"));
    assert!(!results.is_empty());
    let first = &results[0];
    assert_eq!(first.title, "Vec in std::vec - Rust");
    assert_eq!(
        first.url,
        "https://doc.rust-lang.org/std/vec/struct.Vec.html"
    );
    assert!(first.snippet.contains("Struct"));
    assert_eq!(
        engines::parse(
            Engine::RightDao,
            include_str!("../data/search/rightdao.html")
        ),
        results
    );
}

#[test]
fn duckduckgo_replays_a_captured_page_and_resolves_redirects() {
    let results = duckduckgo::parse(include_str!("../data/search/duckduckgo.html"));
    assert!(!results.is_empty());
    let first = &results[0];
    assert_eq!(first.title, "Vec in std::vec - Rust");
    assert_eq!(
        first.url,
        "https://doc.rust-lang.org/std/vec/struct.Vec.html"
    );
    assert!(first.snippet.contains("It is guaranteed"));
    assert!(
        results.iter().all(|r| !r.url.contains("duckduckgo.com/l/")),
        "redirect links are resolved to their targets"
    );
    assert_eq!(
        engines::parse(
            Engine::DuckDuckGo,
            include_str!("../data/search/duckduckgo.html")
        ),
        results
    );
}

#[test]
fn duckduckgo_accepts_direct_links_and_skips_empty_rows() {
    let html = r#"
        <div class="result">
          <a class="result__a" href="https://direct.example/path">Direct</a>
          <a class="result__snippet">Direct snippet</a>
        </div>
        <div class="result">
          <a class="result__a" href="https://missing-snippet.example/"></a>
          <a class="result__snippet">No title</a>
        </div>
        <div class="result">
          <a class="result__a" href="https://missing-snippet.example/">No snippet</a>
        </div>
    "#;
    let results = duckduckgo::parse(html);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://direct.example/path");
    assert_eq!(results[0].title, "Direct");
    assert_eq!(results[0].snippet, "Direct snippet");
}

#[test]
fn engine_request_urls_use_the_probe_recipes() {
    let bing = engines::request_url(Engine::Bing, "rust std");
    assert_eq!(bing.host_str(), Some("www.bing.com"));
    assert_eq!(bing.path(), "/search");
    let pairs: Vec<(String, String)> = bing.query_pairs().into_owned().collect();
    assert_eq!(
        pairs,
        vec![
            ("q".into(), "rust std".into()),
            ("filters".into(), "rcrse:\"1\"".into()),
        ]
    );

    let rightdao = engines::request_url(Engine::RightDao, "rust std");
    assert_eq!(rightdao.host_str(), Some("rightdao.com"));
    assert_eq!(
        rightdao
            .query_pairs()
            .find(|(k, _)| k == "q")
            .map(|(_, v)| v.into_owned()),
        Some("rust std".into())
    );

    let ddg = engines::request_url(Engine::DuckDuckGo, "rust std");
    assert_eq!(ddg.host_str(), Some("html.duckduckgo.com"));
    assert_eq!(ddg.path(), "/html/");
    assert_eq!(
        ddg.query_pairs()
            .find(|(k, _)| k == "q")
            .map(|(_, v)| v.into_owned()),
        Some("rust std".into())
    );
}

#[test]
fn headers_are_the_probe_set_and_pacing_is_the_contract() {
    let headers = engines::headers();
    let value = |name| headers.get(name).and_then(|v| v.to_str().ok());
    assert_eq!(value(reqwest::header::USER_AGENT), Some(USER_AGENT_VALUE));
    assert_eq!(value(reqwest::header::ACCEPT), Some(ACCEPT_VALUE));
    assert_eq!(
        value(reqwest::header::ACCEPT_LANGUAGE),
        Some(ACCEPT_LANGUAGE_VALUE)
    );
    assert_eq!(
        value(reqwest::header::ACCEPT_ENCODING),
        Some(ACCEPT_ENCODING_VALUE)
    );
    assert_eq!(
        USER_AGENT_VALUE,
        "Mozilla/5.0 (X11; Linux x86_64; rv:159.0) Gecko/20100101 Firefox/159.0"
    );
    assert_eq!(ENGINE_GAP_MS, 3000);
    assert_eq!(REQUEST_TIMEOUT, std::time::Duration::from_secs(15));
}

#[tokio::test(start_paused = true)]
async fn pacer_spaces_same_engine_requests_and_runs_engines_concurrently() {
    use std::sync::atomic::AtomicUsize;

    let starts: Arc<Mutex<Vec<(Engine, tokio::time::Instant)>>> = Arc::new(Mutex::new(Vec::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let engines = Arc::new(HttpEngines::paced(Duration::from_millis(ENGINE_GAP_MS), {
        let starts = starts.clone();
        let active = active.clone();
        let max_active = max_active.clone();
        move |engine, _query| {
            let starts = starts.clone();
            let active = active.clone();
            let max_active = max_active.clone();
            Box::pin(async move {
                starts
                    .lock()
                    .unwrap()
                    .push((engine, tokio::time::Instant::now()));
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(100)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                Outcome::Answered(Vec::new())
            }) as Pin<Box<dyn Future<Output = Outcome> + Send>>
        }
    }));

    let (first, second, other) = tokio::join!(
        engines.search(Engine::Bing, "one".into()),
        engines.search(Engine::Bing, "two".into()),
        engines.search(Engine::RightDao, "one".into()),
    );
    assert!(matches!(first, Outcome::Answered(_)));
    assert!(matches!(second, Outcome::Answered(_)));
    assert!(matches!(other, Outcome::Answered(_)));

    let starts = starts.lock().unwrap().clone();
    let bing_starts: Vec<tokio::time::Instant> = starts
        .iter()
        .filter(|(engine, _)| *engine == Engine::Bing)
        .map(|(_, at)| *at)
        .collect();
    assert_eq!(bing_starts.len(), 2);
    let gap = bing_starts[1].duration_since(bing_starts[0]);
    assert!(
        gap >= Duration::from_millis(ENGINE_GAP_MS),
        "same-engine requests started {gap:?} apart"
    );
    assert!(
        max_active.load(Ordering::SeqCst) >= 2,
        "two engines did not run concurrently"
    );
}

fn response(status: u16, body: &str) -> Reply {
    Reply::Response {
        status,
        final_url: "https://example.com/search".into(),
        body: body.into(),
    }
}

fn one_result(_: &str) -> Vec<RawResult> {
    vec![RawResult {
        title: "T".into(),
        url: "https://example.com/result".into(),
        snippet: "S".into(),
    }]
}

#[test]
fn classify_checks_captcha_markers_before_status() {
    assert_eq!(
        classify(
            response(200, "<html>Please verify you are human</html>"),
            |_| Vec::new()
        ),
        Outcome::Benched(BenchReason::Captcha)
    );
    assert_eq!(
        classify(
            Reply::Response {
                status: 200,
                final_url: "https://example.com/anubis".into(),
                body: "<html>Normal page</html>".into(),
            },
            one_result
        ),
        Outcome::Benched(BenchReason::Captcha)
    );
    // A challenge page wins over a 429 or a 403.
    assert_eq!(
        classify(response(429, "captcha"), one_result),
        Outcome::Benched(BenchReason::Captcha)
    );
    assert_eq!(
        classify(response(403, "unusual traffic"), one_result),
        Outcome::Benched(BenchReason::Captcha)
    );
}

#[test]
fn echoed_query_marker_in_an_answering_page_is_not_a_captcha() {
    let pages = [
        (Engine::Bing, include_str!("../data/search/bing.html")),
        (
            Engine::RightDao,
            include_str!("../data/search/rightdao.html"),
        ),
        (
            Engine::DuckDuckGo,
            include_str!("../data/search/duckduckgo.html"),
        ),
    ];
    for (engine, page) in pages {
        let page = page.replace("rust std vec documentation", "anubis");
        let outcome = classify(response(200, &page), |body| engines::parse(engine, body));
        assert!(
            matches!(outcome, Outcome::Answered(ref rows) if !rows.is_empty()),
            "{engine:?} benched an answering page that echoes the query: {outcome:?}"
        );
    }
}

#[test]
fn classify_maps_statuses() {
    assert_eq!(
        classify(response(429, "slow down"), one_result),
        Outcome::Benched(BenchReason::RateLimited)
    );
    assert_eq!(
        classify(response(403, "forbidden"), one_result),
        Outcome::Benched(BenchReason::Refused)
    );
    assert_eq!(
        classify(response(503, "service unavailable"), one_result),
        Outcome::Benched(BenchReason::Refused)
    );
    assert_eq!(
        classify(response(404, "missing"), one_result),
        Outcome::Benched(BenchReason::Refused)
    );
}

#[test]
fn classify_answers_a_2xx_even_when_the_parser_finds_nothing() {
    assert_eq!(
        classify(response(200, "<html>no results here</html>"), |_| Vec::new(
        )),
        Outcome::Answered(Vec::new())
    );
    let answered = classify(response(200, "result"), one_result);
    assert!(matches!(answered, Outcome::Answered(rows) if rows.len() == 1));
}

#[test]
fn transport_failures_are_unreachable() {
    assert_eq!(
        classify(Reply::TransportError, one_result),
        Outcome::Benched(BenchReason::Unreachable)
    );
}

const NOW: i64 = 1_795_000_000_000;

type Calls = Arc<Mutex<Vec<(Engine, String)>>>;

fn answered(engine: Engine) -> Outcome {
    Outcome::Answered(vec![RawResult {
        title: format!("{} title", engine.name()),
        url: format!("https://{}.example/result", engine.as_str()),
        snippet: format!("{} snippet", engine.name()),
    }])
}

struct FakeEngine {
    calls: Calls,
    outcome: Box<dyn Fn(Engine, usize) -> Outcome + Send + Sync>,
}

impl EngineSet for FakeEngine {
    fn search(
        &self,
        engine: Engine,
        query: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        let call_number = {
            let mut calls = self.calls.lock().unwrap();
            let n = calls.iter().filter(|(e, _)| *e == engine).count() + 1;
            calls.push((engine, query));
            n
        };
        let outcome = (self.outcome)(engine, call_number);
        Box::pin(async move { outcome })
    }
}

fn fake(
    outcome: impl Fn(Engine, usize) -> Outcome + Send + Sync + 'static,
) -> (Arc<dyn EngineSet>, Calls) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let engine = FakeEngine {
        calls: calls.clone(),
        outcome: Box::new(outcome),
    };
    (Arc::new(engine), calls)
}

async fn server(
    dir: &tempfile::TempDir,
    engines: Arc<dyn EngineSet>,
) -> (Anvil, Arc<std::sync::atomic::AtomicI64>) {
    let (now, at) = clock(NOW);
    let a = anvil_search(&dir.path().join("search.db"), now, engines).await;
    (a, at)
}

async fn search(a: &Anvil, query: &str) -> Value {
    a.call("SearchService/Search", json!({ "query": query }))
        .await
}

/// Proto3 JSON omits empty repeated fields.
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[])
}

#[tokio::test]
async fn search_merges_engines_and_reports_answered() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, calls) = fake(|engine, _| match engine {
        Engine::Bing => Outcome::Answered(vec![RawResult {
            title: "Bing shared".into(),
            url: "https://docs.rs/vec/".into(),
            snippet: "Bing snippet".into(),
        }]),
        Engine::RightDao => Outcome::Answered(vec![RawResult {
            title: "RightDao shared".into(),
            url: "http://docs.rs/vec/#top".into(),
            snippet: "RightDao snippet".into(),
        }]),
        Engine::DuckDuckGo => answered(Engine::DuckDuckGo),
    });
    let (a, _at) = server(&dir, engines).await;
    let r = search(&a, "rust vec").await;
    assert_eq!(
        r["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert!(list(&r, "benched").is_empty());
    let results = list(&r, "results");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["url"], "https://docs.rs/vec");
    assert_eq!(results[0]["title"], "Bing shared");
    assert_eq!(results[0]["snippet"], "Bing snippet");
    assert_eq!(
        results[0]["engines"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO"])
    );
    assert_eq!(results[1]["engines"], json!(["ENGINE_DUCKDUCKGO"]));
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 3);
    assert!(calls.iter().all(|(_, q)| q.as_str() == "rust vec"));
}

#[tokio::test]
async fn benched_engine_is_reported_with_reason_while_others_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| match engine {
        Engine::Bing => Outcome::Benched(BenchReason::Captcha),
        _ => answered(engine),
    });
    let (a, _at) = server(&dir, engines).await;
    let r = search(&a, "rust vec").await;
    assert_eq!(
        r["answered"],
        json!(["ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert_eq!(
        r["benched"],
        json!([{ "engine": "ENGINE_BING", "reason": "BENCH_REASON_CAPTCHA", "retrySeconds": 60 }])
    );
    let results = list(&r, "results");
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn cached_query_asks_each_engine_once_and_retry_seconds_follow_the_clock() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, calls) = fake(|engine, call| match engine {
        Engine::Bing if call == 1 => Outcome::Benched(BenchReason::Captcha),
        _ => answered(engine),
    });
    let (a, at) = server(&dir, engines).await;
    let first = search(&a, "rust vec").await;
    assert_eq!(first["benched"][0]["retrySeconds"], 60);
    assert_eq!(calls.lock().unwrap().len(), 3);

    let again = search(&a, "rust vec").await;
    assert_eq!(again, first);
    assert_eq!(
        calls.lock().unwrap().len(),
        3,
        "a cached query asks no engine"
    );

    at.store(NOW + 30_000, Ordering::SeqCst);
    let half = search(&a, "rust vec").await;
    assert_eq!(half["benched"][0]["retrySeconds"], 30);
    assert_eq!(calls.lock().unwrap().len(), 3);

    at.store(NOW + 60_000, Ordering::SeqCst);
    let recovered = search(&a, "rust vec").await;
    assert_eq!(
        recovered["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert!(list(&recovered, "benched").is_empty());
    assert_eq!(
        calls.lock().unwrap().len(),
        6,
        "after the cache and backoff the engine is asked again"
    );
}

#[tokio::test]
async fn consecutive_benches_double_the_backoff_and_success_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, call| match engine {
        Engine::Bing if call <= 2 => Outcome::Benched(BenchReason::RateLimited),
        Engine::Bing if call == 4 => Outcome::Benched(BenchReason::Captcha),
        _ => answered(engine),
    });
    let (a, at) = server(&dir, engines).await;
    let first = search(&a, "q1").await;
    assert_eq!(first["benched"][0]["reason"], "BENCH_REASON_RATE_LIMITED");
    assert_eq!(first["benched"][0]["retrySeconds"], 60);

    at.store(NOW + 60_000, Ordering::SeqCst);
    let second = search(&a, "q1").await;
    assert_eq!(second["benched"][0]["reason"], "BENCH_REASON_RATE_LIMITED");
    assert_eq!(second["benched"][0]["retrySeconds"], 120);

    at.store(NOW + 180_000, Ordering::SeqCst);
    let third = search(&a, "q1").await;
    assert_eq!(
        third["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert!(list(&third, "benched").is_empty());

    at.store(NOW + 240_000, Ordering::SeqCst);
    let fourth = search(&a, "q2").await;
    assert_eq!(fourth["benched"][0]["reason"], "BENCH_REASON_CAPTCHA");
    assert_eq!(
        fourth["benched"][0]["retrySeconds"], 60,
        "a success cleared the consecutive-bench streak"
    );
}

#[tokio::test]
async fn all_benched_answers_at_once_without_asking_engines() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, calls) = fake(|engine, _| match engine {
        Engine::Bing => Outcome::Benched(BenchReason::Captcha),
        Engine::RightDao => Outcome::Benched(BenchReason::Refused),
        Engine::DuckDuckGo => Outcome::Benched(BenchReason::RateLimited),
    });
    let (a, at) = server(&dir, engines).await;
    let first = search(&a, "first").await;
    assert!(list(&first, "results").is_empty());
    assert!(list(&first, "answered").is_empty());
    assert_eq!(
        first["benched"],
        json!([
            { "engine": "ENGINE_BING", "reason": "BENCH_REASON_CAPTCHA", "retrySeconds": 60 },
            { "engine": "ENGINE_RIGHTDAO", "reason": "BENCH_REASON_REFUSED", "retrySeconds": 60 },
            { "engine": "ENGINE_DUCKDUCKGO", "reason": "BENCH_REASON_RATE_LIMITED", "retrySeconds": 60 }
        ])
    );
    assert_eq!(calls.lock().unwrap().len(), 3);

    at.store(NOW + 10_000, Ordering::SeqCst);
    let second = search(&a, "second").await;
    assert_eq!(
        second["benched"],
        json!([
            { "engine": "ENGINE_BING", "reason": "BENCH_REASON_CAPTCHA", "retrySeconds": 50 },
            { "engine": "ENGINE_RIGHTDAO", "reason": "BENCH_REASON_REFUSED", "retrySeconds": 50 },
            { "engine": "ENGINE_DUCKDUCKGO", "reason": "BENCH_REASON_RATE_LIMITED", "retrySeconds": 50 }
        ])
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        3,
        "an all-benched query asks no engine"
    );
}

#[tokio::test]
async fn cache_evicts_the_oldest_query_when_full() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, calls) = fake(|engine, _| answered(engine));
    let (a, _at) = server(&dir, engines).await;
    for i in 0..64 {
        let query = format!("q{i:02}");
        let r = search(&a, &query).await;
        assert_eq!(
            r["answered"],
            json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
        );
    }
    assert_eq!(calls.lock().unwrap().len(), 64 * 3);

    // The 65th distinct query evicts the oldest (q00).
    let _ = search(&a, "q64").await;
    assert_eq!(calls.lock().unwrap().len(), 65 * 3);
    let _ = search(&a, "q00").await;
    assert_eq!(
        calls.lock().unwrap().len(),
        66 * 3,
        "the evicted oldest query asks the engines again"
    );
    let _ = search(&a, "q63").await;
    assert_eq!(
        calls.lock().unwrap().len(),
        66 * 3,
        "a recent query is still cached"
    );
}

struct GatedEngines {
    calls: Calls,
    release: tokio::sync::watch::Sender<bool>,
}

impl EngineSet for GatedEngines {
    fn search(
        &self,
        engine: Engine,
        query: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        self.calls.lock().unwrap().push((engine, query));
        let mut rx = self.release.subscribe();
        let outcome = answered(engine);
        Box::pin(async move {
            let _ = rx.wait_for(|released| *released).await;
            outcome
        })
    }
}

#[tokio::test]
async fn identical_in_flight_queries_coalesce() {
    let dir = tempfile::tempdir().unwrap();
    let calls: Calls = Arc::new(Mutex::new(Vec::new()));
    let (release, _) = tokio::sync::watch::channel(false);
    let (now, _at) = clock(NOW);
    let engines: Arc<dyn EngineSet> = Arc::new(GatedEngines {
        calls: calls.clone(),
        release: release.clone(),
    });
    let a = anvil_search(&dir.path().join("search.db"), now, engines).await;

    let base = a.base.clone();
    let first = tokio::spawn(async move {
        call(
            &base,
            "SearchService/Search",
            json!({ "query": "rust vec" }),
        )
        .await
    });
    let mut started = false;
    for _ in 0..200 {
        if calls.lock().unwrap().len() == 3 {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(started, "the first query asked all three engines");

    let base = a.base.clone();
    let second = tokio::spawn(async move {
        call(
            &base,
            "SearchService/Search",
            json!({ "query": "rust vec" }),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        calls.lock().unwrap().len(),
        3,
        "an identical in-flight query waits for the first instead of asking the engines"
    );

    release.send(true).unwrap();
    let (s1, r1) = first.await.unwrap();
    let (s2, r2) = second.await.unwrap();
    assert_eq!((s1, s2), (200, 200));
    assert_eq!(r1, r2);
    assert_eq!(
        r1["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert_eq!(calls.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn search_answers_in_quiet_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let (a, _at) = server(&dir, engines).await;
    let (status, r) = call(
        &a.base,
        "SettingsService/SetMode",
        json!({ "mode": "MODE_QUIET" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    let r = search(&a, "rust vec").await;
    assert_eq!(
        r["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert!(!list(&r, "results").is_empty());
}

#[tokio::test]
async fn empty_query_is_refused_without_asking_engines() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, calls) = fake(|engine, _| answered(engine));
    let (a, _at) = server(&dir, engines).await;
    let (status, r) = call(&a.base, "SearchService/Search", json!({ "query": "   " })).await;
    assert_eq!(status, 400, "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap_or_default()
            .contains("search query"),
        "{r}"
    );
    assert_eq!(calls.lock().unwrap().len(), 0);
}

type TransportCalls = Arc<Mutex<Vec<(String, Vec<SocketAddr>)>>>;

#[derive(Clone)]
struct FakeResolver {
    answers: Arc<Mutex<HashMap<String, Vec<IpAddr>>>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl FakeResolver {
    fn new(entries: &[(&str, &[&str])]) -> Self {
        let answers = entries
            .iter()
            .map(|(host, ips)| {
                (
                    (*host).to_owned(),
                    ips.iter().map(|ip| ip.parse::<IpAddr>().unwrap()).collect(),
                )
            })
            .collect();
        Self {
            answers: Arc::new(Mutex::new(answers)),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Resolver for FakeResolver {
    fn resolve(
        &self,
        host: String,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, FetchError>> + Send>> {
        self.calls.lock().unwrap().push(host.clone());
        let answer = self.answers.lock().unwrap().get(&host).cloned();
        Box::pin(async move { answer.ok_or(FetchError::ResolveFailed) })
    }
}

#[derive(Clone)]
enum FakeReply {
    Response {
        status: u16,
        location: Option<String>,
        content_type: Option<String>,
        body: Vec<u8>,
    },
    Error(FetchError),
    Hang,
}

impl FakeReply {
    fn ok(body: &str) -> Self {
        Self::Response {
            status: 200,
            location: None,
            content_type: None,
            body: body.as_bytes().to_vec(),
        }
    }

    fn typed(content_type: &str, body: &[u8]) -> Self {
        Self::Response {
            status: 200,
            location: None,
            content_type: Some(content_type.to_owned()),
            body: body.to_vec(),
        }
    }

    fn redirect(location: &str) -> Self {
        Self::Response {
            status: 302,
            location: Some(location.to_owned()),
            content_type: None,
            body: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct FakeTransport {
    calls: TransportCalls,
    replies: Arc<Mutex<Vec<FakeReply>>>,
}

impl FakeTransport {
    fn new(replies: Vec<FakeReply>) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(replies)),
        }
    }

    fn calls(&self) -> Vec<(String, Vec<SocketAddr>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Transport for FakeTransport {
    fn get(
        &self,
        url: Url,
        addrs: Vec<SocketAddr>,
    ) -> Pin<Box<dyn Future<Output = Result<TransportResponse, FetchError>> + Send>> {
        let index = {
            let mut calls = self.calls.lock().unwrap();
            let index = calls.len();
            calls.push((url.to_string(), addrs));
            index
        };
        let reply = self.replies.lock().unwrap().get(index).cloned();
        Box::pin(async move {
            match reply {
                Some(FakeReply::Response {
                    status,
                    location,
                    content_type,
                    body,
                }) => Ok(TransportResponse {
                    status,
                    location,
                    content_type,
                    body,
                }),
                Some(FakeReply::Error(error)) => Err(error),
                Some(FakeReply::Hang) => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(TransportResponse {
                        status: 200,
                        location: None,
                        content_type: None,
                        body: Vec::new(),
                    })
                }
                None => Err(FetchError::Transport),
            }
        })
    }
}

fn fetch_client(
    resolver: FakeResolver,
    transport: FakeTransport,
) -> FetchClient<FakeResolver, FakeTransport> {
    FetchClient::with(resolver, transport)
}

#[tokio::test]
async fn fetch_refuses_refused_hosts_and_ip_literals_before_transport() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::ok("<p>ok</p>")]);
    let client = fetch_client(resolver.clone(), transport.clone());
    for url in [
        "http://127.0.0.1/",
        "http://10.0.0.1/",
        "http://172.16.0.1/",
        "http://192.168.1.1/",
        "http://100.64.0.1/",
        "http://169.254.1.1/",
        "http://[::1]/",
        "http://[::ffff:127.0.0.1]/",
    ] {
        assert_eq!(
            client.fetch_html(url).await,
            Err(FetchError::RefusedAddress),
            "{url}"
        );
    }
    for url in [
        "http://localhost/",
        "http://sub.localhost/",
        "http://printer.local/",
        "http://box.ts.net/",
        "http://sub.box.ts.net./",
    ] {
        assert_eq!(
            client.fetch_html(url).await,
            Err(FetchError::RefusedHost),
            "{url}"
        );
    }
    assert_eq!(
        client.fetch_html("ftp://example.com/").await,
        Err(FetchError::UnsupportedScheme)
    );
    assert_eq!(
        client.fetch_html("not a url").await,
        Err(FetchError::InvalidUrl)
    );
    assert!(transport.calls().is_empty());
    assert!(resolver.calls().is_empty());
}

#[tokio::test]
async fn fetch_refuses_a_mixed_public_and_private_resolution() {
    let resolver = FakeResolver::new(&[("mixed.example", &["93.184.216.34", "10.0.0.5"])]);
    let transport = FakeTransport::new(vec![FakeReply::ok("<p>ok</p>")]);
    let client = fetch_client(resolver.clone(), transport.clone());
    assert_eq!(
        client.fetch_html("https://mixed.example/").await,
        Err(FetchError::RefusedAddress)
    );
    assert!(transport.calls().is_empty());
    assert_eq!(resolver.calls(), vec!["mixed.example".to_owned()]);

    let resolver = FakeResolver::new(&[]);
    let transport = FakeTransport::new(vec![FakeReply::ok("<p>ok</p>")]);
    let client = fetch_client(resolver, transport.clone());
    assert_eq!(
        client.fetch_html("https://missing.example/").await,
        Err(FetchError::ResolveFailed)
    );
    assert!(transport.calls().is_empty());
}

#[tokio::test]
async fn fetch_follows_relative_redirects_rechecking_each_hop_and_keeps_hostname() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let html = "<html><head><title>Page Title</title></head><body><article><h1>Main Heading</h1><p>Body paragraph.</p></article><nav>Nav noise</nav></body></html>";
    let transport = FakeTransport::new(vec![FakeReply::redirect("/next"), FakeReply::ok(html)]);
    let client = fetch_client(resolver.clone(), transport.clone());
    let page = client
        .fetch("https://example.com/a/b")
        .await
        .expect("fetch");
    assert!(page.markdown.contains("Main Heading"), "{}", page.markdown);
    assert!(
        page.markdown.contains("Body paragraph."),
        "{}",
        page.markdown
    );
    assert!(
        page.title.contains("Page Title") || page.title.contains("Main Heading"),
        "{}",
        page.title
    );

    let calls = transport.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "https://example.com/a/b");
    assert_eq!(calls[1].0, "https://example.com/next");
    let expected = SocketAddr::new("93.184.216.34".parse::<IpAddr>().unwrap(), 443);
    assert_eq!(calls[0].1, vec![expected]);
    assert_eq!(calls[1].1, vec![expected]);
    assert_eq!(
        resolver.calls(),
        vec!["example.com".to_owned(), "example.com".to_owned()]
    );
}

#[tokio::test]
async fn fetch_refuses_redirects_to_refused_hosts_and_addresses() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::redirect("http://127.0.0.1/secret")]);
    let client = fetch_client(resolver.clone(), transport.clone());
    assert_eq!(
        client.fetch_html("https://example.com/start").await,
        Err(FetchError::RefusedAddress)
    );
    assert_eq!(transport.calls().len(), 1);

    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::redirect("http://localhost/secret")]);
    let client = fetch_client(resolver, transport.clone());
    assert_eq!(
        client.fetch_html("https://example.com/start").await,
        Err(FetchError::RefusedHost)
    );
    assert_eq!(transport.calls().len(), 1);

    let resolver = FakeResolver::new(&[
        ("example.com", &["93.184.216.34"]),
        ("internal.example", &["10.0.0.7"]),
    ]);
    let transport = FakeTransport::new(vec![FakeReply::redirect("https://internal.example/")]);
    let client = fetch_client(resolver, transport.clone());
    assert_eq!(
        client.fetch_html("https://example.com/start").await,
        Err(FetchError::RefusedAddress)
    );
    assert_eq!(transport.calls().len(), 1);
}

#[tokio::test]
async fn fetch_allows_five_redirects_and_refuses_the_sixth() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let mut replies: Vec<FakeReply> = (0..5)
        .map(|i| FakeReply::redirect(&format!("/r{}", i + 1)))
        .collect();
    replies.push(FakeReply::ok("<article><p>done</p></article>"));
    let transport = FakeTransport::new(replies);
    let client = fetch_client(resolver.clone(), transport.clone());
    let fetched = client
        .fetch_html("https://example.com/start")
        .await
        .expect("five redirects allowed");
    assert!(fetched.html.contains("done"));
    assert_eq!(fetched.url, "https://example.com/r5");
    assert_eq!(transport.calls().len(), 6);
    assert_eq!(transport.calls()[5].0, "https://example.com/r5");

    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let replies: Vec<FakeReply> = (0..6)
        .map(|i| FakeReply::redirect(&format!("/r{}", i + 1)))
        .collect();
    let transport = FakeTransport::new(replies);
    let client = fetch_client(resolver, transport.clone());
    assert_eq!(
        client.fetch_html("https://example.com/start").await,
        Err(FetchError::TooManyRedirects)
    );
    assert_eq!(transport.calls().len(), 6);
}

#[tokio::test]
async fn fetch_refuses_oversized_bodies() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::Response {
        status: 200,
        location: None,
        content_type: None,
        body: vec![b'a'; FETCH_MAX_BYTES + 1],
    }]);
    let client = fetch_client(resolver, transport.clone());
    assert_eq!(
        client.fetch_html("https://example.com/big").await,
        Err(FetchError::TooLarge)
    );
    assert_eq!(transport.calls().len(), 1);
}

#[tokio::test]
async fn fetch_maps_non_2xx_statuses_and_transport_errors() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::Response {
        status: 404,
        location: None,
        content_type: None,
        body: Vec::new(),
    }]);
    let client = fetch_client(resolver, transport);
    assert_eq!(
        client.fetch_html("https://example.com/missing").await,
        Err(FetchError::HttpStatus(404))
    );

    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::Error(FetchError::Transport)]);
    let client = fetch_client(resolver, transport);
    assert_eq!(
        client.fetch_html("https://example.com/err").await,
        Err(FetchError::Transport)
    );
}

#[tokio::test(start_paused = true)]
async fn fetch_maps_the_total_deadline_to_timeout() {
    let resolver = FakeResolver::new(&[("example.com", &["93.184.216.34"])]);
    let transport = FakeTransport::new(vec![FakeReply::Hang]);
    let client = fetch_client(resolver, transport);
    assert_eq!(
        client.fetch_html("https://example.com/slow").await,
        Err(FetchError::Timeout)
    );
}

#[tokio::test]
async fn fetch_connects_to_a_public_ip_literal_without_resolving() {
    let resolver = FakeResolver::new(&[]);
    let transport = FakeTransport::new(vec![FakeReply::ok("<p>ip</p>")]);
    let client = fetch_client(resolver.clone(), transport.clone());
    let fetched = client
        .fetch_html("http://93.184.216.34:8080/x")
        .await
        .expect("public IP");
    assert_eq!(fetched.url, "http://93.184.216.34:8080/x");
    assert!(resolver.calls().is_empty());
    let calls = transport.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        vec![SocketAddr::new(
            "93.184.216.34".parse::<IpAddr>().unwrap(),
            8080
        )]
    );
}

#[tokio::test]
async fn fetch_tells_pages_text_and_other_files_apart() {
    let html =
        "<html><body><article><h1>Title</h1><p>Alpha <b>text</b>.</p></article></body></html>";
    let notes = "# Notes\n\n| a | b |\n|---|---|\n| <i>x</i> | 2 |\n";
    let code = "# not a heading\n```\n  <b>kept</b>\n```\n";
    let fenced = format!("````\n{code}````");
    // Each address, its type, its body, and what it reads as; none when it isn't text.
    type Case<'a> = (&'a str, Option<&'a str>, &'a [u8], Option<&'a str>);
    let cases: [Case; 12] = [
        (
            "page",
            Some("text/html; charset=utf-8"),
            html.as_bytes(),
            Some("Alpha **text**."),
        ),
        ("untyped", None, html.as_bytes(), Some("Alpha **text**.")),
        (
            "page.md",
            Some("TEXT/HTML"),
            html.as_bytes(),
            Some("Alpha **text**."),
        ),
        (
            "notes",
            Some("text/markdown"),
            notes.as_bytes(),
            Some(notes),
        ),
        (
            "notes.md?raw=1",
            Some("text/plain"),
            notes.as_bytes(),
            Some(notes),
        ),
        (
            "notes.markdown",
            Some("text/plain"),
            notes.as_bytes(),
            Some(notes),
        ),
        (
            "code.txt",
            Some("text/plain; charset=utf-8"),
            code.as_bytes(),
            Some(&fenced),
        ),
        (
            "data.json",
            Some("application/json"),
            b"{\"a\": 1}",
            Some("```\n{\"a\": 1}\n```"),
        ),
        (
            "feed",
            Some("application/atom+xml"),
            b"<feed/>\n",
            Some("```\n<feed/>\n```"),
        ),
        ("paper.pdf", Some("application/pdf"), b"%PDF-1.7 \xff", None),
        ("logo.svg", Some("image/svg+xml"), b"<svg/>", None),
        (
            "tool.md",
            Some("application/octet-stream"),
            b"\x7fELF",
            None,
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let (now, _at) = clock(NOW);
    let replies = cases
        .iter()
        .map(|(_, content_type, body, _)| match content_type {
            Some(content_type) => FakeReply::typed(content_type, body),
            None => FakeReply::ok(std::str::from_utf8(body).unwrap()),
        })
        .collect();
    let client = fetch_client(
        FakeResolver::new(&[("example.com", &["93.184.216.34"])]),
        FakeTransport::new(replies),
    );
    let a = anvil_search_fetch(
        &dir.path().join("search.db"),
        now,
        engines,
        Arc::new(client),
    )
    .await;
    for (path, _, _, reads) in cases {
        let url = format!("https://example.com/{path}");
        let urls = vec![url.clone()];
        let mut got = a.actors.search.send(Fetch { urls }).await.unwrap();
        match (got.remove(0).result, reads) {
            (Ok(page), Some(text)) if text.starts_with("Alpha") => {
                assert!(page.markdown.contains(text), "{path}: {}", page.markdown);
            }
            (Ok(page), Some(text)) => {
                assert_eq!(page.markdown, text, "{path}");
                assert_eq!(page.title, path.split('?').next().unwrap());
                assert_eq!(page.url, url);
            }
            (Err(error), None) => assert_eq!(error, FetchError::NotText, "{path}"),
            (got, reads) => panic!("{path}: {got:?}, not {reads:?}"),
        }
    }
}

/// The real transport, asked straight (the guard is the client's): it passes the type on, and leaves the body of a file
/// that isn't text unread, so a large one is told apart from a page that is too large.
#[tokio::test]
async fn the_transport_reads_the_type_and_skips_what_is_not_text() {
    use axum::{http::header::CONTENT_TYPE, routing::get as route};
    let big = || vec![b'x'; FETCH_MAX_BYTES + 1];
    let app = axum::Router::new()
        .route(
            "/note",
            route(|| async { ([(CONTENT_TYPE, "text/markdown")], "hi") }),
        )
        .route(
            "/pdf",
            route(move || async move { ([(CONTENT_TYPE, "application/pdf")], big()) }),
        )
        .route(
            "/text",
            route(move || async move { ([(CONTENT_TYPE, "text/plain")], big()) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let get = |path: &str| {
        ReqwestTransport.get(format!("http://{addr}{path}").parse().unwrap(), vec![addr])
    };
    let note = get("/note").await.unwrap();
    assert_eq!(note.content_type.as_deref(), Some("text/markdown"));
    assert_eq!(note.body, b"hi");
    let pdf = get("/pdf").await.unwrap();
    assert_eq!(pdf.content_type.as_deref(), Some("application/pdf"));
    assert!(pdf.body.is_empty());
    assert_eq!(get("/text").await, Err(FetchError::TooLarge));
}

struct MapFetcher {
    pages: HashMap<String, Result<FetchedHtml, FetchError>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl MapFetcher {
    fn new(
        pages: Vec<(&str, Result<FetchedHtml, FetchError>)>,
    ) -> (Arc<Self>, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let pages = pages
            .into_iter()
            .map(|(url, result)| (url.to_owned(), result))
            .collect();
        (
            Arc::new(Self {
                pages,
                calls: calls.clone(),
            }),
            calls,
        )
    }
}

impl Fetcher for MapFetcher {
    fn fetch_html(
        &self,
        url: String,
    ) -> Pin<Box<dyn Future<Output = Result<FetchedHtml, FetchError>> + Send>> {
        self.calls.lock().unwrap().push(url.clone());
        let result = self
            .pages
            .get(&url)
            .cloned()
            .unwrap_or(Err(FetchError::Transport));
        Box::pin(async move { result })
    }
}

#[tokio::test]
async fn actor_owns_search_and_fetch_with_per_url_markdown_results() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let url1 = "https://one.example/page";
    let url2 = "https://two.example/missing";
    let url3 = "https://three.example/js";
    let (fetcher, calls) = MapFetcher::new(vec![
        (
            url1,
            Ok(FetchedHtml {
                kind: ContentKind::Html,
                url: url1.to_owned(),
                html: "<html><head><title>First Page</title></head><body><article><h1>First</h1><p>Alpha text.</p></article></body></html>".to_owned(),
            }),
        ),
        (url2, Err(FetchError::RefusedHost)),
        (
            url3,
            Ok(FetchedHtml {
                kind: ContentKind::Html,
                url: url3.to_owned(),
                html: "<html><head><title>Third Page</title></head><body><div><p>Gamma</p></div><script>bad()</script></body></html>".to_owned(),
            }),
        ),
    ]);
    let (now, _at) = clock(NOW);
    let a = anvil_search_fetch(&dir.path().join("search.db"), now, engines, fetcher.clone()).await;

    // The same actor still answers Search.
    let searched = search(&a, "rust vec").await;
    assert_eq!(
        searched["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );

    let results = a
        .actors
        .search
        .send(Fetch {
            urls: vec![url1.to_owned(), url2.to_owned(), url3.to_owned()],
        })
        .await
        .expect("actor answered");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, url1);
    let first = results[0].result.as_ref().expect("markdown");
    assert!(first.markdown.contains("Alpha text."), "{}", first.markdown);
    assert!(!first.title.is_empty());
    assert_eq!(results[1].url, url2);
    assert_eq!(results[1].result, Err(FetchError::RefusedHost));
    assert_eq!(results[2].url, url3);
    let third = results[2].result.as_ref().expect("markdown");
    assert!(third.markdown.contains("Gamma"), "{}", third.markdown);
    assert!(!third.markdown.contains("bad()"), "{}", third.markdown);

    let mut called = calls.lock().unwrap().clone();
    called.sort();
    let mut expected = vec![url1.to_owned(), url2.to_owned(), url3.to_owned()];
    expected.sort();
    assert_eq!(called, expected);
}

#[tokio::test]
async fn engine_and_bench_reason_are_rust_enums_with_name_as_str_parse() {
    for engine in Engine::ALL {
        assert_eq!(Engine::parse(engine.as_str()), Some(engine));
        assert!(!engine.name().is_empty());
    }
    for reason in BenchReason::ALL {
        assert_eq!(BenchReason::parse(reason.as_str()), Some(reason));
        assert!(!reason.name().is_empty());
    }
    assert_eq!(Engine::parse("google"), None);
    assert_eq!(
        BenchReason::parse("unreachable"),
        Some(BenchReason::Unreachable)
    );
    assert_eq!(BenchReason::parse("ban"), None);
}

#[tokio::test]
async fn a_crashed_engine_task_is_unreachable_while_others_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| match engine {
        Engine::Bing => panic!("engine task crashed"),
        _ => answered(engine),
    });
    let (a, _at) = server(&dir, engines).await;
    let r = search(&a, "rust vec").await;
    assert_eq!(
        r["answered"],
        json!(["ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    assert_eq!(
        r["benched"],
        json!([{ "engine": "ENGINE_BING", "reason": "BENCH_REASON_UNREACHABLE", "retrySeconds": 60 }])
    );
    assert_eq!(list(&r, "results").len(), 2);
}

async fn fetch(a: &Anvil, url: &str) -> Value {
    a.call("SearchService/Fetch", json!({ "url": url })).await
}

#[tokio::test]
async fn fetch_rpc_answers_each_failure_with_its_reason() {
    let cases = [
        (FetchError::InvalidUrl, "INVALID_URL", "invalid URL"),
        (
            FetchError::UnsupportedScheme,
            "UNSUPPORTED_SCHEME",
            "only http and https are supported",
        ),
        (
            FetchError::RefusedHost,
            "REFUSED_HOST",
            "this host is refused",
        ),
        (
            FetchError::RefusedAddress,
            "REFUSED_ADDRESS",
            "this address is refused",
        ),
        (
            FetchError::ResolveFailed,
            "RESOLVE_FAILED",
            "the host could not be resolved",
        ),
        (
            FetchError::TooManyRedirects,
            "TOO_MANY_REDIRECTS",
            "too many redirects",
        ),
        (FetchError::Timeout, "TIMEOUT", "the fetch timed out"),
        (FetchError::TooLarge, "TOO_LARGE", "the page is too large"),
        (FetchError::NotText, "NOT_TEXT", "this file isn't text"),
        (FetchError::HttpStatus(404), "HTTP_STATUS", "HTTP 404"),
        (FetchError::Transport, "TRANSPORT", "the request failed"),
    ];
    let failure = |reason: &str, message: &str| json!({ "failure": { "reason": format!("FETCH_FAILURE_REASON_{reason}"), "message": message } });
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let (now, _at) = clock(NOW);
    let url = |reason: &str| format!("https://example.com/{reason}");
    let pages = cases
        .iter()
        .map(|(error, reason, _)| (url(reason), Err(error.clone())));
    let fetcher = Arc::new(MapFetcher {
        pages: pages.collect(),
        calls: Arc::default(),
    });
    let a = anvil_search_fetch(
        &dir.path().join("a.db"),
        now.clone(),
        engines.clone(),
        fetcher,
    )
    .await;
    for (_, reason, message) in &cases {
        assert_eq!(fetch(&a, &url(reason)).await, failure(reason, message));
    }

    // The same guard as Pair's: this Mac, its network, and a name that leads there, none of them asked.
    let transport = FakeTransport::new(vec![]);
    let resolver = FakeResolver::new(&[("rebind.example", &["127.0.0.1"])]);
    let client = Arc::new(fetch_client(resolver, transport.clone()));
    let a = anvil_search_fetch(&dir.path().join("b.db"), now, engines, client).await;
    for (url, reason, message) in [
        (
            "http://127.0.0.1:7878/",
            "REFUSED_ADDRESS",
            "this address is refused",
        ),
        (
            "http://192.168.1.1/",
            "REFUSED_ADDRESS",
            "this address is refused",
        ),
        (
            "http://rebind.example/",
            "REFUSED_ADDRESS",
            "this address is refused",
        ),
        (
            "http://localhost:7878/",
            "REFUSED_HOST",
            "this host is refused",
        ),
        ("http://nas.local/", "REFUSED_HOST", "this host is refused"),
    ] {
        assert_eq!(fetch(&a, url).await, failure(reason, message), "{url}");
    }
    assert!(transport.calls().is_empty());
}

#[tokio::test]
async fn fetch_rpc_renders_outside_links_and_loads_no_pictures() {
    let body = r##"<html><head><title>The Guide</title></head><body><article><h1>Guide</h1>
        <p>See <a href="next">next</a>, <a href="#part">part</a> and <a href="https://other.example/x">other</a>.</p>
        <p><img src="/shot.png" alt="Shot"></p></article></body></html>"##;
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let (now, _at) = clock(NOW);
    let client = fetch_client(
        FakeResolver::new(&[("site.example", &["93.184.216.34"])]),
        FakeTransport::new(vec![
            FakeReply::redirect("/docs/guide"),
            FakeReply::typed("text/html", body.as_bytes()),
        ]),
    );
    let a = anvil_search_fetch(&dir.path().join("a.db"), now, engines, Arc::new(client)).await;
    let got = fetch(&a, "https://site.example/start").await;
    let page = &got["page"];
    assert_eq!(page["url"], "https://site.example/docs/guide");
    assert_eq!(page["title"], "The Guide");
    assert!(
        page["markdown"]
            .as_str()
            .unwrap()
            .contains("[other](https://other.example/x)"),
        "{page}"
    );
    assert_eq!(page.get("thin"), None, "{page}");
    let html = page["html"].as_str().unwrap();
    for to in [
        "https://site.example/docs/next",
        "https://site.example/docs/guide#part",
        "https://other.example/x",
        "https://site.example/shot.png",
    ] {
        assert!(
            html.contains(&format!("<a href=\"{to}\" target=\"_blank\"")),
            "{to}: {html}"
        );
    }
    assert!(!html.contains("<img"), "{html}");
}

struct GatedFetcher {
    barrier: Arc<tokio::sync::Barrier>,
}

impl Fetcher for GatedFetcher {
    fn fetch_html(
        &self,
        url: String,
    ) -> Pin<Box<dyn Future<Output = Result<FetchedHtml, FetchError>> + Send>> {
        let barrier = self.barrier.clone();
        Box::pin(async move {
            barrier.wait().await;
            Ok(FetchedHtml {
                kind: ContentKind::Html,
                html: format!("<html><body><article><p>{url}</p></article></body></html>"),
                url: url.clone(),
            })
        })
    }
}

#[tokio::test]
async fn actor_fetch_runs_urls_concurrently_and_preserves_order() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let (now, _at) = clock(NOW);
    let fetcher: Arc<dyn Fetcher> = Arc::new(GatedFetcher {
        barrier: Arc::new(tokio::sync::Barrier::new(2)),
    });
    let a = anvil_search_fetch(&dir.path().join("search.db"), now, engines, fetcher).await;
    let urls = vec![
        "https://one.example/".to_owned(),
        "https://two.example/".to_owned(),
    ];
    let results = tokio::time::timeout(
        Duration::from_secs(2),
        a.actors.search.send(Fetch { urls: urls.clone() }),
    )
    .await
    .expect("fetch must not wait for one url before starting the next")
    .expect("actor answered");
    assert_eq!(
        results.iter().map(|r| r.url.clone()).collect::<Vec<_>>(),
        urls
    );
    assert!(results.iter().all(|r| r.result.is_ok()));
}

#[tokio::test]
async fn search_and_fetch_work_with_no_settings_including_quiet_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (engines, _) = fake(|engine, _| answered(engine));
    let url = "https://one.example/page";
    let (fetcher, _) = MapFetcher::new(vec![(
        url,
        Ok(FetchedHtml {
            kind: ContentKind::Html,
            url: url.to_owned(),
            html: "<html><head><title>Quiet Page</title></head><body><article><p>Still readable.</p></article></body></html>".to_owned(),
        }),
    )]);
    let (now, _at) = clock(NOW);
    let a = anvil_search_fetch(&dir.path().join("search.db"), now, engines, fetcher.clone()).await;

    // No sign-in, watched repository, tracker or model configured.
    let (status, r) = call(
        &a.base,
        "SettingsService/SetMode",
        json!({ "mode": "MODE_QUIET" }),
    )
    .await;
    assert_eq!(status, 200, "{r}");

    let searched = search(&a, "rust vec").await;
    assert_eq!(
        searched["answered"],
        json!(["ENGINE_BING", "ENGINE_RIGHTDAO", "ENGINE_DUCKDUCKGO"])
    );
    let fetched = a
        .actors
        .search
        .send(Fetch {
            urls: vec![url.to_owned()],
        })
        .await
        .expect("actor answered");
    assert_eq!(fetched.len(), 1);
    assert!(
        fetched[0]
            .result
            .as_ref()
            .expect("markdown")
            .markdown
            .contains("Still readable.")
    );
}

fn result(url: &str, snippet: &str) -> SearchResult {
    SearchResult {
        title: "Title".into(),
        url: url.into(),
        snippet: snippet.into(),
        engines: vec![Engine::Bing],
    }
}

#[tokio::test]
async fn postsearch_enriches_stackexchange_result() {
    let url = "https://stackoverflow.com/questions/12345/how-to-borrow-a-vec-mutably";
    let (fetcher, calls) = MapFetcher::new(vec![(
        url,
        Ok(FetchedHtml {
            kind: ContentKind::Html,
            url: url.to_owned(),
            html: include_str!("../data/postsearch/stackexchange.html").to_owned(),
        }),
    )]);
    let mut results = vec![result(url, "old snippet")];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert!(
        results[0].snippet.contains("How to borrow a Vec mutably"),
        "{}",
        results[0].snippet
    );
    assert!(
        results[0].snippet.contains("split_at_mut"),
        "{}",
        results[0].snippet
    );
    assert_eq!(calls.lock().unwrap().clone(), vec![url.to_owned()]);
}

#[tokio::test]
async fn postsearch_enriches_docs_rs_result() {
    let url = "https://docs.rs/vec/1.75.0/vec/struct.Vec.html";
    let (fetcher, _) = MapFetcher::new(vec![(
        url,
        Ok(FetchedHtml {
            kind: ContentKind::Html,
            url: url.to_owned(),
            html: include_str!("../data/postsearch/docs_rs.html").to_owned(),
        }),
    )]);
    let mut results = vec![result(url, "old snippet")];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert!(
        results[0].snippet.contains("Struct Vec"),
        "{}",
        results[0].snippet
    );
    assert!(
        results[0].snippet.contains("1.75.0"),
        "{}",
        results[0].snippet
    );
    assert!(
        results[0].snippet.contains("growable array"),
        "{}",
        results[0].snippet
    );
}

#[tokio::test]
async fn postsearch_enriches_github_result() {
    let url = "https://github.com/octocat/hello";
    let (fetcher, _) = MapFetcher::new(vec![(
        url,
        Ok(FetchedHtml {
            kind: ContentKind::Html,
            url: url.to_owned(),
            html: include_str!("../data/postsearch/github.html").to_owned(),
        }),
    )]);
    let mut results = vec![result(url, "old snippet")];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert!(
        results[0].snippet.contains("Hello README"),
        "{}",
        results[0].snippet
    );
    assert!(
        results[0].snippet.contains("Hello world usage."),
        "{}",
        results[0].snippet
    );
}

#[tokio::test]
async fn postsearch_enriches_mdn_result() {
    let url = "https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/map";
    let (fetcher, _) = MapFetcher::new(vec![(
        url,
        Ok(FetchedHtml {
            kind: ContentKind::Html,
            url: url.to_owned(),
            html: include_str!("../data/postsearch/mdn.html").to_owned(),
        }),
    )]);
    let mut results = vec![result(url, "old snippet")];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert!(
        results[0].snippet.contains("Array.prototype.map()"),
        "{}",
        results[0].snippet
    );
    assert!(
        results[0]
            .snippet
            .contains("Creates a new array with the results."),
        "{}",
        results[0].snippet
    );
    assert!(
        results[0].snippet.contains("Returns the new array."),
        "{}",
        results[0].snippet
    );
}

#[tokio::test]
async fn postsearch_leaves_unmatched_and_failed_results_unchanged() {
    let (fetcher, calls) = MapFetcher::new(vec![]);
    let mut results = vec![result("https://example.com/page", "unchanged")];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert_eq!(results[0].snippet, "unchanged");
    assert!(calls.lock().unwrap().is_empty());

    let url = "https://stackoverflow.com/questions/12345/how-to-borrow-a-vec-mutably";
    let (fetcher, calls) = MapFetcher::new(vec![(url, Err(FetchError::Transport))]);
    let mut results = vec![result(url, "unchanged")];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert_eq!(results[0].snippet, "unchanged");
    assert_eq!(calls.lock().unwrap().clone(), vec![url.to_owned()]);
}

#[tokio::test]
async fn postsearch_uses_enricher_order_and_scans_only_the_first_eight_results() {
    let github = "https://github.com/octocat/hello";
    let stackexchange = "https://stackoverflow.com/questions/12345/how-to-borrow-a-vec-mutably";
    let (fetcher, _) = MapFetcher::new(vec![
        (
            github,
            Ok(FetchedHtml {
                kind: ContentKind::Html,
                url: github.to_owned(),
                html: include_str!("../data/postsearch/github.html").to_owned(),
            }),
        ),
        (
            stackexchange,
            Ok(FetchedHtml {
                kind: ContentKind::Html,
                url: stackexchange.to_owned(),
                html: include_str!("../data/postsearch/stackexchange.html").to_owned(),
            }),
        ),
    ]);
    let mut results = vec![
        result(github, "old github"),
        result(stackexchange, "old stackexchange"),
    ];
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert_eq!(
        results[0].snippet, "old github",
        "StackExchange is earlier in enricher order than GitHub"
    );
    assert!(results[1].snippet.contains("split_at_mut"));

    let (fetcher, calls) = MapFetcher::new(vec![(
        stackexchange,
        Ok(FetchedHtml {
            kind: ContentKind::Html,
            url: stackexchange.to_owned(),
            html: include_str!("../data/postsearch/stackexchange.html").to_owned(),
        }),
    )]);
    let mut results: Vec<SearchResult> = (0..8)
        .map(|i| result(&format!("https://example.com/{i}"), "old"))
        .collect();
    results.push(result(stackexchange, "old stackexchange"));
    postsearch::enrich(&mut results, fetcher.as_ref()).await;
    assert_eq!(results[8].snippet, "old stackexchange");
    assert!(calls.lock().unwrap().is_empty());
}
