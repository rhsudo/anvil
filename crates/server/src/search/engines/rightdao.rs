//! RightDao search: request recipe and parsing ported from metasearch2 0.2.4 (CC0-1.0), `rightdao.rs`.

use anvil_core::search::{RawResult, normalize_url};
use scraper::{Html, Selector};
use url::Url;

pub fn request_url(query: &str) -> Url {
    let mut url = Url::parse("https://rightdao.com/search").expect("rightdao search URL");
    url.query_pairs_mut().append_pair("q", query);
    url
}

pub fn parse(body: &str) -> Vec<RawResult> {
    let dom = Html::parse_document(body);
    let item_selector = Selector::parse("div.item").expect("rightdao item selector");
    let title_selector = Selector::parse("div.title").expect("rightdao title selector");
    let href_selector = Selector::parse("a[href]").expect("rightdao href selector");
    let description_selector =
        Selector::parse("div.description").expect("rightdao description selector");

    let mut results = Vec::new();
    for item in dom.select(&item_selector) {
        let title = item
            .select(&title_selector)
            .next()
            .map(|el| el.text().collect::<String>())
            .unwrap_or_default();
        let href = item
            .select(&href_selector)
            .next()
            .and_then(|a| a.value().attr("href"))
            .unwrap_or_default();
        let description = item
            .select(&description_selector)
            .next()
            .map(|el| el.text().collect::<String>())
            .unwrap_or_default();

        if title.is_empty() && description.is_empty() {
            continue;
        }
        if description.is_empty() {
            continue;
        }
        let Some(url) = normalize_url(href) else {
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
