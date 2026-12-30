//! What caused a bug, as the session that fixed it names it, and the pure half of the hint it gets: which old lines a
//! fix changed (`old_lines`), whose commits `git blame` names for them (`blamed`) and which pull request a squash
//! commit's subject ends with (`squash_number`). And of how merged work held up, what a commit reverts (`reverted`). Git itself runs in the server (`local/causes.rs`).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::diff::file_kinds::path_file_kinds;
use crate::diff::size;

/// A bug's cause. Its pull request is a url, never a bare number: a repository can have a Local PR 5 and a forge's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// A merged pull request, by its url.
    Pr(String),
    /// A commit pushed straight to the default branch, by its sha.
    Commit(String),
    /// Nothing merged caused it, and why.
    None(String),
}

/// The refusal of an answer that is no answer.
const ONE: &str = "Name one cause: `pr`, `commit`, or `none` with the reason as its text.";

impl Cause {
    pub fn kind(&self) -> &'static str {
        match self {
            Cause::Pr(_) => "pr",
            Cause::Commit(_) => "commit",
            Cause::None(_) => "none",
        }
    }

    /// The url, the sha or the reason.
    pub fn text(&self) -> &str {
        match self {
            Cause::Pr(s) | Cause::Commit(s) | Cause::None(s) => s,
        }
    }

    /// Its kind and text as stored.
    pub fn parse(kind: &str, text: String) -> Option<Cause> {
        match kind {
            "pr" => Some(Cause::Pr(text)),
            "commit" => Some(Cause::Commit(text)),
            "none" => Some(Cause::None(text)),
            _ => None,
        }
    }

    /// The tool's arguments; `Ok(None)` when they name no cause. A pull request or commit is as the session wrote it
    /// (a number, a short sha) until the server finds it.
    pub fn of_args(args: &Value) -> Result<Option<Cause>, String> {
        let mut named = vec![];
        for kind in ["pr", "commit", "none"] {
            let text = match &args[kind] {
                Value::Null => continue,
                Value::String(s) => s.trim().to_owned(),
                Value::Number(n) if kind == "pr" => n.to_string(),
                _ => String::new(),
            };
            if text.is_empty() {
                return Err(match kind {
                    "none" => "`none` needs its reason: why no merged change caused this bug \
                               (for example \"flaky\", or \"it never worked\")."
                        .into(),
                    _ => format!("`{kind}` is empty. {ONE}"),
                });
            }
            named.extend(Cause::parse(kind, text));
        }
        match named.len() {
            0 | 1 => Ok(named.pop()),
            _ => Err(ONE.into()),
        }
    }
}

/// Whether a fix's change to `path` says anything about the cause: not a test, docs, a lockfile, a fixture or a
/// generated file.
pub fn counts(path: &str) -> bool {
    let docs = path.split('/').rev().skip(1).any(|f| f == "docs")
        || [".md", ".mdx", ".rst", ".adoc"]
            .iter()
            .any(|e| path.ends_with(e));
    !docs && !path_file_kinds(path).test.value && size::counts(path)
}

/// The old lines to blame of each file in a `git diff -U0` (its paths with `a/` and `b/`), as `(first, last)`: the
/// lines changed or removed, and for lines only added the one before and the one after. New files have none, and
/// files that don't count (`counts`) are left out.
pub fn old_lines(diff: &str) -> Vec<(String, Vec<(u32, u32)>)> {
    static HUNK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+\d+(?:,(\d+))? @@").expect("valid"));
    let mut out: Vec<(String, Vec<(u32, u32)>)> = vec![];
    let mut file: Option<String> = None;
    // The hunk's lines still to come: one of them may read `--- a/x` too.
    let mut body = 0;
    for line in diff.lines() {
        if body > 0 && line.starts_with(['-', '+']) {
            body -= 1;
            continue;
        }
        if line.starts_with("diff --git ") {
            file = None;
        } else if let Some(old) = line.strip_prefix("--- ") {
            // Git ends a path that holds a space with a tab.
            file = old
                .strip_prefix("a/")
                .map(|p| p.trim_end_matches('\t').to_owned())
                .filter(|p| counts(p));
        } else if let Some(h) = HUNK.captures(line) {
            let n = |i: usize| h.get(i).map_or(1, |m| m.as_str().parse().unwrap_or(1));
            let (start, old, new): (u32, u32, u32) = (n(1), n(2), n(3));
            body = old + new;
            let Some(path) = &file else { continue };
            let lines = match old {
                0 => (start.max(1), start + 1),
                old => (start, start + old - 1),
            };
            match out.last_mut().filter(|(p, _)| p == path) {
                Some((_, all)) => all.push(lines),
                None => out.push((path.clone(), vec![lines])),
            }
        }
    }
    out
}

/// How many lines each commit has in a `git blame --porcelain`.
pub fn blamed(porcelain: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for line in porcelain.lines() {
        // `<sha> <original line> <line> [<lines in the group>]`; a line's own text starts with a tab.
        let mut words = line.split(' ');
        let sha = words.next().unwrap_or_default();
        if matches!(sha.len(), 40 | 64)
            && sha.bytes().all(|b| b.is_ascii_hexdigit())
            && words.next().is_some_and(|n| n.parse::<u32>().is_ok())
        {
            *out.entry(sha.to_owned()).or_default() += 1;
        }
    }
    out
}

/// The pull request a forge's squash commit names at its subject's end: `Fix the queue (#12)` is 12.
pub fn squash_number(subject: &str) -> Option<u64> {
    subject
        .trim_end()
        .strip_suffix(')')?
        .rsplit_once("(#")?
        .1
        .parse()
        .ok()
}

/// A pull request's page without what may differ between two urls of it: the host (a forge can name itself otherwise
/// than its address in Settings) and what follows the number (`/files`). A Local PR's url as it is.
pub fn pr_page(url: &str) -> &str {
    static PAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-z]+://[^/]+(/.+?/pulls/\d+)").expect("valid"));
    let url = url.trim();
    PAGE.captures(url)
        .and_then(|c| c.get(1))
        .map_or(url, |m| m.as_str())
}

/// What a commit's message says it takes back.
#[derive(Debug, PartialEq, Eq)]
pub struct Reverted {
    /// The commits, as the message writes them.
    pub shas: Vec<String>,
    /// The number at the end of the title it quotes: `Revert "Fix the queue (#12)"` is 12.
    pub number: Option<u64>,
}

/// What the commit with this message reverts; `None` when it reverts nothing.
pub fn reverted(message: &str) -> Option<Reverted> {
    static SHA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"This reverts commit ([0-9a-f]{7,64})\b").expect("valid"));
    static TITLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^Revert "(.*)"(?: \(#\d+\))?\s*$"#).expect("valid"));
    let shas: Vec<String> = SHA
        .captures_iter(message)
        .map(|c| c[1].to_owned())
        .collect();
    let title = TITLE.captures(message.lines().next().unwrap_or_default());
    if shas.is_empty() && title.is_none() {
        return None;
    }
    let number = title.and_then(|t| squash_number(&t[1]));
    Some(Reverted { shas, number })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cause_is_one_answer_and_none_needs_its_reason() {
        let ok = |v| Cause::of_args(&v).unwrap();
        assert_eq!(ok(json!({ "id": "ANVI-1" })), None);
        assert_eq!(ok(json!({ "pr": 5 })), Some(Cause::Pr("5".into())));
        assert_eq!(
            ok(json!({ "pr": " local:/r#5 " })),
            Some(Cause::Pr("local:/r#5".into()))
        );
        assert_eq!(
            ok(json!({ "commit": "abc" })),
            Some(Cause::Commit("abc".into()))
        );
        assert_eq!(
            ok(json!({ "none": "flaky" })),
            Some(Cause::None("flaky".into()))
        );
        for bad in [
            json!({ "none": "" }),
            json!({ "none": "  " }),
            json!({ "none": true }),
            json!({ "pr": "" }),
            json!({ "pr": 5, "commit": "abc" }),
            json!({ "pr": 5, "none": "flaky" }),
        ] {
            assert!(Cause::of_args(&bad).is_err(), "{bad}");
        }
        for c in [
            Cause::Pr("u".into()),
            Cause::Commit("s".into()),
            Cause::None("r".into()),
        ] {
            assert_eq!(Cause::parse(c.kind(), c.text().into()), Some(c));
        }
        assert_eq!(Cause::parse("", String::new()), None);
    }

    #[test]
    fn changed_and_removed_lines_are_blamed_themselves() {
        let diff = "diff --git a/src/a b.rs b/src/a b.rs\n--- a/src/a b.rs\t\n+++ b/src/a b.rs\t\n\
                    @@ -3,2 +3 @@ fn x() {\n-one\n--- a/not/a/file\n+two\n@@ -9 +8,0 @@\n-gone\n\\ No newline at end of file\n\
                    diff --git a/old.rs b/new.rs\nsimilarity index 90%\nrename from old.rs\nrename to new.rs\n\
                    --- a/old.rs\n+++ b/new.rs\n@@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(
            old_lines(diff),
            [
                ("src/a b.rs".to_owned(), vec![(3, 4), (9, 9)]),
                ("old.rs".to_owned(), vec![(1, 1)]),
            ]
        );
    }

    #[test]
    fn lines_only_added_use_their_neighbours() {
        let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -0,0 +1 @@\n+top\n@@ -7,0 +9,2 @@\n+x\n+y\n\
                    diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+n\n";
        assert_eq!(old_lines(diff), [("a.rs".to_owned(), vec![(1, 1), (7, 8)])]);
    }

    #[test]
    fn tests_docs_lockfiles_and_generated_files_say_nothing() {
        for p in [
            "crates/server/tests/server/goals.rs",
            "e2e/a.spec.ts",
            "src/a.test.ts",
            "docs/why.md",
            "README.md",
            "Cargo.lock",
            "packages/web/package-lock.json",
            "packages/web/src/client/anvil/v1/goal_pb.ts",
        ] {
            assert!(!counts(p), "{p}");
        }
        for p in [
            "src/a.rs",
            "packages/web/src/lib/lockFiles.ts",
            "CMakeLists.txt",
        ] {
            assert!(counts(p), "{p}");
        }
        let diff = "--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(old_lines(diff).is_empty());
    }

    #[test]
    fn a_blame_counts_each_commits_lines() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let text = format!(
            "{a} 1 1 2\nauthor Me\nsummary First\nfilename x\n\tone\n{a} 2 2\n\t{b} 9 9\n{b} 5 3 1\nauthor Me\n\tthree\n"
        );
        assert_eq!(blamed(&text), BTreeMap::from([(a, 2), (b, 1)]));
    }

    #[test]
    fn one_pull_request_has_one_page() {
        for url in [
            "https://forge.test/o/r/pulls/7",
            "http://10.0.0.2:3000/o/r/pulls/7/files",
            " https://forge.test/o/r/pulls/7/ ",
        ] {
            assert_eq!(pr_page(url), "/o/r/pulls/7", "{url}");
        }
        assert_eq!(pr_page("https://f.test/o/r/pulls/71"), "/o/r/pulls/71");
        assert_eq!(pr_page("local:/w/r#7"), "local:/w/r#7");
    }

    #[test]
    fn a_revert_names_its_commit_or_the_title_it_quotes() {
        let of = |m: &str| reverted(m).map(|r| (r.shas, r.number));
        let sha = "a".repeat(40);
        assert_eq!(
            of(&format!(
                "Revert \"Fix it (#7)\" (#9)\n\nThis reverts commit {sha}."
            )),
            Some((vec![sha.clone()], Some(7)))
        );
        assert_eq!(
            of(&format!("Go back\n\nThis reverts commit {sha}.")),
            Some((vec![sha], None))
        );
        assert_eq!(of("Revert \"Fix it (#7)\""), Some((vec![], Some(7))));
        // The revert taken back, not the change it had taken back.
        assert_eq!(
            of("Revert \"Revert \"Fix it (#7)\" (#9)\" (#11)"),
            Some((vec![], Some(9)))
        );
        for m in [
            "Fix it (#7)",
            "Fix\n\nRevert \"Fix it (#7)\"",
            "Revert the queue",
        ] {
            assert_eq!(of(m), None, "{m}");
        }
    }

    #[test]
    fn a_squash_subject_ends_with_its_number() {
        assert_eq!(squash_number("Name \"No lane\" (#353)"), Some(353));
        for s in [
            "Fix (#3) later",
            "Fix it",
            "Revert \"Fix (#3)\"",
            "Fix (#x)",
        ] {
            assert_eq!(squash_number(s), None, "{s}");
        }
    }
}
