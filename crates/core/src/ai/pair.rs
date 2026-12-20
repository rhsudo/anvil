//! Pair programmer's pure domain: its system prompt and code-example rule, manifest stack versions, attachment
//! formatting, tool-budget rules, citation checks and the fetched-Markdown cap. No I/O: the server reads the fixed
//! manifest files and passes their text here; repository source never enters any of these functions.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::search::normalize_url;

/// The fetched-Markdown cap per page sent to the model, in characters.
pub const FETCHED_MARKDOWN_CAP: usize = 40_000;

/// The fixed manifest files read at the repository root for stack versions (no source walk).
pub const MANIFEST_PATHS: [&str; 5] = [
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "rust-toolchain.toml",
];

/// Pair's system prompt: short, accurate, read-only, shows how without doing the work, and the code-example rule.
pub const SYSTEM_PROMPT: &str = "\
You are Pair, a read-only programmer pair.

Answer short and accurate. Lead with the answer, then the smallest explanation that makes it useful. Teach: show how \
to approach the problem without doing the work for the reader.

Never read repository source. You get only the reader's attached context, the stack's versions read by code from the \
repository's manifests, and the conversation. You have no file, shell or edit tools.

Code-example rule: a short, general code example of a technique is allowed when it helps explain the approach, written \
on made-up names. Never write code against the reader's repository, and never give a paste-ready fix. In a review, \
point at the problem without giving the fixed line.";

/// The link-extraction regex for bare URLs and autolinks.
static BARE_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'`]+"#).unwrap());
/// An inline table's `version = "..."`.
static INLINE_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"version\s*=\s*"([^"]+)""#).unwrap());

/// Who wrote one turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Reader,
    Pair,
}

impl Role {
    pub const ALL: [Role; 2] = [Role::Reader, Role::Pair];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Pair => "pair",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// Where one turn is. Reader turns are done. An answer is running while it streams, then done, stopped or error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnState {
    Done,
    Running,
    Stopped,
    Error,
}

impl TurnState {
    pub const ALL: [TurnState; 4] = [
        TurnState::Done,
        TurnState::Running,
        TurnState::Stopped,
        TurnState::Error,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TurnState::Done => "done",
            TurnState::Running => "running",
            TurnState::Stopped => "stopped",
            TurnState::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<TurnState> {
        TurnState::ALL.into_iter().find(|st| st.as_str() == s)
    }
}

/// One version found in a repository manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackVersion {
    pub manifest: String,
    pub name: String,
    pub version: String,
}

/// What the reader attached to a turn: a path, an optional 1-based line range (0 = none) and its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub text: String,
}

/// A fetched page (its URL and title) that the answer may cite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub url: String,
    pub title: String,
}

/// One link in an answer, outside code, with whether it was fetched for this answer and its source index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub url: String,
    pub fetched: bool,
    /// 0-based index into `sources`; -1 when not fetched.
    pub source_index: i32,
}

/// The citation check's typed result: links, ordered deduplicated sources, and whether the answer is unsourced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Citations {
    pub links: Vec<Link>,
    pub sources: Vec<Source>,
    pub unsourced: bool,
}

/// Pair's system prompt plus the per-answer tool-budget rules for the Settings › Pair limits.
pub fn system_prompt(max_searches: u32, max_fetches: u32) -> String {
    format!(
        "{}\n\n{}",
        SYSTEM_PROMPT,
        budget_rules(max_searches, max_fetches)
    )
}

/// The tool-budget and citation rules sent to the model for one answer.
pub fn budget_rules(max_searches: u32, max_fetches: u32) -> String {
    format!(
        "Your only tools are web_search(query) and web_fetch(url), working through Anvil's built-in search and \
         guarded fetch. This answer allows at most {max_searches} web_search call(s) and {max_fetches} web_fetch \
         call(s); a refused call counts against the budget, and the refusal says how much budget is left. Cite only \
         pages you fetched for this answer. Every link you write that was not fetched is marked unfetched, and an \
         answer that cites no fetched page is marked unsourced. Prefer a short answer with no tools when general \
         knowledge is enough."
    )
}

/// Turns a manifest's text into stack versions. Unknown paths (any repository source file) return nothing, so source
/// text can never become stack context.
pub fn manifest_versions(path: &str, text: &str) -> Vec<StackVersion> {
    match path.rsplit('/').next().unwrap_or(path) {
        "Cargo.toml" => cargo_versions(text),
        "package.json" => package_json_versions(text),
        "pyproject.toml" => pyproject_versions(text),
        "go.mod" => go_mod_versions(text),
        "rust-toolchain.toml" => rust_toolchain_versions(text),
        _ => Vec::new(),
    }
}

/// Parses every fixed manifest file given (path, text) into stack versions, in input order.
pub fn stack_versions(manifests: &[(String, String)]) -> Vec<StackVersion> {
    manifests
        .iter()
        .flat_map(|(path, text)| manifest_versions(path, text))
        .collect()
}

fn push(out: &mut Vec<StackVersion>, manifest: &str, name: &str, version: &str) {
    let name = name.trim();
    let version = version.trim();
    if !name.is_empty() && !version.is_empty() {
        out.push(StackVersion {
            manifest: manifest.to_owned(),
            name: name.to_owned(),
            version: version.to_owned(),
        });
    }
}

fn strip_comment(line: &str) -> &str {
    // Cut at the first `#` outside quotes.
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '"') | (None, '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') => return &line[..i],
            _ => {}
        }
    }
    line
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(s)
        .trim()
        .to_owned()
}

fn dep_pair(raw: &str) -> (String, String) {
    let raw = raw
        .trim()
        .trim_matches(|c| c == ',' || c == '"' || c == '\'');
    let cut = raw
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/')))
        .unwrap_or(raw.len());
    let name = raw[..cut].trim().to_owned();
    let version = raw[cut..].trim().to_owned();
    (name, version)
}

fn cargo_versions(text: &str) -> Vec<StackVersion> {
    const MANIFEST: &str = "Cargo.toml";
    let mut out = Vec::new();
    let mut section = String::new();
    let mut package_name = String::new();
    let mut package_version = String::new();
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            section = rest.trim_end_matches(']').trim().to_owned();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match section.as_str() {
            "package" | "workspace.package" => match key {
                "name" => package_name = unquote(value),
                "version" => package_version = unquote(value),
                "rust-version" => push(&mut out, MANIFEST, "rust", &unquote(value)),
                "edition" => push(&mut out, MANIFEST, "edition", &unquote(value)),
                _ => {}
            },
            "dependencies" | "dev-dependencies" | "build-dependencies" => {
                let version = if value.starts_with('{') {
                    INLINE_VERSION
                        .captures(value)
                        .map(|c| c[1].to_owned())
                        .unwrap_or_default()
                } else {
                    unquote(value)
                };
                push(&mut out, MANIFEST, key, &version);
            }
            _ => {}
        }
    }
    if !package_name.is_empty() && !package_version.is_empty() {
        out.insert(
            0,
            StackVersion {
                manifest: MANIFEST.to_owned(),
                name: package_name,
                version: package_version,
            },
        );
    }
    out
}

fn package_json_versions(text: &str) -> Vec<StackVersion> {
    const MANIFEST: &str = "package.json";
    let mut out = Vec::new();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return out;
    };
    if let (Some(name), Some(version)) = (
        value.get("name").and_then(|v| v.as_str()),
        value.get("version").and_then(|v| v.as_str()),
    ) {
        push(&mut out, MANIFEST, name, version);
    }
    if let Some(engines) = value.get("engines").and_then(|v| v.as_object()) {
        for (name, version) in engines {
            if let Some(version) = version.as_str() {
                push(&mut out, MANIFEST, name, version);
            }
        }
    }
    for key in ["dependencies", "devDependencies", "peerDependencies"] {
        if let Some(deps) = value.get(key).and_then(|v| v.as_object()) {
            for (name, version) in deps {
                if let Some(version) = version.as_str() {
                    push(&mut out, MANIFEST, name, version);
                }
            }
        }
    }
    out
}

fn pyproject_versions(text: &str) -> Vec<StackVersion> {
    const MANIFEST: &str = "pyproject.toml";
    let mut out = Vec::new();
    let mut section = String::new();
    let mut project_name = String::new();
    let mut project_version = String::new();
    let mut in_deps = false;
    let mut deps_buf = String::new();
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if in_deps {
            deps_buf.push(' ');
            deps_buf.push_str(line);
            if line.contains(']') {
                in_deps = false;
                for dep in deps_buf.split(',') {
                    let (name, version) = dep_pair(dep);
                    push(&mut out, MANIFEST, &name, &version);
                }
                deps_buf.clear();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            section = rest.trim_end_matches(']').trim().to_owned();
            continue;
        }
        if section != "project" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "name" => project_name = unquote(value),
            "version" => project_version = unquote(value),
            "requires-python" => push(&mut out, MANIFEST, "python", &unquote(value)),
            "dependencies" if value.starts_with('[') => {
                if value.contains(']') {
                    let inner = value.trim_start_matches('[').trim_end_matches(']');
                    for dep in inner.split(',') {
                        let (name, version) = dep_pair(dep);
                        push(&mut out, MANIFEST, &name, &version);
                    }
                } else {
                    deps_buf = value.trim_start_matches('[').to_owned();
                    in_deps = true;
                }
            }
            _ => {}
        }
    }
    if !project_name.is_empty() && !project_version.is_empty() {
        out.insert(
            0,
            StackVersion {
                manifest: MANIFEST.to_owned(),
                name: project_name,
                version: project_version,
            },
        );
    }
    out
}

fn go_mod_versions(text: &str) -> Vec<StackVersion> {
    const MANIFEST: &str = "go.mod";
    let mut out = Vec::new();
    let mut in_require = false;
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if in_require {
            if line == ")" {
                in_require = false;
                continue;
            }
            let mut parts = line.split_whitespace();
            if let (Some(name), Some(version)) = (parts.next(), parts.next()) {
                push(&mut out, MANIFEST, name, version);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("require") {
            let rest = rest.trim();
            if rest == "(" {
                in_require = true;
                continue;
            }
            let mut parts = rest.split_whitespace();
            if let (Some(name), Some(version)) = (parts.next(), parts.next()) {
                push(&mut out, MANIFEST, name, version);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("go ") {
            push(&mut out, MANIFEST, "go", rest.trim());
        } else if let Some(rest) = line.strip_prefix("toolchain ") {
            push(&mut out, MANIFEST, "toolchain", rest.trim());
        }
    }
    out
}

fn rust_toolchain_versions(text: &str) -> Vec<StackVersion> {
    const MANIFEST: &str = "rust-toolchain.toml";
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "channel" {
            push(&mut out, MANIFEST, "rust", &unquote(value));
        }
    }
    out
}

/// Formats stack versions for the model's context.
pub fn format_stack_versions(versions: &[StackVersion]) -> String {
    if versions.is_empty() {
        return "Stack versions (from repository manifests): none found.".to_owned();
    }
    let mut out = String::from("Stack versions (from repository manifests only):\n");
    for v in versions {
        out.push_str(&format!("- {}: {} {}\n", v.manifest, v.name, v.version));
    }
    out
}

fn line_label(attachment: &Attachment) -> String {
    if attachment.start_line > 0 && attachment.end_line >= attachment.start_line {
        format!(
            "{} (lines {}-{})",
            attachment.path, attachment.start_line, attachment.end_line
        )
    } else if attachment.start_line > 0 {
        format!("{} (from line {})", attachment.path, attachment.start_line)
    } else {
        attachment.path.clone()
    }
}

/// Formats the reader's attachments for the model prompt. Only the attachments given are included; nothing is read
/// from disk.
pub fn format_attachments(attachments: &[Attachment]) -> String {
    if attachments.is_empty() {
        return String::new();
    }
    let mut out = String::from("Attachments the reader included (the only repository context):\n");
    for attachment in attachments {
        out.push_str(&format!("\n### {}\n```\n", line_label(attachment)));
        out.push_str(&attachment.text);
        if !attachment.text.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("```\n");
    }
    out
}

/// The reader's turn as the model reads it: attachments, then stack versions, then the question.
pub fn user_message(text: &str, attachments: &[Attachment], stack: &[StackVersion]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !stack.is_empty() {
        parts.push(format_stack_versions(stack));
    }
    let attached = format_attachments(attachments);
    if !attached.is_empty() {
        parts.push(attached);
    }
    parts.push(format!("Reader: {}", text.trim()));
    parts.join("\n\n")
}

/// Caps one fetched page's Markdown for the model at [`FETCHED_MARKDOWN_CAP`] characters, at a char boundary, with a
/// truncation note.
pub fn cap_fetched_markdown(text: &str) -> String {
    if text.chars().count() <= FETCHED_MARKDOWN_CAP {
        return text.to_owned();
    }
    let cut: String = text.chars().take(FETCHED_MARKDOWN_CAP).collect();
    format!("{cut}\n\n[truncated: page exceeded {FETCHED_MARKDOWN_CAP} characters]")
}

/// Strips fenced code blocks and inline code from `text`, returning only prose segments paired with their offsets.
fn prose_segments(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let fence_prefix = trimmed
            .chars()
            .take_while(|&c| c == '`' || c == '~')
            .collect::<String>();
        if let Some((ch, len)) = fence {
            if fence_prefix.len() >= len && fence_prefix.chars().all(|c| c == ch) {
                fence = None;
            }
            offset += line.len();
            continue;
        }
        if fence_prefix.len() >= 3 && fence_prefix.chars().all(|c| c == '`' || c == '~') {
            let ch = fence_prefix.chars().next().unwrap();
            fence = Some((ch, fence_prefix.len()));
            offset += line.len();
            continue;
        }
        // Split around inline code spans on this line, using matching backtick runs.
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut segment_start = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let run = line[i..].chars().take_while(|&c| c == '`').count();
                if segment_start < i {
                    out.push((offset + segment_start, &line[segment_start..i]));
                }
                let search_from = i + run;
                if let Some(rel) = line[search_from..].find(&"`".repeat(run)) {
                    i = search_from + rel + run;
                } else {
                    i = line.len();
                }
                segment_start = i;
                continue;
            }
            i += 1;
            while i < bytes.len() && !line.is_char_boundary(i) {
                i += 1;
            }
        }
        if segment_start < line.len() {
            out.push((offset + segment_start, &line[segment_start..]));
        }
        offset += line.len();
    }
    out
}

/// After a Markdown link's destination: skip whitespace and an optional quoted title, then the closing `)`.
fn finish_after_dest(segment: &str, pos: usize) -> Option<usize> {
    let bytes = segment.as_bytes();
    let mut k = pos;
    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    if k < bytes.len() && (bytes[k] == b'"' || bytes[k] == b'\'') {
        let quote = bytes[k];
        k += 1;
        while k < bytes.len() && bytes[k] != quote {
            k += 1;
        }
        if k >= bytes.len() {
            return None;
        }
        k += 1;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
    }
    (k < bytes.len() && bytes[k] == b')').then_some(k + 1)
}

/// Finds `[text](destination "title")` links, keeping balanced parentheses inside a bare destination (for example
/// `https://en.wikipedia.org/wiki/Rust_(programming_language)`). Returns `(start, end, url)` in order.
fn markdown_links(segment: &str) -> Vec<(usize, usize, String)> {
    let bytes = segment.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'[' {
            i += 1;
            continue;
        }
        let Some(close_rel) = segment[i + 1..].find("](") else {
            i += 1;
            continue;
        };
        let mut j = i + 1 + close_rel + 2;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'<' {
            let content_start = j + 1;
            let Some(gt_rel) = segment[content_start..].find('>') else {
                i += 1;
                continue;
            };
            let url = segment[content_start..content_start + gt_rel].to_owned();
            let Some(end) = finish_after_dest(segment, content_start + gt_rel + 1) else {
                i += 1;
                continue;
            };
            out.push((i, end, trim_url_tail(&url).to_owned()));
            i = end;
            continue;
        }
        let start = j;
        let mut depth = 0usize;
        let mut dest_end = None;
        let mut link_end = None;
        let mut k = j;
        while k < bytes.len() {
            let c = segment[k..].chars().next().expect("char boundary");
            let len = c.len_utf8();
            if c == '\\' {
                k += len;
                if k < bytes.len() {
                    k += segment[k..].chars().next().map_or(0, char::len_utf8);
                }
                continue;
            }
            if c.is_whitespace() && depth == 0 {
                dest_end = Some(k);
                break;
            }
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    dest_end = Some(k);
                    link_end = Some(k + 1);
                    break;
                }
                ')' => depth -= 1,
                _ => {}
            }
            k += len;
        }
        let Some(dest_end) = dest_end else {
            i += 1;
            continue;
        };
        let url = segment[start..dest_end].to_owned();
        let end = match link_end {
            Some(end) => end,
            None => match finish_after_dest(segment, dest_end) {
                Some(end) => end,
                None => {
                    i += 1;
                    continue;
                }
            },
        };
        out.push((i, end, trim_url_tail(&url).to_owned()));
        i = end;
    }
    out
}

fn trim_url_tail(url: &str) -> &str {
    let mut end = url.len();
    loop {
        let Some(c) = url[..end].chars().last() else {
            break;
        };
        let unbalanced =
            c == ')' && url[..end].matches(')').count() > url[..end].matches('(').count();
        if matches!(c, '.' | ',' | ';' | ':' | '!' | '?') || unbalanced {
            end -= c.len_utf8();
        } else {
            break;
        }
    }
    &url[..end]
}

/// Extracts HTTP(S) links outside fenced and inline code, in first-appearance order, deduplicated by normalized URL.
pub fn extract_links(text: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for (offset, segment) in prose_segments(text) {
        let mut occupied: Vec<(usize, usize)> = Vec::new();
        for (start, end, url) in markdown_links(segment) {
            let url = url.trim().to_owned();
            if normalize_url(&url).is_some() {
                occupied.push((start, end));
                found.push((offset + start, url));
            }
        }
        for m in BARE_URL.find_iter(segment) {
            if occupied
                .iter()
                .any(|&(start, end)| m.start() >= start && m.start() < end)
            {
                continue;
            }
            let url = trim_url_tail(m.as_str()).trim().to_owned();
            if normalize_url(&url).is_some() {
                found.push((offset + m.start(), url));
            }
        }
    }
    found.sort_by_key(|(pos, _)| *pos);
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (_, url) in found {
        let Some(key) = normalize_url(&url) else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        if !seen.contains(&key) {
            seen.push(key);
            out.push(url);
        }
    }
    out
}

fn url_key(url: &str) -> Option<String> {
    normalize_url(url).map(|u| u.to_ascii_lowercase())
}

/// Checks an answer's links against the pages fetched for this answer. Only fetched pages may become sources;
/// unfetched links stay as links with `fetched = false` and `source_index = -1`; an answer with no fetched cited page
/// is `unsourced`. Returns typed data only: rendering belongs to the UI.
pub fn citations(text: &str, fetched: &[Source]) -> Citations {
    let fetched_by_key: HashMap<String, usize> = fetched
        .iter()
        .enumerate()
        .filter_map(|(i, s)| url_key(&s.url).map(|k| (k, i)))
        .collect();
    let mut links = Vec::new();
    let mut sources: Vec<Source> = Vec::new();
    let mut source_keys: Vec<String> = Vec::new();
    for url in extract_links(text) {
        let key = url_key(&url);
        let matched = key.as_ref().and_then(|k| fetched_by_key.get(k)).copied();
        match matched {
            Some(i) if key.is_some() => {
                let k = key.unwrap();
                let source_index = match source_keys.iter().position(|existing| existing == &k) {
                    Some(index) => index,
                    None => {
                        let page = fetched[i].clone();
                        source_keys.push(k);
                        sources.push(page);
                        sources.len() - 1
                    }
                };
                links.push(Link {
                    url,
                    fetched: true,
                    source_index: source_index as i32,
                });
            }
            _ => links.push(Link {
                url,
                fetched: false,
                source_index: -1,
            }),
        }
    }
    let unsourced = sources.is_empty();
    Citations {
        links,
        sources,
        unsourced,
    }
}
