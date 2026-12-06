//! A guide's options, from the donor's `lib/explanation-options.ts`: the writing style and its instructions, the
//! file filters (hidden extensions, generated, tests) and noise reduction, plus pi's model and thinking level.
//!
//! Changed: noise reduction is on or off (the donor's "aggressive" level, a model-chosen noise list, is in
//! `ideas.md`); the model is a pi model id, checked by the server. Not ported: per-file choices, privacy and
//! unreadable files (local work), focused sections, repository defaults (one saved default in Settings).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diff::file_kinds::path_file_kinds;

/// The styles, value and label, in the order the setup shows them.
pub const STYLES: [(&str, &str); 4] = [
    ("concise", "Concise"),
    ("in-depth", "In depth"),
    ("educational", "Educational"),
    ("custom", "Custom"),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideOptions {
    pub style: String,
    pub custom_instructions: String,
    pub reduce_noise: bool,
    pub exclude_generated: bool,
    pub exclude_tests: bool,
    pub hidden_extensions: Vec<String>,
    pub model: String,
    pub thinking: String,
    /// Draw a picture for each section the guide plans one for (G8). Off unless turned on: pictures take several long
    /// model calls each, in the background (user, 2026-12-03).
    #[serde(default)]
    pub draw_pictures: bool,
}

impl GuideOptions {
    /// Any stored or sent value as valid options; whatever is malformed takes its default.
    pub fn normalize(value: &Value) -> Self {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
        let style = value["style"]
            .as_str()
            .filter(|s| STYLES.iter().any(|(v, _)| v == s))
            .unwrap_or("concise");
        let mut hidden_extensions: Vec<String> = vec![];
        for e in value["hiddenExtensions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let ok = e.len() <= 256
                && (e.is_empty()
                    || (e.starts_with('.') && e.len() > 1 && !e[1..].contains(['/', '\\', '.'])));
            let e = e.to_lowercase();
            if ok && !hidden_extensions.contains(&e) && hidden_extensions.len() < 1000 {
                hidden_extensions.push(e);
            }
        }
        Self {
            style: style.into(),
            custom_instructions: text("customInstructions").chars().take(20_000).collect(),
            reduce_noise: value["reduceNoise"].as_bool().unwrap_or(true),
            exclude_generated: value["excludeGenerated"].as_bool().unwrap_or(true),
            exclude_tests: value["excludeTests"] == true,
            hidden_extensions,
            model: text("model"),
            thinking: text("thinking"),
            draw_pictures: value["drawPictures"].as_bool().unwrap_or(false),
        }
    }
}

/// A file's extension, lower-cased, with its dot; empty for none (`Makefile`, `.env`).
pub fn file_extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot < name.len() - 1 => name[dot..].to_lowercase(),
        _ => String::new(),
    }
}

/// Why a file is left out of the guide's prompt, or `None` when it is included.
pub fn exclusion(path: &str, options: &GuideOptions) -> Option<String> {
    let extension = file_extension(path);
    if options.hidden_extensions.contains(&extension) {
        return Some(format!(
            "Hidden extension: {}",
            if extension.is_empty() {
                "no extension"
            } else {
                &extension
            }
        ));
    }
    let kinds = path_file_kinds(path);
    if options.exclude_generated && kinds.generated.value {
        return Some(kinds.generated.reason);
    }
    if options.exclude_tests && kinds.test.value {
        return Some(kinds.test.reason);
    }
    None
}

fn style_instruction(style: &str) -> &'static str {
    match style {
        "in-depth" => {
            "Explain the change thoroughly, including meaningful interactions, boundary conditions, failure paths, and tradeoffs. Use distinct sections for distinct mechanisms. Add detail only where it improves understanding; do not repeat the same facts across sections."
        }
        "educational" => {
            "Help an engineer who is unfamiliar with this area understand how the change works. Explain necessary concepts and the reasoning behind the implementation, using relevant examples when useful. Keep background material tied to the actual code; avoid a generic tutorial."
        }
        "custom" => "Adapt section selection and depth to the custom instructions below.",
        _ => {
            "Focus on the main behavioral changes, why they matter, and the essential code. Keep only the sections needed to understand this change. Omit background lessons and incidental implementation detail."
        }
    }
}

/// The style part of the prompt (the donor's `explanationInstructions`, "topics" read "sections").
pub fn instructions(options: &GuideOptions) -> String {
    let label = STYLES
        .iter()
        .find(|(v, _)| *v == options.style)
        .map_or("Concise", |(_, l)| l);
    let mut parts = vec![
        format!("Style: {label}. {}", style_instruction(&options.style)),
        "For every style: use clear, concise prose and structured Markdown. Prefer useful bullets over long paragraphs. Explain the change at the right level; avoid filler.".to_string(),
    ];
    if options.style == "custom" {
        parts.push(format!(
            "Custom instructions:\n{}",
            options.custom_instructions.trim()
        ));
    }
    parts.join("\n\n")
}
