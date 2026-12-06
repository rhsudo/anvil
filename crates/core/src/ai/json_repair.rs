//! Tolerant parsing for JSON written by a model, ported from the donor's `lib/json-repair.ts`. Valid JSON is parsed as
//! is. Only text the strict parser rejects is repaired, for the breakage models produce in practice:
//! - prose or Markdown fences around the object,
//! - unescaped double quotes inside strings, such as code like `CMD ["node", "-v"]`,
//! - raw newlines, tabs and invalid escapes such as `\$` inside strings,
//! - comments and trailing commas,
//! - truncated output, which is closed so complete fields survive.
//!
//! Works on bytes: every structural character is ASCII, and UTF-8 continuation bytes never equal one.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Object,
    Array,
}

/// The JSON object in a response: the text from the first `{` to its matching `}`, without fences or prose.
pub fn extract_json_object(text: &str) -> String {
    let Some(start) = text.find('{') else {
        return text.trim().to_string();
    };
    let b = text.as_bytes();
    let (mut depth, mut in_string, mut escaped) = (0i32, false, false);
    for i in start..b.len() {
        let c = b[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
            }
            continue;
        }
        match c {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    let candidate = &text[start..=i];
                    // A quote miscount can end the scan early. Prefer the last brace when this one is not valid JSON.
                    let end = text.rfind('}').unwrap_or(i);
                    if end > i && serde_json::from_str::<Value>(candidate).is_err() {
                        return text[start..=end].to_string();
                    }
                    return candidate.to_string();
                }
            }
            _ => {}
        }
    }
    // Unbalanced quotes or truncation: keep through the last brace, without trailing prose or fences.
    match text.rfind('}') {
        Some(end) if end > start => text[start..=end].trim().to_string(),
        _ => text[start..].trim().to_string(),
    }
}

static KEY_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^"(?:[^"\\\n]|\\.)*"\s*:"#).unwrap());
static VALUE_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^(?:["{\[\]\-0-9]|true\b|false\b|null\b)"#).unwrap());
static DANGLING_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#",?\s*"(?:[^"\\]|\\.)*"$"#).unwrap());

/// Text without leading whitespace and comments.
fn skip_trivia(text: &str) -> &str {
    let mut rest = text.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("//") {
            rest = after
                .find('\n')
                .map_or("", |n| &after[n + 1..])
                .trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .find("*/")
                .map_or("", |n| &after[n + 2..])
                .trim_start();
        } else {
            return rest;
        }
    }
}

/// Whether a quote at `i` ends the current string, judged by what a valid document needs next.
fn closes_string(text: &str, i: usize, frame: Option<Frame>, is_key: bool) -> bool {
    let rest = skip_trivia(&text[i + 1..]);
    let Some(next) = rest.bytes().next() else {
        return true;
    };
    if is_key {
        return next == b':';
    }
    let after_comma = (next == b',').then(|| skip_trivia(&rest[1..]));
    match frame {
        Some(Frame::Object) => {
            next == b'}' || after_comma.is_some_and(|a| KEY_START.is_match(a) || a.starts_with('}'))
        }
        Some(Frame::Array) => next == b']' || after_comma.is_some_and(|a| VALUE_START.is_match(a)),
        None => true,
    }
}

fn drop_trailing_comma(out: &mut Vec<u8>) {
    let kept = out.trim_ascii_end().len();
    if kept > 0 && out[kept - 1] == b',' {
        out.truncate(kept - 1);
    }
}

/// Repairs common model breakage. The result is valid JSON when the damage is one of the documented kinds.
pub fn repair_json(input: &str) -> String {
    let text = extract_json_object(input);
    let b = text.as_bytes();
    let mut stack: Vec<Frame> = vec![];
    // For objects: whether the next string is a key.
    let mut expect_key: Vec<bool> = vec![];
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let (mut in_string, mut is_key) = (false, false);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let frame = stack.last().copied();
        if in_string {
            if c == b'\\' {
                let n = b.get(i + 1).copied();
                if let Some(n) = n.filter(|n| b"\"\\/bfnrt".contains(n)) {
                    out.extend([c, n]);
                    i += 1;
                } else if n == Some(b'u')
                    && b.len() >= i + 6
                    && b[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit)
                {
                    out.extend(&b[i..i + 6]);
                    i += 5;
                } else {
                    out.extend(b"\\\\");
                }
            } else if c == b'"' {
                if closes_string(&text, i, frame, is_key) {
                    in_string = false;
                    out.push(c);
                } else {
                    out.extend(b"\\\"");
                }
            } else if c == b'\n' {
                out.extend(b"\\n");
            } else if c == b'\r' {
                out.extend(b"\\r");
            } else if c == b'\t' {
                out.extend(b"\\t");
            } else if c < b' ' {
                out.extend(format!("\\u{c:04x}").bytes());
            } else {
                out.push(c);
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => {
                in_string = true;
                is_key = frame == Some(Frame::Object) && expect_key.last() == Some(&true);
                out.push(c);
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                continue;
            }
            b'{' | b'[' => {
                stack.push(if c == b'{' {
                    Frame::Object
                } else {
                    Frame::Array
                });
                expect_key.push(c == b'{');
                out.push(c);
            }
            b'}' | b']' => {
                drop_trailing_comma(&mut out);
                stack.pop();
                expect_key.pop();
                out.push(c);
            }
            _ => {
                if frame == Some(Frame::Object) && (c == b':' || c == b',') {
                    *expect_key.last_mut().unwrap() = c == b',';
                }
                out.push(c);
            }
        }
        i += 1;
    }
    let mut out = String::from_utf8(out).unwrap_or_default();
    // Truncated output: close the open string and containers, dropping a dangling key or separator.
    if in_string {
        out.push('"');
    }
    if !stack.is_empty() {
        out.truncate(out.trim_end().len());
        if stack.last() == Some(&Frame::Object)
            && expect_key.last() == Some(&true)
            && out.ends_with('"')
        {
            out = DANGLING_KEY.replace(&out, "").into_owned();
        }
        out.truncate(out.trim_end().len());
        if out.ends_with(':') {
            out.push_str("null");
        } else if out.ends_with(',') {
            out.pop();
        }
        for frame in stack.iter().rev() {
            out.push(if *frame == Frame::Object { '}' } else { ']' });
        }
    }
    out
}

/// Parses a model's JSON response, repairing it when strict parsing fails. Returns the strict parser's error.
pub fn parse_model_json(text: &str) -> Result<Value, serde_json::Error> {
    let extracted = extract_json_object(text);
    serde_json::from_str(&extracted)
        .or_else(|error| serde_json::from_str(&repair_json(text)).map_err(|_| error))
}

/// A short excerpt around a parse error's position, JSON-quoted, for messages and logs.
pub fn json_error_excerpt(text: &str, error: &serde_json::Error, radius: usize) -> Option<String> {
    if error.line() == 0 {
        return None;
    }
    let extracted = extract_json_object(text);
    let line_start: usize = extracted
        .split_inclusive('\n')
        .take(error.line() - 1)
        .map(str::len)
        .sum();
    let position = line_start + error.column().saturating_sub(1);
    let chars: Vec<(usize, char)> = extracted.char_indices().collect();
    let at = chars
        .iter()
        .position(|(o, _)| *o >= position)
        .unwrap_or(chars.len());
    let excerpt: String = chars[at.saturating_sub(radius)..(at + radius).min(chars.len())]
        .iter()
        .map(|(_, c)| c)
        .collect();
    serde_json::to_string(&excerpt).ok()
}
