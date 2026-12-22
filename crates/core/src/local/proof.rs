//! What a fact's named test proves: the final gate runs it at the goal's head, where it must pass, and at the goal's
//! base, where it must fail. The rules only, read from a command and its output; the server runs the commands.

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
        if !is_test_file(test.0) {
            // The base has its own version of that file, so what ran there isn't the goal's test.
            Self::NotProven
        } else if failed(cargo, test.1, output) {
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

/// The part of `command` whose cargo run holds the test: a verify may join commands (`cargo test a && grep -q b c`),
/// and another part's flags or output say nothing about this test. None for another runner's test, by its file.
fn cargo_part<'a>(command: &'a str, (file, name): Test) -> Option<&'a str> {
    let rust = |f: &str| {
        std::path::Path::new(f)
            .extension()
            .is_none_or(|e| e == "rs")
    };
    if !rust(file) {
        return None;
    }
    let parts = || {
        command
            .split("&&")
            .flat_map(|p| p.split([';', '|', '\n']))
            .filter(|p| p.contains(CARGO))
    };
    parts()
        .filter(|p| holds(p, name))
        .last()
        .or_else(|| parts().last())
}

/// The file and name of a fact's test (`<file> › <test name>`); None for one checked by hand.
pub fn named(test: &str) -> Option<Test<'_>> {
    let (file, name) = test.split_once(" › ")?;
    let (file, name) = (file.trim(), name.trim());
    (!file.is_empty() && !name.is_empty()).then_some((file, name))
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

/// The command that runs the test called `name`: the latest of the approved `verifies` (in plan order) that names it.
pub fn command_for<'a>(name: &str, verifies: &'a [String]) -> Option<&'a str> {
    verifies
        .iter()
        .rev()
        .map(String::as_str)
        .find(|v| holds(v, name))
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

/// Whether a run that passed really ran the test: a filter that matches nothing passes too. Only cargo's output is
/// read; `cargo test -q` names no passing test, so there one passing test is enough.
fn ran(command: &str, test: Test, output: &str) -> bool {
    let Some(part) = cargo_part(command, test) else {
        return true;
    };
    let quiet = part.split_whitespace().any(|w| w == "-q" || w == "--quiet");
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
        assert_eq!(named("a.rs › adds"), Some(("a.rs", "adds")));
        assert_eq!(named("e2e/a.ts › it adds"), Some(("e2e/a.ts", "it adds")));
        assert_eq!(named("checked by hand"), None);
        assert_eq!(named("a.rs › "), None);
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
            command_for("adds", &verifies),
            Some("cargo test --test all -- adds other")
        );
        // A longer name isn't this one, nor this one a longer's.
        assert_eq!(command_for("adds", &verifies[1..2]), None);
        assert_eq!(command_for("adds_up", &verifies[..1]), None);
        assert_eq!(
            command_for("it adds", &verifies),
            Some("npx playwright test -g \"it adds\"")
        );
        assert_eq!(command_for("gone", &verifies), None);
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
        // Another runner's output isn't read.
        assert_eq!(AtHead::of("npm test", IT_ADDS, true, ""), AtHead::Passed);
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
