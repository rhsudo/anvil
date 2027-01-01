//! Ported from the donor's `tests/pr-summary.test.ts` (heading scoping, `lib/markdown-headings.ts`), plus new cases for
//! the Forgejo-source path of `components/Markdown.tsx`, which the donor did not unit test.
//!
//! Also the donor's image URL case ("PR Markdown rejects executable, local, and malformed image URLs"; its file is
//! named in docs/parity.md, Donor tests; the file's other cases are host raw-URL and prop-equality helpers) and
//! `tests/markdown-tasks.test.ts` (nested and loose tasks).
//!
//! Dropped: "stack readiness does not infer merge eligibility from checks or approval counts" (27): stacks and merge
//! readiness are not part of the Summary.

use anvil_core::markdown::{Links, render, render_page};
use regex::Regex;

fn links() -> Links {
    Links {
        base: "https://git.example".into(),
        repo: "rh/anvil".into(),
        head: "abc123".into(),
    }
}

#[test]
fn author_headings_are_scoped_beneath_the_section_without_skipped_levels() {
    let heading = Regex::new(r#"<h(\d) data-reading-level="(\d)">"#).unwrap();
    for start in [3u8, 4] {
        let html = render("## a\n\n#### b\n\n# c\n\n###### d", &links(), start);
        let found: Vec<(u8, u8)> = heading
            .captures_iter(&html)
            .map(|c| (c[1].parse().unwrap(), c[2].parse().unwrap()))
            .collect();
        assert_eq!(
            found.iter().map(|f| f.1).collect::<Vec<_>>(),
            [2, 4, 1, 6],
            "Keep the source visual hierarchy when semantic levels are scoped"
        );
        assert_eq!(
            found.iter().map(|f| f.0).collect::<Vec<_>>(),
            [start, start + 1, start, start + 1]
        );
    }
}

#[test]
fn headings_never_go_past_six() {
    assert!(
        render("# a\n\n## b\n\n### c\n\n#### d", &links(), 4)
            .contains(r#"<h6 data-reading-level="3">c</h6>"#)
    );
    assert!(
        render("# a\n\n## b\n\n### c\n\n#### d", &links(), 4)
            .contains(r#"<h6 data-reading-level="4">d</h6>"#)
    );
}

#[test]
fn scripts_frames_handlers_and_javascript_urls_are_removed() {
    let html = render(
        "Hi <script>alert(1)</script> <iframe src=\"https://x\"></iframe> <img src=\"a.png\" onerror=\"alert(1)\"> [x](javascript:alert(1)) <style>p{}</style>",
        &links(),
        3,
    );
    for banned in [
        "<script",
        "alert(1)",
        "<iframe",
        "onerror",
        "javascript:",
        "<style",
    ] {
        assert!(!html.contains(banned), "{banned} survived: {html}");
    }
    assert!(html.contains("<p>Hi"));
}

#[test]
fn gfm_tables_strikethrough_and_autolinks_render() {
    let html = render(
        "| a | b |\n|---|---|\n| 1 | 2 |\n\n~~gone~~ see https://example.com/x.",
        &links(),
        3,
    );
    assert!(
        html.contains("<table>") && html.contains("<th>a</th>") && html.contains("<td>2</td>"),
        "{html}"
    );
    assert!(html.contains("<del>gone</del>"));
    assert!(html.contains(r#"<a href="https://example.com/x" target="_blank" rel="noopener noreferrer">https://example.com/x</a>."#), "{html}");
}

#[test]
fn task_boxes_are_disabled_and_named_by_their_item() {
    let html = render("- [x] Ship **it**\n- [ ] Test\n  - nested", &links(), 3);
    // Attribute order is not stable (the sanitizer sets attributes from a hash map), so compare them as a set.
    let attribute = Regex::new(r#"([a-z-]+)="([^"]*)""#).unwrap();
    let inputs: Vec<Vec<(&str, &str)>> = Regex::new(r"<input [^>]*>")
        .unwrap()
        .find_iter(&html)
        .map(|tag| {
            let mut attrs: Vec<_> = attribute
                .captures_iter(tag.as_str())
                .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str()))
                .collect();
            attrs.sort();
            attrs
        })
        .collect();
    assert_eq!(
        inputs[0],
        [
            ("aria-label", "Ship it"),
            ("checked", ""),
            ("disabled", ""),
            ("type", "checkbox")
        ],
        "{html}"
    );
    assert_eq!(
        inputs[1],
        [
            ("aria-label", "Test"),
            ("disabled", ""),
            ("type", "checkbox")
        ],
        "Nested lists are not part of the name"
    );
}

#[test]
fn relative_links_and_images_resolve_to_forgejo_at_the_head() {
    let html = render(
        "[doc](docs/a.md) ![shot](./img/p.png) [root](/rh/other) [out](https://e.com)",
        &links(),
        3,
    );
    assert!(html.contains(r#"<a href="https://git.example/rh/anvil/src/commit/abc123/docs/a.md" target="_blank" rel="noopener noreferrer">doc</a>"#), "{html}");
    assert!(html.contains(r#"<img src="https://git.example/rh/anvil/raw/commit/abc123/img/p.png" alt="shot" loading="lazy">"#), "{html}");
    assert!(html.contains(r#"href="https://git.example/rh/other""#));
    assert!(html.contains(r#"href="https://e.com""#));
}

#[test]
fn diagram_fences_stay_code_and_only_language_classes_survive() {
    let html = render(
        "```mermaid\ngraph\n```\n\n<code class=\"evil\">c</code>",
        &links(),
        3,
    );
    assert!(
        html.contains(r#"<pre><code class="language-mermaid">graph"#),
        "{html}"
    );
    assert!(html.contains("<code>c</code>"));
}

#[test]
fn an_empty_body_renders_nothing() {
    assert_eq!(render("", &links(), 3), "");
    assert_eq!(render("  \n\t", &links(), 3), "");
}

#[test]
fn in_page_anchors_stay_in_the_page() {
    // As the donor's Markdown.tsx: `#` links scroll the page; every other link opens a new tab.
    let html = render(
        "[jump](#details) and [out](https://example.com)",
        &links(),
        3,
    );
    assert!(
        html.contains(r##"<a href="#details" rel="noopener noreferrer">jump</a>"##),
        "{html}"
    );
    assert!(
        html.contains(
            r#"<a href="https://example.com" target="_blank" rel="noopener noreferrer">out</a>"#
        ),
        "{html}"
    );
}

#[test]
fn without_a_pr_to_resolve_against_links_stay_as_written() {
    use anvil_core::markdown::render;
    let html = render(
        "[a](docs/a.md) [b](/docs/b.md) ![c](img/c.png)",
        &Links::default(),
        3,
    );
    assert!(html.contains(r#"href="docs/a.md""#), "{html}");
    assert!(html.contains(r#"href="/docs/b.md""#), "{html}");
    assert!(html.contains(r#"src="img/c.png""#), "{html}");
}

#[test]
fn callouts_render_as_alerts_also_when_the_text_follows_on_the_same_line() {
    let own_line = render("> [!WARNING]\n> Careful here.", &links(), 3);
    assert!(
        own_line.contains(r#"<blockquote class="markdown-alert-warning">"#),
        "{own_line}"
    );
    assert!(!own_line.contains("[!WARNING]"), "{own_line}");
    let inline = render(
        "> [!IMPORTANT] `markers` keeps the tags unguessable.",
        &links(),
        3,
    );
    assert!(
        inline.contains(r#"<blockquote class="markdown-alert-important">"#),
        "{inline}"
    );
    assert!(inline.contains("<code>markers</code> keeps"), "{inline}");
    // Not a callout kind, and not in a quote: left as written; no other class gets through.
    let other = render(
        "> [!FOO] x\n\n[!NOTE] y\n\n<blockquote class=\"evil\">z</blockquote>",
        &links(),
        3,
    );
    assert!(
        other.contains("[!FOO] x") && other.contains("[!NOTE] y") && !other.contains("evil"),
        "{other}"
    );
    // Inside code it stays code.
    let code = render("```\n> [!NOTE] x\n```", &links(), 3);
    assert!(code.contains("&gt; [!NOTE] x"), "{code}");
}

/// The aria-label of each task box, in order.
fn task_names(html: &str) -> Vec<String> {
    Regex::new(r#"<input [^>]*aria-label="([^"]*)""#)
        .unwrap()
        .captures_iter(html)
        .map(|c| c[1].to_string())
        .collect()
}

#[test]
fn nested_and_loose_tasks_are_named_by_their_own_item() {
    let html = render(
        "- [x] Ship **queue** `limits`\n  - [ ] Check [retry](https://example.com)\n\n- [ ] ![Diagram](https://example.com/image.png) checked",
        &links(),
        3,
    );
    assert_eq!(
        task_names(&html),
        ["Ship queue limits", "Check retry", "Diagram checked"],
        "{html}"
    );
}

#[test]
fn executable_local_and_malformed_image_urls_are_never_loaded() {
    for url in [
        "javascript:alert(1)",
        "data:text/html,hello",
        "file:///etc/passwd",
        "https://",
        "mailto:test@example.com",
        "irc://example.com",
        "#anchor",
    ] {
        let html = render(&format!("![x]({url})"), &links(), 3);
        assert!(!html.contains(" src="), "{url}: {html}");
    }
    // A protocol-relative address needs a host too.
    let html = render("![x](///etc/passwd)", &links(), 3);
    assert!(!html.contains(" src="), "{html}");
}

#[test]
fn an_image_from_another_host_is_a_link_never_a_request() {
    let link = |url: &str, text: &str| {
        format!(r#"<a href="{url}" target="_blank" rel="noopener noreferrer">Image: {text}</a>"#)
    };
    let e = "https://evil.example/i.png";
    for (markdown, expected) in [
        (format!("![shot]({e})"), link(e, "shot")),
        (
            format!("![]({e}?a&b)"),
            link(&format!("{e}?a&amp;b"), &format!("{e}?a&amp;b")),
        ),
        (format!("<img alt=\"raw\" src=\"{e}\">"), link(e, "raw")),
        ("![x](//evil.example/i.png)".into(), link(e, "x")),
        (
            "![x](HTTPS://evil.example/i.png)".into(),
            link("HTTPS://evil.example/i.png", "x"),
        ),
        // Not the forge: another port, another scheme, a lookalike host.
        (
            "![x](https://git.example:8443/i)".into(),
            link("https://git.example:8443/i", "x"),
        ),
        (
            "![x](http://git.example/i)".into(),
            link("http://git.example/i", "x"),
        ),
        (
            "![x](https://git.example.evil.example/i)".into(),
            link("https://git.example.evil.example/i", "x"),
        ),
        (
            "![x](https://git.example@evil.example/i)".into(),
            link("https://git.example@evil.example/i", "x"),
        ),
        // The end of one attribute's value never reads as the start of `src`.
        (format!("<img alt=\" src=\" src=\"{e}\">"), link(e, " src=")),
    ] {
        let html = render(&markdown, &links(), 3);
        assert!(html.contains(&expected), "{markdown}: {html}");
        assert!(!html.contains("<img"), "{markdown}: {html}");
    }
    // Without a PR: nothing remote loads, however the browser would read the address.
    for src in [
        e,
        "//evil.example/i",
        "/\\evil.example/i",
        "/&#9;/evil.example/i",
    ] {
        let html = render(&format!("<img src=\"{src}\">"), &Links::default(), 3);
        assert!(
            !html.contains("<img") && html.contains("<a href="),
            "{src}: {html}"
        );
    }
}

#[test]
fn an_image_on_the_forge_loads() {
    for url in [
        "https://git.example/attachments/1",
        "HTTPS://GIT.example:443/i.png",
        "/attachments/1",
    ] {
        let html = render(&format!("![x]({url})"), &links(), 3);
        assert!(html.contains("<img src="), "{url}: {html}");
    }
}

#[test]
fn an_outside_image_in_a_link_is_text_in_that_link() {
    let html = render(
        "[![build](https://ci.example/b.svg)](https://ci.example/run) ![after](https://ci.example/c.svg)",
        &links(),
        3,
    );
    assert!(
        html.contains(r#"<a href="https://ci.example/run" target="_blank" rel="noopener noreferrer">Image: build</a>"#),
        "{html}"
    );
    assert!(html.contains(r#">Image: after</a>"#), "{html}");
    assert_eq!(html.matches("<a ").count(), 2, "{html}");
}

#[test]
fn an_outside_images_name_is_text_never_markup() {
    for alt in [
        "<script>alert(1)</script>",
        "<img src=https://evil.example/x>",
    ] {
        let image = format!("<img alt=\"{alt}\" src=\"https://evil.example/i\">");
        let text = alt.replace('<', "&lt;").replace('>', "&gt;");
        for markdown in [
            image.clone(),
            format!("<a href=\"https://e.com\">{image}</a>"),
        ] {
            let html = render(&markdown, &links(), 3);
            assert!(html.contains(&format!(">Image: {text}</a>")), "{html}");
            assert!(
                !html.contains("<script") && !html.contains("<img"),
                "{html}"
            );
        }
    }
}

#[test]
fn a_links_title_never_breaks_its_attributes() {
    let html = render(
        "<a title=\" href=\" href=\"x onmouseover=alert(1) y\">t</a>",
        &links(),
        3,
    );
    assert!(
        html.contains(r#"<a title=" href=" href="https://git.example/rh/anvil/src/commit/abc123/x onmouseover=alert(1) y" target="_blank" rel="noopener noreferrer">"#),
        "{html}"
    );
}

#[test]
fn a_pages_addresses_resolve_against_the_page() {
    let page = "https://site.example/docs/guide?v=2".parse().unwrap();
    let links = |markdown: &str| {
        let html = render_page(markdown, &page, 3);
        assert!(!html.contains("<img"), "{markdown}: {html}");
        let href = Regex::new(r#"<a href="([^"]*)" target="_blank""#).unwrap();
        assert_eq!(
            href.find_iter(&html).count(),
            html.matches("<a ").count(),
            "{html}"
        );
        href.captures_iter(&html)
            .map(|c| c[1].to_string())
            .collect::<Vec<_>>()
    };
    for (markdown, to) in [
        ("[a](next)", "https://site.example/docs/next"),
        ("[a](../up#x)", "https://site.example/up#x"),
        ("[a](/local)", "https://site.example/local"),
        ("[a](?v=3)", "https://site.example/docs/guide?v=3"),
        ("[a](#part)", "https://site.example/docs/guide?v=2#part"),
        ("[a](//cdn.example/x)", "https://cdn.example/x"),
        ("[a](https://other.example/)", "https://other.example/"),
        ("<a href=\"/raw\">a</a>", "https://site.example/raw"),
        ("![p](p.png)", "https://site.example/docs/p.png"),
        ("![p](/p.png)", "https://site.example/p.png"),
        ("![p](//cdn.example/p.png)", "https://cdn.example/p.png"),
        (
            "<img src=\"p.png\" alt=\"p\">",
            "https://site.example/docs/p.png",
        ),
        ("[![p](p.png)](next)", "https://site.example/docs/next"),
    ] {
        assert_eq!(links(markdown), [to], "{markdown}");
    }
    let html = render_page(
        "[a](javascript:alert(1)) <a href=\"java\tscript:x\">b</a>",
        &page,
        3,
    );
    assert!(!html.contains("script:"), "{html}");
}
