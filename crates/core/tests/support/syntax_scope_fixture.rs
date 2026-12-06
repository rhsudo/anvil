//! The donor's `tests/fixtures/syntax-scope.ts`, mirrored for the parts its unit test uses. The donor file is not in
//! `tests/fixtures/`: its comments name the dropped host (`tests/fixtures/DROPPED.txt`). It is TypeScript that builds
//! its data, so the Rust tests rebuild the same strings here; nothing is regenerated or written.
//!
//! `scope_before`/`scope_after` (`src/scope.ts`) change a short function, a 66-line method, a 205-line function and
//! an `it` test. `store_before`/`store_after` (`src/store.rs`) change an `impl` block, a method, a trait, a `#[test]`
//! function and delete a line from `cleanup()`. `large_after` is 1,000 three-line functions.
//!
//! jsdiff's `structuredPatch` built the donor's patches; `hunks_of` and `patch_of` use `similar`'s Myers diff with the
//! same three lines of context. Each test that reads them asserts the hunk count or headers it expects.
#![allow(dead_code)]

use anvil_core::diff::gaps::{GapHunk, parse_patch};
use regex::Regex;

fn filler(prefix: &str, from: usize, count: usize) -> Vec<String> {
    (from..from + count)
        .map(|i| format!("{prefix}{i} = {i};"))
        .collect()
}
fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

pub fn scope_before() -> Vec<String> {
    let mut v = s(&[
        "// Scope fixture for #393.",
        "import { join } from 'node:path';",
        "",
        "export function resolvePaths(root: string, names: string[]): string[] {",
        "  const result: string[] = [];",
        "  for (const name of names) {",
        "    if (!name) continue;",
        "    result.push(join(root, name));",
        "  }",
        "  result.sort();",
        "  return result;",
        "}",
        "",
    ]);
    v.extend(filler("export const before", 0, 30));
    v.extend(s(&[
        "",
        "export class StoreBridge {",
        "  private items = new Map<string, number>();",
        "  flush(): number {",
        "    let total = 0;",
    ]));
    v.extend((0..60).map(|i| format!("    total += {i};")));
    v.extend(s(&["    return total;", "  }", "}", ""]));
    v.extend(filler("export const between", 0, 30));
    v.extend(s(&[
        "",
        "export function migrate(version: number): number {",
    ]));
    v.extend((0..200).map(|i| format!("  version = version + {i};")));
    v.extend(s(&["  return version;", "}", ""]));
    v.extend(filler("export const after", 0, 30));
    v.extend(s(&[
        "",
        "describe('resolvePaths', () => {",
        "  it('joins names', () => {",
        "    expect(resolvePaths('/r', ['a'])).toEqual(['/r/a']);",
        "  });",
        "});",
    ]));
    v
}

pub fn scope_after() -> Vec<String> {
    scope_before()
        .into_iter()
        .map(|line| match line.as_str() {
            "    result.push(join(root, name));" => {
                "    result.push(join(root, name.trim()));".into()
            }
            "    total += 30;" => "    total += 30 * 2;".into(),
            "  version = version + 120;" => "  version = version + 121;".into(),
            "    expect(resolvePaths('/r', ['a'])).toEqual(['/r/a']);" => {
                "    expect(resolvePaths('/r', [' a '])).toEqual(['/r/a']);".into()
            }
            _ => line,
        })
        .collect()
}

pub fn store_before() -> Vec<String> {
    let mut v = s(&[
        "use std::collections::HashMap;",
        "",
        "pub struct StoreBridge {",
        "    items: HashMap<String, u32>,",
        "}",
        "",
        "impl StoreBridge {",
        "    pub const LIMIT: usize = 64;",
        "",
        "    pub fn new() -> Self {",
        "        StoreBridge { items: HashMap::new() }",
        "    }",
        "",
        "    pub fn save(&mut self, key: &str, value: u32) -> bool {",
    ]);
    v.extend((0..40).map(|i| format!("        let step_{i} = value + {i};")));
    v.extend(s(&[
        "        self.items.insert(key.to_string(), value);",
        "        true",
        "    }",
        "}",
        "",
    ]));
    v.extend((0..20).map(|i| format!("const C_{i}: u32 = {i};")));
    v.extend(s(&[
        "",
        "pub trait Bridge {",
        "    fn send(&self, payload: &[u8]) -> usize;",
        "}",
        "",
    ]));
    v.extend((0..20).map(|i| format!("const D_{i}: u32 = {i};")));
    v.extend(s(&[
        "",
        "pub fn cleanup(store: &mut StoreBridge) {",
        "    store.items.clear();",
        "    println!(\"cleared\");",
        "    store.items.shrink_to_fit();",
        "}",
        "",
    ]));
    v.extend((0..20).map(|i| format!("const E_{i}: u32 = {i};")));
    v.extend(s(&[
        "",
        "#[cfg(test)]",
        "mod tests {",
        "    use super::*;",
        "",
        "    #[test]",
        "    fn saves_items() {",
        "        let mut store = StoreBridge::new();",
        "        assert!(store.save(\"a\", 1));",
        "    }",
        "}",
    ]));
    v
}

pub fn store_after() -> Vec<String> {
    store_before()
        .into_iter()
        .filter(|l| l != "    println!(\"cleared\");")
        .map(|line| match line.as_str() {
            "    pub const LIMIT: usize = 64;" => "    pub const LIMIT: usize = 128;".into(),
            "        self.items.insert(key.to_string(), value);" => {
                "        self.items.insert(key.to_owned(), value);".into()
            }
            "    fn send(&self, payload: &[u8]) -> usize;" => {
                "    fn send(&self, payload: &[u8], urgent: bool) -> usize;".into()
            }
            "        assert!(store.save(\"a\", 1));" => {
                "        assert!(store.save(\"a\", 2));".into()
            }
            _ => line,
        })
        .collect()
}

/// 1,000 three-line functions; the change is in `generated500`.
pub fn large_after() -> Vec<String> {
    (0..1000)
        .flat_map(|k| {
            let body = format!("  return input * {k} + {};", k % 7);
            let body = if body == "  return input * 500 + 3;" {
                "  return input * 500 + 4;".to_string()
            } else {
                body
            };
            [
                format!("export function generated{k}(input: number): number {{"),
                body,
                "}".into(),
            ]
        })
        .collect()
}

/// A Rust handler 60 lines long inside `mod api › impl ClientN`.
pub fn lazy_handler(i: usize) -> (Vec<String>, Vec<String>) {
    let mut before = vec![
        format!("// Lazy fixture {i} for #393."),
        "use std::fmt;".into(),
        "".into(),
        "mod api {".into(),
        format!("    pub struct Client{i};"),
        "".into(),
        format!("    impl Client{i} {{"),
        format!("        pub fn handler_{i}(&self) -> u32 {{"),
        "            let mut total = 0;".into(),
    ];
    before.extend((0..60).map(|k| format!("            total += {k};")));
    before.extend(s(&["            total", "        }", "    }", "}"]));
    let after = before
        .iter()
        .map(|l| {
            if l == "            total += 30;" {
                "            total += 30 * 2;".into()
            } else {
                l.clone()
            }
        })
        .collect();
    (before, after)
}

fn text(lines: &[String]) -> String {
    format!("{}\n", lines.join("\n"))
}

/// The text a host puts after a hunk header: the nearest definition line above the hunk, or nothing.
pub fn header_context(before: &[String], old_start: i64) -> String {
    let header_line = Regex::new(
        r"^\s*(?:(?:pub|export|public|private|protected|static|async)\s+)*(?:fn|function|class|impl|mod|struct|trait|interface|void|def)\b",
    )
    .unwrap();
    (0..=old_start - 2)
        .rev()
        .filter(|&i| i >= 0)
        .map(|i| &before[i as usize])
        .find(|l| header_line.is_match(l))
        .map_or(String::new(), |l| format!(" {l}"))
}

/// A patch of hunks with three lines of context, without file headers. With `headers`, each hunk header ends with
/// the enclosing line above the hunk (`@@ -8,7 +8,7 @@ pub fn handler_3(&self) -> u32 {`).
pub fn patch_of(before: &[String], after: &[String], headers: bool) -> String {
    let (b, a) = (text(before), text(after));
    let diff = similar::TextDiff::from_lines(&b, &a);
    let unified = diff.unified_diff().context_radius(3).to_string();
    let hunks = parse_patch(&unified);
    let mut out: Vec<String> = Vec::new();
    for hunk in &hunks {
        let olds = hunk
            .rows
            .iter()
            .filter(|r| r.kind != anvil_core::diff::gaps::RowKind::Add)
            .count();
        let news = hunk
            .rows
            .iter()
            .filter(|r| r.kind != anvil_core::diff::gaps::RowKind::Del)
            .count();
        let context = if headers {
            header_context(before, hunk.old_start)
        } else {
            String::new()
        };
        out.push(format!(
            "@@ -{},{olds} +{},{news} @@{context}",
            hunk.old_start, hunk.new_start
        ));
        for r in &hunk.rows {
            let sign = match r.kind {
                anvil_core::diff::gaps::RowKind::Add => '+',
                anvil_core::diff::gaps::RowKind::Del => '-',
                anvil_core::diff::gaps::RowKind::Context => ' ',
            };
            out.push(format!("{sign}{}", r.text));
        }
    }
    out.join("\n")
}

/// The hunks of a patch between two versions, as the gap model reads them.
pub fn hunks_of(before: &[String], after: &[String]) -> Vec<GapHunk> {
    parse_patch(&patch_of(before, after, false))
}
