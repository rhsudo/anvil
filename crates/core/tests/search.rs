use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anvil_core::search::{
    BenchReason, ContentKind, Engine, RawResult, extract_markdown, is_refused_host, is_refused_ip,
    merge, normalize_url, read_page,
};

fn raw(url: &str, title: &str, snippet: &str) -> RawResult {
    RawResult {
        title: title.to_owned(),
        url: url.to_owned(),
        snippet: snippet.to_owned(),
    }
}

#[test]
fn engine_name_as_str_and_parse_round_trip() {
    assert_eq!(Engine::ALL.len(), 3);
    for engine in Engine::ALL {
        assert_eq!(Engine::parse(engine.as_str()), Some(engine));
        assert!(!engine.name().is_empty());
    }
    assert_eq!(Engine::Bing.as_str(), "bing");
    assert_eq!(Engine::Bing.name(), "Bing");
    assert_eq!(Engine::RightDao.as_str(), "rightdao");
    assert_eq!(Engine::DuckDuckGo.as_str(), "duckduckgo");
    assert_eq!(Engine::parse("google"), None);
}

#[test]
fn bench_reason_name_as_str_and_parse_round_trip() {
    assert_eq!(BenchReason::ALL.len(), 4);
    for reason in BenchReason::ALL {
        assert_eq!(BenchReason::parse(reason.as_str()), Some(reason));
        assert!(!reason.name().is_empty());
    }
    assert_eq!(BenchReason::Captcha.as_str(), "captcha");
    assert_eq!(BenchReason::Refused.as_str(), "refused");
    assert_eq!(BenchReason::RateLimited.as_str(), "rate_limited");
    assert_eq!(BenchReason::Unreachable.as_str(), "unreachable");
    assert_eq!(BenchReason::Unreachable.name(), "Unreachable");
    assert_eq!(
        BenchReason::parse("unreachable"),
        Some(BenchReason::Unreachable)
    );
    assert_eq!(BenchReason::parse("ban"), None);
}

#[test]
fn url_normalization_upgrades_https_drops_fragment_and_trailing_slash() {
    assert_eq!(
        normalize_url("http://example.com/path/#frag").as_deref(),
        Some("https://example.com/path")
    );
    assert_eq!(
        normalize_url("https://example.com/").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        normalize_url("https://example.com/x##").as_deref(),
        Some("https://example.com/x")
    );
}

#[test]
fn url_normalization_drops_tracking_params_and_keeps_others() {
    assert_eq!(
        normalize_url("https://example.com/search?q=rust&ref_src=abc&_sm_au_=xyz&page=2")
            .as_deref(),
        Some("https://example.com/search?q=rust&page=2")
    );
    assert_eq!(
        normalize_url("https://example.com/search?ref_src=abc&_sm_au_=xyz").as_deref(),
        Some("https://example.com/search")
    );
}

#[test]
fn url_normalization_decodes_and_reencodes_the_path() {
    assert_eq!(
        normalize_url("https://example.com/caf%C3%A9/a%20b/").as_deref(),
        Some("https://example.com/caf%C3%A9/a%20b")
    );
}

#[test]
fn empty_and_invalid_urls_are_skipped() {
    assert_eq!(normalize_url(""), None);
    assert_eq!(normalize_url("   "), None);
    assert_eq!(normalize_url("not a url"), None);
    assert!(merge(vec![(Engine::Bing, vec![raw("", "Empty", "s")])]).is_empty());
    assert!(merge(vec![(Engine::Bing, vec![raw("not a url", "Bad", "s")])]).is_empty());
}

#[test]
fn duplicate_urls_merge_across_engines_with_first_engine_title() {
    let bing = raw(
        "https://docs.rs/vec/",
        "Vec in std::vec",
        "A contiguous growable array",
    );
    let rightdao = raw(
        "http://docs.rs/vec/#top",
        "RightDao title",
        "RightDao snippet",
    );
    let merged = merge(vec![
        (Engine::RightDao, vec![rightdao]),
        (Engine::Bing, vec![bing]),
    ]);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].url, "https://docs.rs/vec");
    assert_eq!(merged[0].title, "Vec in std::vec");
    assert_eq!(merged[0].snippet, "A contiguous growable array");
    assert_eq!(merged[0].engines, vec![Engine::Bing, Engine::RightDao]);
}

#[test]
fn agreement_across_engines_ranks_above_position_weight() {
    let merged = merge(vec![
        (
            Engine::Bing,
            vec![
                raw("https://a.example/one", "A", "s"),
                raw("https://a.example/two", "B", "s"),
            ],
        ),
        (
            Engine::RightDao,
            vec![raw("https://a.example/two", "B rightdao", "s")],
        ),
    ]);
    let urls: Vec<&str> = merged.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(urls, vec!["https://a.example/two", "https://a.example/one"]);
    assert_eq!(merged[0].engines, vec![Engine::Bing, Engine::RightDao]);
}

#[test]
fn equal_scores_sort_by_best_position_then_url() {
    // Both score 1.0 at position 1: URL ascending decides.
    let by_url = merge(vec![
        (Engine::Bing, vec![raw("https://b.example/", "B", "s")]),
        (Engine::RightDao, vec![raw("https://a.example/", "A", "s")]),
    ]);
    let urls: Vec<&str> = by_url.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(urls, vec!["https://a.example", "https://b.example"]);

    // Same score (0.5 + 0.5 = 1.0) but best position 2 loses to a single position-1 result, even when its URL sorts
    // first.
    let by_position = merge(vec![
        (Engine::Bing, vec![raw("https://m.example/", "M", "s")]),
        (
            Engine::RightDao,
            vec![
                raw("https://r.example/first", "R", "s"),
                raw("https://a.example/agreed", "Agreed", "s"),
            ],
        ),
        (
            Engine::DuckDuckGo,
            vec![
                raw("https://d.example/first", "D", "s"),
                raw("https://a.example/agreed", "Agreed", "s"),
            ],
        ),
    ]);
    let index = |url: &str| {
        by_position
            .iter()
            .position(|r| r.url == url)
            .unwrap_or_else(|| panic!("{url} missing"))
    };
    assert!(index("https://m.example") < index("https://a.example/agreed"));
}

#[test]
fn merge_is_deterministic_whatever_the_input_order() {
    let responses = || {
        vec![
            (
                Engine::Bing,
                vec![
                    raw("https://a.example/1", "A", "s"),
                    raw("https://a.example/2", "B", "s"),
                ],
            ),
            (
                Engine::DuckDuckGo,
                vec![raw("https://a.example/2", "B ddg", "s")],
            ),
        ]
    };
    let mut reversed = responses();
    reversed.reverse();
    assert!(merge(responses()) == merge(reversed));
    assert!(merge(vec![]).is_empty());
}

fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

fn v6(s: &str) -> IpAddr {
    IpAddr::V6(s.parse::<Ipv6Addr>().expect("valid IPv6"))
}

#[test]
fn refused_ipv4_ranges_and_their_boundaries() {
    let refused = [
        v4(127, 0, 0, 1),
        v4(127, 255, 255, 255),
        v4(10, 0, 0, 0),
        v4(10, 255, 255, 255),
        v4(172, 16, 0, 0),
        v4(172, 31, 255, 255),
        v4(192, 168, 0, 0),
        v4(192, 168, 255, 255),
        v4(100, 64, 0, 0),
        v4(100, 127, 255, 255),
        v4(169, 254, 0, 0),
        v4(169, 254, 255, 255),
        v4(0, 0, 0, 0),
        v4(0, 255, 255, 255),
        v4(192, 0, 0, 0),
        v4(192, 0, 0, 255),
        v4(198, 18, 0, 0),
        v4(198, 19, 255, 255),
        v4(224, 0, 0, 1),
        v4(239, 255, 255, 255),
        v4(240, 0, 0, 0),
        v4(255, 255, 255, 255),
    ];
    for ip in refused {
        assert!(is_refused_ip(ip), "{ip} should be refused");
    }

    let allowed = [
        v4(126, 255, 255, 255),
        v4(128, 0, 0, 1),
        v4(9, 255, 255, 255),
        v4(11, 0, 0, 0),
        v4(172, 15, 255, 255),
        v4(172, 32, 0, 0),
        v4(192, 167, 255, 255),
        v4(192, 169, 0, 0),
        v4(100, 63, 255, 255),
        v4(100, 128, 0, 0),
        v4(169, 253, 255, 255),
        v4(169, 255, 0, 0),
        v4(8, 8, 8, 8),
        v4(1, 1, 1, 1),
        v4(1, 0, 0, 0),
        v4(192, 0, 1, 0),
        v4(191, 255, 255, 255),
        v4(198, 17, 255, 255),
        v4(198, 20, 0, 0),
        v4(223, 255, 255, 255),
    ];
    for ip in allowed {
        assert!(!is_refused_ip(ip), "{ip} should be allowed");
    }
}

#[test]
fn refused_ipv6_ranges_and_public_addresses() {
    let refused = [
        v6("::1"),
        v6("::"),
        v6("fc00::1"),
        v6("fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
        v6("fe80::1"),
        v6("febf::1"),
        v6("::ffff:127.0.0.1"),
        v6("::ffff:8.8.8.8"),
        v6("::127.0.0.1"),
        v6("::127.255.255.255"),
        v6("64:ff9b::7f00:1"),
        v6("2001:0:4136:e378:8000:63bf:3fff:fdd2"),
        v6("2002:c0a8:0101::1"),
        v6("ff02::1"),
        v6("ff0e::1"),
    ];
    for ip in refused {
        assert!(is_refused_ip(ip), "{ip} should be refused");
    }
    assert!(!is_refused_ip(v6("2606:4700:4700::1111")));
    assert!(!is_refused_ip(v6("2001:4860:4860::8888")));
}

#[test]
fn refused_hosts_and_their_subdomains() {
    let refused = [
        "localhost",
        "LOCALHOST",
        "localhost.",
        "sub.localhost",
        "a.b.localhost",
        "local",
        "foo.local",
        "SUB.LOCAL.",
        "ts.net",
        "machine.ts.net",
        "sub.machine.ts.net",
        "MACHINE.TS.NET.",
    ];
    for host in refused {
        assert!(is_refused_host(host), "{host} should be refused");
    }

    let allowed = [
        "example.com",
        "notlocalhost.com",
        "localhost.example.com",
        "local.example.com",
        "ts.net.example.com",
        "myts.net",
        "doc.rust-lang.org",
    ];
    for host in allowed {
        assert!(!is_refused_host(host), "{host} should be allowed");
    }

    assert!(is_refused_host("127.0.0.1"));
    assert!(is_refused_host("10.0.0.5"));
    assert!(is_refused_host("[::1]"));
    assert!(!is_refused_host("93.184.216.34"));
    assert!(!is_refused_host("[2606:4700:4700::1111]"));
}

#[test]
fn extract_markdown_keeps_article_content_and_drops_page_noise() {
    let html = r#"<!doctype html>
    <html>
      <head><title>Example</title></head>
      <body>
        <nav>Navigation menu</nav>
        <article>
          <h1>Rust Vectors</h1>
          <p>Vec is a growable array type.</p>
          <pre><code>let v = Vec::new();</code></pre>
        </article>
        <aside>Sidebar noise</aside>
        <footer>Footer noise</footer>
      </body>
    </html>"#;
    let page = extract_markdown(html, "https://example.com/rust");
    assert!(
        page.title.contains("Rust Vectors") || page.title.contains("Example"),
        "title: {:?}",
        page.title
    );
    assert!(page.markdown.contains("Rust Vectors"), "{}", page.markdown);
    assert!(
        page.markdown.contains("Vec is a growable array type."),
        "{}",
        page.markdown
    );
    assert!(
        page.markdown.contains("let v = Vec::new();"),
        "{}",
        page.markdown
    );
    assert!(
        !page.markdown.contains("Navigation menu"),
        "{}",
        page.markdown
    );
    assert!(
        !page.markdown.contains("Sidebar noise"),
        "{}",
        page.markdown
    );
    assert!(!page.markdown.contains("Footer noise"), "{}", page.markdown);
}

#[test]
fn extract_markdown_returns_static_html_for_a_javascript_only_page() {
    let html = r#"<!doctype html>
    <html>
      <head><title>JS App</title><style>.hidden { display: none; }</style></head>
      <body>
        <div id="root"><p>Static shell</p></div>
        <script>document.getElementById('root').textContent = 'Script loaded text';</script>
      </body>
    </html>"#;
    let page = extract_markdown(html, "https://example.com/app");
    assert!(
        page.title.contains("JS App") || page.title.contains("Static shell"),
        "title: {:?}",
        page.title
    );
    assert!(page.markdown.contains("Static shell"), "{}", page.markdown);
    assert!(
        !page.markdown.contains("Script loaded text"),
        "{}",
        page.markdown
    );
    assert!(!page.markdown.contains(".hidden"), "{}", page.markdown);
}

#[test]
fn extract_markdown_handles_empty_and_malformed_html() {
    let empty = extract_markdown("", "https://example.com/empty");
    assert_eq!(empty.title, "");
    assert_eq!(empty.markdown, "");

    let broken = extract_markdown("<html><body><div>broken text", "https://example.com/broken");
    assert!(
        broken.markdown.contains("broken text"),
        "{:?}",
        broken.markdown
    );
}

#[test]
fn a_page_that_needs_its_scripts_is_marked_thin() {
    let page = |body: &str| {
        let html = format!("<html><head><title>T</title></head><body>{body}</body></html>");
        extract_markdown(&html, "https://example.com/app")
    };
    let script = "<SCRIPT src=\"/app.js\"></SCRIPT>";
    let article = format!(
        "<article><h1>Rust</h1><p>{}</p></article>",
        "A sentence, with a comma, in it. ".repeat(20)
    );

    let shell = page(&format!("<div id=\"root\"><p>Loading</p></div>{script}"));
    assert!(shell.thin);
    assert!(shell.markdown.contains("Loading"), "{}", shell.markdown);
    assert!(page(script).thin, "nothing but a script");
    let address = "a".repeat(300);
    let link = format!("<p><a href=\"https://example.com/{address}\">Home</a></p>{script}");
    assert!(page(&link).thin, "a long address is not text");

    assert!(!page("<p>Short, and whole.</p>").thin, "no script");
    assert!(!page(&format!("{article}{script}")).thin, "a full article");
}

#[test]
fn a_file_with_no_text_reads_as_nothing() {
    for kind in [ContentKind::Html, ContentKind::Markdown, ContentKind::Text] {
        for text in ["", " \n\n"] {
            let page = read_page(kind, text, "https://example.com/empty.txt");
            assert_eq!(page.markdown.trim(), "", "{kind:?} {text:?}");
        }
    }
}
