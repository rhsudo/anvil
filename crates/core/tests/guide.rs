//! Ported from plannotator's `packages/core/guide-prompt.test.ts` (9 cases, `validateGuideOutput`), plus the marker
//! extraction from `server/marker-review.ts` (`extractLastMarkerBlock`) and the prompt pieces Anvil adds (the request,
//! the size estimate). The "outside the changeset" message drops plannotator's Commits-panel pointer.

use anvil_core::ai::guide::{
    FileRef, NO_SECTIONS, extract_marked, output_contract, prompt, prompt_limit, prompt_tokens,
    user_message, validate,
};
use anvil_core::ai::guide_noise::LeftOut;
use serde_json::{Value, json};

fn files() -> Vec<String> {
    ["src/a.ts", "src/b.ts", "src/c.ts"]
        .map(String::from)
        .to_vec()
}

fn guide(sections: Value) -> Value {
    json!({"title": "T", "intent": "I", "sections": sections, "unplacedFiles": []})
}

fn r(file: &str) -> FileRef {
    FileRef {
        file: file.into(),
        summary: None,
    }
}

#[test]
fn a_diffs_only_section_gets_a_fallback_title() {
    let g = validate(
        &guide(json!([{"title": "", "overview": "", "diffs": [{"file": "src/a.ts"}]}])),
        &files(),
    )
    .unwrap();
    assert_eq!(g.sections[0].title, "Untitled section");
    assert_eq!(g.sections[0].diffs, vec![r("src/a.ts")]);
}

#[test]
fn first_placement_wins_and_the_other_section_keeps_its_other_files() {
    let g = validate(
        &guide(json!([
            {"title": "One", "overview": "o", "diffs": [{"file": "src/a.ts"}]},
            {"title": "Two", "overview": "o", "diffs": [{"file": "src/a.ts"}, {"file": "src/b.ts"}]}
        ])),
        &files(),
    )
    .unwrap();
    assert_eq!(g.sections[0].diffs, vec![r("src/a.ts")]);
    assert_eq!(g.sections[1].diffs, vec![r("src/b.ts")]);
}

#[test]
fn refs_outside_the_changes_are_dropped_and_nothing_left_fails() {
    assert!(
        validate(
            &guide(json!([{"title": "X", "overview": "", "diffs": [{"file": "not/changed.ts"}]}])),
            &files()
        )
        .is_err()
    );
}

#[test]
fn a_guide_of_outside_files_says_so_with_a_count_and_three_examples() {
    let e = validate(
        &guide(json!([
            {"title": "X", "overview": "o", "diffs": [{"file": "other/one.ts"}, {"file": "other/two.ts"}]},
            {"title": "Y", "overview": "o", "diffs": [{"file": "other/three.ts"}, {"file": "other/four.ts"}]}
        ])),
        &files(),
    )
    .unwrap_err();
    assert!(e.contains("4 file(s) outside"), "{e}");
    assert!(e.contains("other/one.ts"));
    assert!(!e.contains("other/four.ts"));
}

#[test]
fn structural_emptiness_keeps_the_generic_message() {
    assert_eq!(
        validate(&guide(json!([])), &files()).unwrap_err(),
        NO_SECTIONS
    );
    assert_eq!(
        validate(
            &guide(json!([{"title": "S", "overview": "", "diffs": []}])),
            &files()
        )
        .unwrap_err(),
        NO_SECTIONS
    );
    assert!(validate(&json!("not an object"), &files()).is_err());
}

#[test]
fn a_prose_only_section_stays_but_one_that_lost_its_files_goes() {
    let g = validate(
        &guide(json!([
            {"title": "Context", "overview": "Background reading.", "diffs": []},
            {"title": "Ghost", "overview": "Had only invalid refs.", "diffs": [{"file": "not/changed.ts"}]},
            {"title": "Real", "overview": "o", "diffs": [{"file": "src/a.ts"}]}
        ])),
        &files(),
    )
    .unwrap();
    assert_eq!(
        g.sections
            .iter()
            .map(|s| s.title.as_str())
            .collect::<Vec<_>>(),
        ["Context", "Real"]
    );
}

#[test]
fn unplaced_is_every_changed_file_no_section_holds() {
    let mut raw = guide(json!([{"title": "S", "overview": "o", "diffs": [{"file": "src/a.ts"}]}]));
    raw["unplacedFiles"] = json!(["src/a.ts", "fake.ts", "src/b.ts"]);
    assert_eq!(
        validate(&raw, &files()).unwrap().unplaced,
        ["src/b.ts", "src/c.ts"]
    );
}

#[test]
fn summaries_carry_through_and_blank_ones_are_omitted() {
    let g = validate(
        &guide(json!([{"title": "S", "overview": "o", "diffs": [
            {"file": "src/a.ts", "summary": "Adds the thing."},
            {"file": "src/b.ts", "summary": "   "},
            {"file": "src/c.ts", "summary": 42}
        ]}])),
        &files(),
    )
    .unwrap();
    assert_eq!(
        g.sections[0].diffs,
        vec![
            FileRef {
                file: "src/a.ts".into(),
                summary: Some("Adds the thing.".into())
            },
            r("src/b.ts"),
            r("src/c.ts")
        ]
    );
}

#[test]
fn a_non_string_title_and_intent_are_coerced() {
    let mut raw = guide(json!([{"title": "S", "overview": "o", "diffs": [{"file": "src/a.ts"}]}]));
    raw["title"] = json!(42);
    raw["intent"] = json!({"nested": true});
    let g = validate(&raw, &files()).unwrap();
    assert_eq!((g.title.as_str(), g.intent.as_str()), ("Guided review", ""));
}

#[test]
fn the_last_complete_marker_block_is_taken_and_an_unclosed_one_is_nothing() {
    let text = "<anvil-guide:n1>{\"a\":1}</anvil-guide:n1> talk <anvil-guide:n1>{\"a\":2}</anvil-guide:n1>";
    assert_eq!(extract_marked(text, "n1").as_deref(), Some("{\"a\":2}"));
    assert_eq!(extract_marked("<anvil-guide:n1>{\"a\":1}", "n1"), None);
    assert_eq!(
        extract_marked("<anvil-guide:other>{}</anvil-guide:other>", "n1"),
        None,
        "another id is not ours"
    );
}

#[test]
fn the_prompt_carries_the_style_the_contract_and_the_request() {
    let left_out = [LeftOut {
        path: "src/b.ts".into(),
        after: true,
        start_line: 3,
        end_line: 5,
        reason: "Formatting only".into(),
    }];
    let request = user_message(
        "Fix it",
        "Because.",
        &[("src/a.ts".into(), 3, 1)],
        "@@ -1 +1 @@\n-a\n+b\n",
        &left_out,
    );
    assert!(request.contains("- src/a.ts (+3/-1)"));
    assert!(request.contains("- src/b.ts:3-5 (formatting only)"));
    assert!(request.contains("Because."));
    let p = prompt("Style: Concise.", "n1", &request, false);
    assert!(
        p.contains("Style: Concise.") && p.contains("<anvil-guide:n1>") && p.ends_with(&request)
    );
    // G8: with pictures on, the planner's directive and the brief's place in the JSON join the prompt.
    assert!(!p.contains("diagramBrief"));
    // Pictures off: a diagram may still come as a fence in the overview; with pictures on, the picture is the diagram.
    assert!(p.contains("```mermaid or ```d2 fence"));
    // The overview's 2-5 line cap on code blocks would cut a diagram down; the rule lifts it for the diagram.
    assert!(p.contains("2-5 line limit for code blocks does not apply to this diagram"));
    let drawn = prompt("Style: Concise.", "n1", &request, true);
    assert!(drawn.contains("DIAGRAM PLAN") && drawn.contains("\"diagramBrief\": null"));
    assert!(drawn.ends_with(&request) && !drawn.contains("```mermaid"));
    assert!(output_contract("n1").contains("</anvil-guide:n1>"));
}

#[test]
fn the_size_estimate_counts_four_characters_a_token_against_the_window_less_the_answer() {
    assert_eq!(prompt_tokens("abcdefghi"), 3);
    assert_eq!(prompt_limit(131_072, 32_768), Some(98_304));
    assert_eq!(prompt_limit(0, 100), None, "no stated window: no limit");
}

#[test]
fn an_opening_tag_missing_its_closing_bracket_still_marks_the_block() {
    // Seen from qwen3.8-flash: `<anvil-guide:id` then a line break, the `>` left out.
    let text = "<anvil-guide:abc123\n{\"title\": \"t\"}\n</anvil-guide:abc123>";
    assert_eq!(
        extract_marked(text, "abc123").as_deref(),
        Some("{\"title\": \"t\"}")
    );
    // The id must still match.
    assert_eq!(
        extract_marked("<anvil-guide:abc12\n{}\n</anvil-guide:abc123>", "abc123"),
        None
    );
}

#[test]
fn a_section_keeps_its_planned_picture_brief_and_a_malformed_brief_means_no_picture() {
    let raw = serde_json::json!({
        "title": "T",
        "intent": "I",
        "sections": [
            {"title": "A", "overview": "o", "diffs": [{"file": "a.ts"}],
             "diagramBrief": {"question": " Who owns it? ", "takeaway": "The cache.", "omit": ["logs"]}},
            {"title": "B", "overview": "o", "diffs": [{"file": "b.ts"}], "diagramBrief": {"question": "Why?"}},
            {"title": "C", "overview": "o", "diffs": [{"file": "c.ts"}]}
        ],
        "unplacedFiles": []
    });
    let changed = ["a.ts".to_string(), "b.ts".to_string(), "c.ts".to_string()];
    let guide = validate(&raw, &changed).unwrap();
    let brief = guide.sections[0].diagram_brief.as_ref().unwrap();
    assert_eq!(brief["question"], "Who owns it?");
    assert_eq!(brief["omit"], serde_json::json!(["logs"]));
    assert_eq!(guide.sections[1].diagram_brief, None);
    assert_eq!(guide.sections[2].diagram_brief, None);
}
