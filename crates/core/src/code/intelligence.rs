//! Ported from the donor's `lib/code-intelligence.ts`: Settings › Code intelligence. Whether diffs show code structure
//! (hunk breadcrumbs, "Show whole function"), whether a short definition around a change shows whole (show scope),
//! and for which languages. A language that is off is never read for its scopes, never parsed, and its diffs show as
//! they would without a grammar. Languages added later are on: the setting lists those turned off.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::code::syntax_scope::{SYNTAX_LANGUAGES, SyntaxLanguage, syntax_language};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeIntelligenceSettings {
    pub enabled: bool,
    pub show_scope: bool,
    /// Languages turned off, in Settings order.
    pub disabled: Vec<SyntaxLanguage>,
}

impl Default for CodeIntelligenceSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            show_scope: true,
            disabled: Vec::new(),
        }
    }
}

/// The setting as saved (`{"enabled", "showScope", "disabled"}`), with unknown languages and repeats dropped, in the
/// order Settings lists languages. Only `false` turns a switch off. The donor read it from its preferences file's
/// `codeIntelligence` key; Anvil stores the object alone.
pub fn code_intelligence_settings(saved: &Value) -> CodeIntelligenceSettings {
    let raw = saved.as_object();
    let field = |k: &str| raw.and_then(|r| r.get(k));
    let disabled: Vec<&str> = field("disabled")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    CodeIntelligenceSettings {
        enabled: field("enabled") != Some(&Value::Bool(false)),
        show_scope: field("showScope") != Some(&Value::Bool(false)),
        disabled: SYNTAX_LANGUAGES
            .into_iter()
            .filter(|l| disabled.contains(&l.as_str()))
            .collect(),
    }
}

/// Whether a language's code structure shows.
pub fn language_enabled(
    settings: &CodeIntelligenceSettings,
    language: Option<SyntaxLanguage>,
) -> bool {
    language.is_some_and(|l| settings.enabled && !settings.disabled.contains(&l))
}

/// Whether a file's code structure shows: it has a grammar, and its language is on.
pub fn path_enabled(settings: &CodeIntelligenceSettings, path: &str) -> bool {
    language_enabled(settings, syntax_language(path))
}

/// The setting with one language turned on or off.
pub fn with_language(
    settings: &CodeIntelligenceSettings,
    language: SyntaxLanguage,
    on: bool,
) -> CodeIntelligenceSettings {
    let off = |l: SyntaxLanguage| {
        if l == language {
            !on
        } else {
            settings.disabled.contains(&l)
        }
    };
    CodeIntelligenceSettings {
        disabled: SYNTAX_LANGUAGES.into_iter().filter(|l| off(*l)).collect(),
        ..settings.clone()
    }
}

/// Names as Settings lists them.
pub fn language_name(language: SyntaxLanguage) -> &'static str {
    use SyntaxLanguage::*;
    match language {
        Typescript => "TypeScript",
        Tsx => "TSX",
        Javascript => "JavaScript",
        Rust => "Rust",
        Go => "Go",
        Python => "Python",
        Java => "Java",
        Csharp => "C#",
        Json => "JSON",
        Yaml => "YAML",
    }
}
