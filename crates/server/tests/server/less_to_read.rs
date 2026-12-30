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
