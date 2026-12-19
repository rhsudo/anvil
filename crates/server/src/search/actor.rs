//! `SearchActor`: owns the short query cache, in-flight query coalescing and per-engine health, and fans engine
//! requests out off its loop as monitored tasks.

use std::collections::HashMap;
use std::sync::Arc;

use anvil_core::search::{
    BenchReason, Benched, Engine, ExtractedPage, RawResult, SearchResponse, SearchResult,
    extract_markdown, merge,
};

use crate::actors::AppError;
use crate::otp::{Ctx, Flow, GenServer, HandleCall, Reply, ReplyTo};
use crate::review::queue::Clock;
use crate::search::engines::{EngineSet, Outcome};
use crate::search::fetch::{FetchError, Fetcher};
use crate::{casts, requests};

/// How long a merged query response stays cached: matches the first backoff, so a query re-asked after a bench is not
/// hidden by the cache.
pub const CACHE_TTL_MS: i64 = 60_000;
/// The first bench lasts 60 s; each consecutive bench doubles the backoff.
pub const BACKOFF_BASE_MS: i64 = 60_000;
/// The bench backoff stops doubling at 30 minutes.
pub const BACKOFF_MAX_MS: i64 = 30 * 60_000;
/// The cache keeps at most this many queries; beyond it the oldest entry is evicted on insert.
pub const CACHE_MAX_ENTRIES: usize = 64;

/// A search query from a controller.
pub struct Search {
    pub query: String,
}

/// A guarded fetch request: one Markdown result per URL, each with its own error.
pub struct Fetch {
    pub urls: Vec<String>,
}

/// One URL's fetch result, in the request's input order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedUrl {
    pub url: String,
    pub result: Result<ExtractedPage, FetchError>,
}

#[derive(Clone, Copy)]
struct Bench {
    reason: BenchReason,
    until_ms: i64,
    streak: u32,
}

#[derive(Clone)]
struct CachedBench {
    engine: Engine,
    reason: BenchReason,
    until_ms: i64,
}

#[derive(Clone)]
struct CachedResponse {
    at_ms: i64,
    results: Vec<SearchResult>,
    answered: Vec<Engine>,
    benched: Vec<CachedBench>,
}

struct Pending {
    replies: Vec<ReplyTo<Result<SearchResponse, AppError>>>,
    skipped: Vec<CachedBench>,
    answers: Vec<(Engine, Outcome)>,
    remaining: usize,
}

pub struct SearchActor {
    engines: Arc<dyn EngineSet>,
    fetcher: Arc<dyn Fetcher>,
    now: Clock,
    health: HashMap<Engine, Bench>,
    cache: HashMap<String, CachedResponse>,
    pending: HashMap<String, Pending>,
}

pub enum Info {
    EngineDone {
        query: String,
        engine: Engine,
        outcome: Outcome,
    },
}

pub mod search {
    use super::*;
    requests!(SearchActor, Call {
        Search => Result<SearchResponse, AppError>, timeout = crate::otp::INFINITY;
        Fetch => Vec<FetchedUrl>, timeout = crate::otp::INFINITY;
    });
    casts!(SearchActor, Cast {});
}

impl GenServer for SearchActor {
    type Args = (Arc<dyn EngineSet>, Arc<dyn Fetcher>, Clock);
    type Call = search::Call;
    type Cast = search::Cast;
    type Info = Info;

    async fn init((engines, fetcher, now): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self {
            engines,
            fetcher,
            now,
            health: HashMap::new(),
            cache: HashMap::new(),
            pending: HashMap::new(),
        })
    }

    async fn handle_info(&mut self, msg: Info, _: &Ctx<Self>) -> Flow {
        let Info::EngineDone {
            query,
            engine,
            outcome,
        } = msg;
        let Some(pending) = self.pending.get_mut(&query) else {
            return Flow::Continue;
        };
        pending.answers.push((engine, outcome));
        pending.remaining -= 1;
        if pending.remaining > 0 {
            return Flow::Continue;
        }
        let pending = self
            .pending
            .remove(&query)
            .expect("the pending query just finished");
        let now = (self.now)();
        let mut by_engine: HashMap<Engine, Outcome> = pending.answers.into_iter().collect();
        let mut answered = Vec::new();
        let mut inputs: Vec<(Engine, Vec<RawResult>)> = Vec::new();
        let mut benched = pending.skipped;
        for engine in Engine::ALL {
            let Some(outcome) = by_engine.remove(&engine) else {
                continue;
            };
            match outcome {
                Outcome::Answered(rows) => {
                    self.health.remove(&engine);
                    answered.push(engine);
                    if !rows.is_empty() {
                        inputs.push((engine, rows));
                    }
                }
                Outcome::Benched(reason) => {
                    let streak = self
                        .health
                        .get(&engine)
                        .map_or(1, |b| b.streak.saturating_add(1));
                    let until_ms = now + backoff_ms(streak);
                    self.health.insert(
                        engine,
                        Bench {
                            reason,
                            until_ms,
                            streak,
                        },
                    );
                    benched.push(CachedBench {
                        engine,
                        reason,
                        until_ms,
                    });
                }
            }
        }
        benched.sort_by_key(|b| engine_position(b.engine));
        let cached = CachedResponse {
            at_ms: now,
            results: merge(inputs),
            answered,
            benched,
        };
        let response = response_from(&cached, now);
        self.cache
            .retain(|_, entry| now - entry.at_ms < CACHE_TTL_MS);
        if self.cache.len() >= CACHE_MAX_ENTRIES
            && let Some(oldest) = self
                .cache
                .iter()
                .min_by(|a, b| a.1.at_ms.cmp(&b.1.at_ms).then_with(|| a.0.cmp(b.0)))
                .map(|(query, _)| query.clone())
        {
            self.cache.remove(&oldest);
        }
        self.cache.insert(query, cached);
        for reply in pending.replies {
            reply.reply(Ok(response.clone()));
        }
        Flow::Continue
    }
}

impl HandleCall<Search> for SearchActor {
    async fn handle_call(&mut self, msg: Search, me: &Ctx<Self>) -> Reply<Self, Search> {
        let query = msg.query.trim().to_owned();
        if query.is_empty() {
            return Reply::now(Err(AppError::Invalid("Type a search query.".into())));
        }
        let now = (self.now)();
        if let Some(cached) = self.cache.get(&query) {
            if now - cached.at_ms < CACHE_TTL_MS {
                return Reply::now(Ok(response_from(cached, now)));
            }
            self.cache.remove(&query);
        }
        if self.pending.contains_key(&query) {
            return Reply::hold(move |s: &mut Self, from| {
                if let Some(pending) = s.pending.get_mut(&query) {
                    pending.replies.push(from);
                }
            });
        }

        let mut skipped = Vec::new();
        let mut active = Vec::new();
        for engine in Engine::ALL {
            match self.health.get(&engine) {
                Some(bench) if bench.until_ms > now => skipped.push(CachedBench {
                    engine,
                    reason: bench.reason,
                    until_ms: bench.until_ms,
                }),
                _ => active.push(engine),
            }
        }
        if active.is_empty() {
            let response = SearchResponse {
                results: Vec::new(),
                answered: Vec::new(),
                benched: skipped
                    .into_iter()
                    .map(|b| Benched {
                        engine: b.engine,
                        reason: b.reason,
                        retry_seconds: retry_seconds(b.until_ms, now),
                    })
                    .collect(),
            };
            return Reply::now(Ok(response));
        }

        let remaining = active.len();
        self.pending.insert(
            query.clone(),
            Pending {
                replies: Vec::new(),
                skipped,
                answers: Vec::new(),
                remaining,
            },
        );
        for engine in active {
            let engines = self.engines.clone();
            let task_query = query.clone();
            let task = tokio::spawn(async move { engines.search(engine, task_query).await });
            let query = query.clone();
            me.monitor(task, move |got| Info::EngineDone {
                query,
                engine,
                outcome: match got {
                    Ok(outcome) => outcome,
                    Err(_) => Outcome::Benched(BenchReason::Unreachable),
                },
            });
        }
        Reply::hold(move |s: &mut Self, from| {
            if let Some(pending) = s.pending.get_mut(&query) {
                pending.replies.push(from);
            }
        })
    }
}

impl HandleCall<Fetch> for SearchActor {
    async fn handle_call(&mut self, msg: Fetch, _: &Ctx<Self>) -> Reply<Self, Fetch> {
        let fetcher = self.fetcher.clone();
        let urls = msg.urls;
        Reply::off(async move {
            let fetches = urls.into_iter().map(|url| {
                let fetcher = fetcher.clone();
                async move {
                    let result = match fetcher.fetch_html(url.clone()).await {
                        Ok(fetched) => Ok(extract_markdown(&fetched.html, &fetched.url)),
                        Err(error) => Err(error),
                    };
                    FetchedUrl { url, result }
                }
            });
            futures::future::join_all(fetches).await
        })
    }
}

fn response_from(cached: &CachedResponse, now: i64) -> SearchResponse {
    SearchResponse {
        results: cached.results.clone(),
        answered: cached.answered.clone(),
        benched: cached
            .benched
            .iter()
            .map(|b| Benched {
                engine: b.engine,
                reason: b.reason,
                retry_seconds: retry_seconds(b.until_ms, now),
            })
            .collect(),
    }
}

fn retry_seconds(until_ms: i64, now: i64) -> u64 {
    let remaining = (until_ms - now).max(0);
    ((remaining + 999) / 1000) as u64
}

fn backoff_ms(streak: u32) -> i64 {
    let mut backoff = BACKOFF_BASE_MS;
    for _ in 1..streak {
        backoff = (backoff * 2).min(BACKOFF_MAX_MS);
        if backoff == BACKOFF_MAX_MS {
            break;
        }
    }
    backoff.min(BACKOFF_MAX_MS)
}

fn engine_position(engine: Engine) -> usize {
    Engine::ALL
        .iter()
        .position(|e| *e == engine)
        .unwrap_or(usize::MAX)
}
