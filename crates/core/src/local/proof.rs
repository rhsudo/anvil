//! What a fact's named test proves: the final gate runs it at the goal's head, where it must pass, and at the goal's
//! base, where it must fail. The rules only, read from a command and its output; the server runs the commands.

use std::borrow::Cow;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// A fact's test at the goal's head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtHead {
    Passed,
    Failed,
    /// No approved verify runs it, or the command passed without running it (its filter matched nothing).
    NotRun,
}

impl AtHead {
    pub const ALL: [Self; 3] = [Self::Passed, Self::Failed, Self::NotRun];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NotRun => "not_run",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// `command` ended at the head (`ok`: it exited 0), having printed `output`.
    pub fn of(command: &str, test: Test, ok: bool, output: &str) -> Self {
        match (ok, ran(command, test, output)) {
            (true, true) => Self::Passed,
            (true, false) => Self::NotRun,
            (false, _) => Self::Failed,
        }
    }

    pub fn finding(self) -> bool {
        self != Self::Passed
    }
}

/// A fact's test at the goal's base, with the head's test files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtBase {
    /// The test itself was seen to fail: it proves the goal's change.
    Fails,
    /// It passes without the goal's change, so it proves nothing.
    Passes,
    /// The tests need code the base lacks: a mark for the final review to judge.
    DoesNotCompile,
    /// The test was seen neither to pass nor to fail (another part of the command failed first, a timeout, no
    /// container, a test that lives in a source file): a mark for the final review to judge.
    NotProven,
}

impl AtBase {
    pub const ALL: [Self; 4] = [
        Self::Fails,
        Self::Passes,
        Self::DoesNotCompile,
        Self::NotProven,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fails => "fails",
            Self::Passes => "passes",
            Self::DoesNotCompile => "does_not_compile",
            Self::NotProven => "not_proven",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// `command` ended at the base (`ok`: it exited 0), having printed `output`. Only the test's own failure counts as
    /// one: the command failing says nothing about which of its parts did.
    pub fn of(command: &str, test: Test, ok: bool, output: &str) -> Self {
        let cargo = cargo_part(command, test).is_some();
        // Alone in the command, a script's failed check is its own; one that stopped early says none.
        let script_failed = || {
            runs_script(command, test.0)
                && parts(command).count() == 1
                && output.lines().any(|l| holds(l, "FAIL"))
        };
        if !is_test_file(test.0) {
            // The base has its own version of that file, so what ran there isn't the goal's test.
            Self::NotProven
        } else if failed(cargo, test.1, output) || !ok && script_failed() {
            Self::Fails
        } else if !ok && cargo && output.contains(NOT_COMPILED) {
            Self::DoesNotCompile
        } else if ok && ran(command, test, output) || cargo && result(output, test.1, "ok") {
            // Seen to pass, whatever a later part of the command did.
            Self::Passes
        } else {
            Self::NotProven
        }
    }

    pub fn finding(self) -> bool {
        self == Self::Passes
    }
}

const CARGO: &str = "cargo test";
/// What cargo ends with when a crate or its tests don't build ("error: could not compile `x` (test "y") due to …").
const NOT_COMPILED: &str = "could not compile";

/// A fact's test: its file and its name.
pub type Test<'a> = (&'a str, &'a str);

fn is_rust(file: &str) -> bool {
    std::path::Path::new(file)
        .extension()
        .is_none_or(|e| e == "rs")
}

/// The characters of `command` outside its quotes, with where each is.
fn outside_quotes(command: &str) -> impl Iterator<Item = (usize, char)> {
    let mut quote = None;
    command.char_indices().filter(move |&(at, c)| {
        match (quote, c) {
            (Some('"') | None, _) if command[..at].ends_with('\\') => {}
            (Some(open), _) => quote = quote.filter(|_| c != open),
            (None, '\'' | '"') => quote = Some(c),
            _ => return true,
        }
        false
    })
}

/// The commands a verify joins.
fn parts(command: &str) -> impl Iterator<Item = &str> {
    let (mut parts, mut start) = (vec![], 0);
    for (at, c) in outside_quotes(command) {
        let joint = match c {
            ';' | '|' | '\n' => 1,
            // Not the second of a pair already cut (`&&&`).
            '&' if at >= start && command[at..].starts_with("&&") => 2,
            _ => continue,
        };
        parts.push(&command[start..at]);
        start = at + joint;
    }
    parts.push(&command[start..]);
    parts.into_iter()
}

/// The part of `command` whose cargo run holds the test: a verify may join commands (`cargo test a && grep -q b c`),
/// and another part's flags or output say nothing about this test. None for another runner's test, by its file.
fn cargo_part<'a>(command: &'a str, (file, name): Test) -> Option<&'a str> {
    if !is_rust(file) {
        return None;
    }
    let parts = || parts(command).filter(|p| p.contains(CARGO));
    parts()
        .filter(|p| holds(p, name))
        .last()
        .or_else(|| parts().filter(|p| cargo_runs_file(p, file)).last())
        .or_else(|| parts().last())
}

/// `command` with all that each `cargo test` pipes away printed too: a filter (`| grep 'test result'`) drops the lines
/// that name the test, and keeps its say in how the command ends.
/// shortcut: `|&` and output sent to a file stay hidden, until a verify needs them.
pub fn unfiltered(command: &str) -> String {
    let mut out = String::new();
    // How much of it `out` has, and where the command being read starts.
    let (mut copied, mut start) = (0, 0);
    for (at, c) in outside_quotes(command) {
        match c {
            ';' | '\n' => start = at + 1,
            '&' if command[..at].ends_with('&') => start = at + 1,
            '|' => {
                // `||` is no pipe.
                let pipe = !command[at + 1..].starts_with(['|', '&']);
                if pipe && command[start..at].contains(CARGO) {
                    out.push_str(&command[copied..=at]);
                    out.push_str(" tee /dev/stderr |");
                    copied = at + 1;
                }
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push_str(&command[copied..]);
    out
}

/// The file and name of a fact's test (`<file> › <test name>`); None for one checked by hand. A Rust
/// test named in words (`it adds`) is its function (`it_adds`).
pub fn named(test: &str) -> Option<(&str, Cow<'_, str>)> {
    let (file, name) = test.split_once(" › ")?;
    let (file, name) = (file.trim(), name.trim());
    if file.is_empty() || name.is_empty() {
        return None;
    }
    let name = if is_rust(file) {
        name.replace(' ', "_").into()
    } else {
        name.into()
    };
    Some((file, name))
}

/// Whether `text` holds `name` whole: not as part of a longer name.
fn holds(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !name.is_empty()
        && text.match_indices(name).any(|(at, _)| {
            !text[..at].chars().next_back().is_some_and(word)
                && !text[at + name.len()..].chars().next().is_some_and(word)
        })
}

/// The command that runs `test`: the latest of the approved `verifies` (in plan order) that names it, else the latest
/// that names its module or file (another runner's may filter it by part of the test's name).
pub fn command_for<'a>(test: Test, verifies: &'a [String]) -> Option<&'a str> {
    let (file, name) = test;
    let latest =
        |runs: &dyn Fn(&str) -> bool| verifies.iter().rev().map(String::as_str).find(|&v| runs(v));
    latest(&|v| holds(v, name)).or_else(|| {
        latest(&|v| {
            runs_script(v, file)
                || parts(v).any(|p| {
                    if is_rust(file) {
                        cargo_runs_file(p, file)
                    } else {
                        runner_runs_file(p, test)
                    }
                })
        })
    })
}

/// Whether `part` is a cargo run of all the tests in `file`: its filter is the file's module, or `--test` names the
/// file and nothing filters it.
fn cargo_runs_file(part: &str, file: &str) -> bool {
    let Some((_, args)) = part.split_once(CARGO) else {
        return false;
    };
    let (mut target, mut filters) = (None, vec![]);
    let mut words = args.split_whitespace().map(unquoted);
    while let Some(w) = words.next() {
        match w {
            "--test" => target = words.next(),
            "-p" | "--package" | "-F" | "--features" | "--bin" | "--example" | "--bench"
            | "--skip" => {
                words.next();
            }
            _ if w.starts_with('-') || w.contains('>') => {}
            _ => filters.push(w.trim_end_matches("::")),
        }
    }
    let path = file.strip_suffix(".rs").unwrap_or(file);
    let path = path
        .strip_suffix("/mod")
        .or_else(|| path.strip_suffix("/main"))
        .unwrap_or(path);
    let module = path.rsplit('/').next().unwrap_or(path);
    // The integration test cargo builds the file into: `tests/<target>.rs` or `tests/<target>/…`.
    let built = path
        .strip_prefix("tests/")
        .or_else(|| {
            let (root, rest) = path.split_once("/tests/")?;
            (!root.split('/').any(|f| f == "src")).then_some(rest)
        })
        .and_then(|rest| rest.split('/').next());
    if built == Some(module) {
        // Its tests have no module before their names, so only the target can name them.
        return target == built && filters.is_empty();
    }
    let names = |f: &str| f.rsplit("::").next() == Some(module);
    (target.is_none() || target == built)
        && filters
            .iter()
            .any(|f| names(f) || f.strip_suffix("::tests").is_some_and(names))
}

/// Whether a command's `word` is the path of `file`, from its folder or one above.
fn names_file(word: &str, file: &str) -> bool {
    let word = word.trim_start_matches("./");
    word.contains('.')
        && file
            .strip_suffix(word)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
}

/// Whether `command` runs the shell test script `file` and passes only if the script does: its commands are joined by
/// `&&` alone. Such a script prints no test names, so how it ends stands for its tests.
fn runs_script(command: &str, file: &str) -> bool {
    file.ends_with(".sh")
        && !outside_quotes(command).any(|(_, c)| matches!(c, ';' | '|' | '\n'))
        && parts(command).any(|p| {
            let mut words = p
                .split_whitespace()
                .map(unquoted)
                .skip_while(|w| w.contains('=') || matches!(*w, "bash" | "sh"));
            words.next().is_some_and(|w| names_file(w, file)) && words.all(|w| w.contains('>'))
        })
}

/// Whether `part` is another runner's run of `file` that takes in the test called `name`: it names the file, with no
/// line, and at most one filter by title, a regular expression that matches in that name.
fn runner_runs_file(part: &str, (file, name): Test) -> bool {
    let is_file = |w: &str| names_file(w, file);
    let filters = |w: &str| {
        let flag = w.split('=').next().unwrap_or(w);
        matches!(flag, "-g" | "-G" | "-t")
            || flag.starts_with("--grep")
            || matches!(flag, "--testNamePattern" | "--test-name-pattern")
    };
    let words: Vec<&str> = part.split_whitespace().map(unquoted).collect();
    // A shell's own `test -f <file>` or a grep in the file runs nothing.
    let runner = words
        .first()
        .is_some_and(|w| !matches!(*w, "test" | "grep" | "rg" | "!"))
        && words.iter().any(|w| !is_file(w) && w.contains("test"));
    let mut titles = words.iter().filter(|w| filters(w));
    let takes_in = match (titles.next(), titles.next()) {
        (None, _) => true,
        (Some(_), None) => title_filter(part)
            .and_then(|t| Regex::new(t).ok())
            .is_some_and(|t| t.is_match(name)),
        _ => false,
    };
    runner && words.iter().any(|w| is_file(w)) && takes_in
}

/// The text a runner's `part` filters titles by; None when its quote doesn't close, or the filter leaves tests out.
fn title_filter(part: &str) -> Option<&str> {
    let value = [
        "-g",
        "--grep",
        "-t",
        "--testNamePattern",
        "--test-name-pattern",
    ]
    .iter()
    .find_map(|flag| {
        part.match_indices(flag).find_map(|(at, _)| {
            let value = part[at + flag.len()..].strip_prefix([' ', '='])?;
            part[..at].ends_with(' ').then_some(value.trim_start())
        })
    })?;
    match value.chars().next()? {
        quote @ ('"' | '\'') => value[1..].split_once(quote).map(|(text, _)| text),
        _ => value.split_whitespace().next(),
    }
}

fn unquoted(word: &str) -> &str {
    word.trim_matches(['"', '\''])
}

/// Whether `path`, a test's path as libtest prints it (`module::name`), is the test called `name`.
fn is_test(path: &str, name: &str) -> bool {
    path == name
        || path
            .strip_suffix(name)
            .is_some_and(|rest| rest.ends_with("::"))
}

/// Whether libtest printed `test <name> ... <result>` (a wrapper may prefix its lines).
fn result(output: &str, name: &str, result: &str) -> bool {
    output.lines().any(|line| {
        line.trim_end()
            .strip_suffix(result)
            .and_then(|l| l.trim_end().strip_suffix("..."))
            .and_then(|l| l.trim_end().rsplit_once("test "))
            .is_some_and(|(_, path)| is_test(path.trim_end_matches(" - should panic").trim(), name))
    })
}

/// Whether a run that passed really ran the test: a filter that matches nothing passes too. `cargo test -q <name>`
/// names no passing test, so there one passing test is enough, and another runner's output is read only when the command
/// doesn't name the test, or names it among alternatives (`-g "a|b"`): a module, a file or another test passes without it.
fn ran(command: &str, test: Test, output: &str) -> bool {
    let Some(part) = cargo_part(command, test) else {
        let named = parts(command)
            .any(|p| holds(p, test.1) && !title_filter(p).is_some_and(|t| t.contains('|')));
        return runs_script(command, test.0) || named || output.lines().any(|l| passed(l, test.1));
    };
    let quiet = holds(part, test.1) && part.split_whitespace().any(|w| w == "-q" || w == "--quiet");
    result(output, test.1, "ok")
        || quiet
            && output.lines().any(|l| {
                l.split_once("test result: ok. ")
                    .is_some_and(|(_, n)| !n.starts_with("0 passed"))
            })
}

/// Whether the test itself was seen to fail: cargo's result line, or its heading in the failures (all that `-q`
/// prints); for another runner, a line that names the test and marks it failed.
fn failed(cargo: bool, name: &str, output: &str) -> bool {
    if cargo {
        return result(output, name, "FAILED")
            || output.lines().any(|l| {
                l.split_once("---- ")
                    .and_then(|(_, l)| l.trim_end().strip_suffix(" stdout ----"))
                    .is_some_and(|path| is_test(path, name))
            });
    }
    output.lines().any(|l| holds(l, name) && marked_failed(l))
}

/// Whether another runner's `line` says the test called `name` passed: a mark, then its title whole, with at most a
/// duration or a retry after it (`  ✓  1 a.spec.ts:2:1 › it adds (1ms)`, `ok 1 - it adds`).
fn passed(line: &str, name: &str) -> bool {
    if !line.contains(['✓', '✔']) && !holds(line, "ok") || holds(line, "not ok") {
        return false;
    }
    let mut line = line.trim_end();
    loop {
        if let Some(before) = line.strip_suffix(name) {
            return before.trim_end().ends_with(['›', '>', '✓', '✔', '-']);
        }
        let cut = if line.ends_with(')') {
            line.rfind(" (")
        } else {
            line.rfind(' ').filter(|at| {
                let time = &line[at + 1..];
                time.starts_with(|c: char| c.is_ascii_digit()) && time.ends_with(['s', 'm'])
            })
        };
        let Some(at) = cut else {
            return false;
        };
        line = line[..at].trim_end();
    }
}

/// A failing test's line in the runners' lists: Playwright's and Vitest's marks, TAP's, or a numbered failure
/// (`  1) file › name`).
fn marked_failed(line: &str) -> bool {
    let numbered = line.split_once(") ").is_some_and(|(before, _)| {
        before
            .split_whitespace()
            .next_back()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
    });
    numbered
        || line.contains(['✘', '✖', '✗', '×'])
        || holds(line, "FAIL")
        || holds(line, "FAILED")
        || line.contains("not ok ")
}

/// Whether `path` is a test's file, which goes over the base for the run there. A test inside a source file isn't:
/// it can't be put on the base without the change it tests.
pub fn is_test_file(path: &str) -> bool {
    let (folders, file) = path.rsplit_once('/').unwrap_or(("", path));
    folders
        .split('/')
        .any(|f| matches!(f, "tests" | "test" | "__tests__" | "e2e"))
        || file.contains(".test.")
        || file.contains(".spec.")
        || file
            .rsplit_once('.')
            .is_some_and(|(stem, _)| stem.ends_with("_test"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = "cargo test -p x --test server adds";
    const ADDS: Test = ("tests/a.rs", "adds");
    const IT_ADDS: Test = ("e2e/a.spec.ts", "it adds");

    #[test]
    fn results_round_trip_and_say_what_is_a_finding() {
        for v in AtHead::ALL {
            assert_eq!(AtHead::parse(v.as_str()), Some(v));
        }
        for v in AtBase::ALL {
            assert_eq!(AtBase::parse(v.as_str()), Some(v));
        }
        assert_eq!(AtHead::parse(""), None);
        let head = AtHead::ALL.map(AtHead::finding);
        assert_eq!(head, [false, true, true]);
        let base = AtBase::ALL.map(AtBase::finding);
        assert_eq!(base, [false, true, false, false]);
    }

    #[test]
    fn a_fact_names_a_file_and_a_test() {
        assert_eq!(named("a.rs › adds"), Some(("a.rs", "adds".into())));
        assert_eq!(
            named("e2e/a.ts › it adds"),
            Some(("e2e/a.ts", "it adds".into()))
        );
        assert_eq!(named("checked by hand"), None);
        assert_eq!(named("a.rs › "), None);
    }

    #[test]
    fn a_rust_test_named_in_words_is_its_function() {
        let (file, name) = named("tests/a.rs › it adds").unwrap();
        let test = (file, &*name);
        let run = "cargo test --test server -- it_adds";
        assert_eq!(command_for(test, &[run.to_owned()]), Some(run));
        let ok = "test math::it_adds ... ok";
        assert_eq!(AtHead::of(run, test, true, ok), AtHead::Passed);
        let failed = "test math::it_adds ... FAILED";
        assert_eq!(AtBase::of(run, test, false, failed), AtBase::Fails);
        // Another runner's title keeps its spaces.
        let title = named("e2e/a.spec.ts › it adds");
        assert_eq!(title, Some(("e2e/a.spec.ts", "it adds".into())));
    }

    #[test]
    fn the_latest_approved_verify_that_names_the_test_runs_it() {
        let verifies = [
            "cargo test adds",
            "cargo test adds_up",
            "npx playwright test -g \"it adds\"",
            "cargo test --test all -- adds other",
            "manual",
        ]
        .map(str::to_owned);
        assert_eq!(
            command_for(ADDS, &verifies),
            Some("cargo test --test all -- adds other")
        );
        // A longer name isn't this one, nor this one a longer's.
        assert_eq!(command_for(ADDS, &verifies[1..2]), None);
        assert_eq!(command_for(("tests/a.rs", "adds_up"), &verifies[..1]), None);
        assert_eq!(
            command_for(IT_ADDS, &verifies),
            Some("npx playwright test -g \"it adds\"")
        );
        assert_eq!(command_for(("tests/a.rs", "gone"), &verifies), None);
    }

    #[test]
    fn a_verify_that_names_the_module_or_file_runs_the_test() {
        let picks = |file: &str, verify: &str| {
            command_for((file, "it adds"), &[verify.to_owned()]) == Some(verify)
        };
        let flags = "crates/server/tests/server/flags.rs";
        for (file, verify) in [
            (flags, "cargo test -p anvil-server --test server -- flags::"),
            (flags, "cargo test -p anvil-server flags 2>&1"),
            (
                "crates/core/src/local/proof.rs",
                "cargo test --lib local::proof::tests::",
            ),
            (
                "crates/core/src/local/mod.rs",
                "cargo test -p anvil-core local::",
            ),
            (
                "crates/core/tests/plan.rs",
                "cargo test -p anvil-core --test plan",
            ),
            (
                "tests/server/main.rs",
                "cargo test --test server -- --nocapture",
            ),
            ("e2e/flags.spec.ts", "npx playwright test e2e/flags.spec.ts"),
            (
                "packages/web/src/a.test.ts",
                "cd packages/web && node --test 'src/a.test.ts'",
            ),
        ] {
            assert!(picks(file, verify), "{file}: {verify}");
        }
        for (file, verify) in [
            (
                flags,
                "cargo test -p anvil-server --test server -- flags::other",
            ),
            (
                flags,
                "cargo test -p anvil-server --test server -- --skip flags::",
            ),
            (flags, "cargo test -p flags"),
            (flags, "cargo test --test flags"),
            ("crates/core/tests/plan.rs", "cargo test --test plan other"),
            (
                "crates/core/tests/plan.rs",
                "cargo test --test server plan::",
            ),
            (
                "e2e/flags.spec.ts",
                "npx playwright test e2e/flags.spec.ts:12",
            ),
            (
                "e2e/flags.spec.ts",
                "npx playwright test e2e/flags.spec.ts -g \"other\"",
            ),
            (
                "e2e/flags.spec.ts",
                "npx playwright test e2e/new-flags.spec.ts",
            ),
            ("e2e/flags.spec.ts", "test -f e2e/flags.spec.ts"),
            ("e2e/flags.spec.ts", "grep -q test e2e/flags.spec.ts"),
        ] {
            assert!(!picks(file, verify), "{file}: {verify}");
        }
        // One that names the test wins over a later one that names its file.
        let verifies = ["cargo test adds", "cargo test --test a"].map(str::to_owned);
        assert_eq!(command_for(ADDS, &verifies), Some("cargo test adds"));
        assert_eq!(
            command_for(ADDS, &verifies[1..]),
            Some("cargo test --test a")
        );
    }

    #[test]
    fn a_verify_that_filters_by_part_of_the_name_runs_the_test() {
        let test = (
            "e2e/held-up.spec.ts",
            "a bug's page links what caused it, on a computer and a phone",
        );
        let verify = "npx playwright test e2e/held-up.spec.ts -g \"page links what caused it, on a computer and a phone\"";
        assert_eq!(command_for(test, &[verify.to_owned()]), Some(verify));
        // The filter may match other tests too, so only this one's own line counts.
        let line = |mark, name| format!("  {mark}  1 e2e/held-up.spec.ts:2:1 › {name} (1.2s)");
        let ok = line('✓', test.1);
        assert_eq!(AtHead::of(verify, test, true, &ok), AtHead::Passed);
        assert_eq!(AtBase::of(verify, test, true, &ok), AtBase::Passes);
        let failed = line('✘', test.1);
        assert_eq!(AtBase::of(verify, test, false, &failed), AtBase::Fails);
        let other = line(
            '✓',
            "the page links what caused it, on a computer and a phone",
        );
        assert_eq!(AtHead::of(verify, test, true, &other), AtHead::NotRun);

        let picks = |args: &str| {
            let verify = format!("npx playwright test {args}");
            command_for(test, std::slice::from_ref(&verify)).is_some()
        };
        for args in [
            "e2e/held-up.spec.ts --grep 'page links'",
            "e2e/held-up.spec.ts --grep=\"page links\"",
            "-g caused e2e/held-up.spec.ts",
            "e2e/held-up.spec.ts --grep=caused --workers=1",
            "e2e/held-up.spec.ts -t \"bug's page\"",
            "e2e/held-up.spec.ts --testNamePattern=caused",
            "e2e/held-up.spec.ts --test-name-pattern 'a phone'",
        ] {
            assert!(picks(args), "{args}");
        }
        for args in [
            "e2e/held-up.spec.ts -g \"page lists\"",
            "e2e/held-up.spec.ts -g",
            "e2e/held-up.spec.ts -g \"page links",
            "e2e/other.spec.ts -g \"page links\"",
            "-g \"page links\"",
            "e2e/held-up.spec.ts --grep-invert \"page links\"",
            "e2e/held-up.spec.ts -G \"page links\"",
            "e2e/held-up.spec.ts -g \"page links\" -g other",
            "e2e/held-up.spec.ts -g \"page links\" --grep-invert phone",
        ] {
            assert!(!picks(args), "{args}");
        }
    }

    #[test]
    fn a_filter_with_alternatives_runs_each_test_it_names() {
        let test = ("e2e/a.spec.ts", "asks only the model server");
        let run = |filter: &str| format!("npx playwright test e2e/a.spec.ts -g {filter}");
        for filter in [
            "\"only the model server|no agent host|with no model\"",
            "'no agent host|only the model server'",
            "\"no agent host|asks only the model server\"",
            "\"only the (agent|model) server\" && grep -q 'a|b' README",
            "\"only the model\"",
        ] {
            let verify = run(filter);
            let picked = command_for(test, std::slice::from_ref(&verify));
            assert_eq!(picked, Some(&*verify));
            // It passes on another alternative alone, so only this test's own line counts.
            let line = |mark, name| format!("  {mark}  1 e2e/a.spec.ts:2:1 › {name} (1ms)");
            let other = line('✓', "no agent host");
            assert_eq!(AtHead::of(&verify, test, true, &other), AtHead::NotRun);
            assert_eq!(AtBase::of(&verify, test, true, &other), AtBase::NotProven);
            let ok = line('✓', test.1);
            assert_eq!(AtHead::of(&verify, test, true, &ok), AtHead::Passed);
            assert_eq!(AtBase::of(&verify, test, true, &ok), AtBase::Passes);
            let failed = line('✘', test.1);
            assert_eq!(AtBase::of(&verify, test, false, &failed), AtBase::Fails);
        }
        // The last two aren't valid expressions.
        for filter in [
            "\"no agent host|with no model\"",
            "\"only the (model\"",
            "\"only the [model\"",
        ] {
            assert_eq!(command_for(test, &[run(filter)]), None, "{filter}");
        }
    }

    #[test]
    fn another_parts_alternatives_say_nothing_about_this_test() {
        let b = "npx playwright test e2e/b.spec.ts -g \"x|y\"";
        let run = format!("npx playwright test e2e/a.spec.ts -g \"it adds\" && {b}");
        assert_eq!(AtHead::of(&run, IT_ADDS, true, ""), AtHead::Passed);
        let run = format!("npx playwright test -g \"it adds|z\" && {b}");
        assert_eq!(AtHead::of(&run, IT_ADDS, true, ""), AtHead::NotRun);
    }

    #[test]
    fn a_verify_is_cut_where_its_commands_join() {
        for (command, cut) in [
            ("a && b; c | d", vec!["a ", " b", " c ", " d"]),
            ("a 'b && c' \"d|e\" 2>&1", vec!["a 'b && c' \"d|e\" 2>&1"]),
            ("a || b &", vec!["a ", "", " b &"]),
            // Mistyped, but never a panic.
            ("a &&& b", vec!["a ", "& b"]),
            ("a &&&& b", vec!["a ", "", " b"]),
            ("&&", vec!["", ""]),
            ("a 'b && c", vec!["a 'b && c"]),
            ("", vec![""]),
        ] {
            assert_eq!(parts(command).collect::<Vec<_>>(), cut, "{command}");
        }
    }

    #[test]
    fn a_shell_test_script_is_proved_by_how_it_ends() {
        let test = ("scripts/build.test.sh", "refuses a missing licence");
        let picks = |v: &str| command_for(test, &[v.to_owned()]).is_some();
        let failed = "[run/1]   | FAIL: a missing licence passed";
        for run in [
            "bash scripts/build.test.sh",
            "CI=true sh ./scripts/build.test.sh 2>&1",
            "scripts/build.test.sh",
        ] {
            assert!(picks(run), "{run}");
            assert_eq!(AtHead::of(run, test, true, ""), AtHead::Passed);
            assert_eq!(AtHead::of(run, test, false, failed), AtHead::Failed);
            assert_eq!(AtBase::of(run, test, true, ""), AtBase::Passes);
            assert_eq!(AtBase::of(run, test, false, failed), AtBase::Fails);
            // It stopped before it checked anything.
            let broken = "cp: scripts/build.sh: No such file or directory";
            assert_eq!(AtBase::of(run, test, false, broken), AtBase::NotProven);
        }
        // Passing takes every command; a failure may be any one's.
        let joined = "cd scripts && bash build.test.sh && bash other.test.sh";
        assert!(picks(joined));
        assert_eq!(AtHead::of(joined, test, true, ""), AtHead::Passed);
        assert_eq!(AtBase::of(joined, test, false, failed), AtBase::NotProven);
        // It doesn't run, or the command can pass without it passing.
        for run in [
            "bash -n scripts/build.test.sh",
            "test -f scripts/build.test.sh",
            "! bash scripts/build.test.sh",
            "grep -q licence scripts/build.test.sh",
            "bash scripts/other-build.test.sh",
            "bash scripts/build.test.sh --only other",
            "bash scripts/build.test.sh &",
            "bash scripts/build.test.sh | tail -5",
            "bash scripts/build.test.sh || true",
            "bash scripts/build.test.sh; ls",
            "ls || bash scripts/build.test.sh",
        ] {
            assert!(!picks(run), "{run}");
            assert_eq!(AtHead::of(run, test, true, ""), AtHead::NotRun, "{run}");
        }
    }

    #[test]
    fn a_module_or_file_run_proves_only_a_test_it_shows_passing() {
        // Another test's pass isn't this one's, and -q doesn't say whose it was.
        let quiet = "cargo test -q --test a";
        let dots = "running 1 test\n.\ntest result: ok. 1 passed; 0 failed";
        assert_eq!(AtHead::of(quiet, ADDS, true, dots), AtHead::NotRun);
        // Ignored, or not there at all.
        let whole = "cargo test --test a";
        for line in ["test adds ... ignored", "test other ... ok"] {
            let output = format!("{line}\ntest result: ok. 1 passed; 0 failed; 1 ignored");
            assert_eq!(AtHead::of(whole, ADDS, true, &output), AtHead::NotRun);
            assert_eq!(AtBase::of(whole, ADDS, true, &output), AtBase::NotProven);
        }
        // The part that runs the module is read, not the last one.
        let two = "cargo test --test a && cargo test -q other";
        assert_eq!(AtHead::of(two, ADDS, true, dots), AtHead::NotRun);
        let run = "npx playwright test e2e/a.spec.ts";
        for line in [
            "[run/1]   |   ✓  1 e2e/a.spec.ts:2:1 › it adds (1ms)",
            "  ✓  1 e2e/a.spec.ts:2:1 › sums › it adds (retry #1) (1.2s)",
            "✔ it adds (0.5ms)",
            " ✓ src/a.test.ts > it adds 3ms",
            "ok 1 - it adds",
        ] {
            assert_eq!(
                AtHead::of(run, IT_ADDS, true, line),
                AtHead::Passed,
                "{line}"
            );
            assert_eq!(
                AtBase::of(run, IT_ADDS, true, line),
                AtBase::Passes,
                "{line}"
            );
        }
        for line in [
            "··\n  2 passed (1s)",
            "  -  1 e2e/a.spec.ts:2:1 › it adds",
            "ok 1 - it adds # SKIP",
            "  ✓  1 e2e/a.spec.ts:2:1 › it adds more (1ms)",
            "  ✓  1 e2e/a.spec.ts:2:1 › when full it adds (1ms)",
        ] {
            assert_eq!(
                AtHead::of(run, IT_ADDS, true, line),
                AtHead::NotRun,
                "{line}"
            );
            assert_eq!(
                AtBase::of(run, IT_ADDS, true, line),
                AtBase::NotProven,
                "{line}"
            );
        }
    }

    #[test]
    fn a_filter_that_matches_nothing_did_not_run_the_test() {
        let none = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 3 filtered out";
        assert_eq!(AtHead::of(RUN, ADDS, true, none), AtHead::NotRun);
        let ok = "[run/1]   | test math::adds ... ok\ntest result: ok. 1 passed";
        assert_eq!(AtHead::of(RUN, ADDS, true, ok), AtHead::Passed);
        assert_eq!(
            AtHead::of(RUN, ("tests/a.rs", "math::adds"), true, ok),
            AtHead::Passed
        );
        assert_eq!(AtHead::of(RUN, ADDS, false, ok), AtHead::Failed);
        let longer = "test math::adds_up ... ok\ntest re_adds ... ok";
        assert_eq!(AtHead::of(RUN, ADDS, true, longer), AtHead::NotRun);
        // -q names no passing test.
        let quiet = "cargo test -q adds";
        let dots = "running 1 test\n.\ntest result: ok. 1 passed; 0 failed";
        assert_eq!(AtHead::of(quiet, ADDS, true, dots), AtHead::Passed);
        assert_eq!(AtHead::of(quiet, ADDS, true, none), AtHead::NotRun);
        assert_eq!(AtHead::of(RUN, ADDS, true, dots), AtHead::NotRun);
        // Another runner's output isn't read when the command names the test.
        let named = "npx playwright test -g \"it adds\"";
        assert_eq!(AtHead::of(named, IT_ADDS, true, ""), AtHead::Passed);
    }

    #[test]
    fn a_piped_cargo_run_still_prints_its_results() {
        for (command, runs) in [
            (
                "cargo test adds 2>&1 | grep -E 'ok|FAILED'",
                "cargo test adds 2>&1 | tee /dev/stderr | grep -E 'ok|FAILED'",
            ),
            (
                "cd x && cargo test a | tail -5 && cargo test b|grep ok; ls | wc -l",
                "cd x && cargo test a | tee /dev/stderr | tail -5 && cargo test b| tee /dev/stderr |grep ok; ls | wc -l",
            ),
            (
                "cargo test 'a|b' | grep \"it's\\\"|ok\"",
                "cargo test 'a|b' | tee /dev/stderr | grep \"it's\\\"|ok\"",
            ),
        ] {
            assert_eq!(unfiltered(command), runs);
        }
        for command in [
            RUN,
            "cargo test adds || cargo test other",
            "cargo test adds && ls | grep a",
            "cargo test adds; ls | grep a",
            "grep -E 'cargo test|cargo run' README",
            "grep \"a|b\" \"cargo test|c\" README",
            "cargo test adds |& grep ok",
        ] {
            assert_eq!(unfiltered(command), command);
        }
    }

    #[test]
    fn only_the_tests_own_failure_counts_at_the_base() {
        let at = |ok, output| AtBase::of(RUN, ADDS, ok, output);
        assert_eq!(at(false, "test math::adds ... FAILED"), AtBase::Fails);
        assert_eq!(
            at(false, "test adds - should panic ... FAILED"),
            AtBase::Fails
        );
        assert_eq!(at(false, "---- math::adds stdout ----"), AtBase::Fails);
        assert_eq!(at(true, "test adds ... ok"), AtBase::Passes);
        assert_eq!(
            at(false, "error: could not compile `x` (test \"server\")"),
            AtBase::DoesNotCompile
        );
        // A name this one is a prefix or a suffix of failed; this test passed, or never ran.
        let longer = "test adds_up ... FAILED\ntest re_adds ... FAILED\n---- adds_up stdout ----";
        assert_eq!(at(false, longer), AtBase::NotProven);
        // A timeout, a container that didn't start, a filter that matched nothing.
        assert_eq!(
            at(false, "The command ran longer than 60 minutes"),
            AtBase::NotProven
        );
        assert_eq!(
            at(true, "test result: ok. 0 passed; 0 failed"),
            AtBase::NotProven
        );
    }

    #[test]
    fn a_compound_verify_whose_other_part_failed_first_proves_nothing() {
        let run = "! grep -q old src/lib.rs && cargo test adds";
        assert_eq!(
            AtBase::of(run, ADDS, false, "src/lib.rs: old"),
            AtBase::NotProven
        );
        assert_eq!(
            AtBase::of(run, ADDS, false, "test adds ... FAILED"),
            AtBase::Fails
        );
        // The test passed there, and a later part failed: it still proves nothing.
        let run = "cargo test adds && grep -q new README";
        assert_eq!(
            AtBase::of(run, ADDS, false, "test adds ... ok"),
            AtBase::Passes
        );
        let run = "grep -q adds README && npx playwright test -g \"it adds\"";
        assert_eq!(
            AtBase::of(run, IT_ADDS, false, "README: No such file: it adds"),
            AtBase::NotProven
        );
    }

    #[test]
    fn a_compound_verify_is_read_by_the_part_that_runs_the_test() {
        // Another part's `-q` isn't cargo's: a longer name's pass is not this test's.
        let run = "cargo test adds && grep -q new README";
        let longer = "test adds_up ... ok\ntest result: ok. 1 passed; 0 failed";
        assert_eq!(AtHead::of(run, ADDS, true, longer), AtHead::NotRun);
        assert_eq!(AtBase::of(run, ADDS, true, longer), AtBase::NotProven);
        let quiet = "grep new README; cargo test -q adds";
        assert_eq!(AtHead::of(quiet, ADDS, true, longer), AtHead::Passed);
        // Two runners in one verify: each test is read as its own runner's, by its file.
        let run = "cargo test adds && npx playwright test -g \"it adds\"";
        let both = "test adds ... ok\n  1 passed (3s)";
        assert_eq!(AtHead::of(run, IT_ADDS, true, both), AtHead::Passed);
        assert_eq!(AtHead::of(run, ADDS, true, both), AtHead::Passed);
        assert_eq!(AtBase::of(run, IT_ADDS, true, both), AtBase::Passes);
        let failed = "test adds ... ok\n  1) e2e/a.spec.ts:3:1 › it adds ───";
        assert_eq!(AtBase::of(run, IT_ADDS, false, failed), AtBase::Fails);
        assert_eq!(AtBase::of(run, ADDS, false, failed), AtBase::Passes);
        let broken = "error: could not compile `x` (test \"a\")";
        assert_eq!(AtBase::of(run, ADDS, false, broken), AtBase::DoesNotCompile);
        assert_eq!(AtBase::of(run, IT_ADDS, false, broken), AtBase::NotProven);
        // A test that failed while printing such an error did compile.
        let printed = "---- adds stdout ----\nerror: could not compile `y`";
        assert_eq!(AtBase::of(run, ADDS, false, printed), AtBase::Fails);
    }

    #[test]
    fn a_test_inside_a_source_file_is_only_marked_at_the_base() {
        let test = ("src/lib.rs", "adds");
        for (ok, output) in [(true, "test adds ... ok"), (false, "test adds ... FAILED")] {
            assert_eq!(AtBase::of(RUN, test, ok, output), AtBase::NotProven);
        }
        assert_eq!(
            AtHead::of(RUN, test, true, "test adds ... ok"),
            AtHead::Passed
        );
    }

    #[test]
    fn another_runners_failure_names_the_test() {
        let run = "npx playwright test -g \"it adds\"";
        for line in [
            "  1) [chromium] › e2e/a.spec.ts:3:1 › it adds ───",
            "  ✘  1 e2e/a.spec.ts:3:1 › it adds (1.2s)",
            " × src/a.test.ts > it adds",
            "not ok 1 - it adds",
        ] {
            assert_eq!(
                AtBase::of(run, IT_ADDS, false, line),
                AtBase::Fails,
                "{line}"
            );
        }
        let other = "  1) e2e/a.spec.ts:9:1 › it adds_more\n  ✓  2 e2e/a.spec.ts:3:1 › it adds";
        assert_eq!(AtBase::of(run, IT_ADDS, false, other), AtBase::NotProven);
        assert_eq!(AtBase::of(run, IT_ADDS, true, "1 passed"), AtBase::Passes);
    }

    #[test]
    fn test_files_are_told_from_source_files() {
        for path in [
            "crates/x/tests/server/a.rs",
            "tests/fixtures/a.json",
            "e2e/goals.spec.ts",
            "src/__tests__/a.ts",
            "src/a.test.ts",
            "pkg/a_test.go",
        ] {
            assert!(is_test_file(path), "{path}");
        }
        for path in ["src/lib.rs", "src/latest/a.rs", "src/attest.rs", "tests.rs"] {
            assert!(!is_test_file(path), "{path}");
        }
    }
}
