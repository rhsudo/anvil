//! Ported from the donor's `tests/json-repair.test.ts` (8 tests). The two writer tests (repair without a second call,
//! retry with the parse error) move to the server's guide tests, where the model call lives. Added from plannotator's
//! guide repair cases: trailing commas outside strings only, and a reply cut off inside nested brackets.

use anvil_core::ai::json_repair::{
    extract_json_object, json_error_excerpt, parse_model_json, repair_json,
};
use serde_json::{Value, json};

// Shaped like a writer output that failed: a Dockerfile exec-form command where only the first quote was escaped.
const PARTLY_ESCAPED_CODE: &str = r#"{"title":"Boot checks for the published Rust and Node images","narrative":"The image runs a boot check.","inlineExplanations":[{"filePath":"images/node/Dockerfile","line":12,"side":"RIGHT","code":"CMD [\"node", "--version"]","text":"Fails the build when Node is missing."}],"reviewChecks":[]}"#;

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_real_failure_shape_is_rejected_by_the_strict_parser() {
    assert!(serde_json::from_str::<Value>(PARTLY_ESCAPED_CODE).is_err());
}

#[test]
fn unescaped_quotes_inside_strings_are_escaped_not_treated_as_structure() {
    let p = parse_model_json(PARTLY_ESCAPED_CODE).unwrap();
    assert_eq!(
        p["inlineExplanations"][0]["code"],
        r#"CMD ["node", "--version"]"#
    );
    assert_eq!(
        p["inlineExplanations"][0]["text"],
        "Fails the build when Node is missing."
    );
    assert_eq!(p["reviewChecks"], json!([]));
    let quoted =
        parse_model_json(r#"{"narrative": "It prints "ok" and exits", "reviewFocus": null}"#)
            .unwrap();
    assert_eq!(quoted["narrative"], r#"It prints "ok" and exits"#);
    let in_array =
        parse_model_json(r#"{"contextSnippets": ["run "cargo test" first", "then lint"]}"#)
            .unwrap();
    assert_eq!(
        in_array["contextSnippets"],
        json!([r#"run "cargo test" first"#, "then lint"])
    );
}

#[test]
fn fences_prose_raw_newlines_invalid_escapes_comments_and_trailing_commas_are_repaired() {
    assert_eq!(
        parse_model_json("Here is the slide:\n```json\n{\"a\": \"line 1\nline 2\tend\", \"b\": [1, 2,],}\n```\nDone.").unwrap(),
        json!({"a": "line 1\nline 2\tend", "b": [1, 2]})
    );
    assert_eq!(
        parse_model_json("{\"cmd\": \"echo \\$HOME\", // the shell\n \"n\": 2 /* two */}").unwrap(),
        json!({"cmd": "echo \\$HOME", "n": 2})
    );
}

#[test]
fn truncated_output_keeps_the_complete_fields() {
    let p = parse_model_json(r#"{"title":"t","narrative":"Complete.","inlineExplanations":[{"filePath":"a.ts","line":3,"te"#).unwrap();
    assert_eq!(p["narrative"], "Complete.");
    assert!(p["inlineExplanations"].is_array());
    assert_eq!(
        parsed(&repair_json(r#"{"a": "unfinished"#)),
        json!({"a": "unfinished"})
    );
    assert_eq!(parsed(&repair_json(r#"{"a": 1, "b""#)), json!({"a": 1}));
    assert_eq!(
        parsed(&repair_json(r#"{"a": 1, "b":"#)),
        json!({"a": 1, "b": null})
    );
}

#[test]
fn valid_json_is_unchanged_and_hopeless_text_keeps_the_strict_error() {
    let valid = r#"{"a":"x \"y\"","b":[{"c":null}]}"#;
    assert_eq!(
        parse_model_json(&format!("prefix {valid} suffix")).unwrap(),
        parsed(valid)
    );
    assert_eq!(
        extract_json_object(r#"noise {"a":{"b":"}"}} trailing }"#),
        r#"{"a":{"b":"}"}}"#
    );
    assert!(parse_model_json("no json here").is_err());
}

#[test]
fn log_excerpts_show_the_text_around_the_parse_error() {
    let error = serde_json::from_str::<Value>(PARTLY_ESCAPED_CODE).unwrap_err();
    let excerpt = json_error_excerpt(PARTLY_ESCAPED_CODE, &error, 20).unwrap();
    assert!(excerpt.contains("--version"), "{excerpt}");
}

// From plannotator's guide repair cases.

#[test]
fn trailing_commas_inside_strings_are_kept() {
    assert_eq!(
        parse_model_json(r#"{"a": "x, ]", "b": [1,],}"#).unwrap(),
        json!({"a": "x, ]", "b": [1]})
    );
}

#[test]
fn a_reply_cut_inside_nested_brackets_is_closed() {
    let p = parse_model_json(
        r#"{"sections": [{"title": "One", "diffs": [{"file": "a.rs"}, {"file": "b"#,
    )
    .unwrap();
    assert_eq!(p["sections"][0]["title"], "One");
    assert_eq!(p["sections"][0]["diffs"][0]["file"], "a.rs");
}
