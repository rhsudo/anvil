//! Engine adapters: plain HTTP requests, response classification and parsing.
//!
//! Bing and RightDao's request recipes and parsers (including Bing's redirect cleaning) are ported from metasearch2
//! 0.2.4 (CC0-1.0, mat-1, https://github.com/mat-1/metasearch2): `src/engines/search/bing.rs` and
//! `src/engines/search/rightdao.rs`. DuckDuckGo is our own plain HTML request. The probe contract (explicit headers,
//! 3 s per-engine gap, 15 s timeout, challenge markers before status) is recorded in `docs/search-engines.md`.

pub mod bing;
pub mod duckduckgo;
pub mod postsearch;
pub mod rightdao;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anvil_core::search::{BenchReason, Engine, RawResult};
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE, HeaderMap, HeaderValue, USER_AGENT,
};
use tokio::sync::{mpsc, oneshot};
use url::Url;

pub const USER_AGENT_VALUE: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:159.0) Gecko/20100101 Firefox/159.0";
pub const ACCEPT_VALUE: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
pub const ACCEPT_LANGUAGE_VALUE: &str = "en-US,en;q=0.5";
pub const ACCEPT_ENCODING_VALUE: &str = "gzip, deflate, br, zstd";

/// The minimum gap between requests to the same engine (Group 2's pacing contract).
pub const ENGINE_GAP_MS: u64 = 3000;
/// The request timeout (the probe's contract).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Challenge markers, checked before the status code, in the body or the final redirect URL.
pub const CAPTCHA_MARKERS: &[&str] = &[
    "captcha",
    "unusual traffic",
    "verify you are human",
    "verification required",
    "anubis",
    "challenge-platform",
    "cf-chl",
    "checking your browser",
    "verifying your request",
    "please wait while we verify",
    "wait a moment",
    "aggressive bot activity",
];

/// The probe's exact explicit default headers.
pub fn headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
    headers.insert(ACCEPT, HeaderValue::from_static(ACCEPT_VALUE));
    headers.insert(
        ACCEPT_LANGUAGE,
        HeaderValue::from_static(ACCEPT_LANGUAGE_VALUE),
    );
    headers.insert(
        ACCEPT_ENCODING,
        HeaderValue::from_static(ACCEPT_ENCODING_VALUE),
    );
    headers
}

/// One engine's outcome for a query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The engine answered (possibly with no results).
    Answered(Vec<RawResult>),
    /// The engine was refused, challenged or rate-limited.
    Benched(BenchReason),
}

/// What an HTTP request gave back, or a transport failure (reported as unreachable so one engine never fails a query).
pub enum Reply {
    Response {
        status: u16,
        final_url: String,
        body: String,
    },
    TransportError,
}

/// Classifies one reply: a final URL matching a challenge marker always wins; on non-2xx statuses a matching body
/// marker wins over the status (429 is rate-limited, other non-2xx including 403/503 are refused); 2xx goes through
/// the engine parser. A body marker on a 2xx page counts as a challenge only when the parser finds no results: all
/// three engines echo the query in their results page, so a query containing a marker word must not bench engines
/// that answered.
pub fn classify(reply: Reply, parse: impl FnOnce(&str) -> Vec<RawResult>) -> Outcome {
    let Reply::Response {
        status,
        final_url,
        body,
    } = reply
    else {
        return Outcome::Benched(BenchReason::Unreachable);
    };
    let lower_url = final_url.to_lowercase();
    if CAPTCHA_MARKERS.iter().any(|mark| lower_url.contains(mark)) {
        return Outcome::Benched(BenchReason::Captcha);
    }
    let lower_body = body.to_lowercase();
    let body_marker = CAPTCHA_MARKERS.iter().any(|mark| lower_body.contains(mark));

    if !(200..300).contains(&status) {
        if body_marker {
            return Outcome::Benched(BenchReason::Captcha);
        }
        if status == 429 {
            return Outcome::Benched(BenchReason::RateLimited);
        }
        return Outcome::Benched(BenchReason::Refused);
    }

    let results = parse(&body);
    if body_marker && results.is_empty() {
        return Outcome::Benched(BenchReason::Captcha);
    }
    Outcome::Answered(results)
}

pub fn request_url(engine: Engine, query: &str) -> Url {
    match engine {
        Engine::Bing => bing::request_url(query),
        Engine::RightDao => rightdao::request_url(query),
        Engine::DuckDuckGo => duckduckgo::request_url(query),
    }
}

pub fn parse(engine: Engine, body: &str) -> Vec<RawResult> {
    match engine {
        Engine::Bing => bing::parse(body),
        Engine::RightDao => rightdao::parse(body),
        Engine::DuckDuckGo => duckduckgo::parse(body),
    }
}

async fn run_engine(client: &reqwest::Client, engine: Engine, query: &str) -> Outcome {
    let reply = match client.get(request_url(engine, query)).send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let final_url = response.url().to_string();
            match response.text().await {
                Ok(body) => Reply::Response {
                    status,
                    final_url,
                    body,
                },
                Err(_) => Reply::TransportError,
            }
        }
        Err(_) => Reply::TransportError,
    };
    classify(reply, |body| parse(engine, body))
}

/// The set of engines a search actor asks. `Arc<dyn EngineSet>` is cloneable; tests inject fakes and never touch
/// the network.
pub trait EngineSet: Send + Sync + 'static {
    fn search(
        &self,
        engine: Engine,
        query: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send>>;
}

type RequestFn =
    dyn Fn(Engine, String) -> Pin<Box<dyn Future<Output = Outcome> + Send>> + Send + Sync;

struct Job {
    query: String,
    reply: oneshot::Sender<Outcome>,
}

/// The real engine set: one pacer worker per engine, so requests to the same engine stay at least
/// `ENGINE_GAP_MS` apart while different engines run concurrently.
pub struct HttpEngines {
    workers: HashMap<Engine, mpsc::UnboundedSender<Job>>,
}

impl HttpEngines {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .default_headers(headers())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .expect("build the search HTTP client");
        Self::paced(
            Duration::from_millis(ENGINE_GAP_MS),
            move |engine, query| {
                let client = client.clone();
                Box::pin(async move { run_engine(&client, engine, &query).await })
            },
        )
    }

    /// One pacer worker per engine over `request` (tests inject a fake transport): requests to the same engine
    /// start at least `gap` apart while different engines run concurrently.
    pub fn paced<F>(gap: Duration, request: F) -> Self
    where
        F: Fn(Engine, String) -> Pin<Box<dyn Future<Output = Outcome> + Send>>
            + Send
            + Sync
            + 'static,
    {
        let request: Arc<RequestFn> = Arc::new(request);
        let mut workers = HashMap::new();
        for engine in Engine::ALL {
            let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
            let request = request.clone();
            tokio::spawn(async move {
                let mut last_request: Option<tokio::time::Instant> = None;
                while let Some(job) = rx.recv().await {
                    if let Some(last) = last_request
                        && let Some(wait) = gap.checked_sub(last.elapsed())
                    {
                        tokio::time::sleep(wait).await;
                    }
                    last_request = Some(tokio::time::Instant::now());
                    let outcome = request(engine, job.query).await;
                    let _ = job.reply.send(outcome);
                }
            });
            workers.insert(engine, tx);
        }
        Self { workers }
    }
}

impl Default for HttpEngines {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineSet for HttpEngines {
    fn search(
        &self,
        engine: Engine,
        query: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        let worker = self.workers.get(&engine).cloned();
        Box::pin(async move {
            let Some(worker) = worker else {
                return Outcome::Benched(BenchReason::Unreachable);
            };
            let (reply, rx) = oneshot::channel();
            if worker.send(Job { query, reply }).is_err() {
                return Outcome::Benched(BenchReason::Unreachable);
            }
            rx.await
                .unwrap_or(Outcome::Benched(BenchReason::Unreachable))
        })
    }
}
