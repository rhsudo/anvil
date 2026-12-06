//! Ported from the donor's `lib/hunk-scopes.ts`: the enclosing definition of each hunk in Changes, and what "Show
//! whole function" would reveal. Added lines look up the new file's definitions, and hunks that only delete look up
//! the old file's, mapped to new line numbers through the gaps: revealed lines always come from the after side.
//!
//! Scopes come back as a list in part order, keyed by part key, where the donor used an insertion-ordered `Map`. The
//! donor's `shown` field is set by its view, not here, and is not ported.

use std::collections::BTreeMap;

use regex::Regex;
use serde::Serialize;

use crate::code::syntax_scope::{
    DefinitionKind, DefinitionReveal, RevealKind, SyntaxDefinition, WHOLE_DEFINITION_LINES,
    definition_chain, definition_reveal, enclosing_definition, enclosing_point,
};
use crate::diff::gaps::{DiffGap, GapPart, RowKind, Side, gap_containing};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkScope {
    pub definition: SyntaxDefinition,
    /// Which file's tree the definition came from.
    pub side: Side,
    /// New lines still hidden that "Show whole function" reveals, or none when they all show.
    pub reveal: Option<DefinitionReveal>,
    /// Every definition around the hunk, outermost first and ending with `definition`, each with what clicking its
    /// crumb reveals. Hunks that only delete use the old file's chain, in new line numbers.
    pub chain: Vec<ScopeCrumb>,
    /// From the patch's hunk header, shown until the file's definitions arrive (`provisional_scopes`).
    pub provisional: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScopeCrumb {
    pub definition: SyntaxDefinition,
    pub reveal: Option<DefinitionReveal>,
    /// The hunk header's text, not a parsed definition.
    pub provisional: bool,
}

/// Scopes by part key, in part order.
pub type HunkScopes = Vec<(String, HunkScope)>;

pub fn scope_of<'a>(scopes: &'a HunkScopes, key: &str) -> Option<&'a HunkScope> {
    scopes.iter().find(|(k, _)| k == key).map(|(_, s)| s)
}

/// Both sides' definitions, as far as they are known.
#[derive(Clone, Copy, Debug, Default)]
pub struct SideDefinitions<'a> {
    pub after: Option<&'a [SyntaxDefinition]>,
    pub before: Option<&'a [SyntaxDefinition]>,
}

/// The longest header text a provisional crumb keeps; the bar clips it further to fit.
const HEADER_TEXT_MAX: usize = 160;

fn header_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@(.*)$").unwrap())
}

/// The text after a hunk header's line numbers, as a crumb: git puts the line before the hunk that it takes for its
/// enclosing function there, as in `@@ -1158,7 +1159,11 @@ public void SetChatQuestId(EntityId id) {`. Whitespace
/// collapses and a trailing `{` goes. None for a header without text, or a line that is not a header.
pub fn hunk_header_text(header: &str) -> Option<String> {
    let captures = header_re().captures(header)?;
    let squashed = captures[3].split_whitespace().collect::<Vec<_>>().join(" ");
    let text = match squashed.strip_suffix('{') {
        Some(rest) => rest.trim_end().to_string(),
        None => squashed,
    };
    if text.is_empty() {
        return None;
    }
    Some(if text.chars().count() > HEADER_TEXT_MAX {
        format!(
            "{}…",
            text.chars().take(HEADER_TEXT_MAX - 1).collect::<String>()
        )
    } else {
        text
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchHeader {
    pub new_start: i64,
    pub text: Option<String>,
}

/// Each hunk header of a patch: where its new lines start, and its text.
pub fn patch_headers(patch: &str) -> Vec<PatchHeader> {
    patch
        .split('\n')
        .filter(|l| l.starts_with("@@"))
        .filter_map(|l| {
            let c = header_re().captures(l)?;
            // A side with no lines names the line before it, as the gap model reads it.
            let new_start: i64 = c[1].parse().ok()?;
            let empty = c.get(2).is_some_and(|m| m.as_str() == "0");
            Some(PatchHeader {
                new_start: new_start + i64::from(empty),
                text: hunk_header_text(l),
            })
        })
        .collect()
}

/// Changed lines of a hunk: added lines on the new side, deleted lines on the old side, and where deletions sat on
/// the new side.
struct Changed {
    added: Option<(i64, i64)>,
    deleted: Option<(i64, i64)>,
    point: Option<i64>,
}

fn changed_lines(hunk: &crate::diff::gaps::GapHunk) -> Changed {
    let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
    let mut c = Changed {
        added: None,
        deleted: None,
        point: None,
    };
    for row in &hunk.rows {
        if row.kind == RowKind::Add {
            c.added = Some(c.added.map_or((new_line, new_line), |a| (a.0, new_line)));
        }
        if row.kind == RowKind::Del {
            c.deleted = Some(c.deleted.map_or((old_line, old_line), |d| (d.0, old_line)));
            c.point.get_or_insert(new_line);
        }
        if row.kind != RowKind::Add {
            old_line += 1;
        }
        if row.kind != RowKind::Del {
            new_line += 1;
        }
    }
    c
}

/// Where each changed hunk is, from the patch alone, until the definitions arrive: the text of the header of the
/// patch hunk that holds its first change, or the file alone when the header has none. The text names the line
/// before the patch hunk, not a parsed definition, so nothing reveals from it.
pub fn provisional_scopes(parts: &[GapPart], patch: Option<&str>) -> HunkScopes {
    let mut scopes = Vec::new();
    let Some(patch) = patch else { return scopes };
    let headers = patch_headers(patch);
    if headers.is_empty() {
        return scopes;
    }
    for part in parts {
        let GapPart::Hunk { key, hunk } = part else {
            continue;
        };
        let c = changed_lines(hunk);
        if c.added.is_none() && c.deleted.is_none() {
            continue;
        }
        let line = c.added.map(|a| a.0).or(c.point).unwrap_or(hunk.new_start);
        let header = headers
            .iter()
            .rfind(|h| h.new_start <= line)
            .unwrap_or(&headers[0]);
        let text = header.text.clone().unwrap_or_default();
        let definition = SyntaxDefinition {
            kind: DefinitionKind::Function,
            name: text.clone(),
            label: text.clone(),
            crumb: text.clone(),
            crumb_keyword: None,
            start: line,
            end: line,
            signature_end: line,
        };
        let chain = if text.is_empty() {
            Vec::new()
        } else {
            vec![ScopeCrumb {
                definition: definition.clone(),
                reveal: None,
                provisional: true,
            }]
        };
        scopes.push((
            key.clone(),
            HunkScope {
                definition,
                side: Side::After,
                reveal: None,
                chain,
                provisional: true,
            },
        ));
    }
    scopes
}

/// The new line an old line maps to: through its gap, or through the hunk rows that show it.
pub fn old_to_new(parts: &[GapPart], gaps: &[DiffGap], line: i64) -> Option<i64> {
    if let Some(gap) = gap_containing(gaps, Side::Before, line) {
        return Some(line - gap.old_offset);
    }
    for part in parts {
        let GapPart::Hunk { hunk, .. } = part else {
            continue;
        };
        let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
        for row in &hunk.rows {
            if row.kind != RowKind::Add {
                if old_line == line {
                    return Some(new_line);
                }
                old_line += 1;
            }
            if row.kind != RowKind::Del {
                new_line += 1;
            }
        }
    }
    None
}

/// The scope of every hunk part that changes lines. `shown` holds the new lines on screen, so a reveal covers only
/// what is still hidden. Without the new side's definitions there are no scopes: revealing needs the new text anyway.
pub fn hunk_scopes(
    parts: &[GapPart],
    gaps: Option<&[DiffGap]>,
    definitions: SideDefinitions,
    shown: &BTreeMap<i64, String>,
) -> HunkScopes {
    let mut scopes = Vec::new();
    let (Some(after), Some(gaps)) = (definitions.after, gaps) else {
        return scopes;
    };
    for part in parts {
        let GapPart::Hunk { key, hunk } = part else {
            continue;
        };
        let c = changed_lines(hunk);
        let mut side = Side::After;
        let mut found: Option<(SyntaxDefinition, Vec<SyntaxDefinition>)> = None;
        // Added lines use the new tree; deleted lines without the old tree use the point where they sat.
        match (c.added, c.deleted, definitions.before) {
            (Some(_), _, _) | (_, None, _) | (_, _, None) => {
                let definition = match (c.added, c.point) {
                    (Some((a, b)), _) => enclosing_definition(after, a, b),
                    (None, Some(p)) => enclosing_point(after, p),
                    _ => None,
                };
                found = definition.map(|d| (d.clone(), definition_chain(after, d)));
            }
            (None, Some((a, b)), Some(before)) => {
                // Old definitions in new line numbers: revealed lines come from the after side.
                let mapped = |d: &SyntaxDefinition| -> Option<SyntaxDefinition> {
                    let start = old_to_new(parts, gaps, d.start)?;
                    let end = old_to_new(parts, gaps, d.end)?;
                    let signature_end = old_to_new(parts, gaps, d.signature_end).unwrap_or(start);
                    Some(SyntaxDefinition {
                        start,
                        end: end.max(start),
                        signature_end: signature_end.max(start),
                        ..d.clone()
                    })
                };
                if let Some(old) = enclosing_definition(before, a, b)
                    && let Some(inner) = mapped(old)
                {
                    side = Side::Before;
                    let mut chain: Vec<SyntaxDefinition> = definition_chain(before, old);
                    chain.pop();
                    let mut chain: Vec<SyntaxDefinition> =
                        chain.iter().filter_map(mapped).collect();
                    chain.push(inner.clone());
                    found = Some((inner, chain));
                }
            }
        }
        let Some((definition, chain)) = found else {
            continue;
        };
        let crumb = |d: SyntaxDefinition| {
            let plan = definition_reveal(&d, WHOLE_DEFINITION_LINES);
            let hidden = (plan.start..=plan.end).any(|l| !shown.contains_key(&l));
            ScopeCrumb {
                definition: d,
                reveal: hidden.then_some(plan),
                provisional: false,
            }
        };
        let crumbs: Vec<ScopeCrumb> = chain.into_iter().map(crumb).collect();
        scopes.push((
            key.clone(),
            HunkScope {
                definition,
                side,
                reveal: crumbs.last().and_then(|c| c.reveal),
                chain: crumbs,
                provisional: false,
            },
        ));
    }
    scopes
}

/// The kind of a definition in words: "function", "impl block", "class".
pub fn definition_noun(kind: DefinitionKind) -> &'static str {
    use DefinitionKind::*;
    match kind {
        Function | Method => "function",
        Property => "property",
        Test => "test",
        Class => "class",
        Struct => "struct",
        Enum => "enum",
        Impl => "impl block",
        Trait => "trait",
        Interface => "interface",
        Module => "module",
        Key => "entry",
        Type | Macro => "definition",
    }
}

/// The action's text, such as "Show whole function".
pub fn reveal_label(definition: &SyntaxDefinition, reveal: Option<DefinitionReveal>) -> String {
    let noun = definition_noun(definition.kind);
    match reveal {
        Some(DefinitionReveal {
            kind: RevealKind::Signature,
            ..
        }) => format!("Show {noun} signature"),
        _ => format!("Show whole {noun}"),
    }
}

/// A definition in words, for the breadcrumb's accessible label: "impl GameplayClient", "function list_grants".
pub fn spoken_definition(d: &SyntaxDefinition) -> String {
    use DefinitionKind::*;
    match d.kind {
        Key => format!("key {}", d.name),
        Test => format!("test {}", d.name),
        Impl => format!("impl {}", d.name),
        // The donor's noun table has no entry for these, so it spoke the kind itself.
        Type | Macro => format!("{} {}", d.kind.as_str(), d.name),
        k => format!("{} {}", definition_noun(k), d.name),
    }
}

/// The definitions around one line, outermost first, for a pinned hunk header that follows the reader: empty
/// outside every definition, none without that side's definitions.
pub fn chain_at(
    definitions: SideDefinitions,
    side: Side,
    line: i64,
) -> Option<Vec<SyntaxDefinition>> {
    let list = if side == Side::Before {
        definitions.before
    } else {
        definitions.after
    }?;
    Some(
        enclosing_definition(list, line, line)
            .map(|inner| definition_chain(list, inner))
            .unwrap_or_default(),
    )
}

/// The whole breadcrumb in words: "In build_api_routes.rs, impl GameplayClient, function list_badge_grants".
pub fn spoken_chain(file: &str, chain: &[ScopeCrumb]) -> String {
    std::iter::once(format!("In {file}"))
        .chain(chain.iter().map(|c| {
            if c.provisional {
                c.definition.crumb.clone()
            } else {
                spoken_definition(&c.definition)
            }
        }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A pinned breadcrumb's crumb, as a button's name: "Go to class ProductionProcessRunner".
pub fn jump_label(d: &SyntaxDefinition) -> String {
    format!("Go to {}", spoken_definition(d))
}
