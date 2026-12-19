//! metasearch2 postsearch enrichers (CC0-1.0, `src/engines/postsearch/`), ported to plain-text snippets for Anvil's
//! `SearchResult.snippet`: StackExchange, docs.rs, GitHub and MDN. They fetch through the same guarded `Fetcher`.

pub mod docs_rs;
pub mod github;
pub mod mdn;
pub mod stackexchange;

use anvil_core::search::SearchResult;

use crate::search::fetch::Fetcher;

/// Postsearch scans at most the first eight search results.
const SCAN_LIMIT: usize = 8;

type Predicate = fn(&str) -> bool;
type Parser = fn(&str) -> Option<String>;

/// Enricher order from metasearch2.
const ENRICHERS: [(Predicate, Parser); 4] = [
    (stackexchange::matches, stackexchange::parse),
    (docs_rs::matches, docs_rs::parse),
    (github::matches, github::parse),
    (mdn::matches, mdn::parse),
];

/// Enriches the first matching result among the first eight, in StackExchange, docs.rs, GitHub, MDN order, with the
/// site-specific main text. A failed fetch or an unparsable page leaves snippets unchanged.
pub async fn enrich(results: &mut [SearchResult], fetcher: &dyn Fetcher) {
    let scanned = results.len().min(SCAN_LIMIT);
    for (matches, parse) in ENRICHERS {
        let Some(index) = results[..scanned]
            .iter()
            .position(|result| matches(&result.url))
        else {
            continue;
        };
        let url = results[index].url.clone();
        let Ok(fetched) = fetcher.fetch_html(url).await else {
            continue;
        };
        let Some(text) = parse(&fetched.html) else {
            continue;
        };
        let text = text.trim();
        if !text.is_empty() {
            results[index].snippet = text.to_owned();
            return;
        }
    }
}

/// Collapses whitespace for plain-text snippets.
pub(super) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
