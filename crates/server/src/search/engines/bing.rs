//! Bing search: request recipe, redirect cleaning and parsing ported from metasearch2 0.2.4 (CC0-1.0), `bing.rs`.

use anvil_core::search::{RawResult, normalize_url};
use base64::Engine as _;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub fn request_url(query: &str) -> Url {
    let mut url = Url::parse("https://www.bing.com/search").expect("bing search URL");
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("filters", "rcrse:\"1\"");
    url
}

pub fn parse(body: &str) -> Vec<RawResult> {
    let dom = Html::parse_document(body);
    let result_selector = Selector::parse("#b_results > li.b_algo").expect("bing result selector");
    let title_selector = Selector::parse(".b_algo h2 > a").expect("bing title selector");
    let href_selector = Selector::parse("a[href]").expect("bing href selector");
    let description_selector = Selector::parse(".b_caption > p, p.b_algoSlug, .b_caption .ipText")
        .expect("bing description selector");

    let mut results = Vec::new();
    for result in dom.select(&result_selector) {
        let title = result
            .select(&title_selector)
            .next()
            .map(|el| el.text().collect::<String>())
            .unwrap_or_default();
        let href = result
            .select(&href_selector)
            .next()
            .and_then(|a| a.value().attr("href"))
            .unwrap_or_default();
        let description = result
            .select(&description_selector)
            .next()
            .map(description_text)
            .unwrap_or_default();

        if title.is_empty() && description.is_empty() {
            continue;
        }
        if description.is_empty() {
            continue;
        }
        let Some(url) = normalize_url(&clean_url(href)) else {
            continue;
        };
        results.push(RawResult {
            title,
            url,
            snippet: description,
        });
    }
    results
}

fn description_text(container: ElementRef) -> String {
    let mut description = String::new();
    for child in container.children() {
        if matches!(child.value(), scraper::Node::Text(_)) {
            if let scraper::Node::Text(text) = child.value() {
                description.push_str(&text.text);
            }
        } else if let Some(el) = ElementRef::wrap(child)
            && !el
                .value()
                .has_class("algoSlug_icon", scraper::CaseSensitivity::CaseSensitive)
        {
            description.push_str(&el.text().collect::<String>());
        }
    }
    description
}

/// Decodes Bing's `https://www.bing.com/ck/a?...&u=a1<base64>` tracking URLs (URL-safe base64, no padding).
fn clean_url(url: &str) -> String {
    if url.starts_with("https://www.bing.com/ck/a?")
        && let Ok(parsed) = Url::parse(url)
        && let Some((_, u)) = parsed.query_pairs().find(|(key, _)| key == "u")
        && let Some(encoded) = u.strip_prefix("a1")
        && let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded)
    {
        return String::from_utf8_lossy(&bytes).into_owned();
    }
    url.to_owned()
}
