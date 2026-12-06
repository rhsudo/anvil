//! G8: the illustration render check (the donor's browser validation, in Rust) on the frozen fixtures and on frames
//! broken one way each.

use anvil_core::ai::illustration::normalize;
use anvil_server::ai::illustration_check::check;
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let path = format!("{}/../../tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn generated(id: &str) -> Value {
    let all = fixture("illustration-generated.json");
    let e = all
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == id)
        .unwrap();
    normalize(&e["slide"]["svgIllustration"]).unwrap()
}

/// A one-frame picture of `body` on a 560×300 canvas, with `exploration` when given.
fn picture(body: &str, exploration: Option<Value>) -> Value {
    let mut v = json!({
        "version": 1, "title": "T", "takeaway": "T", "assumptions": "A",
        "plan": {"question": "Q", "visualApproach": "V", "whyThisForm": "W", "encodings": "E", "motion": ""},
        "scenarios": [{"id": "s", "title": "S", "input": "I", "frames": [
            {"title": "F", "caption": "C", "svg": format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 560 300">{body}</svg>"#)}
        ]}]
    });
    if let Some(e) = exploration {
        v["exploration"] = e;
    }
    v
}

const CLEAN: &str = r##"<rect x="20" y="20" width="200" height="80" fill="var(--paper)" stroke="var(--line)"/><text x="40" y="70" font-size="18">Cache</text>"##;

fn fails(v: &Value, wanted: &str) {
    let e = check(v).expect_err(wanted);
    assert!(e.starts_with("SVG illustration validation: "), "{e}");
    assert!(e.contains(wanted), "wanted {wanted:?} in {e}");
}

#[test]
fn a_clean_frame_passes_and_comes_back_as_a_labelled_contact_sheet() {
    let sheets = check(&picture(CLEAN, None)).unwrap();
    assert_eq!(sheets.len(), 1);
    assert!(sheets[0].starts_with(b"\x89PNG"));
}

#[test]
fn the_generated_fixture_passes_and_its_frames_tile_six_to_a_sheet() {
    // "rotation" has one scenario of 10 frames: two sheets.
    let sheets = check(&generated("rotation")).unwrap();
    assert_eq!(sheets.len(), 2);
    assert!(check(&generated("queue")).is_ok());
}

#[test]
fn labels_that_overlap_overflow_or_shrink_below_the_pane_minimum_are_caught() {
    fails(
        &picture(
            r#"<text x="40" y="70" font-size="18">Cache</text><text x="44" y="72" font-size="18">Store</text>"#,
            None,
        ),
        "Overlapping labels: Cache / Store",
    );
    fails(
        &picture(
            r#"<text x="520" y="70" font-size="18">Far to the right</text>"#,
            None,
        ),
        "Text outside canvas: Far to the right",
    );
    // 560 wide in a 440 pane: 12 user units are 9.4 px.
    fails(
        &picture(r#"<text x="40" y="70" font-size="12">Tiny</text>"#, None),
        "Text too small at pane size",
    );
}

#[test]
fn markup_outside_the_player_s_allowlist_is_refused() {
    fails(
        &picture(r#"<image href="x.png"/>"#, None),
        "Unsupported SVG element: image",
    );
    fails(
        &picture(r#"<rect onclick="x()" width="1" height="1"/>"#, None),
        "Unsupported SVG attribute: onclick",
    );
    fails(
        &picture(
            r#"<rect fill="url(https://x.test/a)" width="1" height="1"/>"#,
            None,
        ),
        "Only local SVG references are supported",
    );
    fails(
        &picture(r#"<rect id="a"/><rect id="a"/>"#, None),
        "Duplicate SVG id: a",
    );
    fails(
        &picture(r#"<g data-motion-id="a"><g data-motion-id="b"/></g>"#, None),
        "Motion IDs must be unique and not nested",
    );
    let mut wide = picture(CLEAN, None);
    wide["scenarios"][0]["frames"][0]["svg"] =
        json!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 300"/>"#);
    fails(&wide, "width 300–900");
}

#[test]
fn every_frame_draws_each_declared_entity_once_and_keeps_it_in_place() {
    let exploration = json!({"kind": "component", "entities": [
        {"id": "cache", "label": "Cache", "summary": "Owns it.", "change": "changed"}
    ], "relationships": []});
    let entity = |x: u32| {
        format!(
            r#"<g data-entity-id="cache"><rect x="{x}" y="20" width="200" height="80" fill="var(--paper)"/><text x="{}" y="70" font-size="18">Cache</text></g>"#,
            x + 20
        )
    };
    assert!(check(&picture(&entity(20), Some(exploration.clone()))).is_ok());
    fails(
        &picture(CLEAN, Some(exploration.clone())),
        r#"exactly one data-entity-id="cache" group"#,
    );
    fails(
        &picture(
            &format!("{}<g data-entity-id=\"other\"/>", entity(20)),
            Some(exploration.clone()),
        ),
        "Undeclared diagram identity",
    );
    let mut moving = picture(&entity(20), Some(exploration));
    let second = moving["scenarios"][0]["frames"][0].clone();
    moving["scenarios"][0]["frames"]
        .as_array_mut()
        .unwrap()
        .push(json!({"title": "G", "caption": "C", "svg": second["svg"].as_str().unwrap().replace(&entity(20), &entity(120))}));
    fails(
        &moving,
        "Keep participant geometry stable across frames: cache",
    );
}
