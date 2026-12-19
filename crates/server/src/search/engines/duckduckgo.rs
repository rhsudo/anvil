//! DuckDuckGo's plain HTML endpoint: our own request and parser (no server-side code ported).

use anvil_core::search::{RawResult, normalize_url};
use scraper::{Html, Selector};
use url::Url;

pub fn request_url(query: &str) -> Url {
    let mut url = Url::parse("https://html.duckduckgo.com/html/").expect("duckduckgo search URL");
    url.query_pairs_mut().append_pair("q", query);
    url
}

pub fn parse(body: &str) -> Vec<RawResult> {
    let dom = Html::parse_document(body);
    let result_selector = Selector::parse("div.result").expect("duckduckgo result selector");
    let title_selector = Selector::parse("a.result__a").expect("duckduckgo title selector");
    let snippet_selector =
        Selector::parse(".result__snippet").expect("duckduckgo snippet selector");

    let mut results = Vec::new();
    for result in dom.select(&result_selector) {
        let Some(link) = result.select(&title_selector).next() else {
            continue;
        };
        let title = link.text().collect::<String>();
        let href = link.value().attr("href").unwrap_or_default();
        let snippet = result
            .select(&snippet_selector)
            .next()
            .map(|el| el.text().collect::<String>())
            .unwrap_or_default();
        if title.is_empty() || snippet.is_empty() {
            continue;
        }
        let Some(target) = resolve_href(href) else {
            continue;
        };
        let Some(url) = normalize_url(&target) else {
            continue;
        };
        results.push(RawResult {
            title,
            url,
            snippet,
        });
    }
    results
}

/// Resolves a direct http(s) link or DuckDuckGo's `//duckduckgo.com/l/?uddg=<target>` redirect.
fn resolve_href(href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    let full = if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else if href.starts_with('/') {
        format!("https://duckduckgo.com{href}")
    } else if href.starts_with("http://") || href.starts_with("https://") {
        href.to_owned()
    } else {
        return None;
    };
    let parsed = Url::parse(&full).ok()?;
    let is_redirect = parsed
        .host_str()
        .is_some_and(|host| host == "duckduckgo.com" || host.ends_with(".duckduckgo.com"))
        && parsed.path().starts_with("/l/");
    if is_redirect {
        return parsed
            .query_pairs()
            .find(|(key, _)| key == "uddg")
            .map(|(_, value)| value.into_owned());
    }
    Some(full)
}
