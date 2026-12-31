//! What a diff hides and what it never does, through Anvil's API on a Local PR of a real Git repository.

use std::path::Path;

use serde_json::{Value, json};

use crate::local_prs::{self, git};
use crate::support;

/// A Local PR whose branch turns each file's first text into its second (none: the file isn't there).
struct Pr {
    s: local_prs::Setup,
    pr: Value,
}

type Files<'a> = &'a [(&'a str, Option<&'a str>, Option<&'a str>)];

fn write(repo: &Path, path: &str, text: Option<&str>) {
    let at = repo.join(path);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    match text {
        Some(text) => std::fs::write(at, text).unwrap(),
        None if at.exists() => std::fs::remove_file(at).unwrap(),
        None => {}
    }
}

impl Pr {
    async fn of(files: Files<'_>) -> Self {
        let s = local_prs::setup().await;
        let r = s.dir.path().join("less");
        std::fs::create_dir(&r).unwrap();
        git(&r, &["init", "-q", "-b", "main"]);
        git(&r, &["config", "user.name", "T"]);
        git(&r, &["config", "user.email", "t@example.com"]);
        git(&r, &["config", "core.excludesFile", "/dev/null"]);
        for (path, before, _) in files {
            write(&r, path, *before);
        }
        git(&r, &["add", "."]);
        git(&r, &["commit", "-qm", "base"]);
        git(&r, &["checkout", "-qb", "feature"]);
        for (path, _, after) in files {
            write(&r, path, *after);
        }
        git(&r, &["add", "-A", "."]);
        git(&r, &["commit", "-qm", "change"]);
        let path = r.canonicalize().unwrap().display().to_string();
        let made = s
            .prs()
            .send(anvil_server::local::prs::Create {
                repo: path.clone(),
                head: "feature".into(),
                base: "main".into(),
                title: "Feature".into(),
                body: String::new(),
            })
            .await
            .unwrap()
            .unwrap();
        let pr = json!({"local": {"path": path}, "index": made.number});
        Self { s, pr }
    }

    async fn call(&self, method: &str, mut body: Value) -> Value {
        body["pr"] = self.pr.clone();
        let (status, v) = support::call(&self.s.base, method, body.clone()).await;
        assert_eq!(status, 200, "{method} {body}: {v}");
        v
    }

    /// A file with every quiet kind hidden and moved lines dimmed.
    async fn file(&self, path: &str) -> Value {
        self.hiding(path, all()).await
    }

    async fn hiding(&self, path: &str, quiet: Value) -> Value {
        self.call(
            "PrService/GetFileParts",
            json!({"path": path, "structure": true, "moves": true, "quiet": quiet}),
        )
        .await
    }
}

fn all() -> Value {
    json!({"whitespace": true, "formatting": true, "comments": true, "imports": true, "sortedImports": true})
}

fn hunks(file: &Value) -> Vec<&Value> {
    file["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.get("hunk"))
        .collect()
}

/// The lines a file's hunks dim: `quietLines` or `movedLines`.
fn dimmed(file: &Value, field: &str) -> Vec<String> {
    let mut lines: Vec<String> = hunks(file)
        .iter()
        .flat_map(|h| h[field].as_array().cloned().unwrap_or_default())
        .map(|l| l.as_str().unwrap().to_owned())
        .collect();
    lines.sort();
    lines.dedup();
    lines
}

/// The words of each hunk's bar; empty for a hunk that shows.
fn bars(file: &Value) -> Vec<&str> {
    hunks(file)
        .iter()
        .map(|h| h["noiseLabel"].as_str().unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn hidden_characters_and_sensitive_files_always_show() {
    let yaml = ("# one\non: push\n", "# two\non: push\n");
    let rust = ("// one\nfn a() {}\n", "// two\nfn a() {}\n");
    let price = "export function totalPrice(items: { price: number; count: number }[], tax: number) {\n  let total = 0;\n  for (const item of items) {\n    total += item.price * item.count;\n  }\n  return Math.round(total * (1 + tax) * 100) / 100;\n}\n";
    let sum = "export function sumOfSquares(numbers: number[], start: number) {\n  let sum = start;\n  for (const n of numbers) {\n    sum += n * n; // squared\u{200B}\n  }\n  return Math.round(sum * 1000) / 1000 + numbers.length;\n}\n";
    let gap = "\nconst x = 1;".repeat(12);
    let bidi = |one: &str, two: &str| format!("// {one}{gap}\n// {two}\nconst y = 2;\n");
    let from = format!("export const a = 1;\n\n{price}\n{sum}");
    let to = format!("export const b = 2;\n\n{price}\n{sum}");
    let (bidi_before, bidi_after) = (bidi("a", "b"), bidi("a\u{202E}", "c"));
    let keep = "export const b = 2;\n";
    let p = Pr::of(&[
        (".forgejo/workflows/main.yml", Some(yaml.0), Some(yaml.1)),
        ("docs/main.yml", Some(yaml.0), Some(yaml.1)),
        ("crates/server/src/access.rs", Some(rust.0), Some(rust.1)),
        ("crates/server/src/other.rs", Some(rust.0), Some(rust.1)),
        ("src/bidi.ts", Some(&bidi_before), Some(&bidi_after)),
        ("src/from.ts", Some(&from), Some("export const a = 1;\n")),
        ("src/to.ts", Some(keep), Some(&to)),
    ])
    .await;
    p.call("PrService/GetPr", json!({})).await;

    // The same edited comment is a bar in an ordinary file, and code in a sensitive one.
    for (sensitive, ordinary) in [
        (".forgejo/workflows/main.yml", "docs/main.yml"),
        ("crates/server/src/access.rs", "crates/server/src/other.rs"),
    ] {
        let r = p.file(ordinary).await;
        assert_eq!(bars(&r), ["Comments only"], "{ordinary}: {r}");
        let r = p.file(sensitive).await;
        assert_eq!(bars(&r), [""], "{sensitive}: {r}");
        assert!(dimmed(&r, "quietLines").is_empty(), "{sensitive}: {r}");
        assert!(r.get("noise").is_none(), "{sensitive}: {r}");
    }

    // A comment that turns the text's direction shows; the ordinary one further down stays a bar.
    let r = p.file("src/bidi.ts").await;
    assert_eq!(bars(&r), ["", "Comments only"], "{r}");

    // Two functions moved: their lines are dimmed on both sides, but the one with a zero-width character.
    p.call("PrService/GetMoves", json!({})).await;
    for (path, side) in [("src/from.ts", "b"), ("src/to.ts", "a")] {
        let r = p.file(path).await;
        let moved = dimmed(&r, "movedLines");
        let has = |line: usize| moved.contains(&format!("{side}{line}"));
        assert!(has(4) && has(6) && has(13), "{path}: {moved:?}");
        assert!(!has(14), "{path}: {moved:?}");
        assert!(has(16), "{path}: {moved:?}");
    }
}

#[tokio::test]
async fn code_moved_into_a_sensitive_file_is_not_dimmed() {
    let price = "export function totalPrice(items: { price: number; count: number }[], tax: number) {\n  let total = 0;\n  for (const item of items) {\n    total += item.price * item.count;\n  }\n  return Math.round(total * (1 + tax) * 100) / 100;\n}\n";
    let from = format!("export const a = 1;\n\n{price}");
    let to = format!("export const b = 2;\n\n{price}");
    let p = Pr::of(&[
        ("src/from.ts", Some(&from), Some("export const a = 1;\n")),
        ("src/auth/to.ts", Some("export const b = 2;\n"), Some(&to)),
    ])
    .await;
    p.call("PrService/GetPr", json!({})).await;
    p.call("PrService/GetMoves", json!({})).await;
    let from = p.file("src/from.ts").await;
    assert!(!dimmed(&from, "movedLines").is_empty(), "{from}");
    let to = p.file("src/auth/to.ts").await;
    assert!(dimmed(&to, "movedLines").is_empty(), "{to}");
    // The note that leads to the other end stays.
    assert!(hunks(&to)[0]["moveNotes"][0]["text"].is_string(), "{to}");
}

#[tokio::test]
async fn sorted_imports_fold_only_where_order_never_matters() {
    let sorted = [
        ("a.rs", "use b::B;\nuse a::A;\n", "use a::A;\nuse b::B;\n"),
        (
            "A.java",
            "import b.B;\nimport a.A;\n",
            "import a.A;\nimport b.B;\n",
        ),
        ("A.cs", "using B;\nusing A;\n", "using A;\nusing B;\n"),
        (
            "a.go",
            "package a\n\nimport (\n\t\"os\"\n\t\"fmt\"\n)\n",
            "package a\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n",
        ),
    ];
    let shown = [
        (
            "a.ts",
            "import { b } from './b';\nimport { a } from './a';\n",
            "import { a } from './a';\nimport { b } from './b';\n",
        ),
        (
            "a.js",
            "import { b } from './b';\nimport { a } from './a';\n",
            "import { a } from './a';\nimport { b } from './b';\n",
        ),
        ("a.py", "import b\nimport a\n", "import a\nimport b\n"),
        // One more import is not the same imports.
        (
            "more.rs",
            "use b::B;\nuse a::A;\n",
            "use a::A;\nuse b::B;\nuse c::C;\n",
        ),
        (
            "src/auth/a.rs",
            "use b::B;\nuse a::A;\n",
            "use a::A;\nuse b::B;\n",
        ),
    ];
    let files: Vec<_> = sorted
        .iter()
        .chain(&shown)
        .map(|&(path, before, after)| (path, Some(before), Some(after)))
        .collect();
    let p = Pr::of(&files).await;
    p.call("PrService/GetPr", json!({})).await;
    let mut off = all();
    off.as_object_mut().unwrap().remove("sortedImports");
    for (path, ..) in sorted {
        let r = p.file(path).await;
        assert_eq!(bars(&r), ["Sorted imports only"], "{path}: {r}");
        // A choice saved before the switch existed doesn't have it: they show.
        let r = p.hiding(path, off.clone()).await;
        assert_eq!(bars(&r), [""], "{path}: {r}");
    }
    for (path, ..) in shown {
        let r = p.file(path).await;
        assert_eq!(bars(&r), [""], "{path}: {r}");
    }
}

#[tokio::test]
async fn a_lock_files_bar_says_what_changed() {
    let krate = |name: &str, version: &str, hash: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{hash}\"\n\n"
        )
    };
    let old = krate("anyhow", "1.0.80", "a") + &krate("serde", "1.0.196", "b");
    let bumped = krate("anyhow", "1.0.81", "c")
        + &krate("left-pad", "0.1.0", "d")
        + &krate("serde", "1.0.196", "b");
    let swapped = krate("anyhow", "1.0.80", "evil") + &krate("serde", "1.0.196", "b");
    let p = Pr::of(&[
        ("Cargo.lock", Some(&old), Some(&bumped)),
        ("swapped/Cargo.lock", Some(&old), Some(&swapped)),
        // It can't be read whole, and it isn't one of the formats.
        ("odd/Cargo.lock", Some(&old), Some("what = is this\n")),
        ("Gemfile.lock", Some("a (1.0)\n"), Some("a (1.1)\n")),
        ("src/a.rs", Some("fn a() {}\n"), Some("fn b() {}\n")),
    ])
    .await;
    let check = |r: &Value| {
        let lock = |path: &str| {
            let files = r["files"].as_array().unwrap();
            files.iter().find(|f| f["path"] == path).unwrap()["lock"].clone()
        };
        assert_eq!(
            lock("Cargo.lock"),
            json!({"line": "anyhow 1.0.80 → 1.0.81 · 1 new package: left-pad"})
        );
        assert_eq!(
            lock("swapped/Cargo.lock"),
            json!({"line": "No package versions changed", "risks": ["Hash changed for the same version: anyhow 1.0.80"]})
        );
        for path in ["odd/Cargo.lock", "Gemfile.lock", "src/a.rs"] {
            assert_eq!(lock(path), Value::Null, "{path}");
        }
    };
    let r = p.call("PrService/GetPr", json!({})).await;
    check(&r);
    // The same in one of its commits, and as a local review of the branch.
    let commits = p.call("PrService/GetCommits", json!({})).await;
    let sha = commits["commits"][0]["sha"].clone();
    check(&p.call("PrService/GetCommit", json!({"sha": sha})).await);
    let review = json!({"local": {"path": p.pr["local"]["path"], "mode": "all", "base": "main"}});
    let (status, r) = support::call(&p.s.base, "PrService/GetPr", json!({"pr": review})).await;
    assert_eq!(status, 200, "{r}");
    check(&r);
}

/// Six statements long enough to compare, told apart by `seed`.
fn statements(seed: &str, indent: &str) -> Vec<String> {
    (0..6)
        .map(|i| format!("{indent}totals.{seed}{i} = readings[{i}].value * scale{seed} - offsets.get(\"{seed}{i}\");"))
        .collect()
}

/// A function that holds the lines.
fn holds(name: &str, lines: &[String]) -> String {
    let lines: String = lines.iter().map(|l| format!("{l}\n")).collect();
    format!(
        "export function {name}(readings, totals) {{\n  start(totals);\n{lines}  report(totals);\n}}\n"
    )
}

fn notes(file: &Value) -> Vec<Value> {
    let notes = hunks(file)
        .into_iter()
        .filter_map(|h| h["moveNotes"].as_array().cloned());
    notes.flatten().collect()
}

fn lines(side: &str, range: std::ops::RangeInclusive<usize>) -> Vec<String> {
    let mut lines: Vec<String> = range.map(|n| format!("{side}{n}")).collect();
    lines.sort();
    lines
}

#[tokio::test]
async fn moved_lines_are_dimmed_and_their_edits_stand_out() {
    let moved = statements("m", "  ");
    let mut edited = moved.clone();
    edited[2] = edited[2].replace("scalem", "scaleNext");
    let gap: String = (0..12).map(|i| format!("const gap{i} = {i};\n")).collect();
    let own = statements("w", "");
    let own: String = own.iter().map(|l| format!("{l}\n")).collect();
    let p = Pr::of(&[
        (
            "src/from.ts",
            Some(&holds("first", &moved)),
            Some(&holds("first", &[])),
        ),
        (
            "src/to.ts",
            Some(&holds("second", &[])),
            Some(&holds("second", &edited)),
        ),
        // Within one file.
        (
            "src/order.ts",
            Some(&format!("{own}\n{gap}")),
            Some(&format!("{gap}\n{own}")),
        ),
        // The same lines, but one end is a file nothing is dimmed in.
        (
            "src/plain.ts",
            Some(&holds("third", &statements("s", "  "))),
            Some(&holds("third", &[])),
        ),
        (
            "src/auth/session.ts",
            Some(&holds("fourth", &[])),
            Some(&holds("fourth", &statements("s", "  "))),
        ),
    ])
    .await;
    p.call("PrService/GetPr", json!({})).await;
    let r = p.call("PrService/GetMoves", json!({})).await;
    assert_eq!(r["status"], "done", "{r}");
    assert_eq!(
        r["paths"],
        json!(["src/from.ts", "src/order.ts", "src/to.ts"])
    );

    // The line that was edited keeps its colour at both ends; the note leads from each to the other.
    let without = |side: &str, edit: usize| {
        let mut lines = lines(side, 3..=8);
        lines.retain(|l| *l != format!("{side}{edit}"));
        lines
    };
    for (path, side, text, other) in [
        (
            "src/to.ts",
            "a",
            "Lines moved from src/from.ts:3 · 1 line edited",
            ("src/from.ts", "before", 3),
        ),
        (
            "src/from.ts",
            "b",
            "Lines moved to src/to.ts:3 · 1 line edited",
            ("src/to.ts", "after", 3),
        ),
    ] {
        let r = p.file(path).await;
        assert_eq!(dimmed(&r, "movedLines"), without(side, 5), "{path}: {r}");
        let notes = notes(&r);
        assert_eq!(notes.len(), 1, "{path}: {r}");
        assert_eq!(notes[0]["text"], text);
        let end = |k: &str| notes[0][k].clone();
        assert_eq!(
            (end("otherPath"), end("otherSide"), end("otherLine")),
            (json!(other.0), json!(other.1), json!(other.2))
        );
    }

    let r = p.file("src/order.ts").await;
    let both = [lines("a", 14..=19), lines("b", 1..=6)].concat();
    assert_eq!(dimmed(&r, "movedLines"), both, "{r}");
    let texts: Vec<Value> = notes(&r).iter().map(|n| n["text"].clone()).collect();
    assert_eq!(
        texts,
        [
            "Lines moved down to line 14 · unchanged",
            "Lines moved down from line 1 · unchanged"
        ]
    );

    for path in ["src/plain.ts", "src/auth/session.ts"] {
        let r = p.file(path).await;
        assert!(dimmed(&r, "movedLines").is_empty(), "{path}: {r}");
        assert!(notes(&r).is_empty(), "{path}: {r}");
    }
}

#[tokio::test]
async fn extracted_and_inlined_code_names_its_other_end() {
    // `flush` with the lines in its loop, and `applyBatch`, which holds them, less deep.
    let flush = |inside: &[String]| {
        let inside: String = inside.iter().map(|l| format!("{l}\n")).collect();
        format!(
            "export function flush(readings, totals) {{\n  for (const batch of readings) {{\n{inside}  }}\n  report(totals);\n}}\n"
        )
    };
    let call = ["    applyBatch(readings, totals);".to_owned()];
    let one = |seed: &str| flush(&statements(seed, "    "));
    let two = |seed: &str| {
        let lines: String = statements(seed, "  ")
            .iter()
            .map(|l| format!("{l}\n"))
            .collect();
        format!(
            "{}\nfunction applyBatch(readings, totals) {{\n{lines}}}\n",
            flush(&call)
        )
    };
    let p = Pr::of(&[
        ("src/pull.ts", Some(&one("e")), Some(&two("e"))),
        ("src/put.js", Some(&two("p")), Some(&one("p"))),
        ("lib/flush.py", Some("def flush(readings, totals):\n    totals.first = readings[0].value * scale\n    totals.second = readings[1].value * scale\n    totals.third = readings[2].value * scale\n    report(totals)\n"), Some("def flush(readings, totals):\n    apply_batch(readings, totals)\n    report(totals)\n")),
        ("lib/batch.py", Some("import os\n"), Some("import os\n\n\ndef apply_batch(readings, totals):\n    totals.first = readings[0].value * scale\n    totals.second = readings[1].value * scale\n    totals.third = readings[2].value * scale\n")),
    ])
    .await;
    p.call("PrService/GetPr", json!({})).await;
    p.call("PrService/GetMoves", json!({})).await;
    for (path, expected) in [
        (
            "src/pull.ts",
            vec![
                (
                    "Extracted to applyBatch(), line 9 · unchanged",
                    "src/pull.ts",
                    9,
                ),
                (
                    "Extracted from flush(), line 3 · unchanged",
                    "src/pull.ts",
                    3,
                ),
            ],
        ),
        (
            "src/put.js",
            vec![
                (
                    "Inlined from applyBatch(), line 9 · unchanged",
                    "src/put.js",
                    9,
                ),
                ("Inlined into flush(), line 3 · unchanged", "src/put.js", 3),
            ],
        ),
        (
            "lib/flush.py",
            vec![(
                "Extracted to apply_batch() in lib/batch.py:5 · unchanged",
                "lib/batch.py",
                5,
            )],
        ),
        (
            "lib/batch.py",
            vec![(
                "Extracted from flush() in lib/flush.py:2 · unchanged",
                "lib/flush.py",
                2,
            )],
        ),
    ] {
        let r = p.file(path).await;
        let found: Vec<Value> = notes(&r)
            .iter()
            .map(|n| json!([n["text"], n["otherPath"], n["otherLine"]]))
            .collect();
        let expected: Vec<Value> = expected.iter().map(|e| json!([e.0, e.1, e.2])).collect();
        assert_eq!(found, expected, "{path}: {r}");
        assert!(!dimmed(&r, "movedLines").is_empty(), "{path}: {r}");
    }
}

#[tokio::test]
async fn everything_hidden_is_listed_with_its_reason() {
    let body = |edit: &dyn Fn(usize) -> Option<&'static str>| -> String {
        (1..=30)
            .map(|n| match edit(n) {
                Some(line) => format!("{line}\n"),
                None => format!("let v{n} = {n};\n"),
            })
            .collect()
    };
    let before = body(&|n| (n == 5).then_some("// one"));
    // A comment at line 5, code at line 25.
    let mixed = body(&|n| match n {
        5 => Some("// two"),
        25 => Some("let v25 = 0;"),
        _ => None,
    });
    let comment = body(&|n| (n == 5).then_some("// two"));
    let moved = body(&|_| None);
    let p = Pr::of(&[
        ("Cargo.lock", Some("a\n"), Some("b\nc\n")),
        ("old.txt", Some(&moved), None),
        ("new.txt", None, Some(&moved)),
        ("old/yarn.lock", Some(&mixed), None),
        ("new/yarn.lock", None, Some(&mixed)),
        ("src/all.ts", Some(&before), Some(&comment)),
        ("src/mixed.ts", Some(&before), Some(&mixed)),
        ("src/read.txt", Some(&before), Some(&mixed)),
    ])
    .await;
    let r = p.call("PrService/GetPr", json!({})).await;
    let files = r["files"].as_array().unwrap();
    let locks: Vec<_> = files.iter().filter(|f| f["lockFile"] == true).collect();
    // A lock file renamed as it was has one bar, the rename's.
    assert_eq!(locks.len(), 1, "{r}");
    assert_eq!(locks[0]["path"], "Cargo.lock");
    let list = async |quiet: Value, came_back: Value| {
        let body = json!({"quiet": quiet, "cameBack": came_back});
        let r = p.call("PrService/GetHidden", body).await;
        // 3 in the lock file, 2 in all.ts, 4 in each of the other two.
        assert_eq!(r["changed"], 13, "{r}");
        r["hidden"].as_array().cloned().unwrap_or_default()
    };
    let row = |h: &Value| {
        let s = |k: &str| h[k].as_str().unwrap_or_default().to_owned();
        let lines = h["lines"].as_u64().unwrap_or(0);
        (s("path"), s("reason"), s("label"), s("key"), lines)
    };
    let is = |path: &str, reason: &str, label: &str, key: &str, lines: u64| {
        (path.into(), reason.into(), label.into(), key.into(), lines)
    };
    let lock = is("Cargo.lock", "lock-file", "Lock file", "", 3);
    let renamed =
        ["new.txt", "new/yarn.lock"].map(|p| is(p, "renamed", "Renamed, unchanged", "", 0));
    let [text, yarn] = renamed;

    // With nothing hidden by a switch, a lock file and an unchanged rename are still bars.
    let off: Vec<_> = list(json!({}), json!([])).await.iter().map(row).collect();
    assert_eq!(off, [lock.clone(), text.clone(), yarn.clone()]);

    p.call(
        "PrService/SetViewed",
        json!({"paths": ["src/read.txt", "src/mixed.ts"], "viewed": true}),
    )
    .await;
    let r = list(all(), json!(["src/read.txt"])).await;
    let rows: Vec<_> = r.iter().map(row).collect();
    let read = |key: &str| is("src/read.txt", "read-before", "Read before", key, 2);
    assert_eq!(
        rows,
        [
            lock,
            text,
            yarn,
            is("src/all.ts", "quiet", "Comments only", "", 2),
            is("src/mixed.ts", "quiet", "Comments only", "h0", 2),
            read("h0"),
            read("h1"),
        ]
    );
    // A whole file's is where its first hunk starts.
    assert_eq!(r[3]["newStart"], 2, "{}", r[3]);
    // Where it is: three lines of context around line 25.
    let last = r.last().unwrap();
    assert_eq!(last["rangeLabel"], "L22–28", "{last}");
    for (k, n) in [
        ("oldStart", 22),
        ("oldEnd", 28),
        ("newStart", 22),
        ("newEnd", 28),
    ] {
        assert_eq!(last[k], n, "{k}: {last}");
    }

    // The list is what the diff draws, and a quiet hunk read before says both.
    let bars_of = p.file("src/mixed.ts").await;
    assert_eq!(bars(&bars_of), ["Comments only", ""]);
    let r = list(all(), json!(["src/mixed.ts"])).await;
    let mixed: Vec<_> = r.iter().filter(|h| h["path"] == "src/mixed.ts").collect();
    assert_eq!(mixed.len(), 2, "{r:?}");
    assert_eq!(mixed[0]["reason"], "quiet", "{r:?}");
    assert_eq!(mixed[0]["readBefore"], true, "{r:?}");
    assert_eq!(mixed[1]["reason"], "read-before", "{r:?}");
}

#[tokio::test]
async fn a_changed_line_says_which_of_its_words_changed() {
    let pr = Pr::of(&[
        ("a.ts", Some("call(alpha);\n"), Some("call(alpha, beta);\n")),
        ("space.ts", Some("f(1,2);\n"), Some("f(1, 2);\n")),
        ("a.zig", Some("call(a);\n"), Some("call(a, b);\n")),
    ])
    .await;
    let repo = std::path::PathBuf::from(pr.pr["local"]["path"].as_str().unwrap());
    write(&repo, "a.ts", Some("call(alpha, beta, gamma);\n"));
    git(&repo, &["commit", "-qam", "more"]);
    let marks = |file: &Value| hunks(file)[0]["tokenMarks"].clone();

    // With nothing hidden too: marks hide nothing.
    let file = pr.hiding("a.ts", json!({})).await;
    assert_eq!(marks(&file), json!(["b1:12:", "a1:25:10-23"]));
    let spaced = pr.hiding("space.ts", json!({})).await;
    assert_eq!(marks(&spaced), json!(["b1:7:", "a1:8:"]));
    assert_eq!(bars(&spaced), [""]);
    assert_eq!(bars(&pr.file("space.ts").await), ["Whitespace only"]);
    assert_eq!(marks(&pr.file("a.zig").await), Value::Null);

    // The last commit's diff ends where the PR's does, and has marks of its own.
    let sha = git(&repo, &["rev-parse", "HEAD"]);
    let commit = pr
        .call(
            "PrService/GetFileParts",
            json!({"path": "a.ts", "structure": true, "commit": sha.trim()}),
        )
        .await;
    assert_eq!(marks(&commit), json!(["b1:18:", "a1:25:16-23"]));
}
