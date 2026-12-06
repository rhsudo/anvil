//! Ported from the donor's `lib/feedback.ts`: the parts the Summary timeline needs. Read fingerprints, mentions,
//! response targets, code context and threads are not ported.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// A comment or a review on a PR's conversation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackItem {
    pub id: String,
    /// `comment` or `review`.
    pub kind: String,
    /// Reviews: APPROVED | CHANGES_REQUESTED | COMMENTED | DISMISSED | PENDING. Empty for comments.
    pub verdict: String,
    pub author: String,
    /// RFC 3339; a review's submission time.
    pub at: String,
    pub body: String,
    pub url: String,
}

/// The conversation's items, newest first. Each review comes with whether it carries inline code comments.
pub fn feedback_items(
    comments: Vec<FeedbackItem>,
    reviews: Vec<(FeedbackItem, bool)>,
) -> Vec<FeedbackItem> {
    let mut items: Vec<FeedbackItem> = reviews
        .into_iter()
        .filter(|(review, inline)| {
            // An inline comment is submitted as a comment review with no text; the code thread shows it.
            review.verdict != "PENDING"
                && !(review.verdict == "COMMENTED" && review.body.trim().is_empty() && *inline)
        })
        .map(|(review, _)| review)
        .chain(comments)
        .collect();
    items.sort_by(|a, b| {
        crate::pr::feedback_timeline::time(&b.at).cmp(&crate::pr::feedback_timeline::time(&a.at))
    });
    items
}

pub fn feedback_key(pr_url: &str, item: &FeedbackItem) -> String {
    format!("{pr_url}#{}", item.id)
}

static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"<!--[\s\S]*?(?:-->|$)", " "),
        (r"</?[a-zA-Z][^>]*>", " "),
        (r"!?\[([^\]]*)\]\([^)]*\)", "$1"),
        (r"\*\*|__|~~|`", ""),
        (r"&nbsp;", " "),
        (r"&lt;", "<"),
        (r"&gt;", ">"),
        (r"&quot;", "\""),
        (r"&#39;", "'"),
        (r"&amp;", "&"),
        (r"^[\s#>*-]+", ""),
        (r"\s+", " "),
    ]
    .into_iter()
    .map(|(pattern, with)| (Regex::new(pattern).unwrap(), with))
    .collect()
});

/// A comment as one line of plain text, for previews: HTML comments and tags never show as text, and link text
/// stands for its link.
pub fn plain_comment_text(body: &str) -> String {
    let mut text = body.to_string();
    for (pattern, with) in RULES.iter() {
        text = pattern.replace_all(&text, *with).into_owned();
    }
    text.trim().to_string()
}

/// A thread's comments oldest first. Forgejo sends them in order; saved and optimistic copies may not be.
pub fn chronological_thread<T: Clone>(comments: &[T], at: impl Fn(&T) -> &str) -> Vec<T> {
    let mut sorted = comments.to_vec();
    // By instant, not text: Forgejo sends local offsets (`…-05:00`). Unparsable times keep text order.
    let time = crate::pr::feedback_timeline::time;
    sorted.sort_by(|a, b| time(at(a)).cmp(&time(at(b))).then_with(|| at(a).cmp(at(b))));
    sorted
}
