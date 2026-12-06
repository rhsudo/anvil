//! Ported from the donor's `tests/explanation-options.test.ts`: "default scope excludes generated files but includes
//! tests", "extensions are normalized and apply to source paths, including extensionless files", the normalization
//! half of "remembered defaults discard file choices; malformed preferences are normalized", and "each style guides
//! depth while retaining clear prose and global instructions".
//!
//! Not ported: per-file choices (`fileOverrides`, no Choose files list in G7), stack and local-repository scoping,
//! the model tests (pi's models replace the donor's provider tables; the server checks the chosen model), and
//! `filterDiff` (the server drops excluded files before building the prompt).

use anvil_core::ai::guide_options::{GuideOptions, STYLES, exclusion, instructions};
use serde_json::json;

#[test]
fn default_scope_excludes_generated_files_but_includes_tests() {
    let options = GuideOptions::normalize(&json!(null));
    assert_eq!(options.style, "concise");
    assert!(exclusion("generated/schema.ts", &options).is_some());
    assert_eq!(exclusion("src/code.test.ts", &options), None);
    let tests_off = GuideOptions {
        exclude_tests: true,
        ..options.clone()
    };
    assert!(exclusion("src/code.test.ts", &tests_off).is_some());
    let rules_swapped = GuideOptions {
        exclude_generated: false,
        exclude_tests: true,
        ..options
    };
    assert_eq!(exclusion("generated/schema.ts", &rules_swapped), None);
}

#[test]
fn extensions_are_normalized_and_apply_including_extensionless_files() {
    let options =
        GuideOptions::normalize(&json!({"hiddenExtensions": [".TS", ".ts", "", "ts", "../x", 1]}));
    assert_eq!(options.hidden_extensions, vec![".ts", ""]);
    assert!(exclusion("src/file.TS", &options).is_some());
    assert_eq!(
        exclusion("Makefile", &options).as_deref(),
        Some("Hidden extension: no extension")
    );
    assert_eq!(exclusion("README.md", &options), None);
}

#[test]
fn malformed_options_are_normalized() {
    let options = GuideOptions::normalize(&json!({
        "style": "educational", "hiddenExtensions": [".md"], "customInstructions": "Focus", "reduceNoise": false,
        "model": "local/fast", "thinking": "high"
    }));
    assert_eq!(options.style, "educational");
    assert_eq!(options.custom_instructions, "Focus");
    assert!(!options.reduce_noise);
    assert_eq!(
        (options.model.as_str(), options.thinking.as_str()),
        ("local/fast", "high")
    );
    assert_eq!(
        GuideOptions::normalize(
            &json!({"style": "bad", "excludeGenerated": 0, "excludeTests": "true"})
        ),
        GuideOptions::normalize(&json!(null))
    );
    assert!(
        GuideOptions::normalize(&json!(null)).reduce_noise,
        "noise reduction is on by default"
    );
    // G8: pictures cost several long model calls each, so they are off until the reader turns them on.
    assert!(!GuideOptions::normalize(&json!(null)).draw_pictures);
    let mut before = serde_json::to_value(GuideOptions::normalize(&json!(null))).unwrap();
    before.as_object_mut().unwrap().remove("drawPictures");
    let saved: GuideOptions = serde_json::from_value(before).unwrap();
    assert!(!saved.draw_pictures, "options saved before G8 read as off");
}

#[test]
fn each_style_guides_depth_while_keeping_clear_prose() {
    let prompts: Vec<String> = STYLES
        .iter()
        .map(|(value, _)| {
            instructions(&GuideOptions::normalize(
                &json!({"style": value, "customInstructions": "Use domain examples"}),
            ))
        })
        .collect();
    assert_eq!(
        prompts
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
    for prompt in &prompts {
        assert!(prompt.contains("clear, concise prose"), "{prompt}");
    }
    assert!(prompts[3].contains("Use domain examples"));
    assert!(!prompts[0].contains("Use domain examples"));
}
