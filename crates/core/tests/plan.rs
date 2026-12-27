//! The plan parser (goals/group-sessions): a valid plan, and each refusal with its line.

use anvil_core::local::plan::{Issue, Leaves, Plan, Step, missing_paths, parse, steps};

fn facts(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| (*s).to_owned()).collect()
}

const VALID: &str = "# Plan: faster reviews

Approach in prose.

## Group 1: Server

Adds the endpoint.

```md
## Group 9: not a group, it is in a fence
- [ ] not a step
```

Facts: 1, 2
Leaves main working: unused. Nothing calls the route yet.

- [ ] Add the route — verify: `cargo test -p anvil-server --test api`
- [ ] Check it by hand — verify: evidence

## Group 2: UI

Facts: 3
Leaves main working: complete. The last part.

- [ ] Show it — verify: `npm run check`

## Risks

- [x] not parsed: risks are not a group
";

#[test]
fn a_valid_plan_becomes_groups_and_steps() {
    let plan = parse(VALID, &facts(&["1", "2", "3"])).unwrap();
    assert_eq!(plan.groups.len(), 2);
    let g = &plan.groups[0];
    assert_eq!((g.n, g.title.as_str()), (1, "Server"));
    assert_eq!(g.facts, ["1", "2"]);
    assert!(g.summary.starts_with("Adds the endpoint."), "{}", g.summary);
    assert!(
        g.summary.contains("## Group 9"),
        "a fence stays prose: {}",
        g.summary
    );
    assert_eq!(
        g.steps,
        [
            Step {
                id: "1.1".into(),
                text: "Add the route".into(),
                verify: Some("cargo test -p anvil-server --test api".into())
            },
            Step {
                id: "1.2".into(),
                text: "Check it by hand".into(),
                verify: None
            },
        ]
    );
    assert_eq!(plan.groups[1].steps[0].id, "2.1");
}

fn refused(md: &str, ids: &[&str]) -> Vec<Issue> {
    parse(md, &facts(ids)).unwrap_err()
}

fn one(md: &str, ids: &[&str]) -> Issue {
    let issues = refused(md, ids);
    assert_eq!(issues.len(), 1, "{issues:#?}");
    issues.into_iter().next().unwrap()
}

#[test]
fn no_groups() {
    let i = one("# Plan\n\nJust prose.\n", &[]);
    assert_eq!(i.line, 0);
    assert!(i.message.contains("## Group 1: <title>"), "{}", i.message);
}

#[test]
fn a_numbering_gap() {
    let md = "## Group 1: A\nFacts: 1\nLeaves main working: unused. No caller.\n- [ ] a — verify: `true`\n\n## Group 3: B\nLeaves main working: complete. All of it.\n- [ ] b — verify: `true`\n";
    let i = one(md, &["1"]);
    assert_eq!((i.line, i.path.as_str()), (6, "Group 3"));
    assert!(i.message.contains("no gaps"), "{}", i.message);
}

#[test]
fn a_group_without_steps() {
    let md = "## Group 1: A\nFacts: 1\nLeaves main working: unused. No caller.\n- [ ] a — verify: `true`\n## Group 2: Empty\nLeaves main working: complete. Nothing here.\n";
    let i = one(md, &["1"]);
    assert_eq!((i.line, i.path.as_str()), (5, "Group 2"));
    assert!(i.message.contains("no steps"), "{}", i.message);
}

#[test]
fn an_unclear_step_line() {
    let md = "## Group 1: A\nFacts: 1\n- [ ] a — verify: `true`\n- [ ] forgot the verify\n";
    let i = one(md, &["1"]);
    assert_eq!((i.line, i.path.as_str()), (4, "Group 1"));
    assert!(i.message.contains("verify: `<command>`"), "{}", i.message);
}

#[test]
fn an_unclear_group_heading_and_a_step_outside_a_group() {
    let md = "- [ ] early — verify: `true`\n## Group one: A\n## Group 1: A\nFacts: 1\n- [ ] a — verify: `true`\n";
    let issues = refused(md, &["1"]);
    assert_eq!(
        issues.iter().map(|i| i.line).collect::<Vec<_>>(),
        [1, 2],
        "{issues:#?}"
    );
    assert!(issues[0].message.contains("under a group heading"));
    assert!(issues[1].message.contains("heading is unclear"));
}

#[test]
fn an_unknown_fact() {
    let md = "## Group 1: A\nFacts: 1, 7\n- [ ] a — verify: `true`\n";
    let i = one(md, &["1"]);
    assert_eq!((i.line, i.path.as_str()), (2, "Group 1"));
    assert!(i.message.contains("Fact 7"), "{}", i.message);
}

#[test]
fn a_fact_in_no_group() {
    let md = "## Group 1: A\nFacts: 1\n- [ ] a — verify: `true`\n";
    let i = one(md, &["1", "2"]);
    assert_eq!((i.line, i.path.as_str()), (0, "facts"));
    assert!(i.message.contains("Fact 2 is in no group"), "{}", i.message);
}

#[test]
fn every_issue_comes_back_at_once_in_line_order() {
    let md = "## Group 2: A\n- [ ] no verify\n";
    let issues = refused(md, &["1"]);
    assert!(issues.len() >= 3, "{issues:#?}");
    assert!(issues.windows(2).all(|w| w[0].line <= w[1].line));
}

#[test]
fn a_one_shot_plan_gives_its_step_lines_in_order_and_refuses_unclear_ones() {
    let md = "Approach.\n\n```\n- [ ] fenced — verify: `no`\n```\n\n- [ ] Add a — verify: `test -f a`\n- [ ] Look — verify: evidence\n";
    assert_eq!(
        steps(md, 1).unwrap(),
        [
            Step {
                id: "1.1".into(),
                text: "Add a".into(),
                verify: Some("test -f a".into())
            },
            Step {
                id: "1.2".into(),
                text: "Look".into(),
                verify: None
            },
        ]
    );
    let bad = steps("- [ ] Add a\n", 1).unwrap_err();
    assert_eq!((bad.len(), bad[0].line), (1, 1));
    assert!(bad[0].message.contains("unclear"));
    let none = steps("Just prose.", 1).unwrap_err();
    assert!(none[0].message.contains("no steps"));
}

#[test]
fn condition_steps_number_after_the_planned_steps_with_evidence() {
    use anvil_core::local::plan::condition_steps;

    let conditions = vec![
        "Use proto enums for Engine and BenchReason.".to_owned(),
        "Add an Unreachable bench reason for transport errors.".to_owned(),
    ];
    assert_eq!(
        condition_steps(2, 3, &conditions),
        [
            Step {
                id: "2.4".into(),
                text: "Use proto enums for Engine and BenchReason.".into(),
                verify: None,
            },
            Step {
                id: "2.5".into(),
                text: "Add an Unreachable bench reason for transport errors.".into(),
                verify: None,
            },
        ]
    );
    assert!(condition_steps(2, 3, &[]).is_empty());
}

#[test]
fn condition_steps_with_conditions_appends_an_approval_conditions_section() {
    use anvil_core::local::plan::with_conditions;

    let md =
        "## Context\n\nWhat the code does.\n\n## Steps\n\n- [ ] Add the route — verify: `true`\n";
    assert_eq!(
        with_conditions(md, 1, 1, &[]),
        md,
        "empty leaves markdown unchanged"
    );
    let out = with_conditions(md, 1, 1, &["Use proto enums.".to_owned()]);
    assert!(out.starts_with(md.trim_end()), "{out}");
    assert!(out.contains("\n## Approval conditions\n"), "{out}");
    assert!(
        out.contains("- [ ] 1.2 Use proto enums. — verify: evidence"),
        "{out}"
    );
}

/// No step waits on the reader: `verify: manual` is refused with the fix, in a goal's plan and a one-shot's.
#[test]
fn a_manual_step_is_refused_and_evidence_is_its_replacement() {
    let md = "## Group 1: A\n\nFacts: 1\n\n- [ ] Look — verify: manual\n";
    let issues = refused(md, &["1"]);
    assert!(
        issues
            .iter()
            .any(|i| i.message.contains("verify: evidence")),
        "{issues:#?}"
    );
    let bad = steps("- [ ] Look — verify: manual\n", 1).unwrap_err();
    assert!(bad[0].message.contains("verify: evidence"), "{bad:#?}");
    let ok = steps("- [ ] Look — verify: evidence\n", 1).unwrap();
    assert_eq!(ok[0].verify, None);
}

#[test]
fn a_plan_keeps_its_references() {
    let md = VALID.replace(
        "## Risks",
        "## References\n\n- ../itsaplan at 1a2b3c4\n\n```\n## not a heading\n```\n\n## Risks",
    );
    let plan = parse(&md, &facts(&["1", "2", "3"])).unwrap();
    assert_eq!(
        plan.references,
        "- ../itsaplan at 1a2b3c4\n\n```\n## not a heading\n```"
    );
    assert_eq!(plan.groups.len(), 2);
    assert_eq!(
        parse(VALID, &facts(&["1", "2", "3"])).unwrap().references,
        ""
    );
}

#[test]
fn a_cited_path_is_checked_with_route_characters_and_a_ref_is_not_a_path() {
    let have = ["src", "src/lib.rs", "ui"];
    let exists = |p: &str| have.contains(&p);
    let cited = |text: &str| {
        missing_paths(
            &format!("## Group 1: A\n\n- [ ] {text} — verify: `true`\n"),
            exists,
        )
        .into_iter()
        .map(|i| i.message)
        .collect::<Vec<_>>()
    };
    // A SvelteKit route and a scoped package are paths too.
    let route = cited("Edit `ui/src/routes/[id]/+page.svelte` and `packages/@scope/x/a.ts`");
    assert_eq!(route.len(), 2, "{route:?}");
    assert!(
        route[0].contains("`ui/src/routes/[id]/+page.svelte`"),
        "{route:?}"
    );
    // A ref or a repository name is not, unless its first folder is the repository's.
    assert!(cited("Rebase onto `origin/main` for `rh/anvil`").is_empty());
    let folder = cited("Split `src/missing` out of `src/lib.rs`");
    assert_eq!(folder.len(), 1, "{folder:?}");
    assert!(folder[0].contains("`src/missing`"), "{folder:?}");
}

#[test]
fn a_verify_naming_a_missing_path_or_a_line_that_starts_no_test_is_an_issue() {
    use anvil_core::local::plan::verify_issues;
    let spec = "import { test } from './anvil.ts';\n\ntest('opens', async () => {});\n";
    let files = [("e2e/a.spec.ts", spec), ("src/lib.rs", "")];
    let exists =
        |p: &str| p == "e2e" || p == "src" || p == "ui" || files.iter().any(|(f, _)| *f == p);
    let read = |p: &str| {
        files
            .iter()
            .find(|(f, _)| *f == p)
            .map(|(_, t)| t.to_string())
    };
    let check = |line: &str| {
        verify_issues(&format!("## Group 1: A\n\n{line}\n"), exists, read)
            .into_iter()
            .map(|i| (i.line, i.message))
            .collect::<Vec<_>>()
    };
    // Good: a path that is there, a test's line, a pattern in quotes, a test filter.
    for good in [
        "- [ ] Edit it — verify: `grep -q \"a/b.rs\" src/lib.rs`",
        "- [ ] Test it — verify: `npx playwright test e2e/a.spec.ts:3`",
        "- [ ] Rust — verify: `cargo test -p anvil-server --test server goals::`",
        "- [ ] Add a new spec — verify: `npx playwright test e2e/b.spec.ts`",
        "- [ ] Checked — verify: evidence",
    ] {
        assert!(check(good).is_empty(), "{good}: {:?}", check(good));
    }
    let missing = check("- [ ] Edit it — verify: `grep -q x src/gone.rs`");
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert_eq!(missing[0].0, 3);
    assert!(missing[0].1.contains("`src/gone.rs`"), "{missing:?}");
    let not_a_test = check("- [ ] Test it — verify: `npx playwright test e2e/a.spec.ts:1`");
    assert_eq!(not_a_test.len(), 1, "{not_a_test:?}");
    assert!(
        not_a_test[0].1.contains("`e2e/a.spec.ts:1`")
            && not_a_test[0].1.contains("import { test }"),
        "{not_a_test:?}"
    );
    // After `cd ui &&`, paths are the folder's.
    assert_eq!(
        check("- [ ] UI — verify: `cd ui && grep -q x src/lib.rs`").len(),
        1
    );
}

/// Each path is read from the last `cd` before it, inside its own parentheses.
#[test]
fn a_verify_path_is_read_from_the_last_cd_in_its_parentheses() {
    use anvil_core::local::plan::verify_issues;
    let have = ["web", "web/src", "web/src/a.test.ts", "src", "src/lib.rs"];
    let check = |verify: &str| {
        verify_issues(
            &format!("## Group 1: A\n\n- [ ] Test it — verify: `{verify}`\n"),
            |p| have.contains(&p),
            |p| have.contains(&p).then(String::new),
        )
        .into_iter()
        .map(|i| i.message)
        .collect::<Vec<_>>()
    };
    for good in [
        "cargo test -p x && (cd web && npm run gen && node --test src/a.test.ts)",
        "(cd web && node --test src/a.test.ts) && grep -q x src/lib.rs",
        "true; cd web; node --test src/a.test.ts",
        "cd web && cd src/.. && node --test src/a.test.ts && cd .. && grep -q x src/lib.rs",
        "cd 'web' && node --test src/a.test.ts",
        // A pattern's parenthesis closes nothing.
        "(cd web && grep -q 'a) b' src/a.test.ts)",
        // A folder that can't be known, until its parentheses close.
        "(cd $DIR && cat src/gone.rs) && grep -q x src/lib.rs",
        "cd ../other && cat src/gone.rs",
    ] {
        assert!(check(good).is_empty(), "{good}: {:?}", check(good));
    }
    for (bad, named) in [
        (
            "true && (cd web && cat src/lib.rs)",
            vec!["`web/src/lib.rs`"],
        ),
        (
            "(cd web && true) && cat src/a.test.ts",
            vec!["`src/a.test.ts`"],
        ),
        (
            "(cd $DIR && true) && cat src/gone.rs",
            vec!["`src/gone.rs`"],
        ),
        // `cd` as an argument moves nothing.
        ("grep -q cd web src/a.test.ts", vec!["`src/a.test.ts`"]),
        (
            "cat src/gone.rs && cd web && cat src/gone.rs",
            vec!["`src/gone.rs`", "`web/src/gone.rs`"],
        ),
    ] {
        let found = check(bad);
        assert_eq!(found.len(), named.len(), "{bad}: {found:?}");
        for (message, path) in found.iter().zip(named) {
            assert!(message.contains(path), "{bad}: {found:?}");
        }
    }
}

#[test]
fn a_verify_may_check_what_an_earlier_step_makes_and_each_spec_line_is_checked() {
    use anvil_core::local::plan::verify_issues;
    let spec = "import { test } from './anvil.ts';\n\ntest('opens', async () => {});\n";
    let exists = |p: &str| p == "e2e" || p == "src" || p == "e2e/a.spec.ts";
    let read = |p: &str| (p == "e2e/a.spec.ts").then(|| spec.to_owned());
    let made = verify_issues(
        "## Group 1: A\n\n- [ ] Write the new module `src/m.rs` — verify: evidence\n\
         - [ ] Check it — verify: `grep -q x src/m.rs`\n",
        exists,
        read,
    );
    assert!(made.is_empty(), "{made:?}");
    let lines = verify_issues(
        "## Group 1: A\n\n- [ ] Run both — verify: `npx playwright test e2e/a.spec.ts:3 e2e/a.spec.ts:1`\n",
        exists,
        read,
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].message.contains("`e2e/a.spec.ts:1`"), "{lines:?}");
}

mod group_plan {
    use anvil_core::local::plan::{Departure, GroupPlan, Step, departure, group_plan};

    const PLAN: &str = "## Context

`src/a.rs:12` reads the file:

```rust
fn read() {}
```

## Facts
- Fact 2: The page shows the count — proved by: 3.1, 3.2
- The API returns at most 100 rows — source: https://example.test/docs#limits
- `read` is called once — source: src/a.rs:40
### Unresolved
- The cache may be stale on resume.

## Steps
- [ ] Add the failing test — verify: `cargo test count`
- [ ] Show the count — verify: `cargo test count`

## Risks
A stale cache: step 3.2 reads it fresh.
";

    fn messages(md: &str) -> Vec<String> {
        group_plan(md, 3)
            .unwrap_err()
            .into_iter()
            .map(|i| i.message)
            .collect()
    }

    #[test]
    fn a_whole_plan_gives_its_steps_numbered_for_the_group() {
        let plan = group_plan(PLAN, 3).unwrap();
        assert_eq!(
            plan.facts,
            [("2".to_owned(), "The page shows the count".to_owned())]
        );
        assert_eq!(
            plan.steps,
            [
                Step {
                    id: "3.1".into(),
                    text: "Add the failing test".into(),
                    verify: Some("cargo test count".into())
                },
                Step {
                    id: "3.2".into(),
                    text: "Show the count".into(),
                    verify: Some("cargo test count".into())
                },
            ]
        );
    }

    #[test]
    fn each_section_is_required_once_and_not_empty() {
        let got =
            messages(&PLAN.replace("## Risks\nA stale cache: step 3.2 reads it fresh.\n", ""));
        assert_eq!(got, ["Add a `## Risks` section."]);
        let got = messages(&PLAN.replace(
            "## Risks\nA stale cache: step 3.2 reads it fresh.\n",
            "## Risks\n\n",
        ));
        assert_eq!(got, ["`## Risks` is empty."]);
        let got = messages(&format!("{PLAN}\n## Context\nagain\n"));
        assert_eq!(got, ["Write `## Context` once."]);
    }

    #[test]
    fn a_claim_needs_a_source_a_reader_can_open() {
        let got = messages(
            &PLAN
                .replace(" — source: src/a.rs:40", "")
                .replace("https://example.test/docs#limits", "the docs"),
        );
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].contains("can't be opened: \"the docs\""), "{got:?}");
        assert!(got[1].starts_with("This fact has no source"), "{got:?}");
    }

    #[test]
    fn every_fact_names_steps_the_plan_has() {
        let got = messages(&PLAN.replace("3.1, 3.2", "3.1, 3.9"));
        assert_eq!(
            got,
            ["Fact 2 is proved by step 3.9, which `## Steps` doesn't have."]
        );
    }

    /// A fact the goal plan doesn't give the group, or one left out, is read as given: a departure, decided by the reader.
    #[test]
    fn a_fact_added_or_left_out_is_read_not_refused() {
        let added = PLAN.replace("- Fact 2:", "- Fact 5: Another — proved by: 3.1\n- Fact 2:");
        assert_eq!(group_plan(&added, 3).unwrap().facts.len(), 2);
        let dropped = PLAN.replace(
            "- Fact 2: The page shows the count — proved by: 3.1, 3.2\n",
            "",
        );
        assert!(group_plan(&dropped, 3).unwrap().facts.is_empty());
    }

    fn plan(md: &str) -> GroupPlan {
        group_plan(md, 3).unwrap()
    }

    #[test]
    fn the_same_plan_in_other_words_of_whitespace_numbers_and_test_names_is_the_same() {
        let approved = plan(PLAN);
        let copied = PLAN
            .replace("- [ ] Add the failing", "- [ ] 3.1 Add  the failing")
            .replace(
                "shows the count —",
                "shows the count (test: tests/a.rs › count) —",
            );
        assert_eq!(departure(&approved, &plan(&copied)), Departure::Same);
    }

    #[test]
    fn a_test_name_with_brackets_is_no_changed_fact() {
        let named = PLAN.replace(
            "shows the count —",
            "shows the count (test: tests/a.rs › count (empty list)) —",
        );
        assert_eq!(departure(&plan(PLAN), &plan(&named)), Departure::Same);
    }

    #[test]
    fn a_changed_added_dropped_or_moved_step_departs_on_steps() {
        let approved = plan(PLAN);
        let changed = PLAN.replace("Show the count", "Show the total");
        let verify = PLAN.replacen("`cargo test count`", "`cargo test total`", 1);
        let added = PLAN.replace("\n## Risks", "- [ ] Tidy up — verify: evidence\n\n## Risks");
        let dropped = PLAN.replace("- [ ] Show the count — verify: `cargo test count`\n", "");
        let moved = PLAN
            .replace("- [ ] Add the failing test", "- [ ] TMP")
            .replace("- [ ] Show the count", "- [ ] Add the failing test")
            .replace("- [ ] TMP", "- [ ] Show the count");
        for md in [changed, verify, added, moved] {
            assert_eq!(departure(&approved, &plan(&md)), Departure::Steps, "{md}");
        }
        let dropped = plan(&dropped.replace("3.1, 3.2", "3.1"));
        assert_eq!(departure(&approved, &dropped), Departure::Steps);
    }

    #[test]
    fn a_changed_fact_departs_on_facts_even_with_its_steps_changed() {
        let approved = plan(PLAN);
        let fact = PLAN
            .replace("shows the count", "shows the total")
            .replace("Show the count", "Show the total");
        assert_eq!(departure(&approved, &plan(&fact)), Departure::Facts);
        let dropped = PLAN.replace(
            "- Fact 2: The page shows the count — proved by: 3.1, 3.2\n",
            "",
        );
        assert_eq!(departure(&approved, &plan(&dropped)), Departure::Facts);
    }

    #[test]
    fn with_no_approved_steps_every_plan_departs() {
        let none = GroupPlan::default();
        let fresh = plan(&PLAN.replace(
            "- Fact 2: The page shows the count — proved by: 3.1, 3.2\n",
            "",
        ));
        assert_eq!(departure(&none, &fresh), Departure::Steps);
        for d in [Departure::Same, Departure::Steps, Departure::Facts] {
            assert_eq!(Departure::parse(d.as_str()), Some(d));
        }
    }

    #[test]
    fn a_step_line_outside_steps_is_not_a_step() {
        let md = PLAN.replace(
            "A stale cache",
            "- [ ] Not a step — verify: `true`\nA stale cache",
        );
        assert_eq!(group_plan(&md, 3).unwrap().steps.len(), 2);
    }
}

mod issues_line {
    use anvil_core::local::plan::{lane_issues, parse};

    use super::{VALID, facts, one};

    const LANE: &str = "## Group 1: A\nFacts: 1\nIssues: ANVI-1, b2\nLeaves main working: unused. No caller.\n- [ ] a — verify: `true`\n\n## Group 2: B\nIssues: ANVI-3\nLeaves main working: complete. All of it.\n- [ ] b — verify: `true`\n";

    fn lane() -> Vec<(String, String)> {
        [
            ("a1", "ANVI-1"),
            ("b2", "ANVI-2"),
            ("c3", "ANVI-3"),
            ("d4", ""),
        ]
        .iter()
        .map(|(i, k)| ((*i).to_owned(), (*k).to_owned()))
        .collect()
    }

    #[test]
    fn present_and_absent() {
        let plan = parse(LANE, &facts(&["1"])).unwrap();
        assert_eq!(plan.groups[0].issues, ["ANVI-1", "b2"]);
        assert_eq!(plan.groups[1].issues, ["ANVI-3"]);
        let plan = parse(VALID, &facts(&["1", "2", "3"])).unwrap();
        assert!(plan.groups.iter().all(|g| g.issues.is_empty()));
    }

    #[test]
    fn malformed() {
        let i = one(&LANE.replace("ANVI-1, b2", "ANVI-1,, b2"), &["1"]);
        assert_eq!((i.line, i.path.as_str()), (3, "Group 1"));
        assert!(i.message.contains("unclear"), "{}", i.message);
        let i = one(&LANE.replace("ANVI-1, b2", ""), &["1"]);
        assert!(i.message.contains("unclear"), "{}", i.message);
        let i = one(&LANE.replace("ANVI-1, b2", "ANVI 1"), &["1"]);
        assert!(i.message.contains("unclear"), "{}", i.message);
        let i = one(&LANE.replace("ANVI-1, b2", "ANVI-1, anvi-1"), &["1"]);
        assert!(i.message.contains("named twice"), "{}", i.message);
        let i = one(&format!("Issues: a1\n\n{LANE}"), &["1"]);
        assert_eq!((i.line, i.path.as_str()), (1, "plan"));
        assert!(i.message.contains("belongs under a group"), "{}", i.message);
    }

    #[test]
    fn maps_by_id_and_by_key() {
        let plan = parse(&LANE.replace("ANVI-3", "anvi-3, D4"), &facts(&["1"])).unwrap();
        let got = lane_issues(&plan, &lane(), &[]).unwrap();
        assert_eq!(
            got,
            [
                (1, "a1".to_owned()),
                (1, "b2".to_owned()),
                (2, "c3".to_owned()),
                (2, "d4".to_owned())
            ]
        );
    }

    fn refusal(md: &str, separate: &[&str]) -> String {
        let plan = parse(md, &facts(&["1"])).unwrap();
        let issues = lane_issues(&plan, &lane(), &facts(separate)).unwrap_err();
        assert_eq!(issues.len(), 1, "{issues:#?}");
        issues[0].message.clone()
    }

    #[test]
    fn outside_the_lane() {
        let m = refusal(&LANE.replace("ANVI-3", "ANVI-9"), &[]);
        assert!(m.contains("ANVI-9 is not in the lane"), "{m}");
    }

    #[test]
    fn running_separately() {
        let m = refusal(LANE, &["c3"]);
        assert!(m.contains("ANVI-3 is running separately"), "{m}");
    }

    #[test]
    fn named_by_two_groups() {
        let m = refusal(&LANE.replace("Issues: ANVI-3", "Issues: a1"), &[]);
        assert!(m.contains("named by group 1 and group 2"), "{m}");
    }
}

#[test]
fn one_issue_by_id_and_key_in_one_group_is_named_twice_in_it() {
    use anvil_core::local::plan::lane_issues;
    let md = "## Group 1: A\nFacts: 1\nIssues: a1, ANVI-1\n- [ ] a — verify: `true`\n";
    let plan = parse(md, &facts(&["1"])).unwrap();
    let lane = [("a1".to_owned(), "ANVI-1".to_owned())];
    let issues = lane_issues(&plan, &lane, &[]).unwrap_err();
    assert_eq!(issues.len(), 1, "{issues:#?}");
    assert!(
        issues[0].message.contains("named twice in group 1"),
        "{}",
        issues[0].message
    );
}

/// Two groups, the first with `line` as its `Leaves main working:` line.
fn leaving(line: &str) -> String {
    format!(
        "## Group 1: A\nFacts: 1\n{line}\n- [ ] a — verify: `true`\n\n## Group 2: B\nLeaves main working: complete. \
         The rest.\n- [ ] b — verify: `true`\n"
    )
}

#[test]
fn each_group_of_several_says_how_it_leaves_main_working() {
    for (word, leaves) in [
        ("complete", Leaves::Complete),
        ("unused", Leaves::Unused),
        ("hidden", Leaves::Hidden),
        ("flag", Leaves::Flag),
    ] {
        let line = format!("Leaves main working: {word}. Nothing calls it.");
        let plan = parse(&leaving(&line), &facts(&["1"])).unwrap();
        assert_eq!(plan.groups[0].leaves, Some(leaves));
        assert!(
            plan.groups[0].summary.contains(&line),
            "the card and the brief show it: {}",
            plan.groups[0].summary
        );
    }
    let refused = |line: &str| {
        let issues = parse(&leaving(line), &facts(&["1"])).unwrap_err();
        assert_eq!(issues.len(), 1, "{line:?}: {issues:?}");
        assert!(
            issues[0].message.contains("Leaves main working: <complete"),
            "it gives the fix: {issues:?}"
        );
        (issues[0].line, issues[0].path.clone())
    };
    assert_eq!(refused(""), (1, "Group 1".into()), "missing");
    for unclear in [
        "Leaves main working:",
        "Leaves main working: fine. It works.",
        "Leaves main working: unused",
        "Leaves main working: unused.",
        "Leaves main working: unused — nothing calls it",
    ] {
        assert_eq!(refused(unclear), (3, "Group 1".into()), "{unclear}");
    }
    let twice = "Leaves main working: unused. No caller.\nLeaves main working: flag. Off.";
    let issues = parse(&leaving(twice), &facts(&["1"])).unwrap_err();
    assert!(
        issues.len() == 1 && issues[0].line == 4 && issues[0].message.contains("twice"),
        "{issues:?}"
    );
}

#[test]
fn a_one_group_plan_needs_no_line() {
    let plan = parse(
        "## Group 1: A\nFacts: 1\n- [ ] a — verify: `true`\n",
        &facts(&["1"]),
    )
    .unwrap();
    assert_eq!(plan.groups[0].leaves, None);
}

#[test]
fn a_plan_stored_before_the_line_reads_back() {
    let stored = r#"{"groups":[{"n":1,"title":"A","summary":"","facts":["1"],"steps":[]}]}"#;
    let plan: Plan = serde_json::from_str(stored).unwrap();
    assert_eq!(plan.groups[0].leaves, None);
}
