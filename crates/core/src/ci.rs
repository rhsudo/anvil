//! A CI job's log, read for what failed: each failing Rust test (`cargo test`) and Playwright spec (its list
//! reporter), with where and why, so a reader sees them without scrolling through the whole log.

use regex::Regex;
use std::sync::LazyLock;

/// One failing test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The test's name (Rust) or title (Playwright).
    pub test: String,
    /// `file:line:col` where it failed: the panic, or the spec line that threw.
    pub location: String,
    /// What it said, a few lines at most.
    pub error: String,
}

/// Forgejo's timestamp before each line (`2026-12-12T05:48:08.2649280Z `).
static STAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z ?").expect("valid"));
/// A Playwright failure's header: `  1) e2e/inbox.spec.ts:39:1 › threads: …`.
static SPEC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\d+\) (\S+:\d+:\d+) › (.+?)\s*(─+)?\s*$").expect("valid"));
/// A Rust failure's header: `---- name stdout ----`.
static RUST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^---- (\S+) stdout ----$").expect("valid"));
static PANIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"panicked at (\S+:\d+:\d+):$").expect("valid"));
/// A stack line: `at fn (/abs/path/e2e/x.spec.ts:108:9)` or `at /abs/path/e2e/x.spec.ts:108:9`.
static AT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*at .*?(\S+:\d+:\d+)\)?$").expect("valid"));
/// A code frame line: `  263 | …` or `> 263 | …`, or its caret line `      |  ^`.
static FRAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*>?\s*\d*\s*\|").expect("valid"));

/// At most this many lines of a failure's message.
const ERROR_LINES: usize = 8;

/// The failing tests in `log`, in the order they are reported, each once (a retried spec is listed again by
/// Playwright).
pub fn failures(log: &str) -> Vec<Failure> {
    let owned: Vec<String> = log
        .lines()
        .map(|l| STAMP.replace(l, "").into_owned())
        .collect();
    let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
    let mut out: Vec<Failure> = vec![];
    for (i, line) in lines.iter().enumerate() {
        let rest = &lines[i + 1..];
        let found = match RUST.captures(line) {
            Some(c) => Some(rust(&c[1], rest)),
            None => SPEC.captures(line).map(|c| spec(&c[1], &c[2], rest)),
        };
        if let Some(f) = found
            && !out.iter().any(|o| o.test == f.test)
        {
            out.push(f);
        }
    }
    out
}

/// A Rust test's block: up to the next block or the summary.
fn rust(name: &str, rest: &[&str]) -> Failure {
    let block = rest
        .iter()
        .take_while(|l| !RUST.is_match(l) && l.trim() != "failures:")
        .copied();
    let (mut location, mut error) = (String::new(), vec![]);
    let mut after_panic = false;
    for l in block {
        if let Some(c) = PANIC.captures(l) {
            location = c[1].to_owned();
            after_panic = true;
        } else if after_panic && !l.starts_with("note: ") && !l.trim().is_empty() {
            error.push(l.trim_end());
        }
    }
    Failure {
        test: name.to_owned(),
        location,
        error: error
            .into_iter()
            .take(ERROR_LINES)
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// A Playwright failure's block: up to the next failure or the run's summary.
fn spec(header: &str, title: &str, rest: &[&str]) -> Failure {
    let file = header.split(':').next().unwrap_or_default();
    let block: Vec<&str> = rest
        .iter()
        .take_while(|l| !SPEC.is_match(l) && !l.trim_start().starts_with("Retry #"))
        .take_while(|l| !is_summary(l))
        .copied()
        .collect();
    // The last stack line in the spec's own file: the test's line, not a helper's.
    let location = block
        .iter()
        .rev()
        .filter_map(|l| AT.captures(l).map(|c| c[1].to_owned()))
        .find(|at| at.contains(file))
        .map_or_else(
            || header.to_owned(),
            |at| at[at.find(file).unwrap_or(0)..].to_owned(),
        );
    let error: Vec<&str> = block
        .iter()
        .map(|l| l.trim())
        .take_while(|l| !l.starts_with("Call log:") && !l.starts_with("Error Context:"))
        .filter(|l| !l.is_empty() && !FRAME.is_match(l) && !AT.is_match(l))
        .take(ERROR_LINES)
        .collect();
    Failure {
        test: title.to_owned(),
        location,
        error: error.join("\n"),
    }
}

/// Playwright's closing lines: `  3 failed`, `  98 passed (7.3m)`, `  1 flaky`.
fn is_summary(line: &str) -> bool {
    let mut words = line.split_whitespace();
    matches!(
        (words.next().map(|n| n.parse::<u32>().is_ok()), words.next()),
        (
            Some(true),
            Some("failed" | "passed" | "flaky" | "skipped" | "did")
        )
    )
}

/// The failures as markdown, for a job log's answer: `none found` when the log names none.
pub fn markdown(failures: &[Failure]) -> String {
    if failures.is_empty() {
        return "## Failing tests\n\nNone found in this log.\n".into();
    }
    let mut md = format!("## Failing tests ({})\n", failures.len());
    for f in failures {
        md += &format!(
            "\n### {}\n\n`{}`\n\n{}\n",
            f.test,
            f.location,
            fence(&f.error)
        );
    }
    md
}

/// `text` in a code fence longer than any backtick run in it, so nothing in it (a CI log is untrusted) can close it.
pub fn fence(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let ticks = "`".repeat(longest.max(2) + 1);
    format!("{ticks}\n{text}\n{ticks}")
}
