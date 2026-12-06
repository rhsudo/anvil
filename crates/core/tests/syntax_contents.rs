//! Ported from the donor's `tests/syntax-contents.test.ts`: 4 of its 30 cases, the ones on what a file's scopes need
//! read and on the code intelligence settings (lines 271, 299, 578, 664).
//!
//! Dropped:
//! - The 26 cases on the browser's read scheduler (view and prefetch tiers, concurrency, per-PR cap, retries, rate
//!   limits, diagnostics, parse queue tiers, moved-symbol budgets): Anvil's server reads files itself, through
//!   `PrActor`'s per-commit cache.
//! - In "What a file's scopes need" (271): the "Classified as generated" assertion, which reads saved file
//!   classifications → with the file filters.

use anvil_core::code::intelligence::*;
use anvil_core::code::syntax_contents::*;
use anvil_core::code::syntax_scope::{SyntaxLanguage, syntax_language};
use anvil_core::diff::files::{ChangedFile, FileStatus};
use anvil_core::diff::gaps::Side;
use serde_json::json;

fn file(path: &str, patch: Option<&str>) -> ChangedFile {
    ChangedFile {
        filename: path.into(),
        status: FileStatus::Modified,
        additions: 1,
        deletions: 1,
        patch: patch.map(String::from),
        ..Default::default()
    }
}
fn with(status: FileStatus, f: ChangedFile) -> ChangedFile {
    ChangedFile { status, ..f }
}
fn any_grammar(path: &str) -> bool {
    syntax_language(path).is_some()
}
fn plan(f: &ChangedFile) -> Option<ContentsPlan> {
    syntax_contents_plan(f, any_grammar)
}

#[test]
fn what_a_files_scopes_need_the_after_side_both_sides_for_deletion_only_hunks_or_nothing() {
    let change = "@@ -1,3 +1,3 @@\n a\n-b\n+c\n d";
    assert_eq!(
        plan(&file("src/a.rs", Some(change))),
        Some(ContentsPlan {
            both: false,
            characters: 6
        })
    );
    assert_eq!(
        plan(&file("src/a.rs", Some("@@ -1,3 +1,2 @@\n a\n-b\n d"))).map(|p| p.both),
        Some(true)
    );
    let two = format!("{change}\n@@ -9,2 +9,1 @@\n x\n-y");
    assert_eq!(
        plan(&file("src/a.rs", Some(&two))).map(|p| p.both),
        Some(true)
    );
    assert_eq!(plan(&file("notes.rb", Some(change))), None, "No grammar");
    assert_eq!(plan(&file("logo.svg", Some(change))), None, "An image");
    assert_eq!(
        plan(&file("package-lock.json", Some(change))),
        None,
        "Generated"
    );
    // An added or deleted file needs nothing read when its patch is the whole side, and that side when it is not.
    let added = |p: &str| with(FileStatus::Added, file("src/a.rs", Some(p)));
    let deleted = |p: &str| with(FileStatus::Deleted, file("src/a.rs", Some(p)));
    assert_eq!(
        plan(&added("@@ -0,0 +1,2 @@\n+a\n+b")),
        None,
        "Added: the patch is the file"
    );
    assert_eq!(
        plan(&deleted("@@ -1,2 +0,0 @@\n-a\n-b")),
        None,
        "Deleted: the patch is the old file"
    );
    assert_eq!(
        plan(&added("@@ -0,0 +4,2 @@\n+a\n+b")),
        Some(ContentsPlan {
            both: false,
            characters: 4
        }),
        "Some lines of an added file: its new side is read"
    );
    assert_eq!(
        plan(&deleted("@@ -1,3 +0,0 @@\n-a\n-b")).map(|p| p.both),
        Some(true),
        "A cut patch of a deleted file: its old side is read"
    );
    assert_eq!(
        plan(&with(
            FileStatus::Added,
            file("notes.rb", Some("@@ -0,0 +1,1 @@\n+a"))
        )),
        None,
        "No grammar"
    );
    assert_eq!(
        plan(&file("src/a.rs", None)),
        None,
        "No patch: the view reads it whole"
    );
    let huge = format!(
        "@@ -1,1 +1,1 @@\n-a\n+{}",
        "x".repeat(SYNTAX_CONTENTS_MAX_CHARACTERS)
    );
    assert_eq!(
        plan(&file("src/a.rs", Some(&huge))),
        None,
        "The patch alone is too large"
    );
}

#[test]
fn code_intelligence_settings_saved_values_are_normalized_and_a_language_that_is_off_is_never_read()
{
    let all_on = CodeIntelligenceSettings {
        enabled: true,
        show_scope: true,
        disabled: vec![],
    };
    assert_eq!(code_intelligence_settings(&json!(null)), all_on);
    assert_eq!(code_intelligence_settings(&json!("yes")), all_on);
    assert_eq!(
        code_intelligence_settings(
            &json!({ "enabled": 0, "disabled": ["yaml", "cobol", "rust", "rust", 7] })
        ),
        CodeIntelligenceSettings {
            disabled: vec![SyntaxLanguage::Rust, SyntaxLanguage::Yaml],
            ..all_on.clone()
        },
        "Unknown languages and repeats are dropped, in Settings order; only false turns the switch off"
    );
    assert!(!code_intelligence_settings(&json!({ "enabled": false })).enabled);
    // Show scope is on unless turned off.
    assert!(!code_intelligence_settings(&json!({ "showScope": false })).show_scope);
    assert!(code_intelligence_settings(&json!({ "showScope": 0 })).show_scope);
    let rust_off = with_language(
        &CodeIntelligenceSettings::default(),
        SyntaxLanguage::Rust,
        false,
    );
    assert_eq!(rust_off.disabled, [SyntaxLanguage::Rust]);
    assert_eq!(
        with_language(&rust_off, SyntaxLanguage::Rust, true).disabled,
        []
    );
    assert!(!language_enabled(&rust_off, Some(SyntaxLanguage::Rust)));
    assert!(language_enabled(
        &rust_off,
        Some(SyntaxLanguage::Typescript)
    ));
    let master_off = CodeIntelligenceSettings {
        enabled: false,
        ..all_on
    };
    assert!(
        !language_enabled(&master_off, Some(SyntaxLanguage::Typescript)),
        "The master switch"
    );
    assert!(!path_enabled(&rust_off, "notes.rb"), "No grammar");
    // The effect: no plan, so nothing is read and nothing parsed.
    let change = "@@ -1,3 +1,3 @@\n a\n-b\n+c\n d";
    let allowed = |s: &CodeIntelligenceSettings| {
        let s = s.clone();
        move |p: &str| path_enabled(&s, p)
    };
    assert_eq!(
        syntax_contents_plan(&file("src/a.rs", Some(change)), allowed(&rust_off)),
        None
    );
    assert!(syntax_contents_plan(&file("src/a.ts", Some(change)), allowed(&rust_off)).is_some());
    assert_eq!(
        syntax_contents_plan(&file("src/a.ts", Some(change)), allowed(&master_off)),
        None
    );
    // A rename from a language that is off reads only the new side.
    let deletion = "@@ -1,3 +1,2 @@\n a\n-b\n d";
    let renamed = ChangedFile {
        previous_filename: Some("src/a.rs".into()),
        ..file("src/a.ts", Some(deletion))
    };
    assert_eq!(
        syntax_contents_plan(&renamed, allowed(&rust_off)).map(|p| p.both),
        Some(false)
    );
}

#[test]
fn an_added_files_new_side_and_a_deleted_files_old_side_come_whole_from_the_patch_when_it_holds_them_whole()
 {
    let w = whole_file_text;
    assert_eq!(
        w(
            "@@ -0,0 +1,3 @@\n+pub struct A {\n+    x: u32,\n+}\n",
            Side::After
        )
        .as_deref(),
        Some("pub struct A {\n    x: u32,\n}\n")
    );
    assert_eq!(
        w(
            "@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file",
            Side::After
        )
        .as_deref(),
        Some("a\nb"),
        "No line break at the end"
    );
    assert_eq!(
        w("@@ -0,0 +1 @@\n+only", Side::After).as_deref(),
        Some("only\n"),
        "One line"
    );
    assert_eq!(
        w("@@ -1,2 +0,0 @@\n-a\n-b", Side::Before).as_deref(),
        Some("a\nb\n")
    );
    assert_eq!(
        w("@@ -0,0 +1,3 @@\n+a\n+b", Side::After),
        None,
        "Lines missing: the patch was cut"
    );
    assert_eq!(
        w("@@ -0,0 +5,2 @@\n+a\n+b", Side::After),
        None,
        "Not from the first line"
    );
    assert_eq!(
        w("@@ -1,2 +1,2 @@\n-a\n+b\n c", Side::After),
        None,
        "A modified file"
    );
    assert_eq!(
        w("@@ -0,0 +1,1 @@\n+a\n@@ -0,0 +3,1 @@\n+c", Side::After),
        None,
        "Two hunks"
    );
    assert_eq!(
        w("@@ -0,0 +1,2 @@\n+a\n+b", Side::Before),
        None,
        "The other side"
    );
}

#[test]
fn which_files_hold_a_whole_side_in_their_patch_so_nothing_reads_them() {
    let f = |path: &str, patch: Option<&str>, status: FileStatus| with(status, file(path, patch));
    assert_eq!(
        patch_whole_side(&f(
            "src/a.ts",
            Some("@@ -0,0 +1,2 @@\n+a\n+b"),
            FileStatus::Added
        )),
        Some(Side::After)
    );
    assert_eq!(
        patch_whole_side(&f(
            "src/a.ts",
            Some("@@ -1,2 +0,0 @@\n-a\n-b"),
            FileStatus::Deleted
        )),
        Some(Side::Before)
    );
    // Other languages alike: the rule is about the patch, not the grammar.
    assert_eq!(
        patch_whole_side(&f("notes.rb", Some("@@ -0,0 +1 @@\n+x"), FileStatus::Added)),
        Some(Side::After)
    );
    assert_eq!(
        patch_whole_side(&f(
            "src/a.ts",
            Some("@@ -0,0 +4,2 @@\n+a\n+b"),
            FileStatus::Added
        )),
        None,
        "Some lines of the file"
    );
    assert_eq!(
        patch_whole_side(&f("src/a.ts", None, FileStatus::Added)),
        None,
        "The host left the patch out"
    );
    assert_eq!(
        patch_whole_side(&f(
            "src/a.ts",
            Some("@@ -1,3 +1,3 @@\n a\n-b\n+c\n d"),
            FileStatus::Modified
        )),
        None,
        "A modified file"
    );
    assert_eq!(
        patch_whole_side(&f(
            "src/a.ts",
            Some("@@ -0,0 +1,2 @@\n+a\n+b"),
            FileStatus::Renamed
        )),
        None,
        "A renamed file"
    );
}
