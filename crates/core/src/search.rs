//! Built-in web search's pure domain: engines, results, URL normalization and merging.
//!
//! The engine recipes, parsing, URL normalization and ranking are ported from metasearch2 0.2.4 (CC0-1.0, mat-1,
//! https://github.com/mat-1/metasearch2): `src/urls.rs` and `src/engines/ranking.rs`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use url::Url;

/// A search engine in the built-in starting set (chosen by the Group 1 spike, `docs/search-engines.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Engine {
    #[serde(rename = "bing")]
    Bing,
    #[serde(rename = "rightdao")]
    RightDao,
    #[serde(rename = "duckduckgo")]
    DuckDuckGo,
}

impl Engine {
    pub const ALL: [Engine; 3] = [Engine::Bing, Engine::RightDao, Engine::DuckDuckGo];

    /// The wire and cache identifier; the proto fields carry this.
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Bing => "bing",
            Engine::RightDao => "rightdao",
            Engine::DuckDuckGo => "duckduckgo",
        }
    }

    /// The engine's display name.
    pub fn name(self) -> &'static str {
        match self {
            Engine::Bing => "Bing",
            Engine::RightDao => "RightDao",
            Engine::DuckDuckGo => "DuckDuckGo",
        }
    }

    /// Parses `as_str`: text from the wire, the cache or a host enters the enum here, once.
    pub fn parse(s: &str) -> Option<Engine> {
        Engine::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

/// Why an engine was benched: a challenge page, a refusal (HTTP 403/503 or the rest), a rate limit (HTTP 429), or an
/// unreachable engine (transport failure, worker gone or a crashed monitor task).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BenchReason {
    #[serde(rename = "captcha")]
    Captcha,
    #[serde(rename = "refused")]
    Refused,
    #[serde(rename = "rate_limited")]
    RateLimited,
    #[serde(rename = "unreachable")]
    Unreachable,
}

impl BenchReason {
    pub const ALL: [BenchReason; 4] = [
        BenchReason::Captcha,
        BenchReason::Refused,
        BenchReason::RateLimited,
        BenchReason::Unreachable,
    ];

    /// The wire identifier; the RPC maps it to the proto enum.
    pub fn as_str(self) -> &'static str {
        match self {
            BenchReason::Captcha => "captcha",
            BenchReason::Refused => "refused",
            BenchReason::RateLimited => "rate_limited",
            BenchReason::Unreachable => "unreachable",
        }
    }

    /// The reason's display name.
    pub fn name(self) -> &'static str {
        match self {
            BenchReason::Captcha => "Captcha",
            BenchReason::Refused => "Refused",
            BenchReason::RateLimited => "Rate limited",
            BenchReason::Unreachable => "Unreachable",
        }
    }

    pub fn parse(s: &str) -> Option<BenchReason> {
        BenchReason::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// One result as a single engine parsed it, before merging.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// One merged result: the engines that returned it (in `Engine::ALL` order) and the first engine's title/snippet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub engines: Vec<Engine>,
}

/// An engine that was benched (or skipped) for a query, with how long until it is asked again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Benched {
    pub engine: Engine,
    pub reason: BenchReason,
    pub retry_seconds: u64,
}

/// What a search answers: merged results, the engines that answered, and the engines benched for this query.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub answered: Vec<Engine>,
    pub benched: Vec<Benched>,
}

/// Normalizes a result URL as metasearch2 does: trims trailing `#`, parses with `url::Url`, upgrades `http` to
/// `https`, drops the fragment, strips a trailing slash, drops `ref_src` and `_sm_au_` query parameters, and
/// percent-decodes and re-encodes the path. An empty or invalid URL is `None`.
pub fn normalize_url(input: &str) -> Option<String> {
    let trimmed = input.trim().trim_end_matches('#');
    if trimmed.is_empty() {
        return None;
    }
    let mut url = Url::parse(trimmed).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    url.set_fragment(None);

    if let Some(path) = url.path().strip_suffix('/').map(str::to_owned) {
        url.set_path(&path);
    }

    const TRACKING_PARAMS: &[&str] = &["ref_src", "_sm_au_"];
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| !TRACKING_PARAMS.contains(&key.as_str()))
        .collect();
    if pairs.is_empty() {
        url.set_query(None);
    } else {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        url.set_query(Some(&query));
    }

    let path = url.path().to_owned();
    let path = urlencoding::decode(&path)
        .map(|p| p.into_owned())
        .unwrap_or(path);
    url.set_path(&path);

    let mut out = url.to_string();
    if let Some(stripped) = out.strip_suffix('/') {
        out = stripped.to_owned();
    }
    Some(out)
}

/// Merges engine results: each engine's position `i` (1-based) contributes `1 / i` with equal engine weight;
/// duplicate normalized URLs keep one result, collect the engines that returned it and add their scores; the title
/// and snippet come from the first engine in `Engine::ALL` order that returned it. Results sort by score descending,
/// then best position ascending, then URL ascending. Empty or invalid URLs are skipped.
pub fn merge(responses: Vec<(Engine, Vec<RawResult>)>) -> Vec<SearchResult> {
    let mut by_engine: HashMap<Engine, Vec<RawResult>> = HashMap::new();
    for (engine, rows) in responses {
        by_engine.entry(engine).or_default().extend(rows);
    }

    struct Scored {
        title: String,
        url: String,
        snippet: String,
        engines: Vec<Engine>,
        score: f64,
        best_position: usize,
    }

    let mut merged: Vec<Scored> = Vec::new();
    for engine in Engine::ALL {
        let Some(rows) = by_engine.remove(&engine) else {
            continue;
        };
        for (index, row) in rows.into_iter().enumerate() {
            let Some(url) = normalize_url(&row.url) else {
                continue;
            };
            let position = index + 1;
            let score = 1.0 / position as f64;
            if let Some(existing) = merged.iter_mut().find(|r| r.url == url) {
                if !existing.engines.contains(&engine) {
                    existing.engines.push(engine);
                }
                existing.score += score;
                existing.best_position = existing.best_position.min(position);
            } else {
                merged.push(Scored {
                    title: row.title,
                    url,
                    snippet: row.snippet,
                    engines: vec![engine],
                    score,
                    best_position: position,
                });
            }
        }
    }

    merged.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.best_position.cmp(&b.best_position))
            .then_with(|| a.url.cmp(&b.url))
    });

    merged
        .into_iter()
        .map(|r| SearchResult {
            title: r.title,
            url: r.url,
            snippet: r.snippet,
            engines: r.engines,
        })
        .collect()
}

/// Whether an address is refused by the fetch egress guard: loopback, private, link-local, carrier-grade NAT,
/// "this network", IETF protocol assignments, benchmarking, multicast, reserved and broadcast; IPv6 ULA, link-local,
/// multicast, and every address that embeds an IPv4 one (mapped, compatible, NAT64, Teredo, 6to4).
pub fn is_refused_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            a == 0
                || a >= 224
                || ip.is_loopback()
                || a == 10
                || (a == 192 && b == 0 && ip.octets()[2] == 0)
                || (a == 198 && (18..=19).contains(&b))
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
        }
        IpAddr::V6(ip) => {
            if ip.to_ipv4_mapped().is_some() {
                return true;
            }
            let segments = ip.segments();
            let embedded_ipv4 = segments[..6].iter().all(|segment| *segment == 0)
                || (segments[0] == 0x0064
                    && segments[1] == 0xff9b
                    && segments[2..6].iter().all(|segment| *segment == 0))
                || (segments[0] == 0x2001 && segments[1] == 0x0000)
                || segments[0] == 0x2002;
            if embedded_ipv4 {
                return true;
            }
            let first = segments[0];
            ip.is_unspecified()
                || ip.is_loopback()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || ip.is_multicast()
        }
    }
}

/// Whether a hostname is refused by the egress guard: localhost and its subdomains, the whole `.local` suffix, and
/// the tailnet `.ts.net` suffix with its subdomains. Case-insensitive and trailing-dot tolerant; an IP literal is
/// checked with [`is_refused_ip`].
pub fn is_refused_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return true;
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&host);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return is_refused_ip(ip);
    }
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "local"
        || host.ends_with(".local")
        || host == "ts.net"
        || host.ends_with(".ts.net")
}

/// What a fetched reply is, when it can be read as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentKind {
    Html,
    Markdown,
    /// Any other text: shown as written.
    Text,
}

impl ContentKind {
    /// From the reply's content type and its address's path; `None` is a file that isn't text. No type counts as HTML.
    pub fn of(content_type: Option<&str>, path: &str) -> Option<Self> {
        let full = content_type.unwrap_or_default().to_ascii_lowercase();
        let mime = full.split(';').next().unwrap_or_default().trim();
        let path = path.to_ascii_lowercase();
        let structured = mime.strip_prefix("application/").is_some_and(|sub| {
            matches!(sub, "json" | "xml") || sub.ends_with("+json") || sub.ends_with("+xml")
        });
        match mime {
            "" | "text/html" | "application/xhtml+xml" => Some(Self::Html),
            "text/markdown" | "text/x-markdown" => Some(Self::Markdown),
            _ if !mime.starts_with("text/") && !structured => None,
            _ if path.ends_with(".md") || path.ends_with(".markdown") => Some(Self::Markdown),
            _ => Some(Self::Text),
        }
    }
}

/// A fetched page as Markdown: its final address, its title and its main content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedPage {
    pub url: String,
    pub title: String,
    pub markdown: String,
    /// Almost no text, and a script: the page may need its scripts to fill in.
    pub thin: bool,
}

/// A fetched reply as Markdown: HTML's main content, and any other text as written, titled by its file name.
pub fn read_page(kind: ContentKind, text: &str, url: &str) -> ExtractedPage {
    let markdown = match kind {
        ContentKind::Html => return extract_markdown(text, url),
        ContentKind::Markdown => text.to_owned(),
        ContentKind::Text if text.trim().is_empty() => String::new(),
        ContentKind::Text => code_block(text),
    };
    let file = Url::parse(url).ok().and_then(|url| {
        let name = url.path_segments()?.next_back()?.to_owned();
        Some(urlencoding::decode(&name).map_or(name.clone(), |name| name.into_owned()))
    });
    ExtractedPage {
        url: url.to_owned(),
        title: file.unwrap_or_default(),
        markdown,
        thin: false,
    }
}

/// `text` in a code block whose fence is longer than any run of backticks in it, so nothing in it ends the block.
fn code_block(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(3.max(longest + 1));
    let end = if text.ends_with('\n') { "" } else { "\n" };
    format!("{fence}\n{text}{end}{fence}")
}

/// Extracts the main content of `html` as Markdown using `dom_smoothie`'s Readability and `htmd`. A JavaScript-only
/// page, or one Readability cannot parse, falls back to converting the full document (scripts and styles skipped) so
/// its static HTML is still returned.
pub fn extract_markdown(html: &str, url: &str) -> ExtractedPage {
    let readability = dom_smoothie::Readability::new(html, Some(url), None);
    let header_title = match &readability {
        Ok(readability) => readability.get_article_title().to_string(),
        Err(_) => html_title(html),
    };
    if let Ok(mut readability) = readability
        && let Ok(article) = readability.parse()
        && !article.content.trim().is_empty()
    {
        let markdown = html_to_markdown(&article.content);
        let markdown = markdown.trim().to_owned();
        if !markdown.is_empty() {
            let title = if article.title.trim().is_empty() {
                header_title
            } else {
                article.title.trim().to_owned()
            };
            return ExtractedPage {
                url: url.to_owned(),
                title,
                thin: is_thin(html, &markdown),
                markdown,
            };
        }
    }
    let title = if header_title.trim().is_empty() {
        html_title(html)
    } else {
        header_title.trim().to_owned()
    };
    let markdown = html_to_markdown(html).trim().to_owned();
    ExtractedPage {
        url: url.to_owned(),
        title,
        thin: is_thin(html, &markdown),
        markdown,
    }
}

/// A page with a script and less text than this may need its scripts. A guess: it only adds a notice.
const THIN_CHARS: usize = 200;

/// Whether `html` has a script and its `markdown` almost no text. A link's address is not text.
fn is_thin(html: &str, markdown: &str) -> bool {
    static SCRIPT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)<script[\s>]").expect("script regex"));
    static ADDRESS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\]\([^)]*\)").expect("address regex"));
    let text = ADDRESS.replace_all(markdown, "]");
    SCRIPT.is_match(html) && text.chars().filter(|c| !c.is_whitespace()).count() < THIN_CHARS
}

fn html_to_markdown(html: &str) -> String {
    htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style"])
        .build()
        .convert(html)
        .unwrap_or_default()
}

fn html_title(html: &str) -> String {
    static TITLE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("title regex")
    });
    static TAGS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?s)<[^>]*>").expect("tag regex"));
    let Some(captures) = TITLE.captures(html) else {
        return String::new();
    };
    let raw = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
    let text = TAGS.replace_all(raw, " ");
    let text = text
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
