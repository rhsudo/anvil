//! Pair programmer's pure domain: prompt and code-example rules, manifest stack versions, attachments, budget rules,
//! citation checks and the fetched-Markdown cap.

use anvil_core::ai::pair::{
    Attachment, FETCHED_MARKDOWN_CAP, MANIFEST_PATHS, Source, StackVersion, budget_rules,
    cap_fetched_markdown, citations, extract_links, format_attachments, format_stack_versions,
    manifest_versions, stack_versions, system_prompt, user_message,
};

#[test]
fn system_prompt_has_the_code_example_rule_read_only_and_budget_rules() {
    let prompt = system_prompt(3, 3);
    assert!(prompt.contains("read-only programmer pair"));
    assert!(prompt.contains("Never read repository source"));
    assert!(prompt.contains("no file, shell or edit tools"));
    assert!(prompt.contains("Code-example rule"));
    assert!(prompt.contains("short, general code example"));
    assert!(prompt.contains("made-up names"));
    assert!(prompt.contains("Never write code against the reader's repository"));
    assert!(prompt.contains("paste-ready fix"));
    assert!(prompt.contains("point at the problem without giving the fixed line"));
    assert!(prompt.contains("at most 3 web_search"));
    assert!(prompt.contains("3 web_fetch"));
    assert!(prompt.contains("marked unsourced"));
}

#[test]
fn budget_rules_change_with_the_budget_and_zero_is_allowed() {
    let none = budget_rules(0, 0);
    assert!(none.contains("at most 0 web_search"));
    assert!(none.contains("0 web_fetch"));
    let seven = budget_rules(7, 2);
    assert!(seven.contains("at most 7 web_search"));
    assert!(seven.contains("2 web_fetch"));
    assert!(seven.contains("a refused call counts against the budget"));
}

#[test]
fn cargo_manifest_versions_parse_package_and_dependencies() {
    let text = r#"
[package]
name = "anvil-core"
version = "0.4.2"
edition = "2024"
rust-version = "1.85"

[dependencies]
serde = { version = "1.0", features = ["derive"] }
regex = "^1.13"
"#;
    let v = manifest_versions("Cargo.toml", text);
    assert!(v.contains(&StackVersion {
        manifest: "Cargo.toml".into(),
        name: "anvil-core".into(),
        version: "0.4.2".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "Cargo.toml".into(),
        name: "edition".into(),
        version: "2024".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "Cargo.toml".into(),
        name: "rust".into(),
        version: "1.85".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "Cargo.toml".into(),
        name: "serde".into(),
        version: "1.0".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "Cargo.toml".into(),
        name: "regex".into(),
        version: "^1.13".into()
    }));
}

#[test]
fn package_json_versions_parse_runtime_and_dependencies() {
    let text = r#"{
      "name": "web",
      "version": "2.1.0",
      "engines": {"node": ">=22"},
      "dependencies": {"svelte": "^5.0.0"},
      "devDependencies": {"vite": "^8.0.0"}
    }"#;
    let v = manifest_versions("package.json", text);
    assert!(v.contains(&StackVersion {
        manifest: "package.json".into(),
        name: "web".into(),
        version: "2.1.0".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "package.json".into(),
        name: "node".into(),
        version: ">=22".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "package.json".into(),
        name: "svelte".into(),
        version: "^5.0.0".into()
    }));
    assert!(v.contains(&StackVersion {
        manifest: "package.json".into(),
        name: "vite".into(),
        version: "^8.0.0".into()
    }));
}

#[test]
fn pyproject_go_mod_and_rust_toolchain_versions_parse() {
    let py = r#"
[project]
name = "worker"
version = "0.3.1"
requires-python = ">=3.11"
dependencies = [
  "django>=4.2",
  "httpx==0.27",
]
"#;
    let v = manifest_versions("pyproject.toml", py);
    assert!(v.iter().any(|x| x.name == "worker" && x.version == "0.3.1"));
    assert!(
        v.iter()
            .any(|x| x.name == "python" && x.version == ">=3.11")
    );
    assert!(v.iter().any(|x| x.name == "django" && x.version == ">=4.2"));
    assert!(v.iter().any(|x| x.name == "httpx" && x.version == "==0.27"));

    let gomod = "module example.com/app\n\ngo 1.22\n\ntoolchain go1.22.4\n\nrequire (\n\tgolang.org/x/sync v0.7.0\n)\nrequire github.com/foo/bar v1.2.3\n";
    let v = manifest_versions("go.mod", gomod);
    assert!(v.iter().any(|x| x.name == "go" && x.version == "1.22"));
    assert!(
        v.iter()
            .any(|x| x.name == "toolchain" && x.version == "go1.22.4")
    );
    assert!(
        v.iter()
            .any(|x| x.name == "golang.org/x/sync" && x.version == "v0.7.0")
    );
    assert!(
        v.iter()
            .any(|x| x.name == "github.com/foo/bar" && x.version == "v1.2.3")
    );

    let toolchain = "[toolchain]\nchannel = \"1.85.0\"\n";
    let v = manifest_versions("rust-toolchain.toml", toolchain);
    assert_eq!(
        v,
        vec![StackVersion {
            manifest: "rust-toolchain.toml".into(),
            name: "rust".into(),
            version: "1.85.0".into()
        }]
    );
}

#[test]
fn unknown_manifest_paths_never_yield_versions() {
    let canary = "CANARY_REPO_SOURCE 1.2.3 [package]\nname = \"canary\"\nversion = \"9.9.9\"";
    for path in ["src/main.rs", "src/secret.ts", "README.md", "Cargo.lock"] {
        assert!(manifest_versions(path, canary).is_empty(), "path {path}");
    }
    assert_eq!(MANIFEST_PATHS.len(), 5);
}

#[test]
fn stack_versions_collect_manifests_in_order_and_format() {
    let manifests = vec![
        (
            "Cargo.toml".to_string(),
            "[package]\nname = \"app\"\nversion = \"1.0.0\"".to_string(),
        ),
        ("src/main.rs".to_string(), "CANARY_SOURCE_TEXT".to_string()),
        (
            "rust-toolchain.toml".to_string(),
            "channel = \"1.85.0\"".to_string(),
        ),
    ];
    let v = stack_versions(&manifests);
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].manifest, "Cargo.toml");
    assert_eq!(v[1].manifest, "rust-toolchain.toml");
    let formatted = format_stack_versions(&v);
    assert!(formatted.contains("Cargo.toml: app 1.0.0"));
    assert!(formatted.contains("rust-toolchain.toml: rust 1.85.0"));
    assert!(!formatted.contains("CANARY_SOURCE_TEXT"));
}

#[test]
fn attachments_format_path_line_range_and_text_only() {
    let attachments = vec![
        Attachment {
            path: "src/lib.rs".into(),
            start_line: 10,
            end_line: 20,
            text: "CANARY_ATTACHED_TEXT".into(),
        },
        Attachment {
            path: "README.md".into(),
            start_line: 0,
            end_line: 0,
            text: "whole file".into(),
        },
    ];
    let formatted = format_attachments(&attachments);
    assert!(formatted.contains("src/lib.rs (lines 10-20)"));
    assert!(formatted.contains("CANARY_ATTACHED_TEXT"));
    assert!(formatted.contains("README.md"));
    assert!(formatted.contains("whole file"));
    assert!(format_attachments(&[]).is_empty());
    let single = format_attachments(&[Attachment {
        path: "a.rs".into(),
        start_line: 5,
        end_line: 0,
        text: "x".into(),
    }]);
    assert!(single.contains("a.rs (from line 5)"));
}

#[test]
fn a_canary_proves_no_repository_source_text_can_enter_prompt_or_attachments() {
    // Only the reader's attachments, the fixed manifests and the conversation reach the prompt. A source file's text
    // is neither a manifest nor an attachment, so it never appears in a formatted user message.
    let canary = "CANARY_REPOSITORY_SOURCE_DO_NOT_LEAK";
    let stack = stack_versions(&[
        ("src/secret.rs".to_string(), canary.to_string()),
        (
            "Cargo.toml".to_string(),
            "[package]\nname = \"app\"\nversion = \"1.0.0\"".to_string(),
        ),
    ]);
    let message = user_message(
        "How do I structure this?",
        &[Attachment {
            path: "src/lib.rs".into(),
            start_line: 1,
            end_line: 2,
            text: "reader attached".into(),
        }],
        &stack,
    );
    assert!(!message.contains(canary));
    assert!(!system_prompt(3, 3).contains(canary));
    assert!(message.contains("reader attached"));
    assert!(message.contains("How do I structure this?"));
}

#[test]
fn links_inside_fenced_and_inline_code_are_ignored() {
    let text = "\
Here is a real link: https://example.com/docs and [a markdown link](https://example.com/a/page).
Inline `https://example.com/inline` is code. Also ``https://example.com/inline2``.

```rust
let url = \"https://example.com/fenced\";
// https://example.com/fenced2
```

~~~
https://example.com/tilde
~~~

End: <https://example.com/angle>.
";
    let links = extract_links(text);
    assert_eq!(
        links,
        vec![
            "https://example.com/docs".to_string(),
            "https://example.com/a/page".to_string(),
            "https://example.com/angle".to_string(),
        ]
    );
}

#[test]
fn links_deduplicate_and_strip_trailing_punctuation() {
    let links = extract_links("See https://example.com/x/. Again http://example.com/x#frag");
    assert_eq!(links, vec!["https://example.com/x/".to_string()]);
    // The trailing period is trimmed before normalization.
    assert_eq!(
        extract_links("Read https://example.com/y."),
        vec!["https://example.com/y".to_string()]
    );
}

#[test]
fn fetched_links_become_ordered_deduplicated_sources_and_unfetched_stay_unfetched() {
    let fetched = vec![
        Source {
            url: "https://example.com/b".into(),
            title: "B".into(),
        },
        Source {
            url: "https://example.com/a".into(),
            title: "A".into(),
        },
        Source {
            url: "https://example.com/unused".into(),
            title: "Unused".into(),
        },
    ];
    let text = "\
Use [A](https://example.com/a) and https://example.com/missing.
Then [B again](http://example.com/b/#frag) and [A again](https://EXAMPLE.com/a/).

```text
https://example.com/a
```
";
    let c = citations(text, &fetched);
    assert_eq!(
        c.links,
        vec![
            anvil_core::ai::pair::Link {
                url: "https://example.com/a".into(),
                fetched: true,
                source_index: 0
            },
            anvil_core::ai::pair::Link {
                url: "https://example.com/missing".into(),
                fetched: false,
                source_index: -1
            },
            anvil_core::ai::pair::Link {
                url: "http://example.com/b/#frag".into(),
                fetched: true,
                source_index: 1
            },
        ]
    );
    assert_eq!(c.sources, vec![fetched[1].clone(), fetched[0].clone()]);
    assert!(!c.unsourced);
}

#[test]
fn an_answer_with_no_fetched_citation_is_unsourced() {
    let fetched = vec![Source {
        url: "https://example.com/a".into(),
        title: "A".into(),
    }];
    let c = citations("A plain answer with no links.", &fetched);
    assert!(c.unsourced);
    assert!(c.links.is_empty());
    assert!(c.sources.is_empty());

    let c = citations("See https://example.com/other only.", &fetched);
    assert!(c.unsourced);
    assert_eq!(c.links.len(), 1);
    assert!(!c.links[0].fetched);
    assert_eq!(c.links[0].source_index, -1);

    let c = citations("Fetched: https://example.com/a", &[]);
    assert!(c.unsourced);
    assert!(!c.links[0].fetched);

    let c = citations("`https://example.com/a`", &fetched);
    assert!(c.unsourced);
    assert!(c.links.is_empty());
}

#[test]
fn fetched_markdown_is_capped_at_a_char_boundary_with_a_note() {
    let short = "hello";
    assert_eq!(cap_fetched_markdown(short), short);

    let long = format!("é{}", "a".repeat(FETCHED_MARKDOWN_CAP));
    let capped = cap_fetched_markdown(&long);
    assert!(capped.contains("[truncated: page exceeded 40000 characters]"));
    let kept = capped.split("\n\n[truncated").next().unwrap();
    assert_eq!(kept.chars().count(), FETCHED_MARKDOWN_CAP);
    assert!(kept.starts_with('é'));
}

#[test]
fn parenthesized_markdown_links_match_fetched_pages() {
    let url = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    let fetched = vec![Source {
        url: url.into(),
        title: "Rust (programming language)".into(),
    }];
    let text = format!("See [Rust]({url}) for the language. Also {url}.");
    assert_eq!(
        extract_links(&format!("[Rust]({url})")),
        vec![url.to_string()]
    );
    let c = citations(&text, &fetched);
    assert_eq!(c.links.len(), 1, "{:?}", c.links);
    assert!(c.links[0].fetched);
    assert_eq!(c.links[0].source_index, 0);
    assert_eq!(c.sources.len(), 1);
    assert_eq!(c.sources[0].url, url);
    assert!(!c.unsourced);

    let balanced = "https://example.com/a_(b(c))d";
    let fetched = vec![Source {
        url: balanced.into(),
        title: "Nested".into(),
    }];
    let c = citations(&format!("[Nested]({balanced})"), &fetched);
    assert_eq!(c.links.len(), 1);
    assert!(c.links[0].fetched, "{:?}", c.links);
    assert!(!c.unsourced);
}
