//! GitHub postsearch, ported from metasearch2 0.2.4 (CC0-1.0), `github.rs`.

use std::sync::LazyLock;

use regex::Regex;
use scraper::{Html, Selector};
use serde_json::Value;

use super::collapse;

static URL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/[\w-]+/[\w.-]+$").expect("github URL regex")
});

pub fn matches(url: &str) -> bool {
    URL_PATTERN.is_match(url)
}

pub fn parse(body: &str) -> Option<String> {
    let dom = Html::parse_document(body);
    let selector = |css: &str| Selector::parse(css).expect("github selector");

    let link = dom
        .select(&selector(
            "main #repository-container-header strong[itemprop='name'] > a",
        ))
        .next()?;
    let _repo_href = link.value().attr("href")?;
    let repo_name = collapse(&link.text().collect::<String>());

    let script = dom
        .select(&selector(
            "script[data-target='react-partial.embeddedData']",
        ))
        .next_back()?
        .inner_html();
    let embedded: Value = serde_json::from_str(&script).ok()?;
    let rich_text = embedded
        .get("props")?
        .get("initialPayload")?
        .get("overview")?
        .get("overviewFiles")?
        .as_array()?
        .first()?
        .get("richText")?
        .as_str()?;

    let fragment = Html::parse_fragment(rich_text);
    let heading = fragment
        .select(&selector("h1"))
        .next()
        .map(|el| collapse(&el.text().collect::<String>()))
        .filter(|title| !title.is_empty());
    let title = heading.clone().unwrap_or(repo_name);
    let full = collapse(&fragment.root_element().text().collect::<String>());
    let body_text = match &heading {
        Some(heading) => full
            .strip_prefix(heading.as_str())
            .map(str::trim_start)
            .unwrap_or(&full)
            .to_owned(),
        None => full,
    };
    if title.is_empty() && body_text.is_empty() {
        return None;
    }
    match (title.is_empty(), body_text.is_empty()) {
        (true, false) => Some(body_text),
        (false, true) => Some(title),
        _ => Some(format!("{title}: {body_text}")),
    }
}
