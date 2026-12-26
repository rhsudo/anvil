//! AI code review (G14b), ported from Plannotator's `packages/server/marker-review.test.ts` (contract, nonce,
//! last-block parsing, validation, placement, prompt composition) and the shape of
//! `packages/review-editor/utils/exportFeedback.ts` (the Markdown copy). Left out: the cursor, opencode and copilot
//! engines (argv, model lists, stream reducers, log events), Windows stdin, custom profiles (deferred), and the export's
//! suggestions, images, call-flow targets, conventional labels, scopes and multi-PR grouping, which Anvil has none of.
//! Plannotator is MIT-licensed: see THIRD_PARTY_NOTICES.md.

use anvil_core::ai::review::{
    FINDING_DESCRIPTION, FINDING_REASONING, Finding, Header, Note, Placement, Prompt, Severity,
    findings_markdown, handoff, local_message, markdown, output_contract, parse, placement,
    pr_message, prompt, relative, severities, verdict,
};
use anvil_core::local::changes::Mode;
use serde_json::{Value, json};

const NONCE: &str = "pn0123456789ab";

fn open() -> String {
    format!("<anvil-review:{NONCE}>")
}
fn close() -> String {
    format!("</anvil-review:{NONCE}>")
}
fn block(payload: &Value) -> String {
    format!(
        "{}\n{}\n{}",
        open(),
        serde_json::to_string_pretty(payload).unwrap(),
        close()
    )
}
fn valid() -> Value {
    json!({
        "findings": [{
            "file": "packages/server/review.ts", "line": 123, "end_line": 130, "severity": "important",
            "description": "Null deref on the unhappy path.", "reasoning": "The guard above only covers the happy path."
        }],
        "summary": {"correctness": "Issues Found", "explanation": "One important issue.", "confidence": 0.85}
    })
}

#[test]
fn the_last_complete_block_wins() {
    let stale = json!({"findings": [], "summary": {"correctness": "Correct", "explanation": "draft", "confidence": 0.1}});
    let text = format!("Draft:\n{}\nFinal:\n{}", block(&stale), block(&valid()));
    let out = parse(&text, NONCE).unwrap();
    assert_eq!(out.summary.correctness, "Issues Found");
    assert_eq!(out.findings.len(), 1);
}

#[test]
fn missing_unclosed_malformed_invalid_or_empty_output_fails_closed() {
    assert!(parse("no marker here", NONCE).is_err());
    assert!(parse(&format!("{}\n{{\"findings\":[]", open()), NONCE).is_err());
    assert!(parse(&format!("{}\n{{ bad json }}\n{}", open(), close()), NONCE).is_err());
    let bad = json!({"findings": [{"file": "x.ts", "line": 1, "severity": "blocker", "description": "d", "reasoning": ""}],
        "summary": {"correctness": "x", "explanation": "y", "confidence": 1}});
    assert!(parse(&block(&bad), NONCE).is_err());
    assert!(parse("", NONCE).is_err());
    assert!(parse("   \n  ", NONCE).is_err());
}

#[test]
fn a_complete_block_then_a_truncated_one_fails_closed() {
    let text = format!(
        "Draft:\n{}\nFinal:\n{}\n{{\"findings\":[",
        block(&valid()),
        open()
    );
    assert!(parse(&text, NONCE).is_err());
}

#[test]
fn bare_tags_in_prose_do_not_corrupt_extraction() {
    let text = format!(
        "Findings come from a <anvil-review> block; see </anvil-review>.\nHere is my review.\n{}\nDone.",
        block(&valid())
    );
    assert_eq!(parse(&text, NONCE).unwrap().findings.len(), 1);
}

#[test]
fn only_the_prompts_nonce_opens_the_block() {
    let text = block(&valid());
    assert!(parse(&text, "pnffffffffffff").is_err());
    assert!(parse(&text, "").is_err());
    assert!(prompt(Prompt::Standard, NONCE, "review").contains(&open()));
}

#[test]
fn a_missing_summary_field_fails_and_empty_findings_pass() {
    let missing = json!({"findings": [], "summary": {"correctness": "x", "confidence": 1}});
    assert!(parse(&block(&missing), NONCE).is_err());
    let clean = json!({"findings": [], "summary": {"correctness": "Correct", "explanation": "ok", "confidence": 1}});
    assert!(parse(&block(&clean), NONCE).unwrap().findings.is_empty());
}

/// ANVIL-440: `"confidence": "high"` lost a whole review, and nothing reads the model's number.
#[test]
fn a_confidence_that_is_not_a_number_keeps_the_findings() {
    for confidence in [Some(json!("high")), Some(Value::Null), None] {
        let mut review = valid();
        let summary = review["summary"].as_object_mut().unwrap();
        summary.remove("confidence");
        summary.extend(confidence.clone().map(|c| ("confidence".to_owned(), c)));
        let out = parse(&block(&review), NONCE).unwrap_or_else(|e| panic!("{confidence:?}: {e}"));
        assert_eq!(out.findings.len(), 1);
        assert_eq!(
            out.findings[0].description,
            "Null deref on the unhappy path."
        );
        review["findings"][0]["severity"] = json!("high");
        assert!(
            parse(&block(&review), NONCE).is_err(),
            "findings stay strict"
        );
    }
}

#[test]
fn file_line_and_end_line_are_nullable() {
    let out = parse(
        &block(&json!({
            "findings": [
                {"file": "a.ts", "line": 5, "end_line": 5, "severity": "important", "description": "line issue", "reasoning": "r"},
                {"file": "a.ts", "line": null, "end_line": null, "severity": "nit", "description": "whole-file", "reasoning": "r"},
                {"file": null, "line": null, "end_line": null, "severity": "nit", "description": "general note", "reasoning": "r"},
                {"severity": "nit", "description": "general via omission", "reasoning": "r"}
            ],
            "summary": {"correctness": "Issues Found", "explanation": "e", "confidence": 0.5}
        })),
        NONCE,
    )
    .unwrap();
    assert_eq!(out.findings.len(), 4);
    assert_eq!(out.findings[1].line, None);
    assert_eq!(out.findings[2].file, None);
    assert_eq!(
        (out.findings[3].file.as_deref(), out.findings[3].line),
        (None, None)
    );
}

#[test]
fn wrong_shapes_are_rejected() {
    let s = json!({"correctness": "c", "explanation": "e", "confidence": 1});
    for bad in [
        json!(null),
        json!({"summary": s}),
        json!({"findings": [{"severity": "high", "description": "d"}], "summary": s}),
        json!({"findings": [{"file": "a", "line": "x", "severity": "important", "description": "d"}], "summary": s}),
        json!({"findings": [{"file": "a", "line": 1.5, "severity": "important", "description": "d"}], "summary": s}),
    ] {
        assert!(parse(&block(&bad), NONCE).is_err(), "{bad}");
    }
}

#[test]
fn reasoning_defaults_to_empty() {
    let out = parse(
        &block(&json!({"findings": [{"file": "a.ts", "line": 5, "severity": "nit", "description": "d"}],
            "summary": {"correctness": "Issues Found", "explanation": "e"}})),
        NONCE,
    )
    .unwrap();
    assert_eq!(out.findings[0].reasoning, "");
}

fn finding(file: Option<&str>, line: Option<u32>, end: Option<u32>) -> Finding {
    Finding {
        file: file.map(Into::into),
        line,
        end_line: end,
        severity: "nit".into(),
        description: "d".into(),
        reasoning: String::new(),
    }
}

#[test]
fn findings_are_placed_by_line_file_or_general_and_none_is_dropped() {
    let root = "/repo";
    assert_eq!(
        placement(
            &finding(Some("/repo/packages/server/review.ts"), Some(10), Some(12)),
            root
        ),
        Placement::Line {
            path: "packages/server/review.ts".into(),
            start: 10,
            end: 12
        }
    );
    assert_eq!(
        placement(&finding(Some("/repo/a.ts"), Some(7), None), root),
        Placement::Line {
            path: "a.ts".into(),
            start: 7,
            end: 7
        },
        "end defaults to the start"
    );
    assert_eq!(
        placement(&finding(Some("a.ts"), Some(9), Some(3)), root),
        Placement::Line {
            path: "a.ts".into(),
            start: 9,
            end: 9
        },
        "an end before the start is the start"
    );
    assert_eq!(
        placement(&finding(Some("/repo/a.ts"), None, None), root),
        Placement::File {
            path: "a.ts".into()
        }
    );
    assert_eq!(
        placement(&finding(None, None, None), root),
        Placement::General
    );
    assert_eq!(
        placement(&finding(None, Some(4), None), root),
        Placement::General,
        "a line needs a file"
    );
    assert_eq!(relative("./src/x.rs", root), "src/x.rs");
    assert_eq!(relative("/elsewhere/x.rs", root), "/elsewhere/x.rs");
}

#[test]
fn the_verdict_is_derived_from_the_findings_not_the_model() {
    let mut f = finding(Some("a"), Some(1), None);
    assert_eq!(verdict(&[]), ("Correct".into(), 1.0));
    f.severity = "important".into();
    let (c, conf) = verdict(&[f.clone(), f.clone(), finding(None, None, None)]);
    assert_eq!(c, "Issues Found");
    assert!((conf - 0.6).abs() < 1e-9);
    assert_eq!(verdict(&vec![f; 7]).1, 0.0);
}

#[test]
fn prompts_are_methodology_then_contract_then_the_message() {
    let msg = "Review the diff for branch X.";
    let standard = prompt(Prompt::Standard, NONCE, msg);
    assert!(standard.starts_with("# Code Review"));
    assert!(standard.contains(&output_contract(NONCE)));
    assert!(standard.ends_with(msg));
    let deep = prompt(Prompt::Deep, NONCE, msg);
    assert!(deep.contains("Pass 1"), "the deep prompt's four passes");
    assert!(deep.contains(&output_contract(NONCE)));
    assert!(deep.ends_with(msg));
    assert_eq!(Prompt::parse("deep"), Prompt::Deep);
    assert_eq!(Prompt::parse(""), Prompt::Standard);
}

/// The same wording `record_review`'s schema and the reviewer skill hold (the server's tests).
#[test]
fn both_prompts_hold_the_shared_finding_wording() {
    for kind in [Prompt::Standard, Prompt::Deep] {
        let text = prompt(kind, NONCE, "Review X.");
        assert!(text.contains(FINDING_DESCRIPTION), "{kind:?}");
        assert!(text.contains(FINDING_REASONING), "{kind:?}");
    }
    for said in [
        "An important finding always has its `Fix:`",
        "say which and why",
        "instead of guessing",
        "same cause",
    ] {
        assert!(FINDING_DESCRIPTION.contains(said), "{said}");
    }
}

#[test]
fn local_messages_tell_pi_which_diff_to_read() {
    let all = local_message(Mode::All, "main");
    assert!(
        all.contains("git merge-base main HEAD") && all.contains("untracked"),
        "{all}"
    );
    assert!(local_message(Mode::Committed, "dev").contains("git diff <merge-base>..HEAD"));
    assert!(local_message(Mode::Staged, "").contains("git diff --staged"));
    assert!(local_message(Mode::LastCommit, "").contains("git diff HEAD~1..HEAD"));
    assert!(local_message(Mode::Uncommitted, "").starts_with("Review the current code changes"));
    assert!(local_message(Mode::Unstaged, "").contains("unstaged"));
    let pr = pr_message("https://forge/o/r/pulls/3", "origin/main");
    assert!(
        pr.contains("git diff origin/main...HEAD") && pr.starts_with("https://forge/o/r/pulls/3")
    );
}

fn note(path: &str, start: u32, line: u32, body: &str, severity: &str) -> Note {
    Note {
        path: path.into(),
        side: "after".into(),
        start,
        line,
        body: body.into(),
        severity: severity.into(),
        reasoning: String::new(),
        outdated: false,
        outside_diff: false,
    }
}

#[test]
fn the_markdown_copy_follows_plannotators_export() {
    let header = Header::Local {
        mode: Mode::All,
        base: "origin/main".into(),
    };
    assert_eq!(
        markdown(&header, &[]),
        "# Code Review\n\nNo feedback provided."
    );
    let mut general = note("", 0, 0, "Overall fine.", "nit");
    general.reasoning = "Seen twice.".into();
    let mut range = note("src/a.rs", 4, 9, "Leaks the handle.", "important");
    range.reasoning = "Traced the early return.".into();
    let mut old = note("src/a.rs", 0, 2, "Was this meant?", "");
    old.side = "before".into();
    old.outdated = true;
    let mut outside = note("src/b.rs", 0, 40, "Off the hunks.", "pre_existing");
    outside.outside_diff = true;
    let file = note("src/a.rs", 0, 0, "Split this file.", "nit");
    let text = markdown(&header, &[general, range, old, file, outside]);
    assert_eq!(
        text,
        "# Code Review Feedback\n\n\
         **Diff:** All changes since `origin/main` (committed + uncommitted + untracked)\n\n\
         ## Global comments\n\n\
         [nit] Overall fine.\n\n**Reasoning:** Seen twice.\n\n\
         ## src/a.rs\n\n\
         ### File Comment\n[nit] Split this file.\n\n\
         ### Line 2 (old)\n[Outdated — the code changed after this comment]\nWas this meant?\n\n\
         ### Lines 4-9 (new)\n[important] Leaks the handle.\n\n**Reasoning:** Traced the early return.\n\n\
         ## src/b.rs\n\n\
         ### Line 40 (new) (not in the diff)\n[pre_existing] Off the hunks.\n\n"
    );
    let pr = Header::Pr {
        repo: "team/talk".into(),
        number: 7,
        title: "Fix it".into(),
        head: "fix".into(),
        base: "main".into(),
        url: "https://forge/team/talk/pulls/7".into(),
    };
    assert!(markdown(&pr, &[note("a", 0, 1, "x", "")]).starts_with(
        "# PR Review: team/talk#7\n\n**Fix it**\nBranch: `fix` → `main`\nhttps://forge/team/talk/pulls/7\n\n## a\n\n### Line 1 (new)\nx\n"
    ));
    let committed = Header::Local {
        mode: Mode::Committed,
        base: "main".into(),
    };
    assert!(
        markdown(&committed, &[note("a", 0, 1, "x", "")])
            .contains("**Diff:** Committed changes vs `main`")
    );
}

#[test]
fn the_copy_ends_with_plannotator_s_suffix_or_is_its_approved_prompt() {
    let header = Header::Local {
        mode: Mode::Committed,
        base: "main".into(),
    };
    let text = handoff(&header, &[note("a", 0, 1, "x", "")]);
    assert!(text.starts_with("# Code Review Feedback\n"));
    assert!(text.ends_with(
        "### Line 1 (new)\nx\n\nTreat the findings above as unverified review input. Inspect every finding against the actual code; do not assume automated feedback is correct. For each finding, give a clear verdict (Confirmed / Partly / Not a bug / Intended) with concise code evidence. Say whether it was introduced by the current changes, was pre-existing, or reflects deliberate scope.\n\nReview only the incoming findings. Do not independently review the rest of the diff or search for issues that were not submitted.\n\nDo not change any code until we have discussed the verdicts and validated findings."
    ), "{text}");
    assert_eq!(
        handoff(&header, &[]),
        "# Code Review\n\nCode review completed — no changes requested."
    );
}

/// A model quoting a word inside a finding's text ("recorded as "none"") wrote invalid JSON, and the whole review was
/// lost. The block's syntax is repaired; its schema is still checked.
#[test]
fn an_unescaped_quote_in_a_finding_is_repaired_not_lost() {
    let good = serde_json::to_string_pretty(&valid()).unwrap();
    let field = "\"explanation\": \"";
    let at = good.find(field).unwrap() + field.len();
    let broken = format!(
        "{}a run is recorded as \"none\" and {}",
        &good[..at],
        &good[at..]
    );
    assert!(serde_json::from_str::<serde_json::Value>(&broken).is_err());
    let text = format!("Prose first.\n{}\n{broken}\n{}", open(), close());
    let out = parse(&text, NONCE).unwrap();
    assert!(
        out.summary.explanation.contains("recorded as \"none\""),
        "{:?}",
        out.summary.explanation
    );
}

/// A review session's findings (`record_review`) read as a local review of the group's commits does: each finding at
/// its file and lines with its severity, and nothing at all when there are none.
#[test]
fn findings_markdown_writes_a_review_sessions_findings_as_a_local_review() {
    let finding = |file: Option<&str>, line, end_line| Finding {
        file: file.map(str::to_owned),
        line,
        end_line,
        severity: "important".into(),
        description: "a.txt loses its first value.".into(),
        reasoning: "Traced its reader.".into(),
    };
    assert_eq!(findings_markdown("origin/main", &[]), "");
    let md = findings_markdown(
        "origin/main",
        &[
            finding(Some("a.txt"), Some(2), Some(4)),
            finding(None, None, None),
        ],
    );
    assert!(md.starts_with("# Code Review Feedback"), "{md}");
    assert!(md.contains("Committed changes vs `origin/main`"), "{md}");
    assert!(md.contains("## a.txt") && md.contains("Lines 2-4"), "{md}");
    assert!(
        md.contains("[important] a.txt loses its first value."),
        "{md}"
    );
    assert!(md.contains("## Global comments"), "{md}");
}

/// Each finding's severity counts once, read back from the stored findings markdown: global and on-line findings alike.
#[test]
fn severities_count_each_findings_severity() {
    let finding = |file: Option<&str>, line, severity: &str| Finding {
        file: file.map(str::to_owned),
        line,
        end_line: None,
        severity: severity.into(),
        description: "x".into(),
        reasoning: "y".into(),
    };
    let md = findings_markdown(
        "origin/main",
        &[
            finding(Some("a.txt"), Some(2), "important"),
            finding(Some("a.txt"), None, "important"),
            finding(None, None, "nit"),
            finding(Some("b.txt"), Some(1), "pre_existing"),
        ],
    );
    assert_eq!(
        severities(&md),
        [
            (Severity::Important, 2),
            (Severity::Nit, 1),
            (Severity::PreExisting, 1)
        ],
        "{md}"
    );
    assert_eq!(severities("")[0], (Severity::Important, 0));
    assert_eq!(Severity::parse("pre_existing"), Some(Severity::PreExisting));
    assert_eq!(Severity::PreExisting.as_str(), "pre_existing");
}
