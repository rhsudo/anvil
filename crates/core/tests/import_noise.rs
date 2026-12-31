//! Ported from the Quiet side of the donor's `tests/explanation-noise.test.ts`: describe "rules: imports are cut only
//! when they widen" (line 68) and "quiet changes: the same import rule as Reduce noise" (line 181), with the real
//! tree-sitter runtime.
//!
//! The donor's `cuts` ran Reduce noise's layer 1 (`ruleCutsFor`: `noiseRequests`, the worker's `noiseAnswer`,
//! `ruleNoise`) and read each hunk's cut reason. Reduce noise is Explanation's, a later group; its one import rule is
//! ported, so `cuts` here gives `import only` where `import_only_hunk` cuts a modified file's hunk, as `ruleNoise` does
//! first at both levels, and null otherwise. Its other cuts (whitespace, formatting, comments) never apply to these
//! cases, which all change imports; the level is not read, as the import rule cuts at both. `both` still runs the two
//! levels, so the expected lists keep the donor's length.
//!
//! Dropped: the wall-clock budgets of "perf: a large file with many import-only hunks stays instant" (line 266,
//! `assertPerf` against `perfBudget(25)` and `perfBudget(800)`): timings on another runtime and machine say nothing
//! about the port. Its assertions on what is quiet are kept.
//!
//! The donor's Go module path `<code host>.com/acme/x` is `example.com/acme/x` here (Anvil names no such host): the
//! rule reads only that its first element has a dot, so the case is the same.
//!
//! Added: `file_noise_blocks_answers_a_noise_job_with_imports`, for the worker's `noise` job, which the donor tested
//! only through the browser.
//!
//! Differences in form: patches built with jsdiff's `structuredPatch` are built with `similar`, with an ambiguous run
//! slid down to jsdiff's cut (`support/slid_hunks.rs`); the perf case asserts the donor's hunk count.

#[path = "support/slid_hunks.rs"]
mod slid_hunks;

use std::collections::HashMap;

use anvil_core::code::import_noise::*;
use anvil_core::code::semantic_noise::{NoiseKind, block_key, change_blocks, comparison_texts};
use anvil_core::code::syntax_scope::syntax_language;
use anvil_core::diff::gaps::{GapHunk, parse_patch};

fn hunks_of(before: &str, after: &str, context: usize) -> Vec<GapHunk> {
    let diff = similar::TextDiff::from_lines(before, after);
    slid_hunks::slid(parse_patch(
        &diff.unified_diff().context_radius(context).to_string(),
    ))
}
fn text(lines: &[&str]) -> String {
    format!("{}\n", lines.join("\n"))
}

/// Layer 1's import cut for each hunk of one file's change (None: kept). `before` None is an added file.
fn cuts(path: &str, before: Option<&str>, after: &str) -> Vec<Option<&'static str>> {
    let Some(before) = before else {
        // An added file is never a widening: none of its hunks is read.
        return hunks_of("", after, 3).iter().map(|_| None).collect();
    };
    let hunks = hunks_of(before, after, 3);
    // As `noiseAnswer`: both sides' import nodes, when a hunk passes the pre-filter.
    let file = syntax_language(path)
        .filter(|_| import_candidates(path, &hunks))
        .and_then(|language| {
            let texts = comparison_texts(after, &hunks)?;
            Some(FileImports {
                before: imports(language, &texts.before)?,
                after: imports(language, &texts.after)?,
            })
        });
    hunks
        .iter()
        .map(|hunk| {
            import_only_hunk(path, &numbered(hunk), file.as_ref(), Some(before))
                .then_some("import only")
        })
        .collect()
}
fn both(path: &str, before: &str, after: &str) -> Vec<Option<&'static str>> {
    let mut v = cuts(path, Some(before), after);
    v.extend(cuts(path, Some(before), after));
    v
}
const IMPORT: Option<&str> = Some("import only");

fn go(extra: &str) -> String {
    let mut rows = vec!["package a", "", "import (", "\t\"fmt\""];
    if !extra.is_empty() {
        rows.push(extra);
    }
    rows.extend([")", "", "func F() { fmt.Println() }"]);
    text(&rows)
}

// ── Rules: imports are cut only when they widen ─────────────────────────────

#[test]
fn positives_a_new_plain_name_from_a_module_the_file_already_imports_is_cut_at_both_levels() {
    // A new line in a multi-line TS import, and a new statement from a module already imported.
    assert_eq!(
        both(
            "src/a.ts",
            &text(&["import {", "  alpha,", "} from './x';", "", "run(alpha);"]),
            &text(&[
                "import {",
                "  alpha,",
                "  beta,",
                "} from './x';",
                "",
                "run(alpha);"
            ])
        ),
        [IMPORT, IMPORT]
    );
    assert_eq!(
        both(
            "src/a.ts",
            &text(&["import { alpha } from './x';", "", "run(alpha);"]),
            &text(&[
                "import { alpha } from './x';",
                "import { beta } from './x';",
                "",
                "run(alpha);"
            ])
        ),
        [IMPORT, IMPORT]
    );
    // A standard-library spec in an existing Go block.
    assert_eq!(
        both("a.go", &go(""), &go("\t\"strings\"")),
        [IMPORT, IMPORT]
    );
    // A Rust use from a path the file already uses, and a Java single-type import from a package it already imports.
    assert_eq!(
        both(
            "src/a.rs",
            &text(&["use crate::error::Result;", "", "fn f() {}"]),
            &text(&[
                "use crate::error::Result;",
                "use crate::error::Failure;",
                "",
                "fn f() {}"
            ])
        ),
        [IMPORT, IMPORT]
    );
    assert_eq!(
        both(
            "src/A.java",
            &text(&["package p;", "import a.b.Alpha;", "", "class A {}"]),
            &text(&[
                "package p;",
                "import a.b.Alpha;",
                "import a.b.Beta;",
                "",
                "class A {}"
            ])
        ),
        [IMPORT, IMPORT]
    );
}

#[test]
fn a_changed_import_line_is_never_a_widening_even_a_to_a_b() {
    assert_eq!(
        both(
            "src/a.ts",
            &text(&["import { alpha } from './x';", "", "run(alpha);"]),
            &text(&["import { alpha, beta } from './x';", "", "run(alpha);"])
        ),
        [None, None]
    );
    assert_eq!(
        both(
            "src/a.rs",
            &text(&["use crate::error::Result;", "fn f() {}"]),
            &text(&["use crate::error::{Failure, Result};", "fn f() {}"])
        ),
        [None, None]
    );
}

#[test]
fn round_2_a_lodash_swap_across_hunks_is_kept() {
    let filler: Vec<String> = (0..10).map(|i| format!("const v{i} = {i};")).collect();
    let filler: Vec<&str> = filler.iter().map(String::as_str).collect();
    let mut before = vec!["import debounce from 'lodash/debounce';"];
    before.extend(&filler);
    before.extend(["import { map } from 'lodash-es';", "", "debounce(map);"]);
    let mut after = filler.clone();
    after.extend([
        "import { map } from 'lodash-es';",
        "import { debounce } from 'lodash-es';",
        "",
        "debounce(map);",
    ]);
    assert_eq!(
        cuts("src/a.ts", Some(&text(&before)), &text(&after)),
        [None, None]
    );
}

#[test]
fn round_2_a_name_that_shadows_a_global_is_kept() {
    let before = text(&["import { map } from 'bluebird';", "", "map([]);"]);
    assert_eq!(
        both(
            "src/a.ts",
            &before,
            &text(&[
                "import { map } from 'bluebird';",
                "import { Promise } from 'bluebird';",
                "",
                "map([]);"
            ])
        ),
        [None, None]
    );
    // A name the old file already uses, as a local or anything else.
    let local = text(&[
        "import { map } from 'bluebird';",
        "const filter = 1;",
        "",
        "map([]);",
    ]);
    assert_eq!(
        both(
            "src/a.ts",
            &local,
            &text(&[
                "import { map } from 'bluebird';",
                "import { filter } from 'bluebird';",
                "const filter = 1;",
                "",
                "map([]);"
            ])
        ),
        [None, None]
    );
}

#[test]
fn round_2_python_is_never_import_only() {
    assert_eq!(
        both(
            "m.py",
            &text(&["from .safe import read", "", "read()"]),
            &text(&[
                "from .safe import read",
                "from .safe import open",
                "",
                "read()"
            ])
        ),
        [None, None]
    );
    assert_eq!(
        both(
            "m.py",
            &text(&["import os", "import json", "", "os.getcwd()"]),
            &text(&["import json", "import os", "", "os.getcwd()"])
        ),
        [None, None]
    );
    assert_eq!(
        both(
            "app/apps.py",
            &text(&["from django.apps import AppConfig", "", "x = 1"]),
            &text(&[
                "from django.apps import AppConfig",
                "from . import signals",
                "",
                "x = 1"
            ])
        ),
        [None, None]
    );
}

#[test]
fn round_2_a_csharp_namespace_swap_is_kept() {
    assert_eq!(
        both(
            "A.cs",
            &text(&["using System;", "using Old.Json;", "", "class A {}"]),
            &text(&["using System;", "using New.Json;", "", "class A {}"])
        ),
        [None, None]
    );
}

#[test]
fn round_2_import_type_is_kept() {
    let before = text(&["import { alpha } from './x';", "", "run(alpha);"]);
    let add = |line: &str| text(&["import { alpha } from './x';", line, "", "run(alpha);"]);
    assert_eq!(
        both(
            "src/a.ts",
            &before,
            &add("import type { Beta } from './x';")
        ),
        [None, None]
    );
    assert_eq!(
        both(
            "src/a.ts",
            &before,
            &add("import { type Beta } from './x';")
        ),
        [None, None]
    );
}

#[test]
fn aliases_defaults_namespaces_new_modules_side_effects_and_removals_are_kept() {
    let before = text(&["import { alpha } from './x';", "", "run(alpha);"]);
    let add = |line: &str| text(&["import { alpha } from './x';", line, "", "run(alpha);"]);
    for line in [
        "import { beta as b } from './x';",
        "import gamma from './x';",
        "import * as ns from './x';",
        "import { beta } from './y';",
        "import './x';",
    ] {
        assert_eq!(
            both("src/a.ts", &before, &add(line)),
            [None, None],
            "{line}"
        );
    }
    assert_eq!(
        both("src/a.ts", &add("import { beta } from './x';"), &before),
        [None, None],
        "A removal"
    );
    for spec in [
        "\t\"example.com/acme/x\"",
        "\t_ \"embed\"",
        "\t. \"strings\"",
        "\tstr \"strings\"",
    ] {
        assert_eq!(both("a.go", &go(""), &go(spec)), [None, None], "{spec}");
    }
    assert_eq!(
        both(
            "src/a.rs",
            &text(&["use crate::error::Result;", "", "fn f() {}"]),
            &text(&[
                "use crate::error::Result;",
                "use other::Thing;",
                "",
                "fn f() {}"
            ])
        ),
        [None, None],
        "A Rust path the file never used"
    );
    assert_eq!(
        both(
            "src/a.rs",
            &text(&["use crate::error::Result;", "", "fn f() {}"]),
            &text(&[
                "use crate::error::Result;",
                "pub use crate::error::Failure;",
                "",
                "fn f() {}"
            ])
        ),
        [None, None],
        "pub use"
    );
    assert_eq!(
        both(
            "src/A.java",
            &text(&["package p;", "import a.b.Alpha;", "", "class A {}"]),
            &text(&[
                "package p;",
                "import a.b.Alpha;",
                "import a.b.*;",
                "",
                "class A {}"
            ])
        ),
        [None, None],
        "A wildcard"
    );
}

#[test]
fn entry_files_statements_after_an_import_template_literals_and_added_files_are_kept() {
    let widened = (
        text(&["import { alpha } from './x';", "", "run(alpha);"]),
        text(&[
            "import { alpha } from './x';",
            "import { beta } from './x';",
            "",
            "run(alpha);",
        ]),
    );
    for path in ["src/index.ts", "lib/index.js"] {
        assert_eq!(both(path, &widened.0, &widened.1), [None, None], "{path}");
    }
    assert_eq!(
        both(
            "src/a.ts",
            &widened.0,
            &text(&[
                "import { alpha } from './x';",
                "import { beta } from './x'; run(beta);",
                "",
                "run(alpha);"
            ])
        ),
        [None, None]
    );
    let literal = |extra: &[&str]| {
        let mut rows = vec!["import { alpha } from './x';", "const example = `"];
        rows.extend(extra);
        rows.extend(["`;", "show(example, alpha);"]);
        text(&rows)
    };
    assert_eq!(
        both(
            "src/a.ts",
            &literal(&[]),
            &literal(&["import { beta } from './x';"])
        ),
        [None, None]
    );
    let added = text(&["import { alpha } from './x';"]);
    let mut twice = cuts("src/new.ts", None, &added);
    twice.extend(cuts("src/new.ts", None, &added));
    assert_eq!(twice, [None, None]);
}

// ── Quiet changes: the same import rule as Reduce noise ─────────────────────

/// Quiet changes in Changes and Explanation diffs (#396) take the same rule: the comparison marks a patch hunk's
/// blocks `imports` only where layer 1 cuts it as "import only". The view's hunks follow its context lines; the rule
/// reads the patch at the host's 3. `pick` compares only those patch hunks, as a topic does, with the file's old text
/// from the view. The answer is per patch hunk.
fn quiet_imports_with(
    path: &str,
    before: &str,
    after: &str,
    pick: Option<&[usize]>,
    context: usize,
) -> Vec<Option<&'static str>> {
    let all = hunks_of(before, after, 3);
    let patch: Vec<GapHunk> = match pick {
        Some(pick) => pick.iter().map(|&i| all[i].clone()).collect(),
        None => all.clone(),
    };
    let view = if pick.is_some() {
        patch.clone()
    } else {
        hunks_of(before, after, context)
    };
    let language = syntax_language(path).expect("a language");
    let with = if pick.is_some() {
        WithImports::After
    } else {
        WithImports::Both
    };
    let result = noise(language, after, &view, with);
    let blocks = with_import_blocks(language, path, &patch, pick.map(|_| before), &result);
    let kinds: HashMap<String, NoiseKind> = blocks
        .iter()
        .map(|b| (block_key(b.old_start, b.new_start), b.kind))
        .collect();
    patch
        .iter()
        .map(|hunk| {
            let found: Vec<Option<NoiseKind>> = change_blocks(std::slice::from_ref(hunk))
                .iter()
                .map(|b| kinds.get(&block_key(b.old_start, b.new_start)).copied())
                .collect();
            if !found.is_empty() && found.iter().all(|k| *k == Some(NoiseKind::Imports)) {
                Some("import only")
            } else if found.contains(&Some(NoiseKind::Imports)) {
                Some("part")
            } else {
                None
            }
        })
        .collect()
}
fn quiet_imports(path: &str, before: &str, after: &str) -> Vec<Option<&'static str>> {
    quiet_imports_with(path, before, after, None, 3)
}
fn ts(extra: &[&str]) -> String {
    let mut rows = vec!["import { alpha } from './x';"];
    rows.extend(extra);
    rows.extend(["", "run(alpha);"]);
    text(&rows)
}

#[test]
fn changes_quiets_exactly_the_hunks_layer_1_cuts_as_import_only_at_both_levels() {
    let rs = |extra: &[&str]| {
        let mut rows = vec!["use crate::error::Result;"];
        rows.extend(extra);
        rows.extend(["", "fn f() {}"]);
        text(&rows)
    };
    let java = |extra: &[&str]| {
        let mut rows = vec!["package p;", "import a.b.Alpha;"];
        rows.extend(extra);
        rows.extend(["", "class A {}"]);
        text(&rows)
    };
    let cases: Vec<(&str, String, String)> = vec![
        ("src/a.ts", ts(&[]), ts(&["import { beta } from './x';"])),
        (
            "src/a.ts",
            text(&["import {", "  alpha,", "} from './x';", "", "run(alpha);"]),
            text(&[
                "import {",
                "  alpha,",
                "  beta,",
                "} from './x';",
                "",
                "run(alpha);",
            ]),
        ),
        ("a.go", go(""), go("\t\"strings\"")),
        ("src/a.rs", rs(&[]), rs(&["use crate::error::Failure;"])),
        ("src/A.java", java(&[]), java(&["import a.b.Beta;"])),
        ("src/a.ts", ts(&[]), ts(&["import { beta } from './y';"])),
        ("src/a.ts", ts(&[]), ts(&["import { z } from 'zod';"])),
        ("a.go", go(""), go("\t\"example.com/acme/x\"")),
        ("src/a.rs", rs(&[]), rs(&["use other::Thing;"])),
        (
            "src/a.ts",
            ts(&[]),
            ts(&["import { beta as b } from './x';"]),
        ),
        (
            "src/a.ts",
            ts(&[]),
            ts(&["import type { Beta } from './x';"]),
        ),
        (
            "src/index.ts",
            ts(&[]),
            ts(&["import { beta } from './x';"]),
        ),
        (
            "m.py",
            text(&["from .safe import read", "", "read()"]),
            text(&[
                "from .safe import read",
                "from .safe import open",
                "",
                "read()",
            ]),
        ),
    ];
    for (path, before, after) in &cases {
        let quiet = quiet_imports(path, before, after);
        // Both levels cut the same import hunks (see the header).
        let conservative = cuts(path, Some(before), after);
        let aggressive = cuts(path, Some(before), after);
        assert_eq!(quiet, conservative, "{path}: {after}");
        assert_eq!(quiet, aggressive, "{path}: {after}");
    }
    assert_eq!(
        quiet_imports(cases[0].0, &cases[0].1, &cases[0].2),
        [IMPORT],
        "The rule does quiet a widening"
    );
}

#[test]
fn an_import_of_a_module_or_package_the_file_did_not_import_is_never_quiet_it_is_a_new_dependency()
{
    for line in [
        "import { z } from 'zod';",
        "import { beta } from './y';",
        "import gamma from 'gamma';",
    ] {
        assert_eq!(
            quiet_imports("src/a.ts", &ts(&[]), &ts(&[line])),
            [None],
            "{line}"
        );
    }
    assert_eq!(
        quiet_imports("a.go", &go(""), &go("\t\"example.com/acme/x\"")),
        [None]
    );
    assert_eq!(
        quiet_imports(
            "src/A.java",
            &text(&["package p;", "import a.b.Alpha;", "", "class A {}"]),
            &text(&[
                "package p;",
                "import a.b.Alpha;",
                "import c.d.Gamma;",
                "",
                "class A {}"
            ])
        ),
        [None]
    );
}

#[test]
fn round_1_of_512_an_import_with_a_tool_directive_in_or_after_it_is_never_quiet_nor_cut() {
    for line in [
        "import { beta } from './x'; // eslint-disable-line no-unused-vars",
        "import { beta } from './x'; // @ts-ignore",
        "import { beta } from './x'; /* biome-ignore lint: reason */",
        "import { beta } from './x'; // prettier-ignore",
    ] {
        assert_eq!(
            quiet_imports("src/a.ts", &ts(&[]), &ts(&[line])),
            [None],
            "{line}"
        );
        assert_eq!(
            cuts("src/a.ts", Some(&ts(&[])), &ts(&[line])),
            [None],
            "{line}"
        );
    }
    let multi = |names: &[&str]| {
        let mut rows = vec!["import {", "  alpha,"];
        rows.extend(names);
        rows.extend(["} from './x';", "", "run(alpha);"]);
        text(&rows)
    };
    assert_eq!(
        quiet_imports(
            "src/a.ts",
            &multi(&[]),
            &multi(&["  beta, // eslint-disable-line"])
        ),
        [None],
        "Inside a multi-line import"
    );
    assert_eq!(
        quiet_imports("src/a.ts", &multi(&[]), &multi(&["  beta, // a note"])),
        [IMPORT],
        "A plain comment is still prose"
    );
}

#[test]
fn round_1_of_512_a_value_import_from_a_module_the_file_imported_only_as_types_is_a_new_runtime_dependency()
 {
    let side = |first: &str, extra: &[&str], last: &str| {
        let mut rows = vec![first];
        rows.extend(extra);
        rows.extend(["", last]);
        text(&rows)
    };
    let typed = |extra: &[&str]| side("import type { Alpha } from './x';", extra, "let a: Alpha;");
    assert_eq!(
        quiet_imports(
            "src/a.ts",
            &typed(&[]),
            &typed(&["import { beta } from './x';"])
        ),
        [None]
    );
    assert_eq!(
        cuts(
            "src/a.ts",
            Some(&typed(&[])),
            &typed(&["import { beta } from './x';"])
        ),
        [None]
    );
    let inline = |extra: &[&str]| side("import { type Alpha } from './x';", extra, "let a: Alpha;");
    assert_eq!(
        quiet_imports(
            "src/a.ts",
            &inline(&[]),
            &inline(&["import { beta } from './x';"])
        ),
        [None],
        "Every specifier a type"
    );
    let mixed = |extra: &[&str]| {
        side(
            "import { type Alpha, gamma } from './x';",
            extra,
            "let a: Alpha = gamma;",
        )
    };
    assert_eq!(
        quiet_imports(
            "src/a.ts",
            &mixed(&[]),
            &mixed(&["import { beta } from './x';"])
        ),
        [IMPORT],
        "A module that loads at run time"
    );
}

#[test]
fn round_1_of_512_the_rule_reads_the_hosts_hunks_so_a_views_context_lines_never_change_what_is_quiet()
 {
    let filler = [
        "const one = 1;",
        "const two = 2;",
        "const three = 3;",
        "const four = 4;",
    ];
    let mut before = vec!["import { alpha } from './x';"];
    before.extend(filler);
    before.push("run(alpha);");
    let mut after = vec![
        "import { alpha } from './x';",
        "import { beta } from './x';",
    ];
    after.extend(filler);
    after.push("run(alpha, beta);");
    let (before, after) = (text(&before), text(&after));
    for context in [1, 3] {
        assert_eq!(
            quiet_imports_with("src/a.ts", &before, &after, None, context),
            [None],
            "context {context}"
        );
    }
    assert_eq!(
        cuts("src/a.ts", Some(&before), &after),
        [None],
        "Reduce noise keeps it too"
    );
}

#[test]
fn fails_closed_a_mixed_hunk_a_parse_error_a_removal_stay_code() {
    assert_eq!(
        quiet_imports(
            "src/a.ts",
            &ts(&[]),
            &text(&[
                "import { alpha } from './x';",
                "import { beta } from './x';",
                "const extra = beta;",
                "",
                "run(alpha);"
            ])
        ),
        [None],
        "An import with code beside it"
    );
    assert_eq!(
        quiet_imports(
            "src/a.ts",
            &text(&["import { alpha } from './x';", "", "run(alpha"]),
            &text(&[
                "import { alpha } from './x';",
                "import { beta } from './x';",
                "",
                "run(alpha"
            ])
        ),
        [None],
        "A file that does not parse"
    );
    assert_eq!(
        quiet_imports("src/a.ts", &ts(&["import { beta } from './x';"]), &ts(&[])),
        [None],
        "A removal"
    );
}

#[test]
fn a_topics_few_hunks_read_the_files_real_old_text_a_name_from_a_module_another_hunk_adds_stays_shown()
 {
    let filler: Vec<String> = (0..10).map(|i| format!("// note {i}")).collect();
    let filler: Vec<&str> = filler.iter().map(String::as_str).collect();
    let side = |first: &[&str], middle: &[&str]| {
        let mut rows = vec!["import { alpha } from './x';"];
        rows.extend(first);
        rows.extend(&filler);
        rows.extend(middle);
        rows.extend(["", "run(alpha);"]);
        text(&rows)
    };
    let before = side(&[], &[]);
    // The first hunk imports a new package; the second takes another name from it.
    let after = side(&["import { a } from 'pkg';"], &["import { b } from 'pkg';"]);
    assert_eq!(
        quiet_imports("src/a.ts", &before, &after),
        [None, None],
        "Changes: both are a new package"
    );
    assert_eq!(
        quiet_imports_with("src/a.ts", &before, &after, Some(&[1]), 3),
        [None],
        "A topic of the second hunk alone"
    );
    let widened = side(&[], &["import { beta } from './x';"]);
    assert_eq!(
        quiet_imports_with("src/a.ts", &before, &widened, Some(&[0]), 3),
        [IMPORT],
        "A topic quiets a real widening"
    );
}

#[test]
fn a_large_file_with_many_import_only_hunks_is_quiet_throughout() {
    let modules: Vec<String> = (0..300).map(|i| format!("./m{i}")).collect();
    let body = |i: usize| (0..6).map(move |k| format!("export const v{i}_{k} = use{i}({k});"));
    let before: Vec<String> = modules
        .iter()
        .enumerate()
        .flat_map(|(i, m)| {
            std::iter::once(format!("import {{ use{i} }} from '{m}';")).chain(body(i))
        })
        .collect();
    let after: Vec<String> = modules
        .iter()
        .enumerate()
        .flat_map(|(i, m)| {
            [
                format!("import {{ use{i} }} from '{m}';"),
                format!("import {{ extra{i} }} from '{m}';"),
            ]
            .into_iter()
            .chain(body(i))
        })
        .collect();
    let before = format!("{}\n", before.join("\n"));
    let after = format!("{}\n", after.join("\n"));
    assert_eq!(
        quiet_imports("src/many.ts", &before, &after),
        vec![IMPORT; 300],
        "Every widening is quiet"
    );
    let hunks = hunks_of(&before, &after, 3);
    assert_eq!(hunks.len(), 300);
    // Both sides' import nodes come from the comparison's own trees: only the rule is added after it.
    let plain = noise(
        anvil_core::code::syntax_scope::SyntaxLanguage::Typescript,
        &after,
        &hunks,
        WithImports::None,
    );
    let result = noise(
        anvil_core::code::syntax_scope::SyntaxLanguage::Typescript,
        &after,
        &hunks,
        WithImports::Both,
    );
    let blocks = with_import_blocks(
        anvil_core::code::syntax_scope::SyntaxLanguage::Typescript,
        "src/many.ts",
        &hunks,
        None,
        &result,
    );
    assert_eq!(
        blocks
            .iter()
            .filter(|b| b.kind == NoiseKind::Imports)
            .count(),
        plain.blocks.len()
    );
}

#[test]
fn file_noise_blocks_answers_a_noise_job_with_imports() {
    // The worker's `noise` job as one call: the view's blocks, with Imports where the patch widens.
    let (before, after) = (ts(&[]), ts(&["import { beta } from './x';"]));
    let hunks = hunks_of(&before, &after, 3);
    let request = ImportsRequest {
        path: "src/a.ts",
        patch: &hunks,
        before: None,
    };
    let view = file_noise_blocks(
        anvil_core::code::syntax_scope::SyntaxLanguage::Typescript,
        &after,
        &hunks,
        Some(request),
    )
    .expect("within the size limit");
    assert_eq!(
        view.blocks.iter().map(|b| b.kind).collect::<Vec<_>>(),
        [NoiseKind::Imports]
    );
    let plain = file_noise_blocks(
        anvil_core::code::syntax_scope::SyntaxLanguage::Typescript,
        &after,
        &hunks,
        None,
    )
    .expect("blocks");
    assert_eq!(
        plain.blocks.iter().map(|b| b.kind).collect::<Vec<_>>(),
        [NoiseKind::Code]
    );
}
