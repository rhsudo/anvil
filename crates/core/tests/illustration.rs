//! Illustrations (G8), ported from the donor's `tests/svg-illustration.test.ts` (normalization and the inert
//! document; the critique loop's cases are in `crates/server/tests/illustrations.rs`, beside the loop),
//! `tests/diagram-exploration.test.ts` (normalization; `diagramFocus` is tested in the UI, where it lives), and the
//! brief cases of `tests/d2.test.ts` ("optional diagram teaching goals…"). Left out: the writer-prompt cases, which
//! test the donor's whole-slide writer; Anvil's writer call is tested in the server.

#[path = "support/diagram_exploration_fixture.rs"]
mod exploration_fixture;

use anvil_core::ai::illustration::{
    Verdict, normalize, normalize_brief, normalize_exploration, parse_critique,
};
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let path = format!("{}/../../tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn sample() -> Value {
    let generated = fixture("illustration-generated.json");
    let queue = generated
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "queue")
        .unwrap();
    normalize(&queue["slide"]["svgIllustration"]).expect("the generated picture is valid")
}

fn exploration() -> Value {
    serde_json::from_str(exploration_fixture::EXPLORATION_FIXTURE).unwrap()
}

#[test]
fn authored_compositions_survive_normalization_without_conversion_into_nodes() {
    let sample = sample();
    assert_eq!(normalize(&sample), Some(sample.clone()));
    assert!(sample["plan"]["visualApproach"].as_str().is_some());
    assert!(
        sample["scenarios"][0]["frames"][0]["svg"]
            .as_str()
            .unwrap()
            .contains("<svg")
    );
    let with = |f: &dyn Fn(&mut Value)| {
        let mut v = sample.clone();
        f(&mut v);
        normalize(&v)
    };
    assert_eq!(with(&|v| v["plan"] = Value::Null), None);
    assert_eq!(with(&|v| v["scenarios"] = json!([])), None);
    assert_eq!(
        with(&|v| v["scenarios"][0]["frames"][0]["svg"] = json!("x")),
        None
    );
    // A frame that starts with a multi-byte character is refused, not a panic.
    for odd in ["日本語です", "<sv日本", "🙂<svg></svg>"] {
        assert_eq!(
            with(&|v| v["scenarios"][0]["frames"][0]["svg"] = json!(odd)),
            None
        );
    }
    let overflow = format!("<svg>{}</svg>", "x".repeat(35000));
    assert_eq!(
        with(&|v| v["scenarios"][0]["frames"][0]["svg"] = json!(overflow)),
        None
    );
}

#[test]
fn every_generated_example_normalizes() {
    for e in fixture("illustration-generated.json").as_array().unwrap() {
        assert!(
            normalize(&e["slide"]["svgIllustration"]).is_some(),
            "{}",
            e["id"]
        );
    }
}

#[test]
fn exploration_preserves_identities_and_evidence_without_prescribing_geometry() {
    let fixture = exploration();
    assert_eq!(normalize(&fixture), Some(fixture.clone()));
    assert!(fixture["exploration"].is_object());
}

#[test]
fn untrusted_exploration_rejects_broken_endpoints_duplicate_ids_invalid_evidence_and_oversized_metadata()
 {
    let fixture = exploration();
    let mutations: [&dyn Fn(&mut Value); 5] = [
        &|d| d["relationships"][0]["to"] = json!("missing"),
        &|d| d["relationships"][0]["id"] = d["entities"][0]["id"].clone(),
        &|d| d["entities"][0]["id"] = json!("<script>"),
        &|d| d["entities"][0]["evidence"] = json!({"filePath": "fixture.ts", "startLine": -1}),
        &|d| d["entities"][0]["summary"] = json!("x".repeat(501)),
    ];
    for mutate in mutations {
        let mut copy = fixture["exploration"].clone();
        mutate(&mut copy);
        assert_eq!(normalize_exploration(&copy), None);
        let mut whole = fixture.clone();
        whole["exploration"] = copy;
        assert_eq!(normalize(&whole), None);
    }
}

// From d2.test.ts, verbatim.
#[test]
fn optional_diagram_teaching_goals_reject_malformed_fields_and_retain_legacy_plans() {
    assert_eq!(
        normalize_brief(&json!(" Explain capacity. ")),
        Some(json!("Explain capacity."))
    );
    for value in [
        json!(null),
        json!([]),
        json!(false),
        json!({"question": "Why?"}),
        json!({"question": {}, "takeaway": "A"}),
    ] {
        assert_eq!(normalize_brief(&value), None);
    }
    assert_eq!(
        normalize_brief(&json!({
            "question": " Why? ",
            "takeaway": " Because. ",
            "assumedKnowledge": [null, "queues", "queues"],
            "essentialConcepts": {},
            "omit": ["logs", 1],
            "visualApproach": false,
        })),
        Some(json!({
            "question": "Why?",
            "takeaway": "Because.",
            "assumedKnowledge": ["queues"],
            "essentialConcepts": [],
            "omit": ["logs"],
            "visualApproach": "",
        }))
    );
}

#[test]
fn a_critique_is_accept_with_no_findings_or_repair_and_omit_with_one_to_five() {
    let ok = parse_critique(r#"{"verdict":"accept","findings":[]}"#).unwrap();
    assert_eq!(ok.verdict, Verdict::Accept);
    let fenced =
        "```json\n{\"verdict\":\"repair\",\"findings\":[\"Frame 2 hides the condition.\"]}\n```";
    assert_eq!(parse_critique(fenced).unwrap().findings.len(), 1);
    for bad in [
        r#"{"verdict":"accept","findings":["x"]}"#,
        r#"{"verdict":"repair","findings":[]}"#,
        r#"{"verdict":"maybe","findings":[]}"#,
        r#"{"verdict":"omit","findings":["a","b","c","d","e","f"]}"#,
        r#"{"verdict":"omit","findings":[" "]}"#,
        "{}",
        "[]",
        "not json",
    ] {
        assert!(parse_critique(bad).is_err(), "{bad}");
    }
}
