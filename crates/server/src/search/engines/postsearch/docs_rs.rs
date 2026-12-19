//! docs.rs postsearch, ported from metasearch2 0.2.4 (CC0-1.0), `docs_rs.rs`.

use scraper::{Html, Selector};

use super::collapse;

pub fn matches(url: &str) -> bool {
    url.starts_with("https://docs.rs/")
}

pub fn parse(body: &str) -> Option<String> {
    let dom = Html::parse_document(body);
    let selector = |css: &str| Selector::parse(css).expect("docs.rs selector");

    let version = collapse(
        &dom.select(&selector("h2 .version"))
            .next()?
            .text()
            .collect::<String>(),
    );
    let page_title = collapse(
        &dom.select(&selector("h1"))
            .next()?
            .text()
            .collect::<String>(),
    );
    let doc = dom
        .select(&selector(".docblock"))
        .next()
        .map(|el| el.text().collect::<String>())
        .unwrap_or_default();
    let item_decl = dom
        .select(&selector(".item-decl"))
        .next()
        .map(|el| el.text().collect::<String>())
        .unwrap_or_default();
    let content = collapse(&format!("{item_decl} {doc}"));
    if page_title.is_empty() || content.is_empty() {
        return None;
    }
    Some(format!("{page_title} ({version}): {content}"))
}
