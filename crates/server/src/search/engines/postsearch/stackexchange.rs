//! StackExchange postsearch, ported from metasearch2 0.2.4 (CC0-1.0), `stackexchange.rs`.

use std::sync::LazyLock;

use regex::Regex;
use scraper::{Html, Selector};

use super::collapse;

static URL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^https://(stackoverflow\.com|serverfault\.com|superuser\.com|\w{1,}\.stackexchange\.com)/questions/\d+",
    )
    .expect("stackexchange URL regex")
});

pub fn matches(url: &str) -> bool {
    URL_PATTERN.is_match(url)
}

pub fn parse(body: &str) -> Option<String> {
    let dom = Html::parse_document(body);
    let selector = |css: &str| Selector::parse(css).expect("stackexchange selector");

    let title = collapse(
        &dom.select(&selector("h1"))
            .next()?
            .text()
            .collect::<String>(),
    );
    let _canonical = dom
        .select(&selector("link[rel=canonical]"))
        .next()?
        .value()
        .attr("href")?;
    let _question_href = dom
        .select(&selector(".question-hyperlink"))
        .next()?
        .value()
        .attr("href")?;
    let answer = dom.select(&selector("div.answer.accepted-answer")).next()?;
    let _answer_id = answer.value().attr("data-answerid")?;
    let answer_text = collapse(
        &answer
            .select(&selector("div.answercell > div.js-post-body"))
            .next()?
            .text()
            .collect::<String>(),
    );
    if title.is_empty() || answer_text.is_empty() {
        return None;
    }
    Some(format!("{title}: {answer_text}"))
}
