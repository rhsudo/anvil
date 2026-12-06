//! Briefings: evidence, the key, and reading pi's answers. The donor's parsing rules (`src/workbench-service.ts`
//! `pump`: summary required and capped at 2000, 5 systems, 3 priorities, 400 characters each) and its evidence caps
//! (description 4000, 60 files, patch 2000, 45000 in all) are checked here; its workbench-service tests drive the
//! automatic queue and budget, which Anvil does not have.

use anvil_core::ai::briefing::*;
use anvil_core::diff::files::ChangedFile;
use anvil_core::workbench::ReviewMember;
use serde_json::Value;

fn member() -> ReviewMember {
    ReviewMember {
        url: "https://forge/o/r/pulls/1".into(),
        head_sha: "a1".into(),
        base_sha: "b1".into(),
        title: "Retry uploads".into(),
        description: "Why".into(),
        ..Default::default()
    }
}

fn file(name: &str, patch: usize) -> ChangedFile {
    ChangedFile {
        filename: name.into(),
        patch: Some("x".repeat(patch)),
        ..Default::default()
    }
}

#[test]
fn the_key_moves_with_commits_title_and_description_but_not_the_base() {
    let m = member();
    let k = key(&m);
    assert_eq!(k, key(&m.clone()));
    for changed in [
        ReviewMember {
            head_sha: "a2".into(),
            ..m.clone()
        },
        ReviewMember {
            title: "Other".into(),
            ..m.clone()
        },
        ReviewMember {
            description: "More".into(),
            ..m.clone()
        },
    ] {
        assert_ne!(key(&changed), k);
    }
    // A push to the base branch alone does not make every briefing out of date.
    assert_eq!(
        key(&ReviewMember {
            base_sha: "b2".into(),
            ..m.clone()
        }),
        k
    );
}

#[test]
fn evidence_is_capped_and_says_when_files_were_left_out() {
    let small: Value =
        serde_json::from_str(&evidence("u", "t", &"d".repeat(5000), &[file("a", 3000)])).unwrap();
    assert_eq!(small["description"].as_str().unwrap().len(), 4000);
    assert_eq!(small["files"][0]["patch"].as_str().unwrap().len(), 2000);
    assert_eq!(small["incomplete"], false);

    let many: Vec<ChangedFile> = (0..80).map(|i| file(&format!("f{i}"), 2000)).collect();
    let big = evidence("u", "t", "d", &many);
    assert!(big.len() <= 45_000);
    let big: Value = serde_json::from_str(&big).unwrap();
    assert!(big["files"].as_array().unwrap().len() < 60);
    assert_eq!(big["incomplete"], true);
}

#[test]
fn a_briefing_is_read_from_its_marker_block_and_capped() {
    let systems: Vec<String> = (0..7).map(|i| format!("s{i}")).collect();
    let answer = format!(
        "Thinking out loud {{\"summary\": \"fake\"}}\n<anvil-briefing:ab12>\n{}\n</anvil-briefing:ab12>",
        serde_json::json!({"summary": "y".repeat(2500), "systems": systems,
            "priorities": ["a", "b", "c", "d"]})
    );
    let b = parse(&answer, "ab12").unwrap();
    assert_eq!(b.summary.len(), 2000);
    assert_eq!(b.systems.len(), 5);
    assert_eq!(b.priorities, ["a", "b", "c"]);
    // The prompt carries the contract with the same tags.
    assert!(prompt("{}", "ab12").contains("<anvil-briefing:ab12>"));
}

#[test]
fn an_answer_without_a_block_or_a_summary_is_an_error() {
    assert!(parse("{\"summary\": \"text in a diff\"}", "ab12").is_err());
    assert!(
        parse(
            "<anvil-briefing:ab12>{\"systems\": []}</anvil-briefing:ab12>",
            "ab12"
        )
        .is_err()
    );
    // Another id is not this answer.
    assert!(
        parse(
            "<anvil-briefing:ff>{\"summary\": \"s\"}</anvil-briefing:ff>",
            "ab12"
        )
        .is_err()
    );
}

#[test]
fn the_daily_briefing_keeps_only_the_prs_it_was_given() {
    let input = [DailyInput {
        pr: "o/r#1".into(),
        title: "Retry uploads".into(),
        author: "ann".into(),
        summary: "Retries".into(),
        priorities: vec![],
    }];
    let p = daily_prompt(&input, "cd34");
    assert!(p.contains("<anvil-daily:cd34>") && p.contains("o/r#1"));
    let answer = r#"<anvil-daily:cd34>{"summary": "One PR waits.", "items": [
        {"pr": "o/r#1", "line": "Start here"}, {"pr": "o/r#9", "line": "Made up"}]}</anvil-daily:cd34>"#;
    let d = parse_daily(answer, "cd34", &["o/r#1".into()]).unwrap();
    assert_eq!(d.summary, "One PR waits.");
    assert_eq!(d.items, [("o/r#1".to_string(), "Start here".to_string())]);
}

#[test]
fn repeated_list_entries_are_kept_once() {
    let b = parse(
        r#"<anvil-briefing:ab12>{"summary": "s", "systems": ["api", "api ", "ui"], "priorities": ["x", "x"]}</anvil-briefing:ab12>"#,
        "ab12",
    )
    .unwrap();
    assert_eq!(b.systems, ["api", "ui"]);
    assert_eq!(b.priorities, ["x"]);
    let d = parse_daily(
        r#"<anvil-daily:cd34>{"summary": "s", "items": [{"pr": "o/r#1", "line": "a"}, {"pr": "o/r#1", "line": "b"}]}</anvil-daily:cd34>"#,
        "cd34",
        &["o/r#1".into()],
    )
    .unwrap();
    assert_eq!(d.items, [("o/r#1".to_string(), "a".to_string())]);
}
