//! MDN postsearch, ported from metasearch2 0.2.4 (CC0-1.0), `mdn.rs`.

use scraper::{Html, Selector};

use super::collapse;

pub fn matches(url: &str) -> bool {
    url.starts_with("https://developer.mozilla.org/en-US/docs/Web")
}

pub fn parse(body: &str) -> Option<String> {
    let dom = Html::parse_document(body);
    let selector = |css: &str| Selector::parse(css).expect("mdn selector");

    let title = collapse(
        &dom.select(&selector("header > h1"))
            .next()?
            .text()
            .collect::<String>(),
    );
    let sections: Vec<String> = dom
        .select(&selector(".section-content"))
        .map(|el| collapse(&el.text().collect::<String>()))
        .filter(|section| !section.is_empty())
        .collect();
    if title.is_empty() || sections.is_empty() {
        return None;
    }
    Some(format!("{title}: {}", sections.join(" ")))
}
