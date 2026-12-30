//! Quiet changes' settings and words: the Diff appearance toggles as a noise filter, the `w` toggle, and a file
//! header's words. Ported from the donor's `lib/review-diff.ts` (`noiseFilterOf`, `toggledQuietChanges` and the four
//! `hide*` defaults of `DEFAULT_DIFF_APPEARANCE`) and `lib/quiet-changes-header.ts` (`QUIET_KINDS`, `quietKindInfo`,
//! `quietHeader`), as pure functions.
//!
//! Dropped: the rest of `DiffAppearance` and `review-diff.ts` (the diff view's other settings; `HUNK_SLICE_*` are in
//! `diff_gaps.rs`), and `QUIET_KINDS`' icons (the UI draws them).

use serde::{Deserialize, Serialize};

use crate::code::semantic_noise::{
    FileNoise, NoiseFilter, QuietPart, grouped, noise_filter_on, noise_label, noise_stat,
    quiet_kind, quiet_parts,
};

/// The Quiet changes toggles of the Diff appearance. Unset is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuietToggles {
    /// Collapse changes that only reformat code (#396). Unset is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_whitespace: Option<bool>,
    /// Hides formatting too: equivalent tokens a formatter writes (quotes, trailing commas, optional parentheses…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_formatting: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_comments: Option<bool>,
    /// Hides hunks that only add names from modules the file already imports, by Reduce noise's rule. Off by default:
    /// it is the one kind that is not about layout or prose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_imports: Option<bool>,
    /// Hides imports that only changed order, in Rust, Java, C# and Go. Off by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_sorted_imports: Option<bool>,
}

/// The donor's `DEFAULT_DIFF_APPEARANCE`, for its four Quiet changes toggles.
pub const DEFAULT_QUIET_TOGGLES: QuietToggles = QuietToggles {
    hide_whitespace: Some(true),
    hide_formatting: Some(true),
    hide_comments: Some(false),
    hide_imports: Some(false),
    hide_sorted_imports: Some(false),
};

/// What a diff hides as noise (`semantic_noise.rs`). Whitespace is hidden by default: the tokens and tree are the same.
/// Formatting is hidden by default too: its equivalences are exact per grammar. Comments are shown by default: they are
/// prose a reviewer may need to check. Saved preferences from before formatting had its own toggle meant formatting by
/// "whitespace", so formatting follows that toggle until it is set.
pub fn noise_filter_of(appearance: Option<&QuietToggles>) -> NoiseFilter {
    let whitespace = appearance.and_then(|a| a.hide_whitespace).unwrap_or(true);
    NoiseFilter {
        whitespace,
        formatting: appearance
            .and_then(|a| a.hide_formatting)
            .unwrap_or(whitespace),
        comments: appearance.and_then(|a| a.hide_comments).unwrap_or(false),
        imports: appearance.and_then(|a| a.hide_imports).unwrap_or(false),
        sorted_imports: appearance
            .and_then(|a| a.hide_sorted_imports)
            .unwrap_or(false),
    }
}

/// The quiet changes toggles after `w`: all off when any is on; else the reader's last choice, or the defaults.
pub fn toggled_quiet_changes(
    appearance: &QuietToggles,
    last: Option<QuietToggles>,
) -> QuietToggles {
    if noise_filter_on(&noise_filter_of(Some(appearance))) {
        return QuietToggles {
            hide_whitespace: Some(false),
            hide_formatting: Some(false),
            hide_comments: Some(false),
            hide_imports: Some(false),
            hide_sorted_imports: Some(false),
        };
    }
    last.unwrap_or(DEFAULT_QUIET_TOGGLES)
}

/// Each kind of quiet change: its words, the same in bars, labels, headers, the tree and the summary. `detail` says why
/// it is quiet; it is the one place that does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuietKindInfo {
    pub key: QuietPart,
    pub label: &'static str,
    pub detail: &'static str,
}
pub const QUIET_KINDS: [QuietKindInfo; 5] = [
    QuietKindInfo {
        key: QuietPart::Whitespace,
        label: "Whitespace",
        detail: "Indentation, line breaks, spaces and blank lines: the code’s syntax is the same.",
    },
    QuietKindInfo {
        key: QuietPart::Formatting,
        label: "Formatting",
        detail: "What a formatter writes (quote style, trailing commas, optional semicolons, parentheses and braces, number spelling): the code’s syntax is the same.",
    },
    QuietKindInfo {
        key: QuietPart::Comments,
        label: "Comments",
        detail: "Comments and doc comments added, removed or edited: the code is the same.",
    },
    QuietKindInfo {
        key: QuietPart::Imports,
        label: "Imports",
        detail: "Names added from modules the file already imports. A new module or package always shows.",
    },
    QuietKindInfo {
        key: QuietPart::SortedImports,
        label: "Sorted imports",
        detail: "The same imports in another order, in Rust, Java, C# and Go, where order never matters.",
    },
];
pub fn quiet_kind_info(key: QuietPart) -> QuietKindInfo {
    QUIET_KINDS
        .into_iter()
        .find(|kind| kind.key == key)
        .unwrap_or(QUIET_KINDS[0])
}

/// What a file header says about its quiet changes (#396), after its `+N −M`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuietHeader {
    /// "Reformatted", "Formatting only", or the hidden lines: "90 formatting · 12 comments".
    pub text: String,
    pub title: String,
    /// The kind that leads, for the icon.
    pub kind: QuietPart,
    /// When some changes show: the code's own `+N −M`, the file's less the hidden lines.
    pub code: Option<(i64, i64)>,
}

/// The file header's words for a file's quiet changes: a whole quiet file names its kind, or "Reformatted" when it
/// reads as a formatter run; a file with code too says how much of each, with the code's own counts first, so the
/// header's `+N −M` is not mistaken for code.
pub fn quiet_header(noise: &FileNoise, additions: i64, deletions: i64) -> QuietHeader {
    let label = noise_label(noise.kinds.iter().copied());
    let kind = quiet_kind(noise.kinds.iter().copied());
    if noise.all {
        let title = if noise.reformatted {
            "Every change keeps the code’s tokens and syntax tree, across the file: it reads as a formatter run.".to_string()
        } else {
            let parts: Vec<String> = quiet_parts(noise.kinds.iter().copied())
                .into_iter()
                .map(|part| {
                    format!(
                        "{}: {}",
                        quiet_kind_info(part).label,
                        quiet_kind_info(part).detail
                    )
                })
                .collect();
            format!("Every change in this file is quiet. {}", parts.join(" "))
        };
        return QuietHeader {
            text: if noise.reformatted {
                "Reformatted".into()
            } else {
                label
            },
            kind,
            title,
            code: None,
        };
    }
    let added = (additions - noise.added).max(0);
    let deleted = (deletions - noise.deleted).max(0);
    let words = noise_stat(&noise.lines).unwrap_or_default();
    QuietHeader {
        title: format!(
            "{} changed lines are quiet ({words}); the code changes are +{added} −{deleted}.",
            grouped(noise.added + noise.deleted)
        ),
        text: words,
        kind,
        code: Some((added, deleted)),
    }
}
