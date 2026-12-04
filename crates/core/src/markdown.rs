//! Ported from the donor's `components/Markdown.tsx` (the Forgejo-source path: GFM, raw HTML then sanitized, task
//! names, links resolved at the PR's revision) and `lib/markdown-headings.ts` (`scopeMarkdownHeadings`). Mermaid and d2
//! fences stay ordinary code blocks.

use pulldown_cmark::{CowStr, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd, html};
use regex::Regex;
use std::sync::LazyLock;

/// Where a PR's relative links point: `{base}/{repo}` at commit `head`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links {
    /// `https://host`
    pub base: String,
    /// `owner/name`
    pub repo: String,
    /// The head sha.
    pub head: String,
}

/// Markdown as sanitized HTML. Headings are scoped to start at `start_level`; empty input renders as "".
pub fn render(markdown: &str, links: &Links, start_level: u8) -> String {
    if markdown.trim().is_empty() {
        return String::new();
    }
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_GFM;
    let markdown = callouts_on_own_line(markdown);
    let mut events = autolink(Parser::new_ext(&markdown, options));
    scope_headings(&mut events, start_level);
    name_tasks(&mut events);
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    sanitize(&out, links)
}

static INLINE_CALLOUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([ \t]*>[ \t]*)\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]+(\S.*)$").unwrap()
});

/// GFM reads a callout only when `[!KIND]` stands alone on the quote's first line; models often write the text after
/// it, so that text moves to the next line of the quote (outside fenced code).
fn callouts_on_own_line(markdown: &str) -> String {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in markdown.split('\n') {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
        }
        match INLINE_CALLOUT.captures(line) {
            Some(c) if !fenced => out.push(format!("{}[!{}]\n{}{}", &c[1], &c[2], &c[1], &c[3])),
            _ => out.push(line.to_string()),
        }
    }
    out.join("\n")
}

static BARE_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s<]*[^\s<.,:;"')\]]"#).unwrap());

/// GFM's bare-URL autolinks, which pulldown-cmark does not parse: URLs in text outside links and code become links.
fn autolink<'a>(parser: Parser<'a>) -> Vec<Event<'a>> {
    let mut events = Vec::new();
    let mut depth = 0usize;
    for event in parser {
        match &event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => depth += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => depth -= 1,
            Event::Text(text) if depth == 0 && BARE_URL.is_match(text) => {
                let mut rest = 0;
                for found in BARE_URL.find_iter(text) {
                    events.push(Event::Text(text[rest..found.start()].to_string().into()));
                    let url: CowStr = found.as_str().to_string().into();
                    let link = Tag::Link {
                        link_type: LinkType::Autolink,
                        dest_url: url.clone(),
                        title: "".into(),
                        id: "".into(),
                    };
                    events.extend([
                        Event::Start(link),
                        Event::Text(url),
                        Event::End(TagEnd::Link),
                    ]);
                    rest = found.end();
                }
                events.push(Event::Text(text[rest..].to_string().into()));
                continue;
            }
            _ => {}
        }
        events.push(event);
    }
    events
}

/// Keep author headings beneath the app's section without losing their hierarchy: the shallowest becomes
/// `start_level`, no level is skipped, and the source level stays in `data-reading-level`.
// shortcut: headings written as raw HTML are not scoped; scope them after sanitizing if descriptions use them.
fn scope_headings(events: &mut [Event], start_level: u8) {
    let level_of = |level: HeadingLevel| level as u8;
    let Some(minimum) = events
        .iter()
        .filter_map(|e| match e {
            Event::Start(Tag::Heading { level, .. }) => Some(level_of(*level)),
            _ => None,
        })
        .min()
    else {
        return;
    };
    let mut previous = start_level - 1;
    let mut current = HeadingLevel::H1;
    for event in events.iter_mut() {
        match event {
            Event::Start(Tag::Heading { level, attrs, .. }) => {
                let source = level_of(*level);
                let scoped = 6.min(previous + 1).min(start_level + source - minimum);
                current = HeadingLevel::try_from(scoped as usize).unwrap_or(HeadingLevel::H6);
                attrs.push(("data-reading-level".into(), Some(source.to_string().into())));
                *level = current;
                previous = scoped;
            }
            Event::End(TagEnd::Heading(level)) => *level = current,
            _ => {}
        }
    }
}

/// Read-only task boxes named by their item's text (without nested lists).
fn name_tasks(events: &mut [Event]) {
    for i in 0..events.len() {
        let Event::TaskListMarker(checked) = events[i] else {
            continue;
        };
        let mut name = String::new();
        for event in &events[i + 1..] {
            match event {
                Event::End(TagEnd::Item) | Event::Start(Tag::List(_)) => break,
                Event::Text(text) | Event::Code(text) => name.push_str(text),
                Event::SoftBreak | Event::HardBreak => name.push(' '),
                _ => {}
            }
        }
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = if name.is_empty() {
            "Task".to_string()
        } else {
            name
        };
        let checked = if checked { " checked" } else { "" };
        events[i] = Event::InlineHtml(CowStr::from(format!(
            "<input type=\"checkbox\" disabled{checked} aria-label=\"{}\"> ",
            escape(&name)
        )));
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn sanitize(html: &str, links: &Links) -> String {
    let links = links.clone();
    let clean = ammonia::Builder::default()
        .add_tags(["input"])
        .add_tag_attributes("input", ["checked", "aria-label"])
        .set_tag_attribute_value("input", "type", "checkbox")
        .set_tag_attribute_value("input", "disabled", "")
        .add_tag_attributes("code", ["class"])
        .add_tag_attributes("blockquote", ["class"])
        .set_tag_attribute_value("img", "loading", "lazy")
        .add_tag_attributes("h1", ["data-reading-level"])
        .add_tag_attributes("h2", ["data-reading-level"])
        .add_tag_attributes("h3", ["data-reading-level"])
        .add_tag_attributes("h4", ["data-reading-level"])
        .add_tag_attributes("h5", ["data-reading-level"])
        .add_tag_attributes("h6", ["data-reading-level"])
        .attribute_filter(
            move |element, attribute, value| match (element, attribute) {
                ("code", "class") => value.starts_with("language-").then(|| value.into()),
                ("blockquote", "class") => {
                    value.starts_with("markdown-alert-").then(|| value.into())
                }
                ("a", "href") => Some(resolve(value, false, &links).into()),
                ("img", "src") => loadable(resolve(value, true, &links)).map(Into::into),
                _ => Some(value.into()),
            },
        )
        .clean(html)
        .to_string();
    new_tab(&clean)
}

static A_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<a((?:\s+[^\s="'>/]+(?:="[^"]*")?)*)>"#).unwrap());
static HREF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\shref="([^"]*)""#).unwrap());

/// Every link opens a new tab except an in-page `#` anchor, as the donor's `Markdown.tsx`. ammonia can only set an
/// attribute on every `<a>`, so this runs on its output, where attribute values are always double-quoted.
fn new_tab(html: &str) -> String {
    A_TAG
        .replace_all(html, |tag: &regex::Captures| {
            let attrs = &tag[1];
            match HREF.captures(attrs) {
                Some(href) if !href[1].starts_with('#') => {
                    let at = href.get(0).unwrap();
                    format!(
                        "<a{}{} target=\"_blank\"{}>",
                        &attrs[..at.start()],
                        at.as_str(),
                        &attrs[at.end()..]
                    )
                }
                _ => tag[0].to_string(),
            }
        })
        .into_owned()
}

/// An image source the page may load: a web address with a host, or a path; never another scheme (`mailto:`, `irc:`,
/// which ammonia allows on links) or an in-page anchor, as the donor's image URL rule. A protocol-relative address
/// loads over https, as the donor's does.
fn loadable(src: String) -> Option<String> {
    let host = |rest: &str| rest.split('/').next().is_some_and(|h| !h.is_empty());
    if let Some(rest) = src.strip_prefix("//") {
        return host(rest).then(|| format!("https://{rest}"));
    }
    let lower = src.to_ascii_lowercase();
    if let Some(p) = ["https://", "http://"]
        .iter()
        .find(|p| lower.starts_with(**p))
    {
        return host(&src[p.len()..]).then_some(src);
    }
    let scheme = src.split_once(':').is_some_and(|(s, _)| !s.contains('/'));
    (!scheme && !src.starts_with('#')).then_some(src)
}

/// Repository-relative content resolves at the PR's head on Forgejo, never at the app's origin. Absolute URLs pass
/// through; ammonia has already dropped unsafe schemes such as `javascript:`.
fn resolve(url: &str, image: bool, links: &Links) -> String {
    let has_scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if has_scheme || url.starts_with('#') || url.starts_with("//") {
        return url.to_string();
    }
    let Links { base, repo, head } = links;
    // Nothing to resolve against (a chat outside a PR): leave the link as written.
    if base.is_empty() {
        return url.to_string();
    }
    let base = base.trim_end_matches('/');
    if url.starts_with('/') {
        return format!("{base}{url}");
    }
    let kind = if image { "raw" } else { "src" };
    format!(
        "{base}/{repo}/{kind}/commit/{head}/{}",
        url.trim_start_matches("./")
    )
}
