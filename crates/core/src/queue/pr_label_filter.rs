//! Ported from the donor's `lib/pr-label-filter.ts`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::collate::natural_cmp;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabelMatch {
    #[default]
    Any,
    All,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrLabelFilter {
    pub names: Vec<String>,
    #[serde(rename = "match")]
    pub match_: LabelMatch,
    pub unlabelled: bool,
}

/// Accept the old single-label setting, but keep special choices separate from real names.
pub fn normalize_label_filter(value: &Value) -> PrLabelFilter {
    if let Value::String(s) = value {
        let names = if !s.is_empty() && s != "all" {
            vec![s.clone()]
        } else {
            vec![]
        };
        return PrLabelFilter {
            names,
            ..Default::default()
        };
    }
    let empty = serde_json::Map::new();
    let raw = value.as_object().unwrap_or(&empty);
    let mut seen = HashSet::new();
    let mut names: Vec<String> = raw
        .get("names")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|name| {
            let name = name.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            // shortcut: counts chars, not UTF-16 units like JS `slice`; only differs past 300 for astral characters.
            let trimmed: String = name.chars().take(300).collect();
            seen.insert(trimmed.to_lowercase()).then_some(trimmed)
        })
        .take(100)
        .collect();
    names.sort_by(|a, b| natural_cmp(a, b));
    let unlabelled = raw.get("unlabelled") == Some(&Value::Bool(true));
    PrLabelFilter {
        names: if unlabelled { vec![] } else { names },
        match_: if raw.get("match").and_then(Value::as_str) == Some("all") {
            LabelMatch::All
        } else {
            LabelMatch::Any
        },
        unlabelled,
    }
}

pub fn label_filter_active(filter: &PrLabelFilter) -> bool {
    filter.unlabelled || !filter.names.is_empty()
}

pub fn matches_label_filter(names: &[String], filter: &PrLabelFilter) -> bool {
    if filter.unlabelled {
        return names.is_empty();
    }
    if filter.names.is_empty() {
        return true;
    }
    let available: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let has = |name: &String| available.contains(&name.to_lowercase());
    match filter.match_ {
        LabelMatch::All => filter.names.iter().all(has),
        LabelMatch::Any => filter.names.iter().any(has),
    }
}

pub fn describe_label_filter(filter: &PrLabelFilter) -> String {
    if filter.unlabelled {
        return "No labels".into();
    }
    let head = if filter.names.len() > 1 {
        format!(
            "Labels ({})",
            if filter.match_ == LabelMatch::All {
                "all"
            } else {
                "any"
            }
        )
    } else {
        "Label".into()
    };
    format!("{head}: {}", filter.names.join(", "))
}
